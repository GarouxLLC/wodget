//! IFC-FLOW4: one compilation path with no label system and no enforcement
//! mode. The tests keep this file's name; they now cover what replaced the
//! mode (disposition rows M1-M15, A1, A2, F1, F15, F16, N4, P1). Test evidence
//! only: `checked` says a contract's rules were checked, not that a program is
//! safe.
use serde_json::json;
use wodget::{
    check::{self, ContractOptions},
    compile,
    flow_contract::{Contract, ContractStatus, RuleStatus, vocabulary::DependencyKind},
    parser,
    providers::neutral::{self, admission, authoring, build::Plan},
    web::profile::Profile,
};

/// Formerly rejected by the label system (`secret` was private and `display`
/// public). It has no selectable sink, so no contract rule can name it.
const ASSIGNMENT: &str = r#"app "Enforcement" {
  layout workspace;
  actor main {
    state secret:text="Synthetic text";
    state display:text="";
    action reveal(){set display=secret;}
    view {<button on:click={reveal()}>Reveal</button><p>{display}</p>}
  }
}"#;

/// The same assignment followed by a write, with a named input site on each
/// of two states: `secret` reaches the write and `note` does not.
const FORWARDED: &str = r#"app "Enforcement" {
  layout workspace;
  data board{message:text="";}
  capability post writes board.message;
  actor main {
    reads board;
    uses post;
    state secret:text="Synthetic text";
    state note:text="";
    state display:text="";
    action reveal(){set display=secret;}
    action send(){invoke post(display);}
    view {<input type="text" input="secret_text" bind:value={secret}><input type="text" input="note_text" bind:value={note}><button on:click={reveal()}>Reveal</button><button on:click={send()}>Send</button><p>{display}</p><p>{note}</p>}
  }
}"#;

const OLD_FILES: [&str; 4] = [
    "flow.json",
    "flow.svg",
    "flow-allowed.svg",
    "enforcement.json",
];
const INPUTS: &str = r#"{"schema_version":1,"contracts":{},"bindings":{}}"#;
const PLAN: &str = r#"{"schema_version":2,"target":"embed_static","materials":{}}"#;

/// A contract with one `forbid` rule from a named input site to the whole
/// argument of `capability`.
fn forbid(site: &str, capability: &str) -> Contract {
    Contract::from_boundary(Some(
        &json!({
            "schema_version":1,
            "nodes":[
                {"id":"source","kind":"source","endpoint":{"kind":"user_input","input":site,"field_path":[]}},
                {"id":"sink","kind":"sink","endpoint":{"kind":"capability_argument","capability":capability,"field_path":[]}}
            ],
            "edges":[{"id":"rule","from":"source","to":"sink","label":"forbid"}]
        })
        .to_string(),
    ))
    .unwrap_or_else(|error| panic!("{error:?}"))
}

fn evidence(files: &std::collections::BTreeMap<String, String>) -> serde_json::Value {
    serde_json::from_str(&files["flow-contract.evidence.json"]).unwrap()
}

/// M9, M10, A1, A2 (was `disabled_plan_admits_private_assignment_without_rewriting_source_labels`).
#[test]
fn version_two_plan_admits_the_assignment_and_emits_contract_evidence_only() {
    let program = parser::parse(ASSIGNMENT).unwrap();
    let prepared = authoring::derive(&program, &Default::default(), &Default::default()).unwrap();
    let inputs = admission::Inputs::parse(INPUTS).unwrap();
    let plan = Plan::parse(PLAN).unwrap();
    let checked = plan
        .admit(
            &program,
            &prepared.policy,
            Profile::Uix1,
            &inputs,
            &prepared.approval,
        )
        .expect("an assignment between two states is admitted");
    let artifacts = plan.emit(&checked, &Default::default()).unwrap();
    let ast: serde_json::Value = serde_json::from_str(&artifacts.files["ast.json"]).unwrap();
    let ast = ast.to_string();
    for removed in [
        "\"label\"",
        "\"private\"",
        "\"public\"",
        "browser_presentation",
    ] {
        assert!(!ast.contains(removed), "{removed}");
    }
    for old in OLD_FILES {
        assert!(!artifacts.files.contains_key(old), "{old}");
    }
    assert_eq!(
        evidence(&artifacts.files),
        json!({"schema_version":2,"contract_identity":Contract::empty().identity(),"status":"not_requested"})
    );
    assert_eq!(ContractStatus::NotRequested.name(), "not_requested");
}

/// M9, M10 (was `strict_metadata_and_plan_identity_are_explicit`): the build
/// plan has one version and no enforcement member.
#[test]
fn a_build_plan_of_the_label_era_is_rejected_not_defaulted() {
    for (plan, error) in [
        (
            r#"{"schema_version":1,"target":"embed_static","materials":{}}"#,
            neutral::Error::Version,
        ),
        (
            r#"{"schema_version":1,"target":"embed_static","materials":{},"flow_enforcement":"disabled"}"#,
            neutral::Error::Version,
        ),
        (
            r#"{"schema_version":2,"target":"embed_static","materials":{},"flow_enforcement":"disabled"}"#,
            neutral::Error::Schema,
        ),
        (
            r#"{"schema_version":2,"target":"embed_static","materials":{},"flow_enforcement":"strict"}"#,
            neutral::Error::Schema,
        ),
        (
            r#"{"schema_version":2,"target":"embed_static","materials":{},"flow_enforcement":"permissive"}"#,
            neutral::Error::Schema,
        ),
    ] {
        assert_eq!(Plan::parse(plan).err(), Some(error), "{plan}");
    }
}

/// P1 (was `disabled_private_presentation_keeps_valid_default_profile_metadata`):
/// the host contract declaration needs the neutral mounted `web-uix-1`
/// target, and no mode admits it elsewhere.
#[test]
fn host_contract_declaration_is_rejected_outside_the_neutral_mounted_target() {
    let source = r#"app "Presentation" {browser host contract trusted_document_observers;layout workspace;actor main{view{<p>Local synthetic text</p>}}}"#;
    let program = parser::parse(source).unwrap();
    let prepared = authoring::derive(&program, &Default::default(), &Default::default()).unwrap();
    assert_eq!(
        compile(source, &prepared.policy).err().unwrap().code,
        "UIX_PROFILE"
    );
    for profile in [Profile::Legacy, Profile::Uix1] {
        assert_eq!(
            check::check_profile(&program, &prepared.policy, profile)
                .err()
                .unwrap()
                .code,
            "UIX_PROFILE",
            "{profile:?}"
        );
    }
    let plain = source.replace("browser host contract trusted_document_observers;", "");
    let output = compile(&plain, &prepared.policy).unwrap();
    assert!(!output.files.contains_key("presentation.profile.json"));
    let ast: serde_json::Value = serde_json::from_str(&output.files["ast.json"]).unwrap();
    assert!(ast.get("browser_presentation").is_none());
}

/// F1 fixture (was `disabled_capability_arguments_and_data_labels_preserve_authority`):
/// the draft reaching `post_message` was a label veto. It now compiles, and a
/// contract that forbids the flow rejects it. The `LABEL_AUTHORITY` half
/// (F16) is retired: a data store has no label to disagree about.
#[test]
fn a_contract_rejects_the_draft_reaching_the_board_capability() {
    let source = include_str!("../examples/studio.wodget");
    let policy: check::Policy =
        serde_json::from_str(include_str!("../examples/policy.json")).unwrap();
    let named = source.replace(
        r#"<textarea id="draft" class="draft""#,
        r#"<textarea id="draft" input="draft_text" class="draft""#,
    );
    assert_ne!(named, source);
    let changed = named.replace(
        "invoke post_message(board.message)",
        "invoke post_message(draft)",
    );
    assert_ne!(changed, named);
    compile(&changed, &policy).expect("no contract: the formerly vetoed flow compiles");
    let contract = forbid("actor:notebook_editor/draft_text", "post_message");
    let program = parser::parse(&changed).unwrap();
    let failure = check::check_profile_with_contract(
        &program,
        &policy,
        Profile::Legacy,
        ContractOptions::new(&contract),
    )
    .err()
    .expect("the contract forbids the draft reaching post_message");
    assert_eq!(failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION");
    let report = failure.report.expect("a violation carries its report");
    assert_eq!(report.rules.len(), 1);
    assert_eq!(report.rules[0].id, "rule");
    assert_eq!(report.rules[0].status, RuleStatus::Violated);
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Value));
    // The unchanged action forwards only the board field: the rule is checked
    // and passes.
    let program = parser::parse(&named).unwrap();
    let checked = check::check_profile_with_contract(
        &program,
        &policy,
        Profile::Legacy,
        ContractOptions::new(&contract),
    )
    .unwrap_or_else(|failure| panic!("{}", failure.diagnostic));
    assert_eq!(
        checked.flow_contract().status,
        Some(ContractStatus::Checked)
    );
    assert_eq!(checked.flow_contract_identity(), contract.identity());
}

/// M1-M3, M14, A2, A5, A10, A11 (was `strict_default_and_interleaved_compiles_do_not_share_mode`):
/// there is one compilation, it is repeatable, and the demo output carries no
/// flow graph and no mode key.
#[test]
fn one_compilation_path_emits_no_flow_graph_and_no_mode_key() {
    let program = parser::parse(ASSIGNMENT).unwrap();
    let prepared = authoring::derive(&program, &Default::default(), &Default::default()).unwrap();
    let output = compile(ASSIGNMENT, &prepared.policy).unwrap();
    for old in OLD_FILES {
        assert!(!output.files.contains_key(old), "{old}");
    }
    assert!(!output.files["index.html"].contains("All permitted flows"));
    assert!(!output.files["index.html"].contains("enforcement disabled"));
    assert_eq!(
        evidence(&output.files),
        json!({"schema_version":2,"contract_identity":Contract::empty().identity(),"status":"not_requested"})
    );
    let again = compile(ASSIGNMENT, &prepared.policy).unwrap();
    assert_eq!(again.files, output.files);
    let script = &output.files["app.js"];
    for removed in [
        "flow_enforcement",
        "flow_analysis",
        "flow_enforced",
        "clearance",
        "\"accepts\"",
        "\"returns\"",
    ] {
        assert!(!script.contains(removed), "{removed}");
    }
}

/// F15, and through it F9-F13, which compared against a clearance (was
/// `disabled_ignores_clearance_but_keeps_actor_presence`): no clearance is
/// derived or compared; the actor entry itself is still needed. F16
/// (`LABEL_AUTHORITY` for a data label) is not shown here; it is covered by
/// `compiler::a_data_label_is_removed_syntax_and_not_an_authority_question`.
#[test]
fn a_derived_policy_has_no_clearance_and_an_actor_still_needs_its_entry() {
    let program = parser::parse(ASSIGNMENT).unwrap();
    let mut prepared =
        authoring::derive(&program, &Default::default(), &Default::default()).unwrap();
    let policy = serde_json::to_value(&prepared.policy).unwrap();
    assert_eq!(policy["schema_version"], 3);
    assert_eq!(policy["actors"]["main"], json!({"reads":[],"uses":[]}));
    compile(ASSIGNMENT, &prepared.policy).unwrap();
    prepared.policy.actors.clear();
    assert_eq!(
        compile(ASSIGNMENT, &prepared.policy).err().unwrap().code,
        "ACTOR_AUTHORITY"
    );
}

/// N4 and the non-flow checks (was `actor_read_use_types_and_reference_checks_survive_disabled_mode`).
#[test]
fn actor_read_use_types_and_reference_checks_are_kept() {
    let source = include_str!("../examples/studio.wodget");
    let policy: check::Policy =
        serde_json::from_str(include_str!("../examples/policy.json")).unwrap();
    for (changed, code) in [
        (
            source.replace("invoke save_note(draft)", "invoke save_note(12)"),
            "TYPE",
        ),
        (
            source.replace("invoke save_note(draft)", "invoke save_note(missing)"),
            "UNKNOWN_STATE",
        ),
        (
            source.replace("uses save_note, post_message;", "uses post_message;"),
            "CAP_DENIED",
        ),
        (
            source.replace(
                "capability post_message writes board.message;",
                "capability post_message writes notebook.note;",
            ),
            "CAP_AUTHORITY",
        ),
    ] {
        assert_ne!(changed, source);
        assert_eq!(compile(&changed, &policy).err().unwrap().code, code);
    }
    let program = parser::parse(source).unwrap();
    let mut policy = policy;
    policy.actors.get_mut("reader").unwrap().reads.clear();
    assert_eq!(
        check::check(&program, &policy).err().unwrap().code,
        "READ_DENIED"
    );
}

/// A1, A2 with a checked contract: the evidence names that contract and says
/// `checked`; a violated contract emits nothing because checking fails.
#[test]
fn a_checked_contract_is_named_by_the_evidence_file() {
    let program = parser::parse(FORWARDED).unwrap();
    let prepared = authoring::derive(&program, &Default::default(), &Default::default()).unwrap();
    let passing = forbid("actor:main/note_text", "post");
    let checked = check::check_profile_with_contract(
        &program,
        &prepared.policy,
        Profile::Uix1,
        ContractOptions::new(&passing),
    )
    .unwrap_or_else(|failure| panic!("{}", failure.diagnostic));
    let output = wodget::web::emit(&checked);
    let evidence = evidence(&output.files);
    assert_eq!(
        evidence,
        json!({"schema_version":2,"contract_identity":passing.identity(),"status":"checked"})
    );
    assert_eq!(evidence.as_object().unwrap().len(), 3);
    assert_ne!(passing.identity(), Contract::empty().identity());
    for old in OLD_FILES {
        assert!(!output.files.contains_key(old), "{old}");
    }
    let violated = forbid("actor:main/secret_text", "post");
    let failure = check::check_profile_with_contract(
        &program,
        &prepared.policy,
        Profile::Uix1,
        ContractOptions::new(&violated),
    )
    .err()
    .expect("secret reaches post through display");
    assert_eq!(failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION");
}

/// M3-M7 (was `cli_check_and_flow_select_mode_explicitly`): the mode flag and
/// the `flow` command are rejected, and `check` reports the contract status.
#[test]
fn cli_rejects_the_mode_flag_and_reports_the_contract_status() {
    use std::{
        fs,
        process::Command,
        time::{SystemTime, UNIX_EPOCH},
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!(
            "flow-mode-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    let program = parser::parse(FORWARDED).unwrap();
    let prepared = authoring::derive(&program, &Default::default(), &Default::default()).unwrap();
    let source = root.join("app.ifc");
    let policy = root.join("policy.json");
    fs::write(&source, FORWARDED).unwrap();
    fs::write(&policy, serde_json::to_vec(&prepared.policy).unwrap()).unwrap();
    let invoke = |flags: &[&str], command: &str| {
        Command::new(env!("CARGO_BIN_EXE_wodget"))
            .arg("--target-profile=web-uix-1")
            .args(flags)
            .arg(command)
            .arg(&source)
            .arg(&policy)
            .output()
            .unwrap()
    };
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let plain = invoke(&[], "check");
    assert!(plain.status.success(), "{}", text(&plain.stderr));
    let stdout = text(&plain.stdout);
    assert!(stdout.contains(&Contract::empty().identity()), "{stdout}");
    assert!(stdout.contains("not_requested"), "{stdout}");
    assert!(stdout.contains("No flow rule was checked"), "{stdout}");
    for word in ["Disabled", "Strict", "flow enforcement"] {
        assert!(!stdout.contains(word), "{word}");
    }
    for flags in [
        &["--flow-enforcement=disabled"][..],
        &["--flow-enforcement=strict"][..],
        &["--flow-enforcement=unknown"][..],
        &["--flow-enforcement=disabled", "--flow-enforcement=strict"][..],
    ] {
        let rejected = invoke(flags, "check");
        assert!(!rejected.status.success(), "{flags:?}");
        let stderr = text(&rejected.stderr);
        assert!(stderr.contains("LABEL_REMOVED"), "{stderr}");
        assert!(stderr.contains("--flow-enforcement"), "{stderr}");
    }
    let flow = invoke(&[], "flow");
    assert!(!flow.status.success());
    assert!(flow.stdout.is_empty());
    let stderr = text(&flow.stderr);
    assert!(stderr.contains("LABEL_REMOVED"), "{stderr}");
    assert!(stderr.contains("check --flow-contract=FILE"), "{stderr}");
    for (name, site, admitted) in [
        ("passing", "actor:main/note_text", true),
        ("violated", "actor:main/secret_text", false),
    ] {
        let contract = forbid(site, "post");
        let path = root.join(format!("{name}.contract.json"));
        fs::write(&path, contract.canonical_bytes()).unwrap();
        let flag = format!("--flow-contract={}", path.display());
        let output = invoke(&[&flag], "check");
        assert_eq!(output.status.success(), admitted, "{name}");
        if admitted {
            let stdout = text(&output.stdout);
            assert!(stdout.contains(&contract.identity()), "{stdout}");
            assert!(stdout.contains("checked"), "{stdout}");
        } else {
            let stderr = text(&output.stderr);
            assert!(stderr.contains("FLOW_CONTRACT_VIOLATION"), "{stderr}");
        }
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cli_compile_and_compile_wasm_keep_stdout_evidence_and_manifest_consistent() {
    use std::{
        fs,
        process::Command,
        time::{SystemTime, UNIX_EPOCH},
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!(
            "flow-cli-propagate-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();

    let source_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pii-flow/app.wodget");
    let policy_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pii-flow/policy.json");
    let leak_source = fs::read_to_string(&source_path).unwrap().replace(
        "invoke post_status(status);",
        "invoke post_status(\"Case received for \" + ssn);",
    );
    let leak_path = root.join("leak.wodget");
    fs::write(&leak_path, leak_source).unwrap();

    let empty_v2_raw = r#"{"schema_version":2,"nodes":[],"edges":[],"restrictions":[]}"#;
    let empty_v2_path = root.join("empty-v2.contract.json");
    fs::write(&empty_v2_path, empty_v2_raw).unwrap();
    let empty_v2_id = Contract::from_boundary(Some(empty_v2_raw))
        .unwrap()
        .identity();

    let v2_mixed_raw = json!({
        "schema_version": 2,
        "nodes": [
            {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}},
            {"id": "lobby", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "post_status", "field_path": []}},
            {"id": "store", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "store_ssn", "field_path": []}}
        ],
        "edges": [
            {"id": "forbid_lobby", "from": "ssn", "to": "lobby", "label": "forbid"}
        ],
        "restrictions": [
            {"id": "allow_store", "from": "ssn", "allow": ["store"], "label": "allow_only"}
        ]
    })
    .to_string();
    let v2_mixed_path = root.join("mixed.contract.json");
    fs::write(&v2_mixed_path, &v2_mixed_raw).unwrap();
    let v2_mixed_id = Contract::from_boundary(Some(&v2_mixed_raw))
        .unwrap()
        .identity();

    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();

    for command in ["compile", "compile-web", "compile-wasm"] {
        let is_wasm = command == "compile-wasm";

        // 1. Optional empty v2 contract: identity is empty v2's, status is not_requested, 0 rules.
        let out_empty = root.join(format!("{command}-empty-v2"));
        let res = Command::new(env!("CARGO_BIN_EXE_wodget"))
            .arg(format!("--flow-contract={}", empty_v2_path.display()))
            .arg(command)
            .arg(&source_path)
            .arg(&policy_path)
            .arg(&out_empty)
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "{command} empty v2 failed: {}",
            text(&res.stderr)
        );
        let stdout = text(&res.stdout);
        assert!(
            stdout.contains(&format!(
                "flow contract {empty_v2_id}: not_requested (0 rules)"
            )),
            "{command} stdout: {stdout}"
        );
        let ev: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(out_empty.join("flow-contract.evidence.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            ev,
            json!({"schema_version":2,"contract_identity":empty_v2_id,"status":"not_requested"})
        );
        if is_wasm {
            let manifest: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(out_empty.join("manifest.json")).unwrap())
                    .unwrap();
            assert_eq!(manifest["flow_contract"]["contract_identity"], empty_v2_id);
            assert_eq!(manifest["flow_contract"]["status"], "not_requested");
            assert_eq!(manifest["flow_contract"]["rule_count"], 0);
        }

        // 2. Passing mixed v2 contract with --require-flow-contract
        let out_ok = root.join(format!("{command}-mixed-ok"));
        let res = Command::new(env!("CARGO_BIN_EXE_wodget"))
            .arg(format!("--flow-contract={}", v2_mixed_path.display()))
            .arg("--require-flow-contract")
            .arg(command)
            .arg(&source_path)
            .arg(&policy_path)
            .arg(&out_ok)
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "{command} mixed ok failed: {}",
            text(&res.stderr)
        );
        let stdout = text(&res.stdout);
        assert!(
            stdout.contains(&format!("flow contract {v2_mixed_id}: checked (2 rules)")),
            "{command} stdout: {stdout}"
        );
        let ev: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(out_ok.join("flow-contract.evidence.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            ev,
            json!({"schema_version":2,"contract_identity":v2_mixed_id,"status":"checked"})
        );
        if is_wasm {
            let manifest: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(out_ok.join("manifest.json")).unwrap())
                    .unwrap();
            assert_eq!(manifest["flow_contract"]["contract_identity"], v2_mixed_id);
            assert_eq!(manifest["flow_contract"]["status"], "checked");
            assert_eq!(manifest["flow_contract"]["rule_count"], 2);
        }

        // 3. Violated contract rejects before publishing any artifacts
        let out_bad = root.join(format!("{command}-mixed-bad"));
        let res = Command::new(env!("CARGO_BIN_EXE_wodget"))
            .arg(format!("--flow-contract={}", v2_mixed_path.display()))
            .arg("--require-flow-contract")
            .arg(command)
            .arg(&leak_path)
            .arg(&policy_path)
            .arg(&out_bad)
            .output()
            .unwrap();
        assert!(!res.status.success(), "{command} violated must fail");
        let stderr = text(&res.stderr);
        assert!(
            stderr.contains("FLOW_CONTRACT_VIOLATION"),
            "{command}: {stderr}"
        );
        assert!(
            !out_bad.join("flow-contract.evidence.json").exists(),
            "{command} failed contract must not emit flow-contract.evidence.json"
        );
        assert!(
            !out_bad.join("index.html").exists() && !out_bad.join("manifest.json").exists(),
            "{command} failed contract must not publish artifacts"
        );
    }

    let _ = fs::remove_dir_all(&root);
}
