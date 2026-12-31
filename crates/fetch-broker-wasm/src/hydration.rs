//! Explicit `HydrationGate` state machine (`Hydrating -> AwaitingConfirm -> Live | Failed`)
//! and dedicated broker-mediated, payload-bound SSR replay admission
//! (`broker_admit_replay_entry`).
//!
//! Enforces:
//! - `FM-08` query-only rules (`grant.kind == 0`),
//! - actor capability grants (`effect_plan::check_grant`),
//! - per-actor host-operation grants (`actor_broker_checked::host_ops::admit_host_op`)
//!   for explicit `history` (`REPLAY_KIND_HISTORY = 4`) and `session` (`REPLAY_KIND_SESSION = 5`)
//!   replay entries,
//! - single-pass bounded RFC 8259 JSON parsing inside WASM with broker-owned ceilings
//!   and data-only confinement (`authority::check_data`) over broker-derived atoms,
//! - per-actor `effect_id` (> 0) deduplication and `op_name` <-> grant identity binding,
//! - `AI-05`/`AI-06` store-read grants without misusing `Machine::step(Return)`.

use std::collections::{BTreeMap, BTreeSet};

use actor_broker_checked::{
    host_ops::{self, HostOpGrant, HostOpPolicy},
    relay::StoreReadGrant,
};
use fetch_boundary_checked::{
    authority::{self, Atom},
    effect_plan::{self, Grant, Policy},
    wire_core,
};

use crate::{
    dom_broker::{ERR_DOM_OWNERSHIP_VIOLATION, STATUS_ADMITTED},
    unified::{HOST_OP_REPLAY_HISTORY, HOST_OP_REPLAY_SESSION},
    wire::{
        ERR_BAD_INPUT_LEN, ERR_INVALID_TAG, ERR_LIMIT_EXCEEDED, ERR_TRUNCATED, ERR_UNINITIALIZED,
        MAX_INPUT_BYTES, MAX_VEC_LEN,
    },
};

// Exported `HydrationGate` state codes (`u32`).
pub const HYDRATION_STATE_UNINITIALIZED: u32 = 0;
pub const HYDRATION_STATE_HYDRATING: u32 = 1;
pub const HYDRATION_STATE_AWAITING_CONFIRM: u32 = 2;
pub const HYDRATION_STATE_LIVE: u32 = 3;
pub const HYDRATION_STATE_FAILED: u32 = 4;

// Replay entry wire kind tags (`u8`).
pub const REPLAY_KIND_OK: u8 = 0;
pub const REPLAY_KIND_TAGGED: u8 = 1;
pub const REPLAY_KIND_ERROR: u8 = 2;
pub const REPLAY_KIND_STORE_UPDATE: u8 = 3;
pub const REPLAY_KIND_HISTORY: u8 = 4;
pub const REPLAY_KIND_SESSION: u8 = 5;

// Host-op replay outcome tags (`u8`) for `REPLAY_KIND_HISTORY` and `REPLAY_KIND_SESSION`.
pub const REPLAY_HOST_OUTCOME_OK: u8 = 0;
pub const REPLAY_HOST_OUTCOME_ERROR: u8 = 1;

// Broker-owned deterministic replay ceilings (not caller-configurable).
pub const MAX_REPLAY_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_REPLAY_META_STR_BYTES: usize = 4096;
pub const MAX_REPLAY_INPUT_BYTES: usize = MAX_REPLAY_PAYLOAD_BYTES + 65_536;
pub const MAX_REPLAY_JSON_DEPTH: usize = 64;
pub const MAX_REPLAY_JSON_ATOMS: usize = 65_536;
pub const MAX_REPLAY_ENTRIES_PER_MOUNT: usize = 65_536;

// Distinct hydration & replay rejection status codes (`< 0`).
pub const ERR_HYDRATION_WRONG_STATE: i32 = -30;
pub const ERR_HYDRATION_INCOMPLETE_BIND: i32 = -31;
pub const ERR_REPLAY_NON_QUERY: i32 = -32;
pub const ERR_REPLAY_UNAUTHORIZED_GRANT: i32 = -33;
pub const ERR_REPLAY_DATA_CONFINEMENT: i32 = -34;
pub const ERR_REPLAY_UNAUTHORIZED_STORE: i32 = -35;
pub const ERR_REPLAY_INVALID_ENTRY: i32 = -36;
pub const ERR_REPLAY_DUPLICATE_EFFECT: i32 = -37;
pub const ERR_REPLAY_MALFORMED_JSON: i32 = -38;
pub const ERR_REPLAY_OP_MISMATCH: i32 = -39;

/// Canonical grant identity key `(actor, capability, binding, export, plan)`.
pub type GrantIdentityKey = (usize, usize, usize, usize, usize);

pub fn grant_identity_key(g: Grant) -> GrantIdentityKey {
    (g.actor, g.capability, g.binding, g.export, g.plan)
}

/// Explicit mount hydration lifecycle state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HydrationState {
    #[default]
    Uninitialized,
    Hydrating,
    AwaitingConfirm,
    Live,
    Failed,
}

impl HydrationState {
    pub const fn code(self) -> u32 {
        match self {
            Self::Uninitialized => HYDRATION_STATE_UNINITIALIZED,
            Self::Hydrating => HYDRATION_STATE_HYDRATING,
            Self::AwaitingConfirm => HYDRATION_STATE_AWAITING_CONFIRM,
            Self::Live => HYDRATION_STATE_LIVE,
            Self::Failed => HYDRATION_STATE_FAILED,
        }
    }
}

/// Fail-closed hydration gate tracked in `fetch-broker-wasm` linear memory.
#[derive(Clone, Debug, Default)]
pub struct HydrationGate {
    state: HydrationState,
    actor_count: usize,
    bound_actors: Vec<bool>,
    bound_count: usize,
    replay_entries_admitted: u32,
    seen_effect_ids: BTreeSet<(usize, u32)>,
    seen_store_updates: BTreeSet<StoreKey>,
    bound_grant_ops: BTreeMap<GrantIdentityKey, String>,
}

impl HydrationGate {
    pub const fn new() -> Self {
        Self {
            state: HydrationState::Uninitialized,
            actor_count: 0,
            bound_actors: Vec::new(),
            bound_count: 0,
            replay_entries_admitted: 0,
            seen_effect_ids: BTreeSet::new(),
            seen_store_updates: BTreeSet::new(),
            bound_grant_ops: BTreeMap::new(),
        }
    }

    pub fn reset(&mut self) {
        self.state = HydrationState::Uninitialized;
        self.actor_count = 0;
        self.bound_actors.clear();
        self.bound_count = 0;
        self.replay_entries_admitted = 0;
        self.seen_effect_ids.clear();
        self.seen_store_updates.clear();
        self.bound_grant_ops.clear();
    }

    pub const fn state(&self) -> HydrationState {
        self.state
    }

    pub const fn state_code(&self) -> u32 {
        self.state.code()
    }

    pub const fn is_live(&self) -> bool {
        matches!(self.state, HydrationState::Live)
    }

    pub(crate) const fn can_begin(&self) -> bool {
        matches!(self.state, HydrationState::Uninitialized)
    }

    pub const fn is_hydrating(&self) -> bool {
        matches!(self.state, HydrationState::Hydrating)
    }

    pub const fn actor_count(&self) -> usize {
        self.actor_count
    }

    pub const fn replay_entries_admitted(&self) -> u32 {
        self.replay_entries_admitted
    }

    /// Transitions `Uninitialized -> Hydrating` for `actor_count` actors (`1..=MAX_VEC_LEN`).
    pub fn begin(&mut self, actor_count: usize) -> i32 {
        if actor_count == 0 || actor_count > MAX_VEC_LEN {
            return ERR_BAD_INPUT_LEN;
        }
        if !matches!(self.state, HydrationState::Uninitialized) {
            return ERR_HYDRATION_WRONG_STATE;
        }
        self.state = HydrationState::Hydrating;
        self.actor_count = actor_count;
        self.bound_actors = vec![false; actor_count];
        self.bound_count = 0;
        self.replay_entries_admitted = 0;
        self.seen_effect_ids.clear();
        self.seen_store_updates.clear();
        self.bound_grant_ops.clear();
        STATUS_ADMITTED
    }

    /// Marks `actor_idx` bound/adopted. When every actor `0..actor_count` is bound,
    /// transitions `Hydrating -> AwaitingConfirm`.
    pub fn mark_actor_bound(&mut self, actor_idx: usize) -> i32 {
        if !matches!(self.state, HydrationState::Hydrating) {
            return ERR_HYDRATION_WRONG_STATE;
        }
        let Some(bound) = self.bound_actors.get_mut(actor_idx) else {
            return ERR_DOM_OWNERSHIP_VIOLATION;
        };
        if !*bound {
            *bound = true;
            self.bound_count += 1;
        }
        if self.bound_count == self.actor_count {
            self.state = HydrationState::AwaitingConfirm;
        }
        STATUS_ADMITTED
    }

    /// Finalizes hydration confirmation (`approved = true` transitions `AwaitingConfirm -> Live`;
    /// `approved = false` transitions `Hydrating | AwaitingConfirm -> Failed`).
    /// Calling `confirm(true)` before all actors are bound fails closed into `Failed`.
    pub fn confirm(&mut self, approved: bool) -> i32 {
        match (self.state, approved) {
            (HydrationState::AwaitingConfirm, true) => {
                self.state = HydrationState::Live;
                STATUS_ADMITTED
            }
            (HydrationState::Hydrating, true) => {
                self.state = HydrationState::Failed;
                ERR_HYDRATION_INCOMPLETE_BIND
            }
            (HydrationState::Hydrating | HydrationState::AwaitingConfirm, false) => {
                self.state = HydrationState::Failed;
                0
            }
            _ => ERR_HYDRATION_WRONG_STATE,
        }
    }

    pub fn record_replay_admitted(&mut self) {
        self.replay_entries_admitted = self.replay_entries_admitted.saturating_add(1);
    }
}

/// Optional one-time grant -> canonical `op_name` registration entry for
/// `broker_init_replay_ops`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantOpBinding {
    pub grant: Grant,
    pub op_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitReplayOpsInput {
    pub bindings: Vec<GrantOpBinding>,
}

pub fn decode_init_replay_ops(bytes: &[u8]) -> Result<InitReplayOpsInput, i32> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let mut pos = 0usize;
    let (count, next) = wire_core::read_count(bytes, pos, MAX_VEC_LEN)?;
    pos = next;
    let mut bindings = Vec::with_capacity(count.min(bytes.len().saturating_sub(pos) / 25));
    for _ in 0..count {
        let (grant, next) = wire_core::read_grant(bytes, pos)?;
        pos = next;
        let (op_name, next) = read_utf8_bounded(bytes, pos, MAX_REPLAY_META_STR_BYTES)?;
        pos = next;
        if !is_valid_op_name(&op_name) {
            return Err(ERR_REPLAY_INVALID_ENTRY);
        }
        bindings.push(GrantOpBinding { grant, op_name });
    }
    wire_core::finish(pos, bytes.len())?;
    Ok(InitReplayOpsInput { bindings })
}

pub fn try_encode_init_replay_ops(input: &InitReplayOpsInput) -> Result<Vec<u8>, i32> {
    if input.bindings.len() > MAX_VEC_LEN {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let mut out = Vec::new();
    wire_core::write_usize(&mut out, input.bindings.len())?;
    for b in &input.bindings {
        if !is_valid_op_name(&b.op_name) {
            return Err(ERR_REPLAY_INVALID_ENTRY);
        }
        wire_core::write_grant(&mut out, b.grant)?;
        write_utf8_bounded(&mut out, &b.op_name, MAX_REPLAY_META_STR_BYTES)?;
    }
    if out.len() > MAX_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    Ok(out)
}

pub fn encode_init_replay_ops(input: &InitReplayOpsInput) -> Vec<u8> {
    try_encode_init_replay_ops(input).expect("init replay ops wire encode overflow")
}

/// Decoded `data-wodget-replay` entry submitted to `broker_admit_replay_entry`.
///
/// Carries NO caller-supplied `data_limit` and NO caller-supplied JS atom vector:
/// the broker parses and validates the actual delivered payload bytes directly
/// against broker-owned deterministic ceilings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayEntryInput {
    QueryResponse {
        /// `REPLAY_KIND_OK` (0), `REPLAY_KIND_TAGGED` (1), or `REPLAY_KIND_ERROR` (2).
        kind: u8,
        effect_id: u32,
        grant: Grant,
        declared_slot: usize,
        approved_slot: usize,
        op_name: String,
        variant_or_code: String,
        payload_or_msg: String,
    },
    StoreUpdate {
        store_id: usize,
        relay_seq: u32,
        store_name: String,
        field_name: String,
        value_json: String,
    },
    HostOpReplay {
        /// `REPLAY_KIND_HISTORY` (4) or `REPLAY_KIND_SESSION` (5).
        kind: u8,
        /// `REPLAY_HOST_OUTCOME_OK` (0) or `REPLAY_HOST_OUTCOME_ERROR` (1).
        outcome: u8,
        effect_id: u32,
        op_kind: usize,
        target_id: usize,
        op_name: String,
        error_code: String,
        payload_or_msg: String,
    },
}

pub fn decode_replay_entry(bytes: &[u8]) -> Result<ReplayEntryInput, i32> {
    if bytes.len() > MAX_REPLAY_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let mut pos = 0usize;
    let (kind, next) = wire_core::read_u8(bytes, pos)?;
    pos = next;

    match kind {
        REPLAY_KIND_OK | REPLAY_KIND_TAGGED | REPLAY_KIND_ERROR => {
            let (effect_id_usize, next) = wire_core::read_usize(bytes, pos)?;
            pos = next;
            let effect_id = u32::try_from(effect_id_usize).map_err(|_| ERR_LIMIT_EXCEEDED)?;
            let (grant, next) = wire_core::read_grant(bytes, pos)?;
            pos = next;
            let (declared_slot, next) = wire_core::read_usize(bytes, pos)?;
            pos = next;
            let (approved_slot, next) = wire_core::read_usize(bytes, pos)?;
            pos = next;
            let (op_name, next) = read_utf8_bounded(bytes, pos, MAX_REPLAY_META_STR_BYTES)?;
            pos = next;
            let (variant_or_code, next) = read_utf8_bounded(bytes, pos, MAX_REPLAY_META_STR_BYTES)?;
            pos = next;
            let (payload_or_msg, next) = read_utf8_bounded(bytes, pos, MAX_REPLAY_PAYLOAD_BYTES)?;
            pos = next;
            wire_core::finish(pos, bytes.len())?;
            Ok(ReplayEntryInput::QueryResponse {
                kind,
                effect_id,
                grant,
                declared_slot,
                approved_slot,
                op_name,
                variant_or_code,
                payload_or_msg,
            })
        }
        REPLAY_KIND_STORE_UPDATE => {
            let (store_id, next) = wire_core::read_usize(bytes, pos)?;
            pos = next;
            let (relay_seq_usize, next) = wire_core::read_usize(bytes, pos)?;
            pos = next;
            let relay_seq = u32::try_from(relay_seq_usize).map_err(|_| ERR_LIMIT_EXCEEDED)?;
            let (store_name, next) = read_utf8_bounded(bytes, pos, MAX_REPLAY_META_STR_BYTES)?;
            pos = next;
            let (field_name, next) = read_utf8_bounded(bytes, pos, MAX_REPLAY_META_STR_BYTES)?;
            pos = next;
            let (value_json, next) = read_utf8_bounded(bytes, pos, MAX_REPLAY_PAYLOAD_BYTES)?;
            pos = next;
            wire_core::finish(pos, bytes.len())?;
            Ok(ReplayEntryInput::StoreUpdate {
                store_id,
                relay_seq,
                store_name,
                field_name,
                value_json,
            })
        }
        REPLAY_KIND_HISTORY | REPLAY_KIND_SESSION => {
            let (outcome, next) = wire_core::read_u8(bytes, pos)?;
            pos = next;
            if outcome > REPLAY_HOST_OUTCOME_ERROR {
                return Err(ERR_INVALID_TAG);
            }
            let (effect_id_usize, next) = wire_core::read_usize(bytes, pos)?;
            pos = next;
            let effect_id = u32::try_from(effect_id_usize).map_err(|_| ERR_LIMIT_EXCEEDED)?;
            let (op_kind, next) = wire_core::read_usize(bytes, pos)?;
            pos = next;
            let (target_id, next) = wire_core::read_usize(bytes, pos)?;
            pos = next;
            let (op_name, next) = read_utf8_bounded(bytes, pos, MAX_REPLAY_META_STR_BYTES)?;
            pos = next;
            let (error_code, next) = read_utf8_bounded(bytes, pos, MAX_REPLAY_META_STR_BYTES)?;
            pos = next;
            let (payload_or_msg, next) = read_utf8_bounded(bytes, pos, MAX_REPLAY_PAYLOAD_BYTES)?;
            pos = next;
            wire_core::finish(pos, bytes.len())?;
            Ok(ReplayEntryInput::HostOpReplay {
                kind,
                outcome,
                effect_id,
                op_kind,
                target_id,
                op_name,
                error_code,
                payload_or_msg,
            })
        }
        _ => Err(ERR_INVALID_TAG),
    }
}

pub fn try_encode_replay_entry(entry: &ReplayEntryInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    match entry {
        ReplayEntryInput::QueryResponse {
            kind,
            effect_id,
            grant,
            declared_slot,
            approved_slot,
            op_name,
            variant_or_code,
            payload_or_msg,
        } => {
            if *kind > REPLAY_KIND_ERROR {
                return Err(ERR_INVALID_TAG);
            }
            wire_core::write_u8(&mut out, *kind);
            wire_core::write_usize(&mut out, *effect_id as usize)?;
            wire_core::write_grant(&mut out, *grant)?;
            wire_core::write_usize(&mut out, *declared_slot)?;
            wire_core::write_usize(&mut out, *approved_slot)?;
            write_utf8_bounded(&mut out, op_name, MAX_REPLAY_META_STR_BYTES)?;
            write_utf8_bounded(&mut out, variant_or_code, MAX_REPLAY_META_STR_BYTES)?;
            write_utf8_bounded(&mut out, payload_or_msg, MAX_REPLAY_PAYLOAD_BYTES)?;
        }
        ReplayEntryInput::StoreUpdate {
            store_id,
            relay_seq,
            store_name,
            field_name,
            value_json,
        } => {
            wire_core::write_u8(&mut out, REPLAY_KIND_STORE_UPDATE);
            wire_core::write_usize(&mut out, *store_id)?;
            wire_core::write_usize(&mut out, *relay_seq as usize)?;
            write_utf8_bounded(&mut out, store_name, MAX_REPLAY_META_STR_BYTES)?;
            write_utf8_bounded(&mut out, field_name, MAX_REPLAY_META_STR_BYTES)?;
            write_utf8_bounded(&mut out, value_json, MAX_REPLAY_PAYLOAD_BYTES)?;
        }
        ReplayEntryInput::HostOpReplay {
            kind,
            outcome,
            effect_id,
            op_kind,
            target_id,
            op_name,
            error_code,
            payload_or_msg,
        } => {
            if *kind != REPLAY_KIND_HISTORY && *kind != REPLAY_KIND_SESSION {
                return Err(ERR_INVALID_TAG);
            }
            if *outcome > REPLAY_HOST_OUTCOME_ERROR {
                return Err(ERR_INVALID_TAG);
            }
            wire_core::write_u8(&mut out, *kind);
            wire_core::write_u8(&mut out, *outcome);
            wire_core::write_usize(&mut out, *effect_id as usize)?;
            wire_core::write_usize(&mut out, *op_kind)?;
            wire_core::write_usize(&mut out, *target_id)?;
            write_utf8_bounded(&mut out, op_name, MAX_REPLAY_META_STR_BYTES)?;
            write_utf8_bounded(&mut out, error_code, MAX_REPLAY_META_STR_BYTES)?;
            write_utf8_bounded(&mut out, payload_or_msg, MAX_REPLAY_PAYLOAD_BYTES)?;
        }
    }
    if out.len() > MAX_REPLAY_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    Ok(out)
}

pub fn encode_replay_entry(entry: &ReplayEntryInput) -> Vec<u8> {
    try_encode_replay_entry(entry).expect("replay entry wire encode overflow")
}

pub(crate) struct StoreObservation<'a> {
    pub(crate) store_id: usize,
    pub(crate) relay_seq: u32,
    pub(crate) store_name: &'a str,
    pub(crate) field_name: &'a str,
    pub(crate) value_json: &'a str,
}

type StoreKey = (usize, usize, u32, String);

impl HydrationGate {
    fn store_key(
        &self,
        actor: usize,
        live: &[bool],
        grants: &[StoreReadGrant],
        update: StoreObservation<'_>,
    ) -> Result<StoreKey, i32> {
        let StoreObservation {
            store_id,
            relay_seq,
            store_name,
            field_name,
            value_json,
        } = update;
        if relay_seq == 0
            || !is_valid_op_name(store_name)
            || !is_valid_op_name(field_name)
            || value_json.is_empty()
        {
            return Err(ERR_REPLAY_INVALID_ENTRY);
        }
        if live.get(actor).copied() != Some(true)
            || !grants
                .iter()
                .any(|g| g.reader_actor == actor && g.store_id == store_id)
        {
            return Err(ERR_REPLAY_UNAUTHORIZED_STORE);
        }
        let key = (actor, store_id, relay_seq, field_name.to_owned());
        if self.seen_store_updates.contains(&key) {
            return Err(ERR_REPLAY_DUPLICATE_EFFECT);
        }
        if self.seen_store_updates.len() >= MAX_REPLAY_ENTRIES_PER_MOUNT {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        parse_and_check_json_atoms(value_json)?;
        Ok(key)
    }

    // Stage only this batch's new keys. No parsed JSON or user values are retained.
    pub(crate) fn admit_stores(
        &mut self,
        actor: usize,
        live: &[bool],
        grants: &[StoreReadGrant],
        updates: Vec<StoreObservation<'_>>,
    ) -> Result<(), i32> {
        if !self.is_hydrating() || actor >= self.actor_count() || updates.is_empty() {
            return Err(ERR_HYDRATION_WRONG_STATE);
        }
        if self.seen_store_updates.len() + updates.len() > MAX_REPLAY_ENTRIES_PER_MOUNT {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        let mut keys = BTreeSet::new();
        for update in updates {
            let key = self.store_key(actor, live, grants, update)?;
            if !keys.insert(key) {
                return Err(ERR_REPLAY_DUPLICATE_EFFECT);
            }
        }
        for key in keys {
            self.seen_store_updates.insert(key);
            self.record_replay_admitted();
        }
        Ok(())
    }
}

/// Scoped registration constructs matching policy vectors and never grants
/// a target other than zero. Immediate registrations have independent slots.
pub enum HostGrantIndex {
    Scoped(BTreeMap<(u32, u32), usize>),
    Dual(BTreeMap<(usize, usize, usize), (usize, usize)>),
}

impl HostGrantIndex {
    pub fn slots(&self, actor: usize, kind: usize, target: usize) -> Option<(usize, usize)> {
        match self {
            Self::Scoped(index) if target == 0 => {
                let key = (u32::try_from(actor).ok()?, u32::try_from(kind).ok()?);
                index.get(&key).map(|&slot| (slot, slot))
            }
            Self::Scoped(_) => None,
            Self::Dual(index) => index.get(&(actor, kind, target)).copied(),
        }
    }
}

/// Borrowed view of the broker's immutable cached host-operation grant table for
/// `REPLAY_KIND_HISTORY` and `REPLAY_KIND_SESSION` admission.
pub struct HostOpReplayContext<'a> {
    pub actor_live: bool,
    pub policy: &'a HostOpPolicy,
    pub grant_index: &'a HostGrantIndex,
    pub op_meta: &'a BTreeMap<usize, (u8, String)>,
}

/// Borrowed broker session context for `admit_replay_entry`.
pub struct ReplayAdmissionContext<'a> {
    pub session_policy: Option<(&'a Policy, bool)>,
    pub relay_reads: Option<(&'a [bool], &'a [StoreReadGrant])>,
    pub host_op_ctx: Option<HostOpReplayContext<'a>>,
    pub registered_grant_ops: Option<&'a BTreeMap<GrantIdentityKey, String>>,
    pub dom_live_actor: Option<bool>,
}

/// Dedicated broker-mediated, payload-bound SSR replay admission check.
///
/// Enforces:
/// 1. `HydrationGate` is strictly in `Hydrating`.
/// 2. `actor_idx` is in-range and live across active broker tables.
/// 3. For `ok`/`tagged`/`error` query responses (`0`/`1`/`2`):
///    - `effect_id > 0` and deduplicated per actor within the hydration mount
///    - `FM-08` query-only rule (`grant.kind == 0`, rejecting mutations/streams)
///    - 1-based actor grant ownership (`grant.actor == actor_idx + 1`)
///    - Dual-approval policy check via `fetch_boundary_checked::effect_plan::check_grant`
///    - `op_name` bound to the grant identity (via `registered_grant_ops` if initialized,
///      and consistently 1:1 per hydration mount)
///    - Delivered `payload_or_msg` JSON parsed directly inside WASM under broker-owned
///      ceilings (`MAX_REPLAY_PAYLOAD_BYTES`, `MAX_REPLAY_JSON_DEPTH`, `MAX_REPLAY_JSON_ATOMS`)
///      and verified via `fetch_boundary_checked::authority::check_data` on broker-derived atoms
/// 4. For `store_update` entries (`3`):
///    - Active relay session (`broker_init_relays`) with live actor and approved
///      `StoreReadGrant { reader_actor: actor_idx, store_id }` (`AI-05`/`AI-06`)
///    - Non-zero deduplicated `(actor_idx, store_id, relay_seq, field_name)`
///    - Delivered `value_json` parsed directly inside WASM and checked via `authority::check_data`
/// 5. For `history` (`4`) and `session` (`5`) host-op replay entries:
///    - Active cached host-grant table (`broker_init_host_grants`) with matching
///      `HOST_OP_REPLAY_HISTORY` / `HOST_OP_REPLAY_SESSION` metadata and exact `op_name`
///    - Verified dual-approval admission via `actor_broker_checked::host_ops::admit_host_op`
///    - `effect_id > 0` deduplicated per actor
///    - Delivered `payload_or_msg` JSON parsed directly inside WASM and checked via `check_data`.
pub fn admit_replay_entry(
    gate: &mut HydrationGate,
    actor_idx: u32,
    ctx: ReplayAdmissionContext<'_>,
    bytes: &[u8],
) -> i32 {
    admit_source(
        gate,
        actor_idx,
        ctx,
        ReplaySource::Wire(bytes),
        |_, _, _| true,
    )
}

pub(crate) enum ReplaySource<'a> {
    Wire(&'a [u8]),
    Resolved(ReplayEntryInput),
}

pub(crate) fn admit_source(
    gate: &mut HydrationGate,
    actor_idx: u32,
    ctx: ReplayAdmissionContext<'_>,
    source: ReplaySource<'_>,
    consume: impl FnOnce(u32, &str, bool) -> bool,
) -> i32 {
    let ReplayAdmissionContext {
        session_policy,
        relay_reads,
        host_op_ctx,
        registered_grant_ops,
        dom_live_actor,
    } = ctx;
    if !gate.is_hydrating() {
        return ERR_HYDRATION_WRONG_STATE;
    }
    let Ok(actor_usize) = usize::try_from(actor_idx) else {
        return ERR_DOM_OWNERSHIP_VIOLATION;
    };
    if actor_usize >= gate.actor_count() {
        return ERR_DOM_OWNERSHIP_VIOLATION;
    }
    if dom_live_actor == Some(false) {
        return ERR_DOM_OWNERSHIP_VIOLATION;
    }

    let entry = match source {
        ReplaySource::Resolved(entry) => entry,
        ReplaySource::Wire(bytes) => match decode_replay_entry(bytes) {
            Ok(e) => e,
            Err(code) => return code,
        },
    };

    match entry {
        ReplayEntryInput::QueryResponse {
            kind,
            effect_id,
            grant,
            declared_slot,
            approved_slot,
            op_name,
            variant_or_code,
            payload_or_msg,
        } => {
            let Some((policy, session_alive)) = session_policy else {
                return ERR_UNINITIALIZED;
            };
            if !session_alive {
                return ERR_HYDRATION_WRONG_STATE;
            }
            if effect_id == 0 || !is_valid_op_name(&op_name) {
                return ERR_REPLAY_INVALID_ENTRY;
            }
            if gate.seen_effect_ids.contains(&(actor_usize, effect_id)) {
                return ERR_REPLAY_DUPLICATE_EFFECT;
            }
            if gate.seen_effect_ids.len() >= MAX_REPLAY_ENTRIES_PER_MOUNT {
                return ERR_LIMIT_EXCEEDED;
            }
            match kind {
                REPLAY_KIND_OK => {
                    if !variant_or_code.is_empty() {
                        return ERR_REPLAY_INVALID_ENTRY;
                    }
                }
                REPLAY_KIND_TAGGED | REPLAY_KIND_ERROR => {
                    if variant_or_code.is_empty() || has_control_chars(&variant_or_code) {
                        return ERR_REPLAY_INVALID_ENTRY;
                    }
                }
                _ => return ERR_REPLAY_INVALID_ENTRY,
            }
            // FM-08: replay is strictly query-only (`grant.kind == 0`).
            if grant.kind != 0 {
                return ERR_REPLAY_NON_QUERY;
            }
            // Bind 0-based `actor_idx` to 1-based `Grant.actor` (`actor_idx + 1`).
            let Some(expected_grant_actor) = actor_usize.checked_add(1) else {
                return ERR_REPLAY_UNAUTHORIZED_GRANT;
            };
            if grant.actor != expected_grant_actor {
                return ERR_REPLAY_UNAUTHORIZED_GRANT;
            }
            if !effect_plan::check_grant(policy, grant, declared_slot, approved_slot) {
                return ERR_REPLAY_UNAUTHORIZED_GRANT;
            }
            // Bind `op_name` against registered grant->op identity table (if initialized)
            // and enforce consistent 1:1 binding per grant within the hydration mount.
            let gkey = grant_identity_key(grant);
            if let Some(reg) = registered_grant_ops {
                match reg.get(&gkey) {
                    Some(expected_op) if expected_op == &op_name => {}
                    _ => return ERR_REPLAY_OP_MISMATCH,
                }
            } else if let Some(bound_op) = gate.bound_grant_ops.get(&gkey)
                && bound_op != &op_name
            {
                return ERR_REPLAY_OP_MISMATCH;
            }
            // Directly validate delivered payload bytes in WASM under broker-owned ceilings.
            match kind {
                REPLAY_KIND_OK | REPLAY_KIND_TAGGED => {
                    if let Err(code) = parse_and_check_json_atoms(&payload_or_msg) {
                        return code;
                    }
                }
                REPLAY_KIND_ERROR => {
                    if let Err(code) = check_error_message_payload(&payload_or_msg) {
                        return code;
                    }
                }
                _ => return ERR_REPLAY_INVALID_ENTRY,
            }
            if !consume(effect_id, &op_name, false) {
                return ERR_REPLAY_INVALID_ENTRY;
            }
            // Commit state only after every validation succeeds.
            gate.seen_effect_ids.insert((actor_usize, effect_id));
            if registered_grant_ops.is_none() {
                gate.bound_grant_ops.entry(gkey).or_insert(op_name);
            }
            gate.record_replay_admitted();
            STATUS_ADMITTED
        }
        ReplayEntryInput::StoreUpdate {
            store_id,
            relay_seq,
            store_name,
            field_name,
            value_json,
        } => {
            let Some((live_actors, approved_reads)) = relay_reads else {
                return ERR_UNINITIALIZED;
            };
            let update = StoreObservation {
                store_id,
                relay_seq,
                store_name: &store_name,
                field_name: &field_name,
                value_json: &value_json,
            };
            let key = match gate.store_key(actor_usize, live_actors, approved_reads, update) {
                Ok(k) => k,
                Err(code) => return code,
            };
            gate.seen_store_updates.insert(key);
            gate.record_replay_admitted();
            STATUS_ADMITTED
        }
        ReplayEntryInput::HostOpReplay {
            kind,
            outcome,
            effect_id,
            op_kind,
            target_id,
            op_name,
            error_code,
            payload_or_msg,
        } => {
            if session_policy.is_some_and(|(_, alive)| !alive) {
                return ERR_HYDRATION_WRONG_STATE;
            }
            let Some(ctx) = host_op_ctx else {
                return ERR_UNINITIALIZED;
            };
            if effect_id == 0 || op_kind == 0 || !is_valid_op_name(&op_name) {
                return ERR_REPLAY_INVALID_ENTRY;
            }
            if gate.seen_effect_ids.contains(&(actor_usize, effect_id)) {
                return ERR_REPLAY_DUPLICATE_EFFECT;
            }
            if gate.seen_effect_ids.len() >= MAX_REPLAY_ENTRIES_PER_MOUNT {
                return ERR_LIMIT_EXCEEDED;
            }
            let expected_replay_class = match kind {
                REPLAY_KIND_HISTORY => HOST_OP_REPLAY_HISTORY,
                REPLAY_KIND_SESSION => HOST_OP_REPLAY_SESSION,
                _ => return ERR_REPLAY_INVALID_ENTRY,
            };
            // Verify host-op metadata binds `op_kind` to the exact replay class and `op_name`.
            let Some((replay_class, registered_name)) = ctx.op_meta.get(&op_kind) else {
                return ERR_REPLAY_UNAUTHORIZED_GRANT;
            };
            if *replay_class != expected_replay_class {
                return ERR_REPLAY_UNAUTHORIZED_GRANT;
            }
            if registered_name != &op_name {
                return ERR_REPLAY_OP_MISMATCH;
            }
            // Verify per-actor dual-approved host-op grant through Verus-verified `admit_host_op`.
            let Some((declared_slot, approved_slot)) =
                ctx.grant_index.slots(actor_usize, op_kind, target_id)
            else {
                return ERR_REPLAY_UNAUTHORIZED_GRANT;
            };
            let grant = HostOpGrant {
                actor_id: actor_usize,
                op_kind,
                target_id,
            };
            if !host_ops::admit_host_op(
                ctx.policy,
                ctx.actor_live,
                &grant,
                declared_slot,
                approved_slot,
            ) {
                return ERR_REPLAY_UNAUTHORIZED_GRANT;
            }
            // Validate delivered payload bytes directly inside WASM.
            match outcome {
                REPLAY_HOST_OUTCOME_OK => {
                    if !error_code.is_empty() {
                        return ERR_REPLAY_INVALID_ENTRY;
                    }
                    if let Err(code) = parse_and_check_json_atoms(&payload_or_msg) {
                        return code;
                    }
                }
                REPLAY_HOST_OUTCOME_ERROR => {
                    if error_code.is_empty() || has_control_chars(&error_code) {
                        return ERR_REPLAY_INVALID_ENTRY;
                    }
                    if let Err(code) = check_error_message_payload(&payload_or_msg) {
                        return code;
                    }
                }
                _ => return ERR_REPLAY_INVALID_ENTRY,
            }
            if !consume(
                effect_id,
                &op_name,
                kind == REPLAY_KIND_HISTORY && outcome == REPLAY_HOST_OUTCOME_OK,
            ) {
                return ERR_REPLAY_INVALID_ENTRY;
            }
            gate.seen_effect_ids.insert((actor_usize, effect_id));
            gate.record_replay_admitted();
            STATUS_ADMITTED
        }
    }
}

fn check_error_message_payload(msg: &str) -> Result<(), i32> {
    if msg.len() > MAX_REPLAY_PAYLOAD_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    if msg.as_bytes().contains(&0) {
        return Err(ERR_REPLAY_INVALID_ENTRY);
    }
    let atoms = vec![Atom::Data];
    if !authority::check_data(&atoms, MAX_REPLAY_JSON_ATOMS) {
        return Err(ERR_REPLAY_DATA_CONFINEMENT);
    }
    Ok(())
}

fn is_valid_op_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_REPLAY_META_STR_BYTES {
        return false;
    }
    if bytes[0].is_ascii_whitespace() || bytes[bytes.len() - 1].is_ascii_whitespace() {
        return false;
    }
    !has_control_chars(name)
}

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

// ---------------------------------------------------------------------------
// Single-pass iterative bounded RFC 8259 JSON validator & broker atom builder

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonContainer {
    Object,
    Array,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonState {
    ExpectValue,
    AfterValue,
}

/// Strictly parses `json` as RFC 8259 JSON in a single iterative pass under
/// broker-owned limits (`MAX_REPLAY_PAYLOAD_BYTES`, `MAX_REPLAY_JSON_DEPTH`,
/// `MAX_REPLAY_JSON_ATOMS`), rejects forbidden keys (`__proto__`), constructs
/// the broker's own `Vec<Atom>`, and validates it via
/// `fetch_boundary_checked::authority::check_data`.
pub fn parse_and_check_json_atoms(json: &str) -> Result<usize, i32> {
    let bytes = json.as_bytes();
    if bytes.is_empty() {
        return Err(ERR_REPLAY_MALFORMED_JSON);
    }
    if bytes.len() > MAX_REPLAY_PAYLOAD_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }

    let mut pos = 0usize;
    let mut stack: Vec<JsonContainer> = Vec::with_capacity(16);
    let mut atoms: Vec<Atom> = Vec::with_capacity((bytes.len() / 8).clamp(1, 256));
    let mut state = JsonState::ExpectValue;

    loop {
        skip_json_ws(bytes, &mut pos);
        match state {
            JsonState::ExpectValue => {
                let Some(&b) = bytes.get(pos) else {
                    return Err(ERR_REPLAY_MALFORMED_JSON);
                };
                match b {
                    b'{' => {
                        push_data_atom(&mut atoms)?;
                        if stack.len() >= MAX_REPLAY_JSON_DEPTH {
                            return Err(ERR_REPLAY_DATA_CONFINEMENT);
                        }
                        pos += 1;
                        skip_json_ws(bytes, &mut pos);
                        if bytes.get(pos) == Some(&b'}') {
                            pos += 1;
                            state = JsonState::AfterValue;
                        } else {
                            parse_json_object_key_and_colon(bytes, &mut pos)?;
                            stack.push(JsonContainer::Object);
                            state = JsonState::ExpectValue;
                        }
                    }
                    b'[' => {
                        push_data_atom(&mut atoms)?;
                        if stack.len() >= MAX_REPLAY_JSON_DEPTH {
                            return Err(ERR_REPLAY_DATA_CONFINEMENT);
                        }
                        pos += 1;
                        skip_json_ws(bytes, &mut pos);
                        if bytes.get(pos) == Some(&b']') {
                            pos += 1;
                            state = JsonState::AfterValue;
                        } else {
                            stack.push(JsonContainer::Array);
                            state = JsonState::ExpectValue;
                        }
                    }
                    b'"' => {
                        push_data_atom(&mut atoms)?;
                        parse_json_string(bytes, &mut pos, false)?;
                        state = JsonState::AfterValue;
                    }
                    b't' => {
                        if bytes.get(pos..pos + 4) != Some(b"true") {
                            return Err(ERR_REPLAY_MALFORMED_JSON);
                        }
                        push_data_atom(&mut atoms)?;
                        pos += 4;
                        state = JsonState::AfterValue;
                    }
                    b'f' => {
                        if bytes.get(pos..pos + 5) != Some(b"false") {
                            return Err(ERR_REPLAY_MALFORMED_JSON);
                        }
                        push_data_atom(&mut atoms)?;
                        pos += 5;
                        state = JsonState::AfterValue;
                    }
                    b'n' => {
                        if bytes.get(pos..pos + 4) != Some(b"null") {
                            return Err(ERR_REPLAY_MALFORMED_JSON);
                        }
                        push_data_atom(&mut atoms)?;
                        pos += 4;
                        state = JsonState::AfterValue;
                    }
                    b'-' | b'0'..=b'9' => {
                        push_data_atom(&mut atoms)?;
                        parse_json_number(bytes, &mut pos)?;
                        state = JsonState::AfterValue;
                    }
                    _ => return Err(ERR_REPLAY_MALFORMED_JSON),
                }
            }
            JsonState::AfterValue => match stack.last().copied() {
                None => {
                    if pos != bytes.len() {
                        return Err(ERR_REPLAY_MALFORMED_JSON);
                    }
                    break;
                }
                Some(JsonContainer::Array) => match bytes.get(pos).copied() {
                    Some(b',') => {
                        pos += 1;
                        state = JsonState::ExpectValue;
                    }
                    Some(b']') => {
                        pos += 1;
                        stack.pop();
                        state = JsonState::AfterValue;
                    }
                    _ => return Err(ERR_REPLAY_MALFORMED_JSON),
                },
                Some(JsonContainer::Object) => match bytes.get(pos).copied() {
                    Some(b',') => {
                        pos += 1;
                        skip_json_ws(bytes, &mut pos);
                        parse_json_object_key_and_colon(bytes, &mut pos)?;
                        state = JsonState::ExpectValue;
                    }
                    Some(b'}') => {
                        pos += 1;
                        stack.pop();
                        state = JsonState::AfterValue;
                    }
                    _ => return Err(ERR_REPLAY_MALFORMED_JSON),
                },
            },
        }
    }

    if !authority::check_data(&atoms, MAX_REPLAY_JSON_ATOMS) {
        return Err(ERR_REPLAY_DATA_CONFINEMENT);
    }
    Ok(atoms.len())
}

#[inline]
fn push_data_atom(atoms: &mut Vec<Atom>) -> Result<(), i32> {
    if atoms.len() >= MAX_REPLAY_JSON_ATOMS {
        return Err(ERR_REPLAY_DATA_CONFINEMENT);
    }
    atoms.push(Atom::Data);
    Ok(())
}

#[inline]
fn skip_json_ws(bytes: &[u8], pos: &mut usize) {
    while let Some(&b) = bytes.get(*pos) {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            *pos += 1;
        } else {
            break;
        }
    }
}

fn parse_json_object_key_and_colon(bytes: &[u8], pos: &mut usize) -> Result<(), i32> {
    if bytes.get(*pos) != Some(&b'"') {
        return Err(ERR_REPLAY_MALFORMED_JSON);
    }
    parse_json_string(bytes, pos, true)?;
    skip_json_ws(bytes, pos);
    if bytes.get(*pos) != Some(&b':') {
        return Err(ERR_REPLAY_MALFORMED_JSON);
    }
    *pos += 1;
    Ok(())
}

/// Validates an RFC 8259 string literal starting at `bytes[*pos] == b'"'`.
/// When `check_forbidden_key` is true, rejects decoded `"__proto__"` keys
/// (including `\u005f`-escaped forms) with `ERR_REPLAY_DATA_CONFINEMENT`.
fn parse_json_string(bytes: &[u8], pos: &mut usize, check_forbidden_key: bool) -> Result<(), i32> {
    debug_assert_eq!(bytes.get(*pos), Some(&b'"'));
    *pos += 1;

    // Small stack buffer for checking exact decoded key == "__proto__" (9 bytes)
    // without any heap allocation.
    const PROTO_KEY: &[u8; 9] = b"__proto__";
    let mut key_buf = [0u8; 10];
    let mut key_len: usize = 0;

    while let Some(&b) = bytes.get(*pos) {
        match b {
            b'"' => {
                *pos += 1;
                if check_forbidden_key && key_len == PROTO_KEY.len() && &key_buf[..9] == PROTO_KEY {
                    return Err(ERR_REPLAY_DATA_CONFINEMENT);
                }
                return Ok(());
            }
            0x00..=0x1F => return Err(ERR_REPLAY_MALFORMED_JSON),
            b'\\' => {
                *pos += 1;
                let Some(&esc) = bytes.get(*pos) else {
                    return Err(ERR_REPLAY_MALFORMED_JSON);
                };
                match esc {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {
                        *pos += 1;
                        if check_forbidden_key {
                            let decoded = match esc {
                                b'"' => b'"',
                                b'\\' => b'\\',
                                b'/' => b'/',
                                b'b' => 0x08,
                                b'f' => 0x0C,
                                b'n' => b'\n',
                                b'r' => b'\r',
                                _ => b'\t',
                            };
                            record_key_byte(&mut key_buf, &mut key_len, decoded);
                        }
                    }
                    b'u' => {
                        *pos += 1;
                        let code_unit = read_hex4(bytes, pos)?;
                        if (0xD800..=0xDBFF).contains(&code_unit) {
                            // High surrogate must be followed by `\uXXXX` low surrogate.
                            if bytes.get(*pos) != Some(&b'\\') || bytes.get(*pos + 1) != Some(&b'u')
                            {
                                return Err(ERR_REPLAY_MALFORMED_JSON);
                            }
                            *pos += 2;
                            let low = read_hex4(bytes, pos)?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err(ERR_REPLAY_MALFORMED_JSON);
                            }
                            if check_forbidden_key {
                                // Non-ASCII astral code point cannot match "__proto__".
                                key_len = key_buf.len();
                            }
                        } else if (0xDC00..=0xDFFF).contains(&code_unit) {
                            // Lone low surrogate is invalid JSON/UTF-8.
                            return Err(ERR_REPLAY_MALFORMED_JSON);
                        } else if check_forbidden_key {
                            if code_unit <= 0x7F {
                                record_key_byte(&mut key_buf, &mut key_len, code_unit as u8);
                            } else {
                                key_len = key_buf.len();
                            }
                        }
                    }
                    _ => return Err(ERR_REPLAY_MALFORMED_JSON),
                }
            }
            _ => {
                *pos += 1;
                if check_forbidden_key {
                    record_key_byte(&mut key_buf, &mut key_len, b);
                }
            }
        }
    }
    Err(ERR_REPLAY_MALFORMED_JSON)
}

#[inline]
fn record_key_byte(buf: &mut [u8; 10], len: &mut usize, b: u8) {
    if *len < buf.len() {
        buf[*len] = b;
        *len += 1;
    }
}

fn read_hex4(bytes: &[u8], pos: &mut usize) -> Result<u16, i32> {
    let slice = bytes.get(*pos..*pos + 4).ok_or(ERR_REPLAY_MALFORMED_JSON)?;
    let mut val: u16 = 0;
    for &b in slice {
        let digit = match b {
            b'0'..=b'9' => (b - b'0') as u16,
            b'a'..=b'f' => (b - b'a' + 10) as u16,
            b'A'..=b'F' => (b - b'A' + 10) as u16,
            _ => return Err(ERR_REPLAY_MALFORMED_JSON),
        };
        val = (val << 4) | digit;
    }
    *pos += 4;
    Ok(val)
}

fn parse_json_number(bytes: &[u8], pos: &mut usize) -> Result<(), i32> {
    if bytes.get(*pos) == Some(&b'-') {
        *pos += 1;
    }
    match bytes.get(*pos).copied() {
        Some(b'0') => {
            *pos += 1;
            if bytes.get(*pos).is_some_and(|b| b.is_ascii_digit()) {
                return Err(ERR_REPLAY_MALFORMED_JSON);
            }
        }
        Some(b'1'..=b'9') => {
            *pos += 1;
            while bytes.get(*pos).is_some_and(|b| b.is_ascii_digit()) {
                *pos += 1;
            }
        }
        _ => return Err(ERR_REPLAY_MALFORMED_JSON),
    }
    if bytes.get(*pos) == Some(&b'.') {
        *pos += 1;
        if !bytes.get(*pos).is_some_and(|b| b.is_ascii_digit()) {
            return Err(ERR_REPLAY_MALFORMED_JSON);
        }
        while bytes.get(*pos).is_some_and(|b| b.is_ascii_digit()) {
            *pos += 1;
        }
    }
    if matches!(bytes.get(*pos), Some(b'e' | b'E')) {
        *pos += 1;
        if matches!(bytes.get(*pos), Some(b'+' | b'-')) {
            *pos += 1;
        }
        if !bytes.get(*pos).is_some_and(|b| b.is_ascii_digit()) {
            return Err(ERR_REPLAY_MALFORMED_JSON);
        }
        while bytes.get(*pos).is_some_and(|b| b.is_ascii_digit()) {
            *pos += 1;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Bounded UTF-8 wire helpers (supporting payloads up to `MAX_REPLAY_PAYLOAD_BYTES`)

fn read_utf8_bounded(bytes: &[u8], pos: usize, max_bytes: usize) -> Result<(String, usize), i32> {
    let (len, start) = wire_core::read_usize(bytes, pos)?;
    if len > max_bytes {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let end = start.checked_add(len).ok_or(ERR_TRUNCATED)?;
    let slice = bytes.get(start..end).ok_or(ERR_TRUNCATED)?;
    let s = std::str::from_utf8(slice).map_err(|_| ERR_INVALID_TAG)?;
    Ok((s.to_owned(), end))
}

fn write_utf8_bounded(out: &mut Vec<u8>, s: &str, max_bytes: usize) -> Result<(), i32> {
    if s.len() > max_bytes {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    wire_core::write_usize(out, s.len())?;
    out.extend_from_slice(s.as_bytes());
    Ok(())
}
