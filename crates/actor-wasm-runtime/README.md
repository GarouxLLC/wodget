# `actor-wasm-runtime`

Zero-dependency standalone WebAssembly runtime for compiled Wodget actors.

## Architecture (Two-WASM-Module Microkernel)

- **`actor_wasm_runtime.wasm`** (this crate): Executes compiled Wodget actors (`WIR1` v1/v2 binary IR) entirely inside WASM linear memory — multi-actor state & shared data stores, derived values, shared `$fn` pure functions, resumable `Await` action continuations, `Form<T>` dirty/version/issue tracking, UIX-13 formatting builtins, handle-indexed `doc_text` / `document_editor` / `document_reader` / `document_reader_v2` host views & builtins (`length`, `document_value`, `document_snapshot`, `document_outline`, `document_range_valid`, `selection_anchor`/`range_anchor`/`key_anchor`), `visibility`, synchronous `clipboard_write` (`POLICY_ACTIVATION`), resource queries/families/cursors/persistent streams/cross-actor invalidations, pointer + keyboard drag-and-drop `interaction` admission (including dual source+target reorderable nodes), `on:observe` reconciliation, dynamic `event:*` policy evaluation, `Node::Host` views (`OP_SYNC_HOST`), and keyed Virtual-DOM diffing. It has **zero DOM, fetch, or window imports**.
- **`fetch_broker_wasm.wasm`** (separate Verus-verified `O(1)` security monitor): Mediates every `EffectIntent::Fetch` emitted by `actor_wasm_runtime.wasm` before any browser `fetch()` runs.
- **Thin JS DOM Shell**: Applies binary `PatchOp` commands (`0x00..=0x0D`) to real DOM nodes, forwards DOM/host events synchronously with declarative + dynamic `preventDefault`/`stopPropagation` policy bits (`rc >= 0` return bitmask from `actor_dispatch_event`), executes host adapters/views, and hands `EffectIntent::Fetch` intents to `fetch_broker_wasm.wasm`.

## Core Modules (`#[forbid(unsafe_code)]`)

- `src/value.rs`: Bounded runtime `Value`, compact `FlatMap`/`FlatSet` containers, scalar normalization (`Text`, `Integer`, `Decimal`, `Date`, `Instant`, `Uuid`, `Enum`, `Json`), deep equality, and panic-free RFC 8259 JSON parser/serializer.
- `src/ir_bin.rs`: Panic-free bounded `WIR1` v1/v2 binary IR decoder/encoder (`pub mod encode`), event/response wire codecs (`EventPayload::Key.time_stamp`, `POLICY_TEXTKEYDOWN`), and `WFRM` response frame codec (`OP_SYNC_HOST` `0x0D`).
- `src/vm.rs`: Expression evaluator, cached derived values, `$fn` calls, resumable `Await` continuation stack, action concurrency (`drop`/`latest`/`queue`/`parallel`), `Form<T>` edit/builtin transitions, UIX-13 formatting builtins, `reference_aliases` target resolution, and multi-actor resource family/cursor/persistent-stream/invalidation engine.
- `src/vdom.rs`: Keyed Virtual-DOM differ emitting minimal binary `PatchOp` commands (`0x00..=0x0D`) with in-place listener updates, `Node::Host` sync, `Node::Scope.reference_aliases` resolution, `on:observe` post-render loop, `route:`/`external:`/`anchor`/`focus-fallback`/`style:--*` lowering, dynamic `event:*` policies, and trusted WASM-resident drag endpoints.
- `src/runtime.rs`: Linear-memory session host combining `Vm` + `VdomEngine`.
- `src/lib.rs`: Thin `extern "C"` WASM ABI exports (`actor_*`).

## Build & Test

```sh
cargo test --locked --manifest-path crates/actor-wasm-runtime/Cargo.toml
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/actor-wasm-runtime/Cargo.toml
```
