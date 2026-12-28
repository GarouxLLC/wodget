mod cdp;
mod gzip_audit;
mod lifecycle_bench;
mod report;
mod reproduce;
mod stats;
mod win_proc;
mod workloads;

use cdp::{
    BrowserCancelStormReport, BrowserHydrationReport, BrowserInteractionReport,
    BrowserStartupReport, BrowserStrictReceiptReport, ExpectedStrictReceipt, ListScalingReport,
    ProductionServerReport, StartupDiagnosticBreakdown, bench_browser_cancellation_storm,
    bench_browser_ssr_and_strict, bench_browser_startup_and_interaction, bench_list_scaling,
    bench_production_server_asset_heavy, bench_startup_diagnostic_breakdown, chromium_version,
    find_chromium, parse_observed_replay_batches,
};
use gzip_audit::{
    BundleSizeAudit, FileSizeEntry, audit_bundle, measure_file, sha256_file,
    wasm_declared_memory_pages,
};
use serde::Serialize;
use serde_json::{Value, json};
use stats::{
    MemoryStats, TimeStats, pct_delta, round3, summarize_memory, summarize_times,
    summarize_times_paired,
};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Command;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use win_proc::run_measured;
use wodget_ssr::{
    AsyncSsrOutput, AsyncSsrRequest, ClosureSsrTransport, PreparedBundle, SsrQueryOutcome,
    SyncTransportAdapter, stream_page_prepared_async,
};
use workloads::{
    StagedWorkload, generate_actor_sweep_dense, generate_actor_sweep_sparse,
    generate_b3_dense_65x64, generate_b3_dense_4096, generate_browser_interactive_app,
    generate_c1_large_schema, generate_c2_many_endpoints, generate_cancellation_storm_app,
    generate_list_scaling_app, generate_long_list_app, generate_mixed_doc_core, stage_wodget_site,
};

const MATCHED_BASELINE_TARGET_PROFILE: &str = "web-legacy";
const PRODUCTION_DEFAULT_TARGET_PROFILE: &str = "web-uix-1";

fn canonical_target_profile(raw: &str) -> Result<&'static str, String> {
    match raw {
        "web-legacy" | "legacy" => Ok(MATCHED_BASELINE_TARGET_PROFILE),
        "web-uix-1" | "uix1" => Ok(PRODUCTION_DEFAULT_TARGET_PROFILE),
        other => Err(format!(
            "unknown target profile `{other}` (expected `web-legacy` or `web-uix-1`)"
        )),
    }
}

fn resolve_workload_target_profile(
    w: &StagedWorkload,
    default_profile: &str,
) -> Result<&'static str, String> {
    match w.profile.as_deref() {
        Some(profile) => canonical_target_profile(profile),
        None => canonical_target_profile(default_profile),
    }
}

#[derive(Debug, Clone, Serialize)]
struct ArtifactInfo {
    file: String,
    raw_bytes: u64,
    gzip_bytes: u64,
    declared_min_pages: Option<u32>,
    sha256: String,
}

#[derive(Debug, Clone, Serialize)]
struct EnvironmentMeta {
    os: String,
    cpu: String,
    ram_gib: String,
    rustc: String,
    cargo: String,
    chromium: String,
    baseline_rev: String,
    candidate_rev: String,
    default_target_profile: String,
    production_default_profile: String,
    baseline_artifacts: Vec<ArtifactInfo>,
    candidate_artifacts: Vec<ArtifactInfo>,
    noise_floor_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
struct PhaseMedians {
    load_parse_ms: f64,
    check_ms: f64,
    emit_ms: f64,
    attach_validate_ms: f64,
    write_ms: f64,
    total_in_proc_ms: f64,
}

#[derive(Debug, Clone, Serialize)]
struct ModeCompileSummary {
    mode_key: String,
    revision: String,
    target_profile: String,
    per_actor_isolation: bool,
    embed: bool,
    flow_contract: bool,
    samples: usize,
    wall_time: TimeStats,
    memory: MemoryStats,
    phases: Option<PhaseMedians>,
    bundle_size: Option<BundleSizeAudit>,
    actor_count: usize,
    relay_edge_count: usize,
    has_aggregate_wir: bool,
    exit_code: i32,
}

#[derive(Debug, Clone, Serialize)]
struct ThreeWayDelta {
    /// Candidate default isolated vs Historical opt-in isolated (implementation regression)
    cand_iso_vs_base_iso_median_pct: f64,
    cand_iso_vs_base_iso_p95_pct: f64,
    cand_iso_vs_base_iso_rss_pct: f64,
    cand_iso_vs_base_iso_gzip_pct: f64,
    /// Candidate default isolated vs Historical default shared (cost of switching defaults)
    cand_iso_vs_base_shared_median_pct: f64,
    cand_iso_vs_base_shared_p95_pct: f64,
    cand_iso_vs_base_shared_rss_pct: f64,
    cand_iso_vs_base_shared_gzip_pct: f64,
    /// Candidate explicit shared opt-out vs Historical default shared (shared-mode regression)
    cand_shared_vs_base_shared_median_pct: f64,
    cand_shared_vs_base_shared_p95_pct: f64,
    cand_shared_vs_base_shared_rss_pct: f64,
    cand_shared_vs_base_shared_gzip_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
struct WorkloadFourWayReport {
    workload_id: String,
    target_profile: String,
    flow_contract: bool,
    embed: bool,
    samples_per_side: usize,
    warmup: usize,
    base_shared: ModeCompileSummary,
    base_iso: ModeCompileSummary,
    cand_shared: ModeCompileSummary,
    cand_iso: ModeCompileSummary,
    deltas: ThreeWayDelta,
}

#[derive(Debug, Clone, Serialize)]
struct SsrComparisonEntry {
    workload_id: String,
    target_profile: String,
    mode: String,
    base_shared: TimeStats,
    base_iso: TimeStats,
    base_iso_unavailable_reason: Option<String>,
    cand_shared: TimeStats,
    cand_iso: TimeStats,
    mode_notes: BTreeMap<String, String>,
    cand_iso_vs_base_iso_median_pct: f64,
    cand_iso_vs_base_shared_median_pct: f64,
    cand_shared_vs_base_shared_median_pct: f64,
    cand_iso_vs_base_iso_p95_pct: f64,
    base_iso_html_bytes: usize,
    cand_iso_html_bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
struct StrictSsrEntry {
    mode: String,
    omitted: TimeStats,
    enabled: TimeStats,
    median_delta_pct: f64,
    p95_delta_pct: f64,
    peak_retained_replay_bytes: usize,
    observed_batches: usize,
    observed_entries: usize,
}

#[derive(Debug, Clone, Serialize)]
struct PublishSummaryEntry {
    mode: String,
    target_profile: String,
    iters: usize,
    attach_validate: TimeStats,
    write: TimeStats,
    total: TimeStats,
    bytes_written_per_publish: u64,
    retained_generations_count: usize,
    retained_generations_bytes: u64,
    reader_reads_ok: usize,
    reader_mixed_generations: usize,
    cleanup_warnings: usize,
}

#[derive(Debug, Clone, Serialize)]
struct RuntimeScenarioComparison {
    scenario: String,
    target_profile: String,
    base_target_profile: String,
    cand_target_profile: String,
    base_total_ms: f64,
    cand_total_ms: f64,
    delta_total_pct: f64,
    base_event_us: TimeStats,
    cand_event_us: TimeStats,
    base_extra: Value,
    cand_extra: Value,
}

#[derive(Debug, Clone, Serialize)]
struct CliDirectEntry {
    app: String,
    target_profile: String,
    base_target_profile: String,
    cand_target_profile: String,
    cand_default_iso_wall: TimeStats,
    cand_default_iso_mem: MemoryStats,
    cand_shared_optout_wall: TimeStats,
    cand_shared_optout_mem: MemoryStats,
    cand_shared_emitted_warning: bool,
    base_cli_shared_wall: TimeStats,
    base_cli_shared_mem: MemoryStats,
    cand_default_vs_base_shared_median_pct: f64,
    cand_optout_vs_base_shared_median_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
struct FullCampaignReport {
    schema_version: u32,
    environment: EnvironmentMeta,
    compiler_apps: Vec<WorkloadFourWayReport>,
    compiler_cli_direct: Vec<CliDirectEntry>,
    compiler_flow_contracts: Vec<WorkloadFourWayReport>,
    compiler_scaling: Vec<WorkloadFourWayReport>,
    compiler_over_budget: Value,
    ssr_comparisons: Vec<SsrComparisonEntry>,
    ssr_fanout: Vec<SsrComparisonEntry>,
    strict_ssr: Vec<StrictSsrEntry>,
    publication: Vec<PublishSummaryEntry>,
    runtime_benchmarks: Vec<RuntimeScenarioComparison>,
    sorted_read_grants: Value,
    browser_startup: Vec<BrowserStartupReport>,
    browser_interactions: Vec<BrowserInteractionReport>,
    browser_hydration: Vec<BrowserHydrationReport>,
    browser_strict_receipt: Vec<BrowserStrictReceiptReport>,
    browser_cancel_storms: Vec<BrowserCancelStormReport>,
    startup_diagnostics: Vec<StartupDiagnosticBreakdown>,
    list_scaling: Vec<ListScalingReport>,
    production_server: Option<ProductionServerReport>,
    failures_and_exclusions: Vec<String>,
}

fn capture_ps(script: &str) -> String {
    Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn capture_cmd(exe: &str, args: &[&str]) -> String {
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
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn collect_artifacts(dir: &Path) -> Result<Vec<ArtifactInfo>, String> {
    let mut out = Vec::new();
    let names = [
        "wodget.exe",
        "wodget-wasm.wasm",
        "actor_wasm_runtime_core.wasm",
        "actor_wasm_runtime.wasm",
        "fetch_broker_wasm.wasm",
        "iso_runner_base.exe",
        "iso-runner-cand.exe",
    ];
    for name in names {
        let p = dir.join(name);
        if p.is_file() {
            let sz: FileSizeEntry = measure_file(&p)?;
            let sha = sha256_file(&p)?;
            let declared_min_pages = if name.ends_with(".wasm") {
                wasm_declared_memory_pages(&p).ok().map(|(m, _)| m)
            } else {
                None
            };
            out.push(ArtifactInfo {
                file: name.to_owned(),
                raw_bytes: sz.raw_bytes,
                gzip_bytes: sz.gzip_bytes,
                declared_min_pages,
                sha256: sha,
            });
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn build_runner_args(
    w: &StagedWorkload,
    out_dir: &Path,
    target_profile: &str,
    per_actor: bool,
    embed: bool,
    enable_ssr: bool,
    use_contract: bool,
    runtime_dir: Option<&Path>,
) -> Vec<String> {
    let mut args = vec!["compile-iso".to_owned()];
    if per_actor {
        args.push("--per-actor-isolation".to_owned());
    } else {
        args.push("--shared-instance".to_owned());
    }
    if embed {
        args.push("--embed".to_owned());
    }
    if enable_ssr {
        args.push("--enable-ssr".to_owned());
    }
    if let Some(root) = &w.root {
        args.push("--root".to_owned());
        args.push(root.to_string_lossy().into_owned());
    }
    args.push(format!("--target-profile={target_profile}"));
    if use_contract && let Some(c) = &w.contract {
        args.push(format!("--flow-contract={}", c.display()));
    }
    if let Some(rdir) = runtime_dir {
        args.push(format!("--runtime-dir={}", rdir.display()));
    }
    args.push(w.source.to_string_lossy().into_owned());
    args.push(w.policy.to_string_lossy().into_owned());
    args.push(out_dir.to_string_lossy().into_owned());
    args
}

fn build_cli_compile_args(
    source: &Path,
    policy: &Path,
    out_dir: &Path,
    runtime_dir: &Path,
    target_profile: &str,
    shared_instance: bool,
    root: Option<&Path>,
) -> Vec<String> {
    let mut args = Vec::new();
    if shared_instance {
        args.push("--no-per-actor-isolation".to_owned());
    }
    if let Some(root_dir) = root {
        args.push("--root".to_owned());
        args.push(root_dir.to_string_lossy().into_owned());
    }
    args.push(format!("--target-profile={target_profile}"));
    args.push(format!("--runtime-dir={}", runtime_dir.display()));
    args.push("compile-wasm".to_owned());
    args.push(source.to_string_lossy().into_owned());
    args.push(policy.to_string_lossy().into_owned());
    args.push(out_dir.to_string_lossy().into_owned());
    args
}

fn build_runtime_bench_args(scenario: &str, target_profile: &str) -> Vec<String> {
    vec![
        "runtime-bench".to_owned(),
        scenario.to_owned(),
        format!("--target-profile={target_profile}"),
    ]
}

fn parse_and_verify_runner_profile(
    stdout: &str,
    requested_profile: &str,
    context_label: &str,
) -> Result<(Value, String), String> {
    let v: Value = serde_json::from_str(stdout.trim())
        .map_err(|e| format!("invalid runner JSON for {context_label}: {e}"))?;
    let reported = v
        .get("target_profile")
        .and_then(|p| p.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            format!("missing required `target_profile` in runner JSON output for {context_label}")
        })?;
    let canonical = canonical_target_profile(reported).map_err(|e| {
        format!("invalid `target_profile` in runner JSON output for {context_label}: {e}")
    })?;
    if canonical != requested_profile {
        return Err(format!(
            "target_profile mismatch for {context_label}: requested `{requested_profile}`, runner reported `{canonical}`"
        ));
    }
    Ok((v, canonical.to_owned()))
}

fn summary_target_profile(
    reported: Option<&str>,
    exit_code: i32,
    requested_profile: &str,
    context_label: &str,
) -> Result<String, String> {
    match reported {
        Some(actual) => Ok(actual.to_owned()),
        None if exit_code == 0 => Err(format!(
            "runner succeeded (exit_code=0) without reporting `target_profile` for {context_label}"
        )),
        None => Ok(requested_profile.to_owned()),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_four_way_compile(
    w: &StagedWorkload,
    default_target_profile: &str,
    use_contract: bool,
    embed: bool,
    enable_ssr: bool,
    samples: usize,
    warmup: usize,
    base_runner: &Path,
    cand_runner: &Path,
    base_rt_dir: &Path,
    cand_rt_dir: &Path,
    out_root: &Path,
    repo_root: &Path,
) -> Result<WorkloadFourWayReport, String> {
    let target_profile = resolve_workload_target_profile(w, default_target_profile)?;
    // 0: base_shared, 1: base_iso, 2: cand_shared, 3: cand_iso
    let specs: [(&str, &str, &Path, &Path, bool); 4] = [
        ("base_shared", "d014ef1", base_runner, base_rt_dir, false),
        ("base_iso", "d014ef1", base_runner, base_rt_dir, true),
        ("cand_shared", "candidate", cand_runner, cand_rt_dir, false),
        ("cand_iso", "candidate", cand_runner, cand_rt_dir, true),
    ];

    let mut walls = [vec![], vec![], vec![], vec![]];
    let mut pair_ids = [vec![], vec![], vec![], vec![]];
    let mut rss = [vec![], vec![], vec![], vec![]];
    let mut pf = [vec![], vec![], vec![], vec![]];
    let mut p_load = [vec![], vec![], vec![], vec![]];
    let mut p_chk = [vec![], vec![], vec![], vec![]];
    let mut p_emit = [vec![], vec![], vec![], vec![]];
    let mut p_att = [vec![], vec![], vec![], vec![]];
    let mut p_wr = [vec![], vec![], vec![], vec![]];
    let mut p_tot = [vec![], vec![], vec![], vec![]];
    let mut last_rc = [0i32; 4];
    let mut reported_profiles: [Option<String>; 4] = [None, None, None, None];
    let mut actor_counts = [0usize; 4];
    let mut relay_counts = [0usize; 4];
    let mut has_agg = [false; 4];
    let mut audits: [Option<BundleSizeAudit>; 4] = [None, None, None, None];

    for iter in 0..(warmup + samples) {
        // Rotate order slightly on alternating iterations to cancel thermal drift
        let order: [usize; 4] = if iter % 2 == 0 {
            [0, 1, 2, 3]
        } else {
            [3, 2, 1, 0]
        };
        for idx in order {
            let (mkey, _rev, runner, rdir, per_actor) = specs[idx];
            let out_dir = out_root.join(format!(
                "{}_{}_c{}_e{}",
                w.id,
                mkey,
                if use_contract { 1 } else { 0 },
                if embed { 1 } else { 0 }
            ));
            let _ = fs::remove_dir_all(&out_dir);
            let args = build_runner_args(
                w,
                &out_dir,
                target_profile,
                per_actor,
                embed,
                enable_ssr,
                use_contract,
                Some(rdir),
            );
            let run = run_measured(runner, &args, Some(repo_root))?;
            if w.expect_failure_code.is_none() && run.exit_code != 0 {
                return Err(format!(
                    "compile failed for {} ({mkey}): rc={}\nstdout={}\nstderr={}",
                    w.id, run.exit_code, run.stdout, run.stderr
                ));
            }
            let parsed_ok = if run.exit_code == 0 {
                let (v, actual_profile) = parse_and_verify_runner_profile(
                    &run.stdout,
                    target_profile,
                    &format!("{} ({mkey})", w.id),
                )?;
                reported_profiles[idx] = Some(actual_profile);
                Some(v)
            } else {
                None
            };
            last_rc[idx] = run.exit_code;
            if iter >= warmup {
                walls[idx].push(run.wall_ms);
                pair_ids[idx].push(iter - warmup);
                rss[idx].push(run.peak_working_set_bytes);
                pf[idx].push(run.peak_pagefile_bytes);
                if let Some(v) = &parsed_ok {
                    p_load[idx].push(v["load_parse_ms"].as_f64().unwrap_or(0.0));
                    p_chk[idx].push(v["check_ms"].as_f64().unwrap_or(0.0));
                    p_emit[idx].push(v["emit_ms"].as_f64().unwrap_or(0.0));
                    p_att[idx].push(v["attach_validate_ms"].as_f64().unwrap_or(0.0));
                    p_wr[idx].push(v["write_ms"].as_f64().unwrap_or(0.0));
                    p_tot[idx].push(v["total_ms"].as_f64().unwrap_or(0.0));
                    actor_counts[idx] = v["actor_count"].as_u64().unwrap_or(0) as usize;
                    relay_counts[idx] = v["relay_edge_count"].as_u64().unwrap_or(0) as usize;
                    has_agg[idx] = v["has_aggregate_wir"].as_bool().unwrap_or(false);
                }
            }
            if iter == warmup + samples - 1 && run.exit_code == 0 {
                audits[idx] = Some(audit_bundle(&out_dir, Some(rdir), per_actor)?);
            }
        }
    }

    let make_summary = |idx: usize| -> Result<ModeCompileSummary, String> {
        let (mkey, rev, _, _, per_actor) = specs[idx];
        let recorded_profile = summary_target_profile(
            reported_profiles[idx].as_deref(),
            last_rc[idx],
            target_profile,
            &format!("{} ({mkey})", w.id),
        )?;
        let phases = if !p_tot[idx].is_empty() {
            Some(PhaseMedians {
                load_parse_ms: summarize_times(&p_load[idx]).median_ms,
                check_ms: summarize_times(&p_chk[idx]).median_ms,
                emit_ms: summarize_times(&p_emit[idx]).median_ms,
                attach_validate_ms: summarize_times(&p_att[idx]).median_ms,
                write_ms: summarize_times(&p_wr[idx]).median_ms,
                total_in_proc_ms: summarize_times(&p_tot[idx]).median_ms,
            })
        } else {
            None
        };
        Ok(ModeCompileSummary {
            mode_key: mkey.to_owned(),
            revision: rev.to_owned(),
            target_profile: recorded_profile,
            per_actor_isolation: per_actor,
            embed,
            flow_contract: use_contract,
            samples,
            wall_time: summarize_times_paired(&walls[idx], &pair_ids[idx]),
            memory: summarize_memory(&rss[idx], &pf[idx]),
            phases,
            bundle_size: audits[idx].clone(),
            actor_count: actor_counts[idx],
            relay_edge_count: relay_counts[idx],
            has_aggregate_wir: has_agg[idx],
            exit_code: last_rc[idx],
        })
    };

    let bs = make_summary(0)?;
    let bi = make_summary(1)?;
    let cs = make_summary(2)?;
    let ci = make_summary(3)?;

    let gz_of = |s: &ModeCompileSummary| -> f64 {
        s.bundle_size
            .as_ref()
            .map(|a| a.total_with_runtime_gzip_bytes as f64)
            .unwrap_or(0.0)
    };
    let deltas = ThreeWayDelta {
        cand_iso_vs_base_iso_median_pct: pct_delta(ci.wall_time.median_ms, bi.wall_time.median_ms),
        cand_iso_vs_base_iso_p95_pct: pct_delta(ci.wall_time.p95_ms, bi.wall_time.p95_ms),
        cand_iso_vs_base_iso_rss_pct: pct_delta(
            ci.memory.peak_working_set_median_bytes as f64,
            bi.memory.peak_working_set_median_bytes as f64,
        ),
        cand_iso_vs_base_iso_gzip_pct: pct_delta(gz_of(&ci), gz_of(&bi)),

        cand_iso_vs_base_shared_median_pct: pct_delta(
            ci.wall_time.median_ms,
            bs.wall_time.median_ms,
        ),
        cand_iso_vs_base_shared_p95_pct: pct_delta(ci.wall_time.p95_ms, bs.wall_time.p95_ms),
        cand_iso_vs_base_shared_rss_pct: pct_delta(
            ci.memory.peak_working_set_median_bytes as f64,
            bs.memory.peak_working_set_median_bytes as f64,
        ),
        cand_iso_vs_base_shared_gzip_pct: pct_delta(gz_of(&ci), gz_of(&bs)),

        cand_shared_vs_base_shared_median_pct: pct_delta(
            cs.wall_time.median_ms,
            bs.wall_time.median_ms,
        ),
        cand_shared_vs_base_shared_p95_pct: pct_delta(cs.wall_time.p95_ms, bs.wall_time.p95_ms),
        cand_shared_vs_base_shared_rss_pct: pct_delta(
            cs.memory.peak_working_set_median_bytes as f64,
            bs.memory.peak_working_set_median_bytes as f64,
        ),
        cand_shared_vs_base_shared_gzip_pct: pct_delta(gz_of(&cs), gz_of(&bs)),
    };

    Ok(WorkloadFourWayReport {
        workload_id: w.id.clone(),
        target_profile: target_profile.to_owned(),
        flow_contract: use_contract,
        embed,
        samples_per_side: samples,
        warmup,
        base_shared: bs,
        base_iso: bi,
        cand_shared: cs,
        cand_iso: ci,
        deltas,
    })
}

fn parse_samples_ms(v: &Value, field: &str) -> Vec<f64> {
    v[field]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
        .unwrap_or_default()
}

struct CapturingAsyncOut {
    html: Vec<u8>,
    observed_batches: Vec<(String, String)>,
}

impl AsyncSsrOutput for CapturingAsyncOut {
    fn replay_batch(&mut self, dom_prefix: &str, escaped_json: &str) -> std::io::Result<()> {
        self.observed_batches
            .push((dom_prefix.to_owned(), escaped_json.to_owned()));
        Ok(())
    }

    fn write_chunk<'a>(
        &'a mut self,
        chunk: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + 'a>> {
        self.html.extend_from_slice(&chunk);
        Box::pin(async { Ok(()) })
    }

    fn flush<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

fn block_on_ready<F: Future>(fut: F) -> F::Output {
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn extract_ssr_dom_prefix(html: &str) -> String {
    let needle = "data-wodget-dom-prefix=\"";
    if let Some(pos) = html.find(needle) {
        let rest = &html[pos + needle.len()..];
        if let Some(end) = rest.find('"') {
            return rest[..end].to_owned();
        }
    }
    String::new()
}

fn render_ssr_html_and_observer_rows(
    bundle_dir: &Path,
) -> Result<(String, ExpectedStrictReceipt), String> {
    let prepared = PreparedBundle::from_dir(bundle_dir).map_err(|e| format!("prepare ssr: {e}"))?;
    let transport = Arc::new(SyncTransportAdapter::new(Arc::new(
        ClosureSsrTransport::new(|req| {
            let json_body = if req.path.contains("load_boot") {
                r#"{"theme":"dark","count":7}"#.to_owned()
            } else if req.path.contains("list_notes") {
                r#"{"items":["n1","n2"],"version":1}"#.to_owned()
            } else {
                r#"{"ok":true}"#.to_owned()
            };
            SsrQueryOutcome::OkJson(json_body)
        }),
    )));
    let req = AsyncSsrRequest::new("/", "");
    let mut out = CapturingAsyncOut {
        html: Vec::new(),
        observed_batches: Vec::new(),
    };
    let ssr_report = block_on_ready(stream_page_prepared_async(
        &prepared, &req, transport, &mut out,
    ))
    .map_err(|e| format!("stream_page_prepared_async: {e}"))?;

    let html = String::from_utf8(out.html).map_err(|e| format!("utf8: {e}"))?;
    let expected_prefix = extract_ssr_dom_prefix(&html);
    let expected_pending = ssr_report
        .queries_dispatched
        .saturating_sub(ssr_report.queries_completed);
    let expected_receipt =
        parse_observed_replay_batches(&out.observed_batches, &expected_prefix, expected_pending)?;
    Ok((html, expected_receipt))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<String> = env::args().skip(1).collect();

    if args.first().map(String::as_str) == Some("lifecycle-bench") {
        return lifecycle_bench::run(&args[1..]);
    }

    if args.first().map(String::as_str) == Some("build-artifacts") {
        let mut repo = PathBuf::from(".");
        let mut base_rev = "d014ef1".to_owned();
        let mut existing_base: Option<PathBuf> = None;
        let mut out_root = PathBuf::from("target/phase-4-5-repro");
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--repo" => {
                    i += 1;
                    repo = PathBuf::from(&args[i]);
                }
                "--base-rev" => {
                    i += 1;
                    base_rev = args[i].clone();
                }
                "--base-worktree" => {
                    i += 1;
                    existing_base = Some(PathBuf::from(&args[i]));
                }
                "--out" => {
                    i += 1;
                    out_root = PathBuf::from(&args[i]);
                }
                other => return Err(format!("unknown build-artifacts arg: {other}").into()),
            }
            i += 1;
        }
        let manifest =
            reproduce::cmd_build_artifacts(&repo, &base_rev, existing_base.as_deref(), &out_root)?;
        println!(
            "Built baseline ({}) and candidate ({}) artifacts cleanly -> {}",
            manifest.baseline.git_rev,
            manifest.candidate.git_rev,
            out_root.join("build-manifest.json").display()
        );
        return Ok(());
    }

    if args.first().map(String::as_str) == Some("report") {
        let mut input = PathBuf::new();
        let mut out_summary: Option<PathBuf> = None;
        let mut out_tables: Option<PathBuf> = None;
        let mut strict_complete = false;
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--input" => {
                    i += 1;
                    input = PathBuf::from(&args[i]);
                }
                "--out-summary" => {
                    i += 1;
                    out_summary = Some(PathBuf::from(&args[i]));
                }
                "--out-tables" => {
                    i += 1;
                    out_tables = Some(PathBuf::from(&args[i]));
                }
                "--strict-complete" => {
                    strict_complete = true;
                }
                other => return Err(format!("unknown report arg: {other}").into()),
            }
            i += 1;
        }
        let raw_txt = fs::read_to_string(&input)?;
        let root: Value = serde_json::from_str(&raw_txt)?;
        let rep = report::evaluate_campaign_json(&root);
        let md = report::render_breach_markdown(&rep);
        if let Some(p) = out_summary {
            fs::write(p, serde_json::to_string_pretty(&rep)?)?;
        }
        if let Some(p) = out_tables {
            fs::write(p, &md)?;
        } else {
            println!("{md}");
        }
        eprintln!(
            "[report] total={} passed={} breaches={} pending={} failures={} exit_code={}",
            rep.total_checks,
            rep.passed,
            rep.breaches,
            rep.pending,
            rep.failure_count,
            rep.exit_code()
        );
        let code = rep.exit_code();
        if strict_complete && code != 0 {
            std::process::exit(code);
        }
        if code != 0 {
            std::process::exit(code);
        }
        return Ok(());
    }

    if args.first().map(String::as_str) == Some("run") {
        args.remove(0);
    }
    let mut repo_root = PathBuf::from(".");
    let mut base_dir = PathBuf::new();
    let mut cand_dir = PathBuf::new();
    let mut out_dir = PathBuf::from("perf-p45-out");
    let mut base_rev = "d014ef1".to_owned();
    let mut cand_rev = "67f7be5".to_owned();
    let mut default_target_profile = MATCHED_BASELINE_TARGET_PROFILE;
    let mut median_runs = 30usize;
    let mut p95_runs = 100usize;
    let mut interact_events = 1000usize;
    let mut chromium_only = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--repo" => {
                i += 1;
                repo_root = PathBuf::from(&args[i]);
            }
            "--base-dir" => {
                i += 1;
                base_dir = PathBuf::from(&args[i]);
            }
            "--cand-dir" => {
                i += 1;
                cand_dir = PathBuf::from(&args[i]);
            }
            "--out-dir" => {
                i += 1;
                out_dir = PathBuf::from(&args[i]);
            }
            "--base-rev" => {
                i += 1;
                base_rev = args[i].clone();
            }
            "--cand-rev" => {
                i += 1;
                cand_rev = args[i].clone();
            }
            "--target-profile" => {
                i += 1;
                default_target_profile = canonical_target_profile(&args[i])?;
            }
            arg if arg.starts_with("--target-profile=") => {
                let raw = arg.strip_prefix("--target-profile=").unwrap_or_default();
                default_target_profile = canonical_target_profile(raw)?;
            }
            "--median-runs" => {
                i += 1;
                median_runs = args[i].parse()?;
            }
            "--p95-runs" => {
                i += 1;
                p95_runs = args[i].parse()?;
            }
            "--interact-events" => {
                i += 1;
                interact_events = args[i].parse()?;
            }
            "--chromium-only" => {
                chromium_only = true;
            }
            other => return Err(format!("unknown arg: {other}").into()),
        }
        i += 1;
    }

    fs::create_dir_all(&out_dir)?;
    let workloads_dir = out_dir.join("workloads");
    let bundles_dir = out_dir.join("bundles");
    fs::create_dir_all(&workloads_dir)?;
    fs::create_dir_all(&bundles_dir)?;

    let base_wodget = base_dir.join("wodget.exe");
    let cand_wodget = cand_dir.join("wodget.exe");
    let base_runner = base_dir.join("iso_runner_base.exe");
    let cand_runner = cand_dir.join("iso-runner-cand.exe");

    for p in [&base_wodget, &cand_wodget, &base_runner, &cand_runner] {
        if !p.is_file() {
            return Err(format!("missing required binary: {}", p.display()).into());
        }
    }

    let chrome_bin = find_chromium().ok_or("Chromium/Chrome executable not found")?;
    let chrome_ver = chromium_version(&chrome_bin);

    if chromium_only {
        let mut failures = Vec::new();
        let mut browser_startup = Vec::new();
        let mut browser_interactions = Vec::new();
        let mut browser_hydration = Vec::new();
        let mut browser_strict_receipt = Vec::new();
        let mut browser_cancel_storms = Vec::new();

        let b3a_bs = bundles_dir.join("browser_interactive_3a_base_shared_c0_e0");
        let b3a_bi = bundles_dir.join("browser_interactive_3a_base_iso_c0_e0");
        let b3a_cs = bundles_dir.join("browser_interactive_3a_cand_shared_c0_e0");
        let b3a_ci = bundles_dir.join("browser_interactive_3a_cand_iso_c0_e0");

        for (mode_label, bdir, rdir) in [
            ("base_shared", &b3a_bs, &base_dir),
            ("base_iso", &b3a_bi, &base_dir),
            ("cand_shared", &b3a_cs, &cand_dir),
            ("cand_iso", &b3a_ci, &cand_dir),
        ] {
            eprintln!("[p45-bench] [chromium-only] startup+interact {mode_label}...");
            match bench_browser_startup_and_interaction(
                &chrome_bin,
                "browser_interactive_3a",
                mode_label,
                bdir,
                rdir,
                3,
                median_runs,
                p95_runs,
                interact_events,
                true,
            ) {
                Ok((st, inter)) => {
                    browser_startup.push(st);
                    if let Some(ir) = inter {
                        browser_interactions.push(ir);
                    }
                }
                Err(e) => failures.push(format!("chromium startup/interact {mode_label}: {e}")),
            }
        }
        for (wid, actors) in [
            ("sweep_sparse_1a", 1usize),
            ("sweep_sparse_8a", 8),
            ("sweep_sparse_32a", 32),
            ("sweep_sparse_64a", 64),
            ("long_list_200", 1),
        ] {
            for (mode_label, suffix, rdir) in [
                ("base_shared", "base_shared_c0_e0", &base_dir),
                ("base_iso", "base_iso_c0_e0", &base_dir),
                ("cand_shared", "cand_shared_c0_e0", &cand_dir),
                ("cand_iso", "cand_iso_c0_e0", &cand_dir),
            ] {
                let bdir = bundles_dir.join(format!("{wid}_{suffix}"));
                eprintln!("[p45-bench] [chromium-only] sweep {wid} {mode_label}...");
                match bench_browser_startup_and_interaction(
                    &chrome_bin,
                    wid,
                    mode_label,
                    &bdir,
                    rdir,
                    actors,
                    median_runs,
                    p95_runs,
                    0,
                    false,
                ) {
                    Ok((st, _)) => browser_startup.push(st),
                    Err(e) => failures.push(format!("chromium sweep {wid} {mode_label}: {e}")),
                }
            }
        }
        for (mode_label, bdir, rdir, do_strict) in [
            ("base_shared", &b3a_bs, &base_dir, false),
            ("base_iso", &b3a_bi, &base_dir, false),
            ("cand_shared", &b3a_cs, &cand_dir, true),
            ("cand_iso", &b3a_ci, &cand_dir, true),
        ] {
            eprintln!("[p45-bench] [chromium-only] hydration {mode_label} (strict={do_strict})...");
            match render_ssr_html_and_observer_rows(bdir) {
                Ok((ssr_html, expected_rows)) => match bench_browser_ssr_and_strict(
                    &chrome_bin,
                    "browser_interactive_3a",
                    mode_label,
                    bdir,
                    rdir,
                    &ssr_html,
                    &expected_rows,
                    do_strict,
                    p95_runs,
                ) {
                    Ok((hyd, strict_opt)) => {
                        browser_hydration.push(hyd);
                        if let Some(sr) = strict_opt {
                            browser_strict_receipt.push(sr);
                        }
                    }
                    Err(e) => failures.push(format!("chromium hydration {mode_label}: {e}")),
                },
                Err(e) => failures.push(format!("render ssr html {mode_label}: {e}")),
            }
        }
        for (mode_label, suffix, rdir) in [
            ("base_shared", "base_shared_c0_e0", &base_dir),
            ("base_iso", "base_iso_c0_e0", &base_dir),
            ("cand_shared", "cand_shared_c0_e0", &cand_dir),
            ("cand_iso", "cand_iso_c0_e0", &cand_dir),
        ] {
            let bdir = bundles_dir.join(format!("cancellation_storm_{suffix}"));
            eprintln!("[p45-bench] [chromium-only] cancel storm {mode_label}...");
            match bench_browser_cancellation_storm(
                &chrome_bin,
                "cancellation_storm",
                mode_label,
                &bdir,
                rdir,
                median_runs,
            ) {
                Ok(cs) => browser_cancel_storms.push(cs),
                Err(e) => failures.push(format!("chromium cancel storm {mode_label}: {e}")),
            }
        }
        let dbg = json!({
            "browser_startup": browser_startup,
            "browser_interactions": browser_interactions,
            "browser_hydration": browser_hydration,
            "browser_strict_receipt": browser_strict_receipt,
            "browser_cancel_storms": browser_cancel_storms,
            "failures": failures,
        });
        let p = out_dir.join("phase-4-5-chromium-debug.json");
        fs::write(&p, serde_json::to_string_pretty(&dbg)?)?;
        eprintln!(
            "[p45-bench] [chromium-only] DONE! {} (failures: {})",
            p.display(),
            failures.len()
        );
        return Ok(());
    }

    eprintln!("[p45-bench] Collecting hardware/toolchain/artifact metadata...");
    let os = capture_ps(
        "(Get-CimInstance Win32_OperatingSystem | ForEach-Object { \"$($_.Caption) $($_.Version) (Build $($_.BuildNumber))\" })",
    );
    let cpu = capture_ps(
        "(Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Name)",
    );
    let ram_gib = capture_ps(
        "[math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1)",
    );
    let rustc_v = capture_cmd("rustc", &["--version"]);
    let cargo_v = capture_cmd("cargo", &["--version"]);
    let baseline_artifacts = collect_artifacts(&base_dir)?;
    let candidate_artifacts = collect_artifacts(&cand_dir)?;

    // Noise floor calibration: 30 interleaved A/A compiles of crm-board on cand_runner
    eprintln!("[p45-bench] Calibrating noise floor (30 A/A pairs)...");
    let crm_board_w = StagedWorkload {
        id: "crm-board".to_owned(),
        source: repo_root.join("examples/crm-board/app.wodget"),
        policy: repo_root.join("examples/crm-board/policy.json"),
        contract: None,
        root: None,
        profile: None,
        expect_failure_code: None,
    };
    let crm_board_profile = resolve_workload_target_profile(&crm_board_w, default_target_profile)?;
    let mut aa_a = Vec::with_capacity(30);
    let mut aa_b = Vec::with_capacity(30);
    for it in 0..33 {
        let dir_a = bundles_dir.join("aa_a");
        let dir_b = bundles_dir.join("aa_b");
        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
        let args_a = build_runner_args(
            &crm_board_w,
            &dir_a,
            crm_board_profile,
            true,
            false,
            false,
            false,
            Some(&cand_dir),
        );
        let args_b = build_runner_args(
            &crm_board_w,
            &dir_b,
            crm_board_profile,
            true,
            false,
            false,
            false,
            Some(&cand_dir),
        );
        let ra = run_measured(&cand_runner, &args_a, Some(&repo_root))?;
        let rb = run_measured(&cand_runner, &args_b, Some(&repo_root))?;
        if it >= 3 {
            aa_a.push(ra.wall_ms);
            aa_b.push(rb.wall_ms);
        }
    }
    let noise_floor_pct = pct_delta(
        summarize_times(&aa_b).median_ms,
        summarize_times(&aa_a).median_ms,
    )
    .abs();
    eprintln!("[p45-bench] Calibrated A/A noise floor: {noise_floor_pct:.3}%");

    let env_meta = EnvironmentMeta {
        os,
        cpu,
        ram_gib,
        rustc: rustc_v,
        cargo: cargo_v,
        chromium: chrome_ver,
        baseline_rev: base_rev,
        candidate_rev: cand_rev,
        default_target_profile: default_target_profile.to_owned(),
        production_default_profile: PRODUCTION_DEFAULT_TARGET_PROFILE.to_owned(),
        baseline_artifacts,
        candidate_artifacts,
        noise_floor_pct,
    };

    // Stage all workloads
    eprintln!("[p45-bench] Staging workloads...");
    let wodget_site = stage_wodget_site(&repo_root, &workloads_dir.join("wodget-site"))?;
    let c1_large = generate_c1_large_schema(&workloads_dir.join("c1_large_schema"))?;
    let c2_many = generate_c2_many_endpoints(&workloads_dir.join("c2_many_endpoints"))?;
    let b3_4096 = generate_b3_dense_4096(&workloads_dir.join("b3_dense_4096"))?;
    let b3_65x64 = generate_b3_dense_65x64(&workloads_dir.join("b3_dense_65x64"))?;
    let sw_1a = generate_actor_sweep_sparse(&workloads_dir.join("sweep_sparse_1a"), 1)?;
    let sw_8a = generate_actor_sweep_sparse(&workloads_dir.join("sweep_sparse_8a"), 8)?;
    let sw_32a = generate_actor_sweep_sparse(&workloads_dir.join("sweep_sparse_32a"), 32)?;
    let sw_64a = generate_actor_sweep_sparse(&workloads_dir.join("sweep_sparse_64a"), 64)?;
    let sw_d8a = generate_actor_sweep_dense(&workloads_dir.join("sweep_dense_8a"), 8)?;
    let sw_d32a = generate_actor_sweep_dense(&workloads_dir.join("sweep_dense_32a"), 32)?;
    let sw_mix8 = generate_mixed_doc_core(&workloads_dir.join("mixed_doc_core_8a"), 8)?;
    let sw_mix32 = generate_mixed_doc_core(&workloads_dir.join("mixed_doc_core_32a"), 32)?;
    let browser_3a =
        generate_browser_interactive_app(&workloads_dir.join("browser_interactive_3a"))?;
    let long_list = generate_long_list_app(&workloads_dir.join("long_list_200"))?;
    let cancel_app = generate_cancellation_storm_app(&workloads_dir.join("cancellation_storm"))?;

    let rep_apps: Vec<(StagedWorkload, usize)> = vec![
        (
            StagedWorkload {
                id: "crm".to_owned(),
                source: repo_root.join("examples/crm/app.wodget"),
                policy: repo_root.join("examples/crm/policy.json"),
                contract: None,
                root: None,
                profile: None,
                expect_failure_code: None,
            },
            p95_runs,
        ),
        (crm_board_w.clone(), p95_runs),
        (
            StagedWorkload {
                id: "interactive-map".to_owned(),
                source: repo_root.join("examples/map.wodget"),
                policy: repo_root.join("examples/map-policy.json"),
                contract: None,
                root: None,
                profile: None,
                expect_failure_code: None,
            },
            p95_runs,
        ),
        (
            StagedWorkload {
                id: "plan-review".to_owned(),
                source: repo_root.join("examples/plan-review/app.wodget"),
                policy: repo_root.join("examples/plan-review/policy.json"),
                contract: None,
                root: Some(repo_root.clone()),
                profile: Some("web-uix-1".to_owned()),
                expect_failure_code: None,
            },
            p95_runs,
        ),
        (
            StagedWorkload {
                id: "ui-controls".to_owned(),
                source: repo_root.join("examples/ui-controls/app.wodget"),
                policy: repo_root.join("examples/ui-controls/policy.json"),
                contract: None,
                root: Some(repo_root.clone()),
                profile: Some("web-uix-1".to_owned()),
                expect_failure_code: None,
            },
            p95_runs,
        ),
        (wodget_site.clone(), p95_runs),
    ];

    let mut failures = Vec::new();

    // 1. Representative 6 apps (4-way matched + embed on crm-board)
    let mut compiler_apps = Vec::new();
    for (app, n) in &rep_apps {
        eprintln!("[p45-bench] 4-way compile `{}` (n={n})...", app.id);
        let rep = run_four_way_compile(
            app,
            default_target_profile,
            false,
            false,
            false,
            *n,
            3,
            &base_runner,
            &cand_runner,
            &base_dir,
            &cand_dir,
            &bundles_dir,
            &repo_root,
        )?;
        compiler_apps.push(rep);
    }
    eprintln!("[p45-bench] 4-way compile `crm-board` embed mode (n={p95_runs})...");
    compiler_apps.push(run_four_way_compile(
        &crm_board_w,
        default_target_profile,
        false,
        true,
        false,
        p95_runs,
        3,
        &base_runner,
        &cand_runner,
        &base_dir,
        &cand_dir,
        &bundles_dir,
        &repo_root,
    )?);

    // 2. Production CLI direct comparison (candidate default isolated vs candidate --shared-instance vs d014ef1 CLI)
    let mut compiler_cli_direct = Vec::new();
    for app_id in ["crm-board", "interactive-map", "crm"] {
        let app = rep_apps
            .iter()
            .find(|(a, _)| a.id == app_id)
            .unwrap()
            .0
            .clone();
        let cli_profile = resolve_workload_target_profile(&app, default_target_profile)?;
        eprintln!(
            "[p45-bench] Production CLI direct `{app_id}` (profile={cli_profile}, n={median_runs})..."
        );
        let mut c_def_t = Vec::new();
        let mut c_def_rss = Vec::new();
        let mut c_def_pf = Vec::new();
        let mut c_sh_t = Vec::new();
        let mut c_sh_rss = Vec::new();
        let mut c_sh_pf = Vec::new();
        let mut b_sh_t = Vec::new();
        let mut b_sh_rss = Vec::new();
        let mut b_sh_pf = Vec::new();
        let mut warned = false;
        for it in 0..(median_runs + 3) {
            let d1 = bundles_dir.join(format!("cli_{app_id}_cdef"));
            let d2 = bundles_dir.join(format!("cli_{app_id}_csh"));
            let d3 = bundles_dir.join(format!("cli_{app_id}_bsh"));
            let _ = fs::remove_dir_all(&d1);
            let _ = fs::remove_dir_all(&d2);
            let _ = fs::remove_dir_all(&d3);

            let a1 = build_cli_compile_args(
                &app.source,
                &app.policy,
                &d1,
                &cand_dir,
                cli_profile,
                false,
                app.root.as_deref(),
            );
            let a2 = build_cli_compile_args(
                &app.source,
                &app.policy,
                &d2,
                &cand_dir,
                cli_profile,
                true,
                app.root.as_deref(),
            );
            let a3 = build_cli_compile_args(
                &app.source,
                &app.policy,
                &d3,
                &base_dir,
                cli_profile,
                false,
                app.root.as_deref(),
            );
            let r1 = run_measured(&cand_wodget, &a1, Some(&repo_root))?;
            let r2 = run_measured(&cand_wodget, &a2, Some(&repo_root))?;
            let r3 = run_measured(&base_wodget, &a3, Some(&repo_root))?;
            if r1.exit_code != 0 || r2.exit_code != 0 || r3.exit_code != 0 {
                return Err(format!(
                    "CLI direct failed for {app_id}: r1={} r2={} r3={}\n{}{}{}",
                    r1.exit_code, r2.exit_code, r3.exit_code, r1.stderr, r2.stderr, r3.stderr
                )
                .into());
            }
            if r2.stdout.contains("warning")
                || r2.stderr.contains("warning")
                || r2.stdout.contains("WASM_SHARED_INSTANCE")
            {
                warned = true;
            }
            if it >= 3 {
                c_def_t.push(r1.wall_ms);
                c_def_rss.push(r1.peak_working_set_bytes);
                c_def_pf.push(r1.peak_pagefile_bytes);
                c_sh_t.push(r2.wall_ms);
                c_sh_rss.push(r2.peak_working_set_bytes);
                c_sh_pf.push(r2.peak_pagefile_bytes);
                b_sh_t.push(r3.wall_ms);
                b_sh_rss.push(r3.peak_working_set_bytes);
                b_sh_pf.push(r3.peak_pagefile_bytes);
            }
        }
        let s1 = summarize_times(&c_def_t);
        let s2 = summarize_times(&c_sh_t);
        let s3 = summarize_times(&b_sh_t);
        compiler_cli_direct.push(CliDirectEntry {
            app: app_id.to_owned(),
            target_profile: cli_profile.to_owned(),
            base_target_profile: cli_profile.to_owned(),
            cand_target_profile: cli_profile.to_owned(),
            cand_default_vs_base_shared_median_pct: pct_delta(s1.median_ms, s3.median_ms),
            cand_optout_vs_base_shared_median_pct: pct_delta(s2.median_ms, s3.median_ms),
            cand_default_iso_wall: s1,
            cand_default_iso_mem: summarize_memory(&c_def_rss, &c_def_pf),
            cand_shared_optout_wall: s2,
            cand_shared_optout_mem: summarize_memory(&c_sh_rss, &c_sh_pf),
            cand_shared_emitted_warning: warned,
            base_cli_shared_wall: s3,
            base_cli_shared_mem: summarize_memory(&b_sh_rss, &b_sh_pf),
        });
    }

    // 3. Flow contract comparisons (with & without flow contracts + C1/C2 synthetic schemas)
    let flow_apps = vec![
        StagedWorkload {
            id: "pii-flow".to_owned(),
            source: repo_root.join("examples/pii-flow/app.wodget"),
            policy: repo_root.join("examples/pii-flow/policy.json"),
            contract: Some(repo_root.join("examples/pii-flow/flow.contract.json")),
            root: None,
            profile: None,
            expect_failure_code: None,
        },
        StagedWorkload {
            id: "developer-guide".to_owned(),
            source: repo_root.join("examples/developer-guide/app.wodget"),
            policy: repo_root.join("examples/developer-guide/policy.json"),
            contract: Some(repo_root.join("examples/developer-guide/flow.contract.json")),
            root: None,
            profile: None,
            expect_failure_code: None,
        },
        c1_large,
        c2_many,
    ];
    let mut compiler_flow_contracts = Vec::new();
    for fa in &flow_apps {
        for use_c in [false, true] {
            eprintln!(
                "[p45-bench] 4-way flow compile `{}` (contract={use_c}, n={median_runs})...",
                fa.id
            );
            compiler_flow_contracts.push(run_four_way_compile(
                fa,
                default_target_profile,
                use_c,
                false,
                false,
                median_runs,
                3,
                &base_runner,
                &cand_runner,
                &base_dir,
                &cand_dir,
                &bundles_dir,
                &repo_root,
            )?);
        }
    }

    // 4. Scaling sweeps (1, 8, 32, 64 sparse; 8, 32 dense; 8, 32 mixed doc/core; 4096 boundary; long list; cancel storm)
    let scaling_workloads = vec![
        sw_1a.clone(),
        sw_8a.clone(),
        sw_32a.clone(),
        sw_64a.clone(),
        sw_d8a.clone(),
        sw_d32a.clone(),
        sw_mix8.clone(),
        sw_mix32.clone(),
        b3_4096.clone(),
        long_list.clone(),
        cancel_app.clone(),
    ];
    let mut compiler_scaling = Vec::new();
    for sw in &scaling_workloads {
        eprintln!("[p45-bench] 4-way scaling `{}` (n={median_runs})...", sw.id);
        compiler_scaling.push(run_four_way_compile(
            sw,
            default_target_profile,
            false,
            false,
            false,
            median_runs,
            2,
            &base_runner,
            &cand_runner,
            &base_dir,
            &cand_dir,
            &bundles_dir,
            &repo_root,
        )?);
    }

    // Over-budget 65x64 = 4,160 rejection verification (30 runs)
    eprintln!("[p45-bench] Over-budget relay rejection 65x64 (4,160 edges)...");
    let mut ob_base_ms = Vec::new();
    let mut ob_cand_ms = Vec::new();
    let mut ob_base_code = String::new();
    let mut ob_cand_code = String::new();
    let ob_profile = resolve_workload_target_profile(&b3_65x64, default_target_profile)?;
    for it in 0..(median_runs + 2) {
        let d_b = bundles_dir.join("ob_base");
        let d_c = bundles_dir.join("ob_cand");
        let _ = fs::remove_dir_all(&d_b);
        let _ = fs::remove_dir_all(&d_c);
        let ab = build_runner_args(
            &b3_65x64,
            &d_b,
            ob_profile,
            true,
            false,
            false,
            false,
            Some(&base_dir),
        );
        let ac = build_runner_args(
            &b3_65x64,
            &d_c,
            ob_profile,
            true,
            false,
            false,
            false,
            Some(&cand_dir),
        );
        let rb = run_measured(&base_runner, &ab, Some(&repo_root))?;
        let rc = run_measured(&cand_runner, &ac, Some(&repo_root))?;
        if it >= 2 {
            ob_base_ms.push(rb.wall_ms);
            ob_cand_ms.push(rc.wall_ms);
            ob_base_code = format!(
                "rc={} {}",
                rb.exit_code,
                rb.stderr.lines().next().unwrap_or("")
            );
            ob_cand_code = format!(
                "rc={} {}",
                rc.exit_code,
                rc.stderr.lines().next().unwrap_or("")
            );
        }
    }
    let compiler_over_budget = json!({
        "workload": b3_65x64.id,
        "target_profile": ob_profile,
        "base_iso": summarize_times(&ob_base_ms),
        "cand_iso": summarize_times(&ob_cand_ms),
        "base_result": ob_base_code,
        "cand_result": ob_cand_code,
    });

    // 5. Compile SSR-enabled interactive 3-actor app in all 4 modes for SSR, Strict SSR, and Chromium benchmarks
    eprintln!("[p45-bench] Compiling SSR-enabled browser_interactive_3a in all 4 modes...");
    let browser_3a_profile = resolve_workload_target_profile(&browser_3a, default_target_profile)?;
    let _b3a_rep = run_four_way_compile(
        &browser_3a,
        default_target_profile,
        false,
        false,
        true,
        median_runs,
        2,
        &base_runner,
        &cand_runner,
        &base_dir,
        &cand_dir,
        &bundles_dir,
        &repo_root,
    )?;
    compiler_scaling.push(_b3a_rep);

    let b3a_bs = bundles_dir.join("browser_interactive_3a_base_shared_c0_e0");
    let b3a_bi = bundles_dir.join("browser_interactive_3a_base_iso_c0_e0");
    let b3a_cs = bundles_dir.join("browser_interactive_3a_cand_shared_c0_e0");
    let b3a_ci = bundles_dir.join("browser_interactive_3a_cand_iso_c0_e0");

    // 6. SSR streaming & prerender comparisons (100 samples/side for p95)
    let mut ssr_comparisons = Vec::new();
    for (mode_name, flag) in [("stream", None), ("prerender", Some("--prerender"))] {
        eprintln!("[p45-bench] SSR {mode_name} 4-way (n={p95_runs})...");
        let run_ssr = |runner: &Path, bdir: &Path| -> Result<Value, String> {
            let mut a = vec![
                "ssr-bench".to_owned(),
                bdir.to_string_lossy().into_owned(),
                p95_runs.to_string(),
                "5".to_owned(),
            ];
            if let Some(f) = flag {
                a.push(f.to_owned());
            }
            let r = run_measured(runner, &a, Some(&repo_root))?;
            if r.exit_code != 0 {
                return Err(format!("ssr-bench failed: {}", r.stderr));
            }
            serde_json::from_str(r.stdout.trim()).map_err(|e| format!("parse ssr json: {e}"))
        };
        let v_bs = run_ssr(&base_runner, &b3a_bs)?;
        let (v_bi_opt, bi_unavail) = match run_ssr(&base_runner, &b3a_bi) {
            Ok(v) => (Some(v), None),
            Err(reason) => (None, Some(reason)),
        };
        let v_cs = run_ssr(&cand_runner, &b3a_cs)?;
        let v_ci = run_ssr(&cand_runner, &b3a_ci)?;
        let s_bs = summarize_times(&parse_samples_ms(&v_bs, "samples_ms"));
        let s_bi = v_bi_opt
            .as_ref()
            .map(|v| summarize_times(&parse_samples_ms(v, "samples_ms")))
            .unwrap_or_else(|| summarize_times(&[]));
        let s_cs = summarize_times(&parse_samples_ms(&v_cs, "samples_ms"));
        let s_ci = summarize_times(&parse_samples_ms(&v_ci, "samples_ms"));
        ssr_comparisons.push(SsrComparisonEntry {
            workload_id: "browser_interactive_3a".to_owned(),
            target_profile: browser_3a_profile.to_owned(),
            mode: mode_name.to_owned(),
            cand_iso_vs_base_iso_median_pct: if bi_unavail.is_none() {
                pct_delta(s_ci.median_ms, s_bi.median_ms)
            } else {
                0.0
            },
            cand_iso_vs_base_shared_median_pct: pct_delta(s_ci.median_ms, s_bs.median_ms),
            cand_shared_vs_base_shared_median_pct: pct_delta(s_cs.median_ms, s_bs.median_ms),
            cand_iso_vs_base_iso_p95_pct: if bi_unavail.is_none() {
                pct_delta(s_ci.p95_ms, s_bi.p95_ms)
            } else {
                0.0
            },
            base_iso_html_bytes: v_bi_opt
                .as_ref()
                .and_then(|v| v["html_bytes"].as_u64())
                .unwrap_or(0) as usize,
            cand_iso_html_bytes: v_ci["html_bytes"].as_u64().unwrap_or(0) as usize,
            base_shared: s_bs,
            base_iso: s_bi,
            base_iso_unavailable_reason: bi_unavail,
            cand_shared: s_cs,
            cand_iso: s_ci,
            mode_notes: BTreeMap::new(),
        });
    }

    // 7. SSR fan-out sweep (1, 8, 32, 64 readers x 4 KiB and 256 KiB payloads)
    let mut ssr_fanout = Vec::new();
    for (readers, payload_bytes, n) in [
        (1usize, 4096usize, p95_runs),
        (8, 4096, p95_runs),
        (32, 4096, median_runs),
        (64, 4096, median_runs),
        (1, 262_144, median_runs),
        (8, 262_144, median_runs),
        (32, 262_144, median_runs),
        (64, 262_144, median_runs),
    ] {
        eprintln!("[p45-bench] SSR fan-out readers={readers} payload={payload_bytes}B (n={n})...");
        let run_fo = |runner: &Path, iso: bool| -> Result<Value, String> {
            let mut a = vec![
                "ssr-fanout".to_owned(),
                readers.to_string(),
                payload_bytes.to_string(),
                n.to_string(),
                "3".to_owned(),
                format!("--target-profile={default_target_profile}"),
            ];
            if iso {
                a.push("--per-actor-isolation".to_owned());
            } else {
                a.push("--shared-instance".to_owned());
            }
            let r = run_measured(runner, &a, Some(&repo_root))?;
            if r.exit_code != 0 {
                return Err(format!("ssr-fanout failed: {}", r.stderr));
            }
            serde_json::from_str(r.stdout.trim()).map_err(|e| format!("parse fanout: {e}"))
        };
        let mut notes = BTreeMap::new();
        let unwrap_or_note = |res: Result<Value, String>,
                              key: &str,
                              notes: &mut BTreeMap<String, String>|
         -> Option<Value> {
            match res {
                Ok(v) => Some(v),
                Err(e) => {
                    notes.insert(key.to_owned(), e);
                    None
                }
            }
        };
        let v_bs = unwrap_or_note(run_fo(&base_runner, false), "base_shared", &mut notes);
        let v_bi = unwrap_or_note(run_fo(&base_runner, true), "base_iso", &mut notes);
        let v_cs = unwrap_or_note(run_fo(&cand_runner, false), "cand_shared", &mut notes);
        let v_ci = unwrap_or_note(run_fo(&cand_runner, true), "cand_iso", &mut notes);
        let stat_of = |opt: &Option<Value>| {
            opt.as_ref()
                .map(|v| summarize_times(&parse_samples_ms(v, "samples_ms")))
                .unwrap_or_else(|| summarize_times(&[]))
        };
        let s_bs = stat_of(&v_bs);
        let s_bi = stat_of(&v_bi);
        let s_cs = stat_of(&v_cs);
        let s_ci = stat_of(&v_ci);
        ssr_fanout.push(SsrComparisonEntry {
            workload_id: format!("fanout_r{readers}_b{payload_bytes}"),
            target_profile: default_target_profile.to_owned(),
            mode: "stream".to_owned(),
            cand_iso_vs_base_iso_median_pct: if v_ci.is_some() && v_bi.is_some() {
                pct_delta(s_ci.median_ms, s_bi.median_ms)
            } else {
                0.0
            },
            cand_iso_vs_base_shared_median_pct: if v_ci.is_some() && v_bs.is_some() {
                pct_delta(s_ci.median_ms, s_bs.median_ms)
            } else {
                0.0
            },
            cand_shared_vs_base_shared_median_pct: if v_cs.is_some() && v_bs.is_some() {
                pct_delta(s_cs.median_ms, s_bs.median_ms)
            } else {
                0.0
            },
            cand_iso_vs_base_iso_p95_pct: if v_ci.is_some() && v_bi.is_some() {
                pct_delta(s_ci.p95_ms, s_bi.p95_ms)
            } else {
                0.0
            },
            base_iso_html_bytes: v_bi
                .as_ref()
                .and_then(|v| v["html_bytes"].as_u64())
                .unwrap_or(0) as usize,
            cand_iso_html_bytes: v_ci
                .as_ref()
                .and_then(|v| v["html_bytes"].as_u64())
                .unwrap_or(0) as usize,
            base_shared: s_bs,
            base_iso: s_bi,
            base_iso_unavailable_reason: notes.get("base_iso").cloned(),
            cand_shared: s_cs,
            cand_iso: s_ci,
            mode_notes: notes,
        });
    }

    // 8. Strict SSR observer overhead (enabled vs omitted on candidate in isolated & shared modes)
    let mut strict_ssr = Vec::new();
    for (mode_label, bdir) in [("isolated", &b3a_ci), ("shared", &b3a_cs)] {
        eprintln!("[p45-bench] Strict async SSR observer overhead ({mode_label}, n={p95_runs})...");
        let r = run_measured(
            &cand_runner,
            &[
                "strict-ssr-bench".to_owned(),
                bdir.to_string_lossy().into_owned(),
                p95_runs.to_string(),
                "5".to_owned(),
            ],
            Some(&repo_root),
        )?;
        if r.exit_code != 0 {
            return Err(format!("strict-ssr-bench failed: {}", r.stderr).into());
        }
        let v: Value = serde_json::from_str(r.stdout.trim())?;
        let om = summarize_times(&parse_samples_ms(&v, "omitted_samples_ms"));
        let en = summarize_times(&parse_samples_ms(&v, "enabled_samples_ms"));
        strict_ssr.push(StrictSsrEntry {
            mode: mode_label.to_owned(),
            median_delta_pct: pct_delta(en.median_ms, om.median_ms),
            p95_delta_pct: pct_delta(en.p95_ms, om.p95_ms),
            omitted: om,
            enabled: en,
            peak_retained_replay_bytes: v["peak_retained_replay_bytes"].as_u64().unwrap_or(0)
                as usize,
            observed_batches: v["observed_batches"].as_u64().unwrap_or(0) as usize,
            observed_entries: v["observed_entries"].as_u64().unwrap_or(0) as usize,
        });
    }

    // 9. Publication benchmarks (clean, unchanged, incremental, concurrent-reader)
    eprintln!(
        "[p45-bench] Publication benchmarks (clean/unchanged/incremental/concurrent-reader, n={median_runs})..."
    );
    let pub_dir = bundles_dir.join("publish_bench_target");
    let pub_r = run_measured(
        &cand_runner,
        &[
            "publish-bench".to_owned(),
            format!("--target-profile={crm_board_profile}"),
            crm_board_w.source.to_string_lossy().into_owned(),
            crm_board_w.policy.to_string_lossy().into_owned(),
            cand_dir.to_string_lossy().into_owned(),
            pub_dir.to_string_lossy().into_owned(),
            median_runs.to_string(),
        ],
        Some(&repo_root),
    )?;
    if pub_r.exit_code != 0 {
        return Err(format!("publish-bench failed: {}", pub_r.stderr).into());
    }
    let pub_arr: Vec<Value> = serde_json::from_str(pub_r.stdout.trim())?;
    let mut publication = Vec::new();
    for item in pub_arr {
        let mode_label = item["mode"].as_str().unwrap_or("").to_owned();
        let reported_profile = item
            .get("target_profile")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                format!("publish-bench ({mode_label}) output missing required `target_profile`")
            })?;
        let canonical_pub_profile = canonical_target_profile(reported_profile)?;
        if canonical_pub_profile != crm_board_profile {
            return Err(format!(
                "publish-bench ({mode_label}) target_profile mismatch: requested `{crm_board_profile}`, runner reported `{canonical_pub_profile}`"
            )
            .into());
        }
        publication.push(PublishSummaryEntry {
            mode: mode_label,
            target_profile: canonical_pub_profile.to_owned(),
            iters: item["iters"].as_u64().unwrap_or(0) as usize,
            attach_validate: summarize_times(&parse_samples_ms(
                &item,
                "attach_validate_samples_ms",
            )),
            write: summarize_times(&parse_samples_ms(&item, "write_samples_ms")),
            total: summarize_times(&parse_samples_ms(&item, "total_samples_ms")),
            bytes_written_per_publish: item["bytes_written_per_publish"].as_u64().unwrap_or(0),
            retained_generations_count: item["retained_generations_count"].as_u64().unwrap_or(0)
                as usize,
            retained_generations_bytes: item["retained_generations_bytes"].as_u64().unwrap_or(0),
            reader_reads_ok: item["reader_reads_ok"].as_u64().unwrap_or(0) as usize,
            reader_mixed_generations: item["reader_mixed_generations"].as_u64().unwrap_or(0)
                as usize,
            cleanup_warnings: item["cleanup_warnings"].as_u64().unwrap_or(0) as usize,
        });
    }

    // 10. Runtime benchmarks (100k sustained updates, single-field vs unrelated state, burst-tx) + sorted read grants
    let mut runtime_benchmarks = Vec::new();
    for scen in ["sustained-100k", "single-field-unrelated", "burst-tx"] {
        eprintln!(
            "[p45-bench] Runtime benchmark `{scen}` (profile={default_target_profile}, base vs cand)..."
        );
        let rt_args = build_runtime_bench_args(scen, default_target_profile);
        let rb = run_measured(&base_runner, &rt_args, Some(&repo_root))?;
        let rc = run_measured(&cand_runner, &rt_args, Some(&repo_root))?;
        if rb.exit_code != 0 || rc.exit_code != 0 {
            return Err(
                format!("runtime-bench {scen} failed: {} | {}", rb.stderr, rc.stderr).into(),
            );
        }
        let (vb, base_prof) = parse_and_verify_runner_profile(
            &rb.stdout,
            default_target_profile,
            &format!("runtime-bench {scen} (base)"),
        )?;
        let (vc, cand_prof) = parse_and_verify_runner_profile(
            &rc.stdout,
            default_target_profile,
            &format!("runtime-bench {scen} (cand)"),
        )?;
        let bt = vb["total_ms"].as_f64().unwrap_or(0.0);
        let ct = vc["total_ms"].as_f64().unwrap_or(0.0);
        runtime_benchmarks.push(RuntimeScenarioComparison {
            scenario: scen.to_owned(),
            target_profile: cand_prof.clone(),
            base_target_profile: base_prof,
            cand_target_profile: cand_prof,
            base_total_ms: round3(bt),
            cand_total_ms: round3(ct),
            delta_total_pct: pct_delta(ct, bt),
            base_event_us: summarize_times(&parse_samples_ms(&vb, "samples_us")),
            cand_event_us: summarize_times(&parse_samples_ms(&vc, "samples_us")),
            base_extra: vb["extra"].clone(),
            cand_extra: vc["extra"].clone(),
        });
    }
    let srg_args = build_runtime_bench_args("sorted-read-grants", default_target_profile);
    let srg_r = run_measured(&cand_runner, &srg_args, Some(&repo_root))?;
    if srg_r.exit_code != 0 {
        return Err(format!("runtime-bench sorted-read-grants failed: {}", srg_r.stderr).into());
    }
    let (sorted_read_grants, _) = parse_and_verify_runner_profile(
        &srg_r.stdout,
        default_target_profile,
        "runtime-bench sorted-read-grants (cand)",
    )?;

    // 11. Real Headless Chromium CDP Benchmarks
    let mut browser_startup = Vec::new();
    let mut browser_interactions = Vec::new();
    let mut browser_hydration = Vec::new();
    let mut browser_strict_receipt = Vec::new();
    let mut browser_cancel_storms = Vec::new();

    // 11a. Interactive 3-actor app: cold/warm startup + 1,000-event interaction (all 4 modes!)
    for (mode_label, bdir, rdir) in [
        ("base_shared", &b3a_bs, &base_dir),
        ("base_iso", &b3a_bi, &base_dir),
        ("cand_shared", &b3a_cs, &cand_dir),
        ("cand_iso", &b3a_ci, &cand_dir),
    ] {
        eprintln!(
            "[p45-bench] Chromium startup + {interact_events}-event interaction: browser_interactive_3a ({mode_label})..."
        );
        match bench_browser_startup_and_interaction(
            &chrome_bin,
            "browser_interactive_3a",
            mode_label,
            bdir,
            rdir,
            3,
            p95_runs,
            p95_runs,
            interact_events,
            true,
        ) {
            Ok((st, inter)) => {
                browser_startup.push(st);
                if let Some(ir) = inter {
                    browser_interactions.push(ir);
                }
            }
            Err(e) => failures.push(format!("chromium startup/interact {mode_label}: {e}")),
        }
    }

    // 11b. Actor-count browser startup & WASM memory sweep (1, 8, 32, 64 actors + long_list_200)
    // Finding 6: NO cold or warm sample caps — full `p95_runs` (100) per side for BOTH cold and warm!
    for (wid, actors) in [
        ("sweep_sparse_1a", 1usize),
        ("sweep_sparse_8a", 8),
        ("sweep_sparse_32a", 32),
        ("sweep_sparse_64a", 64),
        ("long_list_200", 1),
    ] {
        for (mode_label, suffix, rdir) in [
            ("base_shared", "base_shared_c0_e0", &base_dir),
            ("base_iso", "base_iso_c0_e0", &base_dir),
            ("cand_shared", "cand_shared_c0_e0", &cand_dir),
            ("cand_iso", "cand_iso_c0_e0", &cand_dir),
        ] {
            let bdir = bundles_dir.join(format!("{wid}_{suffix}"));
            eprintln!(
                "[p45-bench] Chromium startup sweep: {wid} ({mode_label}, actors={actors}, n={p95_runs})..."
            );
            match bench_browser_startup_and_interaction(
                &chrome_bin,
                wid,
                mode_label,
                &bdir,
                rdir,
                actors,
                p95_runs,
                p95_runs,
                0,
                false,
            ) {
                Ok((st, _)) => browser_startup.push(st),
                Err(e) => failures.push(format!("chromium sweep {wid} {mode_label}: {e}")),
            }
        }
    }

    // 11c. Real Chromium SSR hydration, hydration recovery & strict confirmation (all 4 modes + strict on cand)
    for (mode_label, bdir, rdir, do_strict) in [
        ("base_shared", &b3a_bs, &base_dir, false),
        ("base_iso", &b3a_bi, &base_dir, false),
        ("cand_shared", &b3a_cs, &cand_dir, true),
        ("cand_iso", &b3a_ci, &cand_dir, true),
    ] {
        eprintln!(
            "[p45-bench] Chromium SSR hydration + recovery (strict={do_strict}, n={p95_runs}): {mode_label}..."
        );
        match render_ssr_html_and_observer_rows(bdir) {
            Ok((ssr_html, expected_rows)) => {
                match bench_browser_ssr_and_strict(
                    &chrome_bin,
                    "browser_interactive_3a",
                    mode_label,
                    bdir,
                    rdir,
                    &ssr_html,
                    &expected_rows,
                    do_strict,
                    p95_runs,
                ) {
                    Ok((hyd, strict_opt)) => {
                        browser_hydration.push(hyd);
                        if let Some(sr) = strict_opt {
                            browser_strict_receipt.push(sr);
                        }
                    }
                    Err(e) => failures.push(format!("chromium hydration {mode_label}: {e}")),
                }
            }
            Err(e) => failures.push(format!("render ssr html {mode_label}: {e}")),
        }
    }

    // 11d. Real Chromium cancellation storm (all 4 modes)
    for (mode_label, suffix, rdir) in [
        ("base_shared", "base_shared_c0_e0", &base_dir),
        ("base_iso", "base_iso_c0_e0", &base_dir),
        ("cand_shared", "cand_shared_c0_e0", &cand_dir),
        ("cand_iso", "cand_iso_c0_e0", &cand_dir),
    ] {
        let bdir = bundles_dir.join(format!("cancellation_storm_{suffix}"));
        eprintln!("[p45-bench] Chromium cancellation storm: {mode_label}...");
        match bench_browser_cancellation_storm(
            &chrome_bin,
            "cancellation_storm",
            mode_label,
            &bdir,
            rdir,
            median_runs,
        ) {
            Ok(cs) => browser_cancel_storms.push(cs),
            Err(e) => failures.push(format!("chromium cancel storm {mode_label}: {e}")),
        }
    }

    // 11e. Separate diagnostic startup breakdown (loopback HTTP vs in-memory resources, never mixed into primary timing!)
    let mut startup_diagnostics = Vec::new();
    for (wid, mode_label, suffix, rdir) in [
        (
            "browser_interactive_3a",
            "cand_iso",
            "cand_iso_c0_e0",
            &cand_dir,
        ),
        ("sweep_sparse_64a", "base_iso", "base_iso_c0_e0", &base_dir),
        ("sweep_sparse_64a", "cand_iso", "cand_iso_c0_e0", &cand_dir),
    ] {
        let bdir = bundles_dir.join(format!("{wid}_{suffix}"));
        for in_mem in [false, true] {
            eprintln!(
                "[p45-bench] Startup diagnostic breakdown {wid} {mode_label} (in_memory={in_mem})..."
            );
            match bench_startup_diagnostic_breakdown(
                &chrome_bin,
                wid,
                mode_label,
                &bdir,
                rdir,
                in_mem,
                median_runs.min(15),
            ) {
                Ok(d) => startup_diagnostics.push(d),
                Err(e) => failures.push(format!("diag {wid} {mode_label} mem={in_mem}: {e}")),
            }
        }
    }

    // 11f. List scaling (20 / 200 / 1,000 rows × all 4 modes: cold/warm mount + all-row tick + unrelated-field tick; NO sample caps!)
    let mut list_scaling = Vec::new();
    for rows in [20usize, 200, 1000] {
        let lw_dir = workloads_dir.join(format!("list_scale_{rows}"));
        match generate_list_scaling_app(&lw_dir, rows) {
            Ok(lw) => {
                let lw_profile = resolve_workload_target_profile(&lw, default_target_profile)?;
                for (mode_label, runner, rdir, iso) in [
                    ("base_shared", &base_runner, &base_dir, false),
                    ("base_iso", &base_runner, &base_dir, true),
                    ("cand_shared", &cand_runner, &cand_dir, false),
                    ("cand_iso", &cand_runner, &cand_dir, true),
                ] {
                    let bdir = bundles_dir.join(format!("list_scale_{rows}_{mode_label}"));
                    let _ = fs::remove_dir_all(&bdir);
                    let cargs = build_runner_args(
                        &lw,
                        &bdir,
                        lw_profile,
                        iso,
                        false,
                        false,
                        false,
                        Some(rdir),
                    );
                    match run_measured(runner, &cargs, Some(&repo_root)) {
                        Ok(r) if r.exit_code == 0 => {
                            eprintln!(
                                "[p45-bench] List scaling rows={rows} ({mode_label}, n={median_runs})..."
                            );
                            match bench_list_scaling(
                                &chrome_bin,
                                rows,
                                mode_label,
                                &bdir,
                                rdir,
                                median_runs,
                                median_runs,
                            ) {
                                Ok(rep) => list_scaling.push(rep),
                                Err(e) => {
                                    failures.push(format!("list_scaling {rows} {mode_label}: {e}"))
                                }
                            }
                        }
                        Ok(r) => failures.push(format!(
                            "list_scaling compile {rows} {mode_label} failed rc={}: {}",
                            r.exit_code, r.stderr
                        )),
                        Err(e) => failures
                            .push(format!("list_scaling compile {rows} {mode_label} err: {e}")),
                    }
                }
            }
            Err(e) => failures.push(format!("generate_list_scaling_app {rows}: {e}")),
        }
    }

    // 11g. Production server (`wodget::server`, Finding 8) asset-heavy concurrent navigation + rebuilds
    eprintln!("[p45-bench] Production server asset-heavy concurrent benchmark (Finding 8)...");
    let reqs_per_worker = p95_runs.div_ceil(4).max(25);
    let production_server =
        match bench_production_server_asset_heavy(&repo_root, &out_dir, reqs_per_worker) {
            Ok(rep) => Some(rep),
            Err(e) => {
                failures.push(format!("production_server_asset_heavy: {e}"));
                None
            }
        };

    let full_report = FullCampaignReport {
        schema_version: report::CAMPAIGN_REPORT_SCHEMA_VERSION,
        environment: env_meta,
        compiler_apps,
        compiler_cli_direct,
        compiler_flow_contracts,
        compiler_scaling,
        compiler_over_budget,
        ssr_comparisons,
        ssr_fanout,
        strict_ssr,
        publication,
        runtime_benchmarks,
        sorted_read_grants,
        browser_startup,
        browser_interactions,
        browser_hydration,
        browser_strict_receipt,
        browser_cancel_storms,
        startup_diagnostics,
        list_scaling,
        production_server,
        failures_and_exclusions: failures,
    };

    let json_path = out_dir.join("phase-4-5-raw-samples.json");
    let json_bytes = serde_json::to_string_pretty(&full_report)?;
    fs::write(&json_path, &json_bytes)?;
    let json_sha = sha256_file(&json_path)?;

    // Generate automated breach & sample-minimum audit directly from the persisted raw JSON!
    let parsed_root: Value = serde_json::from_str(&json_bytes)?;
    let breach_rep = report::evaluate_campaign_json(&parsed_root);
    let breach_path = out_dir.join("breach-summary.json");
    fs::write(&breach_path, serde_json::to_string_pretty(&breach_rep)?)?;
    let tables_path = out_dir.join("generated-tables.md");
    fs::write(&tables_path, report::render_breach_markdown(&breach_rep))?;

    let mut checksums = BTreeMap::new();
    checksums.insert("phase-4-5-raw-samples.json".to_owned(), json_sha.clone());
    checksums.insert("breach-summary.json".to_owned(), sha256_file(&breach_path)?);
    fs::write(
        out_dir.join("checksums.json"),
        serde_json::to_string_pretty(&checksums)?,
    )?;

    let code = breach_rep.exit_code();
    eprintln!(
        "[p45-bench] DONE! Raw samples: {} (sha256: {}, failures: {}, breaches: {}, pending: {}, exit_code: {})",
        json_path.display(),
        json_sha,
        full_report.failures_and_exclusions.len(),
        breach_rep.breaches,
        breach_rep.pending,
        code
    );
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_workload(profile: Option<&str>) -> StagedWorkload {
        StagedWorkload {
            id: "crm-board".to_owned(),
            source: PathBuf::from("examples/crm-board/app.wodget"),
            policy: PathBuf::from("examples/crm-board/policy.json"),
            contract: None,
            root: None,
            profile: profile.map(str::to_owned),
            expect_failure_code: None,
        }
    }

    #[test]
    fn resolves_explicit_and_default_target_profiles() {
        assert_eq!(canonical_target_profile("web-legacy"), Ok("web-legacy"));
        assert_eq!(canonical_target_profile("legacy"), Ok("web-legacy"));
        assert_eq!(canonical_target_profile("web-uix-1"), Ok("web-uix-1"));
        assert_eq!(canonical_target_profile("uix1"), Ok("web-uix-1"));
        assert!(canonical_target_profile("unknown").is_err());

        let implicit = sample_workload(None);
        assert_eq!(
            resolve_workload_target_profile(&implicit, MATCHED_BASELINE_TARGET_PROFILE),
            Ok("web-legacy")
        );
        assert_eq!(
            resolve_workload_target_profile(&implicit, PRODUCTION_DEFAULT_TARGET_PROFILE),
            Ok("web-uix-1")
        );

        let explicit_uix = sample_workload(Some("web-uix-1"));
        assert_eq!(
            resolve_workload_target_profile(&explicit_uix, MATCHED_BASELINE_TARGET_PROFILE),
            Ok("web-uix-1")
        );
    }

    #[test]
    fn build_runner_and_cli_args_always_pass_explicit_target_profile() {
        let w = sample_workload(None);
        let out = PathBuf::from("out/bundle");
        let rt = PathBuf::from("rt/dir");

        let runner_legacy = build_runner_args(
            &w,
            &out,
            MATCHED_BASELINE_TARGET_PROFILE,
            true,
            false,
            false,
            false,
            Some(&rt),
        );
        assert!(
            runner_legacy
                .iter()
                .any(|a| a == "--target-profile=web-legacy"),
            "runner args must explicitly pass --target-profile=web-legacy: {runner_legacy:?}"
        );

        let runner_uix = build_runner_args(
            &w,
            &out,
            PRODUCTION_DEFAULT_TARGET_PROFILE,
            true,
            false,
            false,
            false,
            Some(&rt),
        );
        assert!(
            runner_uix.iter().any(|a| a == "--target-profile=web-uix-1"),
            "runner args must explicitly pass --target-profile=web-uix-1: {runner_uix:?}"
        );

        let cli_base = build_cli_compile_args(
            &w.source,
            &w.policy,
            &out,
            &rt,
            MATCHED_BASELINE_TARGET_PROFILE,
            false,
            None,
        );
        let cli_cand_iso = build_cli_compile_args(
            &w.source,
            &w.policy,
            &out,
            &rt,
            MATCHED_BASELINE_TARGET_PROFILE,
            false,
            None,
        );
        let cli_cand_shared = build_cli_compile_args(
            &w.source,
            &w.policy,
            &out,
            &rt,
            MATCHED_BASELINE_TARGET_PROFILE,
            true,
            None,
        );
        for args in [&cli_base, &cli_cand_iso, &cli_cand_shared] {
            let prof_idx = args
                .iter()
                .position(|a| a == "--target-profile=web-legacy")
                .expect("explicit --target-profile=web-legacy required for matched CLI compare");
            let cmd_idx = args
                .iter()
                .position(|a| a == "compile-wasm")
                .expect("compile-wasm subcommand required");
            assert!(
                prof_idx < cmd_idx,
                "target profile flag must precede compile-wasm: {args:?}"
            );
        }

        let cli_prod = build_cli_compile_args(
            &w.source,
            &w.policy,
            &out,
            &rt,
            PRODUCTION_DEFAULT_TARGET_PROFILE,
            false,
            None,
        );
        assert!(
            cli_prod.iter().any(|a| a == "--target-profile=web-uix-1"),
            "production-default CLI compare must explicitly pass --target-profile=web-uix-1: {cli_prod:?}"
        );
    }

    #[test]
    fn runner_profile_verification_rejects_missing_or_mismatched_and_records_reported_profile() {
        // Missing `target_profile` in exit_code==0 runner JSON MUST fail (never silently pass).
        let missing = parse_and_verify_runner_profile(
            r#"{"load_parse_ms":1.0,"total_ms":5.0}"#,
            "web-uix-1",
            "crm (cand_iso)",
        )
        .expect_err("missing target_profile must be rejected");
        assert!(missing.contains("missing required `target_profile`"));

        // Mismatched `target_profile` MUST fail.
        let mismatch = parse_and_verify_runner_profile(
            r#"{"target_profile":"web-legacy","total_ms":5.0}"#,
            "web-uix-1",
            "crm (cand_iso)",
        )
        .expect_err("mismatched target_profile must be rejected");
        assert!(mismatch.contains("target_profile mismatch"));

        // Valid runner JSON returns the runner-reported canonical profile.
        let (val, reported) = parse_and_verify_runner_profile(
            r#"{"target_profile":"uix1","total_ms":5.0}"#,
            "web-uix-1",
            "crm (cand_iso)",
        )
        .expect("matching profile alias must succeed");
        assert_eq!(reported, "web-uix-1");
        assert_eq!(val["total_ms"].as_f64(), Some(5.0));

        // Summary recording uses runner-reported profile and refuses None on exit_code==0.
        assert_eq!(
            summary_target_profile(Some("web-uix-1"), 0, "web-legacy", "crm (cand_iso)"),
            Ok("web-uix-1".to_owned()),
            "summary must preserve runner-reported profile instead of blindly copying requested"
        );
        let no_rep = summary_target_profile(None, 0, "web-uix-1", "crm (cand_iso)")
            .expect_err("exit_code==0 without reported profile must fail");
        assert!(no_rep.contains("without reporting `target_profile`"));
        assert_eq!(
            summary_target_profile(None, 1, "web-legacy", "over_budget (cand_iso)"),
            Ok("web-legacy".to_owned())
        );
    }

    #[test]
    fn runtime_bench_args_propagate_explicit_target_profile() {
        let legacy = build_runtime_bench_args("sustained-100k", MATCHED_BASELINE_TARGET_PROFILE);
        assert_eq!(
            legacy,
            vec![
                "runtime-bench",
                "sustained-100k",
                "--target-profile=web-legacy"
            ]
        );
        let uix = build_runtime_bench_args("burst-tx", PRODUCTION_DEFAULT_TARGET_PROFILE);
        assert_eq!(
            uix,
            vec!["runtime-bench", "burst-tx", "--target-profile=web-uix-1"]
        );
    }
}
