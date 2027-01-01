//! Minimal loopback CDP driver for the explicit real-browser suite.
//! No package manager or JavaScript test runtime; browser effects remain in this IO harness.
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
type Error = Box<dyn std::error::Error>;
// Also close after a page/CDP error: the launcher may already have exited after
// relaunching the actual browser, so terminating that child alone is insufficient.
struct BrowserCleanup(PathBuf);
impl Drop for BrowserCleanup {
    fn drop(&mut self) {
        let _ = close_browser(&self.0);
    }
}
pub(crate) fn browser_socket(active: &Path) -> Result<(u16, Socket), Error> {
    let active = fs::read_to_string(active)?;
    let mut lines = active.lines();
    let port: u16 = lines.next().ok_or("missing debugger port")?.parse()?;
    let path = lines.next().ok_or("missing browser endpoint")?;
    if !path.starts_with("/devtools/browser/") {
        return Err("invalid browser endpoint".into());
    }
    Ok((
        port,
        Socket::connect(&format!("ws://127.0.0.1:{port}{path}"))?,
    ))
}
pub fn close_browser(active: &Path) -> Result<(), Error> {
    let (_, mut browser) = browser_socket(active)?;
    browser.call("Browser.close", json!({}))?;
    Ok(())
}
// Never retain request URLs from a transfer session. Only named loopback
// fixture assets may survive classification. Unknown routes stay anonymous.
fn transfer_start(base: &str, p: &Value) -> Value {
    let path = p["request"]["url"]
        .as_str()
        .and_then(|s| s.strip_prefix(base));
    let asset = path.filter(|s| {
        matches!(
            *s,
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
                | "upload.mjs"
                | "check.mjs"
                | "image"
        ) || s
            .strip_prefix("image")
            .is_some_and(|i| i.parse::<usize>().is_ok() && i.bytes().all(|b| b.is_ascii_digit()))
    });
    let method = p["request"]["method"]
        .as_str()
        .filter(|m| matches!(*m, "GET" | "OPTIONS" | "POST" | "PUT"))
        .unwrap_or("other");
    json!({"asset":asset,"method":method,"start":p["wallTime"].as_f64().map(|s|s*1000.)})
}
fn selection_quiet(events: &[Value], from: f64, until: f64) -> bool {
    !events.is_empty()
        && from > 0.
        && until > from
        && events
            .iter()
            .all(|r| r["start"].as_f64().is_some_and(|t| t < from || t >= until))
}
pub(crate) struct Socket {
    stream: TcpStream,
    next: u64,
    // Opt-in synthetic conformance evidence, independent of page JS/performance.
    // Never record headers, cookies, credentials or request/response bodies.
    transfer_base: Option<String>,
    network: Option<Vec<Value>>,
    network_bytes: usize,
    pub(crate) preview_navigations: usize,
    pub(crate) chooser: Option<u64>,
    download_complete: bool,
    effects: Option<Vec<Value>>,
    effect_bytes: usize,
}
impl Socket {
    pub(crate) fn connect(url: &str) -> Result<Self, Error> {
        let url = url
            .strip_prefix("ws://127.0.0.1:")
            .ok_or("non-loopback debugger")?;
        let (port, path) = url.split_once('/').ok_or("debugger URL")?;
        let port: u16 = port.parse()?;
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )?;
        let mut header = vec![];
        let mut byte = [0];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
            if header.len() > 8192 {
                return Err("handshake too large".into());
            }
        }
        if !header.starts_with(b"HTTP/1.1 101 ") {
            return Err("debugger upgrade rejected".into());
        }
        Ok(Self {
            stream,
            next: 0,
            transfer_base: None,
            network: None,
            network_bytes: 0,
            preview_navigations: 0,
            chooser: None,
            download_complete: false,
            effects: None,
            effect_bytes: 0,
        })
    }
    fn send(&mut self, payload: &[u8]) -> Result<(), Error> {
        let mut header = vec![0x81];
        if payload.len() < 126 {
            header.push(0x80 | payload.len() as u8);
        } else if payload.len() <= 65535 {
            header.push(0x80 | 126);
            header.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        // Deterministic mask is confined to an isolated loopback test connection.
        let mask = [0x13, 0x47, 0x29, 0x81];
        header.extend_from_slice(&mask);
        self.stream.write_all(&header)?;
        let masked: Vec<_> = payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        self.stream.write_all(&masked)?;
        Ok(())
    }
    fn receive(&mut self) -> Result<Value, Error> {
        let mut message = vec![];
        loop {
            let mut header = [0; 2];
            self.stream.read_exact(&mut header)?;
            let mut length = (header[1] & 127) as u64;
            if length == 126 {
                let mut b = [0; 2];
                self.stream.read_exact(&mut b)?;
                length = u16::from_be_bytes(b) as u64;
            } else if length == 127 {
                let mut b = [0; 8];
                self.stream.read_exact(&mut b)?;
                length = u64::from_be_bytes(b);
            }
            if length > 16_000_000 || header[1] & 128 != 0 {
                return Err(
                    format!("invalid debugger frame: header {header:?}, length {length}").into(),
                );
            }
            let mut body = vec![0; length as usize];
            self.stream.read_exact(&mut body)?;
            if header[0] & 15 == 8 {
                return Err("debugger closed".into());
            }
            if !matches!(header[0] & 15, 0 | 1) {
                continue;
            }
            message.extend_from_slice(&body);
            if message.len() > 16_000_000 {
                return Err("debugger message too large".into());
            }
            if header[0] & 128 != 0 {
                return Ok(serde_json::from_slice(&message)?);
            }
        }
    }
    pub(crate) fn call(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        self.next += 1;
        let id = self.next;
        self.send(&serde_json::to_vec(
            &json!({"id":id,"method":method,"params":params}),
        )?)?;
        loop {
            let response = self.receive().map_err(|e| format!("CDP {method}: {e}"))?;
            if response["method"] == "Browser.downloadProgress" {
                match response["params"]["state"].as_str() {
                    Some("completed") => self.download_complete = true,
                    Some("canceled") => return Err("local download cancelled".into()),
                    _ => {}
                }
            }
            if response["method"] == "Network.requestWillBeSent"
                && response["params"]["type"] == "Document"
                && response["params"]["request"]["url"]
                    .as_str()
                    .is_some_and(|url| url.ends_with("/preview.pdf"))
            {
                self.preview_navigations += 1;
            }
            if response["method"] == "Page.fileChooserOpened" {
                self.chooser = response["params"]["backendNodeId"].as_u64();
            }
            if let (true, Some(network)) = (
                response["method"] == "Network.requestWillBeSent",
                &mut self.network,
            ) {
                let p = &response["params"];
                let event = if let Some(base) = &self.transfer_base {
                    transfer_start(base, p)
                } else {
                    json!({"request":p["requestId"],"url":p["request"]["url"],"method":p["request"]["method"],"type":p["type"],"redirect_from":p["redirectResponse"]["url"],"redirect_status":p["redirectResponse"]["status"]})
                };
                self.network_bytes += serde_json::to_vec(&event)?.len();
                if network.len() >= 100_000 || self.network_bytes > 64 * 1024 * 1024 {
                    return Err("browser network observation budget".into());
                }
                network.push(event);
            }
            if let Some(effects) = &mut self.effects {
                let name = response["method"].as_str().unwrap_or_default();
                let p = &response["params"];
                let event = match name {
                    "Network.loadingFailed" => Some(
                        json!({"event":name,"request":p["requestId"],"type":p["type"],"canceled":p["canceled"],"blocked":p["blockedReason"],"error":p["errorText"]}),
                    ),
                    "Network.responseReceived" => Some(
                        json!({"event":name,"request":p["requestId"],"url":p["response"]["url"],"status":p["response"]["status"],"type":p["type"]}),
                    ),
                    "Page.frameNavigated" => Some(
                        json!({"event":name,"frame":p["frame"]["id"],"parent":p["frame"]["parentId"],"url":p["frame"]["url"]}),
                    ),
                    "Page.navigatedWithinDocument"
                    | "Page.frameRequestedNavigation"
                    | "Page.windowOpen" => {
                        Some(json!({"event":name,"frame":p["frameId"],"url":p["url"]}))
                    }
                    "Page.lifecycleEvent" => {
                        Some(json!({"event":name,"frame":p["frameId"],"name":p["name"]}))
                    }
                    "DOMStorage.domStorageItemAdded"
                    | "DOMStorage.domStorageItemRemoved"
                    | "DOMStorage.domStorageItemUpdated"
                    | "DOMStorage.domStorageItemsCleared" => {
                        // Values are never recorded. Even key names can contain
                        // data, so retain only a digest for fixture correlation.
                        use sha2::{Digest, Sha256};
                        let key = p["key"]
                            .as_str()
                            .map(|key| format!("{:x}", Sha256::digest(key.as_bytes())));
                        Some(
                            json!({"event":name,"origin":p["storageId"]["securityOrigin"],"local":p["storageId"]["isLocalStorage"],"key_sha256":key}),
                        )
                    }
                    _ => None,
                };
                if let Some(event) = event {
                    self.effect_bytes += serde_json::to_vec(&event)?.len();
                    if effects.len() >= 100_000 || self.effect_bytes > 64 * 1024 * 1024 {
                        return Err("browser effect observation budget".into());
                    }
                    effects.push(event);
                }
            }
            if response["id"] == id {
                if !response["error"].is_null() {
                    return Err(response["error"].to_string().into());
                }
                return Ok(response["result"].clone());
            }
        }
    }
}

pub(crate) fn targets(port: u16) -> Result<Value, Error> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    write!(
        stream,
        "GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )?;
    let mut header = vec![];
    let mut byte = [0];
    while !header.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte)?;
        header.push(byte[0]);
        if header.len() > 8192 {
            return Err("debugger headers too large".into());
        }
    }
    let header = String::from_utf8(header)?;
    let length: usize = header
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .ok_or("missing debugger content length")?
        .1
        .trim()
        .parse()?;
    if length > 1_000_000 {
        return Err("debugger targets too large".into());
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}
fn base64(text: &str) -> Result<Vec<u8>, Error> {
    let mut bits = 0u32;
    let mut count = 0;
    let mut bytes = vec![];
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return Err("invalid screenshot encoding".into()),
        };
        bits = (bits << 6) | u32::from(v);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    Ok(bytes)
}
#[allow(dead_code)]
pub fn collect(
    root: &Path,
    capture: bool,
    url: &str,
    dark: bool,
    viewport: (u16, u16),
) -> Result<String, Error> {
    collect_with_options(root, capture, url, dark, viewport, 1.0, (false, false))
}

#[allow(dead_code)]
pub fn collect_with_zoom(
    root: &Path,
    capture: bool,
    url: &str,
    dark: bool,
    viewport: (u16, u16),
    device_scale_factor: f64,
) -> Result<String, Error> {
    collect_with_options(
        root,
        capture,
        url,
        dark,
        viewport,
        device_scale_factor,
        (false, false),
    )
}

/// Opt-in only: observations contain synthetic test URLs, including their query
/// values, plus page navigation/lifecycle and DOM storage mutation metadata.
/// This is not production telemetry or a general packet/worker/storage monitor.
#[allow(dead_code)]
pub fn collect_with_network(
    root: &Path,
    capture: bool,
    url: &str,
    dark: bool,
    viewport: (u16, u16),
    observe_network: bool,
) -> Result<String, Error> {
    collect_with_options(
        root,
        capture,
        url,
        dark,
        viewport,
        1.0,
        (observe_network, false),
    )
}

fn evaluation_navigated(error: &str) -> bool {
    serde_json::from_str::<Value>(error).is_ok_and(|value| {
        value["code"] == -32000 && value["message"] == "Inspected target navigated or closed"
    })
}

// Only called for a test-owned profile created with create_dir. Chromium
// helpers may release their last handles after the browser process exits.
#[allow(dead_code)]
pub fn clean_transfer_profile(profile: &Path) -> std::io::Result<()> {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        match fs::remove_dir_all(profile) {
            Err(e)
                if cfg!(windows)
                    && matches!(e.raw_os_error(), Some(32 | 145 | 5))
                    && Instant::now() < end =>
            {
                thread::sleep(Duration::from_millis(250))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            other => return other,
        }
    }
}

/// Intercept the real native chooser only in the dedicated loopback suite.
/// Fixture names and bytes are fixed by Rust. The page cannot supply paths.
#[allow(dead_code)]
pub fn collect_picker(
    profile: &Path,
    root: &Path,
    url: &str,
    picker: bool,
) -> Result<String, Error> {
    if !url.starts_with("http://127.0.0.1:") {
        return Err("picker fixture origin".into());
    }
    if !picker {
        return isolated(profile, root, url, (false, false));
    }
    let dir = root.join("synthetic");
    fs::create_dir(&dir)?;
    for (name, len) in [
        ("note.txt", 4),
        ("second.txt", 8),
        ("exact.txt", 65536),
        ("over.txt", 65537),
        ("invalid.png", 8),
        ("test.pdf", 4),
    ] {
        fs::write(dir.join(name), vec![b'x'; len])?;
    }
    fs::create_dir(dir.join("other"))?;
    fs::write(dir.join("other/note.txt"), "second identity")?;
    fs::write(dir.join("unicode.txt"), "\u{feff}first\r\nsecond 🌊\n")?;
    fs::write(dir.join("broken.txt"), [0x61u8, 0xc3])?;
    isolated(profile, root, url, (true, true))
}
// One local browser process can run several independent fixtures. Each
// target has its own browser context, cookies, storage and network cache.
// Keep fixture URLs out of the event capture path used by ordinary tests.
#[allow(dead_code)]
pub fn collect_upload(profile: &Path, root: &Path, port: u16, pdf: &[u8]) -> Result<String, Error> {
    let dir = root.join("synthetic");
    fs::create_dir(&dir)?;
    fs::write(dir.join("test.pdf"), pdf)?;
    isolated(
        profile,
        root,
        &format!("https://127.0.0.1:{port}/"),
        (false, true),
    )
}
fn isolated(
    profile: &Path,
    root: &Path,
    url: &str,
    options: (bool, bool),
) -> Result<String, Error> {
    let start = Instant::now();
    let active = profile.join("DevToolsActivePort");
    let (debug_port, mut browser) = loop {
        if start.elapsed() > Duration::from_secs(90) {
            return Err("browser startup timeout".into());
        }
        if let Ok(endpoint) = browser_socket(&active) {
            break endpoint;
        }
        thread::sleep(Duration::from_millis(25));
    };
    browser
        .stream
        .set_read_timeout(Some(Duration::from_secs(90)))?;
    let context = browser.call(
        "Target.createBrowserContext",
        json!({"disposeOnDetach":true}),
    )?;
    let id = context["browserContextId"]
        .as_str()
        .ok_or("missing isolated context")?;
    let target = browser.call(
        "Target.createTarget",
        json!({"url":"about:blank","browserContextId":id}),
    )?;
    let page = target["targetId"].as_str().ok_or("missing isolated tab")?;
    let endpoint = format!("ws://127.0.0.1:{debug_port}/devtools/page/{page}");
    let mut socket = Socket::connect(&endpoint)?;
    if options.0 && root.join("downloads").is_dir() {
        socket.call("Browser.setDownloadBehavior",json!({"behavior":"allow","browserContextId":id,"downloadPath":root.join("downloads"),"eventsEnabled":true}))?;
    }
    let result = drive(
        socket,
        root,
        false,
        url,
        (false, (960, 720), 1.0),
        options,
        start,
    );
    browser.call(
        "Target.disposeBrowserContext",
        json!({"browserContextId":id}),
    )?;
    result
}
fn collect_with_options(
    root: &Path,
    capture: bool,
    url: &str,
    dark: bool,
    viewport: (u16, u16),
    device_scale_factor: f64,
    (observe_network, picker): (bool, bool),
) -> Result<String, Error> {
    let start = Instant::now();
    // The isolated transfer tests start a fresh browser for each case.
    // Keep cold process startup separate from the interaction deadline.
    let launch_limit = Duration::from_secs(if picker { 90 } else { 15 });
    let active = root.join("profile/DevToolsActivePort");
    let _cleanup = BrowserCleanup(active.clone());
    let socket = loop {
        if start.elapsed() > launch_limit {
            return Err("debugger startup timeout".into());
        }
        // Also compiled by opt-in browser harnesses.
        let connect = || {
            let active = fs::read_to_string(&active).ok()?;
            let port = active.lines().next()?.parse::<u16>().ok()?;
            let list = targets(port).ok()?;
            let page = list.as_array()?.iter().find(|p| p["type"] == "page")?;
            Socket::connect(page["webSocketDebuggerUrl"].as_str()?).ok()
        };
        if let Some(socket) = connect() {
            break socket;
        }
        thread::sleep(Duration::from_millis(25));
    };
    drive(
        socket,
        root,
        capture,
        url,
        (dark, viewport, device_scale_factor),
        (observe_network, picker),
        start,
    )
}
fn drive(
    mut socket: Socket,
    root: &Path,
    capture: bool,
    url: &str,
    (dark, viewport, device_scale_factor): (bool, (u16, u16), f64),
    (observe_network, picker): (bool, bool),
    start: Instant,
) -> Result<String, Error> {
    if picker {
        socket
            .stream
            .set_read_timeout(Some(Duration::from_secs(90)))?;
    }
    let version = socket.call("Browser.getVersion", json!({}))?;
    for key in ["product", "revision", "jsVersion", "protocolVersion"] {
        if version[key]
            .as_str()
            .is_none_or(|s| s.is_empty() || s.len() > 4096)
        {
            return Err("incomplete browser identity".into());
        }
    }
    fs::write(
        root.join("browser-version.json"),
        serde_json::to_vec_pretty(&version)?,
    )?;
    socket.call(
        "Emulation.setFocusEmulationEnabled",
        json!({"enabled":true}),
    )?;
    socket.call("Emulation.setEmulatedMedia", json!({"features":[{"name":"prefers-color-scheme","value":if dark {"dark"} else {"light"}}]}))?;
    socket.call(
        "Emulation.setDeviceMetricsOverride",
        json!({"width":viewport.0,"height":viewport.1,"deviceScaleFactor":device_scale_factor,"mobile":false}),
    )?;
    if picker {
        socket.transfer_base = Some(url.into());
    }
    if observe_network || picker {
        socket.network = Some(Vec::new());
        if !picker {
            socket.effects = Some(Vec::new());
        }
        socket.call("Network.enable", json!({"maxPostDataSize":0}))?;
        socket.call("Page.enable", json!({}))?;
        socket.call("Page.setLifecycleEventsEnabled", json!({"enabled":true}))?;
        socket.call("DOMStorage.enable", json!({}))?;
    }
    if picker {
        socket.call(
            "Page.setInterceptFileChooserDialog",
            json!({"enabled":true}),
        )?;
    }
    let loopback = url.starts_with("http://127.0.0.1:") || url.starts_with("https://127.0.0.1:");
    if loopback && !picker {
        // Allow a cold renderer to start on loaded CI hosts. Keep the
        // ordinary per-command limit for the actual interaction sequence.
        socket
            .stream
            .set_read_timeout(Some(Duration::from_secs(30)))?;
    }
    socket.call("Page.navigate", json!({"url":url}))?;
    if loopback {
        socket
            .stream
            .set_read_timeout(Some(Duration::from_secs(10)))?;
    }
    let start = if picker { Instant::now() } else { start };
    let mut key_requests = 0;
    let mut current_motion = "no-preference".to_owned();
    let mut current_media = "".to_owned();
    let dom = loop {
        let result = match socket.call(
            "Runtime.evaluate",
            json!({"expression":"document.documentElement.outerHTML","returnByValue":true}),
        ) {
            Ok(result) => result,
            Err(error)
                if evaluation_navigated(&error.to_string())
                    && start.elapsed() < Duration::from_secs(45) =>
            {
                // A fixture may deliberately reload while this read is in
                // flight. Keep observing the same target under the same total
                // deadline; do not replay inputs or suppress other CDP errors.
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            Err(error) => return Err(error),
        };
        let dom = result["result"]["value"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if dom.contains("data-test-result=\"pass\"") || dom.contains("data-test-result=\"fail\"") {
            break dom;
        }
        if picker
            && dom.contains("data-test-download=")
            // A final filename can exist transiently before Chrome has
            // finished the download. Closing then can delete the file.
            && socket.download_complete
            && root.join("downloads/note.txt").is_file()
        {
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testDownload"}),
            )?;
        }
        if picker && let Some(node) = socket.chooser.take() {
            let request=socket.call("Runtime.evaluate",json!({"expression":"document.documentElement.dataset.testFiles","returnByValue":true}))?;
            let names: &[&str] = match request["result"]["value"].as_str() {
                Some("two") => &["note.txt", "second.txt"],
                Some("same") => &["note.txt", "note.txt"],
                Some("one") => &["note.txt"],
                Some("exact") => &["exact.txt"],
                Some("peak") => &["exact.txt", "exact.txt"],
                Some("over") => &["over.txt"],
                Some("mixed") => &["note.txt", "invalid.png"],
                Some("twins") => &["note.txt", "other/note.txt"],
                Some("unicode") => &["unicode.txt"],
                Some("broken") => &["broken.txt"],
                Some("pdf") => &["test.pdf"],
                Some("hold") => &[],
                _ => return Err("unexpected native file chooser".into()),
            };
            if !names.is_empty() {
                let files: Vec<_> = names
                    .iter()
                    .map(|name| root.join("synthetic").join(name))
                    .collect();
                socket.call(
                    "DOM.setFileInputFiles",
                    json!({"backendNodeId":node,"files":files}),
                )?;
            }
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testFiles"}),
            )?;
        }
        // Bounded native keyboard input requested by isolated test pages only.
        if dom.contains("data-test-media=") {
            key_requests += 1;
            if key_requests > 64 {
                return Err("browser media request budget".into());
            }
            let request=socket.call("Runtime.evaluate",json!({"expression":"document.documentElement.dataset.testMedia","returnByValue":true}))?;
            let media = request["result"]["value"]
                .as_str()
                .ok_or("missing media type")?;
            if !["print", "screen"].contains(&media) {
                return Err("unsupported media type".into());
            }
            current_media = media.into();
            socket.call("Emulation.setEmulatedMedia",json!({"media":current_media,"features":[{"name":"prefers-color-scheme","value":if dark {"dark"} else {"light"}},{"name":"prefers-reduced-motion","value":current_motion}]}))?;
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testMedia"}),
            )?;
        }
        if dom.contains("data-test-motion=") {
            key_requests += 1;
            if key_requests > 64 {
                return Err("browser input request budget".into());
            }
            let request=socket.call("Runtime.evaluate",json!({"expression":"document.documentElement.dataset.testMotion","returnByValue":true}))?;
            let motion = request["result"]["value"]
                .as_str()
                .ok_or("missing motion preference")?;
            if !["reduce", "no-preference"].contains(&motion) {
                return Err("unsupported motion preference".into());
            }
            current_motion = motion.into();
            socket.call("Emulation.setEmulatedMedia",json!({"media":current_media,"features":[{"name":"prefers-color-scheme","value":if dark {"dark"} else {"light"}},{"name":"prefers-reduced-motion","value":current_motion}]}))?;
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testMotion"}),
            )?;
        }
        // Bounded viewport + device-scale emulation switch requested by test pages AFTER capturing
        // an independent 100% baseline (note: this is viewport/DPR emulation, not browser page zoom).
        if dom.contains("data-test-metrics=") {
            key_requests += 1;
            if key_requests > 64 {
                return Err("browser metrics request budget".into());
            }
            let request = socket.call(
                "Runtime.evaluate",
                json!({"expression":"JSON.parse(document.documentElement.dataset.testMetrics)","returnByValue":true}),
            )?;
            let p = &request["result"]["value"];
            let (Some(w), Some(h), Some(dpr)) = (
                p["width"].as_u64(),
                p["height"].as_u64(),
                p["deviceScaleFactor"].as_f64(),
            ) else {
                return Err("invalid viewport metrics request".into());
            };
            if !(240..=3840).contains(&w)
                || !(240..=2160).contains(&h)
                || !dpr.is_finite()
                || !(0.5..=4.0).contains(&dpr)
            {
                return Err("viewport metrics bounds".into());
            }
            socket.call(
                "Emulation.setDeviceMetricsOverride",
                json!({"width":w,"height":h,"deviceScaleFactor":dpr,"mobile":false}),
            )?;
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testMetrics"}),
            )?;
        }
        if dom.contains("data-test-key=") {
            key_requests += 1;
            if key_requests > 128 {
                return Err("browser keyboard request budget".into());
            }
            let request = socket.call("Runtime.evaluate", json!({"expression":"document.documentElement.dataset.testKey","returnByValue":true}))?;
            let (key, code, native_code, modifiers) = match request["result"]["value"].as_str() {
                Some("Escape") => ("Escape", "Escape", 27, 0),
                Some("F6") => ("F6", "F6", 117, 0),
                Some("ShiftF6") => ("F6", "F6", 117, 8),
                Some("Tab") => ("Tab", "Tab", 9, 0),
                Some("ShiftTab") => ("Tab", "Tab", 9, 8),
                Some("Space") => (" ", "Space", 32, 0),
                Some("Enter") => ("Enter", "Enter", 13, 0),
                Some("ArrowLeft") => ("ArrowLeft", "ArrowLeft", 37, 0),
                Some("ArrowUp") => ("ArrowUp", "ArrowUp", 38, 0),
                Some("ArrowRight") => ("ArrowRight", "ArrowRight", 39, 0),
                Some("ArrowDown") => ("ArrowDown", "ArrowDown", 40, 0),
                Some("Home") => ("Home", "Home", 36, 0),
                Some("End") => ("End", "End", 35, 0),
                Some("ShiftArrowDown") => ("ArrowDown", "ArrowDown", 40, 8),
                Some("ShiftArrowUp") => ("ArrowUp", "ArrowUp", 38, 8),
                Some("CtrlA") => ("a", "KeyA", 65, 2),
                Some("MetaA") => ("a", "KeyA", 65, 4),
                Some("c") => ("c", "KeyC", 67, 0),
                _ => return Err("unsupported browser keyboard request".into()),
            };
            for kind in ["keyDown", "keyUp"] {
                let mut payload = json!({"type":kind,"key":key,"code":code,"windowsVirtualKeyCode":native_code,"nativeVirtualKeyCode":native_code,"modifiers":modifiers});
                // Chromium's native Enter activation follows keypress. Supplying
                // only virtual key codes emits keydown/up but no character event.
                if kind == "keyDown" && key == "Enter" {
                    payload["text"] = json!("\r");
                    payload["unmodifiedText"] = json!("\r");
                }
                socket.call("Input.dispatchKeyEvent", payload)?;
            }
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testKey"}),
            )?;
        }
        // Per-character trusted keyboard input, with no intentional inter-key
        // delay. Unlike insertText this exercises the browser's native caret.
        if dom.contains("data-test-keys=") {
            key_requests += 1;
            if key_requests > 64 {
                return Err("browser input request budget".into());
            }
            let request = socket.call("Runtime.evaluate", json!({"expression":"document.documentElement.dataset.testKeys","returnByValue":true}))?;
            let text = request["result"]["value"].as_str().ok_or("typed keys")?;
            if text.is_empty() || text.len() > 128 || !text.bytes().all(|b| b.is_ascii_lowercase())
            {
                return Err("typed keys bounds (1..128 lowercase ASCII letters)".into());
            }
            for letter in text.chars() {
                let upper = letter.to_ascii_uppercase();
                let key = letter.to_string();
                let code = format!("Key{upper}");
                let native = upper as u32;
                socket.call("Input.dispatchKeyEvent", json!({"type":"keyDown","key":key,"code":code,"text":key,"unmodifiedText":key,"windowsVirtualKeyCode":native,"nativeVirtualKeyCode":native}))?;
                socket.call("Input.dispatchKeyEvent", json!({"type":"keyUp","key":key,"code":code,"windowsVirtualKeyCode":native,"nativeVirtualKeyCode":native}))?;
            }
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testKeys"}),
            )?;
        }
        if dom.contains("data-test-type=") {
            key_requests += 1;
            if key_requests > 64 {
                return Err("browser input request budget".into());
            }
            let request = socket.call("Runtime.evaluate", json!({"expression":"document.documentElement.dataset.testType","returnByValue":true}))?;
            let text = request["result"]["value"].as_str().ok_or("typed text")?;
            if text.len() > 4096 {
                return Err("typed text bounds".into());
            }
            socket.call("Input.insertText", json!({"text":text}))?;
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testType"}),
            )?;
        }
        if dom.contains("data-test-touch=") {
            key_requests += 1;
            if key_requests > 64 {
                return Err("browser touch request budget".into());
            }
            let request=socket.call("Runtime.evaluate",json!({"expression":"JSON.parse(document.documentElement.dataset.testTouch)","returnByValue":true}))?;
            let p = &request["result"]["value"];
            let (Some(x), Some(y), Some(dy)) = (p["x"].as_f64(), p["y"].as_f64(), p["dy"].as_f64())
            else {
                return Err("touch coordinates".into());
            };
            if !x.is_finite()
                || !y.is_finite()
                || !dy.is_finite()
                || !(0.0..=10000.0).contains(&x)
                || !(0.0..=10000.0).contains(&y)
                || dy.abs() > 300.0
                || !(0.0..=10000.0).contains(&(y + dy))
            {
                return Err("touch bounds".into());
            }
            socket.call(
                "Emulation.setTouchEmulationEnabled",
                json!({"enabled":true,"maxTouchPoints":1}),
            )?;
            socket.call(
                "Input.dispatchTouchEvent",
                json!({"type":"touchStart","touchPoints":[{"x":x,"y":y,"id":1}]}),
            )?;
            if dy != 0.0 {
                for step in 1..=10 {
                    socket.call("Input.dispatchTouchEvent",json!({"type":"touchMove","touchPoints":[{"x":x,"y":y+dy*f64::from(step)/10.0,"id":1}]}))?;
                    thread::sleep(Duration::from_millis(16));
                }
            }
            socket.call(
                "Input.dispatchTouchEvent",
                json!({"type":"touchEnd","touchPoints":[]}),
            )?;
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testTouch"}),
            )?;
        }
        if dom.contains("data-test-pointer=") {
            key_requests += 1;
            if key_requests > 64 {
                return Err("browser input request budget".into());
            }
            let request=socket.call("Runtime.evaluate",json!({"expression":"JSON.parse(document.documentElement.dataset.testPointer)","returnByValue":true}))?;
            let p = &request["result"]["value"];
            let kind = match p["kind"].as_str() {
                Some("down") => "mousePressed",
                Some("move") => "mouseMoved",
                Some("up") => "mouseReleased",
                _ => return Err("unsupported pointer request".into()),
            };
            for axis in ["x", "y"] {
                if !p[axis]
                    .as_f64()
                    .is_some_and(|n| n.is_finite() && (0.0..=10000.0).contains(&n))
                {
                    return Err("pointer bounds".into());
                }
            }
            socket.call("Input.dispatchMouseEvent",json!({"type":kind,"x":p["x"],"y":p["y"],"button":"left","buttons":if kind=="mouseReleased"{0}else{1},"clickCount":1}))?;
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testPointer"}),
            )?;
        }
        if dom.contains("data-test-click=") {
            key_requests += 1;
            if key_requests > 64 {
                return Err("browser input request budget".into());
            }
            let request = socket.call("Runtime.evaluate", json!({"expression":"JSON.parse(document.documentElement.dataset.testClick)","returnByValue":true}))?;
            let position = request["result"]["value"]
                .as_array()
                .ok_or("pointer position")?;
            if position.len() != 2
                || position.iter().any(|n| {
                    !n.as_f64()
                        .is_some_and(|n| n.is_finite() && (0.0..=10000.0).contains(&n))
                })
            {
                return Err("pointer position bounds".into());
            }
            for kind in ["mousePressed", "mouseReleased"] {
                socket.call("Input.dispatchMouseEvent", json!({"type":kind,"x":position[0],"y":position[1],"button":"left","clickCount":1}))?;
            }
            socket.call(
                "Runtime.evaluate",
                json!({"expression":"delete document.documentElement.dataset.testClick"}),
            )?;
        }
        if start.elapsed() > Duration::from_secs(45) {
            // The provider fixture deliberately disables capture. Keep a
            // failing page containing private data out of its artifacts too.
            if !picker {
                fs::write(root.join("result.html"), &dom)?;
            }
            return Err("browser test wall-clock timeout".into());
        }
        thread::sleep(Duration::from_millis(25));
    };
    if capture {
        let result = socket.call(
            "Page.captureScreenshot",
            json!({"format":"png","captureBeyondViewport":true}),
        )?;
        fs::write(
            root.join("graph.png"),
            base64(result["data"].as_str().ok_or("missing screenshot")?)?,
        )?;
    }
    if picker
        && (!observe_network || dom.contains("data-transfer-start="))
        && dom.contains("data-test-result=\"pass\"")
    {
        let bounds=socket.call("Runtime.evaluate",json!({"expression":"[+document.documentElement.dataset.transferStart,+document.documentElement.dataset.transferEnd]","returnByValue":true}))?;
        let times = &bounds["result"]["value"];
        if observe_network {
            let end = times[1].as_f64().ok_or("missing activation timestamp")?;
            let methods = socket
                .network
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|r| r["start"].as_f64().is_some_and(|t| t >= end))
                .map(|r| r["method"].as_str().unwrap_or_default())
                .collect::<Vec<_>>();
            if methods != ["POST"]
                && methods != ["OPTIONS", "POST"]
                && methods != ["POST", "OPTIONS"]
            {
                return Err("unexpected combined request count".into());
            }
        }
        if !selection_quiet(
            socket.network.as_deref().unwrap_or_default(),
            times[0].as_f64().unwrap_or_default(),
            times[1].as_f64().unwrap_or_default(),
        ) {
            return Err("unexpected request before trusted upload or missing observation".into());
        }
    }
    if observe_network && let Some(network) = socket.network {
        fs::write(
            root.join("network.json"),
            serde_json::to_vec_pretty(&network)?,
        )?;
    }
    if let Some(effects) = socket.effects {
        fs::write(
            root.join("effects.json"),
            serde_json::to_vec_pretty(&effects)?,
        )?;
    }
    Ok(dom)
}

#[cfg(test)]
mod framing_tests {
    use super::*;

    #[test]
    fn transfer_evidence_drops_private_values_and_counts_unfinished_assets() {
        let base = "https://127.0.0.1:1234/";
        for suffix in ["staging/private?private", "helper?private", "helper"] {
            let e = transfer_start(
                base,
                &json!({"wallTime":1.5,"request":{"method":"GET","url":format!("{base}{suffix}"),"headers":{"private":1}},"redirectResponse":{"url":"private"}}),
            );
            assert!(!e.to_string().contains("private"));
            assert!(!selection_quiet(std::slice::from_ref(&e), 1000., 2000.));
            assert!(selection_quiet(&[e], 1550., 2000.));
        }
    }
    #[test]
    fn only_the_observed_navigation_error_is_retryable() {
        assert!(evaluation_navigated(
            r#"{"code":-32000,"message":"Inspected target navigated or closed"}"#
        ));
        for error in [
            r#"{"code":-32000,"message":"Cannot access target"}"#,
            r#"{"code":-32601,"message":"Inspected target navigated or closed"}"#,
            "Inspected target navigated or closed",
            "socket closed",
        ] {
            assert!(!evaluation_navigated(error));
        }
    }

    #[test]
    fn payload_of_127_bytes_uses_only_the_sixteen_bit_length() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let expected = "x".repeat(125);
        let payload = serde_json::to_vec(&expected).unwrap();
        assert_eq!(payload.len(), 127);
        let server = thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            connection
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut header = Vec::new();
            let mut byte = [0];
            while !header.ends_with(b"\r\n\r\n") {
                connection.read_exact(&mut byte).unwrap();
                header.push(byte[0]);
                assert!(header.len() < 8192);
            }
            connection
                .write_all(b"HTTP/1.1 101 Switching Protocols\r\n\r\n")
                .unwrap();
            connection.write_all(&[0x81, 126, 0, 127]).unwrap();
            connection.write_all(&payload).unwrap();
        });
        let mut socket = Socket::connect(&format!("ws://{address}/test")).unwrap();
        assert_eq!(socket.receive().unwrap(), json!(expected));
        server.join().unwrap();
    }
}
