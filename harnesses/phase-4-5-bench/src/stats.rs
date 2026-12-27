use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeStats {
    pub samples: usize,
    pub min_ms: f64,
    pub median_ms: f64,
    pub mean_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub stdev_ms: f64,
    pub iqr_ms: f64,
    #[serde(default)]
    pub raw_samples: Vec<f64>,
    #[serde(default)]
    pub pair_ids: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryStats {
    pub samples: usize,
    pub peak_working_set_median_bytes: u64,
    pub peak_working_set_max_bytes: u64,
    pub peak_working_set_median_mib: f64,
    pub peak_working_set_max_mib: f64,
    pub peak_pagefile_median_bytes: u64,
    pub peak_pagefile_max_bytes: u64,
    pub peak_pagefile_median_mib: f64,
    pub peak_pagefile_max_mib: f64,
    #[serde(default)]
    pub raw_working_set_bytes: Vec<u64>,
    #[serde(default)]
    pub raw_pagefile_bytes: Vec<u64>,
}

pub fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let idx = p * (sorted.len() - 1) as f64;
    let lo = idx.floor() as usize;
    let hi = idx.ceil() as usize;
    let frac = idx - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

pub fn summarize_times(values: &[f64]) -> TimeStats {
    let pair_ids: Vec<usize> = (0..values.len()).collect();
    summarize_times_paired(values, &pair_ids)
}

pub fn summarize_times_paired(values: &[f64], pair_ids: &[usize]) -> TimeStats {
    if values.is_empty() {
        return TimeStats {
            samples: 0,
            min_ms: 0.0,
            median_ms: 0.0,
            mean_ms: 0.0,
            p95_ms: 0.0,
            p99_ms: 0.0,
            max_ms: 0.0,
            stdev_ms: 0.0,
            iqr_ms: 0.0,
            raw_samples: Vec::new(),
            pair_ids: Vec::new(),
        };
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len() as f64;
    let mean = sorted.iter().sum::<f64>() / n;
    let var = if sorted.len() > 1 {
        sorted.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)
    } else {
        0.0
    };
    let q25 = percentile_sorted(&sorted, 0.25);
    let q75 = percentile_sorted(&sorted, 0.75);
    TimeStats {
        samples: sorted.len(),
        min_ms: round3(sorted[0]),
        median_ms: round3(percentile_sorted(&sorted, 0.50)),
        mean_ms: round3(mean),
        p95_ms: round3(percentile_sorted(&sorted, 0.95)),
        p99_ms: round3(percentile_sorted(&sorted, 0.99)),
        max_ms: round3(*sorted.last().unwrap()),
        stdev_ms: round3(var.sqrt()),
        iqr_ms: round3(q75 - q25),
        raw_samples: values.iter().map(|&v| round3(v)).collect(),
        pair_ids: pair_ids.to_vec(),
    }
}

pub fn summarize_memory(ws: &[u64], pf: &[u64]) -> MemoryStats {
    let median_u64 = |vals: &[u64]| -> u64 {
        if vals.is_empty() {
            return 0;
        }
        let mut s = vals.to_vec();
        s.sort_unstable();
        let mid = s.len() / 2;
        if s.len() % 2 == 1 {
            s[mid]
        } else {
            ((s[mid - 1] as u128 + s[mid] as u128) / 2) as u64
        }
    };
    let to_mib = |b: u64| round3(b as f64 / (1024.0 * 1024.0));
    let ws_med = median_u64(ws);
    let ws_max = ws.iter().copied().max().unwrap_or(0);
    let pf_med = median_u64(pf);
    let pf_max = pf.iter().copied().max().unwrap_or(0);
    MemoryStats {
        samples: ws.len(),
        peak_working_set_median_bytes: ws_med,
        peak_working_set_max_bytes: ws_max,
        peak_working_set_median_mib: to_mib(ws_med),
        peak_working_set_max_mib: to_mib(ws_max),
        peak_pagefile_median_bytes: pf_med,
        peak_pagefile_max_bytes: pf_max,
        peak_pagefile_median_mib: to_mib(pf_med),
        peak_pagefile_max_mib: to_mib(pf_max),
        raw_working_set_bytes: ws.to_vec(),
        raw_pagefile_bytes: pf.to_vec(),
    }
}

pub fn pct_delta(candidate: f64, baseline: f64) -> f64 {
    if baseline.abs() < 1e-9 {
        0.0
    } else {
        round3(((candidate - baseline) / baseline) * 100.0)
    }
}
