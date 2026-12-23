//! CLI server for Wodget chunked HTML streaming SSR (`wodget-ssr`).
//!
//! Usage:
//!   wodget-ssr serve <BUNDLE_DIR> [PORT] [--fixture] [--deadline-ms=250]

#![forbid(unsafe_code)]

use std::{env, net::TcpListener, path::PathBuf, process, sync::Arc};
use wodget_ssr::{SsrBundle, SsrServerOptions, serve_blocking};

const USAGE: &str = "Usage: wodget-ssr serve <BUNDLE_DIR> [PORT] [--fixture] [--deadline-ms=250]";

fn main() {
    if let Err(err) = run(env::args().skip(1).collect()) {
        eprintln!("wodget-ssr: {err}");
        process::exit(1);
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    if args[0] != "serve" {
        return Err(format!("unknown subcommand `{}`\n{USAGE}", args[0]));
    }

    let mut bundle_dir: Option<PathBuf> = None;
    let mut port: u16 = 8080;
    let mut port_set = false;
    let mut enable_fixture = false;
    let mut deadline_ms: u64 = 250;

    let mut idx = 1;
    while idx < args.len() {
        let arg = &args[idx];
        if arg == "--fixture" {
            enable_fixture = true;
        } else if let Some(val) = arg.strip_prefix("--deadline-ms=") {
            deadline_ms = val
                .parse::<u64>()
                .map_err(|_| format!("invalid --deadline-ms value `{val}`"))?;
        } else if arg == "--deadline-ms" {
            idx += 1;
            let val = args
                .get(idx)
                .ok_or_else(|| "missing value after --deadline-ms".to_owned())?;
            deadline_ms = val
                .parse::<u64>()
                .map_err(|_| format!("invalid --deadline-ms value `{val}`"))?;
        } else if arg.starts_with("--") {
            return Err(format!("unknown flag `{arg}`\n{USAGE}"));
        } else if bundle_dir.is_none() {
            bundle_dir = Some(PathBuf::from(arg));
        } else if !port_set {
            port = arg
                .parse::<u16>()
                .map_err(|_| format!("invalid port `{arg}`"))?;
            port_set = true;
        } else {
            return Err(format!("unexpected positional argument `{arg}`\n{USAGE}"));
        }
        idx += 1;
    }

    let bundle_dir = bundle_dir.ok_or_else(|| format!("missing <BUNDLE_DIR>\n{USAGE}"))?;
    let bundle = Arc::new(
        SsrBundle::load_from_dir(&bundle_dir)
            .map_err(|e| format!("failed to load bundle from {}: {e}", bundle_dir.display()))?,
    );
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("failed to bind 127.0.0.1:{port}: {e}"))?;
    let bound_addr = listener
        .local_addr()
        .map_err(|e| format!("failed to read bound address: {e}"))?;
    let base = if bundle.manifest.base_path.is_empty() {
        "/"
    } else {
        bundle.manifest.base_path.as_str()
    };

    let options = if enable_fixture {
        SsrServerOptions::with_fixture(deadline_ms).0
    } else {
        SsrServerOptions::static_only(deadline_ms)
    };

    println!(
        "Wodget SSR: http://{bound_addr}{base} (deadline={}ms, fixture={enable_fixture}, Ctrl+C to stop)",
        options.deadline_ms
    );

    serve_blocking(bundle, listener, options).map_err(|e| format!("server error: {e}"))
}
