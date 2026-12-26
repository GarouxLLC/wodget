//! Linear-memory session orchestrator combining the `Vm` and `VdomEngine`
//! behind panic-free, bounded byte-slice entry points.

#[cfg(feature = "doc-engine")]
use std::sync::Arc;

use crate::{
    ir_bin::{
        ERR_BAD_INPUT_LEN, ERR_INVALID_TAG, ERR_JSON_PARSE, ERR_LIMIT_EXCEEDED, ERR_RUNTIME,
        ERR_UNINITIALIZED, MAX_INPUT_BYTES, PatchOp, SsrChunk, SsrContext, StoreUpdateInput,
        TelemetryStats, decode_deliver_error, decode_deliver_invalidation,
        decode_deliver_response_with_profile, decode_deliver_store_update_batch_with_profile,
        decode_deliver_store_update_with_profile, decode_deliver_tagged_response_with_profile,
        decode_event_input_with_profile, decode_program, decode_ssr_context,
        encode::{encode_response_frame, encode_ssr_frame},
        slice_program_for_actor,
    },
    vdom::{CommitPrecheck, VdomEngine, is_svg_id_ident},
    vm::{Vm, runtime_error_code},
};

const MAX_DOM_PREFIX_BYTES: usize = 64;

#[derive(Clone)]
struct LoadedSession {
    vm: Vm,
    vdom: VdomEngine,
    mounted: bool,
    ssr_mode: bool,
    hydrating: bool,
}

enum FrameOut {
    Patches(Vec<PatchOp>),
    Ssr(Vec<SsrChunk>),
}

pub struct Runtime {
    input: Vec<u8>,
    output: Vec<u8>,
    dom_prefix: String,
    ssr_context: SsrContext,
    emit_control_ids_on_next_mount: bool,
    load_error: Option<String>,
    session: Option<LoadedSession>,
    store_update_fallback_clones: u64,
}

const RETAINED_INPUT_CAP_BYTES: usize = 1024 * 1024;

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    pub const fn new() -> Self {
        Self {
            input: Vec::new(),
            output: Vec::new(),
            dom_prefix: String::new(),
            ssr_context: SsrContext::new(),
            emit_control_ids_on_next_mount: false,
            load_error: None,
            session: None,
            store_update_fallback_clones: 0,
        }
    }

    /// Number of store-update deliveries that required the fallback commit snapshot
    /// (zero for Phase 1 rejections, stale/no-op batches, stage faults, resource flush
    /// faults, and infallible VDOM commits).
    pub fn store_update_fallback_clones(&self) -> u64 {
        self.store_update_fallback_clones
    }

    fn value_profile(&self) -> crate::value::ValueProfile {
        self.session
            .as_ref()
            .map(|s| s.vm.program.value_profile)
            .unwrap_or_default()
    }

    pub fn reserve_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > self.value_profile().limit(MAX_INPUT_BYTES) {
            return None;
        }
        if self.input.len() < len {
            self.input.try_reserve_exact(len - self.input.len()).ok()?;
            self.input.resize(len, 0);
        }
        Some(self.input.as_mut_ptr())
    }

    pub fn input_capacity(&self) -> usize {
        self.input.capacity()
    }

    fn release_oversized_input(&mut self) {
        if self.input.capacity() > RETAINED_INPUT_CAP_BYTES {
            self.input = Vec::new();
        }
    }

    pub fn output(&self) -> &[u8] {
        &self.output
    }

    pub fn last_error(&self) -> Option<&str> {
        self.session
            .as_ref()
            .and_then(|s| s.vdom.last_error().or_else(|| s.vm.last_error()))
            .or(self.load_error.as_deref())
    }

    pub fn set_dom_prefix(&mut self, prefix: &str) -> i32 {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.mounted || s.hydrating)
        {
            return ERR_INVALID_TAG;
        }
        if prefix.len() > MAX_DOM_PREFIX_BYTES || (!prefix.is_empty() && !is_svg_id_ident(prefix)) {
            return ERR_INVALID_TAG;
        }
        self.dom_prefix = prefix.to_owned();
        if let Some(session) = self.session.as_mut() {
            session.vdom.set_dom_prefix(self.dom_prefix.clone());
        }
        0
    }

    pub fn set_dom_prefix_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let Ok(prefix) = std::str::from_utf8(&self.input[..len]) else {
            self.release_oversized_input();
            return ERR_INVALID_TAG;
        };
        let owned = prefix.to_owned();
        self.release_oversized_input();
        self.set_dom_prefix(&owned)
    }

    pub fn set_ssr_context(&mut self, ctx: SsrContext) -> i32 {
        self.ssr_context = ctx;
        self.emit_control_ids_on_next_mount = true;
        0
    }

    pub fn set_ssr_context_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let ctx = match decode_ssr_context(&self.input[..len]) {
            Ok(c) => c,
            Err(code) => {
                self.release_oversized_input();
                return code;
            }
        };
        self.release_oversized_input();
        self.set_ssr_context(ctx)
    }

    pub fn set_input_bytes(&mut self, bytes: &[u8]) -> Result<usize, i32> {
        self.reserve_input(bytes.len()).ok_or(ERR_LIMIT_EXCEEDED)?;
        self.input.truncate(bytes.len());
        self.input.copy_from_slice(bytes);
        Ok(bytes.len())
    }

    pub fn load_program_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        self.load_error = None;
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let program = match decode_program(&self.input[..len]) {
            Ok(p) => p,
            Err(code) => {
                self.release_oversized_input();
                return code;
            }
        };
        self.release_oversized_input();
        let actor_count = program.actors.len();
        let mut vm = Vm::new(program);
        if let Some(err) = vm.take_last_error() {
            self.session = None;
            self.load_error = Some(err);
            return ERR_RUNTIME;
        }
        let mut vdom = VdomEngine::new_for_program(&vm.program);
        if !self.dom_prefix.is_empty() {
            vdom.set_dom_prefix(self.dom_prefix.clone());
        }
        self.session = Some(LoadedSession {
            vm,
            vdom,
            mounted: false,
            ssr_mode: false,
            hydrating: false,
        });
        i32::try_from(actor_count).unwrap_or(i32::MAX)
    }

    /// Configures this runtime for isolated single-actor execution stamped with
    /// global `actor_idx`. Fails closed unless a single-actor program is loaded
    /// and neither mounted nor hydrating.
    pub fn set_isolated_actor(&mut self, actor_idx: u32) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        if session.mounted || session.hydrating {
            return ERR_INVALID_TAG;
        }
        if session.vm.program.actors.len() != 1 {
            return ERR_INVALID_TAG;
        }
        session.vm.set_isolated_actor(Some(actor_idx));
        session.vdom.set_isolated_actor(Some(actor_idx));
        0
    }

    /// Verifies that the loaded, unmounted session holds a single-actor WIR
    /// slice whose actor name exactly equals `expected_name` (zero re-decoding)
    /// and binds it to global `actor_idx`.
    ///
    /// Fails closed:
    /// - `ERR_UNINITIALIZED` if no program is loaded.
    /// - `ERR_RUNTIME` if the session is already mounted or hydrating.
    /// - `ERR_INVALID_TAG` if `expected_name` is empty, the program does not
    ///   contain exactly one actor, or `actors[0].name != expected_name`; in
    ///   all such unmounted validation failures the session is cleared so the
    ///   unverified actor cannot mount, hydrate, or dispatch work.
    pub fn bind_isolated_actor(&mut self, actor_idx: u32, expected_name: &str) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        if session.mounted || session.hydrating {
            return ERR_RUNTIME;
        }
        let rc = session.vm.bind_isolated_actor(actor_idx, expected_name);
        if rc < 0 {
            session.vdom.set_isolated_actor(None);
            self.session = None;
            self.load_error = Some(if expected_name.is_empty() {
                "ISOLATED_ACTOR_EMPTY_NAME".to_owned()
            } else {
                "ISOLATED_ACTOR_BIND_MISMATCH".to_owned()
            });
            return rc;
        }
        session.vdom.set_isolated_actor(Some(actor_idx));
        self.load_error = None;
        0
    }

    /// Reads an expected UTF-8 actor name from `input[..len]` and binds the
    /// loaded, unmounted single-actor slice to global `actor_idx`.
    ///
    /// Fails closed on bad input length (`ERR_BAD_INPUT_LEN`), uninitialized
    /// session (`ERR_UNINITIALIZED`), already mounted/hydrating session
    /// (`ERR_RUNTIME`), or invalid UTF-8 / empty / mismatched actor identity
    /// (`ERR_INVALID_TAG`), clearing any unmounted session on validation
    /// failure so it cannot mount or dispatch work.
    pub fn bind_isolated_actor_from_input(&mut self, actor_idx: u32, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            if self
                .session
                .as_ref()
                .is_some_and(|s| !s.mounted && !s.hydrating)
            {
                self.session = None;
                self.load_error = Some("ISOLATED_ACTOR_BAD_INPUT_LEN".to_owned());
            }
            return ERR_BAD_INPUT_LEN;
        }
        let Some(session) = self.session.as_ref() else {
            self.release_oversized_input();
            return ERR_UNINITIALIZED;
        };
        if session.mounted || session.hydrating {
            self.release_oversized_input();
            return ERR_RUNTIME;
        }
        let Ok(expected_name) = std::str::from_utf8(&self.input[..len]) else {
            self.release_oversized_input();
            self.session = None;
            self.load_error = Some("ISOLATED_ACTOR_INVALID_UTF8".to_owned());
            return ERR_INVALID_TAG;
        };
        let owned = expected_name.to_owned();
        self.release_oversized_input();
        self.bind_isolated_actor(actor_idx, &owned)
    }

    /// Loads a compiled `WIR1` program from the input buffer, slices it down to
    /// `actor_idx`, and configures isolated execution stamped with `actor_idx`.
    /// Returns `1` on success or a negative error code on failure.
    pub fn load_program_for_actor_from_input(&mut self, len: usize, actor_idx: u32) -> i32 {
        self.output.clear();
        self.load_error = None;
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let program = match decode_program(&self.input[..len]) {
            Ok(p) => p,
            Err(code) => {
                self.release_oversized_input();
                return code;
            }
        };
        self.release_oversized_input();
        let Ok(idx_usize) = usize::try_from(actor_idx) else {
            return ERR_INVALID_TAG;
        };
        let Some(sliced) = slice_program_for_actor(&program, idx_usize) else {
            return ERR_INVALID_TAG;
        };
        let mut vm = Vm::new(sliced);
        if let Some(err) = vm.take_last_error() {
            self.session = None;
            self.load_error = Some(err);
            return ERR_RUNTIME;
        }
        vm.set_isolated_actor(Some(actor_idx));
        let mut vdom = VdomEngine::new_for_program(&vm.program);
        vdom.set_isolated_actor(Some(actor_idx));
        if !self.dom_prefix.is_empty() {
            vdom.set_dom_prefix(self.dom_prefix.clone());
        }
        self.session = Some(LoadedSession {
            vm,
            vdom,
            mounted: false,
            ssr_mode: false,
            hydrating: false,
        });
        1
    }

    fn run_transactional<F>(&mut self, require_mounted: bool, f: F) -> i32
    where
        F: FnOnce(&mut LoadedSession) -> Result<(i32, Vec<PatchOp>), i32>,
    {
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        if require_mounted && !session.mounted {
            return ERR_UNINITIALIZED;
        }
        let snapshot = session.clone();
        session.vm.clear_last_error();
        session.vdom.clear_last_error();
        session.vm.begin_tx_turn();
        let res = f(session);
        match res {
            Ok((status, patches)) => {
                session.vm.end_tx_turn();
                self.write_frame(patches);
                status
            }
            Err(code) => {
                let err = session
                    .vdom
                    .last_error()
                    .or_else(|| session.vm.last_error())
                    .map(str::to_owned);
                *session = snapshot;
                session.vm.clear_last_error();
                session.vdom.clear_last_error();
                if let Some(msg) = err {
                    session.vdom.set_last_error(msg);
                }
                code
            }
        }
    }

    fn run_delivery_transactional<F>(&mut self, deliver: F) -> i32
    where
        F: FnOnce(&mut Vm) -> Result<(), i32>,
    {
        let ssr_context = &self.ssr_context;
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        if !session.mounted && !session.hydrating {
            return ERR_UNINITIALIZED;
        }
        let snapshot = session.clone();
        session.vm.clear_last_error();
        session.vdom.clear_last_error();
        session.vm.begin_tx_turn();
        let outcome: Result<FrameOut, i32> = (|| {
            deliver(&mut session.vm)?;
            if let Some(err) = session.vm.take_last_error() {
                let code = runtime_error_code(&err);
                session.vdom.set_last_error(err);
                return Err(code);
            }
            if session.hydrating && !session.mounted {
                session
                    .vdom
                    .try_hydrate_prepare_dirty(&mut session.vm)
                    .map_err(|e| runtime_error_code(&e))?;
                Ok(FrameOut::Patches(Vec::new()))
            } else if session.ssr_mode {
                let chunks = session
                    .vdom
                    .try_render_ssr_dirty(&mut session.vm, ssr_context)
                    .map_err(|e| runtime_error_code(&e))?;
                Ok(FrameOut::Ssr(chunks))
            } else {
                let patches = session
                    .vdom
                    .try_render_dirty(&mut session.vm)
                    .map_err(|e| runtime_error_code(&e))?;
                Ok(FrameOut::Patches(patches))
            }
        })();
        match outcome {
            Ok(FrameOut::Patches(patches)) => {
                session.vm.end_tx_turn();
                self.write_frame(patches);
                0
            }
            Ok(FrameOut::Ssr(chunks)) => {
                session.vm.end_tx_turn();
                self.write_ssr_frame(chunks);
                0
            }
            Err(code) => {
                let err = session
                    .vdom
                    .last_error()
                    .or_else(|| session.vm.last_error())
                    .map(str::to_owned);
                *session = snapshot;
                session.vm.clear_last_error();
                session.vdom.clear_last_error();
                if let Some(msg) = err {
                    session.vdom.set_last_error(msg);
                }
                code
            }
        }
    }

    fn run_store_update_transactional(&mut self, updates: &[StoreUpdateInput]) -> i32 {
        let ssr_context = &self.ssr_context;
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        if !session.mounted && !session.hydrating {
            return ERR_UNINITIALIZED;
        }
        session.vm.clear_last_error();
        session.vdom.clear_last_error();

        // Phase 1: Validate and apply store updates via exact undo journal (zero session/VDOM clone).
        let store_journal = match session.vm.apply_store_updates_journaled(updates) {
            Ok(j) => j,
            Err(code) => {
                if let Some(msg) = session.vm.take_last_error() {
                    session.vdom.set_last_error(msg);
                }
                return code;
            }
        };

        let any_applied = store_journal.any_applied();
        let hydrating_unmounted = session.hydrating && !session.mounted;
        let ssr_render = !hydrating_unmounted && session.ssr_mode;

        // No-op fast path: all updates stale/empty and nothing dirty.
        if !any_applied {
            let needs_render = session.vm.actors.iter().any(|a| a.dirty)
                || (hydrating_unmounted && !session.vdom.is_hydrate_prepared());
            if !needs_render {
                if !hydrating_unmounted && !ssr_render {
                    session.vdom.tick_emit_control_ids_budget();
                }
                if ssr_render {
                    self.write_ssr_frame(Vec::new());
                } else {
                    self.write_frame(Vec::new());
                }
                return 0;
            }
        }

        // Phase 2A: Resource reconciliation with lazy delta journal (zero full-session clone).
        let res_journal = if any_applied {
            let rj = session.vm.flush_all_resources_journaled();
            if let Some(err) = session.vm.take_last_error() {
                let code = runtime_error_code(&err);
                rj.rollback(&mut session.vm);
                store_journal.rollback(&mut session.vm);
                session.vm.clear_last_error();
                session.vdom.set_last_error(err);
                return code;
            }
            Some(rj)
        } else {
            None
        };

        // Phase 2B: Staged view evaluation + pre-commit infallibility verification.
        session.vm.begin_tx_turn();
        let staged_opt = match session
            .vdom
            .stage_dirty_for_store_update(&mut session.vm, hydrating_unmounted)
        {
            Ok(opt) => opt,
            Err(err) => {
                let code = runtime_error_code(&err);
                session.vm.end_tx_turn();
                if let Some(rj) = res_journal {
                    rj.rollback(&mut session.vm);
                }
                store_journal.rollback(&mut session.vm);
                session.vm.invalidate_derived_caches();
                session.vm.clear_last_error();
                session.vdom.set_last_error(err);
                return code;
            }
        };

        let Some(mut batch) = staged_opt else {
            session.vm.end_tx_turn();
            if !hydrating_unmounted && !ssr_render {
                session.vdom.tick_emit_control_ids_budget();
            }
            if ssr_render {
                self.write_ssr_frame(Vec::new());
            } else {
                self.write_frame(Vec::new());
            }
            return 0;
        };

        let mut used_fallback = false;
        let result: Result<FrameOut, i32> =
            match session
                .vdom
                .precheck_staged_commit(&session.vm, &batch, ssr_render)
            {
                CommitPrecheck::FailImmediate(err) => {
                    let code = runtime_error_code(&err);
                    session.vm.end_tx_turn();
                    batch.rollback_scopes(&mut session.vm);
                    if let Some(rj) = res_journal {
                        rj.rollback(&mut session.vm);
                    }
                    store_journal.rollback(&mut session.vm);
                    session.vm.invalidate_derived_caches();
                    session.vm.clear_last_error();
                    session.vdom.set_last_error(err);
                    Err(code)
                }
                CommitPrecheck::Infallible => {
                    let outcome: Result<FrameOut, String> = if hydrating_unmounted {
                        session
                            .vdom
                            .commit_staged_hydrate_prepare(&mut session.vm, batch, true)
                            .map(|()| FrameOut::Patches(Vec::new()))
                    } else if ssr_render {
                        session
                            .vdom
                            .commit_staged_ssr(&mut session.vm, batch, ssr_context, true)
                            .map(FrameOut::Ssr)
                    } else {
                        session
                            .vdom
                            .commit_staged_dom(&mut session.vm, batch, true)
                            .map(FrameOut::Patches)
                    };
                    session.vm.end_tx_turn();
                    match outcome {
                        Ok(frame) => Ok(frame),
                        Err(err) => {
                            let code = runtime_error_code(&err);
                            if let Some(rj) = res_journal {
                                rj.rollback(&mut session.vm);
                            }
                            store_journal.rollback(&mut session.vm);
                            session.vm.invalidate_derived_caches();
                            session.vm.clear_last_error();
                            session.vdom.set_last_error(err);
                            Err(code)
                        }
                    }
                }
                CommitPrecheck::NeedsSnapshot => {
                    used_fallback = true;
                    let scope_snapshots = batch.take_scope_snapshots();
                    let vdom_snap = session.vdom.clone();
                    let vm_snap = session.vm.clone();
                    let outcome: Result<FrameOut, String> = if hydrating_unmounted {
                        session
                            .vdom
                            .commit_staged_hydrate_prepare(&mut session.vm, batch, false)
                            .map(|()| FrameOut::Patches(Vec::new()))
                    } else if ssr_render {
                        session
                            .vdom
                            .commit_staged_ssr(&mut session.vm, batch, ssr_context, false)
                            .map(FrameOut::Ssr)
                    } else {
                        session
                            .vdom
                            .commit_staged_dom(&mut session.vm, batch, false)
                            .map(FrameOut::Patches)
                    };
                    match outcome {
                        Ok(frame) => {
                            session.vm.end_tx_turn();
                            Ok(frame)
                        }
                        Err(err) => {
                            let code = runtime_error_code(&err);
                            session.vdom = vdom_snap;
                            session.vm = vm_snap;
                            session.vm.end_tx_turn();
                            for snap in scope_snapshots.into_iter().rev() {
                                session.vm.restore_actor_scopes(snap);
                            }
                            if let Some(rj) = res_journal {
                                rj.rollback(&mut session.vm);
                            }
                            store_journal.rollback(&mut session.vm);
                            session.vm.invalidate_derived_caches();
                            session.vm.clear_last_error();
                            session.vdom.clear_last_error();
                            session.vdom.set_last_error(err);
                            Err(code)
                        }
                    }
                }
            };

        if used_fallback {
            self.store_update_fallback_clones = self.store_update_fallback_clones.saturating_add(1);
        }
        match result {
            Ok(FrameOut::Patches(patches)) => {
                self.write_frame(patches);
                0
            }
            Ok(FrameOut::Ssr(chunks)) => {
                self.write_ssr_frame(chunks);
                0
            }
            Err(code) => code,
        }
    }

    pub fn mount(&mut self) -> i32 {
        self.output.clear();
        let emit_control_ids = std::mem::take(&mut self.emit_control_ids_on_next_mount);
        self.run_transactional(false, |session| {
            session.vm.flush_all_resources();
            if let Some(err) = session.vm.take_last_error() {
                let code = runtime_error_code(&err);
                session.vdom.set_last_error(err);
                return Err(code);
            }
            session
                .vdom
                .set_emit_control_ids_budget(if emit_control_ids { 32 } else { 0 });
            let patches = session
                .vdom
                .try_mount_all(&mut session.vm)
                .map_err(|e| runtime_error_code(&e))?;
            session.ssr_mode = false;
            session.hydrating = false;
            session.mounted = true;
            Ok((0, patches))
        })
    }

    pub fn mount_ssr(&mut self) -> i32 {
        self.output.clear();
        self.emit_control_ids_on_next_mount = false;
        let ssr_context = &self.ssr_context;
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        session.vdom.set_emit_control_ids_budget(0);
        let snapshot = session.clone();
        session.vm.clear_last_error();
        session.vdom.clear_last_error();
        session.vm.begin_tx_turn();
        let outcome: Result<Vec<SsrChunk>, i32> = (|| {
            session.vm.flush_all_resources();
            if let Some(err) = session.vm.take_last_error() {
                let code = runtime_error_code(&err);
                session.vdom.set_last_error(err);
                return Err(code);
            }
            let chunks = session
                .vdom
                .try_mount_ssr(&mut session.vm, ssr_context)
                .map_err(|e| runtime_error_code(&e))?;
            session.ssr_mode = true;
            session.hydrating = false;
            session.mounted = true;
            Ok(chunks)
        })();
        match outcome {
            Ok(chunks) => {
                session.vm.end_tx_turn();
                self.write_ssr_frame(chunks);
                0
            }
            Err(code) => {
                let err = session
                    .vdom
                    .last_error()
                    .or_else(|| session.vm.last_error())
                    .map(str::to_owned);
                *session = snapshot;
                session.vm.clear_last_error();
                session.vdom.clear_last_error();
                if let Some(msg) = err {
                    session.vdom.set_last_error(msg);
                }
                code
            }
        }
    }

    pub fn hydrate_prepare(&mut self) -> i32 {
        self.output.clear();
        self.run_transactional(false, |session| {
            session.hydrating = true;
            session.mounted = false;
            session.ssr_mode = false;
            session.vm.flush_all_resources();
            if let Some(err) = session.vm.take_last_error() {
                let code = runtime_error_code(&err);
                session.vdom.set_last_error(err);
                return Err(code);
            }
            session
                .vdom
                .try_hydrate_prepare(&mut session.vm)
                .map_err(|e| runtime_error_code(&e))?;
            Ok((0, Vec::new()))
        })
    }

    pub fn hydrate(&mut self) -> i32 {
        self.output.clear();
        self.run_transactional(false, |session| {
            if !session.hydrating {
                session.vm.flush_all_resources();
                if let Some(err) = session.vm.take_last_error() {
                    let code = runtime_error_code(&err);
                    session.vdom.set_last_error(err);
                    return Err(code);
                }
            }
            let patches = session
                .vdom
                .try_hydrate_all(&mut session.vm)
                .map_err(|e| runtime_error_code(&e))?;
            session.vm.reset_relay_seq_epoch();
            session.hydrating = false;
            session.ssr_mode = false;
            session.mounted = true;
            Ok((0, patches))
        })
    }

    pub fn dispatch_event_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let event = match decode_event_input_with_profile(&self.input[..len], self.value_profile())
        {
            Ok(ev) => ev,
            Err(code) => {
                self.release_oversized_input();
                return code;
            }
        };
        self.release_oversized_input();
        self.run_transactional(true, |session| {
            if session.ssr_mode {
                return Err(ERR_INVALID_TAG);
            }
            let (policy_flags, patches) = session.vdom.dispatch_event(&mut session.vm, event)?;
            Ok((i32::from(policy_flags), patches))
        })
    }

    pub fn deliver_response_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let (effect_id, json) =
            match decode_deliver_response_with_profile(&self.input[..len], self.value_profile()) {
                Ok(v) => v,
                Err(code) => {
                    self.release_oversized_input();
                    return code;
                }
            };
        self.release_oversized_input();
        self.run_delivery_transactional(|vm| {
            vm.deliver_response(effect_id, &json)
                .map_err(|_| ERR_JSON_PARSE)
        })
    }

    pub fn deliver_tagged_response_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let (effect_id, variant, raw_json) = match decode_deliver_tagged_response_with_profile(
            &self.input[..len],
            self.value_profile(),
        ) {
            Ok(v) => v,
            Err(code) => {
                self.release_oversized_input();
                return code;
            }
        };
        self.release_oversized_input();
        self.run_delivery_transactional(|vm| {
            vm.deliver_tagged_response(effect_id, &variant, &raw_json)
                .map_err(|_| ERR_JSON_PARSE)
        })
    }

    pub fn deliver_error_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let (effect_id, code, message) = match decode_deliver_error(&self.input[..len]) {
            Ok(v) => v,
            Err(err) => {
                self.release_oversized_input();
                return err;
            }
        };
        self.release_oversized_input();
        self.run_delivery_transactional(|vm| {
            vm.deliver_error(effect_id, &code, &message);
            Ok(())
        })
    }

    pub fn deliver_store_update_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let input = match decode_deliver_store_update_with_profile(
            &self.input[..len],
            self.value_profile(),
        ) {
            Ok(v) => v,
            Err(code) => {
                self.release_oversized_input();
                return code;
            }
        };
        self.release_oversized_input();
        self.run_store_update_transactional(std::slice::from_ref(&input))
    }

    pub fn deliver_store_update_batch_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let updates = match decode_deliver_store_update_batch_with_profile(
            &self.input[..len],
            self.value_profile(),
        ) {
            Ok(v) => v,
            Err(code) => {
                self.release_oversized_input();
                return code;
            }
        };
        self.release_oversized_input();
        self.run_store_update_transactional(&updates)
    }

    pub fn deliver_store_update_batch(&mut self, input: &[u8]) -> (i32, Vec<u8>) {
        self.output.clear();
        let len = match self.set_input_bytes(input) {
            Ok(len) => len,
            Err(code) => return (code, Vec::new()),
        };
        let rc = self.deliver_store_update_batch_from_input(len);
        (rc, self.output.clone())
    }

    pub fn deliver_invalidation_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let input = match decode_deliver_invalidation(&self.input[..len]) {
            Ok(v) => v,
            Err(code) => {
                self.release_oversized_input();
                return code;
            }
        };
        self.release_oversized_input();
        self.run_delivery_transactional(|vm| {
            vm.deliver_invalidation(&input.operation, input.relay_seq, input.is_late)
        })
    }

    pub fn cancel_effect(&mut self, effect_id: u32) -> i32 {
        self.output.clear();
        self.run_delivery_transactional(|vm| {
            vm.deliver_error(effect_id, "cancelled", "");
            Ok(())
        })
    }

    pub fn stream_complete(&mut self, effect_id: u32) -> i32 {
        self.output.clear();
        self.run_delivery_transactional(|vm| {
            vm.complete_stream(effect_id);
            Ok(())
        })
    }

    pub fn doc_call_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if len > self.input.len() {
            return ERR_BAD_INPUT_LEN;
        }
        let Ok(_raw_json) = std::str::from_utf8(&self.input[..len]) else {
            return ERR_JSON_PARSE;
        };
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        #[cfg(feature = "doc-engine")]
        {
            if session.vm.global_revision.checked_add(1).is_none() {
                session.vdom.set_last_error("COUNTER_OVERFLOW".to_owned());
                return ERR_RUNTIME;
            }
            let expected_actor = session.vm.isolated_actor().map(|a| a as usize);
            match Arc::make_mut(&mut session.vm.docs)
                .handle_call_json_for_actor(_raw_json, expected_actor)
            {
                Ok(resp) => {
                    session.vm.bump_global_revision();
                    if let Some(err) = session.vm.take_last_error() {
                        session.vdom.set_last_error(err);
                        return ERR_RUNTIME;
                    }
                    self.output = resp.into_bytes();
                    0
                }
                Err(code) => code,
            }
        }
        #[cfg(not(feature = "doc-engine"))]
        {
            let _ = session;
            self.output = br#"{"ok":false,"error":"doc_engine_disabled"}"#.to_vec();
            0
        }
    }

    pub fn dispose(&mut self) -> i32 {
        self.output.clear();
        self.load_error = None;
        self.ssr_context = SsrContext::new();
        self.dom_prefix.clear();
        if let Some(mut session) = self.session.take() {
            session.vm.dispose_all();
            let effects = session.vm.take_effects();
            let telemetry = TelemetryStats {
                vdom_nodes_live: 0,
                patches_emitted: 0,
                effects_emitted: u32::try_from(effects.len()).unwrap_or(u32::MAX),
                active_effects: 0,
                actions_total: session.vm.actions_total,
                renders_total: session.vdom.renders_total,
                state_commits_total: session.vm.state_commits_total,
            };
            self.output = encode_response_frame(&[], &effects, telemetry);
        }
        0
    }

    fn write_frame(&mut self, patches: Vec<PatchOp>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let effects = session.vm.take_effects();
        let vdom_nodes_live = if session.hydrating && !session.mounted {
            0
        } else {
            session.vdom.live_node_count
        };
        let telemetry = TelemetryStats {
            vdom_nodes_live,
            patches_emitted: u32::try_from(patches.len()).unwrap_or(u32::MAX),
            effects_emitted: u32::try_from(effects.len()).unwrap_or(u32::MAX),
            active_effects: u32::try_from(session.vm.pending_effects.len()).unwrap_or(u32::MAX),
            actions_total: session.vm.actions_total,
            renders_total: session.vdom.renders_total,
            state_commits_total: session.vm.state_commits_total,
        };
        self.output = encode_response_frame(&patches, &effects, telemetry);
    }

    fn write_ssr_frame(&mut self, chunks: Vec<SsrChunk>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let effects = session.vm.take_effects();
        let vdom_nodes_live = if session.hydrating && !session.mounted {
            0
        } else {
            session.vdom.live_node_count
        };
        let telemetry = TelemetryStats {
            vdom_nodes_live,
            patches_emitted: 0,
            effects_emitted: u32::try_from(effects.len()).unwrap_or(u32::MAX),
            active_effects: u32::try_from(session.vm.pending_effects.len()).unwrap_or(u32::MAX),
            actions_total: session.vm.actions_total,
            renders_total: session.vdom.renders_total,
            state_commits_total: session.vm.state_commits_total,
        };
        self.output = encode_ssr_frame(&chunks, &effects, telemetry);
    }
}

#[cfg(all(test, feature = "doc-engine"))]
mod tests {
    use super::*;
    use crate::ir_bin::{Actor, Program, encode::encode_program};

    #[test]
    fn doc_call_prechecks_global_revision_before_mutating_docs() {
        let mut rt = Runtime::new();
        let prog = Program {
            actors: vec![Actor {
                name: "main".into(),
                reads: vec![],
                uses: vec![],
                state: vec![],
                scope_fields: vec![],
                derived: vec![],
                resources: vec![],
                resource_order: vec![],
                interactions: vec![],
                actions: vec![],
                view: vec![],
                headless: false,
                surfaces: vec![],
            }],
            ..Program::default()
        };
        let wir = encode_program(&prog);
        let len = rt.set_input_bytes(&wir).unwrap();
        assert_eq!(rt.load_program_from_input(len), 1);
        assert_eq!(rt.mount(), 0);

        rt.session.as_mut().unwrap().vm.global_revision = u64::MAX;
        let req = br#"{"op":"document_parse","actor_idx":0,"source":"Hello","format":"markdown"}"#;
        let req_len = rt.set_input_bytes(req).unwrap();
        assert_eq!(rt.doc_call_from_input(req_len), ERR_RUNTIME);
        assert_eq!(rt.last_error(), Some("COUNTER_OVERFLOW"));
        assert!(
            rt.session
                .as_ref()
                .unwrap()
                .vm
                .docs
                .get_doc_by_handle(0, 1)
                .is_none(),
            "DocEngine must not be mutated when global_revision would overflow"
        );
    }
}

#[cfg(test)]
mod tx_and_b2_tests {
    use super::*;
    use crate::{
        ir_bin::{
            Action, Actor, CONC_DROP, DataStore, EventBinding, EventInput, EventPayload, Expr,
            LIFE_ACTOR, Node, Program, Stmt, StoreUpdateRef, TypeSpec, decode_response_frame,
            encode::{encode_deliver_store_update_batch_into, encode_event_input, encode_program},
        },
        value::Value,
    };
    use std::time::Instant;

    #[test]
    fn a4_runtime_dispatch_event_returns_err_limit_exceeded_at_u32_max() {
        let prog = Program {
            data_stores: vec![DataStore {
                name: "shared".into(),
                fields: vec![("v".into(), Value::Num(0.0))],
            }],
            store_field_types: vec![vec![TypeSpec::Int]],
            capabilities: vec![("write_v".into(), "shared".into(), "v".into())],
            actors: vec![Actor {
                name: "writer".into(),
                reads: vec!["shared".into()],
                uses: vec!["write_v".into()],
                state: vec![("local".into(), Value::Num(0.0))],
                scope_fields: vec![],
                derived: vec![],
                resources: vec![],
                resource_order: vec![],
                interactions: vec![],
                actions: vec![Action {
                    name: "bump".into(),
                    scope: None,
                    concurrency: CONC_DROP,
                    lifetime: LIFE_ACTOR,
                    params: vec![],
                    body: vec![
                        Stmt::Set {
                            scope: None,
                            path: vec!["local".into()],
                            value: Expr::Literal(Value::Num(7.0)),
                        },
                        Stmt::Invoke {
                            capability: "write_v".into(),
                            store: "shared".into(),
                            field: "v".into(),
                            argument: Expr::Literal(Value::Num(42.0)),
                        },
                    ],
                }],
                view: vec![Node::Element {
                    tag: "button".into(),
                    attributes: vec![],
                    binding: None,
                    events: vec![(
                        "click".into(),
                        EventBinding {
                            action: "bump".into(),
                            arguments: vec![],
                            policy: None,
                            activation: None,
                        },
                    )],
                    dynamic: vec![],
                    children: vec![],
                }],
                headless: false,
                surfaces: vec![],
            }],
            ..Program::default()
        };
        let wir = encode_program(&prog);
        let mut rt = Runtime::new();
        let len = rt.set_input_bytes(&wir).unwrap();
        assert_eq!(rt.load_program_for_actor_from_input(len, 0), 1);
        assert_eq!(rt.mount(), 0);
        let mf = decode_response_frame(rt.output()).unwrap();
        let lid = mf
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetEventListener { listener_id, .. } => Some(*listener_id),
                _ => None,
            })
            .expect("button listener");

        // Force tx_counter to u32::MAX -> dispatch_event MUST fail closed with ERR_LIMIT_EXCEEDED
        // and roll back prior `local = 7` mutation as well!
        rt.session.as_mut().unwrap().vm.tx_counter = u32::MAX;
        let ev = encode_event_input(&EventInput::DomEvent {
            listener_id: lid,
            payload: EventPayload::None { mods: 0 },
        });
        let elen = rt.set_input_bytes(&ev).unwrap();
        assert_eq!(rt.dispatch_event_from_input(elen), ERR_LIMIT_EXCEEDED);
        assert_eq!(rt.last_error(), Some("TX_LIMIT_EXCEEDED"));
        assert!(rt.output().is_empty());
        let sess = rt.session.as_ref().unwrap();
        assert_eq!(sess.vm.tx_counter, u32::MAX);
        assert_eq!(sess.vm.active_tx_id, None);
        assert_eq!(sess.vm.actors[0].state[0], Value::Num(0.0));
        assert_eq!(
            sess.vm.data_stores.get("shared").and_then(|s| s.get("v")),
            Some(&Value::Num(0.0))
        );
    }

    #[test]
    fn b2_benchmark_zero_fallback_clone_store_updates_vs_full_session_clone() {
        // Build a realistic actor with 500 live keyed VDOM rows (each with a button + listener)
        // plus one dynamic header bound to `shared.count`.
        let rows: Vec<Value> = (0..500)
            .map(|i| {
                Value::record(vec![
                    ("id".into(), Value::Text(format!("row-{i}"))),
                    ("label".into(), Value::Text(format!("Item #{i}"))),
                ])
            })
            .collect();
        let prog = Program {
            data_stores: vec![DataStore {
                name: "shared".into(),
                fields: vec![("count".into(), Value::Num(0.0))],
            }],
            store_field_types: vec![vec![TypeSpec::Int]],
            actors: vec![Actor {
                name: "big_list".into(),
                reads: vec!["shared".into()],
                uses: vec![],
                state: vec![("rows".into(), Value::list(rows))],
                scope_fields: vec![],
                derived: vec![],
                resources: vec![],
                resource_order: vec![],
                interactions: vec![],
                actions: vec![Action {
                    name: "noop".into(),
                    scope: None,
                    concurrency: CONC_DROP,
                    lifetime: LIFE_ACTOR,
                    params: vec![],
                    body: vec![],
                }],
                view: vec![
                    Node::Element {
                        tag: "h1".into(),
                        attributes: vec![],
                        binding: None,
                        events: vec![],
                        dynamic: vec![],
                        children: vec![Node::Text {
                            value: Expr::SrcData {
                                store: "shared".into(),
                                field: "count".into(),
                            },
                        }],
                    },
                    Node::Each {
                        items: Expr::SrcState {
                            scope: None,
                            index: 0,
                            name: "rows".into(),
                        },
                        name: "row".into(),
                        key: Expr::Field {
                            base: Box::new(Expr::SrcLocal { name: "row".into() }),
                            name: "id".into(),
                        },
                        children: vec![Node::Element {
                            tag: "button".into(),
                            attributes: vec![("class".into(), "row-btn".into())],
                            binding: None,
                            events: vec![(
                                "click".into(),
                                EventBinding {
                                    action: "noop".into(),
                                    arguments: vec![],
                                    policy: None,
                                    activation: None,
                                },
                            )],
                            dynamic: vec![],
                            children: vec![Node::Text {
                                value: Expr::Field {
                                    base: Box::new(Expr::SrcLocal { name: "row".into() }),
                                    name: "label".into(),
                                },
                            }],
                        }],
                    },
                ],
                headless: false,
                surfaces: vec![],
            }],
            ..Program::default()
        };

        let wir = encode_program(&prog);
        let mut rt = Runtime::new();
        let len = rt.set_input_bytes(&wir).unwrap();
        assert_eq!(rt.load_program_for_actor_from_input(len, 0), 1);
        assert_eq!(rt.mount(), 0);
        assert!(rt.session.as_ref().unwrap().vdom.live_node_count >= 1000);
        assert_eq!(rt.session.as_ref().unwrap().vdom.listeners.len(), 500);

        let iters: u32 = 50;

        // 1. Measure baseline cost of full `LoadedSession::clone()` alone (what B2 eliminated!).
        let t_clone = Instant::now();
        let mut sink = 0u32;
        for _ in 0..iters {
            let cloned = rt.session.as_ref().unwrap().clone();
            sink = sink.wrapping_add(cloned.vdom.live_node_count);
        }
        let clone_elapsed = t_clone.elapsed();
        assert!(sink > 0);

        // 2. Measure Phase 1 rejected updates (zero clone vs old full-session clone).
        let mut wire_buf = Vec::new();
        let bad_ref = [StoreUpdateRef {
            store: "shared",
            field: "count",
            relay_seq: 1,
            value_json: "\"not-an-int\"",
        }];
        encode_deliver_store_update_batch_into(&mut wire_buf, &bad_ref);
        let t_bad = Instant::now();
        for _ in 0..iters {
            let in_len = rt.set_input_bytes(&wire_buf).unwrap();
            assert_eq!(
                rt.deliver_store_update_batch_from_input(in_len),
                ERR_JSON_PARSE
            );
        }
        let bad_elapsed = t_bad.elapsed();
        assert_eq!(rt.store_update_fallback_clones(), 0);

        // 3. Measure valid store-update batch deliveries (zero fallback clones across all iterations!).
        let t_ok = Instant::now();
        for seq in 1..=iters {
            let val_s = seq.to_string();
            let refs = [StoreUpdateRef {
                store: "shared",
                field: "count",
                relay_seq: seq,
                value_json: &val_s,
            }];
            encode_deliver_store_update_batch_into(&mut wire_buf, &refs);
            let in_len = rt.set_input_bytes(&wire_buf).unwrap();
            assert_eq!(rt.deliver_store_update_batch_from_input(in_len), 0);
        }
        let ok_elapsed = t_ok.elapsed();
        assert_eq!(rt.store_update_fallback_clones(), 0);

        // 4. Measure stale no-op deliveries (zero clone + zero render).
        let t_stale = Instant::now();
        for _ in 0..iters {
            let in_len = rt.set_input_bytes(&wire_buf).unwrap();
            assert_eq!(rt.deliver_store_update_batch_from_input(in_len), 0);
        }
        let stale_elapsed = t_stale.elapsed();
        assert_eq!(rt.store_update_fallback_clones(), 0);

        eprintln!(
            "B2 benchmark (500 rows / {} live nodes, {} iters): full_session_clone_only={:?}, phase1_reject={:?}, stale_noop={:?}, valid_batch_e2e={:?}, fallback_clones={}",
            rt.session.as_ref().unwrap().vdom.live_node_count,
            iters,
            clone_elapsed,
            bad_elapsed,
            stale_elapsed,
            ok_elapsed,
            rt.store_update_fallback_clones()
        );
    }

    fn simple_actor(name: &str) -> Actor {
        Actor {
            name: name.into(),
            reads: vec![],
            uses: vec![],
            state: vec![],
            scope_fields: vec![],
            derived: vec![],
            resources: vec![],
            resource_order: vec![],
            interactions: vec![],
            actions: vec![],
            view: vec![Node::Text {
                value: Expr::Literal(Value::Text(name.into())),
            }],
            headless: false,
            surfaces: vec![],
        }
    }

    #[test]
    fn bind_isolated_actor_unit_exact_match_and_fail_closed_session_invalidation() {
        let single_prog = Program {
            actors: vec![simple_actor("reader")],
            ..Program::default()
        };
        let single_wir = encode_program(&single_prog);

        // 1. Uninitialized runtime rejects with ERR_UNINITIALIZED.
        let mut rt = Runtime::new();
        assert_eq!(rt.bind_isolated_actor(1, "reader"), ERR_UNINITIALIZED);
        let nlen = rt.set_input_bytes(b"reader").unwrap();
        assert_eq!(
            rt.bind_isolated_actor_from_input(1, nlen),
            ERR_UNINITIALIZED
        );

        // 2. Exact match binds both Vm and VdomEngine without re-decoding.
        let len = rt.set_input_bytes(&single_wir).unwrap();
        assert_eq!(rt.load_program_from_input(len), 1);
        assert_eq!(rt.bind_isolated_actor(3, "reader"), 0);
        {
            let sess = rt.session.as_ref().unwrap();
            assert_eq!(sess.vm.isolated_actor(), Some(3));
            assert_eq!(sess.vdom.isolated_actor(), Some(3));
        }
        // Calling after mount returns ERR_RUNTIME and preserves the mounted session.
        assert_eq!(rt.mount(), 0);
        assert_eq!(rt.bind_isolated_actor(3, "reader"), ERR_RUNTIME);
        assert_eq!(rt.bind_isolated_actor(3, "writer"), ERR_RUNTIME);
        assert!(rt.session.is_some());

        // 3. Swapped slice / wrong actor name fails closed and clears session so mount/mount_ssr fail.
        let mut rt_swap = Runtime::new();
        let len = rt_swap.set_input_bytes(&single_wir).unwrap();
        assert_eq!(rt_swap.load_program_from_input(len), 1);
        assert_eq!(rt_swap.bind_isolated_actor(0, "writer"), ERR_INVALID_TAG);
        assert!(rt_swap.session.is_none());
        assert_eq!(rt_swap.last_error(), Some("ISOLATED_ACTOR_BIND_MISMATCH"));
        assert_eq!(rt_swap.mount(), ERR_UNINITIALIZED);
        assert_eq!(rt_swap.mount_ssr(), ERR_UNINITIALIZED);
        assert_eq!(rt_swap.hydrate_prepare(), ERR_UNINITIALIZED);
        assert_eq!(rt_swap.hydrate(), ERR_UNINITIALIZED);

        // 4. Direct Vm::bind_isolated_actor clears isolated_actor_idx on failure.
        let mut vm = Vm::new(single_prog);
        assert_eq!(vm.bind_isolated_actor(5, "reader"), 0);
        assert_eq!(vm.isolated_actor(), Some(5));
        assert_eq!(vm.bind_isolated_actor(5, "other"), ERR_INVALID_TAG);
        assert_eq!(vm.isolated_actor(), None);
        assert_eq!(vm.bind_isolated_actor(5, ""), ERR_INVALID_TAG);
        assert_eq!(vm.isolated_actor(), None);
    }
}
