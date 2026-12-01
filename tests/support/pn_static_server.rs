//! Test-only immutable artifact server with an actual no-eval response CSP.
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::TcpListener,
};

pub fn serve(files: BTreeMap<String, Vec<u8>>, listener: TcpListener) {
    let application: serde_json::Value = files
        .get("application.json")
        .map(|bytes| serde_json::from_slice(bytes).unwrap())
        .unwrap_or(serde_json::json!({"base":"/"}));
    let base = application["base"].as_str().unwrap();
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { break };
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut header = Vec::new();
        while header.len() < 8192 && !header.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            if stream.read_exact(&mut byte).is_err() {
                break;
            }
            header.push(byte[0]);
        }
        let text = String::from_utf8_lossy(&header);
        let mut request = text.lines().next().unwrap_or("").split_whitespace();
        let method = request.next().unwrap_or("");
        let path = request.next().unwrap_or("").split('?').next().unwrap_or("");
        let path = path
            .strip_prefix(base)
            .unwrap_or("__outside_application_base__");
        let path = if path.is_empty() { "index.html" } else { path };
        let value = (method == "GET").then(|| files.get(path)).flatten();
        let body = value.map(Vec::as_slice).unwrap_or(b"missing");
        let status = if value.is_some() {
            "200 OK"
        } else {
            "404 Not Found"
        };
        let mime = if path.ends_with(".html") {
            "text/html"
        } else if path.ends_with(".js") || path.ends_with(".mjs") {
            "text/javascript"
        } else if path.ends_with(".css") {
            "text/css"
        } else {
            "application/octet-stream"
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {mime}; charset=utf-8\r\nContent-Length: {}\r\nContent-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; font-src 'self'\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream
            .write_all(response.as_bytes())
            .and_then(|()| stream.write_all(body));
    }
}
