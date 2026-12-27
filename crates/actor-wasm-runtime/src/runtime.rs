//! Linear-memory session orchestrator combining the `Vm` and `VdomEngine`
//! behind panic-free, bounded byte-slice entry points.

#[cfg(feature = "doc-engine")]
use std::sync::Arc;

use crate::{
    ir_bin::{
        ERR_BAD_INPUT_LEN, ERR_INVALID_TAG, ERR_JSON_PARSE, ERR_LIMIT_EXCEEDED, ERR_RUNTIME,
        ERR_UNINITIALIZED, MAX_INPUT_BYTES, PatchOp, SsrChunk, SsrContext, TelemetryStats,
        decode_deliver_error, decode_deliver_invalidation, decode_deliver_response_with_profile,
        decode_deliver_store_update_batch_with_profile, decode_deliver_store_update_with_profile,
        decode_deliver_tagged_response_with_profile, decode_event_input_with_profile,
        decode_program, decode_ssr_context,
        encode::{encode_response_frame, encode_ssr_frame},
        slice_program_for_actor,
    },
    vdom::{VdomEngine, is_svg_id_ident},
    vm::Vm,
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
        }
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
        match f(session) {
            Ok((status, patches)) => {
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
        let outcome: Result<FrameOut, i32> = (|| {
            deliver(&mut session.vm)?;
            if let Some(err) = session.vm.take_last_error() {
                session.vdom.set_last_error(err);
                return Err(ERR_RUNTIME);
            }
            if session.hydrating && !session.mounted {
                session
                    .vdom
                    .try_hydrate_prepare_dirty(&mut session.vm)
                    .map_err(|_| ERR_RUNTIME)?;
                Ok(FrameOut::Patches(Vec::new()))
            } else if session.ssr_mode {
                let chunks = session
                    .vdom
                    .try_render_ssr_dirty(&mut session.vm, ssr_context)
                    .map_err(|_| ERR_RUNTIME)?;
                Ok(FrameOut::Ssr(chunks))
            } else {
                let patches = session
                    .vdom
                    .try_render_dirty(&mut session.vm)
                    .map_err(|_| ERR_RUNTIME)?;
                Ok(FrameOut::Patches(patches))
            }
        })();
        match outcome {
            Ok(FrameOut::Patches(patches)) => {
                self.write_frame(patches);
                0
            }
            Ok(FrameOut::Ssr(chunks)) => {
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

    pub fn mount(&mut self) -> i32 {
        self.output.clear();
        let emit_control_ids = std::mem::take(&mut self.emit_control_ids_on_next_mount);
        self.run_transactional(false, |session| {
            session.vm.flush_all_resources();
            if let Some(err) = session.vm.take_last_error() {
                session.vdom.set_last_error(err);
                return Err(ERR_RUNTIME);
            }
            session
                .vdom
                .set_emit_control_ids_budget(if emit_control_ids { 32 } else { 0 });
            let patches = session
                .vdom
                .try_mount_all(&mut session.vm)
                .map_err(|_| ERR_RUNTIME)?;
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
        let outcome: Result<Vec<SsrChunk>, i32> = (|| {
            session.vm.flush_all_resources();
            if let Some(err) = session.vm.take_last_error() {
                session.vdom.set_last_error(err);
                return Err(ERR_RUNTIME);
            }
            let chunks = session
                .vdom
                .try_mount_ssr(&mut session.vm, ssr_context)
                .map_err(|_| ERR_RUNTIME)?;
            session.ssr_mode = true;
            session.hydrating = false;
            session.mounted = true;
            Ok(chunks)
        })();
        match outcome {
            Ok(chunks) => {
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
                session.vdom.set_last_error(err);
                return Err(ERR_RUNTIME);
            }
            session
                .vdom
                .try_hydrate_prepare(&mut session.vm)
                .map_err(|_| ERR_RUNTIME)?;
            Ok((0, Vec::new()))
        })
    }

    pub fn hydrate(&mut self) -> i32 {
        self.output.clear();
        self.run_transactional(false, |session| {
            if !session.hydrating {
                session.vm.flush_all_resources();
                if let Some(err) = session.vm.take_last_error() {
                    session.vdom.set_last_error(err);
                    return Err(ERR_RUNTIME);
                }
            }
            let patches = session
                .vdom
                .try_hydrate_all(&mut session.vm)
                .map_err(|_| ERR_RUNTIME)?;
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
        self.run_delivery_transactional(|vm| {
            vm.deliver_store_update(
                &input.store,
                &input.field,
                input.relay_seq,
                &input.value_json,
            )
        })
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
        self.run_delivery_transactional(|vm| {
            vm.deliver_store_update_batch(&updates)?;
            Ok(())
        })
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
