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
