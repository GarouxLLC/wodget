//! Runnable local loopback prototype server demonstrating the architectural
//! separation between Wodget's thin synchronous JS DOM shell (0 WASM calls on
//! typing/UI) and the Verus-verified `fetch-boundary-checked` security broker
//! compiled to WebAssembly (`fetch_broker_wasm.wasm`).
//!
//! Usage:
//!   cargo run --locked --example wasm_broker_prototype -- [PORT]
//!
//! Set `WODGET_BROKER_WASM=/path/to/fetch_broker_wasm.wasm` to override the
//! default `crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm`.

#[path = "wasm-broker-prototype/assets.rs"]
mod assets;
#[path = "wasm-broker-prototype/server.rs"]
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
    let (files, wasm_path) = assets::load_static_files(&repo_root)?;
    let wasm_size = files["fetch_broker_wasm.wasm"].len();

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let srv = server::PrototypeServer::start(addr, files)?;

    println!("Wodget WASM Security Broker Prototype");
    println!("  URL:   {}/", srv.origin());
    println!("  WASM:  {} ({} bytes)", wasm_path.display(), wasm_size);
    println!("  Press Ctrl+C to stop.");

    loop {
        thread::sleep(Duration::from_secs(60));
    }
}
