use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use wodget::{check::Policy, compile, server};

#[test]
fn malformed_application_manifests_reject_before_dispatch() {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("http-invalid-base-{id}"));
    fs::create_dir_all(&dir).unwrap();
    for manifest in [
        r#"{"schema_version":2,"base":"/apps/x/"}"#.to_owned(),
        r#"{"schema_version":1,"base":"//outside/"}"#.to_owned(),
        r#"{"schema_version":1,"base":"/apps/x/","extra":true}"#.to_owned(),
        "{".into(),
        " ".repeat(2049),
    ] {
        fs::write(dir.join("application.json"), manifest).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        assert!(server::serve_listener(dir.clone(), listener).is_err());
    }
}

#[test]
fn asset_delivery_serves_validated_immutable_bytes_with_exact_mime_and_allowlist() {
    use wodget::{
        artifacts::Artifacts,
        assets::bundle::{self, AssetInput, AssetKind},
    };
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("http-assets-{id}"));
    let snapshots = std::collections::BTreeMap::from([
        (
            "font.ttf".into(),
            include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf").to_vec(),
        ),
        (
            "OFL.txt".into(),
            include_bytes!("../fixtures/uix-assets/OFL.txt").to_vec(),
        ),
    ]);
    let bundle = bundle::build(
        &[AssetInput {
            symbol: "app.ifc::font".into(),
            kind: AssetKind::Font,
            path: "font.ttf".into(),
            licenses: vec!["OFL.txt".into()],
        }],
        &snapshots,
    )
    .unwrap();
    let asset = bundle.manifest.assets[0].clone();
    let mut artifacts = Artifacts::default();
    bundle.insert_into(&mut artifacts).unwrap();
    artifacts.write_to(&dir).unwrap();
    fs::write(dir.join("unlisted.ttf"), &snapshots["font.ttf"]).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = dir.clone();
    thread::spawn(move || server::serve_listener(served, listener).unwrap());
    let request = |method: &str, path: &str| {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            socket,
            "{method} /{path} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"
        )
        .unwrap();
        let mut bytes = vec![];
        socket.read_to_end(&mut bytes).unwrap();
        let end = bytes.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
        (
            String::from_utf8(bytes[..end].to_vec()).unwrap(),
            bytes[end..].to_vec(),
        )
    };
    let (headers, bytes) = request("GET", &asset.path);
    assert!(headers.starts_with("HTTP/1.1 200"));
    assert!(headers.contains("Content-Type: font/ttf\r\n"));
    assert!(headers.contains("X-Content-Type-Options: nosniff\r\n"));
    assert_eq!(bytes, snapshots["font.ttf"]);
    let (headers, bytes) = request("HEAD", &asset.path);
    assert!(headers.contains(&format!(
        "Content-Length: {}\r\n",
        snapshots["font.ttf"].len()
    )));
    assert!(bytes.is_empty());
    let (headers, bytes) = request("GET", &asset.licenses[0]);
    assert!(headers.contains("Content-Type: text/plain; charset=utf-8\r\n"));
    assert_eq!(bytes, snapshots["OFL.txt"]);
    assert!(
        request("GET", "assets.json")
            .0
            .contains("Content-Type: application/json; charset=utf-8\r\n")
    );
    for path in [
        "unlisted.ttf",
        "assets/not-listed.ttf",
        "../Cargo.toml",
        "assets/%2e%2e/Cargo.toml",
    ] {
        assert!(request("GET", path).0.starts_with("HTTP/1.1 404"), "{path}");
    }
    fs::write(dir.join(&asset.path), b"corrupt after startup").unwrap();
    assert_eq!(request("GET", &asset.path).1, snapshots["font.ttf"]);
    let rejected = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    assert!(server::serve_listener(dir, rejected).is_err());
}

#[test]
fn malformed_header_bytes_cannot_exhaust_fixture_workers_or_parse_body_as_headers() {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("headers-{id}"));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("index.html"), "healthy").unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || server::serve_fixture_listener(dir, listener).unwrap());
    let request = |bytes: &[u8]| {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket.write_all(bytes).unwrap();
        let mut result = String::new();
        socket.read_to_string(&mut result).unwrap();
        result
    };
    for invalid in [
        &[0xff][..],
        &[0xc0, 0xaf],
        &[0xe2, 0x82],
        &[0xf0, 0x80, 0x80, 0x80],
    ] {
        for suffix in ["", "abc", "abcdef"] {
            let mut bytes = format!(
                "POST /demo-api/list_companies HTTP/1.1\r\nHost: localhost:{port}\r\nX-Bad: "
            )
            .into_bytes();
            bytes.extend_from_slice(invalid);
            bytes.extend_from_slice(format!("{suffix}\r\n\r\n").as_bytes());
            assert!(request(&bytes).starts_with("HTTP/1.1 400"));
        }
    }
    // Body bytes buffered with the header must never be scanned as Host headers.
    let get = format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\nHost: evil.example\r\n");
    assert!(request(get.as_bytes()).starts_with("HTTP/1.1 200"));
    for _ in 0..8 {
        assert!(
            request(format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").as_bytes())
                .ends_with("healthy")
        );
    }
}

#[test]
fn loopback_delivery_rejects_foreign_hosts_methods_and_paths() {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("http-{id}"));
    let policy: Policy = serde_json::from_str(include_str!("../examples/policy.json")).unwrap();
    wodget::modules::link(
        "app.ifc",
        &std::collections::BTreeMap::from([(
            "app.ifc".into(),
            include_str!("../examples/studio.wodget").into(),
        )]),
    )
    .unwrap()
    .compile(&policy, true)
    .unwrap()
    .write_to(&dir)
    .unwrap();
    fs::write(dir.join("secret.txt"), "not a served asset").unwrap();
    fs::write(dir.join("app.ifc"), "not a served source file").unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || server::serve_listener(dir, listener).unwrap());
    let request = |text: String| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(text.as_bytes()).unwrap();
        let mut response = String::new();
        s.read_to_string(&mut response).unwrap();
        response
    };
    let get = request(format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"));
    assert!(get.starts_with("HTTP/1.1 200"));
    assert!(get.contains("connect-src 'none'"));
    assert!(get.contains("X-Content-Type-Options: nosniff"));
    for path in ["/ir.json", "/modules.json"] {
        let result = request(format!(
            "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"
        ));
        assert!(result.starts_with("HTTP/1.1 200"));
        assert!(result.contains("Content-Type: application/json"));
    }
    for path in [
        // A2, A4-A6: the flow graph and its drawings are not delivered.
        "/flow.json",
        "/flow.svg",
        "/flow-allowed.svg",
        "/enforcement.json",
        "/secret.txt",
        "/app.ifc",
        "/../Cargo.toml",
        "/%2e%2e/Cargo.toml",
    ] {
        assert!(
            request(format!(
                "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"
            ))
            .starts_with("HTTP/1.1 404")
        );
    }
    assert!(
        request(format!("POST / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"))
            .starts_with("HTTP/1.1 405")
    );
    assert!(
        request("GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n".into()).starts_with("HTTP/1.1 403")
    );
    assert!(
        request(format!(
            "GET / HTTP/1.1\r\nHost: localhost:{port}\r\nHost: localhost:{port}\r\n\r\n"
        ))
        .starts_with("HTTP/1.1 403")
    );
    let head = request(format!("HEAD / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"));
    assert!(head.starts_with("HTTP/1.1 200"));
    assert!(head.ends_with("\r\n\r\n"));
}

#[test]
fn crm_fixture_requires_same_origin_bounded_json_posts() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || server::serve_fixture_listener(dir, listener).unwrap());
    let request = |headers: &str, body: &str| {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(stream,"POST /demo-api/list_companies HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}\r\n{body}").unwrap();
        let mut response = String::new();
        if let Err(error) = stream.read_to_string(&mut response) {
            // Windows may reset or abort a rejected connection with unread request bytes.
            assert!(
                matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ),
                "unexpected read error kind: {:?}",
                error.kind()
            );
            assert!(
                response.contains("\r\n\r\n"),
                "reset before an HTTP response"
            );
        }
        response
    };
    let body = r#"{"search":"","sort":"name","offset":0,"icp":false}"#;
    let good = format!(
        "Origin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    assert!(request(&good, body).starts_with("HTTP/1.1 200"));
    assert!(
        request(
            &good.replace(
                &format!("http://127.0.0.1:{port}"),
                "https://foreign.example"
            ),
            body
        )
        .starts_with("HTTP/1.1 403")
    );
    assert!(
        request(&format!("{good}Transfer-Encoding: chunked\r\n"), body).starts_with("HTTP/1.1 403")
    );
    assert!(
        request(&format!("{good}Content-Length: {}\r\n", body.len()), body)
            .starts_with("HTTP/1.1 403")
    );
    assert!(request(&format!("Origin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 65537\r\n"),"").starts_with("HTTP/1.1 413"));
}

#[path = "support/navigation.rs"]
mod navigation_fixture;
#[test]
fn p2_patch_fixture_keeps_origin_body_and_method_admission() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        server::serve_fixture_listener(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            listener,
        )
        .unwrap()
    });
    let path = "/api/companies/00000000-0000-4000-8000-000000000001";
    let request = |method: &str, headers: &str, body: &str| {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}\r\n{body}"
        )
        .unwrap();
        let mut out = String::new();
        if let Err(e) = stream.read_to_string(&mut out) {
            assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset);
            assert!(out.contains("\r\n\r\n"));
        }
        out
    };
    let body = r#"{"name":"HTTP patch"}"#;
    let headers = format!(
        "Origin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    assert!(request("PATCH", &headers, body).starts_with("HTTP/1.1 200"));
    assert!(request("GET", "", "").contains("HTTP patch"));
    assert!(
        request(
            "PATCH",
            &headers.replace(
                &format!("http://127.0.0.1:{port}"),
                "https://foreign.example"
            ),
            body
        )
        .starts_with("HTTP/1.1 403")
    );
    assert!(
        request(
            "PATCH",
            &headers.replace("application/json", "text/plain"),
            body
        )
        .starts_with("HTTP/1.1 403")
    );
    assert!(
        request(
            "PATCH",
            &format!("{headers}Transfer-Encoding: chunked\r\n"),
            body
        )
        .starts_with("HTTP/1.1 403")
    );
    assert!(request("POST", &headers, body).starts_with("HTTP/1.1 405"));
    assert!(request("PATCH",&format!("Origin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 65537\r\n"),"").starts_with("HTTP/1.1 413"));
}
#[test]
fn admitted_deep_links_serve_the_document_without_opening_filesystem_fallbacks() {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("http-routes-{id}"));
    compile(navigation_fixture::SOURCE, &navigation_fixture::policy())
        .unwrap()
        .write_to(&dir)
        .unwrap();
    fs::write(dir.join("secret.txt"), "must not serve").unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = dir.clone();
    thread::spawn(move || server::serve_listener(served, listener).unwrap());
    let get = |path: &str| {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            socket,
            "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"
        )
        .unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        reply
    };
    for path in [
        "/items/company-01",
        "/items/a%2Fb%20%25%E2%98%83",
        "/search/all?q=test",
    ] {
        let reply = get(path);
        assert!(reply.starts_with("HTTP/1.1 200"), "{path}");
        assert!(reply.contains("<!doctype html>"));
        assert!(reply.contains("src=\"/app.js\""));
    }
    for path in [
        "/app.mjs",
        "/missing",
        "/secret.txt",
        "/items/%2e%2e",
        "/items/%ff",
        "/../Cargo.toml",
        "/demo-api/unknown",
    ] {
        assert!(get(path).starts_with("HTTP/1.1 404"), "{path}");
    }
    assert!(get("/app.js").contains("Content-Type: text/javascript"));
    fs::write(dir.join("app.mjs"), "export const synthetic = true;").unwrap();
    let module = get("/app.mjs");
    assert!(
        module.contains("Content-Type: text/javascript")
            && module.contains("export const synthetic")
    );
    fs::write(dir.join("unlisted.mjs"), "must not serve").unwrap();
    assert!(get("/unlisted.mjs").starts_with("HTTP/1.1 404"));
}
