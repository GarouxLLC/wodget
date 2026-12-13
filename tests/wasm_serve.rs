//! Integration tests for serving standalone WebAssembly bundles with
//! `wodget::server` (`wodget serve`) while preserving Classic bundle serving
//! and path-traversal protections.

#[path = "support/navigation.rs"]
mod navigation_fixture;

use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use wodget::{
    check::Policy,
    server, source_files,
    wasm::{WIR_MAGIC, WasmEmitOptions, WasmManifest, compile_wasm, compile_wasm_linked},
    web::{ApplicationBase, profile::Profile},
};

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-wasm-serve-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Minimal valid WebAssembly binary module (magic + version 1 + custom section).
fn synthetic_wasm_module(tag: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    // Custom section (id 0): name length + name bytes
    bytes.push(0x00);
    bytes.push((1 + tag.len()) as u8);
    bytes.push(tag.len() as u8);
    bytes.extend_from_slice(tag);
    bytes
}

fn send_raw_http(port: u16, raw: &[u8]) -> (String, Vec<u8>) {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket.write_all(raw).unwrap();
    let mut bytes = Vec::new();
    socket.read_to_end(&mut bytes).unwrap();
    let split = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response header terminator")
        + 4;
    (
        String::from_utf8(bytes[..split].to_vec()).unwrap(),
        bytes[split..].to_vec(),
    )
}

fn http_request(port: u16, method: &str, path: &str) -> (String, Vec<u8>) {
    let raw = format!("{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
    send_raw_http(port, raw.as_bytes())
}

#[test]
fn standalone_wasm_bundle_serves_all_artifacts_wasm_runtimes_and_bundled_assets() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime_dir = unique_temp_dir("runtimes");
    let bundle_dir = unique_temp_dir("standalone");

    let actor_core_wasm = synthetic_wasm_module(b"actor_core");
    let actor_full_wasm = synthetic_wasm_module(b"actor_full");
    let broker_wasm = synthetic_wasm_module(b"fetch_broker");
    let gateway_cap_wasm = synthetic_wasm_module(b"gateway_cap");
    let versioned_cap_wasm = synthetic_wasm_module(b"cap_v1_0");

    fs::write(
        runtime_dir.join("actor_wasm_runtime_core.wasm"),
        &actor_core_wasm,
    )
    .unwrap();
    fs::write(
        runtime_dir.join("actor_wasm_runtime.wasm"),
        &actor_full_wasm,
    )
    .unwrap();
    fs::write(runtime_dir.join("fetch_broker_wasm.wasm"), &broker_wasm).unwrap();

    // Compile a real multi-file Wodget app with bundled font + image assets.
    let policy: Policy = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/uix-presentation/policy.json")).unwrap(),
    )
    .unwrap();
    let linked = source_files::load(
        &repo_root.join("examples/uix-presentation/app.wodget"),
        Some(&repo_root.join("examples/uix-presentation")),
    )
    .unwrap();
    let options = WasmEmitOptions {
        runtime_dir: Some(runtime_dir.clone()),
        ..WasmEmitOptions::default()
    };
    let bundle = compile_wasm_linked(&linked, &policy, Profile::Uix1, None, &options)
        .expect("compile_wasm_linked should succeed");
    bundle.write_to(&bundle_dir).unwrap();

    // Also place full actor runtime + capability .wasm modules at bundle root.
    fs::write(bundle_dir.join("actor_wasm_runtime.wasm"), &actor_full_wasm).unwrap();
    fs::write(
        bundle_dir.join("gateway_capability_wasm.wasm"),
        &gateway_cap_wasm,
    )
    .unwrap();
    fs::write(bundle_dir.join("cap-v1.0.wasm"), &versioned_cap_wasm).unwrap();

    // Place adversarial / unallowlisted files that must NEVER be served.
    fs::write(bundle_dir.join("secret.txt"), "top secret").unwrap();
    fs::write(bundle_dir.join("evil.js"), "alert(1)").unwrap();
    fs::write(bundle_dir.join("unlisted.mjs"), "export default 1;").unwrap();
    fs::write(bundle_dir.join(".hidden.wasm"), &gateway_cap_wasm).unwrap();
    fs::create_dir_all(bundle_dir.join("nested")).unwrap();
    fs::write(bundle_dir.join("nested/secret.wasm"), &gateway_cap_wasm).unwrap();
    fs::write(bundle_dir.join("assets/unlisted.png"), b"not-in-manifest").unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    thread::spawn(move || server::serve_listener(served_dir, listener).unwrap());

    // 1. HTML document (/ and /index.html) with WASM CSP ('wasm-unsafe-eval', font-src 'self', no 'unsafe-eval').
    for path in ["/", "/index.html"] {
        let (headers, body) = http_request(port, "GET", path);
        assert!(
            headers.starts_with("HTTP/1.1 200 OK\r\n"),
            "{path}: {headers}"
        );
        assert!(
            headers.contains("Content-Type: text/html; charset=utf-8\r\n"),
            "{path}: {headers}"
        );
        assert!(headers.contains("X-Content-Type-Options: nosniff\r\n"));
        assert!(
            headers.contains("Content-Security-Policy:"),
            "{path}: missing CSP header: {headers}"
        );
        assert!(
            headers.contains("script-src 'self' 'wasm-unsafe-eval'"),
            "{path}: CSP must allow wasm-unsafe-eval: {headers}"
        );
        assert!(
            headers.contains("font-src 'self'"),
            "{path}: CSP must allow bundled fonts: {headers}"
        );
        assert!(
            !headers.contains("'unsafe-eval'"),
            "{path}: WASM CSP must not grant unsafe-eval: {headers}"
        );
        assert!(!body.is_empty());
        assert_eq!(body, bundle.index_html.as_ref().unwrap().as_bytes());
    }

    // 2. /dom-shell.mjs
    let (headers, body) = http_request(port, "GET", "/dom-shell.mjs");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: text/javascript; charset=utf-8\r\n"));
    assert!(!body.is_empty());
    assert_eq!(body, bundle.dom_shell_mjs.as_bytes());

    // 3. /manifest.json
    let (headers, body) = http_request(port, "GET", "/manifest.json");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: application/json; charset=utf-8\r\n"));
    assert!(!body.is_empty());
    let served_manifest: WasmManifest =
        serde_json::from_slice(&body).expect("manifest.json must parse as WasmManifest");
    assert_eq!(served_manifest.target, "wasm-standalone");
    assert!(!served_manifest.assets.is_empty());

    // 4. /app.wir
    let (headers, body) = http_request(port, "GET", "/app.wir");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: application/octet-stream\r\n"));
    assert!(body.starts_with(WIR_MAGIC));
    assert_eq!(body, bundle.app_wir);

    // 5. /app.css and /modules.json
    let (headers, body) = http_request(port, "GET", "/app.css");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: text/css; charset=utf-8\r\n"));
    assert_eq!(body, bundle.app_css.as_bytes());

    let (headers, body) = http_request(port, "GET", "/modules.json");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: application/json; charset=utf-8\r\n"));
    assert!(!body.is_empty());

    // 6. Root runtime & capability .wasm files
    for (path, expected) in [
        ("/actor_wasm_runtime_core.wasm", &actor_core_wasm),
        ("/actor_wasm_runtime.wasm", &actor_full_wasm),
        ("/fetch_broker_wasm.wasm", &broker_wasm),
        ("/gateway_capability_wasm.wasm", &gateway_cap_wasm),
        ("/cap-v1.0.wasm", &versioned_cap_wasm),
    ] {
        let (headers, body) = http_request(port, "GET", path);
        assert!(
            headers.starts_with("HTTP/1.1 200 OK\r\n"),
            "{path}: {headers}"
        );
        assert!(
            headers.contains("Content-Type: application/wasm\r\n"),
            "{path}: {headers}"
        );
        assert!(headers.contains("X-Content-Type-Options: nosniff\r\n"));
        assert_eq!(&body, expected, "{path}: body mismatch");
    }

    // 7. Bundled assets (font + image), licenses, and assets.json
    let (headers, body) = http_request(port, "GET", "/assets.json");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: application/json; charset=utf-8\r\n"));
    assert!(!body.is_empty());

    let mut saw_font = false;
    let mut saw_image = false;
    for asset in served_manifest.assets.values() {
        let req_path = format!("/{}", asset.path);
        let (headers, body) = http_request(port, "GET", &req_path);
        assert!(
            headers.starts_with("HTTP/1.1 200 OK\r\n"),
            "{req_path}: {headers}"
        );
        assert!(
            headers.contains(&format!("Content-Type: {}\r\n", asset.mime)),
            "{req_path}: expected MIME {}, got {headers}",
            asset.mime
        );
        assert_eq!(body.len(), asset.bytes, "{req_path}: byte count mismatch");
        if asset.mime.starts_with("font/") {
            saw_font = true;
        }
        if asset.mime.starts_with("image/") {
            saw_image = true;
        }
        for license in &asset.licenses {
            let lic_path = format!("/{license}");
            let (lic_headers, lic_body) = http_request(port, "GET", &lic_path);
            assert!(
                lic_headers.starts_with("HTTP/1.1 200 OK\r\n"),
                "{lic_path}: {lic_headers}"
            );
            assert!(
                lic_headers.contains("Content-Type: text/plain; charset=utf-8\r\n"),
                "{lic_path}: {lic_headers}"
            );
            assert!(!lic_body.is_empty());
        }
    }
    assert!(saw_font, "expected bundled font asset in uix-presentation");
    assert!(
        saw_image,
        "expected bundled image asset in uix-presentation"
    );

    // 8. HEAD requests return matching Content-Length and empty body.
    for (path, expected_len) in [
        ("/", bundle.index_html.as_ref().unwrap().len()),
        ("/dom-shell.mjs", bundle.dom_shell_mjs.len()),
        ("/app.wir", bundle.app_wir.len()),
        ("/fetch_broker_wasm.wasm", broker_wasm.len()),
    ] {
        let (headers, body) = http_request(port, "HEAD", path);
        assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "HEAD {path}");
        assert!(
            headers.contains(&format!("Content-Length: {expected_len}\r\n")),
            "HEAD {path}: {headers}"
        );
        assert!(body.is_empty(), "HEAD {path} must have empty body");
    }

    // 9. Unallowlisted, traversal, nested, and malformed .wasm paths return 404.
    for denied in [
        "/secret.txt",
        "/../Cargo.toml",
        "/%2e%2e/Cargo.toml",
        "/evil.js",
        "/unlisted.mjs",
        "/nested/secret.wasm",
        "/../secret.wasm",
        "/..\\secret.wasm",
        "/sub\\secret.wasm",
        "/.wasm",
        "/.hidden.wasm",
        "/..wasm",
        "/a..b.wasm",
        "/a..wasm",
        "/%2e%2e%2fsecret.wasm",
        "/gateway_capability_wasm.WASM",
        "/missing.wasm",
        "/assets/unlisted.png",
        "/flow-contract.evidence.json",
    ] {
        let (headers, _) = http_request(port, "GET", denied);
        assert!(
            headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "expected 404 for {denied}, got: {headers}"
        );
    }

    // Null byte inside a .wasm request path must be rejected with 404.
    let mut nul_req = b"GET /evil\x00.wasm HTTP/1.1\r\nHost: localhost:".to_vec();
    nul_req.extend_from_slice(port.to_string().as_bytes());
    nul_req.extend_from_slice(b"\r\n\r\n");
    let (headers, _) = send_raw_http(port, &nul_req);
    assert!(
        headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "expected 404 for NUL byte .wasm path, got: {headers}"
    );

    let _ = fs::remove_dir_all(&runtime_dir);
    let _ = fs::remove_dir_all(&bundle_dir);
}

#[test]
fn standalone_wasm_bundle_without_fonts_enforces_font_src_none_and_supports_base_and_routes() {
    let runtime_dir = unique_temp_dir("base-runtimes");
    let bundle_dir = unique_temp_dir("base-bundle");

    let actor_core_wasm = synthetic_wasm_module(b"nav_actor_core");
    let broker_wasm = synthetic_wasm_module(b"nav_broker");
    fs::write(
        runtime_dir.join("actor_wasm_runtime_core.wasm"),
        &actor_core_wasm,
    )
    .unwrap();
    fs::write(runtime_dir.join("fetch_broker_wasm.wasm"), &broker_wasm).unwrap();

    let options = WasmEmitOptions {
        base: ApplicationBase::parse("/apps/demo/").unwrap(),
        runtime_dir: Some(runtime_dir.clone()),
        ..WasmEmitOptions::default()
    };
    let bundle = compile_wasm(
        navigation_fixture::SOURCE,
        &navigation_fixture::policy(),
        Profile::Legacy,
        &options,
    )
    .expect("compile_wasm with base_path and routes should succeed");
    bundle.write_to(&bundle_dir).unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    thread::spawn(move || server::serve_listener(served_dir, listener).unwrap());

    // Document at configured base path gets font-src 'none' and wasm-unsafe-eval.
    let (headers, body) = http_request(port, "GET", "/apps/demo/");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
    assert!(headers.contains("Content-Type: text/html; charset=utf-8\r\n"));
    assert!(headers.contains("script-src 'self' 'wasm-unsafe-eval'"));
    assert!(headers.contains("font-src 'none'"));
    assert!(!headers.contains("'unsafe-eval'"));
    assert_eq!(body, bundle.index_html.as_ref().unwrap().as_bytes());

    // WASM artifacts under base path succeed with exact MIME types.
    for (path, mime) in [
        ("/apps/demo/dom-shell.mjs", "text/javascript; charset=utf-8"),
        (
            "/apps/demo/manifest.json",
            "application/json; charset=utf-8",
        ),
        ("/apps/demo/app.wir", "application/octet-stream"),
        (
            "/apps/demo/actor_wasm_runtime_core.wasm",
            "application/wasm",
        ),
        ("/apps/demo/fetch_broker_wasm.wasm", "application/wasm"),
    ] {
        let (headers, body) = http_request(port, "GET", path);
        assert!(
            headers.starts_with("HTTP/1.1 200 OK\r\n"),
            "{path}: {headers}"
        );
        assert!(
            headers.contains(&format!("Content-Type: {mime}\r\n")),
            "{path}: {headers}"
        );
        assert!(!body.is_empty(), "{path}: empty body");
    }

    // Admitted deep-link route from manifest.json serves index.html.
    let (headers, body) = http_request(port, "GET", "/apps/demo/items/company-01");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
    assert!(headers.contains("Content-Type: text/html; charset=utf-8\r\n"));
    assert_eq!(body, bundle.index_html.as_ref().unwrap().as_bytes());

    // Paths outside base path or missing .wasm return 404.
    for denied in ["/", "/dom-shell.mjs", "/apps/demo/missing.wasm"] {
        let (headers, _) = http_request(port, "GET", denied);
        assert!(
            headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "expected 404 for {denied}, got: {headers}"
        );
    }

    let _ = fs::remove_dir_all(&runtime_dir);
    let _ = fs::remove_dir_all(&bundle_dir);
}

#[test]
fn classic_bundle_serving_and_strict_csp_remain_unchanged() {
    let dir = unique_temp_dir("classic");
    let policy: Policy = serde_json::from_str(include_str!("../examples/policy.json")).unwrap();
    wodget::modules::link(
        "app.ifc",
        &BTreeMap::from([(
            "app.ifc".into(),
            include_str!("../examples/studio.wodget").into(),
        )]),
    )
    .unwrap()
    .compile(&policy, true)
    .unwrap()
    .write_to(&dir)
    .unwrap();
    fs::write(dir.join("secret.txt"), "do not serve").unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = dir.clone();
    thread::spawn(move || server::serve_listener(served_dir, listener).unwrap());

    let (headers, body) = http_request(port, "GET", "/");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: text/html; charset=utf-8\r\n"));
    assert!(
        !headers.contains("Content-Security-Policy:"),
        "Classic bundle HTTP headers must remain unchanged: {headers}"
    );
    assert!(!headers.contains("wasm-unsafe-eval"));
    let html = String::from_utf8(body).unwrap();
    assert!(html.contains("script-src 'self' 'unsafe-eval'"));
    assert!(html.contains("connect-src 'none'"));

    for (path, mime) in [
        ("/app.js", "text/javascript; charset=utf-8"),
        ("/ses.js", "text/javascript; charset=utf-8"),
        ("/app.css", "text/css; charset=utf-8"),
        ("/ir.json", "application/json; charset=utf-8"),
        ("/modules.json", "application/json; charset=utf-8"),
    ] {
        let (headers, body) = http_request(port, "GET", path);
        assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{path}");
        assert!(
            headers.contains(&format!("Content-Type: {mime}\r\n")),
            "{path}: {headers}"
        );
        assert!(!body.is_empty(), "{path}");
    }

    for missing in [
        "/dom-shell.mjs",
        "/manifest.json",
        "/app.wir",
        "/actor_wasm_runtime.wasm",
        "/fetch_broker_wasm.wasm",
        "/secret.txt",
    ] {
        let (headers, _) = http_request(port, "GET", missing);
        assert!(
            headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "expected 404 for {missing}, got: {headers}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn malformed_wasm_manifest_rejects_before_dispatch() {
    let dir = unique_temp_dir("invalid-manifest");
    fs::write(dir.join("dom-shell.mjs"), "export function mount() {}").unwrap();
    for manifest in [
        r#"{"base_path":"//outside/"}"#.to_owned(),
        r#"{"base_path":"relative/path/"}"#.to_owned(),
        "{".to_owned(),
    ] {
        fs::write(dir.join("manifest.json"), manifest).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        assert!(server::serve_listener(dir.clone(), listener).is_err());
    }
    let _ = fs::remove_dir_all(&dir);
}
