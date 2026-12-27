//! Loopback-only static preview server for a built site.
//!
//! It serves GET and HEAD for files below one directory, maps directories to
//! `index.html`, answers unknown paths with the site's `404.html`, and
//! rejects traversal. It is a local preview aid, not a production server.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

pub fn serve(directory: &Path, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
    println!(
        "Serving {} at http://127.0.0.1:{port}/ (Ctrl+C to stop)",
        directory.display()
    );
    for stream in listener.incoming().flatten() {
        let directory = directory.to_path_buf();
        std::thread::spawn(move || {
            let _ = respond(stream, &directory);
        });
    }
    Ok(())
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("wir") => "application/octet-stream",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ttf") => "font/ttf",
        Some("woff2") => "font/woff2",
        _ => "text/plain; charset=utf-8",
    }
}

/// Map a request target to a file below `root`, or `None`.
fn resolve(root: &Path, target: &str) -> Option<PathBuf> {
    let path = target.split(['?', '#']).next().unwrap_or("/");
    let bytes = path.as_bytes();
    let mut decoded = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let value = u8::from_str_radix(path.get(i + 1..i + 3)?, 16).ok()?;
            decoded.push(value);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(decoded).ok()?;
    let mut file = root.to_path_buf();
    for segment in decoded.split('/').filter(|s| !s.is_empty()) {
        if segment == "." || segment == ".." || segment.contains(['\\', ':']) {
            return None;
        }
        file.push(segment);
    }
    if file.is_dir() {
        file.push("index.html");
    } else if !file.is_file() && file.extension().is_none() {
        // Like common static hosts, serve `/playground` from `playground.html`
        // and extensionless static JSON fixtures from `<name>.json`.
        let html = file.with_extension("html");
        if html.is_file() {
            file = html;
        } else {
            let json = file.with_extension("json");
            if json.is_file() {
                file = json;
            }
        }
    }
    file.is_file().then_some(file)
}

fn respond(mut stream: TcpStream, root: &Path) -> std::io::Result<()> {
    let mut request_line = String::new();
    let mut reader = BufReader::new(stream.try_clone()?);
    reader.read_line(&mut request_line)?;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header == "\r\n" || header == "\n" {
            break;
        }
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    if method != "GET" && method != "HEAD" {
        return write(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            "no-store",
            b"Method not allowed\n",
            false,
        );
    }
    let head = method == "HEAD";
    match resolve(root, target) {
        Some(file) => {
            let body = fs::read(&file)?;
            let cache = cache_control(&file);
            write(
                &mut stream,
                "200 OK",
                content_type(&file),
                cache,
                &body,
                head,
            )
        }
        None => {
            let body = fs::read(root.join("404.html")).unwrap_or_else(|_| b"Not found\n".to_vec());
            write(
                &mut stream,
                "404 Not Found",
                "text/html; charset=utf-8",
                "no-store",
                &body,
                head,
            )
        }
    }
}

fn cache_control(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("wasm" | "wir" | "ttf" | "woff2" | "svg" | "png" | "mjs" | "css") => {
            "public, max-age=300"
        }
        _ => "no-store",
    }
}

fn write(
    stream: &mut TcpStream,
    status: &str,
    mime: &str,
    cache: &str,
    body: &[u8],
    head: bool,
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    if !head {
        stream.write_all(body)?;
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traversal_and_encoded_separators_are_rejected() {
        let root = std::env::temp_dir().join(format!("wodget-serve-{}", std::process::id()));
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/index.html"), "x").unwrap();
        fs::write(root.join("a b.txt"), "x").unwrap();
        assert_eq!(
            resolve(&root, "/docs/"),
            Some(root.join("docs").join("index.html"))
        );
        assert_eq!(resolve(&root, "/a%20b.txt?x=1"), Some(root.join("a b.txt")));
        for target in [
            "/../secret",
            "/docs/%2e%2e/%2e%2e/x",
            "/docs%5c..%5cx",
            "/C:/x",
            "/missing",
        ] {
            assert_eq!(resolve(&root, target), None, "{target}");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn content_types_cover_wasm_bundle_assets() {
        assert_eq!(
            content_type(Path::new("actor-0.wir")),
            "application/octet-stream"
        );
        assert_eq!(
            content_type(Path::new("app.wir")),
            "application/octet-stream"
        );
        assert_eq!(content_type(Path::new("actor.wasm")), "application/wasm");
        assert_eq!(
            content_type(Path::new("dom-shell.mjs")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type(Path::new("Outfit-Regular.ttf")), "font/ttf");
    }
}
