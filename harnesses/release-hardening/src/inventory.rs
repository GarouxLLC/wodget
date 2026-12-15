//! Generate candidate source pins for review. Pin generation is not review and
//! never upgrades a proof or runtime-refinement status.
use crate::{digest, gate, sources};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path};

const TABLE: &str = "src/providers/neutral/fetch_profile/sources.rs";

pub fn run(root: &Path, output: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let root = root.canonicalize()?;
    if output.exists() {
        return Err("inventory output must be a new directory".into());
    }
    let mut files = Vec::new();
    for directory in [
        "src",
        "crates/flow-kernel-checked/src",
        "crates/fetch-boundary-checked/src",
        "crates/actor-wasm-runtime/src",
        "crates/fetch-broker-wasm/src",
        "crates/gateway-capability-wasm/src",
    ] {
        sources(&root.join(directory), &mut files)?;
    }
    let mut paths = files
        .iter()
        .map(|p| {
            p.strip_prefix(&root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for path in [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "crates/flow-kernel-checked/Cargo.toml",
        "crates/flow-kernel-checked/Cargo.lock",
        "crates/fetch-boundary-checked/Cargo.toml",
        "crates/fetch-boundary-checked/Cargo.lock",
        "crates/actor-wasm-runtime/Cargo.toml",
        "crates/actor-wasm-runtime/Cargo.lock",
        "crates/fetch-broker-wasm/Cargo.toml",
        "crates/fetch-broker-wasm/Cargo.lock",
        "crates/gateway-capability-wasm/Cargo.toml",
        "crates/gateway-capability-wasm/Cargo.lock",
        "vendor/ses-2.3.0.umd.min.js",
        "vendor/SES-LICENSE",
    ] {
        paths.push(path.into());
    }
    if !paths.iter().any(|p| p == TABLE) {
        return Err("source inventory table missing".into());
    }
    paths.sort();
    let mut table = String::from("//! Generated candidate source inventory; see release-hardening fetch-inventory.\n\npub(super) const SOURCES: &[(&str, &[u8])] = &[\n");
    for path in &paths {
        let literal = serde_json::to_string(path)?;
        table.push_str(&format!("    ({literal}, include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/\", {literal}))),\n"));
    }
    table.push_str("];\n");
    // Match rustfmt before hashing the self-including table. It is included as
    // bytes, never recursively expanded Rust source.
    fs::create_dir_all(output)?;
    let generated = output.join("sources.rs");
    fs::write(&generated, table)?;
    let status = std::process::Command::new("rustup")
        .args(["run", "1.99.1", "rustfmt", "--edition", "2024"])
        .arg(&generated)
        .status()?;
    if !status.success() {
        return Err("inventory formatting failed".into());
    }
    let table = fs::read(&generated)?;
    let mut pins = BTreeMap::new();
    for path in &paths {
        gate::ordinary_file(&root.join(path))?;
        let bytes = if path == TABLE {
            table.clone()
        } else {
            fs::read(root.join(path))?
        };
        let text = std::str::from_utf8(&bytes)?.replace("\r\n", "\n");
        pins.insert(path, digest(text.as_bytes()));
    }
    fs::write(
        output.join("runtime-sources.json"),
        serde_json::to_vec_pretty(&json!({
            "schema_version":1,"normalization":"utf8-crlf-to-lf","sources":pins
        }))?,
    )?;
    println!(
        "Generated {} candidate source pins; review before adopting",
        paths.len()
    );
    Ok(())
}
