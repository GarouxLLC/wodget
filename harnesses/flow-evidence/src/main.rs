//! Isolated runner: depends on the production compiler, not verifier/audit
//! tooling, so extra syntax-parser features cannot alter its build graph.
mod evidence;
use sha2::{Digest, Sha256};
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: flow-evidence CASES NEW_OUTPUT".into());
    }
    evidence::run(
        std::path::Path::new(&args[0]),
        std::path::Path::new(&args[1]),
    )
}
fn main() {
    let result = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| run().map_err(|e| e.to_string()))
        .map_err(|e| e.to_string())
        .and_then(|worker| worker.join().map_err(|_| "evidence runner panicked".into()))
        .and_then(|r| r);
    if let Err(error) = result {
        eprintln!("evidence: {error}");
        std::process::exit(1);
    }
}
