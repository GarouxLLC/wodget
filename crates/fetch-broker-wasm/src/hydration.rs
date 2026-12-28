//! Explicit `HydrationGate` state machine (`Hydrating -> AwaitingConfirm -> Live | Failed`)
//! and dedicated broker-mediated SSR replay admission (`broker_admit_replay_entry`).
//!
//! Enforces `FM-08` query-only rules, actor capability grants (`effect_plan::check_grant`),
//! payload data-only confinement (`authority::check_data`), and `AI-05`/`AI-06` store-read
//! grants without misusing `Machine::step(Return)` without a preceding `Issue`.

use actor_broker_checked::relay::StoreReadGrant;
use fetch_boundary_checked::{
    authority::{self, Atom},
    effect_plan::{self, Grant, Policy},
    wire_core, wire_frame,
};

use crate::{
    dom_broker::{ERR_DOM_OWNERSHIP_VIOLATION, MAX_WFRM_STR_BYTES, STATUS_ADMITTED},
    wire::{
        ERR_BAD_INPUT_LEN, ERR_INVALID_TAG, ERR_LIMIT_EXCEEDED, ERR_UNINITIALIZED, MAX_INPUT_BYTES,
        MAX_VEC_LEN,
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

// Distinct hydration & replay rejection status codes (`< 0`).
pub const ERR_HYDRATION_WRONG_STATE: i32 = -30;
pub const ERR_HYDRATION_INCOMPLETE_BIND: i32 = -31;
pub const ERR_REPLAY_NON_QUERY: i32 = -32;
pub const ERR_REPLAY_UNAUTHORIZED_GRANT: i32 = -33;
pub const ERR_REPLAY_DATA_CONFINEMENT: i32 = -34;
pub const ERR_REPLAY_UNAUTHORIZED_STORE: i32 = -35;
pub const ERR_REPLAY_INVALID_ENTRY: i32 = -36;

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
}

impl HydrationGate {
    pub const fn new() -> Self {
        Self {
            state: HydrationState::Uninitialized,
            actor_count: 0,
            bound_actors: Vec::new(),
            bound_count: 0,
            replay_entries_admitted: 0,
        }
    }

    pub fn reset(&mut self) {
        self.state = HydrationState::Uninitialized;
        self.actor_count = 0;
        self.bound_actors.clear();
        self.bound_count = 0;
        self.replay_entries_admitted = 0;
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

/// Decoded `data-wodget-replay` entry submitted to `broker_admit_replay_entry`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayEntryInput {
    QueryResponse {
        /// `REPLAY_KIND_OK` (0), `REPLAY_KIND_TAGGED` (1), or `REPLAY_KIND_ERROR` (2).
        kind: u8,
        effect_id: u32,
        grant: Grant,
        declared_slot: usize,
        approved_slot: usize,
        data_limit: usize,
        payload_atoms: Vec<Atom>,
        op_name: String,
        variant_or_code: String,
        payload_or_msg: String,
    },
    StoreUpdate {
        store_id: usize,
        relay_seq: u32,
        data_limit: usize,
        payload_atoms: Vec<Atom>,
        store_name: String,
        field_name: String,
        value_json: String,
    },
}

pub fn decode_replay_entry(bytes: &[u8]) -> Result<ReplayEntryInput, i32> {
    if bytes.len() > MAX_INPUT_BYTES {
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
            let (data_limit, next) = wire_core::read_usize(bytes, pos)?;
            pos = next;
            let (payload_atoms, next) = wire_frame::read_atoms(bytes, pos)?;
            pos = next;
            let (op_name, next) = read_utf8(bytes, pos, MAX_WFRM_STR_BYTES)?;
            pos = next;
            let (variant_or_code, next) = read_utf8(bytes, pos, MAX_WFRM_STR_BYTES)?;
            pos = next;
            let (payload_or_msg, next) = read_utf8(bytes, pos, MAX_WFRM_STR_BYTES)?;
            pos = next;
            wire_core::finish(pos, bytes.len())?;
            Ok(ReplayEntryInput::QueryResponse {
                kind,
                effect_id,
                grant,
                declared_slot,
                approved_slot,
                data_limit,
                payload_atoms,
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
            let (data_limit, next) = wire_core::read_usize(bytes, pos)?;
            pos = next;
            let (payload_atoms, next) = wire_frame::read_atoms(bytes, pos)?;
            pos = next;
            let (store_name, next) = read_utf8(bytes, pos, MAX_WFRM_STR_BYTES)?;
            pos = next;
            let (field_name, next) = read_utf8(bytes, pos, MAX_WFRM_STR_BYTES)?;
            pos = next;
            let (value_json, next) = read_utf8(bytes, pos, MAX_WFRM_STR_BYTES)?;
            pos = next;
            wire_core::finish(pos, bytes.len())?;
            Ok(ReplayEntryInput::StoreUpdate {
                store_id,
                relay_seq,
                data_limit,
                payload_atoms,
                store_name,
                field_name,
                value_json,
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
            data_limit,
            payload_atoms,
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
            wire_core::write_usize(&mut out, *data_limit)?;
            wire_frame::write_atoms(&mut out, payload_atoms)?;
            write_utf8(&mut out, op_name)?;
            write_utf8(&mut out, variant_or_code)?;
            write_utf8(&mut out, payload_or_msg)?;
        }
        ReplayEntryInput::StoreUpdate {
            store_id,
            relay_seq,
            data_limit,
            payload_atoms,
            store_name,
            field_name,
            value_json,
        } => {
            wire_core::write_u8(&mut out, REPLAY_KIND_STORE_UPDATE);
            wire_core::write_usize(&mut out, *store_id)?;
            wire_core::write_usize(&mut out, *relay_seq as usize)?;
            wire_core::write_usize(&mut out, *data_limit)?;
            wire_frame::write_atoms(&mut out, payload_atoms)?;
            write_utf8(&mut out, store_name)?;
            write_utf8(&mut out, field_name)?;
            write_utf8(&mut out, value_json)?;
        }
    }
    Ok(out)
}

pub fn encode_replay_entry(entry: &ReplayEntryInput) -> Vec<u8> {
    try_encode_replay_entry(entry).expect("replay entry wire encode overflow")
}

/// Dedicated broker-mediated SSR replay admission check (Deliverable 5).
///
/// Enforces:
/// 1. `HydrationGate` is strictly in `Hydrating`.
/// 2. `actor_idx` is in-range and live across active broker tables.
/// 3. For `ok`/`tagged`/`error` query responses:
///    - `FM-08` query-only rule (`grant.kind == 0`, rejecting mutations/streams)
///    - 1-based actor grant ownership (`grant.actor == actor_idx + 1`)
///    - Dual-approval policy check via `fetch_boundary_checked::effect_plan::check_grant`
///    - Data-only payload confinement via `fetch_boundary_checked::authority::check_data`
/// 4. For `store_update` entries:
///    - Active relay session (`broker_init_relays`) with live actor and approved
///      `StoreReadGrant { reader_actor: actor_idx, store_id }` (`AI-05`/`AI-06`)
///    - Data-only payload confinement via `fetch_boundary_checked::authority::check_data`
///    - Non-zero `relay_seq` and non-empty store/field/value strings.
pub fn admit_replay_entry(
    gate: &mut HydrationGate,
    actor_idx: u32,
    session_policy: Option<(&Policy, bool)>,
    relay_reads: Option<(&[bool], &[StoreReadGrant])>,
    dom_live_actor: Option<bool>,
    bytes: &[u8],
) -> i32 {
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

    let entry = match decode_replay_entry(bytes) {
        Ok(e) => e,
        Err(code) => return code,
    };

    match entry {
        ReplayEntryInput::QueryResponse {
            kind,
            effect_id: _,
            grant,
            declared_slot,
            approved_slot,
            data_limit,
            payload_atoms,
            op_name,
            variant_or_code,
            payload_or_msg: _,
        } => {
            let Some((policy, session_alive)) = session_policy else {
                return ERR_UNINITIALIZED;
            };
            if !session_alive {
                return ERR_HYDRATION_WRONG_STATE;
            }
            if op_name.is_empty() {
                return ERR_REPLAY_INVALID_ENTRY;
            }
            match kind {
                REPLAY_KIND_OK => {
                    if !variant_or_code.is_empty() {
                        return ERR_REPLAY_INVALID_ENTRY;
                    }
                }
                REPLAY_KIND_TAGGED | REPLAY_KIND_ERROR => {
                    if variant_or_code.is_empty() {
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
            if !authority::check_data(&payload_atoms, data_limit) {
                return ERR_REPLAY_DATA_CONFINEMENT;
            }
            gate.record_replay_admitted();
            STATUS_ADMITTED
        }
        ReplayEntryInput::StoreUpdate {
            store_id,
            relay_seq,
            data_limit,
            payload_atoms,
            store_name,
            field_name,
            value_json,
        } => {
            let Some((live_actors, approved_reads)) = relay_reads else {
                return ERR_UNINITIALIZED;
            };
            if relay_seq == 0
                || store_name.is_empty()
                || field_name.is_empty()
                || value_json.is_empty()
            {
                return ERR_REPLAY_INVALID_ENTRY;
            }
            if live_actors.get(actor_usize).copied() != Some(true) {
                return ERR_REPLAY_UNAUTHORIZED_STORE;
            }
            let has_read_grant = approved_reads
                .iter()
                .any(|g| g.reader_actor == actor_usize && g.store_id == store_id);
            if !has_read_grant {
                return ERR_REPLAY_UNAUTHORIZED_STORE;
            }
            if !authority::check_data(&payload_atoms, data_limit) {
                return ERR_REPLAY_DATA_CONFINEMENT;
            }
            gate.record_replay_admitted();
            STATUS_ADMITTED
        }
    }
}

fn read_utf8(bytes: &[u8], pos: usize, max_bytes: usize) -> Result<(String, usize), i32> {
    let (raw, next) = wire_core::read_bytes(bytes, pos)?;
    if raw.len() > max_bytes {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let s = String::from_utf8(raw).map_err(|_| ERR_INVALID_TAG)?;
    Ok((s, next))
}

fn write_utf8(out: &mut Vec<u8>, s: &str) -> Result<(), i32> {
    wire_core::write_bytes(out, s.as_bytes())
}
