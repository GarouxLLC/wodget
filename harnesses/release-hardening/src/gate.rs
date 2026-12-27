use crate::{audit, digest, process};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
type Error = Box<dyn std::error::Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mutation {
    pub name: String,
    pub file: String,
    pub needle: String,
    pub replacement: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateConfig {
    pub family: String,
    pub package_name: String,
    pub crate_name: String,
    pub crate_dir: String,
    pub root_dependency: bool,
    pub report_status: String,
    pub function_inventory: String,
    pub theorems: String,
    pub trusted_assumptions: String,
    pub correspondence_suite: Option<String>,
    pub required_functions: Vec<String>,
    pub negative_mutations: Vec<Mutation>,
    pub limitations: Vec<String>,
}

pub fn validate_confined_relative_path(
    path: &str,
    required_prefix: Option<&str>,
    field: &str,
) -> Result<(), Error> {
    if path.is_empty()
        || path != path.trim()
        || path.contains('\\')
        || path.contains(':')
        || path.contains('\0')
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains("//")
    {
        return Err(format!("invalid relative path for `{field}`: `{path}`").into());
    }
    let mut components = Vec::new();
    for component in Path::new(path).components() {
        match component {
            std::path::Component::Normal(part) => components.push(part),
            _ => {
                return Err(
                    format!("non-canonical or escaping path for `{field}`: `{path}`").into(),
                );
            }
        }
    }
    if components.is_empty() {
        return Err(format!("empty path for `{field}`").into());
    }
    if let Some(prefix) = required_prefix {
        if !path.starts_with(prefix) || path.len() <= prefix.len() {
            return Err(format!("path for `{field}` must stay under `{prefix}`: `{path}`").into());
        }
    }
    Ok(())
}

pub fn validate_crate_dir(path: &str, field: &str) -> Result<(), Error> {
    validate_confined_relative_path(path, Some("crates/"), field)?;
    let count = Path::new(path).components().count();
    if count != 2 {
        return Err(format!("crate path for `{field}` must be `crates/<name>`: `{path}`").into());
    }
    Ok(())
}

fn required_string(object: &serde_json::Map<String, Value>, key: &str) -> Result<String, Error> {
    let value = object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("gate.json missing string field `{key}`"))?;
    if value.trim().is_empty() {
        return Err(format!("gate.json field `{key}` must be non-empty").into());
    }
    Ok(value.to_owned())
}

fn required_string_list(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Vec<String>, Error> {
    let items = object
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("gate.json missing array field `{key}`"))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let value = item
            .as_str()
            .ok_or_else(|| format!("gate.json `{key}` contains non-string entry"))?;
        if value.trim().is_empty() {
            return Err(format!("gate.json `{key}` contains empty entry").into());
        }
        out.push(value.to_owned());
    }
    Ok(out)
}

impl GateConfig {
    pub fn gate_path(&self) -> String {
        format!("verification/{}/gate.json", self.family)
    }

    pub fn parse(raw: &[u8], expected_family: &str) -> Result<Self, Error> {
        let value: Value = serde_json::from_slice(raw)?;
        let object = value
            .as_object()
            .ok_or("gate.json top-level value must be an object")?;
        if object.get("schema_version").and_then(Value::as_u64) != Some(1) {
            return Err("gate.json schema_version must be 1".into());
        }
        let family = required_string(object, "family")?;
        if family != expected_family {
            return Err(format!(
                "gate.json family `{family}` does not match directory `{expected_family}`"
            )
            .into());
        }
        let package_name = required_string(object, "package_name")?;
        let crate_name = required_string(object, "crate_name")?;
        let crate_dir = required_string(object, "crate_dir")?;
        validate_crate_dir(&crate_dir, "crate_dir")?;
        let root_dependency = object
            .get("root_dependency")
            .and_then(Value::as_bool)
            .ok_or("gate.json missing boolean field `root_dependency`")?;
        let report_status = required_string(object, "report_status")?;
        let family_prefix = format!("verification/{expected_family}/");
        let function_inventory = required_string(object, "function_inventory")?;
        validate_confined_relative_path(
            &function_inventory,
            Some(&family_prefix),
            "function_inventory",
        )?;
        let theorems = required_string(object, "theorems")?;
        validate_confined_relative_path(&theorems, Some(&family_prefix), "theorems")?;
        let trusted_assumptions = required_string(object, "trusted_assumptions")?;
        validate_confined_relative_path(
            &trusted_assumptions,
            Some(&family_prefix),
            "trusted_assumptions",
        )?;
        let correspondence_suite = match object.get("correspondence_suite") {
            Some(Value::Null) => None,
            Some(Value::String(suite)) if suite == "flow-evidence" => Some(suite.clone()),
            _ => {
                return Err(
                    "gate.json `correspondence_suite` must be \"flow-evidence\" or null".into(),
                );
            }
        };
        let required_functions = required_string_list(object, "required_functions")?;
        if required_functions.is_empty() {
            return Err("gate.json `required_functions` must be non-empty".into());
        }
        let limitations = required_string_list(object, "limitations")?;
        if limitations.is_empty() {
            return Err("gate.json `limitations` must be non-empty".into());
        }
        let raw_mutations = object
            .get("negative_mutations")
            .and_then(Value::as_array)
            .ok_or("gate.json missing array field `negative_mutations`")?;
        if raw_mutations.is_empty() {
            return Err("gate.json `negative_mutations` must be non-empty".into());
        }
        let mut seen_names = BTreeSet::new();
        let mut negative_mutations = Vec::with_capacity(raw_mutations.len());
        for entry in raw_mutations {
            let entry = entry
                .as_object()
                .ok_or("gate.json negative_mutations entry must be an object")?;
            let name = required_string(entry, "name")?;
            if !seen_names.insert(name.clone()) {
                return Err(format!("duplicate negative mutation `{name}`").into());
            }
            let file = required_string(entry, "file")?;
            validate_confined_relative_path(&file, None, "negative_mutations.file")?;
            if !file.ends_with(".rs") {
                return Err(format!("negative mutation `{name}` file must end with `.rs`").into());
            }
            let needle = required_string(entry, "needle")?;
            let replacement = required_string(entry, "replacement")?;
            if needle == replacement {
                return Err(
                    format!("negative mutation `{name}` has identical needle/replacement").into(),
                );
            }
            negative_mutations.push(Mutation {
                name,
                file,
                needle,
                replacement,
            });
        }
        Ok(Self {
            family,
            package_name,
            crate_name,
            crate_dir,
            root_dependency,
            report_status,
            function_inventory,
            theorems,
            trusted_assumptions,
            correspondence_suite,
            required_functions,
            negative_mutations,
            limitations,
        })
    }

    pub fn load(root: &Path, family: &str) -> Result<Self, Error> {
        if family.is_empty()
            || family.contains(['/', '\\', '.'])
            || !family
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(format!("invalid verification target family `{family}`").into());
        }
        let path = root.join("verification").join(family).join("gate.json");
        ordinary_file(&path)?;
        Self::parse(&fs::read(&path)?, family)
    }

    pub fn discover_all(root: &Path) -> Result<Vec<Self>, Error> {
        let verification_dir = root.join("verification");
        ordinary_file(&verification_dir)?;
        let mut families = Vec::new();
        for entry in fs::read_dir(&verification_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "non-UTF8 verification family directory")?;
            if name.starts_with('.') {
                continue;
            }
            if path.join("gate.json").exists() {
                families.push(name);
            }
        }
        families.sort();
        let mut configs = Vec::with_capacity(families.len());
        for family in families {
            configs.push(Self::load(root, &family)?);
        }
        Ok(configs)
    }

    pub fn crate_manifest(&self) -> String {
        format!("{}/Cargo.toml", self.crate_dir)
    }

    pub fn crate_lock(&self) -> String {
        format!("{}/Cargo.lock", self.crate_dir)
    }

    pub fn crate_src(&self) -> PathBuf {
        PathBuf::from(&self.crate_dir).join("src")
    }
}

pub fn verify(
    target: &GateConfig,
    verus: &Path,
    source: &Path,
    out: &Path,
    name: &str,
) -> Result<(bool, Value), Error> {
    let tool_root = verus.parent().ok_or("verifier has no directory")?;
    let solver = tool_root.join(if cfg!(windows) { "z3.exe" } else { "z3" });
    let mut command = Command::new(verus);
    command
        .args(["--crate-type", "lib", "--crate-name", &target.crate_name])
        .arg(source)
        .args([
            "--no-cheating",
            "--output-json",
            "--trace",
            "--rlimit",
            "10",
            "--num-threads",
            "1",
        ])
        .env("VERUS_Z3_PATH", solver)
        .env("VERUS_USE_RUSTUP", "1")
        .env_remove("__VERUS_DRIVER_VIA_CARGO__")
        .env_remove("VERUS_CVC5_PATH");
    let status = process::run(&mut command, out, name, Duration::from_secs(180))?;
    let result = serde_json::from_slice(&fs::read(out.join(format!("{name}.stdout")))?)
        .unwrap_or(Value::Null);
    Ok((status.success(), result))
}

pub fn ordinary_file(path: &Path) -> Result<(), Error> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err("linked verification input".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("reparse-point verification input".into());
        }
    }
    Ok(())
}

pub fn tools(root: &Path, verus: &Path) -> Result<Value, Error> {
    let all: Value = serde_json::from_slice(&fs::read(
        root.join("verification/flow-kernel/tool-files.json"),
    )?)?;
    let expected = &all[if cfg!(windows) { "windows" } else { "linux" }];
    let parent = verus.parent().ok_or("verifier has no directory")?;
    let filename = if cfg!(windows) { "verus.exe" } else { "verus" };
    if verus.file_name().is_none_or(|n| n != filename) {
        return Err("unexpected verifier launcher name".into());
    }
    for (name, hash) in expected
        .as_object()
        .ok_or("no tool identities for this target")?
    {
        let path = parent.join(name);
        ordinary_file(&path)?;
        if digest(&fs::read(path)?) != hash.as_str().ok_or("invalid tool digest")? {
            return Err(format!("tool identity mismatch: {name}").into());
        }
    }
    Ok(expected.clone())
}

pub fn rust(out: &Path) -> Result<String, Error> {
    let mut command = Command::new("rustup");
    command.args(["run", "1.99.1", "rustc", "-Vv"]);
    if !process::run(&mut command, out, "rustc-version", Duration::from_secs(30))?.success() {
        return Err("pinned Rust unavailable".into());
    }
    let version = fs::read_to_string(out.join("rustc-version.stdout"))?;
    if !version.contains("release: 1.99.1") || !version.contains("commit-hash: 58cf8f9c3") {
        return Err("Rust compiler identity mismatch".into());
    }
    Ok(version)
}

pub fn inventory(target: &GateConfig, root: &Path, result: &Value) -> Result<(), Error> {
    let inventory: Value =
        serde_json::from_slice(&fs::read(root.join(&target.function_inventory))?)?;
    let expected: BTreeSet<&str> = ["project_functions", "imported_functions"]
        .into_iter()
        .flat_map(|kind| inventory[kind].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    let actual: BTreeSet<&str> = result["func-details"]
        .as_object()
        .ok_or("missing function inventory")?
        .keys()
        .map(String::as_str)
        .collect();
    if expected != actual
        || result["verification-results"]["verified"]
            .as_u64()
            .unwrap_or(0)
            < inventory["minimum_verified_obligations"]
                .as_u64()
                .ok_or("missing obligation threshold")?
    {
        return Err("verified/imported function inventory changed; review required".into());
    }
    Ok(())
}

pub fn negative_controls(
    target: &GateConfig,
    verus: &Path,
    out: &Path,
    source: &Path,
) -> Result<Value, Error> {
    let bad_post = "use vstd::prelude::*; verus! { pub fn deliberately_false() -> (answer: bool) ensures answer, { false } }";
    audit::Audit::default().source(bad_post)?;
    let path = out.join("false-postcondition.rs");
    fs::write(&path, bad_post)?;
    let (success, result) = verify(target, verus, &path, out, "negative-false-postcondition")?;
    if success
        || result["verification-results"]["errors"]
            .as_u64()
            .unwrap_or(0)
            == 0
    {
        return Err("false-postcondition negative control did not fail verification".into());
    }
    let escape = "use vstd::prelude::*; verus! { pub proof fn forbidden() { assume(false); } }";
    if audit::Audit::default().source(escape).is_ok() {
        return Err("trust audit accepted assumption".into());
    }
    let path = out.join("trust-escape.rs");
    fs::write(&path, escape)?;
    let (success, _) = verify(target, verus, &path, out, "negative-trust-escape")?;
    let stderr = fs::read_to_string(out.join("negative-trust-escape.stderr"))?;
    if success || !stderr.contains("assume") {
        return Err("no-cheating negative control did not reject assumption".into());
    }
    // Mutate the actual executable implementation, not a separate toy function.
    let mut mutation_results = serde_json::Map::new();
    for mutation in &target.negative_mutations {
        let path = source
            .parent()
            .ok_or("source directory")?
            .join(&mutation.file);
        let original = fs::read_to_string(&path)?;
        let normalized = original.replace("\r\n", "\n");
        if normalized.matches(&mutation.needle).count() != 1 {
            return Err(
                format!("{} mutation no longer matches exactly once", mutation.name).into(),
            );
        }
        fs::write(
            &path,
            normalized.replace(&mutation.needle, &mutation.replacement),
        )?;
        let verified = verify(
            target,
            verus,
            source,
            out,
            &format!("negative-{}", mutation.name),
        );
        fs::write(&path, original)?;
        let (success, result) = verified?;
        if success
            || result["verification-results"]["errors"]
                .as_u64()
                .unwrap_or(0)
                == 0
        {
            return Err(format!(
                "checked executable mutation {} escaped verification",
                mutation.name
            )
            .into());
        }
        mutation_results.insert(mutation.name.clone(), "rejected".into());
    }
    // Demonstrate the precise verifier/Cargo split that this audit rejects.
    let divergence = "use vstd::prelude::*; verus! { pub fn divergent() -> (answer: bool) ensures answer, { matches!(cfg!(verus_keep_ghost), true) } }";
    if audit::Audit::default().source(divergence).is_ok() {
        return Err("nested configuration escaped audit".into());
    }
    let control = out.join("nested-configuration");
    fs::create_dir_all(control.join("src"))?;
    let core_dir = source
        .parent()
        .and_then(Path::parent)
        .ok_or("checked crate directory")?;
    for file in ["Cargo.toml", "Cargo.lock"] {
        fs::copy(core_dir.join(file), control.join(file))?;
    }
    fs::write(control.join("src/lib.rs"), divergence)?;
    let (success, result) = verify(
        target,
        verus,
        &control.join("src/lib.rs"),
        out,
        "negative-nested-configuration",
    )?;
    if !success || result["verification-results"]["success"] != true {
        return Err("nested configuration control no longer demonstrates verifier side".into());
    }
    fs::write(
        control.join("src/lib.rs"),
        format!(
            "{divergence}\n#[cfg(test)] #[test] fn ordinary_erasure_returns_false() {{ assert!(!divergent()); }}"
        ),
    )?;
    let mut command = crate::build::cargo(&control)?;
    command
        .args(["test", "--locked", "--offline", "--lib", "--target-dir"])
        .arg(out.join("control-build"))
        .args(["--", "--exact", "ordinary_erasure_returns_false"]);
    if !process::run(
        &mut command,
        out,
        "negative-nested-cargo",
        Duration::from_secs(300),
    )?
    .success()
        || !fs::read_to_string(out.join("negative-nested-cargo.stdout"))?.contains("1 passed")
    {
        return Err(
            "nested configuration control did not demonstrate ordinary Cargo result".into(),
        );
    }
    Ok(
        json!({"false_postcondition":"rejected", "project_assumption":"rejected_by_audit_and_verifier", "checked_executable_mutations":mutation_results, "nested_configuration":"audit_rejected_verifier_true_cargo_false"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    #[test]
    fn discovers_and_loads_declarative_gate_configs() {
        let root = repo_root();
        let all = GateConfig::discover_all(&root).unwrap();
        let families: Vec<&str> = all.iter().map(|g| g.family.as_str()).collect();
        assert_eq!(
            families,
            vec![
                "actor-fetch",
                "actor-isolation",
                "flow-kernel",
                "flow-lower"
            ]
        );

        let graph = GateConfig::load(&root, "flow-kernel").unwrap();
        assert_eq!(graph.crate_name, "flow_kernel_checked");
        assert_eq!(graph.package_name, "flow-kernel-checked");
        assert_eq!(graph.correspondence_suite.as_deref(), Some("flow-evidence"));
        assert_eq!(graph.negative_mutations.len(), 7);
        assert!(
            !graph
                .limitations
                .iter()
                .any(|l| l.contains("effect_plan::check_plan")),
            "flow-kernel limitations must not contain hardcoded fetch text"
        );

        let fetch = GateConfig::load(&root, "actor-fetch").unwrap();
        assert_eq!(fetch.crate_name, "fetch_boundary_checked");
        assert_eq!(fetch.package_name, "fetch-boundary-checked");
        assert_eq!(fetch.negative_mutations.len(), 23);
        assert!(fetch
            .limitations
            .iter()
            .any(|l| l.contains("effect_plan::check_plan")));

        let isolation = GateConfig::load(&root, "actor-isolation").unwrap();
        assert_eq!(isolation.crate_name, "actor_broker_checked");
        assert_eq!(isolation.package_name, "actor-broker-checked");
        assert!(!isolation.root_dependency);
        assert_eq!(isolation.correspondence_suite, None);
        assert_eq!(isolation.negative_mutations.len(), 30);

        let flow_lower = GateConfig::load(&root, "flow-lower").unwrap();
        assert_eq!(flow_lower.crate_name, "flow_lower_checked");
        assert_eq!(flow_lower.package_name, "flow-lower-checked");
        assert!(flow_lower.root_dependency);
        assert_eq!(flow_lower.negative_mutations.len(), 23);
    }

    #[test]
    fn gate_config_rejects_invalid_schema_unknown_suite_and_path_escapes() {
        let valid = json!({
            "schema_version": 1,
            "family": "sample",
            "package_name": "sample-checked",
            "crate_name": "sample_checked",
            "crate_dir": "crates/sample-checked",
            "root_dependency": false,
            "report_status": "verified",
            "function_inventory": "verification/sample/function-inventory.json",
            "theorems": "verification/sample/theorems.json",
            "trusted_assumptions": "verification/sample/trusted-assumptions.json",
            "correspondence_suite": null,
            "required_functions": ["check"],
            "limitations": ["Not a release acceptance report"],
            "negative_mutations": [
                {"name": "m1", "file": "lib.rs", "needle": "true", "replacement": "false"}
            ]
        });
        assert!(GateConfig::parse(&serde_json::to_vec(&valid).unwrap(), "sample").is_ok());

        let mut bad_ver = valid.clone();
        bad_ver["schema_version"] = json!(2);
        assert!(GateConfig::parse(&serde_json::to_vec(&bad_ver).unwrap(), "sample").is_err());

        let mut bad_suite = valid.clone();
        bad_suite["correspondence_suite"] = json!("unknown-suite");
        assert!(GateConfig::parse(&serde_json::to_vec(&bad_suite).unwrap(), "sample").is_err());

        let mut empty_limits = valid.clone();
        empty_limits["limitations"] = json!([]);
        assert!(GateConfig::parse(&serde_json::to_vec(&empty_limits).unwrap(), "sample").is_err());

        for (field, bad_value) in [
            ("crate_dir", "../outside"),
            ("crate_dir", "crates/../escape"),
            ("crate_dir", "/abs/crates/sample-checked"),
            ("crate_dir", "crates/a/b"),
            ("crate_dir", "src/sample"),
            (
                "function_inventory",
                "verification/other/function-inventory.json",
            ),
            (
                "function_inventory",
                "verification/sample/../other/function-inventory.json",
            ),
            ("theorems", "/etc/passwd"),
            ("trusted_assumptions", "verification\\sample\\ta.json"),
        ] {
            let mut bad = valid.clone();
            bad[field] = json!(bad_value);
            assert!(
                GateConfig::parse(&serde_json::to_vec(&bad).unwrap(), "sample").is_err(),
                "expected rejection for {field}={bad_value}"
            );
        }

        for bad_mut_file in ["../lib.rs", "/abs/lib.rs", "sub\\lib.rs", "lib.txt"] {
            let mut bad = valid.clone();
            bad["negative_mutations"][0]["file"] = json!(bad_mut_file);
            assert!(
                GateConfig::parse(&serde_json::to_vec(&bad).unwrap(), "sample").is_err(),
                "expected rejection for mutation file={bad_mut_file}"
            );
        }

        assert!(GateConfig::parse(&serde_json::to_vec(&valid).unwrap(), "other").is_err());
    }
}
