#[path = "../examples/provider-neutral/driver.rs"]
mod driver;
#[path = "../examples/provider-neutral/fixture.rs"]
mod fixture;
#[path = "../examples/provider-neutral/service.rs"]
mod service;

use wodget::{
    modules,
    providers::neutral::{
        abi::{Delivery, Trust},
        admission::{self, Inputs},
    },
    web::profile::Profile,
};

#[test]
fn portable_notes_contract_admits_all_four_modes() {
    for delivery in [Delivery::Runtime, Delivery::Bundled] {
        for trust in [Trust::TrustedHost, Trust::ConfinedAdapter] {
            let fixture = fixture::Fixture::new("http://127.0.0.1:19876", delivery, trust);
            let linked = modules::link("app.wodget", &fixture.files()).unwrap();
            let inputs = Inputs::validate(fixture.package).unwrap();
            admission::check(
                &linked.program,
                &fixture.policy,
                Profile::Uix1,
                &inputs,
                &fixture.approval,
            )
            .unwrap();
            assert_eq!(fixture.delivery, delivery);
            assert_eq!(fixture.trust, trust);
        }
    }
}

#[test]
fn portable_notes_public_cli_builds_all_four_modes() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!(
            "pn-example-cli-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    for delivery in [Delivery::Runtime, Delivery::Bundled] {
        for trust in [Trust::TrustedHost, Trust::ConfinedAdapter] {
            let fixture = fixture::Fixture::new("http://127.0.0.1:19876", delivery, trust);
            let work = root.join(format!("{delivery:?}-{trust:?}"));
            let mut artifacts = driver::compile(
                std::path::Path::new(env!("CARGO_BIN_EXE_wodget")),
                &work,
                &fixture,
            )
            .unwrap();
            assert!(artifacts.files.contains_key("app.mjs"));
            assert!(artifacts.files.contains_key("modules.json"));
            assert!(!artifacts.files.contains_key("index.html"));
            let sources = artifacts
                .files
                .keys()
                .filter(|path| path.starts_with("providers/"))
                .count();
            assert_eq!(sources, usize::from(delivery == Delivery::Bundled));
            assert!(!artifacts.files["app.mjs"].contains("InterfaceSessionHost"));
            driver::install_host(&mut artifacts, &fixture, "http://127.0.0.1:19876", true);
            artifacts.write_to(&work.join("site")).unwrap();
            assert!(
                artifacts.files["app.js"]
                    .contains(fixture.environment["approval_digest"].as_str().unwrap())
            );
        }
    }
}

#[test]
fn malformed_example_requests_do_not_retire_service_workers() {
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        time::Duration,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let service = service::Service::start(listener).unwrap();
    for _ in 0..8 {
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .write_all(b"GET /notes?prefix= HTTP/1.1\r\nInvalid: \xff\r\n\r\n")
            .unwrap();
        let mut response = Vec::new();
        let _ = stream.read_to_end(&mut response);
        assert!(response.is_empty());
    }
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .write_all(b"GET /notes?prefix= HTTP/1.1\r\nHost: local\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(response.contains("independent provider"));
    assert_eq!(
        service.requests(),
        vec![("GET".into(), "/notes?prefix=".into())]
    );
}

#[test]
fn example_service_waits_for_delayed_headers_and_body() {
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        time::Duration,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let _service = service::Service::start(listener).unwrap();
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    std::thread::sleep(Duration::from_millis(80));
    let body = r#"{"body":"delayed input"}"#;
    write!(
        stream,
        "POST /notes HTTP/1.1\r\nHost: local\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(80));
    stream.write_all(body.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("delayed input"));
}
