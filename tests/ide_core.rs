//! Comprehensive integration tests for `wodget::ide` incremental analysis core.

use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use wodget::{
    artifacts::Artifacts,
    backends::web::profile::Profile,
    boundary::admission as boundary,
    check::Policy,
    flow_contract::{self, Endpoint, Segment},
    ide::{
        CompileTarget, CompletionKind, DomVocabContext, FlowEndpointFilter, IdeEngine,
        QuickFixSelector, ReferenceKind, SemanticTokenType, SymbolQuery, WorkspaceSnapshot,
        compile::{
            PROVIDER_ADMISSION_UNAVAILABLE_REASON, summarize_ses_classification,
            summarize_web_fetch_profile_from_checked,
        },
        encode_lsp_delta,
        flow::{flow_prep_counts, reset_flow_prep_counts},
        get_prompt, list_prompts, list_resources, read_resource,
    },
    language::parser,
    providers::neutral::{
        abi::{Delivery, InstanceScope, Trust},
        admission::{self, Inputs, Package, ProviderChecked},
        binding::{Configuration, Export, Manifest},
        contract::{self, Contract, Direction, EffectFamily, Kind, Limits, Operation, Port, Type},
        fetch_profile::{
            self, Execution, Reason, Report, SCOPE_SES, SCOPE_WASM, SES_ASSUMPTIONS, Status,
            WASM_ASSUMPTIONS, build_ses_report, build_wasm_report, classify_ses_inputs,
        },
    },
};

fn hello_app() -> &'static str {
    r#"app "Hello, Wodget" {
  layout workspace;
  data board {
    message: text = "Nobody has posted yet.";
  }
  capability post writes board.message;
  actor greeter {
    uses post;
    state name: text = "World";
    state count: number = 0;
    derive greeting: text = "Hello, " + name + "!";
    action increment() {
      set count = count + 1;
    }
    action share() {
      invoke post("Count is " + text(count));
    }
    view {
      <section class="hello">
        <h1>{greeting}</h1>
        <input id="name" input="name" bind:value={name}>
        <button on:click={increment()}>Add one</button>
        <button on:click={share()}>Post</button>
      </section>
    }
  }
  actor reader {
    reads board;
    view {
      <section class="board">
        <p>{board.message}</p>
      </section>
    }
  }
}
"#
}

fn hello_policy() -> &'static str {
    r#"{
  "schema_version": 3,
  "data": {
    "board": {"fields": {"message": "text"}}
  },
  "capabilities": {
    "post": {"store": "board", "field": "message"}
  },
  "actors": {
    "greeter": {"reads": [], "uses": ["post"]},
    "reader": {"reads": ["board"], "uses": []}
  }
}"#
}

fn hello_contract_pass() -> &'static str {
    r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "name",
      "kind": "source",
      "endpoint": {"kind": "user_input", "input": "actor:greeter/name", "field_path": []}
    },
    {
      "id": "board_message",
      "kind": "sink",
      "endpoint": {"kind": "capability_argument", "capability": "post", "field_path": []}
    }
  ],
  "edges": [
    {"id": "name_stays_off_board", "from": "name", "to": "board_message", "label": "forbid"}
  ],
  "restrictions": []
}"#
}

#[test]
fn snapshot_rejects_traversal_and_enforces_budgets() {
    let mut snap = WorkspaceSnapshot::new();
    for bad in [
        "",
        "../secret.wodget",
        "a/../b.wodget",
        "/etc/passwd",
        "C:/Windows/win.ini",
        "a\\b.wodget",
        "bad\0name.wodget",
        "CON.wodget",
        "dir/NUL.txt",
        "a//b.wodget",
    ] {
        assert!(
            snap.set_file(bad, "x").is_err(),
            "should reject path `{bad}`"
        );
        assert!(
            snap.set_overlay(bad, "x").is_err(),
            "should reject overlay path `{bad}`"
        );
    }

    // Valid normalized relative path strips leading `./`.
    assert_eq!(snap.set_file("./app.wodget", "x").unwrap(), "app.wodget");

    // Overlay budget cap (4 MiB).
    let huge = "a".repeat(wodget::ide::MAX_OVERLAY_BYTES + 1);
    let err = snap.set_overlay("app.wodget", huge).unwrap_err();
    assert_eq!(err.code, "OVERLAY_BUDGET_EXCEEDED");

    // Max workspace file count cap (1,024).
    let mut many = WorkspaceSnapshot::new();
    for i in 0..wodget::ide::MAX_WORKSPACE_FILES {
        many.set_file(&format!("f{i}.wodget"), "x").unwrap();
    }
    let err = many.set_file("overflow.wodget", "x").unwrap_err();
    assert_eq!(err.code, "WORKSPACE_FILE_LIMIT");
}

#[test]
fn incremental_cache_avoids_reparsing_unchanged_files() {
    let mut snap = WorkspaceSnapshot::new();
    snap.set_file(
        "app.wodget",
        r#"app "Multi" {
  import { Badge } from "./ui/badge.wodget";
  layout workspace;
  actor main {
    state label: text = "ok";
    view { <section><Badge text={label}></Badge></section> }
  }
}
"#,
    )
    .unwrap();
    snap.set_file(
        "ui/badge.wodget",
        r#"module {
  export component Badge {
    prop text: text;
    view { <span>{text}</span> }
  }
}
"#,
    )
    .unwrap();
    snap.set_policy(
        Some("policy.json"),
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    snap.set_entry("app.wodget").unwrap();

    let mut engine = IdeEngine::new(snap);
    let d1 = engine.diagnose(true);
    assert!(d1.valid, "diagnostics: {:?}", d1.diagnostics);
    let stats1 = engine.cache_stats();
    assert_eq!(stats1.file_parse_misses, 2);

    // Edit only app.wodget; ui/badge.wodget must be a cache hit, NOT re-parsed.
    engine
        .snapshot_mut()
        .set_overlay(
            "app.wodget",
            r#"app "Multi Updated" {
  import { Badge } from "./ui/badge.wodget";
  layout workspace;
  actor main {
    state label: text = "changed";
    view { <section><Badge text={label}></Badge></section> }
  }
}
"#,
        )
        .unwrap();
    let d2 = engine.diagnose(true);
    assert!(d2.valid, "diagnostics: {:?}", d2.diagnostics);
    let stats2 = engine.cache_stats();
    // Only app.wodget missed; badge.wodget hit the SHA-256 cache.
    assert_eq!(stats2.file_parse_misses, stats1.file_parse_misses + 1);
    assert!(stats2.file_parse_hits > stats1.file_parse_hits);
}

#[test]
fn symbols_hover_navigation_references_and_rename() {
    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", hello_app()).unwrap();
    snap.set_policy(Some("policy.json"), hello_policy())
        .unwrap();
    snap.set_flow_contract(Some("flow.contract.json"), hello_contract_pass())
        .unwrap();
    snap.set_entry("app.wodget").unwrap();

    let mut engine = IdeEngine::new(snap);

    let summary = engine.workspace_summary();
    assert_eq!(summary.profile, "web-uix-1");
    assert_eq!(summary.actors, vec!["greeter", "reader"]);
    assert_eq!(summary.stores, vec!["board"]);
    assert_eq!(summary.capabilities, vec!["post"]);

    // Inspect symbol by name.
    let insp = engine
        .inspect_symbol(&SymbolQuery::Name {
            symbol: "greeter.count".into(),
        })
        .expect("greeter.count symbol");
    assert_eq!(insp.kind, "state");
    assert_eq!(insp.ty.as_deref(), Some("number"));
    assert_eq!(insp.owner.as_deref(), Some("greeter"));

    // Find references distinguishes Declaration, Write, Read.
    let refs = engine.find_references(&SymbolQuery::Name {
        symbol: "greeter.count".into(),
    });
    assert!(refs.iter().any(|r| r.kind == ReferenceKind::Declaration));
    assert!(refs.iter().any(|r| r.kind == ReferenceKind::Write));
    assert!(refs.iter().any(|r| r.kind == ReferenceKind::Read));

    // Find references for capability `post` distinguishes CapabilityInvoke.
    let post_refs = engine.find_references(&SymbolQuery::Name {
        symbol: "post".into(),
    });
    assert!(
        post_refs
            .iter()
            .any(|r| r.kind == ReferenceKind::CapabilityInvoke)
    );

    // Hover on `post` shows policy & flow-contract rule participation.
    let post_decl = engine
        .inspect_symbol(&SymbolQuery::Name {
            symbol: "post".into(),
        })
        .unwrap();
    let hov = engine
        .hover(
            &post_decl.declaration.file,
            post_decl.declaration.span.start_line,
            post_decl.declaration.span.start_col,
        )
        .expect("hover on post");
    assert!(hov.contents.contains("writes board.message"));
    assert!(
        hov.flow_contract_rules
            .contains(&"name_stays_off_board".to_owned())
    );

    // Go-to-definition from `invoke post(...)` line jumps to capability declaration.
    let invoke_ref = post_refs
        .iter()
        .find(|r| r.kind == ReferenceKind::CapabilityInvoke)
        .unwrap();
    let defs = engine.goto_definition(
        &invoke_ref.file,
        invoke_ref.span.start_line,
        invoke_ref.span.start_col,
    );
    assert_eq!(defs.len(), 1);
    assert_eq!(
        defs[0].span.start_line,
        post_decl.declaration.span.start_line
    );

    // Document & workspace symbols.
    let doc_syms = engine.document_symbols("app.wodget");
    assert!(
        doc_syms
            .iter()
            .any(|s| s.name == "greeter" && !s.children.is_empty())
    );
    let ws_syms = engine.workspace_symbols("greet");
    assert!(ws_syms.iter().any(|s| s.name == "greeter"));
    assert!(ws_syms.iter().any(|s| s.name == "greeting"));

    // Safe rename (dry_run) updates all references and reports 0 post-rename errors.
    let rename = engine
        .rename_symbol(
            &SymbolQuery::Name {
                symbol: "greeter.count".into(),
            },
            "clicks",
            true,
        )
        .expect("rename count -> clicks");
    assert_eq!(rename.post_rename_error_count, 0);
    assert!(
        rename
            .diffs
            .get("app.wodget")
            .unwrap()
            .contains("+    state clicks: number = 0;")
    );
    assert!(rename.updated_files["app.wodget"].contains("set clicks = clicks + 1;"));

    // Renaming `post` flags policy.json & flow.contract.json references.
    let cap_rename = engine
        .rename_symbol(
            &SymbolQuery::Name {
                symbol: "post".into(),
            },
            "publish_msg",
            true,
        )
        .expect("rename post");
    assert!(
        cap_rename
            .flagged_json_references
            .iter()
            .any(|f| f.file == "policy.json")
    );
    assert!(
        cap_rename
            .flagged_json_references
            .iter()
            .any(|f| f.file == "flow.contract.json")
    );
}

#[test]
fn completions_and_semantic_tokens_work_deterministically() {
    let mut snap = WorkspaceSnapshot::new();
    let src = r#"app "Comp" {
  layout workspace;
  style {
    .box {
      --accent: #112233;
      color: var(--accent);
    }
  }
  data board {
    message: text = "hi";
  }
  capability post writes board.message;
  actor a {
    uses post;
    reads board;
    state item: text = "";
    view {
      <section>
        <input type="text" bind:value={item}>
        <p>{board.message}</p>
      </section>
    }
  }
}
"#;
    snap.set_file("app.wodget", src).unwrap();
    let mut engine = IdeEngine::new(snap);

    // Semantic tokens include actor, store, capability, viewTag, keyword, string.
    let tokens = engine.semantic_tokens("app.wodget");
    assert!(
        tokens
            .iter()
            .any(|t| t.token_type == SemanticTokenType::Actor && t.text == "a")
    );
    assert!(
        tokens
            .iter()
            .any(|t| t.token_type == SemanticTokenType::Store && t.text == "board")
    );
    assert!(
        tokens
            .iter()
            .any(|t| t.token_type == SemanticTokenType::Capability && t.text == "post")
    );
    assert!(
        tokens
            .iter()
            .any(|t| t.token_type == SemanticTokenType::ViewTag && t.text == "input")
    );
    let delta = encode_lsp_delta(&tokens);
    assert!(!delta.is_empty());
    assert_eq!(delta.len() % 5, 0);

    // Store dot completion after `board.`
    let line_board = src
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("board.message"))
        .unwrap()
        .0
        + 1;
    let col_after_dot = src
        .lines()
        .nth(line_board - 1)
        .unwrap()
        .find("board.")
        .unwrap()
        + "board.".len()
        + 1;
    let dot_items = engine.completions("app.wodget", line_board, col_after_dot);
    assert!(
        dot_items
            .iter()
            .any(|c| c.label == "message" && c.kind == CompletionKind::Field)
    );

    // Tag attribute completion inside `<input `
    let line_input = src
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("<input "))
        .unwrap()
        .0
        + 1;
    let col_in_input = src
        .lines()
        .nth(line_input - 1)
        .unwrap()
        .find("type=")
        .unwrap()
        + 1;
    let attr_items = engine.completions("app.wodget", line_input, col_in_input);
    assert!(attr_items.iter().any(|c| c.label == "placeholder"));
    assert!(attr_items.iter().any(|c| c.label == "bind:value"));

    // CSS custom property completion after `--`
    let line_var = src
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("var(--accent)"))
        .unwrap()
        .0
        + 1;
    let col_var = src
        .lines()
        .nth(line_var - 1)
        .unwrap()
        .find("--accent")
        .unwrap()
        + 3;
    let css_items = engine.completions("app.wodget", line_var, col_var);
    assert!(
        css_items
            .iter()
            .any(|c| c.label == "--accent" && c.kind == CompletionKind::CssVariable)
    );
}

#[test]
fn quick_fix_inserts_missing_uses_and_format_source_is_idempotent() {
    let broken_uses = r#"app "NeedsUses" {
  layout workspace;
  data board {
    message: text = "";
  }
  capability post writes board.message;
  actor sender {
    state msg: text = "hi";
    action send() {
      invoke post(msg);
    }
    view {
      <button on:click={send()}>Send</button>
    }
  }
}
"#;
    let policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "sender": { "reads": [], "uses": ["post"] } }
}"#;
    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", broken_uses).unwrap();
    snap.set_policy(Some("policy.json"), policy).unwrap();
    snap.set_entry("app.wodget").unwrap();

    let mut engine = IdeEngine::new(snap);
    let diag = engine.diagnose(true);
    assert!(!diag.valid);
    let auth_diag = diag
        .diagnostics
        .iter()
        .find(|d| d.quick_fixes.iter().any(|f| f.title.contains("uses post")))
        .expect("expected quick fix to insert `uses post;`");

    let fix_idx = auth_diag
        .quick_fixes
        .iter()
        .position(|f| f.title.contains("uses post"))
        .unwrap();
    let applied = engine
        .apply_quick_fix("app.wodget", &auth_diag.code, fix_idx, false)
        .expect("apply quick fix");
    assert!(
        applied.diagnose.valid,
        "post-fix diagnostics: {:?}",
        applied.diagnose.diagnostics
    );
    assert!(applied.updated_files["app.wodget"].contains("uses post;"));

    // Formatter idempotency on .wodget and .json.
    let fmt1 = engine
        .format_source(&["app.wodget".into(), "policy.json".into()])
        .unwrap();
    assert_eq!(fmt1.len(), 2);
    engine
        .snapshot_mut()
        .set_overlay("app.wodget", fmt1[0].formatted.clone())
        .unwrap();
    let fmt2 = engine.format_source(&["app.wodget".into()]).unwrap();
    assert!(!fmt2[0].changed, "formatter must be idempotent");
}

#[test]
fn policy_and_dom_vocab_introspection_are_live_and_accurate() {
    let policy = r#"{
  "schema_version": 3,
  "records": {
    "SearchReq": { "query": "text" },
    "SearchRes": { "hits": { "list": "text" } }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "search": {
      "kind": "query",
      "input": { "record": "SearchReq" },
      "output": { "record": "SearchRes" },
      "binding": "search_api"
    }
  },
  "providers": {
    "search_api": { "transport": "json", "path": "/api/search" },
    "editor_host": { "transport": "host", "adapter": "document_editor" }
  },
  "actors": {
    "main": { "reads": [], "uses": ["search"] }
  }
}"#;
    let mut snap = WorkspaceSnapshot::new();
    snap.set_policy(Some("policy.json"), policy).unwrap();
    let engine = IdeEngine::new(snap);

    // Compact policy description omits expanded schemas.
    let compact = engine.describe_policy(None, None, None).unwrap();
    assert_eq!(compact.schema_version, 3);
    assert!(!compact.expanded);
    assert_eq!(compact.operations.len(), 1);
    assert!(compact.operations[0].input_schema.is_none());

    // Filtered policy description expands full record schemas.
    let expanded = engine.describe_policy(None, Some("search"), None).unwrap();
    assert!(expanded.expanded);
    assert!(
        expanded.operations[0]
            .input_schema
            .as_ref()
            .unwrap()
            .contains_key("SearchReq")
    );
    assert!(
        expanded.operations[0]
            .output_schema
            .as_ref()
            .unwrap()
            .contains_key("SearchRes")
    );

    // Adapter filter reports built-in host adapter boundaries and flow effect.
    let adapter = engine
        .describe_policy(None, None, Some("external_open"))
        .unwrap();
    assert_eq!(adapter.host_adapters.len(), 1);
    assert_eq!(
        adapter.host_adapters[0].flow_effect,
        "host_effect:external_open"
    );

    // DOM vocabulary queries backed by wodget-dom-vocab.
    let script_rep = engine.query_dom_vocab(Some("script"), None, None, DomVocabContext::Template);
    assert_eq!(script_rep.allowed, Some(false));
    assert_eq!(script_rep.namespace.as_deref(), Some("disallowed"));

    let a_href = engine.query_dom_vocab(
        Some("a"),
        Some("href"),
        Some("javascript:alert(1)"),
        DomVocabContext::Wfrm,
    );
    assert_eq!(a_href.allowed, Some(true));
    assert!(!a_href.attr_validation.as_ref().unwrap().allowed);
    assert_eq!(
        a_href.attr_validation.as_ref().unwrap().error.as_deref(),
        Some("UnsafeUrl")
    );

    let style_template = engine.query_dom_vocab(
        Some("div"),
        Some("style"),
        Some("--gap:8px"),
        DomVocabContext::Template,
    );
    assert!(!style_template.attr_validation.unwrap().allowed);

    let style_wfrm = engine.query_dom_vocab(
        Some("div"),
        Some("style"),
        Some("--gap:8px"),
        DomVocabContext::Wfrm,
    );
    assert!(style_wfrm.attr_validation.unwrap().allowed);

    let cid_adopt = engine.query_dom_vocab(
        Some("input"),
        Some("data-wodget-cid"),
        Some("a0/0"),
        DomVocabContext::SsrAdopt,
    );
    assert!(cid_adopt.attr_validation.unwrap().allowed);
    assert_eq!(cid_adopt.void_element, Some(true));
}

#[test]
fn flow_endpoints_check_and_witness_explanations_cover_value_control_occurrence_and_relay() {
    // 1. Value leak via shared store relay across two actors.
    let relay_app = r#"app "RelayLeak" {
  layout workspace;
  data staging {
    secret: text = "";
  }
  data public_board {
    msg: text = "";
  }
  capability write_staging writes staging.secret;
  capability publish writes public_board.msg;
  actor intake {
    uses write_staging;
    state ssn: text = "";
    action save() {
      invoke write_staging(ssn);
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <button on:click={save()}>Save</button>
      </section>
    }
  }
  actor broadcaster {
    reads staging;
    uses publish;
    action broadcast() {
      invoke publish(staging.secret);
    }
    view {
      <button on:click={broadcast()}>Broadcast</button>
    }
  }
}
"#;
    let relay_policy = r#"{
  "schema_version": 3,
  "data": {
    "staging": { "fields": { "secret": "text" } },
    "public_board": { "fields": { "msg": "text" } }
  },
  "capabilities": {
    "write_staging": { "store": "staging", "field": "secret" },
    "publish": { "store": "public_board", "field": "msg" }
  },
  "actors": {
    "intake": { "reads": [], "uses": ["write_staging"] },
    "broadcaster": { "reads": ["staging"], "uses": ["publish"] }
  }
}"#;
    let relay_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}
    },
    {
      "id": "staging_sink",
      "kind": "sink",
      "endpoint": {"kind": "capability_argument", "capability": "write_staging", "field_path": []}
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "ssn_confined_to_staging",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["staging_sink"]
    }
  ]
}"#;

    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", relay_app).unwrap();
    snap.set_policy(Some("policy.json"), relay_policy).unwrap();
    snap.set_flow_contract(Some("flow.contract.json"), relay_contract)
        .unwrap();
    snap.set_entry("app.wodget").unwrap();

    let mut engine = IdeEngine::new(snap);

    // Enumerate endpoints.
    let endpoints = engine
        .list_flow_endpoints(FlowEndpointFilter::All)
        .expect("list endpoints");
    assert_eq!(endpoints.schema_version, 2);
    assert!(
        endpoints
            .endpoints
            .iter()
            .any(|e| e.endpoint_kind == "user_input")
    );
    assert!(
        endpoints
            .endpoints
            .iter()
            .any(|e| e.endpoint_kind == "capability_occurrence")
    );
    assert!(
        endpoints
            .endpoints
            .iter()
            .any(|e| e.endpoint_kind == "host_effect")
    );

    // Check flow contract detects violation.
    let check = engine.check_flow_contract(true).expect("check contract");
    assert!(!check.passed);
    assert_eq!(check.rules.len(), 1);
    assert_eq!(check.rules[0].status, "violated");
    assert_eq!(check.rules[0].dependency.as_deref(), Some("value"));
    assert_eq!(check.contract_identity.len(), 64);

    // Explain witness extracts exact relay chain and remediations.
    let exp = engine
        .explain_flow_violation("ssn_confined_to_staging", Some("ssn"))
        .expect("explain violation");
    assert_eq!(exp.status, "violated");
    assert_eq!(exp.dependency.as_deref(), Some("value"));
    assert_eq!(exp.classification.as_deref(), Some("payload"));
    assert!(!exp.hops.is_empty());
    assert!(
        exp.hops
            .iter()
            .any(|h| h.to_place.contains("store:staging.secret")),
        "expected store relay hop in {:?}",
        exp.hops
    );
    assert!(exp.remediations.iter().any(|r| r.kind == "code_change"));
    assert!(exp.remediations.iter().any(|r| r.json_snippet.is_some()));

    // 2. Control-flow / capability_occurrence violation when branching on `ssn`.
    let control_app = r#"app "ControlOcc" {
  layout workspace;
  data board {
    flag: text = "";
  }
  capability ping writes board.flag;
  actor intake {
    uses ping;
    state ssn: text = "";
    action submit() {
      if (ssn == "secret") {
        invoke ping("triggered");
      }
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <button on:click={submit()}>Go</button>
      </section>
    }
  }
}
"#;
    let control_policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "flag": "text" } } },
  "capabilities": { "ping": { "store": "board", "field": "flag" } },
  "actors": { "intake": { "reads": [], "uses": ["ping"] } }
}"#;
    let control_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}
    },
    {
      "id": "ping_occ",
      "kind": "sink",
      "endpoint": {"kind": "capability_occurrence", "capability": "ping"}
    }
  ],
  "edges": [
    {"id": "no_ping_occurrence", "from": "ssn", "to": "ping_occ", "label": "forbid"}
  ],
  "restrictions": []
}"#;
    let mut c_snap = WorkspaceSnapshot::new();
    c_snap.set_file("app.wodget", control_app).unwrap();
    c_snap
        .set_policy(Some("policy.json"), control_policy)
        .unwrap();
    c_snap
        .set_flow_contract(Some("flow.contract.json"), control_contract)
        .unwrap();
    c_snap.set_entry("app.wodget").unwrap();

    let mut c_engine = IdeEngine::new(c_snap);
    let c_exp = c_engine
        .explain_flow_violation("no_ping_occurrence", None)
        .expect("explain control occurrence violation");
    assert_eq!(c_exp.status, "violated");
    assert_eq!(c_exp.dependency.as_deref(), Some("control"));
    assert_eq!(
        c_exp.classification.as_deref(),
        Some("capability_occurrence")
    );
    assert!(c_exp.hops.iter().any(|h| h.dependency == "control"));
}

#[test]
fn compile_summary_and_mcp_resources_work_deterministically() {
    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", hello_app()).unwrap();
    snap.set_policy(Some("policy.json"), hello_policy())
        .unwrap();
    snap.set_flow_contract(Some("flow.contract.json"), hello_contract_pass())
        .unwrap();
    snap.set_entry("app.wodget").unwrap();

    let mut engine = IdeEngine::new(snap);

    let wasm_iso = engine
        .compile_summary(CompileTarget::Wasm, true)
        .expect("wasm isolated compile_summary");
    assert_eq!(wasm_iso.actors, vec!["greeter", "reader"]);
    assert!(wasm_iso.per_actor_isolation);
    assert!(wasm_iso.relay_edge_count >= 1);
    assert!(wasm_iso.total_bundle_bytes > 0);
    assert_eq!(wasm_iso.wfrm_abi_version, 1);
    assert_eq!(wasm_iso.dom_vocab_abi_version, 1);
    assert_eq!(wasm_iso.fetch_profile.status, "applicable_conditional");
    assert!(!wasm_iso.fetch_profile.ses_required);
    assert_eq!(wasm_iso.flow_contract_status, "checked");

    let web_sum = engine
        .compile_summary(CompileTarget::Web, false)
        .expect("web compile_summary");
    assert_eq!(web_sum.actors, vec!["greeter", "reader"]);
    assert!(web_sum.total_bundle_bytes > 0);
    assert!(web_sum.fetch_profile.ses_required);

    // Compiler-generated MCP resources & prompts.
    let resources = list_resources();
    assert!(resources.iter().any(|r| r.uri == "wodget://docs/overview"));
    assert!(
        resources
            .iter()
            .any(|r| r.uri == "wodget://docs/dom-vocabulary")
    );
    for uri in [
        "wodget://docs/overview",
        "wodget://docs/flow-contracts",
        "wodget://docs/dom-vocabulary",
        "wodget://docs/capabilities",
        "wodget://errors/index",
        "wodget://errors/FLOW_CONTRACT_VIOLATION",
        "wodget://examples/hello",
        "wodget://examples/layout-slots",
    ] {
        let content = read_resource(uri).unwrap_or_else(|e| panic!("failed {uri}: {e}"));
        assert!(!content.text.is_empty());
    }

    let prompts = list_prompts();
    assert!(prompts.iter().any(|p| p.name == "wodget_build_app"));
    let prompt = get_prompt(
        "wodget_build_app",
        &BTreeMap::from([("goal".into(), "Create a confined intake app".into())]),
    )
    .unwrap();
    assert!(
        prompt.messages[0]
            .content
            .contains("explain_flow_violation")
    );
}

fn line_col_of(source: &str, needle: &str) -> (usize, usize) {
    let idx = source
        .find(needle)
        .unwrap_or_else(|| panic!("needle `{needle}` not found"));
    let prefix = &source[..idx];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let line_start = prefix.rfind('\n').map_or(0, |p| p + 1);
    let col = source[line_start..idx].chars().count() + 1;
    (line, col)
}

#[test]
fn item1_and_item_c_flow_prep_counts_bounded_and_witness_parity() {
    // 1. Compare FlowPrepCounts for 1 vs 6 violated single-source inline allow_only rules:
    //    site_collections and graph_lowerings must be constant/bounded (not O(V)), and 0 on
    //    repeated identical diagnose() cache hits.
    let multi_source_app = r#"app "SixViolations" {
  layout workspace;
  record Payload {
    f1: text;
    f2: text;
    f3: text;
    f4: text;
    f5: text;
    f6: text;
    safe: text;
  }
  record Ack { ok: bool; }
  capability send mutation(Payload) -> Ack;
  actor intake {
    uses send;
    state s1: text = "";
    state s2: text = "";
    state s3: text = "";
    state s4: text = "";
    state s5: text = "";
    state s6: text = "";
    action go() {
      let _r = await send(Payload { f1: s1, f2: s2, f3: s3, f4: s4, f5: s5, f6: s6, safe: "ok" });
    }
    view {
      <section>
        <input input="s1" bind:value={s1}>
        <input input="s2" bind:value={s2}>
        <input input="s3" bind:value={s3}>
        <input input="s4" bind:value={s4}>
        <input input="s5" bind:value={s5}>
        <input input="s6" bind:value={s6}>
        <button on:click={go()}>Go</button>
      </section>
    }
  }
}
"#;
    let multi_policy = r#"{
  "schema_version": 3,
  "records": {
    "Payload": {
      "f1": "text", "f2": "text", "f3": "text",
      "f4": "text", "f5": "text", "f6": "text", "safe": "text"
    },
    "Ack": { "ok": "bool" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "send": {
      "kind": "mutation",
      "input": { "record": "Payload" },
      "output": { "record": "Ack" },
      "binding": "api"
    }
  },
  "providers": { "api": { "transport": "json", "path": "/api/send" } },
  "actors": { "intake": { "reads": [], "uses": ["send"] } }
}"#;

    let make_contract = |n: usize| -> String {
        let mut nodes = vec![json!({
            "id": "allow_safe",
            "kind": "sink",
            "endpoint": { "kind": "capability_argument", "capability": "send", "field_path": ["safe"] }
        })];
        let mut restrictions = Vec::new();
        for i in 1..=n {
            nodes.push(json!({
                "id": format!("src_{i}"),
                "kind": "source",
                "endpoint": { "kind": "user_input", "input": format!("actor:intake/s{i}"), "field_path": [] }
            }));
            restrictions.push(json!({
                "id": format!("rule_{i}"),
                "from": format!("src_{i}"),
                "label": "allow_only",
                "allow": ["allow_safe"]
            }));
        }
        json!({
            "schema_version": 2,
            "nodes": nodes,
            "edges": [],
            "restrictions": restrictions
        })
        .to_string()
    };

    let mut snap1 = WorkspaceSnapshot::new();
    snap1.set_file("app.wodget", multi_source_app).unwrap();
    snap1.set_policy(Some("policy.json"), multi_policy).unwrap();
    snap1
        .set_flow_contract(Some("flow.contract.json"), make_contract(1))
        .unwrap();
    snap1.set_entry("app.wodget").unwrap();
    let mut eng1 = IdeEngine::new(snap1);

    reset_flow_prep_counts();
    let d1 = eng1.diagnose(true);
    let counts1 = flow_prep_counts();
    assert_eq!(
        d1.diagnostics
            .iter()
            .filter(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .count(),
        1
    );

    let mut snap6 = WorkspaceSnapshot::new();
    snap6.set_file("app.wodget", multi_source_app).unwrap();
    snap6.set_policy(Some("policy.json"), multi_policy).unwrap();
    snap6
        .set_flow_contract(Some("flow.contract.json"), make_contract(6))
        .unwrap();
    snap6.set_entry("app.wodget").unwrap();
    let mut eng6 = IdeEngine::new(snap6);

    reset_flow_prep_counts();
    let d6 = eng6.diagnose(true);
    let counts6 = flow_prep_counts();
    let vio6: Vec<_> = d6
        .diagnostics
        .iter()
        .filter(|d| d.code == "FLOW_CONTRACT_VIOLATION")
        .collect();
    assert_eq!(vio6.len(), 6);
    assert!(
        vio6.iter()
            .all(|d| d.quick_fixes.iter().any(|f| f.kind == "quickfix")),
        "every single-source inline violation must still receive its exact narrow quick fix"
    );
    assert_eq!(
        counts6.site_collections, counts1.site_collections,
        "site_collections must be constant (1 vs 6 violations): 1={counts1:?}, 6={counts6:?}"
    );
    assert_eq!(
        counts6.graph_lowerings, counts1.graph_lowerings,
        "graph_lowerings must be constant (1 vs 6 violations): 1={counts1:?}, 6={counts6:?}"
    );

    // Repeated identical diagnose() hits cache with 0 site collections and 0 graph lowerings.
    reset_flow_prep_counts();
    let d6_cached = eng6.diagnose(true);
    let counts_cached = flow_prep_counts();
    assert_eq!(d6_cached.error_count, d6.error_count);
    assert_eq!(counts_cached.site_collections, 0);
    assert_eq!(counts_cached.graph_lowerings, 0);

    // 2. Source/policy/contract edits in one session + transient overlay isolation + mixed
    //    passed/violated/grouped/unsupported parity with explain_flow_violation.
    let mixed_contract = json!({
        "schema_version": 2,
        "nodes": [
            { "id": "src_1", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/s1", "field_path": [] } },
            { "id": "src_2", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/s2", "field_path": [] } },
            { "id": "src_3", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/s3", "field_path": [] } },
            { "id": "src_4", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/s4", "field_path": [] } },
            { "id": "allow_f1", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "send", "field_path": ["f1"] } },
            { "id": "allow_safe", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "send", "field_path": ["safe"] } }
        ],
        "edges": [],
        "restrictions": [
            { "id": "pass_rule", "from": "src_1", "label": "allow_only", "allow": ["allow_f1"] },
            { "id": "single_vio", "from": "src_2", "label": "allow_only", "allow": ["allow_safe"] },
            { "id": "grouped_vio", "from": ["src_3", "src_4"], "label": "allow_only", "allow": ["allow_safe"] }
        ]
    })
    .to_string();

    // Transient overlay does NOT mutate underlying snapshot.
    let before_contract = eng6
        .snapshot()
        .effective_flow_contract()
        .unwrap()
        .to_owned();
    let spec_res = eng6
        .diagnose_with_overlays(None, None, None, Some(&mixed_contract), true)
        .expect("transient diagnose_with_overlays");
    assert_eq!(
        eng6.snapshot().effective_flow_contract(),
        Some(before_contract.as_str()),
        "transient overlay must not mutate session snapshot"
    );
    let spec_vios: Vec<_> = spec_res
        .diagnostics
        .iter()
        .filter(|d| d.code == "FLOW_CONTRACT_VIOLATION")
        .collect();
    assert_eq!(spec_vios.len(), 3, "1 single + 2 grouped = 3 violations");
    // Only `single_vio` receives a flow quick fix; grouped violations do not!
    assert_eq!(
        spec_vios
            .iter()
            .filter(|d| d.quick_fixes.iter().any(|f| f.kind == "quickfix"))
            .count(),
        1
    );

    // Commit mixed contract in-session, verify parity with explain_flow_violation.
    eng6.snapshot_mut()
        .set_flow_contract_overlay(mixed_contract)
        .unwrap();
    let exp_single = eng6
        .explain_flow_violation("single_vio", Some("src_2"))
        .unwrap();
    assert_eq!(exp_single.status, "violated");
    assert_eq!(exp_single.classification.as_deref(), Some("payload"));
    let exp_pass = eng6
        .explain_flow_violation("pass_rule", Some("src_1"))
        .unwrap();
    assert_eq!(exp_pass.status, "passed");

    // 3. Apply narrow single-field fix on `single_vio`, confirm sibling `f3` remains disallowed!
    let single_diag = eng6
        .diagnose(true)
        .diagnostics
        .into_iter()
        .find(|d| {
            d.code == "FLOW_CONTRACT_VIOLATION"
                && d.quick_fixes.iter().any(|f| f.kind == "quickfix")
        })
        .expect("single_vio diagnostic");
    let fix_idx = single_diag
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix")
        .unwrap();
    let fixed_single = eng6
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&single_diag.diagnostic_id),
            fix_idx,
            false,
        )
        .expect("apply narrow fix");
    let parsed_after = flow_contract::parse(&fixed_single.updated_files["flow.contract.json"])
        .expect("updated contract parses");
    assert!(parsed_after.nodes().iter().any(|n| {
        n.endpoint
            == Endpoint::CapabilityArgument {
                capability: "send".into(),
                field_path: vec![Segment::Field("f2".into())],
            }
    }));
    // Route `s2` into untouched sibling `f3` -> `single_vio` MUST violate again!
    let sibling_src = multi_source_app.replace("f3: s3", "f3: s2");
    eng6.snapshot_mut()
        .set_overlay("app.wodget", sibling_src)
        .unwrap();
    let exp_sibling = eng6
        .explain_flow_violation("single_vio", Some("src_2"))
        .unwrap();
    assert_eq!(
        exp_sibling.status, "violated",
        "untouched sibling field f3 must remain disallowed for src_2"
    );

    // 4. Occurrence-only with NO existing allowance (`allow: []`).
    let occ_app = r#"app "OccNoAllow" {
  layout workspace;
  data board { flag: text = ""; }
  capability ping writes board.flag;
  actor intake {
    uses ping;
    state ssn: text = "";
    action go() {
      if (ssn == "secret") { invoke ping("hit"); }
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <button on:click={go()}>Go</button>
      </section>
    }
  }
}
"#;
    let occ_policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "flag": "text" } } },
  "capabilities": { "ping": { "store": "board", "field": "flag" } },
  "actors": { "intake": { "reads": [], "uses": ["ping"] } }
}"#;
    let occ_contract = r#"{
  "schema_version": 2,
  "nodes": [
    { "id": "ssn", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] } }
  ],
  "edges": [],
  "restrictions": [
    { "id": "confine_ssn", "from": "ssn", "label": "allow_only", "allow": [] }
  ]
}"#;
    let mut occ_snap = WorkspaceSnapshot::new();
    occ_snap.set_file("app.wodget", occ_app).unwrap();
    occ_snap
        .set_policy(Some("policy.json"), occ_policy)
        .unwrap();
    occ_snap
        .set_flow_contract(Some("flow.contract.json"), occ_contract)
        .unwrap();
    occ_snap.set_entry("app.wodget").unwrap();
    let mut occ_eng = IdeEngine::new(occ_snap);
    let occ_diag = occ_eng
        .diagnose(true)
        .diagnostics
        .into_iter()
        .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
        .unwrap();
    let occ_fix_idx = occ_diag
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix")
        .expect("occurrence-only with allow: [] must get narrow occurrence fix");
    let occ_applied = occ_eng
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&occ_diag.diagnostic_id),
            occ_fix_idx,
            false,
        )
        .unwrap();
    assert!(occ_applied.diagnose.valid);
    let parsed_occ =
        flow_contract::parse(&occ_applied.updated_files["flow.contract.json"]).unwrap();
    assert!(parsed_occ.nodes().iter().any(|n| {
        n.endpoint
            == Endpoint::CapabilityOccurrence {
                capability: "ping".into(),
            }
    }));
}

#[test]
fn item2_item3_and_item_b_cross_module_rename_disambiguation_and_capture() {
    // 1. Cross-module direct import & re-export rename preserving comments/strings.
    let mut mod_snap = WorkspaceSnapshot::new();
    mod_snap
        .set_file(
            "ui/badge.wodget",
            "module {\n  export component Badge {\n    prop text: text;\n    view { <span>{text}</span> }\n  }\n}\n",
        )
        .unwrap();
    mod_snap
        .set_file(
            "ui/index.wodget",
            "module {\n  export { Badge } from \"./badge.wodget\";\n}\n",
        )
        .unwrap();
    mod_snap
        .set_file(
            "ui/card.wodget",
            "module {\n  import { Badge } from \"./badge.wodget\";\n  // </Badge>\n  export component Card {\n    prop label: text;\n    view {\n      <div><Badge text={label}></Badge><p>{\"</Badge>\"}</p></div>\n    }\n  }\n}\n",
        )
        .unwrap();
    mod_snap
        .set_file(
            "app.wodget",
            "app \"CrossMod\" {\n  import { Badge } from \"./ui/index.wodget\";\n  import { Card } from \"./ui/card.wodget\";\n  layout workspace;\n  actor main {\n    state s: text = \"</Badge>\";\n    view { <section><Badge text={s}></Badge><Card label={s}></Card></section> }\n  }\n}\n",
        )
        .unwrap();
    mod_snap
        .set_policy(
            Some("policy.json"),
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap();
    mod_snap.set_entry("app.wodget").unwrap();
    let mut mod_eng = IdeEngine::new(mod_snap);
    let mod_ren = mod_eng
        .rename_symbol(
            &SymbolQuery::Name {
                symbol: "Badge".into(),
            },
            "Pill",
            false,
        )
        .expect("cross-module Badge -> Pill");
    assert_eq!(mod_ren.post_rename_error_count, 0);
    assert!(mod_ren.updated_files["ui/badge.wodget"].contains("export component Pill"));
    assert!(mod_ren.updated_files["ui/index.wodget"].contains("export { Pill }"));
    assert!(mod_ren.updated_files["ui/card.wodget"].contains("<Pill text={label}></Pill>"));
    assert!(mod_ren.updated_files["ui/card.wodget"].contains("// </Badge>"));
    assert!(mod_ren.updated_files["app.wodget"].contains("state s: text = \"</Badge>\";"));
    assert!(mod_ren.updated_files["app.wodget"].contains("<Pill text={s}></Pill>"));

    // 2. Two records / two stores / actor same-name disambiguation, ambiguous short-name, and collision rejection.
    let disambig_src = r#"app "Disambig" {
  layout workspace;
  record RecA { label: text; existing: text; }
  record RecB { label: text; }
  data st_a { label: text = "a"; }
  data st_b { label: text = "b"; }
  capability w_a writes st_a.label;
  capability w_b writes st_b.label;
  actor a1 {
    reads st_a, st_b;
    uses w_a, w_b;
    state ra: RecA = { label: "1", existing: "e" };
    state rb: RecB = { label: "2" };
    state label: text = "3";
    action run() {
      invoke w_a(st_a.label);
      invoke w_b(st_b.label);
    }
    view {
      <section>
        <p>{ra.label}</p>
        <p>{rb.label}</p>
        <p>{st_a.label}</p>
        <p>{st_b.label}</p>
        <p>{label}</p>
      </section>
    }
  }
}
"#;
    let disambig_pol = r#"{
  "schema_version": 3,
  "data": { "st_a": { "fields": { "label": "text" } }, "st_b": { "fields": { "label": "text" } } },
  "capabilities": {
    "w_a": { "store": "st_a", "field": "label" },
    "w_b": { "store": "st_b", "field": "label" }
  },
  "actors": { "a1": { "reads": ["st_a", "st_b"], "uses": ["w_a", "w_b"] } }
}"#;
    let mut dsnap = WorkspaceSnapshot::new();
    dsnap.set_file("app.wodget", disambig_src).unwrap();
    dsnap.set_policy(Some("policy.json"), disambig_pol).unwrap();
    dsnap.set_entry("app.wodget").unwrap();
    let mut deng = IdeEngine::new(dsnap);

    assert_eq!(
        deng.rename_symbol(
            &SymbolQuery::Name {
                symbol: "label".into()
            },
            "caption",
            false
        )
        .unwrap_err()
        .code,
        "AMBIGUOUS_SYMBOL"
    );
    assert_eq!(
        deng.rename_symbol(
            &SymbolQuery::Name {
                symbol: "RecA.label".into()
            },
            "existing",
            false
        )
        .unwrap_err()
        .code,
        "RENAME_COLLISION"
    );
    let rec_ren = deng
        .rename_symbol(
            &SymbolQuery::Name {
                symbol: "RecA.label".into(),
            },
            "caption",
            true,
        )
        .unwrap();
    assert_eq!(rec_ren.post_rename_error_count, 0);
    assert!(rec_ren.updated_files["app.wodget"].contains("<p>{ra.caption}</p>"));
    assert!(rec_ren.updated_files["app.wodget"].contains("<p>{rb.label}</p>"));
    assert!(rec_ren.updated_files["app.wodget"].contains("<p>{st_a.label}</p>"));
    assert!(rec_ren.updated_files["app.wodget"].contains("<p>{label}</p>"));

    // 3. Item B: bidirectional capture (`step -> count` dry_run true/false, `count -> step`,
    //    nested locals, lambda/loop binding, disjoint scope, safe rename, unshadowing).
    let cap_src = r#"app "BiCapture" {
  layout workspace;
  record Num { val: number; }
  capability cmp mutation(Num) -> Num;
  actor demo {
    uses cmp;
    state count: number = 0;
    state offset: number = 10;
    state nums: list<number> = [1, 2];
    derive mapped: list<number> = map(nums, n => n + offset);
    action add(step: number) {
      set count = count + step;
    }
    action nested(base: number) {
      let outer_v = await cmp(Num { val: base });
      if (base > 0) {
        let inner_v = await cmp(outer_v);
        set count = outer_v.val + inner_v.val;
      }
    }
    action loop_act() {
      for item in nums limit 10 {
        set count = count + item + offset;
      }
    }
    action other(y: number) {
      set count = count + y;
    }
    action shadow(count: number) {
      set count = count + 1;
    }
    view { <p>{count}</p> }
  }
}
"#;
    let cap_pol = r#"{
  "schema_version": 3,
  "records": { "Num": { "val": "number" } },
  "data": {},
  "capabilities": {},
  "operations": { "cmp": { "kind": "mutation", "input": { "record": "Num" }, "output": { "record": "Num" }, "binding": "c" } },
  "providers": { "c": { "transport": "json", "path": "/api/c" } },
  "actors": { "demo": { "reads": [], "uses": ["cmp"] } }
}"#;
    let mut csnap = WorkspaceSnapshot::new();
    csnap.set_file("app.wodget", cap_src).unwrap();
    csnap.set_policy(Some("policy.json"), cap_pol).unwrap();
    csnap.set_entry("app.wodget").unwrap();
    let mut ceng = IdeEngine::new(csnap);
    // `action shadow(count: number)` intentionally starts with 1 DUPLICATE shadowing diagnostic
    // so we can verify unshadowing resolves it cleanly to 0 errors.
    let pre_diag = ceng.diagnose(true);
    assert_eq!(
        pre_diag.error_count, 1,
        "expected only the shadow error: {:?}",
        pre_diag.diagnostics
    );

    let (sl, sc) = line_col_of(cap_src, "add(step:");
    let step_q = SymbolQuery::Position {
        file: "app.wodget".into(),
        line: sl,
        column: sc + "add(".len(),
    };
    assert_eq!(
        ceng.rename_symbol(&step_q, "count", true).unwrap_err().code,
        "RENAME_COLLISION"
    );
    assert_eq!(
        ceng.rename_symbol(&step_q, "count", false)
            .unwrap_err()
            .code,
        "RENAME_COLLISION"
    );
    assert_eq!(
        ceng.rename_symbol(
            &SymbolQuery::Name {
                symbol: "demo.count".into()
            },
            "step",
            false
        )
        .unwrap_err()
        .code,
        "RENAME_COLLISION"
    );
    let (il, ic) = line_col_of(cap_src, "let inner_v =");
    assert_eq!(
        ceng.rename_symbol(
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: il,
                column: ic + "let ".len(),
            },
            "outer_v",
            false
        )
        .unwrap_err()
        .code,
        "RENAME_COLLISION"
    );
    let (ll, lc) = line_col_of(cap_src, "n => n + offset");
    assert_eq!(
        ceng.rename_symbol(
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: ll,
                column: lc,
            },
            "offset",
            false
        )
        .unwrap_err()
        .code,
        "RENAME_COLLISION"
    );
    let (fl, fc) = line_col_of(cap_src, "for item in");
    assert_eq!(
        ceng.rename_symbol(
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: fl,
                column: fc + "for ".len(),
            },
            "offset",
            false
        )
        .unwrap_err()
        .code,
        "RENAME_COLLISION"
    );
    assert_eq!(ceng.snapshot().effective_file("app.wodget"), Some(cap_src));

    // Unshadowing (`shadow(count)` -> `delta`) resolves the pre-existing shadowing error to 0 errors!
    let (shl, shc) = line_col_of(cap_src, "shadow(count:");
    let unshadow = ceng
        .rename_symbol(
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: shl,
                column: shc + "shadow(".len(),
            },
            "delta",
            false,
        )
        .expect("unshadowing rename count -> delta");
    assert_eq!(unshadow.post_rename_error_count, 0);
    assert!(unshadow.updated_files["app.wodget"].contains("action shadow(delta: number)"));
    assert!(unshadow.updated_files["app.wodget"].contains("set count = delta + 1;"));

    // Now disjoint-scope (`other(y)` -> `step`) and safe param (`step` -> `amount`) both keep 0 errors!
    let cur_cap = ceng
        .snapshot()
        .effective_file("app.wodget")
        .unwrap()
        .to_owned();
    let (yl, yc) = line_col_of(&cur_cap, "other(y:");
    let disjoint = ceng
        .rename_symbol(
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: yl,
                column: yc + "other(".len(),
            },
            "step",
            true,
        )
        .expect("disjoint scope y -> step");
    assert_eq!(disjoint.post_rename_error_count, 0);

    let safe_param = ceng
        .rename_symbol(&step_q, "amount", true)
        .expect("safe rename step -> amount");
    assert_eq!(safe_param.post_rename_error_count, 0);
    assert!(safe_param.updated_files["app.wodget"].contains("set count = count + amount;"));
}

#[test]
fn item5_skipped_checks_missing_malformed_policy_entry_and_library_only() {
    // 1. Missing policy
    let mut snap_no_pol = WorkspaceSnapshot::new();
    snap_no_pol.set_file("app.wodget", hello_app()).unwrap();
    snap_no_pol.set_entry("app.wodget").unwrap();
    let res_no_pol = IdeEngine::new(snap_no_pol).diagnose(true);
    assert!(!res_no_pol.valid);
    assert!(!res_no_pol.semantic_checks_run);
    assert!(
        res_no_pol
            .checks_skipped
            .contains(&"semantic_and_policy_checks".to_owned())
    );
    assert!(
        res_no_pol
            .diagnostics
            .iter()
            .any(|d| d.code == "POLICY_MISSING")
    );

    // 2. Malformed policy
    let mut snap_bad_pol = WorkspaceSnapshot::new();
    snap_bad_pol.set_file("app.wodget", hello_app()).unwrap();
    snap_bad_pol
        .set_policy(Some("policy.json"), "{ invalid json")
        .unwrap();
    snap_bad_pol.set_entry("app.wodget").unwrap();
    let res_bad_pol = IdeEngine::new(snap_bad_pol).diagnose(true);
    assert!(!res_bad_pol.valid);
    assert!(!res_bad_pol.semantic_checks_run);
    assert!(
        res_bad_pol
            .checks_skipped
            .contains(&"semantic_and_policy_checks".to_owned())
    );

    // 3. Missing entry (empty workspace)
    let res_empty = IdeEngine::new(WorkspaceSnapshot::new()).diagnose(true);
    assert!(!res_empty.valid);
    assert!(!res_empty.semantic_checks_run);
    assert!(
        res_empty
            .diagnostics
            .iter()
            .any(|d| d.code == "ENTRY_MISSING")
    );
    assert!(res_empty.checks_skipped.contains(&"module_link".to_owned()));

    // 4. Library-only workspace
    let mut snap_lib = WorkspaceSnapshot::new();
    snap_lib
        .set_file(
            "ui/pill.wodget",
            "module {\n  export component Pill {\n    prop label: text;\n    view { <span>{label}</span> }\n  }\n}\n",
        )
        .unwrap();
    let res_lib = IdeEngine::new(snap_lib).diagnose(true);
    assert!(res_lib.valid, "library-only workspace should be valid");
    assert!(!res_lib.semantic_checks_run);
    assert!(
        res_lib
            .checks_skipped
            .contains(&"policy_and_app_checks".to_owned())
    );
    assert!(
        !res_lib
            .diagnostics
            .iter()
            .any(|d| d.code == "POLICY_MISSING")
    );
}

#[test]
fn item7_targeted_quick_fix_by_diagnostic_id_ambiguity_staleness_and_legacy() {
    let dup_app = r#"app "DupQuickFix" {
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

    let initial = eng.diagnose(true);
    let typo_diags: Vec<_> = initial
        .diagnostics
        .iter()
        .filter(|d| {
            d.quick_fixes
                .iter()
                .any(|f| f.title == "Replace `fetch_item` with `fetch_items`")
        })
        .collect();
    assert_eq!(
        typo_diags.len(),
        2,
        "diagnostics: {:?}",
        initial.diagnostics
    );
    assert_eq!(typo_diags[0].code, typo_diags[1].code);
    assert_ne!(typo_diags[0].diagnostic_id, typo_diags[1].diagnostic_id);

    // 1. Omitted diagnostic_id is rejected as AMBIGUOUS_DIAGNOSTIC listing candidate IDs.
    let ambig_err = eng
        .apply_quick_fix("app.wodget", &typo_diags[0].code, 0, true)
        .unwrap_err();
    assert_eq!(ambig_err.code, "AMBIGUOUS_DIAGNOSTIC");
    assert!(ambig_err.message.contains(&typo_diags[0].diagnostic_id));
    assert!(ambig_err.message.contains(&typo_diags[1].diagnostic_id));

    // 2. Invalid fix_index rejected as QUICK_FIX_NOT_FOUND.
    let bad_idx = eng
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&typo_diags[1].diagnostic_id),
            99,
            true,
        )
        .unwrap_err();
    assert_eq!(bad_idx.code, "QUICK_FIX_NOT_FOUND");

    // 3. Target ONLY the second diagnostic by diagnostic_id!
    let fix_idx = typo_diags[1]
        .quick_fixes
        .iter()
        .position(|f| f.title == "Replace `fetch_item` with `fetch_items`")
        .unwrap();
    let second_applied = eng
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&typo_diags[1].diagnostic_id),
            fix_idx,
            false,
        )
        .expect("apply second diagnostic quick fix");
    assert!(
        second_applied.updated_files["app.wodget"]
            .contains("resource r1: Res = fetch_item(Req { q: \"a\" });")
    );
    assert!(
        second_applied.updated_files["app.wodget"]
            .contains("resource r2: Res = fetch_items(Req { q: \"b\" });")
    );

    // 4. Stale diagnostic_id after edit is rejected as STALE_DIAGNOSTIC.
    let stale_err = eng
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&typo_diags[0].diagnostic_id),
            0,
            true,
        )
        .unwrap_err();
    assert_eq!(stale_err.code, "STALE_DIAGNOSTIC");

    // 5. Now only ONE diagnostic with that code remains -> legacy apply_quick_fix succeeds!
    let remaining_applied = eng
        .apply_quick_fix("app.wodget", &typo_diags[0].code, 0, false)
        .expect("unique legacy apply_quick_fix must succeed");
    assert!(
        remaining_applied.diagnose.valid,
        "diagnostics: {:?}",
        remaining_applied.diagnose.diagnostics
    );
    assert!(
        remaining_applied.updated_files["app.wodget"]
            .contains("resource r1: Res = fetch_items(Req { q: \"a\" });")
    );
}

#[test]
fn item_a_and_item9_fetch_profile_compiler_parity_and_negative_inventory() {
    const NEUTRAL_APP: &str = r#"app "FetchParity" {
      layout main;
      capability echo query(text) -> text;
      actor main {
        uses echo;
        state out: text = "";
        action go() {
          await settled res = echo("hi");
          match(res) {
            Returned(v) => { set out = v; }
            Failed(e) => { set out = "err"; }
            Cancelled => { set out = "cancel"; }
            Unknown(r) => { set out = "unk"; }
          }
        }
        view { <p>{out}</p> }
      }
    }"#;

    let neutral_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": { "main": { "reads": [], "uses": ["echo"] } },
        "operations": { "echo": { "kind": "query", "input": "text", "output": "text", "binding": "svc" } },
        "providers": { "svc": { "transport": "neutral", "configuration": { "binding": "local.svc", "export": "echo" } } }
    }))
    .unwrap();

    fn build_admitted<'a>(
        program: &'a wodget::ast::Program,
        policy: &'a Policy,
        trust: Trust,
    ) -> ProviderChecked<'a> {
        let hash = "a".repeat(64);
        let ports = vec![
            Port {
                id: "pn.identity".into(),
                direction: Direction::Ingress,
                family: EffectFamily::Identity,
                schema: Type::Text,
            },
            Port {
                id: "pn.completion".into(),
                direction: Direction::Ingress,
                family: EffectFamily::Completion,
                schema: Type::Bool,
            },
        ];
        let c = Contract {
            schema_version: 1,
            abi: "pn2".into(),
            codec: "pn_value1".into(),
            schemas: BTreeMap::new(),
            operations: BTreeMap::from([(
                "echo".into(),
                Operation {
                    kind: Kind::Query,
                    input: Type::Text,
                    output: Type::Text,
                    ports: ports.clone(),
                    limits: Limits::default(),
                    errors: "host_failure1".into(),
                    retry: "no_automatic_retry".into(),
                },
            )]),
        };
        let cid = contract::validate(c.clone()).unwrap().digest();
        let port_grants: BTreeMap<_, _> = ports
            .into_iter()
            .map(|p| {
                (
                    p.id,
                    boundary::PortGrant {
                        direction: p.direction,
                        family: p.family,
                        audience: "current_invocation".into(),
                        destination: "host:invocation".into(),
                        plan_digest: hash.clone(),
                    },
                )
            })
            .collect();
        let manifest = Manifest {
            schema_version: 1,
            id: "local.svc".into(),
            abi: "pn2".into(),
            codec: "pn_value1".into(),
            delivery: Delivery::Runtime,
            trust,
            instance_scope: InstanceScope::Invocation,
            implementation_digest: hash.clone(),
            source_digest: trust.requires_source_digest().then(|| hash.clone()),
            allowed_imports: vec![],
            configuration: Configuration {
                contract_digest: cid.clone(),
                schema: Type::Bool,
                custody: json!("browser"),
                value: json!({"tag": "bool", "value": false}),
            },
            exports: BTreeMap::from([(
                "echo".into(),
                Export {
                    contract_digest: cid.clone(),
                    operation: "echo".into(),
                    ports: port_grants.clone(),
                },
            )]),
        };
        let binding_digest = wodget::providers::neutral::binding::validate(
            manifest.clone(),
            &BTreeMap::from([(cid.clone(), contract::validate(c.clone()).unwrap())]),
        )
        .unwrap()
        .digest()
        .to_owned();
        let approval = boundary::Policy {
            schema_version: 2,
            relays: vec![],
            bindings: BTreeMap::from([(
                "local.svc".into(),
                boundary::BindingGrant {
                    digest: binding_digest,
                    delivery: Delivery::Runtime,
                    trust,
                    exports: BTreeMap::from([(
                        "echo".into(),
                        boundary::ExportGrant {
                            contract_digest: cid.clone(),
                            operation: "echo".into(),
                            kind: Kind::Query,
                            limits: Limits::default(),
                            ports: port_grants,
                        },
                    )]),
                },
            )]),
            actors: BTreeMap::from([(
                "main".into(),
                BTreeMap::from([(
                    "echo".into(),
                    boundary::UseGrant {
                        binding: "local.svc".into(),
                        export: "echo".into(),
                    },
                )]),
            )]),
        };
        let pkg = Package {
            schema_version: 1,
            contracts: BTreeMap::from([(cid, c)]),
            bindings: BTreeMap::from([("local.svc".into(), manifest)]),
        };
        let inputs = Inputs::validate(pkg).unwrap();
        admission::check(program, policy, Profile::Uix1, &inputs, &approval).unwrap()
    }

    let empty_artifacts = || Artifacts {
        limits: wodget::limits::CompilerLimits::default(),
        files: BTreeMap::new(),
        binary_files: BTreeMap::new(),
        warnings: Vec::new(),
    };
    let status_str = |s: Status| match s {
        Status::ApplicableConditional => "applicable_conditional",
        Status::Ineligible => "ineligible",
        Status::Incomplete => "incomplete",
    };
    let reason_strs = |reasons: &BTreeSet<Reason>| -> Vec<String> {
        reasons
            .iter()
            .map(|r| {
                serde_json::to_string(r)
                    .unwrap()
                    .trim_matches('"')
                    .to_owned()
            })
            .collect()
    };

    let program = parser::parse(NEUTRAL_APP).unwrap();
    let ses_eligible_pc = build_admitted(&program, &neutral_policy, Trust::ConfinedAdapter);
    let wasm_eligible_pc = build_admitted(&program, &neutral_policy, Trust::ConfinedWasm);

    // 1. Built-in inventory (`source_pins = None`) produces NO spurious `source_inventory`
    //    on otherwise-eligible admitted SES and WASM fixtures!
    let builtin_ses_report =
        build_ses_report(&ses_eligible_pc, false, &empty_artifacts(), None).unwrap();
    assert_eq!(builtin_ses_report.status, Status::ApplicableConditional);
    assert!(builtin_ses_report.reasons.is_empty());
    let builtin_ses_summary =
        summarize_web_fetch_profile_from_checked(ses_eligible_pc.checked(), false, None);
    assert_eq!(builtin_ses_summary.status, "applicable_conditional");
    assert!(builtin_ses_summary.reasons.is_empty());
    assert_eq!(builtin_ses_summary.scope, SCOPE_SES);
    assert_eq!(
        builtin_ses_summary.assumptions,
        SES_ASSUMPTIONS
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<Vec<_>>()
    );

    let builtin_wasm_report = build_wasm_report(
        &wasm_eligible_pc,
        Execution::WasmEmbed,
        &empty_artifacts(),
        None,
    )
    .unwrap();
    assert_eq!(builtin_wasm_report.status, Status::ApplicableConditional);
    assert!(builtin_wasm_report.reasons.is_empty());
    assert_eq!(builtin_wasm_report.scope, SCOPE_WASM);
    assert_eq!(
        builtin_wasm_report.assumptions,
        WASM_ASSUMPTIONS
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<Vec<_>>()
    );

    // 2. Direct parity across ALL states: ConfinedAdapter, TrustedHost, ConfinedWasm
    //    (IncompatibleTrust), StaticExecution, SourceInventory, UnmappedHost, LegacyTransport.
    for (trust, static_exec, pins, expected_status, expected_reasons) in [
        (
            Trust::ConfinedAdapter,
            false,
            None,
            "applicable_conditional",
            vec![],
        ),
        (
            Trust::TrustedHost,
            false,
            None,
            "ineligible",
            vec!["trusted_provider"],
        ),
        (
            Trust::ConfinedWasm,
            false,
            None,
            "ineligible",
            vec!["incompatible_trust"],
        ),
        (
            Trust::ConfinedAdapter,
            true,
            None,
            "ineligible",
            vec!["static_execution"],
        ),
        (
            Trust::ConfinedAdapter,
            false,
            Some("{}"),
            "incomplete",
            vec!["source_inventory"],
        ),
    ] {
        let pc = build_admitted(&program, &neutral_policy, trust);
        let summary = summarize_web_fetch_profile_from_checked(pc.checked(), static_exec, pins);
        let report = build_ses_report(&pc, static_exec, &empty_artifacts(), pins).unwrap();
        let parsed = Report::parse(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(summary.status, expected_status);
        assert_eq!(
            summary.reasons,
            expected_reasons
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>()
        );
        assert_eq!(summary.status, status_str(parsed.status));
        assert_eq!(summary.reasons, reason_strs(&parsed.reasons));
        assert_eq!(summary.scope, parsed.scope);
        assert_eq!(summary.assumptions, parsed.assumptions);
    }

    // UnmappedHost and LegacyTransport via summarize_ses_classification + classify_ses_inputs.
    let unmapped = summarize_ses_classification(&classify_ses_inputs(
        false,
        Some([Trust::ConfinedAdapter]),
        [Some("session_info")],
        false,
        true,
    ));
    assert_eq!(unmapped.status, "ineligible");
    assert_eq!(unmapped.reasons, vec!["unmapped_host".to_owned()]);
    assert_eq!(unmapped.scope, SCOPE_SES);

    let legacy = summarize_ses_classification(&classify_ses_inputs(
        false,
        Some([Trust::ConfinedAdapter]),
        std::iter::empty::<Option<&str>>(),
        true,
        true,
    ));
    assert_eq!(legacy.status, "ineligible");
    assert_eq!(legacy.reasons, vec!["legacy_transport".to_owned()]);

    // 3. Item A negative inventory tests using isolated in-memory pin JSON strings
    //    (NEVER mutating checked-in `verification/actor-fetch/runtime-sources.json`!):
    let target_file = "src/providers/neutral/fetch_profile.rs";
    assert!(
        builtin_ses_report
            .compiler_sources
            .contains_key(target_file),
        "built-in compiler_sources must pin {target_file}"
    );

    // 3a. Omit `src/providers/neutral/fetch_profile.rs` -> BOTH SES and WASM become `incomplete`
    //     with `source_inventory`!
    let mut omitted_sources = builtin_ses_report.compiler_sources.clone();
    omitted_sources.remove(target_file);
    let omitted_pins = json!({
        "schema_version": 1,
        "normalization": "utf8-crlf-to-lf",
        "sources": omitted_sources,
    })
    .to_string();

    let ses_omitted_rep = build_ses_report(
        &ses_eligible_pc,
        false,
        &empty_artifacts(),
        Some(&omitted_pins),
    )
    .unwrap();
    let ses_omitted_sum = summarize_web_fetch_profile_from_checked(
        ses_eligible_pc.checked(),
        false,
        Some(&omitted_pins),
    );
    let wasm_omitted_rep = build_wasm_report(
        &wasm_eligible_pc,
        Execution::WasmEmbed,
        &empty_artifacts(),
        Some(&omitted_pins),
    )
    .unwrap();
    assert_eq!(ses_omitted_rep.status, Status::Incomplete);
    assert_eq!(
        ses_omitted_rep.reasons,
        BTreeSet::from([Reason::SourceInventory])
    );
    assert_eq!(ses_omitted_sum.status, "incomplete");
    assert_eq!(ses_omitted_sum.reasons, vec!["source_inventory".to_owned()]);
    assert_eq!(wasm_omitted_rep.status, Status::Incomplete);
    assert_eq!(
        wasm_omitted_rep.reasons,
        BTreeSet::from([Reason::SourceInventory])
    );

    // 3b. Tamper with `src/providers/neutral/fetch_profile.rs` digest -> BOTH SES and WASM
    //     become `incomplete` with `source_inventory`!
    let mut tampered_sources = builtin_ses_report.compiler_sources.clone();
    let real_digest = tampered_sources.get(target_file).unwrap().clone();
    let fake_digest = if let Some(rest) = real_digest.strip_prefix('0') {
        format!("1{rest}")
    } else {
        format!("0{}", &real_digest[1..])
    };
    tampered_sources.insert(target_file.to_owned(), fake_digest);
    let tampered_pins = json!({
        "schema_version": 1,
        "normalization": "utf8-crlf-to-lf",
        "sources": tampered_sources,
    })
    .to_string();

    let ses_tampered_rep = build_ses_report(
        &ses_eligible_pc,
        false,
        &empty_artifacts(),
        Some(&tampered_pins),
    )
    .unwrap();
    let ses_tampered_sum = summarize_web_fetch_profile_from_checked(
        ses_eligible_pc.checked(),
        false,
        Some(&tampered_pins),
    );
    let wasm_tampered_rep = build_wasm_report(
        &wasm_eligible_pc,
        Execution::WasmEmbed,
        &empty_artifacts(),
        Some(&tampered_pins),
    )
    .unwrap();
    assert_eq!(ses_tampered_rep.status, Status::Incomplete);
    assert_eq!(
        ses_tampered_rep.reasons,
        BTreeSet::from([Reason::SourceInventory])
    );
    assert_eq!(ses_tampered_sum.status, "incomplete");
    assert_eq!(
        ses_tampered_sum.reasons,
        vec!["source_inventory".to_owned()]
    );
    assert_eq!(wasm_tampered_rep.status, Status::Incomplete);
    assert_eq!(
        wasm_tampered_rep.reasons,
        BTreeSet::from([Reason::SourceInventory])
    );

    // 4. Unavailable provider admission (`compile_summary` Web) returns `incomplete` with
    //    `provider_admission_unavailable` (correct built-in pins alone NEVER establish applicability!).
    let mut snap_web = WorkspaceSnapshot::new();
    snap_web.set_file("app.wodget", hello_app()).unwrap();
    snap_web
        .set_policy(Some("policy.json"), hello_policy())
        .unwrap();
    snap_web.set_entry("app.wodget").unwrap();
    let mut web_eng = IdeEngine::new(snap_web);
    let web_summary = web_eng
        .compile_summary(CompileTarget::Web, false)
        .expect("web compile_summary");
    assert_eq!(web_summary.fetch_profile.scope, SCOPE_SES);
    assert_eq!(web_summary.fetch_profile.status, "incomplete");
    assert_eq!(
        web_summary.fetch_profile.reasons,
        vec![PROVIDER_ADMISSION_UNAVAILABLE_REASON.to_owned()]
    );
    let _ = fetch_profile::FILE;
}

#[test]
fn finding3_missing_uses_quickfix_is_syntax_aware_across_comments_strings_oneline_lists_dups_malformed_and_crlf()
 {
    // 1. Comments (CSS /* ... */ and line // ...), string literals, and view text
    //    containing `uses`, braces, and semicolons — BOTH without and with a real `uses` clause.
    let comments_and_strings_app = r#"app "CommentsStrings" {
  layout workspace;
  style {
    /* uses fake_css; { } */
    .panel { color: inherit; }
  }
  data board {
    message: text = "";
    audit: text = "";
  }
  capability post writes board.message;
  capability log_audit writes board.audit;
  // uses fake_top; { }
  actor sender // uses fake_header; { }
  { // uses fake_trailing; { }
    // uses fake_body; { }
    state note: text = "uses fake_str; { } /* uses fake_block; { } */";
    action send() {
      // uses fake_action; { }
      invoke post(note);
    }
    view {
      <section>
        <p>uses fake_view; ;</p>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
    let comments_policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text", "audit": "text" } } },
  "capabilities": {
    "post": { "store": "board", "field": "message" },
    "log_audit": { "store": "board", "field": "audit" }
  },
  "actors": { "sender": { "reads": [], "uses": ["post", "log_audit"] } }
}"#;
    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", comments_and_strings_app)
        .unwrap();
    snap.set_policy(Some("policy.json"), comments_policy)
        .unwrap();
    snap.set_entry("app.wodget").unwrap();
    let mut eng = IdeEngine::new(snap);

    let d1 = eng.diagnose(true);
    let cap_diag = d1
        .diagnostics
        .iter()
        .find(|d| d.code == "CAP_DENIED")
        .expect("expected CAP_DENIED");
    let fix_idx = cap_diag
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix" && f.title.contains("post"))
        .expect("expected uses quick fix");
    let applied = eng
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&cap_diag.diagnostic_id),
            fix_idx,
            false,
        )
        .expect("apply uses quick fix with comments and strings");
    assert!(
        applied.diagnose.valid,
        "post-fix diagnostics: {:?}",
        applied.diagnose.diagnostics
    );
    let updated = &applied.updated_files["app.wodget"];
    assert!(updated.contains("/* uses fake_css; { } */"));
    assert!(updated.contains("// uses fake_header; { }"));
    assert!(updated.contains("{ // uses fake_trailing; { }\n    uses post;\n"));
    assert!(updated.contains("// uses fake_body; { }"));
    assert!(
        updated.contains(r#"state note: text = "uses fake_str; { } /* uses fake_block; { } */";"#)
    );
    assert!(updated.contains("<p>uses fake_view; ;</p>"));
    assert_eq!(updated.matches("uses post;").count(), 1);

    // 2. Existing grant list (`uses a;` and `uses a, b;`) with decoy comments/strings before it.
    let existing_list_app = r#"app "ExistingList" {
  layout workspace;
  data board {
    a: text = "";
    b: text = "";
    c: text = "";
  }
  capability write_a writes board.a;
  capability write_b writes board.b;
  capability write_c writes board.c;
  actor worker {
    // uses decoy_a; { }
    state note: text = "uses decoy_b; { }";
    uses write_a, write_b; // keep trailing comment
    action run() {
      invoke write_a("1");
      invoke write_b("2");
      invoke write_c("3");
    }
    view { <button on:click={run()}>Run</button> }
  }
}
"#;
    let existing_list_policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "a": "text", "b": "text", "c": "text" } } },
  "capabilities": {
    "write_a": { "store": "board", "field": "a" },
    "write_b": { "store": "board", "field": "b" },
    "write_c": { "store": "board", "field": "c" }
  },
  "actors": { "worker": { "reads": [], "uses": ["write_a", "write_b", "write_c"] } }
}"#;
    let mut snap2 = WorkspaceSnapshot::new();
    snap2.set_file("app.wodget", existing_list_app).unwrap();
    snap2
        .set_policy(Some("policy.json"), existing_list_policy)
        .unwrap();
    snap2.set_entry("app.wodget").unwrap();
    let mut eng2 = IdeEngine::new(snap2);
    let d2 = eng2.diagnose(true);
    let list_diag = d2
        .diagnostics
        .iter()
        .find(|d| d.code == "CAP_DENIED")
        .expect("expected CAP_DENIED for write_c");
    let list_fix_idx = list_diag
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix" && f.title.contains("write_c"))
        .expect("expected append-to-uses quick fix");
    let list_applied = eng2
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&list_diag.diagnostic_id),
            list_fix_idx,
            false,
        )
        .expect("apply append-to-uses quick fix");
    assert!(
        list_applied.diagnose.valid,
        "post-fix diagnostics: {:?}",
        list_applied.diagnose.diagnostics
    );
    let list_updated = &list_applied.updated_files["app.wodget"];
    assert!(
        list_updated.contains("    uses write_a, write_b, write_c; // keep trailing comment\n")
    );
    assert!(list_updated.contains("// uses decoy_a; { }"));
    assert!(list_updated.contains(r#"state note: text = "uses decoy_b; { }";"#));
    assert_eq!(list_updated.matches("write_c").count(), 3); // decl + uses + invoke

    // 2b. Single-item existing `uses write_a;` appends `, write_b` before `;`.
    let single_existing_app = r#"app "SingleExisting" {
  layout workspace;
  data board { a: text = ""; b: text = ""; }
  capability write_a writes board.a;
  capability write_b writes board.b;
  actor worker {
    uses write_a;
    action run() {
      invoke write_a("1");
      invoke write_b("2");
    }
    view { <button on:click={run()}>Run</button> }
  }
}
"#;
    let mut snap2b = WorkspaceSnapshot::new();
    snap2b.set_file("app.wodget", single_existing_app).unwrap();
    snap2b
        .set_policy(Some("policy.json"), existing_list_policy)
        .unwrap();
    snap2b.set_entry("app.wodget").unwrap();
    let mut eng2b = IdeEngine::new(snap2b);
    let d2b = eng2b.diagnose(true);
    let single_diag = d2b
        .diagnostics
        .iter()
        .find(|d| d.code == "CAP_DENIED")
        .expect("expected CAP_DENIED for write_b");
    let single_fix_idx = single_diag
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix" && f.title.contains("write_b"))
        .expect("expected append-to-uses quick fix");
    let single_applied = eng2b
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&single_diag.diagnostic_id),
            single_fix_idx,
            false,
        )
        .expect("apply single-existing append fix");
    assert!(
        single_applied.diagnose.valid,
        "post-fix diagnostics: {:?}",
        single_applied.diagnose.diagnostics
    );
    assert!(single_applied.updated_files["app.wodget"].contains("    uses write_a, write_b;\n"));

    // 3. Two actors on one single line: only the intended actor changes!
    let two_on_one_line = concat!(
        r#"app "OneLine" { layout workspace; data board { a: text = ""; b: text = ""; } "#,
        r#"capability write_a writes board.a; capability write_b writes board.b; "#,
        r#"actor first { action f() { invoke write_a("1"); } view { <button on:click={f()}>A</button> } } "#,
        r#"actor second { action g() { invoke write_b("2"); } view { <button on:click={g()}>B</button> } } }"#,
        "\n"
    );
    let two_policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "a": "text", "b": "text" } } },
  "capabilities": {
    "write_a": { "store": "board", "field": "a" },
    "write_b": { "store": "board", "field": "b" }
  },
  "actors": {
    "first": { "reads": [], "uses": ["write_a"] },
    "second": { "reads": [], "uses": ["write_b"] }
  }
}"#;
    let mut snap3 = WorkspaceSnapshot::new();
    snap3.set_file("app.wodget", two_on_one_line).unwrap();
    snap3.set_policy(Some("policy.json"), two_policy).unwrap();
    snap3.set_entry("app.wodget").unwrap();
    let mut eng3 = IdeEngine::new(snap3);
    let d3 = eng3.diagnose(true);
    let first_diag = d3
        .diagnostics
        .iter()
        .find(|d| d.code == "CAP_DENIED" && d.message.contains("first"))
        .expect("expected first actor CAP_DENIED");
    let first_fix_idx = first_diag
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix" && f.title.contains("first"))
        .expect("expected first actor quick fix");
    let applied_first = eng3
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&first_diag.diagnostic_id),
            first_fix_idx,
            false,
        )
        .expect("apply single-line first actor fix");
    let after_first = &applied_first.updated_files["app.wodget"];
    assert_eq!(
        after_first.lines().count(),
        1,
        "single-line layout preserved"
    );
    assert!(after_first.contains("actor first { uses write_a; action f()"));
    assert!(
        after_first.contains(
            r#"actor second { action g() { invoke write_b("2"); } view { <button on:click={g()}>B</button> } }"#
        ),
        "second actor must remain untouched: {after_first}"
    );
    assert_eq!(applied_first.diagnose.error_count, 1);
    let second_diag = &applied_first.diagnose.diagnostics[0];
    assert!(second_diag.message.contains("second"));
    let second_fix_idx = second_diag
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix" && f.title.contains("second"))
        .expect("expected second actor quick fix");
    let applied_second = eng3
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&second_diag.diagnostic_id),
            second_fix_idx,
            false,
        )
        .expect("apply single-line second actor fix");
    assert!(
        applied_second.diagnose.valid,
        "post-fix diagnostics: {:?}",
        applied_second.diagnose.diagnostics
    );
    let after_second = &applied_second.updated_files["app.wodget"];
    assert_eq!(after_second.lines().count(), 1);
    assert!(after_second.contains("actor first { uses write_a; action f()"));
    assert!(after_second.contains("actor second { uses write_b; action g()"));

    // 4. Duplicate grant (actor already declares `uses post;`, policy forbids `post`) -> suppressed!
    let dup_grant_app = r#"app "DupGrant" {
  layout workspace;
  data board { message: text = ""; }
  capability post writes board.message;
  actor sender {
    uses post;
    action send() { invoke post("hi"); }
    view { <button on:click={send()}>Send</button> }
  }
}
"#;
    let forbid_policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "sender": { "reads": [], "uses": [] } }
}"#;
    let mut snap4 = WorkspaceSnapshot::new();
    snap4.set_file("app.wodget", dup_grant_app).unwrap();
    snap4
        .set_policy(Some("policy.json"), forbid_policy)
        .unwrap();
    snap4.set_entry("app.wodget").unwrap();
    let d4 = IdeEngine::new(snap4).diagnose(true);
    let dup_diags: Vec<_> = d4
        .diagnostics
        .iter()
        .filter(|d| d.code == "CAP_DENIED")
        .collect();
    assert!(!dup_diags.is_empty());
    for diag in dup_diags {
        assert!(
            !diag
                .quick_fixes
                .iter()
                .any(|f| f.kind == "quickfix" && f.title.contains("uses")),
            "duplicate grant must suppress uses quick fix, got: {:?}",
            diag.quick_fixes
        );
    }

    // 5. Malformed syntax (unterminated `uses` clause) -> suppressed!
    let malformed_uses_app = r#"app "MalformedUses" {
  layout workspace;
  data board { a: text = ""; b: text = ""; }
  capability write_a writes board.a;
  capability write_b writes board.b;
  actor broken {
    uses write_a
    action run() { invoke write_b("x"); }
    view { <button on:click={run()}>Go</button> }
  }
}
"#;
    let mut snap5 = WorkspaceSnapshot::new();
    snap5.set_file("app.wodget", malformed_uses_app).unwrap();
    snap5
        .set_policy(Some("policy.json"), existing_list_policy)
        .unwrap();
    snap5.set_entry("app.wodget").unwrap();
    let d5 = IdeEngine::new(snap5).diagnose(true);
    assert!(!d5.valid);
    for diag in &d5.diagnostics {
        assert!(
            !diag
                .quick_fixes
                .iter()
                .any(|f| f.kind == "quickfix" && f.title.contains("uses")),
            "malformed syntax must suppress uses quick fix, got: {:?}",
            diag.quick_fixes
        );
    }

    // 6. CRLF (\r\n) input preserves line endings byte-for-byte!
    let crlf_app = [
        r#"app "CrlfUses" {"#,
        "  layout workspace;",
        "  data board {",
        r#"    message: text = "";"#,
        "  }",
        "  capability post writes board.message;",
        "  actor sender { // uses fake; { }",
        "    action send() {",
        r#"      invoke post("hi");"#,
        "    }",
        "    view {",
        "      <button on:click={send()}>Send</button>",
        "    }",
        "  }",
        "}",
        "",
    ]
    .join("\r\n");
    assert!(!crlf_app.replace("\r\n", "").contains('\n'));
    let mut snap6 = WorkspaceSnapshot::new();
    snap6.set_file("app.wodget", crlf_app.clone()).unwrap();
    snap6
        .set_policy(Some("policy.json"), comments_policy)
        .unwrap();
    snap6.set_entry("app.wodget").unwrap();
    let mut eng6 = IdeEngine::new(snap6);
    let d6 = eng6.diagnose(true);
    let crlf_diag = d6
        .diagnostics
        .iter()
        .find(|d| d.code == "CAP_DENIED")
        .expect("expected CRLF CAP_DENIED");
    let crlf_fix_idx = crlf_diag
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix" && f.title.contains("uses post"))
        .expect("expected CRLF uses quick fix");
    let crlf_applied = eng6
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&crlf_diag.diagnostic_id),
            crlf_fix_idx,
            false,
        )
        .expect("apply CRLF uses quick fix");
    assert!(
        crlf_applied.diagnose.valid,
        "post-fix CRLF diagnostics: {:?}",
        crlf_applied.diagnose.diagnostics
    );
    let crlf_updated = &crlf_applied.updated_files["app.wodget"];
    assert!(
        !crlf_updated.replace("\r\n", "").contains('\n'),
        "CRLF file must not contain bare LF: {crlf_updated:?}"
    );
    assert!(
        !crlf_updated.replace("\r\n", "").contains('\r'),
        "CRLF file must not contain bare CR: {crlf_updated:?}"
    );
    assert!(
        crlf_updated.contains(
            "  actor sender { // uses fake; { }\r\n    uses post;\r\n    action send() {\r\n"
        ),
        "expected exact CRLF insertion with preserved indentation and comment: {crlf_updated:?}"
    );
}

#[test]
fn finding4_apply_quick_fix_targeted_requires_complete_selector_even_with_single_diagnostic() {
    let single_missing_uses = r#"app "SingleFixable" {
  layout workspace;
  data board {
    message: text = "";
  }
  capability post writes board.message;
  actor sender {
    action send() {
      invoke post("hi");
    }
    view {
      <button on:click={send()}>Send</button>
    }
  }
}
"#;
    let policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "sender": { "reads": [], "uses": ["post"] } }
}"#;
    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", single_missing_uses).unwrap();
    snap.set_policy(Some("policy.json"), policy).unwrap();
    snap.set_entry("app.wodget").unwrap();
    let mut eng = IdeEngine::new(snap);

    let initial = eng.diagnose(true);
    assert_eq!(initial.diagnostics.len(), 1);
    let only_diag = &initial.diagnostics[0];
    assert_eq!(only_diag.code, "CAP_DENIED");
    let fix_idx = only_diag
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix" && f.title.contains("uses post"))
        .expect("expected single uses quick fix");

    // 1. Reject absent, file-only, code-only, and empty/whitespace selectors in BOTH dry_run modes.
    let invalid_selectors = [
        QuickFixSelector {
            diagnostic_id: None,
            file: None,
            diagnostic_code: None,
        },
        QuickFixSelector {
            diagnostic_id: None,
            file: Some("app.wodget".into()),
            diagnostic_code: None,
        },
        QuickFixSelector {
            diagnostic_id: None,
            file: None,
            diagnostic_code: Some(only_diag.code.clone()),
        },
        QuickFixSelector {
            diagnostic_id: Some(String::new()),
            file: None,
            diagnostic_code: None,
        },
        QuickFixSelector {
            diagnostic_id: Some("   ".into()),
            file: Some("app.wodget".into()),
            diagnostic_code: Some(only_diag.code.clone()),
        },
        QuickFixSelector {
            diagnostic_id: None,
            file: Some("  ".into()),
            diagnostic_code: Some(only_diag.code.clone()),
        },
        QuickFixSelector {
            diagnostic_id: None,
            file: Some("app.wodget".into()),
            diagnostic_code: Some("  ".into()),
        },
        QuickFixSelector {
            diagnostic_id: Some(only_diag.diagnostic_id.clone()),
            file: Some("".into()),
            diagnostic_code: None,
        },
        QuickFixSelector {
            diagnostic_id: Some(only_diag.diagnostic_id.clone()),
            file: None,
            diagnostic_code: Some(" \t ".into()),
        },
    ];
    for dry_run in [true, false] {
        for selector in &invalid_selectors {
            let err = eng
                .apply_quick_fix_targeted(selector, fix_idx, dry_run)
                .unwrap_err();
            assert_eq!(
                err.code, "INVALID_SELECTOR",
                "expected INVALID_SELECTOR for {selector:?} (dry_run={dry_run}), got {err:?}"
            );
            assert_eq!(
                eng.snapshot().effective_file("app.wodget").unwrap(),
                single_missing_uses,
                "snapshot must remain unchanged on INVALID_SELECTOR"
            );
        }
    }

    // 2. Check stale ID, ID+field mismatches, and out-of-range fix_index leave snapshot unchanged.
    assert_eq!(
        eng.apply_quick_fix_targeted(
            &QuickFixSelector::by_id("diag_0000000000000000"),
            fix_idx,
            false
        )
        .unwrap_err()
        .code,
        "STALE_DIAGNOSTIC"
    );
    assert_eq!(
        eng.apply_quick_fix_targeted(
            &QuickFixSelector {
                diagnostic_id: Some(only_diag.diagnostic_id.clone()),
                file: Some("other.wodget".into()),
                diagnostic_code: None,
            },
            fix_idx,
            false,
        )
        .unwrap_err()
        .code,
        "DIAGNOSTIC_MISMATCH"
    );
    assert_eq!(
        eng.apply_quick_fix_targeted(
            &QuickFixSelector {
                diagnostic_id: Some(only_diag.diagnostic_id.clone()),
                file: Some("app.wodget".into()),
                diagnostic_code: Some("OTHER_CODE".into()),
            },
            fix_idx,
            false,
        )
        .unwrap_err()
        .code,
        "DIAGNOSTIC_MISMATCH"
    );
    assert_eq!(
        eng.apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&only_diag.diagnostic_id),
            99,
            false
        )
        .unwrap_err()
        .code,
        "QUICK_FIX_NOT_FOUND"
    );
    assert_eq!(
        eng.snapshot().effective_file("app.wodget").unwrap(),
        single_missing_uses
    );

    // 3. Preserve successful ID-only, matching ID-plus-fields, and unique legacy (file, code) calls!
    let preview_id_only = eng
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_id(&only_diag.diagnostic_id),
            fix_idx,
            true,
        )
        .expect("ID-only preview succeeds");
    assert!(preview_id_only.diagnose.valid);

    let preview_id_plus_fields = eng
        .apply_quick_fix_targeted(
            &QuickFixSelector {
                diagnostic_id: Some(only_diag.diagnostic_id.clone()),
                file: Some("app.wodget".into()),
                diagnostic_code: Some(only_diag.code.clone()),
            },
            fix_idx,
            true,
        )
        .expect("matching ID+fields preview succeeds");
    assert_eq!(
        preview_id_plus_fields.updated_files,
        preview_id_only.updated_files
    );

    let applied_legacy = eng
        .apply_quick_fix_targeted(
            &QuickFixSelector::by_file_and_code("app.wodget", &only_diag.code),
            fix_idx,
            false,
        )
        .expect("unique legacy (file, diagnostic_code) write succeeds");
    assert!(applied_legacy.diagnose.valid);
    assert!(applied_legacy.updated_files["app.wodget"].contains("uses post;"));
}

#[test]
fn r4_finding2_format_source_rejects_duplicate_json_keys_and_formats_valid_json_idempotently() {
    // 1. Duplicate keys across top-level, nested objects, conflicting values,
    //    escaped key spellings, and objects inside arrays in BOTH policy and contract JSON.
    let dup_policy_cases: &[(&str, &str, &str)] = &[
        (
            "top_level_conflicting",
            r#"{"schema_version": 2, "schema_version": 3, "data": {}, "capabilities": {}, "actors": {}}"#,
            "schema_version",
        ),
        (
            "top_level_escaped",
            r#"{"schema_version": 3, "\u0073chema_version": 3, "data": {}, "capabilities": {}, "actors": {}}"#,
            "schema_version",
        ),
        (
            "nested_conflicting",
            r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": {
    "greeter": { "reads": ["board"], "reads": [], "uses": ["post"] }
  }
}"#,
            "reads",
        ),
        (
            "nested_escaped",
            r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text", "m\u0065ssage": "number" } } },
  "capabilities": {},
  "actors": {}
}"#,
            "message",
        ),
    ];

    for (label, raw_policy, expected_key) in dup_policy_cases {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", hello_app()).unwrap();
        snap.set_policy(Some("policy.json"), *raw_policy).unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut eng = IdeEngine::new(snap);

        let err = eng
            .format_source(&["policy.json".into()])
            .expect_err(&format!("duplicate policy case `{label}` must be rejected"));
        assert_eq!(
            err.code, "JSON_DUPLICATE_KEY",
            "case `{label}` error: {err:?}"
        );
        assert!(
            err.message.contains(expected_key) && err.message.contains("policy.json"),
            "case `{label}` message must name key `{expected_key}` and file: {}",
            err.message
        );

        // Subsequent diagnostics still report the original duplicate in policy.json.
        let diag = eng.diagnose(true);
        assert!(!diag.valid);
        let pol_diag = diag
            .diagnostics
            .iter()
            .find(|d| d.file == "policy.json" && d.code == "POLICY")
            .unwrap_or_else(|| {
                panic!(
                    "case `{label}` expected POLICY diagnostic, got {:?}",
                    diag.diagnostics
                )
            });
        assert!(
            pol_diag.message.to_ascii_lowercase().contains("duplicate"),
            "case `{label}` diagnostic should mention duplicate: {}",
            pol_diag.message
        );
    }

    let dup_contract_cases: &[(&str, &str, &str)] = &[
        (
            "top_level_conflicting",
            r#"{"schema_version": 1, "schema_version": 2, "nodes": [], "edges": [], "restrictions": []}"#,
            "schema_version",
        ),
        (
            "object_inside_array_conflicting",
            r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "name",
      "kind": "source",
      "kind": "sink",
      "endpoint": {"kind": "user_input", "input": "actor:greeter/name", "field_path": []}
    }
  ],
  "edges": [],
  "restrictions": []
}"#,
            "kind",
        ),
        (
            "nested_inside_array_escaped",
            r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "name",
      "kind": "source",
      "endpoint": {
        "kind": "user_input",
        "\u006bind": "host_effect",
        "input": "actor:greeter/name",
        "field_path": []
      }
    }
  ],
  "edges": [],
  "restrictions": []
}"#,
            "kind",
        ),
    ];

    for (label, raw_contract, expected_key) in dup_contract_cases {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", hello_app()).unwrap();
        snap.set_policy(Some("policy.json"), hello_policy())
            .unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), *raw_contract)
            .unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut eng = IdeEngine::new(snap);

        let err = eng
            .format_source(&["flow.contract.json".into()])
            .expect_err(&format!(
                "duplicate contract case `{label}` must be rejected"
            ));
        assert_eq!(
            err.code, "JSON_DUPLICATE_KEY",
            "case `{label}` error: {err:?}"
        );
        assert!(
            err.message.contains(expected_key) && err.message.contains("flow.contract.json"),
            "case `{label}` message must name key `{expected_key}` and file: {}",
            err.message
        );

        let diag = eng.diagnose(true);
        assert!(!diag.valid);
        let contract_diag = diag
            .diagnostics
            .iter()
            .find(|d| d.file == "flow.contract.json" && d.code == "FLOW_CONTRACT_INVALID")
            .unwrap_or_else(|| {
                panic!(
                    "case `{label}` expected FLOW_CONTRACT_INVALID diagnostic, got {:?}",
                    diag.diagnostics
                )
            });
        assert!(
            contract_diag
                .message
                .to_ascii_lowercase()
                .contains("duplicate"),
            "case `{label}` diagnostic should mention duplicate: {}",
            contract_diag.message
        );
    }

    // 2. Arbitrary JSON: object inside top-level array with duplicate keys,
    //    escaped duplicate keys, trailing tokens, and batch failure atomicity.
    let mut arb_snap = WorkspaceSnapshot::new();
    arb_snap
        .set_file("valid_needs_fmt.json", r#"{"b":1,"a":[true,null,-2.5]}"#)
        .unwrap();
    arb_snap
        .set_file("array_dup.json", r#"[{"k": 1, "k": 2}]"#)
        .unwrap();
    arb_snap
        .set_file("escaped_dup.json", r#"{"a": 1, "\u0061": 2}"#)
        .unwrap();
    arb_snap
        .set_file("trailing.json", r#"{"a": 1} {"b": 2}"#)
        .unwrap();
    let arb_eng = IdeEngine::new(arb_snap);

    let batch_err = arb_eng
        .format_source(&["valid_needs_fmt.json".into(), "array_dup.json".into()])
        .expect_err("batch with duplicate key in second file must fail");
    assert_eq!(batch_err.code, "JSON_DUPLICATE_KEY");
    assert!(batch_err.message.contains("`k`"));
    assert!(batch_err.message.contains("/0"));

    let esc_err = arb_eng
        .format_source(&["escaped_dup.json".into()])
        .expect_err("escaped duplicate key must fail");
    assert_eq!(esc_err.code, "JSON_DUPLICATE_KEY");
    assert!(esc_err.message.contains("`a`"));

    let trail_err = arb_eng
        .format_source(&["trailing.json".into()])
        .expect_err("trailing JSON tokens must fail");
    assert_eq!(trail_err.code, "JSON_FORMAT");

    // 3. Valid policy, valid flow contract, and valid arbitrary non-schema JSON
    //    all format twice with preserved values, strict idempotence, and compiler acceptance.
    let compact_policy = r#"{"schema_version":3,"data":{"board":{"fields":{"message":"text"}}},"capabilities":{"post":{"store":"board","field":"message"}},"actors":{"greeter":{"reads":[],"uses":["post"]},"reader":{"reads":["board"],"uses":[]}}}"#;
    let compact_contract = r#"{"schema_version":2,"nodes":[{"id":"name","kind":"source","endpoint":{"kind":"user_input","input":"actor:greeter/name","field_path":[]}},{"id":"board_message","kind":"sink","endpoint":{"kind":"capability_argument","capability":"post","field_path":[]}}],"edges":[],"restrictions":[]}"#;
    let arbitrary_json = r#"{"count":42,"big":123456789012345678901234567890,"ratio":-0.125,"active":true,"empty":null,"items":[1,{"nested":"ok","arr":[]}]}"#;

    let mut valid_snap = WorkspaceSnapshot::new();
    valid_snap
        .set_policy(Some("policy.json"), compact_policy)
        .unwrap();
    valid_snap
        .set_flow_contract(Some("flow.contract.json"), compact_contract)
        .unwrap();
    valid_snap.set_file("custom.json", arbitrary_json).unwrap();

    let first_pass = IdeEngine::new(valid_snap.clone())
        .format_source(&[
            "policy.json".into(),
            "flow.contract.json".into(),
            "custom.json".into(),
        ])
        .expect("first format pass succeeds");
    assert_eq!(first_pass.len(), 3);
    assert!(first_pass.iter().all(|f| f.changed));

    let formatted_policy = &first_pass[0].formatted;
    let formatted_contract = &first_pass[1].formatted;
    let formatted_arbitrary = &first_pass[2].formatted;

    // Semantic values preserved and accepted by compiler readers.
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(formatted_policy).unwrap(),
        serde_json::from_str::<serde_json::Value>(compact_policy).unwrap()
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(formatted_contract).unwrap(),
        serde_json::from_str::<serde_json::Value>(compact_contract).unwrap()
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(formatted_arbitrary).unwrap(),
        serde_json::from_str::<serde_json::Value>(arbitrary_json).unwrap()
    );
    assert!(
        formatted_arbitrary.contains("123456789012345678901234567890"),
        "arbitrary precision integer must be preserved: {formatted_arbitrary}"
    );
    Policy::from_json(formatted_policy).expect("formatted policy accepted by Policy::from_json");
    flow_contract::parse(formatted_contract)
        .expect("formatted contract accepted by flow_contract::parse");

    // Second pass is strictly idempotent.
    let mut second_snap = WorkspaceSnapshot::new();
    second_snap
        .set_policy(Some("policy.json"), formatted_policy.clone())
        .unwrap();
    second_snap
        .set_flow_contract(Some("flow.contract.json"), formatted_contract.clone())
        .unwrap();
    second_snap
        .set_file("custom.json", formatted_arbitrary.clone())
        .unwrap();
    let second_pass = IdeEngine::new(second_snap)
        .format_source(&[
            "policy.json".into(),
            "flow.contract.json".into(),
            "custom.json".into(),
        ])
        .expect("second format pass succeeds");
    for (first, second) in first_pass.iter().zip(second_pass.iter()) {
        assert_eq!(first.formatted, second.formatted);
        assert!(!second.changed);
        assert!(second.diff.is_empty());
    }
}

#[test]
fn r4_finding3_unsaved_alternate_configs_preserve_exact_uri_and_lifecycle() {
    let app = r#"app "AltConfigFlow" {
  layout workspace;
  record Submission {
    public_note: text;
    secret_field: text;
  }
  record Ack {
    ok: bool;
  }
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
    let valid_policy = r#"{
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
  "providers": {
    "submit_api": { "transport": "json", "path": "/api/submit" }
  },
  "actors": {
    "intake": { "reads": [], "uses": ["submit"] }
  }
}"#;
    let violating_contract = r#"{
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

    // 1. Start with NO persisted configuration. Open unsaved alternate configs.
    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", app).unwrap();
    snap.set_entry("app.wodget").unwrap();
    assert_eq!(snap.policy_path(), None);
    assert_eq!(snap.effective_policy_path(), None);
    assert_eq!(snap.flow_contract_path(), None);
    assert_eq!(snap.effective_flow_contract_path(), None);

    let mut eng = IdeEngine::new(snap);
    eng.snapshot_mut()
        .set_document_overlay("config/app-policy.json", "{ broken policy", true, false)
        .unwrap();
    eng.snapshot_mut()
        .set_document_overlay("config/app.contract.json", violating_contract, false, true)
        .unwrap();
    assert_eq!(eng.snapshot().policy_path(), None);
    assert_eq!(
        eng.snapshot().effective_policy_path(),
        Some("config/app-policy.json")
    );
    assert_eq!(eng.snapshot().flow_contract_path(), None);
    assert_eq!(
        eng.snapshot().effective_flow_contract_path(),
        Some("config/app.contract.json")
    );

    // Policy error must be attributed to exact `config/app-policy.json`, never `policy.json`.
    let bad_pol_diag = eng.diagnose(true);
    assert!(!bad_pol_diag.valid);
    assert!(
        bad_pol_diag
            .diagnostics
            .iter()
            .any(|d| d.file == "config/app-policy.json" && d.code == "POLICY"),
        "expected POLICY diagnostic on config/app-policy.json, got {:?}",
        bad_pol_diag.diagnostics
    );
    assert!(
        !bad_pol_diag
            .diagnostics
            .iter()
            .any(|d| d.file == "policy.json" || d.file == "flow.contract.json"),
        "default config filenames must not appear: {:?}",
        bad_pol_diag.diagnostics
    );

    // Fix policy draft and introduce JSON error in contract draft -> attributed to exact `config/app.contract.json`.
    eng.snapshot_mut()
        .set_document_overlay("config/app-policy.json", valid_policy, true, false)
        .unwrap();
    eng.snapshot_mut()
        .set_document_overlay("config/app.contract.json", "{ broken contract", false, true)
        .unwrap();
    let bad_contract_diag = eng.diagnose(true);
    assert!(!bad_contract_diag.valid);
    assert!(
        bad_contract_diag
            .diagnostics
            .iter()
            .any(|d| d.file == "config/app.contract.json" && d.code == "FLOW_CONTRACT_INVALID"),
        "expected FLOW_CONTRACT_INVALID on config/app.contract.json, got {:?}",
        bad_contract_diag.diagnostics
    );
    assert!(
        !bad_contract_diag
            .diagnostics
            .iter()
            .any(|d| d.file == "policy.json" || d.file == "flow.contract.json")
    );

    // `describe_policy` and `rename_symbol` JSON flags also use the exact alternate paths.
    let described = eng.describe_policy(None, None, None).unwrap();
    assert_eq!(
        described.policy_path.as_deref(),
        Some("config/app-policy.json")
    );

    // 2. Correct both drafts and trigger the representable flow violation.
    eng.snapshot_mut()
        .set_document_overlay("config/app.contract.json", violating_contract, false, true)
        .unwrap();

    let rename_preview = eng
        .rename_symbol(
            &SymbolQuery::Name {
                symbol: "submit".into(),
            },
            "send_submission",
            true,
        )
        .expect("rename preview");
    assert!(
        rename_preview
            .flagged_json_references
            .iter()
            .any(|r| r.file == "config/app-policy.json")
    );
    assert!(
        rename_preview
            .flagged_json_references
            .iter()
            .any(|r| r.file == "config/app.contract.json")
    );
    assert!(
        !rename_preview
            .flagged_json_references
            .iter()
            .any(|r| r.file == "policy.json" || r.file == "flow.contract.json")
    );

    let vio_diag = eng.diagnose(true);
    assert!(!vio_diag.valid);
    let vio = vio_diag
        .diagnostics
        .iter()
        .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
        .expect("expected FLOW_CONTRACT_VIOLATION");
    assert_eq!(
        vio.file, "app.wodget",
        "flow violation diagnostic must stay on source file"
    );
    let fix_idx = vio
        .quick_fixes
        .iter()
        .position(|f| f.kind == "quickfix")
        .expect("expected flow quick fix");
    let fix = &vio.quick_fixes[fix_idx];
    assert_eq!(fix.edits.edits.len(), 1);
    assert_eq!(
        fix.edits.edits[0].file, "config/app.contract.json",
        "flow quick fix must target ONLY alternate contract path"
    );

    let applied = eng
        .apply_quick_fix_targeted(&QuickFixSelector::by_id(&vio.diagnostic_id), fix_idx, false)
        .expect("apply flow quick fix to unsaved alternate contract");
    assert_eq!(
        applied.updated_files.keys().cloned().collect::<Vec<_>>(),
        vec!["config/app.contract.json".to_owned()]
    );
    assert!(
        applied.diagnose.valid,
        "diagnostics: {:?}",
        applied.diagnose
    );
    let flow_check = eng.check_flow_contract(true).expect("recheck rule");
    assert!(flow_check.passed);

    // Confirm neither default filename exists in updated_files or snapshot!
    assert!(!applied.updated_files.contains_key("policy.json"));
    assert!(!applied.updated_files.contains_key("flow.contract.json"));
    assert_eq!(eng.snapshot().effective_file("policy.json"), None);
    assert_eq!(eng.snapshot().effective_file("flow.contract.json"), None);
    assert_eq!(eng.snapshot().flow_contract_path(), None);
    assert_eq!(
        eng.snapshot().effective_flow_contract_path(),
        Some("config/app.contract.json")
    );

    // 3. Opening and closing a second alternate config buffer MUST NOT clear the active one.
    eng.snapshot_mut()
        .set_document_overlay(
            "config/other-policy.json",
            "{ \"other\": true }",
            false,
            false,
        )
        .unwrap();
    eng.snapshot_mut()
        .clear_document_overlay("config/other-policy.json", None, true, false)
        .unwrap();
    assert_eq!(
        eng.snapshot().effective_policy_path(),
        Some("config/app-policy.json")
    );
    assert_eq!(eng.snapshot().effective_policy(), Some(valid_policy));

    eng.snapshot_mut()
        .set_document_overlay(
            "config/other.contract.json",
            "{ \"other\": true }",
            false,
            false,
        )
        .unwrap();
    eng.snapshot_mut()
        .clear_document_overlay("config/other.contract.json", None, false, true)
        .unwrap();
    assert_eq!(
        eng.snapshot().effective_flow_contract_path(),
        Some("config/app.contract.json")
    );
    assert!(eng.snapshot().effective_flow_contract().is_some());

    // Switching active policy overlay to a second alternate file with identical invalid JSON
    // updates diagnostic attribution (no stale cache hit) and closing the older inactive buffer
    // leaves the newly active buffer intact.
    eng.snapshot_mut()
        .set_document_overlay("config/app-policy.json", "{ bad", true, false)
        .unwrap();
    let d_first = eng.diagnose(true);
    assert!(
        d_first
            .diagnostics
            .iter()
            .any(|d| d.file == "config/app-policy.json" && d.code == "POLICY")
    );
    eng.snapshot_mut()
        .set_document_overlay("config/second-policy.json", "{ bad", true, false)
        .unwrap();
    let d_second = eng.diagnose(true);
    assert!(
        d_second
            .diagnostics
            .iter()
            .any(|d| d.file == "config/second-policy.json" && d.code == "POLICY"),
        "expected attribution to switch to config/second-policy.json: {:?}",
        d_second.diagnostics
    );
    eng.snapshot_mut()
        .clear_document_overlay("config/app-policy.json", None, true, false)
        .unwrap();
    assert_eq!(
        eng.snapshot().effective_policy_path(),
        Some("config/second-policy.json")
    );

    // 4. Discard unsaved draft without saving leaves no policy when none was persisted.
    eng.snapshot_mut()
        .clear_document_overlay("config/second-policy.json", None, true, false)
        .unwrap();
    assert_eq!(eng.snapshot().policy_path(), None);
    assert_eq!(eng.snapshot().effective_policy_path(), None);
    assert_eq!(eng.snapshot().effective_policy(), None);

    // 5. Discard unsaved draft restores prior persisted configuration when one exists.
    eng.snapshot_mut()
        .set_policy(Some("persisted/base-policy.json"), valid_policy)
        .unwrap();
    eng.snapshot_mut()
        .set_document_overlay("config/temp-policy.json", "{ bad temp", true, false)
        .unwrap();
    assert_eq!(
        eng.snapshot().policy_path(),
        Some("persisted/base-policy.json")
    );
    assert_eq!(
        eng.snapshot().effective_policy_path(),
        Some("config/temp-policy.json")
    );
    let temp_diag = eng.diagnose(true);
    assert!(
        temp_diag
            .diagnostics
            .iter()
            .any(|d| d.file == "config/temp-policy.json" && d.code == "POLICY")
    );

    eng.snapshot_mut()
        .clear_document_overlay("config/temp-policy.json", None, true, false)
        .unwrap();
    assert_eq!(
        eng.snapshot().policy_path(),
        Some("persisted/base-policy.json")
    );
    assert_eq!(
        eng.snapshot().effective_policy_path(),
        Some("persisted/base-policy.json")
    );
    assert_eq!(eng.snapshot().effective_policy(), Some(valid_policy));
    assert!(eng.diagnose(true).valid);

    // 6. Genuinely pathless inline overlays fall back to conventional filenames.
    let mut inline_snap = WorkspaceSnapshot::new();
    inline_snap.set_file("app.wodget", app).unwrap();
    inline_snap.set_entry("app.wodget").unwrap();
    inline_snap.set_policy_overlay("{ broken inline").unwrap();
    assert_eq!(inline_snap.effective_policy_path(), None);
    let inline_diag = IdeEngine::new(inline_snap).diagnose(true);
    assert!(
        inline_diag
            .diagnostics
            .iter()
            .any(|d| d.file == "policy.json" && d.code == "POLICY")
    );
}
