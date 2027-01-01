#[path = "../../../tests/support/browser_driver.rs"]
mod browser_driver;
mod common;
#[path = "common/https.rs"]
mod https;

#[test]
#[ignore = "explicit local Chromium upload suite"]
fn binary_transport() {
    for delegated in [false, true] {
        let server = https::Fixture::new(delegated);
        exercise(&[Path::WebStatic], true, Some(&server));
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
    run(ses, false);
    for group in static_policy.chunks(2) {
        run(group, false);
    }
}
#[test]
#[ignore = "explicit Chromium native picker suite"]
fn native_selection() {
    // Each path must receive its own streamed document before adoption.
    for path in ALL {
        run(&[path], true);
    }
}
fn run(paths: &[Path], native: bool) {
    exercise(paths, native, None);
}
fn exercise(paths: &[Path], native: bool, server: Option<&https::Fixture>) {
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
    let bytes =
        fs::read(here.join("target/wasm32-unknown-unknown/release/transfer_runtime.wasm")).unwrap();
    let module = digest(&bytes);
    let mut files = BTreeMap::new();
    let mut pins = vec![];
    for &path in paths {
        let cases = if server.is_some() {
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
        if server.is_none() && native && path == Path::WebStatic {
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
            let (source, policy, plan, approval) = if server.is_none() && native && case != "single"
            {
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
                let (p, image) = d
                    .reviewed_transport(&source, policy, &plan, &approval)
                    .unwrap();
                let (js, csp) = p.assets(&image).unwrap();
                policy_csp = Some(csp);
                shell = js;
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
    std::thread::spawn(move || {
        for incoming in listener.incoming().take(160) {
            let Ok(mut s) = incoming else { break };
            let files = files.clone();
            let ready = ready.clone();
            let wait = wait.clone();
            std::thread::spawn(move || {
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
            });
        }
    });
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
    let mut child = Command::new(browser)
        .args([
            "--headless=new",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
        ])
        .arg(format!(
            "--user-data-dir={}",
            root.join("profile").display()
        ))
        .args(server.map(|s| format!("--ignore-certificate-errors-spki-list={}", s.pin)))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(fs::File::create(root.join("stderr.log")).unwrap())
        .spawn()
        .unwrap();
    let result = if native {
        browser_driver::collect_picker(&root, &url)
    } else {
        browser_driver::collect(&root, false, &url, false, (960, 720))
    };
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(8) {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let dom = result.unwrap_or_else(|e| panic!("{paths:?} at {}: {e}", root.display()));
    fs::write(root.join("result.html"), &dom).unwrap();
    if native && server.is_none() {
        println!(
            "Helper {} bytes, shell {}, loader {}, CSS {}. {}",
            fs::metadata(here.join("target/wasm32-unknown-unknown/release/transfer_runtime.wasm"))
                .unwrap()
                .len(),
            SHELL.len(),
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
            let path = request["url"].as_str().unwrap().strip_prefix(&url).unwrap();
            assert_eq!(request["method"], "GET");
            assert!(
                matches!(
                    path,
                    "" | "picker.css"
                        | "stream.js"
                        | "stream-complete"
                        | "test.mjs"
                        | "selection.mjs"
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
    assert!(dom.contains("data-test-result=\"pass\""), "{dom}");
}
