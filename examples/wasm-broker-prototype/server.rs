//! Loopback HTTP server for the WASM security broker prototype.
//!
//! Serves static prototype assets (HTML, CSS, thin JS DOM shell, WASM broker
//! bridge, and the compiled `fetch_broker_wasm.wasm`) alongside synthetic JSON
//! API endpoints (`/api/records/...`). Every API request reaching the server
//! is recorded in an atomic/mutex log so tests can verify that zero
//! unauthorized HTTP requests ever hit the network boundary.

use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

pub struct PrototypeServer {
    pub addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl PrototypeServer {
    pub fn start(addr: SocketAddr, static_files: BTreeMap<String, Vec<u8>>) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let bound = listener.local_addr()?;
        let requests = Arc::new(Mutex::new(Vec::new()));
        let observed = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let files = Arc::new(static_files);

        let worker = thread::spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_connection(stream, &files, &observed);
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            addr: bound,
            requests,
            stop,
            worker: Some(worker),
        })
    }

    pub fn origin(&self) -> String {
        format!("http://{}", self.addr)
    }

    #[allow(dead_code)]
    pub fn api_requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }

    #[allow(dead_code)]
    pub fn clear_api_requests(&self) {
        self.requests.lock().unwrap().clear();
    }
}

impl Drop for PrototypeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> io::Result<Option<RecordedRequest>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;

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
                content_length = val.parse().unwrap_or(0).min(65_536);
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

    Ok(Some(RecordedRequest {
        method,
        path,
        query,
        headers,
        body,
    }))
}

#[allow(dead_code)]
pub fn parse_raw_request(raw: &[u8]) -> Option<RecordedRequest> {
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
    Some(RecordedRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

pub fn build_http_response(
    req: &RecordedRequest,
    files: &BTreeMap<String, Vec<u8>>,
    observed: &Mutex<Vec<RecordedRequest>>,
) -> Vec<u8> {
    if req.path.starts_with("/api/") {
        if req.method == "OPTIONS" {
            return format_response("204 No Content", "text/plain; charset=utf-8", b"", false);
        }
        observed.lock().unwrap().push(req.clone());
        let body_text = String::from_utf8_lossy(&req.body);
        let response_json = serde_json::json!({
            "ok": true,
            "synthetic": true,
            "method": req.method,
            "path": req.path,
            "query": req.query,
            "echo_body": body_text,
            "record": {
                "id": req.path.rsplit('/').next().unwrap_or("unknown"),
                "label": "Synthetic Record (local-only)",
                "status": "admitted"
            }
        });
        let payload = serde_json::to_vec(&response_json).unwrap();
        return format_response("200 OK", "application/json; charset=utf-8", &payload, false);
    }

    if req.method != "GET" {
        return format_response(
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            b"method not allowed",
            false,
        );
    }

    let asset = match req.path.as_str() {
        "/" | "" => "index.html",
        other => other.trim_start_matches('/'),
    };
    if let Some(bytes) = files.get(asset) {
        let mime = match asset.rsplit('.').next() {
            Some("html") => "text/html; charset=utf-8",
            Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            Some("wasm") => "application/wasm",
            Some("json") => "application/json; charset=utf-8",
            _ => "application/octet-stream",
        };
        format_response("200 OK", mime, bytes, true)
    } else {
        format_response(
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"not found",
            false,
        )
    }
}

fn handle_connection(
    mut stream: TcpStream,
    files: &BTreeMap<String, Vec<u8>>,
    observed: &Mutex<Vec<RecordedRequest>>,
) -> io::Result<()> {
    let Some(req) = read_http_request(&mut stream)? else {
        return Ok(());
    };
    let wire = build_http_response(&req, files, observed);
    stream.write_all(&wire)?;
    stream.flush()
}

fn format_response(status: &str, content_type: &str, body: &[u8], with_csp: bool) -> Vec<u8> {
    let csp = if with_csp {
        "Content-Security-Policy: default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self' data:\r\n"
    } else {
        ""
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{csp}Connection: close\r\n\r\n",
        body.len()
    );
    let mut out = Vec::with_capacity(head.len() + body.len());
    out.extend_from_slice(head.as_bytes());
    out.extend_from_slice(body);
    out
}
