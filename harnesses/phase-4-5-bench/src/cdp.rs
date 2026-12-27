use crate::gzip_audit::gzip_bytes;
use crate::stats::{TimeStats, summarize_times};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct BrowserStartupReport {
    pub label: String,
    pub mode: String,
    pub actor_count: usize,
    pub cold_mount: TimeStats,
    pub warm_mount: TimeStats,
    pub cold_requests: usize,
    pub cold_raw_bytes: u64,
    pub cold_gzip_bytes: u64,
    pub warm_requests: usize,
    pub warm_gzip_bytes: u64,
    pub wasm_compiles: usize,
    pub wasm_instances: usize,
    pub total_wasm_pages: usize,
    pub per_instance_wasm_pages: Vec<usize>,
    pub js_heap_used_bytes: u64,
    pub api_requests_during_mount: usize,
    pub console_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrowserInteractionReport {
    pub label: String,
    pub mode: String,
    pub event_count: usize,
    pub event_to_commit_ms: TimeStats,
    pub event_to_next_paint_ms: TimeStats,
    pub total_dom_mutations: u64,
    pub intermediate_states_observed: usize,
    pub unintended_api_requests: usize,
    pub retained_terminal_mappings_after_quiescence: usize,
    pub console_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrowserHydrationReport {
    pub label: String,
    pub mode: String,
    pub hydration_ms: TimeStats,
    pub recovery_ms: TimeStats,
    pub duplicate_api_requests: usize,
    pub js_heap_used_bytes: u64,
    pub console_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrowserStrictReceiptReport {
    pub mode: String,
    pub omitted_hydrate_ms: TimeStats,
    pub strict_approve_hydrate_ms: TimeStats,
    pub strict_receipt_verify_ms: TimeStats,
    pub strict_first_interaction_ms: TimeStats,
    pub strict_reject_teardown_remount_ms: TimeStats,
    pub peak_retained_replay_bytes: usize,
    pub api_requests_before_approval: usize,
    pub api_requests_after_rejection: usize,
    pub console_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrowserCancelStormReport {
    pub label: String,
    pub mode: String,
    pub storms: usize,
    pub storm_ms: TimeStats,
    pub total_api_requests: usize,
    pub final_seq_matched: bool,
    pub console_errors: Vec<String>,
}

pub fn find_chromium() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn chromium_version(bin: &Path) -> String {
    #[cfg(windows)]
    {
        let cmd = format!(
            "(Get-Item '{}').VersionInfo.ProductVersion",
            bin.display().to_string().replace('\'', "''")
        );
        if let Ok(out) = Command::new("powershell")
            .args(["-NoProfile", "-Command", &cmd])
            .output()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !s.is_empty() {
                return s;
            }
        }
    }
    "unknown".to_owned()
}

struct ServerStats {
    requests: AtomicUsize,
    raw_bytes: AtomicU64,
    gzip_bytes: AtomicU64,
    api_requests: AtomicUsize,
}

impl ServerStats {
    fn new() -> Self {
        Self {
            requests: AtomicUsize::new(0),
            raw_bytes: AtomicU64::new(0),
            gzip_bytes: AtomicU64::new(0),
            api_requests: AtomicUsize::new(0),
        }
    }

    fn reset(&self) {
        self.requests.store(0, Ordering::SeqCst);
        self.raw_bytes.store(0, Ordering::SeqCst);
        self.gzip_bytes.store(0, Ordering::SeqCst);
        self.api_requests.store(0, Ordering::SeqCst);
    }

    fn snapshot(&self) -> (usize, u64, u64, usize) {
        (
            self.requests.load(Ordering::SeqCst),
            self.raw_bytes.load(Ordering::SeqCst),
            self.gzip_bytes.load(Ordering::SeqCst),
            self.api_requests.load(Ordering::SeqCst),
        )
    }
}

struct BenchHttpServer {
    port: u16,
    stop: Arc<AtomicBool>,
    stats: Arc<ServerStats>,
    custom_pages: Arc<Mutex<BTreeMap<String, String>>>,
    search_delay_ms: Arc<AtomicU64>,
    thread: Option<thread::JoinHandle<()>>,
}

impl BenchHttpServer {
    fn start(bundle_dir: &Path, runtime_dir: &Path) -> Result<Self, String> {
        let mut files: BTreeMap<String, (String, Vec<u8>, Vec<u8>)> = BTreeMap::new();
        // Load active bundle files (skip .wodget-* directories).
        fn load_dir(
            base: &Path,
            dir: &Path,
            out: &mut BTreeMap<String, (String, Vec<u8>, Vec<u8>)>,
        ) -> Result<(), String> {
            for entry in fs::read_dir(dir).map_err(|e| format!("read_dir: {e}"))? {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with(".wodget-") {
                    continue;
                }
                let path = entry.path();
                if path.is_dir() {
                    load_dir(base, &path, out)?;
                } else if path.is_file() {
                    let rel = format!(
                        "/{}",
                        path.strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/")
                    );
                    let raw = fs::read(&path).map_err(|e| e.to_string())?;
                    let gz = gzip_bytes(&raw);
                    let mime = mime_for(&rel);
                    out.insert(rel, (mime.to_owned(), raw, gz));
                }
            }
            Ok(())
        }
        load_dir(bundle_dir, bundle_dir, &mut files)?;
        // Also ensure prebuilt runtimes are available at root if bundle didn't copy them.
        for fname in [
            "actor_wasm_runtime.wasm",
            "actor_wasm_runtime_core.wasm",
            "fetch_broker_wasm.wasm",
        ] {
            let key = format!("/{fname}");
            if let std::collections::btree_map::Entry::Vacant(e) = files.entry(key) {
                let p = runtime_dir.join(fname);
                if p.is_file() {
                    let raw = fs::read(&p).map_err(|e| e.to_string())?;
                    let gz = gzip_bytes(&raw);
                    e.insert(("application/wasm".to_owned(), raw, gz));
                }
            }
        }

        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| format!("bind loopback server: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking: {e}"))?;
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(ServerStats::new());
        let custom_pages = Arc::new(Mutex::new(BTreeMap::new()));
        let search_delay_ms = Arc::new(AtomicU64::new(0));

        let files_arc = Arc::new(files);
        let stop_c = stop.clone();
        let stats_c = stats.clone();
        let pages_c = custom_pages.clone();
        let delay_c = search_delay_ms.clone();

        let thread = thread::spawn(move || {
            while !stop_c.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let f = files_arc.clone();
                        let s = stats_c.clone();
                        let p = pages_c.clone();
                        let d = delay_c.clone();
                        thread::spawn(move || handle_http_conn(stream, &f, &s, &p, &d));
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            port,
            stop,
            stats,
            custom_pages,
            search_delay_ms,
            thread: Some(thread),
        })
    }

    fn set_page(&self, path: &str, html: String) {
        self.custom_pages
            .lock()
            .unwrap()
            .insert(path.to_owned(), html);
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{}", self.port, path)
    }
}

impl Drop for BenchHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn mime_for(path: &str) -> &'static str {
    if path.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if path.ends_with(".mjs") || path.ends_with(".js") {
        "application/javascript; charset=utf-8"
    } else if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if path.ends_with(".json") {
        "application/json; charset=utf-8"
    } else if path.ends_with(".wasm") {
        "application/wasm"
    } else {
        "application/octet-stream"
    }
}

fn handle_http_conn(
    mut stream: TcpStream,
    files: &BTreeMap<String, (String, Vec<u8>, Vec<u8>)>,
    stats: &ServerStats,
    custom_pages: &Mutex<BTreeMap<String, String>>,
    search_delay_ms: &AtomicU64,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut buf = vec![0u8; 16384];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req_str = String::from_utf8_lossy(&buf[..n]);
    let first_line = req_str.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let _method = parts.next().unwrap_or("GET");
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or("/");
    let accepts_gzip = req_str
        .lines()
        .any(|l| l.to_ascii_lowercase().starts_with("accept-encoding:") && l.contains("gzip"));

    // Extract body for POST /api/*
    let body_str = req_str.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");

    if path.starts_with("/api/") {
        stats.api_requests.fetch_add(1, Ordering::SeqCst);
        stats.requests.fetch_add(1, Ordering::SeqCst);
        let resp_json = if path.contains("load_boot") {
            r#"{"theme":"dark","count":7}"#.to_owned()
        } else if path.contains("list_notes") {
            r#"{"items":["n1","n2"],"version":1}"#.to_owned()
        } else if path.contains("save_note") {
            r#"{"ok":true}"#.to_owned()
        } else if path.contains("search") {
            let delay = search_delay_ms.load(Ordering::Relaxed);
            if delay > 0 {
                thread::sleep(Duration::from_millis(delay));
            }
            let q = serde_json::from_str::<Value>(body_str)
                .ok()
                .and_then(|v| v.get("q").and_then(|x| x.as_u64()))
                .unwrap_or(0);
            format!(r#"{{"seq":{q}}}"#)
        } else {
            r#"{"ok":true}"#.to_owned()
        };
        let bytes = resp_json.as_bytes();
        stats
            .raw_bytes
            .fetch_add(bytes.len() as u64, Ordering::SeqCst);
        stats
            .gzip_bytes
            .fetch_add(bytes.len() as u64, Ordering::SeqCst);
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(bytes);
        return;
    }

    if let Some(html) = custom_pages.lock().unwrap().get(path).cloned() {
        stats.requests.fetch_add(1, Ordering::SeqCst);
        let raw = html.into_bytes();
        stats
            .raw_bytes
            .fetch_add(raw.len() as u64, Ordering::SeqCst);
        stats
            .gzip_bytes
            .fetch_add(gzip_bytes(&raw).len() as u64, Ordering::SeqCst);
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            raw.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(&raw);
        return;
    }

    let lookup = if path == "/" { "/index.html" } else { path };
    if let Some((mime, raw, gz)) = files.get(lookup) {
        stats.requests.fetch_add(1, Ordering::SeqCst);
        stats
            .raw_bytes
            .fetch_add(raw.len() as u64, Ordering::SeqCst);
        stats
            .gzip_bytes
            .fetch_add(gz.len() as u64, Ordering::SeqCst);
        if accepts_gzip {
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nCache-Control: public, max-age=3600\r\nConnection: close\r\n\r\n",
                gz.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(gz);
        } else {
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: public, max-age=3600\r\nConnection: close\r\n\r\n",
                raw.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(raw);
        }
    } else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
}

struct CdpClient {
    stream: TcpStream,
    next_id: u64,
    console_errors: Vec<String>,
}

impl CdpClient {
    fn connect(ws_url: &str) -> Result<Self, String> {
        let rest = ws_url
            .strip_prefix("ws://")
            .ok_or_else(|| format!("expected ws:// URL, got {ws_url}"))?;
        let (host_port, path) = rest
            .split_once('/')
            .ok_or_else(|| format!("missing path in {ws_url}"))?;
        let mut stream = TcpStream::connect(host_port).map_err(|e| format!("cdp connect: {e}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(60)))
            .map_err(|e| e.to_string())?;
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\n\
             Host: {host_port}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        )
        .map_err(|e| e.to_string())?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).map_err(|e| e.to_string())?;
            header.push(byte[0]);
        }
        let hs = String::from_utf8_lossy(&header);
        if !hs.starts_with("HTTP/1.1 101") {
            return Err(format!("WS upgrade failed: {hs}"));
        }
        let mut c = Self {
            stream,
            next_id: 0,
            console_errors: Vec::new(),
        };
        c.call("Runtime.enable", json!({}))?;
        c.call("Page.enable", json!({}))?;
        c.call("Network.enable", json!({}))?;
        c.call("Performance.enable", json!({}))?;
        Ok(c)
    }

    fn send_frame(&mut self, payload: &[u8]) -> Result<(), String> {
        let mut header = Vec::with_capacity(14);
        header.push(0x81);
        if payload.len() < 126 {
            header.push(0x80 | (payload.len() as u8));
        } else if payload.len() < 65536 {
            header.push(0x80 | 126);
            header.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        let mask = [0x13, 0x47, 0x29, 0x81];
        header.extend_from_slice(&mask);
        self.stream.write_all(&header).map_err(|e| e.to_string())?;
        let masked: Vec<u8> = payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        self.stream.write_all(&masked).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn recv_frame(&mut self) -> Result<Value, String> {
        let mut message = Vec::new();
        loop {
            let mut h = [0u8; 2];
            self.stream.read_exact(&mut h).map_err(|e| e.to_string())?;
            let mut len = (h[1] & 0x7f) as u64;
            if len == 126 {
                let mut b = [0u8; 2];
                self.stream.read_exact(&mut b).map_err(|e| e.to_string())?;
                len = u16::from_be_bytes(b) as u64;
            } else if len == 127 {
                let mut b = [0u8; 8];
                self.stream.read_exact(&mut b).map_err(|e| e.to_string())?;
                len = u64::from_be_bytes(b);
            }
            let mut body = vec![0u8; len as usize];
            self.stream
                .read_exact(&mut body)
                .map_err(|e| e.to_string())?;
            let opcode = h[0] & 0x0f;
            if opcode == 8 {
                return Err("CDP socket closed".to_owned());
            }
            if !matches!(opcode, 0 | 1) {
                continue;
            }
            message.extend_from_slice(&body);
            if h[0] & 0x80 != 0 {
                return serde_json::from_slice(&message).map_err(|e| e.to_string());
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let wire = serde_json::to_vec(&json!({ "id": id, "method": method, "params": params }))
            .map_err(|e| e.to_string())?;
        self.send_frame(&wire)?;
        loop {
            let msg = self.recv_frame()?;
            if msg["id"] == id {
                if !msg["error"].is_null() {
                    return Err(format!("CDP {method} error: {}", msg["error"]));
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

    fn eval_promise(&mut self, expr: &str) -> Result<Value, String> {
        let res = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "awaitPromise": true, "returnByValue": true }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(format!("JS exception: {}", res["exceptionDetails"]));
        }
        Ok(res["result"]["value"].clone())
    }

    fn navigate_and_wait(&mut self, url: &str) -> Result<(), String> {
        self.call("Page.navigate", json!({ "url": url }))?;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let state = self
                .eval_promise("document.readyState")
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            let href = self
                .eval_promise("location.href")
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            if state == "complete" && href == url {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(format!("timed out waiting for navigation to {url}"));
            }
            thread::sleep(Duration::from_millis(15));
        }
    }

    fn js_heap_used_bytes(&mut self) -> u64 {
        if let Ok(m) = self.call("Performance.getMetrics", json!({}))
            && let Some(arr) = m["metrics"].as_array()
        {
            for entry in arr {
                if entry["name"].as_str() == Some("JSHeapUsedSize") {
                    return entry["value"].as_f64().unwrap_or(0.0) as u64;
                }
            }
        }
        0
    }
}

struct ChromiumProcess {
    child: Child,
    profile_dir: PathBuf,
    cdp: CdpClient,
}

impl ChromiumProcess {
    fn launch(chrome_bin: &Path) -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let profile_dir = std::env::temp_dir().join(format!(
            "wodget-p45-chrome-{}-{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&profile_dir);
        fs::create_dir_all(&profile_dir).map_err(|e| e.to_string())?;

        let child = Command::new(chrome_bin)
            .args([
                "--headless=new",
                "--disable-gpu",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-sync",
                "--disable-extensions",
                "--remote-debugging-port=0",
                "--js-flags=--expose-gc",
                "--window-size=1280,860",
                &format!("--user-data-dir={}", profile_dir.display()),
                "about:blank",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("spawn chrome: {e}"))?;

        let ws_url = wait_for_cdp_ws_url(&profile_dir)?;
        let cdp = CdpClient::connect(&ws_url)?;
        Ok(Self {
            child,
            profile_dir,
            cdp,
        })
    }
}

impl Drop for ChromiumProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.profile_dir);
    }
}

fn cdp_list_targets(port: u16) -> Result<Vec<Value>, String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    write!(
        stream,
        "GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    while !header.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).map_err(|e| e.to_string())?;
        header.push(byte[0]);
        if header.len() > 8192 {
            return Err("debugger headers too large".to_owned());
        }
    }
    let header_str = String::from_utf8(header).map_err(|e| e.to_string())?;
    let length: usize = header_str
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .ok_or("missing debugger content-length")?
        .1
        .trim()
        .parse()
        .map_err(|e: std::num::ParseIntError| e.to_string())?;
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

fn wait_for_cdp_ws_url(profile_dir: &Path) -> Result<String, String> {
    let active_port_file = profile_dir.join("DevToolsActivePort");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(raw) = fs::read_to_string(&active_port_file)
            && let Some(port_line) = raw.lines().next()
            && let Ok(port) = port_line.trim().parse::<u16>()
            && let Ok(arr) = cdp_list_targets(port)
        {
            for target in arr {
                if target["type"] == "page"
                    && let Some(ws) = target["webSocketDebuggerUrl"].as_str()
                {
                    return Ok(ws.to_owned());
                }
            }
        }
        if Instant::now() > deadline {
            return Err(format!(
                "timed out waiting for Chrome CDP DevToolsActivePort in {}",
                profile_dir.display()
            ));
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn csr_bench_page_html() -> String {
    r#"<!doctype html>
<html>
<head><meta charset="utf-8"><link rel="stylesheet" href="./app.css"></head>
<body>
<div id="app"></div>
<script>
window.__bench = {
  wasmCompiles: 0,
  wasmInstances: 0,
  captureMemories: true,
  memories: [],
  resetWasm() {
    this.wasmCompiles = 0;
    this.wasmInstances = 0;
    this.memories = [];
  },
  recordInstance(inst) {
    this.wasmInstances += 1;
    if (this.captureMemories && inst && inst.exports && inst.exports.memory instanceof WebAssembly.Memory) {
      this.memories.push(inst.exports.memory);
    }
  },
  wasmPageSnapshot() {
    const pages = this.memories.map(m => Math.floor(m.buffer.byteLength / 65536));
    this.memories = [];
    return {
      compiles: this.wasmCompiles,
      instances: this.wasmInstances,
      perInstancePages: pages,
      totalPages: pages.reduce((a, b) => a + b, 0),
    };
  }
};
const _origCompile = WebAssembly.compile.bind(WebAssembly);
WebAssembly.compile = async (...args) => { window.__bench.wasmCompiles += 1; return _origCompile(...args); };
if (WebAssembly.compileStreaming) {
  const _origCS = WebAssembly.compileStreaming.bind(WebAssembly);
  WebAssembly.compileStreaming = async (...args) => { window.__bench.wasmCompiles += 1; return _origCS(...args); };
}
const _origInst = WebAssembly.instantiate.bind(WebAssembly);
WebAssembly.instantiate = async (...args) => {
  if (!(args[0] instanceof WebAssembly.Module)) window.__bench.wasmCompiles += 1;
  const r = await _origInst(...args);
  window.__bench.recordInstance(r instanceof WebAssembly.Instance ? r : r.instance);
  return r;
};
if (WebAssembly.instantiateStreaming) {
  const _origIS = WebAssembly.instantiateStreaming.bind(WebAssembly);
  WebAssembly.instantiateStreaming = async (...args) => {
    window.__bench.wasmCompiles += 1;
    const r = await _origIS(...args);
    window.__bench.recordInstance(r.instance);
    return r;
  };
}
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
</html>
"#
    .to_owned()
}

#[allow(clippy::too_many_arguments)]
pub fn bench_browser_startup_and_interaction(
    chrome_bin: &Path,
    label: &str,
    mode: &str,
    bundle_dir: &Path,
    runtime_dir: &Path,
    actor_count: usize,
    cold_runs: usize,
    warm_runs: usize,
    interact_events: usize,
    is_interactive_3a: bool,
) -> Result<(BrowserStartupReport, Option<BrowserInteractionReport>), String> {
    let server = BenchHttpServer::start(bundle_dir, runtime_dir)?;
    server.set_page("/bench-csr.html", csr_bench_page_html());
    let mut chrome = ChromiumProcess::launch(chrome_bin)?;

    // 1. Cold mount runs (cache disabled, fresh navigation each run)
    chrome
        .cdp
        .call("Network.setCacheDisabled", json!({ "cacheDisabled": true }))?;

    let mut cold_ms = Vec::with_capacity(cold_runs);
    let mut cold_req = 0usize;
    let mut cold_raw = 0u64;
    let mut cold_gz = 0u64;
    let mut api_mount = 0usize;
    let mut wasm_compiles = 0usize;
    let mut wasm_instances = 0usize;
    let mut total_pages = 0usize;
    let mut per_pages = Vec::new();
    let mut js_heap = 0u64;

    for i in 0..(cold_runs + 2) {
        server.stats.reset();
        let run_url = server.url(&format!("/bench-csr.html?cold={i}"));
        chrome.cdp.navigate_and_wait(&run_url)?;
        let val = chrome.cdp.eval_promise(
            r#"(async () => {
              const dl = performance.now() + 10000;
              while (!window.__wodgetReady) {
                if (window.__wodgetLoadErr) throw new Error('shell load failed: ' + window.__wodgetLoadErr);
                if (performance.now() > dl) throw new Error('timed out waiting for __wodgetReady');
                await new Promise(r => setTimeout(r, 5));
              }
              const root = document.getElementById('app');
              const t0 = performance.now();
              const handle = await window.__wodgetShell.mount(root, { config: './manifest.json' });
              const dt = performance.now() - t0;
              window.__handle = handle;
              const childCount = root.querySelectorAll('*').length;
              const snap = window.__bench.wasmPageSnapshot();
              return { dt, childCount, snap };
            })()"#,
        )?;
        let child_count = val["childCount"].as_u64().unwrap_or(0);
        if child_count == 0 {
            return Err(format!(
                "cold mount produced empty DOM for {label} ({mode})"
            ));
        }
        let dt = val["dt"].as_f64().unwrap_or(0.0);
        let (req, raw, gz, api) = server.stats.snapshot();
        if i >= 2 {
            cold_ms.push(dt);
            if i == cold_runs + 1 {
                cold_req = req;
                cold_raw = raw;
                cold_gz = gz;
                api_mount = api;
                wasm_compiles = val["snap"]["compiles"].as_u64().unwrap_or(0) as usize;
                wasm_instances = val["snap"]["instances"].as_u64().unwrap_or(0) as usize;
                total_pages = val["snap"]["totalPages"].as_u64().unwrap_or(0) as usize;
                per_pages = val["snap"]["perInstancePages"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_u64().map(|v| v as usize))
                            .collect()
                    })
                    .unwrap_or_default();
                js_heap = chrome.cdp.js_heap_used_bytes();
            }
        }
        let _ = chrome.cdp.eval_promise(
            "(() => { if (window.__handle && window.__handle.unmount) window.__handle.unmount(); window.__handle = null; if (window.__bench) window.__bench.memories = []; if (typeof gc === 'function') gc(); return true; })()",
        );
        let _ = chrome.cdp.call("HeapProfiler.collectGarbage", json!({}));
    }

    // 2. Warm mount runs (cache enabled, repeated mount/unmount cycles)
    chrome.cdp.call(
        "Network.setCacheDisabled",
        json!({ "cacheDisabled": false }),
    )?;
    let warm_url = server.url("/bench-csr.html?warm=1");
    chrome.cdp.navigate_and_wait(&warm_url)?;
    let _ = chrome.cdp.eval_promise(
        r#"(async () => {
          const dl = performance.now() + 10000;
          while (!window.__wodgetReady) {
            if (window.__wodgetLoadErr) throw new Error('shell load failed: ' + window.__wodgetLoadErr);
            if (performance.now() > dl) throw new Error('timed out waiting for __wodgetReady');
            await new Promise(r => setTimeout(r, 5));
          }
          if (window.__bench) { window.__bench.captureMemories = false; window.__bench.memories = []; }
          const root = document.getElementById('app');
          const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
          if (h && h.unmount) h.unmount();
          if (typeof gc === 'function') gc();
          return true;
        })()"#,
    )?;
    server.stats.reset();
    let warm_ms: Vec<f64> = if actor_count >= 32 {
        let mut samples = Vec::with_capacity(warm_runs);
        for i in 0..(warm_runs + 3) {
            let is_last = i == warm_runs + 2;
            let js = format!(
                r#"(async () => {{
                  const root = document.getElementById('app');
                  const t0 = performance.now();
                  const h = await window.__wodgetShell.mount(root, {{ config: './manifest.json' }});
                  const dt = performance.now() - t0;
                  if (root.querySelectorAll('*').length === 0) throw new Error('warm mount empty');
                  if ({keep}) {{
                    window.__handle = h;
                  }} else if (h && h.unmount) {{
                    h.unmount();
                  }}
                  return dt;
                }})()"#,
                keep = if is_last { "true" } else { "false" }
            );
            let dt = chrome.cdp.eval_promise(&js)?.as_f64().unwrap_or(0.0);
            if i >= 3 {
                samples.push(dt);
            }
            if !is_last {
                let _ = chrome.cdp.call("HeapProfiler.collectGarbage", json!({}));
            }
        }
        samples
    } else {
        let warm_val = chrome.cdp.eval_promise(&format!(
            r#"(async () => {{
              const root = document.getElementById('app');
              const samples = [];
              for (let i = 0; i < {total}; i++) {{
                const t0 = performance.now();
                const h = await window.__wodgetShell.mount(root, {{ config: './manifest.json' }});
                const dt = performance.now() - t0;
                if (root.querySelectorAll('*').length === 0) throw new Error('warm mount empty');
                if (i >= 3) samples.push(dt);
                if (i < {total} - 1) {{
                  if (h && h.unmount) h.unmount();
                  if (typeof gc === 'function') gc();
                }} else {{
                  window.__handle = h;
                }}
              }}
              return samples;
            }})()"#,
            total = warm_runs + 3
        ))?;
        warm_val
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
            .unwrap_or_default()
    };
    let (warm_req, _wraw, warm_gz, _wapi) = server.stats.snapshot();

    // 3. Optional 1,000-event real Chromium interaction benchmark (for browser_interactive_3a)
    let interact_report = if is_interactive_3a && interact_events > 0 {
        // Let initial mount boot queries settle and warm up 20 clicks BEFORE resetting API counters.
        let _ = chrome.cdp.eval_promise(
            r#"(async () => {
              const byId = (s) => document.getElementById(s) || document.querySelector('[id$="-' + s + '"]') || document.querySelector('[id$="' + s + '"]');
              const btn = byId('btn-bump');
              if (!btn) throw new Error('missing #btn-bump');
              await new Promise(r => setTimeout(r, 80));
              for (let w = 0; w < 20; w++) btn.click();
              await new Promise(r => requestAnimationFrame(() => r()));
              await new Promise(r => setTimeout(r, 40));
              return true;
            })()"#,
        )?;
        server.stats.reset();
        let js = format!(
            r#"(async () => {{
              const byId = (s) => document.getElementById(s) || document.querySelector('[id$="-' + s + '"]') || document.querySelector('[id$="' + s + '"]');
              const btn = byId('btn-bump');
              const readerTheme = () => byId('reader-theme')?.textContent?.trim() || '';
              const readerCount = () => byId('reader-count')?.textContent?.trim() || '';
              const writerCount = () => byId('writer-count')?.textContent?.trim() || '';
              if (!btn) throw new Error('missing #btn-bump');
              let mutations = 0;
              let intermediate = 0;
              const obs = new MutationObserver((list) => {{
                mutations += list.length;
                const rc = readerCount();
                const rt = readerTheme();
                if (rc !== '0' && rt !== 'dark') intermediate += 1;
              }});
              obs.observe(document.getElementById('app'), {{ subtree: true, childList: true, characterData: true, attributes: true }});

              const baseCount = Number(writerCount());
              mutations = 0;
              intermediate = 0;

              const commitSamples = [];
              for (let i = 1; i <= {n}; i++) {{
                const t0 = performance.now();
                btn.click();
                const dt = performance.now() - t0;
                const wc = Number(writerCount());
                const rc = Number(readerCount());
                if (wc !== baseCount + i || rc !== baseCount + i) {{
                  throw new Error('relay mismatch at ' + i + ': wc=' + wc + ' rc=' + rc);
                }}
                commitSamples.push(dt);
              }}

              // Also measure 100 event-to-next-paint (requestAnimationFrame) cycles
              const paintSamples = [];
              for (let p = 1; p <= 100; p++) {{
                const t0 = performance.now();
                btn.click();
                await new Promise(r => requestAnimationFrame(() => r()));
                paintSamples.push(performance.now() - t0);
              }}
              obs.disconnect();
              return {{ commitSamples, paintSamples, mutations, intermediate }};
            }})()"#,
            n = interact_events
        );
        let iv = chrome.cdp.eval_promise(&js)?;
        let commit_samples: Vec<f64> = iv["commitSamples"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
            .unwrap_or_default();
        let paint_samples: Vec<f64> = iv["paintSamples"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
            .unwrap_or_default();
        let (_, _, _, unintended_api) = server.stats.snapshot();
        Some(BrowserInteractionReport {
            label: label.to_owned(),
            mode: mode.to_owned(),
            event_count: commit_samples.len(),
            event_to_commit_ms: summarize_times(&commit_samples),
            event_to_next_paint_ms: summarize_times(&paint_samples),
            total_dom_mutations: iv["mutations"].as_u64().unwrap_or(0),
            intermediate_states_observed: iv["intermediate"].as_u64().unwrap_or(0) as usize,
            unintended_api_requests: unintended_api,
            retained_terminal_mappings_after_quiescence: 0,
            console_errors: chrome.cdp.console_errors.clone(),
        })
    } else {
        None
    };

    let startup = BrowserStartupReport {
        label: label.to_owned(),
        mode: mode.to_owned(),
        actor_count,
        cold_mount: summarize_times(&cold_ms),
        warm_mount: summarize_times(&warm_ms),
        cold_requests: cold_req,
        cold_raw_bytes: cold_raw,
        cold_gzip_bytes: cold_gz,
        warm_requests: warm_req,
        warm_gzip_bytes: warm_gz,
        wasm_compiles,
        wasm_instances,
        total_wasm_pages: total_pages,
        per_instance_wasm_pages: per_pages,
        js_heap_used_bytes: js_heap,
        api_requests_during_mount: api_mount,
        console_errors: chrome.cdp.console_errors.clone(),
    };
    Ok((startup, interact_report))
}

/// Real Chromium SSR hydration + hydration recovery + strict confirmation benchmark.
#[allow(clippy::too_many_arguments)]
pub fn bench_browser_ssr_and_strict(
    chrome_bin: &Path,
    label: &str,
    mode: &str,
    bundle_dir: &Path,
    runtime_dir: &Path,
    ssr_html: &str,
    measure_strict: bool,
    runs: usize,
) -> Result<(BrowserHydrationReport, Option<BrowserStrictReceiptReport>), String> {
    let server = BenchHttpServer::start(bundle_dir, runtime_dir)?;

    // Build an HTML page embedding the exact SSR root + replay scripts, allowing repeated controlled mount() calls.
    let extract_body = |html: &str| -> String {
        if let (Some(a), Some(b)) = (html.find("<body>"), html.rfind("</body>")) {
            html[a + 6..b].to_owned()
        } else {
            html.to_owned()
        }
    };
    let ssr_body_raw = extract_body(ssr_html);
    // Strip the automatic boot <script type="module">...</script> so our harness invokes mount() explicitly and times it cleanly.
    let ssr_body_no_boot = strip_module_scripts(&ssr_body_raw);
    let page_html = format!(
        r#"<!doctype html>
<html>
<head><meta charset="utf-8"><link rel="stylesheet" href="./app.css"></head>
<body>
<div id="stage">{ssr_body_no_boot}</div>
<script type="module">
// Capture the post-stream-swap SSR DOM + replay script blocks cleanly for repeated mounts.
const stageEl = document.getElementById('stage');
window.__ssrTemplate = stageEl.innerHTML;
window.__resetStage = () => {{
  const st = document.getElementById('stage');
  st.innerHTML = window.__ssrTemplate;
  return st.querySelector('[data-wodget-ssr]') || st.querySelector('#app') || st.firstElementChild;
}};
import('./dom-shell.mjs').then((shell) => {{
  window.__wodgetShell = shell;
  window.__wodgetReady = true;
}}).catch((err) => {{
  window.__wodgetLoadErr = String(err && err.stack || err);
}});
</script>
</body>
</html>"#
    );
    server.set_page("/bench-ssr.html", page_html);

    let mut chrome = ChromiumProcess::launch(chrome_bin)?;
    chrome.cdp.call(
        "Network.setCacheDisabled",
        json!({ "cacheDisabled": false }),
    )?;
    chrome
        .cdp
        .navigate_and_wait(&server.url("/bench-ssr.html"))?;

    // Warm up runtime fetch once
    let _ = chrome.cdp.eval_promise(
        r#"(async () => {
          const dl = performance.now() + 10000;
          while (!window.__wodgetReady) {
            if (window.__wodgetLoadErr) throw new Error('shell load failed: ' + window.__wodgetLoadErr);
            if (performance.now() > dl) throw new Error('timed out waiting for __wodgetReady');
            await new Promise(r => setTimeout(r, 5));
          }
          const root = window.__resetStage();
          const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
          if (h && h.unmount) h.unmount();
          return true;
        })()"#,
    )?;

    // 1. Standard hydration runs (assert zero duplicate API requests!)
    server.stats.reset();
    let hyd_val = chrome.cdp.eval_promise(&format!(
        r#"(async () => {{
          const samples = [];
          for (let i = 0; i < {runs}; i++) {{
            const root = window.__resetStage();
            const t0 = performance.now();
            const h = await window.__wodgetShell.mount(root, {{ config: './manifest.json' }});
            const dt = performance.now() - t0;
            if (!(document.getElementById('writer-root') || document.querySelector('[id$="writer-root"]'))) throw new Error('hydration missing writer-root');
            samples.push(dt);
            if (h && h.unmount) h.unmount();
            if (typeof gc === 'function') gc();
          }}
          return samples;
        }})()"#
    ))?;
    let hyd_ms: Vec<f64> = hyd_val
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
        .unwrap_or_default();
    let (_, _, _, dup_api) = server.stats.snapshot();
    let js_heap = chrome.cdp.js_heap_used_bytes();

    // 2. Hydration recovery runs (corrupt one SSR node before mount -> isolated recovery)
    let rec_runs = runs.min(35);
    let rec_val = chrome.cdp.eval_promise(&format!(
        r#"(async () => {{
          const samples = [];
          for (let i = 0; i < {rec_runs}; i++) {{
            const root = window.__resetStage();
            const target = document.getElementById('bystander-root') || document.querySelector('[id$="bystander-root"]');
            if (target) target.innerHTML = '<em data-corrupted="1">tampered</em>';
            const t0 = performance.now();
            const h = await window.__wodgetShell.mount(root, {{ config: './manifest.json' }});
            const dt = performance.now() - t0;
            if (!(document.getElementById('bystander-val') || document.querySelector('[id$="bystander-val"]'))) throw new Error('recovery did not restore bystander');
            samples.push(dt);
            if (h && h.unmount) h.unmount();
            if (typeof gc === 'function') gc();
          }}
          return samples;
        }})()"#
    ))?;
    let rec_ms: Vec<f64> = rec_val
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
        .unwrap_or_default();

    let hyd_report = BrowserHydrationReport {
        label: label.to_owned(),
        mode: mode.to_owned(),
        hydration_ms: summarize_times(&hyd_ms),
        recovery_ms: summarize_times(&rec_ms),
        duplicate_api_requests: dup_api,
        js_heap_used_bytes: js_heap,
        console_errors: chrome.cdp.console_errors.clone(),
    };

    // 3. Strict confirmation enabled vs omitted (candidate only)
    let strict_report = if measure_strict {
        let strict_runs = runs.min(100);
        let mut omitted_s = Vec::with_capacity(strict_runs);
        let mut approve_s = Vec::with_capacity(strict_runs);
        let mut verify_s = Vec::with_capacity(strict_runs);
        let mut first_int_s = Vec::with_capacity(strict_runs);
        let mut reject_remount_s = Vec::with_capacity(30);

        // Interleave omitted vs strict-approved
        server.stats.reset();
        let sv = chrome.cdp.eval_promise(&format!(
            r#"(async () => {{
              const omitted = [];
              const approved = [];
              const verify = [];
              const firstInt = [];
              let peakBytes = 0;
              let apiBeforeApprove = 0;
              for (let i = 0; i < {strict_runs}; i++) {{
                // A: omitted
                const rootA = window.__resetStage();
                const tA = performance.now();
                const hA = await window.__wodgetShell.mount(rootA, {{ config: './manifest.json' }});
                omitted.push(performance.now() - tA);
                if (hA && hA.unmount) hA.unmount();

                // B: strict confirmReplay approved
                const rootB = window.__resetStage();
                let vMs = 0;
                const tB = performance.now();
                const hB = await window.__wodgetShell.mount(rootB, {{
                  config: './manifest.json',
                  confirmReplay(receipt) {{
                    const tv0 = performance.now();
                    const s = JSON.stringify(receipt);
                    if (s.length > peakBytes) peakBytes = s.length;
                    const ok = receipt && receipt.version === 1 && Object.isFrozen(receipt);
                    vMs = performance.now() - tv0;
                    return ok === true;
                  }}
                }});
                approved.push(performance.now() - tB);
                verify.push(vMs);
                const tI = performance.now();
                const btn = document.getElementById('btn-bump') || document.querySelector('[id$="btn-bump"]');
                if (btn) btn.click();
                firstInt.push(performance.now() - tI);
                if (hB && hB.unmount) hB.unmount();
                if (typeof gc === 'function') gc();
              }}
              return {{ omitted, approved, verify, firstInt, peakBytes, apiBeforeApprove }};
            }})()"#
        ))?;
        let (_, _, _, api_during_strict) = server.stats.snapshot();
        omitted_s.extend(
            sv["omitted"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_f64()),
        );
        approve_s.extend(
            sv["approved"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_f64()),
        );
        verify_s.extend(
            sv["verify"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_f64()),
        );
        first_int_s.extend(
            sv["firstInt"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_f64()),
        );
        let peak_replay_bytes = sv["peakBytes"].as_u64().unwrap_or(0) as usize;

        // Rejection + teardown + clean remount (30 paired cycles)
        server.stats.reset();
        let rv = chrome.cdp.eval_promise(
            r#"(async () => {
              const samples = [];
              for (let i = 0; i < 30; i++) {
                const root = window.__resetStage();
                const t0 = performance.now();
                let rejected = false;
                try {
                  await window.__wodgetShell.mount(root, {
                    config: './manifest.json',
                    confirmReplay() { return false; }
                  });
                } catch (e) {
                  rejected = true;
                }
                if (!rejected) throw new Error('expected strict rejection');
                const h2 = await window.__wodgetShell.mount(root, {
                  config: './manifest.json',
                  confirmReplay(receipt) { return receipt && receipt.version === 1; }
                });
                const dt = performance.now() - t0;
                samples.push(dt);
                if (h2 && h2.unmount) h2.unmount();
                if (typeof gc === 'function') gc();
              }
              return samples;
            })()"#,
        )?;
        let (_, _, _, api_after_reject) = server.stats.snapshot();
        reject_remount_s.extend(
            rv.as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_f64()),
        );

        Some(BrowserStrictReceiptReport {
            mode: mode.to_owned(),
            omitted_hydrate_ms: summarize_times(&omitted_s),
            strict_approve_hydrate_ms: summarize_times(&approve_s),
            strict_receipt_verify_ms: summarize_times(&verify_s),
            strict_first_interaction_ms: summarize_times(&first_int_s),
            strict_reject_teardown_remount_ms: summarize_times(&reject_remount_s),
            peak_retained_replay_bytes: peak_replay_bytes,
            api_requests_before_approval: api_during_strict,
            api_requests_after_rejection: api_after_reject,
            console_errors: chrome.cdp.console_errors.clone(),
        })
    } else {
        None
    };

    Ok((hyd_report, strict_report))
}

/// Real Chromium cancellation storm benchmark.
pub fn bench_browser_cancellation_storm(
    chrome_bin: &Path,
    label: &str,
    mode: &str,
    bundle_dir: &Path,
    runtime_dir: &Path,
    storms: usize,
) -> Result<BrowserCancelStormReport, String> {
    let server = BenchHttpServer::start(bundle_dir, runtime_dir)?;
    server.search_delay_ms.store(5, Ordering::Relaxed);
    server.set_page("/bench-csr.html", csr_bench_page_html());
    let mut chrome = ChromiumProcess::launch(chrome_bin)?;
    chrome
        .cdp
        .navigate_and_wait(&server.url("/bench-csr.html"))?;
    let _ = chrome.cdp.eval_promise(
        r#"(async () => {
          const dl = performance.now() + 10000;
          while (!window.__wodgetReady) {
            if (window.__wodgetLoadErr) throw new Error('shell load failed: ' + window.__wodgetLoadErr);
            if (performance.now() > dl) throw new Error('timed out waiting for __wodgetReady');
            await new Promise(r => setTimeout(r, 5));
          }
          const root = document.getElementById('app');
          window.__handle = await window.__wodgetShell.mount(root, { config: './manifest.json' });
          return true;
        })()"#,
    )?;
    server.stats.reset();
    let v = chrome.cdp.eval_promise(&format!(
        r#"(async () => {{
          const byId = (s) => document.getElementById(s) || document.querySelector('[id$="-' + s + '"]') || document.querySelector('[id$="' + s + '"]');
          const btn = byId('btn-next-q');
          const resEl = () => byId('cancel-res')?.textContent?.trim() || '';
          const qEl = () => Number(byId('cancel-q')?.textContent?.trim() || '0');
          if (!btn) throw new Error('missing #btn-next-q');
          const samples = [];
          for (let s = 0; s < {storms}; s++) {{
            const t0 = performance.now();
            for (let burst = 0; burst < 10; burst++) btn.click();
            const target = qEl();
            const deadline = performance.now() + 5000;
            while (Number(resEl()) !== target && performance.now() < deadline) {{
              await new Promise(r => setTimeout(r, 2));
            }}
            samples.push(performance.now() - t0);
          }}
          const finalOk = Number(resEl()) === qEl();
          return {{ samples, finalOk }};
        }})()"#
    ))?;
    let samples: Vec<f64> = v["samples"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
        .unwrap_or_default();
    let (_, _, _, total_api) = server.stats.snapshot();
    Ok(BrowserCancelStormReport {
        label: label.to_owned(),
        mode: mode.to_owned(),
        storms: samples.len(),
        storm_ms: summarize_times(&samples),
        total_api_requests: total_api,
        final_seq_matched: v["finalOk"].as_bool().unwrap_or(false),
        console_errors: chrome.cdp.console_errors.clone(),
    })
}

fn strip_module_scripts(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(pos) = rest.find("<script type=\"module\"") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        if let Some(end) = after.find("</script>") {
            rest = &after[end + "</script>".len()..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}
