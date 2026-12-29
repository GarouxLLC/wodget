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
    future::Future,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    pin::Pin,
    process::{Command as ProcessCommand, Stdio},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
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
    wasm::{ValueProfile, WasmEmitOptions, compile_wasm, compile_wasm_neutral},
    web::profile::Profile,
};
use wodget_ssr::{
    ApiResponse, AsyncSsrCapabilityRegistry, AsyncSsrCredentialMode, AsyncSsrOutput,
    AsyncSsrRequest, AsyncSsrTransport, AsyncSsrTrustedCapability, AsyncSsrTrustedContext,
    ChunkedWriter, ClosureCredentialProvider, ClosureHttpSsrTransport, DeclarativeHttpCapability,
    HttpApiHandler, InProcessActorEngine, InProcessBrokerEngine, InProcessGatewayCapability,
    PreparedBundle, ServedAsset, SsrBundle, SsrCancellationToken, SsrCapabilityRegistry,
    SsrConcurrencyLimiter, SsrCredentialMap, SsrHostContext, SsrHttpOutcome, SsrHttpRequest,
    SsrHttpResponse, SsrHttpServerConfig, SsrMediatedFetchRequest, SsrPageOptions, SsrQueryOutcome,
    SsrQueryRequest, SsrRequest, SsrServerOptions, SsrStreamReport, SsrTransport,
    SyncCredentialProviderAdapter, TrustedContractKey, VecAsyncOutput, WasmCapGuard,
    WasmCapabilityFactory, sha256_hex, spawn_ssr_server, stream_page, stream_page_prepared_async,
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

struct SyncGate {
    released: Mutex<bool>,
    cv: std::sync::Condvar,
}

impl SyncGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            released: Mutex::new(false),
            cv: std::sync::Condvar::new(),
        })
    }

    fn wait(&self, timeout: Duration) {
        let mut g = self.released.lock().unwrap();
        let deadline = Instant::now() + timeout;
        while !*g {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (next, res) = self.cv.wait_timeout(g, rem).unwrap();
            g = next;
            if res.timed_out() {
                break;
            }
        }
    }

    fn release(&self) {
        let mut g = self.released.lock().unwrap();
        *g = true;
        self.cv.notify_all();
    }
}

struct SharedStationBackend {
    items: Mutex<Vec<Value>>,
    list_hits: AtomicUsize,
    add_hits: AtomicUsize,
    delay_ms: u64,
    list_gate: Option<Arc<SyncGate>>,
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
            list_gate: None,
        }
    }

    fn with_gate(gate: Arc<SyncGate>) -> Self {
        let mut b = Self::new(0);
        b.list_gate = Some(gate);
        b
    }

    fn list_json(&self) -> String {
        if let Some(gate) = &self.list_gate {
            gate.wait(Duration::from_secs(10));
        } else if self.delay_ms > 0 {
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

type WasmArtifactKey = (String, String, Vec<String>);

fn build_wasm_artifact(crate_rel: &str, artifact_name: &str, extra_args: &[&str]) -> Vec<u8> {
    static CACHE: OnceLock<Mutex<BTreeMap<WasmArtifactKey, Vec<u8>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    let key: WasmArtifactKey = (
        crate_rel.to_owned(),
        artifact_name.to_owned(),
        extra_args.iter().map(|s| (*s).to_owned()).collect(),
    );
    if let Some(cached) = cache.lock().unwrap().get(&key) {
        return cached.clone();
    }

    let root = repo_root();
    let prebuilt_name = artifact_name;
    let wasm_target = if crate_rel.contains("gateway-capability-wasm") {
        "wasm32-unknown-unknown"
    } else {
        "wasm32-wasip1"
    };
    let prebuilt_path = root
        .join(crate_rel)
        .join("target")
        .join(wasm_target)
        .join("release")
        .join(prebuilt_name);
    if prebuilt_path.is_file() {
        let bytes = fs::read(&prebuilt_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", prebuilt_path.display()));
        cache.lock().unwrap().insert(key, bytes.clone());
        return bytes;
    }

    let manifest_path = root.join(crate_rel).join("Cargo.toml");
    let mut cmd = ProcessCommand::new("cargo");
    cmd.current_dir(&root)
        .args([
            "build",
            "--offline",
            "--release",
            "--target",
            wasm_target,
            "--manifest-path",
        ])
        .arg(&manifest_path)
        .args(extra_args);
    let output = cmd.output().expect("invoke cargo build for wasm target");
    assert!(
        output.status.success(),
        "failed to build {crate_rel} ({artifact_name}):\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let wasm_path = env::var_os("CARGO_TARGET_DIR")
        .map(|path| root.join(path))
        .unwrap_or_else(|| root.join(crate_rel).join("target"))
        .join(wasm_target)
        .join("release")
        .join(artifact_name);
    let bytes =
        fs::read(&wasm_path).unwrap_or_else(|e| panic!("read {}: {e}", wasm_path.display()));
    cache.lock().unwrap().insert(key, bytes.clone());
    bytes
}

fn stage_wasm_runtime_dir() -> PathBuf {
    static STAGED: OnceLock<PathBuf> = OnceLock::new();
    STAGED
        .get_or_init(|| {
            let dir = unique_temp_dir("validated-rt");
            let actor =
                build_wasm_artifact("crates/actor-wasm-runtime", "actor_wasm_runtime.wasm", &[]);
            let broker =
                build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);
            fs::write(dir.join("actor_wasm_runtime.wasm"), &actor)
                .expect("stage actor_wasm_runtime.wasm");
            fs::write(dir.join("fetch_broker_wasm.wasm"), &broker)
                .expect("stage fetch_broker_wasm.wasm");
            dir
        })
        .clone()
}

fn attach_validated_wasm_runtimes(bundle: &mut wodget::wasm::WasmBundle) {
    let rt_dir = stage_wasm_runtime_dir();
    bundle
        .attach_runtime_dir(&rt_dir)
        .expect("attach Finding 4 wasmparser-validated WASM runtimes");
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
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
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

    fn eval_promise(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "awaitPromise": true, "returnByValue": true }),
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
                        if name == "actor_wasm_runtime.wasm" {
                            let start = Instant::now();
                            while !release_dom_shell.load(Ordering::SeqCst)
                                && start.elapsed() < Duration::from_secs(5)
                            {
                                thread::sleep(Duration::from_millis(15));
                            }
                        }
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
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile E2E SSR bundle");
    let _ = (&actor_wasm, &broker_wasm);
    attach_validated_wasm_runtimes(&mut wasm_bundle);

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
    let actor_core_wasm =
        build_wasm_artifact("crates/actor-wasm-runtime", "actor_wasm_runtime.wasm", &[]);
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
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            enable_ssr: false,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        };
        let mut csr = wodget::wasm::emit_with_options(&checked, Some(&policy), &csr_opts).unwrap();
        let csr_app_bytes = csr.app_wir.as_deref().map_or(0, <[u8]>::len)
            + csr.app_css.len()
            + csr.dom_shell_mjs.len()
            + csr.index_html.as_deref().map_or(0, str::len)
            + csr.manifest_json.len();

        let ssr_opts = WasmEmitOptions {
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            enable_ssr: true,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        };
        let mut ssr = wodget::wasm::emit_with_options(&checked, Some(&policy), &ssr_opts).unwrap();
        let stream_swap_len = ssr
            .extra_text_files
            .get("stream-swap.mjs")
            .map_or(0, String::len);
        let ssr_app_bytes = ssr.app_wir.as_deref().map_or(0, <[u8]>::len)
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

            attach_validated_wasm_runtimes(&mut csr);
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
                (
                    "application/octet-stream".to_owned(),
                    csr.app_wir.expect("shared csr app.wir"),
                ),
            );
            w_map.insert(
                "/actor_wasm_runtime.wasm".to_owned(),
                ("application/wasm".to_owned(), actor_core_wasm.clone()),
            );
            w_map.insert(
                "/fetch_broker_wasm.wasm".to_owned(),
                ("application/wasm".to_owned(), broker_wasm.clone()),
            );
            ui_controls_csr_files = Some(w_map);

            attach_validated_wasm_runtimes(&mut ssr);
            ui_controls_ssr_bundle = Some(Arc::new(SsrBundle::from_wasm_bundle(&ssr).unwrap()));
        }
    }
    println!(
        "Shared cacheable WASM runtimes: actor_wasm_runtime.wasm = {} B, fetch_broker_wasm.wasm = {} B (total {} B)",
        actor_core_wasm.len(),
        broker_wasm.len(),
        actor_core_wasm.len() + broker_wasm.len()
    );

    // Compile Station Directory (150ms simulated API latency) in all 3 modes.
    let st_policy = WodgetPolicy::from_json(E2E_APP_POLICY).unwrap();
    let st_prog = wodget::parser::parse(E2E_APP_SOURCE).unwrap();
    let st_checked = wodget::check::check_profile(&st_prog, &st_policy, Profile::Legacy).unwrap();
    let st_classic = wodget::web::emit(&st_checked);
    let mut st_csr = compile_wasm(
        E2E_APP_SOURCE,
        &st_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            enable_ssr: false,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_validated_wasm_runtimes(&mut st_csr);
    let mut st_ssr = compile_wasm(
        E2E_APP_SOURCE,
        &st_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            enable_ssr: true,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_validated_wasm_runtimes(&mut st_ssr);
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
        (
            "application/octet-stream".to_owned(),
            st_csr.app_wir.expect("shared st_csr app.wir"),
        ),
    );
    st_csr_files.insert(
        "/actor_wasm_runtime.wasm".to_owned(),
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
        let _ = (&actor_wasm, &broker_wasm);
        attach_validated_wasm_runtimes(b);
    };

    // Bundle 1: Station Directory (typing "Relay" while 450ms SSR query is still pending!)
    let policy1 = WodgetPolicy::from_json(E2E_APP_POLICY).unwrap();
    let mut wasm1 = compile_wasm(
        E2E_APP_SOURCE,
        &policy1,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm1);
    let bundle1 = Arc::new(SsrBundle::from_wasm_bundle(&wasm1).unwrap());
    let gate1 = SyncGate::new();
    let backend1 = Arc::new(SharedStationBackend::with_gate(Arc::clone(&gate1)));
    let srv1 = spawn_ssr_server(
        bundle1,
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions {
            deadline_ms: 8_000,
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
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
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
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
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
        gate1.release();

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

    gate1.release();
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
        let _ = (&actor_wasm, &broker_wasm);
        attach_validated_wasm_runtimes(b);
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

    struct GatedPingTransport(Arc<SyncGate>);
    impl SsrTransport for GatedPingTransport {
        fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
            self.0.wait(Duration::from_secs(10));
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
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm_swap);
    let gate_swap = SyncGate::new();
    let srv_swap = spawn_ssr_server(
        Arc::new(SsrBundle::from_wasm_bundle(&wasm_swap).unwrap()),
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions {
            deadline_ms: 8_000,
            transport: Arc::new(GatedPingTransport(Arc::clone(&gate_swap))),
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
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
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
        gate_swap.release();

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

    gate_swap.release();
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
                            let req = SsrRequest::new("/", "").with_deadline_ms(8_000);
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
                                deadline_ms: 8_000,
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
        let _ = (&actor_wasm, &broker_wasm);
        attach_validated_wasm_runtimes(b);
    };

    // 1. Delayed /stream-swap.mjs (250ms) + slow query (550ms): type "Relay" and blur before swap!
    let policy1 = WodgetPolicy::from_json(E2E_APP_POLICY).unwrap();
    let mut wasm1 = compile_wasm(
        E2E_APP_SOURCE,
        &policy1,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm1);
    let bundle1 = Arc::new(SsrBundle::from_wasm_bundle(&wasm1).unwrap());
    let gate1 = SyncGate::new();
    let backend1 = Arc::new(SharedStationBackend::with_gate(Arc::clone(&gate1)));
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
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    attach_wasm(&mut wasm2);
    let gate_radio = SyncGate::new();
    struct GatedRadioTransport(Arc<SyncGate>);
    impl SsrTransport for GatedRadioTransport {
        fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
            self.0.wait(Duration::from_secs(10));
            SsrQueryOutcome::OkJson(json!({ "ready": true }).to_string())
        }
    }
    let srv_radio = spawn_ssr_server(
        Arc::new(SsrBundle::from_wasm_bundle(&wasm2).unwrap()),
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        SsrServerOptions {
            deadline_ms: 8_000,
            transport: Arc::new(GatedRadioTransport(Arc::clone(&gate_radio))),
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
        gate1.release();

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
        gate_radio.release();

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

    gate1.release();
    gate_radio.release();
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
    let mut wasm_bundle = compile_wasm(
        gated_source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile query-gated app");
    let _ = (&actor_wasm, &broker_wasm);
    attach_validated_wasm_runtimes(&mut wasm_bundle);
    let bundle = Arc::new(SsrBundle::from_wasm_bundle(&wasm_bundle).expect("ssr bundle"));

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
    let mut wasm_bundle = compile_wasm(
        app_source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile per-control fallback app");
    let _ = (&actor_wasm, &broker_wasm);
    attach_validated_wasm_runtimes(&mut wasm_bundle);
    let bundle = Arc::new(SsrBundle::from_wasm_bundle(&wasm_bundle).expect("ssr bundle"));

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

    let rt_dir = unique_temp_dir("neutral-rt");
    fs::create_dir_all(&rt_dir).unwrap();
    fs::write(rt_dir.join("actor_wasm_runtime.wasm"), &actor_wasm).unwrap();
    fs::write(rt_dir.join("fetch_broker_wasm.wasm"), &broker_wasm).unwrap();

    let mut wasm_bundle = compile_wasm_neutral(
        app_source,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &WasmEmitOptions {
            enable_ssr: true,
            neutral_plans: checked_plans,
            runtime_dir: Some(rt_dir.clone()),
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile multi-binding neutral SSR bundle");
    let _ = fs::remove_dir_all(&rt_dir);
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

    let api_origin_id = ssr_bundle.manifest.origins[&api_origin];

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

    // External strict-CSP ES module served natively under `asset_base` via `SsrPageOptions`
    // (ZERO HTML rewriting, ZERO inline scripts) that mounts `dom-shell.mjs` with browser
    // capabilities matching the manifest pins + invocation counters to prove zero double-execution!
    let boot_neutral_mjs = format!(
        r#"import {{ mount }} from './dom-shell.mjs';

globalThis.__TRUSTED_JS_INVOKES__ = 0;

const capResp = await fetch(new URL('./gateway_capability_wasm.wasm', import.meta.url), {{ cache: 'no-store' }});
const capBytes = new Uint8Array(await capResp.arrayBuffer());
const root = document.getElementById('app');

let confirmations = 0;
const handle = await mount(root, {{
  config: './manifest.json',
  disableAmbientFetch: true,
  confirmReplay(receipt) {{
    if (++confirmations !== 1 || receipt.version !== 1 || !Object.isFrozen(receipt.consumed)
      || !receipt.consumed.length || receipt.prefix !== root.dataset.wodgetDomPrefix)
      throw Error('missing actor replay evidence');
    return true;
  }},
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
if (confirmations !== 1) throw Error('missing replay confirmation');
document.documentElement.dataset.ready = 'true';
globalThis.__WODGET_WASM__ = handle;
"#,
        digest_json = serde_json::to_string(&gateway_digest).unwrap(),
        notes_plan_json = notes_gw_plan,
        layout_plan_json = layout_gw_plan,
    );

    ssr_bundle.assets.insert(
        "boot-neutral.mjs".to_owned(),
        ServedAsset {
            bytes: boot_neutral_mjs.into_bytes(),
            mime: "text/javascript; charset=utf-8".to_owned(),
        },
    );
    let bundle = Arc::new(ssr_bundle);

    // 4. Spawn the built-in `wodget-ssr` loopback server using first-class `SsrPageOptions`
    //    and `SsrHttpServerConfig` (autostart=false, custom external bootstrap_module,
    //    independent `application_base` & `asset_base`, strict CSP, zero HTML rewriting!).
    let page_options = SsrPageOptions::new()
        .with_autostart(false)
        .with_bootstrap_module("boot-neutral.mjs")
        .with_application_base("/")
        .with_asset_base("/assets/neutral-v1/");
    let ssr_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind neutral SSR server");
    let srv = spawn_ssr_server(
        Arc::clone(&bundle),
        ssr_listener,
        SsrHttpServerConfig::from(SsrServerOptions {
            deadline_ms: 1_500,
            transport: ssr_transport as Arc<dyn SsrTransport>,
            api_handler: None,
            host_context_factory: None,
            capabilities: Some(Arc::clone(&ssr_caps)),
        })
        .with_page_options(page_options),
    )
    .expect("spawn neutral SSR server");
    let ssr_origin = srv.origin();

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

        cdp.call("Page.navigate", json!({ "url": format!("{ssr_origin}/") }))?;

        // Wait for hydration AND deferred third-party WASM capability (`compute_layout`) to finish.
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelector('.layout-ok')?.textContent === 'Layout-WASM-Ready'",
            "provider-neutral SSR page did not hydrate and resolve deferred thirdparty.layout capability",
        )?;

        // Pause briefly to guarantee no delayed redundant fetch fires after hydration.
        thread::sleep(Duration::from_millis(200));

        // Verify first-class `SsrPageOptions` shell attributes & zero inline executable scripts.
        let shell_meta = cdp.eval_json(
            "({ \
                autostart: document.documentElement.dataset.wodgetAutostart, \
                appBase: document.documentElement.dataset.appBase, \
                assetBase: document.documentElement.dataset.wodgetAssetBase, \
                bootScript: Array.from(document.querySelectorAll('script[type=\"module\"]')).map((s) => s.getAttribute('src')), \
                inlineExecScripts: Array.from(document.querySelectorAll('script')).filter((s) => s.type !== 'application/json' && (!s.src || (s.textContent || '').trim().length > 0)).length \
            })",
        )?;
        assert_eq!(shell_meta["autostart"], json!("false"), "{shell_meta}");
        assert_eq!(shell_meta["appBase"], json!("/"), "{shell_meta}");
        assert_eq!(
            shell_meta["assetBase"],
            json!("/assets/neutral-v1/"),
            "{shell_meta}"
        );
        assert_eq!(
            shell_meta["bootScript"],
            json!(["/assets/neutral-v1/boot-neutral.mjs"]),
            "{shell_meta}"
        );
        assert_eq!(shell_meta["inlineExecScripts"], json!(0), "{shell_meta}");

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

    drop(srv);
    api_stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", api_port));
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("Chromium provider-neutral SSR test failed: {err}");
    }
}

// ============================================================================
// Executor-Agnostic Async Helpers for Sec. 13 E2E & Sec. 14 Local Benchmark
// ============================================================================

fn block_on_std<F: Future>(fut: F) -> F::Output {
    struct CondWaker {
        ready: Mutex<bool>,
        cv: Condvar,
    }
    impl Wake for CondWaker {
        fn wake(self: Arc<Self>) {
            *self.ready.lock().unwrap() = true;
            self.cv.notify_one();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            *self.ready.lock().unwrap() = true;
            self.cv.notify_one();
        }
    }

    let state = Arc::new(CondWaker {
        ready: Mutex::new(true),
        cv: Condvar::new(),
    });
    let waker = Waker::from(Arc::clone(&state));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);

    loop {
        *state.ready.lock().unwrap() = false;
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => {
                let mut ready = state.ready.lock().unwrap();
                while !*ready {
                    ready = state.cv.wait(ready).unwrap();
                }
            }
        }
    }
}

struct AsyncGate {
    open: AtomicBool,
    wakers: Mutex<Vec<Waker>>,
}

impl AsyncGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            open: AtomicBool::new(false),
            wakers: Mutex::new(Vec::new()),
        })
    }

    fn release(&self) {
        if !self.open.swap(true, Ordering::AcqRel) {
            let wakers = std::mem::take(&mut *self.wakers.lock().unwrap());
            for w in wakers {
                w.wake();
            }
        }
    }

    async fn wait(&self) {
        std::future::poll_fn(|cx| {
            if self.open.load(Ordering::Acquire) {
                return Poll::Ready(());
            }
            let mut guard = self.wakers.lock().unwrap();
            if self.open.load(Ordering::Acquire) {
                return Poll::Ready(());
            }
            if !guard.iter().any(|w| w.will_wake(cx.waker())) {
                guard.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await;
    }
}

struct AsyncBarrier {
    target: usize,
    arrived: AtomicUsize,
    wakers: Mutex<Vec<Waker>>,
}

impl AsyncBarrier {
    fn new(target: usize) -> Arc<Self> {
        Arc::new(Self {
            target,
            arrived: AtomicUsize::new(0),
            wakers: Mutex::new(Vec::new()),
        })
    }

    async fn arrive_and_wait(&self) {
        let prev = self.arrived.fetch_add(1, Ordering::AcqRel);
        if prev + 1 >= self.target {
            let wakers = std::mem::take(&mut *self.wakers.lock().unwrap());
            for w in wakers {
                w.wake();
            }
            return;
        }
        std::future::poll_fn(|cx| {
            if self.arrived.load(Ordering::Acquire) >= self.target {
                return Poll::Ready(());
            }
            let mut guard = self.wakers.lock().unwrap();
            if self.arrived.load(Ordering::Acquire) >= self.target {
                return Poll::Ready(());
            }
            if !guard.iter().any(|w| w.will_wake(cx.waker())) {
                guard.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await;
    }
}

struct AsyncSleepFuture {
    done: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<Waker>>>,
    started: bool,
    dur: Duration,
}

fn async_sleep(dur: Duration) -> AsyncSleepFuture {
    AsyncSleepFuture {
        done: Arc::new(AtomicBool::new(false)),
        waker: Arc::new(Mutex::new(None)),
        started: false,
        dur,
    }
}

impl Future for AsyncSleepFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.done.load(Ordering::Acquire) {
            return Poll::Ready(());
        }
        *this.waker.lock().unwrap() = Some(cx.waker().clone());
        if !this.started {
            this.started = true;
            let done = Arc::clone(&this.done);
            let waker = Arc::clone(&this.waker);
            let dur = this.dur;
            thread::spawn(move || {
                thread::sleep(dur);
                done.store(true, Ordering::Release);
                if let Some(w) = waker.lock().unwrap().take() {
                    w.wake();
                }
            });
        }
        if this.done.load(Ordering::Acquire) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

struct ChunkedTcpAsyncOutput {
    inner: ChunkedWriter<TcpStream>,
    recorded_html: Vec<u8>,
    chunk_times: Vec<Instant>,
    on_first_flush: Option<Box<dyn FnOnce(Instant) + Send>>,
}

impl ChunkedTcpAsyncOutput {
    fn new(stream: TcpStream, on_first_flush: Option<Box<dyn FnOnce(Instant) + Send>>) -> Self {
        Self {
            inner: ChunkedWriter::new(stream),
            recorded_html: Vec::new(),
            chunk_times: Vec::new(),
            on_first_flush,
        }
    }

    fn finish(self) -> std::io::Result<(Vec<u8>, Vec<Instant>)> {
        let _ = self.inner.finish()?;
        Ok((self.recorded_html, self.chunk_times))
    }
}

impl AsyncSsrOutput for ChunkedTcpAsyncOutput {
    fn write_chunk<'a>(
        &'a mut self,
        chunk: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + 'a>> {
        self.recorded_html.extend_from_slice(&chunk);
        let res = self.inner.write_all(&chunk);
        Box::pin(async move { res })
    }

    fn flush<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + 'a>> {
        let res = self.inner.flush();
        let now = Instant::now();
        self.chunk_times.push(now);
        if let Some(cb) = self.on_first_flush.take() {
            cb(now);
        }
        Box::pin(async move { res })
    }
}

// ============================================================================
// Sec. 13: Product-Neutral Orders & Inventory Full End-to-End Compatibility
// Fixture & All 15 Real-Chromium Assertions
// ============================================================================

struct OrdersDeploymentCompiled {
    prepared: PreparedBundle,
    binding_digest: String,
    plan_digests: BTreeMap<String, String>,
}

fn compile_orders_inventory_deployment(
    revision_tag: &str,
    api_origin: &str,
    actor_wasm: &[u8],
    broker_wasm: &[u8],
    bootstrap_mjs: String,
    host_theme_css: &str,
) -> OrdersDeploymentCompiled {
    let app_source = format!(
        r#"
app "Orders & Inventory {revision_tag}" {{
  layout shell;

  record Empty {{}}
  record OrderParam {{ id: text; }}
  union AppRoute {{ Dashboard; OrderDetail(OrderParam); }}
  record RouteLocation {{ route: option<AppRoute>; }}

  record OrderItem {{ id: text; title: text; qty: number; }}
  record OrdersList {{ viewer: text; lead_id: text; items: list<OrderItem>; }}
  record Problem {{ code: text; detail: text; }}
  union OrdersReply {{ Status200(OrdersList); DefaultResponse(Problem); }}

  record InventorySummary {{ warehouse_count: number; available_units: number; }}
  union InventoryReply {{ Status200(InventorySummary); DefaultResponse(Problem); }}

  record WarehouseStatus {{ state: text; region: text; }}
  union WarehouseReply {{ Status200(WarehouseStatus); DefaultResponse(Problem); }}

  record OrderDetailRec {{ id: text; summary: text; }}
  union OrderDetailReply {{
    Status200(OrderDetailRec);
    Status404(Problem);
    Status409(Problem);
    DefaultResponse(Problem);
  }}

  record AuditReq {{ order_id: text; }}
  record AuditTrail {{ order_id: text; note: text; }}
  union AuditReply {{ Status200(AuditTrail); DefaultResponse(Problem); }}

  record RestockReq {{ order_id: text; delta: number; }}
  record RestockOk {{ order_id: text; new_qty: number; }}
  union RestockReply {{
    Status200(RestockOk);
    Status409(Problem);
    DefaultResponse(Problem);
  }}

  record PrefsRes {{ theme: text; density: text; }}
  union PrefsReply {{ Status200(PrefsRes); DefaultResponse(Problem); }}

  capability watch_route stream(Empty) -> RouteLocation;
  capability push_route mutation(AppRoute) -> RouteLocation;
  capability list_orders query(text) -> OrdersReply;
  capability inventory_summary query(text) -> InventoryReply;
  capability warehouse_status query(text) -> WarehouseReply;
  capability lookup_missing_order query(text) -> OrderDetailReply;
  capability order_audit_trail query(AuditReq) -> AuditReply;
  capability submit_restock mutation(RestockReq) -> RestockReply;
  capability browser_workspace_prefs query(text) -> PrefsReply;

  fn route_title(r: AppRoute) -> text = match (r) {{
    Dashboard => "Dashboard";
    OrderDetail(p) => "Order Detail: " + p.id;
  }};

  fn orders_lead(r: OrdersReply) -> text = match (r) {{
    Status200(o) => o.lead_id;
    DefaultResponse(_p) => "";
  }};

  fn orders_viewer(r: OrdersReply) -> text = match (r) {{
    Status200(o) => o.viewer;
    DefaultResponse(_p) => "unknown";
  }};

  fn orders_items(r: OrdersReply) -> list<OrderItem> = match (r) {{
    Status200(o) => o.items;
    DefaultResponse(_p) => OrdersList {{ viewer: "", lead_id: "", items: [] }}.items;
  }};

  fn inventory_warehouses(r: InventoryReply) -> number = match (r) {{
    Status200(s) => s.warehouse_count;
    DefaultResponse(_p) => 0;
  }};

  fn inventory_units(r: InventoryReply) -> number = match (r) {{
    Status200(s) => s.available_units;
    DefaultResponse(_p) => 0;
  }};

  fn warehouse_label(r: WarehouseReply) -> text = match (r) {{
    Status200(w) => w.state + ":" + w.region;
    DefaultResponse(p) => "WH_ERR:" + p.code;
  }};

  fn missing_label(r: OrderDetailReply) -> text = match (r) {{
    Status200(d) => "FOUND:" + d.id;
    Status404(p) => "MISSING_404:" + p.code + ":" + p.detail;
    Status409(p) => "CONFLICT_409:" + p.code + ":" + p.detail;
    DefaultResponse(p) => "DEFAULT:" + p.code + ":" + p.detail;
  }};

  fn audit_label(r: AuditReply) -> text = match (r) {{
    Status200(a) => a.order_id + ":" + a.note;
    DefaultResponse(p) => "AUDIT_ERR:" + p.code;
  }};

  fn restock_label(r: RestockReply) -> text = match (r) {{
    Status200(ok) => "RESTOCKED:" + ok.order_id;
    Status409(p) => "RESTOCK_CONFLICT:" + p.code;
    DefaultResponse(p) => "RESTOCK_DEFAULT:" + p.code;
  }};

  fn restock_qty(r: RestockReply) -> number = match (r) {{
    Status200(ok) => ok.new_qty;
    Status409(_p) => 0;
    DefaultResponse(_p) => 0;
  }};

  fn prefs_label(r: PrefsReply) -> text = match (r) {{
    Status200(p) => p.theme + ":" + p.density;
    DefaultResponse(e) => "PREFS_ERR:" + e.code;
  }};

  style {{
    body {{ font-family: system-ui, sans-serif; margin: 0; padding: 16px; }}
    .shell {{ max-width: 840px; margin: 0 auto; display: grid; gap: 10px; }}
  }}

  actor console {{
    uses watch_route, push_route, list_orders, inventory_summary, warehouse_status,
         lookup_missing_order, order_audit_trail, submit_restock, browser_workspace_prefs;

    state restock_status: text = "idle";
    state restock_new_qty: number = 0;
    resource location: RouteLocation = watch_route(Empty {{}});
    derive current_route: AppRoute = value_or(value_or(location.data, RouteLocation {{ route: null }}).route, AppRoute::Dashboard());

    resource orders: OrdersReply = list_orders("active");
    resource inventory: InventoryReply = inventory_summary("all");
    resource warehouse: WarehouseReply = warehouse_status("primary");
    resource missing: OrderDetailReply = lookup_missing_order("ord-missing");
    resource audit: AuditReply = order_audit_trail(AuditReq {{
      order_id: orders_lead(value_or(orders.data, OrdersReply::DefaultResponse(Problem {{ code: "", detail: "" }})))
    }}) when has_value(orders.data);
    resource prefs: PrefsReply = browser_workspace_prefs("workspace");

    action go_dashboard() {{
      await push_route(AppRoute::Dashboard());
    }}

    action go_order_99() {{
      await push_route(AppRoute::OrderDetail(OrderParam {{ id: "ord-99" }}));
    }}

    action refresh_missing() {{
      refresh missing;
    }}

    action do_restock() {{
      let res = await submit_restock(RestockReq {{ order_id: "ord-42", delta: 25 }});
      set restock_status = restock_label(res);
      set restock_new_qty = restock_qty(res);
    }}

    view {{
      <section class="orders-console">
        <h1 class="deploy-heading">Orders &amp; Inventory [{revision_tag}]</h1>
        <p class="route-title">{{route_title(current_route)}}</p>
        <div class="nav-row">
          <button class="nav-dashboard-btn" on:click={{go_dashboard()}}>Dashboard</button>
          <button class="nav-order99-btn" on:click={{go_order_99()}}>Order 99</button>
          <button class="restock-btn" on:click={{do_restock()}}>Restock</button>
          <button class="refresh-missing-btn" on:click={{refresh_missing()}}>Recheck Missing</button>
        </div>
        <p class="restock-status">{{restock_status}}:{{restock_new_qty}}</p>

        {{#if has_value(orders.data)}}
          <p class="viewer-label">{{orders_viewer(value_or(orders.data, OrdersReply::DefaultResponse(Problem {{ code: "", detail: "" }})))}}</p>
          <ul class="orders-list">
            {{#each orders_items(value_or(orders.data, OrdersReply::DefaultResponse(Problem {{ code: "", detail: "" }}))) as item key item.id}}
              <li class="order-item">{{item.id}}:{{item.title}}</li>
            {{/each}}
          </ul>
        {{:else}}
          <p class="orders-loading">Loading orders...</p>
        {{/if}}

        {{#if has_value(inventory.data)}}
          <p class="inventory-ok">Warehouses:{{inventory_warehouses(value_or(inventory.data, InventoryReply::DefaultResponse(Problem {{ code: "", detail: "" }})))}}:Units:{{inventory_units(value_or(inventory.data, InventoryReply::DefaultResponse(Problem {{ code: "", detail: "" }})))}}</p>
        {{:else}}
          <p class="inventory-loading">Loading inventory...</p>
        {{/if}}

        {{#if has_value(warehouse.data)}}
          <p class="warehouse-ok">{{warehouse_label(value_or(warehouse.data, WarehouseReply::DefaultResponse(Problem {{ code: "", detail: "" }})))}}</p>
        {{:else}}
          <p class="warehouse-loading">Loading warehouse...</p>
        {{/if}}

        {{#if has_value(missing.data)}}
          <p class="missing-status-404">{{missing_label(value_or(missing.data, OrderDetailReply::DefaultResponse(Problem {{ code: "", detail: "" }})))}}</p>
        {{:else}}
          <p class="missing-loading">Checking missing order...</p>
        {{/if}}

        {{#if has_value(audit.data)}}
          <p class="audit-ok">{{audit_label(value_or(audit.data, AuditReply::DefaultResponse(Problem {{ code: "", detail: "" }})))}}</p>
        {{:else}}
          <p class="audit-loading">Loading audit trail...</p>
        {{/if}}

        {{#if has_value(prefs.data)}}
          <p class="prefs-ok">{{prefs_label(value_or(prefs.data, PrefsReply::DefaultResponse(Problem {{ code: "", detail: "" }})))}}</p>
        {{:else}}
          <p class="prefs-pending">Preferences pending hydration...</p>
        {{/if}}
      </section>
    }}
  }}
}}
"#
    );

    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = sha256_hex(&serde_json::to_vec(&inv_plan).unwrap());

    let mut checked_plans = BTreeMap::new();
    let mut plan_digests = BTreeMap::new();
    let mut register_v2_plan = |op_name: &str, rules: Value| -> String {
        let plan_json = json!({
            "schema_version": 2,
            "family": "transport",
            "audience": format!("orders-api-{op_name}"),
            "destination": api_origin,
            "transport": {
                "origin": api_origin,
                "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "invoke"}],
                "query": {},
                "method": "POST",
                "headers": {
                    "content-type": { "kind": "fixed", "value": "application/json" },
                    "x-operation": { "kind": "fixed", "value": op_name }
                },
                "credential_headers": {
                    "x-session-proof": 128,
                    "x-application-binding": 1024
                },
                "credentials": "omit",
                "request_bytes": 0,
                "response_bytes": 0,
                "deadline_ms": 15000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": rules
                }
            }
        });
        let checked = neutral_plans::parse(&plan_json.to_string()).expect("parse v2 plan");
        let digest = checked.digest().to_owned();
        checked_plans.insert(digest.clone(), checked);
        plan_digests.insert(op_name.to_owned(), digest.clone());
        digest
    };

    let ok_default_rules = json!([
        {
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "200" },
            "verdict": "applied",
            "completion": { "tag": "ok", "variant": "Status200" }
        },
        {
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "500" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "DefaultResponse" }
        }
    ]);
    let missing_rules = json!([
        {
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "200" },
            "verdict": "applied",
            "completion": { "tag": "ok", "variant": "Status200" }
        },
        {
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "404" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "Status404" }
        },
        {
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "409" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "Status409" }
        },
        {
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "418" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "DefaultResponse" }
        }
    ]);
    let restock_rules = json!([
        {
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "200" },
            "verdict": "applied",
            "completion": { "tag": "ok", "variant": "Status200" }
        },
        {
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "409" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "Status409" }
        }
    ]);

    let d_list_orders = register_v2_plan("list_orders", ok_default_rules.clone());
    let d_inventory = register_v2_plan("inventory_summary", ok_default_rules.clone());
    let d_warehouse = register_v2_plan("warehouse_status", ok_default_rules.clone());
    let d_missing = register_v2_plan("lookup_missing_order", missing_rules);
    let d_audit = register_v2_plan("order_audit_trail", ok_default_rules.clone());
    let d_restock = register_v2_plan("submit_restock", restock_rules);
    let d_prefs = register_v2_plan("browser_workspace_prefs", ok_default_rules);

    let transport_ports = vec![
        json!({"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}}),
        json!({"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}),
        json!({"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}}),
        json!({"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}),
    ];
    let make_grants = |op_name: &str, digest: &str| {
        json!({
            "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "request": {"direction":"egress","family":"transport","audience":format!("orders-api-{op_name}"),"destination":api_origin,"plan_digest":digest},
            "response": {"direction":"ingress","family":"transport","audience":format!("orders-api-{op_name}"),"destination":api_origin,"plan_digest":digest}
        })
    };

    let raw_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 2,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "OrderItem": { "kind": "record", "fields": { "id": { "kind": "text" }, "title": { "kind": "text" }, "qty": { "kind": "number" } } },
            "OrdersList": { "kind": "record", "fields": { "viewer": { "kind": "text" }, "lead_id": { "kind": "text" }, "items": { "kind": "list", "item": { "kind": "named", "name": "OrderItem" } } } },
            "Problem": { "kind": "record", "fields": { "code": { "kind": "text" }, "detail": { "kind": "text" } } },
            "OrdersReply": { "kind": "union", "variants": { "Status200": { "kind": "named", "name": "OrdersList" }, "DefaultResponse": { "kind": "named", "name": "Problem" } } },
            "InventorySummary": { "kind": "record", "fields": { "warehouse_count": { "kind": "number" }, "available_units": { "kind": "number" } } },
            "InventoryReply": { "kind": "union", "variants": { "Status200": { "kind": "named", "name": "InventorySummary" }, "DefaultResponse": { "kind": "named", "name": "Problem" } } },
            "WarehouseStatus": { "kind": "record", "fields": { "state": { "kind": "text" }, "region": { "kind": "text" } } },
            "WarehouseReply": { "kind": "union", "variants": { "Status200": { "kind": "named", "name": "WarehouseStatus" }, "DefaultResponse": { "kind": "named", "name": "Problem" } } },
            "OrderDetailRec": { "kind": "record", "fields": { "id": { "kind": "text" }, "summary": { "kind": "text" } } },
            "OrderDetailReply": { "kind": "union", "variants": { "Status200": { "kind": "named", "name": "OrderDetailRec" }, "Status404": { "kind": "named", "name": "Problem" }, "Status409": { "kind": "named", "name": "Problem" }, "DefaultResponse": { "kind": "named", "name": "Problem" } } },
            "AuditReq": { "kind": "record", "fields": { "order_id": { "kind": "text" } } },
            "AuditTrail": { "kind": "record", "fields": { "order_id": { "kind": "text" }, "note": { "kind": "text" } } },
            "AuditReply": { "kind": "union", "variants": { "Status200": { "kind": "named", "name": "AuditTrail" }, "DefaultResponse": { "kind": "named", "name": "Problem" } } },
            "RestockReq": { "kind": "record", "fields": { "order_id": { "kind": "text" }, "delta": { "kind": "number" } } },
            "RestockOk": { "kind": "record", "fields": { "order_id": { "kind": "text" }, "new_qty": { "kind": "number" } } },
            "RestockReply": { "kind": "union", "variants": { "Status200": { "kind": "named", "name": "RestockOk" }, "Status409": { "kind": "named", "name": "Problem" }, "DefaultResponse": { "kind": "named", "name": "Problem" } } },
            "PrefsRes": { "kind": "record", "fields": { "theme": { "kind": "text" }, "density": { "kind": "text" } } },
            "PrefsReply": { "kind": "union", "variants": { "Status200": { "kind": "named", "name": "PrefsRes" }, "DefaultResponse": { "kind": "named", "name": "Problem" } } }
        },
        "operations": {
            "list_orders": { "kind": "query", "input": { "kind": "text" }, "output": { "kind": "named", "name": "OrdersReply" }, "ports": &transport_ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" },
            "inventory_summary": { "kind": "query", "input": { "kind": "text" }, "output": { "kind": "named", "name": "InventoryReply" }, "ports": &transport_ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" },
            "warehouse_status": { "kind": "query", "input": { "kind": "text" }, "output": { "kind": "named", "name": "WarehouseReply" }, "ports": &transport_ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" },
            "lookup_missing_order": { "kind": "query", "input": { "kind": "text" }, "output": { "kind": "named", "name": "OrderDetailReply" }, "ports": &transport_ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" },
            "order_audit_trail": { "kind": "query", "input": { "kind": "named", "name": "AuditReq" }, "output": { "kind": "named", "name": "AuditReply" }, "ports": &transport_ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" },
            "submit_restock": { "kind": "mutation", "input": { "kind": "named", "name": "RestockReq" }, "output": { "kind": "named", "name": "RestockReply" }, "ports": &transport_ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" },
            "browser_workspace_prefs": { "kind": "query", "input": { "kind": "text" }, "output": { "kind": "named", "name": "PrefsReply" }, "ports": &transport_ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" }
        }
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(raw_contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();
    let contracts_map = BTreeMap::from([(contract_digest.clone(), checked_contract)]);

    let impl_digest = sha256_hex(format!("orders-provider-{revision_tag}").as_bytes());
    let orders_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "orders.provider",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::TrustedHost,
        "instance_scope": "invocation",
        "implementation_digest": &impl_digest,
        "source_digest": null,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": { "kind": "bool" },
            "custody": "browser",
            "value": { "tag": "bool", "value": false }
        },
        "exports": {
            "list_orders": { "contract_digest": &contract_digest, "operation": "list_orders", "ports": make_grants("list_orders", &d_list_orders) },
            "inventory_summary": { "contract_digest": &contract_digest, "operation": "inventory_summary", "ports": make_grants("inventory_summary", &d_inventory) },
            "warehouse_status": { "contract_digest": &contract_digest, "operation": "warehouse_status", "ports": make_grants("warehouse_status", &d_warehouse) },
            "lookup_missing_order": { "contract_digest": &contract_digest, "operation": "lookup_missing_order", "ports": make_grants("lookup_missing_order", &d_missing) },
            "order_audit_trail": { "contract_digest": &contract_digest, "operation": "order_audit_trail", "ports": make_grants("order_audit_trail", &d_audit) },
            "submit_restock": { "contract_digest": &contract_digest, "operation": "submit_restock", "ports": make_grants("submit_restock", &d_restock) }
        }
    }))
    .unwrap();
    let prefs_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "prefs.browser",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::TrustedHost,
        "instance_scope": "invocation",
        "implementation_digest": &impl_digest,
        "source_digest": null,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": { "kind": "bool" },
            "custody": "browser",
            "value": { "tag": "bool", "value": false }
        },
        "exports": {
            "browser_workspace_prefs": { "contract_digest": &contract_digest, "operation": "browser_workspace_prefs", "ports": make_grants("browser_workspace_prefs", &d_prefs) }
        }
    }))
    .unwrap();

    let orders_checked =
        neutral_binding::validate(orders_manifest.clone(), &contracts_map).unwrap();
    let prefs_checked = neutral_binding::validate(prefs_manifest.clone(), &contracts_map).unwrap();
    let binding_digest = orders_checked.digest().to_owned();

    let inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest.clone(), raw_contract)]),
        bindings: BTreeMap::from([
            ("orders.provider".into(), orders_manifest),
            ("prefs.browser".into(), prefs_manifest),
        ]),
    })
    .unwrap();

    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "orders.provider": {
                "digest": &binding_digest,
                "delivery": Delivery::Runtime,
                "trust": Trust::TrustedHost,
                "exports": {
                    "list_orders": { "contract_digest": &contract_digest, "operation": "list_orders", "kind": "query", "limits": NeutralLimits::default(), "ports": make_grants("list_orders", &d_list_orders) },
                    "inventory_summary": { "contract_digest": &contract_digest, "operation": "inventory_summary", "kind": "query", "limits": NeutralLimits::default(), "ports": make_grants("inventory_summary", &d_inventory) },
                    "warehouse_status": { "contract_digest": &contract_digest, "operation": "warehouse_status", "kind": "query", "limits": NeutralLimits::default(), "ports": make_grants("warehouse_status", &d_warehouse) },
                    "lookup_missing_order": { "contract_digest": &contract_digest, "operation": "lookup_missing_order", "kind": "query", "limits": NeutralLimits::default(), "ports": make_grants("lookup_missing_order", &d_missing) },
                    "order_audit_trail": { "contract_digest": &contract_digest, "operation": "order_audit_trail", "kind": "query", "limits": NeutralLimits::default(), "ports": make_grants("order_audit_trail", &d_audit) },
                    "submit_restock": { "contract_digest": &contract_digest, "operation": "submit_restock", "kind": "mutation", "limits": NeutralLimits::default(), "ports": make_grants("submit_restock", &d_restock) }
                }
            },
            "prefs.browser": {
                "digest": prefs_checked.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::TrustedHost,
                "exports": {
                    "browser_workspace_prefs": { "contract_digest": &contract_digest, "operation": "browser_workspace_prefs", "kind": "query", "limits": NeutralLimits::default(), "ports": make_grants("browser_workspace_prefs", &d_prefs) }
                }
            }
        },
        "actors": {
            "console": {
                "list_orders": { "binding": "orders.provider", "export": "list_orders" },
                "inventory_summary": { "binding": "orders.provider", "export": "inventory_summary" },
                "warehouse_status": { "binding": "orders.provider", "export": "warehouse_status" },
                "lookup_missing_order": { "binding": "orders.provider", "export": "lookup_missing_order" },
                "order_audit_trail": { "binding": "orders.provider", "export": "order_audit_trail" },
                "submit_restock": { "binding": "orders.provider", "export": "submit_restock" },
                "browser_workspace_prefs": { "binding": "prefs.browser", "export": "browser_workspace_prefs" }
            }
        }
    }))
    .unwrap();

    let nav_routes = json!({
        "routes": {
            "Dashboard": { "path": "/" },
            "OrderDetail": { "path": "/orders/:id" }
        },
        "fallback": "Dashboard"
    });
    let policy = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "Empty": {},
            "OrderParam": { "id": "text" },
            "RouteLocation": { "route": { "option": { "record": "AppRoute" } } },
            "OrderItem": { "id": "text", "title": "text", "qty": "number" },
            "OrdersList": { "viewer": "text", "lead_id": "text", "items": { "list": { "record": "OrderItem" } } },
            "Problem": { "code": "text", "detail": "text" },
            "InventorySummary": { "warehouse_count": "number", "available_units": "number" },
            "WarehouseStatus": { "state": "text", "region": "text" },
            "OrderDetailRec": { "id": "text", "summary": "text" },
            "AuditReq": { "order_id": "text" },
            "AuditTrail": { "order_id": "text", "note": "text" },
            "RestockReq": { "order_id": "text", "delta": "number" },
            "RestockOk": { "order_id": "text", "new_qty": "number" },
            "PrefsRes": { "theme": "text", "density": "text" }
        },
        "unions": {
            "AppRoute": { "Dashboard": null, "OrderDetail": { "record": "OrderParam" } },
            "OrdersReply": { "Status200": { "record": "OrdersList" }, "DefaultResponse": { "record": "Problem" } },
            "InventoryReply": { "Status200": { "record": "InventorySummary" }, "DefaultResponse": { "record": "Problem" } },
            "WarehouseReply": { "Status200": { "record": "WarehouseStatus" }, "DefaultResponse": { "record": "Problem" } },
            "OrderDetailReply": { "Status200": { "record": "OrderDetailRec" }, "Status404": { "record": "Problem" }, "Status409": { "record": "Problem" }, "DefaultResponse": { "record": "Problem" } },
            "AuditReply": { "Status200": { "record": "AuditTrail" }, "DefaultResponse": { "record": "Problem" } },
            "RestockReply": { "Status200": { "record": "RestockOk" }, "Status409": { "record": "Problem" }, "DefaultResponse": { "record": "Problem" } },
            "PrefsReply": { "Status200": { "record": "PrefsRes" }, "DefaultResponse": { "record": "Problem" } }
        },
        "actors": {
            "console": {
                "reads": [],
                "uses": [
                    "watch_route", "push_route", "list_orders", "inventory_summary",
                    "warehouse_status", "lookup_missing_order", "order_audit_trail",
                    "submit_restock", "browser_workspace_prefs"
                ]
            }
        },
        "operations": {
            "watch_route": { "kind": "stream", "input": { "record": "Empty" }, "output": { "record": "RouteLocation" }, "binding": "watch_route" },
            "push_route": { "kind": "mutation", "input": { "record": "AppRoute" }, "output": { "record": "RouteLocation" }, "binding": "push_route" },
            "list_orders": { "kind": "query", "input": "text", "output": { "record": "OrdersReply" }, "binding": "list_orders" },
            "inventory_summary": { "kind": "query", "input": "text", "output": { "record": "InventoryReply" }, "binding": "inventory_summary" },
            "warehouse_status": { "kind": "query", "input": "text", "output": { "record": "WarehouseReply" }, "binding": "warehouse_status" },
            "lookup_missing_order": { "kind": "query", "input": "text", "output": { "record": "OrderDetailReply" }, "binding": "lookup_missing_order" },
            "order_audit_trail": { "kind": "query", "input": { "record": "AuditReq" }, "output": { "record": "AuditReply" }, "binding": "order_audit_trail" },
            "submit_restock": { "kind": "mutation", "input": { "record": "RestockReq" }, "output": { "record": "RestockReply" }, "binding": "submit_restock" },
            "browser_workspace_prefs": { "kind": "query", "input": "text", "output": { "record": "PrefsReply" }, "binding": "browser_workspace_prefs" }
        },
        "providers": {
            "watch_route": { "transport": "host", "adapter": "history_watch", "configuration": &nav_routes },
            "push_route": { "transport": "host", "adapter": "history_push", "configuration": &nav_routes },
            "list_orders": { "transport": "neutral", "configuration": { "binding": "orders.provider", "export": "list_orders" } },
            "inventory_summary": { "transport": "neutral", "configuration": { "binding": "orders.provider", "export": "inventory_summary" } },
            "warehouse_status": { "transport": "neutral", "configuration": { "binding": "orders.provider", "export": "warehouse_status" } },
            "lookup_missing_order": { "transport": "neutral", "configuration": { "binding": "orders.provider", "export": "lookup_missing_order" } },
            "order_audit_trail": { "transport": "neutral", "configuration": { "binding": "orders.provider", "export": "order_audit_trail" } },
            "submit_restock": { "transport": "neutral", "configuration": { "binding": "orders.provider", "export": "submit_restock" } },
            "browser_workspace_prefs": { "transport": "neutral", "configuration": { "binding": "prefs.browser", "export": "browser_workspace_prefs" } }
        }
    }))
    .unwrap();

    let mut wasm_bundle = compile_wasm_neutral(
        &app_source,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(ValueProfile::Complete),
            neutral_plans: checked_plans,
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Orders & Inventory neutral SSR bundle");
    let _ = (actor_wasm, broker_wasm);
    attach_validated_wasm_runtimes(&mut wasm_bundle);

    let mut ssr_bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("SsrBundle");
    ssr_bundle.assets.insert(
        "bootstrap.mjs".to_owned(),
        ServedAsset {
            bytes: bootstrap_mjs.into_bytes(),
            mime: "text/javascript; charset=utf-8".to_owned(),
        },
    );
    ssr_bundle.assets.insert(
        "host-theme.css".to_owned(),
        ServedAsset {
            bytes: host_theme_css.as_bytes().to_vec(),
            mime: "text/css; charset=utf-8".to_owned(),
        },
    );
    let prepared = PreparedBundle::from_bundle(ssr_bundle).expect("PreparedBundle");
    OrdersDeploymentCompiled {
        prepared,
        binding_digest,
        plan_digests,
    }
}

#[test]
#[ignore = "requires real Chromium and wasm32-unknown-unknown toolchain"]
fn real_chromium_ssr_orders_inventory_complete_e2e() {
    let actor_wasm = build_wasm_artifact(
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
        &["--no-default-features"],
    );
    let broker_wasm =
        build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);

    // 1. Bind a real loopback authenticated invoke API server first so `api_origin` is pinned
    //    into all revision 2 Complete-profile transport plans and strict CSP `connect-src`.
    let api_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind Orders invoke API");
    let api_port = api_listener.local_addr().unwrap().port();
    let api_origin = format!("http://127.0.0.1:{api_port}");

    const PROOF_ALPHA: &str = "secret-proof-alpha-9f8e7d6c";
    const BINDING_ALPHA: &str = "secret-binding-alpha-1a2b3c4d";
    const PROOF_BETA: &str = "secret-proof-beta-5e4d3c2b";
    const BINDING_BETA: &str = "secret-binding-beta-7f8e9a0b";

    #[derive(Clone)]
    struct SessionConfig {
        viewer: &'static str,
        proof: &'static str,
        binding: &'static str,
        deployment_id: &'static str,
        session_gen: &'static str,
        expected_deployment_id: &'static str,
        expected_session_gen: &'static str,
    }

    struct OrdersBackendState {
        hits: Mutex<BTreeMap<String, usize>>,
        missing_status_override: AtomicUsize, // 404 default; 409 / 418 for Chromium differential check
        in_flight: AtomicUsize,
        peak_in_flight: AtomicUsize,
        barrier_enabled: AtomicBool,
        barrier: Arc<AsyncBarrier>,
        slow_gate_enabled: AtomicBool,
        warehouse_in_flight: AtomicBool,
        warehouse_completed: AtomicBool,
        slow_query_gate: Arc<AsyncGate>,
        asset_seen_while_query_in_flight: AtomicBool,
        first_chunk_flushed_at: Mutex<Option<Instant>>,
        first_asset_req_at: Mutex<Option<Instant>>,
        slow_query_finished_at: Mutex<Option<Instant>>,
        wasm_hold: AtomicBool,
        wasm_cv: (Mutex<bool>, Condvar),
        last_streamed_html: Mutex<String>,
        last_report_debug: Mutex<String>,
        last_request_debug: Mutex<String>,
        captured_http_req_debugs: Mutex<Vec<String>>,
        last_report: Mutex<Option<SsrStreamReport>>,
        session: Mutex<SessionConfig>,
    }

    impl OrdersBackendState {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                hits: Mutex::new(BTreeMap::new()),
                missing_status_override: AtomicUsize::new(404),
                in_flight: AtomicUsize::new(0),
                peak_in_flight: AtomicUsize::new(0),
                barrier_enabled: AtomicBool::new(true),
                barrier: AsyncBarrier::new(2),
                slow_gate_enabled: AtomicBool::new(true),
                warehouse_in_flight: AtomicBool::new(false),
                warehouse_completed: AtomicBool::new(false),
                slow_query_gate: AsyncGate::new(),
                asset_seen_while_query_in_flight: AtomicBool::new(false),
                first_chunk_flushed_at: Mutex::new(None),
                first_asset_req_at: Mutex::new(None),
                slow_query_finished_at: Mutex::new(None),
                wasm_hold: AtomicBool::new(true),
                wasm_cv: (Mutex::new(false), Condvar::new()),
                last_streamed_html: Mutex::new(String::new()),
                last_report_debug: Mutex::new(String::new()),
                last_request_debug: Mutex::new(String::new()),
                captured_http_req_debugs: Mutex::new(Vec::new()),
                last_report: Mutex::new(None),
                session: Mutex::new(SessionConfig {
                    viewer: "Viewer-Alpha",
                    proof: PROOF_ALPHA,
                    binding: BINDING_ALPHA,
                    deployment_id: "rev-2026a",
                    session_gen: "gen-1",
                    expected_deployment_id: "rev-2026a",
                    expected_session_gen: "gen-1",
                }),
            })
        }

        fn bump_hit(&self, op: &str) {
            let mut m = self.hits.lock().unwrap();
            *m.entry(op.to_owned()).or_insert(0) += 1;
        }

        fn hit_count(&self, op: &str) -> usize {
            self.hits.lock().unwrap().get(op).copied().unwrap_or(0)
        }

        fn reset_hits(&self) {
            self.hits.lock().unwrap().clear();
        }

        fn enter_in_flight(&self) {
            let cur = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            let mut prev = self.peak_in_flight.load(Ordering::SeqCst);
            while cur > prev {
                match self.peak_in_flight.compare_exchange_weak(
                    prev,
                    cur,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => break,
                    Err(actual) => prev = actual,
                }
            }
        }

        fn leave_in_flight(&self) {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
        }

        fn release_wasm(&self) {
            self.wasm_hold.store(false, Ordering::SeqCst);
            let (lock, cv) = &self.wasm_cv;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }

        fn invoke_envelope(
            &self,
            op: &str,
            proof: Option<&str>,
            binding: Option<&str>,
            req_body: &[u8],
        ) -> (u16, String) {
            let viewer_opt = match (proof, binding) {
                (Some(PROOF_ALPHA), Some(BINDING_ALPHA)) => Some("Viewer-Alpha"),
                (Some(PROOF_BETA), Some(BINDING_BETA)) => Some("Viewer-Beta"),
                _ => None,
            };
            let Some(viewer) = viewer_opt else {
                return (
                    500,
                    json!({
                        "kind": "response",
                        "response": {
                            "status": 500,
                            "headers": [["content-type", "application/json"]],
                            "body": json!({ "code": "unauthenticated", "detail": "missing credentials" }).to_string()
                        }
                    })
                    .to_string(),
                );
            };
            self.bump_hit(op);
            let parsed: Value = serde_json::from_slice(req_body).unwrap_or_else(|_| json!({}));
            assert_eq!(
                parsed.get("schema_version").and_then(Value::as_u64),
                Some(1),
                "expected provider request envelope schema_version=1 for {op}, got: {parsed}"
            );

            let (logical_status, inner_body) = match op {
                "list_orders" => {
                    let (lead_id, title) = if viewer == "Viewer-Alpha" {
                        ("ord-42", "Alpha Turbines")
                    } else {
                        ("ord-88", "Beta Relays")
                    };
                    (
                        200u16,
                        json!({
                            "viewer": viewer,
                            "lead_id": lead_id,
                            "items": [
                                { "id": lead_id, "title": title, "qty": 12 }
                            ]
                        })
                        .to_string(),
                    )
                }
                "inventory_summary" => (
                    200u16,
                    json!({ "warehouse_count": 3, "available_units": 420 }).to_string(),
                ),
                "warehouse_status" => (
                    200u16,
                    json!({ "state": "OPERATIONAL", "region": "us-central" }).to_string(),
                ),
                "lookup_missing_order" => {
                    let st = self.missing_status_override.load(Ordering::SeqCst) as u16;
                    match st {
                        404 => (
                            404u16,
                            json!({ "code": "order_not_found", "detail": "ord-missing" })
                                .to_string(),
                        ),
                        409 => (
                            409u16,
                            json!({ "code": "order_locked", "detail": "ord-missing" }).to_string(),
                        ),
                        _ => (
                            418u16,
                            json!({ "code": "fallback_upstream", "detail": "ord-missing" })
                                .to_string(),
                        ),
                    }
                }
                "order_audit_trail" => {
                    let order_id = parsed["body"]["order_id"]
                        .as_str()
                        .unwrap_or("unknown")
                        .to_owned();
                    (
                        200u16,
                        json!({ "order_id": order_id, "note": format!("verified-for-{viewer}") })
                            .to_string(),
                    )
                }
                "submit_restock" => {
                    let order_id = parsed["body"]["order_id"]
                        .as_str()
                        .unwrap_or("ord-42")
                        .to_owned();
                    let delta = parsed["body"]["delta"].as_u64().unwrap_or(0);
                    (
                        200u16,
                        json!({ "order_id": order_id, "new_qty": 12 + delta }).to_string(),
                    )
                }
                "browser_workspace_prefs" => (
                    200u16,
                    json!({
                        "theme": if viewer == "Viewer-Alpha" { "slate" } else { "amber" },
                        "density": "compact"
                    })
                    .to_string(),
                ),
                other => (
                    500u16,
                    json!({ "code": "unknown_op", "detail": other }).to_string(),
                ),
            };

            let envelope = json!({
                "kind": "response",
                "response": {
                    "status": logical_status,
                    "headers": [["content-type", "application/json"]],
                    "body": inner_body
                }
            })
            .to_string();
            (logical_status, envelope)
        }
    }

    let state = OrdersBackendState::new();

    // Spawn the real loopback invoke API server for browser-side calls (`browser_workspace_prefs`,
    // `submit_restock`, and post-hydration `lookup_missing_order` differential refreshes).
    let api_stop = Arc::new(AtomicBool::new(false));
    let api_stop_c = Arc::clone(&api_stop);
    let state_api = Arc::clone(&state);
    thread::spawn(move || {
        for stream in api_listener.incoming() {
            if api_stop_c.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = stream else { continue };
            let st = Arc::clone(&state_api);
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut buf = [0u8; 2048];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                let head_end = head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let head_str = String::from_utf8_lossy(&head[..head_end]);
                let mut first = head_str
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace();
                let method = first.next().unwrap_or_default().to_owned();
                let target = first.next().unwrap_or_default().to_owned();
                let (path, _) = target.split_once('?').unwrap_or((&target, ""));

                if method == "OPTIONS" {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nAccess-Control-Allow-Headers: content-type, x-operation, x-session-proof, x-application-binding\r\nAccess-Control-Expose-Headers: x-upstream-status, content-type\r\nConnection: close\r\n\r\n"
                    );
                    return;
                }

                let mut headers_map = BTreeMap::new();
                for line in head_str.lines().skip(1) {
                    if let Some((k, v)) = line.split_once(':') {
                        headers_map.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                    }
                }
                let content_len: usize = headers_map
                    .get("content-length")
                    .and_then(|v| v.parse().ok())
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

                if method == "POST" && path == "/api/invoke" {
                    let op = headers_map
                        .get("x-operation")
                        .map(String::as_str)
                        .unwrap_or("");
                    let proof = headers_map.get("x-session-proof").map(String::as_str);
                    let binding = headers_map.get("x-application-binding").map(String::as_str);
                    let (upstream_status, body) = st.invoke_envelope(op, proof, binding, &req_body);
                    let body_bytes = body.into_bytes();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Upstream-Status: {upstream_status}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: x-upstream-status, content-type\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body_bytes.len()
                    );
                    let _ = stream.write_all(&body_bytes);
                } else {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                }
            });
        }
    });

    // External strict-CSP bootstrap module (ZERO inline JS, ZERO credentials in HTML/DOM/manifest!)
    let bootstrap_mjs = r#"import { mount } from './dom-shell.mjs';

const hostFetch = globalThis.fetch.bind(globalThis);
globalThis.__BROWSER_CAP_INVOKES__ = {};

function makeEnvelopeProvider(bindingName) {
  return {
    kind: 'js',
    create(ctx) {
      return {
        async invoke(arg) {
          globalThis.__BROWSER_CAP_INVOKES__[ctx.operation] =
            (globalThis.__BROWSER_CAP_INVOKES__[ctx.operation] || 0) + 1;
          const reqEnvelope = {
            schema_version: 1,
            method: ctx.operation === 'submit_restock' ? 'POST' : 'GET',
            path: `/v1/${ctx.operation}`,
            query: [],
            headers: [['accept', 'application/json']],
            body: arg,
          };
          const resp = await ctx.transport.fetch('/api/invoke', {
            method: 'POST',
            headers: {
              'content-type': 'application/json',
              'x-operation': ctx.operation,
            },
            body: JSON.stringify(reqEnvelope),
          });
          const env = await resp.json();
          if (!env || env.kind !== 'response' || !env.response) {
            throw new Error(`bad envelope from ${bindingName}`);
          }
          const innerStatus = Number(env.response.status);
          const innerVal = JSON.parse(env.response.body);
          let variant = 'DefaultResponse';
          if (innerStatus === 200) variant = 'Status200';
          else if (innerStatus === 404) variant = 'Status404';
          else if (innerStatus === 409) variant = 'Status409';
          return { tag: variant, value: innerVal };
        },
      };
    },
  };
}

const root = document.getElementById('app');
try {
  const handle = await mount(root, {
    config: './manifest.json',
    disableAmbientFetch: true,
    async getCredentials() {
      const resp = await hostFetch('/host/credentials', { cache: 'no-store' });
      if (!resp.ok) throw new Error('credential fetch failed');
      return await resp.json();
    },
    async validateContext(info) {
      const resp = await hostFetch('/host/session-context', { cache: 'no-store' });
      if (!resp.ok) return false;
      const expected = await resp.json();
      return (
        info.htmlDataset.deploymentId === expected.deploymentId &&
        info.htmlDataset.sessionGeneration === expected.sessionGeneration
      );
    },
    capabilities: {
      'orders.provider': makeEnvelopeProvider('orders.provider'),
      'prefs.browser': makeEnvelopeProvider('prefs.browser'),
    },
  });
  document.documentElement.dataset.ready = 'true';
  globalThis.__WODGET_WASM__ = handle;
} catch (err) {
  globalThis.__BOOT_ERROR__ = {
    code: err && err.code ? err.code : 'BOOT_ERR',
    message: String((err && err.message) || err),
  };
  document.documentElement.dataset.staleRejected = 'true';
}
"#;
    let host_theme_css = ":root { --orders-host-theme: applied; } body { background: #fafafa; }\n";

    // 2. Compile TWO simultaneous immutable deployments (`rev-2026a` and `rev-2026b`) via the REAL
    //    `compile_wasm_neutral` compiler pipeline!
    let deploy_a = compile_orders_inventory_deployment(
        "rev-2026a",
        &api_origin,
        &actor_wasm,
        &broker_wasm,
        bootstrap_mjs.to_owned(),
        host_theme_css,
    );
    let deploy_b = compile_orders_inventory_deployment(
        "rev-2026b",
        &api_origin,
        &actor_wasm,
        &broker_wasm,
        bootstrap_mjs.to_owned(),
        host_theme_css,
    );
    assert_ne!(
        deploy_a.prepared.deployment_digest(),
        deploy_b.prepared.deployment_digest(),
        "distinct immutable deployments must produce distinct deployment digests"
    );

    // Build contract-keyed native Rust async SSR provider (`orders.provider` ONLY; `prefs.browser`
    // is deliberately unregistered so SSR defers it cleanly!).
    struct OrdersAsyncTrusted {
        state: Arc<OrdersBackendState>,
    }

    impl AsyncSsrTrustedCapability for OrdersAsyncTrusted {
        fn invoke_async(
            &self,
            ctx: AsyncSsrTrustedContext,
        ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
            let st = Arc::clone(&self.state);
            Box::pin(async move {
                let op = ctx.operation.clone();
                st.enter_in_flight();

                if st.barrier_enabled.load(Ordering::SeqCst)
                    && (op == "list_orders" || op == "inventory_summary")
                {
                    st.barrier.arrive_and_wait().await;
                }
                if op == "warehouse_status" && st.slow_gate_enabled.load(Ordering::SeqCst) {
                    st.warehouse_in_flight.store(true, Ordering::SeqCst);
                    st.slow_query_gate.wait().await;
                }

                let arg_val: Value = serde_json::from_str(&ctx.arg_json).unwrap_or(Value::Null);
                let req_envelope = json!({
                    "schema_version": 1,
                    "method": "GET",
                    "path": format!("/v1/{op}"),
                    "query": [],
                    "headers": [["accept", "application/json"]],
                    "body": arg_val
                })
                .to_string()
                .into_bytes();

                let mut fetch_req = SsrMediatedFetchRequest::post_json("/api/invoke", req_envelope);
                fetch_req
                    .headers
                    .push(("x-operation".to_owned(), op.clone()));
                let resp = match ctx.fetcher.fetch_async(fetch_req).await {
                    Ok(r) => r,
                    Err(e) => {
                        st.leave_in_flight();
                        return SsrQueryOutcome::Error {
                            code: e.code().to_owned(),
                            message: e.to_string(),
                        };
                    }
                };
                if op == "warehouse_status" {
                    st.warehouse_completed.store(true, Ordering::SeqCst);
                    *st.slow_query_finished_at.lock().unwrap() = Some(Instant::now());
                }
                st.leave_in_flight();

                let env: Value = match serde_json::from_slice(&resp.body) {
                    Ok(v) => v,
                    Err(_) => {
                        return SsrQueryOutcome::Error {
                            code: "protocol".to_owned(),
                            message: "bad response envelope JSON".to_owned(),
                        };
                    }
                };
                let inner_status = env["response"]["status"].as_u64().unwrap_or(500);
                let inner_body: Value = env["response"]["body"]
                    .as_str()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(Value::Null);
                let variant = match inner_status {
                    200 => "Status200",
                    404 => "Status404",
                    409 => "Status409",
                    _ => "DefaultResponse",
                };
                SsrQueryOutcome::OkJson(json!({ "tag": variant, "value": inner_body }).to_string())
            })
        }
    }

    let make_async_caps = |dep: &OrdersDeploymentCompiled, st: Arc<OrdersBackendState>| {
        let cap: Arc<dyn AsyncSsrTrustedCapability> = Arc::new(OrdersAsyncTrusted { state: st });
        let mut reg = AsyncSsrCapabilityRegistry::new();
        for op in [
            "list_orders",
            "inventory_summary",
            "warehouse_status",
            "lookup_missing_order",
            "order_audit_trail",
        ] {
            let key = TrustedContractKey::new("orders.provider", op, &dep.binding_digest)
                .with_plan_digest(&dep.plan_digests[op]);
            reg = reg.register_trusted_contract_key(key, Arc::clone(&cap));
        }
        Arc::new(reg)
    };
    let caps_a = make_async_caps(&deploy_a, Arc::clone(&state));
    let caps_b = make_async_caps(&deploy_b, Arc::clone(&state));

    // Async SSR transport executing mediated invoke requests in-process while verifying injected credentials!
    struct OrdersAsyncTransport {
        state: Arc<OrdersBackendState>,
    }
    impl AsyncSsrTransport for OrdersAsyncTransport {
        fn execute_http_async<'a>(
            &'a self,
            req: SsrHttpRequest,
            cancel: SsrCancellationToken,
        ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
            Box::pin(async move {
                if cancel.is_cancelled() {
                    return SsrHttpOutcome::Error {
                        code: "cancelled".to_owned(),
                        message: "cancelled".to_owned(),
                    };
                }
                assert_eq!(req.method, "POST");
                assert_eq!(req.path, "/api/invoke");
                let op = req
                    .headers
                    .get("x-operation")
                    .map(String::as_str)
                    .unwrap_or("");
                let proof = req.headers.get("x-session-proof").map(String::as_str);
                let binding = req.headers.get("x-application-binding").map(String::as_str);
                assert!(
                    proof.is_some() && binding.is_some(),
                    "SSR transport must receive host-injected credential headers for {op}"
                );
                self.state
                    .captured_http_req_debugs
                    .lock()
                    .unwrap()
                    .push(format!("{req:?}"));
                let (upstream_status, body) = self.state.invoke_envelope(
                    op,
                    proof,
                    binding,
                    req.body.as_deref().unwrap_or(&[]),
                );
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: vec![
                        ("content-type".to_owned(), "application/json".to_owned()),
                        ("x-upstream-status".to_owned(), upstream_status.to_string()),
                    ],
                    body: body.into_bytes(),
                })
            })
        }
    }
    let async_transport = Arc::new(OrdersAsyncTransport {
        state: Arc::clone(&state),
    });

    // 3. Assertion 13 (Cancellation releases rendering resources & concurrency permits):
    {
        let limiter = SsrConcurrencyLimiter::new(2);
        let cancel = SsrCancellationToken::new();
        let entered = Arc::new(AtomicBool::new(false));

        struct HangingTransport {
            entered: Arc<AtomicBool>,
        }
        impl AsyncSsrTransport for HangingTransport {
            fn execute_http_async<'a>(
                &'a self,
                _req: SsrHttpRequest,
                cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
                self.entered.store(true, Ordering::SeqCst);
                Box::pin(async move {
                    cancel.cancelled().await;
                    SsrHttpOutcome::Error {
                        code: "cancelled".to_owned(),
                        message: "cancelled by token".to_owned(),
                    }
                })
            }
        }
        let prep_c = deploy_a.prepared.clone();
        let caps_c = make_async_caps(&deploy_a, OrdersBackendState::new());
        let lim_c = Arc::clone(&limiter);
        let tok_c = cancel.clone();
        let ent_c = Arc::clone(&entered);
        let cred_provider = Arc::new(SyncCredentialProviderAdapter::new(Arc::new(
            ClosureCredentialProvider::new(|_| {
                Ok(SsrCredentialMap::new()
                    .with_header("x-session-proof", PROOF_ALPHA)
                    .with_header("x-application-binding", BINDING_ALPHA))
            }),
        )));
        let handle = thread::spawn(move || {
            let mut out = VecAsyncOutput::new();
            let req = AsyncSsrRequest::new("/applications/orders/app/", "")
                .with_deadline_ms(10_000)
                .with_application_base("/applications/orders/app/")
                .with_asset_base("/applications/orders/deployments/rev-2026a/files/")
                .with_async_capabilities(caps_c)
                .with_async_credential_provider(cred_provider)
                .with_global_limiter(lim_c)
                .with_cancellation(tok_c);
            block_on_std(stream_page_prepared_async(
                &prep_c,
                &req,
                Arc::new(HangingTransport { entered: ent_c }),
                &mut out,
            ))
            .expect("cancelled stream_page_prepared_async")
        });

        let wait_start = Instant::now();
        while (!entered.load(Ordering::SeqCst) || limiter.in_use() == 0)
            && wait_start.elapsed() < Duration::from_secs(5)
        {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(entered.load(Ordering::SeqCst), "query did not enter");
        assert!(
            limiter.in_use() >= 1,
            "limiter permit must be held in-flight"
        );
        cancel.cancel();
        let cancel_rep = handle.join().expect("join cancelled render");
        assert!(
            cancel_rep.queries_cancelled >= 1,
            "expected cancelled queries >= 1, got {cancel_rep:?}"
        );
        assert_eq!(
            limiter.in_use(),
            0,
            "cancellation must release all concurrency permits"
        );
    }

    // 4. Spawn host HTTP server serving BOTH immutable deployments simultaneously:
    //    - `/applications/orders/app/*` -> `rev-2026a` (`asset_base = /applications/orders/deployments/rev-2026a/files/`)
    //    - `/applications/orders-b/app/*` -> `rev-2026b` (`asset_base = /applications/orders/deployments/rev-2026b/files/`)
    //    - Unknown asset under either `/files/*` -> 404 Not Found (NEVER HTML fallback!)
    //    - `/host/credentials` & `/host/session-context` -> host-owned session endpoints (zero secrets in HTML!)
    let host_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind host SSR server");
    let host_port = host_listener.local_addr().unwrap().port();
    let host_stop = Arc::new(AtomicBool::new(false));
    let host_stop_c = Arc::clone(&host_stop);
    let prep_a_srv = deploy_a.prepared.clone();
    let prep_b_srv = deploy_b.prepared.clone();
    let caps_a_srv = Arc::clone(&caps_a);
    let caps_b_srv = Arc::clone(&caps_b);
    let transport_srv = Arc::clone(&async_transport);
    let state_srv = Arc::clone(&state);

    thread::spawn(move || {
        for stream in host_listener.incoming() {
            if host_stop_c.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = stream else { continue };
            let prep_a = prep_a_srv.clone();
            let prep_b = prep_b_srv.clone();
            let caps_a = Arc::clone(&caps_a_srv);
            let caps_b = Arc::clone(&caps_b_srv);
            let transport = Arc::clone(&transport_srv);
            let st = Arc::clone(&state_srv);
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
                let mut head = Vec::new();
                let mut buf = [0u8; 2048];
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

                if path == "/host/credentials" {
                    let sess = st.session.lock().unwrap().clone();
                    let body = json!({
                        "x-session-proof": sess.proof,
                        "x-application-binding": sess.binding
                    })
                    .to_string()
                    .into_bytes();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                    return;
                }
                if path == "/host/session-context" {
                    let sess = st.session.lock().unwrap().clone();
                    let body = json!({
                        "deploymentId": sess.expected_deployment_id,
                        "sessionGeneration": sess.expected_session_gen
                    })
                    .to_string()
                    .into_bytes();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                    return;
                }

                // Asset serving under immutable deployment bases (strict 404 on unknown asset, NEVER HTML fallback!)
                let asset_match = if let Some(rel) =
                    path.strip_prefix("/applications/orders/deployments/rev-2026a/files/")
                {
                    Some((rel, prep_a.bundle(), true))
                } else {
                    path.strip_prefix("/applications/orders/deployments/rev-2026b/files/")
                        .map(|rel| (rel, prep_b.bundle(), false))
                };
                if let Some((rel, bundle, is_deploy_a)) = asset_match {
                    let is_real_asset = rel == "app.css"
                        || rel == "host-theme.css"
                        || rel == "stream-swap.mjs"
                        || rel == "dom-shell.mjs"
                        || rel == "bootstrap.mjs";
                    if is_deploy_a && is_real_asset && st.slow_gate_enabled.load(Ordering::SeqCst) {
                        {
                            let mut ts = st.first_asset_req_at.lock().unwrap();
                            if ts.is_none() {
                                *ts = Some(Instant::now());
                            }
                        }
                        // Wait briefly so warehouse_status enters in-flight, verify it is still
                        // running while Chromium is already downloading Chunk-1 assets, then release!
                        let wait_in = Instant::now();
                        while !st.warehouse_in_flight.load(Ordering::SeqCst)
                            && wait_in.elapsed() < Duration::from_millis(500)
                        {
                            thread::sleep(Duration::from_millis(2));
                        }
                        if st.warehouse_in_flight.load(Ordering::SeqCst)
                            && !st.warehouse_completed.load(Ordering::SeqCst)
                        {
                            st.asset_seen_while_query_in_flight
                                .store(true, Ordering::SeqCst);
                        }
                        st.slow_query_gate.release();
                    }

                    // Assertion 5: hold `actor_wasm_runtime.wasm` behind gate until CDP verifies
                    // streamed query results are ALREADY visible in the DOM before WASM finishes!
                    if is_deploy_a
                        && rel == "actor_wasm_runtime.wasm"
                        && st.wasm_hold.load(Ordering::SeqCst)
                    {
                        let (lock, cv) = &st.wasm_cv;
                        let mut released = lock.lock().unwrap();
                        let start = Instant::now();
                        while !*released
                            && st.wasm_hold.load(Ordering::SeqCst)
                            && start.elapsed() < Duration::from_secs(10)
                        {
                            let (g, _) = cv
                                .wait_timeout(released, Duration::from_millis(100))
                                .unwrap();
                            released = g;
                        }
                    }

                    let served: Option<(&str, Vec<u8>)> = if let Some(a) = bundle.assets.get(rel) {
                        Some((a.mime.as_str(), a.bytes.clone()))
                    } else if rel == "dom-shell.mjs" {
                        Some((
                            "text/javascript; charset=utf-8",
                            bundle.dom_shell_mjs.as_bytes().to_vec(),
                        ))
                    } else if rel == "stream-swap.mjs" {
                        bundle
                            .stream_swap_mjs
                            .as_ref()
                            .map(|s| ("text/javascript; charset=utf-8", s.as_bytes().to_vec()))
                    } else if rel == "app.css" {
                        Some((
                            "text/css; charset=utf-8",
                            bundle.app_css.as_bytes().to_vec(),
                        ))
                    } else if rel == "app.wir" {
                        bundle
                            .wir_bytes
                            .as_ref()
                            .map(|w| ("application/octet-stream", w.clone()))
                    } else if rel == "manifest.json" {
                        Some((
                            "application/json; charset=utf-8",
                            bundle.manifest_json.as_bytes().to_vec(),
                        ))
                    } else {
                        bundle
                            .wasm_files
                            .get(rel)
                            .map(|w| ("application/wasm", w.clone()))
                    };

                    if let Some((mime, body)) = served {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: public, max-age=31536000, immutable\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                            body.len(),
                            bundle.csp
                        );
                        let _ = stream.write_all(&body);
                    } else {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 9\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nNot found"
                        );
                    }
                    return;
                }

                // Document routes for Deployment A (`/applications/orders/app/...`) and Deployment B (`/applications/orders-b/app/...`)
                let doc_route = if path.starts_with("/applications/orders/app") {
                    Some((
                        &prep_a,
                        Arc::clone(&caps_a),
                        "/applications/orders/app/",
                        "/applications/orders/deployments/rev-2026a/files/",
                        true,
                    ))
                } else if path.starts_with("/applications/orders-b/app") {
                    Some((
                        &prep_b,
                        Arc::clone(&caps_b),
                        "/applications/orders-b/app/",
                        "/applications/orders/deployments/rev-2026b/files/",
                        false,
                    ))
                } else {
                    None
                };

                if let Some((prepared, caps, app_base, asset_base, is_primary)) = doc_route {
                    let sess = st.session.lock().unwrap().clone();
                    let proof = sess.proof;
                    let binding = sess.binding;
                    let cred_provider = Arc::new(SyncCredentialProviderAdapter::new(Arc::new(
                        ClosureCredentialProvider::new(move |_| {
                            Ok(SsrCredentialMap::new()
                                .with_header("x-session-proof", proof)
                                .with_header("x-application-binding", binding))
                        }),
                    )));
                    let dep_id = if is_primary {
                        sess.deployment_id
                    } else {
                        "rev-2026b"
                    };
                    let host_ctx = SsrHostContext::new()
                        .with_html_data_attr("data-deployment-id", dep_id)
                        .with_html_data_attr("data-session-generation", sess.session_gen);
                    let page_opts = SsrPageOptions::new()
                        .with_autostart(false)
                        .with_bootstrap_module("bootstrap.mjs")
                        .with_stylesheet("host-theme.css")
                        .with_application_base(app_base)
                        .with_asset_base(asset_base);
                    let req = AsyncSsrRequest::new(path, query)
                        .with_deadline_ms(8_000)
                        .with_page_options(page_opts)
                        .with_host(host_ctx)
                        .with_async_capabilities(caps)
                        .with_credential_mode(AsyncSsrCredentialMode::HttpHeaders(cred_provider))
                        .with_max_concurrency(8);

                    let req_debug = format!("{req:?}");
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nTransfer-Encoding: chunked\r\nCache-Control: private, no-store\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                        prepared.csp()
                    );
                    let _ = stream.flush();

                    let st_flush = Arc::clone(&st);
                    let mut out = ChunkedTcpAsyncOutput::new(
                        stream,
                        Some(Box::new(move |ts| {
                            if is_primary {
                                *st_flush.first_chunk_flushed_at.lock().unwrap() = Some(ts);
                            }
                        })),
                    );
                    let rep = block_on_std(stream_page_prepared_async(
                        prepared, &req, transport, &mut out,
                    ))
                    .expect("stream_page_prepared_async");
                    let (raw_html, _times) = out.finish().expect("finish chunked TCP stream");
                    if is_primary {
                        *st.last_streamed_html.lock().unwrap() =
                            String::from_utf8_lossy(&raw_html).into_owned();
                        *st.last_report_debug.lock().unwrap() = format!("{rep:?}");
                        *st.last_request_debug.lock().unwrap() = req_debug;
                        *st.last_report.lock().unwrap() = Some(rep);
                    }
                    return;
                }

                let _ = write!(
                    stream,
                    "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot found"
                );
            });
        }
    });

    // Verify 404 isolation on unknown asset path under `asset_base` (NO HTML fallback!)
    {
        let mut s = TcpStream::connect(("127.0.0.1", host_port)).unwrap();
        let _ = write!(
            s,
            "GET /applications/orders/deployments/rev-2026a/files/unknown-asset.js HTTP/1.1\r\nHost: 127.0.0.1:{host_port}\r\nConnection: close\r\n\r\n"
        );
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        assert!(
            resp.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "missing asset under asset_base must return 404: {resp}"
        );
        assert!(
            !resp.contains("<!doctype html>") && !resp.contains("<!DOCTYPE html>"),
            "missing asset must NEVER fall back to document HTML"
        );
    }

    // 5. Launch real headless Chromium and verify ALL 15 assertions + deep links + dual deployments + differential check!
    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("orders-e2e");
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

        // ---- Phase A: Deep link `/applications/orders/app/orders/ord-42` with WASM gate held ----
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{host_port}/applications/orders/app/orders/ord-42") }),
        )?;

        // Assertions 4 & 5: Wait for progressive streamed query data (including dependent audit
        // trail and indeterminate Status404) to appear in the live DOM BEFORE WASM finishes downloading!
        wait_until(
            &mut cdp,
            "document.querySelector('.route-title')?.textContent === 'Order Detail: ord-42' \
             && document.querySelectorAll('.order-item').length === 1 \
             && document.querySelector('.inventory-ok')?.textContent === 'Warehouses:3:Units:420' \
             && document.querySelector('.warehouse-ok')?.textContent === 'OPERATIONAL:us-central' \
             && document.querySelector('.missing-status-404')?.textContent === 'MISSING_404:order_not_found:ord-missing' \
             && document.querySelector('.audit-ok')?.textContent === 'ord-42:verified-for-Viewer-Alpha'",
            "streamed Orders & Inventory query results did not render progressively before WASM download",
        )?;

        // Assertion 5 check: app MUST NOT be hydrated yet because `actor_wasm_runtime.wasm` is still held!
        assert!(
            state.wasm_hold.load(Ordering::SeqCst),
            "WASM download gate must still be held when streamed DOM is already visible"
        );
        let pre_wasm_ready = cdp.eval_json("document.documentElement.dataset.ready || null")?;
        assert_eq!(
            pre_wasm_ready,
            Value::Null,
            "data-ready must not be set before WASM download finishes"
        );

        // Assertions 1, 2, 3: Causal proof of Chunk 1 flush < slowest query, asset download during
        // in-flight queries, and >= 2 simultaneously in-flight backend queries!
        let chunk1_at = state
            .first_chunk_flushed_at
            .lock()
            .unwrap()
            .expect("Chunk 1 flush timestamp");
        let asset_at = state
            .first_asset_req_at
            .lock()
            .unwrap()
            .expect("first asset request timestamp");
        let slow_done_at = state
            .slow_query_finished_at
            .lock()
            .unwrap()
            .expect("slow query completion timestamp");
        assert!(
            chunk1_at < slow_done_at,
            "Assertion 1 failed: Chunk 1 must flush BEFORE slowest query completes"
        );
        assert!(
            state
                .asset_seen_while_query_in_flight
                .load(Ordering::SeqCst)
                && asset_at < slow_done_at,
            "Assertion 2 failed: browser must start downloading assets WHILE backend queries are still running"
        );
        assert!(
            state.peak_in_flight.load(Ordering::SeqCst) >= 2,
            "Assertion 3 failed: peak in-flight queries must be >= 2, got {}",
            state.peak_in_flight.load(Ordering::SeqCst)
        );
        let rep_wait = Instant::now();
        let rep_a = loop {
            if let Some(rep) = state.last_report.lock().unwrap().clone() {
                break rep;
            }
            assert!(
                rep_wait.elapsed() < Duration::from_secs(5),
                "SSR report for primary render did not arrive within 5s"
            );
            thread::sleep(Duration::from_millis(5));
        };
        assert!(
            rep_a.max_observed_concurrency >= 2,
            "Assertion 3 failed: report.max_observed_concurrency must be >= 2: {rep_a:?}"
        );
        assert!(
            rep_a.chunks_streamed >= 2,
            "Assertion 4 failed: report.chunks_streamed must be >= 2 for progressive streaming: {rep_a:?}"
        );
        assert!(
            rep_a.update_chunks >= 2,
            "Assertion 4 failed: report.update_chunks must be >= 2 for multi-chunk progressive streaming: {rep_a:?}"
        );
        assert_eq!(
            rep_a.queries_completed, 5,
            "expected 4 initial + 1 dependent SSR queries completed: {rep_a:?}"
        );
        assert_eq!(
            rep_a.queries_deferred, 1,
            "Assertion 15 failed: unregistered browser-only prefs.browser must defer cleanly: {rep_a:?}"
        );

        // Now release WASM download gate -> browser completes mount, hydrates in place, preserves DOM,
        // and runs deferred `browser_workspace_prefs` via authenticated browser JS provider!
        state.release_wasm();

        // Assertions 6, 8, 9: wait for hydration + deferred browser-only preferences + host stylesheet!
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelector('.prefs-ok')?.textContent === 'slate:compact'",
            "hydration or deferred authenticated browser_workspace_prefs did not complete",
        )?;
        thread::sleep(Duration::from_millis(150));

        let hydrated = cdp.eval_json(
            "({ \
                heading: document.querySelector('.deploy-heading')?.textContent, \
                route: document.querySelector('.route-title')?.textContent, \
                viewer: document.querySelector('.viewer-label')?.textContent, \
                order: document.querySelector('.order-item')?.textContent, \
                inventory: document.querySelector('.inventory-ok')?.textContent, \
                warehouse: document.querySelector('.warehouse-ok')?.textContent, \
                missing: document.querySelector('.missing-status-404')?.textContent, \
                audit: document.querySelector('.audit-ok')?.textContent, \
                prefs: document.querySelector('.prefs-ok')?.textContent, \
                hostTheme: getComputedStyle(document.documentElement).getPropertyValue('--orders-host-theme').trim(), \
                browserInvokes: globalThis.__BROWSER_CAP_INVOKES__, \
                stats: globalThis.__WODGET_WASM__.getStats(), \
                inlineExecScripts: Array.from(document.querySelectorAll('script')).filter((s) => s.type !== 'application/json' && (!s.src || (s.textContent || '').trim().length > 0)).length \
            })",
        )?;
        assert_eq!(hydrated["stats"]["hydrated"], json!(true), "{hydrated}");
        assert_eq!(
            hydrated["stats"]["hydrationFallback"],
            json!(false),
            "{hydrated}"
        );
        assert_eq!(hydrated["inlineExecScripts"], json!(0), "{hydrated}");
        assert_eq!(hydrated["hostTheme"], json!("applied"), "{hydrated}");
        assert_eq!(
            hydrated["heading"],
            json!("Orders & Inventory [rev-2026a]"),
            "{hydrated}"
        );
        assert_eq!(hydrated["route"], json!("Order Detail: ord-42"));
        assert_eq!(hydrated["viewer"], json!("Viewer-Alpha"));
        assert_eq!(hydrated["order"], json!("ord-42:Alpha Turbines"));
        assert_eq!(
            hydrated["missing"],
            json!("MISSING_404:order_not_found:ord-missing")
        );
        assert_eq!(hydrated["audit"], json!("ord-42:verified-for-Viewer-Alpha"));
        assert_eq!(hydrated["prefs"], json!("slate:compact"));

        // Assertion 7: ZERO duplicate backend requests for completed SSR queries!
        for op in [
            "list_orders",
            "inventory_summary",
            "warehouse_status",
            "lookup_missing_order",
            "order_audit_trail",
        ] {
            assert_eq!(
                state.hit_count(op),
                1,
                "Assertion 7 failed: SSR query {op} must have exact backend hit count == 1"
            );
            assert!(
                hydrated["browserInvokes"][op].is_null(),
                "Assertion 7 failed: SSR-replayed query {op} must not invoke browser provider"
            );
        }
        // Assertion 8: deferred browser-only capability executed once in browser with credentials!
        assert_eq!(state.hit_count("browser_workspace_prefs"), 1);
        assert_eq!(
            hydrated["browserInvokes"]["browser_workspace_prefs"],
            json!(1)
        );
        // Assertion 10 (part 1): mutation has 0 hits during SSR & hydration!
        assert_eq!(state.hit_count("submit_restock"), 0);

        // Assertion 11: ZERO credential values in HTML, DOM, manifest, replay, or Debug outputs!
        let outer_html = cdp
            .eval_json("document.documentElement.outerHTML")?
            .as_str()
            .unwrap_or("")
            .to_owned();
        let streamed_html = state.last_streamed_html.lock().unwrap().clone();
        let report_dbg = state.last_report_debug.lock().unwrap().clone();
        let request_dbg = state.last_request_debug.lock().unwrap().clone();
        let http_req_debugs = state.captured_http_req_debugs.lock().unwrap().clone();
        assert!(
            http_req_debugs.len() >= 5,
            "Assertion 11 failed: expected >= 5 captured outbound SsrHttpRequest Debug strings, got {}",
            http_req_debugs.len()
        );
        for dbg in &http_req_debugs {
            assert!(
                dbg.contains("[REDACTED]")
                    && dbg.contains("\"x-session-proof\": \"[REDACTED]\"")
                    && dbg.contains("\"x-application-binding\": \"[REDACTED]\""),
                "Assertion 11 failed: outbound SsrHttpRequest Debug must redact credential headers: {dbg}"
            );
        }
        for secret in [PROOF_ALPHA, BINDING_ALPHA, PROOF_BETA, BINDING_BETA] {
            assert!(
                !streamed_html.contains(secret),
                "Assertion 11 failed: secret leaked into streamed HTML"
            );
            assert!(
                !outer_html.contains(secret),
                "Assertion 11 failed: secret leaked into live DOM"
            );
            assert!(
                !deploy_a.prepared.bundle().manifest_json.contains(secret),
                "Assertion 11 failed: secret leaked into manifest.json"
            );
            assert!(
                !report_dbg.contains(secret),
                "Assertion 11 failed: secret leaked into SsrStreamReport Debug"
            );
            assert!(
                !request_dbg.contains(secret),
                "Assertion 11 failed: secret leaked into AsyncSsrRequest Debug"
            );
            for dbg in &http_req_debugs {
                assert!(
                    !dbg.contains(secret),
                    "Assertion 11 failed: secret leaked into outbound SsrHttpRequest Debug: {dbg}"
                );
            }
        }

        // Assertion 10 (part 2): Trigger mutation ONLY after browser interaction!
        cdp.eval_json("document.querySelector('.restock-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.restock-status')?.textContent === 'RESTOCKED:ord-42:37'",
            "Assertion 10 failed: post-hydration authenticated mutation did not complete",
        )?;
        assert_eq!(state.hit_count("submit_restock"), 1);

        // Real-Chromium Differential Parity check (Sec. 6): compare browser JS provider on
        // `Status409` & `DefaultResponse` against native Rust SSR & confined WASM v2!
        state.missing_status_override.store(409, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('.refresh-missing-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.missing-status-404')?.textContent === 'CONFLICT_409:order_locked:ord-missing'",
            "Chromium differential check for Status409 failed",
        )?;
        state.missing_status_override.store(418, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('.refresh-missing-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.missing-status-404')?.textContent === 'DEFAULT:fallback_upstream:ord-missing'",
            "Chromium differential check for DefaultResponse failed",
        )?;
        // Cross-check confined WASM v2 DeclarativeHttpCapability on the exact same envelope!
        {
            let origin_id = deploy_a.prepared.manifest().origins[&api_origin];
            let v2_plan = json!({
                "schema_version": 2,
                "ops": [{
                    "op_id": 1,
                    "operation": "lookup_missing_order",
                    "kind": "http",
                    "origin_id": origin_id,
                    "origin": &api_origin,
                    "method": "POST",
                    "credentials": 0,
                    "path_template": "/api/invoke",
                    "fixed_headers": [["content-type", "application/json"], ["x-operation", "lookup_missing_order"]],
                    "response_envelope": {
                        "kind_field": ["kind"],
                        "expected_kind": "response",
                        "status_header": "x-upstream-status",
                        "body_path": ["response", "body"],
                        "body_is_json_string": true
                    },
                    "status_variants": [
                        { "status": 200, "variant": "Status200" },
                        { "status": 404, "variant": "Status404" },
                        { "status": 409, "variant": "Status409" }
                    ],
                    "default_variant": "DefaultResponse",
                    "max_response_bytes": 0
                }]
            })
            .to_string();
            let cap = DeclarativeHttpCapability::from_plan_json(v2_plan).unwrap();
            for (st_code, expected_tag) in [
                (404u16, "Status404"),
                (409, "Status409"),
                (418, "DefaultResponse"),
            ] {
                state
                    .missing_status_override
                    .store(st_code as usize, Ordering::SeqCst);
                let (hdr_st, env) = state.invoke_envelope(
                    "lookup_missing_order",
                    Some(PROOF_ALPHA),
                    Some(BINDING_ALPHA),
                    br#"{"schema_version":1,"method":"GET","path":"/v1/lookup_missing_order","body":"ord-missing"}"#,
                );
                let mut inst = WasmCapGuard::new(cap.instantiate().unwrap());
                assert_eq!(inst.init_plan(cap.plan_json()), 0);
                assert_eq!(inst.start(1, br#""ord-missing""#), 1);
                assert_eq!(
                    inst.on_response_with_headers(
                        200,
                        &[("x-upstream-status".to_owned(), hdr_st.to_string())],
                        env.as_bytes()
                    ),
                    2
                );
                let out_val: Value = serde_json::from_slice(inst.output()).unwrap();
                assert_eq!(out_val["tag"], json!(expected_tag));
            }
        }
        state.missing_status_override.store(404, Ordering::SeqCst);

        // History navigation under stable `application_base = /applications/orders/app/`:
        cdp.eval_json("document.querySelector('.nav-order99-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.route-title')?.textContent === 'Order Detail: ord-99' && location.pathname === '/applications/orders/app/orders/ord-99'",
            "history_push navigation to /applications/orders/app/orders/ord-99 failed",
        )?;
        cdp.eval_json("document.querySelector('.nav-dashboard-btn').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.route-title')?.textContent === 'Dashboard' && location.pathname === '/applications/orders/app/'",
            "history_push navigation to /applications/orders/app/ failed",
        )?;

        // ---- Phase B: Concurrent per-request session isolation + Chromium Viewer-Beta reload (Assertion 12) ----
        state.barrier_enabled.store(false, Ordering::SeqCst);
        state.slow_gate_enabled.store(false, Ordering::SeqCst);
        {
            // Prove true overlapping concurrent isolation: spawn Session Alpha and Session Beta
            // `stream_page_prepared_async` renders simultaneously against the SAME `deploy_a.prepared`
            // bundle, synchronizing both renders in flight at a 2-party barrier inside `list_orders`!
            struct ConcurrentIsoTrusted {
                list_orders_barrier: Arc<AsyncBarrier>,
                in_flight: Arc<AtomicUsize>,
                peak_in_flight: Arc<AtomicUsize>,
            }
            impl AsyncSsrTrustedCapability for ConcurrentIsoTrusted {
                fn invoke_async(
                    &self,
                    ctx: AsyncSsrTrustedContext,
                ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
                    let barrier = Arc::clone(&self.list_orders_barrier);
                    let in_flight = Arc::clone(&self.in_flight);
                    let peak = Arc::clone(&self.peak_in_flight);
                    Box::pin(async move {
                        let op = ctx.operation.clone();
                        if op == "list_orders" {
                            let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                            let mut prev = peak.load(Ordering::SeqCst);
                            while cur > prev {
                                match peak.compare_exchange_weak(
                                    prev,
                                    cur,
                                    Ordering::SeqCst,
                                    Ordering::SeqCst,
                                ) {
                                    Ok(_) => break,
                                    Err(actual) => prev = actual,
                                }
                            }
                            barrier.arrive_and_wait().await;
                        }
                        let arg_val: Value =
                            serde_json::from_str(&ctx.arg_json).unwrap_or(Value::Null);
                        let req_envelope = json!({
                            "schema_version": 1,
                            "method": "GET",
                            "path": format!("/v1/{op}"),
                            "query": [],
                            "headers": [["accept", "application/json"]],
                            "body": arg_val
                        })
                        .to_string()
                        .into_bytes();
                        let mut fetch_req =
                            SsrMediatedFetchRequest::post_json("/api/invoke", req_envelope);
                        fetch_req
                            .headers
                            .push(("x-operation".to_owned(), op.clone()));
                        let resp = match ctx.fetcher.fetch_async(fetch_req).await {
                            Ok(r) => r,
                            Err(e) => {
                                if op == "list_orders" {
                                    in_flight.fetch_sub(1, Ordering::SeqCst);
                                }
                                return SsrQueryOutcome::Error {
                                    code: e.code().to_owned(),
                                    message: e.to_string(),
                                };
                            }
                        };
                        if op == "list_orders" {
                            in_flight.fetch_sub(1, Ordering::SeqCst);
                        }
                        let env: Value = match serde_json::from_slice(&resp.body) {
                            Ok(v) => v,
                            Err(_) => {
                                return SsrQueryOutcome::Error {
                                    code: "protocol".to_owned(),
                                    message: "bad response envelope JSON".to_owned(),
                                };
                            }
                        };
                        let inner_status = env["response"]["status"].as_u64().unwrap_or(500);
                        let inner_body: Value = env["response"]["body"]
                            .as_str()
                            .and_then(|s| serde_json::from_str(s).ok())
                            .unwrap_or(Value::Null);
                        let variant = match inner_status {
                            200 => "Status200",
                            404 => "Status404",
                            409 => "Status409",
                            _ => "DefaultResponse",
                        };
                        SsrQueryOutcome::OkJson(
                            json!({ "tag": variant, "value": inner_body }).to_string(),
                        )
                    })
                }
            }

            let iso_barrier = AsyncBarrier::new(2);
            let iso_in_flight = Arc::new(AtomicUsize::new(0));
            let iso_peak = Arc::new(AtomicUsize::new(0));
            let iso_cap: Arc<dyn AsyncSsrTrustedCapability> = Arc::new(ConcurrentIsoTrusted {
                list_orders_barrier: Arc::clone(&iso_barrier),
                in_flight: Arc::clone(&iso_in_flight),
                peak_in_flight: Arc::clone(&iso_peak),
            });
            let mut iso_reg = AsyncSsrCapabilityRegistry::new();
            for op in [
                "list_orders",
                "inventory_summary",
                "warehouse_status",
                "lookup_missing_order",
                "order_audit_trail",
            ] {
                let key = TrustedContractKey::new("orders.provider", op, &deploy_a.binding_digest)
                    .with_plan_digest(&deploy_a.plan_digests[op]);
                iso_reg = iso_reg.register_trusted_contract_key(key, Arc::clone(&iso_cap));
            }
            let iso_caps = Arc::new(iso_reg);

            let spawn_concurrent_session =
                |route_path: &'static str,
                 proof: &'static str,
                 binding: &'static str,
                 session_gen: &'static str| {
                    let prep = deploy_a.prepared.clone();
                    let caps = Arc::clone(&iso_caps);
                    let tr = Arc::clone(&async_transport);
                    thread::spawn(move || {
                        let cred = Arc::new(SyncCredentialProviderAdapter::new(Arc::new(
                            ClosureCredentialProvider::new(move |_| {
                                Ok(SsrCredentialMap::new()
                                    .with_header("x-session-proof", proof)
                                    .with_header("x-application-binding", binding))
                            }),
                        )));
                        let host_ctx = SsrHostContext::new()
                            .with_html_data_attr("data-deployment-id", "rev-2026a")
                            .with_html_data_attr("data-session-generation", session_gen);
                        let page_opts = SsrPageOptions::new()
                            .with_autostart(false)
                            .with_bootstrap_module("bootstrap.mjs")
                            .with_stylesheet("host-theme.css")
                            .with_application_base("/applications/orders/app/")
                            .with_asset_base("/applications/orders/deployments/rev-2026a/files/");
                        let req = AsyncSsrRequest::new(route_path, "")
                            .with_deadline_ms(8_000)
                            .with_page_options(page_opts)
                            .with_host(host_ctx)
                            .with_async_capabilities(caps)
                            .with_credential_mode(AsyncSsrCredentialMode::HttpHeaders(cred))
                            .with_max_concurrency(8);
                        let mut out = VecAsyncOutput::new();
                        let rep =
                            block_on_std(stream_page_prepared_async(&prep, &req, tr, &mut out))
                                .expect("concurrent session render");
                        let html = out.into_string().expect("utf8 concurrent HTML");
                        (rep, html)
                    })
                };

            let alpha_thread = spawn_concurrent_session(
                "/applications/orders/app/orders/ord-42",
                PROOF_ALPHA,
                BINDING_ALPHA,
                "gen-concurrent-alpha",
            );
            let beta_thread = spawn_concurrent_session(
                "/applications/orders/app/orders/ord-88",
                PROOF_BETA,
                BINDING_BETA,
                "gen-concurrent-beta",
            );
            let (rep_alpha, html_alpha) = alpha_thread.join().expect("join Alpha concurrent");
            let (rep_beta, html_beta) = beta_thread.join().expect("join Beta concurrent");

            assert!(
                iso_peak.load(Ordering::SeqCst) >= 2,
                "Assertion 12 failed: Alpha and Beta renders must overlap in flight simultaneously"
            );
            assert_eq!(rep_alpha.queries_completed, 5, "{rep_alpha:?}");
            assert_eq!(rep_beta.queries_completed, 5, "{rep_beta:?}");
            assert!(
                html_alpha.contains("Viewer-Alpha")
                    && html_alpha.contains("Order Detail: ord-42")
                    && html_alpha.contains("Alpha Turbines")
                    && html_alpha.contains("ord-42:verified-for-Viewer-Alpha")
                    && html_alpha.contains("gen-concurrent-alpha"),
                "Assertion 12 failed: concurrent Alpha render missing Alpha data"
            );
            assert!(
                !html_alpha.contains("Viewer-Beta")
                    && !html_alpha.contains("Beta Relays")
                    && !html_alpha.contains("ord-88")
                    && !html_alpha.contains("gen-concurrent-beta"),
                "Assertion 12 failed: concurrent Beta data leaked into Alpha render"
            );
            assert!(
                html_beta.contains("Viewer-Beta")
                    && html_beta.contains("Order Detail: ord-88")
                    && html_beta.contains("Beta Relays")
                    && html_beta.contains("ord-88:verified-for-Viewer-Beta")
                    && html_beta.contains("gen-concurrent-beta"),
                "Assertion 12 failed: concurrent Beta render missing Beta data"
            );
            assert!(
                !html_beta.contains("Viewer-Alpha")
                    && !html_beta.contains("Alpha Turbines")
                    && !html_beta.contains("ord-42")
                    && !html_beta.contains("gen-concurrent-alpha"),
                "Assertion 12 failed: concurrent Alpha data leaked into Beta render"
            );
            for secret in [PROOF_ALPHA, BINDING_ALPHA, PROOF_BETA, BINDING_BETA] {
                assert!(!html_alpha.contains(secret));
                assert!(!html_beta.contains(secret));
            }
        }

        state.reset_hits();
        {
            let mut s = state.session.lock().unwrap();
            s.viewer = "Viewer-Beta";
            s.proof = PROOF_BETA;
            s.binding = BINDING_BETA;
            s.deployment_id = "rev-2026a";
            s.session_gen = "gen-beta";
            s.expected_deployment_id = "rev-2026a";
            s.expected_session_gen = "gen-beta";
        }
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{host_port}/applications/orders/app/orders/ord-88") }),
        )?;
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelector('.prefs-ok')?.textContent === 'amber:compact'",
            "Session Beta reload on /applications/orders/app/orders/ord-88 failed",
        )?;
        let beta_state = cdp.eval_json(
            "({ \
                route: document.querySelector('.route-title')?.textContent, \
                viewer: document.querySelector('.viewer-label')?.textContent, \
                order: document.querySelector('.order-item')?.textContent, \
                audit: document.querySelector('.audit-ok')?.textContent, \
                prefs: document.querySelector('.prefs-ok')?.textContent \
            })",
        )?;
        assert_eq!(beta_state["route"], json!("Order Detail: ord-88"));
        assert_eq!(beta_state["viewer"], json!("Viewer-Beta"));
        assert_eq!(beta_state["order"], json!("ord-88:Beta Relays"));
        assert_eq!(
            beta_state["audit"],
            json!("ord-88:verified-for-Viewer-Beta")
        );
        assert_eq!(beta_state["prefs"], json!("amber:compact"));
        let beta_html = cdp.eval_json("document.documentElement.outerHTML")?;
        assert!(
            !beta_html.as_str().unwrap_or("").contains("Viewer-Alpha")
                && !beta_html.as_str().unwrap_or("").contains("Alpha Turbines"),
            "Assertion 12 failed: Session Alpha data leaked into Session Beta"
        );

        // ---- Phase C: Simultaneous second immutable deployment (`rev-2026b`) ----
        {
            let mut s = state.session.lock().unwrap();
            s.expected_deployment_id = "rev-2026b";
        }
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{host_port}/applications/orders-b/app/") }),
        )?;
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelector('.deploy-heading')?.textContent === 'Orders & Inventory [rev-2026b]'",
            "simultaneous second immutable deployment rev-2026b did not hydrate cleanly",
        )?;
        assert_eq!(
            cdp.eval_json("document.documentElement.dataset.wodgetAssetBase")?,
            json!("/applications/orders/deployments/rev-2026b/files/")
        );

        // ---- Phase D: Assertion 14 (Changed session context -> `hostEnv.validateContext` rejects stale hydration!) ----
        {
            let mut s = state.session.lock().unwrap();
            s.deployment_id = "rev-2026a";
            s.session_gen = "gen-stale-1";
            s.expected_deployment_id = "rev-2026a";
            s.expected_session_gen = "gen-fresh-2";
        }
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{host_port}/applications/orders/app/") }),
        )?;
        wait_until(
            &mut cdp,
            "document.documentElement?.dataset?.staleRejected === 'true'",
            "Assertion 14 failed: stale context was not rejected by hostEnv.validateContext",
        )?;
        let stale_check = cdp.eval_json(
            "({ \
                bootErr: globalThis.__BOOT_ERROR__, \
                hasHandle: Boolean(globalThis.__WODGET_WASM__), \
                ready: document.documentElement.dataset.ready || null, \
                remainingReplays: document.querySelectorAll('script[data-wodget-replay]').length \
            })",
        )?;
        assert_eq!(
            stale_check["bootErr"]["code"],
            json!("STALE_CONTEXT"),
            "{stale_check}"
        );
        assert_eq!(stale_check["hasHandle"], json!(false), "{stale_check}");
        assert_eq!(stale_check["ready"], Value::Null, "{stale_check}");
        assert_eq!(stale_check["remainingReplays"], json!(0), "{stale_check}");

        assert!(
            cdp.console_errors.is_empty(),
            "expected 0 uncaught JS/CSP console errors across all 15 E2E checks, got: {:?}",
            cdp.console_errors
        );
        Ok(())
    })();

    host_stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", host_port));
    api_stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", api_port));
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("Chromium Orders & Inventory Complete E2E test failed: {err}");
    }
}

// ============================================================================
// Sec. 14: Repeatable Local Streaming SSR Benchmark (CSR vs Sequential SSR vs
// Concurrent Async SSR + 20-Request Concurrent Throughput)
// ============================================================================

async fn join_all_std<T>(mut futs: Vec<Pin<Box<dyn Future<Output = T> + Send>>>) -> Vec<T> {
    let total = futs.len();
    let mut results: Vec<Option<T>> = (0..total).map(|_| None).collect();
    let mut completed = 0usize;
    std::future::poll_fn(|cx| {
        for (idx, fut) in futs.iter_mut().enumerate() {
            if results[idx].is_some() {
                continue;
            }
            if let Poll::Ready(val) = fut.as_mut().poll(cx) {
                results[idx] = Some(val);
                completed += 1;
            }
        }
        if completed == total {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    results.into_iter().map(Option::unwrap).collect()
}

fn approx_process_rss_kib() -> Option<u64> {
    #[cfg(windows)]
    {
        let pid = std::process::id();
        let output = ProcessCommand::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .ok()?;
        let line = String::from_utf8_lossy(&output.stdout);
        // CSV columns: "Image Name","PID","Session Name","Session#","Mem Usage" (e.g. "24,512 K")
        let last_col = line.trim().rsplit("\",\"").next()?;
        let digits: String = last_col.chars().filter(|c| c.is_ascii_digit()).collect();
        digits.parse::<u64>().ok()
    }
    #[cfg(not(windows))]
    {
        let statm = fs::read_to_string("/proc/self/statm").ok()?;
        let rss_pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        Some(rss_pages.saturating_mul(4))
    }
}

#[test]
#[ignore = "requires real Chromium and wasm32-unknown-unknown toolchain"]
fn real_chromium_ssr_local_benchmark() {
    const QUERY_LATENCY_MS: u64 = 60;
    const WASM_DOWNLOAD_DELAY_MS: u64 = 100;
    const ITERATIONS: usize = 3;

    let bench_source = r#"
app "Orders 4-Query Benchmark" {
  layout shell;

  record BenchReq { key: text; }
  record BenchRes { label: text; }

  capability q_orders query(BenchReq) -> BenchRes;
  capability q_inventory query(BenchReq) -> BenchRes;
  capability q_shipments query(BenchReq) -> BenchRes;
  capability q_alerts query(BenchReq) -> BenchRes;

  style {
    body { font-family: system-ui, sans-serif; margin: 0; padding: 16px; }
    .shell { max-width: 780px; margin: 0 auto; display: grid; gap: 8px; }
    .bench-card-ok { padding: 8px; border: 1px solid #bbb; border-radius: 6px; }
  }

  actor dashboard {
    uses q_orders, q_inventory, q_shipments, q_alerts;
    resource r1: BenchRes = q_orders(BenchReq { key: "orders" });
    resource r2: BenchRes = q_inventory(BenchReq { key: "inventory" });
    resource r3: BenchRes = q_shipments(BenchReq { key: "shipments" });
    resource r4: BenchRes = q_alerts(BenchReq { key: "alerts" });

    view {
      <section class="bench-grid">
        <h1>Orders Operations Dashboard</h1>
        {#if has_value(r1.data)}
          <p class="bench-card-ok">{value_or(r1.data, BenchRes { label: "" }).label}</p>
        {:else}
          <p class="bench-loading">Loading orders...</p>
        {/if}
        {#if has_value(r2.data)}
          <p class="bench-card-ok">{value_or(r2.data, BenchRes { label: "" }).label}</p>
        {:else}
          <p class="bench-loading">Loading inventory...</p>
        {/if}
        {#if has_value(r3.data)}
          <p class="bench-card-ok">{value_or(r3.data, BenchRes { label: "" }).label}</p>
        {:else}
          <p class="bench-loading">Loading shipments...</p>
        {/if}
        {#if has_value(r4.data)}
          <p class="bench-card-ok">{value_or(r4.data, BenchRes { label: "" }).label}</p>
        {:else}
          <p class="bench-loading">Loading alerts...</p>
        {/if}
      </section>
    }
  }
}
"#;
    let bench_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "BenchReq": { "key": "text" },
    "BenchRes": { "label": "text" }
  },
  "providers": {
    "orders_api": { "transport": "json", "path": "/api/bench/orders" },
    "inventory_api": { "transport": "json", "path": "/api/bench/inventory" },
    "shipments_api": { "transport": "json", "path": "/api/bench/shipments" },
    "alerts_api": { "transport": "json", "path": "/api/bench/alerts" }
  },
  "operations": {
    "q_orders": { "kind": "query", "input": { "record": "BenchReq" }, "output": { "record": "BenchRes" }, "binding": "orders_api" },
    "q_inventory": { "kind": "query", "input": { "record": "BenchReq" }, "output": { "record": "BenchRes" }, "binding": "inventory_api" },
    "q_shipments": { "kind": "query", "input": { "record": "BenchReq" }, "output": { "record": "BenchRes" }, "binding": "shipments_api" },
    "q_alerts": { "kind": "query", "input": { "record": "BenchReq" }, "output": { "record": "BenchRes" }, "binding": "alerts_api" }
  },
  "actors": {
    "dashboard": { "reads": [], "uses": ["q_orders", "q_inventory", "q_shipments", "q_alerts"] }
  }
}"#,
    )
    .expect("parse benchmark policy");

    let actor_wasm = build_wasm_artifact(
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
        &["--no-default-features"],
    );
    let broker_wasm =
        build_wasm_artifact("crates/fetch-broker-wasm", "fetch_broker_wasm.wasm", &[]);

    // Compile Mode 1 (CSR-only) and Modes 2/3 (Streaming SSR) from the EXACT same source & policy!
    let mut csr_wasm = compile_wasm(
        bench_source,
        &bench_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile CSR benchmark bundle");
    let _ = (&actor_wasm, &broker_wasm);
    attach_validated_wasm_runtimes(&mut csr_wasm);

    let mut ssr_wasm = compile_wasm(
        bench_source,
        &bench_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile SSR benchmark bundle");
    attach_validated_wasm_runtimes(&mut ssr_wasm);

    let prepared_ssr = PreparedBundle::from_wasm_bundle(&ssr_wasm).expect("PreparedBundle");
    let bundle_footprint_bytes: usize = prepared_ssr.bundle().manifest_json.len()
        + prepared_ssr.bundle().app_css.len()
        + prepared_ssr.bundle().dom_shell_mjs.len()
        + prepared_ssr
            .bundle()
            .stream_swap_mjs
            .as_deref()
            .map_or(0, str::len)
        + prepared_ssr
            .bundle()
            .wir_bytes
            .as_deref()
            .map_or(0, <[u8]>::len)
        + prepared_ssr
            .bundle()
            .wasm_files
            .values()
            .map(Vec::len)
            .sum::<usize>();

    // Shared async transport simulating 4 independent 60ms backend queries (non-blocking via async_sleep!).
    struct BenchAsyncTransport {
        latency_ms: u64,
        hits: Arc<AtomicUsize>,
    }
    impl AsyncSsrTransport for BenchAsyncTransport {
        fn execute_http_async<'a>(
            &'a self,
            _req: SsrHttpRequest,
            _cancel: SsrCancellationToken,
        ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
            Box::pin(async { SsrHttpOutcome::Defer })
        }

        fn execute_query_async<'a>(
            &'a self,
            req: SsrQueryRequest,
            cancel: SsrCancellationToken,
        ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
            let latency_ms = self.latency_ms;
            let hits = Arc::clone(&self.hits);
            Box::pin(async move {
                async_sleep(Duration::from_millis(latency_ms)).await;
                if cancel.is_cancelled() {
                    return SsrQueryOutcome::Error {
                        code: "cancelled".to_owned(),
                        message: "cancelled".to_owned(),
                    };
                }
                hits.fetch_add(1, Ordering::SeqCst);
                let label = format!("DATA:{}", req.path.trim_start_matches("/api/bench/"));
                SsrQueryOutcome::OkJson(json!({ "label": label }).to_string())
            })
        }
    }

    let query_hits = Arc::new(AtomicUsize::new(0));
    let ssr_transport = Arc::new(BenchAsyncTransport {
        latency_ms: QUERY_LATENCY_MS,
        hits: Arc::clone(&query_hits),
    });

    // Mode 1 (CSR) HTTP server with identical 60ms API latency + 100ms WASM download latency
    let csr_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind CSR bench server");
    let csr_port = csr_listener.local_addr().unwrap().port();
    let csr_stop = Arc::new(AtomicBool::new(false));
    let csr_stop_c = Arc::clone(&csr_stop);
    let csr_files = Arc::new({
        let mut m = BTreeMap::<String, (&'static str, Vec<u8>)>::new();
        m.insert(
            "/index.html".to_owned(),
            (
                "text/html; charset=utf-8",
                csr_wasm
                    .index_html
                    .as_deref()
                    .expect("CSR index.html")
                    .as_bytes()
                    .to_vec(),
            ),
        );
        m.insert(
            "/app.css".to_owned(),
            (
                "text/css; charset=utf-8",
                csr_wasm.app_css.as_bytes().to_vec(),
            ),
        );
        m.insert(
            "/dom-shell.mjs".to_owned(),
            (
                "text/javascript; charset=utf-8",
                csr_wasm.dom_shell_mjs.as_bytes().to_vec(),
            ),
        );
        m.insert(
            "/manifest.json".to_owned(),
            (
                "application/json; charset=utf-8",
                csr_wasm.manifest_json.as_bytes().to_vec(),
            ),
        );
        m.insert(
            "/app.wir".to_owned(),
            (
                "application/octet-stream",
                csr_wasm.app_wir.clone().expect("shared bench csr app.wir"),
            ),
        );
        for (name, bytes) in &csr_wasm.binary_files {
            let mime = if name.ends_with(".wasm") {
                "application/wasm"
            } else {
                "application/octet-stream"
            };
            m.insert(format!("/{name}"), (mime, bytes.clone()));
        }
        m
    });
    let csr_hits = Arc::clone(&query_hits);
    let csr_csp = Arc::new(prepared_ssr.csp().to_owned());
    thread::spawn(move || {
        for stream in csr_listener.incoming() {
            if csr_stop_c.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = stream else { continue };
            let files = Arc::clone(&csr_files);
            let hits = Arc::clone(&csr_hits);
            let csp = Arc::clone(&csr_csp);
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut buf = [0u8; 2048];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                let head_end = head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let head_str = String::from_utf8_lossy(&head[..head_end]);
                let mut first = head_str
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace();
                let method = first.next().unwrap_or_default().to_owned();
                let target = first.next().unwrap_or_default().to_owned();
                let (path, _) = target.split_once('?').unwrap_or((&target, ""));

                if method == "POST" && path.starts_with("/api/bench/") {
                    thread::sleep(Duration::from_millis(QUERY_LATENCY_MS));
                    hits.fetch_add(1, Ordering::SeqCst);
                    let label = format!("DATA:{}", path.trim_start_matches("/api/bench/"));
                    let body = json!({ "label": label }).to_string().into_bytes();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                    return;
                }

                if path == "/actor_wasm_runtime.wasm" {
                    thread::sleep(Duration::from_millis(WASM_DOWNLOAD_DELAY_MS));
                }
                let lookup = if path == "/" { "/index.html" } else { path };
                if let Some((mime, body)) = files.get(lookup) {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: {csp}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(body);
                } else {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                }
            });
        }
    });

    // Mode 2 (Sequential SSR, max_concurrency = 1) & Mode 3 (Concurrent SSR, max_concurrency = 4) server
    let ssr_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind SSR bench server");
    let ssr_port = ssr_listener.local_addr().unwrap().port();
    let ssr_stop = Arc::new(AtomicBool::new(false));
    let ssr_stop_c = Arc::clone(&ssr_stop);
    let ssr_mode_conc = Arc::new(AtomicUsize::new(1));
    let ssr_mode_conc_srv = Arc::clone(&ssr_mode_conc);
    let last_ssr_report: Arc<Mutex<Option<SsrStreamReport>>> = Arc::new(Mutex::new(None));
    let last_ssr_report_srv = Arc::clone(&last_ssr_report);
    let prep_srv = prepared_ssr.clone();
    let transport_srv = Arc::clone(&ssr_transport);
    let ssr_api_hits = Arc::clone(&query_hits);
    thread::spawn(move || {
        for stream in ssr_listener.incoming() {
            if ssr_stop_c.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = stream else { continue };
            let prep = prep_srv.clone();
            let transport = Arc::clone(&transport_srv);
            let mode_conc = Arc::clone(&ssr_mode_conc_srv);
            let rep_slot = Arc::clone(&last_ssr_report_srv);
            let hits = Arc::clone(&ssr_api_hits);
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                let mut head = Vec::new();
                let mut buf = [0u8; 2048];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                let head_end = head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let head_str = String::from_utf8_lossy(&head[..head_end]);
                let mut first = head_str
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace();
                let method = first.next().unwrap_or_default().to_owned();
                let target = first.next().unwrap_or_default().to_owned();
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));

                if method == "POST" && path.starts_with("/api/bench/") {
                    // Should NEVER be hit after SSR hydration (counts duplicates if it were!)
                    thread::sleep(Duration::from_millis(QUERY_LATENCY_MS));
                    hits.fetch_add(1, Ordering::SeqCst);
                    let label = format!("DUP:{}", path.trim_start_matches("/api/bench/"));
                    let body = json!({ "label": label }).to_string().into_bytes();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                    return;
                }

                if path == "/" {
                    let conc = mode_conc.load(Ordering::SeqCst);
                    let req = AsyncSsrRequest::new("/", query)
                        .with_deadline_ms(4_000)
                        .with_max_concurrency(conc);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nTransfer-Encoding: chunked\r\nCache-Control: private, no-store\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                        prep.csp()
                    );
                    let _ = stream.flush();
                    let mut out = ChunkedTcpAsyncOutput::new(stream, None);
                    let rep =
                        block_on_std(stream_page_prepared_async(&prep, &req, transport, &mut out))
                            .expect("stream bench SSR page");
                    let _ = out.finish();
                    *rep_slot.lock().unwrap() = Some(rep);
                    return;
                }

                if path == "/actor_wasm_runtime.wasm" {
                    thread::sleep(Duration::from_millis(WASM_DOWNLOAD_DELAY_MS));
                }
                let bundle = prep.bundle();
                let served: Option<(&str, Vec<u8>)> = if path == "/dom-shell.mjs" {
                    Some((
                        "text/javascript; charset=utf-8",
                        bundle.dom_shell_mjs.as_bytes().to_vec(),
                    ))
                } else if path == "/stream-swap.mjs" {
                    bundle
                        .stream_swap_mjs
                        .as_ref()
                        .map(|s| ("text/javascript; charset=utf-8", s.as_bytes().to_vec()))
                } else if path == "/app.css" {
                    Some((
                        "text/css; charset=utf-8",
                        bundle.app_css.as_bytes().to_vec(),
                    ))
                } else if path == "/app.wir" {
                    bundle
                        .wir_bytes
                        .as_ref()
                        .map(|w| ("application/octet-stream", w.clone()))
                } else if path == "/manifest.json" {
                    Some((
                        "application/json; charset=utf-8",
                        bundle.manifest_json.as_bytes().to_vec(),
                    ))
                } else if let Some(name) = path.strip_prefix('/') {
                    bundle
                        .wasm_files
                        .get(name)
                        .map(|w| ("application/wasm", w.clone()))
                } else {
                    None
                };
                if let Some((mime, body)) = served {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                        body.len(),
                        bundle.csp
                    );
                    let _ = stream.write_all(&body);
                } else {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                }
            });
        }
    });

    // Launch real headless Chromium and measure all 3 modes across ITERATIONS runs!
    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("local-bench");
    let profile_dir = work_dir.join("profile");
    fs::create_dir_all(&profile_dir).unwrap();
    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,860",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("launch Chromium for local benchmark");

    #[derive(Default)]
    struct ModeSamples {
        ttfb_ms: Vec<f64>,
        first_data_ms: Vec<f64>,
        all_data_ms: Vec<f64>,
        ready_ms: Vec<f64>,
        dup_queries: usize,
        server_render_ms: Vec<f64>,
        server_first_flush_ms: Vec<f64>,
        max_concurrency: usize,
        output_bytes: usize,
    }

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let bench_res: Result<(ModeSamples, ModeSamples, ModeSamples), Box<dyn std::error::Error>> =
        (|| {
            let mut cdp =
                CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
            cdp.call("Page.enable", json!({}))?;
            cdp.call("Runtime.enable", json!({}))?;
            cdp.call("Log.enable", json!({}))?;
            cdp.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({
                "source": r#"(() => {
                    const m = { firstDataMs: null, allDataMs: null, readyMs: null };
                    globalThis.__SSR_BENCH__ = m;
                    const check = () => {
                        const now = performance.now();
                        const cards = document.querySelectorAll('.bench-card-ok').length;
                        if (m.firstDataMs === null && cards >= 1) m.firstDataMs = now;
                        if (m.allDataMs === null && cards >= 4) m.allDataMs = now;
                        if (m.readyMs === null && document.documentElement && document.documentElement.dataset.ready === 'true') {
                            m.readyMs = now;
                        }
                    };
                    const obs = new MutationObserver(check);
                    const attach = () => {
                        if (document.documentElement) {
                            obs.observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ['data-ready'] });
                            check();
                        } else {
                            setTimeout(attach, 1);
                        }
                    };
                    attach();
                    document.addEventListener('DOMContentLoaded', check);
                })();"#
            }),
        )?;

            let mut run_mode = |url: &str,
                                is_ssr: bool,
                                conc: usize|
             -> Result<ModeSamples, Box<dyn std::error::Error>> {
                if is_ssr {
                    ssr_mode_conc.store(conc, Ordering::SeqCst);
                }
                let mut samples = ModeSamples::default();
                // 1 warmup + ITERATIONS measured runs
                for run_idx in 0..=ITERATIONS {
                    cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
                    thread::sleep(Duration::from_millis(30));
                    query_hits.store(0, Ordering::SeqCst);
                    *last_ssr_report.lock().unwrap() = None;
                    cdp.console_errors.clear();

                    cdp.call("Page.navigate", json!({ "url": url }))?;
                    wait_until(
                        &mut cdp,
                        "document.documentElement?.dataset?.ready === 'true' && document.querySelectorAll('.bench-card-ok').length === 4",
                        &format!("benchmark navigation to {url} timed out"),
                    )?;
                    thread::sleep(Duration::from_millis(80));
                    assert!(
                        cdp.console_errors.is_empty(),
                        "benchmark console errors for {url}: {:?}",
                        cdp.console_errors
                    );

                    let m = cdp.eval_json(
                        r#"(() => {
                        const nav = performance.getEntriesByType('navigation')[0];
                        const b = globalThis.__SSR_BENCH__ || {};
                        return {
                            ttfb: nav ? nav.responseStart : 0,
                            firstData: b.firstDataMs ?? performance.now(),
                            allData: b.allDataMs ?? performance.now(),
                            ready: b.readyMs ?? performance.now(),
                        };
                    })()"#,
                    )?;
                    let hits = query_hits.load(Ordering::SeqCst);
                    assert_eq!(
                        hits, 4,
                        "expected exactly 4 backend hits for {url}, got {hits}"
                    );

                    if run_idx > 0 {
                        samples.ttfb_ms.push(m["ttfb"].as_f64().unwrap_or(0.0));
                        samples
                            .first_data_ms
                            .push(m["firstData"].as_f64().unwrap_or(0.0));
                        samples
                            .all_data_ms
                            .push(m["allData"].as_f64().unwrap_or(0.0));
                        samples.ready_ms.push(m["ready"].as_f64().unwrap_or(0.0));
                        samples.dup_queries += hits.saturating_sub(4);
                        if let Some(rep) = last_ssr_report.lock().unwrap().clone() {
                            samples.server_render_ms.push(rep.total_render_ms());
                            samples
                                .server_first_flush_ms
                                .push(rep.time_to_first_flush_ms());
                            samples.max_concurrency =
                                samples.max_concurrency.max(rep.max_observed_concurrency);
                            samples.output_bytes = rep.total_output_bytes;
                        }
                    }
                }
                Ok(samples)
            };

            let csr_samples = run_mode(&format!("http://127.0.0.1:{csr_port}/"), false, 1)?;
            let seq_samples = run_mode(&format!("http://127.0.0.1:{ssr_port}/"), true, 1)?;
            let conc_samples = run_mode(&format!("http://127.0.0.1:{ssr_port}/"), true, 4)?;
            Ok((csr_samples, seq_samples, conc_samples))
        })();

    csr_stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", csr_port));
    ssr_stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", ssr_port));
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    let (mut csr, mut seq, mut conc) = bench_res.expect("real Chromium local benchmark failed");

    // Measure concurrent document request throughput: 20 concurrent async SSR renders via `stream_page_prepared_async`!
    const CONCURRENT_DOCS: usize = 20;
    const THROUGHPUT_QUERY_MS: u64 = 20;
    let tp_hits = Arc::new(AtomicUsize::new(0));
    let tp_transport = Arc::new(BenchAsyncTransport {
        latency_ms: THROUGHPUT_QUERY_MS,
        hits: Arc::clone(&tp_hits),
    });
    let tp_start = Instant::now();
    let tp_futs: Vec<Pin<Box<dyn Future<Output = SsrStreamReport> + Send>>> = (0..CONCURRENT_DOCS)
        .map(|_| {
            let prep = prepared_ssr.clone();
            let tr = Arc::clone(&tp_transport);
            let fut: Pin<Box<dyn Future<Output = SsrStreamReport> + Send>> = Box::pin(async move {
                let mut out = VecAsyncOutput::new();
                let req = AsyncSsrRequest::new("/", "")
                    .with_deadline_ms(4_000)
                    .with_max_concurrency(4);
                stream_page_prepared_async(&prep, &req, tr, &mut out)
                    .await
                    .expect("concurrent prepared async render")
            });
            fut
        })
        .collect();
    let tp_reports = block_on_std(join_all_std(tp_futs));
    let tp_wall_ms = tp_start.elapsed().as_secs_f64() * 1_000.0;
    let tp_req_per_sec = (CONCURRENT_DOCS as f64) / (tp_wall_ms / 1_000.0).max(0.0001);
    let mut tp_render_ms: Vec<f64> = tp_reports
        .iter()
        .map(SsrStreamReport::total_render_ms)
        .collect();
    let tp_p50_ms = median(&mut tp_render_ms);
    let tp_p95_ms =
        tp_render_ms[(tp_render_ms.len().saturating_mul(95) / 100).min(tp_render_ms.len() - 1)];
    assert_eq!(tp_hits.load(Ordering::SeqCst), CONCURRENT_DOCS * 4);
    assert!(tp_reports.iter().all(|r| r.queries_completed == 4));

    let csr_ttfb = median(&mut csr.ttfb_ms);
    let csr_first = median(&mut csr.first_data_ms);
    let csr_all = median(&mut csr.all_data_ms);
    let csr_ready = median(&mut csr.ready_ms);

    let seq_ttfb = median(&mut seq.ttfb_ms);
    let seq_first = median(&mut seq.first_data_ms);
    let seq_all = median(&mut seq.all_data_ms);
    let seq_ready = median(&mut seq.ready_ms);
    let seq_srv_ms = median(&mut seq.server_render_ms);
    let seq_flush_ms = median(&mut seq.server_first_flush_ms);

    let conc_ttfb = median(&mut conc.ttfb_ms);
    let conc_first = median(&mut conc.first_data_ms);
    let conc_all = median(&mut conc.all_data_ms);
    let conc_ready = median(&mut conc.ready_ms);
    let conc_srv_ms = median(&mut conc.server_render_ms);
    let conc_flush_ms = median(&mut conc.server_first_flush_ms);
    let rss_kib = approx_process_rss_kib().unwrap_or(0);

    println!(
        "\n=== Wodget Streaming SSR Local Benchmark (4 queries x {QUERY_LATENCY_MS}ms, WASM delay {WASM_DOWNLOAD_DELAY_MS}ms, {ITERATIONS} runs median) ==="
    );
    println!(
        "| Mode | TTFB (ms) | First Data (ms) | Complete Data (ms) | Hydrated (ms) | Dup Queries | Server Flush (ms) | Server Render (ms) | Peak Conc |"
    );
    println!(
        "|------|----------:|----------------:|-------------------:|--------------:|------------:|------------------:|-------------------:|----------:|"
    );
    println!(
        "| Mode 1: CSR Only (no SSR) | {csr_ttfb:9.2} | {csr_first:15.2} | {csr_all:18.2} | {csr_ready:13.2} | {:11} | {:17} | {:18} | {:9} |",
        csr.dup_queries, "-", "-", "-"
    );
    println!(
        "| Mode 2: Streaming SSR (seq, c=1) | {seq_ttfb:9.2} | {seq_first:15.2} | {seq_all:18.2} | {seq_ready:13.2} | {:11} | {seq_flush_ms:17.2} | {seq_srv_ms:18.2} | {:9} |",
        seq.dup_queries, seq.max_concurrency
    );
    println!(
        "| Mode 3: Streaming SSR (conc, c=4) | {conc_ttfb:9.2} | {conc_first:15.2} | {conc_all:18.2} | {conc_ready:13.2} | {:11} | {conc_flush_ms:17.2} | {conc_srv_ms:18.2} | {:9} |",
        conc.dup_queries, conc.max_concurrency
    );
    println!(
        "PreparedBundle footprint: {} bytes | Streamed HTML output: {} bytes | Approx process RSS: {} KiB",
        bundle_footprint_bytes, conc.output_bytes, rss_kib
    );
    println!(
        "Concurrent Document Throughput ({CONCURRENT_DOCS} parallel async renders x 4 queries @ {THROUGHPUT_QUERY_MS}ms): wall={tp_wall_ms:.2}ms | throughput={tp_req_per_sec:.1} req/s | p50={tp_p50_ms:.2}ms | p95={tp_p95_ms:.2}ms\n"
    );

    // Core assertions verifying measurable streaming & concurrency wins and zero duplicates:
    assert_eq!(csr.dup_queries, 0);
    assert_eq!(seq.dup_queries, 0);
    assert_eq!(conc.dup_queries, 0);
    assert_eq!(seq.max_concurrency, 1);
    assert!(
        conc.max_concurrency >= 2,
        "concurrent SSR must run multiple queries in flight, got {}",
        conc.max_concurrency
    );
    assert!(
        conc_all < seq_all,
        "concurrent SSR complete data ({conc_all:.2}ms) must beat sequential SSR ({seq_all:.2}ms)"
    );
    assert!(
        conc_first < csr_first,
        "concurrent SSR first visible data ({conc_first:.2}ms) must beat CSR ({csr_first:.2}ms)"
    );
}

// ============================================================================
// Phase 4.5 F6 — Strict Hydration Receipt, Async Observer & Remount Coverage
// ============================================================================

const RECEIPT_OBSERVER_APP_SOURCE: &str = r#"
app "Strict Receipt Async Observer App" {
  layout shell;

  record Empty {}
  record BannerRes { title: text; }
  record LiveRes { status: text; }

  capability load_banner query(Empty) -> BannerRes;
  capability load_live query(Empty) -> LiveRes;

  actor viewer {
    uses load_banner, load_live;
    state clicks: number = 0;
    resource banner: BannerRes = load_banner(Empty {});
    resource live: LiveRes = load_live(Empty {});

    action bump() {
      set clicks = clicks + 1;
    }

    view {
      <section class="receipt-panel">
        <span class="banner-title">{#if has_value(banner.data)}{value_or(banner.data, BannerRes { title: "" }).title}{:else}loading-banner{/if}</span>
        <span class="live-status">{#if has_value(live.data)}{value_or(live.data, LiveRes { status: "" }).status}{:else}pending-live{/if}</span>
        <span class="click-count">{clicks}</span>
        <button type="button" class="bump-btn" on:click={bump()}>Bump</button>
      </section>
    }
  }
}
"#;

const RECEIPT_OBSERVER_APP_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Empty": {},
    "BannerRes": { "title": "text" },
    "LiveRes": { "status": "text" }
  },
  "providers": {
    "banner_api": { "transport": "json", "path": "/api/receipt/banner" },
    "live_api": { "transport": "json", "path": "/api/receipt/live" }
  },
  "operations": {
    "load_banner": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "BannerRes" },
      "binding": "banner_api"
    },
    "load_live": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "LiveRes" },
      "binding": "live_api"
    }
  },
  "actors": {
    "viewer": { "reads": [], "uses": ["load_banner", "load_live"] }
  }
}"#;

struct RecordingReplayAsyncOutput {
    inner: VecAsyncOutput,
    observed: Vec<(String, String)>,
    fail_on_batch: Option<usize>,
}

impl RecordingReplayAsyncOutput {
    fn new() -> Self {
        Self {
            inner: VecAsyncOutput::new(),
            observed: Vec::new(),
            fail_on_batch: None,
        }
    }

    fn failing_on(batch_idx: usize) -> Self {
        Self {
            inner: VecAsyncOutput::new(),
            observed: Vec::new(),
            fail_on_batch: Some(batch_idx),
        }
    }
}

impl AsyncSsrOutput for RecordingReplayAsyncOutput {
    fn replay_batch(&mut self, dom_prefix: &str, json: &str) -> std::io::Result<()> {
        let idx = self.observed.len();
        if self.fail_on_batch == Some(idx) {
            return Err(std::io::Error::other("observer rejected replay batch"));
        }
        self.observed.push((dom_prefix.to_owned(), json.to_owned()));
        Ok(())
    }

    fn write_chunk<'a>(
        &'a mut self,
        chunk: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + 'a>> {
        self.inner.write_chunk(chunk)
    }

    fn flush<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + 'a>> {
        self.inner.flush()
    }
}

struct ReceiptObserverAsyncTransport {
    banner_title: String,
    defer_live: bool,
    live_delay_ms: u64,
}

impl AsyncSsrTransport for ReceiptObserverAsyncTransport {
    fn execute_http_async<'a>(
        &'a self,
        _req: SsrHttpRequest,
        _cancel: SsrCancellationToken,
    ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
        Box::pin(async { SsrHttpOutcome::Defer })
    }

    fn execute_query_async<'a>(
        &'a self,
        req: SsrQueryRequest,
        cancel: SsrCancellationToken,
    ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
        let banner_title = self.banner_title.clone();
        let defer_live = self.defer_live;
        let live_delay_ms = self.live_delay_ms;
        Box::pin(async move {
            match req.path.as_str() {
                "/api/receipt/banner" => {
                    if cancel.is_cancelled() {
                        return SsrQueryOutcome::Defer;
                    }
                    SsrQueryOutcome::OkJson(json!({ "title": banner_title }).to_string())
                }
                "/api/receipt/live" => {
                    if defer_live {
                        return SsrQueryOutcome::Defer;
                    }
                    if live_delay_ms > 0 {
                        async_sleep(Duration::from_millis(live_delay_ms)).await;
                    }
                    if cancel.is_cancelled() {
                        return SsrQueryOutcome::Defer;
                    }
                    SsrQueryOutcome::OkJson(json!({ "status": "SSR-Live" }).to_string())
                }
                other => SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: format!("unexpected {other}"),
                },
            }
        })
    }
}

fn expected_consumed_from_observed_batches(
    observed: &[(String, String)],
    per_actor: bool,
) -> Vec<Value> {
    let mut rows = Vec::new();
    for (_prefix, escaped_json) in observed {
        let parsed: Value = serde_json::from_str(escaped_json).unwrap_or_else(|e| {
            panic!("observed replay_batch must be valid JSON: {e}: {escaped_json}")
        });
        if per_actor {
            let actor_idx = parsed["actor_idx"]
                .as_u64()
                .expect("per-actor envelope actor_idx");
            if let Some(su_arr) = parsed["store_updates"].as_array() {
                for su in su_arr {
                    let mut row = su.clone();
                    row["actor"] = json!(actor_idx);
                    rows.push(row);
                }
            }
            if let Some(entries) = parsed["entries"].as_array() {
                for entry in entries {
                    let mut row = entry.clone();
                    if row["kind"] == "store_update" {
                        row["actor"] = json!(actor_idx);
                    }
                    rows.push(row);
                }
            }
        } else {
            let arr = parsed
                .as_array()
                .expect("shared replay_batch must be a JSON array");
            for item in arr {
                rows.push(item.clone());
            }
        }
    }
    rows
}

#[test]
fn ssr_browser_runtime_attachment_and_async_observer_preflight() {
    let policy = WodgetPolicy::from_json(RECEIPT_OBSERVER_APP_POLICY).expect("parse policy");
    let special_title = "Banner </script><ok>&\u{2028}end";

    for per_actor in [false, true] {
        for minify_js in [false, true] {
            let mut wasm_bundle = compile_wasm(
                RECEIPT_OBSERVER_APP_SOURCE,
                &policy,
                Profile::Uix1,
                &WasmEmitOptions {
                    enable_ssr: true,
                    per_actor_isolation: per_actor,
                    minify_js,
                    ..WasmEmitOptions::default()
                },
            )
            .expect("compile strict receipt observer bundle");
            attach_validated_wasm_runtimes(&mut wasm_bundle);
            let prepared = PreparedBundle::from_wasm_bundle(&wasm_bundle).expect("PreparedBundle");

            let prefix = format!(
                "pref-{}-{}",
                if per_actor { "pa" } else { "sh" },
                if minify_js { "min" } else { "raw" }
            );
            let transport = Arc::new(ReceiptObserverAsyncTransport {
                banner_title: special_title.to_owned(),
                defer_live: true,
                live_delay_ms: 0,
            });
            let mut out = RecordingReplayAsyncOutput::new();
            let req = AsyncSsrRequest::new("/", "")
                .with_dom_prefix(&prefix)
                .with_autostart(false)
                .with_deadline_ms(2_000);
            let rep = block_on_std(stream_page_prepared_async(
                &prepared,
                &req,
                Arc::clone(&transport),
                &mut out,
            ))
            .expect("stream_page_prepared_async");
            assert_eq!(rep.queries_completed, 1);
            assert_eq!(rep.queries_deferred, 1);

            let html = String::from_utf8(out.inner.bytes().to_vec()).expect("utf8 html");
            assert!(!out.observed.is_empty(), "must observe replay_batch");
            for (obs_prefix, obs_json) in &out.observed {
                assert_eq!(obs_prefix, &prefix);
                assert!(
                    !obs_json.contains("</script>") && !obs_json.contains("<ok>"),
                    "observed JSON must escape HTML-significant sequences: {obs_json}"
                );
                assert!(
                    html.contains(obs_json),
                    "streamed HTML must embed exact observed JSON verbatim"
                );
            }
            let expected = expected_consumed_from_observed_batches(&out.observed, per_actor);
            assert_eq!(expected.len(), 1);
            assert_eq!(expected[0]["op"], "load_banner");
            let payload: Value =
                serde_json::from_str(expected[0]["payload"].as_str().unwrap()).unwrap();
            assert_eq!(payload["title"], special_title);

            // Observer error must propagate cleanly so host discards observations.
            let mut failing_out = RecordingReplayAsyncOutput::failing_on(0);
            let err = block_on_std(stream_page_prepared_async(
                &prepared,
                &req,
                Arc::clone(&transport),
                &mut failing_out,
            ))
            .expect_err("replay_batch observer failure must abort stream");
            assert!(
                err.to_string().contains("observer rejected replay batch"),
                "unexpected observer error: {err}"
            );
            assert!(failing_out.observed.is_empty());

            // Pre-cancelled token must fail closed with ErrorKind::Interrupted so host discards observations.
            let cancel = SsrCancellationToken::new();
            cancel.cancel();
            let mut cancel_out = RecordingReplayAsyncOutput::new();
            let cancel_req = AsyncSsrRequest::new("/", "")
                .with_dom_prefix(format!("{prefix}-cancel"))
                .with_autostart(false)
                .with_cancellation(cancel)
                .with_deadline_ms(2_000);
            let cancel_err = block_on_std(stream_page_prepared_async(
                &prepared,
                &cancel_req,
                transport,
                &mut cancel_out,
            ))
            .expect_err("pre-cancelled render must fail closed with Interrupted");
            assert_eq!(cancel_err.kind(), std::io::ErrorKind::Interrupted);
            assert!(cancel_out.observed.is_empty());
        }
    }
}

#[test]
#[ignore = "requires real Chromium and built wasm32-wasip1 runtimes"]
fn real_chromium_ssr_async_observer_strict_receipt_and_remount() {
    let policy = WodgetPolicy::from_json(RECEIPT_OBSERVER_APP_POLICY).expect("parse policy");
    let special_title = "Banner </script><ok>&\u{2028}end";

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("strict-receipt-observer");
    let profile_dir = work_dir.join("profile");
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,860",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("launch Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let res: Result<(), Box<dyn std::error::Error>> = (|| {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Page.enable", json!({}))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Log.enable", json!({}))?;

        for per_actor in [false, true] {
            for minify_js in [false, true] {
                let mode_tag = format!(
                    "{}-{}",
                    if per_actor { "per_actor" } else { "shared" },
                    if minify_js { "min" } else { "unmin" }
                );
                let mut wasm_bundle = compile_wasm(
                    RECEIPT_OBSERVER_APP_SOURCE,
                    &policy,
                    Profile::Uix1,
                    &WasmEmitOptions {
                        enable_ssr: true,
                        per_actor_isolation: per_actor,
                        minify_js,
                        ..WasmEmitOptions::default()
                    },
                )
                .expect("compile strict receipt bundle");
                attach_validated_wasm_runtimes(&mut wasm_bundle);
                let prepared =
                    PreparedBundle::from_wasm_bundle(&wasm_bundle).expect("PreparedBundle");

                let dom_prefix = format!(
                    "obs-{}-{}",
                    if per_actor { "pa" } else { "sh" },
                    if minify_js { "m" } else { "u" }
                );
                let mut rec_out = RecordingReplayAsyncOutput::new();
                let req = AsyncSsrRequest::new("/", "")
                    .with_dom_prefix(&dom_prefix)
                    .with_autostart(false)
                    .with_deadline_ms(2_000);
                let report = block_on_std(stream_page_prepared_async(
                    &prepared,
                    &req,
                    Arc::new(ReceiptObserverAsyncTransport {
                        banner_title: special_title.to_owned(),
                        defer_live: true,
                        live_delay_ms: 0,
                    }),
                    &mut rec_out,
                ))
                .expect("stream_page_prepared_async");
                assert_eq!(report.queries_completed, 1, "{mode_tag}");
                assert_eq!(report.queries_deferred, 1, "{mode_tag}");
                assert!(!rec_out.observed.is_empty(), "{mode_tag}");

                let streamed_html = Arc::new(rec_out.inner.bytes().to_vec());
                let html_str = std::str::from_utf8(&streamed_html).expect("utf8 html");
                for (obs_prefix, obs_json) in &rec_out.observed {
                    assert_eq!(obs_prefix, &dom_prefix, "{mode_tag}");
                    assert!(
                        !obs_json.contains("</script>") && !obs_json.contains("<ok>"),
                        "{mode_tag}: escaped JSON must not contain raw HTML tags: {obs_json}"
                    );
                    assert!(
                        html_str.contains(obs_json),
                        "{mode_tag}: streamed HTML must contain exact observed JSON"
                    );
                }
                let expected_consumed =
                    expected_consumed_from_observed_batches(&rec_out.observed, per_actor);

                let banner_hits = Arc::new(AtomicUsize::new(0));
                let live_hits = Arc::new(AtomicUsize::new(0));
                let listener = TcpListener::bind(("127.0.0.1", 0))?;
                let port = listener.local_addr()?.port();
                let stop = Arc::new(AtomicBool::new(false));
                let stop_srv = Arc::clone(&stop);
                let bundle_srv = Arc::new(prepared.bundle().clone());
                let html_srv = Arc::clone(&streamed_html);
                let banner_hits_srv = Arc::clone(&banner_hits);
                let live_hits_srv = Arc::clone(&live_hits);
                let title_srv = special_title.to_owned();

                thread::spawn(move || {
                    for stream in listener.incoming() {
                        if stop_srv.load(Ordering::SeqCst) {
                            break;
                        }
                        let Ok(mut stream) = stream else { continue };
                        let bundle = Arc::clone(&bundle_srv);
                        let html = Arc::clone(&html_srv);
                        let banner_hits = Arc::clone(&banner_hits_srv);
                        let live_hits = Arc::clone(&live_hits_srv);
                        let title = title_srv.clone();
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
                            let head_end =
                                head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                            let req_str = String::from_utf8_lossy(&head[..head_end]);
                            let mut parts = req_str
                                .lines()
                                .next()
                                .unwrap_or_default()
                                .split_whitespace();
                            let method = parts.next().unwrap_or_default().to_owned();
                            let target = parts.next().unwrap_or_default().to_owned();
                            let (path, _) = target.split_once('?').unwrap_or((&target, ""));

                            let (status, mime, body): (&str, &str, Vec<u8>) =
                                if method == "POST" && path == "/api/receipt/banner" {
                                    banner_hits.fetch_add(1, Ordering::SeqCst);
                                    (
                                        "200 OK",
                                        "application/json",
                                        json!({ "title": title }).to_string().into_bytes(),
                                    )
                                } else if method == "POST" && path == "/api/receipt/live" {
                                    let n = live_hits.fetch_add(1, Ordering::SeqCst) + 1;
                                    (
                                        "200 OK",
                                        "application/json",
                                        json!({ "status": format!("Live-Approved-{n}") })
                                            .to_string()
                                            .into_bytes(),
                                    )
                                } else if path == "/" {
                                    ("200 OK", "text/html; charset=utf-8", (*html).clone())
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
                                    if let Some(wir) = &bundle.wir_bytes {
                                        ("200 OK", "application/octet-stream", wir.clone())
                                    } else {
                                        ("404 Not Found", "text/plain", b"Not found".to_vec())
                                    }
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
                                } else if let Some(name) = path.strip_prefix('/')
                                    && let Some(asset) = bundle.assets.get(name)
                                {
                                    ("200 OK", asset.mime.as_str(), asset.bytes.clone())
                                } else {
                                    ("404 Not Found", "text/plain", b"Not found".to_vec())
                                };

                            let _ = write!(
                                stream,
                                "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                                body.len(),
                                bundle.csp
                            );
                            let _ = stream.write_all(&body);
                        });
                    }
                });

                cdp.console_errors.clear();
                cdp.call(
                    "Page.navigate",
                    json!({ "url": format!("http://127.0.0.1:{port}/") }),
                )?;
                wait_until(
                    &mut cdp,
                    "document.readyState === 'complete' && Boolean(document.querySelector('#app[data-wodget-ssr=\"true\"] .banner-title'))",
                    &format!("{mode_tag}: SSR page did not finish initial stream"),
                )?;

                let script = format!(
                    r#"(async () => {{
                        const mod = await import('/dom-shell.mjs');
                        const root = document.getElementById('app');
                        const expectedPrefix = {prefix_json};
                        const expectedConsumed = {expected_json};

                        let firstReceipt = null;
                        let falseErr = null;
                        try {{
                            await mod.mount(root, {{
                                config: './manifest.json',
                                confirmReplay: (receipt) => {{
                                    firstReceipt = {{
                                        version: receipt.version,
                                        prefix: receipt.prefix,
                                        pending: receipt.pending,
                                        frozen: Object.isFrozen(receipt),
                                        consumedFrozen: Object.isFrozen(receipt.consumed),
                                        consumed: receipt.consumed.map((x) => ({{ ...x }})),
                                    }};
                                    return false;
                                }},
                            }});
                        }} catch (e) {{
                            falseErr = String(e && e.message || e);
                        }}
                        // Click after rejection must have zero effect (listeners torn down).
                        root.querySelector('.bump-btn').click();
                        await new Promise((r) => setTimeout(r, 80));
                        const clicksAfterFalse = root.querySelector('.click-count')?.textContent;

                        let throwErr = null;
                        try {{
                            await mod.mount(root, {{
                                config: './manifest.json',
                                confirmReplay: () => {{
                                    throw new Error('host-veto-abort');
                                }},
                            }});
                        }} catch (e) {{
                            throwErr = String(e && e.message || e);
                        }}
                        await new Promise((r) => setTimeout(r, 80));

                        // Clean remount on the SAME rootEl with literal true approval!
                        let approveCalls = 0;
                        let approvedReceipt = null;
                        const handle = await mod.mount(root, {{
                            config: './manifest.json',
                            confirmReplay: (receipt) => {{
                                approveCalls += 1;
                                approvedReceipt = {{
                                    version: receipt.version,
                                    prefix: receipt.prefix,
                                    pending: receipt.pending,
                                    frozen: Object.isFrozen(receipt),
                                    consumedFrozen: Object.isFrozen(receipt.consumed),
                                    consumed: receipt.consumed.map((x) => ({{ ...x }})),
                                }};
                                return receipt.version === 1
                                    && receipt.prefix === expectedPrefix
                                    && receipt.pending === 1
                                    && receipt.consumed.length === expectedConsumed.length;
                            }},
                        }});

                        const deadline = Date.now() + 5000;
                        while (Date.now() < deadline) {{
                            if (root.querySelector('.live-status')?.textContent === 'Live-Approved-1') break;
                            await new Promise((r) => setTimeout(r, 25));
                        }}
                        root.querySelector('.bump-btn').click();
                        await new Promise((r) => setTimeout(r, 60));

                        const out = {{
                            falseErr,
                            clicksAfterFalse,
                            throwErr,
                            firstReceipt,
                            approveCalls,
                            approvedReceipt,
                            bannerText: root.querySelector('.banner-title')?.textContent,
                            liveText: root.querySelector('.live-status')?.textContent,
                            clicksAfterApprove: root.querySelector('.click-count')?.textContent,
                            stats: handle.getStats(),
                        }};
                        handle.unmount();
                        return out;
                    }})()"#,
                    prefix_json = serde_json::to_string(&dom_prefix).unwrap(),
                    expected_json = serde_json::to_string(&expected_consumed).unwrap(),
                );
                let outcome = cdp.eval_promise(&script)?;

                stop.store(true, Ordering::SeqCst);
                let _ = TcpStream::connect(("127.0.0.1", port));

                assert_eq!(
                    outcome["falseErr"],
                    json!("SSR replay not confirmed"),
                    "{mode_tag}: {outcome}"
                );
                assert_eq!(
                    outcome["clicksAfterFalse"],
                    json!("0"),
                    "{mode_tag}: rejected mount must remove all DOM listeners: {outcome}"
                );
                assert_eq!(
                    outcome["throwErr"],
                    json!("host-veto-abort"),
                    "{mode_tag}: {outcome}"
                );
                assert_eq!(outcome["approveCalls"], json!(1), "{mode_tag}: {outcome}");

                for key in ["firstReceipt", "approvedReceipt"] {
                    let r = &outcome[key];
                    assert_eq!(r["version"], json!(1), "{mode_tag} {key}: {r}");
                    assert_eq!(r["prefix"], json!(dom_prefix), "{mode_tag} {key}: {r}");
                    assert_eq!(r["pending"], json!(1), "{mode_tag} {key}: {r}");
                    assert_eq!(r["frozen"], json!(true), "{mode_tag} {key}: {r}");
                    assert_eq!(r["consumedFrozen"], json!(true), "{mode_tag} {key}: {r}");
                    assert_eq!(
                        r["consumed"],
                        Value::Array(expected_consumed.clone()),
                        "{mode_tag} {key}: browser receipt.consumed must match AsyncSsrOutput::replay_batch"
                    );
                }

                assert_eq!(
                    outcome["bannerText"],
                    json!(special_title),
                    "{mode_tag}: {outcome}"
                );
                assert_eq!(
                    outcome["liveText"],
                    json!("Live-Approved-1"),
                    "{mode_tag}: {outcome}"
                );
                assert_eq!(
                    outcome["clicksAfterApprove"],
                    json!("1"),
                    "{mode_tag}: {outcome}"
                );
                assert_eq!(outcome["stats"]["hydrated"], json!(true), "{mode_tag}");
                assert_eq!(
                    outcome["stats"]["hydrationFallback"],
                    json!(false),
                    "{mode_tag}"
                );
                assert_eq!(
                    banner_hits.load(Ordering::SeqCst),
                    0,
                    "{mode_tag}: replayed banner query must NOT refetch in Chromium"
                );
                assert_eq!(
                    live_hits.load(Ordering::SeqCst),
                    1,
                    "{mode_tag}: deferred live query must run ZERO times on rejections and EXACTLY ONCE after approval"
                );
                assert!(
                    cdp.console_errors.is_empty(),
                    "{mode_tag}: unexpected console errors: {:?}",
                    cdp.console_errors
                );
            }
        }
        Ok(())
    })();

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("strict receipt observer Chromium test failed: {err}");
    }
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime + fetch_broker_wasm"]
fn real_chromium_finding3_and_finding4_strict_queue_and_replay_completeness() {
    let app_source = r#"
app "Finding3And4Strict" {
  layout workspace;

  record PingReq { tag: text; }
  record PingRes { ok: bool; }
  capability ping query(PingReq) -> PingRes;

  actor main_actor {
    uses ping;
    state draft: text = "";
    state clicks: number = 0;
    state log: text = "";
    resource boot: PingRes = ping(PingReq { tag: "boot" });

    action snap() {
      set clicks = clicks + 1;
      set log = log + "|" + draft;
    }

    view {
      <section class="f34-root">
        <input class="draft-in" type="text" bind:value={draft}>
        <button class="snap-btn" on:click={snap()}>{"Snap"}</button>
        <span class="out-clicks">{clicks}</span>
        <span class="out-log">{log}</span>
        <span class="out-draft">{draft}</span>
      </section>
    }
  }
}
"#;
    let app_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "PingReq": { "tag": "text" },
    "PingRes": { "ok": "bool" }
  },
  "providers": {
    "ping_api": { "transport": "json", "path": "/api/f34/ping" }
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
    "main_actor": { "reads": [], "uses": ["ping"] }
  }
}"#,
    )
    .unwrap();

    let two_writer_source = r#"
app "Finding4TwoWriters" {
  layout workspace;

  data Shared { a: text = "init-a"; b: text = "init-b"; }
  capability set_a writes Shared.a;
  capability set_b writes Shared.b;

  actor writer_a {
    uses set_a;
    view { <p class="wa">{"wa"}</p> }
  }
  actor writer_b {
    uses set_b;
    view { <p class="wb">{"wb"}</p> }
  }
  actor reader {
    reads Shared;
    view { <p class="rd">{Shared.a + ":" + Shared.b}</p> }
  }
}
"#;
    let two_writer_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": { "Shared": { "fields": { "a": "text", "b": "text" } } },
  "capabilities": {
    "set_a": { "store": "Shared", "field": "a" },
    "set_b": { "store": "Shared", "field": "b" }
  },
  "operations": {},
  "providers": {},
  "records": {},
  "actors": {
    "writer_a": { "reads": [], "uses": ["set_a"] },
    "writer_b": { "reads": [], "uses": ["set_b"] },
    "reader": { "reads": ["Shared"], "uses": [] }
  }
}"#,
    )
    .unwrap();

    struct OkPingTransport;
    impl SsrTransport for OkPingTransport {
        fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
            SsrQueryOutcome::OkJson(json!({ "ok": true }).to_string())
        }
    }

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("finding3-4-chromium");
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
    let res: Result<(), Box<dyn std::error::Error>> = (|| {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Log.enable", json!({}))?;
        cdp.call("Page.enable", json!({}))?;

        // Test BOTH per-actor and shared modes for Finding 3 + Finding 4!
        for per_actor in [true, false] {
            let mode = if per_actor { "per-actor" } else { "shared" };
            let mut wb = compile_wasm(
                app_source,
                &app_policy,
                Profile::Uix1,
                &WasmEmitOptions {
                    enable_ssr: true,
                    per_actor_isolation: per_actor,
                    ..WasmEmitOptions::default()
                },
            )
            .unwrap();
            attach_validated_wasm_runtimes(&mut wb);
            let ssr_bundle = Arc::new(SsrBundle::from_wasm_bundle(&wb).unwrap());

            let req = SsrRequest::new("/", "")
                .with_page_options(SsrPageOptions {
                    autostart: false,
                    ..SsrPageOptions::default()
                })
                .with_deadline_ms(8_000);
            let mut html_bytes = Vec::new();
            let mut actor = InProcessActorEngine::new();
            let mut broker = InProcessBrokerEngine::new();
            let _ = stream_page(
                &ssr_bundle,
                &req,
                &mut actor,
                &mut broker,
                Arc::new(OkPingTransport),
                &mut html_bytes,
            )?;

            let listener = TcpListener::bind(("127.0.0.1", 0))?;
            let port = listener.local_addr()?.port();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = Arc::clone(&stop);
            let bundle_bg = Arc::clone(&ssr_bundle);
            let html_bg = Arc::new(html_bytes);
            let api_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let api_hits_bg = Arc::clone(&api_hits);
            thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = stream else { break };
                    let b = Arc::clone(&bundle_bg);
                    let h = Arc::clone(&html_bg);
                    let hits = Arc::clone(&api_hits_bg);
                    thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut head = Vec::new();
                        let mut buf = [0u8; 1024];
                        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                            let Ok(n) = stream.read(&mut buf) else { return };
                            if n == 0 {
                                return;
                            }
                            head.extend_from_slice(&buf[..n]);
                        }
                        let req_str = String::from_utf8_lossy(&head);
                        let path = req_str
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        let path = path.split_once('?').map_or(path, |(p, _)| p);
                        let (status, mime, body): (&str, &str, Vec<u8>) = if path == "/api/f34/ping"
                        {
                            hits.fetch_add(1, Ordering::SeqCst);
                            ("200 OK", "application/json", br#"{"ok":true}"#.to_vec())
                        } else if path == "/" {
                            ("200 OK", "text/html; charset=utf-8", (*h).clone())
                        } else if path == "/dom-shell.mjs" {
                            (
                                "200 OK",
                                "text/javascript; charset=utf-8",
                                b.dom_shell_mjs.as_bytes().to_vec(),
                            )
                        } else if path == "/stream-swap.mjs" {
                            (
                                "200 OK",
                                "text/javascript; charset=utf-8",
                                b.stream_swap_mjs
                                    .as_deref()
                                    .unwrap_or("")
                                    .as_bytes()
                                    .to_vec(),
                            )
                        } else if path == "/app.css" {
                            (
                                "200 OK",
                                "text/css; charset=utf-8",
                                b.app_css.as_bytes().to_vec(),
                            )
                        } else if path == "/manifest.json" {
                            (
                                "200 OK",
                                "application/json; charset=utf-8",
                                b.manifest_json.as_bytes().to_vec(),
                            )
                        } else if path == "/app.wir" {
                            if let Some(wir) = &b.wir_bytes {
                                ("200 OK", "application/octet-stream", wir.clone())
                            } else {
                                ("404 Not Found", "text/plain", b"Not found".to_vec())
                            }
                        } else if let Some(name) = path.strip_prefix('/')
                            && let Some(bytes) = b.wasm_files.get(name)
                        {
                            ("200 OK", "application/wasm", bytes.clone())
                        } else if let Some(name) = path.strip_prefix('/')
                            && let Some(asset) = b.assets.get(name)
                        {
                            ("200 OK", asset.mime.as_str(), asset.bytes.clone())
                        } else {
                            ("404 Not Found", "text/plain", b"Not found".to_vec())
                        };
                        let _ = write!(
                            stream,
                            "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                            body.len(),
                            b.csp
                        );
                        let _ = stream.write_all(&body);
                    });
                }
            });

            cdp.console_errors.clear();
            cdp.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{port}/") }),
            )?;
            wait_until(
                &mut cdp,
                "document.readyState === 'complete' && Boolean(document.querySelector('#app .draft-in'))",
                &format!("{mode}: page load"),
            )?;

            let out = cdp.eval_promise(
                r#"(async () => {
                    const mod = await import('/dom-shell.mjs');
                    const root = document.getElementById('app');
                    const snapBtn = () => root.querySelector('.snap-btn');
                    const draftIn = () => root.querySelector('.draft-in');

                    // 1. Pre-confirm clicks inside confirmReplay MUST be discarded (Finding 3: listeners staged until Live!)
                    let preConfirmClicksCount = null;
                    const hDiscard = await mod.mount(root, {
                        config: './manifest.json',
                        confirmReplay: () => {
                            const btn = snapBtn();
                            for (let i = 0; i < 10; i++) btn.click();
                            preConfirmClicksCount = root.querySelector('.out-clicks')?.textContent;
                            return true;
                        },
                    });
                    await new Promise((r) => setTimeout(r, 40));
                    const clicksAfterDiscardMount = root.querySelector('.out-clicks')?.textContent;
                    snapBtn().click();
                    await new Promise((r) => setTimeout(r, 40));
                    const clicksAfterSingleLiveClick = root.querySelector('.out-clicks')?.textContent;
                    hDiscard.unmount();

                    return {
                        preConfirmClicksCount,
                        clicksAfterDiscardMount,
                        clicksAfterSingleLiveClick,
                    };
                })()"#,
            )?;

            // Reload fresh page so stream-swap.mjs preHydrateJournal is active for byte-overflow test
            cdp.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{port}/") }),
            )?;
            wait_until(
                &mut cdp,
                "document.readyState === 'complete' && Boolean(document.querySelector('#app .draft-in'))",
                &format!("{mode}: reload for byte overflow"),
            )?;
            let overflow_out = cdp.eval_promise(
                r#"(async () => {
                    const mod = await import('/dom-shell.mjs');
                    const root2 = document.getElementById('app');
                    const draftIn2 = () => root2.querySelector('.draft-in');

                    // 2. Pre-hydration journal BYTE OVERFLOW (>65,536 bytes edit before mount -> fail closed, 0 dispatches!)
                    let byteOverflowErr = null;
                    {
                        const inp = draftIn2();
                        inp.value = 'X'.repeat(70000);
                        inp.dispatchEvent(new Event('input', { bubbles: true }));
                        try {
                            await mod.mount(root2, {
                                config: './manifest.json',
                                confirmReplay: () => true,
                            });
                        } catch (e) {
                            byteOverflowErr = { code: e && e.code || null, msg: String(e && e.message || e) };
                        }
                    }
                    const clicksAfterByteOverflow = root2.querySelector('.out-clicks')?.textContent;
                    return { byteOverflowErr, clicksAfterByteOverflow };
                })()"#,
            )?;

            // Reload fresh page for pre-hydration journal edit preservation + pre-confirm click discard test
            cdp.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{port}/") }),
            )?;
            wait_until(
                &mut cdp,
                "document.readyState === 'complete' && Boolean(document.querySelector('#app .draft-in'))",
                &format!("{mode}: reload for preserved edit"),
            )?;
            let edit_out = cdp.eval_promise(
                r#"(async () => {
                    const mod = await import('/dom-shell.mjs');
                    const root2 = document.getElementById('app');
                    const snapBtn2 = () => root2.querySelector('.snap-btn');
                    const draftIn2 = () => root2.querySelector('.draft-in');

                    // 3. Pre-hydration form edit IS preserved via preHydrateJournal while pre-confirm clicks are discarded!
                    {
                        const inp = draftIn2();
                        inp.value = 'preserved-edit';
                        inp.dispatchEvent(new Event('input', { bubbles: true }));
                    }
                    const handle = await mod.mount(root2, {
                        config: './manifest.json',
                        confirmReplay: () => {
                            // Pre-confirm click MUST be discarded (not queued/replayed after Live)
                            snapBtn2().click();
                            return true;
                        },
                    });
                    await new Promise((r) => setTimeout(r, 40));
                    const clicksRightAfterConfirm = root2.querySelector('.out-clicks')?.textContent;
                    const draftRightAfterConfirm = root2.querySelector('.out-draft')?.textContent;
                    snapBtn2().click();
                    await new Promise((r) => setTimeout(r, 40));
                    const exactClicks = root2.querySelector('.out-clicks')?.textContent;
                    const exactLog = root2.querySelector('.out-log')?.textContent || '';
                    const exactStats = handle.getStats();
                    handle.unmount();

                    return {
                        clicksRightAfterConfirm,
                        draftRightAfterConfirm,
                        exactClicks,
                        exactLogPrefix: exactLog,
                        exactStats,
                    };
                })()"#,
            )?;

            // 4. Finding 4 negative controls: non-canonical `a00` tag and unknown tag with matching prefix!
            cdp.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{port}/") }),
            )?;
            wait_until(
                &mut cdp,
                "document.readyState === 'complete' && Boolean(document.querySelector('#app .draft-in'))",
                &format!("{mode}: reload for f4"),
            )?;
            let f4_out = cdp.eval_promise(
                r#"(async () => {
                    const mod = await import('/dom-shell.mjs');
                    const root = document.getElementById('app');

                    // Inject a non-canonical `a00` replay script -> MUST fail BEFORE confirmReplay!
                    const dp = (root.dataset && root.dataset.wodgetDomPrefix) || '';
                    const s1 = document.createElement('script');
                    s1.type = 'application/wodget-replay+json';
                    s1.setAttribute('data-wodget-replay', 'a00');
                    if (dp) s1.setAttribute('data-wodget-prefix', dp);
                    s1.textContent = '[]';
                    document.body.appendChild(s1);
                    let cbCalledA00 = 0;
                    let a00Err = null;
                    try {
                        const hBad1 = await mod.mount(root, {
                            config: './manifest.json',
                            confirmReplay: () => { cbCalledA00 += 1; return true; },
                        });
                        hBad1.unmount();
                    } catch (e) {
                        a00Err = String(e && e.message || e);
                    }
                    s1.remove();

                    // Inject an unknown tag with matching prefix -> MUST fail BEFORE confirmReplay!
                    const s2 = document.createElement('script');
                    s2.type = 'application/wodget-replay+json';
                    s2.setAttribute('data-wodget-replay', 'bogus_tag');
                    s2.setAttribute('data-wodget-prefix', dp);
                    s2.textContent = '[]';
                    document.body.appendChild(s2);
                    let cbCalledBogus = 0;
                    let bogusErr = null;
                    try {
                        const hBad2 = await mod.mount(root, {
                            config: './manifest.json',
                            confirmReplay: () => { cbCalledBogus += 1; return true; },
                        });
                        hBad2.unmount();
                    } catch (e) {
                        bogusErr = String(e && e.message || e);
                    }
                    s2.remove();

                    // Inject an UNRELATED root + its replay script -> MUST be ignored cleanly!
                    const otherRoot = document.createElement('div');
                    otherRoot.setAttribute('data-wodget-ssr', 'true');
                    otherRoot.setAttribute('data-wodget-dom-prefix', 'other_root_p');
                    document.body.appendChild(otherRoot);
                    const sOther = document.createElement('script');
                    sOther.type = 'application/wodget-replay+json';
                    sOther.setAttribute('data-wodget-replay', 'other_root_p');
                    sOther.setAttribute('data-wodget-prefix', 'other_root_p');
                    sOther.textContent = 'NOT_VALID_JSON_FOR_UNRELATED_ROOT';
                    document.body.appendChild(sOther);
                    let unrelatedOk = false;
                    const h = await mod.mount(root, {
                        config: './manifest.json',
                        confirmReplay: () => true,
                    });
                    unrelatedOk = h.getStats().hydrated === true;
                    h.unmount();
                    sOther.remove();
                    otherRoot.remove();

                    return { cbCalledA00, a00Err, cbCalledBogus, bogusErr, unrelatedOk };
                })()"#,
            )?;

            stop.store(true, Ordering::SeqCst);
            let _ = TcpStream::connect(("127.0.0.1", port));

            assert_eq!(
                out["preConfirmClicksCount"],
                json!("0"),
                "{mode}: pre-confirm clicks must not execute: {out}"
            );
            assert_eq!(
                out["clicksAfterDiscardMount"],
                json!("0"),
                "{mode}: pre-confirm clicks must be discarded (not replayed after Live): {out}"
            );
            assert_eq!(
                out["clicksAfterSingleLiveClick"],
                json!("1"),
                "{mode}: exactly one click after Live must yield exact count 1: {out}"
            );
            assert_eq!(
                overflow_out["byteOverflowErr"]["code"],
                json!("STRICT_HYDRATION_QUEUE_OVERFLOW"),
                "{mode}: >65536 bytes pre-hydration journal edit must fail closed: {overflow_out}"
            );
            assert_eq!(
                overflow_out["clicksAfterByteOverflow"],
                json!("0"),
                "{mode}: byte overflow must perform zero partial dispatch: {overflow_out}"
            );
            assert_eq!(
                edit_out["clicksRightAfterConfirm"],
                json!("0"),
                "{mode}: pre-confirm click must be discarded while journal edit replays: {edit_out}"
            );
            assert_eq!(
                edit_out["draftRightAfterConfirm"],
                json!("preserved-edit"),
                "{mode}: pre-hydration journal edit must replay after Live: {edit_out}"
            );
            assert_eq!(
                edit_out["exactClicks"],
                json!("1"),
                "{mode}: single post-Live click must yield exact count 1: {edit_out}"
            );
            assert_eq!(
                edit_out["exactLogPrefix"],
                json!("|preserved-edit"),
                "{mode}: post-Live click must see preserved pre-hydration form edit: {edit_out}"
            );
            assert_eq!(edit_out["exactStats"]["hydrated"], json!(true), "{mode}");
            assert_eq!(
                api_hits.load(Ordering::SeqCst),
                0,
                "{mode}: replayed query must never refetch on overflow or approval"
            );

            assert_eq!(f4_out["cbCalledA00"], json!(0), "{mode}: {f4_out}");
            assert!(
                f4_out["a00Err"].as_str().unwrap_or("").contains("a00"),
                "{mode}: non-canonical a00 must be rejected: {f4_out}"
            );
            assert_eq!(f4_out["cbCalledBogus"], json!(0), "{mode}: {f4_out}");
            assert!(
                f4_out["bogusErr"]
                    .as_str()
                    .unwrap_or("")
                    .contains("bogus_tag"),
                "{mode}: unknown tag with matching prefix must be rejected: {f4_out}"
            );
            assert_eq!(
                f4_out["unrelatedOk"],
                json!(true),
                "{mode}: unrelated root's scripts must be ignored: {f4_out}"
            );
        }

        // 5. Finding 4 per-actor tx_id consistency check:
        //    - Reject inconsistent tx_id within one relay_batch
        //    - Accept two independent writers with equal local tx_id: 1 across relay_batch 1 and 2!
        let mut tw_bundle = compile_wasm(
            two_writer_source,
            &two_writer_policy,
            Profile::Legacy,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: true,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        attach_validated_wasm_runtimes(&mut tw_bundle);
        let tw_ssr = Arc::new(SsrBundle::from_wasm_bundle(&tw_bundle).unwrap());
        let mut tw_html = Vec::new();
        let mut tw_actor = InProcessActorEngine::new();
        let mut tw_broker = InProcessBrokerEngine::new();
        let _ = stream_page(
            &tw_ssr,
            &SsrRequest::new("/", "").with_page_options(SsrPageOptions {
                autostart: false,
                ..SsrPageOptions::default()
            }),
            &mut tw_actor,
            &mut tw_broker,
            Arc::new(OkPingTransport),
            &mut tw_html,
        )?;
        let tw_listener = TcpListener::bind(("127.0.0.1", 0))?;
        let tw_port = tw_listener.local_addr()?.port();
        let tw_stop = Arc::new(AtomicBool::new(false));
        let tw_stop_bg = Arc::clone(&tw_stop);
        let tw_bundle_bg = Arc::clone(&tw_ssr);
        let tw_html_bg = Arc::new(tw_html);
        thread::spawn(move || {
            for stream in tw_listener.incoming() {
                if tw_stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { break };
                let b = Arc::clone(&tw_bundle_bg);
                let h = Arc::clone(&tw_html_bg);
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut head = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        let Ok(n) = stream.read(&mut buf) else { return };
                        if n == 0 {
                            return;
                        }
                        head.extend_from_slice(&buf[..n]);
                    }
                    let req_str = String::from_utf8_lossy(&head);
                    let path = req_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, mime, body): (&str, &str, Vec<u8>) = if path == "/" {
                        ("200 OK", "text/html; charset=utf-8", (*h).clone())
                    } else if path == "/dom-shell.mjs" {
                        (
                            "200 OK",
                            "text/javascript; charset=utf-8",
                            b.dom_shell_mjs.as_bytes().to_vec(),
                        )
                    } else if path == "/stream-swap.mjs" {
                        (
                            "200 OK",
                            "text/javascript; charset=utf-8",
                            b.stream_swap_mjs
                                .as_deref()
                                .unwrap_or("")
                                .as_bytes()
                                .to_vec(),
                        )
                    } else if path == "/app.css" {
                        (
                            "200 OK",
                            "text/css; charset=utf-8",
                            b.app_css.as_bytes().to_vec(),
                        )
                    } else if path == "/manifest.json" {
                        (
                            "200 OK",
                            "application/json; charset=utf-8",
                            b.manifest_json.as_bytes().to_vec(),
                        )
                    } else if let Some(name) = path.strip_prefix('/')
                        && let Some(bytes) = b.wasm_files.get(name)
                    {
                        ("200 OK", "application/wasm", bytes.clone())
                    } else if let Some(name) = path.strip_prefix('/')
                        && let Some(asset) = b.assets.get(name)
                    {
                        ("200 OK", asset.mime.as_str(), asset.bytes.clone())
                    } else {
                        ("404 Not Found", "text/plain", b"Not found".to_vec())
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                        body.len(),
                        b.csp
                    );
                    let _ = stream.write_all(&body);
                });
            }
        });

        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{tw_port}/") }),
        )?;
        wait_until(
            &mut cdp,
            "document.readyState === 'complete' && Boolean(document.querySelector('#app .rd'))",
            "two-writer page load",
        )?;
        let tx_out = cdp.eval_promise(
            r#"(async () => {
                const mod = await import('/dom-shell.mjs');
                const root = document.getElementById('app');
                const dp = (root.dataset && root.dataset.wodgetDomPrefix) || '';
                // Clear SSR-emitted replay scripts so a0 & a1 are omitted (sparse history) and a2 is controlled by this test.
                for (const el of document.querySelectorAll('script[data-wodget-replay]')) el.remove();

                // A. Inconsistent tx_id within ONE relay_batch -> MUST reject BEFORE confirmReplay!
                const bad = document.createElement('script');
                bad.type = 'application/wodget-replay+json';
                bad.setAttribute('data-wodget-replay', 'a2');
                if (dp) bad.setAttribute('data-wodget-prefix', dp);
                bad.textContent = JSON.stringify({
                    schema_version: 1,
                    actor_idx: 2,
                    actor_name: 'reader',
                    store_updates: [
                        { kind: 'store_update', store: 'Shared', field: 'a', relay_seq: 1, value_json: '"x"', tx_id: 1, relay_batch: 1 },
                        { kind: 'store_update', store: 'Shared', field: 'b', relay_seq: 2, value_json: '"y"', tx_id: 2, relay_batch: 1 },
                    ],
                    store_revisions: { 'Shared.a': 1, 'Shared.b': 2 },
                    entries: [],
                });
                document.body.appendChild(bad);
                let badCb = 0;
                let badErr = null;
                try {
                    const hBad = await mod.mount(root, {
                        config: './manifest.json',
                        confirmReplay: () => { badCb += 1; return true; },
                    });
                    hBad.unmount();
                } catch (e) {
                    badErr = String(e && e.message || e);
                }
                bad.remove();

                // B. Two independent writers with equal local tx_id=1 across distinct relay_batch=1 and relay_batch=2
                //    + sparse actor histories (a0 and a1 omitted!) -> MUST SUCCEED!
                root.querySelector('.rd').textContent = 'w1:w2';
                const good = document.createElement('script');
                good.type = 'application/wodget-replay+json';
                good.setAttribute('data-wodget-replay', 'a2');
                if (dp) good.setAttribute('data-wodget-prefix', dp);
                good.textContent = JSON.stringify({
                    schema_version: 1,
                    actor_idx: 2,
                    actor_name: 'reader',
                    store_updates: [
                        { kind: 'store_update', store: 'Shared', field: 'a', relay_seq: 1, value_json: '"w1"', tx_id: 1, relay_batch: 1 },
                        { kind: 'store_update', store: 'Shared', field: 'b', relay_seq: 2, value_json: '"w2"', tx_id: 1, relay_batch: 2 },
                    ],
                    store_revisions: { 'Shared.a': 1, 'Shared.b': 2 },
                    entries: [],
                });
                document.body.appendChild(good);
                let goodReceiptLen = 0;
                const h = await mod.mount(root, {
                    config: './manifest.json',
                    confirmReplay: (r) => { goodReceiptLen = r.consumed.length; return true; },
                });
                const rdText = root.querySelector('.rd')?.textContent;
                const hydrated = h.getStats().hydrated;
                h.unmount();
                good.remove();
                return { badCb, badErr, goodReceiptLen, rdText, hydrated };
            })()"#,
        )?;
        tw_stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", tw_port));

        assert_eq!(tx_out["badCb"], json!(0), "{tx_out}");
        assert!(
            tx_out["badErr"]
                .as_str()
                .unwrap_or("")
                .contains("inconsistent tx_id within relay_batch"),
            "inconsistent tx_id inside one relay_batch must fail closed: {tx_out}"
        );
        assert_eq!(tx_out["goodReceiptLen"], json!(2), "{tx_out}");
        assert_eq!(tx_out["rdText"], json!("w1:w2"), "{tx_out}");
        assert_eq!(tx_out["hydrated"], json!(true), "{tx_out}");

        Ok(())
    })();

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("Finding 3 & 4 Chromium test failed: {err}");
    }
}

/// Real Chromium regression test for Round-2 Finding 4 (WASM byte ownership under
/// custom transport reused buffers, inline mutated buffers, and verified module
/// cache hits/misses for actor & broker) and Finding 5 (render/commit boundary
/// instrumentation and shell + per-actor effect-mapping accounting).
#[test]
#[ignore = "requires real Chromium and built release WASM runtimes"]
fn real_chromium_r2_finding4_and_finding5_wasm_ownership_and_render_mapping_diagnostics() {
    let browser_bin = find_browser();
    let policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": { "Shared": { "fields": { "count": "number" } } },
  "capabilities": {
    "set_count": { "store": "Shared", "field": "count" }
  },
  "operations": {},
  "providers": {},
  "records": {},
  "actors": {
    "writer": { "reads": ["Shared"], "uses": ["set_count"] },
    "reader": { "reads": ["Shared"], "uses": [] }
  }
}"#,
    )
    .unwrap();
    let src = r#"
app "R2 F4 F5 Ownership And Render" {
  layout workspace;
  data Shared { count: number = 0; }
  capability set_count writes Shared.count;
  actor writer {
    reads Shared;
    uses set_count;
    action bump() {
      invoke set_count(Shared.count + 1);
    }
    view {
      <div><button class="bump-btn" on:click={bump}>{"Bump"}</button></div>
    }
  }
  actor reader {
    reads Shared;
    view {
      <div><span class="rd-count">{text(Shared.count)}</span></div>
    }
  }
}
"#;
    let mut bundle = compile_wasm(
        src,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile F4/F5 bundle");
    attach_validated_wasm_runtimes(&mut bundle);

    let work_dir = unique_temp_dir("wodget-r2-f4-f5-browser");
    let bundle_dir = work_dir.join("bundle");
    bundle.write_to(&bundle_dir).expect("write bundle");

    let mut files: BTreeMap<String, (Vec<u8>, &'static str)> = BTreeMap::new();
    files.insert(
        "/index.html".to_owned(),
        (
            b"<!doctype html><html><body><div id=\"app1\"></div><div id=\"app2\"></div><div id=\"app3\"></div></body></html>".to_vec(),
            "text/html; charset=utf-8",
        ),
    );
    files.insert(
        "/manifest.json".to_owned(),
        (
            bundle.manifest_json.as_bytes().to_vec(),
            "application/json; charset=utf-8",
        ),
    );
    files.insert(
        "/dom-shell.mjs".to_owned(),
        (
            bundle.dom_shell_mjs.as_bytes().to_vec(),
            "text/javascript; charset=utf-8",
        ),
    );
    for (rel, bytes) in &bundle.binary_files {
        let mime = if rel.ends_with(".wasm") {
            "application/wasm"
        } else {
            "application/octet-stream"
        };
        files.insert(format!("/{rel}"), (bytes.clone(), mime));
    }
    let files_arc = Arc::new(files);
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                continue;
            };
            let f = Arc::clone(&files_arc);
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf) else {
                    return;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let raw_path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let path = raw_path.split('?').next().unwrap_or("/");
                if let Some((body, mime)) = f.get(path) {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(body);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            });
        }
    });

    let profile_dir = work_dir.join("chrome-profile");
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
    let res: Result<(), Box<dyn std::error::Error>> = (|| {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Page.enable", json!({}))?;
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{port}/index.html") }),
        )?;
        wait_until(
            &mut cdp,
            "document.readyState === 'complete' && Boolean(document.getElementById('app1'))",
            "F4/F5 page load",
        )?;

        let out = cdp.eval_promise(
            r#"(async () => {
                const mod = await import('/dom-shell.mjs');
                const manifest = await (await fetch('/manifest.json')).json();
                const origCompile = WebAssembly.compile.bind(WebAssembly);
                let compileCalls = 0;
                WebAssembly.compile = async (...args) => {
                    compileCalls += 1;
                    return origCompile(...args);
                };

                // 1. Custom transport returning an EXACT mutable ArrayBuffer that the
                //    transport poisons the instant `crypto.subtle.digest` starts (classic
                //    TOCTOU race between delivery, SHA-256 verification, and WebAssembly.compile!).
                const pendingPoisons = [];
                const origDigest = crypto.subtle.digest.bind(crypto.subtle);
                crypto.subtle.digest = async (...args) => {
                    while (pendingPoisons.length > 0) {
                        const buf = pendingPoisons.pop();
                        new Uint8Array(buf).fill(0xEE);
                    }
                    return origDigest(...args);
                };
                const toctouTransport = {
                    async fetch(url, init) {
                        const real = await fetch(url, init);
                        if (!url.endsWith('.wasm')) return real;
                        const realBytes = new Uint8Array(await real.arrayBuffer());
                        const exactRef = new ArrayBuffer(realBytes.byteLength);
                        new Uint8Array(exactRef).set(realBytes);
                        return {
                            ok: true,
                            status: 200,
                            headers: real.headers,
                            async arrayBuffer() {
                                // Poison exactRef as soon as async SHA-256 begins!
                                // Because loadVerifiedWasmModule copies custom-transport buffers
                                // into private storage BEFORE digest/compile, verification and
                                // WebAssembly.compile still observe the exact private snapshot!
                                pendingPoisons.push(exactRef);
                                return exactRef;
                            },
                        };
                    },
                };

                const commits = [];
                const r1 = document.getElementById('app1');
                const h1 = await mod.mount(r1, {
                    config: manifest,
                    transport: toctouTransport,
                    onFrameCommit: (ev) => commits.push(ev),
                });
                const compilesAfterMount1 = compileCalls;
                const s1Before = h1.getStats();
                r1.querySelector('.bump-btn').click();
                const s1After = h1.getStats();
                const rd1Text = r1.querySelector('.rd-count')?.textContent;

                // 2. Second mount with inline Uint8Array mutated synchronously after mount() starts
                //    + hits verified compiledWasmModuleCache (0 additional WebAssembly.compile calls!).
                const brokerRaw = new Uint8Array(await (await fetch(manifest.runtime.broker_wasm)).arrayBuffer());
                const r2 = document.getElementById('app2');
                const mount2Promise = mod.mount(r2, {
                    config: manifest,
                    brokerWasm: brokerRaw,
                });
                brokerRaw.fill(0xAA);
                const h2 = await mount2Promise;
                const compilesAfterMount2 = compileCalls;
                const rd2Text = r2.querySelector('.rd-count')?.textContent;

                h1.unmount();
                h2.unmount();
                const s1Disposed = h1.getStats();
                WebAssembly.compile = origCompile;
                crypto.subtle.digest = origDigest;

                return {
                    compilesAfterMount1,
                    compilesAfterMount2,
                    rd1Text,
                    rd2Text,
                    commitsCount: commits.length,
                    s1BeforeDomCommits: s1Before.domCommitCount,
                    s1AfterDomCommits: s1After.domCommitCount,
                    s1AfterRenders: s1After.rendersTotal,
                    s1AfterTerminalMappings: s1After.terminalEffectMappings,
                    s1AfterOrphanedLocal: s1After.orphanedLocalMappings,
                    s1DisposedTerminalMappings: s1Disposed.terminalEffectMappings,
                    s1DisposedActiveMappings: s1Disposed.activeEffectMappings,
                    s1DisposedLocalMappings: s1Disposed.localToShellMappings,
                };
            })()"#,
        )?;

        assert_eq!(out["rd1Text"], json!("1"), "mount1 relay failed: {out}");
        assert_eq!(
            out["rd2Text"],
            json!("0"),
            "mount2 must have fresh isolated state: {out}"
        );
        assert_eq!(
            out["compilesAfterMount1"],
            json!(2),
            "mount1 must compile exactly 2 distinct verified modules (actor core + broker): {out}"
        );
        assert_eq!(
            out["compilesAfterMount2"],
            json!(2),
            "mount2 must hit verified compiled module cache (0 extra compiles): {out}"
        );
        assert!(
            out["s1AfterDomCommits"].as_u64().unwrap_or(0)
                > out["s1BeforeDomCommits"].as_u64().unwrap_or(0),
            "Finding 5: domCommitCount must increment on live interaction commit: {out}"
        );
        assert!(
            out["commitsCount"].as_u64().unwrap_or(0) >= 3,
            "Finding 5: onFrameCommit hook must observe mount + bump + relay commits: {out}"
        );
        assert_eq!(out["s1AfterTerminalMappings"], json!(0), "{out}");
        assert_eq!(out["s1AfterOrphanedLocal"], json!(0), "{out}");
        assert_eq!(out["s1DisposedTerminalMappings"], json!(0), "{out}");
        assert_eq!(out["s1DisposedActiveMappings"], json!(0), "{out}");
        assert_eq!(out["s1DisposedLocalMappings"], json!(0), "{out}");

        Ok(())
    })();

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", port));
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = res {
        panic!("Round-2 Finding 4 & 5 Chromium test failed: {err}");
    }
}
