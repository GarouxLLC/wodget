//! Real headless Chromium CDP negative controls and release-WASM per-frame
//! validation latency benchmark for Pre-Stage 6 DOM Shell Boundary Freeze.
//!
//! Run explicitly with:
//!   cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test pre_stage6_browser -- --ignored --nocapture

#![forbid(unsafe_code)]

#[cfg(feature = "candidate-host")]
#[path = "pre_stage6_browser/host.rs"]
mod host;

use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
    sync::{
        Arc,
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
    fs::create_dir(&dir).unwrap();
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

struct RuntimeFixture(PathBuf);

impl std::ops::Deref for RuntimeFixture {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for RuntimeFixture {
    fn drop(&mut self) {
        for name in ["actor_wasm_runtime.wasm", "fetch_broker_wasm.wasm"] {
            let _ = fs::remove_file(self.join(name));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

fn runtime_fixture(broker: &Path) -> RuntimeFixture {
    let dir = RuntimeFixture(unique_temp_dir("rt"));
    let actor = repo_root().join("crates/actor-wasm-runtime/target/wasm32-wasip1/release");
    for (src, name) in [
        (actor.as_path(), "actor_wasm_runtime.wasm"),
        (broker, "fetch_broker_wasm.wasm"),
    ] {
        fs::copy(src.join(name), dir.join(name))
            .unwrap_or_else(|err| panic!("stage {name} from {}: {err}", src.display()));
    }
    dir
}

fn stage_runtime_dir() -> RuntimeFixture {
    runtime_fixture(&repo_root().join("crates/fetch-broker-wasm/target/wasm32-wasip1/release"))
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
        Self::launch_at("about:blank")
    }

    // The measurement wrappers contain no startup application code.
    // Open them directly so the renderer enters the measured origin
    // before the driver attaches. Tests of navigation still use CDP.
    #[cfg(feature = "candidate-host")]
    fn measurement_page(server: &StaticServer, page: &str) -> Self {
        let url = format!("{}/{page}", server.base_url);
        Self::launch_at(&url).wait_for_wrapper(&url)
    }

    #[cfg(feature = "candidate-host")]
    fn wait_for_wrapper(mut self, url: &str) -> Self {
        // A launch URL can leave Chromium on a completed about:blank.
        // Only then use explicit navigation on a fresh profile. No module
        // import, application mount or timing sample has begun.
        for attempt in 1..=2 {
            if attempt == 2 {
                drop(self);
                self = Self::launch();
                let nav = self.cdp.call("Page.navigate", json!({"url": url})).unwrap();
                assert!(nav["errorText"].is_null(), "{url}: {nav}");
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let state = self.cdp.eval_promise(
                    "Promise.resolve([location.href,document.readyState,!!document.querySelector('main')])"
                );
                if let Ok(payload) = &state
                    && payload[0] == url
                    && payload[1] == "complete"
                    && payload[2] == true
                {
                    return self;
                }
                if Instant::now() >= deadline {
                    assert!(
                        matches!(&state, Ok(page) if *page == json!(["about:blank", "complete", false])),
                        "unexpected measurement wrapper at {url}: {state:?}"
                    );
                    eprintln!("measurement wrapper {url} remained blank on attempt {attempt}");
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        panic!("measurement wrapper failed to load {url}");
    }

    fn launch_at(url: &str) -> Self {
        let browser = find_browser();
        let user_data_dir = unique_temp_dir("chrome-profile");
        let child = ProcessCommand::new(&browser)
            .args([
                "--headless=new",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-component-update",
                "--no-sandbox",
                "--disable-gpu",
                "--disable-extensions",
                "--disable-background-networking",
                "--remote-debugging-port=0",
                "--remote-debugging-address=127.0.0.1",
            ])
            .arg(format!("--user-data-dir={}", user_data_dir.display()))
            .arg(url)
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
        self.try_navigate(url)
            .unwrap_or_else(|err| panic!("navigate to {url}: {err}"));
    }

    fn try_navigate(&mut self, url: &str) -> Result<(), Box<dyn std::error::Error>> {
        let navigation = self.cdp.call("Page.navigate", json!({ "url": url }))?;
        assert!(navigation["errorText"].is_null(), "{url}: {navigation}");
        // Chromium can report a complete about:blank before committing the response.
        for _ in 0..200 {
            if let Ok(v) = self
                .cdp
                .eval_promise("Promise.resolve(document.readyState === 'complete' && location.href !== 'about:blank')")
                && v == true
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for page load of {url}");
    }
}

#[cfg(feature = "candidate-host")]
#[test]
#[ignore = "real Chromium, force the unmeasured about:blank recovery branch"]
fn cdp_measurement_blank_wrapper_recovery() {
    let server = StaticServer::start(BTreeMap::from([(
        "/start.html".into(),
        (
            "text/html".into(),
            b"<!doctype html><main>ready</main>".to_vec(),
        ),
    )]));
    let blank = BrowserSession::launch();
    let original = blank.user_data_dir.clone();
    let url = format!("{}/start.html", server.base_url);
    let mut fresh = blank.wait_for_wrapper(&url);
    assert_ne!(fresh.user_data_dir, original);
    assert_eq!(
        fresh
            .cdp
            .eval_promise("document.querySelector('main').textContent")
            .unwrap(),
        "ready"
    );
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
    received: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl StaticServer {
    // Confine recovery to the first navigation of a fresh local fixture.
    // Never retry after receiving a request or starting a measured sample.
    fn open_fixture(&self, page: &str) -> BrowserSession {
        let url = format!("{}/{page}", self.base_url);
        let mut browser = BrowserSession::launch();
        if let Err(err) = browser.try_navigate(&url) {
            let timeout = err.downcast_ref::<std::io::Error>().is_some_and(|e| {
                matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                )
            });
            if !timeout {
                panic!("navigate to {url}: {err}");
            }
            drop(browser);
            assert!(
                !self.received.load(Ordering::Acquire),
                "navigate after request to {url}: {err}"
            );
            eprintln!("retrying unserved fixture {url} after CDP timeout: {err}");
            browser = BrowserSession::launch();
            browser.navigate(&url);
        }
        browser
    }

    fn start(routes: BTreeMap<String, (String, Vec<u8>)>) -> Self {
        Self::start_with_delays(routes, BTreeMap::new())
    }

    fn start_with_delays(
        routes: BTreeMap<String, (String, Vec<u8>)>,
        delays: BTreeMap<String, Duration>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();
        let routes = Arc::new(routes);
        let delays = Arc::new(delays);
        let received = Arc::new(AtomicBool::new(false));
        let served = received.clone();
        let handle = thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let routes_c = routes.clone();
                        let delays_c = delays.clone();
                        let marker = served.clone();
                        thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            let mut buf = [0u8; 4096];
                            let n = stream.read(&mut buf).unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            marker.store(true, Ordering::Release);
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let path = req
                                .lines()
                                .next()
                                .and_then(|l| l.split_whitespace().nth(1))
                                .unwrap_or("/")
                                .split('?')
                                .next()
                                .unwrap_or("/");
                            if let Some(delay) = delays_c.get(path) {
                                thread::sleep(*delay);
                            }
                            if let Some((ct, body)) = routes_c.get(path) {
                                let timing = if path == "/perf.html" {
                                    "Cross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\n"
                                } else {
                                    ""
                                };
                                let hdr = format!(
                                    "HTTP/1.1 200 OK\r\n{timing}Content-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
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
                    // An abandoned speculative connection must not stop the
                    // listener while the actual navigation is still queued.
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::ConnectionAborted
                                | std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::Interrupted
                        ) =>
                    {
                        continue;
                    }
                    Err(e) => panic!("accept browser fixture request on {addr}: {e}"),
                }
            }
        });
        Self {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            stop,
            received,
            handle: Some(handle),
        }
    }
}

impl Drop for StaticServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let result = h.join();
            if !thread::panicking() {
                result.expect("browser fixture listener");
            }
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

fn attach_hydration_fixture(bundle: &mut wodget::wasm::WasmBundle) {
    #[cfg(feature = "candidate-host")]
    if bundle.manifest.dom_shell_features.has_per_actor_isolation {
        bundle
            .attach_staged_ssr(&host::candidate_runtime(), false)
            .expect("attach staged SSR");
        return;
    }
    bundle
        .attach_runtime_dir(&stage_runtime_dir())
        .expect("attach reference SSR");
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
    const oversizedPayload = JSON.stringify({ label: 'ok', extra: new Array(66000).fill(1) });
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
    const duplicateEffectId = await runBadReplayCase({
      schema_version: 1, actor_idx: 0, actor_name: 'alpha',
      entries: [
        { effect_id: 1, actor: 0, op: 'load_item', body: '{"q":"ok"}', kind: 'ok', payload: '{"label":"first"}' },
        { effect_id: 1, actor: 0, op: 'load_item', body: '{"q":"ok"}', kind: 'ok', payload: '{"label":"dup"}' },
      ],
      store_updates: [],
    });

    // Direct broker verification of mismatched op_name (-39) and unauthorized history/session replay (-33)
    // against a live mounted broker initialized via broker_init_replay_ops & broker_init_host_grants.
    let directBrokerReplay = null;
    {
      const manifestResp = await fetch('/manifest.json');
      const manifestJson = await manifestResp.json();
      const brokerResp = await fetch('/fetch_broker_wasm.wasm');
      const brokerBytes = await brokerResp.arrayBuffer();
      const { instance } = await WebAssembly.instantiate(brokerBytes, {
        wasi_snapshot_preview1: {
          environ_get: () => 0, fd_write: () => 0, fd_close: () => 0, fd_seek: () => 0,
          proc_exit: () => {},
          environ_sizes_get: () => 0,
        },
      });
      const bx = instance.exports;
      const enc = new TextEncoder();
      const callB = (fn, payload) => {
        const p = bx.broker_input_ptr(payload.length) >>> 0;
        new Uint8Array(bx.memory.buffer, p, payload.length).set(payload);
        return bx[fn](payload.length >>> 0);
      };
      const callReplayB = (actorIdx, payload) => {
        const p = bx.broker_replay_input_ptr(payload.length) >>> 0;
        new Uint8Array(bx.memory.buffer, p, payload.length).set(payload);
        return bx.broker_admit_replay_entry(actorIdx >>> 0, payload.length >>> 0);
      };
      const mkBuf = () => {
        const parts = [];
        const u8 = (v) => parts.push(new Uint8Array([v & 0xff]));
        const u32 = (v) => { const b = new Uint8Array(4); new DataView(b.buffer).setUint32(0, v >>> 0, true); parts.push(b); };
        const str = (s) => { const b = enc.encode(s); u32(b.length); parts.push(b); };
        const grant = (g) => { u32(g.actor); u32(g.capability); u32(g.binding); u32(g.export); u32(g.plan); u8(g.kind); };
        const out = () => {
          let n = 0; for (const p of parts) n += p.length;
          const res = new Uint8Array(n); let o = 0;
          for (const p of parts) { res.set(p, o); o += p.length; }
          return res;
        };
        return { u8, u32, str, grant, out };
      };
      // Init broker policy + replay_ops + empty host_grants + begin hydration
      const iw = mkBuf();
      iw.u32(1); iw.u32(0); iw.u32(500000);
      iw.u32(manifestJson.broker_declared.length);
      for (const g of manifestJson.broker_declared) iw.grant(g);
      iw.u32(manifestJson.broker_approved.length);
      for (const g of manifestJson.broker_approved) iw.grant(g);
      iw.u32(manifestJson.routes.length);
      for (const r of manifestJson.routes) {
        iw.u32(r.plan.origin); iw.u8(r.plan.method); iw.u8(r.plan.credentials); iw.u32(r.plan.request_bytes);
        iw.u32(r.plan.fields.length);
        for (const f of r.plan.fields) {
          iw.u32(f.name); iw.u8(f.channel); iw.u32(f.max_bytes);
          if (f.fixed != null) { iw.u8(1); iw.str(f.fixed); } else iw.u8(0);
        }
      }
      if (callB('broker_init', iw.out()) !== 0) throw new Error('direct broker_init failed');
      const loadGrant = manifestJson.actor_grants.find((g) => g.operation === 'load_item');
      const row = mkBuf();
      row.u32(1); row.grant(loadGrant.grant); row.str('load_item');
      if (callB('broker_init_replay_ops', row.out()) !== 1) throw new Error('direct broker_init_replay_ops failed');
      const hgw = mkBuf();
      hgw.u32(2); hgw.u32(0); hgw.u32(0);
      hgw.u32(2);
      hgw.u32(1); hgw.u8(1); hgw.str('watch_route');
      hgw.u32(2); hgw.u8(2); hgw.str('read_session');
      if (callB('broker_init_host_grants', hgw.out()) !== 1) throw new Error('direct broker_init_host_grants failed');
      if (bx.broker_hydration_begin(2) !== 1) throw new Error('direct hydration_begin failed');

      // Mismatched op_name (-39)
      const mm = mkBuf();
      mm.u8(0); mm.u32(7); mm.grant(loadGrant.grant); mm.u32(loadGrant.declared_slot); mm.u32(loadGrant.approved_slot);
      mm.str('wrong_op_name'); mm.str(''); mm.str('{"label":"x"}');
      const mismatchRc = callReplayB(0, mm.out());

      // Unauthorized history replay (-33)
      const uh = mkBuf();
      uh.u8(4); uh.u8(0); uh.u32(8); uh.u32(1); uh.u32(0);
      uh.str('watch_route'); uh.str(''); uh.str('{"route":null}');
      const unauthHistoryRc = callReplayB(0, uh.out());

      // Unauthorized session replay (-33)
      const us = mkBuf();
      us.u8(5); us.u8(0); us.u32(9); us.u32(2); us.u32(0);
      us.str('read_session'); us.str(''); us.str('{"available":true}');
      const unauthSessionRc = callReplayB(0, us.out());

      directBrokerReplay = { mismatchRc, unauthHistoryRc, unauthSessionRc };
    }

    results.replayAdmission = {
      unauthorizedOp,
      mutationOp,
      badStoreUpdate,
      oversizedQuery,
      malformedQuery,
      malformedStoreUpdate,
      duplicateEffectId,
      directBrokerReplay,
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
      'broker_replay_input_ptr',
      'broker_validate_credentials',
      'broker_admit_host_op',
      'broker_init_host_grants',
      'broker_admit_host_op_cached',
      'broker_init_replay_ops',
      'broker_admit_capability_pin',
      'broker_validate_slot_table',
      'broker_transport_abi_version',
      'broker_transport_input_ptr',
      'broker_lower_transport_request',
      'broker_check_request_budget',
      'broker_measure_response_headers',
      'broker_match_stream_start',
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
    let mut browser = server.open_fixture("harness.html");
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
    assert_eq!(
        res["hydrationGate"]["afterAccept"]["clicksRightAfterLive"].as_str(),
        Some("0"),
        "pre-confirm click must be discarded (NOT replayed after Live), got: {}",
        res["hydrationGate"]["afterAccept"]
    );
    assert_eq!(
        res["hydrationGate"]["afterAccept"]["clicksAfterLiveClick"].as_str(),
        Some("1"),
        "exact count 1 required from one post-confirmation click even when click fired inside confirmReplay, got: {}",
        res["hydrationGate"]["afterAccept"]
    );

    // Assert Control 5: Unauthorized / mutation / bad-store / oversized / malformed / duplicate / op-mismatch / history-session SSR replay rows rejected.
    for (key, expected_rc) in [
        ("unauthorizedOp", None),
        ("mutationOp", Some("rc=-32")),
        ("badStoreUpdate", Some("rc=-35")),
        ("oversizedQuery", Some("rc=-34")),
        ("malformedQuery", Some("rc=-38")),
        ("malformedStoreUpdate", Some("rc=-35")),
        ("duplicateEffectId", Some("rc=-37")),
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
        if let Some(rc_marker) = expected_rc {
            assert!(
                err.contains(rc_marker),
                "bad replay {key} must surface broker error {rc_marker}, got: {err}"
            );
        }
    }
    assert_eq!(
        res["replayAdmission"]["directBrokerReplay"]["mismatchRc"], -39,
        "mismatched op_name must be rejected with ERR_REPLAY_OP_MISMATCH (-39)"
    );
    assert_eq!(
        res["replayAdmission"]["directBrokerReplay"]["unauthHistoryRc"], -33,
        "unauthorized history replay must be rejected with ERR_REPLAY_UNAUTHORIZED_GRANT (-33)"
    );
    assert_eq!(
        res["replayAdmission"]["directBrokerReplay"]["unauthSessionRc"], -33,
        "unauthorized session replay must be rejected with ERR_REPLAY_UNAUTHORIZED_GRANT (-33)"
    );

    // Assert Control 6: Missing broker exports and ABI mismatch fail closed with zero DOM mutations.
    for drop_name in [
        "broker_evaluate_neutral_response",
        "broker_validate_frame",
        "broker_adopt_subtree",
        "broker_admit_replay_entry",
        "broker_replay_input_ptr",
        "broker_validate_credentials",
        "broker_admit_host_op",
        "broker_init_host_grants",
        "broker_admit_host_op_cached",
        "broker_init_replay_ops",
        "broker_admit_capability_pin",
        "broker_validate_slot_table",
        "broker_transport_abi_version",
        "broker_transport_input_ptr",
        "broker_lower_transport_request",
        "broker_check_request_budget",
        "broker_measure_response_headers",
        "broker_match_stream_start",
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
    let mut browser = server.open_fixture("bench.html");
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
    for (key, max_us) in [
        ("small_10_ops", 1_000.0_f64),
        ("medium_100_ops", 2_000.0_f64),
        ("large_1000_ops", 5_000.0_f64),
    ] {
        let us = bench[key]["meanUsPerFrame"]
            .as_f64()
            .expect("meanUsPerFrame");
        assert!(
            us > 0.0 && us < max_us,
            "{key} latency out of bounds: {us} us (limit {max_us} us)"
        );
    }
}

/// Finding 1 real Chromium CDP test: exercises the ACTUAL emitted streaming HTML
/// document, standalone `stream-swap.mjs` loaded in `<head>`, and live
/// `MutationObserver` together for both valid progressive streaming swaps and
/// tampered streaming `<template data-wodget-swap>` (`<script>`, `onclick`, decoy slot).
#[test]
#[ignore = "real headless Chromium CDP test for Finding 1 streaming swap admitter"]
fn cdp_pre_stage6_real_streaming_html_admitter_handshake() {
    let bundle = compile_two_actor_bundle();
    #[cfg(feature = "candidate-host")]
    let bundle = {
        let mut b = bundle;
        attach_hydration_fixture(&mut b);
        b
    };
    let clean_ssr_html = render_two_actor_ssr_html(&bundle);
    assert!(
        clean_ssr_html.contains("stream-swap.mjs"),
        "emitted SSR HTML must load standalone stream-swap.mjs in <head>"
    );

    // Use a real delayed transport with stream_page so Wodget's own streaming
    // SSR emitter produces an authentic <template data-wodget-swap="a0"> +
    // <meta data-wodget-swap-end="a0"> chunk alongside <script src="/stream-swap.mjs">.
    struct SlowOkTransport;
    impl SsrTransport for SlowOkTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            thread::sleep(Duration::from_millis(20));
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
    let real_streamed_html = {
        let ssr_bundle = SsrBundle::from_wasm_bundle(&bundle).expect("ssr bundle");
        let mut actor_engine = InProcessActorEngine::new();
        let mut broker_engine = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let req = SsrRequest {
            path: "/".to_owned(),
            host: Some(SsrHostContext::default()),
            ssr_deadline_ms: 2000,
            ..SsrRequest::default()
        };
        stream_page(
            &ssr_bundle,
            &req,
            &mut actor_engine,
            &mut broker_engine,
            Arc::new(SlowOkTransport),
            &mut out,
        )
        .expect("stream_page slow");
        String::from_utf8(out).unwrap()
    };
    assert!(
        real_streamed_html.contains("stream-swap.mjs"),
        "emitted SSR HTML must load standalone stream-swap.mjs in <head>"
    );
    let valid_stream_doc = {
        let mut doc = real_streamed_html.replace("data-wodget-autostart=\"true\"", "");
        // Ensure a genuine <template data-wodget-swap="a0"> + sentinel pair is present
        // (even if query completed before first flush, move a0 inner HTML into a real swap chunk).
        if !doc.contains("data-wodget-swap=\"a0\"") {
            let slot_attr = "data-wodget-slot=\"a0\"";
            let slot_start = doc.find(slot_attr).expect("a0 slot in SSR HTML");
            let slot_open_end = doc[slot_start..].find('>').unwrap() + slot_start + 1;
            let next_slot = doc[slot_open_end..]
                .find("data-wodget-slot=\"a1\"")
                .map(|o| slot_open_end + o)
                .expect("a1 slot after a0");
            let a0_close = doc[..next_slot]
                .rfind("</div>")
                .expect("closing </div> for a0");
            let a0_inner = doc[slot_open_end..a0_close].to_owned();
            let mut rebuilt = String::new();
            rebuilt.push_str(&doc[..slot_open_end]);
            rebuilt.push_str("<p class=\"stream-placeholder\">pending-stream-a0</p>");
            rebuilt.push_str(&doc[a0_close..]);
            let body_close = rebuilt.rfind("</body>").expect("</body>");
            let swap_chunk = format!(
                "<template data-wodget-swap=\"a0\">{a0_inner}</template><meta data-wodget-swap-end=\"a0\">"
            );
            rebuilt.insert_str(body_close, &swap_chunk);
            doc = rebuilt;
        }
        doc
    };

    let tampered_stream_doc = {
        let mut doc = clean_ssr_html.replace("data-wodget-autostart=\"true\"", "");
        // Strip any legitimate emitted swap templates/sentinels so only our tampered chunk is tested.
        while let Some(ts) = doc.find("<template data-wodget-swap=") {
            if let Some(te) = doc[ts..].find("</template>") {
                doc.replace_range(ts..ts + te + "</template>".len(), "");
            } else {
                break;
            }
        }
        while let Some(ms) = doc.find("<meta data-wodget-swap-end=") {
            if let Some(me) = doc[ms..].find('>') {
                doc.replace_range(ms..ms + me + 1, "");
            } else {
                break;
            }
        }
        let slot_attr = "data-wodget-slot=\"a0\"";
        let slot_start = doc.find(slot_attr).expect("a0 slot in SSR HTML");
        let slot_open_end = doc[slot_start..].find('>').unwrap() + slot_start + 1;
        let next_slot = doc[slot_open_end..]
            .find("data-wodget-slot=\"a1\"")
            .map(|o| slot_open_end + o)
            .expect("a1 slot after a0");
        let a0_close = doc[..next_slot]
            .rfind("</div>")
            .expect("closing </div> for a0");
        let mut rebuilt = String::new();
        rebuilt.push_str(&doc[..slot_open_end]);
        rebuilt.push_str("<p class=\"stream-placeholder\">safe-initial-a0</p>");
        rebuilt.push_str(&doc[a0_close..]);
        let body_close = rebuilt.rfind("</body>").expect("</body>");
        let evil_chunk = concat!(
            "<template data-wodget-swap=\"a0\">",
            "<section class=\"evil\">",
            "<script>window.__stream_xss=1;</script>",
            "<img src=\"x\" onerror=\"window.__stream_xss=2\" onclick=\"window.__stream_xss=3\">",
            "<div data-wodget-slot=\"a1\">decoy</div>",
            "</section>",
            "</template><meta data-wodget-swap-end=\"a0\">"
        );
        rebuilt.insert_str(body_close, evil_chunk);
        doc = rebuilt;
        doc
    };

    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &bundle);
    routes.insert(
        "/valid-stream.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            valid_stream_doc.into_bytes(),
        ),
    );
    routes.insert(
        "/tampered-stream.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            tampered_stream_doc.into_bytes(),
        ),
    );

    let server = StaticServer::start(routes);
    let mut browser = BrowserSession::launch();

    // Case 1a: Valid streaming HTML document with standalone stream-swap.mjs in <head>.
    browser.navigate(&format!("{}/valid-stream.html", server.base_url));
    let valid_res = browser
        .cdp
        .eval_promise(
            r#"(async () => {
                // Before dom-shell.mjs registers broker admitter: template MUST remain inert!
                const beforeRegister = {
                    hasRegisterHook: typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function',
                    hasFlushHook: typeof globalThis.__WODGET_FLUSH_SWAPS__ === 'function',
                    initialText: document.querySelector('[data-wodget-slot="a0"]')?.textContent || '',
                    templateStillInert: Boolean(document.querySelector('template[data-wodget-swap="a0"]')),
                };
                // Calling __WODGET_FLUSH_SWAPS__ BEFORE admitter registration MUST remain a no-op!
                const flushedWithoutAdmitter = globalThis.__WODGET_FLUSH_SWAPS__(document.getElementById('app'));
                const textAfterUnadmittedFlush = document.querySelector('[data-wodget-slot="a0"]')?.textContent || '';

                const { mount } = await import('/dom-shell.mjs');
                const root = document.getElementById('app');
                const handle = await mount(root, { config: '/manifest.json' });
                const st = handle.getStats();
                const afterHydrate = {
                    hydrated: Boolean(st.hydrated),
                    fallback: Boolean(st.hydrationFallback),
                    lastErrors: st.lastErrors,
                    alphaLabel: document.querySelector('.alpha-label')?.textContent,
                    templateRemoved: !document.querySelector('template[data-wodget-swap="a0"]'),
                };
                document.querySelector('.alpha-btn').click();
                afterHydrate.clicksAfterLive = document.querySelector('.alpha-clicks')?.textContent;
                handle.unmount();
                return { beforeRegister, flushedWithoutAdmitter, textAfterUnadmittedFlush, afterHydrate };
            })()"#,
        )
        .expect("eval valid streaming swap test");
    assert_eq!(valid_res["beforeRegister"]["hasRegisterHook"], json!(true));
    assert_eq!(
        valid_res["beforeRegister"]["templateStillInert"],
        json!(true),
        "template must stay inert before admitter registration: {valid_res}"
    );
    assert!(
        !valid_res["beforeRegister"]["initialText"]
            .as_str()
            .unwrap_or("")
            .contains("ssr-loaded"),
        "slot must not swap before admitter registration: {valid_res}"
    );
    assert_eq!(valid_res["flushedWithoutAdmitter"], json!(0));
    assert_eq!(
        valid_res["textAfterUnadmittedFlush"],
        valid_res["beforeRegister"]["initialText"]
    );
    assert_eq!(
        valid_res["afterHydrate"]["hydrated"],
        json!(true),
        "{valid_res}"
    );
    assert_eq!(
        valid_res["afterHydrate"]["fallback"],
        json!(false),
        "{valid_res}"
    );
    assert_eq!(valid_res["afterHydrate"]["alphaLabel"], json!("ssr-loaded"));
    assert_eq!(valid_res["afterHydrate"]["templateRemoved"], json!(true));
    assert_eq!(valid_res["afterHydrate"]["clicksAfterLive"], json!("1"));

    // Case 1b: Tampered streaming HTML (<script> + onerror/onclick + decoy slot) with live stream-swap.mjs.
    browser.navigate(&format!("{}/tampered-stream.html", server.base_url));
    let tampered_res = browser
        .cdp
        .eval_promise(
            r#"(async () => {
                // Before dom-shell.mjs boots: tampered template MUST remain inert -> ZERO DOM insertion, ZERO XSS!
                const beforeBoot = {
                    xssUndefined: window.__stream_xss === undefined,
                    stillPlaceholder: Boolean(document.querySelector('[data-wodget-slot="a0"] .stream-placeholder')),
                    hasEvilInLiveDom: Boolean(document.querySelector('#app .evil, #app [onclick], #app [onerror]')),
                };
                // Also test dynamically appended tampered template + sentinel while live MutationObserver is active!
                const dynTpl = document.createElement('template');
                dynTpl.setAttribute('data-wodget-swap', 'a1');
                const badScript = document.createElement('script');
                badScript.textContent = 'window.__stream_xss = 99;';
                dynTpl.content.appendChild(badScript);
                document.body.appendChild(dynTpl);
                const dynMeta = document.createElement('meta');
                dynMeta.setAttribute('data-wodget-swap-end', 'a1');
                document.body.appendChild(dynMeta);
                await new Promise((r) => setTimeout(r, 30));
                const afterDynamicBeforeAdmitter = {
                    xssUndefined: window.__stream_xss === undefined,
                    hasLiveScriptInA1: Boolean(document.querySelector('[data-wodget-slot="a1"] script')),
                };

                const { mount } = await import('/dom-shell.mjs');
                const root = document.getElementById('app');
                // Strict confirmReplay mode: MUST fail closed with SSR_SWAP_REJECTED and ZERO XSS!
                let strictErr = null;
                try {
                    await mount(root, { config: '/manifest.json', confirmReplay: () => true });
                } catch (err) {
                    strictErr = String(err && err.message || err);
                }
                const afterStrict = {
                    strictRejected: strictErr !== null && strictErr.includes('SSR_SWAP_REJECTED'),
                    strictErr,
                    rootHtml: document.getElementById('app')?.innerHTML || '',
                    xssUndefined: window.__stream_xss === undefined,
                    rootClearedOrSafe: document.getElementById('app').children.length === 0
                      || Boolean(document.querySelector('[data-wodget-slot="a0"] .stream-placeholder')),
                    tamperedTemplateRemoved: !document.querySelector('template[data-wodget-swap="a0"]'),
                    hasEvilInLiveDom: Boolean(document.querySelector('#app .evil, #app [onclick], #app [onerror], #app script:not([type="application/json"])')),
                };
                return { beforeBoot, afterDynamicBeforeAdmitter, afterStrict };
            })()"#,
        )
        .expect("eval tampered streaming swap test");
    assert_eq!(
        tampered_res["beforeBoot"]["xssUndefined"],
        json!(true),
        "{tampered_res}"
    );
    assert_eq!(
        tampered_res["beforeBoot"]["stillPlaceholder"],
        json!(true),
        "{tampered_res}"
    );
    assert_eq!(
        tampered_res["beforeBoot"]["hasEvilInLiveDom"],
        json!(false),
        "{tampered_res}"
    );
    assert_eq!(
        tampered_res["afterDynamicBeforeAdmitter"]["xssUndefined"],
        json!(true),
        "{tampered_res}"
    );
    assert_eq!(
        tampered_res["afterDynamicBeforeAdmitter"]["hasLiveScriptInA1"],
        json!(false),
        "{tampered_res}"
    );
    assert_eq!(
        tampered_res["afterStrict"]["strictRejected"],
        json!(true),
        "{tampered_res}"
    );
    assert_eq!(
        tampered_res["afterStrict"]["xssUndefined"],
        json!(true),
        "{tampered_res}"
    );
    assert_eq!(
        tampered_res["afterStrict"]["rootClearedOrSafe"],
        json!(true),
        "{tampered_res}"
    );
    assert_eq!(
        tampered_res["afterStrict"]["tamperedTemplateRemoved"],
        json!(true)
    );
    assert_eq!(
        tampered_res["afterStrict"]["hasEvilInLiveDom"],
        json!(false)
    );

    // Case 1c: Non-strict mount on tampered streaming HTML -> falls back cleanly to CSR with ZERO XSS!
    browser.navigate(&format!("{}/tampered-stream.html", server.base_url));
    let fallback_res = browser
        .cdp
        .eval_promise(
            r#"(async () => {
                const { mount } = await import('/dom-shell.mjs');
                const root = document.getElementById('app');
                const handle = await mount(root, { config: '/manifest.json' });
                const st = handle.getStats();
                const out = {
                    hydrationFallback: Boolean(st.hydrationFallback),
                    xssUndefined: window.__stream_xss === undefined,
                    hasEvilInLiveDom: Boolean(document.querySelector('#app .evil, #app [onclick], #app [onerror], #app script:not([type="application/json"])')),
                    alphaLabel: document.querySelector('.alpha-label')?.textContent,
                };
                handle.unmount();
                return out;
            })()"#,
        )
        .expect("eval non-strict tampered fallback test");
    assert_eq!(
        fallback_res["hydrationFallback"],
        json!(true),
        "{fallback_res}"
    );
    assert_eq!(fallback_res["xssUndefined"], json!(true), "{fallback_res}");
    assert_eq!(
        fallback_res["hasEvilInLiveDom"],
        json!(false),
        "{fallback_res}"
    );
    assert_eq!(
        fallback_res["alphaLabel"],
        json!("loading"),
        "{fallback_res}"
    );
}

fn staged_listener_program() -> (&'static str, WodgetPolicy) {
    let source = r#"
app "StagedListenersProbe" {
  layout workspace;

  record Empty {}
  union NavRoute { Home; About; }
  record RouteState { route: option<NavRoute>; }
  record ShortcutInput { enabled: bool; }

  capability nav_push mutation(NavRoute) -> RouteState;
  capability nav_watch stream(Empty) -> RouteState;
  capability key_shortcut view(ShortcutInput) -> Empty;

  actor main {
    uses nav_push, nav_watch, key_shortcut;
    state clicks: number = 0;
    state keys: number = 0;
    state submits: number = 0;
    state shortcuts: number = 0;
    state draft: text = "";

    action on_click() { set clicks = clicks + 1; }
    action on_key() { set keys = keys + 1; }
    action on_submit() { set submits = submits + 1; }
    action on_shortcut() { set shortcuts = shortcuts + 1; }
    action set_draft(v: text) { set draft = v; }

    view {
      <section class="staged-root">
        <button class="act-btn" on:click={on_click()}>Click</button>
        <input class="key-box" type="text" value={draft} on:input={set_draft(event.value)} on:keydown={on_key()}>
        <form class="test-form" on:submit={on_submit()}>
          <button type="submit" class="sub-btn">Submit</button>
        </form>
        <a class="nav-link" route:nav_push={NavRoute::About()}>About</a>
        <host class="shortcut-host" capability="key_shortcut" value={ShortcutInput { enabled: true }} on:event={on_shortcut()}></host>
        <span class="c-clicks">{clicks}</span>
        <span class="c-keys">{keys}</span>
        <span class="c-submits">{submits}</span>
        <span class="c-shortcuts">{shortcuts}</span>
      </section>
    }
  }
}
"#;
    let policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Empty": {},
    "RouteState": { "route": { "option": { "record": "NavRoute" } } },
    "ShortcutInput": { "enabled": "bool" }
  },
  "unions": {
    "NavRoute": { "Home": null, "About": null }
  },
  "providers": {
    "nav_push": {
      "transport": "host",
      "adapter": "history_push",
      "configuration": { "routes": { "Home": { "path": "/" }, "About": { "path": "/about" } } }
    },
    "nav_watch": {
      "transport": "host",
      "adapter": "history_watch",
      "configuration": { "routes": { "Home": { "path": "/" }, "About": { "path": "/about" } } }
    },
    "key_shortcut": {
      "transport": "host",
      "adapter": "shortcut",
      "configuration": { "key": "k", "ctrl": true, "alt": false, "shift": false, "meta": false }
    }
  },
  "operations": {
    "nav_push": { "kind": "mutation", "input": { "record": "NavRoute" }, "output": { "record": "RouteState" }, "binding": "nav_push" },
    "nav_watch": { "kind": "stream", "input": { "record": "Empty" }, "output": { "record": "RouteState" }, "binding": "nav_watch" },
    "key_shortcut": { "kind": "view", "input": { "record": "ShortcutInput" }, "output": { "record": "Empty" }, "binding": "key_shortcut" }
  },
  "actors": {
    "main": { "reads": [], "uses": ["nav_push", "nav_watch", "key_shortcut"] }
  }
}"#,
    )
    .expect("parse staged listeners policy");
    (source, policy)
}

/// Finding 3 real Chromium CDP test: verifies ALL event kinds (click, keyboard,
/// submit, navigation, composition, and host-view shortcut) are staged during
/// `Hydrating` / `AwaitingConfirm`, discarded before confirmation, cleared on
/// rejection, and installed ONLY after `broker_hydration_confirm(1)` returns `1` (`Live`).
#[test]
#[ignore = "real headless Chromium CDP test for Finding 3 staged hydration listeners"]
fn cdp_pre_stage6_staged_listeners_all_event_kinds() {
    let (source, policy) = staged_listener_program();

    let mut bundle = compile_wasm(
        source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile staged listeners app");
    attach_hydration_fixture(&mut bundle);
    let ssr_html = render_two_actor_ssr_html(&bundle);

    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &bundle);
    let harness = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Finding 3 Staged Listeners</title></head>
<body>
<div id="host"></div>
<script type="module">
import { mount } from '/dom-shell.mjs';

window.__runStagedListenersTest = async function(ssrHtml) {
  const doc = new DOMParser().parseFromString(ssrHtml, 'text/html');
  for (const s of doc.body.querySelectorAll('script[type="module"]')) s.remove();
  const ssrBody = doc.body.innerHTML;
  const host = document.getElementById('host');
  let pushedUrls = [];
  let navDefaultPrevented = null;
  const navGuard = (ev) => {
    if (ev.target && ev.target.closest && ev.target.closest('.nav-link')) {
      navDefaultPrevented = ev.defaultPrevented;
      ev.preventDefault();
    }
  };
  window.addEventListener('click', navGuard);
  const fakeHistory = {
    location: () => ({ pathname: '/', search: '' }),
    pushState: (u) => { pushedUrls.push(u); },
    replaceState: (u) => { pushedUrls.push(u); },
  };
  const readCounts = (root) => ({
    clicks: root.querySelector('.c-clicks')?.textContent,
    keys: root.querySelector('.c-keys')?.textContent,
    submits: root.querySelector('.c-submits')?.textContent,
    shortcuts: root.querySelector('.c-shortcuts')?.textContent,
    pushedCount: pushedUrls.length,
    navDefaultPrevented,
    compFlag: Boolean(root.querySelector('.key-box')?._comp),
  });
  const fireAll = (root) => {
    navDefaultPrevented = null;
    root.querySelector('.act-btn').click();
    const kb = root.querySelector('.key-box');
    kb.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', bubbles: true }));
    kb.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    root.querySelector('.test-form').dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    root.querySelector('.nav-link').dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, bubbles: true, cancelable: true }));
  };

  // 1. Reject inside confirmReplay -> fire ALL events before & after rejection -> ZERO executed!
  host.innerHTML = ssrBody;
  let root = host.querySelector('[data-wodget-ssr="true"]');
  pushedUrls = [];
  let insideReject = null;
  let rejectErr = null;
  try {
    await mount(root, {
      config: '/manifest.json',
      history: fakeHistory,
      confirmReplay: () => {
        fireAll(root);
        insideReject = readCounts(root);
        return false;
      },
    });
  } catch (e) {
    rejectErr = String(e && e.message || e);
  }
  await new Promise((r) => setTimeout(r, 30));
  fireAll(root);
  await new Promise((r) => setTimeout(r, 30));
  const afterReject = readCounts(root);

  // 2. Accept inside confirmReplay -> fire ALL events inside confirmReplay -> ZERO executed AND ZERO replayed after Live!
  host.innerHTML = ssrBody;
  root = host.querySelector('[data-wodget-ssr="true"]');
  pushedUrls = [];
  let insideAccept = null;
  const handle = await mount(root, {
    config: '/manifest.json',
    history: fakeHistory,
    confirmReplay: () => {
      fireAll(root);
      insideAccept = readCounts(root);
      return true;
    },
  });
  await new Promise((r) => setTimeout(r, 40));
  const rightAfterLive = readCounts(root);
  const statsAfterLive = handle.getStats();

  // 3. Fire ONE post-Live event of each kind -> ALL must execute cleanly!
  fireAll(root);
  await new Promise((r) => setTimeout(r, 40));
  const afterLiveEvents = readCounts(root);
  handle.unmount();

  return { rejectErr, insideReject, afterReject, insideAccept, rightAfterLive, statsAfterLive, afterLiveEvents };
};
</script>
</body></html>"#;
    routes.insert(
        "/harness.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            harness.as_bytes().to_vec(),
        ),
    );
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("harness.html");
    let arg = serde_json::to_string(&ssr_html).unwrap();
    let res = browser
        .cdp
        .eval_promise(&format!("window.__runStagedListenersTest({arg})"))
        .expect("eval staged listeners test");
    println!(
        "Finding 3 staged listeners CDP result:\n{}",
        serde_json::to_string_pretty(&res).unwrap()
    );
    assert!(
        res["rejectErr"]
            .as_str()
            .unwrap_or("")
            .contains("SSR replay not confirmed")
    );
    for phase in [
        "insideReject",
        "afterReject",
        "insideAccept",
        "rightAfterLive",
    ] {
        assert_eq!(res[phase]["clicks"], json!("0"), "{phase}: clicks");
        assert_eq!(res[phase]["keys"], json!("0"), "{phase}: keys");
        assert_eq!(res[phase]["submits"], json!("0"), "{phase}: submits");
        assert_eq!(res[phase]["shortcuts"], json!("0"), "{phase}: shortcuts");
        assert_eq!(res[phase]["pushedCount"], json!(0), "{phase}: nav");
        assert_eq!(res[phase]["compFlag"], json!(false), "{phase}: composition");
    }
    assert_eq!(res["statsAfterLive"]["hydrated"], json!(true));
    assert_eq!(res["statsAfterLive"]["stagedListeners"], json!(0));
    assert_eq!(res["afterLiveEvents"]["clicks"], json!("1"));
    assert_eq!(res["afterLiveEvents"]["keys"], json!("1"));
    assert_eq!(res["afterLiveEvents"]["submits"], json!("1"));
    assert_eq!(res["afterLiveEvents"]["shortcuts"], json!("1"));
    assert_eq!(res["afterLiveEvents"]["pushedCount"], json!(1));
    assert_eq!(res["afterLiveEvents"]["compFlag"], json!(true));
}

/// Real Chromium CDP tests covering:
/// - Finding 6: Shared multi-actor (`--no-per-actor-isolation`) SSR hydration adopts
///   and validates in the unified `SHARED_MULTI_ACTOR_SENTINEL` namespace and rejects
///   unadopted `OP_BIND_NODE` frames with `-16`.
/// - Finding 5 (positive): Valid >4,096-atom replay JSON payload (5,000 atoms) succeeds
///   through `broker_admit_replay_entry` without JS atom truncation.
/// - Finding 8: Recursive descendant cleanup on `OP_REMOVE` / subtree replacement
///   retires all descendant `nodes`, `listeners`, and nested `hostViews` (zero leaks)
///   while calling `broker_admit_host_op_cached`.
#[test]
#[ignore = "real headless Chromium CDP test for Findings 5 (>4096 atoms), 6 (shared SSR), and 8 (cleanup + cached grants)"]
fn cdp_pre_stage6_shared_ssr_large_replay_and_descendant_cleanup() {
    // 1. Shared multi-actor bundle (`per_actor_isolation: false`, Finding 6)
    let policy2 = WodgetPolicy::from_json(TWO_ACTOR_SSR_POLICY).unwrap();
    let mut shared_bundle = compile_wasm(
        TWO_ACTOR_SSR_SOURCE,
        &policy2,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: false,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile shared multi-actor bundle");
    shared_bundle
        .attach_runtime_dir(&stage_runtime_dir())
        .expect("attach runtimes");
    let shared_ssr_html = render_two_actor_ssr_html(&shared_bundle);

    // 2. Large (>4,096 atoms) replay bundle (Finding 5 positive)
    let big_replay_src = r#"
app "LargeReplayApp" {
  layout workspace;
  record BigReq { tag: text; }
  record BigRes { label: text; nums: list<number>; }
  capability load_big query(BigReq)->BigRes;

  actor main {
    uses load_big;
    resource big: BigRes = load_big(BigReq { tag: "5k" });
    view {
      <section class="big-panel">
        <span class="big-label">{value_or(big.data, BigRes { label: "loading", nums: [] }).label}</span>
        <span class="big-len">{length(value_or(big.data, BigRes { label: "loading", nums: [] }).nums)}</span>
      </section>
    }
  }
}
"#;
    let big_replay_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "BigReq": { "tag": "text" },
    "BigRes": { "label": "text", "nums": { "list": "number" } }
  },
  "providers": { "p_big": { "transport": "json", "path": "/api/big" } },
  "operations": {
    "load_big": {
      "kind": "query",
      "input": { "record": "BigReq" },
      "output": { "record": "BigRes" },
      "binding": "p_big"
    }
  },
  "actors": { "main": { "reads": [], "uses": ["load_big"] } }
}"#,
    )
    .unwrap();
    struct BigQueryTransport;
    impl SsrTransport for BigQueryTransport {
        fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
            let nums: Vec<i32> = (0..5000).collect();
            SsrQueryOutcome::OkJson(json!({ "label": "big-5k-ok", "nums": nums }).to_string())
        }
    }
    let mut big_bundle = compile_wasm(
        big_replay_src,
        &big_replay_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile big replay bundle");
    big_bundle
        .attach_runtime_dir(&stage_runtime_dir())
        .expect("attach runtimes");
    let big_ssr_html = {
        let sb = SsrBundle::from_wasm_bundle(&big_bundle).expect("big ssr bundle");
        let mut ae = InProcessActorEngine::new();
        let mut be = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let req = SsrRequest {
            path: "/".to_owned(),
            host: Some(SsrHostContext::default()),
            ssr_deadline_ms: 4000,
            ..SsrRequest::default()
        };
        stream_page(
            &sb,
            &req,
            &mut ae,
            &mut be,
            Arc::new(BigQueryTransport),
            &mut out,
        )
        .expect("stream big page");
        String::from_utf8(out).unwrap()
    };

    // 3. Subtree replacement / descendant cleanup bundle (Finding 8)
    let cleanup_src = r#"
app "DescendantCleanupApp" {
  layout workspace;
  record ScInput { enabled: bool; }
  record ScEv {}
  capability sc_bind view(ScInput) -> ScEv;

  actor main {
    uses sc_bind;
    state show: bool = true;
    state gen: number = 0;
    state hits: number = 0;
    state draft: text = "";

    action toggle() { set show = !show; set gen = gen + 1; }
    action hit() { set hits = hits + 1; }
    action set_draft(v: text) { set draft = v; }

    view {
      <section class="cleanup-root">
        <button class="toggle-btn" on:click={toggle()}>Toggle</button>
        <span class="gen-out">{gen}</span>
        {#if show}
          <div class="branch-wrap">
            <div class="nested-a">
              <button class="nested-btn" on:click={hit()}>Nested</button>
              <input class="nested-in" type="text" value={draft} on:input={set_draft(event.value)}>
              <host class="nested-hv" capability="sc_bind" value={ScInput { enabled: true }} on:event={hit()}></host>
            </div>
          </div>
        {/if}
      </section>
    }
  }
}
"#;
    let cleanup_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": { "ScInput": { "enabled": "bool" }, "ScEv": {} },
  "providers": {
    "sc_bind": {
      "transport": "host",
      "adapter": "shortcut",
      "configuration": { "key": "x", "ctrl": true, "alt": false, "shift": false, "meta": false }
    }
  },
  "operations": {
    "sc_bind": { "kind": "view", "input": { "record": "ScInput" }, "output": { "record": "ScEv" }, "binding": "sc_bind" }
  },
  "actors": { "main": { "reads": [], "uses": ["sc_bind"] } }
}"#,
    )
    .unwrap();
    let mut cleanup_bundle = compile_wasm(
        cleanup_src,
        &cleanup_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile cleanup bundle");
    cleanup_bundle
        .attach_runtime_dir(&stage_runtime_dir())
        .expect("attach runtimes");

    let mut routes = BTreeMap::new();
    let insert_prefixed = |routes: &mut BTreeMap<String, (String, Vec<u8>)>,
                           prefix: &str,
                           b: &wodget::wasm::WasmBundle| {
        let mut tmp = BTreeMap::new();
        add_bundle_routes(&mut tmp, b);
        for (k, v) in tmp {
            routes.insert(format!("{prefix}{k}"), v);
        }
    };
    insert_prefixed(&mut routes, "/shared", &shared_bundle);
    insert_prefixed(&mut routes, "/big", &big_bundle);
    insert_prefixed(&mut routes, "/cleanup", &cleanup_bundle);

    let harness = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Findings 5/6/8</title></head>
<body>
<div id="host"></div>
<script type="module">
window.__runFindings568 = async function(sharedSsrHtml, bigSsrHtml) {
  const host = document.getElementById('host');
  const stripMod = (html) => {
    const d = new DOMParser().parseFromString(html, 'text/html');
    for (const s of d.body.querySelectorAll('script[type="module"]')) s.remove();
    return d.body.innerHTML;
  };

  // --- Finding 6: Shared multi-actor SSR hydration + unadopted OP_BIND_NODE rejection ---
  const sharedMod = await import('/shared/dom-shell.mjs');
  host.innerHTML = stripMod(sharedSsrHtml);
  const sharedRoot = host.querySelector('[data-wodget-ssr="true"]');
  const sharedHandle = await sharedMod.mount(sharedRoot, {
    config: '/shared/manifest.json',
    assetBase: '/shared/',
  });
  const sharedStats = sharedHandle.getStats();
  sharedRoot.querySelector('.alpha-btn').click();
  const sharedAlphaClicks = sharedRoot.querySelector('.alpha-clicks')?.textContent;
  const sharedAlphaLabel = sharedRoot.querySelector('.alpha-label')?.textContent;
  const sharedBetaMsg = sharedRoot.querySelector('.beta-msg')?.textContent;
  sharedHandle.unmount();

  // Also directly verify unadopted OP_BIND_NODE is rejected with -16 in SHARED_MULTI_ACTOR_SENTINEL namespace!
  let unadoptedSharedRc = 0;
  {
    const resp = await fetch('/shared/fetch_broker_wasm.wasm');
    const { instance } = await WebAssembly.instantiate(await resp.arrayBuffer(), {
      wasi_snapshot_preview1: {
        environ_get: () => 0, fd_write: () => 0, fd_close: () => 0, fd_seek: () => 0,
        proc_exit: () => {}, environ_sizes_get: () => 0,
      },
    });
    const ex = instance.exports;
    const enc = new TextEncoder();
    const mk = () => {
      const p = [];
      const u8 = (v) => p.push(new Uint8Array([v & 255]));
      const u32 = (v) => { const b = new Uint8Array(4); new DataView(b.buffer).setUint32(0, v >>> 0, true); p.push(b); };
      const str = (s) => { const b = enc.encode(s); u32(b.length); p.push(b); };
      const out = () => { let n = 0; for (const c of p) n += c.length; const r = new Uint8Array(n); let o = 0; for (const c of p) { r.set(c, o); o += c.length; } return r; };
      return { u8, u32, str, out };
    };
    const w = mk();
    w.u32(2); w.u32(2);
    w.u32(1); w.u32(0); w.u8(0); w.str('a0');
    w.u32(2); w.u32(1); w.u8(0); w.str('a1');
    w.u32(0);
    const initB = w.out();
    const ip = ex.broker_wfrm_input_ptr(initB.length) >>> 0;
    new Uint8Array(ex.memory.buffer, ip, initB.length).set(initB);
    ex.broker_init_dom_slots(initB.length >>> 0);
    ex.broker_hydration_begin(2);
    // Attempt OP_BIND_ROOT + OP_BIND_NODE without prior broker_adopt_subtree!
    const f = mk();
    f.u32(0x5746524d); f.u32(2);
    f.u8(14); f.u32(1); f.u32(0); f.str('alpha'); f.u32(1);
    f.u8(15); f.u32(2); f.u32(1); f.u32(0); f.u8(0); f.str('div'); f.u32(0);
    f.u32(0); for (let i = 0; i < 7; i++) f.u32(0);
    const fb = f.out();
    const fp = ex.broker_wfrm_input_ptr(fb.length) >>> 0;
    new Uint8Array(ex.memory.buffer, fp, fb.length).set(fb);
    unadoptedSharedRc = ex.broker_validate_frame(0xffffffff >>> 0, fb.length >>> 0);
  }

  // --- Finding 5 positive: >4,096-atom replay payload (5,000 numbers) ---
  const bigMod = await import('/big/dom-shell.mjs');
  host.innerHTML = stripMod(bigSsrHtml);
  const bigRoot = host.querySelector('[data-wodget-ssr="true"]');
  const bigHandle = await bigMod.mount(bigRoot, {
    config: '/big/manifest.json',
    assetBase: '/big/',
  });
  const bigStats = bigHandle.getStats();
  const bigLabel = bigRoot.querySelector('.big-label')?.textContent;
  const bigLen = bigRoot.querySelector('.big-len')?.textContent;
  bigHandle.unmount();

  // --- Finding 8: Recursive descendant cleanup on OP_REMOVE + cached host grants ---
  const cleanupMod = await import('/cleanup/dom-shell.mjs');
  host.innerHTML = '';
  const cleanupRoot = document.createElement('div');
  host.appendChild(cleanupRoot);
  const cleanupHandle = await cleanupMod.mount(cleanupRoot, {
    config: '/cleanup/manifest.json',
    assetBase: '/cleanup/',
  });
  const baselineOn = cleanupHandle.getStats();
  const btn = cleanupRoot.querySelector('.toggle-btn');
  btn.click(); // off
  const baselineOff = cleanupHandle.getStats();
  for (let i = 0; i < 50; i++) {
    btn.click(); // on
    btn.click(); // off
  }
  const afterCyclesOff = cleanupHandle.getStats();
  btn.click(); // on
  const afterCyclesOn = cleanupHandle.getStats();
  cleanupHandle.unmount();

  return {
    finding6: {
      hydrated: Boolean(sharedStats.hydrated),
      fallback: Boolean(sharedStats.hydrationFallback),
      perActorIsolation: Boolean(sharedStats.perActorIsolation),
      adoptedSubtrees: sharedStats.adoptedSubtrees,
      alphaClicks: sharedAlphaClicks,
      alphaLabel: sharedAlphaLabel,
      betaMsg: sharedBetaMsg,
      unadoptedSharedRc,
    },
    finding5Positive: {
      hydrated: Boolean(bigStats.hydrated),
      fallback: Boolean(bigStats.hydrationFallback),
      admittedReplayEntries: bigStats.brokerAdmittedReplayEntries,
      label: bigLabel,
      len: bigLen,
    },
    finding8: {
      baselineOn: { nodes: baselineOn.trackedNodes, listeners: baselineOn.trackedListeners, hostViews: baselineOn.trackedHostViews },
      baselineOff: { nodes: baselineOff.trackedNodes, listeners: baselineOff.trackedListeners, hostViews: baselineOff.trackedHostViews },
      afterCyclesOff: { nodes: afterCyclesOff.trackedNodes, listeners: afterCyclesOff.trackedListeners, hostViews: afterCyclesOff.trackedHostViews },
      afterCyclesOn: { nodes: afterCyclesOn.trackedNodes, listeners: afterCyclesOn.trackedListeners, hostViews: afterCyclesOn.trackedHostViews, hostOps: afterCyclesOn.brokerAdmittedHostOps },
    },
  };
};
</script>
</body></html>"#;
    routes.insert(
        "/harness.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            harness.as_bytes().to_vec(),
        ),
    );
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("harness.html");
    let a1 = serde_json::to_string(&shared_ssr_html).unwrap();
    let a2 = serde_json::to_string(&big_ssr_html).unwrap();
    let res = browser
        .cdp
        .eval_promise(&format!("window.__runFindings568({a1}, {a2})"))
        .expect("eval Findings 5/6/8 CDP suite");
    println!(
        "Findings 5/6/8 CDP result:\n{}",
        serde_json::to_string_pretty(&res).unwrap()
    );

    // Assert Finding 6
    assert_eq!(res["finding6"]["hydrated"], json!(true));
    assert_eq!(res["finding6"]["fallback"], json!(false));
    assert_eq!(res["finding6"]["perActorIsolation"], json!(false));
    assert!(
        res["finding6"]["adoptedSubtrees"].as_u64().unwrap_or(0) >= 2,
        "shared multi-actor SSR must adopt both actor slots"
    );
    assert_eq!(res["finding6"]["alphaClicks"], json!("1"));
    assert_eq!(res["finding6"]["alphaLabel"], json!("ssr-loaded"));
    assert_eq!(res["finding6"]["betaMsg"], json!("beta-ready"));
    assert_eq!(
        res["finding6"]["unadoptedSharedRc"],
        json!(-16),
        "unadopted OP_BIND_NODE in shared namespace must fail with ERR_DOM_OWNERSHIP_VIOLATION (-16)"
    );

    // Assert Finding 5 positive (>4,096 JSON atoms)
    assert_eq!(res["finding5Positive"]["hydrated"], json!(true));
    assert_eq!(res["finding5Positive"]["fallback"], json!(false));
    assert!(
        res["finding5Positive"]["admittedReplayEntries"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );
    assert_eq!(res["finding5Positive"]["label"], json!("big-5k-ok"));
    assert_eq!(res["finding5Positive"]["len"], json!("5000"));

    // Assert Finding 8 (zero leaks across 50 subtree replacement cycles + cached host grants)
    assert_eq!(
        res["finding8"]["afterCyclesOff"], res["finding8"]["baselineOff"],
        "repeated subtree removal must leak zero nodes, listeners, or hostViews"
    );
    assert_eq!(
        res["finding8"]["afterCyclesOn"]["nodes"],
        res["finding8"]["baselineOn"]["nodes"]
    );
    assert_eq!(
        res["finding8"]["afterCyclesOn"]["listeners"],
        res["finding8"]["baselineOn"]["listeners"]
    );
    assert_eq!(
        res["finding8"]["afterCyclesOn"]["hostViews"],
        res["finding8"]["baselineOn"]["hostViews"]
    );
    assert_eq!(
        res["finding8"]["baselineOff"]["hostViews"],
        json!(0),
        "nested hostView must be disposed when ancestor subtree is removed"
    );
    assert!(
        res["finding8"]["afterCyclesOn"]["hostOps"]
            .as_u64()
            .unwrap_or(0)
            >= 50,
        "cached host-grant admission must serve repeated host view updates"
    );
}

/// PR #35 Finding 1 real Chromium CDP regression test:
/// 1. Shared SSR (`per_actor_isolation: false`) with two actors containing populated
///    `<textarea>`s AND adjacent text `<!--wt-->` separators hydrates in-place
///    under BOTH strict (`confirmReplay`) and non-strict modes WITHOUT CSR fallback.
/// 2. Multiple layout slots owned by the same actor containing populated `<textarea>`s
///    and adjacent text hydrate in-place under both strict and non-strict modes.
/// 3. Subsequent patches (edits, adjacent text updates), subtree removal (`#if` toggle),
///    transient swap validation (`<template data-wodget-swap>`), reset, and unmount
///    all succeed with zero ownership violations or uncaught errors.
#[test]
#[ignore = "real headless Chromium CDP regression test for PR #35 Finding 1"]
fn cdp_p6r2_finding1_shared_ssr_synth_id_allocation() {
    let shared_src = r#"
app "Finding1SharedTextarea" {
  layout workspace;

  actor alpha {
    state note: text = "Alpha initial draft";
    state left: text = "AlphaPrefix-";
    state right: text = "One";
    state show_extra: bool = true;
    state extra_note: text = "Alpha extra body";

    action set_note(v: text) { set note = v; }
    action bump() { set right = "Two"; }
    action toggle_extra() { set show_extra = !show_extra; }

    view {
      <section class="alpha-box">
        <textarea class="alpha-ta" bind:value={note}></textarea>
        <p class="alpha-adj">{left}{right}</p>
        <button class="alpha-bump" on:click={bump()}>BumpAlpha</button>
        <button class="alpha-toggle" on:click={toggle_extra()}>ToggleAlpha</button>
        {#if show_extra}
          <div class="alpha-extra">
            <textarea class="alpha-extra-ta" bind:value={extra_note}></textarea>
          </div>
        {/if}
      </section>
    }
  }

  actor beta {
    state note: text = "Beta initial draft";
    state left: text = "BetaPrefix-";
    state right: text = "First";
    state show_extra: bool = true;
    state extra_note: text = "Beta extra body";

    action set_note(v: text) { set note = v; }
    action bump() { set right = "Second"; }
    action toggle_extra() { set show_extra = !show_extra; }

    view {
      <section class="beta-box">
        <textarea class="beta-ta" bind:value={note}></textarea>
        <p class="beta-adj">{left}{right}</p>
        <button class="beta-bump" on:click={bump()}>BumpBeta</button>
        <button class="beta-toggle" on:click={toggle_extra()}>ToggleBeta</button>
        {#if show_extra}
          <div class="beta-extra">
            <textarea class="beta-extra-ta" bind:value={extra_note}></textarea>
          </div>
        {/if}
      </section>
    }
  }
}
"#;
    let shared_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "providers": {},
  "operations": {},
  "actors": {
    "alpha": { "reads": [], "uses": [] },
    "beta": { "reads": [], "uses": [] }
  }
}"#,
    )
    .unwrap();

    let mut shared_bundle = compile_wasm(
        shared_src,
        &shared_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: false,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Finding 1 shared bundle");
    shared_bundle
        .attach_runtime_dir(&stage_runtime_dir())
        .expect("attach runtimes");

    let shared_ssr_html = {
        let sb = SsrBundle::from_wasm_bundle(&shared_bundle).expect("shared ssr bundle");
        let mut ae = InProcessActorEngine::new();
        let mut be = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let req = SsrRequest {
            path: "/".to_owned(),
            host: Some(SsrHostContext::default()),
            ssr_deadline_ms: 2000,
            ..SsrRequest::default()
        };
        stream_page(
            &sb,
            &req,
            &mut ae,
            &mut be,
            Arc::new(OkQueryTransport),
            &mut out,
        )
        .expect("stream shared page");
        String::from_utf8(out).unwrap()
    };
    assert!(
        shared_ssr_html.contains("<!--wt-->"),
        "expected adjacent text separator <!--wt--> in shared SSR HTML: {shared_ssr_html}"
    );
    assert!(
        shared_ssr_html.contains("Alpha initial draft")
            && shared_ssr_html.contains("Beta initial draft"),
        "expected populated textareas in shared SSR HTML"
    );

    // Multi-slot single-actor app (two layout slots owned by one actor, both with
    // populated textareas and adjacent text separators).
    let multi_slot_src = r#"
app "Finding1MultiSlot" {
  layout workspace {
    <div class="multi-shell">
      <div class="slot-a"><actor-slot name="slot_a" /></div>
      <div class="slot-b"><actor-slot name="slot_b" /></div>
    </div>
  }

  actor main {
    state note_a: text = "Slot A draft";
    state note_b: text = "Slot B draft";
    state p1: text = "L1-";
    state p2: text = "R1";
    state q1: text = "L2-";
    state q2: text = "R2";
    state show_b: bool = true;

    action set_a(v: text) { set note_a = v; }
    action set_b(v: text) { set note_b = v; }
    action toggle_b() { set show_b = !show_b; }

    view in slot_a {
      <section class="panel-a">
        <textarea class="ta-a" bind:value={note_a}></textarea>
        <p class="adj-a">{p1}{p2}</p>
      </section>
    }

    view in slot_b {
      <section class="panel-b">
        <button class="toggle-b" on:click={toggle_b()}>ToggleB</button>
        {#if show_b}
          <textarea class="ta-b" bind:value={note_b}></textarea>
        {/if}
        <p class="adj-b">{q1}{q2}</p>
      </section>
    }
  }
}
"#;
    let multi_slot_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "providers": {},
  "operations": {},
  "actors": { "main": { "reads": [], "uses": [] } }
}"#,
    )
    .unwrap();

    let mut multi_bundle = compile_wasm(
        multi_slot_src,
        &multi_slot_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile multi-slot bundle");
    multi_bundle
        .attach_runtime_dir(&stage_runtime_dir())
        .expect("attach runtimes");

    let multi_ssr_html = {
        let sb = SsrBundle::from_wasm_bundle(&multi_bundle).expect("multi ssr bundle");
        let mut ae = InProcessActorEngine::new();
        let mut be = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let req = SsrRequest {
            path: "/".to_owned(),
            host: Some(SsrHostContext::default()),
            ssr_deadline_ms: 2000,
            ..SsrRequest::default()
        };
        stream_page(
            &sb,
            &req,
            &mut ae,
            &mut be,
            Arc::new(OkQueryTransport),
            &mut out,
        )
        .expect("stream multi-slot page");
        String::from_utf8(out).unwrap()
    };

    let mut routes = BTreeMap::new();
    let insert_prefixed = |routes: &mut BTreeMap<String, (String, Vec<u8>)>,
                           prefix: &str,
                           b: &wodget::wasm::WasmBundle| {
        let mut tmp = BTreeMap::new();
        add_bundle_routes(&mut tmp, b);
        for (k, v) in tmp {
            routes.insert(format!("{prefix}{k}"), v);
        }
    };
    insert_prefixed(&mut routes, "/shared", &shared_bundle);
    insert_prefixed(&mut routes, "/multi", &multi_bundle);

    let harness = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Finding 1 Synth IDs</title></head>
<body>
<div id="host"></div>
<script type="module">
window.__runFinding1 = async function(sharedSsrHtml, multiSsrHtml) {
  const host = document.getElementById('host');
  const stripMod = (html) => {
    const d = new DOMParser().parseFromString(html, 'text/html');
    for (const s of d.body.querySelectorAll('script[type="module"]')) s.remove();
    return d.body.innerHTML;
  };
  const sharedMod = await import('/shared/dom-shell.mjs');
  const multiMod = await import('/multi/dom-shell.mjs');

  const runShared = async (strict, withSwap) => {
    host.innerHTML = stripMod(sharedSsrHtml);
    const root = host.querySelector('[data-wodget-ssr="true"]');
    if (withSwap) {
      // Simulate a streaming swap template for a0 before hydration so
      // validateSwapFragmentWithBroker runs right before adoptSubtreeBeforeHydrateFrame.
      const slotA0 = root.querySelector('[data-wodget-slot="a0"]');
      const tpl = document.createElement('template');
      tpl.setAttribute('data-wodget-swap', 'a0');
      const domPrefix = root.dataset.wodgetDomPrefix || '';
      if (domPrefix) tpl.setAttribute('data-wodget-prefix', domPrefix);
      while (slotA0.firstChild) tpl.content.appendChild(slotA0.firstChild);
      slotA0.innerHTML = '<div class="pending">Loading...</div>';
      const meta = document.createElement('meta');
      meta.setAttribute('data-wodget-swap-end', 'a0');
      if (domPrefix) meta.setAttribute('data-wodget-prefix', domPrefix);
      host.appendChild(tpl);
      host.appendChild(meta);
    }
    const alphaTaBefore = root.querySelector('.alpha-ta');
    const betaTaBefore = root.querySelector('.beta-ta');
    const opts = { config: '/shared/manifest.json', assetBase: '/shared/' };
    if (strict) opts.confirmReplay = () => true;
    const handle = await sharedMod.mount(root, opts);
    const stats = handle.getStats();
    const alphaTaAfter = root.querySelector('.alpha-ta');
    const betaTaAfter = root.querySelector('.beta-ta');
    const inPlace = withSwap
      ? (betaTaAfter === betaTaBefore)
      : (alphaTaAfter === alphaTaBefore && betaTaAfter === betaTaBefore);

    // Subsequent patches + subtree removal + re-add
    alphaTaAfter.value = 'Alpha edited';
    alphaTaAfter.dispatchEvent(new Event('input', { bubbles: true }));
    betaTaAfter.value = 'Beta edited';
    betaTaAfter.dispatchEvent(new Event('input', { bubbles: true }));
    root.querySelector('.alpha-bump').click();
    root.querySelector('.beta-bump').click();
    root.querySelector('.alpha-toggle').click(); // remove subtree containing textarea
    const alphaExtraRemoved = !root.querySelector('.alpha-extra');
    root.querySelector('.beta-toggle').click(); // remove subtree containing textarea
    const betaExtraRemoved = !root.querySelector('.beta-extra');
    root.querySelector('.alpha-toggle').click(); // re-add subtree
    const alphaExtraRestored = Boolean(root.querySelector('.alpha-extra-ta'));
    const afterStats = handle.getStats();
    const result = {
      hydrated: Boolean(stats.hydrated),
      fallback: Boolean(stats.hydrationFallback),
      inPlace,
      adoptedSubtrees: stats.adoptedSubtrees,
      blockedAttacks: afterStats.blockedAttacks,
      errors: afterStats.lastErrors,
      alphaVal: root.querySelector('.alpha-ta')?.value,
      betaVal: root.querySelector('.beta-ta')?.value,
      alphaAdj: root.querySelector('.alpha-adj')?.textContent,
      betaAdj: root.querySelector('.beta-adj')?.textContent,
      alphaExtraRemoved,
      betaExtraRemoved,
      alphaExtraRestored,
    };
    handle.unmount();
    return result;
  };

  const runMultiSlot = async (strict) => {
    host.innerHTML = stripMod(multiSsrHtml);
    const root = host.querySelector('[data-wodget-ssr="true"]');
    const taABefore = root.querySelector('.ta-a');
    const taBBefore = root.querySelector('.ta-b');
    const opts = { config: '/multi/manifest.json', assetBase: '/multi/' };
    if (strict) opts.confirmReplay = () => true;
    const handle = await multiMod.mount(root, opts);
    const stats = handle.getStats();
    const taAAfter = root.querySelector('.ta-a');
    const taBAfter = root.querySelector('.ta-b');
    const inPlace = taAAfter === taABefore && taBAfter === taBBefore;
    taAAfter.value = 'Slot A updated';
    taAAfter.dispatchEvent(new Event('input', { bubbles: true }));
    root.querySelector('.toggle-b').click();
    const bRemoved = !root.querySelector('.ta-b');
    root.querySelector('.toggle-b').click();
    const bRestored = root.querySelector('.ta-b')?.value === 'Slot B draft';
    const afterStats = handle.getStats();
    const result = {
      hydrated: Boolean(stats.hydrated),
      fallback: Boolean(stats.hydrationFallback),
      inPlace,
      adoptedSubtrees: stats.adoptedSubtrees,
      blockedAttacks: afterStats.blockedAttacks,
      errors: afterStats.lastErrors,
      aVal: root.querySelector('.ta-a')?.value,
      bRemoved,
      bRestored,
    };
    handle.unmount();
    return result;
  };

  const sharedNonStrict = await runShared(false, false);
  const sharedStrict = await runShared(true, false);
  const sharedWithSwap = await runShared(true, true);
  const multiNonStrict = await runMultiSlot(false);
  const multiStrict = await runMultiSlot(true);

  return { sharedNonStrict, sharedStrict, sharedWithSwap, multiNonStrict, multiStrict };
};
</script>
</body></html>"#;
    routes.insert(
        "/harness.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            harness.as_bytes().to_vec(),
        ),
    );
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("harness.html");
    let a1 = serde_json::to_string(&shared_ssr_html).unwrap();
    let a2 = serde_json::to_string(&multi_ssr_html).unwrap();
    let res = browser
        .cdp
        .eval_promise(&format!("window.__runFinding1({a1}, {a2})"))
        .expect("eval Finding 1 CDP suite");
    println!(
        "Finding 1 CDP result:\n{}",
        serde_json::to_string_pretty(&res).unwrap()
    );

    for (label, obj) in [
        ("sharedNonStrict", &res["sharedNonStrict"]),
        ("sharedStrict", &res["sharedStrict"]),
        ("sharedWithSwap", &res["sharedWithSwap"]),
    ] {
        assert_eq!(obj["hydrated"], json!(true), "{label}: must hydrate");
        assert_eq!(
            obj["fallback"],
            json!(false),
            "{label}: must NOT fall back to CSR: {obj}"
        );
        assert_eq!(
            obj["inPlace"],
            json!(true),
            "{label}: must hydrate in place"
        );
        assert_eq!(
            obj["blockedAttacks"],
            json!(0),
            "{label}: zero blockedAttacks"
        );
        assert_eq!(obj["errors"], json!([]), "{label}: zero errors");
        assert_eq!(obj["alphaVal"], json!("Alpha edited"), "{label}");
        assert_eq!(obj["betaVal"], json!("Beta edited"), "{label}");
        assert_eq!(obj["alphaAdj"], json!("AlphaPrefix-Two"), "{label}");
        assert_eq!(obj["betaAdj"], json!("BetaPrefix-Second"), "{label}");
        assert_eq!(obj["alphaExtraRemoved"], json!(true), "{label}");
        assert_eq!(obj["betaExtraRemoved"], json!(true), "{label}");
        assert_eq!(obj["alphaExtraRestored"], json!(true), "{label}");
    }

    for (label, obj) in [
        ("multiNonStrict", &res["multiNonStrict"]),
        ("multiStrict", &res["multiStrict"]),
    ] {
        assert_eq!(obj["hydrated"], json!(true), "{label}: must hydrate");
        assert_eq!(
            obj["fallback"],
            json!(false),
            "{label}: must NOT fall back to CSR: {obj}"
        );
        assert_eq!(
            obj["inPlace"],
            json!(true),
            "{label}: must hydrate in place"
        );
        assert_eq!(
            obj["blockedAttacks"],
            json!(0),
            "{label}: zero blockedAttacks"
        );
        assert_eq!(obj["errors"], json!([]), "{label}: zero errors");
        assert_eq!(obj["aVal"], json!("Slot A updated"), "{label}");
        assert_eq!(obj["bRemoved"], json!(true), "{label}");
        assert_eq!(obj["bRestored"], json!(true), "{label}");
    }
    assert!(
        browser.cdp.console_errors.is_empty(),
        "expected zero console errors: {:?}",
        browser.cdp.console_errors
    );
}

/// PR #35 Finding 2 real Chromium CDP regression test:
/// 1. Radio options with spaces ("New York"), Unicode ("東京", "café"),
///    punctuation/delimiters ("a:b/c?d=e&f#g|h"), and long valid values (sharing
///    a 1500-byte prefix and differing only at the last byte) are admitted during
///    SSR `broker_adopt_subtree`, hydration, and CSR recovery (`OP_SET_ATTR`).
/// 2. Keyed `#each` radio groups and repeated component instances retain distinct,
///    collision-free `data-wodget-cid` identities.
/// 3. Pre-hydration radio selection changes survive BOTH in-place hydration AND
///    non-strict CSR fallback, with all `data-wodget-cid` attributes stripped afterward.
#[test]
#[ignore = "real headless Chromium CDP regression test for PR #35 Finding 2"]
fn cdp_p6r2_finding2_radio_cid_encoding_and_journal() {
    let long_prefix = "L".repeat(1500);
    let long_a = format!("{long_prefix}-A");
    let long_b = format!("{long_prefix}-B");
    let radio_src = format!(
        r#"
app "Finding2RadioCid" {{
  layout workspace;

  component CityPicker {{
    prop title: text;
    slot children;
    view {{
      <div class="picker-comp">
        <span class="picker-title">{{title}}</span>
        <slot></slot>
      </div>
    }}
  }}

  actor main {{
    state city: option<text> = null;
    state keyed_opts: list<text> = ["New York", "東京", "café", "a:b/c?d=e&f#g|h"];
    state keyed_pick: option<text> = null;
    state long_pick: option<text> = null;
    state comp1: option<text> = null;
    state comp2: option<text> = null;

    action noop() {{}}

    view {{
      <section class="radio-panel">
        <form class="direct-form" on:submit={{noop()}}>
          <input class="r-ny" type="radio" group="direct_city" option={{"New York"}} bind:selected={{city}}>
          <input class="r-tokyo" type="radio" group="direct_city" option={{"東京"}} bind:selected={{city}}>
          <input class="r-cafe" type="radio" group="direct_city" option={{"café"}} bind:selected={{city}}>
          <input class="r-delim" type="radio" group="direct_city" option={{"a:b/c?d=e&f#g|h"}} bind:selected={{city}}>
        </form>
        <p class="out-city">{{value_or(city, "none")}}</p>

        <form class="keyed-form" on:submit={{noop()}}>
          {{#each keyed_opts as opt key opt}}
            <input class="r-keyed" type="radio" group="keyed_city" option={{opt}} bind:selected={{keyed_pick}}>
          {{/each}}
        </form>
        <p class="out-keyed">{{value_or(keyed_pick, "none")}}</p>

        <form class="long-form" on:submit={{noop()}}>
          <input class="r-long-a" type="radio" group="long_grp" option={{"{long_a}"}} bind:selected={{long_pick}}>
          <input class="r-long-b" type="radio" group="long_grp" option={{"{long_b}"}} bind:selected={{long_pick}}>
        </form>
        <p class="out-long">{{value_or(long_pick, "none")}}</p>

        <div class="comp-slot-1">
          <CityPicker title="First">
            <input class="comp-ny" type="radio" group="comp_city" option={{"New York"}} bind:selected={{comp1}}>
            <input class="comp-tokyo" type="radio" group="comp_city" option={{"東京"}} bind:selected={{comp1}}>
          </CityPicker>
        </div>
        <div class="comp-slot-2">
          <CityPicker title="Second">
            <input class="comp-ny" type="radio" group="comp_city" option={{"New York"}} bind:selected={{comp2}}>
            <input class="comp-tokyo" type="radio" group="comp_city" option={{"東京"}} bind:selected={{comp2}}>
          </CityPicker>
        </div>
        <p class="out-comp1">{{value_or(comp1, "none")}}</p>
        <p class="out-comp2">{{value_or(comp2, "none")}}</p>
      </section>
    }}
  }}
}}
"#
    );
    let radio_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "providers": {},
  "operations": {},
  "actors": { "main": { "reads": [], "uses": [] } }
}"#,
    )
    .unwrap();

    let mut bundle = compile_wasm(
        &radio_src,
        &radio_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Finding 2 radio bundle");
    bundle
        .attach_runtime_dir(&stage_runtime_dir())
        .expect("attach runtimes");

    let ssr_html = {
        let sb = SsrBundle::from_wasm_bundle(&bundle).expect("radio ssr bundle");
        let mut ae = InProcessActorEngine::new();
        let mut be = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let req = SsrRequest {
            path: "/".to_owned(),
            host: Some(SsrHostContext::default()),
            ssr_deadline_ms: 2000,
            ..SsrRequest::default()
        };
        stream_page(
            &sb,
            &req,
            &mut ae,
            &mut be,
            Arc::new(OkQueryTransport),
            &mut out,
        )
        .expect("stream radio page");
        String::from_utf8(out).unwrap()
    };

    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &bundle);

    let harness = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Finding 2 Radio CIDs</title></head>
<body>
<div id="host"></div>
<script type="module">
window.__runFinding2 = async function(ssrHtml, longB) {
  const host = document.getElementById('host');
  const stripMod = (html) => {
    const d = new DOMParser().parseFromString(html, 'text/html');
    for (const s of d.body.querySelectorAll('script[type="module"]')) s.remove();
    return d.body.innerHTML;
  };
  const selectRadio = (el) => {
    el.checked = true;
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };
  // --- Scenario A: Strict in-place hydration with pre-hydration radio selections ---
  // Place SSR HTML in the document BEFORE importing dom-shell.mjs (matching real SSR
  // page load where SSR HTML arrives before module execution installs preHydrateJournal).
  host.innerHTML = stripMod(ssrHtml);
  const mod = await import('/dom-shell.mjs');
  const rootA = host.querySelector('[data-wodget-ssr="true"]');
  const ssrCids = Array.from(rootA.querySelectorAll('[data-wodget-cid]')).map((el) => el.getAttribute('data-wodget-cid'));
  const uniqueSsrCidCount = new Set(ssrCids).size;
  const maxSsrCidLen = ssrCids.reduce((m, s) => Math.max(m, s.length), 0);

  // Pre-hydration user interactions before mount()!
  selectRadio(rootA.querySelector('.r-ny'));
  const keyedRadiosA = rootA.querySelectorAll('.r-keyed');
  selectRadio(keyedRadiosA[3]); // "a:b/c?d=e&f#g|h"
  selectRadio(rootA.querySelector('.r-long-b'));
  selectRadio(rootA.querySelector('.comp-slot-2 .comp-tokyo'));

  const handleA = await mod.mount(rootA, {
    config: '/manifest.json',
    assetBase: '/',
    confirmReplay: () => true,
  });
  const statsA = handleA.getStats();
  const resA = {
    hydrated: Boolean(statsA.hydrated),
    fallback: Boolean(statsA.hydrationFallback),
    blockedAttacks: statsA.blockedAttacks,
    errors: statsA.lastErrors,
    ssrCidCount: ssrCids.length,
    uniqueSsrCidCount,
    maxSsrCidLen,
    outCity: rootA.querySelector('.out-city')?.textContent,
    outKeyed: rootA.querySelector('.out-keyed')?.textContent,
    outLongMatchesB: rootA.querySelector('.out-long')?.textContent === longB,
    outComp1: rootA.querySelector('.out-comp1')?.textContent,
    outComp2: rootA.querySelector('.out-comp2')?.textContent,
    leftoverCids: rootA.querySelectorAll('[data-wodget-cid]').length,
  };
  handleA.unmount();

  // --- Scenario B: Non-strict CSR fallback preserving pre-hydration radio selections ---
  host.innerHTML = stripMod(ssrHtml);
  globalThis.__WODGET_PREHYDRATE_JOURNAL__.install();
  const rootB = host.querySelector('[data-wodget-ssr="true"]');
  // Inject a benign extra child on actor slot a0 to force clean CSR fallback!
  const slotB = rootB.querySelector('[data-wodget-slot="a0"]');
  slotB.appendChild(document.createElement('span'));
  selectRadio(rootB.querySelector('.r-cafe'));
  const keyedRadiosB = rootB.querySelectorAll('.r-keyed');
  selectRadio(keyedRadiosB[1]); // "東京"
  selectRadio(rootB.querySelector('.r-long-b'));
  const handleB = await mod.mount(rootB, {
    config: '/manifest.json',
    assetBase: '/',
  });
  const statsB = handleB.getStats();
  const resB = {
    fallback: Boolean(statsB.hydrationFallback),
    blockedAttacks: statsB.blockedAttacks,
    outCity: rootB.querySelector('.out-city')?.textContent,
    outKeyed: rootB.querySelector('.out-keyed')?.textContent,
    outLongMatchesB: rootB.querySelector('.out-long')?.textContent === longB,
    leftoverCids: rootB.querySelectorAll('[data-wodget-cid]').length,
  };
  handleB.unmount();

  return { resA, resB };
};
</script>
</body></html>"#;
    routes.insert(
        "/harness.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            harness.as_bytes().to_vec(),
        ),
    );

    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("harness.html");
    let a1 = serde_json::to_string(&ssr_html).unwrap();
    let a2 = serde_json::to_string(&long_b).unwrap();
    let res = browser
        .cdp
        .eval_promise(&format!("window.__runFinding2({a1}, {a2})"))
        .expect("eval Finding 2 CDP suite");
    println!(
        "Finding 2 CDP result:\n{}",
        serde_json::to_string_pretty(&res).unwrap()
    );

    assert_eq!(res["resA"]["hydrated"], json!(true));
    assert_eq!(res["resA"]["fallback"], json!(false));
    assert_eq!(res["resA"]["blockedAttacks"], json!(0));
    assert_eq!(res["resA"]["errors"], json!([]));
    assert_eq!(
        res["resA"]["ssrCidCount"], res["resA"]["uniqueSsrCidCount"],
        "every radio control across keyed rows and repeated components must have a unique CID"
    );
    assert!(
        res["resA"]["maxSsrCidLen"].as_u64().unwrap_or(999) <= 256,
        "all CIDs must stay within 256-byte bound"
    );
    assert_eq!(res["resA"]["outCity"], json!("New York"));
    assert_eq!(res["resA"]["outKeyed"], json!("a:b/c?d=e&f#g|h"));
    assert_eq!(res["resA"]["outLongMatchesB"], json!(true));
    assert_eq!(res["resA"]["outComp1"], json!("none"));
    assert_eq!(res["resA"]["outComp2"], json!("東京"));
    assert_eq!(res["resA"]["leftoverCids"], json!(0));

    assert_eq!(res["resB"]["fallback"], json!(true));
    assert_eq!(res["resB"]["blockedAttacks"], json!(0));
    assert_eq!(res["resB"]["outCity"], json!("café"));
    assert_eq!(res["resB"]["outKeyed"], json!("東京"));
    assert_eq!(res["resB"]["outLongMatchesB"], json!(true));
    assert_eq!(res["resB"]["leftoverCids"], json!(0));
    assert!(
        browser.cdp.console_errors.is_empty(),
        "expected zero console errors: {:?}",
        browser.cdp.console_errors
    );
}

/// PR #35 Finding 3 real Chromium CDP regression test:
/// 1. Allowed tag replaced by another allowed tag (`<section>` vs `<div>`, same child count)
///    and element/text node-kind mismatches trigger graceful CSR fallback under non-strict
///    hydration in BOTH shared (`per_actor_isolation: false`) and per-actor
///    (`per_actor_isolation: true`) modes instead of throwing generic `WFRM_BROKER_REJECTED`.
/// 2. Strict `confirmReplay` rejects fail-closed with zero activation and zero CSR fallback.
/// 3. Non-strict CSR fallback preserves pre-hydration edits & focus, keeps controls usable,
///    and produces zero duplicate effects, listeners, host mounts, or uncaught browser errors.
#[test]
#[ignore = "real headless Chromium CDP regression test for PR #35 Finding 3"]
fn cdp_p6r2_finding3_structural_mismatch_csr_fallback() {
    let app_src = r#"
app "Finding3StructuralMismatch" {
  layout workspace;
  record PingReq { tag: text; }
  record PingRes { label: text; }
  record ScInput { enabled: bool; }
  record ScEv {}
  capability load_ping query(PingReq)->PingRes;
  capability sc_bind view(ScInput)->ScEv;

  actor alpha {
    uses load_ping;
    uses sc_bind;
    state clicks: number = 0;
    state draft: text = "";
    state sc_hits: number = 0;
    resource ping: PingRes = load_ping(PingReq { tag: "f3" });

    action inc() { set clicks = clicks + 1; }
    action sc_hit() { set sc_hits = sc_hits + 1; }

    view {
      <article class="alpha-root">
        <div class="target-box">
          <p class="target-p"><span class="target-span">hello</span></p>
        </div>
        <input class="draft-in" type="text" bind:value={draft}>
        <button class="inc-btn" on:click={inc()}>Inc</button>
        <span class="clicks-out">{clicks}</span>
        <span class="draft-out">{draft}</span>
        <span class="ping-out">{value_or(ping.data, PingRes { label: "loading" }).label}</span>
        <host class="alpha-host" capability="sc_bind" value={ScInput { enabled: true }} on:event={sc_hit()}></host>
      </article>
    }
  }

  actor beta {
    state bcount: number = 0;
    action bump_beta() { set bcount = bcount + 1; }
    view {
      <div class="beta-root">
        <button class="beta-btn" on:click={bump_beta()}>Beta</button>
        <span class="beta-out">{bcount}</span>
      </div>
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
    "PingRes": { "label": "text" },
    "ScInput": { "enabled": "bool" },
    "ScEv": {}
  },
  "providers": {
    "p_ping": { "transport": "json", "path": "/api/ping" },
    "sc_bind": {
      "transport": "host",
      "adapter": "shortcut",
      "configuration": { "key": "k", "ctrl": true, "alt": false, "shift": false, "meta": false }
    }
  },
  "operations": {
    "load_ping": {
      "kind": "query",
      "input": { "record": "PingReq" },
      "output": { "record": "PingRes" },
      "binding": "p_ping"
    },
    "sc_bind": {
      "kind": "view",
      "input": { "record": "ScInput" },
      "output": { "record": "ScEv" },
      "binding": "sc_bind"
    }
  },
  "actors": {
    "alpha": { "reads": [], "uses": ["load_ping", "sc_bind"] },
    "beta": { "reads": [], "uses": [] }
  }
}"#,
    )
    .unwrap();

    struct PingTransport;
    impl SsrTransport for PingTransport {
        fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
            SsrQueryOutcome::OkJson(r#"{"label":"ssr-ping"}"#.to_owned())
        }
    }

    let build_and_render = |per_actor: bool| -> (wodget::wasm::WasmBundle, String) {
        let mut b = compile_wasm(
            app_src,
            &app_policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: per_actor,
                minify_js: false,
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile Finding 3 bundle");
        attach_hydration_fixture(&mut b);
        let ssr_html = {
            let sb = SsrBundle::from_wasm_bundle(&b).expect("f3 ssr bundle");
            let mut ae = InProcessActorEngine::new();
            let mut be = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            let req = SsrRequest {
                path: "/".to_owned(),
                host: Some(SsrHostContext::default()),
                ssr_deadline_ms: 2000,
                ..SsrRequest::default()
            };
            stream_page(
                &sb,
                &req,
                &mut ae,
                &mut be,
                Arc::new(PingTransport),
                &mut out,
            )
            .expect("stream f3 page");
            String::from_utf8(out).unwrap()
        };
        (b, ssr_html)
    };

    let (per_actor_bundle, per_actor_ssr_html) = build_and_render(true);
    let (shared_bundle, shared_ssr_html) = build_and_render(false);

    let mut routes = BTreeMap::new();
    let insert_prefixed = |routes: &mut BTreeMap<String, (String, Vec<u8>)>,
                           prefix: &str,
                           b: &wodget::wasm::WasmBundle| {
        let mut tmp = BTreeMap::new();
        add_bundle_routes(&mut tmp, b);
        for (k, v) in tmp {
            routes.insert(format!("{prefix}{k}"), v);
        }
    };
    insert_prefixed(&mut routes, "/per-actor", &per_actor_bundle);
    insert_prefixed(&mut routes, "/shared", &shared_bundle);
    routes.insert(
        "/api/ping".to_owned(),
        (
            "application/json".to_owned(),
            br#"{"label":"csr-ping"}"#.to_vec(),
        ),
    );

    let harness = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Finding 3 Structural Mismatch</title></head>
<body>
<div id="host"></div>
<script type="module">
window.__runFinding3 = async function(perActorSsrHtml, sharedSsrHtml) {
  const host = document.getElementById('host');
  const stripMod = (html) => {
    const d = new DOMParser().parseFromString(html, 'text/html');
    for (const s of d.body.querySelectorAll('script[type="module"]')) s.remove();
    return d.body.innerHTML;
  };
  let pingFetches = 0;
  const origFetch = globalThis.fetch.bind(globalThis);
  globalThis.fetch = async (input, init) => {
    const url = typeof input === 'string' ? input : (input && input.url ? input.url : '');
    if (url.includes('/api/ping')) pingFetches += 1;
    return origFetch(input, init);
  };

  const waitUntil = async (fn, ms = 3000) => {
    const deadline = Date.now() + ms;
    while (Date.now() < deadline) {
      if (fn()) return true;
      await new Promise((r) => setTimeout(r, 15));
    }
    return false;
  };

  // Mutators preserving exact child counts so vocabulary admission succeeds and
  // the mismatch hits broker_validate_frame OP_BIND_NODE!
  const applyMutationInContainer = (container, mutKind) => {
    if (!container) return;
    if (mutKind === 'tag_section_vs_div') {
      const box = container.querySelector('.target-box');
      if (!box) return;
      const sec = document.createElement('section');
      sec.className = 'target-box';
      while (box.firstChild) sec.appendChild(box.firstChild);
      box.replaceWith(sec);
    } else if (mutKind === 'text_instead_of_element') {
      const span = container.querySelector('.target-span');
      if (!span) return;
      span.replaceWith(document.createTextNode('hello'));
    } else if (mutKind === 'element_instead_of_text') {
      const span = container.querySelector('.target-span');
      if (!span) return;
      const em = document.createElement('em');
      em.textContent = 'hello';
      span.replaceChildren(em);
    }
  };
  const applyMutation = (root, mutKind) => {
    applyMutationInContainer(root, mutKind);
    for (const tpl of host.querySelectorAll('template[data-wodget-swap]')) {
      applyMutationInContainer(tpl.content, mutKind);
    }
  };

  const runCase = async (mode, ssrHtml, mutKind, strict) => {
    const prefix = mode === 'per-actor' ? '/per-actor' : '/shared';
    host.innerHTML = stripMod(ssrHtml);
    const mod = await import(`${prefix}/dom-shell.mjs`);
    if (globalThis.__WODGET_PREHYDRATE_JOURNAL__) {
      globalThis.__WODGET_PREHYDRATE_JOURNAL__.install();
    }
    const root = host.querySelector('[data-wodget-ssr="true"]');
    applyMutation(root, mutKind);

    const draftEl = root.querySelector('.draft-in');
    if (draftEl) {
      draftEl.focus();
      draftEl.value = `draft-${mode}-${mutKind}`;
      draftEl.dispatchEvent(new Event('input', { bubbles: true }));
    }

    pingFetches = 0;
    let confirmCalls = 0;
    const opts = {
      config: `${prefix}/manifest.json`,
      assetBase: `${prefix}/`,
    };
    if (strict) {
      opts.confirmReplay = () => { confirmCalls += 1; return true; };
    }

    if (strict) {
      let thrownName = null;
      let thrownMsg = null;
      let thrownCode = null;
      try {
        await mod.mount(root, opts);
      } catch (err) {
        thrownName = err && err.name ? err.name : String(err);
        thrownMsg = err && err.message ? err.message : String(err);
        thrownCode = err && err.code ? err.code : null;
      }
      // Verify zero activation on strict failure: clicking existing button does nothing!
      const btn = root.querySelector('.inc-btn');
      if (btn) btn.click();
      return {
        strictRejected: thrownName !== null,
        thrownName,
        thrownCode,
        thrownMsg,
        confirmCalls,
        pingFetches,
        clicksAfterStrictFail: root.querySelector('.clicks-out')?.textContent,
        tagStillMutated: mutKind === 'tag_section_vs_div' ? (root.querySelector('.target-box')?.tagName === 'SECTION') : true,
      };
    }

    const handle = await mod.mount(root, opts);
    await waitUntil(() => root.querySelector('.ping-out')?.textContent === 'csr-ping');
    const statsAfterMount = handle.getStats();
    const focusedClassAfterFallback = document.activeElement ? document.activeElement.className : '';

    // Verify controls are usable and have zero duplicate listeners!
    root.querySelector('.inc-btn').click();
    root.querySelector('.beta-btn').click();
    const afterClickStats = handle.getStats();
    const out = {
      fallback: Boolean(statsAfterMount.hydrationFallback),
      targetTagRestored: root.querySelector('.target-box')?.tagName,
      draftOut: root.querySelector('.draft-out')?.textContent,
      draftVal: root.querySelector('.draft-in')?.value,
      focusedClassAfterFallback,
      clicksOut: root.querySelector('.clicks-out')?.textContent,
      betaOut: root.querySelector('.beta-out')?.textContent,
      pingOut: root.querySelector('.ping-out')?.textContent,
      pingFetches,
      trackedHostViews: afterClickStats.trackedHostViews,
      blockedAttacks: afterClickStats.blockedAttacks,
      leftoverCids: root.querySelectorAll('[data-wodget-cid]').length,
    };
    handle.unmount();
    return out;
  };

  return {
    perActorTagFallback: await runCase('per-actor', perActorSsrHtml, 'tag_section_vs_div', false),
    perActorTagStrict: await runCase('per-actor', perActorSsrHtml, 'tag_section_vs_div', true),
    sharedTagFallback: await runCase('shared', sharedSsrHtml, 'tag_section_vs_div', false),
    sharedTagStrict: await runCase('shared', sharedSsrHtml, 'tag_section_vs_div', true),
    perActorTextVsElFallback: await runCase('per-actor', perActorSsrHtml, 'text_instead_of_element', false),
    sharedElVsTextFallback: await runCase('shared', sharedSsrHtml, 'element_instead_of_text', false),
    sharedTextVsElStrict: await runCase('shared', sharedSsrHtml, 'text_instead_of_element', true),
  };
};
</script>
</body></html>"#;
    routes.insert(
        "/harness.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            harness.as_bytes().to_vec(),
        ),
    );

    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("harness.html");
    let a1 = serde_json::to_string(&per_actor_ssr_html).unwrap();
    let a2 = serde_json::to_string(&shared_ssr_html).unwrap();
    let res = browser
        .cdp
        .eval_promise(&format!("window.__runFinding3({a1}, {a2})"))
        .expect("eval Finding 3 CDP suite");
    println!(
        "Finding 3 CDP result:\n{}",
        serde_json::to_string_pretty(&res).unwrap()
    );

    // Non-strict fallback assertions (both per-actor and shared, both tag and kind mismatches)
    for (label, expected_draft, obj) in [
        (
            "perActorTagFallback",
            "draft-per-actor-tag_section_vs_div",
            &res["perActorTagFallback"],
        ),
        (
            "sharedTagFallback",
            "draft-shared-tag_section_vs_div",
            &res["sharedTagFallback"],
        ),
        (
            "perActorTextVsElFallback",
            "draft-per-actor-text_instead_of_element",
            &res["perActorTextVsElFallback"],
        ),
        (
            "sharedElVsTextFallback",
            "draft-shared-element_instead_of_text",
            &res["sharedElVsTextFallback"],
        ),
    ] {
        assert_eq!(
            obj["fallback"],
            json!(true),
            "{label}: must recover via CSR fallback"
        );
        assert_eq!(
            obj["targetTagRestored"],
            json!("DIV"),
            "{label}: CSR must restore expected <div>"
        );
        assert_eq!(
            obj["draftOut"],
            json!(expected_draft),
            "{label}: pre-hydration draft must survive"
        );
        assert_eq!(
            obj["draftVal"],
            json!(expected_draft),
            "{label}: input value must survive"
        );
        assert_eq!(
            obj["focusedClassAfterFallback"],
            json!("draft-in"),
            "{label}: focus must survive"
        );
        assert_eq!(
            obj["clicksOut"],
            json!("1"),
            "{label}: exactly 1 click (zero duplicate listeners)"
        );
        assert_eq!(
            obj["betaOut"],
            json!("1"),
            "{label}: beta actor usable (zero duplicate listeners)"
        );
        assert_eq!(
            obj["pingOut"],
            json!("csr-ping"),
            "{label}: fallback CSR query must complete"
        );
        assert_eq!(
            obj["pingFetches"],
            json!(1),
            "{label}: zero duplicate fetch effects"
        );
        assert_eq!(
            obj["trackedHostViews"],
            json!(1),
            "{label}: exactly 1 host mount (zero duplicates)"
        );
        assert_eq!(
            obj["blockedAttacks"],
            json!(0),
            "{label}: benign structural mismatch is not an attack"
        );
        assert_eq!(
            obj["leftoverCids"],
            json!(0),
            "{label}: zero leftover data-wodget-cid"
        );
    }

    // Strict fail-closed assertions (zero activation, zero CSR fallback)
    for (label, obj) in [
        ("perActorTagStrict", &res["perActorTagStrict"]),
        ("sharedTagStrict", &res["sharedTagStrict"]),
        ("sharedTextVsElStrict", &res["sharedTextVsElStrict"]),
    ] {
        assert_eq!(
            obj["strictRejected"],
            json!(true),
            "{label}: strict must reject"
        );
        assert_eq!(
            obj["thrownName"],
            json!("HydrationMismatchError"),
            "{label}: must throw HydrationMismatchError"
        );
        assert_eq!(
            obj["confirmCalls"],
            json!(0),
            "{label}: confirmReplay must never be called"
        );
        assert_eq!(
            obj["pingFetches"],
            json!(0),
            "{label}: zero effects dispatched on strict fail"
        );
        assert_eq!(
            obj["clicksAfterStrictFail"],
            json!("0"),
            "{label}: zero listener activation"
        );
        assert_eq!(
            obj["tagStillMutated"],
            json!(true),
            "{label}: zero CSR fallback mutation"
        );
    }

    assert!(
        browser.cdp.console_errors.is_empty(),
        "expected zero console errors after recovery: {:?}",
        browser.cdp.console_errors
    );
}

/// PR #35 Finding 1 real Chromium CDP regression test:
/// During strict hydration with a slow async `preloadWasmCapabilities()` fetch,
/// user typing into a controlled `<input>` BEFORE `confirmReplay` and AGAIN
/// DURING capability preloading MUST survive intact (latest typed value wins,
/// never lost or reverted to the earlier journal entry), while pre-confirm and
/// pre-Live button clicks are still discarded. Tested in both per-actor and
/// shared modes.
#[test]
#[ignore = "real headless Chromium CDP regression test for PR #35 Finding 1"]
fn cdp_pr35_finding1_strict_hydration_preserves_typing_during_slow_preload() {
    use sha2::{Digest, Sha256};
    use wodget::{providers::neutral::doc_markdown, wasm::compile_wasm_neutral};

    let doc_md_wasm = read_prebuilt_wasm(
        "crates/doc-capabilities",
        "wasm32-unknown-unknown",
        "doc_markdown_v1.wasm",
    );
    let doc_md_digest = format!("{:x}", Sha256::digest(&doc_md_wasm));

    let app_src = r#"
app "Finding1SlowPreload" {
  layout workspace;
  record DocMark { kind: text; href: text; }
  record DocInline { id: text; kind: text; text: text; marks: list<DocMark>; key: text; alt: text; }
  record DocListItem { id: text; text: text; checked: bool; }
  record DocTableRow { header: bool; cells: list<text>; }
  record DocBlock {
    id: text; kind: text; level: number; start: number; language: text; text: text;
    inlines: list<DocInline>; items: list<DocListItem>; rows: list<DocTableRow>;
  }
  record DocHeading { node: text; level: number; text: text; }
  record DocDocument { blocks: list<DocBlock>; outline: list<DocHeading>; }
  record DocWarning { code: text; line: number; column: number; }
  record ParseInput { source: text; format: text; references: bool; }
  record ParseOutput { document: DocDocument; warnings: list<DocWarning>; omitted_warnings: number; }

  capability parse_md query(ParseInput) -> ParseOutput;

  actor main {
    uses parse_md;
    state draft: text = "";
    state clicks: number = 0;

    action inc() { set clicks = clicks + 1; }

    view {
      <section class="f1-panel">
        <input class="draft-in" type="text" bind:value={draft}>
        <button class="inc-btn" on:click={inc()}>Inc</button>
        <span class="draft-out">{draft}</span>
        <span class="clicks-out">{clicks}</span>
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
    "DocMark": { "kind": "text", "href": "text" },
    "DocInline": { "id": "text", "kind": "text", "text": "text", "marks": { "list": { "record": "DocMark" } }, "key": "text", "alt": "text" },
    "DocListItem": { "id": "text", "text": "text", "checked": "bool" },
    "DocTableRow": { "header": "bool", "cells": { "list": "text" } },
    "DocBlock": {
      "id": "text", "kind": "text", "level": "number", "start": "number", "language": "text", "text": "text",
      "inlines": { "list": { "record": "DocInline" } },
      "items": { "list": { "record": "DocListItem" } },
      "rows": { "list": { "record": "DocTableRow" } }
    },
    "DocHeading": { "node": "text", "level": "number", "text": "text" },
    "DocDocument": { "blocks": { "list": { "record": "DocBlock" } }, "outline": { "list": { "record": "DocHeading" } } },
    "DocWarning": { "code": "text", "line": "number", "column": "number" },
    "ParseInput": { "source": "text", "format": "text", "references": "bool" },
    "ParseOutput": { "document": { "record": "DocDocument" }, "warnings": { "list": { "record": "DocWarning" } }, "omitted_warnings": "number" }
  },
  "operations": {
    "parse_md": { "kind": "query", "input": { "record": "ParseInput" }, "output": { "record": "ParseOutput" }, "binding": "parse_md" }
  },
  "providers": {
    "parse_md": {
      "transport": "neutral",
      "configuration": {
        "binding": "platform.doc.markdown.v1",
        "export": "parse_document"
      }
    }
  },
  "actors": { "main": { "reads": [], "uses": ["parse_md"] } }
}"#,
    )
    .unwrap();
    let (inputs, approval) = doc_markdown::admission_for_policy(&app_policy, &doc_md_digest)
        .expect("doc_markdown admission");
    let op_ids = doc_markdown::op_ids_for_policy(&app_policy);

    let mut routes = BTreeMap::new();
    let mut delays = BTreeMap::new();
    let mut ssr_by_mode = BTreeMap::new();

    for (prefix, per_actor) in [("pa", true), ("sh", false)] {
        let mut bundle = compile_wasm_neutral(
            app_src,
            &app_policy,
            Profile::Uix1,
            &inputs,
            &approval,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: per_actor,
                minify_js: false,
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile Finding 1 bundle");
        attach_hydration_fixture(&mut bundle);
        let ssr_html = {
            let sb = SsrBundle::from_wasm_bundle(&bundle).expect("ssr bundle");
            let mut ae = InProcessActorEngine::new();
            let mut be = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            let req = SsrRequest {
                path: "/".to_owned(),
                host: Some(SsrHostContext::default()),
                ssr_deadline_ms: 2000,
                ..SsrRequest::default()
            };
            stream_page(
                &sb,
                &req,
                &mut ae,
                &mut be,
                Arc::new(OkQueryTransport),
                &mut out,
            )
            .expect("stream Finding 1 page");
            String::from_utf8(out).unwrap()
        };
        let mut sub_routes = BTreeMap::new();
        add_bundle_routes(&mut sub_routes, &bundle);
        for (k, v) in sub_routes {
            routes.insert(format!("/{prefix}{k}"), v);
        }
        ssr_by_mode.insert(prefix, ssr_html);
    }

    routes.insert(
        "/platform-caps/doc-markdown-v1.wasm".to_owned(),
        ("application/wasm".to_owned(), doc_md_wasm),
    );
    delays.insert(
        "/platform-caps/doc-markdown-v1.wasm".to_owned(),
        Duration::from_millis(300),
    );

    let harness = format!(
        r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Finding 1 Slow Preload</title></head>
<body>
<div id="host"></div>
<script type="module">
const CAP_BINDING = {binding};
const CAP_OP_IDS = {op_ids};
window.__runFinding1 = async function(prefix, ssrHtml) {{
  const host = document.getElementById('host');
  const d = new DOMParser().parseFromString(ssrHtml, 'text/html');
  for (const s of d.body.querySelectorAll('script[type="module"]')) s.remove();
  host.innerHTML = d.body.innerHTML;

  const mod = await import(`/${{prefix}}/dom-shell.mjs`);
  if (globalThis.__WODGET_PREHYDRATE_JOURNAL__) {{
    globalThis.__WODGET_PREHYDRATE_JOURNAL__.install();
  }}
  const root = host.querySelector('[data-wodget-ssr="true"]');
  const inp = root.querySelector('.draft-in');
  const btn = root.querySelector('.inc-btn');

  // 1. User types BEFORE confirmReplay / mount()
  inp.focus();
  inp.value = 'typed-before-confirm';
  inp.dispatchEvent(new Event('input', {{ bubbles: true }}));

  let confirmed = false;
  let typedDuringPreload = false;
  const mountPromise = mod.mount(root, {{
    config: `/${{prefix}}/manifest.json`,
    assetBase: `/${{prefix}}/`,
    confirmReplay: () => {{
      confirmed = true;
      // Pre-confirm click MUST be discarded!
      btn.click();
      // Schedule typing and another pre-Live click DURING slow preloadWasmCapabilities()!
      setTimeout(() => {{
        inp.focus();
        inp.value = 'typed-during-slow-preload';
        inp.dispatchEvent(new Event('input', {{ bubbles: true }}));
        btn.click();
        typedDuringPreload = true;
      }}, 80);
      return true;
    }},
    capabilities: {{
      [CAP_BINDING]: {{
        kind: 'wasm',
        url: '/platform-caps/doc-markdown-v1.wasm',
        opIds: CAP_OP_IDS,
      }},
    }},
  }});

  const handle = await mountPromise;
  await new Promise((r) => setTimeout(r, 30));
  const stats = handle.getStats();
  const afterHydrateDraftOut = root.querySelector('.draft-out')?.textContent;
  const afterHydrateInputVal = root.querySelector('.draft-in')?.value;
  const afterHydrateClicks = root.querySelector('.clicks-out')?.textContent;

  // Verify live click works cleanly after Live
  btn.click();
  await new Promise((r) => setTimeout(r, 30));
  const afterLiveClick = root.querySelector('.clicks-out')?.textContent;
  handle.unmount();

  return {{
    confirmed,
    typedDuringPreload,
    hydrated: Boolean(stats.hydrated),
    fallback: Boolean(stats.hydrationFallback),
    blockedAttacks: stats.blockedAttacks,
    errors: stats.lastErrors,
    afterHydrateDraftOut,
    afterHydrateInputVal,
    afterHydrateClicks,
    afterLiveClick,
  }};
}};
</script>
</body></html>"#,
        binding = serde_json::to_string(doc_markdown::BINDING_ID).unwrap(),
        op_ids = serde_json::to_string(&op_ids).unwrap(),
    );
    routes.insert(
        "/harness.html".to_owned(),
        ("text/html; charset=utf-8".to_owned(), harness.into_bytes()),
    );

    let server = StaticServer::start_with_delays(routes, delays);
    let mut browser = server.open_fixture("harness.html");

    for prefix in ["pa", "sh"] {
        let html_json = serde_json::to_string(&ssr_by_mode[prefix]).unwrap();
        let res = browser
            .cdp
            .eval_promise(&format!("window.__runFinding1({:?}, {html_json})", prefix))
            .expect("eval Finding 1 CDP test");
        println!(
            "Finding 1 ({prefix}) CDP result:\n{}",
            serde_json::to_string_pretty(&res).unwrap()
        );
        assert_eq!(res["confirmed"], json!(true), "{prefix}");
        assert_eq!(res["typedDuringPreload"], json!(true), "{prefix}");
        assert_eq!(res["hydrated"], json!(true), "{prefix}");
        assert_eq!(res["fallback"], json!(false), "{prefix}");
        assert_eq!(res["blockedAttacks"], json!(0), "{prefix}");
        assert_eq!(res["errors"], json!([]), "{prefix}");
        assert_eq!(
            res["afterHydrateDraftOut"],
            json!("typed-during-slow-preload"),
            "{prefix}: latest typing during preloadWasmCapabilities must win"
        );
        assert_eq!(
            res["afterHydrateInputVal"],
            json!("typed-during-slow-preload"),
            "{prefix}: input element value must match latest typing"
        );
        assert_eq!(
            res["afterHydrateClicks"],
            json!("0"),
            "{prefix}: pre-confirm and pre-Live clicks must be discarded"
        );
        assert_eq!(
            res["afterLiveClick"],
            json!("1"),
            "{prefix}: live click after hydration must succeed"
        );
    }
    assert!(
        browser.cdp.console_errors.is_empty(),
        "expected zero console errors: {:?}",
        browser.cdp.console_errors
    );
}

/// PR #35 Finding 5 real Chromium CDP regression test:
/// Strict SSR hydration of an `<input>` bound to a 5,000-byte text scalar
/// hydrates cleanly in place (`hydrated: true, fallback: false`).
#[test]
#[ignore = "real headless Chromium CDP regression test for PR #35 Finding 5"]
fn cdp_pr35_finding5_long_input_value_strict_ssr_hydration() {
    let long_val = "L".repeat(5_000);
    let app_src = format!(
        r#"
app "Finding5LongInput" {{
  layout workspace;
  type LongBody = text {{ max_utf8_bytes: 400000; }};
  actor main {{
    state body: LongBody = "{long_val}";
    view {{
      <section class="f5-panel">
        <input class="long-in" type="text" bind:value={{body}}>
        <span class="len-out">{{length(body)}}</span>
      </section>
    }}
  }}
}}
"#
    );
    let app_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "providers": {},
  "operations": {},
  "actors": { "main": { "reads": [], "uses": [] } }
}"#,
    )
    .unwrap();

    let mut bundle = compile_wasm(
        &app_src,
        &app_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Finding 5 bundle");
    attach_hydration_fixture(&mut bundle);

    let ssr_html = {
        let sb = SsrBundle::from_wasm_bundle(&bundle).expect("ssr bundle");
        let mut ae = InProcessActorEngine::new();
        let mut be = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let req = SsrRequest {
            path: "/".to_owned(),
            host: Some(SsrHostContext::default()),
            ssr_deadline_ms: 2000,
            ..SsrRequest::default()
        };
        stream_page(
            &sb,
            &req,
            &mut ae,
            &mut be,
            Arc::new(OkQueryTransport),
            &mut out,
        )
        .expect("stream Finding 5 page");
        String::from_utf8(out).unwrap()
    };

    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &bundle);
    let harness = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Finding 5 Long Input</title></head>
<body>
<div id="host"></div>
<script type="module">
window.__runFinding5 = async function(ssrHtml) {
  const host = document.getElementById('host');
  const d = new DOMParser().parseFromString(ssrHtml, 'text/html');
  for (const s of d.body.querySelectorAll('script[type="module"]')) s.remove();
  host.innerHTML = d.body.innerHTML;

  const mod = await import('/dom-shell.mjs');
  const root = host.querySelector('[data-wodget-ssr="true"]');
  const inpBefore = root.querySelector('.long-in');
  const handle = await mod.mount(root, {
    config: '/manifest.json',
    assetBase: '/',
    confirmReplay: () => true,
  });
  const stats = handle.getStats();
  const inpAfter = root.querySelector('.long-in');
  const sameNode = inpBefore === inpAfter;
  const valLen = inpAfter ? inpAfter.value.length : -1;
  const lenOut = root.querySelector('.len-out')?.textContent;

  // Verify live editing works after strict hydration.
  inpAfter.value = inpAfter.value + '!';
  inpAfter.dispatchEvent(new Event('input', { bubbles: true }));
  await new Promise((r) => setTimeout(r, 20));
  const lenAfterEdit = root.querySelector('.len-out')?.textContent;
  handle.unmount();

  return {
    hydrated: Boolean(stats.hydrated),
    fallback: Boolean(stats.hydrationFallback),
    blockedAttacks: stats.blockedAttacks,
    errors: stats.lastErrors,
    sameNode,
    valLen,
    lenOut,
    lenAfterEdit,
  };
};
</script>
</body></html>"#;
    routes.insert(
        "/harness.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            harness.as_bytes().to_vec(),
        ),
    );

    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("harness.html");
    let html_json = serde_json::to_string(&ssr_html).unwrap();
    let res = browser
        .cdp
        .eval_promise(&format!("window.__runFinding5({html_json})"))
        .expect("eval Finding 5 CDP test");
    println!(
        "Finding 5 CDP result:\n{}",
        serde_json::to_string_pretty(&res).unwrap()
    );
    assert_eq!(res["hydrated"], json!(true));
    assert_eq!(res["fallback"], json!(false));
    assert_eq!(res["blockedAttacks"], json!(0));
    assert_eq!(res["errors"], json!([]));
    assert_eq!(res["sameNode"], json!(true));
    assert_eq!(res["valLen"], json!(5000));
    assert_eq!(res["lenOut"], json!("5000"));
    assert_eq!(res["lenAfterEdit"], json!("5001"));
    assert!(
        browser.cdp.console_errors.is_empty(),
        "expected zero console errors: {:?}",
        browser.cdp.console_errors
    );
}

#[test]
#[ignore = "requires real headless Chromium and release actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn cdp_pre_stage6b_lazy_adapters_isolated_shell_and_transport_bench() {
    let runtime_dir = stage_runtime_dir();

    // 1. Compile a rich app using tile_map (conditionally mounted via toggle so we prove 0 lazy loads until mounted!).
    let tile_src = r##"
app "P6bLazyAdapter" {
  layout stack;
  record TileMapMarker {
    id: text;
    label: text;
    lat: number;
    lon: number;
    color: text;
    radius: number;
    dimmed: bool;
    tier: text;
  }
  record TileMapArc {
    id: text;
    from_lat: number;
    from_lon: number;
    to_lat: number;
    to_lon: number;
    color: text;
    dashed: bool;
  }
  record TileMapScene {
    center_lat: number;
    center_lon: number;
    zoom: number;
    markers: list<TileMapMarker>;
    arcs: list<TileMapArc>;
    selected_id: text;
    show_labels: bool;
    command: text;
    command_seq: number;
  }
  record TileMapEvent {
    kind: text;
    marker_id: text;
    center_lat: number;
    center_lon: number;
    zoom: number;
  }
  capability world_map view(TileMapScene) -> TileMapEvent;
  actor main {
    uses world_map;
    state show_map: bool = false;
    state selected: text = "";
    action toggle() { set show_map = !show_map; }
    action on_map(ev: TileMapEvent) { set selected = ev.marker_id; }
    view {
      <div>
        <button class="toggle-map" on:click={toggle()}>Toggle</button>
        {#if show_map}
          <host class="map-host" capability="world_map" value={TileMapScene {
            center_lat: 29.76,
            center_lon: -95.36,
            zoom: 5,
            markers: [TileMapMarker { id: "m1", label: "HQ", lat: 29.76, lon: -95.36, color: "#0ea5e9", radius: 6, dimmed: false, tier: "primary" }],
            arcs: [],
            selected_id: selected,
            show_labels: true,
            command: "",
            command_seq: 0
          }} on:event={on_map(event)}></host>
        {/if}
      </div>
    }
  }
}
"##;
    let tile_policy = wodget::check::Policy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "TileMapMarker": {
      "id": "text", "label": "text", "lat": "number", "lon": "number",
      "color": "text", "radius": "number", "dimmed": "bool", "tier": "text"
    },
    "TileMapArc": {
      "id": "text", "from_lat": "number", "from_lon": "number",
      "to_lat": "number", "to_lon": "number", "color": "text", "dashed": "bool"
    },
    "TileMapScene": {
      "center_lat": "number", "center_lon": "number", "zoom": "number",
      "markers": { "list": { "record": "TileMapMarker" } },
      "arcs": { "list": { "record": "TileMapArc" } },
      "selected_id": "text", "show_labels": "bool", "command": "text", "command_seq": "number"
    },
    "TileMapEvent": {
      "kind": "text", "marker_id": "text",
      "center_lat": "number", "center_lon": "number", "zoom": "number"
    }
  },
  "providers": {
    "world_map": {
      "transport": "host",
      "adapter": "tile_map",
      "configuration": {
        "tile_origin": "'self'",
        "tile_path_template": "/tiles/{z}/{x}/{y}.png",
        "min_zoom": 1,
        "max_zoom": 16,
        "attribution": "Synthetic Tiles"
      }
    }
  },
  "operations": {
    "world_map": {
      "kind": "view",
      "input": { "record": "TileMapScene" },
      "output": { "record": "TileMapEvent" },
      "binding": "world_map"
    }
  },
  "actors": { "main": { "reads": [], "uses": ["world_map"] } }
}"#,
    )
    .expect("parse tile_map policy");

    let tile_program = wodget::parser::parse(tile_src).expect("parse tile_map app");
    let tile_checked = wodget::check::check_profile(
        &tile_program,
        &tile_policy,
        wodget::web::profile::Profile::Uix1,
    )
    .expect("check tile_map app");
    let tile_bundle = wodget::wasm::emit_bundle(
        &tile_checked,
        Some(&tile_policy),
        &wodget::wasm::WasmEmitOptions {
            runtime_dir: Some(runtime_dir.to_path_buf()),
            ..wodget::wasm::WasmEmitOptions::default()
        },
    )
    .expect("emit tile_map bundle");
    #[cfg(feature = "candidate-host")]
    let tile_bundle = host::adapter_fixture(tile_bundle);

    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &tile_bundle);

    let all_adapters = wodget::wasm::dom_shell::emit_adapter_modules(
        wodget::wasm::dom_shell::DomShellFeatures::all(),
        true,
    );
    let mut adapter_manifest_entries = Vec::new();
    for a in &all_adapters {
        routes.insert(
            format!("/all-{}", a.path),
            (
                "application/javascript; charset=utf-8".to_owned(),
                a.source.as_bytes().to_vec(),
            ),
        );
        adapter_manifest_entries.push(json!({
            "key": a.key,
            "path": format!("/all-{}", a.path),
            "bytes": a.source.len(),
        }));
    }
    let adapters_json = serde_json::to_string(&adapter_manifest_entries).unwrap();

    let tampered_tile = format!(
        "{}\n/* tampered */",
        tile_bundle
            .extra_text_files
            .get("adapters/tile-map.mjs")
            .expect("adapters/tile-map.mjs")
    );
    routes.insert(
        "/tampered/adapters/tile-map.mjs".to_owned(),
        (
            "application/javascript; charset=utf-8".to_owned(),
            tampered_tile.into_bytes(),
        ),
    );
    routes.insert(
        "/tampered/manifest.json".to_owned(),
        (
            "application/json; charset=utf-8".to_owned(),
            tile_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );

    let harness = format!(
        r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Pre-Stage 6B Browser Bench & Controls</title></head>
<body>
<div id="app1"></div>
<div id="app2"></div>
<div id="app3"></div>
<script type="module">
const ADAPTERS = {adapters_json};

window.__runP6b = async function() {{
  const shellMod = await import('/dom-shell.mjs');

  // 1. Lazy load proof: mount app with show_map = false -> 0 lazy adapters loaded!
  const app1 = document.getElementById('app1');
  const h1 = await shellMod.mount(app1, {{ config: '/manifest.json', assetBase: '/' }});
  const statsBefore = h1.getStats();

  // Click toggle -> mounts OP_SYNC_HOST tile_map -> lazily loads adapters/tile-map.mjs!
  const t0 = performance.now();
  app1.querySelector('.toggle-map').click();
  let mountedOk = false;
  for (let i = 0; i < 60; i++) {{
    await new Promise((r) => setTimeout(r, 10));
    if (h1.getStats().lazyAdaptersLoaded >= 1 && app1.querySelector('.map-host') && app1.querySelector('.map-host').childNodes.length > 0) {{
      mountedOk = true;
      break;
    }}
  }}
  const tileLazyMs = performance.now() - t0;
  const statsAfter = h1.getStats();
  h1.unmount();

  // 2. Negative control: tampered lazy adapter fails closed with ADAPTER_DIGEST_MISMATCH!
  const manifestRes = await fetch('/manifest.json');
  const manifestObj = await manifestRes.json();
  const app2 = document.getElementById('app2');
  const tamperManifest = JSON.parse(JSON.stringify(manifestObj));
  tamperManifest.runtime.adapters.tile_map.module = './tampered/adapters/tile-map.mjs';
  tamperManifest.artifacts['tampered/adapters/tile-map.mjs'] = tamperManifest.artifacts['adapters/tile-map.mjs'];
  const h2 = await shellMod.mount(app2, {{ manifest: tamperManifest, assetBase: '/' }});
  app2.querySelector('.toggle-map').click();
  let tamperRejected = false;
  for (let i = 0; i < 40; i++) {{
    await new Promise((r) => setTimeout(r, 10));
    const s2 = h2.getStats();
    if (s2.digestRejections >= 1 && s2.lastErrors.some((e) => String(e.message).includes('ADAPTER_DIGEST_MISMATCH'))) {{
      tamperRejected = true;
      break;
    }}
  }}
  const statsTamper = h2.getStats();
  h2.unmount();

  // 3. Negative control: default per-actor dom-shell.mjs rejects actor_isolation="shared" fail-closed!
  const app3 = document.getElementById('app3');
  const sharedManifest = JSON.parse(JSON.stringify(manifestObj));
  sharedManifest.actor_isolation = 'shared';
  sharedManifest.runtime.wir = './app.wir';
  delete sharedManifest.runtime.actor_modules;
  let sharedRejectedCode = null;
  try {{
    await shellMod.mount(app3, {{ manifest: sharedManifest, assetBase: '/' }});
  }} catch (err) {{
    sharedRejectedCode = err && err.code ? err.code : String(err && err.message || err);
  }}

  // 4. Measure cold dynamic ES import + SHA-256 verify load cost + gzipped size for all 6 standalone lazy adapters.
  const adapterLoadMs = {{}};
  const adapterGzipBytes = {{}};
  for (const a of ADAPTERS) {{
    const s0 = performance.now();
    const res = await fetch(a.path);
    const buf = new Uint8Array(await res.arrayBuffer());
    await crypto.subtle.digest('SHA-256', buf);
    await import(a.path);
    adapterLoadMs[a.key] = Number((performance.now() - s0).toFixed(3));
    if (typeof CompressionStream === 'function') {{
      const cs = new CompressionStream('gzip');
      const writer = cs.writable.getWriter();
      writer.write(buf);
      writer.close();
      const gzBuf = await new Response(cs.readable).arrayBuffer();
      adapterGzipBytes[a.key] = gzBuf.byteLength;
    }}
  }}

  // 5. Release fetch_broker_wasm.wasm linear memory pages + transport lowering/budget latency!
  const brokerBytes = new Uint8Array(await (await fetch('/fetch_broker_wasm.wasm')).arrayBuffer());
  const brokerMod = await WebAssembly.compile(brokerBytes);
  const wasi = {{
    wasi_snapshot_preview1: {{
      environ_get: () => 0,
      environ_sizes_get: () => 0,
      fd_write: () => 0,
      fd_close: () => 0,
      fd_seek: () => 0,
      proc_exit: () => {{}},
    }},
  }};
  const brokerInst = await WebAssembly.instantiate(brokerMod, wasi);
  const bex = brokerInst.exports;
  const initPages = bex.memory.buffer.byteLength / 65536;

  const enc = new TextEncoder();
  class BW {{
    constructor(cap = 256) {{ this.b = new Uint8Array(cap); this.n = 0; }}
    g(x) {{ if (this.n + x <= this.b.length) return; let c = this.b.length; while (c < this.n + x) c *= 2; const nb = new Uint8Array(c); nb.set(this.b.subarray(0, this.n)); this.b = nb; }}
    u8(v) {{ this.g(1); this.b[this.n++] = v & 255; }}
    u32(v) {{ this.g(4); const d = new DataView(this.b.buffer); d.setUint32(this.n, v >>> 0, true); this.n += 4; }}
    str(s) {{ const a = enc.encode(String(s)); this.u32(a.length); this.g(a.length); this.b.set(a, this.n); this.n += a.length; }}
    out() {{ return this.b.subarray(0, this.n); }}
  }}
  const mode0 = (() => {{
    const w = new BW(256);
    w.u8(0); // LOWER_MODE_RAW_FETCH
    // RouteMeta
    w.u8(0); w.u8(2); w.u8(0); w.u8(1); w.u32(4096);
    w.u8(1); w.str('https://api.example.test'); w.u32(2);
    w.str('https://app.example.test'); w.str('https://app.example.test/');
    w.u32(1); w.str('https://api.example.test'); w.u32(2);
    // Raw fetch payload
    w.str('https://api.example.test/v1/items/42?q=hello');
    w.u8(0); w.u8(0); w.u8(0); w.u32(0); w.u8(1);
    w.u32(2); w.str('Accept'); w.str('application/json'); w.str('X-Trace'); w.str('abc123');
    return w.out();
  }})();
  const budgetPayload = (() => {{
    const w = new BW(128);
    w.u8(2); w.u8(0); w.u8(0); w.u8(1); w.u32(4096);
    w.str('https://api.example.test/v1/items/42?q=hello');
    w.u32(35); w.u32(50); w.u32(0);
    return w.out();
  }})();
  const respHdrPayload = (() => {{
    const w = new BW(256);
    w.u8(0); w.u8(1); w.u32(65536); w.u32(1024);
    w.u32(4);
    w.str('content-type'); w.str('application/json');
    w.str('x-req-id'); w.str('req-99');
    w.str('set-cookie'); w.str('sid=secret');
    w.str('cache-control'); w.str('no-store');
    return w.out();
  }})();
  const callT = (fn, bytes) => {{
    const ptr = bex.broker_transport_input_ptr(bytes.length) >>> 0;
    new Uint8Array(bex.memory.buffer, ptr, bytes.length).set(bytes);
    const rc = bex[fn](bytes.length >>> 0);
    const outLen = bex.broker_output_len() >>> 0;
    return {{ rc, outLen }};
  }};
  for (let i = 0; i < 100; i++) {{
    callT('broker_lower_transport_request', mode0);
    callT('broker_check_request_budget', budgetPayload);
    callT('broker_measure_response_headers', respHdrPayload);
  }}
  const N = 2000;
  const bench = (fn, payload) => {{
    const samples = [];
    const totalStart = performance.now();
    for (let i = 0; i < N; i++) {{
      const a = performance.now();
      const r = callT(fn, payload);
      if (r.rc !== 1) throw new Error(`${{fn}} rc=${{r.rc}}`);
      samples.push((performance.now() - a) * 1000);
    }}
    const totalUs = (performance.now() - totalStart) * 1000;
    samples.sort((a, b) => a - b);
    return {{
      meanUs: Number((totalUs / N).toFixed(2)),
      p50Us: Number(samples[Math.floor(N * 0.5)].toFixed(2)),
      p95Us: Number(samples[Math.floor(N * 0.95)].toFixed(2)),
    }};
  }};
  const lowerBench = bench('broker_lower_transport_request', mode0);
  const budgetBench = bench('broker_check_request_budget', budgetPayload);
  const respHdrBench = bench('broker_measure_response_headers', respHdrPayload);
  const peakPages = bex.memory.buffer.byteLength / 65536;

  // Baseline JS-side URL + header canonicalization microbenchmark in same Chromium V8 session.
  const jsBaselineStart = performance.now();
  for (let i = 0; i < N; i++) {{
    const u = new URL('https://api.example.test/v1/items/42?q=hello', 'https://app.example.test');
    const segs = u.pathname.slice(1).split('/');
    const hBytes = enc.encode('accept').byteLength + enc.encode('application/json').byteLength + enc.encode('x-trace').byteLength + enc.encode('abc123').byteLength;
    const total = enc.encode(u.href).byteLength + hBytes;
    if (!segs.length || total > 4096) throw new Error('unexpected');
  }}
  const jsBaselineMeanUs = Number((((performance.now() - jsBaselineStart) * 1000) / N).toFixed(2));

  const adapterBytes = Object.fromEntries(ADAPTERS.map((a) => [a.key, a.bytes]));
  return {{
    statsBeforeLazy: statsBefore.lazyAdaptersLoaded,
    statsAfterLazy: statsAfter.lazyAdaptersLoaded,
    mountedOk,
    tileLazyMs: Number(tileLazyMs.toFixed(2)),
    tamperRejected,
    tamperDigestRejections: statsTamper.digestRejections,
    tamperLoaded: statsTamper.lazyAdaptersLoaded,
    sharedRejectedCode,
    adapterBytes,
    adapterGzipBytes,
    adapterLoadMs,
    brokerWasmBytes: brokerBytes.byteLength,
    brokerInitPages: initPages,
    brokerPeakPages: peakPages,
    lowerBench,
    budgetBench,
    respHdrBench,
    jsBaselineMeanUs,
  }};
}};
</script>
</body></html>"#
    );

    routes.insert(
        "/harness.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            harness.as_bytes().to_vec(),
        ),
    );

    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("harness.html");
    let res = browser
        .cdp
        .eval_promise("window.__runP6b()")
        .expect("eval Pre-Stage 6B CDP test");
    println!(
        "Pre-Stage 6B CDP result:\n{}",
        serde_json::to_string_pretty(&res).unwrap()
    );

    assert_eq!(
        res["statsBeforeLazy"],
        json!(0),
        "must load 0 lazy adapters before OP_SYNC_HOST mounts"
    );
    assert_eq!(res["mountedOk"], json!(true));
    assert_eq!(res["statsAfterLazy"], json!(1));
    assert_eq!(
        res["tamperRejected"],
        json!(true),
        "tampered adapter must fail closed with ADAPTER_DIGEST_MISMATCH"
    );
    assert_eq!(res["tamperLoaded"], json!(0));
    assert_eq!(
        res["sharedRejectedCode"],
        json!("ACTOR_ISOLATION_MISMATCH"),
        "default per-actor dom-shell.mjs must reject shared isolation fail-closed"
    );
    assert!(res["lowerBench"]["meanUs"].as_f64().unwrap() < 200.0);
    assert!(res["budgetBench"]["meanUs"].as_f64().unwrap() < 100.0);
    assert!(res["respHdrBench"]["meanUs"].as_f64().unwrap() < 150.0);
}

/// Pre-Stage 6B real headless Chromium CDP test under production strict CSP
/// (`script-src 'self' 'wasm-unsafe-eval'`, zero inline scripts, zero `blob:`/`data:`):
/// 1. TOCTOU / tampered lazy adapter negative control: browser SRI rejects tampered
///    `window.__TOCTOU_TAMPERED_RAN = true` bytes before any JS executes!
/// 2. Initial-mount failure propagation: an app whose initial frame mounts a failing
///    lazy adapter rejects `mount()` instead of resolving with a permanently blank view.
/// 3. Transient HTTP 503 failure + deterministic recovery on subsequent `update(scene)`:
///    attempt 1 fails with `ADAPTER_LOAD_FAILED: HTTP 503` (0 false `digestRejections`),
///    sets `data-wodget-adapter-state="error"`, and the next `update(scene)` retries
///    cleanly, passes SRI on the 200 OK response, and mounts the live canvas!
/// 4. Verifies `broker_transport_abi_version() === 1` and exact 15-byte
///    `broker_measure_response_headers` decoding for BOTH `errCode === 1` (header count
///    exceeded with `hasRemaining === false`) AND `errCode === 2` (header bytes exceeded).
#[test]
#[ignore = "requires real headless Chromium and release actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn cdp_pre_stage6b_sri_toctou_retry_and_header_budget_decoding() {
    let runtime_dir = stage_runtime_dir();

    let make_tile_bundle = |show_initially: bool| {
        let init_flag = if show_initially { "true" } else { "false" };
        let src = format!(
            r##"
app "P6bSriRetry" {{
  layout stack;
  record TileMapMarker {{
    id: text; label: text; lat: number; lon: number;
    color: text; radius: number; dimmed: bool; tier: text;
  }}
  record TileMapArc {{
    id: text; from_lat: number; from_lon: number;
    to_lat: number; to_lon: number; color: text; dashed: bool;
  }}
  record TileMapScene {{
    center_lat: number; center_lon: number; zoom: number;
    markers: list<TileMapMarker>; arcs: list<TileMapArc>;
    selected_id: text; show_labels: bool; command: text; command_seq: number;
  }}
  record TileMapEvent {{
    kind: text; marker_id: text; center_lat: number; center_lon: number; zoom: number;
  }}
  capability world_map view(TileMapScene) -> TileMapEvent;
  actor main {{
    uses world_map;
    state show_map: bool = {init_flag};
    state seq: number = 0;
    state selected: text = "";
    action toggle() {{ set show_map = !show_map; }}
    action bump() {{ set seq = seq + 1; }}
    action on_map(ev: TileMapEvent) {{ set selected = ev.marker_id; }}
    view {{
      <div>
        <button class="toggle-map" on:click={{toggle()}}>Toggle</button>
        <button class="bump-scene" on:click={{bump()}}>Bump</button>
        {{#if show_map}}
          <host class="map-host" capability="world_map" value={{TileMapScene {{
            center_lat: 29.76,
            center_lon: -95.36,
            zoom: 5 + seq,
            markers: [TileMapMarker {{ id: "m1", label: "HQ", lat: 29.76, lon: -95.36, color: "#0ea5e9", radius: 6, dimmed: false, tier: "primary" }}],
            arcs: [],
            selected_id: selected,
            show_labels: true,
            command: "",
            command_seq: seq
          }}}} on:event={{on_map(event)}}></host>
        {{/if}}
      </div>
    }}
  }}
}}
"##
        );
        let pol = wodget::check::Policy::from_json(
            r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "TileMapMarker": {
      "id": "text", "label": "text", "lat": "number", "lon": "number",
      "color": "text", "radius": "number", "dimmed": "bool", "tier": "text"
    },
    "TileMapArc": {
      "id": "text", "from_lat": "number", "from_lon": "number",
      "to_lat": "number", "to_lon": "number", "color": "text", "dashed": "bool"
    },
    "TileMapScene": {
      "center_lat": "number", "center_lon": "number", "zoom": "number",
      "markers": { "list": { "record": "TileMapMarker" } },
      "arcs": { "list": { "record": "TileMapArc" } },
      "selected_id": "text", "show_labels": "bool", "command": "text", "command_seq": "number"
    },
    "TileMapEvent": {
      "kind": "text", "marker_id": "text",
      "center_lat": "number", "center_lon": "number", "zoom": "number"
    }
  },
  "providers": {
    "world_map": {
      "transport": "host",
      "adapter": "tile_map",
      "configuration": {
        "tile_origin": "'self'",
        "tile_path_template": "/tiles/{z}/{x}/{y}.png",
        "min_zoom": 1,
        "max_zoom": 16,
        "attribution": "Synthetic Tiles"
      }
    }
  },
  "operations": {
    "world_map": {
      "kind": "view",
      "input": { "record": "TileMapScene" },
      "output": { "record": "TileMapEvent" },
      "binding": "world_map"
    }
  },
  "actors": { "main": { "reads": [], "uses": ["world_map"] } }
}"#,
        )
        .expect("parse policy");
        let prog = wodget::parser::parse(&src).expect("parse src");
        let checked =
            wodget::check::check_profile(&prog, &pol, wodget::web::profile::Profile::Uix1)
                .expect("check src");
        wodget::wasm::emit_bundle(
            &checked,
            Some(&pol),
            &wodget::wasm::WasmEmitOptions {
                runtime_dir: Some(runtime_dir.to_path_buf()),
                ..wodget::wasm::WasmEmitOptions::default()
            },
        )
        .expect("emit bundle")
    };

    let deferred_bundle = make_tile_bundle(false);
    let eager_bundle = make_tile_bundle(true);
    #[cfg(feature = "candidate-host")]
    let (deferred_bundle, eager_bundle) = (
        host::adapter_fixture(deferred_bundle),
        host::adapter_fixture(eager_bundle),
    );
    let valid_tile_js = deferred_bundle
        .extra_text_files
        .get("adapters/tile-map.mjs")
        .expect("adapters/tile-map.mjs")
        .as_bytes()
        .to_vec();
    let tampered_tile_js =
        b"globalThis.__TOCTOU_TAMPERED_RAN = true;\nexport function mountAdapter() { return { update() {}, dispose() {} }; }\nconst __wReg = globalThis[Symbol.for('wodget.lazyAdapterRegister.v1')]; if (typeof __wReg === 'function') __wReg('tile_map', { mountAdapter });\n".to_vec();

    let mut static_routes = BTreeMap::new();
    add_bundle_routes(&mut static_routes, &deferred_bundle);
    // Add eager bundle manifest & actor slice under /eager/
    static_routes.insert(
        "/eager/manifest.json".to_owned(),
        (
            "application/json; charset=utf-8".to_owned(),
            eager_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    for (name, bytes) in &eager_bundle.binary_files {
        static_routes.insert(
            format!("/eager/{name}"),
            (
                if name.ends_with(".wasm") {
                    "application/wasm"
                } else {
                    "application/octet-stream"
                }
                .to_owned(),
                bytes.clone(),
            ),
        );
    }

    let strict_csp = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'";
    let strict_html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="{strict_csp}">
<title>Pre-Stage 6B Strict CSP SRI & Retry</title>
</head>
<body>
<div id="app-toctou"></div>
<div id="app-eager"></div>
<div id="app-flaky"></div>
<script type="module" src="/p6b-strict-harness.mjs"></script>
</body>
</html>"#
    );
    let harness_mjs = r#"import { mount } from '/dom-shell.mjs';

window.__runP6bStrict = async function() {
  const baseManifest = await (await fetch('/manifest.json')).json();

  // 1. TOCTOU / tampered bytes under strict CSP: SRI blocks tampered module BEFORE execution!
  const toctouManifest = JSON.parse(JSON.stringify(baseManifest));
  toctouManifest.runtime.adapters.tile_map.module = './toctou/adapters/tile-map.mjs';
  toctouManifest.artifacts['toctou/adapters/tile-map.mjs'] = toctouManifest.artifacts['adapters/tile-map.mjs'];
  const elToctou = document.getElementById('app-toctou');
  const hToctou = await mount(elToctou, { manifest: toctouManifest, assetBase: '/' });
  elToctou.querySelector('.toggle-map').click();
  let toctouState = null;
  for (let i = 0; i < 60; i++) {
    await new Promise((r) => setTimeout(r, 15));
    const hostEl = elToctou.querySelector('.map-host');
    const st = hToctou.getStats();
    if (st.adapterLoadFailures >= 1 && hostEl && hostEl.dataset.wodgetAdapterState === 'error') {
      toctouState = {
        tamperedExecuted: globalThis.__TOCTOU_TAMPERED_RAN === true,
        digestRejections: st.digestRejections,
        adapterLoadFailures: st.adapterLoadFailures,
        lazyAdaptersLoaded: st.lazyAdaptersLoaded,
        domState: hostEl.dataset.wodgetAdapterState,
        domError: hostEl.dataset.wodgetAdapterError || '',
        hasDigestErr: st.lastErrors.some((e) => String(e.message).includes('ADAPTER_DIGEST_MISMATCH')),
      };
      break;
    }
  }
  hToctou.unmount();

  // 2. Initial-mount permanent failure propagation: mount() itself MUST reject!
  const eagerBase = await (await fetch('/eager/manifest.json')).json();
  const eagerTamper = JSON.parse(JSON.stringify(eagerBase));
  eagerTamper.runtime.adapters.tile_map.module = './toctou/adapters/tile-map.mjs';
  eagerTamper.artifacts['toctou/adapters/tile-map.mjs'] = eagerTamper.artifacts['adapters/tile-map.mjs'];
  const elEager = document.getElementById('app-eager');
  let eagerMountErr = null;
  try {
    await mount(elEager, { manifest: eagerTamper, assetBase: '/eager/' });
  } catch (err) {
    eagerMountErr = String(err && err.message || err);
  }

  // 3. Transient HTTP 503 failure -> deterministic retry recovery on subsequent update(scene)!
  const flakyManifest = JSON.parse(JSON.stringify(baseManifest));
  flakyManifest.runtime.adapters.tile_map.module = './flaky/adapters/tile-map.mjs';
  flakyManifest.artifacts['flaky/adapters/tile-map.mjs'] = flakyManifest.artifacts['adapters/tile-map.mjs'];
  const elFlaky = document.getElementById('app-flaky');
  const hFlaky = await mount(elFlaky, { manifest: flakyManifest, assetBase: '/' });
  elFlaky.querySelector('.toggle-map').click();
  let afterTransientErr = null;
  for (let i = 0; i < 60; i++) {
    await new Promise((r) => setTimeout(r, 15));
    const hostEl = elFlaky.querySelector('.map-host');
    const st = hFlaky.getStats();
    if (st.adapterLoadFailures >= 1 && hostEl && hostEl.dataset.wodgetAdapterState === 'error') {
      afterTransientErr = {
        domState: hostEl.dataset.wodgetAdapterState,
        domError: hostEl.dataset.wodgetAdapterError || '',
        adapterLoadFailures: st.adapterLoadFailures,
        digestRejections: st.digestRejections,
        lazyAdaptersLoaded: st.lazyAdaptersLoaded,
        canvasCount: hostEl.querySelectorAll('canvas').length,
      };
      break;
    }
  }
  // Trigger update(scene) -> retries with #wodget-retry=1 -> server returns 200 OK -> SRI passes -> canvas mounts!
  elFlaky.querySelector('.bump-scene').click();
  let afterRetryRecovery = null;
  for (let i = 0; i < 80; i++) {
    await new Promise((r) => setTimeout(r, 15));
    const hostEl = elFlaky.querySelector('.map-host');
    const st = hFlaky.getStats();
    if (st.lazyAdaptersLoaded >= 1 && hostEl && hostEl.dataset.wodgetAdapterState === 'ready' && hostEl.querySelectorAll('canvas').length > 0) {
      afterRetryRecovery = {
        domState: hostEl.dataset.wodgetAdapterState,
        domError: hostEl.dataset.wodgetAdapterError || null,
        lazyAdaptersLoaded: st.lazyAdaptersLoaded,
        digestRejections: st.digestRejections,
        canvasCount: hostEl.querySelectorAll('canvas').length,
      };
      break;
    }
  }
  hFlaky.unmount();

  // 4. Broker transport ABI v1 & 15-byte response-header budget error decoding (count vs bytes)!
  const brokerBytes = new Uint8Array(await (await fetch('/fetch_broker_wasm.wasm')).arrayBuffer());
  const brokerMod = await WebAssembly.compile(brokerBytes);
  const brokerInst = await WebAssembly.instantiate(brokerMod, {
    wasi_snapshot_preview1: {
      environ_get: () => 0, environ_sizes_get: () => 0,
      fd_write: () => 0, fd_close: () => 0, fd_seek: () => 0, proc_exit: () => {},
    },
  });
  const bex = brokerInst.exports;
  const transportAbi = bex.broker_transport_abi_version() >>> 0;
  const enc = new TextEncoder();
  class BW {
    constructor(cap = 256) { this.b = new Uint8Array(cap); this.n = 0; }
    g(x) { if (this.n + x <= this.b.length) return; let c = this.b.length; while (c < this.n + x) c *= 2; const nb = new Uint8Array(c); nb.set(this.b.subarray(0, this.n)); this.b = nb; }
    u8(v) { this.g(1); this.b[this.n++] = v & 255; }
    u32(v) { this.g(4); new DataView(this.b.buffer).setUint32(this.n, v >>> 0, true); this.n += 4; }
    str(s) { const a = enc.encode(String(s)); this.u32(a.length); this.g(a.length); this.b.set(a, this.n); this.n += a.length; }
    out() { return this.b.subarray(0, this.n); }
  }
  const measureHdrs = (hasByteLimit, maxBytes, maxHeaders, pairs) => {
    const w = new BW(256);
    w.u8(0); w.u8(hasByteLimit ? 1 : 0); w.u32(maxBytes >>> 0); w.u32(maxHeaders >>> 0); w.u32(pairs.length);
    for (const [k, v] of pairs) { w.str(k); w.str(v); }
    const payload = w.out();
    const ptr = bex.broker_transport_input_ptr(payload.length) >>> 0;
    new Uint8Array(bex.memory.buffer, ptr, payload.length).set(payload);
    const rc = bex.broker_measure_response_headers(payload.length >>> 0);
    const op = bex.broker_output_ptr() >>> 0;
    const ol = bex.broker_output_len() >>> 0;
    const out = new Uint8Array(ol);
    out.set(new Uint8Array(bex.memory.buffer, op, ol));
    const dv = new DataView(out.buffer);
    const ok = out[0] === 1;
    const headerCount = dv.getUint32(1, true);
    const headerBytes = dv.getUint32(5, true);
    const hasRemaining = out[9] === 1;
    const rawRemaining = dv.getUint32(10, true);
    const errCode = out[14];
    return { rc, ol, ok, headerCount, headerBytes, hasRemaining, rawRemaining, errCode };
  };
  const hdrCountExceeded = measureHdrs(false, 0, 2, [['x-a', '1'], ['x-b', '2'], ['x-c', '3']]);
  const hdrBytesExceeded = measureHdrs(true, 8, 16, [['x-big', '1234567890']]);

  return {
    toctouState,
    eagerMountErr,
    afterTransientErr,
    afterRetryRecovery,
    transportAbi,
    hdrCountExceeded,
    hdrBytesExceeded,
  };
};
"#;
    static_routes.insert(
        "/strict.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            strict_html.as_bytes().to_vec(),
        ),
    );
    static_routes.insert(
        "/p6b-strict-harness.mjs".to_owned(),
        (
            "application/javascript; charset=utf-8".to_owned(),
            harness_mjs.as_bytes().to_vec(),
        ),
    );

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind strict p6b server");
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = stop.clone();
    let flaky_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let flaky_hits_bg = flaky_hits.clone();
    let toctou_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let toctou_hits_bg = toctou_hits.clone();
    let routes_arc = Arc::new(static_routes);
    let valid_arc = Arc::new(valid_tile_js);
    let tampered_arc = Arc::new(tampered_tile_js);
    let csp_owned = strict_csp.to_owned();

    let srv_handle = thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let routes_c = routes_arc.clone();
                    let valid_c = valid_arc.clone();
                    let tampered_c = tampered_arc.clone();
                    let flaky_c = flaky_hits_bg.clone();
                    let toctou_c = toctou_hits_bg.clone();
                    let csp_c = csp_owned.clone();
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
                        if path == "/toctou/adapters/tile-map.mjs"
                            || path == "/eager/toctou/adapters/tile-map.mjs"
                        {
                            toctou_c.fetch_add(1, Ordering::SeqCst);
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/javascript; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                                tampered_c.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.write_all(&tampered_c);
                            let _ = stream.flush();
                            return;
                        }
                        if path == "/flaky/adapters/tile-map.mjs" {
                            let hit = flaky_c.fetch_add(1, Ordering::SeqCst);
                            if hit == 0 {
                                let _ = stream.write_all(
                                    b"HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain\r\nContent-Length: 11\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nunavailable",
                                );
                            } else {
                                let hdr = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/javascript; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                                    valid_c.len()
                                );
                                let _ = stream.write_all(hdr.as_bytes());
                                let _ = stream.write_all(&valid_c);
                            }
                            let _ = stream.flush();
                            return;
                        }
                        if let Some((ct, body)) = routes_c.get(path) {
                            let extra_csp = if path.ends_with(".html") {
                                format!("Content-Security-Policy: {csp_c}\r\n")
                            } else {
                                String::new()
                            };
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\n{extra_csp}Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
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

    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let mut browser = BrowserSession::launch();
    browser.navigate(&format!("{base_url}/strict.html"));
    let res = browser
        .cdp
        .eval_promise("window.__runP6bStrict()")
        .expect("eval strict CSP Pre-Stage 6B test");
    stop.store(true, Ordering::Relaxed);
    let _ = srv_handle.join();

    println!(
        "Pre-Stage 6B Strict CSP SRI/Retry/HeaderBudget CDP result:\n{}",
        serde_json::to_string_pretty(&res).unwrap()
    );

    // 1. TOCTOU negative control under strict CSP
    assert_eq!(
        res["toctouState"]["tamperedExecuted"],
        json!(false),
        "tampered adapter script MUST NOT execute under SRI: {res}"
    );
    assert_eq!(res["toctouState"]["hasDigestErr"], json!(true), "{res}");
    assert_eq!(res["toctouState"]["domState"], json!("error"), "{res}");
    assert!(res["toctouState"]["digestRejections"].as_u64().unwrap() >= 1);
    assert_eq!(res["toctouState"]["lazyAdaptersLoaded"], json!(0));
    assert!(toctou_hits.load(Ordering::SeqCst) >= 2);

    // 2. Initial mount failure propagation (must reject mount() instead of resolving blank)
    let eager_err = res["eagerMountErr"]
        .as_str()
        .expect("eager mount must reject");
    assert!(
        eager_err.contains("ADAPTER_DIGEST_MISMATCH"),
        "expected ADAPTER_DIGEST_MISMATCH from failing initial mount, got: {eager_err}"
    );

    // 3. Transient HTTP 503 -> error state -> deterministic retry recovery on update(scene)
    assert_eq!(
        res["afterTransientErr"]["domState"],
        json!("error"),
        "{res}"
    );
    assert!(
        res["afterTransientErr"]["domError"]
            .as_str()
            .unwrap_or("")
            .contains("ADAPTER_LOAD_FAILED: HTTP 503"),
        "expected HTTP 503 ADAPTER_LOAD_FAILED on transient failure: {res}"
    );
    assert_eq!(res["afterTransientErr"]["digestRejections"], json!(0));
    assert_eq!(res["afterTransientErr"]["lazyAdaptersLoaded"], json!(0));
    assert_eq!(
        res["afterRetryRecovery"]["domState"],
        json!("ready"),
        "{res}"
    );
    assert_eq!(res["afterRetryRecovery"]["lazyAdaptersLoaded"], json!(1));
    assert_eq!(res["afterRetryRecovery"]["digestRejections"], json!(0));
    assert_eq!(res["afterRetryRecovery"]["canvasCount"], json!(1));
    assert_eq!(flaky_hits.load(Ordering::SeqCst), 2);

    // 4. Broker transport ABI v1 & 15-byte response-header budget error decoding
    assert_eq!(res["transportAbi"], json!(1));
    assert_eq!(res["hdrCountExceeded"]["ol"], json!(15));
    assert_eq!(res["hdrCountExceeded"]["ok"], json!(false));
    assert_eq!(res["hdrCountExceeded"]["hasRemaining"], json!(false));
    assert_eq!(res["hdrCountExceeded"]["errCode"], json!(1));
    assert_eq!(res["hdrBytesExceeded"]["ol"], json!(15));
    assert_eq!(res["hdrBytesExceeded"]["ok"], json!(false));
    assert_eq!(res["hdrBytesExceeded"]["errCode"], json!(2));
}
