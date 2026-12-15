//! Linear-memory session orchestrator combining the `Vm` and `VdomEngine`
//! behind panic-free, bounded byte-slice entry points.

#[cfg(feature = "doc-engine")]
use std::sync::Arc;

use crate::{
    ir_bin::{
        ERR_BAD_INPUT_LEN, ERR_INVALID_TAG, ERR_JSON_PARSE, ERR_LIMIT_EXCEEDED, ERR_RUNTIME,
        ERR_UNINITIALIZED, MAX_INPUT_BYTES, PatchOp, TelemetryStats, decode_deliver_error,
        decode_deliver_response_with_profile, decode_deliver_tagged_response_with_profile,
        decode_event_input_with_profile, decode_program, encode::encode_response_frame,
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
}

pub struct Runtime {
    input: Vec<u8>,
    output: Vec<u8>,
    dom_prefix: String,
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
    }

    pub fn set_dom_prefix(&mut self, prefix: &str) -> i32 {
        if self.session.as_ref().is_some_and(|s| s.mounted) {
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

    pub fn set_input_bytes(&mut self, bytes: &[u8]) -> Result<usize, i32> {
        self.reserve_input(bytes.len()).ok_or(ERR_LIMIT_EXCEEDED)?;
        self.input.truncate(bytes.len());
        self.input.copy_from_slice(bytes);
        Ok(bytes.len())
    }

    pub fn load_program_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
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
        let vm = Vm::new(program);
        let mut vdom = VdomEngine::new(actor_count);
        if !self.dom_prefix.is_empty() {
            vdom.set_dom_prefix(self.dom_prefix.clone());
        }
        self.session = Some(LoadedSession {
            vm,
            vdom,
            mounted: false,
        });
        i32::try_from(actor_count).unwrap_or(i32::MAX)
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

    pub fn mount(&mut self) -> i32 {
        self.output.clear();
        self.run_transactional(false, |session| {
            session.vm.flush_all_resources();
            if let Some(err) = session.vm.take_last_error() {
                session.vdom.set_last_error(err);
                return Err(ERR_RUNTIME);
            }
            let patches = session
                .vdom
                .try_mount_all(&mut session.vm)
                .map_err(|_| ERR_RUNTIME)?;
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
        self.run_transactional(true, |session| {
            if session.vm.deliver_response(effect_id, &json).is_err() {
                return Err(ERR_JSON_PARSE);
            }
            if let Some(err) = session.vm.take_last_error() {
                session.vdom.set_last_error(err);
                return Err(ERR_RUNTIME);
            }
            let patches = session
                .vdom
                .try_render_dirty(&mut session.vm)
                .map_err(|_| ERR_RUNTIME)?;
            Ok((0, patches))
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
        self.run_transactional(true, |session| {
            if session
                .vm
                .deliver_tagged_response(effect_id, &variant, &raw_json)
                .is_err()
            {
                return Err(ERR_JSON_PARSE);
            }
            if let Some(err) = session.vm.take_last_error() {
                session.vdom.set_last_error(err);
                return Err(ERR_RUNTIME);
            }
            let patches = session
                .vdom
                .try_render_dirty(&mut session.vm)
                .map_err(|_| ERR_RUNTIME)?;
            Ok((0, patches))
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
        self.run_transactional(true, |session| {
            session.vm.deliver_error(effect_id, &code, &message);
            if let Some(err) = session.vm.take_last_error() {
                session.vdom.set_last_error(err);
                return Err(ERR_RUNTIME);
            }
            let patches = session
                .vdom
                .try_render_dirty(&mut session.vm)
                .map_err(|_| ERR_RUNTIME)?;
            Ok((0, patches))
        })
    }

    pub fn cancel_effect(&mut self, effect_id: u32) -> i32 {
        self.output.clear();
        self.run_transactional(true, |session| {
            session.vm.deliver_error(effect_id, "cancelled", "");
            if let Some(err) = session.vm.take_last_error() {
                session.vdom.set_last_error(err);
                return Err(ERR_RUNTIME);
            }
            let patches = session
                .vdom
                .try_render_dirty(&mut session.vm)
                .map_err(|_| ERR_RUNTIME)?;
            Ok((0, patches))
        })
    }

    pub fn stream_complete(&mut self, effect_id: u32) -> i32 {
        self.output.clear();
        self.run_transactional(true, |session| {
            session.vm.complete_stream(effect_id);
            if let Some(err) = session.vm.take_last_error() {
                session.vdom.set_last_error(err);
                return Err(ERR_RUNTIME);
            }
            let patches = session
                .vdom
                .try_render_dirty(&mut session.vm)
                .map_err(|_| ERR_RUNTIME)?;
            Ok((0, patches))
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
            match Arc::make_mut(&mut session.vm.docs).handle_call_json(_raw_json) {
                Ok(resp) => {
                    session.vm.bump_global_revision();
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
        let telemetry = TelemetryStats {
            vdom_nodes_live: session.vdom.live_node_count,
            patches_emitted: u32::try_from(patches.len()).unwrap_or(u32::MAX),
            effects_emitted: u32::try_from(effects.len()).unwrap_or(u32::MAX),
            active_effects: u32::try_from(session.vm.pending_effects.len()).unwrap_or(u32::MAX),
            actions_total: session.vm.actions_total,
            renders_total: session.vdom.renders_total,
            state_commits_total: session.vm.state_commits_total,
        };
        self.output = encode_response_frame(&patches, &effects, telemetry);
    }
}
