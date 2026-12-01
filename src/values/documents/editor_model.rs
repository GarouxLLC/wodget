//! Persistent structured editing tree. Input edits replace only their affected
//! path; neither Markdown nor serialized DocumentWire is reparsed. Snapshot
//! serialization is explicit and separate from editing/selection work.
use super::{Document, Error, LinkAdmission};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
#[path = "editor_blocks.rs"]
mod blocks;
#[path = "editor_inline.rs"]
mod inline;
#[path = "editor_tables.rs"]
mod tables;
pub use tables::TableCommand;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub id: String,
    pub offset: usize,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub anchor: Position,
    pub focus: Position,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    Selection,
    UnsupportedContext,
    InvalidInput,
    Limit,
}
impl From<Error> for EditError {
    fn from(value: Error) -> Self {
        if value == Error::LimitExceeded {
            Self::Limit
        } else {
            Self::InvalidInput
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Stats {
    nodes: usize,
    text: usize,
    units: usize,
    media: usize,
    tables: usize,
    depth: usize,
    encoded: usize,
}
impl Stats {
    fn add(&mut self, child: Self) {
        self.nodes += child.nodes;
        self.text += child.text;
        self.units += child.units;
        self.media += child.media;
        self.tables += child.tables;
        self.encoded += child.encoded;
        self.depth = self.depth.max(child.depth + 1);
    }
    fn check(self) -> Result<(), EditError> {
        if self.nodes > crate::limits::document_nodes()
            || self.text > crate::limits::document_text_bytes()
            || self.media > crate::limits::document_media()
            || self.tables > crate::limits::document_tables()
            || self.depth > crate::limits::document_depth()
            || self.encoded > crate::limits::document_wire_bytes()
        {
            Err(EditError::Limit)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug)]
struct Node {
    id: String,
    kind: String,
    attrs: Value,
    children: Vec<Arc<Node>>,
    stats: Stats,
}
impl Node {
    fn record(&self) -> Value {
        let mut attrs = self.attrs.clone();
        if container(&self.kind) {
            attrs["children"] = json!(self.children.iter().map(|n| &n.id).collect::<Vec<_>>());
        }
        json!({"id":self.id,"content":{"tag":self.kind,"value":attrs}})
    }
    fn make(
        id: String,
        kind: &str,
        attrs: Value,
        children: Vec<Arc<Node>>,
    ) -> Result<Arc<Self>, EditError> {
        if children
            .iter()
            .any(|n| !super::codec::child_allowed(kind, &n.kind))
        {
            return Err(EditError::InvalidInput);
        }
        if kind == "ordered_list"
            && !attrs["start"]
                .as_u64()
                .is_some_and(|n| (1..=crate::limits::document_ordered_start() as u64).contains(&n))
        {
            return Err(EditError::InvalidInput);
        }
        if kind == "heading" && children.iter().any(|n| n.kind == "hard_break") {
            return Err(EditError::UnsupportedContext);
        }
        if kind == "code_block" && attrs["text"].as_str().is_some_and(|s| s.contains('\r')) {
            return Err(EditError::InvalidInput);
        }
        if kind == "table" {
            if children.len() > crate::limits::document_rows() {
                return Err(EditError::Limit);
            }
            if children.first().is_some_and(|first| {
                children
                    .iter()
                    .any(|n| n.children.len() != first.children.len())
            }) {
                return Err(EditError::InvalidInput);
            }
        }
        if kind == "table_row" && children.len() > crate::limits::document_columns() {
            return Err(EditError::Limit);
        }
        let mut node = Self {
            id,
            kind: kind.into(),
            attrs,
            children,
            stats: Stats {
                nodes: 1,
                depth: 1,
                media: usize::from(matches!(kind, "image" | "reference")),
                tables: usize::from(kind == "table"),
                ..Stats::default()
            },
        };
        let mut strings = vec![];
        let a = &node.attrs;
        match kind {
            "text" => {
                strings.push(a["text"].as_str().ok_or(EditError::InvalidInput)?);
                for mark in a["marks"].as_array().ok_or(EditError::InvalidInput)? {
                    if mark["tag"] == "link" {
                        let t = &mark["value"];
                        if t["tag"] == "External" {
                            strings
                                .push(t["value"]["href"].as_str().ok_or(EditError::InvalidInput)?);
                        } else {
                            strings
                                .push(t["value"]["name"].as_str().ok_or(EditError::InvalidInput)?);
                            for p in t["value"]["parameters"]
                                .as_array()
                                .ok_or(EditError::InvalidInput)?
                            {
                                strings.push(p["name"].as_str().ok_or(EditError::InvalidInput)?);
                                strings.push(p["value"].as_str().ok_or(EditError::InvalidInput)?);
                            }
                        }
                    }
                }
            }
            "code_block" => {
                strings.push(a["text"].as_str().ok_or(EditError::InvalidInput)?);
                if let Some(s) = a["language"].as_str() {
                    strings.push(s);
                }
            }
            "image" => {
                strings.push(a["resource_key"].as_str().ok_or(EditError::InvalidInput)?);
                strings.push(a["alt"].as_str().ok_or(EditError::InvalidInput)?);
            }
            "reference" => {
                strings.push(a["reference_key"].as_str().ok_or(EditError::InvalidInput)?);
                strings.push(a["label"].as_str().ok_or(EditError::InvalidInput)?);
            }
            _ => (),
        }
        node.stats.text = strings.iter().map(|s| s.len()).sum();
        node.stats.units = strings.iter().map(|s| s.encode_utf16().count()).sum();
        node.stats.encoded = node.record().to_string().len();
        for child in &node.children {
            node.stats.add(child.stats);
        }
        node.stats.check()?;
        Ok(Arc::new(node))
    }
}
fn container(kind: &str) -> bool {
    matches!(
        kind,
        "document"
            | "paragraph"
            | "heading"
            | "blockquote"
            | "bullet_list"
            | "ordered_list"
            | "task_list"
            | "list_item"
            | "task_item"
            | "table"
            | "table_row"
            | "table_cell"
    )
}
fn at<'a>(root: &'a Arc<Node>, path: &[usize]) -> Result<&'a Arc<Node>, EditError> {
    let mut n = root;
    for i in path {
        n = n.children.get(*i).ok_or(EditError::Selection)?;
    }
    Ok(n)
}
fn replace(
    root: &Arc<Node>,
    path: &[usize],
    replacement: Arc<Node>,
    work: &mut usize,
) -> Result<Arc<Node>, EditError> {
    if path.is_empty() {
        return Ok(replacement);
    }
    let mut children = root.children.clone();
    children[path[0]] = replace(&children[path[0]], &path[1..], replacement, work)?;
    *work += 1;
    Node::make(root.id.clone(), &root.kind, root.attrs.clone(), children)
}
fn index(root: &Arc<Node>) -> Result<BTreeMap<String, Vec<usize>>, EditError> {
    fn walk(
        node: &Arc<Node>,
        path: &mut Vec<usize>,
        out: &mut BTreeMap<String, Vec<usize>>,
    ) -> Result<(), EditError> {
        if out.insert(node.id.clone(), path.clone()).is_some() {
            return Err(EditError::InvalidInput);
        }
        for (i, child) in node.children.iter().enumerate() {
            path.push(i);
            walk(child, path, out)?;
            path.pop();
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(root, &mut vec![], &mut out)?;
    Ok(out)
}
fn byte_offset(text: &str, scalar: usize) -> Result<usize, EditError> {
    text.char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .nth(scalar)
        .ok_or(EditError::Selection)
}

/// Immutable nodes share unaffected subtrees with history snapshots. The index
/// is also shared for ordinary text edits; only structural edits rebuild it.
#[derive(Clone, Debug)]
pub struct Model {
    root: Arc<Node>,
    paths: Arc<BTreeMap<String, Vec<usize>>>,
    next: u64,
}
#[derive(Clone, Debug)]
pub struct Change {
    pub selection: Selection,
    pub changed: bool,
    pub touched_nodes: usize,
}
impl Model {
    /// Materialize a shareable immutable snapshot. Empty caret-only blocks and
    /// text runs are editor placeholders, not persisted Markdown structure.
    pub fn snapshot(&self) -> Result<Document, EditError> {
        fn clean(node: &Arc<Node>, required: bool) -> Result<Option<Arc<Node>>, EditError> {
            if node.kind == "text" && node.attrs["text"] == "" {
                return Ok(None);
            }
            let mut children: Vec<Arc<Node>> = vec![];
            for child in &node.children {
                if let Some(child) = clean(child, node.kind == "table_cell")? {
                    if let Some(previous) = children.last()
                        && previous.kind == "text"
                        && child.kind == "text"
                        && previous.attrs["marks"] == child.attrs["marks"]
                    {
                        let mut attrs = previous.attrs.clone();
                        attrs["text"] = json!(format!(
                            "{}{}",
                            previous.attrs["text"].as_str().unwrap(),
                            child.attrs["text"].as_str().unwrap()
                        ));
                        let joined = Node::make(previous.id.clone(), "text", attrs, vec![])?;
                        children.pop();
                        children.push(joined);
                    } else {
                        children.push(child);
                    }
                }
            }
            // A final soft editing line has no lossless Markdown representation
            // until followed by content. Keep it in working/history state only.
            if node.kind == "paragraph" {
                while children.last().is_some_and(|n| n.kind == "hard_break") {
                    children.pop();
                }
            }
            if children.is_empty()
                && matches!(
                    node.kind.as_str(),
                    "paragraph"
                        | "heading"
                        | "blockquote"
                        | "list_item"
                        | "task_item"
                        | "bullet_list"
                        | "ordered_list"
                        | "task_list"
                )
                && !required
            {
                return Ok(None);
            }
            Ok(Some(Node::make(
                node.id.clone(),
                &node.kind,
                node.attrs.clone(),
                children,
            )?))
        }
        let mut root = clean(&self.root, true)?.unwrap();
        if root.children.is_empty() {
            let first = self.first_position();
            let id = if first.id != root.id {
                first.id
            } else {
                (0..)
                    .map(|n| format!("_empty{n}"))
                    .find(|id| !self.paths.contains_key(id))
                    .unwrap()
            };
            root = Node::make(
                root.id.clone(),
                "document",
                json!({}),
                vec![Node::make(id, "paragraph", json!({}), vec![])?],
            )?;
        }
        let mut nodes = vec![];
        fn walk(n: &Node, out: &mut Vec<Value>) {
            out.push(n.record());
            for c in &n.children {
                walk(c, out);
            }
        }
        walk(&root, &mut nodes);
        let normalized = json!({"version":1,"root":root.id,"nodes":nodes});
        let wire = super::codec::WireDocument::from_editor(normalized, root.stats.units)?;
        Ok(Document {
            wire: Arc::new(wire),
        })
    }
    pub fn new(document: &Document) -> Result<Self, EditError> {
        let wire = document.wire.normalized();
        let nodes: BTreeMap<_, _> = wire["nodes"]
            .as_array()
            .ok_or(EditError::InvalidInput)?
            .iter()
            .map(|n| (n["id"].as_str().unwrap(), &n["content"]))
            .collect();
        fn build(id: &str, nodes: &BTreeMap<&str, &Value>) -> Result<Arc<Node>, EditError> {
            let n = nodes[id];
            let kind = n["tag"].as_str().unwrap();
            let mut attrs = n["value"].clone();
            let children = attrs
                .get("children")
                .and_then(Value::as_array)
                .map(|v| {
                    v.iter()
                        .map(|id| build(id.as_str().unwrap(), nodes))
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?
                .unwrap_or_default();
            if let Some(obj) = attrs.as_object_mut() {
                obj.remove("children");
            }
            Node::make(id.into(), kind, attrs, children)
        }
        let root = build(wire["root"].as_str().unwrap(), &nodes)?;
        let paths = Arc::new(index(&root)?);
        Ok(Self {
            root,
            paths,
            next: 0,
        })
    }
    pub fn first_position(&self) -> Position {
        fn first(n: &Node) -> Position {
            if matches!(n.kind.as_str(), "text" | "code_block") || n.children.is_empty() {
                Position {
                    id: n.id.clone(),
                    offset: 0,
                }
            } else {
                first(&n.children[0])
            }
        }
        first(&self.root)
    }
    pub fn text(&self, id: &str) -> Option<&str> {
        self.paths
            .get(id)
            .and_then(|p| at(&self.root, p).ok())
            .and_then(|n| n.attrs["text"].as_str())
    }
    pub fn wire(&self) -> Value {
        let mut nodes = vec![];
        fn walk(n: &Node, out: &mut Vec<Value>) {
            out.push(n.record());
            for c in &n.children {
                walk(c, out);
            }
        }
        walk(&self.root, &mut nodes);
        json!({"version":1,"root":self.root.id,"nodes":nodes})
    }
    fn fresh(&mut self) -> String {
        loop {
            let id = format!("_e{}", self.next);
            self.next += 1;
            if !self.paths.contains_key(&id) {
                return id;
            }
        }
    }
    fn accept(&mut self, root: Arc<Node>, structural: bool) -> Result<(), EditError> {
        root.stats.check()?;
        let base = json!({"version":1,"root":root.id,"nodes":[]})
            .to_string()
            .len();
        if root.stats.encoded + root.stats.nodes.saturating_sub(1) + base
            > crate::limits::document_wire_bytes()
        {
            return Err(EditError::Limit);
        }
        let paths = if structural {
            Arc::new(index(&root)?)
        } else {
            self.paths.clone()
        };
        self.root = root;
        self.paths = paths;
        Ok(())
    }
    /// Ordinary typing/replacement within one text run. Unicode offsets are
    /// scalar indices, never UTF-8 bytes or browser UTF-16 positions.
    pub fn replace_text(&mut self, selection: &Selection, text: &str) -> Result<Change, EditError> {
        if selection.anchor.id != selection.focus.id {
            if text.contains(['\r', '\n']) {
                return Err(EditError::UnsupportedContext);
            }
            let marks = self
                .paths
                .get(&selection.anchor.id)
                .and_then(|p| at(&self.root, p).ok())
                .and_then(|n| n.attrs.get("marks"))
                .cloned()
                .unwrap_or(json!([]));
            let inserted = if text.is_empty() {
                None
            } else {
                Some(Node::make(
                    self.fresh(),
                    "text",
                    json!({"text":text,"marks":marks}),
                    vec![],
                )?)
            };
            return self.replace_inline(selection, inserted);
        }
        let path = self
            .paths
            .get(&selection.anchor.id)
            .ok_or(EditError::Selection)?
            .clone();
        let node = at(&self.root, &path)?;
        if matches!(node.kind.as_str(), "image" | "reference" | "hard_break") {
            if text.contains(['\r', '\n']) {
                return Err(EditError::UnsupportedContext);
            }
            let inserted = if text.is_empty() {
                None
            } else {
                Some(Node::make(
                    self.fresh(),
                    "text",
                    json!({"text":text,"marks":[]}),
                    vec![],
                )?)
            };
            return self.replace_inline(selection, inserted);
        }
        if !matches!(node.kind.as_str(), "text" | "code_block") {
            return self.insert_empty(selection, text);
        }
        if node.kind == "text" && text.contains(['\r', '\n']) {
            return Err(EditError::UnsupportedContext);
        }
        let normalized;
        let text = if node.kind == "code_block" && text.contains('\r') {
            normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            normalized.as_str()
        } else {
            text
        };
        let previous = node.attrs["text"].as_str().unwrap();
        let from = selection.anchor.offset.min(selection.focus.offset);
        let to = selection.anchor.offset.max(selection.focus.offset);
        let start = byte_offset(previous, from)?;
        let end = byte_offset(previous, to)?;
        let value = format!("{}{}{}", &previous[..start], text, &previous[end..]);
        let caret = Position {
            id: node.id.clone(),
            offset: from + text.chars().count(),
        };
        let next_selection = Selection {
            anchor: caret.clone(),
            focus: caret,
        };
        if value == previous {
            return Ok(Change {
                selection: next_selection,
                changed: false,
                touched_nodes: 0,
            });
        }
        let mut attrs = node.attrs.clone();
        attrs["text"] = json!(value);
        let next = Node::make(node.id.clone(), &node.kind, attrs, vec![])?;
        let mut work = 1;
        let root = replace(&self.root, &path, next, &mut work)?;
        self.accept(root, false)?;
        Ok(Change {
            selection: next_selection,
            changed: true,
            touched_nodes: work,
        })
    }
    fn insert_empty(&mut self, selection: &Selection, text: &str) -> Result<Change, EditError> {
        let path = self
            .paths
            .get(&selection.anchor.id)
            .ok_or(EditError::Selection)?
            .clone();
        let node = at(&self.root, &path)?.clone();
        if selection.anchor.offset != 0
            || selection.focus.offset != 0
            || !node.children.is_empty()
            || !matches!(node.kind.as_str(), "paragraph" | "heading")
            || text.contains(['\r', '\n'])
        {
            return Err(EditError::UnsupportedContext);
        }
        if text.is_empty() {
            return Ok(Change {
                selection: selection.clone(),
                changed: false,
                touched_nodes: 0,
            });
        }
        let id = self.fresh();
        let text_node = Node::make(id.clone(), "text", json!({"text":text,"marks":[]}), vec![])?;
        let block = Node::make(
            node.id.clone(),
            &node.kind,
            node.attrs.clone(),
            vec![text_node],
        )?;
        let mut work = 2;
        let root = replace(&self.root, &path, block, &mut work)?;
        self.accept(root, true)?;
        let caret = Position {
            id,
            offset: text.chars().count(),
        };
        Ok(Change {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: true,
            touched_nodes: work,
        })
    }
    pub fn set_block(
        &mut self,
        position: &Position,
        kind: &str,
        level: Option<u8>,
    ) -> Result<Change, EditError> {
        if !matches!(kind, "paragraph" | "heading")
            || kind == "heading" && !level.is_some_and(|n| (1..=6).contains(&n))
        {
            return Err(EditError::InvalidInput);
        }
        let mut path = self
            .paths
            .get(&position.id)
            .ok_or(EditError::Selection)?
            .clone();
        while !matches!(
            at(&self.root, &path)?.kind.as_str(),
            "paragraph" | "heading"
        ) {
            if path.pop().is_none() {
                return Err(EditError::UnsupportedContext);
            }
        }
        if path.is_empty() || at(&self.root, &path[..path.len() - 1])?.kind == "table_cell" {
            return Err(EditError::UnsupportedContext);
        }
        let node = at(&self.root, &path)?;
        let attrs = if kind == "heading" {
            json!({"level":level.unwrap()})
        } else {
            json!({})
        };
        let changed = node.kind != kind || node.attrs != attrs;
        let replacement = Node::make(node.id.clone(), kind, attrs, node.children.clone())?;
        let mut work = 1;
        let root = replace(&self.root, &path, replacement, &mut work)?;
        self.accept(root, false)?;
        Ok(Change {
            selection: Selection {
                anchor: position.clone(),
                focus: position.clone(),
            },
            changed,
            touched_nodes: work,
        })
    }
    /// Set/remove a mark on an explicitly selected part of one inline run.
    /// Collapsed selections are stored toolbar marks and handled by the editor.
    pub fn mark(
        &mut self,
        selection: &Selection,
        tag: &str,
        value: Option<Value>,
        policy: &impl LinkAdmission,
    ) -> Result<Change, EditError> {
        if !["strong", "emphasis", "strike", "code", "link"].contains(&tag) {
            return Err(EditError::InvalidInput);
        }
        if selection.anchor.id != selection.focus.id {
            return self.mark_many(selection, tag, value, policy);
        }
        let path = self
            .paths
            .get(&selection.anchor.id)
            .ok_or(EditError::Selection)?
            .clone();
        let node = at(&self.root, &path)?.clone();
        if node.kind != "text" || path.is_empty() {
            return Err(EditError::UnsupportedContext);
        }
        let text = node.attrs["text"].as_str().unwrap();
        let from = selection.anchor.offset.min(selection.focus.offset);
        let to = selection.anchor.offset.max(selection.focus.offset);
        let start = byte_offset(text, from)?;
        let end = byte_offset(text, to)?;
        if start == end {
            return Ok(Change {
                selection: selection.clone(),
                changed: false,
                touched_nodes: 0,
            });
        }
        let old_marks = node.attrs["marks"].as_array().unwrap();
        let mut marks: Vec<_> = old_marks
            .iter()
            .filter(|m| m["tag"] != tag)
            .cloned()
            .collect();
        if let Some(mut value) = value {
            if tag == "link" {
                value = check_link(&value, policy)?;
            } else if !value.is_null() {
                return Err(EditError::InvalidInput);
            }
            marks.push(json!({"tag":tag,"value":value}));
        }
        if tag == "code" && text[start..end].contains(['\r', '\n']) {
            return Err(EditError::UnsupportedContext);
        }
        let order = ["strong", "emphasis", "strike", "code", "link"];
        marks.sort_by_key(|m| order.iter().position(|tag| m["tag"] == *tag).unwrap());
        if &marks == old_marks {
            return Ok(Change {
                selection: selection.clone(),
                changed: false,
                touched_nodes: 0,
            });
        }
        let mut runs = vec![];
        if start > 0 {
            runs.push(Node::make(
                node.id.clone(),
                "text",
                json!({"text":&text[..start],"marks":old_marks}),
                vec![],
            )?);
        }
        let middle = if start == 0 {
            node.id.clone()
        } else {
            self.fresh()
        };
        runs.push(Node::make(
            middle.clone(),
            "text",
            json!({"text":&text[start..end],"marks":marks}),
            vec![],
        )?);
        if end < text.len() {
            runs.push(Node::make(
                self.fresh(),
                "text",
                json!({"text":&text[end..],"marks":old_marks}),
                vec![],
            )?);
        }
        let parent_path = &path[..path.len() - 1];
        let parent = at(&self.root, parent_path)?;
        let mut children = parent.children.clone();
        children.splice(path[path.len() - 1]..=path[path.len() - 1], runs);
        let replacement = Node::make(
            parent.id.clone(),
            &parent.kind,
            parent.attrs.clone(),
            children,
        )?;
        let mut work = 4;
        let root = replace(&self.root, parent_path, replacement, &mut work)?;
        self.accept(root, true)?;
        Ok(Change {
            selection: Selection {
                anchor: Position {
                    id: middle.clone(),
                    offset: 0,
                },
                focus: Position {
                    id: middle,
                    offset: to - from,
                },
            },
            changed: true,
            touched_nodes: work,
        })
    }
}

fn check_link(value: &Value, policy: &impl LinkAdmission) -> Result<Value, EditError> {
    // Reuse the closed link codec on a bounded single-run wire, not the complete
    // editable document. No Markdown parser is needed for a toolbar target.
    let wire = json!({"version":1,"root":"r","nodes":[{"id":"r","content":{"tag":"document","value":{"children":["p"]}}},{"id":"p","content":{"tag":"paragraph","value":{"children":["t"]}}},{"id":"t","content":{"tag":"text","value":{"text":"link","marks":[{"tag":"link","value":value}]}}}]});
    let wire = super::decode_wire(&wire.to_string(), policy)?;
    let value = wire.normalized()["nodes"][2]["content"]["value"]["marks"][0]["value"].clone();
    if value["tag"] == "Route" {
        let name = value["value"]["name"].as_str().unwrap();
        let parameters: BTreeMap<_, _> = value["value"]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["name"].as_str().unwrap().to_owned(),
                    p["value"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let href = policy
            .route_href(name, &parameters)
            .ok_or(EditError::InvalidInput)?;
        if policy.route_target(&href) != Some((name.into(), parameters)) {
            return Err(EditError::InvalidInput);
        }
    }
    Ok(value)
}
