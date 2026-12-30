//! End-to-end stdio JSON-RPC 2.0 protocol integration tests for `wodget lsp`.

use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Once,
        atomic::{AtomicUsize, Ordering},
    },
};
use wodget::{
    backends::web::profile::Profile,
    check::Policy,
    flow_contract::{self, Endpoint, Segment},
    ide::{MAX_OVERLAY_BYTES, MAX_WORKSPACE_FILES, SEMANTIC_TOKEN_TYPES},
    language::{
        modules,
        source::{SourceFile, Utf16Position},
    },
    limits::{CompilerLimits, source_file_bytes},
    lsp::{
        LspConfig, LspServer, parse_cli_args,
        rpc::{
            FrameError, INVALID_PARAMS, INVALID_REQUEST, MAX_FRAME_BYTES, METHOD_NOT_FOUND,
            PARSE_ERROR, REQUEST_FAILED, SERVER_NOT_INITIALIZED, read_frame,
        },
        workspace::{LspWorkspace, posix_path_to_file_uri},
    },
};

static COUNTER: AtomicUsize = AtomicUsize::new(0);
static TEST_OUTPUT_INIT: Once = Once::new();

struct TempWorkspace {
    root: PathBuf,
}

impl TempWorkspace {
    fn new(name: &str) -> Self {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-output");
        TEST_OUTPUT_INIT.call_once(|| {
            let _ = fs::create_dir_all(&base);
        });
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = base.join(format!("lsp-{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut last_err = None;
        for _ in 0..5 {
            match fs::create_dir_all(&root) {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(err) => {
                    last_err = Some(err);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
        if let Some(err) = last_err {
            panic!("create temp workspace `{}`: {err}", root.display());
        }
        let canonical = fs::canonicalize(&root).expect("canonicalize temp workspace");
        Self { root: canonical }
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, content).expect("write workspace file");
    }

    fn uri(&self, rel: &str) -> String {
        let path = self.root.join(rel);
        path_to_uri(&path)
    }

    fn root_uri(&self) -> String {
        path_to_uri(&self.root)
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn path_to_uri(path: &Path) -> String {
    let raw = path.to_str().expect("UTF-8 path");
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(raw).replace('\\', "/");
    posix_path_to_file_uri(&stripped)
}

fn encode_frame(msg: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(msg).expect("serialize JSON-RPC message");
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(&body);
    out
}

fn decode_all_frames(bytes: &[u8]) -> Vec<Value> {
    let mut cursor = Cursor::new(bytes);
    let mut messages = Vec::new();
    loop {
        match read_frame(&mut cursor) {
            Ok(body) => {
                let value: Value = serde_json::from_slice(&body).expect("parse JSON-RPC frame");
                messages.push(value);
            }
            Err(FrameError::Eof) => break,
            Err(err) => panic!("unexpected frame error decoding server output: {err}"),
        }
    }
    messages
}

fn run_session(server: &mut LspServer, requests: &[Value]) -> Vec<Value> {
    let mut wire = Vec::new();
    for msg in requests {
        wire.extend_from_slice(&encode_frame(msg));
    }
    let mut out = Vec::new();
    server
        .serve(Cursor::new(wire), &mut out)
        .expect("LSP serve loop");
    decode_all_frames(&out)
}

fn response_by_id(messages: &[Value], id: i64) -> &Value {
    messages
        .iter()
        .find(|m| m.get("id").and_then(Value::as_i64) == Some(id))
        .unwrap_or_else(|| panic!("missing response for id {id} in {messages:#?}"))
}

fn multi_file_app() -> &'static str {
    r#"app "Hello, Wodget" {
  import { Badge } from "./ui/badge.wodget";
  layout workspace;
  style {
    .hello {
      --accent: #112233;
      color: var(--accent);
    }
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
    view {
      <section class="hello">
        <Badge text={greeting}></Badge>
        <input id="name" input="name" bind:value={name} aria-label="Name">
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

fn badge_module() -> &'static str {
    r#"module {
  export component Badge {
    prop text: text;
    view {
      <span class="badge">{text}</span>
    }
  }
}
"#
}

fn multi_file_policy() -> &'static str {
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

fn multi_file_contract() -> &'static str {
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

fn find_utf16_pos(text: &str, needle: &str) -> (u32, u32) {
    let idx = text
        .find(needle)
        .unwrap_or_else(|| panic!("needle `{needle}` not found in source"));
    let sf = wodget::language::source::SourceFile::new("test.wodget".into(), text);
    let pos = sf.utf16_position(idx).expect("utf16 position");
    (pos.line, pos.character)
}

#[test]
fn cli_flag_parsing_accepts_workspace_forms_and_rejects_unknown_flags() {
    assert_eq!(parse_cli_args(&[]).unwrap(), LspConfig { workspace: None });
    assert_eq!(
        parse_cli_args(&["--workspace".into(), "/tmp/demo".into()]).unwrap(),
        LspConfig {
            workspace: Some(PathBuf::from("/tmp/demo"))
        }
    );
    assert_eq!(
        parse_cli_args(&["--workspace=/tmp/demo".into()]).unwrap(),
        LspConfig {
            workspace: Some(PathBuf::from("/tmp/demo"))
        }
    );
    assert!(parse_cli_args(&["--unknown".into()]).is_err());
    assert!(parse_cli_args(&["--workspace".into()]).is_err());
    assert!(parse_cli_args(&["--workspace=".into()]).is_err());
    assert!(parse_cli_args(&["--workspace=a".into(), "--workspace=b".into()]).is_err());
}

#[test]
fn lifecycle_advertises_all_ten_capabilities_and_enforces_state_transitions() {
    let ws = TempWorkspace::new("lifecycle");
    ws.write("app.wodget", multi_file_app());
    ws.write("ui/badge.wodget", badge_module());
    ws.write("policy.json", multi_file_policy());

    // Omit CLI --workspace to verify fallback to `initialize.rootUri`.
    let mut server = LspServer::new(LspConfig { workspace: None }).unwrap();
    let messages = run_session(
        &mut server,
        &[
            // Before initialize -> SERVER_NOT_INITIALIZED
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "workspace/symbol",
                "params": { "query": "" }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "initialize",
                "params": {
                    "processId": null,
                    "rootUri": ws.root_uri(),
                    "capabilities": {}
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "initialized",
                "params": {}
            }),
            // Unknown request -> METHOD_NOT_FOUND
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "wodget/nonexistent",
                "params": {}
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "shutdown",
                "params": null
            }),
            // Request after shutdown -> INVALID_REQUEST
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "workspace/symbol",
                "params": { "query": "" }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "exit",
                "params": null
            }),
        ],
    );

    assert!(server.exited_cleanly());

    let pre_init = response_by_id(&messages, 1);
    assert_eq!(pre_init["error"]["code"], SERVER_NOT_INITIALIZED);

    let init = response_by_id(&messages, 2);
    let caps = &init["result"]["capabilities"];
    assert_eq!(caps["positionEncoding"], "utf-16");
    assert_eq!(caps["textDocumentSync"]["openClose"], true);
    assert_eq!(caps["textDocumentSync"]["change"], 2);
    assert_eq!(caps["hoverProvider"], true);
    assert_eq!(caps["definitionProvider"], true);
    assert_eq!(caps["referencesProvider"], true);
    assert_eq!(caps["renameProvider"]["prepareProvider"], true);
    assert!(caps["completionProvider"]["triggerCharacters"].is_array());
    assert!(caps["codeActionProvider"]["codeActionKinds"].is_array());
    assert_eq!(caps["documentSymbolProvider"], true);
    assert_eq!(caps["workspaceSymbolProvider"], true);
    assert_eq!(caps["documentFormattingProvider"], true);
    assert_eq!(caps["semanticTokensProvider"]["full"], true);
    let advertised_types: Vec<&str> = caps["semanticTokensProvider"]["legend"]["tokenTypes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(advertised_types, SEMANTIC_TOKEN_TYPES);

    assert_eq!(
        response_by_id(&messages, 3)["error"]["code"],
        METHOD_NOT_FOUND
    );
    assert_eq!(response_by_id(&messages, 4)["result"], Value::Null);
    assert_eq!(
        response_by_id(&messages, 5)["error"]["code"],
        INVALID_REQUEST
    );
}

#[test]
fn incremental_utf16_edits_publish_multi_error_diagnostics_and_clear_on_fix() {
    let ws = TempWorkspace::new("diagnostics");
    ws.write("policy.json", multi_file_policy());
    let app_uri = ws.uri("app.wodget");

    // Multi-error broken app with surrogate-pair emoji `😀` on the state line.
    let broken = r#"app "Broken 😀" {
  layout workspace;
  data board {
    message: text = "";
  }
  capability post writes board.message;
  actor greeter {
    state label: text = "a😀b";
    action share() {
      invoke post(unknown_var);
    }
    view {
      <script>alert(1)</script>
    }
  }
  actor reader {
    reads board;
    view {
      <p>{board.message}</p>
    }
  }
}
"#;

    // Clean fixed version for full-document didChange.
    let fixed = r#"app "Fixed 😀" {
  layout workspace;
  data board {
    message: text = "";
  }
  capability post writes board.message;
  actor greeter {
    uses post;
    state label: text = "a😀Z";
    action share() {
      invoke post(label);
    }
    view {
      <section>
        <p>{label}</p>
        <button on:click={share()}>Post</button>
      </section>
    }
  }
  actor reader {
    reads board;
    view {
      <p>{board.message}</p>
    }
  }
}
"#;

    // Compute exact UTF-16 position of `b` right after `😀` in `state label: text = "a😀b";`
    let (emoji_line, b_char) = find_utf16_pos(broken, "b\";");

    let mut server = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let messages = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            // 1. didOpen broken document -> multiple diagnostics published
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": app_uri,
                        "languageId": "wodget",
                        "version": 1,
                        "text": broken
                    }
                }
            }),
            // 2. Incremental ranged UTF-16 edit after surrogate pair `😀` (`b` -> `Z`)
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 2 },
                    "contentChanges": [{
                        "range": {
                            "start": { "line": emoji_line, "character": b_char },
                            "end": { "line": emoji_line, "character": b_char + 1 }
                        },
                        "text": "Z"
                    }]
                }
            }),
            // 3. Full-document replacement fixing all errors -> clears diagnostics
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 3 },
                    "contentChanges": [{ "text": fixed }]
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );

    let diag_notifs: Vec<&Value> = messages
        .iter()
        .filter(|m| {
            m.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
                && m["params"]["uri"].as_str() == Some(app_uri.as_str())
        })
        .collect();

    assert!(
        diag_notifs.len() >= 3,
        "expected publishDiagnostics after didOpen and both didChanges, got {diag_notifs:#?}"
    );

    // After didOpen: multiple independent diagnostics reported with valid UTF-16 ranges.
    let first_diags = diag_notifs[0]["params"]["diagnostics"].as_array().unwrap();
    assert!(
        first_diags.len() >= 2,
        "expected multi-error diagnostics in one pass, got {first_diags:#?}"
    );
    for d in first_diags {
        assert_eq!(d["source"], "wodget");
        assert!(d["range"]["start"]["line"].is_u64());
        assert!(d["range"]["start"]["character"].is_u64());
    }

    // After fixing all errors: last publishDiagnostics clears stale errors with `[]`.
    let last_diags = diag_notifs.last().unwrap()["params"]["diagnostics"]
        .as_array()
        .unwrap();
    assert!(
        last_diags.is_empty(),
        "expected diagnostics to clear after fix, got {last_diags:#?}"
    );
}

#[test]
fn hover_cross_module_definition_references_and_safe_rename() {
    let ws = TempWorkspace::new("navigation");
    let app_src = multi_file_app();
    ws.write("app.wodget", app_src);
    ws.write("ui/badge.wodget", badge_module());
    ws.write("policy.json", multi_file_policy());
    ws.write("flow.contract.json", multi_file_contract());

    let app_uri = ws.uri("app.wodget");
    let badge_uri = ws.uri("ui/badge.wodget");

    let (post_line, post_col) = find_utf16_pos(app_src, "post writes");
    let (badge_use_line, badge_use_col) = find_utf16_pos(app_src, "Badge text=");
    let (count_line, count_col) = find_utf16_pos(app_src, "count: number");

    let mut server = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let messages = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            // Hover on `post` capability -> policy contract + flow-contract participation
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": post_line, "character": post_col + 1 }
                }
            }),
            // Cross-module definition from `<Badge ...>` in app.wodget -> ui/badge.wodget
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": badge_use_line, "character": badge_use_col + 1 }
                }
            }),
            // References with includeDeclaration: true
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/references",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": count_line, "character": count_col + 1 },
                    "context": { "includeDeclaration": true }
                }
            }),
            // References with includeDeclaration: false
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/references",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": count_line, "character": count_col + 1 },
                    "context": { "includeDeclaration": false }
                }
            }),
            // prepareRename on `count`
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "textDocument/prepareRename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": count_line, "character": count_col + 1 }
                }
            }),
            // rename `count` -> `clicks`
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": count_line, "character": count_col + 1 },
                    "newName": "clicks"
                }
            }),
            // rename to a keyword fails cleanly
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": count_line, "character": count_col + 1 },
                    "newName": "actor"
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 9, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );

    // Hover checks
    let hover = &response_by_id(&messages, 2)["result"];
    assert_eq!(hover["contents"]["kind"], "markdown");
    let md = hover["contents"]["value"].as_str().unwrap();
    assert!(md.contains("writes board.message"), "hover markdown: {md}");
    assert!(md.contains("name_stays_off_board"), "hover markdown: {md}");

    // Cross-module definition checks
    let defs = response_by_id(&messages, 3)["result"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "defs: {defs:#?}");
    assert_eq!(defs[0]["uri"], badge_uri);

    // References includeDeclaration check
    let refs_incl = response_by_id(&messages, 4)["result"].as_array().unwrap();
    let refs_excl = response_by_id(&messages, 5)["result"].as_array().unwrap();
    assert!(refs_incl.len() >= 3, "refs_incl: {refs_incl:#?}");
    assert_eq!(refs_incl.len(), refs_excl.len() + 1);

    // prepareRename & rename checks
    let prep = &response_by_id(&messages, 6)["result"];
    assert_eq!(prep["placeholder"], "count");
    let rename_edits = response_by_id(&messages, 7)["result"]["changes"][&app_uri]
        .as_array()
        .unwrap();
    assert!(rename_edits.len() >= 3, "rename_edits: {rename_edits:#?}");
    assert!(rename_edits.iter().all(|e| e["newText"] == "clicks"));

    // Keyword rename rejected
    assert_eq!(
        response_by_id(&messages, 8)["error"]["code"],
        INVALID_PARAMS
    );
}

#[test]
fn completion_returns_dom_vocab_tags_attrs_policy_capabilities_and_css_vars() {
    let ws = TempWorkspace::new("completion");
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
    uses 
    reads board;
    state item: text = "";
    view {
      <section>
        <input type="text" bind:value={item}>
        <p>{board.message}</p>
        <
      </section>
    }
  }
}
"#;
    ws.write("app.wodget", src);
    ws.write("policy.json", multi_file_policy());
    let app_uri = ws.uri("app.wodget");

    let (uses_line, uses_col) = find_utf16_pos(src, "uses ");
    let (input_line, input_col) = find_utf16_pos(src, "type=\"text\"");
    let (tag_line, tag_col) = find_utf16_pos(src, "<\n");
    let (dot_line, dot_col) = find_utf16_pos(src, "board.message");
    let (css_line, css_col) = find_utf16_pos(src, "--accent)");

    let mut server = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let messages = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            // 1. `uses ` -> capability `post`
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": uses_line, "character": uses_col + 5 }
                }
            }),
            // 2. `<input ` -> wodget-dom-vocab attributes (`placeholder`, `bind:value`)
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": input_line, "character": input_col }
                }
            }),
            // 3. `<` -> wodget-dom-vocab HTML/SVG tags (`button`, `svg`)
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": tag_line, "character": tag_col + 1 }
                }
            }),
            // 4. `board.` -> `message`
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": dot_line, "character": dot_col + 6 }
                }
            }),
            // 5. `var(--` -> `--accent`
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": css_line, "character": css_col + 2 }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 7, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );

    let labels = |id: i64| -> Vec<String> {
        response_by_id(&messages, id)["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["label"].as_str().unwrap().to_owned())
            .collect()
    };

    assert!(
        labels(2).contains(&"post".to_owned()),
        "uses completions: {:?}",
        labels(2)
    );
    let attrs = labels(3);
    assert!(
        attrs.contains(&"placeholder".to_owned()),
        "attr completions: {attrs:?}"
    );
    assert!(
        attrs.contains(&"bind:value".to_owned()),
        "attr completions: {attrs:?}"
    );
    let tags = labels(4);
    assert!(
        tags.contains(&"button".to_owned()),
        "tag completions: {tags:?}"
    );
    assert!(
        tags.contains(&"svg".to_owned()),
        "tag completions: {tags:?}"
    );
    assert!(
        !tags.contains(&"script".to_owned()),
        "disallowed <script> must not appear"
    );
    assert!(labels(5).contains(&"message".to_owned()));
    assert!(labels(6).contains(&"--accent".to_owned()));
}

#[test]
fn code_action_symbols_idempotent_formatting_and_semantic_tokens() {
    let ws = TempWorkspace::new("features");
    // Unformatted file missing `uses post;` so we test codeAction quick-fix + formatting + symbols + semanticTokens.
    let needs_uses = r#"app "QuickFix" {
import { Badge } from "./ui/badge.wodget";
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
<section><Badge text={msg}></Badge><button on:click={send()}>Send</button></section>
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
    ws.write("app.wodget", needs_uses);
    ws.write("ui/badge.wodget", badge_module());
    ws.write("policy.json", policy);

    let app_uri = ws.uri("app.wodget");
    let badge_uri = ws.uri("ui/badge.wodget");
    let (invoke_line, _) = find_utf16_pos(needs_uses, "invoke post(msg)");

    let mut server = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let messages = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            // 1. codeAction at `invoke post(msg)` -> quick-fix inserting `uses post;`
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "range": {
                        "start": { "line": invoke_line, "character": 0 },
                        "end": { "line": invoke_line, "character": 20 }
                    },
                    "context": { "diagnostics": [], "only": ["quickfix"] }
                }
            }),
            // 2. documentSymbol
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/documentSymbol",
                "params": { "textDocument": { "uri": app_uri } }
            }),
            // 3. workspace/symbol across modules
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "workspace/symbol",
                "params": { "query": "badge" }
            }),
            // 4. formatting (unformatted -> non-empty TextEdit)
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            // 5. semanticTokens/full
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "textDocument/semanticTokens/full",
                "params": { "textDocument": { "uri": app_uri } }
            }),
        ],
    );

    // CodeAction quick-fix check
    let actions = response_by_id(&messages, 2)["result"].as_array().unwrap();
    let uses_fix = actions
        .iter()
        .find(|a| a["title"].as_str().is_some_and(|t| t.contains("uses post")))
        .unwrap_or_else(|| panic!("expected `uses post` codeAction in {actions:#?}"));
    assert_eq!(uses_fix["kind"], "quickfix");
    let fix_edits = uses_fix["edit"]["changes"][&app_uri].as_array().unwrap();
    assert!(!fix_edits.is_empty());
    assert!(
        fix_edits[0]["newText"]
            .as_str()
            .unwrap()
            .contains("uses post")
    );

    // DocumentSymbol check
    let doc_syms = response_by_id(&messages, 3)["result"].as_array().unwrap();
    assert!(
        doc_syms
            .iter()
            .any(|s| s["name"] == "sender" && !s["children"].as_array().unwrap().is_empty())
    );
    assert!(doc_syms.iter().any(|s| s["name"] == "board"));
    assert!(doc_syms.iter().any(|s| s["name"] == "post"));

    // WorkspaceSymbol check
    let ws_syms = response_by_id(&messages, 4)["result"].as_array().unwrap();
    assert!(
        ws_syms
            .iter()
            .any(|s| s["name"] == "Badge" && s["location"]["uri"] == badge_uri),
        "workspace symbols: {ws_syms:#?}"
    );

    // Formatting check + idempotency check
    let fmt_edits = response_by_id(&messages, 5)["result"].as_array().unwrap();
    assert_eq!(fmt_edits.len(), 1, "expected full-document formatting edit");
    let formatted_text = fmt_edits[0]["newText"].as_str().unwrap().to_owned();
    assert_ne!(formatted_text, needs_uses);

    // Apply formatted text via didChange and re-run formatting -> must be empty (idempotent)!
    let messages2 = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 2 },
                    "contentChanges": [{ "text": formatted_text }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 11, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    let fmt_edits_2 = response_by_id(&messages2, 10)["result"].as_array().unwrap();
    assert!(fmt_edits_2.is_empty(), "formatting must be idempotent");

    // Semantic tokens delta array check
    let data = response_by_id(&messages, 6)["result"]["data"]
        .as_array()
        .unwrap();
    assert!(!data.is_empty());
    assert_eq!(data.len() % 5, 0);
    let (chunks, remainder) = data.as_chunks::<5>();
    assert!(remainder.is_empty());
    for chunk in chunks {
        let token_type = chunk[3].as_u64().unwrap() as usize;
        assert!(token_type < SEMANTIC_TOKEN_TYPES.len());
    }
}

#[test]
fn security_rejects_oversized_frames_and_out_of_workspace_uris() {
    let ws = TempWorkspace::new("security");
    ws.write("app.wodget", multi_file_app());
    ws.write("ui/badge.wodget", badge_module());
    ws.write("policy.json", multi_file_policy());

    // 1. Oversized Content-Length (> 8 MiB) rejected BEFORE allocation.
    let mut server_frame = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let oversized_header = format!("Content-Length: {}\r\n\r\n{{}}", MAX_FRAME_BYTES + 1);
    let mut out = Vec::new();
    server_frame
        .serve(Cursor::new(oversized_header.as_bytes()), &mut out)
        .unwrap();
    let responses = decode_all_frames(&out);
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["error"]["code"], INVALID_REQUEST);
    assert!(
        responses[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("8 MiB")
    );

    // 2. Out-of-workspace file:// URIs (parent escape, sibling dir, traversal, remote host, non-file scheme).
    let sibling_secret = ws.root.parent().unwrap().join("outside-secret.wodget");
    let outside_uri = path_to_uri(&sibling_secret);
    let traversal_uri = format!("{}/../outside-secret.wodget", ws.root_uri());
    let remote_uri = "file://evil.example/share/app.wodget";
    let http_uri = "https://example.com/app.wodget";

    let mut server = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let messages = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": outside_uri },
                    "position": { "line": 0, "character": 0 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": traversal_uri },
                    "position": { "line": 0, "character": 0 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/documentSymbol",
                "params": { "textDocument": { "uri": remote_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": http_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 6, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );

    for id in 2..=5 {
        assert_eq!(
            response_by_id(&messages, id)["error"]["code"],
            INVALID_PARAMS,
            "expected out-of-workspace URI request {id} to fail closed"
        );
    }

    // 3. Malformed JSON returns PARSE_ERROR without crashing the server loop.
    let mut server_parse = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let bad_body = b"{not valid json";
    let mut wire = format!("Content-Length: {}\r\n\r\n", bad_body.len()).into_bytes();
    wire.extend_from_slice(bad_body);
    wire.extend_from_slice(&encode_frame(&json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "initialize",
        "params": { "rootUri": ws.root_uri(), "capabilities": {} }
    })));
    let mut parse_out = Vec::new();
    server_parse
        .serve(Cursor::new(wire), &mut parse_out)
        .unwrap();
    let parsed_resps = decode_all_frames(&parse_out);
    assert_eq!(parsed_resps.len(), 2);
    assert_eq!(parsed_resps[0]["error"]["code"], PARSE_ERROR);
    assert!(parsed_resps[1]["result"]["capabilities"].is_object());
}

#[test]
fn did_close_reverts_unsaved_overlay_and_percent_encoded_uris_resolve() {
    let ws = TempWorkspace::new("close-and-uri");
    ws.write("app.wodget", multi_file_app());
    ws.write("ui/badge.wodget", badge_module());
    ws.write("policy.json", multi_file_policy());

    let app_uri = ws.uri("app.wodget");
    // Construct a lowercase percent-encoded drive URI on Windows (e.g. `file:///c%3A/...`),
    // or standard URI on Unix, to ensure VS Code-style URI encodings work seamlessly.
    let encoded_uri = if let Some(rest) = app_uri.strip_prefix("file:///") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let lower_drive = (bytes[0] as char).to_ascii_lowercase();
            format!("file:///{lower_drive}%3A{}", &rest[2..])
        } else {
            app_uri.clone()
        }
    } else {
        app_uri.clone()
    };

    // Test workspaceFolders fallback when rootUri is omitted.
    let mut server = LspServer::new(LspConfig { workspace: None }).unwrap();
    let messages = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "rootUri": null,
                    "workspaceFolders": [{ "uri": ws.root_uri(), "name": "demo" }],
                    "capabilities": {}
                }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            // Open with broken unsaved buffer using percent-encoded URI
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": encoded_uri,
                        "languageId": "wodget",
                        "version": 1,
                        "text": "app \"Broken\" { @ }\n"
                    }
                }
            }),
            // Close reverts to clean on-disk file and clears diagnostics
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": {
                    "textDocument": { "uri": encoded_uri }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );

    let diag_notifs: Vec<&Value> = messages
        .iter()
        .filter(|m| {
            m.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
                && m["params"]["uri"].as_str() == Some(app_uri.as_str())
        })
        .collect();
    assert!(
        diag_notifs.len() >= 2,
        "expected diagnostics on didOpen and clearing on didClose, got {diag_notifs:#?}"
    );
    assert!(
        !diag_notifs[0]["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        diag_notifs.last().unwrap()["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

/// Applies an LSP `WorkspaceEdit` (`{ "changes": { uri: [{ range, newText }, ...] } }`)
/// directly to in-memory test buffers using exact UTF-16 coordinates.
fn apply_lsp_workspace_edit(edit: &Value, buffers: &mut BTreeMap<String, String>) {
    let changes = edit["changes"]
        .as_object()
        .unwrap_or_else(|| panic!("expected WorkspaceEdit.changes object, got {edit:#?}"));
    for (uri, raw_edits) in changes {
        let text = buffers
            .get_mut(uri)
            .unwrap_or_else(|| panic!("WorkspaceEdit targeted unknown buffer URI `{uri}`"));
        let sf = SourceFile::new(uri.clone(), text);
        let arr = raw_edits.as_array().expect("edits array");
        let mut resolved: Vec<(usize, usize, String)> = Vec::with_capacity(arr.len());
        for item in arr {
            let start = sf
                .offset_from_utf16_position(Utf16Position {
                    line: item["range"]["start"]["line"].as_u64().unwrap() as u32,
                    character: item["range"]["start"]["character"].as_u64().unwrap() as u32,
                })
                .unwrap_or_else(|| panic!("invalid UTF-16 edit start in `{uri}`: {item:#?}"));
            let end = sf
                .offset_from_utf16_position(Utf16Position {
                    line: item["range"]["end"]["line"].as_u64().unwrap() as u32,
                    character: item["range"]["end"]["character"].as_u64().unwrap() as u32,
                })
                .unwrap_or_else(|| panic!("invalid UTF-16 edit end in `{uri}`: {item:#?}"));
            assert!(start <= end, "reversed edit span {start}..{end} in `{uri}`");
            let new_text = item["newText"].as_str().unwrap().to_owned();
            resolved.push((start, end, new_text));
        }
        resolved.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        for pair in resolved.windows(2) {
            assert!(
                pair[0].1 <= pair[1].0,
                "overlapping LSP edits in `{uri}`: {:?} vs {:?}",
                pair[0],
                pair[1]
            );
        }
        for (start, end, new_text) in resolved.into_iter().rev() {
            text.replace_range(start..end, &new_text);
        }
    }
}

fn pad_json_to_exact_bytes(base: &str, target_bytes: usize) -> String {
    assert!(
        target_bytes >= base.len(),
        "target_bytes ({target_bytes}) must be >= base.len() ({})",
        base.len()
    );
    let mut out = String::with_capacity(target_bytes);
    out.push_str(base);
    let pad = target_bytes - base.len();
    out.extend(std::iter::repeat_n(' ', pad));
    assert_eq!(out.len(), target_bytes);
    out
}

fn show_messages(messages: &[Value]) -> Vec<&Value> {
    messages
        .iter()
        .filter(|m| m.get("method").and_then(Value::as_str) == Some("window/showMessage"))
        .collect()
}

fn latest_diags_for<'a>(messages: &'a [Value], uri: &str) -> Option<&'a Vec<Value>> {
    messages
        .iter()
        .rev()
        .find(|m| {
            m.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
                && m["params"]["uri"].as_str() == Some(uri)
        })
        .and_then(|m| m["params"]["diagnostics"].as_array())
}

#[test]
fn item8_single_counted_json_budget_desync_recovery_and_close_cleanup() {
    // 1. Single-counted JSON budgets (> 2 MiB each, exact 4 MiB aggregate, 4 MiB + 1 rejection),
    //    desync tracking, refusal of ranged edits on stale base, full-text recovery, UTF-16
    //    ranged edit with surrogate pairs, save, close, and reopen.
    let ws = TempWorkspace::new("item8-budget");
    ws.write("app.wodget", multi_file_app());
    ws.write("ui/badge.wodget", badge_module());
    ws.write("policy.json", multi_file_policy());
    ws.write("flow.contract.json", multi_file_contract());

    let app_uri = ws.uri("app.wodget");
    let policy_uri = ws.uri("policy.json");
    let contract_uri = ws.uri("flow.contract.json");

    let half_plus = (MAX_OVERLAY_BYTES / 2) + 256 * 1024; // 2.25 MiB (> half of 4 MiB)
    let remainder_exact = MAX_OVERLAY_BYTES - half_plus; // 1.75 MiB (sum == exact 4 MiB)
    let large_policy = pad_json_to_exact_bytes(multi_file_policy(), half_plus);
    let large_contract_solo = pad_json_to_exact_bytes(multi_file_contract(), half_plus);
    let exact_contract = pad_json_to_exact_bytes(multi_file_contract(), remainder_exact);
    let over_by_one_contract = pad_json_to_exact_bytes(multi_file_contract(), remainder_exact + 1);

    let mut server = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();

    // Initialize + open > 2 MiB flow.contract.json alone (single-counted, succeeds).
    let init_msgs = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": contract_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": large_contract_solo
                    }
                }
            }),
        ],
    );
    assert!(
        show_messages(&init_msgs).is_empty(),
        "2.25 MiB flow.contract.json alone must be single-counted and accepted: {init_msgs:#?}"
    );

    // Close contract, open > 2 MiB policy.json + 1.75 MiB contract = exact 4 MiB cap (accepted!).
    let exact_msgs = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": contract_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": policy_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": large_policy
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": contract_uri,
                        "languageId": "json",
                        "version": 2,
                        "text": exact_contract
                    }
                }
            }),
        ],
    );
    assert!(
        show_messages(&exact_msgs).is_empty(),
        "policy + contract totaling exact MAX_OVERLAY_BYTES must succeed: {exact_msgs:#?}"
    );
    assert!(
        latest_diags_for(&exact_msgs, &app_uri).is_none_or(|d| d.is_empty()),
        "expected clean diagnostics at exact 4 MiB cap"
    );

    // Push contract 1 byte over 4 MiB -> rejected, prior buffer intact, window/showMessage emitted,
    // and document marked desynced!
    let over_msgs = run_session(
        &mut server,
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": contract_uri, "version": 3 },
                "contentChanges": [{ "text": over_by_one_contract }]
            }
        })],
    );
    let over_alerts = show_messages(&over_msgs);
    assert_eq!(
        over_alerts.len(),
        1,
        "expected visible window/showMessage on 4 MiB + 1 rejection, got {over_msgs:#?}"
    );
    assert!(
        over_alerts[0]["params"]["message"]
            .as_str()
            .unwrap()
            .contains("OVERLAY_BUDGET_EXCEEDED")
    );

    // Subsequent incremental ranged didChange on desynced contract MUST be refused (leaving
    // consistent prior valid JSON intact rather than corrupting it with a range against stale base!).
    let ranged_while_desynced = run_session(
        &mut server,
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": contract_uri, "version": 4 },
                "contentChanges": [{
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 0, "character": 1 }
                    },
                    "text": "INVALID_JSON"
                }]
            }
        })],
    );
    let desync_alerts = show_messages(&ranged_while_desynced);
    assert_eq!(
        desync_alerts.len(),
        1,
        "expected window/showMessage refusing incremental edit on desynced doc: {ranged_while_desynced:#?}"
    );
    assert!(
        desync_alerts[0]["params"]["message"]
            .as_str()
            .unwrap()
            .contains("DOCUMENT_DESYNCED")
    );
    // Verify no malformed-contract diagnostics were published (prior valid contract stayed intact).
    assert!(latest_diags_for(&ranged_while_desynced, &contract_uri).is_none());

    // Recover contract via full-text didChange (small valid JSON) and close policy so budget is free.
    let recover_contract = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": policy_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": contract_uri, "version": 5 },
                    "contentChanges": [{ "text": multi_file_contract() }]
                }
            }),
        ],
    );
    assert!(
        show_messages(&recover_contract).is_empty(),
        "full-text didChange must recover desynced document cleanly: {recover_contract:#?}"
    );

    // Open app.wodget with surrogate pair `😀`, trigger invalid mid-surrogate range -> desyncs & refuses
    // subsequent ranged edit -> recover via full-text didChange -> apply valid UTF-16 ranged edit
    // after `😀` -> save -> close -> reopen cleanly!
    let emoji_app = multi_file_app().replace("\"World\"", "\"a😀b\"");
    let (emoji_line, b_char) = find_utf16_pos(&emoji_app, "b\";");
    let mid_surrogate_char = b_char - 1; // middle of `😀` surrogate pair

    let emoji_desync = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": app_uri,
                        "languageId": "wodget",
                        "version": 1,
                        "text": emoji_app
                    }
                }
            }),
            // Invalid mid-surrogate UTF-16 range -> rejected + desyncs app.wodget.
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 2 },
                    "contentChanges": [{
                        "range": {
                            "start": { "line": emoji_line, "character": mid_surrogate_char },
                            "end": { "line": emoji_line, "character": b_char }
                        },
                        "text": "X"
                    }]
                }
            }),
            // Subsequent valid ranged edit MUST still be refused while desynced!
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 3 },
                    "contentChanges": [{
                        "range": {
                            "start": { "line": emoji_line, "character": b_char },
                            "end": { "line": emoji_line, "character": b_char + 1 }
                        },
                        "text": "Z"
                    }]
                }
            }),
        ],
    );
    let emoji_alerts = show_messages(&emoji_desync);
    assert_eq!(emoji_alerts.len(), 2, "alerts: {emoji_alerts:#?}");
    assert!(
        emoji_alerts[0]["params"]["message"]
            .as_str()
            .unwrap()
            .contains("INVALID_CHANGE_RANGE")
    );
    assert!(
        emoji_alerts[1]["params"]["message"]
            .as_str()
            .unwrap()
            .contains("DOCUMENT_DESYNCED")
    );

    // Full-text recovery -> UTF-16 ranged edit (`b` -> `Z`) -> didSave -> didClose -> didOpen cleanly.
    let emoji_recovered = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 4 },
                    "contentChanges": [{ "text": emoji_app }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 5 },
                    "contentChanges": [{
                        "range": {
                            "start": { "line": emoji_line, "character": b_char },
                            "end": { "line": emoji_line, "character": b_char + 1 }
                        },
                        "text": "Z"
                    }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "text": emoji_app.replace("\"a😀b\"", "\"a😀Z\"")
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": app_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": app_uri,
                        "languageId": "wodget",
                        "version": 6,
                        "text": multi_file_app()
                    }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        show_messages(&emoji_recovered).is_empty(),
        "expected clean recovery/edit/save/close/reopen: {emoji_recovered:#?}"
    );
    assert!(
        latest_diags_for(&emoji_recovered, &app_uri).is_some_and(|d| d.is_empty()),
        "expected clean diagnostics after recovery/reopen"
    );

    // 2. Closing an unsaved (never written to disk) policy.json & flow.contract.json completely
    //    clears stale policy/contract state and updates published diagnostics.
    let ws_unsaved = TempWorkspace::new("item8-unsaved-close");
    let leak_app = multi_file_app().replace("text(count)", "name");
    ws_unsaved.write("app.wodget", &leak_app);
    ws_unsaved.write("ui/badge.wodget", badge_module());
    // Intentionally do NOT write policy.json or flow.contract.json to disk.
    let u_app_uri = ws_unsaved.uri("app.wodget");
    let u_policy_uri = ws_unsaved.uri("policy.json");
    let u_contract_uri = ws_unsaved.uri("flow.contract.json");

    let mut srv_u = LspServer::new(LspConfig {
        workspace: Some(ws_unsaved.root.clone()),
    })
    .unwrap();
    let u1 = run_session(
        &mut srv_u,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_unsaved.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
    );
    assert!(
        latest_diags_for(&u1, &u_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "POLICY_MISSING")
    );

    // Open unsaved policy + violating contract -> POLICY_MISSING gone, FLOW_CONTRACT_VIOLATION appears.
    let u2 = run_session(
        &mut srv_u,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": u_policy_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": multi_file_policy()
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": u_contract_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": multi_file_contract()
                    }
                }
            }),
        ],
    );
    let u2_diags = latest_diags_for(&u2, &u_app_uri).unwrap();
    assert!(!u2_diags.iter().any(|d| d["code"] == "POLICY_MISSING"));
    assert!(
        u2_diags
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
    );

    // Close unsaved contract -> stale contract cleared -> FLOW_CONTRACT_VIOLATION disappears!
    let u3 = run_session(
        &mut srv_u,
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didClose",
            "params": { "textDocument": { "uri": u_contract_uri } }
        })],
    );
    assert!(
        latest_diags_for(&u3, &u_app_uri).unwrap().is_empty(),
        "closing unsaved contract must clear FLOW_CONTRACT_VIOLATION: {u3:#?}"
    );

    // Close unsaved policy -> stale policy cleared -> POLICY_MISSING returns!
    let u4 = run_session(
        &mut srv_u,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": u_policy_uri } }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&u4, &u_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "POLICY_MISSING"),
        "closing unsaved policy must clear stale policy and report POLICY_MISSING: {u4:#?}"
    );

    // 3. Closing externally deleted policy.json & flow.contract.json completely clears stale state
    //    and clears diagnostics for closed non-existent files.
    let ws_del = TempWorkspace::new("item8-external-delete");
    ws_del.write("app.wodget", &leak_app);
    ws_del.write("ui/badge.wodget", badge_module());
    ws_del.write("policy.json", multi_file_policy());
    ws_del.write("flow.contract.json", multi_file_contract());
    let d_app_uri = ws_del.uri("app.wodget");
    let d_policy_uri = ws_del.uri("policy.json");
    let d_contract_uri = ws_del.uri("flow.contract.json");

    let mut srv_d = LspServer::new(LspConfig {
        workspace: Some(ws_del.root.clone()),
    })
    .unwrap();
    let d1 = run_session(
        &mut srv_d,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_del.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
    );
    assert!(
        latest_diags_for(&d1, &d_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
    );

    // Externally delete flow.contract.json, then close it -> stale contract cleared!
    fs::remove_file(ws_del.root.join("flow.contract.json")).unwrap();
    let d2 = run_session(
        &mut srv_d,
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didClose",
            "params": { "textDocument": { "uri": d_contract_uri } }
        })],
    );
    assert!(
        latest_diags_for(&d2, &d_app_uri).unwrap().is_empty(),
        "closing externally deleted flow.contract.json must clear violation: {d2:#?}"
    );
    assert!(latest_diags_for(&d2, &d_contract_uri).unwrap().is_empty());

    // Open malformed policy.json (to publish a diagnostic on policy.json), delete it from disk,
    // then close it -> policy.json diagnostics cleared to `[]` AND app.wodget reports POLICY_MISSING!
    let _ = run_session(
        &mut srv_d,
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": d_policy_uri,
                    "languageId": "json",
                    "version": 1,
                    "text": "{bad json"
                }
            }
        })],
    );
    fs::remove_file(ws_del.root.join("policy.json")).unwrap();
    let d3 = run_session(
        &mut srv_d,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": d_policy_uri } }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&d3, &d_policy_uri).unwrap().is_empty(),
        "diagnostics for closed deleted policy.json must clear to []: {d3:#?}"
    );
    assert!(
        latest_diags_for(&d3, &d_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "POLICY_MISSING"),
        "closing externally deleted policy.json must clear stale policy and report POLICY_MISSING: {d3:#?}"
    );
}

#[test]
fn item1_flow_code_action_narrow_fix_occurrence_collision_and_refusals() {
    // 1. Nested payload with two sibling fields (`public_note`, `secret_field`) + list element
    //    (`items: list<Item>`) + unrelated source `other_in`: apply returned LSP WorkspaceEdit
    //    directly to flow.contract.json, verify violation clears while sibling & unrelated source
    //    remain disallowed!
    let nested_app = r#"app "NestedPayloadFlow" {
  layout workspace;
  record Meta {
    public_note: text;
    secret_field: text;
  }
  record Item {
    tag: text;
  }
  record Envelope {
    meta: Meta;
    items: list<Item>;
  }
  record Ack {
    ok: bool;
  }
  capability submit mutation(Envelope) -> Ack;
  actor intake {
    uses submit;
    state ssn: text = "";
    state other_in: text = "";
    action send() {
      let _r = await submit(Envelope {
        meta: Meta { public_note: "const", secret_field: ssn },
        items: [Item { tag: "safe" }]
      });
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn} aria-label="Identifier">
        <input input="other_in" bind:value={other_in} aria-label="Other value">
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
    let nested_policy = r#"{
  "schema_version": 3,
  "records": {
    "Meta": { "public_note": "text", "secret_field": "text" },
    "Item": { "tag": "text" },
    "Envelope": {
      "meta": { "record": "Meta" },
      "items": { "list": { "record": "Item" } }
    },
    "Ack": { "ok": "bool" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "submit": {
      "kind": "mutation",
      "input": { "record": "Envelope" },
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
    let nested_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "other_src",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/other_in", "field_path": [] }
    },
    {
      "id": "allow_item_tag",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["items", { "each": true }, "tag"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["allow_item_tag"]
    },
    {
      "id": "confine_other",
      "from": "other_src",
      "label": "allow_only",
      "allow": []
    }
  ]
}"#;

    let ws = TempWorkspace::new("item1-nested");
    ws.write("app.wodget", nested_app);
    ws.write("policy.json", nested_policy);
    ws.write("flow.contract.json", nested_contract);
    let app_uri = ws.uri("app.wodget");
    let contract_uri = ws.uri("flow.contract.json");

    let mut server = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let init = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
    );
    let vio_diag = latest_diags_for(&init, &app_uri)
        .unwrap()
        .iter()
        .find(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
        .expect("expected FLOW_CONTRACT_VIOLATION");

    let ca_msgs = run_session(
        &mut server,
        &[json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": app_uri },
                "range": vio_diag["range"],
                "context": { "diagnostics": [vio_diag], "only": ["quickfix"] }
            }
        })],
    );
    let actions = response_by_id(&ca_msgs, 2)["result"].as_array().unwrap();
    let flow_action = actions
        .iter()
        .find(|a| a["edit"]["changes"].get(&contract_uri).is_some())
        .unwrap_or_else(|| {
            panic!("expected narrow flow codeAction editing contract, got {actions:#?}")
        });

    let mut buffers = BTreeMap::from([(contract_uri.clone(), nested_contract.to_owned())]);
    apply_lsp_workspace_edit(&flow_action["edit"], &mut buffers);
    let updated_contract = &buffers[&contract_uri];
    let parsed_contract = flow_contract::parse(updated_contract).expect("updated contract parses");
    assert!(parsed_contract.nodes().iter().any(|n| {
        n.endpoint
            == Endpoint::CapabilityArgument {
                capability: "submit".into(),
                field_path: vec![
                    Segment::Field("meta".into()),
                    Segment::Field("secret_field".into()),
                ],
            }
    }));

    // Push updated contract via didChange -> violation clears!
    let after_fix = run_session(
        &mut server,
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": contract_uri, "version": 2 },
                "contentChanges": [{ "text": updated_contract }]
            }
        })],
    );
    assert!(
        latest_diags_for(&after_fix, &app_uri).unwrap().is_empty(),
        "expected clean diagnostics after applying narrow LSP flow codeAction: {after_fix:#?}"
    );

    // Sibling field (`meta.public_note`) MUST STILL be disallowed for `ssn`!
    let sibling_leak_app = nested_app.replace(
        "meta: Meta { public_note: \"const\", secret_field: ssn }",
        "meta: Meta { public_note: ssn, secret_field: ssn }",
    );
    let sibling_check = run_session(
        &mut server,
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": app_uri, "version": 2 },
                "contentChanges": [{ "text": sibling_leak_app }]
            }
        })],
    );
    assert!(
        latest_diags_for(&sibling_check, &app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION"),
        "sibling field meta.public_note must remain disallowed after narrow fix"
    );

    // Unrelated source (`other_in`) flowing into `meta.secret_field` MUST STILL be disallowed!
    let unrelated_leak_app = nested_app.replace(
        "meta: Meta { public_note: \"const\", secret_field: ssn }",
        "meta: Meta { public_note: \"const\", secret_field: other_in }",
    );
    let unrelated_check = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 3 },
                    "contentChanges": [{ "text": unrelated_leak_app }]
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&unrelated_check, &app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION"),
        "unrelated source other_in must remain disallowed"
    );

    // 2. Occurrence-only without existing allowance (`allow: []`) + existing node ID collision.
    let occ_app = r#"app "OccEmptyAllow" {
  layout workspace;
  data board { flag: text = ""; }
  capability ping writes board.flag;
  actor intake {
    uses ping;
    state ssn: text = "";
    action send() {
      if (ssn == "secret") {
        invoke ping("triggered");
      }
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn} aria-label="Identifier">
        <button on:click={send()}>Go</button>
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
    // Deliberately collide the default node ID `allow_occ_ping` with an unrelated source/sink!
    let occ_contract_collision = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "allow_occ_ping",
      "kind": "sink",
      "endpoint": { "kind": "host_effect", "effect": "external_open", "field_path": [] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": []
    }
  ]
}"#;
    let ws_occ = TempWorkspace::new("item1-occ-collision");
    ws_occ.write("app.wodget", occ_app);
    ws_occ.write("policy.json", occ_policy);
    ws_occ.write("flow.contract.json", occ_contract_collision);
    let occ_app_uri = ws_occ.uri("app.wodget");
    let occ_contract_uri = ws_occ.uri("flow.contract.json");
    let mut srv_occ = LspServer::new(LspConfig {
        workspace: Some(ws_occ.root.clone()),
    })
    .unwrap();
    let occ_init = run_session(
        &mut srv_occ,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_occ.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
    );
    let occ_vio = latest_diags_for(&occ_init, &occ_app_uri)
        .unwrap()
        .iter()
        .find(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
        .expect("expected occurrence violation");
    let occ_ca = run_session(
        &mut srv_occ,
        &[json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": occ_app_uri },
                "range": occ_vio["range"],
                "context": { "diagnostics": [occ_vio], "only": ["quickfix"] }
            }
        })],
    );
    let occ_actions = response_by_id(&occ_ca, 2)["result"].as_array().unwrap();
    let occ_fix = occ_actions
        .iter()
        .find(|a| a["edit"]["changes"].get(&occ_contract_uri).is_some())
        .expect("expected narrow occurrence quick fix");
    let mut occ_bufs =
        BTreeMap::from([(occ_contract_uri.clone(), occ_contract_collision.to_owned())]);
    apply_lsp_workspace_edit(&occ_fix["edit"], &mut occ_bufs);
    let occ_parsed = flow_contract::parse(&occ_bufs[&occ_contract_uri]).expect("valid contract");
    let new_occ_node = occ_parsed
        .nodes()
        .iter()
        .find(|n| {
            n.endpoint
                == Endpoint::CapabilityOccurrence {
                    capability: "ping".into(),
                }
        })
        .expect("expected collision-free capability_occurrence node");
    assert_ne!(
        new_occ_node.id, "allow_occ_ping",
        "must avoid colliding with existing node ID"
    );
    let occ_after = run_session(
        &mut srv_occ,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": occ_contract_uri, "version": 2 },
                    "contentChanges": [{ "text": occ_bufs[&occ_contract_uri] }]
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&occ_after, &occ_app_uri)
            .unwrap()
            .is_empty()
    );

    // 3. `forbid`, grouped `from`, and `allow_ref` MUST NOT emit misleading quickfix actions.
    let forbid_contract = r#"{
  "schema_version": 2,
  "nodes": [
    { "id": "ssn", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] } },
    { "id": "secret_sink", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["meta", "secret_field"] } }
  ],
  "edges": [
    { "id": "forbid_ssn", "from": "ssn", "to": "secret_sink", "label": "forbid" }
  ],
  "restrictions": []
}"#;
    let grouped_contract = r#"{
  "schema_version": 2,
  "nodes": [
    { "id": "ssn", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] } },
    { "id": "other_src", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/other_in", "field_path": [] } }
  ],
  "edges": [],
  "restrictions": [
    { "id": "grouped_rule", "from": ["ssn", "other_src"], "label": "allow_only", "allow": [] }
  ]
}"#;
    let allow_ref_contract = r#"{
  "schema_version": 2,
  "nodes": [
    { "id": "ssn", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] } },
    { "id": "allow_tag", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["items", { "each": true }, "tag"] } }
  ],
  "allow_lists": [
    { "id": "shared_list", "allow": ["allow_tag"] }
  ],
  "edges": [],
  "restrictions": [
    { "id": "ref_rule", "from": "ssn", "label": "allow_only", "allow_ref": "shared_list" }
  ]
}"#;

    for (label, contract_json) in [
        ("forbid", forbid_contract),
        ("grouped", grouped_contract),
        ("allow_ref", allow_ref_contract),
    ] {
        let ws_r = TempWorkspace::new(&format!("item1-refuse-{label}"));
        ws_r.write("app.wodget", nested_app);
        ws_r.write("policy.json", nested_policy);
        ws_r.write("flow.contract.json", contract_json);
        let r_app_uri = ws_r.uri("app.wodget");
        let r_contract_uri = ws_r.uri("flow.contract.json");
        let mut srv_r = LspServer::new(LspConfig {
            workspace: Some(ws_r.root.clone()),
        })
        .unwrap();
        let r_init = run_session(
            &mut srv_r,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "rootUri": ws_r.root_uri(), "capabilities": {} }
                }),
                json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            ],
        );
        let r_vio = latest_diags_for(&r_init, &r_app_uri)
            .unwrap()
            .iter()
            .find(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
            .unwrap_or_else(|| panic!("expected violation for {label}"));
        let r_ca = run_session(
            &mut srv_r,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "textDocument/codeAction",
                    "params": {
                        "textDocument": { "uri": r_app_uri },
                        "range": r_vio["range"],
                        "context": { "diagnostics": [r_vio], "only": ["quickfix"] }
                    }
                }),
                json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
                json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
            ],
        );
        let r_actions = response_by_id(&r_ca, 2)["result"].as_array().unwrap();
        assert!(
            !r_actions
                .iter()
                .any(|a| a["edit"]["changes"].get(&r_contract_uri).is_some()),
            "case `{label}` must NOT emit misleading flow-contract quickfix: {r_actions:#?}"
        );
    }
}

#[test]
fn item2_rename_imported_and_reexported_badge_applies_lsp_edits_and_relinks() {
    let badge_src = r#"module {
  export component Badge {
    prop text: text;
    view {
      <span class="badge">{text}</span>
    }
  }
}
"#;
    let reexport_src = r#"module {
  export { Badge } from "./badge.wodget";
}
"#;
    let direct_card_src = r#"module {
  import { Badge } from "./badge.wodget";
  // </Badge> must stay intact in direct importer
  export component Card {
    prop title: text;
    view {
      <div class="card">
        <Badge text={title}></Badge>
        <p>{"</Badge>"}</p>
      </div>
    }
  }
}
"#;
    let app_src = r#"app "BadgeReexport" {
  import { Badge } from "./ui/index.wodget";
  import { Card } from "./ui/card.wodget";
  layout workspace;
  // </Badge> must stay intact in app
  actor greeter {
    state greeting: text = "Hello";
    state literal: text = "</Badge>";
    view {
      <section>
        <Badge text={greeting}></Badge>
        <Card title={literal}></Card>
      </section>
    }
  }
}
"#;
    let unrelated_src = r#"module {
  // </Badge> unrelated comment
  export component Unrelated {
    view {
      <span>{"</Badge>"}</span>
    }
  }
}
"#;
    let policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": {
    "greeter": { "reads": [], "uses": [] }
  }
}"#;

    let ws = TempWorkspace::new("item2-badge-reexport");
    ws.write("ui/badge.wodget", badge_src);
    ws.write("ui/index.wodget", reexport_src);
    ws.write("ui/card.wodget", direct_card_src);
    ws.write("ui/unrelated.wodget", unrelated_src);
    ws.write("app.wodget", app_src);
    ws.write("policy.json", policy);

    let badge_uri = ws.uri("ui/badge.wodget");
    let reexport_uri = ws.uri("ui/index.wodget");
    let card_uri = ws.uri("ui/card.wodget");
    let unrelated_uri = ws.uri("ui/unrelated.wodget");
    let app_uri = ws.uri("app.wodget");

    let (badge_line, badge_col) = find_utf16_pos(app_src, "Badge text=");

    let mut server = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let msgs = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": badge_line, "character": badge_col + 1 },
                    "newName": "TagPill"
                }
            }),
        ],
    );

    let workspace_edit = &response_by_id(&msgs, 2)["result"];
    assert!(
        workspace_edit["changes"].get(&unrelated_uri).is_none(),
        "unrelated module must not be touched: {workspace_edit:#?}"
    );

    let mut buffers = BTreeMap::from([
        (badge_uri.clone(), badge_src.to_owned()),
        (reexport_uri.clone(), reexport_src.to_owned()),
        (card_uri.clone(), direct_card_src.to_owned()),
        (unrelated_uri.clone(), unrelated_src.to_owned()),
        (app_uri.clone(), app_src.to_owned()),
    ]);
    apply_lsp_workspace_edit(workspace_edit, &mut buffers);

    assert!(buffers[&badge_uri].contains("export component TagPill {"));
    assert!(buffers[&reexport_uri].contains("export { TagPill } from \"./badge.wodget\";"));
    assert!(buffers[&card_uri].contains("import { TagPill } from \"./badge.wodget\";"));
    assert!(buffers[&card_uri].contains("<TagPill text={title}></TagPill>"));
    assert!(buffers[&card_uri].contains("// </Badge> must stay intact in direct importer"));
    assert!(buffers[&card_uri].contains("\"</Badge>\""));
    assert!(buffers[&app_uri].contains("import { TagPill } from \"./ui/index.wodget\";"));
    assert!(buffers[&app_uri].contains("<TagPill text={greeting}></TagPill>"));
    assert!(buffers[&app_uri].contains("// </Badge> must stay intact in app"));
    assert!(buffers[&app_uri].contains("state literal: text = \"</Badge>\";"));
    assert_eq!(buffers[&unrelated_uri], unrelated_src);

    // Push all edited buffers back via didChange and confirm LSP diagnostics are clean!
    let recheck = run_session(
        &mut server,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": badge_uri, "version": 2 },
                    "contentChanges": [{ "text": buffers[&badge_uri] }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": reexport_uri, "version": 2 },
                    "contentChanges": [{ "text": buffers[&reexport_uri] }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": card_uri, "version": 2 },
                    "contentChanges": [{ "text": buffers[&card_uri] }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 2 },
                    "contentChanges": [{ "text": buffers[&app_uri] }]
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&recheck, &app_uri).unwrap().is_empty(),
        "edited app must diagnose cleanly via LSP: {recheck:#?}"
    );

    // Also relink and check directly with the compiler!
    let edited_sources = BTreeMap::from([
        ("app.wodget".to_owned(), buffers[&app_uri].clone()),
        ("ui/badge.wodget".to_owned(), buffers[&badge_uri].clone()),
        ("ui/index.wodget".to_owned(), buffers[&reexport_uri].clone()),
        ("ui/card.wodget".to_owned(), buffers[&card_uri].clone()),
    ]);
    let linked = modules::link("app.wodget", &edited_sources).expect("relink edited app");
    let parsed_policy = Policy::from_json(policy).unwrap();
    linked
        .check_profile(&parsed_policy, Profile::Uix1)
        .expect("check edited app");
}

#[test]
fn item3_and_item_b_declaration_identity_and_bidirectional_capture_via_lsp() {
    // Part 1 (Item 3): Two records, two stores, and an actor sharing the same member name `title`.
    let shared_src = r#"app "SharedNames" {
  layout workspace;
  record RecordA {
    title: text;
  }
  record RecordB {
    title: text;
  }
  data store_a {
    title: text = "sa";
  }
  data store_b {
    title: text = "sb";
  }
  capability write_a writes store_a.title;
  capability write_b writes store_b.title;
  actor actor_a {
    reads store_a, store_b;
    uses write_a, write_b;
    state item_a: RecordA = { title: "a" };
    state item_b: RecordB = { title: "b" };
    state title: text = "actor";
    action sync() {
      invoke write_a(store_a.title);
      invoke write_b(store_b.title);
      set item_a = RecordA { title: item_a.title };
      set item_b = RecordB { title: item_b.title };
    }
    view {
      <section>
        <p>{item_a.title}</p>
        <p>{item_b.title}</p>
        <p>{store_a.title}</p>
        <p>{store_b.title}</p>
        <p>{title}</p>
      </section>
    }
  }
}
"#;
    let shared_policy = r#"{
  "schema_version": 3,
  "data": {
    "store_a": { "fields": { "title": "text" } },
    "store_b": { "fields": { "title": "text" } }
  },
  "capabilities": {
    "write_a": { "store": "store_a", "field": "title" },
    "write_b": { "store": "store_b", "field": "title" }
  },
  "actors": {
    "actor_a": { "reads": ["store_a", "store_b"], "uses": ["write_a", "write_b"] }
  }
}"#;

    let ws1 = TempWorkspace::new("item3-decl-identity");
    ws1.write("app.wodget", shared_src);
    ws1.write("policy.json", shared_policy);
    let uri1 = ws1.uri("app.wodget");

    let (rec_a_decl_line, _) = find_utf16_pos(shared_src, "record RecordA {\n    title: text;");
    let (item_a_use_line, item_a_use_col) = find_utf16_pos(shared_src, "item_a.title}</p>");
    let (store_a_decl_line, _) = find_utf16_pos(shared_src, "data store_a {\n    title: text");
    let (store_a_use_line, store_a_use_col) = find_utf16_pos(shared_src, "store_a.title}</p>");

    let mut srv1 = LspServer::new(LspConfig {
        workspace: Some(ws1.root.clone()),
    })
    .unwrap();
    let m1 = run_session(
        &mut srv1,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws1.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            // Definition of `item_a.title` -> RecordA.title ONLY
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": uri1 },
                    "position": { "line": item_a_use_line, "character": item_a_use_col + "item_a.".len() as u32 + 1 }
                }
            }),
            // References of `item_a.title` (includeDeclaration: true & false)
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/references",
                "params": {
                    "textDocument": { "uri": uri1 },
                    "position": { "line": item_a_use_line, "character": item_a_use_col + "item_a.".len() as u32 + 1 },
                    "context": { "includeDeclaration": true }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/references",
                "params": {
                    "textDocument": { "uri": uri1 },
                    "position": { "line": item_a_use_line, "character": item_a_use_col + "item_a.".len() as u32 + 1 },
                    "context": { "includeDeclaration": false }
                }
            }),
            // Definition of `store_a.title` -> store_a.title ONLY
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": uri1 },
                    "position": { "line": store_a_use_line, "character": store_a_use_col + "store_a.".len() as u32 + 1 }
                }
            }),
            // Position rename of `item_a.title` -> `heading` (changes ONLY RecordA.title sites!)
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": uri1 },
                    "position": { "line": item_a_use_line, "character": item_a_use_col + "item_a.".len() as u32 + 1 },
                    "newName": "heading"
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 7, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );

    let rec_a_defs = response_by_id(&m1, 2)["result"].as_array().unwrap();
    assert_eq!(rec_a_defs.len(), 1);
    assert_eq!(
        rec_a_defs[0]["range"]["start"]["line"].as_u64().unwrap() as u32,
        rec_a_decl_line + 1
    );

    let refs_incl = response_by_id(&m1, 3)["result"].as_array().unwrap();
    let refs_excl = response_by_id(&m1, 4)["result"].as_array().unwrap();
    assert_eq!(refs_incl.len(), refs_excl.len() + 1);
    // Must have 5 sites for RecordA.title (decl, state init, ctor field, item_a.title in action, item_a.title in view).
    assert_eq!(refs_incl.len(), 5, "refs_incl: {refs_incl:#?}");

    let store_a_defs = response_by_id(&m1, 5)["result"].as_array().unwrap();
    assert_eq!(store_a_defs.len(), 1);
    assert_eq!(
        store_a_defs[0]["range"]["start"]["line"].as_u64().unwrap() as u32,
        store_a_decl_line + 1
    );

    let mut bufs1 = BTreeMap::from([(uri1.clone(), shared_src.to_owned())]);
    apply_lsp_workspace_edit(&response_by_id(&m1, 6)["result"], &mut bufs1);
    let renamed_rec_a = &bufs1[&uri1];
    assert!(renamed_rec_a.contains("record RecordA {\n    heading: text;"));
    assert!(renamed_rec_a.contains("state item_a: RecordA = { heading: \"a\" };"));
    assert!(renamed_rec_a.contains("<p>{item_a.heading}</p>"));
    // RecordB, store_a, store_b, and actor state `title` are 100% untouched!
    assert!(renamed_rec_a.contains("record RecordB {\n    title: text;"));
    assert!(renamed_rec_a.contains("<p>{item_b.title}</p>"));
    assert!(renamed_rec_a.contains("<p>{store_a.title}</p>"));
    assert!(renamed_rec_a.contains("<p>{store_b.title}</p>"));
    assert!(renamed_rec_a.contains("state title: text = \"actor\";"));
    assert!(renamed_rec_a.contains("<p>{title}</p>"));

    // Part 2 (Item B): Reverse capture (`step -> count`), nested local / lambda / loop capture
    // rejected via LSP without modifying buffers or definition targets, while disjoint-scope
    // and unshadowing renames succeed with exact post-rename definition targets!
    let capture_src = r#"app "CaptureLsp" {
  layout workspace;
  capability compute mutation(number) -> number;
  actor demo {
    uses compute;
    state count: number = 0;
    state offset: number = 10;
    state nums: list<number> = [1, 2, 3];
    derive mapped: list<number> = map(nums, n => n + offset);
    action add(step: number) {
      set count = count + step;
    }
    action nested(base: number) {
      let outer_val = await compute(base);
      if (base > 0) {
        let inner_val = await compute(outer_val);
        set count = outer_val + inner_val;
      }
    }
    action looped() {
      for item in nums limit 10 {
        set count = count + item + offset;
      }
    }
    action second(y: number) {
      set count = count + y;
    }
    action shadow(count: number) {
      set count = count + 1;
    }
    view {
      <p>{count}</p>
    }
  }
}
"#;
    let capture_policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "operations": {
    "compute": { "kind": "mutation", "input": "number", "output": "number", "binding": "cmp" }
  },
  "providers": { "cmp": { "transport": "json", "path": "/api/cmp" } },
  "actors": { "demo": { "reads": [], "uses": ["compute"] } }
}"#;
    let ws2 = TempWorkspace::new("item-b-capture-lsp");
    ws2.write("app.wodget", capture_src);
    ws2.write("policy.json", capture_policy);
    let uri2 = ws2.uri("app.wodget");

    let (step_l, step_c) = find_utf16_pos(capture_src, "add(step:");
    let (rhs_l, rhs_c) = find_utf16_pos(capture_src, "= count + step;");
    let (inner_l, inner_c) = find_utf16_pos(capture_src, "let inner_val =");
    let (lam_l, lam_c) = find_utf16_pos(capture_src, "n => n + offset");
    let (for_l, for_c) = find_utf16_pos(capture_src, "for item in");
    let (y_l, y_c) = find_utf16_pos(capture_src, "second(y:");
    let (shad_l, shad_c) = find_utf16_pos(capture_src, "shadow(count:");

    let mut srv2 = LspServer::new(LspConfig {
        workspace: Some(ws2.root.clone()),
    })
    .unwrap();
    let m2 = run_session(
        &mut srv2,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws2.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            // Baseline definition on RHS `count` and `step`
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": rhs_l, "character": rhs_c + 2 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": rhs_l, "character": rhs_c + "= count + ".len() as u32 }
                }
            }),
            // Reverse capture: rename `step` -> `count` -> MUST fail cleanly with INVALID_PARAMS!
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": step_l, "character": step_c + "add(".len() as u32 },
                    "newName": "count"
                }
            }),
            // Post-rejection definitions MUST remain identical!
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": rhs_l, "character": rhs_c + 2 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": rhs_l, "character": rhs_c + "= count + ".len() as u32 }
                }
            }),
            // Nested local capture (`inner_val` -> `outer_val`) -> rejected!
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": inner_l, "character": inner_c + "let ".len() as u32 },
                    "newName": "outer_val"
                }
            }),
            // Lambda capture (`n` -> `offset`) -> rejected!
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": lam_l, "character": lam_c },
                    "newName": "offset"
                }
            }),
            // Loop capture (`item` -> `offset`) -> rejected!
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": for_l, "character": for_c + "for ".len() as u32 },
                    "newName": "offset"
                }
            }),
            // Legal disjoint-scope rename: `second(y)` -> `step` -> SUCCEEDS!
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": y_l, "character": y_c + "second(".len() as u32 },
                    "newName": "step"
                }
            }),
            // Legal unshadowing rename: `shadow(count)` -> `delta` -> SUCCEEDS!
            json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": shad_l, "character": shad_c + "shadow(".len() as u32 },
                    "newName": "delta"
                }
            }),
        ],
    );

    // Rejections return INVALID_PARAMS with no `result` edits.
    for id in [4, 7, 8, 9] {
        let resp = response_by_id(&m2, id);
        assert_eq!(resp["error"]["code"], INVALID_PARAMS, "id {id}: {resp:#?}");
        assert!(resp.get("result").is_none());
    }
    // Definitions unchanged after rejected renames.
    assert_eq!(
        response_by_id(&m2, 2)["result"],
        response_by_id(&m2, 5)["result"]
    );
    assert_eq!(
        response_by_id(&m2, 3)["result"],
        response_by_id(&m2, 6)["result"]
    );

    // Apply both legal renames sequentially (disjoint `y -> step` then unshadowing `count -> delta`)
    // and check post-rename definition targets!
    let mut bufs2 = BTreeMap::from([(uri2.clone(), capture_src.to_owned())]);
    apply_lsp_workspace_edit(&response_by_id(&m2, 10)["result"], &mut bufs2);
    assert!(
        bufs2[&uri2].contains("action second(step: number) {\n      set count = count + step;")
    );

    let m2_step2 = run_session(
        &mut srv2,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": uri2, "version": 2 },
                    "contentChanges": [{ "text": bufs2[&uri2] }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": shad_l, "character": shad_c + "shadow(".len() as u32 },
                    "newName": "delta"
                }
            }),
        ],
    );
    apply_lsp_workspace_edit(&response_by_id(&m2_step2, 12)["result"], &mut bufs2);
    let final_src = &bufs2[&uri2];
    assert!(final_src.contains("action shadow(delta: number) {\n      set count = delta + 1;"));

    let (sec_decl_l, _) = find_utf16_pos(final_src, "action second(step: number)");
    let (sec_use_l, sec_use_c) = find_utf16_pos(
        final_src,
        "action second(step: number) {\n      set count = count + step;",
    );
    let (delta_decl_l, _) = find_utf16_pos(final_src, "action shadow(delta: number)");
    let (delta_use_l, delta_use_c) = find_utf16_pos(final_src, "= delta + 1;");

    let m2_post = run_session(
        &mut srv2,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": uri2, "version": 3 },
                    "contentChanges": [{ "text": final_src }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": {
                        "line": sec_use_l + 1,
                        "character": "      set count = count + ".len() as u32 + 1
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 14,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": uri2 },
                    "position": { "line": delta_use_l, "character": delta_use_c + 2 }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 15, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    let _ = sec_use_c;
    let sec_defs = response_by_id(&m2_post, 13)["result"].as_array().unwrap();
    assert_eq!(sec_defs.len(), 1);
    assert_eq!(
        sec_defs[0]["range"]["start"]["line"].as_u64().unwrap() as u32,
        sec_decl_l
    );
    let delta_defs = response_by_id(&m2_post, 14)["result"].as_array().unwrap();
    assert_eq!(delta_defs.len(), 1);
    assert_eq!(
        delta_defs[0]["range"]["start"]["line"].as_u64().unwrap() as u32,
        delta_decl_l
    );
}

#[test]
fn item5_missing_malformed_policy_and_library_only_workspace_via_lsp() {
    // 1. Syntactically valid ill-typed app without policy -> publishes POLICY_MISSING (not clean!),
    //    supplying valid policy via didOpen reveals the type error, fixing app clears diagnostics!
    let ill_typed = r#"app "IllTyped" {
  layout workspace;
  actor main {
    state count: number = "not_a_number";
    view { <p>{count}</p> }
  }
}
"#;
    let fixed_app = r#"app "IllTyped" {
  layout workspace;
  actor main {
    state count: number = 42;
    view { <p>{count}</p> }
  }
}
"#;
    let valid_policy = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "main": { "reads": [], "uses": [] } }
}"#;

    let ws = TempWorkspace::new("item5-missing-policy");
    ws.write("app.wodget", ill_typed);
    let app_uri = ws.uri("app.wodget");
    let policy_uri = ws.uri("policy.json");

    let mut srv = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let m1 = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
    );
    let d1 = latest_diags_for(&m1, &app_uri).expect("expected diagnostics on missing policy");
    assert!(
        d1.iter().any(|d| d["code"] == "POLICY_MISSING"),
        "expected POLICY_MISSING without policy, got {d1:#?}"
    );

    // Supply malformed policy first -> policy parse diagnostic published (not clean!).
    let m_bad = run_session(
        &mut srv,
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": policy_uri,
                    "languageId": "json",
                    "version": 1,
                    "text": "{ malformed"
                }
            }
        })],
    );
    assert!(
        latest_diags_for(&m_bad, &policy_uri).is_some_and(|d| !d.is_empty()),
        "malformed policy must publish diagnostics on policy.json: {m_bad:#?}"
    );

    // Replace with valid policy -> POLICY_MISSING gone and type error appears!
    let m2 = run_session(
        &mut srv,
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": policy_uri, "version": 2 },
                "contentChanges": [{ "text": valid_policy }]
            }
        })],
    );
    let d2 = latest_diags_for(&m2, &app_uri).expect("expected type error diagnostic");
    assert!(
        !d2.is_empty(),
        "type error must surface once policy is valid"
    );
    assert!(!d2.iter().any(|d| d["code"] == "POLICY_MISSING"));

    // Fix the app -> diagnostics clear cleanly to `[]`!
    let m3 = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 2 },
                    "contentChanges": [{ "text": fixed_app }]
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&m3, &app_uri).unwrap().is_empty(),
        "expected diagnostics to clear after fixing app: {m3:#?}"
    );

    // 2. Library-only workspace without policy -> clean (no spurious POLICY_MISSING).
    let ws_lib = TempWorkspace::new("item5-library-only");
    ws_lib.write("ui/badge.wodget", badge_module());
    let lib_uri = ws_lib.uri("ui/badge.wodget");
    let mut srv_lib = LspServer::new(LspConfig {
        workspace: Some(ws_lib.root.clone()),
    })
    .unwrap();
    let m_lib = run_session(
        &mut srv_lib,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_lib.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&m_lib, &lib_uri).is_none_or(|d| d.is_empty()),
        "library-only workspace must not emit POLICY_MISSING: {m_lib:#?}"
    );
}

#[test]
fn item7_same_title_code_actions_at_distinct_ranges_both_survive() {
    let dup_typo_app = r#"app "DupTypo" {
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
    let ws = TempWorkspace::new("item7-dedup");
    ws.write("app.wodget", dup_typo_app);
    ws.write("policy.json", policy);
    let app_uri = ws.uri("app.wodget");

    let (first_line, _) = find_utf16_pos(dup_typo_app, "resource r1: Res = fetch_item");
    let (second_line, _) = find_utf16_pos(dup_typo_app, "resource r2: Res = fetch_item");

    let mut srv = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let msgs = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "range": {
                        "start": { "line": first_line, "character": 0 },
                        "end": { "line": second_line, "character": 50 }
                    },
                    "context": { "diagnostics": [], "only": ["quickfix"] }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );

    let actions = response_by_id(&msgs, 2)["result"].as_array().unwrap();
    let replace_actions: Vec<&Value> = actions
        .iter()
        .filter(|a| a["title"].as_str() == Some("Replace `fetch_item` with `fetch_items`"))
        .collect();
    assert_eq!(
        replace_actions.len(),
        2,
        "both same-title code actions at distinct ranges must survive: {actions:#?}"
    );
    assert_ne!(
        replace_actions[0]["edit"]["changes"][&app_uri][0]["range"],
        replace_actions[1]["edit"]["changes"][&app_uri][0]["range"],
        "the two code actions must target distinct ranges"
    );

    // Apply ONLY the second edit to the buffer -> second `fetch_item` becomes `fetch_items`, first stays untouched!
    let mut buffers = BTreeMap::from([(app_uri.clone(), dup_typo_app.to_owned())]);
    apply_lsp_workspace_edit(&replace_actions[1]["edit"], &mut buffers);
    let after_second = &buffers[&app_uri];
    assert!(
        after_second.contains("resource r1: Res = fetch_item(Req { q: \"a\" });"),
        "first typo must remain untouched: {after_second}"
    );
    assert!(
        after_second.contains("resource r2: Res = fetch_items(Req { q: \"b\" });"),
        "second typo must be fixed: {after_second}"
    );
}

fn pad_source_to_exact_bytes(base: &str, target_bytes: usize) -> String {
    assert!(
        target_bytes >= base.len() + 4,
        "target_bytes ({target_bytes}) must exceed base.len() + 4 ({})",
        base.len() + 4
    );
    let mut out = String::with_capacity(target_bytes);
    out.push_str(base);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("// ");
    let remaining = target_bytes - out.len() - 1;
    out.extend(std::iter::repeat_n('x', remaining));
    out.push('\n');
    assert_eq!(out.len(), target_bytes);
    out
}

#[test]
fn round3_finding1_blocks_stale_edits_and_cross_file_desync_targets_with_recovery() {
    // Part A: Oversized change to an unformatted `.wodget` file desynchronizes it.
    // Formatting, prepareRename, rename, and codeAction must ALL fail cleanly with
    // DOCUMENT_DESYNCED (zero stale edits), while unrelated synchronized documents remain
    // usable. Verify recovery after full-text didChange AND after didClose + didOpen.
    let unformatted_app = r#"app "DesyncEditBlock" {
import { Badge } from "./ui/badge.wodget";
layout workspace;
data board {
message: text = "";
}
capability post writes board.message;
actor sender {
state count: number = 0;
state msg: text = "hi";
action send() {
set count = count + 1;
invoke post(msg);
}
view {
<section><Badge text={msg}></Badge><button on:click={send()}>Send</button></section>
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
    let ws = TempWorkspace::new("r3-f1-single");
    ws.write("app.wodget", unformatted_app);
    ws.write("ui/badge.wodget", badge_module());
    ws.write("policy.json", policy);
    let app_uri = ws.uri("app.wodget");
    let badge_uri = ws.uri("ui/badge.wodget");

    let (count_line, count_col) = find_utf16_pos(unformatted_app, "count: number");
    let (invoke_line, _) = find_utf16_pos(unformatted_app, "invoke post(msg)");
    let (badge_decl_line, badge_decl_col) = find_utf16_pos(badge_module(), "component Badge");

    let oversized_app = pad_source_to_exact_bytes(unformatted_app, source_file_bytes() + 1);

    let mut srv = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let desync_msgs = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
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
            }),
            // Oversized didChange (> 512 KiB) -> rejected & marks app.wodget desynced.
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 2 },
                    "contentChanges": [{ "text": oversized_app }]
                }
            }),
            // 1. formatting on desynced app.wodget -> MUST error (zero stale edits!)
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            // 2. prepareRename on desynced app.wodget -> MUST error
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/prepareRename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": count_line, "character": count_col + 1 }
                }
            }),
            // 3. rename on desynced app.wodget -> MUST error
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": count_line, "character": count_col + 1 },
                    "newName": "clicks"
                }
            }),
            // 4. codeAction on desynced app.wodget -> MUST error
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "range": {
                        "start": { "line": invoke_line, "character": 0 },
                        "end": { "line": invoke_line, "character": 20 }
                    },
                    "context": { "diagnostics": [], "only": ["quickfix"] }
                }
            }),
            // 5. Unrelated synchronized document `ui/badge.wodget` MUST remain usable!
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "textDocument/prepareRename",
                "params": {
                    "textDocument": { "uri": badge_uri },
                    "position": { "line": badge_decl_line, "character": badge_decl_col + "component ".len() as u32 + 1 }
                }
            }),
        ],
    );

    let alerts = show_messages(&desync_msgs);
    assert_eq!(
        alerts.len(),
        1,
        "expected FILE_TOO_LARGE alert: {alerts:#?}"
    );
    assert!(
        alerts[0]["params"]["message"]
            .as_str()
            .unwrap()
            .contains("FILE_TOO_LARGE")
    );

    for id in [2, 3, 4, 5] {
        let resp = response_by_id(&desync_msgs, id);
        assert!(
            resp.get("result").is_none(),
            "desynced request {id} must not return stale edits: {resp:#?}"
        );
        assert_eq!(
            resp["error"]["code"], REQUEST_FAILED,
            "desynced request {id} error: {resp:#?}"
        );
        let msg = resp["error"]["message"].as_str().unwrap();
        assert!(
            msg.contains("DOCUMENT_DESYNCED")
                && msg.contains("didChange")
                && msg.contains("didClose"),
            "desynced request {id} must explain resync: {msg}"
        );
    }
    // Unrelated synchronized `ui/badge.wodget` remained usable.
    assert_eq!(
        response_by_id(&desync_msgs, 6)["result"]["placeholder"],
        "Badge"
    );

    // Recovery 1: full-text didChange recovers `app.wodget`; codeAction + formatting succeed,
    // and applying returned edits to actual client buffers clears diagnostics and formats cleanly.
    let recovered_full = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 3 },
                    "contentChanges": [{ "text": unformatted_app }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "range": {
                        "start": { "line": invoke_line, "character": 0 },
                        "end": { "line": invoke_line, "character": 20 }
                    },
                    "context": { "diagnostics": [], "only": ["quickfix"] }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "textDocument/prepareRename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": count_line, "character": count_col + 1 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
        ],
    );
    assert!(show_messages(&recovered_full).is_empty());
    assert_eq!(
        response_by_id(&recovered_full, 8)["result"]["placeholder"],
        "count"
    );
    let ca_actions = response_by_id(&recovered_full, 7)["result"]
        .as_array()
        .unwrap();
    let uses_action = ca_actions
        .iter()
        .find(|a| a["title"].as_str().is_some_and(|t| t.contains("uses post")))
        .unwrap_or_else(|| panic!("expected uses quickfix after recovery: {ca_actions:#?}"));

    // Apply codeAction edit to client buffer and recheck via didChange -> diagnostics clear!
    let mut buffers = BTreeMap::from([(app_uri.clone(), unformatted_app.to_owned())]);
    apply_lsp_workspace_edit(&uses_action["edit"], &mut buffers);
    let after_uses_buf = buffers[&app_uri].clone();
    assert!(after_uses_buf.contains("uses post;"));

    // Also verify formatting edit applies cleanly to unformatted buffer.
    let fmt_edits = response_by_id(&recovered_full, 9)["result"]
        .as_array()
        .unwrap();
    assert_eq!(fmt_edits.len(), 1);
    let mut fmt_bufs = BTreeMap::from([(app_uri.clone(), unformatted_app.to_owned())]);
    apply_lsp_workspace_edit(
        &json!({ "changes": { &app_uri: fmt_edits } }),
        &mut fmt_bufs,
    );
    assert_ne!(fmt_bufs[&app_uri], unformatted_app);

    // Push uses-fixed buffer, then desync again, then recover via didClose + didOpen -> rename works!
    let (fixed_count_line, fixed_count_col) = find_utf16_pos(&after_uses_buf, "count: number");
    let close_reopen_msgs = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 4 },
                    "contentChanges": [{ "text": after_uses_buf }]
                }
            }),
            // Desync again with oversized change.
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 5 },
                    "contentChanges": [{ "text": oversized_app }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            // Recover via didClose + didOpen.
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": app_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": app_uri,
                        "languageId": "wodget",
                        "version": 6,
                        "text": after_uses_buf
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": fixed_count_line, "character": fixed_count_col + 1 },
                    "newName": "clicks"
                }
            }),
        ],
    );
    assert_eq!(
        response_by_id(&close_reopen_msgs, 10)["error"]["code"],
        REQUEST_FAILED
    );
    let rename_edit = &response_by_id(&close_reopen_msgs, 11)["result"];
    assert!(
        rename_edit["changes"].get(&app_uri).is_some(),
        "rename must succeed after didClose+didOpen recovery: {rename_edit:#?}"
    );
    let mut rename_bufs = BTreeMap::from([(app_uri.clone(), after_uses_buf)]);
    apply_lsp_workspace_edit(rename_edit, &mut rename_bufs);
    assert!(rename_bufs[&app_uri].contains("state clicks: number = 0;"));
    assert!(rename_bufs[&app_uri].contains("set clicks = clicks + 1;"));

    let recheck_renamed = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 7 },
                    "contentChanges": [{ "text": rename_bufs[&app_uri] }]
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 12, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&recheck_renamed, &app_uri)
            .unwrap()
            .is_empty(),
        "rechecked renamed buffer must be clean: {recheck_renamed:#?}"
    );

    // Part B: Cross-module rename target desync (`ui/badge.wodget` desynced while `app.wodget`
    // is synchronized). Cross-module rename of `Badge` MUST fail as a unit with ZERO partial
    // edits, while local rename of `count` in synchronized `app.wodget` still succeeds!
    let ws_cross = TempWorkspace::new("r3-f1-cross-module");
    ws_cross.write("app.wodget", multi_file_app());
    ws_cross.write("ui/badge.wodget", badge_module());
    ws_cross.write("policy.json", multi_file_policy());
    let cross_app_uri = ws_cross.uri("app.wodget");
    let cross_badge_uri = ws_cross.uri("ui/badge.wodget");
    let (badge_use_line, badge_use_col) = find_utf16_pos(multi_file_app(), "Badge text=");
    let (local_count_line, local_count_col) = find_utf16_pos(multi_file_app(), "count: number");
    let oversized_badge = pad_source_to_exact_bytes(badge_module(), source_file_bytes() + 1);

    let mut srv_cross = LspServer::new(LspConfig {
        workspace: Some(ws_cross.root.clone()),
    })
    .unwrap();
    let cross_msgs = run_session(
        &mut srv_cross,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_cross.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            // Desync ONLY `ui/badge.wodget`.
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": cross_badge_uri,
                        "languageId": "wodget",
                        "version": 1,
                        "text": oversized_badge
                    }
                }
            }),
            // Cross-module rename `Badge` -> `TagPill` from synchronized `app.wodget` -> MUST fail as a unit!
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": cross_app_uri },
                    "position": { "line": badge_use_line, "character": badge_use_col + 1 },
                    "newName": "TagPill"
                }
            }),
            // Local rename `count` -> `clicks` touching ONLY synchronized `app.wodget` -> SUCCEEDS!
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": cross_app_uri },
                    "position": { "line": local_count_line, "character": local_count_col + 1 },
                    "newName": "clicks"
                }
            }),
            // Recover `ui/badge.wodget` via didClose + didOpen -> cross-module rename now succeeds!
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": cross_badge_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": cross_badge_uri,
                        "languageId": "wodget",
                        "version": 2,
                        "text": badge_module()
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": cross_app_uri },
                    "position": { "line": badge_use_line, "character": badge_use_col + 1 },
                    "newName": "TagPill"
                }
            }),
        ],
    );

    let blocked_cross = response_by_id(&cross_msgs, 2);
    assert!(
        blocked_cross.get("result").is_none(),
        "cross-module rename with desynced target must return zero partial edits: {blocked_cross:#?}"
    );
    assert_eq!(blocked_cross["error"]["code"], REQUEST_FAILED);
    let blocked_msg = blocked_cross["error"]["message"].as_str().unwrap();
    assert!(
        blocked_msg.contains("DOCUMENT_DESYNCED") && blocked_msg.contains("ui/badge.wodget"),
        "expected desynced target name in error: {blocked_msg}"
    );
    assert!(
        response_by_id(&cross_msgs, 3)["result"]["changes"]
            .get(&cross_app_uri)
            .is_some(),
        "local rename in synchronized app.wodget must still work"
    );

    let recovered_cross_edit = &response_by_id(&cross_msgs, 4)["result"];
    let mut cross_bufs = BTreeMap::from([
        (cross_app_uri.clone(), multi_file_app().to_owned()),
        (cross_badge_uri.clone(), badge_module().to_owned()),
    ]);
    apply_lsp_workspace_edit(recovered_cross_edit, &mut cross_bufs);
    assert!(cross_bufs[&cross_app_uri].contains("<TagPill text={greeting}></TagPill>"));
    assert!(cross_bufs[&cross_badge_uri].contains("export component TagPill {"));
    let cross_recheck = run_session(
        &mut srv_cross,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": cross_badge_uri, "version": 3 },
                    "contentChanges": [{ "text": cross_bufs[&cross_badge_uri] }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": cross_app_uri, "version": 2 },
                    "contentChanges": [{ "text": cross_bufs[&cross_app_uri] }]
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 5, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&cross_recheck, &cross_app_uri)
            .unwrap()
            .is_empty(),
        "rechecked cross-module rename must diagnose cleanly: {cross_recheck:#?}"
    );

    // Part C: Cross-file flow.contract.json target desync from synchronized `app.wodget`.
    // The unsafe flow quickfix targeting desynced `flow.contract.json` MUST be suppressed in full,
    // while unrelated actions targeting ONLY synchronized `app.wodget` (e.g. `source.format`)
    // remain available. Full-text recovery restores the flow codeAction and applying it clears
    // FLOW_CONTRACT_VIOLATION.
    let unformatted_flow_app = r#"app "FlowDesync" {
layout workspace;
data board { message: text = ""; }
capability post writes board.message;
actor intake {
uses post;
state ssn: text = "";
action send() {
invoke post(ssn);
}
view {
<section><input input="ssn" bind:value={ssn} aria-label="Identifier"><button on:click={send()}>Send</button></section>
}
}
}
"#;
    let flow_policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "intake": { "reads": [], "uses": ["post"] } }
}"#;
    let flow_contract = r#"{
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
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": []
    }
  ]
}"#;

    let ws_flow = TempWorkspace::new("r3-f1-contract-target");
    ws_flow.write("app.wodget", unformatted_flow_app);
    ws_flow.write("policy.json", flow_policy);
    ws_flow.write("flow.contract.json", flow_contract);
    let f_app_uri = ws_flow.uri("app.wodget");
    let f_contract_uri = ws_flow.uri("flow.contract.json");
    let oversized_contract = pad_json_to_exact_bytes(flow_contract, MAX_OVERLAY_BYTES + 1);

    let mut srv_flow = LspServer::new(LspConfig {
        workspace: Some(ws_flow.root.clone()),
    })
    .unwrap();
    let f_init = run_session(
        &mut srv_flow,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_flow.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
    );
    let vio = latest_diags_for(&f_init, &f_app_uri)
        .unwrap()
        .iter()
        .find(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
        .expect("expected FLOW_CONTRACT_VIOLATION")
        .clone();

    let f_desync = run_session(
        &mut srv_flow,
        &[
            // Baseline: codeAction returns BOTH flow quickfix (editing flow.contract.json)
            // and source.format (editing app.wodget).
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": f_app_uri },
                    "range": vio["range"],
                    "context": { "diagnostics": [vio] }
                }
            }),
            // Desync flow.contract.json via oversized didOpen (> 4 MiB).
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": f_contract_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": oversized_contract
                    }
                }
            }),
            // codeAction on synchronized app.wodget MUST suppress the flow.contract.json action
            // in full while keeping the safe app.wodget source.format action!
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": f_app_uri },
                    "range": vio["range"],
                    "context": { "diagnostics": [vio] }
                }
            }),
            // formatting directly on desynced flow.contract.json MUST fail cleanly.
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": f_contract_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            // Recover flow.contract.json via full-text didChange -> flow codeAction returns!
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": f_contract_uri, "version": 2 },
                    "contentChanges": [{ "text": flow_contract }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": f_app_uri },
                    "range": vio["range"],
                    "context": { "diagnostics": [vio], "only": ["quickfix"] }
                }
            }),
        ],
    );

    let baseline_actions = response_by_id(&f_desync, 2)["result"].as_array().unwrap();
    assert!(
        baseline_actions
            .iter()
            .any(|a| a["edit"]["changes"].get(&f_contract_uri).is_some()),
        "baseline must include flow.contract.json codeAction: {baseline_actions:#?}"
    );
    let while_desynced_actions = response_by_id(&f_desync, 3)["result"].as_array().unwrap();
    assert!(
        !while_desynced_actions
            .iter()
            .any(|a| a["edit"]["changes"].get(&f_contract_uri).is_some()),
        "unsafe codeAction targeting desynced flow.contract.json must be suppressed in full: {while_desynced_actions:#?}"
    );
    assert!(
        while_desynced_actions
            .iter()
            .any(|a| a["kind"] == "source.format"
                && a["edit"]["changes"].get(&f_app_uri).is_some()),
        "safe action targeting only synchronized app.wodget must remain usable: {while_desynced_actions:#?}"
    );
    assert_eq!(
        response_by_id(&f_desync, 4)["error"]["code"],
        REQUEST_FAILED
    );

    let recovered_actions = response_by_id(&f_desync, 5)["result"].as_array().unwrap();
    let flow_fix = recovered_actions
        .iter()
        .find(|a| a["edit"]["changes"].get(&f_contract_uri).is_some())
        .expect("recovered flow.contract.json must restore flow codeAction");
    let mut f_bufs = BTreeMap::from([(f_contract_uri.clone(), flow_contract.to_owned())]);
    apply_lsp_workspace_edit(&flow_fix["edit"], &mut f_bufs);
    let f_recheck = run_session(
        &mut srv_flow,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": f_contract_uri, "version": 3 },
                    "contentChanges": [{ "text": f_bufs[&f_contract_uri] }]
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 6, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&f_recheck, &f_app_uri).unwrap().is_empty(),
        "applying recovered flow codeAction must clear FLOW_CONTRACT_VIOLATION: {f_recheck:#?}"
    );
}

#[test]
fn round3_finding5_aligns_json_limits_persisted_files_and_oversized_surfacing() {
    let two_mib = 2 * 1024 * 1024;
    let two_half_mib = (2 * 1024 + 512) * 1024;

    // -------------------------------------------------------------------------
    // 1. Real persisted valid 2 MiB `policy.json` (padded with JSON whitespace)
    //    Verify startup diagnostics, didOpen, didSave (with & without text),
    //    didClose, reopen, and full server restart; confirm policy is evaluated!
    // -------------------------------------------------------------------------
    let denying_policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": {
    "greeter": { "reads": [], "uses": [] },
    "reader": { "reads": ["board"], "uses": [] }
  }
}"#;
    let policy_2m_deny = pad_json_to_exact_bytes(denying_policy, two_mib);
    let policy_2m_allow = pad_json_to_exact_bytes(multi_file_policy(), two_mib);

    let ws_pol = TempWorkspace::new("r3-f5-policy-2m");
    ws_pol.write("app.wodget", multi_file_app());
    ws_pol.write("ui/badge.wodget", badge_module());
    ws_pol.write("policy.json", &policy_2m_deny);
    let pol_app_uri = ws_pol.uri("app.wodget");
    let pol_uri = ws_pol.uri("policy.json");

    let mut srv_pol = LspServer::new(LspConfig {
        workspace: Some(ws_pol.root.clone()),
    })
    .unwrap();
    let p_start = run_session(
        &mut srv_pol,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_pol.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
    );
    assert!(
        show_messages(&p_start).is_empty(),
        "2 MiB policy.json on disk must load cleanly at startup: {p_start:#?}"
    );
    let p_start_diags = latest_diags_for(&p_start, &pol_app_uri).unwrap();
    assert!(
        !p_start_diags.iter().any(|d| d["code"] == "POLICY_MISSING"),
        "2 MiB policy.json must be discovered, not treated as missing: {p_start_diags:#?}"
    );
    assert!(
        !p_start_diags.is_empty(),
        "2 MiB denying policy must actually evaluate and flag greeter using `post`: {p_start_diags:#?}"
    );

    // didOpen (2 MiB deny) -> didSave WITH text (2 MiB allow -> clean!)
    let p_open_save = run_session(
        &mut srv_pol,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": pol_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": policy_2m_deny
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": {
                    "textDocument": { "uri": pol_uri },
                    "text": policy_2m_allow
                }
            }),
        ],
    );
    assert!(show_messages(&p_open_save).is_empty());
    assert!(
        latest_diags_for(&p_open_save, &pol_app_uri)
            .unwrap()
            .is_empty(),
        "2 MiB didSave(with text) allowing `post` must clear policy diagnostic: {p_open_save:#?}"
    );

    // Write 2 MiB deny to disk -> didSave WITHOUT text -> didClose -> reopen (allow)
    ws_pol.write("policy.json", &policy_2m_deny);
    let p_disk_cycle = run_session(
        &mut srv_pol,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": { "textDocument": { "uri": pol_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": pol_uri } }
            }),
        ],
    );
    assert!(
        show_messages(&p_disk_cycle).is_empty(),
        "2 MiB policy didSave(without text) and didClose must not hit 512 KiB limit: {p_disk_cycle:#?}"
    );
    let p_after_close = latest_diags_for(&p_disk_cycle, &pol_app_uri).unwrap();
    assert!(
        !p_after_close.is_empty() && !p_after_close.iter().any(|d| d["code"] == "POLICY_MISSING"),
        "2 MiB disk policy must still be evaluated after didSave(None)+didClose: {p_after_close:#?}"
    );

    // Reopen with 2 MiB allow -> clean; then persist 2 MiB allow and restart server!
    let p_reopen = run_session(
        &mut srv_pol,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": pol_uri,
                        "languageId": "json",
                        "version": 2,
                        "text": policy_2m_allow
                    }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(show_messages(&p_reopen).is_empty());
    assert!(
        latest_diags_for(&p_reopen, &pol_app_uri)
            .unwrap()
            .is_empty()
    );

    ws_pol.write("policy.json", &policy_2m_allow);
    let mut srv_pol_restart = LspServer::new(LspConfig {
        workspace: Some(ws_pol.root.clone()),
    })
    .unwrap();
    let p_restart = run_session(
        &mut srv_pol_restart,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_pol.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(show_messages(&p_restart).is_empty());
    assert!(
        latest_diags_for(&p_restart, &pol_app_uri).is_none_or(|d| d.is_empty()),
        "restarted server with 2 MiB allow policy must diagnose cleanly: {p_restart:#?}"
    );

    // -------------------------------------------------------------------------
    // 2. Real persisted valid `flow.contract.json` (> 512 KiB under default
    //    limits, plus full 2 MiB, alternate filenames, exact 4 MiB, 4 MiB + 1,
    //    and aggregate overlay rejection/recovery under raised flow_contract_bytes).
    // -------------------------------------------------------------------------
    let leak_app = multi_file_app().replace("text(count)", "name");
    let benign_contract = r#"{
  "schema_version": 2,
  "nodes": [],
  "edges": [],
  "restrictions": []
}"#;
    let contract_768k_violate = pad_json_to_exact_bytes(multi_file_contract(), 768 * 1024);
    let contract_2m_violate = pad_json_to_exact_bytes(multi_file_contract(), two_mib);
    let contract_2m_benign = pad_json_to_exact_bytes(benign_contract, two_mib);

    // 2a. Under default CompilerLimits (flow_contract_bytes = 1 MiB, source_file_bytes = 512 KiB):
    //     - A 768 KiB (> 512 KiB) persisted flow.contract.json loads and evaluates cleanly!
    //     - A 2 MiB persisted flow.contract.json is NOT silently skipped: it loads and surfaces
    //       the compiler's explicit FLOW_CONTRACT_INVALID byte-budget diagnostic on the contract!
    {
        let ws_def = TempWorkspace::new("r3-f5-default-limits-contract");
        ws_def.write("app.wodget", &leak_app);
        ws_def.write("ui/badge.wodget", badge_module());
        ws_def.write("policy.json", multi_file_policy());
        ws_def.write("flow.contract.json", &contract_768k_violate);
        let def_app_uri = ws_def.uri("app.wodget");
        let def_fc_uri = ws_def.uri("flow.contract.json");

        let mut srv_def = LspServer::new(LspConfig {
            workspace: Some(ws_def.root.clone()),
        })
        .unwrap();
        let def_768 = run_session(
            &mut srv_def,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "rootUri": ws_def.root_uri(), "capabilities": {} }
                }),
                json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
                json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
                json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
            ],
        );
        assert!(show_messages(&def_768).is_empty());
        assert!(
            latest_diags_for(&def_768, &def_app_uri)
                .unwrap()
                .iter()
                .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION"),
            "768 KiB flow.contract.json must load past 512 KiB source cap under default limits: {def_768:#?}"
        );

        ws_def.write("flow.contract.json", &contract_2m_violate);
        let mut srv_def_2m = LspServer::new(LspConfig {
            workspace: Some(ws_def.root.clone()),
        })
        .unwrap();
        let def_2m = run_session(
            &mut srv_def_2m,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "rootUri": ws_def.root_uri(), "capabilities": {} }
                }),
                json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
                json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
                json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
            ],
        );
        let def_2m_fc_diags = latest_diags_for(&def_2m, &def_fc_uri)
            .expect("2 MiB contract under default 1 MiB flow_contract_bytes must publish explicit diagnostic");
        assert!(
            def_2m_fc_diags
                .iter()
                .any(|d| d["code"] == "FLOW_CONTRACT_INVALID"),
            "expected FLOW_CONTRACT_INVALID under default 1 MiB flow_contract_bytes: {def_2m_fc_diags:#?}"
        );
    }

    // 2b. With `--limit flow_contract_bytes=4194304` (matching the 4 MiB JSON limit),
    //     exercise full 2 MiB & exact 4 MiB persisted flow.contract.json (and alternate
    //     filenames `app-policy.json` / `app.contract.json`), confirming rules actually evaluate,
    //     plus 4 MiB + 1 oversized surfacing and aggregate 4 MiB overlay rejection & recovery!
    let mut contract_4m_limits = CompilerLimits::default();
    contract_4m_limits
        .set("flow_contract_bytes", MAX_OVERLAY_BYTES as u64)
        .unwrap();
    contract_4m_limits.run(|| {
    let ws_fc = TempWorkspace::new("r3-f5-contract-2m");
    ws_fc.write("app.wodget", &leak_app);
    ws_fc.write("ui/badge.wodget", badge_module());
    ws_fc.write("policy.json", multi_file_policy());
    ws_fc.write("flow.contract.json", &contract_2m_violate);
    let fc_app_uri = ws_fc.uri("app.wodget");
    let fc_uri = ws_fc.uri("flow.contract.json");

    let mut srv_fc = LspServer::new(LspConfig {
        workspace: Some(ws_fc.root.clone()),
    })
    .unwrap();
    let fc_start = run_session(
        &mut srv_fc,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_fc.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
    );
    assert!(show_messages(&fc_start).is_empty());
    assert!(
        latest_diags_for(&fc_start, &fc_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION"),
        "2 MiB flow.contract.json must be discovered and evaluated at startup: {fc_start:#?}"
    );

    // didOpen (2 MiB violate) -> didSave WITH text (2 MiB benign -> clears violation!)
    let fc_save_text = run_session(
        &mut srv_fc,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": fc_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": contract_2m_violate
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": {
                    "textDocument": { "uri": fc_uri },
                    "text": contract_2m_benign
                }
            }),
        ],
    );
    assert!(show_messages(&fc_save_text).is_empty());
    assert!(
        latest_diags_for(&fc_save_text, &fc_app_uri)
            .unwrap()
            .is_empty()
    );

    // didSave WITHOUT text (reads 2 MiB violating disk file) -> didClose -> reopen -> restart
    let fc_disk_reopen = run_session(
        &mut srv_fc,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": { "textDocument": { "uri": fc_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": fc_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": fc_uri,
                        "languageId": "json",
                        "version": 2,
                        "text": contract_2m_violate
                    }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(show_messages(&fc_disk_reopen).is_empty());
    assert!(
        latest_diags_for(&fc_disk_reopen, &fc_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
    );

    // Fresh server restart with 2 MiB persisted flow.contract.json
    let ws_fc_check = LspWorkspace::from_dir(&ws_fc.root).unwrap();
    assert!(ws_fc_check.disk_limit_errors().is_empty());
    assert_eq!(
        ws_fc_check.engine().snapshot().flow_contract_path(),
        Some("flow.contract.json")
    );
    let mut srv_fc_restart = LspServer::new(LspConfig {
        workspace: Some(ws_fc.root.clone()),
    })
    .unwrap();
    let fc_restart = run_session(
        &mut srv_fc_restart,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_fc.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(show_messages(&fc_restart).is_empty());
    assert!(
        latest_diags_for(&fc_restart, &fc_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
    );

    // Recognized alternate filenames (`app-policy.json` and `app.contract.json`) at 2 MiB!
    let ws_alt = TempWorkspace::new("r3-f5-alt-names-2m");
    ws_alt.write("app.wodget", &leak_app);
    ws_alt.write("ui/badge.wodget", badge_module());
    ws_alt.write("app-policy.json", &policy_2m_allow);
    ws_alt.write("app.contract.json", &contract_2m_violate);
    let alt_app_uri = ws_alt.uri("app.wodget");
    let alt_pol_uri = ws_alt.uri("app-policy.json");
    let alt_fc_uri = ws_alt.uri("app.contract.json");

    let mut srv_alt = LspServer::new(LspConfig {
        workspace: Some(ws_alt.root.clone()),
    })
    .unwrap();
    let alt_msgs = run_session(
        &mut srv_alt,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_alt.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": alt_fc_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": contract_2m_benign
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": alt_fc_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": { "textDocument": { "uri": alt_pol_uri } }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        show_messages(&alt_msgs).is_empty(),
        "2 MiB alternate policy/contract filenames must work across startup/open/save/close: {alt_msgs:#?}"
    );
    let alt_diags = latest_diags_for(&alt_msgs, &alt_app_uri).unwrap();
    assert!(!alt_diags.iter().any(|d| d["code"] == "POLICY_MISSING"));
    assert!(
        alt_diags
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION"),
        "closing benign overlay on 2 MiB app.contract.json must restore disk violation: {alt_diags:#?}"
    );

    // -------------------------------------------------------------------------
    // 3. Exact 4 MiB JSON limit, 4 MiB + 1 rejection & explicit surfacing on
    //    startup / didSave(text) / didSave(None) / didClose, zero retained
    //    discarded overlays, and external deletion recovery!
    // -------------------------------------------------------------------------
    let contract_exact_4m = pad_json_to_exact_bytes(multi_file_contract(), MAX_OVERLAY_BYTES);
    let contract_over_4m = pad_json_to_exact_bytes(multi_file_contract(), MAX_OVERLAY_BYTES + 1);

    let ws_lim = TempWorkspace::new("r3-f5-exact-and-over-4m");
    ws_lim.write("app.wodget", &leak_app);
    ws_lim.write("ui/badge.wodget", badge_module());
    ws_lim.write("policy.json", multi_file_policy());
    ws_lim.write("flow.contract.json", &contract_exact_4m);
    let lim_app_uri = ws_lim.uri("app.wodget");
    let lim_pol_uri = ws_lim.uri("policy.json");
    let lim_fc_uri = ws_lim.uri("flow.contract.json");

    // Exact 4 MiB on disk -> startup, didOpen, didSave(None), didClose all succeed!
    let mut srv_exact = LspServer::new(LspConfig {
        workspace: Some(ws_lim.root.clone()),
    })
    .unwrap();
    let exact_msgs = run_session(
        &mut srv_exact,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_lim.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": lim_fc_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": contract_exact_4m
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": { "textDocument": { "uri": lim_fc_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": lim_fc_uri } }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        show_messages(&exact_msgs).is_empty(),
        "exact 4 MiB flow.contract.json must succeed across startup/open/save/close: {exact_msgs:#?}"
    );
    assert!(
        latest_diags_for(&exact_msgs, &lim_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
    );

    // 4 MiB + 1 on disk -> startup explicitly publishes FILE_TOO_LARGE diagnostic + showMessage!
    ws_lim.write("flow.contract.json", &contract_over_4m);
    let mut srv_over = LspServer::new(LspConfig {
        workspace: Some(ws_lim.root.clone()),
    })
    .unwrap();
    let over_start = run_session(
        &mut srv_over,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_lim.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
    );
    assert!(
        !show_messages(&over_start).is_empty(),
        "startup with 4 MiB + 1 contract must emit visible alert: {over_start:#?}"
    );
    let over_fc_diags = latest_diags_for(&over_start, &lim_fc_uri)
        .expect("startup must publish FILE_TOO_LARGE diagnostic on oversized flow.contract.json");
    assert!(
        over_fc_diags.iter().any(|d| d["code"] == "FILE_TOO_LARGE"),
        "expected FILE_TOO_LARGE on oversized flow.contract.json, got {over_fc_diags:#?}"
    );

    // Open a valid small overlay (clears FILE_TOO_LARGE, evaluates FLOW_CONTRACT_VIOLATION),
    // reject didSave(with text = 4 MiB + 1) without corrupting the valid overlay,
    // then didClose against oversized disk file -> clears discarded overlay (frees full 4 MiB
    // overlay budget!) and surfaces FILE_TOO_LARGE again instead of retaining the old overlay!
    let policy_exact_4m = pad_json_to_exact_bytes(multi_file_policy(), MAX_OVERLAY_BYTES);
    let over_lifecycle = run_session(
        &mut srv_over,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": lim_fc_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": multi_file_contract()
                    }
                }
            }),
            // Oversized didSave WITH text -> rejected without corrupting valid overlay!
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": {
                    "textDocument": { "uri": lim_fc_uri },
                    "text": contract_over_4m
                }
            }),
            // didClose while disk is still 4 MiB + 1 -> MUST discard overlay (not retain it!)
            // and surface FILE_TOO_LARGE diagnostic + showMessage!
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": lim_fc_uri } }
            }),
            // Prove discarded overlay was NOT retained: opening a full 4 MiB policy overlay succeeds!
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": lim_pol_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": policy_exact_4m
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": lim_pol_uri } }
            }),
        ],
    );
    let over_alerts = show_messages(&over_lifecycle);
    assert_eq!(
        over_alerts.len(),
        2,
        "expected alerts ONLY for oversized didSave(text) and oversized didClose (not 4 MiB policy didOpen!): {over_alerts:#?}"
    );
    assert!(
        latest_diags_for(&over_lifecycle, &lim_fc_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FILE_TOO_LARGE"),
        "didClose against oversized disk contract must publish FILE_TOO_LARGE"
    );
    assert!(
        latest_diags_for(&over_lifecycle, &lim_app_uri)
            .unwrap()
            .is_empty(),
        "didClose against oversized disk contract must NOT retain stale contract overlay"
    );

    // Also verify didSave WITHOUT text when disk contract is 4 MiB + 1 clears stale valid
    // overlay and surfaces FILE_TOO_LARGE, and external deletion + didClose clears FILE_TOO_LARGE!
    let over_save_none = run_session(
        &mut srv_over,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": lim_fc_uri,
                        "languageId": "json",
                        "version": 2,
                        "text": multi_file_contract()
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": { "textDocument": { "uri": lim_fc_uri } }
            }),
        ],
    );
    assert_eq!(show_messages(&over_save_none).len(), 1);
    assert!(
        latest_diags_for(&over_save_none, &lim_fc_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FILE_TOO_LARGE")
    );
    assert!(
        latest_diags_for(&over_save_none, &lim_app_uri)
            .unwrap()
            .is_empty(),
        "didSave(without text) against oversized disk contract must clear stale valid contract"
    );

    // External deletion + didClose clears FILE_TOO_LARGE cleanly.
    fs::remove_file(ws_lim.root.join("flow.contract.json")).unwrap();
    let after_del = run_session(
        &mut srv_over,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": lim_fc_uri } }
            }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(show_messages(&after_del).is_empty());
    assert!(
        latest_diags_for(&after_del, &lim_fc_uri)
            .unwrap()
            .is_empty(),
        "external deletion + didClose must clear FILE_TOO_LARGE: {after_del:#?}"
    );

    // -------------------------------------------------------------------------
    // 4. Aggregate 4 MiB overlay rejection & recovery (separate from per-file
    //    4 MiB disk discovery: TWO persisted 2.5 MiB JSON files load cleanly
    //    at startup, opening both simultaneously rejects with OVERLAY_BUDGET_EXCEEDED,
    //    closing the first lets the second open cleanly!).
    // -------------------------------------------------------------------------
    let policy_2_5m = pad_json_to_exact_bytes(multi_file_policy(), two_half_mib);
    let contract_2_5m = pad_json_to_exact_bytes(multi_file_contract(), two_half_mib);
    let ws_agg = TempWorkspace::new("r3-f5-aggregate-overlay");
    ws_agg.write("app.wodget", &leak_app);
    ws_agg.write("ui/badge.wodget", badge_module());
    ws_agg.write("policy.json", &policy_2_5m);
    ws_agg.write("flow.contract.json", &contract_2_5m);
    let agg_app_uri = ws_agg.uri("app.wodget");
    let agg_pol_uri = ws_agg.uri("policy.json");
    let agg_fc_uri = ws_agg.uri("flow.contract.json");

    let mut srv_agg = LspServer::new(LspConfig {
        workspace: Some(ws_agg.root.clone()),
    })
    .unwrap();
    let agg_msgs = run_session(
        &mut srv_agg,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_agg.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            // Open 2.5 MiB policy -> succeeds.
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": agg_pol_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": policy_2_5m
                    }
                }
            }),
            // Open 2.5 MiB contract while 2.5 MiB policy is open -> 5 MiB > 4 MiB -> OVERLAY_BUDGET_EXCEEDED!
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": agg_fc_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": contract_2_5m
                    }
                }
            }),
            // Close policy to free budget -> opening 2.5 MiB contract now succeeds!
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": agg_pol_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": agg_fc_uri,
                        "languageId": "json",
                        "version": 2,
                        "text": contract_2_5m
                    }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    let agg_alerts = show_messages(&agg_msgs);
    assert_eq!(agg_alerts.len(), 1, "agg_alerts: {agg_alerts:#?}");
    assert!(
        agg_alerts[0]["params"]["message"]
            .as_str()
            .unwrap()
            .contains("OVERLAY_BUDGET_EXCEEDED")
    );
    assert!(
        latest_diags_for(&agg_msgs, &agg_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION"),
        "both 2.5 MiB persisted files must remain evaluated cleanly"
    );
    });

    // -------------------------------------------------------------------------
    // 5. Oversized `.wodget` source control (> 512 KiB): rejected without
    //    corrupting last consistent snapshot, and surfaced on startup!
    // -------------------------------------------------------------------------
    let ws_src = TempWorkspace::new("r3-f5-oversized-source");
    ws_src.write("app.wodget", multi_file_app());
    ws_src.write("ui/badge.wodget", badge_module());
    ws_src.write("policy.json", multi_file_policy());
    let src_app_uri = ws_src.uri("app.wodget");
    let oversized_src = pad_source_to_exact_bytes(multi_file_app(), source_file_bytes() + 1);
    let (post_line, post_col) = find_utf16_pos(multi_file_app(), "post writes");

    let mut srv_src = LspServer::new(LspConfig {
        workspace: Some(ws_src.root.clone()),
    })
    .unwrap();
    let src_msgs = run_session(
        &mut srv_src,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_src.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": src_app_uri,
                        "languageId": "wodget",
                        "version": 1,
                        "text": multi_file_app()
                    }
                }
            }),
            // Oversized didSave WITH text (> 512 KiB) -> rejected with FILE_TOO_LARGE,
            // last consistent snapshot stays intact (hover on `post` still resolves!).
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": {
                    "textDocument": { "uri": src_app_uri },
                    "text": oversized_src
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": src_app_uri },
                    "position": { "line": post_line, "character": post_col + 1 }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    let src_alerts = show_messages(&src_msgs);
    assert_eq!(src_alerts.len(), 1);
    assert!(
        src_alerts[0]["params"]["message"]
            .as_str()
            .unwrap()
            .contains("FILE_TOO_LARGE")
    );
    assert!(
        response_by_id(&src_msgs, 2)["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("writes board.message"),
        "rejected oversized source save must not corrupt last consistent snapshot"
    );

    // Persisted oversized `.wodget` on disk -> startup explicitly publishes FILE_TOO_LARGE!
    ws_src.write("app.wodget", &oversized_src);
    let mut srv_src_restart = LspServer::new(LspConfig {
        workspace: Some(ws_src.root.clone()),
    })
    .unwrap();
    let src_restart = run_session(
        &mut srv_src_restart,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_src.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&src_restart, &src_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FILE_TOO_LARGE"),
        "oversized persisted .wodget must surface FILE_TOO_LARGE on startup: {src_restart:#?}"
    );
}

#[test]
fn round3_finding3_missing_uses_code_action_syntax_aware_fixtures() {
    let policy_two_actors = r#"{
  "schema_version": 3,
  "data": {
    "board": { "fields": { "message": "text" } },
    "audit": { "fields": { "note": "text" } }
  },
  "capabilities": {
    "post": { "store": "board", "field": "message" },
    "log_audit": { "store": "audit", "field": "note" }
  },
  "actors": {
    "first": { "reads": [], "uses": [] },
    "second": { "reads": [], "uses": ["post", "log_audit"] }
  }
}"#;

    // Case 1: Comments and strings containing `uses`, braces `{ }`, and semicolons `;`.
    let tricky_comments_strings = r#"app "CommentsStringsUses" {
  layout workspace;
  data board { message: text = ""; }
  data audit { note: text = ""; }
  capability post writes board.message;
  capability log_audit writes audit.note;
  // actor decoy { uses fake; }
  actor first {
    // uses decoy_a; { }
    state note: text = "uses fake; { }";
    view { <p>{note}</p> }
  }
  actor second {
    // uses post; { fake };
    state bait: text = "uses post; { }";
    action send() {
      invoke post(bait);
    }
    view { <button on:click={send()}>Send</button> }
  }
}
"#;

    // Case 2: Two actors on one line (only `second` must receive `uses post;`).
    let two_actors_one_line = r#"app "TwoActorsOneLine" {
  layout workspace;
  data board { message: text = ""; }
  data audit { note: text = ""; }
  capability post writes board.message;
  capability log_audit writes audit.note;
  actor first { view { <p>ok</p> } } actor second { state msg: text = "hi"; action send() { invoke post(msg); } view { <button on:click={send()}>Go</button> } }
}
"#;

    // Case 3: Existing grant list (`uses log_audit;` with comment & string decoys).
    let existing_grant_list = r#"app "ExistingGrantList" {
  layout workspace;
  data board { message: text = ""; }
  data audit { note: text = ""; }
  capability post writes board.message;
  capability log_audit writes audit.note;
  actor first { view { <p>ok</p> } }
  actor second {
    // uses decoy;
    uses log_audit;
    state msg: text = "uses fake; ;";
    action send() {
      invoke log_audit(msg);
      invoke post(msg);
    }
    view { <button on:click={send()}>Go</button> }
  }
}
"#;

    // Case 4: CRLF line endings (`\r\n`) preserved cleanly.
    let crlf_fixture = tricky_comments_strings.replace('\n', "\r\n");

    let run_fix_case = |label: &str, src: &str, expect_crlf: bool| -> String {
        let ws = TempWorkspace::new(&format!("r3-f3-{label}"));
        ws.write("app.wodget", src);
        ws.write("policy.json", policy_two_actors);
        let app_uri = ws.uri("app.wodget");
        let (inv_line, _) = find_utf16_pos(src, "invoke post(");

        let mut srv = LspServer::new(LspConfig {
            workspace: Some(ws.root.clone()),
        })
        .unwrap();
        let msgs = run_session(
            &mut srv,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "rootUri": ws.root_uri(), "capabilities": {} }
                }),
                json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "textDocument/codeAction",
                    "params": {
                        "textDocument": { "uri": app_uri },
                        "range": {
                            "start": { "line": inv_line, "character": 0 },
                            "end": { "line": inv_line, "character": 200 }
                        },
                        "context": { "diagnostics": [], "only": ["quickfix"] }
                    }
                }),
            ],
        );
        let actions = response_by_id(&msgs, 2)["result"].as_array().unwrap();
        let fix = actions
            .iter()
            .find(|a| {
                a["title"]
                    .as_str()
                    .is_some_and(|t| t.contains("post") && t.contains("second"))
            })
            .unwrap_or_else(|| {
                panic!("case `{label}`: expected `post` quickfix for `second`, got {actions:#?}")
            });

        let mut bufs = BTreeMap::from([(app_uri.clone(), src.to_owned())]);
        apply_lsp_workspace_edit(&fix["edit"], &mut bufs);
        let updated = bufs[&app_uri].clone();

        if expect_crlf {
            assert!(
                !updated.replace("\r\n", "").contains('\n'),
                "case `{label}` must preserve CRLF line endings: {updated:?}"
            );
        }

        // Push updated buffer via didChange and confirm diagnostics clear cleanly!
        let recheck = run_session(
            &mut srv,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/didChange",
                    "params": {
                        "textDocument": { "uri": app_uri, "version": 2 },
                        "contentChanges": [{ "text": updated }]
                    }
                }),
                json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
                json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
            ],
        );
        assert!(
            latest_diags_for(&recheck, &app_uri).unwrap().is_empty(),
            "case `{label}` must clear diagnostics cleanly after applying LSP codeAction: {recheck:#?}"
        );
        updated
    };

    let fixed_comments = run_fix_case("comments-strings", tricky_comments_strings, false);
    assert!(fixed_comments.contains("// uses post; { fake };"));
    assert!(fixed_comments.contains("state bait: text = \"uses post; { }\";"));
    assert!(fixed_comments.contains("actor first {\n    // uses decoy_a; { }"));

    let fixed_one_line = run_fix_case("two-actors-one-line", two_actors_one_line, false);
    assert!(fixed_one_line.contains("actor first { view { <p>ok</p> } }"));
    assert!(fixed_one_line.contains("actor second { uses post;"));

    let fixed_existing = run_fix_case("existing-grant", existing_grant_list, false);
    assert!(fixed_existing.contains("uses log_audit, post;"));
    assert!(fixed_existing.contains("// uses decoy;"));
    assert!(fixed_existing.contains("state msg: text = \"uses fake; ;\";"));

    let fixed_crlf = run_fix_case("crlf", &crlf_fixture, true);
    assert!(fixed_crlf.contains("uses post;\r\n"));

    // Case 5: Duplicate grant suppressed (actor already declares `uses post;`, policy omits `post`).
    let already_has_uses = r#"app "DuplicateSuppressed" {
  layout workspace;
  data board { message: text = ""; }
  capability post writes board.message;
  actor second {
    uses post;
    state msg: text = "hi";
    action send() {
      invoke post(msg);
    }
    view { <button on:click={send()}>Go</button> }
  }
}
"#;
    let policy_omitting_post = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "message": "text" } } },
  "capabilities": { "post": { "store": "board", "field": "message" } },
  "actors": { "second": { "reads": [], "uses": [] } }
}"#;
    let ws_dup = TempWorkspace::new("r3-f3-dup-suppressed");
    ws_dup.write("app.wodget", already_has_uses);
    ws_dup.write("policy.json", policy_omitting_post);
    let dup_uri = ws_dup.uri("app.wodget");
    let (dup_line, _) = find_utf16_pos(already_has_uses, "uses post;");
    let (dup_inv_line, _) = find_utf16_pos(already_has_uses, "invoke post(msg)");

    let mut srv_dup = LspServer::new(LspConfig {
        workspace: Some(ws_dup.root.clone()),
    })
    .unwrap();
    let dup_msgs = run_session(
        &mut srv_dup,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_dup.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": dup_uri },
                    "range": {
                        "start": { "line": dup_line, "character": 0 },
                        "end": { "line": dup_inv_line, "character": 40 }
                    },
                    "context": { "diagnostics": [], "only": ["quickfix"] }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    let dup_actions = response_by_id(&dup_msgs, 2)["result"].as_array().unwrap();
    assert!(
        !dup_actions.iter().any(|a| {
            a["title"]
                .as_str()
                .is_some_and(|t| t.contains("uses") && t.contains("post"))
        }),
        "duplicate `uses post` quickfix must be suppressed when actor already has `uses post;`: {dup_actions:#?}"
    );
}

#[test]
fn round4_finding1_closing_oversized_source_invalidates_stale_copy_blocks_dependent_edits_and_recovers()
 {
    // -------------------------------------------------------------------------
    // Part A: `.wodget` suffix with default `source_file_bytes()` limit.
    // Open valid module -> externally replace on disk with over-limit content
    // at shifted token offsets -> didClose -> verify old declaration unavailable,
    // FILE_TOO_LARGE remains visible, cross-file rename from synchronized app
    // fails cleanly with zero workspace edit, direct formatting/codeAction on
    // unavailable module fail with zero stale edits, unrelated synchronized file
    // formatting still works, and restoring valid shifted content + reopening
    // clears FILE_TOO_LARGE and enables a clean cross-file rename & relink.
    // -------------------------------------------------------------------------
    let unformatted_badge = "module {\nexport component Badge {\nprop text: text;\nview {\n<span class=\"badge\">{text}</span>\n}\n}\n}\n";
    let unformatted_other = "module {\nexport component OtherChip {\nprop label: text;\nview {\n<em>{label}</em>\n}\n}\n}\n";

    let ws = TempWorkspace::new("r4-f1-wodget");
    ws.write("app.wodget", multi_file_app());
    ws.write("ui/badge.wodget", unformatted_badge);
    ws.write("other.wodget", unformatted_other);
    ws.write("policy.json", multi_file_policy());

    let app_uri = ws.uri("app.wodget");
    let badge_uri = ws.uri("ui/badge.wodget");
    let other_uri = ws.uri("other.wodget");
    let (badge_use_line, badge_use_col) = find_utf16_pos(multi_file_app(), "Badge text=");

    let mut srv = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();

    // Baseline: definition & documentSymbol resolve `Badge` in `ui/badge.wodget`.
    let baseline = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": badge_uri,
                        "languageId": "wodget",
                        "version": 1,
                        "text": unformatted_badge
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": badge_use_line, "character": badge_use_col + 1 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/documentSymbol",
                "params": { "textDocument": { "uri": badge_uri } }
            }),
        ],
    );
    let base_defs = response_by_id(&baseline, 2)["result"].as_array().unwrap();
    assert_eq!(base_defs.len(), 1);
    assert_eq!(base_defs[0]["uri"], badge_uri);
    let base_syms = response_by_id(&baseline, 3)["result"].as_array().unwrap();
    assert!(base_syms.iter().any(|s| s["name"] == "Badge"));

    // Externally replace `ui/badge.wodget` on disk with over-limit content at DIFFERENT token
    // offsets (leading comments shift every token), then close it.
    let shifted_oversized_badge = format!(
        "// shifted line 1\n// shifted line 2\n{}",
        pad_source_to_exact_bytes(unformatted_badge, source_file_bytes() + 1)
    );
    assert!(shifted_oversized_badge.len() > source_file_bytes());
    ws.write("ui/badge.wodget", &shifted_oversized_badge);

    let after_close = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": badge_uri } }
            }),
            // 1. Old declaration must be unavailable across definition, documentSymbol, workspace/symbol.
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": badge_use_line, "character": badge_use_col + 1 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "textDocument/documentSymbol",
                "params": { "textDocument": { "uri": badge_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "workspace/symbol",
                "params": { "query": "Badge" }
            }),
            // 2. Cross-file prepareRename & rename from synchronized app.wodget -> MUST error with zero edits!
            json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "textDocument/prepareRename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": badge_use_line, "character": badge_use_col + 1 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 14,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": badge_use_line, "character": badge_use_col + 1 },
                    "newName": "TagPill"
                }
            }),
            // 3. Direct formatting & codeAction on unavailable module -> MUST error with zero stale edits!
            json!({
                "jsonrpc": "2.0",
                "id": 15,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": badge_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 16,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": badge_uri },
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 5, "character": 0 }
                    },
                    "context": { "diagnostics": [] }
                }
            }),
            // 4. Unrelated synchronized file formatting MUST still work!
            json!({
                "jsonrpc": "2.0",
                "id": 17,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": other_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
        ],
    );

    // FILE_TOO_LARGE alert and diagnostic remain visible on ui/badge.wodget.
    let close_alerts = show_messages(&after_close);
    assert!(
        close_alerts.iter().any(|m| {
            m["params"]["message"]
                .as_str()
                .is_some_and(|s| s.contains("FILE_TOO_LARGE"))
        }),
        "expected FILE_TOO_LARGE showMessage on didClose: {close_alerts:#?}"
    );
    let badge_diags = latest_diags_for(&after_close, &badge_uri)
        .expect("expected publishDiagnostics for oversized ui/badge.wodget");
    assert!(
        badge_diags.iter().any(|d| d["code"] == "FILE_TOO_LARGE"),
        "expected FILE_TOO_LARGE diagnostic on ui/badge.wodget: {badge_diags:#?}"
    );

    // Old declaration is completely unavailable.
    assert!(
        response_by_id(&after_close, 10)["result"]
            .as_array()
            .unwrap()
            .is_empty(),
        "stale definition must not resolve after oversized didClose"
    );
    assert!(
        response_by_id(&after_close, 11)["result"]
            .as_array()
            .unwrap()
            .is_empty(),
        "stale documentSymbol must not appear for unavailable module"
    );
    assert!(
        !response_by_id(&after_close, 12)["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["location"]["uri"] == badge_uri),
        "stale workspace/symbol must not expose unavailable module"
    );

    // prepareRename, rename (from app), formatting (on badge), and codeAction (on badge) ALL fail cleanly.
    for id in [13, 14, 15, 16] {
        let resp = response_by_id(&after_close, id);
        assert!(
            resp.get("result").is_none(),
            "request {id} must return NO stale/partial edit: {resp:#?}"
        );
        assert_eq!(resp["error"]["code"], REQUEST_FAILED);
        let msg = resp["error"]["message"].as_str().unwrap();
        assert!(
            msg.contains("FILE_TOO_LARGE") && msg.contains("ui/badge.wodget"),
            "request {id} error must explain FILE_TOO_LARGE and unavailable module: {msg}"
        );
    }

    // Unrelated synchronized `other.wodget` still formats cleanly!
    let other_fmt = response_by_id(&after_close, 17)["result"]
        .as_array()
        .expect("unrelated synchronized file formatting must succeed");
    assert_eq!(other_fmt.len(), 1);
    let mut other_bufs = BTreeMap::from([(other_uri.clone(), unformatted_other.to_owned())]);
    apply_lsp_workspace_edit(
        &json!({ "changes": { &other_uri: other_fmt } }),
        &mut other_bufs,
    );
    assert!(
        other_bufs[&other_uri].contains("  export component OtherChip {"),
        "formatted other.wodget: {}",
        other_bufs[&other_uri]
    );

    // Restore valid content to `ui/badge.wodget` at shifted offsets, reopen, confirm
    // FILE_TOO_LARGE clears, apply cross-file rename to current client buffers, and relink!
    let restored_badge = format!("// restored valid badge\n// line 2\n{}", badge_module());
    ws.write("ui/badge.wodget", &restored_badge);

    let recovered = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": badge_uri,
                        "languageId": "wodget",
                        "version": 2,
                        "text": restored_badge
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": badge_use_line, "character": badge_use_col + 1 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 21,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": app_uri },
                    "position": { "line": badge_use_line, "character": badge_use_col + 1 },
                    "newName": "TagPill"
                }
            }),
        ],
    );
    assert!(show_messages(&recovered).is_empty());
    assert!(
        latest_diags_for(&recovered, &badge_uri).unwrap().is_empty(),
        "FILE_TOO_LARGE must clear after valid reopen: {recovered:#?}"
    );
    let rec_defs = response_by_id(&recovered, 20)["result"].as_array().unwrap();
    assert_eq!(rec_defs.len(), 1);
    assert_eq!(rec_defs[0]["uri"], badge_uri);
    // Shifted by 2 comment lines: `export component Badge` is now on 0-based line 3!
    assert_eq!(rec_defs[0]["range"]["start"]["line"], 3);

    let rename_edit = &response_by_id(&recovered, 21)["result"];
    let mut bufs = BTreeMap::from([
        (app_uri.clone(), multi_file_app().to_owned()),
        (badge_uri.clone(), restored_badge.clone()),
    ]);
    apply_lsp_workspace_edit(rename_edit, &mut bufs);
    assert!(bufs[&app_uri].contains("import { TagPill } from \"./ui/badge.wodget\";"));
    assert!(bufs[&app_uri].contains("<TagPill text={greeting}></TagPill>"));
    assert!(
        bufs[&badge_uri]
            .contains("// restored valid badge\n// line 2\nmodule {\n  export component TagPill {")
    );

    // Push renamed buffers and confirm clean diagnostics + compiler module relink!
    let rechecked = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": badge_uri, "version": 3 },
                    "contentChanges": [{ "text": bufs[&badge_uri] }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": app_uri, "version": 2 },
                    "contentChanges": [{ "text": bufs[&app_uri] }]
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 22, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(latest_diags_for(&rechecked, &app_uri).unwrap().is_empty());
    assert!(latest_diags_for(&rechecked, &badge_uri).unwrap().is_empty());

    let link_sources = BTreeMap::from([
        ("app.wodget".to_owned(), bufs[&app_uri].clone()),
        ("ui/badge.wodget".to_owned(), bufs[&badge_uri].clone()),
    ]);
    let linked = modules::link("app.wodget", &link_sources).expect("renamed .wodget must relink");
    let policy = Policy::from_json(multi_file_policy()).unwrap();
    linked
        .check_profile(&policy, Profile::Uix1)
        .expect("renamed .wodget must type/policy check cleanly");

    // -------------------------------------------------------------------------
    // Part B: `.ifc` suffix with a custom `CompilerLimits::source_file_bytes` (2048 bytes),
    // PLUS reverse-direction guard (unavailable importer blocks exported rename in module).
    // -------------------------------------------------------------------------
    let custom_source_limit = 2048usize;
    let mut custom_limits = CompilerLimits::default();
    custom_limits
        .set("source_file_bytes", custom_source_limit as u64)
        .unwrap();
    let app_ifc = multi_file_app().replace("./ui/badge.wodget", "./ui/badge.ifc");
    let ws_ifc = TempWorkspace::new("r4-f1-ifc-custom-limit");
    ws_ifc.write("app.ifc", &app_ifc);
    ws_ifc.write("ui/badge.ifc", unformatted_badge);
    ws_ifc.write("other.ifc", unformatted_other);
    ws_ifc.write("policy.json", multi_file_policy());

    let app_ifc_uri = ws_ifc.uri("app.ifc");
    let badge_ifc_uri = ws_ifc.uri("ui/badge.ifc");
    let other_ifc_uri = ws_ifc.uri("other.ifc");
    let (ifc_badge_line, ifc_badge_col) = find_utf16_pos(&app_ifc, "Badge text=");

    let mut srv_ifc = custom_limits
        .run(|| {
            LspServer::new(LspConfig {
                workspace: Some(ws_ifc.root.clone()),
            })
        })
        .unwrap();

    // Open `ui/badge.ifc`, then replace on disk with 2049 bytes (> 2048 custom limit,
    // well below default 512 KiB!) at shifted offsets, and close it.
    let _ = run_session(
        &mut srv_ifc,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_ifc.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": badge_ifc_uri,
                        "languageId": "wodget",
                        "version": 1,
                        "text": unformatted_badge
                    }
                }
            }),
        ],
    );

    let over_custom_ifc = pad_source_to_exact_bytes(
        &format!("// shifted ifc\n{unformatted_badge}"),
        custom_source_limit + 1,
    );
    assert_eq!(over_custom_ifc.len(), 2049);
    ws_ifc.write("ui/badge.ifc", &over_custom_ifc);

    let ifc_closed = run_session(
        &mut srv_ifc,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": badge_ifc_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": { "uri": app_ifc_uri },
                    "position": { "line": ifc_badge_line, "character": ifc_badge_col + 1 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": app_ifc_uri },
                    "position": { "line": ifc_badge_line, "character": ifc_badge_col + 1 },
                    "newName": "Pill"
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": badge_ifc_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": { "uri": badge_ifc_uri },
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 5, "character": 0 }
                    },
                    "context": { "diagnostics": [] }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": other_ifc_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
        ],
    );
    assert!(
        latest_diags_for(&ifc_closed, &badge_ifc_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FILE_TOO_LARGE"),
        "custom 2048-byte limit must trigger FILE_TOO_LARGE on ui/badge.ifc: {ifc_closed:#?}"
    );
    assert!(
        response_by_id(&ifc_closed, 2)["result"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for id in [3, 4, 5] {
        let resp = response_by_id(&ifc_closed, id);
        assert!(resp.get("result").is_none());
        assert_eq!(resp["error"]["code"], REQUEST_FAILED);
        assert!(
            resp["error"]["message"]
                .as_str()
                .unwrap()
                .contains("FILE_TOO_LARGE")
        );
    }
    assert_eq!(
        response_by_id(&ifc_closed, 6)["result"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "unrelated .ifc formatting must continue working during failure"
    );

    // Restore valid shifted `.ifc` content, resync via didClose (reloading from disk!),
    // confirm FILE_TOO_LARGE clears, rename across `.ifc` files, and relink.
    let restored_ifc_badge = format!("// valid shifted ifc\n{}", badge_module());
    ws_ifc.write("ui/badge.ifc", &restored_ifc_badge);
    let ifc_recovered = run_session(
        &mut srv_ifc,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": badge_ifc_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": app_ifc_uri },
                    "position": { "line": ifc_badge_line, "character": ifc_badge_col + 1 },
                    "newName": "Pill"
                }
            }),
        ],
    );
    assert!(
        latest_diags_for(&ifc_recovered, &badge_ifc_uri)
            .unwrap()
            .is_empty()
    );
    let mut ifc_bufs = BTreeMap::from([
        (app_ifc_uri.clone(), app_ifc.clone()),
        (badge_ifc_uri.clone(), restored_ifc_badge.clone()),
    ]);
    apply_lsp_workspace_edit(&response_by_id(&ifc_recovered, 7)["result"], &mut ifc_bufs);
    assert!(ifc_bufs[&app_ifc_uri].contains("<Pill text={greeting}></Pill>"));
    assert!(ifc_bufs[&badge_ifc_uri].contains("export component Pill {"));

    let ifc_link = custom_limits.run(|| {
        modules::link(
            "app.ifc",
            &BTreeMap::from([
                ("app.ifc".to_owned(), ifc_bufs[&app_ifc_uri].clone()),
                ("ui/badge.ifc".to_owned(), ifc_bufs[&badge_ifc_uri].clone()),
            ]),
        )
    });
    if let Err(err) = ifc_link {
        panic!("renamed .ifc must relink: {err:?}");
    }

    // Reverse direction: make `app.ifc` oversized on disk & close it, then confirm
    // renaming exported `Badge` from synchronized `ui/badge.ifc` is ALSO rejected!
    let over_app_ifc = pad_source_to_exact_bytes(&app_ifc, custom_source_limit + 1);
    ws_ifc.write("app.ifc", &over_app_ifc);
    let (badge_decl_line, badge_decl_col) = find_utf16_pos(&restored_ifc_badge, "Badge {");
    let reverse_blocked = run_session(
        &mut srv_ifc,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": app_ifc_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": badge_ifc_uri },
                    "position": { "line": badge_decl_line, "character": badge_decl_col + 1 },
                    "newName": "Chip"
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 9, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    let rev_resp = response_by_id(&reverse_blocked, 8);
    assert!(
        rev_resp.get("result").is_none(),
        "export rename while importer is unavailable must not produce partial edits: {rev_resp:#?}"
    );
    assert_eq!(rev_resp["error"]["code"], REQUEST_FAILED);
    assert!(
        rev_resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("app.ifc")
    );
}

#[test]
fn round4_finding2_rejects_duplicate_json_keys_in_lsp_formatting_and_formats_valid_controls_idempotently()
 {
    let ws = TempWorkspace::new("r4-f2-dup-json-lsp");
    ws.write("app.wodget", multi_file_app());
    ws.write("ui/badge.wodget", badge_module());
    ws.write("policy.json", multi_file_policy());
    ws.write("flow.contract.json", multi_file_contract());
    let pol_uri = ws.uri("policy.json");
    let fc_uri = ws.uri("flow.contract.json");

    let mut srv = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();
    let _ = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
    );

    // Duplicate-key cases for policy.json:
    // 1. Top-level duplicate with conflicting values
    // 2. Nested duplicate with conflicting values
    // 3. Equivalent escaped key spelling ("schema_version" vs "schema_\u0076ersion")
    // 4. Object inside an array (in nested custom metadata/list)
    let dup_policies: &[(&str, &str)] = &[
        (
            "top-level-conflict",
            r#"{"schema_version": 2, "schema_version": 3, "data": {"board": {"fields": {"message": "text"}}}, "capabilities": {"post": {"store": "board", "field": "message"}}, "actors": {"greeter": {"reads": [], "uses": ["post"]}, "reader": {"reads": ["board"], "uses": []}}}"#,
        ),
        (
            "nested-conflict",
            r#"{"schema_version": 3, "data": {"board": {"fields": {"message": "text", "message": "number"}}}, "capabilities": {"post": {"store": "board", "field": "message"}}, "actors": {"greeter": {"reads": [], "uses": ["post"]}, "reader": {"reads": ["board"], "uses": []}}}"#,
        ),
        (
            "escaped-key-spelling",
            r#"{"schema_version": 3, "schema_\u0076ersion": 3, "data": {"board": {"fields": {"message": "text"}}}, "capabilities": {"post": {"store": "board", "field": "message"}}, "actors": {"greeter": {"reads": [], "uses": ["post"]}, "reader": {"reads": ["board"], "uses": []}}}"#,
        ),
        (
            "object-inside-array",
            r#"{"schema_version": 3, "data": {"board": {"fields": {"message": "text"}}}, "capabilities": {"post": {"store": "board", "field": "message"}}, "actors": {"greeter": {"reads": [{"k": 1, "k": 2}], "uses": ["post"]}, "reader": {"reads": ["board"], "uses": []}}}"#,
        ),
    ];

    let mut req_id = 10i64;
    for (label, raw) in dup_policies {
        req_id += 1;
        let msgs = run_session(
            &mut srv,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/didOpen",
                    "params": {
                        "textDocument": {
                            "uri": pol_uri,
                            "languageId": "json",
                            "version": req_id,
                            "text": raw
                        }
                    }
                }),
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "method": "textDocument/formatting",
                    "params": {
                        "textDocument": { "uri": pol_uri },
                        "options": { "tabSize": 2, "insertSpaces": true }
                    }
                }),
            ],
        );
        let resp = response_by_id(&msgs, req_id);
        assert!(
            resp.get("result").is_none(),
            "policy duplicate case `{label}` must return NO formatting edit: {resp:#?}"
        );
        assert_eq!(resp["error"]["code"], REQUEST_FAILED);
        let msg = resp["error"]["message"].as_str().unwrap().to_lowercase();
        assert!(
            msg.contains("duplicate"),
            "policy duplicate case `{label}` error must report duplicate key: {msg}"
        );
        let pol_diags = latest_diags_for(&msgs, &pol_uri)
            .unwrap_or_else(|| panic!("expected diagnostic for policy duplicate case `{label}`"));
        assert!(
            !pol_diags.is_empty(),
            "policy duplicate case `{label}` must publish diagnostic: {pol_diags:#?}"
        );
    }

    // Duplicate-key cases for flow.contract.json:
    let dup_contracts: &[(&str, &str)] = &[
        (
            "top-level-conflict",
            r#"{"schema_version": 1, "schema_version": 2, "nodes": [], "edges": [], "restrictions": []}"#,
        ),
        (
            "nested-conflict",
            r#"{"schema_version": 2, "nodes": [{"id": "n", "kind": "source", "endpoint": {"kind": "user_input", "kind": "storage", "input": "actor:greeter/name", "field_path": []}}], "edges": [], "restrictions": []}"#,
        ),
        (
            "escaped-key-spelling",
            r#"{"schema_version": 2, "nodes": [], "\u006eodes": [], "edges": [], "restrictions": []}"#,
        ),
        (
            "object-inside-array",
            r#"{"schema_version": 2, "nodes": [{"id": "name", "id": "other", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:greeter/name", "field_path": []}}], "edges": [], "restrictions": []}"#,
        ),
    ];

    for (label, raw) in dup_contracts {
        req_id += 1;
        let msgs = run_session(
            &mut srv,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/didOpen",
                    "params": {
                        "textDocument": {
                            "uri": fc_uri,
                            "languageId": "json",
                            "version": req_id,
                            "text": raw
                        }
                    }
                }),
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "method": "textDocument/formatting",
                    "params": {
                        "textDocument": { "uri": fc_uri },
                        "options": { "tabSize": 2, "insertSpaces": true }
                    }
                }),
            ],
        );
        let resp = response_by_id(&msgs, req_id);
        assert!(
            resp.get("result").is_none(),
            "contract duplicate case `{label}` must return NO formatting edit: {resp:#?}"
        );
        assert_eq!(resp["error"]["code"], REQUEST_FAILED);
        let msg = resp["error"]["message"].as_str().unwrap().to_lowercase();
        assert!(
            msg.contains("duplicate"),
            "contract duplicate case `{label}` error must report duplicate key: {msg}"
        );
        let fc_diags = latest_diags_for(&msgs, &fc_uri)
            .unwrap_or_else(|| panic!("expected diagnostic for contract duplicate case `{label}`"));
        assert!(
            !fc_diags.is_empty(),
            "contract duplicate case `{label}` must publish diagnostic: {fc_diags:#?}"
        );
    }

    // Valid controls: format twice -> idempotent, unchanged values, accepted by compiler readers!
    let compact_policy = r#"{"schema_version":3,"data":{"board":{"fields":{"message":"text"}}},"capabilities":{"post":{"store":"board","field":"message"}},"actors":{"greeter":{"reads":[],"uses":["post"]},"reader":{"reads":["board"],"uses":[]}}}"#;
    let compact_contract = r#"{"schema_version":2,"nodes":[{"id":"name","kind":"source","endpoint":{"kind":"user_input","input":"actor:greeter/name","field_path":[]}},{"id":"board_message","kind":"sink","endpoint":{"kind":"capability_argument","capability":"post","field_path":[]}}],"edges":[{"id":"name_stays_off_board","from":"name","to":"board_message","label":"forbid"}],"restrictions":[]}"#;

    let fmt1 = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": pol_uri, "version": 100 },
                    "contentChanges": [{ "text": compact_policy }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": fc_uri, "version": 100 },
                    "contentChanges": [{ "text": compact_contract }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 101,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": pol_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 102,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": fc_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
        ],
    );

    let pol_edits = response_by_id(&fmt1, 101)["result"].as_array().unwrap();
    let fc_edits = response_by_id(&fmt1, 102)["result"].as_array().unwrap();
    assert_eq!(pol_edits.len(), 1);
    assert_eq!(fc_edits.len(), 1);

    let mut bufs = BTreeMap::from([
        (pol_uri.clone(), compact_policy.to_owned()),
        (fc_uri.clone(), compact_contract.to_owned()),
    ]);
    apply_lsp_workspace_edit(
        &json!({ "changes": { &pol_uri: pol_edits, &fc_uri: fc_edits } }),
        &mut bufs,
    );
    let formatted_policy = bufs[&pol_uri].clone();
    let formatted_contract = bufs[&fc_uri].clone();

    // Values unchanged and accepted by compiler readers.
    assert_eq!(
        serde_json::from_str::<Value>(&formatted_policy).unwrap(),
        serde_json::from_str::<Value>(compact_policy).unwrap()
    );
    assert_eq!(
        serde_json::from_str::<Value>(&formatted_contract).unwrap(),
        serde_json::from_str::<Value>(compact_contract).unwrap()
    );
    assert!(Policy::from_json(&formatted_policy).is_ok());
    assert!(flow_contract::parse(&formatted_contract).is_ok());

    // Format a second time -> idempotent (zero edits)!
    let fmt2 = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": pol_uri, "version": 101 },
                    "contentChanges": [{ "text": formatted_policy }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": fc_uri, "version": 101 },
                    "contentChanges": [{ "text": formatted_contract }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 103,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": pol_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 104,
                "method": "textDocument/formatting",
                "params": {
                    "textDocument": { "uri": fc_uri },
                    "options": { "tabSize": 2, "insertSpaces": true }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 105, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        response_by_id(&fmt2, 103)["result"]
            .as_array()
            .unwrap()
            .is_empty(),
        "second policy format must be idempotent"
    );
    assert!(
        response_by_id(&fmt2, 104)["result"]
            .as_array()
            .unwrap()
            .is_empty(),
        "second contract format must be idempotent"
    );
}

#[test]
fn round4_finding3_preserves_actual_uri_of_unsaved_alternate_configuration_files() {
    // Start with NO persisted configuration on disk! Only app.wodget (with a representable
    // flow from `name` -> `post` capability) and ui/badge.wodget.
    let leak_app = multi_file_app().replace(
        "invoke post(\"Count is \" + text(count));",
        "invoke post(name);",
    );
    let ws = TempWorkspace::new("r4-f3-unsaved-alt-cfg");
    ws.write("app.wodget", &leak_app);
    ws.write("ui/badge.wodget", badge_module());

    let app_uri = ws.uri("app.wodget");
    let alt_pol_uri = ws.uri("config/app-policy.json");
    let alt_fc_uri = ws.uri("config/app.contract.json");
    let second_fc_uri = ws.uri("config/other.contract.json");
    let default_pol_uri = ws.uri("policy.json");
    let default_fc_uri = ws.uri("flow.contract.json");

    let mut srv = LspServer::new(LspConfig {
        workspace: Some(ws.root.clone()),
    })
    .unwrap();

    // 1. Open unsaved `config/app-policy.json` with a JSON syntax error -> diagnostic MUST
    //    be published on EXACT `alt_pol_uri`, NEVER `policy.json`!
    let step1 = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": alt_pol_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": "{ broken policy json"
                    }
                }
            }),
        ],
    );
    let pol_err_diags = latest_diags_for(&step1, &alt_pol_uri)
        .expect("JSON error must be published on exact config/app-policy.json URI");
    assert!(
        !pol_err_diags.is_empty(),
        "expected JSON error diagnostic on config/app-policy.json: {pol_err_diags:#?}"
    );
    assert!(
        latest_diags_for(&step1, &default_pol_uri).is_none(),
        "default policy.json URI must NOT receive diagnostics for config/app-policy.json"
    );

    // 2. Fix `config/app-policy.json` -> clear notification uses exact `alt_pol_uri`.
    //    Open unsaved `config/app.contract.json` with a JSON syntax error -> diagnostic uses
    //    exact `alt_fc_uri`, NEVER `flow.contract.json`!
    let step2 = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": alt_pol_uri, "version": 2 },
                    "contentChanges": [{ "text": multi_file_policy() }]
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": alt_fc_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": "{ broken contract json"
                    }
                }
            }),
        ],
    );
    assert!(
        latest_diags_for(&step2, &alt_pol_uri).unwrap().is_empty(),
        "fixing config/app-policy.json must publish clear notification to exact URI"
    );
    let fc_err_diags = latest_diags_for(&step2, &alt_fc_uri)
        .expect("JSON error must be published on exact config/app.contract.json URI");
    assert!(!fc_err_diags.is_empty());
    assert!(
        latest_diags_for(&step2, &default_fc_uri).is_none(),
        "default flow.contract.json URI must NOT receive diagnostics for config/app.contract.json"
    );

    let allow_only_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "name",
      "kind": "source",
      "endpoint": {"kind": "user_input", "input": "actor:greeter/name", "field_path": []}
    }
  ],
  "edges": [],
  "restrictions": [
    {"id": "confine_name", "from": "name", "label": "allow_only", "allow": []}
  ]
}"#;

    // 3. Fix `config/app.contract.json` with an `allow_only` rule -> clear notification uses exact
    //    `alt_fc_uri`, FLOW_CONTRACT_VIOLATION stays on `app.wodget`, and codeAction targets
    //    ONLY `alt_fc_uri`!
    let step3_fix = run_session(
        &mut srv,
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": alt_fc_uri, "version": 2 },
                "contentChanges": [{ "text": allow_only_contract }]
            }
        })],
    );
    assert!(
        latest_diags_for(&step3_fix, &alt_fc_uri)
            .unwrap()
            .is_empty(),
        "fixing config/app.contract.json must clear diagnostics on exact URI"
    );
    assert!(latest_diags_for(&step3_fix, &default_fc_uri).is_none());
    let app_diags = latest_diags_for(&step3_fix, &app_uri).unwrap();
    let vio_diag = app_diags
        .iter()
        .find(|d| d["code"] == "FLOW_CONTRACT_VIOLATION")
        .unwrap_or_else(|| {
            panic!("expected FLOW_CONTRACT_VIOLATION on app.wodget: {app_diags:#?}")
        });

    let step3 = run_session(
        &mut srv,
        &[json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": app_uri },
                "range": vio_diag["range"],
                "context": { "diagnostics": [vio_diag], "only": ["quickfix"] }
            }
        })],
    );

    let actions = response_by_id(&step3, 2)["result"].as_array().unwrap();
    let allow_action = actions
        .iter()
        .find(|a| {
            a["edit"]["changes"]
                .as_object()
                .is_some_and(|m| m.contains_key(&alt_fc_uri))
        })
        .unwrap_or_else(|| {
            panic!("expected flow quickfix targeting `{alt_fc_uri}`, got: {actions:#?}")
        });
    let change_map = allow_action["edit"]["changes"].as_object().unwrap();
    assert_eq!(
        change_map.len(),
        1,
        "flow quickfix must target ONLY config/app.contract.json: {change_map:#?}"
    );
    assert!(change_map.contains_key(&alt_fc_uri));
    assert!(!change_map.contains_key(&default_fc_uri));
    assert!(!change_map.contains_key(&default_pol_uri));

    // Apply edit to the unsaved `config/app.contract.json` draft, recheck rule passes!
    let mut draft_bufs = BTreeMap::from([(alt_fc_uri.clone(), allow_only_contract.to_owned())]);
    apply_lsp_workspace_edit(&allow_action["edit"], &mut draft_bufs);
    let fixed_alt_contract = draft_bufs[&alt_fc_uri].clone();
    assert!(flow_contract::parse(&fixed_alt_contract).is_ok());

    let step4 = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": alt_fc_uri, "version": 3 },
                    "contentChanges": [{ "text": fixed_alt_contract }]
                }
            }),
            // 4. Second alternate contract buffer: open and close `config/other.contract.json`
            //    -> MUST NOT clear active `config/app.contract.json`!
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": second_fc_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": multi_file_contract()
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": second_fc_uri } }
            }),
        ],
    );
    assert!(
        latest_diags_for(&step4, &app_uri).unwrap().is_empty(),
        "applying quickfix to config/app.contract.json and closing unrelated second contract must keep app clean: {step4:#?}"
    );
    // Neither default filename was created on disk!
    assert!(!ws.root.join("policy.json").exists());
    assert!(!ws.root.join("flow.contract.json").exists());

    // 5. Save and reopen `config/app-policy.json` and `config/app.contract.json` (with
    //    forbidding contract) -> persisted config takes effect cleanly!
    ws.write("config/app-policy.json", multi_file_policy());
    ws.write("config/app.contract.json", multi_file_contract());
    let step5 = run_session(
        &mut srv,
        &[
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": {
                    "textDocument": { "uri": alt_pol_uri },
                    "text": multi_file_policy()
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": {
                    "textDocument": { "uri": alt_fc_uri },
                    "text": multi_file_contract()
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": alt_pol_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": alt_fc_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": alt_fc_uri,
                        "languageId": "json",
                        "version": 4,
                        "text": multi_file_contract()
                    }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&step5, &app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "FLOW_CONTRACT_VIOLATION"),
        "saved & reopened config/app.contract.json must remain active: {step5:#?}"
    );
    assert!(!ws.root.join("policy.json").exists());
    assert!(!ws.root.join("flow.contract.json").exists());

    // 6. Discard without saving: fresh workspace with NO persisted config -> open unsaved
    //    broken `config/app-policy.json` -> didClose without saving -> error clears on exact
    //    URI and workspace reverts to POLICY_MISSING!
    let ws_discard = TempWorkspace::new("r4-f3-discard-unsaved");
    ws_discard.write("app.wodget", multi_file_app());
    ws_discard.write("ui/badge.wodget", badge_module());
    let disc_app_uri = ws_discard.uri("app.wodget");
    let disc_pol_uri = ws_discard.uri("config/app-policy.json");
    let mut srv_disc = LspServer::new(LspConfig {
        workspace: Some(ws_discard.root.clone()),
    })
    .unwrap();
    let disc_msgs = run_session(
        &mut srv_disc,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_discard.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": disc_pol_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": "{ broken unsaved policy"
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": disc_pol_uri } }
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&disc_msgs, &disc_pol_uri)
            .unwrap()
            .is_empty(),
        "discarding unsaved config/app-policy.json must clear diagnostic on exact URI"
    );
    assert!(
        latest_diags_for(&disc_msgs, &disc_app_uri)
            .unwrap()
            .iter()
            .any(|d| d["code"] == "POLICY_MISSING"),
        "discarding unsaved policy must restore absence of policy"
    );

    // 7. Existing persisted configuration retention: with persisted `policy.json`,
    //    opening and closing an unrelated `config/other-policy.json` must NOT disturb
    //    the active persisted `policy.json`!
    let ws_persisted = TempWorkspace::new("r4-f3-persisted-retention");
    ws_persisted.write("app.wodget", multi_file_app());
    ws_persisted.write("ui/badge.wodget", badge_module());
    ws_persisted.write("policy.json", multi_file_policy());
    let p_app_uri = ws_persisted.uri("app.wodget");
    let p_other_pol_uri = ws_persisted.uri("config/other-policy.json");
    let (p_post_line, p_post_col) = find_utf16_pos(multi_file_app(), "post writes");
    let mut srv_persisted = LspServer::new(LspConfig {
        workspace: Some(ws_persisted.root.clone()),
    })
    .unwrap();
    let persisted_msgs = run_session(
        &mut srv_persisted,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": ws_persisted.root_uri(), "capabilities": {} }
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": p_other_pol_uri,
                        "languageId": "json",
                        "version": 1,
                        "text": "{ broken unrelated alternate"
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": p_other_pol_uri } }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": p_app_uri },
                    "position": { "line": p_post_line, "character": p_post_col + 1 }
                }
            }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
        ],
    );
    assert!(
        latest_diags_for(&persisted_msgs, &p_app_uri).is_none_or(Vec::is_empty),
        "opening and closing unrelated alternate policy must not disturb persisted policy.json: {persisted_msgs:#?}"
    );
    assert!(
        response_by_id(&persisted_msgs, 2)["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|md| md.contains("writes board.message")),
        "persisted policy.json must remain active after closing unrelated alternate buffer"
    );
}

#[test]
fn round4_finding5_surfaces_workspace_file_limit_at_exact_boundary_and_blocks_partial_rename() {
    // -------------------------------------------------------------------------
    // Part A: Exact 1,024 eligible files (including nested dirs, config files
    // near the boundary, and ignored files/dirs alphabetically AFTER the limit)
    // MUST initialize cleanly and navigate (`definition`) to the last indexed module!
    // -------------------------------------------------------------------------
    let ws = TempWorkspace::new("r4-f5-boundary");
    let last_mod_rel = "z_nested/mod_last.wodget";
    let last_mod_src = r#"module {
  export component LastBadge {
    prop text: text;
    view {
      <span>{text}</span>
    }
  }
}
"#;
    let app_src = r#"app "Boundary" {
  import { LastBadge } from "./z_nested/mod_last.wodget";
  layout workspace;
  data board {
    message: text = "ok";
  }
  capability post writes board.message;
  actor greeter {
    uses post;
    state name: text = "World";
    view {
      <section>
        <LastBadge text={name}></LastBadge>
      </section>
    }
  }
  actor reader {
    reads board;
    view {
      <p>{board.message}</p>
    }
  }
}
"#;

    ws.write("app.wodget", app_src);
    ws.write(last_mod_rel, last_mod_src);
    ws.write("policy.json", multi_file_policy());
    ws.write("flow.contract.json", multi_file_contract());
    // 1 (app.wodget) + 1 (z_nested/mod_last.wodget) + 1 (policy.json) + 1 (flow.contract.json)
    // = 4 files; add 1,020 filler modules across nested directories -> exact 1,024 eligible files!
    let filler_count = MAX_WORKSPACE_FILES - 4;
    for i in 0..filler_count {
        let dir = format!("m{:02}", i / 100);
        let rel = format!("{dir}/mod_{i:04}.wodget");
        ws.write(
            &rel,
            &format!("module {{\n  export component M{i:04} {{\n    view {{ <span>ok</span> }}\n  }}\n}}\n"),
        );
    }

    // Add ignored files and directories AFTER the 1,024 boundary: these MUST NOT trigger overflow!
    ws.write("zz_notes.txt", "not a wodget file");
    ws.write("zz_readme.md", "# ignored markdown");
    ws.write("target/ignored_extra.wodget", last_mod_src);
    ws.write(".git/ignored_extra.wodget", last_mod_src);
    ws.write("node_modules/ignored_extra.wodget", last_mod_src);
    ws.write(".hidden/ignored_extra.wodget", last_mod_src);

    let app_uri = ws.uri("app.wodget");
    let last_mod_uri = ws.uri(last_mod_rel);
    let (use_line, use_col) = find_utf16_pos(app_src, "LastBadge text=");

    // Verify exact 1,024 succeeds for BOTH CLI-pinned and client-selected roots, and
    // navigates (`definition`) directly to `z_nested/mod_last.wodget`!
    for pinned in [true, false] {
        let cfg = if pinned {
            LspConfig {
                workspace: Some(ws.root.clone()),
            }
        } else {
            LspConfig { workspace: None }
        };
        let mut srv = LspServer::new(cfg).expect("exact 1,024 workspace must initialize");
        let msgs = run_session(
            &mut srv,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "rootUri": ws.root_uri(), "capabilities": {} }
                }),
                json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "textDocument/definition",
                    "params": {
                        "textDocument": { "uri": app_uri },
                        "position": { "line": use_line, "character": use_col + 1 }
                    }
                }),
                json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null }),
                json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
            ],
        );
        assert!(
            response_by_id(&msgs, 1).get("result").is_some(),
            "exact 1,024 initialize (pinned={pinned}) must succeed: {msgs:#?}"
        );
        let defs = response_by_id(&msgs, 2)["result"].as_array().unwrap();
        assert_eq!(defs.len(), 1, "defs (pinned={pinned}): {defs:#?}");
        assert_eq!(defs[0]["uri"], last_mod_uri);
    }

    // -------------------------------------------------------------------------
    // Part B: 1,025 eligible files with a relevant importer beyond the cutoff
    // (`zzz_beyond/importer.wodget`). Both CLI-pinned and client-selected roots
    // MUST return explicit `WORKSPACE_FILE_LIMIT`, block any partial rename, and
    // succeed with a complete 3-file cross-module rename after removing one extra file!
    // -------------------------------------------------------------------------
    let beyond_rel = "zzz_beyond/importer.wodget";
    let beyond_src = r#"module {
  import { LastBadge } from "../z_nested/mod_last.wodget";
  export component Wrapper {
    prop title: text;
    view {
      <LastBadge text={title}></LastBadge>
    }
  }
}
"#;
    ws.write(beyond_rel, beyond_src);
    let beyond_uri = ws.uri(beyond_rel);

    // Direct workspace loader returns explicit WORKSPACE_FILE_LIMIT.
    let direct_err = LspWorkspace::from_dir(&ws.root)
        .err()
        .expect("1,025 eligible files must fail discovery");
    assert_eq!(direct_err.code, "WORKSPACE_FILE_LIMIT");

    let extra_filler = ws.root.join("m00/mod_0000.wodget");
    let extra_filler_src = fs::read_to_string(&extra_filler).unwrap();

    for pinned in [true, false] {
        // Ensure 1,025 files exist at start of each iteration.
        fs::write(&extra_filler, &extra_filler_src).unwrap();

        let cfg = if pinned {
            LspConfig {
                workspace: Some(ws.root.clone()),
            }
        } else {
            LspConfig { workspace: None }
        };
        let mut srv = LspServer::new(cfg).unwrap();

        // 1. Initialize overflows -> explicit WORKSPACE_FILE_LIMIT error; subsequent rename
        //    cannot obtain a partial edit!
        let init_root_uri = if pinned {
            "file:///ignored-when-pinned".to_owned()
        } else {
            ws.root_uri()
        };
        let overflow_msgs = run_session(
            &mut srv,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "rootUri": init_root_uri,
                        "capabilities": {}
                    }
                }),
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "textDocument/rename",
                    "params": {
                        "textDocument": { "uri": app_uri },
                        "position": { "line": use_line, "character": use_col + 1 },
                        "newName": "FinalBadge"
                    }
                }),
            ],
        );
        let init_err = response_by_id(&overflow_msgs, 1);
        assert!(
            init_err.get("result").is_none(),
            "1,025-file initialize (pinned={pinned}) must fail: {init_err:#?}"
        );
        assert_eq!(init_err["error"]["code"], REQUEST_FAILED);
        assert!(
            init_err["error"]["message"]
                .as_str()
                .unwrap()
                .contains("WORKSPACE_FILE_LIMIT"),
            "expected WORKSPACE_FILE_LIMIT in initialize error (pinned={pinned}): {init_err:#?}"
        );

        let blocked_rename = response_by_id(&overflow_msgs, 2);
        assert!(
            blocked_rename.get("result").is_none(),
            "partial rename must be blocked when discovery failed (pinned={pinned}): {blocked_rename:#?}"
        );
        assert_eq!(blocked_rename["error"]["code"], SERVER_NOT_INITIALIZED);

        // 2. Remove the extra filler file so total drops to 1,024 (including `zzz_beyond/importer.wodget`).
        //    Confirm rediscovery (retry initialize on same server) AND fresh restart BOTH yield
        //    a complete rename across all 3 files (`app.wodget`, `z_nested/mod_last.wodget`,
        //    and `zzz_beyond/importer.wodget`)!
        fs::remove_file(&extra_filler).unwrap();

        let retry_msgs = run_session(
            &mut srv,
            &[
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "initialize",
                    "params": { "rootUri": ws.root_uri(), "capabilities": {} }
                }),
                json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
                json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "textDocument/rename",
                    "params": {
                        "textDocument": { "uri": app_uri },
                        "position": { "line": use_line, "character": use_col + 1 },
                        "newName": "FinalBadge"
                    }
                }),
                json!({ "jsonrpc": "2.0", "id": 5, "method": "shutdown", "params": null }),
                json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
            ],
        );
        assert!(
            response_by_id(&retry_msgs, 3).get("result").is_some(),
            "rediscovery after removing 1,025th file (pinned={pinned}) must succeed: {retry_msgs:#?}"
        );
        let rename_edit = &response_by_id(&retry_msgs, 4)["result"];
        let changes = rename_edit["changes"].as_object().unwrap_or_else(|| {
            panic!("expected complete rename changes (pinned={pinned}): {rename_edit:#?}")
        });
        assert!(changes.contains_key(&app_uri), "missing app.wodget edit");
        assert!(
            changes.contains_key(&last_mod_uri),
            "missing z_nested/mod_last.wodget edit"
        );
        assert!(
            changes.contains_key(&beyond_uri),
            "missing zzz_beyond/importer.wodget edit: {changes:#?}"
        );

        let mut bufs = BTreeMap::from([
            (app_uri.clone(), app_src.to_owned()),
            (last_mod_uri.clone(), last_mod_src.to_owned()),
            (beyond_uri.clone(), beyond_src.to_owned()),
        ]);
        apply_lsp_workspace_edit(rename_edit, &mut bufs);
        assert!(bufs[&app_uri].contains("<FinalBadge text={name}></FinalBadge>"));
        assert!(bufs[&last_mod_uri].contains("export component FinalBadge {"));
        assert!(
            bufs[&beyond_uri]
                .contains("import { FinalBadge } from \"../z_nested/mod_last.wodget\";")
        );
        assert!(bufs[&beyond_uri].contains("<FinalBadge text={title}></FinalBadge>"));
    }

    // -------------------------------------------------------------------------
    // Part C: Configuration file pushing distinct eligible count from 1,024 -> 1,025
    // MUST NOT discard `set_policy`/`set_flow_contract` errors!
    // -------------------------------------------------------------------------
    let ws_cfg = TempWorkspace::new("r4-f5-cfg-boundary");
    for i in 0..MAX_WORKSPACE_FILES {
        let dir = format!("s{:02}", i / 100);
        ws_cfg.write(
            &format!("{dir}/f_{i:04}.wodget"),
            &format!("module {{\n  export component C{i:04} {{\n    view {{ <span>ok</span> }}\n  }}\n}}\n"),
        );
    }
    // 1,024 sources alone -> OK.
    assert!(LspWorkspace::from_dir(&ws_cfg.root).is_ok());
    // Adding `policy.json` makes 1,025 eligible files -> MUST return WORKSPACE_FILE_LIMIT!
    ws_cfg.write("policy.json", multi_file_policy());
    let cfg_overflow = LspWorkspace::from_dir(&ws_cfg.root)
        .err()
        .expect("1,024 sources + policy.json must fail with WORKSPACE_FILE_LIMIT");
    assert_eq!(cfg_overflow.code, "WORKSPACE_FILE_LIMIT");
}
