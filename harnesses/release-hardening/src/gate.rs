use crate::{audit, digest, process};
use serde_json::{json, Value};
use std::{collections::BTreeSet, fs, path::Path, process::Command, time::Duration};
type Error = Box<dyn std::error::Error>;

#[derive(Clone, Copy)]
pub enum Target {
    Graph,
    Fetch,
}
impl Target {
    pub fn crate_name(self) -> &'static str {
        match self {
            Self::Graph => "flow_kernel_checked",
            Self::Fetch => "fetch_boundary_checked",
        }
    }
    pub fn directory(self) -> &'static str {
        match self {
            Self::Graph => "flow-kernel-checked",
            Self::Fetch => "fetch-boundary-checked",
        }
    }
    pub fn inventory(self) -> &'static str {
        match self {
            Self::Graph => "verification/flow-kernel/function-inventory.json",
            Self::Fetch => "verification/actor-fetch/function-inventory.json",
        }
    }
    pub fn required(self) -> &'static [&'static str] {
        match self {
            Self::Graph => &[
                "check",
                "check_slice",
                "check_solution",
                "excludes",
                "check_witness",
                "transfer",
                "compatible",
                "slice_preserves_path",
                "certificate_coverage",
                "graph_exclusion",
            ],
            Self::Fetch => &[
                "check_plan",
                "check_grant",
                "check_owned",
                "check_value",
                "check_data",
                "confined_has_no_ambient",
                "closure_preserves_authority",
                "check_request",
                "admit_dispatch",
                "execute",
                "finite_trace_mediation",
                "finite_trace_transfer",
            ],
        }
    }
}

pub fn verify(
    target: Target,
    verus: &Path,
    source: &Path,
    out: &Path,
    name: &str,
) -> Result<(bool, Value), Error> {
    let tool_root = verus.parent().ok_or("verifier has no directory")?;
    let solver = tool_root.join(if cfg!(windows) { "z3.exe" } else { "z3" });
    let mut command = Command::new(verus);
    command
        .args(["--crate-type", "lib", "--crate-name", target.crate_name()])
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

pub fn inventory(target: Target, root: &Path, result: &Value) -> Result<(), Error> {
    let inventory: Value = serde_json::from_slice(&fs::read(root.join(target.inventory()))?)?;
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
    target: Target,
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
    let mutations: &[(&str, &str, &str, &str)] = match target {
        Target::Graph => &[("control-transfer", "transfer.rs", "control: true", "control: false")],
        Target::Fetch => &[
            ("actor-identity", "effect_plan.rs", "a.actor == b.actor &&", "true &&"),
            ("independent-approval", "effect_plan.rs", "&& grant_equal(policy.approved[approved_slot], grant)", "&& true"),
            ("retired-invocation", "dispatch.rs", "if !current.alive || !call.live ||", "if !current.alive || false ||"),
            ("ambient-authority", "authority.rs", "&& crate::effect_plan::check_grant(policy, grant, declared_slot, approved_slot),\n        _ => false,", "&& crate::effect_plan::check_grant(policy, grant, declared_slot, approved_slot),\n        _ => true,"),
            ("cancel-state", "mediation.rs", "state.calls.set(*invocation, Invocation { live:false, ..call });\n            Observation::Cancelled", "state.calls.set(*invocation, Invocation { live:true, ..call });\n            Observation::Cancelled"),
            ("return-state", "mediation.rs", "state.calls.set(*invocation, Invocation { live:false, ..call });\n                Observation::Returned", "state.calls.set(*invocation, Invocation { live:true, ..call });\n                Observation::Returned"),
            ("dispose-state", "mediation.rs", "state.alive = false; Observation::Disposed", "state.alive = true; Observation::Disposed"),
            ("generation-state", "mediation.rs", "state.generation += 1; Observation::Replaced", "state.generation += 0; Observation::Replaced"),
            ("issued-state", "mediation.rs", "state.calls.set(*invocation, Invocation { issued:true, ..call });", "state.calls.set(*invocation, Invocation { issued:false, ..call });"),
            ("returned-authority", "mediation.rs", "if !authority::check_data(value, usize::MAX) {", "if false {"),
        ],
    };
    let mut mutation_results = serde_json::Map::new();
    for (name, file, needle, replacement) in mutations {
        let path = source.parent().ok_or("source directory")?.join(file);
        let original = fs::read_to_string(&path)?;
        let normalized = original.replace("\r\n", "\n");
        if normalized.matches(needle).count() != 1 {
            return Err(format!("{name} mutation no longer matches exactly once").into());
        }
        fs::write(&path, normalized.replace(needle, replacement))?;
        let verified = verify(target, verus, source, out, &format!("negative-{name}"));
        fs::write(&path, original)?;
        let (success, result) = verified?;
        if success
            || result["verification-results"]["errors"]
                .as_u64()
                .unwrap_or(0)
                == 0
        {
            return Err(format!("checked executable mutation {name} escaped verification").into());
        }
        mutation_results.insert((*name).into(), "rejected".into());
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
    fs::write(control.join("src/lib.rs"), format!("{divergence}\n#[cfg(test)] #[test] fn ordinary_erasure_returns_false() {{ assert!(!divergent()); }}"))?;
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
