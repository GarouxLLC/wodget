//! Published JSON Schemas for the flow contract freeze. The schemas describe
//! the serialized forms for tooling; the Rust parser is authoritative and
//! additionally rejects what these schemas do not express: duplicate keys,
//! duplicate IDs, dangling or misdirected edges, a `schema_version` spelled
//! other than `1` (such as `1.0`), the byte and nesting budgets, a label
//! longer than its bound in UTF-8 bytes, and the tag characters U+E0000 to
//! U+E007F in a label.
use super::contract::{
    ALLOW_ONLY, Endpoint, FORBID, NodeKind, ResultPort, SCHEMA_VERSION, SCHEMA_VERSION_V2,
};
use super::vocabulary::{
    Code, ContractStatus, DependencyKind, EFFECT_FAMILIES, EFFECT_PORT_IDS, HostEffect,
    InvalidReason, LifecyclePort, OperationKind, PortRole, RuleStatus, UnresolvedReason,
    host_adapter_effect, port_role,
};
use crate::providers::host::HostAdapter;
use serde_json::{Value, json};

pub(super) fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
pub(super) fn named(kind: &str, mut properties: Value, keys: &[&str]) -> Value {
    properties["kind"] = json!({"const":kind});
    let mut required = vec!["kind"];
    required.extend_from_slice(keys);
    object(properties, &required)
}
pub(super) fn reference(name: &str) -> Value {
    json!({"$ref":format!("#/$defs/{name}")})
}
pub(super) fn array(item: Value, max: usize) -> Value {
    json!({"type":"array","items":item,"maxItems":max})
}
pub(super) fn one_of(names: &[&str]) -> Value {
    json!({"oneOf":names.iter().map(|name| reference(name)).collect::<Vec<_>>()})
}
pub(super) fn names<T: Copy>(all: &[T], name: impl Fn(T) -> &'static str) -> Value {
    json!(all.iter().map(|item| name(*item)).collect::<Vec<_>>())
}
pub(super) fn document(name: &str, root: Value, defs: Value) -> Value {
    let mut result = root;
    result["$schema"] = json!("https://json-schema.org/draft/2020-12/schema");
    result["$id"] = json!(format!("urn:interface:flow-contract:{name}:1"));
    result["$defs"] = defs;
    result
}
/// The owner of an input site as `contract::valid_input_owner` admits it:
/// `actor:` and a source name, or `component:` and either a source name or
/// `M$PATH::Name` for a library component.
pub(super) const OWNER: &str = r"(?:(?:actor|component):[A-Za-z_][A-Za-z0-9_-]*|component:M\$(?:[A-Za-z0-9._-]*[A-Za-z0-9_-]/){0,31}[A-Za-z0-9._-]*\.(?:wodget|ifc)::[A-Za-z_][A-Za-z0-9_-]*)";

/// Definitions shared by the contract and the review-record schemas.
pub(super) fn shared_defs() -> Value {
    json!({
        "id":{"type":"string","pattern":"^[A-Za-z][A-Za-z0-9_.-]{0,127}$"},
        "name":{"type":"string","minLength":1,"maxLength":crate::limits::flow_contract_name_bytes(),"pattern":"^[A-Za-z_][A-Za-z0-9_-]*$"},
        "input":{"type":"string","maxLength":crate::limits::flow_contract_name_bytes(),"pattern":format!("^{OWNER}/[a-z][a-z0-9_]{{0,63}}$")},
        "segment":{"oneOf":[
            reference("name"),
            object(json!({"each":{"const":true}}), &["each"]),
            object(json!({"variant":reference("name")}), &["variant"])
        ]},
        "path":array(reference("segment"), crate::limits::flow_contract_path()),
        "empty_path":{"type":"array","maxItems":0},
        "user_input":named("user_input", json!({"input":reference("input"),"field_path":reference("empty_path")}), &["input","field_path"]),
        "capability_result":{
            "type":"object",
            "properties":{
                "kind":{"const":"capability_result"},
                "capability":reference("name"),
                "port":{"enum":names(ResultPort::ALL, ResultPort::name)},
                "field_path":reference("path")
            },
            "required":["kind","capability","field_path"],
            "additionalProperties":false,
            "if":{"required":["port"],"properties":{"port":{"enum":["error","terminal"]}}},
            "then":{"properties":{"field_path":reference("empty_path")}}
        },
        "capability_argument":named("capability_argument", json!({"capability":reference("name"),"field_path":reference("path")}), &["capability","field_path"]),
        "capability_occurrence":named("capability_occurrence", json!({"capability":reference("name"),"field_path":reference("empty_path")}), &["capability"]),
        "host_effect":named("host_effect", json!({"effect":{"enum":names(HostEffect::ALL, HostEffect::name)},"field_path":reference("empty_path")}), &["effect","field_path"])
    })
}

/// Contract v1 and v2 as an author or tool writes it.
pub fn contract() -> Value {
    let label = json!({
        "type":"string","minLength":1,"maxLength":crate::limits::flow_contract_label_bytes(),
        "pattern":"^[^\\u0000-\\u001f\\u007f-\\u009f\\u061c\\u200b\\u200e\\u200f\\u2028-\\u202e\\u2060\\u2066-\\u206f\\ufeff\\ufff9-\\ufffb]+$",
        "$comment":"The parser bounds the label in UTF-8 bytes; maxLength here counts characters. The excluded characters are those vocabulary::label_character_admitted rejects, except the tag characters U+E0000 to U+E007F: the parser rejects them and this pattern does not express them."
    });
    let node = |kind: NodeKind, endpoints: &[&str]| {
        object(
            json!({
                "id":reference("id"),
                "kind":{"const":kind.name()},
                "label":label,
                "endpoint":one_of(endpoints)
            }),
            &["id", "kind", "endpoint"],
        )
    };
    let mut defs = shared_defs();
    defs["source_node"] = node(NodeKind::Source, &["user_input", "capability_result"]);
    defs["sink_node"] = node(
        NodeKind::Sink,
        &[
            "capability_argument",
            "capability_occurrence",
            "host_effect",
        ],
    );
    defs["edge"] = object(
        json!({
            "id":reference("id"),
            "from":reference("id"),
            "to":reference("id"),
            "label":{"const":FORBID}
        }),
        &["id", "from", "to", "label"],
    );
    let mut allow_list_items = array(reference("id"), crate::limits::flow_contract_nodes());
    allow_list_items["uniqueItems"] = json!(true);
    defs["allow_list"] = object(
        json!({
            "id":reference("id"),
            "allow":allow_list_items.clone()
        }),
        &["id", "allow"],
    );
    let mut from_group = array(reference("id"), crate::limits::flow_contract_nodes());
    from_group["minItems"] = json!(1);
    from_group["uniqueItems"] = json!(true);
    let mut restriction = object(
        json!({
            "id":reference("id"),
            "from":{"oneOf":[reference("id"), from_group]},
            "allow":allow_list_items,
            "allow_ref":reference("id"),
            "label":{"const":ALLOW_ONLY}
        }),
        &["id", "from", "label"],
    );
    restriction["oneOf"] = json!([
        {"required":["allow"], "not":{"required":["allow_ref"]}},
        {"required":["allow_ref"], "not":{"required":["allow"]}}
    ]);
    defs["restriction"] = restriction;
    let mut root = object(
        json!({
            "schema_version":{"enum":[SCHEMA_VERSION,SCHEMA_VERSION_V2]},
            "nodes":array(one_of(&["source_node","sink_node"]), crate::limits::flow_contract_nodes()),
            "allow_lists":array(reference("allow_list"), crate::limits::flow_contract_nodes()),
            "edges":array(reference("edge"), crate::limits::flow_contract_edges()),
            "restrictions":array(reference("restriction"), crate::limits::flow_contract_edges())
        }),
        &["schema_version", "nodes", "edges"],
    );
    root["if"] = json!({"properties":{"schema_version":{"const":SCHEMA_VERSION}}});
    root["then"] =
        json!({"not":{"anyOf":[{"required":["restrictions"]},{"required":["allow_lists"]}]}});
    root["else"] = json!({"required":["restrictions"]});
    document("contract", root, defs)
}

/// The closed vocabularies as data, for consumers that must not hard-code
/// them. Generated from the Rust definitions; not a JSON Schema.
pub fn vocabulary() -> Value {
    let role = |role: PortRole| match role {
        PortRole::Sink => json!({"role":"sink","fields":true}),
        PortRole::Source { fields } => json!({"role":"source","fields":fields}),
        PortRole::NotSelectable => json!({"role":"not_selectable"}),
        PortRole::Absent => json!({"role":"absent"}),
    };
    let lifecycle: serde_json::Map<String, Value> = OperationKind::ALL
        .iter()
        .map(|kind| {
            let ports: serde_json::Map<String, Value> = LifecyclePort::ALL
                .iter()
                .map(|port| (port.name().to_owned(), role(port_role(*kind, *port))))
                .collect();
            (kind.name().to_owned(), Value::Object(ports))
        })
        .collect();
    let adapters: serde_json::Map<String, Value> = HostAdapter::ALL
        .iter()
        .map(|adapter| {
            use super::vocabulary::AdapterEffect as A;
            let position = match host_adapter_effect(*adapter) {
                A::Selectable(effect) => json!({"position":"selectable","effect":effect.name()}),
                A::OutsideContract(check) => {
                    json!({"position":"outside_contract","independent_check":check})
                }
                A::NoOutwardEffect => json!({"position":"no_outward_effect"}),
            };
            (adapter.name().to_owned(), position)
        })
        .collect();
    json!({
        "schema_version":SCHEMA_VERSION,
        "supported_schema_versions":[SCHEMA_VERSION, SCHEMA_VERSION_V2],
        "endpoint_kinds":Endpoint::KINDS,
        "node_kinds":names(NodeKind::ALL, NodeKind::name),
        "edge_labels":[FORBID],
        "restriction_labels":[ALLOW_ONLY],
        "result_ports":names(ResultPort::ALL, ResultPort::name),
        "host_effects":names(HostEffect::ALL, HostEffect::name),
        "host_adapters":adapters,
        "lifecycle_ports":lifecycle,
        "effect_port_ids":EFFECT_PORT_IDS,
        "effect_families":EFFECT_FAMILIES,
        "diagnostic_codes":names(Code::ALL, Code::name),
        "invalid_reasons":names(InvalidReason::ALL, InvalidReason::name),
        "unresolved_reasons":names(UnresolvedReason::ALL, UnresolvedReason::name),
        "contract_statuses":names(ContractStatus::ALL, ContractStatus::name),
        "rule_statuses":names(RuleStatus::ALL, RuleStatus::name),
        "dependency_kinds":names(DependencyKind::ALL, DependencyKind::name)
    })
}
