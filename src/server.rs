//! Loopback-only static development server, not a production HTTP stack.
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

pub fn serve(directory: PathBuf, port: u16) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    serve_mode(directory, listener, false, Some("Wodget"))
}
pub fn serve_listener(directory: PathBuf, listener: TcpListener) -> std::io::Result<()> {
    serve_mode(directory, listener, false, None)
}
pub fn serve_fixture_listener(directory: PathBuf, listener: TcpListener) -> std::io::Result<()> {
    serve_mode(directory, listener, true, None)
}
pub fn serve_crm(directory: PathBuf, port: u16) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    serve_mode(directory, listener, true, Some("Synthetic CRM"))
}
fn serve_mode(
    directory: PathBuf,
    listener: TcpListener,
    crm: bool,
    announce: Option<&str>,
) -> std::io::Result<()> {
    let fixture = if crm {
        Some(Arc::new(std::sync::Mutex::new(
            crate::fixture::Fixture::default(),
        )))
    } else {
        None
    };
    let directory = Arc::new(directory.canonicalize()?);
    let assets = Arc::new(crate::assets::delivery::capture(&directory)?);
    let application = directory.join("application.json");
    let base = if application.exists() {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Application {
            schema_version: u32,
            base: String,
        }
        let mut bytes = vec![];
        fs::File::open(application)?
            .take(2049)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 2048 {
            return Err(std::io::Error::other("application manifest too large"));
        }
        let application: Application =
            serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
        if application.schema_version != 1 {
            return Err(std::io::Error::other("unsupported application manifest"));
        }
        crate::web::ApplicationBase::parse(&application.base).map_err(std::io::Error::other)?
    } else {
        crate::web::ApplicationBase::default()
    };
    let base = Arc::new(base);
    let feature_file = directory.join("features.json");
    if feature_file.exists() {
        let mut bytes = Vec::new();
        fs::File::open(feature_file)?
            .take(16_385)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 16_384 {
            return Err(std::io::Error::other(
                "UIX_PROFILE: feature manifest too large",
            ));
        }
        let features: crate::web::profile::Features =
            serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
        features.validate().map_err(std::io::Error::other)?;
    }
    // Only compiler-emitted route shapes receive the document fallback. Never
    // reinterpret an arbitrary URL as a local filesystem path.
    let route_file = directory.join("routes.json");
    let routes: Vec<crate::web::navigation::Plan> = if route_file.is_file() {
        if fs::metadata(&route_file)?.len() > 2_000_000 {
            return Err(std::io::Error::other("route manifest too large"));
        }
        serde_json::from_slice(&fs::read(route_file)?).map_err(std::io::Error::other)?
    } else {
        vec![]
    };
    let routes = Arc::new(routes);
    let port = listener.local_addr()?.port();
    if let Some(name) = announce {
        println!(
            "{name}: http://{}{} (Ctrl+C to stop)",
            listener.local_addr()?,
            base.as_str()
        );
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<TcpStream>(8);
    let rx = Arc::new(std::sync::Mutex::new(rx));
    for _ in 0..4 {
        let rx = rx.clone();
        let root = directory.clone();
        let fixture = fixture.clone();
        let routes = routes.clone();
        let assets = assets.clone();
        let base = base.clone();
        std::thread::spawn(move || {
            loop {
                let stream = { rx.lock().expect("receiver lock").recv() };
                match stream {
                    Ok(stream) => {
                        let _ = handle(
                            stream,
                            root.clone(),
                            port,
                            fixture.clone(),
                            routes.clone(),
                            assets.clone(),
                            base.clone(),
                        );
                    }
                    Err(_) => break,
                }
            }
        });
    }
    for stream in listener.incoming() {
        let _ = tx.try_send(stream?);
    }
    Ok(())
}
fn handle(
    mut stream: TcpStream,
    directory: Arc<PathBuf>,
    port: u16,
    fixture: Option<Arc<std::sync::Mutex<crate::fixture::Fixture>>>,
    routes: Arc<Vec<crate::web::navigation::Plan>>,
    assets: Arc<std::collections::BTreeMap<String, crate::assets::delivery::ServedAsset>>,
    base: Arc<crate::web::ApplicationBase>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut header = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !header.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buffer)?;
        if n == 0 {
            return Ok(());
        }
        header.extend_from_slice(&buffer[..n]);
        if header.len() > 8192 {
            return response(
                &mut stream,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"Header too large",
                false,
            );
        }
    }
    // The terminator is a byte offset. Isolate the header before decoding: a
    // lossy replacement can change lengths and the buffered body is not headers.
    let end = header.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let Ok(request) = std::str::from_utf8(&header[..end]) else {
        return response(
            &mut stream,
            "400 Bad Request",
            "text/plain",
            b"Invalid header encoding",
            false,
        );
    };
    let mut lines = request.lines();
    let mut parts = lines.next().unwrap_or_default().split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let hosts: Vec<_> = lines
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, v)| v.trim())
        .collect();
    if hosts.len() != 1
        || ![format!("127.0.0.1:{port}"), format!("localhost:{port}")]
            .contains(&hosts[0].to_owned())
    {
        return response(
            &mut stream,
            "403 Forbidden",
            "text/plain",
            b"Loopback host required",
            false,
        );
    }
    if path.starts_with("/api/")
        && !(method == "PATCH"
            || method == "DELETE"
            || method == "POST" && path.ends_with("/restore"))
        && let Some(fixture) = fixture.as_ref()
    {
        if method != "GET" {
            return response(
                &mut stream,
                "405 Method Not Allowed",
                "application/json",
                b"{}",
                false,
            );
        }
        return match fixture.lock().unwrap().wire.get(path, query) {
            Ok(body) => response(
                &mut stream,
                "200 OK",
                "application/json",
                body.as_bytes(),
                false,
            ),
            Err(code) => response(
                &mut stream,
                &format!("{code} Fixture Error"),
                "application/json",
                b"{}",
                false,
            ),
        };
    }
    if (method == "POST" && path.starts_with("/demo-api/")
        || ["PATCH", "DELETE", "POST"].contains(&method)
            && path.starts_with("/api/")
            && query.is_empty())
        && let Some(fixture) = fixture
    {
        let headers: Vec<_> = request
            .lines()
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.to_ascii_lowercase(), v.trim()))
            .collect();
        let origins: Vec<_> = headers.iter().filter(|(k, _)| k == "origin").collect();
        let lengths: Vec<_> = headers
            .iter()
            .filter(|(k, _)| k == "content-length")
            .collect();
        if origins.len() != 1
            || origins[0].1 != format!("http://{}", hosts[0])
            || headers.iter().any(|(k, _)| k == "transfer-encoding")
            || !headers
                .iter()
                .any(|(k, v)| k == "content-type" && *v == "application/json")
            || lengths.len() != 1
        {
            return response(
                &mut stream,
                "403 Forbidden",
                "text/plain",
                b"Same-origin JSON required",
                false,
            );
        }
        let length: usize = lengths[0].1.parse().unwrap_or(usize::MAX);
        // Body-bearing P7 operations use the bounded language JSON budget.
        let max_body = if path.starts_with("/demo-api/p7_") {
            2_000_000
        } else {
            65_536
        };
        if length > max_body {
            return response(
                &mut stream,
                "413 Payload Too Large",
                "text/plain",
                b"Body too large",
                false,
            );
        }
        let path = path.to_owned();
        let mut body = header[end..].to_vec();
        while body.len() < length {
            let n = stream.read(&mut buffer)?;
            if n == 0 {
                return Ok(());
            }
            body.extend_from_slice(&buffer[..n]);
        }
        body.truncate(length);
        if path.starts_with("/api/") {
            return match fixture.lock().unwrap().wire.invoke(method, &path, &body) {
                Ok(body) => response(
                    &mut stream,
                    if method == "DELETE" {
                        "204 No Content"
                    } else {
                        "200 OK"
                    },
                    "application/json",
                    body.as_bytes(),
                    false,
                ),
                Err(code) => response(
                    &mut stream,
                    &format!("{code} Fixture Error"),
                    "application/json",
                    b"",
                    false,
                ),
            };
        }
        if path == "/demo-api/chat" {
            return crate::providers::stream_fixture::respond(&mut stream, &body);
        }
        // Explicit synthetic failure/race fixtures, never enabled by the static server.
        if body.windows(8).any(|w| w == b"__slow__") {
            std::thread::sleep(Duration::from_millis(250));
        }
        let result = fixture.lock().unwrap().call(&path, &body);
        return match result {
            Ok(value) => response(
                &mut stream,
                "200 OK",
                "application/json",
                &serde_json::to_vec(&value)?,
                false,
            ),
            Err(code) => response(
                &mut stream,
                &format!("{code} Fixture Error"),
                "application/json",
                b"{}",
                false,
            ),
        };
    }
    if method != "GET" && method != "HEAD" {
        return response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"Read only",
            false,
        );
    }
    let Some(path) = base.strip(path) else {
        return response(
            &mut stream,
            "404 Not Found",
            "text/plain",
            b"Not found",
            method == "HEAD",
        );
    };
    if let Some(asset) = path.strip_prefix('/').and_then(|path| assets.get(path)) {
        return response(
            &mut stream,
            "200 OK",
            &asset.mime,
            &asset.bytes,
            method == "HEAD",
        );
    }
    let (file, mime) = match path {
        "/" | "/index.html" => ("index.html", "text/html; charset=utf-8"),
        "/app.js" => ("app.js", "text/javascript; charset=utf-8"),
        "/app.mjs" if directory.join("app.mjs").is_file() => {
            ("app.mjs", "text/javascript; charset=utf-8")
        }
        "/ir.json" => ("ir.json", "application/json; charset=utf-8"),
        "/modules.json" => ("modules.json", "application/json; charset=utf-8"),
        "/ses.js" => ("ses.js", "text/javascript; charset=utf-8"),
        "/app.css" => ("app.css", "text/css; charset=utf-8"),
        "/ast.json" => ("ast.json", "application/json"),
        // Only present in the isolated real-browser test build.
        "/browser-test.js" => ("browser-test.js", "text/javascript; charset=utf-8"),
        "/routes.json" => ("routes.json", "application/json"),
        "/features.json" => ("features.json", "application/json"),
        _ if routes.iter().any(|r| r.matches_path(path)) => {
            ("index.html", "text/html; charset=utf-8")
        }
        _ => {
            return response(
                &mut stream,
                "404 Not Found",
                "text/plain",
                b"Not found",
                method == "HEAD",
            );
        }
    };
    match fs::read(directory.join(file)) {
        Ok(body) => response(&mut stream, "200 OK", mime, &body, method == "HEAD"),
        Err(_) => response(
            &mut stream,
            "404 Not Found",
            "text/plain",
            b"Not found",
            method == "HEAD",
        ),
    }
}
fn response(
    stream: &mut TcpStream,
    status: &str,
    mime: &str,
    body: &[u8],
    head: bool,
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    if !head {
        stream.write_all(body)?;
    }
    Ok(())
}
