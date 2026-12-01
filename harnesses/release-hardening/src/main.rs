//! Formal-gate driver. Other release-plan commands are still pending.
mod audit;
mod browser;
mod build;
mod correspondence;
mod gate;
mod inventory;
mod process;
mod release;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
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

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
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
    if args.len() != 4 || (args[0] != "formal" && args[0] != "fetch-formal") {
        return Err("usage: release-hardening {formal|fetch-formal} ROOT VERUS OUTPUT | {browser|fetch-browser|release-browser} ROOT OUTPUT | package ROOT BINARY OUTPUT [--candidate] | verify-package DIRECTORY".into());
    }
    let target = if args[0] == "formal" {
        gate::Target::Graph
    } else {
        gate::Target::Fetch
    };
    let root = PathBuf::from(&args[1]).canonicalize()?;
    let verus = PathBuf::from(&args[2]).canonicalize()?;
    let out = PathBuf::from(&args[3]);
    if out.exists() {
        return Err("formal output must be a new directory".into());
    }
    fs::create_dir_all(&out)?;
    let out = out.canonicalize()?;
    let crate_dir = root.join("crates").join(target.directory());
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
    sources(&crate_dir.join("tests"), &mut supporting_sources)?;
    for path in supporting_sources {
        source_identity.insert(
            path.strip_prefix(&root)?
                .to_string_lossy()
                .replace('\\', "/"),
            digest(&fs::read(path)?),
        );
    }
    for name in target.required() {
        if !audit.functions.contains(*name) {
            return Err(format!("missing required target {name}").into());
        }
    }
    for relative in [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "crates/flow-kernel-checked/Cargo.toml",
        "crates/flow-kernel-checked/Cargo.lock",
        "crates/fetch-boundary-checked/Cargo.toml",
        "crates/fetch-boundary-checked/Cargo.lock",
        "verification/flow-kernel/toolchain.json",
        "verification/flow-kernel/tool-files.json",
        target.inventory(),
        "harnesses/release-hardening/Cargo.toml",
        "harnesses/release-hardening/Cargo.lock",
    ] {
        source_identity.insert(relative.to_owned(), digest(&fs::read(root.join(relative))?));
    }
    let snapshot = out.join("production");
    build::snapshot(&root, &snapshot, &mut source_identity)?;
    let core_source = snapshot
        .join("crates")
        .join(target.directory())
        .join("src/lib.rs");
    let (success, result) = gate::verify(target, &verus, &core_source, &out, "verifier")?;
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
    gate::inventory(target, &root, &result)?;
    let functions = result["func-details"]
        .as_object()
        .ok_or("missing function inventory")?;
    for name in &audit.functions {
        if !functions.keys().any(|qualified| {
            qualified.starts_with(&format!("{}::", target.crate_name()))
                && qualified.ends_with(&format!("::{name}"))
        }) {
            return Err(format!("audited function not present in verifier target: {name}").into());
        }
    }
    let controls = gate::negative_controls(target, &verus, &out, &core_source)?;
    let build_identity = build::attest(&snapshot, &out)?;
    let correspondence = correspondence::run(&snapshot, &out, &source_identity)?;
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
    let status = match target {
        gate::Target::Graph => "verified_graph_core_with_compiler_application_evidence",
        gate::Target::Fetch => "verified_fetch_reference_model_with_production_plan_checker",
    };
    let report = json!({"schema_version":1,"status":status,"target":target.crate_name(),
        "sources":source_identity,"functions":audit.functions,"verifier":result["verus"],"results":checks,
        "tool_files":tool_identity,"rustc":rust_identity,"negative_controls":controls,
        "ordinary_build":build_identity,
        "compiler_correspondence":correspondence,
        "driver_executable_sha256":digest(&fs::read(env::current_exe()?)?),
        "verifier_executable_sha256":digest(&fs::read(&verus)?),
        "limitations":["Not a release acceptance report","Compiler conversion/lowering and JavaScript remain unproved","Only effect_plan::check_plan is production-executed from the fetch model; dispatch/authority/trace are reference semantics","Browser correspondence and remaining release gates are separate requirements"]});
    fs::write(out.join("report.json"), serde_json::to_vec_pretty(&report)?)?;
    println!("{} verified: {} obligations; negative controls; same-snapshot release compiler and 16-case graph feature parity passed; remaining release gates are separate", target.crate_name(), checks["verified"]);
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
