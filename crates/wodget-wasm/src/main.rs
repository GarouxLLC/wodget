//! Read one JSON compile request from standard input and write the JSON
//! response to standard output. Built for `wasm32-wasip1`, this runs in a
//! browser under a minimal WASI host; built natively, it is the same program.

use std::io::{Read, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut input = Vec::new();
    let limit = wodget_wasm::MAX_REQUEST_BYTES as u64 + 1;
    if let Err(error) = std::io::stdin().take(limit).read_to_end(&mut input) {
        eprintln!("cannot read request: {error}");
        return ExitCode::FAILURE;
    }
    let output = wodget_wasm::handle(&input);
    let mut stdout = std::io::stdout().lock();
    if stdout
        .write_all(&output)
        .and_then(|()| stdout.flush())
        .is_err()
    {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
