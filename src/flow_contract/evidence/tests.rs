use super::*;
use crate::flow_contract::{Contract, kernel, verified_bridge};

fn inputs() -> (ast::Program, check::Policy, Contract) {
    let program = crate::parser::parse(
        r#"app "Bounded capture" {layout workspace;
data out{value:text="";} capability send writes out.value;
actor A{uses send;state x:text="";action post(){invoke send("fixed");}
view{<input type="text" input="source" bind:value={x}><button on:click={post()}>Send</button>}}}"#,
    )
    .unwrap();
    let policy=serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"value":"text"}}},"capabilities":{"send":{"store":"out","field":"value"}},"actors":{"A":{"reads":[],"uses":["send"]}}}"#).unwrap();
    let contract=Contract::from_boundary(Some(r#"{"schema_version":1,"nodes":[{"id":"a","kind":"source","endpoint":{"kind":"user_input","input":"actor:A/source","field_path":[]}},{"id":"b","kind":"sink","endpoint":{"kind":"capability_argument","capability":"send","field_path":[]}}],"edges":[{"id":"forbid","from":"a","to":"b","label":"forbid"}]}"#)).unwrap();
    (program, policy, contract)
}

#[test]
fn parallel_edge_lookup_tables_exhaust_capture_before_any_run_is_retained() {
    let (program, policy, contract) = inputs();
    let capture = Capture::new("a".repeat(64));
    let _observation = capture.begin(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
    );
    let before = capture.retained.get();
    capture.limit.set(before + 4096);
    let graph = kernel::Graph {
        nodes: 2,
        edges: (0..2048)
            .map(|_| kernel::Edge {
                from: 0,
                to: 1,
                steps: vec![],
                site: 0,
            })
            .collect(),
    };
    let seeds = vec![kernel::Seed {
        node: 0,
        path: vec![],
    }];
    let (solution, _) = kernel::solve_within(
        &graph,
        &kernel::Index::new(&graph).unwrap(),
        &seeds,
        &[true, true],
        10_000,
    )
    .unwrap();
    assert_eq!(solution.facts.iter().map(|row| row.len()).sum::<usize>(), 2);
    let verified =
        verified_bridge::certify(&graph, &[1], &seeds, &[true, true], &solution).unwrap();
    assert!(
        verified
            .capture(&capture, &[1], &seeds, &solution)
            .is_none()
    );
    assert!(capture.failed.get());
    assert_eq!(
        capture.retained.get(),
        before,
        "failed reservation is atomic"
    );
    let data = capture.data.borrow();
    assert!(data.as_ref().unwrap().runs.is_empty());
    assert!(data.as_ref().unwrap().numeric_graph.is_none());
}

#[test]
fn capture_budget_exhaustion_does_not_change_compiler_admission() {
    let (program, policy, contract) = inputs();
    let normal = check::check_profile_with_contract(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
    )
    .unwrap();
    let capture = Capture::new("a".repeat(64));
    capture.limit.set(4096);
    let observed = check::check_profile_with_evidence(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
        &capture,
    )
    .unwrap();
    assert_eq!(observed.flow_contract(), normal.flow_contract());
    assert_eq!(
        crate::web::emit(&observed).files,
        crate::web::emit(&normal).files
    );
    assert!(capture.failed.get());
    assert!(capture.snapshot().is_err());
}

#[test]
fn reentrant_and_abandoned_recorders_cannot_export_an_observation() {
    let (program, policy, contract) = inputs();
    let capture = Capture::new("a".repeat(64));
    let outer = capture.begin(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
    );
    let inner = capture.begin(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
    );
    drop(inner);
    assert!(capture.active.get());
    drop(outer);
    assert!(!capture.active.get());
    assert!(capture.snapshot().is_err());
    check::check_profile_with_evidence(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
        &capture,
    )
    .unwrap();
    assert_eq!(capture.snapshot().unwrap().status, Status::Checked);
}

#[test]
fn replay_rejects_missing_or_stripped_sink_roots_and_duplicate_symbols() {
    let (program, policy, contract) = inputs();
    let build_id = "a".repeat(64);
    let capture = Capture::new(build_id.clone());
    check::check_profile_with_evidence(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
        &capture,
    )
    .unwrap();
    let base = capture.snapshot().unwrap();
    assert_eq!(base.status, Status::Checked);
    let valid = replay(&encode(&base).unwrap(), &build_id).unwrap();
    assert_eq!(valid.status, Status::Checked);
    assert!(valid.certificates > 0);
    assert!(valid.negative_queries > 0);

    // Stripping every root from a passing evidence artifact must fail closed.
    let mut stripped = base.clone();
    assert!(!stripped.runs.is_empty());
    for run in &mut stripped.runs {
        run.roots.clear();
    }
    let err = replay(&encode(&stripped).unwrap(), &build_id)
        .expect_err("passing artifact with stripped roots must not replay as Checked");
    assert!(err.contains("root"), "unexpected error: {err}");

    // Removing a single queried sink probe node from run.roots (while keeping a
    // valid slice node as a decoy root so certificate::check alone would accept)
    // must also be rejected.
    let mut partial = base.clone();
    let run = partial
        .runs
        .iter_mut()
        .find(|r| r.queries.iter().any(|q| !q.probes.is_empty()))
        .expect("run with probed query");
    let probed_node = run
        .queries
        .iter()
        .flat_map(|q| q.probes.iter())
        .next()
        .unwrap()
        .node;
    run.roots.retain(|&n| n != probed_node);
    if run.roots.is_empty()
        && let Some((decoy, _)) = run
            .slice
            .iter()
            .enumerate()
            .find(|&(n, &in_slice)| in_slice && n != probed_node)
    {
        run.roots.push(decoy);
    }
    let err = replay(&encode(&partial).unwrap(), &build_id)
        .expect_err("removing queried sink root must fail replay");
    assert!(err.contains("root"), "unexpected error: {err}");

    // Non-injective symbol table (duplicate name) must be rejected via FG-07.
    let mut dup_names = base;
    dup_names.runs[0].names.push("dup_symbol".into());
    dup_names.runs[0].names.push("dup_symbol".into());
    assert!(replay(&encode(&dup_names).unwrap(), &build_id).is_err());
}

#[test]
fn replay_accepts_valid_passing_and_violating_artifacts_and_rejects_violating_missing_roots() {
    let build_id = "b".repeat(64);
    let (pass_program, policy, contract) = inputs();
    let pass_capture = Capture::new(build_id.clone());
    check::check_profile_with_evidence(
        &pass_program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
        &pass_capture,
    )
    .unwrap();
    let pass_ev = pass_capture.snapshot().unwrap();
    let pass_replay = replay(&encode(&pass_ev).unwrap(), &build_id).unwrap();
    assert_eq!(pass_replay.status, Status::Checked);
    assert!(pass_replay.certificates > 0);
    assert!(pass_replay.negative_queries > 0);
    assert_eq!(pass_replay.witnesses, 0);

    let fail_program = crate::parser::parse(
        r#"app "Violating capture" {layout workspace;
data out{value:text="";} capability send writes out.value;
actor A{uses send;state x:text="";action post(){invoke send(x);}
view{<input type="text" input="source" bind:value={x}><button on:click={post()}>Send</button>}}}"#,
    )
    .unwrap();
    let fail_capture = Capture::new(build_id.clone());
    let fail_res = check::check_profile_with_evidence(
        &fail_program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
        &fail_capture,
    );
    assert!(fail_res.is_err());
    let fail_ev = fail_capture.snapshot().unwrap();
    assert_eq!(fail_ev.status, Status::RuleFailure);
    let fail_replay = replay(&encode(&fail_ev).unwrap(), &build_id).unwrap();
    assert_eq!(fail_replay.status, Status::RuleFailure);
    assert!(fail_replay.certificates > 0);
    assert!(fail_replay.witnesses > 0);

    let mut stripped_fail = fail_ev;
    for run in &mut stripped_fail.runs {
        run.roots.clear();
    }
    assert!(replay(&encode(&stripped_fail).unwrap(), &build_id).is_err());
}

#[test]
fn replay_independently_verifies_allow_only_restriction_expansions_and_rejects_tampering() {
    let build_id = "c".repeat(64);
    let policy: check::Policy = serde_json::from_str(
        r#"{
            "schema_version": 3,
            "data": {
                "vault": {"fields": {"ssn": "text"}},
                "lobby": {"fields": {"msg": "text"}}
            },
            "capabilities": {
                "store_ssn": {"store": "vault", "field": "ssn"},
                "post_lobby": {"store": "lobby", "field": "msg"}
            },
            "actors": {
                "Intake": {"reads": [], "uses": ["store_ssn", "post_lobby"]}
            }
        }"#,
    )
    .unwrap();
    let contract = Contract::from_boundary(Some(
        r#"{
            "schema_version": 2,
            "nodes": [
                {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Intake/ssn", "field_path": []}},
                {"id": "vault_sink", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "store_ssn", "field_path": []}}
            ],
            "edges": [],
            "restrictions": [
                {"id": "ssn_only_vault", "from": "ssn", "allow": ["vault_sink"], "label": "allow_only"}
            ]
        }"#,
    ))
    .unwrap();

    let pass_program = crate::parser::parse(
        r#"app "AllowOnlyPass" {
            layout workspace;
            data vault { ssn: text = ""; }
            data lobby { msg: text = ""; }
            capability store_ssn writes vault.ssn;
            capability post_lobby writes lobby.msg;
            actor Intake {
                uses store_ssn, post_lobby;
                state ssn: text = "";
                action file() { invoke store_ssn(ssn); }
                action announce() { invoke post_lobby("received"); }
                view {
                    <input type="text" input="ssn" bind:value={ssn}>
                    <button on:click={file()}>File</button>
                    <button on:click={announce()}>Announce</button>
                }
            }
        }"#,
    )
    .unwrap();
    let pass_capture = Capture::new(build_id.clone());
    check::check_profile_with_evidence(
        &pass_program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
        &pass_capture,
    )
    .unwrap();
    let pass_ev = pass_capture.snapshot().unwrap();
    assert_eq!(pass_ev.status, Status::Checked);
    assert_eq!(pass_ev.restriction_expansions.len(), 1);
    assert!(
        !pass_ev.restriction_expansions[0]
            .forbidden_probes
            .is_empty(),
        "post_lobby must be recorded in forbidden_probes"
    );
    let pass_replay = replay(&encode(&pass_ev).unwrap(), &build_id).unwrap();
    assert_eq!(pass_replay.status, Status::Checked);
    assert!(pass_replay.certificates > 0);
    assert!(pass_replay.negative_queries > 0);
    assert_eq!(pass_replay.witnesses, 0);

    // Tampering with restriction_expansions (dropping expansion or faking probes) must fail replay.
    let mut dropped_exp = pass_ev.clone();
    dropped_exp.restriction_expansions.clear();
    assert!(replay(&encode(&dropped_exp).unwrap(), &build_id).is_err());

    let mut stripped_roots = pass_ev;
    for run in &mut stripped_roots.runs {
        run.roots.clear();
    }
    assert!(replay(&encode(&stripped_roots).unwrap(), &build_id).is_err());

    // Violating allow_only program (ssn leaks to disallowed post_lobby).
    let fail_program = crate::parser::parse(
        r#"app "AllowOnlyFail" {
            layout workspace;
            data vault { ssn: text = ""; }
            data lobby { msg: text = ""; }
            capability store_ssn writes vault.ssn;
            capability post_lobby writes lobby.msg;
            actor Intake {
                uses store_ssn, post_lobby;
                state ssn: text = "";
                action file() { invoke store_ssn(ssn); }
                action announce() { invoke post_lobby(ssn); }
                view {
                    <input type="text" input="ssn" bind:value={ssn}>
                    <button on:click={file()}>File</button>
                    <button on:click={announce()}>Announce</button>
                }
            }
        }"#,
    )
    .unwrap();
    let fail_capture = Capture::new(build_id.clone());
    assert!(
        check::check_profile_with_evidence(
            &fail_program,
            &policy,
            Profile::Uix1,
            check::ContractOptions::new(&contract),
            &fail_capture,
        )
        .is_err()
    );
    let fail_ev = fail_capture.snapshot().unwrap();
    assert_eq!(fail_ev.status, Status::RuleFailure);
    let fail_replay = replay(&encode(&fail_ev).unwrap(), &build_id).unwrap();
    assert_eq!(fail_replay.status, Status::RuleFailure);
    assert!(fail_replay.certificates > 0);
    assert!(fail_replay.witnesses > 0);

    // Tampering fail_ev by dropping the disallowed outward capability `post_lobby`
    // from restriction_expansions[0].forbidden_probes (with matching runs/rules/status)
    // must be rejected by replay() rather than accepted as Checked.
    let mut dropped_cap_probe = fail_ev.clone();
    dropped_cap_probe.restriction_expansions[0]
        .forbidden_probes
        .clear();
    for run in &mut dropped_cap_probe.runs {
        for q in &mut run.queries {
            q.probes.clear();
            q.witness = None;
        }
    }
    dropped_cap_probe.rules[0].status = "passed".into();
    dropped_cap_probe.rules[0].dependency = None;
    dropped_cap_probe.status = Status::Checked;
    dropped_cap_probe.diagnostic = None;
    let err = replay(&encode(&dropped_cap_probe).unwrap(), &build_id)
        .expect_err("dropping disallowed outward capability probe must fail replay");
    assert!(
        err.contains("disallowed outward capability"),
        "unexpected error: {err}"
    );

    // Also dropping `post_lobby` from `capabilities` must fail replay.
    let mut dropped_cap_cls = dropped_cap_probe.clone();
    dropped_cap_cls
        .capabilities
        .retain(|c| c.capability != "post_lobby");
    let err = replay(&encode(&dropped_cap_cls).unwrap(), &build_id)
        .expect_err("dropping capability classification must fail replay");
    assert!(
        err.contains("missing capability classification"),
        "unexpected error: {err}"
    );

    // Forging a store_write capability as a NoOutwardEffect host adapter must fail replay.
    let mut forged_no_outward = dropped_cap_probe;
    for entry in &mut forged_no_outward.capabilities {
        if entry.capability == "post_lobby" {
            entry.effect = CapabilityEffect::NoOutwardEffect {
                adapter: "focus".into(),
            };
        }
    }
    let err = replay(&encode(&forged_no_outward).unwrap(), &build_id)
        .expect_err("forging store_write capability as no_outward_effect must fail replay");
    assert!(
        err.contains("writes directly to store"),
        "unexpected error: {err}"
    );
}

#[test]
fn replay_verifies_selectable_adapter_allow_only_and_direct_effect_tampering() {
    let build_id = "d".repeat(64);
    let policy: check::Policy = serde_json::from_str(
        r#"{
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "records": {
                "Opened": {}
            },
            "operations": {
                "open_ext": {
                    "kind": "mutation",
                    "input": "text",
                    "output": {"record": "Opened"},
                    "binding": "open_ext"
                }
            },
            "providers": {
                "open_ext": {
                    "transport": "host",
                    "adapter": "external_open",
                    "configuration": {"hosts": ["allowed.test"]}
                }
            },
            "actors": {
                "Portal": {"reads": [], "uses": ["open_ext"]}
            }
        }"#,
    )
    .unwrap();
    let contract = Contract::from_boundary(Some(
        r#"{
            "schema_version": 2,
            "nodes": [
                {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Portal/ssn", "field_path": []}},
                {"id": "open_ext_sink", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "open_ext", "field_path": []}}
            ],
            "edges": [],
            "restrictions": [
                {"id": "ssn_only_open_ext", "from": "ssn", "allow": ["open_ext_sink"], "label": "allow_only"}
            ]
        }"#,
    ))
    .unwrap();

    // Direct DOM link bypass must violate and replay as RuleFailure; dropping
    // DirectEffect(external_open) from forbidden_probes must be rejected by replay.
    let dom_program = crate::parser::parse(
        r#"app "DirectEffectReplay" {
            layout workspace;
            record Opened {}
            capability open_ext mutation(text) -> Opened;
            actor Portal {
                uses open_ext;
                state ssn: text = "";
                action go_allowed() { let _r = await open_ext(ssn); }
                view {
                    <input type="text" input="ssn" bind:value={ssn}>
                    <a external:open_ext={ssn}>Link</a>
                    <button on:click={go_allowed()}>Allowed</button>
                }
            }
        }"#,
    )
    .unwrap();
    let cap = Capture::new(build_id.clone());
    assert!(
        check::check_profile_with_evidence(
            &dom_program,
            &policy,
            Profile::Uix1,
            check::ContractOptions::new(&contract),
            &cap,
        )
        .is_err()
    );
    let ev = cap.snapshot().unwrap();
    assert_eq!(ev.status, Status::RuleFailure);
    let rep = replay(&encode(&ev).unwrap(), &build_id).unwrap();
    assert_eq!(rep.status, Status::RuleFailure);
    assert!(rep.witnesses > 0);

    let mut dropped_direct = ev;
    dropped_direct.restriction_expansions[0]
        .forbidden_probes
        .clear();
    for run in &mut dropped_direct.runs {
        for q in &mut run.queries {
            q.probes.clear();
            q.witness = None;
        }
    }
    dropped_direct.rules[0].status = "passed".into();
    dropped_direct.rules[0].dependency = None;
    dropped_direct.status = Status::Checked;
    dropped_direct.diagnostic = None;
    let err = replay(&encode(&dropped_direct).unwrap(), &build_id)
        .expect_err("dropping DirectEffect probe must fail replay");
    assert!(
        err.contains("disallowed direct host effect"),
        "unexpected error: {err}"
    );
}

#[test]
fn replay_with_expected_inputs_binds_program_metadata_and_rejects_contradictions() {
    let build_id = "f".repeat(64);
    let (program, policy, contract) = inputs();
    let options = check::ContractOptions::new(&contract);
    let capture = Capture::new(build_id.clone());
    check::check_profile_with_evidence(&program, &policy, Profile::Uix1, options, &capture)
        .unwrap();
    let ev = capture.snapshot().unwrap();
    let bytes = encode(&ev).unwrap();
    let expected = ExpectedProgramInputs::from_program(
        build_id.clone(),
        &program,
        &policy,
        Profile::Uix1,
        options,
    )
    .unwrap();
    let bound = replay_with_expected_inputs(&bytes, &expected).unwrap();
    assert_eq!(bound.status, Status::Checked);
    assert!(bound.metadata_bound);

    // Reject unsorted program_metadata capabilities.
    let mut bad_meta = ev.clone();
    bad_meta.program_metadata = None;
    let err = replay(&canonical(&bad_meta).unwrap(), &build_id)
        .expect_err("metadata/digest pairing mismatch must fail");
    assert!(err.contains("appear together"), "unexpected error: {err}");

    // Reject evidence when expected inputs carry a different policy digest.
    let mut wrong_expected = expected;
    wrong_expected.policy_sha256 = "0".repeat(64);
    let err = replay_with_expected_inputs(&bytes, &wrong_expected)
        .expect_err("policy digest mismatch must fail bound replay");
    assert!(err.contains("policy digest"), "unexpected error: {err}");
}
