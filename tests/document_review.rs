//! Real Chromium review journey. Inspect the resulting screenshots for PDF content.
#[path = "support/browser_driver.rs"]
mod browser_driver;
#[path = "../examples/document-review/fixture.rs"]
mod fixture;

use std::{
    fs,
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn review_compiles_without_a_pdf_adapter_in_the_runtime() {
    let app = fixture::app();
    assert!(!app.files["index.html"].contains("<iframe"));
    assert!(app.files["index.html"].contains("object-src 'none'"));
    assert!(!app.files["app.js"].contains("/preview.pdf"));
    assert!(app.files["app.js"].contains("observe_r2"));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn embedded_review_and_recovery() {
    // Page captures run sequentially to avoid competing for browser focus.
    journey("end");
    journey("recovery");
}

fn finish_browser(mut child: std::process::Child, root: &std::path::Path) {
    // BrowserCleanup has requested Browser.close. On Windows a launcher may
    // still be pending termination after its last handle disappears. Keep
    // shutdown and profile removal out of the evidence collection path.
    let pid = child.id();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let wait = || std::thread::sleep(std::time::Duration::from_millis(100));
        for attempt in 0..120 {
            match child.try_wait() {
                Ok(Some(_)) => {
                    let _ = send.send(Ok(()));
                    return;
                }
                Ok(None) => {}
                Err(error) => {
                    let _ = send.send(Err(error));
                    return;
                }
            }
            if attempt == 49 {
                let _ = child.kill();
            }
            wait();
        }
    });
    match receive.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(())) => {
            let profile = root.join("profile");
            if profile.exists() {
                let path = profile.canonicalize().unwrap();
                assert_eq!(path.parent(), Some(root.canonicalize().unwrap().as_path()));
                if let Err(error) = fs::remove_dir_all(path) {
                    eprintln!(
                        "warning: profile cleanup failed at {} ({error})",
                        profile.display()
                    );
                }
            }
        }
        Ok(Err(error)) => panic!("browser PID {pid} status failed: {error}"),
        Err(_) => {
            let message = format!(
                "Browser PID {pid} exit unconfirmed. Retained profile under {}",
                root.display()
            );
            fs::write(root.join("cleanup-error.txt"), &message).unwrap();
            if cfg!(windows) {
                eprintln!("warning: {message}");
            } else {
                panic!("{message}");
            }
        }
    }
}

fn journey(mode: &str) {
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
        .expect("Set BROWSER_BIN to a Chromium browser");
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("document-review-{mode}-{id}"));
    fs::create_dir_all(&root).unwrap();
    let script = include_str!("support/document_review.mjs").replace("__MODE__", mode);
    let url = fixture::start(Some(&script)).unwrap();
    let child = Command::new(browser)
        .args([
            "--headless=new",
            "--window-size=1440,1000",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-component-update",
            "--disable-sync",
            "--remote-debugging-port=0",
        ])
        .arg(format!(
            "--user-data-dir={}",
            root.join("profile").display()
        ))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::from(
            fs::File::create(root.join("browser.stderr.log")).unwrap(),
        ))
        .spawn()
        .unwrap();
    println!("Browser evidence at {}", root.display());
    let result = browser_driver::collect_with_network(&root, true, &url, false, (1440, 1000), true);
    match &result {
        Ok(dom) => fs::write(root.join("result.html"), dom).unwrap(),
        Err(error) => fs::write(root.join("driver-error.txt"), error.to_string()).unwrap(),
    }
    finish_browser(child, &root);
    let dom = result.unwrap();
    assert!(
        dom.contains("data-test-result=\"pass\""),
        "{}",
        &dom[dom.floor_char_boundary(dom.len().saturating_sub(900))..]
    );
    // This tiny fixture always sends a complete 200 response. D2 range
    // delivery must count committed navigations independently of requests.
    let network: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(root.join("network.json")).unwrap()).unwrap();
    let effects: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(root.join("effects.json")).unwrap()).unwrap();
    assert!(
        !effects
            .iter()
            .any(|event| event["event"] == "Page.windowOpen")
    );
    let documents = "/v1/documents/marsh/revisions/";
    let previews: Vec<_> = network
        .iter()
        .filter(|request| {
            request["url"]
                .as_str()
                .is_some_and(|url| url.contains(documents))
        })
        .collect();
    let commits: Vec<_> = effects
        .iter()
        .filter(|event| {
            event["event"] == "Page.frameNavigated"
                && event["url"]
                    .as_str()
                    .is_some_and(|url| url.contains(documents))
        })
        .collect();
    assert_eq!(
        previews.len(),
        commits.len(),
        "one committed child frame per preview"
    );
    for (request, frame) in previews.iter().zip(commits) {
        assert!(frame["parent"].is_string());
        assert_eq!(frame["url"], request["url"]);
        assert!(
            effects
                .iter()
                .any(|event| event["event"] == "Network.responseReceived"
                    && event["request"] == request["request"]
                    && event["status"] == 200
                    && event["url"] == request["url"]
                    && event["type"] == "Document")
        );
    }
    let requests: Vec<_> = previews
        .iter()
        .filter_map(|event| {
            event["url"]
                .as_str()?
                .split_once(documents)
                .map(|(_, path)| path)
        })
        .collect();
    if mode == "end" {
        assert_eq!(requests, ["R2/preview.pdf"]);
    } else {
        assert_eq!(
            requests,
            [
                "R2/preview.pdf",
                "R1/preview.pdf",
                "R1/preview.pdf",
                "R2/preview.pdf"
            ]
        );
    }
}
