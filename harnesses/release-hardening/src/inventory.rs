//! Generate candidate source pins for the scoped fetch and WASM confinement
//! surface. Pin generation is not review and never upgrades a proof or
//! runtime-refinement status.
use crate::{digest, gate, sources};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const TABLE: &str = "src/providers/neutral/fetch_profile/sources.rs";
const PINS_FILE: &str = "verification/actor-fetch/runtime-sources.json";

/// Recursive `.rs` source roots belonging to the scoped fetch & WASM
/// confinement surface.
const SCOPED_SOURCE_DIRS: &[&str] = &[
    "crates/flow-kernel-checked/src",
    "crates/fetch-boundary-checked/src",
    "crates/actor-broker-checked/src",
    "crates/actor-wasm-runtime/src",
    "crates/fetch-broker-wasm/src",
    "crates/wodget-dom-vocab/src",
    "crates/gateway-capability-wasm/src",
    "crates/wodget-ssr/src",
    "src/providers/neutral",
    "src/boundary",
    "src/backends/wasm",
    "src/runtime",
];

/// Explicit pinned files belonging to the scoped fetch & WASM confinement
/// surface.
const SCOPED_EXPLICIT_FILES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "vendor/ses-2.3.0.umd.min.js",
    "vendor/SES-LICENSE",
    "crates/flow-kernel-checked/Cargo.toml",
    "crates/flow-kernel-checked/Cargo.lock",
    "crates/fetch-boundary-checked/Cargo.toml",
    "crates/fetch-boundary-checked/Cargo.lock",
    "crates/actor-broker-checked/Cargo.toml",
    "crates/actor-broker-checked/Cargo.lock",
    "crates/actor-wasm-runtime/Cargo.toml",
    "crates/actor-wasm-runtime/Cargo.lock",
    "crates/fetch-broker-wasm/Cargo.toml",
    "crates/fetch-broker-wasm/Cargo.lock",
    "crates/wodget-dom-vocab/Cargo.toml",
    "crates/wodget-dom-vocab/Cargo.lock",
    "crates/gateway-capability-wasm/Cargo.toml",
    "crates/gateway-capability-wasm/Cargo.lock",
    "crates/wodget-ssr/Cargo.toml",
    "crates/wodget-ssr/Cargo.lock",
    "src/backends/web/mod.rs",
    "src/backends/web/embed.rs",
    "src/backends/web/javascript.rs",
    "src/backends/web/formatting.rs",
    "src/backends/web/formatting.js",
    "src/backends/web/bootstrap.rs",
    "src/backends/web/dom.rs",
    "src/backends/web/patch.rs",
    "src/backends/web/patch.mjs",
    "src/backends/web/move_child.mjs",
    "src/backends/web/page.html",
    "src/backends/web/host.rs",
    "src/backends/web/host_adapters.rs",
    "crates/document-preview/lib.rs",
    "src/backends/web/document_preview.rs",
    "src/backends/web/preview.mjs",
    "src/backends/web/navigation_service.mjs",
    "src/backends/web/session_service.mjs",
    "src/backends/web/preview_web.mjs",
    "src/backends/web/preview_vm.mjs",
    "src/backends/web/services.rs",
    "src/backends/web/html.rs",
    "src/backends/web/default-document-attributes.html",
    "src/backends/web/document-attributes.html",
    "src/language/document.rs",
    "src/backends/web/navigation.rs",
    "src/backends/web/navigation_runtime.rs",
    "src/backends/web/static_execution.rs",
    "src/providers/mod.rs",
    "src/providers/host.rs",
    "src/providers/wire.rs",
    "src/limits.rs",
    "src/language/check.rs",
    "src/language/authority.rs",
    "src/language/stdlib.rs",
    "src/values/functional.js",
    "src/source_files.rs",
    "src/server.rs",
    "src/main.rs",
    "src/flow_contract/verified_bridge.rs",
    "src/flow_contract/kernel.rs",
];

pub fn collect_scoped_paths(root: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut files = Vec::new();
    for directory in SCOPED_SOURCE_DIRS {
        sources(&root.join(directory), &mut files)?;
    }
    // Browser compiler inputs must stay pinned even when they move out
    // of Rust literals. Keep the formal Rust source walker unchanged.
    for dir in [
        "src/backends/wasm/dom_shell/assets",
        "crates/wodget-ssr/src/shell",
    ] {
        collect_browser_assets(&root.join(dir), &mut files)?;
    }
    let mut unique = BTreeSet::new();
    for path in files {
        let rel = path
            .strip_prefix(root)?
            .to_string_lossy()
            .replace('\\', "/");
        unique.insert(rel);
    }
    for path in SCOPED_EXPLICIT_FILES {
        gate::ordinary_file(&root.join(path))?;
        unique.insert((*path).to_owned());
    }
    if !unique.contains(TABLE) {
        return Err("source inventory table missing".into());
    }
    Ok(unique.into_iter().collect())
}

fn collect_browser_assets(
    dir: &Path,
    files: &mut Vec<std::path::PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    gate::ordinary_file(dir)?;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        gate::ordinary_file(&path)?;
        if path.is_dir() {
            collect_browser_assets(&path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

struct GeneratedInventory {
    table: Vec<u8>,
    pins_json: Vec<u8>,
    count: usize,
}

fn generate_contents(
    root: &Path,
    staging_file: &Path,
) -> Result<GeneratedInventory, Box<dyn std::error::Error>> {
    let paths = collect_scoped_paths(root)?;
    let mut table = String::from(
        "//! Generated candidate source inventory; see release-hardening fetch-inventory.\n\npub(super) const SOURCES: &[(&str, &[u8])] = &[\n",
    );
    for path in &paths {
        let literal = serde_json::to_string(path)?;
        table.push_str(&format!(
            "    ({literal}, include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/\", {literal}))),\n"
        ));
    }
    table.push_str("];\n");
    // Match rustfmt before hashing the self-including table. It is included as
    // bytes, never recursively expanded Rust source.
    fs::write(staging_file, table)?;
    let status = std::process::Command::new("rustup")
        .args(["run", "1.99.1", "rustfmt", "--edition", "2024"])
        .arg(staging_file)
        .status()?;
    if !status.success() {
        return Err("inventory formatting failed".into());
    }
    let formatted_table = fs::read(staging_file)?;
    let mut pins = BTreeMap::new();
    for path in &paths {
        gate::ordinary_file(&root.join(path))?;
        let bytes = if path == TABLE {
            formatted_table.clone()
        } else {
            fs::read(root.join(path))?
        };
        let text = std::str::from_utf8(&bytes)?.replace("\r\n", "\n");
        pins.insert(path, digest(text.as_bytes()));
    }
    let pins_json = serde_json::to_vec_pretty(&json!({
        "schema_version": 1,
        "normalization": "utf8-crlf-to-lf",
        "sources": pins
    }))?;
    Ok(GeneratedInventory {
        table: formatted_table,
        pins_json,
        count: paths.len(),
    })
}

pub fn run(root: &Path, output: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let root = root.canonicalize()?;
    if output.exists() {
        return Err("inventory output must be a new directory".into());
    }
    fs::create_dir_all(output)?;
    let generated = output.join("sources.rs");
    let result = generate_contents(&root, &generated)?;
    fs::write(output.join("runtime-sources.json"), result.pins_json)?;
    println!(
        "Generated {} scoped candidate source pins; review before adopting",
        result.count
    );
    Ok(())
}

pub fn run_in_place(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let root = root.canonicalize()?;
    let staging = std::env::temp_dir().join(format!(
        "wodget-fetch-inventory-{}-{}.rs",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let result = generate_contents(&root, &staging);
    let _ = fs::remove_file(&staging);
    let generated = result?;
    fs::write(root.join(TABLE), generated.table)?;
    fs::write(root.join(PINS_FILE), generated.pins_json)?;
    println!(
        "Updated {} scoped source pins in {TABLE} and {PINS_FILE}; review before adopting",
        generated.count
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn scoped_inventory_includes_confinement_surface_and_excludes_unrelated_compiler_files() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap();
        let paths: BTreeSet<String> = collect_scoped_paths(&root).unwrap().into_iter().collect();
        for required in [
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "vendor/ses-2.3.0.umd.min.js",
            "vendor/SES-LICENSE",
            "crates/flow-kernel-checked/src/lib.rs",
            "crates/fetch-boundary-checked/src/lib.rs",
            "crates/actor-broker-checked/Cargo.toml",
            "crates/actor-broker-checked/Cargo.lock",
            "crates/actor-broker-checked/src/lib.rs",
            "crates/actor-wasm-runtime/src/vm.rs",
            "crates/fetch-broker-wasm/src/wire.rs",
            "crates/fetch-broker-wasm/src/dom_broker.rs",
            "crates/fetch-broker-wasm/src/hydration.rs",
            "crates/wodget-dom-vocab/Cargo.toml",
            "crates/wodget-dom-vocab/Cargo.lock",
            "crates/wodget-dom-vocab/src/lib.rs",
            "crates/gateway-capability-wasm/src/engine.rs",
            "crates/wodget-ssr/Cargo.toml",
            "crates/wodget-ssr/Cargo.lock",
            "crates/wodget-ssr/src/lib.rs",
            "src/providers/mod.rs",
            "src/providers/host.rs",
            "src/providers/wire.rs",
            "src/providers/neutral/fetch_profile.rs",
            "src/providers/neutral/fetch_profile/sources.rs",
            "src/boundary/admission.rs",
            "src/runtime/authority.rs",
            "src/runtime/broker.rs",
            "src/runtime/provider.rs",
            "src/runtime/provider_transport.rs",
            "src/runtime/scheduler.rs",
            "src/backends/web/mod.rs",
            "src/backends/web/embed.rs",
            "src/backends/web/javascript.rs",
            "src/backends/web/formatting.rs",
            "src/backends/web/formatting.js",
            "src/backends/web/bootstrap.rs",
            "src/backends/web/dom.rs",
            "src/backends/web/patch.rs",
            "src/backends/web/host.rs",
            "src/backends/web/host_adapters.rs",
            "src/backends/web/services.rs",
            "src/backends/web/html.rs",
            "src/backends/web/navigation.rs",
            "src/backends/web/navigation_runtime.rs",
            "src/backends/web/static_execution.rs",
            "src/backends/wasm/mod.rs",
            "src/backends/wasm/dom_shell/assets/host/bridge.mjs",
            "src/backends/wasm/dom_shell/assets/page/index.html",
            "src/backends/wasm/dom_shell/assets/page/base.css",
            "src/backends/wasm/dom_shell/assets/precomputed/0000.mjs",
            "crates/wodget-ssr/src/shell/actor_replay.html",
            "src/limits.rs",
            "src/language/check.rs",
            "src/language/authority.rs",
            "src/language/stdlib.rs",
            "src/values/functional.js",
            "src/source_files.rs",
            "src/server.rs",
            "src/main.rs",
            "src/flow_contract/verified_bridge.rs",
            "src/flow_contract/kernel.rs",
        ] {
            assert!(paths.contains(required), "missing scoped path: {required}");
        }
        for excluded in [
            "src/language/parser.rs",
            "src/language/lexer.rs",
            "src/language/formatter/mod.rs",
            "src/values/formatting/mod.rs",
            "src/backends/web/css.rs",
            "src/backends/web/styles.rs",
            "src/flow_contract/parse.rs",
        ] {
            assert!(
                !paths.contains(excluded),
                "unexpected unrelated path: {excluded}"
            );
        }
    }
}
