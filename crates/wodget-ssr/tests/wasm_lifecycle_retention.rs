//! Focused real-Chromium regression tests for WASM memory retention following
//! actor unmount, standalone auto-boot global cleanup, partial initialization /
//! async teardown, and `WASM_MEMORY_ALLOCATION_FAILED` diagnostics.
//!
//! Run explicitly with:
//!   cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test wasm_lifecycle_retention -- --ignored --nocapture

#![forbid(unsafe_code)]

use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command as ProcessCommand, Stdio},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    check::Policy as WodgetPolicy,
    wasm::{ValueProfile, WasmBundle, WasmEmitOptions, compile_wasm},
    web::profile::Profile,
};
use wodget_ssr::{
    ApiResponse, HttpApiHandler, InProcessActorEngine, InProcessBrokerEngine, SsrBundle,
    SsrHttpServerConfig, SsrPageOptions, SsrQueryOutcome, SsrQueryRequest, SsrRequest,
    SsrServerOptions, SsrTransport, spawn_ssr_server, stream_page,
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
        "wodget-lifecycle-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn read_leb_u32(bytes: &[u8], pos: &mut usize) -> Option<u32> {
    let mut result = 0u32;
    let mut shift = 0u32;
    while *pos < bytes.len() && shift < 35 {
        let b = bytes[*pos];
        *pos += 1;
        result |= ((b & 0x7f) as u32) << shift;
        if (b & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

/// Inspects a compiled WebAssembly binary to extract its declared initial memory
/// page count and exported symbol names so tests verify crate-local stack/feature
/// configuration without trusting opaque prebuilt files.
fn inspect_wasm_binary(bytes: &[u8]) -> (Option<u32>, Vec<String>) {
    assert!(
        bytes.len() >= 8 && &bytes[0..4] == b"\0asm",
        "invalid WASM magic header"
    );
    let mut pos = 8usize;
    let mut initial_pages = None;
    let mut exports = Vec::new();
    while pos < bytes.len() {
        let sec_id = bytes[pos];
        pos += 1;
        let sec_len = read_leb_u32(bytes, &mut pos).expect("wasm section len") as usize;
        let sec_end = pos + sec_len;
        if sec_id == 5 {
            // Memory section
            let mut p = pos;
            let count = read_leb_u32(bytes, &mut p).expect("memory count");
            if count >= 1 {
                let flags = bytes[p];
                p += 1;
                let init = read_leb_u32(bytes, &mut p).expect("memory initial pages");
                let _ = flags;
                initial_pages = Some(init);
            }
        } else if sec_id == 7 {
            // Export section
            let mut p = pos;
            let count = read_leb_u32(bytes, &mut p).expect("export count");
            for _ in 0..count {
                let name_len = read_leb_u32(bytes, &mut p).expect("export name len") as usize;
                let name = String::from_utf8_lossy(&bytes[p..p + name_len]).into_owned();
                p += name_len;
                let _kind = bytes[p];
                p += 1;
                let _idx = read_leb_u32(bytes, &mut p).expect("export index");
                exports.push(name);
            }
        }
        pos = sec_end;
    }
    (initial_pages, exports)
}

/// Canonical locked WASM runtime build executed from the crate's own working
/// directory so crate-local `.cargo/config.toml` stack-size rustflags
/// (`-zstack-size=131072` for actor, `-zstack-size=65536` for broker) are
/// always preserved. Uses separate target directories for core vs full actor
/// variants so one can never overwrite or silently satisfy the other.
fn build_canonical_wasm_artifact(
    crate_rel: &str,
    artifact_name: &str,
    target_dir_rel: &str,
    extra_args: &[&str],
) -> Vec<u8> {
    let root = repo_root();
    let crate_dir = root.join(crate_rel);
    let target_dir = root.join(target_dir_rel);
    let mut cmd = ProcessCommand::new("cargo");
    // Clear inherited RUSTFLAGS / CARGO_ENCODED_RUSTFLAGS so crate-local
    // `.cargo/config.toml` target rustflags are always honored identically
    // across clean checkouts and CI environments.
    cmd.current_dir(&crate_dir)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env("CARGO_INCREMENTAL", "0")
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            "wasm32-wasip1",
            "--target-dir",
        ])
        .arg(&target_dir)
        .args(extra_args);
    let output = cmd
        .output()
        .expect("invoke canonical cargo build for wasm target");
    assert!(
        output.status.success(),
        "canonical WASM build failed in {} ({artifact_name}):\nstdout: {}\nstderr: {}",
        crate_dir.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let wasm_path = target_dir
        .join("wasm32-wasip1")
        .join("release")
        .join(artifact_name);
    fs::read(&wasm_path).unwrap_or_else(|e| panic!("read {}: {e}", wasm_path.display()))
}

fn stage_wasm_runtime_dir() -> PathBuf {
    static STAGED: OnceLock<PathBuf> = OnceLock::new();
    STAGED
        .get_or_init(|| {
            let dir = unique_temp_dir("validated-rt");
            let actor_core = build_canonical_wasm_artifact(
                "crates/actor-wasm-runtime",
                "actor_wasm_runtime.wasm",
                "crates/actor-wasm-runtime/target/core-variant",
                &["--no-default-features"],
            );
            let actor_full = build_canonical_wasm_artifact(
                "crates/actor-wasm-runtime",
                "actor_wasm_runtime.wasm",
                "crates/actor-wasm-runtime/target",
                &[],
            );
            let broker = build_canonical_wasm_artifact(
                "crates/fetch-broker-wasm",
                "fetch_broker_wasm.wasm",
                "crates/fetch-broker-wasm/target",
                &[],
            );

            // Verify declared memory pages, exported ABI symbols, and core-vs-full
            // feature distinction match canonical production builds.
            let (core_pages, core_exports) = inspect_wasm_binary(&actor_core);
            assert!(
                matches!(core_pages, Some(p) if p <= 4),
                "actor core declared memory pages unexpected (expected <=4, got {core_pages:?}); crate-local -zstack-size=131072 may not have applied"
            );
            assert!(
                core_exports.iter().any(|e| e == "actor_bind_isolated_actor")
                    && core_exports.iter().any(|e| e == "actor_hydrate")
                    && core_exports.iter().any(|e| e == "actor_capabilities_flags")
                    && core_exports.iter().any(|e| e == "actor_deliver_store_update_batch")
                    && core_exports.iter().any(|e| e == "actor_dispose"),
                "actor core missing required isolated/hydration ABI exports"
            );

            let (full_pages, full_exports) = inspect_wasm_binary(&actor_full);
            assert!(
                matches!(full_pages, Some(p) if p <= 4),
                "actor full declared memory pages unexpected (expected <=4, got {full_pages:?})"
            );
            assert!(
                full_exports.iter().any(|e| e == "actor_bind_isolated_actor")
                    && full_exports.iter().any(|e| e == "actor_hydrate")
                    && full_exports.iter().any(|e| e == "actor_capabilities_flags")
                    && full_exports.iter().any(|e| e == "actor_deliver_store_update_batch")
                    && full_exports.iter().any(|e| e == "actor_dispose"),
                "actor full missing required isolated/hydration ABI exports"
            );
            assert!(
                actor_core.len() < actor_full.len(),
                "expected core actor runtime (--no-default-features, {} bytes) to be smaller than full doc-engine runtime ({} bytes)",
                actor_core.len(),
                actor_full.len()
            );

            let (broker_pages, broker_exports) = inspect_wasm_binary(&broker);
            assert_eq!(
                broker_pages,
                Some(2),
                "fetch broker declared memory pages must equal 2 (crate-local -zstack-size=65536)"
            );
            assert!(
                broker_exports.iter().any(|e| e == "broker_init_relays")
                    && broker_exports.iter().any(|e| e == "broker_route_store_write_batch"),
                "fetch broker missing isolated relay exports"
            );

            fs::write(dir.join("actor_wasm_runtime.wasm"), &actor_full)
                .expect("stage actor_wasm_runtime.wasm");
            fs::write(dir.join("actor_wasm_runtime_core.wasm"), &actor_core)
                .expect("stage actor_wasm_runtime_core.wasm");
            fs::write(dir.join("fetch_broker_wasm.wasm"), &broker)
                .expect("stage fetch_broker_wasm.wasm");
            dir
        })
        .clone()
}

fn attach_validated_wasm_runtimes(bundle: &mut WasmBundle) {
    let rt_dir = stage_wasm_runtime_dir();
    bundle
        .attach_runtime_dir(&rt_dir)
        .expect("attach validated WASM runtimes");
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
        stream.set_read_timeout(Some(Duration::from_secs(60)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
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
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if Instant::now() > deadline {
                return Err(format!(
                    "CDP {method} (id={id}) timed out; errors={:?}",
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

    fn collect_garbage(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        // Explicitly check and propagate any CDP GC error instead of discarding it.
        let _ = self.call("HeapProfiler.collectGarbage", json!({}))?;
        Ok(())
    }

    fn eval_json(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({
                "expression": expr,
                "returnByValue": true,
                "awaitPromise": false,
            }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(format!("JS exception in eval_json: {}", res["exceptionDetails"]).into());
        }
        Ok(res["result"]["value"].clone())
    }

    fn eval_promise(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({
                "expression": expr,
                "returnByValue": true,
                "awaitPromise": true,
            }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(
                format!("JS exception in eval_promise: {}", res["exceptionDetails"]).into(),
            );
        }
        Ok(res["result"]["value"].clone())
    }

    fn navigate_and_wait(&mut self, url: &str) -> Result<(), Box<dyn std::error::Error>> {
        self.call("Page.navigate", json!({ "url": url }))?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(state) = self.eval_json("document.readyState")
                && state.as_str() == Some("complete")
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Err(format!("timed out waiting for {url} to load").into())
    }
}

struct BrowserSession {
    child: Child,
    profile_dir: PathBuf,
    cdp: CdpClient,
}

impl BrowserSession {
    fn launch(label: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let browser = find_browser();
        let profile_dir = unique_temp_dir(&format!("profile-{label}"));
        let child = ProcessCommand::new(&browser)
            .args([
                "--headless=new",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-gpu",
                "--disable-background-networking",
                "--disable-sync",
                "--metrics-recording-only",
                "--remote-debugging-port=0",
                &format!("--user-data-dir={}", profile_dir.display()),
                "about:blank",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let active_port = profile_dir.join("DevToolsActivePort");
        let mut cdp = CdpClient::connect_when_ready(&active_port, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Page.enable", json!({}))?;
        cdp.call("Log.enable", json!({}))?;
        cdp.call("HeapProfiler.enable", json!({}))?;
        Ok(Self {
            child,
            profile_dir,
            cdp,
        })
    }
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for _ in 0..10 {
            if fs::remove_dir_all(&self.profile_dir).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

struct StaticFileServer {
    base_url: String,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl StaticFileServer {
    fn spawn(root_dir: PathBuf, extra_pages: BTreeMap<String, String>) -> Self {
        let mut files: BTreeMap<String, (Vec<u8>, &'static str)> = BTreeMap::new();
        for (k, v) in extra_pages {
            files.insert(k, (v.into_bytes(), "text/html; charset=utf-8"));
        }
        fn load_dir(base: &Path, cur: &Path, out: &mut BTreeMap<String, (Vec<u8>, &'static str)>) {
            let Ok(entries) = fs::read_dir(cur) else {
                return;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    load_dir(base, &p, out);
                } else if p.is_file()
                    && let Ok(rel) = p.strip_prefix(base)
                    && let Ok(bytes) = fs::read(&p)
                {
                    let rel_str = format!("/{}", rel.to_string_lossy().replace('\\', "/"));
                    let ct = if rel_str.ends_with(".html") {
                        "text/html; charset=utf-8"
                    } else if rel_str.ends_with(".mjs") || rel_str.ends_with(".js") {
                        "text/javascript; charset=utf-8"
                    } else if rel_str.ends_with(".json") {
                        "application/json; charset=utf-8"
                    } else if rel_str.ends_with(".css") {
                        "text/css; charset=utf-8"
                    } else if rel_str.ends_with(".wasm") {
                        "application/wasm"
                    } else {
                        "application/octet-stream"
                    };
                    out.insert(rel_str, (bytes, ct));
                }
            }
        }
        load_dir(&root_dir, &root_dir, &mut files);
        let files = Arc::new(files);

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).expect("set nonblocking");
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&shutdown);
        let handle = thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let files = Arc::clone(&files);
                        let stop_conn = Arc::clone(&stop);
                        thread::spawn(move || {
                            let _ = stream.set_nodelay(true);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                            let mut buf = Vec::with_capacity(4096);
                            let mut tmp = [0u8; 4096];
                            while !stop_conn.load(Ordering::Relaxed) {
                                // Read until end of HTTP headers (\r\n\r\n).
                                let header_end = loop {
                                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                                    {
                                        break Some(pos + 4);
                                    }
                                    match stream.read(&mut tmp) {
                                        Ok(0) => break None,
                                        Ok(n) => {
                                            buf.extend_from_slice(&tmp[..n]);
                                            if buf.len() > 65_536 {
                                                break None;
                                            }
                                        }
                                        Err(_) => break None,
                                    }
                                };
                                let Some(hdr_end) = header_end else {
                                    break;
                                };
                                let req = String::from_utf8_lossy(&buf[..hdr_end]).into_owned();
                                buf.drain(..hdr_end);
                                let raw_path = req
                                    .lines()
                                    .next()
                                    .and_then(|l| l.split_whitespace().nth(1))
                                    .unwrap_or("/")
                                    .split('?')
                                    .next()
                                    .unwrap_or("/");
                                let lookup = if raw_path == "/" {
                                    "/index.html"
                                } else {
                                    raw_path
                                };
                                let close_conn = req
                                    .lines()
                                    .any(|l| l.eq_ignore_ascii_case("connection: close"));
                                let conn_hdr = if close_conn { "close" } else { "keep-alive" };
                                if let Some((bytes, ct)) = files.get(lookup) {
                                    let hdr = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n",
                                        bytes.len()
                                    );
                                    if stream.write_all(hdr.as_bytes()).is_err()
                                        || stream.write_all(bytes).is_err()
                                    {
                                        break;
                                    }
                                } else {
                                    let hdr = format!(
                                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: {conn_hdr}\r\n\r\n"
                                    );
                                    if stream.write_all(hdr.as_bytes()).is_err() {
                                        break;
                                    }
                                }
                                if close_conn {
                                    break;
                                }
                            }
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url: format!("http://127.0.0.1:{port}"),
            shutdown,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }
}

impl Drop for StaticFileServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn generate_sparse_isolated_program(actors: usize) -> (String, String) {
    let mut src = format!("app \"Actor Sweep Sparse {actors}\" {{\n  layout workspace;\n");
    let mut data_pol = serde_json::Map::new();
    let mut caps_pol = serde_json::Map::new();
    let mut actors_pol = serde_json::Map::new();

    for i in 0..actors {
        src.push_str(&format!("  data s{i} {{ v: number = 0; }}\n"));
        src.push_str(&format!("  capability set_{i} writes s{i}.v;\n"));
        data_pol.insert(format!("s{i}"), json!({ "fields": { "v": "number" } }));
        caps_pol.insert(
            format!("set_{i}"),
            json!({ "store": format!("s{i}"), "field": "v" }),
        );
    }
    for i in 0..actors {
        let next = (i + 1) % actors;
        src.push_str(&format!(
            "  actor a{i} {{\n    reads s{next};\n    uses set_{i};\n    state clicks: number = 0;\n    action bump() {{ set clicks = clicks + 1; invoke set_{i}(s{next}.v + 1); }}\n    view {{ <div class=\"actor-a{i}\"><span class=\"val\">{{s{next}.v}}</span><button id=\"btn_{i}\" on:click={{bump()}}>+</button></div> }}\n  }}\n"
        ));
        actors_pol.insert(
            format!("a{i}"),
            json!({ "reads": [format!("s{next}")], "uses": [format!("set_{i}")] }),
        );
    }
    src.push_str("}\n");

    let policy = json!({
        "schema_version": 3,
        "data": data_pol,
        "capabilities": caps_pol,
        "records": {},
        "providers": {},
        "operations": {},
        "actors": actors_pol,
    });
    (src, serde_json::to_string_pretty(&policy).unwrap())
}

fn compile_and_write_bundle(
    src: &str,
    policy_json: &str,
    opts: WasmEmitOptions,
    out_dir: &Path,
) -> WasmBundle {
    let policy = WodgetPolicy::from_json(policy_json).expect("parse policy");
    let mut bundle = compile_wasm(src, &policy, Profile::Uix1, &opts).expect("compile_wasm");
    attach_validated_wasm_runtimes(&mut bundle);
    bundle.write_to(out_dir).expect("write wasm bundle");
    bundle
}

const WEAKREF_TRACKER_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>WASM Lifecycle Retention Harness</title></head>
<body>
<div id="app"></div>
<script>
(() => {
  const instRefs = [];
  const memRefs = [];
  const origInstantiate = WebAssembly.instantiate.bind(WebAssembly);
  window.__origInstantiate = origInstantiate;
  window.__wasmTrackedInstantiations = 0;
  WebAssembly.instantiate = async function(modOrBytes, imports) {
    const res = await origInstantiate(modOrBytes, imports);
    const inst = (res && res.instance) ? res.instance : res;
    if (inst instanceof WebAssembly.Instance) {
      window.__wasmTrackedInstantiations += 1;
      instRefs.push(new WeakRef(inst));
      if (inst.exports && inst.exports.memory instanceof WebAssembly.Memory) {
        memRefs.push(new WeakRef(inst.exports.memory));
      }
    }
    return res;
  };
  window.__countLiveWasm = () => {
    let liveInstances = 0;
    let liveMemories = 0;
    for (let i = 0; i < instRefs.length; i++) {
      if (instRefs[i].deref() !== undefined) liveInstances += 1;
    }
    for (let i = 0; i < memRefs.length; i++) {
      if (memRefs[i].deref() !== undefined) liveMemories += 1;
    }
    return {
      totalTrackedInstances: instRefs.length,
      totalTrackedMemories: memRefs.length,
      liveInstances,
      liveMemories,
    };
  };
  window.__resetWasmTracker = () => {
    instRefs.length = 0;
    memRefs.length = 0;
    window.__wasmTrackedInstantiations = 0;
  };
  window.__retainedHandles = [];
})();
</script>
<script type="module">
import('./dom-shell.mjs').then((shell) => {
  window.__wodgetShell = shell;
  window.__wodgetReady = true;
}).catch((err) => {
  window.__wodgetLoadErr = String(err && err.stack || err);
});
</script>
</body>
</html>"#;

fn wait_for_shell_ready(cdp: &mut CdpClient) -> Result<(), Box<dyn std::error::Error>> {
    let ok = cdp.eval_promise(
        r#"(async () => {
          const dl = performance.now() + 15000;
          while (!window.__wodgetReady) {
            if (window.__wodgetLoadErr) throw new Error(window.__wodgetLoadErr);
            if (performance.now() > dl) throw new Error('timed out waiting for dom-shell.mjs');
            await new Promise((r) => setTimeout(r, 10));
          }
          return true;
        })()"#,
    )?;
    assert_eq!(ok, json!(true));
    Ok(())
}

/// Group A: 100-cycle retained-handle 64-actor isolated remount regression with
/// forced CDP garbage collection and WeakRef observation in separate eval tasks.
#[test]
#[ignore = "requires real Chromium and release WASM runtimes"]
fn real_chromium_retained_handle_64_actor_remount_forced_gc() {
    let work_dir = unique_temp_dir("group-a-64a-forced-gc");
    let (src, policy) = generate_sparse_isolated_program(64);
    let _bundle = compile_and_write_bundle(
        &src,
        &policy,
        WasmEmitOptions {
            per_actor_isolation: true,
            value_profile: Some(ValueProfile::Bounded),
            ..WasmEmitOptions::default()
        },
        &work_dir,
    );

    let mut pages = BTreeMap::new();
    pages.insert("/harness.html".to_owned(), WEAKREF_TRACKER_HTML.to_owned());
    let server = StaticFileServer::spawn(work_dir.clone(), pages);
    let mut session = BrowserSession::launch("group-a-forced-gc").expect("launch chromium");
    session
        .cdp
        .navigate_and_wait(&server.url("/harness.html"))
        .expect("navigate");
    wait_for_shell_ready(&mut session.cdp).expect("shell ready");

    const CYCLES: usize = 100;
    let mut samples: Vec<(usize, u64, u64)> = Vec::new();
    for cycle in 1..=CYCLES {
        let mount_res = session
            .cdp
            .eval_promise(
                r#"(async () => {
                  const root = document.getElementById('app');
                  const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
                  const liveStats = h.getStats();
                  window.__retainedHandles.push(h);
                  h.unmount();
                  const disposedStats = h.getStats();
                  return {
                    liveActorCount: liveStats.actorInstanceCount,
                    liveActorMem: liveStats.actorMemoryBytes,
                    liveBrokerMem: liveStats.brokerMemoryBytes,
                    disposed: disposedStats.disposed,
                    brokerDisposed: disposedStats.brokerDisposed,
                    disposedActorMem: disposedStats.actorMemoryBytes,
                    disposedBrokerMem: disposedStats.brokerMemoryBytes,
                  };
                })()"#,
            )
            .unwrap_or_else(|e| panic!("cycle {cycle}/{CYCLES} failed: {e}"));

        assert_eq!(mount_res["liveActorCount"], json!(64), "cycle {cycle}");
        assert!(
            mount_res["liveActorMem"].as_u64().unwrap_or(0) > 0,
            "cycle {cycle} live actor memory"
        );
        assert!(
            mount_res["liveBrokerMem"].as_u64().unwrap_or(0) > 0,
            "cycle {cycle} live broker memory"
        );
        assert_eq!(mount_res["disposed"], json!(true), "cycle {cycle}");
        assert_eq!(mount_res["brokerDisposed"], json!(true), "cycle {cycle}");
        assert_eq!(mount_res["disposedActorMem"], json!(0), "cycle {cycle}");
        assert_eq!(mount_res["disposedBrokerMem"], json!(0), "cycle {cycle}");

        // Request GC via CDP and check/propagate any GC error.
        session.cdp.collect_garbage().unwrap_or_else(|e| {
            panic!("CDP HeapProfiler.collectGarbage failed at cycle {cycle}: {e}")
        });

        if cycle % 10 == 0 || cycle == 1 {
            // Observe WeakRef counts in a separate evaluation task.
            let counts = session
                .cdp
                .eval_json("window.__countLiveWasm()")
                .expect("count live wasm");
            let live_inst = counts["liveInstances"].as_u64().unwrap();
            let live_mem = counts["liveMemories"].as_u64().unwrap();
            samples.push((cycle, live_inst, live_mem));
            // Bound any transient non-accumulating WeakRef residue across cycles.
            assert!(
                live_inst <= 65 && live_mem <= 65,
                "monotonic accumulation detected at cycle {cycle}: {counts}"
            );
        }
    }

    // Final quiescence + two GC passes, then observe in a separate eval task.
    session
        .cdp
        .eval_promise("new Promise((r) => setTimeout(r, 50))")
        .expect("quiescence");
    session.cdp.collect_garbage().expect("final GC #1");
    session.cdp.collect_garbage().expect("final GC #2");

    let final_counts = session
        .cdp
        .eval_json("window.__countLiveWasm()")
        .expect("final live wasm count");
    assert_eq!(
        final_counts["totalTrackedInstances"],
        json!((CYCLES * 65) as u64),
        "expected 65 tracked instances per cycle: {final_counts}"
    );
    assert_eq!(
        final_counts["liveInstances"],
        json!(0),
        "disposed retained handles must retain 0 WASM instances after GC: {final_counts}"
    );
    assert_eq!(
        final_counts["liveMemories"],
        json!(0),
        "disposed retained handles must retain 0 WASM memories after GC: {final_counts}"
    );

    // Verify all 100 disposed handles remain reachable, safe to inspect, and cannot reactivate.
    let handle_check = session
        .cdp
        .eval_json(
            r#"(() => {
              const hs = window.__retainedHandles;
              let allOk = hs.length === 100;
              for (let i = 0; i < hs.length; i++) {
                const st = hs[i].getStats();
                if (!st.disposed || !st.brokerDisposed || st.actorMemoryBytes !== 0 || st.brokerMemoryBytes !== 0 || st.actorInstanceCount !== 64) {
                  allOk = false;
                  break;
                }
                hs[i].unmount();
                const a = hs[i].testAmbientAttack();
                if (!a || !a.denied || a.brokerUs !== 0) {
                  allOk = false;
                  break;
                }
              }
              return { count: hs.length, allOk };
            })()"#,
        )
        .expect("verify retained handles");
    assert_eq!(handle_check["count"], json!(100));
    assert_eq!(handle_check["allOk"], json!(true));

    // Verify root remains reusable after 100 remounts.
    let reuse = session
        .cdp
        .eval_promise(
            r#"(async () => {
              const root = document.getElementById('app');
              const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
              document.querySelector('.actor-a0 button').click();
              const val = document.querySelector('.actor-a63 .val')?.textContent || '';
              h.unmount();
              return { val, actors: h.getStats().actorInstanceCount };
            })()"#,
        )
        .expect("reuse root");
    assert_eq!(reuse["val"], json!("1"));
    assert_eq!(reuse["actors"], json!(64));
    assert!(
        session.cdp.console_errors.is_empty(),
        "unexpected console errors: {:?}",
        session.cdp.console_errors
    );
    println!(
        "GROUP_A_FORCED_GC_PASS: cycles={CYCLES} tracked={} final_live_inst=0 final_live_mem=0 samples={samples:?}",
        final_counts["totalTrackedInstances"]
    );
    let _ = fs::remove_dir_all(&work_dir);
}

/// Group B: 100-cycle retained-handle 64-actor isolated remount WITHOUT forced
/// GC between mounts. Records memory/live trends and asserts zero live WASM
/// instances/memories after quiescence + final diagnostic collection.
#[test]
#[ignore = "requires real Chromium and release WASM runtimes"]
fn real_chromium_retained_handle_64_actor_remount_natural_gc() {
    let work_dir = unique_temp_dir("group-b-64a-natural-gc");
    let (src, policy) = generate_sparse_isolated_program(64);
    let _bundle = compile_and_write_bundle(
        &src,
        &policy,
        WasmEmitOptions {
            per_actor_isolation: true,
            value_profile: Some(ValueProfile::Bounded),
            ..WasmEmitOptions::default()
        },
        &work_dir,
    );

    let mut pages = BTreeMap::new();
    pages.insert("/harness.html".to_owned(), WEAKREF_TRACKER_HTML.to_owned());
    let server = StaticFileServer::spawn(work_dir.clone(), pages);
    let mut session = BrowserSession::launch("group-b-natural-gc").expect("launch chromium");
    session
        .cdp
        .navigate_and_wait(&server.url("/harness.html"))
        .expect("navigate");
    wait_for_shell_ready(&mut session.cdp).expect("shell ready");

    const CYCLES: usize = 100;
    let mut failures: Vec<(usize, String)> = Vec::new();
    let mut trend: Vec<(usize, u64, u64, u64)> = Vec::new();
    let mut completed = 0usize;

    for cycle in 1..=CYCLES {
        let res = session.cdp.eval_promise(
            r#"(async () => {
              const root = document.getElementById('app');
              const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
              window.__retainedHandles.push(h);
              h.unmount();
              return { ok: true, retained: window.__retainedHandles.length };
            })()"#,
        );
        match res {
            Ok(_) => completed += 1,
            Err(e) => {
                failures.push((cycle, e.to_string()));
                break;
            }
        }
        if cycle % 10 == 0 || cycle == 1 {
            // Separate eval task to observe natural GC trend (NO forced GC between mounts!).
            let obs = session
                .cdp
                .eval_json(
                    "(() => { const c = window.__countLiveWasm(); return { liveInstances: c.liveInstances, liveMemories: c.liveMemories, heap: (performance && performance.memory) ? performance.memory.usedJSHeapSize : 0 }; })()",
                )
                .expect("observe natural trend");
            trend.push((
                cycle,
                obs["liveInstances"].as_u64().unwrap_or(0),
                obs["liveMemories"].as_u64().unwrap_or(0),
                obs["heap"].as_u64().unwrap_or(0),
            ));
        }
    }

    // Quiescence + diagnostic collection ONLY after the unforced 100-cycle loop.
    session
        .cdp
        .eval_promise("new Promise((r) => setTimeout(r, 100))")
        .expect("quiescence");
    session.cdp.collect_garbage().expect("diagnostic GC #1");
    session.cdp.collect_garbage().expect("diagnostic GC #2");

    let final_counts = session
        .cdp
        .eval_json("window.__countLiveWasm()")
        .expect("final natural gc count");

    println!(
        "GROUP_B_NATURAL_GC_SUMMARY: completed={completed}/{CYCLES} failures={failures:?} final_counts={final_counts} trend={trend:?}"
    );
    assert_eq!(
        final_counts["liveInstances"],
        json!(0),
        "after quiescence + diagnostic GC, 0 WASM instances should remain live: {final_counts}"
    );
    assert_eq!(
        final_counts["liveMemories"],
        json!(0),
        "after quiescence + diagnostic GC, 0 WASM memories should remain live: {final_counts}"
    );
    assert!(
        failures.is_empty() && completed == CYCLES,
        "natural GC 100-cycle remount encountered failures: completed={completed}/{CYCLES} failures={failures:?}"
    );
    let _ = fs::remove_dir_all(&work_dir);
}

const STANDARD_LIFECYCLE_APP: &str = r#"
app "Lifecycle Standard App" {
  layout workspace;

  record Empty {}
  record PingReq { seq: number; }
  record PingRes { echo: number; }
  record TimerInput { milliseconds: number; token: text; }

  data shared {
    count: number = 0;
  }

  capability set_count writes shared.count;
  capability ping query(PingReq) -> PingRes;
  capability once view(TimerInput) -> Empty host timer_once;

  actor alpha {
    reads shared;
    uses set_count, ping, once;
    state ticks: number = 0;
    state timer_tok: text = "t0";
    resource res: PingRes = ping(PingReq { seq: ticks });

    action bump() {
      set ticks = ticks + 1;
      invoke set_count(shared.count + 1);
    }

    action delayed_tick() {
      set timer_tok = "t1";
    }

    action on_timer(_ev: Empty) {
      set ticks = ticks + 10;
    }

    view {
      <div class="alpha-box">
        <span class="alpha-ticks">{ticks}</span>
        <span class="alpha-shared">{shared.count}</span>
        <span class="alpha-echo">{#if has_value(res.data)}{value_or(res.data, PingRes { echo: 0 }).echo}{:else}loading{/if}</span>
        <button class="btn-bump" on:click={bump()}>Bump</button>
        <button class="btn-delay" on:click={delayed_tick()}>Delay</button>
        {#if timer_tok != "t0"}
          <host capability="once" value={TimerInput { milliseconds: 40, token: timer_tok }} on:event={on_timer(event)}></host>
        {/if}
      </div>
    }
  }

  actor beta {
    reads shared;
    view {
      <div class="beta-box">
        <span class="beta-shared">{shared.count}</span>
      </div>
    }
  }
}
"#;

const STANDARD_LIFECYCLE_POLICY: &str = r#"{
  "schema_version": 3,
  "data": { "shared": { "fields": { "count": "number" } } },
  "capabilities": { "set_count": { "store": "shared", "field": "count" } },
  "records": {
    "Empty": {},
    "PingReq": { "seq": "number" },
    "PingRes": { "echo": "number" },
    "TimerInput": { "milliseconds": "number", "token": "text" }
  },
  "providers": {
    "p_ping": { "transport": "json", "path": "/api/ping" },
    "once": { "transport": "host", "adapter": "timer_once" }
  },
  "operations": {
    "ping": {
      "kind": "query",
      "input": { "record": "PingReq" },
      "output": { "record": "PingRes" },
      "binding": "p_ping"
    },
    "once": {
      "kind": "view",
      "input": { "record": "TimerInput" },
      "output": { "record": "Empty" },
      "binding": "once"
    }
  },
  "actors": {
    "alpha": { "reads": ["shared"], "uses": ["set_count", "ping", "once"] },
    "beta": { "reads": ["shared"], "uses": [] }
  }
}"#;

/// Group C: Comprehensive standard lifecycle regression covering:
/// - normal mount/unmount & repeated/reentrant unmount
/// - detached disposed-handle `getStats()` & safe post-disposal test probes
/// - multiple independent roots
/// - identity-sensitive `globalThis.__WODGET_WASM__` cleanup (older vs newer)
/// - standalone auto-boot (`data-wodget-autostart="true"`, `disableAmbientFetch`)
/// - partial instantiation failure cleanup (actor & concurrent broker)
/// - pending fetch/timers during disposal & late async completion
/// - strict SSR hydration & rollback cleanup
/// - shared-mode (`per_actor_isolation: false`) compatibility
#[test]
#[ignore = "requires real Chromium and release WASM runtimes"]
fn real_chromium_standard_lifecycle_and_autoboot_and_hydration() {
    let iso_dir = unique_temp_dir("group-c-iso");
    let _iso_bundle = compile_and_write_bundle(
        STANDARD_LIFECYCLE_APP,
        STANDARD_LIFECYCLE_POLICY,
        WasmEmitOptions {
            per_actor_isolation: true,
            value_profile: Some(ValueProfile::Bounded),
            ..WasmEmitOptions::default()
        },
        &iso_dir,
    );

    let shared_dir = unique_temp_dir("group-c-shared");
    let _shared_bundle = compile_and_write_bundle(
        STANDARD_LIFECYCLE_APP,
        STANDARD_LIFECYCLE_POLICY,
        WasmEmitOptions {
            per_actor_isolation: false,
            value_profile: Some(ValueProfile::Bounded),
            ..WasmEmitOptions::default()
        },
        &shared_dir,
    );

    let multi_root_html = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Group C Lifecycle</title></head>
<body>
<div id="root-a"></div>
<div id="root-b"></div>
<script>
(() => {
  const instRefs = [];
  const memRefs = [];
  const trackedInstances = new WeakSet();
  const origInstantiate = WebAssembly.instantiate.bind(WebAssembly);
  window.__origInstantiate = origInstantiate;
  window.__instInterceptor = null;
  function trackInstantiationResult(res) {
    const inst = (res && res.instance instanceof WebAssembly.Instance)
      ? res.instance
      : (res instanceof WebAssembly.Instance ? res : null);
    if (inst && !trackedInstances.has(inst)) {
      trackedInstances.add(inst);
      instRefs.push(new WeakRef(inst));
      if (inst.exports && inst.exports.memory instanceof WebAssembly.Memory) {
        memRefs.push(new WeakRef(inst.exports.memory));
      }
    }
    return res;
  }
  WebAssembly.instantiate = async function(mod, imports) {
    const res = typeof window.__instInterceptor === 'function'
      ? await window.__instInterceptor(mod, imports, origInstantiate)
      : await origInstantiate(mod, imports);
    return trackInstantiationResult(res);
  };
  window.__countLiveWasm = () => {
    let liveInstances = 0, liveMemories = 0;
    for (const r of instRefs) if (r.deref() !== undefined) liveInstances += 1;
    for (const r of memRefs) if (r.deref() !== undefined) liveMemories += 1;
    return { liveInstances, liveMemories, total: instRefs.length, totalMemories: memRefs.length };
  };
  window.__resetWasmTracker = () => { instRefs.length = 0; memRefs.length = 0; };
  window.__retained = [];
})();
</script>
<script type="module">
import('./dom-shell.mjs').then((shell) => {
  window.__wodgetShell = shell;
  window.__wodgetReady = true;
}).catch((err) => { window.__wodgetLoadErr = String(err && err.stack || err); });
</script>
</body>
</html>"#;

    let autoboot_html = r#"<!doctype html>
<html data-wodget-autostart="true" data-wodget-manifest="./manifest.json">
<head><meta charset="utf-8"><title>Autoboot Lifecycle</title></head>
<body>
<div id="app"></div>
<script>
(() => {
  const instRefs = [];
  const memRefs = [];
  const origInstantiate = WebAssembly.instantiate.bind(WebAssembly);
  WebAssembly.instantiate = async function(mod, imports) {
    const res = await origInstantiate(mod, imports);
    const inst = (res && res.instance) ? res.instance : res;
    if (inst instanceof WebAssembly.Instance) {
      instRefs.push(new WeakRef(inst));
      if (inst.exports && inst.exports.memory instanceof WebAssembly.Memory) {
        memRefs.push(new WeakRef(inst.exports.memory));
      }
    }
    return res;
  };
  window.__countLiveWasm = () => {
    let liveInstances = 0, liveMemories = 0;
    for (const r of instRefs) if (r.deref() !== undefined) liveInstances += 1;
    for (const r of memRefs) if (r.deref() !== undefined) liveMemories += 1;
    return { liveInstances, liveMemories, total: instRefs.length };
  };
  const origFetch = globalThis.fetch.bind(globalThis);
  globalThis.fetch = async (url, init) => {
    const u = String(url);
    if (u.includes('/api/ping')) {
      return new Response(JSON.stringify({ echo: 42 }), {
        status: 200, headers: { 'content-type': 'application/json' },
      });
    }
    return origFetch(url, init);
  };
})();
</script>
<script type="module" src="./dom-shell.mjs"></script>
</body>
</html>"#;

    let mut iso_pages = BTreeMap::new();
    iso_pages.insert("/lifecycle.html".to_owned(), multi_root_html.to_owned());
    iso_pages.insert("/autoboot.html".to_owned(), autoboot_html.to_owned());
    let iso_server = StaticFileServer::spawn(iso_dir.clone(), iso_pages);

    let mut shared_pages = BTreeMap::new();
    shared_pages.insert("/lifecycle.html".to_owned(), multi_root_html.to_owned());
    let shared_server = StaticFileServer::spawn(shared_dir.clone(), shared_pages);

    let mut session = BrowserSession::launch("group-c-standard").expect("launch chromium");

    // --- Part 1: Isolated mode multi-root, repeated unmount, detached stats, identity-sensitive global,
    //             pending fetch + timer + late async resolution, partial init failure ---
    session
        .cdp
        .navigate_and_wait(&iso_server.url("/lifecycle.html"))
        .expect("navigate iso");
    wait_for_shell_ready(&mut session.cdp).expect("shell ready");

    let c1 = session
        .cdp
        .eval_promise(
            r#"(async () => {
              // Track host-view setTimeout/clearTimeout registrations deterministically (timer_once
              // uses a host-view setTimeout rather than the runtime's ordinary activeTimers map).
              const origSetTimeout = window.setTimeout.bind(window);
              const origClearTimeout = window.clearTimeout.bind(window);
              const trackedTimers = new Map();
              let hostTimerIdsForA = [];
              let hostTimerFiredForA = 0;
              let hostTimerCancelledForA = 0;
              let capturingTimersForA = false;
              let timerARegisteredResolve = null;
              const timerARegisteredPromise = new Promise((r) => { timerARegisteredResolve = r; });
              window.setTimeout = (fn, ms, ...rest) => {
                if (capturingTimersForA && ms >= 35 && ms <= 60) {
                  let wrappedId = null;
                  const wrapped = (...cbArgs) => {
                    hostTimerFiredForA += 1;
                    trackedTimers.delete(wrappedId);
                    return fn(...cbArgs);
                  };
                  wrappedId = origSetTimeout(wrapped, ms, ...rest);
                  hostTimerIdsForA.push(wrappedId);
                  trackedTimers.set(wrappedId, { pending: true });
                  if (timerARegisteredResolve) {
                    const r = timerARegisteredResolve;
                    timerARegisteredResolve = null;
                    r();
                  }
                  return wrappedId;
                }
                return origSetTimeout(fn, ms, ...rest);
              };
              window.clearTimeout = (id) => {
                if (trackedTimers.has(id)) {
                  hostTimerCancelledForA += 1;
                  trackedTimers.delete(id);
                }
                return origClearTimeout(id);
              };

              let fetchAStartedResolve = null;
              const fetchAStartedPromise = new Promise((r) => { fetchAStartedResolve = r; });
              let fetchAStarted = false;
              let fetchAResolved = false;
              let lateFetchResolverA = null;
              let fetchBCompletedResolve = null;
              const fetchBCompletedPromise = new Promise((r) => { fetchBCompletedResolve = r; });
              let pingHitsA = 0;
              let pingHitsB = 0;

              // Delayed transport for App A: intentionally ignores AbortSignal so we can deliver
              // a genuinely late response AFTER App A is unmounted and App B has replaced it.
              const transportA = {
                fetch: async (url, init) => {
                  const u = String(url);
                  if (u.includes('/api/ping')) {
                    pingHitsA += 1;
                    fetchAStarted = true;
                    if (fetchAStartedResolve) {
                      const r = fetchAStartedResolve;
                      fetchAStartedResolve = null;
                      r();
                    }
                    return await new Promise((resolve) => {
                      lateFetchResolverA = () => {
                        fetchAResolved = true;
                        resolve(new Response(JSON.stringify({ echo: 999 }), {
                          status: 200, headers: { 'content-type': 'application/json' },
                        }));
                      };
                    });
                  }
                  return fetch(url, init);
                },
              };
              const makeFastTransport = (echoVal, onDone = null) => ({
                fetch: async (url, init) => {
                  const u = String(url);
                  if (u.includes('/api/ping')) {
                    pingHitsB += 1;
                    const resp = new Response(JSON.stringify({ echo: echoVal }), {
                      status: 200, headers: { 'content-type': 'application/json' },
                    });
                    if (onDone) onDone();
                    return resp;
                  }
                  return fetch(url, init);
                },
              });

              const rootA = document.getElementById('root-a');
              const rootB = document.getElementById('root-b');

              // 1. Mount App A into #root-a (with delayed fetch + host timer_once) and independent App R into #root-b.
              capturingTimersForA = true;
              const hA = await window.__wodgetShell.mount(rootA, { config: './manifest.json', transport: transportA });
              capturingTimersForA = false;
              const hIndep = await window.__wodgetShell.mount(rootB, { config: './manifest.json', transport: makeFastTransport(77) });

              // Simulate older handle registered on globalThis.__WODGET_WASM__, then replaced by newer handle.
              globalThis.__WODGET_WASM__ = hA;
              globalThis.__WODGET_WASM__ = hIndep;

              // 2-3. Trigger bump + timer_once update on App A and deterministically await preconditions.
              capturingTimersForA = true;
              rootA.querySelector('.btn-bump').click();
              rootA.querySelector('.btn-delay').click();
              capturingTimersForA = false;
              await Promise.all([fetchAStartedPromise, timerARegisteredPromise]);
              const liveA = hA.getStats();
              const precondA = {
                fetchStarted: fetchAStarted,
                fetchOutstanding: !fetchAResolved && typeof lateFetchResolverA === 'function',
                inFlightRequests: liveA.inFlightRequests,
                liveBrokerCalls: liveA.liveBrokerCalls,
                timerRegisteredCount: hostTimerIdsForA.length,
                timerPendingCount: trackedTimers.size,
                timerNotYetFired: hostTimerFiredForA === 0,
                actorReady: liveA.ready,
                actionsTotal: liveA.actionsTotal,
              };

              // 4-6. Unmount App A while fetch and timer are still outstanding; retain disposed handle.
              hA.unmount();
              hA.unmount();
              const globalStillIndep = globalThis.__WODGET_WASM__ === hIndep;
              const dispAImmediate = hA.getStats();

              // 7-8. Immediately mount replacement App B into the SAME #root-a!
              const hReplacementB = await window.__wodgetShell.mount(rootA, {
                config: './manifest.json',
                transport: makeFastTransport(42, () => {
                  if (fetchBCompletedResolve) {
                    const r = fetchBCompletedResolve;
                    fetchBCompletedResolve = null;
                    r();
                  }
                }),
              });
              await fetchBCompletedPromise;
              // Wait until App B renders echo === "42".
              const bReadyDl = performance.now() + 5000;
              while (rootA.querySelector('.alpha-echo')?.textContent !== '42') {
                if (performance.now() > bReadyDl) throw new Error('replacement App B did not settle initial fetch');
                await new Promise((r) => origSetTimeout(r, 5));
              }
              const bBeforeStats = hReplacementB.getStats();
              const bBeforeDom = {
                ticks: rootA.querySelector('.alpha-ticks')?.textContent,
                shared: rootA.querySelector('.alpha-shared')?.textContent,
                echo: rootA.querySelector('.alpha-echo')?.textContent,
                betaShared: rootA.querySelector('.beta-shared')?.textContent,
              };

              // 9-10. Deliver App A's delayed response AFTER App B mounted AND let A's original 40ms timer deadline pass!
              lateFetchResolverA();
              await new Promise((r) => origSetTimeout(r, 75));

              // 11. Observe App B & App A after late completions.
              const bAfterStats = hReplacementB.getStats();
              const bAfterDom = {
                ticks: rootA.querySelector('.alpha-ticks')?.textContent,
                shared: rootA.querySelector('.alpha-shared')?.textContent,
                echo: rootA.querySelector('.alpha-echo')?.textContent,
                betaShared: rootA.querySelector('.beta-shared')?.textContent,
              };
              const dispA1 = hA.getStats();
              // Mutate returned stats arrays to confirm detached defensive copying.
              dispA1.telemetry[0] = 777777;
              dispA1.lastErrors.push({ code: 'mutated', message: 'should not persist' });
              const dispA2 = hA.getStats();

              // Verify post-disposal probe methods return denied with 0 broker steps.
              const probeUnauth = hA.testUnauthorizedFetch('/admin/secret');
              const probeCross = hA.testCrossActorCall(2, 'ping');
              const probeReplay = hA.testReplayAttack();
              const probeAmbient = hA.testAmbientAttack();
              const dispA3 = hA.getStats();

              // 12. Confirm App B remains interactive and functional, and independent #root-b is undisturbed.
              rootA.querySelector('.btn-bump').click();
              const bInteractiveBeta = rootA.querySelector('.beta-shared')?.textContent;
              const bInteractiveActions = hReplacementB.getStats().actionsTotal;
              rootB.querySelector('.btn-bump').click();
              const rootBBetaText = rootB.querySelector('.beta-shared')?.textContent;

              // 13. Retain all disposed handles, unmount B and #root-b -> clearing globalThis.__WODGET_WASM__.
              window.__retained.push(hA, hReplacementB, hIndep);
              hReplacementB.unmount();
              hIndep.unmount();
              const globalAfterIndepUnmount = globalThis.__WODGET_WASM__;
              window.setTimeout = origSetTimeout;
              window.clearTimeout = origClearTimeout;

              return {
                precondA,
                hostTimerCancelledForA,
                hostTimerFiredForA,
                fetchAResolved,
                globalStillIndep,
                globalAfterIndepUnmount,
                bBeforeDom,
                bAfterDom,
                bStatsUnchangedByLateCompletions: Boolean(
                  bAfterStats.actionsTotal === bBeforeStats.actionsTotal
                  && bAfterStats.rendersTotal === bBeforeStats.rendersTotal
                  && bAfterStats.stateCommitsTotal === bBeforeStats.stateCommitsTotal
                  && bAfterStats.domCommitCount === bBeforeStats.domCommitCount
                  && bAfterStats.brokerSteps === bBeforeStats.brokerSteps
                  && bAfterStats.dispatches === bBeforeStats.dispatches
                ),
                bInteractiveBeta,
                bInteractiveAdvanced: bInteractiveActions > bAfterStats.actionsTotal,
                dispAUnchangedByLateFetch: dispA1.brokerSteps === dispAImmediate.brokerSteps && dispA1.actionsTotal === dispAImmediate.actionsTotal,
                dispA1Disposed: dispA1.disposed,
                dispA1BrokerDisposed: dispA1.brokerDisposed,
                dispA1ActorMem: dispA1.actorMemoryBytes,
                dispA1BrokerMem: dispA1.brokerMemoryBytes,
                dispA1Actions: dispA1.actionsTotal,
                dispA2TelemetryUnmutated: dispA2.telemetry[0] !== 777777,
                dispA2ErrorsUnmutated: dispA2.lastErrors.length === dispA1.lastErrors.length - 1,
                stepsUnchangedAfterProbes: dispA3.brokerSteps === dispA1.brokerSteps,
                probesDenied: Boolean(
                  probeUnauth.denied && probeUnauth.brokerUs === 0
                  && probeCross.denied && probeCross.brokerUs === 0
                  && probeReplay.denied && probeReplay.brokerUs === 0
                  && probeAmbient.denied && probeAmbient.brokerUs === 0
                ),
                rootBBetaText,
                retainedCount: window.__retained.length,
              };
            })()"#,
        )
        .expect("group C part 1");

    // Explicit Finding 4 precondition assertions before unmount
    assert_eq!(
        c1["precondA"]["fetchStarted"],
        json!(true),
        "delayed fetch must have started: {c1}"
    );
    assert_eq!(
        c1["precondA"]["fetchOutstanding"],
        json!(true),
        "delayed fetch must be outstanding at unmount: {c1}"
    );
    assert!(
        c1["precondA"]["inFlightRequests"].as_u64().unwrap_or(0) >= 1,
        "inFlightRequests precondition must be >= 1: {c1}"
    );
    assert!(
        c1["precondA"]["liveBrokerCalls"].as_u64().unwrap_or(0) >= 1,
        "liveBrokerCalls precondition must be >= 1: {c1}"
    );
    assert!(
        c1["precondA"]["timerRegisteredCount"].as_u64().unwrap_or(0) >= 1,
        "host timer_once setTimeout must be registered before unmount: {c1}"
    );
    assert!(
        c1["precondA"]["timerPendingCount"].as_u64().unwrap_or(0) >= 1,
        "host timer_once setTimeout must still be pending before unmount: {c1}"
    );
    assert_eq!(
        c1["precondA"]["timerNotYetFired"],
        json!(true),
        "timer must not have fired before unmount: {c1}"
    );
    assert_eq!(
        c1["precondA"]["actorReady"],
        json!(true),
        "actor A must be active: {c1}"
    );
    assert!(
        c1["precondA"]["actionsTotal"].as_u64().unwrap_or(0) >= 1,
        "{c1}"
    );

    // Verify timer was cancelled by unmount and delayed fetch was genuinely delivered after B mounted
    assert!(
        c1["hostTimerCancelledForA"].as_u64().unwrap_or(0) >= 1,
        "unmount must cancel pending host timer: {c1}"
    );
    assert_eq!(
        c1["hostTimerFiredForA"],
        json!(0),
        "cancelled timer from A must never fire: {c1}"
    );
    assert_eq!(
        c1["fetchAResolved"],
        json!(true),
        "delayed fetch A must actually resolve after B mounted: {c1}"
    );

    // Verify replacement App B was completely unaffected by A's late response and timer deadline
    assert_eq!(
        c1["bBeforeDom"], c1["bAfterDom"],
        "late completions from A must not alter replacement App B DOM: {c1}"
    );
    assert_eq!(
        c1["bAfterDom"]["echo"],
        json!("42"),
        "App B must retain its own response (not A's 999): {c1}"
    );
    assert_eq!(
        c1["bAfterDom"]["ticks"],
        json!("0"),
        "App B ticks must remain 0: {c1}"
    );
    assert_eq!(
        c1["bStatsUnchangedByLateCompletions"],
        json!(true),
        "late completions from A must not increment App B counters: {c1}"
    );
    assert_eq!(
        c1["bInteractiveBeta"],
        json!("1"),
        "App B must remain interactive: {c1}"
    );
    assert_eq!(
        c1["bInteractiveAdvanced"],
        json!(true),
        "App B actions must advance on click: {c1}"
    );
    assert_eq!(
        c1["dispAUnchangedByLateFetch"],
        json!(true),
        "late fetch must not mutate disposed A stats or broker: {c1}"
    );

    assert_eq!(
        c1["globalStillIndep"],
        json!(true),
        "older handle must not clear newer global: {c1}"
    );
    assert_eq!(
        c1["globalAfterIndepUnmount"],
        json!(null),
        "unmounting current global handle must clear it: {c1}"
    );
    assert_eq!(c1["dispA1Disposed"], json!(true), "{c1}");
    assert_eq!(c1["dispA1BrokerDisposed"], json!(true), "{c1}");
    assert_eq!(c1["dispA1ActorMem"], json!(0), "{c1}");
    assert_eq!(c1["dispA1BrokerMem"], json!(0), "{c1}");
    assert!(
        c1["dispA1Actions"].as_u64().unwrap_or(0) >= 1,
        "historical counters preserved: {c1}"
    );
    assert_eq!(
        c1["dispA2TelemetryUnmutated"],
        json!(true),
        "detached telemetry copy: {c1}"
    );
    assert_eq!(
        c1["dispA2ErrorsUnmutated"],
        json!(true),
        "detached lastErrors copy: {c1}"
    );
    assert_eq!(
        c1["stepsUnchangedAfterProbes"],
        json!(true),
        "0 broker steps after dispose: {c1}"
    );
    assert_eq!(
        c1["probesDenied"],
        json!(true),
        "all post-dispose probes denied: {c1}"
    );
    assert_eq!(c1["rootBBetaText"], json!("1"), "rootB undisturbed: {c1}");
    assert!(
        session.cdp.console_errors.is_empty(),
        "late completions must not trigger console errors or unhandled rejections: {:?}",
        session.cdp.console_errors
    );

    session.cdp.collect_garbage().expect("GC C1 #1");
    session.cdp.collect_garbage().expect("GC C1 #2");
    let c1_live = session
        .cdp
        .eval_json("window.__countLiveWasm()")
        .expect("count live C1");
    assert_eq!(
        c1_live["liveInstances"],
        json!(0),
        "C1 live instances: {c1_live}"
    );
    assert_eq!(
        c1_live["liveMemories"],
        json!(0),
        "C1 live memories: {c1_live}"
    );

    // --- Part 2: Standalone auto-boot (`data-wodget-autostart="true"`, `disableAmbientFetch: true`) ---
    session
        .cdp
        .navigate_and_wait(&iso_server.url("/autoboot.html"))
        .expect("navigate autoboot");
    let ab = session
        .cdp
        .eval_promise(
            r#"(async () => {
              const dl = performance.now() + 15000;
              while (document.documentElement.dataset.ready !== 'true' || !globalThis.__WODGET_WASM__) {
                if (performance.now() > dl) throw new Error('autoboot timed out');
                await new Promise((r) => setTimeout(r, 15));
              }
              const h = globalThis.__WODGET_WASM__;
              const beforeStats = h.getStats();
              // Confirm disableAmbientFetch installed a top-level function (no mount closure leak).
              let ambientBlocked = false;
              try { await globalThis.fetch('/should-fail'); } catch (e) {
                ambientBlocked = String(e && e.message || e).includes('WASM_BROKER_DENIED');
              }
              window.__keptAutobootHandle = h;
              h.unmount();
              const globalAfter = globalThis.__WODGET_WASM__;
              return {
                beforeReady: beforeStats.ready,
                beforeActors: beforeStats.actorInstanceCount,
                ambientBlocked,
                globalAfter,
                afterDisposed: h.getStats().disposed,
              };
            })()"#,
        )
        .expect("autoboot eval");
    assert_eq!(ab["beforeReady"], json!(true), "{ab}");
    assert_eq!(ab["beforeActors"], json!(2), "{ab}");
    assert_eq!(ab["ambientBlocked"], json!(true), "{ab}");
    assert_eq!(
        ab["globalAfter"],
        json!(null),
        "autoboot unmount must release __WODGET_WASM__: {ab}"
    );
    assert_eq!(ab["afterDisposed"], json!(true), "{ab}");

    session.cdp.collect_garbage().expect("GC autoboot #1");
    session.cdp.collect_garbage().expect("GC autoboot #2");
    let ab_live = session
        .cdp
        .eval_json("window.__countLiveWasm()")
        .expect("count live autoboot");
    assert_eq!(
        ab_live["liveInstances"],
        json!(0),
        "autoboot must not retain WASM via __WODGET_WASM__ or globalThis.fetch: {ab_live}"
    );
    assert_eq!(
        ab_live["liveMemories"],
        json!(0),
        "autoboot memories: {ab_live}"
    );

    // --- Part 3: Shared-mode compatibility (`per_actor_isolation: false`) ---
    session
        .cdp
        .navigate_and_wait(&shared_server.url("/lifecycle.html"))
        .expect("navigate shared");
    wait_for_shell_ready(&mut session.cdp).expect("shared shell ready");
    let sh = session
        .cdp
        .eval_promise(
            r#"(async () => {
              const transport = {
                fetch: async (url, init) => {
                  if (String(url).includes('/api/ping')) {
                    return new Response(JSON.stringify({ echo: 7 }), {
                      status: 200, headers: { 'content-type': 'application/json' },
                    });
                  }
                  return fetch(url, init);
                },
              };
              const root = document.getElementById('root-a');
              const h1 = await window.__wodgetShell.mount(root, { config: './manifest.json', transport });
              const live = h1.getStats();
              root.querySelector('.btn-bump').click();
              window.__retained.push(h1);
              h1.unmount();
              h1.unmount();
              const disp = h1.getStats();
              const h2 = await window.__wodgetShell.mount(root, { config: './manifest.json', transport });
              const remountOk = h2.getStats().ready && !h2.getStats().perActorIsolation;
              window.__retained.push(h2);
              h2.unmount();
              return {
                perActor: live.perActorIsolation,
                liveMem: live.actorMemoryBytes,
                dispDisposed: disp.disposed,
                dispMem: disp.actorMemoryBytes,
                dispBrokerMem: disp.brokerMemoryBytes,
                remountOk,
              };
            })()"#,
        )
        .expect("shared lifecycle eval");
    assert_eq!(sh["perActor"], json!(false), "{sh}");
    assert!(sh["liveMem"].as_u64().unwrap_or(0) > 0, "{sh}");
    assert_eq!(sh["dispDisposed"], json!(true), "{sh}");
    assert_eq!(sh["dispMem"], json!(0), "{sh}");
    assert_eq!(sh["dispBrokerMem"], json!(0), "{sh}");
    assert_eq!(sh["remountOk"], json!(true), "{sh}");

    session.cdp.collect_garbage().expect("GC shared #1");
    session.cdp.collect_garbage().expect("GC shared #2");
    let sh_live = session
        .cdp
        .eval_json("window.__countLiveWasm()")
        .expect("count live shared");
    assert_eq!(
        sh_live["liveInstances"],
        json!(0),
        "shared mode live instances: {sh_live}"
    );
    assert_eq!(
        sh_live["liveMemories"],
        json!(0),
        "shared mode live memories: {sh_live}"
    );

    // --- Part 4: Strict SSR hydration rejection + rollback cleanup + clean remount ---
    struct PingTransport;
    impl SsrTransport for PingTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            if req.path == "/api/ping" {
                SsrQueryOutcome::OkJson(json!({ "echo": 123 }).to_string())
            } else {
                SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: req.path.clone(),
                }
            }
        }
    }
    struct PingApi(Arc<AtomicUsize>);
    impl HttpApiHandler for PingApi {
        fn handle(&self, method: &str, path: &str, _q: &str, _body: &[u8]) -> Option<ApiResponse> {
            if method == "POST" && path == "/api/ping" {
                self.0.fetch_add(1, Ordering::SeqCst);
                return Some(ApiResponse::json_ok(
                    json!({ "echo": 123 }).to_string().into_bytes(),
                ));
            }
            None
        }
    }
    let ssr_dir = unique_temp_dir("group-c-ssr");
    let _ssr_bundle = compile_and_write_bundle(
        STANDARD_LIFECYCLE_APP,
        STANDARD_LIFECYCLE_POLICY,
        WasmEmitOptions {
            per_actor_isolation: true,
            enable_ssr: true,
            value_profile: Some(ValueProfile::Bounded),
            ..WasmEmitOptions::default()
        },
        &ssr_dir,
    );
    let loaded_ssr = Arc::new(SsrBundle::load_from_dir(&ssr_dir).expect("load ssr bundle"));
    let api_hits = Arc::new(AtomicUsize::new(0));
    let ssr_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ssr listener");
    let ssr_server = spawn_ssr_server(
        Arc::clone(&loaded_ssr),
        ssr_listener,
        SsrHttpServerConfig::from(SsrServerOptions {
            deadline_ms: 2_000,
            transport: Arc::new(PingTransport),
            api_handler: Some(Arc::new(PingApi(Arc::clone(&api_hits)))),
            host_context_factory: None,
            capabilities: None,
        })
        .with_page_options(SsrPageOptions::new().with_autostart(false)),
    )
    .expect("spawn ssr server");

    let ssr_url = format!("{}/", ssr_server.origin());
    session
        .cdp
        .navigate_and_wait(&ssr_url)
        .expect("navigate ssr");
    let ssr_res = session
        .cdp
        .eval_promise(
            r#"(async () => {
              const instRefs = [];
              const memRefs = [];
              const origInst = WebAssembly.instantiate.bind(WebAssembly);
              WebAssembly.instantiate = async function(mod, imports) {
                const res = await origInst(mod, imports);
                const inst = (res && res.instance) ? res.instance : res;
                if (inst instanceof WebAssembly.Instance) {
                  instRefs.push(new WeakRef(inst));
                  if (inst.exports && inst.exports.memory instanceof WebAssembly.Memory) {
                    memRefs.push(new WeakRef(inst.exports.memory));
                  }
                }
                return res;
              };
              window.__countSsrLive = () => {
                let li = 0, lm = 0;
                for (const r of instRefs) if (r.deref() !== undefined) li += 1;
                for (const r of memRefs) if (r.deref() !== undefined) lm += 1;
                return { liveInstances: li, liveMemories: lm, total: instRefs.length };
              };
              const mod = await import('./dom-shell.mjs');
              const root = document.getElementById('app');
              const beforeHtml = root.innerHTML;
              let rejectedErr = null;
              try {
                await mod.mount(root, {
                  config: './manifest.json',
                  confirmReplay: () => false,
                });
              } catch (e) {
                rejectedErr = String(e && e.message || e);
              }
              const domPreserved = root.innerHTML === beforeHtml;
              // Clean subsequent strict hydration must succeed!
              const h = await mod.mount(root, {
                config: './manifest.json',
                confirmReplay: () => true,
              });
              const hydrated = h.getStats().hydrated;
              window.__retainedSsrHandle = h;
              h.unmount();
              return { rejectedErr, domPreserved, hydrated, disposed: h.getStats().disposed };
            })()"#,
        )
        .expect("ssr strict rejection + remount");
    assert!(
        ssr_res["rejectedErr"]
            .as_str()
            .unwrap_or("")
            .contains("not confirmed"),
        "strict rejection error: {ssr_res}"
    );
    assert_eq!(
        ssr_res["domPreserved"],
        json!(true),
        "DOM preserved on rollback: {ssr_res}"
    );
    assert_eq!(
        ssr_res["hydrated"],
        json!(true),
        "clean remount hydrated: {ssr_res}"
    );
    assert_eq!(ssr_res["disposed"], json!(true), "{ssr_res}");
    assert_eq!(
        api_hits.load(Ordering::SeqCst),
        0,
        "no unintended refetch during strict rollback/hydration"
    );

    session.cdp.collect_garbage().expect("GC SSR #1");
    session.cdp.collect_garbage().expect("GC SSR #2");
    let ssr_live = session
        .cdp
        .eval_json("window.__countSsrLive()")
        .expect("count live ssr");
    assert_eq!(
        ssr_live["liveInstances"],
        json!(0),
        "SSR rollback + unmount live instances: {ssr_live}"
    );
    assert_eq!(
        ssr_live["liveMemories"],
        json!(0),
        "SSR rollback + unmount live memories: {ssr_live}"
    );

    println!("GROUP_C_STANDARD_LIFECYCLE_PASS");
    let _ = fs::remove_dir_all(&iso_dir);
    let _ = fs::remove_dir_all(&shared_dir);
    let _ = fs::remove_dir_all(&ssr_dir);
}

/// Group D: Controlled allocation failure injection for actor & broker
/// instantiation, verifying `WASM_MEMORY_ALLOCATION_FAILED`, `cause`, counts,
/// partial cleanup, root reusability, and preservation of unrelated WASM errors.
#[test]
#[ignore = "requires real Chromium and release WASM runtimes"]
fn real_chromium_wasm_allocation_failure_diagnostics() {
    let work_dir = unique_temp_dir("group-d-alloc-diag");
    let (src, policy) = generate_sparse_isolated_program(5);
    let _bundle = compile_and_write_bundle(
        &src,
        &policy,
        WasmEmitOptions {
            per_actor_isolation: true,
            value_profile: Some(ValueProfile::Bounded),
            ..WasmEmitOptions::default()
        },
        &work_dir,
    );

    let diag_html = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Group D Allocation Diagnostics</title></head>
<body>
<div id="app"></div>
<script>
(() => {
  const instRefs = [];
  const memRefs = [];
  const origInstantiate = WebAssembly.instantiate.bind(WebAssembly);
  window.__mode = null;
  window.__actorSuccesses = 0;
  window.__injectedCause = null;
  WebAssembly.instantiate = async function(mod, imports) {
    const isBroker = WebAssembly.Module.exports(mod).some((e) => e.name === 'broker_abi_version');
    if (window.__mode === 'fail_actor_4th' && !isBroker) {
      if (window.__actorSuccesses >= 3) {
        const cause = new RangeError('WebAssembly.instantiate(): Out of memory: Cannot allocate Wasm memory for new instance');
        window.__injectedCause = cause;
        throw cause;
      }
      const res = await origInstantiate(mod, imports);
      const inst = (res && res.instance) ? res.instance : res;
      window.__actorSuccesses += 1;
      instRefs.push(new WeakRef(inst));
      if (inst.exports && inst.exports.memory) memRefs.push(new WeakRef(inst.exports.memory));
      return res;
    }
    if (window.__mode === 'fail_broker' && isBroker) {
      const cause = new RangeError('WebAssembly.instantiate(): Out of memory: Cannot allocate Wasm memory for new instance');
      window.__injectedCause = cause;
      throw cause;
    }
    if (window.__mode === 'fail_link_error' && !isBroker) {
      throw new WebAssembly.LinkError('simulated missing import');
    }
    if (window.__mode === 'fail_compile_error' && !isBroker) {
      throw new WebAssembly.CompileError('simulated invalid module');
    }
    if (window.__mode === 'fail_unrelated_range' && !isBroker) {
      throw new RangeError('Invalid array length');
    }
    const res = await origInstantiate(mod, imports);
    const inst = (res && res.instance) ? res.instance : res;
    if (inst instanceof WebAssembly.Instance) {
      instRefs.push(new WeakRef(inst));
      if (inst.exports && inst.exports.memory) memRefs.push(new WeakRef(inst.exports.memory));
    }
    return res;
  };
  window.__countLiveWasm = () => {
    let liveInstances = 0, liveMemories = 0;
    for (const r of instRefs) if (r.deref() !== undefined) liveInstances += 1;
    for (const r of memRefs) if (r.deref() !== undefined) liveMemories += 1;
    return { liveInstances, liveMemories, total: instRefs.length };
  };
})();
</script>
<script type="module">
import('./dom-shell.mjs').then((shell) => {
  window.__wodgetShell = shell;
  window.__wodgetReady = true;
}).catch((err) => { window.__wodgetLoadErr = String(err && err.stack || err); });
</script>
</body>
</html>"#;

    let mut pages = BTreeMap::new();
    pages.insert("/diag.html".to_owned(), diag_html.to_owned());
    let server = StaticFileServer::spawn(work_dir.clone(), pages);
    let mut session = BrowserSession::launch("group-d-alloc-diag").expect("launch chromium");
    session
        .cdp
        .navigate_and_wait(&server.url("/diag.html"))
        .expect("navigate diag");
    wait_for_shell_ready(&mut session.cdp).expect("shell ready");

    let out = session
        .cdp
        .eval_promise(
            r#"(async () => {
              const root = document.getElementById('app');

              // 1. Actor allocation failure with instantiateConcurrency=1 for deterministic count=3.
              window.__mode = 'fail_actor_4th';
              window.__actorSuccesses = 0;
              window.__injectedCause = null;
              let actorErr = null;
              try {
                await window.__wodgetShell.mount(root, { config: './manifest.json', instantiateConcurrency: 1 });
              } catch (e) {
                actorErr = {
                  code: e.code,
                  role: e.role,
                  requestedActors: e.requestedActors,
                  instantiatedActors: e.instantiatedActors,
                  causeMatches: e.cause === window.__injectedCause,
                  message: String(e.message || ''),
                };
              }

              // 2. Broker allocation failure.
              window.__mode = 'fail_broker';
              window.__injectedCause = null;
              let brokerErr = null;
              try {
                await window.__wodgetShell.mount(root, { config: './manifest.json', instantiateConcurrency: 1 });
              } catch (e) {
                brokerErr = {
                  code: e.code,
                  role: e.role,
                  requestedActors: e.requestedActors,
                  causeMatches: e.cause === window.__injectedCause,
                  message: String(e.message || ''),
                };
              }

              // 3. Unrelated WebAssembly.LinkError must NOT be misclassified.
              window.__mode = 'fail_link_error';
              let linkErr = null;
              try {
                await window.__wodgetShell.mount(root, { config: './manifest.json' });
              } catch (e) {
                linkErr = { isLink: e instanceof WebAssembly.LinkError, code: e.code || null, msg: String(e.message || '') };
              }

              // 4. Unrelated WebAssembly.CompileError must NOT be misclassified.
              window.__mode = 'fail_compile_error';
              let compileErr = null;
              try {
                await window.__wodgetShell.mount(root, { config: './manifest.json' });
              } catch (e) {
                compileErr = { isCompile: e instanceof WebAssembly.CompileError, code: e.code || null, msg: String(e.message || '') };
              }

              // 5. Unrelated RangeError must NOT be misclassified.
              window.__mode = 'fail_unrelated_range';
              let rangeErr = null;
              try {
                await window.__wodgetShell.mount(root, { config: './manifest.json' });
              } catch (e) {
                rangeErr = { isRange: e instanceof RangeError, code: e.code || null, msg: String(e.message || '') };
              }

              // 6. Clean subsequent remount into the same root must succeed!
              window.__mode = null;
              const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
              document.querySelector('.actor-a0 button').click();
              const val = document.querySelector('.actor-a4 .val')?.textContent || '';
              const actors = h.getStats().actorInstanceCount;
              h.unmount();

              return { actorErr, brokerErr, linkErr, compileErr, rangeErr, remountVal: val, remountActors: actors };
            })()"#,
        )
        .expect("group D eval");

    assert_eq!(
        out["actorErr"]["code"],
        json!("WASM_MEMORY_ALLOCATION_FAILED"),
        "{out}"
    );
    assert_eq!(out["actorErr"]["role"], json!("actor"), "{out}");
    assert_eq!(out["actorErr"]["requestedActors"], json!(5), "{out}");
    assert_eq!(out["actorErr"]["instantiatedActors"], json!(3), "{out}");
    assert_eq!(out["actorErr"]["causeMatches"], json!(true), "{out}");
    assert!(
        !out["actorErr"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("125"),
        "diagnostic must not hardcode 125: {out}"
    );

    assert_eq!(
        out["brokerErr"]["code"],
        json!("WASM_MEMORY_ALLOCATION_FAILED"),
        "{out}"
    );
    assert_eq!(out["brokerErr"]["role"], json!("broker"), "{out}");
    assert_eq!(out["brokerErr"]["requestedActors"], json!(5), "{out}");
    assert_eq!(out["brokerErr"]["causeMatches"], json!(true), "{out}");

    assert_eq!(out["linkErr"]["isLink"], json!(true), "{out}");
    assert_eq!(
        out["linkErr"]["code"],
        json!(null),
        "LinkError must not be reclassified: {out}"
    );
    assert_eq!(out["compileErr"]["isCompile"], json!(true), "{out}");
    assert_eq!(
        out["compileErr"]["code"],
        json!(null),
        "CompileError must not be reclassified: {out}"
    );
    assert_eq!(out["rangeErr"]["isRange"], json!(true), "{out}");
    assert_eq!(
        out["rangeErr"]["code"],
        json!(null),
        "unrelated RangeError must not be reclassified: {out}"
    );

    assert_eq!(
        out["remountVal"],
        json!("1"),
        "root reusable after allocation failures: {out}"
    );
    assert_eq!(out["remountActors"], json!(5), "{out}");

    session.cdp.collect_garbage().expect("GC D #1");
    session.cdp.collect_garbage().expect("GC D #2");
    let live = session
        .cdp
        .eval_json("window.__countLiveWasm()")
        .expect("count live D");
    assert_eq!(
        live["liveInstances"],
        json!(0),
        "all partial instances cleaned up: {live}"
    );
    assert_eq!(
        live["liveMemories"],
        json!(0),
        "all partial memories cleaned up: {live}"
    );

    println!("GROUP_D_ALLOCATION_DIAGNOSTICS_PASS: {out}");
    let _ = fs::remove_dir_all(&work_dir);
}

/// Group E (Findings 1 & 3):
/// - Verifies that intercepted/delayed WebAssembly.instantiate results flow
///   through common WeakRef tracking (with a test-only positive control proving
///   a deliberately retained delayed instance is detected as live!).
/// - Covers both actor init failure while another actor is delayed AND broker
///   init failure while actors are outstanding/delayed.
/// - Counts `actor_dispose()` invocations by instance identity and asserts
///   EXACTLY ONE disposal attempt per instantiated actor across: normal
///   mount/unmount, actor partial init failure, broker init failure, actor
///   export validation failure, throwing disposal on one actor, and shared-mode
///   partial init failure.
#[test]
#[ignore = "requires real Chromium and release WASM runtimes"]
fn real_chromium_concurrent_init_failure_tracking_and_exactly_once_disposal() {
    let iso_dir = unique_temp_dir("group-e-iso-4a");
    let (src4, pol4) = generate_sparse_isolated_program(4);
    let _iso = compile_and_write_bundle(
        &src4,
        &pol4,
        WasmEmitOptions {
            per_actor_isolation: true,
            value_profile: Some(ValueProfile::Bounded),
            ..WasmEmitOptions::default()
        },
        &iso_dir,
    );

    let shared_dir = unique_temp_dir("group-e-shared");
    let _shared = compile_and_write_bundle(
        &src4,
        &pol4,
        WasmEmitOptions {
            per_actor_isolation: false,
            value_profile: Some(ValueProfile::Bounded),
            ..WasmEmitOptions::default()
        },
        &shared_dir,
    );

    let tracker_html = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Group E Tracking & Exactly-Once Disposal</title></head>
<body>
<div id="app"></div>
<script>
(() => {
  const instRefs = [];
  const memRefs = [];
  const trackedSet = new WeakSet();
  let nextInstId = 0;
  // Keyed by numeric id ONLY (zero strong references to Instance/Memory/exports!).
  const actorDisposeCounts = new Map();
  const instMeta = new Map();
  const origInstantiate = WebAssembly.instantiate.bind(WebAssembly);
  window.__instInterceptor = null;
  window.__throwDisposeOnActorSeq = 0;
  window.__actorCreatedSeq = 0;
  window.__testOnlyLeakHolder = null;

  function wrapInstance(res) {
    const isPair = Boolean(res && res.instance instanceof WebAssembly.Instance);
    let rawInst = isPair ? res.instance : (res instanceof WebAssembly.Instance ? res : null);
    let customExports = null;
    if (!rawInst && res && res.exports && res.exports.__wodgetTestRawInst instanceof WebAssembly.Instance) {
      rawInst = res.exports.__wodgetTestRawInst;
      delete res.exports.__wodgetTestRawInst;
      customExports = res.exports;
    }
    if (!rawInst) return res;
    if (!trackedSet.has(rawInst)) {
      trackedSet.add(rawInst);
      const id = ++nextInstId;
      const isBroker = typeof rawInst.exports.broker_abi_version === 'function';
      instRefs.push({ id, isBroker, ref: new WeakRef(rawInst) });
      if (rawInst.exports && rawInst.exports.memory instanceof WebAssembly.Memory) {
        memRefs.push({ id, isBroker, ref: new WeakRef(rawInst.exports.memory) });
      }
      instMeta.set(id, { isBroker });
      if (!isBroker) {
        actorDisposeCounts.set(id, 0);
        const actorSeq = ++window.__actorCreatedSeq;
        const shouldThrow = window.__throwDisposeOnActorSeq === actorSeq;
        const srcExports = customExports || rawInst.exports;
        const wrappedExports = Object.create(null);
        for (const k of Object.keys(srcExports)) {
          wrappedExports[k] = srcExports[k];
        }
        if (typeof srcExports.actor_dispose === 'function') {
          const origDispose = srcExports.actor_dispose;
          wrappedExports.actor_dispose = function() {
            actorDisposeCounts.set(id, (actorDisposeCounts.get(id) || 0) + 1);
            const rv = origDispose();
            if (shouldThrow) {
              throw new Error('INJECTED_ACTOR_DISPOSE_THROW');
            }
            return rv;
          };
        }
        const instWrapper = { exports: wrappedExports };
        return isPair ? { module: res.module, instance: instWrapper } : instWrapper;
      }
    }
    return res;
  }

  WebAssembly.instantiate = async function(mod, imports) {
    const res = typeof window.__instInterceptor === 'function'
      ? await window.__instInterceptor(mod, imports, origInstantiate)
      : await origInstantiate(mod, imports);
    return wrapInstance(res);
  };

  window.__resetTracker = () => {
    instRefs.length = 0;
    memRefs.length = 0;
    actorDisposeCounts.clear();
    instMeta.clear();
    window.__actorCreatedSeq = 0;
    window.__throwDisposeOnActorSeq = 0;
    window.__testOnlyLeakHolder = null;
  };
  window.__snapshotTracker = () => {
    let liveInstances = 0, liveMemories = 0;
    for (const e of instRefs) if (e.ref.deref() !== undefined) liveInstances += 1;
    for (const e of memRefs) if (e.ref.deref() !== undefined) liveMemories += 1;
    const disposeList = Array.from(actorDisposeCounts.entries()).map(([id, count]) => ({ id, count }));
    return {
      totalTrackedInstances: instRefs.length,
      totalTrackedMemories: memRefs.length,
      liveInstances,
      liveMemories,
      disposeList,
      allDisposedExactlyOnce: disposeList.length > 0 && disposeList.every((d) => d.count === 1),
    };
  };
})();
</script>
<script type="module">
import('./dom-shell.mjs').then((shell) => {
  window.__wodgetShell = shell;
  window.__wodgetReady = true;
}).catch((err) => { window.__wodgetLoadErr = String(err && err.stack || err); });
</script>
</body>
</html>"#;

    let mut iso_pages = BTreeMap::new();
    iso_pages.insert("/e.html".to_owned(), tracker_html.to_owned());
    let iso_server = StaticFileServer::spawn(iso_dir.clone(), iso_pages);

    let mut shared_pages = BTreeMap::new();
    shared_pages.insert("/e.html".to_owned(), tracker_html.to_owned());
    let shared_server = StaticFileServer::spawn(shared_dir.clone(), shared_pages);

    let mut session = BrowserSession::launch("group-e-tracking").expect("launch chromium");
    session
        .cdp
        .navigate_and_wait(&iso_server.url("/e.html"))
        .expect("navigate iso");
    wait_for_shell_ready(&mut session.cdp).expect("shell ready");

    // 1. Positive control for delayed-instance WeakRef tracking:
    //    Deliberately retain the delayed successful instance in __testOnlyLeakHolder,
    //    confirm the tracker registers it AND sees liveInstances >= 1 & liveMemories >= 1
    //    after GC, then drop __testOnlyLeakHolder and confirm reclamation to 0/0!
    let pos_ctrl = session
        .cdp
        .eval_promise(
            r#"(async () => {
              window.__resetTracker();
              let actorCalls = 0;
              let releaseDelayed = null;
              let failureOccurredAt = 0;
              let delayedSettledAt = 0;
              window.__instInterceptor = async (mod, imports, orig) => {
                const isBroker = WebAssembly.Module.exports(mod).some((e) => e.name === 'broker_abi_version');
                if (!isBroker) {
                  actorCalls += 1;
                  if (actorCalls === 2) {
                    // Delayed actor instantiation: resolves ONLY after actor #3 rejects!
                    await new Promise((r) => { releaseDelayed = r; });
                    const res = await orig(mod, imports);
                    delayedSettledAt = performance.now();
                    window.__testOnlyLeakHolder = res;
                    return res;
                  }
                  if (actorCalls === 3) {
                    failureOccurredAt = performance.now();
                    if (releaseDelayed) setTimeout(releaseDelayed, 15);
                    throw new Error('INJECTED_ACTOR_FAIL_POS_CTRL');
                  }
                }
                return orig(mod, imports);
              };
              let errMsg = '';
              try {
                await window.__wodgetShell.mount(document.getElementById('app'), { config: './manifest.json' });
              } catch (e) {
                errMsg = String(e && e.message || e);
              }
              window.__instInterceptor = null;
              return {
                errMsg,
                delayedSettledAfterFail: delayedSettledAt > failureOccurredAt && failureOccurredAt > 0,
              };
            })()"#,
        )
        .expect("positive control eval");
    assert!(
        pos_ctrl["errMsg"]
            .as_str()
            .unwrap_or("")
            .contains("INJECTED_ACTOR_FAIL_POS_CTRL"),
        "{pos_ctrl}"
    );
    assert_eq!(
        pos_ctrl["delayedSettledAfterFail"],
        json!(true),
        "delayed actor must settle after failure: {pos_ctrl}"
    );
    session.cdp.collect_garbage().expect("GC pos ctrl #1");
    session.cdp.collect_garbage().expect("GC pos ctrl #2");
    let pos_leaked = session
        .cdp
        .eval_json("window.__snapshotTracker()")
        .expect("snapshot positive control leaked");
    assert!(
        pos_leaked["liveInstances"].as_u64().unwrap_or(0) >= 1
            && pos_leaked["liveMemories"].as_u64().unwrap_or(0) >= 1,
        "positive control MUST detect deliberately retained delayed instance: {pos_leaked}"
    );
    // Drop the test-only leak holder -> now GC must reclaim it to 0/0!
    let _ = session
        .cdp
        .eval_json("window.__testOnlyLeakHolder = null; true")
        .expect("drop leak holder");
    session.cdp.collect_garbage().expect("GC pos ctrl drop #1");
    session.cdp.collect_garbage().expect("GC pos ctrl drop #2");
    let pos_clean = session
        .cdp
        .eval_json("window.__snapshotTracker()")
        .expect("snapshot positive control clean");
    assert_eq!(pos_clean["liveInstances"], json!(0), "{pos_clean}");
    assert_eq!(pos_clean["liveMemories"], json!(0), "{pos_clean}");
    assert_eq!(
        pos_clean["allDisposedExactlyOnce"],
        json!(true),
        "every instantiated actor (including delayed!) must be disposed exactly once: {pos_clean}"
    );

    // 2. Actor init failure while another actor is delayed (NO leak holder) +
    //    verify delayed instance is tracked, disposed once, and reclaimed to 0/0!
    let sc_actor = session
        .cdp
        .eval_promise(
            r#"(async () => {
              window.__resetTracker();
              let actorCalls = 0;
              let releaseDelayed = null;
              let failed = false;
              let delayedSettledAfterFail = false;
              window.__instInterceptor = async (mod, imports, orig) => {
                const isBroker = WebAssembly.Module.exports(mod).some((e) => e.name === 'broker_abi_version');
                if (!isBroker) {
                  actorCalls += 1;
                  if (actorCalls === 2) {
                    await new Promise((r) => { releaseDelayed = r; });
                    const res = await orig(mod, imports);
                    delayedSettledAfterFail = failed;
                    return res;
                  }
                  if (actorCalls === 3) {
                    failed = true;
                    if (releaseDelayed) setTimeout(releaseDelayed, 15);
                    throw new Error('INJECTED_ACTOR_INIT_CONCURRENT_FAIL');
                  }
                }
                return orig(mod, imports);
              };
              let err = '';
              try {
                await window.__wodgetShell.mount(document.getElementById('app'), { config: './manifest.json' });
              } catch (e) { err = String(e && e.message || e); }
              window.__instInterceptor = null;
              return { err, delayedSettledAfterFail };
            })()"#,
        )
        .expect("actor concurrent fail");
    assert!(
        sc_actor["err"]
            .as_str()
            .unwrap_or("")
            .contains("INJECTED_ACTOR_INIT_CONCURRENT_FAIL"),
        "{sc_actor}"
    );
    assert_eq!(
        sc_actor["delayedSettledAfterFail"],
        json!(true),
        "{sc_actor}"
    );
    session.cdp.collect_garbage().expect("GC actor fail #1");
    session.cdp.collect_garbage().expect("GC actor fail #2");
    let snap_actor = session
        .cdp
        .eval_json("window.__snapshotTracker()")
        .expect("snap actor");
    // Expected tracked: broker + actor 1 + delayed actor 2 + (possibly actor 4) >= 3, and rejected actor 3 NOT tracked.
    assert!(
        snap_actor["totalTrackedInstances"].as_u64().unwrap_or(0) >= 3,
        "delayed actor must be tracked alongside broker and actor 1: {snap_actor}"
    );
    assert_eq!(snap_actor["liveInstances"], json!(0), "{snap_actor}");
    assert_eq!(snap_actor["liveMemories"], json!(0), "{snap_actor}");
    assert_eq!(
        snap_actor["allDisposedExactlyOnce"],
        json!(true),
        "exactly-once actor disposal: {snap_actor}"
    );

    // 3. Broker init failure while actor instantiations are outstanding & delayed!
    let sc_broker = session
        .cdp
        .eval_promise(
            r#"(async () => {
              window.__resetTracker();
              let releaseActor = null;
              let brokerFailed = false;
              let delayedActorSettledAfterBrokerFail = false;
              window.__instInterceptor = async (mod, imports, orig) => {
                const isBroker = WebAssembly.Module.exports(mod).some((e) => e.name === 'broker_abi_version');
                if (isBroker) {
                  await new Promise((r) => setTimeout(r, 5));
                  brokerFailed = true;
                  if (releaseActor) setTimeout(releaseActor, 15);
                  throw new Error('INJECTED_BROKER_INIT_FAIL');
                }
                if (!releaseActor) {
                  await new Promise((r) => { releaseActor = r; });
                  const res = await orig(mod, imports);
                  delayedActorSettledAfterBrokerFail = brokerFailed;
                  return res;
                }
                return orig(mod, imports);
              };
              let err = '';
              try {
                await window.__wodgetShell.mount(document.getElementById('app'), { config: './manifest.json' });
              } catch (e) { err = String(e && e.message || e); }
              window.__instInterceptor = null;
              return { err, delayedActorSettledAfterBrokerFail };
            })()"#,
        )
        .expect("broker concurrent fail");
    assert!(
        sc_broker["err"]
            .as_str()
            .unwrap_or("")
            .contains("INJECTED_BROKER_INIT_FAIL"),
        "{sc_broker}"
    );
    assert_eq!(
        sc_broker["delayedActorSettledAfterBrokerFail"],
        json!(true),
        "{sc_broker}"
    );
    session.cdp.collect_garbage().expect("GC broker fail #1");
    session.cdp.collect_garbage().expect("GC broker fail #2");
    let snap_broker = session
        .cdp
        .eval_json("window.__snapshotTracker()")
        .expect("snap broker");
    assert!(
        snap_broker["totalTrackedInstances"].as_u64().unwrap_or(0) >= 1,
        "delayed actors must be tracked: {snap_broker}"
    );
    assert_eq!(snap_broker["liveInstances"], json!(0), "{snap_broker}");
    assert_eq!(snap_broker["liveMemories"], json!(0), "{snap_broker}");
    assert_eq!(
        snap_broker["allDisposedExactlyOnce"],
        json!(true),
        "broker fail exactly-once actor disposal: {snap_broker}"
    );

    // 4. Actor export validation failure (all 4 actors instantiate, then validation fails on actor 2!)
    //    PLUS throwing actor_dispose() on actor #1 -> remaining actors STILL disposed exactly once!
    let sc_export = session
        .cdp
        .eval_promise(
            r#"(async () => {
              window.__resetTracker();
              window.__throwDisposeOnActorSeq = 1;
              let actorSeq = 0;
              window.__instInterceptor = async (mod, imports, orig) => {
                const isBroker = WebAssembly.Module.exports(mod).some((e) => e.name === 'broker_abi_version');
                const res = await orig(mod, imports);
                if (!isBroker) {
                  actorSeq += 1;
                  if (actorSeq === 3) {
                    const rawInst = res.instance || res;
                    const badExports = Object.create(null);
                    for (const k of Object.keys(rawInst.exports)) {
                      if (k === 'actor_bind_isolated_actor') continue;
                      badExports[k] = rawInst.exports[k];
                    }
                    // Keep original rawInst attached as a hidden test-only symbol ONLY inside
                    // this pre-wrap handoff; wrapInstance strips it immediately while tracking rawInst.
                    badExports.__wodgetTestRawInst = rawInst;
                    return { exports: badExports };
                  }
                }
                return res;
              };
              let errCode = '';
              try {
                await window.__wodgetShell.mount(document.getElementById('app'), { config: './manifest.json' });
              } catch (e) { errCode = e.code || String(e && e.message || e); }
              window.__instInterceptor = null;
              return { errCode };
            })()"#,
        )
        .expect("export validation fail");
    assert_eq!(
        sc_export["errCode"],
        json!("RUNTIME_INCOMPATIBLE"),
        "{sc_export}"
    );
    session.cdp.collect_garbage().expect("GC export fail #1");
    session.cdp.collect_garbage().expect("GC export fail #2");
    let snap_export = session
        .cdp
        .eval_json("window.__snapshotTracker()")
        .expect("snap export");
    assert_eq!(
        snap_export["disposeList"].as_array().map(|a| a.len()),
        Some(4),
        "all 4 actors tracked: {snap_export}"
    );
    assert_eq!(
        snap_export["allDisposedExactlyOnce"],
        json!(true),
        "export fail + throwing dispose must still dispose all 4 actors once: {snap_export}"
    );
    assert_eq!(snap_export["liveInstances"], json!(0), "{snap_export}");
    assert_eq!(snap_export["liveMemories"], json!(0), "{snap_export}");

    // 5. Normal mount + unmount (with throwing actor_dispose on actor #1) -> all 4 actors disposed ONCE + root reusable!
    let sc_normal = session
        .cdp
        .eval_promise(
            r#"(async () => {
              window.__resetTracker();
              window.__throwDisposeOnActorSeq = 1;
              const root = document.getElementById('app');
              const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
              root.querySelector('.actor-a0 button').click();
              const val = root.querySelector('.actor-a3 .val')?.textContent || '';
              h.unmount();
              h.unmount();
              return { val };
            })()"#,
        )
        .expect("normal mount/unmount");
    assert_eq!(
        sc_normal["val"],
        json!("1"),
        "root reusable after all partial failures: {sc_normal}"
    );
    session.cdp.collect_garbage().expect("GC normal #1");
    session.cdp.collect_garbage().expect("GC normal #2");
    let snap_normal = session
        .cdp
        .eval_json("window.__snapshotTracker()")
        .expect("snap normal");
    assert_eq!(
        snap_normal["disposeList"].as_array().map(|a| a.len()),
        Some(4),
        "{snap_normal}"
    );
    assert_eq!(
        snap_normal["allDisposedExactlyOnce"],
        json!(true),
        "normal unmount exactly-once disposal: {snap_normal}"
    );
    assert_eq!(snap_normal["liveInstances"], json!(0), "{snap_normal}");
    assert_eq!(snap_normal["liveMemories"], json!(0), "{snap_normal}");

    // 6. Shared-mode partial initialization failure (broker fails while actor succeeds) -> actor disposed ONCE + 0/0 live!
    session
        .cdp
        .navigate_and_wait(&shared_server.url("/e.html"))
        .expect("navigate shared");
    wait_for_shell_ready(&mut session.cdp).expect("shared shell ready");
    let sc_shared = session
        .cdp
        .eval_promise(
            r#"(async () => {
              window.__resetTracker();
              window.__instInterceptor = async (mod, imports, orig) => {
                const isBroker = WebAssembly.Module.exports(mod).some((e) => e.name === 'broker_abi_version');
                if (isBroker) {
                  await new Promise((r) => setTimeout(r, 10));
                  throw new Error('INJECTED_SHARED_BROKER_FAIL');
                }
                return orig(mod, imports);
              };
              let err = '';
              try {
                await window.__wodgetShell.mount(document.getElementById('app'), { config: './manifest.json' });
              } catch (e) { err = String(e && e.message || e); }
              window.__instInterceptor = null;
              return { err };
            })()"#,
        )
        .expect("shared partial fail");
    assert!(
        sc_shared["err"]
            .as_str()
            .unwrap_or("")
            .contains("INJECTED_SHARED_BROKER_FAIL"),
        "{sc_shared}"
    );
    session.cdp.collect_garbage().expect("GC shared fail #1");
    session.cdp.collect_garbage().expect("GC shared fail #2");
    let snap_shared = session
        .cdp
        .eval_json("window.__snapshotTracker()")
        .expect("snap shared");
    assert_eq!(
        snap_shared["disposeList"].as_array().map(|a| a.len()),
        Some(1),
        "{snap_shared}"
    );
    assert_eq!(
        snap_shared["allDisposedExactlyOnce"],
        json!(true),
        "shared partial fail exactly-once disposal: {snap_shared}"
    );
    assert_eq!(snap_shared["liveInstances"], json!(0), "{snap_shared}");
    assert_eq!(snap_shared["liveMemories"], json!(0), "{snap_shared}");

    println!("GROUP_E_CONCURRENT_TRACKING_AND_EXACTLY_ONCE_DISPOSAL_PASS");
    let _ = fs::remove_dir_all(&iso_dir);
    let _ = fs::remove_dir_all(&shared_dir);
}

/// Group F (Finding 2):
/// Focused real-Chromium regression for per-actor hydration fallback:
/// - Primary actor (`a0`) fallback with paused replacement instantiation:
///   observes via WeakRef + CDP GC BEFORE replacement begins that the original
///   `a0` instance & linear memory are ALREADY unreachable (proving `actorEx`
///   and `aMem` aliases were cleared prior to `await WebAssembly.instantiate`).
/// - Non-primary actor (`a1`) fallback preserves `a0` hydration and reclaims old `a1`.
/// - Replacement allocation failure throws `WASM_MEMORY_ALLOCATION_FAILED` with
///   accurate counts, releases all references, and leaves root cleanly reusable.
/// - Strict SSR (`confirmReplay`) fails closed on tampered primary DOM (never
///   silently enters permissive fallback) and leaves 0 live instances/memories.
#[test]
#[ignore = "requires real Chromium and release WASM runtimes"]
fn real_chromium_hydration_fallback_primary_alias_release_and_alloc_failure() {
    struct StaticPingTransport;
    impl SsrTransport for StaticPingTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            if req.path == "/api/ping" {
                SsrQueryOutcome::OkJson(json!({ "echo": 55 }).to_string())
            } else {
                SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: req.path.clone(),
                }
            }
        }
    }

    let ssr_dir = unique_temp_dir("group-f-hydrate-fallback");
    let _bundle = compile_and_write_bundle(
        STANDARD_LIFECYCLE_APP,
        STANDARD_LIFECYCLE_POLICY,
        WasmEmitOptions {
            per_actor_isolation: true,
            enable_ssr: true,
            value_profile: Some(ValueProfile::Bounded),
            ..WasmEmitOptions::default()
        },
        &ssr_dir,
    );
    let loaded = SsrBundle::load_from_dir(&ssr_dir).expect("load ssr bundle");

    // Serve the test-only WeakRef + pause/failure instrumentation as a same-origin
    // external script so SSR's strict Content-Security-Policy (`script-src 'self'`) allows it.
    let instr_js = r#"(() => {
  const instRefs = [];
  const memRefs = [];
  const trackedSet = new WeakSet();
  const actorDisposeCounts = new Map();
  let actorSeq = 0;
  const origInst = WebAssembly.instantiate.bind(WebAssembly);
  window.__origInst = origInst;
  window.__pauseReplacementResolve = null;
  window.__replacementStartedResolve = null;
  window.__pauseOnActorSeq = 0;
  window.__failAllocOnActorSeq = 0;
  window.__injectedAllocCause = null;
  window.__trackedA0OrigId = 0;
  window.__trackedA1OrigId = 0;

  WebAssembly.instantiate = async function(mod, imports) {
    const isBroker = WebAssembly.Module.exports(mod).some((e) => e.name === 'broker_abi_version');
    let mySeq = 0;
    if (!isBroker) {
      mySeq = ++actorSeq;
      if (window.__pauseOnActorSeq === mySeq) {
        if (window.__replacementStartedResolve) {
          const r = window.__replacementStartedResolve;
          window.__replacementStartedResolve = null;
          r();
        }
        await new Promise((r) => { window.__pauseReplacementResolve = r; });
      }
      if (window.__failAllocOnActorSeq === mySeq) {
        const cause = new RangeError('WebAssembly.instantiate(): Out of memory: Cannot allocate Wasm memory for new instance');
        window.__injectedAllocCause = cause;
        throw cause;
      }
    }
    const res = await origInst(mod, imports);
    const rawInst = (res && res.instance) ? res.instance : res;
    if (rawInst instanceof WebAssembly.Instance && !trackedSet.has(rawInst)) {
      trackedSet.add(rawInst);
      const id = instRefs.length + 1;
      instRefs.push({ id, isBroker, actorSeq: mySeq, ref: new WeakRef(rawInst) });
      if (rawInst.exports && rawInst.exports.memory instanceof WebAssembly.Memory) {
        memRefs.push({ id, isBroker, actorSeq: mySeq, ref: new WeakRef(rawInst.exports.memory) });
      }
      if (!isBroker) {
        if (mySeq === 1) window.__trackedA0OrigId = id;
        if (mySeq === 2) window.__trackedA1OrigId = id;
        actorDisposeCounts.set(id, 0);
        const rawExports = rawInst.exports;
        const wrappedExports = Object.create(null);
        for (const k of Object.keys(rawExports)) {
          wrappedExports[k] = rawExports[k];
        }
        if (typeof rawExports.actor_dispose === 'function') {
          const origDispose = rawExports.actor_dispose;
          wrappedExports.actor_dispose = function() {
            actorDisposeCounts.set(id, (actorDisposeCounts.get(id) || 0) + 1);
            return origDispose();
          };
        }
        const instWrapper = { exports: wrappedExports };
        return (res && res.instance) ? { module: res.module, instance: instWrapper } : instWrapper;
      }
    }
    return res;
  };
  window.__inspectHydrateRefs = () => {
    let liveInstances = 0, liveMemories = 0;
    let origA0InstLive = false, origA0MemLive = false;
    let origA1InstLive = false, origA1MemLive = false;
    for (const e of instRefs) {
      const alive = e.ref.deref() !== undefined;
      if (alive) liveInstances += 1;
      if (e.id === window.__trackedA0OrigId) origA0InstLive = alive;
      if (e.id === window.__trackedA1OrigId) origA1InstLive = alive;
    }
    for (const e of memRefs) {
      const alive = e.ref.deref() !== undefined;
      if (alive) liveMemories += 1;
      if (e.id === window.__trackedA0OrigId) origA0MemLive = alive;
      if (e.id === window.__trackedA1OrigId) origA1MemLive = alive;
    }
    return {
      totalInstances: instRefs.length,
      liveInstances,
      liveMemories,
      origA0InstLive,
      origA0MemLive,
      origA1InstLive,
      origA1MemLive,
      origA0Disposes: actorDisposeCounts.get(window.__trackedA0OrigId) || 0,
      origA1Disposes: actorDisposeCounts.get(window.__trackedA1OrigId) || 0,
    };
  };
  const origFetch = globalThis.fetch.bind(globalThis);
  window.__fastPingTransport = {
    fetch: async (url, init) => {
      if (String(url).includes('/api/ping')) {
        return new Response(JSON.stringify({ echo: 55 }), {
          status: 200, headers: { 'content-type': 'application/json' },
        });
      }
      return origFetch(url, init);
    },
  };
})();"#;
    fs::write(ssr_dir.join("group-f-instr.js"), instr_js).expect("write group-f-instr.js");

    let render_ssr_html = |tamper_slot: Option<&str>| -> String {
        let mut raw = Vec::new();
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let req = SsrRequest::new("/", "")
            .with_deadline_ms(2_000)
            .with_autostart(false);
        stream_page(
            &loaded,
            &req,
            &mut actor,
            &mut broker,
            Arc::new(StaticPingTransport),
            &mut raw,
        )
        .expect("stream_page");
        let mut html = String::from_utf8(raw).expect("utf8 html");
        if let Some(slot_id) = tamper_slot {
            // Tamper the rendered actor root element directly (works whether streamed via
            // `<template data-wodget-swap=...>` or inline inside `data-wodget-slot=...`)
            // so `BindNode` throws `HydrationMismatchError` for that exact actor slot.
            let target_el = match slot_id {
                "a0" => "<div class=\"alpha-box\"",
                "a1" => "<div class=\"beta-box\"",
                other => panic!("unexpected tamper_slot {other}"),
            };
            assert!(
                html.contains(target_el),
                "expected rendered {target_el} in SSR HTML for slot {slot_id}"
            );
            html = html.replace(
                target_el,
                &format!("<span class=\"tampered-mismatch\">MISMATCH</span>{target_el}"),
            );
        }
        html.replace(
            "</body>",
            "<script src=\"./group-f-instr.js\"></script></body>",
        )
    };

    let mut pages = BTreeMap::new();
    pages.insert("/tamper-a0.html".to_owned(), render_ssr_html(Some("a0")));
    pages.insert("/tamper-a1.html".to_owned(), render_ssr_html(Some("a1")));
    pages.insert("/clean.html".to_owned(), render_ssr_html(None));
    let server = StaticFileServer::spawn(ssr_dir.clone(), pages);
    let mut session = BrowserSession::launch("group-f-hydrate-fallback").expect("launch chromium");

    // 1. Primary actor (a0) hydration fallback with PAUSED replacement instantiation:
    //    Prove old a0 instance + memory are ALREADY reclaimed BEFORE replacement allocates!
    session
        .cdp
        .navigate_and_wait(&server.url("/tamper-a0.html"))
        .expect("navigate tamper-a0");
    let started_pause = session
        .cdp
        .eval_promise(
            r#"(async () => {
              const mod = await import('./dom-shell.mjs');
              window.__mod = mod;
              // Initial mount creates a0 (seq 1) and a1 (seq 2); fallback resetActorSlot(a0) creates seq 3!
              window.__pauseOnActorSeq = 3;
              const started = new Promise((r) => { window.__replacementStartedResolve = r; });
              window.__mountPromise = mod.mount(document.getElementById('app'), {
                config: './manifest.json',
                instantiateConcurrency: 1,
                transport: window.__fastPingTransport,
              });
              const raceRes = await Promise.race([
                started.then(() => ({ paused: true })),
                window.__mountPromise.then(
                  (h) => ({ paused: false, finished: true, stats: h.getStats(), html: document.getElementById('app')?.innerHTML?.slice(0, 300) }),
                  (e) => ({ paused: false, rejected: String(e && e.stack || e) }),
                ),
              ]);
              if (!raceRes.paused) {
                throw new Error('did not hit replacement pause: ' + JSON.stringify(raceRes));
              }
              return true;
            })()"#,
        )
        .expect("pause before primary replacement");
    assert_eq!(started_pause, json!(true));

    // While paused BEFORE replacement allocates, force GC twice and inspect WeakRefs in a separate eval!
    session.cdp.collect_garbage().expect("GC paused a0 #1");
    session.cdp.collect_garbage().expect("GC paused a0 #2");
    let during_pause = session
        .cdp
        .eval_json("window.__inspectHydrateRefs()")
        .expect("inspect during pause");
    assert_eq!(
        during_pause["origA0Disposes"],
        json!(1),
        "old primary a0 must be disposed before replacement allocation: {during_pause}"
    );
    assert_eq!(
        during_pause["origA0InstLive"],
        json!(false),
        "Finding 2: old primary a0 instance must be unreachable BEFORE replacement allocates (actorEx alias cleared): {during_pause}"
    );
    assert_eq!(
        during_pause["origA0MemLive"],
        json!(false),
        "Finding 2: old primary a0 memory must be unreachable BEFORE replacement allocates (aMem alias cleared): {during_pause}"
    );
    assert_eq!(
        during_pause["origA1InstLive"],
        json!(true),
        "non-primary a1 must remain alive while a0 replaces: {during_pause}"
    );

    // Resume replacement and verify fallback works, relay works, and unmount cleans up to 0/0!
    let a0_done = session
        .cdp
        .eval_promise(
            r#"(async () => {
              window.__pauseReplacementResolve();
              const h = await window.__mountPromise;
              const st = h.getStats();
              document.querySelector('.btn-bump').click();
              const betaVal = document.querySelector('.beta-shared')?.textContent;
              window.__kept = h;
              h.unmount();
              return { fallback: st.hydrationFallback, betaVal, disposed: h.getStats().disposed };
            })()"#,
        )
        .expect("resume primary fallback");
    assert_eq!(a0_done["fallback"], json!(true), "{a0_done}");
    assert_eq!(
        a0_done["betaVal"],
        json!("1"),
        "store relay after primary fallback: {a0_done}"
    );
    assert_eq!(a0_done["disposed"], json!(true), "{a0_done}");
    session.cdp.collect_garbage().expect("GC a0 done #1");
    session.cdp.collect_garbage().expect("GC a0 done #2");
    let after_a0 = session
        .cdp
        .eval_json("window.__inspectHydrateRefs()")
        .expect("after a0");
    assert_eq!(after_a0["liveInstances"], json!(0), "{after_a0}");
    assert_eq!(after_a0["liveMemories"], json!(0), "{after_a0}");

    // 2. Non-primary actor (a1) hydration fallback: a1 replaced, old a1 disposed & reclaimed, a0 intact!
    session
        .cdp
        .navigate_and_wait(&server.url("/tamper-a1.html"))
        .expect("navigate tamper-a1");
    let a1_res = session
        .cdp
        .eval_promise(
            r#"(async () => {
              const mod = await import('./dom-shell.mjs');
              const h = await mod.mount(document.getElementById('app'), {
                config: './manifest.json',
                instantiateConcurrency: 1,
                transport: window.__fastPingTransport,
              });
              const st = h.getStats();
              document.querySelector('.btn-bump').click();
              const betaVal = document.querySelector('.beta-shared')?.textContent;
              window.__kept = h;
              h.unmount();
              return { fallback: st.hydrationFallback, betaVal };
            })()"#,
        )
        .expect("non-primary a1 fallback");
    assert_eq!(a1_res["fallback"], json!(true), "{a1_res}");
    assert_eq!(
        a1_res["betaVal"],
        json!("1"),
        "relay to replaced a1: {a1_res}"
    );
    session.cdp.collect_garbage().expect("GC a1 #1");
    session.cdp.collect_garbage().expect("GC a1 #2");
    let after_a1 = session
        .cdp
        .eval_json("window.__inspectHydrateRefs()")
        .expect("after a1");
    assert_eq!(after_a1["origA1Disposes"], json!(1), "{after_a1}");
    assert_eq!(after_a1["liveInstances"], json!(0), "{after_a1}");
    assert_eq!(after_a1["liveMemories"], json!(0), "{after_a1}");

    // 3. Replacement allocation failure during primary a0 fallback -> WASM_MEMORY_ALLOCATION_FAILED,
    //    0/0 live after rollback + GC, AND clean subsequent CSR remount into the same root!
    session
        .cdp
        .navigate_and_wait(&server.url("/tamper-a0.html"))
        .expect("navigate tamper-a0 alloc fail");
    let alloc_fail = session
        .cdp
        .eval_promise(
            r#"(async () => {
              const mod = await import('./dom-shell.mjs');
              window.__failAllocOnActorSeq = 3;
              let errObj = null;
              try {
                await mod.mount(document.getElementById('app'), {
                  config: './manifest.json',
                  instantiateConcurrency: 1,
                  transport: window.__fastPingTransport,
                });
              } catch (e) {
                errObj = {
                  code: e.code,
                  role: e.role,
                  requestedActors: e.requestedActors,
                  instantiatedActors: e.instantiatedActors,
                  causeMatches: e.cause === window.__injectedAllocCause,
                };
              }
              window.__failAllocOnActorSeq = 0;
              return errObj;
            })()"#,
        )
        .expect("primary replacement alloc fail");
    assert_eq!(
        alloc_fail["code"],
        json!("WASM_MEMORY_ALLOCATION_FAILED"),
        "{alloc_fail}"
    );
    assert_eq!(alloc_fail["role"], json!("actor"), "{alloc_fail}");
    assert_eq!(alloc_fail["requestedActors"], json!(2), "{alloc_fail}");
    assert_eq!(
        alloc_fail["instantiatedActors"],
        json!(1),
        "a0 already cleared, only a1 live: {alloc_fail}"
    );
    assert_eq!(alloc_fail["causeMatches"], json!(true), "{alloc_fail}");

    session.cdp.collect_garbage().expect("GC alloc fail #1");
    session.cdp.collect_garbage().expect("GC alloc fail #2");
    let after_alloc_fail = session
        .cdp
        .eval_json("window.__inspectHydrateRefs()")
        .expect("after alloc fail");
    assert_eq!(
        after_alloc_fail["liveInstances"],
        json!(0),
        "all instances reclaimed on replacement failure: {after_alloc_fail}"
    );
    assert_eq!(
        after_alloc_fail["liveMemories"],
        json!(0),
        "{after_alloc_fail}"
    );

    // Remount into the same root after replacement failure must succeed cleanly!
    let remount_ok = session
        .cdp
        .eval_promise(
            r#"(async () => {
              const mod = await import('./dom-shell.mjs');
              const root = document.getElementById('app');
              delete root.dataset.wodgetSsr;
              const h = await mod.mount(root, {
                config: './manifest.json',
                transport: window.__fastPingTransport,
              });
              root.querySelector('.btn-bump').click();
              const betaVal = root.querySelector('.beta-shared')?.textContent;
              h.unmount();
              return { betaVal, actors: h.getStats().actorInstanceCount };
            })()"#,
        )
        .expect("remount after replacement failure");
    assert_eq!(remount_ok["betaVal"], json!("1"), "{remount_ok}");
    assert_eq!(remount_ok["actors"], json!(2), "{remount_ok}");

    // 4. Strict SSR (`confirmReplay`) on tampered primary DOM MUST fail closed (no silent fallback)
    //    and leave 0/0 live after GC!
    session
        .cdp
        .navigate_and_wait(&server.url("/tamper-a0.html"))
        .expect("navigate tamper-a0 strict");
    let strict_fail = session
        .cdp
        .eval_promise(
            r#"(async () => {
              const mod = await import('./dom-shell.mjs');
              let callbackCalled = false;
              let errName = '';
              try {
                await mod.mount(document.getElementById('app'), {
                  config: './manifest.json',
                  confirmReplay: () => { callbackCalled = true; return true; },
                  transport: window.__fastPingTransport,
                });
              } catch (e) {
                errName = e.name || String(e && e.message || e);
              }
              return { callbackCalled, errName };
            })()"#,
        )
        .expect("strict tamper fail closed");
    assert_eq!(
        strict_fail["callbackCalled"],
        json!(false),
        "confirmReplay must not run on mismatch: {strict_fail}"
    );
    assert!(
        strict_fail["errName"]
            .as_str()
            .unwrap_or("")
            .contains("HydrationMismatchError"),
        "strict mode must fail closed on mismatch without fallback: {strict_fail}"
    );
    session.cdp.collect_garbage().expect("GC strict fail #1");
    session.cdp.collect_garbage().expect("GC strict fail #2");
    let after_strict = session
        .cdp
        .eval_json("window.__inspectHydrateRefs()")
        .expect("after strict fail");
    assert_eq!(after_strict["liveInstances"], json!(0), "{after_strict}");
    assert_eq!(after_strict["liveMemories"], json!(0), "{after_strict}");

    println!("GROUP_F_HYDRATION_FALLBACK_PRIMARY_ALIAS_RELEASE_PASS");
    let _ = fs::remove_dir_all(&ssr_dir);
}
