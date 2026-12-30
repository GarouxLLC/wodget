//! Standalone integration tests and latency checks for the embeddable `wodget-ide` crate.

use std::time::Instant;
use wodget_ide::{
    CompileTarget, DomVocabContext, FlowEndpointFilter, IdeEngine, QuickFixSelector, SymbolQuery,
    WorkspaceSnapshot, list_resources, read_resource,
};

fn synthetic_workspace(actor_count: usize) -> WorkspaceSnapshot {
    let mut snap = WorkspaceSnapshot::new();
    let mut app = String::from("app \"Synthetic\" {\n  layout workspace;\n");
    app.push_str("  data shared {\n    status: text = \"ok\";\n  }\n");
    app.push_str("  capability set_status writes shared.status;\n");

    let mut actor_policies = Vec::new();
    for i in 0..actor_count {
        if i == 0 {
            app.push_str(
                "  actor actor_0 {\n\
                 \x20   uses set_status;\n\
                 \x20   state draft: text = \"hello\";\n\
                 \x20   action send() { invoke set_status(draft); }\n\
                 \x20   view { <section><input input=\"draft\" bind:value={draft}><button on:click={send()}>Send</button></section> }\n\
                 \x20 }\n",
            );
            actor_policies
                .push("\"actor_0\": {\"reads\": [], \"uses\": [\"set_status\"]}".to_owned());
        } else {
            app.push_str(&format!(
                "  actor actor_{i} {{\n\
                 \x20   reads shared;\n\
                 \x20   state count_{i}: number = {i};\n\
                 \x20   view {{ <section><p>{{shared.status}}</p><span>{{count_{i}}}</span></section> }}\n\
                 \x20 }}\n"
            ));
            actor_policies.push(format!(
                "\"actor_{i}\": {{\"reads\": [\"shared\"], \"uses\": []}}"
            ));
        }
    }
    app.push_str("}\n");

    let policy = format!(
        "{{\n\
         \x20 \"schema_version\": 3,\n\
         \x20 \"data\": {{ \"shared\": {{ \"fields\": {{ \"status\": \"text\" }} }} }},\n\
         \x20 \"capabilities\": {{ \"set_status\": {{ \"store\": \"shared\", \"field\": \"status\" }} }},\n\
         \x20 \"actors\": {{ {} }}\n\
         }}",
        actor_policies.join(", ")
    );

    snap.set_file("app.wodget", app).unwrap();
    snap.set_policy(Some("policy.json"), policy).unwrap();
    snap.set_entry("app.wodget").unwrap();
    snap
}

#[test]
fn standalone_crate_end_to_end_pipeline() {
    let snap = synthetic_workspace(4);
    let mut engine = IdeEngine::new(snap);

    let diag = engine.diagnose(true);
    assert!(diag.valid, "diagnostics: {:?}", diag.diagnostics);

    let summary = engine.workspace_summary();
    assert_eq!(summary.actors.len(), 4);
    assert_eq!(summary.stores, vec!["shared"]);

    let endpoints = engine
        .list_flow_endpoints(FlowEndpointFilter::All)
        .expect("list endpoints");
    assert!(!endpoints.endpoints.is_empty());

    let compile = engine
        .compile_summary(CompileTarget::Wasm, true)
        .expect("compile_summary");
    assert_eq!(compile.actors.len(), 4);
    assert!(compile.relay_edge_count >= 3);
    assert_eq!(compile.fetch_profile.status, "applicable_conditional");

    // Re-exported wodget_dom_vocab works directly alongside IdeEngine.
    assert!(wodget_ide::wodget_dom_vocab::is_allowed_html_tag("section"));
    let vocab = engine.query_dom_vocab(Some("div"), None, None, DomVocabContext::Template);
    assert_eq!(vocab.allowed, Some(true));

    // Compiler-generated resources are accessible from standalone crate.
    assert!(!list_resources().is_empty());
    assert!(read_resource("wodget://docs/overview").is_ok());
}

#[test]
fn warm_cache_queries_meet_interactive_latency_bounds() {
    let snap = synthetic_workspace(4);
    let mut engine = IdeEngine::new(snap);

    // Warm up caches.
    assert!(engine.diagnose(true).valid);
    let _ = engine.workspace_summary();

    // Warm hover / inspect_symbol latency.
    let t_inspect = Instant::now();
    let sym = engine
        .inspect_symbol(&SymbolQuery::Name {
            symbol: "actor_0.draft".into(),
        })
        .expect("actor_0.draft");
    let inspect_elapsed = t_inspect.elapsed();
    assert_eq!(sym.ty.as_deref(), Some("text"));
    assert!(
        inspect_elapsed.as_millis() < 250,
        "warm inspect_symbol took {}ms",
        inspect_elapsed.as_millis()
    );

    // DOM vocab + policy description latency.
    let t_meta = Instant::now();
    let _ = engine.query_dom_vocab(
        Some("input"),
        Some("value"),
        Some("ok"),
        DomVocabContext::Wfrm,
    );
    let _ = engine.describe_policy(None, None, None).unwrap();
    let meta_elapsed = t_meta.elapsed();
    assert!(
        meta_elapsed.as_millis() < 250,
        "query_dom_vocab + describe_policy took {}ms",
        meta_elapsed.as_millis()
    );

    // Warm diagnose cache hit latency.
    let t_diag = Instant::now();
    assert!(engine.diagnose(true).valid);
    let diag_elapsed = t_diag.elapsed();
    assert!(
        diag_elapsed.as_millis() < 250,
        "cached diagnose took {}ms",
        diag_elapsed.as_millis()
    );
}

#[test]
fn standalone_crate_covers_targeted_quickfix_skipped_checks_and_fetch_profile_parity() {
    // 1. `diagnostic_id` targeted quick fix & ambiguity/staleness enforcement.
    let dup_app = r#"app "CrateDupTypo" {
  layout workspace;
  record Req { q: text; }
  record Res { v: text; }
  capability fetch_items query(Req) -> Res;
  actor demo {
    uses fetch_items;
    resource r1: Res = fetch_item(Req { q: "a" });
    resource r2: Res = fetch_item(Req { q: "b" });
    view {
      <section>
        <p>ok</p>
      </section>
    }
  }
}
"#;
    let policy = r#"{
  "schema_version": 3,
  "records": {
    "Req": { "q": "text" },
    "Res": { "v": "text" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "fetch_items": {
      "kind": "query",
      "input": { "record": "Req" },
      "output": { "record": "Res" },
      "binding": "api"
    }
  },
  "providers": { "api": { "transport": "json", "path": "/api/items" } },
  "actors": { "demo": { "reads": [], "uses": ["fetch_items"] } }
}"#;
    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", dup_app).unwrap();
    snap.set_policy(Some("policy.json"), policy).unwrap();
    snap.set_entry("app.wodget").unwrap();
    let mut eng = IdeEngine::new(snap);

    let diag = eng.diagnose(true);
    assert!(diag.semantic_checks_run);
    assert!(diag.checks_skipped.is_empty());
    let typos: Vec<_> = diag
        .diagnostics
        .iter()
        .filter(|d| {
            d.quick_fixes
                .iter()
                .any(|f| f.title == "Replace `fetch_item` with `fetch_items`")
        })
        .collect();
    assert_eq!(typos.len(), 2, "diagnostics: {:?}", diag.diagnostics);

    assert_eq!(
        eng.apply_quick_fix("app.wodget", &typos[0].code, 0, true)
            .unwrap_err()
            .code,
        "AMBIGUOUS_DIAGNOSTIC"
    );
    let fix_idx = typos[1]
        .quick_fixes
        .iter()
        .position(|f| f.title == "Replace `fetch_item` with `fetch_items`")
        .unwrap();
    let applied = eng
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&typos[1].diagnostic_id),
            fix_idx,
            false,
        )
        .expect("targeted second quick fix");
    assert!(
        applied.updated_files["app.wodget"]
            .contains("resource r1: Res = fetch_item(Req { q: \"a\" });")
    );
    assert!(
        applied.updated_files["app.wodget"]
            .contains("resource r2: Res = fetch_items(Req { q: \"b\" });")
    );
    assert_eq!(
        eng.apply_quick_fix_targeted(&QuickFixSelector::by_id(&typos[0].diagnostic_id), 0, true)
            .unwrap_err()
            .code,
        "STALE_DIAGNOSTIC"
    );

    // 2. `semantic_checks_run` & `checks_skipped` on missing policy and library-only workspace.
    let mut missing_pol_snap = WorkspaceSnapshot::new();
    missing_pol_snap.set_file("app.wodget", dup_app).unwrap();
    missing_pol_snap.set_entry("app.wodget").unwrap();
    let missing_pol_res = IdeEngine::new(missing_pol_snap).diagnose(true);
    assert!(!missing_pol_res.valid);
    assert!(!missing_pol_res.semantic_checks_run);
    assert!(
        missing_pol_res
            .checks_skipped
            .contains(&"semantic_and_policy_checks".to_owned())
    );
    assert!(
        missing_pol_res
            .diagnostics
            .iter()
            .any(|d| d.code == "POLICY_MISSING")
    );

    let mut lib_snap = WorkspaceSnapshot::new();
    lib_snap
        .set_file(
            "ui/chip.wodget",
            "module {\n  export component Chip {\n    prop text: text;\n    view { <span>{text}</span> }\n  }\n}\n",
        )
        .unwrap();
    let lib_res = IdeEngine::new(lib_snap).diagnose(true);
    assert!(lib_res.valid);
    assert!(!lib_res.semantic_checks_run);
    assert!(
        lib_res
            .checks_skipped
            .contains(&"policy_and_app_checks".to_owned())
    );

    // 3. `compile_summary` web vs wasm fetch profile parity from standalone `wodget-ide`.
    let mut parity_eng = IdeEngine::new(synthetic_workspace(2));
    let wasm_sum = parity_eng
        .compile_summary(CompileTarget::Wasm, true)
        .expect("wasm compile_summary");
    assert_eq!(wasm_sum.fetch_profile.scope, "pn3.embed.wasm.confined.v1");
    assert_eq!(wasm_sum.fetch_profile.status, "applicable_conditional");
    assert!(!wasm_sum.fetch_profile.ses_required);
    assert!(wasm_sum.fetch_profile.reasons.is_empty());

    let web_sum = parity_eng
        .compile_summary(CompileTarget::Web, false)
        .expect("web compile_summary");
    assert_eq!(
        web_sum.fetch_profile.scope,
        "pn2.embed.ses.confined.fetch.v1"
    );
    assert_eq!(web_sum.fetch_profile.status, "incomplete");
    assert!(web_sum.fetch_profile.ses_required);
    assert_eq!(
        web_sum.fetch_profile.reasons,
        vec!["provider_admission_unavailable".to_owned()]
    );
}

#[test]
fn standalone_crate_enforces_complete_quickfix_selector_and_syntax_aware_uses() {
    let crlf_app = [
        r#"app "CrateQuickFix" {"#,
        "  layout workspace;",
        "  data board {",
        r#"    message: text = "";"#,
        "  }",
        "  capability post writes board.message;",
        "  actor sender { // uses fake; { }",
        r#"    state note: text = "uses fake; { }";"#,
        "    action send() {",
        "      invoke post(note);",
        "    }",
        "    view {",
        "      <button on:click={send()}>Send</button>",
        "    }",
        "  }",
        "}",
        "",
    ]
    .join("\r\n");
    let policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "sender": { "reads": [], "uses": ["post"] } }
}"#;
    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", crlf_app.clone()).unwrap();
    snap.set_policy(Some("policy.json"), policy).unwrap();
    snap.set_entry("app.wodget").unwrap();
    let mut eng = IdeEngine::new(snap);

    let diag = eng.diagnose(true);
    assert_eq!(diag.diagnostics.len(), 1);
    let only = &diag.diagnostics[0];
    let fix_idx = only
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix" && f.title.contains("uses post"))
        .expect("expected syntax-aware uses quick fix");

    // Incomplete and empty selectors rejected with INVALID_SELECTOR in dry_run and write modes.
    for selector in [
        QuickFixSelector::default(),
        QuickFixSelector {
            diagnostic_id: None,
            file: Some("app.wodget".into()),
            diagnostic_code: None,
        },
        QuickFixSelector {
            diagnostic_id: None,
            file: None,
            diagnostic_code: Some(only.code.clone()),
        },
        QuickFixSelector {
            diagnostic_id: Some("   ".into()),
            file: None,
            diagnostic_code: None,
        },
    ] {
        for dry_run in [true, false] {
            let err = eng
                .apply_quick_fix_targeted(&selector, fix_idx, dry_run)
                .unwrap_err();
            assert_eq!(err.code, "INVALID_SELECTOR");
            assert_eq!(
                eng.snapshot().effective_file("app.wodget").unwrap(),
                crlf_app
            );
        }
    }

    // Matching ID+fields succeeds in dry_run, and unique legacy (file, code) succeeds on write.
    let preview = eng
        .apply_quick_fix_targeted(
            &QuickFixSelector {
                diagnostic_id: Some(only.diagnostic_id.clone()),
                file: Some("app.wodget".into()),
                diagnostic_code: Some(only.code.clone()),
            },
            fix_idx,
            true,
        )
        .expect("matching ID+fields succeeds");
    assert!(preview.diagnose.valid);

    let applied = eng
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_file_and_code("app.wodget", &only.code),
            fix_idx,
            false,
        )
        .expect("unique legacy (file, code) succeeds");
    assert!(applied.diagnose.valid);
    let updated = &applied.updated_files["app.wodget"];
    assert!(!updated.replace("\r\n", "").contains('\n'));
    assert!(updated.contains("  actor sender { // uses fake; { }\r\n    uses post;\r\n"));
    assert!(updated.contains(r#"state note: text = "uses fake; { }";"#));
}

#[test]
fn standalone_crate_rejects_duplicate_json_keys_and_preserves_unsaved_alternate_config_paths() {
    // Finding 2: duplicate JSON keys rejected before formatting; valid arbitrary JSON formats idempotently.
    let mut json_snap = WorkspaceSnapshot::new();
    json_snap
        .set_file("dup_array.json", r#"[{"k": 1, "\u006b": 2}]"#)
        .unwrap();
    json_snap
        .set_file("valid.json", r#"{"z":true,"a":[1,-2.5,null]}"#)
        .unwrap();
    let json_eng = IdeEngine::new(json_snap);

    let dup_err = json_eng
        .format_source(&["dup_array.json".into()])
        .expect_err("duplicate key inside array object must be rejected");
    assert_eq!(dup_err.code, "JSON_DUPLICATE_KEY");
    assert!(dup_err.message.contains("`k`"));

    let fmt1 = json_eng
        .format_source(&["valid.json".into()])
        .expect("valid arbitrary JSON formats");
    assert!(fmt1[0].changed);
    let mut snap_fmt2 = WorkspaceSnapshot::new();
    snap_fmt2
        .set_file("valid.json", fmt1[0].formatted.clone())
        .unwrap();
    let fmt2 = IdeEngine::new(snap_fmt2)
        .format_source(&["valid.json".into()])
        .expect("second format pass");
    assert_eq!(fmt1[0].formatted, fmt2[0].formatted);
    assert!(!fmt2[0].changed);

    // Finding 3: unsaved alternate policy & contract preserve exact paths across diagnostics and quick fixes.
    let app = r#"app "CrateAltConfig" {
  layout workspace;
  record Submission {
    public_note: text;
    secret_field: text;
  }
  record Ack { ok: bool; }
  capability submit mutation(Submission) -> Ack;
  actor intake {
    uses submit;
    state ssn: text = "";
    action send() {
      let _r = await submit(Submission { public_note: "safe", secret_field: ssn });
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
    let policy = r#"{
  "schema_version": 3,
  "records": {
    "Submission": { "public_note": "text", "secret_field": "text" },
    "Ack": { "ok": "bool" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "submit": {
      "kind": "mutation",
      "input": { "record": "Submission" },
      "output": { "record": "Ack" },
      "binding": "submit_api"
    }
  },
  "providers": { "submit_api": { "transport": "json", "path": "/api/submit" } },
  "actors": { "intake": { "reads": [], "uses": ["submit"] } }
}"#;
    let contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "allow_public_note",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["public_note"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["allow_public_note"]
    }
  ]
}"#;

    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", app).unwrap();
    snap.set_entry("app.wodget").unwrap();
    snap.set_document_overlay("config/app-policy.json", "{ bad", true, false)
        .unwrap();
    snap.set_document_overlay("config/app.contract.json", contract, false, true)
        .unwrap();
    let mut eng = IdeEngine::new(snap);

    let bad_pol = eng.diagnose(true);
    assert!(
        bad_pol
            .diagnostics
            .iter()
            .any(|d| d.file == "config/app-policy.json" && d.code == "POLICY")
    );
    assert!(
        !bad_pol
            .diagnostics
            .iter()
            .any(|d| d.file == "policy.json" || d.file == "flow.contract.json")
    );

    eng.snapshot_mut()
        .set_document_overlay("config/app-policy.json", policy, true, false)
        .unwrap();
    let vio_res = eng.diagnose(true);
    let vio = vio_res
        .diagnostics
        .iter()
        .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
        .expect("expected flow violation");
    assert_eq!(vio.file, "app.wodget");
    let fix_idx = vio
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix")
        .expect("expected narrow flow quick fix");
    assert_eq!(
        vio.quick_fixes[fix_idx].edits.edits[0].file,
        "config/app.contract.json"
    );

    let applied = eng
        .apply_quick_fix_targeted(&QuickFixSelector::by_id(&vio.diagnostic_id), fix_idx, false)
        .expect("apply flow fix");
    assert!(applied.diagnose.valid);
    assert_eq!(
        applied.updated_files.keys().cloned().collect::<Vec<_>>(),
        vec!["config/app.contract.json".to_owned()]
    );
    assert_eq!(eng.snapshot().effective_file("policy.json"), None);
    assert_eq!(eng.snapshot().effective_file("flow.contract.json"), None);
    assert_eq!(
        eng.snapshot().effective_flow_contract_path(),
        Some("config/app.contract.json")
    );
}
