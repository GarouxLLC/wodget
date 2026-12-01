//! Versioned bounded Markdown subset; input text never becomes DOM or markup.
use super::markdown_scan::{Search, positions};
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Plain,
    Markdown,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ParseOptions {
    /// Explicit importer extension; ordinary text does not recognize domain IDs.
    pub references: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningCode {
    UnsupportedSyntax,
    RawHtml,
    LinkRejected,
    ImageRejected,
    ReferenceInvalid,
    TableIrregular,
    DepthFlattened,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseWarning {
    pub code: WarningCode,
    pub line: usize,
    pub column: usize,
}
#[derive(Clone, Debug)]
pub struct ParseResult {
    pub document: Document,
    pub warnings: Vec<ParseWarning>,
    pub omitted_warnings: usize,
}

pub(super) struct WireParseResult {
    pub document: WireDocument,
    pub warnings: Vec<ParseWarning>,
    pub omitted_warnings: usize,
}

#[derive(Clone)]
struct Line {
    text: String,
    line: usize,
    column: usize,
}
struct Builder<'a, P> {
    policy: &'a P,
    options: ParseOptions,
    nodes: Vec<Value>,
    warnings: Vec<ParseWarning>,
    warning_count: usize,
    text_bytes: usize,
}
impl<P: LinkAdmission> Builder<'_, P> {
    fn link(&self, href: &str) -> Option<Value> {
        if let Some((name, parameters)) = self.policy.route_target(href) {
            if !self.policy.allows_route(&name, &parameters) {
                return None;
            }
            let parameters: Vec<_> = parameters
                .into_iter()
                .map(|(name, value)| json!({"name":name,"value":value}))
                .collect();
            Some(json!({"tag":"Route","value":{"name":name,"parameters":parameters}}))
        } else if self.policy.allows_external(href) {
            Some(json!({"tag":"External","value":{"href":href}}))
        } else {
            None
        }
    }
    fn warn(&mut self, code: WarningCode, line: usize, column: usize) {
        self.warning_count += 1;
        // Keep the first 64 by source position, even when recursive parsing
        // visits a later construct before emitting its enclosing warning.
        let key = (line, column, code);
        let at = self
            .warnings
            .partition_point(|w| (w.line, w.column, w.code) <= key);
        if at >= crate::limits::document_warnings() {
            return;
        }
        self.warnings
            .insert(at, ParseWarning { code, line, column });
        self.warnings.truncate(crate::limits::document_warnings());
    }
    fn add(&mut self, kind: &str, value: Value) -> Result<String, Error> {
        if self.nodes.len() >= crate::limits::document_nodes() {
            return Err(Error::LimitExceeded);
        }
        let id = format!("n{}", self.nodes.len());
        self.nodes
            .push(json!({"id":id,"content":{"tag":kind,"value":value}}));
        Ok(id)
    }
    fn text(&mut self, text: &str, marks: &[Value]) -> Result<String, Error> {
        self.text_bytes += text.len();
        if self.text_bytes > crate::limits::document_text_bytes() {
            return Err(Error::LimitExceeded);
        }
        self.add("text", json!({"text":text,"marks":marks}))
    }
    fn literal_paragraph(&mut self, line: &Line) -> Result<String, Error> {
        let children = if line.text.is_empty() {
            vec![]
        } else {
            vec![self.text(&line.text, &[])?]
        };
        self.add("paragraph", json!({"children":children}))
    }
    fn inline(
        &mut self,
        s: &str,
        locations: &[(usize, usize)],
        marks: &[Value],
        table: bool,
    ) -> Result<Vec<String>, Error> {
        let mut out = vec![];
        let mut literal = String::new();
        let mut at = 0;
        let search = Search::new(s);
        while at < s.len() {
            let tail = &s[at..];
            let ch = tail.chars().next().unwrap();
            if let Some((value, size)) = super::markdown_scan::entity(tail) {
                literal.push(value);
                at += size;
                continue;
            }
            if ch == '\\'
                && let Some(next) = tail[1..].chars().next().filter(char::is_ascii_punctuation)
            {
                literal.push(next);
                at += 1 + next.len_utf8();
                continue;
            }
            if ch == '\n' {
                if !literal.is_empty() {
                    out.push(self.text(&literal, marks)?);
                    literal.clear();
                }
                out.push(self.add("hard_break", Value::Null)?);
                at += 1;
                continue;
            }
            let (line, here) = locations[at];
            if self.options.references && tail.starts_with("[[ref:") {
                if let Some(end) = search.next("]]", at + 6).map(|p| p - at) {
                    let body = &tail[6..end];
                    if let Some(split) = search
                        .next("|", at + 6)
                        .filter(|p| *p < at + end)
                        .map(|p| p - at - 6)
                    {
                        let key = unescape(&body[..split]);
                        let label = unescape(&body[split + 1..]);
                        if key.len() <= crate::limits::document_key_bytes()
                            && label.len() <= crate::limits::document_label_bytes()
                        {
                            if !literal.is_empty() {
                                out.push(self.text(&literal, marks)?);
                                literal.clear();
                            }
                            out.push(
                                self.add("reference", json!({"reference_key":key,"label":label}))?,
                            );
                            at += end + 2;
                            continue;
                        }
                    }
                }
                self.warn(WarningCode::ReferenceInvalid, line, here);
                let end = search.next("]]", at + 6).map_or(s.len(), |p| p + 2);
                literal.push_str(&s[at..end]);
                at = end;
                continue;
            }
            let image = tail.starts_with("![");
            if image || ch == '[' {
                let label_start = if image { 2 } else { 1 };
                if let Some(close) = search.next("](", at + label_start).map(|p| p - at)
                    && let Some(end) =
                        search
                            .next(")", at + close + 2)
                            .map(|p| p - at)
                            .filter(|_| {
                                search
                                    .next("[", at + label_start)
                                    .is_none_or(|p| p >= at + close)
                            })
                {
                    let label = unescape(&tail[label_start..close]);
                    let destination = unescape(&tail[close + 2..end]);
                    if !literal.is_empty() {
                        out.push(self.text(&literal, marks)?);
                        literal.clear();
                    }
                    if image {
                        if destination.len() <= crate::limits::document_key_bytes() {
                            out.push(self.add(
                                "image",
                                json!({"resource_key":destination,"alt":label,"caption":null}),
                            )?);
                        } else {
                            self.warn(WarningCode::ImageRejected, line, here);
                            if !label.is_empty() {
                                out.push(self.text(&label, marks)?);
                            }
                        }
                    } else if !marks.iter().any(|m| m["tag"] == "link")
                        && let Some(target) = self.link(&destination)
                    {
                        let mut nested = marks.to_vec();
                        nested.push(json!({"tag":"link","value":target}));
                        out.extend(self.inline(
                            &tail[label_start..close],
                            &locations[at + label_start..at + close],
                            &nested,
                            table,
                        )?);
                    } else {
                        self.warn(WarningCode::LinkRejected, line, here);
                        if !label.is_empty() {
                            out.push(self.text(&label, marks)?);
                        }
                    }
                    at += end + 1;
                    continue;
                }
            }
            if ch == '`' {
                let size = tail.bytes().take_while(|c| *c == b'`').count();
                if let Some(end) = search.tick(size, at + size).map(|p| p - at) {
                    if !literal.is_empty() {
                        out.push(self.text(&literal, marks)?);
                        literal.clear();
                    }
                    let mut nested = marks.to_vec();
                    if !nested.iter().any(|m| m["tag"] == "code") {
                        nested.push(json!({"tag":"code","value":null}));
                    }
                    // Inline code is single-line content. Hard-break markers
                    // assembled into LF by paragraph parsing become spaces.
                    let normalized = tail[size..end].replace('\n', " ");
                    let body = normalized.as_str();
                    let body = if body.len() >= 2
                        && body.starts_with(' ')
                        && body.ends_with(' ')
                        && body.chars().any(|c| c != ' ')
                    {
                        &body[1..body.len() - 1]
                    } else {
                        body
                    };
                    let body = if table {
                        body.replace("\\\\", "\\")
                    } else {
                        body.to_owned()
                    };
                    out.push(self.text(&body, &nested)?);
                    at += end + size;
                    continue;
                }
                literal.push_str(&tail[..size]);
                at += size;
                continue;
            }
            let delimiter = [
                ("**", "strong"),
                ("__", "strong"),
                ("~~", "strike"),
                ("*", "emphasis"),
                ("_", "emphasis"),
            ]
            .into_iter()
            .find(|(d, _)| tail.starts_with(d));
            if let Some((delimiter, tag)) = delimiter
                && let Some(end) = search
                    .next(delimiter, at + delimiter.len())
                    .map(|p| p - at)
                    .filter(|end| *end > delimiter.len())
            {
                if marks.len() >= 5 {
                    self.warn(WarningCode::DepthFlattened, line, here);
                } else if !marks.iter().any(|m| m["tag"] == tag) {
                    if !literal.is_empty() {
                        out.push(self.text(&literal, marks)?);
                        literal.clear();
                    }
                    let mut nested = marks.to_vec();
                    nested.push(json!({"tag":tag,"value":null}));
                    out.extend(self.inline(
                        &tail[delimiter.len()..end],
                        &locations[at + delimiter.len()..at + end],
                        &nested,
                        table,
                    )?);
                    at += end + delimiter.len();
                    continue;
                }
            }
            if ch == '<'
                && tail[1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
            {
                self.warn(WarningCode::RawHtml, line, here);
                let end = super::markdown_scan::html_end(s, at);
                literal.push_str(&s[at..end]);
                at = end;
                continue;
            }
            literal.push(ch);
            at += ch.len_utf8();
        }
        if !literal.is_empty() {
            out.push(self.text(&literal, marks)?);
        }
        Ok(out)
    }
    fn blocks(&mut self, lines: &[Line], parent_depth: usize) -> Result<Vec<String>, Error> {
        let mut blocks = vec![];
        let mut at = 0;
        while at < lines.len() {
            let line = &lines[at];
            let s = line.text.as_str();
            if s.trim().is_empty() {
                at += 1;
                continue;
            }
            if let Some((fence, language)) = fence_start(s) {
                let mut end = at + 1;
                while end < lines.len() && !fence_end(&lines[end].text, &fence) {
                    end += 1;
                }
                let text = lines[at + 1..end]
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                blocks.push(self.add("code_block", json!({"text":text,"language":language}))?);
                at = if end < lines.len() { end + 1 } else { end };
                continue;
            }
            if let Some((level, body, offset)) = heading(s) {
                let children = self.inline(
                    body,
                    &positions(body, line.line, line.column + offset),
                    &[],
                    false,
                )?;
                blocks.push(self.add("heading", json!({"level":level,"children":children}))?);
                at += 1;
                continue;
            }
            if matches!(s.trim(), "---" | "***" | "___") {
                blocks.push(self.add("horizontal_rule", Value::Null)?);
                at += 1;
                continue;
            }
            if s.starts_with('>') {
                if parent_depth >= crate::limits::document_quote_depth() {
                    self.warn(WarningCode::DepthFlattened, line.line, line.column);
                    blocks.push(self.literal_paragraph(line)?);
                    at += 1;
                    continue;
                }
                let mut inner = vec![];
                while at < lines.len() && lines[at].text.starts_with('>') {
                    let l = &lines[at];
                    let offset = if l.text.starts_with("> ") { 2 } else { 1 };
                    inner.push(Line {
                        text: l.text[offset..].into(),
                        line: l.line,
                        column: l.column + offset,
                    });
                    at += 1;
                }
                let children = self.blocks(&inner, parent_depth + 1)?;
                blocks.push(self.add("blockquote", json!({"children":children}))?);
                continue;
            }
            if let Some(first) = list_marker(s) {
                if parent_depth > crate::limits::document_list_depth() {
                    self.warn(WarningCode::DepthFlattened, line.line, line.column);
                    blocks.push(self.literal_paragraph(line)?);
                    at += 1;
                    continue;
                }
                let mut items = vec![];
                while at < lines.len() {
                    let Some(marker) =
                        list_marker(&lines[at].text).filter(|m| m.kind == first.kind)
                    else {
                        break;
                    };
                    let l = &lines[at];
                    let mut inner = vec![Line {
                        text: l.text[marker.offset..].into(),
                        line: l.line,
                        column: l.column + marker.offset,
                    }];
                    at += 1;
                    while at < lines.len() && lines[at].text.starts_with("  ") {
                        let l = &lines[at];
                        inner.push(Line {
                            text: l.text[2..].into(),
                            line: l.line,
                            column: l.column + 2,
                        });
                        at += 1;
                    }
                    let mut children = self.blocks(&inner, parent_depth + 2)?;
                    if children.is_empty() {
                        children.push(self.add("paragraph", json!({"children":[]}))?);
                    }
                    let payload = if let Some(checked) = marker.checked {
                        json!({"children":children,"checked":checked})
                    } else {
                        json!({"children":children})
                    };
                    items.push(self.add(
                        if marker.checked.is_some() {
                            "task_item"
                        } else {
                            "list_item"
                        },
                        payload,
                    )?);
                }
                let payload = if first.kind == "ordered_list" {
                    json!({"children":items,"start":first.start})
                } else {
                    json!({"children":items})
                };
                blocks.push(self.add(first.kind, payload)?);
                continue;
            }
            if at + 1 < lines.len() && s.contains('|') && table_delimiter(&lines[at + 1].text) {
                let mut end = at + 2;
                while end < lines.len()
                    && lines[end].text.contains('|')
                    && !lines[end].text.trim().is_empty()
                {
                    end += 1;
                }
                let header = cells(s);
                let data: Vec<_> = std::iter::once(header.clone())
                    .chain(lines[at + 2..end].iter().map(|l| cells(&l.text)))
                    .collect();
                if parent_depth > crate::limits::document_table_depth()
                    || header.len() > crate::limits::document_columns()
                    || data.len() > crate::limits::document_rows()
                    || data.iter().any(|r| r.len() != header.len())
                    || cells(&lines[at + 1].text).len() != header.len()
                {
                    self.warn(
                        if parent_depth > crate::limits::document_table_depth() {
                            WarningCode::DepthFlattened
                        } else {
                            WarningCode::TableIrregular
                        },
                        line.line,
                        line.column,
                    );
                    for l in &lines[at..end] {
                        blocks.push(self.literal_paragraph(l)?);
                    }
                } else {
                    let mut rows = vec![];
                    for (r, _) in data.iter().enumerate() {
                        let l = &lines[if r == 0 { at } else { at + r + 1 }];
                        let mut children = vec![];
                        for (cell, locations) in
                            super::markdown_scan::cells(&l.text, l.line, l.column)
                        {
                            let inlines = self.inline(&cell, &locations, &[], true)?;
                            let p = self.add("paragraph", json!({"children":inlines}))?;
                            children.push(
                                self.add("table_cell", json!({"header":r==0,"children":[p]}))?,
                            );
                        }
                        rows.push(self.add("table_row", json!({"children":children}))?);
                    }
                    blocks.push(self.add("table", json!({"children":rows}))?);
                }
                at = end;
                continue;
            }
            if unsupported(s) {
                self.warn(WarningCode::UnsupportedSyntax, line.line, line.column);
                let children = vec![self.text(s, &[])?];
                blocks.push(self.add("paragraph", json!({"children":children}))?);
                at += 1;
                continue;
            }
            // A soft line break is a space. Explicit backslash/two-space ends
            // become a hard break inside one paragraph.
            let mut paragraph = s.to_owned();
            let mut locations = positions(s, line.line, line.column);
            let mut end = at + 1;
            while end < lines.len()
                && !lines[end].text.trim().is_empty()
                && !block_start(&lines[end].text)
                && !(end + 1 < lines.len()
                    && lines[end].text.contains('|')
                    && table_delimiter(&lines[end + 1].text))
            {
                if paragraph.ends_with("  ") {
                    paragraph.truncate(paragraph.len() - 2);
                    locations.truncate(paragraph.len());
                    paragraph.push('\n');
                } else if paragraph.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1 {
                    paragraph.pop();
                    locations.truncate(paragraph.len());
                    paragraph.push('\n');
                } else {
                    paragraph.push(' ');
                }
                locations.push((
                    lines[end - 1].line,
                    lines[end - 1].column + lines[end - 1].text.chars().count(),
                ));
                paragraph.push_str(&lines[end].text);
                locations.extend(positions(
                    &lines[end].text,
                    lines[end].line,
                    lines[end].column,
                ));
                end += 1;
            }
            let inlines = self.inline(&paragraph, &locations, &[], false)?;
            if !inlines.is_empty() {
                blocks.push(self.add("paragraph", json!({"children":inlines}))?);
            }
            at = end;
        }
        Ok(blocks)
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < s.len() {
        let tail = &s[at..];
        let c = tail.chars().next().unwrap();
        if c == '\\'
            && tail[1..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_punctuation())
        {
            out.push(tail[1..].chars().next().unwrap());
            at += 2;
        } else if let Some((value, size)) = super::markdown_scan::entity(tail) {
            out.push(value);
            at += size;
        } else {
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}
fn heading(s: &str) -> Option<(usize, &str, usize)> {
    let n = s.bytes().take_while(|c| *c == b'#').count();
    if !(1..=6).contains(&n) || !(s.len() == n || s.as_bytes()[n] == b' ') {
        return None;
    }
    let offset = if s.len() > n { n + 1 } else { n };
    Some((n, &s[offset..], offset))
}
fn fence_start(s: &str) -> Option<(String, Option<String>)> {
    let c = s.as_bytes().first().copied()?;
    if !matches!(c, b'`' | b'~') {
        return None;
    }
    let n = s.bytes().take_while(|b| *b == c).count();
    if n < 3 {
        return None;
    }
    let language = s[n..].trim();
    if language.len() > crate::limits::document_language_bytes() || language.contains('`') {
        return None;
    }
    Some((
        s[..n].into(),
        if language.is_empty() {
            None
        } else {
            Some(language.into())
        },
    ))
}
fn fence_end(s: &str, fence: &str) -> bool {
    let c = fence.as_bytes()[0];
    let n = s.bytes().take_while(|b| *b == c).count();
    n >= fence.len() && s[n..].trim().is_empty()
}
struct Marker {
    kind: &'static str,
    offset: usize,
    start: u64,
    checked: Option<bool>,
}
fn list_marker(s: &str) -> Option<Marker> {
    let b = s.as_bytes();
    if b.len() >= 2 && b"-*+".contains(&b[0]) && b[1] == b' ' {
        if s[2..].starts_with("[ ] ") || s[2..].starts_with("[x] ") || s[2..].starts_with("[X] ") {
            return Some(Marker {
                kind: "task_list",
                offset: 6,
                start: 1,
                checked: Some(b[3] != b' '),
            });
        }
        return Some(Marker {
            kind: "bullet_list",
            offset: 2,
            start: 1,
            checked: None,
        });
    }
    let n = b.iter().take_while(|b| b.is_ascii_digit()).count();
    if n > 0 && n <= 7 && b.get(n) == Some(&b'.') && b.get(n + 1) == Some(&b' ') {
        let start = s[..n].parse().ok()?;
        if start == 0 || start as usize > crate::limits::document_ordered_start() {
            return None;
        }
        return Some(Marker {
            kind: "ordered_list",
            offset: n + 2,
            start,
            checked: None,
        });
    }
    None
}
fn cells(s: &str) -> Vec<String> {
    super::markdown_scan::cells(s, 1, 1)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}
fn table_delimiter(s: &str) -> bool {
    s.contains('|')
        && cells(s).iter().all(|cell| {
            let c = cell.trim_matches(':');
            c.len() >= 3 && c.bytes().all(|b| b == b'-')
        })
}
fn unsupported(s: &str) -> bool {
    s.starts_with("    ")
        || s.starts_with('\t')
        || s.starts_with("[^")
        || s.starts_with(": ")
        || (!s.is_empty() && s.bytes().all(|b| b == b'='))
        || ((s.starts_with("```") || s.starts_with("~~~")) && fence_start(s).is_none())
}
fn block_start(s: &str) -> bool {
    heading(s).is_some()
        || fence_start(s).is_some()
        || s.starts_with('>')
        || list_marker(s).is_some()
        || matches!(s.trim(), "---" | "***" | "___")
        || unsupported(s)
}

pub fn parse(
    source: &str,
    format: Format,
    options: ParseOptions,
    policy: &impl LinkAdmission,
) -> Result<ParseResult, Error> {
    let parsed = parse_wire(source, format, options, policy)?;
    Ok(ParseResult {
        document: super::profile::admit(parsed.document, policy)?,
        warnings: parsed.warnings,
        omitted_warnings: parsed.omitted_warnings,
    })
}

pub(super) fn parse_wire(
    source: &str,
    format: Format,
    options: ParseOptions,
    policy: &impl LinkAdmission,
) -> Result<WireParseResult, Error> {
    if source.len() > crate::limits::document_source_bytes() {
        return Err(Error::LimitExceeded);
    }
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<_> = normalized
        .split('\n')
        .enumerate()
        .map(|(i, text)| Line {
            text: text.into(),
            line: i + 1,
            column: 1,
        })
        .collect();
    let mut builder = Builder {
        policy,
        options,
        nodes: vec![],
        warnings: vec![],
        warning_count: 0,
        text_bytes: 0,
    };
    let children = if format == Format::Plain {
        let mut children = vec![];
        for line in &lines {
            if line.text.is_empty() {
                continue;
            }
            let inlines = if line.text.is_empty() {
                vec![]
            } else {
                vec![builder.text(&line.text, &[])?]
            };
            children.push(builder.add("paragraph", json!({"children":inlines}))?);
        }
        children
    } else {
        builder.blocks(&lines, 1)?
    };
    let root = builder.add("document", json!({"children":children}))?;
    let raw = json!({"version":1,"root":root,"nodes":builder.nodes}).to_string();
    let document = decode_wire(&raw, policy)?;
    let omitted_warnings = builder.warning_count - builder.warnings.len();
    Ok(WireParseResult {
        document,
        warnings: builder.warnings,
        omitted_warnings,
    })
}
