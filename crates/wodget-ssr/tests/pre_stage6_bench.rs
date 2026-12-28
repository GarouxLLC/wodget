//! Focused 7-workload comparative benchmark: Pre-Stage 6 HEAD vs `b88ebac`.
//!
//! Run explicitly with:
//!   WODGET_BASELINE_DIR=<path-to-b88ebac-worktree> \
//!     cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml \
//!       --test pre_stage6_bench -- --ignored --test-threads=1 --nocapture

#![forbid(unsafe_code)]

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
    providers::neutral::doc_markdown,
    wasm::{WasmBundle, WasmEmitOptions, compile_wasm, compile_wasm_neutral},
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

fn baseline_dir() -> PathBuf {
    let raw = env::var_os("WODGET_BASELINE_DIR")
        .expect("set WODGET_BASELINE_DIR to the built b88ebac worktree");
    PathBuf::from(raw)
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-p6-bench-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn read_wasm(root: &Path, crate_rel: &str, target: &str, name: &str) -> Vec<u8> {
    let p = root
        .join(crate_rel)
        .join("target")
        .join(target)
        .join("release")
        .join(name);
    fs::read(&p).unwrap_or_else(|e| panic!("expected release wasm at {}: {e}", p.display()))
}

fn stage_head_runtime_dir() -> PathBuf {
    static STAGED: OnceLock<PathBuf> = OnceLock::new();
    STAGED
        .get_or_init(|| {
            let dir = unique_temp_dir("head-rt");
            let root = repo_root();
            let actor = read_wasm(
                &root,
                "crates/actor-wasm-runtime",
                "wasm32-wasip1",
                "actor_wasm_runtime.wasm",
            );
            let broker = read_wasm(
                &root,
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

fn stage_base_runtime_dir(base: &Path) -> PathBuf {
    let dir = unique_temp_dir("base-rt");
    let actor = read_wasm(
        base,
        "crates/actor-wasm-runtime",
        "wasm32-unknown-unknown",
        "actor_wasm_runtime.wasm",
    );
    let broker = read_wasm(
        base,
        "crates/fetch-broker-wasm",
        "wasm32-unknown-unknown",
        "fetch_broker_wasm.wasm",
    );
    fs::write(dir.join("actor_wasm_runtime.wasm"), &actor).unwrap();
    fs::write(dir.join("fetch_broker_wasm.wasm"), &broker).unwrap();
    dir
}

fn compile_baseline_wasm(
    base: &Path,
    base_rt: &Path,
    label: &str,
    source: &str,
    policy_json: &str,
    enable_ssr: bool,
) -> BTreeMap<String, (String, Vec<u8>)> {
    let work = unique_temp_dir(&format!("b88-{label}"));
    let src_path = work.join("app.wodget");
    let pol_path = work.join("policy.json");
    let out_dir = work.join("out");
    fs::write(&src_path, source).unwrap();
    fs::write(&pol_path, policy_json).unwrap();

    let exe = if cfg!(windows) {
        base.join("target/debug/wodget.exe")
    } else {
        base.join("target/debug/wodget")
    };
    let mut cmd = ProcessCommand::new(&exe);
    cmd.arg("--target-profile=web-uix-1")
        .arg("--per-actor-isolation")
        .arg("--no-minify-js")
        .arg(format!("--runtime-dir={}", base_rt.display()));
    if enable_ssr {
        cmd.arg("--enable-ssr");
    }
    cmd.arg("compile-wasm")
        .arg(&src_path)
        .arg(&pol_path)
        .arg(&out_dir);
    let out = cmd.output().expect("run baseline wodget compile-wasm");
    assert!(
        out.status.success(),
        "baseline compile-wasm {label} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let mut files = BTreeMap::new();
    load_dir_routes(&out_dir, "", &mut files);
    let _ = fs::remove_dir_all(&work);
    files
}

fn load_dir_routes(dir: &Path, prefix: &str, out: &mut BTreeMap<String, (String, Vec<u8>)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            load_dir_routes(&path, &format!("{prefix}/{name}"), out);
        } else {
            let mime = if name.ends_with(".html") {
                "text/html; charset=utf-8"
            } else if name.ends_with(".mjs") || name.ends_with(".js") {
                "text/javascript; charset=utf-8"
            } else if name.ends_with(".json") {
                "application/json; charset=utf-8"
            } else if name.ends_with(".css") {
                "text/css; charset=utf-8"
            } else if name.ends_with(".wasm") {
                "application/wasm"
            } else {
                "application/octet-stream"
            };
            out.insert(
                format!("{prefix}/{name}"),
                (mime.to_owned(), fs::read(&path).unwrap()),
            );
        }
    }
}

fn add_bundle_routes_prefixed(
    routes: &mut BTreeMap<String, (String, Vec<u8>)>,
    prefix: &str,
    bundle: &WasmBundle,
) {
    let tmp = unique_temp_dir("bundle-emit");
    bundle.write_to(&tmp).unwrap();
    load_dir_routes(&tmp, prefix, routes);
    let _ = fs::remove_dir_all(&tmp);
}

fn add_map_prefixed(
    routes: &mut BTreeMap<String, (String, Vec<u8>)>,
    prefix: &str,
    src: BTreeMap<String, (String, Vec<u8>)>,
) {
    for (k, v) in src {
        routes.insert(format!("{prefix}{k}"), v);
    }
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
        stream.set_read_timeout(Some(Duration::from_secs(120)))?;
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
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if Instant::now() > deadline {
                return Err(format!("CDP {method} timed out").into());
            }
            let msg = self.recv_frame()?;
            if msg.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = msg.get("error") {
                    return Err(format!("CDP {method} error: {err}").into());
                }
                return Ok(msg["result"].clone());
            }
            if msg.get("method").and_then(Value::as_str) == Some("Runtime.exceptionThrown") {
                self.console_errors.push(msg["params"].to_string());
            }
        }
    }

    fn eval_promise(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({
                "expression": expr,
                "awaitPromise": true,
                "returnByValue": true
            }),
        )?;
        if let Some(ex) = res.get("exceptionDetails") {
            return Err(format!("JS exception: {ex}").into());
        }
        Ok(res["result"]["value"].clone())
    }
}

struct BrowserSession {
    child: std::process::Child,
    work_dir: PathBuf,
    cdp: CdpClient,
}

impl BrowserSession {
    fn launch() -> Self {
        let browser_bin = find_browser();
        let work_dir = unique_temp_dir("chrome");
        let profile = work_dir.join("profile");
        fs::create_dir_all(&profile).unwrap();
        let child = ProcessCommand::new(&browser_bin)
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
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("launch Chromium");
        let active_port = profile.join("DevToolsActivePort");
        let mut cdp = CdpClient::connect_when_ready(&active_port, Duration::from_secs(15))
            .expect("connect CDP");
        cdp.call("Page.enable", json!({})).unwrap();
        cdp.call("Runtime.enable", json!({})).unwrap();
        Self {
            child,
            work_dir,
            cdp,
        }
    }

    fn navigate(&mut self, url: &str) {
        self.cdp
            .call("Page.navigate", json!({ "url": url }))
            .unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            if let Ok(Value::Bool(true)) = self
                .cdp
                .eval_promise("Promise.resolve(document.readyState === 'complete')")
            {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out navigating to {url}");
    }
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.work_dir);
    }
}

struct BenchServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    port: u16,
}

impl BenchServer {
    fn start(
        routes: BTreeMap<String, (String, Vec<u8>)>,
        head_doc_payload: Vec<u8>,
        base_doc_payload: Vec<u8>,
    ) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let routes = Arc::new(routes);
        let head_doc = Arc::new(head_doc_payload);
        let base_doc = Arc::new(base_doc_payload);
        thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { break };
                let routes = Arc::clone(&routes);
                let head_doc = Arc::clone(&head_doc);
                let base_doc = Arc::clone(&base_doc);
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut req = Vec::new();
                    let mut buf = [0u8; 2048];
                    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                        let Ok(n) = stream.read(&mut buf) else { return };
                        if n == 0 {
                            return;
                        }
                        req.extend_from_slice(&buf[..n]);
                    }
                    let head = String::from_utf8_lossy(&req);
                    let first = head.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("GET");
                    let raw_path = parts.next().unwrap_or("/");
                    let path = raw_path.split('?').next().unwrap_or(raw_path);
                    if method == "POST"
                        && (path == "/demo-api/document_load"
                            || path == "/demo-api/document_load_base")
                    {
                        let payload = if path == "/demo-api/document_load_base" {
                            &base_doc
                        } else {
                            &head_doc
                        };
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = stream.write_all(payload);
                        return;
                    }
                    if let Some((mime, body)) = routes.get(path) {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(body);
                    } else {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot found"
                        );
                    }
                });
            }
        });
        Self {
            base_url: format!("http://127.0.0.1:{port}"),
            stop,
            port,
        }
    }
}

impl Drop for BenchServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

struct EmptyTransport;
impl SsrTransport for EmptyTransport {
    fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
        SsrQueryOutcome::OkJson("{}".to_owned())
    }
}

fn empty_policy_for_actors(names: &[String]) -> String {
    let mut actors = serde_json::Map::new();
    for n in names {
        actors.insert(n.clone(), json!({ "reads": [], "uses": [] }));
    }
    json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {},
        "providers": {},
        "operations": {},
        "actors": actors
    })
    .to_string()
}

fn gen_grid_app_source(rows: usize, cols: usize) -> String {
    let row_items: String = (0..rows)
        .map(|i| format!("{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let col_items: String = (0..cols)
        .map(|i| format!("{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"
app "GridMountBench" {{
  layout workspace;
  actor main {{
    state rows: list<number> = [{row_items}];
    state cols: list<number> = [{col_items}];
    state tick: number = 0;
    action bump() {{ set tick = tick + 1; }}
    view {{
      <section class="grid-root">
        <button class="bump-btn" on:click={{bump()}}>Bump</button>
        <span class="tick-out">{{tick}}</span>
        <div class="grid">
          {{#each rows as r key r}}
            <div class="row">
              {{#each cols as c key c}}
                <span class="cell">{{tick}}</span>
              {{/each}}
            </div>
          {{/each}}
        </div>
      </section>
    }}
  }}
}}
"#
    )
}

fn gen_keyed_list_source(initial_len: usize) -> String {
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < initial_len {
        let end = (start + 400).min(initial_len);
        let csv: String = (start..end)
            .map(|i| format!("k{i}"))
            .collect::<Vec<_>>()
            .join(",");
        chunks.push(format!("split(\"{csv}\", \",\")"));
        start = end;
    }
    let seed_expr = if chunks.len() == 1 {
        chunks[0].clone()
    } else {
        format!("flatten([{}])", chunks.join(", "))
    };
    format!(
        r#"
app "KeyedListBench" {{
  layout workspace;
  actor main {{
    state items: list<text> = [];
    state next_key: text = "n";
    action seed() {{
      set items = {seed_expr};
    }}
    action insert_head() {{
      set items = append(items, next_key);
      set next_key = next_key + "x";
    }}
    action reverse_list() {{
      set items = reverse(items);
    }}
    action remove_head() {{
      set items = drop(items, 1);
    }}
    view {{
      <section class="list-root">
        <button class="seed-btn" on:click={{seed()}}>Seed</button>
        <button class="ins-btn" on:click={{insert_head()}}>Ins</button>
        <button class="rev-btn" on:click={{reverse_list()}}>Rev</button>
        <button class="rem-btn" on:click={{remove_head()}}>Rem</button>
        <span class="len-out">{{next_key}}</span>
        <ul class="rows">
          {{#each items as it key it}}
            <li class="row-item">{{it}}</li>
          {{/each}}
        </ul>
      </section>
    }}
  }}
}}
"#
    )
}

fn gen_multi_actor_ssr_source(n: usize) -> (String, String) {
    let mut names = Vec::with_capacity(n);
    let mut actors_src = String::new();
    for i in 0..n {
        let name = format!("a{i}");
        actors_src.push_str(&format!(
            r#"
  actor {name} {{
    state count: number = {i};
    action bump() {{ set count = count + 1; }}
    view {{
      <section class="actor-card">
        <span class="card-title">{name}</span>
        <span class="card-count">{{count}}</span>
        <button class="card-btn" on:click={{bump()}}>+</button>
      </section>
    }}
  }}
"#
        ));
        names.push(name);
    }
    let src = format!("app \"MultiActorSsr{n}\" {{\n  layout workspace;\n{actors_src}}}\n");
    (src, empty_policy_for_actors(&names))
}

#[test]
#[ignore = "comparative Pre-Stage 6 HEAD vs b88ebac 7-workload Chromium benchmark"]
fn cdp_pre_stage6_comparative_7_workloads() {
    let base = baseline_dir();
    let head_rt = stage_head_runtime_dir();
    let base_rt = stage_base_runtime_dir(&base);
    let head_root = repo_root();

    let mut routes: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    let single_pol_str = empty_policy_for_actors(&["main".to_owned()]);
    let single_pol = WodgetPolicy::from_json(&single_pol_str).unwrap();

    // Serve HEAD release fetch_broker_wasm.wasm directly for W1 & W6 microbenches
    let head_broker_wasm = read_wasm(
        &head_root,
        "crates/fetch-broker-wasm",
        "wasm32-unknown-unknown",
        "fetch_broker_wasm.wasm",
    );
    routes.insert(
        "/bench/head_broker.wasm".to_owned(),
        ("application/wasm".to_owned(), head_broker_wasm),
    );

    // Workload 1 & 2: Grid mount & ordinary patch apps (10, 100, 1k, 10k, 50k nodes)
    // Nodes per grid: 1 row * cols spans * 2 (span+text) + overhead:
    //   p10:   1x5   -> 10 text patches (tick) + 1 span = 11 text updates? Actually 1x10 = 10 cells!
    //   p100:  1x100 -> 100 cells!
    //   p1000: 10x100 -> 1,000 cells (~2,020 nodes)!
    //   m1k:   20x25 -> ~1,025 nodes
    //   m10k:  100x50 -> ~10,105 nodes
    //   m50k:  250x100 -> ~50,255 nodes
    for (tag, rows, cols) in [
        ("p10", 1usize, 10usize),
        ("p100", 1, 100),
        ("p1000", 10, 100),
        ("m1k", 20, 25),
        ("m10k", 100, 50),
        ("m50k", 250, 100),
    ] {
        let src = gen_grid_app_source(rows, cols);
        let mut hb = compile_wasm(
            &src,
            &single_pol,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: false,
                per_actor_isolation: true,
                minify_js: false,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        hb.attach_runtime_dir(&head_rt).unwrap();
        add_bundle_routes_prefixed(&mut routes, &format!("/head/{tag}"), &hb);

        let bb = compile_baseline_wasm(&base, &base_rt, tag, &src, &single_pol_str, false);
        add_map_prefixed(&mut routes, &format!("/base/{tag}"), bb);
    }

    // Workload 3: Keyed list (100, 500, 2000 items)
    for (tag, len) in [("k100", 100usize), ("k500", 500), ("k2000", 2000)] {
        let src = gen_keyed_list_source(len);
        let mut hb = compile_wasm(
            &src,
            &single_pol,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: false,
                per_actor_isolation: true,
                minify_js: false,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        hb.attach_runtime_dir(&head_rt).unwrap();
        add_bundle_routes_prefixed(&mut routes, &format!("/head/{tag}"), &hb);

        let bb = compile_baseline_wasm(&base, &base_rt, tag, &src, &single_pol_str, false);
        add_map_prefixed(&mut routes, &format!("/base/{tag}"), bb);
    }

    // Workload 4: Repeated subtree replacement (nodes + listeners + host view)
    let cleanup_src = r#"
app "SubtreeReplaceBench" {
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
    let cleanup_pol_str = r#"{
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
}"#;
    let cleanup_pol = WodgetPolicy::from_json(cleanup_pol_str).unwrap();
    let mut h_cleanup = compile_wasm(
        cleanup_src,
        &cleanup_pol,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    h_cleanup.attach_runtime_dir(&head_rt).unwrap();
    add_bundle_routes_prefixed(&mut routes, "/head/cleanup", &h_cleanup);
    let b_cleanup = compile_baseline_wasm(
        &base,
        &base_rt,
        "cleanup",
        cleanup_src,
        cleanup_pol_str,
        false,
    );
    add_map_prefixed(&mut routes, "/base/cleanup", b_cleanup);

    // Workload 5: SSR adoption across 1, 8, 32, and 64 actors
    let mut ssr_htmls = serde_json::Map::new();
    for n in [1usize, 8, 32, 64] {
        let (src, pol_str) = gen_multi_actor_ssr_source(n);
        let pol = WodgetPolicy::from_json(&pol_str).unwrap();
        let mut hb = compile_wasm(
            &src,
            &pol,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: true,
                minify_js: false,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        hb.attach_runtime_dir(&head_rt).unwrap();
        let ssr_bundle = SsrBundle::from_wasm_bundle(&hb).unwrap();
        let mut actor_eng = InProcessActorEngine::new();
        let mut broker_eng = InProcessBrokerEngine::new();
        let mut html_out = Vec::new();
        stream_page(
            &ssr_bundle,
            &SsrRequest {
                path: "/".to_owned(),
                host: Some(SsrHostContext::default()),
                ssr_deadline_ms: 5_000,
                ..SsrRequest::default()
            },
            &mut actor_eng,
            &mut broker_eng,
            Arc::new(EmptyTransport),
            &mut html_out,
        )
        .unwrap();
        let html_str = String::from_utf8(html_out).unwrap();
        ssr_htmls.insert(format!("a{n}"), Value::String(html_str));
        add_bundle_routes_prefixed(&mut routes, &format!("/head/ssr{n}"), &hb);

        let bb = compile_baseline_wasm(&base, &base_rt, &format!("ssr{n}"), &src, &pol_str, true);
        add_map_prefixed(&mut routes, &format!("/base/ssr{n}"), bb);
    }

    // Workload 7: Document editor typing & undo (HEAD with doc_markdown_v1.wasm + 256 KiB cap vs b88ebac)
    let doc_md_wasm = read_wasm(
        &head_root,
        "crates/doc-capabilities",
        "wasm32-unknown-unknown",
        "doc_markdown_v1.wasm",
    );
    let doc_md_digest = sha256_hex(&doc_md_wasm);
    let head_ed_src =
        fs::read_to_string(head_root.join("examples/uix-document-editor.wodget")).unwrap();
    let head_ed_pol_str =
        fs::read_to_string(head_root.join("examples/uix-document-editor-policy.json")).unwrap();
    let head_ed_pol = WodgetPolicy::from_json(&head_ed_pol_str).unwrap();
    let (ed_inputs, ed_approval) =
        doc_markdown::admission_for_policy(&head_ed_pol, &doc_md_digest).unwrap();
    let ed_op_ids = doc_markdown::op_ids_for_policy(&head_ed_pol);
    let h_ed = compile_wasm_neutral(
        &head_ed_src,
        &head_ed_pol,
        Profile::Uix1,
        &ed_inputs,
        &ed_approval,
        &WasmEmitOptions {
            embed: false,
            minify_js: false,
            runtime_dir: Some(head_rt.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    add_bundle_routes_prefixed(&mut routes, "/head/editor", &h_ed);
    routes.insert(
        "/platform-caps/doc-markdown-v1.wasm".to_owned(),
        ("application/wasm".to_owned(), doc_md_wasm),
    );
    let base_ed_src = fs::read_to_string(base.join("examples/uix-document-editor.wodget")).unwrap();
    let base_ed_pol_str = fs::read_to_string(base.join("examples/uix-document-editor-policy.json"))
        .unwrap()
        .replace("/demo-api/document_load", "/demo-api/document_load_base");
    let b_ed = compile_baseline_wasm(
        &base,
        &base_rt,
        "editor",
        &base_ed_src,
        &base_ed_pol_str,
        false,
    );
    add_map_prefixed(&mut routes, "/base/editor", b_ed);

    // Build a realistic ~10 KiB Markdown document for Workload 7 so 64 full snapshots exceed 600 KiB
    let mut big_md = String::from(
        "# Architecture Notes\n\nThis paragraph has **formatted** text for live typing.\n\n",
    );
    for i in 0..32 {
        big_md.push_str(&format!(
            "## Section {i}\n\nParagraph {i} contains realistic documentation prose describing runtime isolation, deterministic patch validation, bounded undo history budgets, and progressive SSR hydration semantics across actors.\n\n"
        ));
    }
    let head_doc_rec = wodget::providers::document_fixture::markdown_to_doc_record(&big_md)
        .expect("parse head doc");
    let head_doc_payload = serde_json::to_vec(&json!({
        "document": head_doc_rec,
        "source": big_md,
    }))
    .unwrap();
    let base_parsed = wodget::values::documents::parse(
        &big_md,
        wodget::values::documents::Format::Markdown,
        wodget::values::documents::ParseOptions::default(),
        &wodget::values::documents::NoLinks,
    )
    .expect("parse base doc")
    .document;
    let base_wire: Value = serde_json::from_str(base_parsed.canonical()).unwrap();
    let base_doc_payload = serde_json::to_vec(&json!({
        "document": base_wire,
        "source": big_md,
    }))
    .unwrap();

    routes.insert(
        "/bench/ssr_htmls.json".to_owned(),
        (
            "application/json; charset=utf-8".to_owned(),
            serde_json::to_vec(&Value::Object(ssr_htmls)).unwrap(),
        ),
    );
    let harness_html = format!(
        r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Pre-Stage 6 Comparative Bench</title></head>
<body>
<div id="stage"></div>
<script type="module">
const ED_BINDING = {ed_binding};
const ED_OP_IDS = {ed_op_ids};
const SSR_HTMLS = await (await fetch('/bench/ssr_htmls.json')).json();

function percentile(arr, p) {{
  const s = [...arr].sort((a, b) => a - b);
  if (!s.length) return 0;
  const idx = Math.min(s.length - 1, Math.floor((p / 100) * (s.length - 1)));
  return Number(s[idx].toFixed(3));
}}

function u32le(v) {{
  return [v & 255, (v >>> 8) & 255, (v >>> 16) & 255, (v >>> 24) & 255];
}}
function pushStr(arr, s) {{
  const b = new TextEncoder().encode(s);
  arr.push(...u32le(b.length));
  for (let i = 0; i < b.length; i++) arr.push(b[i]);
}}
function makeWasiImports(getMem) {{
  return {{
    wasi_snapshot_preview1: {{
      fd_write: () => 0,
      fd_close: () => 0,
      fd_seek: () => 0,
      environ_get: () => 0,
      environ_sizes_get: (c, b) => {{ const v = new DataView(getMem().buffer); v.setUint32(c, 0, true); v.setUint32(b, 0, true); return 0; }},
      proc_exit: () => {{}},
      random_get: (p, l) => {{ new Uint8Array(getMem().buffer, p, l).fill(7); return 0; }},
      clock_time_get: (_id, _p, out) => {{ new DataView(getMem().buffer).setBigUint64(out, 0n, true); return 0; }},
    }},
  }};
}}

async function mountBundle(prefix, extraOpts = {{}}) {{
  const stage = document.getElementById('stage');
  stage.replaceChildren();
  const root = document.createElement('div');
  stage.appendChild(root);
  const mod = await import(`${{prefix}}/dom-shell.mjs`);
  const t0 = performance.now();
  const handle = await mod.mount(root, {{
    config: `${{prefix}}/manifest.json`,
    ...extraOpts,
  }});
  const mountMs = performance.now() - t0;
  return {{ root, handle, mountMs }};
}}

window.__runBench1 = async function() {{
  // 1a. Isolated broker_validate_frame p50 & p95 on HEAD release WASM (10, 100, 1000 ordinary OP_SET_TEXT patches)
  const wasmBytes = await (await fetch('/bench/head_broker.wasm')).arrayBuffer();
  let mem = null;
  const inst = await WebAssembly.instantiate(wasmBytes, makeWasiImports(() => mem));
  const ex = inst.instance.exports;
  mem = ex.memory;
  const writeIn = (bytes) => {{
    const p = ex.broker_input_ptr(bytes.length >>> 0) >>> 0;
    new Uint8Array(mem.buffer, p, bytes.length).set(bytes);
    return bytes.length;
  }};
  const writeWfrm = (bytes) => {{
    const p = ex.broker_wfrm_input_ptr(bytes.length >>> 0) >>> 0;
    new Uint8Array(mem.buffer, p, bytes.length).set(bytes);
    return bytes.length;
  }};
  // Init 1 slot a0
  const st = [...u32le(1), ...u32le(1), ...u32le(1), ...u32le(0), 0, ...u32le(0)];
  if (ex.broker_validate_slot_table(writeIn(new Uint8Array(st))) !== 1) throw new Error('slot_table');
  const ds = [...u32le(1), ...u32le(1), ...u32le(1), ...u32le(0), 0];
  pushStr(ds, 'a0');
  ds.push(...u32le(0));
  if (ex.broker_init_dom_slots(writeIn(new Uint8Array(ds))) !== 1) throw new Error('init_dom_slots');

  // Create root + 1000 text nodes once
  const setup = [...u32le(0x5746524d), ...u32le(2001)];
  setup.push(0, ...u32le(1), ...u32le(0)); pushStr(setup, 'main');
  for (let i = 0; i < 1000; i++) {{
    const id = 2 + i;
    setup.push(2, ...u32le(id)); pushStr(setup, 'v0');
    setup.push(8, ...u32le(1), ...u32le(id), ...u32le(0));
  }}
  setup.push(...u32le(0), ...u32le(0), ...u32le(0), ...u32le(0), ...u32le(0), ...u32le(0), ...u32le(0), ...u32le(0));
  const setupBytes = new Uint8Array(setup);
  if (ex.broker_validate_frame(0, writeWfrm(setupBytes)) !== 1) throw new Error('setup frame failed');

  const valBench = {{}};
  for (const [label, nOps, iters] of [['ops_10', 10, 400], ['ops_100', 100, 300], ['ops_1000', 1000, 150]]) {{
    const f = [...u32le(0x5746524d), ...u32le(nOps)];
    for (let i = 0; i < nOps; i++) {{
      f.push(3, ...u32le(2 + i)); pushStr(f, 'v1');
    }}
    f.push(...u32le(0), ...u32le(0), ...u32le(0), ...u32le(0), ...u32le(0), ...u32le(0), ...u32le(0), ...u32le(0));
    const fb = new Uint8Array(f);
    // Warmup
    for (let w = 0; w < 30; w++) ex.broker_validate_frame(0, writeWfrm(fb));
    const samplesUs = [];
    for (let it = 0; it < iters; it++) {{
      const t0 = performance.now();
      const rc = ex.broker_validate_frame(0, writeWfrm(fb));
      const dtUs = (performance.now() - t0) * 1000;
      if (rc !== 1) throw new Error(`frame failed rc=${{rc}}`);
      samplesUs.push(dtUs);
    }}
    valBench[label] = {{ p50Us: percentile(samplesUs, 50), p95Us: percentile(samplesUs, 95), bytes: fb.length }};
  }}

  // 1b. End-to-end click->patch commit p50/p95 for 10, 100, 1000 ordinary patches (HEAD vs b88ebac)
  const e2e = {{}};
  for (const tag of ['p10', 'p100', 'p1000']) {{
    e2e[tag] = {{}};
    for (const side of ['head', 'base']) {{
      const {{ root, handle }} = await mountBundle(`/${{side}}/${{tag}}`);
      const btn = root.querySelector('.bump-btn');
      for (let w = 0; w < 5; w++) btn.click();
      const iters = tag === 'p1000' ? 25 : 60;
      const samplesMs = [];
      for (let i = 0; i < iters; i++) {{
        const t0 = performance.now();
        btn.click();
        samplesMs.push(performance.now() - t0);
      }}
      e2e[tag][side] = {{ p50Ms: percentile(samplesMs, 50), p95Ms: percentile(samplesMs, 95) }};
      handle.unmount();
    }}
  }}
  return {{ valBench, e2e }};
}};

window.__runBench2 = async function() {{
  // Initial mount of 1k, 10k, 50k nodes (time + peak WASM memory) HEAD vs b88ebac
  const out = {{}};
  for (const tag of ['m1k', 'm10k', 'm50k']) {{
    out[tag] = {{}};
    for (const side of ['head', 'base']) {{
      const runs = tag === 'm50k' ? 3 : 5;
      const times = [];
      let peakActorMem = 0;
      let peakBrokerMem = 0;
      let domCount = 0;
      for (let r = 0; r < runs; r++) {{
        const {{ root, handle, mountMs }} = await mountBundle(`/${{side}}/${{tag}}`);
        const st = handle.getStats();
        times.push(mountMs);
        peakActorMem = Math.max(peakActorMem, st.actorMemoryBytes || 0);
        peakBrokerMem = Math.max(peakBrokerMem, st.brokerMemoryBytes || 0);
        domCount = root.querySelectorAll('.cell').length;
        handle.unmount();
      }}
      out[tag][side] = {{
        p50Ms: percentile(times, 50),
        p95Ms: percentile(times, 95),
        peakActorKiB: Math.round(peakActorMem / 1024),
        peakBrokerKiB: Math.round(peakBrokerMem / 1024),
        cells: domCount,
      }};
    }}
  }}
  return out;
}};

window.__runBench3 = async function() {{
  // Keyed list insertion, reorder (reverse), and removal at 100, 500, 2000 items
  const out = {{}};
  for (const tag of ['k100', 'k500', 'k2000']) {{
    out[tag] = {{}};
    for (const side of ['head', 'base']) {{
      const {{ root, handle }} = await mountBundle(`/${{side}}/${{tag}}`);
      root.querySelector('.seed-btn').click();
      const ins = root.querySelector('.ins-btn');
      const rev = root.querySelector('.rev-btn');
      const rem = root.querySelector('.rem-btn');
      const iters = tag === 'k2000' ? 10 : 25;
      const insMs = [], revMs = [], remMs = [];
      for (let i = 0; i < iters; i++) {{
        let t0 = performance.now(); ins.click(); insMs.push(performance.now() - t0);
        t0 = performance.now(); rev.click(); revMs.push(performance.now() - t0);
        t0 = performance.now(); rem.click(); remMs.push(performance.now() - t0);
      }}
      out[tag][side] = {{
        insP50Ms: percentile(insMs, 50),
        revP50Ms: percentile(revMs, 50),
        remP50Ms: percentile(remMs, 50),
      }};
      handle.unmount();
    }}
  }}
  return out;
}};

window.__runBench4 = async function() {{
  // Repeated subtree replacement (50 toggle cycles = 100 replacements): retained DOM/listeners/hostViews/broker mem
  const out = {{}};
  for (const side of ['head', 'base']) {{
    const {{ root, handle }} = await mountBundle(`/${{side}}/cleanup`);
    const btn = root.querySelector('.toggle-btn');
    const snap = () => {{
      const s = handle.getStats();
      return {{
        domEls: root.querySelectorAll('*').length,
        trackedNodes: s.trackedNodes ?? null,
        trackedListeners: s.trackedListeners ?? null,
        trackedHostViews: s.trackedHostViews ?? null,
        actorKiB: Math.round((s.actorMemoryBytes || 0) / 1024),
        brokerKiB: Math.round((s.brokerMemoryBytes || 0) / 1024),
      }};
    }};
    const beforeOn = snap();
    btn.click();
    const beforeOff = snap();
    btn.click();
    const t0 = performance.now();
    for (let i = 0; i < 50; i++) {{
      btn.click();
      btn.click();
    }}
    const totalMs = Number((performance.now() - t0).toFixed(2));
    const afterOn = snap();
    btn.click();
    const afterOff = snap();
    handle.unmount();
    out[side] = {{ beforeOn, beforeOff, afterOn, afterOff, totalMs }};
  }}
  return out;
}};

window.__runBench5 = async function() {{
  // SSR adoption across 1, 8, 32, and 64 actors (hydration latency & peak WASM memory)
  const out = {{}};
  const stripMod = (html) => {{
    const d = new DOMParser().parseFromString(html, 'text/html');
    for (const s of d.body.querySelectorAll('script[type="module"]')) s.remove();
    return d.body.innerHTML;
  }};
  for (const n of [1, 8, 32, 64]) {{
    const bodyHtml = stripMod(SSR_HTMLS[`a${{n}}`]);
    out[`a${{n}}`] = {{}};
    for (const side of ['head', 'base']) {{
      const runs = n >= 32 ? 2 : 4;
      const times = [];
      let peakActorMem = 0, peakBrokerMem = 0, hydratedOk = true;
      for (let r = 0; r < runs; r++) {{
        const stage = document.getElementById('stage');
        stage.innerHTML = bodyHtml;
        const root = stage.querySelector('[data-wodget-ssr="true"]');
        const mod = await import(`/${{side}}/ssr${{n}}/dom-shell.mjs`);
        const t0 = performance.now();
        const handle = await mod.mount(root, {{ config: `/${{side}}/ssr${{n}}/manifest.json` }});
        const dt = performance.now() - t0;
        const st = handle.getStats();
        times.push(dt);
        peakActorMem = Math.max(peakActorMem, st.actorMemoryBytes || 0);
        peakBrokerMem = Math.max(peakBrokerMem, st.brokerMemoryBytes || 0);
        hydratedOk = hydratedOk && Boolean(st.hydrated) && !st.hydrationFallback;
        handle.unmount();
      }}
      out[`a${{n}}`][side] = {{
        p50Ms: percentile(times, 50),
        peakActorKiB: Math.round(peakActorMem / 1024),
        peakBrokerKiB: Math.round(peakBrokerMem / 1024),
        hydratedOk,
      }};
    }}
  }}
  return out;
}};

window.__runBench6 = async function() {{
  // Repeated host-view updates with large grant tables (64 and 256 grants, 5000 admissions):
  // HEAD broker_admit_host_op_cached vs serialized broker_admit_host_op baseline
  const wasmBytes = await (await fetch('/bench/head_broker.wasm')).arrayBuffer();
  let mem = null;
  const inst = await WebAssembly.instantiate(wasmBytes, makeWasiImports(() => mem));
  const ex = inst.instance.exports;
  mem = ex.memory;
  const writeIn = (bytes) => {{
    const p = ex.broker_input_ptr(bytes.length >>> 0) >>> 0;
    new Uint8Array(mem.buffer, p, bytes.length).set(bytes);
    return bytes.length;
  }};
  const out = {{}};
  for (const grantCount of [64, 256]) {{
    // Initialize cached host grants ONCE (actor_idx = 0, actor_count = 1)
    const initBuf = [...u32le(1), ...u32le(grantCount)];
    for (let i = 0; i < grantCount; i++) initBuf.push(...u32le(0), ...u32le(1 + i), ...u32le(0));
    initBuf.push(...u32le(grantCount));
    for (let i = 0; i < grantCount; i++) initBuf.push(...u32le(0), ...u32le(1 + i), ...u32le(0));
    initBuf.push(...u32le(0)); // 0 meta entries
    const initRc = ex.broker_init_host_grants(writeIn(new Uint8Array(initBuf)));
    if (initRc !== 1) throw new Error(`init_host_grants rc=${{initRc}}`);

    const targetOp = grantCount; // worst-case last entry in grant table
    const N = 5000;
    // Cached path (HEAD)
    for (let w = 0; w < 200; w++) ex.broker_admit_host_op_cached(0, targetOp, 0);
    const tC0 = performance.now();
    for (let i = 0; i < N; i++) {{
      if (ex.broker_admit_host_op_cached(0, targetOp, 0) !== 1) throw new Error('cached denied');
    }}
    const cachedTotalMs = performance.now() - tC0;

    // Serialized per-op baseline (b88ebac pattern: serialize full declared + approved grant tables every op)
    const serOnce = () => {{
      const buf = new Uint8Array(29 + grantCount * 24);
      const dv = new DataView(buf.buffer);
      let o = 0;
      dv.setUint32(o, grantCount, true); o += 4;
      for (let i = 0; i < grantCount; i++) {{
        dv.setUint32(o, 0, true); o += 4;
        dv.setUint32(o, 1 + i, true); o += 4;
        dv.setUint32(o, 0, true); o += 4;
      }}
      dv.setUint32(o, grantCount, true); o += 4;
      for (let i = 0; i < grantCount; i++) {{
        dv.setUint32(o, 0, true); o += 4;
        dv.setUint32(o, 1 + i, true); o += 4;
        dv.setUint32(o, 0, true); o += 4;
      }}
      buf[o++] = 1; // actor_live
      dv.setUint32(o, 0, true); o += 4;
      dv.setUint32(o, targetOp, true); o += 4;
      dv.setUint32(o, 0, true); o += 4;
      dv.setUint32(o, grantCount - 1, true); o += 4;
      dv.setUint32(o, grantCount - 1, true); o += 4;
      return ex.broker_admit_host_op(writeIn(buf));
    }};
    for (let w = 0; w < 200; w++) serOnce();
    const tS0 = performance.now();
    for (let i = 0; i < N; i++) {{
      if (serOnce() !== 1) throw new Error('ser denied');
    }}
    const serTotalMs = performance.now() - tS0;

    out[`grants_${{grantCount}}`] = {{
      cachedUsPerOp: Number(((cachedTotalMs * 1000) / N).toFixed(3)),
      cachedBytesPerOp: 0,
      serializedUsPerOp: Number(((serTotalMs * 1000) / N).toFixed(3)),
      serializedBytesPerOp: 29 + grantCount * 24,
      speedupX: Number((serTotalMs / Math.max(cachedTotalMs, 0.001)).toFixed(1)),
    }};
  }}
  return out;
}};

window.__runBench7 = async function() {{
  // Document typing (100 edits) & undo (20 steps) on HEAD vs b88ebac
  const out = {{}};
  for (const side of ['head', 'base']) {{
    const extraOpts = side === 'head'
      ? {{ capabilities: {{ [ED_BINDING]: {{ kind: 'wasm', url: '/platform-caps/doc-markdown-v1.wasm', opIds: ED_OP_IDS }} }} }}
      : {{}};
    const {{ root, handle }} = await mountBundle(`/${{side}}/editor`, extraOpts);
    // Wait for editor textbox + first paragraph to mount
    for (let t = 0; t < 200; t++) {{
      if (root.querySelector('[role="textbox"] p')) break;
      await new Promise((r) => setTimeout(r, 20));
    }}
    const tb = root.querySelector('[role="textbox"]');
    const firstP = root.querySelector('[role="textbox"] p');
    if (!tb || !firstP) throw new Error(`${{side}} editor textbox/paragraph not mounted`);
    const typeMs = [];
    const undoMs = [];
    let undoBytesAfterType = null;
    let undoEntriesAfterType = null;
    if (side === 'head') {{
      const getP = () => root.querySelector('.editor-surface [role="textbox"] .doc-root p[contenteditable="true"]');
      for (let i = 0; i < 100; i++) {{
        const p = getP();
        const t0 = performance.now();
        p.textContent = `Edit step ${{i}} ` + (p.textContent || '').slice(0, 120);
        p.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText', data: 'a' }}));
        typeMs.push(performance.now() - t0);
      }}
      await new Promise((r) => setTimeout(r, 30));
      const undoHost = root.querySelector('[data-undo-bytes]');
      undoBytesAfterType = undoHost ? Number(undoHost.dataset.undoBytes) : null;
      undoEntriesAfterType = undoHost ? Number(undoHost.dataset.undoEntries) : null;
      for (let i = 0; i < 20; i++) {{
        const t0 = performance.now();
        tb.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'z', ctrlKey: true, bubbles: true, cancelable: true }}));
        undoMs.push(performance.now() - t0);
      }}
    }} else {{
      // b88ebac: legacy document_editor listens to beforeinput(insertText / historyUndo) on [role="textbox"]
      tb.focus();
      for (let i = 0; i < 100; i++) {{
        const p = root.querySelector('[role="textbox"] p');
        const tn = p && p.firstChild ? p.firstChild : p;
        const range = document.createRange();
        range.setStart(tn, 0);
        range.collapse(true);
        const sel = window.getSelection();
        sel.removeAllRanges();
        sel.addRange(range);
        const t0 = performance.now();
        tb.dispatchEvent(new InputEvent('beforeinput', {{ bubbles: true, cancelable: true, inputType: 'insertText', data: 'a' }}));
        typeMs.push(performance.now() - t0);
      }}
      await new Promise((r) => setTimeout(r, 30));
      for (let i = 0; i < 20; i++) {{
        const t0 = performance.now();
        tb.dispatchEvent(new InputEvent('beforeinput', {{ bubbles: true, cancelable: true, inputType: 'historyUndo' }}));
        undoMs.push(performance.now() - t0);
      }}
    }}
    await new Promise((r) => setTimeout(r, 20));
    const st = handle.getStats();
    handle.unmount();
    out[side] = {{
      typeP50Ms: percentile(typeMs, 50),
      typeP95Ms: percentile(typeMs, 95),
      undoP50Ms: percentile(undoMs, 50),
      undoEntries: undoEntriesAfterType,
      undoBytes: undoBytesAfterType,
      actorKiB: Math.round((st.actorMemoryBytes || 0) / 1024),
    }};
  }}
  return out;
}};
</script>
</body></html>"#,
        ed_binding = serde_json::to_string(doc_markdown::BINDING_ID).unwrap(),
        ed_op_ids = serde_json::to_string(&ed_op_ids).unwrap(),
    );
    routes.insert(
        "/bench.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            harness_html.into_bytes(),
        ),
    );

    let srv = BenchServer::start(routes, head_doc_payload, base_doc_payload);
    let mut browser = BrowserSession::launch();
    browser.navigate(&format!("{}/bench.html", srv.base_url));
    for _ in 0..100 {
        if let Ok(Value::Bool(true)) = browser
            .cdp
            .eval_promise("Promise.resolve(typeof window.__runBench1 === 'function')")
        {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }

    let b1 = browser
        .cdp
        .eval_promise("window.__runBench1()")
        .expect("bench1");
    let b2 = browser
        .cdp
        .eval_promise("window.__runBench2()")
        .expect("bench2");
    let b3 = browser
        .cdp
        .eval_promise("window.__runBench3()")
        .expect("bench3");
    let b4 = browser
        .cdp
        .eval_promise("window.__runBench4()")
        .expect("bench4");
    let b5 = browser
        .cdp
        .eval_promise("window.__runBench5()")
        .expect("bench5");
    let b6 = browser
        .cdp
        .eval_promise("window.__runBench6()")
        .expect("bench6");
    let b7 = browser
        .cdp
        .eval_promise("window.__runBench7()")
        .expect("bench7");

    let summary = json!({
        "w1_patches": b1,
        "w2_mount": b2,
        "w3_keyed_list": b3,
        "w4_subtree_replace": b4,
        "w5_ssr_actors": b5,
        "w6_host_grants": b6,
        "w7_doc_typing_undo": b7,
    });
    println!("=== PRE-STAGE 6 COMPARATIVE BENCHMARK (HEAD vs b88ebac) ===");
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());

    // Sanity assertions
    assert_eq!(
        b4["head"]["beforeOn"]["trackedNodes"],
        b4["head"]["afterOn"]["trackedNodes"]
    );
    assert_eq!(
        b4["head"]["beforeOn"]["trackedListeners"],
        b4["head"]["afterOn"]["trackedListeners"]
    );
    assert_eq!(
        b4["head"]["beforeOn"]["trackedHostViews"],
        b4["head"]["afterOn"]["trackedHostViews"]
    );
    assert_eq!(
        b4["head"]["beforeOff"]["trackedNodes"],
        b4["head"]["afterOff"]["trackedNodes"]
    );
    assert_eq!(
        b4["head"]["beforeOff"]["trackedListeners"],
        b4["head"]["afterOff"]["trackedListeners"]
    );
    assert_eq!(
        b4["head"]["beforeOff"]["trackedHostViews"],
        b4["head"]["afterOff"]["trackedHostViews"]
    );
    assert!(
        b7["head"]["undoBytes"].as_u64().unwrap_or(u64::MAX) <= 262_144,
        "HEAD document undo history must stay <= 256 KiB cap: {b7}"
    );
    assert!(
        browser.cdp.console_errors.is_empty(),
        "console errors during bench: {:?}",
        browser.cdp.console_errors
    );
    let _ = fs::remove_dir_all(&base_rt);
}
