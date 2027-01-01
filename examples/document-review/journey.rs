//! Drive trusted input via the existing Rust CDP harness. No network bodies or signed URLs recorded.
use super::{
    driver::{self, Socket},
    sample,
    service::Site,
    storage,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use transfer_runtime::Path;
fn pause(ms: u64) {
    thread::sleep(Duration::from_millis(ms))
}
struct Journey {
    tab: Socket,
    profile: PathBuf,
    output: PathBuf,
    child: std::process::Child,
    site: Site,
    port: u16,
}
impl Drop for Journey {
    fn drop(&mut self) {
        let _ = driver::close_browser(&self.profile.join("DevToolsActivePort"));
        for _ in 0..70 {
            if self.child.try_wait().unwrap().is_some() {
                break;
            }
            pause(100)
        }
        if self.child.try_wait().unwrap().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let cleaned = driver::clean_transfer_profile(&self.profile);
        if !thread::panicking() {
            cleaned.expect("clean disposable profile");
            self.site.finish();
        }
    }
}
impl Journey {
    fn open(path: Path, hydrated: bool, aws: bool) -> Self {
        Self::with_review(path, hydrated, aws, None)
    }
    fn with_review(
        path: Path,
        hydrated: bool,
        aws: bool,
        assets: Option<super::bundle::Assets>,
    ) -> Self {
        let output = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("test-output")
            .join(format!("D4-{path:?}-{}", storage::nonce()));
        fs::create_dir_all(&output).unwrap();
        let profile = std::env::temp_dir().join(storage::nonce());
        fs::create_dir(&profile).unwrap();
        let site = match assets {
            Some(files) => Site::with_review(output.join("ledger"), path, hydrated, aws, files),
            None => Site::start(output.join("ledger"), path, hydrated, aws),
        };
        let mut child = site.launch(&profile, true);
        let start = Instant::now();
        let sign_in = format!("{}/sign-in", super::DOCS);
        let (tab, port) = loop {
            if start.elapsed() > Duration::from_secs(20) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("startup timeout")
            }
            pause(100);
            if let Ok((port, _)) = driver::browser_socket(&profile.join("DevToolsActivePort"))
                && let Ok(list) = driver::targets(port)
                && let Some(url) = list
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|t| t["type"] == "page" && t["url"] == sign_in)
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
                && let Ok(tab) = Socket::connect(url)
            {
                break (tab, port);
            }
        };
        let mut j = Self {
            tab,
            profile,
            output,
            child,
            site,
            port,
        };
        j.call("Page.enable", json!({}));
        j.call("Network.enable", json!({}));
        j.call(
            "Page.setInterceptFileChooserDialog",
            json!({"enabled":true}),
        );
        j.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":1440,"height":1000,"deviceScaleFactor":1,"mobile":false}),
        );
        eprintln!(
            "{path:?} {} {}",
            j.call("Browser.getVersion", json!({}))["product"],
            j.output.display()
        );
        j
    }
    fn call(&mut self, name: &str, args: Value) -> Value {
        self.tab.call(name, args).unwrap()
    }
    fn eval(&mut self, code: &str) -> Value {
        self.tab
            .call(
                "Runtime.evaluate",
                json!({"expression":code,"returnByValue":true}),
            )
            .unwrap_or(Value::Null)["result"]["value"]
            .clone()
    }
    fn wait(&mut self, code: &str) {
        let deadline = Instant::now() + Duration::from_secs(18);
        while Instant::now() < deadline {
            if self.eval(code) == true {
                return;
            }
            pause(60)
        }
        let status = self.eval("document.body?.innerText.slice(0,850)");
        eprintln!("Timed out waiting for {code}, {status}");
        self.shot("failed");
        panic!("waiting for {code}, {status}")
    }
    fn click(&mut self, selector: &str) {
        let query = format!("document.querySelector({})", json!(selector));
        self.wait(&format!("!!{query} && !{query}.disabled"));
        let point=self.eval(&format!("(()=>{{const el={query}; el.scrollIntoView({{block:'center'}});const r=el.getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]}})()"));
        for kind in ["mousePressed", "mouseReleased"] {
            self.call(
                "Input.dispatchMouseEvent",
                json!({"type":kind,"button":"left","clickCount":1,"x":point[0],"y":point[1]}),
            );
        }
        pause(110)
    }
    fn key(&mut self, key: &str, code: u32) {
        for kind in ["keyDown", "keyUp"] {
            self.call("Input.dispatchKeyEvent",json!({"type":kind,"key":key,"code":key,"windowsVirtualKeyCode":code,"nativeVirtualKeyCode":code}));
        }
        pause(140)
    }
    fn activate_button(&mut self, selector: &str) {
        let button = format!("document.querySelector({})", json!(selector));
        self.eval(&format!("{button}.focus();true"));
        self.wait(&format!("document.activeElement==={button}"));
        self.call("Input.dispatchKeyEvent",json!({"type":"keyDown","key":"Enter","code":"Enter","text":"\r","windowsVirtualKeyCode":13}));
        self.call(
            "Input.dispatchKeyEvent",
            json!({"type":"keyUp","key":"Enter","code":"Enter","windowsVirtualKeyCode":13}),
        );
    }
    fn shot(&mut self, name: &str) {
        let data = self.call("Page.captureScreenshot", json!({"format":"png"}));
        fs::write(
            self.output.join(format!("{name}.png")),
            base64_simd::STANDARD
                .decode_to_vec(data["data"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap()
    }
    // The large printed page banners are distinct even with a thumbnail
    // sidebar. Require the main page, ignoring small swatches in the sidebar.
    fn marker(&mut self, name: &str, expected: [u8; 3]) {
        let end = Instant::now() + Duration::from_secs(6);
        loop {
            self.shot(name);
            let data = fs::read(self.output.join(format!("{name}.png"))).unwrap();
            let mut png = png::Decoder::new(std::io::Cursor::new(data))
                .read_info()
                .unwrap();
            let mut buf = vec![0; png.output_buffer_size().unwrap()];
            let info = png.next_frame(&mut buf).unwrap();
            let channels = info.color_type.samples();
            let count = buf[..info.buffer_size()]
                .chunks_exact(channels)
                .enumerate()
                .filter(|(i, p)| {
                    let x = i % info.width as usize;
                    x > 275 && x < 850 && p.iter().zip(expected).all(|(a, b)| a.abs_diff(b) < 9)
                })
                .count();
            if count > 18000 {
                return;
            }
            assert!(
                Instant::now() < end,
                "missing printed {name} page marker ({count} pixels)"
            );
            pause(200)
        }
    }
    fn pick(&mut self, route: &str) {
        self.click(route);
        self.wait("!!document.querySelector('main button')");
        self.call(
            "Page.setInterceptFileChooserDialog",
            json!({"enabled":true}),
        );
        pause(150);
        self.click("main button");
        for _ in 0..25 {
            if self.tab.chooser.is_some() {
                break;
            }
            self.eval("1");
            pause(50);
        }
        let file = self.output.join("sample.pdf");
        fs::write(&file, sample()).unwrap();
        let node = self.tab.chooser.take().expect("trusted picker");
        self.call(
            "DOM.setFileInputFiles",
            json!({"backendNodeId":node,"files":[file]}),
        );
        self.wait("document.body.innerText.includes('sample.pdf')");
        self.eval("Array.from(document.querySelectorAll('button')).find(b=>b.textContent==='Attach').id='send'");
    }
    fn rotate_session(&mut self, held: Option<&std::sync::mpsc::Receiver<()>>) {
        let id = self.call(
            "Target.createTarget",
            json!({"url": format!("{}/sign-in",super::DOCS)}),
        )["targetId"]
            .clone();
        let end = Instant::now() + Duration::from_secs(15);
        let mut other = loop {
            if let Some(url) = driver::targets(self.port)
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["id"] == id)
                .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                break Socket::connect(url).unwrap();
            }
            assert!(Instant::now() < end, "second tab did not open");
            pause(50);
        };
        std::mem::swap(&mut self.tab, &mut other);
        self.click("form button");
        if let Some(entered) = held {
            entered
                .recv_timeout(Duration::from_secs(10))
                .expect("held sign-in before broadcast");
        } else {
            self.wait("!!document.querySelector('.history')");
        }
        std::mem::swap(&mut self.tab, &mut other);
        self.wait("location.href==='about:blank'");
    }
    fn run(&mut self) {
        self.click("form button");
        self.wait("!!document.querySelector('.toggle')");
        assert!(self.site.service.lock().unwrap().access.traces.is_empty());
        self.pick("a[href='/attach']");
        assert!(self.site.service.lock().unwrap().db.rows().is_empty());
        self.site.service.lock().unwrap().lose_confirm = true;
        self.click("#send");
        self.wait("document.querySelector('section').innerText.includes('request-')");
        self.click("a[href='/']");
        self.click(".history");
        self.wait("document.body.innerText.includes('attached') && document.body.innerText.includes('Review R2')");
        assert_eq!(self.site.service.lock().unwrap().puts, 1);
        assert_eq!(self.tab.preview_navigations, 0);
        self.click(".published");
        self.wait("document.body.innerText.includes('Source document · R2')");
        self.click(".toggle");
        self.wait("document.querySelector('iframe')?.src.endsWith('/R2/preview.pdf')");
        pause(2000);
        assert_eq!(
            self.eval("document.querySelector('iframe').title"),
            "Salt marsh survey PDF"
        );
        assert_eq!(
            self.eval("document.querySelector('iframe').contentDocument===null"),
            true
        );
        assert_eq!(self.eval("document.querySelector('iframe').getBoundingClientRect().right < document.querySelector('form').getBoundingClientRect().left"),true);
        assert!(
            self.site
                .service
                .lock()
                .unwrap()
                .access
                .traces
                .iter()
                .any(|(path, status)| path.ends_with("/R2/preview.pdf")
                    && matches!(status, 200 | 206))
        );
        self.marker("heron", [15, 89, 82]);
        assert_eq!(self.tab.preview_navigations, 1);
        self.eval("window.firstView=document.querySelector('iframe');true");
        self.click("iframe");
        self.key("End", 35);
        pause(1500);
        let p=self.eval("(()=>{const r=document.querySelector('iframe').getBoundingClientRect();return [r.left+r.width*.75,r.top+r.height*.6]})()");
        self.call(
            "Input.dispatchMouseEvent",
            json!({"type":"mouseWheel","x":p[0],"y":p[1],"deltaX":0,"deltaY":1000}),
        );
        pause(750);
        self.click(".reviewer");
        self.call("Input.insertText", json!({"text":"Casey"}));
        self.click(".notes");
        self.call(
            "Input.insertText",
            json!({"text":"18 sites across both banks"}),
        );
        pause(300);
        self.click(".save");
        self.wait("document.body.innerText.includes('Review saved')");
        assert_eq!(
            self.eval("window.firstView===document.querySelector('iframe')"),
            true
        );
        self.marker("reed", [59, 69, 133]);
        assert_eq!(self.tab.preview_navigations, 1);
        self.click(".notes");
        self.call("Input.insertText", json!({"text":"Draft "}));
        self.click(".head button:nth-of-type(2)");
        self.click(".stay");
        self.wait("document.querySelector('.notes').value.includes('Draft')");
        self.click(".alternate");
        self.wait("!document.querySelector('iframe') && document.querySelector('.notes').value.includes('Draft')");
        self.click(".toggle");
        self.site
            .service
            .lock()
            .unwrap()
            .access
            .blocked
            .insert("R2".into());
        self.click(".toggle");
        self.wait("!!document.querySelector('iframe')");
        pause(600);
        self.wait("document.querySelector('.notes').value.includes('Draft')");
        assert!(
            self.site
                .service
                .lock()
                .unwrap()
                .access
                .traces
                .iter()
                .any(|(p, s)| p.ends_with("/R2/preview.pdf") && *s == 403)
        );
        self.site.service.lock().unwrap().access.blocked.clear();
        self.click(".toggle");
        self.wait("!document.querySelector('iframe') && document.activeElement===document.querySelector('.toggle')");
        self.click(".head button:nth-of-type(2)");
        self.click(".discard");
        self.click(".approve");
        self.wait("document.body.innerText.includes('Enter a reviewer')");
        self.click(".reviewer");
        self.call("Input.insertText", json!({"text":"Casey"}));
        self.click(".notes");
        self.call("Input.insertText", json!({"text":"Stale"}));
        self.click(".approve");
        self.wait("document.querySelector('.head button').disabled");
        self.wait("document.body.innerText.includes('Check the current revision')");
        self.click(".toggle");
        self.wait("document.querySelector('iframe')?.src.endsWith('/R1/preview.pdf')");
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":360,"height":960,"deviceScaleFactor":2,"mobile":false}),
        );
        self.wait("document.documentElement.scrollWidth<=360");
        assert_eq!(self.eval("document.querySelector('.notes').value"), "Stale");
        self.shot("narrow");
        self.eval("window.dispatchEvent(new Event('wodget:revoke-views'))");
        self.wait("!document.querySelector('iframe')");
        assert_eq!(
            driver::targets(self.port)
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .filter(|x| x["type"] == "page")
                .count(),
            1
        );
        self.click(".open");
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut child = loop {
            if let Some(tab) = driver::targets(self.port)
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .find(|x| {
                    x["type"] == "page"
                        && x["url"]
                            == "https://documents.wodget.test/v1/documents/marsh/revisions/R1/view"
                })
            {
                break Socket::connect(tab["webSocketDebuggerUrl"].as_str().unwrap()).unwrap();
            }
            assert!(Instant::now() < deadline, "isolated external view absent");
            pause(100);
        };
        assert_eq!(
            child
                .call(
                    "Runtime.evaluate",
                    json!({"expression":"window.opener===null","returnByValue":true})
                )
                .unwrap()["result"]["value"],
            true
        );
        let _ = child.call("Page.close", json!({}));
        self.call("Page.bringToFront", json!({}));
        self.call(
            "Browser.setDownloadBehavior",
            json!({"behavior":"allow","downloadPath":self.output}),
        );
        self.click(".download");
        let download = self.output.join("marsh-R1.pdf");
        let deadline = Instant::now() + Duration::from_secs(12);
        while fs::read(&download).unwrap_or_default() != super::pdf::survey("R1").as_bytes() {
            assert!(Instant::now() < deadline, "download absent");
            pause(100)
        }
        self.wait("document.querySelector('.notes').value==='Stale'");
    }
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn web_journey() {
    Journey::open(Path::WebSes, true, true).run()
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn rollback_preserves_accepted_frame_and_session_retirement_removes_it() {
    let mut j = Journey::open(Path::WebSes, false, false);
    j.click("form button");
    j.wait("!!document.querySelector('.toggle')");
    assert_eq!(
        j.eval(&include_str!("missing-factory.js").replace(
            "/*HOST*/",
            include_str!("../../src/backends/wasm/dom_shell/assets/core/mount_host_view_open.mjs")
        )),
        true
    );
    assert_eq!(j.tab.preview_navigations, 0);
    j.click(".toggle");
    j.wait("!!document.querySelector('iframe')");
    j.marker("heron", [15, 89, 82]);
    assert_eq!(j.eval(include_str!("fail-patch.js")), true);
    j.click(".notes");
    j.call("Input.insertText", json!({"text":"unsaved"}));
    j.wait("window.failedPatch === true");
    j.wait("window.acceptedFrame===document.querySelector('iframe') && window.acceptedFrame.isConnected");
    j.marker("heron", [15, 89, 82]);
    assert_eq!(j.tab.preview_navigations, 1);
    j.site.service.lock().unwrap().access.until = 0;
    j.click(".history");
    j.wait("location.href==='about:blank' && !document.querySelector('iframe')");
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn attachment_rotation_closes_selected_pending_and_bootstrapping_tabs() {
    use super::{
        ledger::Phase,
        service::{ResponseGate, now},
    };
    for stage in ["selected", "preparing", "bootstrap", "handoff"] {
        let mut j = Journey::open(Path::WebSes, false, false);
        j.click("form button");
        j.wait("!!document.querySelector('.history')");
        let (waiting, entered) = std::sync::mpsc::channel();
        let (resume, release) = std::sync::mpsc::channel();
        if stage != "selected" {
            j.site.service.lock().unwrap().gate = Some(ResponseGate {
                path: match stage {
                    "bootstrap" => "/helper",
                    "handoff" => "/start.js",
                    _ => "/documents/prepare?document_id=marsh",
                },
                waiting,
                release,
            });
        }
        if stage == "bootstrap" {
            j.click("a[href='/attach']");
        } else if stage == "preparing" {
            {
                let mut s = j.site.service.lock().unwrap();
                s.db.prepare("previous", sample().len(), now(), None)
                    .unwrap();
                s.db.close("previous", Phase::Cancelled).unwrap();
                s.db.sweep(now()).unwrap();
            }
            j.click(".history");
            j.press("Request retry");
            j.pick(".retry-link");
            j.click("#send");
        } else {
            j.pick("a[href='/attach']");
        }
        if matches!(stage, "preparing" | "bootstrap") {
            entered
                .recv_timeout(Duration::from_secs(10))
                .expect("held transfer response");
        }
        assert_eq!(j.eval("window.addEventListener('wodget:revoke-views',()=>sessionStorage.setItem('closed-before-exit',String(document.querySelector('main').childElementCount===0)));true"),true);
        j.rotate_session((stage == "handoff").then_some(&entered));
        let _ = resume.send(());
        j.call("Page.navigate", json!({"url":format!("{}/",super::APP)}));
        j.wait("!!document.querySelector('.history')");
        assert_eq!(
            j.eval("sessionStorage.getItem('closed-before-exit')"),
            "true"
        );
        if stage != "bootstrap" {
            assert_eq!(
                j.eval("sessionStorage.getItem('review-cleanup')"),
                "idle",
                "{stage}"
            );
        }
        let s = j.site.service.lock().unwrap();
        assert_eq!(s.put_attempts, 0);
        assert_eq!(s.puts, 0);
        assert!(!s.db.is_published("R2"));
    }
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn retry_from_reopened_history() {
    use super::{ledger::Phase, service::now};
    let mut j = Journey::open(Path::WebSes, false, true);
    j.click("form button");
    j.wait("!!document.querySelector('.history')");
    {
        let mut service = j.site.service.lock().unwrap();
        let db = &mut service.db;
        db.prepare("previous", sample().len(), now(), None).unwrap();
        db.close("previous", Phase::Cancelled).unwrap();
        db.sweep(now()).unwrap();
    }
    j.click(".history");
    j.wait("document.body.innerText.includes('Request retry')");
    j.eval("Array.from(document.querySelectorAll('button')).find(b=>b.textContent==='Request retry').id='retry'");
    j.click("#retry");
    j.wait("document.body.innerText.includes('Retry reserved')");
    j.pick(".retry-link");
    j.click("#send");
    j.wait("document.querySelector('section').innerText.includes('Attached')");
    j.click("a[href='/']");
    j.click(".history");
    j.wait("document.body.innerText.includes('Review R2') && document.body.innerText.includes('previous')");
    assert_eq!(
        j.eval("document.body.innerText.includes('Request retry')"),
        false
    );
    let service = j.site.service.lock().unwrap();
    assert_eq!(service.puts, 1);
    let rows = service.db.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].successor.as_ref(), Some(&rows[1].request));
    assert_eq!(rows[1].phase, Phase::Attached);
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn keyboard_and_unavailable_viewer() {
    let mut j = Journey::open(Path::WebSes, false, true);
    j.click("form button");
    j.click(".toggle");
    j.wait("!!document.querySelector('iframe')");
    pause(1500);
    let tree = j.call("Accessibility.getFullAXTree", json!({}));
    for name in [
        "Salt marsh survey PDF",
        "Review notes",
        "Reviewer",
        "Close preview",
    ] {
        assert!(
            tree["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["name"]["value"]
                    .as_str()
                    .is_some_and(|s| s.trim() == name)),
            "missing accessible name {name}"
        );
    }
    j.eval("document.querySelector('.alternate').focus();true");
    j.key("Tab", 9);
    j.wait("document.activeElement===document.querySelector('iframe')");
    for _ in 0..45 {
        j.key("Tab", 9);
        if j.eval("document.activeElement===document.querySelector('.open')") == true {
            break;
        }
    }
    j.wait("document.activeElement===document.querySelector('.open')");
    j.activate_button(".toggle");
    j.wait("!document.querySelector('iframe') && document.activeElement===document.querySelector('.toggle')");
    let before = j.site.service.lock().unwrap().access.traces.len();
    j.eval("Object.defineProperty(navigator,'pdfViewerEnabled',{value:false});window.open=()=>null;true");
    j.click(".notes");
    j.call("Input.insertText", json!({"text":"Keep my notes"}));
    j.click(".toggle");
    j.wait("document.body.innerText.includes('Preview unavailable') && !document.querySelector('iframe')");
    j.click(".open");
    j.call("Emulation.setPageScaleFactor", json!({"pageScaleFactor":2}));
    j.wait("visualViewport.scale>=1.99 && document.querySelector('.notes').value==='Keep my notes' && !!document.querySelector('.download')");
    assert_eq!(j.site.service.lock().unwrap().access.traces.len(), before);
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn vm_journeys() {
    for path in [Path::Immediate, Path::Staged, Path::Shared] {
        for hydrated in [true, false] {
            Journey::open(path, hydrated, false).run()
        }
    }
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn keyed_viewer_moves_preserve_page_and_navigation() {
    for path in [Path::WebSes, Path::Shared, Path::Immediate, Path::Staged] {
        let mut j = Journey::with_review(
            path,
            false,
            false,
            Some(super::bundle::viewer_rows(path, false)),
        );
        j.click("form button");
        j.wait("document.querySelector('.owner-state')?.textContent==='requested'");
        j.marker("heron", [15, 89, 82]);
        j.click("iframe");
        j.key("End", 35);
        j.marker("reed", [59, 69, 133]);
        assert_eq!(j.eval(include_str!("observe-move.js")), true);
        j.click(".rotate");
        j.wait("document.querySelector('.row span').textContent==='owner'");
        j.click(".reset");
        j.wait("document.querySelector('.row span').textContent==='other'");
        assert_eq!(
            j.eval("viewerMoves>0 && acceptedFrame===document.querySelector('iframe')"),
            true
        );
        j.marker("retained", [59, 69, 133]);
        assert_eq!(j.tab.preview_navigations, 1);
        assert_eq!(
            j.eval("Element.prototype.moveBefore=undefined; !document.body.moveBefore"),
            true
        );
        j.click(".rotate");
        j.click(".reset");
        j.wait("document.querySelector('.owner-state').textContent==='unavailable' && !document.querySelector('iframe')");
        assert_eq!(j.tab.preview_navigations, 1);
    }
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn keyed_viewer_rollback_restores_only_the_original_owner() {
    for (surfaces, remove) in [(false, false), (true, false), (false, true), (true, true)] {
        let path = Path::WebSes;
        let mut j = Journey::with_review(
            path,
            false,
            false,
            Some(super::bundle::viewer_rows(path, surfaces)),
        );
        j.click("form button");
        j.wait("document.querySelector('.owner-state')?.textContent==='requested'");
        j.click(".expose");
        j.wait("document.querySelector('.other-state').textContent==='unavailable'");
        assert_eq!(j.eval(include_str!("fail-patch.js")), true);
        j.click(if remove { ".remove-owner" } else { ".change" });
        j.wait("window.failedPatch===true");
        j.wait("acceptedFrame.isConnected && acceptedFrame.closest('.row').querySelector('span').textContent==='owner'");
        j.marker("restored", [15, 89, 82]);
        assert_eq!(
            j.eval("document.querySelector('.owner-state').textContent"),
            "requested"
        );
        assert_eq!(j.tab.preview_navigations, 1);
        // The degraded view notice may cover the top row of buttons.
        // Activate the retained controls with trusted keyboard input.
        if remove {
            j.activate_button(".reset");
            j.wait("acceptedFrame.isConnected && document.querySelector('.status').textContent==='removed'");
        }
        j.activate_button(".revise");
        j.wait("document.querySelector('iframe')?.src.endsWith('/R0/preview.pdf')");
        assert_eq!(
            j.eval(
                "document.querySelector('iframe').closest('.row').querySelector('span').textContent"
            ),
            "owner"
        );
        assert_eq!(j.tab.preview_navigations, 2);
    }
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn active_previews_wait_for_accepted_hydration() {
    for path in [Path::Shared, Path::Immediate, Path::Staged] {
        let mut j =
            Journey::with_review(path, true, false, Some(super::bundle::held_handoff(path)));
        j.click("form button");
        for accept in [false, true] {
            j.wait("typeof window.releaseReview === 'function' && !window.hydrationOutcome");
            assert_eq!(j.eval("document.querySelectorAll('[aria-label=\"Studio PDF\"], [aria-label=\"Audit PDF\"]').length===2 && !document.querySelector('iframe')"), true);
            assert_eq!(j.tab.preview_navigations, 0);
            assert!(j.site.service.lock().unwrap().access.traces.is_empty());
            j.eval(&format!("window.releaseReview({accept});true"));
            j.wait("!!window.hydrationOutcome");
            assert_eq!(
                j.eval("window.inertAtConfirmation"),
                true,
                "{}",
                j.eval("window.hydrationOutcome")
            );
            if !accept {
                assert_eq!(
                    j.eval("window.hydrationOutcome"),
                    "SSR replay not confirmed"
                );
                j.wait("!document.querySelector('iframe')");
                assert_eq!(j.tab.preview_navigations, 0);
                assert!(j.site.service.lock().unwrap().access.traces.is_empty());
                j.call("Page.reload", json!({}));
            }
        }
        assert_eq!(j.eval("window.hydrationOutcome"), "accepted");
        j.wait("['Studio PDF','Audit PDF'].every(label=>document.querySelectorAll('[aria-label=\"'+label+'\"] iframe').length===1)");
        j.wait("document.querySelector('.studio-status').textContent==='requested' && document.querySelector('.audit-status').textContent==='requested'");
        assert_eq!(j.tab.preview_navigations, 2);
    }
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn independent_actor_previews_and_explicit_handoff() {
    for path in [Path::WebSes, Path::Shared, Path::Immediate, Path::Staged] {
        let mut j = Journey::with_review(
            path,
            false,
            false,
            Some(super::bundle::handoff(path, false)),
        );
        j.click("form button");
        j.wait("document.querySelectorAll('iframe').length===2 && document.querySelector('.studio-status').innerText==='requested' && document.querySelector('.audit-status').innerText==='requested'");
        j.click(".packet");
        j.call("Input.insertText", json!({"text":"Transect 04"}));
        j.click(".share");
        j.wait("document.querySelector('.received').innerText==='Transect 04'");
        j.click(".dispatch");
        j.wait("document.querySelector('.receipt').innerText==='Received Transect 04'");
        assert_eq!(j.tab.preview_navigations, 2);
    }
}
impl Journey {
    fn press(&mut self, caption: &str) {
        let query = format!(
            "Array.from(document.querySelectorAll('button')).find(b=>b.textContent.trim()==={}&&!b.disabled)",
            json!(caption)
        );
        self.wait(&format!("!!({query})"));
        self.eval(&format!("document.getElementById('test-action')?.removeAttribute('id');({query}).id='test-action'"));
        self.click("#test-action");
    }
    fn sees(&mut self, caption: &str) {
        self.wait(&format!(
            "document.body.innerText.includes({})",
            json!(caption)
        ));
    }
}
#[test]
#[ignore = "real Chromium and local HTTPS"]
fn reconcile_after_remount_and_conflicting_pages() {
    use super::{ledger::Phase::*, service::now};
    let mut j = Journey::open(Path::WebSes, false, false);
    j.click("form button");
    j.wait("!!document.querySelector('.history')");
    let t = now();
    let file = sample();
    let stored;
    {
        let mut s = j.site.service.lock().unwrap();
        s.pause_sweep = true;
        s.access.downloads = false;
        let db = &mut s.db;
        db.prepare("past", file.len(), t - 100, None).unwrap();
        db.sweep(t).unwrap();
        db.sweep(t).unwrap();
        db.prepare("bad", 1, t, None).unwrap();
        db.stage("bad", b"x", t).unwrap();
        db.prepare("abandoned", 1, t, None).unwrap();
        db.close("abandoned", Cancelled).unwrap();
        db.sweep(t).unwrap();
        db.prepare("closing", 1, t, None).unwrap();
        db.close("closing", Cancelled).unwrap();
        db.prepare("open", file.len(), t, None).unwrap();
        db.prepare("stored", file.len(), t, None).unwrap();
        db.stage("stored", &file, t).unwrap();
        stored = db.row("stored").unwrap().public();
    }
    j.call("Page.reload", json!({}));
    pause(450);
    j.wait("!!document.querySelector('.open') && !document.querySelector('.download')");
    j.click(".history");
    j.sees("stored · stored");
    j.sees("open · pending");
    j.press("Next page");
    j.sees("closing · closing");
    j.sees("abandoned · cancelled");
    j.press("Next page");
    j.sees("bad · rejected");
    j.sees("past · expired");
    j.click(".history");
    j.sees("stored · stored");
    j.site.service.lock().unwrap().db.invalidate_cursors();
    j.press("Next page");
    j.sees("History unavailable");
    for (field, value) in [
        ("revision", json!(1)),
        ("phase", json!("pending")),
        ("request", json!("aliased")),
        ("upload", json!("different-upload")),
    ] {
        let mut row = stored.clone();
        row[field] = value;
        j.site.service.lock().unwrap().next_history =
            Some(json!({"entries":[row],"cursor":"","ticket":""}));
        j.click(".history");
        j.wait("!document.querySelector('.history').disabled");
        j.sees("History changed");
        j.wait("!document.body.innerText.includes('Request retry') && !document.body.innerText.includes('Confirm')");
    }
    j.click(".history");
    j.sees("stored · stored");
    j.press("Refresh");
    j.wait("!document.body.innerText.includes('open · pending')");
    j.press("Confirm");
    j.sees("stored · attached");
    j.click(".history");
    j.sees("open · pending");
    j.press("Cancel reservation");
    j.sees("open · closing");
    j.wait("!document.body.innerText.includes('Request retry')");
    j.site.service.lock().unwrap().tick(now());
    j.press("Refresh");
    j.sees("open · cancelled");
    j.sees("Request retry");
    j.call("Page.reload", json!({}));
    pause(450);
    j.click(".history");
    j.sees("Review R2");
    assert_eq!(j.site.service.lock().unwrap().puts, 0);
}
