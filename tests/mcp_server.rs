//! End-to-end stdio JSON-RPC integration suite for `wodget mcp` (Phase 2).
//!
//! Covers:
//! - CLI argument parsing (`parse_cli_args`)
//! - Full JSON-RPC 2.0 sessions (newline-delimited default & Content-Length framing)
//! - All 13 core deterministic MCP tools + opt-in gating of `verify_synthetic_preview`
//! - Live compiler-generated MCP resources, resource templates, and prompts
//! - Security negative controls: path traversal, symlink escape, > 8 MiB frame cap,
//!   > 4 MiB overlay budget cap, --readonly enforcement, and panic containment
//! - Flow-violation witness accuracy: value flow, control flow, capability_occurrence,
//!   list-structure (`RequestListStructure`), and cross-actor store-relay transitions
//! - Warm incremental latency verification for small-app operations

use serde_json::{Value, json};
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use wodget::mcp::{
    McpConfig, McpServer, parse_cli_args,
    rpc::{
        ERR_INTERNAL, ERR_INVALID_REQUEST, ERR_METHOD_NOT_FOUND, ERR_RESOURCE_NOT_FOUND,
        MAX_RPC_FRAME_BYTES,
    },
    workspace::{WriteFaultAction, WriteFaultHook, WriteFaultPoint},
};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempWorkspace {
    root: PathBuf,
}

impl TempWorkspace {
    fn new(label: &str) -> Self {
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "wodget-mcp-test-{label}-{}-{seq}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("create temp workspace");
        Self { root }
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let full = self.root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&full, content).expect("write workspace file");
        full
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.root.join(rel)).expect("read workspace file")
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn hello_app() -> &'static str {
    r#"app "Hello, Wodget" {
  layout workspace {
    <main>
      <actor-slot name="greeter_slot" />
      <actor-slot name="board_slot" />
    </main>
  }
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
    view in greeter_slot {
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
    view in board_slot {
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
  "records": {
    "SearchReq": { "query": "text" },
    "SearchRes": { "hits": { "list": "text" } }
  },
  "data": {
    "board": { "fields": { "message": "text" } }
  },
  "capabilities": {
    "post": { "store": "board", "field": "message" }
  },
  "operations": {
    "search": {
      "kind": "query",
      "input": { "record": "SearchReq" },
      "output": { "record": "SearchRes" },
      "binding": "search_api"
    }
  },
  "providers": {
    "search_api": { "transport": "json", "path": "/api/search" }
  },
  "actors": {
    "greeter": { "reads": [], "uses": ["post"] },
    "reader": { "reads": ["board"], "uses": [] }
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
      "endpoint": { "kind": "user_input", "input": "actor:greeter/name", "field_path": [] }
    },
    {
      "id": "board_message",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "post", "field_path": [] }
    }
  ],
  "edges": [
    { "id": "name_stays_off_board", "from": "name", "to": "board_message", "label": "forbid" }
  ],
  "restrictions": []
}"#
}

fn rpc_req(server: &mut McpServer, id: i64, method: &str, params: Value) -> Value {
    let raw = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    })
    .to_string();
    let resp = server
        .handle_message(&raw)
        .expect("request must produce response");
    serde_json::from_str(&resp).expect("valid JSON-RPC response")
}

fn call_tool_ok(server: &mut McpServer, id: i64, name: &str, arguments: Value) -> Value {
    let resp = rpc_req(
        server,
        id,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    );
    assert!(
        resp.get("error").is_none(),
        "unexpected JSON-RPC error calling `{name}`: {resp}"
    );
    let result = &resp["result"];
    assert_eq!(
        result["isError"],
        json!(false),
        "tool `{name}` returned isError=true: {result}"
    );
    result["structuredContent"].clone()
}

fn call_tool_err(
    server: &mut McpServer,
    id: i64,
    name: &str,
    arguments: Value,
) -> (String, String) {
    let resp = rpc_req(
        server,
        id,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    );
    assert!(
        resp.get("error").is_none(),
        "expected tool error (isError=true), got protocol error for `{name}`: {resp}"
    );
    let result = &resp["result"];
    assert_eq!(
        result["isError"],
        json!(true),
        "expected isError=true calling `{name}`, got: {result}"
    );
    let code = result["structuredContent"]["error"]["code"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let msg = result["structuredContent"]["error"]["message"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    (code, msg)
}

#[test]
fn cli_parsing_accepts_both_forms_and_rejects_invalid_flags() {
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();

    let cfg1 = parse_cli_args(&s(&[
        "--workspace",
        "examples/hello",
        "--policy",
        "policy.json",
        "--flow-contract",
        "flow.contract.json",
        "--readonly",
        "--enable-browser-preview",
    ]))
    .expect("space-separated flags");
    assert_eq!(cfg1.workspace, PathBuf::from("examples/hello"));
    assert_eq!(cfg1.policy, Some(PathBuf::from("policy.json")));
    assert_eq!(
        cfg1.flow_contract,
        Some(PathBuf::from("flow.contract.json"))
    );
    assert!(cfg1.readonly);
    assert!(cfg1.enable_browser_preview);

    let cfg2 = parse_cli_args(&s(&[
        "--workspace=examples/hello",
        "--policy=policy.json",
        "--flow-contract=flow.contract.json",
    ]))
    .expect("equals-separated flags");
    assert_eq!(cfg2.workspace, PathBuf::from("examples/hello"));
    assert!(!cfg2.readonly);
    assert!(!cfg2.enable_browser_preview);

    // Negative cases: missing --workspace, unknown flag, duplicate flag, flag value on bool.
    assert!(parse_cli_args(&s(&[])).is_err());
    assert!(parse_cli_args(&s(&["--readonly"])).is_err());
    assert!(parse_cli_args(&s(&["--workspace", "dir", "--unknown"])).is_err());
    assert!(parse_cli_args(&s(&["--workspace", "dir", "--readonly=true"])).is_err());
    assert!(parse_cli_args(&s(&["--workspace", "dir", "--enable-browser-preview=1"])).is_err());
    assert!(parse_cli_args(&s(&["--workspace", "a", "--workspace", "b"])).is_err());
    assert!(parse_cli_args(&s(&["--workspace"])).is_err());
    assert!(parse_cli_args(&s(&["--workspace", "--readonly"])).is_err());
    assert!(parse_cli_args(&s(&["--workspace=dir", "extra_pos"])).is_err());
}

#[test]
fn full_mcp_session_exercises_all_13_core_tools_resources_and_prompts() {
    let ws = TempWorkspace::new("full-session");
    ws.write("app.wodget", hello_app());
    ws.write("policy.json", hello_policy());
    ws.write("flow.contract.json", hello_contract_pass());

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start MCP server");

    // 1. initialize + notifications/initialized + ping
    let init = rpc_req(
        &mut server,
        1,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "test-client", "version": "1.0" }
        }),
    );
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(init["result"]["serverInfo"]["name"], "wodget-mcp");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert!(init["result"]["capabilities"]["resources"].is_object());
    assert!(init["result"]["capabilities"]["prompts"].is_object());

    // Notification must not return a response.
    let notif = server.handle_message(
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
    );
    assert!(notif.is_none());

    let ping = rpc_req(&mut server, 2, "ping", json!({}));
    assert_eq!(ping["result"], json!({}));

    // 2. tools/list: exactly 13 core tools when --enable-browser-preview is false.
    let list = rpc_req(&mut server, 3, "tools/list", json!({}));
    let tool_names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(tool_names.len(), 13);
    for expected in [
        "diagnose",
        "apply_quick_fix",
        "format_source",
        "workspace_summary",
        "inspect_symbol",
        "find_references",
        "rename_symbol",
        "describe_policy",
        "query_dom_vocab",
        "list_flow_endpoints",
        "check_flow_contract",
        "explain_flow_violation",
        "compile_summary",
    ] {
        assert!(tool_names.contains(&expected), "missing tool `{expected}`");
    }
    assert!(!tool_names.contains(&"verify_synthetic_preview"));

    // 3. Tool: diagnose (baseline + speculative overlay)
    let diag = call_tool_ok(&mut server, 10, "diagnose", json!({}));
    assert_eq!(diag["valid"], json!(true));
    assert_eq!(diag["error_count"], json!(0));

    let broken_overlay = hello_app().replace("uses post;", "");
    let diag_overlay = call_tool_ok(
        &mut server,
        11,
        "diagnose",
        json!({
            "files_overlay": { "app.wodget": broken_overlay },
            "include_warnings": false
        }),
    );
    assert_eq!(diag_overlay["valid"], json!(false));
    assert!(diag_overlay["error_count"].as_u64().unwrap() >= 1);
    // Speculative overlay must not mutate baseline session state.
    let diag_again = call_tool_ok(&mut server, 12, "diagnose", json!({}));
    assert_eq!(diag_again["valid"], json!(true));

    // 4. Tool: workspace_summary
    let summary = call_tool_ok(&mut server, 13, "workspace_summary", json!({}));
    assert_eq!(summary["profile"], "web-uix-1");
    assert_eq!(summary["actors"], json!(["greeter", "reader"]));
    assert_eq!(
        summary["layout_slots"],
        json!(["greeter_slot", "board_slot"])
    );
    assert_eq!(summary["stores"], json!(["board"]));
    assert_eq!(summary["policy_path"], "policy.json");
    assert_eq!(summary["flow_contract_path"], "flow.contract.json");

    // 5. Tool: inspect_symbol (by name and by file/line/column)
    let sym = call_tool_ok(
        &mut server,
        14,
        "inspect_symbol",
        json!({ "symbol": "greeter.count" }),
    );
    assert_eq!(sym["kind"], "state");
    assert_eq!(sym["ty"], "number");
    assert_eq!(sym["owner"], "greeter");
    let decl_line = sym["declaration"]["span"]["start_line"].as_u64().unwrap();
    let decl_col = sym["declaration"]["span"]["start_col"].as_u64().unwrap();
    let sym_pos = call_tool_ok(
        &mut server,
        15,
        "inspect_symbol",
        json!({ "file": "app.wodget", "line": decl_line, "column": decl_col }),
    );
    assert_eq!(sym_pos["name"], "count");

    // 6. Tool: find_references
    let refs = call_tool_ok(
        &mut server,
        16,
        "find_references",
        json!({ "symbol": "post" }),
    );
    assert!(refs["count"].as_u64().unwrap() >= 2);
    assert!(
        refs["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "capability_invoke")
    );

    // 7. Tool: describe_policy (compact + operation filter + adapter filter)
    let pol_compact = call_tool_ok(&mut server, 17, "describe_policy", json!({}));
    assert_eq!(pol_compact["schema_version"], 3);
    assert_eq!(pol_compact["expanded"], json!(false));

    let pol_op = call_tool_ok(
        &mut server,
        18,
        "describe_policy",
        json!({ "operation": "search" }),
    );
    assert_eq!(pol_op["expanded"], json!(true));
    assert!(pol_op["operations"][0]["input_schema"]["SearchReq"].is_object());

    let pol_adapter = call_tool_ok(
        &mut server,
        19,
        "describe_policy",
        json!({ "adapter": "external_open" }),
    );
    assert_eq!(
        pol_adapter["host_adapters"][0]["flow_effect"],
        "host_effect:external_open"
    );

    let review = call_tool_ok(
        &mut server,
        900,
        "describe_policy",
        json!({"transfer":{
            "source":include_str!("../docs/t1-upload.wodget.txt"),
            "policy":include_str!("../docs/t1-upload.policy.json"),
            "plan":include_str!("../docs/t1-upload.plan.json")
        }}),
    );
    assert_eq!(review["actions"]["send"], json!(["upload_document"]));
    assert_eq!(
        review["connect_src"],
        json!(["https://app.example.invalid"])
    );
    assert!(
        review["flows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|flow| flow["to"] == "upload_document.direct.payload.file_content")
    );

    // 8. Tool: query_dom_vocab
    let dom_script = call_tool_ok(
        &mut server,
        20,
        "query_dom_vocab",
        json!({ "tag": "script", "context": "template" }),
    );
    assert_eq!(dom_script["allowed"], json!(false));

    let dom_style_wfrm = call_tool_ok(
        &mut server,
        21,
        "query_dom_vocab",
        json!({ "tag": "div", "attr": "style", "value": "--gap:8px", "context": "wfrm" }),
    );
    assert_eq!(dom_style_wfrm["attr_validation"]["allowed"], json!(true));

    let dom_cid_ssr = call_tool_ok(
        &mut server,
        22,
        "query_dom_vocab",
        json!({ "tag": "input", "attr": "data-wodget-cid", "value": "a0/0", "context": "ssr_adopt" }),
    );
    assert_eq!(dom_cid_ssr["void_element"], json!(true));
    assert_eq!(dom_cid_ssr["attr_validation"]["allowed"], json!(true));

    // 9. Tool: list_flow_endpoints
    let endpoints = call_tool_ok(
        &mut server,
        23,
        "list_flow_endpoints",
        json!({ "kind": "all" }),
    );
    assert_eq!(endpoints["schema_version"], 2);
    assert!(
        endpoints["endpoints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["endpoint_kind"] == "user_input")
    );
    assert!(
        endpoints["endpoints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["endpoint_kind"] == "capability_occurrence")
    );

    // 10. Tool: check_flow_contract
    let fc_pass = call_tool_ok(
        &mut server,
        24,
        "check_flow_contract",
        json!({ "require_contract": true }),
    );
    assert_eq!(fc_pass["passed"], json!(true));
    assert_eq!(fc_pass["contract_identity"].as_str().unwrap().len(), 64);

    // 11. Tool: explain_flow_violation (passing rule still returns valid structured report)
    let fc_exp = call_tool_ok(
        &mut server,
        25,
        "explain_flow_violation",
        json!({ "rule_id": "name_stays_off_board" }),
    );
    assert_eq!(fc_exp["rule_id"], "name_stays_off_board");
    assert_eq!(fc_exp["status"], "passed");

    // 12. Tool: compile_summary (wasm isolated & web)
    let wasm_sum = call_tool_ok(
        &mut server,
        26,
        "compile_summary",
        json!({ "target": "wasm", "per_actor_isolation": true }),
    );
    assert_eq!(wasm_sum["actors"], json!(["greeter", "reader"]));
    assert_eq!(wasm_sum["per_actor_isolation"], json!(true));
    assert!(wasm_sum["relay_edge_count"].as_u64().unwrap() >= 1);
    assert!(wasm_sum["total_bundle_bytes"].as_u64().unwrap() > 0);
    assert_eq!(wasm_sum["wfrm_abi_version"], 1);
    assert_eq!(wasm_sum["dom_vocab_abi_version"], 1);
    assert!(wasm_sum["fetch_profile"]["status"].is_string());

    let web_sum = call_tool_ok(
        &mut server,
        27,
        "compile_summary",
        json!({ "target": "web", "per_actor_isolation": false }),
    );
    assert_eq!(web_sum["target"], "web");
    assert_eq!(web_sum["fetch_profile"]["ses_required"], json!(true));

    // 13. Tool: format_source (preview + write)
    let fmt_preview = call_tool_ok(
        &mut server,
        28,
        "format_source",
        json!({ "files": ["app.wodget", "policy.json"], "write": false }),
    );
    assert_eq!(fmt_preview["write"], json!(false));
    assert_eq!(fmt_preview["written_count"], 0);
    assert_eq!(fmt_preview["files"].as_array().unwrap().len(), 2);

    let fmt_write = call_tool_ok(
        &mut server,
        29,
        "format_source",
        json!({ "files": ["app.wodget"], "write": true }),
    );
    assert_eq!(fmt_write["write"], json!(true));
    // Re-running format_source must show changed == false (idempotent).
    let fmt_check = call_tool_ok(
        &mut server,
        30,
        "format_source",
        json!({ "files": ["app.wodget"], "write": false }),
    );
    assert_eq!(fmt_check["files"][0]["changed"], json!(false));

    // 14. Tool: rename_symbol (dry_run + actual disk write)
    let ren_dry = call_tool_ok(
        &mut server,
        31,
        "rename_symbol",
        json!({ "symbol": "greeter.count", "new_name": "clicks", "dry_run": true }),
    );
    assert_eq!(ren_dry["dry_run"], json!(true));
    assert_eq!(ren_dry["post_rename_error_count"], 0);
    assert!(ws.read("app.wodget").contains("state count: number"));

    let ren_apply = call_tool_ok(
        &mut server,
        32,
        "rename_symbol",
        json!({ "symbol": "greeter.count", "new_name": "clicks", "dry_run": false }),
    );
    assert_eq!(ren_apply["dry_run"], json!(false));
    assert_eq!(ren_apply["post_rename_error_count"], 0);
    assert!(ws.read("app.wodget").contains("state clicks: number"));
    assert!(!ws.read("app.wodget").contains("state count: number"));

    // 15. Resources & resource templates
    let res_list = rpc_req(&mut server, 40, "resources/list", json!({}));
    let uris: Vec<&str> = res_list["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    for expected in [
        "wodget://docs/overview",
        "wodget://docs/builtins",
        "wodget://docs/flow-contracts",
        "wodget://docs/dom-vocabulary",
        "wodget://docs/capabilities",
        "wodget://errors/index",
        "wodget://examples/hello",
    ] {
        assert!(uris.contains(&expected), "missing resource `{expected}`");
    }

    let tpl_list = rpc_req(&mut server, 41, "resources/templates/list", json!({}));
    let templates: Vec<&str> = tpl_list["result"]["resourceTemplates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["uriTemplate"].as_str().unwrap())
        .collect();
    assert!(templates.contains(&"wodget://errors/{code}"));
    assert!(templates.contains(&"wodget://examples/{name}"));

    for uri in [
        "wodget://docs/overview",
        "wodget://docs/builtins",
        "wodget://docs/flow-contracts",
        "wodget://docs/dom-vocabulary",
        "wodget://docs/capabilities",
        "wodget://errors/index",
        "wodget://errors/FLOW_CONTRACT_VIOLATION",
        "wodget://examples/hello",
    ] {
        let read = rpc_req(&mut server, 42, "resources/read", json!({ "uri": uri }));
        assert!(
            !read["result"]["contents"][0]["text"]
                .as_str()
                .unwrap()
                .is_empty(),
            "empty resource {uri}"
        );
    }

    let missing_res = rpc_req(
        &mut server,
        43,
        "resources/read",
        json!({ "uri": "wodget://docs/does-not-exist" }),
    );
    assert_eq!(missing_res["error"]["code"], ERR_RESOURCE_NOT_FOUND);

    // 16. Prompts
    let p_list = rpc_req(&mut server, 50, "prompts/list", json!({}));
    assert_eq!(p_list["result"]["prompts"][0]["name"], "wodget_build_app");

    let p_get = rpc_req(
        &mut server,
        51,
        "prompts/get",
        json!({
            "name": "wodget_build_app",
            "arguments": { "goal": "Build confined inbox" }
        }),
    );
    let msg_text = p_get["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(msg_text.contains("Build confined inbox"));
    assert!(msg_text.contains("explain_flow_violation"));
}

#[test]
fn apply_quick_fix_previews_and_persists_atomically_to_disk() {
    let ws = TempWorkspace::new("quickfix");
    let broken = r#"app "NeedsUses" {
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
    ws.write("app.wodget", broken);
    ws.write("policy.json", policy);

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start server");
    let diag = call_tool_ok(&mut server, 1, "diagnose", json!({}));
    assert_eq!(diag["valid"], json!(false));

    let diags = diag["diagnostics"].as_array().unwrap();
    let (diag_code, fix_idx) = diags
        .iter()
        .find_map(|d| {
            let code = d["code"].as_str()?;
            let idx = d["quick_fixes"]
                .as_array()?
                .iter()
                .position(|f| f["title"].as_str().unwrap_or("").contains("uses post"))?;
            Some((code.to_owned(), idx))
        })
        .expect("expected quick fix inserting `uses post`");

    // Dry-run returns unified diff and leaves disk untouched.
    let dry = call_tool_ok(
        &mut server,
        2,
        "apply_quick_fix",
        json!({
            "file": "app.wodget",
            "diagnostic_code": diag_code,
            "fix_index": fix_idx,
            "dry_run": true
        }),
    );
    assert_eq!(dry["dry_run"], json!(true));
    assert_eq!(dry["diagnose"]["valid"], json!(true));
    assert!(
        dry["diffs"]["app.wodget"]
            .as_str()
            .unwrap()
            .contains("+    uses post;")
    );
    assert!(!ws.read("app.wodget").contains("uses post;"));

    // Write mode persists atomically to disk and re-runs diagnose.
    let applied = call_tool_ok(
        &mut server,
        3,
        "apply_quick_fix",
        json!({
            "file": "app.wodget",
            "diagnostic_code": diag_code,
            "fix_index": fix_idx,
            "dry_run": false
        }),
    );
    assert_eq!(applied["dry_run"], json!(false));
    assert_eq!(applied["diagnose"]["valid"], json!(true));
    assert!(ws.read("app.wodget").contains("uses post;"));
}

#[test]
fn stdio_serve_supports_newline_and_content_length_framing() {
    let ws = TempWorkspace::new("framing");
    ws.write("app.wodget", hello_app());
    ws.write("policy.json", hello_policy());

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start server");

    // 1. Newline-delimited JSON stream (MCP stdio default)
    let req1 = json!({"jsonrpc":"2.0","id":1,"method":"ping"}).to_string();
    let notif = json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string();
    let req2 = json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}).to_string();
    let input = format!("{req1}\n{notif}\n{req2}\n");

    let mut out_buf = Vec::new();
    server
        .serve(Cursor::new(input.as_bytes()), &mut out_buf)
        .expect("serve newline stream");
    let out_str = String::from_utf8(out_buf).unwrap();
    let lines: Vec<&str> = out_str.lines().collect();
    // Notification emitted no response -> exactly 2 response lines.
    assert_eq!(lines.len(), 2);
    let r1: Value = serde_json::from_str(lines[0]).unwrap();
    let r2: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(r1["id"], 1);
    assert_eq!(r2["id"], 2);
    assert_eq!(r2["result"]["tools"].as_array().unwrap().len(), 13);

    // 2. Content-Length framed stream responds with Content-Length framing.
    let body = json!({"jsonrpc":"2.0","id":9,"method":"ping"}).to_string();
    let cl_input = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
    let mut cl_out = Vec::new();
    server
        .serve(Cursor::new(cl_input.as_bytes()), &mut cl_out)
        .expect("serve Content-Length stream");
    let cl_str = String::from_utf8(cl_out).unwrap();
    assert!(cl_str.starts_with("Content-Length: "));
    let (_, cl_body) = cl_str.split_once("\r\n\r\n").unwrap();
    let cl_json: Value = serde_json::from_str(cl_body).unwrap();
    assert_eq!(cl_json["id"], 9);
    assert_eq!(cl_json["result"], json!({}));
}

#[test]
fn security_negative_controls_path_traversal_readonly_budgets_gating_and_panic_containment() {
    let ws = TempWorkspace::new("security");
    let outside = TempWorkspace::new("outside");
    let secret_file = outside.write("secret.wodget", "app \"Secret\" { layout workspace; }\n");
    outside.write("outside_policy.json", hello_policy());

    let broken = r#"app "NeedsUses" {
  layout workspace;
  data board { message: text = ""; }
  capability post writes board.message;
  actor sender {
    state msg: text = "hi";
    action send() { invoke post(msg); }
    view { <button on:click={send()}>Send</button> }
  }
}
"#;
    let policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "sender": { "reads": [], "uses": ["post"] } }
}"#;
    ws.write("app.wodget", broken);
    ws.write("policy.json", policy);

    // 1. CLI --policy outside workspace must fail closed.
    let mut bad_cfg = McpConfig::new(ws.path());
    bad_cfg.policy = Some(PathBuf::from("../outside_policy.json"));
    assert!(McpServer::new(bad_cfg).is_err());

    // 2. Start server in --readonly mode with browser preview DISABLED.
    let mut ro_cfg = McpConfig::new(ws.path());
    ro_cfg.readonly = true;
    ro_cfg.enable_browser_preview = false;
    let mut server = McpServer::new(ro_cfg).expect("start readonly server");

    // 3. Path traversal & invalid paths rejected across tools.
    for bad_path in [
        "../secret.wodget",
        "sub/../../secret.wodget",
        "/etc/passwd",
        "C:/Windows/win.ini",
        "bad\0name.wodget",
    ] {
        let (c1, _) = call_tool_err(&mut server, 1, "diagnose", json!({ "entry": bad_path }));
        assert_eq!(c1, "INVALID_PATH", "diagnose entry `{bad_path}`");

        let (c2, _) = call_tool_err(
            &mut server,
            2,
            "diagnose",
            json!({ "files_overlay": { bad_path: "app \"X\" { layout workspace; }" } }),
        );
        assert_eq!(c2, "INVALID_PATH", "diagnose overlay `{bad_path}`");

        let (c3, _) = call_tool_err(
            &mut server,
            3,
            "format_source",
            json!({ "files": [bad_path], "write": false }),
        );
        assert_eq!(c3, "INVALID_PATH", "format_source `{bad_path}`");

        let (c4, _) = call_tool_err(
            &mut server,
            4,
            "describe_policy",
            json!({ "policy": bad_path }),
        );
        assert_eq!(c4, "INVALID_PATH", "describe_policy `{bad_path}`");
    }

    // 4. Symlink escape test (skip gracefully only if OS refuses symlink creation without privilege).
    let link_path = ws.path().join("escape_link.wodget");
    let link_created = {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&secret_file, &link_path).is_ok()
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(&secret_file, &link_path).is_ok()
        }
    };
    if link_created {
        let (code, _) = call_tool_err(
            &mut server,
            5,
            "format_source",
            json!({ "files": ["escape_link.wodget"], "write": false }),
        );
        assert_eq!(code, "SYMLINK_DISALLOWED");

        let (code2, _) = call_tool_err(
            &mut server,
            6,
            "diagnose",
            json!({ "entry": "escape_link.wodget" }),
        );
        assert_eq!(code2, "SYMLINK_DISALLOWED");
    }

    // 5. --readonly blocks write mutations while allowing dry-run / read previews.
    let diag = call_tool_ok(&mut server, 10, "diagnose", json!({}));
    let (diag_code, fix_idx) = diag["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|d| {
            let code = d["code"].as_str()?;
            let idx = d["quick_fixes"]
                .as_array()?
                .iter()
                .position(|f| f["title"].as_str().unwrap_or("").contains("uses post"))?;
            Some((code.to_owned(), idx))
        })
        .expect("quick fix available");

    let (ro_qf, _) = call_tool_err(
        &mut server,
        11,
        "apply_quick_fix",
        json!({ "file": "app.wodget", "diagnostic_code": diag_code, "fix_index": fix_idx, "dry_run": false }),
    );
    assert_eq!(ro_qf, "READONLY_WORKSPACE");

    // dry_run: true MUST succeed in --readonly mode.
    let qf_dry = call_tool_ok(
        &mut server,
        12,
        "apply_quick_fix",
        json!({ "file": "app.wodget", "diagnostic_code": diag_code, "fix_index": fix_idx, "dry_run": true }),
    );
    assert_eq!(qf_dry["dry_run"], json!(true));

    let (ro_fmt, _) = call_tool_err(
        &mut server,
        13,
        "format_source",
        json!({ "files": ["app.wodget"], "write": true }),
    );
    assert_eq!(ro_fmt, "READONLY_WORKSPACE");

    let fmt_read = call_tool_ok(
        &mut server,
        14,
        "format_source",
        json!({ "files": ["app.wodget"], "write": false }),
    );
    assert_eq!(fmt_read["written_count"], 0);

    let (ro_ren, _) = call_tool_err(
        &mut server,
        15,
        "rename_symbol",
        json!({ "symbol": "sender.msg", "new_name": "text_body", "dry_run": false }),
    );
    assert_eq!(ro_ren, "READONLY_WORKSPACE");

    let ren_dry = call_tool_ok(
        &mut server,
        16,
        "rename_symbol",
        json!({ "symbol": "sender.msg", "new_name": "text_body", "dry_run": true }),
    );
    assert_eq!(ren_dry["dry_run"], json!(true));
    // Disk remains untouched.
    assert_eq!(ws.read("app.wodget"), broken);

    // 6. > 4 MiB overlay budget rejected cleanly.
    let oversized_overlay = "a".repeat(wodget::ide::MAX_OVERLAY_BYTES + 1);
    let (ov_code, _) = call_tool_err(
        &mut server,
        20,
        "diagnose",
        json!({ "files_overlay": { "app.wodget": oversized_overlay } }),
    );
    assert_eq!(ov_code, "OVERLAY_BUDGET_EXCEEDED");

    // 7. verify_synthetic_preview hidden & rejected without --enable-browser-preview.
    let tools = rpc_req(&mut server, 30, "tools/list", json!({}));
    assert!(
        !tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "verify_synthetic_preview")
    );
    let preview_denied = rpc_req(
        &mut server,
        31,
        "tools/call",
        json!({
            "name": "verify_synthetic_preview",
            "arguments": { "entry": "app.wodget", "policy": "policy.json" }
        }),
    );
    assert_eq!(preview_denied["error"]["code"], ERR_METHOD_NOT_FOUND);

    // When --enable-browser-preview IS set, verify_synthetic_preview appears in tools/list
    // and enforces path confinement on entry/policy.
    let mut bp_cfg = McpConfig::new(ws.path());
    bp_cfg.enable_browser_preview = true;
    let mut bp_server = McpServer::new(bp_cfg).expect("start preview-enabled server");
    let bp_tools = rpc_req(&mut bp_server, 32, "tools/list", json!({}));
    assert!(
        bp_tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "verify_synthetic_preview")
    );
    let (bp_trav, _) = call_tool_err(
        &mut bp_server,
        33,
        "verify_synthetic_preview",
        json!({ "entry": "../secret.wodget", "policy": "policy.json" }),
    );
    assert_eq!(bp_trav, "INVALID_PATH");

    // 8. > 8 MiB RPC frame rejected BEFORE parsing/allocation without crashing.
    // 8a. Via Content-Length header declaring > 8 MiB (tested with small trailing payload to prove
    // it never allocates 9 MiB and still serves a subsequent message cleanly).
    let oversized_len = MAX_RPC_FRAME_BYTES + 1024;
    let cl_huge = format!("Content-Length: {oversized_len}\r\n\r\n");
    let mut out_huge = Vec::new();
    server
        .serve(Cursor::new(cl_huge.as_bytes()), &mut out_huge)
        .expect("serve oversized Content-Length");
    let out_huge_str = String::from_utf8(out_huge).unwrap();
    let (_, huge_body) = out_huge_str.split_once("\r\n\r\n").unwrap();
    let huge_resp: Value = serde_json::from_str(huge_body).unwrap();
    assert_eq!(huge_resp["error"]["code"], ERR_INVALID_REQUEST);

    // 8b. Via newline-delimited > 8 MiB line followed by a valid `ping`.
    let mut nl_stream = vec![b'x'; MAX_RPC_FRAME_BYTES + 64];
    nl_stream.push(b'\n');
    nl_stream.extend_from_slice(br#"{"jsonrpc":"2.0","id":77,"method":"ping"}"#);
    nl_stream.push(b'\n');
    let mut nl_out = Vec::new();
    server
        .serve(Cursor::new(nl_stream), &mut nl_out)
        .expect("serve oversized newline stream");
    let nl_out_str = String::from_utf8(nl_out).unwrap();
    let nl_lines: Vec<&str> = nl_out_str.lines().collect();
    assert_eq!(nl_lines.len(), 2);
    let err_line: Value = serde_json::from_str(nl_lines[0]).unwrap();
    let ok_line: Value = serde_json::from_str(nl_lines[1]).unwrap();
    assert_eq!(err_line["error"]["code"], ERR_INVALID_REQUEST);
    assert_eq!(ok_line["id"], 77);
    assert_eq!(ok_line["result"], json!({}));

    // 9. Panic containment at request boundary: panic returns -32603, session stays intact.
    fn simulated_panic(
        _srv: &mut McpServer,
        _params: &Value,
    ) -> Result<Value, wodget::mcp::rpc::RpcError> {
        panic!("simulated internal panic");
    }
    server.register_custom_handler("test/panic", simulated_panic);
    let panic_resp = rpc_req(&mut server, 90, "test/panic", json!({}));
    assert_eq!(panic_resp["id"], 90);
    assert_eq!(panic_resp["error"]["code"], ERR_INTERNAL);
    assert!(
        panic_resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("simulated internal panic")
    );
    // Subsequent requests still succeed without corrupted state.
    let post_ping = rpc_req(&mut server, 91, "ping", json!({}));
    assert_eq!(post_ping["result"], json!({}));
    let post_summary = call_tool_ok(&mut server, 92, "workspace_summary", json!({}));
    assert_eq!(post_summary["actors"], json!(["sender"]));
}

#[test]
fn flow_violation_witness_covers_value_store_relay_control_occurrence_and_list_structure() {
    // 1. Value flow + cross-actor store-relay transition.
    {
        let ws = TempWorkspace::new("flow-relay");
        ws.write(
            "app.wodget",
            r#"app "RelayLeak" {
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
"#,
        );
        ws.write(
            "policy.json",
            r#"{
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
}"#,
        );
        ws.write(
            "flow.contract.json",
            r#"{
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
}"#,
        );

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start relay server");
        let check = call_tool_ok(
            &mut server,
            1,
            "check_flow_contract",
            json!({ "require_contract": true }),
        );
        assert_eq!(check["passed"], json!(false));
        assert_eq!(check["rules"][0]["status"], "violated");
        assert_eq!(check["rules"][0]["dependency"], "value");

        let exp = call_tool_ok(
            &mut server,
            2,
            "explain_flow_violation",
            json!({ "rule_id": "ssn_confined_to_staging", "from": "ssn" }),
        );
        assert_eq!(exp["status"], "violated");
        assert_eq!(exp["dependency"], "value");
        assert_eq!(exp["classification"], "payload");
        let hops = exp["hops"].as_array().unwrap();
        assert!(!hops.is_empty());
        assert!(
            hops.iter().any(|h| h["to_place"]
                .as_str()
                .unwrap_or("")
                .contains("store:staging.secret")),
            "expected store relay hop in {hops:?}"
        );
        assert!(
            hops.iter()
                .any(|h| h.get("actor_or_store_transition").is_some()),
            "expected actor_or_store_transition metadata in {hops:?}"
        );
        assert!(!exp["remediations"].as_array().unwrap().is_empty());
    }

    // 2. Control flow + capability_occurrence violation.
    {
        let ws = TempWorkspace::new("flow-control-occ");
        ws.write(
            "app.wodget",
            r#"app "ControlOcc" {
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
"#,
        );
        ws.write(
            "policy.json",
            r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "flag": "text" } } },
  "capabilities": { "ping": { "store": "board", "field": "flag" } },
  "actors": { "intake": { "reads": [], "uses": ["ping"] } }
}"#,
        );
        ws.write(
            "flow.contract.json",
            r#"{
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
}"#,
        );

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start control server");
        let exp = call_tool_ok(
            &mut server,
            1,
            "explain_flow_violation",
            json!({ "rule_id": "no_ping_occurrence" }),
        );
        assert_eq!(exp["status"], "violated");
        assert_eq!(exp["dependency"], "control");
        assert_eq!(exp["classification"], "capability_occurrence");
        assert!(
            exp["hops"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| h["dependency"] == "control")
        );
    }

    // 3. List-structure (`RequestListStructure`) violation via allow_only permitting
    // only element field `items[].safe` while secret controls list length.
    {
        let ws = TempWorkspace::new("flow-list-structure");
        ws.write(
            "app.wodget",
            r#"app "ListStructureLeak" {
  layout workspace;
  record Item { safe: text; }
  record Payload { items: list<Item>; }
  record Ack { ok: bool; }
  capability submit mutation(Payload) -> Ack;
  actor form_actor {
    uses submit;
    state x: text = "";
    state rows: list<Item> = [];
    action send() {
      if (x == "yes") {
        set rows = [Item { safe: "a" }];
      } else {
        set rows = [];
      }
      let _r = await submit(Payload { items: rows });
    }
    view {
      <section>
        <input input="x" bind:value={x}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#,
        );
        ws.write(
            "policy.json",
            r#"{
  "schema_version": 3,
  "records": {
    "Item": { "safe": "text" },
    "Payload": { "items": { "list": { "record": "Item" } } },
    "Ack": { "ok": "bool" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "submit": {
      "kind": "mutation",
      "input": { "record": "Payload" },
      "output": { "record": "Ack" },
      "binding": "submit_api"
    }
  },
  "providers": {
    "submit_api": { "transport": "json", "path": "/api/submit" }
  },
  "actors": {
    "form_actor": { "reads": [], "uses": ["submit"] }
  }
}"#,
        );
        ws.write(
            "flow.contract.json",
            r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "src",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:form_actor/x", "field_path": [] }
    },
    {
      "id": "allow_safe_elem",
      "kind": "sink",
      "endpoint": {
        "kind": "capability_argument",
        "capability": "submit",
        "field_path": ["items", { "each": true }, "safe"]
      }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "only_safe_elem",
      "from": "src",
      "label": "allow_only",
      "allow": ["allow_safe_elem"]
    }
  ]
}"#,
        );

        let mut server =
            McpServer::new(McpConfig::new(ws.path())).expect("start list-structure server");
        let check = call_tool_ok(
            &mut server,
            1,
            "check_flow_contract",
            json!({ "require_contract": true }),
        );
        assert_eq!(check["passed"], json!(false));

        let exp = call_tool_ok(
            &mut server,
            2,
            "explain_flow_violation",
            json!({ "rule_id": "only_safe_elem", "from": "src" }),
        );
        assert_eq!(exp["status"], "violated");
        assert_eq!(exp["classification"], "list_structure");
        assert!(
            exp["hops"].as_array().unwrap().iter().any(|h| h["to_place"]
                .as_str()
                .unwrap_or("")
                .contains("request_list_structure")),
            "expected RequestListStructure hop in {exp:?}"
        );
    }
}

#[test]
fn warm_incremental_latency_is_fast_for_small_app() {
    let ws = TempWorkspace::new("latency");
    ws.write("app.wodget", hello_app());
    ws.write("policy.json", hello_policy());
    ws.write("flow.contract.json", hello_contract_pass());

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start latency server");

    // Warm up caches once.
    let _ = call_tool_ok(&mut server, 1, "diagnose", json!({}));
    let _ = call_tool_ok(
        &mut server,
        2,
        "inspect_symbol",
        json!({ "symbol": "greeter.count" }),
    );
    let _ = call_tool_ok(
        &mut server,
        3,
        "query_dom_vocab",
        json!({ "tag": "input", "attr": "type", "context": "template" }),
    );
    let _ = call_tool_ok(&mut server, 4, "describe_policy", json!({}));
    let _ = call_tool_ok(
        &mut server,
        5,
        "explain_flow_violation",
        json!({ "rule_id": "name_stays_off_board" }),
    );

    let t_diag = Instant::now();
    let diag = call_tool_ok(&mut server, 10, "diagnose", json!({}));
    let diag_ms = t_diag.elapsed().as_millis();
    assert_eq!(diag["valid"], json!(true));

    let t_sym = Instant::now();
    let _ = call_tool_ok(
        &mut server,
        11,
        "inspect_symbol",
        json!({ "symbol": "greeter.count" }),
    );
    let sym_ms = t_sym.elapsed().as_millis();

    let t_dom = Instant::now();
    let _ = call_tool_ok(
        &mut server,
        12,
        "query_dom_vocab",
        json!({ "tag": "input", "attr": "type", "context": "template" }),
    );
    let dom_ms = t_dom.elapsed().as_millis();

    let t_pol = Instant::now();
    let _ = call_tool_ok(&mut server, 13, "describe_policy", json!({}));
    let pol_ms = t_pol.elapsed().as_millis();

    let t_exp = Instant::now();
    let _ = call_tool_ok(
        &mut server,
        14,
        "explain_flow_violation",
        json!({ "rule_id": "name_stays_off_board" }),
    );
    let exp_ms = t_exp.elapsed().as_millis();

    // Generous ceilings in debug test profile (Section 6 targets are measured on release builds).
    let ceiling_ms: u128 = if cfg!(debug_assertions) { 1_000 } else { 50 };
    assert!(
        diag_ms <= ceiling_ms,
        "warm diagnose took {diag_ms} ms (ceiling {ceiling_ms} ms)"
    );
    assert!(
        sym_ms <= ceiling_ms,
        "warm inspect_symbol took {sym_ms} ms (ceiling {ceiling_ms} ms)"
    );
    assert!(
        dom_ms <= ceiling_ms,
        "warm query_dom_vocab took {dom_ms} ms (ceiling {ceiling_ms} ms)"
    );
    assert!(
        pol_ms <= ceiling_ms,
        "warm describe_policy took {pol_ms} ms (ceiling {ceiling_ms} ms)"
    );
    assert!(
        exp_ms <= ceiling_ms,
        "warm explain_flow_violation took {exp_ms} ms (ceiling {ceiling_ms} ms)"
    );
}

fn call_tool_err_obj(server: &mut McpServer, id: i64, name: &str, arguments: Value) -> Value {
    let resp = rpc_req(
        server,
        id,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    );
    assert!(
        resp.get("error").is_none(),
        "expected tool error (isError=true), got protocol error for `{name}`: {resp}"
    );
    let result = &resp["result"];
    assert_eq!(
        result["isError"],
        json!(true),
        "expected isError=true calling `{name}`, got: {result}"
    );
    result["structuredContent"]["error"].clone()
}

fn assert_no_temp_files(root: &Path) {
    fn walk(dir: &Path) {
        for entry in fs::read_dir(dir).expect("read dir for temp check") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            if path.is_dir() {
                walk(&path);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                assert!(
                    !(name.starts_with(".wodget-mcp-") && name.ends_with(".tmp")),
                    "stale transactional temp file leaked: {}",
                    path.display()
                );
            }
        }
    }
    walk(root);
}

fn line_col_of(src: &str, needle: &str) -> (usize, usize) {
    let byte_idx = src
        .find(needle)
        .unwrap_or_else(|| panic!("needle `{needle}` not found in:\n{src}"));
    let prefix = &src[..byte_idx];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = match prefix.rfind('\n') {
        Some(nl) => prefix[nl + 1..].chars().count() + 1,
        None => prefix.chars().count() + 1,
    };
    (line, col)
}

#[test]
fn mcp_refreshes_workspace_inputs_between_requests_and_scopes_overlays() {
    let ws = TempWorkspace::new("item4-refresh");

    let ui_v1 = r#"module {
  export component Badge {
    prop label: text;
    view {
      <span class="badge">{label}</span>
    }
  }
}
"#;
    let app_v1 = r#"app "RefreshDemo" {
  import { Badge } from "./ui.wodget";
  layout workspace {
    <main>
      <actor-slot name="main_slot" />
    </main>
  }
  data board {
    message: text = "";
  }
  capability post writes board.message;
  actor greeter {
    uses post;
    state count: number = 10;
    state note: text = "";
    action share() {
      invoke post("v1:" + text(count));
    }
    view in main_slot {
      <section>
        <Badge label="hello"></Badge>
        <input input="note" bind:value={note}>
        <button on:click={share()}>Share</button>
      </section>
    }
  }
}
"#;
    let policy_v1 = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "greeter": { "reads": [], "uses": ["post"] } }
}"#;
    let contract_pass = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "note",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:greeter/note", "field_path": [] }
    },
    {
      "id": "board_msg",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "post", "field_path": [] }
    }
  ],
  "edges": [
    { "id": "note_off_board", "from": "note", "to": "board_msg", "label": "forbid" }
  ],
  "restrictions": []
}"#;

    ws.write("ui.wodget", ui_v1);
    ws.write("app.wodget", app_v1);
    ws.write("policy.json", policy_v1);
    ws.write("flow.contract.json", contract_pass);

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start MCP server");

    // Baseline checks in one session + verify AnalysisCache stays warm across unchanged refresh.
    let d1 = call_tool_ok(&mut server, 1, "diagnose", json!({}));
    assert_eq!(d1["valid"], json!(true));
    assert_eq!(d1["semantic_checks_run"], json!(true));
    let stats_after_1 = server.engine().cache_stats();

    let d1_repeat = call_tool_ok(&mut server, 2, "diagnose", json!({}));
    assert_eq!(d1_repeat["valid"], json!(true));
    let stats_after_2 = server.engine().cache_stats();
    assert!(
        stats_after_2.program_hits > stats_after_1.program_hits
            || stats_after_2.file_parse_hits > stats_after_1.file_parse_hits,
        "expected AnalysisCache reuse across unchanged refresh: before={stats_after_1:?} after={stats_after_2:?}"
    );

    let sym1 = call_tool_ok(
        &mut server,
        3,
        "inspect_symbol",
        json!({ "symbol": "greeter.count" }),
    );
    assert_eq!(sym1["name"], "count");

    let preview_args = json!({ "entry": "app.wodget", "policy": "policy.json" });
    let prev1 = server
        .build_preview_request(preview_args.as_object().unwrap())
        .expect("preview request v1");
    assert!(prev1.sources["app.wodget"].contains("state count: number = 10;"));
    assert!(prev1.sources["ui.wodget"].contains("class=\"badge\""));

    // 1. Same-length external edit to `app.wodget`: `count` -> `total` (exact same byte length!).
    let app_same_len = app_v1.replace("count", "total");
    assert_eq!(
        app_same_len.len(),
        app_v1.len(),
        "test must exercise a same-length edit"
    );
    ws.write("app.wodget", &app_same_len);

    let d_same_len = call_tool_ok(&mut server, 4, "diagnose", json!({}));
    assert_eq!(d_same_len["valid"], json!(true));
    let sym_total = call_tool_ok(
        &mut server,
        5,
        "inspect_symbol",
        json!({ "symbol": "greeter.total" }),
    );
    assert_eq!(sym_total["name"], "total");
    let (old_code, _) = call_tool_err(
        &mut server,
        6,
        "inspect_symbol",
        json!({ "symbol": "greeter.count" }),
    );
    assert_eq!(old_code, "SYMBOL_NOT_FOUND");
    let refs_total = call_tool_ok(
        &mut server,
        7,
        "find_references",
        json!({ "symbol": "greeter.total" }),
    );
    assert!(refs_total["count"].as_u64().unwrap() >= 2);
    let prev_same_len = server
        .build_preview_request(preview_args.as_object().unwrap())
        .expect("preview request after same-length edit");
    assert!(prev_same_len.sources["app.wodget"].contains("state total: number = 10;"));

    // 2. Same-length external edit to imported module `ui.wodget` (`label` -> `title`, same length!).
    let ui_same_len = ui_v1.replace("label", "title");
    assert_eq!(ui_same_len.len(), ui_v1.len());
    ws.write("ui.wodget", &ui_same_len);
    let d_broken_prop = call_tool_ok(&mut server, 8, "diagnose", json!({}));
    assert_eq!(
        d_broken_prop["valid"],
        json!(false),
        "changing imported component prop name must immediately invalidate app.wodget"
    );
    let prev_ui = server
        .build_preview_request(preview_args.as_object().unwrap())
        .expect("preview request after ui edit");
    assert!(prev_ui.sources["ui.wodget"].contains("prop title: text;"));
    // Restore ui.wodget and verify recovery.
    ws.write("ui.wodget", ui_v1);
    assert_eq!(
        call_tool_ok(&mut server, 9, "diagnose", json!({}))["valid"],
        json!(true)
    );

    // 3. Add a new module `extra.wodget` and import it from `app.wodget`.
    let extra_mod = r#"module {
  export component Pill {
    prop text_val: text;
    view {
      <em>{text_val}</em>
    }
  }
}
"#;
    ws.write("extra.wodget", extra_mod);
    let app_with_extra = app_same_len
        .replace(
            r#"import { Badge } from "./ui.wodget";"#,
            "import { Badge } from \"./ui.wodget\";\n  import { Pill } from \"./extra.wodget\";",
        )
        .replace(
            r#"<Badge label="hello"></Badge>"#,
            "<Badge label=\"hello\"></Badge>\n        <Pill text_val=\"added\"></Pill>",
        );
    ws.write("app.wodget", &app_with_extra);

    let d_added = call_tool_ok(&mut server, 10, "diagnose", json!({}));
    assert_eq!(d_added["valid"], json!(true));
    let cs_added = call_tool_ok(
        &mut server,
        11,
        "compile_summary",
        json!({ "target": "web", "per_actor_isolation": false }),
    );
    assert!(cs_added["total_bundle_bytes"].as_u64().unwrap() > 0);
    let prev_added = server
        .build_preview_request(preview_args.as_object().unwrap())
        .expect("preview request with added module");
    assert!(prev_added.sources.contains_key("extra.wodget"));

    // 4. Delete `extra.wodget` on disk -> diagnose fails, preview no longer includes it.
    fs::remove_file(ws.path().join("extra.wodget")).expect("remove extra.wodget");
    let d_deleted = call_tool_ok(&mut server, 12, "diagnose", json!({}));
    assert_eq!(d_deleted["valid"], json!(false));
    let prev_deleted = server
        .build_preview_request(preview_args.as_object().unwrap())
        .expect("preview request after deleting extra module");
    assert!(!prev_deleted.sources.contains_key("extra.wodget"));
    // Restore app without extra import.
    ws.write("app.wodget", &app_same_len);
    assert_eq!(
        call_tool_ok(&mut server, 13, "diagnose", json!({}))["valid"],
        json!(true)
    );

    // 5. Modify `policy.json` on disk (revoke actor grant -> diagnose fails, preview reflects new policy).
    let policy_revoked = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "greeter": { "reads": [], "uses": [] } }
}"#;
    ws.write("policy.json", policy_revoked);
    let d_pol_revoked = call_tool_ok(&mut server, 14, "diagnose", json!({}));
    assert_eq!(d_pol_revoked["valid"], json!(false));
    let prev_pol = server
        .build_preview_request(preview_args.as_object().unwrap())
        .expect("preview request after policy edit");
    assert!(prev_pol.policy_json.contains("\"uses\": []"));
    ws.write("policy.json", policy_v1);
    assert_eq!(
        call_tool_ok(&mut server, 15, "diagnose", json!({}))["valid"],
        json!(true)
    );

    // 6. Modify `flow.contract.json` on disk & check `check_flow_contract`.
    let app_leaking =
        app_same_len.replace(r#"invoke post("v1:" + text(total));"#, "invoke post(note);");
    ws.write("app.wodget", &app_leaking);
    let fc_violated = call_tool_ok(
        &mut server,
        16,
        "check_flow_contract",
        json!({ "require_contract": true }),
    );
    assert_eq!(fc_violated["passed"], json!(false));

    // Modify contract on disk to allow `note` -> `board_msg` -> passes again.
    let contract_allow_board = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "note",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:greeter/note", "field_path": [] }
    },
    {
      "id": "board_msg",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "post", "field_path": [] }
    }
  ],
  "edges": [],
  "restrictions": [
    { "id": "note_allowed_on_board", "from": "note", "label": "allow_only", "allow": ["board_msg"] }
  ]
}"#;
    ws.write("flow.contract.json", contract_allow_board);
    let fc_now_pass = call_tool_ok(
        &mut server,
        17,
        "check_flow_contract",
        json!({ "require_contract": true }),
    );
    assert_eq!(fc_now_pass["passed"], json!(true));

    // 7. Transient overlays (`files_overlay`, `policy_overlay`, `contract_overlay`) apply ONLY for
    //    that request and expire immediately on the next request without mutating base state.
    let d_ov = call_tool_ok(
        &mut server,
        18,
        "diagnose",
        json!({
            "files_overlay": { "app.wodget": app_leaking },
            "policy_overlay": policy_revoked,
            "contract_overlay": contract_pass
        }),
    );
    assert_eq!(d_ov["valid"], json!(false));
    let d_after_ov = call_tool_ok(&mut server, 19, "diagnose", json!({}));
    assert_eq!(
        d_after_ov["valid"],
        json!(true),
        "overlays must expire on the next request"
    );

    let fc_ov = call_tool_ok(
        &mut server,
        20,
        "check_flow_contract",
        json!({ "contract_overlay": contract_pass, "require_contract": true }),
    );
    assert_eq!(fc_ov["passed"], json!(false));
    let fc_after_ov = call_tool_ok(
        &mut server,
        21,
        "check_flow_contract",
        json!({ "require_contract": true }),
    );
    assert_eq!(fc_after_ov["passed"], json!(true));

    // Remove default `flow.contract.json` -> `require_contract: true` fails cleanly.
    fs::remove_file(ws.path().join("flow.contract.json")).expect("remove flow.contract.json");
    let (no_fc_code, _) = call_tool_err(
        &mut server,
        22,
        "check_flow_contract",
        json!({ "require_contract": true }),
    );
    assert!(!no_fc_code.is_empty());

    // 8. Disk refresh error (invalid UTF-8 source file) surfaces cleanly instead of stale cached success!
    fs::write(ws.path().join("corrupt.wodget"), [0xFFu8, 0xFE, 0x00, 0xFF])
        .expect("write invalid utf8");
    let (utf8_code, _) = call_tool_err(&mut server, 23, "diagnose", json!({}));
    assert_eq!(utf8_code, "INVALID_UTF8");
    let (utf8_cs_code, _) = call_tool_err(&mut server, 24, "compile_summary", json!({}));
    assert_eq!(utf8_cs_code, "INVALID_UTF8");
    fs::remove_file(ws.path().join("corrupt.wodget")).expect("remove corrupt file");

    // 9. Deleting an explicitly configured `--policy` surfaces FILE_NOT_FOUND instead of stale cache.
    let mut explicit_cfg = McpConfig::new(ws.path());
    explicit_cfg.policy = Some(PathBuf::from("policy.json"));
    let mut explicit_server = McpServer::new(explicit_cfg).expect("start explicit policy server");
    assert_eq!(
        call_tool_ok(&mut explicit_server, 1, "diagnose", json!({}))["valid"],
        json!(true)
    );
    fs::remove_file(ws.path().join("policy.json")).expect("delete configured policy");
    let (missing_pol_code, _) = call_tool_err(&mut explicit_server, 2, "diagnose", json!({}));
    assert_eq!(missing_pol_code, "FILE_NOT_FOUND");
}

#[test]
fn mcp_diagnose_reports_missing_malformed_policy_missing_entry_and_library_only() {
    // 1. Syntactically valid ill-typed app WITHOUT policy -> valid: false, POLICY_MISSING, semantic_checks_run: false.
    let ws = TempWorkspace::new("item5-policy");
    let ill_typed_app = r#"app "IllTyped" {
  layout workspace;
  actor main {
    state count: number = "not_a_number";
    view {
      <p>{count}</p>
    }
  }
}
"#;
    let fixed_app = ill_typed_app.replace("\"not_a_number\"", "42");
    let valid_policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "main": { "reads": [], "uses": [] } }
}"#;
    ws.write("app.wodget", ill_typed_app);

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start server");
    let d_missing = call_tool_ok(&mut server, 1, "diagnose", json!({}));
    assert_eq!(d_missing["valid"], json!(false));
    assert_eq!(d_missing["semantic_checks_run"], json!(false));
    assert!(
        d_missing["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "POLICY_MISSING"),
        "expected POLICY_MISSING diagnostic: {d_missing}"
    );
    assert!(
        !d_missing["checks_skipped"].as_array().unwrap().is_empty(),
        "expected checks_skipped when policy is missing: {d_missing}"
    );

    // 2. Malformed policy -> valid: false, semantic_checks_run: false.
    ws.write("policy.json", "{ malformed json");
    let d_malformed = call_tool_ok(&mut server, 2, "diagnose", json!({}));
    assert_eq!(d_malformed["valid"], json!(false));
    assert_eq!(d_malformed["semantic_checks_run"], json!(false));
    assert!(d_malformed["error_count"].as_u64().unwrap() >= 1);

    // 3. Supply valid policy -> type error surfaces, semantic_checks_run: true, valid: false.
    ws.write("policy.json", valid_policy);
    let d_typed = call_tool_ok(&mut server, 3, "diagnose", json!({}));
    assert_eq!(d_typed["valid"], json!(false));
    assert_eq!(d_typed["semantic_checks_run"], json!(true));
    assert!(d_typed["error_count"].as_u64().unwrap() >= 1);

    // 4. Fix app -> valid: true, semantic_checks_run: true, checks_skipped: [].
    ws.write("app.wodget", &fixed_app);
    let d_ok = call_tool_ok(&mut server, 4, "diagnose", json!({}));
    assert_eq!(d_ok["valid"], json!(true));
    assert_eq!(d_ok["semantic_checks_run"], json!(true));
    assert_eq!(d_ok["error_count"], json!(0));
    assert_eq!(d_ok["checks_skipped"], json!([]));

    // 5. Missing entry (empty workspace) -> valid: false, ENTRY_MISSING, semantic_checks_run: false.
    let empty_ws = TempWorkspace::new("item5-empty");
    let mut empty_server =
        McpServer::new(McpConfig::new(empty_ws.path())).expect("start empty server");
    let d_empty = call_tool_ok(&mut empty_server, 1, "diagnose", json!({}));
    assert_eq!(d_empty["valid"], json!(false));
    assert_eq!(d_empty["semantic_checks_run"], json!(false));
    assert!(
        d_empty["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "ENTRY_MISSING"),
        "expected ENTRY_MISSING: {d_empty}"
    );

    // 6. Library-only workspace (no policy.json) -> parse/link succeed, semantic_checks_run: false,
    //    checks_skipped includes "policy_and_app_checks".
    let lib_ws = TempWorkspace::new("item5-lib");
    lib_ws.write(
        "widgets.wodget",
        r#"module {
  export component Chip {
    prop label: text;
    view {
      <span>{label}</span>
    }
  }
}
"#,
    );
    let mut lib_server = McpServer::new(McpConfig::new(lib_ws.path())).expect("start lib server");
    let d_lib = call_tool_ok(&mut lib_server, 1, "diagnose", json!({}));
    assert_eq!(d_lib["valid"], json!(true));
    assert_eq!(d_lib["error_count"], json!(0));
    assert_eq!(d_lib["semantic_checks_run"], json!(false));
    assert!(
        d_lib["checks_skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "policy_and_app_checks"),
        "expected policy_and_app_checks in checks_skipped: {d_lib}"
    );
}

#[test]
fn mcp_transactional_multi_file_writes_handle_faults_conflicts_and_rollback() {
    let ws = TempWorkspace::new("item6-tx");

    let ui_orig = "module {\n  export component Badge {\n    prop label: text;\n    view {\n      <span>{label}</span>\n    }\n  }\n}\n";
    // Deliberately unformatted spacing so format_source(write: true) modifies both files!
    let ui_unformatted = "module {\nexport component Badge {\nprop label: text;\nview { <span>{label}</span> }\n}\n}\n";
    let app_orig = r#"app "TxDemo" {
  import { Badge } from "./ui.wodget";
  layout workspace;
  data board {
    message: text = "";
  }
  capability post writes board.message;
  actor sender {
    uses post;
    state msg: text = "ok";
    action send() {
      invoke post(msg);
    }
    view {
      <section>
        <Badge label={msg}></Badge>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
    let app_unformatted = "app \"TxDemo\" {\nimport { Badge } from \"./ui.wodget\";\nlayout workspace;\ndata board { message: text = \"\"; }\ncapability post writes board.message;\nactor sender {\nuses post;\nstate msg: text = \"ok\";\naction send() { invoke post(msg); }\nview { <section><Badge label={msg}></Badge><button on:click={send()}>Send</button></section> }\n}\n}\n";
    let policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "sender": { "reads": [], "uses": ["post"] } }
}"#;

    ws.write("app.wodget", app_orig);
    ws.write("ui.wodget", ui_orig);
    ws.write("policy.json", policy);

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start tx server");

    // 1. Injected staging failure on multi-file rename_symbol -> zero targets modified, zero temp files.
    server.set_write_fault_hook(Some(WriteFaultHook::FailStageAt(1)));
    let err_stage = call_tool_err_obj(
        &mut server,
        1,
        "rename_symbol",
        json!({ "symbol": "Badge", "new_name": "Pill", "dry_run": false }),
    );
    assert_eq!(err_stage["code"], "WORKSPACE_IO");
    assert_eq!(ws.read("app.wodget"), app_orig);
    assert_eq!(ws.read("ui.wodget"), ui_orig);
    assert_no_temp_files(ws.path());

    // 2. Injected second replacement failure on multi-file rename_symbol -> first file rolled back cleanly,
    //    zero temp files left, next query in same session sees original disk state!
    server.set_write_fault_hook(Some(WriteFaultHook::FailReplaceAt(1)));
    let err_rep = call_tool_err_obj(
        &mut server,
        2,
        "rename_symbol",
        json!({ "symbol": "Badge", "new_name": "Pill", "dry_run": false }),
    );
    assert_eq!(err_rep["code"], "WORKSPACE_IO");
    assert_eq!(
        err_rep["details"]["rolled_back_paths"],
        json!(["app.wodget"])
    );
    assert_eq!(err_rep["details"]["unrecovered_paths"], json!([]));
    assert_eq!(ws.read("app.wodget"), app_orig);
    assert_eq!(ws.read("ui.wodget"), ui_orig);
    assert_no_temp_files(ws.path());
    server.set_write_fault_hook(None);
    let sym_after_rb = call_tool_ok(
        &mut server,
        3,
        "inspect_symbol",
        json!({ "symbol": "Badge" }),
    );
    assert_eq!(sym_after_rb["name"], "Badge");

    // 3. Later target changed externally between preflight and replace -> earlier file rolled back,
    //    external edit on later target preserved byte-for-byte!
    let ui_external_edit =
        ui_orig.replace("<span>{label}</span>", "<span class=\"ext\">{label}</span>");
    let ext_clone = ui_external_edit.clone();
    server.set_write_fault_hook(Some(WriteFaultHook::Callback(Arc::new(
        move |point, root| {
            if let WriteFaultPoint::BeforeReplace { index: 1, rel_path } = point {
                fs::write(root.join(rel_path), &ext_clone).expect("simulate external edit");
            }
            WriteFaultAction::Continue
        },
    ))));
    let err_ext = call_tool_err_obj(
        &mut server,
        4,
        "rename_symbol",
        json!({ "symbol": "Badge", "new_name": "Pill", "dry_run": false }),
    );
    assert_eq!(err_ext["code"], "CONCURRENT_MODIFICATION");
    assert_eq!(
        err_ext["details"]["rolled_back_paths"],
        json!(["app.wodget"])
    );
    assert_eq!(err_ext["details"]["unrecovered_paths"], json!([]));
    assert_eq!(ws.read("app.wodget"), app_orig);
    assert_eq!(ws.read("ui.wodget"), ui_external_edit);
    assert_no_temp_files(ws.path());
    server.set_write_fault_hook(None);
    // Restore ui.wodget for next test.
    ws.write("ui.wodget", ui_orig);

    // 4. Rollback conflict: earlier replaced file (`app.wodget`) modified concurrently BEFORE rollback
    //    while second target (`ui.wodget`) fails replacement -> concurrent edit on `app.wodget`
    //    PRESERVED, unrecovered path explicitly reported, next query sees reconciled disk state!
    let app_concurrent_edit = app_orig.replace(
        "state msg: text = \"ok\";",
        "state msg: text = \"concurrent\";",
    );
    let conc_clone = app_concurrent_edit.clone();
    server.set_write_fault_hook(Some(WriteFaultHook::Callback(Arc::new(
        move |point, root| {
            if let WriteFaultPoint::BeforeReplace { index: 1, rel_path } = point {
                fs::write(root.join("app.wodget"), &conc_clone)
                    .expect("simulate concurrent edit on earlier target");
                return WriteFaultAction::Fail {
                    code: "WORKSPACE_IO".into(),
                    message: format!("injected replace failure on `{rel_path}`"),
                };
            }
            WriteFaultAction::Continue
        },
    ))));
    let err_conflict = call_tool_err_obj(
        &mut server,
        5,
        "rename_symbol",
        json!({ "symbol": "Badge", "new_name": "Pill", "dry_run": false }),
    );
    assert_eq!(err_conflict["code"], "BATCH_WRITE_ROLLBACK_CONFLICT");
    assert_eq!(
        err_conflict["details"]["rollback_conflicts"],
        json!(["app.wodget"])
    );
    assert_eq!(
        err_conflict["details"]["unrecovered_paths"],
        json!(["app.wodget"])
    );
    assert!(
        err_conflict["message"]
            .as_str()
            .unwrap()
            .contains("app.wodget"),
        "error message must name unrecovered path: {err_conflict}"
    );
    assert_eq!(
        ws.read("app.wodget"),
        app_concurrent_edit,
        "concurrent edit on earlier target MUST NOT be clobbered"
    );
    assert_eq!(ws.read("ui.wodget"), ui_orig);
    assert_no_temp_files(ws.path());
    server.set_write_fault_hook(None);
    // Next query in the SAME session must reflect reconciled disk state!
    assert_eq!(
        server.engine().snapshot().effective_file("app.wodget"),
        Some(app_concurrent_edit.as_str())
    );
    assert_eq!(
        call_tool_ok(&mut server, 6, "diagnose", json!({}))["valid"],
        json!(true)
    );

    // 5. Clean multi-file rename_symbol success -> both files updated, zero temp files left.
    ws.write("app.wodget", app_orig);
    let ren_ok = call_tool_ok(
        &mut server,
        7,
        "rename_symbol",
        json!({ "symbol": "Badge", "new_name": "Pill", "dry_run": false }),
    );
    assert_eq!(ren_ok["post_rename_error_count"], 0);
    assert!(ws.read("app.wodget").contains("<Pill label={msg}></Pill>"));
    assert!(ws.read("ui.wodget").contains("export component Pill"));
    assert_no_temp_files(ws.path());

    // 6. Exercise `format_source(write: true)` through the same transactional writer (fault + success).
    ws.write("app.wodget", app_unformatted);
    ws.write("ui.wodget", ui_unformatted);
    server.set_write_fault_hook(Some(WriteFaultHook::FailReplaceAt(1)));
    let err_fmt = call_tool_err_obj(
        &mut server,
        8,
        "format_source",
        json!({ "files": ["app.wodget", "ui.wodget"], "write": true }),
    );
    assert_eq!(err_fmt["code"], "WORKSPACE_IO");
    assert_eq!(
        err_fmt["details"]["rolled_back_paths"],
        json!(["app.wodget"])
    );
    assert_eq!(ws.read("app.wodget"), app_unformatted);
    assert_eq!(ws.read("ui.wodget"), ui_unformatted);
    assert_no_temp_files(ws.path());

    server.set_write_fault_hook(None);
    let fmt_ok = call_tool_ok(
        &mut server,
        9,
        "format_source",
        json!({ "files": ["app.wodget", "ui.wodget"], "write": true }),
    );
    assert_eq!(fmt_ok["written_count"], 2);
    assert_ne!(ws.read("app.wodget"), app_unformatted);
    assert_ne!(ws.read("ui.wodget"), ui_unformatted);
    assert_no_temp_files(ws.path());

    // 7. Exercise `apply_quick_fix(dry_run: false)` through the same transactional writer (fault + success).
    let app_missing_uses = app_orig.replace("    uses post;\n", "");
    ws.write("app.wodget", &app_missing_uses);
    ws.write("ui.wodget", ui_orig);
    let d_qf = call_tool_ok(&mut server, 10, "diagnose", json!({}));
    let diag_id = d_qf["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| {
            d["quick_fixes"].as_array().is_some_and(|fs| {
                fs.iter()
                    .any(|f| f["title"].as_str().unwrap_or("").contains("uses post"))
            })
        })
        .expect("missing uses diagnostic")["diagnostic_id"]
        .as_str()
        .unwrap()
        .to_owned();

    server.set_write_fault_hook(Some(WriteFaultHook::FailStageAt(0)));
    let err_qf_stage = call_tool_err_obj(
        &mut server,
        11,
        "apply_quick_fix",
        json!({ "diagnostic_id": diag_id, "fix_index": 0, "dry_run": false }),
    );
    assert_eq!(err_qf_stage["code"], "WORKSPACE_IO");
    assert_eq!(ws.read("app.wodget"), app_missing_uses);
    assert_no_temp_files(ws.path());

    server.set_write_fault_hook(None);
    let qf_ok = call_tool_ok(
        &mut server,
        12,
        "apply_quick_fix",
        json!({ "diagnostic_id": diag_id, "fix_index": 0, "dry_run": false }),
    );
    assert_eq!(qf_ok["diagnose"]["valid"], json!(true));
    assert!(ws.read("app.wodget").contains("uses post;"));
    assert_no_temp_files(ws.path());

    // 8. Dry runs and `--readonly` NEVER write to disk or invoke the staging writer (zero temp files).
    let forbidden_hook = WriteFaultHook::Callback(Arc::new(|point, _| {
        panic!("dry-run / --readonly must never invoke transactional writer: {point:?}");
    }));
    server.set_write_fault_hook(Some(forbidden_hook.clone()));
    let _ = call_tool_ok(
        &mut server,
        13,
        "rename_symbol",
        json!({ "symbol": "Badge", "new_name": "Tag", "dry_run": true }),
    );
    let _ = call_tool_ok(
        &mut server,
        14,
        "format_source",
        json!({ "files": ["app.wodget"], "write": false }),
    );
    assert_no_temp_files(ws.path());

    let mut ro_cfg = McpConfig::new(ws.path());
    ro_cfg.readonly = true;
    let mut ro_server = McpServer::new(ro_cfg).expect("start readonly server");
    ro_server.set_write_fault_hook(Some(forbidden_hook));
    let (ro1, _) = call_tool_err(
        &mut ro_server,
        1,
        "rename_symbol",
        json!({ "symbol": "Badge", "new_name": "Tag", "dry_run": false }),
    );
    assert_eq!(ro1, "READONLY_WORKSPACE");
    let (ro2, _) = call_tool_err(
        &mut ro_server,
        2,
        "format_source",
        json!({ "files": ["app.wodget"], "write": true }),
    );
    assert_eq!(ro2, "READONLY_WORKSPACE");
    let (ro3, _) = call_tool_err(
        &mut ro_server,
        3,
        "apply_quick_fix",
        json!({ "diagnostic_id": "diag_dummy", "fix_index": 0, "dry_run": false }),
    );
    assert_eq!(ro3, "READONLY_WORKSPACE");
    assert_no_temp_files(ws.path());
}

#[test]
fn mcp_apply_quick_fix_targets_specific_diagnostic_id_and_rejects_stale_ambiguous_mismatched() {
    let ws = TempWorkspace::new("item7-targeted");
    let two_comp_typos = r#"app "TwoCompTypos" {
  layout workspace;
  component Badge {
    prop label: text;
    view {
      <span>{label}</span>
    }
  }
  actor demo {
    view {
      <section>
        <Badg label="first"></Badg>
        <Badg label="second"></Badg>
      </section>
    }
  }
}
"#;
    let policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "demo": { "reads": [], "uses": [] } }
}"#;
    ws.write("app.wodget", two_comp_typos);
    ws.write("policy.json", policy);

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start server");

    // Verify `tools/list` schema advertises nonempty `diagnostic_id`/`file`/`diagnostic_code`
    // and `anyOf` selector alternatives alongside `required: ["fix_index"]`.
    let tools = rpc_req(&mut server, 1, "tools/list", json!({}));
    let qf_tool = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "apply_quick_fix")
        .expect("apply_quick_fix tool");
    assert_eq!(
        qf_tool["inputSchema"]["properties"]["diagnostic_id"]["minLength"],
        json!(1)
    );
    assert_eq!(
        qf_tool["inputSchema"]["properties"]["file"]["minLength"],
        json!(1)
    );
    assert_eq!(
        qf_tool["inputSchema"]["properties"]["diagnostic_code"]["minLength"],
        json!(1)
    );
    assert_eq!(qf_tool["inputSchema"]["required"], json!(["fix_index"]));
    let any_of = qf_tool["inputSchema"]["anyOf"]
        .as_array()
        .expect("apply_quick_fix schema must declare anyOf selector alternatives");
    assert!(
        any_of
            .iter()
            .any(|alt| alt["required"] == json!(["diagnostic_id"])),
        "expected diagnostic_id alternative in anyOf: {any_of:?}"
    );
    assert!(
        any_of
            .iter()
            .any(|alt| alt["required"] == json!(["file", "diagnostic_code"])),
        "expected (file, diagnostic_code) alternative in anyOf: {any_of:?}"
    );

    // Diagnose yields TWO diagnostics with identical file, code, and fix title (`Replace `Badg` with `Badge``).
    let diag = call_tool_ok(&mut server, 2, "diagnose", json!({}));
    assert_eq!(diag["valid"], json!(false));
    let typo_diags: Vec<&Value> = diag["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| {
            d["quick_fixes"].as_array().is_some_and(|fs| {
                fs.iter()
                    .any(|f| f["title"] == "Replace `Badg` with `Badge`")
            })
        })
        .collect();
    assert_eq!(
        typo_diags.len(),
        2,
        "expected 2 identical-title component-typo diagnostics: {diag}"
    );
    assert_eq!(typo_diags[0]["file"], typo_diags[1]["file"]);
    assert_eq!(typo_diags[0]["code"], typo_diags[1]["code"]);
    assert_ne!(
        typo_diags[0]["diagnostic_id"],
        typo_diags[1]["diagnostic_id"]
    );

    let shared_code = typo_diags[0]["code"].as_str().unwrap().to_owned();
    let first_id = typo_diags[0]["diagnostic_id"].as_str().unwrap().to_owned();
    let second_id = typo_diags[1]["diagnostic_id"].as_str().unwrap().to_owned();
    let fix_idx = typo_diags[1]["quick_fixes"]
        .as_array()
        .unwrap()
        .iter()
        .position(|f| f["title"] == "Replace `Badg` with `Badge`")
        .unwrap();

    // 1. Omitted `diagnostic_id` with ambiguous `(file, diagnostic_code)` -> AMBIGUOUS_DIAGNOSTIC, zero writes.
    let (amb_code, amb_msg) = call_tool_err(
        &mut server,
        3,
        "apply_quick_fix",
        json!({ "file": "app.wodget", "diagnostic_code": shared_code, "fix_index": fix_idx, "dry_run": false }),
    );
    assert_eq!(amb_code, "AMBIGUOUS_DIAGNOSTIC");
    assert!(amb_msg.contains(&first_id) && amb_msg.contains(&second_id));
    assert_eq!(ws.read("app.wodget"), two_comp_typos);

    // 2. Mismatched `(diagnostic_id, file/diagnostic_code)` -> DIAGNOSTIC_MISMATCH, zero writes.
    let (mis1, _) = call_tool_err(
        &mut server,
        4,
        "apply_quick_fix",
        json!({ "diagnostic_id": second_id, "file": "other.wodget", "fix_index": fix_idx, "dry_run": false }),
    );
    assert_eq!(mis1, "DIAGNOSTIC_MISMATCH");
    let (mis2, _) = call_tool_err(
        &mut server,
        5,
        "apply_quick_fix",
        json!({ "diagnostic_id": second_id, "diagnostic_code": "WRONG_CODE", "fix_index": fix_idx, "dry_run": false }),
    );
    assert_eq!(mis2, "DIAGNOSTIC_MISMATCH");
    assert_eq!(ws.read("app.wodget"), two_comp_typos);

    // 3. Invalid `fix_index` -> QUICK_FIX_NOT_FOUND, zero writes.
    let (oob_code, _) = call_tool_err(
        &mut server,
        6,
        "apply_quick_fix",
        json!({ "diagnostic_id": second_id, "fix_index": 99, "dry_run": false }),
    );
    assert_eq!(oob_code, "QUICK_FIX_NOT_FOUND");
    assert_eq!(ws.read("app.wodget"), two_comp_typos);

    // 4. Dry-run targeting ONLY the second diagnostic leaves first untouched AND leaves disk untouched.
    let dry = call_tool_ok(
        &mut server,
        7,
        "apply_quick_fix",
        json!({ "diagnostic_id": second_id, "fix_index": fix_idx, "dry_run": true }),
    );
    let dry_text = dry["updated_files"]["app.wodget"].as_str().unwrap();
    assert!(
        dry_text.contains("<Badg label=\"first\"></Badg>"),
        "first diagnostic site must remain untouched in dry_run: {dry_text}"
    );
    assert!(
        dry_text.contains("<Badge label=\"second\">"),
        "second diagnostic site must be fixed in dry_run: {dry_text}"
    );
    assert_eq!(ws.read("app.wodget"), two_comp_typos);

    // 5. Disk write targeting ONLY the second diagnostic updates ONLY the second site!
    let applied = call_tool_ok(
        &mut server,
        8,
        "apply_quick_fix",
        json!({ "diagnostic_id": second_id, "fix_index": fix_idx, "dry_run": false }),
    );
    let persisted = ws.read("app.wodget");
    assert!(persisted.contains("<Badg label=\"first\"></Badg>"));
    assert!(persisted.contains("<Badge label=\"second\">"));
    assert_eq!(applied["diagnose"]["valid"], json!(false));

    // 6. Reusing stale `first_id` after disk mutation -> STALE_DIAGNOSTIC, zero writes.
    let (stale_code, _) = call_tool_err(
        &mut server,
        9,
        "apply_quick_fix",
        json!({ "diagnostic_id": first_id, "fix_index": fix_idx, "dry_run": false }),
    );
    assert_eq!(stale_code, "STALE_DIAGNOSTIC");
    assert_eq!(ws.read("app.wodget"), persisted);

    // 7. Restore clean single-diagnostic file and verify legacy `(file, diagnostic_code)` succeeds uniquely!
    let single_missing_uses = r#"app "SingleLegacy" {
  layout workspace;
  data board {
    message: text = "";
  }
  capability post writes board.message;
  actor demo {
    action send() {
      invoke post("ok");
    }
    view {
      <button on:click={send()}>Send</button>
    }
  }
}
"#;
    let single_policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "demo": { "reads": [], "uses": ["post"] } }
}"#;
    ws.write("app.wodget", single_missing_uses);
    ws.write("policy.json", single_policy);
    let d_single = call_tool_ok(&mut server, 10, "diagnose", json!({}));
    let single_code = d_single["diagnostics"][0]["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let legacy_ok = call_tool_ok(
        &mut server,
        11,
        "apply_quick_fix",
        json!({ "file": "app.wodget", "diagnostic_code": single_code, "fix_index": 0, "dry_run": false }),
    );
    assert_eq!(
        legacy_ok["diagnose"]["valid"],
        json!(true),
        "unexpected diagnostics after legacy fix: {legacy_ok}"
    );
    assert!(ws.read("app.wodget").contains("uses post;"));
    assert_no_temp_files(ws.path());
}

#[test]
fn mcp_flow_quick_fix_narrow_nested_payload_occurrence_collision_and_suppression() {
    // 1. Nested payload with two sibling fields + list element: narrow fix keeps sibling & unrelated source disallowed!
    let ws = TempWorkspace::new("item1-flow-qf");
    let nested_app = r#"app "NestedFlow" {
  layout workspace;
  record Item {
    label: text;
    secret: text;
  }
  record Batch {
    note: text;
    items: list<Item>;
  }
  record Ack {
    ok: bool;
  }
  capability submit_batch mutation(Batch) -> Ack;
  actor intake {
    uses submit_batch;
    state ssn: text = "";
    state dob: text = "";
    action send() {
      let _r = await submit_batch(Batch {
        note: "public",
        items: [Item { label: "safe", secret: ssn }]
      });
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <input input="dob" bind:value={dob}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
    let nested_policy = r#"{
  "schema_version": 3,
  "records": {
    "Item": { "label": "text", "secret": "text" },
    "Batch": { "note": "text", "items": { "list": { "record": "Item" } } },
    "Ack": { "ok": "bool" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "submit_batch": {
      "kind": "mutation",
      "input": { "record": "Batch" },
      "output": { "record": "Ack" },
      "binding": "batch_api"
    }
  },
  "providers": {
    "batch_api": { "transport": "json", "path": "/api/batch" }
  },
  "actors": {
    "intake": { "reads": [], "uses": ["submit_batch"] }
  }
}"#;
    let nested_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "dob",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/dob", "field_path": [] }
    },
    {
      "id": "allow_note",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit_batch", "field_path": ["note"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["allow_note"]
    },
    {
      "id": "confine_dob",
      "from": "dob",
      "label": "allow_only",
      "allow": []
    }
  ]
}"#;
    ws.write("app.wodget", nested_app);
    ws.write("policy.json", nested_policy);
    ws.write("flow.contract.json", nested_contract);

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start flow server");
    let d1 = call_tool_ok(&mut server, 1, "diagnose", json!({}));
    let vio1 = d1["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
        .expect("expected flow violation");
    let vio1_id = vio1["diagnostic_id"].as_str().unwrap().to_owned();
    let fix1_idx = vio1["quick_fixes"]
        .as_array()
        .unwrap()
        .iter()
        .position(|f| f["kind"] == "quickfix")
        .expect("expected narrow list-element quick fix");

    // Dry-run preview first -> disk untouched.
    let dry1 = call_tool_ok(
        &mut server,
        2,
        "apply_quick_fix",
        json!({ "diagnostic_id": vio1_id, "fix_index": fix1_idx, "dry_run": true }),
    );
    assert_eq!(dry1["diagnose"]["valid"], json!(true));
    assert_eq!(ws.read("flow.contract.json"), nested_contract);

    // Disk persistence via MCP.
    let applied1 = call_tool_ok(
        &mut server,
        3,
        "apply_quick_fix",
        json!({ "diagnostic_id": vio1_id, "fix_index": fix1_idx, "dry_run": false }),
    );
    assert_eq!(applied1["diagnose"]["valid"], json!(true));
    let persisted_contract: Value =
        serde_json::from_str(&ws.read("flow.contract.json")).expect("valid contract JSON");
    assert!(
        persisted_contract["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| {
                n["endpoint"]["capability"] == "submit_batch"
                    && n["endpoint"]["field_path"] == json!(["items", { "each": true }, "secret"])
            }),
        "expected narrow items[].secret node: {persisted_contract}"
    );
    assert!(
        !persisted_contract["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| {
                n["endpoint"]["kind"] == "capability_argument"
                    && n["endpoint"]["field_path"] == json!([])
            }),
        "must not add whole-argument sink: {persisted_contract}"
    );

    // Recheck sibling element field (`label: ssn`) remains disallowed!
    let sibling_leak = nested_app.replace("label: \"safe\"", "label: ssn");
    let d_sib = call_tool_ok(
        &mut server,
        4,
        "diagnose",
        json!({ "files_overlay": { "app.wodget": sibling_leak } }),
    );
    assert_eq!(d_sib["valid"], json!(false));

    // Recheck unrelated source (`dob` flowing to `secret: dob`) remains disallowed!
    let unrelated_src_leak = nested_app.replace("secret: ssn", "secret: dob");
    let d_unrel = call_tool_ok(
        &mut server,
        5,
        "diagnose",
        json!({ "files_overlay": { "app.wodget": unrelated_src_leak } }),
    );
    assert_eq!(d_unrel["valid"], json!(false));

    // 2. Occurrence-only without existing allowance (`allow: []`) -> emits `capability_occurrence` only!
    let occ_app = nested_app.replace(
        r#"let _r = await submit_batch(Batch {
        note: "public",
        items: [Item { label: "safe", secret: ssn }]
      });"#,
        r#"if (ssn == "yes") {
        let _r = await submit_batch(Batch {
          note: "public",
          items: [Item { label: "safe", secret: "const" }]
        });
      }"#,
    );
    let empty_allow_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    }
  ],
  "edges": [],
  "restrictions": [
    { "id": "confine_ssn", "from": "ssn", "label": "allow_only", "allow": [] }
  ]
}"#;
    ws.write("app.wodget", &occ_app);
    ws.write("flow.contract.json", empty_allow_contract);
    let d_occ = call_tool_ok(&mut server, 6, "diagnose", json!({}));
    let vio_occ = d_occ["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
        .expect("occ violation");
    let occ_id = vio_occ["diagnostic_id"].as_str().unwrap().to_owned();
    let occ_fix_idx = vio_occ["quick_fixes"]
        .as_array()
        .unwrap()
        .iter()
        .position(|f| f["kind"] == "quickfix")
        .expect("occ quick fix");
    let applied_occ = call_tool_ok(
        &mut server,
        7,
        "apply_quick_fix",
        json!({ "diagnostic_id": occ_id, "fix_index": occ_fix_idx, "dry_run": false }),
    );
    assert_eq!(applied_occ["diagnose"]["valid"], json!(true));
    let occ_doc: Value = serde_json::from_str(&ws.read("flow.contract.json")).unwrap();
    assert!(
        occ_doc["nodes"].as_array().unwrap().iter().any(|n| {
            n["endpoint"]["kind"] == "capability_occurrence"
                && n["endpoint"]["capability"] == "submit_batch"
        }),
        "expected capability_occurrence node: {occ_doc}"
    );
    assert!(
        !occ_doc["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["endpoint"]["kind"] == "capability_argument"),
        "occurrence-only fix must not emit capability_argument: {occ_doc}"
    );

    // 3. Existing node ID collision -> disambiguated ID created without overwriting existing node!
    ws.write("app.wodget", nested_app);
    let colliding_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "allow_submit_batch_items_each_secret",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit_batch", "field_path": ["note"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["allow_submit_batch_items_each_secret"]
    }
  ]
}"#;
    ws.write("flow.contract.json", colliding_contract);
    let d_col = call_tool_ok(&mut server, 8, "diagnose", json!({}));
    let vio_col = d_col["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
        .expect("collision violation");
    let col_id = vio_col["diagnostic_id"].as_str().unwrap().to_owned();
    let col_fix_idx = vio_col["quick_fixes"]
        .as_array()
        .unwrap()
        .iter()
        .position(|f| f["kind"] == "quickfix")
        .expect("collision quick fix");
    let applied_col = call_tool_ok(
        &mut server,
        9,
        "apply_quick_fix",
        json!({ "diagnostic_id": col_id, "fix_index": col_fix_idx, "dry_run": false }),
    );
    assert_eq!(applied_col["diagnose"]["valid"], json!(true));
    let col_doc: Value = serde_json::from_str(&ws.read("flow.contract.json")).unwrap();
    let nodes = col_doc["nodes"].as_array().unwrap();
    assert!(
        nodes.iter().any(|n| {
            n["id"] == "allow_submit_batch_items_each_secret"
                && n["endpoint"]["field_path"] == json!(["note"])
        }),
        "existing colliding node must remain intact: {col_doc}"
    );
    assert!(
        nodes.iter().any(|n| {
            n["id"] == "allow_submit_batch_items_each_secret_2"
                && n["endpoint"]["field_path"] == json!(["items", { "each": true }, "secret"])
        }),
        "expected disambiguated _2 node: {col_doc}"
    );

    // 4. `forbid`, grouped `from`, and `allow_ref` offer NO misleading quickfix edit!
    let forbid_contract = r#"{
  "schema_version": 2,
  "nodes": [
    { "id": "ssn", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] } },
    { "id": "s_secret", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "submit_batch", "field_path": ["items", { "each": true }, "secret"] } }
  ],
  "edges": [
    { "id": "forbid_ssn", "from": "ssn", "to": "s_secret", "label": "forbid" }
  ],
  "restrictions": []
}"#;
    let grouped_contract = r#"{
  "schema_version": 2,
  "nodes": [
    { "id": "ssn", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] } },
    { "id": "dob", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/dob", "field_path": [] } },
    { "id": "allow_note", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "submit_batch", "field_path": ["note"] } }
  ],
  "edges": [],
  "restrictions": [
    { "id": "confine_pii", "from": ["ssn", "dob"], "label": "allow_only", "allow": ["allow_note"] }
  ]
}"#;
    let allow_ref_contract = r#"{
  "schema_version": 2,
  "nodes": [
    { "id": "ssn", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] } },
    { "id": "allow_note", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "submit_batch", "field_path": ["note"] } }
  ],
  "allow_lists": [
    { "id": "shared_notes", "allow": ["allow_note"] }
  ],
  "edges": [],
  "restrictions": [
    { "id": "confine_ssn", "from": "ssn", "label": "allow_only", "allow_ref": "shared_notes" }
  ]
}"#;
    for (idx, (label, contract_json)) in [
        ("forbid", forbid_contract),
        ("grouped_from", grouped_contract),
        ("allow_ref", allow_ref_contract),
    ]
    .into_iter()
    .enumerate()
    {
        let d = call_tool_ok(
            &mut server,
            20 + idx as i64,
            "diagnose",
            json!({ "contract_overlay": contract_json }),
        );
        let vio = d["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|diag| diag["code"] == "FLOW_CONTRACT_VIOLATION")
            .unwrap_or_else(|| panic!("expected violation for {label}: {d}"));
        let has_quickfix = vio["quick_fixes"]
            .as_array()
            .is_some_and(|fs| fs.iter().any(|f| f["kind"] == "quickfix"));
        assert!(
            !has_quickfix,
            "{label} must suppress flow quickfix edit, got: {vio}"
        );
    }
}

#[test]
fn mcp_rename_covers_reexported_component_scoped_members_and_item_b_reverse_capture() {
    // Part 1: Imported + re-exported `Badge` rename (preview vs persisted agree; comments/strings/unrelated untouched).
    {
        let ws = TempWorkspace::new("item2-badge");
        let base_mod = r#"module {
  // Badge comment stays unchanged
  export component Badge {
    prop label: text;
    view {
      <span class="Badge">{label}</span>
    }
  }
}
"#;
        let barrel_mod = r#"module {
  export { Badge } from "./base_ui.wodget";
}
"#;
        let unrelated_mod = r#"module {
  export component Badge {
    prop tone: text;
    view {
      <b>{tone}</b>
    }
  }
}
"#;
        let app_src = r#"app "BadgeApp" {
  import { Badge } from "./barrel_ui.wodget";
  layout workspace;
  actor main {
    state text_label: text = "Badge";
    view {
      <section>
        // Badge in comment
        <Badge label={text_label}></Badge>
      </section>
    }
  }
}
"#;
        let policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "main": { "reads": [], "uses": [] } }
}"#;
        ws.write("base_ui.wodget", base_mod);
        ws.write("barrel_ui.wodget", barrel_mod);
        ws.write("unrelated.wodget", unrelated_mod);
        ws.write("app.wodget", app_src);
        ws.write("policy.json", policy);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start badge server");
        let (b_line, b_col) = line_col_of(base_mod, "export component Badge");
        let pos_args = json!({
            "file": "base_ui.wodget",
            "line": b_line,
            "column": b_col + "export component ".len(),
            "new_name": "StatusChip",
            "dry_run": true
        });
        let preview = call_tool_ok(&mut server, 1, "rename_symbol", pos_args);
        assert_eq!(preview["dry_run"], json!(true));
        assert_eq!(preview["post_rename_error_count"], 0);
        // Disk still untouched after preview.
        assert_eq!(ws.read("base_ui.wodget"), base_mod);
        assert_eq!(ws.read("barrel_ui.wodget"), barrel_mod);
        assert_eq!(ws.read("app.wodget"), app_src);

        let applied = call_tool_ok(
            &mut server,
            2,
            "rename_symbol",
            json!({
                "file": "base_ui.wodget",
                "line": b_line,
                "column": b_col + "export component ".len(),
                "new_name": "StatusChip",
                "dry_run": false
            }),
        );
        assert_eq!(applied["dry_run"], json!(false));
        assert_eq!(applied["post_rename_error_count"], 0);

        // Preview and persisted files match byte-for-byte.
        for file in ["base_ui.wodget", "barrel_ui.wodget", "app.wodget"] {
            assert_eq!(
                ws.read(file),
                preview["updated_files"][file].as_str().unwrap(),
                "persisted `{file}` must match dry_run preview"
            );
        }
        assert!(
            ws.read("base_ui.wodget")
                .contains("export component StatusChip")
        );
        assert!(
            ws.read("base_ui.wodget")
                .contains("// Badge comment stays unchanged")
        );
        assert!(ws.read("base_ui.wodget").contains("class=\"Badge\""));
        assert!(
            ws.read("barrel_ui.wodget")
                .contains("export { StatusChip } from \"./base_ui.wodget\";")
        );
        assert!(
            ws.read("app.wodget")
                .contains("import { StatusChip } from \"./barrel_ui.wodget\";")
        );
        assert!(
            ws.read("app.wodget")
                .contains("<StatusChip label={text_label}></StatusChip>")
        );
        assert!(ws.read("app.wodget").contains("// Badge in comment"));
        assert!(
            ws.read("app.wodget")
                .contains("state text_label: text = \"Badge\";")
        );
        assert_eq!(
            ws.read("unrelated.wodget"),
            unrelated_mod,
            "unrelated module must stay byte-identical"
        );
        let d_after = call_tool_ok(&mut server, 3, "diagnose", json!({}));
        assert_eq!(d_after["valid"], json!(true));
        assert_no_temp_files(ws.path());
    }

    // Part 2: Two records + two stores + actor sharing a member name `title` -> scoped rename & rejection.
    {
        let ws = TempWorkspace::new("item3-scoped");
        let scoped_src = r#"app "ScopedMembers" {
  layout workspace;
  record Book {
    title: text;
  }
  record Movie {
    title: text;
  }
  data shelf_a {
    title: text = "A";
  }
  data shelf_b {
    title: text = "B";
  }
  capability set_a writes shelf_a.title;
  capability set_b writes shelf_b.title;
  actor viewer {
    reads shelf_a, shelf_b;
    uses set_a, set_b;
    state title: text = "ActorTitle";
    state other: text = "Other";
    state book: Book = { title: "Dune" };
    state movie: Movie = { title: "Arrival" };
    action update_all() {
      set title = book.title + movie.title + shelf_a.title + shelf_b.title;
      invoke set_a(title);
      invoke set_b(movie.title);
    }
    view {
      <p>{title}</p>
    }
  }
}
"#;
        let policy = r#"{
  "schema_version": 3,
  "records": {
    "Book": { "title": "text" },
    "Movie": { "title": "text" }
  },
  "data": {
    "shelf_a": { "fields": { "title": "text" } },
    "shelf_b": { "fields": { "title": "text" } }
  },
  "capabilities": {
    "set_a": { "store": "shelf_a", "field": "title" },
    "set_b": { "store": "shelf_b", "field": "title" }
  },
  "actors": {
    "viewer": { "reads": ["shelf_a", "shelf_b"], "uses": ["set_a", "set_b"] }
  }
}"#;
        ws.write("app.wodget", scoped_src);
        ws.write("policy.json", policy);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start scoped server");

        // Ambiguous short name `title` rejected leaving disk & session unchanged.
        let (amb_code, _) = call_tool_err(
            &mut server,
            1,
            "rename_symbol",
            json!({ "symbol": "title", "new_name": "heading", "dry_run": false }),
        );
        assert_eq!(amb_code, "AMBIGUOUS_SYMBOL");
        assert_eq!(ws.read("app.wodget"), scoped_src);

        // Collision (`viewer.title` -> `other`) rejected leaving disk & session unchanged.
        let (col_code, _) = call_tool_err(
            &mut server,
            2,
            "rename_symbol",
            json!({ "symbol": "viewer.title", "new_name": "other", "dry_run": false }),
        );
        assert_eq!(col_code, "RENAME_COLLISION");
        assert_eq!(ws.read("app.wodget"), scoped_src);

        // Qualified rename `viewer.title` -> `heading` updates ONLY actor state sites!
        let dry_q = call_tool_ok(
            &mut server,
            3,
            "rename_symbol",
            json!({ "symbol": "viewer.title", "new_name": "heading", "dry_run": true }),
        );
        let apply_q = call_tool_ok(
            &mut server,
            4,
            "rename_symbol",
            json!({ "symbol": "viewer.title", "new_name": "heading", "dry_run": false }),
        );
        assert_eq!(apply_q["post_rename_error_count"], 0);
        let updated = ws.read("app.wodget");
        assert_eq!(
            updated,
            dry_q["updated_files"]["app.wodget"].as_str().unwrap()
        );
        assert!(updated.contains("state heading: text = \"ActorTitle\";"));
        assert!(
            updated.contains(
                "set heading = book.title + movie.title + shelf_a.title + shelf_b.title;"
            )
        );
        assert!(updated.contains("invoke set_a(heading);"));
        assert!(updated.contains("<p>{heading}</p>"));
        // Record & store fields remain untouched!
        assert!(updated.contains("record Book {\n    title: text;"));
        assert!(updated.contains("record Movie {\n    title: text;"));
        assert!(updated.contains("data shelf_a {\n    title: text = \"A\";"));
        assert!(updated.contains("data shelf_b {\n    title: text = \"B\";"));

        // Position rename on `Book`'s `title` updates ONLY Book field sites!
        let (bk_line, bk_col) = line_col_of(&updated, "record Book {\n    title: text;");
        let bk_apply = call_tool_ok(
            &mut server,
            5,
            "rename_symbol",
            json!({
                "file": "app.wodget",
                "line": bk_line + 1,
                "column": 5,
                "new_name": "book_title",
                "dry_run": false
            }),
        );
        let _ = bk_col;
        let updated2 = ws.read("app.wodget");
        assert!(updated2.contains("book_title: text;"));
        assert!(updated2.contains("book.book_title + movie.title + shelf_a.title + shelf_b.title"));
        assert!(updated2.contains("state book: Book = { book_title: \"Dune\" };"));
        assert!(updated2.contains("state movie: Movie = { title: \"Arrival\" };"));
        assert!(
            !bk_apply["flagged_json_references"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_no_temp_files(ws.path());
    }

    // Part 3: Item B reverse capture (`state count` + `action add(step: number) { set count = count + step; }`
    // renaming `step -> count`) rejected with `RENAME_COLLISION` in both preview and write modes!
    {
        let ws = TempWorkspace::new("itemb-reverse-capture");
        let capture_src = r#"app "ReverseCapture" {
  layout workspace;
  actor counter {
    state count: number = 0;
    action add(step: number) {
      set count = count + step;
    }
    view {
      <button on:click={add(1)}>{count}</button>
    }
  }
}
"#;
        let policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "counter": { "reads": [], "uses": [] } }
}"#;
        ws.write("app.wodget", capture_src);
        ws.write("policy.json", policy);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start capture server");
        let (p_line, p_col) = line_col_of(capture_src, "action add(step: number)");
        let step_col = p_col + "action add(".len();

        let (dry_code, _) = call_tool_err(
            &mut server,
            1,
            "rename_symbol",
            json!({
                "file": "app.wodget",
                "line": p_line,
                "column": step_col,
                "new_name": "count",
                "dry_run": true
            }),
        );
        assert_eq!(dry_code, "RENAME_COLLISION");
        assert_eq!(ws.read("app.wodget"), capture_src);

        let (write_code, _) = call_tool_err(
            &mut server,
            2,
            "rename_symbol",
            json!({
                "file": "app.wodget",
                "line": p_line,
                "column": step_col,
                "new_name": "count",
                "dry_run": false
            }),
        );
        assert_eq!(write_code, "RENAME_COLLISION");
        assert_eq!(ws.read("app.wodget"), capture_src);
        assert_eq!(
            server.engine().snapshot().effective_file("app.wodget"),
            Some(capture_src)
        );
        // Subsequent inspect_symbol still sees `step` and `counter.count` cleanly unchanged!
        let sym_step = call_tool_ok(
            &mut server,
            3,
            "inspect_symbol",
            json!({ "file": "app.wodget", "line": p_line, "column": step_col }),
        );
        assert_eq!(sym_step["name"], "step");
        let sym_count = call_tool_ok(
            &mut server,
            4,
            "inspect_symbol",
            json!({ "symbol": "counter.count" }),
        );
        assert_eq!(sym_count["name"], "count");
        assert_no_temp_files(ws.path());
    }
}

#[test]
fn mcp_compile_summary_web_fetch_profile_truthful_incomplete_ineligible_and_wasm_parity() {
    let ws = TempWorkspace::new("item-a-9-fetch-profile");
    let plain_app = r#"app "Minimal" {
  layout main;
  actor main {
    state label: text = "ok";
    view { <p>{label}</p> }
  }
}
"#;
    let plain_policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "main": { "reads": [], "uses": [] } },
  "operations": {},
  "providers": {}
}"#;
    ws.write("app.wodget", plain_app);
    ws.write("policy.json", plain_policy);

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start compile server");

    // 1. Standard web compile without provider admission evidence -> truthful `incomplete` + `provider_admission_unavailable`.
    let web_plain = call_tool_ok(
        &mut server,
        1,
        "compile_summary",
        json!({ "target": "web", "per_actor_isolation": false }),
    );
    assert_eq!(web_plain["fetch_profile"]["status"], "incomplete");
    assert_eq!(web_plain["fetch_profile"]["ses_required"], json!(true));
    assert!(
        web_plain["fetch_profile"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "provider_admission_unavailable"),
        "expected provider_admission_unavailable: {web_plain}"
    );

    // 2. WASM target parity on the exact same workspace.
    let wasm_plain = call_tool_ok(
        &mut server,
        2,
        "compile_summary",
        json!({ "target": "wasm", "per_actor_isolation": true }),
    );
    assert_eq!(wasm_plain["target"], "wasm");
    assert_eq!(wasm_plain["fetch_profile"]["ses_required"], json!(false));
    assert!(
        wasm_plain["fetch_profile"]["scope"]
            .as_str()
            .unwrap()
            .contains("wasm")
    );

    // 3. Legacy JSON transport -> `ineligible` with `legacy_transport`.
    let legacy_app = r#"app "LegacyTransport" {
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
}
"#;
    let legacy_policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "main": { "reads": [], "uses": ["echo"] } },
  "operations": { "echo": { "kind": "query", "input": "text", "output": "text", "binding": "legacy_api" } },
  "providers": { "legacy_api": { "transport": "json", "path": "/api/echo" } }
}"#;
    ws.write("app.wodget", legacy_app);
    ws.write("policy.json", legacy_policy);
    let web_legacy = call_tool_ok(
        &mut server,
        3,
        "compile_summary",
        json!({ "target": "web", "per_actor_isolation": false }),
    );
    assert_eq!(web_legacy["fetch_profile"]["status"], "ineligible");
    assert!(
        web_legacy["fetch_profile"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "legacy_transport"),
        "expected legacy_transport: {web_legacy}"
    );

    // 4. Unmapped host adapter (`session_info`) -> `ineligible` with `unmapped_host`.
    let host_app = r#"app "HostSession" {
  layout main;
  record Empty {}
  record Session { available: bool; principal: text; name: text; }
  capability whoami query(Empty) -> Session;
  actor main {
    uses whoami;
    state authed: bool = false;
    action load() {
      await settled res = whoami(Empty {});
      match(res) {
        Returned(info) => { set authed = info.available; }
        Failed(e) => {}
        Cancelled => {}
        Unknown(r) => {}
      }
    }
    view { <button on:click={load()}>Check</button> }
  }
}
"#;
    let host_policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Empty": {},
    "Session": { "available": "bool", "principal": "text", "name": "text" }
  },
  "actors": { "main": { "reads": [], "uses": ["whoami"] } },
  "operations": { "whoami": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "Session" }, "binding": "sess" } },
  "providers": { "sess": { "transport": "host", "adapter": "session_info", "configuration": { "mode": "synthetic" } } }
}"#;
    ws.write("app.wodget", host_app);
    ws.write("policy.json", host_policy);
    let web_host = call_tool_ok(
        &mut server,
        4,
        "compile_summary",
        json!({ "target": "web", "per_actor_isolation": false }),
    );
    assert_eq!(web_host["fetch_profile"]["status"], "ineligible");
    assert!(
        web_host["fetch_profile"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "unmapped_host"),
        "expected unmapped_host: {web_host}"
    );
}

#[test]
fn mcp_write_preflight_enforces_path_specific_limits_across_sources_multibyte_batches_and_json() {
    let source_limit = wodget::limits::source_file_bytes();
    let overlay_limit = wodget::ide::MAX_OVERLAY_BYTES;
    assert_eq!(
        wodget::mcp::workspace::max_file_bytes_for_path("app.wodget"),
        source_limit
    );
    assert_eq!(
        wodget::mcp::workspace::max_file_bytes_for_path("legacy.ifc"),
        source_limit
    );
    assert_eq!(
        wodget::mcp::workspace::max_file_bytes_for_path("policy.json"),
        overlay_limit
    );
    assert_eq!(
        wodget::mcp::workspace::max_file_bytes_for_path("flow.contract.json"),
        overlay_limit
    );

    let missing_uses_template = |pad: &str| -> String {
        format!(
            r#"app "LimitUses" {{
  // PAD:{pad}
  layout workspace;
  data board {{
    message: text = "";
  }}
  capability post writes board.message;
  actor sender {{
    state msg: text = "hi";
    action send() {{
      invoke post(msg);
    }}
    view {{
      <button on:click={{send()}}>Send</button>
    }}
  }}
}}
"#
        )
    };
    let simple_policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "sender": { "reads": [], "uses": ["post"] } }
}"#;

    let find_uses_post_diag = |diag: &Value| -> (String, usize) {
        diag["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|d| {
                let id = d["diagnostic_id"].as_str()?;
                let idx = d["quick_fixes"]
                    .as_array()?
                    .iter()
                    .position(|f| f["title"].as_str().unwrap_or("").contains("uses post"))?;
                Some((id.to_owned(), idx))
            })
            .expect("expected missing `uses post` quick fix")
    };

    // 1. Both `.wodget` and `.ifc` suffixes: exact `source_file_bytes()` succeeds and reloads
    //    (same session + restart), while `source_file_bytes() + 1` fails in preflight with zero staging.
    for entry_file in ["app.wodget", "app.ifc"] {
        let ws = TempWorkspace::new(if entry_file.ends_with(".ifc") {
            "r3-f2-ifc"
        } else {
            "r3-f2-wodget"
        });
        ws.write(entry_file, &missing_uses_template(""));
        ws.write("policy.json", simple_policy);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start server");
        let base_diag = call_tool_ok(&mut server, 1, "diagnose", json!({}));
        let (base_id, base_fix) = find_uses_post_diag(&base_diag);
        let base_dry = call_tool_ok(
            &mut server,
            2,
            "apply_quick_fix",
            json!({ "diagnostic_id": base_id, "fix_index": base_fix, "dry_run": true }),
        );
        let base_fixed_len = base_dry["updated_files"][entry_file]
            .as_str()
            .unwrap()
            .len();
        assert!(base_fixed_len < source_limit);

        // 1a. Exact limit (`source_file_bytes()`): succeeds, persists, reloads in same session AND after restart.
        let exact_pad = "a".repeat(source_limit - base_fixed_len);
        ws.write(entry_file, &missing_uses_template(&exact_pad));
        let d_exact = call_tool_ok(&mut server, 3, "diagnose", json!({}));
        let (exact_id, exact_fix) = find_uses_post_diag(&d_exact);
        let applied_exact = call_tool_ok(
            &mut server,
            4,
            "apply_quick_fix",
            json!({ "diagnostic_id": exact_id, "fix_index": exact_fix, "dry_run": false }),
        );
        assert_eq!(applied_exact["diagnose"]["valid"], json!(true));
        let persisted_exact = ws.read(entry_file);
        assert_eq!(
            persisted_exact.len(),
            source_limit,
            "persisted `{entry_file}` must equal exact source limit"
        );
        assert_eq!(
            call_tool_ok(&mut server, 5, "diagnose", json!({}))["valid"],
            json!(true)
        );
        assert_no_temp_files(ws.path());

        let mut restarted =
            McpServer::new(McpConfig::new(ws.path())).expect("restart server at exact limit");
        let d_restarted = call_tool_ok(&mut restarted, 1, "diagnose", json!({}));
        assert_eq!(d_restarted["valid"], json!(true));

        // 1b. One byte over (`source_file_bytes() + 1`): rejected BEFORE staging, zero writes, usable next query.
        let over_pad = "a".repeat(source_limit + 1 - base_fixed_len);
        let over_original = missing_uses_template(&over_pad);
        assert!(over_original.len() <= source_limit);
        ws.write(entry_file, &over_original);
        let d_over = call_tool_ok(&mut server, 6, "diagnose", json!({}));
        let (over_id, over_fix) = find_uses_post_diag(&d_over);

        let no_stage_hook = WriteFaultHook::Callback(Arc::new(|point, _| {
            panic!("preflight FILE_TOO_LARGE must fail before staging/replacing: {point:?}");
        }));
        server.set_write_fault_hook(Some(no_stage_hook));
        let err = call_tool_err_obj(
            &mut server,
            7,
            "apply_quick_fix",
            json!({ "diagnostic_id": over_id, "fix_index": over_fix, "dry_run": false }),
        );
        server.set_write_fault_hook(None);

        assert_eq!(err["code"], "FILE_TOO_LARGE");
        assert_eq!(err["details"]["path"], entry_file);
        assert_eq!(err["details"]["failed_path"], entry_file);
        assert_eq!(err["details"]["actual_bytes"], json!(source_limit + 1));
        assert_eq!(err["details"]["limit_bytes"], json!(source_limit));
        let msg = err["message"].as_str().unwrap();
        assert!(
            msg.contains(entry_file)
                && msg.contains(&(source_limit + 1).to_string())
                && msg.contains(&source_limit.to_string()),
            "FILE_TOO_LARGE message must name path, actual bytes, and limit: {msg}"
        );
        assert_eq!(
            ws.read(entry_file),
            over_original,
            "rejected write must leave `{entry_file}` untouched"
        );
        assert_no_temp_files(ws.path());

        // Same session remains usable for subsequent queries.
        let d_next = call_tool_ok(&mut server, 8, "diagnose", json!({}));
        assert_eq!(d_next["valid"], json!(false));
        let sum_next = call_tool_ok(&mut server, 9, "workspace_summary", json!({}));
        assert_eq!(sum_next["actors"], json!(["sender"]));
    }

    // 2. Multibyte UTF-8 text: UTF-8 byte length (NOT char count) enforces exact limit and +1 rejection.
    {
        let ws = TempWorkspace::new("r3-f2-multibyte");
        ws.write("app.wodget", &missing_uses_template(""));
        ws.write("policy.json", simple_policy);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start mb server");
        let d0 = call_tool_ok(&mut server, 1, "diagnose", json!({}));
        let (id0, fix0) = find_uses_post_diag(&d0);
        let dry0 = call_tool_ok(
            &mut server,
            2,
            "apply_quick_fix",
            json!({ "diagnostic_id": id0, "fix_index": fix0, "dry_run": true }),
        );
        let base_fixed_len = dry0["updated_files"]["app.wodget"].as_str().unwrap().len();

        // Build UTF-8 padding dominated by 3-byte '中' chars so char count << source_limit
        // while byte length hits exact `source_limit` and `source_limit + 1`.
        let make_mb_pad = |target_bytes: usize| -> String {
            let tri = target_bytes / 3;
            let rem = target_bytes % 3;
            let mut s = "中".repeat(tri);
            s.push_str(&"x".repeat(rem));
            assert_eq!(s.len(), target_bytes);
            s
        };

        // 2a. Exact UTF-8 byte limit succeeds and reloads.
        let mb_exact_pad = make_mb_pad(source_limit - base_fixed_len);
        let mb_exact_src = missing_uses_template(&mb_exact_pad);
        assert!(mb_exact_src.chars().count() < source_limit / 2);
        ws.write("app.wodget", &mb_exact_src);
        let d_exact = call_tool_ok(&mut server, 3, "diagnose", json!({}));
        let (id_exact, fix_exact) = find_uses_post_diag(&d_exact);
        let ok_exact = call_tool_ok(
            &mut server,
            4,
            "apply_quick_fix",
            json!({ "diagnostic_id": id_exact, "fix_index": fix_exact, "dry_run": false }),
        );
        assert_eq!(ok_exact["diagnose"]["valid"], json!(true));
        let persisted = ws.read("app.wodget");
        assert_eq!(persisted.len(), source_limit);
        assert!(persisted.chars().count() < source_limit / 2);
        assert_no_temp_files(ws.path());

        // 2b. `source_limit + 1` UTF-8 bytes (char count still < source_limit / 2!) rejected with FILE_TOO_LARGE.
        let mb_over_pad = make_mb_pad(source_limit + 1 - base_fixed_len);
        let mb_over_src = missing_uses_template(&mb_over_pad);
        assert!(mb_over_src.len() <= source_limit);
        assert!(mb_over_src.chars().count() < source_limit / 2);
        ws.write("app.wodget", &mb_over_src);
        let d_over = call_tool_ok(&mut server, 5, "diagnose", json!({}));
        let (id_over, fix_over) = find_uses_post_diag(&d_over);

        server.set_write_fault_hook(Some(WriteFaultHook::Callback(Arc::new(|point, _| {
            panic!("multibyte FILE_TOO_LARGE must fail before staging: {point:?}");
        }))));
        let err_mb = call_tool_err_obj(
            &mut server,
            6,
            "apply_quick_fix",
            json!({ "diagnostic_id": id_over, "fix_index": fix_over, "dry_run": false }),
        );
        server.set_write_fault_hook(None);
        assert_eq!(err_mb["code"], "FILE_TOO_LARGE");
        assert_eq!(err_mb["details"]["path"], "app.wodget");
        assert_eq!(err_mb["details"]["actual_bytes"], json!(source_limit + 1));
        assert_eq!(err_mb["details"]["limit_bytes"], json!(source_limit));
        assert_eq!(ws.read("app.wodget"), mb_over_src);
        assert_no_temp_files(ws.path());
    }

    // 3. Multi-file batches where ONLY the LAST output is oversized:
    //    earlier target (`app.wodget`) must experience ZERO staging or replacement.
    //    3a. Transactional batch `[app.wodget (small), z_ui.wodget (source_limit + 1)]`.
    //    3b. End-to-end MCP `format_source(write: true)` batch `[app.wodget (small), z_big.json (> 4 MiB)]`.
    {
        let ws = TempWorkspace::new("r3-f2-multifile");
        let app_unformatted = "app \"MultiLimit\" {\nimport { Badge } from \"./z_ui.wodget\";\nlayout workspace;\nactor demo { view { <Badge label=\"ok\"></Badge> } }\n}\n";
        let z_ui_orig = "module {\n  export component Badge {\n    prop label: text;\n    view {\n      <span>{label}</span>\n    }\n  }\n}\n";
        let policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "demo": { "reads": [], "uses": [] } }
}"#;
        ws.write("app.wodget", app_unformatted);
        ws.write("z_ui.wodget", z_ui_orig);
        ws.write("policy.json", policy);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start multifile server");

        // 3a. Multi-file `.wodget` batch where ONLY the last target (`z_ui.wodget`) is `source_limit + 1`.
        let app_new = app_unformatted.replace("\"ok\"", "\"updated\"");
        let mut z_ui_over = format!("// {}\n", "z".repeat(source_limit));
        z_ui_over.truncate(source_limit + 1);
        assert_eq!(z_ui_over.len(), source_limit + 1);

        let pending = vec![
            wodget::mcp::PendingWrite {
                rel_path: "app.wodget".into(),
                expected_original: app_unformatted.into(),
                new_content: app_new,
            },
            wodget::mcp::PendingWrite {
                rel_path: "z_ui.wodget".into(),
                expected_original: z_ui_orig.into(),
                new_content: z_ui_over,
            },
        ];
        let no_stage_hook = WriteFaultHook::Callback(Arc::new(|point, _| {
            panic!("multi-file preflight must reject before ANY target is staged: {point:?}");
        }));
        let batch_err = server
            .workspace()
            .write_batch_transactional_with_hook(&pending, Some(&no_stage_hook))
            .expect_err("oversized last .wodget output must fail preflight");
        assert_eq!(batch_err.code, "FILE_TOO_LARGE");
        assert_eq!(batch_err.failed_path.as_deref(), Some("z_ui.wodget"));
        assert_eq!(batch_err.actual_bytes, Some(source_limit + 1));
        assert_eq!(batch_err.limit_bytes, Some(source_limit));
        assert!(batch_err.rolled_back_paths.is_empty());
        assert_eq!(ws.read("app.wodget"), app_unformatted);
        assert_eq!(ws.read("z_ui.wodget"), z_ui_orig);
        assert_no_temp_files(ws.path());

        // 3b. End-to-end MCP `format_source(write: true)` multi-file batch where `app.wodget` is
        //     small/changed and ONLY the last target (`z_big.json`) expands past `MAX_OVERLAY_BYTES`.
        //     Compact JSON array of short strings fits comfortably under 4 MiB on disk, while
        //     pretty-printing adds `\n  ` per element pushing it past 4 MiB!
        let count = 600_000usize;
        let mut big_compact = String::with_capacity(count * 4 + 2);
        big_compact.push('[');
        for i in 0..count {
            if i > 0 {
                big_compact.push(',');
            }
            big_compact.push_str("\"a\"");
        }
        big_compact.push(']');
        assert!(
            big_compact.len() < overlay_limit,
            "compact z_big.json ({}) must fit under 4 MiB on disk",
            big_compact.len()
        );
        ws.write("z_big.json", &big_compact);

        server.set_write_fault_hook(Some(no_stage_hook));
        let err_fmt_batch = call_tool_err_obj(
            &mut server,
            2,
            "format_source",
            json!({ "files": ["app.wodget", "z_big.json"], "write": true }),
        );
        server.set_write_fault_hook(None);

        assert_eq!(err_fmt_batch["code"], "FILE_TOO_LARGE");
        assert_eq!(err_fmt_batch["details"]["path"], "z_big.json");
        assert_eq!(err_fmt_batch["details"]["failed_path"], "z_big.json");
        assert!(err_fmt_batch["details"]["actual_bytes"].as_u64().unwrap() > overlay_limit as u64);
        assert_eq!(
            err_fmt_batch["details"]["limit_bytes"],
            json!(overlay_limit)
        );
        assert_eq!(ws.read("app.wodget"), app_unformatted);
        assert_eq!(ws.read("z_big.json"), big_compact);
        assert_no_temp_files(ws.path());

        // Subsequent query in the same session works cleanly and still sees `Badge`.
        let sym = call_tool_ok(
            &mut server,
            3,
            "inspect_symbol",
            json!({ "symbol": "Badge" }),
        );
        assert_eq!(sym["name"], "Badge");
    }

    // 4. JSON file larger than the 512 KiB source limit (> 512 KiB, <= 4 MiB) succeeds on read,
    //    write (`format_source`), same-session reload, and server restart!
    {
        let ws = TempWorkspace::new("r3-f2-large-json");
        let app_src = r#"app "LargeJson" {
  layout workspace;
  actor demo {
    state ok: bool = true;
    view { <p>{ok}</p> }
  }
}
"#;
        // Build a compact valid policy JSON whose pretty-formatted output is > 600 KiB and <= 4 MiB.
        let mut records_entries = String::new();
        for idx in 0..1_200usize {
            if idx > 0 {
                records_entries.push(',');
            }
            records_entries.push_str(&format!(
                "\"Rec_{idx:04}\":{{\"field_alpha_long_identifier_{idx:04}\":\"text\",\"field_beta_long_identifier_{idx:04}\":\"number\",\"field_gamma_long_identifier_{idx:04}\":\"bool\",\"field_delta_long_identifier_{idx:04}\":\"text\",\"field_epsilon_long_identifier_{idx:04}\":\"text\",\"field_zeta_long_identifier_{idx:04}\":\"text\",\"field_eta_long_identifier_{idx:04}\":\"text\",\"field_theta_long_identifier_{idx:04}\":\"text\",\"field_iota_long_identifier_{idx:04}\":\"text\",\"field_kappa_long_identifier_{idx:04}\":\"text\",\"field_lambda_long_identifier_{idx:04}\":\"text\",\"field_mu_long_identifier_{idx:04}\":\"text\"}}"
            ));
        }
        let large_policy_compact = format!(
            "{{\"schema_version\":3,\"records\":{{{records_entries}}},\"data\":{{}},\"capabilities\":{{}},\"actors\":{{\"demo\":{{\"reads\":[],\"uses\":[]}}}}}}"
        );
        assert!(
            large_policy_compact.len() > source_limit && large_policy_compact.len() < overlay_limit,
            "large policy must sit strictly between 512 KiB and 4 MiB (got {} bytes)",
            large_policy_compact.len()
        );

        ws.write("app.wodget", app_src);
        ws.write("policy.json", &large_policy_compact);

        let mut server =
            McpServer::new(McpConfig::new(ws.path())).expect("start large json server");
        let d_before = call_tool_ok(&mut server, 1, "diagnose", json!({}));
        assert_eq!(d_before["valid"], json!(true));

        let fmt_res = call_tool_ok(
            &mut server,
            2,
            "format_source",
            json!({ "files": ["policy.json"], "write": true }),
        );
        assert_eq!(fmt_res["written_count"], 1);
        let persisted_policy = ws.read("policy.json");
        assert!(
            persisted_policy.len() > source_limit && persisted_policy.len() <= overlay_limit,
            "persisted formatted policy.json must exceed 512 KiB and fit in 4 MiB (got {} bytes)",
            persisted_policy.len()
        );
        assert_no_temp_files(ws.path());

        let d_after = call_tool_ok(&mut server, 3, "diagnose", json!({}));
        assert_eq!(d_after["valid"], json!(true));

        let mut restarted =
            McpServer::new(McpConfig::new(ws.path())).expect("restart server with large JSON");
        let d_restart = call_tool_ok(&mut restarted, 1, "diagnose", json!({}));
        assert_eq!(d_restart["valid"], json!(true));
    }
}

#[test]
fn mcp_post_commit_refresh_failure_reports_committed_paths_distinctly_from_rejected_writes() {
    // 1. Deterministic injected post-commit refresh failure on single-file `apply_quick_fix`.
    {
        let ws = TempWorkspace::new("r3-f2-refresh-injected");
        let broken = r#"app "RefreshFail" {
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
        ws.write("app.wodget", broken);
        ws.write("policy.json", policy);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start server");
        let d = call_tool_ok(&mut server, 1, "diagnose", json!({}));
        let diag_id = d["diagnostics"][0]["diagnostic_id"]
            .as_str()
            .unwrap()
            .to_owned();

        server.set_write_fault_hook(Some(WriteFaultHook::FailPostCommitRefresh));
        let err = call_tool_err_obj(
            &mut server,
            2,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "fix_index": 0, "dry_run": false }),
        );
        server.set_write_fault_hook(None);

        assert_eq!(err["code"], "POST_COMMIT_REFRESH_FAILED");
        assert_eq!(err["details"]["committed"], json!(true));
        assert_eq!(err["details"]["committed_paths"], json!(["app.wodget"]));
        assert_eq!(err["details"]["refresh_error"]["code"], "WORKSPACE_IO");
        assert!(
            !err["details"]["refresh_error"]["message"]
                .as_str()
                .unwrap_or("")
                .is_empty()
        );
        let msg = err["message"].as_str().unwrap();
        assert!(
            msg.contains("committed") && msg.contains("retrying"),
            "error message must warn that writes already committed and retrying would repeat mutation: {msg}"
        );
        // The file MUST actually be committed on disk!
        assert!(ws.read("app.wodget").contains("uses post;"));
        assert_no_temp_files(ws.path());

        // Clearing fault hook allows subsequent diagnose to see committed valid state.
        let d_after = call_tool_ok(&mut server, 3, "diagnose", json!({}));
        assert_eq!(d_after["valid"], json!(true));
    }

    // 2. Real `refresh_workspace_snapshot` failure after multi-file `rename_symbol` commits on disk.
    {
        let ws = TempWorkspace::new("r3-f2-refresh-real");
        let ui_src = r#"module {
  export component Badge {
    prop label: text;
    view {
      <span>{label}</span>
    }
  }
}
"#;
        let app_src = r#"app "RefreshMulti" {
  import { Badge } from "./ui.wodget";
  layout workspace;
  actor demo {
    view {
      <Badge label="ok"></Badge>
    }
  }
}
"#;
        let policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "demo": { "reads": [], "uses": [] } }
}"#;
        ws.write("app.wodget", app_src);
        ws.write("ui.wodget", ui_src);
        ws.write("policy.json", policy);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start multi server");
        // Right after commit (before refresh), inject an unreadable invalid UTF-8 file so the
        // REAL `refresh_workspace_snapshot` fails with `INVALID_UTF8`.
        server.set_write_fault_hook(Some(WriteFaultHook::Callback(Arc::new(|point, root| {
            if let WriteFaultPoint::AfterCommitBeforeRefresh { .. } = point {
                fs::write(root.join("corrupt.wodget"), [0xFFu8, 0xFE, 0x00, 0xFF])
                    .expect("write corrupt file before refresh");
            }
            WriteFaultAction::Continue
        }))));
        let err = call_tool_err_obj(
            &mut server,
            1,
            "rename_symbol",
            json!({ "symbol": "Badge", "new_name": "Pill", "dry_run": false }),
        );
        server.set_write_fault_hook(None);

        assert_eq!(err["code"], "POST_COMMIT_REFRESH_FAILED");
        assert_eq!(err["details"]["committed"], json!(true));
        assert_eq!(
            err["details"]["committed_paths"],
            json!(["app.wodget", "ui.wodget"])
        );
        assert_eq!(err["details"]["refresh_error"]["code"], "INVALID_UTF8");
        // Both targets MUST be committed on disk.
        assert!(ws.read("app.wodget").contains("<Pill label=\"ok\"></Pill>"));
        assert!(ws.read("ui.wodget").contains("export component Pill"));
        assert_no_temp_files(ws.path());

        // Removing the corrupt file restores clean operation in the same session.
        fs::remove_file(ws.path().join("corrupt.wodget")).expect("remove corrupt file");
        let d_recovered = call_tool_ok(&mut server, 2, "diagnose", json!({}));
        assert_eq!(d_recovered["valid"], json!(true));
    }
}

#[test]
fn mcp_apply_quick_fix_requires_complete_selector_and_validates_all_selector_modes() {
    let ws = TempWorkspace::new("r3-f4-selector");
    let single_diag_app = r#"app "SingleSelector" {
  layout workspace;
  data board {
    message: text = "";
  }
  capability post writes board.message;
  actor sender {
    action send() {
      invoke post("hello");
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
    ws.write("app.wodget", single_diag_app);
    ws.write("policy.json", policy);

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start selector server");

    // 1. Check `tools/list` schema alternatives & minLength constraints.
    let list = rpc_req(&mut server, 1, "tools/list", json!({}));
    let qf_tool = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "apply_quick_fix")
        .expect("apply_quick_fix descriptor");
    let schema = &qf_tool["inputSchema"];
    assert_eq!(schema["required"], json!(["fix_index"]));
    assert_eq!(schema["properties"]["diagnostic_id"]["minLength"], json!(1));
    assert_eq!(schema["properties"]["file"]["minLength"], json!(1));
    assert_eq!(
        schema["properties"]["diagnostic_code"]["minLength"],
        json!(1)
    );
    let any_of = schema["anyOf"].as_array().expect("anyOf alternatives");
    assert_eq!(any_of.len(), 2);
    assert!(
        any_of
            .iter()
            .any(|alt| alt["required"] == json!(["diagnostic_id"]))
    );
    assert!(
        any_of
            .iter()
            .any(|alt| alt["required"] == json!(["file", "diagnostic_code"]))
    );

    // Confirm there is EXACTLY ONE fixable diagnostic in the workspace.
    let diag = call_tool_ok(&mut server, 2, "diagnose", json!({}));
    let diags = diag["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1, "expected exactly one diagnostic: {diag}");
    let diag_id = diags[0]["diagnostic_id"].as_str().unwrap().to_owned();
    let diag_code = diags[0]["code"].as_str().unwrap().to_owned();
    assert!(
        !diags[0]["quick_fixes"].as_array().unwrap().is_empty(),
        "expected fixable diagnostic"
    );

    // 2. Reject absent, file-only, code-only, and empty/whitespace selectors in BOTH dry_run=true
    //    and dry_run=false modes with `INVALID_SELECTOR` and ZERO writes!
    let no_write_hook = WriteFaultHook::Callback(Arc::new(|point, _| {
        panic!("invalid selector must never invoke writer: {point:?}");
    }));
    server.set_write_fault_hook(Some(no_write_hook));

    let invalid_cases = vec![
        ("absent", json!({ "fix_index": 0 })),
        ("file_only", json!({ "file": "app.wodget", "fix_index": 0 })),
        (
            "code_only",
            json!({ "diagnostic_code": diag_code, "fix_index": 0 }),
        ),
        ("empty_id", json!({ "diagnostic_id": "", "fix_index": 0 })),
        (
            "whitespace_id",
            json!({ "diagnostic_id": "   ", "fix_index": 0 }),
        ),
        (
            "empty_file_legacy",
            json!({ "file": "", "diagnostic_code": diag_code, "fix_index": 0 }),
        ),
        (
            "whitespace_file_legacy",
            json!({ "file": "  ", "diagnostic_code": diag_code, "fix_index": 0 }),
        ),
        (
            "empty_code_legacy",
            json!({ "file": "app.wodget", "diagnostic_code": "", "fix_index": 0 }),
        ),
        (
            "whitespace_code_legacy",
            json!({ "file": "app.wodget", "diagnostic_code": " \t ", "fix_index": 0 }),
        ),
        (
            "id_plus_empty_file",
            json!({ "diagnostic_id": diag_id, "file": "", "fix_index": 0 }),
        ),
        (
            "id_plus_whitespace_code",
            json!({ "diagnostic_id": diag_id, "diagnostic_code": " ", "fix_index": 0 }),
        ),
    ];

    let mut req_id = 10i64;
    for (label, base_args) in &invalid_cases {
        for dry_run in [true, false] {
            let mut args = base_args.clone();
            args.as_object_mut()
                .unwrap()
                .insert("dry_run".into(), json!(dry_run));
            let (code, _) = call_tool_err(&mut server, req_id, "apply_quick_fix", args);
            req_id += 1;
            assert_eq!(
                code, "INVALID_SELECTOR",
                "case `{label}` (dry_run={dry_run}) must fail with INVALID_SELECTOR"
            );
            assert_eq!(ws.read("app.wodget"), single_diag_app);
        }
    }

    // 3. Stale ID, ID+field mismatches, and invalid fix_index rejected in both preview & write with zero writes.
    for dry_run in [true, false] {
        let (stale_code, _) = call_tool_err(
            &mut server,
            req_id,
            "apply_quick_fix",
            json!({ "diagnostic_id": "diag_stale_does_not_exist", "fix_index": 0, "dry_run": dry_run }),
        );
        req_id += 1;
        assert_eq!(stale_code, "STALE_DIAGNOSTIC");

        let (mis_file, _) = call_tool_err(
            &mut server,
            req_id,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "file": "wrong.wodget", "fix_index": 0, "dry_run": dry_run }),
        );
        req_id += 1;
        assert_eq!(mis_file, "DIAGNOSTIC_MISMATCH");

        let (mis_code, _) = call_tool_err(
            &mut server,
            req_id,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "diagnostic_code": "WRONG_CODE", "fix_index": 0, "dry_run": dry_run }),
        );
        req_id += 1;
        assert_eq!(mis_code, "DIAGNOSTIC_MISMATCH");

        let (bad_idx, _) = call_tool_err(
            &mut server,
            req_id,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "fix_index": 99, "dry_run": dry_run }),
        );
        req_id += 1;
        assert_eq!(bad_idx, "QUICK_FIX_NOT_FOUND");

        assert_eq!(ws.read("app.wodget"), single_diag_app);
    }
    server.set_write_fault_hook(None);

    // 4. Preserve ALL valid selector modes: ID-only, matching ID+file, matching ID+code,
    //    matching ID+file+code, and unique legacy (file, diagnostic_code).
    let valid_modes = vec![
        (
            "id_only",
            json!({ "diagnostic_id": diag_id, "fix_index": 0 }),
        ),
        (
            "id_plus_file",
            json!({ "diagnostic_id": diag_id, "file": "app.wodget", "fix_index": 0 }),
        ),
        (
            "id_plus_code",
            json!({ "diagnostic_id": diag_id, "diagnostic_code": diag_code, "fix_index": 0 }),
        ),
        (
            "id_plus_file_and_code",
            json!({ "diagnostic_id": diag_id, "file": "app.wodget", "diagnostic_code": diag_code, "fix_index": 0 }),
        ),
        (
            "unique_legacy_pair",
            json!({ "file": "app.wodget", "diagnostic_code": diag_code, "fix_index": 0 }),
        ),
    ];

    for (label, base_args) in valid_modes {
        ws.write("app.wodget", single_diag_app);
        let mut dry_args = base_args.clone();
        dry_args
            .as_object_mut()
            .unwrap()
            .insert("dry_run".into(), json!(true));
        let dry = call_tool_ok(&mut server, req_id, "apply_quick_fix", dry_args);
        req_id += 1;
        assert_eq!(
            dry["diagnose"]["valid"],
            json!(true),
            "preview failed for `{label}`: {dry}"
        );
        assert_eq!(ws.read("app.wodget"), single_diag_app);

        let mut write_args = base_args;
        write_args
            .as_object_mut()
            .unwrap()
            .insert("dry_run".into(), json!(false));
        let applied = call_tool_ok(&mut server, req_id, "apply_quick_fix", write_args);
        req_id += 1;
        assert_eq!(
            applied["diagnose"]["valid"],
            json!(true),
            "write failed for `{label}`: {applied}"
        );
        assert_eq!(
            ws.read("app.wodget"),
            dry["updated_files"]["app.wodget"].as_str().unwrap(),
            "preview and persisted bytes must agree for `{label}`"
        );
        assert_no_temp_files(ws.path());
    }
}

#[test]
fn mcp_missing_capability_quick_fix_is_syntax_aware_across_tricky_fixtures() {
    let policy_two_caps = r#"{
  "schema_version": 3,
  "data": {
    "board": { "fields": { "message": "text" } },
    "audit_log": { "fields": { "entry": "text" } }
  },
  "capabilities": {
    "post": { "store": "board", "field": "message" },
    "audit": { "store": "audit_log", "field": "entry" }
  },
  "actors": {
    "alpha": { "reads": [], "uses": ["audit"] },
    "beta": { "reads": [], "uses": ["post", "audit"] },
    "sender": { "reads": [], "uses": ["post", "audit"] }
  }
}"#;

    let find_post_fix = |diag: &Value| -> (String, usize) {
        diag["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|d| {
                let id = d["diagnostic_id"].as_str()?;
                let idx = d["quick_fixes"]
                    .as_array()?
                    .iter()
                    .position(|f| f["title"].as_str().unwrap_or("").contains("post"))?;
                Some((id.to_owned(), idx))
            })
            .unwrap_or_else(|| panic!("expected quick fix for `post` in diagnostics: {diag}"))
    };

    // 1. Comments & strings containing `uses`, braces `{ }`, and semicolons `;`.
    {
        let ws = TempWorkspace::new("r3-f3-comments-strings");
        let src = r#"app "CommentsAndStrings" {
  // actor sender { uses fake_cap; }
  // uses other; { };
  layout workspace;
  data board { message: text = ""; }
  data audit_log { entry: text = ""; }
  capability post writes board.message;
  capability audit writes audit_log.entry;
  // actor sender { uses fake_before_actor; }
  actor sender { // uses fake_on_brace_line; { }
    // uses decoy; { }
    state decoy: text = "actor sender { uses fake_in_string; }";
    action send() {
      invoke post(decoy);
    }
    view {
      <button on:click={send()}>Send</button>
    }
  }
}
"#;
        ws.write("app.wodget", src);
        ws.write("policy.json", policy_two_caps);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start f3 comments");
        let d = call_tool_ok(&mut server, 1, "diagnose", json!({}));
        let (diag_id, fix_idx) = find_post_fix(&d);

        let preview = call_tool_ok(
            &mut server,
            2,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "fix_index": fix_idx, "dry_run": true }),
        );
        assert_eq!(preview["diagnose"]["valid"], json!(true));
        assert_eq!(ws.read("app.wodget"), src);

        let applied = call_tool_ok(
            &mut server,
            3,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "fix_index": fix_idx, "dry_run": false }),
        );
        assert_eq!(applied["diagnose"]["valid"], json!(true));
        assert_eq!(applied["diagnose"]["error_count"], 0);
        let persisted = ws.read("app.wodget");
        assert_eq!(
            persisted,
            preview["updated_files"]["app.wodget"].as_str().unwrap()
        );
        assert!(persisted.contains("// actor sender { uses fake_cap; }"));
        assert!(persisted.contains("// uses other; { };"));
        assert!(persisted.contains("// uses fake_on_brace_line; { }"));
        assert!(
            persisted.contains("state decoy: text = \"actor sender { uses fake_in_string; }\";")
        );
        assert_eq!(
            persisted.matches("uses post;").count(),
            1,
            "grant `uses post;` must appear exactly once: {persisted}"
        );
        assert_eq!(
            call_tool_ok(&mut server, 4, "diagnose", json!({}))["valid"],
            json!(true)
        );
        assert_no_temp_files(ws.path());
    }

    // 2. Two actors on ONE line: only the intended actor (`beta`) changes; `alpha` stays untouched.
    {
        let ws = TempWorkspace::new("r3-f3-two-actors-one-line");
        let src = "app \"TwoOnOneLine\" {\n  layout workspace;\n  data board { message: text = \"\"; }\n  data audit_log { entry: text = \"\"; }\n  capability post writes board.message;\n  capability audit writes audit_log.entry;\n  actor alpha { uses audit; action log_it() { invoke audit(\"a\"); } view { <button on:click={log_it()}>A</button> } } actor beta { action send() { invoke post(\"b\"); } view { <button on:click={send()}>B</button> } }\n}\n";
        ws.write("app.wodget", src);
        ws.write("policy.json", policy_two_caps);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start f3 two actors");
        let d = call_tool_ok(&mut server, 1, "diagnose", json!({}));
        let (diag_id, fix_idx) = find_post_fix(&d);

        let preview = call_tool_ok(
            &mut server,
            2,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "fix_index": fix_idx, "dry_run": true }),
        );
        assert_eq!(preview["diagnose"]["valid"], json!(true));

        let applied = call_tool_ok(
            &mut server,
            3,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "fix_index": fix_idx, "dry_run": false }),
        );
        assert_eq!(applied["diagnose"]["valid"], json!(true));
        let persisted = ws.read("app.wodget");
        assert_eq!(
            persisted,
            preview["updated_files"]["app.wodget"].as_str().unwrap()
        );
        // `alpha` must remain untouched; `beta` gets `post` exactly once.
        let alpha_part = persisted
            .split("actor beta")
            .next()
            .expect("actor alpha section");
        let beta_part = persisted
            .split("actor beta")
            .nth(1)
            .expect("actor beta section");
        assert!(
            !alpha_part.contains("uses post"),
            "alpha must not be modified: {persisted}"
        );
        assert!(
            alpha_part.contains("actor alpha { uses audit;"),
            "alpha grant must stay intact: {persisted}"
        );
        assert_eq!(
            beta_part.matches("uses post;").count(),
            1,
            "beta must receive `uses post;` exactly once: {persisted}"
        );
        assert_eq!(
            call_tool_ok(&mut server, 4, "diagnose", json!({}))["valid"],
            json!(true)
        );
    }

    // 3. Existing grant list (`uses audit;`) appends `post` cleanly without breaking `audit`.
    {
        let ws = TempWorkspace::new("r3-f3-existing-uses");
        let src = r#"app "ExistingUses" {
  layout workspace;
  data board { message: text = ""; }
  data audit_log { entry: text = ""; }
  capability post writes board.message;
  capability audit writes audit_log.entry;
  actor sender {
    uses audit; // trailing comment with ; and { }
    action send() {
      invoke audit("start");
      invoke post("done");
    }
    view {
      <button on:click={send()}>Send</button>
    }
  }
}
"#;
        ws.write("app.wodget", src);
        ws.write("policy.json", policy_two_caps);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start f3 existing");
        let d = call_tool_ok(&mut server, 1, "diagnose", json!({}));
        let (diag_id, fix_idx) = find_post_fix(&d);

        let preview = call_tool_ok(
            &mut server,
            2,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "fix_index": fix_idx, "dry_run": true }),
        );
        assert_eq!(preview["diagnose"]["valid"], json!(true));

        let applied = call_tool_ok(
            &mut server,
            3,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "fix_index": fix_idx, "dry_run": false }),
        );
        assert_eq!(applied["diagnose"]["valid"], json!(true));
        let persisted = ws.read("app.wodget");
        assert_eq!(
            persisted,
            preview["updated_files"]["app.wodget"].as_str().unwrap()
        );
        assert!(persisted.contains("uses audit, post;"));
        assert!(persisted.contains("// trailing comment with ; and { }"));
        assert_eq!(persisted.matches("post;").count(), 1);
        assert_eq!(
            call_tool_ok(&mut server, 4, "diagnose", json!({}))["valid"],
            json!(true)
        );
    }

    // 4. Duplicate grant suppressed when actor ALREADY declares `uses post;` in source.
    {
        let ws = TempWorkspace::new("r3-f3-dup-suppressed");
        let src = r#"app "DuplicateSuppressed" {
  layout workspace;
  data board { message: text = ""; }
  capability post writes board.message;
  actor sender {
    uses post;
    action send() {
      invoke post("hi");
    }
    view {
      <button on:click={send()}>Send</button>
    }
  }
}
"#;
        // Policy omits `post` so an authority diagnostic fires even though source already has `uses post;`.
        let policy_revoked = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "sender": { "reads": [], "uses": [] } }
}"#;
        ws.write("app.wodget", src);
        ws.write("policy.json", policy_revoked);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start f3 dup");
        let d = call_tool_ok(&mut server, 1, "diagnose", json!({}));
        assert_eq!(d["valid"], json!(false));
        let has_dup_uses_fix = d["diagnostics"].as_array().unwrap().iter().any(|diag| {
            diag["quick_fixes"].as_array().is_some_and(|fs| {
                fs.iter().any(|f| {
                    f["title"].as_str().unwrap_or("").contains("uses post")
                        || f["title"]
                            .as_str()
                            .unwrap_or("")
                            .contains("Add `uses post`")
                })
            })
        });
        assert!(
            !has_dup_uses_fix,
            "duplicate `uses post` quick fix must be suppressed when actor already declares `uses post;`: {d}"
        );
    }

    // 5. CRLF (`\r\n`) input preserves `\r\n` line endings cleanly in both preview and write.
    {
        let ws = TempWorkspace::new("r3-f3-crlf");
        let crlf_src = "app \"CrlfUses\" {\r\n  layout workspace;\r\n  data board {\r\n    message: text = \"\";\r\n  }\r\n  capability post writes board.message;\r\n  actor sender {\r\n    state msg: text = \"hi\";\r\n    action send() {\r\n      invoke post(msg);\r\n    }\r\n    view {\r\n      <button on:click={send()}>Send</button>\r\n    }\r\n  }\r\n}\r\n";
        ws.write("app.wodget", crlf_src);
        ws.write("policy.json", policy_two_caps);

        let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start f3 crlf");
        let d = call_tool_ok(&mut server, 1, "diagnose", json!({}));
        let (diag_id, fix_idx) = find_post_fix(&d);

        let preview = call_tool_ok(
            &mut server,
            2,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "fix_index": fix_idx, "dry_run": true }),
        );
        assert_eq!(preview["diagnose"]["valid"], json!(true));

        let applied = call_tool_ok(
            &mut server,
            3,
            "apply_quick_fix",
            json!({ "diagnostic_id": diag_id, "fix_index": fix_idx, "dry_run": false }),
        );
        assert_eq!(applied["diagnose"]["valid"], json!(true));
        let persisted = ws.read("app.wodget");
        assert_eq!(
            persisted,
            preview["updated_files"]["app.wodget"].as_str().unwrap()
        );
        assert!(persisted.contains("uses post;\r\n"));
        assert!(
            !persisted.replace("\r\n", "").contains('\n'),
            "CRLF file must not gain stray LF line endings: {persisted:?}"
        );
        assert_eq!(persisted.matches("uses post;").count(), 1);
        assert_eq!(
            call_tool_ok(&mut server, 4, "diagnose", json!({}))["valid"],
            json!(true)
        );
    }
}

#[test]
fn mcp_apply_quick_fix_round_trips_explicit_entry_and_rejects_mismatches() {
    let ws = TempWorkspace::new("r4-f4-entry-roundtrip");

    let default_app = r#"app "DefaultApp" {
  layout workspace;
  data board {
    message: text = "";
  }
  capability post writes board.message;
  actor main_sender {
    state msg: text = "from-default";
    action send() {
      invoke post(msg);
    }
    view {
      <button on:click={send()}>Send</button>
    }
  }
}
"#;

    let helper_mod = r#"module {
  export component Badge {
    prop label: text;
    view {
      <span class="badge">{label}</span>
    }
  }
}
"#;

    let secondary_app = r#"app "SecondaryApp" {
  import { Badge } from "./helper.wodget";
  layout workspace;
  data audit_log {
    entry: text = "";
  }
  capability audit writes audit_log.entry;
  actor sec_sender {
    state note: text = "from-secondary";
    action record() {
      invoke audit(note);
    }
    view {
      <section>
        <Badge label={note}></Badge>
        <button on:click={record()}>Record</button>
      </section>
    }
  }
}
"#;

    let shared_policy = r#"{
  "schema_version": 3,
  "data": {
    "board": { "fields": { "message": "text" } },
    "audit_log": { "fields": { "entry": "text" } }
  },
  "capabilities": {
    "post": { "store": "board", "field": "message" },
    "audit": { "store": "audit_log", "field": "entry" }
  },
  "actors": {
    "main_sender": { "reads": [], "uses": ["post"] },
    "sec_sender": { "reads": [], "uses": ["audit"] }
  }
}"#;

    ws.write("app.wodget", default_app);
    ws.write("helper.wodget", helper_mod);
    ws.write("secondary.wodget", secondary_app);
    ws.write("policy.json", shared_policy);

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start entry server");

    // 1. Verify `tools/list` schema advertises `entry` on `apply_quick_fix` and documents
    //    entry round-trip & speculative overlay semantics on both tools.
    let list = rpc_req(&mut server, 1, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    let diag_tool = tools
        .iter()
        .find(|t| t["name"] == "diagnose")
        .expect("diagnose descriptor");
    let qf_tool = tools
        .iter()
        .find(|t| t["name"] == "apply_quick_fix")
        .expect("apply_quick_fix descriptor");
    assert_eq!(
        qf_tool["inputSchema"]["properties"]["entry"]["type"],
        json!("string")
    );
    assert_eq!(
        qf_tool["inputSchema"]["properties"]["entry"]["minLength"],
        json!(1)
    );
    let qf_desc = qf_tool["description"].as_str().unwrap();
    assert!(
        qf_desc.contains("entry") && qf_desc.contains("overlay"),
        "apply_quick_fix description must explain entry round-trip and overlay semantics: {qf_desc}"
    );
    let diag_desc = diag_tool["description"].as_str().unwrap();
    assert!(
        diag_desc.contains("entry") && diag_desc.contains("overlay"),
        "diagnose description must explain entry round-trip and overlay semantics: {diag_desc}"
    );

    // 2. Diagnose the secondary app and obtain its snapshot-bound diagnostic_id.
    let sec_diag = call_tool_ok(
        &mut server,
        2,
        "diagnose",
        json!({ "entry": "secondary.wodget" }),
    );
    assert_eq!(sec_diag["valid"], json!(false));
    let sec_diags = sec_diag["diagnostics"].as_array().unwrap();
    assert_eq!(
        sec_diags.len(),
        1,
        "expected exactly one diagnostic for secondary.wodget: {sec_diag}"
    );
    assert_eq!(sec_diags[0]["file"], "secondary.wodget");
    let sec_diag_id = sec_diags[0]["diagnostic_id"].as_str().unwrap().to_owned();
    assert!(
        !sec_diags[0]["quick_fixes"].as_array().unwrap().is_empty(),
        "expected quick fix for secondary.wodget: {sec_diag}"
    );

    // 3. Negative controls MUST reject BEFORE writing with zero disk changes or temp files.
    let no_write_hook = WriteFaultHook::Callback(Arc::new(|point, _| {
        panic!("rejected apply_quick_fix must never stage or write disk: {point:?}");
    }));
    server.set_write_fault_hook(Some(no_write_hook));

    let mut req_id = 10i64;
    for dry_run in [true, false] {
        // 3a. Wrong `entry` ("app.wodget") with secondary diagnostic_id -> STALE_DIAGNOSTIC.
        let (wrong_entry_code, _) = call_tool_err(
            &mut server,
            req_id,
            "apply_quick_fix",
            json!({
                "entry": "app.wodget",
                "diagnostic_id": sec_diag_id,
                "fix_index": 0,
                "dry_run": dry_run
            }),
        );
        req_id += 1;
        assert_eq!(
            wrong_entry_code, "STALE_DIAGNOSTIC",
            "wrong entry must fail with STALE_DIAGNOSTIC (dry_run={dry_run})"
        );

        // 3b. Omitted `entry` with secondary-only diagnostic_id -> STALE_DIAGNOSTIC.
        let (omitted_entry_code, _) = call_tool_err(
            &mut server,
            req_id,
            "apply_quick_fix",
            json!({
                "diagnostic_id": sec_diag_id,
                "fix_index": 0,
                "dry_run": dry_run
            }),
        );
        req_id += 1;
        assert_eq!(
            omitted_entry_code, "STALE_DIAGNOSTIC",
            "omitted entry for secondary ID must fail with STALE_DIAGNOSTIC (dry_run={dry_run})"
        );

        // 3c. Entry validation parity with diagnose (traversal, empty, non-source, missing).
        for (bad_entry, expected_err) in [
            ("../escape.wodget", "INVALID_PATH"),
            ("", "INVALID_PATH"),
            ("policy.json", "INVALID_ENTRY"),
            ("missing.wodget", "FILE_NOT_FOUND"),
        ] {
            let (err_code, _) = call_tool_err(
                &mut server,
                req_id,
                "apply_quick_fix",
                json!({
                    "entry": bad_entry,
                    "diagnostic_id": sec_diag_id,
                    "fix_index": 0,
                    "dry_run": dry_run
                }),
            );
            req_id += 1;
            assert_eq!(
                err_code, expected_err,
                "invalid entry `{bad_entry}` (dry_run={dry_run})"
            );
        }
    }

    // 3d. Transient overlay diagnostic IDs MUST be rejected against disk state without
    //     persisting any speculative overlay (covering files_overlay and policy_overlay).
    let speculative_secondary = secondary_app.replace("from-secondary", "from-speculative-overlay");
    let overlay_diag = call_tool_ok(
        &mut server,
        req_id,
        "diagnose",
        json!({
            "entry": "secondary.wodget",
            "files_overlay": { "secondary.wodget": speculative_secondary }
        }),
    );
    req_id += 1;
    let overlay_diag_id = overlay_diag["diagnostics"][0]["diagnostic_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(
        overlay_diag_id, sec_diag_id,
        "transient overlay must alter snapshot fingerprint and diagnostic_id"
    );
    let (ov_code, _) = call_tool_err(
        &mut server,
        req_id,
        "apply_quick_fix",
        json!({
            "entry": "secondary.wodget",
            "diagnostic_id": overlay_diag_id,
            "fix_index": 0,
            "dry_run": false
        }),
    );
    req_id += 1;
    assert_eq!(ov_code, "STALE_DIAGNOSTIC");
    assert_eq!(ws.read("secondary.wodget"), secondary_app);

    let speculative_policy = shared_policy.replace(
        "\"reads\": [], \"uses\": [\"audit\"]",
        "\"reads\": [\"audit_log\"], \"uses\": [\"audit\"]",
    );
    let pol_overlay_diag = call_tool_ok(
        &mut server,
        req_id,
        "diagnose",
        json!({
            "entry": "secondary.wodget",
            "policy_overlay": speculative_policy
        }),
    );
    req_id += 1;
    let pol_overlay_id = pol_overlay_diag["diagnostics"][0]["diagnostic_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (pol_ov_code, _) = call_tool_err(
        &mut server,
        req_id,
        "apply_quick_fix",
        json!({
            "entry": "secondary.wodget",
            "diagnostic_id": pol_overlay_id,
            "fix_index": 0,
            "dry_run": false
        }),
    );
    req_id += 1;
    assert_eq!(pol_ov_code, "STALE_DIAGNOSTIC");
    assert_eq!(ws.read("policy.json"), shared_policy);

    // 3e. Externally modify an imported dependency (`helper.wodget`) after diagnosis ->
    //     snapshot fingerprint changes and `apply_quick_fix` rejects with STALE_DIAGNOSTIC.
    let modified_helper = helper_mod.replace("class=\"badge\"", "class=\"badge-v2\"");
    ws.write("helper.wodget", &modified_helper);
    let (dep_stale_code, _) = call_tool_err(
        &mut server,
        req_id,
        "apply_quick_fix",
        json!({
            "entry": "secondary.wodget",
            "diagnostic_id": sec_diag_id,
            "fix_index": 0,
            "dry_run": false
        }),
    );
    req_id += 1;
    assert_eq!(dep_stale_code, "STALE_DIAGNOSTIC");
    assert_eq!(ws.read("secondary.wodget"), secondary_app);
    assert_eq!(ws.read("app.wodget"), default_app);
    assert_eq!(ws.read("helper.wodget"), modified_helper);
    assert_no_temp_files(ws.path());

    // Clear panic-on-write hook before positive round-trip.
    server.set_write_fault_hook(None);

    // 4. Re-diagnose `secondary.wodget` on current disk state, preview with normalized
    //    `./secondary.wodget`, then commit with `secondary.wodget`.
    let fresh_sec_diag = call_tool_ok(
        &mut server,
        req_id,
        "diagnose",
        json!({ "entry": "secondary.wodget" }),
    );
    req_id += 1;
    let fresh_sec_id = fresh_sec_diag["diagnostics"][0]["diagnostic_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(fresh_sec_id, sec_diag_id);

    let preview = call_tool_ok(
        &mut server,
        req_id,
        "apply_quick_fix",
        json!({
            "entry": "./secondary.wodget",
            "diagnostic_id": fresh_sec_id,
            "fix_index": 0,
            "dry_run": true
        }),
    );
    req_id += 1;
    assert_eq!(preview["dry_run"], json!(true));
    // Post-preview diagnostics MUST describe secondary.wodget (now valid!) even though
    // default app.wodget still has an unfixed diagnostic.
    assert_eq!(preview["diagnose"]["valid"], json!(true));
    assert_eq!(preview["diagnose"]["error_count"], json!(0));
    assert_eq!(preview["diagnose"]["diagnostics"], json!([]));
    let preview_updated = preview["updated_files"].as_object().unwrap();
    assert_eq!(preview_updated.len(), 1);
    assert!(preview_updated.contains_key("secondary.wodget"));
    assert_eq!(ws.read("secondary.wodget"), secondary_app);
    assert_eq!(ws.read("app.wodget"), default_app);
    assert_eq!(ws.read("helper.wodget"), modified_helper);

    let committed = call_tool_ok(
        &mut server,
        req_id,
        "apply_quick_fix",
        json!({
            "entry": "secondary.wodget",
            "diagnostic_id": fresh_sec_id,
            "fix_index": 0,
            "dry_run": false
        }),
    );
    req_id += 1;
    assert_eq!(committed["dry_run"], json!(false));
    assert_eq!(committed["updated_files"], preview["updated_files"]);
    assert_eq!(committed["diffs"], preview["diffs"]);
    assert_eq!(committed["diagnose"]["valid"], json!(true));
    assert_eq!(committed["diagnose"]["error_count"], json!(0));
    assert_eq!(committed["diagnose"]["diagnostics"], json!([]));

    let persisted_secondary = ws.read("secondary.wodget");
    assert_eq!(
        persisted_secondary,
        preview["updated_files"]["secondary.wodget"]
            .as_str()
            .unwrap()
    );
    assert!(persisted_secondary.contains("uses audit;"));
    assert_eq!(
        ws.read("app.wodget"),
        default_app,
        "default app.wodget must remain untouched"
    );
    assert_eq!(
        ws.read("helper.wodget"),
        modified_helper,
        "helper.wodget must remain untouched"
    );
    assert_no_temp_files(ws.path());

    // 5. Subsequent ordinary request (no `entry`) MUST still use default `app.wodget`,
    //    and both ID-only and unique legacy `(file, diagnostic_code)` still work on it.
    let default_summary = call_tool_ok(&mut server, req_id, "workspace_summary", json!({}));
    req_id += 1;
    assert_eq!(default_summary["entry"], json!("app.wodget"));

    let default_diag = call_tool_ok(&mut server, req_id, "diagnose", json!({}));
    req_id += 1;
    assert_eq!(default_diag["valid"], json!(false));
    let def_diags = default_diag["diagnostics"].as_array().unwrap();
    assert_eq!(def_diags.len(), 1);
    assert_eq!(def_diags[0]["file"], "app.wodget");
    let def_id = def_diags[0]["diagnostic_id"].as_str().unwrap().to_owned();
    let def_code = def_diags[0]["code"].as_str().unwrap().to_owned();

    // 5a. ID-only on default app.
    let def_id_applied = call_tool_ok(
        &mut server,
        req_id,
        "apply_quick_fix",
        json!({ "diagnostic_id": def_id, "fix_index": 0, "dry_run": false }),
    );
    req_id += 1;
    assert_eq!(def_id_applied["diagnose"]["valid"], json!(true));
    assert!(ws.read("app.wodget").contains("uses post;"));

    // 5b. Unique legacy `(file, diagnostic_code)` on default app.
    ws.write("app.wodget", default_app);
    let def_legacy_applied = call_tool_ok(
        &mut server,
        req_id,
        "apply_quick_fix",
        json!({
            "file": "app.wodget",
            "diagnostic_code": def_code,
            "fix_index": 0,
            "dry_run": false
        }),
    );
    assert_eq!(def_legacy_applied["diagnose"]["valid"], json!(true));
    assert!(ws.read("app.wodget").contains("uses post;"));
    assert_eq!(ws.read("secondary.wodget"), persisted_secondary);
    assert_no_temp_files(ws.path());
}

#[test]
fn mcp_format_source_rejects_duplicate_json_keys_and_formats_valid_controls() {
    let ws = TempWorkspace::new("r4-f2-dup-json-format");
    let unformatted_app = "app \"DupJsonFmt\" {\nlayout workspace;\n  data board { message: text = \"\"; }\n  capability post writes board.message;\nactor sender {\nuses post;\n    state msg: text = \"hi\";\naction send() { invoke post(\"ok\"); }\n    view {\n      <section>\n        <input id=\"msg\" input=\"msg\" bind:value={msg}>\n        <button on:click={send()}>Send</button>\n      </section>\n    }\n  }\n}\n";

    let valid_compact_policy = r#"{"schema_version":3,"data":{"board":{"fields":{"message":"text"}}},"capabilities":{"post":{"store":"board","field":"message"}},"actors":{"sender":{"reads":[],"uses":["post"]}}}"#;
    let valid_compact_contract = r#"{"schema_version":2,"nodes":[{"id":"msg_src","kind":"source","endpoint":{"kind":"user_input","input":"actor:sender/msg","field_path":[]}},{"id":"post_sink","kind":"sink","endpoint":{"kind":"capability_argument","capability":"post","field_path":[]}}],"edges":[{"id":"msg_stays_off_board","from":"msg_src","to":"post_sink","label":"forbid"}],"restrictions":[]}"#;

    ws.write("app.wodget", unformatted_app);
    ws.write("policy.json", valid_compact_policy);
    ws.write("flow.contract.json", valid_compact_contract);

    let mut server = McpServer::new(McpConfig::new(ws.path())).expect("start dup-json server");

    // Sanity: app.wodget genuinely needs formatting.
    let app_check = call_tool_ok(
        &mut server,
        1,
        "format_source",
        json!({ "files": ["app.wodget"], "write": false }),
    );
    assert_eq!(app_check["files"][0]["changed"], json!(true));

    // 1. Top-level, nested, escaped-key, and object-in-array duplicate keys in BOTH
    //    `policy.json` and `flow.contract.json` MUST be rejected in both preview and write.
    let dup_policy_cases: &[(&str, &str)] = &[
        (
            "policy_top_level_conflict",
            r#"{"schema_version":3,"schema_version":99,"data":{},"capabilities":{},"actors":{"sender":{"reads":[],"uses":["post"]}}}"#,
        ),
        (
            "policy_nested_conflict",
            r#"{"schema_version":3,"data":{"board":{"fields":{"message":"text","message":"number"}}},"capabilities":{"post":{"store":"board","field":"message"}},"actors":{"sender":{"reads":[],"uses":["post"]}}}"#,
        ),
        (
            "policy_escaped_key",
            r#"{"schema_version":3,"data":{"board":{"fields":{"message":"text"}}},"capabilities":{"post":{"store":"board","field":"message"}},"actors":{"sender":{"reads":[],"\u0072eads":["board"],"uses":["post"]}}}"#,
        ),
        (
            "policy_object_in_array",
            r#"{"schema_version":3,"meta":[{"k":1,"k":2}],"data":{"board":{"fields":{"message":"text"}}},"capabilities":{"post":{"store":"board","field":"message"}},"actors":{"sender":{"reads":[],"uses":["post"]}}}"#,
        ),
    ];

    let dup_contract_cases: &[(&str, &str)] = &[
        (
            "contract_top_level_conflict",
            r#"{"schema_version":2,"schema_version":1,"nodes":[],"edges":[],"restrictions":[]}"#,
        ),
        (
            "contract_nested_conflict",
            r#"{"schema_version":2,"nodes":[{"id":"s","kind":"source","endpoint":{"kind":"state_field","kind":"user_input","actor":"sender","state":"msg","field_path":[]}}],"edges":[],"restrictions":[]}"#,
        ),
        (
            "contract_escaped_key",
            r#"{"schema_version":2,"nodes":[{"id":"s","\u0069d":"s2","kind":"source","endpoint":{"kind":"state_field","actor":"sender","state":"msg","field_path":[]}}],"edges":[],"restrictions":[]}"#,
        ),
        (
            "contract_object_in_array",
            r#"{"schema_version":2,"nodes":[],"edges":[{"id":"e1","from":"a","to":"b","label":"forbid","label":"allow"}],"restrictions":[]}"#,
        ),
    ];

    let no_write_hook = WriteFaultHook::Callback(Arc::new(|point, _| {
        panic!("duplicate-key JSON format_source must never stage or write disk: {point:?}");
    }));
    server.set_write_fault_hook(Some(no_write_hook));

    let mut req_id = 10i64;
    for (target_file, cases) in [
        ("policy.json", dup_policy_cases),
        ("flow.contract.json", dup_contract_cases),
    ] {
        // Restore both JSON controls to clean state before testing one target at a time.
        ws.write("policy.json", valid_compact_policy);
        ws.write("flow.contract.json", valid_compact_contract);

        for (label, bad_json) in cases {
            ws.write("app.wodget", unformatted_app);
            ws.write(target_file, bad_json);

            // Preview (write: false) must reject.
            let (prev_code, prev_msg) = call_tool_err(
                &mut server,
                req_id,
                "format_source",
                json!({ "files": [target_file], "write": false }),
            );
            req_id += 1;
            assert_eq!(
                prev_code, "JSON_DUPLICATE_KEY",
                "case `{label}` preview must fail with JSON_DUPLICATE_KEY (msg: {prev_msg})"
            );
            assert!(
                prev_msg.to_ascii_lowercase().contains("duplicate"),
                "case `{label}` preview message should mention duplicate key: {prev_msg}"
            );

            // Single-file write (write: true) must reject without touching disk.
            let (write_code, write_msg) = call_tool_err(
                &mut server,
                req_id,
                "format_source",
                json!({ "files": [target_file], "write": true }),
            );
            req_id += 1;
            assert_eq!(
                write_code, "JSON_DUPLICATE_KEY",
                "case `{label}` write must fail with JSON_DUPLICATE_KEY (msg: {write_msg})"
            );
            assert!(
                write_msg.to_ascii_lowercase().contains("duplicate"),
                "case `{label}` write message should mention duplicate key: {write_msg}"
            );
            assert_eq!(ws.read(target_file), *bad_json);

            // Multi-file batch: valid `.wodget` needing formatting FOLLOWED BY duplicate-key JSON.
            // Must fail BEFORE staging any file -> zero temp files, byte-identical disk contents.
            let (batch_code, batch_msg) = call_tool_err(
                &mut server,
                req_id,
                "format_source",
                json!({ "files": ["app.wodget", target_file], "write": true }),
            );
            req_id += 1;
            assert_eq!(
                batch_code, "JSON_DUPLICATE_KEY",
                "case `{label}` batch write must fail with JSON_DUPLICATE_KEY (msg: {batch_msg})"
            );
            assert!(
                batch_msg.to_ascii_lowercase().contains("duplicate"),
                "case `{label}` batch message should mention duplicate key: {batch_msg}"
            );
            assert_eq!(
                ws.read("app.wodget"),
                unformatted_app,
                "case `{label}`: app.wodget must remain byte-identical after rejected batch"
            );
            assert_eq!(
                ws.read(target_file),
                *bad_json,
                "case `{label}`: {target_file} must remain byte-identical after rejected batch"
            );
            assert_no_temp_files(ws.path());

            // Subsequent `diagnose` in the same session still reports the original duplicate error.
            let diag = call_tool_ok(&mut server, req_id, "diagnose", json!({}));
            req_id += 1;
            assert_eq!(diag["valid"], json!(false));
            let has_dup_diag = diag["diagnostics"].as_array().unwrap().iter().any(|d| {
                d["file"] == target_file
                    && d["message"]
                        .as_str()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains("duplicate")
            });
            assert!(
                has_dup_diag,
                "case `{label}`: subsequent diagnose must still report duplicate key on `{target_file}`: {diag}"
            );
        }
    }

    // 2. Format valid `policy.json` and `flow.contract.json` controls TWICE:
    //    verify unchanged semantic values, idempotence, and acceptance by compiler readers.
    server.set_write_fault_hook(None);
    ws.write("app.wodget", unformatted_app);
    ws.write("policy.json", valid_compact_policy);
    ws.write("flow.contract.json", valid_compact_contract);

    let orig_policy_val: Value = serde_json::from_str(valid_compact_policy).unwrap();
    let orig_contract_val: Value = serde_json::from_str(valid_compact_contract).unwrap();

    let fmt1 = call_tool_ok(
        &mut server,
        req_id,
        "format_source",
        json!({ "files": ["policy.json", "flow.contract.json"], "write": true }),
    );
    req_id += 1;
    assert_eq!(fmt1["write"], json!(true));
    assert_eq!(fmt1["written_count"], json!(2));
    assert_eq!(fmt1["files"][0]["changed"], json!(true));
    assert_eq!(fmt1["files"][1]["changed"], json!(true));

    let pol_after_1 = ws.read("policy.json");
    let con_after_1 = ws.read("flow.contract.json");
    assert_eq!(
        serde_json::from_str::<Value>(&pol_after_1).unwrap(),
        orig_policy_val
    );
    assert_eq!(
        serde_json::from_str::<Value>(&con_after_1).unwrap(),
        orig_contract_val
    );

    // Second formatting pass must be completely idempotent (changed == false, written_count == 0).
    let fmt2 = call_tool_ok(
        &mut server,
        req_id,
        "format_source",
        json!({ "files": ["policy.json", "flow.contract.json"], "write": true }),
    );
    req_id += 1;
    assert_eq!(fmt2["write"], json!(true));
    assert_eq!(fmt2["written_count"], json!(0));
    assert_eq!(fmt2["files"][0]["changed"], json!(false));
    assert_eq!(fmt2["files"][1]["changed"], json!(false));
    assert_eq!(ws.read("policy.json"), pol_after_1);
    assert_eq!(ws.read("flow.contract.json"), con_after_1);
    assert_no_temp_files(ws.path());

    // Accepted by the corresponding compiler readers AND live MCP diagnose / flow check.
    wodget::check::Policy::from_json(&pol_after_1)
        .expect("formatted policy.json must be accepted by compiler Policy reader");
    wodget::flow_contract::parse(&con_after_1)
        .expect("formatted flow.contract.json must be accepted by compiler flow_contract reader");
    let diag_ok = call_tool_ok(&mut server, req_id, "diagnose", json!({}));
    req_id += 1;
    assert_eq!(diag_ok["valid"], json!(true), "diagnose failed: {diag_ok}");
    let flow_ok = call_tool_ok(
        &mut server,
        req_id,
        "check_flow_contract",
        json!({ "require_contract": true }),
    );
    assert_eq!(flow_ok["passed"], json!(true));
}

#[test]
fn mcp_discover_snapshot_enforces_exact_workspace_file_limit_and_ignores_non_eligible_files() {
    let ws = TempWorkspace::new("r4-f5-file-limit");
    let limit = wodget::ide::MAX_WORKSPACE_FILES;
    assert_eq!(limit, 1_024);

    let app_src = r#"app "BoundaryApp" {
  import { ModLast } from "./mods/m_last.wodget";
  layout workspace;
  actor main {
    view {
      <ModLast></ModLast>
    }
  }
}
"#;
    let policy_src = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "main": { "reads": [], "uses": [] } }
}"#;
    let contract_src = r#"{
  "schema_version": 2,
  "nodes": [],
  "edges": [],
  "restrictions": []
}"#;

    ws.write("app.wodget", app_src);
    ws.write("policy.json", policy_src);
    ws.write("flow.contract.json", contract_src);
    ws.write(
        "mods/m_last.wodget",
        "module {\n  export component ModLast {\n    view { <span>ok</span> }\n  }\n}\n",
    );

    // Total eligible so far = 4 (`app.wodget`, `mods/m_last.wodget`, `policy.json`, `flow.contract.json`).
    // Add `limit - 4` (= 1,020) nested source modules to hit EXACTLY 1,024 eligible files.
    for idx in 0..(limit - 4) {
        let bucket = idx / 100;
        let rel = format!("mods/b{bucket:02}/m_{idx:04}.wodget");
        ws.write(&rel, "module {}\n");
    }

    // Add ignored files AFTER the 1,024 eligible files (non-source extensions + skipped dirs).
    ws.write("zzz_readme.md", "# notes\n");
    ws.write("zzz_data.txt", "ignored\n");
    ws.write("zzz_other.json", "{\"ignored\": true}\n");
    ws.write("target/ignored.wodget", "module {}\n");
    ws.write("node_modules/ignored.wodget", "module {}\n");

    let cfg = McpConfig::new(ws.path());
    let confined =
        wodget::mcp::workspace::ConfinedWorkspace::open(&cfg).expect("open confined workspace");
    let snap = confined
        .discover_snapshot()
        .expect("exact 1,024 eligible files followed by ignored files must succeed");
    assert_eq!(snap.files().len(), limit);
    assert!(snap.files().contains_key("mods/m_last.wodget"));

    let mut server = McpServer::new(cfg.clone()).expect("start server at exact 1,024 limit");
    let diag_ok = call_tool_ok(&mut server, 1, "diagnose", json!({}));
    assert_eq!(diag_ok["valid"], json!(true), "unexpected diag: {diag_ok}");

    // Adding a 1,025th eligible file MUST reject with `WORKSPACE_FILE_LIMIT` on both
    // `discover_snapshot` and live server refresh (`diagnose`).
    let extra_path = ws.write("mods/z_overflow.wodget", "module {}\n");
    let err_disc = confined
        .discover_snapshot()
        .expect_err("1,025 eligible files must fail discover_snapshot");
    assert_eq!(err_disc.code, "WORKSPACE_FILE_LIMIT");

    let err_new = match McpServer::new(cfg) {
        Ok(_) => panic!("1,025 eligible files must fail McpServer::new"),
        Err(e) => e,
    };
    assert_eq!(err_new.code, "WORKSPACE_FILE_LIMIT");

    let (diag_err_code, _) = call_tool_err(&mut server, 2, "diagnose", json!({}));
    assert_eq!(diag_err_code, "WORKSPACE_FILE_LIMIT");

    // Removing the 1,025th eligible file restores clean operation in the same session.
    fs::remove_file(&extra_path).expect("remove overflow file");
    let diag_recovered = call_tool_ok(&mut server, 3, "diagnose", json!({}));
    assert_eq!(diag_recovered["valid"], json!(true));
}
