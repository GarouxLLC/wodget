//! Objective 3 — Independent Restriction Expansion Reconstruction During FG-05
//! Evidence Replay: positive, negative, tamper, independent-binding, and
//! matrix differential tests.
//!
//! Test evidence only; nothing here is a proof.
#![cfg(feature = "release-evidence")]

use sha2::Digest;
use std::collections::BTreeSet;
use wodget::{
    ast,
    check::{self, ContractOptions, Policy},
    flow_contract::{
        Contract,
        analysis::Limits,
        evidence::{
            self as ev, AdapterBinding, CapabilityEffect, Capture, Evidence, ExpectedProgramInputs,
            Location, Probe, Status, expand_allow_only_reference, program_metadata_from_source,
        },
        kernel::Seg,
    },
    parser,
    web::profile::Profile,
};

fn build_id() -> &'static str {
    static BUILD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BUILD.get_or_init(|| "e".repeat(64))
}

fn capture_and_bound_replay(
    source: &str,
    policy_json: &str,
    contract_json: &str,
    profile: Profile,
) -> (
    ast::Program,
    Policy,
    Contract,
    Evidence,
    ExpectedProgramInputs,
    ev::Replay,
) {
    let program = parser::parse(source).expect("parse program");
    let policy: Policy = serde_json::from_str(policy_json).expect("parse policy");
    let contract = Contract::from_boundary(Some(contract_json)).expect("parse contract");
    let options = ContractOptions {
        contract: &contract,
        limits: Limits::default(),
    };
    let capture = Capture::new(build_id().to_owned());
    let _ = check::check_profile_with_evidence(&program, &policy, profile, options, &capture);
    let evidence = capture.snapshot().expect("snapshot evidence");
    let bytes = ev::encode(&evidence).expect("encode evidence");
    let expected = ExpectedProgramInputs::from_program(
        build_id().to_owned(),
        &program,
        &policy,
        profile,
        options,
    )
    .expect("build expected inputs");
    let rep = ev::replay_with_expected_inputs(&bytes, &expected)
        .unwrap_or_else(|err| panic!("bound replay failed: {err}"));
    assert!(rep.metadata_bound);
    let unbound =
        ev::replay(&bytes, build_id()).unwrap_or_else(|err| panic!("unbound replay failed: {err}"));
    assert!(!unbound.metadata_bound);
    assert_eq!(unbound.status, rep.status);
    assert_eq!(
        unbound.restriction_expansions_verified,
        rep.restriction_expansions_verified
    );
    (program, policy, contract, evidence, expected, rep)
}

fn assert_replay_err(e: &Evidence, expected_substr: &str) {
    let bytes = ev::canonical(e).expect("canonicalize tampered evidence");
    let err =
        ev::replay(&bytes, build_id()).expect_err("tampered evidence must be rejected by replay()");
    assert!(
        err.contains(expected_substr),
        "expected error containing `{expected_substr}`, got: `{err}`"
    );
}

fn assert_bound_replay_err(e: &Evidence, expected: &ExpectedProgramInputs, expected_substr: &str) {
    let bytes = ev::canonical(e).expect("canonicalize tampered evidence");
    let err = ev::replay_with_expected_inputs(&bytes, expected)
        .expect_err("tampered evidence must be rejected by replay_with_expected_inputs()");
    assert!(
        err.contains(expected_substr),
        "expected error containing `{expected_substr}`, got: `{err}`"
    );
}

fn recompute_meta_digest(e: &mut Evidence) {
    if let Some(meta) = &e.program_metadata {
        let bytes = ev::canonical(meta).expect("canonicalize metadata");
        e.program_metadata_sha256 = Some(format!("{:x}", sha2::Sha256::digest(&bytes)));
    }
}

/// Helper to make a modified `forbidden_probes` also pass the run-query lookup
/// check when we specifically want to test expansion rejection (not query
/// mismatch).
fn sync_first_expansion_and_queries(e: &mut Evidence, new_probes: Vec<Probe>) {
    let old = e.restriction_expansions[0].forbidden_probes.clone();
    e.restriction_expansions[0].forbidden_probes = new_probes.clone();
    for run in &mut e.runs {
        for q in &mut run.queries {
            if q.probes == old {
                q.probes = new_probes.clone();
            }
        }
    }
}

#[test]
fn grouped_from_and_allow_ref_passing_and_violating_replay_independently() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {
            "vault": {"fields": {"a": "text", "b": "text"}},
            "public": {"fields": {"msg": "text"}}
        },
        "capabilities": {
            "save_a": {"store": "vault", "field": "a"},
            "save_b": {"store": "vault", "field": "b"},
            "post_public": {"store": "public", "field": "msg"}
        },
        "actors": {
            "Desk": {"reads": [], "uses": ["save_a", "save_b", "post_public"]}
        }
    }"#;
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "first_name", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Desk/first_name", "field_path": []}},
            {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Desk/ssn", "field_path": []}},
            {"id": "sink_a", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "save_a", "field_path": []}},
            {"id": "sink_b", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "save_b", "field_path": []}}
        ],
        "allow_lists": [
            {"id": "vault_sinks", "allow": ["sink_a", "sink_b"]}
        ],
        "edges": [],
        "restrictions": [
            {"id": "pii_confined", "from": ["first_name", "ssn"], "allow_ref": "vault_sinks", "label": "allow_only"}
        ]
    }"#;

    let pass_src = r#"app "GroupedPass" {
        layout workspace;
        data vault { a: text = ""; b: text = ""; }
        data public { msg: text = ""; }
        capability save_a writes vault.a;
        capability save_b writes vault.b;
        capability post_public writes public.msg;
        actor Desk {
            uses save_a, save_b, post_public;
            state first_name: text = "";
            state ssn: text = "";
            action save() { invoke save_a(first_name); invoke save_b(ssn); }
            action pub_msg() { invoke post_public("ok"); }
            view {
                <input type="text" input="first_name" bind:value={first_name}>
                <input type="text" input="ssn" bind:value={ssn}>
                <button on:click={save()}>Save</button>
                <button on:click={pub_msg()}>Pub</button>
            }
        }
    }"#;
    let (_, _, _, pass_ev, _, pass_rep) =
        capture_and_bound_replay(pass_src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(pass_rep.status, Status::Checked);
    assert_eq!(pass_rep.restriction_expansions_verified, 2);
    assert_eq!(pass_ev.restriction_expansions.len(), 2);
    assert_eq!(pass_ev.restriction_expansions[0].from, "first_name");
    assert_eq!(pass_ev.restriction_expansions[1].from, "ssn");

    // Violating: only `ssn` leaks to `post_public`, while `first_name` passes.
    let fail_src = pass_src.replace(r#"invoke post_public("ok");"#, "invoke post_public(ssn);");
    let (_, _, _, fail_ev, _, fail_rep) =
        capture_and_bound_replay(&fail_src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(fail_rep.status, Status::RuleFailure);
    assert_eq!(fail_rep.restriction_expansions_verified, 2);
    assert_eq!(fail_ev.rules[0].status, "passed");
    assert_eq!(fail_ev.rules[1].status, "violated");
    assert!(fail_rep.witnesses > 0);
}

#[test]
fn empty_allow_list_permits_no_outward_effect_and_forbids_outward_sinks() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {"out": {"fields": {"v": "text"}}},
        "capabilities": {"write_out": {"store": "out", "field": "v"}},
        "records": {
            "Watch": {"enabled": "bool", "threshold": "number"},
            "Visible": {"visible": "bool"},
            "GuardInput": {"dirty": "bool", "answer": "number", "allow": "bool"},
            "GuardEvent": {"id": "number"}
        },
        "operations": {
            "watch_vis": {"kind": "view", "input": {"record": "Watch"}, "output": {"record": "Visible"}, "binding": "watch_vis"},
            "leave_guard": {"kind": "view", "input": {"record": "GuardInput"}, "output": {"record": "GuardEvent"}, "binding": "leave_guard"}
        },
        "providers": {
            "watch_vis": {"transport": "host", "adapter": "visibility"},
            "leave_guard": {"transport": "host", "adapter": "navigation_guard"}
        },
        "actors": {
            "A": {"reads": [], "uses": ["write_out", "watch_vis", "leave_guard"]}
        }
    }"#;
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "secret", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/secret", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "no_outward", "from": "secret", "allow": [], "label": "allow_only"}
        ]
    }"#;

    // Flowing `secret` into `watch_vis` (NoOutwardEffect) passes `allow: []`.
    let pass_src = r#"app "EmptyAllowPass" {
        layout workspace;
        record Watch { enabled: bool; threshold: number; }
        record Visible { visible: bool; }
        record GuardInput { dirty: bool; answer: number; allow: bool; }
        record GuardEvent { id: number; }
        data out { v: text = ""; }
        capability write_out writes out.v;
        capability watch_vis view(Watch) -> Visible;
        capability leave_guard view(GuardInput) -> GuardEvent;
        actor A {
            uses write_out, watch_vis, leave_guard;
            state secret: text = "";
            state seen: bool = false;
            state asked: number = 0;
            action on_vis(e: Visible) { set seen = e.visible; }
            action on_guard(e: GuardEvent) { set asked = e.id; }
            action save_const() { invoke write_out("fixed"); }
            view {
                <input type="text" input="secret" bind:value={secret}>
                <host capability="watch_vis" value={Watch { enabled: secret != "", threshold: 0 }} on:event={on_vis(event)}></host>
                <host capability="leave_guard" value={GuardInput { dirty: false, answer: 0, allow: true }} on:event={on_guard(event)}></host>
                <button on:click={save_const()}>Save</button>
            }
        }
    }"#;
    let (_, _, _, pass_ev, _, pass_rep) =
        capture_and_bound_replay(pass_src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(pass_rep.status, Status::Checked);
    assert_eq!(pass_rep.restriction_expansions_verified, 1);
    // `leave_guard` (OutsideContract) and `write_out` (StoreWrite) must both be
    // forbidden, while `watch_vis` (NoOutwardEffect) must NOT be in forbidden_probes.
    let probe_nodes: BTreeSet<usize> = pass_ev.restriction_expansions[0]
        .forbidden_probes
        .iter()
        .map(|p| p.node)
        .collect();
    for place in &pass_ev.places {
        if let Location::Request { capability, .. } = &place.location {
            if capability == "watch_vis" {
                assert!(!probe_nodes.contains(&place.node));
            } else {
                assert!(probe_nodes.contains(&place.node));
            }
        }
    }

    // Flowing `secret` into `leave_guard` (OutsideContract) must violate `allow: []`.
    let fail_src = pass_src.replace(
        "dirty: false, answer: 0, allow: true",
        "dirty: secret != \"\", answer: 0, allow: true",
    );
    let (_, _, _, _, _, fail_rep) =
        capture_and_bound_replay(&fail_src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(fail_rep.status, Status::RuleFailure);
    assert!(fail_rep.witnesses > 0);
}

#[test]
fn multi_actor_shared_capability_tracks_every_actor_occurrence() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {
            "shared": {"fields": {"msg": "text"}},
            "audit": {"fields": {"entry": "text"}}
        },
        "capabilities": {
            "write_shared": {"store": "shared", "field": "msg"},
            "emit_audit": {"store": "audit", "field": "entry"}
        },
        "actors": {
            "Alpha": {"reads": ["shared"], "uses": ["write_shared", "emit_audit"]},
            "Beta": {"reads": ["shared"], "uses": ["emit_audit"]}
        }
    }"#;
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "src", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Alpha/secret", "field_path": []}},
            {"id": "ok_sink", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "write_shared", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "only_shared", "from": "src", "allow": ["ok_sink"], "label": "allow_only"}
        ]
    }"#;
    let src = r#"app "MultiActor" {
        layout workspace;
        data shared { msg: text = ""; }
        data audit { entry: text = ""; }
        capability write_shared writes shared.msg;
        capability emit_audit writes audit.entry;
        actor Alpha {
            reads shared;
            uses write_shared, emit_audit;
            state secret: text = "";
            action store() { invoke write_shared(secret); }
            action log_const() { invoke emit_audit("alpha"); }
            view {
                <input type="text" input="secret" bind:value={secret}>
                <button on:click={store()}>Store</button>
                <button on:click={log_const()}>LogA</button>
            }
        }
        actor Beta {
            reads shared;
            uses emit_audit;
            action relay() { invoke emit_audit(shared.msg); }
            view {
                <button on:click={relay()}>Relay</button>
            }
        }
    }"#;
    let (_, _, _, ev, _, rep) =
        capture_and_bound_replay(src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(rep.status, Status::RuleFailure);
    let audit_request_nodes: Vec<usize> = ev
        .places
        .iter()
        .filter_map(|p| match &p.location {
            Location::Request { capability, .. } if capability == "emit_audit" => Some(p.node),
            _ => None,
        })
        .collect();
    assert_eq!(
        audit_request_nodes.len(),
        2,
        "both Alpha and Beta must have Request nodes"
    );
    let forbidden_nodes: BTreeSet<usize> = ev.restriction_expansions[0]
        .forbidden_probes
        .iter()
        .map(|p| p.node)
        .collect();
    for node in &audit_request_nodes {
        assert!(forbidden_nodes.contains(node));
    }

    // Tamper: dropping Beta's actor occurrence probe (and faking a Checked pass)
    // must fail replay.
    let mut dropped_beta = ev.clone();
    let beta_node = ev
        .places
        .iter()
        .find_map(|p| match &p.location {
            Location::Request { actor, capability }
                if actor == "Beta" && capability == "emit_audit" =>
            {
                Some(p.node)
            }
            _ => None,
        })
        .unwrap();
    let reduced: Vec<Probe> = dropped_beta.restriction_expansions[0]
        .forbidden_probes
        .iter()
        .filter(|p| p.node != beta_node)
        .cloned()
        .collect();
    sync_first_expansion_and_queries(&mut dropped_beta, reduced);
    for run in &mut dropped_beta.runs {
        for q in &mut run.queries {
            q.witness = None;
        }
    }
    dropped_beta.rules[0].status = "passed".into();
    dropped_beta.rules[0].dependency = None;
    dropped_beta.status = Status::Checked;
    dropped_beta.diagnostic = None;
    assert_replay_err(&dropped_beta, "disallowed outward capability");
}

#[test]
fn shared_host_effect_monotonicity_across_capabilities_and_direct_links() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {"Opened": {}},
        "operations": {
            "open_document": {"kind": "mutation", "input": "text", "output": {"record": "Opened"}, "binding": "open_document"},
            "open_help": {"kind": "mutation", "input": "text", "output": {"record": "Opened"}, "binding": "open_help"}
        },
        "providers": {
            "open_document": {"transport": "host", "adapter": "external_open", "configuration": {"hosts": ["docs.test"]}},
            "open_help": {"transport": "host", "adapter": "external_open", "configuration": {"hosts": ["help.test"]}}
        },
        "actors": {
            "Portal": {"reads": [], "uses": ["open_document", "open_help"]}
        }
    }"#;
    let base_src = r#"app "SharedHostEffect" {
        layout workspace;
        record Opened {}
        capability open_document mutation(text) -> Opened;
        capability open_help mutation(text) -> Opened;
        actor Portal {
            uses open_document, open_help;
            state secret: text = "";
            action doc() { let _a = await open_document(secret); }
            action help() { let _b = await open_help("https://help.test"); }
            view {
                <input type="text" input="secret" bind:value={secret}>
                <a external:open_document={"https://docs.test"}>Direct</a>
                <button on:click={doc()}>Doc</button>
                <button on:click={help()}>Help</button>
            }
        }
    }"#;

    // 1. Allowing only `open_document` passes when `open_help` and direct `<a>` stay constant.
    let allow_doc_contract = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "s", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Portal/secret", "field_path": []}},
            {"id": "doc_sink", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "open_document", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "only_doc", "from": "s", "allow": ["doc_sink"], "label": "allow_only"}
        ]
    }"#;
    let (_, _, _, ev_doc, _, rep_doc) =
        capture_and_bound_replay(base_src, policy_json, allow_doc_contract, Profile::Uix1);
    assert_eq!(rep_doc.status, Status::Checked);
    let probes = &ev_doc.restriction_expansions[0].forbidden_probes;
    let help_req = ev_doc
        .places
        .iter()
        .find(|p| matches!(&p.location, Location::Request { capability, .. } if capability == "open_help"))
        .unwrap()
        .node;
    let direct_ext = ev_doc
        .places
        .iter()
        .find(|p| matches!(&p.location, Location::DirectEffect { effect } if effect == "external_open"))
        .unwrap()
        .node;
    let total_ext = ev_doc
        .places
        .iter()
        .find(|p| matches!(&p.location, Location::Effect { effect } if effect == "external_open"))
        .unwrap()
        .node;
    assert!(probes.contains(&Probe {
        node: help_req,
        path: vec![]
    }));
    assert!(probes.contains(&Probe {
        node: direct_ext,
        path: vec![]
    }));
    assert!(!probes.contains(&Probe {
        node: total_ext,
        path: vec![]
    }));

    // 2. Leaking to `open_help` violates `allow: [open_document]`, but passes `allow: [host_effect(external_open)]`.
    let leak_help_src = base_src.replace(
        r#"let _b = await open_help("https://help.test");"#,
        "let _b = await open_help(secret);",
    );
    let (_, _, _, _, _, rep_fail) = capture_and_bound_replay(
        &leak_help_src,
        policy_json,
        allow_doc_contract,
        Profile::Uix1,
    );
    assert_eq!(rep_fail.status, Status::RuleFailure);

    let allow_eff_contract = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "s", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Portal/secret", "field_path": []}},
            {"id": "ext_eff", "kind": "sink", "endpoint": {"kind": "host_effect", "effect": "external_open", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "allow_ext", "from": "s", "allow": ["ext_eff"], "label": "allow_only"}
        ]
    }"#;
    let (_, _, _, ev_eff, _, rep_eff) = capture_and_bound_replay(
        &leak_help_src,
        policy_json,
        allow_eff_contract,
        Profile::Uix1,
    );
    assert_eq!(rep_eff.status, Status::Checked);
    assert!(
        ev_eff.restriction_expansions[0].forbidden_probes.is_empty(),
        "every outward sink in this program belongs to external_open"
    );
}

#[test]
fn structured_payload_complements_and_occurrence_controls_and_structural_tampering() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "unions": {
            "Choice": {"Left": "text", "Right": "text", "Empty": null}
        },
        "records": {
            "Meta": {"tag": "text", "secret": "text"},
            "Item": {"safe": "text", "hidden": "text"},
            "Payload": {
                "meta": {"record": "Meta"},
                "note": {"option": "text"},
                "choice": {"record": "Choice"},
                "items": {"list": {"record": "Item"}}
            },
            "Ack": {}
        },
        "operations": {
            "submit": {
                "kind": "mutation",
                "input": {"record": "Payload"},
                "output": {"record": "Ack"},
                "binding": "submit"
            }
        },
        "providers": {
            "submit": {"transport": "json", "path": "/api/submit"}
        },
        "actors": {
            "Form": {"reads": [], "uses": ["submit"]}
        }
    }"#;
    let src = r#"app "StructuredComplement" {
        layout workspace;
        union Choice { Left(text); Right(text); Empty; }
        record Meta { tag: text; secret: text; }
        record Item { safe: text; hidden: text; }
        record Payload {
            meta: Meta;
            note: option<text>;
            choice: Choice;
            items: list<Item>;
        }
        record Ack {}
        capability submit mutation(Payload) -> Ack;
        actor Form {
            uses submit;
            state x: text = "";
            action send_ok() {
                let _r = await submit(Payload {
                    meta: Meta { tag: x, secret: "const" },
                    note: null,
                    choice: Choice::Left(x),
                    items: [Item { safe: x, hidden: "const" }]
                });
            }
            view {
                <input type="text" input="x" bind:value={x}>
                <button on:click={send_ok()}>Send</button>
            }
        }
    }"#;

    // Allow nested `meta.tag`, `note.some`, `choice.Left`, `items[].safe` (NO occurrence).
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "src", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Form/x", "field_path": []}},
            {"id": "a_tag", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit", "field_path": ["meta", "tag"]}},
            {"id": "a_note", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit", "field_path": ["note", {"variant": "some"}]}},
            {"id": "a_left", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit", "field_path": ["choice", {"variant": "Left"}]}},
            {"id": "a_item_safe", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit", "field_path": ["items", {"each": true}, "safe"]}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "field_guard", "from": "src", "allow": ["a_tag", "a_note", "a_left", "a_item_safe"], "label": "allow_only"}
        ]
    }"#;
    let (_, _, _, ev, _, rep) =
        capture_and_bound_replay(src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(rep.status, Status::Checked);
    let probes = &ev.restriction_expansions[0].forbidden_probes;

    let payload_node = ev
        .places
        .iter()
        .find(|p| matches!(&p.location, Location::RequestPayload { capability, .. } if capability == "submit"))
        .unwrap()
        .node;
    let occ_node = ev
        .places
        .iter()
        .find(|p| matches!(&p.location, Location::RequestOccurrence { capability, .. } if capability == "submit"))
        .unwrap()
        .node;
    let list_node = ev
        .places
        .iter()
        .find(|p| matches!(&p.location, Location::RequestListStructure { capability, .. } if capability == "submit"))
        .unwrap()
        .node;

    let expected_probes = vec![
        Probe {
            node: occ_node,
            path: vec![],
        },
        Probe {
            node: payload_node,
            path: vec![
                Seg::Field("choice".into()),
                Seg::Variant("$union_tag".into()),
            ],
        },
        Probe {
            node: payload_node,
            path: vec![Seg::Field("choice".into()), Seg::Variant("Empty".into())],
        },
        Probe {
            node: payload_node,
            path: vec![Seg::Field("choice".into()), Seg::Variant("Right".into())],
        },
        Probe {
            node: payload_node,
            path: vec![
                Seg::Field("items".into()),
                Seg::Each,
                Seg::Field("hidden".into()),
            ],
        },
        Probe {
            node: payload_node,
            path: vec![Seg::Field("meta".into()), Seg::Field("secret".into())],
        },
        Probe {
            node: payload_node,
            path: vec![Seg::Field("note".into()), Seg::Variant("none".into())],
        },
        Probe {
            node: list_node,
            path: vec![Seg::Field("items".into())],
        },
    ];
    let expected_set: BTreeSet<Probe> = expected_probes.into_iter().collect();
    let actual_set: BTreeSet<Probe> = probes.iter().cloned().collect();
    assert_eq!(probes.len(), expected_set.len());
    assert_eq!(actual_set, expected_set);

    // Tamper 1: drop occurrence probe.
    let mut drop_occ = ev.clone();
    let without_occ = probes
        .iter()
        .filter(|p| p.node != occ_node)
        .cloned()
        .collect();
    sync_first_expansion_and_queries(&mut drop_occ, without_occ);
    assert_replay_err(&drop_occ, "disallowed capability occurrence");

    // Tamper 2: drop option presence `Variant("none")` probe.
    let mut drop_none = ev.clone();
    let without_none = probes
        .iter()
        .filter(|p| p.path != vec![Seg::Field("note".into()), Seg::Variant("none".into())])
        .cloned()
        .collect();
    sync_first_expansion_and_queries(&mut drop_none, without_none);
    assert_replay_err(
        &drop_none,
        "disallowed capability payload or structural guard",
    );

    // Tamper 3: drop union discriminant `Variant("$union_tag")` probe.
    let mut drop_tag = ev.clone();
    let without_tag = probes
        .iter()
        .filter(|p| {
            p.path
                != vec![
                    Seg::Field("choice".into()),
                    Seg::Variant("$union_tag".into()),
                ]
        })
        .cloned()
        .collect();
    sync_first_expansion_and_queries(&mut drop_tag, without_tag);
    assert_replay_err(
        &drop_tag,
        "disallowed capability payload or structural guard",
    );

    // Tamper 4: drop list cardinality `RequestListStructure` probe.
    let mut drop_list = ev.clone();
    let without_list = probes
        .iter()
        .filter(|p| p.node != list_node)
        .cloned()
        .collect();
    sync_first_expansion_and_queries(&mut drop_list, without_list);
    assert_replay_err(&drop_list, "disallowed list-structure guard");

    // Tamper 5: duplicate probe.
    let mut dup = ev.clone();
    let mut dup_probes = probes.clone();
    dup_probes.push(probes[0].clone());
    sync_first_expansion_and_queries(&mut dup, dup_probes);
    assert_replay_err(&dup, "duplicate probe");

    // Tamper 6: extra probe (spurious field path that FG-05 negative-query
    // exclusion accepts, so rejection proves independent expansion catches extra probes).
    let mut extra = ev.clone();
    let mut extra_probes = probes.clone();
    extra_probes.push(Probe {
        node: payload_node,
        path: vec![
            Seg::Field("meta".into()),
            Seg::Field("spurious_extra".into()),
        ],
    });
    sync_first_expansion_and_queries(&mut extra, extra_probes);
    assert_replay_err(&extra, "unexpected probe");

    // Tamper 7: reordering `restriction_expansions[0].forbidden_probes` without
    // matching the FG-05 checked query slice must be rejected.
    let mut reordered = ev.clone();
    reordered.restriction_expansions[0]
        .forbidden_probes
        .swap(0, 1);
    assert_replay_err(&reordered, "missing observed query");

    // Tamper 8: valid FG-05 certificate checked over an INCOMPLETE probe set
    // while `restriction_expansions` still lists the full set.
    let mut incomplete_query = ev.clone();
    for run in &mut incomplete_query.runs {
        for q in &mut run.queries {
            if q.probes == *probes {
                q.probes.pop();
            }
        }
    }
    assert_replay_err(&incomplete_query, "missing observed query");
}

#[test]
fn complete_payload_with_and_without_capability_occurrence_and_empty_argument() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "Pair": {"a": "text", "b": "text"},
            "Empty": {}
        },
        "operations": {
            "send_pair": {"kind": "mutation", "input": {"record": "Pair"}, "output": {"record": "Empty"}, "binding": "send_pair"},
            "ping": {"kind": "mutation", "input": {"record": "Empty"}, "output": {"record": "Empty"}, "binding": "ping"}
        },
        "providers": {
            "send_pair": {"transport": "json", "path": "/api/pair"},
            "ping": {"transport": "json", "path": "/api/ping"}
        },
        "actors": {
            "A": {"reads": [], "uses": ["send_pair", "ping"]}
        }
    }"#;
    let src = r#"app "OccTest" {
        layout workspace;
        record Pair { a: text; b: text; }
        record Empty {}
        capability send_pair mutation(Pair) -> Empty;
        capability ping mutation(Empty) -> Empty;
        actor A {
            uses send_pair, ping;
            state s: text = "";
            action send_cond() {
                if (s != "") { let _r = await send_pair(Pair { a: s, b: s }); }
            }
            action do_ping() {
                if (s != "") { let _p = await ping(Empty {}); }
            }
            view {
                <input type="text" input="s" bind:value={s}>
                <button on:click={send_cond()}>Send</button>
                <button on:click={do_ping()}>Ping</button>
            }
        }
    }"#;

    // Complete payload (`a` + `b`) + `ping` occurrence-only, WITHOUT `send_pair` occurrence -> VIOLATES on `send_pair` occurrence.
    let no_occ_contract = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "s", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/s", "field_path": []}},
            {"id": "pa", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pair", "field_path": ["a"]}},
            {"id": "pb", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pair", "field_path": ["b"]}},
            {"id": "ping_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "ping", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "r1", "from": "s", "allow": ["pa", "pb", "ping_occ"], "label": "allow_only"}
        ]
    }"#;
    let (_, _, _, ev1, _, rep1) =
        capture_and_bound_replay(src, policy_json, no_occ_contract, Profile::Uix1);
    assert_eq!(rep1.status, Status::RuleFailure);
    // `send_pair` occurrence must be forbidden, `ping` payload must be forbidden, `ping` occurrence must NOT be forbidden.
    let p1 = &ev1.restriction_expansions[0].forbidden_probes;
    assert_eq!(p1.len(), 2);

    // Adding explicit `capability_occurrence` for `send_pair` -> PASSES!
    let with_occ_contract = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "s", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/s", "field_path": []}},
            {"id": "pa", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pair", "field_path": ["a"]}},
            {"id": "pb", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pair", "field_path": ["b"]}},
            {"id": "pocc", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "send_pair", "field_path": []}},
            {"id": "ping_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "ping", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "r1", "from": "s", "allow": ["pa", "pb", "pocc", "ping_occ"], "label": "allow_only"}
        ]
    }"#;
    let (_, _, _, ev2, _, rep2) =
        capture_and_bound_replay(src, policy_json, with_occ_contract, Profile::Uix1);
    assert_eq!(rep2.status, Status::Checked);
    // Only `ping`'s `RequestPayload` remains forbidden!
    assert_eq!(ev2.restriction_expansions[0].forbidden_probes.len(), 1);
}

#[test]
fn unresolved_endpoints_and_tampered_expansions_and_metadata_binding_mismatches() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {"out": {"fields": {"v": "text"}}},
        "capabilities": {"send": {"store": "out", "field": "v"}},
        "actors": {"A": {"reads": [], "uses": ["send"]}}
    }"#;
    let src_a = r#"app "BindA" {
        layout workspace;
        data out { v: text = ""; }
        capability send writes out.v;
        actor A {
            uses send;
            state s: text = "";
            action go() { invoke send("fixed"); }
            view {
                <input type="text" input="s" bind:value={s}>
                <button on:click={go()}>Go</button>
            }
        }
    }"#;
    let unresolved_contract = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "s", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/s", "field_path": []}},
            {"id": "missing_sink", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "does_not_exist", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "unres", "from": "s", "allow": ["missing_sink"], "label": "allow_only"}
        ]
    }"#;
    let (_, _, _, unres_ev, _, unres_rep) =
        capture_and_bound_replay(src_a, policy_json, unresolved_contract, Profile::Uix1);
    assert_eq!(unres_rep.status, Status::RuleFailure);
    assert_eq!(unres_rep.restriction_expansions_verified, 0);
    assert!(unres_ev.restriction_expansions.is_empty());

    // Tamper: injecting an expansion for an unresolved restriction must be rejected.
    let mut forged_unres_exp = unres_ev;
    forged_unres_exp
        .restriction_expansions
        .push(ev::RestrictionExpansion {
            id: "unres".into(),
            from: "s".into(),
            allow: vec!["missing_sink".into()],
            forbidden_probes: vec![],
        });
    assert_replay_err(
        &forged_unres_exp,
        "unexpected expansion for unresolved restriction",
    );

    // Now test valid contract + independent metadata binding mismatches!
    let valid_contract = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "s", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/s", "field_path": []}},
            {"id": "send_sink", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "only_send", "from": "s", "allow": ["send_sink"], "label": "allow_only"}
        ]
    }"#;
    let (prog_a, pol_a, contract_a, ev_a, expected_a, rep_a) =
        capture_and_bound_replay(src_a, policy_json, valid_contract, Profile::Uix1);
    assert_eq!(rep_a.status, Status::Checked);

    // 1. Missing program_metadata must fail replay.
    let mut no_meta = ev_a.clone();
    no_meta.program_metadata = None;
    no_meta.program_metadata_sha256 = None;
    assert_replay_err(&no_meta, "missing program metadata");

    // 2. Stale/mismatched program_metadata_sha256 must fail replay.
    let mut bad_meta_sha = ev_a.clone();
    bad_meta_sha.program_metadata_sha256 = Some("0".repeat(64));
    assert_replay_err(&bad_meta_sha, "program metadata digest mismatch");

    // 3. Recomputing internal digest after tampering metadata still fails
    //    `replay_with_expected_inputs` (independent binding!).
    let mut forged_meta = ev_a.clone();
    forged_meta.program_metadata.as_mut().unwrap().capabilities[0].adapter =
        AdapterBinding::NoOutwardEffect {
            adapter: "focus".into(),
        };
    recompute_meta_digest(&mut forged_meta);
    assert_replay_err(
        &forged_meta,
        "store_write capability cannot declare a host adapter",
    );

    // 4. Evidence from Program B submitted against ExpectedProgramInputs of Program A
    //    must fail `replay_with_expected_inputs` (even though Program B's evidence is
    //    100% internally self-consistent!).
    let src_b = src_a.replace(r#"app "BindA""#, r#"app "BindB""#);
    let (_, _, _, ev_b, _, _) =
        capture_and_bound_replay(&src_b, policy_json, valid_contract, Profile::Uix1);
    assert_bound_replay_err(&ev_b, &expected_a, "source file inventory mismatch");

    let mut wrong_ast = ev_a.clone();
    wrong_ast.source_ast_sha256 = "0".repeat(64);
    assert_bound_replay_err(&wrong_ast, &expected_a, "source AST digest mismatch");

    // 5. Evidence with different Profile must fail `replay_with_expected_inputs`.
    let expected_legacy = ExpectedProgramInputs::from_program(
        build_id().to_owned(),
        &prog_a,
        &pol_a,
        Profile::Legacy,
        ContractOptions::new(&contract_a),
    )
    .unwrap();
    assert_bound_replay_err(&ev_a, &expected_legacy, "profile mismatch");

    // 6. Evidence with different Contract must fail `replay_with_expected_inputs`.
    let other_contract = Contract::from_boundary(Some(
        r#"{
            "schema_version": 2,
            "nodes": [
                {"id": "s", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/s", "field_path": []}}
            ],
            "edges": [],
            "restrictions": [
                {"id": "only_send", "from": "s", "allow": [], "label": "allow_only"}
            ]
        }"#,
    ))
    .unwrap();
    let expected_other_contract = ExpectedProgramInputs::from_program(
        build_id().to_owned(),
        &prog_a,
        &pol_a,
        Profile::Uix1,
        ContractOptions::new(&other_contract),
    )
    .unwrap();
    assert_bound_replay_err(&ev_a, &expected_other_contract, "contract digest mismatch");

    // 7. Falsely marking a valid sink in `allow` as unresolved to skip expansion must fail replay.
    let mut forged_unres_node = ev_a.clone();
    for r in &mut forged_unres_node.resolutions {
        if r.id == "send_sink" {
            r.unresolved = Some("unknown_capability".into());
            r.probes.clear();
        }
    }
    for n in &mut forged_unres_node.nodes {
        if n.id == "send_sink" {
            n.unresolved = Some("unknown_capability".into());
            n.used = false;
        }
    }
    forged_unres_node.restriction_expansions.clear();
    assert_replay_err(
        &forged_unres_node,
        "resolved capability or host endpoint falsely marked unresolved",
    );

    // 8. Broadening or narrowing `restriction_expansions[0].allow` must fail replay.
    let mut narrowed_allow = ev_a;
    narrowed_allow.restriction_expansions[0].allow.clear();
    assert_replay_err(&narrowed_allow, "restriction expansion identity mismatch");
}

#[test]
fn forged_host_adapter_classification_in_non_store_op_rejected_by_bound_replay() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {"Ack": {}},
        "operations": {
            "send_api": {"kind": "mutation", "input": "text", "output": {"record": "Ack"}, "binding": "send_api"}
        },
        "providers": {
            "send_api": {"transport": "json", "path": "/api/send"}
        },
        "actors": {
            "A": {"reads": [], "uses": ["send_api"]}
        }
    }"#;
    let src = r#"app "ForgeAdapter" {
        layout workspace;
        record Ack {}
        capability send_api mutation(text) -> Ack;
        actor A {
            uses send_api;
            state s: text = "";
            action post() { let _r = await send_api(s); }
            view {
                <input type="text" input="s" bind:value={s}>
                <button on:click={post()}>Post</button>
            }
        }
    }"#;
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "s", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/s", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "deny_all", "from": "s", "allow": [], "label": "allow_only"}
        ]
    }"#;
    let (_, _, _, fail_ev, expected, rep) =
        capture_and_bound_replay(src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(rep.status, Status::RuleFailure);

    // Attacker forges BOTH `capabilities` AND `program_metadata` (recomputing internal
    // digest!) to claim `send_api` is a `NoOutwardEffect` (`focus`) host adapter, drops
    // the probe, and claims `Checked`.
    let mut forged = fail_ev;
    for c in &mut forged.capabilities {
        if c.capability == "send_api" {
            c.effect = CapabilityEffect::NoOutwardEffect {
                adapter: "focus".into(),
            };
        }
    }
    for c in &mut forged.program_metadata.as_mut().unwrap().capabilities {
        if c.name == "send_api" {
            c.adapter = AdapterBinding::NoOutwardEffect {
                adapter: "focus".into(),
            };
        }
    }
    recompute_meta_digest(&mut forged);
    sync_first_expansion_and_queries(&mut forged, vec![]);
    for run in &mut forged.runs {
        for q in &mut run.queries {
            q.witness = None;
        }
    }
    forged.rules[0].status = "passed".into();
    forged.rules[0].dependency = None;
    forged.status = Status::Checked;
    forged.diagnostic = None;

    // Independently bound replay MUST catch this forged metadata immediately!
    assert_bound_replay_err(
        &forged,
        &expected,
        "program metadata mismatch against expected inputs",
    );
}

#[test]
fn differential_matrix_production_compiler_matches_independent_reference_expander() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {
            "vault": {"fields": {"v": "text"}}
        },
        "capabilities": {
            "save_vault": {"store": "vault", "field": "v"}
        },
        "unions": {
            "Mode": {"Fast": "text", "Slow": {"record": "Inner"}, "Off": null}
        },
        "records": {
            "Empty": {},
            "Opened": {},
            "Inner": {"x": "text", "y": "text"},
            "Row": {"k": "text", "v": "text"},
            "Packet": {
                "inner": {"record": "Inner"},
                "opt": {"option": {"record": "Inner"}},
                "mode": {"record": "Mode"},
                "rows": {"list": {"record": "Row"}}
            },
            "Watch": {"enabled": "bool", "threshold": "number"},
            "Visible": {"visible": "bool"},
            "GuardInput": {"dirty": "bool", "answer": "number", "allow": "bool"},
            "GuardEvent": {"id": "number"}
        },
        "operations": {
            "send_pkt": {"kind": "mutation", "input": {"record": "Packet"}, "output": {"record": "Empty"}, "binding": "send_pkt"},
            "open_doc": {"kind": "mutation", "input": "text", "output": {"record": "Opened"}, "binding": "open_doc"},
            "open_help": {"kind": "mutation", "input": "text", "output": {"record": "Opened"}, "binding": "open_help"},
            "watch_vis": {"kind": "view", "input": {"record": "Watch"}, "output": {"record": "Visible"}, "binding": "watch_vis"},
            "leave_guard": {"kind": "view", "input": {"record": "GuardInput"}, "output": {"record": "GuardEvent"}, "binding": "leave_guard"}
        },
        "providers": {
            "send_pkt": {"transport": "json", "path": "/api/pkt"},
            "open_doc": {"transport": "host", "adapter": "external_open", "configuration": {"hosts": ["doc.test"]}},
            "open_help": {"transport": "host", "adapter": "external_open", "configuration": {"hosts": ["help.test"]}},
            "watch_vis": {"transport": "host", "adapter": "visibility"},
            "leave_guard": {"transport": "host", "adapter": "navigation_guard"}
        },
        "actors": {
            "One": {"reads": ["vault"], "uses": ["save_vault", "send_pkt", "open_doc", "open_help", "watch_vis", "leave_guard"]},
            "Two": {"reads": ["vault"], "uses": ["send_pkt", "open_help"]}
        }
    }"#;
    let src = r#"app "DifferentialMatrix" {
        layout workspace;
        union Mode { Fast(text); Slow(Inner); Off; }
        record Empty {}
        record Opened {}
        record Inner { x: text; y: text; }
        record Row { k: text; v: text; }
        record Packet {
            inner: Inner;
            opt: option<Inner>;
            mode: Mode;
            rows: list<Row>;
        }
        record Watch { enabled: bool; threshold: number; }
        record Visible { visible: bool; }
        record GuardInput { dirty: bool; answer: number; allow: bool; }
        record GuardEvent { id: number; }
        data vault { v: text = ""; }
        capability save_vault writes vault.v;
        capability send_pkt mutation(Packet) -> Empty;
        capability open_doc mutation(text) -> Opened;
        capability open_help mutation(text) -> Opened;
        capability watch_vis view(Watch) -> Visible;
        capability leave_guard view(GuardInput) -> GuardEvent;
        actor One {
            reads vault;
            uses save_vault, send_pkt, open_doc, open_help, watch_vis, leave_guard;
            state a: text = "";
            state b: text = "";
            state vis: bool = false;
            state asked: number = 0;
            action on_vis(e: Visible) { set vis = e.visible; }
            action on_guard(e: GuardEvent) { set asked = e.id; }
            action run_all() {
                invoke save_vault("c");
                let _p = await send_pkt(Packet {
                    inner: Inner { x: a, y: "c" },
                    opt: Inner { x: "c", y: "c" },
                    mode: Mode::Fast("c"),
                    rows: [Row { k: "c", v: "c" }]
                });
                let _d = await open_doc("https://doc.test");
                let _h = await open_help("https://help.test");
            }
            view {
                <input type="text" input="a" bind:value={a}>
                <input type="text" input="b" bind:value={b}>
                <a external:open_doc={"https://doc.test"}>Link</a>
                <host capability="watch_vis" value={Watch { enabled: true, threshold: 0 }} on:event={on_vis(event)}></host>
                <host capability="leave_guard" value={GuardInput { dirty: false, answer: 0, allow: true }} on:event={on_guard(event)}></host>
                <button on:click={run_all()}>Run</button>
            }
        }
        actor Two {
            reads vault;
            uses send_pkt, open_help;
            action run_two() {
                let _p = await send_pkt(Packet {
                    inner: Inner { x: "c", y: "c" },
                    opt: null,
                    mode: Mode::Off(),
                    rows: []
                });
                let _h = await open_help("https://help.test");
            }
            view {
                <button on:click={run_two()}>RunTwo</button>
            }
        }
    }"#;

    let nodes = r#"[
        {"id": "src_a", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:One/a", "field_path": []}},
        {"id": "src_b", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:One/b", "field_path": []}},
        {"id": "s_vault", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "save_vault", "field_path": []}},
        {"id": "s_pkt_whole", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pkt", "field_path": []}},
        {"id": "s_pkt_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "send_pkt", "field_path": []}},
        {"id": "s_pkt_inner_x", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pkt", "field_path": ["inner", "x"]}},
        {"id": "s_pkt_inner_y", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pkt", "field_path": ["inner", "y"]}},
        {"id": "s_pkt_opt_some_x", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pkt", "field_path": ["opt", {"variant": "some"}, "x"]}},
        {"id": "s_pkt_mode_fast", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pkt", "field_path": ["mode", {"variant": "Fast"}]}},
        {"id": "s_pkt_mode_slow_x", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pkt", "field_path": ["mode", {"variant": "Slow"}, "x"]}},
        {"id": "s_pkt_mode_off", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pkt", "field_path": ["mode", {"variant": "Off"}]}},
        {"id": "s_pkt_rows_k", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pkt", "field_path": ["rows", {"each": true}, "k"]}},
        {"id": "s_pkt_rows_each", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_pkt", "field_path": ["rows", {"each": true}]}},
        {"id": "s_doc", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "open_doc", "field_path": []}},
        {"id": "s_doc_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "open_doc", "field_path": []}},
        {"id": "s_help", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "open_help", "field_path": []}},
        {"id": "s_guard", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "leave_guard", "field_path": []}},
        {"id": "s_guard_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "leave_guard", "field_path": []}},
        {"id": "s_vis", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "watch_vis", "field_path": []}},
        {"id": "e_ext", "kind": "sink", "endpoint": {"kind": "host_effect", "effect": "external_open", "field_path": []}},
        {"id": "e_clip", "kind": "sink", "endpoint": {"kind": "host_effect", "effect": "clipboard_write", "field_path": []}}
    ]"#;

    let cases: &[(&str, &str)] = &[
        ("empty", r#"[]"#),
        ("vault_only", r#"["s_vault"]"#),
        ("pkt_whole", r#"["s_pkt_whole"]"#),
        ("pkt_occ_only", r#"["s_pkt_occ"]"#),
        ("pkt_nested_field", r#"["s_pkt_inner_x"]"#),
        (
            "pkt_both_inner_fields_no_occ",
            r#"["s_pkt_inner_x", "s_pkt_inner_y"]"#,
        ),
        (
            "pkt_both_inner_fields_with_occ",
            r#"["s_pkt_inner_x", "s_pkt_inner_y", "s_pkt_occ"]"#,
        ),
        ("pkt_option_nested", r#"["s_pkt_opt_some_x"]"#),
        (
            "pkt_union_partial",
            r#"["s_pkt_mode_fast", "s_pkt_mode_slow_x"]"#,
        ),
        (
            "pkt_union_all_variants_with_tag_guard",
            r#"["s_pkt_mode_fast", "s_pkt_mode_slow_x", "s_pkt_mode_off"]"#,
        ),
        ("pkt_list_field", r#"["s_pkt_rows_k"]"#),
        ("pkt_list_each", r#"["s_pkt_rows_each"]"#),
        (
            "pkt_combined_structured",
            r#"["s_pkt_inner_x", "s_pkt_opt_some_x", "s_pkt_mode_fast", "s_pkt_rows_k", "s_pkt_occ"]"#,
        ),
        ("selectable_single_cap", r#"["s_doc"]"#),
        ("selectable_cap_occ", r#"["s_doc_occ"]"#),
        ("selectable_both_caps", r#"["s_doc", "s_help"]"#),
        ("selectable_host_effect", r#"["e_ext"]"#),
        ("selectable_cap_plus_host_effect", r#"["s_doc", "e_ext"]"#),
        ("outside_contract_whole", r#"["s_guard"]"#),
        ("outside_contract_occ", r#"["s_guard_occ"]"#),
        ("no_outward_adapter_listed", r#"["s_vis"]"#),
        (
            "all_outward_allowed",
            r#"["s_vault", "s_pkt_whole", "e_ext", "s_guard", "e_clip"]"#,
        ),
    ];

    for (label, allow_json) in cases {
        let contract_json = format!(
            r#"{{
                "schema_version": 2,
                "nodes": {nodes},
                "allow_lists": [{{"id": "list_{label}", "allow": {allow_json}}}],
                "edges": [],
                "restrictions": [
                    {{"id": "r_{label}", "from": ["src_a", "src_b"], "allow_ref": "list_{label}", "label": "allow_only"}}
                ]
            }}"#
        );
        let (program, policy, contract, ev, _, rep) =
            capture_and_bound_replay(src, policy_json, &contract_json, Profile::Uix1);
        assert_eq!(
            rep.restriction_expansions_verified, 2,
            "case `{label}` must verify both grouped sources"
        );
        // Independently extract metadata directly from source+policy and run
        // the standalone reference expander; assert exact probe-vector equality
        // against production compiler's recorded expansion!
        let indep_meta =
            program_metadata_from_source(&program, &policy, Profile::Uix1, true, &contract)
                .unwrap_or_else(|err| panic!("case `{label}` metadata extraction failed: {err}"));
        assert_eq!(
            ev.program_metadata.as_ref(),
            Some(&indep_meta),
            "case `{label}`: captured metadata must equal source-derived metadata"
        );
        for exp in &ev.restriction_expansions {
            let ref_probes =
                expand_allow_only_reference(&contract, &indep_meta, &ev.places, &exp.allow)
                    .unwrap_or_else(|err| {
                        panic!("case `{label}` reference expansion failed: {err}")
                    });
            let actual_set: BTreeSet<&Probe> = exp.forbidden_probes.iter().collect();
            let ref_set: BTreeSet<&Probe> = ref_probes.iter().collect();
            assert_eq!(
                actual_set.len(),
                exp.forbidden_probes.len(),
                "case `{label}` (from={}): production produced duplicate probes",
                exp.from
            );
            assert_eq!(
                ref_set.len(),
                ref_probes.len(),
                "case `{label}` (from={}): reference produced duplicate probes",
                exp.from
            );
            assert_eq!(
                actual_set, ref_set,
                "case `{label}` (from={}): production and independent reference expansion diverged",
                exp.from
            );
        }
    }
}

#[test]
fn tamper_omitted_request_occurrence_direct_effect_and_single_list_edge_rejected() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "Empty": {},
            "Opened": {},
            "Row": {"allowed": "text", "hidden": "text"},
            "MultiListPayload": {
                "items": {"list": {"record": "Row"}},
                "tags": {"list": "text"},
                "other": "text"
            }
        },
        "operations": {
            "submit": {
                "kind": "mutation",
                "input": {"record": "MultiListPayload"},
                "output": {"record": "Empty"},
                "binding": "submit"
            },
            "open_doc": {
                "kind": "mutation",
                "input": "text",
                "output": {"record": "Opened"},
                "binding": "open_doc"
            }
        },
        "providers": {
            "submit": {"transport": "json", "path": "/api/submit"},
            "open_doc": {"transport": "host", "adapter": "external_open", "configuration": {"hosts": ["doc.test"]}}
        },
        "actors": {
            "A": {"reads": [], "uses": ["submit", "open_doc"]}
        }
    }"#;
    let src = r#"app "TamperUniverse" {
        layout workspace;
        record Empty {}
        record Opened {}
        record Row { allowed: text; hidden: text; }
        record MultiListPayload {
            items: list<Row>;
            tags: list<text>;
            other: text;
        }
        capability submit mutation(MultiListPayload) -> Empty;
        capability open_doc mutation(text) -> Opened;
        actor A {
            uses submit, open_doc;
            state secret: text = "";
            action send_safe() {
                let _r = await submit(MultiListPayload {
                    items: [Row { allowed: secret, hidden: "c" }],
                    tags: [secret],
                    other: "c"
                });
            }
            action open_link() {
                let _o = await open_doc("https://doc.test");
            }
            view {
                <input type="text" input="secret" bind:value={secret}>
                <a external:open_doc={"https://doc.test"}>Doc</a>
                <button on:click={send_safe()}>Send</button>
                <button on:click={open_link()}>Open</button>
            }
        }
    }"#;
    // Allow `items.each.allowed`, `tags.each`, and `open_doc` (so `RequestOccurrence(submit)`,
    // `DirectEffect(external_open)`, and BOTH `items` & `tags` list projection edges are required).
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "secret", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/secret", "field_path": []}},
            {"id": "s_items_allowed", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit", "field_path": ["items", {"each": true}, "allowed"]}},
            {"id": "s_tags_each", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit", "field_path": ["tags", {"each": true}]}},
            {"id": "s_doc", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "open_doc", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "confine", "from": "secret", "allow": ["s_items_allowed", "s_tags_each", "s_doc"], "label": "allow_only"}
        ]
    }"#;

    let (_, _, _, ev, expected, rep) =
        capture_and_bound_replay(src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(rep.status, Status::Checked);
    assert_eq!(rep.restriction_expansions_verified, 1);

    let occ_node = ev
        .places
        .iter()
        .find(|p| matches!(&p.location, Location::RequestOccurrence { actor, capability } if actor == "A" && capability == "submit"))
        .expect("RequestOccurrence place")
        .node;
    let direct_node = ev
        .places
        .iter()
        .find(|p| matches!(&p.location, Location::DirectEffect { effect } if effect == "external_open"))
        .expect("DirectEffect place")
        .node;
    let payload_node = ev
        .places
        .iter()
        .find(|p| matches!(&p.location, Location::RequestPayload { actor, capability } if actor == "A" && capability == "submit"))
        .expect("RequestPayload place")
        .node;
    let list_node = ev
        .places
        .iter()
        .find(|p| matches!(&p.location, Location::RequestListStructure { actor, capability } if actor == "A" && capability == "submit"))
        .expect("RequestListStructure place")
        .node;

    // Tamper (a): omit `RequestOccurrence` place together with its probes.
    let mut omit_occ = ev.clone();
    for p in &mut omit_occ.places {
        if p.node == occ_node {
            p.location = Location::Temp { index: 999_901 };
        }
    }
    let probes_without_occ: Vec<Probe> = omit_occ.restriction_expansions[0]
        .forbidden_probes
        .iter()
        .filter(|p| p.node != occ_node)
        .cloned()
        .collect();
    sync_first_expansion_and_queries(&mut omit_occ, probes_without_occ);
    assert_replay_err(
        &omit_occ,
        "request_occurrence places do not match expected outward-sink universe",
    );
    // Even if attacker also tampers metadata `has_occurrence = false` + recomputes digest,
    // bound replay MUST still reject.
    for req in &mut omit_occ
        .program_metadata
        .as_mut()
        .unwrap()
        .expected_requests
    {
        if req.actor == "A" && req.capability == "submit" {
            req.has_occurrence = false;
        }
    }
    recompute_meta_digest(&mut omit_occ);
    assert_bound_replay_err(
        &omit_occ,
        &expected,
        "program metadata mismatch against expected inputs",
    );

    // Tamper (b): omit `DirectEffect` place together with its probes.
    let mut omit_direct = ev.clone();
    for p in &mut omit_direct.places {
        if p.node == direct_node {
            p.location = Location::Temp { index: 999_902 };
        }
    }
    let probes_without_direct: Vec<Probe> = omit_direct.restriction_expansions[0]
        .forbidden_probes
        .iter()
        .filter(|p| p.node != direct_node)
        .cloned()
        .collect();
    sync_first_expansion_and_queries(&mut omit_direct, probes_without_direct);
    assert_replay_err(
        &omit_direct,
        "direct_effect places do not match expected outward-sink universe",
    );
    omit_direct
        .program_metadata
        .as_mut()
        .unwrap()
        .expected_direct_effects
        .retain(|eff| eff != "external_open");
    recompute_meta_digest(&mut omit_direct);
    assert_bound_replay_err(
        &omit_direct,
        &expected,
        "program metadata mismatch against expected inputs",
    );

    // Tamper (c): omit ONE required list-structure projection edge (`tags`) while
    // leaving the other (`items`) intact.
    let mut omit_one_list_edge = ev.clone();
    let tags_steps = vec![
        wodget::flow_contract::kernel::Step::Select(Seg::Field("tags".into())),
        wodget::flow_contract::kernel::Step::Whole,
        wodget::flow_contract::kernel::Step::Wrap(Seg::Field("tags".into())),
    ];
    let graph = omit_one_list_edge.graph.as_mut().unwrap();
    let before_edges = graph.edges.len();
    graph.edges.retain(|edge| {
        !(edge.from == payload_node && edge.to == list_node && edge.steps == tags_steps)
    });
    assert_eq!(
        graph.edges.len(),
        before_edges - 1,
        "expected exactly one `tags` projection edge to remove"
    );
    // Confirm the `items` projection edge is still intact.
    assert!(
        graph.edges.iter().any(|edge| {
            edge.from == payload_node
                && edge.to == list_node
                && edge.steps
                    == vec![
                        wodget::flow_contract::kernel::Step::Select(Seg::Field("items".into())),
                        wodget::flow_contract::kernel::Step::Whole,
                        wodget::flow_contract::kernel::Step::Wrap(Seg::Field("items".into())),
                    ]
        }),
        "expected `items` projection edge to remain intact"
    );
    assert_replay_err(
        &omit_one_list_edge,
        "request payload missing exact list-structure projection edge",
    );
}

#[test]
fn evidence_budget_exhaustion_fails_capture_without_affecting_compiler_verdict() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {"vault": {"fields": {"v": "text"}}},
        "capabilities": {"save_vault": {"store": "vault", "field": "v"}},
        "actors": {"A": {"reads": [], "uses": ["save_vault"]}}
    }"#;
    let src = r#"app "TightEv" {
        layout workspace;
        data vault { v: text = ""; }
        capability save_vault writes vault.v;
        actor A {
            uses save_vault;
            state s1: text = "";
            state s2: text = "";
            action save() { invoke save_vault(s1); invoke save_vault(s2); }
            view {
                <input type="text" input="s1" bind:value={s1}>
                <input type="text" input="s2" bind:value={s2}>
                <button on:click={save()}>Save</button>
            }
        }
    }"#;
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "s1", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/s1", "field_path": []}},
            {"id": "s2", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/s2", "field_path": []}},
            {"id": "vault", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "save_vault", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "confine", "from": ["s1", "s2"], "allow": ["vault"], "label": "allow_only"}
        ]
    }"#;
    let prog = parser::parse(src).unwrap();
    let pol: Policy = serde_json::from_str(policy_json).unwrap();
    let contract = Contract::from_boundary(Some(contract_json)).unwrap();
    let mut limits = wodget::limits::CompilerLimits::default();
    limits.set("flow_evidence_bytes", 1024u64).unwrap();
    limits.run(|| {
        let capture = Capture::new(build_id().to_owned());
        let checked = check::check_profile_with_evidence(
            &prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&contract),
            &capture,
        )
        .expect("tiny evidence budget must not change compiler decision");
        assert_eq!(
            checked.flow_contract().status,
            Some(wodget::flow_contract::ContractStatus::Checked)
        );
        assert!(
            capture.snapshot().is_err(),
            "over-budget evidence capture must fail cleanly"
        );
    });
}

#[test]
fn tamper_coordinated_payload_occurrence_substitution_on_scalar_request_rejected_by_bound_replay() {
    // Scalar request (`store_write` of `text`): both `RequestPayload` and
    // `RequestOccurrence` have empty-step edges directly to `Request`.
    // Allowing only `capability_occurrence(send)` forbids `RequestPayload`.
    // A coordinated attack that swaps `RequestPayload` and `RequestOccurrence`
    // node IDs in `places` AND updates every `Probe` and `RestrictionExpansion`
    // (and `Resolution` / `Run` queries) consistently MUST be rejected by
    // independently bound replay (`replay_with_expected_inputs`).
    let policy_json = r#"{
        "schema_version": 3,
        "data": {"out": {"fields": {"v": "text"}}},
        "capabilities": {"send": {"store": "out", "field": "v"}},
        "actors": {"A": {"reads": [], "uses": ["send"]}}
    }"#;
    let src = r#"app "ScalarSwap" {
        layout workspace;
        data out { v: text = ""; }
        capability send writes out.v;
        actor A {
            uses send;
            state secret: text = "";
            action fire() {
                if (secret != "") { invoke send("fixed"); }
            }
            view {
                <input type="text" input="secret" bind:value={secret}>
                <button on:click={fire()}>Fire</button>
            }
        }
    }"#;
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "secret", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/secret", "field_path": []}},
            {"id": "send_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "send", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "occ_only", "from": "secret", "allow": ["send_occ"], "label": "allow_only"}
        ]
    }"#;

    let (_, _, _, ev, expected, rep) =
        capture_and_bound_replay(src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(rep.status, Status::Checked);
    assert_eq!(rep.restriction_expansions_verified, 1);

    let payload_node = ev
        .places
        .iter()
        .find(|p| {
            matches!(
                &p.location,
                Location::RequestPayload { actor, capability } if actor == "A" && capability == "send"
            )
        })
        .expect("RequestPayload place")
        .node;
    let occ_node = ev
        .places
        .iter()
        .find(|p| {
            matches!(
                &p.location,
                Location::RequestOccurrence { actor, capability } if actor == "A" && capability == "send"
            )
        })
        .expect("RequestOccurrence place")
        .node;
    assert_ne!(payload_node, occ_node);

    // Attack 1: Swap `RequestPayload` and `RequestOccurrence` node IDs in `places`
    // AND consistently rewrite every `Probe` in `resolutions`, `restriction_expansions`,
    // and `runs` (and `runs[*].roots`) referencing them.
    let swap_id = |node: usize| -> usize {
        if node == payload_node {
            occ_node
        } else if node == occ_node {
            payload_node
        } else {
            node
        }
    };
    let mut swapped_places = ev.clone();
    for p in &mut swapped_places.places {
        if p.node == payload_node {
            p.node = occ_node;
        } else if p.node == occ_node {
            p.node = payload_node;
        }
    }
    for res in &mut swapped_places.resolutions {
        for probe in &mut res.probes {
            probe.node = swap_id(probe.node);
        }
    }
    for exp in &mut swapped_places.restriction_expansions {
        for probe in &mut exp.forbidden_probes {
            probe.node = swap_id(probe.node);
        }
    }
    for run in &mut swapped_places.runs {
        for root in &mut run.roots {
            *root = swap_id(*root);
        }
        for q in &mut run.queries {
            for probe in &mut q.probes {
                probe.node = swap_id(probe.node);
            }
            if let Some(w) = &mut q.witness {
                w.node = swap_id(w.node);
            }
        }
    }
    assert_bound_replay_err(
        &swapped_places,
        &expected,
        "canonical outward sink/source place node binding mismatch",
    );

    // Attack 2: Keep `places` untouched, but swap incoming transfer edges between
    // `RequestPayload` and `RequestOccurrence` in `graph` and `numeric_graph`.
    let mut swapped_edges = ev;
    for edge in &mut swapped_edges.graph.as_mut().unwrap().edges {
        if edge.to == payload_node {
            edge.to = occ_node;
        } else if edge.to == occ_node {
            edge.to = payload_node;
        }
    }
    for edge in &mut swapped_edges.numeric_graph.as_mut().unwrap().edges {
        if edge.to == payload_node {
            edge.to = occ_node;
        } else if edge.to == occ_node {
            edge.to = payload_node;
        }
    }
    assert_bound_replay_err(
        &swapped_edges,
        &expected,
        "outward sink/source transfer edge binding mismatch",
    );
}

#[test]
fn tamper_omitted_inbound_port_place_or_request_to_port_edge_rejected() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {"out": {"fields": {"v": "text"}}},
        "capabilities": {"save_out": {"store": "out", "field": "v"}},
        "records": {"Req": {}, "Secret": {"token": "text"}},
        "operations": {
            "fetch_secret": {
                "kind": "query",
                "input": {"record": "Req"},
                "output": {"record": "Secret"},
                "binding": "fetch_secret"
            }
        },
        "providers": {
            "fetch_secret": {"transport": "json", "path": "/api/secret"}
        },
        "actors": {
            "A": {"reads": [], "uses": ["fetch_secret", "save_out"]}
        }
    }"#;
    let src = r#"app "InboundPortTamper" {
        layout workspace;
        record Req {}
        record Secret { token: text; }
        data out { v: text = ""; }
        capability fetch_secret query(Req) -> Secret;
        capability save_out writes out.v;
        actor A {
            uses fetch_secret, save_out;
            resource sec: Secret = fetch_secret(Req {});
            action post_fixed() { invoke save_out("ok"); }
            view {
                <p>{if has_value(sec.data) then "loaded" else "loading"}</p>
                <button on:click={post_fixed()}>Post</button>
            }
        }
    }"#;
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "tok", "kind": "source", "endpoint": {"kind": "capability_result", "capability": "fetch_secret", "field_path": ["token"]}},
            {"id": "sink", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "save_out", "field_path": []}}
        ],
        "edges": [
            {"id": "no_leak", "from": "tok", "to": "sink", "label": "forbid"}
        ],
        "restrictions": []
    }"#;

    let (_, _, _, ev, expected, rep) =
        capture_and_bound_replay(src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(rep.status, Status::Checked);

    let req_node = ev
        .places
        .iter()
        .find(|p| {
            matches!(
                &p.location,
                Location::Request { actor, capability } if actor == "A" && capability == "fetch_secret"
            )
        })
        .expect("Request place")
        .node;
    let result_port_node = ev
        .places
        .iter()
        .find(|p| {
            matches!(
                &p.location,
                Location::Port { actor, capability, port }
                    if actor == "A" && capability == "fetch_secret" && port == "result"
            )
        })
        .expect("result Port place")
        .node;

    // Tamper 1: Omit the required inbound `Location::Port` (`result`) place and
    // clear its corresponding source seed from `resolutions` and `runs`.
    let mut omitted_port = ev.clone();
    for p in &mut omitted_port.places {
        if p.node == result_port_node {
            p.location = Location::Temp { index: 999_911 };
        }
    }
    for res in &mut omitted_port.resolutions {
        res.seeds.retain(|s| s.node != result_port_node);
    }
    for run in &mut omitted_port.runs {
        run.seeds.retain(|s| s.node != result_port_node);
        run.numeric_seeds.retain(|s| s.node != result_port_node);
    }
    assert_replay_err(
        &omitted_port,
        "port places do not match expected capability source universe",
    );

    // Even if attacker also strips `"result"` from `expected_requests[*].inbound_ports`
    // and recomputes `program_metadata_sha256`, standalone AND bound replay reject it.
    for req in &mut omitted_port
        .program_metadata
        .as_mut()
        .unwrap()
        .expected_requests
    {
        if req.actor == "A" && req.capability == "fetch_secret" {
            req.inbound_ports.retain(|p| p != "result");
        }
    }
    recompute_meta_digest(&mut omitted_port);
    assert_replay_err(
        &omitted_port,
        "expected_requests inbound_ports contradicts capability operation kind",
    );
    assert_bound_replay_err(
        &omitted_port,
        &expected,
        "expected_requests inbound_ports contradicts capability operation kind",
    );

    // Tamper 2: Drop the `Request -> Port` (`Step::Flatten`) transfer edge.
    let mut dropped_port_edge = ev;
    let graph = dropped_port_edge.graph.as_mut().unwrap();
    let before = graph.edges.len();
    graph.edges.retain(|edge| {
        !(edge.from == req_node
            && edge.to == result_port_node
            && edge.steps == vec![wodget::flow_contract::kernel::Step::Flatten])
    });
    assert_eq!(graph.edges.len(), before - 1);
    assert_replay_err(
        &dropped_port_edge,
        "port place missing request-to-port transfer edge",
    );
}

#[test]
fn replay_enforces_aggregate_work_budget_across_metadata_structure_and_expansion() {
    let policy_json = r#"{
        "schema_version": 3,
        "data": {"vault": {"fields": {"a": "text"}}},
        "capabilities": {"save_a": {"store": "vault", "field": "a"}},
        "records": {
            "Row": {"safe": "text", "hidden": "text"},
            "Batch": {"rows": {"list": {"record": "Row"}}},
            "Empty": {}
        },
        "operations": {
            "send_batch": {
                "kind": "mutation",
                "input": {"record": "Batch"},
                "output": {"record": "Empty"},
                "binding": "send_batch"
            }
        },
        "providers": {
            "send_batch": {"transport": "json", "path": "/api/batch"}
        },
        "actors": {
            "Alpha": {"reads": [], "uses": ["save_a", "send_batch"]},
            "Beta": {"reads": [], "uses": ["send_batch"]}
        }
    }"#;
    let src = r#"app "ReplayBudget" {
        layout workspace;
        record Row { safe: text; hidden: text; }
        record Batch { rows: list<Row>; }
        record Empty {}
        data vault { a: text = ""; }
        capability save_a writes vault.a;
        capability send_batch mutation(Batch) -> Empty;
        actor Alpha {
            uses save_a, send_batch;
            state s1: text = "";
            state s2: text = "";
            state s3: text = "";
            action send_all() {
                invoke save_a(s1);
                let _r = await send_batch(Batch { rows: [Row { safe: s2, hidden: "c" }] });
            }
            view {
                <input type="text" input="s1" bind:value={s1}>
                <input type="text" input="s2" bind:value={s2}>
                <input type="text" input="s3" bind:value={s3}>
                <button on:click={send_all()}>Go</button>
            }
        }
        actor Beta {
            uses send_batch;
            action send_const() {
                let _r = await send_batch(Batch { rows: [Row { safe: "ok", hidden: "c" }] });
            }
            view {
                <button on:click={send_const()}>Beta</button>
            }
        }
    }"#;
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "s1", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Alpha/s1", "field_path": []}},
            {"id": "s2", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Alpha/s2", "field_path": []}},
            {"id": "s3", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Alpha/s3", "field_path": []}},
            {"id": "k_save", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "save_a", "field_path": []}},
            {"id": "k_rows_safe", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_batch", "field_path": ["rows", {"each": true}, "safe"]}}
        ],
        "allow_lists": [
            {"id": "shared", "allow": ["k_save", "k_rows_safe"]}
        ],
        "edges": [],
        "restrictions": [
            {"id": "grouped_rule", "from": ["s1", "s2", "s3"], "allow_ref": "shared", "label": "allow_only"}
        ]
    }"#;

    let (_, _, _, ev, expected, rep) =
        capture_and_bound_replay(src, policy_json, contract_json, Profile::Uix1);
    assert_eq!(rep.status, Status::Checked);
    assert_eq!(rep.restriction_expansions_verified, 3);
    let bytes = ev::encode(&ev).expect("encode evidence");

    // Exhausting `flow_replay_total_work` must fail closed before/during metadata
    // validation, structural validation, and reference expansion.
    let mut tiny = wodget::limits::CompilerLimits::default();
    tiny.set("flow_replay_total_work", 10u64).unwrap();
    tiny.run(|| {
        let err = ev::replay(&bytes, build_id())
            .expect_err("tiny replay work budget must reject standalone replay");
        assert!(
            err.contains("aggregate replay work exhausted"),
            "unexpected error: {err}"
        );
        let bound_err = ev::replay_with_expected_inputs(&bytes, &expected)
            .expect_err("tiny replay work budget must reject bound replay");
        assert!(
            bound_err.contains("aggregate replay work exhausted"),
            "unexpected error: {bound_err}"
        );
    });
}
