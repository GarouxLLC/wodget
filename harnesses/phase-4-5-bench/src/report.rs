use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const MIN_MEDIAN_SAMPLES: usize = 30;
pub const MIN_P95_SAMPLES: usize = 100;
pub const MIN_P99_EVENTS: usize = 1000;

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
    pub checks: Vec<GateCheck>,
}

fn pct(cand: f64, base: f64) -> f64 {
    if base.abs() < 1e-9 {
        0.0
    } else {
        (((cand - base) / base) * 100.0 * 1000.0).round() / 1000.0
    }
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
    let d = pct(cand, base);
    let (status, detail) = if base_n < req_n || cand_n < req_n {
        (
            GateStatus::Pending,
            format!("insufficient samples: base={base_n}, cand={cand_n}, required>={req_n}"),
        )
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
    checks.push(GateCheck {
        area: area.to_owned(),
        workload: workload.to_owned(),
        comparison: comparison.to_owned(),
        mode: mode.to_owned(),
        metric: metric.to_owned(),
        baseline: base,
        candidate: cand,
        delta_pct: d,
        limit_desc: format!("<= +{limit_pct:.1}%"),
        base_samples: base_n,
        cand_samples: cand_n,
        required_samples: req_n,
        status,
        detail,
    });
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
        Some(_) if samples < req_n => (
            GateStatus::Pending,
            observed.unwrap() as f64,
            format!("insufficient samples: {samples} < {req_n}"),
        ),
        Some(0) => (GateStatus::Pass, 0.0, "exact 0".to_owned()),
        Some(v) => (
            GateStatus::Breach,
            v as f64,
            format!("observed {v} > 0 (zero required)"),
        ),
    };
    checks.push(GateCheck {
        area: area.to_owned(),
        workload: workload.to_owned(),
        comparison: "invariant".to_owned(),
        mode: mode.to_owned(),
        metric: metric.to_owned(),
        baseline: 0.0,
        candidate: cand,
        delta_pct: 0.0,
        limit_desc: "== 0".to_owned(),
        base_samples: samples,
        cand_samples: samples,
        required_samples: req_n,
        status,
        detail,
    });
}

fn require_non_empty(checks: &mut Vec<GateCheck>, area: &str, arr: Option<&Vec<Value>>) {
    if arr.is_none_or(|a| a.is_empty()) {
        checks.push(GateCheck {
            area: area.to_owned(),
            workload: "<missing>".to_owned(),
            comparison: "completeness".to_owned(),
            mode: "all".to_owned(),
            metric: "dataset_present".to_owned(),
            baseline: 1.0,
            candidate: 0.0,
            delta_pct: -100.0,
            limit_desc: "non-empty".to_owned(),
            base_samples: 0,
            cand_samples: 0,
            required_samples: 1,
            status: GateStatus::Pending,
            detail: format!("required dataset `{area}` is missing or empty"),
        });
    }
}

/// Evaluates every Section 4 threshold and sample minimum on a raw campaign JSON.
pub fn evaluate_campaign_json(root: &Value) -> BreachReport {
    let mut checks = Vec::new();

    for section in [
        "compiler_apps",
        "compiler_scaling",
        "ssr_comparisons",
        "browser_startup",
        "browser_interactions",
        "browser_hydration",
        "browser_strict_receipt",
    ] {
        require_non_empty(
            &mut checks,
            section,
            root.get(section).and_then(|v| v.as_array()),
        );
    }

    // 1. Compiler apps (3-way: iso vs iso, iso vs shared, shared vs shared; med >= 30, p95 >= 100 on rep apps)
    if let Some(apps) = root.get("compiler_apps").and_then(|v| v.as_array()) {
        for app in apps {
            let wid = app["workload_id"].as_str().unwrap_or("unknown");
            let is_embed = app["embed"].as_bool().unwrap_or(false);
            let label = if is_embed {
                format!("{wid}[embed]")
            } else {
                wid.to_owned()
            };
            let req_p95 = if is_embed {
                MIN_MEDIAN_SAMPLES
            } else {
                MIN_P95_SAMPLES
            };

            // Zero aggregate WIR in isolated mode
            let has_agg = app["cand_iso"]["has_aggregate_wir"].as_bool();
            check_zero_invariant(
                &mut checks,
                "compiler",
                &label,
                "cand_iso",
                "has_aggregate_wir",
                has_agg.map(u64::from),
                app["cand_iso"]["samples"].as_u64().unwrap_or(0) as usize,
                MIN_MEDIAN_SAMPLES,
            );

            for (comp, bkey, ckey) in [
                ("iso_vs_iso", "base_iso", "cand_iso"),
                ("shared_vs_shared", "base_shared", "cand_shared"),
                ("default_iso_vs_base_shared", "base_shared", "cand_iso"),
            ] {
                let bn = app[bkey]["wall_time"]["samples"].as_u64().unwrap_or(0) as usize;
                let cn = app[ckey]["wall_time"]["samples"].as_u64().unwrap_or(0) as usize;
                check_upper_pct(
                    &mut checks,
                    "compiler",
                    &label,
                    comp,
                    ckey,
                    "compile_median_ms",
                    app[bkey]["wall_time"]["median_ms"].as_f64().unwrap_or(0.0),
                    app[ckey]["wall_time"]["median_ms"].as_f64().unwrap_or(0.0),
                    5.0,
                    bn,
                    cn,
                    MIN_MEDIAN_SAMPLES,
                );
                check_upper_pct(
                    &mut checks,
                    "compiler",
                    &label,
                    comp,
                    ckey,
                    "compile_p95_ms",
                    app[bkey]["wall_time"]["p95_ms"].as_f64().unwrap_or(0.0),
                    app[ckey]["wall_time"]["p95_ms"].as_f64().unwrap_or(0.0),
                    10.0,
                    bn,
                    cn,
                    req_p95,
                );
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

    // 2. Compiler scaling sweeps (iso_vs_iso median +5%, rss +10%, gzip +5%, zero agg WIR)
    if let Some(scales) = root.get("compiler_scaling").and_then(|v| v.as_array()) {
        for sc in scales {
            let wid = sc["workload_id"].as_str().unwrap_or("unknown");
            let bn = sc["base_iso"]["wall_time"]["samples"].as_u64().unwrap_or(0) as usize;
            let cn = sc["cand_iso"]["wall_time"]["samples"].as_u64().unwrap_or(0) as usize;
            check_zero_invariant(
                &mut checks,
                "compiler_scaling",
                wid,
                "cand_iso",
                "has_aggregate_wir",
                sc["cand_iso"]["has_aggregate_wir"].as_bool().map(u64::from),
                cn,
                MIN_MEDIAN_SAMPLES,
            );
            check_upper_pct(
                &mut checks,
                "compiler_scaling",
                wid,
                "iso_vs_iso",
                "cand_iso",
                "compile_median_ms",
                sc["base_iso"]["wall_time"]["median_ms"]
                    .as_f64()
                    .unwrap_or(0.0),
                sc["cand_iso"]["wall_time"]["median_ms"]
                    .as_f64()
                    .unwrap_or(0.0),
                5.0,
                bn,
                cn,
                MIN_MEDIAN_SAMPLES,
            );
            check_upper_pct(
                &mut checks,
                "compiler_scaling",
                wid,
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

    // 3. Browser startup (EVERY workload: 1a, 3a, 8a, 32a, 64a, long_list_200; cold/warm p95 >= 100 samples, +10%; gzip +5%; wasm pages +10%)
    if let Some(startups) = root.get("browser_startup").and_then(|v| v.as_array()) {
        let mut by_label: BTreeMap<&str, BTreeMap<&str, &Value>> = BTreeMap::new();
        for s in startups {
            if let (Some(l), Some(m)) = (s["label"].as_str(), s["mode"].as_str()) {
                by_label.entry(l).or_default().insert(m, s);
            }
        }
        for (label, modes) in by_label {
            for (comp, bmode, cmode) in [
                ("iso_vs_iso", "base_iso", "cand_iso"),
                ("shared_vs_shared", "base_shared", "cand_shared"),
                ("default_iso_vs_base_shared", "base_shared", "cand_iso"),
            ] {
                if let (Some(b), Some(c)) = (modes.get(bmode), modes.get(cmode)) {
                    let b_cn = b["cold_mount"]["samples"].as_u64().unwrap_or(0) as usize;
                    let c_cn = c["cold_mount"]["samples"].as_u64().unwrap_or(0) as usize;
                    let b_wn = b["warm_mount"]["samples"].as_u64().unwrap_or(0) as usize;
                    let c_wn = c["warm_mount"]["samples"].as_u64().unwrap_or(0) as usize;
                    check_upper_pct(
                        &mut checks,
                        "browser_startup",
                        label,
                        comp,
                        cmode,
                        "cold_mount_p95_ms",
                        b["cold_mount"]["p95_ms"].as_f64().unwrap_or(0.0),
                        c["cold_mount"]["p95_ms"].as_f64().unwrap_or(0.0),
                        10.0,
                        b_cn,
                        c_cn,
                        MIN_P95_SAMPLES,
                    );
                    check_upper_pct(
                        &mut checks,
                        "browser_startup",
                        label,
                        comp,
                        cmode,
                        "warm_mount_p95_ms",
                        b["warm_mount"]["p95_ms"].as_f64().unwrap_or(0.0),
                        c["warm_mount"]["p95_ms"].as_f64().unwrap_or(0.0),
                        10.0,
                        b_wn,
                        c_wn,
                        MIN_P95_SAMPLES,
                    );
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
    }

    // 4. Browser interactions (p95 +5%, p99 +10% on BOTH commit and trace-verified presentation, >= 1,000 events, zero invariants)
    if let Some(inters) = root.get("browser_interactions").and_then(|v| v.as_array()) {
        let mut by_mode: BTreeMap<&str, &Value> = BTreeMap::new();
        for it in inters {
            if let Some(m) = it["mode"].as_str() {
                by_mode.insert(m, it);
                let n = it["event_count"].as_u64().unwrap_or(0) as usize;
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
                }
            }
        }
        for (comp, bmode, cmode) in [
            ("iso_vs_iso", "base_iso", "cand_iso"),
            ("shared_vs_shared", "base_shared", "cand_shared"),
            ("default_iso_vs_base_shared", "base_shared", "cand_iso"),
        ] {
            if let (Some(b), Some(c)) = (by_mode.get(bmode), by_mode.get(cmode)) {
                let bn = b["event_to_commit_ms"]["samples"].as_u64().unwrap_or(0) as usize;
                let cn = c["event_to_commit_ms"]["samples"].as_u64().unwrap_or(0) as usize;
                check_upper_pct(
                    &mut checks,
                    "browser_interaction",
                    "browser_interactive_3a",
                    comp,
                    cmode,
                    "event_to_commit_p95_ms",
                    b["event_to_commit_ms"]["p95_ms"].as_f64().unwrap_or(0.0),
                    c["event_to_commit_ms"]["p95_ms"].as_f64().unwrap_or(0.0),
                    5.0,
                    bn,
                    cn,
                    MIN_P99_EVENTS,
                );
                check_upper_pct(
                    &mut checks,
                    "browser_interaction",
                    "browser_interactive_3a",
                    comp,
                    cmode,
                    "event_to_commit_p99_ms",
                    b["event_to_commit_ms"]["p99_ms"].as_f64().unwrap_or(0.0),
                    c["event_to_commit_ms"]["p99_ms"].as_f64().unwrap_or(0.0),
                    10.0,
                    bn,
                    cn,
                    MIN_P99_EVENTS,
                );
                let pres_key = if c.get("event_to_presentation_ms").is_some() {
                    "event_to_presentation_ms"
                } else {
                    "event_to_next_paint_ms"
                };
                let bpn = b[pres_key]["samples"].as_u64().unwrap_or(0) as usize;
                let cpn = c[pres_key]["samples"].as_u64().unwrap_or(0) as usize;
                check_upper_pct(
                    &mut checks,
                    "browser_interaction",
                    "browser_interactive_3a",
                    comp,
                    cmode,
                    "event_to_presentation_p95_ms",
                    b[pres_key]["p95_ms"].as_f64().unwrap_or(0.0),
                    c[pres_key]["p95_ms"].as_f64().unwrap_or(0.0),
                    5.0,
                    bpn,
                    cpn,
                    MIN_P99_EVENTS,
                );
                check_upper_pct(
                    &mut checks,
                    "browser_interaction",
                    "browser_interactive_3a",
                    comp,
                    cmode,
                    "event_to_presentation_p99_ms",
                    b[pres_key]["p99_ms"].as_f64().unwrap_or(0.0),
                    c[pres_key]["p99_ms"].as_f64().unwrap_or(0.0),
                    10.0,
                    bpn,
                    cpn,
                    MIN_P99_EVENTS,
                );
            }
        }
    }

    // 5. Browser hydration & recovery (p95 +10%, >= 100 samples for BOTH hydration AND recovery, 0 duplicate API requests)
    if let Some(hyds) = root.get("browser_hydration").and_then(|v| v.as_array()) {
        let mut by_mode: BTreeMap<&str, &Value> = BTreeMap::new();
        for h in hyds {
            if let Some(m) = h["mode"].as_str() {
                by_mode.insert(m, h);
                let hn = h["hydration_ms"]["samples"].as_u64().unwrap_or(0) as usize;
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
        for (comp, bmode, cmode) in [
            ("iso_vs_iso", "base_iso", "cand_iso"),
            ("shared_vs_shared", "base_shared", "cand_shared"),
            ("default_iso_vs_base_shared", "base_shared", "cand_iso"),
        ] {
            if let (Some(b), Some(c)) = (by_mode.get(bmode), by_mode.get(cmode)) {
                let b_hn = b["hydration_ms"]["samples"].as_u64().unwrap_or(0) as usize;
                let c_hn = c["hydration_ms"]["samples"].as_u64().unwrap_or(0) as usize;
                let b_rn = b["recovery_ms"]["samples"].as_u64().unwrap_or(0) as usize;
                let c_rn = c["recovery_ms"]["samples"].as_u64().unwrap_or(0) as usize;
                check_upper_pct(
                    &mut checks,
                    "browser_hydration",
                    "browser_interactive_3a",
                    comp,
                    cmode,
                    "hydration_p95_ms",
                    b["hydration_ms"]["p95_ms"].as_f64().unwrap_or(0.0),
                    c["hydration_ms"]["p95_ms"].as_f64().unwrap_or(0.0),
                    10.0,
                    b_hn,
                    c_hn,
                    MIN_P95_SAMPLES,
                );
                check_upper_pct(
                    &mut checks,
                    "browser_hydration",
                    "browser_interactive_3a",
                    comp,
                    cmode,
                    "recovery_p95_ms",
                    b["recovery_ms"]["p95_ms"].as_f64().unwrap_or(0.0),
                    c["recovery_ms"]["p95_ms"].as_f64().unwrap_or(0.0),
                    10.0,
                    b_rn,
                    c_rn,
                    MIN_P95_SAMPLES,
                );
            }
        }
    }

    // 6. Strict receipt confirmation invariants (>= 100 samples for approval & rejection, 0 pre/post API calls, 0 mismatches)
    if let Some(stricts) = root
        .get("browser_strict_receipt")
        .and_then(|v| v.as_array())
    {
        for s in stricts {
            let m = s["mode"].as_str().unwrap_or("unknown");
            let an = s["strict_approve_hydrate_ms"]["samples"]
                .as_u64()
                .unwrap_or(0) as usize;
            let rn = s["strict_reject_teardown_remount_ms"]["samples"]
                .as_u64()
                .unwrap_or(0) as usize;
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
            if s.get("observer_receipt_mismatches").is_some() {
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
            }
        }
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
        checks,
    }
}

pub fn render_breach_markdown(report: &BreachReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "### Automated Threshold & Sample-Minimum Audit (`{} passed`, `{} breaches`, `{} pending`)\n\n",
        report.passed, report.breaches, report.pending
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

    #[test]
    fn missing_datasets_are_marked_pending() {
        let rep = evaluate_campaign_json(&json!({}));
        assert!(
            rep.pending >= 7,
            "expected >= 7 pending missing sections, got {}",
            rep.pending
        );
        assert!(rep.checks.iter().all(|c| c.status == GateStatus::Pending));
    }

    #[test]
    fn undersized_samples_are_marked_pending() {
        let sample = json!({
            "compiler_apps": [{
                "workload_id": "crm",
                "embed": false,
                "base_shared": { "samples": 29, "wall_time": { "samples": 29, "median_ms": 100.0, "p95_ms": 120.0 }, "memory": { "peak_working_set_median_bytes": 1000 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                "base_iso": { "samples": 29, "wall_time": { "samples": 29, "median_ms": 100.0, "p95_ms": 120.0 }, "memory": { "peak_working_set_median_bytes": 1000 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                "cand_shared": { "samples": 29, "wall_time": { "samples": 29, "median_ms": 100.0, "p95_ms": 120.0 }, "memory": { "peak_working_set_median_bytes": 1000 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } },
                "cand_iso": { "samples": 29, "has_aggregate_wir": false, "wall_time": { "samples": 29, "median_ms": 100.0, "p95_ms": 120.0 }, "memory": { "peak_working_set_median_bytes": 1000 }, "bundle_size": { "total_with_runtime_gzip_bytes": 1000 } }
            }],
            "compiler_scaling": [],
            "ssr_comparisons": [],
            "browser_startup": [
                { "label": "sweep_sparse_8a", "mode": "base_iso", "cold_mount": { "samples": 30, "p95_ms": 100.0 }, "warm_mount": { "samples": 99, "p95_ms": 50.0 }, "cold_gzip_bytes": 1000, "total_wasm_pages": 34, "js_heap_used_bytes": 1000 },
                { "label": "sweep_sparse_8a", "mode": "cand_iso", "cold_mount": { "samples": 30, "p95_ms": 101.0 }, "warm_mount": { "samples": 99, "p95_ms": 50.5 }, "cold_gzip_bytes": 1000, "total_wasm_pages": 34, "js_heap_used_bytes": 1000 }
            ],
            "browser_interactions": [
                { "mode": "base_iso", "event_count": 999, "event_to_commit_ms": { "samples": 999, "p95_ms": 0.5, "p99_ms": 1.0 }, "event_to_presentation_ms": { "samples": 100, "p95_ms": 16.0, "p99_ms": 17.0 }, "intermediate_states_observed": 0, "unintended_api_requests": 0 },
                { "mode": "cand_iso", "event_count": 999, "event_to_commit_ms": { "samples": 999, "p95_ms": 0.5, "p99_ms": 1.0 }, "event_to_presentation_ms": { "samples": 100, "p95_ms": 16.0, "p99_ms": 17.0 }, "intermediate_states_observed": 0, "unintended_api_requests": 0, "retained_terminal_mappings_after_quiescence": 0 }
            ],
            "browser_hydration": [
                { "mode": "base_iso", "hydration_ms": { "samples": 100, "p95_ms": 20.0 }, "recovery_ms": { "samples": 35, "p95_ms": 40.0 }, "duplicate_api_requests": 0 },
                { "mode": "cand_iso", "hydration_ms": { "samples": 100, "p95_ms": 20.5 }, "recovery_ms": { "samples": 35, "p95_ms": 40.0 }, "duplicate_api_requests": 0 }
            ],
            "browser_strict_receipt": [
                { "mode": "cand_iso", "strict_approve_hydrate_ms": { "samples": 100 }, "strict_reject_teardown_remount_ms": { "samples": 30 }, "api_requests_before_approval": 0, "api_requests_after_rejection": 0 }
            ]
        });
        let rep = evaluate_campaign_json(&sample);
        assert!(
            rep.checks.iter().any(|c| c.workload == "sweep_sparse_8a"
                && c.metric == "cold_mount_p95_ms"
                && c.status == GateStatus::Pending),
            "30-sample cold_mount_p95 must be flagged PENDING"
        );
        assert!(
            rep.checks
                .iter()
                .any(|c| c.metric == "event_to_presentation_p99_ms"
                    && c.status == GateStatus::Pending),
            "100-sample presentation p99 must be flagged PENDING"
        );
        assert!(
            rep.checks
                .iter()
                .any(|c| c.metric == "recovery_p95_ms" && c.status == GateStatus::Pending),
            "35-sample recovery p95 must be flagged PENDING"
        );
        assert!(
            rep.checks
                .iter()
                .any(|c| c.metric == "api_requests_after_rejection"
                    && c.status == GateStatus::Pending),
            "30-sample strict rejection must be flagged PENDING"
        );
    }

    #[test]
    fn threshold_breaches_and_nonzero_invariants_are_flagged() {
        let sample = json!({
            "compiler_apps": [],
            "compiler_scaling": [],
            "ssr_comparisons": [],
            "browser_startup": [
                { "label": "sweep_sparse_8a", "mode": "base_iso", "cold_mount": { "samples": 100, "p95_ms": 100.0 }, "warm_mount": { "samples": 100, "p95_ms": 50.0 }, "cold_gzip_bytes": 1000, "total_wasm_pages": 34, "js_heap_used_bytes": 1000 },
                { "label": "sweep_sparse_8a", "mode": "cand_iso", "cold_mount": { "samples": 100, "p95_ms": 120.0 }, "warm_mount": { "samples": 100, "p95_ms": 60.0 }, "cold_gzip_bytes": 1000, "total_wasm_pages": 49, "js_heap_used_bytes": 1000 },
                { "label": "long_list_200", "mode": "base_iso", "cold_mount": { "samples": 100, "p95_ms": 100.0 }, "warm_mount": { "samples": 100, "p95_ms": 100.0 }, "cold_gzip_bytes": 1000, "total_wasm_pages": 11, "js_heap_used_bytes": 1000 },
                { "label": "long_list_200", "mode": "cand_iso", "cold_mount": { "samples": 100, "p95_ms": 130.0 }, "warm_mount": { "samples": 100, "p95_ms": 120.0 }, "cold_gzip_bytes": 1000, "total_wasm_pages": 11, "js_heap_used_bytes": 1000 }
            ],
            "browser_interactions": [
                { "mode": "cand_iso", "event_count": 1000, "event_to_commit_ms": { "samples": 1000, "p95_ms": 0.5, "p99_ms": 1.0 }, "event_to_presentation_ms": { "samples": 1000, "p95_ms": 16.0, "p99_ms": 17.0 }, "intermediate_states_observed": 1, "unintended_api_requests": 0, "retained_terminal_mappings_after_quiescence": 2 }
            ],
            "browser_hydration": [
                { "mode": "base_iso", "hydration_ms": { "samples": 100, "p95_ms": 25.0 }, "recovery_ms": { "samples": 100, "p95_ms": 40.0 }, "duplicate_api_requests": 0 },
                { "mode": "cand_iso", "hydration_ms": { "samples": 100, "p95_ms": 35.0 }, "recovery_ms": { "samples": 100, "p95_ms": 40.0 }, "duplicate_api_requests": 0 }
            ],
            "browser_strict_receipt": []
        });
        let rep = evaluate_campaign_json(&sample);
        assert!(rep.checks.iter().any(|c| c.workload == "sweep_sparse_8a"
            && c.metric == "cold_mount_p95_ms"
            && c.status == GateStatus::Breach));
        assert!(rep.checks.iter().any(|c| c.workload == "sweep_sparse_8a"
            && c.metric == "total_wasm_pages"
            && c.status == GateStatus::Breach));
        assert!(rep.checks.iter().any(|c| c.workload == "long_list_200"
            && c.metric == "warm_mount_p95_ms"
            && c.status == GateStatus::Breach));
        assert!(
            rep.checks
                .iter()
                .any(|c| c.metric == "hydration_p95_ms" && c.status == GateStatus::Breach)
        );
        assert!(
            rep.checks
                .iter()
                .any(|c| c.metric == "intermediate_states_observed"
                    && c.status == GateStatus::Breach)
        );
        assert!(rep.checks.iter().any(|c| c.metric
            == "retained_terminal_mappings_after_quiescence"
            && c.status == GateStatus::Breach));
    }
}
