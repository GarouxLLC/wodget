//! Real-Chromium SSR + WASM Hydration computed-style parity, multi-actor
//! `scoped style` / `isolated_style` zero-bleed isolation, and `HydrationGate`
//! `<LiveAnnouncer>` compliance tests.
//!
//! Run deterministic SSR test:
//!   cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test css_wcag_ssr_browser
//! Run real-Chromium test:
//!   cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test css_wcag_ssr_browser -- --ignored --nocapture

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

const SCOPED_SSR_APP: &str = r#"
app "ScopedCssSsrParity" {
  layout shell {
    <main class="ssr-shell">
      <actor-slot name="left_slot" />
      <actor-slot name="right_slot" />
    </main>
  }

  tokens {
    light {
      --bg: #ffffff;
      --text: #1a1f1a;
      --accent: #0f5f54;
    }
    dark {
      --bg: #111614;
      --text: #eef3ef;
      --accent: #66decc;
    }
  }

  style {
    body { background: var(--bg); color: var(--text); font-family: system-ui, sans-serif; }
    .ssr-shell { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; padding: 12px; }
    .badge { background: rgb(220, 220, 220); color: rgb(20, 20, 20); padding: 6px 10px; }
  }

  component ScopedChip {
    prop label: text;
    scoped style {
      .badge { background: rgb(15, 95, 84); color: rgb(255, 255, 255); padding: 6px 10px; }
    }
    view {
      <span class="badge chip-el">{label}</span>
    }
  }

  actor left isolated_style {
    state status_msg: text = "";
    state alert_msg: text = "";
    state clicks: number = 0;

    style {
      .badge { background: rgb(16, 48, 96); color: rgb(255, 255, 255); padding: 8px 12px; }
    }

    action announce_click() {
      set clicks = clicks + 1;
      set status_msg = "Saved item " + text(clicks);
      set alert_msg = "Alert #" + text(clicks);
    }

    view in left_slot {
      <section class="left-panel">
        <h1>Left Isolated Actor</h1>
        <span class="badge left-own">Left Own</span>
        <ScopedChip label="Left Chip"></ScopedChip>
        <button class="announce-btn" type="button" on:click={announce_click()}>Announce</button>
        <div class="live-region" role="status" aria-live="polite" aria-atomic="true">{status_msg}</div>
        <div class="live-assertive" role="alert" aria-live="assertive" aria-atomic="true">{alert_msg}</div>
        <div class="implicit-status" role="status">
          {#if clicks > 0}
            <span class="implicit-badge">{status_msg}</span>
          {/if}
        </div>
      </section>
    }
  }

  actor right isolated_style {
    scoped style {
      .badge { background: rgb(112, 16, 32); color: rgb(255, 255, 255); padding: 8px 12px; }
    }

    view in right_slot {
      <section class="right-panel">
        <h2>Right Isolated Actor</h2>
        <span class="badge right-own">Right Own</span>
      </section>
    }
  }
}
"#;

const SCOPED_SSR_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "actors": {
    "left": { "reads": [], "uses": [] },
    "right": { "reads": [], "uses": [] }
  }
}"#;

struct NoopTransport;
impl SsrTransport for NoopTransport {
    fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
        SsrQueryOutcome::Error {
            code: "unused".to_owned(),
            message: "unused".to_owned(),
        }
    }
}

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
        "wodget-css-ssr-{label}-{}-{nanos}",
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

fn compile_scoped_ssr_bundle() -> wodget::wasm::WasmBundle {
    let policy = WodgetPolicy::from_json(SCOPED_SSR_POLICY).expect("parse policy");
    let mut bundle = compile_wasm(
        SCOPED_SSR_APP,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile scoped ssr wasm bundle");
    bundle
        .attach_runtime_dir(&stage_runtime_dir())
        .expect("attach release runtimes");
    bundle
}

fn render_ssr_html(bundle: &wodget::wasm::WasmBundle) -> String {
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
    stream_page(
        &ssr_bundle,
        &req,
        &mut actor_engine,
        &mut broker_engine,
        Arc::new(NoopTransport),
        &mut out,
    )
    .expect("stream SSR page");
    String::from_utf8(out).expect("utf8 SSR html")
}

#[test]
fn ssr_html_stamps_data_w_s_and_isolated_style_matches_wasm_bundle_css() {
    let bundle = compile_scoped_ssr_bundle();
    let html = render_ssr_html(&bundle);

    assert!(
        html.contains("data-wodget-slot=\"left_slot\"")
            && html.contains("data-wodget-slot=\"right_slot\""),
        "SSR HTML must emit both isolated actor slots"
    );
    assert!(
        html.contains("data-w-s=\"s"),
        "SSR HTML must stamp deterministic data-w-s scope tokens: {html}"
    );
    assert!(
        html.contains("aria-live=\"polite\""),
        "SSR HTML must emit live region"
    );
    assert!(
        bundle
            .app_css
            .contains("[data-wodget-slot=\"left_slot\"]{contain:layout style paint;}")
            && bundle
                .app_css
                .contains("[data-wodget-slot=\"right_slot\"]{contain:layout style paint;}"),
        "WASM app.css must contain isolated_style containment rules: {}",
        bundle.app_css
    );
    assert!(
        bundle.app_css.contains("[data-w-s=\"s"),
        "WASM app.css must rewrite scoped selectors to [data-w-s=...]"
    );
    assert!(
        bundle.app_css.contains("--bg:#ffffff")
            && bundle.app_css.contains("prefers-color-scheme: dark"),
        "WASM app.css must emit typed light/dark tokens: {}",
        bundle.app_css
    );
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

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn real_chromium_ssr_and_hydrated_computed_styles_parity_and_live_announcer_hydration_gate() {
    let bundle = compile_scoped_ssr_bundle();
    let ssr_html = render_ssr_html(&bundle);

    // Build two HTML routes:
    // 1. `/ssr-only` strips the module hydration script so we measure pure SSR computed styles
    // 2. `/` serves full SSR HTML with live WASM hydration
    let ssr_only_html = ssr_html.replace("<script type=\"module\"", "<script type=\"text/plain\"");

    let mut routes: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    routes.insert(
        "/ssr-only".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            ssr_only_html.into_bytes(),
        ),
    );
    routes.insert(
        "/".to_owned(),
        ("text/html; charset=utf-8".to_owned(), ssr_html.into_bytes()),
    );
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

    let server = StaticServer::start(routes);
    let mut browser = BrowserSession::launch();

    let snapshot_js = r#"
    (async () => {
      const leftSlot = document.querySelector('[data-wodget-slot="left_slot"]');
      const rightSlot = document.querySelector('[data-wodget-slot="right_slot"]');
      const leftOwn = document.querySelector('.left-own');
      const chip = document.querySelector('.chip-el');
      const rightOwn = document.querySelector('.right-own');
      return {
        leftContain: getComputedStyle(leftSlot).contain,
        rightContain: getComputedStyle(rightSlot).contain,
        leftBg: getComputedStyle(leftOwn).backgroundColor,
        chipBg: getComputedStyle(chip).backgroundColor,
        rightBg: getComputedStyle(rightOwn).backgroundColor,
        chipToken: chip.getAttribute('data-w-s'),
        rightToken: rightOwn.getAttribute('data-w-s'),
        bodyBg: getComputedStyle(document.body).backgroundColor,
      };
    })()
    "#;

    // 1. Measure pure SSR computed styles (before any WASM hydration)
    browser.navigate(&format!("{}/ssr-only", server.base_url));
    let ssr_snap = browser
        .cdp
        .eval_promise(snapshot_js)
        .expect("snapshot SSR styles");

    // 2. Load full SSR + WASM hydrated page and wait for hydration to go Live
    browser.navigate(&format!("{}/", server.base_url));
    let hydrated = browser
        .cdp
        .eval_promise(
            r#"
            (async () => {
              const sleep = ms => new Promise(r => setTimeout(r, ms));
              // Wait until WASM hydration binds and clicking button updates live region
              const btn = document.querySelector('.announce-btn');
              const live = document.querySelector('.live-region');
              let updated = false;
              for (let i = 0; i < 80; i++) {
                if (i >= 5 && !updated) {
                  btn.click();
                  await sleep(50);
                  if (live.textContent.trim() === 'Saved item 1') {
                    updated = true;
                    break;
                  }
                } else {
                  await sleep(50);
                }
              }
              const leftSlot = document.querySelector('[data-wodget-slot="left_slot"]');
              const rightSlot = document.querySelector('[data-wodget-slot="right_slot"]');
              const leftOwn = document.querySelector('.left-own');
              const chip = document.querySelector('.chip-el');
              const rightOwn = document.querySelector('.right-own');
              return {
                updated,
                liveText: live.textContent.trim(),
                leftContain: getComputedStyle(leftSlot).contain,
                rightContain: getComputedStyle(rightSlot).contain,
                leftBg: getComputedStyle(leftOwn).backgroundColor,
                chipBg: getComputedStyle(chip).backgroundColor,
                rightBg: getComputedStyle(rightOwn).backgroundColor,
                chipToken: chip.getAttribute('data-w-s'),
                rightToken: rightOwn.getAttribute('data-w-s'),
                bodyBg: getComputedStyle(document.body).backgroundColor,
              };
            })()
            "#,
        )
        .expect("hydrate and verify live region");

    assert!(
        browser.cdp.console_errors.is_empty(),
        "zero browser console/runtime errors during SSR hydration: {:?}",
        browser.cdp.console_errors
    );
    assert_eq!(
        hydrated["updated"], true,
        "hydrated WASM actor must update aria-live region once HydrationGate is Live: {hydrated}"
    );
    assert_eq!(hydrated["liveText"], "Saved item 1");

    // Exact SSR vs Hydrated computed-style & scope-token parity!
    for key in [
        "leftContain",
        "rightContain",
        "leftBg",
        "chipBg",
        "rightBg",
        "chipToken",
        "rightToken",
        "bodyBg",
    ] {
        assert_eq!(
            ssr_snap[key], hydrated[key],
            "SSR vs hydrated mismatch for {key}: ssr={} hydrated={}",
            ssr_snap[key], hydrated[key]
        );
    }

    // Zero cross-actor style bleed verified in both SSR and hydrated WASM DOM!
    assert_eq!(hydrated["leftBg"], "rgb(16, 48, 96)");
    assert_eq!(hydrated["chipBg"], "rgb(15, 95, 84)");
    assert_eq!(hydrated["rightBg"], "rgb(112, 16, 32)");
    assert_ne!(hydrated["chipToken"], hydrated["rightToken"]);
    let left_contain = hydrated["leftContain"].as_str().unwrap_or("");
    assert!(
        left_contain == "content"
            || (left_contain.contains("layout")
                && left_contain.contains("style")
                && left_contain.contains("paint")),
        "expected contain: layout style paint (or shorthand content), got {left_contain}"
    );

    // 3. Negative control: HydrationGate suppresses explicit `[aria-live="polite"]`
    // AND implicit `[role="status"]` (including OP_INSERT_CHILD child creation)
    // before `confirmReplay` resolves and permanently when `confirmReplay` returns `false`,
    // firing ONLY once `HydrationGate === Live`!
    browser.navigate(&format!("{}/ssr-only", server.base_url));
    let gate_check = browser
        .cdp
        .eval_promise(
            r#"
            (async () => {
              const sleep = ms => new Promise(r => setTimeout(r, ms));
              const { mount } = await import('/dom-shell.mjs');
              const ssrRootHtml = document.querySelector('[data-wodget-ssr="true"]').outerHTML;
              const host = document.createElement('div');
              document.body.appendChild(host);

              const isAnnouncingMutation = (records) => {
                let count = 0;
                for (const rec of records) {
                  if (rec.type === 'characterData' || rec.type === 'attributes') {
                    count += 1;
                    continue;
                  }
                  const nodes = [...rec.addedNodes, ...rec.removedNodes];
                  for (const n of nodes) {
                    const isEmptyWteSwap =
                      (n.nodeType === 8 && n.nodeValue === 'wte')
                      || (n.nodeType === 3 && n.nodeValue === '');
                    if (!isEmptyWteSwap) count += 1;
                  }
                }
                return count;
              };

              // Phase A: confirmReplay returns false -> polite, assertive, AND implicit status
              // record ZERO announcing MutationObserver events during and after blocked hydration!
              host.innerHTML = ssrRootHtml;
              const rootReject = host.querySelector('[data-wodget-ssr="true"]');
              let rejectLiveMutations = 0;
              const obsReject = new MutationObserver((recs) => { rejectLiveMutations += isAnnouncingMutation(recs); });
              for (const sel of ['.live-region', '.live-assertive', '.implicit-status']) {
                const el = rootReject.querySelector(sel);
                if (el) obsReject.observe(el, { childList: true, characterData: true, attributes: true, attributeFilter: ['aria-live', 'role'], subtree: true });
              }
              let rejectClickInside = null;
              let rejectAssertiveInside = null;
              let rejectImplicitInside = null;
              let rejectThrew = false;
              try {
                await mount(rootReject, {
                  config: '/manifest.json',
                  confirmReplay: () => {
                    const btn = rootReject.querySelector('.announce-btn');
                    // Repeated clicks during blocked HydrationGate!
                    if (btn) { btn.click(); btn.click(); }
                    rejectClickInside = (rootReject.querySelector('.live-region')?.textContent || '').trim();
                    rejectAssertiveInside = (rootReject.querySelector('.live-assertive')?.textContent || '').trim();
                    rejectImplicitInside = (rootReject.querySelector('.implicit-status')?.textContent || '').trim();
                    return false;
                  },
                });
              } catch (e) {
                rejectThrew = true;
              }
              await sleep(60);
              const btnAfterReject = rootReject.querySelector('.announce-btn');
              if (btnAfterReject) btnAfterReject.click();
              await sleep(60);
              obsReject.disconnect();
              const rejectLiveAfter = (rootReject.querySelector('.live-region')?.textContent || '').trim();
              const rejectAssertiveAfter = (rootReject.querySelector('.live-assertive')?.textContent || '').trim();
              const rejectImplicitAfter = (rootReject.querySelector('.implicit-status')?.textContent || '').trim();

              // Phase B: confirmReplay returns true -> ZERO premature announcing mutations inside
              // confirmReplay, then polite + assertive + implicit status deliver cleanly once Live,
              // and unmount/disposal prevents any post-disposal announcements!
              host.innerHTML = ssrRootHtml;
              const rootAccept = host.querySelector('[data-wodget-ssr="true"]');
              let preLiveMutations = 0;
              const obsPre = new MutationObserver((recs) => { preLiveMutations += isAnnouncingMutation(recs); });
              for (const sel of ['.live-region', '.live-assertive', '.implicit-status']) {
                const el = rootAccept.querySelector(sel);
                if (el) obsPre.observe(el, { childList: true, characterData: true, attributes: true, attributeFilter: ['aria-live', 'role'], subtree: true });
              }
              let acceptLiveInside = null;
              let acceptAssertiveInside = null;
              let acceptImplicitInside = null;
              const handle = await mount(rootAccept, {
                config: '/manifest.json',
                confirmReplay: () => {
                  const btn = rootAccept.querySelector('.announce-btn');
                  if (btn) { btn.click(); btn.click(); }
                  acceptLiveInside = (rootAccept.querySelector('.live-region')?.textContent || '').trim();
                  acceptAssertiveInside = (rootAccept.querySelector('.live-assertive')?.textContent || '').trim();
                  acceptImplicitInside = (rootAccept.querySelector('.implicit-status')?.textContent || '').trim();
                  return true;
                },
              });
              await sleep(60);
              obsPre.disconnect();
              const liveRightAfterConfirm = (rootAccept.querySelector('.live-region')?.textContent || '').trim();
              const assertiveRightAfterConfirm = (rootAccept.querySelector('.live-assertive')?.textContent || '').trim();
              const implicitRightAfterConfirm = (rootAccept.querySelector('.implicit-status')?.textContent || '').trim();

              // Now HydrationGate === Live -> click twice and verify repeated updates deliver in order!
              rootAccept.querySelector('.announce-btn').click();
              await sleep(60);
              rootAccept.querySelector('.announce-btn').click();
              await sleep(80);
              const liveAfterLiveClick = (rootAccept.querySelector('.live-region')?.textContent || '').trim();
              const assertiveAfterLiveClick = (rootAccept.querySelector('.live-assertive')?.textContent || '').trim();
              const implicitAfterLiveClick = (rootAccept.querySelector('.implicit-status')?.textContent || '').trim();

              // Dispose and verify post-disposal click does not mutate live regions
              if (handle && typeof handle.unmount === 'function') handle.unmount();
              await sleep(40);
              const btnAfterDispose = rootAccept.querySelector('.announce-btn');
              if (btnAfterDispose) btnAfterDispose.click();
              await sleep(40);
              const liveAfterDispose = (rootAccept.querySelector('.live-region')?.textContent || '').trim();

              return {
                rejectThrew,
                rejectLiveMutations,
                rejectClickInside,
                rejectAssertiveInside,
                rejectImplicitInside,
                rejectLiveAfter,
                rejectAssertiveAfter,
                rejectImplicitAfter,
                preLiveMutations,
                acceptLiveInside,
                acceptAssertiveInside,
                acceptImplicitInside,
                liveRightAfterConfirm,
                assertiveRightAfterConfirm,
                implicitRightAfterConfirm,
                liveAfterLiveClick,
                assertiveAfterLiveClick,
                implicitAfterLiveClick,
                liveAfterDispose,
              };
            })()
            "#,
        )
        .expect("run HydrationGate live-region negative control");

    assert_eq!(
        gate_check["rejectThrew"], true,
        "confirmReplay returning false must reject mount: {gate_check}"
    );
    assert_eq!(
        gate_check["rejectLiveMutations"], 0,
        "rejected hydration must produce zero live-region DOM mutations: {gate_check}"
    );
    assert_eq!(gate_check["rejectClickInside"], "");
    assert_eq!(gate_check["rejectAssertiveInside"], "");
    assert_eq!(gate_check["rejectImplicitInside"], "");
    assert_eq!(gate_check["rejectLiveAfter"], "");
    assert_eq!(gate_check["rejectAssertiveAfter"], "");
    assert_eq!(gate_check["rejectImplicitAfter"], "");
    assert_eq!(
        gate_check["preLiveMutations"], 0,
        "zero premature live-region mutations before HydrationGate === Live: {gate_check}"
    );
    assert_eq!(gate_check["acceptLiveInside"], "");
    assert_eq!(gate_check["acceptAssertiveInside"], "");
    assert_eq!(gate_check["acceptImplicitInside"], "");
    assert_eq!(gate_check["liveRightAfterConfirm"], "");
    assert_eq!(gate_check["assertiveRightAfterConfirm"], "");
    assert_eq!(gate_check["implicitRightAfterConfirm"], "");
    assert_eq!(gate_check["liveAfterLiveClick"], "Saved item 2");
    assert_eq!(gate_check["assertiveAfterLiveClick"], "Alert #2");
    assert_eq!(gate_check["implicitAfterLiveClick"], "Saved item 2");
    // After disposal, clicking the button must NOT advance to "Saved item 3"
    assert_ne!(gate_check["liveAfterDispose"], "Saved item 3");
}
