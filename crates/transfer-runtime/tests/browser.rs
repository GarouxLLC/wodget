#[path = "../../../tests/support/browser_driver.rs"]
mod browser_driver;
mod common;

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
    run(ses);
    for group in static_policy.chunks(2) {
        run(group);
    }
}
fn run(paths: &[Path]) {
    let ses = paths == [Path::WebSes];
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = here.join("../../test-output").join(format!(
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
        for (case, src) in [
            ("upload", UPLOAD.to_string()),
            ("local", LOCAL.into()),
            ("hooks", LOCAL.into()),
            ("alias", aliases()),
            ("large", oversize()),
        ] {
            if case == "large" && path != Path::Immediate {
                continue;
            }
            let i = pins.len();
            let (p, image) = package(path, module, &src);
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
                    "CSP_POLICY",
                    csp(if ses { Path::WebSes } else { Path::WebStatic }),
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
        ("text/javascript", SHELL.as_bytes().to_vec()),
    );
    files.insert(
        "/ses.js".to_string(),
        (
            "text/javascript",
            include_bytes!("../../../vendor/ses-2.3.0.umd.min.js").to_vec(),
        ),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for incoming in listener.incoming().take(160) {
            let Ok(mut s) = incoming else { break };
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(&s);
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let key = line.split_whitespace().nth(1).unwrap_or("");
            for l in reader.lines().take(80) {
                if l.unwrap_or_default().is_empty() {
                    break;
                }
            }
            if let Some((mime, body)) = files.get(key) {
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(body);
            } else {
                let _ = write!(
                    s,
                    "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                );
            }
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
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(fs::File::create(root.join("stderr.log")).unwrap())
        .spawn()
        .unwrap();
    let result = browser_driver::collect(&root, false, &url, false, (960, 720));
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(8) {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let dom = result.unwrap();
    fs::write(root.join("result.html"), &dom).unwrap();
    assert!(dom.contains("data-test-result=\"pass\""), "{dom}");
}
