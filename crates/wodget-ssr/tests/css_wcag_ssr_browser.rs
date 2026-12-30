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
            let broker = if env::var_os("WODGET_TEST_STAGED_HOST").is_some() {
                fs::read(env::var_os("WODGET_BROKER_WASM").expect("staged broker path"))
                    .expect("read staged broker")
            } else {
                read_prebuilt_wasm(
                    "crates/fetch-broker-wasm",
                    "wasm32-wasip1",
                    "fetch_broker_wasm.wasm",
                )
            };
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
            staged_isolation: env::var_os("WODGET_TEST_STAGED_HOST").is_some(),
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

fn serve_csr_wasm_bundle(
    mut bundle: wodget::wasm::WasmBundle,
    prefix: &str,
) -> BTreeMap<String, (String, Vec<u8>)> {
    let mut routes: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    // As in the SSR fixtures, validate and pin the exact local binaries served below.
    if env::var_os("WODGET_TEST_STAGED_HOST").is_some()
        && !bundle.manifest.dom_shell_features.has_per_actor_isolation
    {
        let dir = unique_temp_dir("shared");
        for (name, krate) in [
            ("actor_wasm_runtime.wasm", "actor-wasm-runtime"),
            ("fetch_broker_wasm.wasm", "fetch-broker-wasm"),
        ] {
            fs::write(
                dir.join(name),
                read_prebuilt_wasm(&format!("crates/{krate}"), "wasm32-wasip1", name),
            )
            .unwrap();
        }
        bundle.attach_runtime_dir(&dir).expect("shared runtime");
    } else {
        bundle
            .attach_runtime_dir(&stage_runtime_dir())
            .expect("attach local CSR runtimes");
    }

    let index_html = format!(
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><title>P0-1 CSR {prefix}</title>
<link rel="stylesheet" href="/{prefix}/app.css">
</head><body>
<div id="app"></div>
<script type="module">
  import {{ mount }} from '/{prefix}/dom-shell.mjs';
  globalThis.__P0_1_MOUNT__ = (async () => {{
    const handle = await mount(document.getElementById('app'), {{
      config: '/{prefix}/manifest.json',
      disableAmbientFetch: true,
    }});
    globalThis.__P0_1_HANDLE__ = handle;
    return handle;
  }})();
</script>
</body></html>"#
    );
    routes.insert(
        format!("/{prefix}/"),
        ("text/html; charset=utf-8".into(), index_html.into_bytes()),
    );
    routes.insert(
        format!("/{prefix}/app.css"),
        (
            "text/css; charset=utf-8".into(),
            bundle.app_css.as_bytes().to_vec(),
        ),
    );
    routes.insert(
        format!("/{prefix}/dom-shell.mjs"),
        (
            "application/javascript; charset=utf-8".into(),
            bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    routes.insert(
        format!("/{prefix}/manifest.json"),
        (
            "application/json".into(),
            bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    if let Some(wir) = &bundle.app_wir {
        routes.insert(
            format!("/{prefix}/app.wir"),
            ("application/octet-stream".into(), wir.clone()),
        );
    }
    for (name, bytes) in &bundle.binary_files {
        let ct = if name.ends_with(".wasm") {
            "application/wasm"
        } else {
            "application/octet-stream"
        };
        routes.insert(format!("/{prefix}/{name}"), (ct.to_owned(), bytes.clone()));
    }
    routes
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn p0_1_fresh_csr_wasm_renders_actor_roots_across_all_modes_and_mutations() {
    // 1. Minimal single-actor app without slots using NONE of the new CSS/a11y features:
    //    covers top-level element + top-level text node, nested elements, click handler,
    //    conditional {#if} insert/remove, and keyed-list {#each} insert/delete/reorder.
    const MINIMAL_SINGLE_APP: &str = r#"
app "MinimalSingleCsr" {
  layout workspace;

  actor counter {
    state count: number = 0;
    state show_banner: bool = true;
    state items: list<text> = ["alpha", "beta"];

    action inc() {
      set count = count + 1;
    }
    action toggle_banner() {
      set show_banner = !show_banner;
    }
    action add_item() {
      set items = append(items, "gamma");
    }
    action reorder_items() {
      set items = ["gamma", "alpha"];
    }

    view {
      top-level-text:
      <section class="counter-box">
        <h1 class="title">Minimal Counter</h1>
        <p class="count-val">{count}</p>
        <button class="inc-btn" type="button" on:click={inc()}>Inc</button>
        <button class="toggle-btn" type="button" on:click={toggle_banner()}>Toggle</button>
        <button class="add-btn" type="button" on:click={add_item()}>Add</button>
        <button class="reorder-btn" type="button" on:click={reorder_items()}>Reorder</button>
        {#if show_banner}
          <p class="cond-banner">Visible banner</p>
        {/if}
        <ul class="item-list">
          {#each items as item key item}
            <li class="item-row">{item}</li>
          {/each}
        </ul>
      </section>
    }
  }
}
"#;
    let single_policy = WodgetPolicy::from_json(
        r#"{
          "schema_version": 3,
          "data": {},
          "capabilities": {},
          "operations": {},
          "providers": {},
          "actors": { "counter": { "reads": [], "uses": [] } }
        }"#,
    )
    .expect("single policy");

    // 2. Multiple actors without slots (no scoped CSS, no live regions).
    const MULTI_NO_SLOTS_APP: &str = r#"
app "MultiNoSlotsCsr" {
  layout workspace;

  actor first {
    state a: number = 1;
    action bump() { set a = a + 1; }
    view {
      <div class="first-box">
        <span class="first-val">{a}</span>
        <button class="first-btn" type="button" on:click={bump()}>BumpA</button>
      </div>
    }
  }

  actor second {
    state b: number = 10;
    action bump() { set b = b + 5; }
    view {
      <div class="second-box">
        <span class="second-val">{b}</span>
        <button class="second-btn" type="button" on:click={bump()}>BumpB</button>
      </div>
    }
  }
}
"#;
    let multi_policy = WodgetPolicy::from_json(
        r#"{
          "schema_version": 3,
          "data": {},
          "capabilities": {},
          "operations": {},
          "providers": {},
          "actors": {
            "first": { "reads": [], "uses": [] },
            "second": { "reads": [], "uses": [] }
          }
        }"#,
    )
    .expect("multi policy");

    // 3. Named actor surfaces + multi-surface single actor (with scoped CSS + isolated_style + live region).
    const MULTI_SURFACE_APP: &str = r#"
app "NamedAndMultiSurfaceCsr" {
  layout workspace {
    <div class="shell">
      <header><actor-slot name="header_slot" /></header>
      <main><actor-slot name="body_slot" /></main>
      <aside><actor-slot name="side_slot" /></aside>
    </div>
  }

  actor main_actor isolated_style {
    state clicks: number = 0;
    state live_msg: text = "";

    scoped style {
      .hdr-title { color: rgb(15, 95, 84); }
    }

    action step() {
      set clicks = clicks + 1;
      set live_msg = "Step " + text(clicks);
    }

    view in header_slot {
      <h1 class="hdr-title">Header {clicks}</h1>
    }

    view in body_slot {
      <section class="body-sec">
        <button class="step-btn" type="button" on:click={step()}>Step</button>
        <div class="csr-live" aria-live="polite">{live_msg}</div>
      </section>
    }
  }

  actor side_actor {
    state note: text = "Sidebar Ready";
    view in side_slot {
      <p class="side-note">{note}</p>
    }
  }
}
"#;
    let surface_policy = WodgetPolicy::from_json(
        r#"{
          "schema_version": 3,
          "data": {},
          "capabilities": {},
          "operations": {},
          "providers": {},
          "actors": {
            "main_actor": { "reads": [], "uses": [] },
            "side_actor": { "reads": [], "uses": [] }
          }
        }"#,
    )
    .expect("surface policy");

    let mut all_routes: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    let b_single_min = compile_wasm(
        MINIMAL_SINGLE_APP,
        &single_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            staged_isolation: env::var_os("WODGET_TEST_STAGED_HOST").is_some(),
            minify_js: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile minimal single minified per-actor");
    all_routes.extend(serve_csr_wasm_bundle(b_single_min, "single-min"));

    let b_single_unmin = compile_wasm(
        MINIMAL_SINGLE_APP,
        &single_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            staged_isolation: env::var_os("WODGET_TEST_STAGED_HOST").is_some(),
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile minimal single unminified per-actor");
    all_routes.extend(serve_csr_wasm_bundle(b_single_unmin, "single-unmin"));

    let b_single_legacy = compile_wasm(
        MINIMAL_SINGLE_APP,
        &single_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: false,
            minify_js: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile minimal single legacy shared-VM");
    all_routes.extend(serve_csr_wasm_bundle(b_single_legacy, "single-legacy"));

    let b_multi = compile_wasm(
        MULTI_NO_SLOTS_APP,
        &multi_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            staged_isolation: env::var_os("WODGET_TEST_STAGED_HOST").is_some(),
            minify_js: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile multi-actor no-slots");
    all_routes.extend(serve_csr_wasm_bundle(b_multi, "multi-noslots"));

    let b_surfaces = compile_wasm(
        MULTI_SURFACE_APP,
        &surface_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            staged_isolation: env::var_os("WODGET_TEST_STAGED_HOST").is_some(),
            minify_js: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile named/multi-surface");
    all_routes.extend(serve_csr_wasm_bundle(b_surfaces, "multi-surface"));

    let server = StaticServer::start(all_routes);
    let mut browser = BrowserSession::launch();

    // Verify all 3 single-actor modes: minified per-actor, unminified per-actor, legacy shared-VM.
    for prefix in ["single-min", "single-unmin", "single-legacy"] {
        browser.navigate(&format!("{}/{prefix}/", server.base_url));
        let res = browser
            .cdp
            .eval_promise(
                r#"
                (async () => {
                  const handle = await globalThis.__P0_1_MOUNT__;
                  const root = document.querySelector('[data-actor-root="counter"]');
                  const initialChildCount = root ? root.childNodes.length : -1;
                  const topText = root && root.firstChild && root.firstChild.nodeType === 3 ? root.firstChild.nodeValue.trim() : null;
                  const title = document.querySelector('.title')?.textContent || null;
                  const initialCount = document.querySelector('.count-val')?.textContent || null;
                  const initialBanner = Boolean(document.querySelector('.cond-banner'));
                  const initialItems = [...document.querySelectorAll('.item-row')].map(e => e.textContent);

                  if (document.querySelector('.inc-btn')) document.querySelector('.inc-btn').click();
                  const countAfterClick = document.querySelector('.count-val')?.textContent || null;

                  if (document.querySelector('.toggle-btn')) document.querySelector('.toggle-btn').click();
                  const bannerAfterRemove = Boolean(document.querySelector('.cond-banner'));
                  if (document.querySelector('.toggle-btn')) document.querySelector('.toggle-btn').click();
                  const bannerAfterReinsert = Boolean(document.querySelector('.cond-banner'));

                  if (document.querySelector('.add-btn')) document.querySelector('.add-btn').click();
                  const itemsAfterAdd = [...document.querySelectorAll('.item-row')].map(e => e.textContent);
                  if (document.querySelector('.reorder-btn')) document.querySelector('.reorder-btn').click();
                  const itemsAfterReorder = [...document.querySelectorAll('.item-row')].map(e => e.textContent);

                  const st = handle.getStats();
                  handle.unmount();
                  return {
                    initialChildCount,
                    topText,
                    title,
                    initialCount,
                    initialBanner,
                    initialItems,
                    countAfterClick,
                    bannerAfterRemove,
                    bannerAfterReinsert,
                    itemsAfterAdd,
                    itemsAfterReorder,
                    blockedAttacks: st.blockedAttacks || 0,
                    lastErrors: st.lastErrors || [],
                  };
                })()
                "#,
            )
            .unwrap_or_else(|e| panic!("{prefix} eval failed: {e}"));

        assert!(
            res["initialChildCount"].as_i64().unwrap_or(0) >= 2,
            "{prefix}: actor root must physically contain top-level text + section children: {res}"
        );
        assert_eq!(res["topText"], "top-level-text:", "{prefix}: {res}");
        assert_eq!(res["title"], "Minimal Counter", "{prefix}: {res}");
        assert_eq!(res["initialCount"], "0", "{prefix}: {res}");
        assert_eq!(res["initialBanner"], true, "{prefix}: {res}");
        assert_eq!(
            res["initialItems"],
            json!(["alpha", "beta"]),
            "{prefix}: {res}"
        );
        assert_eq!(res["countAfterClick"], "1", "{prefix}: {res}");
        assert_eq!(res["bannerAfterRemove"], false, "{prefix}: {res}");
        assert_eq!(res["bannerAfterReinsert"], true, "{prefix}: {res}");
        assert_eq!(
            res["itemsAfterAdd"],
            json!(["alpha", "beta", "gamma"]),
            "{prefix}: {res}"
        );
        assert_eq!(
            res["itemsAfterReorder"],
            json!(["gamma", "alpha"]),
            "{prefix}: {res}"
        );
        assert_eq!(res["blockedAttacks"], 0, "{prefix}: {res}");
        assert_eq!(res["lastErrors"], json!([]), "{prefix}: {res}");
    }

    // Verify multiple actors without slots.
    browser.navigate(&format!("{}/multi-noslots/", server.base_url));
    let multi_res = browser
        .cdp
        .eval_promise(
            r#"
            (async () => {
              const handle = await globalThis.__P0_1_MOUNT__;
              const r1 = document.querySelector('[data-actor-root="first"]');
              const r2 = document.querySelector('[data-actor-root="second"]');
              const initA = document.querySelector('.first-val')?.textContent || null;
              const initB = document.querySelector('.second-val')?.textContent || null;
              document.querySelector('.first-btn')?.click();
              document.querySelector('.second-btn')?.click();
              const nextA = document.querySelector('.first-val')?.textContent || null;
              const nextB = document.querySelector('.second-val')?.textContent || null;
              const st = handle.getStats();
              handle.unmount();
              return {
                r1Children: r1 ? r1.childNodes.length : -1,
                r2Children: r2 ? r2.childNodes.length : -1,
                initA, initB, nextA, nextB,
                blockedAttacks: st.blockedAttacks || 0,
                lastErrors: st.lastErrors || [],
              };
            })()
            "#,
        )
        .expect("multi-noslots eval");
    assert_eq!(multi_res["r1Children"], 1, "{multi_res}");
    assert_eq!(multi_res["r2Children"], 1, "{multi_res}");
    assert_eq!(multi_res["initA"], "1", "{multi_res}");
    assert_eq!(multi_res["initB"], "10", "{multi_res}");
    assert_eq!(multi_res["nextA"], "2", "{multi_res}");
    assert_eq!(multi_res["nextB"], "15", "{multi_res}");
    assert_eq!(multi_res["blockedAttacks"], 0, "{multi_res}");
    assert_eq!(multi_res["lastErrors"], json!([]), "{multi_res}");

    // Verify named surfaces + multi-surface single actor + scoped CSS + live region in fresh CSR.
    browser.navigate(&format!("{}/multi-surface/", server.base_url));
    let surf_res = browser
        .cdp
        .eval_promise(
            r#"
            (async () => {
              const handle = await globalThis.__P0_1_MOUNT__;
              const hdrSlot = document.querySelector('[data-wodget-slot="header_slot"]');
              const bodySlot = document.querySelector('[data-wodget-slot="body_slot"]');
              const sideSlot = document.querySelector('[data-wodget-slot="side_slot"]');
              const initHdr = document.querySelector('.hdr-title')?.textContent || null;
              const hdrColor = document.querySelector('.hdr-title') ? getComputedStyle(document.querySelector('.hdr-title')).color : null;
              const sideNote = document.querySelector('.side-note')?.textContent || null;
              document.querySelector('.step-btn')?.click();
              const nextHdr = document.querySelector('.hdr-title')?.textContent || null;
              const liveText = document.querySelector('.csr-live')?.textContent || null;
              const st = handle.getStats();
              handle.unmount();
              return {
                hdrChildren: hdrSlot ? hdrSlot.childNodes.length : -1,
                bodyChildren: bodySlot ? bodySlot.childNodes.length : -1,
                sideChildren: sideSlot ? sideSlot.childNodes.length : -1,
                initHdr, hdrColor, sideNote, nextHdr, liveText,
                blockedAttacks: st.blockedAttacks || 0,
                lastErrors: st.lastErrors || [],
              };
            })()
            "#,
        )
        .expect("multi-surface eval");
    assert_eq!(surf_res["hdrChildren"], 1, "{surf_res}");
    assert_eq!(surf_res["bodyChildren"], 1, "{surf_res}");
    assert_eq!(surf_res["sideChildren"], 1, "{surf_res}");
    assert_eq!(surf_res["initHdr"], "Header 0", "{surf_res}");
    assert_eq!(surf_res["hdrColor"], "rgb(15, 95, 84)", "{surf_res}");
    assert_eq!(surf_res["sideNote"], "Sidebar Ready", "{surf_res}");
    assert_eq!(surf_res["nextHdr"], "Header 1", "{surf_res}");
    assert_eq!(surf_res["liveText"], "Step 1", "{surf_res}");
    assert_eq!(surf_res["blockedAttacks"], 0, "{surf_res}");
    assert_eq!(surf_res["lastErrors"], json!([]), "{surf_res}");
    assert!(
        browser.cdp.console_errors.is_empty(),
        "zero console errors across CSR modes: {:?}",
        browser.cdp.console_errors
    );
}

struct LiveReplayTransport;
impl SsrTransport for LiveReplayTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        if req.path.contains("/api/notices") || req.url.contains("/api/notices") {
            let bulk: Vec<String> = (0..80).map(|i| format!("b-{i:02}")).collect();
            SsrQueryOutcome::OkJson(
                serde_json::json!({
                    "status": "Replay ready: 83 items",
                    "alert": "Priority: ready",
                    "bulk": bulk
                })
                .to_string(),
            )
        } else {
            SsrQueryOutcome::Error {
                code: "unknown".into(),
                message: format!("unknown path {}", req.path),
            }
        }
    }
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn p0_1_ssr_hydration_gate_actually_defers_live_region_replay_and_sibling_order() {
    // 3-actor SSR app covering R3-01, R3-02, R3-03, R3-04, R3-05, P2-4:
    // - `writer` runs an SSR query returning status, alert, and 80 bulk items (`b-00..b-79`),
    //   publishing 6 ordered store fields (`tail_items`, `head_items`, `bulk_items`,
    //   `show_dynamic_regions`, `status`, `alert`).
    // - `announcer` reads `Notices` and renders:
    //   1) Ordinary shell `<div class="ordinary-host">` that initially has NO live regions
    //      (so fallback `mountRes.out` connects `.ordinary-host` to the live DOM) and receives
    //      a newly created live-region root (`.new-live-root`) + an ordinary wrapper containing
    //      a nested live region (`.nested-live`) AND an interactive button (`.nested-action-btn`)
    //      once `Notices.show_dynamic_regions == true` (R3-03 + R3-01!).
    //   2) Explicit polite/assertive live regions + implicit `[role="status"]` (`head_items`
    //      BEFORE `tail_items` BEFORE `end`) + `.bulk-status` (`80` siblings before `bulk-end`,
    //      exceeding the removed 64-node cap — R3-02/R3-05!).
    // - `gatekeeper` hydrates last so we can inspect the live DOM while HydrationGate is
    //   genuinely blocked AFTER `announcer`'s fallback snapshot frames have executed.
    const DEFERRED_LIVE_APP: &str = r#"
app "DeferredLiveReplay" {
  layout workspace {
    <main>
      <actor-slot name="writer_slot" />
      <section class="connected-live-wrap" role="status">
        <actor-slot name="live_slot" />
      </section>
      <actor-slot name="ordinary_slot" />
      <actor-slot name="gate_slot" />
    </main>
  }

  record NoticePayload {
    status: text;
    alert: text;
    bulk: list<text>;
  }

  fn payload_status(p: option<NoticePayload>) -> text = match (p) {
    Some(d) => d.status;
    None => "";
  };

  fn payload_alert(p: option<NoticePayload>) -> text = match (p) {
    Some(d) => d.alert;
    None => "";
  };

  fn payload_bulk(p: option<NoticePayload>, fallback: list<text>) -> list<text> = match (p) {
    Some(d) => d.bulk;
    None => fallback;
  };

  data Notices {
    tail_items: list<text> = [];
    head_items: list<text> = [];
    bulk_items: list<text> = [];
    stage_a: bool = false;
    stage_b: bool = false;
    status: text = "";
    alert: text = "";
  }

  capability load_notices query(text) -> NoticePayload;
  capability set_tail writes Notices.tail_items;
  capability set_head writes Notices.head_items;
  capability set_bulk writes Notices.bulk_items;
  capability set_stage_a writes Notices.stage_a;
  capability set_stage_b writes Notices.stage_b;
  capability set_status writes Notices.status;
  capability set_alert writes Notices.alert;

  actor writer {
    uses load_notices, set_tail, set_head, set_bulk, set_stage_a, set_stage_b, set_status, set_alert;
    resource boot: NoticePayload = load_notices("init");
    state published: bool = false;
    state empty_bulk: list<text> = [];

    action sync_from_boot(status: text, alert: text, bulk: list<text>) {
      if (!published && status != "") {
        set published = true;
        invoke set_tail(["third"]);
        invoke set_head(["first", "second"]);
        invoke set_bulk(bulk);
        invoke set_stage_a(true);
        invoke set_stage_b(true);
        invoke set_status(status);
        invoke set_alert(alert);
      }
    }

    action drop_tail() {
      invoke set_tail([]);
      invoke set_status("Tail dropped");
    }

    view in writer_slot {
      <div class="writer-box" on:observe={sync_from_boot(payload_status(boot.data), payload_alert(boot.data), payload_bulk(boot.data, empty_bulk))}>
        <span class="writer-status">{if payload_status(boot.data) != "" then payload_status(boot.data) else "loading"}</span>
        <button class="drop-tail-btn" type="button" on:click={drop_tail()}>DropTail</button>
      </div>
    }
  }

  actor announcer {
    reads Notices;
    state local_drop: bool = false;
    state nested_clicks: number = 0;

    action drop_local() {
      set local_drop = true;
    }

    action nested_click() {
      set nested_clicks = nested_clicks + 1;
    }

    // Mounted inside already-connected `<section role="status">`, so `live_slot`
    // has `p.isConnected === true && isLiveRegionEl(p) === true` during fallback
    // replay — genuinely driving >80 siblings and cross-frame `beforeIsPending`
    // through `pendingLogicalOrder`!
    view in live_slot {
      {#each Notices.head_items as h key h}
        <span class="live-item">{h}</span>
      {/each}
      {#if !local_drop}
        {#each Notices.tail_items as t key t}
          <span class="live-item">{t}</span>
        {/each}
      {/if}
      <span class="live-tail">end</span>
      {#each Notices.bulk_items as b key b}
        <span class="bulk-item">{b}</span>
      {/each}
      <span class="bulk-tail">bulk-end</span>
    }

    // Mounted in ordinary non-live slot: `.ordinary-host` connects immediately,
    // while `stage_a` introduces newly created live-region roots/subtrees +
    // ephemeral detached child & transient pending parent, and `stage_b` removes
    // them BEFORE `HydrationGate === Live` (exercising OP_REMOVE_NODE inside
    // detached live subtrees + pending parent recursive teardown!).
    view in ordinary_slot {
      <div class="ordinary-host">
        {#if Notices.stage_a}
          <div class="new-live-root" aria-live="polite">
            <span class="new-live-label">Dynamic root</span>
            {#if !Notices.stage_b}
              <span class="ephemeral-child">Temp</span>
            {/if}
          </div>
          <article class="ordinary-wrap">
            <div class="nested-live" role="status">Nested live</div>
            <button class="nested-action-btn" type="button" on:click={nested_click()}>NestedBtn</button>
            <span class="nested-clicks">{nested_clicks}</span>
          </article>
        {/if}
        {#if Notices.stage_a && !Notices.stage_b}
          <div class="transient-live" role="status">
            <span class="transient-child">Gone</span>
          </div>
        {/if}
        <span class="mounted-stay">Stay</span>
      </div>
      <div class="live-polite" aria-live="polite">{Notices.status}</div>
      <div class="live-assertive" aria-live="assertive">{Notices.alert}</div>
      <button class="local-drop-btn" type="button" on:click={drop_local()}>DropLocal</button>
    }
  }

  actor gatekeeper {
    state ok: text = "Gate Ready";
    view in gate_slot {
      <p class="gate-ok">{ok}</p>
    }
  }
}
"#;

    let policy = WodgetPolicy::from_json(
        r#"{
          "schema_version": 3,
          "data": {
            "Notices": {
              "fields": {
                "tail_items": { "list": "text" },
                "head_items": { "list": "text" },
                "bulk_items": { "list": "text" },
                "stage_a": "bool",
                "stage_b": "bool",
                "status": "text",
                "alert": "text"
              }
            }
          },
          "capabilities": {
            "set_tail": { "store": "Notices", "field": "tail_items" },
            "set_head": { "store": "Notices", "field": "head_items" },
            "set_bulk": { "store": "Notices", "field": "bulk_items" },
            "set_stage_a": { "store": "Notices", "field": "stage_a" },
            "set_stage_b": { "store": "Notices", "field": "stage_b" },
            "set_status": { "store": "Notices", "field": "status" },
            "set_alert": { "store": "Notices", "field": "alert" }
          },
          "records": {
            "NoticePayload": {
              "status": "text",
              "alert": "text",
              "bulk": { "list": "text" }
            }
          },
          "operations": {
            "load_notices": {
              "kind": "query",
              "input": "text",
              "output": { "record": "NoticePayload" },
              "binding": "notices_api"
            }
          },
          "providers": {
            "notices_api": { "transport": "json", "path": "/api/notices" }
          },
          "actors": {
            "writer": { "reads": [], "uses": ["load_notices", "set_tail", "set_head", "set_bulk", "set_stage_a", "set_stage_b", "set_status", "set_alert"] },
            "announcer": { "reads": ["Notices"], "uses": [] },
            "gatekeeper": { "reads": [], "uses": [] }
          }
        }"#,
    )
    .expect("deferred live policy");

    let mut bundle = compile_wasm(
        DEFERRED_LIVE_APP,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            staged_isolation: env::var_os("WODGET_TEST_STAGED_HOST").is_some(),
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile deferred live ssr bundle");

    bundle
        .attach_runtime_dir(&stage_runtime_dir())
        .expect("attach release runtimes");

    let ssr_bundle = SsrBundle::from_wasm_bundle(&bundle).expect("ssr bundle");
    let mut actor_engine = InProcessActorEngine::new();
    let mut broker_engine = InProcessBrokerEngine::new();
    let mut ssr_out = Vec::new();
    let ssr_req = SsrRequest {
        path: "/".into(),
        host: Some(SsrHostContext::default()),
        ssr_deadline_ms: 2000,
        ..SsrRequest::default()
    };
    stream_page(
        &ssr_bundle,
        &ssr_req,
        &mut actor_engine,
        &mut broker_engine,
        Arc::new(LiveReplayTransport),
        &mut ssr_out,
    )
    .expect("stream deferred live page");
    let ssr_html = String::from_utf8(ssr_out).expect("utf8 ssr html");

    let bulk_json: Vec<String> = (0..80).map(|i| format!("b-{i:02}")).collect();
    let mut expected_bulk_with_tail = bulk_json.clone();
    expected_bulk_with_tail.push("bulk-end".into());

    let harness_html = format!(
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><title>P0-1 Deferred Live Harness</title></head>
<body>
<template id="ssr-tpl">{ssr_html}</template>
<div id="stage"></div>
</body></html>"#
    );

    let mut routes: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    routes.insert(
        "/".into(),
        ("text/html; charset=utf-8".into(), harness_html.into_bytes()),
    );
    routes.insert(
        "/dom-shell.mjs".into(),
        (
            "application/javascript; charset=utf-8".into(),
            bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    routes.insert(
        "/manifest.json".into(),
        (
            "application/json".into(),
            bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    for (name, bytes) in &bundle.binary_files {
        let ct = if name.ends_with(".wasm") {
            "application/wasm"
        } else {
            "application/octet-stream"
        };
        routes.insert(format!("/{name}"), (ct.to_owned(), bytes.clone()));
    }
    routes.insert(
        "/api/notices".into(),
        (
            "application/json".into(),
            serde_json::json!({
                "status": "Replay ready: 83 items",
                "alert": "Priority: ready",
                "bulk": bulk_json
            })
            .to_string()
            .into_bytes(),
        ),
    );

    let server = StaticServer::start(routes);
    let mut browser = BrowserSession::launch();
    browser.navigate(&format!("{}/", server.base_url));

    let result = browser
        .cdp
        .eval_promise(
            r#"
            (async () => {
              const sleep = ms => new Promise(r => setTimeout(r, ms));
              const { mount } = await import('/dom-shell.mjs');
              const stage = document.getElementById('stage');
              const tpl = document.getElementById('ssr-tpl');
              const cloneSsr = () => {
                stage.innerHTML = '';
                const frag = tpl.content.cloneNode(true);
                stage.appendChild(frag);
                return stage.querySelector('[data-wodget-ssr="true"]');
              };
              const tamperSlot = (root, slotName) => {
                for (const tplEl of stage.querySelectorAll(`template[data-wodget-swap="${slotName}"]`)) {
                  tplEl.remove();
                }
                const slotEl = root.querySelector(`[data-wodget-slot="${slotName}"]`);
                if (slotEl) {
                  const bogus = document.createElement('span');
                  bogus.textContent = 'tampered';
                  slotEl.prepend(bogus);
                }
              };
              // Plain-object facade copying all own enumerable WASM exports (NEVER writing to
              // frozen WebAssembly.Instance.exports via Object.create prototype inheritance!).
              const wrapExports = (exportsObj, counters, omitBatch) => {
                const plain = {};
                for (const k of Object.keys(exportsObj)) {
                  const val = exportsObj[k];
                  if (omitBatch && k === 'actor_deliver_store_update_batch') continue;
                  if (typeof val === 'function' && k === 'actor_deliver_store_update_batch') {
                    plain[k] = (...args) => { counters.batchStoreUpdates += 1; return val(...args); };
                  } else if (typeof val === 'function' && k === 'actor_deliver_store_update') {
                    plain[k] = (...args) => { counters.singleStoreUpdates += 1; return val(...args); };
                  } else if (typeof val === 'function' && k === 'broker_validate_frame') {
                    plain[k] = (...args) => { counters.validatedFrames += 1; return val(...args); };
                  } else if (typeof val === 'function' && k === 'broker_host_step') {
                    plain[k] = (...args) => {
                      const rc = val(...args);
                      // Count WHST APPLY replies, never requests or unrelated broker work.
                      if (rc === 1 && exportsObj.broker_output_len() >= 12) {
                        const header = new DataView(exportsObj.memory.buffer, exportsObj.broker_output_ptr(), 12);
                        if (header.getUint32(0, true) === 0x54534857 && header.getUint16(6, true) === 102)
                          counters.validatedFrames += 1;
                      }
                      return rc;
                    };
                  } else {
                    plain[k] = val;
                  }
                }
                return plain;
              };

              const origInst = WebAssembly.instantiate;
              let stagedHost = false;
              const runBlockedScenario = async (omitBatch) => {
                const root = cloneSsr();
                tamperSlot(root, 'live_slot');
                tamperSlot(root, 'ordinary_slot');
                tamperSlot(root, 'gate_slot');
                const counters = { batchStoreUpdates: 0, singleStoreUpdates: 0, validatedFrames: 0 };
                let actorMounts = 0;
                let gatePaused = false;
                let releaseGate = null;
                const gatePromise = new Promise(r => { releaseGate = r; });
                let blockedSnap = null;

                WebAssembly.instantiate = async function(modOrBytes, imports) {
                  const res = await origInst.call(WebAssembly, modOrBytes, imports);
                  const inst = res.instance || res;
                  if (inst.exports && (typeof inst.exports.broker_validate_frame === 'function' ||
                      typeof inst.exports.broker_host_step === 'function')) {
                    stagedHost = typeof inst.exports.broker_host_step === 'function';
                    const plainBroker = wrapExports(inst.exports, counters, false);
                    return res.instance ? { module: res.module, instance: { exports: plainBroker } } : { exports: plainBroker };
                  }
                  if (inst.exports && typeof inst.exports.actor_mount === 'function') {
                    actorMounts += 1;
                    if (actorMounts === 4) {
                      const plainActor = wrapExports(inst.exports, counters, omitBatch);
                      return res.instance ? { module: res.module, instance: { exports: plainActor } } : { exports: plainActor };
                    }
                    if (actorMounts === 5) {
                      gatePaused = true;
                      const liveSlotEl = root.querySelector('[data-wodget-slot="live_slot"]');
                      blockedSnap = {
                        polite: (root.querySelector('.live-polite')?.textContent || '').trim(),
                        assertive: (root.querySelector('.live-assertive')?.textContent || '').trim(),
                        hasLivePolite: Boolean(root.querySelector('.live-polite')),
                        hasLiveAssertive: Boolean(root.querySelector('.live-assertive')),
                        liveSlotConnected: Boolean(liveSlotEl?.isConnected),
                        liveSlotChildCount: liveSlotEl ? liveSlotEl.children.length : -1,
                        hasNewLiveRoot: Boolean(root.querySelector('.new-live-root')),
                        hasNestedWrap: Boolean(root.querySelector('.ordinary-wrap')),
                        hasTransientLive: Boolean(root.querySelector('.transient-live')),
                        ordinaryHostConnected: Boolean(root.querySelector('.ordinary-host')?.isConnected),
                        mountedStayConnected: Boolean(root.querySelector('.mounted-stay')?.isConnected),
                        countersWhileBlocked: { ...counters },
                      };
                      await gatePromise;
                    }
                  }
                  return res;
                };
                try {
                  const mountProm = mount(root, { config: '/manifest.json' });
                  // WHST restores a transaction in one batch. An incomplete
                  // actor must fail before the next actor or any single writes.
                  let failed = false;
                  mountProm.catch(() => { failed = true; });
                  for (let i = 0; i < 150 && !gatePaused && !failed; i++) await sleep(20);
                  releaseGate();
                  if (omitBatch && stagedHost) {
                    try { (await mountProm).unmount(); }
                    catch (err) {
                      return { rejected: true, gatePaused, actorMounts, counters,
                        announced: Boolean(root.querySelector('.new-live-root')), error: String(err) };
                    }
                    throw new Error('staged recovery accepted a missing batch export');
                  }
                  const handle = await mountProm;
                  const liveSlotEl = root.querySelector('[data-wodget-slot="live_slot"]');
                  const liveSnap = {
                    polite: (root.querySelector('.live-polite')?.textContent || '').trim(),
                    assertive: (root.querySelector('.live-assertive')?.textContent || '').trim(),
                    items: [...root.querySelectorAll('[data-wodget-slot="live_slot"] > .live-item, [data-wodget-slot="live_slot"] > .live-tail')].map(e => e.textContent),
                    bulkItems: [...root.querySelectorAll('[data-wodget-slot="live_slot"] > .bulk-item, [data-wodget-slot="live_slot"] > .bulk-tail')].map(e => e.textContent),
                    allLiveSlotItems: liveSlotEl ? [...liveSlotEl.children].map(e => e.textContent) : [],
                    newLiveRootText: (root.querySelector('.new-live-label')?.textContent || '').trim(),
                    hasEphemeralChild: Boolean(root.querySelector('.ephemeral-child')),
                    hasTransientLive: Boolean(root.querySelector('.transient-live')),
                    nestedLiveText: (root.querySelector('.nested-live')?.textContent || '').trim(),
                    mountedStayConnected: Boolean(root.querySelector('.mounted-stay')?.isConnected),
                  };
                  // R3-01: interactive button inside deferred live subtree activates cleanly once Live!
                  root.querySelector('.nested-action-btn').click();
                  const nestedClicksAfter = (root.querySelector('.nested-clicks')?.textContent || '').trim();
                  // Post-Live OP_REMOVE_NODE of previously-deferred sibling agrees with nodeParent/nodeChildren!
                  root.querySelector('.local-drop-btn').click();
                  const afterDropItems = [...root.querySelectorAll('[data-wodget-slot="live_slot"] > .live-item, [data-wodget-slot="live_slot"] > .live-tail')].map(e => e.textContent);
                  const st = handle.getStats();
                  handle.unmount();
                  return {
                    gatePaused,
                    blockedSnap,
                    liveSnap,
                    nestedClicksAfter,
                    afterDropItems,
                    counters,
                    fallback: Boolean(st.hydrationFallback),
                    blockedAttacks: st.blockedAttacks || 0,
                    unexpectedErrors: (st.lastErrors || []).filter(e => e.code !== 'hydration_fallback'),
                  };
                } finally {
                  WebAssembly.instantiate = origInst;
                }
              };

              // ---- Subtest 1A: Standard batched production path (batchStoreUpdates === 1) ----
              const batched = await runBlockedScenario(false);

              // ---- Subtest 1B: Genuine 7-frame multi-frame pending path on ALREADY-CONNECTED
              // live_slot (p.isConnected === true): 85 pending siblings (>64) in pendingLogicalOrder,
              // cross-frame beforeIsPending, OP_REMOVE_NODE on child inside detached deferred
              // live-region subtree (P1 fix), and OP_REMOVE_NODE on pending parent tearing down
              // detached descendants! ----
              const multiFrame = await runBlockedScenario(true);

              // ---- Subtest 2: Clean SSR strict confirmReplay (reject & accept) + live store relay ----
              const rootReject = cloneSsr();
              let rejectThrew = false;
              try {
                await mount(rootReject, {
                  config: '/manifest.json',
                  confirmReplay: () => false,
                });
              } catch {
                rejectThrew = true;
              }

              const rootAccept = cloneSsr();
              let confirmCalls = 0;
              const handleAccept = await mount(rootAccept, {
                config: '/manifest.json',
                confirmReplay: () => { confirmCalls += 1; return true; },
              });
              const acceptPolite = (rootAccept.querySelector('.live-polite')?.textContent || '').trim();
              const acceptItems = [...rootAccept.querySelectorAll('[data-wodget-slot="live_slot"] > .live-item, [data-wodget-slot="live_slot"] > .live-tail')].map(e => e.textContent);
              const acceptBulkLen = rootAccept.querySelectorAll('[data-wodget-slot="live_slot"] > .bulk-item, [data-wodget-slot="live_slot"] > .bulk-tail').length;
              rootAccept.querySelector('.drop-tail-btn').click();
              await sleep(60);
              const acceptAfterDropPolite = (rootAccept.querySelector('.live-polite')?.textContent || '').trim();
              const acceptAfterDropItems = [...rootAccept.querySelectorAll('[data-wodget-slot="live_slot"] > .live-item, [data-wodget-slot="live_slot"] > .live-tail')].map(e => e.textContent);
              const stAccept = handleAccept.getStats();
              handleAccept.unmount();

              // ---- Subtest 3: Disposal/abort while pending deferred live-region updates (incl. 85 connected
              // live_slot siblings + newly created live-region subtrees) are queued ----
              const rootDispose = cloneSsr();
              tamperSlot(rootDispose, 'live_slot');
              tamperSlot(rootDispose, 'ordinary_slot');
              tamperSlot(rootDispose, 'gate_slot');
              let dispMounts = 0;
              let dispPaused = false;
              let releaseDisp = null;
              const dispGate = new Promise(r => { releaseDisp = r; });
              WebAssembly.instantiate = async function(modOrBytes, imports) {
                const res = await origInst.call(WebAssembly, modOrBytes, imports);
                const inst = res.instance || res;
                if (inst.exports && typeof inst.exports.actor_mount === 'function') {
                  dispMounts += 1;
                  if (dispMounts === 5) {
                    dispPaused = true;
                    await dispGate;
                    throw new Error('ABORT_BEFORE_LIVE');
                  }
                }
                return res;
              };
              let disposeThrew = false;
              let disposeSnapAfter = null;
              try {
                const p = mount(rootDispose, { config: '/manifest.json' });
                for (let i = 0; i < 150 && !dispPaused; i++) await sleep(20);
                releaseDisp();
                try { await p; } catch { disposeThrew = true; }
                await sleep(50);
                disposeSnapAfter = {
                  polite: (rootDispose.querySelector('.live-polite')?.textContent || '').trim(),
                  assertive: (rootDispose.querySelector('.live-assertive')?.textContent || '').trim(),
                  items: [...rootDispose.querySelectorAll('[data-wodget-slot="live_slot"] > *')].map(e => e.textContent),
                  hasNewLiveRoot: Boolean(rootDispose.querySelector('.new-live-root')),
                };
              } finally {
                WebAssembly.instantiate = origInst;
              }

              return {
                batched,
                multiFrame,
                stagedHost,
                subtest2: {
                  rejectThrew,
                  confirmCalls,
                  acceptPolite,
                  acceptItems,
                  acceptBulkLen,
                  acceptAfterDropPolite,
                  acceptAfterDropItems,
                  hydrated: Boolean(stAccept.hydrated),
                  blockedAttacks: stAccept.blockedAttacks || 0,
                  lastErrors: stAccept.lastErrors || [],
                },
                subtest3: {
                  dispPaused,
                  disposeThrew,
                  disposeSnapAfter,
                },
              };
            })()
            "#,
        )
        .expect("run P0-1/R3 SSR live-region deferral suite");

    let mut expected_all_live_slot: Vec<String> = vec![
        "first".into(),
        "second".into(),
        "third".into(),
        "end".into(),
    ];
    expected_all_live_slot.extend(expected_bulk_with_tail.iter().cloned());

    let staged = env::var_os("WODGET_TEST_STAGED_HOST").is_some();
    assert_eq!(result["stagedHost"], staged);
    let mut cases = vec![("batched", &result["batched"], 1i64, 0i64)];
    if staged {
        let missing = &result["multiFrame"];
        assert_eq!(missing["rejected"], true, "{missing}");
        assert_eq!(missing["actorMounts"], 4);
        assert_eq!(missing["gatePaused"], false);
        assert_eq!(missing["announced"], false);
        assert_eq!(missing["counters"]["singleStoreUpdates"], 0);
        assert_eq!(missing["counters"]["batchStoreUpdates"], 0);
    } else {
        // Immediate recovery alone supports the seven single-update fallback.
        cases.push(("multiFrame", &result["multiFrame"], 0i64, 7i64));
    }
    for (label, data, exp_batch, exp_single) in cases {
        assert_eq!(data["gatePaused"], true, "{label}: {data}");
        assert_eq!(data["fallback"], true, "{label}: {data}");
        assert_eq!(
            data["counters"]["batchStoreUpdates"].as_i64(),
            Some(exp_batch),
            "{label}: exact batchStoreUpdates count mismatch: {data}"
        );
        assert_eq!(
            data["counters"]["singleStoreUpdates"].as_i64(),
            Some(exp_single),
            "{label}: exact singleStoreUpdates count mismatch: {data}"
        );
        assert!(
            data["blockedSnap"]["countersWhileBlocked"]["validatedFrames"]
                .as_i64()
                .unwrap_or(0)
                >= (if exp_single > 0 { 8 } else { 3 }),
            "{label}: real broker-validated WFRM frames must have executed while blocked: {data}"
        );
        // While HydrationGate is blocked:
        // - `live_slot` IS ALREADY CONNECTED (`p.isConnected === true`), yet ALL 85 children are
        //   genuinely deferred in `pendingLogicalOrder` (`liveSlotChildCount === 0`)!
        // - ordinary non-live `.ordinary-host` + `.mounted-stay` ARE connected,
        // - newly introduced `.new-live-root`, `.ordinary-wrap` (nested live region),
        //   `.transient-live`, `.live-polite`, and `.live-assertive` are ALL DEFERRED!
        assert_eq!(
            data["blockedSnap"]["liveSlotConnected"], true,
            "{label}: live_slot parent MUST be connected so inserts exercise pendingLogicalOrder: {data}"
        );
        assert_eq!(
            data["blockedSnap"]["liveSlotChildCount"], 0,
            "{label}: all 85 children of connected live_slot MUST be deferred while blocked: {data}"
        );
        assert_eq!(
            data["blockedSnap"]["ordinaryHostConnected"], true,
            "{label}: ordinary non-live container mounts immediately: {data}"
        );
        assert_eq!(
            data["blockedSnap"]["mountedStayConnected"], true,
            "{label}: ordinary mounted sibling stays connected while live siblings defer: {data}"
        );
        assert_eq!(
            data["blockedSnap"]["hasNewLiveRoot"], false,
            "{label}: newly created live-region root MUST be deferred while blocked (R3-03): {data}"
        );
        assert_eq!(
            data["blockedSnap"]["hasNestedWrap"], false,
            "{label}: ordinary subtree containing nested live region MUST be deferred while blocked (R3-03): {data}"
        );
        assert_eq!(
            data["blockedSnap"]["hasTransientLive"], false,
            "{label}: transient pending live-region parent MUST be deferred while blocked: {data}"
        );
        assert_eq!(
            data["blockedSnap"]["hasLivePolite"], false,
            "{label}: {data}"
        );
        assert_eq!(
            data["blockedSnap"]["hasLiveAssertive"], false,
            "{label}: {data}"
        );

        // After HydrationGate === Live:
        assert_eq!(
            data["liveSnap"]["polite"], "Replay ready: 83 items",
            "{label}: {data}"
        );
        assert_eq!(
            data["liveSnap"]["assertive"], "Priority: ready",
            "{label}: {data}"
        );
        assert_eq!(
            data["liveSnap"]["items"],
            json!(["first", "second", "third", "end"]),
            "{label}: exact sibling order preserved across deferred flush: {data}"
        );
        assert_eq!(
            data["liveSnap"]["bulkItems"],
            json!(expected_bulk_with_tail),
            "{label}: all 80 (>64) deferred siblings must flush in exact deterministic order (R3-02): {data}"
        );
        assert_eq!(
            data["liveSnap"]["allLiveSlotItems"],
            json!(expected_all_live_slot),
            "{label}: all 85 connected live_slot children flushed in exact logical order: {data}"
        );
        assert_eq!(
            data["liveSnap"]["newLiveRootText"], "Dynamic root",
            "{label}: R3-03 new live root flushed on Live: {data}"
        );
        assert_eq!(
            data["liveSnap"]["hasEphemeralChild"], false,
            "{label}: Phase H P1 fix — OP_REMOVE_NODE on child inside detached deferred live subtree must succeed without leaking zombie child: {data}"
        );
        assert_eq!(
            data["liveSnap"]["hasTransientLive"], false,
            "{label}: R3-02 — OP_REMOVE_NODE on pending parent must tear down detached descendants cleanly: {data}"
        );
        assert_eq!(
            data["liveSnap"]["mountedStayConnected"], true,
            "{label}: ordinary mounted sibling preserved intact on Live: {data}"
        );
        assert_eq!(
            data["liveSnap"]["nestedLiveText"], "Nested live",
            "{label}: R3-03 nested live subtree flushed on Live: {data}"
        );
        assert_eq!(
            data["nestedClicksAfter"], "1",
            "{label}: R3-01 interactive button inside deferred live subtree activated cleanly on Live: {data}"
        );
        assert_eq!(
            data["afterDropItems"],
            json!(["first", "second", "end"]),
            "{label}: post-Live OP_REMOVE_NODE of previously-deferred sibling agrees with bookkeeping: {data}"
        );
        assert_eq!(data["blockedAttacks"], 0, "{label}: {data}");
        assert_eq!(data["unexpectedErrors"], json!([]), "{label}: {data}");
    }

    // Subtest 2: Clean SSR strict confirmReplay (reject & accept) + live store relay after Live.
    assert_eq!(result["subtest2"]["rejectThrew"], true, "{result}");
    assert_eq!(result["subtest2"]["confirmCalls"], 1, "{result}");
    assert_eq!(result["subtest2"]["hydrated"], true, "{result}");
    assert_eq!(
        result["subtest2"]["acceptPolite"], "Replay ready: 83 items",
        "{result}"
    );
    assert_eq!(
        result["subtest2"]["acceptItems"],
        json!(["first", "second", "third", "end"]),
        "{result}"
    );
    assert_eq!(result["subtest2"]["acceptBulkLen"], 81, "{result}");
    assert_eq!(
        result["subtest2"]["acceptAfterDropPolite"], "Tail dropped",
        "{result}"
    );
    assert_eq!(
        result["subtest2"]["acceptAfterDropItems"],
        json!(["first", "second", "end"]),
        "{result}"
    );
    assert_eq!(result["subtest2"]["blockedAttacks"], 0, "{result}");
    assert_eq!(result["subtest2"]["lastErrors"], json!([]), "{result}");

    // Subtest 3: Disposed/aborted mount with pending deferred live-region updates clears root & never flushes!
    assert_eq!(result["subtest3"]["dispPaused"], true, "{result}");
    assert_eq!(result["subtest3"]["disposeThrew"], true, "{result}");
    assert_eq!(
        result["subtest3"]["disposeSnapAfter"]["polite"], "",
        "{result}"
    );
    assert_eq!(
        result["subtest3"]["disposeSnapAfter"]["assertive"], "",
        "{result}"
    );
    assert_eq!(
        result["subtest3"]["disposeSnapAfter"]["items"],
        json!([]),
        "{result}"
    );
    assert_eq!(
        result["subtest3"]["disposeSnapAfter"]["hasNewLiveRoot"], false,
        "{result}"
    );
    assert!(
        browser.cdp.console_errors.is_empty(),
        "zero browser console errors: {:?}",
        browser.cdp.console_errors
    );
}
