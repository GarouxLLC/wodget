# `fetch-broker-wasm`

Zero-dependency WebAssembly C-ABI security broker wrapping the **unmodified**
Verus-verified [`crates/fetch-boundary-checked`](../fetch-boundary-checked) crate.

All wire decoding, session trace management, and calls into
`fetch_boundary_checked::{effect_plan, authority, dispatch, mediation}` live in
`#[forbid(unsafe_code)]` Rust modules (`src/wire.rs`, `src/broker.rs`). Only the
thin `extern "C"` export shims in `src/lib.rs` use `#[unsafe(no_mangle)]`.

## Build

Using the repository-pinned Rust `1.99.1` toolchain (matching `crates/wodget-wasm`):

```text
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/fetch-broker-wasm/Cargo.toml
```

Artifact:
`crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm`

If `wasm32-unknown-unknown` is installed in your Rust toolchain, the exact same
crate compiles with zero WASM imports:

```text
cargo build --locked --release --target wasm32-unknown-unknown --manifest-path crates/fetch-broker-wasm/Cargo.toml
```

Native unit tests:

```text
cargo test --locked --manifest-path crates/fetch-broker-wasm/Cargo.toml
```

## Measured `.wasm` Size (`--release`, `opt-level = "z"`, LTO, stripped)

| Target | Raw Bytes | Gzip Bytes | Imports | Exports |
| --- | ---: | ---: | ---: | ---: |
| `wasm32-wasip1` (Rust `1.99.1`, repo-pinned) | 65,078 B (63.6 KiB) | 24,749 B (24.2 KiB) | 4 WASI stubs (`environ_get`, `environ_sizes_get`, `fd_write`, `proc_exit`) | 13 (`memory` + 12 `broker_*`) |
| `wasm32-unknown-unknown` (`+stable --ignore-rust-version`) | 42,725 B (41.7 KiB) | 15,973 B (15.6 KiB) | 0 | 13 (`memory` + 12 `broker_*`) |

## ABI Overview (v1)

- `broker_abi_version() -> u32` (returns `1`)
- `broker_input_ptr(len: u32) -> usize` (linear memory offset on `wasm32`; `0` if `len > 1 MiB`)
- `broker_output_ptr() -> usize`
- `broker_output_len() -> u32`
- `broker_frame_count() -> u32`
- `broker_reset() -> i32`
- `broker_init(len: u32) -> i32`
- `broker_check_plan(len: u32) -> i32` (`effect_plan::check_plan`: `0=Accepted`, `1=Denied`, `2=Incomplete`, `<0=error`)
- `broker_step(len: u32) -> i32` (advances verified `O(1)` `mediation::Machine::step` by one `Frame`, encodes `Observation` to output buffer, returns tag `0..=9` or `<0=error`)
- `broker_check_data(len: u32) -> i32` (`authority::check_data`: `1=ok`, `0=denied`, `<0=error`)
- `broker_admit_dispatch(len: u32) -> i32` (`dispatch::admit_dispatch`: `1=ok`, `0=denied`, `<0=error`)
- `broker_execute_trace(len: u32) -> i32` (stateless `mediation::execute` over trace: returns observation count or `<0=error`)

Every `broker_step` advances the Verus-verified `O(1)` incremental
`fetch_boundary_checked::mediation::Machine` (whose `Ghost<Seq<Observation>>`
history requires zero runtime replay or history vector growth), so the verified
`FM-01..03` properties apply directly to each browser transition.
