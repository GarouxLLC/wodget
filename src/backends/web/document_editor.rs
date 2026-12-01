//! Closed editor ABI admission. Nominal record names remain author-selected;
//! fields, enum members, scalar domains and actor-local boundaries are exact.
use crate::{
    Diagnostic,
    ast::*,
    providers::{Binding, Transport},
    values::Scalar,
};
use serde_json::{Value, json};

pub(crate) fn registered(binding: &Binding, kind: OperationKind) -> bool {
    binding.transport == Transport::Host
        && binding.path.is_empty()
        && binding.configuration.is_none()
        && matches!(
            (binding.adapter.as_deref(), kind),
            (Some("document_editor"), OperationKind::View)
                | (Some("editor_command"), OperationKind::Mutation)
                | (Some("editor_state"), OperationKind::Query)
        )
}
fn scalar(p: &Program, ty: &Type, name: &str) -> bool {
    let Type::Record(n) = ty else { return false };
    match (name, p.scalars.get(n)) {
        (
            "id",
            Some(Scalar::Text {
                max_utf8_bytes,
                max_utf16_units,
            }),
        ) => {
            *max_utf8_bytes == crate::limits::editor_id_bytes()
                && max_utf16_units.is_none_or(|n| n >= crate::limits::editor_id_bytes())
        }
        (
            "u64",
            Some(Scalar::Integer {
                bits: 64,
                signed: false,
            }),
        ) => true,
        (
            "index",
            Some(Scalar::Integer {
                bits: 32,
                signed: false,
            }),
        ) => true,
        _ => false,
    }
}
fn shape(p: &Program, ty: &Type, expected: &Value, work: &mut usize, depth: usize) -> bool {
    *work += 1;
    if *work > crate::limits::editor_schema_work() || depth > crate::limits::editor_schema_depth() {
        return false;
    }
    if let Some(name) = expected.as_str() {
        return match name {
            "text" => *ty == Type::Text,
            "bool" => *ty == Type::Bool,
            "document_value" => *ty == Type::DocumentValue,
            "image" => *ty == Type::Asset(crate::assets::bundle::AssetKind::Image),
            "editor" => *ty == Type::ElementRef(crate::values::references::Kind::Editor),
            _ => scalar(p, ty, name),
        };
    }
    if let Some(e) = expected.get("$list") {
        return matches!(ty,Type::List(t) if shape(p,t,e,work,depth+1));
    }
    if let Some(e) = expected.get("$option") {
        return matches!(ty,Type::Option(t) if shape(p,t,e,work,depth+1));
    }
    if let Some(e) = expected.get("$enum") {
        let values = e
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect::<Vec<_>>();
        return super::service_contracts::enumeration(p, ty, &values);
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
fn toolbar() -> Value {
    json!({"marks":{"$list":{"$enum":["strong","emphasis","strike","code"]}},"link_active":"bool","block_kind":{"$enum":["document","paragraph","heading","blockquote","bullet_list","ordered_list","task_list","list_item","task_item","table","table_row","table_cell","text","hard_break","horizontal_rule","code_block","image","reference"]},"in_table":"bool","can_undo":"bool","can_redo":"bool","sequence":"u64","dedup_epoch":"u64"})
}
fn events() -> Value {
    json!({"session_id":"id","attachment_generation":"u64","incarnation":"id","event":{"$union":{
        "changed":{"session_id":"id","base_revision":"u64","sequence":"u64","document":"document_value"},
        "selection":toolbar(),"reference_activated":{"key":"text"},
        "rejected":{"reason":{"$enum":["schema","limit","stale_command","unsupported_context","paste_rejected","readonly"]}},
        "conflict":{"incoming_revision":"u64","local_sequence":"u64"},
        "history_reset":{"reason":{"$enum":["history_budget"]}},
        "ack_rejected":{"reason":{"$enum":["invalid_ack","ack_expired"]},"latest_sequence":"u64"},
        "reset":{"reset_epoch":"u64","sequence":"u64","reason":{"$enum":["initial","explicit_reset","session_changed"]}}
    }}})
}
fn commands() -> Value {
    let link = json!({"$union":{"External":{"href":"text"},"Route":{"name":"text","parameters":{"$list":{"name":"text","value":"text"}}}}});
    let mut tags = serde_json::Map::new();
    for name in [
        "undo",
        "redo",
        "toggle_strong",
        "toggle_emphasis",
        "toggle_strike",
        "toggle_code",
        "paragraph",
        "bullet_list",
        "ordered_list",
        "task_list",
        "blockquote",
        "remove_link",
        "add_row_after",
        "add_column_after",
        "delete_row",
        "delete_column",
        "delete_table",
    ] {
        tags.insert(name.into(), Value::Null);
    }
    tags.insert("heading".into(), json!({"level":"index"}));
    tags.insert("set_link".into(), link);
    tags.insert(
        "insert_table".into(),
        json!({"rows":"index","columns":"index"}),
    );
    tags.insert(
        "insert_image".into(),
        json!({"resource_key":"text","alt":"text","caption":{"$option":"text"}}),
    );
    tags.insert(
        "insert_reference".into(),
        json!({"reference_key":"text","label":"text"}),
    );
    json!({"$union":tags})
}
pub(crate) fn admit(p: &Program, op: &Operation, binding: &Binding) -> Result<Binding, Diagnostic> {
    let adapter = binding.adapter.as_deref().unwrap_or("");
    let mut work = 0;
    let input = match adapter {
        "document_editor" => {
            let style: serde_json::Map<String, Value> = super::document_reader::PARTS
                .iter()
                .map(|k| ((*k).into(), json!("text")))
                .collect();
            json!({"session_id":"id","revision":"u64","ack_sequence":{"$option":"u64"},"ack_incarnation":{"$option":"id"},"document":"document_value","editable":"bool","reset_epoch":"u64","images":{"$list":{"key":"text","image":"image"}},"references":{"$list":{"key":"text","label":"text","enabled":"bool"}},"style":style})
        }
        "editor_command" => {
            json!({"target":"editor","session_id":"id","incarnation":"id","request_id":"id","expected_sequence":"u64","dedup_epoch":"u64","command":commands()})
        }
        _ => json!({"target":"editor","session_id":"id"}),
    };
    let output = match adapter {
        "document_editor" => shape(p, &op.output, &events(), &mut work, 0),
        "editor_command" => super::service_contracts::result(p, &op.output, |t| {
            shape(
                p,
                t,
                &json!({"sequence":"u64","changed":"bool","dedup_epoch":"u64"}),
                &mut 0,
                0,
            )
        }),
        _ => super::service_contracts::result(p, &op.output, |t| {
            shape(
                p,
                t,
                &json!({"incarnation":"id","reset_epoch":"u64","state":toolbar()}),
                &mut 0,
                0,
            )
        }),
    };
    if !p.native_profile
        || !registered(binding, op.kind)
        || !shape(p, &op.input, &input, &mut work, 0)
        || !output
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "editor services require the exact UIX-07 editor ABI without configuration",
            0,
            0,
        ));
    }
    Ok(binding.clone())
}
