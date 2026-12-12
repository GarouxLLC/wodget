//! Runnable local loopback showcase of real compiled Wodget applications running
//! their entire actor logic, expressions, actions, state, resources, and VDOM diffing
//! inside `actor_wasm_runtime.wasm`, mediated at the effect boundary by the Verus-verified
//! `O(1)` `fetch_broker_wasm.wasm`, with ZERO compiled actor JS and ZERO `ses.js`.
//!
//! Usage:
//!   cargo run --locked --example wasm_actor_prototype -- [PORT]
//!
//! Optional env overrides:
//!   WODGET_ACTOR_WASM=/path/to/actor_wasm_runtime.wasm
//!   WODGET_BROKER_WASM=/path/to/fetch_broker_wasm.wasm

#[path = "wasm-actor-prototype/compiler.rs"]
mod compiler;
#[path = "wasm-actor-prototype/ir_encoder.rs"]
mod ir_encoder;
#[path = "wasm-actor-prototype/server.rs"]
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
    let (actor_wasm_bytes, actor_wasm_path) = compiler::load_actor_wasm_bytes(&repo_root)?;
    let (broker_wasm_bytes, broker_wasm_path) = compiler::load_broker_wasm_bytes(&repo_root)?;

    let actor_wasm_size = actor_wasm_bytes.len();
    let broker_wasm_size = broker_wasm_bytes.len();

    let apps = compiler::compile_all_wasm_apps(&repo_root)
        .map_err(|err| io::Error::other(format!("failed to compile WASM actor apps: {err}")))?;

    let summaries: Vec<_> = apps
        .iter()
        .map(|app| {
            (
                app.spec.label,
                app.spec.base_path,
                app.app_wir.len(),
                app.broker_plans.len(),
                app.baseline_app_js_bytes,
                app.baseline_ses_js_bytes,
            )
        })
        .collect();

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let srv = server::ActorShowcaseServer::start(addr, apps, actor_wasm_bytes, broker_wasm_bytes)?;

    println!("Wodget Two-WASM-Module Actor Showcase (0 B compiled actor JS, 0 B ses.js)");
    println!(
        "  Actor WASM:  {} ({actor_wasm_size} bytes)",
        actor_wasm_path.display()
    );
    println!(
        "  Broker WASM: {} ({broker_wasm_size} bytes)",
        broker_wasm_path.display()
    );
    for (label, base_path, wir_bytes, plans, old_app_js, old_ses_js) in summaries {
        println!(
            "  App: {label:<16} {}{base_path}  ({wir_bytes} B .wir, {plans} verified plans; eliminated {old_app_js} B app.js + {old_ses_js} B ses.js)",
            srv.origin()
        );
    }
    println!("  Press Ctrl+C to stop.");

    loop {
        thread::sleep(Duration::from_secs(60));
    }
}
