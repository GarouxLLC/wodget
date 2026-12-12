# `actor-wasm-runtime`

Zero-dependency standalone WebAssembly runtime for compiled Wodget actors.

## Architecture (Two-WASM-Module Microkernel)

- **`actor_wasm_runtime.wasm`** (this crate): Executes compiled Wodget actors (`WIR1` binary IR) entirely inside WASM linear memory — state, derived values, shared `$fn` pure functions, resumable `Await` action continuations, resource queries/families/cursors/invalidations, drag-and-drop `interaction` admission, and keyed Virtual-DOM diffing. It has **zero DOM, fetch, or window imports**.
- **`fetch_broker_wasm.wasm`** (separate Verus-verified `O(1)` security monitor): Mediates every `EffectIntent::Fetch` emitted by `actor_wasm_runtime.wasm` before any browser `fetch()` runs.
- **Thin JS DOM Shell**: Applies binary `PatchOp` commands to real DOM nodes, forwards DOM events synchronously with declarative `preventDefault`/`stopPropagation` policy bits, and hands `EffectIntent::Fetch` intents to `fetch_broker_wasm.wasm`.

## Core Modules (`#[forbid(unsafe_code)]`)

- `src/value.rs`: Bounded runtime `Value`, scalar normalization (`Text`, `Integer`, `Decimal`, `Date`, `Instant`, `Uuid`, `Enum`, `Json`), deep equality, and panic-free RFC 8259 JSON parser/serializer.
- `src/ir_bin.rs`: Panic-free bounded `WIR1` binary IR decoder/encoder (`pub mod encode`), event/response wire codecs, and `WFRM` response frame codec.
- `src/vm.rs`: Expression evaluator, cached derived values, `$fn` calls, resumable `Await` continuation stack, action concurrency (`drop`/`latest`/`queue`/`parallel`), and resource family/cursor/invalidation engine.
- `src/vdom.rs`: Keyed Virtual-DOM differ emitting minimal binary `PatchOp` commands (`0x00..=0x0C`) with in-place listener updates and trusted WASM-resident drag endpoints.
- `src/runtime.rs`: Linear-memory session host combining `Vm` + `VdomEngine`.
- `src/lib.rs`: Thin `extern "C"` WASM ABI exports (`actor_*`).

## Build & Test

```sh
cargo test --locked --manifest-path crates/actor-wasm-runtime/Cargo.toml
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/actor-wasm-runtime/Cargo.toml
```
