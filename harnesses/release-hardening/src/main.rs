//! Formal-gate and ledger-check driver.
mod audit;
mod browser;
mod build;
mod correspondence;
mod gate;
mod inventory;
mod ledger;
mod process;
mod release;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    thread,
};

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sources(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    gate::ordinary_file(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        gate::ordinary_file(&entry.path())?;
        let metadata = fs::symlink_metadata(entry.path())?;
        if metadata.file_type().is_symlink() {
            return Err("linked verification source".into());
        }
        if metadata.is_dir() {
            sources(&entry.path(), files)?;
        } else if entry.path().extension().is_some_and(|x| x == "rs") {
            files.push(entry.path());
        }
    }
    Ok(())
}

fn parse_formal_args(args: &[OsString]) -> Option<(String, PathBuf, PathBuf, PathBuf)> {
    if args.len() == 6 && args[0] == "formal" && args[1] == "--target" {
        let family = args[2].to_str()?.to_owned();
        return Some((
            family,
            PathBuf::from(&args[3]),
            PathBuf::from(&args[4]),
            PathBuf::from(&args[5]),
        ));
    }
    if args.len() == 4 && args[0] == "formal" {
        return Some((
            "flow-kernel".to_owned(),
            PathBuf::from(&args[1]),
            PathBuf::from(&args[2]),
            PathBuf::from(&args[3]),
        ));
    }
    if args.len() == 4 && args[0] == "fetch-formal" {
        return Some((
            "actor-fetch".to_owned(),
            PathBuf::from(&args[1]),
            PathBuf::from(&args[2]),
            PathBuf::from(&args[3]),
        ));
    }
    None
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if (args.len() == 1 || args.len() == 2) && args[0] == "ledger-check" {
        let root = if args.len() == 2 {
            PathBuf::from(&args[1])
        } else {
            PathBuf::from(".")
        };
        return ledger::check(&root);
    }
    if args.len() == 3 && args[0] == "release-browser" {
        return browser::release(Path::new(&args[1]), Path::new(&args[2]));
    }
    if (args.len() == 4 || args.len() == 5) && args[0] == "package" {
        if args.len() == 5 && args[4] != "--candidate" {
            return Err("unknown package option".into());
        }
        return release::package(
            Path::new(&args[1]),
            Path::new(&args[2]),
            Path::new(&args[3]),
            args.len() == 5,
        );
    }
    if args.len() == 2 && args[0] == "verify-package" {
        return release::verify(Path::new(&args[1]));
    }
    if args.len() == 1 && args[0] == "fetch-inventory" {
        return inventory::run_in_place(Path::new("."));
    }
    if args.len() == 2 && args[0] == "fetch-inventory" {
        return inventory::run_in_place(Path::new(&args[1]));
    }
    if args.len() == 3 && args[0] == "fetch-inventory" {
        return inventory::run(Path::new(&args[1]), Path::new(&args[2]));
    }
    if args.len() == 3 && (args[0] == "browser" || args[0] == "fetch-browser") {
        return browser::run(
            Path::new(&args[1]),
            Path::new(&args[2]),
            args[0] == "fetch-browser",
        );
    }
    let Some((family, root_arg, verus_arg, out_arg)) = parse_formal_args(&args) else {
        return Err("usage: release-hardening formal [--target FAMILY] ROOT VERUS OUTPUT | fetch-formal ROOT VERUS OUTPUT | ledger-check [ROOT] | fetch-inventory [ROOT [OUTPUT]] | {browser|fetch-browser|release-browser} ROOT OUTPUT | package ROOT BINARY OUTPUT [--candidate] | verify-package DIRECTORY".into());
    };
    let root = root_arg.canonicalize()?;
    let verus = verus_arg.canonicalize()?;
    let out = out_arg;
    if out.exists() {
        return Err("formal output must be a new directory".into());
    }
    let target = gate::GateConfig::load(&root, &family)?;
    let checked_crates = gate::GateConfig::discover_all(&root)?;
    fs::create_dir_all(&out)?;
    let out = out.canonicalize()?;
    let crate_dir = root.join(&target.crate_dir);
    let tool_identity = gate::tools(&root, &verus)?;
    let rust_identity = gate::rust(&out)?;
    if crate_dir.join("build.rs").exists() {
        return Err("unreviewed executable build script".into());
    }
    let mut files = vec![];
    sources(&crate_dir.join("src"), &mut files)?;
    files.sort();
    let mut source_identity = BTreeMap::new();
    let mut audit = audit::Audit::default();
    for path in &files {
        let bytes = fs::read(path)?;
        audit.source(std::str::from_utf8(&bytes)?)?;
        source_identity.insert(
            path.strip_prefix(&root)?
                .to_string_lossy()
                .replace('\\', "/"),
            digest(&bytes),
        );
    }
    if audit.functions.is_empty() {
        return Err("empty verification function inventory".into());
    }
    let mut supporting_sources = Vec::new();
    sources(
        &root.join("harnesses/release-hardening/src"),
        &mut supporting_sources,
    )?;
    if crate_dir.join("tests").is_dir() {
        sources(&crate_dir.join("tests"), &mut supporting_sources)?;
    }
    for path in supporting_sources {
        source_identity.insert(
            path.strip_prefix(&root)?
                .to_string_lossy()
                .replace('\\', "/"),
            digest(&fs::read(path)?),
        );
    }
    for name in &target.required_functions {
        if !audit.functions.contains(name) {
            return Err(format!("missing required target {name}").into());
        }
    }
    let mut pinned_files: BTreeSet<String> = [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "verification/flow-kernel/toolchain.json",
        "verification/flow-kernel/tool-files.json",
        "harnesses/release-hardening/Cargo.toml",
        "harnesses/release-hardening/Cargo.lock",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    pinned_files.insert(target.gate_path());
    pinned_files.insert(target.function_inventory.clone());
    pinned_files.insert(target.theorems.clone());
    pinned_files.insert(target.trusted_assumptions.clone());
    for checked in &checked_crates {
        pinned_files.insert(checked.crate_manifest());
        pinned_files.insert(checked.crate_lock());
    }
    for relative in pinned_files {
        source_identity.insert(relative.clone(), digest(&fs::read(root.join(&relative))?));
    }
    let snapshot = out.join("production");
    build::snapshot(&root, &snapshot, &mut source_identity, &checked_crates)?;
    let core_source = snapshot.join(&target.crate_dir).join("src/lib.rs");
    let (success, result) = gate::verify(&target, &verus, &core_source, &out, "verifier")?;
    let checks = &result["verification-results"];
    if !success
        || checks["success"] != true
        || checks["errors"] != 0
        || checks["encountered-error"] != false
        || checks["encountered-vir-error"] != false
        || checks["is-verifying-entire-crate"] != true
        || checks["verified"].as_u64().unwrap_or(0) == 0
    {
        return Err("verification failed or omitted required whole-crate checks".into());
    }
    let pin: Value = serde_json::from_slice(&fs::read(
        root.join("verification/flow-kernel/toolchain.json"),
    )?)?;
    if result["verus"]["version"] != pin["verus_version"]
        || result["verus"]["commit"] != pin["verus_commit"]
    {
        return Err("verifier identity mismatch".into());
    }
    gate::inventory(&target, &root, &result)?;
    let functions = result["func-details"]
        .as_object()
        .ok_or("missing function inventory")?;
    for name in &audit.functions {
        if !functions.keys().any(|qualified| {
            qualified.starts_with(&format!("{}::", target.crate_name))
                && qualified.ends_with(&format!("::{name}"))
        }) {
            return Err(format!("audited function not present in verifier target: {name}").into());
        }
    }
    let controls = gate::negative_controls(&target, &verus, &out, &core_source)?;
    let build_identity = build::attest(&snapshot, &out, &checked_crates)?;
    let correspondence = match target.correspondence_suite.as_deref() {
        Some("flow-evidence") => {
            correspondence::run(&snapshot, &out, &source_identity, &checked_crates)?
        }
        None => Value::Null,
        Some(other) => return Err(format!("unknown correspondence suite `{other}`").into()),
    };
    for (path, hash) in &source_identity {
        if digest(&fs::read(root.join(path))?) != *hash {
            return Err(format!("source changed during verification: {path}").into());
        }
        let copied = snapshot.join(path);
        if copied.exists() && digest(&fs::read(copied)?) != *hash {
            return Err(format!("snapshot changed during verification/build: {path}").into());
        }
    }
    gate::tools(&root, &verus)?;
    let report = json!({"schema_version":1,"status":target.report_status,"family":target.family,"target":target.crate_name,
        "sources":source_identity,"functions":audit.functions,"verifier":result["verus"],"results":checks,
        "tool_files":tool_identity,"rustc":rust_identity,"negative_controls":controls,
        "ordinary_build":build_identity,
        "compiler_correspondence":correspondence,
        "driver_executable_sha256":digest(&fs::read(env::current_exe()?)?),
        "verifier_executable_sha256":digest(&fs::read(&verus)?),
        "limitations":["Not a release acceptance report","Compiler conversion/lowering and JavaScript remain unproved","Only effect_plan::check_plan is production-executed from the fetch model; dispatch/authority/trace are reference semantics","Browser correspondence and remaining release gates are separate requirements"]});
    fs::write(out.join("report.json"), serde_json::to_vec_pretty(&report)?)?;
    println!("{} ({}) verified: {} obligations; negative controls; same-snapshot release compiler checks passed; remaining release gates are separate", target.crate_name, target.family, checks["verified"]);
    Ok(())
}

fn main() {
    // The pinned syntax parser uses recursive descent; Windows main threads
    // otherwise have too little stack for nested quantified Verus signatures.
    let result = thread::Builder::new()
        .name("formal-driver".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(|| run().map_err(|error| error.to_string()))
        .map_err(|error| error.to_string())
        .and_then(|worker| {
            worker
                .join()
                .map_err(|_| "formal driver panicked".to_owned())
        })
        .and_then(|result| result);
    if let Err(error) = result {
        eprintln!("formal gate: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formal_cli_supports_target_flag_and_legacy_aliases() {
        let to_os = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();

        let (family, root, verus, out) = parse_formal_args(&to_os(&[
            "formal",
            "--target",
            "actor-fetch",
            ".",
            "v",
            "o",
        ]))
        .unwrap();
        assert_eq!(family, "actor-fetch");
        assert_eq!(root, PathBuf::from("."));
        assert_eq!(verus, PathBuf::from("v"));
        assert_eq!(out, PathBuf::from("o"));

        let (family, ..) = parse_formal_args(&to_os(&["formal", ".", "v", "o"])).unwrap();
        assert_eq!(family, "flow-kernel");

        let (family, ..) = parse_formal_args(&to_os(&["fetch-formal", ".", "v", "o"])).unwrap();
        assert_eq!(family, "actor-fetch");

        assert!(parse_formal_args(&to_os(&["formal", "--target", "flow-kernel"])).is_none());
    }
}
