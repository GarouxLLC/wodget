//! Unified pure-Rust local loopback showcase server for all three Wodget
//! visualization galleries, compiled via the first-class WebAssembly actor
//! target (`compile_wasm_linked` — `0 B app.js`, `0 B ses.js`):
//!
//! - `/d3/`     — Meridian D3 Data Visualization Gallery (8 D3-style chart families)
//! - `/plotly/` — Plotly Scientific & Financial Studio (8 Plotly-style chart families)
//! - `/sankey/` — Multi-Stage Interactive Sankey Flow Studio (3 datasets × 2 scenarios)
//!
//! Usage:
//!   cargo run --locked --example viz_showcase_demo -- [PORT]
//!
//! All visualization datasets and scenarios are 100% synthetic and local-only.

use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use wodget::{
    check::Policy,
    source_files,
    wasm::{WasmBundle, WasmEmitOptions, compile_wasm_linked},
    web::{ApplicationBase, profile::Profile},
};

const STRICT_WASM_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

const HUB_CSS: &str = r#"*,*::before,*::after{box-sizing:border-box}
:root{
  --bg:#0b1120;
  --bg-card:#111a2e;
  --bg-card-hover:#16223b;
  --border:#233252;
  --text:#e2e8f0;
  --muted:#94a3b8;
  --accent:#38bdf8;
  --accent-2:#34d399;
  --accent-3:#fbbf24;
}
body{
  margin:0;
  min-height:100vh;
  font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Inter,Helvetica,Arial,sans-serif;
  background:radial-gradient(1200px 600px at 15% -10%,#172554 0%,var(--bg) 60%);
  color:var(--text);
  line-height:1.5;
}
.shell{max-width:1240px;margin:0 auto;padding:40px 24px 64px}
.hero{margin-bottom:36px}
.eyebrow{
  display:inline-flex;align-items:center;gap:8px;
  font-size:12px;font-weight:700;letter-spacing:.1em;text-transform:uppercase;
  color:var(--accent);background:#0f2942;border:1px solid #1e4b75;
  padding:5px 12px;border-radius:999px;margin-bottom:14px;
}
h1{margin:0 0 10px;font-size:clamp(28px,4vw,42px);letter-spacing:-.025em;color:#f8fafc}
.lead{margin:0;max-width:780px;color:var(--muted);font-size:16px}
.summary-strip{
  display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));
  gap:14px;margin:28px 0 36px;
}
.stat{
  background:var(--bg-card);border:1px solid var(--border);border-radius:12px;
  padding:16px 18px;
}
.stat-k{font-size:12px;text-transform:uppercase;letter-spacing:.06em;color:var(--muted)}
.stat-v{font-size:24px;font-weight:700;color:#f8fafc;margin-top:4px;font-variant-numeric:tabular-nums}
.stat-v.good{color:var(--accent-2)}
.stat-s{font-size:12px;color:var(--muted);margin-top:2px}
.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(340px,1fr));gap:22px}
.card{
  display:flex;flex-direction:column;justify-content:space-between;
  background:var(--bg-card);border:1px solid var(--border);border-radius:16px;
  padding:24px;transition:transform .15s ease,border-color .15s ease,background .15s ease;
}
.card:hover{transform:translateY(-2px);border-color:#38bdf8;background:var(--bg-card-hover)}
.card-tag{
  display:inline-block;font-size:11px;font-weight:700;letter-spacing:.08em;
  text-transform:uppercase;color:var(--accent);margin-bottom:8px;
}
.card h2{margin:0 0 8px;font-size:22px;color:#f8fafc}
.card p{margin:0 0 18px;color:var(--muted);font-size:14px}
.metrics{
  width:100%;border-collapse:collapse;font-size:13px;margin-bottom:20px;
  font-variant-numeric:tabular-nums;
}
.metrics td{padding:6px 0;border-top:1px solid #1e2d4a}
.metrics td:last-child{text-align:right;font-weight:600;color:#f1f5f9}
.zero{color:var(--accent-2)!important}
.cta{
  display:inline-flex;align-items:center;justify-content:center;gap:8px;
  text-decoration:none;font-weight:600;font-size:14px;
  color:#082f49;background:var(--accent);padding:11px 16px;border-radius:10px;
}
.cta:hover{background:#7dd3fc}
.foot{
  margin-top:40px;padding-top:20px;border-top:1px solid var(--border);
  font-size:13px;color:var(--muted);display:flex;flex-wrap:wrap;justify-content:space-between;gap:12px;
}
code{
  font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;
  background:#17233a;padding:2px 6px;border-radius:5px;color:#bae6fd;font-size:12px;
}
"#;

struct CompiledSite {
    slug: &'static str,
    title: &'static str,
    kicker: &'static str,
    description: &'static str,
    bundle: WasmBundle,
    wasm_ms: f64,
    classic_ms: f64,
    classic_app_js: usize,
    classic_ses_js: usize,
}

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

struct ServerState {
    d3: CompiledSite,
    plotly: CompiledSite,
    sankey: CompiledSite,
    force: CompiledSite,
    hub_html: String,
    actor_wasm: Vec<u8>,
    broker_wasm: Vec<u8>,
    d3_dataset_json: Vec<u8>,
    plotly_dataset_json: Vec<u8>,
    sankey_scenarios: BTreeMap<String, Vec<u8>>,
    force_datasets: BTreeMap<String, Vec<u8>>,
}

fn find_first_existing(candidates: &[PathBuf]) -> io::Result<(Vec<u8>, PathBuf)> {
    for path in candidates {
        if path.is_file() {
            return Ok((fs::read(path)?, path.clone()));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "missing prebuilt WASM binary; checked: {}",
            candidates
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    ))
}

fn load_runtime_binaries(repo_root: &Path) -> io::Result<(Vec<u8>, PathBuf, Vec<u8>, PathBuf)> {
    let mut actor_candidates = Vec::new();
    if let Ok(p) = env::var("WODGET_ACTOR_WASM") {
        actor_candidates.push(PathBuf::from(p));
    }
    actor_candidates.push(repo_root.join(
        "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime_core.wasm",
    ));
    actor_candidates
        .push(repo_root.join(
            "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime.wasm",
        ));

    let mut broker_candidates = Vec::new();
    if let Ok(p) = env::var("WODGET_BROKER_WASM") {
        broker_candidates.push(PathBuf::from(p));
    }
    broker_candidates.push(
        repo_root
            .join("crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm"),
    );

    let (actor_bytes, actor_path) = find_first_existing(&actor_candidates)?;
    let (broker_bytes, broker_path) = find_first_existing(&broker_candidates)?;
    Ok((actor_bytes, actor_path, broker_bytes, broker_path))
}

fn compile_site(
    repo_root: &Path,
    slug: &'static str,
    rel_dir: &str,
    base_path: &str,
    title: &'static str,
    kicker: &'static str,
    description: &'static str,
) -> io::Result<CompiledSite> {
    let entry = repo_root.join(rel_dir).join("app.wodget");
    let policy_path = repo_root.join(rel_dir).join("policy.json");
    let policy_text = fs::read_to_string(&policy_path)?;
    let policy = Policy::from_json(&policy_text)
        .map_err(|err| io::Error::other(format!("{slug} policy parse error: {err}")))?;
    let base = ApplicationBase::parse(base_path)
        .map_err(|err| io::Error::other(format!("{slug} base parse error: {err}")))?;

    let t_wasm = Instant::now();
    let linked = source_files::load(&entry, None)
        .map_err(|err| io::Error::other(format!("{slug} module load error: {err}")))?;
    let opts = WasmEmitOptions {
        base: base.clone(),
        ..WasmEmitOptions::default()
    };
    let bundle =
        compile_wasm_linked(&linked, &policy, Profile::Legacy, None, &opts).map_err(|err| {
            io::Error::other(format!("{slug} WASM compile error: {}", err.diagnostic))
        })?;
    let wasm_ms = t_wasm.elapsed().as_secs_f64() * 1000.0;

    let t_classic = Instant::now();
    let classic = linked
        .check_profile(&policy, Profile::Legacy)
        .map(|checked| wodget::web::emit_at(&checked, &base))
        .map_err(|err| io::Error::other(format!("{slug} classic compile error: {err}")))?;
    let classic_ms = t_classic.elapsed().as_secs_f64() * 1000.0;
    let classic_app_js = classic.files.get("app.js").map_or(0, String::len);
    let classic_ses_js = classic.files.get("ses.js").map_or(0, String::len);

    Ok(CompiledSite {
        slug,
        title,
        kicker,
        description,
        bundle,
        wasm_ms,
        classic_ms,
        classic_app_js,
        classic_ses_js,
    })
}

fn load_sankey_scenarios(repo_root: &Path) -> io::Result<BTreeMap<String, Vec<u8>>> {
    let path = repo_root.join("examples/viz-sankey/scenarios.json");
    let raw = fs::read_to_string(&path)?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|err| io::Error::other(format!("scenarios.json parse error: {err}")))?;
    let obj = parsed
        .get("scenarios")
        .and_then(Value::as_object)
        .ok_or_else(|| io::Error::other("scenarios.json missing `scenarios` object"))?;
    let mut map = BTreeMap::new();
    for (key, value) in obj {
        let bytes = serde_json::to_vec(value)
            .map_err(|err| io::Error::other(format!("serialize scenario `{key}`: {err}")))?;
        map.insert(key.clone(), bytes);
    }
    if !map.contains_key("energy/baseline") {
        return Err(io::Error::other(
            "scenarios.json missing default `energy/baseline` entry",
        ));
    }
    Ok(map)
}

fn format_bytes(bytes: usize) -> String {
    if bytes >= 1_000_000 {
        format!("{:.2} MB", bytes as f64 / 1_000_000.0)
    } else if bytes >= 1_000 {
        format!("{:.1} KB ({bytes} B)", bytes as f64 / 1_000.0)
    } else {
        format!("{bytes} B")
    }
}

fn render_site_card(site: &CompiledSite) -> String {
    let classic_total = site.classic_app_js + site.classic_ses_js;
    format!(
        r#"<article class="card">
  <div>
    <span class="card-tag">{kicker}</span>
    <h2>{title}</h2>
    <p>{description}</p>
    <table class="metrics">
      <tr><td>WASM IR (<code>app.wir</code>)</td><td>{wir}</td></tr>
      <tr><td>Compiled CSS (<code>app.css</code>)</td><td>{css}</td></tr>
      <tr><td>Emitted JS (<code>app.js</code> / <code>ses.js</code>)</td><td class="zero">0 B / 0 B</td></tr>
      <tr><td>Classic JS+SES Baseline</td><td>{classic_total} ({classic_app} + {classic_ses})</td></tr>
      <tr><td>Isolated Actors · Broker Routes</td><td>{actors} actors · {routes} route(s)</td></tr>
      <tr><td>WASM Compile Time</td><td>{wasm_ms:.1} ms (classic {classic_ms:.1} ms)</td></tr>
    </table>
  </div>
  <a class="cta" href="/{slug}/">Launch {title} →</a>
</article>"#,
        kicker = site.kicker,
        title = site.title,
        description = site.description,
        wir = format_bytes(site.bundle.total_wir_bytes()),
        css = format_bytes(site.bundle.app_css.len()),
        classic_total = format_bytes(classic_total),
        classic_app = format_bytes(site.classic_app_js),
        classic_ses = format_bytes(site.classic_ses_js),
        actors = site.bundle.manifest.actor_count,
        routes = site.bundle.broker_plans.len(),
        wasm_ms = site.wasm_ms,
        classic_ms = site.classic_ms,
        slug = site.slug,
    )
}

fn load_force_datasets(repo_root: &Path) -> io::Result<BTreeMap<String, Vec<u8>>> {
    let raw = fs::read_to_string(repo_root.join("examples/viz-force-graph/datasets.json"))?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let datasets = parsed
        .get("datasets")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "viz-force-graph/datasets.json missing top-level `datasets` object",
            )
        })?;
    let mut out = BTreeMap::new();
    for (k, v) in datasets {
        let bytes =
            serde_json::to_vec(v).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        out.insert(k.clone(), bytes);
    }
    Ok(out)
}

fn build_hub_html(
    d3: &CompiledSite,
    plotly: &CompiledSite,
    sankey: &CompiledSite,
    force: &CompiledSite,
    actor_wasm_len: usize,
    broker_wasm_len: usize,
) -> String {
    let total_wir = d3.bundle.total_wir_bytes()
        + plotly.bundle.total_wir_bytes()
        + sankey.bundle.total_wir_bytes()
        + force.bundle.total_wir_bytes();
    let total_classic = d3.classic_app_js
        + d3.classic_ses_js
        + plotly.classic_app_js
        + plotly.classic_ses_js
        + sankey.classic_app_js
        + sankey.classic_ses_js
        + force.classic_app_js
        + force.classic_ses_js;
    let total_actors = d3.bundle.manifest.actor_count
        + plotly.bundle.manifest.actor_count
        + sankey.bundle.manifest.actor_count
        + force.bundle.manifest.actor_count;
    let total_routes = d3.bundle.broker_plans.len()
        + plotly.bundle.broker_plans.len()
        + sankey.bundle.broker_plans.len()
        + force.bundle.broker_plans.len();

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>Wodget Pure-WASM Visualization Showcase</title>
  <link rel="stylesheet" href="/hub.css">
</head>
<body>
  <div class="shell">
    <header class="hero">
      <span class="eyebrow">Wodget · WebAssembly Actor Target · Zero App JS · Zero SES</span>
      <h1>Interactive Visualization Showcase</h1>
      <p class="lead">Four full-scale, publication-grade visualization studios authored 100% in Wodget and compiled directly to <code>.wir</code> WebAssembly bytecode with least-privilege actor isolation and brokered JSON fetch policies.</p>
    </header>

    <section class="summary-strip" aria-label="Showcase Totals">
      <div class="stat">
        <div class="stat-k">Total Emitted App JS + SES</div>
        <div class="stat-v good">0 B</div>
        <div class="stat-s">vs. {total_classic} classic JS+SES</div>
      </div>
      <div class="stat">
        <div class="stat-k">Combined WASM IR (4 Apps)</div>
        <div class="stat-v">{total_wir}</div>
        <div class="stat-s">Shared core runtime + fetch broker</div>
      </div>
      <div class="stat">
        <div class="stat-k">Shared WASM Runtimes</div>
        <div class="stat-v">{runtime_total}</div>
        <div class="stat-s">actor {actor_kb} · broker {broker_kb}</div>
      </div>
      <div class="stat">
        <div class="stat-k">Isolated Actors &amp; Routes</div>
        <div class="stat-v">{total_actors} · {total_routes}</div>
        <div class="stat-s">Strict CSP · no inline scripts</div>
      </div>
    </section>

    <main class="grid">
      {force_card}
      {d3_card}
      {plotly_card}
      {sankey_card}
    </main>

    <footer class="foot">
      <span>All datasets and what-if scenarios are 100% synthetic and served locally over loopback HTTP.</span>
      <span>Runtime profile: <code>core</code> · CSP: <code>script-src 'self' 'wasm-unsafe-eval'</code></span>
    </footer>
  </div>
</body>
</html>
"#,
        total_classic = format_bytes(total_classic),
        total_wir = format_bytes(total_wir),
        runtime_total = format_bytes(actor_wasm_len + broker_wasm_len),
        actor_kb = format_bytes(actor_wasm_len),
        broker_kb = format_bytes(broker_wasm_len),
        total_actors = total_actors,
        total_routes = total_routes,
        force_card = render_site_card(force),
        d3_card = render_site_card(d3),
        plotly_card = render_site_card(plotly),
        sankey_card = render_site_card(sankey),
    )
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
                "request headers exceed 64 KiB",
            ));
        }
    }

    let head = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/").to_owned();

    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse::<usize>().unwrap_or(0);
        }
    }
    if content_len > 2 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "request body exceeds 2 MiB",
        ));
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

fn serve_site_asset(
    stream: &mut TcpStream,
    site: &CompiledSite,
    rel_path: &str,
    actor_wasm: &[u8],
    broker_wasm: &[u8],
) -> io::Result<()> {
    let csp_headers = [("Content-Security-Policy", STRICT_WASM_CSP)];
    match rel_path {
        "" | "index.html" => {
            let html = site.bundle.index_html.as_deref().unwrap_or("");
            write_response(
                stream,
                "200 OK",
                "text/html; charset=utf-8",
                html.as_bytes(),
                &csp_headers,
            )
        }
        "dom-shell.mjs" => write_response(
            stream,
            "200 OK",
            "application/javascript; charset=utf-8",
            site.bundle.dom_shell_mjs.as_bytes(),
            &[],
        ),
        "manifest.json" => write_response(
            stream,
            "200 OK",
            "application/json; charset=utf-8",
            site.bundle.manifest_json.as_bytes(),
            &[],
        ),
        "app.css" => write_response(
            stream,
            "200 OK",
            "text/css; charset=utf-8",
            site.bundle.app_css.as_bytes(),
            &[],
        ),
        "app.wir" if site.bundle.app_wir.is_some() => write_response(
            stream,
            "200 OK",
            "application/octet-stream",
            site.bundle.app_wir.as_deref().unwrap_or_default(),
            &[],
        ),
        p if p.starts_with("actor-")
            && p.ends_with(".wir")
            && site.bundle.binary_files.contains_key(p) =>
        {
            write_response(
                stream,
                "200 OK",
                "application/octet-stream",
                &site.bundle.binary_files[p],
                &[],
            )
        }
        p if p.starts_with("adapters/")
            && p.ends_with(".mjs")
            && !p.contains("..")
            && site
                .bundle
                .manifest
                .runtime
                .adapters
                .values()
                .any(|a| a.module.trim_start_matches("./") == p)
            && site.bundle.extra_text_files.contains_key(p) =>
        {
            write_response(
                stream,
                "200 OK",
                "application/javascript; charset=utf-8",
                site.bundle.extra_text_files[p].as_bytes(),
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

fn handle_client(mut stream: TcpStream, state: Arc<ServerState>) {
    let Ok(Some((method, path, body))) = read_http_request(&mut stream) else {
        return;
    };

    let csp_headers = [("Content-Security-Policy", STRICT_WASM_CSP)];

    let res = match (method.as_str(), path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => write_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            state.hub_html.as_bytes(),
            &csp_headers,
        ),
        ("GET", "/hub.css") => write_response(
            &mut stream,
            "200 OK",
            "text/css; charset=utf-8",
            HUB_CSS.as_bytes(),
            &[],
        ),
        ("GET", "/d3") => write_response(
            &mut stream,
            "302 Found",
            "text/plain; charset=utf-8",
            b"Redirecting to /d3/",
            &[("Location", "/d3/")],
        ),
        ("GET", "/plotly") => write_response(
            &mut stream,
            "302 Found",
            "text/plain; charset=utf-8",
            b"Redirecting to /plotly/",
            &[("Location", "/plotly/")],
        ),
        ("GET", "/sankey") => write_response(
            &mut stream,
            "302 Found",
            "text/plain; charset=utf-8",
            b"Redirecting to /sankey/",
            &[("Location", "/sankey/")],
        ),
        ("GET", "/force") => write_response(
            &mut stream,
            "302 Found",
            "text/plain; charset=utf-8",
            b"Redirecting to /force/",
            &[("Location", "/force/")],
        ),
        ("GET", p) if p.starts_with("/d3/") => serve_site_asset(
            &mut stream,
            &state.d3,
            &p["/d3/".len()..],
            &state.actor_wasm,
            &state.broker_wasm,
        ),
        ("GET", p) if p.starts_with("/plotly/") => serve_site_asset(
            &mut stream,
            &state.plotly,
            &p["/plotly/".len()..],
            &state.actor_wasm,
            &state.broker_wasm,
        ),
        ("GET", p) if p.starts_with("/sankey/") => serve_site_asset(
            &mut stream,
            &state.sankey,
            &p["/sankey/".len()..],
            &state.actor_wasm,
            &state.broker_wasm,
        ),
        ("GET", p) if p.starts_with("/force/") => serve_site_asset(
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
    let _ = res;
}

fn print_site_summary(site: &CompiledSite) {
    println!(
        "  /{:<7} | WASM {:>5.1} ms | wir={:>6} B | app.css={:>6} B | app.js=0 B | ses.js=0 B | classic app.js={:>6} B + ses.js={:>6} B ({:>5.1} ms) | actors={} | routes={}",
        format!("{}/", site.slug),
        site.wasm_ms,
        site.bundle.total_wir_bytes(),
        site.bundle.app_css.len(),
        site.classic_app_js,
        site.classic_ses_js,
        site.classic_ms,
        site.bundle.manifest.actor_count,
        site.bundle.broker_plans.len(),
    );
}

fn main() -> io::Result<()> {
    let port: u16 = env::args()
        .nth(1)
        .map(|arg| arg.parse::<u16>())
        .transpose()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?
        .unwrap_or(8789);

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (actor_wasm, actor_path, broker_wasm, broker_path) = load_runtime_binaries(&repo_root)?;

    let d3_dataset_json = fs::read(repo_root.join("examples/viz-d3/dataset.json"))?;
    let plotly_dataset_json = fs::read(repo_root.join("examples/viz-plotly/dataset.json"))?;
    let sankey_scenarios = load_sankey_scenarios(&repo_root)?;
    let force_datasets = load_force_datasets(&repo_root)?;

    let compile_root = repo_root.clone();
    let (d3, plotly, sankey, force) = thread::Builder::new()
        .name("wodget-viz-compile".to_owned())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || -> io::Result<(CompiledSite, CompiledSite, CompiledSite, CompiledSite)> {
            let d3 = compile_site(
                &compile_root,
                "d3",
                "examples/viz-d3",
                "/d3/",
                "Meridian D3 Observatory",
                "8 D3-Style Visualization Families",
                "Multi-series line/area, grouped/stacked bars, scatter with regression, squarified treemap, donut/Nightingale rose, force-directed service mesh, calendar heatmap, and regional choropleth cartogram.",
            )?;
            let plotly = compile_site(
                &compile_root,
                "plotly",
                "examples/viz-plotly",
                "/plotly/",
                "Plotly Scientific Studio",
                "8 Plotly-Style Analytical Families",
                "Candlestick OHLC with live WASM SMA-7/SMA-20, box & distribution strip, 2D contour heatmap, scatterpolar radar, financial waterfall bridge, conversion funnel, interactive 3D isometric surface, and radial KPI gauges.",
            )?;
            let sankey = compile_site(
                &compile_root,
                "sankey",
                "examples/viz-sankey",
                "/sankey/",
                "Sankey Flow Analytics Studio",
                "5-Stage Cubic-Bézier Flow Studio",
                "Multi-stage flow-conserving Sankey diagrams across Energy Grid, Enterprise SaaS Finance, and Cloud Edge Telemetry with what-if scenarios, 5-stage multi-hop path isolation, threshold filters, and sortable flow ledger.",
            )?;
            let force = compile_site(
                &compile_root,
                "force",
                "examples/viz-force-graph",
                "/force/",
                "Interactive 60 fps D3 Force Graph",
                "Confined B19 Verlet Physics Canvas",
                "Full D3 force-graph ergonomics: drag any node to pin with live neighbor physics, double-click to release, cursor-centered scroll zoom, canvas pan, live physics sliders, 1-hop/2-hop isolation, and live node injection.",
            )?;
            Ok((d3, plotly, sankey, force))
        })?
        .join()
        .map_err(|_| io::Error::other("compile thread panicked"))??;

    let hub_html = build_hub_html(
        &d3,
        &plotly,
        &sankey,
        &force,
        actor_wasm.len(),
        broker_wasm.len(),
    );

    println!(
        "Wodget Visualization Showcase — Pure WebAssembly Actor Target (0 B app.js, 0 B ses.js)"
    );
    print_site_summary(&force);
    print_site_summary(&d3);
    print_site_summary(&plotly);
    print_site_summary(&sankey);
    println!(
        "  Actor WASM:  {} ({} B)",
        actor_path.display(),
        actor_wasm.len()
    );
    println!(
        "  Broker WASM: {} ({} B)",
        broker_path.display(),
        broker_wasm.len()
    );
    println!(
        "  Datasets:    force={} graphs | d3={} B | plotly={} B | sankey={} scenarios",
        force_datasets.len(),
        d3_dataset_json.len(),
        plotly_dataset_json.len(),
        sankey_scenarios.len()
    );

    let state = Arc::new(ServerState {
        d3,
        plotly,
        sankey,
        force,
        hub_html,
        actor_wasm,
        broker_wasm,
        d3_dataset_json,
        plotly_dataset_json,
        sankey_scenarios,
        force_datasets,
    });

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let listener = TcpListener::bind(addr)?;
    let local = listener.local_addr()?;
    println!("  Listening on: http://{local}/");
    println!("  Press Ctrl+C to stop.");

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let st = Arc::clone(&state);
                thread::spawn(move || handle_client(stream, st));
            }
            Err(err) => {
                eprintln!("accept error: {err}");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn serve_site_asset_serves_declared_force_graph_lazy_adapter_and_rejects_undeclared() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let force = compile_site(
            &root,
            "force",
            "examples/viz-force-graph",
            "/force/",
            "Force Graph",
            "Verlet Canvas",
            "Test",
        )
        .expect("compile viz-force-graph");

        let adapter_ref = force
            .bundle
            .manifest
            .runtime
            .adapters
            .get("force_graph")
            .expect("force_graph adapter ref in manifest");
        assert_eq!(adapter_ref.module, "./adapters/force-graph.mjs");

        let fetch_asset = |rel: &str| -> String {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
            let addr = listener.local_addr().unwrap();
            let rel_owned = rel.to_owned();
            let client = thread::spawn(move || {
                let mut conn = TcpStream::connect(addr).expect("connect");
                let mut buf = Vec::new();
                conn.read_to_end(&mut buf).expect("read response");
                String::from_utf8(buf).expect("utf-8 http response")
            });
            let (mut server_stream, _) = listener.accept().expect("accept");
            serve_site_asset(&mut server_stream, &force, &rel_owned, b"", b"")
                .expect("serve_site_asset");
            drop(server_stream);
            client.join().expect("join client")
        };

        let ok_resp = fetch_asset("adapters/force-graph.mjs");
        let (headers, body) = ok_resp.split_once("\r\n\r\n").expect("http headers + body");
        assert!(
            headers.starts_with("HTTP/1.1 200 OK\r\n"),
            "expected 200 OK for adapters/force-graph.mjs, got: {headers}"
        );
        assert!(headers.contains("Content-Type: application/javascript; charset=utf-8"));
        assert_eq!(body.len(), adapter_ref.bytes);
        let mut hasher = Sha256::new();
        hasher.update(body.as_bytes());
        let actual_sha = format!("{:x}", hasher.finalize());
        assert_eq!(actual_sha, adapter_ref.sha256);

        let missing_resp = fetch_asset("adapters/undeclared.mjs");
        assert!(missing_resp.starts_with("HTTP/1.1 404 Not Found\r\n"));

        let trav_resp = fetch_asset("adapters/../app.css");
        assert!(trav_resp.starts_with("HTTP/1.1 404 Not Found\r\n"));
    }
}
