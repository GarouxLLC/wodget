# `gateway-capability-wasm`

Zero-dependency standalone WebAssembly declarative REST/JSON Gateway capability runtime implementing **WASM Capability State-Machine ABI v1**.

## Architecture

- Compiles to `wasm32-wasip1 --release` with **zero DOM, fetch, or window imports**.
- All core modules (`src/json.rs`, `src/plan.rs`, `src/engine.rs`) enforce `#[forbid(unsafe_code)]`; only the 9 thin `extern "C"` WASM exports in `src/lib.rs` use `#[unsafe(no_mangle)]`.
- Every HTTP request produced by `cap_start` (`STATUS_NEED_TRANSPORT = 1`) is normalized into `{ origin_id, method, method_name, credentials, path_segments, query_pairs, header_pairs, has_body, body_bytes }` so the host can route it directly through `fetch_broker_wasm.wasm`'s Verus-verified `O(1)` `broker_step(Issue)` before any browser `fetch()` executes.
- Every error produced as `STATUS_COMPLETE_ERR = 3` uses the closed 9-code `FailureCode` JSON schema (`{"code":"...","message":"..."}`).

## C-ABI Exports (ABI v1)

| Export | Signature | Meaning |
| --- | --- | --- |
| `memory` | linear memory | Shared guest/host byte buffer |
| `cap_abi_version` | `() -> u32` | Returns `1` |
| `cap_input_ptr` | `(len: u32) -> u32` | Reserves up to 1 MiB input buffer and returns pointer (`0` on error) |
| `cap_output_ptr` | `() -> u32` | Returns output buffer pointer |
| `cap_output_len` | `() -> u32` | Returns output buffer length in bytes |
| `cap_init_plan` | `(len: u32) -> i32` | Loads & validates declarative JSON operation plan (`0` ok, `< 0` error) |
| `cap_start` | `(op_id: u32, arg_len: u32) -> i32` | Returns `1` (`NEED_TRANSPORT`), `2` (`COMPLETE_OK`), `3` (`COMPLETE_ERR`), or `< 0` |
| `cap_on_response` | `(status: u32, body_len: u32) -> i32` | Validates status & JSON, unwraps/projects response -> `2` (`COMPLETE_OK`) or `3` (`COMPLETE_ERR`) |
| `cap_on_chunk` | `(chunk_len: u32, is_eof: u32) -> i32` | Incremental NDJSON chunk handler -> `4` (`YIELD_ITEM`), `0` (`NEED_MORE`), `2` (`COMPLETE_OK`), or `3` (`COMPLETE_ERR`) |
| `cap_dispose` | `() -> i32` | Zeroes all buffers and resets state (`0` ok) |

## Build & Test

```sh
cargo test --locked --manifest-path crates/gateway-capability-wasm/Cargo.toml
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/gateway-capability-wasm/Cargo.toml
```
