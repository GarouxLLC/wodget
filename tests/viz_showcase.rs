//! Deterministic compiler/broker checks + real headless Chromium CDP end-to-end
//! verification for all three Wodget Pure-WASM visualization studios:
//! - `examples/viz-d3/`     (`/d3/`)
//! - `examples/viz-plotly/` (`/plotly/`)
//! - `examples/viz-sankey/` (`/sankey/`)

use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    check::Policy,
    source_files,
    wasm::{WasmBundle, WasmEmitOptions, compile_wasm_linked},
    web::{ApplicationBase, profile::Profile},
};

const STRICT_WASM_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

struct CompiledApp {
    bundle: WasmBundle,
    wasm_ms: f64,
    classic_ms: f64,
    classic_app_js: usize,
    classic_ses_js: usize,
}

fn compile_viz_app(rel_dir: &str, base_path: &str) -> CompiledApp {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let entry = repo_root.join(rel_dir).join("app.wodget");
    let policy_path = repo_root.join(rel_dir).join("policy.json");
    let policy = Policy::from_json(&fs::read_to_string(&policy_path).expect("read policy"))
        .expect("parse policy");
    let base = ApplicationBase::parse(base_path).expect("parse application base");

    thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let t_wasm = Instant::now();
            let linked = source_files::load(&entry, None).expect("load linked modules");
            let bundle = compile_wasm_linked(
                &linked,
                &policy,
                Profile::Legacy,
                None,
                &WasmEmitOptions {
                    base: base.clone(),
                    ..WasmEmitOptions::default()
                },
            )
            .expect("compile viz app to WASM");
            let wasm_ms = t_wasm.elapsed().as_secs_f64() * 1000.0;

            let t_classic = Instant::now();
            let classic = linked
                .check_profile(&policy, Profile::Legacy)
                .map(|checked| wodget::web::emit_at(&checked, &base))
                .expect("compile classic baseline");
            let classic_ms = t_classic.elapsed().as_secs_f64() * 1000.0;
            let classic_app_js = classic.files.get("app.js").map_or(0, String::len);
            let classic_ses_js = classic.files.get("ses.js").map_or(0, String::len);

            CompiledApp {
                bundle,
                wasm_ms,
                classic_ms,
                classic_app_js,
                classic_ses_js,
            }
        })
        .expect("spawn compile thread")
        .join()
        .expect("compile thread panicked")
}

fn grants_for(bundle: &WasmBundle, actor_name: &str) -> Vec<String> {
    bundle
        .manifest
        .actor_grants
        .iter()
        .filter(|g| g.actor_name == actor_name)
        .map(|g| g.operation.clone())
        .collect()
}

fn assert_common_wasm_invariants(app: &CompiledApp, base_path: &str, expected_actors: &[&str]) {
    let bundle = &app.bundle;
    assert!(
        !bundle.manifest.ses_required,
        "WASM target must not require SES"
    );
    assert_eq!(bundle.manifest.runtime_profile, "core");
    assert_eq!(bundle.manifest.actor_count, expected_actors.len());
    assert_eq!(bundle.manifest.actor_names, expected_actors);
    assert!(!bundle.manifest.artifacts.contains_key("app.js"));
    assert!(!bundle.manifest.artifacts.contains_key("ses.js"));
    assert!(
        bundle.total_wir_bytes() > 10_000,
        "compiled WIR should be non-trivial"
    );
    assert!(
        app.classic_app_js > 0 && app.classic_ses_js > 0,
        "classic baseline should emit non-empty app.js and ses.js"
    );
    let html = bundle.index_html.as_deref().expect("standalone index.html");
    assert!(html.contains(&format!("href=\"{base_path}app.css\"")));
    assert!(html.contains(&format!("src=\"{base_path}dom-shell.mjs\"")));
    assert!(html.contains(&format!(
        "data-wodget-manifest=\"{base_path}manifest.json\""
    )));
}

#[test]
fn viz_d3_compiles_to_wasm_with_zero_app_js_and_least_privilege_broker() {
    let app = compile_viz_app("examples/viz-d3", "/d3/");
    assert_common_wasm_invariants(&app, "/d3/", &["nav_bar", "d3_canvas", "inspector_panel"]);
    assert_eq!(app.bundle.broker_plans.len(), 1, "1 brokered JSON route");

    assert!(
        grants_for(&app.bundle, "nav_bar").is_empty(),
        "nav_bar must have zero network grants"
    );
    assert_eq!(
        grants_for(&app.bundle, "d3_canvas"),
        vec!["load_d3_dataset"]
    );
    assert_eq!(
        grants_for(&app.bundle, "inspector_panel"),
        vec!["load_d3_dataset"]
    );
}

#[test]
fn viz_plotly_compiles_to_wasm_with_zero_app_js_and_least_privilege_broker() {
    let app = compile_viz_app("examples/viz-plotly", "/plotly/");
    assert_common_wasm_invariants(
        &app,
        "/plotly/",
        &["plotly_header", "trace_inspector", "plotly_studio"],
    );
    assert_eq!(app.bundle.broker_plans.len(), 1, "1 brokered JSON route");

    assert!(
        grants_for(&app.bundle, "plotly_header").is_empty(),
        "plotly_header must have zero network grants"
    );
    assert_eq!(
        grants_for(&app.bundle, "trace_inspector"),
        vec!["load_plotly_dataset"]
    );
    assert_eq!(
        grants_for(&app.bundle, "plotly_studio"),
        vec!["load_plotly_dataset"]
    );
}

#[test]
fn viz_sankey_compiles_to_wasm_with_zero_app_js_and_least_privilege_broker() {
    let app = compile_viz_app("examples/viz-sankey", "/sankey/");
    assert_common_wasm_invariants(
        &app,
        "/sankey/",
        &["sankey_controls", "sankey_stage", "flow_inspector"],
    );
    assert_eq!(app.bundle.broker_plans.len(), 1, "1 brokered JSON route");

    for actor in ["sankey_controls", "sankey_stage", "flow_inspector"] {
        assert_eq!(grants_for(&app.bundle, actor), vec!["load_sankey"]);
    }
}

#[test]
fn viz_force_graph_compiles_with_zero_app_js_and_least_privilege_broker() {
    let app = compile_viz_app("examples/viz-force-graph", "/force/");
    assert_common_wasm_invariants(&app, "/force/", &["graph_header", "graph_workspace"]);
    assert!(app.bundle.manifest.dom_shell_features.has_force_graph);
    assert_eq!(app.bundle.broker_plans.len(), 1);
    assert!(
        grants_for(&app.bundle, "graph_header").is_empty(),
        "graph_header must hold zero network grants"
    );
    assert_eq!(
        grants_for(&app.bundle, "graph_workspace"),
        vec!["load_graph"]
    );
}

#[test]
fn viz_showcase_datasets_and_scenarios_are_valid_json() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    let d3_json: Value = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/viz-d3/dataset.json")).expect("read d3 data"),
    )
    .expect("parse d3 dataset.json");
    assert_eq!(d3_json["force_nodes"].as_array().map(Vec::len), Some(18));
    assert_eq!(d3_json["force_edges"].as_array().map(Vec::len), Some(28));

    let plotly_json: Value = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/viz-plotly/dataset.json"))
            .expect("read plotly data"),
    )
    .expect("parse plotly dataset.json");
    assert_eq!(plotly_json["candles"].as_array().map(Vec::len), Some(90));
    assert_eq!(
        plotly_json["scatter3d_points"].as_array().map(Vec::len),
        Some(30)
    );

    let sankey_json: Value = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/viz-sankey/scenarios.json"))
            .expect("read sankey scenarios"),
    )
    .expect("parse sankey scenarios.json");
    let scenarios = sankey_json["scenarios"]
        .as_object()
        .expect("scenarios object");
    for required in [
        "energy/baseline",
        "energy/clean_2035",
        "saas/baseline",
        "saas/expansion",
        "cloud/baseline",
        "cloud/ddos_mitigated",
    ] {
        assert!(
            scenarios.contains_key(required),
            "missing scenario `{required}`"
        );
    }
    assert_eq!(
        scenarios["energy/baseline"]["nodes"]
            .as_array()
            .map(Vec::len),
        Some(24)
    );
    assert_eq!(
        scenarios["energy/baseline"]["links"]
            .as_array()
            .map(Vec::len),
        Some(42)
    );
    let force_json: Value = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/viz-force-graph/datasets.json"))
            .expect("read force datasets"),
    )
    .expect("parse force datasets.json");
    let force_ds = force_json["datasets"]
        .as_object()
        .expect("force datasets object");
    assert_eq!(force_ds["mesh"]["nodes"].as_array().map(Vec::len), Some(38));
    assert_eq!(
        force_ds["citations"]["nodes"].as_array().map(Vec::len),
        Some(42)
    );
    assert_eq!(
        force_ds["supply"]["nodes"].as_array().map(Vec::len),
        Some(36)
    );
}

// =============================================================================
// Self-contained loopback showcase server for real Chromium CDP E2E tests
// =============================================================================

#[derive(Deserialize)]
struct SankeyScenarioRequest {
    #[serde(default)]
    dataset_id: String,
    #[serde(default)]
    scenario_id: String,
}

#[derive(Deserialize)]
struct ForceDatasetRequest {
    #[serde(default)]
    dataset_id: String,
}

struct EmbeddedState {
    d3: WasmBundle,
    plotly: WasmBundle,
    sankey: WasmBundle,
    force: WasmBundle,
    hub_html: String,
    actor_wasm: Vec<u8>,
    broker_wasm: Vec<u8>,
    d3_dataset_json: Vec<u8>,
    plotly_dataset_json: Vec<u8>,
    sankey_scenarios: BTreeMap<String, Vec<u8>>,
    force_datasets: BTreeMap<String, Vec<u8>>,
}

struct EmbeddedServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Drop for EmbeddedServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn load_runtime_binaries(repo_root: &Path) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let actor_candidates = [
        env::var("WODGET_ACTOR_WASM").ok().map(PathBuf::from),
        Some(repo_root.join(
            "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime_core.wasm",
        )),
        Some(repo_root.join(
            "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime.wasm",
        )),
    ];
    let broker_candidates =
        [
            env::var("WODGET_BROKER_WASM").ok().map(PathBuf::from),
            Some(repo_root.join(
                "crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm",
            )),
        ];

    let actor = actor_candidates
        .into_iter()
        .flatten()
        .find(|p| p.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing actor WASM binary"))?;
    let broker = broker_candidates
        .into_iter()
        .flatten()
        .find(|p| p.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing broker WASM binary"))?;
    Ok((fs::read(actor)?, fs::read(broker)?))
}

fn start_embedded_showcase_server() -> EmbeddedServer {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (actor_wasm, broker_wasm) =
        load_runtime_binaries(&repo_root).expect("load prebuilt WASM runtimes");

    let d3 = compile_viz_app("examples/viz-d3", "/d3/");
    let plotly = compile_viz_app("examples/viz-plotly", "/plotly/");
    let sankey = compile_viz_app("examples/viz-sankey", "/sankey/");
    let force = compile_viz_app("examples/viz-force-graph", "/force/");

    println!("=== VIZ SHOWCASE COMPILE METRICS ===");
    for (name, app) in [
        ("force", &force),
        ("d3", &d3),
        ("plotly", &plotly),
        ("sankey", &sankey),
    ] {
        println!(
            "  /{name}/: wasm={:.1} ms | wir={} B | app.css={} B | dom-shell.mjs={} B | app.js=0 B | ses.js=0 B | classic={:.1} ms (app.js={} B, ses.js={} B) | actors={} | routes={}",
            app.wasm_ms,
            app.bundle.total_wir_bytes(),
            app.bundle.app_css.len(),
            app.bundle.dom_shell_mjs.len(),
            app.classic_ms,
            app.classic_app_js,
            app.classic_ses_js,
            app.bundle.manifest.actor_count,
            app.bundle.broker_plans.len(),
        );
    }
    println!(
        "  Shared runtimes: actor_wasm={} B | fetch_broker_wasm={} B",
        actor_wasm.len(),
        broker_wasm.len()
    );

    let d3_dataset_json =
        fs::read(repo_root.join("examples/viz-d3/dataset.json")).expect("read d3 dataset");
    let plotly_dataset_json =
        fs::read(repo_root.join("examples/viz-plotly/dataset.json")).expect("read plotly dataset");
    let scenarios_raw: Value = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/viz-sankey/scenarios.json"))
            .expect("read sankey scenarios"),
    )
    .expect("parse sankey scenarios");
    let mut sankey_scenarios = BTreeMap::new();
    for (k, v) in scenarios_raw["scenarios"]
        .as_object()
        .expect("scenarios object")
    {
        sankey_scenarios.insert(
            k.clone(),
            serde_json::to_vec(v).expect("serialize scenario"),
        );
    }

    let force_raw: Value = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/viz-force-graph/datasets.json"))
            .expect("read force datasets"),
    )
    .expect("parse force datasets");
    let mut force_datasets = BTreeMap::new();
    for (k, v) in force_raw["datasets"]
        .as_object()
        .expect("force datasets object")
    {
        force_datasets.insert(
            k.clone(),
            serde_json::to_vec(v).expect("serialize force dataset"),
        );
    }

    let hub_html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Wodget Visualization Showcase</title></head><body><h1>Wodget Visualization Showcase</h1><p>0 B app.js · 0 B ses.js</p><nav><a href="/force/">Force Graph ({} B WIR)</a> <a href="/d3/">D3 Gallery ({} B WIR)</a> <a href="/plotly/">Plotly Studio ({} B WIR)</a> <a href="/sankey/">Sankey Studio ({} B WIR)</a></nav></body></html>"#,
        force.bundle.total_wir_bytes(),
        d3.bundle.total_wir_bytes(),
        plotly.bundle.total_wir_bytes(),
        sankey.bundle.total_wir_bytes()
    );

    let state = Arc::new(EmbeddedState {
        d3: d3.bundle,
        plotly: plotly.bundle,
        sankey: sankey.bundle,
        force: force.bundle,
        hub_html,
        actor_wasm,
        broker_wasm,
        d3_dataset_json,
        plotly_dataset_json,
        sankey_scenarios,
        force_datasets,
    });

    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .expect("bind loopback port");
    let local = listener.local_addr().expect("local addr");
    listener
        .set_nonblocking(true)
        .expect("nonblocking accept socket");

    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let st = Arc::clone(&state);
                    thread::spawn(move || handle_embedded_client(stream, st));
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    EmbeddedServer {
        base_url: format!("http://{local}/"),
        stop,
        handle: Some(handle),
    }
}

fn read_http_request(stream: &mut TcpStream) -> io::Result<Option<(String, String, Vec<u8>)>> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(None);
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if raw.len() > 64 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "headers too large",
            ));
        }
    }
    let head = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let path = parts
        .next()
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/")
        .to_owned();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = raw[header_end..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);
    Ok(Some((method, path, body)))
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    extra_headers: &[(&str, &str)],
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn serve_bundle_asset(
    stream: &mut TcpStream,
    bundle: &WasmBundle,
    rel: &str,
    actor_wasm: &[u8],
    broker_wasm: &[u8],
) -> io::Result<()> {
    let csp = [("Content-Security-Policy", STRICT_WASM_CSP)];
    match rel {
        "" | "index.html" => write_response(
            stream,
            "200 OK",
            "text/html; charset=utf-8",
            bundle.index_html.as_deref().unwrap_or("").as_bytes(),
            &csp,
        ),
        "dom-shell.mjs" => write_response(
            stream,
            "200 OK",
            "application/javascript; charset=utf-8",
            bundle.dom_shell_mjs.as_bytes(),
            &[],
        ),
        "manifest.json" => write_response(
            stream,
            "200 OK",
            "application/json; charset=utf-8",
            bundle.manifest_json.as_bytes(),
            &[],
        ),
        "app.css" => write_response(
            stream,
            "200 OK",
            "text/css; charset=utf-8",
            bundle.app_css.as_bytes(),
            &[],
        ),
        "app.wir" if bundle.app_wir.is_some() => write_response(
            stream,
            "200 OK",
            "application/octet-stream",
            bundle.app_wir.as_deref().unwrap_or_default(),
            &[],
        ),
        p if p.starts_with("actor-")
            && p.ends_with(".wir")
            && bundle.binary_files.contains_key(p) =>
        {
            write_response(
                stream,
                "200 OK",
                "application/octet-stream",
                &bundle.binary_files[p],
                &[],
            )
        }
        "actor_wasm_runtime.wasm" | "actor_wasm_runtime_core.wasm" => {
            write_response(stream, "200 OK", "application/wasm", actor_wasm, &[])
        }
        "fetch_broker_wasm.wasm" => {
            write_response(stream, "200 OK", "application/wasm", broker_wasm, &[])
        }
        _ => write_response(
            stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Not Found",
            &[],
        ),
    }
}

fn handle_embedded_client(mut stream: TcpStream, state: Arc<EmbeddedState>) {
    let Ok(Some((method, path, body))) = read_http_request(&mut stream) else {
        return;
    };
    let csp = [("Content-Security-Policy", STRICT_WASM_CSP)];
    let _ = match (method.as_str(), path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => write_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            state.hub_html.as_bytes(),
            &csp,
        ),
        ("GET", "/d3") => write_response(
            &mut stream,
            "302 Found",
            "text/plain; charset=utf-8",
            b"",
            &[("Location", "/d3/")],
        ),
        ("GET", "/plotly") => write_response(
            &mut stream,
            "302 Found",
            "text/plain; charset=utf-8",
            b"",
            &[("Location", "/plotly/")],
        ),
        ("GET", "/sankey") => write_response(
            &mut stream,
            "302 Found",
            "text/plain; charset=utf-8",
            b"",
            &[("Location", "/sankey/")],
        ),
        ("GET", p) if p.starts_with("/d3/") => serve_bundle_asset(
            &mut stream,
            &state.d3,
            &p["/d3/".len()..],
            &state.actor_wasm,
            &state.broker_wasm,
        ),
        ("GET", p) if p.starts_with("/plotly/") => serve_bundle_asset(
            &mut stream,
            &state.plotly,
            &p["/plotly/".len()..],
            &state.actor_wasm,
            &state.broker_wasm,
        ),
        ("GET", p) if p.starts_with("/sankey/") => serve_bundle_asset(
            &mut stream,
            &state.sankey,
            &p["/sankey/".len()..],
            &state.actor_wasm,
            &state.broker_wasm,
        ),
        ("GET", p) if p.starts_with("/force/") => serve_bundle_asset(
            &mut stream,
            &state.force,
            &p["/force/".len()..],
            &state.actor_wasm,
            &state.broker_wasm,
        ),
        ("POST", "/api/d3/dataset") => write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            &state.d3_dataset_json,
            &[],
        ),
        ("POST", "/api/plotly/dataset") => write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            &state.plotly_dataset_json,
            &[],
        ),
        ("POST", "/api/sankey/scenario") => {
            let key = serde_json::from_slice::<SankeyScenarioRequest>(&body)
                .ok()
                .and_then(|req| {
                    let ds = req.dataset_id.trim();
                    let sc = req.scenario_id.trim();
                    if ds.is_empty() || sc.is_empty() {
                        None
                    } else {
                        Some(format!("{ds}/{sc}"))
                    }
                })
                .unwrap_or_else(|| "energy/baseline".to_owned());
            let payload = state
                .sankey_scenarios
                .get(&key)
                .or_else(|| state.sankey_scenarios.get("energy/baseline"))
                .map(Vec::as_slice)
                .unwrap_or(b"{}");
            write_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                payload,
                &[],
            )
        }
        ("POST", "/api/force/dataset") => {
            let key = serde_json::from_slice::<ForceDatasetRequest>(&body)
                .ok()
                .map(|req| req.dataset_id.trim().to_owned())
                .filter(|k| !k.is_empty())
                .unwrap_or_else(|| "mesh".to_owned());
            let payload = state
                .force_datasets
                .get(&key)
                .or_else(|| state.force_datasets.get("mesh"))
                .map(Vec::as_slice)
                .unwrap_or(b"{}");
            write_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                payload,
                &[],
            )
        }
        _ => write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Not Found",
            &[],
        ),
    };
}

// =============================================================================
// Real headless Chromium CDP E2E verification + screenshots
// =============================================================================

#[test]
#[ignore = "real headless Chromium CDP verification"]
fn viz_showcase_real_browser_e2e_and_screenshots() {
    let _embedded;
    let base_url = match env::var("VIZ_URL") {
        Ok(url) if !url.trim().is_empty() => {
            let trimmed = url.trim().trim_end_matches('/');
            format!("{trimmed}/")
        }
        _ => {
            let srv = start_embedded_showcase_server();
            let url = srv.base_url.clone();
            _embedded = Some(srv);
            url
        }
    };
    let shot_dir = env::var("VIZ_SHOT_DIR").ok().map(PathBuf::from);

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let profile_dir = env::temp_dir().join(format!("wodget-viz-cdp-{unique}"));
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

        verify_hub(&mut cdp, &base_url)?;
        verify_force_graph_studio(&mut cdp, &base_url, shot_dir.as_deref())?;
        verify_d3_gallery(&mut cdp, &base_url, shot_dir.as_deref())?;
        verify_plotly_studio(&mut cdp, &base_url, shot_dir.as_deref())?;
        verify_sankey_studio(&mut cdp, &base_url, shot_dir.as_deref())?;

        if !cdp.console_errors.is_empty() {
            return Err(format!("browser console errors: {:?}", cdp.console_errors).into());
        }
        println!("ALL 3 VIZ SHOWCASE SITES PASSED REAL CHROMIUM E2E WITH 0 CONSOLE ERRORS.");
        Ok(())
    })();

    let _ = chrome.kill();
    let _ = chrome.wait();
    let _ = fs::remove_dir_all(&profile_dir);

    if let Err(err) = run_res {
        panic!("real browser viz showcase e2e failed: {err}");
    }
}

fn verify_hub(cdp: &mut CdpClient, base_url: &str) -> Result<(), Box<dyn std::error::Error>> {
    cdp.call("Page.navigate", json!({ "url": base_url }))?;
    wait_until(
        cdp,
        "Boolean(document.querySelector('a[href=\"/force/\"]') && document.querySelector('a[href=\"/d3/\"]') && document.querySelector('a[href=\"/plotly/\"]') && document.querySelector('a[href=\"/sankey/\"]'))",
        "expected hub page links to /force/, /d3/, /plotly/, and /sankey/",
    )?;
    println!("Hub page verified at {base_url}");
    Ok(())
}

fn verify_force_graph_studio(
    cdp: &mut CdpClient,
    base_url: &str,
    shot_dir: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!("{base_url}force/");
    let t0 = Instant::now();
    cdp.call("Page.navigate", json!({ "url": url }))?;

    wait_until(
        cdp,
        "Boolean(document.querySelector('canvas.wodget-force-graph-canvas') && document.querySelector('canvas.wodget-force-graph-canvas').dataset.nodes === '38' && document.body.innerText.includes('Distributed WASM Microservice Mesh'))",
        "expected 60 fps force graph canvas with 38 Microservice Mesh nodes",
    )?;
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
    thread::sleep(Duration::from_millis(350));
    println!("[ForceGraph] Ready in {load_ms:.1} ms | 38 nodes, 72 links on confined B19 canvas");

    if let Some(dir) = shot_dir {
        save_screenshot(cdp, &dir.join("viz-force-graph-mesh.png"))?;
    }

    // 1. Real mouse-wheel zoom centered on canvas
    let zoom_before: i64 = cdp
        .eval_json(
            "Number(document.querySelector('canvas.wodget-force-graph-canvas').dataset.zoom)",
        )?
        .as_i64()
        .unwrap_or(100);
    cdp.eval_json(
        r#"(() => {
            const c = document.querySelector('canvas.wodget-force-graph-canvas');
            const r = c.getBoundingClientRect();
            c.dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY: -120, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }));
            return true;
        })()"#,
    )?;
    wait_until(
        cdp,
        &format!(
            "Number(document.querySelector('canvas.wodget-force-graph-canvas').dataset.zoom) > {zoom_before}"
        ),
        "expected mouse-wheel zoom to increase canvas zoom percentage",
    )?;

    // 2. Real background drag pan
    let tx_before: i64 = cdp
        .eval_json("Number(document.querySelector('canvas.wodget-force-graph-canvas').dataset.tx)")?
        .as_i64()
        .unwrap_or(0);
    cdp.eval_json(
        r#"(() => {
            const c = document.querySelector('canvas.wodget-force-graph-canvas');
            const r = c.getBoundingClientRect();
            const x0 = r.left + 16, y0 = r.top + 16;
            c.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0, pointerId: 1, clientX: x0, clientY: y0 }));
            c.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, button: 0, pointerId: 1, clientX: x0 + 60, clientY: y0 + 25 }));
            c.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, button: 0, pointerId: 1, clientX: x0 + 60, clientY: y0 + 25 }));
            return true;
        })()"#,
    )?;
    wait_until(
        cdp,
        &format!(
            "Math.abs(Number(document.querySelector('canvas.wodget-force-graph-canvas').dataset.tx) - {tx_before}) >= 40"
        ),
        "expected canvas background drag to pan camera tx",
    )?;

    // 3. Keyboard node selection -> WASM inspector sync + 1-Hop isolation + Pin Node
    cdp.eval_json(
        r#"(() => {
            const c = document.querySelector('canvas.wodget-force-graph-canvas');
            c.focus();
            c.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true, cancelable: true }));
            return true;
        })()"#,
    )?;
    wait_until(
        cdp,
        "document.body.textContent.includes('Connected Neighbors (')",
        "expected keyboard node selection to populate WASM Selection Inspector",
    )?;

    click_button_text(cdp, "1-Hop")?;
    click_button_text(cdp, "Pin Node")?;
    wait_until(
        cdp,
        "document.body.innerText.includes('Pinned: 1') && document.body.innerText.includes('Pinned in place')",
        "expected Pin Node to update shared WASM pinned state and canvas pin badge",
    )?;

    // 4. Live node injection into running Verlet physics
    cdp.eval_json(
        r#"(() => {
            const inp = document.querySelector('input[placeholder*="Zero-Trust Proxy"]');
            inp.value = 'Canary Edge Probe';
            inp.dispatchEvent(new Event('input', { bubbles: true }));
            return true;
        })()"#,
    )?;
    click_button_text(cdp, "Spawn & Connect Node")?;
    wait_until(
        cdp,
        "document.querySelector('canvas.wodget-force-graph-canvas').dataset.nodes === '39' && document.body.innerText.includes('Spawned Canary Edge Probe')",
        "expected live injected node to enter Verlet simulation (39 nodes)",
    )?;
    thread::sleep(Duration::from_millis(250));
    if let Some(dir) = shot_dir {
        save_screenshot(cdp, &dir.join("viz-force-graph-isolated.png"))?;
    }

    // 5. Switch dataset via brokered JSON query -> AI Research Citations (42 nodes)
    click_button_text(cdp, "AI Research Citations (42)")?;
    wait_until(
        cdp,
        "document.querySelector('canvas.wodget-force-graph-canvas').dataset.nodes === '42' && document.body.innerText.includes('AI, Systems & Formal Verification Citation Graph')",
        "expected brokered dataset switch to 42-node AI Citation Graph",
    )?;
    thread::sleep(Duration::from_millis(250));
    if let Some(dir) = shot_dir {
        save_screenshot(cdp, &dir.join("viz-force-graph-citations.png"))?;
    }

    println!(
        "[ForceGraph] All interactive ergonomics (wheel zoom, bg pan, keyboard select, pin, 1-hop isolation, live node spawn, brokered dataset switch) verified."
    );
    Ok(())
}

fn verify_d3_gallery(
    cdp: &mut CdpClient,
    base_url: &str,
    shot_dir: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!("{base_url}d3/");
    let t0 = Instant::now();
    cdp.call("Page.navigate", json!({ "url": url }))?;

    wait_until(
        cdp,
        "document.querySelectorAll('.chart-card').length === 8 && document.body.innerText.includes('Full Mesh:') && document.querySelectorAll('article[aria-label=\"Force-Directed Network Graph\"] .svg-hit').length === 18",
        "expected all 8 D3 chart cards and 18 force-graph nodes to render",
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
    println!("[D3] Ready in {load_ms:.1} ms | DOM nodes={dom_nodes} | inline SVGs={svg_count}");

    if let Some(dir) = shot_dir {
        cdp.eval_json("window.scrollTo(0, 0)")?;
        thread::sleep(Duration::from_millis(120));
        save_screenshot(cdp, &dir.join("viz-d3-dashboard.png"))?;
    }

    // 1. Line chart window filter (Q1-Q2 -> Full Year)
    click_button_text(cdp, "Q1-Q2")?;
    wait_until(
        cdp,
        "[...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Q1-Q2' && b.className.includes('active'))",
        "expected Q1-Q2 button active",
    )?;
    click_button_text(cdp, "Full Year")?;

    // 2. Bar chart mode switch (Stacked -> Grouped)
    click_button_text(cdp, "Stacked")?;
    wait_until(
        cdp,
        "[...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Stacked' && b.className.includes('active'))",
        "expected Stacked bar mode active",
    )?;
    click_button_text(cdp, "Grouped")?;

    // 2b. Clicking a Regional Workload Capacity bar must inspect that region WITHOUT changing Division filter
    cdp.eval_json(
        r#"(() => {
            const hit = document.querySelector('article[aria-label="Grouped and Stacked Bar Chart"] .svg-hit');
            if (!hit) throw new Error('missing regional bar hit target');
            hit.dispatchEvent(new MouseEvent('click', { bubbles: true }));
            return true;
        })()"#,
    )?;
    wait_until(
        cdp,
        "document.body.innerText.includes('Regional Cluster') && [...document.querySelectorAll('.div-filter-bar button')].some(b => b.textContent.trim() === 'All' && b.className.includes('active'))",
        "expected clicking a regional bar NOT to cross-filter Division away from All",
    )?;

    // 2c. Scatter point click selects, second click deselects, and switching filter clears highlight
    cdp.eval_json(
        r#"(() => {
            const hit = document.querySelector('article[aria-label="Scatter and Bubble Plot"] .svg-hit');
            hit.dispatchEvent(new MouseEvent('click', { bubbles: true }));
            return true;
        })()"#,
    )?;
    wait_until(
        cdp,
        "document.querySelectorAll('article[aria-label=\"Scatter and Bubble Plot\"] .bubble-mark.selected').length === 1",
        "expected scatter bubble to select on click",
    )?;
    cdp.eval_json(
        r#"(() => {
            const hit = document.querySelector('article[aria-label="Scatter and Bubble Plot"] .svg-hit');
            hit.dispatchEvent(new MouseEvent('click', { bubbles: true }));
            return true;
        })()"#,
    )?;
    wait_until(
        cdp,
        "document.querySelectorAll('article[aria-label=\"Scatter and Bubble Plot\"] .bubble-mark.selected').length === 0",
        "expected clicking selected scatter bubble again to deselect it",
    )?;
    cdp.eval_json(
        r#"(() => {
            const hit = document.querySelector('article[aria-label="Scatter and Bubble Plot"] .svg-hit');
            hit.dispatchEvent(new MouseEvent('click', { bubbles: true }));
            return true;
        })()"#,
    )?;
    wait_until(
        cdp,
        "document.querySelectorAll('article[aria-label=\"Scatter and Bubble Plot\"] .bubble-mark.selected').length === 1",
        "expected scatter bubble re-selected before filter switch",
    )?;
    click_button_in_selector(
        cdp,
        "article[aria-label=\"Scatter and Bubble Plot\"]",
        "Security",
    )?;
    wait_until(
        cdp,
        "document.querySelectorAll('article[aria-label=\"Scatter and Bubble Plot\"] .bubble-mark.selected').length === 0",
        "expected switching scatter filter to clear highlighted bubble",
    )?;
    click_button_in_selector(
        cdp,
        "article[aria-label=\"Scatter and Bubble Plot\"]",
        "All",
    )?;

    // 3. Division cross-filter (Infra -> All) must NOT dim Regional Workload Capacity bars
    click_button_in_selector(cdp, ".div-filter-bar", "Infra")?;
    wait_until(
        cdp,
        "[...document.querySelectorAll('.div-filter-bar button')].some(b => b.textContent.includes('Infra') && b.className.includes('active')) && document.querySelectorAll('article[aria-label=\"Grouped and Stacked Bar Chart\"] .bar-rect.dimmed').length === 0",
        "expected Infrastructure division filter active without dimming Regional Workload Capacity bars",
    )?;
    click_button_in_selector(cdp, ".div-filter-bar", "All")?;

    // 4. Donut -> Nightingale Rose -> Donut, and verify radial slices have no rectangular outline box
    let slice_outline = cdp
        .eval_json(
            "getComputedStyle(document.querySelector('article[aria-label=\"Donut and Nightingale Rose Chart\"] .svg-hit')).outlineStyle",
        )?
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert_eq!(
        slice_outline, "none",
        "radial slice hit group must not draw a rectangular focus outline box"
    );
    click_button_text(cdp, "Nightingale Rose (Radius)")?;
    wait_until(
        cdp,
        "[...document.querySelectorAll('button')].some(b => b.textContent.includes('Nightingale Rose') && b.className.includes('active'))",
        "expected Nightingale Rose mode active",
    )?;
    click_button_text(cdp, "Donut (Angle)")?;

    // 5. Force-Directed Network Graph node click -> 1-hop isolation
    cdp.eval_json(
        r#"(() => {
            const g = document.querySelector('article[aria-label="Force-Directed Network Graph"] .svg-hit');
            if (!g) throw new Error('missing force graph node');
            g.dispatchEvent(new MouseEvent('click', { bubbles: true }));
            return true;
        })()"#,
    )?;
    wait_until(
        cdp,
        "document.body.innerText.includes('Isolated:') && document.body.innerText.includes('Reset 1-Hop')",
        "expected force-directed node click to isolate 1-hop neighborhood",
    )?;

    // 6. Heatmap palette switch
    click_button_in_selector(
        cdp,
        "article[aria-label=\"Calendar Matrix Heatmap\"]",
        "Terracotta",
    )?;
    wait_until(
        cdp,
        "[...document.querySelectorAll('article[aria-label=\"Calendar Matrix Heatmap\"] button')].some(b => b.textContent.trim() === 'Terracotta' && b.className.includes('active'))",
        "expected Terracotta heatmap palette active",
    )?;
    click_button_in_selector(
        cdp,
        "article[aria-label=\"Calendar Matrix Heatmap\"]",
        "Viridis",
    )?;

    // 7. Choropleth metric switch (Throughput TB/s -> Latency ms -> Adoption %)
    click_button_in_selector(
        cdp,
        "article[aria-label=\"Regional Choropleth Cartogram Map\"]",
        "Throughput TB/s",
    )?;
    wait_until(
        cdp,
        "document.querySelector('article[aria-label=\"Regional Choropleth Cartogram Map\"]').innerText.includes('TB')",
        "expected Choropleth Throughput TB/s metric active",
    )?;
    click_button_in_selector(
        cdp,
        "article[aria-label=\"Regional Choropleth Cartogram Map\"]",
        "Latency ms",
    )?;
    wait_until(
        cdp,
        "document.querySelector('article[aria-label=\"Regional Choropleth Cartogram Map\"]').innerText.includes('ms')",
        "expected Choropleth Latency ms metric active",
    )?;
    click_button_in_selector(
        cdp,
        "article[aria-label=\"Regional Choropleth Cartogram Map\"]",
        "Adoption %",
    )?;

    // Scroll to capture Force Graph + Heatmap + Choropleth section cleanly below the sticky header
    if let Some(dir) = shot_dir {
        cdp.eval_json(
            r#"(() => {
                const el = document.querySelector('article[aria-label="Force-Directed Network Graph"]');
                const rect = el.getBoundingClientRect();
                const hdr = document.querySelector('header');
                const hdrH = hdr ? hdr.getBoundingClientRect().height : 120;
                window.scrollTo(0, Math.max(0, window.scrollY + rect.top - hdrH - 14));
                return true;
            })()"#,
        )?;
        thread::sleep(Duration::from_millis(140));
        save_screenshot(cdp, &dir.join("viz-d3-network-choro.png"))?;
    }

    // Clear 1-hop isolation cleanly
    click_button_text(cdp, "Reset 1-Hop")?;
    wait_until(
        cdp,
        "document.body.innerText.includes('Full Mesh:')",
        "expected Reset 1-Hop to restore Full Mesh",
    )?;

    Ok(())
}

fn verify_plotly_studio(
    cdp: &mut CdpClient,
    base_url: &str,
    shot_dir: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!("{base_url}plotly/");
    let t0 = Instant::now();
    cdp.call("Page.navigate", json!({ "url": url }))?;

    wait_until(
        cdp,
        "document.querySelectorAll('.chart-card').length === 8 && document.querySelectorAll('svg[aria-label=\"Interactive 3D isometric scatter and surface grid\"] circle').length === 30",
        "expected all 8 Plotly chart cards and 30 3D scatter points to render",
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
    println!("[Plotly] Ready in {load_ms:.1} ms | DOM nodes={dom_nodes} | inline SVGs={svg_count}");

    if let Some(dir) = shot_dir {
        cdp.eval_json("window.scrollTo(0, 0)")?;
        thread::sleep(Duration::from_millis(120));
        save_screenshot(cdp, &dir.join("viz-plotly-studio.png"))?;
    }

    // 1. Candlestick timeframe (30D -> 90D -> 60D) & SMA-7 toggle
    click_button_text(cdp, "30D")?;
    wait_until(
        cdp,
        "[...document.querySelectorAll('button')].some(b => b.textContent.trim() === '30D' && b.className.includes('active'))",
        "expected 30D candlestick timeframe active",
    )?;
    click_button_text(cdp, "90D")?;
    click_button_text(cdp, "60D")?;
    click_button_text(cdp, "SMA-7")?;
    click_button_text(cdp, "SMA-7")?;

    // 2. Global Colorscale (Plasma -> Cividis -> Viridis)
    click_button_text(cdp, "Plasma")?;
    wait_until(
        cdp,
        "document.querySelector('.scale-plasma-9') !== null",
        "expected Plasma colorscale classes to apply to contour heatmap",
    )?;
    click_button_text(cdp, "Cividis")?;
    wait_until(
        cdp,
        "document.querySelector('.scale-cividis-9') !== null",
        "expected Cividis colorscale classes to apply",
    )?;
    click_button_text(cdp, "Viridis")?;

    // 3. Radar trace toggle (Legacy SPA off -> on)
    click_button_text(cdp, "Legacy SPA")?;
    wait_until(
        cdp,
        "document.querySelectorAll('.dot-spa').length === 0",
        "expected toggling Legacy SPA off to remove .dot-spa vertices",
    )?;
    click_button_text(cdp, "Legacy SPA")?;
    wait_until(
        cdp,
        "document.querySelectorAll('.dot-spa').length === 6",
        "expected toggling Legacy SPA back on to render 6 .dot-spa vertices",
    )?;

    // 4. Waterfall scenario switch (High Growth -> Cost Disciplined -> FY26 Base)
    click_button_text(cdp, "High Growth")?;
    wait_until(
        cdp,
        "[...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'High Growth' && b.className.includes('active'))",
        "expected High Growth waterfall scenario active",
    )?;
    click_button_text(cdp, "FY26 Base")?;

    // 5. Funnel segment switch (Enterprise -> All Traffic)
    click_button_text(cdp, "Enterprise")?;
    wait_until(
        cdp,
        "[...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Enterprise' && b.className.includes('active'))",
        "expected Enterprise funnel segment active",
    )?;
    click_button_text(cdp, "All Traffic")?;

    // 6. 3D Isometric Camera Rotation (verify WASM re-projects circle coordinates!)
    let before_pos = cdp
        .eval_json(
            "(() => { const c = document.querySelector('svg[aria-label=\"Interactive 3D isometric scatter and surface grid\"] circle'); return c.getAttribute('cx') + ',' + c.getAttribute('cy'); })()",
        )?
        .as_str()
        .unwrap_or("")
        .to_owned();
    click_button_text(cdp, "Yaw +30°")?;
    click_button_text(cdp, "High")?;
    wait_until(
        cdp,
        &format!(
            "(() => {{ const c = document.querySelector('svg[aria-label=\"Interactive 3D isometric scatter and surface grid\"] circle'); return (c.getAttribute('cx') + ',' + c.getAttribute('cy')) !== '{}'; }})()",
            before_pos
        ),
        "expected 3D camera Yaw +30° + Tilt High to re-project scatter points in WASM",
    )?;
    click_button_text(cdp, "Yaw −30°")?;
    click_button_text(cdp, "Mid")?;

    // 7. Indicator mode (Peak Load -> Normal)
    click_button_text(cdp, "Peak Load")?;
    wait_until(
        cdp,
        "[...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Peak Load' && b.className.includes('active'))",
        "expected Peak Load indicator mode active",
    )?;
    click_button_text(cdp, "Normal")?;

    // Scroll to capture Waterfall / Funnel / 3D / Gauges
    if let Some(dir) = shot_dir {
        cdp.eval_json(
            r#"(() => {
                const svg = document.querySelector('svg[aria-label="Financial waterfall bridge chart"]');
                const card = svg.closest('.chart-card');
                const rect = card.getBoundingClientRect();
                window.scrollTo(0, Math.max(0, window.scrollY + rect.top - 16));
                return true;
            })()"#,
        )?;
        thread::sleep(Duration::from_millis(140));
        save_screenshot(cdp, &dir.join("viz-plotly-3d-funnel.png"))?;
    }

    Ok(())
}

fn verify_sankey_studio(
    cdp: &mut CdpClient,
    base_url: &str,
    shot_dir: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!("{base_url}sankey/");
    let t0 = Instant::now();
    cdp.call("Page.navigate", json!({ "url": url }))?;

    wait_until(
        cdp,
        "document.body.innerText.includes('National Energy & Grid Flow') && document.querySelectorAll('.sankey-node-group').length === 24 && document.querySelectorAll('.sankey-ribbon').length === 42",
        "expected Energy Grid baseline with 24 nodes and 42 ribbons",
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
    println!("[Sankey] Ready in {load_ms:.1} ms | DOM nodes={dom_nodes} | inline SVGs={svg_count}");

    if let Some(dir) = shot_dir {
        cdp.eval_json("window.scrollTo(0, 0)")?;
        thread::sleep(Duration::from_millis(120));
        save_screenshot(cdp, &dir.join("viz-sankey-energy.png"))?;
    }

    // 1. Click middle-stage node ("HVDC Clean Backbone") for 5-stage multi-hop path tracing!
    cdp.eval_json(
        r#"(() => {
            const g = document.querySelector('g.sankey-node-group[aria-label^="HVDC Clean Backbone"]');
            if (!g) throw new Error('missing HVDC Clean Backbone node');
            g.dispatchEvent(new MouseEvent('click', { bubbles: true }));
            return true;
        })()"#,
    )?;
    wait_until(
        cdp,
        "document.body.innerText.includes('Node Path Isolated:') && document.body.innerText.includes('HVDC Clean Backbone') && document.querySelectorAll('.ribbon-focus').length > 0 && document.querySelectorAll('.ribbon-dim').length > 0 && document.body.innerText.includes('Multi-Hop Node Inspector')",
        "expected HVDC Clean Backbone 5-stage multi-hop node isolation",
    )?;

    if let Some(dir) = shot_dir {
        cdp.eval_json("window.scrollTo(0, 120)")?;
        thread::sleep(Duration::from_millis(120));
        save_screenshot(cdp, &dir.join("viz-sankey-energy-isolated.png"))?;
        cdp.eval_json("window.scrollTo(0, 0)")?;
    }

    // Clear isolation
    click_button_in_selector(cdp, ".selection-banner", "Clear")?;
    wait_until(
        cdp,
        "document.querySelector('.selection-banner') === null",
        "expected selection banner to clear",
    )?;

    // 2. Click a ribbon for exact flow share breakdown
    cdp.eval_json(
        r#"(() => {
            const r = document.querySelector('path.sankey-ribbon');
            if (!r) throw new Error('missing sankey ribbon');
            r.dispatchEvent(new MouseEvent('click', { bubbles: true }));
            return true;
        })()"#,
    )?;
    wait_until(
        cdp,
        "document.body.innerText.includes('Ribbon Selected:') && document.body.innerText.includes('Ribbon Flow Breakdown')",
        "expected ribbon click to open Ribbon Flow Breakdown inspector",
    )?;
    click_button_in_selector(cdp, ".selection-banner", "Clear")?;

    // 3. Threshold filter (>= 25 TWh -> All Flows)
    click_button_contains(cdp, "≥ 25")?;
    wait_until(
        cdp,
        "document.querySelectorAll('.sankey-ribbon').length < 42 && document.querySelectorAll('.sankey-ribbon').length > 0",
        "expected >= 25 threshold filter to hide smaller ribbons",
    )?;
    click_button_text(cdp, "All Flows")?;
    wait_until(
        cdp,
        "document.querySelectorAll('.sankey-ribbon').length === 42",
        "expected All Flows to restore 42 ribbons",
    )?;

    // 4. Brokered scenario switch: 2035 High-Renewables (clean_2035)
    click_button_text(cdp, "2035 High-Renewables")?;
    wait_until(
        cdp,
        "document.body.innerText.includes('2035 High-Renewables') && !document.body.innerText.includes('2026 Grid Baseline —')",
        "expected clean_2035 brokered scenario to load",
    )?;

    // 5. Switch to SaaS Finance dataset + screenshot
    click_button_text(cdp, "SaaS Finance")?;
    wait_until(
        cdp,
        "document.body.innerText.includes('Enterprise SaaS Revenue & Capital Allocation') && document.querySelectorAll('.sankey-node-group').length === 20 && document.querySelectorAll('.sankey-ribbon').length === 35",
        "expected SaaS Finance dataset (20 nodes, 35 ribbons)",
    )?;
    if let Some(dir) = shot_dir {
        cdp.eval_json("window.scrollTo(0, 0)")?;
        thread::sleep(Duration::from_millis(120));
        save_screenshot(cdp, &dir.join("viz-sankey-saas.png"))?;
    }

    // 6. Switch to Cloud Telemetry dataset + Edge DDoS Mitigation scenario
    click_button_text(cdp, "Cloud Telemetry")?;
    wait_until(
        cdp,
        "document.body.innerText.includes('Global Edge & Microservice Request Pipeline') && document.querySelectorAll('.sankey-node-group').length === 22 && document.querySelectorAll('.sankey-ribbon').length === 38",
        "expected Cloud Telemetry dataset (22 nodes, 38 ribbons)",
    )?;
    click_button_text(cdp, "Edge DDoS Mitigation")?;
    wait_until(
        cdp,
        "document.body.innerText.includes('Edge DDoS Mitigation —') || [...document.querySelectorAll('.scenario-btn-active')].some(b => b.textContent.includes('Edge DDoS Mitigation'))",
        "expected Cloud Edge DDoS Mitigation scenario active",
    )?;

    Ok(())
}

fn click_button_text(cdp: &mut CdpClient, exact: &str) -> Result<(), Box<dyn std::error::Error>> {
    let label_json = serde_json::to_string(exact)?;
    let expr = format!(
        r#"(() => {{
            const b = [...document.querySelectorAll('button')].find(el => el.textContent.trim() === {label_json});
            if (!b) throw new Error('button not found: ' + {label_json});
            b.click();
            return true;
        }})()"#
    );
    cdp.eval_json(&expr)?;
    Ok(())
}

fn click_button_contains(
    cdp: &mut CdpClient,
    substr: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let substr_json = serde_json::to_string(substr)?;
    let expr = format!(
        r#"(() => {{
            const b = [...document.querySelectorAll('button')].find(el => el.textContent.includes({substr_json}));
            if (!b) throw new Error('button containing not found: ' + {substr_json});
            b.click();
            return true;
        }})()"#
    );
    cdp.eval_json(&expr)?;
    Ok(())
}

fn click_button_in_selector(
    cdp: &mut CdpClient,
    container_sel: &str,
    substr: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let sel_json = serde_json::to_string(container_sel)?;
    let substr_json = serde_json::to_string(substr)?;
    let expr = format!(
        r#"(() => {{
            const root = document.querySelector({sel_json});
            if (!root) throw new Error('container not found: ' + {sel_json});
            const b = [...root.querySelectorAll('button')].find(el => el.textContent.includes({substr_json}));
            if (!b) throw new Error('button not found in ' + {sel_json} + ': ' + {substr_json});
            b.click();
            return true;
        }})()"#
    );
    cdp.eval_json(&expr)?;
    Ok(())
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
        if start.elapsed() > Duration::from_secs(8) {
            let diag = cdp
                .eval_json(
                    "({ url: location.href, cards: document.querySelectorAll('.chart-card').length, nodes: document.querySelectorAll('.sankey-node-group').length, ribbons: document.querySelectorAll('.sankey-ribbon').length, headText: document.body ? document.body.innerText.slice(0, 400) : '' })",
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
    println!("  Saved screenshot: {}", path.display());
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
