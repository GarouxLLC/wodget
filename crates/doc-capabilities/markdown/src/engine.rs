//! Pure-Rust, zero-import, bounded Markdown/plain document parser, exporter,
//! edit-command normalizer, and range validator operating strictly over
//! ordinary JSON records (zero `Type::Document*` handles or host state).

use layout_cap_abi::{CapError, JsonVal, JsonWriter};

pub const OP_PARSE_DOCUMENT: u32 = 0;
pub const OP_EXPORT_DOCUMENT: u32 = 1;
pub const OP_NORMALIZE_COMMAND: u32 = 2;
pub const OP_VALIDATE_RANGE: u32 = 3;

pub const MAX_SOURCE_BYTES: usize = 262_144;
pub const MAX_BLOCKS: usize = 2_048;
pub const MAX_INLINES_PER_BLOCK: usize = 512;
pub const MAX_ITEMS_PER_LIST: usize = 512;
pub const MAX_TABLE_ROWS: usize = 256;
pub const MAX_TABLE_COLS: usize = 32;
pub const MAX_WARNINGS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocMark {
    pub kind: String,
    pub href: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocInline {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub marks: Vec<DocMark>,
    pub key: String,
    pub alt: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocListItem {
    pub id: String,
    pub text: String,
    pub checked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocTableRow {
    pub header: bool,
    pub cells: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocBlock {
    pub id: String,
    pub kind: String,
    pub level: u32,
    pub start: u32,
    pub language: String,
    pub text: String,
    pub inlines: Vec<DocInline>,
    pub items: Vec<DocListItem>,
    pub rows: Vec<DocTableRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocHeading {
    pub node: String,
    pub level: u32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocDocument {
    pub blocks: Vec<DocBlock>,
    pub outline: Vec<DocHeading>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocWarning {
    pub code: &'static str,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseOutcome {
    pub document: DocDocument,
    pub warnings: Vec<DocWarning>,
    pub omitted_warnings: usize,
}

struct WarningSink {
    items: Vec<DocWarning>,
    omitted: usize,
}

impl WarningSink {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            omitted: 0,
        }
    }

    fn push(&mut self, code: &'static str, line: usize, column: usize) {
        if self.items.len() < MAX_WARNINGS {
            self.items.push(DocWarning { code, line, column });
        } else {
            self.omitted = self.omitted.saturating_add(1);
        }
    }
}

pub fn handle(op_id: u32, input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    if input.as_object().is_none() {
        return Err(CapError::invalid(
            "document capability input must be an object",
        ));
    }
    match op_id {
        OP_PARSE_DOCUMENT => handle_parse(input, out),
        OP_EXPORT_DOCUMENT => handle_export(input, out),
        OP_NORMALIZE_COMMAND => handle_normalize_command(input, out),
        OP_VALIDATE_RANGE => handle_validate_range(input, out),
        _ => Err(CapError::invalid("unknown document capability op_id")),
    }
}

fn handle_parse(input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    let source = input.req_str("source")?;
    if source.len() > MAX_SOURCE_BYTES {
        return Err(CapError::budget("source exceeds MAX_SOURCE_BYTES"));
    }
    let format = input.opt_str("format")?.unwrap_or("markdown");
    let references = input.opt_bool("references")?.unwrap_or(false);
    let outcome = match format {
        "markdown" => parse_markdown(source, references)?,
        "plain" => parse_plain(source)?,
        _ => return Err(CapError::invalid("format must be 'markdown' or 'plain'")),
    };
    out.begin_obj();
    out.key("document");
    write_document(&outcome.document, out);
    out.field_arr("warnings");
    for w in &outcome.warnings {
        out.begin_obj();
        out.field_str("code", w.code);
        out.field_usize("line", w.line);
        out.field_usize("column", w.column);
        out.end_obj();
    }
    out.end_arr();
    out.field_usize("omitted_warnings", outcome.omitted_warnings);
    out.end_obj();
    Ok(())
}

fn handle_export(input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    let doc_val = input
        .get("document")
        .ok_or_else(|| CapError::invalid("missing required field 'document'"))?;
    let doc = decode_document(doc_val)?;
    let format = input.opt_str("format")?.unwrap_or("markdown");
    let references = input.opt_bool("references")?.unwrap_or(false);
    let text = match format {
        "markdown" => export_markdown(&doc, references),
        "plain" => export_plain(&doc),
        _ => return Err(CapError::invalid("format must be 'markdown' or 'plain'")),
    };
    if text.len() > MAX_SOURCE_BYTES {
        return Err(CapError::budget("exported text exceeds MAX_SOURCE_BYTES"));
    }
    out.begin_obj();
    out.field_str("text", &text);
    out.end_obj();
    Ok(())
}

fn handle_normalize_command(input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    let doc_val = input
        .get("document")
        .ok_or_else(|| CapError::invalid("missing required field 'document'"))?;
    let mut doc = decode_document(doc_val)?;
    let cmd_val = input
        .get("command")
        .ok_or_else(|| CapError::invalid("missing required field 'command'"))?;
    if cmd_val.as_object().is_none() {
        return Err(CapError::invalid("command must be an object"));
    }
    let kind = cmd_val.req_str("kind")?;
    let block_id = cmd_val.opt_str("block_id")?.unwrap_or("");
    let index = cmd_val.opt_usize("index")?.unwrap_or(0);
    let text = cmd_val.opt_str("text")?.unwrap_or("");
    let level = cmd_val.opt_usize("level")?.unwrap_or(0) as u32;
    let mark = cmd_val.opt_str("mark")?.unwrap_or("");
    let href = cmd_val.opt_str("href")?.unwrap_or("");
    let language = cmd_val.opt_str("language")?.unwrap_or("");

    let changed = apply_command(
        &mut doc, kind, block_id, index, text, level, mark, href, language,
    )?;
    canonicalize_document(&mut doc);

    out.begin_obj();
    out.key("document");
    write_document(&doc, out);
    out.field_bool("changed", changed);
    out.field_str("normalized_kind", kind);
    out.end_obj();
    Ok(())
}

fn handle_validate_range(input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    let doc_val = input
        .get("document")
        .ok_or_else(|| CapError::invalid("missing required field 'document'"))?;
    let doc = decode_document(doc_val)?;
    let expected_rev = input.opt_str("revision")?.unwrap_or("");
    let range = input
        .get("range")
        .ok_or_else(|| CapError::invalid("missing required field 'range'"))?;
    if range.as_object().is_none() {
        return Err(CapError::invalid("range must be an object"));
    }
    let range_rev = range.req_str("revision")?;
    let start = range
        .get("start")
        .ok_or_else(|| CapError::invalid("missing range.start"))?;
    let end = range
        .get("end")
        .ok_or_else(|| CapError::invalid("missing range.end"))?;
    let start_node = start.req_str("node")?;
    let start_offset = start.req_usize("offset")?;
    let end_node = end.req_str("node")?;
    let end_offset = end.req_usize("offset")?;

    let (valid, quote) = validate_range_in_doc(
        &doc,
        expected_rev,
        range_rev,
        start_node,
        start_offset,
        end_node,
        end_offset,
    );
    out.begin_obj();
    out.field_bool("valid", valid);
    out.field_str("text", &quote);
    out.end_obj();
    Ok(())
}

pub fn parse_plain(source: &str) -> Result<ParseOutcome, CapError> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(CapError::budget("source exceeds MAX_SOURCE_BYTES"));
    }
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = Vec::new();
    for (idx, chunk) in normalized.split("\n\n").enumerate() {
        if blocks.len() >= MAX_BLOCKS {
            return Err(CapError::budget("block count exceeds MAX_BLOCKS"));
        }
        let id = format!("b{}", idx + 1);
        let text = chunk.to_owned();
        let inline = DocInline {
            id: format!("{id}-i1"),
            kind: "text".to_owned(),
            text: text.clone(),
            marks: Vec::new(),
            key: String::new(),
            alt: String::new(),
        };
        blocks.push(DocBlock {
            id,
            kind: "paragraph".to_owned(),
            level: 0,
            start: 0,
            language: String::new(),
            text,
            inlines: vec![inline],
            items: Vec::new(),
            rows: Vec::new(),
        });
    }
    if blocks.is_empty() {
        blocks.push(empty_paragraph("b1"));
    }
    let mut doc = DocDocument {
        blocks,
        outline: Vec::new(),
    };
    canonicalize_document(&mut doc);
    Ok(ParseOutcome {
        document: doc,
        warnings: Vec::new(),
        omitted_warnings: 0,
    })
}

pub fn parse_markdown(source: &str, allow_references: bool) -> Result<ParseOutcome, CapError> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(CapError::budget("source exceeds MAX_SOURCE_BYTES"));
    }
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut blocks = Vec::new();
    let mut warnings = WarningSink::new();
    let mut i = 0usize;

    while i < lines.len() {
        let line_no = i + 1;
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if blocks.len() >= MAX_BLOCKS {
            return Err(CapError::budget("block count exceeds MAX_BLOCKS"));
        }
        let bid = format!("b{}", blocks.len() + 1);

        // Fenced code block
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim().to_owned();
            i += 1;
            let mut body = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                body.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            let code_text = body.join("\n");
            blocks.push(DocBlock {
                id: bid,
                kind: "code_block".to_owned(),
                level: 0,
                start: 0,
                language: lang,
                text: code_text,
                inlines: Vec::new(),
                items: Vec::new(),
                rows: Vec::new(),
            });
            continue;
        }

        // Horizontal rule
        if is_horizontal_rule(trimmed) {
            blocks.push(DocBlock {
                id: bid,
                kind: "horizontal_rule".to_owned(),
                level: 0,
                start: 0,
                language: String::new(),
                text: String::new(),
                inlines: Vec::new(),
                items: Vec::new(),
                rows: Vec::new(),
            });
            i += 1;
            continue;
        }

        // ATX Heading
        if let Some((level, heading_text)) = parse_heading(trimmed) {
            let inlines =
                parse_inlines(heading_text, &bid, line_no, allow_references, &mut warnings)?;
            let plain = flatten_inlines(&inlines);
            blocks.push(DocBlock {
                id: bid,
                kind: "heading".to_owned(),
                level,
                start: 0,
                language: String::new(),
                text: plain,
                inlines,
                items: Vec::new(),
                rows: Vec::new(),
            });
            i += 1;
            continue;
        }

        // Blockquote
        if trimmed.starts_with('>') {
            let mut quote_lines = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(after) = t.strip_prefix('>') {
                    quote_lines.push(after.strip_prefix(' ').unwrap_or(after));
                    i += 1;
                } else {
                    break;
                }
            }
            let joined = quote_lines.join("\n");
            let inlines = parse_inlines(&joined, &bid, line_no, allow_references, &mut warnings)?;
            let plain = flatten_inlines(&inlines);
            blocks.push(DocBlock {
                id: bid,
                kind: "blockquote".to_owned(),
                level: 0,
                start: 0,
                language: String::new(),
                text: plain,
                inlines,
                items: Vec::new(),
                rows: Vec::new(),
            });
            continue;
        }

        // Task list (`- [ ] ` or `- [x] `)
        if parse_task_item(trimmed).is_some() {
            let mut items = Vec::new();
            while i < lines.len() {
                if let Some((checked, text)) = parse_task_item(lines[i].trim()) {
                    if items.len() >= MAX_ITEMS_PER_LIST {
                        return Err(CapError::budget("list items exceed MAX_ITEMS_PER_LIST"));
                    }
                    items.push(DocListItem {
                        id: format!("{bid}-t{}", items.len() + 1),
                        text: text.to_owned(),
                        checked,
                    });
                    i += 1;
                } else {
                    break;
                }
            }
            let plain = items
                .iter()
                .map(|it| it.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            blocks.push(DocBlock {
                id: bid,
                kind: "task_list".to_owned(),
                level: 0,
                start: 0,
                language: String::new(),
                text: plain,
                inlines: Vec::new(),
                items,
                rows: Vec::new(),
            });
            continue;
        }

        // Bullet list
        if parse_bullet_item(trimmed).is_some() {
            let mut items = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if parse_task_item(t).is_some() {
                    break;
                }
                if let Some(text) = parse_bullet_item(t) {
                    if items.len() >= MAX_ITEMS_PER_LIST {
                        return Err(CapError::budget("list items exceed MAX_ITEMS_PER_LIST"));
                    }
                    items.push(DocListItem {
                        id: format!("{bid}-l{}", items.len() + 1),
                        text: text.to_owned(),
                        checked: false,
                    });
                    i += 1;
                } else {
                    break;
                }
            }
            let plain = items
                .iter()
                .map(|it| it.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            blocks.push(DocBlock {
                id: bid,
                kind: "bullet_list".to_owned(),
                level: 0,
                start: 0,
                language: String::new(),
                text: plain,
                inlines: Vec::new(),
                items,
                rows: Vec::new(),
            });
            continue;
        }

        // Ordered list
        if let Some((start_num, _)) = parse_ordered_item(trimmed) {
            let mut items = Vec::new();
            while i < lines.len() {
                if let Some((_, text)) = parse_ordered_item(lines[i].trim()) {
                    if items.len() >= MAX_ITEMS_PER_LIST {
                        return Err(CapError::budget("list items exceed MAX_ITEMS_PER_LIST"));
                    }
                    items.push(DocListItem {
                        id: format!("{bid}-o{}", items.len() + 1),
                        text: text.to_owned(),
                        checked: false,
                    });
                    i += 1;
                } else {
                    break;
                }
            }
            let plain = items
                .iter()
                .map(|it| it.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            blocks.push(DocBlock {
                id: bid,
                kind: "ordered_list".to_owned(),
                level: 0,
                start: start_num.max(1),
                language: String::new(),
                text: plain,
                inlines: Vec::new(),
                items,
                rows: Vec::new(),
            });
            continue;
        }

        // GFM Table
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1].trim()) {
            let header_cells = split_table_row(trimmed);
            let col_count = header_cells.len().min(MAX_TABLE_COLS);
            if header_cells.len() > MAX_TABLE_COLS {
                warnings.push("table_irregular", line_no, 1);
            }
            let mut rows = Vec::new();
            rows.push(DocTableRow {
                header: true,
                cells: header_cells.into_iter().take(col_count).collect(),
            });
            i += 2;
            while i < lines.len() {
                let row_trimmed = lines[i].trim();
                if row_trimmed.is_empty() || !row_trimmed.contains('|') {
                    break;
                }
                if rows.len() >= MAX_TABLE_ROWS {
                    return Err(CapError::budget("table rows exceed MAX_TABLE_ROWS"));
                }
                let mut cells = split_table_row(row_trimmed);
                if cells.len() != col_count {
                    warnings.push("table_irregular", i + 1, 1);
                }
                cells.resize(col_count, String::new());
                rows.push(DocTableRow {
                    header: false,
                    cells,
                });
                i += 1;
            }
            let plain = rows
                .iter()
                .map(|r| r.cells.join(" | "))
                .collect::<Vec<_>>()
                .join("\n");
            blocks.push(DocBlock {
                id: bid,
                kind: "table".to_owned(),
                level: 0,
                start: 0,
                language: String::new(),
                text: plain,
                inlines: Vec::new(),
                items: Vec::new(),
                rows,
            });
            continue;
        }

        // Raw HTML block warning (sanitized as plain text, never rendered as raw HTML)
        if looks_like_raw_html(trimmed) {
            warnings.push("raw_html", line_no, 1);
        }

        // Paragraph (accumulates until blank line or block boundary)
        let mut para_lines = Vec::new();
        while i < lines.len() {
            let cur = lines[i];
            let cur_trimmed = cur.trim();
            if cur_trimmed.is_empty() {
                break;
            }
            if !para_lines.is_empty()
                && (cur_trimmed.starts_with("```")
                    || is_horizontal_rule(cur_trimmed)
                    || parse_heading(cur_trimmed).is_some()
                    || cur_trimmed.starts_with('>')
                    || parse_task_item(cur_trimmed).is_some()
                    || parse_bullet_item(cur_trimmed).is_some()
                    || parse_ordered_item(cur_trimmed).is_some())
            {
                break;
            }
            if looks_like_raw_html(cur_trimmed) && !para_lines.is_empty() {
                warnings.push("raw_html", i + 1, 1);
            }
            para_lines.push(cur);
            i += 1;
        }
        let joined = para_lines.join("\n");
        let inlines = parse_inlines(&joined, &bid, line_no, allow_references, &mut warnings)?;
        let plain = flatten_inlines(&inlines);
        blocks.push(DocBlock {
            id: bid,
            kind: "paragraph".to_owned(),
            level: 0,
            start: 0,
            language: String::new(),
            text: plain,
            inlines,
            items: Vec::new(),
            rows: Vec::new(),
        });
    }

    if blocks.is_empty() {
        blocks.push(empty_paragraph("b1"));
    }

    let mut doc = DocDocument {
        blocks,
        outline: Vec::new(),
    };
    canonicalize_document(&mut doc);

    Ok(ParseOutcome {
        document: doc,
        warnings: warnings.items,
        omitted_warnings: warnings.omitted,
    })
}

fn empty_paragraph(id: &str) -> DocBlock {
    DocBlock {
        id: id.to_owned(),
        kind: "paragraph".to_owned(),
        level: 0,
        start: 0,
        language: String::new(),
        text: String::new(),
        inlines: vec![DocInline {
            id: format!("{id}-i1"),
            kind: "text".to_owned(),
            text: String::new(),
            marks: Vec::new(),
            key: String::new(),
            alt: String::new(),
        }],
        items: Vec::new(),
        rows: Vec::new(),
    }
}

fn is_horizontal_rule(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 3 {
        return false;
    }
    let ch = bytes[0];
    if !matches!(ch, b'-' | b'*' | b'_') {
        return false;
    }
    let mut count = 0usize;
    for &b in bytes {
        if b == ch {
            count += 1;
        } else if b != b' ' {
            return false;
        }
    }
    count >= 3
}

fn parse_heading(s: &str) -> Option<(u32, &str)> {
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = s.get(hashes..)?;
    if rest.is_empty() {
        return Some((hashes as u32, ""));
    }
    let after = rest.strip_prefix(' ')?;
    Some((hashes as u32, after.trim_end_matches('#').trim()))
}

fn parse_task_item(s: &str) -> Option<(bool, &str)> {
    let rest = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))?;
    if let Some(after) = rest.strip_prefix("[ ] ") {
        Some((false, after))
    } else if let Some(after) = rest
        .strip_prefix("[x] ")
        .or_else(|| rest.strip_prefix("[X] "))
    {
        Some((true, after))
    } else if rest == "[ ]" {
        Some((false, ""))
    } else if rest == "[x]" || rest == "[X]" {
        Some((true, ""))
    } else {
        None
    }
}

fn parse_bullet_item(s: &str) -> Option<&str> {
    s.strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))
}

fn parse_ordered_item(s: &str) -> Option<(u32, &str)> {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let rest = s.get(digits..)?;
    let text = rest.strip_prefix(". ")?;
    let num = s.get(..digits)?.parse::<u32>().ok()?;
    Some((num, text))
}

fn is_table_separator(s: &str) -> bool {
    if !s.contains('-') {
        return false;
    }
    let cells = split_table_row(s);
    !cells.is_empty()
        && cells.iter().all(|c| {
            let t = c.trim();
            !t.is_empty()
                && t.bytes().all(|b| matches!(b, b'-' | b':'))
                && t.bytes().filter(|&b| b == b'-').count() >= 3
        })
}

fn split_table_row(s: &str) -> Vec<String> {
    let inner = s
        .strip_prefix('|')
        .unwrap_or(s)
        .strip_suffix('|')
        .unwrap_or(s.strip_prefix('|').unwrap_or(s));
    inner.split('|').map(|c| c.trim().to_owned()).collect()
}

fn looks_like_raw_html(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('<') else {
        return false;
    };
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    rest.bytes().next().is_some_and(|b| b.is_ascii_alphabetic()) && s.contains('>')
}

fn is_safe_href(href: &str) -> bool {
    let trimmed = href.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return false;
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    if trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with('/')
        || trimmed.starts_with('#')
    {
        return !trimmed.starts_with("//");
    }
    false
}

fn parse_inlines(
    input: &str,
    block_id: &str,
    line_no: usize,
    allow_references: bool,
    warnings: &mut WarningSink,
) -> Result<Vec<DocInline>, CapError> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;

    let flush_text = |buf: &mut String, out: &mut Vec<DocInline>| -> Result<(), CapError> {
        if !buf.is_empty() {
            if out.len() >= MAX_INLINES_PER_BLOCK {
                return Err(CapError::budget(
                    "inline count exceeds MAX_INLINES_PER_BLOCK",
                ));
            }
            let text = std::mem::take(buf);
            out.push(DocInline {
                id: format!("{block_id}-i{}", out.len() + 1),
                kind: "text".to_owned(),
                text,
                marks: Vec::new(),
                key: String::new(),
                alt: String::new(),
            });
        }
        Ok(())
    };

    while i < bytes.len() {
        let rest = &input[i..];

        // Hard break: trailing two spaces + newline, or `\` + newline
        if let Some(after) = rest
            .strip_prefix("  \n")
            .or_else(|| rest.strip_prefix("\\\n"))
        {
            flush_text(&mut buf, &mut out)?;
            if out.len() >= MAX_INLINES_PER_BLOCK {
                return Err(CapError::budget(
                    "inline count exceeds MAX_INLINES_PER_BLOCK",
                ));
            }
            out.push(DocInline {
                id: format!("{block_id}-i{}", out.len() + 1),
                kind: "hard_break".to_owned(),
                text: String::new(),
                marks: Vec::new(),
                key: String::new(),
                alt: String::new(),
            });
            i = input.len() - after.len();
            continue;
        }

        // Inline code: `...`
        if let Some(after_tick) = rest.strip_prefix('`')
            && let Some(end) = after_tick.find('`')
        {
            flush_text(&mut buf, &mut out)?;
            if out.len() >= MAX_INLINES_PER_BLOCK {
                return Err(CapError::budget(
                    "inline count exceeds MAX_INLINES_PER_BLOCK",
                ));
            }
            out.push(DocInline {
                id: format!("{block_id}-i{}", out.len() + 1),
                kind: "text".to_owned(),
                text: after_tick[..end].to_owned(),
                marks: vec![DocMark {
                    kind: "code".to_owned(),
                    href: String::new(),
                }],
                key: String::new(),
                alt: String::new(),
            });
            i += 1 + end + 1;
            continue;
        }

        // Strong: **...**
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            flush_text(&mut buf, &mut out)?;
            if out.len() >= MAX_INLINES_PER_BLOCK {
                return Err(CapError::budget(
                    "inline count exceeds MAX_INLINES_PER_BLOCK",
                ));
            }
            out.push(DocInline {
                id: format!("{block_id}-i{}", out.len() + 1),
                kind: "text".to_owned(),
                text: after[..end].to_owned(),
                marks: vec![DocMark {
                    kind: "strong".to_owned(),
                    href: String::new(),
                }],
                key: String::new(),
                alt: String::new(),
            });
            i += 2 + end + 2;
            continue;
        }

        // Strike: ~~...~~
        if let Some(after) = rest.strip_prefix("~~")
            && let Some(end) = after.find("~~")
            && end > 0
        {
            flush_text(&mut buf, &mut out)?;
            if out.len() >= MAX_INLINES_PER_BLOCK {
                return Err(CapError::budget(
                    "inline count exceeds MAX_INLINES_PER_BLOCK",
                ));
            }
            out.push(DocInline {
                id: format!("{block_id}-i{}", out.len() + 1),
                kind: "text".to_owned(),
                text: after[..end].to_owned(),
                marks: vec![DocMark {
                    kind: "strike".to_owned(),
                    href: String::new(),
                }],
                key: String::new(),
                alt: String::new(),
            });
            i += 2 + end + 2;
            continue;
        }

        // Emphasis: *...*
        if let Some(after) = rest.strip_prefix('*')
            && !after.starts_with('*')
            && let Some(end) = after.find('*')
            && end > 0
        {
            flush_text(&mut buf, &mut out)?;
            if out.len() >= MAX_INLINES_PER_BLOCK {
                return Err(CapError::budget(
                    "inline count exceeds MAX_INLINES_PER_BLOCK",
                ));
            }
            out.push(DocInline {
                id: format!("{block_id}-i{}", out.len() + 1),
                kind: "text".to_owned(),
                text: after[..end].to_owned(),
                marks: vec![DocMark {
                    kind: "emphasis".to_owned(),
                    href: String::new(),
                }],
                key: String::new(),
                alt: String::new(),
            });
            i += 1 + end + 1;
            continue;
        }

        // Reference: [[key]] or [[key|label]]
        if let Some(after) = rest.strip_prefix("[[")
            && let Some(end) = after.find("]]")
        {
            let inner = &after[..end];
            if allow_references && !inner.trim().is_empty() {
                flush_text(&mut buf, &mut out)?;
                if out.len() >= MAX_INLINES_PER_BLOCK {
                    return Err(CapError::budget(
                        "inline count exceeds MAX_INLINES_PER_BLOCK",
                    ));
                }
                let (key, label) = match inner.split_once('|') {
                    Some((k, l)) => (k.trim(), l.trim()),
                    None => (inner.trim(), inner.trim()),
                };
                out.push(DocInline {
                    id: format!("{block_id}-i{}", out.len() + 1),
                    kind: "reference".to_owned(),
                    text: label.to_owned(),
                    marks: Vec::new(),
                    key: key.to_owned(),
                    alt: String::new(),
                });
            } else {
                warnings.push("reference_invalid", line_no, i + 1);
                buf.push_str(inner);
            }
            i += 2 + end + 2;
            continue;
        }

        // Image: ![alt](key)
        if let Some(after) = rest.strip_prefix("![")
            && let Some(close_alt) = after.find("](")
            && let Some(close_url) = after[close_alt + 2..].find(')')
        {
            let alt = &after[..close_alt];
            let key = after[close_alt + 2..close_alt + 2 + close_url].trim();
            if key.is_empty() || key.contains("://") && !key.starts_with("https://") {
                warnings.push("image_rejected", line_no, i + 1);
                buf.push_str(alt);
            } else {
                flush_text(&mut buf, &mut out)?;
                if out.len() >= MAX_INLINES_PER_BLOCK {
                    return Err(CapError::budget(
                        "inline count exceeds MAX_INLINES_PER_BLOCK",
                    ));
                }
                out.push(DocInline {
                    id: format!("{block_id}-i{}", out.len() + 1),
                    kind: "image".to_owned(),
                    text: String::new(),
                    marks: Vec::new(),
                    key: key.to_owned(),
                    alt: alt.to_owned(),
                });
            }
            i += 2 + close_alt + 2 + close_url + 1;
            continue;
        }

        // Link: [label](href)
        if let Some(after) = rest.strip_prefix('[')
            && let Some(close_label) = after.find("](")
            && let Some(close_url) = after[close_label + 2..].find(')')
        {
            let label = &after[..close_label];
            let href = after[close_label + 2..close_label + 2 + close_url].trim();
            flush_text(&mut buf, &mut out)?;
            if out.len() >= MAX_INLINES_PER_BLOCK {
                return Err(CapError::budget(
                    "inline count exceeds MAX_INLINES_PER_BLOCK",
                ));
            }
            if is_safe_href(href) {
                out.push(DocInline {
                    id: format!("{block_id}-i{}", out.len() + 1),
                    kind: "text".to_owned(),
                    text: label.to_owned(),
                    marks: vec![DocMark {
                        kind: "link".to_owned(),
                        href: href.to_owned(),
                    }],
                    key: String::new(),
                    alt: String::new(),
                });
            } else {
                warnings.push("link_rejected", line_no, i + 1);
                out.push(DocInline {
                    id: format!("{block_id}-i{}", out.len() + 1),
                    kind: "text".to_owned(),
                    text: label.to_owned(),
                    marks: Vec::new(),
                    key: String::new(),
                    alt: String::new(),
                });
            }
            i += 1 + close_label + 2 + close_url + 1;
            continue;
        }

        // Advance one UTF-8 scalar
        let Some(ch) = rest.chars().next() else {
            break;
        };
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush_text(&mut buf, &mut out)?;
    if out.is_empty() {
        out.push(DocInline {
            id: format!("{block_id}-i1"),
            kind: "text".to_owned(),
            text: String::new(),
            marks: Vec::new(),
            key: String::new(),
            alt: String::new(),
        });
    }
    Ok(out)
}

fn flatten_inlines(inlines: &[DocInline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline.kind.as_str() {
            "hard_break" => out.push('\n'),
            "image" => out.push_str(&inline.alt),
            _ => out.push_str(&inline.text),
        }
    }
    out
}

pub fn export_markdown(doc: &DocDocument, allow_references: bool) -> String {
    let mut parts = Vec::new();
    for block in &doc.blocks {
        match block.kind.as_str() {
            "heading" => {
                let lvl = block.level.clamp(1, 6) as usize;
                let hashes = "#".repeat(lvl);
                let body = export_inlines_markdown(&block.inlines, &block.text, allow_references);
                parts.push(format!("{hashes} {body}"));
            }
            "paragraph" => {
                parts.push(export_inlines_markdown(
                    &block.inlines,
                    &block.text,
                    allow_references,
                ));
            }
            "blockquote" => {
                let body = export_inlines_markdown(&block.inlines, &block.text, allow_references);
                let quoted = body
                    .split('\n')
                    .map(|l| format!("> {l}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                parts.push(quoted);
            }
            "bullet_list" => {
                let lines = block
                    .items
                    .iter()
                    .map(|it| format!("- {}", it.text))
                    .collect::<Vec<_>>()
                    .join("\n");
                parts.push(lines);
            }
            "ordered_list" => {
                let start = block.start.max(1);
                let lines = block
                    .items
                    .iter()
                    .enumerate()
                    .map(|(idx, it)| format!("{}. {}", start as usize + idx, it.text))
                    .collect::<Vec<_>>()
                    .join("\n");
                parts.push(lines);
            }
            "task_list" => {
                let lines = block
                    .items
                    .iter()
                    .map(|it| {
                        let box_str = if it.checked { "[x]" } else { "[ ]" };
                        format!("- {box_str} {}", it.text)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                parts.push(lines);
            }
            "code_block" => {
                parts.push(format!("```{}\n{}\n```", block.language, block.text));
            }
            "horizontal_rule" | "thematic_break" => {
                parts.push("---".to_owned());
            }
            "table" => {
                let mut lines = Vec::new();
                for (ridx, row) in block.rows.iter().enumerate() {
                    lines.push(format!("| {} |", row.cells.join(" | ")));
                    if ridx == 0 {
                        let sep = row
                            .cells
                            .iter()
                            .map(|_| "---")
                            .collect::<Vec<_>>()
                            .join(" | ");
                        lines.push(format!("| {sep} |"));
                    }
                }
                parts.push(lines.join("\n"));
            }
            _ => {
                parts.push(block.text.clone());
            }
        }
    }
    parts.join("\n\n")
}

fn export_inlines_markdown(
    inlines: &[DocInline],
    fallback_text: &str,
    allow_references: bool,
) -> String {
    if inlines.is_empty() {
        return fallback_text.to_owned();
    }
    let mut out = String::new();
    for inline in inlines {
        match inline.kind.as_str() {
            "hard_break" => out.push_str("  \n"),
            "image" => {
                out.push_str(&format!("![{}]({})", inline.alt, inline.key));
            }
            "reference" => {
                if allow_references && !inline.key.is_empty() {
                    if inline.text.is_empty() || inline.text == inline.key {
                        out.push_str(&format!("[[{}]]", inline.key));
                    } else {
                        out.push_str(&format!("[[{}|{}]]", inline.key, inline.text));
                    }
                } else {
                    out.push_str(&inline.text);
                }
            }
            _ => {
                let mut seg = inline.text.clone();
                for mark in &inline.marks {
                    match mark.kind.as_str() {
                        "code" => seg = format!("`{seg}`"),
                        "strong" => seg = format!("**{seg}**"),
                        "emphasis" => seg = format!("*{seg}*"),
                        "strike" => seg = format!("~~{seg}~~"),
                        "link" if is_safe_href(&mark.href) => {
                            seg = format!("[{seg}]({})", mark.href);
                        }
                        _ => {}
                    }
                }
                out.push_str(&seg);
            }
        }
    }
    out
}

pub fn export_plain(doc: &DocDocument) -> String {
    let mut parts = Vec::new();
    for block in &doc.blocks {
        match block.kind.as_str() {
            "horizontal_rule" | "thematic_break" => {}
            "bullet_list" | "ordered_list" | "task_list" => {
                let joined = block
                    .items
                    .iter()
                    .map(|it| it.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                if !joined.is_empty() {
                    parts.push(joined);
                }
            }
            "table" => {
                let joined = block
                    .rows
                    .iter()
                    .map(|r| r.cells.join("\t"))
                    .collect::<Vec<_>>()
                    .join("\n");
                if !joined.is_empty() {
                    parts.push(joined);
                }
            }
            _ => {
                let text = if block.inlines.is_empty() {
                    block.text.clone()
                } else {
                    flatten_inlines(&block.inlines)
                };
                parts.push(text);
            }
        }
    }
    parts.join("\n\n")
}

#[allow(clippy::too_many_arguments)]
fn apply_command(
    doc: &mut DocDocument,
    kind: &str,
    block_id: &str,
    index: usize,
    text: &str,
    level: u32,
    mark: &str,
    href: &str,
    language: &str,
) -> Result<bool, CapError> {
    match kind {
        "normalize_document" => Ok(true),
        "set_block_text" => {
            let Some(block) = doc.blocks.iter_mut().find(|b| b.id == block_id) else {
                return Err(CapError::invalid("unknown block_id"));
            };
            let clean: String = text
                .chars()
                .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
                .collect();
            if block.kind == "code_block" {
                let changed = block.text != clean;
                block.text = clean;
                return Ok(changed);
            }
            let mut sink = WarningSink::new();
            let inlines = parse_inlines(&clean, &block.id, 1, true, &mut sink)?;
            let plain = flatten_inlines(&inlines);
            let changed = block.text != plain || block.inlines != inlines;
            block.text = plain;
            block.inlines = inlines;
            Ok(changed)
        }
        "set_heading" => {
            let Some(block) = doc.blocks.iter_mut().find(|b| b.id == block_id) else {
                return Err(CapError::invalid("unknown block_id"));
            };
            if level == 0 {
                let changed = block.kind != "paragraph" || block.level != 0;
                block.kind = "paragraph".to_owned();
                block.level = 0;
                Ok(changed)
            } else {
                let clamped = level.clamp(1, 6);
                let changed = block.kind != "heading" || block.level != clamped;
                block.kind = "heading".to_owned();
                block.level = clamped;
                Ok(changed)
            }
        }
        "set_paragraph" => {
            let Some(block) = doc.blocks.iter_mut().find(|b| b.id == block_id) else {
                return Err(CapError::invalid("unknown block_id"));
            };
            let changed = block.kind != "paragraph" || block.level != 0;
            block.kind = "paragraph".to_owned();
            block.level = 0;
            Ok(changed)
        }
        "toggle_mark" => {
            if !matches!(mark, "strong" | "emphasis" | "strike" | "code") {
                return Err(CapError::invalid(
                    "mark must be 'strong', 'emphasis', 'strike', or 'code'",
                ));
            }
            let Some(block) = doc.blocks.iter_mut().find(|b| b.id == block_id) else {
                return Err(CapError::invalid("unknown block_id"));
            };
            if block.inlines.is_empty() {
                block.inlines.push(DocInline {
                    id: format!("{}-i1", block.id),
                    kind: "text".to_owned(),
                    text: block.text.clone(),
                    marks: Vec::new(),
                    key: String::new(),
                    alt: String::new(),
                });
            }
            let all_have = block
                .inlines
                .iter()
                .filter(|inln| inln.kind == "text")
                .all(|inln| inln.marks.iter().any(|m| m.kind == mark));
            for inln in &mut block.inlines {
                if inln.kind != "text" {
                    continue;
                }
                if all_have {
                    inln.marks.retain(|m| m.kind != mark);
                } else if !inln.marks.iter().any(|m| m.kind == mark) {
                    inln.marks.push(DocMark {
                        kind: mark.to_owned(),
                        href: String::new(),
                    });
                }
            }
            Ok(true)
        }
        "set_link" => {
            let Some(block) = doc.blocks.iter_mut().find(|b| b.id == block_id) else {
                return Err(CapError::invalid("unknown block_id"));
            };
            if !href.is_empty() && !is_safe_href(href) {
                return Err(CapError::invalid("disallowed link href"));
            }
            if block.inlines.is_empty()
                && !matches!(
                    block.kind.as_str(),
                    "code_block"
                        | "horizontal_rule"
                        | "bullet_list"
                        | "ordered_list"
                        | "task_list"
                        | "table"
                )
            {
                block.inlines.push(DocInline {
                    id: format!("{}-i1", block.id),
                    kind: "text".to_owned(),
                    text: block.text.clone(),
                    marks: Vec::new(),
                    key: String::new(),
                    alt: String::new(),
                });
            }
            for inln in &mut block.inlines {
                if inln.kind != "text" {
                    continue;
                }
                inln.marks.retain(|m| m.kind != "link");
                if !href.is_empty() {
                    inln.marks.push(DocMark {
                        kind: "link".to_owned(),
                        href: href.trim().to_owned(),
                    });
                }
            }
            Ok(true)
        }
        "toggle_task" => {
            let Some(block) = doc.blocks.iter_mut().find(|b| b.id == block_id) else {
                return Err(CapError::invalid("unknown block_id"));
            };
            if block.kind != "task_list" {
                return Err(CapError::invalid("target block is not a task_list"));
            }
            let Some(item) = block.items.get_mut(index) else {
                return Err(CapError::invalid("task item index out of range"));
            };
            item.checked = !item.checked;
            Ok(true)
        }
        "insert_block" => {
            if doc.blocks.len() >= MAX_BLOCKS {
                return Err(CapError::budget("block count exceeds MAX_BLOCKS"));
            }
            let block_kind = match mark {
                "heading" | "blockquote" | "bullet_list" | "ordered_list" | "task_list"
                | "code_block" | "horizontal_rule" => mark,
                _ => "paragraph",
            };
            let new_id = next_unique_block_id(&doc.blocks);
            let new_block = match block_kind {
                "horizontal_rule" => DocBlock {
                    id: new_id,
                    kind: "horizontal_rule".to_owned(),
                    level: 0,
                    start: 0,
                    language: String::new(),
                    text: String::new(),
                    inlines: Vec::new(),
                    items: Vec::new(),
                    rows: Vec::new(),
                },
                "code_block" => DocBlock {
                    id: new_id,
                    kind: "code_block".to_owned(),
                    level: 0,
                    start: 0,
                    language: language.to_owned(),
                    text: text.to_owned(),
                    inlines: Vec::new(),
                    items: Vec::new(),
                    rows: Vec::new(),
                },
                "bullet_list" | "ordered_list" | "task_list" => DocBlock {
                    id: new_id.clone(),
                    kind: block_kind.to_owned(),
                    level: 0,
                    start: if block_kind == "ordered_list" { 1 } else { 0 },
                    language: String::new(),
                    text: text.to_owned(),
                    inlines: Vec::new(),
                    items: vec![DocListItem {
                        id: format!("{new_id}-i1"),
                        text: text.to_owned(),
                        checked: false,
                    }],
                    rows: Vec::new(),
                },
                _ => {
                    let mut sink = WarningSink::new();
                    let inlines = parse_inlines(text, &new_id, 1, true, &mut sink)?;
                    let plain = flatten_inlines(&inlines);
                    DocBlock {
                        id: new_id,
                        kind: block_kind.to_owned(),
                        level: if block_kind == "heading" {
                            level.clamp(1, 6)
                        } else {
                            0
                        },
                        start: 0,
                        language: String::new(),
                        text: plain,
                        inlines,
                        items: Vec::new(),
                        rows: Vec::new(),
                    }
                }
            };
            if let Some(pos) = doc.blocks.iter().position(|b| b.id == block_id) {
                doc.blocks.insert(pos + 1, new_block);
            } else {
                doc.blocks.push(new_block);
            }
            Ok(true)
        }
        "delete_block" => {
            let Some(pos) = doc.blocks.iter().position(|b| b.id == block_id) else {
                return Err(CapError::invalid("unknown block_id"));
            };
            doc.blocks.remove(pos);
            if doc.blocks.is_empty() {
                doc.blocks.push(empty_paragraph("b1"));
            }
            Ok(true)
        }
        _ => Err(CapError::invalid("unknown document edit command kind")),
    }
}

fn id_is_used(blocks: &[DocBlock], candidate: &str) -> bool {
    blocks.iter().any(|block| {
        block.id == candidate
            || block.inlines.iter().any(|inln| inln.id == candidate)
            || block.items.iter().any(|item| item.id == candidate)
    })
}

fn next_unique_block_id(blocks: &[DocBlock]) -> String {
    let mut n = blocks.len() + 1;
    loop {
        let candidate = format!("b{n}");
        if !id_is_used(blocks, &candidate) {
            return candidate;
        }
        n += 1;
    }
}

fn is_structured_non_inline_block(kind: &str) -> bool {
    matches!(
        kind,
        "code_block"
            | "bullet_list"
            | "ordered_list"
            | "task_list"
            | "table"
            | "horizontal_rule"
            | "thematic_break"
    )
}

fn canonicalize_document(doc: &mut DocDocument) {
    if doc.blocks.is_empty() {
        doc.blocks.push(empty_paragraph("b1"));
    }
    // Strip extraneous inlines and mismatched fields on structured non-inline
    // block kinds before collecting IDs so stale inline IDs never collide with
    // list items or revert edited structured contents.
    for block in &mut doc.blocks {
        if is_structured_non_inline_block(&block.kind) {
            block.inlines.clear();
        }
        match block.kind.as_str() {
            "code_block" => {
                block.items.clear();
                block.rows.clear();
            }
            "horizontal_rule" | "thematic_break" => {
                block.text.clear();
                block.items.clear();
                block.rows.clear();
            }
            "bullet_list" | "ordered_list" | "task_list" => {
                block.rows.clear();
            }
            "table" => {
                block.items.clear();
            }
            _ => {}
        }
    }
    let mut used_ids: Vec<String> = Vec::new();
    for block in &doc.blocks {
        if !block.id.is_empty() {
            used_ids.push(block.id.clone());
        }
        for inln in &block.inlines {
            if !inln.id.is_empty() {
                used_ids.push(inln.id.clone());
            }
        }
        for item in &block.items {
            if !item.id.is_empty() {
                used_ids.push(item.id.clone());
            }
        }
    }
    let mut outline = Vec::new();
    for (idx, block) in doc.blocks.iter_mut().enumerate() {
        if block.id.is_empty() {
            let mut n = idx + 1;
            let assigned = loop {
                let candidate = format!("b{n}");
                if !used_ids.iter().any(|id| id == &candidate) {
                    used_ids.push(candidate.clone());
                    break candidate;
                }
                n += 1;
            };
            block.id = assigned;
        }
        for (i_idx, inln) in block.inlines.iter_mut().enumerate() {
            if inln.id.is_empty() {
                let mut n = i_idx + 1;
                let assigned = loop {
                    let candidate = format!("{}-i{n}", block.id);
                    if !used_ids.iter().any(|id| id == &candidate) {
                        used_ids.push(candidate.clone());
                        break candidate;
                    }
                    n += 1;
                };
                inln.id = assigned;
            }
            inln.marks
                .retain(|m| m.kind != "link" || is_safe_href(&m.href));
        }
        for (it_idx, item) in block.items.iter_mut().enumerate() {
            if item.id.is_empty() {
                let mut n = it_idx + 1;
                let assigned = loop {
                    let candidate = format!("{}-i{n}", block.id);
                    if !used_ids.iter().any(|id| id == &candidate) {
                        used_ids.push(candidate.clone());
                        break candidate;
                    }
                    n += 1;
                };
                item.id = assigned;
            }
        }
        match block.kind.as_str() {
            "code_block" => {
                // `block.text` is authoritative for `code_block`.
            }
            "horizontal_rule" | "thematic_break" => {
                block.text.clear();
            }
            "bullet_list" | "ordered_list" | "task_list" => {
                block.text = block
                    .items
                    .iter()
                    .map(|it| it.text.as_str())
                    .collect::<Vec<_>>()
                    .join(LIST_ITEM_SEPARATOR);
            }
            "table" => {
                if !block.rows.is_empty() {
                    block.text = block
                        .rows
                        .iter()
                        .map(|r| r.cells.join(" | "))
                        .collect::<Vec<_>>()
                        .join(LIST_ITEM_SEPARATOR);
                }
            }
            _ => {
                if !block.inlines.is_empty() {
                    block.text = flatten_inlines(&block.inlines);
                } else if !block.items.is_empty() {
                    block.text = block
                        .items
                        .iter()
                        .map(|it| it.text.as_str())
                        .collect::<Vec<_>>()
                        .join(LIST_ITEM_SEPARATOR);
                } else if !block.rows.is_empty() && block.text.is_empty() {
                    block.text = block
                        .rows
                        .iter()
                        .map(|r| r.cells.join(" | "))
                        .collect::<Vec<_>>()
                        .join(LIST_ITEM_SEPARATOR);
                }
            }
        }
        if block.kind == "heading" {
            block.level = block.level.clamp(1, 6);
            outline.push(DocHeading {
                node: block.id.clone(),
                level: block.level,
                text: block.text.clone(),
            });
        }
    }
    doc.outline = outline;
}

const BLOCK_SEPARATOR: &str = "\n\n";
const LIST_ITEM_SEPARATOR: &str = "\n";

/// Canonical single-pass logical text traversal over a `DocDocument`.
///
/// Every block's text is emitted exactly once in document order, separated by
/// `BLOCK_SEPARATOR` (`"\n\n"`). Inline nodes (for inline-bearing blocks) and
/// list-item nodes (for list blocks) record sub-spans within their owning
/// block's span, while the block itself records the full enclosing span so
/// block, inline, and list-item addresses resolve against the exact same
/// Unicode scalar (`char`) coordinate space without double-counting text.
struct LogicalDocument<'a> {
    chars: Vec<char>,
    /// Addressable node spans `(id, (start, end))` in document traversal order.
    spans: Vec<(&'a str, (usize, usize))>,
}

impl<'a> LogicalDocument<'a> {
    fn from_doc(doc: &'a DocDocument) -> Self {
        let mut chars = Vec::new();
        let mut spans: Vec<(&'a str, (usize, usize))> = Vec::new();

        for (block_idx, block) in doc.blocks.iter().enumerate() {
            if block_idx > 0 {
                chars.extend(BLOCK_SEPARATOR.chars());
            }
            let block_start = chars.len();
            if !is_structured_non_inline_block(&block.kind) && !block.inlines.is_empty() {
                for inln in &block.inlines {
                    let inln_start = chars.len();
                    match inln.kind.as_str() {
                        "hard_break" => chars.push('\n'),
                        "image" => chars.extend(inln.alt.chars()),
                        _ => chars.extend(inln.text.chars()),
                    }
                    let inln_end = chars.len();
                    if !inln.id.is_empty() {
                        spans.push((inln.id.as_str(), (inln_start, inln_end)));
                    }
                }
            } else if matches!(
                block.kind.as_str(),
                "bullet_list" | "ordered_list" | "task_list"
            ) || (!is_structured_non_inline_block(&block.kind) && !block.items.is_empty())
            {
                for (item_idx, item) in block.items.iter().enumerate() {
                    if item_idx > 0 {
                        chars.extend(LIST_ITEM_SEPARATOR.chars());
                    }
                    let item_start = chars.len();
                    chars.extend(item.text.chars());
                    let item_end = chars.len();
                    if !item.id.is_empty() {
                        spans.push((item.id.as_str(), (item_start, item_end)));
                    }
                }
            } else {
                chars.extend(block.text.chars());
            }
            let block_end = chars.len();
            if !block.id.is_empty() {
                spans.push((block.id.as_str(), (block_start, block_end)));
            }
        }

        Self { chars, spans }
    }

    fn resolve_position(&self, node: &str, offset: usize) -> Option<usize> {
        let mut found: Option<(usize, usize)> = None;
        for &(id, span) in &self.spans {
            if id == node {
                if found.is_some() {
                    return None;
                }
                found = Some(span);
            }
        }
        let (start, end) = found?;
        if offset > end.saturating_sub(start) {
            return None;
        }
        Some(start + offset)
    }
}

fn validate_range_in_doc(
    doc: &DocDocument,
    expected_rev: &str,
    range_rev: &str,
    start_node: &str,
    start_offset: usize,
    end_node: &str,
    end_offset: usize,
) -> (bool, String) {
    if !expected_rev.is_empty() && expected_rev != range_rev {
        return (false, String::new());
    }
    let logical = LogicalDocument::from_doc(doc);
    let Some(start_pos) = logical.resolve_position(start_node, start_offset) else {
        return (false, String::new());
    };
    let Some(end_pos) = logical.resolve_position(end_node, end_offset) else {
        return (false, String::new());
    };
    if start_pos >= end_pos {
        return (false, String::new());
    }
    let quote: String = logical.chars[start_pos..end_pos].iter().collect();
    (true, quote)
}

fn decode_document(val: &JsonVal) -> Result<DocDocument, CapError> {
    if val.as_object().is_none() {
        return Err(CapError::invalid("document must be an object"));
    }
    let blocks_arr = val.req_array("blocks")?;
    if blocks_arr.len() > MAX_BLOCKS {
        return Err(CapError::budget("blocks exceeds MAX_BLOCKS"));
    }
    let mut blocks = Vec::with_capacity(blocks_arr.len());
    for b in blocks_arr {
        if b.as_object().is_none() {
            return Err(CapError::invalid("each block must be an object"));
        }
        let id = b.req_str("id")?.to_owned();
        let kind = b.req_str("kind")?.to_owned();
        let level = b.opt_usize("level")?.unwrap_or(0) as u32;
        let start = b.opt_usize("start")?.unwrap_or(0) as u32;
        let language = b.opt_str("language")?.unwrap_or("").to_owned();
        let text = b.opt_str("text")?.unwrap_or("").to_owned();

        let mut inlines = Vec::new();
        if let Some(arr) = b.get("inlines").and_then(JsonVal::as_array) {
            if arr.len() > MAX_INLINES_PER_BLOCK {
                return Err(CapError::budget("inlines exceeds MAX_INLINES_PER_BLOCK"));
            }
            for iv in arr {
                let mut marks = Vec::new();
                if let Some(marr) = iv.get("marks").and_then(JsonVal::as_array) {
                    for mv in marr {
                        marks.push(DocMark {
                            kind: mv.req_str("kind")?.to_owned(),
                            href: mv.opt_str("href")?.unwrap_or("").to_owned(),
                        });
                    }
                }
                inlines.push(DocInline {
                    id: iv.req_str("id")?.to_owned(),
                    kind: iv.req_str("kind")?.to_owned(),
                    text: iv.opt_str("text")?.unwrap_or("").to_owned(),
                    marks,
                    key: iv.opt_str("key")?.unwrap_or("").to_owned(),
                    alt: iv.opt_str("alt")?.unwrap_or("").to_owned(),
                });
            }
        }

        let mut items = Vec::new();
        if let Some(arr) = b.get("items").and_then(JsonVal::as_array) {
            if arr.len() > MAX_ITEMS_PER_LIST {
                return Err(CapError::budget("items exceeds MAX_ITEMS_PER_LIST"));
            }
            for it in arr {
                items.push(DocListItem {
                    id: it.req_str("id")?.to_owned(),
                    text: it.opt_str("text")?.unwrap_or("").to_owned(),
                    checked: it.opt_bool("checked")?.unwrap_or(false),
                });
            }
        }

        let mut rows = Vec::new();
        if let Some(arr) = b.get("rows").and_then(JsonVal::as_array) {
            if arr.len() > MAX_TABLE_ROWS {
                return Err(CapError::budget("rows exceeds MAX_TABLE_ROWS"));
            }
            for rv in arr {
                let cells_arr = rv.req_array("cells")?;
                if cells_arr.len() > MAX_TABLE_COLS {
                    return Err(CapError::budget("cells exceeds MAX_TABLE_COLS"));
                }
                let mut cells = Vec::with_capacity(cells_arr.len());
                for c in cells_arr {
                    cells.push(
                        c.as_str()
                            .ok_or_else(|| CapError::invalid("table cell must be string"))?
                            .to_owned(),
                    );
                }
                rows.push(DocTableRow {
                    header: rv.opt_bool("header")?.unwrap_or(false),
                    cells,
                });
            }
        }

        blocks.push(DocBlock {
            id,
            kind,
            level,
            start,
            language,
            text,
            inlines,
            items,
            rows,
        });
    }

    let mut doc = DocDocument {
        blocks,
        outline: Vec::new(),
    };
    canonicalize_document(&mut doc);
    Ok(doc)
}

pub fn write_document(doc: &DocDocument, out: &mut JsonWriter) {
    out.begin_obj();
    out.field_arr("blocks");
    for block in &doc.blocks {
        out.begin_obj();
        out.field_str("id", &block.id);
        out.field_str("kind", &block.kind);
        out.field_usize("level", block.level as usize);
        out.field_usize("start", block.start as usize);
        out.field_str("language", &block.language);
        out.field_str("text", &block.text);
        out.field_arr("inlines");
        for inln in &block.inlines {
            out.begin_obj();
            out.field_str("id", &inln.id);
            out.field_str("kind", &inln.kind);
            out.field_str("text", &inln.text);
            out.field_arr("marks");
            for m in &inln.marks {
                out.begin_obj();
                out.field_str("kind", &m.kind);
                out.field_str("href", &m.href);
                out.end_obj();
            }
            out.end_arr();
            out.field_str("key", &inln.key);
            out.field_str("alt", &inln.alt);
            out.end_obj();
        }
        out.end_arr();
        out.field_arr("items");
        for item in &block.items {
            out.begin_obj();
            out.field_str("id", &item.id);
            out.field_str("text", &item.text);
            out.field_bool("checked", item.checked);
            out.end_obj();
        }
        out.end_arr();
        out.field_arr("rows");
        for row in &block.rows {
            out.begin_obj();
            out.field_bool("header", row.header);
            out.field_arr("cells");
            for cell in &row.cells {
                out.val_str(cell);
            }
            out.end_arr();
            out.end_obj();
        }
        out.end_arr();
        out.end_obj();
    }
    out.end_arr();
    out.field_arr("outline");
    for h in &doc.outline {
        out.begin_obj();
        out.field_str("node", &h.node);
        out.field_usize("level", h.level as usize);
        out.field_str("text", &h.text);
        out.end_obj();
    }
    out.end_arr();
    out.end_obj();
}

#[cfg(test)]
mod tests {
    use super::*;
    use layout_cap_abi::{STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, invoke_json_op, parse};

    #[test]
    fn parse_and_export_markdown_roundtrip_over_ordinary_records() {
        let input = r##"{"source":"# Release Plan\n\nShip **safe** docs with `WASM` and [docs](https://example.com).\n\n- [ ] Verify gates\n- [x] Remove doc_engine\n\n| Item | Status |\n| --- | --- |\n| Core | Ready |","format":"markdown","references":true}"##;
        let (rc, out) = invoke_json_op(OP_PARSE_DOCUMENT, input, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "out={out}");
        let parsed = parse(&out).unwrap();
        let doc = parsed.get("document").unwrap();
        let blocks = doc.req_array("blocks").unwrap();
        assert_eq!(blocks.len(), 4);
        assert_eq!(blocks[0].req_str("kind").unwrap(), "heading");
        assert_eq!(blocks[0].req_usize("level").unwrap(), 1);
        assert_eq!(blocks[2].req_str("kind").unwrap(), "task_list");
        assert_eq!(blocks[3].req_str("kind").unwrap(), "table");
        let outline = doc.req_array("outline").unwrap();
        assert_eq!(outline.len(), 1);
        assert_eq!(outline[0].req_str("text").unwrap(), "Release Plan");

        // Export back to Markdown
        let mut export_in = String::from(r#"{"format":"markdown","references":true,"document":"#);
        let mut w = JsonWriter::new();
        let decoded = decode_document(doc).unwrap();
        write_document(&decoded, &mut w);
        export_in.push_str(&w.into_string());
        export_in.push('}');
        let (erc, eout) = invoke_json_op(OP_EXPORT_DOCUMENT, &export_in, handle);
        assert_eq!(erc, STATUS_COMPLETE_OK, "eout={eout}");
        let exported = parse(&eout).unwrap();
        let md = exported.req_str("text").unwrap();
        assert!(md.contains("# Release Plan"));
        assert!(md.contains("**safe**"));
        assert!(md.contains("- [ ] Verify gates"));
        assert!(md.contains("- [x] Remove doc_engine"));
        assert!(md.contains("| Item | Status |"));
    }

    #[test]
    fn unsafe_links_and_raw_html_emit_warnings_and_stay_sanitized() {
        let input = r#"{"source":"<script>alert(1)</script>\n\nClick [bad](javascript:alert(1)).","format":"markdown"}"#;
        let (rc, out) = invoke_json_op(OP_PARSE_DOCUMENT, input, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK);
        let parsed = parse(&out).unwrap();
        let warnings = parsed.req_array("warnings").unwrap();
        assert!(
            warnings
                .iter()
                .any(|w| w.req_str("code").unwrap() == "raw_html")
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.req_str("code").unwrap() == "link_rejected")
        );
        assert!(!out.contains("javascript:"));
    }

    #[test]
    fn normalize_command_toggles_task_and_marks_deterministically() {
        let parsed = parse_markdown("# Title\n\nHello world\n\n- [ ] Ship", false).unwrap();
        let mut w = JsonWriter::new();
        write_document(&parsed.document, &mut w);
        let doc_json = w.into_string();

        let cmd_in = format!(
            r#"{{"document":{doc_json},"command":{{"kind":"toggle_task","block_id":"b3","index":0}}}}"#
        );
        let (rc, out) = invoke_json_op(OP_NORMALIZE_COMMAND, &cmd_in, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "out={out}");
        let val = parse(&out).unwrap();
        assert_eq!(val.opt_bool("changed").unwrap(), Some(true));
        let b3 = &val.get("document").unwrap().req_array("blocks").unwrap()[2];
        assert_eq!(
            b3.req_array("items").unwrap()[0]
                .opt_bool("checked")
                .unwrap(),
            Some(true)
        );

        let bad_in = format!(
            r#"{{"document":{doc_json},"command":{{"kind":"set_link","block_id":"b2","href":"javascript:evil()"}}}}"#
        );
        let (brc, _) = invoke_json_op(OP_NORMALIZE_COMMAND, &bad_in, handle);
        assert_eq!(brc, STATUS_COMPLETE_ERR);
    }

    #[test]
    fn validate_range_checks_revision_and_extracts_quote() {
        let parsed = parse_markdown("# Heading\n\nVerify the rollout checklist.", false).unwrap();
        let mut w = JsonWriter::new();
        write_document(&parsed.document, &mut w);
        let doc_json = w.into_string();

        let ok_in = format!(
            r#"{{"document":{doc_json},"revision":"v1","range":{{"revision":"v1","start":{{"node":"b2-i1","offset":0}},"end":{{"node":"b2-i1","offset":6}}}}}}"#
        );
        let (rc, out) = invoke_json_op(OP_VALIDATE_RANGE, &ok_in, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK);
        let val = parse(&out).unwrap();
        assert_eq!(val.opt_bool("valid").unwrap(), Some(true));
        assert_eq!(val.req_str("text").unwrap(), "Verify");

        let stale_in = format!(
            r#"{{"document":{doc_json},"revision":"v2","range":{{"revision":"v1","start":{{"node":"b2-i1","offset":0}},"end":{{"node":"b2-i1","offset":6}}}}}}"#
        );
        let (rc2, out2) = invoke_json_op(OP_VALIDATE_RANGE, &stale_in, handle);
        assert_eq!(rc2, STATUS_COMPLETE_OK);
        let val2 = parse(&out2).unwrap();
        assert_eq!(val2.opt_bool("valid").unwrap(), Some(false));
    }

    fn doc_to_json(doc: &DocDocument) -> String {
        let mut w = JsonWriter::new();
        write_document(doc, &mut w);
        w.into_string()
    }

    fn run_validate_range(
        doc: &DocDocument,
        expected_rev: &str,
        range_rev: &str,
        start_node: &str,
        start_offset: usize,
        end_node: &str,
        end_offset: usize,
    ) -> (bool, String, String) {
        let doc_json = doc_to_json(doc);
        let req = format!(
            r#"{{"document":{doc_json},"revision":"{expected_rev}","range":{{"revision":"{range_rev}","start":{{"node":"{start_node}","offset":{start_offset}}},"end":{{"node":"{end_node}","offset":{end_offset}}}}}}}"#
        );
        let (rc, out) = invoke_json_op(OP_VALIDATE_RANGE, &req, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "out={out}");
        let val = parse(&out).unwrap();
        (
            val.opt_bool("valid").unwrap().unwrap(),
            val.req_str("text").unwrap().to_owned(),
            out,
        )
    }

    #[test]
    fn validate_range_cross_block_does_not_duplicate_text() {
        let parsed = parse_markdown("Alpha\n\nBeta", false).unwrap();
        let (valid, text, raw) =
            run_validate_range(&parsed.document, "v1", "v1", "b1-i1", 0, "b2-i1", 4);
        assert!(valid, "expected valid range, got raw={raw}");
        assert_eq!(
            text, "Alpha\n\nBeta",
            "cross-block range must not duplicate text; raw={raw}"
        );
    }

    #[test]
    fn validate_range_single_multi_inline_and_mixed_block_inline_endpoints() {
        let parsed = parse_markdown("Hello **bold** world\n\nSecond *italic* line", false).unwrap();
        // Single-inline range inside formatted text
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1-i2", 0, "b1-i2", 4);
        assert!(valid);
        assert_eq!(text, "bold");

        // Multi-inline range within a single block
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1-i1", 3, "b1-i3", 4);
        assert!(valid);
        assert_eq!(text, "lo bold wor");

        // Block-to-block cross-block range
        let (valid, text, _) = run_validate_range(&parsed.document, "v1", "v1", "b1", 6, "b2", 13);
        assert!(valid);
        assert_eq!(text, "bold world\n\nSecond italic");

        // Mixed block start -> inline end (same block)
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1", 0, "b1-i2", 4);
        assert!(valid);
        assert_eq!(text, "Hello bold");

        // Mixed inline start -> block end (same block)
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1-i2", 0, "b1", 16);
        assert!(valid);
        assert_eq!(text, "bold world");

        // Mixed block start -> inline end (cross-block)
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1", 11, "b2-i2", 6);
        assert!(valid);
        assert_eq!(text, "world\n\nSecond italic");

        // Mixed inline start -> block end (cross-block)
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1-i2", 2, "b2", 6);
        assert!(valid);
        assert_eq!(text, "ld world\n\nSecond");
    }

    #[test]
    fn validate_range_handles_hard_breaks_empty_blocks_and_unicode() {
        // Hard break inside a block
        let hb_doc = parse_markdown("Line 1  \nLine 2\n\nNext", false).unwrap();
        let (valid, text, _) =
            run_validate_range(&hb_doc.document, "v1", "v1", "b1-i1", 0, "b1-i3", 6);
        assert!(valid);
        assert_eq!(text, "Line 1\nLine 2");

        let (valid, text, _) =
            run_validate_range(&hb_doc.document, "v1", "v1", "b1-i2", 0, "b1-i2", 1);
        assert!(valid);
        assert_eq!(text, "\n");

        let (valid, text, _) = run_validate_range(&hb_doc.document, "v1", "v1", "b1", 5, "b2", 4);
        assert!(valid);
        assert_eq!(text, "1\nLine 2\n\nNext");

        // Empty block between two non-empty blocks
        let empty_mid = DocDocument {
            blocks: vec![
                parse_markdown("Alpha", false).unwrap().document.blocks[0].clone(),
                empty_paragraph("b2"),
                {
                    let mut b = parse_markdown("Beta", false).unwrap().document.blocks[0].clone();
                    b.id = "b3".to_owned();
                    b.inlines[0].id = "b3-i1".to_owned();
                    b
                },
            ],
            outline: Vec::new(),
        };
        let (valid, text, _) = run_validate_range(&empty_mid, "v1", "v1", "b1-i1", 0, "b3-i1", 4);
        assert!(valid);
        assert_eq!(text, "Alpha\n\n\n\nBeta");

        let (valid, text, _) = run_validate_range(&empty_mid, "v1", "v1", "b1", 0, "b2", 0);
        assert!(valid);
        assert_eq!(text, "Alpha\n\n");

        let (valid, _, _) = run_validate_range(&empty_mid, "v1", "v1", "b2", 0, "b2", 0);
        assert!(!valid, "collapsed empty-block range must be invalid");

        let (valid, _, _) = run_validate_range(&empty_mid, "v1", "v1", "b2", 1, "b3", 1);
        assert!(
            !valid,
            "out-of-bounds offset on empty block must be invalid"
        );

        // Unicode (multi-byte UTF-8, combining/emoji/CJK scalar offsets)
        let uni = parse_markdown("Café 🚀\n\n日本語", false).unwrap();
        let (valid, text, _) =
            run_validate_range(&uni.document, "v1", "v1", "b1-i1", 3, "b2-i1", 2);
        assert!(valid);
        assert_eq!(text, "é 🚀\n\n日本");

        let (valid, text, _) = run_validate_range(&uni.document, "v1", "v1", "b1", 5, "b1", 6);
        assert!(valid);
        assert_eq!(text, "🚀");
    }

    #[test]
    fn validate_range_rejects_stale_unknown_reversed_collapsed_and_invalid_offsets() {
        let parsed = parse_markdown("Alpha\n\nBeta", false).unwrap();

        // Stale revision
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v2", "v1", "b1-i1", 0, "b2-i1", 4);
        assert!(!valid);
        assert!(text.is_empty());

        // Unknown nodes
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "missing", 0, "b2-i1", 4);
        assert!(!valid);
        assert!(text.is_empty());
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1-i1", 0, "missing", 1);
        assert!(!valid);
        assert!(text.is_empty());

        // Reversed cross-block
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b2-i1", 0, "b1-i1", 5);
        assert!(!valid);
        assert!(text.is_empty());

        // Reversed within block (including mixed block/inline equivalent positions)
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1-i1", 4, "b1", 2);
        assert!(!valid);
        assert!(text.is_empty());

        // Collapsed mixed block/inline position
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1", 3, "b1-i1", 3);
        assert!(!valid);
        assert!(text.is_empty());

        // Invalid offsets
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1-i1", 6, "b2-i1", 4);
        assert!(!valid);
        assert!(text.is_empty());
        let (valid, text, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b1-i1", 0, "b2-i1", 5);
        assert!(!valid);
        assert!(text.is_empty());
    }

    #[test]
    fn normalize_command_and_validate_range_agree_after_delete_and_insert() {
        let parsed = parse_markdown("First\n\nSecond", false).unwrap();
        let doc_json = doc_to_json(&parsed.document);

        // Delete b1, then insert a new block — IDs must remain unique and addressable!
        let del_in = format!(
            r#"{{"document":{doc_json},"command":{{"kind":"delete_block","block_id":"b1"}}}}"#
        );
        let (rc1, out1) = invoke_json_op(OP_NORMALIZE_COMMAND, &del_in, handle);
        assert_eq!(rc1, STATUS_COMPLETE_OK, "out1={out1}");
        let doc1 = decode_document(parse(&out1).unwrap().get("document").unwrap()).unwrap();
        assert_eq!(doc1.blocks.len(), 1);
        assert_eq!(doc1.blocks[0].id, "b2");

        let ins_in = format!(
            r#"{{"document":{},"command":{{"kind":"insert_block","block_id":"b2","mark":"paragraph","text":"Third **bold**"}}}}"#,
            doc_to_json(&doc1)
        );
        let (rc2, out2) = invoke_json_op(OP_NORMALIZE_COMMAND, &ins_in, handle);
        assert_eq!(rc2, STATUS_COMPLETE_OK, "out2={out2}");
        let doc2 = decode_document(parse(&out2).unwrap().get("document").unwrap()).unwrap();
        assert_eq!(doc2.blocks.len(), 2);
        assert_ne!(
            doc2.blocks[0].id, doc2.blocks[1].id,
            "insert_block must never reuse an existing block id"
        );
        let new_id = doc2.blocks[1].id.clone();
        let new_inln_id = doc2.blocks[1].inlines[1].id.clone();

        let (valid, text, raw) = run_validate_range(&doc2, "v2", "v2", "b2-i1", 0, &new_inln_id, 4);
        assert!(valid, "raw={raw}");
        assert_eq!(text, "Second\n\nThird bold");

        let (valid2, text2, raw2) = run_validate_range(&doc2, "v2", "v2", "b2", 0, &new_id, 10);
        assert!(valid2, "raw2={raw2}");
        assert_eq!(text2, "Second\n\nThird bold");
    }

    #[test]
    fn validate_range_handles_list_items_and_rejects_duplicate_node_ids() {
        let parsed = parse_markdown("Intro\n\n- [ ] Alpha\n- [x] Beta", false).unwrap();
        let (valid, text, raw) =
            run_validate_range(&parsed.document, "v1", "v1", "b1-i1", 0, "b2-t2", 4);
        assert!(valid, "raw={raw}");
        assert_eq!(text, "Intro\n\nAlpha\nBeta");

        let (valid_items, text_items, _) =
            run_validate_range(&parsed.document, "v1", "v1", "b2-t1", 1, "b2-t2", 2);
        assert!(valid_items);
        assert_eq!(text_items, "lpha\nBe");

        // Duplicate block IDs in crafted input must be rejected as ambiguous
        let dup_doc = DocDocument {
            blocks: vec![
                parse_markdown("One", false).unwrap().document.blocks[0].clone(),
                parse_markdown("Two", false).unwrap().document.blocks[0].clone(),
            ],
            outline: Vec::new(),
        };
        let (valid_dup, text_dup, _) = run_validate_range(&dup_doc, "v1", "v1", "b1", 0, "b1", 3);
        assert!(!valid_dup);
        assert!(text_dup.is_empty());
    }

    #[test]
    fn canonicalize_structured_blocks_preserves_edited_fields_and_strips_stale_inlines() {
        let stale_inlines = |id: &str, txt: &str| {
            vec![DocInline {
                id: format!("{id}-i1"),
                kind: "text".to_owned(),
                text: txt.to_owned(),
                marks: Vec::new(),
                key: String::new(),
                alt: String::new(),
            }]
        };
        let crafted = DocDocument {
            blocks: vec![
                DocBlock {
                    id: "b1".to_owned(),
                    kind: "code_block".to_owned(),
                    level: 0,
                    start: 0,
                    language: "rust".to_owned(),
                    text: "fn edited_code() {}".to_owned(),
                    inlines: stale_inlines("b1", "stale_code"),
                    items: Vec::new(),
                    rows: Vec::new(),
                },
                DocBlock {
                    id: "b2".to_owned(),
                    kind: "bullet_list".to_owned(),
                    level: 0,
                    start: 0,
                    language: String::new(),
                    text: "edited_bullet".to_owned(),
                    // Deliberately duplicate ID `b2-i1` with items[0].id!
                    inlines: stale_inlines("b2", "stale_bullet"),
                    items: vec![DocListItem {
                        id: "b2-i1".to_owned(),
                        text: "edited_bullet".to_owned(),
                        checked: false,
                    }],
                    rows: Vec::new(),
                },
                DocBlock {
                    id: "b3".to_owned(),
                    kind: "task_list".to_owned(),
                    level: 0,
                    start: 0,
                    language: String::new(),
                    text: "edited_task".to_owned(),
                    inlines: stale_inlines("b3", "stale_task"),
                    items: vec![DocListItem {
                        id: "b3-i1".to_owned(),
                        text: "edited_task".to_owned(),
                        checked: true,
                    }],
                    rows: Vec::new(),
                },
                DocBlock {
                    id: "b4".to_owned(),
                    kind: "table".to_owned(),
                    level: 0,
                    start: 0,
                    language: String::new(),
                    text: "stale".to_owned(),
                    inlines: stale_inlines("b4", "stale_table"),
                    items: Vec::new(),
                    rows: vec![DocTableRow {
                        header: true,
                        cells: vec!["Col1".to_owned(), "Col2".to_owned()],
                    }],
                },
                DocBlock {
                    id: "b5".to_owned(),
                    kind: "thematic_break".to_owned(),
                    level: 0,
                    start: 0,
                    language: String::new(),
                    text: "stale_hr".to_owned(),
                    inlines: stale_inlines("b5", "stale_hr"),
                    items: Vec::new(),
                    rows: Vec::new(),
                },
            ],
            outline: Vec::new(),
        };

        let norm_in = format!(
            r#"{{"document":{},"command":{{"kind":"normalize_document"}}}}"#,
            doc_to_json(&crafted)
        );
        let (rc, out) = invoke_json_op(OP_NORMALIZE_COMMAND, &norm_in, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "out={out}");
        let doc = decode_document(parse(&out).unwrap().get("document").unwrap()).unwrap();

        // Every structured non-inline block must have empty `inlines` and preserve edited text/items/rows!
        for b in &doc.blocks {
            assert!(
                b.inlines.is_empty(),
                "structured block {} ({}) retained extraneous inlines: {:?}",
                b.id,
                b.kind,
                b.inlines
            );
        }
        assert_eq!(doc.blocks[0].text, "fn edited_code() {}");
        assert_eq!(doc.blocks[1].text, "edited_bullet");
        assert_eq!(doc.blocks[1].items[0].text, "edited_bullet");
        assert_eq!(doc.blocks[2].text, "edited_task");
        assert_eq!(doc.blocks[2].items[0].text, "edited_task");
        assert_eq!(doc.blocks[3].text, "Col1 | Col2");
        assert_eq!(doc.blocks[4].text, "");

        // Zero duplicate IDs across blocks, inlines, and items.
        let mut seen = Vec::new();
        for b in &doc.blocks {
            assert!(!seen.contains(&b.id), "duplicate id {}", b.id);
            seen.push(b.id.clone());
            for inln in &b.inlines {
                assert!(!seen.contains(&inln.id), "duplicate id {}", inln.id);
                seen.push(inln.id.clone());
            }
            for item in &b.items {
                assert!(!seen.contains(&item.id), "duplicate id {}", item.id);
                seen.push(item.id.clone());
            }
        }

        // validate_range resolves cleanly on edited code_block and list item without ambiguity.
        let (valid, quote, raw) = run_validate_range(&doc, "v1", "v1", "b1", 3, "b2-i1", 6);
        assert!(valid, "raw={raw}");
        assert_eq!(quote, "edited_code() {}\n\nedited");

        // Export preserves edited contents and never reverts to stale inlines.
        let exp_in = format!(
            r#"{{"document":{},"format":"markdown","references":true}}"#,
            doc_to_json(&doc)
        );
        let (exp_rc, exp_out) = invoke_json_op(OP_EXPORT_DOCUMENT, &exp_in, handle);
        assert_eq!(exp_rc, STATUS_COMPLETE_OK, "exp_out={exp_out}");
        let exported = parse(&exp_out).unwrap().req_str("text").unwrap().to_owned();
        assert!(
            exported.contains("```rust\nfn edited_code() {}\n```"),
            "{exported}"
        );
        assert!(exported.contains("- edited_bullet"), "{exported}");
        assert!(exported.contains("- [x] edited_task"), "{exported}");
        assert!(exported.contains("| Col1 | Col2 |"), "{exported}");
        assert!(exported.contains("---"), "{exported}");
        assert!(!exported.contains("stale_"), "{exported}");
    }

    #[test]
    fn export_document_round_trips_references_when_enabled_and_strips_when_disabled() {
        let parsed = parse_markdown("See [[customer-42|Acme]] now.", true).unwrap();
        let doc_json = doc_to_json(&parsed.document);

        let with_refs =
            format!(r#"{{"document":{doc_json},"format":"markdown","references":true}}"#);
        let (rc1, out1) = invoke_json_op(OP_EXPORT_DOCUMENT, &with_refs, handle);
        assert_eq!(rc1, STATUS_COMPLETE_OK, "out1={out1}");
        let text1 = parse(&out1).unwrap().req_str("text").unwrap().to_owned();
        assert_eq!(text1, "See [[customer-42|Acme]] now.");

        let without_refs =
            format!(r#"{{"document":{doc_json},"format":"markdown","references":false}}"#);
        let (rc2, out2) = invoke_json_op(OP_EXPORT_DOCUMENT, &without_refs, handle);
        assert_eq!(rc2, STATUS_COMPLETE_OK, "out2={out2}");
        let text2 = parse(&out2).unwrap().req_str("text").unwrap().to_owned();
        assert_eq!(text2, "See Acme now.");
    }
}
