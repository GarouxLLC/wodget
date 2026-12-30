//! Policy-bound Tier 2 `document_editor` host `view` adapter admission over
//! ordinary closed Wodget records (zero `Type::Document*` handles or built-in
//! `doc_engine` services).
use crate::{
    Diagnostic,
    ast::*,
    providers::{Binding, Transport},
};
use serde_json::{Value, json};

pub(crate) const PARTS: &[&str] = &[
    "root",
    "paragraph",
    "heading",
    "list",
    "table",
    "cell",
    "code",
    "image",
    "reference",
    "selection",
];

pub(crate) fn registered(binding: &Binding, kind: OperationKind) -> bool {
    binding.transport == Transport::Host
        && binding.path.is_empty()
        && binding.configuration.is_none()
        && binding.adapter.as_deref() == Some("document_editor")
        && kind == OperationKind::View
}

fn shape(p: &Program, ty: &Type, expected: &Value, work: &mut usize, depth: usize) -> bool {
    *work += 1;
    if *work > crate::limits::editor_schema_work() || depth > crate::limits::editor_schema_depth() {
        return false;
    }
    if let Some(name) = expected.as_str() {
        return match name {
            "text" => *ty == Type::Text,
            "number" => *ty == Type::Number,
            "bool" => *ty == Type::Bool,
            _ => false,
        };
    }
    if let Some(e) = expected.get("$list") {
        return matches!(ty, Type::List(t) if shape(p, t, e, work, depth + 1));
    }
    if let Some(e) = expected.get("$option") {
        return matches!(ty, Type::Option(t) if shape(p, t, e, work, depth + 1));
    }
    if let Some(e) = expected.get("$union") {
        let Type::Record(n) = ty else { return false };
        let Some(u) = p.unions.iter().find(|u| &u.name == n) else {
            return false;
        };
        let fields = e.as_object().unwrap();
        return fields.len() == u.variants.len()
            && u.variants.iter().all(|(tag, t)| {
                fields.get(tag).is_some_and(|e| match t {
                    None => e.is_null(),
                    Some(t) => !e.is_null() && shape(p, t, e, work, depth + 1),
                })
            });
    }
    let Some(actual) = super::service_contracts::fields(p, ty) else {
        return false;
    };
    let Some(fields) = expected.as_object() else {
        return false;
    };
    fields.len() == actual.len()
        && fields.iter().all(|(k, e)| {
            actual
                .get(k)
                .is_some_and(|t| shape(p, t, e, work, depth + 1))
        })
}

fn doc_document_schema() -> Value {
    json!({
        "blocks": {
            "$list": {
                "id": "text",
                "kind": "text",
                "level": "number",
                "start": "number",
                "language": "text",
                "text": "text",
                "inlines": {
                    "$list": {
                        "id": "text",
                        "kind": "text",
                        "text": "text",
                        "marks": {
                            "$list": {
                                "kind": "text",
                                "href": "text"
                            }
                        },
                        "key": "text",
                        "alt": "text"
                    }
                },
                "items": {
                    "$list": {
                        "id": "text",
                        "text": "text",
                        "checked": "bool"
                    }
                },
                "rows": {
                    "$list": {
                        "header": "bool",
                        "cells": { "$list": "text" }
                    }
                }
            }
        },
        "outline": {
            "$list": {
                "node": "text",
                "level": "number",
                "text": "text"
            }
        }
    })
}

fn edit_command_schema() -> Value {
    json!({
        "kind": "text",
        "block_id": "text",
        "index": "number",
        "text": "text",
        "level": "number",
        "mark": "text",
        "href": "text",
        "language": "text"
    })
}

fn input_schema() -> Value {
    let style: serde_json::Map<String, Value> = PARTS
        .iter()
        .map(|part| ((*part).to_owned(), Value::String("text".into())))
        .collect();
    json!({
        "document": doc_document_schema(),
        "revision": "number",
        "editable": "bool",
        "style": style,
        "command": { "$option": edit_command_schema() },
        "command_seq": "number"
    })
}

fn event_schema() -> Value {
    json!({
        "$union": {
            "Ready": {
                "revision": "number",
                "blocks": "number"
            },
            "Changed": {
                "revision": "number",
                "sequence": "number",
                "document": doc_document_schema()
            },
            "SelectionChanged": {
                "block_id": "text",
                "block_kind": "text",
                "marks": { "$list": "text" },
                "can_undo": "bool",
                "can_redo": "bool"
            },
            "CommandApplied": {
                "command_seq": "number",
                "changed": "bool",
                "sequence": "number"
            },
            "Rejected": {
                "reason": "text"
            }
        }
    })
}

pub(crate) fn admit(p: &Program, op: &Operation, b: &Binding) -> Result<Binding, Diagnostic> {
    if !registered(b, op.kind) {
        return Err(Diagnostic::new(
            "PROVIDER_BINDING",
            "document_editor requires a host view binding with no configuration",
            1,
            1,
        ));
    }
    let mut work = 0usize;
    let ok = shape(p, &op.input, &input_schema(), &mut work, 0)
        && shape(p, &op.output, &event_schema(), &mut work, 0);
    if !ok {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "document_editor requires ordinary DocDocument record EditorInput/EditorEvent contract and no configuration",
            1,
            1,
        ));
    }
    Ok(b.clone())
}

/// Canonical JavaScript editor core shared by both the legacy web backend
/// (`WEB_ADAPTER`) and the WASM DOM shell (`HOST_VIEW_DOCUMENT_EDITOR`).
/// Operates strictly behind the opaque host container boundary over ordinary
/// typed `DocDocument` records with bounded incremental history (`<= 256 KiB`),
/// selection/focus preservation across round trips, accurate command change
/// reporting, read-only rejection, revision replacement history reset, and
/// clean disposal.
macro_rules! document_editor_core_js {
    () => {
        concat!(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/document_editor_core.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/history_immediate.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/model_before.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/model_immediate.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/diff_before.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/diff_immediate.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/selection_before.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/selection_immediate.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/paste_before.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/paste_immediate.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/rich_paste_before.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/rich_paste_immediate.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/command_before.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/command_immediate.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/init_before.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/init_immediate.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/dispose_before.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/dispose_immediate.mjs"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/backends/wasm/dom_shell/assets/adapters/editor/tail.mjs"
            )),
        )
    };
}
pub(crate) use document_editor_core_js;

/// Web backend `document_editor` host view adapter backed by the shared
/// canonical `createDocumentEditorCore` engine (ordinary records, opaque
/// container, zero `contentStore` / `Type::Document*`).
pub(crate) const WEB_ADAPTER: &str = concat!(
    document_editor_core_js!(),
    r#"
hostAdapters.document_editor={
 validate(v){if(!v||typeof v!=='object'||!v.document||!Array.isArray(v.document.blocks))fail('VALUE_REJECTED');},
 create(root,emit){return createDocumentEditorCore(root,emit);}
};
"#
);
