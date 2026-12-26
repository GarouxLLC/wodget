//! Deterministic compiler/broker checks + real headless Chromium CDP end-to-end
//! verification for the content-heavy **Northridge Field & Studio** e-commerce
//! storefront (`examples/ecommerce-store/`).

use serde_json::{Value, json};
use std::{
    env, fs,
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    check::Policy,
    source_files,
    wasm::{WasmEmitOptions, compile_wasm_linked},
    web::{ApplicationBase, profile::Profile},
};

#[test]
fn ecommerce_store_compiles_to_wasm_with_zero_app_js_and_least_privilege_broker() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let entry = repo_root.join("examples/ecommerce-store/app.wodget");
    let policy_path = repo_root.join("examples/ecommerce-store/policy.json");
    let policy = Policy::from_json(&fs::read_to_string(&policy_path).expect("read policy"))
        .expect("parse policy");

    let bundle = thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let linked = source_files::load(&entry, None).expect("load linked modules");
            compile_wasm_linked(
                &linked,
                &policy,
                Profile::Legacy,
                None,
                &WasmEmitOptions {
                    base: ApplicationBase::default(),
                    ..WasmEmitOptions::default()
                },
            )
            .expect("compile ecommerce store to WASM")
        })
        .expect("spawn compile thread")
        .join()
        .expect("compile thread panicked");

    assert!(
        !bundle.manifest.ses_required,
        "WASM target must not require SES"
    );
    assert_eq!(bundle.manifest.runtime_profile, "core");
    assert_eq!(bundle.manifest.actor_count, 4);
    assert_eq!(
        bundle.manifest.actor_names,
        vec![
            "header_bar",
            "catalog_store",
            "editorial_hub",
            "cart_drawer"
        ]
    );
    assert!(!bundle.manifest.artifacts.contains_key("app.js"));
    assert!(!bundle.manifest.artifacts.contains_key("ses.js"));
    assert!(
        bundle.total_wir_bytes() > 20_000,
        "rich storefront WIR should be non-trivial"
    );
    assert_eq!(bundle.broker_plans.len(), 5, "5 brokered JSON routes");

    // Verify per-actor least-privilege grant isolation in the emitted manifest.
    let grants_for = |actor_name: &str| -> Vec<String> {
        bundle
            .manifest
            .actor_grants
            .iter()
            .filter(|g| g.actor_name == actor_name)
            .map(|g| g.operation.clone())
            .collect()
    };
    let header_grants = grants_for("header_bar");
    let catalog_grants = grants_for("catalog_store");
    let editorial_grants = grants_for("editorial_hub");
    let cart_grants = grants_for("cart_drawer");

    assert!(
        header_grants.is_empty(),
        "header_bar must have zero network grants"
    );
    assert!(catalog_grants.contains(&"list_catalog".to_owned()));
    assert!(catalog_grants.contains(&"list_reviews".to_owned()));
    assert!(catalog_grants.contains(&"submit_review".to_owned()));
    assert!(!catalog_grants.contains(&"place_order".to_owned()));
    assert!(editorial_grants.contains(&"subscribe_newsletter".to_owned()));
    assert!(!editorial_grants.contains(&"place_order".to_owned()));
    assert!(cart_grants.contains(&"place_order".to_owned()));
    assert!(!cart_grants.contains(&"submit_review".to_owned()));
}

#[test]
#[ignore = "real headless Chromium CDP verification"]
fn ecommerce_store_real_browser_e2e_and_screenshots() {
    let target_url =
        env::var("ECOMMERCE_URL").unwrap_or_else(|_| "http://127.0.0.1:8788/".to_owned());
    let shot_dir = env::var("ECOMMERCE_SHOT_DIR").ok().map(PathBuf::from);

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let profile_dir = env::temp_dir().join(format!("wodget-ecom-cdp-{unique}"));
    fs::create_dir_all(&profile_dir).expect("create temp chrome profile");

    let mut chrome = Command::new(find_browser())
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--remote-debugging-port=0",
            "--window-size=1440,960",
            &format!("--user-data-dir={}", profile_dir.display()),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("launch headless Chrome");

    let active_port = profile_dir.join("DevToolsActivePort");
    let run_res = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut cdp = CdpClient::connect_when_ready(&active_port, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Page.enable", json!({}))?;
        cdp.call(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": 1440,
                "height": 960,
                "deviceScaleFactor": 1,
                "mobile": false
            }),
        )?;

        let t0 = Instant::now();
        cdp.call("Page.navigate", json!({ "url": target_url }))?;

        // 1. Wait for all 32 catalog instruments to load from /api/catalog via WASM broker.
        wait_until(
            &mut cdp,
            "document.body && document.body.innerText.includes('Showing 12 of 32 instruments') && document.querySelectorAll('.product-card').length === 12",
            "expected 12 of 32 product cards to render",
        )?;
        let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let dom_nodes = cdp
            .eval_json("document.querySelectorAll('*').length")?
            .as_u64()
            .unwrap_or(0);
        let svg_count = cdp
            .eval_json("document.querySelectorAll('svg').length")?
            .as_u64()
            .unwrap_or(0);
        println!(
            "Initial WASM storefront ready in {load_ms:.1} ms | DOM nodes={dom_nodes} | inline SVGs={svg_count}"
        );

        if let Some(dir) = &shot_dir {
            save_screenshot(&mut cdp, &dir.join("ecommerce-store-hero.png"))?;
        }

        // Scroll slightly to capture the faceted catalog grid cleanly too.
        if let Some(dir) = &shot_dir {
            cdp.eval_json("window.scrollTo(0, 620)")?;
            thread::sleep(Duration::from_millis(120));
            save_screenshot(&mut cdp, &dir.join("ecommerce-store-catalog.png"))?;
            cdp.eval_json("window.scrollTo(0, 0)")?;
        }

        // 2. Faceted category filter ("Field Optics" -> 6 instruments) + Reset.
        cdp.eval_json(
            "(() => { const b = [...document.querySelectorAll('.facet-btn')].find(el => el.textContent.includes('Field Optics')); b.click(); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Showing 6 of 6 instruments') && document.querySelectorAll('.product-card').length === 6",
            "expected Optics filter to show 6 instruments",
        )?;
        cdp.eval_json(
            "(() => { const b = [...document.querySelectorAll('button')].find(el => el.textContent.includes('Reset All Filters')); b.click(); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Showing 12 of 32 instruments')",
            "expected filter reset to restore 32 instruments",
        )?;

        // 3. Live search ("titanium" -> 1 instrument) + clear.
        cdp.eval_json(
            "(() => { const inp = document.querySelector('.header-search input'); inp.value = 'titanium'; inp.dispatchEvent(new Event('input', { bubbles: true })); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Showing 1 of 1 instruments') && document.body.innerText.includes('Beacon Mini Titanium Pocket Lantern')",
            "expected search for 'titanium' to match Beacon Mini Titanium Pocket Lantern",
        )?;
        cdp.eval_json(
            "(() => { const inp = document.querySelector('.header-search input'); inp.value = ''; inp.dispatchEvent(new Event('input', { bubbles: true })); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Showing 12 of 32 instruments')",
            "expected clearing search to restore 32 instruments",
        )?;

        // 4. Open Product Detail Modal, switch finish, publish a brokered review, and add to bag.
        cdp.eval_json(
            "(() => { const b = [...document.querySelectorAll('button')].find(el => el.textContent.includes('Inspect Ridgepack 28L')); b.click(); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('.product-modal') !== null && document.body.innerText.includes('Verified Field Reviews (2)')",
            "expected Product Detail modal for Ridgepack 28L with 2 initial reviews",
        )?;
        cdp.eval_json(
            "(() => { const b = [...document.querySelectorAll('.variant-pill')].find(el => el.textContent.trim() === 'Obsidian Slate'); b.click(); return true; })()",
        )?;
        cdp.eval_json(
            "(() => { const b = document.querySelector('.product-modal .qty-stepper button[aria-label=\"Increase quantity\"]'); b.click(); return true; })()",
        )?;
        cdp.eval_json(
            r#"(() => {
                const f = document.querySelector('.review-form');
                const setVal = (sel, v) => { const el = f.querySelector(sel); el.value = v; el.dispatchEvent(new Event('input', { bubbles: true })); };
                setVal('input[placeholder*="Elena"]', 'Alex Rivera');
                setVal('input[placeholder*="Concise"]', 'Zero leaks on Cascade ridge');
                setVal('textarea', 'Carried 12 kg in steady sleet with dry electronics and zero shoulder pinch.');
                [...f.querySelectorAll('button')].find(b => b.textContent.includes('Publish Review')).click();
                return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Zero leaks on Cascade ridge') && document.body.innerText.includes('Verified Field Reviews (3)')",
            "expected newly published brokered review to invalidate list_reviews and appear immediately",
        )?;
        if let Some(dir) = &shot_dir {
            save_screenshot(&mut cdp, &dir.join("ecommerce-store-pdp.png"))?;
        }

        // Click "Add to Bag — $490" -> closes PDP modal and opens Cart Drawer!
        cdp.eval_json(
            "(() => { const b = [...document.querySelectorAll('.product-modal button')].find(el => el.textContent.includes('Add to Bag')); b.click(); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('.cart-drawer') !== null && document.body.innerText.includes('Obsidian Slate') && document.body.innerText.includes('Shopping Bag (3)')",
            "expected Cart Drawer to open with 3 items total (1 initial Pine Ripstop + 2 Obsidian Slate)",
        )?;

        // 5. Apply promo code NORTH15 and place synthetic brokered checkout order.
        cdp.eval_json(
            r#"(() => {
                const inp = document.querySelector('.promo-row input');
                inp.value = 'NORTH15';
                inp.dispatchEvent(new Event('input', { bubbles: true }));
                document.querySelector('.promo-row button').click();
                return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Applied NORTH15') && document.body.innerText.includes('Promo (NORTH15)')",
            "expected NORTH15 promo code discount to apply",
        )?;
        if let Some(dir) = &shot_dir {
            save_screenshot(&mut cdp, &dir.join("ecommerce-store-cart.png"))?;
        }
        cdp.eval_json(
            "(() => { const b = [...document.querySelectorAll('.cart-drawer button')].find(el => el.textContent.includes('Place Synthetic Order')); b.click(); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('ORD-2026-1001') && document.body.innerText.includes('Confirmed (Synthetic Local Dispatch)')",
            "expected brokered synthetic checkout order confirmation ORD-2026-1001",
        )?;
        cdp.eval_json(
            "(() => { document.querySelector('.cart-drawer .modal-close').click(); return true; })()",
        )?;

        // 6. Test Buying Guides tab, Comparison Matrix tab, FAQ accordion, and Newsletter mutation.
        cdp.eval_json(
            "(() => { const b = [...document.querySelectorAll('.tab-btn')].find(el => el.textContent.includes('02 · ED Glass')); b.click(); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Why Argon Purging Beats Dry Nitrogen')",
            "expected Optics Buying Guide article to render",
        )?;
        cdp.eval_json(
            "(() => { const b = [...document.querySelectorAll('.tab-btn')].find(el => el.textContent.trim() === 'Optics'); b.click(); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('.compare-table').innerText.includes('Horizon 8×32 ED Field Binocular')",
            "expected Optics comparison matrix rows",
        )?;
        cdp.eval_json(
            r#"(() => {
                const card = document.querySelector('.newsletter-card');
                const inp = card.querySelector('input[type="email"]');
                inp.value = 'reader@example.local';
                inp.dispatchEvent(new Event('input', { bubbles: true }));
                card.querySelector('button').click();
                return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Subscribed reader@example.local')",
            "expected brokered newsletter subscription receipt",
        )?;

        if !cdp.console_errors.is_empty() {
            return Err(format!("browser console errors: {:?}", cdp.console_errors).into());
        }
        println!("ALL E-COMMERCE E2E FLOWS PASSED WITH 0 CONSOLE ERRORS.");
        Ok(())
    })();

    let _ = chrome.kill();
    let _ = chrome.wait();
    let _ = fs::remove_dir_all(&profile_dir);

    if let Err(err) = run_res {
        panic!("real browser e-commerce e2e failed: {err}");
    }
}

fn wait_until(
    cdp: &mut CdpClient,
    expr: &str,
    msg: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    loop {
        if cdp.eval_json(expr)?.as_bool() == Some(true) {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(6) {
            let diag = cdp
                .eval_json(
                    "({ modal: !!document.querySelector('.product-modal'), modalText: document.querySelector('.product-modal')?.innerText?.slice(0, 500) || null, drawer: !!document.querySelector('.cart-drawer'), headText: document.body ? document.body.innerText.slice(0, 300) : '' })",
                )
                .unwrap_or(Value::Null);
            return Err(format!(
                "{msg}; diag={diag}; console_errors={:?}",
                cdp.console_errors
            )
            .into());
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn save_screenshot(cdp: &mut CdpClient, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let shot = cdp.call(
        "Page.captureScreenshot",
        json!({ "format": "png", "captureBeyondViewport": false }),
    )?;
    let png = decode_base64(shot["data"].as_str().ok_or("missing screenshot data")?)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, png)?;
    Ok(())
}

fn find_browser() -> PathBuf {
    if let Some(path) = env::var_os("BROWSER_BIN") {
        return PathBuf::from(path);
    }
    for candidate in [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        "/usr/bin/chromium",
        "/usr/bin/google-chrome",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return p;
        }
    }
    panic!("Set BROWSER_BIN to a Chromium executable.");
}

struct CdpClient {
    stream: TcpStream,
    next_id: u64,
    console_errors: Vec<String>,
}

impl CdpClient {
    fn connect_when_ready(
        active_port_file: &Path,
        timeout: Duration,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let start = Instant::now();
        loop {
            if start.elapsed() > timeout {
                return Err("timed out waiting for Chromium DevToolsActivePort".into());
            }
            if let Ok(text) = fs::read_to_string(active_port_file)
                && let Some(port) = text.lines().next().and_then(|l| l.parse::<u16>().ok())
                && let Ok(targets) = Self::list_targets(port)
                && let Some(ws_url) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                return Self::connect_ws(ws_url);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn list_targets(port: u16) -> Result<Value, Box<dyn std::error::Error>> {
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        write!(
            stream,
            "GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
            if header.len() > 8192 {
                return Err("debugger headers too large".into());
            }
        }
        let header_str = String::from_utf8(header)?;
        let length: usize = header_str
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .ok_or("missing debugger content-length")?
            .1
            .trim()
            .parse()?;
        if length > 1_000_000 {
            return Err("debugger targets too large".into());
        }
        let mut body = vec![0u8; length];
        stream.read_exact(&mut body)?;
        Ok(serde_json::from_slice(&body)?)
    }

    fn connect_ws(url: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let rest = url
            .strip_prefix("ws://127.0.0.1:")
            .ok_or("non-loopback debugger URL")?;
        let (port_str, path) = rest.split_once('/').ok_or("invalid debugger URL")?;
        let port: u16 = port_str.parse()?;
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
            if header.len() > 8192 {
                return Err("websocket handshake too large".into());
            }
        }
        if !header.starts_with(b"HTTP/1.1 101 ") {
            return Err("websocket upgrade rejected".into());
        }
        Ok(Self {
            stream,
            next_id: 0,
            console_errors: Vec::new(),
        })
    }

    fn send_frame(&mut self, payload: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        let mut header = vec![0x81];
        if payload.len() < 126 {
            header.push(0x80 | payload.len() as u8);
        } else if payload.len() <= 65_535 {
            header.push(0x80 | 126);
            header.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        let mask = [0x13, 0x47, 0x29, 0x81];
        header.extend_from_slice(&mask);
        self.stream.write_all(&header)?;
        let masked: Vec<u8> = payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        self.stream.write_all(&masked)?;
        Ok(())
    }

    fn recv_frame(&mut self) -> Result<Value, Box<dyn std::error::Error>> {
        let mut message = Vec::new();
        loop {
            let mut h = [0u8; 2];
            self.stream.read_exact(&mut h)?;
            let mut len = (h[1] & 0x7f) as u64;
            if len == 126 {
                let mut b = [0u8; 2];
                self.stream.read_exact(&mut b)?;
                len = u16::from_be_bytes(b) as u64;
            } else if len == 127 {
                let mut b = [0u8; 8];
                self.stream.read_exact(&mut b)?;
                len = u64::from_be_bytes(b);
            }
            if len > 16_000_000 {
                return Err("CDP frame exceeds 16 MiB".into());
            }
            let mut body = vec![0u8; len as usize];
            self.stream.read_exact(&mut body)?;
            let opcode = h[0] & 0x0f;
            if opcode == 8 {
                return Err("CDP socket closed".into());
            }
            if !matches!(opcode, 0 | 1) {
                continue;
            }
            message.extend_from_slice(&body);
            if h[0] & 0x80 != 0 {
                return Ok(serde_json::from_slice(&message)?);
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn std::error::Error>> {
        self.next_id += 1;
        let id = self.next_id;
        let wire = serde_json::to_vec(&json!({ "id": id, "method": method, "params": params }))?;
        self.send_frame(&wire)?;
        loop {
            let msg = self.recv_frame()?;
            if msg["id"] == id {
                if !msg["error"].is_null() {
                    return Err(format!("CDP {method} error: {}", msg["error"]).into());
                }
                return Ok(msg["result"].clone());
            }
            if msg["method"] == "Runtime.exceptionThrown" {
                self.console_errors
                    .push(format!("exceptionThrown: {}", msg["params"]));
            } else if msg["method"] == "Runtime.consoleAPICalled"
                && msg["params"]["type"] == "error"
            {
                self.console_errors
                    .push(format!("console.error: {}", msg["params"]["args"]));
            }
        }
    }

    fn eval_json(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(format!("JS exception in `{expr}`: {}", res["exceptionDetails"]).into());
        }
        Ok(res["result"]["value"].clone())
    }
}

fn decode_base64(input: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    for c in input.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\r' | b'\n' => continue,
            _ => return Err("invalid base64 byte".into()),
        };
        bits = (bits << 6) | u32::from(v);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Ok(out)
}
