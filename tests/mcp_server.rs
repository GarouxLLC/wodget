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
    sync::atomic::{AtomicU64, Ordering},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use wodget::mcp::{
    McpConfig, McpServer, parse_cli_args,
    rpc::{
        ERR_INTERNAL, ERR_INVALID_REQUEST, ERR_METHOD_NOT_FOUND, ERR_RESOURCE_NOT_FOUND,
        MAX_RPC_FRAME_BYTES,
    },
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
