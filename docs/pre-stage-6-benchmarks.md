# Pre-Stage 6 Comparative Benchmarks (`feat/pre-stage6-dom-freeze` vs `b88ebac`)

> **Scope & Claim Hygiene**: All measurements below are C1 engineering
> benchmark evidence collected in real headless Chromium (V8) against release
> WASM builds (`--release`) of `actor_wasm_runtime.wasm`,
> `fetch_broker_wasm.wasm`, and `doc_markdown_v1.wasm`. They compare Pre-Stage 6
> remediation HEAD against baseline commit `b88ebac` (merge of PR #33). No
> formal performance guarantee or production SLA claim follows from these local
> measurements.

## Reproducing

Run the comparative harness (`crates/wodget-ssr/tests/pre_stage6_bench.rs`) with
`WODGET_BASELINE_DIR` pointing at a temporary detached worktree of `b88ebac`
whose release WASM runtimes and `wodget` CLI have been built:

```powershell
$env:WODGET_BASELINE_DIR = '<path-to-b88ebac-worktree>'
cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml `
  --test pre_stage6_bench -- --ignored --test-threads=1 --nocapture
```

And run the standalone CI-gated `broker_validate_frame` release-WASM check:

```powershell
cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml `
  --test pre_stage6_browser cdp_benchmark_broker_validate_frame_release_wasm `
  -- --ignored --test-threads=1 --nocapture
```

## Comparative Summary (All 7 Reviewer Workloads)

| # | Workload | Metric | Baseline (`b88ebac`) | Pre-Stage 6 HEAD | Delta / Notes |
|---|---|---|---|---|---|
| 1a | **Ordinary patches — `broker_validate_frame` (isolated release WASM)** | 10 / 100 / 1,000 ops (mean µs) | N/A (unvalidated) | **4.3–6.5 µs / 24.3–36.3 µs / 265–305 µs** | CI thresholds `< 1 / 2 / 5 ms`; `OP_SET_TEXT` p50/p95 `<= 100 / 200 µs` at 1,000 ops |
| 1b | **Ordinary patches — end-to-end click → DOM commit** | 10 / 100 / 1,000 text patches (p50 / p95 ms) | `0.1/0.2` · `0.4/0.5` · `2.7/3.4` ms | **`0.1/0.3` · `0.4/0.5` · `3.2/3.5` ms** | `+0.0 ms` at 10–100 patches; `+0.5 ms` p50 (`+0.1 ms` p95) at 1,000 patches |
| 2 | **Initial mounting (1k / 10k / 50k nodes)** | Mount p50 (ms) · Peak Actor / Broker KiB | 1k: `12.0 ms` (`1728 / 1152`)<br>10k: `26.4 ms` (`6784 / 1152`)<br>50k: `107.8 ms` (`26560 / 1152`) | **1k: `18.9 ms` (`1664 / 1280`)**<br>**10k: `59.5 ms` (`6592 / 3200`)**<br>**50k: `231.3 ms` (`27136 / 11712`)** | Full WFRM node-ownership tracking for 50,255 DOM nodes (`~210 B/node` in broker table, well under `131,072` cap) |
| 3 | **Keyed-list insert / reverse / remove (100 / 500 / 2,000 items)** | Event-to-patch p50 (ms: Ins / Rev / Rem) | 100: `0.3 / 0.4 / 0.5`<br>500: `1.2 / 1.7 / 2.1`<br>2k: `4.6 / 6.9 / 9.1` | **100: `0.3 / 0.4 / 0.5`**<br>**500: `1.1 / 1.9 / 2.0`**<br>**2k: `4.8 / 8.3 / 8.6`** | Linear scaling, near-parity with `b88ebac` across all sizes |
| 4 | **Repeated subtree replacement (50 cycles = 100 toggles; elements + listeners + host view)** | Retained `nodes / listeners / hostViews` (On → Off) · Actor / Broker KiB | No recursive descendant cleanup (`domEls: 9 → 4`, `1152 / 1152 KiB`, `7.4 ms`) | **Before = After: `12/3/1` (On), `6/1/0` (Off); `1152 / 1088 KiB` (`9.1 ms`)** | **Zero leaks** across nodes, listeners, host views, and broker memory |
| 5 | **SSR adoption (1 / 8 / 32 / 64 per-actor isolated actors)** | Hydration p50 (ms) · Peak Actor / Broker KiB | 1: `6.7 ms` (`1152 / 1152`)<br>8: `11.7 ms` (`9216 / 1152`)<br>32: `32.7 ms` (`36864 / 1152`)<br>64: `62.5 ms` (`73728 / 1152`) | **1: `13.0 ms` (`1152 / 1088`)**<br>**8: `12.2 ms` (`9216 / 1088`)**<br>**32: `41.9 ms` (`36864 / 1152`)**<br>**64: `69.1 ms` (`73728 / 1152`)** | `+6.6 ms` (`+10.6%`) across 64 actors with **identical peak WASM memory** (`100%` hydrated) |
| 6 | **Repeated host-view updates with large grant tables (64 / 256 grants, 5,000 admissions)** | Cost (µs/op) · Bytes serialized per op | Serialized (`broker_admit_host_op`):<br>64g: `3.98 µs`, `1,565 B/op`<br>256g: `14.22 µs`, `6,173 B/op` | **Cached (`broker_admit_host_op_cached`):**<br>**64g: `0.18 µs`, `0 B/op` (`22.1×`)**<br>**256g: `0.08 µs`, `0 B/op` (`177.8×`)** | Zero per-op grant serialization; **22×–178× faster** host admission |
| 7 | **Document typing & undo (100 edits + 20 undos on 32-section ~10 KiB Markdown doc)** | Type p50/p95 · Undo p50 · Undo bytes · Actor WASM KiB | Type `1.0 / 1.5 ms` · Undo `2.0 ms`<br>Unbounded 64 snapshots · `12,864 KiB` actor mem | **Type `1.0 / 1.4 ms` · Undo `< 0.1 ms`**<br>**`36,632 B` (64 deltas, `<= 256 KiB` cap) · `1,792 KiB` actor mem** | **86% lower actor WASM memory** (`1.75 MiB` vs `12.56 MiB`) and strictly bounded `<= 256 KiB` undo history |

## Runtime Binary Sizes (`--release`)

| Artifact | Target | Size |
|---|---|---|
| `fetch_broker_wasm.wasm` | `wasm32-unknown-unknown` | `222,736 B` |
| `fetch_broker_wasm.wasm` | `wasm32-wasip1` | `244,138 B` |
| `actor_wasm_runtime.wasm` | `wasm32-unknown-unknown` | `648,642 B` |
| `actor_wasm_runtime.wasm` | `wasm32-wasip1` | `678,939 B` |
| `doc_markdown_v1.wasm` | `wasm32-unknown-unknown` | `100,263 B` |
