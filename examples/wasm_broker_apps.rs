//! Runnable local loopback showcase of 3 real compiled Wodget transactional
//! example applications (`crm`, `crm-board`, and `plan-review`) mediated by the
//! Verus-verified `fetch-boundary-checked` security broker compiled to WebAssembly
//! (`fetch_broker_wasm.wasm`).
//!
//! Usage:
//!   cargo run --locked --example wasm_broker_apps -- [PORT]
//!
//! Set `WODGET_BROKER_WASM=/path/to/fetch_broker_wasm.wasm` to override the
//! default `crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm`.

#[path = "wasm-broker-apps/compiler.rs"]
mod compiler;
#[path = "wasm-broker-apps/server.rs"]
mod server;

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
    let (wasm_bytes, wasm_path) = compiler::load_wasm_bytes(&repo_root)?;
    let wasm_size = wasm_bytes.len();

    let apps = compiler::compile_all_apps(&repo_root)
        .map_err(|err| io::Error::other(format!("failed to compile showcase apps: {err}")))?;

    let summaries: Vec<(String, String, usize, usize)> = apps
        .iter()
        .map(|app| {
            (
                app.spec.label.to_owned(),
                app.spec.base_path.to_owned(),
                app.actor_count,
                app.broker_plans.len(),
            )
        })
        .collect();

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let srv = server::ShowcaseServer::start(addr, apps, wasm_bytes)?;

    println!("Wodget Real Apps + Verified WASM Security Broker Showcase");
    println!("  WASM:  {} ({} bytes)", wasm_path.display(), wasm_size);
    for (label, base_path, actors, plans) in summaries {
        println!(
            "  App:   {label:<15} {}{base_path}  ({actors} actors, {plans} verified HTTP plans)",
            srv.origin()
        );
    }
    println!("  Press Ctrl+C to stop.");

    loop {
        thread::sleep(Duration::from_secs(60));
    }
}
