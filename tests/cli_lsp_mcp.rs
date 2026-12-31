//! End-to-end subprocess smoke tests for `wodget lsp` and `wodget mcp` CLI entrypoints,
//! plus formatter idempotency verification across `examples/`.

use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

static COUNTER: AtomicUsize = AtomicUsize::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "wodget-cli-lsp-mcp-{label}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp workspace");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const SAMPLE_APP: &str = r#"
app "Hello" {
  layout workspace;
  actor main {
    state count: number = 0;
    action bump() {
      set count = count + 1;
    }
    view {
      <section>
        <h1>Hello</h1>
        <button type="button" on:click={bump()}>Bump</button>
      </section>
    }
  }
}
"#;

const SAMPLE_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": {
    "main": {
      "reads": [],
      "uses": []
    }
  }
}"#;

const SAMPLE_CONTRACT: &str = r#"{
  "schema_version": 2,
  "nodes": [],
  "edges": [],
  "restrictions": []
}"#;

#[test]
fn accessibility_report_cannot_modify_a_managed_output() {
    let dir = TempDir::new("report-paths");
    fs::write(dir.path().join("app.wodget"), SAMPLE_APP).unwrap();
    fs::write(dir.path().join("policy.json"), SAMPLE_POLICY).unwrap();
    let compile = |command: &str, out: &str, report: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_wodget"));
        cmd.current_dir(dir.path())
            .args([command, "app.wodget", "policy.json"]);
        match command {
            "compile-web-static" => {
                cmd.arg("-");
            }
            "providers-compile" => {
                cmd.args(["--target=wasm", "package.json", "approval.json"]);
            }
            _ => {}
        }
        cmd.args([out, "--a11y-report", report]).output().unwrap()
    };
    let publish = |report| {
        let r = compile("compile-web-static", "site", report);
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    };
    publish("reports/site.json");
    let index = dir.path().join("site/index.html");
    let before = fs::read(&index).unwrap();
    for command in [
        "compile",
        "compile-web",
        "compile-web-static",
        "compile-wasm",
        "compile-wasm-embed",
        "providers-compile",
    ] {
        for (out, report) in [
            ("site", "./site/index.html"),
            ("site", "reports/../site/extra.json"),
            ("fresh", "fresh/nested/report.json"),
            ("fresh", "fresh"),
        ] {
            let r = compile(command, out, report);
            assert!(!r.status.success());
            let error = String::from_utf8_lossy(&r.stderr);
            assert!(
                error.contains("outside the bundle"),
                "{command} {report}: {error}"
            );
        }
    }
    assert!(!dir.path().join("fresh").exists());
    assert!(!dir.path().join("site/extra.json").exists());
    assert_eq!(fs::read(&index).unwrap(), before);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("site", dir.path().join("alias")).unwrap();
        let r = compile("compile-web-static", "site", "alias/index.html");
        assert!(String::from_utf8_lossy(&r.stderr).contains("outside the bundle"));
    }
    fs::hard_link(&index, dir.path().join("external.json")).unwrap();
    publish("external.json");
    assert_eq!(fs::read(&index).unwrap(), before);
    let ledger: Value =
        serde_json::from_slice(&fs::read(dir.path().join("external.json")).unwrap()).unwrap();
    assert_eq!(ledger["tier1_static"]["violation_count"], 0);
    publish("reports/site.json");
}

#[test]
fn accessibility_report_tracks_the_entry_graph_and_real_input_ifc() {
    use wodget::mcp::{McpConfig, McpServer};
    let dir = TempDir::new("report-modules");
    let entry = r#"app "Check" { import {Card} from "./input.ifc"; layout workspace; actor main { view { <div><h1>Heading</h1><button tabindex={7}>Entry</button><Card></Card></div> } } }"#;
    // The two buttons deliberately start at the same byte offset.
    let prefix = "module {export component Card {view{";
    let module = format!(
        "{prefix}{}{}",
        " ".repeat(entry.find("<button").unwrap() - prefix.len()),
        r#"<button tabindex={3}>Card</button>}}}"#
    );
    for (name, source) in [
        ("app.wodget", entry),
        ("input.ifc", &module),
        ("policy.json", SAMPLE_POLICY),
    ] {
        fs::write(dir.path().join(name), source).unwrap();
    }
    let mut mcp = McpServer::new(McpConfig::new(dir.path())).unwrap();
    let mut diagnose = |files: Value| {
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"diagnose",
            "arguments":{"files_overlay":files,"strict_css":true,"a11y_report":true,"require_wcag_aa":true}}});
        let reply: Value =
            serde_json::from_str(&mcp.handle_message(&request.to_string()).unwrap()).unwrap();
        reply["result"]["structuredContent"].clone()
    };
    let clean = diagnose(json!({}));
    let unrelated = diagnose(json!({"draft.wodget":"app {"}));
    assert_eq!(
        clean["a11y_report"]["tier1_static"]["violation_count"], 2,
        "{clean}"
    );
    assert_eq!(clean["a11y_report"], unrelated["a11y_report"]);
    let diagnostics = unrelated["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|d| d["file"] == "draft.wodget" && d["code"] == "PARSE")
    );
    for (path, source, digit) in [
        ("app.wodget", entry, "7"),
        ("input.ifc", module.as_str(), "3"),
    ] {
        let diag = diagnostics
            .iter()
            .find(|d| d["file"] == path && d["code"] == "A11Y_POSITIVE_TABINDEX")
            .unwrap();
        let edit = &diag["quick_fixes"][0]["edits"]["edits"][0];
        assert_eq!(edit["file"], path);
        let span = &edit["span"];
        let range = span["start_byte"].as_u64().unwrap() as usize
            ..span["end_byte"].as_u64().unwrap() as usize;
        assert_eq!(&source[range], digit);
        assert_eq!(edit["new_text"], "0");
    }
    let broken = diagnose(json!({"input.ifc":"module {"}));
    assert!(broken.get("a11y_report").is_none());
    for check in ["strict_css", "a11y_report"] {
        assert!(
            broken["checks_skipped"]
                .as_array()
                .unwrap()
                .contains(&json!(check)),
            "{broken}"
        );
    }
}

#[test]
fn accessibility_report_matches_cli_lsp_and_mcp() {
    use wodget::{
        lsp::{LspConfig, LspServer},
        mcp::{McpConfig, McpServer},
    };
    let dir = TempDir::new("accessibility");
    let app = SAMPLE_APP.replace(
        "<button type=",
        "<span>🧭</span><button tabindex={32} type=",
    );
    let file = dir.path().join("app.wodget");
    fs::write(&file, &app).unwrap();
    fs::write(dir.path().join("policy.json"), SAMPLE_POLICY).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_wodget"))
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap()
    };
    let result = run(&[
        "check",
        "app.wodget",
        "policy.json",
        "--require-wcag-aa",
        "--a11y-report=report.json",
    ]);
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success()
            && error.contains("app.wodget:")
            && error.contains("2.4.3")
            && error.contains("Change tabindex"),
        "{error}"
    );
    let ledger: Value =
        serde_json::from_slice(&fs::read(dir.path().join("report.json")).unwrap()).unwrap();
    let finding = &ledger["tier1_static"]["diagnostics"][0];
    assert_eq!(finding["code"], "A11Y_POSITIVE_TABINDEX");
    assert_eq!(finding["source"], "app.wodget");
    let denied = run(&[
        "compile-web-static",
        "app.wodget",
        "policy.json",
        "-",
        "out",
        "--require-wcag-aa",
        "--a11y-report=static.json",
    ]);
    assert!(!denied.status.success());
    assert!(!dir.path().join("out").exists());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(dir.path().join("static.json")).unwrap())
            .unwrap(),
        ledger
    );
    let mut mcp = McpServer::new(McpConfig::new(dir.path())).unwrap();
    let mut tool = |name: &str, args: Value| {
        let raw = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
        let response: Value =
            serde_json::from_str(&mcp.handle_message(&raw.to_string()).unwrap()).unwrap();
        response["result"]["structuredContent"].clone()
    };
    let review = tool(
        "diagnose",
        json!({"require_wcag_aa":true,"a11y_report":true,"include_warnings":false}),
    );
    assert_eq!(review["a11y_report"], ledger);
    assert_eq!(review["valid"], false);
    let diag = &review["diagnostics"][0];
    assert_eq!(diag["quick_fix"], finding["quick_fix"]);
    assert_eq!(diag["wcag_sc"], finding["wcag_sc"]);
    assert_eq!(diag["file"], finding["source"]);
    assert_eq!(diag["span"]["start_line"], finding["line"]);
    assert_eq!(diag["span"]["start_col"], finding["column"]);
    let normal = tool("diagnose", json!({}));
    assert_eq!(normal["valid"], true);
    assert!(normal.get("a11y_report").is_none());
    assert_eq!(
        normal["diagnostics"][0]["diagnostic_id"],
        diag["diagnostic_id"]
    );
    let preview = tool(
        "apply_quick_fix",
        json!({"diagnostic_id":diag["diagnostic_id"],"fix_index":0,"dry_run":true}),
    );
    assert!(preview.to_string().contains("tabindex={0}"), "{preview}");
    assert_eq!(fs::read_to_string(&file).unwrap(), app);

    let mut lsp = LspServer::new(LspConfig {
        workspace: Some(dir.path().to_owned()),
    })
    .unwrap();
    let uri = path_to_file_uri(&fs::canonicalize(&file).unwrap());
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}),
        json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"wodget/accessibilityReport","params":{"requireWcagAa":true}}),
        json!({"jsonrpc":"2.0","id":3,"method":"wodget/accessibilityReport","params":{"requireWcagAa":"yes"}}),
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"languageId":"wodget","text":app}}}),
        json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":2},"contentChanges":[{"range":{"start":{"line":999,"character":0},"end":{"line":999,"character":0}},"text":"x"}]}}),
        json!({"jsonrpc":"2.0","id":4,"method":"wodget/accessibilityReport","params":{}}),
        json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":3},"contentChanges":[{"text":SAMPLE_APP}]}}),
        json!({"jsonrpc":"2.0","id":5,"method":"wodget/accessibilityReport","params":{}}),
        json!({"jsonrpc":"2.0","id":6,"method":"shutdown","params":null}),
        json!({"jsonrpc":"2.0","method":"exit"}),
    ];
    let wire: String = requests.iter().map(lsp_frame).collect();
    let mut out = Vec::new();
    lsp.serve(std::io::Cursor::new(wire), &mut out).unwrap();
    let mut reader = BufReader::new(out.as_slice());
    let mut published = false;
    let mut received_report = false;
    let mut rejected_stale = false;
    loop {
        let message = read_lsp_frame(&mut reader);
        if !published && message["method"] == "textDocument/publishDiagnostics" {
            let item = &message["params"]["diagnostics"][0];
            assert_eq!(item["data"]["quick_fix"], finding["quick_fix"]);
            assert_eq!(item["range"]["start"], diag["span"]["utf16_start"]);
            published = true;
        }
        if message["id"] == 2 {
            assert!(published);
            received_report = true;
            assert_eq!(message["result"]["a11y_report"], ledger);
            assert_eq!(message["result"]["diagnostics"][0], *diag);
        }
        if message["id"] == 3 {
            assert!(received_report);
            assert_eq!(message["error"]["code"], -32602);
        }
        if message["id"] == 4 {
            assert_eq!(message["error"]["code"], wodget::lsp::rpc::REQUEST_FAILED);
            rejected_stale = true;
        }
        if message["id"] == 5 {
            assert!(rejected_stale);
            assert_eq!(
                message["result"]["a11y_report"]["tier1_static"]["violation_count"], 0,
                "{message}"
            );
            break;
        }
    }
    let fixed = app.replace(
        "layout workspace;",
        "layout workspace; style { .card { position: fixed; } }",
    );
    let css = tool(
        "diagnose",
        json!({"files_overlay":{"app.wodget":fixed},"strict_css":true}),
    );
    let invalid = fixed.replace("{bump()}", "{unknown_action()}");
    let combined = tool(
        "diagnose",
        json!({"files_overlay":{"app.wodget":invalid},"strict_css":true}),
    );
    let issues = combined["diagnostics"].as_array().unwrap();
    assert!(
        issues
            .iter()
            .any(|d| d["code"] == "STRICT_CSS_POSITION_FIXED"),
        "{combined}"
    );
    assert!(
        issues
            .iter()
            .any(|d| d["severity"] == "error" && d["code"] != "STRICT_CSS_POSITION_FIXED"),
        "{combined}"
    );
    fs::write(&file, &invalid).unwrap();
    let cli = run(&["check", "app.wodget", "policy.json", "--strict-css"]);
    assert!(String::from_utf8_lossy(&cli.stderr).contains("STRICT_CSS_POSITION_FIXED"));
    let summary = tool("compile_summary", json!({"strict_css":true,"target":"web"}));
    assert_eq!(summary["error"]["code"], "STRICT_CSS_POSITION_FIXED");
    fs::write(&file, &app).unwrap();
    assert!(
        css["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "STRICT_CSS_POSITION_FIXED"
                && d["quick_fix"].as_str().unwrap().contains("overlay"))
    );
    for target in ["web", "wasm"] {
        let denied = tool(
            "compile_summary",
            json!({"target":target,"require_wcag_aa":true}),
        );
        assert_eq!(
            denied["error"]["code"], "A11Y_POSITIVE_TABINDEX",
            "{denied}"
        );
    }
    let incomplete = tool(
        "diagnose",
        json!({"a11y_report":true,"files_overlay":{"app.wodget":"app {"}}),
    );
    assert!(incomplete.get("a11y_report").is_none());
    assert!(
        incomplete["checks_skipped"]
            .as_array()
            .unwrap()
            .contains(&json!("a11y_report"))
    );
}

fn lsp_frame(payload: &Value) -> String {
    let body = serde_json::to_string(payload).expect("serialize LSP payload");
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
}

fn read_lsp_frame(reader: &mut BufReader<impl Read>) -> Value {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).expect("read LSP header line");
        assert!(read > 0, "unexpected EOF while reading LSP headers");
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            content_length = Some(value.trim().parse().expect("valid Content-Length"));
        }
    }
    let len = content_length.expect("missing Content-Length header");
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).expect("read LSP body");
    serde_json::from_slice(&buf).expect("parse LSP JSON body")
}

#[test]
fn cli_mcp_subcommand_handles_stdio_session_and_flow_contract_flag() {
    let dir = TempDir::new("mcp");
    fs::write(dir.path().join("app.wodget"), SAMPLE_APP).expect("write app");
    fs::write(dir.path().join("policy.json"), SAMPLE_POLICY).expect("write policy");
    fs::write(dir.path().join("flow.contract.json"), SAMPLE_CONTRACT).expect("write contract");

    let mut child = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .arg("mcp")
        .arg("--workspace")
        .arg(dir.path())
        .arg("--policy=policy.json")
        .arg("--flow-contract=flow.contract.json")
        .arg("--readonly")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn wodget mcp");

    {
        let mut stdin = child.stdin.take().expect("mcp stdin");
        let reqs = [
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }
            }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "diagnose", "arguments": {} }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "query_dom_vocab", "arguments": { "tag": "button", "context": "template" } }
            }),
        ];
        for req in &reqs {
            writeln!(stdin, "{}", serde_json::to_string(req).unwrap()).expect("write request");
        }
        stdin.flush().expect("flush stdin");
    }

    let output = child.wait_with_output().expect("wait wodget mcp");
    assert!(
        output.status.success(),
        "wodget mcp exited with {:?}, stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let responses: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid JSON response"))
        .collect();
    assert_eq!(responses.len(), 4);
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "wodget-mcp");

    let tools = responses[1]["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(
        tools.len(),
        13,
        "browser preview must stay hidden by default"
    );
    assert!(
        !tools
            .iter()
            .any(|t| t["name"] == "verify_synthetic_preview")
    );

    let diag_text = responses[2]["result"]["content"][0]["text"]
        .as_str()
        .expect("diagnose text");
    let diag: Value = serde_json::from_str(diag_text).expect("diagnose JSON");
    assert_eq!(diag["valid"], true, "unexpected diagnostics: {diag}");
    assert_eq!(diag["error_count"], 0);

    let vocab_text = responses[3]["result"]["content"][0]["text"]
        .as_str()
        .expect("vocab text");
    let vocab: Value = serde_json::from_str(vocab_text).expect("vocab JSON");
    assert_eq!(vocab["allowed"], true, "unexpected vocab JSON: {vocab}");
}

#[test]
fn cli_lsp_subcommand_handles_stdio_session() {
    let dir = TempDir::new("lsp");
    let app_path = dir.path().join("app.wodget");
    fs::write(&app_path, SAMPLE_APP).expect("write app");
    fs::write(dir.path().join("policy.json"), SAMPLE_POLICY).expect("write policy");

    let mut child = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .arg("lsp")
        .arg("--workspace")
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn wodget lsp");

    let canonical_root = fs::canonicalize(dir.path()).expect("canonical root");
    let canonical_app = fs::canonicalize(&app_path).expect("canonical app");
    let root_uri = path_to_file_uri(&canonical_root);
    let app_uri = path_to_file_uri(&canonical_app);

    let mut stdin = child.stdin.take().expect("lsp stdin");
    let stdout = child.stdout.take().expect("lsp stdout");
    let mut reader = BufReader::new(stdout);

    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": root_uri, "capabilities": {} }
            }))
            .as_bytes(),
        )
        .expect("write initialize");
    stdin.flush().expect("flush initialize");
    let init_resp = read_lsp_frame(&mut reader);
    assert_eq!(init_resp["id"], 1);
    assert!(init_resp["result"]["capabilities"]["hoverProvider"].is_boolean());

    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "method": "initialized",
                "params": {}
            }))
            .as_bytes(),
        )
        .expect("write initialized");
    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": app_uri,
                        "languageId": "wodget",
                        "version": 1,
                        "text": SAMPLE_APP
                    }
                }
            }))
            .as_bytes(),
        )
        .expect("write didOpen");
    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "shutdown",
                "params": null
            }))
            .as_bytes(),
        )
        .expect("write shutdown");
    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "method": "exit",
                "params": null
            }))
            .as_bytes(),
        )
        .expect("write exit");
    stdin.flush().expect("flush shutdown/exit");
    drop(stdin);

    let mut saw_publish = false;
    let mut saw_shutdown = false;
    while !saw_shutdown {
        let msg = read_lsp_frame(&mut reader);
        if msg.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics") {
            saw_publish = true;
            assert!(
                msg["params"]["diagnostics"]
                    .as_array()
                    .is_some_and(Vec::is_empty),
                "unexpected LSP diagnostics: {}",
                msg["params"]["diagnostics"]
            );
        }
        if msg.get("id") == Some(&json!(2)) {
            saw_shutdown = true;
        }
    }
    assert!(saw_publish, "expected publishDiagnostics notification");

    let status = child.wait().expect("wait wodget lsp");
    assert!(status.success(), "wodget lsp exited with {:?}", status);
}

#[test]
fn cli_mcp_wire_diagnostic_id_refresh_and_missing_policy() {
    let dir = TempDir::new("mcp-wire");
    let app_path = dir.path().join("app.wodget");
    let app_two_caps = r#"app "Wire" {
  layout workspace;
  data board {
    a: text = "";
    b: text = "";
  }
  capability write_a writes board.a;
  capability write_b writes board.b;
  actor first {
    action go() {
      invoke write_a("x");
    }
    view { <section><button on:click={go()}>A</button></section> }
  }
  actor second {
    action go() {
      invoke write_b("y");
    }
    view { <section><button on:click={go()}>B</button></section> }
  }
}
"#;
    let policy_valid = r#"{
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
    fs::write(&app_path, app_two_caps).expect("write app");

    let mut child = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .arg("mcp")
        .arg("--workspace")
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn wodget mcp");

    let mut stdin = child.stdin.take().expect("mcp stdin");
    let stdout = child.stdout.take().expect("mcp stdout");
    let mut reader = BufReader::new(stdout);

    let send_recv = |stdin: &mut std::process::ChildStdin,
                     reader: &mut BufReader<std::process::ChildStdout>,
                     req: &Value|
     -> Value {
        writeln!(stdin, "{}", serde_json::to_string(req).unwrap()).expect("write mcp req");
        stdin.flush().expect("flush mcp req");
        let mut line = String::new();
        reader.read_line(&mut line).expect("read mcp resp");
        serde_json::from_str(line.trim()).expect("parse mcp resp")
    };

    let init = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "cli-test", "version": "1" } }
        }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "wodget-mcp");

    // 1. Without policy.json: valid must be false, semantic_checks_run false, POLICY_MISSING reported.
    let diag1_resp = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "diagnose", "arguments": {} }
        }),
    );
    let diag1: Value =
        serde_json::from_str(diag1_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(diag1["valid"], false);
    assert_eq!(diag1["semantic_checks_run"], false);
    assert!(
        diag1["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "POLICY_MISSING")
    );

    // 2. Write policy.json externally + perform a same-length edit on app.wodget in the same running session.
    fs::write(dir.path().join("policy.json"), policy_valid).expect("write policy");
    let edited_same_len = app_two_caps.replace("\"x\"", "\"z\"");
    assert_eq!(edited_same_len.len(), app_two_caps.len());
    fs::write(&app_path, &edited_same_len).expect("write same-len edit");

    let diag2_resp = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "diagnose", "arguments": {} }
        }),
    );
    let diag2: Value =
        serde_json::from_str(diag2_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(diag2["semantic_checks_run"], true);
    let cap_diags: Vec<&Value> = diag2["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| !d["quick_fixes"].as_array().unwrap().is_empty())
        .collect();
    assert_eq!(
        cap_diags.len(),
        2,
        "expected 2 missing-uses diagnostics: {diag2}"
    );
    let second_id = cap_diags[1]["diagnostic_id"]
        .as_str()
        .expect("diagnostic_id")
        .to_owned();
    assert!(second_id.starts_with("diag_"));
    let second_code = cap_diags[1]["code"].as_str().unwrap().to_owned();

    // 3. Omitting diagnostic_id with 2 matching diagnostics must fail as ambiguous.
    let ambig = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "apply_quick_fix",
                "arguments": {
                    "file": "app.wodget",
                    "diagnostic_code": second_code,
                    "fix_index": 0,
                    "dry_run": true
                }
            }
        }),
    );
    assert_eq!(ambig["result"]["isError"], true);
    assert!(
        ambig["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("AMBIGUOUS_DIAGNOSTIC")
    );

    // 4. Targeting the second diagnostic by diagnostic_id persists ONLY the second fix on disk.
    let applied = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "apply_quick_fix",
                "arguments": {
                    "diagnostic_id": second_id,
                    "fix_index": 0,
                    "dry_run": false
                }
            }
        }),
    );
    assert_ne!(
        applied["result"]["isError"], true,
        "apply failed: {applied}"
    );
    let disk_after = fs::read_to_string(&app_path).expect("read updated app");
    assert!(disk_after.contains("uses write_b;"));
    assert!(!disk_after.contains("uses write_a;"));
    assert!(
        disk_after.contains("\"z\""),
        "same-length external edit must be preserved"
    );

    drop(stdin);
    let status = child.wait().expect("wait wodget mcp");
    assert!(status.success(), "wodget mcp exited with {:?}", status);
}

#[test]
fn cli_lsp_wire_missing_policy_and_desync_recovery() {
    let dir = TempDir::new("lsp-wire");
    let app_path = dir.path().join("app.wodget");
    fs::write(&app_path, SAMPLE_APP).expect("write app");

    let mut child = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .arg("lsp")
        .arg("--workspace")
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn wodget lsp");

    let canonical_root = fs::canonicalize(dir.path()).expect("canonical root");
    let canonical_app = fs::canonicalize(&app_path).expect("canonical app");
    let root_uri = path_to_file_uri(&canonical_root);
    let app_uri = path_to_file_uri(&canonical_app);

    let mut stdin = child.stdin.take().expect("lsp stdin");
    let stdout = child.stdout.take().expect("lsp stdout");
    let mut reader = BufReader::new(stdout);

    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": root_uri, "capabilities": {} }
            }))
            .as_bytes(),
        )
        .expect("write init");
    stdin.flush().expect("flush init");
    let _ = read_lsp_frame(&mut reader);

    stdin
        .write_all(
            lsp_frame(&json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }))
                .as_bytes(),
        )
        .expect("write initialized");
    // Open app without policy -> expects POLICY_MISSING.
    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": app_uri,
                        "languageId": "wodget",
                        "version": 1,
                        "text": SAMPLE_APP
                    }
                }
            }))
            .as_bytes(),
        )
        .expect("write didOpen");
    // Invalid out-of-bounds ranged edit -> triggers window/showMessage & desync state.
    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 2 },
                    "contentChanges": [{
                        "range": { "start": { "line": 999, "character": 0 }, "end": { "line": 999, "character": 1 } },
                        "text": "x"
                    }]
                }
            }))
            .as_bytes(),
        )
        .expect("write invalid ranged didChange");
    // Full-text recovery restores sync cleanly.
    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 3 },
                    "contentChanges": [{ "text": SAMPLE_APP }]
                }
            }))
            .as_bytes(),
        )
        .expect("write full-text recovery");
    stdin
        .write_all(
            lsp_frame(&json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }))
                .as_bytes(),
        )
        .expect("write shutdown");
    stdin
        .write_all(
            lsp_frame(&json!({ "jsonrpc": "2.0", "method": "exit", "params": null })).as_bytes(),
        )
        .expect("write exit");
    stdin.flush().expect("flush lsp");
    drop(stdin);

    let mut saw_policy_missing = false;
    let mut saw_show_message = false;
    let mut saw_shutdown = false;
    while !saw_shutdown {
        let msg = read_lsp_frame(&mut reader);
        match msg.get("method").and_then(Value::as_str) {
            Some("textDocument/publishDiagnostics") => {
                if msg["params"]["diagnostics"]
                    .as_array()
                    .is_some_and(|ds| ds.iter().any(|d| d["code"] == "POLICY_MISSING"))
                {
                    saw_policy_missing = true;
                }
            }
            Some("window/showMessage") => {
                saw_show_message = true;
            }
            _ => {}
        }
        if msg.get("id") == Some(&json!(2)) {
            saw_shutdown = true;
        }
    }
    assert!(saw_policy_missing, "expected POLICY_MISSING without policy");
    assert!(
        saw_show_message,
        "expected visible window/showMessage on rejected didChange"
    );

    let status = child.wait().expect("wait wodget lsp");
    assert!(status.success(), "wodget lsp exited with {:?}", status);
}

#[test]
fn cli_mcp_wire_incomplete_selectors_rejected_before_write() {
    let dir = TempDir::new("mcp-selector");
    let app_path = dir.path().join("app.wodget");
    let app_single_fix = r#"app "SingleFix" {
  layout workspace;
  data board { msg: text = ""; }
  capability post writes board.msg;
  actor main {
    action send() {
      invoke post("hi");
    }
    view { <section><button on:click={send()}>Send</button></section> }
  }
}
"#;
    let policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "msg": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "msg" } },
  "actors": { "main": { "reads": [], "uses": ["post"] } }
}"#;
    fs::write(&app_path, app_single_fix).expect("write app");
    fs::write(dir.path().join("policy.json"), policy).expect("write policy");

    let mut child = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .arg("mcp")
        .arg("--workspace")
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn wodget mcp");

    let mut stdin = child.stdin.take().expect("mcp stdin");
    let stdout = child.stdout.take().expect("mcp stdout");
    let mut reader = BufReader::new(stdout);

    let send_recv = |stdin: &mut std::process::ChildStdin,
                     reader: &mut BufReader<std::process::ChildStdout>,
                     req: &Value|
     -> Value {
        writeln!(stdin, "{}", serde_json::to_string(req).unwrap()).expect("write mcp req");
        stdin.flush().expect("flush mcp req");
        let mut line = String::new();
        reader.read_line(&mut line).expect("read mcp resp");
        serde_json::from_str(line.trim()).expect("parse mcp resp")
    };

    let _ = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "r3", "version": "1" } }
        }),
    );

    let diag_resp = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "diagnose", "arguments": {} }
        }),
    );
    let diag: Value =
        serde_json::from_str(diag_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let fixable: Vec<&Value> = diag["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| !d["quick_fixes"].as_array().unwrap().is_empty())
        .collect();
    assert_eq!(fixable.len(), 1, "expected 1 fixable diagnostic: {diag}");
    let diag_id = fixable[0]["diagnostic_id"].as_str().unwrap().to_owned();
    let diag_code = fixable[0]["code"].as_str().unwrap().to_owned();

    let incomplete_cases = [
        json!({ "fix_index": 0, "dry_run": true }),
        json!({ "file": "app.wodget", "fix_index": 0, "dry_run": false }),
        json!({ "diagnostic_code": diag_code, "fix_index": 0, "dry_run": false }),
        json!({ "diagnostic_id": "", "fix_index": 0, "dry_run": false }),
    ];
    for (idx, args) in incomplete_cases.iter().enumerate() {
        let resp = send_recv(
            &mut stdin,
            &mut reader,
            &json!({
                "jsonrpc": "2.0",
                "id": 10 + idx,
                "method": "tools/call",
                "params": { "name": "apply_quick_fix", "arguments": args }
            }),
        );
        assert_eq!(
            resp["result"]["isError"], true,
            "incomplete selector must fail: {args} -> {resp}"
        );
        assert!(
            resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("INVALID_SELECTOR"),
            "expected INVALID_SELECTOR for {args}: {resp}"
        );
        assert_eq!(
            fs::read_to_string(&app_path).unwrap(),
            app_single_fix,
            "rejected incomplete selector must not modify disk"
        );
    }

    // Valid diagnostic_id persists cleanly.
    let ok = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "apply_quick_fix",
                "arguments": { "diagnostic_id": diag_id, "fix_index": 0, "dry_run": false }
            }
        }),
    );
    assert_ne!(ok["result"]["isError"], true, "valid selector failed: {ok}");
    assert!(
        fs::read_to_string(&app_path)
            .unwrap()
            .contains("uses post;")
    );

    drop(stdin);
    let status = child.wait().expect("wait wodget mcp");
    assert!(status.success(), "wodget mcp exited with {:?}", status);
}

#[test]
fn cli_lsp_wire_desynced_document_blocks_stale_edits_until_recovery() {
    let dir = TempDir::new("lsp-desync-edits");
    let app_path = dir.path().join("app.wodget");
    let unformatted_app = "app \"Desync\" {\nlayout workspace;\nactor main {\nstate count: number = 0;\naction bump() { set count = count + 1; }\nview { <section><button on:click={bump()}>Bump</button></section> }\n}\n}\n";
    fs::write(&app_path, unformatted_app).expect("write app");
    fs::write(dir.path().join("policy.json"), SAMPLE_POLICY).expect("write policy");

    let mut child = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .arg("lsp")
        .arg("--workspace")
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn wodget lsp");

    let canonical_root = fs::canonicalize(dir.path()).expect("canonical root");
    let canonical_app = fs::canonicalize(&app_path).expect("canonical app");
    let root_uri = path_to_file_uri(&canonical_root);
    let app_uri = path_to_file_uri(&canonical_app);

    let mut stdin = child.stdin.take().expect("lsp stdin");
    let stdout = child.stdout.take().expect("lsp stdout");
    let mut reader = BufReader::new(stdout);

    let read_response_id =
        |reader: &mut BufReader<std::process::ChildStdout>, target_id: i64| -> Value {
            loop {
                let msg = read_lsp_frame(reader);
                if msg.get("id") == Some(&json!(target_id)) {
                    return msg;
                }
            }
        };

    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": root_uri, "capabilities": {} }
            }))
            .as_bytes(),
        )
        .expect("write init");
    stdin.flush().expect("flush init");
    let _ = read_response_id(&mut reader, 1);

    stdin
        .write_all(
            lsp_frame(&json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }))
                .as_bytes(),
        )
        .expect("write initialized");
    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": app_uri,
                        "languageId": "wodget",
                        "version": 1,
                        "text": unformatted_app
                    }
                }
            }))
            .as_bytes(),
        )
        .expect("write didOpen");
    // Trigger desync with an invalid out-of-bounds ranged change.
    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 2 },
                    "contentChanges": [{
                        "range": { "start": { "line": 500, "character": 0 }, "end": { "line": 500, "character": 1 } },
                        "text": "x"
                    }]
                }
            }))
            .as_bytes(),
        )
        .expect("write bad didChange");

    // Request formatting, prepareRename, rename, and codeAction on the desynced doc -> all must fail with DOCUMENT_DESYNCED.
    let stale_requests = [
        (
            2,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/formatting",
                "params": { "textDocument": { "uri": app_uri }, "options": { "tabSize": 2, "insertSpaces": true } }
            }),
        ),
        (
            3,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/prepareRename",
                "params": { "textDocument": { "uri": app_uri }, "position": { "line": 3, "character": 6 } }
            }),
        ),
        (
            4,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/rename",
                "params": { "textDocument": { "uri": app_uri }, "position": { "line": 3, "character": 6 }, "newName": "total" }
            }),
        ),
        (
            5,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 7, "character": 0 } },
                    "context": { "diagnostics": [] }
                }
            }),
        ),
    ];
    for (id, req) in &stale_requests {
        stdin
            .write_all(lsp_frame(req).as_bytes())
            .expect("write stale req");
        stdin.flush().expect("flush stale req");
        let resp = read_response_id(&mut reader, *id);
        let err_msg = resp["error"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("expected LSP error for stale request {id}, got: {resp}"));
        assert!(
            err_msg.contains("DOCUMENT_DESYNCED"),
            "expected DOCUMENT_DESYNCED for request {id}, got: {err_msg}"
        );
    }

    // Full-text recovery restores sync and formatting now returns canonical edits.
    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 3 },
                    "contentChanges": [{ "text": unformatted_app }]
                }
            }))
            .as_bytes(),
        )
        .expect("write full-text recovery");
    stdin
        .write_all(
            lsp_frame(&json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "textDocument/formatting",
                "params": { "textDocument": { "uri": app_uri }, "options": { "tabSize": 2, "insertSpaces": true } }
            }))
            .as_bytes(),
        )
        .expect("write recovered formatting");
    stdin.flush().expect("flush recovered formatting");
    let fmt_resp = read_response_id(&mut reader, 6);
    assert!(
        fmt_resp.get("error").is_none(),
        "formatting after recovery failed: {fmt_resp}"
    );
    assert!(
        fmt_resp["result"]
            .as_array()
            .is_some_and(|edits| !edits.is_empty()),
        "expected formatting edit after recovery: {fmt_resp}"
    );

    stdin
        .write_all(
            lsp_frame(&json!({ "jsonrpc": "2.0", "id": 7, "method": "shutdown", "params": null }))
                .as_bytes(),
        )
        .expect("write shutdown");
    stdin
        .write_all(
            lsp_frame(&json!({ "jsonrpc": "2.0", "method": "exit", "params": null })).as_bytes(),
        )
        .expect("write exit");
    stdin.flush().expect("flush exit");
    drop(stdin);
    let _ = read_response_id(&mut reader, 7);

    let status = child.wait().expect("wait wodget lsp");
    assert!(status.success(), "wodget lsp exited with {:?}", status);
}

#[test]
fn cli_mcp_wire_explicit_entry_round_trips_diagnostic_id_and_rejects_mismatches() {
    let dir = TempDir::new("mcp-entry-roundtrip");
    let default_path = dir.path().join("app.wodget");
    let secondary_path = dir.path().join("secondary.wodget");
    let default_app = r#"app "DefaultApp" {
  layout workspace;
  data board { msg: text = ""; }
  capability post writes board.msg;
  actor primary {
    uses post;
    action send() { invoke post("default"); }
    view { <section><button on:click={send()}>Default</button></section> }
  }
}
"#;
    let secondary_app = r#"app "SecondaryApp" {
  layout workspace;
  data board { msg: text = ""; }
  capability post writes board.msg;
  actor secondary {
    action send() { invoke post("secondary"); }
    view { <section><button on:click={send()}>Secondary</button></section> }
  }
}
"#;
    let policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "msg": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "msg" } },
  "actors": {
    "primary": { "reads": [], "uses": ["post"] },
    "secondary": { "reads": [], "uses": ["post"] }
  }
}"#;
    fs::write(&default_path, default_app).expect("write default app");
    fs::write(&secondary_path, secondary_app).expect("write secondary app");
    fs::write(dir.path().join("policy.json"), policy).expect("write policy");

    let mut child = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .arg("mcp")
        .arg("--workspace")
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn wodget mcp");

    let mut stdin = child.stdin.take().expect("mcp stdin");
    let stdout = child.stdout.take().expect("mcp stdout");
    let mut reader = BufReader::new(stdout);

    let send_recv = |stdin: &mut std::process::ChildStdin,
                     reader: &mut BufReader<std::process::ChildStdout>,
                     req: &Value|
     -> Value {
        writeln!(stdin, "{}", serde_json::to_string(req).unwrap()).expect("write mcp req");
        stdin.flush().expect("flush mcp req");
        let mut line = String::new();
        reader.read_line(&mut line).expect("read mcp resp");
        serde_json::from_str(line.trim()).expect("parse mcp resp")
    };

    let _ = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "r4", "version": "1" } }
        }),
    );

    // 1. Verify tools/list advertises optional `entry` on apply_quick_fix.
    let list_resp = send_recv(
        &mut stdin,
        &mut reader,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    );
    let apply_tool = list_resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "apply_quick_fix")
        .expect("apply_quick_fix in tools/list");
    assert_eq!(
        apply_tool["inputSchema"]["properties"]["entry"]["type"], "string",
        "apply_quick_fix must advertise optional `entry` string parameter"
    );

    // 2. Diagnose explicit secondary entry.
    let sec_diag_resp = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "diagnose", "arguments": { "entry": "secondary.wodget" } }
        }),
    );
    let sec_diag: Value = serde_json::from_str(
        sec_diag_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let fixable: Vec<&Value> = sec_diag["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| !d["quick_fixes"].as_array().unwrap().is_empty())
        .collect();
    assert_eq!(
        fixable.len(),
        1,
        "expected 1 fixable diagnostic on secondary: {sec_diag}"
    );
    let sec_id = fixable[0]["diagnostic_id"].as_str().unwrap().to_owned();

    // 3. Omitted entry or wrong entry rejects with STALE_DIAGNOSTIC before writing.
    for (id, args) in [
        (
            4,
            json!({ "diagnostic_id": sec_id, "fix_index": 0, "dry_run": false }),
        ),
        (
            5,
            json!({ "entry": "app.wodget", "diagnostic_id": sec_id, "fix_index": 0, "dry_run": false }),
        ),
    ] {
        let rej = send_recv(
            &mut stdin,
            &mut reader,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": "apply_quick_fix", "arguments": args }
            }),
        );
        assert_eq!(rej["result"]["isError"], true, "expected error: {rej}");
        assert!(
            rej["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("STALE_DIAGNOSTIC"),
            "expected STALE_DIAGNOSTIC: {rej}"
        );
        assert_eq!(fs::read_to_string(&secondary_path).unwrap(), secondary_app);
        assert_eq!(fs::read_to_string(&default_path).unwrap(), default_app);
    }

    // 4. Preview then apply with matching explicit entry; preview and disk bytes must agree.
    let preview_resp = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "apply_quick_fix",
                "arguments": { "entry": "secondary.wodget", "diagnostic_id": sec_id, "fix_index": 0, "dry_run": true }
            }
        }),
    );
    let preview: Value = serde_json::from_str(
        preview_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let expected_secondary = preview["updated_files"]["secondary.wodget"]
        .as_str()
        .expect("preview updated secondary")
        .to_owned();
    assert_eq!(
        fs::read_to_string(&secondary_path).unwrap(),
        secondary_app,
        "dry_run must not modify disk"
    );

    let write_resp = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "apply_quick_fix",
                "arguments": { "entry": "secondary.wodget", "diagnostic_id": sec_id, "fix_index": 0, "dry_run": false }
            }
        }),
    );
    assert_ne!(
        write_resp["result"]["isError"], true,
        "write failed: {write_resp}"
    );
    let write_val: Value =
        serde_json::from_str(write_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(write_val["diagnose"]["valid"], true);
    assert_eq!(
        fs::read_to_string(&secondary_path).unwrap(),
        expected_secondary
    );
    assert_eq!(fs::read_to_string(&default_path).unwrap(), default_app);

    // 5. Subsequent ordinary request without entry still targets default app.wodget.
    let summary_resp = send_recv(
        &mut stdin,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": { "name": "workspace_summary", "arguments": {} }
        }),
    );
    let summary: Value = serde_json::from_str(
        summary_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(summary["entry"], "app.wodget");

    drop(stdin);
    let status = child.wait().expect("wait wodget mcp");
    assert!(status.success(), "wodget lsp/mcp exited with {:?}", status);
}

#[test]
fn formatter_is_idempotent_across_all_valid_examples() {
    let examples_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut files = Vec::new();
    collect_wodget_files(&examples_root, &mut files);
    assert!(
        files.len() >= 20,
        "expected at least 20 example files, found {}",
        files.len()
    );

    let mut checked = 0usize;
    for path in files {
        let source = fs::read_to_string(&path).expect("read example source");
        let (_, parse_diags) = wodget::language::parser::parse_unit_recovering(&source);
        if !parse_diags.is_empty() {
            // Skip intentionally syntax-invalid negative example fixtures, if any.
            continue;
        }
        let first = wodget::language::formatter::format(&source)
            .unwrap_or_else(|e| panic!("first format failed for {}: {e}", path.display()));
        let second = wodget::language::formatter::format(&first)
            .unwrap_or_else(|e| panic!("second format failed for {}: {e}", path.display()));
        assert_eq!(
            first,
            second,
            "formatter not idempotent for {}",
            path.display()
        );
        checked += 1;
    }
    assert!(
        checked >= 20,
        "expected >= 20 formatted examples, got {checked}"
    );
}

fn collect_wodget_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .expect("read examples dir")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_wodget_files(&path, out);
        } else if matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("wodget" | "ifc")
        ) {
            out.push(path);
        }
    }
}

fn path_to_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let stripped = raw.strip_prefix("//?/").unwrap_or(&raw);
    if stripped.starts_with('/') {
        format!("file://{stripped}")
    } else {
        format!("file:///{stripped}")
    }
}
