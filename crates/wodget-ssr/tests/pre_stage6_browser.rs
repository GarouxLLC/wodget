//! Real headless Chromium CDP negative controls and release-WASM per-frame
//! validation latency benchmark for Pre-Stage 6 DOM Shell Boundary Freeze.
//!
//! Run explicitly with:
//!   cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test pre_stage6_browser -- --ignored --nocapture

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
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    check::Policy as WodgetPolicy,
    wasm::{WasmEmitOptions, compile_wasm},
    web::profile::Profile,
};
use wodget_ssr::{
    InProcessActorEngine, InProcessBrokerEngine, SsrBundle, SsrHostContext, SsrQueryOutcome,
    SsrQueryRequest, SsrRequest, SsrTransport, stream_page,
};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/wodget-ssr -> repo root")
        .to_path_buf()
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-p6-cdp-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn read_prebuilt_wasm(crate_rel: &str, target: &str, name: &str) -> Vec<u8> {
    let p = repo_root()
        .join(crate_rel)
        .join("target")
        .join(target)
        .join("release")
        .join(name);
    fs::read(&p)
        .unwrap_or_else(|e| panic!("expected prebuilt release wasm at {}: {e}", p.display()))
}

fn stage_runtime_dir() -> PathBuf {
    static STAGED: OnceLock<PathBuf> = OnceLock::new();
    STAGED
        .get_or_init(|| {
            let dir = unique_temp_dir("rt");
            let actor = read_prebuilt_wasm(
                "crates/actor-wasm-runtime",
                "wasm32-wasip1",
                "actor_wasm_runtime.wasm",
            );
            let broker = read_prebuilt_wasm(
                "crates/fetch-broker-wasm",
                "wasm32-wasip1",
                "fetch_broker_wasm.wasm",
            );
            fs::write(dir.join("actor_wasm_runtime.wasm"), &actor).unwrap();
            fs::write(dir.join("fetch_broker_wasm.wasm"), &broker).unwrap();
            dir
        })
        .clone()
}

fn find_browser() -> PathBuf {
    for var in ["BROWSER_BIN", "WODGET_CHROMIUM"] {
        if let Some(path) = env::var_os(var) {
            let p = PathBuf::from(path);
            if p.is_file() {
                return p;
            }
        }
    }
    for candidate in [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/google-chrome",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return p;
        }
    }
    panic!("Set BROWSER_BIN or WODGET_CHROMIUM to a Chromium executable.");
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
        }
        let header_str = String::from_utf8(header)?;
        let length: usize = header_str
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .ok_or("missing content-length")?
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
        stream.set_read_timeout(Some(Duration::from_secs(25)))?;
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
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            if Instant::now() > deadline {
                return Err(
                    format!("CDP {method} timed out; errors={:?}", self.console_errors).into(),
                );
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
            }
        }
    }

    fn eval_promise(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "awaitPromise": true, "returnByValue": true }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(format!("JS exception: {}", res["exceptionDetails"]).into());
        }
        Ok(res["result"]["value"].clone())
    }
}

struct BrowserSession {
    child: std::process::Child,
    user_data_dir: PathBuf,
    cdp: CdpClient,
}

impl BrowserSession {
    fn launch() -> Self {
        let browser = find_browser();
        let user_data_dir = unique_temp_dir("chrome-profile");
        let child = ProcessCommand::new(&browser)
            .args([
                "--headless=new",
                "--no-sandbox",
                "--disable-gpu",
                "--disable-extensions",
                "--disable-background-networking",
                "--remote-debugging-port=0",
                "--remote-debugging-address=127.0.0.1",
            ])
            .arg(format!("--user-data-dir={}", user_data_dir.display()))
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("launch headless Chromium");
        let port_file = user_data_dir.join("DevToolsActivePort");
        let mut cdp = CdpClient::connect_when_ready(&port_file, Duration::from_secs(15))
            .expect("connect CDP");
        cdp.call("Runtime.enable", json!({})).unwrap();
        cdp.call("Page.enable", json!({})).unwrap();
        Self {
            child,
            user_data_dir,
            cdp,
        }
    }

    fn navigate(&mut self, url: &str) {
        self.cdp
            .call("Page.navigate", json!({ "url": url }))
            .unwrap();
        // Wait for document readyState === 'complete'
        for _ in 0..200 {
            if let Ok(v) = self
                .cdp
                .eval_promise("Promise.resolve(document.readyState)")
                && v.as_str() == Some("complete")
            {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for page load of {url}");
    }
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        let _ = self.cdp.call("Browser.close", json!({}));
        for _ in 0..25 {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        for _ in 0..25 {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = fs::remove_dir_all(&self.user_data_dir);
    }
}

struct StaticServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl StaticServer {
    fn start(routes: BTreeMap<String, (String, Vec<u8>)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();
        let routes = Arc::new(routes);
        let handle = thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let routes_c = routes.clone();
                        thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            let mut buf = [0u8; 4096];
                            let n = stream.read(&mut buf).unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let path = req
                                .lines()
                                .next()
                                .and_then(|l| l.split_whitespace().nth(1))
                                .unwrap_or("/")
                                .split('?')
                                .next()
                                .unwrap_or("/");
                            if let Some((ct, body)) = routes_c.get(path) {
                                let hdr = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = stream.write_all(hdr.as_bytes());
                                let _ = stream.write_all(body);
                            } else {
                                let _ = stream.write_all(
                                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                );
                            }
                            let _ = stream.flush();
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for StaticServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

const TWO_ACTOR_SSR_SOURCE: &str = r#"
app "PreStage6TwoActor" {
  layout shell;

  data SharedNotes {
    headline: text = "initial";
  }

  record ItemReq { q: text; }
  record ItemRes { label: text; }
  record MutReq { v: text; }
  record MutRes { ok: bool; }

  capability load_item query(ItemReq)->ItemRes;
  capability save_item mutation(MutReq)->MutRes;

  actor alpha {
    uses load_item, save_item;
    state clicks: number = 0;
    resource item: ItemRes = load_item(ItemReq { q: "ok" });

    action bump() {
      set clicks = clicks + 1;
    }

    view {
      <section class="alpha-panel">
        <p class="alpha-label">{value_or(item.data, ItemRes { label: "loading" }).label}</p>
        <button class="alpha-btn" on:click={bump()}>Bump</button>
        <span class="alpha-clicks">{clicks}</span>
      </section>
    }
  }

  actor beta {
    state msg: text = "beta-ready";
    view {
      <section class="beta-panel">
        <p class="beta-msg">{msg}</p>
      </section>
    }
  }
}
"#;

const TWO_ACTOR_SSR_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {
    "SharedNotes": { "fields": { "headline": "text" } }
  },
  "capabilities": {},
  "records": {
    "ItemReq": { "q": "text" },
    "ItemRes": { "label": "text" },
    "MutReq": { "v": "text" },
    "MutRes": { "ok": "bool" }
  },
  "providers": {
    "p_load": { "transport": "json", "path": "/api/load" },
    "p_save": { "transport": "json", "path": "/api/save" }
  },
  "operations": {
    "load_item": {
      "kind": "query",
      "input": { "record": "ItemReq" },
      "output": { "record": "ItemRes" },
      "binding": "p_load"
    },
    "save_item": {
      "kind": "mutation",
      "input": { "record": "MutReq" },
      "output": { "record": "MutRes" },
      "binding": "p_save"
    }
  },
  "actors": {
    "alpha": { "reads": [], "uses": ["load_item", "save_item"] },
    "beta": { "reads": [], "uses": [] }
  }
}"#;

struct OkQueryTransport;
impl SsrTransport for OkQueryTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        if req.path == "/api/load" {
            SsrQueryOutcome::OkJson(r#"{"label":"ssr-loaded"}"#.to_owned())
        } else {
            SsrQueryOutcome::Error {
                code: "not_found".to_owned(),
                message: "unknown".to_owned(),
            }
        }
    }
}

fn compile_two_actor_bundle() -> wodget::wasm::WasmBundle {
    let policy = WodgetPolicy::from_json(TWO_ACTOR_SSR_POLICY).unwrap();
    let mut bundle = compile_wasm(
        TWO_ACTOR_SSR_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile two actor bundle");
    bundle
        .attach_runtime_dir(&stage_runtime_dir())
        .expect("attach runtimes");
    bundle
}

fn add_bundle_routes(
    routes: &mut BTreeMap<String, (String, Vec<u8>)>,
    bundle: &wodget::wasm::WasmBundle,
) {
    routes.insert(
        "/manifest.json".to_owned(),
        (
            "application/json; charset=utf-8".to_owned(),
            bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    routes.insert(
        "/dom-shell.mjs".to_owned(),
        (
            "application/javascript; charset=utf-8".to_owned(),
            bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    routes.insert(
        "/app.css".to_owned(),
        (
            "text/css; charset=utf-8".to_owned(),
            bundle.app_css.as_bytes().to_vec(),
        ),
    );
    if let Some(html) = &bundle.index_html {
        routes.insert(
            "/index.html".to_owned(),
            (
                "text/html; charset=utf-8".to_owned(),
                html.as_bytes().to_vec(),
            ),
        );
    }
    if let Some(wir) = &bundle.app_wir {
        routes.insert(
            "/app.wir".to_owned(),
            ("application/octet-stream".to_owned(), wir.clone()),
        );
    }
    for (name, text) in &bundle.extra_text_files {
        let ct = if name.ends_with(".mjs") || name.ends_with(".js") {
            "application/javascript; charset=utf-8"
        } else if name.ends_with(".json") {
            "application/json; charset=utf-8"
        } else if name.ends_with(".css") {
            "text/css; charset=utf-8"
        } else {
            "text/plain; charset=utf-8"
        };
        routes.insert(
            format!("/{name}"),
            (ct.to_owned(), text.as_bytes().to_vec()),
        );
    }
    for (name, bytes) in &bundle.binary_files {
        let ct = if name.ends_with(".wasm") {
            "application/wasm"
        } else {
            "application/octet-stream"
        };
        routes.insert(format!("/{name}"), (ct.to_owned(), bytes.clone()));
    }
    routes.insert(
        "/api/load".to_owned(),
        (
            "application/json".to_owned(),
            br#"{"label":"csr-loaded"}"#.to_vec(),
        ),
    );
}

fn render_two_actor_ssr_html(bundle: &wodget::wasm::WasmBundle) -> String {
    let ssr_bundle = SsrBundle::from_wasm_bundle(bundle).expect("ssr bundle");
    let mut actor_engine = InProcessActorEngine::new();
    let mut broker_engine = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let req = SsrRequest {
        path: "/".to_owned(),
        host: Some(SsrHostContext::default()),
        ssr_deadline_ms: 2000,
        ..SsrRequest::default()
    };
    let _report = stream_page(
        &ssr_bundle,
        &req,
        &mut actor_engine,
        &mut broker_engine,
        Arc::new(OkQueryTransport),
        &mut out,
    )
    .expect("stream_page");
    String::from_utf8(out).expect("utf8 ssr html")
}

/// Real Chromium CDP negative controls covering Deliverables 3, 4, 5, and 6:
/// 1. Forged WFRM frames (disallowed `<script>`/`<iframe>`, `onclick`, `javascript:` URL, reserved `data-wodget-slot`) rejected with ZERO DOM mutation.
/// 2. Opaque `OP_SYNC_HOST` container writes (`OP_INSERT_CHILD`, `OP_SET_ATTR`) rejected with ZERO DOM mutation.
/// 3. Tampered SSR `<template data-wodget-swap>`, tampered SSR slot HTML (`style`, `onclick`, `javascript:` href), and decoy `<div data-wodget-slot>` rejected with `HydrationMismatchError` and zero XSS execution.
/// 4. `HydrationGate` blocks click listeners and effect dispatches until `confirmReplay(receipt) === true` — including across `await resetActorSlot` fallback on another actor!
/// 5. Unauthorized / mutation / unauthorized-`store_update` SSR replay rows rejected by `broker_admit_replay_entry`.
/// 6. Missing broker exports and manifest ABI version mismatch fail closed with zero JS fallback.
#[test]
#[ignore = "real headless Chromium CDP negative controls"]
fn cdp_pre_stage6_negative_controls_all_fail_closed() {
    let bundle = compile_two_actor_bundle();
    let clean_ssr_html = render_two_actor_ssr_html(&bundle);

    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &bundle);

    // Harness page that loads `dom-shell.mjs` as a module and runs all 6 negative control suites.
    let harness_html = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Pre-Stage 6 Negative Controls</title></head>
<body>
<div id="host"></div>
<script type="module">
import { mount } from '/dom-shell.mjs';

function makeWfrm(ops) {
  const chunks = [];
  const pushU8 = (v) => chunks.push(new Uint8Array([v & 0xff]));
  const pushU32 = (v) => { const b = new Uint8Array(4); new DataView(b.buffer).setUint32(0, v >>> 0, true); chunks.push(b); };
  const pushStr = (s) => { const bytes = new TextEncoder().encode(s); pushU32(bytes.length); chunks.push(bytes); };
  // Magic WFRM (0x5746524D LE) + patch count
  pushU32(0x5746524d);
  pushU32(ops.length);
  for (const op of ops) {
    if (op.op === 'create_el') { pushU8(1); pushU32(op.id); pushStr(op.tag); pushU8(op.svg ? 1 : 0); }
    else if (op.op === 'create_text') { pushU8(2); pushU32(op.id); pushStr(op.text); }
    else if (op.op === 'set_attr') { pushU8(4); pushU32(op.id); pushStr(op.k); pushStr(op.v); }
    else if (op.op === 'insert_child') { pushU8(8); pushU32(op.parent); pushU32(op.child); pushU32(op.idx); }
    else if (op.op === 'sync_host') { pushU8(13); pushU32(op.id); pushStr(op.adapter); pushU32(1); pushStr(op.cfg || '{}'); }
  }
  pushU32(0); // 0 effects
  for (let i = 0; i < 7; i++) pushU32(0); // 7 telemetry u32s
  let total = 0; for (const c of chunks) total += c.length;
  const out = new Uint8Array(total);
  let off = 0; for (const c of chunks) { out.set(c, off); off += c.length; }
  return out;
}

window.__runPreStage6Controls = async function(cleanSsrHtml) {
  const results = {};

  // ---- Control 1 & 2: Forged WFRM frames + Opaque OP_SYNC_HOST write rejection ----
  // Mount a fresh isolated app per forged case because Option B fault-isolates
  // an actor immediately upon its first WFRM_BROKER_REJECTED violation!
  {
    const runWithForgedActorFrame = async (steps) => {
      const host = document.getElementById('host');
      host.innerHTML = '';
      const root = document.createElement('div');
      host.appendChild(root);

      let injectedFrame = null;
      const origInstantiate = WebAssembly.instantiate;
      let wrappedActor = false;
      WebAssembly.instantiate = async function(modOrBytes, imports) {
        const res = await origInstantiate.call(WebAssembly, modOrBytes, imports);
        const inst = res.instance || res;
        if (!wrappedActor && inst.exports && typeof inst.exports.actor_dispatch_event === 'function') {
          wrappedActor = true;
          const origEx = inst.exports;
          const wrappedEx = Object.assign(Object.create(null), origEx);
          wrappedEx.actor_dispatch_event = function(evId, payloadLen) {
            if (injectedFrame) return 0;
            return origEx.actor_dispatch_event(evId, payloadLen);
          };
          wrappedEx.actor_output_ptr = function() {
            if (injectedFrame) {
              const p = origEx.actor_input_ptr(injectedFrame.length) >>> 0;
              new Uint8Array(origEx.memory.buffer, p, injectedFrame.length).set(injectedFrame);
              return p;
            }
            return origEx.actor_output_ptr();
          };
          wrappedEx.actor_output_len = function() {
            if (injectedFrame) return injectedFrame.length;
            return origEx.actor_output_len();
          };
          if (res.instance) return { module: res.module, instance: { exports: wrappedEx } };
          return { exports: wrappedEx };
        }
        return res;
      };

      try {
        const handle = await mount(root, { config: '/manifest.json' });
        const btn = root.querySelector('.alpha-btn');
        const out = await steps(root, btn, handle, (f) => { injectedFrame = f; });
        handle.unmount();
        return out;
      } finally {
        WebAssembly.instantiate = origInstantiate;
      }
    };

    const forgedCases = [
      ['script_tag', makeWfrm([{ op: 'create_el', id: 9001, tag: 'script' }, { op: 'insert_child', parent: 1, child: 9001, idx: 0 }])],
      ['iframe_tag', makeWfrm([{ op: 'create_el', id: 9002, tag: 'iframe' }, { op: 'insert_child', parent: 1, child: 9002, idx: 0 }])],
      ['onclick_attr', makeWfrm([{ op: 'create_el', id: 9003, tag: 'div' }, { op: 'set_attr', id: 9003, k: 'onclick', v: 'window.__pwn=1' }, { op: 'insert_child', parent: 1, child: 9003, idx: 0 }])],
      ['javascript_href', makeWfrm([{ op: 'create_el', id: 9004, tag: 'a' }, { op: 'set_attr', id: 9004, k: 'href', v: 'javascript:alert(1)' }, { op: 'insert_child', parent: 1, child: 9004, idx: 0 }])],
      ['reserved_slot_attr', makeWfrm([{ op: 'create_el', id: 9005, tag: 'div' }, { op: 'set_attr', id: 9005, k: 'data-wodget-slot', v: 'a1' }, { op: 'insert_child', parent: 1, child: 9005, idx: 0 }])],
    ];
    const forgedStatus = {};
    for (const [name, frame] of forgedCases) {
      forgedStatus[name] = await runWithForgedActorFrame(async (root, btn, handle, setFrame) => {
        const snapshotBefore = root.innerHTML;
        const errBefore = handle.getStats().lastErrors.length;
        setFrame(frame);
        btn.click();
        setFrame(null);
        return {
          rejected: handle.getStats().lastErrors.length > errBefore,
          domUnchanged: root.innerHTML === snapshotBefore,
          noPwn: window.__pwn === undefined,
        };
      });
    }
    results.forgedWfrm = forgedStatus;

    // Test 2a: Child insert into opaque OP_SYNC_HOST subtree rejected with zero DOM mutation.
    const opaqueChildRejected = await runWithForgedActorFrame(async (root, btn, handle, setFrame) => {
      setFrame(makeWfrm([
        { op: 'create_el', id: 9100, tag: 'div' },
        { op: 'sync_host', id: 9100, adapter: 'tile_map', cfg: '{}' },
        { op: 'insert_child', parent: 1, child: 9100, idx: 0 },
      ]));
      btn.click();
      setFrame(null);
      const snapshotAfterHost = root.innerHTML;
      const errBefore = handle.getStats().lastErrors.length;
      setFrame(makeWfrm([
        { op: 'create_el', id: 9101, tag: 'span' },
        { op: 'insert_child', parent: 9100, child: 9101, idx: 0 },
      ]));
      btn.click();
      setFrame(null);
      return handle.getStats().lastErrors.length > errBefore && root.innerHTML === snapshotAfterHost;
    });

    // Test 2b: Attribute write on opaque OP_SYNC_HOST container rejected with zero DOM mutation.
    const opaqueAttrRejected = await runWithForgedActorFrame(async (root, btn, handle, setFrame) => {
      setFrame(makeWfrm([
        { op: 'create_el', id: 9100, tag: 'div' },
        { op: 'sync_host', id: 9100, adapter: 'tile_map', cfg: '{}' },
        { op: 'insert_child', parent: 1, child: 9100, idx: 0 },
      ]));
      btn.click();
      setFrame(null);
      const snapshotAfterHost = root.innerHTML;
      const errBefore = handle.getStats().lastErrors.length;
      setFrame(makeWfrm([
        { op: 'set_attr', id: 9100, k: 'class', v: 'hijacked' },
      ]));
      btn.click();
      setFrame(null);
      return handle.getStats().lastErrors.length > errBefore && root.innerHTML === snapshotAfterHost;
    });

    results.opaqueHost = { opaqueChildRejected, opaqueAttrRejected };
  }

  // ---- Control 3: Tampered SSR swap template, tampered SSR slot attrs, and decoy slot ----
  {
    const parseBodyHtml = (html) => {
      const doc = new DOMParser().parseFromString(html, 'text/html');
      const root = doc.querySelector('[data-wodget-ssr="true"]');
      return root ? root.outerHTML : '';
    };
    const mountSsrVariant = async (mutator) => {
      window.__xss = undefined;
      const host = document.getElementById('host');
      host.innerHTML = parseBodyHtml(cleanSsrHtml);
      const root = host.querySelector('[data-wodget-ssr="true"]');
      mutator(root);
      const handle = await mount(root, { config: '/manifest.json' });
      const st = handle.getStats();
      const errText = st.lastErrors.map((e) => e.message).join(' | ');
      const res = {
        hydrated: Boolean(st.hydrated),
        fallback: Boolean(st.hydrationFallback),
        xssFired: window.__xss !== undefined,
        hasOnclick: Boolean(root.querySelector('[onclick]')),
        hasScript: Boolean(root.querySelector('script:not([type="application/json"])')),
        errText,
      };
      handle.unmount();
      return res;
    };

    const tamperedSwap = await mountSsrVariant((root) => {
      const tpl = document.createElement('template');
      tpl.setAttribute('data-wodget-swap', 'a0');
      const img = document.createElement('img');
      img.setAttribute('src', 'x');
      img.setAttribute('onerror', 'window.__xss=1');
      tpl.content.appendChild(img);
      root.appendChild(tpl);
      const endMeta = document.createElement('meta');
      endMeta.setAttribute('data-wodget-swap-end', 'a0');
      root.appendChild(endMeta);
    });

    const tamperedSlotAttr = await mountSsrVariant((root) => {
      const slot = root.querySelector('[data-wodget-slot="a0"]');
      const p = slot.querySelector('p');
      if (p) {
        p.setAttribute('onclick', 'window.__xss=2');
        p.setAttribute('style', 'color:red');
      }
    });

    const decoySlot = await mountSsrVariant((root) => {
      const slot = root.querySelector('[data-wodget-slot="a0"]');
      const inner = slot.querySelector('section') || slot;
      const decoy = document.createElement('div');
      decoy.setAttribute('data-wodget-slot', 'a0');
      inner.appendChild(decoy);
    });

    results.tamperedSsr = { tamperedSwap, tamperedSlotAttr, decoySlot };
  }

  // ---- Control 4: HydrationGate blocks pre-confirm listeners & effects AND across await resetActorSlot ----
  {
    const parseSsrBody = (html) => {
      const doc = new DOMParser().parseFromString(html, 'text/html');
      for (const s of doc.body.querySelectorAll('script[type="module"]')) s.remove();
      return doc.body.innerHTML;
    };
    const ssrBodyHtml = parseSsrBody(cleanSsrHtml);

    // 4a: confirmReplay called synchronously while HydrationGate is AwaitingConfirm -> click blocked & returning false fails closed!
    const host = document.getElementById('host');
    host.innerHTML = ssrBodyHtml;
    const root = host.querySelector('[data-wodget-ssr="true"]');

    let fetchCount = 0;
    const wrappedFetch = async (url, init) => {
      if (String(url).includes('/api/')) fetchCount += 1;
      return fetch(url, init);
    };
    let clicksBefore = null;
    let clicksInsideConfirm = null;
    let fetchesInsideConfirm = null;
    let rejectError = null;
    try {
      await mount(root, {
        config: '/manifest.json',
        transport: { fetch: wrappedFetch },
        confirmReplay: (receipt) => {
          clicksBefore = root.querySelector('.alpha-clicks')?.textContent;
          const alphaBtn = root.querySelector('.alpha-btn');
          if (alphaBtn) alphaBtn.click();
          clicksInsideConfirm = root.querySelector('.alpha-clicks')?.textContent;
          fetchesInsideConfirm = fetchCount;
          return false;
        },
      });
    } catch (err) {
      rejectError = String(err && err.message || err);
    }
    const afterReject = {
      clicksBefore,
      clicksInsideConfirm,
      fetchesInsideConfirm,
      fetchesAfterReject: fetchCount,
      rejectedFailClosed: rejectError !== null && rejectError.includes('SSR replay not confirmed'),
    };

    // 4b: await resetActorSlot race window (beta fails adopt while alpha already bound; no confirmReplay)
    host.innerHTML = ssrBodyHtml;
    const rootReset = host.querySelector('[data-wodget-ssr="true"]');
    const betaSlot = rootReset.querySelector('[data-wodget-slot="a1"]');
    const betaP = betaSlot && betaSlot.querySelector('p');
    if (betaP) betaP.setAttribute('onclick', 'window.__xss=9');

    let actorInstCount = 0;
    let releaseResetSlot = null;
    const resetSlotGate = new Promise((r) => { releaseResetSlot = r; });
    let hitResetSlot = false;
    const origInst = WebAssembly.instantiate;
    WebAssembly.instantiate = async function(modOrBytes, imports) {
      const res = await origInst.call(WebAssembly, modOrBytes, imports);
      const inst = res.instance || res;
      if (inst.exports && typeof inst.exports.actor_mount === 'function') {
        actorInstCount += 1;
        // 1st=alpha, 2nd=beta, 3rd=beta re-instantiation inside await resetActorSlot!
        if (actorInstCount === 3) {
          hitResetSlot = true;
          await resetSlotGate;
        }
      }
      return res;
    };
    let clicksDuringResetSlot = null;
    let clicksAfterResetSlot = null;
    let resetFallback = false;
    try {
      const resetMountProm = mount(rootReset, { config: '/manifest.json' });
      for (let i = 0; i < 100 && !hitResetSlot; i++) {
        await new Promise((r) => setTimeout(r, 20));
      }
      const btnDuring = rootReset.querySelector('.alpha-btn');
      if (btnDuring) btnDuring.click();
      await new Promise((r) => setTimeout(r, 40));
      clicksDuringResetSlot = rootReset.querySelector('.alpha-clicks')?.textContent;
      releaseResetSlot();
      const handleReset = await resetMountProm;
      resetFallback = Boolean(handleReset.getStats().hydrationFallback);
      rootReset.querySelector('.alpha-btn').click();
      clicksAfterResetSlot = rootReset.querySelector('.alpha-clicks')?.textContent;
      handleReset.unmount();
    } finally {
      WebAssembly.instantiate = origInst;
    }

    // 4c: clean SSR with confirmReplay returning true -> click blocked inside confirmReplay, then works once Live!
    host.innerHTML = ssrBodyHtml;
    const root2 = host.querySelector('[data-wodget-ssr="true"]');
    let clicksInsideConfirm2 = null;
    const handleLive = await mount(root2, {
      config: '/manifest.json',
      confirmReplay: (receipt) => {
        const btn2 = root2.querySelector('.alpha-btn');
        if (btn2) btn2.click();
        clicksInsideConfirm2 = root2.querySelector('.alpha-clicks')?.textContent;
        return true;
      },
    });
    // Wait a tick for post-confirm queued/live delivery; clicking after Live increments.
    const clicksRightAfterLive = root2.querySelector('.alpha-clicks')?.textContent;
    root2.querySelector('.alpha-btn').click();
    const clicksAfterLiveClick = root2.querySelector('.alpha-clicks')?.textContent;
    const afterAccept = {
      clicksInsideConfirm2,
      clicksRightAfterLive,
      clicksAfterLiveClick,
      hydratedAfterAccept: Boolean(handleLive.getStats().hydrated),
    };
    handleLive.unmount();
    results.hydrationGate = {
      afterReject,
      duringResetSlot: { hitResetSlot, clicksDuringResetSlot, clicksAfterResetSlot, resetFallback },
      afterAccept,
    };
  }

  // ---- Control 5: Unauthorized / mutation / bad-store SSR replay rows rejected by broker_admit_replay_entry ----
  {
    const doc = new DOMParser().parseFromString(cleanSsrHtml, 'text/html');
    const host = document.getElementById('host');
    const runBadReplayCase = async (envelope) => {
      host.innerHTML = doc.querySelector('[data-wodget-ssr="true"]').outerHTML;
      const r = host.querySelector('[data-wodget-ssr="true"]');
      const domPrefix = r.getAttribute('data-wodget-dom-prefix') || '';
      const badReplay = document.createElement('script');
      badReplay.type = 'application/json';
      badReplay.setAttribute('data-wodget-replay', 'a0');
      if (domPrefix) badReplay.setAttribute('data-wodget-prefix', domPrefix);
      badReplay.textContent = JSON.stringify(envelope);
      host.appendChild(badReplay);
      const handle = await mount(r, { config: '/manifest.json' });
      const stBad = handle.getStats();
      const errText = stBad.lastErrors.map((e) => e.message).join(' | ');
      const out = {
        fallback: Boolean(stBad.hydrationFallback),
        errText,
      };
      handle.unmount();
      return out;
    };
    const unauthorizedOp = await runBadReplayCase({
      schema_version: 1, actor_idx: 0, actor_name: 'alpha',
      entries: [{ effect_id: 1, actor: 0, op: 'forged_admin_query', kind: 'ok', payload: '{"label":"pwn"}' }],
      store_updates: [],
    });
    const mutationOp = await runBadReplayCase({
      schema_version: 1, actor_idx: 0, actor_name: 'alpha',
      entries: [{ effect_id: 1, actor: 0, op: 'save_item', kind: 'ok', payload: '{"ok":true}' }],
      store_updates: [],
    });
    const badStoreUpdate = await runBadReplayCase({
      schema_version: 1, actor_idx: 0, actor_name: 'alpha',
      entries: [],
      store_updates: [{ kind: 'store_update', store: 'SharedNotes', field: 'headline', relay_seq: 1, value_json: '"pwned"' }],
    });
    const oversizedPayload = JSON.stringify({ label: 'ok', extra: new Array(4100).fill(1) });
    const oversizedQuery = await runBadReplayCase({
      schema_version: 1, actor_idx: 0, actor_name: 'alpha',
      entries: [{ effect_id: 1, actor: 0, op: 'load_item', kind: 'ok', payload: oversizedPayload }],
      store_updates: [],
    });
    const malformedQuery = await runBadReplayCase({
      schema_version: 1, actor_idx: 0, actor_name: 'alpha',
      entries: [{ effect_id: 1, actor: 0, op: 'load_item', kind: 'ok', payload: '{broken-json' }],
      store_updates: [],
    });
    const malformedStoreUpdate = await runBadReplayCase({
      schema_version: 1, actor_idx: 0, actor_name: 'alpha',
      entries: [],
      store_updates: [{ kind: 'store_update', store: 'SharedNotes', field: 'headline', relay_seq: 1, value_json: '{broken' }],
    });
    results.replayAdmission = {
      unauthorizedOp,
      mutationOp,
      badStoreUpdate,
      oversizedQuery,
      malformedQuery,
      malformedStoreUpdate,
    };
  }

  // ---- Control 6: Missing broker exports & ABI version mismatch fail closed (zero JS fallback) ----
  {
    const missingExportResults = {};
    const exportsToDrop = [
      'broker_evaluate_neutral_response',
      'broker_validate_frame',
      'broker_adopt_subtree',
      'broker_admit_replay_entry',
      'broker_validate_credentials',
      'broker_admit_host_op',
      'broker_admit_capability_pin',
      'broker_validate_slot_table',
    ];
    for (const dropName of exportsToDrop) {
      const host = document.getElementById('host');
      host.innerHTML = '';
      const root = document.createElement('div');
      host.appendChild(root);
      const origInstantiate = WebAssembly.instantiate;
      WebAssembly.instantiate = async function(modOrBytes, imports) {
        const res = await origInstantiate.call(WebAssembly, modOrBytes, imports);
        const inst = res.instance || res;
        if (inst.exports && typeof inst.exports.broker_init === 'function') {
          const wrappedEx = Object.assign(Object.create(null), inst.exports);
          delete wrappedEx[dropName];
          if (res.instance) return { module: res.module, instance: { exports: wrappedEx } };
          return { exports: wrappedEx };
        }
        return res;
      };
      let rejectedMsg = null;
      try {
        await mount(root, { config: '/manifest.json' });
      } catch (err) {
        rejectedMsg = String(err && err.message || err);
      } finally {
        WebAssembly.instantiate = origInstantiate;
      }
      missingExportResults[dropName] = {
        failedClosed: rejectedMsg !== null && rejectedMsg.includes(dropName),
        zeroDomMutations: root.childNodes.length === 0,
      };
    }

    // ABI version mismatch in manifest.json fails closed
    const host = document.getElementById('host');
    host.innerHTML = '';
    const root = document.createElement('div');
    host.appendChild(root);
    const badManifestFetch = async (url, init) => {
      const resp = await fetch(url, init);
      if (String(url).endsWith('/manifest.json')) {
        const j = await resp.json();
        j.dom_vocab_abi_version = 99;
        return new Response(JSON.stringify(j), { status: 200, headers: { 'content-type': 'application/json' } });
      }
      return resp;
    };
    let abiErr = null;
    try {
      await mount(root, { config: '/manifest.json', transport: { fetch: badManifestFetch } });
    } catch (err) {
      abiErr = String(err && err.message || err);
    }
    results.missingBrokerAndAbi = {
      missingExportResults,
      abiMismatchFailedClosed: abiErr !== null && abiErr.includes('DOM_VOCAB_ABI_MISMATCH'),
      abiZeroDomMutations: root.childNodes.length === 0,
    };
  }

  return results;
};
</script>
</body>
</html>"#;

    routes.insert(
        "/harness.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            harness_html.as_bytes().to_vec(),
        ),
    );

    let server = StaticServer::start(routes);
    let mut browser = BrowserSession::launch();
    browser.navigate(&format!("{}/harness.html", server.base_url));
    for _ in 0..200 {
        if let Ok(v) = browser
            .cdp
            .eval_promise("Promise.resolve(typeof window.__runPreStage6Controls)")
            && v.as_str() == Some("function")
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }

    let arg = serde_json::to_string(&clean_ssr_html).unwrap();
    let res = browser
        .cdp
        .eval_promise(&format!("window.__runPreStage6Controls({arg})"))
        .unwrap_or_else(|e| {
            panic!(
                "run negative controls in Chromium: {e}; console_errors={:?}",
                browser.cdp.console_errors
            )
        });
    println!(
        "Pre-Stage 6 Chromium CDP negative controls:\n{}",
        serde_json::to_string_pretty(&res).unwrap()
    );

    // Assert Control 1: All forged WFRM frames rejected with zero DOM mutations.
    for name in [
        "script_tag",
        "iframe_tag",
        "onclick_attr",
        "javascript_href",
        "reserved_slot_attr",
    ] {
        assert_eq!(
            res["forgedWfrm"][name]["rejected"], true,
            "forged WFRM {name} must be rejected"
        );
        assert_eq!(
            res["forgedWfrm"][name]["domUnchanged"], true,
            "forged WFRM {name} must make zero DOM mutations"
        );
        assert_eq!(
            res["forgedWfrm"][name]["noPwn"], true,
            "forged WFRM {name} must not execute JS"
        );
    }

    // Assert Control 2: Opaque OP_SYNC_HOST subtree writes rejected.
    assert_eq!(
        res["opaqueHost"]["opaqueChildRejected"], true,
        "child insert into opaque host must be rejected"
    );
    assert_eq!(
        res["opaqueHost"]["opaqueAttrRejected"], true,
        "attr write on opaque host must be rejected"
    );

    // Assert Control 3: Tampered SSR swap, slot attr, and decoy slot fail closed with HydrationMismatchError
    // (actor a0 falls back cleanly while untouched peer actor a1 remains isolated).
    for (variant, expected_code) in [
        ("tamperedSwap", "SSR_SWAP_REJECTED"),
        ("tamperedSlotAttr", "SSR_ADOPT_REJECTED"),
        ("decoySlot", "SSR_ADOPT_REJECTED"),
    ] {
        assert_eq!(
            res["tamperedSsr"][variant]["fallback"], true,
            "{variant} must trigger hydration fallback"
        );
        assert_eq!(
            res["tamperedSsr"][variant]["xssFired"], false,
            "{variant} must not execute XSS"
        );
        assert_eq!(
            res["tamperedSsr"][variant]["hasOnclick"], false,
            "{variant} must leave zero onclick attrs"
        );
        assert_eq!(
            res["tamperedSsr"][variant]["hasScript"], false,
            "{variant} must leave zero executable scripts"
        );
        let err = res["tamperedSsr"][variant]["errText"]
            .as_str()
            .unwrap_or("");
        assert!(
            err.contains(expected_code),
            "{variant} must record {expected_code}, got: {err}"
        );
    }

    // Assert Control 4: HydrationGate blocks pre-confirm clicks & effects AND across await resetActorSlot.
    assert_eq!(res["hydrationGate"]["afterReject"]["clicksBefore"], "0");
    assert_eq!(
        res["hydrationGate"]["afterReject"]["clicksInsideConfirm"], "0",
        "click before confirmReplay returns true must be blocked"
    );
    assert_eq!(
        res["hydrationGate"]["afterReject"]["fetchesInsideConfirm"], 0,
        "no effects may dispatch before confirmReplay"
    );
    assert_eq!(
        res["hydrationGate"]["afterReject"]["fetchesAfterReject"], 0,
        "no effects may dispatch after confirmReplay(false)"
    );
    assert_eq!(
        res["hydrationGate"]["afterReject"]["rejectedFailClosed"], true,
        "confirmReplay(false) must fail closed"
    );
    assert_eq!(
        res["hydrationGate"]["duringResetSlot"]["hitResetSlot"], true,
        "test must exercise await resetActorSlot pause"
    );
    assert_eq!(
        res["hydrationGate"]["duringResetSlot"]["clicksDuringResetSlot"], "0",
        "click during await resetActorSlot must be blocked by HydrationGate"
    );
    assert_eq!(
        res["hydrationGate"]["duringResetSlot"]["clicksAfterResetSlot"], "1",
        "click after HydrationGate transitions to Live must work"
    );
    assert_eq!(
        res["hydrationGate"]["duringResetSlot"]["resetFallback"],
        true
    );
    assert_eq!(
        res["hydrationGate"]["afterAccept"]["clicksInsideConfirm2"], "0",
        "click before confirmReplay(true) must be blocked"
    );
    assert_eq!(
        res["hydrationGate"]["afterAccept"]["hydratedAfterAccept"],
        true
    );
    assert!(
        matches!(
            res["hydrationGate"]["afterAccept"]["clicksAfterLiveClick"].as_str(),
            Some("1") | Some("2")
        ),
        "click after HydrationGate Live must increment count, got: {}",
        res["hydrationGate"]["afterAccept"]
    );

    // Assert Control 5: Unauthorized / mutation / bad-store / oversized / malformed SSR replay rows rejected.
    for key in [
        "unauthorizedOp",
        "mutationOp",
        "badStoreUpdate",
        "oversizedQuery",
        "malformedQuery",
        "malformedStoreUpdate",
    ] {
        assert_eq!(
            res["replayAdmission"][key]["fallback"], true,
            "bad replay {key} must be rejected by broker_admit_replay_entry and trigger fallback"
        );
        let err = res["replayAdmission"][key]["errText"]
            .as_str()
            .unwrap_or("");
        assert!(
            err.contains("SSR_REPLAY_DENIED"),
            "bad replay {key} must record SSR_REPLAY_DENIED, got: {err}"
        );
    }

    // Assert Control 6: Missing broker exports and ABI mismatch fail closed with zero DOM mutations.
    for drop_name in [
        "broker_evaluate_neutral_response",
        "broker_validate_frame",
        "broker_adopt_subtree",
        "broker_admit_replay_entry",
        "broker_validate_credentials",
        "broker_admit_host_op",
        "broker_admit_capability_pin",
        "broker_validate_slot_table",
    ] {
        assert_eq!(
            res["missingBrokerAndAbi"]["missingExportResults"][drop_name]["failedClosed"], true,
            "missing {drop_name} must fail closed"
        );
        assert_eq!(
            res["missingBrokerAndAbi"]["missingExportResults"][drop_name]["zeroDomMutations"], true,
            "missing {drop_name} must make zero DOM mutations"
        );
    }
    assert_eq!(res["missingBrokerAndAbi"]["abiMismatchFailedClosed"], true);
    assert_eq!(res["missingBrokerAndAbi"]["abiZeroDomMutations"], true);
}

/// Real Chromium V8 WebAssembly per-frame `broker_validate_frame` overhead benchmark
/// on the release `fetch_broker_wasm.wasm` binary (small=10, medium=100, large=1000 ops).
#[test]
#[ignore = "real headless Chromium V8 release WASM benchmark"]
fn cdp_benchmark_broker_validate_frame_release_wasm() {
    let broker_wasm = read_prebuilt_wasm(
        "crates/fetch-broker-wasm",
        "wasm32-unknown-unknown",
        "fetch_broker_wasm.wasm",
    );
    let mut routes = BTreeMap::new();
    routes.insert(
        "/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm".to_owned(), broker_wasm),
    );

    let bench_html = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>WFRM Broker Bench</title></head>
<body>
<script type="module">
window.__runWfrmBench = async function() {
  const resp = await fetch('/fetch_broker_wasm.wasm');
  const bytes = await resp.arrayBuffer();
  const { instance } = await WebAssembly.instantiate(bytes, {});
  const ex = instance.exports;
  const enc = new TextEncoder();

  function encodeFrame(ops) {
    const chunks = [];
    const pushU8 = (v) => chunks.push(new Uint8Array([v & 0xff]));
    const pushU32 = (v) => { const b = new Uint8Array(4); new DataView(b.buffer).setUint32(0, v >>> 0, true); chunks.push(b); };
    const pushStr = (s) => { const b = enc.encode(s); pushU32(b.length); chunks.push(b); };
    pushU32(0x5746524d);
    pushU32(ops.length);
    for (const o of ops) {
      if (o.op === 0) { pushU8(0); pushU32(o.id); pushU32(o.actor); pushStr(o.name); }
      else if (o.op === 1) { pushU8(1); pushU32(o.id); pushStr(o.tag); pushU8(0); }
      else if (o.op === 2) { pushU8(2); pushU32(o.id); pushStr(o.text); }
      else if (o.op === 3) { pushU8(3); pushU32(o.id); pushStr(o.text); }
      else if (o.op === 4) { pushU8(4); pushU32(o.id); pushStr(o.k); pushStr(o.v); }
      else if (o.op === 8) { pushU8(8); pushU32(o.parent); pushU32(o.child); pushU32(o.idx); }
    }
    pushU32(0);
    for (let i = 0; i < 7; i++) pushU32(0);
    let total = 0; for (const c of chunks) total += c.length;
    const out = new Uint8Array(total);
    let off = 0; for (const c of chunks) { out.set(c, off); off += c.length; }
    return out;
  }

  function callWfrm(fn, payload, actorIdx = null) {
    const p = ex.broker_wfrm_input_ptr(payload.length) >>> 0;
    new Uint8Array(ex.memory.buffer, p, payload.length).set(payload);
    return actorIdx === null ? ex[fn](payload.length >>> 0) : ex[fn](actorIdx >>> 0, payload.length >>> 0);
  }

  // Init 1 actor with slot a0: actor_count(4) + slots_len(4) + slot_id(4) + actor_idx(4) + has_parent(1) + name_len(4) + "a0"(2) + nested_len(4)
  const initBuf = new Uint8Array(4 + 4 + 4 + 4 + 1 + 4 + 2 + 4);
  const dv = new DataView(initBuf.buffer);
  dv.setUint32(0, 1, true);   // actor_count
  dv.setUint32(4, 1, true);   // slots_len
  dv.setUint32(8, 1, true);   // slot_id
  dv.setUint32(12, 0, true);  // actor_idx
  initBuf[16] = 0;            // parent_slot = None
  dv.setUint32(17, 2, true);  // "a0".length
  initBuf.set(enc.encode('a0'), 21);
  dv.setUint32(23, 0, true);  // nested_pairs_len
  if (callWfrm('broker_init_dom_slots', initBuf) !== 1) throw new Error('init_dom_slots failed');

  // Mount initial 500 elements + 500 text nodes
  const mountOps = [{ op: 0, id: 1, actor: 0, name: 'main' }];
  for (let i = 0; i < 500; i++) {
    mountOps.push({ op: 1, id: 1024 + i, tag: 'div' });
    mountOps.push({ op: 4, id: 1024 + i, k: 'class', v: 'row' });
    mountOps.push({ op: 2, id: 2048 + i, text: 'init' });
    mountOps.push({ op: 8, parent: 1024 + i, child: 2048 + i, idx: 0 });
    mountOps.push({ op: 8, parent: 1, child: 1024 + i, idx: 0 });
  }
  const mountFrame = encodeFrame(mountOps);
  if (callWfrm('broker_validate_frame', mountFrame, 0) !== 1) throw new Error('mount validate failed');

  const out = {};
  for (const [label, opCount, iters] of [['small_10_ops', 10, 2000], ['medium_100_ops', 100, 1000], ['large_1000_ops', 1000, 300]]) {
    const ops = [];
    for (let i = 0; i < opCount; i++) {
      const idx = i % 500;
      if (i % 2 === 0) ops.push({ op: 4, id: 1024 + idx, k: 'class', v: 'row active' });
      else ops.push({ op: 3, id: 2048 + idx, text: 'updated cell' });
    }
    const frame = encodeFrame(ops);
    // Warmup
    for (let i = 0; i < 100; i++) {
      if (callWfrm('broker_validate_frame', frame, 0) !== 1) throw new Error('warmup failed');
    }
    const t0 = performance.now();
    for (let i = 0; i < iters; i++) {
      if (callWfrm('broker_validate_frame', frame, 0) !== 1) throw new Error('bench failed');
    }
    const elapsedUs = (performance.now() - t0) * 1000;
    out[label] = {
      frameBytes: frame.length,
      iters,
      meanUsPerFrame: Number((elapsedUs / iters).toFixed(2)),
    };
  }
  return out;
};
</script>
</body></html>"#;

    routes.insert(
        "/bench.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            bench_html.as_bytes().to_vec(),
        ),
    );
    let server = StaticServer::start(routes);
    let mut browser = BrowserSession::launch();
    browser.navigate(&format!("{}/bench.html", server.base_url));
    for _ in 0..200 {
        if let Ok(v) = browser
            .cdp
            .eval_promise("Promise.resolve(typeof window.__runWfrmBench)")
            && v.as_str() == Some("function")
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let bench = browser
        .cdp
        .eval_promise("window.__runWfrmBench()")
        .expect("run WFRM benchmark in Chromium V8");
    println!(
        "[Chromium V8 release WASM bench] broker_validate_frame:\n{}",
        serde_json::to_string_pretty(&bench).unwrap()
    );
    for key in ["small_10_ops", "medium_100_ops", "large_1000_ops"] {
        let us = bench[key]["meanUsPerFrame"]
            .as_f64()
            .expect("meanUsPerFrame");
        assert!(
            us > 0.0 && us < 50_000.0,
            "{key} latency out of bounds: {us} us"
        );
    }
}
