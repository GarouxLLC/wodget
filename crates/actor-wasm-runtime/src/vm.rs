//! Deterministic, bounded Wodget Actor VM executing inside WASM linear memory.
//!
//! Handles actor state, component scope state, shared data compartments, cached
//! derived values, shared pure `$fn` functions, resumable `Await` continuations,
//! action concurrency policies, resource queries/families/cursors/invalidations,
//! and emits structured `EffectIntent`s to the host.

use crate::{
    ir_bin::{
        Action, BinaryOp, CONC_DROP, CONC_LATEST, CONC_QUEUE, CursorOptions, ERR_INVALID_TAG,
        ERR_JSON_PARSE, ERR_LIMIT_EXCEEDED, ERR_RUNTIME, EffectIntent, EventPayload, Expr,
        LIFE_SCOPE, MatchArm, MatchPattern, OP_MUTATION, OP_QUERY, OP_STREAM,
        POLICY_PREVENT_DEFAULT, POLICY_STOP_PROPAGATION, Program, Resource, Stmt, StoreUpdateInput,
        StyleParam, TypeSpec, UnaryOp, ZoneTable,
    },
    value::{
        CivilDateTime, FlatMap, FlatSet, IndexedMap, IndexedSet, MAX_LIST_ITEMS, MAX_SAFE_INT_F64,
        MAX_TEXT_BYTES, RoundingMode, ScalarSpec, Value, ValueProfile, civil_from_unix_seconds,
        date_from_ymd_f64, date_in_zone, date_parts_from_str, dec_from_number, dec_rescale,
        encode_typed_json_wire, epoch_ms_to_instant, exact_number_from_str, format_radix_int,
        instant_in_zone, instant_to_epoch_ms, int_from_dec, int_from_number, int_to_decimal,
        normalize_instant, number_to_fixed, parse_and_validate_json_with_profile,
        parse_and_validate_tagged_json_with_profile, parse_and_validate_wire_json,
        parse_dec_lenient, parse_dec_rounded, parse_exact_integer, parse_instant_parts,
        parse_int_lenient, parse_json_number, parse_json_with_profile, parse_radix_int, push_u64,
        round_f64_to_decimal_digits, validate_date, widen_decimal, zone_offset_at_utc,
    },
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

mod pure;
enum FrameBinding<'a> {
    Eager(Value),
    Lazy {
        expr: &'a Expr,
        memo: RefCell<Option<Result<Value, String>>>,
    },
}

struct LocalEnv<'a, 'b> {
    parent: Option<&'b LocalEnv<'a, 'b>>,
    base: &'b [(String, Value)],
    bindings: &'b [(String, FrameBinding<'a>)],
}

impl<'a, 'b> LocalEnv<'a, 'b> {
    fn lookup_eager_str(&self, name: &str) -> Option<&str> {
        let mut cur = Some(self);
        while let Some(env) = cur {
            for (k, b) in env.bindings.iter().rev() {
                if k == name {
                    return match b {
                        FrameBinding::Eager(v) => v.as_str(),
                        FrameBinding::Lazy { .. } => None,
                    };
                }
            }
            for (k, v) in env.base.iter().rev() {
                if k == name {
                    return v.as_str();
                }
            }
            cur = env.parent;
        }
        None
    }
}

pub const MAX_EVAL_DEPTH: usize = 128;
pub const MAX_FN_STEPS: usize = 50_000;
pub const MAX_FOLD_STEPS: usize = 100_000;
pub const MAX_ACTION_QUEUE: usize = 64;
pub const MAX_EMIT_DEPTH: usize = 32;
pub const MAX_RESOURCE_FLUSH_PASSES: usize = 8;

#[derive(Clone, Debug)]
pub struct ResourceCell {
    pub data: Value,
    pub status: String,
    pub error: Option<String>,
    pub failure_code: Option<String>,
    pub pending: bool,
    pub appending: bool,
    pub complete: bool,
    pub capped: bool,
    pub generation: u32,
    pub revision: u32,
    pub key: Option<String>,
    pub identity: Option<String>,
    pub input: Value,
    pub pages: u32,
    pub seen_cursors: Vec<String>,
    pub next_cursor: Option<String>,
    pub active_effect: Option<u32>,
}

impl Default for ResourceCell {
    fn default() -> Self {
        Self {
            data: Value::Null,
            status: "idle".to_owned(),
            error: None,
            failure_code: None,
            pending: false,
            appending: false,
            complete: false,
            capped: false,
            generation: 0,
            revision: 0,
            key: None,
            identity: None,
            input: Value::Null,
            pages: 0,
            seen_cursors: Vec::new(),
            next_cursor: None,
            active_effect: None,
        }
    }
}

impl ResourceCell {
    pub fn snapshot(&self) -> Value {
        match self.status.as_str() {
            "cancelled" => Value::variant("Cancelled", Value::Null),
            "error" => Value::variant("Failed", host_problem(self.failure_code.as_deref())),
            "ready" | "streaming" => Value::variant("Ready", self.data.clone()),
            _ => Value::variant("Pending", Value::Null),
        }
    }

    pub fn entry_value(&self, key: &str) -> Value {
        let initial_loading = self.pending && self.data.is_null();
        let refreshing = self.pending && !self.data.is_null() && !self.appending;
        Value::record(vec![
            ("key".to_owned(), Value::Text(key.to_owned())),
            ("data".to_owned(), self.data.clone()),
            ("settled".to_owned(), self.snapshot()),
            ("status".to_owned(), Value::Text(self.status.clone())),
            (
                "error".to_owned(),
                self.error
                    .as_ref()
                    .map_or(Value::Null, |e| Value::Text(e.clone())),
            ),
            ("pending".to_owned(), Value::Bool(self.pending)),
            ("initial_loading".to_owned(), Value::Bool(initial_loading)),
            ("refreshing".to_owned(), Value::Bool(refreshing)),
            ("appending".to_owned(), Value::Bool(self.appending)),
            ("complete".to_owned(), Value::Bool(self.complete)),
            ("capped".to_owned(), Value::Bool(self.capped)),
        ])
    }

    pub fn member_value(&self, member: &str) -> Value {
        match member {
            "data" => self.data.clone(),
            "settled" => self.snapshot(),
            "status" => Value::Text(self.status.clone()),
            "error" => self
                .error
                .as_ref()
                .map_or(Value::Null, |e| Value::Text(e.clone())),
            "pending" => Value::Bool(self.pending),
            "initial_loading" => Value::Bool(self.pending && self.data.is_null()),
            "refreshing" => Value::Bool(self.pending && !self.data.is_null() && !self.appending),
            "appending" => Value::Bool(self.appending),
            "complete" => Value::Bool(self.complete),
            "capped" => Value::Bool(self.capped),
            _ => Value::Null,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ResourceRuntime {
    pub root: ResourceCell,
    pub family_order: Vec<String>,
    pub members: IndexedMap<String, ResourceCell>,
    pub invalidation: u32,
    pub force: bool,
    pub force_keys: IndexedSet<String>,
}

#[derive(Clone, Debug)]
pub struct QueuedAction {
    pub args: Vec<Value>,
    pub scope_tag: Option<String>,
    pub scope_gen: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ActionRuntime {
    pub active_count: u32,
    pub error: Option<String>,
    pub queue: VecDeque<QueuedAction>,
}

#[derive(Clone, Debug)]
pub struct ActorRuntime {
    pub state: Vec<Value>,
    pub state_indices: FlatMap<String, usize>,
    pub scope_state: IndexedMap<String, FlatMap<String, Value>>,
    pub scope_generations: IndexedMap<String, u64>,
    pub next_scope_gen: u64,
    pub resources: FlatMap<String, ResourceRuntime>,
    pub actions: FlatMap<String, ActionRuntime>,
    pub ref_aliases: IndexedMap<String, String>,
    pub dirty: bool,
    pub revision: u64,
    pub derived_reads_actions: bool,
    pub derived_cache_rev: (u64, u64),
    pub derived_cache: Vec<Option<Value>>,
    pub derived_visiting: Vec<bool>,
    pub derived_evals_total: u64,
}

#[derive(Clone, Debug)]
enum ExecFrame {
    Block {
        stmts: Vec<Stmt>,
        pc: usize,
        prev_locals_len: usize,
    },
    ForLoop {
        binding: String,
        items: Vec<Value>,
        next_idx: usize,
        body: Vec<Stmt>,
        prev_locals_len: usize,
    },
}

#[derive(Clone, Debug)]
pub struct ActionExecution {
    pub actor_idx: usize,
    pub action_name: String,
    pub scope_tag: Option<String>,
    pub scope_gen: u64,
    pub locals: Vec<(String, Value)>,
    frames: Vec<ExecFrame>,
    emitted: Vec<(String, Vec<Value>)>,
}

#[derive(Clone, Debug)]
pub enum PendingEffect {
    ResourceQuery {
        actor_idx: usize,
        resource_name: String,
        family_key: Option<String>,
        generation: u32,
        append: bool,
        is_stream: bool,
        input: Value,
        operation: String,
        scope_tag: Option<String>,
        scope_gen: u64,
    },
    ActionAwait {
        actor_idx: usize,
        execution: ActionExecution,
        settled: bool,
        op_kind: u8,
        bind_name: Option<String>,
        operation: String,
        scope_tag: Option<String>,
        scope_gen: u64,
    },
    Activation {
        actor_idx: usize,
        action: String,
        arguments: Vec<Expr>,
        locals: Vec<(String, Value)>,
        scope_tag: Option<String>,
        scope_gen: u64,
        operation: String,
    },
}

impl PendingEffect {
    pub fn actor_idx(&self) -> usize {
        match self {
            Self::ResourceQuery { actor_idx, .. }
            | Self::ActionAwait { actor_idx, .. }
            | Self::Activation { actor_idx, .. } => *actor_idx,
        }
    }

    pub fn scope_owner(&self) -> (Option<&str>, u64) {
        match self {
            Self::ResourceQuery {
                scope_tag,
                scope_gen,
                ..
            }
            | Self::ActionAwait {
                scope_tag,
                scope_gen,
                ..
            }
            | Self::Activation {
                scope_tag,
                scope_gen,
                ..
            } => (scope_tag.as_deref(), *scope_gen),
        }
    }
}

pub(crate) fn is_fatal_runtime_error(err: &str) -> bool {
    matches!(
        err,
        "MATH_DOMAIN"
            | "VALUE_REJECTED"
            | "READ_DENIED"
            | "CAP_DENIED"
            | "COUNTER_OVERFLOW"
            | "TX_LIMIT_EXCEEDED"
    )
}

pub(crate) fn runtime_error_code(err: &str) -> i32 {
    if err == "TX_LIMIT_EXCEEDED" {
        ERR_LIMIT_EXCEEDED
    } else {
        ERR_RUNTIME
    }
}

pub(crate) struct ActorScopeSnapshot {
    actor_idx: usize,
    scope_state: IndexedMap<String, FlatMap<String, Value>>,
    scope_generations: IndexedMap<String, u64>,
    next_scope_gen: u64,
    next_form_owner: u32,
    revision: u64,
}

pub(crate) struct StoreBatchJournal {
    orig_commits: u32,
    orig_global_rev: u64,
    orig_dirty: Vec<bool>,
    undo: Vec<(String, String, Value, Option<u32>)>,
}

impl StoreBatchJournal {
    pub(crate) fn any_applied(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(crate) fn rollback(self, vm: &mut Vm) {
        for (store, field, prev_val, prev_seq) in self.undo.into_iter().rev() {
            if let Some(fields) = vm.data_stores.get_mut(store.as_str()) {
                fields.insert(field.clone(), prev_val);
            }
            let seq_key = (store, field);
            match prev_seq {
                Some(s) => {
                    vm.last_store_relay_seq.insert(seq_key, s);
                }
                None => {
                    vm.last_store_relay_seq.remove(&seq_key);
                }
            }
        }
        vm.state_commits_total = self.orig_commits;
        vm.global_revision = self.orig_global_rev;
        for (actor, dirty) in vm.actors.iter_mut().zip(self.orig_dirty) {
            actor.dirty = dirty;
            actor.derived_cache_rev = (0, 0);
        }
    }
}

pub(crate) struct ResourceFlushJournal {
    orig_next_effect_id: u32,
    orig_effects_emitted_total: u32,
    orig_out_effects_len: usize,
    orig_actor_meta: Vec<(u64, bool, u64)>,
    saved_resources: Vec<(usize, String, ResourceRuntime)>,
    removed_pending: Vec<(u32, PendingEffect)>,
}

impl ResourceFlushJournal {
    fn new(vm: &Vm) -> Self {
        let orig_actor_meta = vm
            .actors
            .iter()
            .map(|a| (a.revision, a.dirty, a.derived_evals_total))
            .collect();
        Self {
            orig_next_effect_id: vm.next_effect_id,
            orig_effects_emitted_total: vm.effects_emitted_total,
            orig_out_effects_len: vm.out_effects.len(),
            orig_actor_meta,
            saved_resources: Vec::new(),
            removed_pending: Vec::new(),
        }
    }

    fn record_resource(&mut self, actor_idx: usize, res_name: &str, rt: &ResourceRuntime) {
        if !self
            .saved_resources
            .iter()
            .any(|(a, n, _)| *a == actor_idx && n == res_name)
        {
            self.saved_resources
                .push((actor_idx, res_name.to_owned(), rt.clone()));
        }
    }

    pub(crate) fn rollback(self, vm: &mut Vm) {
        let end_effect_id = vm.next_effect_id;
        for id in self.orig_next_effect_id..end_effect_id {
            vm.pending_effects.remove(&id);
        }
        for (id, eff) in self.removed_pending.into_iter().rev() {
            vm.pending_effects.insert(id, eff);
        }
        vm.out_effects.truncate(self.orig_out_effects_len);
        vm.next_effect_id = self.orig_next_effect_id;
        vm.effects_emitted_total = self.orig_effects_emitted_total;
        for (actor_idx, res_name, rt) in self.saved_resources.into_iter().rev() {
            if let Some(actor) = vm.actors.get_mut(actor_idx) {
                actor.resources.insert(res_name, rt);
            }
        }
        for (actor, (rev, dirty, evals)) in vm.actors.iter_mut().zip(self.orig_actor_meta) {
            actor.revision = rev;
            actor.dirty = dirty;
            actor.derived_evals_total = evals;
            actor.derived_cache_rev = (0, 0);
        }
    }
}

#[derive(Default)]
pub struct EvalBudget {
    pub fn_steps: usize,
    pub fold_steps: usize,
    pub derived_evals: u64,
}

#[derive(Clone)]
pub struct Vm {
    pub program: Arc<Program>,
    pub actors: Vec<ActorRuntime>,
    pub data_stores: FlatMap<String, FlatMap<String, Value>>,
    pub pending_effects: IndexedMap<u32, PendingEffect>,
    pub out_effects: Vec<EffectIntent>,
    pub next_effect_id: u32,
    pub next_form_owner: u32,
    pub actions_total: u32,
    pub state_commits_total: u32,
    pub effects_emitted_total: u32,
    pub global_revision: u64,
    pub isolated_actor_idx: Option<u32>,
    pub last_store_relay_seq: FlatMap<(String, String), u32>,
    pub last_inv_relay_seq: FlatMap<String, u32>,
    pub tx_counter: u32,
    pub active_tx_id: Option<u32>,
    tx_turn_depth: u32,
    tx_turn_rollback: Option<(u32, usize)>,
    pub last_error: Option<String>,
}

impl Vm {
    pub fn new(program: Program) -> Self {
        let mut data_stores = FlatMap::new();
        for ds in &program.data_stores {
            let mut fields = FlatMap::new();
            for (k, v) in &ds.fields {
                fields.insert(k.clone(), v.clone());
            }
            data_stores.insert(ds.name.clone(), fields);
        }

        let mut next_form_owner: u32 = 1;
        let mut init_error: Option<String> = None;
        let mut actors = Vec::with_capacity(program.actors.len());
        for actor in &program.actors {
            let mut state = Vec::with_capacity(actor.state.len());
            let mut state_indices = FlatMap::new();
            for (idx, (name, initial)) in actor.state.iter().enumerate() {
                state_indices.insert(name.clone(), idx);
                let mut val = initial.clone();
                if is_form_record(&val) {
                    if let Some(next_owner) = next_form_owner.checked_add(1) {
                        val = init_form_value(val, next_form_owner);
                        next_form_owner = next_owner;
                    } else if init_error.is_none() {
                        init_error = Some("COUNTER_OVERFLOW".to_owned());
                    }
                }
                state.push(val);
            }
            let mut resources = FlatMap::new();
            for res in &actor.resources {
                resources.insert(res.name.clone(), ResourceRuntime::default());
            }
            let mut actions = FlatMap::new();
            for act in &actor.actions {
                actions.insert(act.name.clone(), ActionRuntime::default());
            }
            let derived_len = actor.derived.len();
            let derived_reads_actions = actor
                .derived
                .iter()
                .any(|(_, expr)| expr_reads_actions(expr));
            actors.push(ActorRuntime {
                state,
                state_indices,
                scope_state: IndexedMap::new(),
                scope_generations: IndexedMap::new(),
                next_scope_gen: 1,
                resources,
                actions,
                ref_aliases: IndexedMap::new(),
                dirty: true,
                revision: 1,
                derived_reads_actions,
                derived_cache_rev: (0, 0),
                derived_cache: vec![None; derived_len],
                derived_visiting: vec![false; derived_len],
                derived_evals_total: 0,
            });
        }

        Self {
            program: Arc::new(program),
            actors,
            data_stores,
            pending_effects: IndexedMap::new(),
            out_effects: Vec::new(),
            next_effect_id: 1,
            next_form_owner,
            actions_total: 0,
            state_commits_total: 0,
            effects_emitted_total: 0,
            global_revision: 1,
            isolated_actor_idx: None,
            last_store_relay_seq: FlatMap::new(),
            last_inv_relay_seq: FlatMap::new(),
            tx_counter: 0,
            active_tx_id: None,
            tx_turn_depth: 0,
            tx_turn_rollback: None,
            last_error: init_error,
        }
    }

    pub fn set_isolated_actor(&mut self, actor_idx: Option<u32>) {
        self.isolated_actor_idx = actor_idx;
    }

    /// Verifies that this VM holds a single-actor slice whose actor name
    /// exactly equals `expected_name` (without re-decoding the program) and
    /// binds it to global `actor_idx`. Fails closed by clearing
    /// `isolated_actor_idx` on empty name, non-single-actor program, or name
    /// mismatch.
    pub fn bind_isolated_actor(&mut self, actor_idx: u32, expected_name: &str) -> i32 {
        if expected_name.is_empty()
            || self.program.actors.len() != 1
            || self.program.actors[0].name != expected_name
        {
            self.isolated_actor_idx = None;
            return ERR_INVALID_TAG;
        }
        self.isolated_actor_idx = Some(actor_idx);
        0
    }

    pub fn isolated_actor(&self) -> Option<u32> {
        self.isolated_actor_idx
    }

    pub fn emitted_actor_idx(&self, local_actor_idx: usize) -> u32 {
        self.isolated_actor_idx.unwrap_or(local_actor_idx as u32)
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn clear_last_error(&mut self) {
        self.last_error = None;
    }

    pub fn take_last_error(&mut self) -> Option<String> {
        self.last_error.take()
    }

    pub(crate) fn snapshot_actor_scopes(&self, actor_idx: usize) -> ActorScopeSnapshot {
        let actor_rt = &self.actors[actor_idx];
        ActorScopeSnapshot {
            actor_idx,
            scope_state: actor_rt.scope_state.clone(),
            scope_generations: actor_rt.scope_generations.clone(),
            next_scope_gen: actor_rt.next_scope_gen,
            next_form_owner: self.next_form_owner,
            revision: actor_rt.revision,
        }
    }

    pub(crate) fn restore_actor_scopes(&mut self, snap: ActorScopeSnapshot) {
        self.next_form_owner = snap.next_form_owner;
        if let Some(actor_rt) = self.actors.get_mut(snap.actor_idx) {
            actor_rt.scope_state = snap.scope_state;
            actor_rt.scope_generations = snap.scope_generations;
            actor_rt.next_scope_gen = snap.next_scope_gen;
            actor_rt.revision = snap.revision;
            actor_rt.derived_cache_rev = (0, 0);
        }
    }

    pub(crate) fn invalidate_derived_caches(&mut self) {
        for actor in &mut self.actors {
            actor.derived_cache_rev = (0, 0);
        }
    }

    pub(crate) fn has_dead_scopes(
        &self,
        actor_idx: usize,
        live_paths: &IndexedSet<String>,
    ) -> bool {
        let Some(actor_rt) = self.actors.get(actor_idx) else {
            return false;
        };
        if actor_rt
            .scope_state
            .keys()
            .any(|path| !live_paths.contains(path.as_str()))
            || actor_rt
                .scope_generations
                .keys()
                .any(|path| !live_paths.contains(path.as_str()))
        {
            return true;
        }
        self.pending_effects.values().any(|eff| {
            if eff.actor_idx() != actor_idx {
                return false;
            }
            let (scope_tag, scope_gen) = eff.scope_owner();
            let Some(tag) = scope_tag else {
                return false;
            };
            !(scope_gen != 0
                && live_paths.contains(tag)
                && actor_rt.scope_generations.get(tag) == Some(&scope_gen))
        })
    }

    /// Explicitly seals/closes any active outbound store-write transaction.
    pub fn close_transaction(&mut self) {
        self.active_tx_id = None;
    }

    pub(crate) fn begin_tx_turn(&mut self) {
        if self.tx_turn_depth == 0 {
            self.tx_turn_rollback = Some((self.tx_counter, self.out_effects.len()));
        }
        self.tx_turn_depth = self.tx_turn_depth.saturating_add(1);
    }

    pub(crate) fn end_tx_turn(&mut self) {
        if self.tx_turn_depth > 0 {
            self.tx_turn_depth -= 1;
        }
        if self.tx_turn_depth == 0 {
            self.active_tx_id = None;
            let rollback = self.tx_turn_rollback.take();
            if self.last_error.is_some()
                && let Some((saved_tx_counter, saved_out_len)) = rollback
            {
                self.tx_counter = saved_tx_counter;
                if saved_out_len < self.out_effects.len() {
                    let before = self.out_effects.len();
                    let mut i = saved_out_len;
                    while i < self.out_effects.len() {
                        if matches!(self.out_effects[i], EffectIntent::RelayStoreWrite { .. }) {
                            self.out_effects.remove(i);
                        } else {
                            i += 1;
                        }
                    }
                    let removed = (before - self.out_effects.len()) as u32;
                    self.effects_emitted_total = self.effects_emitted_total.saturating_sub(removed);
                }
            }
        }
    }

    #[inline]
    pub(crate) fn with_tx_turn<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.begin_tx_turn();
        let out = f(self);
        self.end_tx_turn();
        out
    }

    fn fail_tx_limit_exceeded(&mut self) -> String {
        let err = "TX_LIMIT_EXCEEDED".to_owned();
        self.last_error = Some(err.clone());
        err
    }

    fn ensure_tx_id(&mut self) -> Result<u32, String> {
        if let Some(id) = self.active_tx_id {
            return Ok(id);
        }
        let next = self
            .tx_counter
            .checked_add(1)
            .ok_or_else(|| self.fail_tx_limit_exceeded())?;
        self.tx_counter = next;
        self.active_tx_id = Some(next);
        Ok(next)
    }

    fn fail_counter_overflow(&mut self) -> String {
        let err = "COUNTER_OVERFLOW".to_owned();
        self.last_error = Some(err.clone());
        err
    }

    pub fn bump_global_revision(&mut self) {
        let Some(next) = self.global_revision.checked_add(1) else {
            let _ = self.fail_counter_overflow();
            return;
        };
        self.global_revision = next;
    }

    fn mark_actor_mutated(&mut self, actor_idx: usize) {
        let Some(next) = self.actors[actor_idx].revision.checked_add(1) else {
            let _ = self.fail_counter_overflow();
            return;
        };
        let actor = &mut self.actors[actor_idx];
        actor.dirty = true;
        actor.revision = next;
    }

    fn mark_actor_action_changed(&mut self, actor_idx: usize) {
        if self.actors[actor_idx].derived_reads_actions {
            let Some(next) = self.actors[actor_idx].revision.checked_add(1) else {
                let _ = self.fail_counter_overflow();
                return;
            };
            self.actors[actor_idx].revision = next;
        }
        self.actors[actor_idx].dirty = true;
    }

    pub fn take_derived_cache(&mut self, actor_idx: usize) -> (Vec<Option<Value>>, Vec<bool>) {
        let expected_len = self
            .program
            .actors
            .get(actor_idx)
            .map_or(0, |a| a.derived.len());
        let Some(actor) = self.actors.get_mut(actor_idx) else {
            return (vec![None; expected_len], vec![false; expected_len]);
        };
        let target_rev = (actor.revision, self.global_revision);
        let mut cache = std::mem::take(&mut actor.derived_cache);
        let mut visiting = std::mem::take(&mut actor.derived_visiting);
        if actor.derived_cache_rev != target_rev || cache.len() != expected_len {
            cache.clear();
            cache.resize(expected_len, None);
            actor.derived_cache_rev = target_rev;
        }
        visiting.clear();
        visiting.resize(expected_len, false);
        (cache, visiting)
    }

    pub fn restore_derived_cache(
        &mut self,
        actor_idx: usize,
        cache: Vec<Option<Value>>,
        visiting: Vec<bool>,
    ) {
        if let Some(actor) = self.actors.get_mut(actor_idx) {
            actor.derived_cache = cache;
            actor.derived_visiting = visiting;
        }
    }

    pub fn resolve_ref(&self, actor_idx: usize, id: &str) -> String {
        let Some(actor_rt) = self.actors.get(actor_idx) else {
            return id.to_owned();
        };
        let mut current = id;
        for _ in 0..16 {
            if let Some(next) = actor_rt.ref_aliases.get(current) {
                current = next.as_str();
            } else {
                break;
            }
        }
        current.to_owned()
    }

    pub fn style_param(&self, var_name: &str) -> Option<&StyleParam> {
        self.program
            .style_params
            .iter()
            .find(|p| p.name == var_name)
    }

    pub fn take_effects(&mut self) -> Vec<EffectIntent> {
        std::mem::take(&mut self.out_effects)
    }

    fn alloc_effect_id(&mut self) -> Result<u32, String> {
        let id = self.next_effect_id;
        let next = self
            .next_effect_id
            .checked_add(1)
            .ok_or_else(|| self.fail_counter_overflow())?;
        self.next_effect_id = next;
        Ok(id)
    }

    fn push_effect(&mut self, intent: EffectIntent) {
        self.effects_emitted_total = self.effects_emitted_total.saturating_add(1);
        self.out_effects.push(intent);
    }

    pub fn ensure_scope_mounted(&mut self, actor_idx: usize, scope_path: &str) -> u64 {
        if scope_path.is_empty() {
            return 0;
        }
        let Some(actor_rt) = self.actors.get_mut(actor_idx) else {
            return 0;
        };
        if let Some(&scope_gen) = actor_rt.scope_generations.get(scope_path) {
            return scope_gen;
        }
        let scope_gen = actor_rt.next_scope_gen;
        let Some(next_gen) = scope_gen.checked_add(1) else {
            let _ = self.fail_counter_overflow();
            return 0;
        };
        actor_rt.next_scope_gen = next_gen;
        actor_rt
            .scope_generations
            .insert(scope_path.to_owned(), scope_gen);
        scope_gen
    }

    pub fn scope_generation(&self, actor_idx: usize, scope_path: &str) -> Option<u64> {
        if scope_path.is_empty() {
            return None;
        }
        self.actors
            .get(actor_idx)?
            .scope_generations
            .get(scope_path)
            .copied()
    }

    pub fn is_scope_live(&self, actor_idx: usize, scope_tag: Option<&str>, scope_gen: u64) -> bool {
        match scope_tag {
            None => true,
            Some(tag) => scope_gen != 0 && self.scope_generation(actor_idx, tag) == Some(scope_gen),
        }
    }

    fn resolve_mounted_scope(&self, actor_idx: usize, scope_path: &str) -> Option<(String, u64)> {
        if scope_path.is_empty() {
            return None;
        }
        let mut cur = scope_path;
        loop {
            if let Some(scope_gen) = self.scope_generation(actor_idx, cur) {
                return Some((cur.to_owned(), scope_gen));
            }
            match cur.rfind('/') {
                Some(idx) if idx > 0 => cur = &cur[..idx],
                _ => return None,
            }
        }
    }

    pub fn ensure_scope_initialized(&mut self, actor_idx: usize, use_id: u32, scope_path: &str) {
        if self.last_error.is_some() {
            return;
        }
        let Some(actor_rt) = self.actors.get(actor_idx) else {
            return;
        };
        let needs_mount =
            !scope_path.is_empty() && !actor_rt.scope_generations.contains_key(scope_path);
        if needs_mount && actor_rt.next_scope_gen.checked_add(1).is_none() {
            let _ = self.fail_counter_overflow();
            return;
        }
        let program = Arc::clone(&self.program);
        let defaults = program
            .actors
            .get(actor_idx)
            .and_then(|a| a.scope_fields.iter().find(|(id, _)| *id == use_id))
            .map(|(_, d)| d);
        let mut missing_forms: u32 = 0;
        let mut missing_any = false;
        if let Some(defaults) = defaults {
            let existing = self.actors[actor_idx].scope_state.get(scope_path);
            for (name, val) in defaults {
                let absent = existing.is_none_or(|entry| !entry.contains_key(name.as_str()));
                if absent {
                    missing_any = true;
                    if is_form_record(val) {
                        let Some(next_missing) = missing_forms.checked_add(1) else {
                            let _ = self.fail_counter_overflow();
                            return;
                        };
                        missing_forms = next_missing;
                    }
                }
            }
        }
        if missing_any
            && (self.next_form_owner.checked_add(missing_forms).is_none()
                || self.actors[actor_idx].revision.checked_add(1).is_none())
        {
            let _ = self.fail_counter_overflow();
            return;
        }
        self.ensure_scope_mounted(actor_idx, scope_path);
        if self.last_error.is_some() {
            return;
        }
        let Some(defaults) = defaults else {
            return;
        };
        let mut mutated = false;
        let entry = self.actors[actor_idx]
            .scope_state
            .get_or_insert_default(scope_path.to_owned());
        for (name, val) in defaults {
            if !entry.contains_key(name.as_str()) {
                let initialized = if is_form_record(val) {
                    let owner = self.next_form_owner;
                    let Some(next_owner) = self.next_form_owner.checked_add(1) else {
                        let _ = self.fail_counter_overflow();
                        return;
                    };
                    self.next_form_owner = next_owner;
                    init_form_value(val.clone(), owner)
                } else {
                    val.clone()
                };
                entry.insert(name.clone(), initialized);
                mutated = true;
            }
        }
        if mutated {
            let Some(next_rev) = self.actors[actor_idx].revision.checked_add(1) else {
                let _ = self.fail_counter_overflow();
                return;
            };
            self.actors[actor_idx].revision = next_rev;
        }
    }

    pub fn prune_dead_scopes(&mut self, actor_idx: usize, live_paths: &IndexedSet<String>) {
        if self.last_error.is_some() {
            return;
        }
        let Some(actor_rt) = self.actors.get(actor_idx) else {
            return;
        };
        let will_prune_scopes = actor_rt
            .scope_state
            .keys()
            .any(|path| !live_paths.contains(path.as_str()))
            || actor_rt
                .scope_generations
                .keys()
                .any(|path| !live_paths.contains(path.as_str()));

        // Determine stale pending effects BEFORE mutating scope_generations so all
        // counter increments can be pre-checked atomically.
        let stale_ids: Vec<u32> = self
            .pending_effects
            .iter()
            .filter_map(|(&id, eff)| {
                if eff.actor_idx() != actor_idx {
                    return None;
                }
                let (scope_tag, scope_gen) = eff.scope_owner();
                let tag = scope_tag?;
                let still_live = scope_gen != 0
                    && live_paths.contains(tag)
                    && actor_rt.scope_generations.get(tag) == Some(&scope_gen);
                (!still_live).then_some(id)
            })
            .collect();

        let mut will_cancel_action = false;
        let mut will_cancel_resource = false;
        let mut cell_rev_bumps: BTreeMap<(String, Option<String>), u32> = BTreeMap::new();
        for &id in &stale_ids {
            let Some(eff) = self.pending_effects.get(&id) else {
                continue;
            };
            match eff {
                PendingEffect::ActionAwait { .. } => {
                    will_cancel_action = true;
                }
                PendingEffect::ResourceQuery {
                    resource_name,
                    family_key,
                    generation,
                    ..
                } => {
                    will_cancel_resource = true;
                    if let Some(rt) = actor_rt.resources.get(resource_name.as_str()) {
                        let cell = match family_key {
                            Some(k) => rt.members.get(k.as_str()),
                            None => Some(&rt.root),
                        };
                        if let Some(cell) = cell
                            && cell.generation == *generation
                        {
                            let entry = cell_rev_bumps
                                .entry((resource_name.clone(), family_key.clone()))
                                .or_insert(0);
                            let Some(next_cnt) = entry.checked_add(1) else {
                                let _ = self.fail_counter_overflow();
                                return;
                            };
                            *entry = next_cnt;
                            if cell.revision.checked_add(*entry).is_none() {
                                let _ = self.fail_counter_overflow();
                                return;
                            }
                        }
                    }
                }
                PendingEffect::Activation { .. } => {}
            }
        }
        let mut actor_rev_bumps: u64 = 0;
        if will_prune_scopes {
            actor_rev_bumps += 1;
        }
        if will_cancel_action {
            if actor_rt.derived_reads_actions {
                actor_rev_bumps += 1;
            }
        } else if will_prune_scopes || will_cancel_resource {
            actor_rev_bumps += 1;
        }
        if actor_rt.revision.checked_add(actor_rev_bumps).is_none() {
            let _ = self.fail_counter_overflow();
            return;
        }

        let mut scopes_pruned = false;
        if let Some(actor_rt) = self.actors.get_mut(actor_idx) {
            let before_state = actor_rt.scope_state.len();
            actor_rt
                .scope_state
                .retain(|path, _| live_paths.contains(path.as_str()));
            let before_gens = actor_rt.scope_generations.len();
            actor_rt
                .scope_generations
                .retain(|path, _| live_paths.contains(path.as_str()));
            if actor_rt.scope_state.len() != before_state
                || actor_rt.scope_generations.len() != before_gens
            {
                actor_rt.revision = actor_rt.revision.checked_add(1).expect("pre-checked");
                scopes_pruned = true;
            }
        }

        let mut actions_to_drain: Vec<String> = Vec::new();
        let mut cancelled_any_action = false;
        for id in stale_ids {
            let Some(eff) = self.pending_effects.remove(&id) else {
                continue;
            };
            self.push_effect(EffectIntent::Cancel { effect_id: id });
            match eff {
                PendingEffect::ActionAwait { execution, .. } => {
                    if let Some(rt) = self.actors[actor_idx]
                        .actions
                        .get_mut(&execution.action_name)
                    {
                        rt.active_count = rt.active_count.saturating_sub(1);
                        if rt.active_count == 0
                            && !rt.queue.is_empty()
                            && !actions_to_drain.contains(&execution.action_name)
                        {
                            actions_to_drain.push(execution.action_name.clone());
                        }
                    }
                    cancelled_any_action = true;
                }
                PendingEffect::ResourceQuery {
                    resource_name,
                    family_key,
                    generation,
                    ..
                } => {
                    if let Some(rt) = self.actors[actor_idx].resources.get_mut(&resource_name) {
                        let cell = match &family_key {
                            Some(k) => rt.members.get_mut(k),
                            None => Some(&mut rt.root),
                        };
                        if let Some(cell) = cell
                            && cell.generation == generation
                        {
                            let next_rev = cell.revision.checked_add(1).expect("pre-checked");
                            cell.pending = false;
                            cell.appending = false;
                            cell.active_effect = None;
                            cell.status = "cancelled".to_owned();
                            cell.revision = next_rev;
                        }
                    }
                    scopes_pruned = true;
                }
                PendingEffect::Activation { .. } => {}
            }
        }

        // Prune queued actions whose owning scope has been retired.
        let live_gens: Vec<(String, u64)> = self.actors[actor_idx]
            .scope_generations
            .iter()
            .map(|(k, &v)| (k.clone(), v))
            .collect();
        for rt in self.actors[actor_idx].actions.values_mut() {
            rt.queue.retain(|q| match &q.scope_tag {
                None => true,
                Some(tag) => live_gens.iter().any(|(k, g)| k == tag && *g == q.scope_gen),
            });
        }

        if cancelled_any_action {
            self.mark_actor_action_changed(actor_idx);
        } else if scopes_pruned {
            self.mark_actor_mutated(actor_idx);
        }

        for action_name in actions_to_drain {
            if self.last_error.is_some() {
                break;
            }
            self.drain_next_queued_action(actor_idx, &action_name, 0);
        }
    }

    pub fn eval_event_policy(
        &mut self,
        actor_idx: usize,
        policy: &(Expr, Expr),
        locals: &[(String, Value)],
        interaction: &Value,
        scope_tag: &str,
        composing: bool,
    ) -> Result<u8, String> {
        let mut flags = 0u8;
        match self.eval_expr_fresh(actor_idx, &policy.0, locals, Some(interaction), scope_tag) {
            Ok(v) if v.as_bool().unwrap_or(false) => {
                flags |= POLICY_PREVENT_DEFAULT;
            }
            Ok(_) => {}
            Err(e) if is_fatal_runtime_error(&e) => return Err(e),
            Err(_) => {}
        }
        match self.eval_expr_fresh(actor_idx, &policy.1, locals, Some(interaction), scope_tag) {
            Ok(v) if v.as_bool().unwrap_or(false) => {
                flags |= POLICY_STOP_PROPAGATION;
            }
            Ok(_) => {}
            Err(e) if is_fatal_runtime_error(&e) => return Err(e),
            Err(_) => {}
        }
        if composing {
            return Ok(0);
        }
        Ok(flags)
    }

    pub fn eval_expr_fresh(
        &mut self,
        actor_idx: usize,
        expr: &Expr,
        locals: &[(String, Value)],
        interaction: Option<&Value>,
        scope_tag: &str,
    ) -> Result<Value, String> {
        let (mut derived_cache, mut derived_visiting) = self.take_derived_cache(actor_idx);
        let mut budget = EvalBudget::default();
        let res = self.eval_expr(
            actor_idx,
            expr,
            locals,
            interaction,
            scope_tag,
            &mut derived_cache,
            &mut derived_visiting,
            &mut budget,
            0,
        );
        self.restore_derived_cache(actor_idx, derived_cache, derived_visiting);
        if let Some(actor) = self.actors.get_mut(actor_idx) {
            actor.derived_evals_total = actor
                .derived_evals_total
                .saturating_add(budget.derived_evals);
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub fn eval_expr(
        &self,
        actor_idx: usize,
        expr: &Expr,
        locals: &[(String, Value)],
        interaction: Option<&Value>,
        scope_tag: &str,
        derived_cache: &mut [Option<Value>],
        derived_visiting: &mut [bool],
        budget: &mut EvalBudget,
        depth: usize,
    ) -> Result<Value, String> {
        let root_env = LocalEnv {
            parent: None,
            base: locals,
            bindings: &[],
        };
        self.eval_expr_in_env(
            actor_idx,
            expr,
            &root_env,
            interaction,
            scope_tag,
            derived_cache,
            derived_visiting,
            budget,
            depth,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_expr_in_env<'a>(
        &self,
        actor_idx: usize,
        expr: &'a Expr,
        env: &LocalEnv<'a, '_>,
        interaction: Option<&Value>,
        scope_tag: &str,
        derived_cache: &mut [Option<Value>],
        derived_visiting: &mut [bool],
        budget: &mut EvalBudget,
        depth: usize,
    ) -> Result<Value, String> {
        if depth > MAX_EVAL_DEPTH {
            return Err("evaluation depth exceeded".to_owned());
        }
        let actor_def = self
            .program
            .actors
            .get(actor_idx)
            .ok_or_else(|| "invalid actor".to_owned())?;
        let actor_rt = self
            .actors
            .get(actor_idx)
            .ok_or_else(|| "invalid actor runtime".to_owned())?;

        match expr {
            Expr::Literal(v) => Ok(v.clone()),
            Expr::SrcState { scope, index, name } => {
                if let Some(use_id) = scope {
                    let key = scope_var_name(*use_id);
                    let scope_path = env.lookup_eager_str(&key).unwrap_or(scope_tag);
                    if let Some(val) = actor_rt
                        .scope_state
                        .get(scope_path)
                        .and_then(|fields| fields.get(name))
                    {
                        return Ok(val.clone());
                    }
                    if let Some((_, defaults)) =
                        actor_def.scope_fields.iter().find(|(id, _)| id == use_id)
                        && let Some((_, val)) = defaults.iter().find(|(k, _)| k == name)
                    {
                        return Ok(val.clone());
                    }
                    Ok(Value::Null)
                } else {
                    if let Some(val) = actor_rt.state.get(*index as usize)
                        && actor_def
                            .state
                            .get(*index as usize)
                            .is_some_and(|(k, _)| k == name)
                    {
                        return Ok(val.clone());
                    }
                    if let Some(&idx) = actor_rt.state_indices.get(name) {
                        Ok(actor_rt.state[idx].clone())
                    } else {
                        Ok(Value::Null)
                    }
                }
            }
            Expr::SrcLocal { name } => {
                let mut cur = Some(env);
                while let Some(frame) = cur {
                    for (k, binding) in frame.bindings.iter().rev() {
                        if k == name {
                            return match binding {
                                FrameBinding::Eager(v) => Ok(v.clone()),
                                FrameBinding::Lazy { expr, memo } => {
                                    if let Some(cached) = memo.borrow().as_ref() {
                                        return cached.clone();
                                    }
                                    let outer_env = frame.parent.expect("Let frame has outer env");
                                    let res = self.eval_expr_in_env(
                                        actor_idx,
                                        expr,
                                        outer_env,
                                        interaction,
                                        scope_tag,
                                        derived_cache,
                                        derived_visiting,
                                        budget,
                                        depth + 1,
                                    );
                                    *memo.borrow_mut() = Some(res.clone());
                                    res
                                }
                            };
                        }
                    }
                    for (k, v) in frame.base.iter().rev() {
                        if k == name {
                            return Ok(v.clone());
                        }
                    }
                    cur = frame.parent;
                }
                Ok(Value::Null)
            }
            Expr::SrcResource { name, member } => {
                let Some(res_rt) = actor_rt.resources.get(name) else {
                    return Ok(Value::Null);
                };
                let is_family = actor_def
                    .resources
                    .iter()
                    .find(|r| &r.name == name)
                    .is_some_and(|r| r.family.is_some());
                if member == "entries" && is_family {
                    let entries = res_rt
                        .family_order
                        .iter()
                        .filter_map(|k| res_rt.members.get(k).map(|cell| cell.entry_value(k)))
                        .collect();
                    Ok(Value::list(entries))
                } else {
                    Ok(res_rt.root.member_value(member))
                }
            }
            Expr::SrcAction { name, member } => {
                let Some(act_rt) = actor_rt.actions.get(name) else {
                    return Ok(Value::Null);
                };
                match member.as_str() {
                    "pending" => Ok(Value::Bool(act_rt.active_count > 0)),
                    "error" => Ok(act_rt
                        .error
                        .as_ref()
                        .map_or(Value::Null, |e| Value::Text(e.clone()))),
                    _ => Ok(Value::Null),
                }
            }
            Expr::SrcData { store, field } => {
                if !actor_def.reads.iter().any(|r| r == store) {
                    return Err("READ_DENIED".to_owned());
                }
                Ok(self
                    .data_stores
                    .get(store)
                    .and_then(|s| s.get(field))
                    .cloned()
                    .unwrap_or(Value::Null))
            }
            Expr::SrcInteraction { .. } => Ok(interaction.cloned().unwrap_or(Value::Null)),
            Expr::Derived { index, name } => {
                let idx = actor_def
                    .derived
                    .get(*index as usize)
                    .and_then(|(n, _)| (n == name).then_some(*index as usize))
                    .or_else(|| actor_def.derived.iter().position(|(n, _)| n == name))
                    .ok_or_else(|| format!("unknown derived {name}"))?;
                if let Some(Some(cached)) = derived_cache.get(idx) {
                    return Ok(cached.clone());
                }
                if derived_visiting.get(idx).copied().unwrap_or(false) {
                    return Err("cyclic derived dependency".to_owned());
                }
                if let Some(flag) = derived_visiting.get_mut(idx) {
                    *flag = true;
                }
                budget.derived_evals = budget.derived_evals.saturating_add(1);
                let val = self.eval_expr(
                    actor_idx,
                    &actor_def.derived[idx].1,
                    &[],
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                );
                if let Some(flag) = derived_visiting.get_mut(idx) {
                    *flag = false;
                }
                let val = val?;
                if let Some(slot) = derived_cache.get_mut(idx) {
                    *slot = Some(val.clone());
                }
                Ok(val)
            }
            Expr::Binary { op, lhs, rhs } => match op {
                BinaryOp::And => {
                    let l = self.eval_expr_in_env(
                        actor_idx,
                        lhs,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    if !l.as_bool().unwrap_or(false) {
                        return Ok(Value::Bool(false));
                    }
                    let r = self.eval_expr_in_env(
                        actor_idx,
                        rhs,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    Ok(Value::Bool(r.as_bool().unwrap_or(false)))
                }
                BinaryOp::Or => {
                    let l = self.eval_expr_in_env(
                        actor_idx,
                        lhs,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    if l.as_bool().unwrap_or(false) {
                        return Ok(Value::Bool(true));
                    }
                    let r = self.eval_expr_in_env(
                        actor_idx,
                        rhs,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    Ok(Value::Bool(r.as_bool().unwrap_or(false)))
                }
                _ => {
                    let l = self.eval_expr_in_env(
                        actor_idx,
                        lhs,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    let r = self.eval_expr_in_env(
                        actor_idx,
                        rhs,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    eval_binary(*op, &l, &r)
                }
            },
            Expr::Unary { op, val } => {
                let v = self.eval_expr_in_env(
                    actor_idx,
                    val,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                match op {
                    UnaryOp::Not => Ok(Value::Bool(!v.as_bool().unwrap_or(false))),
                    UnaryOp::Neg => {
                        let n = v.as_num().ok_or_else(|| "negate non-number".to_owned())?;
                        Ok(Value::Num(-n))
                    }
                }
            }
            Expr::If { cond, yes, no } => {
                let c = self.eval_expr_in_env(
                    actor_idx,
                    cond,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                let branch = if c.as_bool().unwrap_or(false) {
                    yes
                } else {
                    no
                };
                self.eval_expr_in_env(
                    actor_idx,
                    branch,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )
            }
            Expr::Length(inner) => {
                let v = self.eval_expr_in_env(
                    actor_idx,
                    inner,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                match v {
                    Value::Text(s) => Ok(Value::Num(s.chars().count() as f64)),
                    Value::List(items) => Ok(Value::Num(items.len() as f64)),
                    _ => Ok(Value::Num(0.0)),
                }
            }
            Expr::Record(fields) => {
                let mut out = Vec::with_capacity(fields.len());
                for (k, expr) in fields {
                    let v = self.eval_expr_in_env(
                        actor_idx,
                        expr,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    out.push((k.clone(), v));
                }
                Ok(Value::record(out))
            }
            Expr::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for expr in items {
                    let v = self.eval_expr_in_env(
                        actor_idx,
                        expr,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    out.push(v);
                }
                Ok(Value::list(out))
            }
            Expr::Field { base, name } => {
                let b = self.eval_expr_in_env(
                    actor_idx,
                    base,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                Ok(b.get_field(name).cloned().unwrap_or(Value::Null))
            }
            Expr::Call { name, args } => self.eval_builtin(
                actor_idx,
                name,
                args,
                env,
                interaction,
                scope_tag,
                derived_cache,
                derived_visiting,
                budget,
                depth + 1,
            ),
            Expr::UserCall { name, args } => {
                budget.fn_steps += 1;
                if budget.fn_steps > MAX_FN_STEPS {
                    return Err("function step limit exceeded".to_owned());
                }
                let func = self
                    .program
                    .functions
                    .iter()
                    .find(|f| &f.name == name)
                    .ok_or_else(|| format!("unknown function {name}"))?;
                let mut fn_locals = Vec::with_capacity(func.params.len());
                for (param, arg_expr) in func.params.iter().zip(args.iter()) {
                    let val = self.eval_expr_in_env(
                        actor_idx,
                        arg_expr,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    fn_locals.push((param.clone(), val));
                }
                self.eval_expr(
                    actor_idx,
                    &func.body,
                    &fn_locals,
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )
            }
            Expr::Let { bindings, body } => {
                let mut frame_bindings = Vec::with_capacity(bindings.len());
                for (name, val_expr) in bindings {
                    if name.starts_with("$letlazy") {
                        frame_bindings.push((
                            name.clone(),
                            FrameBinding::Lazy {
                                expr: val_expr,
                                memo: RefCell::new(None),
                            },
                        ));
                    } else {
                        let val = self.eval_expr_in_env(
                            actor_idx,
                            val_expr,
                            env,
                            interaction,
                            scope_tag,
                            derived_cache,
                            derived_visiting,
                            budget,
                            depth + 1,
                        )?;
                        frame_bindings.push((name.clone(), FrameBinding::Eager(val)));
                    }
                }
                let child_env = LocalEnv {
                    parent: Some(env),
                    base: &[],
                    bindings: &frame_bindings,
                };
                self.eval_expr_in_env(
                    actor_idx,
                    body,
                    &child_env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )
            }
            Expr::Match {
                is_option,
                value,
                arms,
            } => {
                let val = self.eval_expr_in_env(
                    actor_idx,
                    value,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                let (arm, payload) = select_match_arm(*is_option, &val, arms)
                    .ok_or_else(|| "non-exhaustive match".to_owned())?;
                if let Some(bind) = &arm.binding {
                    let single = [(bind.clone(), FrameBinding::Eager(payload))];
                    let child_env = LocalEnv {
                        parent: Some(env),
                        base: &[],
                        bindings: &single,
                    };
                    self.eval_expr_in_env(
                        actor_idx,
                        &arm.body,
                        &child_env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )
                } else {
                    self.eval_expr_in_env(
                        actor_idx,
                        &arm.body,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )
                }
            }
            Expr::Transform {
                name,
                items,
                binding,
                body,
            } => {
                let list_val = self.eval_expr_in_env(
                    actor_idx,
                    items,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                if let Some(spec) = name.strip_prefix("$collect:") {
                    return pure::collect(spec, &self.program, &list_val, |item| {
                        let single = [(binding.clone(), FrameBinding::Eager(item.clone()))];
                        let child = LocalEnv {
                            parent: Some(env),
                            base: &[],
                            bindings: &single,
                        };
                        self.eval_expr_in_env(
                            actor_idx,
                            body,
                            &child,
                            interaction,
                            scope_tag,
                            derived_cache,
                            derived_visiting,
                            budget,
                            depth + 1,
                        )
                    });
                }
                let list = list_val
                    .as_list()
                    .ok_or_else(|| "transform expects list".to_owned())?;
                if list.len() > self.program.value_profile.limit(MAX_LIST_ITEMS) {
                    return Err("list limit exceeded".to_owned());
                }
                match name.as_str() {
                    "map" => {
                        let mut out = Vec::with_capacity(list.len());
                        for item in list {
                            let single = [(binding.clone(), FrameBinding::Eager(item.clone()))];
                            let child_env = LocalEnv {
                                parent: Some(env),
                                base: &[],
                                bindings: &single,
                            };
                            let v = self.eval_expr_in_env(
                                actor_idx,
                                body,
                                &child_env,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            out.push(v);
                        }
                        Ok(Value::list(out))
                    }
                    "filter" => {
                        let mut out = Vec::new();
                        for item in list {
                            let single = [(binding.clone(), FrameBinding::Eager(item.clone()))];
                            let child_env = LocalEnv {
                                parent: Some(env),
                                base: &[],
                                bindings: &single,
                            };
                            let keep = self.eval_expr_in_env(
                                actor_idx,
                                body,
                                &child_env,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            if keep.as_bool().unwrap_or(false) {
                                out.push(item.clone());
                            }
                        }
                        Ok(Value::list(out))
                    }
                    "find" => {
                        for item in list {
                            let single = [(binding.clone(), FrameBinding::Eager(item.clone()))];
                            let child_env = LocalEnv {
                                parent: Some(env),
                                base: &[],
                                bindings: &single,
                            };
                            let hit = self.eval_expr_in_env(
                                actor_idx,
                                body,
                                &child_env,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            if hit.as_bool().unwrap_or(false) {
                                return Ok(item.clone());
                            }
                        }
                        Ok(Value::Null)
                    }
                    "any" => {
                        for item in list {
                            let single = [(binding.clone(), FrameBinding::Eager(item.clone()))];
                            let child_env = LocalEnv {
                                parent: Some(env),
                                base: &[],
                                bindings: &single,
                            };
                            let hit = self.eval_expr_in_env(
                                actor_idx,
                                body,
                                &child_env,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            if hit.as_bool().unwrap_or(false) {
                                return Ok(Value::Bool(true));
                            }
                        }
                        Ok(Value::Bool(false))
                    }
                    "all" => {
                        for item in list {
                            let single = [(binding.clone(), FrameBinding::Eager(item.clone()))];
                            let child_env = LocalEnv {
                                parent: Some(env),
                                base: &[],
                                bindings: &single,
                            };
                            let ok = self.eval_expr_in_env(
                                actor_idx,
                                body,
                                &child_env,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            if !ok.as_bool().unwrap_or(false) {
                                return Ok(Value::Bool(false));
                            }
                        }
                        Ok(Value::Bool(true))
                    }
                    "sort_by" | "sort_desc_by" => {
                        let desc = name == "sort_desc_by";
                        let mut keyed: Vec<(Value, usize, Value)> = Vec::with_capacity(list.len());
                        for (idx, item) in list.iter().enumerate() {
                            let single = [(binding.clone(), FrameBinding::Eager(item.clone()))];
                            let child_env = LocalEnv {
                                parent: Some(env),
                                base: &[],
                                bindings: &single,
                            };
                            let k = self.eval_expr_in_env(
                                actor_idx,
                                body,
                                &child_env,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            keyed.push((k, idx, item.clone()));
                        }
                        keyed.sort_by(|a, b| {
                            let ord = a.0.cmp_order(&b.0);
                            let ord = if desc { ord.reverse() } else { ord };
                            ord.then_with(|| a.1.cmp(&b.1))
                        });
                        Ok(Value::list(keyed.into_iter().map(|(_, _, v)| v).collect()))
                    }
                    "distinct_by" => {
                        let mut seen = IndexedSet::new();
                        let mut out = Vec::new();
                        for item in list {
                            let single = [(binding.clone(), FrameBinding::Eager(item.clone()))];
                            let child_env = LocalEnv {
                                parent: Some(env),
                                base: &[],
                                bindings: &single,
                            };
                            let k = self.eval_expr_in_env(
                                actor_idx,
                                body,
                                &child_env,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            let key_str = k.to_canonical_json();
                            if seen.insert(key_str) {
                                out.push(item.clone());
                            }
                        }
                        Ok(Value::list(out))
                    }
                    "take_while" | "drop_while" => {
                        let mut split_idx = 0usize;
                        for item in list {
                            let single = [(binding.clone(), FrameBinding::Eager(item.clone()))];
                            let child_env = LocalEnv {
                                parent: Some(env),
                                base: &[],
                                bindings: &single,
                            };
                            let ok = self.eval_expr_in_env(
                                actor_idx,
                                body,
                                &child_env,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            if !ok.as_bool().unwrap_or(false) {
                                break;
                            }
                            split_idx += 1;
                        }
                        let slice = if name == "take_while" {
                            &list[..split_idx]
                        } else {
                            &list[split_idx..]
                        };
                        Ok(Value::list(slice.to_vec()))
                    }
                    other => Err(format!("unknown transform {other}")),
                }
            }
            Expr::PairTransform {
                items,
                other,
                first,
                second,
                body,
                ..
            } => {
                let list_val = self.eval_expr_in_env(
                    actor_idx,
                    items,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                let list = list_val
                    .as_list()
                    .ok_or_else(|| "pair_transform expects list".to_owned())?;
                let other_list = if let Some(other_expr) = other {
                    let ov = self.eval_expr_in_env(
                        actor_idx,
                        other_expr,
                        env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    let ol = ov
                        .as_list()
                        .ok_or_else(|| "pair_transform other expects list".to_owned())?
                        .to_vec();
                    if ol.len() != list.len() {
                        return Err("VALUE_REJECTED".to_owned());
                    }
                    Some(ol)
                } else {
                    None
                };
                if list.len() > self.program.value_profile.limit(MAX_LIST_ITEMS) {
                    return Err("list limit exceeded".to_owned());
                }
                let mut out = Vec::with_capacity(list.len());
                for (idx, item) in list.iter().enumerate() {
                    let second_val = match &other_list {
                        Some(ol) => ol[idx].clone(),
                        None => Value::Num(idx as f64),
                    };
                    let pair = [
                        (first.clone(), FrameBinding::Eager(item.clone())),
                        (second.clone(), FrameBinding::Eager(second_val)),
                    ];
                    let child_env = LocalEnv {
                        parent: Some(env),
                        base: &[],
                        bindings: &pair,
                    };
                    let v = self.eval_expr_in_env(
                        actor_idx,
                        body,
                        &child_env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    out.push(v);
                }
                Ok(Value::list(out))
            }
            Expr::Fold {
                items,
                initial,
                accumulator,
                binding,
                body,
            } => {
                let list_val = self.eval_expr_in_env(
                    actor_idx,
                    items,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                let list = list_val
                    .as_list()
                    .ok_or_else(|| "fold expects list".to_owned())?;
                if list.len() > self.program.value_profile.limit(MAX_LIST_ITEMS) {
                    return Err("fold list limit exceeded".to_owned());
                }
                let mut acc = self.eval_expr_in_env(
                    actor_idx,
                    initial,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                for item in list {
                    budget.fold_steps += 1;
                    if budget.fold_steps > MAX_FOLD_STEPS {
                        return Err("fold step limit exceeded".to_owned());
                    }
                    let pair = [
                        (accumulator.clone(), FrameBinding::Eager(acc)),
                        (binding.clone(), FrameBinding::Eager(item.clone())),
                    ];
                    let child_env = LocalEnv {
                        parent: Some(env),
                        base: &[],
                        bindings: &pair,
                    };
                    acc = self.eval_expr_in_env(
                        actor_idx,
                        body,
                        &child_env,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                }
                Ok(acc)
            }
            Expr::Reference {
                owner,
                declaration,
                key,
            } => {
                let owner_part = match owner {
                    Some(o) => self
                        .eval_expr_in_env(
                            actor_idx,
                            o,
                            env,
                            interaction,
                            scope_tag,
                            derived_cache,
                            derived_visiting,
                            budget,
                            depth + 1,
                        )?
                        .to_display_string(),
                    None => String::new(),
                };
                let mut out = String::with_capacity(24);
                out.push_str("wref-");
                push_u64(&mut out, u64::from(self.emitted_actor_idx(actor_idx)));
                out.push('-');
                for c in owner_part.chars() {
                    out.push(if c.is_ascii_alphanumeric() { c } else { '_' });
                }
                out.push('-');
                push_u64(&mut out, u64::from(*declaration));
                if let Some(k) = key {
                    out.push('-');
                    let kv = self
                        .eval_expr_in_env(
                            actor_idx,
                            k,
                            env,
                            interaction,
                            scope_tag,
                            derived_cache,
                            derived_visiting,
                            budget,
                            depth + 1,
                        )?
                        .to_display_string();
                    out.push_str(&kv);
                }
                Ok(Value::Text(out))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_builtin<'a>(
        &self,
        actor_idx: usize,
        name: &str,
        args: &'a [Expr],
        env: &LocalEnv<'a, '_>,
        interaction: Option<&Value>,
        scope_tag: &str,
        derived_cache: &mut [Option<Value>],
        derived_visiting: &mut [bool],
        budget: &mut EvalBudget,
        depth: usize,
    ) -> Result<Value, String> {
        // Short-circuit `value_or(opt, fallback)`.
        if name == "value_or" {
            let opt = self.eval_expr_in_env(
                actor_idx,
                args.first().ok_or("value_or missing arg0")?,
                env,
                interaction,
                scope_tag,
                derived_cache,
                derived_visiting,
                budget,
                depth,
            )?;
            return if opt.is_null() {
                self.eval_expr_in_env(
                    actor_idx,
                    args.get(1).ok_or("value_or missing arg1")?,
                    env,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth,
                )
            } else {
                Ok(opt)
            };
        }

        let mut vals = Vec::with_capacity(args.len());
        for arg in args {
            vals.push(self.eval_expr_in_env(
                actor_idx,
                arg,
                env,
                interaction,
                scope_tag,
                derived_cache,
                derived_visiting,
                budget,
                depth,
            )?);
        }

        if let Some(bounds) = name.strip_prefix("$currency:") {
            let (limit, bytes) = match bounds.split_once(':') {
                Some((limit, bytes)) => (
                    limit,
                    bytes.parse::<u32>().map_err(|_| "VALUE_REJECTED")? as usize,
                ),
                None => (bounds, MAX_TEXT_BYTES),
            };
            return format_currency(
                &vals,
                limit.parse::<u8>().map_err(|_| "VALUE_REJECTED")?,
                bytes,
            );
        }
        if let Some(scalar_name) = name.strip_prefix("$parse:") {
            let Some(raw) = vals.first().and_then(Value::as_str) else {
                return Ok(Value::Null);
            };
            let Some((_, spec)) = self.program.scalars.iter().find(|(k, _)| k == scalar_name)
            else {
                return Ok(Value::Null);
            };
            return Ok(spec
                .normalize_for(raw, self.program.value_profile)
                .map_or(Value::Null, Value::Text));
        }

        if let Some(scalar_name) = name.strip_prefix("$join:") {
            let items = vals.first().and_then(Value::as_list).unwrap_or(&[]);
            let sep = vals.get(1).and_then(Value::as_str).unwrap_or("");
            let joined: String = items
                .iter()
                .map(Value::to_display_string)
                .collect::<Vec<_>>()
                .join(sep);
            if let Some((_, spec)) = self.program.scalars.iter().find(|(k, _)| k == scalar_name) {
                return spec
                    .normalize_for(&joined, self.program.value_profile)
                    .map(Value::Text)
                    .ok_or_else(|| "VALUE_REJECTED".to_owned());
            }
            return Ok(Value::Text(joined));
        }

        if let Some(rest) = name.strip_prefix("$exact:") {
            let (op, alias) = rest.split_once(':').ok_or("VALUE_REJECTED")?;
            let scalar = self.lookup_scalar(alias).ok_or("VALUE_REJECTED")?;
            return Ok(pure::exact(op, scalar, &vals).map_or(Value::Null, Value::Text));
        }
        if let Some(rest) = name.strip_prefix("$text:") {
            let mut parts = rest.splitn(3, ':');
            let op = parts.next().ok_or("VALUE_REJECTED")?;
            let limit = parts
                .next()
                .and_then(|n| n.parse::<u32>().ok())
                .ok_or("VALUE_REJECTED")?;
            let alias = parts.next().ok_or("VALUE_REJECTED")?;
            let spec = if alias.is_empty() {
                None
            } else {
                Some(self.lookup_scalar(alias).ok_or("VALUE_REJECTED")?)
            };
            return pure::text(op, &vals, limit as usize, spec, self.program.value_profile);
        }
        if matches!(
            name,
            "add_days"
                | "add_months"
                | "diff_days"
                | "days_in_month"
                | "start_of_month"
                | "end_of_month"
                | "add_seconds"
                | "diff_seconds"
        ) {
            return Ok(pure::calendar(name, &vals).unwrap_or(Value::Null));
        }
        if matches!(name, "starts_with" | "ends_with") {
            let [Value::Text(a), Value::Text(b)] = vals.as_slice() else {
                return Err("VALUE_REJECTED".into());
            };
            return Ok(Value::Bool(if name == "starts_with" {
                a.starts_with(b)
            } else {
                a.ends_with(b)
            }));
        }
        if name.starts_with('$')
            && let Some(res) = self.eval_conversion_builtin(name, &vals)
        {
            return res;
        }

        match name {
            "has_value" => Ok(Value::Bool(!vals.first().is_none_or(Value::is_null))),
            "text" => Ok(Value::Text(
                vals.first()
                    .map_or_else(String::new, Value::to_display_string),
            )),
            "round" => {
                let n = vals.first().and_then(Value::as_num).unwrap_or(0.0);
                Ok(Value::Num((n + 0.5).floor()))
            }
            "abs" => {
                let x = math_arg1(&vals)?;
                math_result(x.abs())
            }
            "floor" => {
                let x = math_arg1(&vals)?;
                math_result(x.floor())
            }
            "ceil" => {
                let x = math_arg1(&vals)?;
                math_result(x.ceil())
            }
            "trunc" => {
                let x = math_arg1(&vals)?;
                let t = x.trunc();
                math_result(if t == 0.0 { 0.0 } else { t })
            }
            "min" => {
                let (a, b) = math_arg2(&vals)?;
                math_result(js_min(a, b))
            }
            "max" => {
                let (a, b) = math_arg2(&vals)?;
                math_result(js_max(a, b))
            }
            "clamp" => {
                let (x, lo, hi) = math_arg3(&vals)?;
                if lo > hi {
                    return Err("MATH_DOMAIN".to_owned());
                }
                math_result(js_min(js_max(x, lo), hi))
            }
            "sqrt" => {
                let x = math_arg1(&vals)?;
                if x < 0.0 {
                    return Err("MATH_DOMAIN".to_owned());
                }
                math_result(x.sqrt())
            }
            "pow" => {
                let (base, exp) = math_arg2(&vals)?;
                math_result(base.powf(exp))
            }
            "log" => {
                let x = math_arg1(&vals)?;
                if x <= 0.0 {
                    return Err("MATH_DOMAIN".to_owned());
                }
                math_result(x.ln())
            }
            "log10" => {
                let x = math_arg1(&vals)?;
                if x <= 0.0 {
                    return Err("MATH_DOMAIN".to_owned());
                }
                math_result(x.log10())
            }
            "exp" => {
                let x = math_arg1(&vals)?;
                math_result(x.exp())
            }
            "sin" => {
                let rad = math_arg1(&vals)?;
                math_result(rad.sin())
            }
            "cos" => {
                let rad = math_arg1(&vals)?;
                math_result(rad.cos())
            }
            "tan" => {
                let rad = math_arg1(&vals)?;
                math_result(rad.tan())
            }
            "atan2" => {
                let (y, x) = math_arg2(&vals)?;
                math_result(y.atan2(x))
            }
            "pi" => {
                if !vals.is_empty() {
                    return Err("MATH_DOMAIN".to_owned());
                }
                Ok(Value::Num(std::f64::consts::PI))
            }
            "trim" => {
                let s = vals.first().and_then(Value::as_str).unwrap_or("");
                Ok(Value::Text(s.trim().to_owned()))
            }
            "lower_ascii" => {
                let s = vals.first().and_then(Value::as_str).unwrap_or("");
                Ok(Value::Text(s.to_ascii_lowercase()))
            }
            "upper_ascii" => {
                let s = vals.first().and_then(Value::as_str).unwrap_or("");
                Ok(Value::Text(s.to_ascii_uppercase()))
            }
            _ if matches!(
                name,
                "substring" | "split" | "take" | "drop" | "chunk" | "item_at" | "flatten"
            ) || name.starts_with("$bounds:")
                || name.starts_with("$result:") =>
            {
                checked_collection_call(name, &vals, &self.program)
            }
            "join" => {
                let items = vals.first().and_then(Value::as_list).unwrap_or(&[]);
                let sep = vals.get(1).and_then(Value::as_str).unwrap_or("");
                let joined = items
                    .iter()
                    .map(Value::to_display_string)
                    .collect::<Vec<_>>()
                    .join(sep);
                Ok(Value::Text(joined))
            }
            "contains" => match (vals.first(), vals.get(1)) {
                (Some(Value::Text(hay)), Some(Value::Text(needle))) => {
                    Ok(Value::Bool(hay.contains(needle.as_str())))
                }
                (Some(Value::List(items)), Some(target)) => {
                    Ok(Value::Bool(items.iter().any(|i| i.structural_eq(target))))
                }
                _ => Ok(Value::Bool(false)),
            },
            "reverse" => {
                let mut items = vals
                    .first()
                    .and_then(Value::as_list)
                    .unwrap_or(&[])
                    .to_vec();
                items.reverse();
                Ok(Value::list(items))
            }
            "append" => {
                let mut items = vals
                    .first()
                    .and_then(Value::as_list)
                    .unwrap_or(&[])
                    .to_vec();
                if items.len() >= self.program.value_profile.limit(MAX_LIST_ITEMS) {
                    return Err("append exceeds list limit".to_owned());
                }
                if let Some(elem) = vals.get(1) {
                    items.push(elem.clone());
                }
                Ok(Value::list(items))
            }
            "changes" => {
                let before = vals.first().ok_or("changes missing before")?;
                let edited = vals.get(1).ok_or("changes missing edited")?;
                let mut diff = Vec::new();
                if let Value::Record(edited_fields) = edited {
                    for (k, v) in edited_fields.iter() {
                        let prev = before.get_field(k);
                        if prev.is_none_or(|p| !p.structural_eq(v)) {
                            diff.push((k.clone(), v.clone()));
                        }
                    }
                }
                Ok(Value::record(diff))
            }
            "patch_empty" => {
                let empty = match vals.first() {
                    Some(Value::Record(fields)) => fields.is_empty(),
                    _ => true,
                };
                Ok(Value::Bool(empty))
            }
            "compare" => {
                let a = vals.first().unwrap_or(&Value::Null);
                let b = vals.get(1).unwrap_or(&Value::Null);
                let n = match a.cmp_order(b) {
                    std::cmp::Ordering::Less => -1.0,
                    std::cmp::Ordering::Equal => 0.0,
                    std::cmp::Ordering::Greater => 1.0,
                };
                Ok(Value::Num(n))
            }
            "checked_add" => {
                let a = vals.first().and_then(Value::as_str).unwrap_or("0");
                let b = vals.get(1).and_then(Value::as_str).unwrap_or("0");
                let sum = a
                    .parse::<i128>()
                    .ok()
                    .and_then(|x| b.parse::<i128>().ok().and_then(|y| x.checked_add(y)));
                Ok(sum.map_or(Value::Null, |v| Value::Text(v.to_string())))
            }
            "field_issue" | "server_issue" => {
                let field = vals.get(1).cloned().unwrap_or(Value::Null);
                let code = vals.get(2).cloned().unwrap_or(Value::Text(String::new()));
                let message = vals.get(3).cloned().unwrap_or(Value::Text(String::new()));
                Ok(Value::record(vec![
                    ("field".to_owned(), field),
                    ("code".to_owned(), code),
                    ("message".to_owned(), message),
                ]))
            }
            "form_issue" => {
                let code = vals.get(1).cloned().unwrap_or(Value::Text(String::new()));
                let message = vals.get(2).cloned().unwrap_or(Value::Text(String::new()));
                Ok(Value::record(vec![
                    ("field".to_owned(), Value::Null),
                    ("code".to_owned(), code),
                    ("message".to_owned(), message),
                ]))
            }
            "form_issues" => {
                let form = vals.first();
                let mut combined = vals.get(1).and_then(Value::as_list).unwrap_or(&[]).to_vec();
                if let Some(server) = form
                    .and_then(|f| f.get_field("server_issues"))
                    .and_then(Value::as_list)
                {
                    combined.extend(server.iter().cloned());
                }
                Ok(Value::list(combined))
            }
            "form_capture" => {
                let form = vals.first().cloned().unwrap_or(Value::Null);
                Ok(Value::record(vec![
                    (
                        "draft".to_owned(),
                        form.get_field("draft").cloned().unwrap_or(Value::Null),
                    ),
                    (
                        "baseline".to_owned(),
                        form.get_field("baseline").cloned().unwrap_or(Value::Null),
                    ),
                    (
                        "generation".to_owned(),
                        form.get_field("generation")
                            .cloned()
                            .unwrap_or(Value::Num(0.0)),
                    ),
                    (
                        "owner".to_owned(),
                        form.get_field("owner").cloned().unwrap_or(Value::Num(0.0)),
                    ),
                    (
                        "epoch".to_owned(),
                        form.get_field("epoch").cloned().unwrap_or(Value::Num(0.0)),
                    ),
                    (
                        "versions".to_owned(),
                        form.get_field("versions")
                            .cloned()
                            .unwrap_or_else(|| Value::record(Vec::new())),
                    ),
                ]))
            }
            "form_touch" => {
                let mut form = vals.first().cloned().unwrap_or(Value::Null);
                if let Some(field) = vals.get(1).and_then(Value::as_str)
                    && let Some(fields) = form.record_mut()
                    && let Some((_, touched)) = fields.iter_mut().find(|(k, _)| k == "touched")
                {
                    touched.set_field(field, Value::Bool(true));
                }
                Ok(form)
            }
            "form_submit" => {
                let mut form = vals.first().cloned().unwrap_or(Value::Null);
                form.set_field("submitted", Value::Bool(true));
                if let Some(fields) = form.record_mut()
                    && let Some((_, touched_val)) = fields.iter_mut().find(|(k, _)| k == "touched")
                    && let Some(touched) = touched_val.record_mut()
                {
                    for (_, v) in touched.iter_mut() {
                        *v = Value::Bool(true);
                    }
                }
                Ok(form)
            }
            "form_reset" => {
                let form = vals.first().cloned().unwrap_or(Value::Null);
                let next = vals.get(1).cloned().unwrap_or(Value::Null);
                let owner = form
                    .get_field("owner")
                    .and_then(Value::as_num)
                    .unwrap_or(0.0) as u32;
                let epoch = form
                    .get_field("epoch")
                    .and_then(Value::as_num)
                    .unwrap_or(0.0)
                    + 1.0;
                Ok(make_form_initial(next, owner, epoch))
            }
            "form_refresh" => {
                let form = vals.first().cloned().unwrap_or(Value::Null);
                let next = vals.get(1).cloned().unwrap_or(Value::Null);
                let dirty = form
                    .get_field("dirty")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let locked = vals.get(2).and_then(Value::as_bool).unwrap_or(false);
                if !dirty && !locked {
                    let owner = form
                        .get_field("owner")
                        .and_then(Value::as_num)
                        .unwrap_or(0.0) as u32;
                    let epoch = form
                        .get_field("epoch")
                        .and_then(Value::as_num)
                        .unwrap_or(0.0)
                        + 1.0;
                    Ok(make_form_initial(next, owner, epoch))
                } else {
                    Ok(form)
                }
            }
            "form_errors" => {
                let mut form = vals.first().cloned().unwrap_or(Value::Null);
                let ticket = vals.get(1).unwrap_or(&Value::Null);
                let issues = vals
                    .get(2)
                    .cloned()
                    .unwrap_or_else(|| Value::list(Vec::new()));
                if ticket_matches_form(&form, ticket)
                    && ticket.get_field("generation").and_then(Value::as_num)
                        == form.get_field("generation").and_then(Value::as_num)
                {
                    form.set_field("server_issues", issues);
                }
                Ok(form)
            }
            "form_accept" => {
                let mut form = vals.first().cloned().unwrap_or(Value::Null);
                let ticket = vals.get(1).unwrap_or(&Value::Null);
                let canonical = vals.get(2).cloned().unwrap_or(Value::Null);
                if !ticket_matches_form(&form, ticket) {
                    return Ok(form);
                }
                let mut draft = form
                    .get_field("draft")
                    .cloned()
                    .unwrap_or_else(|| canonical.clone());
                if let (Some(draft_fields), Value::Record(canon_fields)) =
                    (draft.record_mut(), &canonical)
                {
                    let form_versions = form.get_field("versions");
                    let ticket_versions = ticket.get_field("versions");
                    for (k, dv) in draft_fields.iter_mut() {
                        let fv = form_versions.and_then(|v| v.get_field(k));
                        let tv = ticket_versions.and_then(|v| v.get_field(k));
                        if (fv.is_none() || tv.is_none() || fv == tv)
                            && let Some((_, cv)) = canon_fields.iter().find(|(ck, _)| ck == k)
                        {
                            *dv = cv.clone();
                        }
                    }
                }
                let base_gen = form
                    .get_field("baseline_generation")
                    .and_then(Value::as_num)
                    .unwrap_or(0.0)
                    + 1.0;
                let ticket_gen = ticket
                    .get_field("generation")
                    .and_then(Value::as_num)
                    .unwrap_or(0.0);
                form.set_field("draft", draft);
                form.set_field("baseline", canonical);
                form.set_field("baseline_generation", Value::Num(base_gen));
                form.set_field("accepted", Value::Num(ticket_gen));
                form.set_field("submitted", Value::Bool(false));
                form.set_field("server_issues", Value::list(Vec::new()));
                recompute_form_dirty(&mut form);
                Ok(form)
            }
            "selection_anchor" => {
                let target = vals
                    .first()
                    .and_then(Value::as_str)
                    .map(|id| self.resolve_ref(actor_idx, id))
                    .unwrap_or_default();
                Ok(Value::record(vec![
                    (
                        "kind".to_owned(),
                        Value::Text("selection_anchor".to_owned()),
                    ),
                    ("target".to_owned(), Value::Text(target)),
                ]))
            }
            "range_anchor" => {
                let target = vals
                    .first()
                    .and_then(Value::as_str)
                    .map(|id| self.resolve_ref(actor_idx, id))
                    .unwrap_or_default();
                let range = vals.get(1).cloned().unwrap_or(Value::Null);
                Ok(Value::record(vec![
                    ("kind".to_owned(), Value::Text("range_anchor".to_owned())),
                    ("target".to_owned(), Value::Text(target)),
                    ("range".to_owned(), range),
                ]))
            }
            "key_anchor" => {
                let target = vals
                    .first()
                    .and_then(Value::as_str)
                    .map(|id| self.resolve_ref(actor_idx, id))
                    .unwrap_or_default();
                let key = vals.get(1).cloned().unwrap_or(Value::Null);
                Ok(Value::record(vec![
                    ("kind".to_owned(), Value::Text("key_anchor".to_owned())),
                    ("target".to_owned(), Value::Text(target)),
                    ("key".to_owned(), key),
                ]))
            }
            "format_integer"
            | "format_decimal"
            | "format_number"
            | "format_percent"
            | "format_currency"
            | "format_bytes"
            | "format_date"
            | "format_time"
            | "format_instant"
            | "format_elapsed"
            | "format_relative_day"
            | "plural" => eval_format_builtin(name, &vals, &self.program.zone_tables),
            _ => Ok(Value::Null),
        }
    }

    pub(crate) fn lookup_scalar(&self, name: &str) -> Option<&ScalarSpec> {
        self.program
            .scalars
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, s)| s)
    }

    fn normalize_scalar_opt(&self, scalar_name: &str, value: Option<String>) -> Value {
        let Some(v) = value else {
            return Value::Null;
        };
        let Some(spec) = self.lookup_scalar(scalar_name) else {
            return Value::Null;
        };
        spec.normalize_for(&v, self.program.value_profile)
            .map_or(Value::Null, Value::Text)
    }

    fn eval_conversion_builtin(&self, name: &str, vals: &[Value]) -> Option<Result<Value, String>> {
        if let Some(scalar_name) = name.strip_prefix("$from_number:") {
            let out = match (
                vals.first().and_then(Value::as_num),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(n), Some(ScalarSpec::Integer { bits, signed })) => {
                    int_from_number(n, *bits, *signed).map_or(Value::Null, Value::Text)
                }
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(scalar_name) = name.strip_prefix("$conv_int:") {
            let out = match (
                vals.first().and_then(Value::as_str),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(s), Some(spec @ ScalarSpec::Integer { .. })) => spec
                    .normalize_for(s, self.program.value_profile)
                    .map_or(Value::Null, Value::Text),
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(scalar_name) = name.strip_prefix("$int_to_dec:") {
            let out = match (
                vals.first().and_then(Value::as_str),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(s), Some(ScalarSpec::Decimal { precision, scale })) => {
                    int_to_decimal(s, *precision, *scale).map_or(Value::Null, Value::Text)
                }
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(scalar_name) = name.strip_prefix("$widen_dec:") {
            let out = match (
                vals.first().and_then(Value::as_str),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(s), Some(ScalarSpec::Decimal { precision, scale })) => {
                    widen_decimal(s, *precision, *scale).map_or(Value::Null, Value::Text)
                }
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(scalar_name) = name.strip_prefix("$dec_from_number:") {
            let out = match (
                vals.first().and_then(Value::as_num),
                vals.get(1)
                    .and_then(Value::as_str)
                    .and_then(RoundingMode::parse),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(n), Some(r), Some(ScalarSpec::Decimal { precision, scale })) => {
                    dec_from_number(n, r, *precision, *scale).map_or(Value::Null, Value::Text)
                }
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(scalar_name) = name.strip_prefix("$dec_rescale:") {
            let out = match (
                vals.first().and_then(Value::as_str),
                vals.get(1)
                    .and_then(Value::as_str)
                    .and_then(RoundingMode::parse),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(d), Some(r), Some(ScalarSpec::Decimal { precision, scale })) => {
                    dec_rescale(d, r, *precision, *scale).map_or(Value::Null, Value::Text)
                }
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(scalar_name) = name.strip_prefix("$int_from_dec:") {
            let out = match (
                vals.first().and_then(Value::as_str),
                vals.get(1)
                    .and_then(Value::as_str)
                    .and_then(RoundingMode::parse),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(d), Some(r), Some(ScalarSpec::Integer { bits, signed })) => {
                    int_from_dec(d, r, *bits, *signed).map_or(Value::Null, Value::Text)
                }
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(scalar_name) = name.strip_prefix("$parse_int:") {
            let out = match (
                vals.first().and_then(Value::as_str),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(s), Some(ScalarSpec::Integer { bits, signed })) => {
                    parse_int_lenient(s, *bits, *signed).map_or(Value::Null, Value::Text)
                }
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(scalar_name) = name.strip_prefix("$parse_dec:") {
            let out = match (
                vals.first().and_then(Value::as_str),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(s), Some(ScalarSpec::Decimal { precision, scale })) => {
                    parse_dec_lenient(s, *precision, *scale).map_or(Value::Null, Value::Text)
                }
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(scalar_name) = name.strip_prefix("$parse_dec_rounded:") {
            let out = match (
                vals.first().and_then(Value::as_str),
                vals.get(1)
                    .and_then(Value::as_str)
                    .and_then(RoundingMode::parse),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(s), Some(r), Some(ScalarSpec::Decimal { precision, scale })) => {
                    parse_dec_rounded(s, r, *precision, *scale).map_or(Value::Null, Value::Text)
                }
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(scalar_name) = name.strip_prefix("$from_epoch_ms:") {
            let ms = match vals.first() {
                Some(Value::Num(f))
                    if f.is_finite() && f.fract() == 0.0 && f.abs() <= MAX_SAFE_INT_F64 =>
                {
                    Some(if *f == 0.0 { 0i128 } else { *f as i128 })
                }
                Some(Value::Text(s)) => parse_exact_integer(s),
                _ => None,
            };
            let inst = ms.and_then(epoch_ms_to_instant);
            return Some(Ok(self.normalize_scalar_opt(scalar_name, inst)));
        }

        if let Some(scalar_name) = name.strip_prefix("$date_utc:") {
            let d = vals
                .first()
                .and_then(Value::as_str)
                .and_then(normalize_instant)
                .map(|norm| norm[..10].to_owned());
            return Some(Ok(self.normalize_scalar_opt(scalar_name, d)));
        }

        if let Some(scalar_name) = name.strip_prefix("$date_zone:") {
            let d = match (
                vals.first().and_then(Value::as_str),
                vals.get(1).and_then(Value::as_str),
            ) {
                (Some(ts), Some(zone)) => date_in_zone(ts, zone, &self.program.zone_tables),
                _ => None,
            };
            return Some(Ok(self.normalize_scalar_opt(scalar_name, d)));
        }

        if let Some(scalar_name) = name.strip_prefix("$instant_utc:") {
            let inst = vals
                .first()
                .and_then(Value::as_str)
                .filter(|d| validate_date(d))
                .map(|d| format!("{d}T00:00:00.000Z"));
            return Some(Ok(self.normalize_scalar_opt(scalar_name, inst)));
        }

        if let Some(scalar_name) = name.strip_prefix("$instant_zone:") {
            let inst = match (
                vals.first().and_then(Value::as_str),
                vals.get(1).and_then(Value::as_str),
            ) {
                (Some(d), Some(zone)) => instant_in_zone(d, zone, &self.program.zone_tables),
                _ => None,
            };
            return Some(Ok(self.normalize_scalar_opt(scalar_name, inst)));
        }

        if let Some(scalar_name) = name.strip_prefix("$date_from_parts:") {
            let d = match (
                vals.first().and_then(Value::as_num),
                vals.get(1).and_then(Value::as_num),
                vals.get(2).and_then(Value::as_num),
            ) {
                (Some(y), Some(m), Some(day)) => date_from_ymd_f64(y, m, day),
                _ => None,
            };
            return Some(Ok(self.normalize_scalar_opt(scalar_name, d)));
        }

        if let Some(scalar_name) = name.strip_prefix("$parse_radix:") {
            let out = match (
                vals.first().and_then(Value::as_str),
                vals.get(1).and_then(Value::as_num),
                self.lookup_scalar(scalar_name),
            ) {
                (Some(s), Some(radix), Some(ScalarSpec::Integer { bits, signed })) => {
                    parse_radix_int(s, radix, *bits, *signed).map_or(Value::Null, Value::Text)
                }
                _ => Value::Null,
            };
            return Some(Ok(out));
        }

        if let Some(idx_str) = name.strip_prefix("$decode_json:") {
            let Some(idx) = idx_str.parse::<usize>().ok() else {
                return Some(Ok(Value::Null));
            };
            let Some(ty) = self.program.type_table.get(idx) else {
                return Some(Ok(Value::Null));
            };
            let Some(raw) = vals.first().and_then(Value::as_str) else {
                return Some(Ok(Value::Null));
            };
            let decoded = parse_and_validate_wire_json(
                raw,
                ty,
                &self.program.scalars,
                &self.program.type_table,
            );
            return Some(Ok(decoded.unwrap_or(Value::Null)));
        }

        if let Some(rest) = name.strip_prefix("$encode_json:") {
            let Some((idx_str, scalar_name)) = rest.split_once(':') else {
                return Some(Ok(Value::Null));
            };
            let Some(idx) = idx_str.parse::<usize>().ok() else {
                return Some(Ok(Value::Null));
            };
            let Some(ty) = self.program.type_table.get(idx) else {
                return Some(Ok(Value::Null));
            };
            let Some(val) = vals.first() else {
                return Some(Ok(Value::Null));
            };
            let encoded =
                encode_typed_json_wire(val, ty, &self.program.scalars, &self.program.type_table)
                    .ok();
            return Some(Ok(self.normalize_scalar_opt(scalar_name, encoded)));
        }

        match name {
            "$parse_number" => {
                let out = vals
                    .first()
                    .and_then(Value::as_str)
                    .and_then(parse_json_number)
                    .map_or(Value::Null, Value::Num);
                Some(Ok(out))
            }
            "$parse_bool" => {
                let out = match vals.first().and_then(Value::as_str) {
                    Some("true") => Value::Bool(true),
                    Some("false") => Value::Bool(false),
                    _ => Value::Null,
                };
                Some(Ok(out))
            }
            "$to_number" | "$approx_number" => match vals.first() {
                Some(Value::Num(n)) if n.is_finite() => {
                    Some(Ok(Value::Num(if *n == 0.0 { 0.0 } else { *n })))
                }
                Some(Value::Text(s)) => match s.parse::<f64>() {
                    Ok(n) if n.is_finite() => Some(Ok(Value::Num(if n == 0.0 { 0.0 } else { n }))),
                    _ => Some(Err("MATH_DOMAIN".to_owned())),
                },
                _ => Some(Err("MATH_DOMAIN".to_owned())),
            },
            "$exact_number" => {
                let out = match vals.first() {
                    Some(Value::Text(s)) => {
                        exact_number_from_str(s).map_or(Value::Null, Value::Num)
                    }
                    Some(Value::Num(n)) if n.is_finite() => {
                        Value::Num(if *n == 0.0 { 0.0 } else { *n })
                    }
                    _ => Value::Null,
                };
                Some(Ok(out))
            }
            "$to_fixed" => {
                let out = match (
                    vals.first().and_then(Value::as_num),
                    vals.get(1).and_then(Value::as_num),
                ) {
                    (Some(n), Some(digits)) => {
                        number_to_fixed(n, digits).map_or(Value::Null, Value::Text)
                    }
                    _ => Value::Null,
                };
                Some(Ok(out))
            }
            "$try_text" => {
                if let Some(Value::Num(n)) = vals.first()
                    && !n.is_finite()
                {
                    return Some(Ok(Value::Null));
                }
                let s = vals
                    .first()
                    .map_or_else(String::new, Value::to_display_string);
                if s.len() > MAX_TEXT_BYTES {
                    Some(Ok(Value::Null))
                } else {
                    Some(Ok(Value::Text(s)))
                }
            }
            "$epoch_ms" => {
                let out = vals
                    .first()
                    .and_then(Value::as_str)
                    .and_then(instant_to_epoch_ms)
                    .map_or(Value::Null, Value::Num);
                Some(Ok(out))
            }
            "$date_parts" => {
                let out = vals
                    .first()
                    .and_then(Value::as_str)
                    .and_then(date_parts_from_str)
                    .map_or(Value::Null, |(y, m, d, wd)| {
                        Value::record(vec![
                            ("day".to_owned(), Value::Num(d as f64)),
                            ("month".to_owned(), Value::Num(m as f64)),
                            ("weekday".to_owned(), Value::Num(wd as f64)),
                            ("year".to_owned(), Value::Num(y as f64)),
                        ])
                    });
                Some(Ok(out))
            }
            "$format_radix" => {
                let val = match vals.first() {
                    Some(Value::Text(s)) => parse_exact_integer(s),
                    Some(Value::Num(f))
                        if f.is_finite() && f.fract() == 0.0 && f.abs() <= MAX_SAFE_INT_F64 =>
                    {
                        Some(if *f == 0.0 { 0i128 } else { *f as i128 })
                    }
                    _ => None,
                };
                let out = match (val, vals.get(1).and_then(Value::as_num)) {
                    (Some(v), Some(radix)) => {
                        format_radix_int(v, radix).map_or(Value::Null, Value::Text)
                    }
                    _ => Value::Null,
                };
                Some(Ok(out))
            }
            "$code_point_at" => {
                let out = match (
                    vals.first().and_then(Value::as_str),
                    vals.get(1).and_then(Value::as_num),
                ) {
                    (Some(s), Some(idx))
                        if idx.is_finite()
                            && idx.fract() == 0.0
                            && (0.0..=MAX_SAFE_INT_F64).contains(&idx)
                            && idx <= s.len() as f64 =>
                    {
                        s.chars()
                            .nth(idx as usize)
                            .map_or(Value::Null, |c| Value::Num(f64::from(c as u32)))
                    }
                    _ => Value::Null,
                };
                Some(Ok(out))
            }
            "$from_code_point" => {
                let out = match vals.first().and_then(Value::as_num) {
                    Some(n)
                        if n.is_finite()
                            && n.fract() == 0.0
                            && (0.0..=f64::from(0x10_FFFFu32)).contains(&n) =>
                    {
                        char::from_u32(n as u32).map_or(Value::Null, |c| Value::Text(c.to_string()))
                    }
                    _ => Value::Null,
                };
                Some(Ok(out))
            }
            _ => None,
        }
    }

    /// Evaluates all enabled resources across actors and emits `Fetch`/`Cancel` intents.
    pub fn flush_all_resources(&mut self) {
        self.flush_all_resources_inner(None);
    }

    pub(crate) fn flush_all_resources_journaled(&mut self) -> ResourceFlushJournal {
        let mut journal = ResourceFlushJournal::new(self);
        self.flush_all_resources_inner(Some(&mut journal));
        journal
    }

    fn flush_all_resources_inner(&mut self, mut journal: Option<&mut ResourceFlushJournal>) {
        for actor_idx in 0..self.actors.len() {
            if self.last_error.is_some() {
                break;
            }
            if self.program.actors[actor_idx].resources.is_empty() {
                continue;
            }
            self.flush_actor_resources_inner(actor_idx, journal.as_deref_mut());
        }
    }

    pub fn flush_actor_resources(&mut self, actor_idx: usize) {
        self.flush_actor_resources_inner(actor_idx, None);
    }

    fn flush_actor_resources_inner(
        &mut self,
        actor_idx: usize,
        mut journal: Option<&mut ResourceFlushJournal>,
    ) {
        let program = Arc::clone(&self.program);
        let a = &program.actors[actor_idx];
        let order: Vec<&str> = if a.resource_order.is_empty() {
            a.resources.iter().map(|r| r.name.as_str()).collect()
        } else {
            a.resource_order.iter().map(String::as_str).collect()
        };
        for _ in 0..MAX_RESOURCE_FLUSH_PASSES {
            let mut changed_any = false;
            for &res_name in &order {
                if self.last_error.is_some() {
                    return;
                }
                if self.reconcile_resource_inner(actor_idx, res_name, journal.as_deref_mut()) {
                    changed_any = true;
                }
            }
            if !changed_any {
                break;
            }
        }
    }

    fn reconcile_resource_inner(
        &mut self,
        actor_idx: usize,
        res_name: &str,
        mut journal: Option<&mut ResourceFlushJournal>,
    ) -> bool {
        if self.last_error.is_some() {
            return false;
        }
        let program = Arc::clone(&self.program);
        let Some(res_def) = program.actors[actor_idx]
            .resources
            .iter()
            .find(|r| r.name == res_name)
        else {
            return false;
        };

        let enabled = match &res_def.when {
            Some(expr) => match self.eval_expr_fresh(actor_idx, expr, &[], None, "") {
                Ok(v) => v.as_bool().unwrap_or(false),
                Err(e) if is_fatal_runtime_error(&e) => {
                    self.last_error = Some(e);
                    return false;
                }
                Err(_) => false,
            },
            None => true,
        };

        let parents_ready = res_def.data_parents.iter().all(|p| {
            self.actors[actor_idx]
                .resources
                .get(p)
                .is_some_and(|pr| pr.root.status == "ready" || pr.root.status == "streaming")
        });

        let parent_revisions: Vec<u32> = res_def
            .data_parents
            .iter()
            .map(|p| {
                self.actors[actor_idx]
                    .resources
                    .get(p)
                    .map_or(0, |pr| pr.root.revision)
            })
            .collect();

        if !enabled || !parents_ready {
            let target_key = if enabled { "waiting" } else { "disabled" };
            let already = self.actors[actor_idx]
                .resources
                .get(res_name)
                .and_then(|rt| rt.root.key.as_deref())
                == Some(target_key);
            if already {
                return false;
            }
            // Pre-check all counter increments before mutating via `retire_resource`:
            // 1 actor revision in `retire_resource` + 1 in `mark_actor_mutated`,
            // root.revision + 1, root.generation + 1, and every member.generation + 1.
            let precheck_ok = self.actors[actor_idx].revision.checked_add(2).is_some()
                && self.actors[actor_idx]
                    .resources
                    .get(res_name)
                    .is_none_or(|rt| {
                        rt.root.revision.checked_add(1).is_some()
                            && rt.root.generation.checked_add(1).is_some()
                            && rt
                                .members
                                .values()
                                .all(|cell| cell.generation.checked_add(1).is_some())
                    });
            if !precheck_ok {
                let _ = self.fail_counter_overflow();
                return false;
            }
            if let Some(j) = journal.as_deref_mut()
                && let Some(rt) = self.actors[actor_idx].resources.get(res_name)
            {
                j.record_resource(actor_idx, res_name, rt);
            }
            self.retire_resource_inner(actor_idx, res_name, journal.as_deref_mut());
            if self.last_error.is_some() {
                return false;
            }
            if let Some(rt) = self.actors[actor_idx].resources.get_mut(res_name) {
                let next_rev = rt.root.revision.checked_add(1).expect("pre-checked");
                rt.root.key = Some(target_key.to_owned());
                rt.root.status = if enabled { "waiting" } else { "idle" }.to_owned();
                rt.root.data = Value::Null;
                rt.root.pending = false;
                rt.root.error = None;
                rt.root.failure_code = None;
                rt.root.revision = next_rev;
            }
            self.mark_actor_mutated(actor_idx);
            return self.last_error.is_none();
        }

        let arg_val = match self.eval_expr_fresh(actor_idx, &res_def.argument, &[], None, "") {
            Ok(v) => v,
            Err(e) if is_fatal_runtime_error(&e) => {
                self.last_error = Some(e);
                return false;
            }
            Err(_) => return false,
        };
        let watch_val = match &res_def.watch {
            Some(w) => match self.eval_expr_fresh(actor_idx, w, &[], None, "") {
                Ok(v) => v,
                Err(e) if is_fatal_runtime_error(&e) => {
                    self.last_error = Some(e);
                    return false;
                }
                Err(_) => Value::Null,
            },
            None => Value::Null,
        };

        if let Some(family) = &res_def.family {
            let inputs = match arg_val {
                Value::List(items) => items,
                _ => return false,
            };
            let max_inst = family.max_instances as usize;
            let limited = &inputs[..inputs.len().min(max_inst)];

            let mut new_order = Vec::with_capacity(limited.len());
            let mut key_to_input: IndexedMap<String, Value> = IndexedMap::new();
            for inp in limited {
                let k = inp
                    .get_field(&family.key)
                    .map_or_else(String::new, Value::to_display_string);
                if !key_to_input.contains_key(k.as_str()) {
                    new_order.push(k.clone());
                    key_to_input.insert(k, inp.clone());
                }
            }

            // Pre-check EVERY counter increment (member cell gen/rev, effect IDs,
            // root summary rev, actor rev) BEFORE removing members, mutating
            // family_order, or clearing force/force_keys.
            let mut planned_starts: Vec<(String, Value, String, String)> = Vec::new();
            {
                let Some(rt) = self.actors[actor_idx].resources.get(res_name) else {
                    return false;
                };
                let force_all = rt.force;
                let invalidation = rt.invalidation;
                for k in &new_order {
                    let Some(inp) = key_to_input.get(k.as_str()).cloned() else {
                        continue;
                    };
                    let identity = build_resource_identity(&inp, &watch_val, &parent_revisions);
                    let full_key = append_invalidation(&identity, invalidation);
                    let force = force_all || rt.force_keys.contains(k.as_str());
                    let existing = rt.members.get(k.as_str());
                    let need_start =
                        force || existing.and_then(|c| c.key.as_deref()) != Some(full_key.as_str());
                    if need_start {
                        if let Some(cell) = existing
                            && (cell.generation.checked_add(1).is_none()
                                || cell.revision.checked_add(1).is_none())
                        {
                            let _ = self.fail_counter_overflow();
                            return false;
                        }
                        planned_starts.push((k.clone(), inp, identity, full_key));
                    }
                }
                let Ok(starts_u32) = u32::try_from(planned_starts.len()) else {
                    let _ = self.fail_counter_overflow();
                    return false;
                };
                if self.next_effect_id.checked_add(starts_u32).is_none() {
                    let _ = self.fail_counter_overflow();
                    return false;
                }

                // Compute whether `recompute_family_summary` will mark root changed.
                let mut post_pending = !planned_starts.is_empty();
                let mut post_error: Option<String> = None;
                let mut post_failure_code: Option<String> = None;
                let mut post_all_complete = !new_order.is_empty() && planned_starts.is_empty();
                let mut post_capped = false;
                for k in &new_order {
                    if planned_starts.iter().any(|(pk, _, _, _)| pk == k) {
                        continue;
                    }
                    if let Some(c) = rt.members.get(k.as_str()) {
                        if c.pending {
                            post_pending = true;
                        }
                        if post_error.is_none() && c.error.is_some() {
                            post_error = c.error.clone();
                        }
                        if post_failure_code.is_none() && c.failure_code.is_some() {
                            post_failure_code = c.failure_code.clone();
                        }
                        if !c.complete {
                            post_all_complete = false;
                        }
                        if c.capped {
                            post_capped = true;
                        }
                    } else {
                        post_all_complete = false;
                    }
                }
                let post_status = if post_pending {
                    "loading"
                } else if post_error.is_some() {
                    "error"
                } else {
                    "ready"
                };
                let will_change_summary = !planned_starts.is_empty()
                    || rt.root.pending != post_pending
                    || rt.root.error != post_error
                    || rt.root.failure_code != post_failure_code
                    || rt.root.status != post_status
                    || rt.root.complete != post_all_complete
                    || rt.root.capped != post_capped;
                if will_change_summary && rt.root.revision.checked_add(1).is_none() {
                    let _ = self.fail_counter_overflow();
                    return false;
                }
                let actor_bumps = u64::from(starts_u32) + u64::from(will_change_summary);
                if self.actors[actor_idx]
                    .revision
                    .checked_add(actor_bumps)
                    .is_none()
                {
                    let _ = self.fail_counter_overflow();
                    return false;
                }
            }

            // Retire removed family members.
            let removed_keys: Vec<String> = self.actors[actor_idx]
                .resources
                .get(res_name)
                .map(|rt| {
                    rt.members
                        .keys()
                        .filter(|k| !key_to_input.contains_key(k.as_str()))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            if let Some(j) = journal.as_deref_mut()
                && let Some(rt) = self.actors[actor_idx].resources.get(res_name)
            {
                j.record_resource(actor_idx, res_name, rt);
            }
            for rk in removed_keys {
                let active_eff = self.actors[actor_idx]
                    .resources
                    .get_mut(res_name)
                    .and_then(|rt| rt.members.remove(rk.as_str()))
                    .and_then(|c| c.active_effect);
                if let Some(eff_id) = active_eff {
                    self.cancel_effect_internal_inner(eff_id, journal.as_deref_mut());
                }
            }

            {
                let rt = self.actors[actor_idx]
                    .resources
                    .get_mut(res_name)
                    .expect("resource runtime exists");
                rt.family_order = new_order;
                rt.root.key = Some("family".to_owned());
                rt.force = false;
                rt.force_keys = IndexedSet::new();
            }

            let any_started = !planned_starts.is_empty();
            for (k, inp, identity, full_key) in planned_starts {
                self.start_cell_query_inner(
                    actor_idx,
                    res_def,
                    Some(k),
                    inp,
                    identity,
                    full_key,
                    journal.as_deref_mut(),
                );
                if self.last_error.is_some() {
                    return false;
                }
            }
            self.recompute_family_summary(actor_idx, res_name, any_started);
            any_started && self.last_error.is_none()
        } else {
            let identity = build_resource_identity(&arg_val, &watch_val, &parent_revisions);
            let (force, invalidation) = {
                let rt = self.actors[actor_idx]
                    .resources
                    .get(res_name)
                    .expect("resource runtime exists");
                (rt.force, rt.invalidation)
            };
            let full_key = append_invalidation(&identity, invalidation);
            let unchanged = !force
                && self.actors[actor_idx]
                    .resources
                    .get(res_name)
                    .and_then(|rt| rt.root.key.as_deref())
                    == Some(full_key.as_str());
            if unchanged {
                return false;
            }
            // Pre-check all counters BEFORE clearing `rt.force` or starting the cell query.
            let precheck_ok = self.next_effect_id.checked_add(1).is_some()
                && self.actors[actor_idx].revision.checked_add(1).is_some()
                && self.actors[actor_idx]
                    .resources
                    .get(res_name)
                    .is_some_and(|rt| {
                        rt.root.generation.checked_add(1).is_some()
                            && rt.root.revision.checked_add(1).is_some()
                    });
            if !precheck_ok {
                let _ = self.fail_counter_overflow();
                return false;
            }
            if let Some(j) = journal.as_deref_mut()
                && let Some(rt) = self.actors[actor_idx].resources.get(res_name)
            {
                j.record_resource(actor_idx, res_name, rt);
            }
            if let Some(rt) = self.actors[actor_idx].resources.get_mut(res_name) {
                rt.force = false;
            }
            self.start_cell_query_inner(
                actor_idx, res_def, None, arg_val, identity, full_key, journal,
            );
            self.last_error.is_none()
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_cell_query_inner(
        &mut self,
        actor_idx: usize,
        res_def: &Resource,
        family_key: Option<String>,
        input: Value,
        identity: String,
        full_key: String,
        journal: Option<&mut ResourceFlushJournal>,
    ) {
        let (next_gen, next_rev) = {
            let rt = self.actors[actor_idx]
                .resources
                .get_mut(&res_def.name)
                .expect("resource runtime exists");
            let cell = match &family_key {
                Some(k) => rt.members.get_or_insert_default(k.clone()),
                None => &mut rt.root,
            };
            let Some(ng) = cell.generation.checked_add(1) else {
                let _ = self.fail_counter_overflow();
                return;
            };
            let Some(nr) = cell.revision.checked_add(1) else {
                let _ = self.fail_counter_overflow();
                return;
            };
            (ng, nr)
        };
        if self.next_effect_id.checked_add(1).is_none()
            || self.actors[actor_idx].revision.checked_add(1).is_none()
        {
            let _ = self.fail_counter_overflow();
            return;
        }
        let prev_effect = {
            let rt = self.actors[actor_idx]
                .resources
                .get_mut(&res_def.name)
                .expect("resource runtime exists");
            let cell = match &family_key {
                Some(k) => rt.members.get_or_insert_default(k.clone()),
                None => &mut rt.root,
            };
            cell.active_effect.take()
        };
        if let Some(eff_id) = prev_effect {
            self.cancel_effect_internal_inner(eff_id, journal);
        }

        let Ok(effect_id) = self.alloc_effect_id() else {
            return;
        };
        let body_json = input.to_json_string();
        let generation = {
            let rt = self.actors[actor_idx]
                .resources
                .get_mut(&res_def.name)
                .expect("resource runtime exists");
            let cell = match &family_key {
                Some(k) => rt.members.get_or_insert_default(k.clone()),
                None => &mut rt.root,
            };
            let identity_changed = cell.identity.as_deref() != Some(identity.as_str());
            cell.generation = next_gen;
            cell.key = Some(full_key);
            cell.identity = Some(identity);
            cell.input = input.clone();
            if identity_changed {
                cell.data = Value::Null;
            }
            cell.pages = 0;
            cell.seen_cursors.clear();
            cell.next_cursor = None;
            cell.complete = false;
            cell.capped = false;
            cell.pending = true;
            cell.appending = false;
            cell.status = "loading".to_owned();
            cell.error = None;
            cell.failure_code = None;
            cell.active_effect = Some(effect_id);
            cell.revision = next_rev;
            cell.generation
        };

        let is_stream = res_def.op_kind == OP_STREAM;
        self.pending_effects.insert(
            effect_id,
            PendingEffect::ResourceQuery {
                actor_idx,
                resource_name: res_def.name.clone(),
                family_key,
                generation,
                append: false,
                is_stream,
                input,
                operation: res_def.operation.clone(),
                scope_tag: None,
                scope_gen: 0,
            },
        );
        let emitted_actor = self.emitted_actor_idx(actor_idx);
        self.push_effect(EffectIntent::Fetch {
            effect_id,
            actor_idx: emitted_actor,
            op_kind: res_def.op_kind,
            operation: res_def.operation.clone(),
            body_json,
        });
        self.mark_actor_mutated(actor_idx);
    }

    fn append_resource(&mut self, actor_idx: usize, res_name: &str, family_key: Option<String>) {
        if self.last_error.is_some() {
            return;
        }
        let program = Arc::clone(&self.program);
        let Some(res_def) = program.actors[actor_idx]
            .resources
            .iter()
            .find(|r| r.name == res_name)
        else {
            return;
        };
        let Some(cursor) = &res_def.cursor else {
            return;
        };

        let next_req = {
            let Some(rt) = self.actors[actor_idx].resources.get(res_name) else {
                return;
            };
            let cell = match &family_key {
                Some(k) => match rt.members.get(k) {
                    Some(c) => c,
                    None => return,
                },
                None => &rt.root,
            };
            if cell.pending
                || cell.complete
                || cell.capped
                || cell.data.is_null()
                || cell.next_cursor.is_none()
            {
                return;
            }
            let mut next_input = cell.input.clone();
            if let Some(cur) = &cell.next_cursor {
                next_input.set_field(&cursor.input, Value::Text(cur.clone()));
            }
            next_input
        };

        let next_gen = {
            let rt = self.actors[actor_idx]
                .resources
                .get(res_name)
                .expect("resource exists");
            if family_key.is_some() && rt.root.revision.checked_add(1).is_none() {
                let _ = self.fail_counter_overflow();
                return;
            }
            let cell = match &family_key {
                Some(k) => rt.members.get(k).expect("family member exists"),
                None => &rt.root,
            };
            let Some(ng) = cell.generation.checked_add(1) else {
                let _ = self.fail_counter_overflow();
                return;
            };
            ng
        };
        let needed_actor_revs: u64 = if family_key.is_some() { 2 } else { 1 };
        if self.next_effect_id.checked_add(1).is_none()
            || self.actors[actor_idx]
                .revision
                .checked_add(needed_actor_revs)
                .is_none()
        {
            let _ = self.fail_counter_overflow();
            return;
        }

        let Ok(effect_id) = self.alloc_effect_id() else {
            return;
        };
        let body_json = next_req.to_json_string();
        let generation = {
            let rt = self.actors[actor_idx]
                .resources
                .get_mut(res_name)
                .expect("resource exists");
            let cell = match &family_key {
                Some(k) => rt.members.get_mut(k).expect("family member exists"),
                None => &mut rt.root,
            };
            cell.generation = next_gen;
            cell.pending = true;
            cell.appending = true;
            cell.status = "loading".to_owned();
            cell.error = None;
            cell.failure_code = None;
            cell.active_effect = Some(effect_id);
            cell.generation
        };
        if family_key.is_some() {
            self.recompute_family_summary(actor_idx, res_name, true);
            if self.last_error.is_some() {
                return;
            }
        }

        self.pending_effects.insert(
            effect_id,
            PendingEffect::ResourceQuery {
                actor_idx,
                resource_name: res_name.to_owned(),
                family_key,
                generation,
                append: true,
                is_stream: false,
                input: next_req,
                operation: res_def.operation.clone(),
                scope_tag: None,
                scope_gen: 0,
            },
        );
        let emitted_actor = self.emitted_actor_idx(actor_idx);
        self.push_effect(EffectIntent::Fetch {
            effect_id,
            actor_idx: emitted_actor,
            op_kind: res_def.op_kind,
            operation: res_def.operation.clone(),
            body_json,
        });
        self.mark_actor_mutated(actor_idx);
    }

    fn retire_resource(&mut self, actor_idx: usize, res_name: &str) {
        self.retire_resource_inner(actor_idx, res_name, None);
    }

    fn retire_resource_inner(
        &mut self,
        actor_idx: usize,
        res_name: &str,
        mut journal: Option<&mut ResourceFlushJournal>,
    ) {
        let Some(next_actor_rev) = self.actors[actor_idx].revision.checked_add(1) else {
            let _ = self.fail_counter_overflow();
            return;
        };
        if let Some(rt) = self.actors[actor_idx].resources.get(res_name)
            && (rt.root.generation.checked_add(1).is_none()
                || rt
                    .members
                    .values()
                    .any(|cell| cell.generation.checked_add(1).is_none()))
        {
            let _ = self.fail_counter_overflow();
            return;
        }
        let mut to_cancel = Vec::new();
        if let Some(rt) = self.actors[actor_idx].resources.get_mut(res_name) {
            rt.root.generation = rt.root.generation.checked_add(1).expect("checked above");
            if let Some(id) = rt.root.active_effect.take() {
                to_cancel.push(id);
            }
            for cell in rt.members.values_mut() {
                cell.generation = cell.generation.checked_add(1).expect("checked above");
                if let Some(id) = cell.active_effect.take() {
                    to_cancel.push(id);
                }
            }
            rt.members.clear();
            rt.family_order.clear();
        }
        for id in to_cancel {
            self.cancel_effect_internal_inner(id, journal.as_deref_mut());
        }
        self.actors[actor_idx].revision = next_actor_rev;
    }

    fn cancel_effect_internal_inner(
        &mut self,
        effect_id: u32,
        journal: Option<&mut ResourceFlushJournal>,
    ) {
        if let Some(removed) = self.pending_effects.remove(&effect_id) {
            if let Some(j) = journal
                && effect_id < j.orig_next_effect_id
            {
                j.removed_pending.push((effect_id, removed));
            }
            self.push_effect(EffectIntent::Cancel { effect_id });
        }
    }

    fn recompute_family_summary(&mut self, actor_idx: usize, res_name: &str, member_changed: bool) {
        if self.last_error.is_some() {
            return;
        }
        let summary = {
            let Some(rt) = self.actors[actor_idx].resources.get(res_name) else {
                return;
            };
            let pending = rt.members.values().any(|c| c.pending);
            let error = rt.members.values().find_map(|c| c.error.clone());
            let failure_code = rt.members.values().find_map(|c| c.failure_code.clone());
            let complete = !rt.members.is_empty() && rt.members.values().all(|c| c.complete);
            let capped = rt.members.values().any(|c| c.capped);
            let status = if pending {
                "loading"
            } else if error.is_some() {
                "error"
            } else {
                "ready"
            };
            let changed = member_changed
                || rt.root.pending != pending
                || rt.root.error != error
                || rt.root.failure_code != failure_code
                || rt.root.status != status
                || rt.root.complete != complete
                || rt.root.capped != capped;
            let next_rev = if changed {
                let Some(nr) = rt.root.revision.checked_add(1) else {
                    let _ = self.fail_counter_overflow();
                    return;
                };
                if self.actors[actor_idx].revision.checked_add(1).is_none() {
                    let _ = self.fail_counter_overflow();
                    return;
                }
                Some(nr)
            } else {
                None
            };
            (
                pending,
                error,
                failure_code,
                complete,
                capped,
                status,
                changed,
                next_rev,
            )
        };
        let (pending, error, failure_code, complete, capped, status, changed, next_rev) = summary;
        if let Some(rt) = self.actors[actor_idx].resources.get_mut(res_name) {
            rt.root.pending = pending;
            rt.root.error = error;
            rt.root.failure_code = failure_code;
            rt.root.status = status.to_owned();
            rt.root.complete = complete;
            rt.root.capped = capped;
            if let Some(nr) = next_rev {
                rt.root.revision = nr;
            }
        }
        if changed {
            self.mark_actor_mutated(actor_idx);
        }
    }

    pub fn dispatch_action(&mut self, actor_idx: usize, action_name: &str, args: Vec<Value>) {
        self.dispatch_action_in_scope(actor_idx, action_name, args, None);
    }

    pub fn dispatch_action_in_scope(
        &mut self,
        actor_idx: usize,
        action_name: &str,
        args: Vec<Value>,
        caller_scope: Option<&str>,
    ) {
        self.with_tx_turn(|vm| {
            let resolved = caller_scope
                .filter(|s| !s.is_empty())
                .map(|s| (s.to_owned(), vm.scope_generation(actor_idx, s)));
            vm.dispatch_action_depth(actor_idx, action_name, args, resolved, 0);
        });
    }

    fn dispatch_action_depth(
        &mut self,
        actor_idx: usize,
        action_name: &str,
        args: Vec<Value>,
        caller_scope: Option<(String, Option<u64>)>,
        emit_depth: usize,
    ) {
        if emit_depth > MAX_EMIT_DEPTH {
            return;
        }
        let program = Arc::clone(&self.program);
        let Some(action_def) = program
            .actors
            .get(actor_idx)
            .and_then(|a| a.actions.iter().find(|act| act.name == action_name))
        else {
            return;
        };

        // Determine execution scope ownership matching Classic Wodget's action lifetime rules:
        // - Component-scoped actions (`action_def.scope.is_some()`) are always owned by that scope.
        // - `LIFE_SCOPE` actions dispatched from a mounted scope are owned by that scope instance.
        // - `LIFE_ACTOR` actor-level actions detach (`scope_tag = None`) and outlive UI scopes.
        let (owner_scope_tag, owner_scope_gen) = if action_def.scope.is_some() {
            let scope_path = args
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| caller_scope.as_ref().map(|(s, _)| s.clone()));
            match scope_path {
                Some(path) => match self.resolve_mounted_scope(actor_idx, &path) {
                    Some((mounted, scope_gen)) => (Some(mounted), scope_gen),
                    None => return, // Unmounted/stale component scope: refuse admission.
                },
                None => (None, 0),
            }
        } else if action_def.lifetime == LIFE_SCOPE {
            match caller_scope {
                Some((path, Some(scope_gen))) => {
                    if !self.is_scope_live(actor_idx, Some(path.as_str()), scope_gen) {
                        return;
                    }
                    (Some(path), scope_gen)
                }
                Some((path, None)) => match self.resolve_mounted_scope(actor_idx, &path) {
                    Some((mounted, scope_gen)) => (Some(mounted), scope_gen),
                    None => return, // Caller's scope is already unmounted.
                },
                None => (None, 0),
            }
        } else {
            (None, 0)
        };

        let concurrency = action_def.concurrency;
        let (active_count, has_queued) = self.actors[actor_idx]
            .actions
            .get(action_name)
            .map_or((0, false), |rt| (rt.active_count, !rt.queue.is_empty()));

        if active_count > 0 || (concurrency == CONC_QUEUE && has_queued) {
            match concurrency {
                CONC_DROP => return,
                CONC_LATEST => {
                    self.cancel_action_executions(actor_idx, action_name);
                }
                CONC_QUEUE => {
                    if let Some(rt) = self.actors[actor_idx].actions.get_mut(action_name)
                        && rt.queue.len() < MAX_ACTION_QUEUE
                    {
                        rt.queue.push_back(QueuedAction {
                            args,
                            scope_tag: owner_scope_tag,
                            scope_gen: owner_scope_gen,
                        });
                    }
                    if active_count == 0 {
                        self.drain_next_queued_action(actor_idx, action_name, emit_depth);
                    }
                    return;
                }
                _ => {} // CONC_PARALLEL
            }
        }

        self.start_action_now(
            actor_idx,
            action_def,
            args,
            owner_scope_tag,
            owner_scope_gen,
            emit_depth,
        );
    }

    fn drain_next_queued_action(&mut self, actor_idx: usize, action_name: &str, emit_depth: usize) {
        if emit_depth > MAX_EMIT_DEPTH {
            return;
        }
        let program = Arc::clone(&self.program);
        let Some(action_def) = program
            .actors
            .get(actor_idx)
            .and_then(|a| a.actions.iter().find(|act| act.name == action_name))
        else {
            return;
        };
        loop {
            let next_queued = if let Some(rt) = self.actors[actor_idx].actions.get_mut(action_name)
            {
                if rt.active_count == 0 {
                    rt.queue.pop_front()
                } else {
                    None
                }
            } else {
                None
            };
            let Some(queued) = next_queued else {
                return;
            };
            if !self.is_scope_live(actor_idx, queued.scope_tag.as_deref(), queued.scope_gen) {
                continue;
            }
            self.start_action_now(
                actor_idx,
                action_def,
                queued.args,
                queued.scope_tag,
                queued.scope_gen,
                emit_depth,
            );
            return;
        }
    }

    fn start_action_now(
        &mut self,
        actor_idx: usize,
        action_def: &Action,
        args: Vec<Value>,
        scope_tag: Option<String>,
        scope_gen: u64,
        emit_depth: usize,
    ) {
        if self.last_error.is_some() {
            return;
        }
        if self.actors[actor_idx].derived_reads_actions
            && self.actors[actor_idx].revision.checked_add(1).is_none()
        {
            let _ = self.fail_counter_overflow();
            return;
        }
        self.actions_total = self.actions_total.saturating_add(1);
        if let Some(rt) = self.actors[actor_idx].actions.get_mut(&action_def.name) {
            rt.active_count = rt.active_count.saturating_add(1);
            rt.error = None;
        }
        self.mark_actor_action_changed(actor_idx);
        if self.last_error.is_some() {
            return;
        }

        let mut locals = Vec::with_capacity(action_def.params.len());
        for (i, param) in action_def.params.iter().enumerate() {
            let val = args.get(i).cloned().unwrap_or(Value::Null);
            locals.push((param.clone(), val));
        }
        // Component scope actions pass scope path as param 0 when `action_def.scope.is_some()`.
        if let Some(use_id) = action_def.scope
            && let Some(first_arg) = args.first()
        {
            locals.push((scope_var_name(use_id), first_arg.clone()));
        }

        let exec = ActionExecution {
            actor_idx,
            action_name: action_def.name.clone(),
            scope_tag,
            scope_gen,
            locals,
            frames: vec![ExecFrame::Block {
                stmts: action_def.body.clone(),
                pc: 0,
                prev_locals_len: 0,
            }],
            emitted: Vec::new(),
        };
        self.resume_execution(exec, emit_depth);
    }

    fn resume_execution(&mut self, mut exec: ActionExecution, emit_depth: usize) {
        if self.last_error.is_some() {
            return;
        }
        let actor_idx = exec.actor_idx;
        let mut steps = 0usize;
        const MAX_STMT_STEPS: usize = 50_000;

        while let Some(top) = exec.frames.last_mut() {
            if self.last_error.is_some() {
                return;
            }
            steps += 1;
            if steps > MAX_STMT_STEPS {
                break;
            }
            match top {
                ExecFrame::Block {
                    stmts,
                    pc,
                    prev_locals_len,
                } => {
                    if *pc >= stmts.len() {
                        let truncate_to = *prev_locals_len;
                        exec.frames.pop();
                        if exec.frames.is_empty() {
                            break;
                        }
                        exec.locals.truncate(truncate_to);
                        continue;
                    }
                    let stmt = stmts[*pc].clone();
                    *pc += 1;
                    match self.execute_stmt(&mut exec, stmt) {
                        Ok(true) => {
                            // Suspended on Await!
                            return;
                        }
                        Ok(false) => {
                            if self.last_error.is_some() {
                                return;
                            }
                        }
                        Err(err) => {
                            // Fatal runtime trap (e.g. MATH_DOMAIN): abort action immediately
                            // without executing subsequent statements, emitting outputs, or draining queue.
                            if let Some(rt) =
                                self.actors[actor_idx].actions.get_mut(&exec.action_name)
                            {
                                rt.active_count = rt.active_count.saturating_sub(1);
                                rt.error = Some(err.clone());
                            }
                            self.mark_actor_action_changed(actor_idx);
                            self.last_error = Some(err);
                            return;
                        }
                    }
                }
                ExecFrame::ForLoop {
                    binding,
                    items,
                    next_idx,
                    body,
                    prev_locals_len,
                } => {
                    if *next_idx >= items.len() {
                        let truncate_to = *prev_locals_len;
                        exec.frames.pop();
                        exec.locals.truncate(truncate_to);
                        continue;
                    }
                    let item = items[*next_idx].clone();
                    *next_idx += 1;
                    let saved = exec.locals.len();
                    let bind = binding.clone();
                    let body_clone = body.clone();
                    exec.locals.push((bind, item));
                    exec.frames.push(ExecFrame::Block {
                        stmts: body_clone,
                        pc: 0,
                        prev_locals_len: saved,
                    });
                }
            }
        }

        // Action finished!
        if self.actors[actor_idx].derived_reads_actions
            && self.actors[actor_idx].revision.checked_add(1).is_none()
        {
            let _ = self.fail_counter_overflow();
            return;
        }
        if let Some(rt) = self.actors[actor_idx].actions.get_mut(&exec.action_name) {
            rt.active_count = rt.active_count.saturating_sub(1);
        }
        self.mark_actor_action_changed(actor_idx);
        if self.last_error.is_some() {
            return;
        }

        // Deliver any emitted component outputs (preserving owner scope if still live).
        let emit_owner = exec
            .scope_tag
            .as_ref()
            .map(|tag| (tag.clone(), Some(exec.scope_gen)));
        for (target_action, target_args) in exec.emitted {
            if self.last_error.is_some() {
                return;
            }
            self.dispatch_action_depth(
                actor_idx,
                &target_action,
                target_args,
                emit_owner.clone(),
                emit_depth + 1,
            );
            if self.last_error.is_some() {
                return;
            }
        }

        // Start next live queued execution if any.
        if self.last_error.is_some() {
            return;
        }
        self.drain_next_queued_action(actor_idx, &exec.action_name, emit_depth + 1);
    }

    /// Executes a single statement. Returns `Ok(true)` if the execution suspended on `Stmt::Await`,
    /// `Ok(false)` to continue, or `Err(code)` on a fatal runtime trap (e.g. `MATH_DOMAIN`).
    fn execute_stmt(&mut self, exec: &mut ActionExecution, stmt: Stmt) -> Result<bool, String> {
        let actor_idx = exec.actor_idx;
        match stmt {
            Stmt::Set { scope, path, value } => {
                match self.eval_expr_fresh(actor_idx, &value, &exec.locals, None, "") {
                    Ok(val) => {
                        self.assign_state_path(actor_idx, scope, &exec.locals, &path, val);
                        if let Some(err) = self.last_error.clone() {
                            return Err(err);
                        }
                    }
                    Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                    Err(_) => {}
                }
                Ok(false)
            }
            Stmt::Update {
                scope,
                path,
                binding,
                current,
                value,
            } => {
                match self.eval_expr_fresh(actor_idx, &current, &exec.locals, None, "") {
                    Ok(curr_val) => {
                        let saved = exec.locals.len();
                        exec.locals.push((binding, curr_val));
                        let next_val =
                            self.eval_expr_fresh(actor_idx, &value, &exec.locals, None, "");
                        exec.locals.truncate(saved);
                        match next_val {
                            Ok(val) => {
                                self.assign_state_path(actor_idx, scope, &exec.locals, &path, val);
                                if let Some(err) = self.last_error.clone() {
                                    return Err(err);
                                }
                            }
                            Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                            Err(_) => {}
                        }
                    }
                    Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                    Err(_) => {}
                }
                Ok(false)
            }
            Stmt::If { cond, yes, no } => {
                let take_yes = match self.eval_expr_fresh(actor_idx, &cond, &exec.locals, None, "")
                {
                    Ok(v) => v.as_bool().unwrap_or(false),
                    Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                    Err(_) => false,
                };
                let branch = if take_yes { yes } else { no };
                if !branch.is_empty() {
                    let saved = exec.locals.len();
                    exec.frames.push(ExecFrame::Block {
                        stmts: branch,
                        pc: 0,
                        prev_locals_len: saved,
                    });
                }
                Ok(false)
            }
            Stmt::Match {
                is_option,
                value,
                arms,
            } => {
                let matched_val =
                    match self.eval_expr_fresh(actor_idx, &value, &exec.locals, None, "") {
                        Ok(v) => Some(v),
                        Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                        Err(_) => None,
                    };
                if let Some(val) = matched_val
                    && let Some((arm, payload)) = select_match_arm(is_option, &val, &arms)
                {
                    let saved = exec.locals.len();
                    if let Some(bind) = &arm.binding {
                        exec.locals.push((bind.clone(), payload));
                    }
                    if !arm.body.is_empty() {
                        exec.frames.push(ExecFrame::Block {
                            stmts: arm.body.clone(),
                            pc: 0,
                            prev_locals_len: saved,
                        });
                    } else {
                        exec.locals.truncate(saved);
                    }
                }
                Ok(false)
            }
            Stmt::For {
                binding,
                items,
                limit,
                body,
            } => {
                match self.eval_expr_fresh(actor_idx, &items, &exec.locals, None, "") {
                    Ok(Value::List(list)) => {
                        let cap =
                            (limit as usize).min(self.program.value_profile.limit(MAX_LIST_ITEMS));
                        let bounded: Vec<Value> = list.iter().take(cap).cloned().collect();
                        let saved = exec.locals.len();
                        exec.frames.push(ExecFrame::ForLoop {
                            binding,
                            items: bounded,
                            next_idx: 0,
                            body,
                            prev_locals_len: saved,
                        });
                    }
                    Ok(_) => {}
                    Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                    Err(_) => {}
                }
                Ok(false)
            }
            Stmt::Await {
                settled,
                effect,
                name,
                operation,
                argument,
            } => {
                let mut arg_val =
                    match self.eval_expr_fresh(actor_idx, &argument, &exec.locals, None, "") {
                        Ok(v) => v,
                        Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                        Err(_) => Value::Null,
                    };
                // Resolve ElementRef aliases for host mutations targeting a mounted element
                // (focus/scroll_to via `target`, document_editor via `editor`, reader via `reader`).
                for ref_field in ["target", "editor", "reader"] {
                    if let Some(target_id) = arg_val.get_field(ref_field).and_then(Value::as_str)
                        && target_id.starts_with("wref-")
                    {
                        let resolved = self.resolve_ref(actor_idx, target_id);
                        arg_val.set_field(ref_field, Value::Text(resolved));
                    }
                }
                let effect_id = self.alloc_effect_id()?;
                let body_json = arg_val.to_json_string();
                let scope_tag = exec.scope_tag.clone();
                let scope_gen = exec.scope_gen;
                let suspended = ActionExecution {
                    actor_idx: exec.actor_idx,
                    action_name: exec.action_name.clone(),
                    scope_tag: scope_tag.clone(),
                    scope_gen,
                    locals: std::mem::take(&mut exec.locals),
                    frames: std::mem::take(&mut exec.frames),
                    emitted: std::mem::take(&mut exec.emitted),
                };
                self.pending_effects.insert(
                    effect_id,
                    PendingEffect::ActionAwait {
                        actor_idx,
                        execution: suspended,
                        settled,
                        op_kind: effect,
                        bind_name: name,
                        operation: operation.clone(),
                        scope_tag,
                        scope_gen,
                    },
                );
                let emitted_actor = self.emitted_actor_idx(actor_idx);
                self.push_effect(EffectIntent::Fetch {
                    effect_id,
                    actor_idx: emitted_actor,
                    op_kind: effect,
                    operation,
                    body_json,
                });
                // Explicitly seal the active transaction BEFORE suspending on Await
                // so any subsequent continuation resumption starts a strictly greater tx_id.
                self.close_transaction();
                Ok(true)
            }
            Stmt::Refresh { name } => {
                if let Some(rt) = self.actors[actor_idx].resources.get_mut(&name) {
                    rt.force = true;
                    rt.root.key = None;
                }
                self.mark_actor_mutated(actor_idx);
                if let Some(err) = self.last_error.clone() {
                    return Err(err);
                }
                Ok(false)
            }
            Stmt::Cancel { name } => {
                self.retire_resource(actor_idx, &name);
                if let Some(err) = self.last_error.clone() {
                    return Err(err);
                }
                if let Some(rt) = self.actors[actor_idx].resources.get_mut(&name) {
                    rt.root.status = "cancelled".to_owned();
                    rt.root.pending = false;
                }
                self.mark_actor_mutated(actor_idx);
                if let Some(err) = self.last_error.clone() {
                    return Err(err);
                }
                Ok(false)
            }
            Stmt::CancelAction { name } => {
                self.cancel_action_executions(actor_idx, &name);
                if let Some(err) = self.last_error.clone() {
                    return Err(err);
                }
                Ok(false)
            }
            Stmt::ResourceCommand { command, name, key } => {
                let key_val = match key.as_ref() {
                    Some(k) => match self.eval_expr_fresh(actor_idx, k, &exec.locals, None, "") {
                        Ok(v) => Some(v.to_display_string()),
                        Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                        Err(_) => None,
                    },
                    None => None,
                };
                match command.as_str() {
                    "refresh" => {
                        if let Some(rt) = self.actors[actor_idx].resources.get_mut(&name) {
                            match key_val {
                                Some(k) => {
                                    rt.force_keys.insert(k);
                                }
                                None => {
                                    rt.force = true;
                                    rt.root.key = None;
                                }
                            }
                        }
                        self.mark_actor_mutated(actor_idx);
                        if let Some(err) = self.last_error.clone() {
                            return Err(err);
                        }
                    }
                    "append" => {
                        self.append_resource(actor_idx, &name, key_val);
                        if let Some(err) = self.last_error.clone() {
                            return Err(err);
                        }
                    }
                    _ => {}
                }
                Ok(false)
            }
            Stmt::Invalidate {
                query,
                input,
                result,
                predicate,
                targets,
            } => {
                // B07 isolation: Stmt::Invalidate operates strictly on the calling
                // actor's own resources and never inspects or invalidates any other actor.
                let matching: Vec<(String, bool)> = self.program.actors[actor_idx]
                    .resources
                    .iter()
                    .filter(|r| {
                        let matches_query =
                            r.query.as_deref() == Some(query.as_str()) || r.operation == query;
                        let matches_target =
                            targets.is_empty() || targets.iter().any(|t| t == &r.name);
                        matches_query && matches_target
                    })
                    .map(|r| (r.name.clone(), r.family.is_some()))
                    .collect();

                // Evaluate all predicates before committing any invalidations
                // (matching Classic Web `invalidateQuery`).
                let mut selected_family: Vec<(String, Vec<String>)> = Vec::new();
                let mut selected_root: Vec<String> = Vec::new();
                for (res_name, is_family) in matching {
                    if is_family {
                        let cells: Vec<(String, Value, Value)> = self.actors[actor_idx]
                            .resources
                            .get(&res_name)
                            .map(|rt| {
                                rt.members
                                    .iter()
                                    .map(|(k, c)| (k.clone(), c.input.clone(), c.data.clone()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let mut to_force = Vec::new();
                        for (k, inp, data) in cells {
                            let mut pred_locals = exec.locals.clone();
                            pred_locals.push((input.clone(), inp));
                            pred_locals.push((result.clone(), data));
                            let hit = match self.eval_expr_fresh(
                                actor_idx,
                                &predicate,
                                &pred_locals,
                                None,
                                "",
                            ) {
                                Ok(v) => v.as_bool().unwrap_or(false),
                                Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                                Err(_) => false,
                            };
                            if hit {
                                to_force.push(k);
                            }
                        }
                        if !to_force.is_empty() {
                            selected_family.push((res_name, to_force));
                        }
                    } else {
                        let cell_pair = self.actors[actor_idx]
                            .resources
                            .get(&res_name)
                            .map(|rt| (rt.root.input.clone(), rt.root.data.clone()));
                        if let Some((inp, data)) = cell_pair {
                            let mut pred_locals = exec.locals.clone();
                            pred_locals.push((input.clone(), inp));
                            pred_locals.push((result.clone(), data));
                            let hit = match self.eval_expr_fresh(
                                actor_idx,
                                &predicate,
                                &pred_locals,
                                None,
                                "",
                            ) {
                                Ok(v) => v.as_bool().unwrap_or(false),
                                Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                                Err(_) => false,
                            };
                            if hit {
                                selected_root.push(res_name);
                            }
                        }
                    }
                }
                let did_invalidate = !selected_family.is_empty() || !selected_root.is_empty();
                if did_invalidate && self.actors[actor_idx].revision.checked_add(1).is_none() {
                    return Err(self.fail_counter_overflow());
                }
                for (res_name, keys) in selected_family {
                    if let Some(rt) = self.actors[actor_idx].resources.get_mut(&res_name) {
                        for k in keys {
                            rt.force_keys.insert(k);
                        }
                    }
                }
                for res_name in selected_root {
                    if let Some(rt) = self.actors[actor_idx].resources.get_mut(&res_name) {
                        rt.force = true;
                        rt.root.key = None;
                    }
                }
                if did_invalidate {
                    self.mark_actor_mutated(actor_idx);
                    if let Some(err) = self.last_error.clone() {
                        return Err(err);
                    }
                }
                Ok(false)
            }
            Stmt::Invoke {
                capability,
                store,
                field,
                argument,
            } => {
                let cap_allowed = self.program.actors[actor_idx]
                    .uses
                    .iter()
                    .any(|u| u == &capability)
                    && self
                        .program
                        .capabilities
                        .iter()
                        .any(|(c, s, f)| c == &capability && s == &store && f == &field);
                if !cap_allowed {
                    return Err("CAP_DENIED".to_owned());
                }
                match self.eval_expr_fresh(actor_idx, &argument, &exec.locals, None, "") {
                    Ok(val) => {
                        self.write_data_store(&capability, &store, &field, val)?;
                    }
                    Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                    Err(_) => {}
                }
                Ok(false)
            }
            Stmt::InvokeUpdate {
                capability,
                store,
                field,
                binding,
                current,
                value,
            } => {
                let cap_allowed = self.program.actors[actor_idx]
                    .uses
                    .iter()
                    .any(|u| u == &capability)
                    && self
                        .program
                        .capabilities
                        .iter()
                        .any(|(c, s, f)| c == &capability && s == &store && f == &field);
                if !cap_allowed {
                    return Err("CAP_DENIED".to_owned());
                }
                match self.eval_expr_fresh(actor_idx, &current, &exec.locals, None, "") {
                    Ok(curr_val) => {
                        let saved = exec.locals.len();
                        exec.locals.push((binding, curr_val));
                        let next_val =
                            self.eval_expr_fresh(actor_idx, &value, &exec.locals, None, "");
                        exec.locals.truncate(saved);
                        match next_val {
                            Ok(val) => {
                                self.write_data_store(&capability, &store, &field, val)?;
                            }
                            Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                            Err(_) => {}
                        }
                    }
                    Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                    Err(_) => {}
                }
                Ok(false)
            }
            Stmt::Emit {
                binding,
                target,
                argument,
                arguments,
            } => {
                if let Some(target_action) = target {
                    match self.eval_expr_fresh(actor_idx, &argument, &exec.locals, None, "") {
                        Ok(out_val) => {
                            let saved = exec.locals.len();
                            exec.locals.push((binding, out_val));
                            let mut evaluated = Vec::with_capacity(arguments.len());
                            for arg_expr in &arguments {
                                let v = match self.eval_expr_fresh(
                                    actor_idx,
                                    arg_expr,
                                    &exec.locals,
                                    None,
                                    "",
                                ) {
                                    Ok(val) => val,
                                    Err(e) if is_fatal_runtime_error(&e) => {
                                        exec.locals.truncate(saved);
                                        return Err(e);
                                    }
                                    Err(_) => Value::Null,
                                };
                                evaluated.push(v);
                            }
                            exec.locals.truncate(saved);
                            exec.emitted.push((target_action, evaluated));
                        }
                        Err(e) if is_fatal_runtime_error(&e) => return Err(e),
                        Err(_) => {}
                    }
                }
                Ok(false)
            }
        }
    }

    pub fn assign_state_path(
        &mut self,
        actor_idx: usize,
        scope: Option<u32>,
        locals: &[(String, Value)],
        path: &[String],
        val: Value,
    ) {
        let Some(root_field) = path.first() else {
            return;
        };
        if self.actors[actor_idx].revision.checked_add(1).is_none() {
            let _ = self.fail_counter_overflow();
            return;
        }
        if let Some(use_id) = scope {
            let key = scope_var_name(use_id);
            let Some(scope_path) = lookup_local(locals, &key).and_then(Value::as_str) else {
                return;
            };
            let entry = self.actors[actor_idx]
                .scope_state
                .get_or_insert_default(scope_path.to_owned());
            if path.len() == 1 {
                entry.insert(root_field.clone(), val);
            } else if let Some(existing) = entry.get_mut(root_field) {
                assign_nested_with_form(existing, &path[1..], val);
            }
        } else if let Some(&idx) = self.actors[actor_idx].state_indices.get(root_field) {
            if path.len() == 1 {
                self.actors[actor_idx].state[idx] = val;
            } else {
                assign_nested_with_form(&mut self.actors[actor_idx].state[idx], &path[1..], val);
            }
        } else {
            return;
        }
        self.state_commits_total = self.state_commits_total.saturating_add(1);
        self.mark_actor_mutated(actor_idx);
    }

    /// Resets per-channel relay sequence watermarks when transitioning from
    /// SSR hydration replay (server broker epoch) to live client execution
    /// (fresh client broker epoch starting at `relay_seq = 1`).
    pub fn reset_relay_seq_epoch(&mut self) {
        self.last_store_relay_seq.clear();
        self.last_inv_relay_seq.clear();
    }

    fn write_data_store(
        &mut self,
        capability: &str,
        store: &str,
        field: &str,
        val: Value,
    ) -> Result<(), String> {
        let next_rev = self
            .global_revision
            .checked_add(1)
            .ok_or_else(|| self.fail_counter_overflow())?;
        let tx_id = self.ensure_tx_id()?;
        let relay_json = self.isolated_actor_idx.map(|_| val.to_json_string());
        if self.isolated_actor_idx.is_some() {
            if let Some(fields) = self.data_stores.get_mut(store) {
                fields.insert(field.to_owned(), val);
            }
        } else {
            self.data_stores
                .get_or_insert_default(store.to_owned())
                .insert(field.to_owned(), val);
        }
        self.state_commits_total = self.state_commits_total.saturating_add(1);
        self.global_revision = next_rev;
        for (idx, actor) in self.actors.iter_mut().enumerate() {
            if self.program.actors[idx].reads.iter().any(|r| r == store) {
                actor.dirty = true;
            }
        }
        if let (Some(global_idx), Some(value_json)) = (self.isolated_actor_idx, relay_json) {
            self.push_effect(EffectIntent::RelayStoreWrite {
                actor_idx: global_idx,
                tx_id,
                capability: capability.to_owned(),
                store: store.to_owned(),
                field: field.to_owned(),
                value_json,
            });
        }
        Ok(())
    }

    /// Validates and applies one broker-routed B06 store update directly to
    /// `self.data_stores` without emitting `RelayStoreWrite` (zero echo) and
    /// without flushing resources yet.
    ///
    /// Returns `Ok(Some((prev_val, prev_seq)))` when applied, `Ok(None)` when
    /// skipped as an idempotent stale `relay_seq`, or `Err(code)` on failure.
    fn apply_store_update_no_flush(
        &mut self,
        store: &str,
        field: &str,
        relay_seq: u32,
        value_json: &str,
    ) -> Result<Option<(Value, Option<u32>)>, i32> {
        if relay_seq == 0 {
            return Err(ERR_INVALID_TAG);
        }
        let reads_store = self
            .program
            .actors
            .iter()
            .any(|a| a.reads.iter().any(|r| r == store));
        if !reads_store {
            return Err(ERR_INVALID_TAG);
        }
        let existing = self
            .data_stores
            .get(store)
            .and_then(|fields| fields.get(field))
            .ok_or(ERR_INVALID_TAG)?;
        let seq_key = (store.to_owned(), field.to_owned());
        let prev_seq = self.last_store_relay_seq.get(&seq_key).copied();
        if prev_seq.is_some_and(|prev| relay_seq <= prev) {
            return Ok(None);
        }
        let field_schema = self
            .program
            .data_stores
            .iter()
            .enumerate()
            .find(|(_, ds)| ds.name == store)
            .and_then(|(store_idx, ds)| {
                let field_idx = ds.fields.iter().position(|(k, _)| k == field)?;
                self.program
                    .store_field_types
                    .get(store_idx)
                    .and_then(|ft| ft.get(field_idx))
            });
        let parsed = if let Some(schema) = field_schema {
            parse_and_validate_json_with_profile(
                self.program.value_profile,
                value_json,
                schema,
                &self.program.scalars,
                &self.program.type_table,
            )
            .map_err(|_| ERR_JSON_PARSE)?
        } else {
            let initial = self
                .program
                .data_stores
                .iter()
                .find(|ds| ds.name == store)
                .and_then(|ds| ds.fields.iter().find(|(k, _)| k == field).map(|(_, v)| v))
                .unwrap_or(existing);
            let parsed = parse_json_with_profile(self.program.value_profile, value_json)
                .map_err(|_| ERR_JSON_PARSE)?;
            if !is_store_value_kind_compatible(initial, existing, &parsed) {
                return Err(ERR_JSON_PARSE);
            }
            parsed
        };
        let Some(next_rev) = self.global_revision.checked_add(1) else {
            let _ = self.fail_counter_overflow();
            return Err(ERR_RUNTIME);
        };
        let prev_val = self
            .data_stores
            .get_mut(store)
            .and_then(|fields| fields.insert(field.to_owned(), parsed))
            .expect("validated existing store field");
        self.last_store_relay_seq.insert(seq_key, relay_seq);
        self.state_commits_total = self.state_commits_total.saturating_add(1);
        self.global_revision = next_rev;
        for (idx, actor) in self.actors.iter_mut().enumerate() {
            if self.program.actors[idx].reads.iter().any(|r| r == store) {
                actor.dirty = true;
            }
        }
        Ok(Some((prev_val, prev_seq)))
    }

    /// Phase 1 of B2 transactional store-update delivery: validates and applies
    /// every update in `updates` without cloning the session/VDOM/resources and
    /// without flushing resources yet, returning an exact [`StoreBatchJournal`]
    /// for O(k) rollback if any subsequent phase fails.
    pub(crate) fn apply_store_updates_journaled(
        &mut self,
        updates: &[StoreUpdateInput],
    ) -> Result<StoreBatchJournal, i32> {
        if self.last_error.is_some() {
            return Err(ERR_RUNTIME);
        }
        if self.isolated_actor_idx.is_none() {
            return Err(ERR_INVALID_TAG);
        }
        let mut journal = StoreBatchJournal {
            orig_commits: self.state_commits_total,
            orig_global_rev: self.global_revision,
            orig_dirty: self.actors.iter().map(|a| a.dirty).collect(),
            undo: Vec::new(),
        };

        for upd in updates {
            match self.apply_store_update_no_flush(
                &upd.store,
                &upd.field,
                upd.relay_seq,
                &upd.value_json,
            ) {
                Ok(Some((prev_val, prev_seq))) => {
                    journal
                        .undo
                        .push((upd.store.clone(), upd.field.clone(), prev_val, prev_seq));
                }
                Ok(None) => {}
                Err(code) => {
                    journal.rollback(self);
                    return Err(code);
                }
            }
        }
        Ok(journal)
    }

    /// Delivers a broker-routed B06 data-store update into this VM without
    /// emitting an outbound `RelayStoreWrite` (preventing echo loops).
    pub fn deliver_store_update(
        &mut self,
        store: &str,
        field: &str,
        relay_seq: u32,
        value_json: &str,
    ) -> Result<(), i32> {
        let single = StoreUpdateInput {
            store: store.to_owned(),
            field: field.to_owned(),
            relay_seq,
            value_json: value_json.to_owned(),
        };
        self.deliver_store_update_batch(std::slice::from_ref(&single))?;
        Ok(())
    }

    /// Atomically delivers a batch of broker-routed B06 data-store updates
    /// into this isolated actor VM without emitting outbound `RelayStoreWrite`
    /// effects. Reconciles dependent resources ONCE after all updates commit,
    /// and rolls back every prior update and resource mutation if any step fails.
    ///
    /// Returns `Ok(any_applied)` or `Err(code)`.
    pub fn deliver_store_update_batch(
        &mut self,
        updates: &[StoreUpdateInput],
    ) -> Result<bool, i32> {
        self.with_tx_turn(|vm| {
            let store_journal = vm.apply_store_updates_journaled(updates)?;
            let any_applied = store_journal.any_applied();
            if any_applied {
                let res_journal = vm.flush_all_resources_journaled();
                if let Some(err) = vm.last_error.clone() {
                    res_journal.rollback(vm);
                    store_journal.rollback(vm);
                    return Err(runtime_error_code(&err));
                }
            }
            Ok(any_applied)
        })
    }

    /// Delivers a broker-routed B07 invalidation for `operation` to matching
    /// local resources without emitting an outbound `RelayInvalidate`.
    pub fn deliver_invalidation(
        &mut self,
        operation: &str,
        relay_seq: u32,
        is_late: bool,
    ) -> Result<(), i32> {
        self.with_tx_turn(|vm| {
            let _ = is_late;
            if vm.last_error.is_some() {
                return Err(ERR_RUNTIME);
            }
            if relay_seq == 0 {
                return Err(ERR_INVALID_TAG);
            }
            if vm
                .last_inv_relay_seq
                .get(operation)
                .is_some_and(|&prev| relay_seq <= prev)
            {
                return Ok(());
            }
            let program = Arc::clone(&vm.program);
            for actor_idx in 0..vm.actors.len() {
                let mut actor_matched = false;
                for r in &program.actors[actor_idx].resources {
                    if r.operation == operation {
                        if let Some(rt) = vm.actors[actor_idx].resources.get(&r.name)
                            && rt.invalidation.checked_add(1).is_none()
                        {
                            let _ = vm.fail_counter_overflow();
                            return Err(ERR_RUNTIME);
                        }
                        actor_matched = true;
                    }
                }
                if actor_matched && vm.actors[actor_idx].revision.checked_add(1).is_none() {
                    let _ = vm.fail_counter_overflow();
                    return Err(ERR_RUNTIME);
                }
            }
            let mut any_mutated = false;
            for actor_idx in 0..vm.actors.len() {
                let mut mutated = false;
                for r in &program.actors[actor_idx].resources {
                    if r.operation == operation {
                        if let Some(rt) = vm.actors[actor_idx].resources.get_mut(&r.name) {
                            rt.invalidation = rt.invalidation.checked_add(1).expect("pre-checked");
                            rt.force = true;
                        }
                        mutated = true;
                    }
                }
                if mutated {
                    vm.mark_actor_mutated(actor_idx);
                    any_mutated = true;
                }
            }
            vm.last_inv_relay_seq
                .insert(operation.to_owned(), relay_seq);
            if any_mutated && vm.last_error.is_none() {
                vm.flush_all_resources();
            }
            if let Some(err) = vm.last_error.as_deref() {
                return Err(runtime_error_code(err));
            }
            Ok(())
        })
    }

    fn cancel_action_executions(&mut self, actor_idx: usize, action_name: &str) {
        let matching_ids: Vec<u32> = self
            .pending_effects
            .iter()
            .filter_map(|(&id, eff)| match eff {
                PendingEffect::ActionAwait {
                    actor_idx: a,
                    execution,
                    ..
                } if *a == actor_idx && execution.action_name == action_name => Some(id),
                _ => None,
            })
            .collect();
        for id in matching_ids {
            self.pending_effects.remove(&id);
            self.push_effect(EffectIntent::Cancel { effect_id: id });
            if let Some(rt) = self.actors[actor_idx].actions.get_mut(action_name) {
                rt.active_count = rt.active_count.saturating_sub(1);
            }
        }
        self.mark_actor_action_changed(actor_idx);
    }

    fn operation_schema(&self, operation: &str, is_stream: bool) -> Option<TypeSpec> {
        let op = self
            .program
            .operations
            .iter()
            .find(|o| o.name == operation)?;
        if is_stream {
            op.item_type.clone().or_else(|| op.output_type.clone())
        } else {
            op.output_type.clone()
        }
    }

    pub fn deliver_response(&mut self, effect_id: u32, json_str: &str) -> Result<(), &'static str> {
        let profile = self.program.value_profile;
        self.deliver_response_with(effect_id, |schema, scalars, type_table| match schema {
            Some(schema) => parse_and_validate_json_with_profile(
                profile, json_str, &schema, scalars, type_table,
            ),
            None => parse_json_with_profile(profile, json_str),
        })
    }

    pub fn deliver_tagged_response(
        &mut self,
        effect_id: u32,
        variant: &str,
        raw_json: &str,
    ) -> Result<(), &'static str> {
        let profile = self.program.value_profile;
        self.deliver_response_with(effect_id, |schema, scalars, type_table| match schema {
            Some(schema) => parse_and_validate_tagged_json_with_profile(
                profile, variant, raw_json, &schema, scalars, type_table,
            ),
            None => Err("missing tagged union output schema"),
        })
    }

    fn deliver_response_with(
        &mut self,
        effect_id: u32,
        decode: impl FnOnce(
            Option<TypeSpec>,
            &[(String, ScalarSpec)],
            &[TypeSpec],
        ) -> Result<Value, &'static str>,
    ) -> Result<(), &'static str> {
        self.with_tx_turn(|vm| vm.deliver_response_with_inner(effect_id, decode))
    }

    fn deliver_response_with_inner(
        &mut self,
        effect_id: u32,
        decode: impl FnOnce(
            Option<TypeSpec>,
            &[(String, ScalarSpec)],
            &[TypeSpec],
        ) -> Result<Value, &'static str>,
    ) -> Result<(), &'static str> {
        if self.last_error.is_some() {
            return Ok(());
        }
        let is_stream = matches!(
            self.pending_effects.get(&effect_id),
            Some(PendingEffect::ResourceQuery {
                is_stream: true,
                ..
            })
        );
        // Remove non-stream pending effects BEFORE parsing JSON so malformed or
        // wrong-shaped responses can never strand a resource or suspended action.
        let pending = if is_stream {
            match self.pending_effects.get(&effect_id).cloned() {
                Some(p) => p,
                None => return Ok(()),
            }
        } else {
            match self.pending_effects.remove(&effect_id) {
                Some(p) => p,
                None => return Ok(()), // Stale or already cancelled.
            }
        };

        // Defense-in-depth: ignore any late response for an unmounted/retired scope.
        let (owner_scope, owner_gen) = pending.scope_owner();
        if !self.is_scope_live(pending.actor_idx(), owner_scope, owner_gen) {
            if is_stream {
                self.pending_effects.remove(&effect_id);
                self.push_effect(EffectIntent::Cancel { effect_id });
            }
            return Ok(());
        }

        let op_name = match &pending {
            PendingEffect::ResourceQuery { operation, .. }
            | PendingEffect::ActionAwait { operation, .. }
            | PendingEffect::Activation { operation, .. } => operation.clone(),
        };

        // Once a mutation has been dispatched and returned a response without a
        // refusal receipt, any malformed JSON or schema violation leaves server
        // side effects indeterminate and MUST settle as `Outcome::Unknown`
        // (`"unknown_completion"`), never `Failed(protocol)`.
        let is_mutation = match &pending {
            PendingEffect::ActionAwait { op_kind, .. } => {
                *op_kind == OP_MUTATION
                    || self
                        .program
                        .operations
                        .iter()
                        .any(|o| o.name == op_name && o.kind == OP_MUTATION)
            }
            PendingEffect::Activation { .. } => true,
            PendingEffect::ResourceQuery { .. } => false,
        };
        let decode_error_code = if is_mutation {
            "unknown_completion"
        } else {
            "protocol"
        };

        let schema = self.operation_schema(&op_name, is_stream);
        let decode_result = decode(schema, &self.program.scalars, &self.program.type_table);
        let validated = match decode_result {
            Ok(v) => v,
            Err(err_msg) => {
                if is_stream {
                    self.pending_effects.remove(&effect_id);
                    self.push_effect(EffectIntent::Cancel { effect_id });
                }
                self.settle_pending_error(effect_id, pending, decode_error_code, err_msg);
                if self.last_error.is_none() {
                    self.flush_all_resources();
                }
                return Ok(());
            }
        };

        match pending {
            PendingEffect::ResourceQuery {
                actor_idx,
                resource_name,
                family_key,
                generation,
                append,
                is_stream,
                ..
            } => {
                self.complete_resource_query(
                    actor_idx,
                    &resource_name,
                    family_key.as_deref(),
                    generation,
                    append,
                    is_stream,
                    validated,
                );
            }
            PendingEffect::ActionAwait {
                actor_idx,
                mut execution,
                settled,
                bind_name,
                operation,
                ..
            } => {
                self.trigger_op_invalidations(&operation, &validated);
                if self.last_error.is_some() {
                    return Ok(());
                }
                let delivered = if settled {
                    Value::variant("Returned", validated)
                } else {
                    validated
                };
                if let Some(name) = bind_name {
                    execution.locals.push((name, delivered));
                }
                self.actors[actor_idx].dirty = true;
                self.resume_execution(execution, 0);
            }
            PendingEffect::Activation {
                actor_idx,
                action,
                arguments,
                locals,
                scope_tag,
                scope_gen,
                operation,
            } => {
                self.trigger_op_invalidations(&operation, &validated);
                if self.last_error.is_some() {
                    return Ok(());
                }
                let interaction = Value::variant("Returned", validated);
                let eval_scope = scope_tag.as_deref().unwrap_or("");
                let mut evaluated = Vec::with_capacity(arguments.len());
                for arg_expr in &arguments {
                    let val = match self.eval_expr_fresh(
                        actor_idx,
                        arg_expr,
                        &locals,
                        Some(&interaction),
                        eval_scope,
                    ) {
                        Ok(v) => v,
                        Err(e) if is_fatal_runtime_error(&e) => {
                            self.last_error = Some(e);
                            return Ok(());
                        }
                        Err(_) => Value::Null,
                    };
                    evaluated.push(val);
                }
                self.actors[actor_idx].dirty = true;
                let caller = scope_tag.map(|tag| (tag, Some(scope_gen)));
                self.dispatch_action_depth(actor_idx, &action, evaluated, caller, 0);
            }
        }
        if self.last_error.is_none() {
            self.flush_all_resources();
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_activation_effect(
        &mut self,
        actor_idx: usize,
        operation: &str,
        arg_expr: &Expr,
        action: &str,
        arguments: &[Expr],
        locals: &[(String, Value)],
        scope_tag: &str,
    ) {
        let (owner_scope, owner_gen) = if scope_tag.is_empty() {
            (None, 0)
        } else {
            match self.resolve_mounted_scope(actor_idx, scope_tag) {
                Some((mounted, scope_gen)) => (Some(mounted), scope_gen),
                None => return, // Scope already unmounted.
            }
        };
        let mut arg_val = match self.eval_expr_fresh(actor_idx, arg_expr, locals, None, scope_tag) {
            Ok(v) => v,
            Err(e) if is_fatal_runtime_error(&e) => {
                self.last_error = Some(e);
                return;
            }
            Err(_) => Value::Null,
        };
        for ref_field in ["target", "editor", "reader"] {
            if let Some(target_id) = arg_val.get_field(ref_field).and_then(Value::as_str)
                && target_id.starts_with("wref-")
            {
                let resolved = self.resolve_ref(actor_idx, target_id);
                arg_val.set_field(ref_field, Value::Text(resolved));
            }
        }
        let Ok(effect_id) = self.alloc_effect_id() else {
            return;
        };
        let body_json = arg_val.to_json_string();
        self.pending_effects.insert(
            effect_id,
            PendingEffect::Activation {
                actor_idx,
                action: action.to_owned(),
                arguments: arguments.to_vec(),
                locals: locals.to_vec(),
                scope_tag: owner_scope,
                scope_gen: owner_gen,
                operation: operation.to_owned(),
            },
        );
        let emitted_actor = self.emitted_actor_idx(actor_idx);
        self.push_effect(EffectIntent::Fetch {
            effect_id,
            actor_idx: emitted_actor,
            op_kind: OP_MUTATION,
            operation: operation.to_owned(),
            body_json,
        });
    }

    pub fn complete_stream(&mut self, effect_id: u32) {
        self.with_tx_turn(|vm| vm.complete_stream_inner(effect_id));
    }

    fn complete_stream_inner(&mut self, effect_id: u32) {
        let is_stream = matches!(
            self.pending_effects.get(&effect_id),
            Some(PendingEffect::ResourceQuery {
                is_stream: true,
                ..
            })
        );
        if !is_stream {
            return;
        }
        let Some(PendingEffect::ResourceQuery {
            actor_idx,
            resource_name,
            family_key,
            generation,
            ..
        }) = self.pending_effects.remove(&effect_id)
        else {
            return;
        };
        let matched = {
            let Some(rt) = self.actors[actor_idx].resources.get_mut(&resource_name) else {
                return;
            };
            let cell = match &family_key {
                Some(k) => match rt.members.get_mut(k) {
                    Some(c) => c,
                    None => return,
                },
                None => &mut rt.root,
            };
            if cell.generation != generation {
                false
            } else {
                let Some(next_rev) = cell.revision.checked_add(1) else {
                    let _ = self.fail_counter_overflow();
                    return;
                };
                cell.pending = false;
                cell.appending = false;
                cell.complete = true;
                cell.status = "ready".to_owned();
                cell.active_effect = None;
                cell.revision = next_rev;
                true
            }
        };
        if matched {
            if family_key.is_some() {
                self.recompute_family_summary(actor_idx, &resource_name, true);
            }
            self.mark_actor_mutated(actor_idx);
            self.flush_all_resources();
        }
    }

    pub fn deliver_error(&mut self, effect_id: u32, code: &str, message: &str) {
        self.with_tx_turn(|vm| {
            let Some(pending) = vm.pending_effects.remove(&effect_id) else {
                return;
            };
            vm.settle_pending_error(effect_id, pending, code, message);
            vm.flush_all_resources();
        });
    }

    fn settle_pending_error(
        &mut self,
        effect_id: u32,
        pending: PendingEffect,
        code: &str,
        message: &str,
    ) {
        let (owner_scope, owner_gen) = pending.scope_owner();
        if !self.is_scope_live(pending.actor_idx(), owner_scope, owner_gen) {
            return;
        }
        match pending {
            PendingEffect::ResourceQuery {
                actor_idx,
                resource_name,
                family_key,
                generation,
                ..
            } => {
                let is_cancel = code.eq_ignore_ascii_case("cancelled");
                let matched = {
                    let Some(rt) = self.actors[actor_idx].resources.get_mut(&resource_name) else {
                        return;
                    };
                    let cell = match &family_key {
                        Some(k) => match rt.members.get_mut(k) {
                            Some(c) => c,
                            None => return,
                        },
                        None => &mut rt.root,
                    };
                    if cell.generation != generation {
                        false
                    } else {
                        let Some(next_rev) = cell.revision.checked_add(1) else {
                            let _ = self.fail_counter_overflow();
                            return;
                        };
                        cell.pending = false;
                        cell.appending = false;
                        cell.active_effect = None;
                        if is_cancel {
                            cell.status = "cancelled".to_owned();
                            cell.error = None;
                            cell.failure_code = None;
                        } else {
                            cell.status = "error".to_owned();
                            cell.failure_code = Some(code.to_owned());
                            cell.error = Some(if message.is_empty() {
                                code.to_owned()
                            } else {
                                message.to_owned()
                            });
                        }
                        cell.revision = next_rev;
                        true
                    }
                };
                if matched {
                    if family_key.is_some() {
                        self.recompute_family_summary(actor_idx, &resource_name, true);
                    }
                    self.mark_actor_mutated(actor_idx);
                }
            }
            PendingEffect::ActionAwait {
                actor_idx,
                mut execution,
                settled,
                op_kind: _,
                bind_name,
                ..
            } => {
                if settled {
                    let delivered = classify_error_outcome(effect_id, code);
                    if let Some(name) = bind_name {
                        execution.locals.push((name, delivered));
                    }
                    self.resume_execution(execution, 0);
                } else {
                    let action_name = execution.action_name.clone();
                    if let Some(rt) = self.actors[actor_idx].actions.get_mut(&action_name) {
                        rt.active_count = rt.active_count.saturating_sub(1);
                        rt.error = Some(if message.is_empty() {
                            code.to_owned()
                        } else {
                            message.to_owned()
                        });
                    }
                    self.mark_actor_action_changed(actor_idx);
                    self.drain_next_queued_action(actor_idx, &action_name, 0);
                }
            }
            PendingEffect::Activation {
                actor_idx,
                action,
                arguments,
                locals,
                scope_tag,
                scope_gen,
                ..
            } => {
                let interaction = classify_error_outcome(effect_id, code);
                let eval_scope = scope_tag.as_deref().unwrap_or("");
                let mut evaluated = Vec::with_capacity(arguments.len());
                for arg_expr in &arguments {
                    let val = match self.eval_expr_fresh(
                        actor_idx,
                        arg_expr,
                        &locals,
                        Some(&interaction),
                        eval_scope,
                    ) {
                        Ok(v) => v,
                        Err(e) if is_fatal_runtime_error(&e) => {
                            self.last_error = Some(e);
                            return;
                        }
                        Err(_) => Value::Null,
                    };
                    evaluated.push(val);
                }
                self.actors[actor_idx].dirty = true;
                let caller = scope_tag.map(|tag| (tag, Some(scope_gen)));
                self.dispatch_action_depth(actor_idx, &action, evaluated, caller, 0);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn complete_resource_query(
        &mut self,
        actor_idx: usize,
        res_name: &str,
        family_key: Option<&str>,
        generation: u32,
        append: bool,
        is_stream: bool,
        page: Value,
    ) {
        if self.last_error.is_some() {
            return;
        }
        let program = Arc::clone(&self.program);
        let Some(res_def) = program.actors[actor_idx]
            .resources
            .iter()
            .find(|r| r.name == res_name)
        else {
            return;
        };

        let merged_result: Option<(Value, u32, Option<String>, bool, bool)> = {
            let Some(rt) = self.actors[actor_idx].resources.get(res_name) else {
                return;
            };
            let cell = match family_key {
                Some(k) => match rt.members.get(k) {
                    Some(c) => c,
                    None => return,
                },
                None => &rt.root,
            };
            if cell.generation != generation {
                return;
            }
            if let Some(cursor) = &res_def.cursor {
                Some(merge_cursor_page(
                    cell,
                    &page,
                    cursor,
                    append,
                    program.value_profile,
                ))
            } else {
                Some((page, 1, None, true, false))
            }
        };

        let Some((final_data, pages, next_cursor, complete, capped)) = merged_result else {
            return;
        };

        // Pre-check all counter increments before mutating `cell`.
        let next_rev = {
            let rt = self.actors[actor_idx]
                .resources
                .get(res_name)
                .expect("resource exists");
            if family_key.is_some() && rt.root.revision.checked_add(1).is_none() {
                let _ = self.fail_counter_overflow();
                return;
            }
            let cell = match family_key {
                Some(k) => rt.members.get(k).expect("member exists"),
                None => &rt.root,
            };
            let Some(nr) = cell.revision.checked_add(1) else {
                let _ = self.fail_counter_overflow();
                return;
            };
            nr
        };
        let needed_actor_revs: u64 = if family_key.is_some() { 2 } else { 1 };
        if self.actors[actor_idx]
            .revision
            .checked_add(needed_actor_revs)
            .is_none()
        {
            let _ = self.fail_counter_overflow();
            return;
        }

        {
            let rt = self.actors[actor_idx]
                .resources
                .get_mut(res_name)
                .expect("resource exists");
            let cell = match family_key {
                Some(k) => rt.members.get_mut(k).expect("member exists"),
                None => &mut rt.root,
            };
            cell.data = final_data.clone();
            cell.pages = pages;
            if let Some(nc) = &next_cursor
                && !cell.seen_cursors.contains(nc)
            {
                cell.seen_cursors.push(nc.clone());
            }
            cell.next_cursor = next_cursor;
            if is_stream {
                cell.complete = false;
                cell.capped = false;
                cell.pending = true;
                cell.appending = false;
                cell.status = "streaming".to_owned();
            } else {
                cell.complete = complete;
                cell.capped = capped;
                cell.pending = false;
                cell.appending = false;
                cell.status = "ready".to_owned();
                cell.active_effect = None;
            }
            cell.error = None;
            cell.failure_code = None;
            cell.revision = next_rev;
        }

        if family_key.is_some() {
            self.recompute_family_summary(actor_idx, res_name, true);
            if self.last_error.is_some() {
                return;
            }
        }
        self.mark_actor_mutated(actor_idx);
        if self.last_error.is_some() {
            return;
        }

        if let Some(ready_action) = &res_def.ready {
            self.dispatch_action(actor_idx, ready_action, vec![final_data]);
        }
    }

    fn trigger_op_invalidations(&mut self, operation: &str, response: &Value) {
        if self.last_error.is_some() {
            return;
        }
        let program = Arc::clone(&self.program);
        let Some(op_spec) = program.operations.iter().find(|op| op.name == operation) else {
            return;
        };
        let resp_tag = response.get_field("tag").and_then(Value::as_str);
        let mut invalidated_ops: FlatSet<String> = FlatSet::new();
        let mut matched_when_tags: Vec<Option<String>> = Vec::new();
        for (targets, when_tag) in &op_spec.invalidates {
            let matches = match when_tag {
                Some(expected) => resp_tag == Some(expected.as_str()),
                None => true,
            };
            if matches {
                for t in targets {
                    if !t.is_empty() {
                        invalidated_ops.insert(t.clone());
                    }
                }
                if self.isolated_actor_idx.is_some()
                    && !targets.is_empty()
                    && !matched_when_tags.contains(when_tag)
                {
                    matched_when_tags.push(when_tag.clone());
                }
            }
        }
        if invalidated_ops.is_empty() && matched_when_tags.is_empty() {
            return;
        }
        // Pre-check EVERY matching resource `invalidation` counter and actor `revision`
        // across ALL actors BEFORE mutating any resource or actor.
        for actor_idx in 0..self.actors.len() {
            let mut actor_matched = false;
            for r in &program.actors[actor_idx].resources {
                if invalidated_ops.contains(r.operation.as_str()) {
                    if let Some(rt) = self.actors[actor_idx].resources.get(&r.name)
                        && rt.invalidation.checked_add(1).is_none()
                    {
                        let _ = self.fail_counter_overflow();
                        return;
                    }
                    actor_matched = true;
                }
            }
            if actor_matched && self.actors[actor_idx].revision.checked_add(1).is_none() {
                let _ = self.fail_counter_overflow();
                return;
            }
        }
        for actor_idx in 0..self.actors.len() {
            let mut mutated = false;
            for r in &program.actors[actor_idx].resources {
                if invalidated_ops.contains(r.operation.as_str()) {
                    if let Some(rt) = self.actors[actor_idx].resources.get_mut(&r.name) {
                        rt.invalidation = rt.invalidation.checked_add(1).expect("pre-checked");
                        rt.force = true;
                    }
                    mutated = true;
                }
            }
            if mutated {
                self.mark_actor_mutated(actor_idx);
            }
        }
        if let Some(global_idx) = self.isolated_actor_idx {
            for when_tag in matched_when_tags {
                self.push_effect(EffectIntent::RelayInvalidate {
                    actor_idx: global_idx,
                    operation: operation.to_owned(),
                    when_tag,
                });
            }
        }
    }

    pub fn dispatch_drag_drop(
        &mut self,
        actor_idx: usize,
        interaction_name: &str,
        source_val: Value,
        target_val: Value,
    ) -> bool {
        self.with_tx_turn(|vm| {
            let program = Arc::clone(&vm.program);
            let Some(inter) = program
                .actors
                .get(actor_idx)
                .and_then(|a| a.interactions.iter().find(|i| i.name == interaction_name))
            else {
                return false;
            };
            let locals = vec![
                ("$dragSource".to_owned(), source_val.clone()),
                ("$dragTarget".to_owned(), target_val.clone()),
            ];
            let accepted = match vm.eval_expr_fresh(actor_idx, &inter.accept, &locals, None, "") {
                Ok(v) => v.as_bool().unwrap_or(false),
                Err(e) if is_fatal_runtime_error(&e) => {
                    vm.last_error = Some(e);
                    return false;
                }
                Err(_) => false,
            };
            if !accepted {
                return false;
            }
            vm.dispatch_action(actor_idx, &inter.action, vec![source_val, target_val]);
            if vm.last_error.is_none() {
                vm.flush_all_resources();
            }
            true
        })
    }

    pub fn dispose_all(&mut self) {
        let ids: Vec<u32> = self.pending_effects.keys().copied().collect();
        self.pending_effects.clear();
        for id in ids {
            self.push_effect(EffectIntent::Cancel { effect_id: id });
        }
    }
}

fn is_store_value_kind_compatible(initial: &Value, existing: &Value, incoming: &Value) -> bool {
    match (initial, existing, incoming) {
        (Value::Null, Value::Null, _) => true,
        (Value::Null, _, Value::Null) => true,
        (Value::Null, cur, next) => std::mem::discriminant(cur) == std::mem::discriminant(next),
        (init, _, next) => std::mem::discriminant(init) == std::mem::discriminant(next),
    }
}

pub fn event_payload_to_value(payload: &EventPayload) -> Value {
    event_payload_to_value_for(payload, false)
}

pub fn event_payload_to_value_for(payload: &EventPayload, is_textkeydown: bool) -> Value {
    event_value(payload, is_textkeydown, ValueProfile::Bounded)
}
pub(crate) fn event_value(
    payload: &EventPayload,
    is_textkeydown: bool,
    profile: ValueProfile,
) -> Value {
    match payload {
        EventPayload::None { mods } => mods_record(*mods),
        EventPayload::Input {
            value,
            checked,
            number,
        } => Value::record(vec![
            ("value".to_owned(), Value::Text(value.clone())),
            ("checked".to_owned(), Value::Bool(*checked)),
            ("number".to_owned(), number.map_or(Value::Null, Value::Num)),
        ]),
        EventPayload::Key {
            key,
            code,
            mods,
            repeat,
            composing,
            value,
            time_stamp,
        } => {
            let key_rec = Value::record(vec![
                ("alt".to_owned(), Value::Bool(mods & 1 != 0)),
                ("ctrl".to_owned(), Value::Bool(mods & 2 != 0)),
                ("shift".to_owned(), Value::Bool(mods & 4 != 0)),
                ("meta".to_owned(), Value::Bool(mods & 8 != 0)),
                ("key".to_owned(), Value::Text(key.clone())),
                ("code".to_owned(), Value::Text(code.clone())),
                ("repeat".to_owned(), Value::Bool(*repeat)),
                ("composing".to_owned(), Value::Bool(*composing)),
                ("time_stamp".to_owned(), Value::Num(*time_stamp)),
            ]);
            if is_textkeydown {
                Value::record(vec![
                    ("key".to_owned(), key_rec),
                    ("value".to_owned(), Value::Text(value.clone())),
                ])
            } else {
                key_rec
            }
        }
        EventPayload::Pointer {
            mods,
            x,
            y,
            button,
            buttons,
            pointer_id,
        } => Value::record(vec![
            ("alt".to_owned(), Value::Bool(mods & 1 != 0)),
            ("ctrl".to_owned(), Value::Bool(mods & 2 != 0)),
            ("shift".to_owned(), Value::Bool(mods & 4 != 0)),
            ("meta".to_owned(), Value::Bool(mods & 8 != 0)),
            ("x".to_owned(), Value::Num(*x)),
            ("y".to_owned(), Value::Num(*y)),
            ("button".to_owned(), Value::Num(*button as f64)),
            ("buttons".to_owned(), Value::Num(*buttons as f64)),
            ("pointer_id".to_owned(), Value::Num(*pointer_id as f64)),
        ]),
        EventPayload::Toggle { open } => {
            Value::record(vec![("open".to_owned(), Value::Bool(*open))])
        }
        EventPayload::Cancel { reason } => {
            Value::record(vec![("reason".to_owned(), Value::Text(reason.clone()))])
        }
        EventPayload::Json { json } => {
            parse_json_with_profile(profile, json).unwrap_or(Value::Null)
        }
    }
}

fn mods_record(mods: u8) -> Value {
    Value::record(vec![
        ("alt".to_owned(), Value::Bool(mods & 1 != 0)),
        ("ctrl".to_owned(), Value::Bool(mods & 2 != 0)),
        ("shift".to_owned(), Value::Bool(mods & 4 != 0)),
        ("meta".to_owned(), Value::Bool(mods & 8 != 0)),
    ])
}

fn lookup_local<'a>(locals: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    locals.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v)
}

fn set_nested_field(target: &mut Value, path: &[String], val: Value) {
    if path.is_empty() {
        *target = val;
        return;
    }
    if path.len() == 1 {
        target.set_field(&path[0], val);
        return;
    }
    if let Some(fields) = target.record_mut()
        && let Some((_, next)) = fields.iter_mut().find(|(k, _)| k == &path[0])
    {
        set_nested_field(next, &path[1..], val);
    }
}

// Check transient results even when the caller only reads their length.
// Ordinary value traversal and JSON wire conversion have independent limits.
struct ResultBudget {
    nodes: usize,
    bytes: usize,
    depth: usize,
    text_bytes: usize,
    list_items: usize,
}

impl ResultBudget {
    fn visit<'a>(
        &mut self,
        value: &Value,
        mut ty: &'a TypeSpec,
        table: &'a [TypeSpec],
        depth: usize,
    ) -> Result<(), &'static str> {
        const REJECT: &str = "VALUE_REJECTED";
        if depth > self.depth {
            return Err(REJECT);
        }
        self.nodes = self.nodes.checked_sub(1).ok_or(REJECT)?;
        if let TypeSpec::Ref(index) = ty {
            ty = table.get(*index as usize).ok_or(REJECT)?;
            if matches!(ty, TypeSpec::Ref(_)) {
                return Err(REJECT);
            }
        }
        match (value, ty) {
            (Value::Null, _) => (),
            (_, TypeSpec::Option(inner)) => self.visit(value, inner, table, depth + 1)?,
            (Value::Text(text), _) => {
                if matches!(ty, TypeSpec::Text) && text.len() > self.text_bytes {
                    return Err(REJECT);
                }
                self.bytes = self.bytes.checked_sub(text.len()).ok_or(REJECT)?;
            }
            (Value::List(items), _) => {
                if items.len() > self.list_items {
                    return Err(REJECT);
                }
                let inner = match ty {
                    TypeSpec::List(inner) => inner.as_ref(),
                    _ => &TypeSpec::Any,
                };
                for item in items.iter() {
                    self.visit(item, inner, table, depth + 1)?;
                }
            }
            (Value::Record(_), TypeSpec::Union(variants)) => {
                let tag = value
                    .get_field("tag")
                    .and_then(Value::as_str)
                    .ok_or(REJECT)?;
                let (_, inner) = variants.iter().find(|(k, _)| k == tag).ok_or(REJECT)?;
                self.visit(
                    value.get_field("value").ok_or(REJECT)?,
                    inner,
                    table,
                    depth + 1,
                )?;
            }
            (Value::Record(fields), _) => {
                for (field, item) in fields.iter() {
                    let inner = match ty {
                        TypeSpec::Record(types) | TypeSpec::Patch(types) => types
                            .iter()
                            .find(|(name, _)| name == field)
                            .map(|(_, t)| t)
                            .unwrap_or(&TypeSpec::Any),
                        _ => &TypeSpec::Any,
                    };
                    self.visit(item, inner, table, depth + 1)?;
                }
            }
            _ => (),
        }
        Ok(())
    }
}

fn checked_collection_call(name: &str, args: &[Value], program: &Program) -> Result<Value, String> {
    let profile = program.value_profile;
    let Some(rest) = name.strip_prefix("$result:") else {
        return collection_call(name, args, profile, program);
    };
    let (mut budget, ty, op) = result_budget(rest, program)?;
    let result = collection_call(op, args, profile, program)?;
    budget.visit(&result, ty, &program.type_table, 0)?;
    Ok(result)
}

fn result_budget<'a, 'p>(
    rest: &'a str,
    program: &'p Program,
) -> Result<(ResultBudget, &'p TypeSpec, &'a str), String> {
    const REJECT: &str = "VALUE_REJECTED";
    let profile = program.value_profile;
    let mut fields = rest.splitn(6, ':');
    let mut number = || {
        fields
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .map(|n| n as usize)
            .ok_or(REJECT)
    };
    let nodes = number()?;
    let bytes = number()?;
    let depth = number()?;
    let complete_depth = number()?;
    let ty = program.type_table.get(number()?).ok_or(REJECT)?;
    let op = fields.next().ok_or(REJECT)?;
    let budget = ResultBudget {
        nodes: profile.limit(nodes),
        bytes: profile.limit(bytes),
        // Legacy $result calls carry only aggregate limits. $collect
        // additionally supplies the per-value limits for callback results.
        text_bytes: usize::MAX,
        list_items: usize::MAX,
        depth: if profile == ValueProfile::Complete {
            complete_depth
        } else {
            depth
        },
    };
    Ok((budget, ty, op))
}

// Unqualified WIR calls use the public program defaults. Overrides belong to
// the call, independently of the VM's storage limits and the wire decoder.
fn collection_call(
    call: &str,
    args: &[Value],
    profile: ValueProfile,
    program: &Program,
) -> Result<Value, String> {
    const REJECT: &str = "VALUE_REJECTED";
    let limit = |raw: &str| {
        raw.parse::<u32>()
            .ok()
            .filter(|n| *n > 0 && !raw.starts_with('+'))
            .map(|n| n as usize)
            .ok_or(REJECT)
    };
    let (op, max, count_max) = match call {
        "substring" => (call, 400_000, MAX_TEXT_BYTES),
        "item_at" => (call, 999, 0),
        "take" | "drop" | "chunk" | "split" | "flatten" => (call, 1000, 0),
        _ => {
            let fields = call.strip_prefix("$bounds:").ok_or(REJECT)?;
            let (op, bounds) = fields.split_once(':').ok_or(REJECT)?;
            match op {
                "substring" => {
                    let (start, count) = bounds.split_once(':').ok_or(REJECT)?;
                    (op, limit(start)?, limit(count)?)
                }
                "take" | "drop" | "chunk" | "split" | "split_zone" | "split_currency"
                | "flatten" => (op, limit(bounds)?, 0),
                _ => return Err(REJECT.into()),
            }
        }
    };
    let index = |v: &Value, bound: usize| {
        v.as_num()
            .filter(|n| n.fract() == 0.0 && (0.0..=bound as f64).contains(n))
            .map(|n| n as usize)
            .ok_or(REJECT)
    };
    match (op, args) {
        ("flatten", [Value::List(rows)]) => {
            let mut count = 0usize;
            for row in rows.iter() {
                count = count
                    .checked_add(row.as_list().ok_or(REJECT)?.len())
                    .ok_or(REJECT)?;
                if count > max {
                    return Err(REJECT.into());
                }
            }
            let mut out = Vec::with_capacity(count);
            for row in rows.iter() {
                out.extend_from_slice(row.as_list().ok_or(REJECT)?);
            }
            Ok(Value::list(out))
        }
        ("substring", [Value::Text(s), start, count]) => {
            let start = index(start, max)?;
            let count = index(count, count_max)?;
            let out: String = s.chars().skip(start).take(count).collect();
            if out.len() > profile.limit(count_max) {
                return Err(REJECT.into());
            }
            Ok(Value::Text(out))
        }
        ("split" | "split_zone" | "split_currency", [Value::Text(s), Value::Text(sep)]) => {
            let mut parts = Vec::new();
            let mut push = |part: &str| {
                if parts.len() == max {
                    return Err(REJECT);
                }
                // Splitting preserves the input's refined element type. A
                // proper fragment of an admitted three-letter code is invalid.
                if op == "split_currency" && wodget_dom_vocab::currency::minor_units(part).is_none()
                {
                    return Err(REJECT);
                }
                if op == "split_zone" {
                    let valid = match program.scalars.iter().find(|(name, _)| name == "Zone") {
                        Some((_, spec @ ScalarSpec::Zone { .. })) => {
                            spec.normalize_for(part, profile).is_some()
                        }
                        // Earlier WIR supplied names through the transition tables.
                        _ => {
                            crate::value::fixed_zone_offset(part).is_some()
                                || program.zone_tables.iter().any(|z| z.name == part)
                        }
                    };
                    if !valid {
                        return Err(REJECT);
                    }
                }
                parts.push(Value::Text(part.to_owned()));
                Ok(())
            };
            if sep.is_empty() {
                for scalar in s.chars() {
                    push(scalar.encode_utf8(&mut [0; 4]))?;
                }
            } else {
                for part in s.split(sep) {
                    push(part)?;
                }
            }
            Ok(Value::list(parts))
        }
        (_, [Value::List(items), arg]) => {
            let n = index(arg, max)?;
            match op {
                "item_at" => Ok(items.get(n).cloned().unwrap_or(Value::Null)),
                "take" => Ok(Value::list(items[..n.min(items.len())].to_vec())),
                "drop" if items.len().saturating_sub(n) <= max => {
                    Ok(Value::list(items[n.min(items.len())..].to_vec()))
                }
                "chunk" if n > 0 && items.len().div_ceil(n) <= profile.limit(max) => Ok(
                    Value::list(items.chunks(n).map(|c| Value::list(c.to_vec())).collect()),
                ),
                _ => Err(REJECT.into()),
            }
        }
        _ => Err(REJECT.into()),
    }
}

fn math_finite_arg(val: &Value) -> Result<f64, String> {
    match val.as_num() {
        Some(n) if n.is_finite() => Ok(n),
        _ => Err("MATH_DOMAIN".to_owned()),
    }
}

fn math_arg1(vals: &[Value]) -> Result<f64, String> {
    if vals.len() != 1 {
        return Err("MATH_DOMAIN".to_owned());
    }
    math_finite_arg(&vals[0])
}

fn math_arg2(vals: &[Value]) -> Result<(f64, f64), String> {
    if vals.len() != 2 {
        return Err("MATH_DOMAIN".to_owned());
    }
    Ok((math_finite_arg(&vals[0])?, math_finite_arg(&vals[1])?))
}

fn math_arg3(vals: &[Value]) -> Result<(f64, f64, f64), String> {
    if vals.len() != 3 {
        return Err("MATH_DOMAIN".to_owned());
    }
    Ok((
        math_finite_arg(&vals[0])?,
        math_finite_arg(&vals[1])?,
        math_finite_arg(&vals[2])?,
    ))
}

fn math_result(res: f64) -> Result<Value, String> {
    if res.is_finite() {
        Ok(Value::Num(res))
    } else {
        Err("MATH_DOMAIN".to_owned())
    }
}

/// ECMAScript `Math.min` signed-zero parity for finite inputs: `min(-0.0, +0.0) == -0.0`.
fn js_min(a: f64, b: f64) -> f64 {
    if a < b {
        a
    } else if b < a {
        b
    } else if a == 0.0 && (a.is_sign_negative() || b.is_sign_negative()) {
        -0.0
    } else {
        a
    }
}

/// ECMAScript `Math.max` signed-zero parity for finite inputs: `max(-0.0, +0.0) == +0.0`.
fn js_max(a: f64, b: f64) -> f64 {
    if a > b {
        a
    } else if b > a {
        b
    } else if a == 0.0 && (a.is_sign_positive() || b.is_sign_positive()) {
        0.0
    } else {
        a
    }
}

fn eval_binary(op: BinaryOp, l: &Value, r: &Value) -> Result<Value, String> {
    match op {
        BinaryOp::Add => match (l, r) {
            (Value::Text(_), _) | (_, Value::Text(_)) => Ok(Value::Text(format!(
                "{}{}",
                l.to_display_string(),
                r.to_display_string()
            ))),
            (Value::Num(a), Value::Num(b)) => Ok(Value::Num(a + b)),
            _ => Err("invalid + operands".to_owned()),
        },
        BinaryOp::Sub => match (l, r) {
            (Value::Num(a), Value::Num(b)) => Ok(Value::Num(a - b)),
            _ => Err("invalid - operands".to_owned()),
        },
        BinaryOp::Mul => match (l, r) {
            (Value::Num(a), Value::Num(b)) => Ok(Value::Num(a * b)),
            _ => Err("invalid * operands".to_owned()),
        },
        BinaryOp::Div => match (l, r) {
            (Value::Num(a), Value::Num(b)) if *b != 0.0 => Ok(Value::Num(a / b)),
            _ => Err("division error".to_owned()),
        },
        BinaryOp::Eq => Ok(Value::Bool(l.structural_eq(r))),
        BinaryOp::Neq => Ok(Value::Bool(!l.structural_eq(r))),
        BinaryOp::Lt => Ok(Value::Bool(l.cmp_order(r).is_lt())),
        BinaryOp::Lte => Ok(Value::Bool(l.cmp_order(r).is_le())),
        BinaryOp::Gt => Ok(Value::Bool(l.cmp_order(r).is_gt())),
        BinaryOp::Gte => Ok(Value::Bool(l.cmp_order(r).is_ge())),
        BinaryOp::And | BinaryOp::Or => unreachable!("short-circuited"),
    }
}

fn select_match_arm<'a, T>(
    is_option: bool,
    val: &Value,
    arms: &'a [MatchArm<T>],
) -> Option<(&'a MatchArm<T>, Value)> {
    let looks_option = is_option
        || val.is_null()
        || (!matches!(val, Value::Record(_))
            && arms.iter().any(
                |a| matches!(&a.pattern, MatchPattern::Named(n) if n == "Some" || n == "None"),
            ));

    let (tag, payload): (&str, Value) = if looks_option {
        if val.is_null() {
            ("None", Value::Null)
        } else {
            ("Some", val.clone())
        }
    } else if let Some(Value::Text(t)) = val.get_field("tag") {
        let p = val.get_field("value").cloned().unwrap_or(Value::Null);
        (t.as_str(), p)
    } else {
        ("", val.clone())
    };

    for arm in arms {
        if let MatchPattern::Named(pat) = &arm.pattern
            && pat == tag
        {
            return Some((arm, payload));
        }
    }
    for arm in arms {
        if matches!(arm.pattern, MatchPattern::Default) {
            return Some((arm, payload));
        }
    }
    None
}

fn classify_error_outcome(effect_id: u32, code: &str) -> Value {
    if code.eq_ignore_ascii_case("unknown") || code.eq_ignore_ascii_case("unknown_completion") {
        Value::variant(
            "Unknown",
            Value::record(vec![(
                "id".to_owned(),
                Value::Text(format!("effect-{effect_id}")),
            )]),
        )
    } else if code.eq_ignore_ascii_case("cancelled") {
        Value::variant("Cancelled", Value::Null)
    } else {
        Value::variant("Failed", host_problem(Some(code)))
    }
}

fn host_problem(code: Option<&str>) -> Value {
    let normalized = match code.unwrap_or("unavailable") {
        "CAP_DENIED" | "denied" => "denied",
        "FORBIDDEN" | "forbidden" => "forbidden",
        "NOT_FOUND" | "not_found" => "not_found",
        "SESSION_EXPIRED" | "session_expired" => "session_expired",
        "AUTH_REQUIRED" | "auth_required" => "auth_required",
        "CONFLICT" | "conflict" => "conflict",
        "PROTOCOL_ERROR"
        | "protocol"
        | "TYPE_DENIED"
        | "REFERENCE_LOCAL_ONLY"
        | "REFERENCE_OWNER"
        | "DOCUMENT_OWNER"
        | "DOCUMENT_TYPE"
        | "DOCUMENT_PHASE" => "protocol",
        "RESOURCE_BUDGET" | "VALUE_REJECTED" | "DOCUMENT_LIMIT" | "budget" => "budget",
        _ => "unavailable",
    };
    let retry = if normalized == "auth_required" {
        "explicit"
    } else if matches!(
        normalized,
        "denied" | "forbidden" | "session_expired" | "protocol" | "budget"
    ) {
        "never"
    } else {
        "safe"
    };
    Value::record(vec![
        ("code".to_owned(), Value::Text(normalized.to_owned())),
        ("retry".to_owned(), Value::Text(retry.to_owned())),
    ])
}

fn merge_cursor_page(
    cell: &ResourceCell,
    page: &Value,
    cursor: &CursorOptions,
    append: bool,
    profile: ValueProfile,
) -> (Value, u32, Option<String>, bool, bool) {
    let more = page
        .get_field(&cursor.more)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let next = if more {
        page.get_field(&cursor.next)
            .and_then(Value::as_str)
            .map(str::to_owned)
    } else {
        None
    };

    let existing = if append {
        cell.data
            .get_field(&cursor.items)
            .and_then(Value::as_list)
            .unwrap_or(&[])
    } else {
        &[]
    };
    let incoming = page
        .get_field(&cursor.items)
        .and_then(Value::as_list)
        .unwrap_or(&[]);

    let max_items = (cursor.max_items as usize).min(profile.limit(MAX_LIST_ITEMS));
    let mut merged: Vec<Value> = Vec::with_capacity(existing.len() + incoming.len());
    let mut key_to_pos: BTreeMap<String, usize> = BTreeMap::new();

    for row in existing {
        if merged.len() >= max_items {
            break;
        }
        let k = row
            .get_field(&cursor.key)
            .map_or_else(String::new, Value::to_display_string);
        key_to_pos.insert(k, merged.len());
        merged.push(row.clone());
    }
    for row in incoming {
        let k = row
            .get_field(&cursor.key)
            .map_or_else(String::new, Value::to_display_string);
        if let Some(&pos) = key_to_pos.get(&k) {
            merged[pos] = row.clone();
        } else if merged.len() < max_items {
            key_to_pos.insert(k, merged.len());
            merged.push(row.clone());
        }
    }

    let mut out_page = page.clone();
    let merged_len = merged.len();
    out_page.set_field(&cursor.items, Value::list(merged));

    let pages = if append { cell.pages + 1 } else { 1 };
    let complete = !more || next.is_none();
    let capped = more && (pages >= cursor.max_pages || merged_len >= max_items);
    (out_page, pages, next, complete, capped)
}

pub fn default_op_kind() -> u8 {
    OP_QUERY
}

fn scope_var_name(use_id: u32) -> String {
    let mut s = String::with_capacity(12);
    s.push_str("$scope");
    push_u64(&mut s, u64::from(use_id));
    s
}

fn build_resource_identity(arg: &Value, watch: &Value, parent_revs: &[u32]) -> String {
    let mut s = arg.to_canonical_json();
    s.push('|');
    s.push_str(&watch.to_canonical_json());
    s.push('|');
    for (i, &rev) in parent_revs.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        push_u64(&mut s, u64::from(rev));
    }
    s
}

fn append_invalidation(identity: &str, inv: u32) -> String {
    let mut s = String::with_capacity(identity.len() + 12);
    s.push_str(identity);
    s.push('|');
    push_u64(&mut s, u64::from(inv));
    s
}

fn is_form_record(v: &Value) -> bool {
    v.get_field("draft").is_some()
        && v.get_field("baseline").is_some()
        && v.get_field("dirty_fields").is_some()
        && v.get_field("versions").is_some()
}

fn init_form_value(mut form: Value, owner: u32) -> Value {
    form.set_field("owner", Value::Num(f64::from(owner)));
    if form.get_field("epoch").is_none() {
        form.set_field("epoch", Value::Num(0.0));
    }
    if form.get_field("accepted").is_none() {
        form.set_field("accepted", Value::Num(-1.0));
    }
    if form.get_field("server_issues").is_none() {
        form.set_field("server_issues", Value::list(Vec::new()));
    }
    form
}

fn make_form_initial(draft: Value, owner: u32, epoch: f64) -> Value {
    let mut flags = Vec::new();
    let mut versions = Vec::new();
    if let Value::Record(fields) = &draft {
        for (k, _) in fields.iter() {
            flags.push((k.clone(), Value::Bool(false)));
            versions.push((k.clone(), Value::Num(0.0)));
        }
    }
    Value::record(vec![
        ("draft".to_owned(), draft.clone()),
        ("baseline".to_owned(), draft),
        ("dirty".to_owned(), Value::Bool(false)),
        ("dirty_fields".to_owned(), Value::record(flags.clone())),
        ("touched".to_owned(), Value::record(flags)),
        ("submitted".to_owned(), Value::Bool(false)),
        ("generation".to_owned(), Value::Num(0.0)),
        ("baseline_generation".to_owned(), Value::Num(0.0)),
        ("owner".to_owned(), Value::Num(f64::from(owner))),
        ("epoch".to_owned(), Value::Num(epoch)),
        ("versions".to_owned(), Value::record(versions)),
        ("accepted".to_owned(), Value::Num(-1.0)),
        ("server_issues".to_owned(), Value::list(Vec::new())),
    ])
}

fn ticket_matches_form(form: &Value, ticket: &Value) -> bool {
    let f_owner = form.get_field("owner").and_then(Value::as_num);
    let t_owner = ticket.get_field("owner").and_then(Value::as_num);
    let f_epoch = form.get_field("epoch").and_then(Value::as_num);
    let t_epoch = ticket.get_field("epoch").and_then(Value::as_num);
    let f_accepted = form
        .get_field("accepted")
        .and_then(Value::as_num)
        .unwrap_or(-1.0);
    let t_gen = ticket
        .get_field("generation")
        .and_then(Value::as_num)
        .unwrap_or(-1.0);
    f_owner == t_owner && f_epoch == t_epoch && t_gen > f_accepted
}

fn recompute_form_dirty(form: &mut Value) {
    let mut dirty_fields = Vec::new();
    let mut any_dirty = false;
    if let Some(Value::Record(draft_fields)) = form.get_field("draft") {
        let baseline = form.get_field("baseline");
        for (k, dv) in draft_fields.iter() {
            let bv = baseline.and_then(|b| b.get_field(k));
            let is_dirty = bv.is_none_or(|b| dv.to_canonical_json() != b.to_canonical_json());
            if is_dirty {
                any_dirty = true;
            }
            dirty_fields.push((k.clone(), Value::Bool(is_dirty)));
        }
    }
    form.set_field("dirty_fields", Value::record(dirty_fields));
    form.set_field("dirty", Value::Bool(any_dirty));
}

fn assign_nested_with_form(target: &mut Value, path: &[String], val: Value) {
    if is_form_record(target)
        && path.first().map(String::as_str) == Some("draft")
        && let Some(field) = path.get(1)
    {
        set_nested_field(target, path, val);
        let next_gen = target
            .get_field("generation")
            .and_then(Value::as_num)
            .unwrap_or(0.0)
            + 1.0;
        target.set_field("generation", Value::Num(next_gen));
        if let Some(fields) = target.record_mut()
            && let Some((_, versions)) = fields.iter_mut().find(|(k, _)| k == "versions")
        {
            versions.set_field(field, Value::Num(next_gen));
        }
        target.set_field("server_issues", Value::list(Vec::new()));
        recompute_form_dirty(target);
    } else {
        set_nested_field(target, path, val);
    }
}

fn expr_reads_actions(expr: &Expr) -> bool {
    match expr {
        Expr::SrcAction { .. } => true,
        Expr::Literal(_)
        | Expr::SrcState { .. }
        | Expr::SrcLocal { .. }
        | Expr::SrcResource { .. }
        | Expr::SrcData { .. }
        | Expr::SrcInteraction { .. }
        | Expr::Derived { .. } => false,
        Expr::Unary { val, .. } | Expr::Length(val) | Expr::Field { base: val, .. } => {
            expr_reads_actions(val)
        }
        Expr::Binary { lhs, rhs, .. }
        | Expr::Transform {
            items: lhs,
            body: rhs,
            ..
        } => expr_reads_actions(lhs) || expr_reads_actions(rhs),
        Expr::If { cond, yes, no } => {
            expr_reads_actions(cond) || expr_reads_actions(yes) || expr_reads_actions(no)
        }
        Expr::Record(fields) => fields.iter().any(|(_, v)| expr_reads_actions(v)),
        Expr::List(items) | Expr::Call { args: items, .. } | Expr::UserCall { args: items, .. } => {
            items.iter().any(expr_reads_actions)
        }
        Expr::Let { bindings, body } => {
            bindings.iter().any(|(_, v)| expr_reads_actions(v)) || expr_reads_actions(body)
        }
        Expr::Match { value, arms, .. } => {
            expr_reads_actions(value) || arms.iter().any(|a| expr_reads_actions(&a.body))
        }
        Expr::PairTransform {
            items, other, body, ..
        } => {
            expr_reads_actions(items)
                || other.as_deref().is_some_and(expr_reads_actions)
                || expr_reads_actions(body)
        }
        Expr::Fold {
            items,
            initial,
            body,
            ..
        } => expr_reads_actions(items) || expr_reads_actions(initial) || expr_reads_actions(body),
        Expr::Reference { owner, key, .. } => {
            owner.as_deref().is_some_and(expr_reads_actions)
                || key.as_deref().is_some_and(expr_reads_actions)
        }
    }
}

fn group_digits(digits: &str, grouping: &str) -> String {
    if grouping != "grouped" || digits.len() <= 3 {
        return digits.to_owned();
    }
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    let rem = digits.len() % 3;
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (i == rem || (i > rem && (i - rem).is_multiple_of(3))) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn format_decimal_str(
    raw: &str,
    min_frac: usize,
    max_frac: usize,
    rounding: &str,
    grouping: &str,
    percent: bool,
) -> Result<String, String> {
    let neg = raw.starts_with('-');
    let unsigned = raw.strip_prefix('-').unwrap_or(raw);
    let (whole_s, frac_s) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let mut digits = String::with_capacity(whole_s.len() + frac_s.len());
    digits.push_str(whole_s);
    digits.push_str(frac_s);
    let mut n: i128 = digits.parse().map_err(|_| "invalid_input".to_owned())?;
    let mut scale = frac_s.len();
    if percent {
        if scale >= 2 {
            scale -= 2;
        } else {
            n *= 10_i128.pow((2 - scale) as u32);
            scale = 0;
        }
    }
    if scale > max_frac {
        let diff = (scale - max_frac) as u32;
        let power = 10_i128.pow(diff);
        let r = n % power;
        let mut q = n / power;
        if rounding == "exact" && r != 0 {
            return Err("invalid_input".to_owned());
        }
        if (rounding == "half_up" && r * 2 >= power)
            || (rounding == "half_even" && (r * 2 > power || (r * 2 == power && q % 2 == 1)))
        {
            q += 1;
        }
        n = q;
        scale = max_frac;
    }
    let mut text = n.to_string();
    while text.len() <= scale {
        text.insert(0, '0');
    }
    let (whole, mut frac) = if scale > 0 {
        let split = text.len() - scale;
        (text[..split].to_owned(), text[split..].to_owned())
    } else {
        (text, String::new())
    };
    while frac.len() > min_frac && frac.ends_with('0') {
        frac.pop();
    }
    while frac.len() < min_frac {
        frac.push('0');
    }
    let mut out = String::new();
    if neg && n != 0 {
        out.push('-');
    }
    out.push_str(&group_digits(&whole, grouping));
    if !frac.is_empty() {
        out.push('.');
        out.push_str(&frac);
    }
    if percent {
        out.push('%');
    }
    Ok(out)
}

fn format_currency(vals: &[Value], limit: u8, max_bytes: usize) -> Result<Value, String> {
    // Conversion failure is fatal to the turn, including during view rendering.
    const INVALID: &str = "VALUE_REJECTED";
    let [Value::Text(raw), Value::Text(code), opts] = vals else {
        return Err(INVALID.into());
    };
    if !matches!(opts,Value::Record(fields) if fields.len()==2) {
        return Err(INVALID.into());
    }
    let default = wodget_dom_vocab::currency::minor_units(code).ok_or(INVALID)?;
    let rounding = opts
        .get_field("rounding")
        .and_then(Value::as_str)
        .and_then(RoundingMode::parse)
        .ok_or(INVALID)?;
    let fraction = opts.get_field("fraction").ok_or(INVALID)?;
    if !matches!(fraction,Value::Record(fields) if fields.len()==2) {
        return Err(INVALID.into());
    }
    let digits = match (
        fraction.get_field("tag").and_then(Value::as_str),
        fraction.get_field("value"),
    ) {
        (Some("currency_default"), Some(Value::Null)) => default.ok_or(INVALID)?,
        (Some("digits"), Some(Value::Num(n)))
            if n.fract() == 0.0 && (0.0..=f64::from(limit)).contains(n) =>
        {
            *n as u8
        }
        _ => return Err(INVALID.into()),
    };
    // Presentation can append digits beyond the source scalar's precision.
    let scaled =
        crate::value::dec_rescale(raw, rounding, u16::MAX, digits.into()).ok_or(INVALID)?;
    let (sign, magnitude) = scaled
        .strip_prefix('-')
        .map_or(("", scaled.as_str()), |s| ("-", s));
    let (whole, frac) = magnitude.split_at(magnitude.find('.').unwrap_or(magnitude.len()));
    let prefix = if code == "USD" {
        "$".to_owned()
    } else {
        format!("{code} ")
    };
    let result = format!("{sign}{prefix}{}{frac}", group_digits(whole, "grouped"));
    if result.len() > max_bytes {
        return Err(INVALID.into());
    }
    Ok(Value::Text(result))
}

#[test]
fn split_uses_the_nominal_schema_without_transitions() {
    let program = Program {
        scalars: vec![(
            "Zone".into(),
            ScalarSpec::Zone {
                names: vec!["Europe/London".into()],
            },
        )],
        ..Default::default()
    };
    let split = |op, s: &str, separator: &str| {
        collection_call(
            op,
            &[Value::Text(s.into()), Value::Text(separator.into())],
            program.value_profile,
            &program,
        )
    };
    assert!(split("$bounds:split_zone:3", "Europe/London", ",").is_ok());
    assert!(split("$bounds:split_zone:3", "Europe/London", "/").is_err());
    assert!(split("$bounds:split_zone:3", "Asia/Tokyo", ",").is_err());
    assert!(split("$bounds:split_currency:3", "ZZZ", ",").is_err());
}

#[test]
fn currency_requires_well_formed_options_and_rounds_exact_digits() {
    let display = |amount: &str, code: &str, fraction, rounding: &str| {
        format_currency(
            &[
                Value::Text(amount.into()),
                Value::Text(code.into()),
                Value::record(vec![
                    ("fraction".into(), fraction),
                    ("rounding".into(), Value::Text(rounding.into())),
                ]),
            ],
            4,
            MAX_TEXT_BYTES,
        )
    };
    let default = Value::variant("currency_default", Value::Null);
    let digits = |n| Value::variant("digits", Value::Num(n));
    for bad in [
        Value::Null,
        Value::variant("unknown", Value::Null),
        Value::record(vec![
            ("tag".into(), Value::Text("digits".into())),
            ("value".into(), Value::Num(2.0)),
            ("extra".into(), Value::Null),
        ]),
        Value::variant("currency_default", Value::Num(2.0)),
        Value::variant("digits", Value::Null),
        digits(-1.0),
        digits(1.5),
        digits(f64::NAN),
        digits(5.0),
    ] {
        assert!(display("1", "USD", bad, "down").is_err());
    }
    assert!(display("1", "XXX", default.clone(), "down").is_err());
    assert!(display("1", "ZZZ", digits(2.0), "down").is_err());
    assert!(display("1", "USD", default.clone(), "other").is_err());
    assert!(display("1.001", "USD", default.clone(), "exact").is_err());
    for (amount, rounding, expected) in [
        ("-999.995", "half_even", "-$1,000.00"),
        ("-0.005", "half_even", "$0.00"),
        ("-0.005", "half_up", "-$0.01"),
        ("1.999", "down", "$1.99"),
        (
            "99999999999999999999999999999999999999",
            "exact",
            "$99,999,999,999,999,999,999,999,999,999,999,999,999.00",
        ),
    ] {
        assert_eq!(
            display(amount, "USD", default.clone(), rounding)
                .unwrap()
                .as_str(),
            Some(expected)
        );
    }
}

fn eval_format_builtin(
    name: &str,
    vals: &[Value],
    zone_tables: &[ZoneTable],
) -> Result<Value, String> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    match name {
        "plural" => {
            let n = vals
                .first()
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<i128>().ok())
                .unwrap_or(0);
            let singular = vals.get(1).and_then(Value::as_str).unwrap_or("");
            let plural = vals.get(2).and_then(Value::as_str).unwrap_or("");
            Ok(Value::Text(
                if n == 1 { singular } else { plural }.to_owned(),
            ))
        }
        "format_integer" => {
            let raw = vals.first().and_then(Value::as_str).unwrap_or("0");
            let grouping = vals.get(1).and_then(Value::as_str).unwrap_or("plain");
            let n = raw
                .parse::<i128>()
                .map_err(|_| "invalid_input".to_owned())?;
            let sign = if n < 0 { "-" } else { "" };
            let mag = n.unsigned_abs().to_string();
            Ok(Value::Text(format!(
                "{sign}{}",
                group_digits(&mag, grouping)
            )))
        }
        "format_number" => {
            let f = vals
                .first()
                .and_then(Value::as_num)
                .filter(|n| n.is_finite())
                .ok_or_else(|| "invalid_input".to_owned())?;
            let opts = vals.get(1).unwrap_or(&Value::Null);
            let min_f_num = opts
                .get_field("min_fraction")
                .and_then(Value::as_num)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let max_f_num = opts
                .get_field("max_fraction")
                .and_then(Value::as_num)
                .ok_or_else(|| "invalid_input".to_owned())?;
            if !min_f_num.is_finite()
                || !max_f_num.is_finite()
                || min_f_num.fract() != 0.0
                || max_f_num.fract() != 0.0
                || min_f_num < 0.0
                || min_f_num > max_f_num
                || max_f_num > 20.0
            {
                return Err("invalid_input".to_owned());
            }
            let min_f = min_f_num as usize;
            let max_f = max_f_num as usize;
            let rounding = opts
                .get_field("rounding")
                .and_then(Value::as_str)
                .and_then(RoundingMode::parse)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let grouping = opts
                .get_field("grouping")
                .and_then(Value::as_str)
                .filter(|g| matches!(*g, "plain" | "grouped"))
                .ok_or_else(|| "invalid_input".to_owned())?;
            let (neg, mag) = round_f64_to_decimal_digits(f, max_f, rounding)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let trimmed = mag.trim_start_matches('0');
            let (whole, mut frac) = if trimmed.is_empty() {
                ("0".to_owned(), "0".repeat(max_f))
            } else if max_f == 0 {
                (trimmed.to_owned(), String::new())
            } else if trimmed.len() <= max_f {
                (
                    "0".to_owned(),
                    format!("{}{trimmed}", "0".repeat(max_f - trimmed.len())),
                )
            } else {
                let split = trimmed.len() - max_f;
                (trimmed[..split].to_owned(), trimmed[split..].to_owned())
            };
            while frac.len() > min_f && frac.ends_with('0') {
                frac.pop();
            }
            while frac.len() < min_f {
                frac.push('0');
            }
            let mut out = String::new();
            if neg {
                out.push('-');
            }
            out.push_str(&group_digits(&whole, grouping));
            if !frac.is_empty() {
                out.push('.');
                out.push_str(&frac);
            }
            if out.len() > MAX_TEXT_BYTES {
                return Err("too_large".to_owned());
            }
            Ok(Value::Text(out))
        }
        "format_decimal" | "format_percent" => {
            let raw = vals.first().and_then(Value::as_str).unwrap_or("0");
            let opts = vals.get(1).unwrap_or(&Value::Null);
            let min_f = opts
                .get_field("min_fraction")
                .and_then(Value::as_num)
                .unwrap_or(0.0) as usize;
            let max_f = opts
                .get_field("max_fraction")
                .and_then(Value::as_num)
                .unwrap_or(2.0) as usize;
            let rounding = opts
                .get_field("rounding")
                .and_then(Value::as_str)
                .unwrap_or("half_even");
            let grouping = opts
                .get_field("grouping")
                .and_then(Value::as_str)
                .unwrap_or("plain");
            let s = format_decimal_str(
                raw,
                min_f,
                max_f,
                rounding,
                grouping,
                name == "format_percent",
            )?;
            Ok(Value::Text(s))
        }
        // Legacy WIR did not carry a custom fraction bound.
        "format_currency" => format_currency(vals, 20, MAX_TEXT_BYTES),
        "format_bytes" => {
            let n = vals
                .first()
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<u128>().ok())
                .unwrap_or(0);
            let units = vals.get(1).and_then(Value::as_str).unwrap_or("binary");
            let (step, names): (u128, [&str; 5]) = if units == "decimal" {
                (1000, ["B", "kB", "MB", "GB", "TB"])
            } else {
                (1024, ["B", "KiB", "MiB", "GiB", "TiB"])
            };
            if n < step {
                return Ok(Value::Text(format!("{n} B")));
            }
            let mut power = step;
            let mut unit = 1usize;
            while unit < 4 && n >= power * step {
                power *= step;
                unit += 1;
            }
            let round = |p: u128| {
                let q = (n * 10) / p;
                let r = (n * 10) % p;
                q + u128::from(r * 2 > p || (r * 2 == p && q % 2 == 1))
            };
            let mut tenths = round(power);
            if unit < 4 && tenths >= step * 10 {
                power *= step;
                unit += 1;
                tenths = round(power);
            }
            Ok(Value::Text(format!(
                "{}.{} {}",
                tenths / 10,
                tenths % 10,
                names[unit]
            )))
        }
        "format_date" => {
            let raw = vals.first().and_then(Value::as_str).unwrap_or("");
            let style = vals.get(1).and_then(Value::as_str).unwrap_or("iso");
            if !raw.is_ascii() || raw.len() < 10 {
                return Ok(Value::Text(raw.to_owned()));
            }
            let year = &raw[..4];
            let month: usize = raw[5..7].parse().unwrap_or(1).clamp(1, 12);
            let day: usize = raw[8..10].parse().unwrap_or(1);
            let out = match style {
                "iso" => raw[..10].to_owned(),
                "short" => format!("{month}/{day}/{year}"),
                "medium" => format!("{} {day}, {year}", &MONTHS[month - 1][..3]),
                _ => format!("{} {day}, {year}", MONTHS[month - 1]),
            };
            Ok(Value::Text(out))
        }
        "format_time" => {
            let raw = vals
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let zone = vals
                .get(1)
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let style = vals.get(2).and_then(Value::as_str).unwrap_or("short");
            let dt = format_local_dt(raw, zone, zone_tables)?;
            Ok(Value::Text(format_time_from_dt(&dt, style)?))
        }
        "format_instant" => {
            let raw = vals
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let zone = vals
                .get(1)
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let dstyle = vals.get(2).and_then(Value::as_str).unwrap_or("medium");
            let tstyle = vals.get(3).and_then(Value::as_str).unwrap_or("short");
            let dt = format_local_dt(raw, zone, zone_tables)?;
            let d = format_date_from_ymd(dt.year, dt.month as usize, dt.day as usize, dstyle)?;
            let t = format_time_from_dt(&dt, tstyle)?;
            Ok(Value::Text(format!("{d}, {t}")))
        }
        "format_relative_day" => {
            const WEEKDAYS: [&str; 7] = [
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
                "Sunday",
            ];
            let raw = vals
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let now = vals
                .get(1)
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let zone = vals
                .get(2)
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let value_dt = format_local_dt(raw, zone, zone_tables)?;
            let now_dt = format_local_dt(now, zone, zone_tables)?;
            let out = match value_dt.ordinal - now_dt.ordinal {
                0 => "today".to_owned(),
                -1 => "yesterday".to_owned(),
                1 => "tomorrow".to_owned(),
                -6..=-2 | 2..=6 => WEEKDAYS[value_dt.ordinal.rem_euclid(7) as usize].to_owned(),
                _ => format_date_from_ymd(
                    value_dt.year,
                    value_dt.month as usize,
                    value_dt.day as usize,
                    "medium",
                )?,
            };
            Ok(Value::Text(out))
        }
        "format_elapsed" => {
            let raw = vals
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let now = vals
                .get(1)
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_input".to_owned())?;
            let style = vals
                .get(2)
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_input".to_owned())?;
            if !matches!(style, "long" | "short") {
                return Err("invalid_input".to_owned());
            }
            let a = format_stamp_nanos(raw, zone_tables)?;
            let b = format_stamp_nanos(now, zone_tables)?;
            let delta = a - b;
            let seconds = delta.unsigned_abs() / 1_000_000_000;
            if seconds < 45 {
                return Ok(Value::Text("just now".to_owned()));
            }
            let (unit, divisor) = if seconds < 2700 {
                (0usize, 60u128)
            } else if seconds < 79200 {
                (1, 3600)
            } else if seconds < 2_246_400 {
                (2, 86400)
            } else if seconds < 27_648_000 {
                (3, 2_592_000)
            } else {
                (4, 31_536_000)
            };
            let n = (seconds + divisor / 2) / divisor;
            let unit_name = if style == "long" {
                let stem = ["minute", "hour", "day", "month", "year"][unit];
                if n == 1 {
                    stem.to_owned()
                } else {
                    format!("{stem}s")
                }
            } else if unit == 2 {
                if n == 1 {
                    "day".to_owned()
                } else {
                    "days".to_owned()
                }
            } else {
                ["min", "hr", "day", "mo", "yr"][unit].to_owned()
            };
            let out = if delta < 0 {
                format!("{n} {unit_name} ago")
            } else {
                format!("in {n} {unit_name}")
            };
            Ok(Value::Text(out))
        }
        _ => Ok(Value::Text(
            vals.first()
                .map_or_else(String::new, Value::to_display_string),
        )),
    }
}

/// Pinned UIX-13 formatting validity window `[1900-01-01T00:00:00Z, 2101-01-01T00:00:00Z)`,
/// matching `src/values/formatting/pinned.rs`.
const FORMAT_START_UTC: i64 = -2_208_988_800;
const FORMAT_END_UTC: i64 = 4_133_980_800;

fn format_window(zone_tables: &[ZoneTable]) -> (i64, i64) {
    zone_tables
        .first()
        .map_or((FORMAT_START_UTC, FORMAT_END_UTC), |t| {
            (t.start_utc, t.end_utc)
        })
}

fn format_stamp_nanos(raw: &str, zone_tables: &[ZoneTable]) -> Result<i128, String> {
    let norm = normalize_instant(raw).ok_or_else(|| "invalid_input".to_owned())?;
    let (utc_sec, _) = parse_instant_parts(&norm).ok_or_else(|| "invalid_input".to_owned())?;
    let (start, end) = format_window(zone_tables);
    if utc_sec < start || utc_sec >= end {
        return Err("invalid_input".to_owned());
    }
    let tail = norm[19..]
        .strip_suffix('Z')
        .ok_or_else(|| "invalid_input".to_owned())?;
    let nanos: i128 = if tail.is_empty() {
        0
    } else {
        let frac = tail
            .strip_prefix('.')
            .ok_or_else(|| "invalid_input".to_owned())?;
        let mut padded = [b'0'; 9];
        for (i, b) in frac.bytes().take(9).enumerate() {
            padded[i] = b;
        }
        std::str::from_utf8(&padded)
            .ok()
            .and_then(|s| s.parse::<i128>().ok())
            .ok_or_else(|| "invalid_input".to_owned())?
    };
    Ok(i128::from(utc_sec) * 1_000_000_000 + nanos)
}

fn format_local_dt(
    raw: &str,
    zone: &str,
    zone_tables: &[ZoneTable],
) -> Result<CivilDateTime, String> {
    let (utc_sec, _) = parse_instant_parts(raw).ok_or_else(|| "invalid_input".to_owned())?;
    let (start, end) = format_window(zone_tables);
    if utc_sec < start || utc_sec >= end {
        return Err("invalid_input".to_owned());
    }
    let off =
        zone_offset_at_utc(zone, utc_sec, zone_tables).ok_or_else(|| "invalid_input".to_owned())?;
    utc_sec
        .checked_add(i64::from(off))
        .and_then(civil_from_unix_seconds)
        .ok_or_else(|| "invalid_input".to_owned())
}

fn format_date_from_ymd(
    year: i64,
    month: usize,
    day: usize,
    style: &str,
) -> Result<String, String> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    if !(1..=12).contains(&month) {
        return Err("invalid_input".to_owned());
    }
    match style {
        "iso" => Ok(format!("{year:04}-{month:02}-{day:02}")),
        "short" => Ok(format!("{month}/{day}/{year:04}")),
        "medium" => Ok(format!("{} {day}, {year:04}", &MONTHS[month - 1][..3])),
        "long" => Ok(format!("{} {day}, {year:04}", MONTHS[month - 1])),
        _ => Err("invalid_input".to_owned()),
    }
}

fn format_time_from_dt(dt: &CivilDateTime, style: &str) -> Result<String, String> {
    let hour = dt.hour as usize;
    let min = dt.minute as usize;
    let sec = dt.second as usize;
    match style {
        "h24" => Ok(format!("{hour:02}:{min:02}")),
        "seconds" => Ok(format!(
            "{}:{min:02}:{sec:02} {}",
            if hour.is_multiple_of(12) {
                12
            } else {
                hour % 12
            },
            if hour < 12 { "AM" } else { "PM" }
        )),
        "short" => Ok(format!(
            "{}:{min:02} {}",
            if hour.is_multiple_of(12) {
                12
            } else {
                hour % 12
            },
            if hour < 12 { "AM" } else { "PM" }
        )),
        _ => Err("invalid_input".to_owned()),
    }
}
