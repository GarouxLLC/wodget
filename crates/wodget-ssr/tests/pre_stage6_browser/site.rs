//! Exercise the prerendered site built by CI with both complete runtime pairs.
//! Repackage only the local executable artifacts in memory. Leave the site
//! output and the provider, compiler, host script and initial document intact.
use super::*;

type Routes = BTreeMap<String, (String, Vec<u8>)>;

fn assets(site: &Path, dir: &str, routes: &mut Routes) {
    for entry in fs::read_dir(site.join(dir)).unwrap() {
        let entry = entry.unwrap();
        let name = format!("{dir}/{}", entry.file_name().to_str().unwrap());
        let ty = entry.file_type().unwrap();
        if ty.is_dir() {
            assets(site, &name, routes);
            continue;
        }
        if !ty.is_file() {
            continue;
        }
        let mime = match name.rsplit('.').next().unwrap() {
            "css" => "text/css",
            "mjs" | "js" => "application/javascript",
            "wasm" => "application/wasm",
            "svg" => "image/svg+xml",
            "ttf" => "font/ttf",
            "woff2" => "font/woff2",
            _ => "application/octet-stream",
        };
        routes.insert(
            format!("/{name}"),
            (mime.into(), fs::read(entry.path()).unwrap()),
        );
    }
}

fn open(profile: usize, dir: &Path) -> (StaticServer, BrowserSession) {
    let site = repo_root().join("target/ci-site");
    let app = site.join("app");
    let read = |name: &str| fs::read_to_string(app.join(name)).unwrap();
    let manifest_json = read("manifest.json");
    let mut bundle = wodget::wasm::WasmBundle {
        manifest: serde_json::from_str(&manifest_json).unwrap(),
        manifest_json,
        app_css: read("app.css"),
        dom_shell_mjs: read("dom-shell.mjs"),
        index_html: None,
        app_wir: None,
        binary_files: BTreeMap::from([(
            "actor-0.wir".into(),
            fs::read(app.join("actor-0.wir")).unwrap(),
        )]),
        extra_text_files: BTreeMap::from([("stream-swap.mjs".into(), read("stream-swap.mjs"))]),
        // No compilation or provider admission is performed by runtime
        // attachment. Use no extra policy grants or plans for the fixture.
        broker_policy: fetch_boundary_checked::effect_plan::Policy {
            declared: vec![],
            approved: vec![],
        },
        broker_plans: vec![],
        // The deployed site omits build-time diagnostics. This in-memory
        // timing fixture neither audits the source nor publishes a ledger.
        a11y_ledger: wodget::analysis::a11y::WcagLedger {
            schema_version: 1,
            standard: "WCAG 2.2 AA".into(),
            app_title: "Site timing fixture".into(),
            locale: "en".into(),
            document: Default::default(),
            require_wcag_aa: false,
            tier1_static: wodget::analysis::a11y::Tier1StaticReport {
                passed: false,
                violation_count: 0,
                rules: vec![],
                diagnostics: vec![],
            },
            tier2_browser: wodget::analysis::a11y::Tier2BrowserReport::not_run(),
            tier3_human_review: Default::default(),
        },
        warnings: vec![],
    };
    if profile == 0 {
        bundle.attach_runtime_dir(dir)
    } else {
        bundle.attach_staged_ssr(dir, true)
    }
    .unwrap();
    let mut routes = Routes::new();
    add_bundle_routes(&mut routes, &bundle);
    let mut all = Routes::new();
    for (path, entry) in routes {
        let base = if path.ends_with(".wasm") {
            "runtime"
        } else {
            "app"
        };
        all.insert(format!("/{base}{path}"), entry);
    }
    for dir in ["assets", "app/assets", "host"] {
        assets(&site, dir, &mut all);
    }
    for (file, mime) in [
        ("index.html", "text/html"),
        ("host.js", "application/javascript"),
        ("search-index.json", "application/json"),
    ] {
        all.insert(
            format!("/{file}"),
            (mime.into(), fs::read(site.join(file)).unwrap()),
        );
    }
    let server = StaticServer::start(all);
    let browser = BrowserSession::launch();
    (server, browser)
}

// Page setup observes the existing host completion signal. Do not replace
// its setter, inject a framework or bypass the page's CSP.
const READY: &str = include_str!("site_ready.mjs");

// Keep the launch and first-navigation order diagnostic outside the gate.
#[test]
#[ignore = "fresh Chromium processes and target/ci-site"]
fn site_cold_intervals() {
    let dirs = [stage_runtime_dir(), candidate_runtime()];
    for (launch, visit) in [(0, 0), (1, 1), (0, 1), (1, 0)] {
        let mut mounts = [launch, 1 - launch].map(|k| open(k, &dirs[k]));
        for k in [visit, 1 - visit] {
            let (server, browser) = &mut mounts[k ^ launch];
            let start = Instant::now();
            browser.navigate(&format!("{}/index.html", server.base_url));
            let navigation = start.elapsed().as_millis();
            let v = browser.cdp.eval_promise(READY).unwrap();
            let observed = start.elapsed().as_millis();
            assert_eq!(v["ok"], true, "{v}");
            assert_eq!(v["hydrated"], true, "{v}");
            assert_eq!(v["fallback"], false, "{v}");
            let timing = browser
                .cdp
                .eval_promise(include_str!("site_intervals.mjs"))
                .unwrap();
            println!(
                "cold site launch={launch} visit={visit} profile={k} nav={navigation} observed={observed} ready={} {timing}",
                v["ms"]
            );
            // Match the cold transfer observation between navigations.
            browser.cdp.eval_promise(super::measure::GZIP).unwrap();
        }
    }
}

#[test]
#[ignore = "requires target/ci-site, local release runtimes and Chromium"]
fn paired_site() {
    let mut mounts = [open(0, &stage_runtime_dir()), open(1, &candidate_runtime())];
    let mut samples = [Vec::new(), Vec::new()];
    let mut peaks = [0, 0];
    let mut cold = [0; 2];
    for i in 0..100 {
        let mut pair = [Value::Null, Value::Null];
        for k in [i % 2, 1 - i % 2] {
            let (server, browser) = &mut mounts[k];
            browser.navigate(&format!("{}/index.html", server.base_url));
            let v = browser
                .cdp
                .eval_promise(READY)
                .unwrap_or_else(|err| panic!("site profile={k}: {err:?}"));
            if i == 0 {
                // Collect resource intervals only after the observed sample
                // and before gzip accounting fetches these routes again.
                let timing = browser
                    .cdp
                    .eval_promise(include_str!("site_intervals.mjs"))
                    .unwrap();
                let gzip = browser.cdp.eval_promise(super::measure::GZIP).unwrap();
                cold[k] = gzip[0].as_u64().unwrap();
                println!("site profile={k} first={v} gzip={gzip} timing={timing}");
            }
            assert_eq!(v["ok"], true, "{v}");
            assert_eq!(v["hydrated"], true, "{v}");
            assert_eq!(v["fallback"], false, "{v}");
            for key in ["faults", "terminal"] {
                assert_eq!(v[key], 0, "{v}");
            }
            peaks[k] = peaks[k].max(v["memory"].as_u64().unwrap());
            samples[k].push(v["ms"].as_f64().unwrap());
            pair[k] = v;
        }
        for key in ["frames", "patches"] {
            assert_eq!(pair[0][key], pair[1][key], "{pair:?}");
        }
    }
    for (k, times) in samples.iter_mut().enumerate() {
        times.sort_by(f64::total_cmp);
        println!(
            "site profile={k} navigation to observed host ready ms={:.3}/{:.3} peak={}",
            times[49], times[94], peaks[k]
        );
    }
    let mut gates = Gates::default();
    gates.cold("site", cold);
    gates.memory("site", peaks);
    gates.mount("site navigation", &samples);
    gates.finish();
}
