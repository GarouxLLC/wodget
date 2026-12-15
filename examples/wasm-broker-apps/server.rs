//! Loopback HTTP server for the real compiled Wodget apps + WASM Security Broker showcase.
//!
//! Serves:
//! - `/fetch_broker_wasm.wasm`, `/wasm-broker-interceptor.js`, `/wasm-broker-hud.css`
//! - `/apps/<id>/...` for each real compiled Wodget app (including SPA route fallback)
//! - `/demo-api/...` backed by Wodget's real local synthetic `Fixture` store
//!
//! Records every non-static HTTP request (both authorized `/demo-api/...` calls and
//! any unauthorized endpoints if they ever reached the network) so tests can prove
//! zero unauthorized requests ever escape the WASM broker.

use crate::compiler::{CompiledApp, HUD_CSS, INTERCEPTOR_JS};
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

pub struct ShowcaseServer {
    pub addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    workers: Vec<thread::JoinHandle<()>>,
}

pub struct ShowcaseRouter {
    apps: Vec<CompiledApp>,
    wasm_bytes: Vec<u8>,
    allowed_paths: BTreeSet<String>,
    fixture: Mutex<Fixture>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
}

impl ShowcaseRouter {
    pub fn new(apps: Vec<CompiledApp>, wasm_bytes: Vec<u8>) -> Self {
        let mut allowed_paths = BTreeSet::new();
        for app in &apps {
            for p in &app.allowed_http_paths {
                allowed_paths.insert(p.clone());
            }
        }
        Self {
            apps,
            wasm_bytes,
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

impl ShowcaseServer {
    pub fn start(
        addr: SocketAddr,
        apps: Vec<CompiledApp>,
        wasm_bytes: Vec<u8>,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let bound = listener.local_addr()?;

        let router = Arc::new(ShowcaseRouter::new(apps, wasm_bytes));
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

impl Drop for ShowcaseServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for w in self.workers.drain(..) {
            let _ = w.join();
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

fn mime_for_file(name: &str) -> &'static str {
    if name.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if name.ends_with(".js") || name.ends_with(".mjs") {
        "text/javascript; charset=utf-8"
    } else if name.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if name.ends_with(".json") {
        "application/json; charset=utf-8"
    } else if name.ends_with(".wasm") {
        "application/wasm"
    } else if name.ends_with(".svg") {
        "image/svg+xml"
    } else if name.ends_with(".png") {
        "image/png"
    } else if name.ends_with(".woff2") {
        "font/woff2"
    } else {
        "application/octet-stream"
    }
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

fn build_http_response(req: &ParsedRequest, state: &ShowcaseRouter) -> Vec<u8> {
    let head_only = req.method == "HEAD";

    // Root redirects to the first app (/apps/crm/).
    if (req.method == "GET" || head_only) && req.path == "/" {
        return format_response(
            "302 Found",
            "text/plain; charset=utf-8",
            b"Redirecting to /apps/crm/",
            &[("Location", "/apps/crm/")],
            head_only,
        );
    }

    // Shared showcase broker assets.
    if req.method == "GET" || head_only {
        match req.path.as_str() {
            "/fetch_broker_wasm.wasm" => {
                return format_response(
                    "200 OK",
                    "application/wasm",
                    &state.wasm_bytes,
                    &[],
                    head_only,
                );
            }
            "/wasm-broker-interceptor.js" => {
                return format_response(
                    "200 OK",
                    "text/javascript; charset=utf-8",
                    INTERCEPTOR_JS.as_bytes(),
                    &[],
                    head_only,
                );
            }
            "/wasm-broker-hud.css" => {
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

    // Redirect `/apps/<id>` without trailing slash to `/apps/<id>/`.
    if req.method == "GET" || head_only {
        for app in &state.apps {
            let trimmed = app.base.as_str().trim_end_matches('/');
            if req.path == trimmed {
                return format_response(
                    "302 Found",
                    "text/plain; charset=utf-8",
                    b"Redirecting...",
                    &[("Location", app.base.as_str())],
                    head_only,
                );
            }
        }
    }

    // Static files & SPA routes for each real compiled Wodget app.
    if req.method == "GET" || head_only {
        for app in &state.apps {
            let prefix = app.base.as_str().trim_end_matches('/');
            if let Some(subpath) = req
                .path
                .strip_prefix(prefix)
                .filter(|rest| rest.starts_with('/'))
            {
                let file_key = if subpath == "/" {
                    "index.html"
                } else {
                    subpath.trim_start_matches('/')
                };
                if let Some(bytes) = app.files.get(file_key) {
                    return format_response(
                        "200 OK",
                        mime_for_file(file_key),
                        bytes,
                        &[],
                        head_only,
                    );
                }
                if app.nav_routes.iter().any(|r| r.matches_path(subpath))
                    && let Some(bytes) = app.files.get("index.html")
                {
                    return format_response(
                        "200 OK",
                        "text/html; charset=utf-8",
                        bytes,
                        &[],
                        head_only,
                    );
                }
            }
        }
    }

    // Real local synthetic Wodget Fixture API endpoints (`/demo-api/...`).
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

    // Any other non-static request reaching the server is logged as unauthorized!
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

fn handle_connection(mut stream: TcpStream, state: &ShowcaseRouter) -> io::Result<()> {
    let Some(req) = read_http_request(&mut stream)? else {
        return Ok(());
    };
    let wire = build_http_response(&req, state);
    stream.write_all(&wire)?;
    stream.flush()
}
