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
            "horizontal_rule" => {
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
            "horizontal_rule" => {}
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
            let new_id = format!("b{}", doc.blocks.len() + 1);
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

fn canonicalize_document(doc: &mut DocDocument) {
    if doc.blocks.is_empty() {
        doc.blocks.push(empty_paragraph("b1"));
    }
    let mut outline = Vec::new();
    for (idx, block) in doc.blocks.iter_mut().enumerate() {
        if block.id.is_empty() {
            block.id = format!("b{}", idx + 1);
        }
        if block.kind == "heading" {
            block.level = block.level.clamp(1, 6);
            let title = if block.inlines.is_empty() {
                block.text.clone()
            } else {
                flatten_inlines(&block.inlines)
            };
            outline.push(DocHeading {
                node: block.id.clone(),
                level: block.level,
                text: title,
            });
        }
        for inln in &mut block.inlines {
            inln.marks
                .retain(|m| m.kind != "link" || is_safe_href(&m.href));
        }
    }
    doc.outline = outline;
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
    // Flatten addressable text leaves (either block id or inline id).
    let mut leaves: Vec<(&str, &str)> = Vec::new();
    for block in &doc.blocks {
        if !block.inlines.is_empty() {
            for inln in &block.inlines {
                if inln.kind == "text" {
                    leaves.push((inln.id.as_str(), inln.text.as_str()));
                }
            }
            leaves.push((block.id.as_str(), block.text.as_str()));
        } else {
            leaves.push((block.id.as_str(), block.text.as_str()));
        }
    }
    let Some(start_idx) = leaves.iter().position(|(id, _)| *id == start_node) else {
        return (false, String::new());
    };
    let Some(end_idx) = leaves.iter().position(|(id, _)| *id == end_node) else {
        return (false, String::new());
    };
    if start_idx > end_idx {
        return (false, String::new());
    }
    let start_chars: Vec<char> = leaves[start_idx].1.chars().collect();
    let end_chars: Vec<char> = leaves[end_idx].1.chars().collect();
    if start_offset > start_chars.len() || end_offset > end_chars.len() {
        return (false, String::new());
    }
    if start_idx == end_idx {
        if start_offset >= end_offset {
            return (false, String::new());
        }
        let quote: String = start_chars[start_offset..end_offset].iter().collect();
        return (true, quote);
    }
    let mut quote = String::new();
    quote.extend(&start_chars[start_offset..]);
    for leaf in &leaves[(start_idx + 1)..end_idx] {
        quote.push_str(leaf.1);
    }
    quote.extend(&end_chars[..end_offset]);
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
}
