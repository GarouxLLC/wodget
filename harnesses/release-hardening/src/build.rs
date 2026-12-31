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
        "crates/wodget-dom-vocab/build.rs",
        "crates/wodget-dom-vocab/.cargo",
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
        "stdlib/markdown/1.0.0/doc_markdown_v1.wasm",
        "stdlib/charts/1.0.0/sankey_layout_v1.wasm",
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
        "crates/wodget-dom-vocab/Cargo.toml",
        "crates/wodget-dom-vocab/Cargo.lock",
        "crates/wodget-dom-vocab/src",
        "crates/wodget-ssr/Cargo.toml",
        "crates/wodget-ssr/Cargo.lock",
        "crates/wodget-ssr/src",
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

fn verify_vstd_and_sources(
    metadata: &Value,
    allowed_local_packages: &BTreeSet<&str>,
) -> Result<(), Error> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or("Cargo packages missing")?;
    let nodes = metadata["resolve"]["nodes"]
        .as_array()
        .ok_or("Cargo resolution missing")?;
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
        if !allowed_local_packages.contains(name)
            && package["source"] != "registry+https://github.com/rust-lang/crates.io-index"
        {
            return Err(format!("unreviewed production dependency override: {name}").into());
        }
    }
    Ok(())
}

fn collect_build_artifacts(
    output: &str,
    out: &Path,
    checked_package_ids: &BTreeSet<String>,
    include_wodget_bin: bool,
) -> Result<Vec<Value>, Error> {
    let mut artifacts = Vec::new();
    for line in output.lines() {
        let message: Value = serde_json::from_str(line)?;
        let pkg_id = message["package_id"].as_str().unwrap_or("");
        let matches_checked =
            checked_package_ids.contains(pkg_id) && message["target"]["kind"] == json!(["lib"]);
        let matches_wodget = include_wodget_bin
            && message["target"]["name"] == "wodget"
            && message["target"]["kind"] == json!(["bin"]);
        if message["reason"] == "compiler-artifact" && (matches_checked || matches_wodget) {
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
    Ok(artifacts)
}

struct StandaloneAttestation {
    target_record: Value,
    artifact: Value,
    metadata_sha256: String,
    lock_sha256: String,
}

fn attest_standalone_target(
    snapshot: &Path,
    out: &Path,
    target: &gate::GateConfig,
) -> Result<StandaloneAttestation, Error> {
    let manifest_rel = target.crate_manifest();
    let mut command = cargo(snapshot)?;
    command.args([
        "metadata",
        "--locked",
        "--offline",
        "--format-version",
        "1",
        "--manifest-path",
        &manifest_rel,
    ]);
    if !process::run(
        &mut command,
        out,
        "cargo-metadata-target",
        Duration::from_secs(60),
    )?
    .success()
    {
        return Err(format!(
            "ordinary Cargo metadata failed for non-root checked crate `{}`",
            target.package_name
        )
        .into());
    }
    let metadata_bytes = fs::read(out.join("cargo-metadata-target.stdout"))?;
    let metadata: Value = serde_json::from_slice(&metadata_bytes)?;
    let (pkg, node) =
        checked_selection(&metadata, snapshot, &target.package_name, &target.crate_dir)?;
    let allowed_local = BTreeSet::from([target.package_name.as_str()]);
    verify_vstd_and_sources(&metadata, &allowed_local)?;
    let pkg_id = pkg["id"]
        .as_str()
        .ok_or("non-root checked crate package id missing")?
        .to_owned();
    let mut command = cargo(snapshot)?;
    command
        .args([
            "build",
            "--locked",
            "--offline",
            "--release",
            "--lib",
            "--manifest-path",
            &manifest_rel,
            "--message-format=json",
            "--target-dir",
        ])
        .arg(out.join("cargo-build-target"));
    if !process::run(
        &mut command,
        out,
        "cargo-build-target",
        Duration::from_secs(900),
    )?
    .success()
    {
        return Err(format!(
            "ordinary release library build failed for non-root checked crate `{}`",
            target.package_name
        )
        .into());
    }
    let output = fs::read_to_string(out.join("cargo-build-target.stdout"))?;
    let checked_ids = BTreeSet::from([pkg_id]);
    let mut target_artifacts = collect_build_artifacts(&output, out, &checked_ids, false)?;
    if target_artifacts.len() != 1 {
        return Err(format!(
            "missing non-root checked-library artifact for `{}`",
            target.package_name
        )
        .into());
    }
    Ok(StandaloneAttestation {
        target_record: json!({"target": pkg, "resolution": node}),
        artifact: target_artifacts.pop().unwrap(),
        metadata_sha256: digest(&metadata_bytes),
        lock_sha256: digest(&fs::read(snapshot.join(target.crate_lock()))?),
    })
}

pub fn attest(
    snapshot: &Path,
    out: &Path,
    target: &gate::GateConfig,
    checked_crates: &[gate::GateConfig],
) -> Result<Value, Error> {
    let mut command = cargo(snapshot)?;
    command.args(["metadata", "--locked", "--offline", "--format-version", "1"]);
    if !process::run(&mut command, out, "cargo-metadata", Duration::from_secs(60))?.success() {
        return Err("ordinary Cargo metadata failed".into());
    }
    let metadata: Value = serde_json::from_slice(&fs::read(out.join("cargo-metadata.stdout"))?)?;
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
    if target.root_dependency && !checked_targets.contains_key(&target.package_name) {
        return Err(format!(
            "root-dependency target `{}` missing from attested checked crates",
            target.package_name
        )
        .into());
    }
    let mut allowed_local = seen_packages;
    allowed_local.insert("wodget");
    allowed_local.insert("wodget-dom-vocab");
    verify_vstd_and_sources(&metadata, &allowed_local)?;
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
    if !process::run(&mut command, out, "cargo-build", Duration::from_secs(1800))?.success() {
        return Err("ordinary production build failed".into());
    }
    let output = fs::read_to_string(out.join("cargo-build.stdout"))?;
    let mut artifacts = collect_build_artifacts(&output, out, &checked_package_ids, true)?;
    let expected_artifacts = root_checked.len() + 1;
    if artifacts.len() != expected_artifacts {
        return Err("missing production compiler or checked-library artifact".into());
    }
    let mut report = serde_json::Map::from_iter([
        (
            "metadata_sha256".to_owned(),
            json!(digest(&fs::read(out.join("cargo-metadata.stdout"))?)),
        ),
        ("profile".to_owned(), json!("release")),
        (
            "cargo_configuration".to_owned(),
            json!("none; overrides cleared"),
        ),
        (
            "lock_sha256".to_owned(),
            json!(digest(&fs::read(snapshot.join("Cargo.lock"))?)),
        ),
    ]);
    if !target.root_dependency {
        let standalone = attest_standalone_target(snapshot, out, target)?;
        checked_targets.insert(target.package_name.clone(), standalone.target_record);
        artifacts.push(standalone.artifact);
        report.insert(
            "target_metadata_sha256".to_owned(),
            json!(standalone.metadata_sha256),
        );
        report.insert(
            "target_lock_sha256".to_owned(),
            json!(standalone.lock_sha256),
        );
    }
    report.insert("checked_crates".to_owned(), Value::Object(checked_targets));
    report.insert("artifacts".to_owned(), Value::Array(artifacts));
    Ok(Value::Object(report))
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
        let standalone = "[package]\nname='actor-broker-checked'\n[dependencies]\nvstd='=0.0.0-2026-11-01-0251'\n";
        assert!(manifests_named(
            ROOT,
            standalone,
            "actor-broker-checked",
            "crates/actor-broker-checked",
            false
        )
        .is_ok());
    }

    #[test]
    fn production_snapshot_tracks_embedded_standard_packages() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let tmp = env::temp_dir().join(format!(
            "wodget-markdown-snapshot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&tmp).unwrap();
        let mut hashes = BTreeMap::new();
        snapshot(root, &tmp, &mut hashes, &[]).unwrap();
        for path in [
            "stdlib/markdown/1.0.0/doc_markdown_v1.wasm",
            "stdlib/charts/1.0.0/sankey_layout_v1.wasm",
        ] {
            let bytes = fs::read(tmp.join(path)).unwrap();
            assert_eq!(bytes, fs::read(root.join(path)).unwrap());
            assert_eq!(hashes[path], digest(&bytes));
        }
        fs::remove_dir_all(tmp).unwrap();
    }

    #[test]
    fn non_root_checked_crate_attestation_verifies_vstd_and_fresh_artifacts() {
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap();
        let tmp = env::temp_dir().join(format!(
            "wodget-nonroot-attest-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let snapshot = tmp.join("snapshot");
        let out = tmp.join("out");
        fs::create_dir_all(&snapshot).unwrap();
        fs::create_dir_all(&out).unwrap();
        let mut hashes = BTreeMap::new();
        for rel in [
            "crates/flow-kernel-checked/Cargo.toml",
            "crates/flow-kernel-checked/Cargo.lock",
            "crates/flow-kernel-checked/src",
        ] {
            copy(&repo_root, Path::new(rel), &snapshot, &mut hashes).unwrap();
        }
        let target = gate::GateConfig {
            family: "flow-kernel".to_owned(),
            package_name: "flow-kernel-checked".to_owned(),
            crate_name: "flow_kernel_checked".to_owned(),
            crate_dir: "crates/flow-kernel-checked".to_owned(),
            root_dependency: false,
            report_status: "verified".to_owned(),
            function_inventory: "verification/flow-kernel/function-inventory.json".to_owned(),
            theorems: "verification/flow-kernel/theorems.json".to_owned(),
            trusted_assumptions: "verification/flow-kernel/trusted-assumptions.json".to_owned(),
            correspondence_suite: None,
            required_functions: vec!["check".to_owned()],
            negative_mutations: Vec::new(),
            limitations: vec!["Not a release acceptance report".to_owned()],
        };
        let attested = attest_standalone_target(&snapshot, &out, &target).unwrap();
        assert_eq!(attested.metadata_sha256.len(), 64);
        assert_eq!(attested.lock_sha256.len(), 64);
        assert_eq!(
            attested.target_record["target"]["name"],
            "flow-kernel-checked"
        );
        assert_eq!(attested.artifact["target"]["kind"], json!(["lib"]));
        let files = attested.artifact["files"].as_object().unwrap();
        assert!(!files.is_empty());
        assert!(files
            .values()
            .all(|v| v.as_str().is_some_and(|s| s.len() == 64)));
        fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn vstd_and_artifact_validation_rejects_overrides_and_stale_outputs() {
        let valid_meta = json!({
            "packages": [
                {"id": "standalone#0.1.0", "name": "actor-broker-checked", "source": null},
                {"id": "vstd#0.0.0-2026-11-01-0251", "name": "vstd", "version": "0.0.0-2026-11-01-0251", "source": "registry+https://github.com/rust-lang/crates.io-index"}
            ],
            "resolve": {
                "nodes": [
                    {"id": "vstd#0.0.0-2026-11-01-0251", "features": ["alloc", "default", "std"]}
                ]
            }
        });
        let allowed = BTreeSet::from(["actor-broker-checked"]);
        assert!(verify_vstd_and_sources(&valid_meta, &allowed).is_ok());

        let mut bad_vstd_ver = valid_meta.clone();
        bad_vstd_ver["packages"][1]["version"] = json!("0.0.0-other");
        assert!(verify_vstd_and_sources(&bad_vstd_ver, &allowed).is_err());

        let mut bad_vstd_feat = valid_meta.clone();
        bad_vstd_feat["resolve"]["nodes"][0]["features"] = json!(["default"]);
        assert!(verify_vstd_and_sources(&bad_vstd_feat, &allowed).is_err());

        let mut bad_override = valid_meta;
        bad_override["packages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "sneaky#0.1.0", "name": "sneaky", "source": null}));
        assert!(verify_vstd_and_sources(&bad_override, &allowed).is_err());

        let stale_line = json!({
            "reason": "compiler-artifact",
            "package_id": "standalone#0.1.0",
            "target": {"name": "actor_broker_checked", "kind": ["lib"]},
            "fresh": true,
            "filenames": []
        })
        .to_string();
        let ids = BTreeSet::from(["standalone#0.1.0".to_owned()]);
        assert!(collect_build_artifacts(&stale_line, Path::new("."), &ids, false).is_err());
    }
}
