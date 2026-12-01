//! A strict CommonMark/GFM subset for the project's documentation.
//!
//! Supported blocks: ATX headings, paragraphs, bullet and ordered lists
//! (nested by indentation), block quotes, fenced code, GFM pipe tables and
//! thematic breaks. Supported inlines: code spans, links, autolinks,
//! `*emphasis*`, `**strong**` and backslash escapes.
//!
//! Raw HTML, images, setext headings and indented code blocks are rejected
//! with a positioned error instead of being approximated, so a page never
//! silently renders differently from the way a repository host shows the
//! same file. All text is escaped; no input reaches the output as markup.

use crate::{diagram, highlight};
use std::collections::BTreeMap;
use std::fmt;

/// Where a link points once the site has resolved it.
pub enum Href {
    /// A URL inside the site (relative, or a same-page fragment).
    Internal(String),
    /// An absolute URL outside the site.
    External(String),
    /// A repository path when no repository URL was configured. The label is
    /// kept as text and the path is shown as its title.
    Unlinked(String),
}

/// Resolves the raw destination of every Markdown link on a page.
pub trait Resolver {
    fn resolve(&mut self, destination: &str) -> Result<Href, String>;

    /// HTML for a live demo shown after a fenced block whose info string
    /// includes `demo=NAME`. `code` is the fenced text, so the resolver can
    /// check it against the demo's real source.
    fn demo(&mut self, name: &str, _code: &str) -> Result<String, String> {
        Err(format!("live demo `{name}` is not available on this page"))
    }

    /// HTML for a link that opens a playground example, shown after a fenced
    /// block whose info string includes `example=KEY`. `code` is the fenced
    /// text, so the resolver can check it against the example's source.
    fn example(&mut self, key: &str, _code: &str) -> Result<String, String> {
        Err(format!(
            "playground example `{key}` is not available on this page"
        ))
    }
}

/// Accepts every link without checking it; used when only headings matter.
pub struct NullResolver;

impl Resolver for NullResolver {
    fn resolve(&mut self, _: &str) -> Result<Href, String> {
        Ok(Href::Internal(String::new()))
    }
}

#[derive(Clone, Debug)]
pub struct Heading {
    pub level: u8,
    pub id: String,
    /// Plain text, used for slugs, titles and the table of contents.
    pub text: String,
    pub html: String,
}

pub struct Document {
    /// The single level-1 heading, rendered by the page template.
    pub title: Heading,
    /// Every heading below the title, in order.
    pub headings: Vec<Heading>,
    /// The body without the title.
    pub html: String,
}

#[derive(Debug)]
pub struct Error {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

fn error(line: usize, message: impl Into<String>) -> Error {
    Error {
        line,
        message: message.into(),
    }
}

/// Element ids the page template uses; a heading may not take one.
const RESERVED_IDS: &[&str] = &["main"];

/// Render a complete page. The document must have exactly one level-1 heading.
pub fn render(source: &str, resolver: &mut dyn Resolver) -> Result<Document, Error> {
    let lines = split_lines(source);
    let mut renderer = Renderer {
        resolver,
        headings: Vec::new(),
        title: None,
        used_ids: BTreeMap::new(),
        diagrams: 0,
    };
    let html = renderer.blocks(&lines, false)?;
    let title = renderer
        .title
        .ok_or_else(|| error(1, "a page needs one level-1 heading"))?;
    Ok(Document {
        title,
        headings: renderer.headings,
        html,
    })
}

/// The fragment ids a repository host would give this file's headings.
/// Lenient: it reads only headings outside fences, so it accepts files the
/// strict renderer would reject.
pub fn anchors(source: &str) -> Vec<String> {
    let mut resolver = NullResolver;
    let mut renderer = Renderer {
        resolver: &mut resolver,
        headings: Vec::new(),
        title: None,
        used_ids: BTreeMap::new(),
        diagrams: 0,
    };
    let mut fence: Option<(char, usize)> = None;
    let mut ids = Vec::new();
    for (number, line) in split_lines(source) {
        let indent = indentation(&line);
        if indent >= 4 {
            continue;
        }
        let rest = &line[indent..];
        if let Some((ch, len)) = fence {
            if closes_fence(rest, ch, len) {
                fence = None;
            }
            continue;
        }
        if let Some((ch, len, _)) = fence_open(rest) {
            fence = Some((ch, len));
            continue;
        }
        if let Some((_, text)) = atx(rest)
            && let Ok((_, plain)) = renderer.inline(text, number)
        {
            ids.push(renderer.unique_id(&slug(&plain)));
        }
    }
    ids
}

/// GitHub-compatible heading slug: lowercase, spaces become hyphens, and
/// punctuation other than `-` and `_` is dropped.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().to_lowercase().chars() {
        if c.is_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if c == ' ' {
            out.push('-');
        }
    }
    out
}

pub fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    push_escaped(&mut out, text);
    out
}

pub fn escape_attr(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn push_escaped(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

type Lines = Vec<(usize, String)>;

fn split_lines(source: &str) -> Lines {
    source
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, expand_tabs(line)))
        .collect()
}

fn expand_tabs(line: &str) -> String {
    if !line.contains('\t') {
        return line.to_owned();
    }
    let mut out = String::new();
    for c in line.chars() {
        if c == '\t' {
            let spaces = 4 - out.chars().count() % 4;
            out.extend(std::iter::repeat_n(' ', spaces));
        } else {
            out.push(c);
        }
    }
    out
}

fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn indentation(line: &str) -> usize {
    line.bytes().take_while(|b| *b == b' ').count()
}

/// Remove up to `count` leading spaces.
fn dedent(line: &str, count: usize) -> &str {
    let strip = indentation(line).min(count);
    &line[strip..]
}

/// `(fence char, fence length, info string)` for an opening code fence.
fn fence_open(rest: &str) -> Option<(char, usize, &str)> {
    let ch = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = rest.chars().take_while(|c| *c == ch).count();
    if len < 3 {
        return None;
    }
    let info = rest[len..].trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some((ch, len, info))
}

fn closes_fence(rest: &str, ch: char, len: usize) -> bool {
    let run = rest.chars().take_while(|c| *c == ch).count();
    run >= len && rest[run..].trim().is_empty()
}

fn atx(rest: &str) -> Option<(u8, &str)> {
    let level = rest.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let after = &rest[level..];
    if !(after.is_empty() || after.starts_with(' ')) {
        return None;
    }
    let mut text = after.trim();
    // An optional closing sequence of `#` preceded by a space.
    let without = text.trim_end_matches('#');
    if without.len() != text.len() && (without.is_empty() || without.ends_with(' ')) {
        text = without.trim_end();
    }
    Some((level as u8, text))
}

fn thematic(rest: &str) -> bool {
    let compact: String = rest.chars().filter(|c| *c != ' ').collect();
    let Some(first) = compact.chars().next() else {
        return false;
    };
    matches!(first, '-' | '*' | '_') && compact.len() >= 3 && compact.chars().all(|c| c == first)
}

fn raw_html(rest: &str) -> bool {
    let mut chars = rest.chars();
    chars.next() == Some('<')
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '/' || c == '!' || c == '?')
}

#[derive(Clone, Copy, PartialEq)]
enum ListKind {
    Bullet(char),
    Ordered(char),
}

struct Marker {
    kind: ListKind,
    start: u64,
    /// Column where the item's content begins.
    offset: usize,
    empty: bool,
}

fn list_marker(line: &str) -> Option<Marker> {
    let indent = indentation(line);
    if indent >= 4 {
        return None;
    }
    let rest = &line[indent..];
    let (kind, start, width) = match rest.chars().next()? {
        c @ ('-' | '*' | '+') => (ListKind::Bullet(c), 1, 1),
        c if c.is_ascii_digit() => {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 9 {
                return None;
            }
            let delimiter = rest[digits..].chars().next()?;
            if delimiter != '.' && delimiter != ')' {
                return None;
            }
            let start = rest[..digits].parse().ok()?;
            (ListKind::Ordered(delimiter), start, digits + 1)
        }
        _ => return None,
    };
    let after = &rest[width..];
    if after.trim().is_empty() {
        return Some(Marker {
            kind,
            start,
            offset: indent + width + 1,
            empty: true,
        });
    }
    let spaces = indentation(after);
    if spaces == 0 {
        return None;
    }
    let spaces = if spaces > 4 { 1 } else { spaces };
    Some(Marker {
        kind,
        start,
        offset: indent + width + spaces,
        empty: false,
    })
}

/// Whether a line starts a block that ends the paragraph before it.
fn interrupts(line: &str) -> bool {
    let indent = indentation(line);
    if indent >= 4 {
        return false;
    }
    let rest = &line[indent..];
    fence_open(rest).is_some()
        || atx(rest).is_some()
        || thematic(rest)
        || rest.starts_with('>')
        || raw_html(rest)
        || list_marker(line)
            .is_some_and(|m| !m.empty && (matches!(m.kind, ListKind::Bullet(_)) || m.start == 1))
}

#[derive(Clone, Copy)]
enum Align {
    None,
    Left,
    Center,
    Right,
}

fn split_row(line: &str) -> Vec<String> {
    let mut row = line.trim();
    row = row.strip_prefix('|').unwrap_or(row);
    if row.ends_with('|') && !row.ends_with("\\|") {
        row = &row[..row.len() - 1];
    }
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = row.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                cell.push('|');
            }
            '|' => cells.push(std::mem::take(&mut cell).trim().to_owned()),
            _ => cell.push(c),
        }
    }
    cells.push(cell.trim().to_owned());
    cells
}

fn delimiter_row(line: &str) -> Option<Vec<Align>> {
    if !line.contains('-') || !line.trim_start().starts_with('|') {
        return None;
    }
    split_row(line)
        .iter()
        .map(|cell| {
            let left = cell.starts_with(':');
            let right = cell.ends_with(':');
            let dashes = cell.trim_matches(':');
            if dashes.is_empty() || !dashes.chars().all(|c| c == '-') {
                return None;
            }
            Some(match (left, right) {
                (true, true) => Align::Center,
                (true, false) => Align::Left,
                (false, true) => Align::Right,
                (false, false) => Align::None,
            })
        })
        .collect()
}

struct Link<'a> {
    label: &'a str,
    destination: String,
    end: usize,
}

/// Parse `[label](destination "optional title")` starting at `start`.
fn parse_link(text: &str, start: usize) -> Option<Link<'_>> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = start;
    let close = loop {
        match *bytes.get(i)? {
            b'\\' => i += 2,
            b'`' => {
                let run = run_length(text, i, '`');
                i = match find_backtick_close(text, i + run, run) {
                    Some(end) => end + run,
                    None => i + run,
                };
            }
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break i;
                }
                i += 1;
            }
            _ => i += 1,
        }
    };
    if bytes.get(close + 1) != Some(&b'(') {
        return None;
    }
    let mut j = close + 2;
    while bytes.get(j) == Some(&b' ') {
        j += 1;
    }
    let destination;
    if bytes.get(j) == Some(&b'<') {
        let end = text[j + 1..].find('>')? + j + 1;
        destination = text[j + 1..end].to_owned();
        j = end + 1;
    } else {
        let begin = j;
        let mut parens = 0usize;
        while let Some(&b) = bytes.get(j) {
            match b {
                b' ' | b'\n' => break,
                b'(' => parens += 1,
                b')' if parens == 0 => break,
                b')' => parens -= 1,
                b'\\' => j += 1,
                _ => {}
            }
            j += 1;
        }
        destination = text[begin..j.min(text.len())].to_owned();
    }
    while matches!(bytes.get(j), Some(b' ' | b'\n')) {
        j += 1;
    }
    if let Some(&quote @ (b'"' | b'\'')) = bytes.get(j) {
        let end = text[j + 1..].find(quote as char)? + j + 1;
        j = end + 1;
        while bytes.get(j) == Some(&b' ') {
            j += 1;
        }
    }
    if bytes.get(j) != Some(&b')') {
        return None;
    }
    Some(Link {
        label: &text[start + 1..close],
        destination,
        end: j + 1,
    })
}

fn run_length(text: &str, start: usize, ch: char) -> usize {
    text[start..].chars().take_while(|c| *c == ch).count()
}

/// The start of a backtick run of exactly `run` length at or after `from`.
fn find_backtick_close(text: &str, from: usize, run: usize) -> Option<usize> {
    let mut i = from;
    while i < text.len() {
        if text.as_bytes()[i] == b'`' {
            let len = run_length(text, i, '`');
            if len == run {
                return Some(i);
            }
            i += len;
        } else {
            i += 1;
        }
    }
    None
}

fn char_before(text: &str, index: usize) -> Option<char> {
    text[..index].chars().next_back()
}

fn char_at(text: &str, index: usize) -> Option<char> {
    text.get(index..).and_then(|rest| rest.chars().next())
}

/// An emphasis opener is followed by non-space and is not inside a word.
fn can_open(text: &str, index: usize, width: usize) -> bool {
    char_at(text, index + width).is_some_and(|c| !c.is_whitespace())
        && char_before(text, index).is_none_or(|c| !c.is_alphanumeric())
}

/// Find the closing `*` run of exactly `width`, skipping code spans and escapes.
fn find_emphasis_close(text: &str, from: usize, width: usize) -> Option<usize> {
    let mut i = from;
    while i < text.len() {
        match text.as_bytes()[i] {
            b'\\' => i += 2,
            b'`' => {
                let run = run_length(text, i, '`');
                i = find_backtick_close(text, i + run, run).map_or(i + run, |end| end + run);
            }
            b'*' => {
                let run = run_length(text, i, '*');
                let closes = run == width
                    && i > from
                    && char_before(text, i).is_some_and(|c| !c.is_whitespace())
                    && char_at(text, i + run).is_none_or(|c| !c.is_alphanumeric());
                if closes {
                    return Some(i);
                }
                i += run;
            }
            _ => i += 1,
        }
    }
    None
}

fn normalize_code(content: &str) -> String {
    let content = content.replace('\n', " ");
    if content.len() >= 2
        && content.starts_with(' ')
        && content.ends_with(' ')
        && !content.trim().is_empty()
    {
        content[1..content.len() - 1].to_owned()
    } else {
        content
    }
}

struct Renderer<'r> {
    resolver: &'r mut dyn Resolver,
    headings: Vec<Heading>,
    title: Option<Heading>,
    used_ids: BTreeMap<String, usize>,
    diagrams: usize,
}

impl Renderer<'_> {
    fn blocks(&mut self, lines: &[(usize, String)], tight: bool) -> Result<String, Error> {
        let mut out = String::new();
        let mut i = 0;
        while i < lines.len() {
            let (number, line) = (lines[i].0, lines[i].1.as_str());
            if blank(line) {
                i += 1;
                continue;
            }
            let indent = indentation(line);
            if indent >= 4 {
                return Err(error(
                    number,
                    "indented code blocks are not supported; use a fenced block",
                ));
            }
            let rest = &line[indent..];
            if let Some((ch, len, info)) = fence_open(rest) {
                i = self.fence(lines, i, indent, (ch, len, info), &mut out)?;
            } else if let Some((level, text)) = atx(rest) {
                self.heading(number, level, text, &mut out)?;
                i += 1;
            } else if thematic(rest) {
                out.push_str("<hr>\n");
                i += 1;
            } else if rest.starts_with('>') {
                i = self.quote(lines, i, &mut out)?;
            } else if list_marker(line).is_some() {
                i = self.list(lines, i, &mut out)?;
            } else if rest.starts_with('|')
                && lines
                    .get(i + 1)
                    .is_some_and(|(_, next)| delimiter_row(next).is_some())
            {
                i = self.table(lines, i, &mut out)?;
            } else if raw_html(rest) {
                return Err(error(
                    number,
                    "raw HTML is not supported; use Markdown or a code span",
                ));
            } else {
                i = self.paragraph(lines, i, tight, &mut out)?;
            }
        }
        Ok(out)
    }

    fn fence(
        &mut self,
        lines: &[(usize, String)],
        start: usize,
        indent: usize,
        (ch, len, info): (char, usize, &str),
        out: &mut String,
    ) -> Result<usize, Error> {
        let opened = lines[start].0;
        let language = info.split_whitespace().next().unwrap_or("").to_owned();
        let mut body = Vec::new();
        let mut i = start + 1;
        loop {
            let Some((_, line)) = lines.get(i) else {
                return Err(error(opened, "unclosed code fence"));
            };
            i += 1;
            let line_indent = indentation(line);
            if line_indent < 4 && closes_fence(&line[line_indent..], ch, len) {
                break;
            }
            body.push(dedent(line, indent));
        }
        let code = body.join("\n");
        // `demo=NAME` after the language shows that demo running after the
        // code. Repository hosts ignore the extra word and only highlight.
        let demo = info
            .split_whitespace()
            .skip(1)
            .find_map(|word| word.strip_prefix("demo="));
        // `example=KEY` adds a link that opens the snippet's whole program in
        // the playground.
        let example = info
            .split_whitespace()
            .skip(1)
            .find_map(|word| word.strip_prefix("example="));
        if let Some(key) = example {
            if demo.is_some() {
                return Err(error(opened, "a snippet is either a demo or an example"));
            }
            let link = self
                .resolver
                .example(key, &code)
                .map_err(|m| error(opened, m))?;
            out.push_str(&code_block(&language, &code));
            out.push_str(&link);
            return Ok(i);
        }
        if language == "mermaid" {
            let figure = diagram::render(&code, self.diagrams).map_err(|m| error(opened, m))?;
            self.diagrams += 1;
            out.push_str(&figure);
        } else if let Some(name) = demo {
            let live = self
                .resolver
                .demo(name, &code)
                .map_err(|m| error(opened, m))?;
            out.push_str("<figure class=\"live-demo\">\n");
            out.push_str(&code_block(&language, &code));
            out.push_str(&live);
            out.push_str("</figure>\n");
        } else {
            out.push_str(&code_block(&language, &code));
        }
        Ok(i)
    }

    fn heading(
        &mut self,
        number: usize,
        level: u8,
        text: &str,
        out: &mut String,
    ) -> Result<(), Error> {
        let (html, plain) = self.inline(text, number)?;
        let base = slug(&plain);
        if RESERVED_IDS.contains(&base.as_str()) {
            return Err(error(
                number,
                format!("heading id `{base}` is reserved by the page template"),
            ));
        }
        let id = self.unique_id(&base);
        let heading = Heading {
            level,
            id: id.clone(),
            text: plain,
            html: html.clone(),
        };
        if level == 1 {
            if self.title.is_some() {
                return Err(error(number, "a page has only one level-1 heading"));
            }
            self.title = Some(heading);
            return Ok(());
        }
        out.push_str(&format!(
            "<h{level} id=\"{id}\">{html}<a class=\"anchor\" href=\"#{id}\"><span class=\"visually-hidden\">Link to this section</span></a></h{level}>\n",
            id = escape_attr(&id)
        ));
        self.headings.push(heading);
        Ok(())
    }

    fn unique_id(&mut self, base: &str) -> String {
        let count = self.used_ids.entry(base.to_owned()).or_insert(0);
        let id = if *count == 0 {
            base.to_owned()
        } else {
            format!("{base}-{count}")
        };
        *count += 1;
        id
    }

    fn quote(
        &mut self,
        lines: &[(usize, String)],
        start: usize,
        out: &mut String,
    ) -> Result<usize, Error> {
        let mut inner: Lines = Vec::new();
        let mut i = start;
        while let Some((number, line)) = lines.get(i) {
            let indent = indentation(line);
            if indent < 4 && line[indent..].starts_with('>') {
                let content = &line[indent + 1..];
                let content = content.strip_prefix(' ').unwrap_or(content);
                inner.push((*number, content.to_owned()));
            } else if !blank(line)
                && !interrupts(line)
                && inner.last().is_some_and(|(_, last)| !blank(last))
            {
                inner.push((*number, line.trim_start().to_owned()));
            } else {
                break;
            }
            i += 1;
        }
        out.push_str("<blockquote>\n");
        out.push_str(&self.blocks(&inner, false)?);
        out.push_str("</blockquote>\n");
        Ok(i)
    }

    fn list(
        &mut self,
        lines: &[(usize, String)],
        start: usize,
        out: &mut String,
    ) -> Result<usize, Error> {
        let first = list_marker(&lines[start].1).expect("caller found a marker");
        let mut items: Vec<Lines> = Vec::new();
        let mut loose = false;
        let mut i = start;
        while let Some((number, line)) = lines.get(i) {
            let Some(marker) = list_marker(line).filter(|m| m.kind == first.kind) else {
                break;
            };
            let content = line.get(marker.offset..).unwrap_or("");
            let mut item: Lines = vec![(*number, content.to_owned())];
            let mut pending_blanks = 0;
            i += 1;
            while let Some((number, line)) = lines.get(i) {
                if blank(line) {
                    pending_blanks += 1;
                    i += 1;
                    continue;
                }
                if indentation(line) >= marker.offset {
                    if pending_blanks > 0 {
                        loose = true;
                        item.extend((0..pending_blanks).map(|_| (*number, String::new())));
                        pending_blanks = 0;
                    }
                    item.push((*number, line[marker.offset..].to_owned()));
                    i += 1;
                    continue;
                }
                if pending_blanks > 0 || list_marker(line).is_some() || interrupts(line) {
                    break;
                }
                // Lazy paragraph continuation.
                item.push((*number, line.trim_start().to_owned()));
                i += 1;
            }
            items.push(item);
            if pending_blanks > 0
                && lines
                    .get(i)
                    .and_then(|(_, next)| list_marker(next))
                    .is_some_and(|m| m.kind == first.kind)
            {
                loose = true;
            }
        }
        let tag = match first.kind {
            ListKind::Bullet(_) => "ul".to_owned(),
            ListKind::Ordered(_) if first.start != 1 => format!("ol start=\"{}\"", first.start),
            ListKind::Ordered(_) => "ol".to_owned(),
        };
        let close = if matches!(first.kind, ListKind::Bullet(_)) {
            "ul"
        } else {
            "ol"
        };
        out.push_str(&format!("<{tag}>\n"));
        for item in items {
            let body = self.blocks(&item, !loose)?;
            out.push_str("<li>");
            out.push_str(body.trim_end());
            out.push_str("</li>\n");
        }
        out.push_str(&format!("</{close}>\n"));
        Ok(i)
    }

    fn table(
        &mut self,
        lines: &[(usize, String)],
        start: usize,
        out: &mut String,
    ) -> Result<usize, Error> {
        let (number, header_line) = (&lines[start].0, &lines[start].1);
        let header = split_row(header_line);
        let aligns = delimiter_row(&lines[start + 1].1).expect("caller found a delimiter row");
        if header.len() != aligns.len() {
            return Err(error(
                *number,
                "table header and delimiter rows have different column counts",
            ));
        }
        out.push_str("<div class=\"table-wrap\"><table>\n<thead><tr>");
        for (cell, align) in header.iter().zip(&aligns) {
            let (html, _) = self.inline(cell, *number)?;
            out.push_str(&format!("<th{}>{html}</th>", align_class(*align)));
        }
        out.push_str("</tr></thead>\n<tbody>\n");
        let mut i = start + 2;
        while let Some((number, line)) = lines.get(i) {
            if blank(line) || !line.trim_start().starts_with('|') {
                break;
            }
            let mut cells = split_row(line);
            if cells.len() > header.len() {
                return Err(error(
                    *number,
                    format!(
                        "table row has {} cells but the header has {}; escape a literal pipe as \\|",
                        cells.len(),
                        header.len()
                    ),
                ));
            }
            cells.resize(header.len(), String::new());
            out.push_str("<tr>");
            for (cell, align) in cells.iter().zip(&aligns) {
                let (html, _) = self.inline(cell, *number)?;
                out.push_str(&format!("<td{}>{html}</td>", align_class(*align)));
            }
            out.push_str("</tr>\n");
            i += 1;
        }
        out.push_str("</tbody>\n</table></div>\n");
        Ok(i)
    }

    fn paragraph(
        &mut self,
        lines: &[(usize, String)],
        start: usize,
        tight: bool,
        out: &mut String,
    ) -> Result<usize, Error> {
        let mut text = String::new();
        let mut i = start;
        while let Some((number, line)) = lines.get(i) {
            if blank(line) {
                break;
            }
            if i > start {
                let trimmed = line.trim();
                if !trimmed.is_empty()
                    && indentation(line) < 4
                    && (trimmed.chars().all(|c| c == '=')
                        || (trimmed.chars().all(|c| c == '-') && !trimmed.contains(' ')))
                {
                    return Err(error(
                        *number,
                        "setext headings are not supported; use `#` headings",
                    ));
                }
                if interrupts(line) {
                    break;
                }
                text.push('\n');
            }
            text.push_str(line.trim());
            i += 1;
        }
        let (html, _) = self.inline(&text, lines[start].0)?;
        if tight {
            out.push_str(&html);
            out.push('\n');
        } else {
            out.push_str("<p>");
            out.push_str(&html);
            out.push_str("</p>\n");
        }
        Ok(i)
    }

    /// Render inline Markdown, returning HTML and its plain text.
    fn inline(&mut self, text: &str, line: usize) -> Result<(String, String), Error> {
        let mut html = String::new();
        let mut plain = String::new();
        self.inline_into(text, line, &mut html, &mut plain)?;
        Ok((html, plain))
    }

    fn inline_into(
        &mut self,
        text: &str,
        line: usize,
        html: &mut String,
        plain: &mut String,
    ) -> Result<(), Error> {
        let mut i = 0;
        while let Some(c) = char_at(text, i) {
            match c {
                '\\' => match char_at(text, i + 1) {
                    Some(next) if next.is_ascii_punctuation() => {
                        push_escaped(html, next.encode_utf8(&mut [0; 4]));
                        plain.push(next);
                        i += 2;
                    }
                    _ => {
                        html.push('\\');
                        plain.push('\\');
                        i += 1;
                    }
                },
                '`' => {
                    let run = run_length(text, i, '`');
                    if let Some(end) = find_backtick_close(text, i + run, run) {
                        let content = normalize_code(&text[i + run..end]);
                        html.push_str("<code>");
                        push_escaped(html, &content);
                        html.push_str("</code>");
                        plain.push_str(&content);
                        i = end + run;
                    } else {
                        html.push_str(&text[i..i + run]);
                        plain.push_str(&text[i..i + run]);
                        i += run;
                    }
                }
                '!' if char_at(text, i + 1) == Some('[') && parse_link(text, i + 1).is_some() => {
                    return Err(error(line, "images are not supported by the site renderer"));
                }
                '[' => {
                    if let Some(link) = parse_link(text, i) {
                        let href = self
                            .resolver
                            .resolve(&link.destination)
                            .map_err(|message| error(line, message))?;
                        let (label_html, label_plain) = self.inline(link.label, line)?;
                        match href {
                            Href::Internal(url) => html.push_str(&format!(
                                "<a href=\"{}\">{label_html}</a>",
                                escape_attr(&url)
                            )),
                            Href::External(url) => html.push_str(&format!(
                                "<a class=\"external\" href=\"{}\">{label_html}</a>",
                                escape_attr(&url)
                            )),
                            Href::Unlinked(path) => html.push_str(&format!(
                                "<span class=\"repo-ref\" title=\"In the source repository: {}\">{label_html}</span>",
                                escape_attr(&path)
                            )),
                        }
                        plain.push_str(&label_plain);
                        i = link.end;
                    } else {
                        html.push('[');
                        plain.push('[');
                        i += 1;
                    }
                }
                '<' => {
                    let rest = &text[i + 1..];
                    let end = rest.find('>');
                    let url = end.map(|end| &rest[..end]);
                    match url {
                        Some(url)
                            if (url.starts_with("https://") || url.starts_with("http://"))
                                && !url.contains(char::is_whitespace) =>
                        {
                            html.push_str(&format!(
                                "<a class=\"external\" href=\"{}\">{}</a>",
                                escape_attr(url),
                                escape_text(url)
                            ));
                            plain.push_str(url);
                            i += url.len() + 2;
                        }
                        _ => {
                            html.push_str("&lt;");
                            plain.push('<');
                            i += 1;
                        }
                    }
                }
                '*' => {
                    let run = run_length(text, i, '*');
                    let mut matched = false;
                    for (width, tag) in [(2, "strong"), (1, "em")] {
                        if run >= width
                            && can_open(text, i, width)
                            && let Some(end) = find_emphasis_close(text, i + width, width)
                        {
                            html.push_str(&format!("<{tag}>"));
                            self.inline_into(&text[i + width..end], line, html, plain)?;
                            html.push_str(&format!("</{tag}>"));
                            i = end + width;
                            matched = true;
                            break;
                        }
                    }
                    if !matched {
                        html.push_str(&text[i..i + run]);
                        plain.push_str(&text[i..i + run]);
                        i += run;
                    }
                }
                '\n' => {
                    html.push('\n');
                    plain.push(' ');
                    i += 1;
                }
                _ => {
                    push_escaped(html, c.encode_utf8(&mut [0; 4]));
                    plain.push(c);
                    i += c.len_utf8();
                }
            }
        }
        Ok(())
    }
}

fn align_class(align: Align) -> &'static str {
    match align {
        Align::None | Align::Left => "",
        Align::Center => " class=\"align-center\"",
        Align::Right => " class=\"align-right\"",
    }
}

/// A highlighted code block. The copy control is added by the site script.
pub fn code_block(language: &str, code: &str) -> String {
    let class = highlight::class_for(language);
    format!(
        "<div class=\"code\"><pre><code class=\"{class}\">{}</code></pre></div>\n",
        highlight::highlight(language, code)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Recording(Vec<String>);

    impl Resolver for Recording {
        fn resolve(&mut self, destination: &str) -> Result<Href, String> {
            self.0.push(destination.to_owned());
            if destination.starts_with("missing") {
                return Err(format!("no such file: {destination}"));
            }
            Ok(Href::Internal(format!("resolved/{destination}")))
        }
    }

    fn page(body: &str) -> String {
        let source = format!("# Title\n\n{body}");
        render(&source, &mut Recording(Vec::new()))
            .map(|doc| doc.html)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    fn failure(body: &str) -> String {
        let source = format!("# Title\n\n{body}");
        match render(&source, &mut Recording(Vec::new())) {
            Ok(_) => panic!("expected an error"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn slugs_match_repository_hosts() {
        assert_eq!(
            slug("2. Strong types and bounded values"),
            "2-strong-types-and-bounded-values"
        );
        assert_eq!(
            slug("Check, format, compile and run"),
            "check-format-compile-and-run"
        );
        assert_eq!(slug("fold and join"), "fold-and-join");
        assert_eq!(slug("A — B"), "a--b");
    }

    #[test]
    fn title_is_separate_and_duplicate_headings_are_numbered() {
        let doc = render(
            "# Hello `World`\n\n## Next\n\n## Next\n",
            &mut Recording(Vec::new()),
        )
        .unwrap();
        assert_eq!(doc.title.text, "Hello World");
        assert_eq!(doc.title.id, "hello-world");
        let ids: Vec<_> = doc.headings.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["next", "next-1"]);
        assert!(doc.html.contains("<h2 id=\"next-1\">"));
    }

    #[test]
    fn anchors_skip_fenced_comments() {
        let ids = anchors("# Title\n\n```text\n# not a heading\n```\n\n## Real `one`\n");
        assert_eq!(ids, ["title", "real-one"]);
    }

    #[test]
    fn inline_markup_is_escaped_and_structured() {
        let html = page("Use `a < b` and **bold *nested* text** with <tags> & *em*.\n");
        assert_eq!(
            html,
            "<p>Use <code>a &lt; b</code> and <strong>bold <em>nested</em> text</strong> with &lt;tags&gt; &amp; <em>em</em>.</p>\n"
        );
    }

    #[test]
    fn intraword_and_spaced_stars_stay_literal() {
        assert_eq!(page("2*3*4 and a * b\n"), "<p>2*3*4 and a * b</p>\n");
    }

    #[test]
    fn links_are_resolved_with_code_labels() {
        let mut resolver = Recording(Vec::new());
        let doc = render(
            "# T\n\nSee [the `fold` rules](../fold.md#limits \"title\") and <https://example.com/x>.\n",
            &mut resolver,
        )
        .unwrap();
        assert_eq!(resolver.0, ["../fold.md#limits"]);
        assert!(
            doc.html
                .contains("<a href=\"resolved/../fold.md#limits\">the <code>fold</code> rules</a>")
        );
        assert!(doc.html.contains(
            "<a class=\"external\" href=\"https://example.com/x\">https://example.com/x</a>"
        ));
    }

    #[test]
    fn broken_links_report_their_line() {
        assert_eq!(
            failure("text\n\nmore [x](missing.md)\n"),
            "line 5: no such file: missing.md"
        );
    }

    #[test]
    fn tables_split_on_unescaped_pipes() {
        let html = page("| A | B |\n|---|:-:|\n| `x \\| y` | [l](t) |\n| short |\n");
        assert!(html.contains("<th>A</th><th class=\"align-center\">B</th>"));
        assert!(html.contains("<td><code>x | y</code></td>"));
        assert!(html.contains("<td class=\"align-center\"><a href=\"resolved/t\">l</a></td>"));
        assert!(html.contains("<tr><td>short</td><td class=\"align-center\"></td></tr>"));
    }

    #[test]
    fn table_rows_with_extra_cells_fail() {
        assert!(failure("| A |\n|---|\n| `a | b` |\n").contains("escape a literal pipe"));
    }

    #[test]
    fn tight_and_loose_lists() {
        assert_eq!(
            page("1. one\n   continued\n2. two\n"),
            "<ol>\n<li>one\ncontinued</li>\n<li>two</li>\n</ol>\n"
        );
        assert_eq!(
            page("- a\n\n- b\n"),
            "<ul>\n<li><p>a</p></li>\n<li><p>b</p></li>\n</ul>\n"
        );
        assert_eq!(
            page("- outer\n  - inner\n- next\n"),
            "<ul>\n<li>outer\n<ul>\n<li>inner</li>\n</ul></li>\n<li>next</li>\n</ul>\n"
        );
        assert_eq!(
            page("3. three\n"),
            "<ol start=\"3\">\n<li>three</li>\n</ol>\n"
        );
    }

    #[test]
    fn quotes_fences_and_rules() {
        assert_eq!(
            page("> quoted\nlazy\n"),
            "<blockquote>\n<p>quoted\nlazy</p>\n</blockquote>\n"
        );
        let code = page("```json\n{\"a\": <1>}\n```\n\n---\n");
        assert!(code.contains("<pre><code class=\"language-json\">"));
        assert!(code.contains("&lt;"));
        assert!(code.ends_with("<hr>\n"));
    }

    #[test]
    fn demo_fences_add_the_resolver_output_after_the_code() {
        struct Demos;
        impl Resolver for Demos {
            fn resolve(&mut self, _: &str) -> Result<Href, String> {
                Ok(Href::Internal(String::new()))
            }
            fn demo(&mut self, name: &str, code: &str) -> Result<String, String> {
                if code.contains("missing") {
                    return Err(format!("{name} snippet drifted"));
                }
                Ok(format!("<p>live {name}</p>"))
            }
        }
        let doc = render("# T\n\n```ifc demo=tabs\n<Tabs></Tabs>\n```\n", &mut Demos).unwrap();
        assert!(
            doc.html
                .starts_with("<figure class=\"live-demo\">\n<div class=\"code\">")
        );
        assert!(
            doc.html
                .contains("&lt;<span class=\"tok-tag\">Tabs</span>&gt;")
        );
        assert!(doc.html.ends_with("<p>live tabs</p></figure>\n"));
        let drifted = render("# T\n\n```ifc demo=tabs\nmissing\n```\n", &mut Demos);
        assert_eq!(
            drifted.err().unwrap().to_string(),
            "line 3: tabs snippet drifted"
        );
        // Pages that do not offer demos reject the fence rather than drop it.
        assert!(render("# T\n\n```ifc demo=tabs\nx\n```\n", &mut NullResolver).is_err());
    }

    #[test]
    fn unsupported_constructs_are_errors() {
        assert!(failure("<details>\n").contains("raw HTML"));
        assert!(failure("![alt](x.png)\n").contains("images"));
        assert!(failure("Heading\n---\n").contains("setext"));
        assert!(failure("    indented\n").contains("indented code"));
        assert!(failure("```\nopen\n").contains("unclosed"));
        assert!(failure("## Main\n").contains("reserved"));
        assert!(render("no title\n", &mut NullResolver).is_err());
    }
}
