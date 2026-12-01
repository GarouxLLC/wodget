//! Bounded source positions and delimiter indexes for the Markdown importer.
use std::collections::BTreeMap;

/// Numeric character references are literal text, never reparsed as markup.
/// The bounded lookahead keeps a run of unmatched ampersands linear.
pub(super) fn entity(s: &str) -> Option<(char, usize)> {
    let body = s.strip_prefix("&#")?;
    let end = body.bytes().take(10).position(|c| c == b';')?;
    let digits = &body[..end];
    let value = if let Some(hex) = digits
        .strip_prefix('x')
        .or_else(|| digits.strip_prefix('X'))
    {
        if hex.is_empty() || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(hex, 16).ok()?
    } else {
        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        digits.parse().ok()?
    };
    Some((char::from_u32(value)?, end + 3))
}

/// Raw HTML stays literal even when an attribute or comment contains Markdown
/// delimiters or `>`. This is only an inert boundary scanner, not an HTML parser.
pub(super) fn html_end(s: &str, start: usize) -> usize {
    for (opening, closing) in [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")] {
        if s[start..].starts_with(opening) {
            return s[start + opening.len()..]
                .find(closing)
                .map_or(s.len(), |at| start + opening.len() + at + closing.len());
        }
    }
    let mut quote = None;
    for (offset, c) in s[start + 1..].char_indices() {
        if quote == Some(c) {
            quote = None;
        } else if quote.is_none() {
            if matches!(c, '\'' | '"') {
                quote = Some(c);
            } else if c == '>' {
                return start + 1 + offset + 1;
            }
        }
    }
    s.len()
}

pub(super) fn positions(s: &str, line: usize, column: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::with_capacity(s.len());
    for (offset, c) in s.chars().enumerate() {
        out.extend(std::iter::repeat_n((line, column + offset), c.len_utf8()));
    }
    out
}

/// One linear index per inline span. An unmatched opener never rescans the
/// remaining paragraph. Mark nesting is limited by the five distinct marks.
pub(super) struct Search {
    tokens: BTreeMap<&'static str, Vec<usize>>,
    ticks: BTreeMap<usize, Vec<usize>>,
}
impl Search {
    pub fn new(s: &str) -> Self {
        let mut result = Self {
            tokens: BTreeMap::new(),
            ticks: BTreeMap::new(),
        };
        let mut at = 0;
        while at < s.len() {
            let tail = &s[at..];
            let c = tail.chars().next().unwrap();
            if c == '\\' {
                at += 1;
                if at < s.len() && s[at..].chars().next().unwrap().is_ascii_punctuation() {
                    at += 1;
                }
                continue;
            }
            if c == '`' {
                let n = tail.bytes().take_while(|b| *b == b'`').count();
                result.ticks.entry(n).or_default().push(at);
                at += n;
                continue;
            }
            for token in ["]]", "|", "](", ")", "**", "__", "~~", "*", "_", "[", ">"] {
                if matches!(token, "*" | "_")
                    && (s.as_bytes().get(at.wrapping_sub(1)) == Some(&token.as_bytes()[0])
                        || s.as_bytes().get(at + 1) == Some(&token.as_bytes()[0]))
                {
                    continue;
                }
                if tail.starts_with(token) {
                    result.tokens.entry(token).or_default().push(at);
                }
            }
            at += c.len_utf8();
        }
        // Formatting outside literal code/HTML cannot close inside it. Build
        // disjoint opaque ranges once, then filter each ordered token list in
        // linear time; unmatched code openers remain ordinary punctuation.
        let mut opaque = vec![];
        let mut at = 0;
        let mut labels = 0usize;
        while at < s.len() {
            let tail = &s[at..];
            let c = tail.chars().next().unwrap();
            if c == '\\'
                && tail[1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_punctuation())
            {
                at += 2;
                continue;
            }
            if c == '[' {
                labels += 1;
            } else if c == ']' && labels > 0 {
                labels -= 1;
                if tail.starts_with("](")
                    && let Some(end) = result.next(")", at + 2)
                {
                    // Destinations are literal: apparent code/HTML within one
                    // cannot consume delimiters in the text following it.
                    opaque.push((at + 2, end + 1));
                    at = end + 1;
                    continue;
                }
            }
            if c == '`' {
                let size = tail.bytes().take_while(|c| *c == b'`').count();
                if let Some(end) = result.tick(size, at + size) {
                    opaque.push((at, end + size));
                    at = end + size;
                } else {
                    at += size;
                }
                continue;
            }
            if c == '<'
                && tail[1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
            {
                let end = html_end(s, at);
                opaque.push((at, end));
                at = end;
                continue;
            }
            at += c.len_utf8();
        }
        // Destination terminators deliberately remain escape-aware only: code
        // and HTML have no special meaning inside a link/image destination.
        for token in ["**", "__", "~~", "*", "_", "[", "]("] {
            if let Some(positions) = result.tokens.get_mut(token) {
                let mut range = 0;
                positions.retain(|p| {
                    while range < opaque.len() && opaque[range].1 <= *p {
                        range += 1;
                    }
                    range == opaque.len() || *p < opaque[range].0
                });
            }
        }
        result
    }
    fn after(positions: Option<&Vec<usize>>, start: usize) -> Option<usize> {
        let positions = positions?;
        positions
            .get(positions.partition_point(|p| *p < start))
            .copied()
    }
    pub fn next(&self, token: &str, start: usize) -> Option<usize> {
        Self::after(self.tokens.get(token), start)
    }
    pub fn tick(&self, size: usize, start: usize) -> Option<usize> {
        Self::after(self.ticks.get(&size), start)
    }
}

/// Table cells preserve original scalar coordinates even when their delimiters
/// and an escaped pipe's backslash are removed before inline parsing.
pub(super) fn cells(s: &str, line: usize, column: usize) -> Vec<(String, Vec<(usize, usize)>)> {
    let source = positions(s, line, column);
    let start = s.len() - s.trim_start().len();
    let end = s.trim_end().len();
    if start >= end {
        return vec![(String::new(), vec![])];
    }
    let mut at = start + usize::from(s[start..end].starts_with('|'));
    let mut out = vec![];
    let mut value = String::new();
    let mut locations = vec![];
    while at < end {
        let c = s[at..].chars().next().unwrap();
        if c == '\\' && s.as_bytes().get(at + 1) == Some(&b'|') {
            value.push('|');
            locations.push(source[at + 1]);
            at += 2;
        } else if c == '|' {
            out.push(trim(value, locations));
            value = String::new();
            locations = vec![];
            at += 1;
            if at == end {
                return out;
            }
        } else {
            value.push(c);
            locations.extend_from_slice(&source[at..at + c.len_utf8()]);
            at += c.len_utf8();
            // An escaped backslash cannot also escape the following delimiter.
            if c == '\\' && s.as_bytes().get(at) == Some(&b'\\') {
                value.push('\\');
                locations.push(source[at]);
                at += 1;
            }
        }
    }
    out.push(trim(value, locations));
    out
}
fn trim(s: String, p: Vec<(usize, usize)>) -> (String, Vec<(usize, usize)>) {
    let start = s.len() - s.trim_start().len();
    let end = s.trim_end().len();
    if start >= end {
        (String::new(), vec![])
    } else {
        (s[start..end].into(), p[start..end].to_vec())
    }
}
