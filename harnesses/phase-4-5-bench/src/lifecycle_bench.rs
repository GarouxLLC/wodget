use crate::cdp::{chromium_version, find_chromium};
use crate::gzip_audit::gzip_bytes;
use crate::stats::{MemoryStats, TimeStats, pct_delta, round3, summarize_memory, summarize_times};
use crate::win_proc::run_measured;
use crate::workloads::{generate_actor_sweep_sparse, generate_browser_interactive_app};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize)]
struct PositiveControlReport {
    workload: String,
    before_binary: String,
    after_mount1_unmount_gc_live_instances: u64,
    after_mount1_unmount_gc_live_memories: u64,
    mount2_failed: bool,
    mount2_error: String,
    mount2_failure_live_instances: u64,
    mount2_failure_live_memories: u64,
    after_drop_and_gc_live_instances: u64,
    after_drop_and_gc_live_memories: u64,
    mount3_after_drop_succeeded: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ActorCountSideMetrics {
    cold_mount_ms: TimeStats,
    warm_mount_ms: TimeStats,
    unmount_ms: TimeStats,
    repeated_unretained_mount_ms: TimeStats,
    repeated_unretained_unmount_ms: TimeStats,
    repeated_retained_mount_ms: Option<TimeStats>,
    repeated_retained_unmount_ms: Option<TimeStats>,
    live_wasm_memories_after_unretained_disposal: u64,
    live_wasm_memories_after_retained_disposal: u64,
    js_heap_used_bytes_after_gc: u64,
    raw_cold_mount_ms: Vec<f64>,
    raw_warm_mount_ms: Vec<f64>,
    raw_unmount_ms: Vec<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct ActorCountComparison {
    actor_count: usize,
    before: ActorCountSideMetrics,
    after: ActorCountSideMetrics,
    cold_median_delta_pct: f64,
    warm_median_delta_pct: f64,
    unmount_median_delta_pct: f64,
    repeated_mount_median_delta_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
struct InteractionComparison {
    workload: String,
    events_per_side: usize,
    before_commit_ms: TimeStats,
    after_commit_ms: TimeStats,
    median_delta_pct: f64,
    p95_delta_pct: f64,
    before_raw_ms: Vec<f64>,
    after_raw_ms: Vec<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct ShellSizeComparison {
    workload: String,
    before_raw_bytes: u64,
    after_raw_bytes: u64,
    raw_delta_bytes: i64,
    before_gzip_bytes: u64,
    after_gzip_bytes: u64,
    gzip_delta_bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
struct CompilerComparison {
    workload: String,
    samples: usize,
    before_wall_ms: TimeStats,
    after_wall_ms: TimeStats,
    wall_median_delta_pct: f64,
    before_memory: MemoryStats,
    after_memory: MemoryStats,
    rss_median_delta_pct: f64,
    before_raw_wall_ms: Vec<f64>,
    after_raw_wall_ms: Vec<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct LifecycleBenchReport {
    chromium: String,
    before_exe: String,
    after_exe: String,
    positive_control: PositiveControlReport,
    actor_scaling: Vec<ActorCountComparison>,
    interaction: InteractionComparison,
    shell_sizes: Vec<ShellSizeComparison>,
    compiler: Vec<CompilerComparison>,
}

struct KeepAliveServer {
    base_url: String,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl KeepAliveServer {
    fn spawn(root_dir: &Path, extra_pages: BTreeMap<String, String>) -> Self {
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
        load_dir(root_dir, root_dir, &mut files);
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
                        let _ = stream.set_nodelay(true);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        let files = Arc::clone(&files);
                        let stop_c = Arc::clone(&stop);
                        thread::spawn(move || {
                            let mut buf = Vec::with_capacity(4096);
                            let mut tmp = [0u8; 4096];
                            while !stop_c.load(Ordering::Relaxed) {
                                let hdr_end = loop {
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
                                let Some(hdr_end) = hdr_end else { break };
                                let req = String::from_utf8_lossy(&buf[..hdr_end]).into_owned();
                                buf.drain(..hdr_end);
                                let first = req.lines().next().unwrap_or("");
                                let mut parts = first.split_whitespace();
                                let method = parts.next().unwrap_or("GET");
                                let raw_path =
                                    parts.next().unwrap_or("/").split('?').next().unwrap_or("/");
                                let content_len: usize = req
                                    .lines()
                                    .filter_map(|l| l.split_once(':'))
                                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                    .and_then(|(_, v)| v.trim().parse().ok())
                                    .unwrap_or(0);
                                while buf.len() < content_len {
                                    match stream.read(&mut tmp) {
                                        Ok(0) | Err(_) => break,
                                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                                    }
                                }
                                if content_len > 0 && buf.len() >= content_len {
                                    buf.drain(..content_len);
                                }
                                let close_conn = req
                                    .lines()
                                    .any(|l| l.eq_ignore_ascii_case("connection: close"));
                                let conn_hdr = if close_conn { "close" } else { "keep-alive" };

                                if method == "POST" && raw_path.starts_with("/api/") {
                                    let body = if raw_path == "/api/load_boot" {
                                        r#"{"theme":"light","count":0}"#
                                    } else if raw_path == "/api/list_notes" {
                                        r#"{"items":["n1"],"version":1}"#
                                    } else {
                                        r#"{"ok":true}"#
                                    };
                                    let hdr = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n",
                                        body.len()
                                    );
                                    if stream.write_all(hdr.as_bytes()).is_err()
                                        || stream.write_all(body.as_bytes()).is_err()
                                    {
                                        break;
                                    }
                                } else {
                                    let lookup = if raw_path == "/" {
                                        "/index.html"
                                    } else {
                                        raw_path
                                    };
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

impl Drop for KeepAliveServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct SimpleCdp {
    stream: TcpStream,
    next_id: u64,
    child: Child,
    profile_dir: PathBuf,
}

impl SimpleCdp {
    fn launch(chrome_bin: &Path, label: &str) -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let profile_dir = std::env::temp_dir().join(format!(
            "wodget-lbench-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&profile_dir).map_err(|e| e.to_string())?;
        let child = Command::new(chrome_bin)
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
            .spawn()
            .map_err(|e| format!("spawn chrome: {e}"))?;

        let port_file = profile_dir.join("DevToolsActivePort");
        let start = Instant::now();
        let ws_url = loop {
            if start.elapsed() > Duration::from_secs(15) {
                return Err("timed out waiting for DevToolsActivePort".to_owned());
            }
            if let Ok(text) = fs::read_to_string(&port_file)
                && let Some(port) = text.lines().next().and_then(|l| l.parse::<u16>().ok())
                && let Ok(targets) = Self::list_targets(port)
                && let Some(url) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                break url.to_owned();
            }
            thread::sleep(Duration::from_millis(25));
        };
        let stream = Self::connect_ws(&ws_url)?;
        let mut s = Self {
            stream,
            next_id: 0,
            child,
            profile_dir,
        };
        s.call("Runtime.enable", json!({}))?;
        s.call("Page.enable", json!({}))?;
        s.call("HeapProfiler.enable", json!({}))?;
        Ok(s)
    }

    fn list_targets(port: u16) -> Result<Value, String> {
        let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
        s.set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        write!(
            s,
            "GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )
        .map_err(|e| e.to_string())?;
        let mut hdr = Vec::new();
        let mut b = [0u8; 1];
        while !hdr.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut b).map_err(|e| e.to_string())?;
            hdr.push(b[0]);
        }
        let hs = String::from_utf8_lossy(&hdr);
        let len: usize = hs
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .ok_or("no content-length")?
            .1
            .trim()
            .parse()
            .map_err(|e| format!("{e}"))?;
        let mut body = vec![0u8; len];
        s.read_exact(&mut body).map_err(|e| e.to_string())?;
        serde_json::from_slice(&body).map_err(|e| e.to_string())
    }

    fn connect_ws(url: &str) -> Result<TcpStream, String> {
        let rest = url
            .strip_prefix("ws://127.0.0.1:")
            .ok_or("non-loopback ws url")?;
        let (port_str, path) = rest.split_once('/').ok_or("bad ws url")?;
        let port: u16 = port_str.parse().map_err(|e| format!("{e}"))?;
        let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
        s.set_read_timeout(Some(Duration::from_secs(60)))
            .map_err(|e| e.to_string())?;
        s.set_write_timeout(Some(Duration::from_secs(10)))
            .map_err(|e| e.to_string())?;
        write!(
            s,
            "GET /{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
        .map_err(|e| e.to_string())?;
        let mut hdr = Vec::new();
        let mut b = [0u8; 1];
        while !hdr.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut b).map_err(|e| e.to_string())?;
            hdr.push(b[0]);
        }
        if !hdr.starts_with(b"HTTP/1.1 101 ") {
            return Err("ws upgrade failed".to_owned());
        }
        Ok(s)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let payload = serde_json::to_vec(&json!({ "id": id, "method": method, "params": params }))
            .map_err(|e| e.to_string())?;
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
        let mask = [0x11, 0x22, 0x33, 0x44];
        header.extend_from_slice(&mask);
        self.stream.write_all(&header).map_err(|e| e.to_string())?;
        let masked: Vec<u8> = payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        self.stream.write_all(&masked).map_err(|e| e.to_string())?;

        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if Instant::now() > deadline {
                return Err(format!("CDP {method} timed out"));
            }
            let msg = self.recv_frame()?;
            if msg["id"] == id {
                if !msg["error"].is_null() {
                    return Err(format!("CDP {method} error: {}", msg["error"]));
                }
                return Ok(msg["result"].clone());
            }
        }
    }

    fn recv_frame(&mut self) -> Result<Value, String> {
        let mut out = Vec::new();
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
            let op = h[0] & 0x0f;
            if op == 8 {
                return Err("CDP socket closed".to_owned());
            }
            if !matches!(op, 0 | 1) {
                continue;
            }
            out.extend_from_slice(&body);
            if h[0] & 0x80 != 0 {
                return serde_json::from_slice(&out).map_err(|e| e.to_string());
            }
        }
    }

    fn gc(&mut self) -> Result<(), String> {
        let _ = self.call("HeapProfiler.collectGarbage", json!({}))?;
        Ok(())
    }

    fn eval_json(&mut self, expr: &str) -> Result<Value, String> {
        let r = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true, "awaitPromise": false }),
        )?;
        if !r["exceptionDetails"].is_null() {
            return Err(format!("JS exception: {}", r["exceptionDetails"]));
        }
        Ok(r["result"]["value"].clone())
    }

    fn eval_promise(&mut self, expr: &str) -> Result<Value, String> {
        let r = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true, "awaitPromise": true }),
        )?;
        if !r["exceptionDetails"].is_null() {
            return Err(format!("JS exception: {}", r["exceptionDetails"]));
        }
        Ok(r["result"]["value"].clone())
    }

    fn navigate_and_wait(&mut self, url: &str) -> Result<(), String> {
        self.call("Page.navigate", json!({ "url": url }))?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(v) = self.eval_json("document.readyState")
                && v.as_str() == Some("complete")
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(20));
        }
        Err(format!("navigate timeout {url}"))
    }
}

impl Drop for SimpleCdp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for _ in 0..10 {
            if fs::remove_dir_all(&self.profile_dir).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(40));
        }
    }
}

const BENCH_PAGE_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Lifecycle Bench</title></head>
<body>
<div id="app"></div>
<script type="module">
import('./dom-shell.mjs').then((shell) => {
  window.__wodgetShell = shell;
  window.__wodgetReady = true;
}).catch((err) => { window.__wodgetLoadErr = String(err && err.stack || err); });
</script>
</body>
</html>"#;

const TRACKED_PAGE_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Lifecycle Tracked</title></head>
<body>
<div id="app"></div>
<script>
(() => {
  const instRefs = [];
  const memRefs = [];
  const orig = WebAssembly.instantiate.bind(WebAssembly);
  WebAssembly.instantiate = async function(mod, imports) {
    const res = await orig(mod, imports);
    const inst = (res && res.instance) ? res.instance : res;
    if (inst instanceof WebAssembly.Instance) {
      instRefs.push(new WeakRef(inst));
      if (inst.exports && inst.exports.memory instanceof WebAssembly.Memory) {
        memRefs.push(new WeakRef(inst.exports.memory));
      }
    }
    return res;
  };
  window.__countLive = () => {
    let li = 0, lm = 0;
    for (const r of instRefs) if (r.deref() !== undefined) li += 1;
    for (const r of memRefs) if (r.deref() !== undefined) lm += 1;
    return { liveInstances: li, liveMemories: lm, total: instRefs.length };
  };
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

fn wait_ready(cdp: &mut SimpleCdp) -> Result<(), String> {
    let v = cdp.eval_promise(
        r#"(async () => {
          const dl = performance.now() + 15000;
          while (!window.__wodgetReady) {
            if (window.__wodgetLoadErr) throw new Error(window.__wodgetLoadErr);
            if (performance.now() > dl) throw new Error('ready timeout');
            await new Promise((r) => setTimeout(r, 10));
          }
          return true;
        })()"#,
    )?;
    if v != json!(true) {
        return Err("shell not ready".to_owned());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn compile_with_cli(
    exe: &Path,
    rt_dir: &Path,
    src: &Path,
    policy: &Path,
    out_dir: &Path,
    cwd: &Path,
    root: Option<&Path>,
    profile: Option<&str>,
) -> Result<(), String> {
    let _ = fs::remove_dir_all(out_dir);
    let mut args = Vec::new();
    if let Some(r) = root {
        args.push("--root".to_owned());
        args.push(r.to_string_lossy().into_owned());
    }
    if let Some(p) = profile {
        args.push(format!("--target-profile={p}"));
    }
    args.push(format!("--runtime-dir={}", rt_dir.display()));
    args.push("compile-wasm".to_owned());
    args.push(src.to_string_lossy().into_owned());
    args.push(policy.to_string_lossy().into_owned());
    args.push(out_dir.to_string_lossy().into_owned());
    let run = run_measured(exe, &args, Some(cwd))?;
    if run.exit_code != 0 {
        return Err(format!(
            "{} failed ({}): {}",
            exe.display(),
            run.exit_code,
            run.stderr
        ));
    }
    Ok(())
}

fn run_positive_control(
    chrome_bin: &Path,
    before_exe: &Path,
    bundle_dir: &Path,
) -> Result<PositiveControlReport, String> {
    let mut pages = BTreeMap::new();
    pages.insert("/track.html".to_owned(), TRACKED_PAGE_HTML.to_owned());
    let server = KeepAliveServer::spawn(bundle_dir, pages);
    let mut cdp = SimpleCdp::launch(chrome_bin, "pos-ctrl")?;
    cdp.navigate_and_wait(&server.url("/track.html"))?;
    wait_ready(&mut cdp)?;

    // Mount #1, retain disposed handle, unmount, force GC, observe live counts in separate eval.
    let _ = cdp.eval_promise(
        r#"(async () => {
          const root = document.getElementById('app');
          const h1 = await window.__wodgetShell.mount(root, { config: './manifest.json' });
          window.__retained.push(h1);
          h1.unmount();
          return true;
        })()"#,
    )?;
    cdp.gc()?;
    cdp.gc()?;
    let after1 = cdp.eval_json("window.__countLive()")?;

    // Mount #2 with h1 still retained -> expect OOM RangeError on pre-fix shell!
    let m2 = cdp.eval_promise(
        r#"(async () => {
          const root = document.getElementById('app');
          try {
            const h2 = await window.__wodgetShell.mount(root, { config: './manifest.json' });
            h2.unmount();
            return { failed: false, error: '' };
          } catch (e) {
            return { failed: true, error: String(e && e.message || e) };
          }
        })()"#,
    )?;
    let at_fail = cdp.eval_json("window.__countLive()")?;

    // Drop retained handle, force GC twice, observe live counts, then mount #3!
    let _ = cdp.eval_json("window.__retained.length = 0; true")?;
    cdp.gc()?;
    cdp.gc()?;
    let after_drop = cdp.eval_json("window.__countLive()")?;

    let m3 = cdp.eval_promise(
        r#"(async () => {
          const root = document.getElementById('app');
          const h3 = await window.__wodgetShell.mount(root, { config: './manifest.json' });
          const ok = h3.getStats().actorInstanceCount === 64;
          h3.unmount();
          return ok;
        })()"#,
    )?;

    Ok(PositiveControlReport {
        workload: "sweep_sparse_64a".to_owned(),
        before_binary: before_exe.display().to_string(),
        after_mount1_unmount_gc_live_instances: after1["liveInstances"].as_u64().unwrap_or(0),
        after_mount1_unmount_gc_live_memories: after1["liveMemories"].as_u64().unwrap_or(0),
        mount2_failed: m2["failed"].as_bool().unwrap_or(false),
        mount2_error: m2["error"].as_str().unwrap_or("").to_owned(),
        mount2_failure_live_instances: at_fail["liveInstances"].as_u64().unwrap_or(0),
        mount2_failure_live_memories: at_fail["liveMemories"].as_u64().unwrap_or(0),
        after_drop_and_gc_live_instances: after_drop["liveInstances"].as_u64().unwrap_or(0),
        after_drop_and_gc_live_memories: after_drop["liveMemories"].as_u64().unwrap_or(0),
        mount3_after_drop_succeeded: m3.as_bool().unwrap_or(false),
    })
}

fn measure_actor_side(
    chrome_bin: &Path,
    bundle_dir: &Path,
    label: &str,
    runs: usize,
    measure_retained_loop: bool,
) -> Result<ActorCountSideMetrics, String> {
    let mut pages = BTreeMap::new();
    pages.insert("/bench.html".to_owned(), BENCH_PAGE_HTML.to_owned());
    pages.insert("/track.html".to_owned(), TRACKED_PAGE_HTML.to_owned());
    let server = KeepAliveServer::spawn(bundle_dir, pages);

    // 1. Clean uninstrumented cold & warm mount + unmount timings.
    let mut cold_ms = Vec::with_capacity(runs);
    let mut warm_ms = Vec::with_capacity(runs);
    let mut unmount_ms = Vec::with_capacity(runs);
    {
        let mut cdp = SimpleCdp::launch(chrome_bin, &format!("{label}-coldwarm"))?;
        // Cold (fresh navigation with cache disabled)
        cdp.call("Network.setCacheDisabled", json!({ "cacheDisabled": true }))?;
        for i in 0..(runs + 2) {
            cdp.navigate_and_wait(&server.url("/bench.html"))?;
            wait_ready(&mut cdp)?;
            let v = cdp.eval_promise(
                r#"(async () => {
                  const root = document.getElementById('app');
                  const t0 = performance.now();
                  const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
                  const mountDt = performance.now() - t0;
                  const u0 = performance.now();
                  h.unmount();
                  const unmountDt = performance.now() - u0;
                  return { mountDt, unmountDt };
                })()"#,
            )?;
            if i >= 2 {
                cold_ms.push(v["mountDt"].as_f64().unwrap_or(0.0));
                unmount_ms.push(v["unmountDt"].as_f64().unwrap_or(0.0));
            }
        }
        // Warm (same navigation with module cache already populated)
        cdp.call(
            "Network.setCacheDisabled",
            json!({ "cacheDisabled": false }),
        )?;
        cdp.navigate_and_wait(&server.url("/bench.html"))?;
        wait_ready(&mut cdp)?;
        for i in 0..(runs + 2) {
            let v = cdp.eval_promise(
                r#"(async () => {
                  const root = document.getElementById('app');
                  const t0 = performance.now();
                  const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
                  const mountDt = performance.now() - t0;
                  h.unmount();
                  return { mountDt };
                })()"#,
            )?;
            cdp.gc()?;
            if i >= 2 {
                warm_ms.push(v["mountDt"].as_f64().unwrap_or(0.0));
            }
        }
    }

    // 2. Repeated mount/unmount in one document (20 cycles unretained; plus 20 cycles retained for post-fix)
    let mut rep_unret_m = Vec::with_capacity(runs);
    let mut rep_unret_u = Vec::with_capacity(runs);
    {
        let mut cdp = SimpleCdp::launch(chrome_bin, &format!("{label}-rep-unret"))?;
        cdp.navigate_and_wait(&server.url("/bench.html"))?;
        wait_ready(&mut cdp)?;
        for i in 0..(runs + 2) {
            let v = cdp.eval_promise(
                r#"(async () => {
                  const root = document.getElementById('app');
                  const t0 = performance.now();
                  const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
                  const mDt = performance.now() - t0;
                  const u0 = performance.now();
                  h.unmount();
                  const uDt = performance.now() - u0;
                  return { mDt, uDt };
                })()"#,
            )?;
            cdp.gc()?;
            if i >= 2 {
                rep_unret_m.push(v["mDt"].as_f64().unwrap_or(0.0));
                rep_unret_u.push(v["uDt"].as_f64().unwrap_or(0.0));
            }
        }
    }

    let (rep_ret_m, rep_ret_u) = if measure_retained_loop {
        let mut rm = Vec::with_capacity(runs);
        let mut ru = Vec::with_capacity(runs);
        let mut cdp = SimpleCdp::launch(chrome_bin, &format!("{label}-rep-ret"))?;
        cdp.navigate_and_wait(&server.url("/bench.html"))?;
        wait_ready(&mut cdp)?;
        let _ = cdp.eval_json("window.__kept = []; true")?;
        for i in 0..(runs + 2) {
            let v = cdp.eval_promise(
                r#"(async () => {
                  const root = document.getElementById('app');
                  const t0 = performance.now();
                  const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
                  const mDt = performance.now() - t0;
                  window.__kept.push(h);
                  const u0 = performance.now();
                  h.unmount();
                  const uDt = performance.now() - u0;
                  return { mDt, uDt };
                })()"#,
            )?;
            cdp.gc()?;
            if i >= 2 {
                rm.push(v["mDt"].as_f64().unwrap_or(0.0));
                ru.push(v["uDt"].as_f64().unwrap_or(0.0));
            }
        }
        (Some(summarize_times(&rm)), Some(summarize_times(&ru)))
    } else {
        (None, None)
    };

    // 3. Separate WeakRef & JS heap retention check (unretained vs retained disposal)
    let (live_unret, live_ret, js_heap_after_gc) = {
        let mut cdp = SimpleCdp::launch(chrome_bin, &format!("{label}-mem"))?;
        cdp.navigate_and_wait(&server.url("/track.html"))?;
        wait_ready(&mut cdp)?;
        let _ = cdp.eval_promise(
            r#"(async () => {
              const root = document.getElementById('app');
              const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
              h.unmount();
              return true;
            })()"#,
        )?;
        cdp.gc()?;
        cdp.gc()?;
        let u_cnt = cdp.eval_json("window.__countLive().liveMemories")?;

        let _ = cdp.eval_promise(
            r#"(async () => {
              const root = document.getElementById('app');
              const h = await window.__wodgetShell.mount(root, { config: './manifest.json' });
              window.__retained.push(h);
              h.unmount();
              return true;
            })()"#,
        )?;
        cdp.gc()?;
        cdp.gc()?;
        let r_cnt = cdp.eval_json(
            "({ lm: window.__countLive().liveMemories, heap: (performance && performance.memory) ? performance.memory.usedJSHeapSize : 0 })",
        )?;
        (
            u_cnt.as_u64().unwrap_or(0),
            r_cnt["lm"].as_u64().unwrap_or(0),
            r_cnt["heap"].as_u64().unwrap_or(0),
        )
    };

    Ok(ActorCountSideMetrics {
        cold_mount_ms: summarize_times(&cold_ms),
        warm_mount_ms: summarize_times(&warm_ms),
        unmount_ms: summarize_times(&unmount_ms),
        repeated_unretained_mount_ms: summarize_times(&rep_unret_m),
        repeated_unretained_unmount_ms: summarize_times(&rep_unret_u),
        repeated_retained_mount_ms: rep_ret_m,
        repeated_retained_unmount_ms: rep_ret_u,
        live_wasm_memories_after_unretained_disposal: live_unret,
        live_wasm_memories_after_retained_disposal: live_ret,
        js_heap_used_bytes_after_gc: js_heap_after_gc,
        raw_cold_mount_ms: cold_ms,
        raw_warm_mount_ms: warm_ms,
        raw_unmount_ms: unmount_ms,
    })
}

fn measure_interaction_side(
    chrome_bin: &Path,
    bundle_dir: &Path,
    label: &str,
    events: usize,
) -> Result<Vec<f64>, String> {
    let mut pages = BTreeMap::new();
    pages.insert("/bench.html".to_owned(), BENCH_PAGE_HTML.to_owned());
    let server = KeepAliveServer::spawn(bundle_dir, pages);
    let mut cdp = SimpleCdp::launch(chrome_bin, label)?;
    cdp.navigate_and_wait(&server.url("/bench.html"))?;
    wait_ready(&mut cdp)?;

    let samples = cdp.eval_promise(&format!(
        r#"(async () => {{
          const root = document.getElementById('app');
          const h = await window.__wodgetShell.mount(root, {{ config: './manifest.json' }});
          const btn = root.querySelector('button');
          // Warmup 5 clicks
          for (let i = 0; i < 5; i++) btn.click();
          const out = [];
          for (let i = 0; i < {events}; i++) {{
            const t0 = performance.now();
            btn.click();
            out.push(performance.now() - t0);
          }}
          h.unmount();
          return out;
        }})()"#
    ))?;
    Ok(samples
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_f64())
        .collect())
}

pub fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut repo_root = PathBuf::from(".");
    let mut before_exe: Option<PathBuf> = None;
    let mut after_exe: Option<PathBuf> = None;
    let mut out_json = PathBuf::from(
        "harnesses/phase-4-5-bench/results/phase-4-5-lifecycle-remediation-bench.json",
    );
    let mut runs = 20usize;
    let mut compiler_runs = 15usize;
    let mut interaction_events = 50usize;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--repo" => {
                i += 1;
                repo_root = PathBuf::from(&args[i]);
            }
            "--before-exe" => {
                i += 1;
                before_exe = Some(PathBuf::from(&args[i]));
            }
            "--after-exe" => {
                i += 1;
                after_exe = Some(PathBuf::from(&args[i]));
            }
            "--out" => {
                i += 1;
                out_json = PathBuf::from(&args[i]);
            }
            "--runs" => {
                i += 1;
                runs = args[i].parse()?;
            }
            "--compiler-runs" => {
                i += 1;
                compiler_runs = args[i].parse()?;
            }
            "--interaction-events" => {
                i += 1;
                interaction_events = args[i].parse()?;
            }
            other => return Err(format!("unknown lifecycle-bench arg: {other}").into()),
        }
        i += 1;
    }

    let repo_root = fs::canonicalize(&repo_root)?;
    let before_exe = before_exe.ok_or("missing --before-exe")?;
    let after_exe = after_exe.unwrap_or_else(|| repo_root.join("target/release/wodget.exe"));
    let chrome_bin = find_chromium().ok_or("Chromium executable not found")?;
    let chrome_ver = chromium_version(&chrome_bin);

    // Stage release WASM runtime dir once
    let work_dir =
        std::env::temp_dir().join(format!("wodget-lifecycle-bench-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work_dir);
    let rt_dir = work_dir.join("rt");
    fs::create_dir_all(&rt_dir)?;
    for (src_rel, dst_name) in [
        (
            "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime.wasm",
            "actor_wasm_runtime.wasm",
        ),
        (
            "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime_core.wasm",
            "actor_wasm_runtime_core.wasm",
        ),
        (
            "crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm",
            "fetch_broker_wasm.wasm",
        ),
    ] {
        fs::copy(repo_root.join(src_rel), rt_dir.join(dst_name))?;
    }

    let stage_dir = work_dir.join("workloads");
    let bundles_dir = work_dir.join("bundles");
    fs::create_dir_all(&stage_dir)?;
    fs::create_dir_all(&bundles_dir)?;

    // Generate 1, 8, 32, 64 sparse actor workloads + browser_interactive_3a
    let mut sparse_wls = BTreeMap::new();
    for n in [1usize, 8, 32, 64] {
        let wl = generate_actor_sweep_sparse(&stage_dir.join(format!("sparse_{n}")), n)?;
        compile_with_cli(
            &before_exe,
            &rt_dir,
            &wl.source,
            &wl.policy,
            &bundles_dir.join(format!("before_sparse_{n}")),
            &repo_root,
            None,
            None,
        )?;
        compile_with_cli(
            &after_exe,
            &rt_dir,
            &wl.source,
            &wl.policy,
            &bundles_dir.join(format!("after_sparse_{n}")),
            &repo_root,
            None,
            None,
        )?;
        sparse_wls.insert(n, wl);
    }

    let inter_wl = generate_browser_interactive_app(&stage_dir.join("interactive_3a"))?;
    compile_with_cli(
        &before_exe,
        &rt_dir,
        &inter_wl.source,
        &inter_wl.policy,
        &bundles_dir.join("before_inter_3a"),
        &repo_root,
        None,
        None,
    )?;
    compile_with_cli(
        &after_exe,
        &rt_dir,
        &inter_wl.source,
        &inter_wl.policy,
        &bundles_dir.join("after_inter_3a"),
        &repo_root,
        None,
        None,
    )?;

    // 1. Pre-fix positive control (64-actor retained handle -> OOM on mount #2 -> drop + GC -> recovery)
    eprintln!("[lifecycle-bench] Running pre-fix positive control on sweep_sparse_64a...");
    let positive_control = run_positive_control(
        &chrome_bin,
        &before_exe,
        &bundles_dir.join("before_sparse_64"),
    )?;
    eprintln!(
        "[lifecycle-bench] Positive control: after_m1_gc_mem={} mount2_failed={} at_fail_mem={} after_drop_mem={} mount3_ok={}",
        positive_control.after_mount1_unmount_gc_live_memories,
        positive_control.mount2_failed,
        positive_control.mount2_failure_live_memories,
        positive_control.after_drop_and_gc_live_memories,
        positive_control.mount3_after_drop_succeeded
    );

    // 2. 1, 8, 32, 64 isolated actors before vs after
    let mut actor_scaling = Vec::new();
    for n in [1usize, 8, 32, 64] {
        eprintln!(
            "[lifecycle-bench] Measuring {n}-actor isolated startup/teardown/memory (n={runs})..."
        );
        let before = measure_actor_side(
            &chrome_bin,
            &bundles_dir.join(format!("before_sparse_{n}")),
            &format!("b{n}"),
            runs,
            false,
        )?;
        let after = measure_actor_side(
            &chrome_bin,
            &bundles_dir.join(format!("after_sparse_{n}")),
            &format!("a{n}"),
            runs,
            true,
        )?;
        actor_scaling.push(ActorCountComparison {
            actor_count: n,
            cold_median_delta_pct: round3(pct_delta(
                after.cold_mount_ms.median_ms,
                before.cold_mount_ms.median_ms,
            )),
            warm_median_delta_pct: round3(pct_delta(
                after.warm_mount_ms.median_ms,
                before.warm_mount_ms.median_ms,
            )),
            unmount_median_delta_pct: round3(pct_delta(
                after.unmount_ms.median_ms,
                before.unmount_ms.median_ms,
            )),
            repeated_mount_median_delta_pct: round3(pct_delta(
                after.repeated_unretained_mount_ms.median_ms,
                before.repeated_unretained_mount_ms.median_ms,
            )),
            before,
            after,
        });
    }

    // 3. Interaction / rendering latency (browser_interactive_3a)
    eprintln!(
        "[lifecycle-bench] Measuring interaction/render latency (events={interaction_events})..."
    );
    let before_inter = measure_interaction_side(
        &chrome_bin,
        &bundles_dir.join("before_inter_3a"),
        "inter-before",
        interaction_events,
    )?;
    let after_inter = measure_interaction_side(
        &chrome_bin,
        &bundles_dir.join("after_inter_3a"),
        "inter-after",
        interaction_events,
    )?;
    let b_is = summarize_times(&before_inter);
    let a_is = summarize_times(&after_inter);
    let interaction = InteractionComparison {
        workload: "browser_interactive_3a".to_owned(),
        events_per_side: interaction_events,
        median_delta_pct: round3(pct_delta(a_is.median_ms, b_is.median_ms)),
        p95_delta_pct: round3(pct_delta(a_is.p95_ms, b_is.p95_ms)),
        before_commit_ms: b_is,
        after_commit_ms: a_is,
        before_raw_ms: before_inter,
        after_raw_ms: after_inter,
    };

    // 4. Emitted DOM shell raw & gzip sizes across representative workloads
    let mut shell_sizes = Vec::new();
    let example_apps = [
        (
            "ui-controls",
            repo_root.join("examples/ui-controls/app.wodget"),
            repo_root.join("examples/ui-controls/policy.json"),
            Some(repo_root.as_path()),
            Some("web-uix-1"),
        ),
        (
            "crm-board",
            repo_root.join("examples/crm-board/app.wodget"),
            repo_root.join("examples/crm-board/policy.json"),
            None,
            None,
        ),
        (
            "plan-review",
            repo_root.join("examples/plan-review/app.wodget"),
            repo_root.join("examples/plan-review/policy.json"),
            Some(repo_root.as_path()),
            Some("web-uix-1"),
        ),
    ];
    for (id, src, pol, root_opt, prof_opt) in &example_apps {
        compile_with_cli(
            &before_exe,
            &rt_dir,
            src,
            pol,
            &bundles_dir.join(format!("before_{id}")),
            &repo_root,
            *root_opt,
            *prof_opt,
        )?;
        compile_with_cli(
            &after_exe,
            &rt_dir,
            src,
            pol,
            &bundles_dir.join(format!("after_{id}")),
            &repo_root,
            *root_opt,
            *prof_opt,
        )?;
    }
    for (label, b_dir, a_dir) in [
        (
            "sweep_sparse_64a",
            bundles_dir.join("before_sparse_64"),
            bundles_dir.join("after_sparse_64"),
        ),
        (
            "browser_interactive_3a",
            bundles_dir.join("before_inter_3a"),
            bundles_dir.join("after_inter_3a"),
        ),
        (
            "ui-controls",
            bundles_dir.join("before_ui-controls"),
            bundles_dir.join("after_ui-controls"),
        ),
        (
            "crm-board",
            bundles_dir.join("before_crm-board"),
            bundles_dir.join("after_crm-board"),
        ),
        (
            "plan-review",
            bundles_dir.join("before_plan-review"),
            bundles_dir.join("after_plan-review"),
        ),
    ] {
        let b_bytes = fs::read(b_dir.join("dom-shell.mjs"))?;
        let a_bytes = fs::read(a_dir.join("dom-shell.mjs"))?;
        let b_gz = gzip_bytes(&b_bytes).len() as u64;
        let a_gz = gzip_bytes(&a_bytes).len() as u64;
        shell_sizes.push(ShellSizeComparison {
            workload: label.to_owned(),
            before_raw_bytes: b_bytes.len() as u64,
            after_raw_bytes: a_bytes.len() as u64,
            raw_delta_bytes: a_bytes.len() as i64 - b_bytes.len() as i64,
            before_gzip_bytes: b_gz,
            after_gzip_bytes: a_gz,
            gzip_delta_bytes: a_gz as i64 - b_gz as i64,
        });
    }

    // 5. Representative compiler wall time & peak RSS (interleaved before/after CLI runs)
    let mut compiler = Vec::new();
    let sparse64 = sparse_wls.get(&64).unwrap();
    for (label, src, pol) in [
        (
            "crm-board",
            repo_root.join("examples/crm-board/app.wodget"),
            repo_root.join("examples/crm-board/policy.json"),
        ),
        (
            "sweep_sparse_64a",
            sparse64.source.clone(),
            sparse64.policy.clone(),
        ),
    ] {
        eprintln!(
            "[lifecycle-bench] Measuring compiler wall time & peak RSS for {label} (n={compiler_runs})..."
        );
        let mut bt = Vec::with_capacity(compiler_runs);
        let mut brss = Vec::with_capacity(compiler_runs);
        let mut bpf = Vec::with_capacity(compiler_runs);
        let mut at = Vec::with_capacity(compiler_runs);
        let mut arss = Vec::with_capacity(compiler_runs);
        let mut apf = Vec::with_capacity(compiler_runs);
        for it in 0..(compiler_runs + 2) {
            let db = bundles_dir.join(format!("cmp_b_{label}"));
            let da = bundles_dir.join(format!("cmp_a_{label}"));
            let _ = fs::remove_dir_all(&db);
            let _ = fs::remove_dir_all(&da);
            let ab = vec![
                "compile-wasm".to_owned(),
                format!("--runtime-dir={}", rt_dir.display()),
                src.to_string_lossy().into_owned(),
                pol.to_string_lossy().into_owned(),
                db.to_string_lossy().into_owned(),
            ];
            let aa = vec![
                "compile-wasm".to_owned(),
                format!("--runtime-dir={}", rt_dir.display()),
                src.to_string_lossy().into_owned(),
                pol.to_string_lossy().into_owned(),
                da.to_string_lossy().into_owned(),
            ];
            let (rb, ra) = if it % 2 == 0 {
                (
                    run_measured(&before_exe, &ab, Some(&repo_root))?,
                    run_measured(&after_exe, &aa, Some(&repo_root))?,
                )
            } else {
                let ra = run_measured(&after_exe, &aa, Some(&repo_root))?;
                let rb = run_measured(&before_exe, &ab, Some(&repo_root))?;
                (rb, ra)
            };
            if rb.exit_code != 0 || ra.exit_code != 0 {
                return Err(format!("compiler bench failed for {label}").into());
            }
            if it >= 2 {
                bt.push(rb.wall_ms);
                brss.push(rb.peak_working_set_bytes);
                bpf.push(rb.peak_pagefile_bytes);
                at.push(ra.wall_ms);
                arss.push(ra.peak_working_set_bytes);
                apf.push(ra.peak_pagefile_bytes);
            }
        }
        let bw = summarize_times(&bt);
        let aw = summarize_times(&at);
        let bm = summarize_memory(&brss, &bpf);
        let am = summarize_memory(&arss, &apf);
        compiler.push(CompilerComparison {
            workload: label.to_owned(),
            samples: compiler_runs,
            wall_median_delta_pct: round3(pct_delta(aw.median_ms, bw.median_ms)),
            rss_median_delta_pct: round3(pct_delta(
                am.peak_working_set_median_mib,
                bm.peak_working_set_median_mib,
            )),
            before_wall_ms: bw,
            after_wall_ms: aw,
            before_memory: bm,
            after_memory: am,
            before_raw_wall_ms: bt,
            after_raw_wall_ms: at,
        });
    }

    let report = LifecycleBenchReport {
        chromium: chrome_ver,
        before_exe: before_exe.display().to_string(),
        after_exe: after_exe.display().to_string(),
        positive_control,
        actor_scaling,
        interaction,
        shell_sizes,
        compiler,
    };

    if let Some(parent) = out_json.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&out_json, serde_json::to_string_pretty(&report)?)?;
    eprintln!("[lifecycle-bench] Wrote report to {}", out_json.display());
    let _ = fs::remove_dir_all(&work_dir);
    Ok(())
}
