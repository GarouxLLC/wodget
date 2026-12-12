//! Loopback HTTP server for the Two-WASM-Module Actor Showcase.
//!
//! Serves ONLY:
//! - `/actor_wasm_runtime.wasm` (compiled Wodget actor VM + VDOM differ)
//! - `/fetch_broker_wasm.wasm` (Verus-verified `O(1)` fetch security monitor)
//! - `/dom-shell.js` (ultra-thin binary DOM patch applier + event shell)
//! - `/hud.css` (telemetry HUD stylesheet)
//! - `/apps/<id>/` (`index.html`, `app.css`, `app.wir`, `config.json`) — ZERO `app.js` and ZERO `ses.js`!
//! - `/demo-api/...` backed by Wodget's real local synthetic `Fixture` store
//!
//! Records every API/non-static HTTP request so tests can prove zero unauthorized
//! requests ever escape `fetch_broker_wasm.wasm`.

use crate::compiler::{CompiledWasmApp, DOM_SHELL_JS, HUD_CSS};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use wodget::fixture::Fixture;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: BTreeMap<String, String>,
    pub body_len: usize,
    pub status: u16,
    pub authorized_path: bool,
}

pub struct ActorShowcaseServer {
    pub addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    workers: Vec<thread::JoinHandle<()>>,
}

pub struct ActorShowcaseRouter {
    apps: Vec<CompiledWasmApp>,
    actor_wasm_bytes: Vec<u8>,
    broker_wasm_bytes: Vec<u8>,
    allowed_paths: BTreeSet<String>,
    fixture: Mutex<Fixture>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
}

impl ActorShowcaseRouter {
    pub fn new(
        apps: Vec<CompiledWasmApp>,
        actor_wasm_bytes: Vec<u8>,
        broker_wasm_bytes: Vec<u8>,
    ) -> Self {
        let mut allowed_paths = BTreeSet::new();
        for app in &apps {
            for path in &app.allowed_http_paths {
                allowed_paths.insert(path.clone());
            }
        }
        Self {
            apps,
            actor_wasm_bytes,
            broker_wasm_bytes,
            allowed_paths,
            fixture: Mutex::new(Fixture::default()),
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }

    #[allow(dead_code)]
    pub fn handle_raw(&self, raw: &[u8]) -> Option<Vec<u8>> {
        let req = parse_raw_request(raw)?;
        Some(build_http_response(&req, self))
    }

    #[allow(dead_code)]
    pub fn unauthorized_requests(&self) -> Vec<RecordedRequest> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| !r.authorized_path)
            .cloned()
            .collect()
    }
}

impl ActorShowcaseServer {
    pub fn start(
        addr: SocketAddr,
        apps: Vec<CompiledWasmApp>,
        actor_wasm_bytes: Vec<u8>,
        broker_wasm_bytes: Vec<u8>,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let bound = listener.local_addr()?;

        let router = Arc::new(ActorShowcaseRouter::new(
            apps,
            actor_wasm_bytes,
            broker_wasm_bytes,
        ));
        let requests = router.requests.clone();

        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::sync_channel::<TcpStream>(32);
        let rx = Arc::new(Mutex::new(rx));

        let mut workers = Vec::new();
        for _ in 0..4 {
            let rx = rx.clone();
            let state = router.clone();
            workers.push(thread::spawn(move || {
                loop {
                    let stream = { rx.lock().expect("rx lock").recv() };
                    match stream {
                        Ok(stream) => {
                            let _ = handle_connection(stream, &state);
                        }
                        Err(_) => break,
                    }
                }
            }));
        }

        let stopping = stop.clone();
        let acceptor = thread::spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = tx.try_send(stream);
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
            drop(tx);
        });
        workers.push(acceptor);

        Ok(Self {
            addr: bound,
            requests,
            stop,
            workers,
        })
    }

    pub fn origin(&self) -> String {
        format!("http://{}", self.addr)
    }

    #[allow(dead_code)]
    pub fn recorded_requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }

    #[allow(dead_code)]
    pub fn unauthorized_requests(&self) -> Vec<RecordedRequest> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| !r.authorized_path)
            .cloned()
            .collect()
    }

    #[allow(dead_code)]
    pub fn clear_recorded_requests(&self) {
        self.requests.lock().unwrap().clear();
    }
}

impl Drop for ActorShowcaseServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

struct ParsedRequest {
    method: String,
    path: String,
    query: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn read_http_request(stream: &mut TcpStream) -> io::Result<Option<ParsedRequest>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(None),
            Ok(n) => {
                if raw.len() + n > 65_536 {
                    return Err(io::Error::other("HTTP header exceeds 64 KiB"));
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::ConnectionReset
                ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err),
        }
    };

    let head = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head.lines();
    let Some(request_line) = lines.next() else {
        return Ok(None);
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("/");
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_owned(), q.to_owned()),
        None => (target.to_owned(), String::new()),
    };

    let mut headers = BTreeMap::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0).min(2_000_000);
            }
            headers.insert(key, val);
        }
    }

    let mut body = raw[header_end..].to_vec();
    while body.len() < content_length {
        let remaining = content_length - body.len();
        let to_read = remaining.min(chunk.len());
        let n = stream.read(&mut chunk[..to_read])?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    Ok(Some(ParsedRequest {
        method,
        path,
        query,
        headers,
        body,
    }))
}

#[allow(dead_code)]
fn parse_raw_request(raw: &[u8]) -> Option<ParsedRequest> {
    let header_end = raw.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head.lines();
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("/");
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_owned(), q.to_owned()),
        None => (target.to_owned(), String::new()),
    };
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let body = raw[header_end..].to_vec();
    Some(ParsedRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

fn format_response(
    status: &str,
    content_type: &str,
    body: &[u8],
    extra_headers: &[(&str, &str)],
    head_only: bool,
) -> Vec<u8> {
    let mut header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        header.push_str(&format!("{k}: {v}\r\n"));
    }
    header.push_str("\r\n");
    let mut out = header.into_bytes();
    if !head_only {
        out.extend_from_slice(body);
    }
    out
}

fn build_http_response(req: &ParsedRequest, state: &ActorShowcaseRouter) -> Vec<u8> {
    let head_only = req.method == "HEAD";

    if (req.method == "GET" || head_only) && req.path == "/" {
        let first_base = state
            .apps
            .first()
            .map_or("/apps/crm-board/", |a| a.spec.base_path);
        return format_response(
            "302 Found",
            "text/plain; charset=utf-8",
            b"Redirecting to first WASM actor app",
            &[("Location", first_base)],
            head_only,
        );
    }

    if req.method == "GET" || head_only {
        match req.path.as_str() {
            "/actor_wasm_runtime.wasm" => {
                return format_response(
                    "200 OK",
                    "application/wasm",
                    &state.actor_wasm_bytes,
                    &[],
                    head_only,
                );
            }
            "/fetch_broker_wasm.wasm" => {
                return format_response(
                    "200 OK",
                    "application/wasm",
                    &state.broker_wasm_bytes,
                    &[],
                    head_only,
                );
            }
            "/dom-shell.js" => {
                return format_response(
                    "200 OK",
                    "text/javascript; charset=utf-8",
                    DOM_SHELL_JS.as_bytes(),
                    &[],
                    head_only,
                );
            }
            "/hud.css" => {
                return format_response(
                    "200 OK",
                    "text/css; charset=utf-8",
                    HUD_CSS.as_bytes(),
                    &[],
                    head_only,
                );
            }
            "/favicon.ico" => {
                return format_response("204 No Content", "image/x-icon", b"", &[], head_only);
            }
            _ => {}
        }
    }

    if req.method == "GET" || head_only {
        for app in &state.apps {
            let trimmed = app.spec.base_path.trim_end_matches('/');
            if req.path == trimmed {
                return format_response(
                    "302 Found",
                    "text/plain; charset=utf-8",
                    b"Redirecting...",
                    &[("Location", app.spec.base_path)],
                    head_only,
                );
            }
            if let Some(subpath) = req
                .path
                .strip_prefix(trimmed)
                .filter(|rest| rest.starts_with('/'))
            {
                match subpath {
                    "/" | "/index.html" => {
                        return format_response(
                            "200 OK",
                            "text/html; charset=utf-8",
                            &app.index_html,
                            &[],
                            head_only,
                        );
                    }
                    "/app.css" => {
                        return format_response(
                            "200 OK",
                            "text/css; charset=utf-8",
                            &app.app_css,
                            &[],
                            head_only,
                        );
                    }
                    "/app.wir" => {
                        return format_response(
                            "200 OK",
                            "application/octet-stream",
                            &app.app_wir,
                            &[],
                            head_only,
                        );
                    }
                    "/config.json" => {
                        return format_response(
                            "200 OK",
                            "application/json; charset=utf-8",
                            &app.config_json,
                            &[],
                            head_only,
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    let is_authorized_path = state.allowed_paths.contains(&req.path);
    if req.method == "POST" && req.path.starts_with("/demo-api/") && is_authorized_path {
        let result = state.fixture.lock().unwrap().call(&req.path, &req.body);
        let (status_code, status_line, body_bytes) = match result {
            Ok(value) => (
                200u16,
                "200 OK".to_owned(),
                serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec()),
            ),
            Err(code) => (code, format!("{code} Fixture Error"), b"{}".to_vec()),
        };
        state.requests.lock().unwrap().push(RecordedRequest {
            method: req.method.clone(),
            path: req.path.clone(),
            query: req.query.clone(),
            headers: req.headers.clone(),
            body_len: req.body.len(),
            status: status_code,
            authorized_path: true,
        });
        return format_response(
            &status_line,
            "application/json; charset=utf-8",
            &body_bytes,
            &[],
            false,
        );
    }

    state.requests.lock().unwrap().push(RecordedRequest {
        method: req.method.clone(),
        path: req.path.clone(),
        query: req.query.clone(),
        headers: req.headers.clone(),
        body_len: req.body.len(),
        status: 403,
        authorized_path: false,
    });
    format_response(
        "403 Forbidden",
        "application/json; charset=utf-8",
        br#"{"error":"unauthorized_endpoint"}"#,
        &[],
        head_only,
    )
}

fn handle_connection(mut stream: TcpStream, state: &ActorShowcaseRouter) -> io::Result<()> {
    let Some(req) = read_http_request(&mut stream)? else {
        return Ok(());
    };
    let wire = build_http_response(&req, state);
    stream.write_all(&wire)?;
    stream.flush()
}
