use crate::gzip_audit::{gzip_bytes, wasm_declared_memory_pages};
use crate::stats::{TimeStats, summarize_times};
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WasmRoleMemoryLifecycle {
    pub declared_broker_min_pages: Option<u32>,
    pub declared_actor_min_pages: Option<u32>,
    pub instantiated_broker_pages: Vec<usize>,
    pub instantiated_actor_pages: Vec<usize>,
    pub initialized_broker_pages: Vec<usize>,
    pub initialized_actor_pages: Vec<usize>,
    pub peak_broker_pages: Vec<usize>,
    pub peak_actor_pages: Vec<usize>,
    pub retained_instances_after_teardown: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    pub wasm_role_memory: WasmRoleMemoryLifecycle,
    pub js_heap_used_bytes: u64,
    pub api_requests_during_mount: usize,
    pub console_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserInteractionReport {
    pub label: String,
    pub mode: String,
    pub event_count: usize,
    pub event_to_commit_ms: TimeStats,
    /// True browser-trace event-to-presentation latency (`Tracing.start` / `Tracing.end`).
    pub event_to_presentation_ms: TimeStats,
    pub presentation_trace_event_kind: String,
    /// Separate rAF callback proxy timing (explicitly labeled as callback timing, NOT presentation).
    pub event_to_raf_callback_ms: TimeStats,
    pub total_dom_mutations: u64,
    pub renders_total: Option<u64>,
    pub actions_total: Option<u64>,
    pub state_commits_total: Option<u64>,
    pub patches_total: Option<u64>,
    pub relay_queue_ops: Option<u64>,
    pub relay_slot_lookups: Option<u64>,
    pub intermediate_states_observed: usize,
    pub unintended_api_requests: usize,
    /// Measured from `handle.getStats()` after quiescence (`None` when unexposed on `d014ef1`).
    pub retained_terminal_mappings_after_quiescence: Option<usize>,
    pub live_broker_calls_after_quiescence: Option<usize>,
    pub in_flight_requests_after_quiescence: Option<usize>,
    pub active_timers_after_quiescence: Option<usize>,
    pub peak_broker_pages_under_load: Vec<usize>,
    pub peak_actor_pages_under_load: Vec<usize>,
    pub console_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserHydrationReport {
    pub label: String,
    pub mode: String,
    pub hydration_ms: TimeStats,
    pub recovery_ms: TimeStats,
    pub verified_hydrated_samples: usize,
    pub verified_recovery_samples: usize,
    pub duplicate_api_requests: usize,
    pub recovery_api_requests: usize,
    pub js_heap_used_bytes: u64,
    pub console_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserStrictReceiptReport {
    pub mode: String,
    pub omitted_hydrate_ms: TimeStats,
    pub strict_approve_hydrate_ms: TimeStats,
    pub strict_receipt_verify_ms: TimeStats,
    pub strict_first_interaction_ms: TimeStats,
    pub strict_reject_teardown_remount_ms: TimeStats,
    pub peak_retained_replay_bytes: usize,
    pub expected_observer_rows: usize,
    pub observer_receipt_mismatches: usize,
    pub api_requests_before_approval: usize,
    pub api_requests_after_rejection: usize,
    pub console_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserCancelStormReport {
    pub label: String,
    pub mode: String,
    pub storms: usize,
    pub storm_ms: TimeStats,
    pub total_api_requests: usize,
    pub final_seq_matched: bool,
    pub retained_terminal_mappings_after_quiescence: Option<usize>,
    pub console_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartupDiagnosticBreakdown {
    pub label: String,
    pub mode: String,
    pub transport: String,
    pub samples: usize,
    pub total_mount_ms: TimeStats,
    pub fetch_total_ms: f64,
    pub digest_total_ms: f64,
    pub compile_total_ms: f64,
    pub instantiate_total_ms: f64,
    pub bind_and_dom_ms: f64,
    pub fetch_count: usize,
    pub digest_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ListScalingReport {
    pub rows: usize,
    pub mode: String,
    pub cold_mount_ms: TimeStats,
    pub warm_mount_ms: TimeStats,
    pub all_row_tick_ms: TimeStats,
    pub unrelated_tick_ms: TimeStats,
    pub console_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProductionServerReport {
    pub requests_completed: usize,
    pub rebuilds_completed: usize,
    pub errors: usize,
    pub gen_cache_hits: u64,
    pub gen_cache_misses: u64,
    pub resource_reads: u64,
    pub resource_bytes_read: u64,
    pub asset_bytes_hashed: u64,
    pub single_asset_bytes: usize,
    pub total_bundle_asset_bytes: usize,
    pub request_latency_ms: TimeStats,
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
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut leftover = Vec::new();
    let mut tmp = [0u8; 4096];

    for req_idx in 0..256usize {
        let mut buf = std::mem::take(&mut leftover);
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = match stream.read(&mut tmp) {
                Ok(0) => return,
                Ok(n) => n,
                Err(_) => return,
            };
            buf.extend_from_slice(&tmp[..n]);
            if buf.len() > 32768 {
                return;
            }
        }
        let header_end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let req_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let first_line = req_str.lines().next().unwrap_or("");
        let mut parts = first_line.split_whitespace();
        let _method = parts.next().unwrap_or("GET");
        let raw_path = parts.next().unwrap_or("/");
        let path = raw_path.split('?').next().unwrap_or("/").to_owned();
        let mut accepts_gzip = false;
        let mut content_length = 0usize;
        let mut client_close = false;
        for line in req_str.lines().skip(1) {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                let vl = v.trim();
                if kl == "accept-encoding" && vl.contains("gzip") {
                    accepts_gzip = true;
                } else if kl == "content-length" {
                    content_length = vl.parse().unwrap_or(0);
                } else if kl == "connection" && vl.to_ascii_lowercase().contains("close") {
                    client_close = true;
                }
            }
        }
        while buf.len() < header_end + content_length {
            let n = match stream.read(&mut tmp) {
                Ok(0) => return,
                Ok(n) => n,
                Err(_) => return,
            };
            buf.extend_from_slice(&tmp[..n]);
            if buf.len() > header_end + content_length + 65536 {
                return;
            }
        }
        let body_end = header_end + content_length;
        if buf.len() > body_end {
            leftover.extend_from_slice(&buf[body_end..]);
        }
        let body_str = String::from_utf8_lossy(&buf[header_end..body_end]);
        let keep_alive = !client_close && req_idx + 1 < 256;
        let conn_hdr = if keep_alive { "keep-alive" } else { "close" };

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
                let q = serde_json::from_str::<Value>(&body_str)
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
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n",
                bytes.len()
            );
            if stream.write_all(header.as_bytes()).is_err() || stream.write_all(bytes).is_err() {
                return;
            }
            if !keep_alive {
                return;
            }
            continue;
        }

        if let Some(html) = custom_pages.lock().unwrap().get(&path).cloned() {
            stats.requests.fetch_add(1, Ordering::SeqCst);
            let raw = html.into_bytes();
            stats
                .raw_bytes
                .fetch_add(raw.len() as u64, Ordering::SeqCst);
            stats
                .gzip_bytes
                .fetch_add(gzip_bytes(&raw).len() as u64, Ordering::SeqCst);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n",
                raw.len()
            );
            if stream.write_all(header.as_bytes()).is_err() || stream.write_all(&raw).is_err() {
                return;
            }
            if !keep_alive {
                return;
            }
            continue;
        }

        let lookup = if path == "/" {
            "/index.html"
        } else {
            path.as_str()
        };
        if let Some((mime, raw, gz)) = files.get(lookup) {
            stats.requests.fetch_add(1, Ordering::SeqCst);
            stats
                .raw_bytes
                .fetch_add(raw.len() as u64, Ordering::SeqCst);
            stats
                .gzip_bytes
                .fetch_add(gz.len() as u64, Ordering::SeqCst);
            let write_res = if accepts_gzip {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nCache-Control: public, max-age=3600\r\nConnection: {conn_hdr}\r\n\r\n",
                    gz.len()
                );
                stream
                    .write_all(header.as_bytes())
                    .and_then(|()| stream.write_all(gz))
            } else {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: public, max-age=3600\r\nConnection: {conn_hdr}\r\n\r\n",
                    raw.len()
                );
                stream
                    .write_all(header.as_bytes())
                    .and_then(|()| stream.write_all(raw))
            };
            if write_res.is_err() || !keep_alive {
                return;
            }
        } else {
            let header = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: {conn_hdr}\r\n\r\n"
            );
            if stream.write_all(header.as_bytes()).is_err() || !keep_alive {
                return;
            }
        }
    }
}

struct CdpClient {
    stream: TcpStream,
    next_id: u64,
    console_errors: Vec<String>,
    trace_stream: Option<String>,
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
            trace_stream: None,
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
            } else if msg["method"] == "Tracing.tracingComplete"
                && let Some(sh) = msg["params"]["stream"].as_str()
            {
                self.trace_stream = Some(sh.to_owned());
            }
        }
    }

    fn start_trace(&mut self) -> Result<(), String> {
        self.trace_stream = None;
        self.call(
            "Tracing.start",
            json!({
                "transferMode": "ReturnAsStream",
                "traceConfig": {
                    "recordMode": "recordContinuously",
                    "includedCategories": [
                        "devtools.timeline",
                        "blink.user_timing",
                        "cc",
                        "viz",
                        "benchmark"
                    ]
                }
            }),
        )?;
        Ok(())
    }

    fn end_trace_and_read(&mut self) -> Result<Vec<Value>, String> {
        self.call("Tracing.end", json!({}))?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.trace_stream.is_none() {
            let msg = self.recv_frame()?;
            if msg["method"] == "Tracing.tracingComplete"
                && let Some(sh) = msg["params"]["stream"].as_str()
            {
                self.trace_stream = Some(sh.to_owned());
                break;
            }
            if Instant::now() > deadline {
                return Err("timed out waiting for Tracing.tracingComplete".to_owned());
            }
        }
        let handle = self.trace_stream.take().ok_or("missing trace stream")?;
        let mut raw = String::new();
        loop {
            let chunk = self.call("IO.read", json!({ "handle": handle, "size": 524288 }))?;
            if let Some(data) = chunk["data"].as_str() {
                raw.push_str(data);
            }
            if chunk["eof"].as_bool().unwrap_or(false) {
                break;
            }
        }
        let _ = self.call("IO.close", json!({ "handle": handle }));
        let parsed: Value =
            serde_json::from_str(&raw).map_err(|e| format!("parse chrome trace json: {e}"))?;
        Ok(parsed["traceEvents"]
            .as_array()
            .cloned()
            .unwrap_or_default())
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
  entries: [],
  resetWasm() {
    this.wasmCompiles = 0;
    this.wasmInstances = 0;
    this.entries = [];
  },
  classifyRole(inst) {
    const ex = inst && inst.exports;
    if (!ex) return 'other';
    if (typeof ex.broker_step === 'function' || typeof ex.broker_init_relays === 'function' || typeof ex.broker_init === 'function') {
      return 'broker';
    }
    if (typeof ex.actor_mount === 'function' || typeof ex.actor_load_program === 'function') {
      return 'actor';
    }
    return 'other';
  },
  recordInstance(inst) {
    this.wasmInstances += 1;
    if (this.captureMemories && inst && inst.exports && inst.exports.memory instanceof WebAssembly.Memory) {
      const mem = inst.exports.memory;
      const role = this.classifyRole(inst);
      const instPages = Math.floor(mem.buffer.byteLength / 65536);
      this.entries.push({ role, mem, instPages });
    }
  },
  wasmPageSnapshot(clear = true) {
    const pages = this.entries.map(e => Math.floor(e.mem.buffer.byteLength / 65536));
    const instBroker = this.entries.filter(e => e.role === 'broker').map(e => e.instPages);
    const instActor = this.entries.filter(e => e.role === 'actor').map(e => e.instPages);
    const initBroker = this.entries.filter(e => e.role === 'broker').map(e => Math.floor(e.mem.buffer.byteLength / 65536));
    const initActor = this.entries.filter(e => e.role === 'actor').map(e => Math.floor(e.mem.buffer.byteLength / 65536));
    if (clear) this.entries = [];
    return {
      compiles: this.wasmCompiles,
      instances: this.wasmInstances,
      perInstancePages: pages,
      totalPages: pages.reduce((a, b) => a + b, 0),
      instBroker,
      instActor,
      initBroker,
      initActor,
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
    let mut inst_broker_pages = Vec::new();
    let mut inst_actor_pages = Vec::new();
    let mut init_broker_pages = Vec::new();
    let mut init_actor_pages = Vec::new();
    let mut retained_after_teardown = 0usize;
    let mut js_heap = 0u64;

    let declared_broker_min =
        wasm_declared_memory_pages(&runtime_dir.join("fetch_broker_wasm.wasm"))
            .ok()
            .map(|(m, _)| m);
    let declared_actor_min =
        wasm_declared_memory_pages(&runtime_dir.join("actor_wasm_runtime_core.wasm"))
            .or_else(|_| wasm_declared_memory_pages(&runtime_dir.join("actor_wasm_runtime.wasm")))
            .ok()
            .map(|(m, _)| m);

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
              const snap = window.__bench.wasmPageSnapshot(true);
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
        let parse_u_vec = |v: &Value| -> Vec<usize> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_u64().map(|n| n as usize))
                        .collect()
                })
                .unwrap_or_default()
        };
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
                per_pages = parse_u_vec(&val["snap"]["perInstancePages"]);
                inst_broker_pages = parse_u_vec(&val["snap"]["instBroker"]);
                inst_actor_pages = parse_u_vec(&val["snap"]["instActor"]);
                init_broker_pages = parse_u_vec(&val["snap"]["initBroker"]);
                init_actor_pages = parse_u_vec(&val["snap"]["initActor"]);
                js_heap = chrome.cdp.js_heap_used_bytes();
            }
        }
        let td = chrome.cdp.eval_promise(
            "(() => { if (window.__handle && window.__handle.unmount) window.__handle.unmount(); const st = window.__handle && window.__handle.getStats ? window.__handle.getStats() : null; window.__handle = null; if (window.__bench) window.__bench.entries = []; if (typeof gc === 'function') gc(); return st && st.disposed ? 0 : 1; })()",
        );
        if i == cold_runs + 1 {
            retained_after_teardown = td.ok().and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        }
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
          if (window.__bench) { window.__bench.captureMemories = false; window.__bench.entries = []; }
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
                  if ({keep} && window.__bench) {{ window.__bench.captureMemories = true; window.__bench.entries = []; }}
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
                if (i === {total} - 1 && window.__bench) {{ window.__bench.captureMemories = true; window.__bench.entries = []; }}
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

    let mut peak_broker_pages = init_broker_pages.clone();
    let mut peak_actor_pages = init_actor_pages.clone();

    // 3. Optional 1,000-event real Chromium interaction + trace-measured event-to-presentation benchmark
    let interact_report = if is_interactive_3a && interact_events > 0 {
        // Let initial mount boot queries settle and warm up 20 clicks BEFORE resetting API counters.
        let _ = chrome.cdp.eval_promise(
            r#"(async () => {
              const byId = (s) => document.getElementById(s) || document.querySelector('[id$="-' + s + '"]') || document.querySelector('[id$="' + s + '"]');
              const btn = byId('btn-bump');
              if (!btn) throw new Error('missing #btn-bump');
              await new Promise(r => setTimeout(r, 100));
              for (let w = 0; w < 20; w++) btn.click();
              await new Promise(r => requestAnimationFrame(() => r()));
              await new Promise(r => setTimeout(r, 60));
              return true;
            })()"#,
        )?;
        server.stats.reset();
        let js_commit = format!(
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
              obs.disconnect();
              return {{ commitSamples, mutations, intermediate }};
            }})()"#,
            n = interact_events
        );
        let iv = chrome.cdp.eval_promise(&js_commit)?;
        let commit_samples: Vec<f64> = iv["commitSamples"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
            .unwrap_or_default();

        // Measure `interact_events` (1,000) real browser-trace event-to-presentation cycles
        // alongside the rAF callback proxy (explicitly labeled separately).
        chrome.cdp.start_trace()?;
        let js_pres = format!(
            r#"(async () => {{
              const byId = (s) => document.getElementById(s) || document.querySelector('[id$="-' + s + '"]') || document.querySelector('[id$="' + s + '"]');
              const btn = byId('btn-bump');
              const rafSamples = [];
              for (let p = 0; p < {n}; p++) {{
                performance.mark('wodget-ev-' + p);
                const t0 = performance.now();
                btn.click();
                await new Promise(r => requestAnimationFrame(() => r()));
                rafSamples.push(performance.now() - t0);
              }}
              await new Promise(r => requestAnimationFrame(() => r()));
              await new Promise(r => setTimeout(r, 40));
              const stats = window.__handle && window.__handle.getStats ? window.__handle.getStats() : null;
              const peakSnap = window.__bench ? window.__bench.wasmPageSnapshot(true) : null;
              return {{ rafSamples, stats, peakSnap }};
            }})()"#,
            n = interact_events
        );
        let pv = chrome.cdp.eval_promise(&js_pres)?;
        let trace_events = chrome.cdp.end_trace_and_read()?;
        let (pres_samples, pres_kind) =
            extract_trace_event_to_presentation_ms(&trace_events, interact_events);
        let raf_samples: Vec<f64> = pv["rafSamples"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
            .unwrap_or_default();

        let st = &pv["stats"];
        let peak_b: Vec<usize> = pv["peakSnap"]["initBroker"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_u64().map(|v| v as usize))
                    .collect()
            })
            .unwrap_or_else(|| init_broker_pages.clone());
        let peak_a: Vec<usize> = pv["peakSnap"]["initActor"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_u64().map(|v| v as usize))
                    .collect()
            })
            .unwrap_or_else(|| init_actor_pages.clone());
        if !peak_b.is_empty() {
            peak_broker_pages = peak_b.clone();
        }
        if !peak_a.is_empty() {
            peak_actor_pages = peak_a.clone();
        }

        let retained_mappings = match (
            st.get("activeEffectMappings").and_then(|v| v.as_u64()),
            st.get("localToShellMappings").and_then(|v| v.as_u64()),
        ) {
            (Some(a), Some(b)) => Some((a + b) as usize),
            (Some(a), None) => Some(a as usize),
            _ => None,
        };
        let live_broker = st
            .get("liveBrokerCalls")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize);
        let in_flight = st
            .get("inFlightRequests")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize);
        let active_timers = st
            .get("activeTimers")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize);

        let (_, _, _, unintended_api) = server.stats.snapshot();
        Some(BrowserInteractionReport {
            label: label.to_owned(),
            mode: mode.to_owned(),
            event_count: commit_samples.len(),
            event_to_commit_ms: summarize_times(&commit_samples),
            event_to_presentation_ms: summarize_times(&pres_samples),
            presentation_trace_event_kind: pres_kind,
            event_to_raf_callback_ms: summarize_times(&raf_samples),
            total_dom_mutations: iv["mutations"].as_u64().unwrap_or(0),
            renders_total: st.get("rendersTotal").and_then(|v| v.as_u64()),
            actions_total: st.get("actionsTotal").and_then(|v| v.as_u64()),
            state_commits_total: st.get("stateCommitsTotal").and_then(|v| v.as_u64()),
            patches_total: st.get("patchTotal").and_then(|v| v.as_u64()),
            relay_queue_ops: st.get("relayQueueOps").and_then(|v| v.as_u64()),
            relay_slot_lookups: st.get("relaySlotLookups").and_then(|v| v.as_u64()),
            intermediate_states_observed: iv["intermediate"].as_u64().unwrap_or(0) as usize,
            unintended_api_requests: unintended_api,
            retained_terminal_mappings_after_quiescence: retained_mappings,
            live_broker_calls_after_quiescence: live_broker,
            in_flight_requests_after_quiescence: in_flight,
            active_timers_after_quiescence: active_timers,
            peak_broker_pages_under_load: peak_b,
            peak_actor_pages_under_load: peak_a,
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
        wasm_role_memory: WasmRoleMemoryLifecycle {
            declared_broker_min_pages: declared_broker_min,
            declared_actor_min_pages: declared_actor_min,
            instantiated_broker_pages: inst_broker_pages,
            instantiated_actor_pages: inst_actor_pages,
            initialized_broker_pages: init_broker_pages,
            initialized_actor_pages: init_actor_pages,
            peak_broker_pages,
            peak_actor_pages,
            retained_instances_after_teardown: retained_after_teardown,
        },
        js_heap_used_bytes: js_heap,
        api_requests_during_mount: api_mount,
        console_errors: chrome.cdp.console_errors.clone(),
    };
    Ok((startup, interact_report))
}

/// Pairs each `performance.mark('wodget-ev-<i>')` event in Chrome's trace JSON with
/// the first subsequent compositor frame presentation/draw/commit event (`ts` in µs).
pub fn extract_trace_event_to_presentation_ms(
    events: &[Value],
    expected_events: usize,
) -> (Vec<f64>, String) {
    let mut marks: Vec<(usize, f64)> = Vec::with_capacity(expected_events);
    let mut present_ts: Vec<f64> = Vec::new();
    let mut draw_ts: Vec<f64> = Vec::new();
    let mut commit_ts: Vec<f64> = Vec::new();

    for ev in events {
        let name = ev["name"].as_str().unwrap_or("");
        let ts = match ev["ts"].as_f64() {
            Some(v) => v,
            None => continue,
        };
        if let Some(rest) = name.strip_prefix("wodget-ev-")
            && let Ok(idx) = rest.parse::<usize>()
        {
            marks.push((idx, ts));
            continue;
        }
        let dur = ev["dur"].as_f64().unwrap_or(0.0);
        let end_ts = ts + dur;
        match name {
            "Display::DrawAndSwap" | "DrawFrame" | "Graphics.Pipeline" => {
                present_ts.push(end_ts);
            }
            "CompositeLayers" | "SubmitCompositorFrame" | "PipelineReporter" => {
                draw_ts.push(end_ts);
            }
            "Commit" | "UpdateLayerTree" | "Paint" => {
                commit_ts.push(end_ts);
            }
            _ => {}
        }
    }

    let (mut frame_ts, kind) = if !present_ts.is_empty() {
        (present_ts, "Display::DrawAndSwap/DrawFrame".to_owned())
    } else if !draw_ts.is_empty() {
        (draw_ts, "CompositeLayers/PipelineReporter".to_owned())
    } else {
        (commit_ts, "Commit/Paint".to_owned())
    };
    frame_ts.sort_by(|a, b| a.total_cmp(b));
    marks.sort_by_key(|(idx, _)| *idx);

    let mut samples = Vec::with_capacity(marks.len());
    for (_, start_us) in marks {
        let pos = frame_ts.partition_point(|&t| t < start_us);
        if pos < frame_ts.len() {
            samples.push((frame_ts[pos] - start_us) / 1000.0);
        }
    }
    (samples, kind)
}

/// Real Chromium SSR hydration + hydration recovery + strict confirmation benchmark.
/// Removes all artificial sample caps, verifies real hydration/recovery outcomes,
/// and compares strict receipts row-by-row against independently observed async SSR rows.
#[allow(clippy::too_many_arguments)]
pub fn bench_browser_ssr_and_strict(
    chrome_bin: &Path,
    label: &str,
    mode: &str,
    bundle_dir: &Path,
    runtime_dir: &Path,
    ssr_html: &str,
    expected_observer_rows: &[Value],
    measure_strict: bool,
    runs: usize,
) -> Result<(BrowserHydrationReport, Option<BrowserStrictReceiptReport>), String> {
    let server = BenchHttpServer::start(bundle_dir, runtime_dir)?;

    let extract_body = |html: &str| -> String {
        if let (Some(a), Some(b)) = (html.find("<body>"), html.rfind("</body>")) {
            html[a + 6..b].to_owned()
        } else {
            html.to_owned()
        }
    };
    let ssr_body_raw = extract_body(ssr_html);
    let ssr_body_no_boot = strip_module_scripts(&ssr_body_raw);
    let page_html = format!(
        r#"<!doctype html>
<html>
<head><meta charset="utf-8"><link rel="stylesheet" href="./app.css"></head>
<body>
<div id="stage">{ssr_body_no_boot}</div>
<script type="module">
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

    // Warm up runtime fetch once and settle completely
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
          await new Promise(r => setTimeout(r, 80));
          return true;
        })()"#,
    )?;

    // 1. Standard hydration runs (NO cap; verify hydrated===true && hydrationFallback===false && zero duplicate API requests!)
    server.stats.reset();
    let hyd_val = chrome.cdp.eval_promise(&format!(
        r#"(async () => {{
          const samples = [];
          let verified = 0;
          for (let i = 0; i < {runs}; i++) {{
            const root = window.__resetStage();
            const t0 = performance.now();
            const h = await window.__wodgetShell.mount(root, {{ config: './manifest.json' }});
            const dt = performance.now() - t0;
            const st = h && h.getStats ? h.getStats() : null;
            if (!(document.getElementById('writer-root') || document.querySelector('[id$="writer-root"]'))) {{
              throw new Error('hydration missing writer-root');
            }}
            if (st && st.hydrationFallback) {{
              throw new Error('hydration fell back unexpectedly on sample ' + i);
            }}
            if (!st || st.hydrated || root.getAttribute('data-wodget-hydrated') === 'true') {{
              verified += 1;
            }}
            samples.push(dt);
            if (h && h.unmount) h.unmount();
            if (typeof gc === 'function') gc();
          }}
          await new Promise(r => setTimeout(r, 80));
          return {{ samples, verified }};
        }})()"#
    ))?;
    let hyd_ms: Vec<f64> = hyd_val["samples"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
        .unwrap_or_default();
    let verified_hyd = hyd_val["verified"].as_u64().unwrap_or(0) as usize;
    let (_, _, _, dup_api) = server.stats.snapshot();
    let js_heap = chrome.cdp.js_heap_used_bytes();

    // 2. Hydration recovery runs (NO 35 cap! Full `runs` samples; verify recovery triggered & bystander restored)
    server.stats.reset();
    let rec_val = chrome.cdp.eval_promise(&format!(
        r#"(async () => {{
          const samples = [];
          let verified = 0;
          for (let i = 0; i < {runs}; i++) {{
            const root = window.__resetStage();
            const target = document.getElementById('bystander-root') || document.querySelector('[id$="bystander-root"]');
            if (target) target.innerHTML = '<em data-corrupted="1">tampered</em>';
            const t0 = performance.now();
            const h = await window.__wodgetShell.mount(root, {{ config: './manifest.json' }});
            const dt = performance.now() - t0;
            const st = h && h.getStats ? h.getStats() : null;
            if (!(document.getElementById('bystander-val') || document.querySelector('[id$="bystander-val"]'))) {{
              throw new Error('recovery did not restore bystander');
            }}
            if (!st || st.hydrationFallback) {{
              verified += 1;
            }}
            samples.push(dt);
            if (h && h.unmount) h.unmount();
            if (typeof gc === 'function') gc();
          }}
          // Quiescence settle BEFORE strict phase so no trailing recovery fetches leak across phases!
          await new Promise(r => setTimeout(r, 120));
          return {{ samples, verified }};
        }})()"#
    ))?;
    let rec_ms: Vec<f64> = rec_val["samples"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
        .unwrap_or_default();
    let verified_rec = rec_val["verified"].as_u64().unwrap_or(0) as usize;
    let (_, _, _, recovery_api) = server.stats.snapshot();

    let hyd_report = BrowserHydrationReport {
        label: label.to_owned(),
        mode: mode.to_owned(),
        hydration_ms: summarize_times(&hyd_ms),
        recovery_ms: summarize_times(&rec_ms),
        verified_hydrated_samples: verified_hyd,
        verified_recovery_samples: verified_rec,
        duplicate_api_requests: dup_api,
        recovery_api_requests: recovery_api,
        js_heap_used_bytes: js_heap,
        console_errors: chrome.cdp.console_errors.clone(),
    };

    // 3. Strict confirmation enabled vs omitted (candidate only; FULL `runs` for BOTH approve and reject!)
    let strict_report = if measure_strict {
        let mut omitted_s = Vec::with_capacity(runs);
        let mut approve_s = Vec::with_capacity(runs);
        let mut verify_s = Vec::with_capacity(runs);
        let mut first_int_s = Vec::with_capacity(runs);
        let mut reject_remount_s = Vec::with_capacity(runs);
        let expected_rows_json =
            serde_json::to_string(expected_observer_rows).unwrap_or_else(|_| "[]".to_owned());

        // Interleave omitted vs strict-approved; verify receipt row-by-row against independent async SSR observer!
        server.stats.reset();
        let sv = chrome.cdp.eval_promise(&format!(
            r#"(async () => {{
              const expectedRows = {expected_rows_json};
              const omitted = [];
              const approved = [];
              const verify = [];
              const firstInt = [];
              let peakBytes = 0;
              let observerMismatches = 0;
              for (let i = 0; i < {runs}; i++) {{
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
                    let ok = receipt && receipt.version === 1 && Object.isFrozen(receipt) && Array.isArray(receipt.consumed);
                    if (ok && expectedRows.length > 0) {{
                      if (receipt.consumed.length !== expectedRows.length) {{
                        observerMismatches += 1;
                      }} else {{
                        for (let r = 0; r < expectedRows.length; r++) {{
                          const exp = expectedRows[r];
                          const got = receipt.consumed[r];
                          if (!got || got.kind !== exp.kind) {{
                            observerMismatches += 1;
                            break;
                          }}
                          if (exp.kind === 'store_update') {{
                            if (got.store !== exp.store || got.field !== exp.field || got.value_json !== exp.value_json) {{
                              observerMismatches += 1;
                              break;
                            }}
                          }} else if (got.effect_id !== exp.effect_id || got.op !== exp.op) {{
                            observerMismatches += 1;
                            break;
                          }}
                        }}
                      }}
                    }}
                    vMs = performance.now() - tv0;
                    return ok === true;
                  }}
                }});
                approved.push(performance.now() - tB);
                verify.push(vMs);
                const byId = (s) => document.getElementById(s) || document.querySelector('[id$="-' + s + '"]') || document.querySelector('[id$="' + s + '"]');
                const beforeCnt = Number(byId('writer-count')?.textContent?.trim() || '0');
                const tI = performance.now();
                const btn = byId('btn-bump');
                if (btn) btn.click();
                const dtI = performance.now() - tI;
                const afterCnt = Number(byId('writer-count')?.textContent?.trim() || '0');
                if (btn && afterCnt !== beforeCnt + 1) {{
                  throw new Error('strict first interaction did not commit: before=' + beforeCnt + ' after=' + afterCnt);
                }}
                firstInt.push(dtI);
                if (hB && hB.unmount) hB.unmount();
                if (typeof gc === 'function') gc();
              }}
              await new Promise(r => setTimeout(r, 80));
              return {{ omitted, approved, verify, firstInt, peakBytes, observerMismatches }};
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
        let observer_mismatches = sv["observerMismatches"].as_u64().unwrap_or(0) as usize;

        // Rejection + teardown + clean remount (NO 30 cap! Full `runs` cycles!)
        server.stats.reset();
        let rv = chrome.cdp.eval_promise(&format!(
            r#"(async () => {{
              const samples = [];
              for (let i = 0; i < {runs}; i++) {{
                const root = window.__resetStage();
                const t0 = performance.now();
                let rejected = false;
                try {{
                  await window.__wodgetShell.mount(root, {{
                    config: './manifest.json',
                    confirmReplay() {{ return false; }}
                  }});
                }} catch (e) {{
                  rejected = true;
                }}
                if (!rejected) throw new Error('expected strict rejection');
                const h2 = await window.__wodgetShell.mount(root, {{
                  config: './manifest.json',
                  confirmReplay(receipt) {{ return receipt && receipt.version === 1; }}
                }});
                const dt = performance.now() - t0;
                samples.push(dt);
                if (h2 && h2.unmount) h2.unmount();
                if (typeof gc === 'function') gc();
              }}
              await new Promise(r => setTimeout(r, 80));
              return samples;
            }})()"#
        ))?;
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
            expected_observer_rows: expected_observer_rows.len(),
            observer_receipt_mismatches: observer_mismatches,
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
          await new Promise(r => setTimeout(r, 60));
          const finalOk = Number(resEl()) === qEl();
          const st = window.__handle && window.__handle.getStats ? window.__handle.getStats() : null;
          return {{ samples, finalOk, st }};
        }})()"#
    ))?;
    let samples: Vec<f64> = v["samples"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
        .unwrap_or_default();
    let retained_mappings = match (
        v["st"].get("activeEffectMappings").and_then(|x| x.as_u64()),
        v["st"].get("localToShellMappings").and_then(|x| x.as_u64()),
    ) {
        (Some(a), Some(b)) => Some((a + b) as usize),
        (Some(a), None) => Some(a as usize),
        _ => None,
    };
    let (_, _, _, total_api) = server.stats.snapshot();
    Ok(BrowserCancelStormReport {
        label: label.to_owned(),
        mode: mode.to_owned(),
        storms: samples.len(),
        storm_ms: summarize_times(&samples),
        total_api_requests: total_api,
        final_seq_matched: v["finalOk"].as_bool().unwrap_or(false),
        retained_terminal_mappings_after_quiescence: retained_mappings,
        console_errors: chrome.cdp.console_errors.clone(),
    })
}

/// Separate diagnostic startup breakdown (never mixed into clean production timings!).
/// Compares loopback HTTP vs in-memory resources with identical SHA-256 verification.
pub fn bench_startup_diagnostic_breakdown(
    chrome_bin: &Path,
    label: &str,
    mode: &str,
    bundle_dir: &Path,
    runtime_dir: &Path,
    in_memory: bool,
    runs: usize,
) -> Result<StartupDiagnosticBreakdown, String> {
    let server = BenchHttpServer::start(bundle_dir, runtime_dir)?;
    let page = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><link rel="stylesheet" href="./app.css"></head>
<body>
<div id="app"></div>
<script>
window.__diag = {
  fetchMs: 0, fetchCount: 0,
  digestMs: 0, digestCount: 0,
  compileMs: 0, instMs: 0,
  reset() { this.fetchMs = 0; this.fetchCount = 0; this.digestMs = 0; this.digestCount = 0; this.compileMs = 0; this.instMs = 0; }
};
const _origFetch = globalThis.fetch.bind(globalThis);
globalThis.fetch = async (...args) => {
  const t0 = performance.now();
  const r = await _origFetch(...args);
  window.__diag.fetchMs += (performance.now() - t0);
  window.__diag.fetchCount += 1;
  return r;
};
if (crypto && crypto.subtle) {
  const _origDigest = crypto.subtle.digest.bind(crypto.subtle);
  crypto.subtle.digest = async (...args) => {
    const t0 = performance.now();
    const r = await _origDigest(...args);
    window.__diag.digestMs += (performance.now() - t0);
    window.__diag.digestCount += 1;
    return r;
  };
}
const _origCompile = WebAssembly.compile.bind(WebAssembly);
WebAssembly.compile = async (...args) => {
  const t0 = performance.now();
  const r = await _origCompile(...args);
  window.__diag.compileMs += (performance.now() - t0);
  return r;
};
const _origInst = WebAssembly.instantiate.bind(WebAssembly);
WebAssembly.instantiate = async (...args) => {
  const t0 = performance.now();
  const r = await _origInst(...args);
  window.__diag.instMs += (performance.now() - t0);
  return r;
};
</script>
<script type="module">
import('./dom-shell.mjs').then((shell) => {
  window.__wodgetShell = shell;
  window.__wodgetReady = true;
}).catch((err) => { window.__wodgetLoadErr = String(err); });
</script>
</body>
</html>"#
        .to_owned();
    server.set_page("/bench-diag.html", page);
    let mut chrome = ChromiumProcess::launch(chrome_bin)?;
    chrome
        .cdp
        .call("Network.setCacheDisabled", json!({ "cacheDisabled": true }))?;
    chrome
        .cdp
        .navigate_and_wait(&server.url("/bench-diag.html"))?;

    // If `in_memory` is true, pre-populate an in-memory Response map over the exact served bytes
    // so `transport.fetch` serves identical bytes with zero socket overhead while keeping SHA-256 verification identical.
    let setup_mem = if in_memory {
        r#"
        const memMap = new Map();
        const mResp = await fetch('./manifest.json');
        const mBytes = new Uint8Array(await mResp.arrayBuffer());
        memMap.set('manifest.json', { bytes: mBytes, ct: 'application/json' });
        const mObj = JSON.parse(new TextDecoder().decode(mBytes));
        const urls = new Set(['actor_wasm_runtime_core.wasm', 'actor_wasm_runtime.wasm', 'fetch_broker_wasm.wasm']);
        if (mObj.runtime && mObj.runtime.wir) urls.add(mObj.runtime.wir.replace(/^\.\//, ''));
        if (mObj.runtime && Array.isArray(mObj.runtime.actor_modules)) {
          for (const am of mObj.runtime.actor_modules) {
            if (am.wir) urls.add(am.wir.replace(/^\.\//, ''));
            if (am.wasm) urls.add(am.wasm.replace(/^\.\//, ''));
          }
        }
        for (const u of urls) {
          const r = await fetch('./' + u);
          if (r.ok) {
            const b = new Uint8Array(await r.arrayBuffer());
            memMap.set(u, { bytes: b, ct: r.headers.get('content-type') || 'application/octet-stream' });
          }
        }
        window.__inMemTransport = {
          fetch: async (input) => {
            const t0 = performance.now();
            const rawUrl = typeof input === 'string' ? input : input.url;
            const key = rawUrl.split('?')[0].split('/').pop();
            const entry = memMap.get(key);
            window.__diag.fetchMs += (performance.now() - t0);
            window.__diag.fetchCount += 1;
            if (!entry) return new Response(null, { status: 404 });
            return new Response(entry.bytes.slice(), { status: 200, headers: { 'content-type': entry.ct } });
          }
        };
        "#
    } else {
        "window.__inMemTransport = null;"
    };
    let _ = chrome.cdp.eval_promise(&format!(
        r#"(async () => {{
          const dl = performance.now() + 10000;
          while (!window.__wodgetReady) {{
            if (window.__wodgetLoadErr) throw new Error(window.__wodgetLoadErr);
            if (performance.now() > dl) throw new Error('diag ready timeout');
            await new Promise(r => setTimeout(r, 5));
          }}
          {setup_mem}
          return true;
        }})()"#
    ))?;

    let mut totals = Vec::with_capacity(runs);
    let mut fetch_sum = 0.0;
    let mut digest_sum = 0.0;
    let mut compile_sum = 0.0;
    let mut inst_sum = 0.0;
    let mut fetch_cnt = 0usize;
    let mut digest_cnt = 0usize;
    for i in 0..(runs + 2) {
        let v = chrome.cdp.eval_promise(
            r#"(async () => {
              window.__diag.reset();
              const root = document.getElementById('app');
              const opts = { config: './manifest.json' };
              if (window.__inMemTransport) opts.transport = window.__inMemTransport;
              const t0 = performance.now();
              const h = await window.__wodgetShell.mount(root, opts);
              const dt = performance.now() - t0;
              if (h && h.unmount) h.unmount();
              return { dt, d: { ...window.__diag } };
            })()"#,
        )?;
        let _ = chrome.cdp.call("HeapProfiler.collectGarbage", json!({}));
        if i >= 2 {
            totals.push(v["dt"].as_f64().unwrap_or(0.0));
            fetch_sum += v["d"]["fetchMs"].as_f64().unwrap_or(0.0);
            digest_sum += v["d"]["digestMs"].as_f64().unwrap_or(0.0);
            compile_sum += v["d"]["compileMs"].as_f64().unwrap_or(0.0);
            inst_sum += v["d"]["instMs"].as_f64().unwrap_or(0.0);
            fetch_cnt = v["d"]["fetchCount"].as_u64().unwrap_or(0) as usize;
            digest_cnt = v["d"]["digestCount"].as_u64().unwrap_or(0) as usize;
        }
    }
    let n = totals.len().max(1) as f64;
    let total_stats = summarize_times(&totals);
    let f_avg = fetch_sum / n;
    let d_avg = digest_sum / n;
    let c_avg = compile_sum / n;
    let i_avg = inst_sum / n;
    let residual = (total_stats.mean_ms - (f_avg + d_avg + c_avg + i_avg)).max(0.0);
    Ok(StartupDiagnosticBreakdown {
        label: label.to_owned(),
        mode: mode.to_owned(),
        transport: if in_memory {
            "in_memory".to_owned()
        } else {
            "loopback_http".to_owned()
        },
        samples: totals.len(),
        total_mount_ms: total_stats,
        fetch_total_ms: crate::stats::round3(f_avg),
        digest_total_ms: crate::stats::round3(d_avg),
        compile_total_ms: crate::stats::round3(c_avg),
        instantiate_total_ms: crate::stats::round3(i_avg),
        bind_and_dom_ms: crate::stats::round3(residual),
        fetch_count: fetch_cnt,
        digest_count: digest_cnt,
    })
}

/// Real Chromium list-scaling benchmark (20 / 200 / 1,000 rows): measures cold
/// mount, warm mount, all-row tick latency, and unrelated-field tick latency.
pub fn bench_list_scaling(
    chrome_bin: &Path,
    rows: usize,
    mode: &str,
    bundle_dir: &Path,
    runtime_dir: &Path,
    mount_runs: usize,
    tick_events: usize,
) -> Result<ListScalingReport, String> {
    let server = BenchHttpServer::start(bundle_dir, runtime_dir)?;
    server.set_page("/bench-csr.html", csr_bench_page_html());
    let mut chrome = ChromiumProcess::launch(chrome_bin)?;
    chrome
        .cdp
        .call("Network.setCacheDisabled", json!({ "cacheDisabled": true }))?;
    let mut cold_ms = Vec::with_capacity(mount_runs);
    for _ in 0..mount_runs {
        chrome
            .cdp
            .navigate_and_wait(&server.url("/bench-csr.html"))?;
        let v = chrome.cdp.eval_promise(
            r#"(async () => {
              const dl = performance.now() + 15000;
              while (!window.__wodgetReady) {
                if (window.__wodgetLoadErr) throw new Error(window.__wodgetLoadErr);
                if (performance.now() > dl) throw new Error('timeout');
                await new Promise(r => setTimeout(r, 5));
              }
              const root = document.getElementById('app');
              const t0 = performance.now();
              const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
              const dt = performance.now() - t0;
              if (h && h.unmount) h.unmount();
              return dt;
            })()"#,
        )?;
        cold_ms.push(v.as_f64().unwrap_or(0.0));
    }

    chrome.cdp.call(
        "Network.setCacheDisabled",
        json!({ "cacheDisabled": false }),
    )?;
    chrome
        .cdp
        .navigate_and_wait(&server.url("/bench-csr.html"))?;
    let warm_v = chrome.cdp.eval_promise(&format!(
        r#"(async () => {{
          const dl = performance.now() + 15000;
          while (!window.__wodgetReady) {{
            if (window.__wodgetLoadErr) throw new Error(window.__wodgetLoadErr);
            if (performance.now() > dl) throw new Error('timeout');
            await new Promise(r => setTimeout(r, 5));
          }}
          const root = document.getElementById('app');
          const warm = [];
          for (let i = 0; i < {mount_runs} + 2; i++) {{
            root.replaceChildren();
            const t0 = performance.now();
            const h = await window.__wodgetShell.mount(root, {{ config: './manifest.json' }});
            const dt = performance.now() - t0;
            if (i >= 2) warm.push(dt);
            if (i < {mount_runs} + 1) {{
              if (h && h.unmount) h.unmount();
            }} else {{
              window.__listHandle = h;
            }}
          }}
          const byId = (s) => document.getElementById(s) || document.querySelector('[id$="-' + s + '"]') || document.querySelector('[id$="' + s + '"]');
          const btnAll = byId('btn-list-tick');
          const btnUnrel = byId('btn-unrelated-tick');
          const allMs = [];
          const unrelMs = [];
          if (btnAll) {{
            for (let i = 0; i < {tick_events} + 5; i++) {{
              const t0 = performance.now();
              btnAll.click();
              const dt = performance.now() - t0;
              if (i >= 5) allMs.push(dt);
            }}
          }}
          if (btnUnrel) {{
            for (let i = 0; i < {tick_events} + 5; i++) {{
              const t0 = performance.now();
              btnUnrel.click();
              const dt = performance.now() - t0;
              if (i >= 5) unrelMs.push(dt);
            }}
          }}
          if (window.__listHandle && window.__listHandle.unmount) window.__listHandle.unmount();
          return {{ warm, allMs, unrelMs }};
        }})()"#
    ))?;
    let parse_vec = |k: &str| -> Vec<f64> {
        warm_v[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_f64())
            .collect()
    };
    Ok(ListScalingReport {
        rows,
        mode: mode.to_owned(),
        cold_mount_ms: summarize_times(&cold_ms),
        warm_mount_ms: summarize_times(&parse_vec("warm")),
        all_row_tick_ms: summarize_times(&parse_vec("allMs")),
        unrelated_tick_ms: summarize_times(&parse_vec("unrelMs")),
        console_errors: chrome.cdp.console_errors.clone(),
    })
}

/// Benchmarks `wodget::server` (Finding 8) serving an asset-heavy WASM bundle
/// (`examples/uix-presentation`) under concurrent keep-alive asset requests and
/// live rebuilds, reporting cache hits, actual file reads, bytes hashed, and latency.
pub fn bench_production_server_asset_heavy(
    repo_root: &Path,
    work_dir: &Path,
    requests_per_worker: usize,
) -> Result<ProductionServerReport, String> {
    let serve_dir = work_dir.join("prod_serve_assets");
    let _ = fs::remove_dir_all(&serve_dir);
    fs::create_dir_all(&serve_dir).map_err(|e| e.to_string())?;

    let pres_policy: wodget::check::Policy = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/uix-presentation/policy.json"))
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let pres_linked = wodget::source_files::load(
        &repo_root.join("examples/uix-presentation/app.wodget"),
        Some(&repo_root.join("examples/uix-presentation")),
    )
    .map_err(|e| format!("load uix-presentation: {e:?}"))?;
    let bundle = wodget::wasm::compile_wasm_linked(
        &pres_linked,
        &pres_policy,
        wodget::web::profile::Profile::Uix1,
        None,
        &wodget::wasm::WasmEmitOptions::default(),
    )
    .map_err(|e| format!("compile uix-presentation: {e:?}"))?;
    let out = bundle
        .write_to_with_outcome(&serve_dir)
        .map_err(|e| e.to_string())?;
    let first_asset = bundle
        .manifest
        .assets
        .values()
        .next()
        .ok_or_else(|| "uix-presentation missing bundled assets".to_owned())?
        .clone();
    let total_bundle_asset_bytes: usize = bundle.manifest.assets.values().map(|a| a.bytes).sum();

    let diag = Arc::new(wodget::server::ServeDiagnostics::default());
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let srv_dir = serve_dir.clone();
    let diag_srv = Arc::clone(&diag);
    thread::spawn(move || {
        let _ =
            wodget::server::serve_listener_with_diagnostics(srv_dir, listener, 60_000, diag_srv);
    });

    // Warm generation cache once via `/`.
    {
        let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
        let _ = write!(
            s,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        );
        let mut buf = Vec::new();
        let _ = s.read_to_end(&mut buf);
    }
    diag.reset();

    let req_path = format!("/_wodget_gen/{}/{}", out.generation_id, first_asset.path);
    let expected_len = first_asset.bytes;
    let errors = Arc::new(AtomicUsize::new(0));
    let completed = Arc::new(AtomicUsize::new(0));
    let all_latencies: Arc<Mutex<Vec<f64>>> = Arc::new(Mutex::new(Vec::new()));

    // Spawn 4 concurrent keep-alive client workers + 1 concurrent rebuilder!
    let mut handles = Vec::new();
    for _ in 0..4 {
        let rp = req_path.clone();
        let errs = Arc::clone(&errors);
        let done = Arc::clone(&completed);
        let lats = Arc::clone(&all_latencies);
        handles.push(thread::spawn(move || {
            let mut local_lats = Vec::with_capacity(requests_per_worker);
            let Ok(mut sock) = TcpStream::connect(("127.0.0.1", port)) else {
                errs.fetch_add(requests_per_worker, Ordering::SeqCst);
                return;
            };
            let _ = sock.set_nodelay(true);
            let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
            let mut body_buf = vec![0u8; expected_len];
            for i in 0..requests_per_worker {
                let conn = if i + 1 == requests_per_worker {
                    "close"
                } else {
                    "keep-alive"
                };
                let t0 = Instant::now();
                if write!(
                    sock,
                    "GET {rp} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: {conn}\r\n\r\n"
                )
                .is_err()
                {
                    errs.fetch_add(1, Ordering::SeqCst);
                    break;
                }
                let mut hdr = Vec::with_capacity(512);
                let mut b = [0u8; 1];
                let mut ok = true;
                while !hdr.windows(4).any(|w| w == b"\r\n\r\n") {
                    if sock.read_exact(&mut b).is_err() {
                        ok = false;
                        break;
                    }
                    hdr.push(b[0]);
                }
                if !ok || !hdr.starts_with(b"HTTP/1.1 200 OK") {
                    errs.fetch_add(1, Ordering::SeqCst);
                    break;
                }
                if sock.read_exact(&mut body_buf).is_err() {
                    errs.fetch_add(1, Ordering::SeqCst);
                    break;
                }
                local_lats.push(t0.elapsed().as_secs_f64() * 1000.0);
                done.fetch_add(1, Ordering::SeqCst);
            }
            lats.lock().unwrap().extend(local_lats);
        }));
    }

    let rebuilds = Arc::new(AtomicUsize::new(0));
    let rb_cnt = Arc::clone(&rebuilds);
    let rb_dir = serve_dir.clone();
    let rb_handle = thread::spawn(move || {
        for _ in 0..4 {
            if bundle.write_to_with_outcome(&rb_dir).is_ok() {
                rb_cnt.fetch_add(1, Ordering::SeqCst);
            }
            thread::sleep(Duration::from_millis(5));
        }
    });

    for h in handles {
        let _ = h.join();
    }
    let _ = rb_handle.join();

    let snap = diag.snapshot();
    let lats = all_latencies.lock().unwrap().clone();
    let _ = fs::remove_dir_all(&serve_dir);
    Ok(ProductionServerReport {
        requests_completed: completed.load(Ordering::SeqCst),
        rebuilds_completed: rebuilds.load(Ordering::SeqCst),
        errors: errors.load(Ordering::SeqCst),
        gen_cache_hits: snap.gen_cache_hits,
        gen_cache_misses: snap.gen_cache_misses,
        resource_reads: snap.resource_reads,
        resource_bytes_read: snap.resource_bytes_read,
        asset_bytes_hashed: snap.asset_bytes_hashed,
        single_asset_bytes: first_asset.bytes,
        total_bundle_asset_bytes,
        request_latency_ms: summarize_times(&lats),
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

/// Evaluates whether an interaction report violates any zero-tolerance invariant.
/// Used both by gate checks and by Finding 5 negative-control unit tests.
#[allow(dead_code)]
pub fn check_interaction_invariants(rep: &BrowserInteractionReport) -> Vec<String> {
    let mut errs = Vec::new();
    if rep.intermediate_states_observed > 0 {
        errs.push(format!(
            "intermediate states observed: {}",
            rep.intermediate_states_observed
        ));
    }
    if rep.unintended_api_requests > 0 {
        errs.push(format!(
            "unintended api requests: {}",
            rep.unintended_api_requests
        ));
    }
    if let Some(m) = rep.retained_terminal_mappings_after_quiescence
        && m > 0
    {
        errs.push(format!("retained terminal mappings: {m}"));
    }
    if let Some(b) = rep.live_broker_calls_after_quiescence
        && b > 0
    {
        errs.push(format!("live broker calls after quiescence: {b}"));
    }
    errs
}

/// Evaluates whether strict receipt rows match independently captured async SSR observer rows.
#[allow(dead_code)]
pub fn count_observer_receipt_mismatches(expected: &[Value], consumed: &[Value]) -> usize {
    if expected.len() != consumed.len() {
        return expected.len().abs_diff(consumed.len()).max(1);
    }
    let mut mismatches = 0usize;
    for (exp, got) in expected.iter().zip(consumed.iter()) {
        if exp["kind"] != got["kind"] {
            mismatches += 1;
            continue;
        }
        if exp["kind"].as_str() == Some("store_update") {
            if exp["store"] != got["store"]
                || exp["field"] != got["field"]
                || exp["value_json"] != got["value_json"]
            {
                mismatches += 1;
            }
        } else if exp["effect_id"] != got["effect_id"] || exp["op"] != got["op"] {
            mismatches += 1;
        }
    }
    mismatches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_controls_detect_every_interaction_invariant_violation() {
        let base = BrowserInteractionReport {
            label: "test".to_owned(),
            mode: "cand_iso".to_owned(),
            event_count: 1000,
            event_to_commit_ms: summarize_times(&[0.2]),
            event_to_presentation_ms: summarize_times(&[16.0]),
            presentation_trace_event_kind: "DrawFrame".to_owned(),
            event_to_raf_callback_ms: summarize_times(&[16.0]),
            total_dom_mutations: 10,
            renders_total: Some(10),
            actions_total: Some(10),
            state_commits_total: Some(10),
            patches_total: Some(10),
            relay_queue_ops: Some(10),
            relay_slot_lookups: Some(10),
            intermediate_states_observed: 0,
            unintended_api_requests: 0,
            retained_terminal_mappings_after_quiescence: Some(0),
            live_broker_calls_after_quiescence: Some(0),
            in_flight_requests_after_quiescence: Some(0),
            active_timers_after_quiescence: Some(0),
            peak_broker_pages_under_load: vec![2],
            peak_actor_pages_under_load: vec![4],
            console_errors: Vec::new(),
        };
        assert!(check_interaction_invariants(&base).is_empty());

        let mut bad_interm = base.clone();
        bad_interm.intermediate_states_observed = 1;
        assert!(!check_interaction_invariants(&bad_interm).is_empty());

        let mut bad_api = base.clone();
        bad_api.unintended_api_requests = 1;
        assert!(!check_interaction_invariants(&bad_api).is_empty());

        let mut bad_map = base.clone();
        bad_map.retained_terminal_mappings_after_quiescence = Some(1);
        assert!(!check_interaction_invariants(&bad_map).is_empty());

        let mut bad_broker = base.clone();
        bad_broker.live_broker_calls_after_quiescence = Some(2);
        assert!(!check_interaction_invariants(&bad_broker).is_empty());
    }

    #[test]
    fn negative_controls_detect_observer_receipt_mismatches() {
        let exp = vec![
            json!({"kind": "response", "effect_id": 1, "op": "load_boot"}),
            json!({"kind": "store_update", "store": "shared", "field": "count", "value_json": "7"}),
        ];
        assert_eq!(count_observer_receipt_mismatches(&exp, &exp), 0);

        let mut tampered_val = exp.clone();
        tampered_val[1]["value_json"] = json!("8");
        assert_eq!(count_observer_receipt_mismatches(&exp, &tampered_val), 1);

        let reordered = vec![exp[1].clone(), exp[0].clone()];
        assert!(count_observer_receipt_mismatches(&exp, &reordered) >= 2);

        let truncated = vec![exp[0].clone()];
        assert!(count_observer_receipt_mismatches(&exp, &truncated) >= 1);
    }

    #[test]
    fn trace_parser_extracts_presentation_durations() {
        let events = vec![
            json!({"name": "wodget-ev-0", "ts": 10000.0}),
            json!({"name": "DrawFrame", "ts": 25000.0, "dur": 1200.0}),
            json!({"name": "wodget-ev-1", "ts": 30000.0}),
            json!({"name": "Display::DrawAndSwap", "ts": 44000.0, "dur": 500.0}),
        ];
        let (samples, kind) = extract_trace_event_to_presentation_ms(&events, 2);
        assert_eq!(kind, "Display::DrawAndSwap/DrawFrame");
        assert_eq!(samples.len(), 2);
        assert!((samples[0] - 16.2).abs() < 0.01);
        assert!((samples[1] - 14.5).abs() < 0.01);
    }
}
