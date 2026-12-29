//! End-to-end stdio JSON-RPC 2.0 protocol integration tests for `wodget lsp`.

use serde_json::{Value, json};
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Once,
        atomic::{AtomicUsize, Ordering},
    },
};
use wodget::{
    ide::SEMANTIC_TOKEN_TYPES,
    lsp::{
        LspConfig, LspServer, parse_cli_args,
        rpc::{
            FrameError, INVALID_PARAMS, INVALID_REQUEST, MAX_FRAME_BYTES, METHOD_NOT_FOUND,
            PARSE_ERROR, SERVER_NOT_INITIALIZED, read_frame,
        },
        workspace::posix_path_to_file_uri,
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
