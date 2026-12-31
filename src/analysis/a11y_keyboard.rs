//! Polarity-, source-, and effect-aware static keyboard operability analysis
//! (`A11Y_CLICKABLE_NON_INTERACTIVE`, `P1-03`) for both lowered IR and AST.
//!
//! Uses bounded 3-valued abstract interpretation (`TriBool`) keyed to the actual
//! keyboard event source (`event.key` / `KeyEvent`) to:
//! - reject negated conditions (`if (k != "Enter" && k != " ") { ... }`),
//! - reject key literals in unrelated data or unconditioned effects,
//! - verify that required activation keys trigger an effect matching the
//!   control's `on:click` action, and
//! - verify that composite widgets move actual DOM focus (`focus_requested` /
//!   `element_ref` focus capability) or update state backing
//!   `aria-activedescendant`.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    ast::{self, Value},
    ir,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TriBool {
    True,
    False,
    Unknown,
}

impl TriBool {
    fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }

    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }

    fn join(self, other: Self) -> Self {
        if self == other { self } else { Self::Unknown }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyVal {
    /// Holds the pressed key text (`event.key` on `keydown` or `event.key.key` on `textkeydown`).
    KeyText,
    /// Holds a `KeyEvent` whose `.key` field is `KeyText`.
    KeyEvent,
    /// Holds a `TextKeyEvent` (`textkeydown`) whose `.key` field is `KeyEvent`.
    TextKeyEvent,
    /// Holds a statically evaluated boolean.
    Bool(TriBool),
    /// Unrelated / opaque value.
    Unknown,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ActionEffects {
    pub written_states: BTreeSet<String>,
    pub emitted_events: BTreeSet<String>,
    pub invoked_ops: BTreeSet<String>,
    pub resource_ops: BTreeSet<String>,
    pub moves_dom_focus: bool,
    pub has_any_effect: bool,
}

impl ActionEffects {
    pub fn merge(&mut self, other: &Self) {
        self.written_states
            .extend(other.written_states.iter().cloned());
        self.emitted_events
            .extend(other.emitted_events.iter().cloned());
        self.invoked_ops.extend(other.invoked_ops.iter().cloned());
        self.resource_ops.extend(other.resource_ops.iter().cloned());
        self.moves_dom_focus |= other.moves_dom_focus;
        self.has_any_effect |= other.has_any_effect;
    }

    pub fn matches_click(&self, click: &Self) -> bool {
        if !self.has_any_effect {
            return false;
        }
        if !click.has_any_effect {
            return true;
        }
        !self.written_states.is_disjoint(&click.written_states)
            || !self.emitted_events.is_disjoint(&click.emitted_events)
            || !self.invoked_ops.is_disjoint(&click.invoked_ops)
            || !self.resource_ops.is_disjoint(&click.resource_ops)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct KeyHandlerSummary {
    pub present: bool,
    /// Key-distinguished effects triggered when pressing `"Enter"`.
    pub enter: ActionEffects,
    /// Key-distinguished effects triggered when pressing `" "` (Space).
    pub space: ActionEffects,
    /// Key-distinguished effects triggered when pressing Arrow/Home/End navigation keys.
    pub arrows: ActionEffects,
    /// Any unconditional/unguided effects present in the handler (used to detect
    /// uncertain/unverified handlers that must remain visible for Tier 3 review).
    pub any_effects: ActionEffects,
}

impl KeyHandlerSummary {
    pub fn merge(&mut self, other: &Self) {
        self.present |= other.present;
        self.enter.merge(&other.enter);
        self.space.merge(&other.space);
        self.arrows.merge(&other.arrows);
        self.any_effects.merge(&other.any_effects);
    }

    pub fn activation_effects(&self) -> ActionEffects {
        let mut out = self.enter.clone();
        out.merge(&self.space);
        out
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CompositeAncestor {
    pub role: String,
    pub managed_roving_focus: bool,
    pub managed_activedescendant: bool,
    pub container_keys: KeyHandlerSummary,
}

#[derive(Clone, Default)]
pub(crate) struct CompositeControllers {
    /// Static `id`s controlled via `aria-controls` by a focusable widget that
    /// declares dynamic `aria-activedescendant` and verified composite keyboard handling.
    pub static_control_ids: BTreeMap<String, KeyHandlerSummary>,
    /// Canonical `ref` keys controlled via `aria-controls` by such a widget.
    pub dynamic_control_refs: BTreeMap<String, KeyHandlerSummary>,
}

impl CompositeControllers {
    pub fn union_with(&self, other: &Self) -> Self {
        let mut out = self.clone();
        for (k, v) in &other.static_control_ids {
            out.static_control_ids
                .entry(k.clone())
                .and_modify(|e| e.merge(v))
                .or_insert_with(|| v.clone());
        }
        for (k, v) in &other.dynamic_control_refs {
            out.dynamic_control_refs
                .entry(k.clone())
                .and_modify(|e| e.merge(v))
                .or_insert_with(|| v.clone());
        }
        out
    }

    pub fn intersect_with(&self, other: &Self) -> Self {
        let mut out = Self::default();
        for (k, v) in &self.static_control_ids {
            if let Some(ov) = other.static_control_ids.get(k) {
                let mut merged = v.clone();
                merged.merge(ov);
                out.static_control_ids.insert(k.clone(), merged);
            }
        }
        for (k, v) in &self.dynamic_control_refs {
            if let Some(ov) = other.dynamic_control_refs.get(k) {
                let mut merged = v.clone();
                merged.merge(ov);
                out.dynamic_control_refs.insert(k.clone(), merged);
            }
        }
        out
    }
}

pub(crate) fn composite_container_matches_child(container_role: &str, child_role: &str) -> bool {
    match child_role {
        "option" => container_role == "listbox",
        "treeitem" => container_role == "tree",
        "menuitem" | "menuitemcheckbox" | "menuitemradio" => {
            matches!(container_role, "menu" | "menubar")
        }
        "tab" => container_role == "tablist",
        "gridcell" => matches!(container_role, "grid" | "treegrid"),
        _ => false,
    }
}

pub(crate) fn is_composite_container_role(role: &str) -> bool {
    matches!(
        role,
        "listbox" | "tree" | "menu" | "menubar" | "tablist" | "grid" | "treegrid"
    )
}

pub(crate) fn is_composite_child_role(role: &str) -> bool {
    matches!(
        role,
        "option"
            | "treeitem"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "tab"
            | "gridcell"
    )
}

// ============================================================================
// Reachable tabindex evaluation (IR + AST)
// ============================================================================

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

fn ir_const_number(expr: &ir::Expr, depth: usize) -> Option<f64> {
    if depth > 16 {
        return None;
    }
    match &expr.kind {
        ir::ExprKind::Literal(Value::Number(n)) => Some(*n),
        ir::ExprKind::Unary(ast::UnaryOp::Negate, inner) => {
            ir_const_number(inner, depth + 1).map(|n| -n)
        }
        _ => None,
    }
}

fn ir_tabindex_definitely_negative(expr: &ir::Expr, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    if let Some(n) = ir_const_number(expr, depth) {
        return n < 0.0;
    }
    match &expr.kind {
        ir::ExprKind::Literal(Value::Text(s)) => s.trim().parse::<i32>().is_ok_and(|n| n < 0),
        ir::ExprKind::If(cond, yes, no) => match ir_const_bool(cond) {
            Some(true) => ir_tabindex_definitely_negative(yes, depth + 1),
            Some(false) => ir_tabindex_definitely_negative(no, depth + 1),
            None => {
                ir_tabindex_definitely_negative(yes, depth + 1)
                    && ir_tabindex_definitely_negative(no, depth + 1)
            }
        },
        ir::ExprKind::Match { arms, .. } => {
            !arms.is_empty()
                && arms
                    .iter()
                    .all(|arm| ir_tabindex_definitely_negative(&arm.body, depth + 1))
        }
        ir::ExprKind::Let { body, .. } => ir_tabindex_definitely_negative(body, depth + 1),
        _ => false,
    }
}

fn ast_const_number(expr: &ast::Expr, depth: usize) -> Option<f64> {
    if depth > 16 {
        return None;
    }
    match &expr.kind {
        ast::ExprKind::Literal(Value::Number(n)) => Some(*n),
        ast::ExprKind::Unary(ast::UnaryOp::Negate, inner) => {
            ast_const_number(inner, depth + 1).map(|n| -n)
        }
        _ => None,
    }
}

fn ast_tabindex_definitely_negative(expr: &ast::Expr, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    if let Some(n) = ast_const_number(expr, depth) {
        return n < 0.0;
    }
    match &expr.kind {
        ast::ExprKind::Literal(Value::Text(s)) => s.trim().parse::<i32>().is_ok_and(|n| n < 0),
        ast::ExprKind::If(cond, yes, no) => match ast_const_bool(cond) {
            Some(true) => ast_tabindex_definitely_negative(yes, depth + 1),
            Some(false) => ast_tabindex_definitely_negative(no, depth + 1),
            None => {
                ast_tabindex_definitely_negative(yes, depth + 1)
                    && ast_tabindex_definitely_negative(no, depth + 1)
            }
        },
        ast::ExprKind::Match { arms, .. } => {
            !arms.is_empty()
                && arms
                    .iter()
                    .all(|arm| ast_tabindex_definitely_negative(&arm.body, depth + 1))
        }
        _ => false,
    }
}

pub(crate) fn ir_has_reachable_focus(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
) -> bool {
    if let Some(&tab) = attrs.get("tabindex")
        && tab.trim().parse::<i32>().is_ok_and(|n| n == 0)
    {
        return true;
    }
    if let Some(expr) = dynamic.get("tabindex") {
        return !ir_tabindex_definitely_negative(expr, 0);
    }
    false
}

pub(crate) fn ast_has_reachable_focus(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
) -> bool {
    if let Some(&tab) = attrs.get("tabindex")
        && tab.trim().parse::<i32>().is_ok_and(|n| n == 0)
    {
        return true;
    }
    if let Some(expr) = dynamic.get("tabindex") {
        return !ast_tabindex_definitely_negative(expr, 0);
    }
    false
}

// ============================================================================
// IR key-source, polarity, and effect evaluation
// ============================================================================

const UNRELATED_KEY: &str = "__wodget_unrelated_key__";

fn ir_state_key(scope: Option<ir::UseId>, name: &str) -> String {
    match scope {
        Some(id) => format!("s{}:{name}", id.0),
        None => format!("a:{name}"),
    }
}

fn ir_expr_state_deps(expr: &ir::Expr) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (_, dep) in expr.dependencies.iter() {
        if let ir::SourceRef::State { scope, name, .. } = &dep.source {
            out.insert(ir_state_key(*scope, name));
        }
    }
    // Also walk direct Source(State) nodes in case dependencies were elided.
    collect_ir_expr_state_refs(expr, &mut out, 0);
    out
}

fn collect_ir_expr_state_refs(expr: &ir::Expr, out: &mut BTreeSet<String>, depth: usize) {
    if depth > 24 {
        return;
    }
    match &expr.kind {
        ir::ExprKind::Source(ir::SourceRef::State { scope, name, .. }) => {
            out.insert(ir_state_key(*scope, name));
        }
        ir::ExprKind::Binary(_, a, b) => {
            collect_ir_expr_state_refs(a, out, depth + 1);
            collect_ir_expr_state_refs(b, out, depth + 1);
        }
        ir::ExprKind::Unary(_, a) | ir::ExprKind::Field(a, _) | ir::ExprKind::Length(a) => {
            collect_ir_expr_state_refs(a, out, depth + 1);
        }
        ir::ExprKind::If(c, y, n) => {
            collect_ir_expr_state_refs(c, out, depth + 1);
            collect_ir_expr_state_refs(y, out, depth + 1);
            collect_ir_expr_state_refs(n, out, depth + 1);
        }
        ir::ExprKind::Match { value, arms } => {
            collect_ir_expr_state_refs(value, out, depth + 1);
            for arm in arms {
                collect_ir_expr_state_refs(&arm.body, out, depth + 1);
            }
        }
        ir::ExprKind::Let { bindings, body } => {
            for (_, v) in bindings {
                collect_ir_expr_state_refs(v, out, depth + 1);
            }
            collect_ir_expr_state_refs(body, out, depth + 1);
        }
        ir::ExprKind::Call(_, args)
        | ir::ExprKind::List(args)
        | ir::ExprKind::UserCall {
            arguments: args, ..
        } => {
            for a in args {
                collect_ir_expr_state_refs(a, out, depth + 1);
            }
        }
        ir::ExprKind::Record(fields) => {
            for (_, v) in fields {
                collect_ir_expr_state_refs(v, out, depth + 1);
            }
        }
        ir::ExprKind::Transform { items, body, .. } => {
            collect_ir_expr_state_refs(items, out, depth + 1);
            collect_ir_expr_state_refs(body, out, depth + 1);
        }
        ir::ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            collect_ir_expr_state_refs(items, out, depth + 1);
            collect_ir_expr_state_refs(initial, out, depth + 1);
            collect_ir_expr_state_refs(body, out, depth + 1);
        }
        ir::ExprKind::PairTransform {
            items, other, body, ..
        } => {
            collect_ir_expr_state_refs(items, out, depth + 1);
            if let Some(o) = other {
                collect_ir_expr_state_refs(o, out, depth + 1);
            }
            collect_ir_expr_state_refs(body, out, depth + 1);
        }
        ir::ExprKind::Reference { owner, key, .. } => {
            if let Some(o) = owner {
                collect_ir_expr_state_refs(o, out, depth + 1);
            }
            if let Some(k) = key {
                collect_ir_expr_state_refs(k, out, depth + 1);
            }
        }
        _ => {}
    }
}

fn ir_expr_has_element_ref(expr: &ir::Expr, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    if matches!(expr.ty, ast::Type::ElementRef(_)) {
        return true;
    }
    match &expr.kind {
        ir::ExprKind::Reference { .. } => true,
        ir::ExprKind::Record(fields) => fields
            .iter()
            .any(|(_, v)| ir_expr_has_element_ref(v, depth + 1)),
        ir::ExprKind::If(_, y, n) => {
            ir_expr_has_element_ref(y, depth + 1) || ir_expr_has_element_ref(n, depth + 1)
        }
        ir::ExprKind::Match { arms, .. } => arms
            .iter()
            .any(|arm| ir_expr_has_element_ref(&arm.body, depth + 1)),
        ir::ExprKind::Let { bindings, body } => {
            bindings
                .iter()
                .any(|(_, v)| ir_expr_has_element_ref(v, depth + 1))
                || ir_expr_has_element_ref(body, depth + 1)
        }
        ir::ExprKind::List(args)
        | ir::ExprKind::Call(_, args)
        | ir::ExprKind::UserCall {
            arguments: args, ..
        } => args.iter().any(|a| ir_expr_has_element_ref(a, depth + 1)),
        ir::ExprKind::Field(inner, _) | ir::ExprKind::Unary(_, inner) => {
            ir_expr_has_element_ref(inner, depth + 1)
        }
        _ => false,
    }
}

fn ir_eval_key_val(
    expr: &ir::Expr,
    test_key: &str,
    env: &BTreeMap<String, KeyVal>,
    functions: &[ir::Function],
    visited_fns: &mut BTreeSet<String>,
    depth: usize,
) -> KeyVal {
    if depth > 20 {
        return KeyVal::Unknown;
    }
    match &expr.kind {
        ir::ExprKind::Source(ir::SourceRef::Interaction { event }) => match event.as_str() {
            "keydown" => KeyVal::KeyEvent,
            "textkeydown" => KeyVal::TextKeyEvent,
            _ => KeyVal::Unknown,
        },
        ir::ExprKind::Source(ir::SourceRef::Local { name }) => {
            env.get(name).copied().unwrap_or(KeyVal::Unknown)
        }
        ir::ExprKind::Field(base, field) if field == "key" => {
            match ir_eval_key_val(base, test_key, env, functions, visited_fns, depth + 1) {
                KeyVal::KeyEvent => KeyVal::KeyText,
                KeyVal::TextKeyEvent => KeyVal::KeyEvent,
                _ => KeyVal::Unknown,
            }
        }
        ir::ExprKind::Literal(Value::Bool(b)) => {
            KeyVal::Bool(if *b { TriBool::True } else { TriBool::False })
        }
        ir::ExprKind::Binary(op, lhs, rhs) => match op {
            ast::BinaryOp::Equal | ast::BinaryOp::NotEqual => {
                let lhs_v = ir_eval_key_val(lhs, test_key, env, functions, visited_fns, depth + 1);
                let rhs_v = ir_eval_key_val(rhs, test_key, env, functions, visited_fns, depth + 1);
                let eq = match (lhs_v, &lhs.kind, rhs_v, &rhs.kind) {
                    (KeyVal::KeyText, _, _, ir::ExprKind::Literal(Value::Text(lit)))
                    | (_, ir::ExprKind::Literal(Value::Text(lit)), KeyVal::KeyText, _) => {
                        Some(test_key == lit.as_str())
                    }
                    _ => None,
                };
                match eq {
                    Some(is_eq) => {
                        let matched = if matches!(op, ast::BinaryOp::Equal) {
                            is_eq
                        } else {
                            !is_eq
                        };
                        KeyVal::Bool(if matched {
                            TriBool::True
                        } else {
                            TriBool::False
                        })
                    }
                    None => KeyVal::Unknown,
                }
            }
            ast::BinaryOp::And => {
                let l = ir_eval_cond(lhs, test_key, env, functions, visited_fns, depth + 1);
                let r = ir_eval_cond(rhs, test_key, env, functions, visited_fns, depth + 1);
                KeyVal::Bool(l.and(r))
            }
            ast::BinaryOp::Or => {
                let l = ir_eval_cond(lhs, test_key, env, functions, visited_fns, depth + 1);
                let r = ir_eval_cond(rhs, test_key, env, functions, visited_fns, depth + 1);
                KeyVal::Bool(l.or(r))
            }
            _ => KeyVal::Unknown,
        },
        ir::ExprKind::Unary(ast::UnaryOp::Not, inner) => {
            let v = ir_eval_cond(inner, test_key, env, functions, visited_fns, depth + 1);
            KeyVal::Bool(v.not())
        }
        ir::ExprKind::If(cond, yes, no) => {
            match ir_eval_cond(cond, test_key, env, functions, visited_fns, depth + 1) {
                TriBool::True => {
                    ir_eval_key_val(yes, test_key, env, functions, visited_fns, depth + 1)
                }
                TriBool::False => {
                    ir_eval_key_val(no, test_key, env, functions, visited_fns, depth + 1)
                }
                TriBool::Unknown => {
                    let y = ir_eval_key_val(yes, test_key, env, functions, visited_fns, depth + 1);
                    let n = ir_eval_key_val(no, test_key, env, functions, visited_fns, depth + 1);
                    match (y, n) {
                        (KeyVal::Bool(a), KeyVal::Bool(b)) => KeyVal::Bool(a.join(b)),
                        (a, b) if a == b => a,
                        _ => KeyVal::Unknown,
                    }
                }
            }
        }
        ir::ExprKind::Let { bindings, body } => {
            let mut next_env = env.clone();
            for (name, val) in bindings {
                let evaluated =
                    ir_eval_key_val(val, test_key, &next_env, functions, visited_fns, depth + 1);
                next_env.insert(name.clone(), evaluated);
            }
            ir_eval_key_val(body, test_key, &next_env, functions, visited_fns, depth + 1)
        }
        ir::ExprKind::UserCall { name, arguments } => {
            if !visited_fns.insert(name.clone()) {
                return KeyVal::Unknown;
            }
            let result = if let Some(func) = functions.iter().find(|f| f.name == *name) {
                let mut callee_env = BTreeMap::new();
                for (param, arg) in func.parameters.iter().zip(arguments) {
                    let v = ir_eval_key_val(arg, test_key, env, functions, visited_fns, depth + 1);
                    callee_env.insert(param.name.clone(), v);
                }
                ir_eval_key_val(
                    &func.body,
                    test_key,
                    &callee_env,
                    functions,
                    visited_fns,
                    depth + 1,
                )
            } else {
                KeyVal::Unknown
            };
            visited_fns.remove(name);
            result
        }
        _ => KeyVal::Unknown,
    }
}

fn ir_eval_cond(
    expr: &ir::Expr,
    test_key: &str,
    env: &BTreeMap<String, KeyVal>,
    functions: &[ir::Function],
    visited_fns: &mut BTreeSet<String>,
    depth: usize,
) -> TriBool {
    match ir_eval_key_val(expr, test_key, env, functions, visited_fns, depth) {
        KeyVal::Bool(b) => b,
        _ => TriBool::Unknown,
    }
}

fn ir_record_stmt_effect(
    stmt: &ir::Statement,
    actions: &[ir::Action],
    visited_actions: &mut BTreeSet<String>,
    out: &mut ActionEffects,
    depth: usize,
) {
    match stmt {
        ir::Statement::Set { scope, path, .. } | ir::Statement::Update { scope, path, .. } => {
            out.has_any_effect = true;
            if let Some(root) = path.first() {
                out.written_states.insert(ir_state_key(*scope, root));
            }
        }
        ir::Statement::Emit {
            binding,
            target,
            argument,
            arguments,
            ..
        } => {
            out.has_any_effect = true;
            out.emitted_events.insert(binding.clone());
            if binding == "focus_requested"
                || ir_expr_has_element_ref(argument, 0)
                || arguments.iter().any(|a| ir_expr_has_element_ref(a, 0))
            {
                out.moves_dom_focus = true;
            }
            if let Some(target_name) = target {
                out.emitted_events.insert(target_name.clone());
                if depth < 8
                    && visited_actions.insert(target_name.clone())
                    && let Some(act) = actions.iter().find(|a| a.name == *target_name)
                {
                    collect_ir_action_effects_stmts(
                        &act.body,
                        actions,
                        visited_actions,
                        out,
                        depth + 1,
                    );
                }
                visited_actions.remove(target_name);
            }
        }
        ir::Statement::Invoke {
            capability,
            argument,
            ..
        } => {
            out.has_any_effect = true;
            out.invoked_ops.insert(capability.name.clone());
            if ir_expr_has_element_ref(argument, 0) {
                out.moves_dom_focus = true;
            }
        }
        ir::Statement::InvokeUpdate { capability, .. } => {
            out.has_any_effect = true;
            out.invoked_ops.insert(capability.name.clone());
        }
        ir::Statement::Await {
            operation,
            argument,
            ..
        } => {
            out.has_any_effect = true;
            out.invoked_ops.insert(operation.clone());
            if ir_expr_has_element_ref(argument, 0) {
                out.moves_dom_focus = true;
            }
        }
        ir::Statement::ResourceCommand { command, name, .. } => {
            out.has_any_effect = true;
            out.resource_ops.insert(format!("{command}:{name}"));
        }
        ir::Statement::Invalidate { query, .. } => {
            out.has_any_effect = true;
            out.resource_ops.insert(format!("invalidate:{query}"));
        }
        ir::Statement::Refresh(name, _) => {
            out.has_any_effect = true;
            out.resource_ops.insert(format!("refresh:{name}"));
        }
        ir::Statement::Cancel(name, _) | ir::Statement::CancelAction(name, _) => {
            out.has_any_effect = true;
            out.resource_ops.insert(format!("cancel:{name}"));
        }
        ir::Statement::For { .. } | ir::Statement::If { .. } | ir::Statement::Match { .. } => {}
    }
}

fn collect_ir_action_effects_stmts(
    stmts: &[ir::Statement],
    actions: &[ir::Action],
    visited_actions: &mut BTreeSet<String>,
    out: &mut ActionEffects,
    depth: usize,
) {
    if depth > 20 {
        return;
    }
    for stmt in stmts {
        match stmt {
            ir::Statement::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => {
                    collect_ir_action_effects_stmts(yes, actions, visited_actions, out, depth + 1);
                }
                Some(false) => {
                    collect_ir_action_effects_stmts(no, actions, visited_actions, out, depth + 1);
                }
                None => {
                    collect_ir_action_effects_stmts(yes, actions, visited_actions, out, depth + 1);
                    collect_ir_action_effects_stmts(no, actions, visited_actions, out, depth + 1);
                }
            },
            ir::Statement::For { body, .. } => {
                collect_ir_action_effects_stmts(body, actions, visited_actions, out, depth + 1);
            }
            ir::Statement::Match { arms, .. } => {
                for arm in arms {
                    collect_ir_action_effects_stmts(
                        &arm.body,
                        actions,
                        visited_actions,
                        out,
                        depth + 1,
                    );
                }
            }
            other => ir_record_stmt_effect(other, actions, visited_actions, out, depth),
        }
    }
}

pub(crate) fn ir_click_effects(
    events: &BTreeMap<String, ir::Event>,
    actions: &[ir::Action],
) -> ActionEffects {
    let mut out = ActionEffects::default();
    if let Some(ev) = events.get("click")
        && let Some(action) = actions.iter().find(|a| a.name == ev.action)
    {
        let mut visited = BTreeSet::new();
        visited.insert(action.name.clone());
        collect_ir_action_effects_stmts(&action.body, actions, &mut visited, &mut out, 0);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn simulate_ir_stmts_for_key(
    stmts: &[ir::Statement],
    test_key: &str,
    env: &BTreeMap<String, KeyVal>,
    actions: &[ir::Action],
    functions: &[ir::Function],
    guarded_by_key: bool,
    guarded_out: &mut ActionEffects,
    any_out: &mut ActionEffects,
    depth: usize,
) {
    if depth > 24 {
        return;
    }
    for stmt in stmts {
        match stmt {
            ir::Statement::If {
                condition, yes, no, ..
            } => {
                let mut vf1 = BTreeSet::new();
                let v_key = ir_eval_cond(condition, test_key, env, functions, &mut vf1, 0);
                let mut vf2 = BTreeSet::new();
                let v_other = ir_eval_cond(condition, UNRELATED_KEY, env, functions, &mut vf2, 0);

                if v_key != TriBool::False {
                    let yes_guarded = guarded_by_key || v_other == TriBool::False;
                    simulate_ir_stmts_for_key(
                        yes,
                        test_key,
                        env,
                        actions,
                        functions,
                        yes_guarded,
                        guarded_out,
                        any_out,
                        depth + 1,
                    );
                }
                if v_key != TriBool::True {
                    let no_guarded = guarded_by_key || v_other == TriBool::True;
                    simulate_ir_stmts_for_key(
                        no,
                        test_key,
                        env,
                        actions,
                        functions,
                        no_guarded,
                        guarded_out,
                        any_out,
                        depth + 1,
                    );
                }
            }
            ir::Statement::For { body, .. } => {
                simulate_ir_stmts_for_key(
                    body,
                    test_key,
                    env,
                    actions,
                    functions,
                    guarded_by_key,
                    guarded_out,
                    any_out,
                    depth + 1,
                );
            }
            ir::Statement::Match { arms, .. } => {
                for arm in arms {
                    simulate_ir_stmts_for_key(
                        &arm.body,
                        test_key,
                        env,
                        actions,
                        functions,
                        guarded_by_key,
                        guarded_out,
                        any_out,
                        depth + 1,
                    );
                }
            }
            other => {
                let mut visited = BTreeSet::new();
                ir_record_stmt_effect(other, actions, &mut visited, any_out, 0);
                if guarded_by_key {
                    let mut visited2 = BTreeSet::new();
                    ir_record_stmt_effect(other, actions, &mut visited2, guarded_out, 0);
                }
            }
        }
    }
}

pub(crate) fn ir_key_handler_summary(
    events: &BTreeMap<String, ir::Event>,
    actions: &[ir::Action],
    functions: &[ir::Function],
) -> KeyHandlerSummary {
    let mut summary = KeyHandlerSummary::default();
    for key_ev in ["keydown", "textkeydown"] {
        let Some(ev) = events.get(key_ev) else {
            continue;
        };
        summary.present = true;
        let Some(action) = actions.iter().find(|a| a.name == ev.action) else {
            continue;
        };
        let eval_for = |test_key: &str, out: &mut ActionEffects, any_out: &mut ActionEffects| {
            let mut env = BTreeMap::new();
            let empty_env = BTreeMap::new();
            for (param, arg) in action.parameters.iter().zip(&ev.arguments) {
                let mut vf = BTreeSet::new();
                let v = ir_eval_key_val(arg, test_key, &empty_env, functions, &mut vf, 0);
                env.insert(param.name.clone(), v);
            }
            simulate_ir_stmts_for_key(
                &action.body,
                test_key,
                &env,
                actions,
                functions,
                false,
                out,
                any_out,
                0,
            );
        };

        eval_for("Enter", &mut summary.enter, &mut summary.any_effects);
        eval_for(" ", &mut summary.space, &mut summary.any_effects);
        for nav in [
            "ArrowDown",
            "ArrowUp",
            "ArrowLeft",
            "ArrowRight",
            "Home",
            "End",
        ] {
            eval_for(nav, &mut summary.arrows, &mut summary.any_effects);
        }
    }
    summary
}

pub(crate) fn collect_ir_composite_controllers(
    nodes: &[ir::Node],
    scope_path: &[usize],
    actions: &[ir::Action],
    functions: &[ir::Function],
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
) -> CompositeControllers {
    let mut out = CompositeControllers::default();
    collect_ir_composite_controllers_into(
        nodes,
        scope_path,
        actions,
        functions,
        expr_ref_key_ir,
        &mut out,
    );
    out
}

fn collect_ir_composite_controllers_into(
    nodes: &[ir::Node],
    scope_path: &[usize],
    actions: &[ir::Action],
    functions: &[ir::Function],
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
    out: &mut CompositeControllers,
) {
    for node in nodes {
        match node {
            ir::Node::Element {
                tag,
                attributes,
                events,
                dynamic,
                children,
                ..
            } => {
                let attrs_ref: BTreeMap<&str, &str> = attributes
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                let focusable = wodget_dom_vocab::is_interactive_html_tag(tag)
                    || ir_has_reachable_focus(&attrs_ref, dynamic);
                if focusable && let Some(ad_expr) = dynamic.get("aria-activedescendant") {
                    let ad_deps = ir_expr_state_deps(ad_expr);
                    let keys = ir_key_handler_summary(events, actions, functions);
                    let moves_ad =
                        !ad_deps.is_empty() && !ad_deps.is_disjoint(&keys.arrows.written_states);
                    if moves_ad {
                        if let Some(ctrl_id) = attributes.get("aria-controls") {
                            for id in ctrl_id.split_whitespace() {
                                if !id.is_empty() {
                                    out.static_control_ids
                                        .entry(id.to_owned())
                                        .and_modify(|e| e.merge(&keys))
                                        .or_insert_with(|| keys.clone());
                                }
                            }
                        }
                        if let Some(expr) = dynamic.get("aria-controls")
                            && let Some(key) = expr_ref_key_ir(expr, scope_path)
                        {
                            out.dynamic_control_refs
                                .entry(key)
                                .and_modify(|e| e.merge(&keys))
                                .or_insert_with(|| keys.clone());
                        }
                    }
                }
                collect_ir_composite_controllers_into(
                    children,
                    scope_path,
                    actions,
                    functions,
                    expr_ref_key_ir,
                    out,
                );
            }
            ir::Node::Fragment { children, .. } => {
                collect_ir_composite_controllers_into(
                    children,
                    scope_path,
                    actions,
                    functions,
                    expr_ref_key_ir,
                    out,
                );
            }
            ir::Node::Scope {
                instance,
                reference_aliases,
                children,
                ..
            } => {
                let mut child_scope = scope_path.to_vec();
                child_scope.push(instance.0);
                let child = collect_ir_composite_controllers(
                    children,
                    &child_scope,
                    actions,
                    functions,
                    expr_ref_key_ir,
                );
                for (k, v) in &child.static_control_ids {
                    out.static_control_ids
                        .entry(k.clone())
                        .and_modify(|e| e.merge(v))
                        .or_insert_with(|| v.clone());
                }
                for alias in reference_aliases {
                    if let (Some(exp_k), Some(cons_k)) = (
                        expr_ref_key_ir(&alias.exported, &child_scope),
                        expr_ref_key_ir(&alias.consumer, scope_path),
                    ) && let Some(v) = child.dynamic_control_refs.get(&exp_k)
                    {
                        out.dynamic_control_refs
                            .entry(cons_k)
                            .and_modify(|e| e.merge(v))
                            .or_insert_with(|| v.clone());
                    }
                }
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => collect_ir_composite_controllers_into(
                    yes,
                    scope_path,
                    actions,
                    functions,
                    expr_ref_key_ir,
                    out,
                ),
                Some(false) => collect_ir_composite_controllers_into(
                    no,
                    scope_path,
                    actions,
                    functions,
                    expr_ref_key_ir,
                    out,
                ),
                None => {
                    let both = collect_ir_composite_controllers(
                        yes,
                        scope_path,
                        actions,
                        functions,
                        expr_ref_key_ir,
                    )
                    .intersect_with(&collect_ir_composite_controllers(
                        no,
                        scope_path,
                        actions,
                        functions,
                        expr_ref_key_ir,
                    ));
                    for (k, v) in both.static_control_ids {
                        out.static_control_ids
                            .entry(k)
                            .and_modify(|e| e.merge(&v))
                            .or_insert(v);
                    }
                    for (k, v) in both.dynamic_control_refs {
                        out.dynamic_control_refs
                            .entry(k)
                            .and_modify(|e| e.merge(&v))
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn ir_composite_ancestor(
    tag: &str,
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    events: &BTreeMap<String, ir::Event>,
    scope_path: &[usize],
    actions: &[ir::Action],
    functions: &[ir::Function],
    controllers: &CompositeControllers,
    expr_ref_key_ir: &dyn Fn(&ir::Expr, &[usize]) -> Option<String>,
) -> Option<CompositeAncestor> {
    let role = attrs.get("role").copied()?;
    if !is_composite_container_role(role) {
        return None;
    }
    let mut keys = ir_key_handler_summary(events, actions, functions);
    let managed_roving_focus = keys.arrows.moves_dom_focus;
    let focusable =
        wodget_dom_vocab::is_interactive_html_tag(tag) || ir_has_reachable_focus(attrs, dynamic);
    let own_activedescendant = focusable
        && dynamic.get("aria-activedescendant").is_some_and(|ad_expr| {
            let ad_deps = ir_expr_state_deps(ad_expr);
            !ad_deps.is_empty() && !ad_deps.is_disjoint(&keys.arrows.written_states)
        });
    let mut ext_activedescendant = false;
    if let Some(id) = attrs.get("id")
        && let Some(ctrl_keys) = controllers.static_control_ids.get(*id)
    {
        ext_activedescendant = true;
        keys.merge(ctrl_keys);
    }
    if let Some(ref_key) = dynamic
        .get("ref")
        .and_then(|e| expr_ref_key_ir(e, scope_path))
        && let Some(ctrl_keys) = controllers.dynamic_control_refs.get(&ref_key)
    {
        ext_activedescendant = true;
        keys.merge(ctrl_keys);
    }
    Some(CompositeAncestor {
        role: role.to_owned(),
        managed_roving_focus,
        managed_activedescendant: own_activedescendant || ext_activedescendant,
        container_keys: keys,
    })
}

// ============================================================================
// AST key-source, polarity, and effect evaluation
// ============================================================================

fn ast_expr_names(expr: &ast::Expr, out: &mut BTreeSet<String>, depth: usize) {
    if depth > 24 {
        return;
    }
    match &expr.kind {
        ast::ExprKind::Name(n) => {
            out.insert(n.clone());
        }
        ast::ExprKind::Binary(_, a, b) | ast::ExprKind::Index(a, b) => {
            ast_expr_names(a, out, depth + 1);
            ast_expr_names(b, out, depth + 1);
        }
        ast::ExprKind::Unary(_, a) | ast::ExprKind::Field(a, _) => {
            ast_expr_names(a, out, depth + 1);
        }
        ast::ExprKind::If(c, y, n) => {
            ast_expr_names(c, out, depth + 1);
            ast_expr_names(y, out, depth + 1);
            ast_expr_names(n, out, depth + 1);
        }
        ast::ExprKind::Match { value, arms } => {
            ast_expr_names(value, out, depth + 1);
            for arm in arms {
                ast_expr_names(&arm.body, out, depth + 1);
            }
        }
        ast::ExprKind::Call(_, args) | ast::ExprKind::List(args) => {
            for a in args {
                ast_expr_names(a, out, depth + 1);
            }
        }
        ast::ExprKind::Record(_, fields) | ast::ExprKind::Patch(_, fields) => {
            for (_, v) in fields {
                ast_expr_names(v, out, depth + 1);
            }
        }
        ast::ExprKind::Variant { value: Some(v), .. } => {
            ast_expr_names(v, out, depth + 1);
        }
        ast::ExprKind::AssociatedCall { arguments, .. } => {
            for a in arguments {
                ast_expr_names(a, out, depth + 1);
            }
        }
        ast::ExprKind::Transform { items, body, .. } => {
            ast_expr_names(items, out, depth + 1);
            ast_expr_names(body, out, depth + 1);
        }
        ast::ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            ast_expr_names(items, out, depth + 1);
            ast_expr_names(initial, out, depth + 1);
            ast_expr_names(body, out, depth + 1);
        }
        ast::ExprKind::PairTransform {
            items, other, body, ..
        } => {
            ast_expr_names(items, out, depth + 1);
            if let Some(o) = other {
                ast_expr_names(o, out, depth + 1);
            }
            ast_expr_names(body, out, depth + 1);
        }
        _ => {}
    }
}

fn ast_expr_has_ref(expr: &ast::Expr, declared_refs: &BTreeSet<String>, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    match &expr.kind {
        ast::ExprKind::Name(n) => declared_refs.contains(n),
        ast::ExprKind::Index(base, _) => ast_expr_has_ref(base, declared_refs, depth + 1),
        ast::ExprKind::Record(ty_name, fields) => {
            ty_name == "FocusInput"
                || fields
                    .iter()
                    .any(|(_, v)| ast_expr_has_ref(v, declared_refs, depth + 1))
        }
        ast::ExprKind::If(_, y, n) => {
            ast_expr_has_ref(y, declared_refs, depth + 1)
                || ast_expr_has_ref(n, declared_refs, depth + 1)
        }
        ast::ExprKind::Match { arms, .. } => arms
            .iter()
            .any(|arm| ast_expr_has_ref(&arm.body, declared_refs, depth + 1)),
        ast::ExprKind::List(args) | ast::ExprKind::Call(_, args) => args
            .iter()
            .any(|a| ast_expr_has_ref(a, declared_refs, depth + 1)),
        ast::ExprKind::Field(inner, _) | ast::ExprKind::Unary(_, inner) => {
            ast_expr_has_ref(inner, declared_refs, depth + 1)
        }
        _ => false,
    }
}

fn ast_eval_key_val(
    expr: &ast::Expr,
    test_key: &str,
    event_kind: &str,
    env: &BTreeMap<String, KeyVal>,
    functions: &[ast::Function],
    visited_fns: &mut BTreeSet<String>,
    depth: usize,
) -> KeyVal {
    if depth > 20 {
        return KeyVal::Unknown;
    }
    match &expr.kind {
        ast::ExprKind::Name(name) => {
            if let Some(&v) = env.get(name) {
                v
            } else if name == "event" {
                match event_kind {
                    "keydown" => KeyVal::KeyEvent,
                    "textkeydown" => KeyVal::TextKeyEvent,
                    _ => KeyVal::Unknown,
                }
            } else {
                KeyVal::Unknown
            }
        }
        ast::ExprKind::Field(base, field) if field == "key" => {
            match ast_eval_key_val(
                base,
                test_key,
                event_kind,
                env,
                functions,
                visited_fns,
                depth + 1,
            ) {
                KeyVal::KeyEvent => KeyVal::KeyText,
                KeyVal::TextKeyEvent => KeyVal::KeyEvent,
                _ => KeyVal::Unknown,
            }
        }
        ast::ExprKind::Literal(Value::Bool(b)) => {
            KeyVal::Bool(if *b { TriBool::True } else { TriBool::False })
        }
        ast::ExprKind::Binary(op, lhs, rhs) => match op {
            ast::BinaryOp::Equal | ast::BinaryOp::NotEqual => {
                let lhs_v = ast_eval_key_val(
                    lhs,
                    test_key,
                    event_kind,
                    env,
                    functions,
                    visited_fns,
                    depth + 1,
                );
                let rhs_v = ast_eval_key_val(
                    rhs,
                    test_key,
                    event_kind,
                    env,
                    functions,
                    visited_fns,
                    depth + 1,
                );
                let eq = match (lhs_v, &lhs.kind, rhs_v, &rhs.kind) {
                    (KeyVal::KeyText, _, _, ast::ExprKind::Literal(Value::Text(lit)))
                    | (_, ast::ExprKind::Literal(Value::Text(lit)), KeyVal::KeyText, _) => {
                        Some(test_key == lit.as_str())
                    }
                    _ => None,
                };
                match eq {
                    Some(is_eq) => {
                        let matched = if matches!(op, ast::BinaryOp::Equal) {
                            is_eq
                        } else {
                            !is_eq
                        };
                        KeyVal::Bool(if matched {
                            TriBool::True
                        } else {
                            TriBool::False
                        })
                    }
                    None => KeyVal::Unknown,
                }
            }
            ast::BinaryOp::And => {
                let l = ast_eval_cond(
                    lhs,
                    test_key,
                    event_kind,
                    env,
                    functions,
                    visited_fns,
                    depth + 1,
                );
                let r = ast_eval_cond(
                    rhs,
                    test_key,
                    event_kind,
                    env,
                    functions,
                    visited_fns,
                    depth + 1,
                );
                KeyVal::Bool(l.and(r))
            }
            ast::BinaryOp::Or => {
                let l = ast_eval_cond(
                    lhs,
                    test_key,
                    event_kind,
                    env,
                    functions,
                    visited_fns,
                    depth + 1,
                );
                let r = ast_eval_cond(
                    rhs,
                    test_key,
                    event_kind,
                    env,
                    functions,
                    visited_fns,
                    depth + 1,
                );
                KeyVal::Bool(l.or(r))
            }
            _ => KeyVal::Unknown,
        },
        ast::ExprKind::Unary(ast::UnaryOp::Not, inner) => {
            let v = ast_eval_cond(
                inner,
                test_key,
                event_kind,
                env,
                functions,
                visited_fns,
                depth + 1,
            );
            KeyVal::Bool(v.not())
        }
        ast::ExprKind::If(cond, yes, no) => match ast_eval_cond(
            cond,
            test_key,
            event_kind,
            env,
            functions,
            visited_fns,
            depth + 1,
        ) {
            TriBool::True => ast_eval_key_val(
                yes,
                test_key,
                event_kind,
                env,
                functions,
                visited_fns,
                depth + 1,
            ),
            TriBool::False => ast_eval_key_val(
                no,
                test_key,
                event_kind,
                env,
                functions,
                visited_fns,
                depth + 1,
            ),
            TriBool::Unknown => {
                let y = ast_eval_key_val(
                    yes,
                    test_key,
                    event_kind,
                    env,
                    functions,
                    visited_fns,
                    depth + 1,
                );
                let n = ast_eval_key_val(
                    no,
                    test_key,
                    event_kind,
                    env,
                    functions,
                    visited_fns,
                    depth + 1,
                );
                match (y, n) {
                    (KeyVal::Bool(a), KeyVal::Bool(b)) => KeyVal::Bool(a.join(b)),
                    (a, b) if a == b => a,
                    _ => KeyVal::Unknown,
                }
            }
        },
        ast::ExprKind::Call(name, arguments) => {
            if !visited_fns.insert(name.clone()) {
                return KeyVal::Unknown;
            }
            let result = if let Some(func) = functions.iter().find(|f| f.name == *name) {
                let mut callee_env = BTreeMap::new();
                for (param, arg) in func.parameters.iter().zip(arguments) {
                    let v = ast_eval_key_val(
                        arg,
                        test_key,
                        event_kind,
                        env,
                        functions,
                        visited_fns,
                        depth + 1,
                    );
                    callee_env.insert(param.name.clone(), v);
                }
                ast_eval_key_val(
                    &func.body,
                    test_key,
                    event_kind,
                    &callee_env,
                    functions,
                    visited_fns,
                    depth + 1,
                )
            } else {
                KeyVal::Unknown
            };
            visited_fns.remove(name);
            result
        }
        _ => KeyVal::Unknown,
    }
}

fn ast_eval_cond(
    expr: &ast::Expr,
    test_key: &str,
    event_kind: &str,
    env: &BTreeMap<String, KeyVal>,
    functions: &[ast::Function],
    visited_fns: &mut BTreeSet<String>,
    depth: usize,
) -> TriBool {
    match ast_eval_key_val(
        expr,
        test_key,
        event_kind,
        env,
        functions,
        visited_fns,
        depth,
    ) {
        KeyVal::Bool(b) => b,
        _ => TriBool::Unknown,
    }
}

fn ast_record_stmt_effect(
    stmt: &ast::Statement,
    declared_refs: &BTreeSet<String>,
    out: &mut ActionEffects,
) {
    match stmt {
        ast::Statement::Set { path, .. } | ast::Statement::Update { path, .. } => {
            out.has_any_effect = true;
            if let Some(root) = path.first() {
                out.written_states.insert(root.clone());
            }
        }
        ast::Statement::Emit {
            event, argument, ..
        } => {
            out.has_any_effect = true;
            out.emitted_events.insert(event.clone());
            if event == "focus_requested" || ast_expr_has_ref(argument, declared_refs, 0) {
                out.moves_dom_focus = true;
            }
        }
        ast::Statement::Deliver {
            target,
            argument,
            arguments,
            ..
        } => {
            out.has_any_effect = true;
            if let Some(t) = target {
                out.emitted_events.insert(t.clone());
            }
            if ast_expr_has_ref(argument, declared_refs, 0)
                || arguments
                    .iter()
                    .any(|a| ast_expr_has_ref(a, declared_refs, 0))
            {
                out.moves_dom_focus = true;
            }
        }
        ast::Statement::Invoke {
            capability,
            argument,
            ..
        }
        | ast::Statement::Await {
            capability,
            argument,
            ..
        } => {
            out.has_any_effect = true;
            out.invoked_ops.insert(capability.clone());
            if ast_expr_has_ref(argument, declared_refs, 0) {
                out.moves_dom_focus = true;
            }
        }
        ast::Statement::InvokeUpdate { capability, .. } => {
            out.has_any_effect = true;
            out.invoked_ops.insert(capability.clone());
        }
        ast::Statement::ResourceCommand { command, name, .. } => {
            out.has_any_effect = true;
            out.resource_ops.insert(format!("{command}:{name}"));
        }
        ast::Statement::Invalidate { query, .. } => {
            out.has_any_effect = true;
            out.resource_ops.insert(format!("invalidate:{query}"));
        }
        ast::Statement::Refresh(name, _) => {
            out.has_any_effect = true;
            out.resource_ops.insert(format!("refresh:{name}"));
        }
        ast::Statement::Cancel(name, _) | ast::Statement::CancelAction(name, _) => {
            out.has_any_effect = true;
            out.resource_ops.insert(format!("cancel:{name}"));
        }
        ast::Statement::For { .. } | ast::Statement::If { .. } | ast::Statement::Match { .. } => {}
    }
}

fn collect_ast_action_effects_stmts(
    stmts: &[ast::Statement],
    declared_refs: &BTreeSet<String>,
    out: &mut ActionEffects,
    depth: usize,
) {
    if depth > 20 {
        return;
    }
    for stmt in stmts {
        match stmt {
            ast::Statement::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => {
                    collect_ast_action_effects_stmts(yes, declared_refs, out, depth + 1);
                }
                Some(false) => {
                    collect_ast_action_effects_stmts(no, declared_refs, out, depth + 1);
                }
                None => {
                    collect_ast_action_effects_stmts(yes, declared_refs, out, depth + 1);
                    collect_ast_action_effects_stmts(no, declared_refs, out, depth + 1);
                }
            },
            ast::Statement::For { body, .. } => {
                collect_ast_action_effects_stmts(body, declared_refs, out, depth + 1);
            }
            ast::Statement::Match { arms, .. } => {
                for arm in arms {
                    collect_ast_action_effects_stmts(&arm.body, declared_refs, out, depth + 1);
                }
            }
            other => ast_record_stmt_effect(other, declared_refs, out),
        }
    }
}

pub(crate) fn ast_click_effects(
    click_action: Option<&str>,
    actions: &[ast::Action],
    declared_refs: &BTreeSet<String>,
) -> ActionEffects {
    let mut out = ActionEffects::default();
    if let Some(name) = click_action
        && let Some(action) = actions.iter().find(|a| a.name == name)
    {
        collect_ast_action_effects_stmts(&action.body, declared_refs, &mut out, 0);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn simulate_ast_stmts_for_key(
    stmts: &[ast::Statement],
    test_key: &str,
    event_kind: &str,
    env: &BTreeMap<String, KeyVal>,
    functions: &[ast::Function],
    declared_refs: &BTreeSet<String>,
    guarded_by_key: bool,
    guarded_out: &mut ActionEffects,
    any_out: &mut ActionEffects,
    depth: usize,
) {
    if depth > 24 {
        return;
    }
    for stmt in stmts {
        match stmt {
            ast::Statement::If {
                condition, yes, no, ..
            } => {
                let mut vf1 = BTreeSet::new();
                let v_key =
                    ast_eval_cond(condition, test_key, event_kind, env, functions, &mut vf1, 0);
                let mut vf2 = BTreeSet::new();
                let v_other = ast_eval_cond(
                    condition,
                    UNRELATED_KEY,
                    event_kind,
                    env,
                    functions,
                    &mut vf2,
                    0,
                );

                if v_key != TriBool::False {
                    let yes_guarded = guarded_by_key || v_other == TriBool::False;
                    simulate_ast_stmts_for_key(
                        yes,
                        test_key,
                        event_kind,
                        env,
                        functions,
                        declared_refs,
                        yes_guarded,
                        guarded_out,
                        any_out,
                        depth + 1,
                    );
                }
                if v_key != TriBool::True {
                    let no_guarded = guarded_by_key || v_other == TriBool::True;
                    simulate_ast_stmts_for_key(
                        no,
                        test_key,
                        event_kind,
                        env,
                        functions,
                        declared_refs,
                        no_guarded,
                        guarded_out,
                        any_out,
                        depth + 1,
                    );
                }
            }
            ast::Statement::For { body, .. } => {
                simulate_ast_stmts_for_key(
                    body,
                    test_key,
                    event_kind,
                    env,
                    functions,
                    declared_refs,
                    guarded_by_key,
                    guarded_out,
                    any_out,
                    depth + 1,
                );
            }
            ast::Statement::Match { arms, .. } => {
                for arm in arms {
                    simulate_ast_stmts_for_key(
                        &arm.body,
                        test_key,
                        event_kind,
                        env,
                        functions,
                        declared_refs,
                        guarded_by_key,
                        guarded_out,
                        any_out,
                        depth + 1,
                    );
                }
            }
            other => {
                ast_record_stmt_effect(other, declared_refs, any_out);
                if guarded_by_key {
                    ast_record_stmt_effect(other, declared_refs, guarded_out);
                }
            }
        }
    }
}

pub(crate) fn ast_key_handler_summary(
    key_events: &[(&str, &str, &[ast::Expr])],
    actions: &[ast::Action],
    functions: &[ast::Function],
    declared_refs: &BTreeSet<String>,
) -> KeyHandlerSummary {
    let mut summary = KeyHandlerSummary::default();
    for &(event_kind, action_name, args) in key_events {
        summary.present = true;
        let Some(action) = actions.iter().find(|a| a.name == action_name) else {
            continue;
        };
        let eval_for = |test_key: &str, out: &mut ActionEffects, any_out: &mut ActionEffects| {
            let mut env = BTreeMap::new();
            let empty_env = BTreeMap::new();
            for (param, arg) in action.parameters.iter().zip(args) {
                let mut vf = BTreeSet::new();
                let v =
                    ast_eval_key_val(arg, test_key, event_kind, &empty_env, functions, &mut vf, 0);
                env.insert(param.name.clone(), v);
            }
            simulate_ast_stmts_for_key(
                &action.body,
                test_key,
                event_kind,
                &env,
                functions,
                declared_refs,
                false,
                out,
                any_out,
                0,
            );
        };

        eval_for("Enter", &mut summary.enter, &mut summary.any_effects);
        eval_for(" ", &mut summary.space, &mut summary.any_effects);
        for nav in [
            "ArrowDown",
            "ArrowUp",
            "ArrowLeft",
            "ArrowRight",
            "Home",
            "End",
        ] {
            eval_for(nav, &mut summary.arrows, &mut summary.any_effects);
        }
    }
    summary
}

pub(crate) fn collect_ast_composite_controllers(
    nodes: &[ast::Node],
    actions: &[ast::Action],
    functions: &[ast::Function],
    declared_refs: &BTreeSet<String>,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
) -> CompositeControllers {
    let mut out = CompositeControllers::default();
    collect_ast_composite_controllers_into(
        nodes,
        actions,
        functions,
        declared_refs,
        expr_ref_key_ast,
        &mut out,
    );
    out
}

fn collect_ast_composite_controllers_into(
    nodes: &[ast::Node],
    actions: &[ast::Action],
    functions: &[ast::Function],
    declared_refs: &BTreeSet<String>,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
    out: &mut CompositeControllers,
) {
    for node in nodes {
        match node {
            ast::Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                let mut attrs_ref: BTreeMap<&str, &str> = BTreeMap::new();
                let mut dyn_ref: BTreeMap<&str, &ast::Expr> = BTreeMap::new();
                let mut key_events: Vec<(&str, &str, &[ast::Expr])> = Vec::new();
                for attr in attributes {
                    match attr {
                        ast::Attribute::Static { name, value, .. } => {
                            attrs_ref.insert(name.as_str(), value.as_str());
                        }
                        ast::Attribute::Dynamic { name, value, .. } => {
                            dyn_ref.insert(name.as_str(), value);
                        }
                        ast::Attribute::Event {
                            event,
                            action,
                            arguments,
                            ..
                        } if event == "keydown" || event == "textkeydown" => {
                            key_events.push((
                                event.as_str(),
                                action.as_str(),
                                arguments.as_slice(),
                            ));
                        }
                        _ => {}
                    }
                }
                let focusable = wodget_dom_vocab::is_interactive_html_tag(tag)
                    || ast_has_reachable_focus(&attrs_ref, &dyn_ref);
                if focusable && let Some(&ad_expr) = dyn_ref.get("aria-activedescendant") {
                    let mut ad_names = BTreeSet::new();
                    ast_expr_names(ad_expr, &mut ad_names, 0);
                    let keys =
                        ast_key_handler_summary(&key_events, actions, functions, declared_refs);
                    let moves_ad =
                        !ad_names.is_empty() && !ad_names.is_disjoint(&keys.arrows.written_states);
                    if moves_ad {
                        if let Some(&ctrl_id) = attrs_ref.get("aria-controls") {
                            for id in ctrl_id.split_whitespace() {
                                if !id.is_empty() {
                                    out.static_control_ids
                                        .entry(id.to_owned())
                                        .and_modify(|e| e.merge(&keys))
                                        .or_insert_with(|| keys.clone());
                                }
                            }
                        }
                        if let Some(&expr) = dyn_ref.get("aria-controls")
                            && let Some(key) = expr_ref_key_ast(expr)
                        {
                            out.dynamic_control_refs
                                .entry(key)
                                .and_modify(|e| e.merge(&keys))
                                .or_insert_with(|| keys.clone());
                        }
                    }
                }
                if tag != "slot" {
                    collect_ast_composite_controllers_into(
                        children,
                        actions,
                        functions,
                        declared_refs,
                        expr_ref_key_ast,
                        out,
                    );
                }
            }
            ast::Node::Outlet { children, .. } => {
                collect_ast_composite_controllers_into(
                    children,
                    actions,
                    functions,
                    declared_refs,
                    expr_ref_key_ast,
                    out,
                );
            }
            ast::Node::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => {
                    collect_ast_composite_controllers_into(
                        yes,
                        actions,
                        functions,
                        declared_refs,
                        expr_ref_key_ast,
                        out,
                    );
                }
                Some(false) => {
                    collect_ast_composite_controllers_into(
                        no,
                        actions,
                        functions,
                        declared_refs,
                        expr_ref_key_ast,
                        out,
                    );
                }
                None => {
                    let both = collect_ast_composite_controllers(
                        yes,
                        actions,
                        functions,
                        declared_refs,
                        expr_ref_key_ast,
                    )
                    .intersect_with(&collect_ast_composite_controllers(
                        no,
                        actions,
                        functions,
                        declared_refs,
                        expr_ref_key_ast,
                    ));
                    for (k, v) in both.static_control_ids {
                        out.static_control_ids
                            .entry(k)
                            .and_modify(|e| e.merge(&v))
                            .or_insert(v);
                    }
                    for (k, v) in both.dynamic_control_refs {
                        out.dynamic_control_refs
                            .entry(k)
                            .and_modify(|e| e.merge(&v))
                            .or_insert(v);
                    }
                }
            },
            ast::Node::Each { .. } | ast::Node::Text { .. } => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ast_composite_ancestor(
    tag: &str,
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    key_events: &[(&str, &str, &[ast::Expr])],
    actions: &[ast::Action],
    functions: &[ast::Function],
    declared_refs: &BTreeSet<String>,
    controllers: &CompositeControllers,
    expr_ref_key_ast: &dyn Fn(&ast::Expr) -> Option<String>,
) -> Option<CompositeAncestor> {
    let role = attrs.get("role").copied()?;
    if !is_composite_container_role(role) {
        return None;
    }
    let mut keys = ast_key_handler_summary(key_events, actions, functions, declared_refs);
    let managed_roving_focus = keys.arrows.moves_dom_focus;
    let focusable =
        wodget_dom_vocab::is_interactive_html_tag(tag) || ast_has_reachable_focus(attrs, dynamic);
    let own_activedescendant = focusable
        && dynamic.get("aria-activedescendant").is_some_and(|ad_expr| {
            let mut ad_names = BTreeSet::new();
            ast_expr_names(ad_expr, &mut ad_names, 0);
            !ad_names.is_empty() && !ad_names.is_disjoint(&keys.arrows.written_states)
        });
    let mut ext_activedescendant = false;
    if let Some(id) = attrs.get("id")
        && let Some(ctrl_keys) = controllers.static_control_ids.get(*id)
    {
        ext_activedescendant = true;
        keys.merge(ctrl_keys);
    }
    if let Some(ref_key) = dynamic.get("ref").and_then(|e| expr_ref_key_ast(e))
        && let Some(ctrl_keys) = controllers.dynamic_control_refs.get(&ref_key)
    {
        ext_activedescendant = true;
        keys.merge(ctrl_keys);
    }
    Some(CompositeAncestor {
        role: role.to_owned(),
        managed_roving_focus,
        managed_activedescendant: own_activedescendant || ext_activedescendant,
        container_keys: keys,
    })
}

// ============================================================================
// Decision procedure for `A11Y_CLICKABLE_NON_INTERACTIVE`
// ============================================================================

pub(crate) struct ClickableVerdict {
    /// If `Some`, emit `A11Y_CLICKABLE_NON_INTERACTIVE` with this diagnostic message.
    pub error_message: Option<String>,
    /// True when a keyboard handler with effects exists but could not be statically
    /// proven equivalent/valid, so it should also remain visible in Tier 3 review.
    pub uncertain_review: bool,
}

pub(crate) fn evaluate_clickable_non_interactive(
    tag: &str,
    role: Option<&str>,
    reachable_focus: bool,
    click_effects: &ActionEffects,
    key_summary: &KeyHandlerSummary,
    composite_ancestors: &[CompositeAncestor],
) -> ClickableVerdict {
    let Some(role) = role else {
        return ClickableVerdict {
            error_message: Some(format!(
                "non-interactive <{tag}> handles on:click without native button/link semantics or an interactive ARIA role"
            )),
            uncertain_review: false,
        };
    };

    if is_composite_child_role(role) {
        let matching = composite_ancestors
            .iter()
            .rev()
            .find(|a| composite_container_matches_child(&a.role, role));
        let Some(anc) = matching else {
            return ClickableVerdict {
                error_message: Some(format!(
                    "non-interactive <{tag} role=\"{role}\"> handles on:click outside a keyboard-managed composite container"
                )),
                uncertain_review: key_summary.present && key_summary.any_effects.has_any_effect,
            };
        };

        let mut combined = anc.container_keys.clone();
        combined.merge(key_summary);
        let activation = combined.activation_effects();
        let activation_ok = anc.role == "tablist" || activation.matches_click(click_effects);

        if anc.managed_activedescendant && activation_ok {
            return ClickableVerdict {
                error_message: None,
                uncertain_review: false,
            };
        }

        let roving_focus_ok =
            reachable_focus && (anc.managed_roving_focus || combined.arrows.moves_dom_focus);
        if roving_focus_ok && activation_ok {
            return ClickableVerdict {
                error_message: None,
                uncertain_review: false,
            };
        }

        let reason = if !anc.managed_activedescendant && !roving_focus_ok {
            format!(
                "non-interactive <{tag} role=\"{role}\"> inside role=\"{}\" lacks verified focus movement (real DOM focus update via focus_requested/element_ref or dynamic aria-activedescendant update on Arrow keys)",
                anc.role
            )
        } else {
            format!(
                "non-interactive <{tag} role=\"{role}\"> inside role=\"{}\" lacks verified Enter/Space keyboard activation matching its on:click effect",
                anc.role
            )
        };
        return ClickableVerdict {
            error_message: Some(reason),
            uncertain_review: combined.present && combined.any_effects.has_any_effect,
        };
    }

    if !matches!(
        role,
        "button" | "link" | "checkbox" | "radio" | "switch" | "row"
    ) {
        return ClickableVerdict {
            error_message: Some(format!(
                "non-interactive <{tag} role=\"{role}\"> handles on:click without interactive widget semantics"
            )),
            uncertain_review: false,
        };
    }

    if !reachable_focus {
        return ClickableVerdict {
            error_message: Some(format!(
                "non-interactive <{tag} role=\"{role}\"> handles on:click without reachable keyboard focus (tabindex=\"0\")"
            )),
            uncertain_review: false,
        };
    }

    if !key_summary.present {
        return ClickableVerdict {
            error_message: Some(format!(
                "non-interactive <{tag} role=\"{role}\"> handles on:click without keyboard activation (missing on:keydown handler)"
            )),
            uncertain_review: false,
        };
    }

    let enter_ok = key_summary.enter.matches_click(click_effects);
    let space_ok = key_summary.space.matches_click(click_effects);
    let arrow_ok = key_summary.arrows.matches_click(click_effects);

    let activation_ok = match role {
        "button" => enter_ok && space_ok,
        "link" => enter_ok,
        "checkbox" | "switch" => space_ok,
        "radio" => space_ok || arrow_ok,
        "row" => enter_ok || space_ok || arrow_ok,
        _ => false,
    };

    if activation_ok {
        return ClickableVerdict {
            error_message: None,
            uncertain_review: false,
        };
    }

    let missing = match role {
        "button" => match (enter_ok, space_ok) {
            (false, false) => "Enter and Space",
            (false, true) => "Enter",
            (true, false) => "Space",
            (true, true) => unreachable!(),
        },
        "link" => "Enter",
        "checkbox" | "switch" => "Space",
        "radio" => "Space or Arrow",
        _ => "Enter, Space, or Arrow",
    };
    ClickableVerdict {
        error_message: Some(format!(
            "non-interactive <{tag} role=\"{role}\"> on:keydown handler does not verify positive {missing} key activation triggering an effect equivalent to on:click"
        )),
        uncertain_review: key_summary.any_effects.has_any_effect,
    }
}
