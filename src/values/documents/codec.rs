use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidInput,
    LimitExceeded,
    LinkRejected,
}

/// Trusted policy seam: implementations must check the *complete* canonical
/// route/HTTPS target with the host's approved route/external-link codec.
/// Normalization never fetches a target or treats its spelling as authority.
pub trait LinkAdmission {
    fn allows_route(&self, name: &str, parameters: &BTreeMap<String, String>) -> bool;
    fn allows_external(&self, href: &str) -> bool;
    /// Canonical app URL from the existing admitted route codec. A route can be
    /// persisted in Markdown only when this mapping round-trips via route_target.
    fn route_href(&self, _name: &str, _parameters: &BTreeMap<String, String>) -> Option<String> {
        None
    }
    fn route_target(&self, _href: &str) -> Option<(String, BTreeMap<String, String>)> {
        None
    }
}
pub struct NoLinks;
impl LinkAdmission for NoLinks {
    fn allows_route(&self, _: &str, _: &BTreeMap<String, String>) -> bool {
        false
    }
    fn allows_external(&self, _: &str) -> bool {
        false
    }
}

/// Immutable normalized document; constructor is the checked codec only.
#[derive(Clone, Debug)]
pub struct WireDocument {
    canonical: String,
    normalized: Value,
    digest: [u8; 32],
    node_count: usize,
    accounting_bytes: usize,
}
impl WireDocument {
    /// The private structured editor constructs trees through closed commands.
    /// It supplies normalized preorder and cached text accounting; this is not
    /// an admission API for untrusted records or serialized input.
    pub(super) fn from_editor(normalized: Value, units: usize) -> Result<Self, Error> {
        let node_count = normalized["nodes"]
            .as_array()
            .ok_or(Error::InvalidInput)?
            .len();
        let canonical = normalized.to_string();
        limit(
            node_count <= crate::limits::document_nodes()
                && canonical.len() <= crate::limits::document_wire_bytes(),
        )?;
        let accounting_bytes = canonical
            .len()
            .max(4 * units + 256 * node_count + 64 * node_count.saturating_sub(1));
        let digest = Sha256::digest(canonical.as_bytes()).into();
        Ok(Self {
            canonical,
            normalized,
            digest,
            node_count,
            accounting_bytes,
        })
    }
    pub(super) fn normalized(&self) -> &Value {
        &self.normalized
    }
    pub fn canonical(&self) -> &str {
        &self.canonical
    }
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }
    pub fn node_count(&self) -> usize {
        self.node_count
    }
    pub fn accounting_bytes(&self) -> usize {
        self.accounting_bytes
    }
}
impl PartialEq for WireDocument {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest
    }
}
impl Eq for WireDocument {}

#[derive(Debug)]
struct Node {
    id: String,
    kind: String,
    payload: Value,
    children: Vec<String>,
}
#[derive(Default)]
struct Budget {
    bytes: usize,
    utf16: usize,
    media: usize,
    tables: usize,
}
impl Budget {
    fn text(&mut self, v: &Value, max: usize, nonempty: bool) -> Result<String, Error> {
        let s = text(v, max, nonempty)?;
        self.bytes += s.len();
        self.utf16 += s.encode_utf16().count();
        limit(self.bytes <= crate::limits::document_text_bytes())?;
        Ok(s)
    }
}
fn valid(ok: bool) -> Result<(), Error> {
    if ok { Ok(()) } else { Err(Error::InvalidInput) }
}
fn limit(ok: bool) -> Result<(), Error> {
    if ok {
        Ok(())
    } else {
        Err(Error::LimitExceeded)
    }
}
fn fields(v: &Value, names: &[&str]) -> Result<(), Error> {
    let o = v.as_object().ok_or(Error::InvalidInput)?;
    valid(o.len() == names.len() && names.iter().all(|n| o.contains_key(*n)))
}
fn text(v: &Value, max: usize, nonempty: bool) -> Result<String, Error> {
    let s = v.as_str().ok_or(Error::InvalidInput)?;
    valid(!nonempty || !s.is_empty())?;
    limit(s.len() <= max)?;
    Ok(s.to_owned())
}
fn integer(v: &Value, max: u64) -> Result<u64, Error> {
    // ABI Index is an integral JSON value, not a canonical integer lexeme.
    // Work on decimal digits so 1.00000000000000000001 cannot round to 1.
    let raw = v.as_number().ok_or(Error::InvalidInput)?.to_string();
    valid(!raw.starts_with('-'))?;
    let (mantissa, exponent) = if let Some(i) = raw.find(['e', 'E']) {
        (
            &raw[..i],
            raw[i + 1..]
                .parse::<i64>()
                .map_err(|_| Error::InvalidInput)?,
        )
    } else {
        (raw.as_str(), 0)
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let all = format!("{whole}{fraction}");
    let mut digits = all.trim_start_matches('0');
    valid(!digits.is_empty())?;
    let scale = exponent
        .checked_sub(fraction.len() as i64)
        .ok_or(Error::InvalidInput)?;
    let zeroes = if scale < 0 {
        let remove = scale
            .checked_neg()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(Error::InvalidInput)?;
        valid(remove < digits.len())?;
        let (head, tail) = digits.split_at(digits.len() - remove);
        valid(tail.bytes().all(|c| c == b'0'))?;
        digits = head;
        0
    } else {
        usize::try_from(scale).map_err(|_| Error::InvalidInput)?
    };
    valid(
        digits
            .len()
            .checked_add(zeroes)
            .is_some_and(|n| n <= max.to_string().len()),
    )?;
    let number = digits.parse::<u64>().map_err(|_| Error::InvalidInput)? * 10u64.pow(zeroes as u32);
    valid(number >= 1 && number <= max)?;
    Ok(number)
}
fn block(kind: &str) -> bool {
    matches!(
        kind,
        "paragraph"
            | "heading"
            | "blockquote"
            | "bullet_list"
            | "ordered_list"
            | "task_list"
            | "code_block"
            | "horizontal_rule"
            | "table"
    )
}
pub(super) fn child_allowed(parent: &str, child: &str) -> bool {
    match parent {
        "document" | "blockquote" | "list_item" | "task_item" => block(child),
        "paragraph" | "heading" => matches!(child, "text" | "hard_break" | "image" | "reference"),
        "bullet_list" | "ordered_list" => child == "list_item",
        "task_list" => child == "task_item",
        "table" => child == "table_row",
        "table_row" => child == "table_cell",
        "table_cell" => child == "paragraph",
        _ => false,
    }
}
fn link(v: &mut Value, policy: &impl LinkAdmission, budget: &mut Budget) -> Result<(), Error> {
    fields(v, &["tag", "value"])?;
    match v["tag"].as_str().ok_or(Error::InvalidInput)? {
        "Route" => {
            fields(&v["value"], &["name", "parameters"])?;
            let name = budget.text(
                &v["value"]["name"],
                crate::limits::document_key_bytes(),
                true,
            )?;
            let params = v["value"]["parameters"]
                .as_array()
                .ok_or(Error::InvalidInput)?;
            let mut sorted = BTreeMap::new();
            for p in params {
                fields(p, &["name", "value"])?;
                let n = budget.text(&p["name"], crate::limits::document_key_bytes(), true)?;
                let value =
                    budget.text(&p["value"], crate::limits::document_link_bytes(), false)?;
                valid(sorted.insert(n, value).is_none())?;
            }
            if !policy.allows_route(&name, &sorted) {
                return Err(Error::LinkRejected);
            }
            v["value"]["parameters"] = Value::Array(
                sorted
                    .into_iter()
                    .map(|(name, value)| json!({"name":name,"value":value}))
                    .collect(),
            );
        }
        "External" => {
            fields(&v["value"], &["href"])?;
            let href = budget.text(
                &v["value"]["href"],
                crate::limits::document_link_bytes(),
                true,
            )?;
            if !policy.allows_external(&href) {
                return Err(Error::LinkRejected);
            }
        }
        _ => return Err(Error::InvalidInput),
    }
    Ok(())
}
fn node(v: &Value, policy: &impl LinkAdmission, budget: &mut Budget) -> Result<Node, Error> {
    fields(v, &["id", "content"])?;
    let id = text(&v["id"], crate::limits::document_node_id_bytes(), true)?;
    fields(&v["content"], &["tag", "value"])?;
    let kind = text(&v["content"]["tag"], 32, true)?;
    let mut p = v["content"]["value"].clone();
    let mut children = vec![];
    match kind.as_str() {
        "document" | "paragraph" | "blockquote" | "bullet_list" | "task_list" | "list_item"
        | "table" | "table_row" | "heading" | "ordered_list" | "task_item" | "table_cell" => {
            let extra = match kind.as_str() {
                "heading" => Some("level"),
                "ordered_list" => Some("start"),
                "task_item" => Some("checked"),
                "table_cell" => Some("header"),
                _ => None,
            };
            if let Some(extra) = extra {
                fields(&p, &["children", extra])?;
            } else {
                fields(&p, &["children"])?;
            }
            match kind.as_str() {
                "heading" => p["level"] = json!(integer(&p["level"], 6)?),
                "ordered_list" => {
                    p["start"] = json!(integer(
                        &p["start"],
                        crate::limits::document_ordered_start() as u64
                    )?)
                }
                "task_item" => valid(p["checked"].is_boolean())?,
                "table_cell" => valid(p["header"].is_boolean())?,
                _ => (),
            }
            for child in p["children"].as_array().ok_or(Error::InvalidInput)? {
                children.push(text(child, crate::limits::document_node_id_bytes(), true)?);
            }
            valid(
                !children.is_empty()
                    || matches!(
                        kind.as_str(),
                        "document" | "paragraph" | "heading" | "blockquote"
                    ),
            )?;
            if kind == "table" {
                budget.tables += 1;
                limit(
                    budget.tables <= crate::limits::document_tables()
                        && children.len() <= crate::limits::document_rows(),
                )?;
            }
            if kind == "table_row" {
                limit(children.len() <= crate::limits::document_columns())?;
            }
        }
        "code_block" => {
            fields(&p, &["text", "language"])?;
            budget.text(&p["text"], crate::limits::document_text_bytes(), false)?;
            if !p["language"].is_null() {
                budget.text(
                    &p["language"],
                    crate::limits::document_language_bytes(),
                    false,
                )?;
            }
        }
        "text" => {
            fields(&p, &["text", "marks"])?;
            budget.text(&p["text"], crate::limits::document_text_bytes(), false)?;
            let marks = p["marks"].as_array_mut().ok_or(Error::InvalidInput)?;
            limit(marks.len() <= 5)?;
            let order = ["strong", "emphasis", "strike", "code", "link"];
            let mut seen = BTreeSet::new();
            for mark in marks.iter_mut() {
                fields(mark, &["tag", "value"])?;
                let tag = text(&mark["tag"], 16, true)?;
                valid(order.contains(&tag.as_str()) && seen.insert(tag.clone()))?;
                if tag == "link" {
                    link(&mut mark["value"], policy, budget)?;
                } else {
                    valid(mark["value"].is_null())?;
                }
            }
            marks.sort_by_key(|m| order.iter().position(|k| m["tag"] == *k).unwrap());
        }
        "image" => {
            fields(&p, &["resource_key", "alt", "caption"])?;
            budget.text(
                &p["resource_key"],
                crate::limits::document_key_bytes(),
                false,
            )?;
            budget.text(&p["alt"], crate::limits::document_text_bytes(), false)?;
            if !p["caption"].is_null() {
                budget.text(&p["caption"], crate::limits::document_text_bytes(), false)?;
            }
            budget.media += 1;
        }
        "reference" => {
            fields(&p, &["reference_key", "label"])?;
            budget.text(
                &p["reference_key"],
                crate::limits::document_key_bytes(),
                false,
            )?;
            budget.text(&p["label"], crate::limits::document_label_bytes(), false)?;
            budget.media += 1;
        }
        "hard_break" | "horizontal_rule" => valid(p.is_null())?,
        _ => return Err(Error::InvalidInput),
    }
    limit(budget.media <= crate::limits::document_media())?;
    Ok(Node {
        id,
        kind,
        payload: p,
        children,
    })
}

/// Validate every input node/edge before canonical preorder and text merging.
/// Only explicitly approved link targets are accepted. Input/output framing has
/// a separate 4 MiB ceiling and does not change the ordinary wire reader.
pub fn decode(raw: &str, policy: &impl LinkAdmission) -> Result<WireDocument, Error> {
    limit(raw.len() <= crate::limits::document_wire_bytes())?;
    let v = super::super::wire::parse_bounded(
        raw,
        crate::limits::document_parse_nodes(),
        crate::limits::document_nodes(),
    )
    .map_err(|e| {
        if e.contains("budget") {
            Error::LimitExceeded
        } else {
            Error::InvalidInput
        }
    })?;
    fields(&v, &["version", "root", "nodes"])?;
    integer(&v["version"], 1)?;
    let root = text(&v["root"], crate::limits::document_node_id_bytes(), true)?;
    let input = v["nodes"].as_array().ok_or(Error::InvalidInput)?;
    valid(!input.is_empty())?;
    limit(input.len() <= crate::limits::document_nodes())?;
    let mut budget = Budget::default();
    let mut nodes = input
        .iter()
        .map(|v| node(v, policy, &mut budget))
        .collect::<Result<Vec<_>, _>>()?;
    let mut index = BTreeMap::new();
    for (i, n) in nodes.iter().enumerate() {
        valid(index.insert(n.id.clone(), i).is_none())?;
    }
    let root_index = *index.get(&root).ok_or(Error::InvalidInput)?;
    valid(nodes[root_index].kind == "document")?;
    let mut parents = vec![0usize; nodes.len()];
    for n in &nodes {
        for c in &n.children {
            let i = *index.get(c).ok_or(Error::InvalidInput)?;
            valid(child_allowed(&n.kind, &nodes[i].kind))?;
            parents[i] += 1;
            valid(parents[i] == 1 && i != root_index)?;
        }
        if n.kind == "table" {
            let width = nodes[index[&n.children[0]]].children.len();
            valid(
                n.children
                    .iter()
                    .all(|c| nodes[index[c]].children.len() == width),
            )?;
        }
    }
    let mut order = vec![];
    let mut stack = vec![(root_index, 1)];
    while let Some((i, depth)) = stack.pop() {
        limit(depth <= crate::limits::document_depth())?;
        order.push(i);
        for c in nodes[i].children.iter().rev() {
            stack.push((index[c], depth + 1));
        }
    }
    valid(order.len() == nodes.len())?;
    // Each input node is now reachable once, so merging cannot hide malformed
    // or oversized nodes and needs no cycle checks of its own.
    let mut removed = BTreeSet::new();
    for i in order.iter().copied() {
        let mut children: Vec<String> = vec![];
        for id in nodes[i].children.clone() {
            let current = index[&id];
            if let Some(last) = children.last() {
                let previous = index[last];
                if nodes[previous].kind == "text"
                    && nodes[current].kind == "text"
                    && nodes[previous].payload["marks"] == nodes[current].payload["marks"]
                {
                    let suffix = nodes[current].payload["text"].as_str().unwrap().to_owned();
                    if let Value::String(prefix) = &mut nodes[previous].payload["text"] {
                        prefix.push_str(&suffix);
                    }
                    // Equal link marks occur only once in the merged backing.
                    budget.utf16 -= mark_units(&nodes[current].payload["marks"]);
                    removed.insert(current);
                    continue;
                }
            }
            children.push(id);
        }
        if nodes[i].payload.get("children").is_some() {
            nodes[i].payload["children"] = json!(children);
        }
    }
    if nodes[root_index].children.is_empty() {
        let id = (0..)
            .map(|i| format!("_n{i}"))
            .find(|id| !index.contains_key(id))
            .unwrap();
        nodes[root_index].payload["children"] = json!([id]);
        nodes.push(Node {
            id,
            kind: "paragraph".into(),
            payload: json!({"children":[]}),
            children: vec![],
        });
        order.push(nodes.len() - 1);
    }
    let normalized: Vec<_> = order
        .into_iter()
        .filter(|i| !removed.contains(i))
        .map(|i| {
            let n = &nodes[i];
            json!({"id":n.id,"content":{"tag":n.kind,"value":n.payload}})
        })
        .collect();
    let count = normalized.len();
    limit(count <= crate::limits::document_nodes())?;
    let normalized = json!({"version":1,"root":root,"nodes":normalized});
    let canonical = normalized.to_string();
    limit(canonical.len() <= crate::limits::document_wire_bytes())?;
    let accounting_bytes = canonical
        .len()
        .max(4 * budget.utf16 + 256 * count + 64 * (count - 1));
    let digest = Sha256::digest(canonical.as_bytes()).into();
    Ok(WireDocument {
        canonical,
        normalized,
        digest,
        node_count: count,
        accounting_bytes,
    })
}

fn mark_units(marks: &Value) -> usize {
    marks
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["tag"] == "link")
        .map(|m| {
            let target = &m["value"];
            let units = |v: &Value| v.as_str().unwrap().encode_utf16().count();
            if target["tag"] == "External" {
                units(&target["value"]["href"])
            } else {
                units(&target["value"]["name"])
                    + target["value"]["parameters"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|p| units(&p["name"]) + units(&p["value"]))
                        .sum::<usize>()
            }
        })
        .sum()
}
