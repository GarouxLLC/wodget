//! Static web assets and WASM broker binary locator for the prototype.

use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

pub const INDEX_HTML: &str = include_str!("web/index.html");
pub const STYLES_CSS: &str = include_str!("web/styles.css");
pub const SHELL_JS: &str = include_str!("web/shell.js");
pub const BROKER_BRIDGE_JS: &str = include_str!("web/broker-bridge.js");

/// Resolves the compiled `fetch_broker_wasm.wasm` artifact path:
/// 1. `WODGET_BROKER_WASM` environment variable if explicitly set.
/// 2. `crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm`.
/// 3. `crates/fetch-broker-wasm/target/wasm32-unknown-unknown/release/fetch_broker_wasm.wasm`.
///
/// If none exist yet and `crates/fetch-broker-wasm/Cargo.toml` is present,
/// builds the `wasm32-wasip1` release artifact using the repo-pinned toolchain.
pub fn locate_or_build_wasm(repo_root: &Path) -> io::Result<PathBuf> {
    if let Some(explicit) = env::var_os("WODGET_BROKER_WASM") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Ok(path);
        }
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("WODGET_BROKER_WASM does not exist: {}", path.display()),
        ));
    }

    let candidates = [
        repo_root
            .join("crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm"),
        repo_root.join(
            "crates/fetch-broker-wasm/target/wasm32-unknown-unknown/release/fetch_broker_wasm.wasm",
        ),
    ];
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }

    let manifest = repo_root.join("crates/fetch-broker-wasm/Cargo.toml");
    if manifest.is_file() {
        let status = Command::new("cargo")
            .args([
                "build",
                "--locked",
                "--release",
                "--target",
                "wasm32-wasip1",
                "--manifest-path",
            ])
            .arg(&manifest)
            .status()?;
        if status.success() && candidates[0].is_file() {
            return Ok(candidates[0].clone());
        }
        return Err(io::Error::other(
            "failed to build crates/fetch-broker-wasm for wasm32-wasip1",
        ));
    }

    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "fetch_broker_wasm.wasm not found; build crates/fetch-broker-wasm or set WODGET_BROKER_WASM",
    ))
}

pub fn build_static_files(wasm_bytes: Vec<u8>) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    files.insert("index.html".to_owned(), INDEX_HTML.as_bytes().to_vec());
    files.insert("styles.css".to_owned(), STYLES_CSS.as_bytes().to_vec());
    files.insert("shell.js".to_owned(), SHELL_JS.as_bytes().to_vec());
    files.insert(
        "broker-bridge.js".to_owned(),
        BROKER_BRIDGE_JS.as_bytes().to_vec(),
    );
    files.insert("fetch_broker_wasm.wasm".to_owned(), wasm_bytes);
    files
}

pub fn load_static_files(repo_root: &Path) -> io::Result<(BTreeMap<String, Vec<u8>>, PathBuf)> {
    let wasm_path = locate_or_build_wasm(repo_root)?;
    let wasm_bytes = fs::read(&wasm_path)?;
    if wasm_bytes.len() < 8 || &wasm_bytes[..4] != b"\0asm" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid WASM magic in {}", wasm_path.display()),
        ));
    }
    Ok((build_static_files(wasm_bytes), wasm_path))
}
