//! Comprehensive integration tests for `wodget::ide` incremental analysis core.

use std::collections::BTreeMap;
use wodget::ide::{
    CompileTarget, CompletionKind, DomVocabContext, FlowEndpointFilter, IdeEngine, ReferenceKind,
    SemanticTokenType, SymbolQuery, WorkspaceSnapshot, encode_lsp_delta, get_prompt, list_prompts,
    list_resources, read_resource,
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
