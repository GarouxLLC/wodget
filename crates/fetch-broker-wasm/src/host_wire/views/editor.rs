//! Document commands and canonical value semantics. Selection offsets count
//! UTF-16 code units, with atomic editor runs occupying a single unit.
use super::{J, quote, text, yes};
use std::collections::BTreeSet;

fn index(v: &J<'_>, k: &str) -> usize {
    v.get(k).and_then(J::uint).unwrap_or(0) as usize
}
fn units(s: &str) -> usize {
    s.encode_utf16().count()
}
fn offset(s: &str, n: usize) -> usize {
    let mut count = 0;
    for (i, c) in s.char_indices() {
        count += c.len_utf16();
        if count > n {
            return i;
        }
    }
    s.len()
}
fn default(s: &str, other: &str) -> String {
    if s.is_empty() { other } else { s }.to_owned()
}
fn list<T>(v: &J<'_>, k: &str, mut parse: impl FnMut(&J<'_>, usize) -> T) -> Vec<T> {
    let mut result = Vec::new();
    if let Some(items @ J::Array(_)) = v.get(k) {
        let _ = items.each(|row| {
            result.push(parse(&row, result.len()));
            Ok::<_, ()>(())
        });
    }
    result
}
fn array<T>(values: &[T], encode: impl Fn(&T) -> String) -> String {
    format!(
        "[{}]",
        values.iter().map(encode).collect::<Vec<_>>().join(",")
    )
}
fn field(v: &J<'_>, k: &str) -> String {
    v.get(k).and_then(J::raw_slice).unwrap_or("null").to_owned()
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Inline {
    id: String,
    kind: String,
    body: String,
    key: String,
    alt: String,
    marks: Vec<(String, String)>,
}
impl Inline {
    fn read(v: &J<'_>, i: usize) -> Self {
        Self {
            id: default(text(v, "id"), &format!("i{}", i + 1)),
            kind: default(text(v, "kind"), "text"),
            body: text(v, "text").into(),
            key: text(v, "key").into(),
            alt: text(v, "alt").into(),
            marks: list(v, "marks", |m, _| {
                (text(m, "kind").into(), text(m, "href").into())
            }),
        }
    }
    fn plain(id: &str, body: &str) -> Self {
        Self {
            id: format!("{id}-i1"),
            kind: "text".into(),
            body: body.into(),
            ..Self::default()
        }
    }
    fn atomic(&self) -> bool {
        matches!(self.kind.as_str(), "hard_break" | "image" | "reference")
    }
    fn len(&self) -> usize {
        if self.atomic() { 1 } else { units(&self.body) }
    }
    fn bytes(&self) -> usize {
        64 + 2
            * (units(&self.id)
                + units(&self.kind)
                + units(&self.body)
                + units(&self.key)
                + units(&self.alt))
            + self
                .marks
                .iter()
                .map(|(kind, href)| 32 + 2 * (units(kind) + units(href)))
                .sum::<usize>()
    }
    fn encode(&self) -> String {
        let marks = array(&self.marks, |(k, h)| {
            format!(r#"{{"kind":{},"href":{}}}"#, quote(k), quote(h))
        });
        format!(
            r#"{{"id":{},"kind":{},"text":{},"marks":{marks},"key":{},"alt":{}}}"#,
            quote(&self.id),
            quote(&self.kind),
            quote(&self.body),
            quote(&self.key),
            quote(&self.alt)
        )
    }
}
fn flatten(items: &[Inline]) -> String {
    let mut s = String::new();
    for item in items {
        match item.kind.as_str() {
            "hard_break" => s.push('\n'),
            "image" => {}
            _ => s.push_str(&item.body),
        }
    }
    s
}
fn normalize(id: &str, previous: &[Inline], items: Vec<Inline>) -> Vec<Inline> {
    let mut result: Vec<Inline> = Vec::new();
    for mut item in items {
        if item.kind == "text" {
            if item.body.is_empty() {
                continue;
            }
            if let Some(last) = result.last_mut()
                && last.kind == "text"
                && last.marks == item.marks
            {
                last.body.push_str(&item.body);
                continue;
            }
        }
        let pos = result.len();
        item.id = previous
            .get(pos)
            .filter(|v| v.kind == item.kind && v.marks == item.marks && !v.id.is_empty())
            .map(|v| v.id.clone())
            .unwrap_or_else(|| format!("{id}-i{}", pos + 1));
        result.push(item);
    }
    if result.is_empty() {
        let mut empty = Inline::plain(id, "");
        if let Some(old) = previous.first()
            && old.kind == "text"
            && old.marks.is_empty()
        {
            empty.id.clone_from(&old.id);
        }
        result.push(empty);
    }
    result
}

#[derive(Clone, Default)]
struct Block {
    id: String,
    kind: String,
    level: u32,
    start: u32,
    language: String,
    body: String,
    inlines: Vec<Inline>,
    items: Vec<(String, String, bool)>,
    rows: Vec<(bool, Vec<String>)>,
}
impl Block {
    fn read(v: &J<'_>, i: usize) -> Self {
        Self {
            id: default(text(v, "id"), &format!("b{}", i + 1)),
            kind: default(text(v, "kind"), "paragraph"),
            level: index(v, "level") as u32,
            start: index(v, "start") as u32,
            language: text(v, "language").into(),
            body: text(v, "text").into(),
            inlines: list(v, "inlines", Inline::read),
            items: list(v, "items", |row, n| {
                (
                    default(text(row, "id"), &format!("t{}", n + 1)),
                    text(row, "text").into(),
                    yes(row, "checked"),
                )
            }),
            rows: list(v, "rows", |r, _| {
                (
                    yes(r, "header"),
                    list(r, "cells", |c, _| c.as_scalar_string().unwrap_or_default()),
                )
            }),
        }
    }
    fn encode(&self) -> String {
        let items = array(&self.items, |(id, s, checked)| {
            format!(
                r#"{{"id":{},"text":{},"checked":{checked}}}"#,
                quote(id),
                quote(s)
            )
        });
        let rows = array(&self.rows, |(header, cells)| {
            format!(
                r#"{{"header":{header},"cells":{}}}"#,
                array(cells, |s| quote(s))
            )
        });
        format!(
            r#"{{"id":{},"kind":{},"level":{},"start":{},"language":{},"text":{},"inlines":{},"items":{items},"rows":{rows}}}"#,
            quote(&self.id),
            quote(&self.kind),
            self.level,
            self.start,
            quote(&self.language),
            quote(&self.body),
            array(&self.inlines, Inline::encode)
        )
    }
    fn bytes(&self) -> usize {
        96 + 2 * (units(&self.id) + units(&self.kind) + units(&self.language) + units(&self.body))
            + self.inlines.iter().map(Inline::bytes).sum::<usize>()
            + self
                .items
                .iter()
                .map(|(id, t, _)| 48 + 2 * (units(id) + units(t)))
                .sum::<usize>()
            + self
                .rows
                .iter()
                .map(|(_, cells)| 32 + cells.iter().map(|c| 16 + units(c) * 2).sum::<usize>())
                .sum::<usize>()
    }
    fn paste(&self, start: usize, end: usize, inserted: &str) -> Vec<Inline> {
        let fallback = [Inline::plain(&self.id, &self.body)];
        let runs = if self.inlines.is_empty() {
            &fallback[..]
        } else {
            &self.inlines
        };
        let len = runs.iter().map(Inline::len).sum();
        let start = start.min(len);
        let end = end.min(len).max(start);
        let mut pos = 0;
        let mut out = Vec::new();
        let mut pending = Some(Inline::plain(&self.id, inserted));
        for item in runs {
            let left = pos;
            pos += item.len();
            let atomic = item.atomic();
            if pos < start || pos == start && (atomic || start != end) {
                out.push(item.clone());
                if let Some(run) = &mut pending {
                    if atomic {
                        if pos == start {
                            run.marks.clear();
                        }
                    } else {
                        run.marks.clone_from(&item.marks);
                    }
                }
            } else if left > end || left == end && (atomic || start != end) {
                out.extend(pending.take());
                out.push(item.clone());
            } else if atomic {
                out.extend(pending.take());
            } else {
                let mut run = item.clone();
                let a = offset(&item.body, start.saturating_sub(left));
                let b = offset(&item.body, end.saturating_sub(left));
                run.body = item.body[..a].to_owned();
                if pending.take().is_some() {
                    run.body.push_str(inserted);
                }
                run.body.push_str(&item.body[b..]);
                out.push(run);
            }
        }
        out.extend(pending);
        normalize(&self.id, &self.inlines, out)
    }
}

fn document(blocks: &[Block]) -> String {
    let outline = blocks
        .iter()
        .filter(|b| b.kind == "heading")
        .map(|b| {
            let body = if b.inlines.is_empty() {
                b.body.clone()
            } else {
                flatten(&b.inlines)
            };
            format!(
                r#"{{"node":{},"level":{},"text":{}}}"#,
                quote(&b.id),
                b.level.clamp(1, 6),
                quote(&body)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"blocks":{},"outline":[{outline}]}}"#,
        array(blocks, Block::encode)
    )
}

fn string_splice(a: &str, b: &str) -> String {
    let prefix = a
        .chars()
        .zip(b.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let suffix = a[prefix..]
        .chars()
        .rev()
        .zip(b[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    format!(
        r#"{{"offset":{},"removed":{},"inserted":{}}}"#,
        units(&a[..prefix]),
        quote(&a[prefix..a.len() - suffix]),
        quote(&b[prefix..b.len() - suffix])
    )
}

// Per-adapter handles are never reused during a mount. The JS side only
// observes counts, the next canonical document and the selection to restore.
const LIMIT: usize = 256 * 1024;
const MAX_ENTRIES: usize = 64;

#[derive(Default)]
pub(crate) struct Editors {
    next: u32,
    rows: std::collections::BTreeMap<u32, History>,
}
#[derive(Default)]
struct History {
    undo: Stack,
    redo: Stack,
}
#[derive(Default)]
struct Stack {
    rows: std::collections::VecDeque<(String, usize)>,
    bytes: usize,
}
impl Stack {
    fn push(&mut self, entry: (String, usize), other: usize) {
        self.bytes += entry.1;
        self.rows.push_back(entry);
        while self.rows.len() > MAX_ENTRIES || self.bytes + other > LIMIT {
            let Some((_, cost)) = self.rows.pop_front() else {
                break;
            };
            self.bytes -= cost;
        }
    }
    fn pop(&mut self) -> Option<(String, usize)> {
        let entry = self.rows.pop_back()?;
        self.bytes -= entry.1;
        Some(entry)
    }
}

fn apply_history(blocks: &mut Vec<Block>, entry: &J<'_>, undo: bool) -> Option<String> {
    let i = index(entry, "index");
    match text(entry, "kind") {
        "block_insert" if undo => {
            blocks.get(i)?;
            blocks.remove(i);
        }
        "block_insert" => blocks.insert(i.min(blocks.len()), Block::read(entry.get("block")?, i)),
        "block_replace" => {
            *blocks.get_mut(i)? = Block::read(entry.get(if undo { "before" } else { "after" })?, i)
        }
        "text_splice" => {
            let b = blocks.get_mut(index(entry, "blockIdx"))?;
            if b.id != text(entry, "blockId") {
                return None;
            }
            let (removed, inserted) = if undo {
                ("inserted", "removed")
            } else {
                ("removed", "inserted")
            };
            let start = index(entry, "offset");
            let splice = |value: &mut String| {
                let a = offset(value, start);
                let z = offset(value, start.saturating_add(units(text(entry, removed))));
                value.replace_range(a..z, text(entry, inserted));
            };
            let j = index(entry, "inlineIdx");
            match text(entry, "subKind") {
                "inline" => {
                    splice(&mut b.inlines.get_mut(j)?.body);
                    b.body = flatten(&b.inlines);
                }
                "code" => splice(&mut b.body),
                "list_item" => {
                    splice(&mut b.items.get_mut(j)?.1);
                    b.body = b
                        .items
                        .iter()
                        .map(|item| item.1.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                }
                "table_cell" => {
                    splice(
                        b.rows
                            .get_mut(index(entry, "rowIdx"))?
                            .1
                            .get_mut(index(entry, "colIdx"))?,
                    );
                    b.body = b
                        .rows
                        .iter()
                        .map(|r| r.1.join(" | "))
                        .collect::<Vec<_>>()
                        .join("\n");
                }
                _ => return None,
            }
        }
        _ => return None,
    }
    Some(field(entry, if undo { "beforeSel" } else { "afterSel" }))
}

impl History {
    fn counts(&self) -> String {
        format!(
            r#"{{"undoEntries":{},"undoBytes":{},"redoEntries":{},"redoBytes":{},"historyBudgetBytes":{LIMIT}}}"#,
            self.undo.rows.len(),
            self.undo.bytes,
            self.redo.rows.len(),
            self.redo.bytes
        )
    }
    fn push(&mut self, entry: String) -> Result<(), ()> {
        let value = J::parse(&entry)?;
        let cost = match text(&value, "kind") {
            "text_splice" => {
                96 + 2
                    * (units(text(&value, "blockId"))
                        + units(text(&value, "removed"))
                        + units(text(&value, "inserted")))
            }
            "block_replace" => {
                128 + Block::read(value.get("before").ok_or(())?, 0).bytes()
                    + Block::read(value.get("after").ok_or(())?, 0).bytes()
            }
            "block_insert" => 96 + Block::read(value.get("block").ok_or(())?, 0).bytes(),
            _ => return Err(()),
        };
        self.redo = Stack::default();
        if cost > LIMIT || entry.len() > LIMIT * 4 {
            self.undo = Stack::default();
        } else {
            self.undo.push((entry, cost), 0);
        }
        Ok(())
    }
    fn step(&mut self, blocks: &mut Vec<Block>, undo: bool) -> Option<String> {
        let (src, dst) = if undo {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let row = src.pop()?;
        let selection = apply_history(blocks, &J::parse(&row.0).ok()?, undo)?;
        dst.push(row, src.bytes);
        Some(selection)
    }

    fn command(&mut self, v: &J<'_>) -> Result<String, ()> {
        if !yes(v, "editable") {
            return Ok(r#"{"reason":"readonly"}"#.into());
        }
        let cmd = v.get("cmd").ok_or(())?;
        let kind = text(cmd, "kind");
        let mut blocks = list(v, "blocks", Block::read);
        let mut active = text(v, "active").to_owned();
        let mut selection = "null".to_owned();
        match kind {
            "undo" | "redo" => {
                let Some(sel) = self.step(&mut blocks, kind == "undo") else {
                    return Ok("null".into());
                };
                selection = sel;
                let state = J::parse(&selection)?;
                active = text(&state, "blockId").to_owned();
                if !blocks.iter().any(|b| b.id == active) {
                    active = blocks.first().map(|b| b.id.clone()).unwrap_or_default();
                }
            }
            "insert_block" if !blocks.is_empty() => {
                let idx = blocks.len();
                let ids: BTreeSet<_> = blocks.iter().map(|b| b.id.as_str()).collect();
                let mut n = idx + 1;
                while ids.contains(format!("b{n}").as_str()) {
                    n += 1;
                }
                let block = insert(format!("b{n}"), cmd);
                let prior = default(&active, &blocks[0].id);
                active = block.id.clone();
                let (sub, extra) = match block.kind.as_str() {
                    "code_block" => ("code", ""),
                    "table" => ("table_cell", r#","rowIdx":0,"colIdx":0"#),
                    "ordered_list" | "task_list" | "bullet_list" => {
                        ("list_item", r#","inlineIdx":0"#)
                    }
                    _ => ("inline", ""),
                };
                let len = units(&block.body);
                self.push(format!(r#"{{"kind":"block_insert","index":{idx},"block":{},"beforeSel":{{"blockId":{},"subKind":"inline","start":0,"end":0}},"afterSel":{{"blockId":{},"subKind":"{sub}","start":{len},"end":{len}{extra}}}}}"#,block.encode(),quote(&prior),quote(&active)))?;
                blocks.push(block);
            }
            _ => {
                let target = default(text(cmd, "block_id"), &active);
                let i = blocks.iter().position(|b| b.id == target).unwrap_or(0);
                let Some(block) = blocks.get_mut(i) else {
                    return Ok("null".into());
                };
                let before = block.clone();
                match modify(block, cmd) {
                    None => return Ok(r#"{"reason":"unsupported_context"}"#.into()),
                    Some(false) => return Ok("null".into()),
                    Some(true) => {}
                }
                let offsets = v.get("offsets").ok_or(())?;
                let select = |b: &Block, limit: usize| {
                    let sub = if b.kind == "code_block" {
                        "code"
                    } else {
                        "inline"
                    };
                    format!(
                        r#"{{"blockId":{},"subKind":"{sub}","start":{},"end":{}}}"#,
                        quote(&b.id),
                        index(offsets, "start").min(limit),
                        index(offsets, "end").min(limit)
                    )
                };
                let length = if block.kind == "code_block" {
                    units(&block.body)
                } else {
                    block.inlines.iter().map(Inline::len).sum()
                };
                let after = select(block, length);
                self.push(format!(r#"{{"kind":"block_replace","index":{i},"before":{},"after":{},"beforeSel":{},"afterSel":{after}}}"#,before.encode(),block.encode(),select(&before,usize::MAX)))?;
                if yes(v, "focus") {
                    selection = after;
                }
            }
        }
        Ok(format!(
            r#"{{"document":{},"active":{},"selection":{selection}}}"#,
            document(&blocks),
            quote(&active)
        ))
    }
}

fn insert(id: String, cmd: &J<'_>) -> Block {
    let mut b = Block {
        id,
        kind: default(text(cmd, "mark"), "paragraph"),
        body: text(cmd, "text").into(),
        ..Block::default()
    };
    match b.kind.as_str() {
        "heading" | "paragraph" | "blockquote" => {
            if b.kind == "heading" {
                b.level = cmd
                    .get("level")
                    .and_then(J::uint)
                    .filter(|v| *v > 0)
                    .unwrap_or(2)
                    .min(6);
            }
            b.inlines.push(Inline::plain(&b.id, &b.body));
        }
        "bullet_list" | "ordered_list" | "task_list" => {
            b.start = u32::from(b.kind == "ordered_list");
            b.items
                .push((format!("{}-i1", b.id), b.body.clone(), false));
        }
        "table" => b.rows.push((true, vec![b.body.clone()])),
        "horizontal_rule" | "thematic_break" => b.body.clear(),
        "code_block" => b.language = text(cmd, "language").into(),
        _ => {}
    }
    b
}

fn modify(b: &mut Block, cmd: &J<'_>) -> Option<bool> {
    let kind = text(cmd, "kind");
    match kind {
        "set_heading" | "set_paragraph" => {
            let level = if kind == "set_paragraph" {
                0
            } else {
                index(cmd, "level").min(6) as u32
            };
            let tag = if level == 0 { "paragraph" } else { "heading" };
            if b.kind == tag && b.level == level {
                return Some(false);
            }
            b.kind = tag.into();
            b.level = level;
        }
        "toggle_task" if b.kind == "task_list" => {
            let Some(item) = b.items.get_mut(index(cmd, "index")) else {
                return Some(false);
            };
            item.2 = !item.2;
        }
        "toggle_mark" => {
            let mark = text(cmd, "mark");
            if !matches!(mark, "strong" | "emphasis" | "strike" | "code")
                || matches!(
                    b.kind.as_str(),
                    "horizontal_rule"
                        | "table"
                        | "code_block"
                        | "bullet_list"
                        | "ordered_list"
                        | "task_list"
                )
            {
                return Some(false);
            }
            if b.inlines.is_empty() {
                b.inlines.push(Inline::plain(&b.id, &b.body));
            }
            let has = |i: &Inline| i.marks.iter().any(|(k, _)| k == mark);
            let all = b.inlines.iter().filter(|i| i.kind == "text").all(has);
            let mut any = false;
            for item in b.inlines.iter_mut().filter(|i| i.kind == "text") {
                any = true;
                if all {
                    item.marks.retain(|(kind, _)| kind != mark);
                } else if !has(item) {
                    item.marks.push((mark.into(), String::new()));
                }
            }
            return Some(any);
        }
        "set_block_text" => {
            let next = text(cmd, "text");
            if b.body == next
                && (b.kind == "code_block"
                    || matches!(b.inlines.as_slice(),[i] if i.kind=="text" && i.body==next && i.marks.is_empty()))
            {
                return Some(false);
            }
            b.body = next.into();
            if b.kind != "code_block" {
                b.inlines = vec![Inline::plain(&b.id, next)];
            }
        }
        _ => return None,
    }
    Some(true)
}

fn compare(v: &J<'_>) -> String {
    let a = list(v, "before", Inline::read);
    let b = list(v, "after", Inline::read);
    let mut change = None;
    let mut base = 0;
    let different = r#"{"same":false,"splice":null}"#.to_owned();
    if a.len() != b.len() {
        return different;
    }
    for (i, (old, next)) in a.iter().zip(&b).enumerate() {
        if old.kind != next.kind
            || old.marks != next.marks
            || old.key != next.key
            || old.alt != next.alt
        {
            return different;
        }
        if old.body != next.body {
            if old.kind != "text" || change.is_some() {
                return different;
            }
            let splice = string_splice(&old.body, &next.body);
            change = Some(format!(
                r#"{{"inlineIdx":{i},"baseOffset":{base},{}"#,
                &splice[1..]
            ));
        }
        base += old.len();
    }
    format!(
        r#"{{"same":{},"splice":{}}}"#,
        change.is_none(),
        change.as_deref().unwrap_or("null")
    )
}

fn selection(v: &J<'_>, h: &History) -> String {
    let blocks = list(v, "blocks", Block::read);
    let active = blocks
        .iter()
        .find(|b| b.id == text(v, "active"))
        .or_else(|| blocks.first());
    let mut marks = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(b) = active {
        for i in &b.inlines {
            for (k, _) in &i.marks {
                if !k.is_empty() && k != "link" && seen.insert(k) {
                    marks.push(quote(k));
                }
            }
        }
    }
    format!(
        r#"{{"block_id":{},"block_kind":{},"marks":[{}],"can_undo":{},"can_redo":{}}}"#,
        quote(active.map_or("", |b| &b.id)),
        quote(active.map_or("paragraph", |b| &b.kind)),
        marks.join(","),
        !h.undo.rows.is_empty(),
        !h.redo.rows.is_empty()
    )
}
fn paste(v: &J<'_>) -> String {
    if !yes(v, "editable") {
        return r#"{"reason":"readonly"}"#.into();
    }
    if !yes(v, "plain") || !text(v, "html").trim().is_empty() {
        return r#"{"reason":"paste_rejected"}"#.into();
    }
    let data = text(v, "data").replace("\r\n", "\n").replace('\r', "\n");
    let body = text(v, "body");
    let start = index(v, "start");
    let end = index(v, "end").max(start);
    let (a, b) = (offset(body, start), offset(body, end));
    let next = body[..a].to_owned() + &data + &body[b..];
    format!(
        r#"{{"text":{},"next":{},"removed":{},"caret":{}}}"#,
        quote(&data),
        quote(&next),
        quote(&body[a..b]),
        start + units(&data)
    )
}

impl Editors {
    pub(crate) fn decide(&mut self, op: &str, v: &J<'_>) -> Result<String, ()> {
        if op == "edit.open" {
            if self.rows.len() >= crate::dom_broker::MAX_TRACKED_NODES {
                return Err(());
            }
            self.next = self.next.checked_add(1).ok_or(())?;
            self.rows.insert(self.next, History::default());
            return Ok(self.next.to_string());
        }
        let id = v.get("id").and_then(J::uint).ok_or(())?;
        if op == "edit.close" {
            self.rows.remove(&id);
            return Ok("null".into());
        }
        let h = self.rows.get_mut(&id).ok_or(())?;
        let data = v.get("data").ok_or(())?;
        Ok(match op {
            "edit.reset" => {
                *h = History::default();
                h.counts()
            }
            "edit.push" => {
                h.push(data.raw_slice().ok_or(())?.to_owned())?;
                h.counts()
            }
            "edit.command" => {
                let result = h.command(data)?;
                format!(r#"{{"counts":{},"result":{result}}}"#, h.counts())
            }
            "edit.selection" => selection(data, h),
            "edit.document" => document(&list(data, "blocks", Block::read)),
            "edit.normalize" => array(
                &normalize(
                    text(data, "id"),
                    &list(data, "prev", Inline::read),
                    list(data, "items", Inline::read),
                ),
                Inline::encode,
            ),
            "edit.inline" => {
                let items = list(data, "items", Inline::read);
                let len: usize = items.iter().map(Inline::len).sum();
                format!(r#"{{"text":{},"len":{len}}}"#, quote(&flatten(&items)))
            }
            "edit.compare" => compare(data),
            "edit.splice" => string_splice(text(data, "before"), text(data, "after")),
            "edit.paste" => paste(data),
            "edit.insert" => {
                let block = Block::read(data.get("block").ok_or(())?, 0);
                array(
                    &block.paste(
                        index(data, "start"),
                        index(data, "end"),
                        text(data, "inserted"),
                    ),
                    Inline::encode,
                )
            }
            _ => return Err(()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn undo_redo_respect_budget_and_utf16() {
        let mut h = History::default();
        let entry = r#"{"kind":"text_splice","blockIdx":0,"blockId":"b1","subKind":"code","offset":2,"removed":"old","inserted":"new"}"#;
        let mut blocks = vec![Block {
            id: "b1".into(),
            body: "😀new".into(),
            ..Block::default()
        }];
        for _ in 0..70 {
            h.push(entry.into()).unwrap();
        }
        assert_eq!(h.undo.rows.len(), 64);
        h.step(&mut blocks, true).unwrap();
        assert_eq!(blocks[0].body, "😀old");
        h.step(&mut blocks, false).unwrap();
        assert_eq!(blocks[0].body, "😀new");
        h.push(entry.replace("new", &"z".repeat(LIMIT))).unwrap();
        assert_eq!(h.undo.bytes + h.redo.bytes, 0);
    }
    #[test]
    fn atomic_paste_and_outline_roundtrip() {
        let v=J::parse(r#"{"kind":"heading","level":7,"inlines":[{"text":"a"},{"kind":"image"},{"kind":"reference","text":"X"},{"text":"b"}]}"#).unwrap();
        let b = Block::read(&v, 0);
        for (a, z, want, images) in [
            (1, 1, "a!Xb", 1),
            (1, 2, "a!Xb", 0),
            (1, 3, "a!b", 0),
            (2, 2, "a!Xb", 1),
        ] {
            let result = b.paste(a, z, "!");
            assert_eq!(flatten(&result), want);
            assert_eq!(result.iter().filter(|i| i.kind == "image").count(), images);
        }
        let raw = document(&[b]);
        J::parse(&raw).unwrap();
        assert!(raw.contains(r#""outline":[{"node":"b1","level":6,"text":"aXb"}]"#));
    }
    #[test]
    fn command_history_and_stale_handles() {
        let mut editors = Editors::default();
        let id = editors.decide("edit.open", &J::Null).unwrap();
        let arg=J::parse(r#"{"id":1,"data":{"editable":true,"active":"b3","blocks":[{"id":"b1"},{"id":"b3"}],"cmd":{"kind":"insert_block","mark":"heading","text":"Title"}}}"#).unwrap();
        let result = editors.decide("edit.command", &arg).unwrap();
        J::parse(&result).unwrap();
        assert_eq!(id, "1");
        assert!(result.contains(r#""active":"b4""#));
        editors.decide("edit.close", &arg).unwrap();
        assert!(editors.decide("edit.command", &arg).is_err());
    }
}
