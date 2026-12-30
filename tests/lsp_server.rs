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
    ide::{MAX_OVERLAY_BYTES, SEMANTIC_TOKEN_TYPES},
    language::{
        modules,
        source::{SourceFile, Utf16Position},
    },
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
        <input input="ssn" bind:value={ssn}>
        <input input="other_in" bind:value={other_in}>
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
        <input input="ssn" bind:value={ssn}>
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
