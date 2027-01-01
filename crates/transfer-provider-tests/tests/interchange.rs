//! A1. Only the isolated local providers depend on the SDK and S3 service.
#[path = "support/application.rs"]
mod application;
#[path = "../../../tests/support/browser_driver.rs"]
mod browser_driver;
#[path = "support/review.rs"]
mod review;
#[path = "support/storage.rs"]
mod storage;
#[path = "support/tls.rs"]
mod tls;

use application::Application;
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use tls::{Host, Response};
use transfer_runtime::{LOADER, Path, digest};

const PATHS: [Path; 5] = [
    Path::WebSes,
    Path::WebStatic,
    Path::Shared,
    Path::Immediate,
    Path::Staged,
];
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Fault {
    #[default]
    None,
    DirectLost,
    PrepareLost,
    PutLost,
    ConfirmLost,
    Redirect,
    Cors,
    Conflict,
    Exists,
    Cancel,
    Reject,
    Partial,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Direct,
    S3,
    Alternate,
}
struct Record {
    step: &'static str,
    method: String,
    route: String,
    origin: String,
    fields: Vec<String>,
}

// One blank page, a binary marker and an exact xref table, generated in Rust.
fn pdf() -> Vec<u8> {
    let mut bytes = b"%PDF-1.4\n%\xff\xfe\xc0\x80\n".to_vec();
    let mut offsets = vec![];
    for object in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        "<< /Type /Page /Parent 2 0 R /Resources << >> /MediaBox [0 0 100 100] >>",
    ] {
        offsets.push(bytes.len());
        writeln!(bytes, "{} 0 obj\n{object}\nendobj", offsets.len()).unwrap();
    }
    let xref = bytes.len();
    writeln!(bytes, "xref\n0 4\n0000000000 65535 f ").unwrap();
    for i in offsets {
        writeln!(bytes, "{i:010} 00000 n ").unwrap();
    }
    writeln!(
        bytes,
        "trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
    )
    .unwrap();
    bytes
}

#[test]
#[ignore = "explicit local TLS and Chromium test. Build the transfer WASM helper first"]
fn same_wodget_app_three_providers() {
    let group = Group::launch();
    for path in PATHS {
        for hydrated in [false, true] {
            run(&group, path, hydrated, Fault::None);
        }
    }
}

macro_rules! failure_matrix {
    ($test:ident,$path:ident) => {
        #[test]
        #[ignore = "explicit isolated transport failure matrix"]
        fn $test() {
            failures(&Group::launch(), Path::$path, !Path::$path.web());
        }
    };
}
failure_matrix!(failures_static, WebStatic);
failure_matrix!(failures_ses, WebSes);
failure_matrix!(failures_vm, Shared);
failure_matrix!(failures_immediate, Immediate);
failure_matrix!(failures_staged, Staged);

#[test]
#[ignore = "explicit fresh-mount WASM transport failure matrix"]
fn failures_fresh_wasm() {
    let group = Group::launch();
    for path in [Path::Immediate, Path::Shared, Path::Staged] {
        failures(&group, path, false);
    }
}

fn failures(group: &Group, path: Path, hydrated: bool) {
    for fault in [
        Fault::DirectLost,
        Fault::PrepareLost,
        Fault::PutLost,
        Fault::ConfirmLost,
        Fault::Cancel,
        Fault::Reject,
        Fault::Partial,
        Fault::Redirect,
        Fault::Cors,
        Fault::Conflict,
        Fault::Exists,
    ] {
        run(group, path, hydrated, fault);
    }
}

// Each Rust test group owns a new process and a pair of temporary TLS
// certificates. Browser contexts, listeners and application data are per case.
struct Group {
    app: Host,
    storage: Host,
    profile: PathBuf,
    child: std::process::Child,
}
impl Group {
    fn launch() -> Self {
        let profile =
            std::env::temp_dir().join(format!("wodget-provider-group-{}", storage::nonce()));
        fs::create_dir(&profile).unwrap();
        let app = Host::bind();
        let storage = Host::bind();
        let browser = std::env::var_os("BROWSER_BIN")
            .map(PathBuf::from)
            .or_else(|| {
                [
                    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                    "/usr/bin/chromium",
                    "/usr/bin/google-chrome",
                ]
                .into_iter()
                .map(PathBuf::from)
                .find(|p| p.is_file())
            })
            .expect("set BROWSER_BIN");
        let child = Command::new(browser)
            .args([
                "--headless=new",
                "--no-first-run",
                "--lang=en-US",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-extensions",
                "--disable-component-update",
                "--disable-sync",
                "--disable-gpu",
                "--disable-breakpad",
                "--remote-debugging-port=0",
                "--no-proxy-server",
                "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!(
                "--ignore-certificate-errors-spki-list={},{}",
                app.pin, storage.pin
            ))
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self {
            app,
            storage,
            profile,
            child,
        }
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        // A stalled DevTools shutdown must not stall subsequent groups.
        // Close only the process and profile created by this group.
        let active = self.profile.join("DevToolsActivePort");
        let (done, closed) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = browser_driver::close_browser(&active);
            let _ = done.send(());
        });
        let driver_finished = closed.recv_timeout(Duration::from_secs(25)).is_ok();
        let start = Instant::now();
        while !matches!(self.child.try_wait(), Ok(Some(_))) {
            if start.elapsed() > Duration::from_secs(20) {
                let _ = self.child.kill();
                // Reap the terminated child without an unbounded wait.
                while start.elapsed() < Duration::from_secs(60) {
                    if matches!(self.child.try_wait(), Ok(Some(_))) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let cleaned = browser_driver::clean_transfer_profile(&self.profile);
        if !std::thread::panicking() {
            cleaned.expect("remove disposable test browser profile");
            assert!(
                self.child.try_wait().is_ok_and(|status| status.is_some()),
                "browser still running"
            );
            assert!(driver_finished, "debugger shutdown timeout");
        }
    }
}

fn run(group: &Group, path: Path, hydrated: bool, fault: Fault) {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = here.parent().unwrap().parent().unwrap();
    static HELPER: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let wasm = HELPER.get_or_init(|| {
        fs::read(root.join(
            "crates/transfer-runtime/target/wasm32-unknown-unknown/release/transfer_runtime.wasm",
        ))
        .unwrap()
    });
    let fixture = pdf();
    let mut prior = None;
    for mode in [Mode::Direct, Mode::S3, Mode::Alternate] {
        if fault != Fault::None
            && mode
                != if fault == Fault::DirectLost {
                    Mode::Direct
                } else {
                    Mode::Alternate
                }
        {
            continue;
        }
        let mut app = group.app.fresh();
        let mut storage = group.storage.fresh();
        let module = digest(wasm);
        let (p, image, report) = review::compile(path, mode, &app.origin, &storage.origin, module);
        let (shell, csp) = p.assets(&image).unwrap();
        let ssr = p.ssr(&image).unwrap();
        assert_eq!(ssr, "<p>No file selected\nChoose a file</p>");
        let page = include_str!("support/app.html")
            .replace("CSP_POLICY", &csp)
            .replace(
                "SES_SCRIPT",
                if path == Path::WebSes {
                    include_str!("../../transfer-runtime/tests/common/ses.html")
                } else {
                    ""
                },
            )
            .replace("SSR_CONTENT", if hydrated { &ssr } else { "" });
        let pins = json!({"hydrated":hydrated,"fault":format!("{fault:?}"),"size":fixture.len(),"pins":{"path":p.path,"module":module,"image":p.image,"shell":p.shell,
            "plan":p.plan,"ir":p.ir,"program":p.program,"csp":p.csp,"epoch":1,"instance":1,"generation":1,
            "session":1,"revision":1,"namespace":1}});
        let assets = BTreeMap::from([
            ("/", ("text/html; charset=utf-8", page.into_bytes())),
            (
                "/check.mjs",
                (
                    "text/javascript",
                    include_bytes!("support/check.mjs").to_vec(),
                ),
            ),
            (
                "/bootstrap.mjs",
                ("text/javascript", LOADER.as_bytes().to_vec()),
            ),
            ("/shell.mjs", ("text/javascript", shell.as_bytes().to_vec())),
            (
                "/projection.mjs",
                (
                    "text/javascript",
                    include_bytes!("../../transfer-runtime/tests/common/projection.mjs").to_vec(),
                ),
            ),
            (
                "/ses.js",
                (
                    "text/javascript",
                    include_bytes!("../../../vendor/ses-2.3.0.umd.min.js").to_vec(),
                ),
            ),
            ("/image", ("application/octet-stream", image)),
            ("/helper", ("application/wasm", wasm.clone())),
            (
                "/pins",
                ("application/json", serde_json::to_vec(&pins).unwrap()),
            ),
        ]);
        let mut api = Application::new(&app, &storage, mode, fixture.clone());
        api.fault = fault;
        let fixture_service = Arc::new(api);
        let service = fixture_service.clone();
        storage.serve(move |r| service.storage(r));
        let service = fixture_service.clone();
        let session = app.cookie.clone();
        let served = std::sync::Mutex::new(std::collections::BTreeSet::new());
        app.serve(move |r| {
            if r.method == "GET" {
                if let Some((mime, body)) = assets.get(r.target.as_str()) {
                    if !served.lock().unwrap().insert(r.target.clone()) {
                        return service.api(r);
                    }
                    // Both origins share the loopback hostname. Make the
                    // session eligible for /staging/ so omission is observable.
                    let cookie = if r.target == "/" {
                        format!(
                            "Set-Cookie: {session}; Secure; HttpOnly; SameSite=Strict; Path=/\r\n"
                        )
                    } else {
                        String::new()
                    };
                    return Response(200, mime, cookie, body.clone());
                }
                if fault == Fault::Cancel && r.target == "/aborted" && service.stored() {
                    service.release_cancelled();
                    return Response::status(204);
                }
                if fault == Fault::Cancel && r.target == "/stored" {
                    return Response::status(if service.stored() { 204 } else { 202 });
                }
                if r.target == "/favicon.ico" {
                    return Response::status(404);
                }
            }
            service.api(r)
        });
        let dir = root
            .join("test-output")
            .join(format!("interchange-{}", storage::nonce()));
        fs::create_dir_all(dir.parent().unwrap()).unwrap();
        fs::create_dir(&dir).unwrap();
        let result = browser_driver::collect_upload(&group.profile, &dir, app.port, &fixture);
        assert!(!dir.join("network.json").exists() && !dir.join("effects.json").exists());
        app.check_requests();
        storage.check_requests();
        let dom =
            result.unwrap_or_else(|e| panic!("local browser {path:?} {mode:?} {fault:?}: {e}"));
        let phase = dom
            .split("<pre>")
            .nth(1)
            .unwrap_or("")
            .split("</pre>")
            .next()
            .unwrap();
        assert!(
            dom.contains("data-test-result=\"pass\""),
            "{path:?} {hydrated} {mode:?} {fault:?} failed at {phase}"
        );
        if fault != Fault::None {
            fixture_service.finish_fault();
            println!("{path:?} hydrated={hydrated} {fault:?} matched request and settlement trace");
            continue;
        }
        let display = dom
            .split("<section>")
            .nth(1)
            .unwrap()
            .split("</section>")
            .next()
            .unwrap()
            .to_owned();
        assert!(display.contains(application::PUBLIC));
        if let Some(previous) = prior.replace(display.clone()) {
            assert!(previous == display)
        }
        for private in [
            "X-Amz-",
            "proof=",
            "obj-",
            "/staging/",
            "private-",
            "%PDF",
            "JVBERi",
        ] {
            assert!(!dom.contains(private));
        }
        fixture_service.finish(&report);
        println!(
            "{path:?} hydrated={hydrated} {mode:?} confirmed {} bytes as {} with matching disclosure report",
            fixture.len(),
            application::PUBLIC
        );
    }
}
