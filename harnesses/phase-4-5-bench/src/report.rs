use crate::stats::summarize_times;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const MIN_MEDIAN_SAMPLES: usize = 30;
pub const MIN_P95_SAMPLES: usize = 100;
pub const MIN_P99_EVENTS: usize = 1000;

pub const REQUIRED_COMPILER_APPS: &[(&str, bool)] = &[
    ("crm", false),
    ("crm-board", false),
    ("interactive-map", false),
    ("plan-review", false),
    ("ui-controls", false),
    ("wodget-site", false),
    ("crm-board", true),
];

pub const REQUIRED_COMPILER_SCALING: &[&str] = &[
    "sweep_sparse_1a",
    "sweep_sparse_8a",
    "sweep_sparse_32a",
    "sweep_sparse_64a",
    "sweep_dense_8a",
    "sweep_dense_32a",
    "mixed_doc_core_8a",
    "mixed_doc_core_32a",
    "synthetic_b3_dense_4096_boundary",
    "long_list_200",
    "cancellation_storm",
    "browser_interactive_3a",
];

pub const REQUIRED_BROWSER_STARTUP: &[&str] = &[
    "browser_interactive_3a",
    "sweep_sparse_1a",
    "sweep_sparse_8a",
    "sweep_sparse_32a",
    "sweep_sparse_64a",
    "long_list_200",
];

pub const REQUIRED_FOUR_MODES: &[&str] = &["base_shared", "base_iso", "cand_shared", "cand_iso"];
pub const REQUIRED_STRICT_MODES: &[&str] = &["cand_shared", "cand_iso"];
pub const REQUIRED_SSR_MODES: &[&str] = &["stream", "prerender"];
pub const REQUIRED_PUB_MODES: &[&str] = &["clean", "unchanged", "incremental", "concurrent-reader"];
pub const REQUIRED_LIST_ROWS: &[usize] = &[20, 200, 1000];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GateStatus {
    Pass,
    Breach,
    Pending,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateCheck {
    pub area: String,
    pub workload: String,
    pub comparison: String,
    pub mode: String,
    pub metric: String,
    pub baseline: f64,
    pub candidate: f64,
    pub delta_pct: f64,
    pub limit_desc: String,
    pub base_samples: usize,
    pub cand_samples: usize,
    pub required_samples: usize,
    pub status: GateStatus,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BreachReport {
    pub total_checks: usize,
    pub passed: usize,
    pub breaches: usize,
    pub pending: usize,
    pub failure_count: usize,
    pub checks: Vec<GateCheck>,
}

impl BreachReport {
    /// Distinct automation exit codes (Finding 8):
    /// - `0`: complete evidence, 0 failures, 0 pending, 0 breaches
    /// - `2`: complete evidence, 0 failures, 0 pending, >= 1 threshold/invariant breach
    /// - `3`: incomplete/pending evidence OR non-empty campaign failures
    pub fn exit_code(&self) -> i32 {
        if self.pending > 0 || self.failure_count > 0 {
            3
        } else if self.breaches > 0 {
            2
        } else {
            0
        }
    }
}

fn pct(cand: f64, base: f64) -> f64 {
    if base.abs() < 1e-9 {
        if cand.abs() < 1e-9 { 0.0 } else { 100.0 }
    } else {
        (((cand - base) / base) * 100.0 * 1000.0).round() / 1000.0
    }
}

#[derive(Debug, Clone)]
enum RecomputedStat {
    Ok {
        samples: usize,
        median_ms: f64,
        p95_ms: f64,
        p99_ms: f64,
    },
    Pending(String),
    ForgedOrInvalid(String),
}

/// Recomputes `samples`, `median_ms`, `p95_ms`, and `p99_ms` from `raw_samples`
/// and checks for forged summary fields, invalid values, or duplicate `pair_ids`.
fn recompute_time_stats(obj: &Value) -> RecomputedStat {
    let Some(map) = obj.as_object() else {
        return RecomputedStat::Pending("missing TimeStats object".to_owned());
    };
    let Some(raw_arr) = map.get("raw_samples").and_then(|v| v.as_array()) else {
        return RecomputedStat::Pending(
            "missing `raw_samples` array (summary cannot be verified from raw observations)"
                .to_owned(),
        );
    };
    if raw_arr.is_empty() {
        return RecomputedStat::Pending("empty `raw_samples` array".to_owned());
    }
    let mut vals = Vec::with_capacity(raw_arr.len());
    for (idx, item) in raw_arr.iter().enumerate() {
        let Some(v) = item.as_f64() else {
            return RecomputedStat::ForgedOrInvalid(format!(
                "raw_samples[{idx}] is not a finite number"
            ));
        };
        if !v.is_finite() || v < 0.0 {
            return RecomputedStat::ForgedOrInvalid(format!(
                "raw_samples[{idx}] has invalid value {v}"
            ));
        }
        vals.push(v);
    }
    if let Some(pids) = map.get("pair_ids").and_then(|v| v.as_array())
        && !pids.is_empty()
    {
        if pids.len() != vals.len() {
            return RecomputedStat::ForgedOrInvalid(format!(
                "pair_ids length {} != raw_samples length {}",
                pids.len(),
                vals.len()
            ));
        }
        let mut seen = BTreeSet::new();
        for (idx, pid) in pids.iter().enumerate() {
            let Some(n) = pid.as_u64() else {
                return RecomputedStat::ForgedOrInvalid(format!(
                    "pair_ids[{idx}] is not a non-negative integer"
                ));
            };
            if !seen.insert(n) {
                return RecomputedStat::ForgedOrInvalid(format!("duplicate pair_id {n}"));
            }
        }
    }
    let recomputed = summarize_times(&vals);
    if let Some(decl_n) = map.get("samples").and_then(|v| v.as_u64())
        && decl_n as usize != recomputed.samples
    {
        return RecomputedStat::ForgedOrInvalid(format!(
            "forged summary: declared samples={decl_n} != raw_samples.len()={}",
            recomputed.samples
        ));
    }
    for (field, exact) in [
        ("median_ms", recomputed.median_ms),
        ("p95_ms", recomputed.p95_ms),
        ("p99_ms", recomputed.p99_ms),
    ] {
        if let Some(decl) = map.get(field).and_then(|v| v.as_f64())
            && (decl - exact).abs() > 0.02
        {
            return RecomputedStat::ForgedOrInvalid(format!(
                "forged summary: declared {field}={decl:.3} != recomputed {exact:.3}"
            ));
        }
    }
    RecomputedStat::Ok {
        samples: recomputed.samples,
        median_ms: recomputed.median_ms,
        p95_ms: recomputed.p95_ms,
        p99_ms: recomputed.p99_ms,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_check(
    checks: &mut Vec<GateCheck>,
    area: &str,
    workload: &str,
    comparison: &str,
    mode: &str,
    metric: &str,
    baseline: f64,
    candidate: f64,
    delta_pct: f64,
    limit_desc: &str,
    base_samples: usize,
    cand_samples: usize,
    required_samples: usize,
    status: GateStatus,
    detail: String,
) {
    checks.push(GateCheck {
        area: area.to_owned(),
        workload: workload.to_owned(),
        comparison: comparison.to_owned(),
        mode: mode.to_owned(),
        metric: metric.to_owned(),
        baseline,
        candidate,
        delta_pct,
        limit_desc: limit_desc.to_owned(),
        base_samples,
        cand_samples,
        required_samples,
        status,
        detail,
    });
}

#[allow(clippy::too_many_arguments)]
fn check_upper_pct(
    checks: &mut Vec<GateCheck>,
    area: &str,
    workload: &str,
    comparison: &str,
    mode: &str,
    metric: &str,
    base: f64,
    cand: f64,
    limit_pct: f64,
    base_n: usize,
    cand_n: usize,
    req_n: usize,
) {
    if !base.is_finite() || !cand.is_finite() || base < 0.0 || cand < 0.0 {
        push_check(
            checks,
            area,
            workload,
            comparison,
            mode,
            metric,
            base,
            cand,
            0.0,
            &format!("<= +{limit_pct:.1}%"),
            base_n,
            cand_n,
            req_n,
            GateStatus::Breach,
            format!("invalid non-finite or negative value: base={base}, cand={cand}"),
        );
        return;
    }
    let d = pct(cand, base);
    let (status, detail) = if base_n < req_n || cand_n < req_n {
        (
            GateStatus::Pending,
            format!("insufficient samples: base={base_n}, cand={cand_n}, required>={req_n}"),
        )
    } else if base.abs() < 1e-9 {
        if cand.abs() < 1e-9 {
            (GateStatus::Pass, "exact 0.000 -> 0.000".to_owned())
        } else {
            (
                GateStatus::Breach,
                format!("zero baseline exceeded (absolute: 0.000 -> {cand:.3})"),
            )
        }
    } else if d > limit_pct {
        (
            GateStatus::Breach,
            format!("+{d:.3}% exceeds +{limit_pct:.1}% threshold ({base:.3} -> {cand:.3})"),
        )
    } else {
        (
            GateStatus::Pass,
            format!("{d:+.3}% within +{limit_pct:.1}%"),
        )
    };
    push_check(
        checks,
        area,
        workload,
        comparison,
        mode,
        metric,
        base,
        cand,
        d,
        &format!("<= +{limit_pct:.1}%"),
        base_n,
        cand_n,
        req_n,
        status,
        detail,
    );
}

#[allow(clippy::too_many_arguments)]
fn check_time_stat_upper(
    checks: &mut Vec<GateCheck>,
    area: &str,
    workload: &str,
    comparison: &str,
    mode: &str,
    metric: &str,
    base_obj: &Value,
    cand_obj: &Value,
    stat_kind: &str,
    limit_pct: f64,
    req_n: usize,
) {
    let b_rec = recompute_time_stats(base_obj);
    let c_rec = recompute_time_stats(cand_obj);
    match (b_rec, c_rec) {
        (RecomputedStat::ForgedOrInvalid(reason), _) => {
            push_check(
                checks,
                area,
                workload,
                comparison,
                mode,
                metric,
                0.0,
                0.0,
                0.0,
                &format!("<= +{limit_pct:.1}%"),
                0,
                0,
                req_n,
                GateStatus::Breach,
                format!("baseline {reason}"),
            );
        }
        (_, RecomputedStat::ForgedOrInvalid(reason)) => {
            push_check(
                checks,
                area,
                workload,
                comparison,
                mode,
                metric,
                0.0,
                0.0,
                0.0,
                &format!("<= +{limit_pct:.1}%"),
                0,
                0,
                req_n,
                GateStatus::Breach,
                format!("candidate {reason}"),
            );
        }
        (RecomputedStat::Pending(reason), _) => {
            push_check(
                checks,
                area,
                workload,
                comparison,
                mode,
                metric,
                0.0,
                0.0,
                0.0,
                &format!("<= +{limit_pct:.1}%"),
                0,
                0,
                req_n,
                GateStatus::Pending,
                format!("baseline {reason}"),
            );
        }
        (_, RecomputedStat::Pending(reason)) => {
            push_check(
                checks,
                area,
                workload,
                comparison,
                mode,
                metric,
                0.0,
                0.0,
                0.0,
                &format!("<= +{limit_pct:.1}%"),
                0,
                0,
                req_n,
                GateStatus::Pending,
                format!("candidate {reason}"),
            );
        }
        (
            RecomputedStat::Ok {
                samples: bn,
                median_ms: bm,
                p95_ms: b95,
                p99_ms: b99,
            },
            RecomputedStat::Ok {
                samples: cn,
                median_ms: cm,
                p95_ms: c95,
                p99_ms: c99,
            },
        ) => {
            let (bv, cv) = match stat_kind {
                "median" => (bm, cm),
                "p95" => (b95, c95),
                "p99" => (b99, c99),
                _ => (bm, cm),
            };
            check_upper_pct(
                checks, area, workload, comparison, mode, metric, bv, cv, limit_pct, bn, cn, req_n,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn check_zero_invariant(
    checks: &mut Vec<GateCheck>,
    area: &str,
    workload: &str,
    mode: &str,
    metric: &str,
    observed: Option<u64>,
    samples: usize,
    req_n: usize,
) {
    let (status, cand, detail) = match observed {
        None => (
            GateStatus::Pending,
            -1.0,
            "metric not measured / unavailable".to_owned(),
        ),
        Some(v) if samples < req_n => (
            GateStatus::Pending,
            v as f64,
            format!("insufficient samples: {samples} < {req_n}"),
        ),
        Some(0) => (GateStatus::Pass, 0.0, "exact 0".to_owned()),
        Some(v) => (
            GateStatus::Breach,
            v as f64,
            format!("observed {v} > 0 (zero required)"),
        ),
    };
    push_check(
        checks,
        area,
        workload,
        "invariant",
        mode,
        metric,
        0.0,
        cand,
        0.0,
        "== 0",
        samples,
        samples,
        req_n,
        status,
        detail,
    );
}

fn push_missing(
    checks: &mut Vec<GateCheck>,
    area: &str,
    workload: &str,
    mode: &str,
    detail: String,
) {
    push_check(
        checks,
        area,
        workload,
        "completeness",
        mode,
        "required_entry_present",
        1.0,
        0.0,
        -100.0,
        "present",
        0,
        0,
        1,
        GateStatus::Pending,
        detail,
    );
}

fn push_duplicate(
    checks: &mut Vec<GateCheck>,
    area: &str,
    workload: &str,
    mode: &str,
    detail: String,
) {
    push_check(
        checks,
        area,
        workload,
        "integrity",
        mode,
        "unique_workload_id",
        1.0,
        2.0,
        100.0,
        "unique",
        1,
        2,
        1,
        GateStatus::Breach,
        detail,
    );
}

pub const CAMPAIGN_REPORT_SCHEMA_VERSION: u32 = 2;

fn require_target_profile_presence(root: &Value) -> bool {
    if let Some(v) = root.get("schema_version").and_then(|v| v.as_u64()) {
        return v >= u64::from(CAMPAIGN_REPORT_SCHEMA_VERSION);
    }
    if root.get("legacy_report").and_then(|v| v.as_bool()) == Some(true) {
        return false;
    }
    root.get("environment")
        .and_then(|env| env.get("default_target_profile"))
        .and_then(|v| v.as_str())
        .is_some()
}

#[allow(clippy::too_many_arguments)]
fn check_target_profile_match(
    checks: &mut Vec<GateCheck>,
    area: &str,
    workload: &str,
    comparison: &str,
    mode: &str,
    base_profile: Option<&str>,
    cand_profile: Option<&str>,
    require_present: bool,
) {
    match (base_profile, cand_profile) {
        (None, None) if !require_present => {}
        (Some(bp), Some(cp)) if !bp.is_empty() && bp == cp => {
            push_check(
                checks,
                area,
                workload,
                comparison,
                mode,
                "target_profile_match",
                1.0,
                1.0,
                0.0,
                "matched",
                1,
                1,
                1,
                GateStatus::Pass,
                format!("matched target_profile `{bp}`"),
            );
        }
        (bp, cp) => {
            push_check(
                checks,
                area,
                workload,
                comparison,
                mode,
                "target_profile_match",
                1.0,
                0.0,
                -100.0,
                "matched",
                usize::from(bp.is_some_and(|s| !s.is_empty())),
                usize::from(cp.is_some_and(|s| !s.is_empty())),
                1,
                GateStatus::Breach,
                format!(
                    "target_profile mismatch or missing: baseline={} vs candidate={}",
                    bp.filter(|s| !s.is_empty()).unwrap_or("<missing>"),
                    cp.filter(|s| !s.is_empty()).unwrap_or("<missing>")
                ),
            );
        }
    }
}

fn recomputed_sample_count(obj: &Value) -> usize {
    match recompute_time_stats(obj) {
        RecomputedStat::Ok { samples, .. } => samples,
        _ => 0,
    }
}

/// Evaluates every Section 4 threshold, sample minimum, raw-observation recomputation,
/// duplicate-ID check, zero-baseline comparison, and required workload × mode × metric matrix.
pub fn evaluate_campaign_json(root: &Value) -> BreachReport {
    let mut checks = Vec::new();
    let require_profiles = require_target_profile_presence(root);

    // 0. Campaign failures_and_exclusions must be empty for a complete pass.
    let failure_count = root
        .get("failures_and_exclusions")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    if failure_count > 0 {
        push_check(
            checks.as_mut(),
            "campaign_failures",
            "<campaign>",
            "completeness",
            "all",
            "failures_and_exclusions",
            0.0,
            failure_count as f64,
            100.0,
            "== 0",
            1,
            1,
            1,
            GateStatus::Pending,
            format!("{failure_count} campaign failure(s)/exclusion(s) recorded"),
        );
    }

    // 1. Compiler apps (REQUIRED matrix: 6 rep apps + crm-board[embed]; NO embed p95 exception!)
    let mut seen_apps: BTreeMap<(String, bool), &Value> = BTreeMap::new();
    if let Some(apps) = root.get("compiler_apps").and_then(|v| v.as_array()) {
        for app in apps {
            let wid = app["workload_id"].as_str().unwrap_or("unknown").to_owned();
            let is_embed = app["embed"].as_bool().unwrap_or(false);
            let label = if is_embed {
                format!("{wid}[embed]")
            } else {
                wid.clone()
            };
            if seen_apps.insert((wid.clone(), is_embed), app).is_some() {
                push_duplicate(
                    &mut checks,
                    "compiler",
                    &label,
                    "all",
                    format!("duplicate compiler_apps entry `{label}`"),
                );
                continue;
            }
            let cand_n = recomputed_sample_count(&app["cand_iso"]["wall_time"]);
            check_zero_invariant(
                &mut checks,
                "compiler",
                &label,
                "cand_iso",
                "has_aggregate_wir",
                app["cand_iso"]["has_aggregate_wir"]
                    .as_bool()
                    .map(u64::from),
                cand_n,
                MIN_MEDIAN_SAMPLES,
            );
            for (comp, bkey, ckey) in [
                ("iso_vs_iso", "base_iso", "cand_iso"),
                ("shared_vs_shared", "base_shared", "cand_shared"),
                ("default_iso_vs_base_shared", "base_shared", "cand_iso"),
            ] {
                if app.get(bkey).is_none() || app.get(ckey).is_none() {
                    push_missing(
                        &mut checks,
                        "compiler",
                        &label,
                        ckey,
                        format!("missing `{bkey}` or `{ckey}` for `{label}`"),
                    );
                    continue;
                }
                check_target_profile_match(
                    &mut checks,
                    "compiler",
                    &label,
                    comp,
                    ckey,
                    app[bkey]["target_profile"].as_str(),
                    app[ckey]["target_profile"].as_str(),
                    require_profiles,
                );
                check_time_stat_upper(
                    &mut checks,
                    "compiler",
                    &label,
                    comp,
                    ckey,
                    "compile_median_ms",
                    &app[bkey]["wall_time"],
                    &app[ckey]["wall_time"],
                    "median",
                    5.0,
                    MIN_MEDIAN_SAMPLES,
                );
                check_time_stat_upper(
                    &mut checks,
                    "compiler",
                    &label,
                    comp,
                    ckey,
                    "compile_p95_ms",
                    &app[bkey]["wall_time"],
                    &app[ckey]["wall_time"],
                    "p95",
                    10.0,
                    MIN_P95_SAMPLES,
                );
                let bn = recomputed_sample_count(&app[bkey]["wall_time"]);
                let cn = recomputed_sample_count(&app[ckey]["wall_time"]);
                check_upper_pct(
                    &mut checks,
                    "compiler_memory",
                    &label,
                    comp,
                    ckey,
                    "peak_rss_bytes",
                    app[bkey]["memory"]["peak_working_set_median_bytes"]
                        .as_u64()
                        .unwrap_or(0) as f64,
                    app[ckey]["memory"]["peak_working_set_median_bytes"]
                        .as_u64()
                        .unwrap_or(0) as f64,
                    10.0,
                    bn,
                    cn,
                    MIN_MEDIAN_SAMPLES,
                );
                check_upper_pct(
                    &mut checks,
                    "bundle_size",
                    &label,
                    comp,
                    ckey,
                    "compressed_bundle_bytes",
                    app[bkey]["bundle_size"]["total_with_runtime_gzip_bytes"]
                        .as_u64()
                        .unwrap_or(0) as f64,
                    app[ckey]["bundle_size"]["total_with_runtime_gzip_bytes"]
                        .as_u64()
                        .unwrap_or(0) as f64,
                    5.0,
                    bn,
                    cn,
                    MIN_MEDIAN_SAMPLES,
                );
            }
        }
    }
    for &(wid, is_embed) in REQUIRED_COMPILER_APPS {
        if !seen_apps.contains_key(&(wid.to_owned(), is_embed)) {
            let label = if is_embed {
                format!("{wid}[embed]")
            } else {
                wid.to_owned()
            };
            push_missing(
                &mut checks,
                "compiler",
                &label,
                "all",
                format!("required compiler_apps workload `{label}` is missing"),
            );
        }
    }

    // 2. Compiler scaling sweeps (REQUIRED matrix of 12 workloads)
    let mut seen_scaling: BTreeSet<String> = BTreeSet::new();
    if let Some(scales) = root.get("compiler_scaling").and_then(|v| v.as_array()) {
        for sc in scales {
            let wid = sc["workload_id"].as_str().unwrap_or("unknown").to_owned();
            if !seen_scaling.insert(wid.clone()) {
                push_duplicate(
                    &mut checks,
                    "compiler_scaling",
                    &wid,
                    "all",
                    format!("duplicate compiler_scaling entry `{wid}`"),
                );
                continue;
            }
            let bn = recomputed_sample_count(&sc["base_iso"]["wall_time"]);
            let cn = recomputed_sample_count(&sc["cand_iso"]["wall_time"]);
            check_zero_invariant(
                &mut checks,
                "compiler_scaling",
                &wid,
                "cand_iso",
                "has_aggregate_wir",
                sc["cand_iso"]["has_aggregate_wir"].as_bool().map(u64::from),
                cn,
                MIN_MEDIAN_SAMPLES,
            );
            check_target_profile_match(
                &mut checks,
                "compiler_scaling",
                &wid,
                "iso_vs_iso",
                "cand_iso",
                sc["base_iso"]["target_profile"].as_str(),
                sc["cand_iso"]["target_profile"].as_str(),
                require_profiles,
            );
            check_time_stat_upper(
                &mut checks,
                "compiler_scaling",
                &wid,
                "iso_vs_iso",
                "cand_iso",
                "compile_median_ms",
                &sc["base_iso"]["wall_time"],
                &sc["cand_iso"]["wall_time"],
                "median",
                5.0,
                MIN_MEDIAN_SAMPLES,
            );
            check_upper_pct(
                &mut checks,
                "compiler_scaling",
                &wid,
                "iso_vs_iso",
                "cand_iso",
                "peak_rss_bytes",
                sc["base_iso"]["memory"]["peak_working_set_median_bytes"]
                    .as_u64()
                    .unwrap_or(0) as f64,
                sc["cand_iso"]["memory"]["peak_working_set_median_bytes"]
                    .as_u64()
                    .unwrap_or(0) as f64,
                10.0,
                bn,
                cn,
                MIN_MEDIAN_SAMPLES,
            );
        }
    }
    for &wid in REQUIRED_COMPILER_SCALING {
        if !seen_scaling.contains(wid) {
            push_missing(
                &mut checks,
                "compiler_scaling",
                wid,
                "all",
                format!("required compiler_scaling workload `{wid}` is missing"),
            );
        }
    }

    // 2b. Direct CLI comparison target-profile parity
    if let Some(cli_entries) = root.get("compiler_cli_direct").and_then(|v| v.as_array()) {
        for entry in cli_entries {
            let app = entry["app"].as_str().unwrap_or("unknown");
            check_target_profile_match(
                &mut checks,
                "compiler_cli_direct",
                app,
                "cli_direct",
                "cand_default_iso",
                entry["base_target_profile"].as_str(),
                entry["cand_target_profile"].as_str(),
                require_profiles,
            );
        }
    }

    // 2c. Runtime microbenchmark target-profile parity
    if let Some(rt_entries) = root.get("runtime_benchmarks").and_then(|v| v.as_array()) {
        for entry in rt_entries {
            let scenario = entry["scenario"].as_str().unwrap_or("unknown");
            check_target_profile_match(
                &mut checks,
                "runtime_benchmarks",
                scenario,
                "base_vs_cand",
                "cand",
                entry["base_target_profile"].as_str(),
                entry["cand_target_profile"].as_str(),
                require_profiles,
            );
        }
    }

    // 3. SSR comparisons (REQUIRED: stream & prerender)
    let mut seen_ssr: BTreeSet<String> = BTreeSet::new();
    if let Some(ssrs) = root.get("ssr_comparisons").and_then(|v| v.as_array()) {
        for s in ssrs {
            let mode = s["mode"].as_str().unwrap_or("unknown").to_owned();
            if !seen_ssr.insert(mode.clone()) {
                push_duplicate(
                    &mut checks,
                    "ssr",
                    &mode,
                    "all",
                    format!("duplicate ssr_comparisons mode `{mode}`"),
                );
                continue;
            }
            check_time_stat_upper(
                &mut checks,
                "ssr",
                &mode,
                "shared_vs_shared",
                "cand_shared",
                "ssr_p95_ms",
                &s["base_shared"],
                &s["cand_shared"],
                "p95",
                10.0,
                MIN_P95_SAMPLES,
            );
            if s["base_iso_unavailable_reason"].is_null() {
                check_time_stat_upper(
                    &mut checks,
                    "ssr",
                    &mode,
                    "iso_vs_iso",
                    "cand_iso",
                    "ssr_p95_ms",
                    &s["base_iso"],
                    &s["cand_iso"],
                    "p95",
                    10.0,
                    MIN_P95_SAMPLES,
                );
            }
        }
    }
    for &m in REQUIRED_SSR_MODES {
        if !seen_ssr.contains(m) {
            push_missing(
                &mut checks,
                "ssr",
                m,
                "all",
                format!("required ssr_comparisons mode `{m}` is missing"),
            );
        }
    }

    // 4. Browser startup (REQUIRED 6 workloads × 4 modes; cold/warm p95 >= 100 samples, +10%; gzip +5%; wasm/heap +10%)
    let mut by_label: BTreeMap<String, BTreeMap<String, &Value>> = BTreeMap::new();
    if let Some(startups) = root.get("browser_startup").and_then(|v| v.as_array()) {
        for s in startups {
            if let (Some(l), Some(m)) = (s["label"].as_str(), s["mode"].as_str()) {
                let entry = by_label.entry(l.to_owned()).or_default();
                if entry.insert(m.to_owned(), s).is_some() {
                    push_duplicate(
                        &mut checks,
                        "browser_startup",
                        l,
                        m,
                        format!("duplicate browser_startup entry `{l}` ({m})"),
                    );
                }
            }
        }
    }
    for &label in REQUIRED_BROWSER_STARTUP {
        let Some(modes) = by_label.get(label) else {
            push_missing(
                &mut checks,
                "browser_startup",
                label,
                "all",
                format!("required browser_startup workload `{label}` is missing"),
            );
            continue;
        };
        for &m in REQUIRED_FOUR_MODES {
            if !modes.contains_key(m) {
                push_missing(
                    &mut checks,
                    "browser_startup",
                    label,
                    m,
                    format!("required browser_startup mode `{m}` missing for `{label}`"),
                );
            }
        }
        for (comp, bmode, cmode) in [
            ("iso_vs_iso", "base_iso", "cand_iso"),
            ("shared_vs_shared", "base_shared", "cand_shared"),
            ("default_iso_vs_base_shared", "base_shared", "cand_iso"),
        ] {
            if let (Some(b), Some(c)) = (modes.get(bmode), modes.get(cmode)) {
                check_time_stat_upper(
                    &mut checks,
                    "browser_startup",
                    label,
                    comp,
                    cmode,
                    "cold_mount_p95_ms",
                    &b["cold_mount"],
                    &c["cold_mount"],
                    "p95",
                    10.0,
                    MIN_P95_SAMPLES,
                );
                check_time_stat_upper(
                    &mut checks,
                    "browser_startup",
                    label,
                    comp,
                    cmode,
                    "warm_mount_p95_ms",
                    &b["warm_mount"],
                    &c["warm_mount"],
                    "p95",
                    10.0,
                    MIN_P95_SAMPLES,
                );
                let b_cn = recomputed_sample_count(&b["cold_mount"]);
                let c_cn = recomputed_sample_count(&c["cold_mount"]);
                check_upper_pct(
                    &mut checks,
                    "browser_startup",
                    label,
                    comp,
                    cmode,
                    "cold_gzip_bytes",
                    b["cold_gzip_bytes"].as_u64().unwrap_or(0) as f64,
                    c["cold_gzip_bytes"].as_u64().unwrap_or(0) as f64,
                    5.0,
                    b_cn,
                    c_cn,
                    MIN_MEDIAN_SAMPLES,
                );
                check_upper_pct(
                    &mut checks,
                    "browser_memory",
                    label,
                    comp,
                    cmode,
                    "total_wasm_pages",
                    b["total_wasm_pages"].as_u64().unwrap_or(0) as f64,
                    c["total_wasm_pages"].as_u64().unwrap_or(0) as f64,
                    10.0,
                    b_cn,
                    c_cn,
                    MIN_MEDIAN_SAMPLES,
                );
                check_upper_pct(
                    &mut checks,
                    "browser_memory",
                    label,
                    comp,
                    cmode,
                    "js_heap_used_bytes",
                    b["js_heap_used_bytes"].as_u64().unwrap_or(0) as f64,
                    c["js_heap_used_bytes"].as_u64().unwrap_or(0) as f64,
                    10.0,
                    b_cn,
                    c_cn,
                    MIN_MEDIAN_SAMPLES,
                );
            }
        }
    }

    // 5. Browser interactions (REQUIRED 4 modes, >= 1,000 events, commit + correlated presentation, zero invariants)
    let mut inter_by_mode: BTreeMap<String, &Value> = BTreeMap::new();
    if let Some(inters) = root.get("browser_interactions").and_then(|v| v.as_array()) {
        for it in inters {
            if let Some(m) = it["mode"].as_str() {
                if inter_by_mode.insert(m.to_owned(), it).is_some() {
                    push_duplicate(
                        &mut checks,
                        "browser_interaction",
                        "browser_interactive_3a",
                        m,
                        format!("duplicate browser_interactions mode `{m}`"),
                    );
                    continue;
                }
                let n = recomputed_sample_count(&it["event_to_commit_ms"]);
                check_zero_invariant(
                    &mut checks,
                    "browser_interaction",
                    "browser_interactive_3a",
                    m,
                    "intermediate_states_observed",
                    it["intermediate_states_observed"].as_u64(),
                    n,
                    MIN_P99_EVENTS,
                );
                check_zero_invariant(
                    &mut checks,
                    "browser_interaction",
                    "browser_interactive_3a",
                    m,
                    "extra_renders_observed",
                    it.get("extra_renders_observed").and_then(|v| v.as_u64()),
                    n,
                    MIN_P99_EVENTS,
                );
                check_zero_invariant(
                    &mut checks,
                    "browser_interaction",
                    "browser_interactive_3a",
                    m,
                    "unintended_api_requests",
                    it["unintended_api_requests"].as_u64(),
                    n,
                    MIN_P99_EVENTS,
                );
                if m.starts_with("cand_") {
                    check_zero_invariant(
                        &mut checks,
                        "browser_interaction",
                        "browser_interactive_3a",
                        m,
                        "retained_terminal_mappings_after_quiescence",
                        it["retained_terminal_mappings_after_quiescence"].as_u64(),
                        n,
                        MIN_P99_EVENTS,
                    );
                    check_zero_invariant(
                        &mut checks,
                        "browser_interaction",
                        "browser_interactive_3a",
                        m,
                        "retained_terminal_mappings_after_teardown",
                        it.get("retained_terminal_mappings_after_teardown")
                            .and_then(|v| v.as_u64()),
                        n,
                        MIN_P99_EVENTS,
                    );
                }
            }
        }
    }
    for &m in REQUIRED_FOUR_MODES {
        if !inter_by_mode.contains_key(m) {
            push_missing(
                &mut checks,
                "browser_interaction",
                "browser_interactive_3a",
                m,
                format!("required browser_interactions mode `{m}` is missing"),
            );
        }
    }
    for (comp, bmode, cmode) in [
        ("iso_vs_iso", "base_iso", "cand_iso"),
        ("shared_vs_shared", "base_shared", "cand_shared"),
        ("default_iso_vs_base_shared", "base_shared", "cand_iso"),
    ] {
        if let (Some(b), Some(c)) = (inter_by_mode.get(bmode), inter_by_mode.get(cmode)) {
            check_time_stat_upper(
                &mut checks,
                "browser_interaction",
                "browser_interactive_3a",
                comp,
                cmode,
                "event_to_commit_p95_ms",
                &b["event_to_commit_ms"],
                &c["event_to_commit_ms"],
                "p95",
                5.0,
                MIN_P99_EVENTS,
            );
            check_time_stat_upper(
                &mut checks,
                "browser_interaction",
                "browser_interactive_3a",
                comp,
                cmode,
                "event_to_commit_p99_ms",
                &b["event_to_commit_ms"],
                &c["event_to_commit_ms"],
                "p99",
                10.0,
                MIN_P99_EVENTS,
            );
            check_time_stat_upper(
                &mut checks,
                "browser_interaction",
                "browser_interactive_3a",
                comp,
                cmode,
                "event_to_presentation_p95_ms",
                &b["event_to_presentation_ms"],
                &c["event_to_presentation_ms"],
                "p95",
                5.0,
                MIN_P99_EVENTS,
            );
            check_time_stat_upper(
                &mut checks,
                "browser_interaction",
                "browser_interactive_3a",
                comp,
                cmode,
                "event_to_presentation_p99_ms",
                &b["event_to_presentation_ms"],
                &c["event_to_presentation_ms"],
                "p99",
                10.0,
                MIN_P99_EVENTS,
            );
        }
    }

    // 6. Browser hydration & recovery (REQUIRED 4 modes, >= 100 samples for BOTH hydration and recovery)
    let mut hyd_by_mode: BTreeMap<String, &Value> = BTreeMap::new();
    if let Some(hyds) = root.get("browser_hydration").and_then(|v| v.as_array()) {
        for h in hyds {
            if let Some(m) = h["mode"].as_str() {
                if hyd_by_mode.insert(m.to_owned(), h).is_some() {
                    push_duplicate(
                        &mut checks,
                        "browser_hydration",
                        "browser_interactive_3a",
                        m,
                        format!("duplicate browser_hydration mode `{m}`"),
                    );
                    continue;
                }
                let hn = recomputed_sample_count(&h["hydration_ms"]);
                check_zero_invariant(
                    &mut checks,
                    "browser_hydration",
                    "browser_interactive_3a",
                    m,
                    "duplicate_api_requests",
                    h["duplicate_api_requests"].as_u64(),
                    hn,
                    MIN_P95_SAMPLES,
                );
            }
        }
    }
    for &m in REQUIRED_FOUR_MODES {
        if !hyd_by_mode.contains_key(m) {
            push_missing(
                &mut checks,
                "browser_hydration",
                "browser_interactive_3a",
                m,
                format!("required browser_hydration mode `{m}` is missing"),
            );
        }
    }
    for (comp, bmode, cmode) in [
        ("iso_vs_iso", "base_iso", "cand_iso"),
        ("shared_vs_shared", "base_shared", "cand_shared"),
        ("default_iso_vs_base_shared", "base_shared", "cand_iso"),
    ] {
        if let (Some(b), Some(c)) = (hyd_by_mode.get(bmode), hyd_by_mode.get(cmode)) {
            check_time_stat_upper(
                &mut checks,
                "browser_hydration",
                "browser_interactive_3a",
                comp,
                cmode,
                "hydration_p95_ms",
                &b["hydration_ms"],
                &c["hydration_ms"],
                "p95",
                10.0,
                MIN_P95_SAMPLES,
            );
            check_time_stat_upper(
                &mut checks,
                "browser_hydration",
                "browser_interactive_3a",
                comp,
                cmode,
                "recovery_p95_ms",
                &b["recovery_ms"],
                &c["recovery_ms"],
                "p95",
                10.0,
                MIN_P95_SAMPLES,
            );
        }
    }

    // 7. Strict receipt confirmation invariants (REQUIRED cand_shared & cand_iso, >= 100 samples each)
    let mut strict_by_mode: BTreeMap<String, &Value> = BTreeMap::new();
    if let Some(stricts) = root
        .get("browser_strict_receipt")
        .and_then(|v| v.as_array())
    {
        for s in stricts {
            if let Some(m) = s["mode"].as_str() {
                if strict_by_mode.insert(m.to_owned(), s).is_some() {
                    push_duplicate(
                        &mut checks,
                        "strict_receipt",
                        "browser_interactive_3a",
                        m,
                        format!("duplicate browser_strict_receipt mode `{m}`"),
                    );
                    continue;
                }
                let an = recomputed_sample_count(&s["strict_approve_hydrate_ms"]);
                let rn = recomputed_sample_count(&s["strict_reject_teardown_remount_ms"]);
                check_zero_invariant(
                    &mut checks,
                    "strict_receipt",
                    "browser_interactive_3a",
                    m,
                    "api_requests_before_approval",
                    s["api_requests_before_approval"].as_u64(),
                    an,
                    MIN_P95_SAMPLES,
                );
                check_zero_invariant(
                    &mut checks,
                    "strict_receipt",
                    "browser_interactive_3a",
                    m,
                    "api_requests_after_rejection",
                    s["api_requests_after_rejection"].as_u64(),
                    rn,
                    MIN_P95_SAMPLES,
                );
                check_zero_invariant(
                    &mut checks,
                    "strict_receipt",
                    "browser_interactive_3a",
                    m,
                    "observer_receipt_mismatches",
                    s["observer_receipt_mismatches"].as_u64(),
                    an,
                    MIN_P95_SAMPLES,
                );
                if s.get("failed_approvals").is_some() {
                    check_zero_invariant(
                        &mut checks,
                        "strict_receipt",
                        "browser_interactive_3a",
                        m,
                        "failed_approvals",
                        s["failed_approvals"].as_u64(),
                        an,
                        MIN_P95_SAMPLES,
                    );
                }
            }
        }
    }
    for &m in REQUIRED_STRICT_MODES {
        if !strict_by_mode.contains_key(m) {
            push_missing(
                &mut checks,
                "strict_receipt",
                "browser_interactive_3a",
                m,
                format!("required browser_strict_receipt mode `{m}` is missing"),
            );
        }
    }

    // 8. Publication (REQUIRED 4 modes, zero mixed generations, >= 30 runs each)
    let mut pub_seen: BTreeSet<String> = BTreeSet::new();
    if let Some(pubs) = root.get("publication").and_then(|v| v.as_array()) {
        for p in pubs {
            if let Some(m) = p["mode"].as_str() {
                if !pub_seen.insert(m.to_owned()) {
                    push_duplicate(
                        &mut checks,
                        "publication",
                        m,
                        "cand_iso",
                        format!("duplicate publication mode `{m}`"),
                    );
                    continue;
                }
                let n = recomputed_sample_count(&p["total"]);
                check_zero_invariant(
                    &mut checks,
                    "publication",
                    m,
                    "cand_iso",
                    "reader_mixed_generations",
                    p["reader_mixed_generations"].as_u64(),
                    n,
                    MIN_MEDIAN_SAMPLES,
                );
            }
        }
    }
    for &m in REQUIRED_PUB_MODES {
        if !pub_seen.contains(m) {
            push_missing(
                &mut checks,
                "publication",
                m,
                "cand_iso",
                format!("required publication mode `{m}` is missing"),
            );
        }
    }

    // 9. List scaling (REQUIRED 20/200/1,000 rows × 4 modes, >= 30 runs each)
    let mut list_seen: BTreeMap<usize, BTreeMap<String, &Value>> = BTreeMap::new();
    if let Some(lists) = root.get("list_scaling").and_then(|v| v.as_array()) {
        for l in lists {
            if let (Some(rows), Some(m)) = (l["rows"].as_u64(), l["mode"].as_str()) {
                let r = rows as usize;
                let e = list_seen.entry(r).or_default();
                if e.insert(m.to_owned(), l).is_some() {
                    push_duplicate(
                        &mut checks,
                        "list_scaling",
                        &format!("rows_{r}"),
                        m,
                        format!("duplicate list_scaling entry rows={r} mode={m}"),
                    );
                }
            }
        }
    }
    for &r in REQUIRED_LIST_ROWS {
        let w = format!("rows_{r}");
        let Some(modes) = list_seen.get(&r) else {
            push_missing(
                &mut checks,
                "list_scaling",
                &w,
                "all",
                format!("required list_scaling workload `{w}` is missing"),
            );
            continue;
        };
        for &m in REQUIRED_FOUR_MODES {
            if !modes.contains_key(m) {
                push_missing(
                    &mut checks,
                    "list_scaling",
                    &w,
                    m,
                    format!("required list_scaling mode `{m}` missing for `{w}`"),
                );
            }
        }
        for (comp, bmode, cmode) in [
            ("iso_vs_iso", "base_iso", "cand_iso"),
            ("shared_vs_shared", "base_shared", "cand_shared"),
        ] {
            if let (Some(b), Some(c)) = (modes.get(bmode), modes.get(cmode)) {
                check_time_stat_upper(
                    &mut checks,
                    "list_scaling",
                    &w,
                    comp,
                    cmode,
                    "all_row_tick_median_ms",
                    &b["all_row_tick_ms"],
                    &c["all_row_tick_ms"],
                    "median",
                    5.0,
                    MIN_MEDIAN_SAMPLES,
                );
                check_time_stat_upper(
                    &mut checks,
                    "list_scaling",
                    &w,
                    comp,
                    cmode,
                    "unrelated_tick_median_ms",
                    &b["unrelated_tick_ms"],
                    &c["unrelated_tick_ms"],
                    "median",
                    5.0,
                    MIN_MEDIAN_SAMPLES,
                );
            }
        }
    }

    // 10. Production server asset-heavy benchmark (REQUIRED, 0 errors, >= 100 requests)
    if let Some(ps) = root.get("production_server").filter(|v| v.is_object()) {
        let n = recomputed_sample_count(&ps["request_latency_ms"]);
        check_zero_invariant(
            &mut checks,
            "production_server",
            "uix-presentation",
            "cand_iso",
            "errors",
            ps["errors"].as_u64(),
            n,
            MIN_P95_SAMPLES,
        );
    } else {
        push_missing(
            &mut checks,
            "production_server",
            "uix-presentation",
            "cand_iso",
            "required `production_server` dataset is missing".to_owned(),
        );
    }

    let passed = checks
        .iter()
        .filter(|c| c.status == GateStatus::Pass)
        .count();
    let breaches = checks
        .iter()
        .filter(|c| c.status == GateStatus::Breach)
        .count();
    let pending = checks
        .iter()
        .filter(|c| c.status == GateStatus::Pending)
        .count();
    BreachReport {
        total_checks: checks.len(),
        passed,
        breaches,
        pending,
        failure_count,
        checks,
    }
}

pub fn render_breach_markdown(report: &BreachReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "### Automated Threshold & Sample-Minimum Audit (`{} passed`, `{} breaches`, `{} pending`, `{} failures`, exit_code=`{}`)\n\n",
        report.passed,
        report.breaches,
        report.pending,
        report.failure_count,
        report.exit_code()
    ));
    out.push_str("| Area | Workload | Comparison | Metric | Base | Cand | Delta | Limit | Samples (B/C/Req) | Status | Detail |\n");
    out.push_str("|---|---|---|---|---:|---:|---:|---|---:|---|---|\n");
    for c in &report.checks {
        if c.status == GateStatus::Pass {
            continue;
        }
        let st = match c.status {
            GateStatus::Pass => "PASS",
            GateStatus::Breach => "**BREACH**",
            GateStatus::Pending => "**PENDING**",
        };
        out.push_str(&format!(
            "| {} | `{}` | {} | `{}` | {:.3} | {:.3} | {:+.3}% | {} | {}/{}/{} | {} | {} |\n",
            c.area,
            c.workload,
            c.comparison,
            c.metric,
            c.baseline,
            c.candidate,
            c.delta_pct,
            c.limit_desc,
            c.base_samples,
            c.cand_samples,
            c.required_samples,
            st,
            c.detail
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mk_ts(n: usize, val: f64) -> Value {
        let vals = vec![val; n];
        serde_json::to_value(summarize_times(&vals)).unwrap()
    }

    #[test]
    fn missing_datasets_and_partial_modes_are_marked_pending_with_exit_code_3() {
        let rep = evaluate_campaign_json(&json!({}));
        assert!(
            rep.pending >= 25,
            "expected complete required matrix missing items, got {}",
            rep.pending
        );
        assert_eq!(rep.exit_code(), 3);

        // Partial modes: browser_startup has only base_iso & cand_iso (missing base_shared & cand_shared)
        let partial = json!({
            "browser_startup": [
                { "label": "sweep_sparse_8a", "mode": "base_iso", "cold_mount": mk_ts(100, 10.0), "warm_mount": mk_ts(100, 5.0), "cold_gzip_bytes": 1000, "total_wasm_pages": 20, "js_heap_used_bytes": 1000 },
                { "label": "sweep_sparse_8a", "mode": "cand_iso", "cold_mount": mk_ts(100, 10.0), "warm_mount": mk_ts(100, 5.0), "cold_gzip_bytes": 1000, "total_wasm_pages": 20, "js_heap_used_bytes": 1000 }
            ]
        });
        let rep2 = evaluate_campaign_json(&partial);
        assert!(rep2.checks.iter().any(|c| c.workload == "sweep_sparse_8a"
            && c.mode == "base_shared"
            && c.status == GateStatus::Pending));
        assert!(rep2.checks.iter().any(|c| c.workload == "sweep_sparse_8a"
            && c.mode == "cand_shared"
            && c.status == GateStatus::Pending));
    }

    #[test]
    fn forged_summaries_duplicate_ids_and_zero_baselines_are_flagged_as_breach() {
        let mut forged = mk_ts(100, 100.0);
        // Forge claimed p95_ms down to 10.0 while raw_samples are all 100.0!
        forged["p95_ms"] = json!(10.0);

        let mut dup_pids = mk_ts(30, 50.0);
        dup_pids["pair_ids"] = json!(vec![0u64; 30]);

        let sample = json!({
            "compiler_apps": [
                {
                    "workload_id": "crm-board",
                    "embed": true,
                    "base_shared": { "wall_time": mk_ts(30, 10.0), "memory": { "peak_working_set_median_bytes": 0 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                    "base_iso": { "wall_time": mk_ts(30, 10.0), "memory": { "peak_working_set_median_bytes": 0 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                    "cand_shared": { "wall_time": mk_ts(30, 10.0), "memory": { "peak_working_set_median_bytes": 500 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                    "cand_iso": { "has_aggregate_wir": false, "wall_time": dup_pids, "memory": { "peak_working_set_median_bytes": 500 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } }
                },
                {
                    "workload_id": "crm-board",
                    "embed": true,
                    "base_shared": { "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                    "base_iso": { "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                    "cand_shared": { "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                    "cand_iso": { "has_aggregate_wir": false, "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } }
                }
            ],
            "browser_startup": [
                { "label": "sweep_sparse_8a", "mode": "base_iso", "cold_mount": mk_ts(100, 100.0), "warm_mount": mk_ts(100, 50.0), "cold_gzip_bytes": 1000, "total_wasm_pages": 34, "js_heap_used_bytes": 1000 },
                { "label": "sweep_sparse_8a", "mode": "cand_iso", "cold_mount": forged, "warm_mount": mk_ts(100, 50.0), "cold_gzip_bytes": 1000, "total_wasm_pages": 34, "js_heap_used_bytes": 1000 }
            ],
            "failures_and_exclusions": ["simulated failure"]
        });
        let rep = evaluate_campaign_json(&sample);
        assert!(
            rep.checks.iter().any(|c| c.workload == "sweep_sparse_8a"
                && c.metric == "cold_mount_p95_ms"
                && c.status == GateStatus::Breach
                && c.detail.contains("forged summary")),
            "forged summary must breach"
        );
        assert!(
            rep.checks.iter().any(|c| c.workload == "crm-board[embed]"
                && c.metric == "unique_workload_id"
                && c.status == GateStatus::Breach),
            "duplicate workload ID must breach"
        );
        assert!(
            rep.checks.iter().any(|c| c.workload == "crm-board[embed]"
                && c.metric == "compile_median_ms"
                && c.status == GateStatus::Breach
                && c.detail.contains("duplicate pair_id")),
            "duplicate pair_ids must breach"
        );
        assert!(
            rep.checks.iter().any(|c| c.workload == "crm-board[embed]"
                && c.metric == "peak_rss_bytes"
                && c.status == GateStatus::Breach
                && c.detail.contains("zero baseline exceeded")),
            "zero baseline with nonzero candidate must breach, not 0.0% pass!"
        );
        assert!(
            rep.checks.iter().any(|c| c.workload == "crm-board[embed]"
                && c.metric == "compile_p95_ms"
                && c.comparison == "shared_vs_shared"
                && c.status == GateStatus::Pending),
            "30-sample embed p95 must be PENDING (no 30-sample exception!)"
        );
        assert_eq!(rep.failure_count, 1);
        assert_eq!(rep.exit_code(), 3);
    }

    #[test]
    fn exit_code_distinguishes_pass_breach_and_pending() {
        let pass = BreachReport {
            total_checks: 1,
            passed: 1,
            breaches: 0,
            pending: 0,
            failure_count: 0,
            checks: vec![],
        };
        assert_eq!(pass.exit_code(), 0);
        let breach = BreachReport {
            total_checks: 1,
            passed: 0,
            breaches: 1,
            pending: 0,
            failure_count: 0,
            checks: vec![],
        };
        assert_eq!(breach.exit_code(), 2);
        let pending = BreachReport {
            total_checks: 1,
            passed: 0,
            breaches: 0,
            pending: 1,
            failure_count: 0,
            checks: vec![],
        };
        assert_eq!(pending.exit_code(), 3);
    }

    #[test]
    fn target_profile_mismatch_is_flagged_as_breach() {
        let sample = json!({
            "compiler_apps": [
                {
                    "workload_id": "crm",
                    "embed": false,
                    "base_shared": { "target_profile": "web-legacy", "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                    "base_iso": { "target_profile": "web-legacy", "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                    "cand_shared": { "target_profile": "web-legacy", "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                    "cand_iso": { "target_profile": "web-uix-1", "has_aggregate_wir": false, "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } }
                }
            ],
            "compiler_cli_direct": [
                {
                    "app": "crm-board",
                    "base_target_profile": "web-legacy",
                    "cand_target_profile": "web-uix-1"
                },
                {
                    "app": "crm",
                    "base_target_profile": "web-legacy",
                    "cand_target_profile": "web-legacy"
                }
            ]
        });
        let rep = evaluate_campaign_json(&sample);
        assert!(
            rep.checks.iter().any(|c| c.area == "compiler"
                && c.workload == "crm"
                && c.comparison == "iso_vs_iso"
                && c.metric == "target_profile_match"
                && c.status == GateStatus::Breach
                && c.detail.contains("web-legacy")
                && c.detail.contains("web-uix-1")),
            "mismatched compiler_apps target_profile must breach"
        );
        assert!(
            rep.checks.iter().any(|c| c.area == "compiler"
                && c.workload == "crm"
                && c.comparison == "shared_vs_shared"
                && c.metric == "target_profile_match"
                && c.status == GateStatus::Pass),
            "matched compiler_apps target_profile must pass"
        );
        assert!(
            rep.checks.iter().any(|c| c.area == "compiler_cli_direct"
                && c.workload == "crm-board"
                && c.metric == "target_profile_match"
                && c.status == GateStatus::Breach),
            "mismatched CLI direct target_profile must breach"
        );
        assert!(
            rep.checks.iter().any(|c| c.area == "compiler_cli_direct"
                && c.workload == "crm"
                && c.metric == "target_profile_match"
                && c.status == GateStatus::Pass),
            "matched CLI direct target_profile must pass"
        );
    }

    #[test]
    fn new_schema_missing_target_profile_causes_breach_while_historical_remains_compatible() {
        let base_payload = || {
            json!({
                "compiler_apps": [
                    {
                        "workload_id": "crm",
                        "embed": false,
                        "base_shared": { "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                        "base_iso": { "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                        "cand_shared": { "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                        "cand_iso": { "has_aggregate_wir": false, "wall_time": mk_ts(100, 10.0), "memory": { "peak_working_set_median_bytes": 100 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } }
                    }
                ],
                "runtime_benchmarks": [
                    { "scenario": "sustained-100k" }
                ]
            })
        };

        // 1. Newly generated schema v2 report with missing target_profile MUST breach.
        let mut v2 = base_payload();
        v2["schema_version"] = json!(CAMPAIGN_REPORT_SCHEMA_VERSION);
        let rep_v2 = evaluate_campaign_json(&v2);
        assert!(
            rep_v2.checks.iter().any(|c| c.area == "compiler"
                && c.workload == "crm"
                && c.metric == "target_profile_match"
                && c.status == GateStatus::Breach
                && c.detail.contains("<missing>")),
            "schema v2 report omitting target_profile must breach on compiler_apps"
        );
        assert!(
            rep_v2.checks.iter().any(|c| c.area == "runtime_benchmarks"
                && c.workload == "sustained-100k"
                && c.metric == "target_profile_match"
                && c.status == GateStatus::Breach
                && c.detail.contains("<missing>")),
            "schema v2 report omitting target_profile must breach on runtime_benchmarks"
        );

        // 2. Explicit historical report (`schema_version: 1` or `legacy_report: true`)
        //    omitting both profiles stays backward-compatible (no target_profile_match breach).
        for marker in [("schema_version", json!(1)), ("legacy_report", json!(true))] {
            let mut legacy = base_payload();
            legacy[marker.0] = marker.1;
            let rep_legacy = evaluate_campaign_json(&legacy);
            assert!(
                !rep_legacy
                    .checks
                    .iter()
                    .any(|c| c.metric == "target_profile_match" && c.status == GateStatus::Breach),
                "explicit historical report ({}) must remain backward-compatible",
                marker.0
            );
        }
    }
}
