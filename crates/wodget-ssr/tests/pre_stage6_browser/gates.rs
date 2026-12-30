//! Compare matched measurements outside the timed region. Normal runs
//! collect every case. The promotion run also fails on any missed limit.
#[derive(Default)]
pub(super) struct Gates {
    failures: Vec<String>,
}

impl Gates {
    fn check(&mut self, name: &str, metric: &str, [base, staged]: [f64; 2], percent: u32) {
        assert!(
            base.is_finite() && base > 0.0 && staged.is_finite() && staged > 0.0,
            "invalid sample {name} {metric}: {base}, {staged}"
        );
        let passed = staged * 100.0 <= base * f64::from(100 + percent);
        let delta = 100.0 * (staged / base - 1.0);
        let status = if passed { "pass" } else { "miss" };
        let line =
            format!("{name} {metric} {base:.3} -> {staged:.3} ({delta:+.2}%, limit +{percent}%)");
        println!("6C gate {status} {line}");
        if !passed {
            self.failures.push(line);
        }
    }

    pub(super) fn compiler(&mut self, name: &str, runs: &[Vec<u128>; 2]) {
        assert!(runs.iter().all(|v| v.len() == 100 && v.is_sorted()));
        self.check(
            name,
            "compiler median us",
            runs.each_ref().map(|v| v[49] as f64),
            5,
        );
        self.check(
            name,
            "compiler p95 us",
            runs.each_ref().map(|v| v[94] as f64),
            10,
        );
    }

    pub(super) fn cold(&mut self, name: &str, bytes: [u64; 2]) {
        self.check(name, "cold gzip bytes", bytes.map(|v| v as f64), 5);
    }

    pub(super) fn memory(&mut self, name: &str, bytes: [u64; 2]) {
        self.check(name, "peak WASM bytes", bytes.map(|v| v as f64), 10);
    }

    pub(super) fn mount(&mut self, name: &str, sorted: &[Vec<f64>; 2]) {
        assert!(sorted.iter().all(|v| v.len() == 100 && v.is_sorted()));
        self.check(name, "mount p95 ms", sorted.each_ref().map(|v| v[94]), 10);
    }

    pub(super) fn interaction(&mut self, name: &str, sorted: &[Vec<f64>; 2]) {
        assert!(sorted.iter().all(|v| v.len() == 1000 && v.is_sorted()));
        self.tails(
            name,
            sorted.each_ref().map(|v| v[949]),
            sorted.each_ref().map(|v| v[989]),
        );
    }

    pub(super) fn tails(&mut self, name: &str, p95: [f64; 2], p99: [f64; 2]) {
        self.check(name, "interaction p95", p95, 5);
        self.check(name, "interaction p99", p99, 10);
    }

    pub(super) fn finish(self) {
        if std::env::var_os("WODGET_ENFORCE_6C_GATES").is_some() {
            assert!(
                self.failures.is_empty(),
                "6C promotion blocked\n{}",
                self.failures.join("\n")
            );
        }
    }
}

#[test]
fn boundaries_are_inclusive_and_each_tail_is_independent() {
    let mut gates = Gates::default();
    gates.tails("edge", [100., 105.], [100., 110.]);
    gates.cold("edge", [100, 105]);
    gates.memory("edge", [100, 110]);
    assert!(gates.failures.is_empty());
    gates.tails("slow p95", [100., 105.1], [100., 110.]);
    gates.tails("slow p99", [100., 90.], [100., 110.1]);
    gates.cold("larger", [100, 106]);
    gates.memory("page", [9 * 65536, 10 * 65536]);
    assert_eq!(gates.failures.len(), 4);
}
