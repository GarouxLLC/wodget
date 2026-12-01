//! Byte positions of the values of a JSON document.
//!
//! The migration command deletes members from a policy and leaves every other
//! byte as written, so it needs to know where each member starts and ends.
//! `serde_json` reads values, not positions. This scanner reads positions and
//! nothing else: the caller parses the same text with `serde_json` first, and
//! compares the rewritten text with the value it expects afterwards.

/// Deeper than `serde_json`'s own recursion limit, which the text has passed.

#[derive(Debug)]
pub(super) struct Node {
    /// Byte range of the value, without surrounding whitespace.
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

#[derive(Debug)]
pub(super) enum Kind {
    Object(Vec<Member>),
    /// The items are scanned for their extent; a test reads their positions.
    Array(#[cfg_attr(not(test), expect(dead_code))] Vec<Node>),
    Scalar,
}

#[derive(Debug)]
pub(super) struct Member {
    pub key: String,
    /// Byte offset of the opening quote of the key.
    pub start: usize,
    pub value: Node,
}

impl Node {
    pub fn members(&self) -> &[Member] {
        match &self.kind {
            Kind::Object(members) => members,
            _ => &[],
        }
    }
    pub fn member(&self, key: &str) -> Option<&Member> {
        self.members().iter().find(|member| member.key == key)
    }
}

/// The positions of `text`, which must be one JSON value. A duplicate member
/// name is an error: the two readers of the text could disagree about it.
pub(super) fn scan(text: &str) -> Result<Node, String> {
    let mut scanner = Scanner {
        text,
        bytes: text.as_bytes(),
        at: 0,
    };
    let node = scanner.value(0)?;
    scanner.space();
    if scanner.at != scanner.bytes.len() {
        return Err(scanner.error("text after the JSON value"));
    }
    Ok(node)
}

struct Scanner<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
}

impl Scanner<'_> {
    fn error(&self, what: &str) -> String {
        format!("{what} at byte {}", self.at)
    }
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }
    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }
    fn string(&mut self) -> Result<String, String> {
        let start = self.at;
        if self.peek() != Some(b'"') {
            return Err(self.error("expected a string"));
        }
        self.at += 1;
        loop {
            match self.peek() {
                Some(b'"') => {
                    self.at += 1;
                    break;
                }
                Some(b'\\') => self.at += 2,
                Some(_) => self.at += 1,
                None => return Err(self.error("unterminated string")),
            }
        }
        let written = self
            .text
            .get(start..self.at)
            .ok_or_else(|| self.error("string ends inside a character"))?;
        serde_json::from_str(written).map_err(|error| format!("{error} at byte {start}"))
    }
    fn value(&mut self, depth: usize) -> Result<Node, String> {
        if depth > crate::limits::migration_json_depth() {
            return Err(self.error("JSON nesting is too deep"));
        }
        self.space();
        let start = self.at;
        let kind = match self.peek() {
            Some(b'{') => {
                self.at += 1;
                let mut members: Vec<Member> = vec![];
                // The member names of this object, so that a name is not
                // compared with every member before it.
                let mut seen = std::collections::HashSet::new();
                self.space();
                if self.peek() == Some(b'}') {
                    self.at += 1;
                } else {
                    loop {
                        self.space();
                        let key_start = self.at;
                        let key = self.string()?;
                        if !seen.insert(key.clone()) {
                            self.at = key_start;
                            return Err(self.error(&format!(
                                "duplicate member `{}`",
                                crate::removed::name(&key)
                            )));
                        }
                        self.space();
                        if self.peek() != Some(b':') {
                            return Err(self.error("expected `:`"));
                        }
                        self.at += 1;
                        let value = self.value(depth + 1)?;
                        members.push(Member {
                            key,
                            start: key_start,
                            value,
                        });
                        self.space();
                        match self.peek() {
                            Some(b',') => self.at += 1,
                            Some(b'}') => {
                                self.at += 1;
                                break;
                            }
                            _ => return Err(self.error("expected `,` or `}`")),
                        }
                    }
                }
                Kind::Object(members)
            }
            Some(b'[') => {
                self.at += 1;
                let mut items = vec![];
                self.space();
                if self.peek() == Some(b']') {
                    self.at += 1;
                } else {
                    loop {
                        items.push(self.value(depth + 1)?);
                        self.space();
                        match self.peek() {
                            Some(b',') => self.at += 1,
                            Some(b']') => {
                                self.at += 1;
                                break;
                            }
                            _ => return Err(self.error("expected `,` or `]`")),
                        }
                    }
                }
                Kind::Array(items)
            }
            Some(b'"') => {
                self.string()?;
                Kind::Scalar
            }
            Some(_) => {
                while self.peek().is_some_and(|b| {
                    !matches!(b, b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
                }) {
                    self.at += 1;
                }
                if self.at == start {
                    return Err(self.error("expected a value"));
                }
                Kind::Scalar
            }
            None => return Err(self.error("expected a value")),
        };
        Ok(Node {
            start,
            end: self.at,
            kind,
        })
    }
}

/// Byte ranges that delete the members at `doomed` (ascending indexes) from
/// `object` and leave valid JSON whose other bytes are unchanged.
///
/// A deleted member followed by another is removed up to the start of the
/// next member. Deleted members at the end are removed from the end of the
/// last member kept, which takes the separating comma with them. When every
/// member is deleted the object is left as `{}`.
pub(super) fn deletions(object: &Node, doomed: &[usize]) -> Vec<(usize, usize)> {
    let members = object.members();
    if doomed.is_empty() {
        return vec![];
    }
    if doomed.len() == members.len() {
        return vec![(object.start + 1, object.end - 1)];
    }
    let mut ranges = vec![];
    let mut at = 0;
    while at < doomed.len() {
        let first = doomed[at];
        let mut last = first;
        while at + 1 < doomed.len() && doomed[at + 1] == last + 1 {
            at += 1;
            last = doomed[at];
        }
        at += 1;
        if last + 1 < members.len() {
            ranges.push((members[first].start, members[last + 1].start));
        } else {
            // Not every member is deleted, so a kept member precedes the run.
            ranges.push((members[first - 1].value.end, members[last].value.end));
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delete(text: &str, keys: &[&str]) -> String {
        let root = scan(text).unwrap();
        let doomed: Vec<_> = root
            .members()
            .iter()
            .enumerate()
            .filter(|(_, member)| keys.contains(&member.key.as_str()))
            .map(|(index, _)| index)
            .collect();
        let mut out = text.to_owned();
        for (start, end) in deletions(&root, &doomed).into_iter().rev() {
            out.replace_range(start..end, "");
        }
        out
    }

    #[test]
    fn deleted_members_leave_every_other_byte_as_written() {
        let text =
            "{\n  \"a\": 1,\n  \"b\" : [1, {\"a\": 2}],\r\n  \"c\": \"x,}\\\"\",\n  \"d\": null\n}";
        assert_eq!(
            delete(text, &["a"]),
            "{\n  \"b\" : [1, {\"a\": 2}],\r\n  \"c\": \"x,}\\\"\",\n  \"d\": null\n}"
        );
        assert_eq!(
            delete(text, &["b", "c"]),
            "{\n  \"a\": 1,\n  \"d\": null\n}"
        );
        assert_eq!(
            delete(text, &["d"]),
            "{\n  \"a\": 1,\n  \"b\" : [1, {\"a\": 2}],\r\n  \"c\": \"x,}\\\"\"\n}"
        );
        assert_eq!(
            delete(text, &["a", "c", "d"]),
            "{\n  \"b\" : [1, {\"a\": 2}]\n}"
        );
        assert_eq!(delete(text, &["a", "b", "c", "d"]), "{}");
        assert_eq!(delete(text, &[]), text);
        for keys in [
            &["a"][..],
            &["b", "c"],
            &["d"],
            &["a", "c", "d"],
            &["a", "d"],
        ] {
            let out = delete(text, keys);
            let value: serde_json::Value = serde_json::from_str(&out).unwrap();
            let mut expected: serde_json::Value = serde_json::from_str(text).unwrap();
            for key in keys {
                expected.as_object_mut().unwrap().remove(*key);
            }
            assert_eq!(value, expected, "{keys:?}");
        }
    }

    #[test]
    fn positions_are_those_of_the_text_and_duplicates_are_refused() {
        let text = " {\"k\\u0041\": {\"x\": -1.5e3}, \"l\": [true, \"é\"]} ";
        let root = scan(text).unwrap();
        assert_eq!(&text[root.start..root.end], text.trim());
        let first = &root.members()[0];
        assert_eq!(first.key, "kA");
        assert_eq!(
            &text[first.start..first.value.end],
            "\"k\\u0041\": {\"x\": -1.5e3}"
        );
        let inner = first.value.member("x").unwrap();
        assert_eq!(&text[inner.value.start..inner.value.end], "-1.5e3");
        let Kind::Array(items) = &root.member("l").unwrap().value.kind else {
            panic!("array")
        };
        assert_eq!(&text[items[1].start..items[1].end], "\"é\"");
        assert!(scan("{\"a\":1,\"a\":2}").unwrap_err().contains("duplicate"));
        assert!(
            scan("{\"a\":1,\"\\u0061\":2}")
                .unwrap_err()
                .contains("duplicate")
        );
        assert!(scan("{\"a\":1} x").is_err());
        assert!(scan("{\"a\":}").is_err());
        assert!(scan("").is_err());
    }
}
