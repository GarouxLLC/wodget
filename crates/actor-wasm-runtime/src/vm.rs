//! Deterministic, bounded Wodget Actor VM executing inside WASM linear memory.
//!
//! Handles actor state, component scope state, shared data compartments, cached
//! derived values, shared pure `$fn` functions, resumable `Await` continuations,
//! action concurrency policies, resource queries/families/cursors/invalidations,
//! and emits structured `EffectIntent`s to the host.

use crate::{
    ir_bin::{
        Action, BinaryOp, CONC_DROP, CONC_LATEST, CONC_QUEUE, CursorOptions, EffectIntent,
        EventPayload, Expr, MatchArm, MatchPattern, OP_QUERY, Program, Resource, Stmt, UnaryOp,
    },
    value::{MAX_LIST_ITEMS, Value, parse_json},
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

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
            "ready" => Value::variant("Ready", self.data.clone()),
            _ => Value::variant("Pending", Value::Null),
        }
    }

    pub fn entry_value(&self, key: &str) -> Value {
        let initial_loading = self.pending && self.data.is_null();
        let refreshing = self.pending && !self.data.is_null() && !self.appending;
        Value::Record(vec![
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
    pub members: BTreeMap<String, ResourceCell>,
    pub invalidation: u32,
    pub force: bool,
    pub force_keys: BTreeSet<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ActionRuntime {
    pub active_count: u32,
    pub error: Option<String>,
    pub queue: VecDeque<Vec<Value>>,
}

#[derive(Clone, Debug)]
pub struct ActorRuntime {
    pub state: Vec<Value>,
    pub state_indices: BTreeMap<String, usize>,
    pub scope_state: BTreeMap<String, BTreeMap<String, Value>>,
    pub resources: BTreeMap<String, ResourceRuntime>,
    pub actions: BTreeMap<String, ActionRuntime>,
    pub dirty: bool,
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
        input: Value,
    },
    ActionAwait {
        actor_idx: usize,
        execution: ActionExecution,
        settled: bool,
        bind_name: Option<String>,
        operation: String,
    },
}

#[derive(Default)]
pub struct EvalBudget {
    pub fn_steps: usize,
    pub fold_steps: usize,
}

pub struct Vm {
    pub program: Program,
    pub actors: Vec<ActorRuntime>,
    pub data_stores: BTreeMap<String, BTreeMap<String, Value>>,
    pub pending_effects: BTreeMap<u32, PendingEffect>,
    pub out_effects: Vec<EffectIntent>,
    pub next_effect_id: u32,
    pub actions_total: u32,
    pub state_commits_total: u32,
    pub effects_emitted_total: u32,
}

impl Vm {
    pub fn new(program: Program) -> Self {
        let mut data_stores = BTreeMap::new();
        for ds in &program.data_stores {
            let mut fields = BTreeMap::new();
            for (k, v) in &ds.fields {
                fields.insert(k.clone(), v.clone());
            }
            data_stores.insert(ds.name.clone(), fields);
        }

        let mut actors = Vec::with_capacity(program.actors.len());
        for actor in &program.actors {
            let mut state = Vec::with_capacity(actor.state.len());
            let mut state_indices = BTreeMap::new();
            for (idx, (name, initial)) in actor.state.iter().enumerate() {
                state_indices.insert(name.clone(), idx);
                state.push(initial.clone());
            }
            let mut resources = BTreeMap::new();
            for res in &actor.resources {
                resources.insert(res.name.clone(), ResourceRuntime::default());
            }
            let mut actions = BTreeMap::new();
            for act in &actor.actions {
                actions.insert(act.name.clone(), ActionRuntime::default());
            }
            actors.push(ActorRuntime {
                state,
                state_indices,
                scope_state: BTreeMap::new(),
                resources,
                actions,
                dirty: true,
            });
        }

        Self {
            program,
            actors,
            data_stores,
            pending_effects: BTreeMap::new(),
            out_effects: Vec::new(),
            next_effect_id: 1,
            actions_total: 0,
            state_commits_total: 0,
            effects_emitted_total: 0,
        }
    }

    pub fn take_effects(&mut self) -> Vec<EffectIntent> {
        std::mem::take(&mut self.out_effects)
    }

    fn alloc_effect_id(&mut self) -> u32 {
        let id = self.next_effect_id;
        self.next_effect_id = self.next_effect_id.wrapping_add(1).max(1);
        id
    }

    fn push_effect(&mut self, intent: EffectIntent) {
        self.effects_emitted_total = self.effects_emitted_total.saturating_add(1);
        self.out_effects.push(intent);
    }

    pub fn ensure_scope_initialized(&mut self, actor_idx: usize, use_id: u32, scope_path: &str) {
        let Some(actor_def) = self.program.actors.get(actor_idx) else {
            return;
        };
        let Some((_, defaults)) = actor_def.scope_fields.iter().find(|(id, _)| *id == use_id)
        else {
            return;
        };
        let entry = self.actors[actor_idx]
            .scope_state
            .entry(scope_path.to_owned())
            .or_default();
        for (name, val) in defaults {
            entry.entry(name.clone()).or_insert_with(|| val.clone());
        }
    }

    pub fn prune_dead_scopes(&mut self, actor_idx: usize, live_paths: &BTreeSet<String>) {
        if let Some(actor_rt) = self.actors.get_mut(actor_idx) {
            actor_rt
                .scope_state
                .retain(|path, _| live_paths.contains(path));
        }
    }

    pub fn eval_expr_fresh(
        &self,
        actor_idx: usize,
        expr: &Expr,
        locals: &[(String, Value)],
        interaction: Option<&Value>,
        scope_tag: &str,
    ) -> Result<Value, String> {
        let derived_len = self
            .program
            .actors
            .get(actor_idx)
            .map_or(0, |a| a.derived.len());
        let mut derived_cache = vec![None; derived_len];
        let mut derived_visiting = vec![false; derived_len];
        let mut budget = EvalBudget::default();
        self.eval_expr(
            actor_idx,
            expr,
            locals,
            interaction,
            scope_tag,
            &mut derived_cache,
            &mut derived_visiting,
            &mut budget,
            0,
        )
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
                    let key = format!("$scope{use_id}");
                    let scope_path = lookup_local(locals, &key)
                        .and_then(Value::as_str)
                        .unwrap_or(scope_tag);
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
                Ok(lookup_local(locals, name).cloned().unwrap_or(Value::Null))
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
                    Ok(Value::List(entries))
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
            Expr::SrcData { store, field } => Ok(self
                .data_stores
                .get(store)
                .and_then(|s| s.get(field))
                .cloned()
                .unwrap_or(Value::Null)),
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
                    let l = self.eval_expr(
                        actor_idx,
                        lhs,
                        locals,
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
                    let r = self.eval_expr(
                        actor_idx,
                        rhs,
                        locals,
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
                    let l = self.eval_expr(
                        actor_idx,
                        lhs,
                        locals,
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
                    let r = self.eval_expr(
                        actor_idx,
                        rhs,
                        locals,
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
                    let l = self.eval_expr(
                        actor_idx,
                        lhs,
                        locals,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    let r = self.eval_expr(
                        actor_idx,
                        rhs,
                        locals,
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
                let v = self.eval_expr(
                    actor_idx,
                    val,
                    locals,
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
                let c = self.eval_expr(
                    actor_idx,
                    cond,
                    locals,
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
                self.eval_expr(
                    actor_idx,
                    branch,
                    locals,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )
            }
            Expr::Length(inner) => {
                let v = self.eval_expr(
                    actor_idx,
                    inner,
                    locals,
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
                    let v = self.eval_expr(
                        actor_idx,
                        expr,
                        locals,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    out.push((k.clone(), v));
                }
                Ok(Value::Record(out))
            }
            Expr::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for expr in items {
                    let v = self.eval_expr(
                        actor_idx,
                        expr,
                        locals,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    out.push(v);
                }
                Ok(Value::List(out))
            }
            Expr::Field { base, name } => {
                let b = self.eval_expr(
                    actor_idx,
                    base,
                    locals,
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
                locals,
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
                    let val = self.eval_expr(
                        actor_idx,
                        arg_expr,
                        locals,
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
                let mut child_locals = locals.to_vec();
                for (name, val_expr) in bindings {
                    let val = self.eval_expr(
                        actor_idx,
                        val_expr,
                        &child_locals,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    child_locals.push((name.clone(), val));
                }
                self.eval_expr(
                    actor_idx,
                    body,
                    &child_locals,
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
                let val = self.eval_expr(
                    actor_idx,
                    value,
                    locals,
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
                    let mut child_locals = locals.to_vec();
                    child_locals.push((bind.clone(), payload));
                    self.eval_expr(
                        actor_idx,
                        &arm.body,
                        &child_locals,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )
                } else {
                    self.eval_expr(
                        actor_idx,
                        &arm.body,
                        locals,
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
                let list_val = self.eval_expr(
                    actor_idx,
                    items,
                    locals,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                let list = list_val
                    .as_list()
                    .ok_or_else(|| "transform expects list".to_owned())?;
                if list.len() > MAX_LIST_ITEMS {
                    return Err("list limit exceeded".to_owned());
                }
                let mut child_locals = locals.to_vec();
                match name.as_str() {
                    "map" => {
                        let mut out = Vec::with_capacity(list.len());
                        for item in list {
                            child_locals.push((binding.clone(), item.clone()));
                            let v = self.eval_expr(
                                actor_idx,
                                body,
                                &child_locals,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            child_locals.pop();
                            out.push(v);
                        }
                        Ok(Value::List(out))
                    }
                    "filter" => {
                        let mut out = Vec::new();
                        for item in list {
                            child_locals.push((binding.clone(), item.clone()));
                            let keep = self.eval_expr(
                                actor_idx,
                                body,
                                &child_locals,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            child_locals.pop();
                            if keep.as_bool().unwrap_or(false) {
                                out.push(item.clone());
                            }
                        }
                        Ok(Value::List(out))
                    }
                    "find" => {
                        for item in list {
                            child_locals.push((binding.clone(), item.clone()));
                            let hit = self.eval_expr(
                                actor_idx,
                                body,
                                &child_locals,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            child_locals.pop();
                            if hit.as_bool().unwrap_or(false) {
                                return Ok(item.clone());
                            }
                        }
                        Ok(Value::Null)
                    }
                    "any" => {
                        for item in list {
                            child_locals.push((binding.clone(), item.clone()));
                            let hit = self.eval_expr(
                                actor_idx,
                                body,
                                &child_locals,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            child_locals.pop();
                            if hit.as_bool().unwrap_or(false) {
                                return Ok(Value::Bool(true));
                            }
                        }
                        Ok(Value::Bool(false))
                    }
                    "all" => {
                        for item in list {
                            child_locals.push((binding.clone(), item.clone()));
                            let ok = self.eval_expr(
                                actor_idx,
                                body,
                                &child_locals,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            child_locals.pop();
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
                            child_locals.push((binding.clone(), item.clone()));
                            let k = self.eval_expr(
                                actor_idx,
                                body,
                                &child_locals,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            child_locals.pop();
                            keyed.push((k, idx, item.clone()));
                        }
                        keyed.sort_by(|a, b| {
                            let ord = a.0.cmp_order(&b.0);
                            let ord = if desc { ord.reverse() } else { ord };
                            ord.then_with(|| a.1.cmp(&b.1))
                        });
                        Ok(Value::List(keyed.into_iter().map(|(_, _, v)| v).collect()))
                    }
                    "distinct_by" => {
                        let mut seen = BTreeSet::new();
                        let mut out = Vec::new();
                        for item in list {
                            child_locals.push((binding.clone(), item.clone()));
                            let k = self.eval_expr(
                                actor_idx,
                                body,
                                &child_locals,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            child_locals.pop();
                            let key_str = k.to_canonical_json();
                            if seen.insert(key_str) {
                                out.push(item.clone());
                            }
                        }
                        Ok(Value::List(out))
                    }
                    "take_while" | "drop_while" => {
                        let mut split_idx = 0usize;
                        for item in list {
                            child_locals.push((binding.clone(), item.clone()));
                            let ok = self.eval_expr(
                                actor_idx,
                                body,
                                &child_locals,
                                interaction,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                depth + 1,
                            )?;
                            child_locals.pop();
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
                        Ok(Value::List(slice.to_vec()))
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
                let list_val = self.eval_expr(
                    actor_idx,
                    items,
                    locals,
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
                    let ov = self.eval_expr(
                        actor_idx,
                        other_expr,
                        locals,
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
                        return Err("pair_transform length mismatch".to_owned());
                    }
                    Some(ol)
                } else {
                    None
                };
                if list.len() > MAX_LIST_ITEMS {
                    return Err("list limit exceeded".to_owned());
                }
                let mut child_locals = locals.to_vec();
                let mut out = Vec::with_capacity(list.len());
                for (idx, item) in list.iter().enumerate() {
                    let second_val = match &other_list {
                        Some(ol) => ol[idx].clone(),
                        None => Value::Num(idx as f64),
                    };
                    child_locals.push((first.clone(), item.clone()));
                    child_locals.push((second.clone(), second_val));
                    let v = self.eval_expr(
                        actor_idx,
                        body,
                        &child_locals,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    child_locals.pop();
                    child_locals.pop();
                    out.push(v);
                }
                Ok(Value::List(out))
            }
            Expr::Fold {
                items,
                initial,
                accumulator,
                binding,
                body,
            } => {
                let list_val = self.eval_expr(
                    actor_idx,
                    items,
                    locals,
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
                if list.len() > MAX_LIST_ITEMS {
                    return Err("fold list limit exceeded".to_owned());
                }
                let mut acc = self.eval_expr(
                    actor_idx,
                    initial,
                    locals,
                    interaction,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    depth + 1,
                )?;
                let mut child_locals = locals.to_vec();
                for item in list {
                    budget.fold_steps += 1;
                    if budget.fold_steps > MAX_FOLD_STEPS {
                        return Err("fold step limit exceeded".to_owned());
                    }
                    child_locals.push((accumulator.clone(), acc));
                    child_locals.push((binding.clone(), item.clone()));
                    acc = self.eval_expr(
                        actor_idx,
                        body,
                        &child_locals,
                        interaction,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        depth + 1,
                    )?;
                    child_locals.pop();
                    child_locals.pop();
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
                        .eval_expr(
                            actor_idx,
                            o,
                            locals,
                            interaction,
                            scope_tag,
                            derived_cache,
                            derived_visiting,
                            budget,
                            depth + 1,
                        )?
                        .to_display_string(),
                    None => scope_tag.to_owned(),
                };
                let key_part = match key {
                    Some(k) => format!(
                        "-{}",
                        self.eval_expr(
                            actor_idx,
                            k,
                            locals,
                            interaction,
                            scope_tag,
                            derived_cache,
                            derived_visiting,
                            budget,
                            depth + 1,
                        )?
                        .to_display_string()
                    ),
                    None => String::new(),
                };
                let clean_owner: String = owner_part
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect();
                Ok(Value::Text(format!(
                    "wref-{actor_idx}-{clean_owner}-{declaration}{key_part}"
                )))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_builtin(
        &self,
        actor_idx: usize,
        name: &str,
        args: &[Expr],
        locals: &[(String, Value)],
        interaction: Option<&Value>,
        scope_tag: &str,
        derived_cache: &mut [Option<Value>],
        derived_visiting: &mut [bool],
        budget: &mut EvalBudget,
        depth: usize,
    ) -> Result<Value, String> {
        // Short-circuit `value_or(opt, fallback)`.
        if name == "value_or" {
            let opt = self.eval_expr(
                actor_idx,
                args.first().ok_or("value_or missing arg0")?,
                locals,
                interaction,
                scope_tag,
                derived_cache,
                derived_visiting,
                budget,
                depth,
            )?;
            return if opt.is_null() {
                self.eval_expr(
                    actor_idx,
                    args.get(1).ok_or("value_or missing arg1")?,
                    locals,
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
            vals.push(self.eval_expr(
                actor_idx,
                arg,
                locals,
                interaction,
                scope_tag,
                derived_cache,
                derived_visiting,
                budget,
                depth,
            )?);
        }

        if let Some(scalar_name) = name.strip_prefix("$parse:") {
            let raw = vals.first().and_then(Value::as_str).unwrap_or("");
            if let Some((_, spec)) = self.program.scalars.iter().find(|(k, _)| k == scalar_name) {
                return Ok(spec.normalize(raw).map_or(Value::Null, Value::Text));
            }
            return Ok(Value::Text(raw.to_owned()));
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
                    .normalize(&joined)
                    .map(Value::Text)
                    .ok_or_else(|| "joined scalar rejected".to_owned());
            }
            return Ok(Value::Text(joined));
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
            "substring" => {
                let s = vals.first().and_then(Value::as_str).unwrap_or("");
                let start = vals.get(1).and_then(Value::as_num).unwrap_or(0.0).max(0.0) as usize;
                let end = vals.get(2).and_then(Value::as_num).unwrap_or(0.0).max(0.0) as usize;
                let out: String = if end >= start {
                    s.chars().skip(start).take(end - start).collect()
                } else {
                    String::new()
                };
                Ok(Value::Text(out))
            }
            "split" => {
                let s = vals.first().and_then(Value::as_str).unwrap_or("");
                let sep = vals.get(1).and_then(Value::as_str).unwrap_or("");
                let parts: Vec<Value> = if sep.is_empty() {
                    s.chars()
                        .take(MAX_LIST_ITEMS)
                        .map(|c| Value::Text(c.to_string()))
                        .collect()
                } else {
                    s.split(sep)
                        .take(MAX_LIST_ITEMS)
                        .map(|p| Value::Text(p.to_owned()))
                        .collect()
                };
                Ok(Value::List(parts))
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
                Ok(Value::List(items))
            }
            "flatten" => {
                let outer = vals.first().and_then(Value::as_list).unwrap_or(&[]);
                let mut out = Vec::new();
                for row in outer {
                    if let Value::List(inner) = row {
                        if out.len() + inner.len() > MAX_LIST_ITEMS {
                            return Err("flatten exceeds list limit".to_owned());
                        }
                        out.extend(inner.iter().cloned());
                    }
                }
                Ok(Value::List(out))
            }
            "append" => {
                let mut items = vals
                    .first()
                    .and_then(Value::as_list)
                    .unwrap_or(&[])
                    .to_vec();
                if items.len() >= MAX_LIST_ITEMS {
                    return Err("append exceeds list limit".to_owned());
                }
                if let Some(elem) = vals.get(1) {
                    items.push(elem.clone());
                }
                Ok(Value::List(items))
            }
            "take" => {
                let items = vals.first().and_then(Value::as_list).unwrap_or(&[]);
                let n = vals.get(1).and_then(Value::as_num).unwrap_or(0.0).max(0.0) as usize;
                Ok(Value::List(items.iter().take(n).cloned().collect()))
            }
            "drop" => {
                let items = vals.first().and_then(Value::as_list).unwrap_or(&[]);
                let n = vals.get(1).and_then(Value::as_num).unwrap_or(0.0).max(0.0) as usize;
                Ok(Value::List(items.iter().skip(n).cloned().collect()))
            }
            "item_at" => {
                let items = vals.first().and_then(Value::as_list).unwrap_or(&[]);
                let idx = vals.get(1).and_then(Value::as_num).unwrap_or(-1.0);
                if idx < 0.0 || idx.fract() != 0.0 {
                    return Ok(Value::Null);
                }
                Ok(items.get(idx as usize).cloned().unwrap_or(Value::Null))
            }
            "chunk" => {
                let items = vals.first().and_then(Value::as_list).unwrap_or(&[]);
                let size = vals.get(1).and_then(Value::as_num).unwrap_or(1.0).max(1.0) as usize;
                let chunks = items
                    .chunks(size)
                    .map(|c| Value::List(c.to_vec()))
                    .collect();
                Ok(Value::List(chunks))
            }
            "changes" => {
                let before = vals.first().ok_or("changes missing before")?;
                let edited = vals.get(1).ok_or("changes missing edited")?;
                let mut diff = Vec::new();
                if let Value::Record(edited_fields) = edited {
                    for (k, v) in edited_fields {
                        let prev = before.get_field(k);
                        if prev.is_none_or(|p| !p.structural_eq(v)) {
                            diff.push((k.clone(), v.clone()));
                        }
                    }
                }
                Ok(Value::Record(diff))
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
            "field_issue" => {
                let field = vals.get(1).cloned().unwrap_or(Value::Null);
                let code = vals.get(2).cloned().unwrap_or(Value::Text(String::new()));
                let message = vals.get(3).cloned().unwrap_or(Value::Text(String::new()));
                Ok(Value::Record(vec![
                    ("field".to_owned(), field),
                    ("code".to_owned(), code),
                    ("message".to_owned(), message),
                ]))
            }
            "form_issue" => {
                let code = vals.get(1).cloned().unwrap_or(Value::Text(String::new()));
                let message = vals.get(2).cloned().unwrap_or(Value::Text(String::new()));
                Ok(Value::Record(vec![
                    ("field".to_owned(), Value::Null),
                    ("code".to_owned(), code),
                    ("message".to_owned(), message),
                ]))
            }
            "form_capture" => {
                let form = vals.first().cloned().unwrap_or(Value::Null);
                Ok(Value::Record(vec![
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
                ]))
            }
            "form_submit" => {
                let mut form = vals.first().cloned().unwrap_or(Value::Null);
                form.set_field("submitted", Value::Bool(true));
                Ok(form)
            }
            "form_reset" => {
                let mut form = vals.first().cloned().unwrap_or(Value::Null);
                let next = vals.get(1).cloned().unwrap_or(Value::Null);
                let next_gen = form
                    .get_field("generation")
                    .and_then(Value::as_num)
                    .unwrap_or(0.0)
                    + 1.0;
                form.set_field("draft", next.clone());
                form.set_field("baseline", next);
                form.set_field("dirty", Value::Bool(false));
                form.set_field("submitted", Value::Bool(false));
                form.set_field("generation", Value::Num(next_gen));
                form.set_field("baseline_generation", Value::Num(next_gen));
                Ok(form)
            }
            "form_refresh" => {
                let mut form = vals.first().cloned().unwrap_or(Value::Null);
                let next = vals.get(1).cloned().unwrap_or(Value::Null);
                let dirty = form
                    .get_field("dirty")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let locked = vals.get(2).and_then(Value::as_bool).unwrap_or(false);
                if !dirty && !locked {
                    form.set_field("draft", next.clone());
                    form.set_field("baseline", next);
                }
                Ok(form)
            }
            "form_accept" => {
                let mut form = vals.first().cloned().unwrap_or(Value::Null);
                let next = vals.get(2).cloned().unwrap_or(Value::Null);
                form.set_field("draft", next.clone());
                form.set_field("baseline", next);
                form.set_field("dirty", Value::Bool(false));
                form.set_field("submitted", Value::Bool(false));
                Ok(form)
            }
            _ => Ok(Value::Null),
        }
    }

    /// Evaluates all enabled resources across actors and emits `Fetch`/`Cancel` intents.
    pub fn flush_all_resources(&mut self) {
        for actor_idx in 0..self.actors.len() {
            self.flush_actor_resources(actor_idx);
        }
    }

    pub fn flush_actor_resources(&mut self, actor_idx: usize) {
        for _ in 0..MAX_RESOURCE_FLUSH_PASSES {
            let order: Vec<String> = {
                let a = &self.program.actors[actor_idx];
                if a.resource_order.is_empty() {
                    a.resources.iter().map(|r| r.name.clone()).collect()
                } else {
                    a.resource_order.clone()
                }
            };
            let mut changed_any = false;
            for res_name in order {
                if self.reconcile_resource(actor_idx, &res_name) {
                    changed_any = true;
                }
            }
            if !changed_any {
                break;
            }
        }
    }

    fn reconcile_resource(&mut self, actor_idx: usize, res_name: &str) -> bool {
        let Some(res_def) = self.program.actors[actor_idx]
            .resources
            .iter()
            .find(|r| r.name == res_name)
            .cloned()
        else {
            return false;
        };

        let enabled = match &res_def.when {
            Some(expr) => self
                .eval_expr_fresh(actor_idx, expr, &[], None, "")
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            None => true,
        };

        let parents_ready = res_def.data_parents.iter().all(|p| {
            self.actors[actor_idx]
                .resources
                .get(p)
                .is_some_and(|pr| pr.root.status == "ready")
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
            self.retire_resource(actor_idx, res_name);
            if let Some(rt) = self.actors[actor_idx].resources.get_mut(res_name) {
                rt.root.key = Some(target_key.to_owned());
                rt.root.status = if enabled { "waiting" } else { "idle" }.to_owned();
                rt.root.data = Value::Null;
                rt.root.pending = false;
                rt.root.error = None;
                rt.root.failure_code = None;
                rt.root.revision = rt.root.revision.wrapping_add(1);
            }
            self.actors[actor_idx].dirty = true;
            return true;
        }

        let Ok(arg_val) = self.eval_expr_fresh(actor_idx, &res_def.argument, &[], None, "") else {
            return false;
        };
        let watch_val = match &res_def.watch {
            Some(w) => self
                .eval_expr_fresh(actor_idx, w, &[], None, "")
                .unwrap_or(Value::Null),
            None => Value::Null,
        };

        if let Some(family) = &res_def.family {
            let inputs = match arg_val {
                Value::List(items) => items,
                _ => return false,
            };
            let max_inst = family.max_instances as usize;
            let limited: Vec<Value> = inputs.into_iter().take(max_inst).collect();

            let mut new_order = Vec::with_capacity(limited.len());
            let mut key_to_input: BTreeMap<String, Value> = BTreeMap::new();
            for inp in limited {
                let k = inp
                    .get_field(&family.key)
                    .map_or_else(String::new, Value::to_display_string);
                if let std::collections::btree_map::Entry::Vacant(slot) = key_to_input.entry(k) {
                    new_order.push(slot.key().clone());
                    slot.insert(inp);
                }
            }

            // Retire removed family members.
            let removed_keys: Vec<String> = self.actors[actor_idx]
                .resources
                .get(res_name)
                .map(|rt| {
                    rt.members
                        .keys()
                        .filter(|k| !key_to_input.contains_key(*k))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            for rk in removed_keys {
                let active_eff = self.actors[actor_idx]
                    .resources
                    .get_mut(res_name)
                    .and_then(|rt| rt.members.remove(&rk))
                    .and_then(|c| c.active_effect);
                if let Some(eff_id) = active_eff {
                    self.cancel_effect_internal(eff_id);
                }
            }

            let (force_all, force_keys, invalidation) = {
                let rt = self.actors[actor_idx]
                    .resources
                    .get_mut(res_name)
                    .expect("resource runtime exists");
                rt.family_order = new_order.clone();
                rt.root.key = Some("family".to_owned());
                let fa = std::mem::take(&mut rt.force);
                let fk = std::mem::take(&mut rt.force_keys);
                (fa, fk, rt.invalidation)
            };

            let mut any_started = false;
            for k in &new_order {
                let inp = key_to_input[k].clone();
                let identity = format!(
                    "{}|{}|{:?}",
                    inp.to_canonical_json(),
                    watch_val.to_canonical_json(),
                    parent_revisions
                );
                let full_key = format!("{identity}|{invalidation}");
                let force = force_all || force_keys.contains(k);
                let need_start = {
                    let rt = self.actors[actor_idx]
                        .resources
                        .get_mut(res_name)
                        .expect("resource runtime exists");
                    let cell = rt.members.entry(k.clone()).or_default();
                    force || cell.key.as_deref() != Some(full_key.as_str())
                };
                if need_start {
                    self.start_cell_query(
                        actor_idx,
                        &res_def,
                        Some(k.clone()),
                        inp,
                        identity,
                        full_key,
                    );
                    any_started = true;
                }
            }
            self.recompute_family_summary(actor_idx, res_name, any_started);
            any_started
        } else {
            let identity = format!(
                "{}|{}|{:?}",
                arg_val.to_canonical_json(),
                watch_val.to_canonical_json(),
                parent_revisions
            );
            let (force, invalidation) = {
                let rt = self.actors[actor_idx]
                    .resources
                    .get_mut(res_name)
                    .expect("resource runtime exists");
                let f = std::mem::take(&mut rt.force);
                (f, rt.invalidation)
            };
            let full_key = format!("{identity}|{invalidation}");
            let unchanged = !force
                && self.actors[actor_idx]
                    .resources
                    .get(res_name)
                    .and_then(|rt| rt.root.key.as_deref())
                    == Some(full_key.as_str());
            if unchanged {
                return false;
            }
            self.start_cell_query(actor_idx, &res_def, None, arg_val, identity, full_key);
            true
        }
    }

    fn start_cell_query(
        &mut self,
        actor_idx: usize,
        res_def: &Resource,
        family_key: Option<String>,
        input: Value,
        identity: String,
        full_key: String,
    ) {
        let prev_effect = {
            let rt = self.actors[actor_idx]
                .resources
                .get_mut(&res_def.name)
                .expect("resource runtime exists");
            let cell = match &family_key {
                Some(k) => rt.members.entry(k.clone()).or_default(),
                None => &mut rt.root,
            };
            cell.active_effect.take()
        };
        if let Some(eff_id) = prev_effect {
            self.cancel_effect_internal(eff_id);
        }

        let effect_id = self.alloc_effect_id();
        let body_json = input.to_json_string();
        let generation = {
            let rt = self.actors[actor_idx]
                .resources
                .get_mut(&res_def.name)
                .expect("resource runtime exists");
            let cell = match &family_key {
                Some(k) => rt.members.entry(k.clone()).or_default(),
                None => &mut rt.root,
            };
            let identity_changed = cell.identity.as_deref() != Some(identity.as_str());
            cell.generation = cell.generation.wrapping_add(1);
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
            cell.revision = cell.revision.wrapping_add(1);
            cell.generation
        };

        self.pending_effects.insert(
            effect_id,
            PendingEffect::ResourceQuery {
                actor_idx,
                resource_name: res_def.name.clone(),
                family_key,
                generation,
                append: false,
                input,
            },
        );
        self.push_effect(EffectIntent::Fetch {
            effect_id,
            actor_idx: actor_idx as u32,
            op_kind: res_def.op_kind,
            operation: res_def.operation.clone(),
            body_json,
        });
        self.actors[actor_idx].dirty = true;
    }

    fn append_resource(&mut self, actor_idx: usize, res_name: &str, family_key: Option<String>) {
        let Some(res_def) = self.program.actors[actor_idx]
            .resources
            .iter()
            .find(|r| r.name == res_name)
            .cloned()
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

        let effect_id = self.alloc_effect_id();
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
            cell.generation = cell.generation.wrapping_add(1);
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
        }

        self.pending_effects.insert(
            effect_id,
            PendingEffect::ResourceQuery {
                actor_idx,
                resource_name: res_name.to_owned(),
                family_key,
                generation,
                append: true,
                input: next_req,
            },
        );
        self.push_effect(EffectIntent::Fetch {
            effect_id,
            actor_idx: actor_idx as u32,
            op_kind: res_def.op_kind,
            operation: res_def.operation,
            body_json,
        });
        self.actors[actor_idx].dirty = true;
    }

    fn retire_resource(&mut self, actor_idx: usize, res_name: &str) {
        let mut to_cancel = Vec::new();
        if let Some(rt) = self.actors[actor_idx].resources.get_mut(res_name) {
            rt.root.generation = rt.root.generation.wrapping_add(1);
            if let Some(id) = rt.root.active_effect.take() {
                to_cancel.push(id);
            }
            for cell in rt.members.values_mut() {
                cell.generation = cell.generation.wrapping_add(1);
                if let Some(id) = cell.active_effect.take() {
                    to_cancel.push(id);
                }
            }
            rt.members.clear();
            rt.family_order.clear();
        }
        for id in to_cancel {
            self.cancel_effect_internal(id);
        }
    }

    fn cancel_effect_internal(&mut self, effect_id: u32) {
        if self.pending_effects.remove(&effect_id).is_some() {
            self.push_effect(EffectIntent::Cancel { effect_id });
        }
    }

    fn recompute_family_summary(&mut self, actor_idx: usize, res_name: &str, member_changed: bool) {
        let mut changed = member_changed;
        if let Some(rt) = self.actors[actor_idx].resources.get_mut(res_name) {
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
            if rt.root.pending != pending
                || rt.root.error != error
                || rt.root.failure_code != failure_code
                || rt.root.status != status
                || rt.root.complete != complete
                || rt.root.capped != capped
            {
                changed = true;
            }
            rt.root.pending = pending;
            rt.root.error = error;
            rt.root.failure_code = failure_code;
            rt.root.status = status.to_owned();
            rt.root.complete = complete;
            rt.root.capped = capped;
            if changed {
                rt.root.revision = rt.root.revision.wrapping_add(1);
            }
        }
        if changed {
            self.actors[actor_idx].dirty = true;
        }
    }

    pub fn dispatch_action(&mut self, actor_idx: usize, action_name: &str, args: Vec<Value>) {
        self.dispatch_action_depth(actor_idx, action_name, args, 0);
    }

    fn dispatch_action_depth(
        &mut self,
        actor_idx: usize,
        action_name: &str,
        args: Vec<Value>,
        emit_depth: usize,
    ) {
        if emit_depth > MAX_EMIT_DEPTH {
            return;
        }
        let Some(action_def) = self
            .program
            .actors
            .get(actor_idx)
            .and_then(|a| a.actions.iter().find(|act| act.name == action_name))
            .cloned()
        else {
            return;
        };

        let concurrency = action_def.concurrency;
        let active_count = self.actors[actor_idx]
            .actions
            .get(action_name)
            .map_or(0, |rt| rt.active_count);

        if active_count > 0 {
            match concurrency {
                CONC_DROP => return,
                CONC_LATEST => {
                    self.cancel_action_executions(actor_idx, action_name);
                }
                CONC_QUEUE => {
                    if let Some(rt) = self.actors[actor_idx].actions.get_mut(action_name)
                        && rt.queue.len() < MAX_ACTION_QUEUE
                    {
                        rt.queue.push_back(args);
                    }
                    return;
                }
                _ => {} // CONC_PARALLEL
            }
        }

        self.start_action_now(actor_idx, &action_def, args, emit_depth);
    }

    fn start_action_now(
        &mut self,
        actor_idx: usize,
        action_def: &Action,
        args: Vec<Value>,
        emit_depth: usize,
    ) {
        self.actions_total = self.actions_total.saturating_add(1);
        if let Some(rt) = self.actors[actor_idx].actions.get_mut(&action_def.name) {
            rt.active_count = rt.active_count.saturating_add(1);
            rt.error = None;
        }
        self.actors[actor_idx].dirty = true;

        let mut locals = Vec::with_capacity(action_def.params.len());
        for (i, param) in action_def.params.iter().enumerate() {
            let val = args.get(i).cloned().unwrap_or(Value::Null);
            locals.push((param.clone(), val));
        }
        // Component scope actions pass scope path as param 0 when `action_def.scope.is_some()`.
        if let Some(use_id) = action_def.scope
            && let Some(first_arg) = args.first()
        {
            locals.push((format!("$scope{use_id}"), first_arg.clone()));
        }

        let exec = ActionExecution {
            actor_idx,
            action_name: action_def.name.clone(),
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
        let actor_idx = exec.actor_idx;
        let mut steps = 0usize;
        const MAX_STMT_STEPS: usize = 50_000;

        while let Some(top) = exec.frames.last_mut() {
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
                    if self.execute_stmt(&mut exec, stmt) {
                        // Suspended on Await!
                        return;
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
        let next_queued =
            if let Some(rt) = self.actors[actor_idx].actions.get_mut(&exec.action_name) {
                rt.active_count = rt.active_count.saturating_sub(1);
                if rt.active_count == 0 {
                    rt.queue.pop_front()
                } else {
                    None
                }
            } else {
                None
            };
        self.actors[actor_idx].dirty = true;

        // Deliver any emitted component outputs.
        for (target_action, target_args) in exec.emitted {
            self.dispatch_action_depth(actor_idx, &target_action, target_args, emit_depth + 1);
        }

        // Start next queued execution if any.
        if let Some(queued_args) = next_queued {
            self.dispatch_action_depth(actor_idx, &exec.action_name, queued_args, emit_depth + 1);
        }
    }

    /// Executes a single statement. Returns `true` if the execution suspended on `Stmt::Await`.
    fn execute_stmt(&mut self, exec: &mut ActionExecution, stmt: Stmt) -> bool {
        let actor_idx = exec.actor_idx;
        match stmt {
            Stmt::Set { scope, path, value } => {
                if let Ok(val) = self.eval_expr_fresh(actor_idx, &value, &exec.locals, None, "") {
                    self.assign_state_path(actor_idx, scope, &exec.locals, &path, val);
                }
                false
            }
            Stmt::Update {
                scope,
                path,
                binding,
                current,
                value,
            } => {
                if let Ok(curr_val) =
                    self.eval_expr_fresh(actor_idx, &current, &exec.locals, None, "")
                {
                    let saved = exec.locals.len();
                    exec.locals.push((binding, curr_val));
                    let next_val = self.eval_expr_fresh(actor_idx, &value, &exec.locals, None, "");
                    exec.locals.truncate(saved);
                    if let Ok(val) = next_val {
                        self.assign_state_path(actor_idx, scope, &exec.locals, &path, val);
                    }
                }
                false
            }
            Stmt::If { cond, yes, no } => {
                let take_yes = self
                    .eval_expr_fresh(actor_idx, &cond, &exec.locals, None, "")
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let branch = if take_yes { yes } else { no };
                if !branch.is_empty() {
                    let saved = exec.locals.len();
                    exec.frames.push(ExecFrame::Block {
                        stmts: branch,
                        pc: 0,
                        prev_locals_len: saved,
                    });
                }
                false
            }
            Stmt::Match {
                is_option,
                value,
                arms,
            } => {
                if let Ok(val) = self.eval_expr_fresh(actor_idx, &value, &exec.locals, None, "")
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
                false
            }
            Stmt::For {
                binding,
                items,
                limit,
                body,
            } => {
                if let Ok(Value::List(list)) =
                    self.eval_expr_fresh(actor_idx, &items, &exec.locals, None, "")
                {
                    let cap = (limit as usize).min(MAX_LIST_ITEMS);
                    let bounded: Vec<Value> = list.into_iter().take(cap).collect();
                    let saved = exec.locals.len();
                    exec.frames.push(ExecFrame::ForLoop {
                        binding,
                        items: bounded,
                        next_idx: 0,
                        body,
                        prev_locals_len: saved,
                    });
                }
                false
            }
            Stmt::Await {
                settled,
                effect,
                name,
                operation,
                argument,
            } => {
                let arg_val = self
                    .eval_expr_fresh(actor_idx, &argument, &exec.locals, None, "")
                    .unwrap_or(Value::Null);
                let effect_id = self.alloc_effect_id();
                let body_json = arg_val.to_json_string();
                let suspended = ActionExecution {
                    actor_idx: exec.actor_idx,
                    action_name: exec.action_name.clone(),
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
                        bind_name: name,
                        operation: operation.clone(),
                    },
                );
                self.push_effect(EffectIntent::Fetch {
                    effect_id,
                    actor_idx: actor_idx as u32,
                    op_kind: effect,
                    operation,
                    body_json,
                });
                true
            }
            Stmt::Refresh { name } => {
                if let Some(rt) = self.actors[actor_idx].resources.get_mut(&name) {
                    rt.force = true;
                    rt.root.key = None;
                }
                self.actors[actor_idx].dirty = true;
                false
            }
            Stmt::Cancel { name } => {
                self.retire_resource(actor_idx, &name);
                if let Some(rt) = self.actors[actor_idx].resources.get_mut(&name) {
                    rt.root.status = "cancelled".to_owned();
                    rt.root.pending = false;
                }
                self.actors[actor_idx].dirty = true;
                false
            }
            Stmt::CancelAction { name } => {
                self.cancel_action_executions(actor_idx, &name);
                false
            }
            Stmt::ResourceCommand { command, name, key } => {
                let key_val = key.as_ref().and_then(|k| {
                    self.eval_expr_fresh(actor_idx, k, &exec.locals, None, "")
                        .ok()
                        .map(|v| v.to_display_string())
                });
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
                        self.actors[actor_idx].dirty = true;
                    }
                    "append" => {
                        self.append_resource(actor_idx, &name, key_val);
                    }
                    _ => {}
                }
                false
            }
            Stmt::Invalidate {
                query,
                input,
                result,
                predicate,
                ..
            } => {
                let matching: Vec<(String, bool)> = self.program.actors[actor_idx]
                    .resources
                    .iter()
                    .filter(|r| r.query.as_deref() == Some(query.as_str()))
                    .map(|r| (r.name.clone(), r.family.is_some()))
                    .collect();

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
                            let hit = self
                                .eval_expr_fresh(actor_idx, &predicate, &pred_locals, None, "")
                                .ok()
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            if hit {
                                to_force.push(k);
                            }
                        }
                        if let Some(rt) = self.actors[actor_idx].resources.get_mut(&res_name) {
                            for k in to_force {
                                rt.force_keys.insert(k);
                            }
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
                            let hit = self
                                .eval_expr_fresh(actor_idx, &predicate, &pred_locals, None, "")
                                .ok()
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            if hit
                                && let Some(rt) =
                                    self.actors[actor_idx].resources.get_mut(&res_name)
                            {
                                rt.force = true;
                                rt.root.key = None;
                            }
                        }
                    }
                }
                self.actors[actor_idx].dirty = true;
                false
            }
            Stmt::Invoke {
                store,
                field,
                argument,
                ..
            } => {
                if let Ok(val) = self.eval_expr_fresh(actor_idx, &argument, &exec.locals, None, "")
                {
                    self.write_data_store(&store, &field, val);
                }
                false
            }
            Stmt::InvokeUpdate {
                store,
                field,
                binding,
                current,
                value,
                ..
            } => {
                if let Ok(curr_val) =
                    self.eval_expr_fresh(actor_idx, &current, &exec.locals, None, "")
                {
                    let saved = exec.locals.len();
                    exec.locals.push((binding, curr_val));
                    let next_val = self.eval_expr_fresh(actor_idx, &value, &exec.locals, None, "");
                    exec.locals.truncate(saved);
                    if let Ok(val) = next_val {
                        self.write_data_store(&store, &field, val);
                    }
                }
                false
            }
            Stmt::Emit {
                binding,
                target,
                argument,
                arguments,
            } => {
                if let Some(target_action) = target
                    && let Ok(out_val) =
                        self.eval_expr_fresh(actor_idx, &argument, &exec.locals, None, "")
                {
                    let saved = exec.locals.len();
                    exec.locals.push((binding, out_val));
                    let mut evaluated = Vec::with_capacity(arguments.len());
                    for arg_expr in &arguments {
                        let v = self
                            .eval_expr_fresh(actor_idx, arg_expr, &exec.locals, None, "")
                            .unwrap_or(Value::Null);
                        evaluated.push(v);
                    }
                    exec.locals.truncate(saved);
                    exec.emitted.push((target_action, evaluated));
                }
                false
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
        if let Some(use_id) = scope {
            let key = format!("$scope{use_id}");
            let Some(scope_path) = lookup_local(locals, &key).and_then(Value::as_str) else {
                return;
            };
            let entry = self.actors[actor_idx]
                .scope_state
                .entry(scope_path.to_owned())
                .or_default();
            if path.len() == 1 {
                entry.insert(root_field.clone(), val);
            } else if let Some(existing) = entry.get_mut(root_field) {
                set_nested_field(existing, &path[1..], val);
            }
        } else if let Some(&idx) = self.actors[actor_idx].state_indices.get(root_field) {
            if path.len() == 1 {
                self.actors[actor_idx].state[idx] = val;
            } else {
                set_nested_field(&mut self.actors[actor_idx].state[idx], &path[1..], val);
            }
        } else {
            return;
        }
        self.state_commits_total = self.state_commits_total.saturating_add(1);
        self.actors[actor_idx].dirty = true;
    }

    fn write_data_store(&mut self, store: &str, field: &str, val: Value) {
        self.data_stores
            .entry(store.to_owned())
            .or_default()
            .insert(field.to_owned(), val);
        self.state_commits_total = self.state_commits_total.saturating_add(1);
        for actor in &mut self.actors {
            actor.dirty = true;
        }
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
        self.actors[actor_idx].dirty = true;
    }

    pub fn deliver_response(&mut self, effect_id: u32, json_str: &str) -> Result<(), &'static str> {
        let parsed = parse_json(json_str)?;
        let Some(pending) = self.pending_effects.remove(&effect_id) else {
            return Ok(()); // Stale or already cancelled.
        };
        match pending {
            PendingEffect::ResourceQuery {
                actor_idx,
                resource_name,
                family_key,
                generation,
                append,
                ..
            } => {
                self.complete_resource_query(
                    actor_idx,
                    &resource_name,
                    family_key.as_deref(),
                    generation,
                    append,
                    parsed,
                );
            }
            PendingEffect::ActionAwait {
                actor_idx,
                mut execution,
                settled,
                bind_name,
                operation,
            } => {
                self.trigger_op_invalidations(&operation, &parsed);
                let delivered = if settled {
                    Value::variant("Returned", parsed)
                } else {
                    parsed
                };
                if let Some(name) = bind_name {
                    execution.locals.push((name, delivered));
                }
                self.actors[actor_idx].dirty = true;
                self.resume_execution(execution, 0);
            }
        }
        self.flush_all_resources();
        Ok(())
    }

    pub fn deliver_error(&mut self, effect_id: u32, code: &str, message: &str) {
        let Some(pending) = self.pending_effects.remove(&effect_id) else {
            return;
        };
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
                        cell.revision = cell.revision.wrapping_add(1);
                        true
                    }
                };
                if matched {
                    if family_key.is_some() {
                        self.recompute_family_summary(actor_idx, &resource_name, true);
                    }
                    self.actors[actor_idx].dirty = true;
                }
            }
            PendingEffect::ActionAwait {
                actor_idx,
                mut execution,
                settled,
                bind_name,
                ..
            } => {
                if settled {
                    let delivered = if code.eq_ignore_ascii_case("cancelled") {
                        Value::variant("Cancelled", Value::Null)
                    } else if code.eq_ignore_ascii_case("unknown")
                        || code.eq_ignore_ascii_case("unknown_completion")
                    {
                        Value::variant(
                            "Unknown",
                            Value::Record(vec![(
                                "id".to_owned(),
                                Value::Text(format!("effect-{effect_id}")),
                            )]),
                        )
                    } else {
                        Value::variant("Failed", host_problem(Some(code)))
                    };
                    if let Some(name) = bind_name {
                        execution.locals.push((name, delivered));
                    }
                    self.resume_execution(execution, 0);
                } else {
                    if let Some(rt) = self.actors[actor_idx]
                        .actions
                        .get_mut(&execution.action_name)
                    {
                        rt.active_count = rt.active_count.saturating_sub(1);
                        rt.error = Some(if message.is_empty() {
                            code.to_owned()
                        } else {
                            message.to_owned()
                        });
                    }
                    self.actors[actor_idx].dirty = true;
                }
            }
        }
        self.flush_all_resources();
    }

    fn complete_resource_query(
        &mut self,
        actor_idx: usize,
        res_name: &str,
        family_key: Option<&str>,
        generation: u32,
        append: bool,
        page: Value,
    ) {
        let Some(res_def) = self.program.actors[actor_idx]
            .resources
            .iter()
            .find(|r| r.name == res_name)
            .cloned()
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
                Some(merge_cursor_page(cell, &page, cursor, append))
            } else {
                Some((page, 1, None, true, false))
            }
        };

        let Some((final_data, pages, next_cursor, complete, capped)) = merged_result else {
            return;
        };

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
            cell.complete = complete;
            cell.capped = capped;
            cell.pending = false;
            cell.appending = false;
            cell.status = "ready".to_owned();
            cell.error = None;
            cell.failure_code = None;
            cell.active_effect = None;
            cell.revision = cell.revision.wrapping_add(1);
        }

        if family_key.is_some() {
            self.recompute_family_summary(actor_idx, res_name, true);
        }
        self.actors[actor_idx].dirty = true;

        if let Some(ready_action) = &res_def.ready {
            self.dispatch_action(actor_idx, ready_action, vec![final_data]);
        }
    }

    fn trigger_op_invalidations(&mut self, operation: &str, response: &Value) {
        let Some(op_spec) = self
            .program
            .operations
            .iter()
            .find(|op| op.name == operation)
            .cloned()
        else {
            return;
        };
        let resp_tag = response.get_field("tag").and_then(Value::as_str);
        let mut invalidated_ops: BTreeSet<String> = BTreeSet::new();
        for (targets, when_tag) in &op_spec.invalidates {
            let matches = match when_tag {
                Some(expected) => resp_tag == Some(expected.as_str()),
                None => true,
            };
            if matches {
                for t in targets {
                    invalidated_ops.insert(t.clone());
                }
            }
        }
        if invalidated_ops.is_empty() {
            return;
        }
        for actor_idx in 0..self.actors.len() {
            let names: Vec<String> = self.program.actors[actor_idx]
                .resources
                .iter()
                .filter(|r| invalidated_ops.contains(&r.operation))
                .map(|r| r.name.clone())
                .collect();
            for name in names {
                if let Some(rt) = self.actors[actor_idx].resources.get_mut(&name) {
                    rt.invalidation = rt.invalidation.wrapping_add(1);
                    rt.force = true;
                }
                self.actors[actor_idx].dirty = true;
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
        let Some(inter) = self
            .program
            .actors
            .get(actor_idx)
            .and_then(|a| a.interactions.iter().find(|i| i.name == interaction_name))
            .cloned()
        else {
            return false;
        };
        let locals = vec![
            ("$dragSource".to_owned(), source_val.clone()),
            ("$dragTarget".to_owned(), target_val.clone()),
        ];
        let accepted = self
            .eval_expr_fresh(actor_idx, &inter.accept, &locals, None, "")
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !accepted {
            return false;
        }
        self.dispatch_action(actor_idx, &inter.action, vec![source_val, target_val]);
        self.flush_all_resources();
        true
    }

    pub fn dispose_all(&mut self) {
        let ids: Vec<u32> = self.pending_effects.keys().copied().collect();
        self.pending_effects.clear();
        for id in ids {
            self.push_effect(EffectIntent::Cancel { effect_id: id });
        }
    }
}

pub fn event_payload_to_value(payload: &EventPayload) -> Value {
    match payload {
        EventPayload::None { mods } => mods_record(*mods),
        EventPayload::Input {
            value,
            checked,
            number,
        } => Value::Record(vec![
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
        } => Value::Record(vec![
            ("alt".to_owned(), Value::Bool(mods & 1 != 0)),
            ("ctrl".to_owned(), Value::Bool(mods & 2 != 0)),
            ("shift".to_owned(), Value::Bool(mods & 4 != 0)),
            ("meta".to_owned(), Value::Bool(mods & 8 != 0)),
            ("key".to_owned(), Value::Text(key.clone())),
            ("code".to_owned(), Value::Text(code.clone())),
            ("repeat".to_owned(), Value::Bool(*repeat)),
            ("composing".to_owned(), Value::Bool(*composing)),
            ("value".to_owned(), Value::Text(value.clone())),
        ]),
        EventPayload::Pointer {
            mods,
            x,
            y,
            button,
            buttons,
            pointer_id,
        } => Value::Record(vec![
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
            Value::Record(vec![("open".to_owned(), Value::Bool(*open))])
        }
        EventPayload::Cancel { reason } => {
            Value::Record(vec![("reason".to_owned(), Value::Text(reason.clone()))])
        }
        EventPayload::Json { json } => parse_json(json).unwrap_or(Value::Null),
    }
}

fn mods_record(mods: u8) -> Value {
    Value::Record(vec![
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
    if let Value::Record(fields) = target
        && let Some((_, next)) = fields.iter_mut().find(|(k, _)| k == &path[0])
    {
        set_nested_field(next, &path[1..], val);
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

fn host_problem(code: Option<&str>) -> Value {
    let normalized = match code.unwrap_or("unavailable") {
        "CAP_DENIED" | "denied" => "denied",
        "FORBIDDEN" | "forbidden" => "forbidden",
        "NOT_FOUND" | "not_found" => "not_found",
        "SESSION_EXPIRED" | "session_expired" => "session_expired",
        "AUTH_REQUIRED" | "auth_required" => "auth_required",
        "CONFLICT" | "conflict" => "conflict",
        "PROTOCOL_ERROR" | "protocol" | "TYPE_DENIED" => "protocol",
        "RESOURCE_BUDGET" | "VALUE_REJECTED" | "budget" => "budget",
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
    Value::Record(vec![
        ("code".to_owned(), Value::Text(normalized.to_owned())),
        ("retry".to_owned(), Value::Text(retry.to_owned())),
    ])
}

fn merge_cursor_page(
    cell: &ResourceCell,
    page: &Value,
    cursor: &CursorOptions,
    append: bool,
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

    let max_items = (cursor.max_items as usize).min(MAX_LIST_ITEMS);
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
    out_page.set_field(&cursor.items, Value::List(merged.clone()));

    let pages = if append { cell.pages + 1 } else { 1 };
    let complete = !more || next.is_none();
    let capped = more && (pages >= cursor.max_pages || merged.len() >= max_items);
    (out_page, pages, next, complete, capped)
}

pub fn default_op_kind() -> u8 {
    OP_QUERY
}
