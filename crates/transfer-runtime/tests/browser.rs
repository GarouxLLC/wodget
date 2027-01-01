#[path = "../../../tests/support/browser_driver.rs"]
mod browser_driver;
mod common;
#[path = "common/https.rs"]
mod https;

#[test]
#[ignore = "explicit local Chromium upload suite"]
fn binary_transport() {
    let servers = [https::Fixture::new(false), https::Fixture::new(true)];
    let browser = Browser::start(&[&servers[0].pin, &servers[1].pin]);
    for server in servers {
        exercise(&browser, &[Path::WebStatic], true, Some(&server), None);
        server.check();
    }
}

use common::*;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime},
};
use transfer_runtime::*;

#[test]
#[ignore = "explicit Chromium suite. Build transfer-runtime.wasm first"]
fn browser_handshake() {
    // Separate the SES policy and stay within the driver's per-page input cap.
    let (ses, static_policy) = ALL.split_at(1);
    let browser = Browser::start(&[]);
    exercise(&browser, ses, false, None, None);
    for group in static_policy.chunks(2) {
        exercise(&browser, group, false, None, None);
    }
}
#[test]
#[ignore = "explicit Chromium native picker suite"]
fn native_selection() {
    // Each path must receive its own streamed document before adoption.
    let browser = Browser::start(&[]);
    for path in ALL {
        exercise(&browser, &[path], true, None, None);
    }
}
macro_rules! local_matrix {
    ($test:ident,$path:ident) => {
        #[test]
        #[ignore = "explicit Chromium local read and download matrix"]
        fn $test() {
            let path = Path::$path;
            let servers = [https::Fixture::new(false), https::Fixture::new(false)];
            let browser = Browser::start(&[&servers[0].pin, &servers[1].pin]);
            for (hydrated, service) in [false, true].into_iter().zip(servers) {
                exercise(
                    &browser,
                    &[path],
                    hydrated,
                    Some(&service),
                    Some("combined"),
                );
                service.check_text();
                for case in ["read", "save", "text"] {
                    exercise(&browser, &[path], hydrated, None, Some(case));
                }
            }
        }
    };
}
local_matrix!(local_text_ses, WebSes);
local_matrix!(local_text_static, WebStatic);
local_matrix!(local_text_shared, Shared);
local_matrix!(local_text_immediate, Immediate);
local_matrix!(local_text_staged, Staged);

struct Browser {
    profile: PathBuf,
    child: std::process::Child,
}
impl Browser {
    fn start(pins: &[&str]) -> Self {
        let profile = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("test-output")
            .join(format!(
                "transfer-profile-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir_all(profile.parent().unwrap()).unwrap();
        fs::create_dir(&profile).unwrap();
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
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-extensions",
                "--disable-component-update",
                "--disable-sync",
                "--disable-gpu",
                "--disable-breakpad",
                "--remote-debugging-port=0",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .args(
                (!pins.is_empty())
                    .then(|| format!("--ignore-certificate-errors-spki-list={}", pins.join(","))),
            )
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self { profile, child }
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        let _ = browser_driver::close_browser(&self.profile.join("DevToolsActivePort"));
        let start = Instant::now();
        let mut killed = false;
        while !matches!(self.child.try_wait(), Ok(Some(_)))
            && start.elapsed() < Duration::from_secs(60)
        {
            if !killed && start.elapsed() > Duration::from_secs(20) {
                let _ = self.child.kill();
                killed = true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let cleaned = browser_driver::clean_transfer_profile(&self.profile);
        if !std::thread::panicking() {
            assert!(
                matches!(self.child.try_wait(), Ok(Some(_))),
                "transfer browser did not exit"
            );
            cleaned.expect("remove isolated browser profile");
        }
    }
}

fn exercise(
    browser: &Browser,
    paths: &[Path],
    native: bool,
    server: Option<&https::Fixture>,
    local_case: Option<&'static str>,
) {
    let local = local_case.is_some();
    let mut policy_csp = None;
    let mut shell = SHELL;
    let ses = paths == [Path::WebSes];
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // Chromium on Windows may select a path with parent components and
    // then reject that same file when its network process opens the body.
    let root = here
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("test-output")
        .join(format!(
            "handshake-{}",
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    if local {
        fs::create_dir(root.join("downloads")).unwrap();
    }
    let bytes =
        fs::read(here.join("target/wasm32-unknown-unknown/release/transfer_runtime.wasm")).unwrap();
    let module = digest(&bytes);
    let mut files = BTreeMap::new();
    let mut pins = vec![];
    for &path in paths {
        let cases = if local {
            vec![match local_case {
                Some("combined") => (
                    "combined",
                    include_str!("../../../fixtures/language/transfers/combined.wodget").into(),
                ),
                Some("read") => (
                    "read",
                    include_str!("../../../fixtures/language/transfers/read.wodget").into(),
                ),
                Some("save") => (
                    "save",
                    include_str!("../../../fixtures/language/transfers/save.wodget").into(),
                ),
                _ => ("text", LOCAL.into()),
            }]
        } else if server.is_some() {
            vec![("network", UPLOAD.to_owned())]
        } else if native {
            vec![
                (
                    "rows",
                    include_str!("../../../docs/t2-selection.wodget.txt").to_owned(),
                ),
                ("single", UPLOAD.into()),
                (
                    "fallback",
                    include_str!("../../../docs/t2-selection.wodget.txt").to_owned(),
                ),
            ]
        } else {
            vec![
                ("upload", UPLOAD.to_string()),
                ("local", LOCAL.into()),
                ("hooks", LOCAL.into()),
                ("alias", aliases()),
                ("large", oversize()),
            ]
        };
        let mut cases = cases;
        if !local && server.is_none() && native && path == Path::WebStatic {
            let source = include_str!("../../../docs/t2-selection.wodget.txt");
            cases.push((
                "clear",
                source.replace(
                    "Cancelled=>{ set message=",
                    "Cancelled=>{ set rows=[]; set message=",
                ),
            ));
            cases.push((
                "disabled",
                source.replace(" activate:click", r#" disabled="true" activate:click"#),
            ));
            cases.push((
                "disabled-remove",
                source.replace(" on:click={remove", r#" disabled="true" on:click={remove"#),
            ));
        }
        for (case, src) in cases {
            if case == "large" && path != Path::Immediate {
                continue;
            }
            let i = pins.len();
            let (source, policy, plan, approval) = if matches!(case, "read" | "save" | "combined") {
                let (policy, plan) = if case == "combined" {
                    (
                        include_str!("../../../fixtures/language/transfers/combined.policy.json"),
                        include_str!("../../../fixtures/language/transfers/combined.plan.json"),
                    )
                } else if case == "read" {
                    (
                        include_str!("../../../fixtures/language/transfers/read.policy.json"),
                        include_str!("../../../fixtures/language/transfers/read.plan.json"),
                    )
                } else {
                    (
                        include_str!("../../../fixtures/language/transfers/save.policy.json"),
                        include_str!("../../../fixtures/language/transfers/save.plan.json"),
                    )
                };
                let p = wodget::parser::parse(&src).unwrap();
                let approval = serde_json::to_string(
                    &wodget::language::transfer::requirements(&p, policy, plan).unwrap(),
                )
                .unwrap();
                (p, policy, plan.to_owned(), approval)
            } else if !local && server.is_none() && native && case != "single" {
                let p = wodget::parser::parse(&src).unwrap();
                let policy = include_str!("../../../docs/t2-selection.policy.json");
                let plan = include_str!("../../../docs/t2-selection.plan.json");
                let approval = include_str!("../../../docs/t2-selection.fixture.json");
                (p, policy, plan.to_string(), approval.to_owned())
            } else {
                fixture(&src)
            };
            let d = Deployment {
                actor: 0,
                path,
                slots: vec!["main".into()],
                module,
            };
            let (p, image) = if let Some(server) = server {
                let plan = server.plan(plan);
                let approval = serde_json::to_string(
                    &wodget::language::transfer::requirements(&source, policy, &plan).unwrap(),
                )
                .unwrap();
                let (p, image) = if local {
                    d.reviewed_combined(&source, policy, &plan, &approval)
                } else {
                    d.reviewed_transport(&source, policy, &plan, &approval)
                }
                .unwrap();
                let (js, csp) = p.assets(&image).unwrap();
                policy_csp = Some(csp);
                shell = js;
                (p, image)
            } else if local {
                let (p, image) = d.reviewed_local(&source, policy, &plan, &approval).unwrap();
                let (js, csp) = p.assets(&image).unwrap();
                assert!(!js.contains("await fetch("));
                shell = js;
                policy_csp = Some(csp);
                (p, image)
            } else if case == "single" {
                package(path, module, &src)
            } else if native {
                d.reviewed_image(&source, policy, &plan, &approval).unwrap()
            } else {
                d.reviewed_simulation(&source, policy, &plan, &approval)
                    .unwrap()
            };
            let ssr = p.ssr(&image).unwrap();
            pins.push(serde_json::json!({"case":case,"ssr":ssr,"pins":{"path":path,"module":module,"image":p.image,"shell":p.shell,"plan":p.plan,"ir":p.ir,"program":p.program,"csp":p.csp,
            "epoch":i+1,"instance":1,"generation":1,"session":1,"revision":1,"namespace":i+1}}));
            files.insert(format!("/image{i}"), ("application/octet-stream", image));
        }
    }
    files.insert(
        "/bootstrap.mjs".into(),
        ("text/javascript", LOADER.as_bytes().to_vec()),
    );
    files.insert(
        "/stale.mjs".into(),
        (
            "text/javascript",
            include_bytes!("common/stale.mjs").to_vec(),
        ),
    );
    files.insert(
        "/picker.css".into(),
        ("text/css", PICKER_CSS.as_bytes().to_vec()),
    );
    files.insert(
        "/selection.mjs".into(),
        (
            "text/javascript",
            include_bytes!("common/selection.mjs").to_vec(),
        ),
    );
    files.insert(
        "/upload.mjs".into(),
        (
            "text/javascript",
            include_bytes!("common/upload.mjs").to_vec(),
        ),
    );
    files.insert(
        "/pins".to_string(),
        ("application/json", serde_json::to_vec(&pins).unwrap()),
    );
    files.insert("/helper".to_string(), ("application/wasm", bytes));
    files.insert(
        "/".to_string(),
        (
            "text/html",
            include_str!("common/browser.html")
                .replace(
                    "STREAM_SCRIPT",
                    if native {
                        include_str!("common/stream.html")
                    } else {
                        ""
                    },
                )
                .replace(
                    "SSR_CONTENT",
                    if native {
                        pins[0]["ssr"].as_str().unwrap()
                    } else {
                        ""
                    },
                )
                .replace(
                    "CSP_POLICY",
                    policy_csp
                        .as_deref()
                        .unwrap_or_else(|| csp(if ses { Path::WebSes } else { Path::WebStatic })),
                )
                .replace(
                    "SES_SCRIPT",
                    if ses {
                        include_str!("common/ses.html")
                    } else {
                        ""
                    },
                )
                .into_bytes(),
        ),
    );
    files.insert(
        "/local.mjs".into(),
        (
            "text/javascript",
            include_bytes!("common/local.mjs").to_vec(),
        ),
    );
    files.insert(
        "/projection.mjs".to_string(),
        (
            "text/javascript",
            include_bytes!("common/projection.mjs").to_vec(),
        ),
    );
    files.insert(
        "/test.mjs".to_string(),
        (
            "text/javascript",
            include_bytes!("common/browser.mjs").to_vec(),
        ),
    );
    files.insert(
        "/shell.mjs".to_string(),
        ("text/javascript", shell.as_bytes().to_vec()),
    );
    files.insert(
        "/ses.js".to_string(),
        (
            "text/javascript",
            include_bytes!("../../../vendor/ses-2.3.0.umd.min.js").to_vec(),
        ),
    );
    files.insert(
        "/stream.js".into(),
        (
            "text/javascript",
            include_bytes!("common/stream.js").to_vec(),
        ),
    );
    files.insert("/stream-complete".into(), ("text/plain", b"ok".to_vec()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let files = std::sync::Arc::new(files);
    let (ready, wait) = std::sync::mpsc::sync_channel(1);
    let wait = std::sync::Mutex::new(wait);
    let wait = std::sync::Arc::new(wait);
    let endpoint = listener.local_addr().unwrap();
    let (stop, shutdown) = std::sync::mpsc::channel();
    let server_thread = std::thread::spawn(move || {
        let mut handlers = Vec::new();
        for incoming in listener.incoming().take(160) {
            if shutdown.try_recv().is_ok() {
                break;
            }
            let Ok(mut s) = incoming else { break };
            let files = files.clone();
            let ready = ready.clone();
            let wait = wait.clone();
            handlers.push(std::thread::spawn(move || {
                let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut reader = BufReader::new(&s);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                let key = line.split_whitespace().nth(1).unwrap_or("");
                for l in reader.lines().take(80) {
                    if l.unwrap_or_default().is_empty() {
                        break;
                    }
                }
                if key == "/stream-complete" {
                    let _ = ready.try_send(());
                }
                if let Some((mime, body)) = files.get(key) {
                    let _ = write!(
                        s,
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    );
                    if native && key == "/" {
                        // Hold the HTML stream open until CDP has delivered
                        // both trusted inputs against the unadopted document.
                        let end = body.windows(5).position(|w| w == b"<pre>").unwrap();
                        let _ = s.write_all(&body[..end]);
                        let _ = s.flush();
                        if wait
                            .lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(20))
                            .is_ok()
                        {
                            let _ = s.write_all(&body[end..]);
                        }
                    } else {
                        let _ = s.write_all(body);
                    }
                } else {
                    let _ = write!(
                        s,
                        "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                    );
                }
            }));
        }
        for handler in handlers {
            handler.join().unwrap();
        }
    });
    let result = browser_driver::collect_picker(&browser.profile, &root, &url, native || local);
    stop.send(()).expect("fixture connection budget");
    std::net::TcpStream::connect_timeout(&endpoint, Duration::from_secs(2)).expect("wake fixture");
    let end = Instant::now() + Duration::from_secs(25);
    while !server_thread.is_finished() {
        assert!(Instant::now() < end, "fixture shutdown timed out");
        std::thread::sleep(Duration::from_millis(50));
    }
    server_thread.join().unwrap();
    let dom = result.unwrap_or_else(|e| panic!("{paths:?} at {}: {e}", root.display()));
    if server.is_some() {
        let network = fs::read_to_string(root.join("network.json")).unwrap();
        assert!(
            !network.contains("opaque")
                && !network.contains("document-17")
                && !root.join("effects.json").exists()
        );
    }
    if (native || local) && server.is_none() {
        println!(
            "Helper {} bytes, shell {}, loader {}, CSS {}. {}",
            fs::metadata(here.join("target/wasm32-unknown-unknown/release/transfer_runtime.wasm"))
                .unwrap()
                .len(),
            shell.len(),
            LOADER.len(),
            PICKER_CSS.len(),
            dom.split("<pre>")
                .nth(1)
                .unwrap_or("")
                .split("</pre>")
                .next()
                .unwrap_or("")
        );
        let network = fs::read_to_string(root.join("network.json")).unwrap();
        let requests: Vec<serde_json::Value> = serde_json::from_str(&network).unwrap();
        assert!(!requests.is_empty());
        for request in requests {
            let path = request["asset"].as_str().expect("unapproved route");
            assert_eq!(request["method"], "GET");
            assert!(
                matches!(
                    path,
                    "" | "picker.css"
                        | "stream.js"
                        | "stream-complete"
                        | "test.mjs"
                        | "projection.mjs"
                        | "selection.mjs"
                        | "local.mjs"
                        | "bootstrap.mjs"
                        | "ses.js"
                        | "pins"
                        | "helper"
                        | "shell.mjs"
                        | "favicon.ico"
                ) || path
                    .strip_prefix("image")
                    .is_some_and(|s| s.parse::<usize>().is_ok()),
                "unexpected request"
            );
        }
    }
    if server.is_some() {
        let phase = dom
            .split("data-transfer-phase=\"")
            .nth(1)
            .and_then(|s| s.split('"').next()?.parse::<u8>().ok());
        assert!(
            dom.contains("data-test-result=\"pass\""),
            "transfer browser failed: {paths:?} {local_case:?} phase {phase:?}"
        );
    } else {
        assert!(dom.contains("data-test-result=\"pass\""), "{dom}");
    }
    if local {
        let downloads = root.join("downloads");
        if local_case == Some("read") {
            assert_eq!(fs::read_dir(downloads).unwrap().count(), 0);
            return;
        }
        let expected = if local_case == Some("save") {
            "Local note"
        } else {
            "first\r\nsecond 🌊\n"
        };
        assert_eq!(
            fs::read(downloads.join("note.txt")).unwrap(),
            expected.as_bytes()
        );
        assert_eq!(fs::read_dir(downloads).unwrap().count(), 1);
    }
}
