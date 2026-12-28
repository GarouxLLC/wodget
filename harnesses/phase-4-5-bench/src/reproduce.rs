use crate::gzip_audit::{
    measure_file, read_crate_stack_size, sha256_file, wasm_declared_memory_pages,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltArtifactRecord {
    pub file: String,
    pub cwd_relative: String,
    pub cargo_args: Vec<String>,
    pub effective_stack_flag: Option<String>,
    pub declared_min_pages: Option<u32>,
    pub declared_max_pages: Option<u32>,
    pub build_secs: f64,
    pub raw_bytes: u64,
    pub gzip_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildSideManifest {
    pub label: String,
    pub requested_rev: Option<String>,
    pub git_rev: String,
    pub clean_worktree: bool,
    pub worktree: String,
    pub out_dir: String,
    pub artifacts: Vec<BuiltArtifactRecord>,
}

fn default_matched_comparison_profile() -> String {
    "web-legacy".to_owned()
}

fn default_production_default_profile() -> String {
    "web-uix-1".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReproBuildManifest {
    pub rustc: String,
    pub cargo: String,
    #[serde(default = "default_matched_comparison_profile")]
    pub matched_comparison_profile: String,
    #[serde(default = "default_production_default_profile")]
    pub production_default_profile: String,
    pub baseline: BuildSideManifest,
    pub candidate: BuildSideManifest,
    pub broker_declared_page_delta: Option<i64>,
    pub actor_core_declared_page_delta: Option<i64>,
    pub actor_full_declared_page_delta: Option<i64>,
}

fn to_abs_clean(p: &Path) -> Result<PathBuf, String> {
    let abs = std::path::absolute(p).map_err(|e| format!("resolve {}: {e}", p.display()))?;
    // Strip Windows verbatim prefix `\\?\` when present so TOML path dependencies
    // and cargo target paths remain portable even when containing spaces.
    let s = abs.to_string_lossy();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        Ok(PathBuf::from(stripped))
    } else {
        Ok(abs)
    }
}

fn git_is_clean(repo: &Path) -> Result<bool, String> {
    let out = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=no"])
        .current_dir(repo)
        .output()
        .map_err(|e| format!("git status in {}: {e}", repo.display()))?;
    if !out.status.success() {
        return Err(format!(
            "git status in {} failed: {}",
            repo.display(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

fn run_cmd(exe: &str, args: &[&str], cwd: &Path, target_dir: Option<&Path>) -> Result<f64, String> {
    let t0 = Instant::now();
    let mut cmd = Command::new(exe);
    cmd.args(args).current_dir(cwd);
    cmd.env("CARGO_INCREMENTAL", "0");
    if let Some(td) = target_dir {
        cmd.env("CARGO_TARGET_DIR", td);
    }
    let status = cmd
        .status()
        .map_err(|e| format!("spawn {exe} in {}: {e}", cwd.display()))?;
    if !status.success() {
        return Err(format!(
            "command `{exe} {}` in {} failed with {status}",
            args.join(" "),
            cwd.display()
        ));
    }
    Ok((t0.elapsed().as_secs_f64() * 100.0).round() / 100.0)
}

fn git_rev_parse(repo: &Path, rev: &str) -> Result<String, String> {
    let out = Command::new("git")
        .args(["rev-parse", rev])
        .current_dir(repo)
        .output()
        .map_err(|e| format!("git rev-parse {rev}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git rev-parse {rev} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn exe_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_owned()
    }
}

fn build_side(
    label: &str,
    requested_rev: Option<&str>,
    worktree: &Path,
    out_dir: &Path,
    target_root: &Path,
    is_baseline: bool,
    cand_repo: &Path,
) -> Result<BuildSideManifest, String> {
    let worktree = to_abs_clean(worktree)?;
    let out_dir = to_abs_clean(out_dir)?;
    let target_root = to_abs_clean(target_root)?;
    let cand_repo = to_abs_clean(cand_repo)?;
    fs::create_dir_all(&out_dir).map_err(|e| format!("mkdir {}: {e}", out_dir.display()))?;
    let rev = git_rev_parse(&worktree, "HEAD")?;
    let clean_worktree = git_is_clean(&worktree)?;
    if let Some(req) = requested_rev {
        let expected = git_rev_parse(&cand_repo, req)?;
        if rev != expected {
            return Err(format!(
                "Finding 9 guard: {label} worktree {} is at HEAD {rev}, expected requested revision {req} ({expected})",
                worktree.display()
            ));
        }
        if is_baseline && !clean_worktree {
            return Err(format!(
                "Finding 9 guard: baseline worktree {} has uncommitted tracked changes",
                worktree.display()
            ));
        }
    }
    let mut artifacts = Vec::new();

    // 1. CLI `wodget` (CWD = worktree root)
    let cli_td = target_root.join(format!("{label}-cli"));
    let cli_args = ["build", "--locked", "--release", "--bin", "wodget"];
    let t = run_cmd("cargo", &cli_args, &worktree, Some(&cli_td))?;
    let cli_bin = exe_name("wodget");
    let cli_src = cli_td.join("release").join(&cli_bin);
    let cli_dst = out_dir.join(&cli_bin);
    fs::copy(&cli_src, &cli_dst).map_err(|e| format!("copy wodget cli: {e}"))?;
    let sz = measure_file(&cli_dst)?;
    artifacts.push(BuiltArtifactRecord {
        file: cli_bin,
        cwd_relative: ".".to_owned(),
        cargo_args: cli_args.iter().map(|s| (*s).to_owned()).collect(),
        effective_stack_flag: None,
        declared_min_pages: None,
        declared_max_pages: None,
        build_secs: t,
        raw_bytes: sz.raw_bytes,
        gzip_bytes: sz.gzip_bytes,
        sha256: sha256_file(&cli_dst)?,
    });

    // 2. Browser compiler `wodget-wasm.wasm` (CWD = crates/wodget-wasm, WASI binary target)
    let ww_cwd = worktree.join("crates/wodget-wasm");
    let ww_td = target_root.join(format!("{label}-wodget-wasm"));
    let ww_args = [
        "build",
        "--locked",
        "--release",
        "--target",
        "wasm32-wasip1",
    ];
    let t = run_cmd("cargo", &ww_args, &ww_cwd, Some(&ww_td))?;
    let ww_src = ww_td.join("wasm32-wasip1/release/wodget-wasm.wasm");
    let ww_dst = out_dir.join("wodget-wasm.wasm");
    fs::copy(&ww_src, &ww_dst).map_err(|e| format!("copy wodget-wasm.wasm: {e}"))?;
    let sz = measure_file(&ww_dst)?;
    let (ww_min, ww_max) = wasm_declared_memory_pages(&ww_dst)?;
    artifacts.push(BuiltArtifactRecord {
        file: "wodget-wasm.wasm".to_owned(),
        cwd_relative: "crates/wodget-wasm".to_owned(),
        cargo_args: ww_args.iter().map(|s| (*s).to_owned()).collect(),
        effective_stack_flag: read_crate_stack_size(&ww_cwd),
        declared_min_pages: Some(ww_min),
        declared_max_pages: ww_max,
        build_secs: t,
        raw_bytes: sz.raw_bytes,
        gzip_bytes: sz.gzip_bytes,
        sha256: sha256_file(&ww_dst)?,
    });

    // 3. `fetch_broker_wasm.wasm` (MUST use CWD = crates/fetch-broker-wasm to pick up -zstack-size=65536!)
    let br_cwd = worktree.join("crates/fetch-broker-wasm");
    let br_td = target_root.join(format!("{label}-broker"));
    let br_args = [
        "build",
        "--locked",
        "--release",
        "--target",
        "wasm32-wasip1",
    ];
    let t = run_cmd("cargo", &br_args, &br_cwd, Some(&br_td))?;
    let br_src = br_td.join("wasm32-wasip1/release/fetch_broker_wasm.wasm");
    let br_dst = out_dir.join("fetch_broker_wasm.wasm");
    fs::copy(&br_src, &br_dst).map_err(|e| format!("copy fetch_broker_wasm.wasm: {e}"))?;
    let sz = measure_file(&br_dst)?;
    let (br_min, br_max) = wasm_declared_memory_pages(&br_dst)?;
    let br_stack = read_crate_stack_size(&br_cwd);
    artifacts.push(BuiltArtifactRecord {
        file: "fetch_broker_wasm.wasm".to_owned(),
        cwd_relative: "crates/fetch-broker-wasm".to_owned(),
        cargo_args: br_args.iter().map(|s| (*s).to_owned()).collect(),
        effective_stack_flag: br_stack,
        declared_min_pages: Some(br_min),
        declared_max_pages: br_max,
        build_secs: t,
        raw_bytes: sz.raw_bytes,
        gzip_bytes: sz.gzip_bytes,
        sha256: sha256_file(&br_dst)?,
    });

    // 4. `actor_wasm_runtime_core.wasm` (CWD = crates/actor-wasm-runtime, --no-default-features -> -zstack-size=131072)
    let ac_cwd = worktree.join("crates/actor-wasm-runtime");
    let ac_td = target_root.join(format!("{label}-actor"));
    let ac_stack = read_crate_stack_size(&ac_cwd);
    let ac_core_args = [
        "build",
        "--locked",
        "--release",
        "--target",
        "wasm32-wasip1",
        "--no-default-features",
    ];
    let t = run_cmd("cargo", &ac_core_args, &ac_cwd, Some(&ac_td))?;
    let ac_src = ac_td.join("wasm32-wasip1/release/actor_wasm_runtime.wasm");
    let ac_core_dst = out_dir.join("actor_wasm_runtime_core.wasm");
    fs::copy(&ac_src, &ac_core_dst)
        .map_err(|e| format!("copy actor_wasm_runtime_core.wasm: {e}"))?;
    let sz = measure_file(&ac_core_dst)?;
    let (ac_min, ac_max) = wasm_declared_memory_pages(&ac_core_dst)?;
    artifacts.push(BuiltArtifactRecord {
        file: "actor_wasm_runtime_core.wasm".to_owned(),
        cwd_relative: "crates/actor-wasm-runtime".to_owned(),
        cargo_args: ac_core_args.iter().map(|s| (*s).to_owned()).collect(),
        effective_stack_flag: ac_stack.clone(),
        declared_min_pages: Some(ac_min),
        declared_max_pages: ac_max,
        build_secs: t,
        raw_bytes: sz.raw_bytes,
        gzip_bytes: sz.gzip_bytes,
        sha256: sha256_file(&ac_core_dst)?,
    });

    // 5. `actor_wasm_runtime.wasm` (CWD = crates/actor-wasm-runtime, default doc-engine features)
    let ac_full_args = [
        "build",
        "--locked",
        "--release",
        "--target",
        "wasm32-wasip1",
    ];
    let t = run_cmd("cargo", &ac_full_args, &ac_cwd, Some(&ac_td))?;
    let ac_full_dst = out_dir.join("actor_wasm_runtime.wasm");
    fs::copy(&ac_src, &ac_full_dst).map_err(|e| format!("copy actor_wasm_runtime.wasm: {e}"))?;
    let sz = measure_file(&ac_full_dst)?;
    let (af_min, af_max) = wasm_declared_memory_pages(&ac_full_dst)?;
    artifacts.push(BuiltArtifactRecord {
        file: "actor_wasm_runtime.wasm".to_owned(),
        cwd_relative: "crates/actor-wasm-runtime".to_owned(),
        cargo_args: ac_full_args.iter().map(|s| (*s).to_owned()).collect(),
        effective_stack_flag: ac_stack,
        declared_min_pages: Some(af_min),
        declared_max_pages: af_max,
        build_secs: t,
        raw_bytes: sz.raw_bytes,
        gzip_bytes: sz.gzip_bytes,
        sha256: sha256_file(&ac_full_dst)?,
    });

    // 6. Matched in-process benchmark runner (`iso_runner_base` vs `iso-runner-cand`)
    if is_baseline {
        let hr_template_dir = cand_repo.join("harnesses/phase-4-5-bench/historical-runner");
        let staged_hr = target_root.join("staged-historical-runner");
        fs::create_dir_all(staged_hr.join("src")).map_err(|e| e.to_string())?;
        let tpl = fs::read_to_string(hr_template_dir.join("Cargo.toml.template"))
            .map_err(|e| format!("read historical Cargo.toml.template: {e}"))?;
        let norm_wt = worktree.to_string_lossy().replace('\\', "/");
        fs::write(
            staged_hr.join("Cargo.toml"),
            tpl.replace("__BASE_WORKTREE__", &norm_wt),
        )
        .map_err(|e| e.to_string())?;
        fs::copy(
            hr_template_dir.join("src/main.rs"),
            staged_hr.join("src/main.rs"),
        )
        .map_err(|e| e.to_string())?;
        fs::copy(
            worktree.join("rust-toolchain.toml"),
            staged_hr.join("rust-toolchain.toml"),
        )
        .map_err(|e| e.to_string())?;
        let locked_path = hr_template_dir.join("Cargo.lock");
        if locked_path.is_file() {
            fs::copy(&locked_path, staged_hr.join("Cargo.lock")).map_err(|e| e.to_string())?;
        } else {
            return Err(format!(
                "missing locked historical runner dependency graph at {}",
                locked_path.display()
            ));
        }

        let hr_td = target_root.join(format!("{label}-runner"));
        let hr_args = ["build", "--locked", "--release", "--bin", "iso_runner_base"];
        let t = run_cmd("cargo", &hr_args, &staged_hr, Some(&hr_td))?;
        let rbin = exe_name("iso_runner_base");
        let rsrc = hr_td.join("release").join(&rbin);
        let rdst = out_dir.join(&rbin);
        fs::copy(&rsrc, &rdst).map_err(|e| format!("copy iso_runner_base: {e}"))?;
        let sz = measure_file(&rdst)?;
        artifacts.push(BuiltArtifactRecord {
            file: rbin,
            cwd_relative: "staged-historical-runner".to_owned(),
            cargo_args: hr_args.iter().map(|s| (*s).to_owned()).collect(),
            effective_stack_flag: None,
            declared_min_pages: None,
            declared_max_pages: None,
            build_secs: t,
            raw_bytes: sz.raw_bytes,
            gzip_bytes: sz.gzip_bytes,
            sha256: sha256_file(&rdst)?,
        });
    } else {
        let bench_dir = worktree.join("harnesses/phase-4-5-bench");
        let cr_td = target_root.join(format!("{label}-runner"));
        let cr_args = ["build", "--locked", "--release", "--bin", "iso-runner-cand"];
        let t = run_cmd("cargo", &cr_args, &bench_dir, Some(&cr_td))?;
        let rbin = exe_name("iso-runner-cand");
        let rsrc = cr_td.join("release").join(&rbin);
        let rdst = out_dir.join(&rbin);
        fs::copy(&rsrc, &rdst).map_err(|e| format!("copy iso-runner-cand: {e}"))?;
        let sz = measure_file(&rdst)?;
        artifacts.push(BuiltArtifactRecord {
            file: rbin,
            cwd_relative: "harnesses/phase-4-5-bench".to_owned(),
            cargo_args: cr_args.iter().map(|s| (*s).to_owned()).collect(),
            effective_stack_flag: None,
            declared_min_pages: None,
            declared_max_pages: None,
            build_secs: t,
            raw_bytes: sz.raw_bytes,
            gzip_bytes: sz.gzip_bytes,
            sha256: sha256_file(&rdst)?,
        });
    }

    Ok(BuildSideManifest {
        label: label.to_owned(),
        requested_rev: requested_rev.map(str::to_owned),
        git_rev: rev,
        clean_worktree,
        worktree: worktree.display().to_string(),
        out_dir: out_dir.display().to_string(),
        artifacts,
    })
}

pub fn cmd_build_artifacts(
    cand_repo: &Path,
    base_rev: &str,
    existing_base_worktree: Option<&Path>,
    out_root: &Path,
) -> Result<ReproBuildManifest, String> {
    // Finding 9: resolve every path to an absolute path BEFORE spawning any
    // child command with a changed working directory (handles relative paths
    // AND workspace paths containing spaces).
    let cand_repo = to_abs_clean(cand_repo)?;
    let out_root = to_abs_clean(out_root)?;
    fs::create_dir_all(&out_root).map_err(|e| e.to_string())?;
    let target_root = out_root.join("cargo-target");
    fs::create_dir_all(&target_root).map_err(|e| e.to_string())?;

    let base_wt: PathBuf = if let Some(wt) = existing_base_worktree {
        to_abs_clean(wt)?
    } else {
        let wt = out_root.join(format!("worktree-{base_rev}"));
        if !wt.join(".git").exists() {
            let wt_str = wt.to_string_lossy().into_owned();
            run_cmd(
                "git",
                &["worktree", "add", "--detach", &wt_str, base_rev],
                &cand_repo,
                None,
            )?;
        }
        to_abs_clean(&wt)?
    };

    let base_out = out_root.join(format!("baseline-{base_rev}"));
    let cand_out = out_root.join("candidate");

    eprintln!(
        "[reproduce] Building historical baseline `{base_rev}` from {}...",
        base_wt.display()
    );
    let baseline = build_side(
        "baseline",
        Some(base_rev),
        &base_wt,
        &base_out,
        &target_root,
        true,
        &cand_repo,
    )?;
    eprintln!(
        "[reproduce] Building candidate from {}...",
        cand_repo.display()
    );
    let candidate = build_side(
        "candidate",
        None,
        &cand_repo,
        &cand_out,
        &target_root,
        false,
        &cand_repo,
    )?;

    let find_pages = |side: &BuildSideManifest, fname: &str| -> Option<i64> {
        side.artifacts
            .iter()
            .find(|a| a.file == fname)
            .and_then(|a| a.declared_min_pages)
            .map(i64::from)
    };
    let page_delta = |fname: &str| -> Option<i64> {
        Some(find_pages(&candidate, fname)? - find_pages(&baseline, fname)?)
    };

    let capture = |exe: &str, args: &[&str]| -> String {
        Command::new(exe)
            .args(args)
            .output()
            .ok()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_owned()
            })
            .unwrap_or_else(|| "unknown".to_owned())
    };
    let manifest = ReproBuildManifest {
        rustc: capture("rustc", &["--version"]),
        cargo: capture("cargo", &["--version"]),
        matched_comparison_profile: default_matched_comparison_profile(),
        production_default_profile: default_production_default_profile(),
        broker_declared_page_delta: page_delta("fetch_broker_wasm.wasm"),
        actor_core_declared_page_delta: page_delta("actor_wasm_runtime_core.wasm"),
        actor_full_declared_page_delta: page_delta("actor_wasm_runtime.wasm"),
        baseline,
        candidate,
    };
    fs::write(
        out_root.join("build-manifest.json"),
        serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(manifest)
}
