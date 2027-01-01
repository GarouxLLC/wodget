//! IFC-FLOW1 freeze (LAB-040). These tests cover the serialized contract, its
//! canonical identity, the closed vocabularies and the published schema
//! goldens. They are test evidence for the structural parser only: no flow
//! analysis exists and nothing here is a proof.
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use wodget::ast;
use wodget::flow_contract::{
    self, AdapterEffect, Code, Contract, ContractError, Endpoint, HostEffect, InvalidReason,
    LifecyclePort, NodeKind, OperationKind, PortRole, ResultPort, RuleStatus, UnresolvedReason,
    contract::{
        EMPTY_CANONICAL, MAX_BYTES, MAX_EDGES, MAX_ID_BYTES, MAX_INPUT_NAME_BYTES, MAX_LABEL_BYTES,
        MAX_MODULE_SEGMENTS, MAX_NAME_BYTES, MAX_NODES, MAX_PATH_SEGMENTS, valid_input_owner,
    },
    host_adapter_effect, port_role, records, schema,
    vocabulary::{
        ContractStatus, DependencyKind, EFFECT_FAMILIES, EFFECT_PORT_IDS, effect_family_name,
        label_character_admitted, names_effect_port, operation_kind,
    },
};
use wodget::providers::{Transport, host::HostAdapter, neutral::contract::EffectFamily};

const ROOT: &str = "fixtures/flow-contract";

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}
fn manifest(directory: &str) -> BTreeMap<String, Json> {
    let path = Path::new(ROOT).join(directory).join("expected.json");
    serde_json::from_str(&read(&path)).unwrap()
}
/// Every input fixture in a directory, so an unlisted file fails the test.
fn inputs(directory: &str) -> BTreeSet<String> {
    fs::read_dir(Path::new(ROOT).join(directory))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| {
            name.ends_with(".json") && !name.ends_with(".canonical.json") && name != "expected.json"
        })
        .collect()
}
fn fault(raw: &str) -> (Code, Option<InvalidReason>, String) {
    let error = flow_contract::parse(raw).expect_err("contract must be rejected");
    assert_eq!(error.reason.is_some(), error.code == Code::Invalid);
    (error.code, error.reason, error.pointer)
}
fn invalid(raw: &str, reason: InvalidReason, pointer: &str) {
    assert_eq!(
        fault(raw),
        (Code::Invalid, Some(reason), pointer.to_owned()),
        "{}",
        &raw[..raw.len().min(120)]
    );
}
fn document(nodes: &[Json], edges: &[Json]) -> String {
    json!({"schema_version":1,"nodes":nodes,"edges":edges}).to_string()
}
fn sink(id: &str, path: Json) -> Json {
    json!({"id":id,"kind":"sink","endpoint":{"kind":"capability_argument","capability":"summarize","field_path":path}})
}
fn typed(input: &str) -> String {
    document(
        &[
            json!({"id":"a","kind":"source","endpoint":{"kind":"user_input","input":input,"field_path":[]}}),
        ],
        &[],
    )
}
fn source(id: &str) -> Json {
    json!({"id":id,"kind":"source","endpoint":{"kind":"capability_result","capability":"read_customer","field_path":["notes"]}})
}

#[test]
fn positive_fixtures_have_pinned_canonical_bytes_and_identity() {
    let expected = manifest("positive");
    assert_eq!(
        inputs("positive"),
        expected.keys().cloned().collect::<BTreeSet<_>>()
    );
    for (name, want) in &expected {
        let stem = name.strip_suffix(".json").unwrap();
        let directory = Path::new(ROOT).join("positive");
        let contract = flow_contract::parse(&read(&directory.join(name)))
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(contract.nodes().len() as u64, want["nodes"], "{name}");
        assert_eq!(contract.edges().len() as u64, want["edges"], "{name}");
        assert_eq!(
            json!(contract.requests_analysis()),
            want["requests_analysis"],
            "{name}"
        );
        // The pinned bytes and digests were produced outside this crate.
        let canonical = fs::read(directory.join(format!("{stem}.canonical.json"))).unwrap();
        assert_eq!(contract.canonical_bytes(), canonical, "{name}");
        let digest = read(&directory.join(format!("{stem}.digest")));
        assert_eq!(contract.identity(), digest.trim(), "{name}");
        assert_eq!(json!(contract.identity()), want["sha256"], "{name}");
        // Canonical bytes are a fixed point of parsing.
        let again = flow_contract::parse(std::str::from_utf8(&canonical).unwrap()).unwrap();
        assert_eq!(again, contract, "{name}");
        assert_eq!(again.canonical_bytes(), canonical, "{name}");
        // Held order is by ID, and every edge joins a source to a sink.
        assert!(
            contract
                .nodes()
                .windows(2)
                .all(|pair| pair[0].id < pair[1].id)
        );
        assert!(
            contract
                .edges()
                .windows(2)
                .all(|pair| pair[0].id < pair[1].id)
        );
        for edge in contract.edges() {
            assert_eq!(contract.node(&edge.from).unwrap().kind, NodeKind::Source);
            assert_eq!(contract.node(&edge.to).unwrap().kind, NodeKind::Sink);
        }
    }
    // One contract in two spellings has one identity.
    assert_eq!(
        expected["single-rule.json"]["sha256"],
        expected["single-rule-respelled.json"]["sha256"]
    );
    assert_ne!(
        expected["single-rule.json"]["sha256"],
        expected["nodes-only.json"]["sha256"]
    );
}

#[test]
fn omitted_contract_is_the_empty_contract_and_nothing_present_is_disabled() {
    let omitted = Contract::from_boundary(None).unwrap();
    assert_eq!(omitted, Contract::empty());
    assert!(!omitted.requests_analysis());
    assert_eq!(omitted.canonical_bytes(), EMPTY_CANONICAL.as_bytes());
    let written = Contract::from_boundary(Some(EMPTY_CANONICAL)).unwrap();
    assert_eq!(written, omitted);
    assert_eq!(written.identity(), omitted.identity());
    for present in ["", " ", "null", "{}", "[]", "false", "0", "\"disabled\""] {
        let error = Contract::from_boundary(Some(present)).unwrap_err();
        assert_eq!(error.code, Code::Invalid, "{present:?}");
    }
    // An empty value is not JSON, and an explicit null has its own reason.
    let empty = Contract::from_boundary(Some("")).unwrap_err();
    assert_eq!(
        (empty.reason, empty.pointer.as_str()),
        (Some(InvalidReason::NotJson), "")
    );
    let null = Contract::from_boundary(Some("null")).unwrap_err();
    assert_eq!(
        (null.reason, null.pointer.as_str()),
        (Some(InvalidReason::Null), "")
    );
}

#[test]
fn negative_fixtures_report_one_frozen_fault() {
    let expected = manifest("negative");
    assert_eq!(
        inputs("negative"),
        expected.keys().cloned().collect::<BTreeSet<_>>()
    );
    let mut reasons = BTreeSet::new();
    let mut codes = BTreeSet::new();
    for (name, want) in &expected {
        let raw = read(&Path::new(ROOT).join("negative").join(name));
        let (code, reason, pointer) = fault(&raw);
        assert_eq!(json!(code.name()), want["code"], "{name}");
        assert_eq!(
            reason.map_or(Json::Null, |reason| json!(reason.name())),
            want.get("reason").cloned().unwrap_or(Json::Null),
            "{name}"
        );
        assert_eq!(json!(pointer), want["pointer"], "{name}");
        codes.insert(code);
        reasons.extend(reason);
    }
    // Every structural reason has a fixture; `budget` cases are generated in
    // `budgets_reject_and_never_truncate`.
    let mut all: BTreeSet<_> = InvalidReason::ALL.iter().copied().collect();
    assert!(all.remove(&InvalidReason::Budget));
    assert_eq!(reasons, all);
    // Only these codes can be produced without a program.
    assert_eq!(
        codes,
        BTreeSet::from([Code::Invalid, Code::Version, Code::EffectPort])
    );
}

#[test]
fn budgets_reject_and_never_truncate() {
    let pad = |raw: &str, total: usize| format!("{raw}{}", " ".repeat(total - raw.len()));
    assert!(flow_contract::parse(&pad(EMPTY_CANONICAL, MAX_BYTES)).is_ok());
    invalid(
        &pad(EMPTY_CANONICAL, MAX_BYTES + 1),
        InvalidReason::Budget,
        "",
    );

    let sinks = |count: usize| -> Vec<Json> {
        (0..count)
            .map(|at| sink(&format!("n{at}"), json!([])))
            .collect()
    };
    let full = flow_contract::parse(&document(&sinks(MAX_NODES), &[])).unwrap();
    assert_eq!(full.nodes().len(), MAX_NODES);
    invalid(
        &document(&sinks(MAX_NODES + 1), &[]),
        InvalidReason::Budget,
        "/nodes",
    );

    let nodes = [source("a"), sink("b", json!([]))];
    let rules = |count: usize| -> Vec<Json> {
        (0..count)
            .map(|at| json!({"id":format!("r{at}"),"from":"a","to":"b","label":"forbid"}))
            .collect()
    };
    let full = flow_contract::parse(&document(&nodes, &rules(MAX_EDGES))).unwrap();
    assert_eq!(full.edges().len(), MAX_EDGES);
    invalid(
        &document(&nodes, &rules(MAX_EDGES + 1)),
        InvalidReason::Budget,
        "/edges",
    );
    // Past the strict reader's own list budget the fault is reported at the root.
    invalid(
        &document(&nodes, &rules(MAX_EDGES + 2)),
        InvalidReason::Budget,
        "",
    );

    // The same two steps on the node side. The items need not be nodes: the
    // count is checked before any item is read.
    let zeros = |count: usize| {
        format!(
            r#"{{"schema_version":1,"nodes":[{}],"edges":[]}}"#,
            vec!["0"; count].join(",")
        )
    };
    invalid(&zeros(MAX_NODES + 1), InvalidReason::Budget, "/nodes");
    invalid(&zeros(MAX_EDGES + 1), InvalidReason::Budget, "/nodes");
    invalid(&zeros(MAX_EDGES + 2), InvalidReason::Budget, "");

    let path = |count: usize| json!(vec!["f"; count]);
    assert!(flow_contract::parse(&document(&[sink("a", path(MAX_PATH_SEGMENTS))], &[])).is_ok());
    invalid(
        &document(&[sink("a", path(MAX_PATH_SEGMENTS + 1))], &[]),
        InvalidReason::Budget,
        "/nodes/0/endpoint/field_path",
    );
    // A value may have at most 256 containers around it. A valid contract
    // nests far less, so this only decides which reason a malformed document
    // is given.
    let nested =
        |depth: usize, leaf: &str| format!("{}{leaf}{}", "[".repeat(depth), "]".repeat(depth));
    invalid(&nested(257, ""), InvalidReason::Shape, "");
    invalid(&nested(258, ""), InvalidReason::Budget, "");
    invalid(&nested(256, "0"), InvalidReason::Shape, "");
    invalid(&nested(257, "0"), InvalidReason::Budget, "");
    invalid(&nested(300, "0"), InvalidReason::Budget, "");

    assert!(
        flow_contract::parse(&document(
            &[sink(&"a".repeat(MAX_ID_BYTES), json!([]))],
            &[]
        ))
        .is_ok()
    );
    invalid(
        &document(&[sink(&"a".repeat(MAX_ID_BYTES + 1), json!([]))], &[]),
        InvalidReason::Identifier,
        "/nodes/0/id",
    );
    // A capability name, an input name and a whole input ID are bounded.
    let named = |capability: String| {
        document(
            &[
                json!({"id":"a","kind":"sink","endpoint":{"kind":"capability_argument","capability":capability,"field_path":[]}}),
            ],
            &[],
        )
    };
    assert!(flow_contract::parse(&named("c".repeat(MAX_NAME_BYTES))).is_ok());
    invalid(
        &named("c".repeat(MAX_NAME_BYTES + 1)),
        InvalidReason::Identifier,
        "/nodes/0/endpoint/capability",
    );
    let site = |name: usize| typed(&format!("actor:Editor/{}", "n".repeat(name)));
    assert!(flow_contract::parse(&site(MAX_INPUT_NAME_BYTES)).is_ok());
    invalid(
        &site(MAX_INPUT_NAME_BYTES + 1),
        InvalidReason::Identifier,
        "/nodes/0/endpoint/input",
    );
    let whole = |total: usize| typed(&format!("actor:{}/n", "E".repeat(total - 8)));
    assert!(flow_contract::parse(&whole(MAX_NAME_BYTES)).is_ok());
    invalid(
        &whole(MAX_NAME_BYTES + 1),
        InvalidReason::Identifier,
        "/nodes/0/endpoint/input",
    );
    // The label bound is in UTF-8 bytes.
    let labelled = |label: String| {
        let mut node = source("a");
        node["label"] = json!(label);
        document(&[node], &[])
    };
    assert!(flow_contract::parse(&labelled("é".repeat(MAX_LABEL_BYTES / 2))).is_ok());
    invalid(
        &labelled("é".repeat(MAX_LABEL_BYTES / 2 + 1)),
        InvalidReason::LabelText,
        "/nodes/0/label",
    );
}

#[test]
fn the_first_fault_in_traversal_order_is_reported() {
    // A later version is reported as a version mismatch even when its other
    // members are unknown to this parser.
    assert_eq!(
        fault(r#"{"schema_version":3,"nodes":null,"rules":[]}"#),
        (Code::Version, None, "/schema_version".into())
    );
    // Root members, then nodes in array order, then edges in array order.
    let bad_node = json!({"id":"b","kind":"sink","endpoint":{"kind":"host_effect","effect":"print_page","field_path":[]}});
    let bad_edge = json!({"id":"r","from":"a","to":"missing","label":"allow"});
    invalid(
        &document(
            &[source("a"), bad_node.clone(), json!(null)],
            std::slice::from_ref(&bad_edge),
        ),
        InvalidReason::UnknownEffect,
        "/nodes/1/endpoint/effect",
    );
    invalid(
        &document(
            &[source("a"), sink("b", json!([]))],
            &[bad_edge, json!(null)],
        ),
        InvalidReason::EdgeLabel,
        "/edges/0/label",
    );
    let mut extra: Json = serde_json::from_str(&document(&[bad_node], &[])).unwrap();
    extra["policy"] = json!({});
    invalid(&extra.to_string(), InvalidReason::UnknownField, "/policy");
    // An unknown member is reported before a missing one.
    invalid(
        r#"{"schema_version":1,"nodes":[],"policy":1}"#,
        InvalidReason::UnknownField,
        "/policy",
    );
    // Of two unknown members the bytewise least is reported, in either order.
    for raw in [
        r#"{"schema_version":1,"nodes":[],"edges":[],"zeta":1,"alpha":1}"#,
        r#"{"alpha":1,"zeta":1,"schema_version":1,"nodes":[],"edges":[]}"#,
    ] {
        invalid(raw, InvalidReason::UnknownField, "/alpha");
    }
    // The wire-level checks come before the version check.
    assert_eq!(
        fault(r#"{"schema_version":3,"nodes":[],"nodes":[]}"#).1,
        Some(InvalidReason::DuplicateKey)
    );
    assert_eq!(
        fault(r#"{"schema_version":3,"nodes":["#).1,
        Some(InvalidReason::NotJson)
    );
    assert_eq!(
        fault(&format!(
            r#"{{"schema_version":3,"nodes":[{}]}}"#,
            vec!["0"; MAX_EDGES + 2].join(",")
        ))
        .1,
        Some(InvalidReason::Budget)
    );
    // Node IDs and edge IDs are separate namespaces.
    let shared = flow_contract::parse(&document(
        &[source("a"), sink("b", json!([]))],
        &[json!({"id":"a","from":"a","to":"b","label":"forbid"})],
    ))
    .unwrap();
    assert_eq!(shared.edges()[0].id, shared.nodes()[0].id);
}

#[test]
fn input_owners_are_a_kind_and_a_linker_identity() {
    for owner in [
        "actor:Editor",
        "actor:_e",
        "actor:note-field",
        "actor:component",
        "component:Editor",
        "component:actor",
        "component:M$widgets.ifc::NoteField",
        "component:M$lib/ui/widgets.ifc::NoteField",
        "component:M$.hidden/a-b_c.v2.ifc::_F",
        "component:M$.ifc::F",
    ] {
        assert!(valid_input_owner(owner), "{owner}");
        assert!(
            flow_contract::parse(&typed(&format!("{owner}/body"))).is_ok(),
            "{owner}"
        );
    }
    for owner in [
        "",
        "9e",
        "My Owner",
        " Editor",
        "List<Editor>",
        "a,b",
        "$",
        "..",
        "https:",
        "file:",
        "C:x",
        // The frozen IFC-FLOW1 spellings carry no owner kind.
        "Editor",
        "M$widgets.ifc::NoteField",
        // The kind is one of two exact words followed by one colon.
        "actor",
        "actor:",
        "component:",
        ":Editor",
        "Actor:Editor",
        "actors:Editor",
        "store:Editor",
        "actor::Editor",
        "actor: Editor",
        "actor:9e",
        "actor:actor:Editor",
        "component:actor:Editor",
        "actor:https:",
        "component:../x",
        // Only a component has a library identity.
        "actor:M$widgets.ifc::Editor",
        "component:M$",
        "component:M$widgets::F",
        "component:M$widgets.ifc",
        "component:M$widgets.ifc::",
        "component:M$widgets.ifc::9",
        "component:M$widgets.ifc:F",
        "component:M$./widgets.ifc::F",
        "component:M$../widgets.ifc::F",
        "component:M$a//b.ifc::F",
        "component:M$/a.ifc::F",
        "component:M$a./b.ifc::F",
        "component:M$a.ifc::F::G",
        "component:M$a b.ifc::F",
        "component:M$a.ifc/::F",
        "component:m$a.ifc::F",
    ] {
        assert!(!valid_input_owner(owner), "{owner}");
        invalid(
            &typed(&format!("{owner}/body")),
            InvalidReason::Identifier,
            "/nodes/0/endpoint/input",
        );
    }
    // The module path holds at most the linker's 32 segments.
    let deep = |segments: usize| format!("component:M${}m.ifc::F", "d/".repeat(segments - 1));
    assert!(valid_input_owner(&deep(MAX_MODULE_SEGMENTS)));
    assert!(!valid_input_owner(&deep(MAX_MODULE_SEGMENTS + 1)));
}

#[test]
fn diagnostics_do_not_echo_submitted_values() {
    const MARK: &str = "MARK7731";
    let cases = [
        document(
            &[json!({"id":format!("9{MARK}"),"kind":"sink","endpoint":{}})],
            &[],
        ),
        document(&[json!({"id":"a","kind":MARK,"endpoint":{}})], &[]),
        document(
            &[json!({"id":"a","kind":"source","label":format!("{MARK}\u{7}"),"endpoint":{}})],
            &[],
        ),
        document(
            &[
                json!({"id":"a","kind":"sink","endpoint":{"kind":"host_effect","effect":MARK,"field_path":[]}}),
            ],
            &[],
        ),
        document(
            &[
                json!({"id":"a","kind":"source","endpoint":{"kind":"capability_result","capability":"c","port":MARK,"field_path":[]}}),
            ],
            &[],
        ),
        document(
            &[
                json!({"id":"a","kind":"source","endpoint":{"kind":"capability_result","capability":"c","port":format!("pn.{MARK}"),"field_path":[]}}),
            ],
            &[],
        ),
        document(
            &[
                json!({"id":"a","kind":"sink","endpoint":{"kind":"host_effect","effect":format!("pn.{MARK}"),"field_path":[]}}),
            ],
            &[],
        ),
        document(
            &[
                json!({"id":"a","kind":"source","endpoint":{"kind":"user_input","input":format!("/{MARK}/note"),"field_path":[]}}),
            ],
            &[],
        ),
        document(&[sink("a", json!([{"variant":format!("{MARK}*")}]))], &[]),
        document(&[sink("a", json!([format!("{MARK}.x")]))], &[]),
        typed(&format!("M${MARK}::X/n")),
        typed(&format!("../{MARK}/n")),
        document(
            &[
                json!({"id":"a","kind":"sink","endpoint":{"kind":"capability_argument","capability":format!("{MARK}*"),"field_path":[]}}),
            ],
            &[],
        ),
        document(
            &[source("a"), sink("b", json!([]))],
            &[json!({"id":format!("{MARK}/r"),"from":"a","to":"b","label":"forbid"})],
        ),
        format!("{{\"schema_version\":1,\"nodes\":[],\"edges\":[],\"{MARK}\":1,\"{MARK}\":2}}"),
        document(
            &[sink("a", json!([]))],
            &[json!({"id":"r","from":MARK,"to":"a","label":"forbid"})],
        ),
        format!("{{\"schema_version\":1,\"nodes\":[],\"edges\":[],\"{MARK} key\":1}}"),
        format!(
            "{{\"schema_version\":1,\"nodes\":[],\"edges\":[],\"{}\":1}}",
            MARK.repeat(40)
        ),
        format!("{{\"schema_version\":1,\"nodes\":[],\"edges\":[] {MARK}"),
    ];
    for raw in cases {
        let error: ContractError = flow_contract::parse(&raw).unwrap_err();
        assert!(!error.to_string().contains(MARK), "{error}");
    }
    // A short printable unknown key is named so the author can find it.
    let named = format!("{{\"schema_version\":1,\"nodes\":[],\"edges\":[],\"{MARK}\":1}}");
    invalid(&named, InvalidReason::UnknownField, &format!("/{MARK}"));
}

type Edit<'a> = Box<dyn Fn(&mut Json) + 'a>;

#[test]
fn identity_covers_ids_labels_endpoints_and_edges() {
    let base: Json = serde_json::from_str(&read(
        Path::new(ROOT).join("positive/single-rule.json").as_path(),
    ))
    .unwrap();
    let identity = |value: &Json| flow_contract::parse(&value.to_string()).unwrap().identity();
    let pinned = identity(&base);
    assert_eq!(base["nodes"][0]["id"], "customer_notes");
    assert_eq!(base["nodes"][1]["id"], "external_prompt");
    let user_input = json!({"kind":"user_input","input":"actor:Editor/note_body","field_path":[]});
    let host_effect = json!({"kind":"host_effect","effect":"clipboard_write","field_path":[]});
    let extra = json!({"id":"typed_note","kind":"source","endpoint":user_input});
    let edits: Vec<Edit<'_>> = vec![
        Box::new(|v| v["nodes"][0]["label"] = json!("CRM customer notes.")),
        Box::new(|v| {
            v["nodes"][0].as_object_mut().unwrap().remove("label");
        }),
        Box::new(|v| v["nodes"][1]["label"] = json!("CRM customer notes")),
        Box::new(|v| v["nodes"][0]["endpoint"]["field_path"] = json!([])),
        Box::new(|v| v["nodes"][1]["endpoint"]["field_path"] = json!(["text", {"each":true}])),
        Box::new(|v| v["nodes"][1]["endpoint"]["field_path"] = json!(["text", {"variant":"long"}])),
        // A node ID, with the edge that names it.
        Box::new(|v| {
            v["nodes"][0]["id"] = json!("crm_notes");
            v["edges"][0]["from"] = json!("crm_notes");
        }),
        Box::new(|v| v["nodes"][0]["endpoint"]["capability"] = json!("read_account")),
        Box::new(|v| v["nodes"][1]["endpoint"]["capability"] = json!("translate")),
        Box::new(|v| {
            v["nodes"][0]["endpoint"]["port"] = json!("error");
            v["nodes"][0]["endpoint"]["field_path"] = json!([]);
        }),
        Box::new(|v| v["nodes"][0]["endpoint"]["port"] = json!("item")),
        Box::new(|v| v["nodes"][0]["endpoint"] = user_input.clone()),
        Box::new(|v| {
            v["nodes"][0]["endpoint"] =
                json!({"kind":"user_input","input":"actor:Editor/customer_picker","field_path":[]});
        }),
        Box::new(|v| v["nodes"][1]["endpoint"] = host_effect.clone()),
        Box::new(|v| {
            v["nodes"][1]["endpoint"] =
                json!({"kind":"host_effect","effect":"external_open","field_path":[]});
        }),
        // A node no rule names.
        Box::new(|v| v["nodes"].as_array_mut().unwrap().push(extra.clone())),
        // The same edge repointed at another source.
        Box::new(|v| {
            v["nodes"].as_array_mut().unwrap().push(extra.clone());
            v["edges"][0]["from"] = json!("typed_note");
        }),
        Box::new(|v| v["edges"][0]["id"] = json!("renamed_rule")),
        Box::new(|v| v["edges"] = json!([])),
    ];
    let mut seen = BTreeSet::from([pinned]);
    for (at, edit) in edits.iter().enumerate() {
        let mut changed = base.clone();
        edit(&mut changed);
        assert!(
            seen.insert(identity(&changed)),
            "edit {at} did not give a new identity"
        );
    }
}

#[test]
fn label_characters_are_a_fixed_list() {
    let labelled = |label: &str| {
        let mut node = source("a");
        node["label"] = json!(label);
        document(&[node], &[])
    };
    let rejected = [
        '\u{0}',
        '\u{7}',
        '\u{9}',
        '\u{a}',
        '\u{d}',
        '\u{1f}',
        '\u{7f}',
        '\u{85}',
        '\u{9f}',
        '\u{61c}',
        '\u{200b}',
        '\u{200e}',
        '\u{200f}',
        '\u{2028}',
        '\u{2029}',
        '\u{202a}',
        '\u{202b}',
        '\u{202c}',
        '\u{202d}',
        '\u{202e}',
        '\u{2060}',
        '\u{2066}',
        '\u{2067}',
        '\u{2068}',
        '\u{2069}',
        '\u{206a}',
        '\u{206d}',
        '\u{206f}',
        '\u{feff}',
        '\u{fff9}',
        '\u{fffa}',
        '\u{fffb}',
        '\u{e0000}',
        '\u{e0001}',
        '\u{e0041}',
        '\u{e007f}',
    ];
    for character in rejected {
        assert!(!label_character_admitted(character), "{character:?}");
        invalid(
            &labelled(&format!("notes{character}")),
            InvalidReason::LabelText,
            "/nodes/0/label",
        );
    }
    // The joiners some scripts need, and the neighbours of each rejected range.
    let admitted = [
        ' ',
        'é',
        '\u{a0}',
        '\u{61b}',
        '\u{61d}',
        '\u{200a}',
        '\u{200c}',
        '\u{200d}',
        '\u{2010}',
        '\u{2027}',
        '\u{202f}',
        '\u{205f}',
        '\u{2061}',
        '\u{2065}',
        '\u{2070}',
        '\u{fefe}',
        '\u{ff00}',
        '\u{fff8}',
        '\u{fffc}',
        '\u{1f600}',
        '\u{e0080}',
        '\u{e0100}',
    ];
    for character in admitted {
        assert!(label_character_admitted(character), "{character:?}");
        let contract = flow_contract::parse(&labelled(&format!("notes{character}"))).unwrap();
        let label = contract.nodes()[0].label.as_deref().unwrap();
        assert_eq!(label, format!("notes{character}"));
    }
}

#[test]
fn every_host_adapter_has_one_contract_position() {
    let mut selectable = BTreeSet::new();
    let mut outside = BTreeSet::new();
    for adapter in HostAdapter::ALL {
        match host_adapter_effect(*adapter) {
            AdapterEffect::Selectable(effect) => {
                selectable.insert(effect);
            }
            AdapterEffect::OutsideContract(check) => {
                assert!(!check.is_empty());
                outside.insert(adapter.name());
            }
            AdapterEffect::NoOutwardEffect => {}
        }
    }
    // Static assets and the separately granted PDF view share the request sink.
    let effects: BTreeSet<_> = HostEffect::ALL.iter().copied().collect();
    assert_eq!(
        host_adapter_effect(HostAdapter::DocumentPreview),
        AdapterEffect::Selectable(HostEffect::AssetRequest)
    );
    assert_eq!(selectable, effects);
    assert_eq!(
        outside,
        BTreeSet::from(["navigation_guard", "print_page", "session_end"])
    );
    // No selectable host effect ID reads as a provider effect port name.
    for effect in HostEffect::ALL {
        assert!(!names_effect_port(effect.name()));
    }
}

#[test]
fn lifecycle_and_effect_port_vocabularies_are_disjoint() {
    for name in EFFECT_PORT_IDS.iter().chain(EFFECT_FAMILIES) {
        assert!(names_effect_port(name), "{name}");
        assert!(LifecyclePort::parse(name).is_none(), "{name}");
    }
    for port in LifecyclePort::ALL {
        assert!(!names_effect_port(port.name()));
    }
    // The explicitly written result ports are exactly the fieldless or
    // non-default inbound lifecycle ports.
    assert_eq!(
        ResultPort::ALL
            .iter()
            .map(|port| port.name())
            .collect::<Vec<_>>(),
        ["error", "item", "terminal"]
    );
    for kind in OperationKind::ALL {
        assert_eq!(port_role(*kind, LifecyclePort::Request), PortRole::Sink);
        let sources = LifecyclePort::ALL
            .iter()
            .filter(|port| matches!(port_role(*kind, **port), PortRole::Source { .. }))
            .count();
        let expected = match kind {
            OperationKind::Query | OperationKind::Mutation => 2,
            OperationKind::Stream => 3,
            OperationKind::View | OperationKind::StoreWrite => 0,
        };
        assert_eq!(sources, expected, "{}", kind.name());
    }
    assert_eq!(Endpoint::KINDS.len(), 5);
}

#[test]
fn resolution_cases_use_only_frozen_names() {
    let cases: Json = serde_json::from_str(&read(
        Path::new(ROOT).join("resolution-cases.json").as_path(),
    ))
    .unwrap();
    assert_eq!(cases["schema_version"], 1);
    let (mut ids, mut reasons, mut statuses) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for case in cases["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        assert!(ids.insert(id), "duplicate case {id}");
        assert!(
            matches!(case["stage"].as_str(), Some("IFC-FLOW2" | "IFC-FLOW3")),
            "{id}"
        );
        assert!(!case["given"].as_str().unwrap().is_empty(), "{id}");
        let expect = case["expect"].as_object().unwrap();
        assert!(!expect.is_empty(), "{id}");
        for (key, value) in expect {
            let text = value.as_str().unwrap_or_default();
            let frozen = match key.as_str() {
                "code" => Code::parse(text).is_some_and(|code| {
                    !matches!(code, Code::Invalid | Code::Version | Code::EffectPort)
                }),
                "reason" => UnresolvedReason::parse(text)
                    .map(|r| reasons.insert(r))
                    .is_some(),
                "rule_status" => RuleStatus::parse(text)
                    .map(|s| statuses.insert(s))
                    .is_some(),
                "contract_status" => ContractStatus::parse(text).is_some(),
                "dependency" => DependencyKind::parse(text).is_some(),
                "used" => value.is_boolean(),
                _ => false,
            };
            assert!(frozen, "{id}: {key}={value}");
        }
        assert_eq!(
            expect.contains_key("reason"),
            expect.get("code") == Some(&json!("FLOW_CONTRACT_UNRESOLVED")),
            "{id}"
        );
    }
    assert_eq!(reasons.len(), UnresolvedReason::ALL.len());
    assert_eq!(statuses.len(), RuleStatus::ALL.len());
}

/// The frozen names are bound to the compiler's own enums: the mapping
/// functions are exhaustive matches, and the names equal the serialized names
/// the compiler already writes.
#[test]
fn frozen_names_are_bound_to_the_compiler_vocabularies() {
    let serialized = |value: Json| value.as_str().unwrap().to_owned();
    let families = [
        EffectFamily::Transport,
        EffectFamily::Clock,
        EffectFamily::Identity,
        EffectFamily::Session,
        EffectFamily::Completion,
    ];
    let mut names = BTreeSet::new();
    for family in families {
        assert_eq!(effect_family_name(family), serialized(json!(family)));
        names.insert(effect_family_name(family));
    }
    assert_eq!(names, EFFECT_FAMILIES.iter().copied().collect());
    assert_eq!(names.len(), EFFECT_FAMILIES.len());

    let kinds = [
        ast::OperationKind::View,
        ast::OperationKind::Query,
        ast::OperationKind::Mutation,
        ast::OperationKind::Stream,
    ];
    let mut mapped: BTreeSet<_> = kinds
        .iter()
        .map(|kind| {
            assert_eq!(operation_kind(*kind).name(), serialized(json!(kind)));
            operation_kind(*kind)
        })
        .collect();
    // A store write is a capability declaration, not a source operation.
    assert!(mapped.insert(OperationKind::StoreWrite));
    assert_eq!(mapped, OperationKind::ALL.iter().copied().collect());

    let transports = [
        Transport::Neutral,
        Transport::Wire,
        Transport::Host,
        Transport::Json,
        Transport::Ndjson,
    ];
    let mut mapped: BTreeSet<_> = transports
        .iter()
        .map(|transport| {
            let kind = records::provider_kind(transport);
            assert_eq!(kind.name(), serialized(json!(transport)));
            kind
        })
        .collect();
    assert!(mapped.insert(records::ProviderKind::None));
    assert_eq!(mapped, records::ProviderKind::ALL.iter().copied().collect());

    // The fixed effect-port IDs are the `pn.` literals of neutral binding
    // admission. This reads the source text, so it holds only while those
    // IDs are written there as literals.
    let binding = read(Path::new("src/providers/neutral/binding.rs"));
    let mut literals = BTreeSet::new();
    for piece in binding.split("\"pn.").skip(1) {
        let name = piece.split('"').next().unwrap();
        literals.insert(format!("pn.{name}"));
    }
    assert_eq!(
        literals,
        EFFECT_PORT_IDS.iter().map(|id| (*id).to_owned()).collect()
    );
}

fn record(name: &str) -> Json {
    serde_json::from_str(&read(&Path::new(ROOT).join("records").join(name))).unwrap()
}

/// The record examples are synthetic and are not produced by the compiler.
/// This checks them against the frozen vocabularies; it is not schema
/// validation.
#[test]
fn record_examples_use_the_frozen_vocabularies() {
    let mut kinds = BTreeSet::new();
    for name in [
        "comparison-authored.example.json",
        "comparison-resolved.example.json",
        "comparison-inventory.example.json",
    ] {
        let example = record(name);
        assert_eq!(example["schema_version"], records::RECORD_SCHEMA_VERSION);
        assert_eq!(example["outcome"], "compared", "{name}");
        let kind = records::ComparisonKind::parse(example["kind"].as_str().unwrap()).unwrap();
        assert!(kinds.insert(kind), "{name}");
        assert_eq!(example["statement"], kind.no_changes_limit(), "{name}");
        let mut order = Vec::new();
        for change in example["changes"].as_array().unwrap() {
            let code = records::ChangeCode::parse(change["code"].as_str().unwrap()).unwrap();
            assert_eq!(code.comparison(), kind, "{name}: {}", code.name());
            assert_eq!(
                change["class"],
                code.class().name(),
                "{name}: {}",
                code.name()
            );
            // The subject holds the code's fixed members and, where the code
            // has a choice, exactly one of the choice members.
            let keys: BTreeSet<&str> = change["subject"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            let mut want: BTreeSet<&str> =
                code.subject().iter().map(|member| member.name()).collect();
            let chosen: Vec<&str> = code
                .subject_choice()
                .iter()
                .map(|member| member.name())
                .filter(|member| keys.contains(member))
                .collect();
            assert_eq!(
                chosen.len(),
                usize::from(!code.subject_choice().is_empty()),
                "{name}: {}",
                code.name()
            );
            want.extend(chosen);
            assert_eq!(keys, want, "{name}: {}", code.name());
            order.push((code.name(), change["subject"].to_string()));
        }
        assert!(!order.is_empty(), "{name}");
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{name}");
    }
    assert_eq!(kinds.len(), records::ComparisonKind::ALL.len());
    // Every kind's statement keeps the sentence about unprohibited flows.
    for kind in records::ComparisonKind::ALL {
        let statement = kind.no_changes_limit();
        assert!(statement.starts_with("No changes means "), "{statement}");
        assert!(
            statement.ends_with(
                "It does not mean the program's flows are the same: a flow the contract does not prohibit can appear or disappear without changing either artifact."
            ),
            "{statement}"
        );
    }

    // Every code names its fixed members once; a choice has two or more
    // members, none of them fixed.
    for code in records::ChangeCode::ALL {
        let fixed: BTreeSet<_> = code.subject().iter().collect();
        assert_eq!(fixed.len(), code.subject().len(), "{}", code.name());
        assert!(!fixed.is_empty(), "{}", code.name());
        let choice: BTreeSet<_> = code.subject_choice().iter().collect();
        assert_eq!(choice.len(), code.subject_choice().len(), "{}", code.name());
        assert_ne!(choice.len(), 1, "{}", code.name());
        assert!(choice.is_disjoint(&fixed), "{}", code.name());
    }

    let unavailable = record("comparison-baseline-unavailable.example.json");
    assert_eq!(unavailable["outcome"], "baseline_unavailable");
    assert_eq!(unavailable["statement"], records::BASELINE_UNAVAILABLE);
    assert!(unavailable.get("changes").is_none());
    assert!(unavailable.get("baseline").is_none());

    // Every neutral declaration lists the two effect ports admission requires
    // of every neutral operation; no other provider kind has effect ports.
    let ids = |capability: &Json| -> Vec<String> {
        capability["effect_ports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|port| {
                let family = port["family"].as_str().unwrap();
                assert!(EFFECT_FAMILIES.contains(&family), "{family}");
                port["id"].as_str().unwrap().to_owned()
            })
            .collect()
    };
    let inventory = record("actor-inventory.example.json");
    assert_eq!(inventory["schema_version"], records::RECORD_SCHEMA_VERSION);
    let mut neutral = BTreeSet::new();
    for capability in inventory["capabilities"].as_array().unwrap() {
        let name = capability["name"].as_str().unwrap();
        assert!(OperationKind::parse(capability["kind"].as_str().unwrap()).is_some());
        let provider = capability["provider"]["kind"].as_str().unwrap();
        assert!(records::ProviderKind::parse(provider).is_some(), "{name}");
        let ports = ids(capability);
        assert!(ports.windows(2).all(|pair| pair[0] < pair[1]), "{name}");
        if provider == "neutral" {
            neutral.insert(name.to_owned());
            for required in ["pn.identity", "pn.completion"] {
                assert!(ports.iter().any(|id| id == required), "{name}: {required}");
            }
        } else {
            assert!(ports.is_empty(), "{name}");
        }
    }
    assert!(!neutral.is_empty());
    let owned = |sites: &Json| {
        for site in sites.as_array().unwrap() {
            let owner = site["owner"].as_str().unwrap();
            assert!(valid_input_owner(owner), "{owner}");
        }
    };
    for actor in inventory["actors"].as_array().unwrap() {
        owned(&actor["unnamed_input_sites"]);
    }

    let discovery = record("discovery.example.json");
    assert_eq!(discovery["schema_version"], records::RECORD_SCHEMA_VERSION);
    owned(&discovery["input_sites"]);
    owned(&discovery["unnamed_input_sites"]);
    for capability in discovery["capabilities"].as_array().unwrap() {
        let name = capability["name"].as_str().unwrap();
        let ports = ids(capability);
        assert_eq!(!ports.is_empty(), neutral.contains(name), "{name}");
        if neutral.contains(name) {
            for required in ["pn.identity", "pn.completion"] {
                assert!(ports.iter().any(|id| id == required), "{name}: {required}");
            }
        }
        for port in capability["effect_ports"].as_array().unwrap() {
            assert_eq!(port["selectable"], false, "{name}");
        }
    }
    assert_eq!(
        discovery["host_effects"],
        json!(
            HostEffect::ALL
                .iter()
                .map(|effect| effect.name())
                .collect::<BTreeSet<_>>()
        )
    );
    let outside: BTreeMap<String, String> = HostAdapter::ALL
        .iter()
        .filter_map(|adapter| match host_adapter_effect(*adapter) {
            AdapterEffect::OutsideContract(check) => {
                Some((adapter.name().to_owned(), check.to_owned()))
            }
            _ => None,
        })
        .collect();
    let listed: BTreeMap<String, String> = discovery["outside_contract"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["effect"].as_str().unwrap().to_owned(),
                entry["independent_check"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(listed, outside);

    let resolved = record("resolved-contract.example.json");
    assert_eq!(resolved["schema_version"], records::RECORD_SCHEMA_VERSION);
    assert!(ContractStatus::parse(resolved["status"].as_str().unwrap()).is_some());
    for rule in resolved["rules"].as_array().unwrap() {
        assert!(RuleStatus::parse(rule["status"].as_str().unwrap()).is_some());
    }
}

fn schemas() -> Vec<(&'static str, Json)> {
    let mut all = vec![
        ("contract.schema.json", schema::contract()),
        ("vocabulary.json", schema::vocabulary()),
    ];
    all.extend(records::schemas());
    all
}

#[test]
fn published_schema_goldens_are_current() {
    let directory = Path::new(ROOT).join("schemas");
    let mut names = BTreeSet::new();
    for (name, value) in schemas() {
        assert!(names.insert(name.to_owned()), "duplicate schema {name}");
        let actual: Json = serde_json::from_str(&read(&directory.join(name))).unwrap();
        assert_eq!(actual, value, "stale {name}");
        if name.ends_with(".schema.json") {
            let id = value["$id"].as_str().unwrap();
            assert!(
                id.starts_with("urn:interface:flow-contract:") && id.ends_with(":1"),
                "{id}"
            );
        }
    }
    let published: BTreeSet<String> = fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(published, names);
    // Representative cross-checks of the published contract schema against
    // the parser's own constants.
    let contract = schema::contract();
    assert_eq!(
        contract["properties"]["nodes"]["maxItems"],
        json!(MAX_NODES)
    );
    assert_eq!(
        contract["properties"]["edges"]["maxItems"],
        json!(MAX_EDGES)
    );
    assert_eq!(
        contract["$defs"]["path"]["maxItems"],
        json!(MAX_PATH_SEGMENTS)
    );
    assert_eq!(
        contract["$defs"]["host_effect"]["properties"]["effect"]["enum"],
        json!(
            HostEffect::ALL
                .iter()
                .map(|effect| effect.name())
                .collect::<Vec<_>>()
        )
    );
}

#[test]
#[ignore = "explicit schema publication; ordinary checks never rewrite goldens"]
fn publish_schemas() {
    let directory = Path::new(ROOT).join("schemas");
    fs::create_dir_all(&directory).unwrap();
    for (name, value) in schemas() {
        fs::write(
            directory.join(name),
            format!("{}\n", serde_json::to_string_pretty(&value).unwrap()),
        )
        .unwrap();
    }
}

#[test]
fn schema_version_2_allow_only_canonicalization_and_fail_closed_validation() {
    use wodget::flow_contract::contract::{EMPTY_V2_CANONICAL, SCHEMA_VERSION_V2};

    let empty_v2 = flow_contract::parse(EMPTY_V2_CANONICAL).unwrap();
    assert_eq!(empty_v2.schema_version(), SCHEMA_VERSION_V2);
    assert!(!empty_v2.requests_analysis());
    assert_eq!(empty_v2.canonical_bytes(), EMPTY_V2_CANONICAL.as_bytes());
    assert_ne!(empty_v2.identity(), Contract::empty().identity());

    let doc_v2 = |nodes: &[Json], edges: &[Json], restrictions: &[Json]| {
        json!({
            "schema_version": 2,
            "nodes": nodes,
            "edges": edges,
            "restrictions": restrictions
        })
        .to_string()
    };

    // Composable forbid + allow_only, deterministic canonical sorting of allow-lists & rules.
    let a = flow_contract::parse(&doc_v2(
        &[
            source("src"),
            sink("sink_b", json!([])),
            sink("sink_a", json!(["x"])),
        ],
        &[json!({"id":"e1","from":"src","to":"sink_b","label":"forbid"})],
        &[
            json!({"id":"z_rule","from":"src","allow":[],"label":"allow_only"}),
            json!({"id":"a_rule","from":"src","allow":["sink_b","sink_a"],"label":"allow_only"}),
        ],
    ))
    .unwrap();
    let b = flow_contract::parse(&doc_v2(
        &[
            sink("sink_a", json!(["x"])),
            source("src"),
            sink("sink_b", json!([])),
        ],
        &[json!({"label":"forbid","to":"sink_b","from":"src","id":"e1"})],
        &[
            json!({"label":"allow_only","allow":["sink_a","sink_b"],"from":"src","id":"a_rule"}),
            json!({"label":"allow_only","allow":[],"from":"src","id":"z_rule"}),
        ],
    ))
    .unwrap();
    assert_eq!(a, b);
    assert_eq!(a.canonical_bytes(), b.canonical_bytes());
    assert_eq!(a.identity(), b.identity());
    assert!(a.requests_analysis());
    assert_eq!(a.restrictions().len(), 2);
    assert_eq!(a.restrictions()[0].id, "a_rule");
    assert_eq!(
        a.restrictions()[0].effective_allow(&a),
        &["sink_a".to_owned(), "sink_b".to_owned()]
    );
    assert_eq!(a.restrictions()[1].id, "z_rule");
    assert!(a.restrictions()[1].effective_allow(&a).is_empty());
    // Existing v2 contracts without allow_lists omit "allow_lists" from canonical bytes.
    assert!(
        !std::str::from_utf8(&a.canonical_bytes())
            .unwrap()
            .contains("\"allow_lists\""),
        "v2 without allow_lists must keep canonical bytes unchanged"
    );
    let roundtrip =
        flow_contract::parse(std::str::from_utf8(&a.canonical_bytes()).unwrap()).unwrap();
    assert_eq!(roundtrip, a);

    // v1 rejects restrictions as unknown field.
    invalid(
        r#"{"schema_version":1,"nodes":[],"edges":[],"restrictions":[]}"#,
        InvalidReason::UnknownField,
        "/restrictions",
    );
    // v2 requires restrictions.
    invalid(
        r#"{"schema_version":2,"nodes":[],"edges":[]}"#,
        InvalidReason::MissingField,
        "/restrictions",
    );
    // Wrong restriction label fails closed.
    invalid(
        &doc_v2(
            &[source("src"), sink("s1", json!([]))],
            &[],
            &[json!({"id":"r1","from":"src","allow":["s1"],"label":"forbid"})],
        ),
        InvalidReason::EdgeLabel,
        "/restrictions/0/label",
    );
    // Duplicate rule ID between edge and restriction fails closed.
    invalid(
        &doc_v2(
            &[source("src"), sink("s1", json!([]))],
            &[json!({"id":"dup","from":"src","to":"s1","label":"forbid"})],
            &[json!({"id":"dup","from":"src","allow":["s1"],"label":"allow_only"})],
        ),
        InvalidReason::DuplicateId,
        "/restrictions/0/id",
    );
    // Duplicate allowed sink ID inside allow list fails closed.
    invalid(
        &doc_v2(
            &[source("src"), sink("s1", json!([]))],
            &[],
            &[json!({"id":"r1","from":"src","allow":["s1","s1"],"label":"allow_only"})],
        ),
        InvalidReason::DuplicateId,
        "/restrictions/0/allow/1",
    );
    // Unknown node in from or allow fails closed.
    invalid(
        &doc_v2(
            &[sink("s1", json!([]))],
            &[],
            &[json!({"id":"r1","from":"missing","allow":["s1"],"label":"allow_only"})],
        ),
        InvalidReason::UnknownNode,
        "/restrictions/0/from",
    );
    invalid(
        &doc_v2(
            &[source("src")],
            &[],
            &[json!({"id":"r1","from":"src","allow":["missing"],"label":"allow_only"})],
        ),
        InvalidReason::UnknownNode,
        "/restrictions/0/allow/0",
    );
    // Direction checks on from (must be source) and allow entries (must be sink).
    invalid(
        &doc_v2(
            &[sink("s1", json!([]))],
            &[],
            &[json!({"id":"r1","from":"s1","allow":[],"label":"allow_only"})],
        ),
        InvalidReason::Direction,
        "/restrictions/0/from",
    );
    invalid(
        &doc_v2(
            &[source("src")],
            &[],
            &[json!({"id":"r1","from":"src","allow":["src"],"label":"allow_only"})],
        ),
        InvalidReason::Direction,
        "/restrictions/0/allow/0",
    );
    // Unknown field on restriction object fails closed.
    invalid(
        &doc_v2(
            &[source("src")],
            &[],
            &[json!({"id":"r1","from":"src","allow":[],"label":"allow_only","extra":true})],
        ),
        InvalidReason::UnknownField,
        "/restrictions/0/extra",
    );

    // Authoring syntax: allow_lists, allow_ref, grouped from, capability_occurrence.
    let occ_omitted = json!({
        "id": "occ_a",
        "kind": "sink",
        "endpoint": {"kind": "capability_occurrence", "capability": "submit_claim"}
    });
    let occ_empty = json!({
        "id": "occ_a",
        "kind": "sink",
        "endpoint": {"kind": "capability_occurrence", "capability": "submit_claim", "field_path": []}
    });
    let rich_a = flow_contract::parse(
        &json!({
            "schema_version": 2,
            "nodes": [
                source("src_b"),
                source("src_a"),
                sink("sink_b", json!([])),
                sink("sink_a", json!(["ssn"])),
                occ_omitted,
            ],
            "allow_lists": [
                {"id": "list_empty", "allow": []},
                {"id": "list_claim", "allow": ["occ_a", "sink_a"]},
            ],
            "edges": [],
            "restrictions": [
                {"id": "r_group", "from": ["src_b", "src_a"], "allow_ref": "list_claim", "label": "allow_only"},
                {"id": "r_empty_ref", "from": "src_a", "allow_ref": "list_empty", "label": "allow_only"},
            ],
        })
        .to_string(),
    )
    .unwrap();
    let rich_b = flow_contract::parse(
        &json!({
            "schema_version": 2,
            "nodes": [
                occ_empty,
                sink("sink_a", json!(["ssn"])),
                sink("sink_b", json!([])),
                source("src_a"),
                source("src_b"),
            ],
            "allow_lists": [
                {"id": "list_claim", "allow": ["sink_a", "occ_a"]},
                {"id": "list_empty", "allow": []},
            ],
            "edges": [],
            "restrictions": [
                {"id": "r_empty_ref", "from": "src_a", "allow_ref": "list_empty", "label": "allow_only"},
                {"id": "r_group", "from": ["src_a", "src_b"], "allow_ref": "list_claim", "label": "allow_only"},
            ],
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(rich_a, rich_b);
    assert_eq!(rich_a.canonical_bytes(), rich_b.canonical_bytes());
    assert_eq!(rich_a.identity(), rich_b.identity());
    assert_eq!(rich_a.allow_lists().len(), 2);
    assert_eq!(rich_a.effective_restrictions().len(), 3);
    assert_eq!(
        flow_contract::parse(std::str::from_utf8(&rich_a.canonical_bytes()).unwrap()).unwrap(),
        rich_a
    );

    // v1 rejects allow_lists.
    invalid(
        r#"{"schema_version":1,"nodes":[],"edges":[],"allow_lists":[]}"#,
        InvalidReason::UnknownField,
        "/allow_lists",
    );
    // capability_occurrence rejects non-empty field_path and source direction.
    invalid(
        &json!({
            "schema_version": 2,
            "nodes": [{"id": "occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "c", "field_path": ["a"]}}],
            "edges": [],
            "restrictions": [],
        })
        .to_string(),
        InvalidReason::FieldPath,
        "/nodes/0/endpoint/field_path",
    );
    invalid(
        &json!({
            "schema_version": 2,
            "nodes": [{"id": "occ", "kind": "source", "endpoint": {"kind": "capability_occurrence", "capability": "c"}}],
            "edges": [],
            "restrictions": [],
        })
        .to_string(),
        InvalidReason::Direction,
        "/nodes/0/endpoint/kind",
    );
    // Restriction specifying both allow and allow_ref, or neither, fails closed.
    invalid(
        &json!({
            "schema_version": 2,
            "nodes": [source("src"), sink("s1", json!([]))],
            "allow_lists": [{"id": "al1", "allow": ["s1"]}],
            "edges": [],
            "restrictions": [{"id": "r1", "from": "src", "allow": ["s1"], "allow_ref": "al1", "label": "allow_only"}],
        })
        .to_string(),
        InvalidReason::Shape,
        "/restrictions/0",
    );
    invalid(
        &json!({
            "schema_version": 2,
            "nodes": [source("src")],
            "edges": [],
            "restrictions": [{"id": "r1", "from": "src", "label": "allow_only"}],
        })
        .to_string(),
        InvalidReason::MissingField,
        "/restrictions/0/allow",
    );
    // Undefined allow_ref fails closed.
    invalid(
        &json!({
            "schema_version": 2,
            "nodes": [source("src")],
            "edges": [],
            "restrictions": [{"id": "r1", "from": "src", "allow_ref": "missing_list", "label": "allow_only"}],
        })
        .to_string(),
        InvalidReason::UnknownNode,
        "/restrictions/0/allow_ref",
    );
    // Recursive allow_ref inside allow_lists is rejected as unknown field.
    invalid(
        &json!({
            "schema_version": 2,
            "nodes": [],
            "allow_lists": [{"id": "al1", "allow": [], "allow_ref": "al1"}],
            "edges": [],
            "restrictions": [],
        })
        .to_string(),
        InvalidReason::UnknownField,
        "/allow_lists/0/allow_ref",
    );
    // Grouped from: empty array, duplicate source ID, or sink node in from all fail closed.
    invalid(
        &doc_v2(
            &[source("src")],
            &[],
            &[json!({"id":"r1","from":[],"allow":[],"label":"allow_only"})],
        ),
        InvalidReason::Shape,
        "/restrictions/0/from",
    );
    invalid(
        &doc_v2(
            &[source("src")],
            &[],
            &[json!({"id":"r1","from":["src","src"],"allow":[],"label":"allow_only"})],
        ),
        InvalidReason::DuplicateId,
        "/restrictions/0/from/1",
    );
    invalid(
        &doc_v2(
            &[source("src"), sink("s1", json!([]))],
            &[],
            &[json!({"id":"r1","from":["src","s1"],"allow":[],"label":"allow_only"})],
        ),
        InvalidReason::Direction,
        "/restrictions/0/from/1",
    );
    // Duplicate IDs across nodes / allow_lists / edges / restrictions fail closed in v2.
    invalid(
        &json!({
            "schema_version": 2,
            "nodes": [source("shared")],
            "allow_lists": [{"id": "shared", "allow": []}],
            "edges": [],
            "restrictions": [],
        })
        .to_string(),
        InvalidReason::DuplicateId,
        "/allow_lists/0/id",
    );
    invalid(
        &json!({
            "schema_version": 2,
            "nodes": [source("src")],
            "allow_lists": [{"id": "shared", "allow": []}],
            "edges": [],
            "restrictions": [{"id": "shared", "from": "src", "allow_ref": "shared", "label": "allow_only"}],
        })
        .to_string(),
        InvalidReason::DuplicateId,
        "/restrictions/0/id",
    );
    invalid(
        &json!({
            "schema_version": 2,
            "nodes": [source("shared")],
            "edges": [],
            "restrictions": [{"id": "shared", "from": "shared", "allow": [], "label": "allow_only"}],
        })
        .to_string(),
        InvalidReason::DuplicateId,
        "/restrictions/0/id",
    );
}
