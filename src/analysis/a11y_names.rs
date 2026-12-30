//! Three-way static accessible-name analysis (`NonEmpty | Empty | Unresolved`),
//! scoped `aria-labelledby` target resolution with cycle detection (`P2-01`),
//! and DOM-`localId`-aligned static `id`/`for` scoping (`P2-02`).

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    ast::{self, Value},
    ir,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NameQuality {
    /// Statically established non-empty accessible name on every reachable path.
    NonEmpty,
    /// Statically established empty accessible name on at least one reachable path.
    Empty,
    /// Dynamic/runtime/depth-exhausted — cannot be statically proven empty or non-empty.
    Unresolved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NameResult {
    pub quality: NameQuality,
    pub text: String,
    pub dynamic: bool,
    pub reason: Option<String>,
}

impl NameResult {
    pub fn non_empty(text: impl Into<String>, dynamic: bool) -> Self {
        Self {
            quality: NameQuality::NonEmpty,
            text: text.into(),
            dynamic,
            reason: None,
        }
    }

    pub fn empty(dynamic: bool) -> Self {
        Self {
            quality: NameQuality::Empty,
            text: String::new(),
            dynamic,
            reason: None,
        }
    }

    pub fn unresolved(text: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            quality: NameQuality::Unresolved,
            text: text.into(),
            dynamic: true,
            reason: Some(reason.into()),
        }
    }

    /// Additive / fallback combination: succeeds if EITHER source is guaranteed
    /// non-empty; otherwise `Unresolved` if either is unknown; `Empty` only
    /// when both are known empty.
    pub fn combine_any(&self, other: &Self) -> Self {
        let joined_text = match (self.text.is_empty(), other.text.is_empty()) {
            (false, false) => format!("{} {}", self.text, other.text),
            (false, true) => self.text.clone(),
            (true, false) => other.text.clone(),
            (true, true) => String::new(),
        };
        let dynamic = self.dynamic || other.dynamic;
        match (self.quality, other.quality) {
            (NameQuality::NonEmpty, _) | (_, NameQuality::NonEmpty) => {
                let text = if joined_text.is_empty() {
                    "{dynamic}".into()
                } else {
                    joined_text
                };
                Self::non_empty(text, dynamic)
            }
            (NameQuality::Unresolved, _) => Self::unresolved(
                if joined_text.is_empty() {
                    "{dynamic}".into()
                } else {
                    joined_text
                },
                self.reason.clone().unwrap_or_else(|| {
                    "dynamic accessible name cannot be statically verified".into()
                }),
            ),
            (_, NameQuality::Unresolved) => Self::unresolved(
                if joined_text.is_empty() {
                    "{dynamic}".into()
                } else {
                    joined_text
                },
                other.reason.clone().unwrap_or_else(|| {
                    "dynamic accessible name cannot be statically verified".into()
                }),
            ),
            (NameQuality::Empty, NameQuality::Empty) => Self::empty(dynamic),
        }
    }

    /// Conditional-branch combination: requires a non-empty name on EVERY
    /// reachable branch; any known empty branch produces `Empty`; otherwise
    /// `Unresolved` if any branch is unknown.
    pub fn combine_all_branches(&self, other: &Self) -> Self {
        let sample = match (self.text.is_empty(), other.text.is_empty()) {
            (false, false) => format!("{} | {}", self.text, other.text),
            (false, true) => self.text.clone(),
            (true, false) => other.text.clone(),
            (true, true) => String::new(),
        };
        match (self.quality, other.quality) {
            (NameQuality::Empty, _) | (_, NameQuality::Empty) => Self::empty(true),
            (NameQuality::NonEmpty, NameQuality::NonEmpty) => Self::non_empty(
                if sample.is_empty() {
                    "{dynamic}".into()
                } else {
                    sample
                },
                true,
            ),
            (NameQuality::Unresolved, _) => Self::unresolved(
                if sample.is_empty() {
                    "{dynamic}".into()
                } else {
                    sample
                },
                self.reason.clone().unwrap_or_else(|| {
                    "branch accessible name cannot be statically verified".into()
                }),
            ),
            (_, NameQuality::Unresolved) => Self::unresolved(
                if sample.is_empty() {
                    "{dynamic}".into()
                } else {
                    sample
                },
                other.reason.clone().unwrap_or_else(|| {
                    "branch accessible name cannot be statically verified".into()
                }),
            ),
        }
    }
}

// ============================================================================
// State & Local Value Environments (IR + AST)
// ============================================================================

#[derive(Clone, Debug)]
enum StateKind {
    /// Initialized to an empty string or null, or explicitly written empty by an action.
    ReachablyEmpty,
    /// Constant non-mutated initial value (e.g. static state caption or static items list).
    Const(Value),
    /// Initialized non-empty, but mutated at runtime to an unknown value.
    UnknownRuntime(String),
}

#[derive(Clone, Debug)]
enum LocalVal {
    Const(Value),
    Values(Vec<Value>),
    /// Bound to a known expression evaluated in the parent environment.
    Result(NameResult),
    Unknown(String),
}

#[derive(Clone, Default)]
pub(crate) struct IrNameEnv {
    states: BTreeMap<(Option<usize>, String), StateKind>,
    locals: BTreeMap<String, LocalVal>,
}

impl IrNameEnv {
    pub fn from_actor(actor: &ir::Actor) -> Self {
        let mut writes: BTreeMap<(Option<usize>, String), (bool, bool)> = BTreeMap::new();
        for action in &actor.actions {
            collect_ir_state_writes(&action.body, &mut writes, 0);
        }
        collect_ir_view_bindings(&actor.view, &mut writes);
        for surf in &actor.surfaces {
            collect_ir_view_bindings(&surf.view, &mut writes);
        }

        let mut states = BTreeMap::new();
        for st in &actor.state {
            let key = (None, st.field.name.clone());
            states.insert(
                key.clone(),
                classify_state(&st.field.initial, writes.get(&key)),
            );
        }
        for (&scope_id, fields) in &actor.scope_fields {
            for st in fields {
                let key = (Some(scope_id), st.field.name.clone());
                states.insert(
                    key.clone(),
                    classify_state(&st.field.initial, writes.get(&key)),
                );
            }
        }
        Self {
            states,
            locals: BTreeMap::new(),
        }
    }

    pub fn with_scope_props(&self, props: &BTreeMap<String, ir::Expr>) -> Self {
        let mut next = self.clone();
        for (name, expr) in props {
            let val = if let Some(v) = eval_ir_const_value(expr, self, 0) {
                LocalVal::Const(v)
            } else {
                LocalVal::Result(ir_expr_name(expr, self, 0))
            };
            next.locals.insert(name.clone(), val);
        }
        next
    }

    pub fn with_each_binding(
        &self,
        binding: &str,
        items_expr: &ir::Expr,
        functions: &[ir::Function],
    ) -> Self {
        let mut next = self.clone();
        let mut visited_fns = BTreeSet::new();
        let bound = match eval_ir_list_domain(items_expr, self, functions, &mut visited_fns, 0) {
            Some(items) => LocalVal::Values(items),
            None => LocalVal::Unknown(format!("dynamic loop item `{binding}`")),
        };
        next.locals.insert(binding.to_owned(), bound);
        next
    }

    fn with_local(&self, name: &str, val: LocalVal) -> Self {
        let mut next = self.clone();
        next.locals.insert(name.to_owned(), val);
        next
    }
}

#[derive(Clone, Default)]
pub(crate) struct AstNameEnv {
    states: BTreeMap<String, StateKind>,
    locals: BTreeMap<String, LocalVal>,
}

impl AstNameEnv {
    pub fn from_actor(actor: &ast::Actor) -> Self {
        let mut writes: BTreeMap<String, (bool, bool)> = BTreeMap::new();
        for action in &actor.actions {
            collect_ast_state_writes(&action.body, &mut writes, 0);
        }
        collect_ast_view_bindings(&actor.view, &mut writes);
        for surf in &actor.surfaces {
            collect_ast_view_bindings(&surf.view, &mut writes);
        }
        let mut states = BTreeMap::new();
        for st in &actor.state {
            states.insert(
                st.field.name.clone(),
                classify_state(&st.field.initial, writes.get(&st.field.name)),
            );
        }
        Self {
            states,
            locals: BTreeMap::new(),
        }
    }

    pub fn from_component(component: &ast::Component) -> Self {
        let mut writes: BTreeMap<String, (bool, bool)> = BTreeMap::new();
        for action in &component.actions {
            collect_ast_state_writes(&action.body, &mut writes, 0);
        }
        collect_ast_view_bindings(&component.view, &mut writes);
        let mut states = BTreeMap::new();
        for st in &component.state {
            states.insert(
                st.field.name.clone(),
                classify_state(&st.field.initial, writes.get(&st.field.name)),
            );
        }
        let mut locals = BTreeMap::new();
        for prop in &component.props {
            locals.insert(
                prop.name.clone(),
                LocalVal::Unknown(format!(
                    "component prop `{}` (caller value unknown in AST)",
                    prop.name
                )),
            );
        }
        Self { states, locals }
    }

    pub fn with_each_binding(&self, binding: &str, items_expr: &ast::Expr) -> Self {
        let mut next = self.clone();
        let bound = match eval_ast_const_value(items_expr, self, 0) {
            Some(Value::List(items)) => LocalVal::Values(items),
            _ => LocalVal::Unknown(format!("dynamic loop item `{binding}`")),
        };
        next.locals.insert(binding.to_owned(), bound);
        next
    }
}

fn value_is_empty(v: &Value) -> bool {
    match v {
        Value::Text(s) => s.trim().is_empty(),
        Value::Null => true,
        _ => false,
    }
}

fn classify_state(initial: &Value, write_info: Option<&(bool, bool)>) -> StateKind {
    // `(wrote_any, wrote_empty_literal)`
    if value_is_empty(initial) {
        return StateKind::ReachablyEmpty;
    }
    match write_info {
        Some((_, true)) => StateKind::ReachablyEmpty,
        Some((true, false)) => StateKind::UnknownRuntime(match initial {
            Value::Text(s) => s.trim().to_owned(),
            _ => "{state}".into(),
        }),
        _ => StateKind::Const(initial.clone()),
    }
}

fn ir_expr_is_known_empty(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Literal(v) => value_is_empty(v),
        ir::ExprKind::If(_, y, n) => ir_expr_is_known_empty(y) || ir_expr_is_known_empty(n),
        ir::ExprKind::Match { arms, .. } => arms.iter().any(|a| ir_expr_is_known_empty(&a.body)),
        _ => false,
    }
}

fn ast_expr_is_known_empty(expr: &ast::Expr) -> bool {
    match &expr.kind {
        ast::ExprKind::Literal(v) => value_is_empty(v),
        ast::ExprKind::If(_, y, n) => ast_expr_is_known_empty(y) || ast_expr_is_known_empty(n),
        ast::ExprKind::Match { arms, .. } => arms.iter().any(|a| ast_expr_is_known_empty(&a.body)),
        _ => false,
    }
}

fn collect_ir_state_writes(
    stmts: &[ir::Statement],
    out: &mut BTreeMap<(Option<usize>, String), (bool, bool)>,
    depth: usize,
) {
    if depth > 24 {
        return;
    }
    for stmt in stmts {
        match stmt {
            ir::Statement::Set {
                scope, path, value, ..
            }
            | ir::Statement::Update {
                scope, path, value, ..
            } => {
                if let Some(root) = path.first() {
                    let entry = out
                        .entry((scope.map(|u| u.0), root.clone()))
                        .or_insert((false, false));
                    entry.0 = true;
                    if path.len() == 1 && ir_expr_is_known_empty(value) {
                        entry.1 = true;
                    }
                }
            }
            ir::Statement::If { yes, no, .. } => {
                collect_ir_state_writes(yes, out, depth + 1);
                collect_ir_state_writes(no, out, depth + 1);
            }
            ir::Statement::For { body, .. } => {
                collect_ir_state_writes(body, out, depth + 1);
            }
            ir::Statement::Match { arms, .. } => {
                for arm in arms {
                    collect_ir_state_writes(&arm.body, out, depth + 1);
                }
            }
            _ => {}
        }
    }
}

fn collect_ir_view_bindings(
    nodes: &[ir::Node],
    out: &mut BTreeMap<(Option<usize>, String), (bool, bool)>,
) {
    for node in nodes {
        match node {
            ir::Node::Element {
                binding, children, ..
            } => {
                if let Some(b) = binding
                    && let Some(root) = b.path.first()
                {
                    let entry = out.entry((None, root.clone())).or_insert((false, false));
                    entry.0 = true;
                }
                collect_ir_view_bindings(children, out);
            }
            ir::Node::If { yes, no, .. } => {
                collect_ir_view_bindings(yes, out);
                collect_ir_view_bindings(no, out);
            }
            ir::Node::Each { children, .. }
            | ir::Node::Fragment { children, .. }
            | ir::Node::Scope { children, .. } => {
                collect_ir_view_bindings(children, out);
            }
            ir::Node::Slot { fallback, .. } => {
                collect_ir_view_bindings(fallback, out);
            }
            ir::Node::Text { .. } | ir::Node::Host { .. } => {}
        }
    }
}

fn collect_ast_state_writes(
    stmts: &[ast::Statement],
    out: &mut BTreeMap<String, (bool, bool)>,
    depth: usize,
) {
    if depth > 24 {
        return;
    }
    for stmt in stmts {
        match stmt {
            ast::Statement::Set { path, value, .. }
            | ast::Statement::Update { path, value, .. } => {
                if let Some(root) = path.first() {
                    let entry = out.entry(root.clone()).or_insert((false, false));
                    entry.0 = true;
                    if path.len() == 1 && ast_expr_is_known_empty(value) {
                        entry.1 = true;
                    }
                }
            }
            ast::Statement::If { yes, no, .. } => {
                collect_ast_state_writes(yes, out, depth + 1);
                collect_ast_state_writes(no, out, depth + 1);
            }
            ast::Statement::For { body, .. } => {
                collect_ast_state_writes(body, out, depth + 1);
            }
            ast::Statement::Match { arms, .. } => {
                for arm in arms {
                    collect_ast_state_writes(&arm.body, out, depth + 1);
                }
            }
            _ => {}
        }
    }
}

fn collect_ast_view_bindings(nodes: &[ast::Node], out: &mut BTreeMap<String, (bool, bool)>) {
    for node in nodes {
        match node {
            ast::Node::Element {
                attributes,
                children,
                ..
            } => {
                for attr in attributes {
                    if let ast::Attribute::Bind { state, .. } = attr {
                        let root = state.split('.').next().unwrap_or(state).to_owned();
                        let entry = out.entry(root).or_insert((false, false));
                        entry.0 = true;
                    }
                }
                collect_ast_view_bindings(children, out);
            }
            ast::Node::If { yes, no, .. } => {
                collect_ast_view_bindings(yes, out);
                collect_ast_view_bindings(no, out);
            }
            ast::Node::Each { children, .. } | ast::Node::Outlet { children, .. } => {
                collect_ast_view_bindings(children, out);
            }
            ast::Node::Text { .. } => {}
        }
    }
}

fn eval_ir_const_value(expr: &ir::Expr, env: &IrNameEnv, depth: usize) -> Option<Value> {
    if depth > 16 {
        return None;
    }
    match &expr.kind {
        ir::ExprKind::Literal(v) => Some(v.clone()),
        ir::ExprKind::Source(ir::SourceRef::State { scope, name, .. }) => {
            match env.states.get(&(scope.map(|u| u.0), name.clone())) {
                Some(StateKind::Const(v)) => Some(v.clone()),
                _ => None,
            }
        }
        ir::ExprKind::Source(ir::SourceRef::Local { name }) => match env.locals.get(name) {
            Some(LocalVal::Const(v)) => Some(v.clone()),
            _ => None,
        },
        ir::ExprKind::Field(base, field) => {
            if let Some(Value::Object(map)) = eval_ir_const_value(base, env, depth + 1) {
                map.get(field).cloned()
            } else {
                None
            }
        }
        ir::ExprKind::Record(fields) => {
            let mut map = BTreeMap::new();
            for (k, v) in fields {
                let val = eval_ir_const_value(v, env, depth + 1).unwrap_or(Value::Null);
                map.insert(k.clone(), val);
            }
            Some(Value::Object(map))
        }
        ir::ExprKind::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(eval_ir_const_value(item, env, depth + 1)?);
            }
            Some(Value::List(out))
        }
        ir::ExprKind::Let { bindings, body } => {
            let mut next_env = env.clone();
            for (k, v) in bindings {
                if let Some(cv) = eval_ir_const_value(v, &next_env, depth + 1) {
                    next_env = next_env.with_local(k, LocalVal::Const(cv));
                }
            }
            eval_ir_const_value(body, &next_env, depth + 1)
        }
        _ => None,
    }
}

/// Sound finite-domain over-approximation for list expressions used by `#each`:
/// returns `Some(possible_elements)` ONLY when every element produced by `expr`
/// is statically drawn from a known finite set of concrete `Value`s (supporting
/// `filter`, `map`, `Record` projections, `If`, and bounded pure `UserCall`s).
fn eval_ir_list_domain(
    expr: &ir::Expr,
    env: &IrNameEnv,
    functions: &[ir::Function],
    visited_fns: &mut BTreeSet<String>,
    depth: usize,
) -> Option<Vec<Value>> {
    if depth > 12 {
        return None;
    }
    if let Some(Value::List(items)) = eval_ir_const_value(expr, env, 0) {
        return Some(items);
    }
    match &expr.kind {
        ir::ExprKind::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(eval_ir_const_value(item, env, 0)?);
            }
            Some(out)
        }
        ir::ExprKind::Let { bindings, body } => {
            let mut next_env = env.clone();
            for (k, v) in bindings {
                if let Some(list_vals) =
                    eval_ir_list_domain(v, &next_env, functions, visited_fns, depth + 1)
                {
                    next_env = next_env.with_local(k, LocalVal::Const(Value::List(list_vals)));
                } else if let Some(cv) = eval_ir_const_value(v, &next_env, 0) {
                    next_env = next_env.with_local(k, LocalVal::Const(cv));
                }
            }
            eval_ir_list_domain(body, &next_env, functions, visited_fns, depth + 1)
        }
        ir::ExprKind::Source(ir::SourceRef::Local { name }) => match env.locals.get(name) {
            Some(LocalVal::Const(Value::List(items))) => Some(items.clone()),
            _ => None,
        },
        ir::ExprKind::If(cond, yes, no) => match ir_const_bool(cond) {
            Some(true) => eval_ir_list_domain(yes, env, functions, visited_fns, depth + 1),
            Some(false) => eval_ir_list_domain(no, env, functions, visited_fns, depth + 1),
            None => {
                let mut y = eval_ir_list_domain(yes, env, functions, visited_fns, depth + 1)?;
                let n = eval_ir_list_domain(no, env, functions, visited_fns, depth + 1)?;
                if y.len() + n.len() <= 256 {
                    y.extend(n);
                    Some(y)
                } else {
                    None
                }
            }
        },
        ir::ExprKind::Transform {
            name,
            items,
            binding,
            body,
        } => {
            let base = eval_ir_list_domain(items, env, functions, visited_fns, depth + 1)?;
            match name.as_str() {
                "filter" => Some(base),
                "map" => {
                    let mut out = Vec::with_capacity(base.len());
                    for item in base {
                        let item_env = env.with_local(binding, LocalVal::Const(item));
                        let mapped = eval_ir_const_value(body, &item_env, 0)?;
                        out.push(mapped);
                    }
                    Some(out)
                }
                _ => None,
            }
        }
        ir::ExprKind::UserCall { name, arguments } => {
            if !visited_fns.insert(name.clone()) {
                return None;
            }
            let result = if let Some(func) = functions.iter().find(|f| f.name == *name) {
                let mut callee_env = IrNameEnv::default();
                for (param, arg) in func.parameters.iter().zip(arguments) {
                    if let Some(list_vals) =
                        eval_ir_list_domain(arg, env, functions, visited_fns, depth + 1)
                    {
                        callee_env
                            .locals
                            .insert(param.name.clone(), LocalVal::Const(Value::List(list_vals)));
                    } else if let Some(cv) = eval_ir_const_value(arg, env, 0) {
                        callee_env
                            .locals
                            .insert(param.name.clone(), LocalVal::Const(cv));
                    }
                }
                eval_ir_list_domain(&func.body, &callee_env, functions, visited_fns, depth + 1)
            } else {
                None
            };
            visited_fns.remove(name);
            result
        }
        _ => None,
    }
}

fn eval_ast_const_value(expr: &ast::Expr, env: &AstNameEnv, depth: usize) -> Option<Value> {
    if depth > 16 {
        return None;
    }
    match &expr.kind {
        ast::ExprKind::Literal(v) => Some(v.clone()),
        ast::ExprKind::Name(name) => {
            if let Some(LocalVal::Const(v)) = env.locals.get(name) {
                return Some(v.clone());
            }
            if let Some(StateKind::Const(v)) = env.states.get(name) {
                return Some(v.clone());
            }
            None
        }
        ast::ExprKind::Field(base, field) => {
            if let Some(Value::Object(map)) = eval_ast_const_value(base, env, depth + 1) {
                map.get(field).cloned()
            } else {
                None
            }
        }
        _ => None,
    }
}

fn value_name_result(v: &Value, dynamic: bool) -> NameResult {
    match v {
        Value::Text(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                NameResult::empty(dynamic)
            } else {
                NameResult::non_empty(trimmed, dynamic)
            }
        }
        Value::Number(n) => NameResult::non_empty(n.to_string(), dynamic),
        Value::Bool(b) => NameResult::non_empty(b.to_string(), dynamic),
        Value::Null => NameResult::empty(dynamic),
        Value::List(items) => {
            if items.is_empty() {
                NameResult::empty(dynamic)
            } else {
                NameResult::non_empty("{list}", dynamic)
            }
        }
        Value::Object(_) => NameResult::unresolved(
            "{object}",
            "object value cannot statically establish accessible name",
        ),
    }
}

fn ir_const_bool(expr: &ir::Expr) -> Option<bool> {
    match &expr.kind {
        ir::ExprKind::Literal(Value::Bool(b)) => Some(*b),
        _ => None,
    }
}

fn ast_const_bool(expr: &ast::Expr) -> Option<bool> {
    match &expr.kind {
        ast::ExprKind::Literal(Value::Bool(b)) => Some(*b),
        _ => None,
    }
}

// ============================================================================
// Three-way expression accessible-name evaluators (IR + AST)
// ============================================================================

pub(crate) fn ir_expr_name(expr: &ir::Expr, env: &IrNameEnv, depth: usize) -> NameResult {
    if depth > 32 {
        return NameResult::unresolved(
            "{dynamic}",
            "accessible name expression exceeded static analysis depth limit",
        );
    }
    match &expr.kind {
        ir::ExprKind::Literal(v) => value_name_result(v, false),
        ir::ExprKind::Binary(ast::BinaryOp::Add, lhs, rhs) => {
            let l = ir_expr_name(lhs, env, depth + 1);
            let r = ir_expr_name(rhs, env, depth + 1);
            l.combine_any(&r)
        }
        ir::ExprKind::Source(ir::SourceRef::State { scope, name, .. }) => {
            match env.states.get(&(scope.map(|u| u.0), name.clone())) {
                Some(StateKind::ReachablyEmpty) => NameResult::empty(true),
                Some(StateKind::Const(v)) => value_name_result(v, true),
                Some(StateKind::UnknownRuntime(sample)) => NameResult::unresolved(
                    if sample.is_empty() {
                        format!("{{{name}}}")
                    } else {
                        sample.clone()
                    },
                    format!("state `{name}` is mutated at runtime and may become empty"),
                ),
                None => NameResult::unresolved(
                    format!("{{{name}}}"),
                    format!("state `{name}` value cannot be statically verified"),
                ),
            }
        }
        ir::ExprKind::Source(ir::SourceRef::Local { name }) => match env.locals.get(name) {
            Some(LocalVal::Const(v)) => value_name_result(v, true),
            Some(LocalVal::Result(r)) => r.clone(),
            Some(LocalVal::Values(vals)) => {
                if vals.is_empty() {
                    NameResult::empty(true)
                } else {
                    let mut iter = vals.iter().map(|v| value_name_result(v, true));
                    let first = iter.next().unwrap();
                    iter.fold(first, |acc, item| acc.combine_all_branches(&item))
                }
            }
            Some(LocalVal::Unknown(reason)) => {
                NameResult::unresolved(format!("{{{name}}}"), reason.clone())
            }
            None => NameResult::unresolved(
                format!("{{{name}}}"),
                format!("local value `{name}` cannot be statically proven non-empty"),
            ),
        },
        ir::ExprKind::Source(ir::SourceRef::Data { store, field, .. }) => NameResult::unresolved(
            format!("{{{store}.{field}}}"),
            format!(
                "data field `{store}.{field}` is runtime data and cannot be statically proven non-empty"
            ),
        ),
        ir::ExprKind::Source(ir::SourceRef::Resource { name, member }) => NameResult::unresolved(
            format!("{{{name}.{member}}}"),
            format!(
                "resource `{name}.{member}` is runtime data and cannot be statically proven non-empty"
            ),
        ),
        ir::ExprKind::Field(base, field) => {
            // Support multi-level field chains like `row.node.label` over a finite
            // `#each` loop value domain!
            let mut chain: Vec<&str> = vec![field.as_str()];
            let mut cur = base.as_ref();
            while let ir::ExprKind::Field(inner, f) = &cur.kind {
                chain.push(f.as_str());
                cur = inner.as_ref();
            }
            if let ir::ExprKind::Source(ir::SourceRef::Local { name }) = &cur.kind
                && let Some(LocalVal::Values(vals)) = env.locals.get(name)
            {
                if vals.is_empty() {
                    return NameResult::empty(true);
                }
                chain.reverse();
                let mut acc: Option<NameResult> = None;
                for v in vals {
                    let mut current_val = Some(v);
                    for seg in &chain {
                        current_val = match current_val {
                            Some(Value::Object(map)) => map.get(*seg),
                            _ => None,
                        };
                    }
                    let item_res = match current_val {
                        Some(fv) => value_name_result(fv, true),
                        None => NameResult::unresolved(
                            format!("{{{name}.{}}}", chain.join(".")),
                            format!("field `{}` missing in static loop item", chain.join(".")),
                        ),
                    };
                    acc = Some(match acc {
                        Some(prev) => prev.combine_all_branches(&item_res),
                        None => item_res,
                    });
                }
                return acc.unwrap_or_else(|| NameResult::empty(true));
            }
            if let Some(v) = eval_ir_const_value(expr, env, 0) {
                return value_name_result(&v, true);
            }
            NameResult::unresolved(
                format!("{{.{field}}}"),
                format!("dynamic field `.{field}` cannot be statically proven non-empty"),
            )
        }
        ir::ExprKind::Let { bindings, body } => {
            let mut next_env = env.clone();
            for (k, v) in bindings {
                let bound = if let Some(cv) = eval_ir_const_value(v, &next_env, 0) {
                    LocalVal::Const(cv)
                } else {
                    LocalVal::Result(ir_expr_name(v, &next_env, depth + 1))
                };
                next_env = next_env.with_local(k, bound);
            }
            ir_expr_name(body, &next_env, depth + 1)
        }
        ir::ExprKind::If(cond, yes, no) => match ir_const_bool(cond) {
            Some(true) => ir_expr_name(yes, env, depth + 1),
            Some(false) => ir_expr_name(no, env, depth + 1),
            None => {
                let y = ir_expr_name(yes, env, depth + 1);
                let n = ir_expr_name(no, env, depth + 1);
                y.combine_all_branches(&n)
            }
        },
        ir::ExprKind::Match { arms, .. } => {
            if arms.is_empty() {
                return NameResult::empty(true);
            }
            let mut iter = arms.iter().map(|a| ir_expr_name(&a.body, env, depth + 1));
            let first = iter.next().unwrap();
            iter.fold(first, |acc, r| acc.combine_all_branches(&r))
        }
        ir::ExprKind::Call(name, args) => match name.as_str() {
            "text" if args.len() == 1 => match args[0].ty {
                ast::Type::Number | ast::Type::Bool => NameResult::non_empty("{formatted}", true),
                _ => ir_expr_name(&args[0], env, depth + 1),
            },
            "trim" | "lower_ascii" | "upper_ascii" if args.len() == 1 => {
                ir_expr_name(&args[0], env, depth + 1)
            }
            _ => NameResult::unresolved(
                format!("{{{name}(...)}}"),
                format!("runtime call `{name}(...)` cannot be statically proven non-empty"),
            ),
        },
        _ => NameResult::unresolved(
            "{dynamic}",
            "dynamic accessible-name expression cannot be statically proven non-empty",
        ),
    }
}

pub(crate) fn ast_expr_name(expr: &ast::Expr, env: &AstNameEnv, depth: usize) -> NameResult {
    if depth > 32 {
        return NameResult::unresolved(
            "{dynamic}",
            "accessible name expression exceeded static analysis depth limit",
        );
    }
    match &expr.kind {
        ast::ExprKind::Literal(v) => value_name_result(v, false),
        ast::ExprKind::Binary(ast::BinaryOp::Add, lhs, rhs) => {
            let l = ast_expr_name(lhs, env, depth + 1);
            let r = ast_expr_name(rhs, env, depth + 1);
            l.combine_any(&r)
        }
        ast::ExprKind::Name(name) => {
            if let Some(local) = env.locals.get(name) {
                return match local {
                    LocalVal::Const(v) => value_name_result(v, true),
                    LocalVal::Result(r) => r.clone(),
                    LocalVal::Values(vals) => {
                        if vals.is_empty() {
                            NameResult::empty(true)
                        } else {
                            let mut iter = vals.iter().map(|v| value_name_result(v, true));
                            let first = iter.next().unwrap();
                            iter.fold(first, |acc, item| acc.combine_all_branches(&item))
                        }
                    }
                    LocalVal::Unknown(reason) => {
                        NameResult::unresolved(format!("{{{name}}}"), reason.clone())
                    }
                };
            }
            match env.states.get(name) {
                Some(StateKind::ReachablyEmpty) => NameResult::empty(true),
                Some(StateKind::Const(v)) => value_name_result(v, true),
                Some(StateKind::UnknownRuntime(sample)) => NameResult::unresolved(
                    if sample.is_empty() {
                        format!("{{{name}}}")
                    } else {
                        sample.clone()
                    },
                    format!("state `{name}` is mutated at runtime and may become empty"),
                ),
                None => NameResult::unresolved(
                    format!("{{{name}}}"),
                    format!("identifier `{name}` cannot be statically proven non-empty"),
                ),
            }
        }
        ast::ExprKind::Field(base, field) => {
            if let ast::ExprKind::Name(name) = &base.kind
                && let Some(LocalVal::Values(vals)) = env.locals.get(name)
            {
                if vals.is_empty() {
                    return NameResult::empty(true);
                }
                let mut acc: Option<NameResult> = None;
                for v in vals {
                    let item_res = match v {
                        Value::Object(map) => match map.get(field) {
                            Some(fv) => value_name_result(fv, true),
                            None => NameResult::unresolved(
                                format!("{{{name}.{field}}}"),
                                format!("field `{field}` missing in static loop item"),
                            ),
                        },
                        _ => NameResult::unresolved(
                            format!("{{{name}.{field}}}"),
                            format!("loop item field `{field}` cannot be statically verified"),
                        ),
                    };
                    acc = Some(match acc {
                        Some(prev) => prev.combine_all_branches(&item_res),
                        None => item_res,
                    });
                }
                return acc.unwrap_or_else(|| NameResult::empty(true));
            }
            if let Some(v) = eval_ast_const_value(expr, env, 0) {
                return value_name_result(&v, true);
            }
            NameResult::unresolved(
                format!("{{.{field}}}"),
                format!("dynamic field `.{field}` cannot be statically proven non-empty"),
            )
        }
        ast::ExprKind::If(cond, yes, no) => match ast_const_bool(cond) {
            Some(true) => ast_expr_name(yes, env, depth + 1),
            Some(false) => ast_expr_name(no, env, depth + 1),
            None => {
                let y = ast_expr_name(yes, env, depth + 1);
                let n = ast_expr_name(no, env, depth + 1);
                y.combine_all_branches(&n)
            }
        },
        ast::ExprKind::Match { arms, .. } => {
            if arms.is_empty() {
                return NameResult::empty(true);
            }
            let mut iter = arms.iter().map(|a| ast_expr_name(&a.body, env, depth + 1));
            let first = iter.next().unwrap();
            iter.fold(first, |acc, r| acc.combine_all_branches(&r))
        }
        ast::ExprKind::Call(name, args) => match name.as_str() {
            "trim" | "lower_ascii" | "upper_ascii" if args.len() == 1 => {
                ast_expr_name(&args[0], env, depth + 1)
            }
            _ => NameResult::unresolved(
                format!("{{{name}(...)}}"),
                format!("runtime call `{name}(...)` cannot be statically proven non-empty"),
            ),
        },
        _ => NameResult::unresolved(
            "{dynamic}",
            "dynamic accessible-name expression cannot be statically proven non-empty",
        ),
    }
}

// ============================================================================
// Scoped `aria-labelledby` target index (aligned with `dom.rs` `localId`)
// ============================================================================

#[derive(Clone)]
pub(crate) struct IrTargetEntry<'a> {
    pub node: &'a ir::Node,
    pub env: IrNameEnv,
    pub scope_path: Vec<usize>,
    pub always_present: bool,
}

#[derive(Clone, Default)]
pub(crate) struct IrIdTargets<'a> {
    /// Static `id`s strictly within the current `localId` scope (`Scope`/`Fragment`/`Each` isolated).
    pub static_ids: BTreeMap<String, Vec<IrTargetEntry<'a>>>,
    /// Dynamic `ref` keys scoped by `scope_path` (with `reference_aliases` translated across `Scope`).
    pub dynamic_refs: BTreeMap<String, Vec<IrTargetEntry<'a>>>,
}

impl<'a> IrIdTargets<'a> {
    pub fn with_fresh_static(
        &self,
        local_static: BTreeMap<String, Vec<IrTargetEntry<'a>>>,
    ) -> Self {
        Self {
            static_ids: local_static,
            dynamic_refs: self.dynamic_refs.clone(),
        }
    }

    pub fn union_with(&self, other: &Self) -> Self {
        let mut out = self.clone();
        for (k, v) in &other.static_ids {
            out.static_ids
                .entry(k.clone())
                .or_default()
                .extend(v.clone());
        }
        for (k, v) in &other.dynamic_refs {
            out.dynamic_refs
                .entry(k.clone())
                .or_default()
                .extend(v.clone());
        }
        out
    }
}

pub(crate) fn collect_ir_id_targets<'a>(
    nodes: &'a [ir::Node],
    scope_path: &[usize],
    env: &IrNameEnv,
    functions: &[ir::Function],
    always_present: bool,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
) -> IrIdTargets<'a> {
    let mut out = IrIdTargets::default();
    collect_ir_id_targets_into(
        nodes,
        scope_path,
        env,
        functions,
        always_present,
        expr_ref_key_ir,
        &mut out,
    );
    out
}

fn collect_ir_id_targets_into<'a>(
    nodes: &'a [ir::Node],
    scope_path: &[usize],
    env: &IrNameEnv,
    functions: &[ir::Function],
    always_present: bool,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
    out: &mut IrIdTargets<'a>,
) {
    for node in nodes {
        match node {
            ir::Node::Element {
                attributes,
                dynamic,
                children,
                ..
            } => {
                if let Some(id) = attributes.get("id")
                    && !id.trim().is_empty()
                {
                    out.static_ids
                        .entry(id.trim().to_owned())
                        .or_default()
                        .push(IrTargetEntry {
                            node,
                            env: env.clone(),
                            scope_path: scope_path.to_vec(),
                            always_present,
                        });
                }
                if let Some(ref_expr) = dynamic.get("ref")
                    && let Some(key) = expr_ref_key_ir(ref_expr, scope_path)
                {
                    out.dynamic_refs
                        .entry(key)
                        .or_default()
                        .push(IrTargetEntry {
                            node,
                            env: env.clone(),
                            scope_path: scope_path.to_vec(),
                            always_present,
                        });
                }
                collect_ir_id_targets_into(
                    children,
                    scope_path,
                    env,
                    functions,
                    always_present,
                    expr_ref_key_ir,
                    out,
                );
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => collect_ir_id_targets_into(
                    yes,
                    scope_path,
                    env,
                    functions,
                    always_present,
                    expr_ref_key_ir,
                    out,
                ),
                Some(false) => collect_ir_id_targets_into(
                    no,
                    scope_path,
                    env,
                    functions,
                    always_present,
                    expr_ref_key_ir,
                    out,
                ),
                None => {
                    let y = collect_ir_id_targets(
                        yes,
                        scope_path,
                        env,
                        functions,
                        true,
                        expr_ref_key_ir,
                    );
                    let n = collect_ir_id_targets(
                        no,
                        scope_path,
                        env,
                        functions,
                        true,
                        expr_ref_key_ir,
                    );
                    let y_guar_static: BTreeSet<String> = y
                        .static_ids
                        .iter()
                        .filter(|(_, es)| es.iter().any(|e| e.always_present))
                        .map(|(k, _)| k.clone())
                        .collect();
                    let n_guar_static: BTreeSet<String> = n
                        .static_ids
                        .iter()
                        .filter(|(_, es)| es.iter().any(|e| e.always_present))
                        .map(|(k, _)| k.clone())
                        .collect();
                    let y_guar_dyn: BTreeSet<String> = y
                        .dynamic_refs
                        .iter()
                        .filter(|(_, es)| es.iter().any(|e| e.always_present))
                        .map(|(k, _)| k.clone())
                        .collect();
                    let n_guar_dyn: BTreeSet<String> = n
                        .dynamic_refs
                        .iter()
                        .filter(|(_, es)| es.iter().any(|e| e.always_present))
                        .map(|(k, _)| k.clone())
                        .collect();
                    for (id, mut entries) in y.static_ids {
                        let both = y_guar_static.contains(&id) && n_guar_static.contains(&id);
                        for e in &mut entries {
                            e.always_present = e.always_present && always_present && both;
                        }
                        out.static_ids.entry(id).or_default().extend(entries);
                    }
                    for (id, mut entries) in n.static_ids {
                        let both = y_guar_static.contains(&id) && n_guar_static.contains(&id);
                        for e in &mut entries {
                            e.always_present = e.always_present && always_present && both;
                        }
                        out.static_ids.entry(id).or_default().extend(entries);
                    }
                    for (rk, mut entries) in y.dynamic_refs {
                        let both = y_guar_dyn.contains(&rk) && n_guar_dyn.contains(&rk);
                        for e in &mut entries {
                            e.always_present = e.always_present && always_present && both;
                        }
                        out.dynamic_refs.entry(rk).or_default().extend(entries);
                    }
                    for (rk, mut entries) in n.dynamic_refs {
                        let both = y_guar_dyn.contains(&rk) && n_guar_dyn.contains(&rk);
                        for e in &mut entries {
                            e.always_present = e.always_present && always_present && both;
                        }
                        out.dynamic_refs.entry(rk).or_default().extend(entries);
                    }
                }
            },
            ir::Node::Scope {
                instance,
                props,
                reference_aliases,
                children,
                ..
            } => {
                // Static IDs NEVER leak out of `Node::Scope` (`dom.rs` allocates fresh `scopeId`).
                // Only explicitly exported `reference_aliases` cross the boundary!
                let mut child_scope = scope_path.to_vec();
                child_scope.push(instance.0);
                let child_env = env.with_scope_props(props);
                let child = collect_ir_id_targets(
                    children,
                    &child_scope,
                    &child_env,
                    functions,
                    always_present,
                    expr_ref_key_ir,
                );
                for alias in reference_aliases {
                    if let (Some(exp_k), Some(cons_k)) = (
                        expr_ref_key_ir(&alias.exported, &child_scope),
                        expr_ref_key_ir(&alias.consumer, scope_path),
                    ) && let Some(entries) = child.dynamic_refs.get(&exp_k)
                    {
                        out.dynamic_refs
                            .entry(cons_k)
                            .or_default()
                            .extend(entries.clone());
                    }
                }
            }
            ir::Node::Fragment { children, .. } => {
                // `Fragment` allocates fresh `scopeId` for static IDs in `dom.rs`,
                // while dynamic refs remain in the same `scope_path`.
                let frag = collect_ir_id_targets(
                    children,
                    scope_path,
                    env,
                    functions,
                    always_present,
                    expr_ref_key_ir,
                );
                for (rk, entries) in frag.dynamic_refs {
                    out.dynamic_refs.entry(rk).or_default().extend(entries);
                }
            }
            ir::Node::Each {
                items,
                name,
                children,
                ..
            } => {
                // `Each` allocates fresh `scopeId` per row (`patch.rs:29`), so static IDs
                // never leak outside the row; dynamic refs stay keyed to the row.
                let row_env = env.with_each_binding(name, items, functions);
                let row = collect_ir_id_targets(
                    children,
                    scope_path,
                    &row_env,
                    functions,
                    false,
                    expr_ref_key_ir,
                );
                for (rk, entries) in row.dynamic_refs {
                    out.dynamic_refs.entry(rk).or_default().extend(entries);
                }
            }
            ir::Node::Slot { .. } | ir::Node::Text { .. } | ir::Node::Host { .. } => {}
        }
    }
}

#[derive(Clone)]
pub(crate) struct AstTargetEntry<'a> {
    pub node: &'a ast::Node,
    pub env: AstNameEnv,
    pub always_present: bool,
}

#[derive(Clone, Default)]
pub(crate) struct AstIdTargets<'a> {
    pub static_ids: BTreeMap<String, Vec<AstTargetEntry<'a>>>,
    pub dynamic_refs: BTreeMap<String, Vec<AstTargetEntry<'a>>>,
}

impl<'a> AstIdTargets<'a> {
    pub fn with_fresh_static(
        &self,
        local_static: BTreeMap<String, Vec<AstTargetEntry<'a>>>,
    ) -> Self {
        Self {
            static_ids: local_static,
            dynamic_refs: self.dynamic_refs.clone(),
        }
    }

    pub fn union_with(&self, other: &Self) -> Self {
        let mut out = self.clone();
        for (k, v) in &other.static_ids {
            out.static_ids
                .entry(k.clone())
                .or_default()
                .extend(v.clone());
        }
        for (k, v) in &other.dynamic_refs {
            out.dynamic_refs
                .entry(k.clone())
                .or_default()
                .extend(v.clone());
        }
        out
    }
}

pub(crate) fn collect_ast_id_targets<'a>(
    nodes: &'a [ast::Node],
    env: &AstNameEnv,
    always_present: bool,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
) -> AstIdTargets<'a> {
    let mut out = AstIdTargets::default();
    collect_ast_id_targets_into(nodes, env, always_present, expr_ref_key_ast, &mut out);
    out
}

fn collect_ast_id_targets_into<'a>(
    nodes: &'a [ast::Node],
    env: &AstNameEnv,
    always_present: bool,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
    out: &mut AstIdTargets<'a>,
) {
    for node in nodes {
        match node {
            ast::Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                for attr in attributes {
                    match attr {
                        ast::Attribute::Static { name, value, .. }
                            if name == "id" && !value.trim().is_empty() =>
                        {
                            out.static_ids
                                .entry(value.trim().to_owned())
                                .or_default()
                                .push(AstTargetEntry {
                                    node,
                                    env: env.clone(),
                                    always_present,
                                });
                        }
                        ast::Attribute::Dynamic { name, value, .. } if name == "ref" => {
                            if let Some(key) = expr_ref_key_ast(value) {
                                out.dynamic_refs
                                    .entry(key)
                                    .or_default()
                                    .push(AstTargetEntry {
                                        node,
                                        env: env.clone(),
                                        always_present,
                                    });
                            }
                        }
                        _ => {}
                    }
                }
                if tag != "slot" {
                    collect_ast_id_targets_into(
                        children,
                        env,
                        always_present,
                        expr_ref_key_ast,
                        out,
                    );
                }
            }
            ast::Node::Outlet { children, .. } => {
                collect_ast_id_targets_into(children, env, always_present, expr_ref_key_ast, out);
            }
            ast::Node::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => {
                    collect_ast_id_targets_into(yes, env, always_present, expr_ref_key_ast, out);
                }
                Some(false) => {
                    collect_ast_id_targets_into(no, env, always_present, expr_ref_key_ast, out);
                }
                None => {
                    let y = collect_ast_id_targets(yes, env, true, expr_ref_key_ast);
                    let n = collect_ast_id_targets(no, env, true, expr_ref_key_ast);
                    let y_guar_static: BTreeSet<String> = y
                        .static_ids
                        .iter()
                        .filter(|(_, es)| es.iter().any(|e| e.always_present))
                        .map(|(k, _)| k.clone())
                        .collect();
                    let n_guar_static: BTreeSet<String> = n
                        .static_ids
                        .iter()
                        .filter(|(_, es)| es.iter().any(|e| e.always_present))
                        .map(|(k, _)| k.clone())
                        .collect();
                    let y_guar_dyn: BTreeSet<String> = y
                        .dynamic_refs
                        .iter()
                        .filter(|(_, es)| es.iter().any(|e| e.always_present))
                        .map(|(k, _)| k.clone())
                        .collect();
                    let n_guar_dyn: BTreeSet<String> = n
                        .dynamic_refs
                        .iter()
                        .filter(|(_, es)| es.iter().any(|e| e.always_present))
                        .map(|(k, _)| k.clone())
                        .collect();
                    for (id, mut entries) in y.static_ids {
                        let both = y_guar_static.contains(&id) && n_guar_static.contains(&id);
                        for e in &mut entries {
                            e.always_present = e.always_present && always_present && both;
                        }
                        out.static_ids.entry(id).or_default().extend(entries);
                    }
                    for (id, mut entries) in n.static_ids {
                        let both = y_guar_static.contains(&id) && n_guar_static.contains(&id);
                        for e in &mut entries {
                            e.always_present = e.always_present && always_present && both;
                        }
                        out.static_ids.entry(id).or_default().extend(entries);
                    }
                    for (rk, mut entries) in y.dynamic_refs {
                        let both = y_guar_dyn.contains(&rk) && n_guar_dyn.contains(&rk);
                        for e in &mut entries {
                            e.always_present = e.always_present && always_present && both;
                        }
                        out.dynamic_refs.entry(rk).or_default().extend(entries);
                    }
                    for (rk, mut entries) in n.dynamic_refs {
                        let both = y_guar_dyn.contains(&rk) && n_guar_dyn.contains(&rk);
                        for e in &mut entries {
                            e.always_present = e.always_present && always_present && both;
                        }
                        out.dynamic_refs.entry(rk).or_default().extend(entries);
                    }
                }
            },
            ast::Node::Each { .. } | ast::Node::Text { .. } => {}
        }
    }
}

// ============================================================================
// Node-tree & attribute accessible-name evaluators (IR + AST)
// ============================================================================

pub(crate) fn ir_attr_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    attr_name: &str,
    env: &IrNameEnv,
) -> NameResult {
    if let Some(&val) = attrs.get(attr_name) {
        let trimmed = val.trim();
        return if trimmed.is_empty() {
            NameResult::empty(false)
        } else {
            NameResult::non_empty(trimmed, false)
        };
    }
    if let Some(expr) = dynamic.get(attr_name) {
        return ir_expr_name(expr, env, 0);
    }
    NameResult::empty(false)
}

pub(crate) fn ast_attr_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    attr_name: &str,
    env: &AstNameEnv,
) -> NameResult {
    if let Some(&val) = attrs.get(attr_name) {
        let trimmed = val.trim();
        return if trimmed.is_empty() {
            NameResult::empty(false)
        } else {
            NameResult::non_empty(trimmed, false)
        };
    }
    if let Some(&expr) = dynamic.get(attr_name) {
        return ast_expr_name(expr, env, 0);
    }
    NameResult::empty(false)
}

fn eval_ir_target_entries(
    entries: &[IrTargetEntry<'_>],
    id_targets: &IrIdTargets<'_>,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
    visited: &mut BTreeSet<String>,
    depth: usize,
) -> NameResult {
    if entries.is_empty() {
        return NameResult::empty(false);
    }
    let mut acc: Option<NameResult> = None;
    for entry in entries {
        let mut r = match entry.node {
            ir::Node::Element {
                attributes,
                dynamic,
                children,
                ..
            } => {
                let attrs_ref: BTreeMap<&str, &str> = attributes
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                ir_element_name_inner(
                    &attrs_ref,
                    dynamic,
                    children,
                    &entry.scope_path,
                    id_targets,
                    &entry.env,
                    expr_ref_key_ir,
                    visited,
                    false,
                    depth + 1,
                )
            }
            _ => NameResult::empty(false),
        };
        if !entry.always_present {
            r = r.combine_all_branches(&NameResult::empty(true));
        }
        acc = Some(match acc {
            Some(prev) => prev.combine_all_branches(&r),
            None => r,
        });
    }
    acc.unwrap_or_else(|| NameResult::empty(false))
}

fn eval_ir_labelledby_expr(
    expr: &ir::Expr,
    scope_path: &[usize],
    id_targets: &IrIdTargets<'_>,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
    visited: &mut BTreeSet<String>,
    depth: usize,
) -> NameResult {
    if depth > 16 {
        return NameResult::unresolved(
            "{aria-labelledby}",
            "aria-labelledby resolution exceeded depth limit",
        );
    }
    match &expr.kind {
        ir::ExprKind::Literal(Value::Null) => NameResult::empty(true),
        ir::ExprKind::Literal(Value::Text(s)) => {
            eval_ir_labelledby_static(s, id_targets, expr_ref_key_ir, visited, depth + 1)
        }
        ir::ExprKind::Literal(Value::List(items)) => {
            if items.is_empty() {
                NameResult::empty(true)
            } else {
                let mut acc = NameResult::empty(true);
                for item in items {
                    if let Value::Text(id) = item {
                        let r = eval_ir_labelledby_static(
                            id,
                            id_targets,
                            expr_ref_key_ir,
                            visited,
                            depth + 1,
                        );
                        acc = acc.combine_any(&r);
                    }
                }
                acc
            }
        }
        ir::ExprKind::Reference { .. } => {
            if let Some(key) = expr_ref_key_ir(expr, scope_path) {
                let vkey = format!("ref:{key}");
                if !visited.insert(vkey.clone()) {
                    return NameResult::empty(true);
                }
                let res = match id_targets.dynamic_refs.get(&key) {
                    Some(entries) => eval_ir_target_entries(
                        entries,
                        id_targets,
                        expr_ref_key_ir,
                        visited,
                        depth + 1,
                    ),
                    None => NameResult::empty(true),
                };
                visited.remove(&vkey);
                res
            } else {
                NameResult::unresolved(
                    "{aria-labelledby}",
                    "dynamic aria-labelledby reference target cannot be statically resolved",
                )
            }
        }
        ir::ExprKind::List(items) => {
            if items.is_empty() {
                return NameResult::empty(true);
            }
            let mut acc = NameResult::empty(true);
            for item in items {
                let r = eval_ir_labelledby_expr(
                    item,
                    scope_path,
                    id_targets,
                    expr_ref_key_ir,
                    visited,
                    depth + 1,
                );
                acc = acc.combine_any(&r);
            }
            acc
        }
        ir::ExprKind::If(cond, yes, no) => match ir_const_bool(cond) {
            Some(true) => eval_ir_labelledby_expr(
                yes,
                scope_path,
                id_targets,
                expr_ref_key_ir,
                visited,
                depth + 1,
            ),
            Some(false) => eval_ir_labelledby_expr(
                no,
                scope_path,
                id_targets,
                expr_ref_key_ir,
                visited,
                depth + 1,
            ),
            None => {
                let y = eval_ir_labelledby_expr(
                    yes,
                    scope_path,
                    id_targets,
                    expr_ref_key_ir,
                    visited,
                    depth + 1,
                );
                let n = eval_ir_labelledby_expr(
                    no,
                    scope_path,
                    id_targets,
                    expr_ref_key_ir,
                    visited,
                    depth + 1,
                );
                y.combine_all_branches(&n)
            }
        },
        ir::ExprKind::Match { arms, .. } => {
            if arms.is_empty() {
                return NameResult::empty(true);
            }
            let mut iter = arms.iter().map(|a| {
                eval_ir_labelledby_expr(
                    &a.body,
                    scope_path,
                    id_targets,
                    expr_ref_key_ir,
                    visited,
                    depth + 1,
                )
            });
            let first = iter.next().unwrap();
            iter.fold(first, |acc, r| acc.combine_all_branches(&r))
        }
        _ => NameResult::unresolved(
            "{aria-labelledby}",
            "dynamic aria-labelledby expression cannot be statically resolved to targets",
        ),
    }
}

fn eval_ir_labelledby_static(
    raw: &str,
    id_targets: &IrIdTargets<'_>,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
    visited: &mut BTreeSet<String>,
    depth: usize,
) -> NameResult {
    let ids: Vec<&str> = raw.split_whitespace().collect();
    if ids.is_empty() {
        return NameResult::empty(false);
    }
    let mut acc = NameResult::empty(false);
    for id in ids {
        let vkey = format!("id:{id}");
        if !visited.insert(vkey.clone()) {
            continue;
        }
        let r = match id_targets.static_ids.get(id) {
            Some(entries) => {
                eval_ir_target_entries(entries, id_targets, expr_ref_key_ir, visited, depth + 1)
            }
            None => NameResult::empty(false),
        };
        visited.remove(&vkey);
        acc = acc.combine_any(&r);
    }
    acc
}

pub(crate) fn ir_aria_labelledby_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    scope_path: &[usize],
    id_targets: &IrIdTargets<'_>,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
    visited: &mut BTreeSet<String>,
    depth: usize,
) -> NameResult {
    if depth > 16 {
        return NameResult::unresolved(
            "{aria-labelledby}",
            "aria-labelledby resolution exceeded depth limit",
        );
    }
    if let Some(&raw) = attrs.get("aria-labelledby") {
        return eval_ir_labelledby_static(raw, id_targets, expr_ref_key_ir, visited, depth + 1);
    }
    if let Some(expr) = dynamic.get("aria-labelledby") {
        return eval_ir_labelledby_expr(
            expr,
            scope_path,
            id_targets,
            expr_ref_key_ir,
            visited,
            depth + 1,
        );
    }
    NameResult::empty(false)
}

fn is_hidden_node_ir(attrs: &BTreeMap<String, String>) -> bool {
    attrs.get("aria-hidden").map(String::as_str) == Some("true")
        || attrs
            .get("hidden")
            .is_some_and(|h| !h.eq_ignore_ascii_case("false"))
}

pub(crate) fn ir_nodes_name(
    nodes: &[ir::Node],
    env: &IrNameEnv,
    exclude_form_controls: bool,
    depth: usize,
) -> NameResult {
    if depth > 64 {
        return NameResult::unresolved(
            "{dynamic}",
            "accessible name subtree traversal exceeded depth limit",
        );
    }
    let mut acc = NameResult::empty(false);
    for node in nodes {
        match node {
            ir::Node::Text { value } => {
                let r = ir_expr_name(value, env, 0);
                acc = acc.combine_any(&r);
            }
            ir::Node::Element {
                tag,
                attributes,
                dynamic,
                children,
                ..
            } => {
                if is_hidden_node_ir(attributes) {
                    continue;
                }
                if exclude_form_controls && wodget_dom_vocab::is_form_control_tag(tag) {
                    continue;
                }
                let attrs_ref: BTreeMap<&str, &str> = attributes
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                if tag == "img" {
                    let alt = ir_attr_name(&attrs_ref, dynamic, "alt", env);
                    acc = acc.combine_any(&alt);
                } else {
                    let al = ir_attr_name(&attrs_ref, dynamic, "aria-label", env);
                    acc = acc.combine_any(&al);
                }
                let child_res = ir_nodes_name(children, env, exclude_form_controls, depth + 1);
                acc = acc.combine_any(&child_res);
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => {
                    let y = ir_nodes_name(yes, env, exclude_form_controls, depth + 1);
                    acc = acc.combine_any(&y);
                }
                Some(false) => {
                    let n = ir_nodes_name(no, env, exclude_form_controls, depth + 1);
                    acc = acc.combine_any(&n);
                }
                None => {
                    let y = ir_nodes_name(yes, env, exclude_form_controls, depth + 1);
                    let n = ir_nodes_name(no, env, exclude_form_controls, depth + 1);
                    let both = y.combine_all_branches(&n);
                    acc = acc.combine_any(&both);
                }
            },
            ir::Node::Each { .. } => {
                // Loop may render zero items, so it cannot alone guarantee a name.
            }
            ir::Node::Scope {
                props, children, ..
            } => {
                let child_env = env.with_scope_props(props);
                let c = ir_nodes_name(children, &child_env, exclude_form_controls, depth + 1);
                acc = acc.combine_any(&c);
            }
            ir::Node::Fragment { children, .. } => {
                let c = ir_nodes_name(children, env, exclude_form_controls, depth + 1);
                acc = acc.combine_any(&c);
            }
            ir::Node::Slot { fallback, .. } => {
                let fb = ir_nodes_name(fallback, env, exclude_form_controls, depth + 1);
                acc = acc.combine_any(&fb);
            }
            ir::Node::Host { .. } => {
                acc = acc.combine_any(&NameResult::unresolved(
                    "{host}",
                    "host-rendered element accessible name cannot be statically verified",
                ));
            }
        }
    }
    acc
}

#[allow(clippy::too_many_arguments)]
fn ir_element_name_inner(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    children: &[ir::Node],
    scope_path: &[usize],
    id_targets: &IrIdTargets<'_>,
    env: &IrNameEnv,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
    visited: &mut BTreeSet<String>,
    exclude_form_controls: bool,
    depth: usize,
) -> NameResult {
    // Accessible-name precedence: aria-labelledby -> aria-label -> subtree -> title.
    // Because an empty/missing higher-priority source falls back to the next source,
    // combine_any stops early on NonEmpty and tracks Unresolved vs Empty accurately.
    let mut acc = ir_aria_labelledby_name(
        attrs,
        dynamic,
        scope_path,
        id_targets,
        expr_ref_key_ir,
        visited,
        depth,
    );
    if acc.quality == NameQuality::NonEmpty {
        return acc;
    }
    let al = ir_attr_name(attrs, dynamic, "aria-label", env);
    acc = acc.combine_any(&al);
    if acc.quality == NameQuality::NonEmpty {
        return acc;
    }
    let sub = ir_nodes_name(children, env, exclude_form_controls, 0);
    acc = acc.combine_any(&sub);
    if acc.quality == NameQuality::NonEmpty {
        return acc;
    }
    let title = ir_attr_name(attrs, dynamic, "title", env);
    acc.combine_any(&title)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ir_accessible_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    children: &[ir::Node],
    scope_path: &[usize],
    id_targets: &IrIdTargets<'_>,
    env: &IrNameEnv,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
) -> NameResult {
    let mut visited = BTreeSet::new();
    if let Some(&id) = attrs.get("id") {
        visited.insert(format!("id:{id}"));
    }
    if let Some(ref_expr) = dynamic.get("ref")
        && let Some(key) = expr_ref_key_ir(ref_expr, scope_path)
    {
        visited.insert(format!("ref:{key}"));
    }
    ir_element_name_inner(
        attrs,
        dynamic,
        children,
        scope_path,
        id_targets,
        env,
        expr_ref_key_ir,
        &mut visited,
        false,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ir_label_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    children: &[ir::Node],
    scope_path: &[usize],
    id_targets: &IrIdTargets<'_>,
    env: &IrNameEnv,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
) -> NameResult {
    if attrs.get("aria-hidden").copied() == Some("true")
        || attrs
            .get("hidden")
            .is_some_and(|h| !h.eq_ignore_ascii_case("false"))
    {
        return NameResult::empty(false);
    }
    let mut visited = BTreeSet::new();
    if let Some(&id) = attrs.get("id") {
        visited.insert(format!("id:{id}"));
    }
    ir_element_name_inner(
        attrs,
        dynamic,
        children,
        scope_path,
        id_targets,
        env,
        expr_ref_key_ir,
        &mut visited,
        true,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ir_svg_label(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    children: &[ir::Node],
    scope_path: &[usize],
    id_targets: &IrIdTargets<'_>,
    env: &IrNameEnv,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
) -> NameResult {
    let mut visited = BTreeSet::new();
    let mut acc = ir_aria_labelledby_name(
        attrs,
        dynamic,
        scope_path,
        id_targets,
        expr_ref_key_ir,
        &mut visited,
        0,
    );
    if acc.quality == NameQuality::NonEmpty {
        return acc;
    }
    let al = ir_attr_name(attrs, dynamic, "aria-label", env);
    acc = acc.combine_any(&al);
    if acc.quality == NameQuality::NonEmpty {
        return acc;
    }
    for n in children {
        if let ir::Node::Element {
            tag,
            children: title_children,
            ..
        } = n
            && tag == "title"
        {
            let t = ir_nodes_name(title_children, env, false, 0);
            acc = acc.combine_any(&t);
            if acc.quality == NameQuality::NonEmpty {
                return acc;
            }
        }
    }
    acc
}

// ============================================================================
// AST counterparts for `aria-labelledby`, nodes, labels, and SVGs
// ============================================================================

fn is_hidden_node_ast(attributes: &[ast::Attribute]) -> bool {
    attributes.iter().any(|a| match a {
        ast::Attribute::Static { name, value, .. } => {
            (name == "aria-hidden" && value == "true")
                || (name == "hidden" && !value.eq_ignore_ascii_case("false"))
        }
        _ => false,
    })
}

fn eval_ast_target_entries(
    entries: &[AstTargetEntry<'_>],
    id_targets: &AstIdTargets<'_>,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
    visited: &mut BTreeSet<String>,
    depth: usize,
) -> NameResult {
    if entries.is_empty() {
        return NameResult::empty(false);
    }
    let mut acc: Option<NameResult> = None;
    for entry in entries {
        let mut r = match entry.node {
            ast::Node::Element {
                attributes,
                children,
                ..
            } => {
                let mut attrs_ref: BTreeMap<&str, &str> = BTreeMap::new();
                let mut dyn_ref: BTreeMap<&str, &ast::Expr> = BTreeMap::new();
                for a in attributes {
                    match a {
                        ast::Attribute::Static { name, value, .. } => {
                            attrs_ref.insert(name.as_str(), value.as_str());
                        }
                        ast::Attribute::Dynamic { name, value, .. } => {
                            dyn_ref.insert(name.as_str(), value);
                        }
                        _ => {}
                    }
                }
                ast_element_name_inner(
                    &attrs_ref,
                    &dyn_ref,
                    children,
                    id_targets,
                    &entry.env,
                    expr_ref_key_ast,
                    visited,
                    false,
                    depth + 1,
                )
            }
            _ => NameResult::empty(false),
        };
        if !entry.always_present {
            r = r.combine_all_branches(&NameResult::empty(true));
        }
        acc = Some(match acc {
            Some(prev) => prev.combine_all_branches(&r),
            None => r,
        });
    }
    acc.unwrap_or_else(|| NameResult::empty(false))
}

fn eval_ast_labelledby_static(
    raw: &str,
    id_targets: &AstIdTargets<'_>,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
    visited: &mut BTreeSet<String>,
    depth: usize,
) -> NameResult {
    let ids: Vec<&str> = raw.split_whitespace().collect();
    if ids.is_empty() {
        return NameResult::empty(false);
    }
    let mut acc = NameResult::empty(false);
    for id in ids {
        let vkey = format!("id:{id}");
        if !visited.insert(vkey.clone()) {
            continue;
        }
        let r = match id_targets.static_ids.get(id) {
            Some(entries) => {
                eval_ast_target_entries(entries, id_targets, expr_ref_key_ast, visited, depth + 1)
            }
            None => NameResult::empty(false),
        };
        visited.remove(&vkey);
        acc = acc.combine_any(&r);
    }
    acc
}

fn eval_ast_labelledby_expr(
    expr: &ast::Expr,
    id_targets: &AstIdTargets<'_>,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
    visited: &mut BTreeSet<String>,
    depth: usize,
) -> NameResult {
    if depth > 16 {
        return NameResult::unresolved(
            "{aria-labelledby}",
            "aria-labelledby resolution exceeded depth limit",
        );
    }
    match &expr.kind {
        ast::ExprKind::Literal(Value::Null) => NameResult::empty(true),
        ast::ExprKind::Literal(Value::Text(s)) => {
            eval_ast_labelledby_static(s, id_targets, expr_ref_key_ast, visited, depth + 1)
        }
        ast::ExprKind::List(items) => {
            if items.is_empty() {
                return NameResult::empty(true);
            }
            let mut acc = NameResult::empty(true);
            for item in items {
                let r = eval_ast_labelledby_expr(
                    item,
                    id_targets,
                    expr_ref_key_ast,
                    visited,
                    depth + 1,
                );
                acc = acc.combine_any(&r);
            }
            acc
        }
        ast::ExprKind::If(cond, yes, no) => match ast_const_bool(cond) {
            Some(true) => {
                eval_ast_labelledby_expr(yes, id_targets, expr_ref_key_ast, visited, depth + 1)
            }
            Some(false) => {
                eval_ast_labelledby_expr(no, id_targets, expr_ref_key_ast, visited, depth + 1)
            }
            None => {
                let y =
                    eval_ast_labelledby_expr(yes, id_targets, expr_ref_key_ast, visited, depth + 1);
                let n =
                    eval_ast_labelledby_expr(no, id_targets, expr_ref_key_ast, visited, depth + 1);
                y.combine_all_branches(&n)
            }
        },
        ast::ExprKind::Match { arms, .. } => {
            if arms.is_empty() {
                return NameResult::empty(true);
            }
            let mut iter = arms.iter().map(|a| {
                eval_ast_labelledby_expr(&a.body, id_targets, expr_ref_key_ast, visited, depth + 1)
            });
            let first = iter.next().unwrap();
            iter.fold(first, |acc, r| acc.combine_all_branches(&r))
        }
        _ => {
            if let Some(key) = expr_ref_key_ast(expr) {
                let vkey = format!("ref:{key}");
                if !visited.insert(vkey.clone()) {
                    return NameResult::empty(true);
                }
                let res = match id_targets.dynamic_refs.get(&key) {
                    Some(entries) => eval_ast_target_entries(
                        entries,
                        id_targets,
                        expr_ref_key_ast,
                        visited,
                        depth + 1,
                    ),
                    None => NameResult::empty(true),
                };
                visited.remove(&vkey);
                res
            } else {
                NameResult::unresolved(
                    "{aria-labelledby}",
                    "dynamic aria-labelledby expression cannot be statically resolved",
                )
            }
        }
    }
}

pub(crate) fn ast_aria_labelledby_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    id_targets: &AstIdTargets<'_>,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
    visited: &mut BTreeSet<String>,
    depth: usize,
) -> NameResult {
    if depth > 16 {
        return NameResult::unresolved(
            "{aria-labelledby}",
            "aria-labelledby resolution exceeded depth limit",
        );
    }
    if let Some(&raw) = attrs.get("aria-labelledby") {
        return eval_ast_labelledby_static(raw, id_targets, expr_ref_key_ast, visited, depth + 1);
    }
    if let Some(&expr) = dynamic.get("aria-labelledby") {
        return eval_ast_labelledby_expr(expr, id_targets, expr_ref_key_ast, visited, depth + 1);
    }
    NameResult::empty(false)
}

pub(crate) fn ast_nodes_name(
    nodes: &[ast::Node],
    env: &AstNameEnv,
    exclude_form_controls: bool,
    depth: usize,
) -> NameResult {
    if depth > 64 {
        return NameResult::unresolved(
            "{dynamic}",
            "accessible name subtree traversal exceeded depth limit",
        );
    }
    let mut acc = NameResult::empty(false);
    for node in nodes {
        match node {
            ast::Node::Text { value } => {
                let r = ast_expr_name(value, env, 0);
                acc = acc.combine_any(&r);
            }
            ast::Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "slot" {
                    let fb = ast_nodes_name(children, env, exclude_form_controls, depth + 1);
                    acc = acc.combine_any(&fb);
                    continue;
                }
                if is_hidden_node_ast(attributes) {
                    continue;
                }
                if exclude_form_controls && wodget_dom_vocab::is_form_control_tag(tag) {
                    continue;
                }
                for a in attributes {
                    match a {
                        ast::Attribute::Static { name, value, .. }
                            if (tag == "img" && name == "alt") || name == "aria-label" =>
                        {
                            let trimmed = value.trim();
                            if !trimmed.is_empty() {
                                acc = acc.combine_any(&NameResult::non_empty(trimmed, false));
                            }
                        }
                        ast::Attribute::Dynamic { name, value, .. }
                            if (tag == "img" && name == "alt") || name == "aria-label" =>
                        {
                            let r = ast_expr_name(value, env, 0);
                            acc = acc.combine_any(&r);
                        }
                        _ => {}
                    }
                }
                let c = ast_nodes_name(children, env, exclude_form_controls, depth + 1);
                acc = acc.combine_any(&c);
            }
            ast::Node::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => {
                    let y = ast_nodes_name(yes, env, exclude_form_controls, depth + 1);
                    acc = acc.combine_any(&y);
                }
                Some(false) => {
                    let n = ast_nodes_name(no, env, exclude_form_controls, depth + 1);
                    acc = acc.combine_any(&n);
                }
                None => {
                    let y = ast_nodes_name(yes, env, exclude_form_controls, depth + 1);
                    let n = ast_nodes_name(no, env, exclude_form_controls, depth + 1);
                    let both = y.combine_all_branches(&n);
                    acc = acc.combine_any(&both);
                }
            },
            ast::Node::Each { .. } => {}
            ast::Node::Outlet { children, .. } => {
                let c = ast_nodes_name(children, env, exclude_form_controls, depth + 1);
                acc = acc.combine_any(&c);
            }
        }
    }
    acc
}

#[allow(clippy::too_many_arguments)]
fn ast_element_name_inner(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    children: &[ast::Node],
    id_targets: &AstIdTargets<'_>,
    env: &AstNameEnv,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
    visited: &mut BTreeSet<String>,
    exclude_form_controls: bool,
    depth: usize,
) -> NameResult {
    let mut acc =
        ast_aria_labelledby_name(attrs, dynamic, id_targets, expr_ref_key_ast, visited, depth);
    if acc.quality == NameQuality::NonEmpty {
        return acc;
    }
    let al = ast_attr_name(attrs, dynamic, "aria-label", env);
    acc = acc.combine_any(&al);
    if acc.quality == NameQuality::NonEmpty {
        return acc;
    }
    let sub = ast_nodes_name(children, env, exclude_form_controls, 0);
    acc = acc.combine_any(&sub);
    if acc.quality == NameQuality::NonEmpty {
        return acc;
    }
    let title = ast_attr_name(attrs, dynamic, "title", env);
    acc.combine_any(&title)
}

pub(crate) fn ast_accessible_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    children: &[ast::Node],
    id_targets: &AstIdTargets<'_>,
    env: &AstNameEnv,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
) -> NameResult {
    let mut visited = BTreeSet::new();
    if let Some(&id) = attrs.get("id") {
        visited.insert(format!("id:{id}"));
    }
    if let Some(&ref_expr) = dynamic.get("ref")
        && let Some(key) = expr_ref_key_ast(ref_expr)
    {
        visited.insert(format!("ref:{key}"));
    }
    ast_element_name_inner(
        attrs,
        dynamic,
        children,
        id_targets,
        env,
        expr_ref_key_ast,
        &mut visited,
        false,
        0,
    )
}

pub(crate) fn ast_label_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    children: &[ast::Node],
    id_targets: &AstIdTargets<'_>,
    env: &AstNameEnv,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
) -> NameResult {
    if attrs.get("aria-hidden").copied() == Some("true")
        || attrs
            .get("hidden")
            .is_some_and(|h| !h.eq_ignore_ascii_case("false"))
    {
        return NameResult::empty(false);
    }
    let mut visited = BTreeSet::new();
    if let Some(&id) = attrs.get("id") {
        visited.insert(format!("id:{id}"));
    }
    ast_element_name_inner(
        attrs,
        dynamic,
        children,
        id_targets,
        env,
        expr_ref_key_ast,
        &mut visited,
        true,
        0,
    )
}

pub(crate) fn ast_svg_label(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    children: &[ast::Node],
    id_targets: &AstIdTargets<'_>,
    env: &AstNameEnv,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
) -> NameResult {
    let mut visited = BTreeSet::new();
    let mut acc = ast_aria_labelledby_name(
        attrs,
        dynamic,
        id_targets,
        expr_ref_key_ast,
        &mut visited,
        0,
    );
    if acc.quality == NameQuality::NonEmpty {
        return acc;
    }
    let al = ast_attr_name(attrs, dynamic, "aria-label", env);
    acc = acc.combine_any(&al);
    if acc.quality == NameQuality::NonEmpty {
        return acc;
    }
    for n in children {
        if let ast::Node::Element {
            tag,
            children: title_children,
            ..
        } = n
            && tag == "title"
        {
            let t = ast_nodes_name(title_children, env, false, 0);
            acc = acc.combine_any(&t);
            if acc.quality == NameQuality::NonEmpty {
                return acc;
            }
        }
    }
    acc
}

// ============================================================================
// Scoped `<label for=...>` collector (`P2-02` — aligned with `dom.rs` `localId`)
// ============================================================================

#[derive(Clone, Default)]
pub(crate) struct LabelTargets {
    /// Static `for="id"` targets strictly within the current `localId` scope.
    pub static_for_ids: BTreeMap<String, NameResult>,
    /// Dynamic `for={ref}` targets scoped by `scope_path` (with `reference_aliases` translated).
    pub dynamic_for_refs: BTreeMap<String, NameResult>,
}

impl LabelTargets {
    pub fn union_with(&self, other: &Self) -> Self {
        let mut out = self.clone();
        for (k, v) in &other.static_for_ids {
            out.static_for_ids
                .entry(k.clone())
                .and_modify(|e| *e = e.combine_any(v))
                .or_insert_with(|| v.clone());
        }
        for (k, v) in &other.dynamic_for_refs {
            out.dynamic_for_refs
                .entry(k.clone())
                .and_modify(|e| *e = e.combine_any(v))
                .or_insert_with(|| v.clone());
        }
        out
    }

    pub fn intersect_with(&self, other: &Self) -> Self {
        let mut static_for_ids = BTreeMap::new();
        for (k, v) in &self.static_for_ids {
            if let Some(ov) = other.static_for_ids.get(k) {
                static_for_ids.insert(k.clone(), v.combine_all_branches(ov));
            }
        }
        let mut dynamic_for_refs = BTreeMap::new();
        for (k, v) in &self.dynamic_for_refs {
            if let Some(ov) = other.dynamic_for_refs.get(k) {
                dynamic_for_refs.insert(k.clone(), v.combine_all_branches(ov));
            }
        }
        Self {
            static_for_ids,
            dynamic_for_refs,
        }
    }

    /// Creates a new scope boundary for `Fragment` or `Each` where static `for` IDs
    /// start fresh (matching `dom.rs` `scopeId`) while dynamic refs stay visible.
    pub fn with_fresh_static(
        &self,
        local_static: BTreeMap<String, NameResult>,
        local_dyn: &BTreeMap<String, NameResult>,
    ) -> Self {
        let mut dyn_refs = self.dynamic_for_refs.clone();
        for (k, v) in local_dyn {
            dyn_refs
                .entry(k.clone())
                .and_modify(|e| *e = e.combine_any(v))
                .or_insert_with(|| v.clone());
        }
        Self {
            static_for_ids: local_static,
            dynamic_for_refs: dyn_refs,
        }
    }
}

pub(crate) fn collect_ir_label_targets(
    nodes: &[ir::Node],
    scope_path: &[usize],
    id_targets: &IrIdTargets<'_>,
    env: &IrNameEnv,
    functions: &[ir::Function],
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
) -> LabelTargets {
    let mut out = LabelTargets::default();
    collect_ir_label_targets_into(
        nodes,
        scope_path,
        id_targets,
        env,
        functions,
        expr_ref_key_ir,
        &mut out,
    );
    out
}

#[allow(clippy::too_many_arguments)]
fn collect_ir_label_targets_into(
    nodes: &[ir::Node],
    scope_path: &[usize],
    id_targets: &IrIdTargets<'_>,
    env: &IrNameEnv,
    functions: &[ir::Function],
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
    out: &mut LabelTargets,
) {
    for node in nodes {
        match node {
            ir::Node::Element {
                tag,
                attributes,
                dynamic,
                children,
                ..
            } => {
                if tag == "label" {
                    let attrs_ref: BTreeMap<&str, &str> = attributes
                        .iter()
                        .map(|(k, v)| (k.as_str(), v.as_str()))
                        .collect();
                    let label_res = ir_label_name(
                        &attrs_ref,
                        dynamic,
                        children,
                        scope_path,
                        id_targets,
                        env,
                        expr_ref_key_ir,
                    );
                    if let Some(id) = attributes.get("for")
                        && !id.is_empty()
                    {
                        out.static_for_ids
                            .entry(id.clone())
                            .and_modify(|e| *e = e.combine_any(&label_res))
                            .or_insert_with(|| label_res.clone());
                    }
                    if let Some(expr) = dynamic.get("for")
                        && let Some(key) = expr_ref_key_ir(expr, scope_path)
                    {
                        out.dynamic_for_refs
                            .entry(key)
                            .and_modify(|e| *e = e.combine_any(&label_res))
                            .or_insert(label_res);
                    }
                }
                collect_ir_label_targets_into(
                    children,
                    scope_path,
                    id_targets,
                    env,
                    functions,
                    expr_ref_key_ir,
                    out,
                );
            }
            ir::Node::Fragment { children, .. } => {
                // `Fragment` allocates fresh `scopeId` in `dom.rs:67`: static IDs do NOT
                // leak out to the parent, while dynamic refs stay in `scope_path`.
                let frag_ids = collect_ir_id_targets(
                    children,
                    scope_path,
                    env,
                    functions,
                    true,
                    expr_ref_key_ir,
                );
                let frag_id_ctx = id_targets.with_fresh_static(frag_ids.static_ids);
                let frag_labels = collect_ir_label_targets(
                    children,
                    scope_path,
                    &frag_id_ctx,
                    env,
                    functions,
                    expr_ref_key_ir,
                );
                for (k, v) in frag_labels.dynamic_for_refs {
                    out.dynamic_for_refs
                        .entry(k)
                        .and_modify(|e| *e = e.combine_any(&v))
                        .or_insert(v);
                }
            }
            ir::Node::Scope {
                instance,
                props,
                reference_aliases,
                children,
                ..
            } => {
                // `Node::Scope` allocates fresh `scopeId` in `dom.rs:67`: NEVER merge child
                // static `for` IDs into parent or sibling scopes (`P2-02`)! Only translate
                // explicitly exported `reference_aliases` for dynamic refs.
                let mut child_scope = scope_path.to_vec();
                child_scope.push(instance.0);
                let child_env = env.with_scope_props(props);
                let child_ids = collect_ir_id_targets(
                    children,
                    &child_scope,
                    &child_env,
                    functions,
                    true,
                    expr_ref_key_ir,
                );
                let child_labels = collect_ir_label_targets(
                    children,
                    &child_scope,
                    &child_ids,
                    &child_env,
                    functions,
                    expr_ref_key_ir,
                );
                for alias in reference_aliases {
                    if let (Some(exp_k), Some(cons_k)) = (
                        expr_ref_key_ir(&alias.exported, &child_scope),
                        expr_ref_key_ir(&alias.consumer, scope_path),
                    ) && let Some(v) = child_labels.dynamic_for_refs.get(&exp_k)
                    {
                        out.dynamic_for_refs
                            .entry(cons_k)
                            .and_modify(|e| *e = e.combine_any(v))
                            .or_insert_with(|| v.clone());
                    }
                }
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => collect_ir_label_targets_into(
                    yes,
                    scope_path,
                    id_targets,
                    env,
                    functions,
                    expr_ref_key_ir,
                    out,
                ),
                Some(false) => collect_ir_label_targets_into(
                    no,
                    scope_path,
                    id_targets,
                    env,
                    functions,
                    expr_ref_key_ir,
                    out,
                ),
                None => {
                    let both = collect_ir_label_targets(
                        yes,
                        scope_path,
                        id_targets,
                        env,
                        functions,
                        expr_ref_key_ir,
                    )
                    .intersect_with(&collect_ir_label_targets(
                        no,
                        scope_path,
                        id_targets,
                        env,
                        functions,
                        expr_ref_key_ir,
                    ));
                    for (k, v) in both.static_for_ids {
                        out.static_for_ids
                            .entry(k)
                            .and_modify(|e| *e = e.combine_any(&v))
                            .or_insert(v);
                    }
                    for (k, v) in both.dynamic_for_refs {
                        out.dynamic_for_refs
                            .entry(k)
                            .and_modify(|e| *e = e.combine_any(&v))
                            .or_insert(v);
                    }
                }
            },
            ir::Node::Each { .. }
            | ir::Node::Slot { .. }
            | ir::Node::Text { .. }
            | ir::Node::Host { .. } => {}
        }
    }
}

pub(crate) fn collect_ast_label_targets(
    nodes: &[ast::Node],
    id_targets: &AstIdTargets<'_>,
    env: &AstNameEnv,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
) -> LabelTargets {
    let mut out = LabelTargets::default();
    collect_ast_label_targets_into(nodes, id_targets, env, expr_ref_key_ast, &mut out);
    out
}

fn collect_ast_label_targets_into(
    nodes: &[ast::Node],
    id_targets: &AstIdTargets<'_>,
    env: &AstNameEnv,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
    out: &mut LabelTargets,
) {
    for node in nodes {
        match node {
            ast::Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "label" {
                    let mut attrs_ref: BTreeMap<&str, &str> = BTreeMap::new();
                    let mut dyn_ref: BTreeMap<&str, &ast::Expr> = BTreeMap::new();
                    for attr in attributes {
                        match attr {
                            ast::Attribute::Static { name, value, .. } => {
                                attrs_ref.insert(name.as_str(), value.as_str());
                            }
                            ast::Attribute::Dynamic { name, value, .. } => {
                                dyn_ref.insert(name.as_str(), value);
                            }
                            _ => {}
                        }
                    }
                    let label_res = ast_label_name(
                        &attrs_ref,
                        &dyn_ref,
                        children,
                        id_targets,
                        env,
                        expr_ref_key_ast,
                    );
                    if let Some(&id) = attrs_ref.get("for")
                        && !id.is_empty()
                    {
                        out.static_for_ids
                            .entry(id.to_owned())
                            .and_modify(|e| *e = e.combine_any(&label_res))
                            .or_insert_with(|| label_res.clone());
                    }
                    if let Some(&expr) = dyn_ref.get("for")
                        && let Some(key) = expr_ref_key_ast(expr)
                    {
                        out.dynamic_for_refs
                            .entry(key)
                            .and_modify(|e| *e = e.combine_any(&label_res))
                            .or_insert(label_res);
                    }
                }
                if tag != "slot" {
                    collect_ast_label_targets_into(
                        children,
                        id_targets,
                        env,
                        expr_ref_key_ast,
                        out,
                    );
                }
            }
            ast::Node::Outlet { children, .. } => {
                collect_ast_label_targets_into(children, id_targets, env, expr_ref_key_ast, out);
            }
            ast::Node::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => {
                    collect_ast_label_targets_into(yes, id_targets, env, expr_ref_key_ast, out);
                }
                Some(false) => {
                    collect_ast_label_targets_into(no, id_targets, env, expr_ref_key_ast, out);
                }
                None => {
                    let both = collect_ast_label_targets(yes, id_targets, env, expr_ref_key_ast)
                        .intersect_with(&collect_ast_label_targets(
                            no,
                            id_targets,
                            env,
                            expr_ref_key_ast,
                        ));
                    for (k, v) in both.static_for_ids {
                        out.static_for_ids
                            .entry(k)
                            .and_modify(|e| *e = e.combine_any(&v))
                            .or_insert(v);
                    }
                    for (k, v) in both.dynamic_for_refs {
                        out.dynamic_for_refs
                            .entry(k)
                            .and_modify(|e| *e = e.combine_any(&v))
                            .or_insert(v);
                    }
                }
            },
            ast::Node::Each { .. } | ast::Node::Text { .. } => {}
        }
    }
}
