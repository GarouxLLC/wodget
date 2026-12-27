//! Build/run the instrumented and ordinary compiler libraries from the same
//! snapshot verified by this invocation. No separately maintained model runner.
use crate::{build, digest, gate, process};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
type Error = Box<dyn std::error::Error>;

fn metadata(root: &Path, out: &Path, on: bool) -> Result<Value, Error> {
    let mut command = build::cargo(root)?;
    command.args([
        "metadata",
        "--locked",
        "--offline",
        "--format-version",
        "1",
        "--manifest-path",
        "harnesses/flow-evidence/Cargo.toml",
    ]);
    if on {
        command.args(["--features", "evidence"]);
    }
    let stem = if on { "on-metadata" } else { "off-metadata" };
    if !process::run(&mut command, out, stem, Duration::from_secs(60))?.success() {
        return Err("evidence Cargo metadata failed".into());
    }
    Ok(serde_json::from_slice(&fs::read(
        out.join(format!("{stem}.stdout")),
    )?)?)
}

/// The runner may only add its own binary and the root export feature. Every
/// compiler dependency, source, Cargo target and selected feature must agree
/// with the ordinary release compiler. This includes the erasure macro graph.
fn same_dependencies(base: &Value, runner: &Value, on: bool) -> Result<(), Error> {
    let packages = runner["packages"].as_array().ok_or("runner packages")?;
    let nodes = runner["resolve"]["nodes"]
        .as_array()
        .ok_or("runner resolution")?;
    for original in base["packages"].as_array().ok_or("ordinary packages")? {
        let package = packages
            .iter()
            .find(|p| p["id"] == original["id"])
            .ok_or("compiler dependency omitted or replaced")?;
        if package != original {
            return Err("compiler package metadata changed in evidence build".into());
        }
        let original_node = base["resolve"]["nodes"]
            .as_array()
            .ok_or("ordinary resolution")?
            .iter()
            .find(|n| n["id"] == original["id"])
            .ok_or("ordinary package resolution")?;
        let node = nodes
            .iter()
            .find(|n| n["id"] == original["id"])
            .ok_or("evidence package resolution")?;
        let mut expected = original_node.clone();
        if original["name"] == "wodget" && on {
            let mut features: BTreeSet<String> = original_node["features"]
                .as_array()
                .ok_or("ordinary wodget features")?
                .iter()
                .map(|v| v.as_str().map(str::to_owned).ok_or("non-string feature"))
                .collect::<Result<_, _>>()?;
            features.insert("release-evidence".to_owned());
            expected["features"] = json!(features.into_iter().collect::<Vec<_>>());
        }
        if *node != expected {
            return Err(format!(
                "compiler dependency/features differ in evidence build: {}",
                original["name"]
            )
            .into());
        }
    }
    if packages.len() != base["packages"].as_array().unwrap().len() + 1 {
        return Err("extra evidence build dependencies".into());
    }
    Ok(())
}

pub fn run(
    root: &Path,
    out: &Path,
    sources: &BTreeMap<String, String>,
    checked_crates: &[gate::GateConfig],
) -> Result<Value, Error> {
    let runner_manifest: toml::Value = toml::from_str(&fs::read_to_string(
        root.join("harnesses/flow-evidence/Cargo.toml"),
    )?)?;
    for key in [
        "lib",
        "bin",
        "target",
        "patch",
        "replace",
        "workspace",
        "build-dependencies",
    ] {
        if runner_manifest.get(key).is_some() {
            return Err("alternate evidence target/configuration".into());
        }
    }
    for key in ["build", "links", "autobins", "autolib", "default-run"] {
        if runner_manifest["package"].get(key).is_some() {
            return Err("alternate evidence package build selection".into());
        }
    }
    let mut expected_targets: BTreeSet<&str> = checked_crates
        .iter()
        .filter(|g| g.root_dependency)
        .map(|g| g.crate_name.as_str())
        .collect();
    expected_targets.insert("wodget");
    expected_targets.insert("flow-evidence");

    let base: Value = serde_json::from_slice(&fs::read(out.join("cargo-metadata.stdout"))?)?;
    let mut reports = Vec::new();
    let mut parity: Option<BTreeMap<String, String>> = None;
    for on in [false, true] {
        let mode = if on { "on" } else { "off" };
        let meta = metadata(root, out, on)?;
        same_dependencies(&base, &meta, on)?;
        let runner = meta["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "flow-evidence")
            .ok_or("runner not resolved")?;
        let expected = root
            .join("harnesses/flow-evidence/src/main.rs")
            .canonicalize()?;
        let targets = runner["targets"].as_array().ok_or("runner targets")?;
        if targets.len() != 1
            || targets[0]["kind"] != json!(["bin"])
            || PathBuf::from(targets[0]["src_path"].as_str().ok_or("runner source")?)
                .canonicalize()?
                != expected
        {
            return Err("alternate evidence executable selected".into());
        }
        let mut command = build::cargo(root)?;
        command
            .args([
                "build",
                "--locked",
                "--offline",
                "--release",
                "--manifest-path",
                "harnesses/flow-evidence/Cargo.toml",
                "--message-format=json",
                "--target-dir",
            ])
            .arg(out.join(mode));
        if on {
            command.args(["--features", "evidence"]);
        }
        if !process::run(
            &mut command,
            out,
            &format!("{mode}-build"),
            Duration::from_secs(900),
        )?
        .success()
        {
            return Err("evidence release build failed".into());
        }
        let mut executable = None;
        let mut artifacts = Vec::new();
        for line in fs::read_to_string(out.join(format!("{mode}-build.stdout")))?.lines() {
            let message: Value = serde_json::from_str(line)?;
            if message["reason"] != "compiler-artifact" {
                continue;
            }
            let name = message["target"]["name"].as_str().unwrap_or("");
            if !expected_targets.contains(name) {
                continue;
            }
            if message["fresh"] != false {
                return Err("stale evidence artifact".into());
            }
            let mut files = BTreeMap::new();
            for filename in message["filenames"].as_array().ok_or("artifact paths")? {
                let filename = Path::new(filename.as_str().ok_or("artifact path")?);
                files.insert(
                    filename
                        .strip_prefix(out)?
                        .to_string_lossy()
                        .replace('\\', "/"),
                    digest(&fs::read(filename)?),
                );
            }
            if name == "flow-evidence" {
                executable = Some(PathBuf::from(
                    message["executable"].as_str().ok_or("runner executable")?,
                ));
            }
            artifacts.push(
                json!({"target":message["target"],"features":message["features"],"files":files}),
            );
        }
        if artifacts.len() != expected_targets.len() {
            return Err("missing compiler/checker/runner artifacts".into());
        }
        let executable = executable.ok_or("missing runner executable")?;
        let output = out.join(format!("{mode}-cases"));
        let corpus = root.join("fixtures/verification/flow-kernel/corpus.json");
        let mut command = Command::new(&executable);
        command.current_dir(root).arg(&corpus).arg(&output);
        if !process::run(
            &mut command,
            out,
            &format!("{mode}-cases"),
            Duration::from_secs(300),
        )?
        .success()
        {
            return Err("compiler application corpus failed".into());
        }
        let report: Value = serde_json::from_slice(&fs::read(output.join("report.json"))?)?;
        if report["executable_sha256"] != digest(&fs::read(&executable)?)
            || report["corpus_sha256"] != digest(&fs::read(&corpus)?)
            || report["evidence_enabled"] != on
        {
            return Err("corpus executable/input identity mismatch".into());
        }
        let mut current = BTreeMap::new();
        let results = report["results"]
            .as_array()
            .ok_or("missing corpus results")?;
        let expected: BTreeSet<_> = [
            "direct",
            "transitive",
            "invocation",
            "shared-state",
            "shared-capability",
            "focus-activation",
            "reference-eligibility",
            "stream",
        ]
        .into_iter()
        .flat_map(|p| [format!("{p}-flow"), format!("{p}-separate")])
        .collect();
        if results.len() != expected.len() {
            return Err("missing required corpus case".into());
        }
        for case in results {
            let id = case["id"].as_str().ok_or("case ID")?;
            if !expected.contains(id) {
                return Err("unexpected corpus case".into());
            }
            let result_hash = digest(&fs::read(output.join(format!("{id}.result.json")))?);
            if case["parity_sha256"] != result_hash
                || current.insert(id.to_owned(), result_hash).is_some()
            {
                return Err("duplicate/mismatched result artifact".into());
            }
            if on {
                let bytes = fs::read(output.join(format!("{id}.evidence.json")))?;
                if case["evidence"]["sha256"] != digest(&bytes) {
                    return Err("evidence artifact changed".into());
                }
                let evidence: Value = serde_json::from_slice(&bytes)?;
                if evidence["build_id"] != report["executable_sha256"] {
                    return Err("evidence build identity mismatch".into());
                }
                let mut attested = BTreeSet::new();
                for file in evidence["implementation"]
                    .as_array()
                    .ok_or("evidence source inventory")?
                {
                    let path = file["path"].as_str().ok_or("source identity path")?;
                    if sources.get(path).map(String::as_str) != file["sha256"].as_str() {
                        return Err("evidence not from verified source snapshot".into());
                    }
                    attested.insert(path);
                }
                for path in sources.keys() {
                    if path.starts_with("crates/flow-kernel-checked/src/")
                        && path.ends_with(".rs")
                        && !attested.contains(path.as_str())
                    {
                        return Err(format!(
                            "evidence source inventory omitted checked source `{path}`"
                        )
                        .into());
                    }
                }
            }
        }
        if parity.as_ref().is_some_and(|old| old != &current) {
            return Err("evidence feature changed compiler outcomes or emitted files".into());
        }
        parity = Some(current);
        reports.push(json!({"mode":mode,"metadata_sha256":digest(&fs::read(out.join(format!("{mode}-metadata.stdout")))?),"artifacts":artifacts,"corpus":report}));
    }
    Ok(
        json!({"status":"same_snapshot_dependency_matched_application_evidence","builds":reports,"claims":"FG graph results only; lowering, decoding, browser correspondence remain unproved"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evidence_dependency_selection_cannot_replace_or_reconfigure_checker() {
        let package = json!({"id":"core","name":"flow-kernel-checked"});
        let base = json!({"packages":[package],"resolve":{"nodes":[{"id":"core","features":[]}]}});
        let runner = json!({"packages":[package,{"id":"runner"}],"resolve":{"nodes":[{"id":"core","features":[]}]}});
        assert!(same_dependencies(&base, &runner, false).is_ok());
        let mut bad = runner.clone();
        bad["resolve"]["nodes"][0]["features"] = json!(["unchecked"]);
        assert!(same_dependencies(&base, &bad, true).is_err());
        let mut bad = runner;
        bad["packages"][0]["id"] = json!("replacement");
        assert!(same_dependencies(&base, &bad, false).is_err());
    }
}
