//! Program-agnostic WASM C-ABI engine traits (Option B Precautions P1 & P6)
//! and fresh per-request in-process implementations.
//!
//! # Option A & Option B Wasmtime / Edge Adapter Architecture
//!
//! Both [`ActorEngine`] and [`BrokerEngine`] mirror the exact byte-oriented
//! linear-memory C-ABI exports of `actor-wasm-runtime` (`actor_*`) and
//! `fetch-broker-wasm` (`broker_*`):
//!
//! - **Option A (bytecode interpreter, `CAP_NEEDS_WIR != 0`)**:
//!   A Wasmtime or edge-worker adapter instantiates a fresh per-request
//!   `actor_wasm_runtime.wasm` (or `actor_wasm_runtime_core.wasm`) instance.
//!   `capabilities_flags()` calls `exports.actor_capabilities_flags()`, which
//!   has [`CAP_NEEDS_WIR`] set. The streaming host detects that bit and calls
//!   `load_program(wir_bytes)`, copying `app.wir` into linear memory via
//!   `actor_input_ptr(len)` before invoking `actor_load_program(len)`.
//!
//! - **Option B (AOT-compiled `app.wasm`, `CAP_NEEDS_WIR == 0`)**:
//!   A Wasmtime or edge-worker adapter instantiates a fresh per-request
//!   compiled `app.wasm` module directly. Its `actor_capabilities_flags()`
//!   returns `CAP_SSR_HTML | CAP_HYDRATE` *without* `CAP_NEEDS_WIR`. The
//!   streaming host skips `load_program` entirely and proceeds directly to
//!   `set_dom_prefix` -> `set_ssr_context` -> `mount_ssr` -> `deliver_*` ->
//!   `dispose` using the exact same binary wire formats (`SsrContext`, `WSRM`,
//!   `deliver_response`, `deliver_tagged_response`, `deliver_error`).
//!
//! - **Broker isolation (`BrokerEngine`)**:
//!   A Wasmtime/Edge adapter instantiates a fresh per-request
//!   `fetch_broker_wasm.wasm` module, forwarding `init`, `check_plan`, and
//!   `step` via `broker_input_ptr` / `broker_output_ptr` / `broker_output_len`.
//!   [`InProcessBrokerEngine`] runs the exact same Verus-verified
//!   `fetch_boundary_checked::mediation::Machine::step` state machine via a
//!   fresh per-request `fetch_broker_wasm::Broker::new()`.

use actor_wasm_runtime::{
    Runtime, actor_capabilities_flags,
    ir_bin::{ERR_BAD_INPUT_LEN, ERR_INVALID_TAG},
};
use fetch_broker_wasm::Broker;

/// Program-agnostic byte-oriented actor runtime engine mirroring the
/// `actor-wasm-runtime` WASM C-ABI (`actor_*` exports).
///
/// Every HTTP request MUST own a fresh instance; implementations must never
/// share mutable runtime state across concurrent or sequential requests.
pub trait ActorEngine {
    /// Returns the actor capability bitmask (`CAP_NEEDS_WIR | CAP_SSR_HTML | CAP_HYDRATE`).
    fn capabilities_flags(&self) -> u32;

    /// Loads binary `WIR1` program bytes when `(capabilities_flags() & CAP_NEEDS_WIR) != 0`.
    /// Returns actor count (`>= 0`) on success or `< 0` error code.
    fn load_program(&mut self, wir_bytes: &[u8]) -> i32;

    /// Sets the per-request DOM ID prefix (`actor_set_dom_prefix`).
    fn set_dom_prefix(&mut self, prefix: &str) -> i32;

    /// Sets the binary-encoded [`actor_wasm_runtime::ir_bin::SsrContext`] (`actor_set_ssr_context`).
    fn set_ssr_context(&mut self, ctx_bytes: &[u8]) -> i32;

    /// Mounts all actors in SSR mode (`actor_mount_ssr`), returning `(rc, wsrm_frame_bytes)`.
    fn mount_ssr(&mut self) -> (i32, Vec<u8>);

    /// Delivers a JSON response (`actor_deliver_response`), returning `(rc, wsrm_frame_bytes)`.
    fn deliver_response(&mut self, payload: &[u8]) -> (i32, Vec<u8>);

    /// Delivers a tagged union JSON response (`actor_deliver_tagged_response`),
    /// returning `(rc, wsrm_frame_bytes)`.
    fn deliver_tagged_response(&mut self, payload: &[u8]) -> (i32, Vec<u8>);

    /// Delivers an effect error (`actor_deliver_error`), returning `(rc, wsrm_frame_bytes)`.
    fn deliver_error(&mut self, payload: &[u8]) -> (i32, Vec<u8>);

    /// Cancels an active effect (`actor_cancel`), returning `(rc, wsrm_frame_bytes)`.
    fn cancel_effect(&mut self, effect_id: u32) -> (i32, Vec<u8>);

    /// Disposes all actors and releases session state (`actor_dispose`),
    /// returning `(rc, wfrm_frame_bytes)`.
    fn dispose(&mut self) -> (i32, Vec<u8>);

    /// Configures isolated single-actor execution stamped with global `actor_idx`
    /// (`actor_set_isolated_actor`).
    fn set_isolated_actor(&mut self, _actor_idx: u32) -> i32 {
        0
    }

    /// Verifies that the loaded, unmounted single-actor WIR slice contains
    /// exactly one actor whose name matches `expected_actor_name` (without
    /// double-decoding) and binds it to global `actor_idx`
    /// (`actor_bind_isolated_actor`).
    ///
    /// Fails closed by default (`ERR_INVALID_TAG`) so engines that do not
    /// implement slice-identity binding cannot silently bypass verification.
    fn bind_isolated_actor(&mut self, _actor_idx: u32, _expected_actor_name: &str) -> i32 {
        ERR_INVALID_TAG
    }

    /// Loads `WIR1` program bytes scoped to a single isolated actor `actor_idx`
    /// (`actor_load_program_for_actor`).
    fn load_program_for_actor(&mut self, wir_bytes: &[u8], actor_idx: u32) -> i32 {
        let rc = self.load_program(wir_bytes);
        if rc < 0 {
            return rc;
        }
        self.set_isolated_actor(actor_idx)
    }

    /// Delivers a broker-admitted B06 shared-store update (`actor_deliver_store_update`),
    /// returning `(rc, wsrm_frame_bytes)`.
    fn deliver_store_update(&mut self, _payload: &[u8]) -> (i32, Vec<u8>) {
        (ERR_BAD_INPUT_LEN, Vec::new())
    }

    /// Delivers an atomic batch of broker-admitted B06 shared-store updates
    /// (`actor_deliver_store_update_batch`), returning `(rc, wsrm_frame_bytes)`.
    fn deliver_store_update_batch(&mut self, _payload: &[u8]) -> (i32, Vec<u8>) {
        (ERR_BAD_INPUT_LEN, Vec::new())
    }

    /// Delivers a broker-admitted B07 query invalidation (`actor_deliver_invalidation`),
    /// returning `(rc, wsrm_frame_bytes)`.
    fn deliver_invalidation(&mut self, _payload: &[u8]) -> (i32, Vec<u8>) {
        (ERR_BAD_INPUT_LEN, Vec::new())
    }
}

/// Byte-oriented security broker engine mirroring the `fetch-broker-wasm`
/// WASM C-ABI (`broker_init`, `broker_check_plan`, `broker_step`).
///
/// Every HTTP request MUST own a fresh instance.
pub trait BrokerEngine {
    /// Initializes the broker policy and plans from binary wire bytes (`broker_init`).
    fn init(&mut self, payload: &[u8]) -> i32;

    /// Validates the closed effect plan (`broker_check_plan`). Returns `0` (`Accepted`) on success.
    fn check_plan(&mut self, payload: &[u8]) -> i32;

    /// Advances the mediation state machine by one `Frame` (`broker_step`),
    /// returning `(observation_tag_or_err, encoded_observation_bytes)`.
    fn step(&mut self, payload: &[u8]) -> (i32, Vec<u8>);

    /// Initializes stateful flow-graph-checked relay routing (`broker_init_relays`,
    /// `AI-05`/`AI-06`). Returns `1` if covered, `0` if uncovered (fail-closed),
    /// or `< 0` on wire error.
    fn init_relays(&mut self, _payload: &[u8]) -> i32 {
        1
    }

    /// Marks `actor_idx` retired in the active relay session (`broker_retire_actor`).
    /// Returns `1` on success, `0` if out of range, or `< 0` on error.
    fn retire_actor(&mut self, _actor_idx: u32) -> i32 {
        1
    }

    /// Resets the per-drain relay pass budget at the start of a new host relay
    /// drain wave (`broker_begin_relay_drain`), preserving monotonic `relay_seq`.
    /// Returns `1` on success, `0` if uninitialized/disposed, or `< 0` on error.
    fn begin_relay_drain(&mut self) -> i32 {
        1
    }

    /// Routes a B06 shared-store write (`broker_route_store_write`), returning
    /// `(rc, encoded_route_store_write_output)`.
    fn route_store_write(&mut self, _payload: &[u8]) -> (i32, Vec<u8>) {
        (0, vec![0])
    }

    /// Atomically routes a B06 shared-store write transaction batch
    /// (`broker_route_store_write_batch`), returning
    /// `(rc, encoded_route_store_write_batch_output)`.
    fn route_store_write_batch(&mut self, _payload: &[u8]) -> (i32, Vec<u8>) {
        (0, vec![0; 9])
    }

    /// Routes a B07 query invalidation (`broker_route_invalidation`), returning
    /// `(rc, encoded_route_invalidation_output)`.
    fn route_invalidation(&mut self, _payload: &[u8]) -> (i32, Vec<u8>) {
        (0, vec![0])
    }
}

/// Fresh per-request in-process [`ActorEngine`] owning an isolated
/// `actor_wasm_runtime::Runtime` instance (never touches `GLOBAL_RUNTIME`).
pub struct InProcessActorEngine {
    runtime: Runtime,
}

impl Default for InProcessActorEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl InProcessActorEngine {
    /// Creates a fresh isolated runtime instance for one SSR request.
    pub const fn new() -> Self {
        Self {
            runtime: Runtime::new(),
        }
    }

    /// Returns the last runtime error message, if any (for diagnostics/testing).
    pub fn last_error(&self) -> Option<&str> {
        self.runtime.last_error()
    }
}

impl ActorEngine for InProcessActorEngine {
    fn capabilities_flags(&self) -> u32 {
        actor_capabilities_flags()
    }

    fn load_program(&mut self, wir_bytes: &[u8]) -> i32 {
        let len = match self.runtime.set_input_bytes(wir_bytes) {
            Ok(len) => len,
            Err(code) => return code,
        };
        self.runtime.load_program_from_input(len)
    }

    fn set_dom_prefix(&mut self, prefix: &str) -> i32 {
        let len = match self.runtime.set_input_bytes(prefix.as_bytes()) {
            Ok(len) => len,
            Err(code) => return code,
        };
        self.runtime.set_dom_prefix_from_input(len)
    }

    fn set_ssr_context(&mut self, ctx_bytes: &[u8]) -> i32 {
        let len = match self.runtime.set_input_bytes(ctx_bytes) {
            Ok(len) => len,
            Err(code) => return code,
        };
        self.runtime.set_ssr_context_from_input(len)
    }

    fn mount_ssr(&mut self) -> (i32, Vec<u8>) {
        let rc = self.runtime.mount_ssr();
        (rc, self.runtime.output().to_vec())
    }

    fn deliver_response(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        let len = match self.runtime.set_input_bytes(payload) {
            Ok(len) => len,
            Err(code) => return (code, Vec::new()),
        };
        let rc = self.runtime.deliver_response_from_input(len);
        (rc, self.runtime.output().to_vec())
    }

    fn deliver_tagged_response(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        let len = match self.runtime.set_input_bytes(payload) {
            Ok(len) => len,
            Err(code) => return (code, Vec::new()),
        };
        let rc = self.runtime.deliver_tagged_response_from_input(len);
        (rc, self.runtime.output().to_vec())
    }

    fn deliver_error(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        let len = match self.runtime.set_input_bytes(payload) {
            Ok(len) => len,
            Err(code) => return (code, Vec::new()),
        };
        let rc = self.runtime.deliver_error_from_input(len);
        (rc, self.runtime.output().to_vec())
    }

    fn cancel_effect(&mut self, effect_id: u32) -> (i32, Vec<u8>) {
        let rc = self.runtime.cancel_effect(effect_id);
        (rc, self.runtime.output().to_vec())
    }

    fn dispose(&mut self) -> (i32, Vec<u8>) {
        let rc = self.runtime.dispose();
        (rc, self.runtime.output().to_vec())
    }

    fn set_isolated_actor(&mut self, actor_idx: u32) -> i32 {
        self.runtime.set_isolated_actor(actor_idx)
    }

    fn bind_isolated_actor(&mut self, actor_idx: u32, expected_actor_name: &str) -> i32 {
        self.runtime
            .bind_isolated_actor(actor_idx, expected_actor_name)
    }

    fn load_program_for_actor(&mut self, wir_bytes: &[u8], actor_idx: u32) -> i32 {
        let len = match self.runtime.set_input_bytes(wir_bytes) {
            Ok(len) => len,
            Err(code) => return code,
        };
        self.runtime
            .load_program_for_actor_from_input(len, actor_idx)
    }

    fn deliver_store_update(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        let len = match self.runtime.set_input_bytes(payload) {
            Ok(len) => len,
            Err(code) => return (code, Vec::new()),
        };
        let rc = self.runtime.deliver_store_update_from_input(len);
        (rc, self.runtime.output().to_vec())
    }

    fn deliver_store_update_batch(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        self.runtime.deliver_store_update_batch(payload)
    }

    fn deliver_invalidation(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        let len = match self.runtime.set_input_bytes(payload) {
            Ok(len) => len,
            Err(code) => return (code, Vec::new()),
        };
        let rc = self.runtime.deliver_invalidation_from_input(len);
        (rc, self.runtime.output().to_vec())
    }
}

/// Fresh per-request in-process [`BrokerEngine`] owning an isolated
/// `fetch_broker_wasm::Broker` backed by the Verus-verified
/// `fetch_boundary_checked::mediation::Machine::step`.
pub struct InProcessBrokerEngine {
    broker: Broker,
}

impl Default for InProcessBrokerEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl InProcessBrokerEngine {
    /// Creates a fresh isolated broker instance for one SSR request.
    pub const fn new() -> Self {
        Self {
            broker: Broker::new(),
        }
    }

    /// Returns the number of mediation steps processed in this request session.
    pub fn frame_count(&self) -> u32 {
        self.broker.frame_count()
    }
}

impl BrokerEngine for InProcessBrokerEngine {
    fn init(&mut self, payload: &[u8]) -> i32 {
        if payload.len() > fetch_broker_wasm::wire::MAX_INPUT_BYTES {
            return ERR_BAD_INPUT_LEN;
        }
        // SSR sessions run the verified broker in `query_only` mode: every
        // dispatch (incremental or batch) must carry a query (kind 0) grant.
        self.broker.init_bytes_with_mode(payload, true)
    }

    fn check_plan(&mut self, payload: &[u8]) -> i32 {
        if payload.len() > fetch_broker_wasm::wire::MAX_INPUT_BYTES {
            return ERR_BAD_INPUT_LEN;
        }
        self.broker.check_plan_bytes(payload)
    }

    fn step(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        if payload.len() > fetch_broker_wasm::wire::MAX_INPUT_BYTES {
            return (ERR_BAD_INPUT_LEN, Vec::new());
        }
        let rc = self.broker.step_bytes(payload);
        (rc, self.broker.output().to_vec())
    }

    fn init_relays(&mut self, payload: &[u8]) -> i32 {
        if payload.len() > fetch_broker_wasm::wire::MAX_INPUT_BYTES {
            return ERR_BAD_INPUT_LEN;
        }
        self.broker.init_relays_bytes(payload)
    }

    fn retire_actor(&mut self, actor_idx: u32) -> i32 {
        self.broker.retire_actor(actor_idx as usize)
    }

    fn begin_relay_drain(&mut self) -> i32 {
        self.broker.begin_relay_drain()
    }

    fn route_store_write(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        if payload.len() > fetch_broker_wasm::wire::MAX_INPUT_BYTES {
            return (ERR_BAD_INPUT_LEN, Vec::new());
        }
        let rc = self.broker.route_store_write_bytes(payload);
        (rc, self.broker.output().to_vec())
    }

    fn route_store_write_batch(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        if payload.len() > fetch_broker_wasm::wire::MAX_INPUT_BYTES {
            return (ERR_BAD_INPUT_LEN, Vec::new());
        }
        let rc = self.broker.route_store_write_batch_bytes(payload);
        (rc, self.broker.output().to_vec())
    }

    fn route_invalidation(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        if payload.len() > fetch_broker_wasm::wire::MAX_INPUT_BYTES {
            return (ERR_BAD_INPUT_LEN, Vec::new());
        }
        let rc = self.broker.route_invalidation_bytes(payload);
        (rc, self.broker.output().to_vec())
    }
}
