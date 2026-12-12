//! Runnable local loopback showcase & head-to-head Classic JS+SES vs. Two-WASM-Module
//! Actor benchmark server across 11 real Wodget applications (`crm`, `wodget-site`,
//! `interactive-map`, `ui-tabs`, `ui-listbox`, `ui-combobox`, `ui-menu`, `ui-notices`,
//! `ui-controls`, `crm-board`, and `p5-company`).
//!
//! Usage:
//!   cargo run --locked --example wasm_actor_prototype -- [PORT]
//!
//! Optional env overrides:
//!   WODGET_ACTOR_WASM=/path/to/actor_wasm_runtime.wasm
//!   WODGET_BROKER_WASM=/path/to/fetch_broker_wasm.wasm

#[path = "wasm-actor-prototype/compiler.rs"]
mod compiler;
#[path = "wasm-actor-prototype/gzip.rs"]
mod gzip;
#[path = "wasm-actor-prototype/ir_encoder.rs"]
mod ir_encoder;
#[path = "wasm-actor-prototype/server.rs"]
mod server;
#[path = "wasm-actor-prototype/site_app.rs"]
mod site_app;

use std::{
    env, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    thread,
    time::Duration,
};

fn main() -> io::Result<()> {
    let port: u16 = env::args()
        .nth(1)
        .map(|arg| arg.parse::<u16>())
        .transpose()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?
        .unwrap_or(0);

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (actor_wasm_bytes, actor_wasm_path) = compiler::load_actor_wasm_bytes(&repo_root)?;
    let (broker_wasm_bytes, broker_wasm_path) = compiler::load_broker_wasm_bytes(&repo_root)?;

    let actor_wasm_size = actor_wasm_bytes.len();
    let actor_wasm_gz = gzip::gzip_size(&actor_wasm_bytes);
    let broker_wasm_size = broker_wasm_bytes.len();
    let broker_wasm_gz = gzip::gzip_size(&broker_wasm_bytes);

    let apps = compiler::compile_all_wasm_apps(&repo_root)
        .map_err(|err| io::Error::other(format!("failed to compile WASM actor apps: {err}")))?;

    let summaries: Vec<_> = apps
        .iter()
        .map(|app| {
            (
                app.spec.label,
                app.spec.base_path,
                app.spec.classic_base_path,
                app.app_wir.len(),
                app.sizes.wasm_wir_gz,
                app.broker_plans.len(),
                app.baseline_app_js_bytes,
                app.baseline_ses_js_bytes,
            )
        })
        .collect();

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let srv = server::ActorShowcaseServer::start_with_repo_root(
        addr,
        apps,
        actor_wasm_bytes,
        broker_wasm_bytes,
        Some(&repo_root),
    )?;

    println!("Wodget Two-WASM-Module Actor Showcase & Classic JS+SES Benchmark Server");
    println!(
        "  Actor WASM:  {} ({actor_wasm_size} B raw / {actor_wasm_gz} B gz)",
        actor_wasm_path.display()
    );
    println!(
        "  Broker WASM: {} ({broker_wasm_size} B raw / {broker_wasm_gz} B gz)",
        broker_wasm_path.display()
    );
    for (label, base_path, classic_path, wir_bytes, wir_gz, plans, old_app_js, old_ses_js) in
        summaries
    {
        println!(
            "  App: {label:<16} WASM={}{base_path}  Classic={}{classic_path}  ({wir_bytes} B / {wir_gz} B gz .wir, {plans} routes; eliminated {old_app_js} B app.js + {old_ses_js} B ses.js)",
            srv.origin(),
            srv.origin()
        );
    }
    println!("  Press Ctrl+C to stop.");

    loop {
        thread::sleep(Duration::from_secs(60));
    }
}
