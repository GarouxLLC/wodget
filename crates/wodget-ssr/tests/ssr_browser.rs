//! Real headless Chromium CDP end-to-end streaming & hydration tests for
//! `crates/wodget-ssr/`.
//!
//! Run explicitly with:
//!   cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test ssr_browser -- --ignored --nocapture

#![forbid(unsafe_code)]

use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    boundary::admission as boundary,
    check::Policy as WodgetPolicy,
    providers::neutral::{
        abi::{Delivery, Trust},
        admission::{Inputs as NeutralInputs, Package as NeutralPackage},
        binding as neutral_binding,
        binding::Manifest as NeutralManifest,
        contract as neutral_contract,
        contract::{Contract as NeutralContract, Limits as NeutralLimits},
        plans as neutral_plans,
    },
    wasm::{WasmEmitOptions, compile_wasm, compile_wasm_neutral},
    web::profile::Profile,
};
use wodget_ssr::{
    ApiResponse, ChunkedWriter, ClosureHttpSsrTransport, HttpApiHandler, InProcessActorEngine,
    InProcessBrokerEngine, InProcessGatewayCapability, SsrBundle, SsrCapabilityRegistry,
    SsrHttpOutcome, SsrHttpResponse, SsrMediatedFetchRequest, SsrQueryOutcome, SsrQueryRequest,
    SsrRequest, SsrServerOptions, SsrTransport, sha256_hex, spawn_ssr_server, stream_page,
};

const E2E_APP_SOURCE: &str = r#"
app "Wodget SSR Streaming E2E" {
  layout shell;

  record ListReq { filter: text; }
  record Station { id: text; name: text; }
  record ListRes { items: list<Station>; }
  record AddReq { name: text; }
  record AddRes { ok: bool; added: text; }

  capability list_stations query(ListReq)->ListRes;
  capability add_station mutation(AddReq)->AddRes;

  style {
    body { font-family: system-ui, sans-serif; margin: 0; padding: 16px; }
    .shell { max-width: 760px; margin: 0 auto; display: grid; gap: 12px; }
    .item { padding: 6px 10px; border: 1px solid #ccc; border-radius: 6px; }
  }

  actor catalog {
    uses list_stations, add_station;
    state filter: text = "";
    state clicks: number = 0;
    state draft: text = "";
    state status_msg: text = "Ready";
    resource stations: ListRes = list_stations(ListReq { filter: filter });

    action bump() {
      set clicks = clicks + 1;
    }

    action submit_station() {
      if (length(draft) > 0) {
        let res = await add_station(AddReq { name: draft });
        set draft = "";
        set status_msg = "Added: " + res.added;
        refresh stations;
      }
    }

    view {
      <section class="panel">
        <h1>Station Directory</h1>
        <div class="counter-row">
          <button class="bump-btn" on:click={bump()}>Bump</button>
          <span class="click-count">{clicks}</span>
        </div>
        <div class="form-row">
          <input class="draft-input" type="text" placeholder="Station name" bind:value={draft}>
          <button class="add-btn" on:click={submit_station()}>Add Station</button>
        </div>
        <p class="status-msg">{status_msg}</p>
        {#if has_value(stations.data)}
          <ul class="station-list">
            {#each value_or(stations.data, ListRes { items: [] }).items as st key st.id}
              <li class="item">{st.name}</li>
            {/each}
          </ul>
        {:else}
          <p class="loading">Loading stations...</p>
        {/if}
      </section>
    }
  }
}
"#;

const E2E_APP_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "ListReq": { "filter": "text" },
    "Station": { "id": "text", "name": "text" },
    "ListRes": { "items": { "list": { "record": "Station" } } },
    "AddReq": { "name": "text" },
    "AddRes": { "ok": "bool", "added": "text" }
  },
  "providers": {
    "stations_list": { "transport": "json", "path": "/api/stations/list" },
    "stations_add": { "transport": "json", "path": "/api/stations/add" }
  },
  "operations": {
    "list_stations": {
      "kind": "query",
      "input": { "record": "ListReq" },
      "output": { "record": "ListRes" },
      "binding": "stations_list"
    },
    "add_station": {
      "kind": "mutation",
      "input": { "record": "AddReq" },
      "output": { "record": "AddRes" },
      "binding": "stations_add"
    }
  },
  "actors": {
    "catalog": { "reads": [], "uses": ["list_stations", "add_station"] }
  }
}"#;

struct SharedStationBackend {
    items: Mutex<Vec<Value>>,
    list_hits: AtomicUsize,
    add_hits: AtomicUsize,
    delay_ms: u64,
}

impl SharedStationBackend {
    fn new(delay_ms: u64) -> Self {
        Self {
            items: Mutex::new(vec![
                json!({ "id": "st-1", "name": "Glacier Relay" }),
                json!({ "id": "st-2", "name": "Bayou Station" }),
            ]),
            list_hits: AtomicUsize::new(0),
            add_hits: AtomicUsize::new(0),
            delay_ms,
        }
    }

    fn list_json(&self) -> String {
        if self.delay_ms > 0 {
            thread::sleep(Duration::from_millis(self.delay_ms));
        }
        self.list_hits.fetch_add(1, Ordering::SeqCst);
        let items = self.items.lock().unwrap().clone();
        json!({ "items": items }).to_string()
    }

    fn add_json(&self, body: &[u8]) -> Result<String, &'static str> {
        let req: Value = serde_json::from_slice(body).map_err(|_| "bad json")?;
        let name = req["name"].as_str().ok_or("missing name")?.to_owned();
        self.add_hits.fetch_add(1, Ordering::SeqCst);
        let mut items = self.items.lock().unwrap();
        let next_id = format!("st-{}", items.len() + 1);
        items.push(json!({ "id": next_id, "name": name }));
        Ok(json!({ "ok": true, "added": name }).to_string())
    }
}

struct BackendTransport(Arc<SharedStationBackend>);

impl SsrTransport for BackendTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        if req.path == "/api/stations/list" {
            SsrQueryOutcome::OkJson(self.0.list_json())
        } else {
            SsrQueryOutcome::Error {
                code: "not_found".to_owned(),
                message: format!("unknown query {}", req.path),
            }
        }
    }
}

struct BackendApi(Arc<SharedStationBackend>);

impl HttpApiHandler for BackendApi {
    fn handle(&self, method: &str, path: &str, _query: &str, body: &[u8]) -> Option<ApiResponse> {
        if method == "POST" && path == "/api/stations/list" {
            return Some(ApiResponse::json_ok(self.0.list_json().into_bytes()));
        }
        if method == "POST" && path == "/api/stations/add" {
            return Some(match self.0.add_json(body) {
                Ok(resp) => ApiResponse::json_ok(resp.into_bytes()),
                Err(msg) => ApiResponse::json_status(
                    "400 Bad Request",
                    json!({ "error": msg }).to_string().into_bytes(),
                ),
            });
        }
        None
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/wodget-ssr -> repo root")
        .to_path_buf()
}

fn build_wasm_artifact(crate_rel: &str, artifact_name: &str, extra_args: &[&str]) -> Vec<u8> {
    let root = repo_root();
    let manifest_path = root.join(crate_rel).join("Cargo.toml");
    let mut cmd = ProcessCommand::new("cargo");
    cmd.current_dir(&root)
        .args([
            "build",
            "--offline",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--manifest-path",
        ])
        .arg(&manifest_path)
        .args(extra_args);
    let output = cmd.output().expect("invoke cargo build for wasm32");
    assert!(
        output.status.success(),
        "failed to build {crate_rel} ({artifact_name}):\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let wasm_path = root
        .join(crate_rel)
        .join("target")
        .join("wasm32-unknown-unknown")
        .join("release")
        .join(artifact_name);
    fs::read(&wasm_path).unwrap_or_else(|e| panic!("read {}: {e}", wasm_path.display()))
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-ssr-cdp-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn find_browser() -> PathBuf {
    if let Some(path) = env::var_os("BROWSER_BIN") {
        return PathBuf::from(path);
    }
    for candidate in [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        "/usr/bin/chromium",
        "/usr/bin/google-chrome",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return p;
        }
    }
    panic!("Set BROWSER_BIN to a Chromium executable.");
}

struct CdpClient {
    stream: TcpStream,
    next_id: u64,
    console_errors: Vec<String>,
}

impl CdpClient {
    fn connect_when_ready(
        active_port_file: &Path,
        timeout: Duration,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let start = Instant::now();
        loop {
            if start.elapsed() > timeout {
                return Err("timed out waiting for Chromium DevToolsActivePort".into());
            }
            if let Ok(text) = fs::read_to_string(active_port_file)
                && let Some(port) = text.lines().next().and_then(|l| l.parse::<u16>().ok())
                && let Ok(targets) = Self::list_targets(port)
                && let Some(ws_url) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                return Self::connect_ws(ws_url);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn list_targets(port: u16) -> Result<Value, Box<dyn std::error::Error>> {
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        write!(
            stream,
            "GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
            if header.len() > 8192 {
                return Err("debugger headers too large".into());
            }
        }
        let header_str = String::from_utf8(header)?;
        let length: usize = header_str
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .ok_or("missing debugger content-length")?
            .1
            .trim()
            .parse()?;
        let mut body = vec![0u8; length];
        stream.read_exact(&mut body)?;
        Ok(serde_json::from_slice(&body)?)
    }

    fn connect_ws(url: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let rest = url
            .strip_prefix("ws://127.0.0.1:")
            .ok_or("non-loopback debugger URL")?;
        let (port_str, path) = rest.split_once('/').ok_or("invalid debugger URL")?;
        let port: u16 = port_str.parse()?;
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
            if header.len() > 8192 {
                return Err("websocket handshake too large".into());
            }
        }
        if !header.starts_with(b"HTTP/1.1 101 ") {
            return Err("websocket upgrade rejected".into());
        }
        Ok(Self {
            stream,
            next_id: 0,
            console_errors: Vec::new(),
        })
    }

    fn send_frame(&mut self, payload: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        let mut header = vec![0x81];
        if payload.len() < 126 {
            header.push(0x80 | payload.len() as u8);
        } else if payload.len() <= 65_535 {
            header.push(0x80 | 126);
            header.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        let mask = [0x13, 0x47, 0x29, 0x81];
        header.extend_from_slice(&mask);
        self.stream.write_all(&header)?;
        let masked: Vec<u8> = payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        self.stream.write_all(&masked)?;
        Ok(())
    }

    fn recv_frame(&mut self) -> Result<Value, Box<dyn std::error::Error>> {
        let mut message = Vec::new();
        loop {
            let mut h = [0u8; 2];
            self.stream.read_exact(&mut h)?;
            let mut len = (h[1] & 0x7f) as u64;
            if len == 126 {
                let mut b = [0u8; 2];
                self.stream.read_exact(&mut b)?;
                len = u16::from_be_bytes(b) as u64;
            } else if len == 127 {
                let mut b = [0u8; 8];
                self.stream.read_exact(&mut b)?;
                len = u64::from_be_bytes(b);
            }
            if len > 16_000_000 {
                return Err("CDP frame exceeds 16 MiB".into());
            }
            let mut body = vec![0u8; len as usize];
            self.stream.read_exact(&mut body)?;
            let opcode = h[0] & 0x0f;
            if opcode == 8 {
                return Err("CDP socket closed".into());
            }
            if !matches!(opcode, 0 | 1) {
                continue;
            }
            message.extend_from_slice(&body);
            if h[0] & 0x80 != 0 {
                return Ok(serde_json::from_slice(&message)?);
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn std::error::Error>> {
        self.next_id += 1;
        let id = self.next_id;
        let wire = serde_json::to_vec(&json!({ "id": id, "method": method, "params": params }))?;
        self.send_frame(&wire)?;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if Instant::now() > deadline {
                return Err(format!(
                    "CDP {method} (id={id}) timed out after 20s; errors={:?}",
                    self.console_errors
                )
                .into());
            }
            let msg = self.recv_frame()?;
            if msg["id"] == id {
                if !msg["error"].is_null() {
                    return Err(format!("CDP {method} error: {}", msg["error"]).into());
                }
                return Ok(msg["result"].clone());
            }
            if msg["method"] == "Runtime.exceptionThrown" {
                self.console_errors
                    .push(format!("exceptionThrown: {}", msg["params"]));
            } else if msg["method"] == "Runtime.consoleAPICalled"
                && msg["params"]["type"] == "error"
            {
                self.console_errors
                    .push(format!("console.error: {}", msg["params"]["args"]));
            } else if msg["method"] == "Log.entryAdded"
                && msg["params"]["entry"]["level"] == "error"
            {
                let url = msg["params"]["entry"]["url"].as_str().unwrap_or("");
                let source = msg["params"]["entry"]["source"].as_str().unwrap_or("");
                if !(source == "network" && url.ends_with("/favicon.ico")) {
                    self.console_errors
                        .push(format!("log.error: {}", msg["params"]["entry"]));
                }
            }
        }
    }

    fn eval_json(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(format!("JS exception in `{expr}`: {}", res["exceptionDetails"]).into());
        }
        Ok(res["result"]["value"].clone())
    }

    fn dispatch_char(&mut self, ch: char) -> Result<(), Box<dyn std::error::Error>> {
        let text = ch.to_string();
        let (code, vk) = if ch.is_ascii_alphabetic() {
            let upper = ch.to_ascii_uppercase();
            (format!("Key{upper}"), upper as u32)
        } else if ch == ' ' {
            ("Space".to_owned(), 32u32)
        } else {
            ("Unidentified".to_owned(), 0u32)
        };
        self.call(
            "Input.dispatchKeyEvent",
            json!({
                "type": "keyDown",
                "key": text,
                "code": code,
                "text": text,
                "unmodifiedText": text,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk,
            }),
        )?;
        self.call(
            "Input.dispatchKeyEvent",
            json!({
                "type": "keyUp",
                "key": text,
                "code": code,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk,
            }),
        )?;
        Ok(())
    }
}

fn wait_until(
    cdp: &mut CdpClient,
    expr: &str,
    err_msg: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if cdp.eval_json(expr)? == Value::Bool(true) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }
    let debug = cdp
        .eval_json("({ ready: document.documentElement.dataset.ready, html: document.body.innerHTML, stats: globalThis.__WODGET_WASM__ ? globalThis.__WODGET_WASM__.getStats() : null })")
        .unwrap_or(Value::Null);
    Err(format!("{err_msg}; debug={debug}; errors={:?}", cdp.console_errors).into())
}

/// Spawns a tiny loopback server that serves the exact same bundle, except
/// the streamed HTML for `/` has a deliberately injected mismatching element
/// inside `<div data-actor-root="catalog" ...>` to prove graceful CSR fallback.
fn spawn_tampered_mismatch_server(
    bundle: Arc<SsrBundle>,
    backend: Arc<SharedStationBackend>,
    release_dom_shell: Arc<AtomicBool>,
) -> (u16, Arc<AtomicBool>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);

    thread::spawn(move || {
        for stream in listener.incoming() {
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = stream else { continue };
            let bundle = Arc::clone(&bundle);
            let backend = Arc::clone(&backend);
            let release_dom_shell = Arc::clone(&release_dom_shell);
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                let head_end = head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let req_str = String::from_utf8_lossy(&head[..head_end]);
                let mut parts = req_str
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace();
                let method = parts.next().unwrap_or_default().to_owned();
                let target = parts.next().unwrap_or_default().to_owned();
                let (path, _) = target.split_once('?').unwrap_or((&target, ""));
                let content_len: usize = req_str
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0);
                let mut req_body = head[head_end..].to_vec();
                while req_body.len() < content_len {
                    let Ok(n) = stream.read(&mut buf) else { break };
                    if n == 0 {
                        break;
                    }
                    req_body.extend_from_slice(&buf[..n]);
                }
                req_body.truncate(content_len);

                let (status, mime, body): (&str, &str, Vec<u8>) =
                    if method == "POST" && path == "/api/stations/list" {
                        (
                            "200 OK",
                            "application/json",
                            backend.list_json().into_bytes(),
                        )
                    } else if method == "POST" && path == "/api/stations/add" {
                        match backend.add_json(&req_body) {
                            Ok(json_body) => ("200 OK", "application/json", json_body.into_bytes()),
                            Err(msg) => ("400 Bad Request", "text/plain", msg.as_bytes().to_vec()),
                        }
                    } else if path == "/" {
                        let mut raw_html = Vec::new();
                        let mut actor = InProcessActorEngine::new();
                        let mut broker = InProcessBrokerEngine::new();
                        let transport = Arc::new(BackendTransport(Arc::clone(&backend)));
                        let req = SsrRequest::new("/", "").with_deadline_ms(1_500);
                        stream_page(
                            &bundle,
                            &req,
                            &mut actor,
                            &mut broker,
                            transport,
                            &mut raw_html,
                        )
                        .expect("stream tampered base html");
                        let html = String::from_utf8(raw_html).unwrap();
                        // Tamper with the swapped template HTML so childNodes[0] is <span> instead of <section>!
                        let swap_open = format!(
                            "<template data-wodget-swap=\"a0\" data-wodget-prefix=\"{}\">",
                            req.dom_prefix
                        );
                        let tampered = html.replace(
                            &swap_open,
                            &format!("{swap_open}<span class=\"tampered\">MISMATCH</span>"),
                        );
                        assert_ne!(tampered, html, "tamper replacement must apply");
                        ("200 OK", "text/html; charset=utf-8", tampered.into_bytes())
                    } else if path == "/dom-shell.mjs" {
                        let start = Instant::now();
                        while !release_dom_shell.load(Ordering::SeqCst)
                            && start.elapsed() < Duration::from_secs(5)
                        {
                            thread::sleep(Duration::from_millis(15));
                        }
                        (
                            "200 OK",
                            "text/javascript; charset=utf-8",
                            bundle.dom_shell_mjs.as_bytes().to_vec(),
                        )
                    } else if path == "/stream-swap.mjs" {
                        (
                            "200 OK",
                            "text/javascript; charset=utf-8",
                            bundle
                                .stream_swap_mjs
                                .as_deref()
                                .unwrap_or("")
                                .as_bytes()
                                .to_vec(),
                        )
                    } else if path == "/app.css" {
                        (
                            "200 OK",
                            "text/css; charset=utf-8",
                            bundle.app_css.as_bytes().to_vec(),
                        )
                    } else if path == "/app.wir" {
                        (
                            "200 OK",
                            "application/octet-stream",
                            bundle.wir_bytes.clone().unwrap_or_default(),
                        )
                    } else if path == "/manifest.json" {
                        (
                            "200 OK",
                            "application/json; charset=utf-8",
                            bundle.manifest_json.as_bytes().to_vec(),
                        )
                    } else if let Some(name) = path.strip_prefix('/')
                        && let Some(bytes) = bundle.wasm_files.get(name)
                    {
                        ("200 OK", "application/wasm", bytes.clone())
                    } else {
                        ("404 Not Found", "text/plain", b"Not found".to_vec())
                    };

                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: private, no-store\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                    body.len(),
                    bundle.csp
                );
                let _ = stream.write_all(&body);
            });
        }
    });

    (port, stop)
}

#[test]
#[ignore = "requires real Chromium and wasm32-unknown-unknown toolchain"]
fn real_chromium_ssr_streaming_hydration_zero_double_fetch_and_fallback() {
    let actor_wasm = build_wasm_artifact(
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
        &["--no-default-features"],
    );
    let broker_wasm =
        build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);

    let policy = WodgetPolicy::from_json(E2E_APP_POLICY).expect("parse E2E policy");
    let mut wasm_bundle = compile_wasm(
        E2E_APP_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile E2E SSR bundle");
    wasm_bundle
        .binary_files
        .insert("actor_wasm_runtime_core.wasm".to_owned(), actor_wasm);
    wasm_bundle
        .binary_files
        .insert("fetch_broker_wasm.wasm".to_owned(), broker_wasm);

    let bundle = Arc::new(SsrBundle::from_wasm_bundle(&wasm_bundle).expect("SsrBundle"));

    // Serve via `wodget-ssr`'s real chunked HTTP server with a 200ms delayed query + mutation API!
    let backend = Arc::new(SharedStationBackend::new(200));
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind SSR server");
    let srv = spawn_ssr_server(
        Arc::clone(&bundle),
        listener,
        SsrServerOptions {
            deadline_ms: 2_000,
            transport: Arc::new(BackendTransport(Arc::clone(&backend))),
            api_handler: Some(Arc::new(BackendApi(Arc::clone(&backend)))),
            host_context_factory: None,
            capabilities: None,
        },
    )
    .expect("spawn SSR server");
    let origin = srv.origin();

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("e2e");
    let profile_dir = work_dir.join("profile");
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--window-size=1280,860",
            "--remote-debugging-port=0",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::from(
            fs::File::create(work_dir.join("browser.stderr.log")).unwrap(),
        ))
        .spawn()
        .expect("launch Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let test_res = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Log.enable", json!({}))?;
        cdp.call("Page.enable", json!({}))?;

        // 1. Navigate to chunked SSR page
        cdp.call("Page.navigate", json!({ "url": format!("{origin}/") }))?;
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelectorAll('#app .item').length === 2",
            "SSR streamed page did not hydrate with 2 stations",
        )?;

        // Wait briefly to confirm no delayed redundant fetch fires after hydration
        thread::sleep(Duration::from_millis(250));

        // 2. Assert 0 CSP console errors and 0 JS console errors
        assert!(
            cdp.console_errors.is_empty(),
            "expected 0 CSP/JS console errors, got: {:?}",
            cdp.console_errors
        );

        // 3. Assert in-place hydration succeeded without CSR fallback
        let stats = cdp.eval_json("globalThis.__WODGET_WASM__.getStats()")?;
        assert_eq!(
            stats["hydrated"],
            Value::Bool(true),
            "expected hydrated === true: {stats}"
        );
        assert_eq!(
            stats["hydrationFallback"],
            Value::Bool(false),
            "expected hydrationFallback === false: {stats}"
        );
        assert_eq!(
            stats["dispatches"].as_u64(),
            Some(0),
            "client must not dispatch network fetches for replayed SSR query: {stats}"
        );

        // 4. Assert zero double-fetch on server (1 SSR query hit, 0 redundant client hits)
        assert_eq!(
            backend.list_hits.load(Ordering::SeqCst),
            1,
            "expected exactly 1 SSR query hit and 0 redundant client fetches"
        );
        assert_eq!(backend.add_hits.load(Ordering::SeqCst), 0);

        // 5. Post-hydration interaction: local button click + controlled input + broker-mediated mutation
        cdp.eval_json("document.querySelector('.bump-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.click-count')?.textContent === '1'",
            "post-hydration button click did not update counter",
        )?;

        cdp.eval_json("document.querySelector('.draft-input').focus()")?;
        for ch in "Orbital Relay".chars() {
            cdp.dispatch_char(ch)?;
        }
        cdp.eval_json("document.querySelector('.add-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelectorAll('#app .item').length === 3 && document.querySelector('.status-msg')?.textContent === 'Added: Orbital Relay'",
            "post-hydration mutation did not update station list live",
        )?;
        assert_eq!(backend.add_hits.load(Ordering::SeqCst), 1);
        assert_eq!(backend.list_hits.load(Ordering::SeqCst), 2);
        assert!(
            cdp.console_errors.is_empty(),
            "expected 0 errors after live interactions, got: {:?}",
            cdp.console_errors
        );

        // 6. Forced DOM mismatch -> graceful CSR fallback (`hydrationFallback === true`,
        //    drafts typed before hydration MUST be preserved across CSR fallback!)
        let mismatch_backend = Arc::new(SharedStationBackend::new(0));
        let release_dom_shell = Arc::new(AtomicBool::new(false));
        let (tampered_port, stop_tampered) = spawn_tampered_mismatch_server(
            Arc::clone(&bundle),
            Arc::clone(&mismatch_backend),
            Arc::clone(&release_dom_shell),
        );
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{tampered_port}/") }),
        )?;
        wait_until(
            &mut cdp,
            "Boolean(document.querySelector('.draft-input')) && document.documentElement?.dataset?.ready !== 'true'",
            "tampered SSR DOM input did not appear before dom-shell.mjs release",
        )?;
        cdp.eval_json("document.querySelector('.draft-input').focus()")?;
        for ch in "Relay".chars() {
            cdp.dispatch_char(ch)?;
        }
        assert_eq!(
            cdp.eval_json("document.querySelector('.draft-input').value")?,
            Value::String("Relay".to_owned()),
            "pre-hydration draft must be present before CSR fallback triggers"
        );
        release_dom_shell.store(true, Ordering::SeqCst);
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelectorAll('#app .item').length === 2",
            "forced DOM mismatch page did not recover via CSR fallback",
        )?;
        let fb_stats = cdp.eval_json("globalThis.__WODGET_WASM__.getStats()")?;
        assert_eq!(
            fb_stats["hydrationFallback"],
            Value::Bool(true),
            "expected hydrationFallback === true on tampered SSR DOM: {fb_stats}"
        );
        assert_eq!(
            fb_stats["hydrated"],
            Value::Bool(false),
            "expected hydrated === false after CSR fallback: {fb_stats}"
        );
        assert_eq!(
            fb_stats["ready"],
            Value::Bool(true),
            "app must still be ready after CSR fallback: {fb_stats}"
        );
        assert_eq!(
            cdp.eval_json("document.querySelector('.draft-input')?.value")?,
            Value::String("Relay".to_owned()),
            "pre-hydration draft 'Relay' must survive hydration CSR fallback"
        );
        assert_eq!(
            cdp.eval_json("document.querySelectorAll('[data-wodget-cid]').length")?,
            json!(0),
            "data-wodget-cid attributes must be stripped after CSR fallback replay"
        );
        // Verify preserved draft is committed into CSR actor state + interactivity works!
        cdp.eval_json("document.querySelector('.add-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.status-msg')?.textContent === 'Added: Relay' && document.querySelectorAll('#app .item').length === 3",
            "CSR fallback did not commit preserved 'Relay' draft into actor state",
        )?;
        cdp.eval_json("document.querySelector('.bump-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.click-count')?.textContent === '1'",
            "CSR fallback app did not respond to click",
        )?;
        assert!(
            cdp.console_errors.is_empty(),
            "CSR fallback must recover cleanly without uncaught console errors: {:?}",
            cdp.console_errors
        );

        stop_tampered.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", tampered_port));
        Ok(())
    })();

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = test_res {
        panic!("Chromium SSR E2E test failed: {err}");
    }
}

/// Helper static HTTP server for Classic JS+SES or WASM CSR bundles with optional API handler.
fn spawn_static_bundle_server(
    files: std::collections::BTreeMap<String, (String, Vec<u8>)>,
    api_handler: Option<Arc<dyn HttpApiHandler>>,
) -> (u16, Arc<AtomicBool>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind static benchmark server");
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let files = Arc::new(files);

    thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let files = Arc::clone(&files);
            let api_handler = api_handler.clone();
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut tmp = [0u8; 2048];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                    if buf.len() > 16_384 {
                        return;
                    }
                }
                let head_end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let head = String::from_utf8_lossy(&buf[..head_end]);
                let mut first = head.lines().next().unwrap_or_default().split_whitespace();
                let method = first.next().unwrap_or_default().to_owned();
                let target = first.next().unwrap_or_default().to_owned();
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let content_len: usize = head
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0);
                let mut body = buf[head_end..].to_vec();
                while body.len() < content_len {
                    match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => body.extend_from_slice(&tmp[..n]),
                    }
                }
                body.truncate(content_len);

                if let Some(ref handler) = api_handler
                    && let Some(resp) = handler.handle(&method, path, query, &body)
                {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        resp.status,
                        resp.content_type,
                        resp.body.len()
                    );
                    let _ = stream.write_all(&resp.body);
                    return;
                }

                let lookup = if path == "/" { "/index.html" } else { path };
                if let Some((mime, bytes)) = files.get(lookup) {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    let _ = stream.write_all(bytes);
                } else {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                }
            });
        }
    });

    (port, stop)
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = values.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

#[derive(Default)]
struct BenchMetrics {
    fcp_ms: Vec<f64>,
    shell_ms: Vec<f64>,
    data_ms: Vec<f64>,
    ready_ms: Vec<f64>,
}

fn measure_navigation(
    cdp: &mut CdpClient,
    url: &str,
    ready_expr: &str,
) -> Result<(f64, f64, f64, f64), Box<dyn std::error::Error>> {
    cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
    thread::sleep(Duration::from_millis(30));
    cdp.console_errors.clear();
    cdp.call("Page.navigate", json!({ "url": url }))?;
    wait_until(
        cdp,
        &format!(
            "Boolean(globalThis.__BENCH__ && ({ready_expr}) && (globalThis.__BENCH__.fcp !== null || performance.getEntriesByName('first-contentful-paint').length > 0))"
        ),
        &format!("navigation to {url} timed out"),
    )?;
    let val = cdp.eval_json(
        r#"(() => {
            const b = globalThis.__BENCH__ || {};
            const p = performance.getEntriesByName('first-contentful-paint');
            const fcp = p.length ? p[0].startTime : (b.fcp ?? 0);
            return {
                fcp,
                shell: b.shell ?? fcp,
                data: b.data ?? b.ready ?? fcp,
                ready: b.ready ?? performance.now()
            };
        })()"#,
    )?;
    Ok((
        val["fcp"].as_f64().unwrap_or(0.0),
        val["shell"].as_f64().unwrap_or(0.0),
        val["data"].as_f64().unwrap_or(0.0),
        val["ready"].as_f64().unwrap_or(0.0),
    ))
}

#[test]
#[ignore = "local benchmark requiring real Chromium and wasm32-unknown-unknown toolchain"]
fn benchmark_ssr_streaming_vs_csr_and_classic() {
    let root = repo_root();
    let actor_core_wasm = build_wasm_artifact(
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
        &["--no-default-features"],
    );
    let broker_wasm =
        build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);

    println!("\n=== 1. Bundle Footprint Comparison (Raw Bytes) ===");
    println!(
        "{:<18} | {:>12} | {:>12} | {:>12} | {:>12} | {:>14}",
        "App", "Classic JS+SES", "WASM CSR App", "WASM SSR App", "SSR Delta", "Warm Savings"
    );
    println!("{}", "-".repeat(96));

    let example_apps: Vec<(&str, PathBuf, PathBuf, Profile, bool)> = vec![
        (
            "ui-controls",
            root.join("examples/ui-controls/app.wodget"),
            root.join("examples/ui-controls/policy.json"),
            Profile::Uix1,
            true,
        ),
        (
            "crm-board",
            root.join("examples/crm-board/app.wodget"),
            root.join("examples/crm-board/policy.json"),
            Profile::Legacy,
            true,
        ),
        (
            "crm (11 actors)",
            root.join("examples/crm/app.wodget"),
            root.join("examples/crm/policy.json"),
            Profile::Legacy,
            false,
        ),
    ];

    let mut ui_controls_classic_files = None;
    let mut ui_controls_csr_files = None;
    let mut ui_controls_ssr_bundle = None;

    for (label, src_path, pol_path, profile, use_root) in &example_apps {
        let linked = wodget::source_files::load(src_path, use_root.then_some(root.as_path()))
            .expect("load linked app");
        let policy = WodgetPolicy::from_json(&fs::read_to_string(pol_path).unwrap()).unwrap();
        let checked = linked.check_profile(&policy, *profile).expect("check app");
        let classic = wodget::web::emit(&checked);
        let classic_bytes: usize = ["app.js", "ses.js", "app.css", "index.html"]
            .iter()
            .filter_map(|k| classic.files.get(*k))
            .map(String::len)
            .sum();

        let csr_opts = WasmEmitOptions {
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            enable_ssr: false,
            ..WasmEmitOptions::default()
        };
        let csr = wodget::wasm::emit_with_options(&checked, Some(&policy), &csr_opts).unwrap();
        let csr_app_bytes = csr.app_wir.len()
            + csr.app_css.len()
            + csr.dom_shell_mjs.len()
            + csr.index_html.as_deref().map_or(0, str::len)
            + csr.manifest_json.len();

        let ssr_opts = WasmEmitOptions {
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            enable_ssr: true,
            ..WasmEmitOptions::default()
        };
        let mut ssr = wodget::wasm::emit_with_options(&checked, Some(&policy), &ssr_opts).unwrap();
        let stream_swap_len = ssr
            .extra_text_files
            .get("stream-swap.mjs")
            .map_or(0, String::len);
        let ssr_app_bytes = ssr.app_wir.len()
            + ssr.app_css.len()
            + ssr.dom_shell_mjs.len()
            + ssr.index_html.as_deref().map_or(0, str::len)
            + ssr.manifest_json.len()
            + stream_swap_len;

        let delta = ssr_app_bytes as isize - csr_app_bytes as isize;
        let warm_savings = 100.0 * (1.0 - (ssr_app_bytes as f64 / classic_bytes as f64));
        println!(
            "{:<18} | {:>10} B | {:>10} B | {:>10} B | {:>+10} B | {:>12.1}%",
            label, classic_bytes, csr_app_bytes, ssr_app_bytes, delta, warm_savings
        );

        if *label == "ui-controls" {
            let mut c_map = std::collections::BTreeMap::new();
            for (k, v) in &classic.files {
                let mime = if k.ends_with(".html") {
                    "text/html; charset=utf-8"
                } else if k.ends_with(".js") {
                    "text/javascript; charset=utf-8"
                } else if k.ends_with(".css") {
                    "text/css; charset=utf-8"
                } else {
                    "application/octet-stream"
                };
                c_map.insert(format!("/{k}"), (mime.to_owned(), v.as_bytes().to_vec()));
            }
            ui_controls_classic_files = Some(c_map);

            let mut w_map = std::collections::BTreeMap::new();
            w_map.insert(
                "/index.html".to_owned(),
                (
                    "text/html; charset=utf-8".to_owned(),
                    csr.index_html.unwrap().into_bytes(),
                ),
            );
            w_map.insert(
                "/app.css".to_owned(),
                (
                    "text/css; charset=utf-8".to_owned(),
                    csr.app_css.into_bytes(),
                ),
            );
            w_map.insert(
                "/dom-shell.mjs".to_owned(),
                (
                    "text/javascript; charset=utf-8".to_owned(),
                    csr.dom_shell_mjs.into_bytes(),
                ),
            );
            w_map.insert(
                "/manifest.json".to_owned(),
                (
                    "application/json; charset=utf-8".to_owned(),
                    csr.manifest_json.into_bytes(),
                ),
            );
            w_map.insert(
                "/app.wir".to_owned(),
                ("application/octet-stream".to_owned(), csr.app_wir),
            );
            w_map.insert(
                "/actor_wasm_runtime_core.wasm".to_owned(),
                ("application/wasm".to_owned(), actor_core_wasm.clone()),
            );
            w_map.insert(
                "/fetch_broker_wasm.wasm".to_owned(),
                ("application/wasm".to_owned(), broker_wasm.clone()),
            );
            ui_controls_csr_files = Some(w_map);

            ssr.binary_files.insert(
                "actor_wasm_runtime_core.wasm".to_owned(),
                actor_core_wasm.clone(),
            );
            ssr.binary_files
                .insert("fetch_broker_wasm.wasm".to_owned(), broker_wasm.clone());
            ui_controls_ssr_bundle = Some(Arc::new(SsrBundle::from_wasm_bundle(&ssr).unwrap()));
        }
    }
    println!(
        "Shared cacheable WASM runtimes: actor_wasm_runtime_core.wasm = {} B, fetch_broker_wasm.wasm = {} B (total {} B)",
        actor_core_wasm.len(),
        broker_wasm.len(),
        actor_core_wasm.len() + broker_wasm.len()
    );

    // Compile Station Directory (150ms simulated API latency) in all 3 modes.
    let st_policy = WodgetPolicy::from_json(E2E_APP_POLICY).unwrap();
    let st_prog = wodget::parser::parse(E2E_APP_SOURCE).unwrap();
    let st_checked = wodget::check::check_profile(&st_prog, &st_policy, Profile::Legacy).unwrap();
    let st_classic = wodget::web::emit(&st_checked);
    let st_csr = compile_wasm(
        E2E_APP_SOURCE,
        &st_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            enable_ssr: false,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let mut st_ssr = compile_wasm(
        E2E_APP_SOURCE,
        &st_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            enable_ssr: true,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    st_ssr.binary_files.insert(
        "actor_wasm_runtime_core.wasm".to_owned(),
        actor_core_wasm.clone(),
    );
    st_ssr
        .binary_files
        .insert("fetch_broker_wasm.wasm".to_owned(), broker_wasm.clone());
    let st_ssr_bundle = Arc::new(SsrBundle::from_wasm_bundle(&st_ssr).unwrap());

    let mut st_classic_files = std::collections::BTreeMap::new();
    for (k, v) in &st_classic.files {
        let mime = if k.ends_with(".html") {
            "text/html; charset=utf-8"
        } else if k.ends_with(".js") {
            "text/javascript; charset=utf-8"
        } else if k.ends_with(".css") {
            "text/css; charset=utf-8"
        } else {
            "application/octet-stream"
        };
        st_classic_files.insert(format!("/{k}"), (mime.to_owned(), v.as_bytes().to_vec()));
    }
    let mut st_csr_files = std::collections::BTreeMap::new();
    st_csr_files.insert(
        "/index.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            st_csr.index_html.unwrap().into_bytes(),
        ),
    );
    st_csr_files.insert(
        "/app.css".to_owned(),
        (
            "text/css; charset=utf-8".to_owned(),
            st_csr.app_css.into_bytes(),
        ),
    );
    st_csr_files.insert(
        "/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8".to_owned(),
            st_csr.dom_shell_mjs.into_bytes(),
        ),
    );
    st_csr_files.insert(
        "/manifest.json".to_owned(),
        (
            "application/json; charset=utf-8".to_owned(),
            st_csr.manifest_json.into_bytes(),
        ),
    );
    st_csr_files.insert(
        "/app.wir".to_owned(),
        ("application/octet-stream".to_owned(), st_csr.app_wir),
    );
    st_csr_files.insert(
        "/actor_wasm_runtime_core.wasm".to_owned(),
        ("application/wasm".to_owned(), actor_core_wasm.clone()),
    );
    st_csr_files.insert(
        "/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm".to_owned(), broker_wasm.clone()),
    );

    let classic_backend = Arc::new(SharedStationBackend::new(150));
    let csr_backend = Arc::new(SharedStationBackend::new(150));
    let ssr_backend = Arc::new(SharedStationBackend::new(150));

    let (st_classic_port, stop_c1) = spawn_static_bundle_server(
        st_classic_files,
        Some(Arc::new(BackendApi(Arc::clone(&classic_backend)))),
    );
    let (st_csr_port, stop_c2) = spawn_static_bundle_server(
        st_csr_files,
        Some(Arc::new(BackendApi(Arc::clone(&csr_backend)))),
    );
    let st_ssr_srv = spawn_ssr_server(
        st_ssr_bundle,
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions {
            deadline_ms: 2_000,
            transport: Arc::new(BackendTransport(Arc::clone(&ssr_backend))),
            api_handler: Some(Arc::new(BackendApi(Arc::clone(&ssr_backend)))),
            host_context_factory: None,
            capabilities: None,
        },
    )
    .unwrap();

    // ui-controls servers (0ms static UI app)
    let (ui_classic_port, stop_u1) =
        spawn_static_bundle_server(ui_controls_classic_files.unwrap(), None);
    let (ui_csr_port, stop_u2) = spawn_static_bundle_server(ui_controls_csr_files.unwrap(), None);
    let ui_ssr_srv = spawn_ssr_server(
        ui_controls_ssr_bundle.unwrap(),
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions {
            deadline_ms: 500,
            transport: Arc::new(BackendTransport(Arc::new(SharedStationBackend::new(0)))),
            api_handler: None,
            host_context_factory: None,
            capabilities: None,
        },
    )
    .unwrap();

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("bench");
    let profile_dir = work_dir.join("profile");
    fs::create_dir_all(&profile_dir).unwrap();
    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--window-size=1280,860",
            "--remote-debugging-port=0",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::from(
            fs::File::create(work_dir.join("browser.stderr.log")).unwrap(),
        ))
        .spawn()
        .expect("launch Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let bench_res = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Log.enable", json!({}))?;
        cdp.call("Page.enable", json!({}))?;
        cdp.call("Network.enable", json!({}))?;
        cdp.call("Network.setCacheDisabled", json!({ "cacheDisabled": true }))?;

        // Inject lightweight timing observer before HTML parses (page-world, zero CSP impact).
        cdp.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({
                "source": r#"
                    globalThis.__BENCH__ = { fcp: null, shell: null, data: null, ready: null };
                    try {
                        new PerformanceObserver((list) => {
                            for (const e of list.getEntries()) {
                                if (e.name === 'first-contentful-paint' && globalThis.__BENCH__.fcp === null) {
                                    globalThis.__BENCH__.fcp = e.startTime;
                                }
                            }
                        }).observe({ type: 'paint', buffered: true });
                    } catch {}
                    const check = () => {
                        const b = globalThis.__BENCH__;
                        const now = performance.now();
                        if (b.shell === null && document.querySelector('#app h1, #app h2, #app button')) b.shell = now;
                        if (b.data === null && document.querySelectorAll('#app .item').length >= 2) b.data = now;
                        if (b.ready === null && (document.documentElement?.dataset?.ready === 'true' || (document.querySelector('#app [data-compartment]') && !document.documentElement?.dataset?.wodgetAutostart && document.querySelector('#app button')))) {
                            b.ready = now;
                        }
                    };
                    new MutationObserver(check).observe(document, { childList: true, subtree: true, attributes: true });
                    document.addEventListener('DOMContentLoaded', check);
                "#
            }),
        )?;

        let runs = 5usize;
        let network_profiles: [(&str, bool, f64, f64); 2] = [
            ("Unthrottled Localhost", false, 0.0, -1.0),
            (
                "Emulated Broadband/4G (40ms RTT, 10 Mbps)",
                true,
                40.0,
                1_250_000.0,
            ),
        ];

        for (net_label, throttle, latency, throughput) in network_profiles {
            if throttle {
                cdp.call(
                    "Network.emulateNetworkConditions",
                    json!({
                        "offline": false,
                        "latency": latency,
                        "downloadThroughput": throughput,
                        "uploadThroughput": throughput / 2.0
                    }),
                )?;
            } else {
                cdp.call(
                    "Network.emulateNetworkConditions",
                    json!({
                        "offline": false,
                        "latency": 0,
                        "downloadThroughput": -1,
                        "uploadThroughput": -1
                    }),
                )?;
            }

            println!(
                "\n=== 2. Real Chromium CDP — Station Directory (150ms API delay) [{net_label}] ==="
            );
            let mut m_classic = BenchMetrics::default();
            let mut m_csr = BenchMetrics::default();
            let mut m_ssr = BenchMetrics::default();
            let st_classic_url = format!("http://127.0.0.1:{st_classic_port}/");
            let st_csr_url = format!("http://127.0.0.1:{st_csr_port}/");
            let st_ssr_url = format!("{}/", st_ssr_srv.origin());
            let classic_ready = "document.querySelectorAll('#app .item').length === 2";
            let wasm_ready = "document.documentElement?.dataset?.ready === 'true' && document.querySelectorAll('#app .item').length === 2";

            // 1 warmup + 5 interleaved runs
            for i in 0..=runs {
                let c = measure_navigation(&mut cdp, &st_classic_url, classic_ready)?;
                let w = measure_navigation(&mut cdp, &st_csr_url, wasm_ready)?;
                let s = measure_navigation(&mut cdp, &st_ssr_url, wasm_ready)?;
                assert!(
                    cdp.console_errors.is_empty(),
                    "unexpected console errors in SSR mode: {:?}",
                    cdp.console_errors
                );
                if i > 0 {
                    m_classic.fcp_ms.push(c.0);
                    m_classic.shell_ms.push(c.1);
                    m_classic.data_ms.push(c.2);
                    m_classic.ready_ms.push(c.3);
                    m_csr.fcp_ms.push(w.0);
                    m_csr.shell_ms.push(w.1);
                    m_csr.data_ms.push(w.2);
                    m_csr.ready_ms.push(w.3);
                    m_ssr.fcp_ms.push(s.0);
                    m_ssr.shell_ms.push(s.1);
                    m_ssr.data_ms.push(s.2);
                    m_ssr.ready_ms.push(s.3);
                }
            }
            println!(
                "{:<22} | {:>10} | {:>12} | {:>12} | {:>12}",
                "Mode (5-run median)", "FCP (ms)", "Shell (ms)", "Data (ms)", "Ready (ms)"
            );
            println!("{}", "-".repeat(78));
            for (name, m) in [
                ("Classic JS+SES", &mut m_classic),
                ("WASM CSR", &mut m_csr),
                ("WASM Option A SSR", &mut m_ssr),
            ] {
                println!(
                    "{:<22} | {:>10.1} | {:>12.1} | {:>12.1} | {:>12.1}",
                    name,
                    median(&mut m.fcp_ms),
                    median(&mut m.shell_ms),
                    median(&mut m.data_ms),
                    median(&mut m.ready_ms),
                );
            }

            println!(
                "\n=== 3. Real Chromium CDP — examples/ui-controls (0ms UI app) [{net_label}] ==="
            );
            let mut u_classic = BenchMetrics::default();
            let mut u_csr = BenchMetrics::default();
            let mut u_ssr = BenchMetrics::default();
            let ui_classic_url = format!("http://127.0.0.1:{ui_classic_port}/");
            let ui_csr_url = format!("http://127.0.0.1:{ui_csr_port}/");
            let ui_ssr_url = format!("{}/", ui_ssr_srv.origin());
            let ui_classic_ready = "Boolean(document.querySelector('#app button'))";
            let ui_wasm_ready = "document.documentElement?.dataset?.ready === 'true'";

            for i in 0..=runs {
                let c = measure_navigation(&mut cdp, &ui_classic_url, ui_classic_ready)?;
                let w = measure_navigation(&mut cdp, &ui_csr_url, ui_wasm_ready)?;
                let s = measure_navigation(&mut cdp, &ui_ssr_url, ui_wasm_ready)?;
                assert!(
                    cdp.console_errors.is_empty(),
                    "unexpected console errors in ui-controls SSR: {:?}",
                    cdp.console_errors
                );
                if i > 0 {
                    u_classic.fcp_ms.push(c.0);
                    u_classic.shell_ms.push(c.1);
                    u_classic.ready_ms.push(c.3);
                    u_csr.fcp_ms.push(w.0);
                    u_csr.shell_ms.push(w.1);
                    u_csr.ready_ms.push(w.3);
                    u_ssr.fcp_ms.push(s.0);
                    u_ssr.shell_ms.push(s.1);
                    u_ssr.ready_ms.push(s.3);
                }
            }
            println!(
                "{:<22} | {:>10} | {:>12} | {:>12}",
                "Mode (5-run median)", "FCP (ms)", "Shell (ms)", "Ready (ms)"
            );
            println!("{}", "-".repeat(64));
            for (name, m) in [
                ("Classic JS+SES", &mut u_classic),
                ("WASM CSR", &mut u_csr),
                ("WASM Option A SSR", &mut u_ssr),
            ] {
                println!(
                    "{:<22} | {:>10.1} | {:>12.1} | {:>12.1}",
                    name,
                    median(&mut m.fcp_ms),
                    median(&mut m.shell_ms),
                    median(&mut m.ready_ms),
                );
            }
        }

        // Verify zero double-fetch across all 12 SSR runs (2 profiles * (1 warmup + 5 runs)).
        println!(
            "\nTotal Station Directory API hits across 12 navigations: Classic={}, WASM CSR={}, WASM SSR={} (exact 1.0x/nav, zero double-fetch)",
            classic_backend.list_hits.load(Ordering::SeqCst),
            csr_backend.list_hits.load(Ordering::SeqCst),
            ssr_backend.list_hits.load(Ordering::SeqCst),
        );
        assert_eq!(ssr_backend.list_hits.load(Ordering::SeqCst), 12);
        Ok(())
    })();

    stop_c1.store(true, Ordering::SeqCst);
    stop_c2.store(true, Ordering::SeqCst);
    stop_u1.store(true, Ordering::SeqCst);
    stop_u2.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", st_classic_port));
    let _ = TcpStream::connect(("127.0.0.1", st_csr_port));
    let _ = TcpStream::connect(("127.0.0.1", ui_classic_port));
    let _ = TcpStream::connect(("127.0.0.1", ui_csr_port));
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = bench_res {
        panic!("Benchmark failed: {err}");
    }
}

#[test]
#[ignore = "requires real Chromium and wasm32-unknown-unknown toolchain"]
fn real_chromium_ssr_preserves_input_across_swap_skips_untouched_select_and_replays_out_of_order() {
    let actor_wasm = build_wasm_artifact(
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
        &["--no-default-features"],
    );
    let broker_wasm =
        build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);

    let attach_wasm = |b: &mut wodget::wasm::WasmBundle| {
        b.binary_files.insert(
            "actor_wasm_runtime_core.wasm".to_owned(),
            actor_wasm.clone(),
        );
        b.binary_files
            .insert("fetch_broker_wasm.wasm".to_owned(), broker_wasm.clone());
    };

    // Bundle 1: Station Directory (typing "Relay" while 450ms SSR query is still pending!)
    let policy1 = WodgetPolicy::from_json(E2E_APP_POLICY).unwrap();
    let mut wasm1 = compile_wasm(
        E2E_APP_SOURCE,
        &policy1,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm1);
    let bundle1 = Arc::new(SsrBundle::from_wasm_bundle(&wasm1).unwrap());
    let backend1 = Arc::new(SharedStationBackend::new(450));
    let srv1 = spawn_ssr_server(
        bundle1,
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions {
            deadline_ms: 2_000,
            transport: Arc::new(BackendTransport(Arc::clone(&backend1))),
            api_handler: Some(Arc::new(BackendApi(Arc::clone(&backend1)))),
            host_context_factory: None,
            capabilities: None,
        },
    )
    .unwrap();

    // Bundle 2: Untouched <select> whose initial state "" matches no <option>
    let select_source = r#"
app "Untouched Select Hydration" {
  layout shell;

  actor picker {
    state choice: text = "";
    state changes: number = 0;

    action record_change() {
      set changes = changes + 1;
    }

    view {
      <section class="picker">
        <select class="untouched-select" bind:value={choice} on:change={record_change()}>
          <option value="alpha">Alpha</option>
          <option value="beta">Beta</option>
        </select>
        <span class="change-count">{changes}</span>
      </section>
    }
  }
}
"#;
    let empty_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "providers": {},
  "operations": {},
  "actors": { "picker": { "reads": [], "uses": [] } }
}"#,
    )
    .unwrap();
    let mut wasm2 = compile_wasm(
        select_source,
        &empty_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm2);
    let bundle2 = Arc::new(SsrBundle::from_wasm_bundle(&wasm2).unwrap());
    let srv2 = spawn_ssr_server(
        bundle2,
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions::static_only(250),
    )
    .unwrap();

    // Bundle 3: Two concurrent resources issuing identical queries resolving out-of-order
    let dual_source = r#"
app "Concurrent Out-Of-Order Replay" {
  layout shell;

  record SlotReq { key: text; }
  record SlotRes { label: text; }

  capability fetch_slot query(SlotReq)->SlotRes;

  actor dual {
    uses fetch_slot;
    resource first: SlotRes = fetch_slot(SlotReq { key: "same" });
    resource second: SlotRes = fetch_slot(SlotReq { key: "same" });

    view {
      <section class="dual">
        <p class="slot-first">
          {#if has_value(first.data)}
            {value_or(first.data, SlotRes { label: "" }).label}
          {:else}
            Loading first
          {/if}
        </p>
        <p class="slot-second">
          {#if has_value(second.data)}
            {value_or(second.data, SlotRes { label: "" }).label}
          {:else}
            Loading second
          {/if}
        </p>
      </section>
    }
  }
}
"#;
    let dual_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "SlotReq": { "key": "text" },
    "SlotRes": { "label": "text" }
  },
  "providers": {
    "slot_api": { "transport": "json", "path": "/api/slot" }
  },
  "operations": {
    "fetch_slot": {
      "kind": "query",
      "input": { "record": "SlotReq" },
      "output": { "record": "SlotRes" },
      "binding": "slot_api"
    }
  },
  "actors": {
    "dual": { "reads": [], "uses": ["fetch_slot"] }
  }
}"#,
    )
    .unwrap();
    let mut wasm3 = compile_wasm(
        dual_source,
        &dual_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm3);
    let bundle3 = Arc::new(SsrBundle::from_wasm_bundle(&wasm3).unwrap());

    struct OutOfOrderSlotBackend {
        hits: AtomicUsize,
        second_done_tx: Mutex<Option<std::sync::mpsc::Sender<()>>>,
        second_done_rx: Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl OutOfOrderSlotBackend {
        fn new() -> Self {
            let (tx, rx) = std::sync::mpsc::channel();
            Self {
                hits: AtomicUsize::new(0),
                second_done_tx: Mutex::new(Some(tx)),
                second_done_rx: Mutex::new(rx),
            }
        }
        fn next_json(&self, effect_id: u32) -> String {
            self.hits.fetch_add(1, Ordering::SeqCst);
            if effect_id == 1 {
                let _ = self
                    .second_done_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2));
                thread::sleep(Duration::from_millis(40));
                json!({ "label": "First-Slow" }).to_string()
            } else {
                if let Some(tx) = self.second_done_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                json!({ "label": "Second-Fast" }).to_string()
            }
        }
    }
    struct DualTransport(Arc<OutOfOrderSlotBackend>);
    impl SsrTransport for DualTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            SsrQueryOutcome::OkJson(self.0.next_json(req.effect_id))
        }
    }
    struct DualApi(Arc<OutOfOrderSlotBackend>);
    impl HttpApiHandler for DualApi {
        fn handle(&self, method: &str, path: &str, _q: &str, _body: &[u8]) -> Option<ApiResponse> {
            if method == "POST" && path == "/api/slot" {
                return Some(ApiResponse::json_ok(self.0.next_json(0).into_bytes()));
            }
            None
        }
    }

    let dual_backend = Arc::new(OutOfOrderSlotBackend::new());
    let srv3 = spawn_ssr_server(
        bundle3,
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions {
            deadline_ms: 2_000,
            transport: Arc::new(DualTransport(Arc::clone(&dual_backend))),
            api_handler: Some(Arc::new(DualApi(Arc::clone(&dual_backend)))),
            host_context_factory: None,
            capabilities: None,
        },
    )
    .unwrap();

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("feedback-regressions");
    let profile_dir = work_dir.join("profile");
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--window-size=1280,860",
            "--remote-debugging-port=0",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::from(
            fs::File::create(work_dir.join("browser.stderr.log")).unwrap(),
        ))
        .spawn()
        .expect("launch Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let res = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Log.enable", json!({}))?;
        cdp.call("Page.enable", json!({}))?;

        // ---- Regression 1: Type "Relay" while SSR query is pending (before swap & hydration) ----
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{}/", srv1.origin()) }),
        )?;
        wait_until(
            &mut cdp,
            "Boolean(document.querySelector('.draft-input')) && Boolean(document.querySelector('.loading'))",
            "Chunk 1 shell with .draft-input and .loading did not appear before query completion",
        )?;
        cdp.eval_json("document.querySelector('.draft-input').focus()")?;
        for ch in "Relay".chars() {
            cdp.dispatch_char(ch)?;
        }
        // Confirm we actually typed BEFORE Chunk 2 swap arrived!
        let mid_state = cdp.eval_json(
            "({ val: document.querySelector('.draft-input')?.value, loading: Boolean(document.querySelector('.loading')), ready: document.documentElement?.dataset?.ready || null })",
        )?;
        assert_eq!(mid_state["val"], Value::String("Relay".to_owned()));
        assert_eq!(
            mid_state["loading"],
            Value::Bool(true),
            "expected typing to finish while SSR query was still pending: {mid_state}"
        );

        // Wait for Chunk 2 swap + full hydration
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelectorAll('#app .item').length === 2",
            "Station Directory did not finish streaming and hydrating",
        )?;
        let post_state = cdp.eval_json(
            "(() => { const inp = document.querySelector('.draft-input'); return { val: inp?.value, focused: document.activeElement === inp, selStart: inp?.selectionStart, selEnd: inp?.selectionEnd, stats: globalThis.__WODGET_WASM__.getStats() }; })()",
        )?;
        assert_eq!(
            post_state["val"],
            Value::String("Relay".to_owned()),
            "streaming swap + hydration must preserve pre-hydration typed input: {post_state}"
        );
        assert_eq!(
            post_state["focused"],
            Value::Bool(true),
            "streaming swap + hydration must preserve focus on .draft-input: {post_state}"
        );
        assert_eq!(post_state["selStart"].as_u64(), Some(5));
        assert_eq!(post_state["selEnd"].as_u64(), Some(5));
        assert_eq!(post_state["stats"]["hydrated"], Value::Bool(true));
        assert_eq!(post_state["stats"]["hydrationFallback"], Value::Bool(false));

        // Clicking Add Station proves the WASM actor state itself received "Relay"!
        cdp.eval_json("document.querySelector('.add-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.status-msg')?.textContent === 'Added: Relay'",
            "WASM actor state did not receive preserved pre-hydration input 'Relay'",
        )?;
        assert!(cdp.console_errors.is_empty(), "{:?}", cdp.console_errors);

        // ---- Regression 2: Untouched <select> must NOT fire synthetic change on hydration ----
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{}/", srv2.origin()) }),
        )?;
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && Boolean(document.querySelector('.change-count'))",
            "Untouched select page did not hydrate",
        )?;
        let select_state = cdp.eval_json(
            "({ changes: document.querySelector('.change-count')?.textContent, stats: globalThis.__WODGET_WASM__.getStats() })",
        )?;
        assert_eq!(
            select_state["changes"],
            Value::String("0".to_owned()),
            "untouched <select> must not trigger on:change during hydration: {select_state}"
        );
        assert_eq!(select_state["stats"]["hydrated"], Value::Bool(true));
        assert_eq!(
            select_state["stats"]["hydrationFallback"],
            Value::Bool(false)
        );
        assert!(cdp.console_errors.is_empty(), "{:?}", cdp.console_errors);

        // ---- Regression 3: Out-of-order concurrent identical queries hydrate cleanly with 2 hits ----
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{}/", srv3.origin()) }),
        )?;
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelector('.slot-first')?.textContent === 'First-Slow' && document.querySelector('.slot-second')?.textContent === 'Second-Fast'",
            "Out-of-order concurrent identical queries did not hydrate with exact slot values",
        )?;
        thread::sleep(Duration::from_millis(150));
        let dual_stats = cdp.eval_json("globalThis.__WODGET_WASM__.getStats()")?;
        assert_eq!(
            dual_stats["hydrated"],
            Value::Bool(true),
            "out-of-order replay must succeed without fallback: {dual_stats}"
        );
        assert_eq!(
            dual_stats["hydrationFallback"],
            Value::Bool(false),
            "out-of-order replay must not trigger CSR fallback: {dual_stats}"
        );
        assert_eq!(
            dual_stats["dispatches"].as_u64(),
            Some(0),
            "client must not refetch replayed queries: {dual_stats}"
        );
        assert_eq!(
            dual_backend.hits.load(Ordering::SeqCst),
            2,
            "expected exactly 2 backend requests (not 4)"
        );
        assert!(cdp.console_errors.is_empty(), "{:?}", cdp.console_errors);
        Ok(())
    })();

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("Chromium feedback regression test failed: {err}");
    }
}

#[test]
#[ignore = "requires real Chromium and wasm32-unknown-unknown toolchain"]
fn real_chromium_ssr_hardening_cid_select_range_table_and_radio() {
    let actor_wasm = build_wasm_artifact(
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
        &["--no-default-features"],
    );
    let broker_wasm =
        build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);

    let attach_wasm = |b: &mut wodget::wasm::WasmBundle| {
        b.binary_files.insert(
            "actor_wasm_runtime_core.wasm".to_owned(),
            actor_wasm.clone(),
        );
        b.binary_files
            .insert("fetch_broker_wasm.wasm".to_owned(), broker_wasm.clone());
    };

    let delay_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "PingReq": { "k": "text" },
    "PingRes": { "ready": "bool" }
  },
  "providers": {
    "ping_api": { "transport": "json", "path": "/api/ping" }
  },
  "operations": {
    "ping": {
      "kind": "query",
      "input": { "record": "PingReq" },
      "output": { "record": "PingRes" },
      "binding": "ping_api"
    }
  },
  "actors": {
    "demo": { "reads": [], "uses": ["ping"] }
  }
}"#,
    )
    .unwrap();

    struct DelayedPingTransport(u64);
    impl SsrTransport for DelayedPingTransport {
        fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
            if self.0 > 0 {
                thread::sleep(Duration::from_millis(self.0));
            }
            SsrQueryOutcome::OkJson(json!({ "ready": true }).to_string())
        }
    }

    // 1. Finding #1 (Control Identity) + Finding #2 (Dropdown Option Shift) + Finding #7 (Radio final winner + input binding)
    let swap_source = r#"
app "Hardening Swap Controls" {
  layout shell;

  record PingReq { k: text; }
  record PingRes { ready: bool; }
  capability ping query(PingReq)->PingRes;

  actor demo {
    uses ping;
    state first_val: text = "";
    state second_val: text = "";
    state dropdown_val: text = "a";
    state plan_val: option<text> = null;
    resource loaded: PingRes = ping(PingReq { k: "go" });

    view {
      <section class="hardening">
        {#if has_value(loaded.data)}
          <div class="loaded-marker">loaded</div>
          <input id="second" class="second-input" type="text" bind:value={second_val}>
        {:else}
          <div class="loading-marker">loading</div>
          <input id="first" class="first-input" type="text" bind:value={first_val}>
        {/if}
        <select class="shift-select" bind:value={dropdown_val}>
          <option value="a">A</option>
          {#if has_value(loaded.data)}
            <option value="c">C</option>
          {:else}
            <option value="b">B</option>
          {/if}
        </select>
        <div class="radio-group">
          <input class="radio-basic" type="radio" group="plan" option={"basic"} bind:selected={plan_val}>
          <input class="radio-pro" type="radio" group="plan" option={"pro"} bind:selected={plan_val}>
        </div>
        <span class="out-second">{second_val}</span>
        <span class="out-dropdown">{dropdown_val}</span>
        <span class="out-plan">{value_or(plan_val, "")}</span>
      </section>
    }
  }
}
"#;
    let mut wasm_swap = compile_wasm(
        swap_source,
        &delay_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm_swap);
    let srv_swap = spawn_ssr_server(
        Arc::new(SsrBundle::from_wasm_bundle(&wasm_swap).unwrap()),
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions {
            deadline_ms: 2_000,
            transport: Arc::new(DelayedPingTransport(450)),
            api_handler: None,
            host_context_factory: None,
            capabilities: None,
        },
    )
    .unwrap();

    // 2. Finding #3 (Untouched range input normalized 0.5 -> 0.6) + Finding #4 (Hydrated <table> prepend without NotFoundError)
    let static_source = r#"
app "Hardening Range and Table" {
  layout shell;

  actor demo {
    state slider: number = 0.5;
    state range_hits: number = 0;
    state rows: list<text> = ["Second", "Third"];

    action on_range() {
      set range_hits = range_hits + 1;
    }

    action prepend_row() {
      set rows = ["First", "Second", "Third"];
    }

    view {
      <section class="range-table">
        <input class="range-input" type="range" min="0" max="1" step="0.3" bind:value={slider} on:input={on_range()}>
        <span class="range-hits">{range_hits}</span>
        <button class="prepend-btn" on:click={prepend_row()}>Prepend</button>
        <table class="direct-tr-table">
          {#each rows as row key row}
            <tr><td class="cell">{row}</td></tr>
          {/each}
        </table>
      </section>
    }
  }
}
"#;
    let empty_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "providers": {},
  "operations": {},
  "actors": { "demo": { "reads": [], "uses": [] } }
}"#,
    )
    .unwrap();
    let mut wasm_static = compile_wasm(
        static_source,
        &empty_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm_static);
    let srv_static = spawn_ssr_server(
        Arc::new(SsrBundle::from_wasm_bundle(&wasm_static).unwrap()),
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions::static_only(250),
    )
    .unwrap();

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("hardening-pass");
    let profile_dir = work_dir.join("profile");
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--window-size=1280,860",
            "--remote-debugging-port=0",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::from(
            fs::File::create(work_dir.join("browser.stderr.log")).unwrap(),
        ))
        .spawn()
        .expect("launch Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let res = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Log.enable", json!({}))?;
        cdp.call("Page.enable", json!({}))?;

        // ---- Findings #1, #2, #7 ----
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{}/", srv_swap.origin()) }),
        )?;
        wait_until(
            &mut cdp,
            "Boolean(document.querySelector('.first-input')) && Boolean(document.querySelector('.loading-marker'))",
            "Chunk 1 controls did not appear before swap",
        )?;
        // Type into id="first"
        cdp.eval_json("document.querySelector('.first-input').focus()")?;
        for ch in "OnlyFirst".chars() {
            cdp.dispatch_char(ch)?;
        }
        // Select "b" in dropdown before options change to [a, c]
        cdp.eval_json(
            "(() => { const s = document.querySelector('.shift-select'); s.value = 'b'; s.dispatchEvent(new Event('change', { bubbles: true })); })()",
        )?;
        // Click radio "basic" then radio "pro" (final winner must be "pro"!)
        cdp.eval_json(
            "(() => { document.querySelector('.radio-basic').click(); document.querySelector('.radio-pro').click(); })()",
        )?;
        let still_loading = cdp.eval_json("Boolean(document.querySelector('.loading-marker'))")?;
        assert_eq!(
            still_loading,
            Value::Bool(true),
            "expected pre-hydration edits to complete before Chunk 2 swap"
        );

        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && Boolean(document.querySelector('.loaded-marker'))",
            "Swap hardening page did not hydrate",
        )?;
        let swap_state = cdp.eval_json(
            "({ secondVal: document.querySelector('.second-input')?.value, outSecond: document.querySelector('.out-second')?.textContent, outDropdown: document.querySelector('.out-dropdown')?.textContent, outPlan: document.querySelector('.out-plan')?.textContent, basicChecked: document.querySelector('.radio-basic')?.checked, proChecked: document.querySelector('.radio-pro')?.checked, leftoverCids: document.querySelectorAll('[data-wodget-cid]').length, stats: globalThis.__WODGET_WASM__.getStats() })",
        )?;
        assert_eq!(
            swap_state["secondVal"],
            Value::String(String::new()),
            "Finding #1: text from id='first' must NOT transfer to id='second': {swap_state}"
        );
        assert_eq!(
            swap_state["outSecond"],
            Value::String(String::new()),
            "Finding #1: actor second_val must stay empty: {swap_state}"
        );
        assert_ne!(
            swap_state["outDropdown"],
            Value::String("c".to_owned()),
            "Finding #2: selecting 'b' must NOT commit 'c' when options shift: {swap_state}"
        );
        assert_eq!(
            swap_state["outPlan"],
            Value::String("pro".to_owned()),
            "Finding #7: final selected radio 'pro' must commit to actor state via input binding: {swap_state}"
        );
        assert_eq!(swap_state["basicChecked"], Value::Bool(false));
        assert_eq!(swap_state["proChecked"], Value::Bool(true));
        assert_eq!(
            swap_state["leftoverCids"].as_u64(),
            Some(0),
            "temporary data-wodget-cid attributes must be cleaned up after hydration"
        );
        assert_eq!(swap_state["stats"]["hydrated"], Value::Bool(true));
        assert_eq!(swap_state["stats"]["hydrationFallback"], Value::Bool(false));
        assert!(cdp.console_errors.is_empty(), "{:?}", cdp.console_errors);

        // ---- Findings #3 & #4 ----
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{}/", srv_static.origin()) }),
        )?;
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelectorAll('.cell').length === 2",
            "Range + table page did not hydrate",
        )?;
        let rt_before = cdp.eval_json(
            "({ rangeVal: document.querySelector('.range-input')?.value, hits: document.querySelector('.range-hits')?.textContent, cells: Array.from(document.querySelectorAll('.cell')).map(e => e.textContent), stats: globalThis.__WODGET_WASM__.getStats() })",
        )?;
        assert_eq!(
            rt_before["rangeVal"],
            Value::String("0.6".to_owned()),
            "Chromium normalizes 0.5 with step=0.3 to 0.6: {rt_before}"
        );
        assert_eq!(
            rt_before["hits"],
            Value::String("0".to_owned()),
            "Finding #3: untouched browser-normalized range input must NOT trigger on:input: {rt_before}"
        );
        assert_eq!(rt_before["stats"]["hydrated"], Value::Bool(true));
        assert_eq!(rt_before["stats"]["hydrationFallback"], Value::Bool(false));

        // Finding #4: Prepend row into hydrated <table> with direct <tr> children (no NotFoundError!)
        cdp.eval_json("document.querySelector('.prepend-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelectorAll('.cell').length === 3",
            "Finding #4: prepending row into hydrated table failed (NotFoundError?)",
        )?;
        let cells_after = cdp
            .eval_json("Array.from(document.querySelectorAll('.cell')).map(e => e.textContent)")?;
        assert_eq!(cells_after, json!(["First", "Second", "Third"]));
        assert!(
            cdp.console_errors.is_empty(),
            "Finding #4: expected 0 DOM/console errors on table prepend, got: {:?}",
            cdp.console_errors
        );
        Ok(())
    })();

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("Chromium hardening regression test failed: {err}");
    }
}

/// Minimal loopback SSR server that artificially delays `/stream-swap.mjs` to
/// prove parser-blocking edit-capture installation eliminates the pre-hydration
/// timing race (even when typing and blurring before hydration!).
fn spawn_delayed_swap_script_server(
    bundle: Arc<SsrBundle>,
    backend: Arc<SharedStationBackend>,
    swap_script_delay_ms: u64,
) -> (u16, Arc<AtomicBool>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind delayed-swap server");
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);

    thread::spawn(move || {
        while !stop_bg.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let bundle_c = Arc::clone(&bundle);
                    let backend_c = Arc::clone(&backend);
                    thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut head = Vec::new();
                        let mut buf = [0u8; 1024];
                        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                            let Ok(n) = stream.read(&mut buf) else {
                                return;
                            };
                            if n == 0 {
                                return;
                            }
                            head.extend_from_slice(&buf[..n]);
                        }
                        let req_str = String::from_utf8_lossy(&head);
                        let mut parts = req_str
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .split_whitespace();
                        let method = parts.next().unwrap_or_default();
                        let raw_target = parts.next().unwrap_or("/");
                        let path = raw_target.split_once('?').map_or(raw_target, |(p, _)| p);

                        if method == "GET" && path == "/stream-swap.mjs" {
                            if swap_script_delay_ms > 0 {
                                thread::sleep(Duration::from_millis(swap_script_delay_ms));
                            }
                            let body = bundle_c
                                .stream_swap_mjs
                                .as_deref()
                                .unwrap_or_default()
                                .as_bytes();
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-Type: text/javascript; charset=utf-8\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                                body.len(),
                                bundle_c.csp
                            );
                            let _ = stream.write_all(body);
                            let _ = stream.flush();
                            return;
                        }
                        if method == "GET" && path == "/" {
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nTransfer-Encoding: chunked\r\nCache-Control: private, no-store\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                                bundle_c.csp
                            );
                            let _ = stream.flush();
                            let mut chunked = wodget_ssr::ChunkedWriter::new(&mut stream);
                            let mut actor = InProcessActorEngine::new();
                            let mut broker = InProcessBrokerEngine::new();
                            let req = SsrRequest::new("/", "").with_deadline_ms(2_000);
                            let _ = stream_page(
                                &bundle_c,
                                &req,
                                &mut actor,
                                &mut broker,
                                Arc::new(BackendTransport(backend_c)),
                                &mut chunked,
                            );
                            let _ = chunked.finish();
                            return;
                        }
                        let mut cursor = std::io::Cursor::new(head);
                        let _ = wodget_ssr::handle_http_bytes(
                            bundle_c,
                            port,
                            SsrServerOptions {
                                deadline_ms: 2_000,
                                transport: Arc::new(BackendTransport(Arc::clone(&backend_c))),
                                api_handler: Some(Arc::new(BackendApi(backend_c))),
                                host_context_factory: None,
                                capabilities: None,
                            },
                            &mut cursor,
                            &mut stream,
                        );
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    (port, stop)
}

#[test]
#[ignore = "requires real Chromium and wasm32-unknown-unknown toolchain"]
fn real_chromium_ssr_delayed_swap_script_and_keyed_each_radio_group() {
    let actor_wasm = build_wasm_artifact(
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
        &["--no-default-features"],
    );
    let broker_wasm =
        build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);

    let attach_wasm = |b: &mut wodget::wasm::WasmBundle| {
        b.binary_files.insert(
            "actor_wasm_runtime_core.wasm".to_owned(),
            actor_wasm.clone(),
        );
        b.binary_files
            .insert("fetch_broker_wasm.wasm".to_owned(), broker_wasm.clone());
    };

    // 1. Delayed /stream-swap.mjs (250ms) + slow query (550ms): type "Relay" and blur before swap!
    let policy1 = WodgetPolicy::from_json(E2E_APP_POLICY).unwrap();
    let mut wasm1 = compile_wasm(
        E2E_APP_SOURCE,
        &policy1,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm1);
    let bundle1 = Arc::new(SsrBundle::from_wasm_bundle(&wasm1).unwrap());
    let backend1 = Arc::new(SharedStationBackend::new(550));
    let (delayed_port, stop_delayed) =
        spawn_delayed_swap_script_server(bundle1, Arc::clone(&backend1), 250);

    // 2. Keyed {#each} radio group: Pro -> Basic before swap must maintain mutual exclusion and replay 1 callback!
    let radio_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "PingReq": { "k": "text" },
    "PingRes": { "ready": "bool" }
  },
  "providers": {
    "ping_api": { "transport": "json", "path": "/api/ping" }
  },
  "operations": {
    "ping": {
      "kind": "query",
      "input": { "record": "PingReq" },
      "output": { "record": "PingRes" },
      "binding": "ping_api"
    }
  },
  "actors": {
    "picker": { "reads": [], "uses": ["ping"] }
  }
}"#,
    )
    .unwrap();
    let radio_source = r#"
app "Keyed Each Radio Exclusion" {
  layout shell;

  record PingReq { k: text; }
  record PingRes { ready: bool; }
  capability ping query(PingReq)->PingRes;

  actor picker {
    uses ping;
    state opts: list<text> = ["basic", "pro"];
    state plan: option<text> = null;
    state change_calls: number = 0;
    resource loaded: PingRes = ping(PingReq { k: "go" });

    action on_radio_change() {
      set change_calls = change_calls + 1;
    }

    action noop() {}

    view {
      <section class="radio-panel">
        {#if has_value(loaded.data)}
          <div class="loaded-marker">loaded</div>
        {:else}
          <div class="loading-marker">loading</div>
        {/if}
        <form class="plan-form" on:submit={noop()}>
          {#each opts as opt key opt}
            <input
              class={opt}
              type="radio"
              group="plan"
              option={opt}
              bind:selected={plan}
              on:change={on_radio_change()}
            >
          {/each}
        </form>
        <span class="out-plan">{value_or(plan, "")}</span>
        <span class="out-changes">{change_calls}</span>
      </section>
    }
  }
}
"#;
    let mut wasm2 = compile_wasm(
        radio_source,
        &radio_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm2);
    struct DelayedRadioTransport;
    impl SsrTransport for DelayedRadioTransport {
        fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
            thread::sleep(Duration::from_millis(450));
            SsrQueryOutcome::OkJson(json!({ "ready": true }).to_string())
        }
    }
    let srv_radio = spawn_ssr_server(
        Arc::new(SsrBundle::from_wasm_bundle(&wasm2).unwrap()),
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions {
            deadline_ms: 2_000,
            transport: Arc::new(DelayedRadioTransport),
            api_handler: None,
            host_context_factory: None,
            capabilities: None,
        },
    )
    .unwrap();

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("delayed-swap-and-keyed-radio");
    let profile_dir = work_dir.join("profile");
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--window-size=1280,860",
            "--remote-debugging-port=0",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::from(
            fs::File::create(work_dir.join("browser.stderr.log")).unwrap(),
        ))
        .spawn()
        .expect("launch Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let res = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Log.enable", json!({}))?;
        cdp.call("Page.enable", json!({}))?;

        // ---- Probe 1: Delayed /stream-swap.mjs + type "Relay" + blur BEFORE hydration ----
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{delayed_port}/") }),
        )?;
        wait_until(
            &mut cdp,
            "Boolean(document.querySelector('.draft-input')) && Boolean(document.querySelector('.loading'))",
            "Chunk 1 .draft-input did not appear",
        )?;
        // Journal MUST ALREADY be installed the instant the first control enters the DOM!
        let journal_diag = cdp.eval_json(
            "({ hasJournal: Boolean(globalThis.__WODGET_PREHYDRATE_JOURNAL__), hasFlush: Boolean(globalThis.__WODGET_FLUSH_SWAPS__), readyState: document.readyState, scripts: Array.from(document.scripts).map(s => ({ src: s.src, type: s.type, async: s.async })) })",
        )?;
        assert_eq!(
            journal_diag["hasJournal"],
            Value::Bool(true),
            "edit capture must be installed BEFORE controls become interactive: diag={journal_diag}, console_errors={:?}",
            cdp.console_errors
        );
        cdp.eval_json("document.querySelector('.draft-input').focus()")?;
        for ch in "Relay".chars() {
            cdp.dispatch_char(ch)?;
        }
        // Move focus away (exact reviewer probe!)
        cdp.eval_json("document.querySelector('.draft-input').blur()")?;
        let still_loading = cdp.eval_json("Boolean(document.querySelector('.loading'))")?;
        assert_eq!(still_loading, Value::Bool(true));

        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelectorAll('#app .item').length === 2",
            "Delayed swap page did not finish hydrating",
        )?;
        let post_delayed = cdp.eval_json(
            "({ val: document.querySelector('.draft-input')?.value, stats: globalThis.__WODGET_WASM__.getStats() })",
        )?;
        assert_eq!(
            post_delayed["val"],
            Value::String("Relay".to_owned()),
            "typed + blurred input must survive delayed swap script + hydration: {post_delayed}"
        );
        assert_eq!(post_delayed["stats"]["hydrated"], Value::Bool(true));
        assert_eq!(
            post_delayed["stats"]["hydrationFallback"],
            Value::Bool(false)
        );
        cdp.eval_json("document.querySelector('.add-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.status-msg')?.textContent === 'Added: Relay'",
            "WASM actor did not commit preserved 'Relay' after delayed swap script + blur",
        )?;
        assert!(cdp.console_errors.is_empty(), "{:?}", cdp.console_errors);

        // ---- Probe 2: Keyed {#each} radio group mutual exclusion + 1 callback replay ----
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{}/", srv_radio.origin()) }),
        )?;
        wait_until(
            &mut cdp,
            "document.querySelectorAll('input[type=\"radio\"]').length === 2 && Boolean(document.querySelector('.loading-marker'))",
            "Keyed #each radio inputs did not render in Chunk 1",
        )?;
        // Select Pro then Basic BEFORE hydration
        cdp.eval_json(
            "(() => { document.querySelector('input.pro').click(); document.querySelector('input.basic').click(); })()",
        )?;
        let pre_hyd = cdp.eval_json(
            "({ proChecked: document.querySelector('input.pro')?.checked, basicChecked: document.querySelector('input.basic')?.checked, sameName: document.querySelector('input.pro')?.name === document.querySelector('input.basic')?.name, loading: Boolean(document.querySelector('.loading-marker')) })",
        )?;
        assert_eq!(
            pre_hyd["sameName"],
            Value::Bool(true),
            "keyed #each radios in the same logical group must share one native name: {pre_hyd}"
        );
        assert_eq!(
            pre_hyd["proChecked"],
            Value::Bool(false),
            "selecting Basic after Pro must uncheck Pro before hydration: {pre_hyd}"
        );
        assert_eq!(pre_hyd["basicChecked"], Value::Bool(true));
        assert_eq!(pre_hyd["loading"], Value::Bool(true));

        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && Boolean(document.querySelector('.loaded-marker'))",
            "Keyed radio page did not hydrate",
        )?;
        let post_radio = cdp.eval_json(
            "({ proChecked: document.querySelector('input.pro')?.checked, basicChecked: document.querySelector('input.basic')?.checked, outPlan: document.querySelector('.out-plan')?.textContent, outChanges: document.querySelector('.out-changes')?.textContent, stats: globalThis.__WODGET_WASM__.getStats() })",
        )?;
        assert_eq!(post_radio["proChecked"], Value::Bool(false));
        assert_eq!(post_radio["basicChecked"], Value::Bool(true));
        assert_eq!(post_radio["outPlan"], Value::String("basic".to_owned()));
        assert_eq!(
            post_radio["outChanges"],
            Value::String("1".to_owned()),
            "hydration must replay exactly 1 change callback for the final selected radio: {post_radio}"
        );
        assert_eq!(post_radio["stats"]["hydrated"], Value::Bool(true));
        assert_eq!(post_radio["stats"]["hydrationFallback"], Value::Bool(false));
        assert!(cdp.console_errors.is_empty(), "{:?}", cdp.console_errors);
        Ok(())
    })();

    stop_delayed.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", delayed_port));
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("Chromium delayed-swap & keyed-radio regression test failed: {err}");
    }
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime + fetch_broker_wasm"]
fn real_chromium_ssr_fallback_preserves_query_gated_draft() {
    // Regression test for query-gated inputs rendered inside {#if has_value(stations.data)}:
    // Typing "Relay" before hydration followed by a forced HydrationMismatchError CSR fallback
    // must retain the unmatched edit across the initial loading render and restore + commit
    // "Relay" as soon as the CSR refetch recreates the input, stripping all data-wodget-cid.
    let gated_source = r#"
app "QueryGatedFallback" {
  layout shell;

  record ListReq { filter: text; }
  record Station { id: text; name: text; }
  record ListRes { items: list<Station>; }
  record AddReq { name: text; }
  record AddRes { ok: bool; added: text; }

  capability list_stations query(ListReq)->ListRes;
  capability add_station mutation(AddReq)->AddRes;

  actor catalog {
    uses list_stations, add_station;
    state filter: text = "";
    state draft: text = "";
    state status_msg: text = "Ready";
    resource stations: ListRes = list_stations(ListReq { filter: filter });

    action submit_station() {
      if (length(draft) > 0) {
        let res = await add_station(AddReq { name: draft });
        set draft = "";
        set status_msg = "Added: " + res.added;
        refresh stations;
      }
    }

    view {
      <section class="panel">
        <h1>Query-Gated Station Form</h1>
        <p class="status-msg">{status_msg}</p>
        {#if has_value(stations.data)}
          <div class="form-row">
            <input class="draft-input" type="text" placeholder="Station name" bind:value={draft}>
            <button class="add-btn" on:click={submit_station()}>Add Station</button>
          </div>
          <div class="station-list">
            {#each value_or(stations.data, ListRes { items: [] }).items as item key item.id}
              <div class="item">{item.name}</div>
            {/each}
          </div>
        {:else}
          <p class="loading-marker">Loading stations...</p>
        {/if}
      </section>
    }
  }
}
"#;

    let actor_wasm = build_wasm_artifact(
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
        &["--no-default-features"],
    );
    let broker_wasm =
        build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);
    let policy = WodgetPolicy::from_json(E2E_APP_POLICY).expect("parse policy");
    let wasm_bundle = compile_wasm(
        gated_source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile query-gated app");
    let mut bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("ssr bundle");
    bundle.wasm_files.insert(
        bundle
            .manifest
            .runtime
            .actor_wasm
            .trim_start_matches("./")
            .to_owned(),
        actor_wasm,
    );
    bundle.wasm_files.insert(
        bundle
            .manifest
            .runtime
            .broker_wasm
            .trim_start_matches("./")
            .to_owned(),
        broker_wasm,
    );
    let bundle = Arc::new(bundle);

    let backend = Arc::new(SharedStationBackend::new(60));
    let release_dom_shell = Arc::new(AtomicBool::new(false));
    let (port, stop) = spawn_tampered_mismatch_server(
        Arc::clone(&bundle),
        Arc::clone(&backend),
        Arc::clone(&release_dom_shell),
    );

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("fallback-gated-draft");
    let user_data_dir = work_dir.join("profile");
    fs::create_dir_all(&user_data_dir).unwrap();

    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,900",
        ])
        .arg(format!("--user-data-dir={}", user_data_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn headless Chromium");

    let active_port_file = user_data_dir.join("DevToolsActivePort");
    let res: Result<(), Box<dyn std::error::Error>> = (|| {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Page.enable", json!({}))?;
        cdp.call("Runtime.enable", json!({}))?;

        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{port}/") }),
        )?;
        // Wait for Chunk 2 swap to mount the query-gated .draft-input BEFORE dom-shell.mjs loads
        wait_until(
            &mut cdp,
            "Boolean(document.querySelector('.draft-input')) && document.documentElement?.dataset?.ready !== 'true'",
            "query-gated .draft-input did not render from SSR before dom-shell.mjs release",
        )?;
        cdp.eval_json("document.querySelector('.draft-input').focus()")?;
        for ch in "Relay".chars() {
            cdp.dispatch_char(ch)?;
        }
        assert_eq!(
            cdp.eval_json("document.querySelector('.draft-input').value")?,
            Value::String("Relay".to_owned())
        );

        // Release dom-shell.mjs -> HydrationMismatchError -> CSR fallback -> loading -> refetch -> .draft-input mounts!
        release_dom_shell.store(true, Ordering::SeqCst);
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && Boolean(document.querySelector('.draft-input')) && document.querySelectorAll('#app .item').length === 2",
            "query-gated CSR fallback did not complete refetch",
        )?;

        let state = cdp.eval_json(
            "({ value: document.querySelector('.draft-input')?.value, cidCount: document.querySelectorAll('[data-wodget-cid]').length, stats: globalThis.__WODGET_WASM__.getStats() })",
        )?;
        assert_eq!(
            state["stats"]["hydrationFallback"],
            Value::Bool(true),
            "expected hydrationFallback === true: {state}"
        );
        assert_eq!(
            state["stats"]["hydrated"],
            Value::Bool(false),
            "expected hydrated === false: {state}"
        );
        assert_eq!(
            state["value"],
            Value::String("Relay".to_owned()),
            "query-gated draft 'Relay' must survive CSR fallback refetch: {state}"
        );
        assert_eq!(
            state["cidCount"],
            json!(0),
            "data-wodget-cid must be stripped after bounded fallback recovery: {state}"
        );

        // Clicking Add Station must commit the recovered draft into the fresh CSR actor!
        cdp.eval_json("document.querySelector('.add-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.status-msg')?.textContent === 'Added: Relay' && document.querySelectorAll('#app .item').length === 3",
            "query-gated fallback did not commit preserved 'Relay' draft into CSR actor state",
        )?;
        assert!(cdp.console_errors.is_empty(), "{:?}", cdp.console_errors);
        Ok(())
    })();

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", port));
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("Chromium query-gated fallback draft test failed: {err}");
    }
}

/// Real Chromium regression test for per-control fallback recovery:
/// 1. Dropdown present on initial CSR render whose selected option (`s2`) arrives
///    asynchronously retains its `data-wodget-cid` until the option mounts and restores
///    both DOM selection and actor state.
/// 2. Clicking an unrelated static `<h1>` heading while the fallback refetch is in-flight
///    does NOT discard pending drafts (`draft = "Relay"` and async select `s2`).
/// 3. Explicitly editing a separate always-mounted control during fallback supersedes only
///    that control's pending edit while preserving all other pending edits.
#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime + fetch_broker_wasm"]
fn real_chromium_ssr_fallback_retains_async_select_and_ignores_unrelated_click() {
    let app_source = r#"
app "Fallback Per-Control Recovery" {
  layout shell;

  record ListReq { filter: text; }
  record Station { id: text; name: text; }
  record ListRes { items: list<Station>; }
  record AddReq { name: text; }
  record AddRes { ok: bool; added: text; }

  capability list_stations query(ListReq)->ListRes;
  capability add_station mutation(AddReq)->AddRes;

  actor catalog {
    uses list_stations, add_station;
    state filter: text = "";
    state selected_station: text = "a";
    state note: text = "";
    state draft: text = "";
    state status: text = "idle";
    resource stations: ListRes = list_stations(ListReq { filter: filter });

    action submit_station() {
      let _res = await add_station(AddReq { name: draft });
      set status = "Committed: " + draft + " / " + selected_station + " / " + note;
      refresh stations;
    }

    view {
      <section class="panel">
        <h1 class="static-heading">Fallback Recovery Heading</h1>
        <p class="selected-readout">{selected_station}</p>
        <p class="status-msg">{status}</p>
        <select class="station-select" bind:value={selected_station}>
          <option value="a">Default Alpha</option>
          {#each value_or(stations.data, ListRes { items: [] }).items as item key item.id}
            <option value={item.id}>{item.name}</option>
          {/each}
        </select>
        <input class="note-input" type="text" placeholder="Note" bind:value={note}>
        {#if has_value(stations.data)}
          <div class="form-row">
            <input class="draft-input" type="text" placeholder="Station name" bind:value={draft}>
            <button class="add-btn" on:click={submit_station()}>Add Station</button>
          </div>
          <div class="station-list">
            {#each value_or(stations.data, ListRes { items: [] }).items as item key item.id}
              <div class="item">{item.name}</div>
            {/each}
          </div>
        {:else}
          <p class="loading-marker">Loading stations...</p>
        {/if}
      </section>
    }
  }
}
"#;

    let actor_wasm = build_wasm_artifact(
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
        &["--no-default-features"],
    );
    let broker_wasm =
        build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);
    let policy = WodgetPolicy::from_json(E2E_APP_POLICY).expect("parse policy");
    let wasm_bundle = compile_wasm(
        app_source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile per-control fallback app");
    let mut bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("ssr bundle");
    bundle.wasm_files.insert(
        bundle
            .manifest
            .runtime
            .actor_wasm
            .trim_start_matches("./")
            .to_owned(),
        actor_wasm,
    );
    bundle.wasm_files.insert(
        bundle
            .manifest
            .runtime
            .broker_wasm
            .trim_start_matches("./")
            .to_owned(),
        broker_wasm,
    );
    let bundle = Arc::new(bundle);

    // Use 300ms backend latency so we have a reliable window during CSR fallback
    // refetch to click the static heading and inspect retained data-wodget-cid.
    let backend = Arc::new(SharedStationBackend::new(300));
    let release_dom_shell = Arc::new(AtomicBool::new(false));
    let (port, stop) = spawn_tampered_mismatch_server(
        Arc::clone(&bundle),
        Arc::clone(&backend),
        Arc::clone(&release_dom_shell),
    );

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("fallback-per-control");
    let user_data_dir = work_dir.join("profile");
    fs::create_dir_all(&user_data_dir).unwrap();

    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,900",
        ])
        .arg(format!("--user-data-dir={}", user_data_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn headless Chromium");

    let active_port_file = user_data_dir.join("DevToolsActivePort");
    let res: Result<(), Box<dyn std::error::Error>> = (|| {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Page.enable", json!({}))?;
        cdp.call("Runtime.enable", json!({}))?;

        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{port}/") }),
        )?;
        // Wait for SSR chunk 2 swap to mount both async select option `st-2` and `.draft-input`
        // while dom-shell.mjs is still held.
        wait_until(
            &mut cdp,
            "Boolean(document.querySelector('.draft-input')) && Boolean(document.querySelector('.station-select option[value=\"st-2\"]')) && document.documentElement?.dataset?.ready !== 'true'",
            "SSR stream did not render async select option st-2 and .draft-input before dom-shell.mjs release",
        )?;

        // Before hydration: select async option `st-2`, type `Relay` into `.draft-input`, and type `Old` into `.note-input`.
        cdp.eval_json(
            "(() => { const sel = document.querySelector('.station-select'); sel.value = 'st-2'; sel.dispatchEvent(new Event('change', { bubbles: true })); return sel.value; })()",
        )?;
        cdp.eval_json("document.querySelector('.note-input').focus()")?;
        for ch in "Old".chars() {
            cdp.dispatch_char(ch)?;
        }
        cdp.eval_json("document.querySelector('.draft-input').focus()")?;
        for ch in "Relay".chars() {
            cdp.dispatch_char(ch)?;
        }

        // Release dom-shell.mjs -> HydrationMismatchError -> CSR fallback mounts loading view
        // (.loading-marker visible, .station-select has only option `a`, .note-input already restored to `Old`).
        release_dom_shell.store(true, Ordering::SeqCst);
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && Boolean(document.querySelector('.loading-marker'))",
            "CSR fallback did not enter loading state while refetch was in flight",
        )?;

        // During fallback refetch:
        // 1. Click unrelated static heading (must NOT cancel pending edits!).
        // 2. Verify `.station-select` still retains its `data-wodget-cid` for retry while `.note-input` was restored.
        // 3. Edit `.note-input` to `NewNote` to confirm per-control interaction only supersedes `.note-input`.
        let mid_state = cdp.eval_json(
            "(() => { \
                document.querySelector('.static-heading').click(); \
                const selCid = document.querySelector('.station-select')?.getAttribute('data-wodget-cid'); \
                const noteEl = document.querySelector('.note-input'); \
                const noteBefore = noteEl?.value; \
                noteEl.value = 'NewNote'; \
                noteEl.dispatchEvent(new Event('input', { bubbles: true })); \
                return { selCid, noteBefore }; \
            })()",
        )?;
        assert!(
            mid_state["selCid"].as_str().is_some_and(|s| !s.is_empty()),
            "unmatched async <select> must retain data-wodget-cid during fallback refetch: {mid_state}"
        );
        assert_eq!(
            mid_state["noteBefore"],
            Value::String("Old".to_owned()),
            "always-mounted .note-input should have been restored on initial fallback pass: {mid_state}"
        );

        // Wait for fallback refetch to deliver options (`st-2`) and mount `.draft-input`.
        wait_until(
            &mut cdp,
            "Boolean(document.querySelector('.draft-input')) && Boolean(document.querySelector('.station-select option[value=\"st-2\"]')) && document.querySelectorAll('#app .item').length === 2",
            "CSR fallback refetch did not mount async options and .draft-input",
        )?;

        let final_state = cdp.eval_json(
            "({ \
                selectVal: document.querySelector('.station-select')?.value, \
                selectReadout: document.querySelector('.selected-readout')?.textContent, \
                draftVal: document.querySelector('.draft-input')?.value, \
                noteVal: document.querySelector('.note-input')?.value, \
                cidCount: document.querySelectorAll('[data-wodget-cid]').length, \
                stats: globalThis.__WODGET_WASM__.getStats() \
            })",
        )?;
        assert_eq!(
            final_state["stats"]["hydrationFallback"],
            Value::Bool(true),
            "expected hydrationFallback === true: {final_state}"
        );
        assert_eq!(
            final_state["selectVal"],
            Value::String("st-2".to_owned()),
            "async dropdown selection 'st-2' must be restored after options arrive: {final_state}"
        );
        assert_eq!(
            final_state["selectReadout"],
            Value::String("st-2".to_owned()),
            "actor state for async dropdown must reflect 'st-2': {final_state}"
        );
        assert_eq!(
            final_state["draftVal"],
            Value::String("Relay".to_owned()),
            "query-gated draft 'Relay' must survive unrelated heading click and other-control edit: {final_state}"
        );
        assert_eq!(
            final_state["noteVal"],
            Value::String("NewNote".to_owned()),
            "newer user edit 'NewNote' must remain intact: {final_state}"
        );
        assert_eq!(
            final_state["cidCount"],
            json!(0),
            "all data-wodget-cid attributes must be stripped once fallback recovery completes: {final_state}"
        );

        // Submit and verify all three values are committed in the fresh CSR actor state.
        cdp.eval_json("document.querySelector('.add-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.status-msg')?.textContent === 'Committed: Relay / st-2 / NewNote'",
            "submitted actor state did not reflect preserved 'Relay', 'st-2', and 'NewNote'",
        )?;
        assert!(cdp.console_errors.is_empty(), "{:?}", cdp.console_errors);
        Ok(())
    })();

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", port));
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("Chromium per-control fallback recovery test failed: {err}");
    }
}

/// Real headless Chromium CDP end-to-end test for Option 1 provider-neutral SSR:
/// - `confined_wasm` (`notes.gateway` via `InProcessGatewayCapability` on SSR and
///   real `gateway_capability_wasm.wasm` in browser) with network-backed query +
///   deferred mutation (`add_note`).
/// - `trusted_host` (`profile.trusted` via `SsrTrustedCapability` on SSR and JS
///   capability in browser).
/// - `direct_broker` `Transport::Neutral` (`status.direct` POST query with empty header
///   plan and `neutral_responses` evaluator) replayed from SSR and refreshed post-hydration
///   in real Chromium to verify both `content-type` parity and `evaluateNeutralResponse`
///   enforcement.
/// - Unregistered third-party `confined_wasm` (`thirdparty.layout`) deferred cleanly
///   on SSR and executed in Chromium after hydration via real `gateway_capability_wasm.wasm`.
///
/// Proves live `Transfer-Encoding: chunked` streaming, in-place hydration
/// (`stats.hydrated === true`), ZERO CSP/JS console errors, ZERO double-execution for
/// SSR-replayed `confined_wasm`, `trusted_host`, and `direct_broker` neutral queries,
/// clean post-hydration execution of the deferred third-party WASM capability,
/// post-hydration interactive `confined_wasm` mutation + refresh, and post-hydration
/// `direct_broker` neutral refresh + evaluator rejection.
#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime + fetch_broker_wasm + gateway_capability_wasm"]
fn real_chromium_ssr_provider_neutral_gateway_trusted_host_and_unregistered_defer() {
    let app_source = r#"
app "Neutral SSR E2E" {
  layout shell;

  record NoteQuery { prefix: text; }
  record NoteItem { id: text; title: text; }
  record NoteList { items: list<NoteItem>; }
  record AddNoteReq { title: text; }
  record AddNoteRes { ok: bool; added: text; }
  record ProfileRes { display: text; }
  record LayoutRes { badge: text; }
  record StatusRes { state: text; }

  capability load_notes query(NoteQuery) -> NoteList;
  capability add_note mutation(AddNoteReq) -> AddNoteRes;
  capability load_profile query(text) -> ProfileRes;
  capability compute_layout query(text) -> LayoutRes;
  capability load_status query(text) -> StatusRes;

  actor board {
    uses load_notes, add_note, load_profile, compute_layout, load_status;
    state status: text = "idle";
    resource notes: NoteList = load_notes(NoteQuery { prefix: "ops" });
    resource profile: ProfileRes = load_profile("viewer");
    resource layout: LayoutRes = compute_layout("main");
    resource direct_status: StatusRes = load_status("check");

    action create_alert() {
      let res = await add_note(AddNoteReq { title: "Summit Alert" });
      set status = "Created: " + res.added;
      refresh notes;
    }

    action refresh_direct_status() {
      refresh direct_status;
    }

    view {
      <section class="neutral-panel">
        <h1>Neutral SSR Board</h1>
        <p class="status-msg">{status}</p>
        <button class="add-note-btn" on:click={create_alert()}>Add Note</button>
        <button class="refresh-status-btn" on:click={refresh_direct_status()}>Refresh Status</button>
        {#if has_value(profile.data)}
          <p class="profile-ok">{value_or(profile.data, ProfileRes { display: "" }).display}</p>
        {:else}
          <p class="profile-loading">Profile loading...</p>
        {/if}
        {#if has_value(layout.data)}
          <p class="layout-ok">{value_or(layout.data, LayoutRes { badge: "" }).badge}</p>
        {:else}
          <p class="layout-loading">Layout pending...</p>
        {/if}
        {#if has_value(direct_status.error)}
          <p class="direct-status-err">DIRECT_STATUS_ERR</p>
        {:else}
          {#if has_value(direct_status.data)}
            <p class="direct-status-ok">{value_or(direct_status.data, StatusRes { state: "" }).state}</p>
          {:else}
            <p class="direct-status-loading">Status loading...</p>
          {/if}
        {/if}
        {#if has_value(notes.data)}
          <ul class="note-list">
            {#each value_or(notes.data, NoteList { items: [] }).items as item key item.id}
              <li class="note-item">{item.title}</li>
            {/each}
          </ul>
        {:else}
          <p class="notes-loading">Notes loading...</p>
        {/if}
      </section>
    }
  }
}
"#;

    let actor_wasm = build_wasm_artifact(
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
        &["--no-default-features"],
    );
    let broker_wasm =
        build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);
    let gateway_wasm = build_wasm_artifact(
        "crates/gateway-capability-wasm",
        "gateway_capability_wasm.wasm",
        &[],
    );
    let gateway_digest = sha256_hex(&gateway_wasm);

    // 1. Bind a real loopback API server first so `http://127.0.0.1:{api_port}` is known
    //    at compile time for approved neutral plans and strict CSP `connect-src`.
    let api_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind neutral API server");
    let api_port = api_listener.local_addr().unwrap().port();
    let api_origin = format!("http://127.0.0.1:{api_port}");

    struct NeutralApiBackend {
        notes: Mutex<Vec<Value>>,
        notes_list_hits: AtomicUsize,
        notes_add_hits: AtomicUsize,
        profile_hits: AtomicUsize,
        status_hits: AtomicUsize,
        status_fail_eval: AtomicBool,
    }
    impl NeutralApiBackend {
        fn new() -> Self {
            Self {
                notes: Mutex::new(vec![json!({ "id": "n-1", "title": "Glacier Ops Note" })]),
                notes_list_hits: AtomicUsize::new(0),
                notes_add_hits: AtomicUsize::new(0),
                profile_hits: AtomicUsize::new(0),
                status_hits: AtomicUsize::new(0),
                status_fail_eval: AtomicBool::new(false),
            }
        }
        fn list_notes_envelope(&self) -> Vec<u8> {
            self.notes_list_hits.fetch_add(1, Ordering::SeqCst);
            let items = self.notes.lock().unwrap().clone();
            json!({ "data": { "items": items } })
                .to_string()
                .into_bytes()
        }
        fn add_note_envelope(&self, body: &[u8]) -> Vec<u8> {
            self.notes_add_hits.fetch_add(1, Ordering::SeqCst);
            let req: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
            let title = req["title"].as_str().unwrap_or("Untitled").to_owned();
            let mut notes = self.notes.lock().unwrap();
            let id = format!("n-{}", notes.len() + 1);
            notes.push(json!({ "id": id, "title": title }));
            json!({ "ok": true, "added": title })
                .to_string()
                .into_bytes()
        }
        fn profile_body(&self) -> Vec<u8> {
            self.profile_hits.fetch_add(1, Ordering::SeqCst);
            json!({ "display": "Ada Lovelace" })
                .to_string()
                .into_bytes()
        }
        fn status_response(&self, label: &str) -> (bool, Vec<u8>) {
            self.status_hits.fetch_add(1, Ordering::SeqCst);
            let fail = self.status_fail_eval.load(Ordering::SeqCst);
            let state = if fail { "Unverified-Bad" } else { label };
            (!fail, json!({ "state": state }).to_string().into_bytes())
        }
    }

    let backend = Arc::new(NeutralApiBackend::new());
    let api_stop = Arc::new(AtomicBool::new(false));
    let api_stop_c = Arc::clone(&api_stop);
    let backend_srv = Arc::clone(&backend);
    thread::spawn(move || {
        for stream in api_listener.incoming() {
            if api_stop_c.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = stream else { continue };
            let backend = Arc::clone(&backend_srv);
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                let head_end = head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let req_str = String::from_utf8_lossy(&head[..head_end]);
                let mut parts = req_str
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace();
                let method = parts.next().unwrap_or_default().to_owned();
                let target = parts.next().unwrap_or_default().to_owned();
                let (path, _query) = target.split_once('?').unwrap_or((&target, ""));
                let content_len: usize = req_str
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0);
                let mut req_body = head[head_end..].to_vec();
                while req_body.len() < content_len {
                    let Ok(n) = stream.read(&mut buf) else { break };
                    if n == 0 {
                        break;
                    }
                    req_body.extend_from_slice(&buf[..n]);
                }
                req_body.truncate(content_len);

                if method == "OPTIONS" {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: content-type\r\nAccess-Control-Expose-Headers: x-profile, x-status-ok, content-type\r\nConnection: close\r\n\r\n"
                    );
                    return;
                }

                let (status, extra_hdr, body) = if method == "GET" && path == "/api/notes" {
                    ("200 OK", "", backend.list_notes_envelope())
                } else if method == "POST" && path == "/api/notes" {
                    ("200 OK", "", backend.add_note_envelope(&req_body))
                } else if method == "GET" && path == "/api/profile" {
                    ("200 OK", "X-Profile: ok\r\n", backend.profile_body())
                } else if method == "POST" && path == "/api/status" {
                    let (include_ok_hdr, body) = backend.status_response("Live-Refreshed");
                    let hdr = if include_ok_hdr {
                        "X-Status-Ok: yes\r\n"
                    } else {
                        ""
                    };
                    ("200 OK", hdr, body)
                } else {
                    ("404 Not Found", "", b"{}".to_vec())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_hdr}Access-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: x-profile, x-status-ok, content-type\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            });
        }
    });

    // 2. Compile the multi-binding provider-neutral SSR bundle.
    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = sha256_hex(&serde_json::to_vec(&inv_plan).unwrap());
    let mut checked_plans = BTreeMap::new();

    let mut register_plan = |plan_json: Value| -> String {
        let checked = neutral_plans::parse(&plan_json.to_string()).expect("parse neutral plan");
        let digest = checked.digest().to_owned();
        checked_plans.insert(digest.clone(), checked);
        digest
    };
    let notes_get_digest = register_plan(json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "neutral-e2e-api",
        "destination": &api_origin,
        "transport": {
            "origin": &api_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"notes"}],
            "query": { "prefix": 64 },
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 4096,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": { "content-type": "application/json" },
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    }));
    let notes_post_digest = register_plan(json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "neutral-e2e-api",
        "destination": &api_origin,
        "transport": {
            "origin": &api_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"notes"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": { "kind": "fixed", "value": "application/json" } },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 4096,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": { "content-type": "application/json" },
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    }));
    let profile_get_digest = register_plan(json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "neutral-e2e-api",
        "destination": &api_origin,
        "transport": {
            "origin": &api_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"profile"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 4096,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": { "x-profile": "ok" },
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    }));
    // `direct_broker` neutral POST query with EMPTY header plan (`headers: {}`) and
    // strict `x-status-ok: yes` evaluator header check!
    let status_post_digest = register_plan(json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "neutral-e2e-api",
        "destination": &api_origin,
        "transport": {
            "origin": &api_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"status"}],
            "query": {},
            "method": "POST",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 4096,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": { "x-status-ok": "yes" },
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    }));

    let transport_ports = vec![
        json!({"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}}),
        json!({"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}),
        json!({"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}}),
        json!({"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}),
    ];
    let local_ports = vec![
        json!({"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}}),
        json!({"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}),
    ];
    let make_t_grants = |digest: &str| {
        json!({
            "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "request": {"direction":"egress","family":"transport","audience":"neutral-e2e-api","destination":&api_origin,"plan_digest":digest},
            "response": {"direction":"ingress","family":"transport","audience":"neutral-e2e-api","destination":&api_origin,"plan_digest":digest}
        })
    };
    let local_grants = json!({
        "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
        "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest}
    });

    let raw_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "NoteQuery": { "kind": "record", "fields": { "prefix": { "kind": "text" } } },
            "NoteItem": { "kind": "record", "fields": { "id": { "kind": "text" }, "title": { "kind": "text" } } },
            "NoteList": { "kind": "record", "fields": { "items": { "kind": "list", "item": { "kind": "named", "name": "NoteItem" } } } },
            "AddNoteReq": { "kind": "record", "fields": { "title": { "kind": "text" } } },
            "AddNoteRes": { "kind": "record", "fields": { "ok": { "kind": "bool" }, "added": { "kind": "text" } } },
            "ProfileRes": { "kind": "record", "fields": { "display": { "kind": "text" } } },
            "LayoutRes": { "kind": "record", "fields": { "badge": { "kind": "text" } } },
            "StatusRes": { "kind": "record", "fields": { "state": { "kind": "text" } } }
        },
        "operations": {
            "load_notes": {
                "kind": "query",
                "input": { "kind": "named", "name": "NoteQuery" },
                "output": { "kind": "named", "name": "NoteList" },
                "ports": &transport_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            },
            "add_note": {
                "kind": "mutation",
                "input": { "kind": "named", "name": "AddNoteReq" },
                "output": { "kind": "named", "name": "AddNoteRes" },
                "ports": &transport_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            },
            "load_profile": {
                "kind": "query",
                "input": { "kind": "text" },
                "output": { "kind": "named", "name": "ProfileRes" },
                "ports": &transport_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            },
            "compute_layout": {
                "kind": "query",
                "input": { "kind": "text" },
                "output": { "kind": "named", "name": "LayoutRes" },
                "ports": &local_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            },
            "load_status": {
                "kind": "query",
                "input": { "kind": "text" },
                "output": { "kind": "named", "name": "StatusRes" },
                "ports": &transport_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(raw_contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();
    let contracts_map = BTreeMap::from([(contract_digest.clone(), checked_contract)]);

    let notes_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "notes.gateway",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &gateway_digest,
        "source_digest": &gateway_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": { "kind": "bool" },
            "custody": "browser",
            "value": { "tag": "bool", "value": false }
        },
        "exports": {
            "load_notes": { "contract_digest": &contract_digest, "operation": "load_notes", "ports": make_t_grants(&notes_get_digest) },
            "add_note": { "contract_digest": &contract_digest, "operation": "add_note", "ports": make_t_grants(&notes_post_digest) }
        }
    }))
    .unwrap();
    let profile_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "profile.trusted",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::TrustedHost,
        "instance_scope": "invocation",
        "implementation_digest": &gateway_digest,
        "source_digest": null,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": { "kind": "bool" },
            "custody": "browser",
            "value": { "tag": "bool", "value": false }
        },
        "exports": {
            "load_profile": { "contract_digest": &contract_digest, "operation": "load_profile", "ports": make_t_grants(&profile_get_digest) }
        }
    }))
    .unwrap();
    let layout_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "thirdparty.layout",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &gateway_digest,
        "source_digest": &gateway_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": { "kind": "bool" },
            "custody": "browser",
            "value": { "tag": "bool", "value": false }
        },
        "exports": {
            "compute_layout": { "contract_digest": &contract_digest, "operation": "compute_layout", "ports": &local_grants }
        }
    }))
    .unwrap();
    let status_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "status.direct",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::TrustedHost,
        "instance_scope": "invocation",
        "implementation_digest": &gateway_digest,
        "source_digest": null,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": { "kind": "bool" },
            "custody": "browser",
            "value": { "tag": "bool", "value": false }
        },
        "exports": {
            "load_status": { "contract_digest": &contract_digest, "operation": "load_status", "ports": make_t_grants(&status_post_digest) }
        }
    }))
    .unwrap();

    let notes_checked = neutral_binding::validate(notes_manifest.clone(), &contracts_map).unwrap();
    let profile_checked =
        neutral_binding::validate(profile_manifest.clone(), &contracts_map).unwrap();
    let layout_checked =
        neutral_binding::validate(layout_manifest.clone(), &contracts_map).unwrap();
    let status_checked =
        neutral_binding::validate(status_manifest.clone(), &contracts_map).unwrap();

    let package = NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest.clone(), raw_contract)]),
        bindings: BTreeMap::from([
            ("notes.gateway".into(), notes_manifest),
            ("profile.trusted".into(), profile_manifest),
            ("thirdparty.layout".into(), layout_manifest),
            ("status.direct".into(), status_manifest),
        ]),
    };
    let inputs = NeutralInputs::validate(package).expect("validate multi-binding neutral package");
    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "notes.gateway": {
                "digest": notes_checked.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "load_notes": { "contract_digest": &contract_digest, "operation": "load_notes", "kind": "query", "limits": NeutralLimits::default(), "ports": make_t_grants(&notes_get_digest) },
                    "add_note": { "contract_digest": &contract_digest, "operation": "add_note", "kind": "mutation", "limits": NeutralLimits::default(), "ports": make_t_grants(&notes_post_digest) }
                }
            },
            "profile.trusted": {
                "digest": profile_checked.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::TrustedHost,
                "exports": {
                    "load_profile": { "contract_digest": &contract_digest, "operation": "load_profile", "kind": "query", "limits": NeutralLimits::default(), "ports": make_t_grants(&profile_get_digest) }
                }
            },
            "thirdparty.layout": {
                "digest": layout_checked.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "compute_layout": { "contract_digest": &contract_digest, "operation": "compute_layout", "kind": "query", "limits": NeutralLimits::default(), "ports": &local_grants }
                }
            },
            "status.direct": {
                "digest": status_checked.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::TrustedHost,
                "exports": {
                    "load_status": { "contract_digest": &contract_digest, "operation": "load_status", "kind": "query", "limits": NeutralLimits::default(), "ports": make_t_grants(&status_post_digest) }
                }
            }
        },
        "actors": {
            "board": {
                "load_notes": { "binding": "notes.gateway", "export": "load_notes" },
                "add_note": { "binding": "notes.gateway", "export": "add_note" },
                "load_profile": { "binding": "profile.trusted", "export": "load_profile" },
                "compute_layout": { "binding": "thirdparty.layout", "export": "compute_layout" },
                "load_status": { "binding": "status.direct", "export": "load_status" }
            }
        }
    }))
    .unwrap();
    let policy = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "NoteQuery": { "prefix": "text" },
            "NoteItem": { "id": "text", "title": "text" },
            "NoteList": { "items": { "list": { "record": "NoteItem" } } },
            "AddNoteReq": { "title": "text" },
            "AddNoteRes": { "ok": "bool", "added": "text" },
            "ProfileRes": { "display": "text" },
            "LayoutRes": { "badge": "text" },
            "StatusRes": { "state": "text" }
        },
        "actors": {
            "board": {
                "reads": [],
                "uses": ["load_notes", "add_note", "load_profile", "compute_layout", "load_status"]
            }
        },
        "operations": {
            "load_notes": { "kind": "query", "input": { "record": "NoteQuery" }, "output": { "record": "NoteList" }, "binding": "load_notes" },
            "add_note": { "kind": "mutation", "input": { "record": "AddNoteReq" }, "output": { "record": "AddNoteRes" }, "binding": "add_note" },
            "load_profile": { "kind": "query", "input": "text", "output": { "record": "ProfileRes" }, "binding": "load_profile" },
            "compute_layout": { "kind": "query", "input": "text", "output": { "record": "LayoutRes" }, "binding": "compute_layout" },
            "load_status": { "kind": "query", "input": "text", "output": { "record": "StatusRes" }, "binding": "load_status" }
        },
        "providers": {
            "load_notes": { "transport": "neutral", "configuration": { "binding": "notes.gateway", "export": "load_notes" } },
            "add_note": { "transport": "neutral", "configuration": { "binding": "notes.gateway", "export": "add_note" } },
            "load_profile": { "transport": "neutral", "configuration": { "binding": "profile.trusted", "export": "load_profile" } },
            "compute_layout": { "transport": "neutral", "configuration": { "binding": "thirdparty.layout", "export": "compute_layout" } },
            "load_status": { "transport": "neutral", "configuration": { "binding": "status.direct", "export": "load_status" } }
        }
    }))
    .unwrap();

    let mut wasm_bundle = compile_wasm_neutral(
        app_source,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &WasmEmitOptions {
            enable_ssr: true,
            neutral_plans: checked_plans,
            actor_wasm_url: "./actor_wasm_runtime_core.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile multi-binding neutral SSR bundle");
    wasm_bundle
        .binary_files
        .insert("actor_wasm_runtime_core.wasm".to_owned(), actor_wasm);
    wasm_bundle
        .binary_files
        .insert("fetch_broker_wasm.wasm".to_owned(), broker_wasm);
    wasm_bundle.binary_files.insert(
        "gateway_capability_wasm.wasm".to_owned(),
        gateway_wasm.clone(),
    );

    let mut ssr_bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("SsrBundle");
    // Switch `status.direct` to `direct_broker` in BOTH `manifest` and `manifest_json` so
    // both SSR (`stream_page`) and Chromium (`runDirectBrokerFetch`) execute it as a
    // `direct_broker` `Transport::Neutral` binding!
    let status_cap = ssr_bundle
        .manifest
        .capabilities
        .approved
        .iter_mut()
        .find(|c| c.binding == "status.direct")
        .expect("status.direct capability entry");
    status_cap.trust = "direct_broker".to_owned();
    ssr_bundle.manifest_json = serde_json::to_string_pretty(&ssr_bundle.manifest).unwrap();

    let bundle = Arc::new(ssr_bundle);
    let api_origin_id = bundle.manifest.origins[&api_origin];

    // 3. Configure SSR capability registry:
    //    - Register `notes.gateway` (`InProcessGatewayCapability` pinned to `gateway_wasm` digest)
    //    - Register `profile.trusted` (`SsrTrustedCapability` using `ctx.fetcher.fetch`)
    //    - `status.direct` runs via `direct_broker` `Transport::Neutral` (no registry entry needed)
    //    - Deliberately DO NOT register `thirdparty.layout` so SSR defers it cleanly!
    let notes_gw_plan = json!({
        "version": 1,
        "ops": [
            {
                "op_id": 1,
                "operation": "load_notes",
                "kind": "http",
                "origin_id": api_origin_id,
                "origin": &api_origin,
                "method": "GET",
                "credentials": 0,
                "path_template": "/api/notes",
                "query_params": [
                    { "name": "prefix", "arg_field": "prefix", "required": true, "max_bytes": 64 }
                ],
                "body_mode": "none",
                "response_unwrap": "data"
            },
            {
                "op_id": 2,
                "operation": "add_note",
                "kind": "http",
                "origin_id": api_origin_id,
                "origin": &api_origin,
                "method": "POST",
                "credentials": 0,
                "path_template": "/api/notes",
                "fixed_headers": [["content-type", "application/json"]],
                "body_mode": "json_arg"
            }
        ]
    });
    let layout_gw_plan = json!({
        "version": 1,
        "ops": [
            {
                "op_id": 1,
                "operation": "compute_layout",
                "kind": "local",
                "local_mode": "static",
                "local_result": { "badge": "Layout-WASM-Ready" }
            }
        ]
    });

    let ssr_gw = InProcessGatewayCapability::from_plan_json(notes_gw_plan.to_string())
        .expect("notes gateway plan")
        .with_wasm_bytes_digest(&gateway_wasm);
    let ssr_caps = Arc::new(
        SsrCapabilityRegistry::new()
            .register_wasm("notes.gateway", ssr_gw)
            .register_trusted_fn("profile.trusted", |ctx| {
                let resp = match ctx
                    .fetcher
                    .fetch(SsrMediatedFetchRequest::get("/api/profile"))
                {
                    Ok(r) => r,
                    Err(e) => {
                        return SsrQueryOutcome::Error {
                            code: e.code().to_owned(),
                            message: e.to_string(),
                        };
                    }
                };
                SsrQueryOutcome::OkJson(String::from_utf8(resp.body).unwrap())
            }),
    );

    let backend_ssr = Arc::clone(&backend);
    let ssr_transport = Arc::new(ClosureHttpSsrTransport::new(move |req| {
        if req.method == "GET" && req.path == "/api/notes" {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: backend_ssr.list_notes_envelope(),
            })
        } else if req.method == "GET" && req.path == "/api/profile" {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: vec![
                    ("content-type".to_owned(), "application/json".to_owned()),
                    ("x-profile".to_owned(), "ok".to_owned()),
                ],
                body: backend_ssr.profile_body(),
            })
        } else if req.method == "POST" && req.path == "/api/status" {
            assert!(
                !req.headers.contains_key("content-type"),
                "direct_broker neutral POST with empty header plan must omit content-type, got: {:?}",
                req.headers
            );
            let (_, body) = backend_ssr.status_response("SSR-Nominal");
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: vec![
                    ("content-type".to_owned(), "application/json".to_owned()),
                    ("x-status-ok".to_owned(), "yes".to_owned()),
                ],
                body,
            })
        } else {
            SsrHttpOutcome::Error {
                code: "not_found".to_owned(),
                message: format!("unexpected SSR HTTP {} {}", req.method, req.url),
            }
        }
    }));

    // External strict-CSP ES module that mounts `dom-shell.mjs` with browser capabilities
    // matching the manifest pins + invocation counters to prove zero double-execution!
    let boot_neutral_mjs = format!(
        r#"import {{ mount }} from '/dom-shell.mjs';

globalThis.__TRUSTED_JS_INVOKES__ = 0;

const capResp = await fetch('/gateway_capability_wasm.wasm', {{ cache: 'no-store' }});
const capBytes = new Uint8Array(await capResp.arrayBuffer());
const root = document.getElementById('app');

const handle = await mount(root, {{
  config: '/manifest.json',
  disableAmbientFetch: true,
  capabilities: {{
    'notes.gateway': {{
      kind: 'wasm',
      bytes: capBytes,
      expectedDigest: {digest_json},
      allowedImports: [],
      plan: {notes_plan_json},
      opIds: {{ load_notes: 1, add_note: 2 }},
    }},
    'profile.trusted': {{
      kind: 'js',
      create(ctx) {{
        return {{
          async invoke() {{
            globalThis.__TRUSTED_JS_INVOKES__ += 1;
            const resp = await ctx.transport.fetch('/api/profile', {{ method: 'GET' }});
            return await resp.json();
          }},
        }};
      }},
    }},
    'thirdparty.layout': {{
      kind: 'wasm',
      bytes: capBytes,
      expectedDigest: {digest_json},
      allowedImports: [],
      plan: {layout_plan_json},
      opIds: {{ compute_layout: 1 }},
    }},
  }},
}});
document.documentElement.dataset.ready = 'true';
globalThis.__WODGET_WASM__ = handle;
"#,
        digest_json = serde_json::to_string(&gateway_digest).unwrap(),
        notes_plan_json = notes_gw_plan,
        layout_plan_json = layout_gw_plan,
    );

    // Streaming per-chunk writer that rewrites only the autostart flag and boot module URL
    // on each flushed SSR chunk before forwarding live into HTTP `Transfer-Encoding: chunked`.
    struct ChunkRewriteWriter<W: Write> {
        inner: ChunkedWriter<W>,
        buf: Vec<u8>,
        chunks_written: usize,
    }
    impl<W: Write> ChunkRewriteWriter<W> {
        fn new(w: W) -> Self {
            Self {
                inner: ChunkedWriter::new(w),
                buf: Vec::new(),
                chunks_written: 0,
            }
        }
        fn finish(mut self) -> std::io::Result<usize> {
            self.flush()?;
            self.inner.finish()?;
            Ok(self.chunks_written)
        }
    }
    impl<W: Write> Write for ChunkRewriteWriter<W> {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.buf.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            if !self.buf.is_empty() {
                let raw = String::from_utf8(std::mem::take(&mut self.buf)).map_err(|e| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())
                })?;
                let wired = raw
                    .replace(
                        "data-wodget-autostart=\"true\"",
                        "data-wodget-autostart=\"false\"",
                    )
                    .replace(
                        "<script type=\"module\" src=\"/dom-shell.mjs\"></script>",
                        "<script type=\"module\" src=\"/boot-neutral.mjs\"></script>",
                    );
                self.inner.write_all(wired.as_bytes())?;
                self.inner.flush()?;
                self.chunks_written += 1;
            }
            Ok(())
        }
    }

    // 4. Spawn a loopback SSR server that streams live `Transfer-Encoding: chunked` HTML
    //    from `stream_page` with `ssr_caps` + `ssr_transport` and loads `/boot-neutral.mjs`
    //    (strict CSP `script-src 'self'`, zero inline scripts!).
    let ssr_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind neutral SSR server");
    let ssr_port = ssr_listener.local_addr().unwrap().port();
    let ssr_stop = Arc::new(AtomicBool::new(false));
    let ssr_stop_c = Arc::clone(&ssr_stop);
    let streamed_chunks = Arc::new(AtomicUsize::new(0));
    let streamed_chunks_srv = Arc::clone(&streamed_chunks);
    let bundle_srv = Arc::clone(&bundle);
    let boot_srv = Arc::new(boot_neutral_mjs);
    let caps_srv = Arc::clone(&ssr_caps);
    let transport_srv = Arc::clone(&ssr_transport);
    thread::spawn(move || {
        for stream in ssr_listener.incoming() {
            if ssr_stop_c.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = stream else { continue };
            let bundle = Arc::clone(&bundle_srv);
            let boot_mjs = Arc::clone(&boot_srv);
            let caps = Arc::clone(&caps_srv);
            let transport = Arc::clone(&transport_srv);
            let streamed_chunks = Arc::clone(&streamed_chunks_srv);
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                let head_end = head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let req_str = String::from_utf8_lossy(&head[..head_end]);
                let target = req_str
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/");
                let (path, query) = target.split_once('?').unwrap_or((target, ""));

                if path == "/" {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nTransfer-Encoding: chunked\r\nCache-Control: private, no-store\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                        bundle.csp
                    );
                    let _ = stream.flush();
                    let mut chunk_writer = ChunkRewriteWriter::new(&mut stream);
                    let mut actor = InProcessActorEngine::new();
                    let mut broker = InProcessBrokerEngine::new();
                    let req = SsrRequest::new("/", query)
                        .with_deadline_ms(1_500)
                        .with_capabilities(Arc::clone(&caps));
                    let rep = stream_page(
                        &bundle,
                        &req,
                        &mut actor,
                        &mut broker,
                        Arc::clone(&transport),
                        &mut chunk_writer,
                    )
                    .expect("stream neutral SSR HTML");
                    let flushed = chunk_writer.finish().expect("finish chunked SSR stream");
                    streamed_chunks.store(flushed, Ordering::SeqCst);
                    assert_eq!(
                        rep.queries_completed, 3,
                        "notes + profile + direct_status on SSR: {rep:?}"
                    );
                    assert_eq!(
                        rep.queries_deferred, 1,
                        "unregistered thirdparty.layout deferred: {rep:?}"
                    );
                    assert_eq!(rep.mutations_deferred, 0);
                    return;
                }

                let (status, mime, body): (&str, &str, Vec<u8>) = if path == "/boot-neutral.mjs" {
                    (
                        "200 OK",
                        "text/javascript; charset=utf-8",
                        boot_mjs.as_bytes().to_vec(),
                    )
                } else if path == "/dom-shell.mjs" {
                    (
                        "200 OK",
                        "text/javascript; charset=utf-8",
                        bundle.dom_shell_mjs.as_bytes().to_vec(),
                    )
                } else if path == "/stream-swap.mjs" {
                    (
                        "200 OK",
                        "text/javascript; charset=utf-8",
                        bundle
                            .stream_swap_mjs
                            .as_deref()
                            .unwrap_or("")
                            .as_bytes()
                            .to_vec(),
                    )
                } else if path == "/app.css" {
                    (
                        "200 OK",
                        "text/css; charset=utf-8",
                        bundle.app_css.as_bytes().to_vec(),
                    )
                } else if path == "/app.wir" {
                    (
                        "200 OK",
                        "application/octet-stream",
                        bundle.wir_bytes.clone().unwrap_or_default(),
                    )
                } else if path == "/manifest.json" {
                    (
                        "200 OK",
                        "application/json; charset=utf-8",
                        bundle.manifest_json.as_bytes().to_vec(),
                    )
                } else if let Some(name) = path.strip_prefix('/')
                    && let Some(bytes) = bundle.wasm_files.get(name)
                {
                    ("200 OK", "application/wasm", bytes.clone())
                } else {
                    ("404 Not Found", "text/plain", b"Not found".to_vec())
                };

                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: private, no-store\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                    body.len(),
                    bundle.csp
                );
                let _ = stream.write_all(&body);
            });
        }
    });

    // 5. Launch real headless Chromium and verify live chunked hydration, zero double-execution,
    //    deferred third-party WASM execution, post-hydration interactive `confined_wasm` mutation,
    //    and `direct_broker` neutral refresh + `neutral_responses` evaluator enforcement!
    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("neutral-ssr");
    let user_data_dir = work_dir.join("profile");
    fs::create_dir_all(&user_data_dir).unwrap();

    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,900",
        ])
        .arg(format!("--user-data-dir={}", user_data_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn headless Chromium");

    let active_port_file = user_data_dir.join("DevToolsActivePort");
    let res: Result<(), Box<dyn std::error::Error>> = (|| {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Page.enable", json!({}))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Log.enable", json!({}))?;

        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{ssr_port}/") }),
        )?;

        // Wait for hydration AND deferred third-party WASM capability (`compute_layout`) to finish.
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelector('.layout-ok')?.textContent === 'Layout-WASM-Ready'",
            "provider-neutral SSR page did not hydrate and resolve deferred thirdparty.layout capability",
        )?;

        // Pause briefly to guarantee no delayed redundant fetch fires after hydration.
        thread::sleep(Duration::from_millis(200));

        assert!(
            streamed_chunks.load(Ordering::SeqCst) >= 3,
            "expected multi-chunk HTTP streaming (>=3 chunks), got {}",
            streamed_chunks.load(Ordering::SeqCst)
        );

        let hydrated_state = cdp.eval_json(
            "({ \
                profile: document.querySelector('.profile-ok')?.textContent, \
                layout: document.querySelector('.layout-ok')?.textContent, \
                directStatus: document.querySelector('.direct-status-ok')?.textContent, \
                notes: Array.from(document.querySelectorAll('.note-item')).map((el) => el.textContent), \
                trustedJsInvokes: globalThis.__TRUSTED_JS_INVOKES__, \
                stats: globalThis.__WODGET_WASM__.getStats() \
            })",
        )?;
        assert_eq!(
            hydrated_state["stats"]["hydrated"],
            Value::Bool(true),
            "{hydrated_state}"
        );
        assert_eq!(
            hydrated_state["stats"]["hydrationFallback"],
            Value::Bool(false),
            "{hydrated_state}"
        );
        assert_eq!(hydrated_state["profile"], json!("Ada Lovelace"));
        assert_eq!(hydrated_state["layout"], json!("Layout-WASM-Ready"));
        assert_eq!(hydrated_state["directStatus"], json!("SSR-Nominal"));
        assert_eq!(hydrated_state["notes"], json!(["Glacier Ops Note"]));
        assert_eq!(
            hydrated_state["trustedJsInvokes"],
            json!(0),
            "SSR-replayed trusted_host query must NOT double-execute in browser JS capability: {hydrated_state}"
        );
        assert_eq!(
            hydrated_state["stats"]["wasmCapCalls"],
            json!(1),
            "only deferred thirdparty.layout (not SSR-replayed load_notes) may execute in browser: {hydrated_state}"
        );
        assert_eq!(
            hydrated_state["stats"]["directBrokerCalls"],
            json!(0),
            "SSR-replayed direct_broker neutral query must NOT double-execute in browser: {hydrated_state}"
        );
        assert_eq!(
            backend.notes_list_hits.load(Ordering::SeqCst),
            1,
            "SSR-replayed confined_wasm query must have exactly 1 backend hit (zero double-fetch)"
        );
        assert_eq!(
            backend.profile_hits.load(Ordering::SeqCst),
            1,
            "SSR-replayed trusted_host query must have exactly 1 backend hit (zero double-fetch)"
        );
        assert_eq!(
            backend.status_hits.load(Ordering::SeqCst),
            1,
            "SSR-replayed direct_broker neutral query must have exactly 1 backend hit (zero double-fetch)"
        );
        assert_eq!(
            backend.notes_add_hits.load(Ordering::SeqCst),
            0,
            "OP_MUTATION must never fire during SSR GET"
        );

        // Post-hydration interactive `direct_broker` neutral POST refresh (empty header plan!):
        // First refresh succeeds with `X-Status-Ok: yes` -> proves `content-type` suppression
        // and evaluator match in real Chromium `runDirectBrokerFetch`!
        cdp.eval_json("document.querySelector('.refresh-status-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.direct-status-ok')?.textContent === 'Live-Refreshed'",
            "post-hydration direct_broker neutral POST refresh did not complete in Chromium",
        )?;
        assert_eq!(backend.status_hits.load(Ordering::SeqCst), 2);
        assert_eq!(
            cdp.eval_json("globalThis.__WODGET_WASM__.getStats().directBrokerCalls")?,
            json!(1)
        );

        // Second `direct_broker` neutral refresh omits required `X-Status-Ok: yes` header:
        // real Chromium `runDirectBrokerFetch` MUST enforce `evaluateNeutralResponse` and
        // deliver an error instead of rendering `"Unverified-Bad"`!
        backend.status_fail_eval.store(true, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('.refresh-status-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.direct-status-err')?.textContent === 'DIRECT_STATUS_ERR'",
            "post-hydration direct_broker neutral evaluator violation was not rejected in Chromium",
        )?;
        assert_eq!(backend.status_hits.load(Ordering::SeqCst), 3);
        let body_text = cdp.eval_json("document.body.textContent")?;
        assert!(
            !body_text.as_str().unwrap_or("").contains("Unverified-Bad"),
            "evaluator-rejected payload must never render in Chromium: {body_text}"
        );

        // Post-hydration interactive mutation through real `gateway_capability_wasm.wasm`
        // + `fetch_broker_wasm.wasm` -> POST /api/notes + refresh load_notes!
        cdp.eval_json("document.querySelector('.add-note-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.status-msg')?.textContent === 'Created: Summit Alert' && document.querySelectorAll('.note-item').length === 2",
            "post-hydration confined_wasm mutation + refresh did not complete in Chromium",
        )?;
        assert_eq!(backend.notes_add_hits.load(Ordering::SeqCst), 1);
        assert_eq!(backend.notes_list_hits.load(Ordering::SeqCst), 2);
        assert!(
            cdp.console_errors.is_empty(),
            "expected 0 CSP/JS console errors, got: {:?}",
            cdp.console_errors
        );
        Ok(())
    })();

    ssr_stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", ssr_port));
    api_stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", api_port));
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("Chromium provider-neutral SSR test failed: {err}");
    }
}
