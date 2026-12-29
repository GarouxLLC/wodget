//! Synthetic local document responses for the UIX component showcase and tests.
//!
//! All document endpoints return the ordinary typed `DocDocument` record
//! representation (`{ blocks, outline }`) matching `platform.doc.markdown.v1`
//! and the Tier 2 `document_editor` host view adapter.
use crate::values::documents::{self, Format, NoLinks, ParseOptions};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Converts Markdown text into the ordinary typed `DocDocument` JSON record
/// (`{ blocks: [...], outline: [...] }`) used across Wodget document examples,
/// fixtures, and the `document_editor` host view adapter.
pub fn markdown_to_doc_record(source: &str) -> Result<Value, u16> {
    let document = documents::parse(
        source,
        Format::Markdown,
        ParseOptions { references: true },
        &NoLinks,
    )
    .map_err(|_| 500u16)?
    .document;
    let wire: Value = serde_json::from_str(document.canonical()).map_err(|_| 500u16)?;
    canonical_wire_to_doc_record(&wire).ok_or(500u16)
}

fn canonical_wire_to_doc_record(wire: &Value) -> Option<Value> {
    let root_id = wire.get("root")?.as_str()?;
    let nodes = wire.get("nodes")?.as_array()?;
    let mut by_id: BTreeMap<&str, &Value> = BTreeMap::new();
    for node in nodes {
        let id = node.get("id")?.as_str()?;
        by_id.insert(id, node.get("content")?);
    }

    let root_content = by_id.get(root_id)?;
    let root_children = root_content.get("value")?.get("children")?.as_array()?;

    let mut blocks: Vec<Value> = Vec::new();
    let mut outline: Vec<Value> = Vec::new();

    for (idx, child_id_val) in root_children.iter().enumerate() {
        let child_id = child_id_val.as_str()?;
        let Some(content) = by_id.get(child_id) else {
            continue;
        };
        let bid = format!("b{}", idx + 1);
        let tag = content.get("tag")?.as_str()?;
        let payload = content.get("value")?;

        match tag {
            "heading" => {
                let level = payload
                    .get("level")
                    .and_then(Value::as_u64)
                    .unwrap_or(2)
                    .clamp(1, 6);
                let inlines = collect_inlines(payload.get("children"), &by_id, &bid);
                let text = flatten_inlines(&inlines);
                outline.push(json!({
                    "node": bid,
                    "level": level,
                    "text": text,
                }));
                blocks.push(json!({
                    "id": bid,
                    "kind": "heading",
                    "level": level,
                    "start": 0,
                    "language": "",
                    "text": text,
                    "inlines": inlines,
                    "items": [],
                    "rows": [],
                }));
            }
            "paragraph" => {
                let inlines = collect_inlines(payload.get("children"), &by_id, &bid);
                let text = flatten_inlines(&inlines);
                blocks.push(json!({
                    "id": bid,
                    "kind": "paragraph",
                    "level": 0,
                    "start": 0,
                    "language": "",
                    "text": text,
                    "inlines": inlines,
                    "items": [],
                    "rows": [],
                }));
            }
            "blockquote" => {
                let mut inlines = Vec::new();
                if let Some(children) = payload.get("children").and_then(Value::as_array) {
                    for (p_idx, p_id_val) in children.iter().enumerate() {
                        if p_idx > 0 {
                            inlines.push(json!({
                                "id": format!("{bid}-i{}", inlines.len() + 1),
                                "kind": "hard_break",
                                "text": "",
                                "marks": [],
                                "key": "",
                                "alt": "",
                            }));
                        }
                        if let Some(p_id) = p_id_val.as_str()
                            && let Some(p_content) = by_id.get(p_id)
                        {
                            let part = collect_inlines(
                                p_content.get("value").and_then(|v| v.get("children")),
                                &by_id,
                                &bid,
                            );
                            for mut item in part {
                                item["id"] = json!(format!("{bid}-i{}", inlines.len() + 1));
                                inlines.push(item);
                            }
                        }
                    }
                }
                if inlines.is_empty() {
                    inlines.push(empty_text_inline(&bid, 1));
                }
                let text = flatten_inlines(&inlines);
                blocks.push(json!({
                    "id": bid,
                    "kind": "blockquote",
                    "level": 0,
                    "start": 0,
                    "language": "",
                    "text": text,
                    "inlines": inlines,
                    "items": [],
                    "rows": [],
                }));
            }
            "bullet_list" | "ordered_list" | "task_list" => {
                let start = if tag == "ordered_list" {
                    payload.get("start").and_then(Value::as_u64).unwrap_or(1)
                } else {
                    0
                };
                let mut items = Vec::new();
                if let Some(children) = payload.get("children").and_then(Value::as_array) {
                    for (item_idx, item_id_val) in children.iter().enumerate() {
                        let Some(item_id) = item_id_val.as_str() else {
                            continue;
                        };
                        let Some(item_content) = by_id.get(item_id) else {
                            continue;
                        };
                        let item_val = item_content.get("value");
                        let checked = item_val
                            .and_then(|v| v.get("checked"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let item_text =
                            extract_nested_text(item_val.and_then(|v| v.get("children")), &by_id);
                        items.push(json!({
                            "id": format!("{bid}-t{}", item_idx + 1),
                            "text": item_text,
                            "checked": checked,
                        }));
                    }
                }
                let text = items
                    .iter()
                    .filter_map(|it| it.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n");
                blocks.push(json!({
                    "id": bid,
                    "kind": tag,
                    "level": 0,
                    "start": start,
                    "language": "",
                    "text": text,
                    "inlines": [],
                    "items": items,
                    "rows": [],
                }));
            }
            "code_block" => {
                let text = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let language = payload
                    .get("language")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                blocks.push(json!({
                    "id": bid,
                    "kind": "code_block",
                    "level": 0,
                    "start": 0,
                    "language": language,
                    "text": text,
                    "inlines": [],
                    "items": [],
                    "rows": [],
                }));
            }
            "horizontal_rule" => {
                blocks.push(json!({
                    "id": bid,
                    "kind": "horizontal_rule",
                    "level": 0,
                    "start": 0,
                    "language": "",
                    "text": "",
                    "inlines": [],
                    "items": [],
                    "rows": [],
                }));
            }
            "table" => {
                let mut rows = Vec::new();
                if let Some(row_ids) = payload.get("children").and_then(Value::as_array) {
                    for (row_idx, row_id_val) in row_ids.iter().enumerate() {
                        let Some(row_id) = row_id_val.as_str() else {
                            continue;
                        };
                        let Some(row_content) = by_id.get(row_id) else {
                            continue;
                        };
                        let mut cells = Vec::new();
                        let mut is_header = row_idx == 0;
                        if let Some(cell_ids) = row_content
                            .get("value")
                            .and_then(|v| v.get("children"))
                            .and_then(Value::as_array)
                        {
                            for cell_id_val in cell_ids {
                                let Some(cell_id) = cell_id_val.as_str() else {
                                    continue;
                                };
                                let Some(cell_content) = by_id.get(cell_id) else {
                                    continue;
                                };
                                let cell_val = cell_content.get("value");
                                if let Some(h) = cell_val
                                    .and_then(|v| v.get("header"))
                                    .and_then(Value::as_bool)
                                {
                                    is_header = h;
                                }
                                cells.push(extract_nested_text(
                                    cell_val.and_then(|v| v.get("children")),
                                    &by_id,
                                ));
                            }
                        }
                        rows.push(json!({
                            "header": is_header,
                            "cells": cells,
                        }));
                    }
                }
                let text = rows
                    .iter()
                    .filter_map(|r| r.get("cells").and_then(Value::as_array))
                    .map(|cells| {
                        cells
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" | ")
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                blocks.push(json!({
                    "id": bid,
                    "kind": "table",
                    "level": 0,
                    "start": 0,
                    "language": "",
                    "text": text,
                    "inlines": [],
                    "items": [],
                    "rows": rows,
                }));
            }
            _ => {}
        }
    }

    if blocks.is_empty() {
        blocks.push(json!({
            "id": "b1",
            "kind": "paragraph",
            "level": 0,
            "start": 0,
            "language": "",
            "text": "",
            "inlines": [empty_text_inline("b1", 1)],
            "items": [],
            "rows": [],
        }));
    }

    Some(json!({
        "blocks": blocks,
        "outline": outline,
    }))
}

fn empty_text_inline(block_id: &str, idx: usize) -> Value {
    json!({
        "id": format!("{block_id}-i{idx}"),
        "kind": "text",
        "text": "",
        "marks": [],
        "key": "",
        "alt": "",
    })
}

fn collect_inlines(
    children: Option<&Value>,
    by_id: &BTreeMap<&str, &Value>,
    block_id: &str,
) -> Vec<Value> {
    let mut out = Vec::new();
    let Some(ids) = children.and_then(Value::as_array) else {
        out.push(empty_text_inline(block_id, 1));
        return out;
    };
    for id_val in ids {
        let Some(id) = id_val.as_str() else {
            continue;
        };
        let Some(content) = by_id.get(id) else {
            continue;
        };
        let tag = content.get("tag").and_then(Value::as_str).unwrap_or("");
        let payload = content.get("value");
        let inline_id = format!("{block_id}-i{}", out.len() + 1);
        match tag {
            "text" => {
                let text = payload
                    .and_then(|v| v.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut marks = Vec::new();
                if let Some(raw_marks) = payload
                    .and_then(|v| v.get("marks"))
                    .and_then(Value::as_array)
                {
                    for m in raw_marks {
                        let kind = m.get("tag").and_then(Value::as_str).unwrap_or("");
                        if kind.is_empty() {
                            continue;
                        }
                        let href = if kind == "link" {
                            m.get("value")
                                .and_then(|lv| lv.get("value"))
                                .and_then(|inner| inner.get("href"))
                                .and_then(Value::as_str)
                                .unwrap_or("")
                        } else {
                            ""
                        };
                        marks.push(json!({
                            "kind": kind,
                            "href": href,
                        }));
                    }
                }
                out.push(json!({
                    "id": inline_id,
                    "kind": "text",
                    "text": text,
                    "marks": marks,
                    "key": "",
                    "alt": "",
                }));
            }
            "hard_break" => {
                out.push(json!({
                    "id": inline_id,
                    "kind": "hard_break",
                    "text": "",
                    "marks": [],
                    "key": "",
                    "alt": "",
                }));
            }
            "image" => {
                let key = payload
                    .and_then(|v| v.get("resource_key"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let alt = payload
                    .and_then(|v| v.get("alt"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                out.push(json!({
                    "id": inline_id,
                    "kind": "image",
                    "text": "",
                    "marks": [],
                    "key": key,
                    "alt": alt,
                }));
            }
            "reference" => {
                let key = payload
                    .and_then(|v| v.get("reference_key"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let label = payload
                    .and_then(|v| v.get("label"))
                    .and_then(Value::as_str)
                    .unwrap_or(key);
                out.push(json!({
                    "id": inline_id,
                    "kind": "reference",
                    "text": label,
                    "marks": [],
                    "key": key,
                    "alt": "",
                }));
            }
            _ => {}
        }
    }
    if out.is_empty() {
        out.push(empty_text_inline(block_id, 1));
    }
    out
}

fn flatten_inlines(inlines: &[Value]) -> String {
    let mut out = String::new();
    for inln in inlines {
        match inln.get("kind").and_then(Value::as_str).unwrap_or("text") {
            "hard_break" => out.push('\n'),
            "image" => {}
            _ => {
                if let Some(t) = inln.get("text").and_then(Value::as_str) {
                    out.push_str(t);
                }
            }
        }
    }
    out
}

fn extract_nested_text(children: Option<&Value>, by_id: &BTreeMap<&str, &Value>) -> String {
    let Some(ids) = children.and_then(Value::as_array) else {
        return String::new();
    };
    let mut parts = Vec::new();
    for id_val in ids {
        let Some(id) = id_val.as_str() else {
            continue;
        };
        let Some(content) = by_id.get(id) else {
            continue;
        };
        let tag = content.get("tag").and_then(Value::as_str).unwrap_or("");
        let payload = content.get("value");
        match tag {
            "text" => {
                if let Some(t) = payload.and_then(|v| v.get("text")).and_then(Value::as_str) {
                    parts.push(t.to_owned());
                }
            }
            "hard_break" => parts.push("\n".to_owned()),
            "reference" => {
                if let Some(l) = payload.and_then(|v| v.get("label")).and_then(Value::as_str) {
                    parts.push(l.to_owned());
                }
            }
            _ => {
                let nested = extract_nested_text(payload.and_then(|v| v.get("children")), by_id);
                if !nested.is_empty() {
                    parts.push(nested);
                }
            }
        }
    }
    parts.join("")
}

pub(super) fn review_version(body: &[u8]) -> Result<Value, u16> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        version: u8,
    }
    let request: Request = serde_json::from_slice(body).map_err(|_| 400u16)?;
    let source = match request.version {
        1 => "# Release plan\n\nDefine the requirements.\n\n## Delivery\n\nRelease immediately.",
        2 => {
            "# Release plan\n\nDefine the requirements.\n\n## Delivery\n\nRun the validation checklist before release.\n\nKeep an audit record of the decision."
        }
        _ => return Err(404),
    };
    let doc = markdown_to_doc_record(source)?;
    Ok(json!({ "version": request.version, "document": doc }))
}

pub(super) fn interaction_document(body: &[u8]) -> Result<Value, u16> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        revision: String,
    }
    let request: Request = serde_json::from_slice(body).map_err(|_| 400u16)?;
    let source = "# Document overview\n\nSelect any block to anchor an action.\n\n## Details\n\nOrdinary typed records carry blocks and outline.";
    let doc = markdown_to_doc_record(source)?;
    Ok(json!({ "revision": request.revision, "document": doc }))
}

pub(super) fn call(body: &[u8]) -> Result<Value, u16> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        #[serde(default)]
        large: bool,
    }
    let request: Request = if body.is_empty() {
        Request { large: false }
    } else {
        serde_json::from_slice(body).map_err(|_| 400u16)?
    };
    let source = if request.large {
        let mut sections = Vec::with_capacity(40);
        sections.push("# Large synthetic document".to_owned());
        for i in 1..=25 {
            sections.push(format!(
                "## Section {i}\n\nSynthetic paragraph {i} with **bold** and *italic* text for bounded editor latency and incremental undo checks."
            ));
        }
        sections.join("\n\n")
    } else {
        "# Project notes\n\nA **formatted** synthetic document.\n\n- First item\n- Second item"
            .into()
    };
    let doc = markdown_to_doc_record(&source)?;
    Ok(json!({ "document": doc, "source": source }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_fixture_returns_ordinary_doc_document_records_with_outline_and_marks() {
        for payload in [
            br#"{}"#.as_slice(),
            br#"{"large":false}"#,
            br#"{"large":true}"#,
        ] {
            let res = call(payload).expect("document_load response");
            let doc = &res["document"];
            assert!(doc.get("root").is_none(), "must not return retired root");
            assert!(doc.get("nodes").is_none(), "must not return retired nodes");
            let blocks = doc["blocks"].as_array().expect("blocks array");
            let outline = doc["outline"].as_array().expect("outline array");
            assert!(!blocks.is_empty());
            assert!(!outline.is_empty());
            assert_eq!(outline[0]["node"], "b1");
            assert_eq!(outline[0]["level"], 1);
        }

        let small = call(br#"{"large":false}"#).unwrap();
        let p = &small["document"]["blocks"][1];
        assert_eq!(p["kind"], "paragraph");
        let inlines = p["inlines"].as_array().unwrap();
        assert_eq!(inlines.len(), 3);
        assert_eq!(inlines[1]["text"], "formatted");
        assert_eq!(inlines[1]["marks"][0]["kind"], "strong");
    }

    #[test]
    fn review_version_and_interaction_return_typed_doc_records() {
        for version in [1u8, 2u8] {
            let res = review_version(format!(r#"{{"version":{version}}}"#).as_bytes()).unwrap();
            assert_eq!(res["version"], version);
            let doc = &res["document"];
            assert!(doc.get("root").is_none());
            assert!(doc.get("nodes").is_none());
            assert_eq!(doc["outline"].as_array().unwrap().len(), 2);
            assert_eq!(doc["outline"][0]["text"], "Release plan");
            assert_eq!(doc["outline"][1]["text"], "Delivery");
        }
        assert_eq!(review_version(br#"{"version":9}"#).unwrap_err(), 404);

        let inter = interaction_document(br#"{"revision":"v1"}"#).unwrap();
        assert_eq!(inter["revision"], "v1");
        assert!(inter["document"]["blocks"].is_array());
        assert_eq!(inter["document"]["outline"].as_array().unwrap().len(), 2);
    }
}
