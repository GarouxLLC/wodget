//! Ordinary Cargo build identity: audited target, locked dependencies, source snapshot.
use crate::{digest, gate, process};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
type Error = Box<dyn std::error::Error>;

#[cfg(test)]
pub fn manifests(root_text: &str, core_text: &str) -> Result<(), Error> {
    manifests_named(
        root_text,
        core_text,
        "flow-kernel-checked",
        "crates/flow-kernel-checked",
        true,
    )
}

pub fn manifests_named(
    root_text: &str,
    core_text: &str,
    name: &str,
    crate_dir: &str,
    root_dependency: bool,
) -> Result<(), Error> {
    let root: toml::Value = toml::from_str(root_text)?;
    let core: toml::Value = toml::from_str(core_text)?;
    for manifest in [&root, &core] {
        for key in ["lib", "bin", "target", "patch", "replace", "workspace"] {
            if manifest.get(key).is_some() {
                return Err(format!("unreviewed Cargo build selection: {key}").into());
            }
        }
        let package = manifest.get("package").ok_or("missing package")?;
        for key in ["build", "links", "default-run", "autolib", "autobins"] {
            if package.get(key).is_some() {
                return Err(format!("unreviewed Cargo package selection: {key}").into());
            }
        }
    }
    if core.get("features").is_some()
        || core.get("build-dependencies").is_some()
        || core.get("dev-dependencies").is_some()
    {
        return Err("unreviewed checked-crate features/dependencies".into());
    }
    let deps = core
        .get("dependencies")
        .and_then(toml::Value::as_table)
        .ok_or("missing core dependencies")?;
    if deps.len() != 1
        || deps.get("vstd").and_then(toml::Value::as_str) != Some("=0.0.0-2026-11-01-0251")
    {
        return Err("checked-crate dependency identity changed".into());
    }
    if root_dependency {
        let dep = root
            .get("dependencies")
            .and_then(|d| d.get(name))
            .and_then(toml::Value::as_table)
            .ok_or("missing unconditional checked-crate dependency")?;
        if dep.len() != 1 || dep.get("path").and_then(toml::Value::as_str) != Some(crate_dir) {
            return Err(
                "production compiler does not select the reviewed checked-crate path".into(),
            );
        }
    }
    Ok(())
}

fn config_free(start: &Path) -> Result<(), Error> {
    for parent in start.ancestors() {
        for name in ["config", "config.toml"] {
            if parent.join(".cargo").join(name).exists() {
                return Err("unreviewed ancestor Cargo configuration".into());
            }
        }
    }
    let cargo_home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|home| PathBuf::from(home).join(".cargo"))
        })
        .ok_or("cannot identify Cargo configuration home")?;
    for name in ["config", "config.toml"] {
        if cargo_home.join(name).exists() {
            return Err("unreviewed user Cargo configuration".into());
        }
    }
    Ok(())
}

pub fn cargo(root: &Path) -> Result<Command, Error> {
    config_free(root)?;
    let mut command = Command::new("rustup");
    command.args(["run", "1.99.1", "cargo"]).current_dir(root);
    for (name, _) in env::vars_os() {
        let text = name.to_string_lossy();
        if (text.starts_with("CARGO_")
            || text.starts_with("RUST")
            || text.starts_with("VERUS_")
            || text.starts_with("__VERUS"))
            && !matches!(text.as_ref(), "CARGO_HOME" | "RUSTUP_HOME")
        {
            command.env_remove(name);
        }
    }
    command.env("RUSTUP_TOOLCHAIN", "1.99.1");
    Ok(command)
}

fn copy(
    root: &Path,
    relative: &Path,
    destination: &Path,
    hashes: &mut BTreeMap<String, String>,
) -> Result<(), Error> {
    let source = root.join(relative);
    gate::ordinary_file(&source)?;
    if source.is_dir() {
        fs::create_dir_all(destination.join(relative))?;
        let mut children = fs::read_dir(&source)?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<Result<Vec<_>, _>>()?;
        children.sort();
        for child in children {
            copy(root, &relative.join(child), destination, hashes)?;
        }
    } else {
        let bytes = fs::read(&source)?;
        let key = relative.to_string_lossy().replace('\\', "/");
        let hash = digest(&bytes);
        if hashes.get(&key).is_some_and(|old| old != &hash) {
            return Err("source changed before snapshot".into());
        }
        hashes.insert(key, hash);
        let target = destination.join(relative);
        fs::create_dir_all(target.parent().ok_or("snapshot parent")?)?;
        fs::write(target, bytes)?;
    }
    Ok(())
}

pub fn snapshot(
    root: &Path,
    destination: &Path,
    hashes: &mut BTreeMap<String, String>,
    checked_crates: &[gate::GateConfig],
) -> Result<(), Error> {
    let root_manifest = fs::read_to_string(root.join("Cargo.toml"))?;
    let mut seen_dirs = BTreeSet::new();
    for checked in checked_crates {
        if !seen_dirs.insert(checked.crate_dir.as_str()) {
            continue;
        }
        manifests_named(
            &root_manifest,
            &fs::read_to_string(root.join(checked.crate_manifest()))?,
            &checked.package_name,
            &checked.crate_dir,
            checked.root_dependency,
        )?;
        for forbidden in [
            format!("{}/build.rs", checked.crate_dir),
            format!("{}/.cargo", checked.crate_dir),
        ] {
            if root.join(&forbidden).exists() {
                return Err(format!("unreviewed build/config input: {forbidden}").into());
            }
        }
    }
    config_free(root)?;
    for path in [
        "build.rs",
        "harnesses/flow-evidence/build.rs",
        "harnesses/flow-evidence/.cargo",
    ] {
        if root.join(path).exists() {
            return Err(format!("unreviewed build/config input: {path}").into());
        }
    }
    // The complete production Rust source and its compile-time assets. Additions
    // outside this explicit boundary fail the clean build rather than fall back.
    for path in [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "src",
        "vendor",
        "fixtures/formatting",
        "examples/crm-app/model.json",
        "crates/actor-wasm-runtime/Cargo.toml",
        "crates/actor-wasm-runtime/Cargo.lock",
        "crates/actor-wasm-runtime/src",
        "crates/fetch-broker-wasm/Cargo.toml",
        "crates/fetch-broker-wasm/Cargo.lock",
        "crates/fetch-broker-wasm/src",
        "crates/gateway-capability-wasm/Cargo.toml",
        "crates/gateway-capability-wasm/Cargo.lock",
        "crates/gateway-capability-wasm/src",
        "harnesses/flow-evidence/Cargo.toml",
        "harnesses/flow-evidence/Cargo.lock",
        "harnesses/flow-evidence/src",
        "fixtures/verification/flow-kernel",
        "verification/actor-fetch/runtime-sources.json",
    ] {
        copy(root, Path::new(path), destination, hashes)?;
    }
    let mut copied_dirs = BTreeSet::new();
    for checked in checked_crates {
        if !copied_dirs.insert(checked.crate_dir.as_str()) {
            continue;
        }
        for path in [
            checked.crate_manifest(),
            checked.crate_lock(),
            format!("{}/src", checked.crate_dir),
        ] {
            copy(root, Path::new(&path), destination, hashes)?;
        }
    }
    Ok(())
}

fn checked_selection<'a>(
    metadata: &'a Value,
    snapshot: &Path,
    name: &str,
    crate_dir: &str,
) -> Result<(&'a Value, &'a Value), Error> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or("Cargo packages missing")?;
    let core = packages
        .iter()
        .find(|p| p["name"] == name)
        .ok_or_else(|| format!("checked crate not resolved: {name}"))?;
    let manifest = snapshot.join(crate_dir).join("Cargo.toml").canonicalize()?;
    let selected = PathBuf::from(
        core["manifest_path"]
            .as_str()
            .ok_or("checked manifest missing")?,
    )
    .canonicalize()?;
    let targets = core["targets"]
        .as_array()
        .ok_or("checked targets missing")?;
    if selected != manifest
        || targets.len() != 1
        || targets[0]["kind"] != json!(["lib"])
        || PathBuf::from(
            targets[0]["src_path"]
                .as_str()
                .ok_or("checked source missing")?,
        )
        .canonicalize()?
            != manifest
                .parent()
                .unwrap()
                .join("src/lib.rs")
                .canonicalize()?
    {
        return Err("Cargo selected another checked implementation or custom target".into());
    }
    let nodes = metadata["resolve"]["nodes"]
        .as_array()
        .ok_or("Cargo resolution missing")?;
    let core_node = nodes
        .iter()
        .find(|n| n["id"] == core["id"])
        .ok_or("checked resolution missing")?;
    if core_node["features"] != json!([]) {
        return Err("unreviewed checked executable features".into());
    }
    Ok((core, core_node))
}

pub fn attest(
    snapshot: &Path,
    out: &Path,
    checked_crates: &[gate::GateConfig],
) -> Result<Value, Error> {
    let mut command = cargo(snapshot)?;
    command.args(["metadata", "--locked", "--offline", "--format-version", "1"]);
    if !process::run(&mut command, out, "cargo-metadata", Duration::from_secs(60))?.success() {
        return Err("ordinary Cargo metadata failed".into());
    }
    let metadata: Value = serde_json::from_slice(&fs::read(out.join("cargo-metadata.stdout"))?)?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or("Cargo packages missing")?;
    let nodes = metadata["resolve"]["nodes"]
        .as_array()
        .ok_or("Cargo resolution missing")?;
    let mut root_checked = Vec::new();
    let mut seen_packages = BTreeSet::new();
    for checked in checked_crates {
        if checked.root_dependency && seen_packages.insert(checked.package_name.as_str()) {
            root_checked.push(checked);
        }
    }
    let mut checked_targets = serde_json::Map::new();
    let mut checked_package_ids = BTreeSet::new();
    for checked in &root_checked {
        let (pkg, node) = checked_selection(
            &metadata,
            snapshot,
            &checked.package_name,
            &checked.crate_dir,
        )?;
        if let Some(id) = pkg["id"].as_str() {
            checked_package_ids.insert(id.to_owned());
        }
        checked_targets.insert(
            checked.package_name.clone(),
            json!({"target": pkg, "resolution": node}),
        );
    }
    let vstd = packages
        .iter()
        .find(|p| p["name"] == "vstd")
        .ok_or("vstd missing")?;
    if vstd["version"] != "0.0.0-2026-11-01-0251"
        || vstd["source"] != "registry+https://github.com/rust-lang/crates.io-index"
    {
        return Err("unreviewed vstd dependency override".into());
    }
    let vstd_node = nodes
        .iter()
        .find(|n| n["id"] == vstd["id"])
        .ok_or("vstd resolution missing")?;
    if vstd_node["features"] != json!(["alloc", "default", "std"]) {
        return Err("unreviewed vstd feature selection".into());
    }
    for package in packages {
        let name = package["name"].as_str().unwrap_or("");
        if name != "wodget"
            && !seen_packages.contains(name)
            && package["source"] != "registry+https://github.com/rust-lang/crates.io-index"
        {
            return Err(format!("unreviewed production dependency override: {name}").into());
        }
    }
    let mut command = cargo(snapshot)?;
    command
        .args([
            "build",
            "--locked",
            "--offline",
            "--release",
            "--bin",
            "wodget",
            "--message-format=json",
            "--target-dir",
        ])
        .arg(out.join("cargo-build"));
    if !process::run(&mut command, out, "cargo-build", Duration::from_secs(900))?.success() {
        return Err("ordinary production build failed".into());
    }
    let mut artifacts = Vec::new();
    let output = fs::read_to_string(out.join("cargo-build.stdout"))?;
    for line in output.lines() {
        let message: Value = serde_json::from_str(line)?;
        let pkg_id = message["package_id"].as_str().unwrap_or("");
        if message["reason"] == "compiler-artifact"
            && (checked_package_ids.contains(pkg_id)
                || (message["target"]["name"] == "wodget"
                    && message["target"]["kind"] == json!(["bin"])))
        {
            if message["fresh"] != false {
                return Err("ordinary build reused a stale artifact".into());
            }
            let mut files = BTreeMap::new();
            for file in message["filenames"]
                .as_array()
                .ok_or("artifact files missing")?
            {
                let file = PathBuf::from(file.as_str().ok_or("invalid artifact path")?);
                files.insert(
                    file.strip_prefix(out)?.to_string_lossy().replace('\\', "/"),
                    digest(&fs::read(&file)?),
                );
            }
            artifacts.push(json!({"package":message["package_id"],"target":message["target"],"features":message["features"],"profile":message["profile"],"files":files}));
        }
    }
    let expected_artifacts = root_checked.len() + 1;
    if artifacts.len() != expected_artifacts {
        return Err("missing production compiler or checked-library artifact".into());
    }
    Ok(json!({
        "metadata_sha256": digest(&fs::read(out.join("cargo-metadata.stdout"))?),
        "checked_crates": checked_targets,
        "artifacts": artifacts,
        "profile": "release",
        "cargo_configuration": "none; overrides cleared",
        "lock_sha256": digest(&fs::read(snapshot.join("Cargo.lock"))?)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOT: &str = "[package]\nname='wodget'\n[dependencies]\nflow-kernel-checked={path='crates/flow-kernel-checked'}\n";
    const CORE: &str =
        "[package]\nname='flow-kernel-checked'\n[dependencies]\nvstd='=0.0.0-2026-11-01-0251'\n";
    #[test]
    fn alternate_targets_build_scripts_and_dependencies_reject() {
        assert!(manifests(ROOT, CORE).is_ok());
        for core in [
            format!("{CORE}\n[lib]\npath='unchecked.rs'"),
            CORE.replace("[dependencies]", "build='sneaky.rs'\n[dependencies]"),
            format!("{CORE}\n[features]\nhidden=[]"),
            CORE.replace("vstd='=0.0.0-2026-11-01-0251'", "vstd={path='alternate'}"),
        ] {
            assert!(manifests(ROOT, &core).is_err());
        }
        assert!(manifests(&ROOT.replace("crates/flow-kernel-checked", "other"), CORE).is_err());
        assert!(manifests(
            &format!("{ROOT}\n[patch.crates-io]\nvstd={{path='other'}}"),
            CORE
        )
        .is_err());
        // Non-root checked crate still validates its own manifest without requiring root dep.
        let standalone =
            "[package]\nname='actor-broker-checked'\n[dependencies]\nvstd='=0.0.0-2026-11-01-0251'\n";
        assert!(manifests_named(
            ROOT,
            standalone,
            "actor-broker-checked",
            "crates/actor-broker-checked",
            false
        )
        .is_ok());
    }
}
