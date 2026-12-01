//! Published machine-readable grammar. Additional semantic constraints (nominal
//! resolution, budgets, canonical scalars, authority) are enforced by Rust admission.
//! Schemas describe data, never authorize an implementation or receipt producer.
use super::contract::Limits;
use serde_json::{Value, json};

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn tagged(tag: &str, mut properties: Value, keys: &[&str]) -> Value {
    properties["tag"] = json!({"const":tag});
    let mut required = vec!["tag"];
    required.extend_from_slice(keys);
    object(properties, &required)
}
fn named(kind: &str, mut properties: Value, keys: &[&str]) -> Value {
    properties["kind"] = json!({"const":kind});
    let mut required = vec!["kind"];
    required.extend_from_slice(keys);
    object(properties, &required)
}
fn reference(name: &str) -> Value {
    json!({"$ref":format!("#/$defs/{name}")})
}
fn identifier() -> Value {
    json!({"type":"string","minLength":1,"maxLength":crate::limits::provider_identifier_bytes(),"pattern":"^[A-Za-z0-9_/.:$<> ,\\-]+$"})
}
fn port_identifier() -> Value {
    let mut id = identifier();
    id["not"] = json!({"const":"$result"});
    id
}
fn array(item: Value, max: usize) -> Value {
    json!({"type":"array","items":item,"maxItems":max})
}
fn dictionary(item: Value) -> Value {
    json!({"type":"object","propertyNames":identifier(),"additionalProperties":item})
}
fn limits() -> Value {
    let m = Limits::default();
    object(
        json!({
            "bytes":{"type":"integer","minimum":1,"maximum":m.bytes},
            "nodes":{"type":"integer","minimum":1,"maximum":m.nodes},
            "depth":{"type":"integer","minimum":1,"maximum":m.depth},
            "items":{"type":"integer","minimum":1,"maximum":m.items}
        }),
        &["bytes", "nodes", "depth", "items"],
    )
}
fn failure_codes() -> Value {
    json!({"enum":crate::boundary::model::FailureCode::ALL})
}
fn extended_limits() -> Value {
    let mut value = limits();
    for key in ["bytes", "nodes", "items"] {
        value["properties"][key] =
            json!({"type":"integer","minimum":0,"maximum":9007199254740991_u64});
    }
    value
}
/// `revision` is the last segment of the schema id. A schema whose admitted
/// documents changed takes a new id; the label removal renamed `build`,
/// `host-plan`, `contract` and `admission` to revision 2 and `pn1` to `pn2`.
fn document(name: &str, revision: u32, root: Value, defs: Value) -> Value {
    let mut result = root;
    result["$schema"] = json!("https://json-schema.org/draft/2020-12/schema");
    result["$id"] = json!(format!("urn:interface:provider-neutral:{name}:{revision}"));
    result["$defs"] = defs;
    result
}

/// Experimental compiler build inputs; these select artifacts, not authority.
/// Paths are checked by the existing explicit-root snapshot acquisition rules.
pub fn build() -> Value {
    let name = json!({"type":"string","minLength":1,"maxLength":crate::limits::provider_token_bytes(),"pattern":"^[A-Za-z0-9@/._+\\-]+$"});
    let path = json!({"type":"string","minLength":3,"pattern":"^\\./"});
    let dependency = object(
        json!({
            "name":name,"version":{"type":"string","minLength":1,"maxLength":crate::limits::provider_dependency_version()},
            "sha256":{"type":"string","pattern":"^[0-9a-f]{64}$"},
            "licenses":{"type":"array","minItems":1,"maxItems":crate::limits::provider_material_entries(),"uniqueItems":true,"items":name}
        }),
        &["name", "version", "sha256", "licenses"],
    );
    let material = object(
        json!({
            "source":path,
            "licenses":{"type":"object","minProperties":1,"maxProperties":crate::limits::provider_material_entries(),"propertyNames":name,"additionalProperties":path},
            "dependencies":array(dependency,crate::limits::provider_material_entries())
        }),
        &["source", "licenses", "dependencies"],
    );
    let root = object(
        json!({
            "schema_version":{"enum":[2,super::build::SCHEMA_VERSION]},"value_profile":{"enum":["bounded","complete"]},"target":{"enum":["embed","shared_document","embed_static"]},
            "application_base":{"type":"string","default":"/","maxLength":crate::limits::base_path_bytes(),"pattern":format!("^/(?:[A-Za-z0-9_.-]{{1,{}}}/){{0,{}}}$",crate::limits::base_segment_bytes(),crate::limits::base_segments())},
            "asset_delivery":{"enum":["files","inline"],"default":"files"},
            "materials":{"type":"object","maxProperties":crate::limits::provider_declarations(),"propertyNames":identifier(),"additionalProperties":material}
        }),
        &["schema_version", "target", "materials"],
    );
    let mut root = root;
    root["allOf"] = json!([
        {"if":{"properties":{"schema_version":{"const":2}}},"then":{"not":{"required":["value_profile"]}}},
        {"if":{"properties":{"schema_version":{"const":3}}},"then":{"required":["value_profile"]}}
    ]);
    let mut result = document("build", 3, root, json!({}));
    result["$comment"] = json!(
        "Shape only. application_base uses the existing ApplicationBase grammar (no dot/parent segments), defaults to /, and selects deployment location only. asset_delivery defaults to files; inline emits data URLs from checked asset snapshots while retaining binary artifacts and asset identity. A version 1 plan is rejected whether or not it carries the removed flow_enforcement member. Material IDs must exactly equal selected bundled bindings; independent package/policy checks and source identity precede publication. Paths are relative to an explicitly supplied material root; dependencies are metadata, not files/imports. UTF-8 byte, graph, material, license and output budgets are enforced by Rust."
    );
    result
}

/// Public descriptor data only. Credential values, callables and retained
/// receipts are deliberately absent. Runtime/Rust apply semantic identity and
/// aggregate work/byte checks in addition to this structural grammar.
pub fn host_plan() -> Value {
    let text = json!({"type":"string","maxLength":crate::limits::provider_header_bytes(),"pattern":"^[ -~]*$"});
    let header_name = json!({"type":"string","minLength":1,"maxLength":crate::limits::provider_token_bytes(),"pattern":"^[a-z0-9!#$%&'*+.^_`|~\\-]+$"});
    let key = json!({"type":"string","minLength":1,"maxLength":crate::limits::provider_token_bytes(),"pattern":"^[A-Za-z0-9_\\-]+$"});
    let bound =
        json!({"type":"integer","minimum":1,"maximum":crate::limits::provider_header_bytes()});
    let map = |names: Value, item: Value| json!({"type":"object","propertyNames":names,"additionalProperties":item,"maxProperties":crate::limits::provider_headers()});
    let digest = json!({"type":"string","pattern":"^[0-9a-f]{64}$"});
    let constraint = json!({"oneOf":[tagged("ok",json!({"variant":{"oneOf":[{"type":"null"},identifier()]}}),&[]),tagged("end",json!({}),&[]),tagged("failed",json!({"code":failure_codes()}),&["code"])]});
    let mut rule = object(
        json!({
            "status":{"type":"integer","minimum":200,"maximum":599,"not":{"minimum":300,"maximum":399}},
            "body_sha256":{"oneOf":[{"type":"null"},digest]},"headers":map(header_name.clone(),text.clone()),
            "verdict":{"enum":["applied","not_applied","indeterminate"]},"completion":constraint
        }),
        &["status", "headers", "verdict", "completion"],
    );
    rule["allOf"] = json!([{"if":{"properties":{"verdict":{"const":"not_applied"}}},"then":{"required":["body_sha256"],"properties":{"body_sha256":digest,"completion":{"not":{"properties":{"tag":{"const":"end"}}},"if":{"properties":{"tag":{"const":"ok"}}},"then":{"required":["variant"],"properties":{"variant":identifier()}}}}}}]);
    let mut rules = array(rule, crate::limits::provider_evaluator_rules());
    rules["minItems"] = 1.into();
    let evaluator = object(
        json!({"schema_version":{"const":1},"rules":rules}),
        &["schema_version", "rules"],
    );
    let header = json!({"oneOf":[named("fixed",json!({"value":text}),&["value"]),named("text",json!({"max_bytes":bound}),&["max_bytes"])]});
    let mut path = array(
        json!({"oneOf":[named("literal",json!({"value":{"type":"string","minLength":1,"maxLength":crate::limits::provider_plan_identity_bytes(),"pattern":"^[A-Za-z0-9._~\\-]+$","not":{"enum":[".",".."]}}}),&["value"]),named("parameter",json!({"name":key}),&["name"])]}),
        crate::limits::provider_path_segments(),
    );
    path["minItems"] = 1.into();
    let transport = object(
        json!({
            "origin":{"type":"string","minLength":1,"maxLength":crate::limits::provider_plan_identity_bytes()},"path":path,
            "query":map(key,bound.clone()),"method":{"enum":["GET","POST","PUT","PATCH","DELETE"]},"headers":map(header_name.clone(),header),"credential_headers":map(header_name,bound),"credentials":{"enum":["omit","same_origin"]},
            "request_bytes":{"type":"integer","minimum":0,"maximum":9_007_199_254_740_991u64},"response_bytes":{"type":"integer","minimum":0,"maximum":9_007_199_254_740_991u64},"deadline_ms":{"type":"integer","minimum":1,"maximum":crate::limits::provider_deadline_ms()},"evaluator":evaluator,
            "stream":{"oneOf":[{"type":"null"},object(json!({"abi":{"const":"pn_stream1"},"chunk_bytes":{"type":"integer","minimum":1,"maximum":Limits::default().bytes},"chunks":{"type":"integer","minimum":1,"maximum":crate::limits::provider_stream_chunks()},"staging_bytes":{"type":"integer","minimum":1,"maximum":Limits::default().bytes}}),&["abi","chunk_bytes","chunks","staging_bytes"])]}
        }),
        &[
            "origin",
            "path",
            "query",
            "method",
            "headers",
            "credential_headers",
            "credentials",
            "request_bytes",
            "response_bytes",
            "deadline_ms",
            "evaluator",
        ],
    );
    let mut root = object(
        json!({"schema_version":{"enum":[1,2]},"family":{"enum":["invocation","session","clock","transport"]},"audience":{"type":"string","minLength":1,"maxLength":crate::limits::provider_plan_identity_bytes()},"destination":{"type":"string","minLength":1,"maxLength":crate::limits::provider_plan_identity_bytes()},"transport":{"oneOf":[{"type":"null"},reference("transport")]}}),
        &["schema_version", "family", "audience", "destination"],
    );
    root["allOf"] = json!([{"if":{"properties":{"family":{"const":"transport"}}},"then":{"required":["transport"],"properties":{"transport":reference("transport")}},"else":{"properties":{"transport":{"type":"null"}}}}]);
    root["allOf"].as_array_mut().unwrap().push(json!({"if":{"anyOf":[{"properties":{"schema_version":{"const":1}}},{"properties":{"transport":{"type":"object","required":["stream"],"properties":{"stream":{"type":"object"}}}}}]},"then":{"properties":{"transport":{"properties":{"request_bytes":{"minimum":1,"maximum":Limits::default().bytes},"response_bytes":{"minimum":1,"maximum":Limits::default().bytes}}}}}}));
    document("host-plan", 3, root, json!({"transport":transport}))
}

pub fn session_snapshot() -> Value {
    let identity = json!({"type":"string","minLength":1,"maxLength":crate::limits::provider_plan_identity_bytes(),"pattern":"^[^\\u0000-\\u001f\\u007f-\\u009f]*$"});
    document(
        "session-snapshot",
        1,
        object(
            json!({"principal":identity,"tenant":{"oneOf":[{"type":"null"},identity]},"generation":identity,"status":{"enum":["active","paused","retired"]}}),
            &["principal", "tenant", "generation", "status"],
        ),
        json!({}),
    )
}

pub fn contract() -> Value {
    let ty = json!({"oneOf":[
        named("text",json!({}),&[]),named("number",json!({}),&[]),named("bool",json!({}),&[]),
        named("named",json!({"name":identifier()}),&["name"]),
        named("list",json!({"item":reference("type")}),&["item"]),
        named("option",json!({"item":reference("type")}),&["item"]),
        named("patch",json!({"record":identifier()}),&["record"])
    ]});
    let mut text = named(
        "text",
        json!({
            "max_utf8_bytes":{"type":"integer","minimum":1,"maximum":crate::limits::named_text_bytes()},
            "max_utf16_units":{"oneOf":[{"type":"null"},{"type":"integer","minimum":1,"maximum":crate::limits::named_text_bytes()}]}
        }),
        &["max_utf8_bytes"],
    );
    text["$comment"] = json!(
        "UTF-8 byte and UTF-16 unit limits are semantic checks, not JSON Schema character counts."
    );
    let scalar = json!({"oneOf":[text,named("json",json!({}),&[]),
        named("integer",json!({"bits":{"enum":[8,16,32,64]},"signed":{"type":"boolean"}}),&["bits","signed"]),
        named("decimal",json!({"precision":{"type":"integer","minimum":1,"maximum":crate::limits::decimal_precision()},"scale":{"type":"integer","minimum":0,"maximum":crate::limits::decimal_precision()}}),&["precision","scale"]),
        named("date",json!({}),&[]),named("instant",json!({}),&[]),named("uuid",json!({}),&[]),
        named("enum",json!({"values":{"type":"array","items":{"type":"string","maxLength":crate::limits::text_bytes()},"minItems":1,"maxItems":crate::limits::enum_members(),"uniqueItems":true}}),&["values"])
    ]});
    let definition = json!({"oneOf":[
        named("record",json!({"fields":dictionary(reference("type"))}),&["fields"]),
        named("union",json!({"variants":dictionary(json!({"oneOf":[reference("type"),{"type":"null"}]}))}),&["variants"]),
        named("scalar",json!({"scalar":scalar}),&["scalar"])
    ]});
    let port = object(
        json!({"id":port_identifier(),"direction":{"enum":["ingress","egress"]},
            "family":{"enum":["transport","clock","identity","session","completion"]},
        "schema":reference("type")
        }),
        &["id", "direction", "family", "schema"],
    );
    let mut operation = object(
        json!({
            "kind":{"enum":["query","mutation","stream"]},"input":reference("type"),"output":reference("type"),
            "ports":array(port,crate::limits::provider_schema_work()),"limits":extended_limits(),
            "errors":{"const":"host_failure1"},"retry":{"const":"no_automatic_retry"}
        }),
        &[
            "kind", "input", "output", "ports", "limits", "errors", "retry",
        ],
    );
    operation["allOf"] = json!([{"if":{"properties":{"kind":{"const":"stream"}}},"then":{"properties":{"limits":limits()}}}]);
    let mut schemas = dictionary(reference("definition"));
    schemas["maxProperties"] = json!(crate::limits::provider_declarations());
    let mut operations = dictionary(operation);
    operations["minProperties"] = json!(1);
    operations["maxProperties"] = json!(crate::limits::provider_declarations());
    let mut root = object(
        json!({"schema_version":{"enum":[1,2]},"abi":{"const":super::contract::ABI},"codec":{"const":"pn_value1"},
            "schemas":schemas,"operations":operations}),
        &["schema_version", "abi", "codec", "schemas", "operations"],
    );
    root["allOf"] = json!([{"if":{"properties":{"schema_version":{"const":1}}},"then":{"properties":{
        "operations":{"additionalProperties":{"properties":{"limits":limits()}}},
        "schemas":{"additionalProperties":{"if":{"properties":{"kind":{"const":"scalar"}}},"then":{"properties":{"scalar":{
            "not":{"properties":{"kind":{"const":"json"}}},
            "if":{"properties":{"kind":{"const":"decimal"}}},"then":{"properties":{"precision":{"maximum":38},"scale":{"maximum":38}}}
        }}}}}
    }}}]);
    document(
        "contract",
        3,
        root,
        json!({"type":ty,"definition":definition}),
    )
}

pub fn value() -> Value {
    let field = json!({"type":"array","prefixItems":[identifier(),reference("value")],"items":false,"minItems":2,"maxItems":2});
    let grammar = json!({"oneOf":[
        tagged("bool",json!({"value":{"type":"boolean"}}),&["value"]),
        tagged("text",json!({"value":{"type":"string"}}),&["value"]),
        tagged("number",json!({"value":{"type":"number"}}),&["value"]),
        tagged("scalar",json!({"type":identifier(),"value":{"type":"string"}}),&["type","value"]),
        tagged("list",json!({"items":{"type":"array","items":reference("value")}}),&["items"]),
        tagged("option",json!({"value":{"oneOf":[reference("value"),{"type":"null"}]}}),&["value"]),
        tagged("record",json!({"type":identifier(),"fields":{"type":"array","items":field.clone()}}),&["type","fields"]),
        tagged("patch",json!({"type":identifier(),"fields":{"type":"array","items":field}}),&["type","fields"]),
        tagged("union",json!({"type":identifier(),"variant":identifier(),"payload":{"oneOf":[reference("value"),{"type":"null"}]}}),&["type","variant","payload"])
    ]});
    document("pn_value1", 2, reference("value"), json!({"value":grammar}))
}

pub fn abi() -> Value {
    let mut defs = value()["$defs"].clone();
    defs["failure"] = tagged("failed", json!({"code":failure_codes()}), &["code"]);
    defs["completion"] = json!({"oneOf":[reference("failure"),tagged("ok",json!({"value":reference("value")}),&["value"])]});
    defs["stream_end"] = json!({"oneOf":[reference("failure"),tagged("end",json!({}),&[])]});
    defs["factory_shape"] = object(json!({"create":{"const":"callable"}}), &["create"]);
    defs["invoke_shape"] = object(
        json!({"invoke":{"const":"callable"},"dispose":{"const":"callable"}}),
        &["invoke", "dispose"],
    );
    defs["subscribe_shape"] = object(
        json!({"subscribe":{"const":"callable"},"dispose":{"const":"callable"}}),
        &["subscribe", "dispose"],
    );
    defs["create_input"] = object(
        json!({"export_id":identifier(),"configuration":reference("value")}),
        &["export_id", "configuration"],
    );
    defs["dispose_result"] = json!({"const":"void_or_promise_void"});
    defs["mode"] = json!({"enum":["runtime","bundled"]});
    defs["trust"] = json!({"enum":["trusted_host","confined_adapter"]});
    defs["instance_scope"] = json!({"const":"invocation"});
    defs["transport_offer"] = object(
        json!({"status":{"type":"integer","minimum":100,"maximum":599},
            "headers":{"type":"object","maxProperties":crate::limits::provider_headers(),"propertyNames":{"type":"string","pattern":"^[a-z0-9!#$%&'*+.^_`|~\\-]+$"},"additionalProperties":{"type":"string","pattern":"^[^\\r\\n\\u0000]*$"}},
            "body":array(json!({"type":"integer","minimum":0,"maximum":255}),Limits::default().bytes)
        }),
        &["status", "headers", "body"],
    );
    let mut chunk_bytes = array(
        json!({"type":"integer","minimum":0,"maximum":255}),
        Limits::default().bytes,
    );
    chunk_bytes["minItems"] = 1.into();
    defs["stream_read"] = json!({"oneOf":[tagged("chunk",json!({"bytes":chunk_bytes}),&["bytes"]),tagged("eof",json!({}),&[])]});
    defs["incremental_stream_offer"] = object(
        json!({"status":defs["transport_offer"]["properties"]["status"],"headers":defs["transport_offer"]["properties"]["headers"],"read":{"const":"callable"}}),
        &["status", "headers", "read"],
    );
    defs["incremental_stream_offer"]["$comment"] = json!(
        "pn_stream1 host facet shape, not provider JSON. read returns stream_read data; lifetime/order/aggregate limits require host admission."
    );
    defs["scope"] = object(
        json!({"mount":{"type":"integer","minimum":0},"actor":identifier(),"generation":{"type":"integer","minimum":0},"session_generation":{"type":"integer","minimum":0}}),
        &["mount", "actor", "generation", "session_generation"],
    );
    defs["invocation"] = object(
        json!({"scope":reference("scope"),"capability":identifier(),"binding":identifier(),"sequence":{"type":"integer","minimum":0}}),
        &["scope", "capability", "binding", "sequence"],
    );
    defs["retained_receipt"] = json!({"oneOf":[
        tagged("response",json!({"invocation":reference("invocation"),"offer":reference("transport_offer")}),&["invocation","offer"]),
        tagged("failed",json!({"invocation":reference("invocation"),"code":failure_codes()}),&["invocation","code"]),
        tagged("cancelled",json!({"invocation":reference("invocation")}),&["invocation"])
    ],"$comment":"Host-only observation model; NOT an adapter input or deserializable authority token."});
    let mut result = document(super::contract::ABI, 2, reference("completion"), defs);
    result["$comment"] = json!(
        "Shape descriptions use callable markers supplied by the host inspector. Callables and host receipts are never admitted from provider JSON. Select #/$defs/stream_end for stream settlement. dispose is exactly once with host fallback cleanup and a 5000ms completion deadline."
    );
    result["x-javascript-signatures"] = json!({"create":"({export_id,configuration}) -> instance (synchronous)","invoke":"(PnValue,context) -> Promise<Completion>","subscribe":"(PnValue,context,emit) -> Promise<StreamEnd>","emit":"(PnValue) -> Promise<void> (actor-state commit barrier)","dispose":"() -> void | Promise<void>","context":"{invocation_id: opaque string, cancel: read-only facet, endowments: approved facets}"});
    result
}

/// PN03 metadata grammar. Host-plan enforcement, hash identity, exact nominal
/// resolution and grant compatibility remain semantic Rust checks. None of them
/// is a flow check: a flow rule is stated in a flow contract.
pub fn admission() -> Value {
    let mut defs = contract()["$defs"].clone();
    defs["value"] = value()["$defs"]["value"].clone();
    let hash = json!({"type":"string","pattern":"^[0-9a-f]{64}$"});
    let kind = json!({"enum":["query","mutation","stream"]});
    let delivery = json!({"enum":["runtime","bundled"]});
    let trust = json!({"enum":["trusted_host","confined_adapter"]});
    let text = json!({"type":"string","minLength":1,"maxLength":crate::limits::text_bytes()});
    let index = json!({"type":"integer","minimum":0});
    defs["port_grant"] = object(
        json!({"direction":{"enum":["ingress","egress"]},"family":{"enum":["transport","identity","completion","clock","session"]},"audience":text,"destination":text,"plan_digest":hash}),
        &[
            "direction",
            "family",
            "audience",
            "destination",
            "plan_digest",
        ],
    );
    let mut ports = dictionary(reference("port_grant"));
    ports["propertyNames"] = port_identifier();
    defs["selection"] = object(
        json!({"binding":identifier(),"export":identifier()}),
        &["binding", "export"],
    );
    defs["configuration"] = object(
        json!({"contract_digest":hash,"schema":reference("type"),"custody":{"const":super::binding::CUSTODY},"value":reference("value")}),
        &["contract_digest", "schema", "custody", "value"],
    );
    defs["export"] = object(
        json!({"contract_digest":hash,"operation":identifier(),"ports":ports}),
        &["contract_digest", "operation", "ports"],
    );
    defs["binding"] = object(
        json!({"schema_version":{"const":1},"id":identifier(),"abi":{"const":super::contract::ABI},"codec":{"const":"pn_value1"},"delivery":delivery,"trust":trust,"instance_scope":{"const":"invocation"},"implementation_digest":hash,"source_digest":{"oneOf":[hash,{"type":"null"}]},"configuration":reference("configuration"),"exports":dictionary(reference("export"))}),
        &[
            "schema_version",
            "id",
            "abi",
            "codec",
            "delivery",
            "trust",
            "instance_scope",
            "implementation_digest",
            "configuration",
            "exports",
        ],
    );
    let mut contract = contract();
    for key in ["$id", "$schema", "$defs"] {
        contract.as_object_mut().unwrap().remove(key);
    }
    defs["contract"] = contract;
    defs["package"] = object(
        json!({"schema_version":{"const":1},"contracts":dictionary(reference("contract")),"bindings":dictionary(reference("binding"))}),
        &["schema_version", "contracts", "bindings"],
    );
    defs["export_grant"] = object(
        json!({"contract_digest":hash,"operation":identifier(),"kind":kind,"limits":extended_limits(),"ports":ports}),
        &["contract_digest", "operation", "kind", "limits", "ports"],
    );
    defs["binding_grant"] = object(
        json!({"digest":hash,"delivery":delivery,"trust":trust,"exports":dictionary(reference("export_grant"))}),
        &["digest", "delivery", "trust", "exports"],
    );
    defs["policy"] = object(
        json!({"schema_version":{"const":crate::boundary::admission::SCHEMA_VERSION},"bindings":dictionary(reference("binding_grant")),"actors":dictionary(dictionary(reference("selection"))),"relays":array(reference("relay_grant"),crate::limits::authority_requirements())}),
        &["schema_version", "bindings", "actors"],
    );
    defs["origin"] = object(
        json!({"file":{"oneOf":[index,{"type":"null"}]},"line":index,"column":index}),
        &["line", "column"],
    );
    defs["requirement"] = object(
        json!({"origin":reference("origin"),"sink":index,"trigger":{"const":"actor_invocation"},"lifetime":{"const":"invocation"},"actor":identifier(),"capability":identifier(),"binding":identifier(),"binding_digest":hash,"export":identifier(),"contract_digest":hash,"operation":identifier(),"kind":kind,"delivery":delivery,"trust":trust,"limits":extended_limits(),"ports":ports,"input_sources":array(index.clone(),crate::limits::authority_ports()),"control_sources":array(index,crate::limits::authority_ports())}),
        &[
            "origin",
            "sink",
            "trigger",
            "lifetime",
            "actor",
            "capability",
            "binding",
            "binding_digest",
            "export",
            "contract_digest",
            "operation",
            "kind",
            "delivery",
            "trust",
            "limits",
            "ports",
            "input_sources",
            "control_sources",
        ],
    );
    defs["requirements"] = object(
        json!({"schema_version":{"const":crate::boundary::admission::SCHEMA_VERSION},"operations":array(reference("requirement"),crate::limits::authority_requirements()),"relays":array(reference("relay_requirement"),crate::limits::authority_requirements())}),
        &["schema_version", "operations"],
    );
    defs["resolution"] = object(
        json!({"binding":identifier(),"binding_digest":hash,"export":identifier(),"contract_digest":hash,"operation":identifier()}),
        &[
            "binding",
            "binding_digest",
            "export",
            "contract_digest",
            "operation",
        ],
    );
    let relay_token = json!({"type":"string","minLength":1,"maxLength":crate::limits::preference_name_bytes(),"pattern":"^[A-Za-z0-9._-]+$"});
    defs["relay_location"] = json!({"oneOf":[
        object(json!({"kind":{"const":"shared_field"},"store":identifier(),"field":identifier()}),&["kind","store","field"]),
        object(json!({"kind":{"const":"application_preference"},"namespace":relay_token,"session":relay_token,"key":relay_token,"version":{"type":"integer","minimum":1,"maximum":4294967295u64},"output":object(json!({"record":identifier()}),&["record"]),"schema_digest":hash}),&["kind","namespace","session","key","version","output","schema_digest"]),
        object(json!({"kind":{"const":"invalidation"},"mutation":identifier(),"query":identifier(),"when":{"oneOf":[identifier(),{"type":"null"}]}}),&["kind","mutation","query","when"])
    ]});
    defs["relay_endpoint"] = object(
        json!({"actor":identifier(),"port":{"enum":["shared_read","shared_write","preference_read","preference_write","invalidate_send","invalidate_receive"]},"name":identifier()}),
        &["actor", "port", "name"],
    );
    defs["relay_grant_endpoint"] = object(
        json!({"endpoint":reference("relay_endpoint")}),
        &["endpoint"],
    );
    defs["relay_required_endpoint"] = object(
        json!({"endpoint":reference("relay_endpoint"),"node":{"type":"integer","minimum":0}}),
        &["endpoint", "node"],
    );
    defs["relay_grant"] = object(
        json!({"location":reference("relay_location"),"writers":array(reference("relay_grant_endpoint"),crate::limits::authority_ports()),"readers":array(reference("relay_grant_endpoint"),crate::limits::authority_ports()),"late_receipt":{"type":"boolean"}}),
        &["location", "writers", "readers"],
    );
    let relay_fields = json!({"location":reference("relay_location"),"writers":array(reference("relay_required_endpoint"),crate::limits::authority_ports()),"readers":array(reference("relay_required_endpoint"),crate::limits::authority_ports())});
    defs["relay_requirement"] = object(relay_fields.clone(), &["location", "writers", "readers"]);
    let mut emitted = relay_fields;
    emitted["id"] = hash.clone();
    defs["relay_artifact"] = object(emitted, &["id", "location", "writers", "readers"]);
    defs["bindings_artifact"] = object(
        json!({"schema_version":{"const":1},"abi":{"const":super::contract::ABI},"approval_digest":hash,"resolutions":dictionary(reference("resolution")),"bindings":dictionary(reference("binding")),"contracts":dictionary(reference("contract")),"relays":array(reference("relay_artifact"),crate::limits::authority_requirements()),"late_relays":array(hash,crate::limits::authority_requirements())}),
        &[
            "schema_version",
            "abi",
            "approval_digest",
            "resolutions",
            "bindings",
            "contracts",
            "relays",
            "late_relays",
        ],
    );
    let mut result = document("admission", 3, reference("package"), defs);
    result["$comment"] = json!(
        "Select package, policy, requirements or bindings_artifact by $defs reference. Every binding configuration must state custody browser: the value is delivered to the provider factory in the browser and must not carry a secret; admission reads the member and inspects no value. input_sources and control_sources are reserved and emitted empty. A pn1 contract or binding and a version 1 policy or requirements document are version errors, not schema errors. JSON Schema does not approve authority or prove compiler effect coverage; use the independent compatibility checker and a separate operator policy."
    );
    result
}
