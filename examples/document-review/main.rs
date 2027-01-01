//! Keep the SDK, TLS and SSR dependencies out of the compiler.
use std::process::{Command, ExitCode};
fn main() -> std::io::Result<ExitCode> {
    let root = env!("CARGO_MANIFEST_DIR");
    let status = Command::new(env!("CARGO"))
        .current_dir(root)
        .args([
            "build",
            "--locked",
            "--release",
            "--manifest-path",
            "crates/transfer-runtime/Cargo.toml",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .status()?;
    if !status.success() {
        return Ok(ExitCode::FAILURE);
    }
    let status = Command::new(env!("CARGO"))
        .current_dir(root)
        .args([
            "run",
            "--locked",
            "--manifest-path",
            "crates/transfer-provider-tests/Cargo.toml",
            "--example",
            "review",
            "--",
        ])
        .args(std::env::args_os().skip(1))
        .status()?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
