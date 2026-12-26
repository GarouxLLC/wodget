//! Loopback-only static development server, not a production HTTP stack.
use crate::backends::web::host_adapters::is_valid_csp_origin;
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

/// Builds the HTTP `Content-Security-Policy` header for a WASM bundle,
/// matching `crate::backends::wasm::bundle`'s `<meta>` CSP byte-for-byte.
fn build_wasm_csp(
    has_fonts: bool,
    origins: &std::collections::BTreeMap<String, usize>,
    img_origins: &[String],
) -> std::io::Result<String> {
    let mut connect_src = String::from("'self'");
    for origin in origins.keys() {
        if !is_valid_csp_origin(origin) {
            return Err(std::io::Error::other(format!(
                "invalid origin in wasm manifest: {origin:?}"
            )));
        }
        connect_src.push(' ');
        connect_src.push_str(origin);
    }
    let mut sorted_img_origins = std::collections::BTreeSet::new();
    for origin in img_origins {
        if !is_valid_csp_origin(origin) {
            return Err(std::io::Error::other(format!(
                "invalid img origin in wasm manifest: {origin:?}"
            )));
        }
        sorted_img_origins.insert(origin.as_str());
    }
    let mut img_src = String::from("'self'");
    for origin in sorted_img_origins {
        img_src.push(' ');
        img_src.push_str(origin);
    }
    let font_policy = if has_fonts { "'self'" } else { "'none'" };
    Ok(format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src {connect_src}; img-src {img_src}; font-src {font_policy}; base-uri 'none'; form-action 'none'; object-src 'none'"
    ))
}

fn is_regular_non_symlink(path: &std::path::Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    meta.is_file() && !meta.file_type().is_symlink() && !reparse
}

/// Validates a root-level `.wasm` filename (`/<ASCII [A-Za-z0-9._-]+>.wasm`)
/// without path separators, backslashes, null bytes, leading dots, or `..`.
fn safe_root_wasm_filename(path: &str) -> Option<&str> {
    let name = path.strip_prefix('/')?;
    let stem = name.strip_suffix(".wasm")?;
    if stem.is_empty()
        || name.len() > 255
        || name.starts_with('.')
        || name.contains("..")
        || !stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(name)
}

/// Validates a compiler-owned root-level `.wir` filename: `/app.wir` or
/// `/actor-<u32>.wir` (canonical base-10 index without leading zeros) without
/// path separators, backslashes, null bytes, leading dots, or `..`.
fn safe_root_wir_filename(path: &str) -> Option<&str> {
    let name = path.strip_prefix('/')?;
    if name == "app.wir" {
        return Some(name);
    }
    let rest = name.strip_prefix("actor-")?;
    let digits = rest.strip_suffix(".wir")?;
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
        || digits.parse::<u32>().is_err()
    {
        return None;
    }
    Some(name)
}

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
struct ServeState {
    directory: PathBuf,
    port: u16,
    fixture: Option<std::sync::Mutex<crate::fixture::Fixture>>,
    routes: Vec<crate::web::navigation::Plan>,
    assets: std::collections::BTreeMap<String, crate::assets::delivery::ServedAsset>,
    base: crate::web::ApplicationBase,
    wasm_csp: Option<String>,
    wir_files: Option<std::collections::BTreeSet<String>>,
}

fn serve_mode(
    directory: PathBuf,
    listener: TcpListener,
    crm: bool,
    announce: Option<&str>,
) -> std::io::Result<()> {
    let fixture = if crm {
        Some(std::sync::Mutex::new(crate::fixture::Fixture::default()))
    } else {
        None
    };
    let directory = directory.canonicalize()?;
    let (assets, wasm_csp, base, wir_files, routes) = {
        let _bundle_lock = crate::backends::wasm::acquire_bundle_read_lock(&directory)?;
        let assets = crate::assets::delivery::capture(&directory)?;
        let wasm_manifest_file = directory.join("manifest.json");
        let wasm_bundle = (is_regular_non_symlink(&directory.join("dom-shell.mjs"))
            || is_regular_non_symlink(&wasm_manifest_file))
            && !directory.join("app.js").is_file();
        #[derive(serde::Deserialize)]
        struct WasmServeActorModule {
            #[serde(default)]
            wir: Option<String>,
        }
        #[derive(serde::Deserialize)]
        struct WasmServeRuntime {
            #[serde(default)]
            wir: Option<String>,
            #[serde(default)]
            actor_modules: Option<Vec<WasmServeActorModule>>,
        }
        #[derive(serde::Deserialize)]
        struct WasmServeManifest {
            #[serde(default)]
            base_path: Option<String>,
            #[serde(default)]
            navigation_routes: Vec<crate::web::navigation::Plan>,
            #[serde(default)]
            origins: std::collections::BTreeMap<String, usize>,
            #[serde(default)]
            img_origins: Vec<String>,
            #[serde(default)]
            artifacts: std::collections::BTreeMap<String, serde_json::Value>,
            #[serde(default)]
            runtime: Option<WasmServeRuntime>,
        }
        let wasm_manifest = if wasm_bundle && is_regular_non_symlink(&wasm_manifest_file) {
            let mut bytes = Vec::new();
            fs::File::open(&wasm_manifest_file)?
                .take(2_000_001)
                .read_to_end(&mut bytes)?;
            if bytes.len() > 2_000_000 {
                return Err(std::io::Error::other("wasm manifest too large"));
            }
            Some(
                serde_json::from_slice::<WasmServeManifest>(&bytes)
                    .map_err(std::io::Error::other)?,
            )
        } else {
            None
        };
        let wasm_csp = if wasm_bundle {
            let has_fonts = assets.values().any(|asset| asset.mime.starts_with("font/"));
            let empty_origins = std::collections::BTreeMap::new();
            let origins = wasm_manifest
                .as_ref()
                .map(|manifest| &manifest.origins)
                .unwrap_or(&empty_origins);
            let img_origins = wasm_manifest
                .as_ref()
                .map(|manifest| manifest.img_origins.as_slice())
                .unwrap_or(&[]);
            Some(build_wasm_csp(has_fonts, origins, img_origins)?)
        } else {
            None
        };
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
        } else if let Some(base_path) = wasm_manifest
            .as_ref()
            .and_then(|manifest| manifest.base_path.as_deref())
        {
            crate::web::ApplicationBase::parse(base_path).map_err(std::io::Error::other)?
        } else {
            crate::web::ApplicationBase::default()
        };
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
        let wir_files = wasm_manifest.as_ref().map(|manifest| {
            let mut declared = std::collections::BTreeSet::new();
            let mut record = |raw: &str| {
                let cleaned = raw.trim_start_matches("./");
                if crate::artifacts::portable_path(cleaned)
                    && safe_root_wir_filename(&format!("/{cleaned}")).is_some()
                {
                    declared.insert(cleaned.to_owned());
                }
            };
            for key in manifest.artifacts.keys() {
                if key.ends_with(".wir") {
                    record(key);
                }
            }
            if let Some(rt) = &manifest.runtime {
                if let Some(wir) = rt.wir.as_deref() {
                    record(wir);
                }
                if let Some(mods) = &rt.actor_modules {
                    for m in mods {
                        if let Some(wir) = m.wir.as_deref() {
                            record(wir);
                        }
                    }
                }
            }
            declared
        });
        let route_file = directory.join("routes.json");
        let routes: Vec<crate::web::navigation::Plan> = if route_file.is_file() {
            if fs::metadata(&route_file)?.len() > 2_000_000 {
                return Err(std::io::Error::other("route manifest too large"));
            }
            serde_json::from_slice(&fs::read(route_file)?).map_err(std::io::Error::other)?
        } else if let Some(manifest) = wasm_manifest.as_ref() {
            manifest.navigation_routes.clone()
        } else {
            vec![]
        };
        (assets, wasm_csp, base, wir_files, routes)
    };
    let port = listener.local_addr()?.port();
    if let Some(name) = announce {
        println!(
            "{name}: http://{}{} (Ctrl+C to stop)",
            listener.local_addr()?,
            base.as_str()
        );
    }
    let state = Arc::new(ServeState {
        directory,
        port,
        fixture,
        routes,
        assets,
        base,
        wasm_csp,
        wir_files,
    });
    let (tx, rx) = std::sync::mpsc::sync_channel::<TcpStream>(8);
    let rx = Arc::new(std::sync::Mutex::new(rx));
    for _ in 0..4 {
        let rx = rx.clone();
        let state = state.clone();
        std::thread::spawn(move || {
            loop {
                let stream = { rx.lock().expect("receiver lock").recv() };
                match stream {
                    Ok(stream) => {
                        let _ = handle(stream, state.clone());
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
fn handle(mut stream: TcpStream, state: Arc<ServeState>) -> std::io::Result<()> {
    let directory = &state.directory;
    let port = state.port;
    let fixture = state.fixture.as_ref();
    let routes = &state.routes;
    let assets = &state.assets;
    let base = &state.base;
    let wasm_csp = state.wasm_csp.as_deref();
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
        && let Some(fixture) = fixture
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
        return response_with_csp(
            &mut stream,
            "200 OK",
            &asset.mime,
            &asset.bytes,
            method == "HEAD",
            wasm_csp,
        );
    }
    if let Some(wasm_file) = safe_root_wasm_filename(path) {
        let full = directory.join(wasm_file);
        let body = {
            let _lock = crate::backends::wasm::acquire_bundle_read_lock(directory)?;
            if is_regular_non_symlink(&full) {
                fs::read(full).ok()
            } else {
                None
            }
        };
        if let Some(body) = body {
            return response_with_csp(
                &mut stream,
                "200 OK",
                "application/wasm",
                &body,
                method == "HEAD",
                wasm_csp,
            );
        }
        return response(
            &mut stream,
            "404 Not Found",
            "text/plain",
            b"Not found",
            method == "HEAD",
        );
    }
    if let Some(wir_file) = safe_root_wir_filename(path) {
        let allowed = state
            .wir_files
            .as_ref()
            .is_none_or(|declared| declared.contains(wir_file));
        let full = directory.join(wir_file);
        let body = if allowed {
            let _lock = crate::backends::wasm::acquire_bundle_read_lock(directory)?;
            if is_regular_non_symlink(&full) {
                fs::read(full).ok()
            } else {
                None
            }
        } else {
            None
        };
        if let Some(body) = body {
            return response_with_csp(
                &mut stream,
                "200 OK",
                "application/octet-stream",
                &body,
                method == "HEAD",
                wasm_csp,
            );
        }
        return response(
            &mut stream,
            "404 Not Found",
            "text/plain",
            b"Not found",
            method == "HEAD",
        );
    }
    let (file, mime, reject_symlink) = match path {
        "/" | "/index.html" => ("index.html", "text/html; charset=utf-8", false),
        "/app.js" => ("app.js", "text/javascript; charset=utf-8", false),
        "/app.mjs" if directory.join("app.mjs").is_file() => {
            ("app.mjs", "text/javascript; charset=utf-8", false)
        }
        "/dom-shell.mjs" => ("dom-shell.mjs", "text/javascript; charset=utf-8", true),
        "/stream-swap.mjs" => ("stream-swap.mjs", "text/javascript; charset=utf-8", true),
        "/manifest.json" => ("manifest.json", "application/json; charset=utf-8", true),
        "/ir.json" => ("ir.json", "application/json; charset=utf-8", false),
        "/modules.json" => ("modules.json", "application/json; charset=utf-8", false),
        "/ses.js" => ("ses.js", "text/javascript; charset=utf-8", false),
        "/app.css" => ("app.css", "text/css; charset=utf-8", false),
        "/ast.json" => ("ast.json", "application/json", false),
        // Only present in the isolated real-browser test build.
        "/browser-test.js" => ("browser-test.js", "text/javascript; charset=utf-8", false),
        "/routes.json" => ("routes.json", "application/json", false),
        "/features.json" => ("features.json", "application/json", false),
        _ if routes.iter().any(|r| r.matches_path(path)) => {
            ("index.html", "text/html; charset=utf-8", false)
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
    let full = directory.join(file);
    let read_result = {
        let _lock = crate::backends::wasm::acquire_bundle_read_lock(directory)?;
        if reject_symlink && !is_regular_non_symlink(&full) {
            None
        } else {
            fs::read(full).ok()
        }
    };
    match read_result {
        Some(body) => response_with_csp(
            &mut stream,
            "200 OK",
            mime,
            &body,
            method == "HEAD",
            wasm_csp,
        ),
        None => response(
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
    response_with_csp(stream, status, mime, body, head, None)
}
fn response_with_csp(
    stream: &mut TcpStream,
    status: &str,
    mime: &str,
    body: &[u8],
    head: bool,
    csp: Option<&str>,
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n",
        body.len()
    )?;
    if let Some(policy) = csp {
        write!(stream, "Content-Security-Policy: {policy}\r\n")?;
    }
    write!(stream, "Connection: close\r\n\r\n")?;
    if !head {
        stream.write_all(body)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        build_wasm_csp, is_valid_csp_origin, safe_root_wasm_filename, safe_root_wir_filename,
    };
    use std::collections::BTreeMap;

    #[test]
    fn root_wir_filename_validation_accepts_canonical_names_and_rejects_traversal() {
        for valid in [
            "/app.wir",
            "/actor-0.wir",
            "/actor-1.wir",
            "/actor-42.wir",
            "/actor-4095.wir",
        ] {
            assert_eq!(safe_root_wir_filename(valid), Some(&valid[1..]), "{valid}");
        }
        for rejected in [
            "",
            "app.wir",
            "actor-0.wir",
            "/.wir",
            "/secret.wir",
            "/actor-.wir",
            "/actor-00.wir",
            "/actor-01.wir",
            "/actor-abc.wir",
            "/actor-999999999999999999999.wir",
            "/nested/actor-0.wir",
            "/../app.wir",
            "/../actor-0.wir",
            "/..\\app.wir",
            "//app.wir",
            "/app.WIR",
            "/actor-0.wir.js",
            "/actor-0\0.wir",
        ] {
            assert_eq!(safe_root_wir_filename(rejected), None, "{rejected:?}");
        }
    }

    #[test]
    fn root_wasm_filename_validation_accepts_safe_ascii_and_rejects_traversal() {
        for valid in [
            "/actor_wasm_runtime.wasm",
            "/actor_wasm_runtime_core.wasm",
            "/fetch_broker_wasm.wasm",
            "/gateway_capability_wasm.wasm",
            "/cap-v1.0.wasm",
            "/A9_z-0.1.wasm",
        ] {
            assert_eq!(safe_root_wasm_filename(valid), Some(&valid[1..]), "{valid}");
        }
        let too_long = format!("/{}.wasm", "a".repeat(251));
        for rejected in [
            "",
            "actor_wasm_runtime.wasm",
            "/.wasm",
            "/.hidden.wasm",
            "/..wasm",
            "/a..b.wasm",
            "/a..wasm",
            "/nested/secret.wasm",
            "//actor_wasm_runtime.wasm",
            "/../secret.wasm",
            "/..\\secret.wasm",
            "/sub\\secret.wasm",
            "/evil\0.wasm",
            "/%2e%2e/secret.wasm",
            "/space name.wasm",
            "/evil.WASM",
            "/evil.wasm.js",
            "/café.wasm",
            too_long.as_str(),
        ] {
            assert_eq!(safe_root_wasm_filename(rejected), None, "{rejected:?}");
        }
    }

    #[test]
    fn csp_origin_validation_accepts_canonical_origins_and_rejects_injection() {
        for valid in [
            "http://127.0.0.1",
            "http://127.0.0.1:43211",
            "http://localhost",
            "http://localhost:8080",
            "https://api.example.com",
            "https://api.example.com:8443",
            "https://127.0.0.1:8443",
            "https://sub-1.api2.example.invalid",
        ] {
            assert!(is_valid_csp_origin(valid), "should accept {valid:?}");
        }
        let overlong = format!("https://{}.example.com", "a".repeat(1025));
        for rejected in [
            "",
            "*",
            "'self'",
            "https://",
            "http://",
            "http://evil.com",
            "http://evil.com:8080",
            "ws://127.0.0.1:8080",
            "wss://api.example.com",
            "javascript:alert(1)",
            "data:text/html,hi",
            "https://evil.com; script-src 'unsafe-inline'",
            "https://evil.com/path",
            "https://evil.com/",
            "https://evil.com?query=1",
            "https://evil.com#frag",
            "https://user@evil.com",
            "https://user:pass@evil.com",
            "https://evil.com,https://other.com",
            "https://evil.com https://other.com",
            "https://evil.com\r\nX-Injected: 1",
            "https://evil.com\0",
            "https://API.EXAMPLE.COM",
            "https://api.example.com:443",
            "http://127.0.0.1:80",
            "http://127.0.0.1:0",
            "http://127.0.0.1:08080",
            "http://127.0.0.1:99999",
            "http://127.0.0.1:+8080",
            "http://127.0.0.1:8080:9090",
            "https://api.example.com.",
            "https://-bad.example.com",
            "https://bad-.example.com",
            "https://a..b.com",
            "https://127.1",
            "https://0x7f000001",
            "https://127.0.0.01",
            "https://[::1]:8443",
            overlong.as_str(),
        ] {
            assert!(!is_valid_csp_origin(rejected), "should reject {rejected:?}");
        }
    }

    #[test]
    fn build_wasm_csp_emits_sorted_validated_origins_and_fails_closed() {
        let empty = BTreeMap::new();
        assert_eq!(
            build_wasm_csp(false, &empty, &[]).unwrap(),
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'"
        );
        assert_eq!(
            build_wasm_csp(true, &empty, &[]).unwrap(),
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'"
        );

        let origins = BTreeMap::from([
            ("https://z-api.example.com".to_owned(), 3),
            ("http://127.0.0.1:43211".to_owned(), 2),
        ]);
        assert_eq!(
            build_wasm_csp(false, &origins, &[]).unwrap(),
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self' http://127.0.0.1:43211 https://z-api.example.com; img-src 'self'; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'"
        );

        let img_origins = vec![
            "https://tile.openstreetmap.org".to_owned(),
            "http://127.0.0.1:8080".to_owned(),
            "https://tile.openstreetmap.org".to_owned(),
        ];
        assert_eq!(
            build_wasm_csp(false, &empty, &img_origins).unwrap(),
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self' http://127.0.0.1:8080 https://tile.openstreetmap.org; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'"
        );

        let bad = BTreeMap::from([("https://evil.com; script-src 'unsafe-inline'".to_owned(), 2)]);
        assert!(build_wasm_csp(false, &bad, &[]).is_err());

        let bad_img = vec!["https://tile.openstreetmap.org; script-src 'unsafe-inline'".to_owned()];
        assert!(build_wasm_csp(false, &empty, &bad_img).is_err());
    }
}
