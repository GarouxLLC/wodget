//! Stateful session broker executing unmodified `fetch-boundary-checked` and
//! `actor-broker-checked` functions.

use std::collections::BTreeMap;

use actor_broker_checked::{
    host_ops::{self, HostOpGrant, HostOpPolicy},
    relay::{CheckedRelayRouter, StoreReadGrant, StoreWriteGrant},
};
use fetch_boundary_checked::{
    authority, dispatch, effect_plan,
    mediation::{self, Machine, Observation},
    wire_frame,
};

use crate::{
    dom_broker::{self, DomBrokerState},
    hydration::{
        self, GrantIdentityKey, HostGrantIndex, HostOpReplayContext, HydrationGate,
        ReplayAdmissionContext,
    },
    transport, unified,
    wire::{self, ERR_BAD_INPUT_LEN, ERR_LIMIT_EXCEEDED, ERR_UNINITIALIZED, MAX_INPUT_BYTES},
};

struct Session {
    instance: usize,
    generation: usize,
    current_generation: usize,
    alive: bool,
    work_limit: usize,
    machine: Machine,
}

pub(crate) struct RelaySession {
    pub(crate) actor_count: usize,
    pub(crate) live_actors: Vec<bool>,
    pub(crate) write_slots: crate::host_relay::Slots,
    pub(crate) approved_reads: Vec<StoreReadGrant>,
    pub(crate) router: CheckedRelayRouter,
}

pub(crate) type HostOps = BTreeMap<usize, (u8, String)>;

struct HostOpSession {
    actor_count: usize,
    live_actors: Vec<bool>,
    policy: HostOpPolicy,
    grant_index: HostGrantIndex,
    op_meta: HostOps,
}

impl HostOpSession {
    fn new(input: unified::InitHostGrantsInput) -> Option<Self> {
        if input.actor_count == 0 || input.actor_count > unified::MAX_VEC_LEN {
            return None;
        }
        let mut declared_slots: BTreeMap<(usize, usize, usize), usize> = BTreeMap::new();
        for (slot, g) in input.declared.iter().enumerate() {
            declared_slots
                .entry((g.actor_id, g.op_kind, g.target_id))
                .or_insert(slot);
        }
        let mut grant_index = BTreeMap::new();
        for (approved_slot, g) in input.approved.iter().enumerate() {
            let key = (g.actor_id, g.op_kind, g.target_id);
            if let Some(&declared_slot) = declared_slots.get(&key) {
                grant_index
                    .entry(key)
                    .or_insert((declared_slot, approved_slot));
            }
        }
        Self::indexed(input, HostGrantIndex::Dual(grant_index))
    }

    fn from_scoped(input: unified::ScopedHostOperations) -> Option<Self> {
        // The checked admission kernel takes two vectors. Every scoped
        // grant occupies the same slot on both sides by construction.
        let mut index = BTreeMap::new();
        for (slot, g) in input.grants.iter().enumerate() {
            let key = (
                u32::try_from(g.actor_id).ok()?,
                u32::try_from(g.op_kind).ok()?,
            );
            if g.target_id != 0 || index.insert(key, slot).is_some() {
                return None;
            }
        }
        Self::indexed(
            unified::InitHostGrantsInput {
                actor_count: input.actor_count,
                declared: input.grants.clone(),
                approved: input.grants,
                op_meta: input.op_meta,
            },
            HostGrantIndex::Scoped(index),
        )
    }

    fn indexed(input: unified::InitHostGrantsInput, grant_index: HostGrantIndex) -> Option<Self> {
        let mut op_meta = HostOps::new();
        for meta in input.op_meta {
            let bytes = meta.op_name.as_bytes();
            if meta.op_kind == 0
                || meta.replay_class > unified::HOST_OP_REPLAY_SESSION
                || bytes.is_empty()
                || bytes[0].is_ascii_whitespace()
                || bytes[bytes.len() - 1].is_ascii_whitespace()
                || bytes.iter().any(|&b| b < 0x20 || b == 0x7f)
            {
                return None;
            }
            if op_meta
                .insert(meta.op_kind, (meta.replay_class, meta.op_name))
                .is_some()
            {
                return None;
            }
        }
        Some(Self {
            actor_count: input.actor_count,
            live_actors: vec![true; input.actor_count],
            policy: HostOpPolicy {
                declared: input.declared,
                approved: input.approved,
            },
            grant_index,
            op_meta,
        })
    }

    fn is_actor_live(&self, actor_idx: usize) -> bool {
        actor_idx < self.actor_count && self.live_actors.get(actor_idx).copied().unwrap_or(false)
    }

    fn retire_actor(&mut self, actor_idx: usize) -> bool {
        if let Some(live) = self.live_actors.get_mut(actor_idx) {
            *live = false;
            true
        } else {
            false
        }
    }

    fn admit_cached(
        &self,
        actor_idx: usize,
        op_kind: usize,
        target_id: usize,
        extra_live: bool,
    ) -> bool {
        let actor_live = extra_live && self.is_actor_live(actor_idx);
        if !actor_live {
            return false;
        }
        let Some((declared_slot, approved_slot)) =
            self.grant_index.slots(actor_idx, op_kind, target_id)
        else {
            return false;
        };
        let grant = HostOpGrant {
            actor_id: actor_idx,
            op_kind,
            target_id,
        };
        host_ops::admit_host_op(
            &self.policy,
            actor_live,
            &grant,
            declared_slot,
            approved_slot,
        )
    }

    fn replay_context(&self, actor_idx: usize, extra_live: bool) -> HostOpReplayContext<'_> {
        HostOpReplayContext {
            actor_live: extra_live && self.is_actor_live(actor_idx),
            policy: &self.policy,
            grant_index: &self.grant_index,
            op_meta: &self.op_meta,
        }
    }
}

// The host channel borrows the same policy and gate as the immediate path.
// Relay grants are used by store updates only, never by effect responses.
pub(crate) struct ReplayAccess<'a> {
    pub(crate) gate: &'a mut HydrationGate,
    session: Option<&'a Session>,
    hosts: Option<&'a HostOpSession>,
    operations: Option<&'a BTreeMap<GrantIdentityKey, String>>,
}

impl<'a> ReplayAccess<'a> {
    pub(crate) fn before_init(&self) -> bool {
        self.session.is_none() && self.hosts.is_none() && self.operations.is_none()
    }

    pub(crate) fn operations(&self) -> Option<(usize, &'a HostOps)> {
        self.hosts.map(|h| (h.actor_count, &h.op_meta))
    }

    pub(crate) fn context(&self, actor: usize, live: bool) -> ReplayAdmissionContext<'a> {
        let session_policy = self.session.map(|s| (s.machine.policy_ref(), s.alive));
        let active = live && self.session.is_none_or(|s| s.alive);
        ReplayAdmissionContext {
            session_policy,
            relay_reads: None,
            host_op_ctx: self.hosts.map(|h| h.replay_context(actor, active)),
            registered_grant_ops: self.operations,
            dom_live_actor: Some(live),
        }
    }
}

/// Safe Rust broker state with owned input/output linear-memory scratch buffers.
#[derive(Default)]
pub struct Broker {
    host: crate::host_wire::Channel,
    session: Option<Session>,
    relay_session: Option<RelaySession>,
    host_op_session: Option<HostOpSession>,
    replay_ops: Option<BTreeMap<GrantIdentityKey, String>>,
    dom_state: Option<DomBrokerState>,
    hydration_gate: HydrationGate,
    input: Vec<u8>,
    output: Vec<u8>,
}

impl Broker {
    pub const fn new() -> Self {
        Self {
            host: crate::host_wire::Channel::new(),
            session: None,
            relay_session: None,
            host_op_session: None,
            replay_ops: None,
            dom_state: None,
            hydration_gate: HydrationGate::new(),
            input: Vec::new(),
            output: Vec::new(),
        }
    }

    pub fn dom_state(&self) -> Option<&DomBrokerState> {
        if self.host.is_bound() {
            return self.host.dom();
        }
        self.dom_state.as_ref()
    }

    pub fn reserve_host_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > crate::host_wire::MAX_REQUEST_BYTES {
            return None;
        }
        if len > self.input.len() {
            self.input.try_reserve(len - self.input.len()).ok()?;
            self.input.resize(len, 0);
        }
        Some(self.input.as_mut_ptr())
    }

    pub fn host_step_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        let Some(bytes) = self.input.get(..len) else {
            return ERR_BAD_INPUT_LEN;
        };
        if self.dom_state.is_some() {
            return crate::host_wire::ERR_PROTOCOL;
        }
        self.host.step(
            bytes,
            &mut self.output,
            ReplayAccess {
                gate: &mut self.hydration_gate,
                session: self.session.as_ref(),
                hosts: self.host_op_session.as_ref(),
                operations: self.replay_ops.as_ref(),
            },
            self.relay_session.as_mut(),
        )
    }

    pub fn host_step_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        if self.dom_state.is_some() {
            return crate::host_wire::ERR_PROTOCOL;
        }
        self.host.step(
            bytes,
            &mut self.output,
            ReplayAccess {
                gate: &mut self.hydration_gate,
                session: self.session.as_ref(),
                hosts: self.host_op_session.as_ref(),
                operations: self.replay_ops.as_ref(),
            },
            self.relay_session.as_mut(),
        )
    }

    pub fn reserve_wfrm_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > dom_broker::MAX_WFRM_BYTES {
            return None;
        }
        if self.input.len() < len {
            self.input.resize(len, 0);
        }
        Some(self.input.as_mut_ptr())
    }

    pub fn reserve_replay_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > hydration::MAX_REPLAY_INPUT_BYTES {
            return None;
        }
        if self.input.len() < len {
            self.input.resize(len, 0);
        }
        Some(self.input.as_mut_ptr())
    }

    pub fn reserve_transport_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > transport::MAX_TRANSPORT_INPUT_BYTES {
            return None;
        }
        if self.input.len() < len {
            self.input.resize(len, 0);
        }
        Some(self.input.as_mut_ptr())
    }

    pub fn reserve_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > MAX_INPUT_BYTES {
            return None;
        }
        if self.input.len() < len {
            self.input.resize(len, 0);
        }
        Some(self.input.as_mut_ptr())
    }

    pub fn reserve_neutral_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > unified::MAX_UNIFIED_NEUTRAL_INPUT_BYTES {
            return None;
        }
        if self.input.len() < len {
            self.input.resize(len, 0);
        }
        Some(self.input.as_mut_ptr())
    }

    pub fn input_slice(&self, len: usize) -> Result<&[u8], i32> {
        if len > MAX_INPUT_BYTES || len > self.input.len() {
            return Err(ERR_BAD_INPUT_LEN);
        }
        Ok(&self.input[..len])
    }

    pub fn output(&self) -> &[u8] {
        &self.output
    }

    pub fn frame_count(&self) -> u32 {
        let len = self.session.as_ref().map_or(0, |s| s.machine.step_count());
        u32::try_from(len).unwrap_or(u32::MAX)
    }

    pub fn reset(&mut self) -> i32 {
        self.output.clear();
        if self.host.is_bound() {
            return crate::host_wire::ERR_PROTOCOL;
        }
        self.relay_session = None;
        self.host_op_session = None;
        self.replay_ops = None;
        self.dom_state = None;
        self.hydration_gate.reset();
        self.host.end_early_swaps();
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        session.machine.reset(session.instance, session.generation);
        session.current_generation = session.generation;
        session.alive = true;
        0
    }

    pub fn init_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.init_bytes_with_mode(bytes, false)
    }

    pub fn init_bytes_with_mode(&mut self, bytes: &[u8], query_only: bool) -> i32 {
        self.output.clear();
        if self.host.is_bound() {
            return crate::host_wire::ERR_PROTOCOL;
        }
        self.relay_session = None;
        self.host_op_session = None;
        self.replay_ops = None;
        self.dom_state = None;
        self.hydration_gate.reset();
        let config = match wire::decode_init(bytes) {
            Ok(c) => c,
            Err(code) => {
                self.host.end_early_swaps();
                return code;
            }
        };
        // The first successful startup can yield during capability preload.
        // Keep only the provisional slot table until the subsequent DOM bind.
        if self.session.is_some() {
            self.host.end_early_swaps();
        }
        let machine = Machine::new_with_mode(
            config.policy,
            config.plans,
            config.instance,
            config.generation,
            query_only,
        );
        self.session = Some(Session {
            instance: config.instance,
            generation: config.generation,
            current_generation: config.generation,
            alive: true,
            work_limit: config.work_limit,
            machine,
        });
        0
    }

    pub fn check_plan_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_ref() else {
            return ERR_UNINITIALIZED;
        };
        let input = match wire::decode_check_plan(bytes) {
            Ok(i) => i,
            Err(code) => return code,
        };
        let verdict =
            effect_plan::check_plan(session.machine.policy_ref(), &input.effects, input.limit);
        let code = wire::verdict_code(verdict);
        self.output.push(code as u8);
        code
    }

    pub fn step_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        if session.machine.step_count() >= (u32::MAX as usize)
            || u32::try_from(session.instance).is_err()
            || u32::try_from(session.current_generation).is_err()
        {
            return ERR_LIMIT_EXCEEDED;
        }
        // Pre-check generation u32 wire representability before mutating `session.machine`:
        // on 64-bit hosts, a `ReplaceGeneration` at `current_generation == u32::MAX` would
        // advance `machine` past `u32::MAX`, leaving subsequent `Dispatch` observations
        // unencodable in the u32 wire ABI.
        let refuse_replace_generation = session.alive
            && !session.machine.is_halted()
            && session.work_limit > 0
            && session.current_generation >= (u32::MAX as usize);
        let (obs_opt, status) = wire_frame::step_wire(
            &mut session.machine,
            bytes,
            session.work_limit,
            refuse_replace_generation,
            &mut self.output,
        );
        let Some(obs) = obs_opt else {
            self.output.clear();
            return status.err().unwrap_or(ERR_LIMIT_EXCEEDED);
        };
        let mut disposed = false;
        match obs {
            Observation::Replaced => {
                session.current_generation = session.current_generation.saturating_add(1);
            }
            Observation::Disposed => {
                session.alive = false;
                disposed = true;
            }
            _ => {}
        }
        if disposed {
            self.host.end_early_swaps();
            self.relay_session = None;
            self.host_op_session = None;
            self.replay_ops = None;
            self.dom_state = None;
            self.hydration_gate.reset();
        }
        if let Err(code) = status {
            self.output.clear();
            return code;
        }
        i32::from(wire::observation_tag(obs))
    }

    pub fn check_data_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let input = match wire::decode_check_data(bytes) {
            Ok(i) => i,
            Err(code) => return code,
        };
        let ok = authority::check_data(&input.atoms, input.limit);
        let code = i32::from(ok);
        self.output.push(u8::from(ok));
        code
    }

    pub fn admit_dispatch_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_ref() else {
            return ERR_UNINITIALIZED;
        };
        let input = match wire::decode_admit_dispatch(bytes) {
            Ok(i) => i,
            Err(code) => return code,
        };
        let Some(plan) = session.machine.plans_ref().get(input.call.grant.plan) else {
            self.output.push(0);
            return 0;
        };
        let ok = dispatch::admit_dispatch_with_mode(
            session.machine.policy_ref(),
            input.call,
            input.current,
            plan,
            &input.request,
            input.lookup,
            input.work_limit,
            session.machine.is_query_only(),
        );
        self.output.push(u8::from(ok));
        i32::from(ok)
    }

    pub fn execute_trace_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_ref() else {
            return ERR_UNINITIALIZED;
        };
        let input = match wire::decode_execute_trace(bytes) {
            Ok(i) => i,
            Err(code) => return code,
        };
        // The batch trace honours the session's SSR `query_only` mode exactly
        // like incremental `Machine::step`: non-query dispatches are denied.
        let report = mediation::execute_with_mode(
            session.machine.policy_ref(),
            session.machine.plans_ref(),
            session.instance,
            session.generation,
            &input.frames,
            input.limit,
            session.machine.is_query_only(),
        );
        let Ok(count) = i32::try_from(report.observations.len()) else {
            self.output.clear();
            return ERR_LIMIT_EXCEEDED;
        };
        if let Err(code) =
            wire::try_encode_trace_report(&mut self.output, report.complete, &report.observations)
        {
            self.output.clear();
            return code;
        }
        count
    }

    #[cfg(test)]
    fn finalize_trace_output(
        &mut self,
        complete: bool,
        observations: &[Observation],
        reported_len: usize,
    ) -> i32 {
        self.output.clear();
        if let Err(code) = wire::try_encode_trace_report(&mut self.output, complete, observations) {
            self.output.clear();
            return code;
        }
        match i32::try_from(reported_len) {
            Ok(n) => n,
            Err(_) => {
                self.output.clear();
                ERR_LIMIT_EXCEEDED
            }
        }
    }

    pub fn init_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.init_bytes(&bytes)
    }

    pub fn check_plan_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.check_plan_bytes(&bytes)
    }

    pub fn step_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.step_bytes(&bytes)
    }

    pub fn check_data_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.check_data_bytes(&bytes)
    }

    pub fn admit_dispatch_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.admit_dispatch_bytes(&bytes)
    }

    pub fn execute_trace_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.execute_trace_bytes(&bytes)
    }

    pub fn evaluate_neutral_response_bytes(&mut self, bytes: &[u8]) -> i32 {
        unified::dispatch_evaluate_neutral_response(bytes, &mut self.output)
    }

    pub fn evaluate_neutral_response_from_input(&mut self, len: usize) -> i32 {
        if len > unified::MAX_UNIFIED_NEUTRAL_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        unified::dispatch_evaluate_neutral_response(&self.input[..len], &mut self.output)
    }

    pub fn validate_credentials_bytes(&mut self, bytes: &[u8]) -> i32 {
        unified::dispatch_validate_credentials(bytes, &mut self.output)
    }

    pub fn validate_credentials_from_input(&mut self, len: usize) -> i32 {
        if len > MAX_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        let rc = unified::dispatch_validate_credentials(&self.input[..len], &mut self.output);
        // Zeroize raw credential payload bytes from broker linear memory before returning.
        self.input[..len].fill(0);
        rc
    }

    pub fn admit_host_op_bytes(&mut self, bytes: &[u8]) -> i32 {
        unified::dispatch_admit_host_op(bytes, &mut self.output)
    }

    pub fn admit_host_op_from_input(&mut self, len: usize) -> i32 {
        if len > MAX_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        unified::dispatch_admit_host_op(&self.input[..len], &mut self.output)
    }

    pub fn register_host_operations_from_input(&mut self, len: usize) -> i32 {
        let decoded = self
            .input_slice(len)
            .and_then(unified::decode_host_registration);
        self.install_host_operations(decoded)
    }

    pub fn register_host_operations_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.install_host_operations(unified::decode_host_registration(bytes))
    }

    fn install_host_operations(
        &mut self,
        decoded: Result<unified::ScopedHostOperations, i32>,
    ) -> i32 {
        self.output.clear();
        if self.host.is_bound() || self.host_op_session.is_some() {
            return crate::host_wire::ERR_PROTOCOL;
        }
        let input = match decoded {
            Ok(input) => input,
            Err(code) => return code,
        };
        for meta in &input.op_meta {
            self.output.extend((meta.op_kind as u32).to_le_bytes());
        }
        let Some(session) = HostOpSession::from_scoped(input) else {
            self.output.clear();
            return crate::host_wire::ERR_PROTOCOL;
        };
        self.host_op_session = Some(session);
        1
    }

    pub fn init_host_grants_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        if self.host.is_bound() {
            return crate::host_wire::ERR_PROTOCOL;
        }
        self.host_op_session = None;
        let input = match unified::decode_init_host_grants(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        match HostOpSession::new(input) {
            Some(sess) => {
                self.host_op_session = Some(sess);
                self.output.push(1);
                1
            }
            None => {
                self.output.push(0);
                0
            }
        }
    }

    pub fn init_host_grants_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if self.host.is_bound() {
            return crate::host_wire::ERR_PROTOCOL;
        }
        self.host_op_session = None;
        let bytes = match self.input_slice(len) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let input = match unified::decode_init_host_grants(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        match HostOpSession::new(input) {
            Some(sess) => {
                self.host_op_session = Some(sess);
                self.output.push(1);
                1
            }
            None => {
                self.output.push(0);
                0
            }
        }
    }

    pub fn admit_host_op_cached(&mut self, actor_idx: u32, op_kind: u32, target_id: u32) -> i32 {
        self.output.clear();
        let Some(host_sess) = self.host_op_session.as_ref() else {
            return ERR_UNINITIALIZED;
        };
        let (Ok(actor_usize), Ok(op_kind_usize), Ok(target_id_usize)) = (
            usize::try_from(actor_idx),
            usize::try_from(op_kind),
            usize::try_from(target_id),
        ) else {
            self.output.push(0);
            return 0;
        };
        let session_alive = self.session.as_ref().is_none_or(|s| s.alive);
        let dom_live = self
            .dom_state()
            .is_none_or(|d| d.is_actor_live(actor_usize));
        let ok = host_sess.admit_cached(
            actor_usize,
            op_kind_usize,
            target_id_usize,
            session_alive && dom_live,
        );
        self.output.push(u8::from(ok));
        i32::from(ok)
    }

    pub fn init_replay_ops_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        self.replay_ops = None;
        let input = match hydration::decode_init_replay_ops(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        let mut map = BTreeMap::new();
        for b in input.bindings {
            let key = hydration::grant_identity_key(b.grant);
            if let Some(prev) = map.insert(key, b.op_name.clone())
                && prev != b.op_name
            {
                self.output.push(0);
                return 0;
            }
        }
        self.replay_ops = Some(map);
        self.output.push(1);
        1
    }

    pub fn init_replay_ops_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => {
                self.output.clear();
                self.replay_ops = None;
                return code;
            }
        };
        self.init_replay_ops_bytes(&bytes)
    }

    pub fn validate_slot_table_bytes(&mut self, bytes: &[u8]) -> i32 {
        unified::dispatch_validate_slot_table(bytes, &mut self.output)
    }

    pub fn validate_slot_table_from_input(&mut self, len: usize) -> i32 {
        if len > MAX_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        unified::dispatch_validate_slot_table(&self.input[..len], &mut self.output)
    }

    pub fn admit_dom_op_bytes(&mut self, bytes: &[u8]) -> i32 {
        unified::dispatch_admit_dom_op(bytes, &mut self.output)
    }

    pub fn admit_dom_op_from_input(&mut self, len: usize) -> i32 {
        if len > MAX_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        unified::dispatch_admit_dom_op(&self.input[..len], &mut self.output)
    }

    pub fn check_relay_coverage_bytes(&mut self, bytes: &[u8]) -> i32 {
        unified::dispatch_check_relay_coverage(bytes, &mut self.output)
    }

    pub fn check_relay_coverage_from_input(&mut self, len: usize) -> i32 {
        if len > MAX_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        unified::dispatch_check_relay_coverage(&self.input[..len], &mut self.output)
    }

    pub fn check_routing_tables_covered_bytes(&mut self, bytes: &[u8]) -> i32 {
        unified::dispatch_check_routing_tables(bytes, &mut self.output)
    }

    pub fn check_routing_tables_covered_from_input(&mut self, len: usize) -> i32 {
        if len > MAX_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        unified::dispatch_check_routing_tables(&self.input[..len], &mut self.output)
    }

    pub fn admit_capability_pin_bytes(&mut self, bytes: &[u8]) -> i32 {
        unified::dispatch_admit_capability_pin(bytes, &mut self.output)
    }

    pub fn admit_capability_pin_from_input(&mut self, len: usize) -> i32 {
        if len > MAX_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        unified::dispatch_admit_capability_pin(&self.input[..len], &mut self.output)
    }

    fn init_relays_decoded(&mut self, input: unified::InitRelaysInput) -> i32 {
        let write_slots = if cfg!(any(feature = "candidate-host", not(target_arch = "wasm32"))) {
            crate::host_relay::slots(&input.declared_writes, &input.approved_writes)
        } else {
            Default::default()
        };
        let approved_reads_for_budget = input.approved_reads.clone();
        match CheckedRelayRouter::new(
            input.max_relay_passes,
            input.declared_writes,
            input.approved_writes,
            input.approved_reads,
            input.declared_invalidations,
            input.approved_invalidations,
            &input.flow_graph_relays,
        ) {
            Some(router) => {
                self.relay_session = Some(RelaySession {
                    write_slots,
                    actor_count: input.actor_count,
                    live_actors: vec![true; input.actor_count],
                    approved_reads: approved_reads_for_budget,
                    router,
                });
                self.output.push(1);
                1
            }
            None => {
                self.relay_session = None;
                self.output.push(0);
                0
            }
        }
    }

    pub fn init_relays_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        if self.host.is_bound() {
            return crate::host_wire::ERR_PROTOCOL;
        }
        self.relay_session = None;
        let input = match unified::decode_init_relays(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        self.init_relays_decoded(input)
    }

    pub fn init_relays_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        if self.host.is_bound() {
            return crate::host_wire::ERR_PROTOCOL;
        }
        self.relay_session = None;
        let bytes = match self.input_slice(len) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let input = match unified::decode_init_relays(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        self.init_relays_decoded(input)
    }

    pub fn retire_actor(&mut self, actor_idx: usize) -> i32 {
        self.output.clear();
        if self.relay_session.is_none()
            && self.dom_state.is_none()
            && self.host_op_session.is_none()
        {
            return ERR_UNINITIALIZED;
        }
        let mut ok = true;
        if let Some(session) = self.relay_session.as_mut() {
            if let Some(live) = session.live_actors.get_mut(actor_idx) {
                *live = false;
            } else {
                ok = false;
            }
        }
        if let Some(dom) = self.dom_state.as_mut()
            && !dom.retire_actor(actor_idx)
        {
            ok = false;
        }
        if let Some(host_sess) = self.host_op_session.as_mut()
            && !host_sess.retire_actor(actor_idx)
        {
            ok = false;
        }
        self.output.push(u8::from(ok));
        i32::from(ok)
    }

    pub fn begin_relay_drain(&mut self) -> i32 {
        self.output.clear();
        if self.session.as_ref().is_some_and(|s| !s.alive) {
            self.relay_session = None;
            self.output.push(0);
            return 0;
        }
        let Some(relay_session) = self.relay_session.as_mut() else {
            self.output.push(0);
            return 0;
        };
        relay_session.router.reset_drain_passes();
        self.output.push(1);
        1
    }

    fn route_store_write_decoded(&mut self, input: unified::RouteStoreWriteInput) -> i32 {
        let Some(session) = self.relay_session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        match session.router.route_store_write(
            session.actor_count,
            &session.live_actors,
            &input.write,
            input.declared_slot,
            input.approved_slot,
        ) {
            Some((seq_num, recipients)) => {
                if let Err(code) = unified::encode_route_store_write_output_into(
                    &mut self.output,
                    seq_num,
                    &recipients,
                ) {
                    self.output.clear();
                    return code;
                }
                1
            }
            None => {
                self.output.push(0);
                0
            }
        }
    }

    pub fn route_store_write_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        if self.relay_session.is_none() {
            return ERR_UNINITIALIZED;
        }
        let input = match unified::decode_route_store_write(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        self.route_store_write_decoded(input)
    }

    pub fn route_store_write_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        let bytes = match self.input_slice(len) {
            Ok(s) => s,
            Err(code) => return code,
        };
        if self.relay_session.is_none() {
            return ERR_UNINITIALIZED;
        }
        let input = match unified::decode_route_store_write(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        self.route_store_write_decoded(input)
    }

    fn route_store_write_batch_decoded(
        &mut self,
        input: &unified::RouteStoreWriteBatchInput,
    ) -> i32 {
        let Some(session) = self.relay_session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        if input.writes.len() > unified::MAX_VEC_LEN {
            return ERR_LIMIT_EXCEEDED;
        }
        // Pre-check u32 wire representability for relay_seq on 64-bit hosts so
        // we never mutate router state if the encoded output would overflow u32.
        let cur_seq = session.router.relay_seq();
        if cur_seq > (u32::MAX as usize) || input.writes.len() > (u32::MAX as usize) - cur_seq {
            return ERR_LIMIT_EXCEEDED;
        }
        // Pre-check output byte budget before mutating router state.
        let max_possible_out = 9usize.saturating_add(
            input
                .writes
                .len()
                .saturating_mul(8usize.saturating_add(4usize.saturating_mul(session.actor_count))),
        );
        if max_possible_out > MAX_INPUT_BYTES {
            let mut exact_out = 9usize;
            for item in &input.writes {
                let mut recipient_count = 0usize;
                for r in 0..session.actor_count {
                    if session.live_actors[r]
                        && session
                            .approved_reads
                            .iter()
                            .any(|g| g.reader_actor == r && g.store_id == item.write.store_id)
                    {
                        recipient_count += 1;
                    }
                }
                exact_out = exact_out
                    .saturating_add(8usize.saturating_add(4usize.saturating_mul(recipient_count)));
                if exact_out > MAX_INPUT_BYTES {
                    return ERR_LIMIT_EXCEEDED;
                }
            }
        }

        let writes: Vec<(StoreWriteGrant, usize, usize)> = input
            .writes
            .iter()
            .map(|item| (item.write, item.declared_slot, item.approved_slot))
            .collect();

        match session.router.route_store_write_batch(
            session.actor_count,
            &session.live_actors,
            &writes,
        ) {
            Some(routed) => {
                if let Err(code) = unified::encode_route_store_write_batch_output_into(
                    &mut self.output,
                    input.tx_id,
                    &routed,
                ) {
                    self.output.clear();
                    return code;
                }
                1
            }
            None => {
                if let Err(code) = unified::encode_route_store_write_batch_denied_into(
                    &mut self.output,
                    input.tx_id,
                ) {
                    self.output.clear();
                    return code;
                }
                0
            }
        }
    }

    pub fn route_store_write_batch_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        if self.relay_session.is_none() {
            return ERR_UNINITIALIZED;
        }
        let input = match unified::decode_route_store_write_batch(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        self.route_store_write_batch_decoded(&input)
    }

    pub fn route_store_write_batch_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        let bytes = match self.input_slice(len) {
            Ok(s) => s,
            Err(code) => return code,
        };
        if self.relay_session.is_none() {
            return ERR_UNINITIALIZED;
        }
        let input = match unified::decode_route_store_write_batch(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        self.route_store_write_batch_decoded(&input)
    }

    /// Typed in-process entrypoint for atomic B06 store-write batch routing.
    /// Executes the exact same `CheckedRelayRouter::route_store_write_batch`
    /// admission and wire output encoder/decoder as `broker_route_store_write_batch`.
    pub fn route_store_write_batch(
        &mut self,
        input: &unified::RouteStoreWriteBatchInput,
    ) -> Result<unified::RouteStoreWriteBatchOutput, i32> {
        self.output.clear();
        if self.relay_session.is_none() {
            return Err(ERR_UNINITIALIZED);
        }
        let rc = self.route_store_write_batch_decoded(input);
        if rc < 0 {
            return Err(rc);
        }
        unified::decode_route_store_write_batch_output(&self.output)
    }

    fn route_invalidation_decoded(&mut self, input: unified::RouteInvalidationInput) -> i32 {
        let Some(session) = self.relay_session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        match session.router.route_invalidation(
            session.actor_count,
            &session.live_actors,
            input.writer_actor,
            input.op_id,
            input.when_tag,
            input.is_late,
        ) {
            Some((seq_num, targets)) => {
                if let Err(code) = unified::encode_route_invalidation_output_into(
                    &mut self.output,
                    seq_num,
                    &targets,
                ) {
                    self.output.clear();
                    return code;
                }
                1
            }
            None => {
                self.output.push(0);
                0
            }
        }
    }

    pub fn route_invalidation_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        if self.relay_session.is_none() {
            return ERR_UNINITIALIZED;
        }
        let input = match unified::decode_route_invalidation(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        self.route_invalidation_decoded(input)
    }

    pub fn route_invalidation_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        let bytes = match self.input_slice(len) {
            Ok(s) => s,
            Err(code) => return code,
        };
        if self.relay_session.is_none() {
            return ERR_UNINITIALIZED;
        }
        let input = match unified::decode_route_invalidation(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        self.route_invalidation_decoded(input)
    }

    // -----------------------------------------------------------------------
    // Stateful WFRM patch broker, SSR adopt, HydrationGate & replay admission

    pub fn init_dom_slots_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        if self.host.is_bound() {
            return crate::host_wire::ERR_PROTOCOL;
        }
        self.dom_state = None;
        let input = match dom_broker::decode_init_dom_slots(bytes) {
            Ok(v) => v,
            Err(code) => return code,
        };
        match DomBrokerState::new(input) {
            Ok(state) => {
                self.dom_state = Some(state);
                self.output.push(1);
                dom_broker::STATUS_ADMITTED
            }
            Err(code) => {
                self.output.push(0);
                code
            }
        }
    }

    pub fn init_dom_slots_from_input(&mut self, len: usize) -> i32 {
        if self.host.is_bound() {
            self.output.clear();
            return crate::host_wire::ERR_PROTOCOL;
        }
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => {
                self.output.clear();
                self.dom_state = None;
                return code;
            }
        };
        self.init_dom_slots_bytes(&bytes)
    }

    pub fn reset_actor_dom(&mut self, actor_idx: u32) -> i32 {
        self.output.clear();
        let Some(dom) = self.dom_state.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        let rc = dom.reset_actor_dom(actor_idx);
        self.output
            .push(u8::from(rc == dom_broker::STATUS_ADMITTED));
        rc
    }

    pub fn validate_frame_bytes(&mut self, actor_idx: u32, bytes: &[u8]) -> i32 {
        self.output.clear();
        let hydrating = self.hydration_gate.is_hydrating();
        let dom = match dom_broker::ensure_dom_initialized(&mut self.dom_state) {
            Ok(d) => d,
            Err(code) => return code,
        };
        let require_adopted = hydrating || dom.has_adopted_in_ns(actor_idx);
        match dom.validate_frame_with_mode(actor_idx, bytes, require_adopted) {
            Ok(patch_count) => {
                dom_broker::write_dom_ok_output(&mut self.output, patch_count);
                dom_broker::STATUS_ADMITTED
            }
            Err((code, op_idx)) => {
                dom_broker::write_dom_err_output(&mut self.output, code, op_idx);
                code
            }
        }
    }

    pub fn validate_frame_from_input(&mut self, actor_idx: u32, len: usize) -> i32 {
        if len > dom_broker::MAX_WFRM_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        let hydrating = self.hydration_gate.is_hydrating();
        let dom = match dom_broker::ensure_dom_initialized(&mut self.dom_state) {
            Ok(d) => d,
            Err(code) => {
                self.output.clear();
                return code;
            }
        };
        let require_adopted = hydrating || dom.has_adopted_in_ns(actor_idx);
        match dom.validate_frame_with_mode(actor_idx, &self.input[..len], require_adopted) {
            Ok(patch_count) => {
                dom_broker::write_dom_ok_output(&mut self.output, patch_count);
                dom_broker::STATUS_ADMITTED
            }
            Err((code, op_idx)) => {
                dom_broker::write_dom_err_output(&mut self.output, code, op_idx);
                code
            }
        }
    }

    pub fn adopt_subtree_bytes(&mut self, actor_idx: u32, bytes: &[u8]) -> i32 {
        self.output.clear();
        let dom = match dom_broker::ensure_dom_initialized(&mut self.dom_state) {
            Ok(d) => d,
            Err(code) => return code,
        };
        match dom.adopt_subtree(actor_idx, bytes) {
            Ok(node_count) => {
                dom_broker::write_dom_ok_output(&mut self.output, node_count);
                dom_broker::STATUS_ADMITTED
            }
            Err((code, node_idx)) => {
                dom_broker::write_dom_err_output(&mut self.output, code, node_idx);
                code
            }
        }
    }

    pub fn adopt_subtree_from_input(&mut self, actor_idx: u32, len: usize) -> i32 {
        if len > dom_broker::MAX_WFRM_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        let dom = match dom_broker::ensure_dom_initialized(&mut self.dom_state) {
            Ok(d) => d,
            Err(code) => {
                self.output.clear();
                return code;
            }
        };
        match dom.adopt_subtree(actor_idx, &self.input[..len]) {
            Ok(node_count) => {
                dom_broker::write_dom_ok_output(&mut self.output, node_count);
                dom_broker::STATUS_ADMITTED
            }
            Err((code, node_idx)) => {
                dom_broker::write_dom_err_output(&mut self.output, code, node_idx);
                code
            }
        }
    }

    pub fn hydration_begin(&mut self, actor_count: usize) -> i32 {
        self.output.clear();
        if self.host.is_bound()
            && (!self.hydration_gate.can_begin() || !self.host.begin(actor_count))
        {
            return hydration::ERR_HYDRATION_WRONG_STATE;
        }
        let rc = self.hydration_gate.begin(actor_count);
        self.output
            .push(u8::from(rc == dom_broker::STATUS_ADMITTED));
        rc
    }

    pub fn hydration_mark_actor_bound(&mut self, actor_idx: usize) -> i32 {
        self.output.clear();
        if self.host.is_bound() && !self.host.can_bind(actor_idx) {
            return hydration::ERR_HYDRATION_INCOMPLETE_BIND;
        }
        let rc = self.hydration_gate.mark_actor_bound(actor_idx);
        self.output
            .push(u8::from(rc == dom_broker::STATUS_ADMITTED));
        rc
    }

    pub fn hydration_confirm(&mut self, approved: bool) -> i32 {
        self.output.clear();
        let approved = approved && (!self.host.is_bound() || self.host.edits_ready());
        let rc = self.hydration_gate.confirm(approved);
        if self.host.is_bound() {
            self.host.confirm(self.hydration_gate.is_live());
        }
        self.output
            .push(u8::from(rc == dom_broker::STATUS_ADMITTED));
        rc
    }

    pub fn hydration_is_live(&self) -> i32 {
        i32::from(self.hydration_gate.is_live())
    }

    pub fn hydration_state(&self) -> u32 {
        self.hydration_gate.state_code()
    }

    pub fn admit_replay_entry_bytes(&mut self, actor_idx: u32, bytes: &[u8]) -> i32 {
        if self.host.is_bound() {
            self.output.clear();
            return crate::host_wire::ERR_PROTOCOL;
        }
        self.output.clear();
        let session_policy = self
            .session
            .as_ref()
            .map(|s| (s.machine.policy_ref(), s.alive));
        let relay_reads = self
            .relay_session
            .as_ref()
            .map(|r| (r.live_actors.as_slice(), r.approved_reads.as_slice()));
        let dom_live_actor = self
            .dom_state()
            .map(|d| usize::try_from(actor_idx).is_ok_and(|idx| d.is_actor_live(idx)));
        let host_extra_live =
            self.session.as_ref().is_none_or(|s| s.alive) && dom_live_actor != Some(false);
        let host_op_ctx = self.host_op_session.as_ref().and_then(|h| {
            usize::try_from(actor_idx)
                .ok()
                .map(|idx| h.replay_context(idx, host_extra_live))
        });
        let rc = hydration::admit_replay_entry(
            &mut self.hydration_gate,
            actor_idx,
            ReplayAdmissionContext {
                session_policy,
                relay_reads,
                host_op_ctx,
                registered_grant_ops: self.replay_ops.as_ref(),
                dom_live_actor,
            },
            bytes,
        );
        if rc == dom_broker::STATUS_ADMITTED {
            self.output.push(1);
        } else {
            self.output.push(0);
            self.output.extend_from_slice(&rc.to_le_bytes());
        }
        rc
    }

    pub fn admit_replay_entry_from_input(&mut self, actor_idx: u32, len: usize) -> i32 {
        if self.host.is_bound() {
            self.output.clear();
            return crate::host_wire::ERR_PROTOCOL;
        }
        if len > hydration::MAX_REPLAY_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        let session_policy = self
            .session
            .as_ref()
            .map(|s| (s.machine.policy_ref(), s.alive));
        let relay_reads = self
            .relay_session
            .as_ref()
            .map(|r| (r.live_actors.as_slice(), r.approved_reads.as_slice()));
        let dom_live_actor = self
            .dom_state()
            .map(|d| usize::try_from(actor_idx).is_ok_and(|idx| d.is_actor_live(idx)));
        let host_extra_live =
            self.session.as_ref().is_none_or(|s| s.alive) && dom_live_actor != Some(false);
        let host_op_ctx = self.host_op_session.as_ref().and_then(|h| {
            usize::try_from(actor_idx)
                .ok()
                .map(|idx| h.replay_context(idx, host_extra_live))
        });
        let rc = hydration::admit_replay_entry(
            &mut self.hydration_gate,
            actor_idx,
            ReplayAdmissionContext {
                session_policy,
                relay_reads,
                host_op_ctx,
                registered_grant_ops: self.replay_ops.as_ref(),
                dom_live_actor,
            },
            &self.input[..len],
        );
        self.output.clear();
        if rc == dom_broker::STATUS_ADMITTED {
            self.output.push(1);
        } else {
            self.output.push(0);
            self.output.extend_from_slice(&rc.to_le_bytes());
        }
        rc
    }

    pub fn lower_transport_request_bytes(&mut self, bytes: &[u8]) -> i32 {
        transport::dispatch_lower_transport_request(bytes, &mut self.output)
    }

    pub fn lower_transport_request_from_input(&mut self, len: usize) -> i32 {
        if len > transport::MAX_TRANSPORT_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        transport::dispatch_lower_transport_request(&self.input[..len], &mut self.output)
    }

    pub fn check_request_budget_bytes(&mut self, bytes: &[u8]) -> i32 {
        transport::dispatch_check_request_budget(bytes, &mut self.output)
    }

    pub fn check_request_budget_from_input(&mut self, len: usize) -> i32 {
        if len > transport::MAX_TRANSPORT_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        transport::dispatch_check_request_budget(&self.input[..len], &mut self.output)
    }

    pub fn measure_response_headers_bytes(&mut self, bytes: &[u8]) -> i32 {
        transport::dispatch_measure_response_headers(bytes, &mut self.output)
    }

    pub fn measure_response_headers_from_input(&mut self, len: usize) -> i32 {
        if len > transport::MAX_TRANSPORT_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        transport::dispatch_measure_response_headers(&self.input[..len], &mut self.output)
    }

    pub fn match_stream_start_bytes(&mut self, bytes: &[u8]) -> i32 {
        transport::dispatch_match_stream_start(bytes, &mut self.output)
    }

    pub fn match_stream_start_from_input(&mut self, len: usize) -> i32 {
        if len > transport::MAX_TRANSPORT_INPUT_BYTES || len > self.input.len() {
            self.output.clear();
            return ERR_BAD_INPUT_LEN;
        }
        transport::dispatch_match_stream_start(&self.input[..len], &mut self.output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fetch_boundary_checked::{
        authority::Owner,
        effect_plan::{Grant, Policy},
        mediation::{Command, Frame},
    };

    #[test]
    fn step_bytes_prechecks_generation_overflow_without_mutating_machine() {
        let g = Grant {
            actor: 1,
            capability: 1,
            binding: 1,
            export: 1,
            plan: 0,
            kind: 0,
        };
        let policy = Policy {
            declared: vec![g],
            approved: vec![g],
        };
        let mut broker = Broker::new();
        let init = wire::encode_init(1, u32::MAX as usize, 100, &policy, &[]);
        assert_eq!(broker.init_bytes(&init), 0);
        assert_eq!(broker.frame_count(), 0);

        let mut replace_buf = Vec::new();
        wire::encode_frame(
            &mut replace_buf,
            &Frame {
                caller: Owner::Host,
                command: Command::ReplaceGeneration,
            },
        );
        assert_eq!(broker.step_bytes(&replace_buf), ERR_LIMIT_EXCEEDED);
        assert_eq!(
            broker.frame_count(),
            0,
            "session.machine must not be stepped on wire overflow"
        );
        assert!(broker.output().is_empty());

        // Subsequent valid step at generation == u32::MAX still succeeds cleanly.
        let mut enter_buf = Vec::new();
        wire::encode_frame(
            &mut enter_buf,
            &Frame {
                caller: Owner::Actor {
                    actor: 1,
                    instance: 1,
                    generation: u32::MAX as usize,
                },
                command: Command::Enter,
            },
        );
        assert_eq!(broker.step_bytes(&enter_buf), i32::from(wire::OBS_VALUE));
        assert_eq!(broker.frame_count(), 1);
    }

    #[test]
    fn execute_trace_clears_output_when_i32_len_conversion_fails() {
        let mut broker = Broker::new();
        let rc = broker.finalize_trace_output(
            true,
            &[Observation::Value { slot: 0 }],
            (i32::MAX as usize) + 1,
        );
        assert_eq!(rc, ERR_LIMIT_EXCEEDED);
        assert!(
            broker.output().is_empty(),
            "output must be cleared when i32::try_from fails"
        );
    }
}
