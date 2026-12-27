# Reproducing the Phase 4.5 Benchmark Campaign from Clean Worktrees

This harness requires **zero privately prebuilt binaries**. Both the historical baseline (`d014ef1`) and the candidate (`HEAD`) are built deterministically with identical crate working directories, target triples, feature flags, Cargo linker configs (`-zstack-size=65536` for `fetch-broker-wasm`, `-zstack-size=131072` for `actor-wasm-runtime`), locked dependencies, and release profiles.

## 1. Build the benchmark orchestrator

```powershell
cargo build --locked --release --manifest-path harnesses/phase-4-5-bench/Cargo.toml --bin phase-4-5-bench
```

## 2. Deterministically build both baseline (`d014ef1`) and candidate (`HEAD`) artifacts from clean worktrees

```powershell
.\harnesses\phase-4-5-bench\target\release\phase-4-5-bench.exe build-artifacts `
  --repo . `
  --base-rev d014ef1 `
  --out target/phase-4-5-repro
```

This creates a detached clean git worktree for `d014ef1` under `target/phase-4-5-repro/worktree-d014ef1`, builds:
- `wodget` CLI (`cargo build --locked --release --bin wodget`, CWD = worktree root)
- `wodget-wasm.wasm` (`cargo build --locked --release --target wasm32-unknown-unknown`, CWD = `crates/wodget-wasm`)
- `fetch_broker_wasm.wasm` (`cargo build --locked --release --target wasm32-wasip1`, CWD = `crates/fetch-broker-wasm` -> picks up `.cargo/config.toml` `-zstack-size=65536`, verified declared `2` pages)
- `actor_wasm_runtime_core.wasm` (`cargo build --locked --release --target wasm32-wasip1 --no-default-features`, CWD = `crates/actor-wasm-runtime` -> picks up `.cargo/config.toml` `-zstack-size=131072`, verified declared `3` pages)
- `actor_wasm_runtime.wasm` (`cargo build --locked --release --target wasm32-wasip1`, CWD = `crates/actor-wasm-runtime` -> picks up `.cargo/config.toml` `-zstack-size=131072`, verified declared `3` pages)
- `iso_runner_base` (generated from `historical-runner/Cargo.toml.template` + `historical-runner/src/main.rs` + `d014ef1/crates/wodget-ssr/Cargo.lock` + `d014ef1/rust-toolchain.toml`, built with `--locked --release`)
- `iso-runner-cand` (`cargo build --locked --release --manifest-path harnesses/phase-4-5-bench/Cargo.toml --bin iso-runner-cand`)

and writes `target/phase-4-5-repro/build-manifest.json` with exact git revisions, CWDs, linker settings, declared WASM memory pages, and SHA-256 digests.

## 3. Run the full paired campaign

```powershell
.\harnesses\phase-4-5-bench\target\release\phase-4-5-bench.exe run `
  --repo . `
  --base-dir target/phase-4-5-repro/baseline-d014ef1 `
  --cand-dir target/phase-4-5-repro/candidate `
  --out-dir target/phase-4-5-repro/results `
  --base-rev d014ef1 `
  --cand-rev <HEAD-sha> `
  --median-runs 30 `
  --p95-runs 100 `
  --interact-events 1000
```

## 4. Validate sample minimums and regenerate report tables & breach summary

```powershell
.\harnesses\phase-4-5-bench\target\release\phase-4-5-bench.exe report `
  --input target/phase-4-5-repro/results/phase-4-5-raw-samples.json `
  --out-summary target/phase-4-5-repro/results/breach-summary.json `
  --out-tables target/phase-4-5-repro/results/generated-tables.md
```
