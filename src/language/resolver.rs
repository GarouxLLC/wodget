//! Name/type resolution and expression dependency construction.
use super::ir::*;
use crate::{Diagnostic, ast};
use std::collections::{BTreeMap, BTreeSet};

/// Independent owner allowances and optional whole-pass metadata limit. Abstract
/// body checks discard their ledger; concrete checking has a fresh ledger.
#[derive(Default)]
pub(crate) struct WorkBudget {
    pub collection_feature: bool,
    metadata: usize,
    composition: usize,
    origins: usize,
}
impl WorkBudget {
    pub(crate) fn merge_budget(&mut self, other: &Self) -> Result<(), Diagnostic> {
        self.collection_feature |= other.collection_feature;
        self.metadata = self.metadata.saturating_add(other.metadata);
        self.composition = self.composition.saturating_add(other.composition);
        self.origins = self.origins.saturating_add(other.origins);
        self.check_limits()
    }
    pub(crate) fn retain(&mut self, resolver: &Resolver<'_>) -> Result<(), Diagnostic> {
        self.collection_feature |= resolver.collection_feature;
        self.metadata = self.metadata.saturating_add(resolver.metadata_count);
        self.composition = self.composition.saturating_add(resolver.composition_work);
        self.origins = self.origins.saturating_add(resolver.origin_work());
        self.check_limits()
    }
    fn check_limits(&self) -> Result<(), Diagnostic> {
        let limit = crate::limits::metadata_total_work();
        if limit != 0 && self.metadata > limit {
            return Err(crate::check::err(
                "IR_SIZE",
                format!(
                    "resolution exceeds {limit} aggregate expression/dependency entries (metadata_total_work)"
                ),
            ));
        }
        if self.composition > crate::limits::composition_total_work() {
            return Err(crate::check::err(
                "UIX_SLOT",
                "composition exceeds 4000000 aggregate syntax/text units",
            ));
        }
        if self.origins > crate::limits::origin_total_work() {
            return Err(crate::check::err(
                "SOURCE_LIMIT",
                "resolution exceeds 16000000 aggregate origin entries",
            ));
        }
        Ok(())
    }
}
fn error(code: &str, message: impl Into<String>, span: ast::Span) -> Diagnostic {
    Diagnostic::new(code, message, span.line, span.column).at_span(span)
}

fn resolution_depth_error(span: ast::Span) -> Diagnostic {
    error(
        "IR_SIZE",
        format!(
            "combined expression/computation depth exceeds {} (resolution_depth)",
            crate::limits::resolution_depth()
        ),
        span,
    )
}

fn validate_decode_json_target(
    program: &ast::Program,
    ty: &ast::Type,
    span: ast::Span,
) -> Result<(), Diagnostic> {
    fn walk(
        program: &ast::Program,
        ty: &ast::Type,
        named: usize,
        depth: usize,
        visiting: &mut BTreeSet<String>,
        heights: &mut BTreeMap<String, (usize, usize)>,
        span: ast::Span,
    ) -> Result<(usize, usize), Diagnostic> {
        use ast::Type as T;
        if depth > crate::limits::schema_depth() || named > crate::limits::schema_named_depth() {
            return Err(error(
                "TYPE_CYCLE",
                "recursive/deep schemas are not supported",
                span,
            ));
        }
        let (h_named, h_total) = match ty {
            T::Text | T::Number | T::Bool | T::ElementRef(_) => (0, 0),
            T::Local(_) if program.local_type_span.is_some() => (0, 0),
            T::Local(_) => {
                return Err(error(
                    "TRANSFER_PROFILE",
                    "local type outside transfer analysis",
                    span,
                ));
            }
            T::Anchor => {
                return Err(error(
                    "TYPE",
                    "anchor is allowed only in view attributes, component props and scoped-slot parameters",
                    span,
                ));
            }
            T::Asset(_) => {
                if !program.native_profile {
                    return Err(error("UIX_PROFILE", "asset types require web-uix-1", span));
                }
                (0, 0)
            }
            T::Application(..) => {
                return Err(error(
                    "GENERIC",
                    "type application was not specialized",
                    span,
                ));
            }
            T::Abstract(..) if program.abstract_generics => (0, 0),
            T::Abstract(..) => {
                return Err(error(
                    "GENERIC",
                    "abstract type cannot cross the checked program boundary",
                    span,
                ));
            }
            T::Null | T::Never => {
                return Err(error(
                    "TYPE",
                    "inferred null/empty types cannot be declared",
                    span,
                ));
            }
            T::Option(inner) if matches!(inner.as_ref(), T::Option(_)) => {
                return Err(error(
                    "TYPE",
                    "nested options have no distinct representation; use a named record",
                    span,
                ));
            }
            T::List(inner)
            | T::Option(inner)
            | T::Outcome(inner)
            | T::Snapshot(inner)
            | T::QueryEntry(inner) => {
                let (hn, ht) = walk(program, inner, named, depth + 1, visiting, heights, span)?;
                (hn, ht + 1)
            }
            T::Patch(inner)
            | T::Form(inner)
            | T::Submission(inner)
            | T::Issue(inner)
            | T::Flags(inner) => {
                if !matches!(inner.as_ref(), T::Record(n) if program.records.iter().any(|r| &r.name == n))
                {
                    return Err(error(
                        "TYPE",
                        "patch requires a declared closed editable record",
                        span,
                    ));
                }
                let (hn, ht) = walk(program, inner, named, depth + 1, visiting, heights, span)?;
                (hn, ht + 1)
            }
            T::Record(name) => {
                if crate::values::scalar(program, ty).is_some()
                    || super::builtins::record_for(program, name).is_some()
                    || super::formatting::variants(program, name).is_some()
                {
                    (0, 0)
                } else if let Some(&cached) = heights.get(name.as_str()) {
                    cached
                } else if !visiting.insert(name.clone()) {
                    return Err(error(
                        "TYPE_CYCLE",
                        "recursive schemas are not supported",
                        span,
                    ));
                } else {
                    let mut h = (0usize, 0usize);
                    if let Some(u) = program.unions.iter().find(|u| u.name == *name) {
                        for (_, payload) in &u.variants {
                            if let Some(t) = payload {
                                let (hn, ht) = walk(
                                    program,
                                    t,
                                    named + 1,
                                    depth + 1,
                                    visiting,
                                    heights,
                                    span,
                                )?;
                                h.0 = h.0.max(hn);
                                h.1 = h.1.max(ht);
                            }
                        }
                    } else if let Some(r) = program.records.iter().find(|r| r.name == *name) {
                        for f in &r.fields {
                            let (hn, ht) = walk(
                                program,
                                &f.ty,
                                named + 1,
                                depth + 1,
                                visiting,
                                heights,
                                span,
                            )?;
                            h.0 = h.0.max(hn);
                            h.1 = h.1.max(ht);
                        }
                    } else {
                        visiting.remove(name.as_str());
                        return Err(error("UNKNOWN_TYPE", name, span));
                    }
                    visiting.remove(name.as_str());
                    h.0 += 1;
                    h.1 += 1;
                    heights.insert(name.clone(), h);
                    h
                }
            }
        };
        if named + h_named > crate::limits::schema_named_depth()
            || depth + h_total > crate::limits::schema_depth()
        {
            return Err(error(
                "TYPE_CYCLE",
                "recursive/deep schemas are not supported",
                span,
            ));
        }
        Ok((h_named, h_total))
    }
    let mut visiting = BTreeSet::new();
    let mut heights = BTreeMap::new();
    walk(program, ty, 0, 0, &mut visiting, &mut heights, span).map(|_| ())
}

pub(crate) fn is_json_wire_type(
    program: &ast::Program,
    ty: &ast::Type,
    allow_top_option: bool,
) -> bool {
    fn walk(
        program: &ast::Program,
        ty: &ast::Type,
        allow_option: bool,
        visiting: &mut BTreeSet<String>,
        memo: &mut BTreeMap<String, bool>,
    ) -> bool {
        use ast::Type as T;
        match ty {
            T::Text | T::Number | T::Bool => true,
            T::Abstract(_, constraint) if program.abstract_generics => matches!(
                constraint,
                ast::Constraint::Wire | ast::Constraint::Key | ast::Constraint::Ordered
            ),
            T::List(inner) => walk(program, inner, true, visiting, memo),
            T::Option(inner) => {
                allow_option
                    && !matches!(inner.as_ref(), T::Option(_))
                    && walk(program, inner, false, visiting, memo)
            }
            T::Patch(inner) => {
                matches!(inner.as_ref(), T::Record(n) if program.records.iter().any(|r| &r.name == n))
                    && walk(program, inner, true, visiting, memo)
            }
            T::Record(name) => {
                if crate::values::scalar(program, ty).is_some() {
                    return !(program.native_profile
                        && !program.scalars.contains_key(name)
                        && matches!(name.as_str(), "Zone" | "CurrencyCode"));
                }
                if let Some(&cached) = memo.get(name.as_str()) {
                    return cached;
                }
                if !visiting.insert(name.clone()) {
                    return false;
                }
                let valid = if let Some(variants) = super::builtins::variants(program, ty) {
                    variants.iter().all(|(_, payload)| {
                        payload
                            .as_ref()
                            .is_none_or(|p| walk(program, p, true, visiting, memo))
                    })
                } else if let Some(record) = program.records.iter().find(|r| r.name == *name) {
                    record
                        .fields
                        .iter()
                        .all(|f| walk(program, &f.ty, true, visiting, memo))
                } else if let Some(record) = super::builtins::record_for(program, name) {
                    record
                        .fields
                        .iter()
                        .all(|f| walk(program, &f.ty, true, visiting, memo))
                } else {
                    false
                };
                visiting.remove(name.as_str());
                memo.insert(name.clone(), valid);
                valid
            }
            T::Local(_)
            | T::Anchor
            | T::ElementRef(_)
            | T::Asset(_)
            | T::Form(_)
            | T::Submission(_)
            | T::Issue(_)
            | T::Flags(_)
            | T::Outcome(_)
            | T::Snapshot(_)
            | T::QueryEntry(_)
            | T::Null
            | T::Never
            | T::Application(_)
            | T::Abstract(_, _) => false,
        }
    }
    let mut visiting = BTreeSet::new();
    let mut memo = BTreeMap::new();
    walk(program, ty, allow_top_option, &mut visiting, &mut memo)
}

pub(crate) fn type_contains_ref_or_anchor(program: &ast::Program, ty: &ast::Type) -> bool {
    fn walk<'a>(
        program: &'a ast::Program,
        ty: &'a ast::Type,
        seen: &mut BTreeSet<&'a str>,
    ) -> bool {
        use ast::Type as T;
        match ty {
            T::ElementRef(_) | T::Anchor | T::Abstract(..) | T::Application(_) => true,
            T::List(inner)
            | T::Option(inner)
            | T::Patch(inner)
            | T::Outcome(inner)
            | T::Form(inner)
            | T::Submission(inner)
            | T::Issue(inner)
            | T::Flags(inner)
            | T::Snapshot(inner)
            | T::QueryEntry(inner) => walk(program, inner, seen),
            T::Record(name) => {
                seen.insert(name)
                    && (program
                        .records
                        .iter()
                        .find(|r| r.name == *name)
                        .is_some_and(|r| r.fields.iter().any(|f| walk(program, &f.ty, seen)))
                        || program
                            .unions
                            .iter()
                            .find(|u| u.name == *name)
                            .is_some_and(|u| {
                                u.variants.iter().any(|(_, t)| {
                                    t.as_ref().is_some_and(|t| walk(program, t, seen))
                                })
                            }))
            }
            _ => false,
        }
    }
    let mut seen = BTreeSet::new();
    walk(program, ty, &mut seen)
}

pub(crate) fn type_contains_formatting_option(program: &ast::Program, ty: &ast::Type) -> bool {
    fn walk<'a>(
        program: &'a ast::Program,
        ty: &'a ast::Type,
        seen: &mut BTreeSet<&'a str>,
    ) -> bool {
        use ast::Type as T;
        match ty {
            T::List(inner)
            | T::Option(inner)
            | T::Patch(inner)
            | T::Outcome(inner)
            | T::Form(inner)
            | T::Submission(inner)
            | T::Issue(inner)
            | T::Flags(inner)
            | T::Snapshot(inner)
            | T::QueryEntry(inner) => walk(program, inner, seen),
            T::Record(name) => {
                super::formatting::type_name(name)
                    || (seen.insert(name)
                        && (program
                            .records
                            .iter()
                            .find(|r| r.name == *name)
                            .is_some_and(|r| r.fields.iter().any(|f| walk(program, &f.ty, seen)))
                            || program
                                .unions
                                .iter()
                                .find(|u| u.name == *name)
                                .is_some_and(|u| {
                                    u.variants.iter().any(|(_, t)| {
                                        t.as_ref().is_some_and(|t| walk(program, t, seen))
                                    })
                                })))
            }
            _ => false,
        }
    }
    let mut seen = BTreeSet::new();
    walk(program, ty, &mut seen)
}

/// Per-parameter usage facts shared by planning, resolution, components, and generics.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ParamUsage {
    /// Whether the parameter contributes to the function's runtime result.
    pub runtime_used: bool,
    /// Whether the parameter feeds compile-time formatting validation inside the function.
    pub feeds_formatting: bool,
}

/// Checked per-function description consumed across all checking entry points.
#[derive(Clone, Debug, Default)]
pub(crate) struct FunctionSummary {
    pub params: Vec<ParamUsage>,
}

/// Program-wide immutable function analysis consumed by planning, resolution,
/// views, components, and generics.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProgramFunctionInfo {
    pub summaries: BTreeMap<String, FunctionSummary>,
    pub format_number_shadowed: bool,
}

impl ProgramFunctionInfo {
    pub(crate) fn summary(&self, name: &str) -> Option<&FunctionSummary> {
        self.summaries.get(name).or_else(|| {
            name.split_once('$')
                .and_then(|(base, _)| self.summaries.get(base))
        })
    }
}

#[derive(Clone)]
pub(crate) struct SharedFunction {
    pub emitted_name: String,
    pub ir: std::sync::Arc<Function>,
    pub param_used: Vec<bool>,
    pub param_control: Vec<bool>,
    pub base_eval_depth: usize,
    pub param_eval_depth: Vec<Option<usize>>,
    pub call_depth: usize,
    pub collection_feature: bool,
    pub has_default_match: bool,
}

pub(crate) fn compute_param_eval_depth(
    e: &Expr,
    param: &str,
    shared: &BTreeMap<String, std::sync::Arc<SharedFunction>>,
) -> Option<usize> {
    match &e.kind {
        ExprKind::Source(SourceRef::Local { name }) => (name == param).then_some(0),
        ExprKind::Literal(_) | ExprKind::Source(_) | ExprKind::Derived { .. } => None,
        ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => {
            compute_param_eval_depth(a, param, shared).map(|d| d + 1)
        }
        ExprKind::Binary(_, a, b) => compute_param_eval_depth(a, param, shared)
            .max(compute_param_eval_depth(b, param, shared))
            .map(|d| d + 1),
        ExprKind::Transform {
            items,
            binding,
            body,
            ..
        } => {
            let d_items = compute_param_eval_depth(items, param, shared);
            let direct_body = if binding == param {
                None
            } else {
                compute_param_eval_depth(body, param, shared)
            };
            let via_binding = d_items
                .and_then(|di| compute_param_eval_depth(body, binding, shared).map(|du| du + di));
            [d_items, direct_body, via_binding]
                .into_iter()
                .flatten()
                .max()
                .map(|d| d + 1)
        }
        ExprKind::PairTransform {
            items,
            other,
            first,
            second,
            body,
            ..
        } => {
            let d_items = compute_param_eval_depth(items, param, shared);
            let d_other = other
                .as_deref()
                .and_then(|o| compute_param_eval_depth(o, param, shared));
            let direct_body = if first == param || second == param {
                None
            } else {
                compute_param_eval_depth(body, param, shared)
            };
            let via_first = d_items
                .and_then(|di| compute_param_eval_depth(body, first, shared).map(|du| du + di));
            let via_second = if other.is_some() {
                d_other.and_then(|do_| {
                    compute_param_eval_depth(body, second, shared).map(|du| du + do_)
                })
            } else {
                d_items
                    .and_then(|di| compute_param_eval_depth(body, second, shared).map(|du| du + di))
            };
            [d_items, d_other, direct_body, via_first, via_second]
                .into_iter()
                .flatten()
                .max()
                .map(|d| d + 1)
        }
        ExprKind::Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            let d_items = compute_param_eval_depth(items, param, shared);
            let d_init = compute_param_eval_depth(initial, param, shared);
            let direct_body = if accumulator == param || binding == param {
                None
            } else {
                compute_param_eval_depth(body, param, shared)
            };
            let via_acc = d_init.and_then(|di| {
                compute_param_eval_depth(body, accumulator, shared).map(|du| du + di)
            });
            let via_bind = d_items
                .and_then(|di| compute_param_eval_depth(body, binding, shared).map(|du| du + di));
            [d_items, d_init, direct_body, via_acc, via_bind]
                .into_iter()
                .flatten()
                .max()
                .map(|d| d + 1)
        }
        ExprKind::If(a, b, c) => [
            compute_param_eval_depth(a, param, shared),
            compute_param_eval_depth(b, param, shared),
            compute_param_eval_depth(c, param, shared),
        ]
        .into_iter()
        .flatten()
        .max()
        .map(|d| d + 1),
        ExprKind::Match { value, arms } => {
            let d_val = compute_param_eval_depth(value, param, shared);
            let mut best = d_val;
            for arm in arms {
                if arm.binding.as_deref() != Some(param) {
                    best = best.max(compute_param_eval_depth(&arm.body, param, shared));
                }
                if let (Some(dv), Some(b)) = (d_val, arm.binding.as_deref())
                    && let Some(du) = compute_param_eval_depth(&arm.body, b, shared)
                {
                    best = best.max(Some(du + dv));
                }
            }
            best.map(|d| d + 1)
        }
        ExprKind::Record(fields) => fields
            .iter()
            .filter_map(|(_, v)| compute_param_eval_depth(v, param, shared))
            .max()
            .map(|d| d + 1),
        ExprKind::List(items) | ExprKind::Call(_, items) => items
            .iter()
            .filter_map(|v| compute_param_eval_depth(v, param, shared))
            .max()
            .map(|d| d + 1),
        ExprKind::Reference { owner, key, .. } => [
            owner
                .as_deref()
                .and_then(|o| compute_param_eval_depth(o, param, shared)),
            key.as_deref()
                .and_then(|k| compute_param_eval_depth(k, param, shared)),
        ]
        .into_iter()
        .flatten()
        .max()
        .map(|d| d + 1),
        ExprKind::Let { bindings, body } => {
            let mut best = if bindings.iter().any(|(n, _)| n == param) {
                None
            } else {
                compute_param_eval_depth(body, param, shared)
            };
            for (b_name, b_val) in bindings {
                if let Some(d_val) = compute_param_eval_depth(b_val, param, shared) {
                    let via_body = compute_param_eval_depth(body, b_name, shared)
                        .map_or(d_val + 1, |d_use| (d_use + d_val).max(d_val + 1));
                    best = best.max(Some(via_body));
                }
            }
            best
        }
        ExprKind::UserCall { name, arguments } => {
            if let Some(callee) = shared
                .get(name)
                .or_else(|| shared.values().find(|s| s.emitted_name == *name))
            {
                arguments
                    .iter()
                    .zip(&callee.param_eval_depth)
                    .filter_map(|(arg, &p_depth)| {
                        let d_arg = compute_param_eval_depth(arg, param, shared)?;
                        Some(p_depth.map_or(d_arg + 1, |dp| dp + d_arg))
                    })
                    .max()
            } else {
                arguments
                    .iter()
                    .filter_map(|v| compute_param_eval_depth(v, param, shared))
                    .max()
                    .map(|d| d + 1)
            }
        }
    }
}

pub(crate) fn count_parameter_uses(expr: &ast::Expr, param: &str) -> usize {
    use ast::ExprKind as A;
    match &expr.kind {
        A::Name(name) => usize::from(name == param),
        A::Literal(_) | A::Data(_, _) => 0,
        A::Unary(_, a) | A::Length(a) | A::Field(a, _) => count_parameter_uses(a, param),
        A::Binary(_, a, b) | A::Index(a, b) => {
            count_parameter_uses(a, param) + count_parameter_uses(b, param)
        }
        A::If(a, b, c) => {
            count_parameter_uses(a, param)
                + count_parameter_uses(b, param)
                + count_parameter_uses(c, param)
        }
        A::Variant { value, .. } => value
            .as_deref()
            .map_or(0, |v| count_parameter_uses(v, param)),
        A::Record(_, fields) | A::Patch(_, fields) => fields
            .iter()
            .map(|(_, v)| count_parameter_uses(v, param))
            .sum(),
        A::List(items)
        | A::Call(_, items)
        | A::AssociatedCall {
            arguments: items, ..
        } => items.iter().map(|v| count_parameter_uses(v, param)).sum(),
        A::Transform {
            items,
            binding,
            body,
            ..
        } => {
            count_parameter_uses(items, param)
                + if binding == param {
                    0
                } else {
                    count_parameter_uses(body, param)
                }
        }
        A::PairTransform {
            items,
            other,
            first,
            second,
            body,
            ..
        } => {
            count_parameter_uses(items, param)
                + other
                    .as_deref()
                    .map_or(0, |v| count_parameter_uses(v, param))
                + if first == param || second == param {
                    0
                } else {
                    count_parameter_uses(body, param)
                }
        }
        A::Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            count_parameter_uses(items, param)
                + count_parameter_uses(initial, param)
                + if accumulator == param || binding == param {
                    0
                } else {
                    count_parameter_uses(body, param)
                }
        }
        A::Match { value, arms } => {
            count_parameter_uses(value, param)
                + arms
                    .iter()
                    .map(|arm| {
                        if arm.binding.as_deref() == Some(param) {
                            0
                        } else {
                            count_parameter_uses(&arm.body, param)
                        }
                    })
                    .sum::<usize>()
        }
    }
}

pub(super) fn ast_must_eval(program: &ast::Program, expr: &ast::Expr, param: &str) -> bool {
    use ast::ExprKind as A;
    match &expr.kind {
        A::Name(name) => name == param,
        A::Literal(_) | A::Data(_, _) => false,
        A::Unary(_, a) | A::Length(a) | A::Field(a, _) => ast_must_eval(program, a, param),
        A::Variant { value, .. } => value
            .as_deref()
            .is_some_and(|v| ast_must_eval(program, v, param)),
        A::Index(a, b) => ast_must_eval(program, a, param) || ast_must_eval(program, b, param),
        A::Binary(ast::BinaryOp::And | ast::BinaryOp::Or, a, _) => ast_must_eval(program, a, param),
        A::Binary(_, a, b) => ast_must_eval(program, a, param) || ast_must_eval(program, b, param),
        A::If(c, yes, no) => {
            ast_must_eval(program, c, param)
                || (ast_must_eval(program, yes, param) && ast_must_eval(program, no, param))
        }
        A::Match { value, arms } => {
            ast_must_eval(program, value, param)
                || (!arms.is_empty()
                    && arms.iter().all(|arm| {
                        arm.binding.as_deref() != Some(param)
                            && ast_must_eval(program, &arm.body, param)
                    }))
        }
        A::Record(_, fields) | A::Patch(_, fields) => {
            fields.iter().any(|(_, v)| ast_must_eval(program, v, param))
        }
        A::List(items)
        | A::AssociatedCall {
            arguments: items, ..
        } => items.iter().any(|v| ast_must_eval(program, v, param)),
        A::Call(callee, items) => {
            !program.functions.iter().any(|f| f.name == *callee)
                && if callee == "value_or" {
                    items
                        .first()
                        .is_some_and(|v| ast_must_eval(program, v, param))
                } else {
                    items.iter().any(|v| ast_must_eval(program, v, param))
                }
        }
        A::Transform { items, .. } => ast_must_eval(program, items, param),
        A::PairTransform { items, other, .. } => {
            ast_must_eval(program, items, param)
                || other
                    .as_deref()
                    .is_some_and(|v| ast_must_eval(program, v, param))
        }
        A::Fold { items, initial, .. } => {
            ast_must_eval(program, items, param) || ast_must_eval(program, initial, param)
        }
    }
}

pub(super) fn ast_calls_formatting(
    program: &ast::Program,
    expr: &ast::Expr,
    visited: &mut BTreeSet<String>,
) -> bool {
    use ast::ExprKind as A;
    match &expr.kind {
        A::Literal(_) | A::Name(_) | A::Data(_, _) => false,
        A::Unary(_, a) | A::Length(a) | A::Field(a, _) => ast_calls_formatting(program, a, visited),
        A::Variant { value, .. } => value
            .as_deref()
            .is_some_and(|v| ast_calls_formatting(program, v, visited)),
        A::Binary(_, a, b)
        | A::Index(a, b)
        | A::Transform {
            items: a, body: b, ..
        } => ast_calls_formatting(program, a, visited) || ast_calls_formatting(program, b, visited),
        A::If(a, b, c)
        | A::Fold {
            items: a,
            initial: b,
            body: c,
            ..
        } => {
            ast_calls_formatting(program, a, visited)
                || ast_calls_formatting(program, b, visited)
                || ast_calls_formatting(program, c, visited)
        }
        A::PairTransform {
            items, other, body, ..
        } => {
            ast_calls_formatting(program, items, visited)
                || other
                    .as_deref()
                    .is_some_and(|v| ast_calls_formatting(program, v, visited))
                || ast_calls_formatting(program, body, visited)
        }
        A::Record(_, fields) | A::Patch(_, fields) => fields
            .iter()
            .any(|(_, v)| ast_calls_formatting(program, v, visited)),
        A::List(items)
        | A::AssociatedCall {
            arguments: items, ..
        } => items
            .iter()
            .any(|v| ast_calls_formatting(program, v, visited)),
        A::Call(callee, items) => {
            super::formatting::is_formatting_call(program, callee)
                || items
                    .iter()
                    .any(|v| ast_calls_formatting(program, v, visited))
                || (visited.insert(callee.clone())
                    && program
                        .functions
                        .iter()
                        .find(|f| f.name == *callee)
                        .is_some_and(|f| ast_calls_formatting(program, &f.body, visited)))
        }
        A::Match { value, arms } => {
            ast_calls_formatting(program, value, visited)
                || arms
                    .iter()
                    .any(|a| ast_calls_formatting(program, &a.body, visited))
        }
    }
}

fn expr_param_feeds_formatting(
    e: &ast::Expr,
    in_fmt: bool,
    param: &str,
    fn_info: Option<&ProgramFunctionInfo>,
) -> bool {
    use ast::ExprKind as A;
    match &e.kind {
        A::Name(n) => in_fmt && n == param,
        A::Literal(_) | A::Data(_, _) => false,
        A::Unary(_, a) | A::Length(a) | A::Field(a, _) => {
            expr_param_feeds_formatting(a, in_fmt, param, fn_info)
        }
        A::Variant { union, value, .. } => value.as_deref().is_some_and(|v| {
            expr_param_feeds_formatting(
                v,
                in_fmt || super::formatting::type_name(union),
                param,
                fn_info,
            )
        }),
        A::AssociatedCall {
            target, arguments, ..
        } => {
            let fmt = in_fmt || super::formatting::type_name(target);
            arguments
                .iter()
                .any(|v| expr_param_feeds_formatting(v, fmt, param, fn_info))
        }
        A::Record(name, fields) | A::Patch(name, fields) => {
            let fmt = in_fmt || super::formatting::type_name(name);
            fields
                .iter()
                .any(|(_, v)| expr_param_feeds_formatting(v, fmt, param, fn_info))
        }
        A::List(items) => items
            .iter()
            .any(|v| expr_param_feeds_formatting(v, in_fmt, param, fn_info)),
        A::Binary(_, a, b) | A::Index(a, b) => {
            expr_param_feeds_formatting(a, in_fmt, param, fn_info)
                || expr_param_feeds_formatting(b, in_fmt, param, fn_info)
        }
        A::Transform {
            items,
            binding,
            body,
            ..
        } => {
            expr_param_feeds_formatting(items, in_fmt, param, fn_info)
                || (binding != param && expr_param_feeds_formatting(body, in_fmt, param, fn_info))
        }
        A::If(a, b, c) => {
            expr_param_feeds_formatting(a, in_fmt, param, fn_info)
                || expr_param_feeds_formatting(b, in_fmt, param, fn_info)
                || expr_param_feeds_formatting(c, in_fmt, param, fn_info)
        }
        A::Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            expr_param_feeds_formatting(items, in_fmt, param, fn_info)
                || expr_param_feeds_formatting(initial, in_fmt, param, fn_info)
                || (accumulator != param
                    && binding != param
                    && expr_param_feeds_formatting(body, in_fmt, param, fn_info))
        }
        A::PairTransform {
            items,
            other,
            first,
            second,
            body,
            ..
        } => {
            expr_param_feeds_formatting(items, in_fmt, param, fn_info)
                || other
                    .as_deref()
                    .is_some_and(|v| expr_param_feeds_formatting(v, in_fmt, param, fn_info))
                || (first != param
                    && second != param
                    && expr_param_feeds_formatting(body, in_fmt, param, fn_info))
        }
        A::Match { value, arms } => {
            expr_param_feeds_formatting(value, in_fmt, param, fn_info)
                || arms.iter().any(|a| {
                    a.binding.as_deref() != Some(param)
                        && expr_param_feeds_formatting(&a.body, in_fmt, param, fn_info)
                })
        }
        A::Call(callee, args) => {
            if super::formatting::FUNCTIONS.contains(&callee.as_str())
                || (callee == "format_number"
                    && !fn_info.is_some_and(|info| info.format_number_shadowed)
                    && fn_info
                        .and_then(|info| info.summary("format_number"))
                        .is_none())
                || super::formatting::type_name(callee)
            {
                return args
                    .iter()
                    .any(|arg| expr_param_feeds_formatting(arg, true, param, fn_info));
            }
            if let Some(summary) = fn_info.and_then(|info| info.summary(callee.as_str())) {
                return args.iter().enumerate().any(|(i, arg)| {
                    let usage = summary.params.get(i);
                    let used = usage.is_none_or(|u| u.runtime_used);
                    let callee_fmt = usage.is_some_and(|u| u.feeds_formatting);
                    let arg_fmt = callee_fmt || (in_fmt && used);
                    expr_param_feeds_formatting(arg, arg_fmt, param, fn_info)
                });
            }
            args.iter()
                .any(|arg| expr_param_feeds_formatting(arg, in_fmt, param, fn_info))
        }
    }
}

fn stmts_param_feeds_formatting(
    stmts: &[ast::Statement],
    param: &str,
    fn_info: Option<&ProgramFunctionInfo>,
) -> bool {
    stmts.iter().any(|s| match s {
        ast::Statement::Emit { argument, .. }
        | ast::Statement::Invoke { argument, .. }
        | ast::Statement::Await { argument, .. }
        | ast::Statement::Invalidate {
            predicate: argument,
            ..
        }
        | ast::Statement::InvokeUpdate {
            value: argument, ..
        }
        | ast::Statement::Update {
            value: argument, ..
        }
        | ast::Statement::Set {
            value: argument, ..
        } => expr_param_feeds_formatting(argument, false, param, fn_info),
        ast::Statement::Deliver {
            argument,
            arguments,
            ..
        } => {
            expr_param_feeds_formatting(argument, false, param, fn_info)
                || arguments
                    .iter()
                    .any(|a| expr_param_feeds_formatting(a, false, param, fn_info))
        }
        ast::Statement::For {
            binding,
            items,
            body,
            ..
        } => {
            expr_param_feeds_formatting(items, false, param, fn_info)
                || (binding != param && stmts_param_feeds_formatting(body, param, fn_info))
        }
        ast::Statement::ResourceCommand { key: Some(key), .. } => {
            expr_param_feeds_formatting(key, false, param, fn_info)
        }
        ast::Statement::ResourceCommand { key: None, .. }
        | ast::Statement::Refresh(_, _)
        | ast::Statement::Cancel(_, _)
        | ast::Statement::CancelAction(_, _) => false,
        ast::Statement::Match { value, arms, .. } => {
            expr_param_feeds_formatting(value, false, param, fn_info)
                || arms.iter().any(|arm| {
                    arm.binding.as_deref() != Some(param)
                        && stmts_param_feeds_formatting(&arm.body, param, fn_info)
                })
        }
        ast::Statement::If {
            condition, yes, no, ..
        } => {
            expr_param_feeds_formatting(condition, false, param, fn_info)
                || stmts_param_feeds_formatting(yes, param, fn_info)
                || stmts_param_feeds_formatting(no, param, fn_info)
        }
    })
}

fn expr_mentions_ident(e: &ast::Expr, ident: &str) -> bool {
    use ast::ExprKind as A;
    match &e.kind {
        A::Name(n) => n == ident,
        A::Literal(_) | A::Data(_, _) => false,
        A::Unary(_, a) | A::Length(a) | A::Field(a, _) => expr_mentions_ident(a, ident),
        A::Variant { value, .. } => value
            .as_deref()
            .is_some_and(|v| expr_mentions_ident(v, ident)),
        A::Binary(_, a, b) | A::Index(a, b) => {
            expr_mentions_ident(a, ident) || expr_mentions_ident(b, ident)
        }
        A::If(a, b, c) => {
            expr_mentions_ident(a, ident)
                || expr_mentions_ident(b, ident)
                || expr_mentions_ident(c, ident)
        }
        A::Record(_, fields) | A::Patch(_, fields) => {
            fields.iter().any(|(_, v)| expr_mentions_ident(v, ident))
        }
        A::List(items)
        | A::Call(_, items)
        | A::AssociatedCall {
            arguments: items, ..
        } => items.iter().any(|v| expr_mentions_ident(v, ident)),
        A::Transform {
            items,
            binding,
            body,
            ..
        } => {
            expr_mentions_ident(items, ident)
                || (binding != ident && expr_mentions_ident(body, ident))
        }
        A::PairTransform {
            items,
            other,
            first,
            second,
            body,
            ..
        } => {
            expr_mentions_ident(items, ident)
                || other
                    .as_deref()
                    .is_some_and(|v| expr_mentions_ident(v, ident))
                || (first != ident && second != ident && expr_mentions_ident(body, ident))
        }
        A::Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            expr_mentions_ident(items, ident)
                || expr_mentions_ident(initial, ident)
                || (accumulator != ident && binding != ident && expr_mentions_ident(body, ident))
        }
        A::Match { value, arms } => {
            expr_mentions_ident(value, ident)
                || arms.iter().any(|a| {
                    a.binding.as_deref() != Some(ident) && expr_mentions_ident(&a.body, ident)
                })
        }
    }
}

#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
struct FillDemand<'a> {
    // A selected slot shadows its fallback even when none of its parameters feeds formatting.
    slots: BTreeMap<&'a str, BTreeSet<&'a str>>,
    supplied_defaults: BTreeSet<&'a str>,
}

pub(crate) struct PropFmtCtx<'a> {
    program: &'a ast::Program,
    fn_info: Option<&'a ProgramFunctionInfo>,
    visited: BTreeSet<(usize, &'a str, String)>,
    memo: BTreeMap<(usize, &'a str, String), bool>,
    // A binding's selected body and local name are fixed by its AST site and fill frame.
    // All referenced expressions live for 'a. The pointer is used only for identity.
    binding_demand: BTreeMap<(usize, *const ast::Expr), bool>,
    child_contexts: BTreeMap<(usize, *const ast::Node), usize>,
    fill_ids: BTreeMap<std::rc::Rc<FillDemand<'a>>, usize>,
    fills: Vec<std::rc::Rc<FillDemand<'a>>>,
    work: usize,
    work_limit: usize,
    pub(crate) visits: usize,
    #[cfg(test)]
    node_visits: usize,
}

impl<'a> PropFmtCtx<'a> {
    pub(crate) fn new(program: &'a ast::Program, fn_info: Option<&'a ProgramFunctionInfo>) -> Self {
        Self::with_work_limit(program, fn_info, crate::limits::composition_work())
    }

    pub(super) fn with_work_limit(
        program: &'a ast::Program,
        fn_info: Option<&'a ProgramFunctionInfo>,
        limit: usize,
    ) -> Self {
        Self {
            program,
            fn_info,
            visited: BTreeSet::new(),
            memo: BTreeMap::new(),
            binding_demand: BTreeMap::new(),
            child_contexts: BTreeMap::new(),
            fill_ids: BTreeMap::new(),
            fills: Vec::new(),
            work: 0,
            work_limit: limit.min(crate::limits::composition_work()),
            visits: 0,
            #[cfg(test)]
            node_visits: 0,
        }
    }

    fn spend(&mut self, units: usize) -> bool {
        self.work = self.work.saturating_add(units);
        self.work <= self.work_limit
    }

    pub(super) fn work(&self) -> usize {
        self.work
    }

    pub(super) fn charge(&mut self, units: usize) -> Result<(), Diagnostic> {
        if self.spend(units) {
            Ok(())
        } else {
            Err(super::slots::error(
                "formatting-demand analysis exceeds the composition work budget",
            ))
        }
    }

    pub(super) fn account(&mut self, owner: &mut usize) -> Result<(), Diagnostic> {
        self.charge(*owner)?;
        *owner = std::mem::take(&mut self.work);
        Ok(())
    }

    pub(super) fn intern_fills(
        &mut self,
        fills: &BTreeMap<&'a str, super::slots::SelectedFill<'a>>,
        parent: usize,
        component: &ast::Component,
        attributes: &'a [ast::Attribute],
    ) -> usize {
        let mut demand = FillDemand::default();
        if !component.defaults.is_empty() {
            demand.supplied_defaults = attributes
                .iter()
                .filter_map(|attr| match attr {
                    ast::Attribute::Static { name, .. } | ast::Attribute::Dynamic { name, .. }
                        if component.defaults.contains_key(name) =>
                    {
                        Some(name.as_str())
                    }
                    _ => None,
                })
                .collect();
        }
        for (&slot, fill) in fills {
            if !self.spend(1 + fill.bindings.len()) {
                return 0;
            }
            let params = fill
                .bindings
                .iter()
                .filter_map(|(&param, &local)| {
                    self.node_refs(&fill.body, local, parent).then_some(param)
                })
                .collect();
            demand.slots.insert(slot, params);
        }
        if demand.slots.is_empty() && demand.supplied_defaults.is_empty() {
            return 0;
        }
        if let Some(&id) = self.fill_ids.get(&demand) {
            return id;
        }
        // Zero denotes an empty selection and needs no allocation.
        let id = self.fills.len() + 1;
        let demand = std::rc::Rc::new(demand);
        self.fills.push(std::rc::Rc::clone(&demand));
        self.fill_ids.insert(demand, id);
        id
    }

    pub(super) fn fill_context(
        &mut self,
        site: &'a ast::Node,
        fills: &BTreeMap<&'a str, super::slots::SelectedFill<'a>>,
        parent: usize,
        component: &ast::Component,
    ) -> usize {
        if fills.is_empty() && component.defaults.is_empty() {
            return 0;
        }
        let key = (parent, std::ptr::from_ref(site));
        if let Some(&id) = self.child_contexts.get(&key) {
            return id;
        }
        let ast::Node::Element { attributes, .. } = site else {
            unreachable!("fill contexts belong to component mounts");
        };
        let id = self.intern_fills(fills, parent, component, attributes);
        self.child_contexts.insert(key, id);
        id
    }

    pub(super) fn fill_param_formats(&self, frame: usize, slot: &str, param: &str) -> Option<bool> {
        self.slot_demand(frame, slot)
            .map(|params| params.contains(param))
    }

    fn slot_demand(&self, frame: usize, slot: &str) -> Option<&BTreeSet<&'a str>> {
        self.fills[frame.checked_sub(1)?].slots.get(slot)
    }

    pub(super) fn nodes(&mut self, nodes: &'a [ast::Node], param: &str, frame: usize) -> bool {
        self.spend(nodes.len()) && nodes.iter().any(|node| self.node(node, param, frame))
    }

    fn node_refs(&mut self, nodes: &[&'a ast::Node], param: &str, frame: usize) -> bool {
        self.spend(nodes.len()) && nodes.iter().any(|node| self.node(node, param, frame))
    }

    fn binding_feeds_formatting(
        &mut self,
        value: &'a ast::Expr,
        param: &str,
        frame: usize,
        body_demand: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        if !expr_mentions_ident(value, param) {
            return false;
        }
        let key = (frame, std::ptr::from_ref(value));
        let inner_fmt = if let Some(&cached) = self.binding_demand.get(&key) {
            cached
        } else {
            let demanded = body_demand(self);
            self.binding_demand.insert(key, demanded);
            demanded
        };
        expr_param_feeds_formatting(value, inner_fmt, param, self.fn_info)
    }

    fn node(&mut self, node: &'a ast::Node, param: &str, frame: usize) -> bool {
        #[cfg(test)]
        {
            self.node_visits += 1;
        }
        match node {
            ast::Node::Text { value } => {
                expr_param_feeds_formatting(value, false, param, self.fn_info)
            }
            ast::Node::If {
                condition, yes, no, ..
            } => {
                expr_param_feeds_formatting(condition, false, param, self.fn_info)
                    || self.nodes(yes, param, frame)
                    || self.nodes(no, param, frame)
            }
            ast::Node::Each {
                items,
                name,
                key,
                children,
                ..
            } => {
                expr_param_feeds_formatting(items, false, param, self.fn_info)
                    || (name != param
                        && (expr_param_feeds_formatting(key, false, param, self.fn_info)
                            || self.nodes(children, param, frame)))
            }
            ast::Node::Outlet {
                bindings, children, ..
            } => {
                bindings.iter().any(|(p, v)| {
                    self.binding_feeds_formatting(v, param, 0, |ctx| {
                        ctx.nodes(children, &p.name, 0)
                    })
                }) || (!bindings.iter().any(|(p, _)| p.name == param)
                    && self.nodes(children, param, frame))
            }
            ast::Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "slot" {
                    let slot_name = attributes
                        .iter()
                        .find_map(|attr| match attr {
                            ast::Attribute::Static { name, value, .. } if name == "name" => {
                                Some(value.as_str())
                            }
                            _ => None,
                        })
                        .unwrap_or("children");
                    if let Some(params) = self.slot_demand(frame, slot_name) {
                        return attributes.iter().any(|attr| match attr {
                            ast::Attribute::Dynamic { name, value, .. } => {
                                expr_param_feeds_formatting(
                                    value,
                                    params.contains(name.as_str()),
                                    param,
                                    self.fn_info,
                                )
                            }
                            _ => false,
                        });
                    }
                    // Outer slot uses its fallback: preserve remaining caller `frame`
                    // so nested outlets inside the fallback still see their caller overrides.
                    let attr_feeds = attributes.iter().any(|attr| match attr {
                        ast::Attribute::Dynamic { name, value, .. } => self
                            .binding_feeds_formatting(value, param, frame, |ctx| {
                                ctx.nodes(children, name, frame)
                            }),
                        _ => false,
                    });
                    let shadowed = attributes.iter().any(
                        |attr| matches!(attr, ast::Attribute::Dynamic { name, .. } if name == param),
                    );
                    return attr_feeds || (!shadowed && self.nodes(children, param, frame));
                }
                let child_comp = self.program.components.iter().find(|c| c.name == *tag);
                let mut child_frame = None;
                let attr_feeds = attributes.iter().any(|attr| match attr {
                    ast::Attribute::Dynamic { name, value, .. } => {
                        if !expr_mentions_ident(value, param) {
                            return false;
                        }
                        let inner_fmt = child_comp.is_some_and(|c| {
                            let id = *child_frame.get_or_insert_with(|| {
                                self.fill_context(
                                    node,
                                    &super::slots::select_fills(children),
                                    frame,
                                    c,
                                )
                            });
                            self.component_prop(c, name, id)
                        });
                        expr_param_feeds_formatting(value, inner_fmt, param, self.fn_info)
                    }
                    ast::Attribute::Event { arguments, .. } => arguments
                        .iter()
                        .any(|a| expr_param_feeds_formatting(a, false, param, self.fn_info)),
                    ast::Attribute::Types { .. }
                    | ast::Attribute::Static { .. }
                    | ast::Attribute::Bind { .. } => false,
                });
                let shadowed = tag == "fill"
                    && attributes.iter().any(|attr| {
                        matches!(
                            attr,
                            ast::Attribute::Static { name, value, .. }
                                if name.starts_with("let:") && value == param
                        )
                    });
                attr_feeds || (!shadowed && self.nodes(children, param, frame))
            }
        }
    }

    pub(crate) fn component_prop(
        &mut self,
        component: &'a ast::Component,
        prop_name: &str,
        frame: usize,
    ) -> bool {
        let key = (frame, component.name.as_str(), prop_name.to_string());
        if let Some(&cached) = self.memo.get(&key) {
            return cached;
        }
        if !self.spend(1 + component.defaults.len()) || !self.visited.insert(key.clone()) {
            return false;
        }
        self.visits = self.visits.saturating_add(1);
        let result = self.nodes(&component.view, prop_name, frame)
            || component.actions.iter().any(|a| {
                !a.parameters.iter().any(|p| p.name == prop_name)
                    && stmts_param_feeds_formatting(&a.body, prop_name, self.fn_info)
            })
            || component.defaults.iter().any(|(other_prop, default_expr)| {
                if other_prop == prop_name
                    || frame.checked_sub(1).is_some_and(|i| {
                        self.fills[i]
                            .supplied_defaults
                            .contains(other_prop.as_str())
                    })
                    || !expr_mentions_ident(default_expr, prop_name)
                {
                    return false;
                }
                let other_fmt = self.component_prop(component, other_prop, frame);
                expr_param_feeds_formatting(default_expr, other_fmt, prop_name, self.fn_info)
            });
        self.visited.remove(&key);
        self.memo.insert(key, result);
        result
    }
}

/// Measures the deterministic work (component-prop visits) needed to analyze formatting
/// sensitivity across all props of `component_name`. Exposed for bounded-work tests.
#[doc(hidden)]
pub fn prop_formatting_analysis_visits(program: &ast::Program, component_name: &str) -> usize {
    let Some(component) = program.components.iter().find(|c| c.name == component_name) else {
        return 0;
    };
    let mut ctx = PropFmtCtx::new(program, None);
    for prop in &component.props {
        let _ = ctx.component_prop(component, &prop.name, 0);
        if ctx.charge(0).is_err() {
            return usize::MAX;
        }
    }
    ctx.visits
}

/// Computes the per-parameter formatting-sensitivity mask for a single function `f`
/// using already-computed masks for its callees (in topological call-graph order, with
/// no inter-function recursion).
pub(super) fn ast_param_feeds_formatting_step(
    program: &ast::Program,
    f: &ast::Function,
    fn_index: &BTreeMap<&str, usize>,
    callee_masks: &[Vec<bool>],
    param_used: &[Vec<bool>],
) -> Vec<bool> {
    struct WalkCtx<'a> {
        program: &'a ast::Program,
        param_names: &'a [&'a str],
        fn_index: &'a BTreeMap<&'a str, usize>,
        callee_masks: &'a [Vec<bool>],
        param_used: &'a [Vec<bool>],
    }

    fn walk<'a>(
        ctx: &WalkCtx<'_>,
        e: &'a ast::Expr,
        in_fmt: bool,
        out: &mut [bool],
        shadowed: &mut BTreeSet<&'a str>,
    ) {
        use ast::ExprKind as A;
        match &e.kind {
            A::Name(n) => {
                if in_fmt && !shadowed.contains(n.as_str()) {
                    for (i, p) in ctx.param_names.iter().enumerate() {
                        if *p == n.as_str() {
                            out[i] = true;
                        }
                    }
                }
            }
            A::Literal(_) | A::Data(_, _) => (),
            A::Unary(_, a) | A::Length(a) | A::Field(a, _) => {
                walk(ctx, a, in_fmt, out, shadowed);
            }
            A::Variant { union, value, .. } => {
                if let Some(v) = value {
                    walk(
                        ctx,
                        v,
                        in_fmt || super::formatting::type_name(union),
                        out,
                        shadowed,
                    );
                }
            }
            A::AssociatedCall {
                target, arguments, ..
            } => {
                let fmt = in_fmt || super::formatting::type_name(target);
                for v in arguments {
                    walk(ctx, v, fmt, out, shadowed);
                }
            }
            A::Record(name, fields) | A::Patch(name, fields) => {
                let fmt = in_fmt || super::formatting::type_name(name);
                for (_, v) in fields {
                    walk(ctx, v, fmt, out, shadowed);
                }
            }
            A::List(items) => {
                for v in items {
                    walk(ctx, v, in_fmt, out, shadowed);
                }
            }
            A::Binary(_, a, b) | A::Index(a, b) => {
                walk(ctx, a, in_fmt, out, shadowed);
                walk(ctx, b, in_fmt, out, shadowed);
            }
            A::Transform {
                items,
                binding,
                body,
                ..
            } => {
                walk(ctx, items, in_fmt, out, shadowed);
                let added = shadowed.insert(binding.as_str());
                walk(ctx, body, in_fmt, out, shadowed);
                if added {
                    shadowed.remove(binding.as_str());
                }
            }
            A::If(a, b, c) => {
                walk(ctx, a, in_fmt, out, shadowed);
                walk(ctx, b, in_fmt, out, shadowed);
                walk(ctx, c, in_fmt, out, shadowed);
            }
            A::Fold {
                items,
                initial,
                accumulator,
                binding,
                body,
            } => {
                walk(ctx, items, in_fmt, out, shadowed);
                walk(ctx, initial, in_fmt, out, shadowed);
                let a1 = shadowed.insert(accumulator.as_str());
                let a2 = shadowed.insert(binding.as_str());
                walk(ctx, body, in_fmt, out, shadowed);
                if a2 {
                    shadowed.remove(binding.as_str());
                }
                if a1 {
                    shadowed.remove(accumulator.as_str());
                }
            }
            A::PairTransform {
                items,
                other,
                first,
                second,
                body,
                ..
            } => {
                walk(ctx, items, in_fmt, out, shadowed);
                if let Some(o) = other {
                    walk(ctx, o, in_fmt, out, shadowed);
                }
                let a1 = shadowed.insert(first.as_str());
                let a2 = shadowed.insert(second.as_str());
                walk(ctx, body, in_fmt, out, shadowed);
                if a2 {
                    shadowed.remove(second.as_str());
                }
                if a1 {
                    shadowed.remove(first.as_str());
                }
            }
            A::Match { value, arms } => {
                walk(ctx, value, in_fmt, out, shadowed);
                for arm in arms {
                    let added = arm.binding.as_deref().is_some_and(|b| shadowed.insert(b));
                    walk(ctx, &arm.body, in_fmt, out, shadowed);
                    if added && let Some(b) = arm.binding.as_deref() {
                        shadowed.remove(b);
                    }
                }
            }
            A::Call(callee, args) => {
                if super::formatting::is_formatting_call(ctx.program, callee)
                    || super::formatting::type_name(callee)
                {
                    for a in args {
                        walk(ctx, a, true, out, shadowed);
                    }
                } else if let Some(&callee_idx) = ctx.fn_index.get(callee.as_str()) {
                    let mask = &ctx.callee_masks[callee_idx];
                    let used_mask = &ctx.param_used[callee_idx];
                    for (idx, a) in args.iter().enumerate() {
                        let used = used_mask.get(idx).copied().unwrap_or(true);
                        let callee_fmt = mask.get(idx).copied().unwrap_or(false);
                        let arg_fmt = callee_fmt || (in_fmt && used);
                        walk(ctx, a, arg_fmt, out, shadowed);
                    }
                } else {
                    for a in args {
                        walk(ctx, a, in_fmt, out, shadowed);
                    }
                }
            }
        }
    }

    let param_names: Vec<&str> = f.parameters.iter().map(|p| p.name.as_str()).collect();
    let mut out = vec![false; param_names.len()];
    let mut shadowed = BTreeSet::new();
    let result_is_fmt = type_contains_formatting_option(program, &f.result);
    let ctx = WalkCtx {
        program,
        param_names: &param_names,
        fn_index,
        callee_masks,
        param_used,
    };
    walk(&ctx, &f.body, result_is_fmt, &mut out, &mut shadowed);
    out
}
fn merge(target: &mut DepMap, other: &DepMap, control: bool) {
    target.merge_from(other, control);
}

fn local_from_meta(source: &Expr, name: String, ty: ast::Type) -> Expr {
    Expr {
        origins: source.origins.clone(),
        kind: ExprKind::Source(SourceRef::Local { name }),
        ty,
        span: source.span,
        dependencies: source.dependencies.clone(),
        computed_fields: source.computed_fields.clone(),
        derived_depth: source.derived_depth,
        evaluation_depth: source.evaluation_depth,
    }
}

struct DerivedMeta {
    ty: ast::Type,
    use_dependencies: DepMap,
    use_computed_fields: NameSet,
    derived_depth: u32,
    evaluation_depth: u32,
}

// Keep counting even without a per-owner cap, since the pass may have its own cap.
fn charge_metadata(count: &mut usize, amount: usize, span: ast::Span) -> Result<(), Diagnostic> {
    *count = count.saturating_add(amount);
    let limit = crate::limits::metadata_work();
    if limit != 0 && *count > limit {
        return Err(error(
            "IR_SIZE",
            format!("owner exceeds {limit} expression/dependency entries (metadata_work)"),
            span,
        ));
    }
    Ok(())
}

// Charge an already expanded argument before allocating its copy.
fn charge_clone(
    value: &Expr,
    count: &mut usize,
    origins: &mut usize,
    span: ast::Span,
) -> Result<(), Diagnostic> {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        super::source::charge_origins(origins, value.origins.len(), span)?;
        charge_metadata(
            count,
            1 + value.dependencies.len() + value.computed_fields.len(),
            span,
        )?;
        push_children(value, &mut pending);
    }
    Ok(())
}

/// Structural IR traversal shared by the resolver budget and transfer review.
pub(super) fn push_children<'a>(value: &'a Expr, pending: &mut Vec<&'a Expr>) {
    match &value.kind {
        ExprKind::Let { bindings, body } => {
            pending.extend(bindings.iter().map(|(_, value)| value));
            pending.push(body);
        }
        ExprKind::PairTransform {
            items, other, body, ..
        } => {
            pending.extend([items.as_ref(), body.as_ref()]);
            pending.extend(other.iter().map(Box::as_ref));
        }
        ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => pending.extend([items.as_ref(), initial.as_ref(), body.as_ref()]),
        ExprKind::Binary(_, a, b)
        | ExprKind::Transform {
            items: a, body: b, ..
        } => pending.extend([a.as_ref(), b.as_ref()]),
        ExprKind::If(a, b, c) => pending.extend([a.as_ref(), b.as_ref(), c.as_ref()]),
        ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => pending.push(a),
        ExprKind::Record(fields) => pending.extend(fields.iter().map(|(_, value)| value)),
        ExprKind::List(values)
        | ExprKind::Call(_, values)
        | ExprKind::UserCall {
            arguments: values, ..
        } => pending.extend(values),
        ExprKind::Match { value, arms } => {
            pending.push(value);
            pending.extend(
                arms.iter()
                    .map(|crate::ir::MatchArm { body: value, .. }| value),
            );
        }
        ExprKind::Literal(_) | ExprKind::Source(_) | ExprKind::Derived { .. } => (),
        ExprKind::Reference { key, owner, .. } => {
            pending.extend(owner.iter().chain(key.iter()).map(Box::as_ref))
        }
    }
}

/// A per-actor resolver with memoized definitions and optional metadata budgets.
pub(crate) struct Resolver<'a> {
    pub collection_feature: bool,
    pub warnings: Vec<Diagnostic>,
    pub has_default_match: bool,
    pub target: &'static super::target::Target,
    pub program: &'a ast::Program,
    pub actor: super::environment::Environment<'a>,
    pub policy: &'a super::authority::Authority<'a>,
    pub locals: BTreeMap<String, Expr>,
    pub component_stack: Vec<String>,
    pub component_count: usize,
    pub function_stack: Vec<String>,
    pub binding_count: usize,
    pub view_work: usize,
    pub composition_work: usize,
    pub composition_origin_work: usize,
    expression_origin_work: usize,
    pub view_plans: BTreeMap<(String, String, String), String>,
    pub scoped_states: BTreeMap<String, (UseId, ast::State)>,
    pub scoped_references: BTreeMap<String, (UseId, usize, ast::Reference)>,
    pub scoped_declarations: BTreeMap<String, ast::Action>,
    pub component_actions: Vec<Action>,
    pub shared_functions: Option<&'a BTreeMap<String, std::sync::Arc<SharedFunction>>>,
    pub compile_shared_functions: Option<&'a BTreeMap<String, std::sync::Arc<SharedFunction>>>,
    pub fn_info: Option<&'a ProgramFunctionInfo>,
    pub in_fold_body: usize,
    pub in_formatting_context: usize,
    pub fallback_to_compile_shared: usize,
    pub current_component_id: Option<usize>,
    pub active_slot_fallbacks: Option<&'a BTreeSet<(usize, String)>>,
    derived: Vec<Option<Derived>>,
    derived_meta: Vec<Option<DerivedMeta>>,
    visiting: Vec<usize>,
    metadata_count: usize,
    expression_depth: usize,
}
impl<'a> Resolver<'a> {
    pub fn origin_work(&self) -> usize {
        self.composition_origin_work
            .saturating_add(self.expression_origin_work)
    }
    pub fn new(
        program: &'a ast::Program,
        actor: &'a ast::Actor,
        policy: &'a super::authority::Authority<'a>,
        target: &'static super::target::Target,
    ) -> Result<Self, Diagnostic> {
        // An actor the policy does not approve has no resolver.
        if !policy.actors.contains_key(&actor.name) {
            return Err(crate::check::err("ACTOR_AUTHORITY", "unapproved actor"));
        }
        Self::in_environment(
            program,
            super::environment::Environment::actor(actor),
            policy,
            target,
        )
    }
    pub fn in_environment(
        program: &'a ast::Program,
        actor: super::environment::Environment<'a>,
        policy: &'a super::authority::Authority<'a>,
        target: &'static super::target::Target,
    ) -> Result<Self, Diagnostic> {
        let limit = crate::limits::actor_derives();
        if limit != 0 && actor.derived.len() > limit {
            return Err(error(
                "IR_SIZE",
                format!("at most {limit} computed fields per actor (actor_derives)"),
                ast::Span::default(),
            ));
        }
        Ok(Self {
            collection_feature: false,
            warnings: vec![],
            has_default_match: false,
            target,
            program,
            actor,
            policy,
            locals: BTreeMap::new(),
            component_stack: vec![],
            component_count: 0,
            function_stack: vec![],
            binding_count: 0,
            view_work: 0,
            composition_work: 0,
            composition_origin_work: 0,
            expression_origin_work: 0,
            view_plans: BTreeMap::new(),
            scoped_states: BTreeMap::new(),
            scoped_references: BTreeMap::new(),
            scoped_declarations: BTreeMap::new(),
            component_actions: vec![],
            shared_functions: None,
            compile_shared_functions: None,
            fn_info: None,
            in_fold_body: 0,
            in_formatting_context: 0,
            fallback_to_compile_shared: 0,
            current_component_id: None,
            active_slot_fallbacks: None,
            derived: vec![None; actor.derived.len()],
            derived_meta: (0..actor.derived.len()).map(|_| None).collect(),
            visiting: vec![],
            metadata_count: 0,
            expression_depth: 0,
        })
    }
    pub fn with_shared_functions(
        mut self,
        shared_functions: &'a BTreeMap<String, std::sync::Arc<SharedFunction>>,
    ) -> Self {
        self.shared_functions = Some(shared_functions);
        self
    }
    pub fn with_compile_shared_functions(
        mut self,
        compile_shared_functions: &'a BTreeMap<String, std::sync::Arc<SharedFunction>>,
    ) -> Self {
        self.compile_shared_functions = Some(compile_shared_functions);
        self
    }
    pub fn with_function_info(mut self, fn_info: &'a ProgramFunctionInfo) -> Self {
        self.fn_info = Some(fn_info);
        self
    }
    pub fn with_active_slot_fallbacks(
        mut self,
        active_slot_fallbacks: &'a BTreeSet<(usize, String)>,
    ) -> Self {
        self.active_slot_fallbacks = Some(active_slot_fallbacks);
        self
    }
    pub fn definitions(&mut self) -> Result<Vec<Derived>, Diagnostic> {
        // Resolve in topological order without consuming the native stack for forward chains.
        let indices: BTreeMap<_, _> = self
            .actor
            .derived
            .iter()
            .enumerate()
            .map(|(i, d)| (d.name.as_str(), i))
            .collect();
        let edges: Vec<Vec<usize>> = self
            .actor
            .derived
            .iter()
            .map(|d| {
                let mut names = BTreeSet::new();
                super::components::names(&d.value, &mut names);
                let mut deps: Vec<_> = names
                    .iter()
                    .filter_map(|name| indices.get(name.as_str()).copied())
                    .collect();
                // Preserve declaration order for deterministic traversal and diagnostics.
                deps.sort_unstable();
                deps
            })
            .collect();
        let mut marks = vec![0_u8; edges.len()];
        let mut order = vec![];
        for root in 0..edges.len() {
            if marks[root] == 2 {
                continue;
            }
            let mut pending = vec![(root, false)];
            while let Some((index, finish)) = pending.pop() {
                if finish {
                    marks[index] = 2;
                    order.push(index);
                    continue;
                }
                if marks[index] == 2 {
                    continue;
                }
                if marks[index] == 1 {
                    return Err(error(
                        "DERIVE_CYCLE",
                        "computed field cycle",
                        self.actor.derived[index].value.span,
                    ));
                }
                marks[index] = 1;
                pending.push((index, true));
                for next in edges[index].iter().rev() {
                    pending.push((*next, false));
                }
            }
        }
        for i in order {
            self.derive(i, self.actor.derived[i].value.span)?;
        }
        Ok(self
            .derived
            .iter_mut()
            .map(|d| d.take().expect("resolved definition"))
            .collect())
    }
    fn derive(&mut self, index: usize, span: ast::Span) -> Result<(), Diagnostic> {
        if self.derived_meta[index].is_some() {
            return Ok(());
        }
        if self.visiting.contains(&index) {
            let mut chain: Vec<_> = self
                .visiting
                .iter()
                .map(|i| self.actor.derived[*i].name.as_str())
                .collect();
            chain.push(&self.actor.derived[index].name);
            return Err(error(
                "DERIVE_CYCLE",
                format!("computed field cycle: {}", chain.join(" -> ")),
                span,
            ));
        }
        let limit = crate::limits::derive_depth();
        if limit != 0 && self.visiting.len() >= limit {
            return Err(error(
                "IR_SIZE",
                format!("computed dependency chain exceeds {limit} fields (derive_depth)"),
                span,
            ));
        }
        self.visiting.push(index);
        let definition = &self.actor.derived[index];
        let mut value = self.expression_expected(&definition.value, &definition.ty)?;
        if limit != 0 && value.derived_depth as usize >= limit {
            return Err(error(
                "IR_SIZE",
                format!("computed dependency chain exceeds {limit} fields (derive_depth)"),
                value.span,
            ));
        }
        if !crate::types::assignable(&value.ty, &definition.ty) {
            return Err(error(
                "TYPE",
                format!(
                    "derive {} declares {:?}, but its expression is {:?}",
                    definition.name, definition.ty, value.ty
                ),
                value.span,
            ));
        }
        value.ty = definition.ty.clone();
        let mut use_computed_fields = value.computed_fields.clone();
        use_computed_fields.insert(definition.name.clone());
        let mut use_dependencies = value.dependencies.clone();
        for dep in use_dependencies.values_mut() {
            dep.via.insert(definition.name.clone());
        }
        self.derived_meta[index] = Some(DerivedMeta {
            ty: definition.ty.clone(),
            use_dependencies,
            use_computed_fields,
            derived_depth: value.derived_depth,
            evaluation_depth: value.evaluation_depth,
        });
        self.derived[index] = Some(Derived {
            span: definition.span,
            name: definition.name.clone(),
            value,
        });
        self.visiting.pop();
        Ok(())
    }
    pub fn state(&self, index: usize, span: ast::Span) -> Expr {
        let state = &self.actor.state[index];
        self.state_value(index, state, self.actor.component.then_some(UseId(0)), span)
    }
    pub fn parameters(&self, name: &str) -> Option<&[ast::Parameter]> {
        self.actor.parameters(name).or_else(|| {
            self.scoped_declarations
                .get(name)
                .map(|a| a.parameters.as_slice())
        })
    }
    pub fn reference_named(&self, name: &str) -> bool {
        self.scoped_references.contains_key(name)
            || self.actor.references.iter().any(|r| r.name == name)
    }
    pub fn state_value(
        &self,
        index: usize,
        state: &ast::State,
        scope: Option<UseId>,
        span: ast::Span,
    ) -> Expr {
        let source = SourceRef::State {
            scope,
            index,
            name: state.field.name.clone(),
        };
        let dependencies = DepMap::single(
            format!("state:{}", state.field.name),
            Dependency {
                capture: true,
                source: source.clone(),
                span,
                via: NameSet::new(),
                control: false,
            },
        );
        Expr {
            origins: vec![],
            kind: ExprKind::Source(source),
            ty: state.field.ty.clone(),
            span,
            dependencies,
            derived_depth: 0,
            evaluation_depth: 1,
            computed_fields: NameSet::new(),
        }
    }
    pub fn expression(&mut self, source: &ast::Expr) -> Result<Expr, Diagnostic> {
        self.expression_at(source, 0)
    }
    /// Composition boundaries retain their source dependencies even when pure
    /// function specialization removes that argument from the evaluated body.
    pub fn retain_dependencies(
        &mut self,
        value: &mut Expr,
        reference: &Expr,
    ) -> Result<(), Diagnostic> {
        charge_metadata(
            &mut self.metadata_count,
            reference.dependencies.len() + reference.computed_fields.len(),
            value.span,
        )?;
        merge(&mut value.dependencies, &reference.dependencies, false);
        value
            .computed_fields
            .extend_from_set(&reference.computed_fields);
        value.derived_depth = value.derived_depth.max(reference.derived_depth);
        Ok(())
    }
    pub fn expression_expected(
        &mut self,
        source: &ast::Expr,
        expected: &ast::Type,
    ) -> Result<Expr, Diagnostic> {
        self.expression_context(source, 0, Some(expected))
    }
    fn expression_at(&mut self, source: &ast::Expr, depth: usize) -> Result<Expr, Diagnostic> {
        self.expression_context(source, depth, None)
    }
    fn expression_context(
        &mut self,
        source: &ast::Expr,
        depth: usize,
        context: Option<&ast::Type>,
    ) -> Result<Expr, Diagnostic> {
        for ty in &source.type_arguments {
            super::transfer::portable(self.program, ty, source.span, "explicit type argument")?;
        }
        if !source.type_arguments.is_empty()
            && !matches!(&source.kind, ast::ExprKind::Transform{name,..} if name=="group_by" && source.type_arguments.len()==1)
            && !matches!(&source.kind, ast::ExprKind::Call(n, _) if (n == "join" || n == "decode_json") && !self.program.functions.iter().any(|f| &f.name == n))
        {
            return Err(error(
                "GENERIC",
                "unknown or unspecialized type application",
                source.span,
            ));
        }
        if self.expression_depth >= crate::limits::resolution_depth() {
            return Err(resolution_depth_error(source.span));
        }
        self.expression_depth += 1;
        let result = self.resolve_expression(source, depth, context);
        self.expression_depth -= 1;
        let mut value = result.map_err(|error| {
            source
                .origins
                .iter()
                .fold(error.with_fallback_span(source.span), |error, origin| {
                    error.related_span("expanded from here", origin.span)
                })
        })?;
        if matches!(&value.ty, ast::Type::List(t) | ast::Type::Option(t) if **t == ast::Type::Anchor)
            || value.ty == ast::Type::Anchor
                && !(matches!(
                    &value.kind,
                    ExprKind::Source(_) | ExprKind::Reference { .. } | ExprKind::If(..)
                ) || matches!(&value.kind, ExprKind::Call(name, _) if name == "range_anchor" || name == "key_anchor" || name == "selection_anchor"))
        {
            return Err(error(
                "TYPE",
                "anchor is a view relationship, not a collection or computation value",
                source.span,
            ));
        }
        self.collection_feature |= matches!(&value.kind, ExprKind::Transform{name,..} if matches!(name.as_str(),"map_option"|"and_then"|"flat_map"|"filter_map"|"group_by"))
            || matches!(&value.kind, ExprKind::PairTransform { .. })
            || matches!(&value.kind, ExprKind::Call(n, args) if n.starts_with("$join:") || n == "item_at" || n == "drop" || (n == "split" && args[0].ty != ast::Type::Text));
        for origin in &source.origins {
            if !value.origins.contains(origin) {
                value.origins.push(origin.clone());
            }
        }
        if value.origins.len() > crate::limits::origin_chain() {
            return Err(error(
                "SOURCE_LIMIT",
                "expression expansion origin limit exceeded",
                source.span,
            ));
        }
        super::source::charge_origins(
            &mut self.expression_origin_work,
            value.origins.len(),
            source.span,
        )?;
        Ok(value)
    }
    fn resolve_expression(
        &mut self,
        source: &ast::Expr,
        depth: usize,
        context: Option<&ast::Type>,
    ) -> Result<Expr, Diagnostic> {
        use ast::{BinaryOp as B, ExprKind as A, Type, UnaryOp as U};
        if matches!(
            source.kind,
            A::Fold { .. }
                | A::PairTransform { .. }
                | A::Transform { .. }
                | A::Variant { .. }
                | A::AssociatedCall { .. }
                | A::Match { .. }
        ) {
            return self.composite(source, depth, context);
        }
        let span = source.span;
        if depth > crate::limits::resolution_depth() {
            return Err(resolution_depth_error(span));
        }
        let mut dependencies = DepMap::new();
        let mut derived_depth: u32 = 0;
        let mut computed_fields = NameSet::new();
        let mut evaluation_depth: u32 = 1;
        let (kind, ty) = match &source.kind {
            A::Index(base, key) => {
                let A::Name(name) = &base.kind else {
                    return Err(error(
                        "REFERENCE_LOOKUP",
                        "keyed lookup requires a declared reference registry",
                        span,
                    ));
                };
                return self.reference_value(name, Some(key), span, depth);
            }
            A::Fold { .. }
            | A::PairTransform { .. }
            | A::Transform { .. }
            | A::Variant { .. }
            | A::AssociatedCall { .. }
            | A::Match { .. } => {
                unreachable!()
            }
            A::Field(base, name) => {
                if let A::Name(root) = &base.kind {
                    if let Some(value) = self.locals.get(root) {
                        charge_clone(
                            value,
                            &mut self.metadata_count,
                            &mut self.expression_origin_work,
                            span,
                        )?;
                        let value = value.clone();
                        let ty = crate::types::field(self.program, &value.ty, name)?;
                        dependencies = value.dependencies.clone();
                        computed_fields = value.computed_fields.clone();
                        derived_depth = value.derived_depth;
                        evaluation_depth = value.evaluation_depth + 1;
                        (ExprKind::Field(Box::new(value), name.clone()), ty)
                    } else if self.actor.resources.iter().any(|r| &r.name == root) {
                        let r = self
                            .actor
                            .resources
                            .iter()
                            .find(|r| &r.name == root)
                            .unwrap();
                        if !self.policy.operations.contains_key(&r.operation) {
                            return Err(error("CAP_DENIED", &r.operation, span));
                        }
                        let ty = crate::resources::language::member(r, name)?;
                        let reference = SourceRef::Resource {
                            name: root.clone(),
                            member: name.clone(),
                        };
                        dependencies = DepMap::single(
                            format!("resource:{root}.{name}"),
                            Dependency {
                                capture: true,
                                source: reference.clone(),
                                span,
                                via: NameSet::new(),
                                control: false,
                            },
                        );
                        (ExprKind::Source(reference), ty)
                    } else if self.actor.actions.iter().any(|a| &a.name == root) {
                        let ty = match name.as_str() {
                            "pending" => Type::Bool,
                            "error" => Type::Option(Box::new(Type::Text)),
                            _ => return Err(error("UNKNOWN_FIELD", name, span)),
                        };
                        let reference = SourceRef::Action {
                            name: root.clone(),
                            member: name.clone(),
                        };
                        dependencies = DepMap::single(
                            format!("action:{root}.{name}"),
                            Dependency {
                                capture: true,
                                source: reference.clone(),
                                span,
                                via: NameSet::new(),
                                control: false,
                            },
                        );
                        (ExprKind::Source(reference), ty)
                    } else if self.program.data.iter().any(|d| &d.name == root) {
                        let source = ast::Expr {
                            type_arguments: vec![],
                            origins: vec![],
                            kind: A::Data(root.clone(), name.clone()),
                            span,
                        };
                        return self.expression_at(&source, depth + 1);
                    } else if !self.locals.contains_key(root)
                        && !self.scoped_states.contains_key(root)
                        && !self.actor.state.iter().any(|s| &s.field.name == root)
                        && !self.actor.derived.iter().any(|d| &d.name == root)
                    {
                        return Err(error(
                            "READ_DENIED",
                            "actors cannot read another actor state directly",
                            span,
                        ));
                    } else {
                        let value = self.expression_at(base, depth + 1)?;
                        let ty = crate::types::field(self.program, &value.ty, name)
                            .map_err(|e| e.at_span(span))?;
                        dependencies = value.dependencies.clone();
                        computed_fields = value.computed_fields.clone();
                        derived_depth = value.derived_depth;
                        evaluation_depth = value.evaluation_depth + 1;
                        (ExprKind::Field(Box::new(value), name.clone()), ty)
                    }
                } else {
                    let value = self.expression_at(base, depth + 1)?;
                    let ty = crate::types::field(self.program, &value.ty, name)?;
                    dependencies = value.dependencies.clone();
                    computed_fields = value.computed_fields.clone();
                    derived_depth = value.derived_depth;
                    evaluation_depth = value.evaluation_depth + 1;
                    (ExprKind::Field(Box::new(value), name.clone()), ty)
                }
            }
            A::Record(name, fields) | A::Patch(name, fields) => {
                let patch = matches!(&source.kind, A::Patch(..));
                let base = if name == "$with" {
                    self.locals.get("$base").cloned()
                } else {
                    None
                };
                let name = match &base {
                    Some(Expr {
                        ty: Type::Record(ty),
                        ..
                    }) => ty,
                    Some(_) => {
                        return Err(error("TYPE", "with requires an application record", span));
                    }
                    None => name,
                };
                let builtin = crate::language::builtins::record_for(self.program, name);
                let definition = self
                    .program
                    .records
                    .iter()
                    .find(|r| &r.name == name)
                    .or_else(|| {
                        if base.is_some() {
                            None
                        } else {
                            builtin.as_ref()
                        }
                    })
                    .ok_or_else(|| error("UNKNOWN_TYPE", name, span))?;
                let mut seen = BTreeSet::new();
                let mut out = vec![];
                let formatting_ctx = super::formatting::type_name(name);
                for (name, value) in fields {
                    if !seen.insert(name) {
                        return Err(error(
                            "DUPLICATE",
                            "duplicate record constructor field",
                            span,
                        ));
                    }
                    let expected = definition
                        .fields
                        .iter()
                        .find(|f| &f.name == name)
                        .ok_or_else(|| error("UNKNOWN_FIELD", name, span))?;
                    if formatting_ctx {
                        self.in_formatting_context += 1;
                    }
                    let resolved = self.expression_context(value, depth + 1, Some(&expected.ty));
                    if formatting_ctx {
                        self.in_formatting_context -= 1;
                    }
                    let value = resolved?;
                    if !crate::types::assignable(&value.ty, &expected.ty) {
                        return Err(error(
                            "TYPE",
                            format!("wrong type for field {name}"),
                            value.span,
                        ));
                    }
                    merge(&mut dependencies, &value.dependencies, false);
                    computed_fields.extend_from_set(&value.computed_fields);
                    derived_depth = derived_depth.max(value.derived_depth);
                    evaluation_depth = evaluation_depth.max(value.evaluation_depth + 1);
                    out.push((name.clone(), value));
                }
                if let Some(base) = &base {
                    // Replacements are already in written order. Only the
                    // untouched fields project from the eager, single base.
                    for field in &definition.fields {
                        if seen.contains(&field.name) {
                            continue;
                        }
                        charge_clone(
                            base,
                            &mut self.metadata_count,
                            &mut self.expression_origin_work,
                            span,
                        )?;
                        let mut value = base.clone();
                        value.kind = ExprKind::Field(Box::new(base.clone()), field.name.clone());
                        value.ty = field.ty.clone();
                        value.evaluation_depth += 1;
                        merge(&mut dependencies, &value.dependencies, false);
                        computed_fields.extend_from_set(&value.computed_fields);
                        derived_depth = derived_depth.max(value.derived_depth);
                        evaluation_depth = evaluation_depth.max(value.evaluation_depth + 1);
                        out.push((field.name.clone(), value));
                    }
                } else if !patch && fields.len() != definition.fields.len() {
                    return Err(error(
                        "TYPE",
                        "record constructors must supply every field, including explicit nulls",
                        span,
                    ));
                }
                if patch && !self.program.records.iter().any(|r| &r.name == name) {
                    return Err(error(
                        "TYPE",
                        "patch requires an editable application record",
                        span,
                    ));
                }
                let ty = Type::Record(name.clone());
                (
                    ExprKind::Record(out),
                    if patch { Type::Patch(Box::new(ty)) } else { ty },
                )
            }
            A::List(items) | A::Call(_, items) => {
                // Parsed callbacks have dedicated AST forms. Resolve declarations
                // before diagnosing calls such as map(xs, trim).
                if let A::Call(name, _) = &source.kind
                    && let Some(diagnostic) = missing_callback(self.program, name, span)
                {
                    return Err(diagnostic);
                }
                let mut out = vec![];
                let (call_all_fmt, callee_summary) = match &source.kind {
                    A::Call(name, _) => {
                        if super::formatting::is_formatting_call(self.program, name)
                            || super::formatting::type_name(name)
                        {
                            (true, None)
                        } else {
                            (
                                false,
                                self.fn_info.and_then(|info| info.summary(name.as_str())),
                            )
                        }
                    }
                    _ => (false, None),
                };
                for (index, value) in items.iter().enumerate() {
                    let expected = match &source.kind {
                        A::List(_) => match context {
                            Some(Type::List(item)) => Some(item.as_ref()),
                            _ => None,
                        },
                        A::Call(name, _) => self
                            .program
                            .functions
                            .iter()
                            .find(|f| &f.name == name)
                            .and_then(|f| f.parameters.get(index))
                            .map(|p| &p.ty),
                        _ => None,
                    };
                    let param_usage = callee_summary.and_then(|s| s.params.get(index));
                    let arg_fmt = call_all_fmt || param_usage.is_some_and(|u| u.feeds_formatting);
                    let arg_discarded = param_usage.is_some_and(|u| !u.runtime_used);
                    let suspend_for_discarded =
                        arg_discarded && !arg_fmt && self.compile_shared_functions.is_some();
                    let saved_shared = suspend_for_discarded.then(|| {
                        let prev = self.shared_functions;
                        self.shared_functions = self.compile_shared_functions;
                        prev
                    });
                    let saved_fold = suspend_for_discarded.then(|| {
                        let prev = self.in_fold_body;
                        self.in_fold_body = 0;
                        prev
                    });
                    let saved_fmt = suspend_for_discarded.then(|| {
                        let prev = self.in_formatting_context;
                        self.in_formatting_context = 0;
                        prev
                    });
                    if arg_fmt && !suspend_for_discarded {
                        self.in_formatting_context += 1;
                    }
                    let resolved = self.expression_context(value, depth + 1, expected);
                    if arg_fmt && !suspend_for_discarded {
                        self.in_formatting_context -= 1;
                    }
                    if let Some(prev) = saved_fmt {
                        self.in_formatting_context = prev;
                    }
                    if let Some(prev) = saved_fold {
                        self.in_fold_body = prev;
                    }
                    if let Some(prev) = saved_shared {
                        self.shared_functions = prev;
                    }
                    let value = resolved?;
                    if let A::Call(name, _) = &source.kind {
                        super::transfer::argument(self.program, name, &value.ty, value.span)?;
                    }
                    if value.ty == Type::Anchor {
                        return Err(error(
                            "TYPE",
                            "anchor cannot enter a collection or function call",
                            span,
                        ));
                    }
                    merge(&mut dependencies, &value.dependencies, false);
                    computed_fields.extend_from_set(&value.computed_fields);
                    derived_depth = derived_depth.max(value.derived_depth);
                    evaluation_depth = evaluation_depth.max(value.evaluation_depth + 1);
                    out.push(value);
                }
                if let A::Call(name, _) = &source.kind {
                    if let Some(function) = self.program.functions.iter().find(|f| &f.name == name)
                    {
                        if self.function_stack.contains(name)
                            || self.function_stack.len() >= crate::limits::function_depth()
                        {
                            return Err(error(
                                "FUNCTION_CYCLE",
                                "recursive/deep function calls are not supported",
                                span,
                            ));
                        }
                        if out.len() != function.parameters.len() {
                            return Err(error("TYPE", "function arity mismatch", span)
                                .related_span("function body defined here", function.body.span));
                        }
                        for (value, param) in out.iter().zip(&function.parameters) {
                            if !crate::types::assignable(&value.ty, &param.ty) {
                                return Err(error("TYPE", "function argument type mismatch", span)
                                    .related_span(
                                        "function body defined here",
                                        function.body.span,
                                    ));
                            }
                        }
                        if self.in_fold_body == 0
                            && self.in_formatting_context == 0
                            && let Some(shared) = self
                                .shared_functions
                                .and_then(|map| map.get(name))
                                .or_else(|| {
                                    (self.fallback_to_compile_shared > 0)
                                        .then(|| {
                                            self.compile_shared_functions
                                                .and_then(|map| map.get(name))
                                        })
                                        .flatten()
                                })
                        {
                            if self.function_stack.len() + shared.call_depth
                                > crate::limits::function_depth()
                            {
                                return Err(error(
                                    "FUNCTION_CYCLE",
                                    "recursive/deep function calls are not supported",
                                    span,
                                ));
                            }
                            self.collection_feature |= shared.collection_feature;
                            self.has_default_match |= shared.has_default_match;
                            let mut call_deps = DepMap::new();
                            let mut call_computed = NameSet::new();
                            let mut call_derived_depth: u32 = 0;
                            let mut call_eval_depth = shared.base_eval_depth as u32;
                            let mut arguments = Vec::with_capacity(shared.ir.parameters.len());
                            let mut p_depth_iter = shared.param_eval_depth.iter().copied();
                            for (((mut arg, param), &is_used), &is_control) in out
                                .into_iter()
                                .zip(&function.parameters)
                                .zip(&shared.param_used)
                                .zip(&shared.param_control)
                            {
                                if !is_used {
                                    continue;
                                }
                                let p_depth = p_depth_iter.next().flatten();
                                arg.ty = param.ty.clone();
                                merge(&mut call_deps, &arg.dependencies, is_control);
                                call_computed.extend_from_set(&arg.computed_fields);
                                call_derived_depth = call_derived_depth.max(arg.derived_depth);
                                let contrib = p_depth.map_or(arg.evaluation_depth + 1, |d| {
                                    (d as u32) + arg.evaluation_depth
                                });
                                call_eval_depth = call_eval_depth.max(contrib);
                                arguments.push(arg);
                            }
                            if call_eval_depth as usize > crate::limits::resolution_depth() {
                                return Err(resolution_depth_error(span));
                            }
                            charge_metadata(
                                &mut self.metadata_count,
                                1 + call_deps.len() + call_computed.len(),
                                span,
                            )?;
                            return Ok(Expr {
                                origins: vec![super::source::Origin {
                                    kind: super::source::OriginKind::FunctionCall,
                                    span,
                                }],
                                kind: ExprKind::UserCall {
                                    name: shared.emitted_name.clone(),
                                    arguments,
                                },
                                ty: function.result.clone(),
                                span,
                                dependencies: call_deps,
                                computed_fields: call_computed,
                                derived_depth: call_derived_depth,
                                evaluation_depth: call_eval_depth,
                            });
                        }
                        let saved = std::mem::take(&mut self.locals);
                        let environment = self.actor;
                        self.actor = super::environment::Environment::function(function);
                        let mut pending_bindings = Vec::new();
                        let mut visited_fmt = BTreeSet::from([name.clone()]);
                        let fn_summary = self.fn_info.and_then(|info| info.summary(name.as_str()));
                        let allow_let = self.in_formatting_context == 0
                            && !type_contains_ref_or_anchor(self.program, &function.result)
                            && !type_contains_formatting_option(self.program, &function.result)
                            && (fn_summary.is_some()
                                || !ast_calls_formatting(
                                    self.program,
                                    &function.body,
                                    &mut visited_fmt,
                                ));
                        for (param_idx, (parameter, mut value)) in
                            function.parameters.iter().zip(out).enumerate()
                        {
                            value.ty = parameter.ty.clone();
                            let param_feeds_fmt = fn_summary
                                .and_then(|s| s.params.get(param_idx))
                                .is_some_and(|u| u.feeds_formatting);
                            let bind_let = allow_let
                                && !param_feeds_fmt
                                && count_parameter_uses(&function.body, &parameter.name) >= 2
                                && !matches!(
                                    value.kind,
                                    ExprKind::Literal(_)
                                        | ExprKind::Source(SourceRef::Local { .. })
                                        | ExprKind::Reference { .. }
                                )
                                && !type_contains_ref_or_anchor(self.program, &value.ty)
                                && !type_contains_formatting_option(self.program, &value.ty);
                            if bind_let {
                                let prefix =
                                    if ast_must_eval(self.program, &function.body, &parameter.name)
                                    {
                                        "$let"
                                    } else {
                                        "$letlazy"
                                    };
                                let binding =
                                    format!("{prefix}{}_{}", self.binding_count, parameter.name);
                                self.binding_count += 1;
                                let mut local = crate::actions::local(
                                    &binding,
                                    parameter.ty.clone(),
                                    format!("$let:{binding}"),
                                    value.span,
                                );
                                local.evaluation_depth = value.evaluation_depth;
                                self.locals.insert(parameter.name.clone(), local);
                                pending_bindings.push((binding, value));
                            } else {
                                self.locals.insert(parameter.name.clone(), value);
                            }
                        }
                        self.function_stack.push(name.clone());
                        let result = self.expression_context(
                            &function.body,
                            depth + 1,
                            Some(&function.result),
                        );
                        self.function_stack.pop();
                        self.locals = saved;
                        self.actor = environment;
                        let mut result = result
                            .map_err(|error| error.related_span("function called here", span))?;
                        if !crate::types::assignable(&result.ty, &function.result) {
                            return Err(error("TYPE", "function result type mismatch", span));
                        }
                        result.ty = function.result.clone();
                        let mut retained = Vec::new();
                        for (binding, arg) in pending_bindings {
                            let key = format!("$let:{binding}");
                            if let Some(dep) = result.dependencies.remove(&key) {
                                merge(&mut result.dependencies, &arg.dependencies, dep.control);
                                result.computed_fields.extend_from_set(&arg.computed_fields);
                                result.derived_depth = result.derived_depth.max(arg.derived_depth);
                                result.evaluation_depth =
                                    result.evaluation_depth.max(arg.evaluation_depth + 1);
                                retained.push((binding, arg));
                            }
                        }
                        result.origins.push(super::source::Origin {
                            kind: super::source::OriginKind::FunctionCall,
                            span,
                        });
                        if !retained.is_empty() {
                            if result.evaluation_depth as usize > crate::limits::resolution_depth()
                            {
                                return Err(resolution_depth_error(span));
                            }
                            charge_metadata(
                                &mut self.metadata_count,
                                1 + result.dependencies.len() + result.computed_fields.len(),
                                span,
                            )?;
                            let origins = result.origins.clone();
                            let dependencies = result.dependencies.clone();
                            let computed_fields = result.computed_fields.clone();
                            let derived_depth = result.derived_depth;
                            let evaluation_depth = result.evaluation_depth;
                            let ty = result.ty.clone();
                            return Ok(Expr {
                                origins,
                                kind: ExprKind::Let {
                                    bindings: retained,
                                    body: Box::new(result),
                                },
                                ty,
                                span,
                                dependencies,
                                computed_fields,
                                derived_depth,
                                evaluation_depth,
                            });
                        }
                        return Ok(result);
                    }
                    let mut ir_name: Option<String> = None;
                    let ty = match (name.as_str(), out.as_slice()) {
                        (name, _) if super::formatting::is_formatting_call(self.program, name) => {
                            super::formatting::infer(self.program, name, &out)
                                .map_err(|error| error.at_span(span))?
                        }
                        (n, _) if crate::forms::language::BUILTINS.contains(&n) => {
                            crate::forms::language::infer(self.program, n, &out)?
                        }
                        ("changes", [a, b])
                            if a.ty == b.ty
                                && matches!(&a.ty,Type::Record(n) if self.program.records.iter().any(|r|&r.name==n)) =>
                        {
                            Type::Patch(Box::new(a.ty.clone()))
                        }
                        ("patch_empty", [a]) if matches!(a.ty, Type::Patch(_)) => Type::Bool,
                        (n, [a])
                            if crate::values::scalar(self.program, &Type::Record(n.into()))
                                .is_some() =>
                        {
                            let target_scalar =
                                crate::values::scalar(self.program, &Type::Record(n.into()))
                                    .unwrap();
                            if crate::values::text_type(self.program, &a.ty) {
                                Type::Option(Box::new(Type::Record(n.into())))
                            } else {
                                match (target_scalar, &a.ty) {
                                    (crate::values::Scalar::Integer { .. }, Type::Number) => {
                                        ir_name = Some(format!("$from_number:{n}"));
                                        Type::Option(Box::new(Type::Record(n.into())))
                                    }
                                    (
                                        crate::values::Scalar::Integer {
                                            bits: dst_bits,
                                            signed: dst_signed,
                                        },
                                        src_ty,
                                    ) if matches!(
                                        crate::values::scalar(self.program, src_ty),
                                        Some(crate::values::Scalar::Integer { .. })
                                    ) =>
                                    {
                                        let Some(crate::values::Scalar::Integer {
                                            bits: src_bits,
                                            signed: src_signed,
                                        }) = crate::values::scalar(self.program, src_ty)
                                        else {
                                            unreachable!()
                                        };
                                        let (src_min, src_max) = crate::values::convert::int_bounds(
                                            *src_bits,
                                            *src_signed,
                                        );
                                        let (dst_min, dst_max) = crate::values::convert::int_bounds(
                                            *dst_bits,
                                            *dst_signed,
                                        );
                                        ir_name = Some(format!("$conv_int:{n}"));
                                        if dst_min <= src_min && src_max <= dst_max {
                                            Type::Record(n.into())
                                        } else {
                                            Type::Option(Box::new(Type::Record(n.into())))
                                        }
                                    }
                                    (
                                        crate::values::Scalar::Decimal {
                                            precision: dst_p,
                                            scale: dst_s,
                                        },
                                        src_ty,
                                    ) if matches!(
                                        crate::values::scalar(self.program, src_ty),
                                        Some(crate::values::Scalar::Integer { .. })
                                    ) =>
                                    {
                                        let Some(crate::values::Scalar::Integer {
                                            bits: src_bits,
                                            signed: src_signed,
                                        }) = crate::values::scalar(self.program, src_ty)
                                        else {
                                            unreachable!()
                                        };
                                        let max_digits = crate::values::convert::int_max_digits(
                                            *src_bits,
                                            *src_signed,
                                        );
                                        ir_name = Some(format!("$int_to_dec:{n}"));
                                        if dst_p - dst_s >= max_digits {
                                            Type::Record(n.into())
                                        } else {
                                            Type::Option(Box::new(Type::Record(n.into())))
                                        }
                                    }
                                    (
                                        crate::values::Scalar::Decimal {
                                            precision: dst_p,
                                            scale: dst_s,
                                        },
                                        src_ty,
                                    ) if matches!(
                                        crate::values::scalar(self.program, src_ty),
                                        Some(crate::values::Scalar::Decimal { .. })
                                    ) =>
                                    {
                                        let Some(crate::values::Scalar::Decimal {
                                            precision: src_p,
                                            scale: src_s,
                                        }) = crate::values::scalar(self.program, src_ty)
                                        else {
                                            unreachable!()
                                        };
                                        if dst_s >= src_s && (dst_p - dst_s) >= (src_p - src_s) {
                                            ir_name = Some(format!("$widen_dec:{n}"));
                                            Type::Record(n.into())
                                        } else {
                                            return Err(error(
                                                "TYPE",
                                                format!(
                                                    "narrowing or rescaling decimal into {n} requires {n}::rescale(d, rounding)"
                                                ),
                                                span,
                                            ));
                                        }
                                    }
                                    _ => {
                                        return Err(error(
                                            "TYPE",
                                            format!("unknown function or invalid arguments: {n}"),
                                            span,
                                        ));
                                    }
                                }
                            }
                        }
                        ("number", [a]) => {
                            if crate::values::text_type(self.program, &a.ty) {
                                ir_name = Some("$parse_number".into());
                                Type::Option(Box::new(Type::Number))
                            } else if a.ty == Type::Number {
                                return Ok(out.remove(0));
                            } else if let Some(s) = crate::values::scalar(self.program, &a.ty) {
                                match s {
                                    crate::values::Scalar::Integer { bits, .. } if *bits <= 32 => {
                                        ir_name = Some("$to_number".into());
                                        Type::Number
                                    }
                                    crate::values::Scalar::Decimal { precision, scale }
                                        if *scale == 0 && *precision <= 15 =>
                                    {
                                        ir_name = Some("$to_number".into());
                                        Type::Number
                                    }
                                    crate::values::Scalar::Integer { .. }
                                    | crate::values::Scalar::Decimal { .. } => {
                                        return Err(error(
                                            "TYPE",
                                            "number() is lossless only for Int8/16/32 or scale-0 precision<=15 decimals; use exact_number(x) or approx_number(x)",
                                            span,
                                        ));
                                    }
                                    _ => {
                                        return Err(error(
                                            "TYPE",
                                            "number() requires text, number, or a small integer/decimal scalar",
                                            span,
                                        ));
                                    }
                                }
                            } else {
                                return Err(error(
                                    "TYPE",
                                    "number() requires text, number, or a small integer/decimal scalar",
                                    span,
                                ));
                            }
                        }
                        ("exact_number", [a])
                            if !self.program.scalars.contains_key("exact_number")
                                && matches!(
                                    crate::values::scalar(self.program, &a.ty),
                                    Some(
                                        crate::values::Scalar::Integer { .. }
                                            | crate::values::Scalar::Decimal { .. }
                                    )
                                ) =>
                        {
                            ir_name = Some("$exact_number".into());
                            Type::Option(Box::new(Type::Number))
                        }
                        ("approx_number", [a])
                            if !self.program.scalars.contains_key("approx_number")
                                && matches!(
                                    crate::values::scalar(self.program, &a.ty),
                                    Some(
                                        crate::values::Scalar::Integer { .. }
                                            | crate::values::Scalar::Decimal { .. }
                                    )
                                ) =>
                        {
                            if let Some(crate::values::Scalar::Decimal { precision, scale }) =
                                crate::values::scalar(self.program, &a.ty)
                                && precision.saturating_sub(*scale) > 308
                            {
                                return Err(error(
                                    "TYPE",
                                    "approx_number() requires decimal precision - scale <= 308 to guarantee a finite number",
                                    span,
                                ));
                            }
                            ir_name = Some("$approx_number".into());
                            Type::Number
                        }
                        ("bool", [a]) if crate::values::text_type(self.program, &a.ty) => {
                            ir_name = Some("$parse_bool".into());
                            Type::Option(Box::new(Type::Bool))
                        }
                        ("trunc", [a])
                            if !self.program.scalars.contains_key("trunc")
                                && a.ty == Type::Number =>
                        {
                            Type::Number
                        }
                        ("to_fixed", [a, b])
                            if !self.program.scalars.contains_key("to_fixed")
                                && a.ty == Type::Number
                                && b.ty == Type::Number =>
                        {
                            ir_name = Some("$to_fixed".into());
                            Type::Option(Box::new(Type::Text))
                        }
                        ("try_text", [a])
                            if !self.program.scalars.contains_key("try_text")
                                && (matches!(a.ty, Type::Text | Type::Number | Type::Bool)
                                    || crate::values::scalar(self.program, &a.ty).is_some()) =>
                        {
                            ir_name = Some("$try_text".into());
                            Type::Option(Box::new(Type::Text))
                        }
                        ("epoch_ms", [a])
                            if !self.program.scalars.contains_key("epoch_ms")
                                && matches!(
                                    crate::values::scalar(self.program, &a.ty),
                                    Some(crate::values::Scalar::Instant)
                                ) =>
                        {
                            ir_name = Some("$epoch_ms".into());
                            Type::Number
                        }
                        ("date_parts", [a])
                            if !self.program.scalars.contains_key("date_parts")
                                && matches!(
                                    crate::values::scalar(self.program, &a.ty),
                                    Some(crate::values::Scalar::Date)
                                ) =>
                        {
                            if super::builtins::fallback_record(self.program, "DateParts").is_none()
                            {
                                return Err(error(
                                    "TYPE",
                                    "date_parts requires the built-in DateParts record, which is shadowed by a user type declaration",
                                    span,
                                ));
                            }
                            ir_name = Some("$date_parts".into());
                            Type::Record("DateParts".into())
                        }
                        ("format_radix", [a, b])
                            if !self.program.scalars.contains_key("format_radix")
                                && (a.ty == Type::Number
                                    || matches!(
                                        crate::values::scalar(self.program, &a.ty),
                                        Some(crate::values::Scalar::Integer { .. })
                                    ))
                                && b.ty == Type::Number =>
                        {
                            ir_name = Some("$format_radix".into());
                            Type::Option(Box::new(Type::Text))
                        }
                        ("code_point_at", [a, b])
                            if !self.program.scalars.contains_key("code_point_at")
                                && crate::values::text_type(self.program, &a.ty)
                                && b.ty == Type::Number =>
                        {
                            ir_name = Some("$code_point_at".into());
                            Type::Option(Box::new(Type::Number))
                        }
                        ("from_code_point", [a])
                            if !self.program.scalars.contains_key("from_code_point")
                                && a.ty == Type::Number =>
                        {
                            ir_name = Some("$from_code_point".into());
                            Type::Option(Box::new(Type::Text))
                        }
                        ("decode_json", [a])
                            if !self.program.scalars.contains_key("decode_json")
                                && matches!(
                                    crate::values::scalar(self.program, &a.ty),
                                    Some(crate::values::Scalar::Json)
                                ) =>
                        {
                            let [target] = source.type_arguments.as_slice() else {
                                return Err(error(
                                    "TYPE",
                                    "decode_json requires one explicit target type argument, e.g. decode_json::<T>(j)",
                                    span,
                                ));
                            };
                            validate_decode_json_target(self.program, target, span)?;
                            if !is_json_wire_type(self.program, target, false) {
                                return Err(error(
                                    "TYPE",
                                    "decode_json target type must be a non-option Wire type",
                                    span,
                                ));
                            }
                            ir_name = Some("$decode_json".into());
                            Type::Option(Box::new(target.clone()))
                        }
                        ("checked_add" | "checked_sub", [a, b])
                            if a.ty == b.ty
                                && matches!(
                                    crate::values::scalar(self.program, &a.ty),
                                    Some(
                                        crate::values::Scalar::Integer { .. }
                                            | crate::values::Scalar::Decimal { .. }
                                    )
                                ) =>
                        {
                            Type::Option(Box::new(a.ty.clone()))
                        }
                        ("checked_scale", [a, b])
                            if matches!(
                                crate::values::scalar(self.program, &a.ty),
                                Some(
                                    crate::values::Scalar::Integer { .. }
                                        | crate::values::Scalar::Decimal { .. }
                                )
                            ) && (b.ty == Type::Number
                                || matches!(
                                    crate::values::scalar(self.program, &b.ty),
                                    Some(crate::values::Scalar::Integer { .. })
                                )) =>
                        {
                            Type::Option(Box::new(a.ty.clone()))
                        }
                        ("add_days" | "add_months", [a, b])
                            if matches!(
                                crate::values::scalar(self.program, &a.ty),
                                Some(crate::values::Scalar::Date)
                            ) && b.ty == Type::Number =>
                        {
                            Type::Option(Box::new(a.ty.clone()))
                        }
                        ("add_seconds", [a, b])
                            if matches!(
                                crate::values::scalar(self.program, &a.ty),
                                Some(crate::values::Scalar::Instant)
                            ) && b.ty == Type::Number =>
                        {
                            Type::Option(Box::new(a.ty.clone()))
                        }
                        ("start_of_month" | "end_of_month", [a])
                            if matches!(
                                crate::values::scalar(self.program, &a.ty),
                                Some(crate::values::Scalar::Date)
                            ) =>
                        {
                            a.ty.clone()
                        }
                        ("days_in_month", [a, b])
                            if a.ty == Type::Number && b.ty == Type::Number =>
                        {
                            Type::Option(Box::new(Type::Number))
                        }
                        ("diff_days", [a, b])
                            if a.ty == b.ty
                                && matches!(
                                    crate::values::scalar(self.program, &a.ty),
                                    Some(crate::values::Scalar::Date)
                                ) =>
                        {
                            Type::Number
                        }
                        ("diff_seconds", [a, b])
                            if a.ty == b.ty
                                && matches!(
                                    crate::values::scalar(self.program, &a.ty),
                                    Some(crate::values::Scalar::Instant)
                                ) =>
                        {
                            Type::Number
                        }
                        ("starts_with" | "ends_with", [a, b])
                            if crate::values::text_type(self.program, &a.ty)
                                && crate::values::text_type(self.program, &b.ty) =>
                        {
                            Type::Bool
                        }
                        ("replace", [a, b, c])
                            if [a, b, c]
                                .iter()
                                .all(|v| crate::values::text_type(self.program, &v.ty)) =>
                        {
                            a.ty.clone()
                        }
                        ("compare", [a, b])
                            if a.ty == b.ty && crate::values::ordered(self.program, &a.ty) =>
                        {
                            Type::Number
                        }
                        (
                            "trim" | "trim_start" | "trim_end" | "lower_ascii" | "upper_ascii",
                            [a],
                        ) if crate::values::text_type(self.program, &a.ty) => a.ty.clone(),
                        ("join", [a, b]) if b.ty == Type::Text => {
                            let Type::List(item) = &a.ty else {
                                return Err(error("TYPE", "join requires a list of text", span));
                            };
                            if !crate::values::text_type(self.program, item)
                                && !(**item == Type::Never && !source.type_arguments.is_empty())
                            {
                                return Err(error(
                                    "TYPE",
                                    "join requires plain or named text elements",
                                    span,
                                ));
                            }
                            if source.type_arguments.is_empty() {
                                *item.clone()
                            } else {
                                let [target] = source.type_arguments.as_slice() else {
                                    return Err(error(
                                        "TYPE",
                                        "typed join requires one named text result type",
                                        span,
                                    ));
                                };
                                if !matches!(target, Type::Record(_))
                                    || !crate::values::text_type(self.program, target)
                                    || !(matches!(**item, Type::Text | Type::Never)
                                        || item.as_ref() == target)
                                {
                                    return Err(error(
                                        "TYPE",
                                        "typed join requires list<text> or list<T> and a named text result T",
                                        span,
                                    ));
                                }
                                target.clone()
                            }
                        }
                        ("split", [a, b])
                            if crate::values::text_type(self.program, &a.ty)
                                && b.ty == Type::Text =>
                        {
                            Type::List(Box::new(a.ty.clone()))
                        }
                        ("substring", [a, b, c])
                            if crate::values::text_type(self.program, &a.ty)
                                && b.ty == Type::Number
                                && c.ty == Type::Number =>
                        {
                            Type::Text
                        }
                        ("take" | "drop", [a, b])
                            if matches!(a.ty, Type::List(_)) && b.ty == Type::Number =>
                        {
                            a.ty.clone()
                        }
                        ("item_at", [a, b]) if b.ty == Type::Number => {
                            let Type::List(item) = &a.ty else {
                                return Err(error("TYPE", "item_at requires a list", span));
                            };
                            if matches!(item.as_ref(), Type::Option(_) | Type::Null) {
                                return Err(error(
                                    "TYPE",
                                    "item_at requires non-nullable elements; wrap optional values in a record to distinguish a present null from a missing item",
                                    span,
                                ));
                            }
                            Type::Option(item.clone())
                        }
                        ("chunk", [a, b])
                            if matches!(a.ty, Type::List(_)) && b.ty == Type::Number =>
                        {
                            Type::List(Box::new(a.ty.clone()))
                        }
                        ("value_or", [a, b]) => {
                            let Type::Option(inner) = &a.ty else {
                                return Err(error("TYPE", "value_or expects option<T>", span));
                            };
                            if !crate::types::assignable(&b.ty, inner) {
                                return Err(error("TYPE", "value_or fallback must match T", span));
                            }
                            *inner.clone()
                        }
                        ("reverse", [a]) if matches!(a.ty, Type::List(_)) => a.ty.clone(),
                        ("flatten", [a]) if matches!(&a.ty,Type::List(inner) if matches!(**inner,Type::List(_))) =>
                        {
                            let Type::List(inner) = &a.ty else {
                                unreachable!()
                            };
                            *inner.clone()
                        }
                        ("append", [a, b]) if matches!(&a.ty,Type::List(t) if crate::types::assignable(&b.ty,t)) => {
                            a.ty.clone()
                        }
                        ("round", [a]) if a.ty == Type::Number => Type::Number,
                        (
                            "abs" | "floor" | "ceil" | "sqrt" | "log" | "log10" | "exp" | "sin"
                            | "cos" | "tan",
                            [a],
                        ) if a.ty == Type::Number => Type::Number,
                        ("min" | "max" | "pow" | "atan2", [a, b])
                            if a.ty == Type::Number && b.ty == Type::Number =>
                        {
                            Type::Number
                        }
                        ("clamp", [a, b, c])
                            if a.ty == Type::Number
                                && b.ty == Type::Number
                                && c.ty == Type::Number =>
                        {
                            Type::Number
                        }
                        ("pi", []) => Type::Number,
                        ("has_value", [a]) if matches!(a.ty, Type::Option(_)) => Type::Bool,
                        ("selection_anchor", [host])
                            if self.program.native_profile
                                && matches!(&host.ty, Type::ElementRef(kind) if super::anchors::target(*kind, name).is_some()) =>
                        {
                            Type::Anchor
                        }
                        ("range_anchor" | "key_anchor", [host, target])
                            if self.program.native_profile
                                && matches!(&host.ty, Type::ElementRef(kind) if super::anchors::target(*kind, name).is_some()) =>
                        {
                            let ty = match &target.ty {
                                Type::Option(t) => t.as_ref(),
                                t => t,
                            };
                            let valid = if name == "range_anchor" {
                                super::anchors::range_type(self.program, ty)
                            } else {
                                *ty == Type::Text
                            };
                            if !valid {
                                return Err(error(
                                    "TYPE",
                                    "anchor target requires a reader Range or text key (option allowed)",
                                    span,
                                ));
                            }
                            Type::Anchor
                        }
                        ("range_anchor" | "key_anchor", _) => {
                            return Err(error(
                                "TYPE",
                                format!(
                                    "{name} requires a retired reader adapter. Use an element reference. Registered editor hosts support selection_anchor(editor)"
                                ),
                                span,
                            ));
                        }
                        ("selection_anchor", _) => {
                            return Err(error(
                                "TYPE",
                                "selection_anchor requires one element_ref<editor> in web-uix-1",
                                span,
                            ));
                        }
                        ("contains", [a, b])
                            if crate::values::text_type(self.program, &a.ty)
                                && crate::values::text_type(self.program, &b.ty) =>
                        {
                            Type::Bool
                        }
                        ("text", [a])
                            if matches!(a.ty, Type::Text | Type::Number | Type::Bool)
                                || crate::values::scalar(self.program, &a.ty).is_some() =>
                        {
                            Type::Text
                        }
                        _ => {
                            return Err(error(
                                "TYPE",
                                super::calls::lookup(name).map_or_else(
                                    || format!("unknown function or invalid arguments: {name}"),
                                    |call| {
                                        format!(
                                            "invalid arguments for {name}, expected {}",
                                            call.signature
                                        )
                                    },
                                ),
                                span,
                            ));
                        }
                    };
                    let folded = if super::formatting::is_formatting_call(self.program, name) {
                        super::formatting::fold(self.program, name, &out)
                            .map_err(|error| error.at_span(span))?
                    } else {
                        None
                    };
                    (
                        if let Some(value) = folded {
                            ExprKind::Literal(value)
                        } else {
                            ExprKind::Call(
                                if let Some(explicit) = ir_name {
                                    explicit
                                } else if name == "join" && !source.type_arguments.is_empty() {
                                    let Type::Record(target) = &ty else {
                                        unreachable!("checked named text")
                                    };
                                    format!("$join:{target}")
                                } else if crate::values::scalar(
                                    self.program,
                                    &Type::Record(name.clone()),
                                )
                                .is_some()
                                {
                                    format!("$parse:{name}")
                                } else {
                                    name.clone()
                                },
                                out,
                            )
                        },
                        ty,
                    )
                } else {
                    if out.len() > crate::limits::list_items() {
                        return Err(error(
                            "IR_SIZE",
                            format!("list literal exceeds {} items", crate::limits::list_items()),
                            span,
                        ));
                    }
                    let item = out.first().map_or(Type::Never, |v| v.ty.clone());
                    if out.iter().any(|v| v.ty != item) {
                        return Err(error("TYPE", "list items must have one type", span));
                    }
                    (ExprKind::List(out), Type::List(Box::new(item)))
                }
            }
            A::Literal(value) => {
                if matches!(value, ast::Value::Text(s) if s.len() > crate::limits::text_bytes()) {
                    return Err(error(
                        "VALUE_SIZE",
                        format!("text exceeds {} UTF-8 bytes", crate::limits::text_bytes()),
                        span,
                    ));
                }
                if matches!(value, ast::Value::Number(n) if !n.is_finite()) {
                    return Err(error("TYPE", "number must be finite", span));
                }
                (ExprKind::Literal(value.clone()), value.ty())
            }
            A::Name(name) => {
                if let Some(value) = self.locals.get(name) {
                    charge_clone(
                        value,
                        &mut self.metadata_count,
                        &mut self.expression_origin_work,
                        span,
                    )?;
                    let mut value = value.clone();
                    value.origins.push(super::source::Origin {
                        kind: super::source::OriginKind::Substitution,
                        span: value.span,
                    });
                    value.span = span;
                    return Ok(value);
                } else if self.scoped_references.contains_key(name)
                    || self.actor.references.iter().any(|r| &r.name == name)
                {
                    return self.reference_value(name, None, span, depth);
                } else if let Some((scope, state)) = self.scoped_states.get(name) {
                    return Ok(self.state_value(0, state, Some(*scope), span));
                } else if let Some(index) =
                    self.actor.state.iter().position(|s| &s.field.name == name)
                {
                    let state = self.state(index, span);
                    dependencies = state.dependencies;
                    (state.kind, state.ty)
                } else if let Some(index) = self.actor.derived.iter().position(|d| &d.name == name)
                {
                    self.derive(index, span)?;
                    let meta = self.derived_meta[index].as_ref().unwrap();
                    derived_depth = meta.derived_depth + 1;
                    evaluation_depth = meta.evaluation_depth + 1;
                    computed_fields = meta.use_computed_fields.clone();
                    dependencies = meta.use_dependencies.clone();
                    (
                        ExprKind::Derived {
                            index,
                            name: name.clone(),
                        },
                        meta.ty.clone(),
                    )
                } else if let Some(asset) =
                    self.program.assets.iter().find(|asset| &asset.name == name)
                {
                    (
                        ExprKind::Literal(ast::Value::Text(crate::assets::source::symbol(
                            self.program,
                            asset,
                        ))),
                        ast::Type::Asset(asset.kind),
                    )
                } else {
                    let mut message =
                        format!("unknown local or computed field {}.{name}", self.actor.name);
                    if let Some((left, right)) = name.rsplit_once('-')
                        && !left.is_empty()
                        && !right.is_empty()
                    {
                        message.push_str(&format!(". Hyphens are part of a name. For subtraction use spaces: {left} - {right}"));
                    }
                    return Err(error("UNKNOWN_STATE", message, span));
                }
            }
            A::Data(store, field) => {
                if !self.actor.reads.contains(store) {
                    return Err(error(
                        "READ_DENIED",
                        format!("{} cannot read {store}", self.actor.name),
                        span,
                    ));
                }
                let store_index = self
                    .program
                    .data
                    .iter()
                    .position(|d| &d.name == store)
                    .ok_or_else(|| error("UNKNOWN_DATA", store, span))?;
                let data = &self.program.data[store_index];
                let field_index = data
                    .fields
                    .iter()
                    .position(|f| &f.name == field)
                    .ok_or_else(|| error("UNKNOWN_FIELD", format!("{store}.{field}"), span))?;
                let reference = SourceRef::Data {
                    store_index,
                    field_index,
                    store: store.clone(),
                    field: field.clone(),
                };
                dependencies = DepMap::single(
                    format!("{store}.{field}"),
                    Dependency {
                        capture: true,
                        source: reference.clone(),
                        span,
                        via: NameSet::new(),
                        control: false,
                    },
                );
                (
                    ExprKind::Source(reference),
                    data.fields[field_index].ty.clone(),
                )
            }
            A::Length(value) | A::Unary(_, value) => {
                let value = self.expression_at(value, depth + 1)?;
                let (expected, result) = match &source.kind {
                    A::Length(_) => (Type::Text, Type::Number),
                    A::Unary(U::Not, _) => (Type::Bool, Type::Bool),
                    _ => (Type::Number, Type::Number),
                };
                if value.ty != expected
                    && !(matches!(&source.kind, A::Length(_))
                        && (matches!(value.ty, Type::List(_))
                            || crate::values::text_type(self.program, &value.ty)))
                {
                    return Err(error(
                        "TYPE",
                        format!("operator expects {expected:?}, got {:?}", value.ty),
                        span,
                    ));
                }
                dependencies = value.dependencies.clone();
                derived_depth = value.derived_depth;
                evaluation_depth = value.evaluation_depth + 1;
                computed_fields = value.computed_fields.clone();
                let kind = match &source.kind {
                    A::Length(_) => ExprKind::Length(Box::new(value)),
                    A::Unary(op, _) => ExprKind::Unary(*op, Box::new(value)),
                    _ => unreachable!(),
                };
                (kind, result)
            }
            A::Binary(op, left, right) => {
                let left = self.expression_at(left, depth + 1)?;
                let right = self.expression_at(right, depth + 1)?;
                for operand in [&left, &right] {
                    super::transfer::portable(
                        self.program,
                        &operand.ty,
                        operand.span,
                        "binary operand",
                    )?;
                }
                let result = match op {
                    B::Add
                        if left.ty == right.ty && matches!(left.ty, Type::Text | Type::Number) =>
                    {
                        left.ty.clone()
                    }
                    B::Subtract | B::Multiply | B::Divide
                        if left.ty == Type::Number && right.ty == Type::Number =>
                    {
                        Type::Number
                    }
                    B::Equal | B::NotEqual
                        if (left.ty == right.ty
                            && matches!(
                                left.ty,
                                Type::Text | Type::Number | Type::Bool | Type::Null
                            ))
                            || (left.ty == Type::Null && matches!(right.ty, Type::Option(_)))
                            || (right.ty == Type::Null && matches!(left.ty, Type::Option(_))) =>
                    {
                        Type::Bool
                    }
                    B::Less | B::LessEqual | B::Greater | B::GreaterEqual
                        if left.ty == Type::Number && right.ty == Type::Number =>
                    {
                        Type::Bool
                    }
                    B::And | B::Or if left.ty == Type::Bool && right.ty == Type::Bool => Type::Bool,
                    _ => {
                        return Err(error(
                            "TYPE",
                            format!("{op:?} cannot combine {:?} and {:?}", left.ty, right.ty),
                            span,
                        ));
                    }
                };
                merge(
                    &mut dependencies,
                    &left.dependencies,
                    matches!(op, B::And | B::Or),
                );
                merge(&mut dependencies, &right.dependencies, false);
                derived_depth = left.derived_depth.max(right.derived_depth);
                evaluation_depth = 1 + left.evaluation_depth.max(right.evaluation_depth);
                computed_fields = left.computed_fields.clone();
                computed_fields.extend_from_set(&right.computed_fields);
                (
                    ExprKind::Binary(*op, Box::new(left), Box::new(right)),
                    result,
                )
            }
            A::If(condition, yes, no) => {
                let condition = self.expression_at(condition, depth + 1)?;
                let mut yes = self.expression_context(yes, depth + 1, context)?;
                let mut no = self.expression_context(no, depth + 1, context)?;
                if condition.ty != Type::Bool {
                    return Err(error("TYPE", "if condition must be bool", condition.span));
                }
                // Keep the concrete arm types when joining T and option<T>.
                // Flow lowering needs the source of the implicit Some lift,
                // and backend calls need their actual (non-option) result type.
                let ty = if context == Some(&Type::Anchor)
                    && crate::types::assignable(&yes.ty, &Type::Anchor)
                    && crate::types::assignable(&no.ty, &Type::Anchor)
                {
                    yes.ty = Type::Anchor;
                    no.ty = Type::Anchor;
                    Type::Anchor
                } else if crate::types::assignable(&yes.ty, &no.ty) {
                    if !matches!(no.ty, Type::Option(_)) {
                        yes.ty = no.ty.clone();
                    }
                    no.ty.clone()
                } else if crate::types::assignable(&no.ty, &yes.ty) {
                    if !matches!(yes.ty, Type::Option(_)) {
                        no.ty = yes.ty.clone();
                    }
                    yes.ty.clone()
                } else if yes.ty == Type::Null {
                    Type::Option(Box::new(no.ty.clone()))
                } else if no.ty == Type::Null {
                    Type::Option(Box::new(yes.ty.clone()))
                } else {
                    return Err(error(
                        "TYPE",
                        format!("if branches differ: {:?} and {:?}", yes.ty, no.ty),
                        span,
                    ));
                };
                merge(&mut dependencies, &condition.dependencies, true);
                merge(&mut dependencies, &yes.dependencies, false);
                merge(&mut dependencies, &no.dependencies, false);
                derived_depth = condition
                    .derived_depth
                    .max(yes.derived_depth)
                    .max(no.derived_depth);
                evaluation_depth = 1 + condition
                    .evaluation_depth
                    .max(yes.evaluation_depth)
                    .max(no.evaluation_depth);
                computed_fields = condition.computed_fields.clone();
                computed_fields.extend_from_set(&yes.computed_fields);
                computed_fields.extend_from_set(&no.computed_fields);
                (
                    ExprKind::If(Box::new(condition), Box::new(yes), Box::new(no)),
                    ty,
                )
            }
        };
        if evaluation_depth as usize > crate::limits::resolution_depth() {
            return Err(resolution_depth_error(span));
        }
        charge_metadata(
            &mut self.metadata_count,
            1 + dependencies.len() + computed_fields.len(),
            span,
        )?;
        Ok(Expr {
            origins: vec![],
            kind,
            ty,
            span,
            dependencies,
            derived_depth,
            evaluation_depth,
            computed_fields,
        })
    }
    fn reference_value(
        &mut self,
        name: &str,
        key: Option<&ast::Expr>,
        span: ast::Span,
        depth: usize,
    ) -> Result<Expr, Diagnostic> {
        if self.locals.contains_key(name) {
            return Err(error(
                "REFERENCE_LOOKUP",
                "a local value is not a keyed reference registry",
                span,
            ));
        }
        let (scope, index, declaration) =
            if let Some((scope, index, r)) = self.scoped_references.get(name) {
                (Some(*scope), *index, r.clone())
            } else if let Some((index, r)) = self
                .actor
                .references
                .iter()
                .enumerate()
                .find(|(_, r)| r.name == name)
            {
                (self.actor.component.then_some(UseId(0)), index, r.clone())
            } else {
                return Err(error(
                    "REFERENCE_LOOKUP",
                    "keyed lookup requires a declared reference registry",
                    span,
                ));
            };
        let key = match (key, &declaration.key) {
            (None, None) => None,
            (Some(key), Some(expected)) => {
                let key = self.expression_at(key, depth + 1)?;
                if !crate::types::assignable(&key.ty, expected) {
                    return Err(error(
                        "REFERENCE_KEY",
                        "reference key must match the registry's declared key type",
                        key.span,
                    ));
                }
                Some(Box::new(key))
            }
            _ => {
                return Err(error(
                    "REFERENCE_LOOKUP",
                    "only keyed references accept a key, and every registry lookup requires one",
                    span,
                ));
            }
        };
        let key_metadata = key.as_deref();
        charge_metadata(
            &mut self.metadata_count,
            1 + usize::from(scope.is_some())
                + key_metadata.map_or(0, |k| k.dependencies.len() + k.computed_fields.len()),
            span,
        )?;
        if key_metadata
            .is_some_and(|k| k.evaluation_depth as usize >= crate::limits::resolution_depth())
        {
            return Err(resolution_depth_error(span));
        }
        let mut result = Expr {
            origins: vec![],
            kind: ExprKind::Literal(ast::Value::Null),
            ty: ast::Type::ElementRef(declaration.kind),
            span,
            dependencies: key_metadata
                .map(|k| k.dependencies.clone())
                .unwrap_or_default(),
            computed_fields: key_metadata
                .map(|k| k.computed_fields.clone())
                .unwrap_or_default(),
            derived_depth: key_metadata.map_or(0, |k| k.derived_depth),
            evaluation_depth: 1 + key_metadata
                .map_or(0, |k| k.evaluation_depth)
                .max(u32::from(scope.is_some())),
        };
        let owner = scope.map(|scope| {
            Box::new(Expr {
                origins: vec![],
                kind: ExprKind::Source(SourceRef::Local {
                    name: format!("$scope{}", scope.0),
                }),
                ty: ast::Type::Text,
                span,
                dependencies: DepMap::new(),
                computed_fields: NameSet::new(),
                derived_depth: 0,
                evaluation_depth: 1,
            })
        });
        result.kind = ExprKind::Reference {
            owner,
            declaration: index,
            key,
        };
        Ok(result)
    }
    fn composite(
        &mut self,
        source: &ast::Expr,
        depth: usize,
        context: Option<&ast::Type>,
    ) -> Result<Expr, Diagnostic> {
        use ast::{ExprKind as A, Type};
        let span = source.span;
        let mut dependencies = DepMap::new();
        let mut computed_fields = NameSet::new();
        let mut derived_depth: u32;
        let mut evaluation_depth: u32;
        let (kind, ty) = match &source.kind {
            A::PairTransform {
                name,
                items,
                other,
                first,
                second,
                body,
            } => {
                let items = self.expression_at(items, depth + 1)?;
                let Type::List(item) = &items.ty else {
                    return Err(error("TYPE", "collection operation requires a list", span));
                };
                let other = other
                    .as_ref()
                    .map(|e| self.expression_at(e, depth + 1))
                    .transpose()?;
                if let Some(message) = callback_conflict(self.program, name) {
                    return Err(error("TYPE", message, span));
                }
                let second_type = match (name.as_str(), &other) {
                    ("map_indexed", None) => Type::Number,
                    ("zip_with", Some(other)) => {
                        let Type::List(item) = &other.ty else {
                            return Err(error("TYPE", "zip_with requires two lists", span));
                        };
                        *item.clone()
                    }
                    _ => return Err(error("TYPE", "invalid paired collection arguments", span)),
                };
                if first == second
                    || self.locals.contains_key(first)
                    || self.locals.contains_key(second)
                {
                    return Err(error(
                        "DUPLICATE",
                        "collection bindings must be different and cannot shadow a lexical value",
                        span,
                    ));
                }
                self.binding_count += 1;
                let first_symbol = format!("$lambda{}", self.binding_count);
                self.binding_count += 1;
                let second_symbol = format!("$lambda{}", self.binding_count);
                self.locals.insert(
                    first.clone(),
                    local_from_meta(&items, first_symbol.clone(), *item.clone()),
                );
                self.locals.insert(
                    second.clone(),
                    local_from_meta(
                        other.as_ref().unwrap_or(&items),
                        second_symbol.clone(),
                        second_type,
                    ),
                );
                let body = self.expression_at(body, depth + 1);
                self.locals.remove(first);
                self.locals.remove(second);
                let body = body?;
                derived_depth = 0;
                evaluation_depth = 1;
                for part in [&items, &body].into_iter().chain(other.iter()) {
                    merge(&mut dependencies, &part.dependencies, false);
                    computed_fields.extend_from_set(&part.computed_fields);
                    derived_depth = derived_depth.max(part.derived_depth);
                    evaluation_depth = evaluation_depth.max(part.evaluation_depth + 1);
                }
                let ty = Type::List(Box::new(body.ty.clone()));
                (
                    ExprKind::PairTransform {
                        name: (**name).clone(),
                        items: Box::new(items),
                        other: other.map(Box::new),
                        first: first_symbol,
                        second: second_symbol,
                        body: Box::new(body),
                    },
                    ty,
                )
            }
            A::Fold {
                items,
                initial,
                accumulator,
                binding,
                body,
            } => {
                let items = self.expression_at(items, depth + 1)?;
                let Type::List(item) = &items.ty else {
                    return Err(error("TYPE", "fold requires a list", span));
                };
                let initial = self.expression_context(initial, depth + 1, context)?;
                fn undetermined(ty: &Type) -> bool {
                    match ty {
                        Type::Never => true,
                        Type::List(t) | Type::Option(t) => undetermined(t),
                        _ => false,
                    }
                }
                if undetermined(&initial.ty) {
                    return Err(error(
                        "TYPE",
                        "fold cannot determine accumulator type; give the initial value a type",
                        span,
                    ));
                }
                if accumulator == binding
                    || self.locals.contains_key(accumulator)
                    || self.locals.contains_key(binding)
                {
                    return Err(error(
                        "DUPLICATE",
                        "fold bindings must be different and cannot shadow a lexical value",
                        span,
                    ));
                }
                self.binding_count += 1;
                let acc_symbol = format!("$lambda{}", self.binding_count);
                self.binding_count += 1;
                let item_symbol = format!("$lambda{}", self.binding_count);
                // The binding retains metadata, not the source expression tree.
                // In particular, don't clone a literal list just to discard it.
                let acc = local_from_meta(&initial, acc_symbol.clone(), initial.ty.clone());
                let element = local_from_meta(&items, item_symbol.clone(), *item.clone());
                self.locals.insert(accumulator.clone(), acc);
                self.locals.insert(binding.clone(), element);
                self.in_fold_body += 1;
                let body = self.expression_context(body, depth + 1, Some(&initial.ty));
                self.in_fold_body -= 1;
                self.locals.remove(accumulator);
                self.locals.remove(binding);
                let body = body?;
                if !crate::types::assignable(&body.ty, &initial.ty) {
                    return Err(error(
                        "TYPE",
                        "fold body must be assignable to the initial value's type",
                        span,
                    ));
                }
                derived_depth = 0;
                evaluation_depth = 1;
                for part in [&items, &initial, &body] {
                    merge(&mut dependencies, &part.dependencies, false);
                    computed_fields.extend_from_set(&part.computed_fields);
                    derived_depth = derived_depth.max(part.derived_depth);
                    evaluation_depth = evaluation_depth.max(part.evaluation_depth + 1);
                }
                let ty = initial.ty.clone();
                (
                    ExprKind::Fold {
                        items: Box::new(items),
                        initial: Box::new(initial),
                        accumulator: acc_symbol,
                        binding: item_symbol,
                        body: Box::new(body),
                    },
                    ty,
                )
            }
            A::Transform {
                name,
                syntax_spans,
                items,
                binding,
                body,
            } => {
                let items = self.expression_at(items, depth + 1)?;
                if name == "$with" {
                    let Type::Record(ty) = &items.ty else {
                        return Err(error(
                            "TYPE",
                            "with requires an application record",
                            items.span,
                        ));
                    };
                    let Some(record) = self.program.records.iter().find(|r| &r.name == ty) else {
                        return Err(error(
                            "TYPE",
                            "with requires an application record",
                            items.span,
                        ));
                    };
                    if let A::Record(_, fields) = &body.kind {
                        for ((key, _), at) in fields.iter().zip(syntax_spans) {
                            if !record.fields.iter().any(|f| &f.name == key) {
                                return Err(error("UNKNOWN_FIELD", key, *at));
                            }
                        }
                    }
                }
                let lexical = matches!(name.as_str(), "$let" | "$with");
                if !lexical && let Some(message) = callback_conflict(self.program, name) {
                    return Err(error("TYPE", message, span));
                }
                let optional = matches!(name.as_str(), "map_option" | "and_then");
                let item = match &items.ty {
                    Type::Null | Type::Never if lexical => {
                        return Err(error(
                            "TYPE",
                            "binding requires an inferable value",
                            items.span,
                        ));
                    }
                    Type::List(t) if lexical && **t == Type::Never => {
                        return Err(error("TYPE", "binding requires a typed list", items.span));
                    }
                    ty if lexical => ty,
                    Type::Option(t) if optional => t.as_ref(),
                    _ if optional => return Err(error("TYPE", "expected an option", items.span)),
                    Type::List(t) => t.as_ref(),
                    _ => {
                        return Err(error(
                            "TYPE",
                            "collection operation requires a list",
                            items.span,
                        ));
                    }
                };
                if name != "$with"
                    && (self.locals.contains_key(binding)
                        || (name == "$let"
                            && (self.actor.state.iter().any(|s| s.field.name == *binding)
                                || self.actor.derived.iter().any(|d| d.name == *binding)
                                || self.scoped_states.contains_key(binding)
                                || self.actor.resources.iter().any(|r| r.name == *binding))))
                {
                    return Err(error(
                        "DUPLICATE",
                        "binding shadows a lexical value",
                        syntax_spans.first().copied().unwrap_or(span),
                    ));
                }
                self.binding_count += 1;
                let symbol = format!("$lambda{}", self.binding_count);
                let local = local_from_meta(&items, symbol.clone(), item.clone());
                let previous = self.locals.insert(binding.clone(), local);
                let body =
                    self.expression_context(body, depth + 1, if lexical { context } else { None });
                if let Some(old) = previous {
                    self.locals.insert(binding.clone(), old);
                } else {
                    self.locals.remove(binding);
                }
                let body = body?;
                if matches!(
                    name.as_str(),
                    "sort_by" | "sort_desc_by" | "distinct_by" | "group_by"
                ) {
                    super::transfer::portable(self.program, &body.ty, body.span, "collection key")?;
                }
                if ["sort_by", "sort_desc_by", "distinct_by"].contains(&name.as_str())
                    && !crate::values::ordered(self.program, &body.ty)
                {
                    return Err(error(
                        "TYPE",
                        "collection key requires ordered scalar or list keys",
                        span,
                    ));
                }
                if ["filter", "find", "any", "all", "take_while", "drop_while"]
                    .contains(&name.as_str())
                    && body.ty != Type::Bool
                {
                    return Err(error("TYPE", "collection predicate must return bool", span));
                }
                let ty = match name.as_str() {
                    "map" => Type::List(Box::new(body.ty.clone())),
                    "filter" | "sort_by" | "sort_desc_by" | "distinct_by" | "take_while"
                    | "drop_while" => items.ty.clone(),
                    "find" => Type::Option(Box::new(item.clone())),
                    "$let" | "$with" => body.ty.clone(),
                    "map_option"
                        if !matches!(body.ty, Type::Option(_) | Type::Null | Type::Never) =>
                    {
                        Type::Option(Box::new(body.ty.clone()))
                    }
                    "and_then" if matches!(body.ty, Type::Option(_)) => body.ty.clone(),
                    "filter_map" => {
                        let Type::Option(inner) = &body.ty else {
                            return Err(error(
                                "TYPE",
                                "filter_map callback must return an option",
                                body.span,
                            ));
                        };
                        Type::List(inner.clone())
                    }
                    "flat_map" if matches!(&body.ty,Type::List(t) if **t!=Type::Never) => {
                        body.ty.clone()
                    }
                    "group_by" => {
                        if !matches!(body.ty, Type::Text | Type::Bool | Type::Number)
                            && !matches!(crate::values::scalar(self.program,&body.ty),Some(s) if !matches!(s,crate::values::Scalar::Json))
                        {
                            return Err(error("TYPE", "group_by needs a scalar key", body.span));
                        }
                        let target = source.type_arguments.first().or_else(|| match context {
                            Some(Type::List(t)) => Some(t.as_ref()),
                            _ => None,
                        });
                        let visible = span
                            .file
                            .and_then(|file| self.program.visible_types.get(&file));
                        let mut candidates = self.program.records.iter().filter(|r| {
                            r.type_parameters.is_empty()
                                && (target.is_some()
                                    || visible.is_none_or(|set| set.contains(&r.name)))
                                && target.is_none_or(|t| *t == Type::Record(r.name.clone()))
                                && r.fields.len() == 2
                                && r.fields.iter().any(|f| f.name == "key" && f.ty == body.ty)
                                && r.fields
                                    .iter()
                                    .any(|f| f.name == "items" && f.ty == items.ty)
                        });
                        let Some(group) = candidates.next().filter(|_| candidates.next().is_none())
                        else {
                            return Err(error(
                                "TYPE",
                                "group_by::<Group> needs a record with key: K and items: list<T>",
                                span,
                            ));
                        };
                        Type::List(Box::new(Type::Record(group.name.clone())))
                    }
                    "and_then" | "map_option" | "flat_map" => {
                        return Err(error(
                            "TYPE",
                            format!("invalid {name} callback result"),
                            body.span,
                        ));
                    }
                    "any" | "all" => Type::Bool,
                    _ => return Err(error("TYPE", "unknown collection operation", span)),
                };
                merge(&mut dependencies, &items.dependencies, false);
                merge(
                    &mut dependencies,
                    &body.dependencies,
                    !lexical && name != "map",
                );
                computed_fields = items.computed_fields.clone();
                computed_fields.extend_from_set(&body.computed_fields);
                derived_depth = items.derived_depth.max(body.derived_depth);
                evaluation_depth = items.evaluation_depth.max(body.evaluation_depth) + 1;
                (
                    if lexical {
                        ExprKind::Let {
                            bindings: vec![(symbol, items)],
                            body: Box::new(body),
                        }
                    } else {
                        ExprKind::Transform {
                            name: name.clone(),
                            items: Box::new(items),
                            binding: symbol,
                            body: Box::new(body),
                        }
                    },
                    ty,
                )
            }
            A::Variant {
                union,
                variant,
                value,
            } => {
                if crate::values::scalar(self.program, &Type::Record(union.clone())).is_some() {
                    if variant != "literal" {
                        let args = value.as_deref().map(std::slice::from_ref).unwrap_or(&[]);
                        if let Some(expr) =
                            self.resolve_scalar_associated_call(union, variant, args, span, depth)?
                        {
                            return Ok(expr);
                        }
                        if value.is_none() {
                            return Err(error(
                                "TYPE",
                                format!("invalid arguments for {union}::{variant}"),
                                span,
                            ));
                        }
                    }
                    let Some(value) = value else {
                        return Err(error(
                            "SCALAR_LITERAL",
                            "literal requires a string literal",
                            span,
                        ));
                    };
                    let A::Literal(ast::Value::Text(raw)) = &value.kind else {
                        return Err(error(
                            "SCALAR_LITERAL",
                            "use the optional parser for dynamic scalar input",
                            span,
                        ));
                    };
                    if variant != "literal" {
                        return Err(error("SCALAR_LITERAL", "expected Scalar::literal", span));
                    }
                    let normalized = crate::values::normalize(
                        self.program,
                        &Type::Record(union.clone()),
                        raw,
                    )
                    .ok_or_else(|| error("SCALAR_LITERAL", "invalid scalar literal", span))?;
                    let mut result = self.expression_at(
                        &ast::Expr {
                            type_arguments: vec![],
                            origins: vec![],
                            kind: A::Literal(ast::Value::Text(String::new())),
                            span,
                        },
                        depth + 1,
                    )?;
                    result.kind = ExprKind::Literal(ast::Value::Text(normalized));
                    result.ty = Type::Record(union.clone());
                    return Ok(result);
                }
                let variants =
                    super::builtins::variants(self.program, &Type::Record(union.clone()))
                        .ok_or_else(|| error("UNKNOWN_TYPE", union, span))?;
                let (_, payload) = variants
                    .iter()
                    .find(|(n, _)| n == variant)
                    .ok_or_else(|| error("VARIANT", "unknown union variant", span))?;
                let payload = payload.clone();
                let formatting_ctx = super::formatting::type_name(union);
                let value = match (payload, value) {
                    (Some(ty), Some(value)) => {
                        if formatting_ctx {
                            self.in_formatting_context += 1;
                        }
                        let resolved = self.expression_at(value, depth + 1);
                        if formatting_ctx {
                            self.in_formatting_context -= 1;
                        }
                        let e = resolved?;
                        if !crate::types::assignable(&e.ty, &ty) {
                            return Err(error("TYPE", "union payload type mismatch", span));
                        }
                        e
                    }
                    (None, None) => self.expression_at(
                        &ast::Expr {
                            type_arguments: vec![],
                            origins: vec![],
                            kind: A::Literal(ast::Value::Null),
                            span,
                        },
                        depth + 1,
                    )?,
                    _ => return Err(error("TYPE", "union payload arity mismatch", span)),
                };
                dependencies = value.dependencies.clone();
                computed_fields = value.computed_fields.clone();
                derived_depth = value.derived_depth;
                evaluation_depth = value.evaluation_depth + 1;
                let tag = self.expression_at(
                    &ast::Expr {
                        type_arguments: vec![],
                        origins: vec![],
                        kind: A::Literal(ast::Value::Text(variant.clone())),
                        span,
                    },
                    depth + 1,
                )?;
                (
                    ExprKind::Record(vec![("tag".into(), tag), ("value".into(), value)]),
                    Type::Record(union.clone()),
                )
            }
            A::AssociatedCall {
                target,
                method,
                arguments,
            } => {
                if crate::values::scalar(self.program, &Type::Record(target.clone())).is_some() {
                    if let Some(expr) =
                        self.resolve_scalar_associated_call(target, method, arguments, span, depth)?
                    {
                        return Ok(expr);
                    }
                    return Err(error(
                        "TYPE",
                        format!("unknown scalar method or invalid arguments: {target}::{method}"),
                        span,
                    ));
                }
                return Err(error(
                    "TYPE",
                    format!("associated call {target}::{method} requires a declared scalar type"),
                    span,
                ));
            }
            A::Match { value, arms } => {
                let value = self.expression_at(value, depth + 1)?;
                let variants = crate::language::builtins::match_variants(self.program, &value.ty)
                    .ok_or_else(|| {
                    error(
                        "TYPE",
                        "match requires an option, tagged union or outcome",
                        span,
                    )
                })?;
                let plan = super::match_patterns::check(
                    &variants,
                    arms.iter()
                        .map(|a| (a.variant.as_str(), a.binding.is_some(), a.span)),
                    span,
                    super::match_patterns::Form::Expression,
                )?;
                self.warnings.extend(plan.warning);
                self.has_default_match |= arms.iter().any(|arm| arm.variant == "_");
                let mut out = vec![];
                let mut ty = None;
                merge(&mut dependencies, &value.dependencies, true);
                computed_fields = value.computed_fields.clone();
                derived_depth = value.derived_depth;
                evaluation_depth = value.evaluation_depth + 1;
                for (arm, payload) in arms.iter().zip(&plan.payloads) {
                    let (binding, inserted_name) = match (payload, &arm.binding) {
                        (Some(t), Some(n)) => {
                            if self.locals.contains_key(n) {
                                return Err(error(
                                    "DUPLICATE",
                                    "match binding shadows lexical value",
                                    arm.span,
                                ));
                            }
                            self.binding_count += 1;
                            let symbol = format!("$match{}", self.binding_count);
                            let local = local_from_meta(&value, symbol.clone(), t.clone());
                            self.locals.insert(n.clone(), local);
                            (Some(symbol), Some(n.as_str()))
                        }
                        (None, None) => (None, None),
                        _ => {
                            return Err(error(
                                "MATCH",
                                "match payload binding must match variant",
                                arm.span,
                            ));
                        }
                    };
                    let body = self.expression_context(&arm.body, depth + 1, context);
                    if let Some(n) = inserted_name {
                        self.locals.remove(n);
                    }
                    let body = body?;
                    if let Some(t) = &ty {
                        if t != &body.ty {
                            return Err(error(
                                "TYPE",
                                "match arms must return the same type",
                                arm.span,
                            ));
                        }
                    } else {
                        ty = Some(body.ty.clone());
                    }
                    merge(&mut dependencies, &body.dependencies, false);
                    computed_fields.extend_from_set(&body.computed_fields);
                    derived_depth = derived_depth.max(body.derived_depth);
                    evaluation_depth = evaluation_depth.max(body.evaluation_depth + 1);
                    out.push(crate::ir::MatchArm {
                        span: arm.span,
                        variant: MatchPattern::from_source(&arm.variant),
                        binding,
                        body,
                    });
                }
                (
                    ExprKind::Match {
                        value: Box::new(value),
                        arms: out,
                    },
                    ty.unwrap(),
                )
            }
            _ => unreachable!(),
        };
        if evaluation_depth as usize > crate::limits::resolution_depth() {
            return Err(resolution_depth_error(span));
        }
        charge_metadata(
            &mut self.metadata_count,
            1 + dependencies.len() + computed_fields.len(),
            span,
        )?;
        Ok(Expr {
            origins: vec![],
            kind,
            ty,
            span,
            dependencies,
            derived_depth,
            evaluation_depth,
            computed_fields,
        })
    }

    fn resolve_scalar_associated_call(
        &mut self,
        target: &str,
        method: &str,
        arguments: &[ast::Expr],
        span: ast::Span,
        depth: usize,
    ) -> Result<Option<Expr>, Diagnostic> {
        use crate::values::Scalar;
        use ast::Type;
        let Some(target_scalar) = crate::values::scalar(self.program, &Type::Record(target.into()))
        else {
            return Ok(None);
        };
        let known_method = match target_scalar {
            Scalar::Decimal { .. } => {
                matches!(
                    method,
                    "from_number" | "rescale" | "parse" | "parse_rounded"
                )
            }
            Scalar::Integer { .. } => {
                matches!(method, "from_decimal" | "parse" | "parse_radix")
            }
            Scalar::Instant => {
                matches!(method, "from_epoch_ms" | "from_date_utc" | "from_date")
            }
            Scalar::Date => {
                matches!(method, "from_instant_utc" | "from_instant" | "from_parts")
            }
            Scalar::Json => method == "encode",
            _ => false,
        };
        if !known_method {
            return Ok(None);
        }
        if matches!(method, "from_instant" | "from_date") && !self.program.native_profile {
            return Err(error(
                "UIX_PROFILE",
                format!("{target}::{method} requires the web-uix-1 target profile"),
                span,
            ));
        }
        let mut out = Vec::with_capacity(arguments.len());
        let mut dependencies = DepMap::new();
        let mut computed_fields = NameSet::new();
        let mut derived_depth: u32 = 0;
        let mut evaluation_depth: u32 = 1;
        for arg in arguments {
            let value = self.expression_at(arg, depth + 1)?;
            if value.ty == Type::Anchor {
                return Err(error(
                    "TYPE",
                    "anchor cannot enter a collection or function call",
                    span,
                ));
            }
            merge(&mut dependencies, &value.dependencies, false);
            computed_fields.extend_from_set(&value.computed_fields);
            derived_depth = derived_depth.max(value.derived_depth);
            evaluation_depth = evaluation_depth.max(value.evaluation_depth + 1);
            out.push(value);
        }
        let is_rounding = |ty: &Type| {
            *ty == Type::Record("Rounding".into())
                && crate::values::scalar(self.program, ty)
                    == Some(super::builtins::fallback_rounding())
        };
        let target_ty = Type::Record(target.into());
        let (ir_name, ty) = match (target_scalar, method, out.as_slice()) {
            (Scalar::Decimal { .. }, "from_number", [n, r])
                if n.ty == Type::Number && is_rounding(&r.ty) =>
            {
                (
                    format!("$dec_from_number:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Decimal { .. }, "rescale", [d, r])
                if matches!(
                    crate::values::scalar(self.program, &d.ty),
                    Some(Scalar::Decimal { .. })
                ) && is_rounding(&r.ty) =>
            {
                (
                    format!("$dec_rescale:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Decimal { .. }, "parse", [s])
                if crate::values::text_type(self.program, &s.ty) =>
            {
                (
                    format!("$parse_dec:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Decimal { .. }, "parse_rounded", [s, r])
                if crate::values::text_type(self.program, &s.ty) && is_rounding(&r.ty) =>
            {
                (
                    format!("$parse_dec_rounded:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Integer { .. }, "from_decimal", [d, r])
                if matches!(
                    crate::values::scalar(self.program, &d.ty),
                    Some(Scalar::Decimal { .. })
                ) && is_rounding(&r.ty) =>
            {
                (
                    format!("$int_from_dec:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Integer { .. }, "parse", [s])
                if crate::values::text_type(self.program, &s.ty) =>
            {
                (
                    format!("$parse_int:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Integer { .. }, "parse_radix", [s, rad])
                if crate::values::text_type(self.program, &s.ty) && rad.ty == Type::Number =>
            {
                (
                    format!("$parse_radix:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Instant, "from_epoch_ms", [n])
                if n.ty == Type::Number
                    || matches!(
                        crate::values::scalar(self.program, &n.ty),
                        Some(Scalar::Integer { bits: 64, .. })
                    ) =>
            {
                (
                    format!("$from_epoch_ms:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Instant, "from_date_utc", [d])
                if matches!(
                    crate::values::scalar(self.program, &d.ty),
                    Some(Scalar::Date)
                ) =>
            {
                (format!("$instant_utc:{target}"), target_ty)
            }
            (Scalar::Instant, "from_date", [d, z])
                if matches!(
                    crate::values::scalar(self.program, &d.ty),
                    Some(Scalar::Date)
                ) && z.ty == Type::Record("Zone".into()) =>
            {
                (
                    format!("$instant_zone:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Date, "from_instant_utc", [ts])
                if matches!(
                    crate::values::scalar(self.program, &ts.ty),
                    Some(Scalar::Instant)
                ) =>
            {
                (format!("$date_utc:{target}"), target_ty)
            }
            (Scalar::Date, "from_instant", [ts, z])
                if matches!(
                    crate::values::scalar(self.program, &ts.ty),
                    Some(Scalar::Instant)
                ) && z.ty == Type::Record("Zone".into()) =>
            {
                (
                    format!("$date_zone:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Date, "from_parts", [y, m, d])
                if y.ty == Type::Number && m.ty == Type::Number && d.ty == Type::Number =>
            {
                (
                    format!("$date_from_parts:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            (Scalar::Json, "encode", [v]) => {
                if !is_json_wire_type(self.program, &v.ty, true) {
                    return Err(error(
                        "TYPE",
                        format!("{target}::encode requires a Wire value type"),
                        span,
                    ));
                }
                (
                    format!("$encode_json:{target}"),
                    Type::Option(Box::new(target_ty)),
                )
            }
            _ => {
                return Err(error(
                    "TYPE",
                    format!("invalid arguments for {target}::{method}"),
                    span,
                ));
            }
        };
        if evaluation_depth as usize > crate::limits::resolution_depth() {
            return Err(resolution_depth_error(span));
        }
        charge_metadata(
            &mut self.metadata_count,
            1 + dependencies.len() + computed_fields.len(),
            span,
        )?;
        Ok(Some(Expr {
            origins: vec![],
            kind: ExprKind::Call(ir_name, out),
            ty,
            span,
            dependencies,
            derived_depth,
            evaluation_depth,
            computed_fields,
        }))
    }

    /// Error-collecting derived field resolution. Detects cycles without aborting
    /// and populates declared types in `derived_meta` so downstream references to
    /// broken derived fields do not produce cascading diagnostics.
    pub(crate) fn definitions_recovering(&mut self, diagnostics: &mut Vec<Diagnostic>) {
        let indices: BTreeMap<_, _> = self
            .actor
            .derived
            .iter()
            .enumerate()
            .map(|(i, d)| (d.name.as_str(), i))
            .collect();
        let edges: Vec<Vec<usize>> = self
            .actor
            .derived
            .iter()
            .map(|d| {
                let mut names = BTreeSet::new();
                super::components::names(&d.value, &mut names);
                let mut deps: Vec<_> = names
                    .iter()
                    .filter_map(|name| indices.get(name.as_str()).copied())
                    .collect();
                deps.sort_unstable();
                deps
            })
            .collect();
        let mut marks = vec![0_u8; edges.len()];
        let mut order = vec![];
        let mut cycled = BTreeSet::new();
        for root in 0..edges.len() {
            if marks[root] == 2 {
                continue;
            }
            let mut pending = vec![(root, false)];
            while let Some((index, finish)) = pending.pop() {
                if finish {
                    marks[index] = 2;
                    order.push(index);
                    continue;
                }
                if marks[index] == 2 {
                    continue;
                }
                if marks[index] == 1 {
                    if cycled.insert(index) {
                        push_resolver_diag(
                            diagnostics,
                            error(
                                "DERIVE_CYCLE",
                                "computed field cycle",
                                self.actor.derived[index].value.span,
                            ),
                        );
                    }
                    continue;
                }
                marks[index] = 1;
                pending.push((index, true));
                for next in edges[index].iter().rev() {
                    pending.push((*next, false));
                }
            }
        }
        // Pre-populate cycled definitions so referencing them does not cascade.
        for &index in &cycled {
            let def = &self.actor.derived[index];
            self.derived_meta[index] = Some(DerivedMeta {
                ty: def.ty.clone(),
                use_dependencies: DepMap::new(),
                use_computed_fields: NameSet::new(),
                derived_depth: 0,
                evaluation_depth: 1,
            });
        }
        for index in order {
            if cycled.contains(&index) || self.derived_meta[index].is_some() {
                continue;
            }
            let def = &self.actor.derived[index];
            let def_name = def.name.clone();
            let def_ty = def.ty.clone();
            let def_span = def.span;
            let def_value = def.value.clone();
            let mut value = self.expression_recovering(&def_value, Some(&def_ty), diagnostics);
            if !is_error_type(&value.ty) && !crate::types::assignable(&value.ty, &def_ty) {
                push_resolver_diag(
                    diagnostics,
                    error(
                        "TYPE",
                        format!(
                            "derive {} declares {:?}, but its expression is {:?}",
                            def_name, def_ty, value.ty
                        ),
                        value.span,
                    ),
                );
            }
            value.ty = def_ty.clone();
            let mut use_computed_fields = value.computed_fields.clone();
            use_computed_fields.insert(def_name.clone());
            let mut use_dependencies = value.dependencies.clone();
            for dep in use_dependencies.values_mut() {
                dep.via.insert(def_name.clone());
            }
            self.derived_meta[index] = Some(DerivedMeta {
                ty: def_ty,
                use_dependencies,
                use_computed_fields,
                derived_depth: value.derived_depth,
                evaluation_depth: value.evaluation_depth,
            });
            self.derived[index] = Some(Derived {
                span: def_span,
                name: def_name,
                value,
            });
        }
    }

    /// Error-collecting expression resolver. Uses the `$error` sentinel type to
    /// suppress cascading type/field diagnostics after an unresolved name or
    /// mismatched subexpression while still checking independent sibling branches.
    pub(crate) fn expression_recovering(
        &mut self,
        source: &ast::Expr,
        expected: Option<&ast::Type>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Expr {
        if let Ok(value) = self.expression_context(source, 0, expected) {
            return value;
        }
        self.resolve_expr_recovering(source, 0, expected, diagnostics)
    }

    fn resolve_expr_recovering(
        &mut self,
        source: &ast::Expr,
        depth: usize,
        context: Option<&ast::Type>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Expr {
        use ast::{BinaryOp as B, ExprKind as A, Type, UnaryOp as U};
        let span = source.span;
        if depth > crate::limits::resolution_depth() {
            push_resolver_diag(diagnostics, resolution_depth_error(span));
            return error_expr(span);
        }
        match &source.kind {
            A::Literal(_) | A::Name(_) | A::Data(_, _) => {
                match self.expression_context(source, depth, context) {
                    Ok(value) => value,
                    Err(err) => {
                        push_resolver_diag(diagnostics, err);
                        error_expr(span)
                    }
                }
            }
            A::Field(base, name) => {
                if let A::Name(root) = &base.kind
                    && (self.actor.resources.iter().any(|r| &r.name == root)
                        || self.actor.actions.iter().any(|a| &a.name == root)
                        || self.program.data.iter().any(|d| &d.name == root))
                {
                    return match self.expression_context(source, depth, context) {
                        Ok(value) => value,
                        Err(err) => {
                            push_resolver_diag(diagnostics, err);
                            error_expr(span)
                        }
                    };
                }
                let rb = self.resolve_expr_recovering(base, depth + 1, None, diagnostics);
                if is_error_type(&rb.ty) {
                    return error_expr(span);
                }
                match crate::types::field(self.program, &rb.ty, name) {
                    Ok(ty) => Expr {
                        origins: vec![],
                        kind: ExprKind::Field(Box::new(rb.clone()), name.clone()),
                        ty,
                        span,
                        dependencies: rb.dependencies,
                        derived_depth: rb.derived_depth,
                        evaluation_depth: rb.evaluation_depth + 1,
                        computed_fields: rb.computed_fields,
                    },
                    Err(err) => {
                        push_resolver_diag(diagnostics, err.with_fallback_span(span));
                        error_expr(span)
                    }
                }
            }
            A::Length(inner) | A::Unary(_, inner) => {
                let ri = self.resolve_expr_recovering(inner, depth + 1, None, diagnostics);
                if is_error_type(&ri.ty) {
                    return error_expr(span);
                }
                let (expected, result) = match &source.kind {
                    A::Length(_) => (Type::Text, Type::Number),
                    A::Unary(U::Not, _) => (Type::Bool, Type::Bool),
                    _ => (Type::Number, Type::Number),
                };
                if ri.ty != expected
                    && !(matches!(&source.kind, A::Length(_))
                        && (matches!(ri.ty, Type::List(_))
                            || crate::values::text_type(self.program, &ri.ty)))
                {
                    push_resolver_diag(
                        diagnostics,
                        error(
                            "TYPE",
                            format!("operator expects {expected:?}, got {:?}", ri.ty),
                            span,
                        ),
                    );
                    return error_expr(span);
                }
                let kind = match &source.kind {
                    A::Length(_) => ExprKind::Length(Box::new(ri.clone())),
                    A::Unary(op, _) => ExprKind::Unary(*op, Box::new(ri.clone())),
                    _ => unreachable!(),
                };
                Expr {
                    origins: vec![],
                    kind,
                    ty: result,
                    span,
                    dependencies: ri.dependencies,
                    derived_depth: ri.derived_depth,
                    evaluation_depth: ri.evaluation_depth + 1,
                    computed_fields: ri.computed_fields,
                }
            }
            A::Binary(op, left, right) => {
                let rl = self.resolve_expr_recovering(left, depth + 1, None, diagnostics);
                let rr = self.resolve_expr_recovering(right, depth + 1, None, diagnostics);
                if is_error_type(&rl.ty) || is_error_type(&rr.ty) {
                    return error_expr(span);
                }
                let result = match op {
                    B::Add if rl.ty == rr.ty && matches!(rl.ty, Type::Text | Type::Number) => {
                        rl.ty.clone()
                    }
                    B::Subtract | B::Multiply | B::Divide
                        if rl.ty == Type::Number && rr.ty == Type::Number =>
                    {
                        Type::Number
                    }
                    B::Equal | B::NotEqual
                        if (rl.ty == rr.ty
                            && matches!(
                                rl.ty,
                                Type::Text | Type::Number | Type::Bool | Type::Null
                            ))
                            || (rl.ty == Type::Null && matches!(rr.ty, Type::Option(_)))
                            || (rr.ty == Type::Null && matches!(rl.ty, Type::Option(_))) =>
                    {
                        Type::Bool
                    }
                    B::Less | B::LessEqual | B::Greater | B::GreaterEqual
                        if rl.ty == Type::Number && rr.ty == Type::Number =>
                    {
                        Type::Bool
                    }
                    B::And | B::Or if rl.ty == Type::Bool && rr.ty == Type::Bool => Type::Bool,
                    _ => {
                        push_resolver_diag(
                            diagnostics,
                            error(
                                "TYPE",
                                format!("{op:?} cannot combine {:?} and {:?}", rl.ty, rr.ty),
                                span,
                            ),
                        );
                        return error_expr(span);
                    }
                };
                Expr {
                    origins: vec![],
                    kind: ExprKind::Binary(*op, Box::new(rl), Box::new(rr)),
                    ty: result,
                    span,
                    dependencies: DepMap::new(),
                    derived_depth: 0,
                    evaluation_depth: 1,
                    computed_fields: NameSet::new(),
                }
            }
            A::If(cond, yes, no) => {
                let rc =
                    self.resolve_expr_recovering(cond, depth + 1, Some(&Type::Bool), diagnostics);
                let ry = self.resolve_expr_recovering(yes, depth + 1, context, diagnostics);
                let rn = self.resolve_expr_recovering(no, depth + 1, context, diagnostics);
                if !is_error_type(&rc.ty) && rc.ty != Type::Bool {
                    push_resolver_diag(
                        diagnostics,
                        error("TYPE", "if condition must be bool", cond.span),
                    );
                }
                if is_error_type(&ry.ty) && is_error_type(&rn.ty) {
                    return error_expr(span);
                }
                if is_error_type(&ry.ty) {
                    return rn;
                }
                if is_error_type(&rn.ty) {
                    return ry;
                }
                let ty = if context == Some(&Type::Anchor)
                    && crate::types::assignable(&ry.ty, &Type::Anchor)
                    && crate::types::assignable(&rn.ty, &Type::Anchor)
                {
                    Type::Anchor
                } else if crate::types::assignable(&ry.ty, &rn.ty) {
                    rn.ty.clone()
                } else if crate::types::assignable(&rn.ty, &ry.ty) {
                    ry.ty.clone()
                } else if ry.ty == Type::Null {
                    Type::Option(Box::new(rn.ty.clone()))
                } else if rn.ty == Type::Null {
                    Type::Option(Box::new(ry.ty.clone()))
                } else {
                    push_resolver_diag(
                        diagnostics,
                        error(
                            "TYPE",
                            format!("if branches differ: {:?} and {:?}", ry.ty, rn.ty),
                            span,
                        ),
                    );
                    return error_expr(span);
                };
                Expr {
                    origins: vec![],
                    kind: ExprKind::If(Box::new(rc), Box::new(ry), Box::new(rn)),
                    ty,
                    span,
                    dependencies: DepMap::new(),
                    derived_depth: 0,
                    evaluation_depth: 1,
                    computed_fields: NameSet::new(),
                }
            }
            A::List(items) => {
                let expected_item = match context {
                    Some(Type::List(item)) => Some(item.as_ref()),
                    _ => None,
                };
                let mut resolved = Vec::with_capacity(items.len());
                let mut item_ty: Option<Type> = None;
                for item in items {
                    let v =
                        self.resolve_expr_recovering(item, depth + 1, expected_item, diagnostics);
                    if !is_error_type(&v.ty) {
                        if let Some(first) = &item_ty {
                            if &v.ty != first {
                                push_resolver_diag(
                                    diagnostics,
                                    error("TYPE", "list items must have one type", v.span),
                                );
                            }
                        } else {
                            item_ty = Some(v.ty.clone());
                        }
                    }
                    resolved.push(v);
                }
                Expr {
                    origins: vec![],
                    kind: ExprKind::List(resolved),
                    ty: Type::List(Box::new(item_ty.unwrap_or(Type::Never))),
                    span,
                    dependencies: DepMap::new(),
                    derived_depth: 0,
                    evaluation_depth: 1,
                    computed_fields: NameSet::new(),
                }
            }
            A::Record(name, fields) | A::Patch(name, fields) => {
                let patch = matches!(&source.kind, A::Patch(..));
                let builtin = crate::language::builtins::record_for(self.program, name);
                let Some(definition) = self
                    .program
                    .records
                    .iter()
                    .find(|r| &r.name == name)
                    .or(builtin.as_ref())
                else {
                    push_resolver_diag(diagnostics, error("UNKNOWN_TYPE", name, span));
                    for (_, value) in fields {
                        let _ = self.resolve_expr_recovering(value, depth + 1, None, diagnostics);
                    }
                    return error_expr(span);
                };
                let mut seen = BTreeSet::new();
                let mut out = Vec::new();
                let mut had_field_err = false;
                for (field_name, value) in fields {
                    if !seen.insert(field_name.as_str()) {
                        push_resolver_diag(
                            diagnostics,
                            error(
                                "DUPLICATE",
                                "duplicate record constructor field",
                                value.span,
                            ),
                        );
                        had_field_err = true;
                        let _ = self.resolve_expr_recovering(value, depth + 1, None, diagnostics);
                        continue;
                    }
                    let Some(expected) = definition.fields.iter().find(|f| &f.name == field_name)
                    else {
                        push_resolver_diag(
                            diagnostics,
                            error("UNKNOWN_FIELD", field_name, value.span),
                        );
                        had_field_err = true;
                        let _ = self.resolve_expr_recovering(value, depth + 1, None, diagnostics);
                        continue;
                    };
                    let resolved = self.resolve_expr_recovering(
                        value,
                        depth + 1,
                        Some(&expected.ty),
                        diagnostics,
                    );
                    if !is_error_type(&resolved.ty)
                        && !crate::types::assignable(&resolved.ty, &expected.ty)
                    {
                        push_resolver_diag(
                            diagnostics,
                            error(
                                "TYPE",
                                format!("wrong type for field {field_name}"),
                                resolved.span,
                            ),
                        );
                    }
                    out.push((field_name.clone(), resolved));
                }
                if !patch && !had_field_err && fields.len() != definition.fields.len() {
                    push_resolver_diag(
                        diagnostics,
                        error(
                            "TYPE",
                            "record constructors must supply every field, including explicit nulls",
                            span,
                        ),
                    );
                }
                if patch && !self.program.records.iter().any(|r| &r.name == name) {
                    push_resolver_diag(
                        diagnostics,
                        error(
                            "TYPE",
                            "patch requires an editable application record",
                            span,
                        ),
                    );
                }
                let ty = Type::Record(name.clone());
                Expr {
                    origins: vec![],
                    kind: ExprKind::Record(out),
                    ty: if patch { Type::Patch(Box::new(ty)) } else { ty },
                    span,
                    dependencies: DepMap::new(),
                    derived_depth: 0,
                    evaluation_depth: 1,
                    computed_fields: NameSet::new(),
                }
            }
            A::Call(name, args) => {
                if let Some(diagnostic) = missing_callback(self.program, name, span) {
                    push_resolver_diag(diagnostics, diagnostic);
                    return error_expr(span);
                }
                if let Some(function) = self.program.functions.iter().find(|f| &f.name == name) {
                    let result_ty = function.result.clone();
                    let params = function.parameters.clone();
                    let body_span = function.body.span;
                    let mut any_arg_err = false;
                    let mut resolved = Vec::with_capacity(args.len());
                    for (idx, arg) in args.iter().enumerate() {
                        let expected = params.get(idx).map(|p| &p.ty);
                        let v = self.resolve_expr_recovering(arg, depth + 1, expected, diagnostics);
                        if is_error_type(&v.ty) {
                            any_arg_err = true;
                        } else if let Some(param) = params.get(idx)
                            && !crate::types::assignable(&v.ty, &param.ty)
                        {
                            any_arg_err = true;
                            push_resolver_diag(
                                diagnostics,
                                error("TYPE", "function argument type mismatch", v.span)
                                    .related_span("function body defined here", body_span),
                            );
                        }
                        resolved.push(v);
                    }
                    if args.len() != params.len() {
                        push_resolver_diag(
                            diagnostics,
                            error("TYPE", "function arity mismatch", span)
                                .related_span("function body defined here", body_span),
                        );
                    } else if !any_arg_err
                        && let Err(err) = self.expression_context(source, depth, context)
                    {
                        push_resolver_diag(diagnostics, err);
                    }
                    return Expr {
                        origins: vec![],
                        kind: ExprKind::Call(name.clone(), resolved),
                        ty: result_ty,
                        span,
                        dependencies: DepMap::new(),
                        derived_depth: 0,
                        evaluation_depth: 1,
                        computed_fields: NameSet::new(),
                    };
                }
                let mut any_arg_err = false;
                for arg in args {
                    let v = self.resolve_expr_recovering(arg, depth + 1, None, diagnostics);
                    if is_error_type(&v.ty) {
                        any_arg_err = true;
                    }
                }
                if !any_arg_err {
                    match self.expression_context(source, depth, context) {
                        Ok(value) => value,
                        Err(err) => {
                            push_resolver_diag(diagnostics, err);
                            error_expr(span)
                        }
                    }
                } else {
                    if !is_known_builtin_call(self.program, name) {
                        push_resolver_diag(
                            diagnostics,
                            error(
                                "TYPE",
                                format!("unknown function or invalid arguments: {name}"),
                                span,
                            ),
                        );
                    }
                    error_expr(span)
                }
            }
            A::Match { value, arms } => {
                let rv = self.resolve_expr_recovering(value, depth + 1, None, diagnostics);
                let variants = if is_error_type(&rv.ty) {
                    None
                } else {
                    super::builtins::variants(self.program, &rv.ty)
                };
                let mut any_err = is_error_type(&rv.ty);
                for arm in arms {
                    let payload_ty = variants.as_ref().and_then(|vs| {
                        vs.iter()
                            .find(|(n, _)| n == &arm.variant)
                            .and_then(|(_, p)| p.clone())
                    });
                    let saved = arm.binding.as_ref().map(|b| {
                        let ty = payload_ty.unwrap_or_else(error_type);
                        let local = crate::actions::local(b, ty, format!("match:{b}"), arm.span);
                        (b.clone(), self.locals.insert(b.clone(), local))
                    });
                    let body =
                        self.resolve_expr_recovering(&arm.body, depth + 1, context, diagnostics);
                    if is_error_type(&body.ty) {
                        any_err = true;
                    }
                    if let Some((b, prev)) = saved {
                        if let Some(prev) = prev {
                            self.locals.insert(b, prev);
                        } else {
                            self.locals.remove(&b);
                        }
                    }
                }
                if !any_err {
                    match self.expression_context(source, depth, context) {
                        Ok(value) => value,
                        Err(err) => {
                            push_resolver_diag(diagnostics, err);
                            error_expr(span)
                        }
                    }
                } else {
                    error_expr(span)
                }
            }
            A::Transform { name, .. }
                if matches!(name.as_str(), "$with" | "$let" | "map_option" | "and_then") =>
            {
                self.expression_context(source, depth, context)
                    .unwrap_or_else(|err| {
                        push_resolver_diag(diagnostics, err);
                        error_expr(span)
                    })
            }
            A::Transform {
                items,
                binding,
                body,
                ..
            } => {
                let ri = self.resolve_expr_recovering(items, depth + 1, None, diagnostics);
                let item_ty = match &ri.ty {
                    Type::List(inner) => (**inner).clone(),
                    ty if is_error_type(ty) => error_type(),
                    _ => {
                        push_resolver_diag(
                            diagnostics,
                            error("TYPE", "collection operation requires a list", span),
                        );
                        error_type()
                    }
                };
                let prev = self.locals.insert(
                    binding.clone(),
                    crate::actions::local(
                        binding,
                        item_ty.clone(),
                        format!("lambda:{binding}"),
                        span,
                    ),
                );
                let rb = self.resolve_expr_recovering(body, depth + 1, None, diagnostics);
                if let Some(prev) = prev {
                    self.locals.insert(binding.clone(), prev);
                } else {
                    self.locals.remove(binding);
                }
                if !is_error_type(&ri.ty) && !is_error_type(&item_ty) && !is_error_type(&rb.ty) {
                    match self.expression_context(source, depth, context) {
                        Ok(value) => value,
                        Err(err) => {
                            push_resolver_diag(diagnostics, err);
                            error_expr(span)
                        }
                    }
                } else {
                    error_expr(span)
                }
            }
            A::PairTransform {
                name,
                items,
                other,
                first,
                second,
                body,
            } => {
                let ri = self.resolve_expr_recovering(items, depth + 1, None, diagnostics);
                let ro = other
                    .as_ref()
                    .map(|o| self.resolve_expr_recovering(o, depth + 1, None, diagnostics));
                let first_ty = match &ri.ty {
                    Type::List(inner) => (**inner).clone(),
                    _ => error_type(),
                };
                let second_ty = match (name.as_str(), ro.as_ref()) {
                    ("map_indexed", None) => Type::Number,
                    ("zip_with", Some(o)) => match &o.ty {
                        Type::List(inner) => (**inner).clone(),
                        _ => error_type(),
                    },
                    _ => error_type(),
                };
                let p1 = self.locals.insert(
                    first.clone(),
                    crate::actions::local(first, first_ty, format!("lambda:{first}"), span),
                );
                let p2 = self.locals.insert(
                    second.clone(),
                    crate::actions::local(second, second_ty, format!("lambda:{second}"), span),
                );
                let rb = self.resolve_expr_recovering(body, depth + 1, None, diagnostics);
                if let Some(p2) = p2 {
                    self.locals.insert(second.clone(), p2);
                } else {
                    self.locals.remove(second);
                }
                if let Some(p1) = p1 {
                    self.locals.insert(first.clone(), p1);
                } else {
                    self.locals.remove(first);
                }
                let no_err = !is_error_type(&ri.ty)
                    && ro.as_ref().is_none_or(|o| !is_error_type(&o.ty))
                    && !is_error_type(&rb.ty);
                if no_err {
                    match self.expression_context(source, depth, context) {
                        Ok(value) => value,
                        Err(err) => {
                            push_resolver_diag(diagnostics, err);
                            error_expr(span)
                        }
                    }
                } else {
                    error_expr(span)
                }
            }
            A::Fold {
                items,
                initial,
                accumulator,
                binding,
                body,
            } => {
                let ri = self.resolve_expr_recovering(items, depth + 1, None, diagnostics);
                let rinit = self.resolve_expr_recovering(initial, depth + 1, context, diagnostics);
                let item_ty = match &ri.ty {
                    Type::List(inner) => (**inner).clone(),
                    _ => error_type(),
                };
                let p_acc = self.locals.insert(
                    accumulator.clone(),
                    crate::actions::local(
                        accumulator,
                        rinit.ty.clone(),
                        format!("lambda:{accumulator}"),
                        span,
                    ),
                );
                let p_bind = self.locals.insert(
                    binding.clone(),
                    crate::actions::local(binding, item_ty, format!("lambda:{binding}"), span),
                );
                let rb =
                    self.resolve_expr_recovering(body, depth + 1, Some(&rinit.ty), diagnostics);
                if let Some(p) = p_bind {
                    self.locals.insert(binding.clone(), p);
                } else {
                    self.locals.remove(binding);
                }
                if let Some(p) = p_acc {
                    self.locals.insert(accumulator.clone(), p);
                } else {
                    self.locals.remove(accumulator);
                }
                if !is_error_type(&ri.ty) && !is_error_type(&rinit.ty) && !is_error_type(&rb.ty) {
                    match self.expression_context(source, depth, context) {
                        Ok(value) => value,
                        Err(err) => {
                            push_resolver_diag(diagnostics, err);
                            error_expr(span)
                        }
                    }
                } else {
                    error_expr(span)
                }
            }
            A::Variant { value, .. } => {
                let mut child_err = false;
                if let Some(v) = value {
                    let rv = self.resolve_expr_recovering(v, depth + 1, None, diagnostics);
                    child_err = is_error_type(&rv.ty);
                }
                if !child_err {
                    match self.expression_context(source, depth, context) {
                        Ok(value) => value,
                        Err(err) => {
                            push_resolver_diag(diagnostics, err);
                            error_expr(span)
                        }
                    }
                } else {
                    error_expr(span)
                }
            }
            A::AssociatedCall { arguments, .. } => {
                let mut child_err = false;
                for arg in arguments {
                    let rv = self.resolve_expr_recovering(arg, depth + 1, None, diagnostics);
                    if is_error_type(&rv.ty) {
                        child_err = true;
                    }
                }
                if !child_err {
                    match self.expression_context(source, depth, context) {
                        Ok(value) => value,
                        Err(err) => {
                            push_resolver_diag(diagnostics, err);
                            error_expr(span)
                        }
                    }
                } else {
                    error_expr(span)
                }
            }
            A::Index(base, key) => {
                let rk = self.resolve_expr_recovering(key, depth + 1, None, diagnostics);
                if is_error_type(&rk.ty) {
                    return error_expr(span);
                }
                let _ = base;
                match self.expression_context(source, depth, context) {
                    Ok(value) => value,
                    Err(err) => {
                        push_resolver_diag(diagnostics, err);
                        error_expr(span)
                    }
                }
            }
        }
    }
}

const ERROR_SENTINEL_TYPE: &str = "$error";

pub(crate) fn error_type() -> ast::Type {
    ast::Type::Record(ERROR_SENTINEL_TYPE.into())
}

pub(crate) fn is_error_type(ty: &ast::Type) -> bool {
    matches!(ty, ast::Type::Record(name) if name == ERROR_SENTINEL_TYPE)
}

pub(crate) fn error_expr(span: ast::Span) -> Expr {
    Expr {
        origins: vec![],
        kind: ExprKind::Literal(ast::Value::Null),
        ty: error_type(),
        span,
        dependencies: DepMap::new(),
        derived_depth: 0,
        evaluation_depth: 1,
        computed_fields: NameSet::new(),
    }
}

fn push_resolver_diag(diagnostics: &mut Vec<Diagnostic>, diagnostic: Diagnostic) {
    if diagnostics.len() >= super::parser::MAX_RECOVERY_DIAGNOSTICS {
        return;
    }
    if diagnostics.iter().any(|existing| {
        existing.code == diagnostic.code
            && existing.message == diagnostic.message
            && existing.line == diagnostic.line
            && existing.column == diagnostic.column
            && existing.range == diagnostic.range
    }) {
        return;
    }
    diagnostics.push(diagnostic);
}

fn callback_conflict(program: &ast::Program, name: &str) -> Option<String> {
    super::calls::callback_conflict(
        name,
        program.functions.iter().any(|f| f.name == name),
        program.scalars.contains_key(name),
    )
}

fn missing_callback(program: &ast::Program, name: &str, span: ast::Span) -> Option<Diagnostic> {
    let call = super::calls::lookup(name)?;
    if call.callback == super::calls::Callback::Ordinary
        || program.functions.iter().any(|f| f.name == name)
        || program.scalars.contains_key(name)
    {
        return None;
    }
    Some(error(
        "TYPE",
        format!("expected an inline callback: {}", call.signature),
        span,
    ))
}

fn is_known_builtin_call(program: &ast::Program, name: &str) -> bool {
    super::calls::lookup(name).is_some_and(|call| call.available(program.native_profile))
        || crate::values::scalar(program, &ast::Type::Record(name.into())).is_some()
}

#[cfg(test)]
mod formatting_tests {
    use super::*;

    #[test]
    fn supplied_prop_cuts_the_formatting_dependency_through_its_default() {
        let program = crate::parser::parse(
            r#"app "Default demand" { layout workspace;
                component Card { prop base:text; prop label:text=base;
                    view { <p>{base}</p><p>{plural(1,label,label)}</p> }
                }
                actor main { state seed:text="seed"; view {
                    <Card base={seed} label="fixed"></Card>
                    <Card base={seed}></Card>
                } }
            }"#,
        )
        .unwrap();
        let mut ctx = PropFmtCtx::new(&program, None);
        let mounts = &program.actors[0].view;
        assert!(!ctx.node(&mounts[0], "seed", 0));
        assert!(ctx.node(&mounts[1], "seed", 0));

        let mut capped = PropFmtCtx::new(&program, None);
        capped.work = crate::limits::composition_work() - 1;
        let _ = capped.node(&mounts[1], "seed", 0);
        let mut owner = 0;
        assert_eq!(capped.account(&mut owner).unwrap_err().code, "UIX_SLOT");
        assert_eq!(owner, 0);
    }

    #[test]
    fn relays_reuse_equivalent_fills_and_distinguish_formatting_fills() {
        let levels = 10;
        let mut declarations = String::from(
            r#"component C0 { prop x:text; slot body(v:text);
                view { <slot name="body" v={x}><p>{v}</p></slot> } }"#,
        );
        for i in 1..levels {
            let child = i - 1;
            let mount = format!(
                r#"<C{child} x={{x}}><fill name="body" let:v="v">
                    <slot name="body" v={{v}}><p>{{v}}</p></slot>
                </fill></C{child}>"#
            );
            declarations.push_str(&format!(
                "component C{i} {{ prop x:text; slot body(v:text); view {{ {mount}{mount} }} }}"
            ));
        }
        let root = levels - 1;
        let source = format!(
            r#"app "Relay demand" {{
                layout workspace;
                {declarations}
                actor main {{ state seed:text = "seed"; view {{
                    <C{root} x={{seed}}><fill name="body" let:v="label"><p>{{label}}</p></fill></C{root}>
                    <C{root} x={{seed}}><fill name="body" let:v="label"><p>{{plural(1,label,label)}}</p></fill></C{root}>
                }} }}
            }}"#
        );
        let program = crate::parser::parse(&source).unwrap();
        let mut ctx = PropFmtCtx::new(&program, None);
        let mounts = &program.actors[0].view;
        assert!(!ctx.node(&mounts[0], "seed", 0));
        assert!(ctx.node(&mounts[1], "seed", 0));
        assert_eq!(ctx.visits, 2 * levels);
    }

    #[test]
    fn nested_slot_bindings_share_fallback_demand() {
        let depth = 16;
        for (leaf, expected) in [("{a}", false), ("{plural(1, a, b)}", true)] {
            let mut view = String::from(r#"<slot name="body" a={seed} b={seed}>"#);
            for _ in 1..depth {
                view.push_str(r#"<slot name="body" a={pick(a,b)} b={pick(a,b)}>"#);
            }
            view.push_str(&format!("<p>{leaf}</p>"));
            view.push_str(&"</slot>".repeat(depth));
            let source = format!(
                r#"app "Nested slot demand" {{
                    layout workspace;
                    fn pick(x:text,y:text)->text=x;
                    component Nested {{
                        prop seed:text;
                        slot body(a:text,b:text);
                        view {{ {view} }}
                    }}
                    actor main {{ view {{ <p>main</p> }} }}
                }}"#
            );
            let program = crate::parser::parse(&source).unwrap();
            let mut ctx = PropFmtCtx::new(&program, None);
            assert_eq!(
                ctx.component_prop(&program.components[0], "seed", 0),
                expected
            );
            assert!(
                ctx.node_visits <= depth * 4 + 8,
                "visited {} nodes for {depth} nested outlets",
                ctx.node_visits
            );
        }
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn independent_owner_allowances_share_bounded_pass_totals() {
        let program = crate::parser::parse(
            "app \"Budget\"{layout workspace;actor main{derive value:number=1;view{<p>value</p>}}}",
        )
        .unwrap();
        let policy: crate::check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
        let authority = super::super::authority::Authority::from(&policy);
        let mut resolver = Resolver::new(
            &program,
            &program.actors[0],
            &authority,
            &crate::web::native::TARGET,
        )
        .unwrap();
        resolver.definitions().unwrap();
        assert!(resolver.metadata_count > 0);
        let mut work = WorkBudget {
            metadata: 32_000_000 - resolver.metadata_count,
            ..Default::default()
        };
        let mut limits = crate::limits::CompilerLimits::default();
        limits.set("metadata_total_work", 32_000_000).unwrap();
        limits.run(|| {
            work.retain(&resolver).unwrap();
            assert_eq!(work.metadata, crate::limits::metadata_total_work());
            assert_eq!(work.retain(&resolver).unwrap_err().code, "IR_SIZE");
        });
        // The same ledger can exceed the old ceiling under the default policy.
        work.retain(&resolver).unwrap();
        resolver.composition_work = crate::limits::composition_work();
        let mut work = WorkBudget {
            metadata: 0,
            composition: crate::limits::composition_total_work()
                - crate::limits::composition_work(),
            origins: 0,
            collection_feature: false,
        };
        work.retain(&resolver).unwrap();
        assert_eq!(work.composition, crate::limits::composition_total_work());
        assert_eq!(work.retain(&resolver).unwrap_err().code, "UIX_SLOT");
        assert_eq!(resolver.composition_work, crate::limits::composition_work());
    }

    #[test]
    fn function_and_component_origins_share_the_pass_allowance() {
        let mut program = crate::parser::parse("app \"Origins\"{layout workspace;fn constant()->number=1;component Cell{view{<p>{1}</p>}}actor main{view{<p>main</p>}}}").unwrap();
        struct Origins;
        impl super::super::source_visit::Visitor for Origins {
            fn span(&mut self, _: &mut ast::Span) {}
            fn expression(&mut self, expression: &mut ast::Expr) {
                expression.origins.push(super::super::source::Origin {
                    kind: super::super::source::OriginKind::Substitution,
                    span: expression.span,
                });
            }
        }
        super::super::source_visit::program(&mut program, &mut Origins);
        let policy: crate::check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
        let authority = super::super::authority::Authority::from(&policy);
        let function = &program.functions[0];
        let mut resolver = Resolver::in_environment(
            &program,
            super::super::environment::Environment::function(function),
            &authority,
            &crate::web::native::TARGET,
        )
        .unwrap();
        resolver.expression(&function.body).unwrap();
        assert!(resolver.origin_work() > 0);
        let limit = crate::limits::origin_total_work();
        let mut functions = WorkBudget {
            origins: limit - resolver.origin_work(),
            ..Default::default()
        };
        functions.retain(&resolver).unwrap();
        assert_eq!(functions.origins, limit);
        assert_eq!(
            functions.retain(&resolver).unwrap_err().code,
            "SOURCE_LIMIT"
        );

        let mut measured = WorkBudget::default();
        super::super::components::check_templates(
            &program,
            &authority,
            &crate::web::native::TARGET,
            &mut measured,
        )
        .unwrap();
        assert!(measured.origins > 0);
        let mut combined = WorkBudget {
            origins: limit - measured.origins - resolver.origin_work(),
            ..Default::default()
        };
        combined.retain(&resolver).unwrap();
        super::super::components::check_templates(
            &program,
            &authority,
            &crate::web::native::TARGET,
            &mut combined,
        )
        .unwrap();
        assert_eq!(combined.origins, limit);
        let error = super::super::components::check_templates(
            &program,
            &authority,
            &crate::web::native::TARGET,
            &mut combined,
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "SOURCE_LIMIT");
        assert_eq!(error.range, program.components[0].span.range);
        // A new abstract or concrete checking pass starts from its own allowance.
        let mut independent = WorkBudget::default();
        independent.retain(&resolver).unwrap();
        assert_eq!(independent.origins, resolver.origin_work());
    }

    #[test]
    fn copied_expression_origins_have_an_independent_limit() {
        let span = ast::Span::parsed(1, 1, 0, 1);
        let value = Expr {
            kind: ExprKind::Literal(ast::Value::Null),
            ty: ast::Type::Text,
            span,
            dependencies: DepMap::new(),
            derived_depth: 0,
            evaluation_depth: 1,
            computed_fields: NameSet::new(),
            origins: vec![
                super::super::source::Origin {
                    kind: super::super::source::OriginKind::Substitution,
                    span
                };
                128
            ],
        };
        let mut syntax = 1_999_999;
        let mut origins = 0;
        let mut limits = crate::limits::CompilerLimits::default();
        limits.set("metadata_work", 2_000_000).unwrap();
        limits.run(|| {
            charge_clone(&value, &mut syntax, &mut origins, span).unwrap();
            assert_eq!(syntax, crate::limits::metadata_work());
            assert_eq!(origins, 128);
            assert_eq!(
                charge_clone(&value, &mut syntax, &mut origins, span)
                    .unwrap_err()
                    .code,
                "IR_SIZE"
            );
        });
        charge_clone(&value, &mut syntax, &mut origins, span).unwrap();
        assert!(syntax > 2_000_000);
        let mut syntax = 0;
        let mut origins = crate::limits::origin_work();
        assert_eq!(
            charge_clone(&value, &mut syntax, &mut origins, span)
                .unwrap_err()
                .code,
            "SOURCE_LIMIT"
        );
    }
}

#[cfg(test)]
mod conversion_tests {
    use super::*;
    use crate::backends::web::profile::Profile;

    fn main_policy() -> crate::check::Policy {
        crate::check::Policy {
            formatting: None,
            document: None,
            scalars: BTreeMap::new(),
            unions: BTreeMap::new(),
            schema_version: crate::check::POLICY_SCHEMA_VERSION,
            data: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            actors: BTreeMap::from([(
                "main".into(),
                crate::check::ActorPolicy {
                    reads: vec![],
                    uses: vec![],
                },
            )]),
            operations: BTreeMap::new(),
            records: BTreeMap::new(),
            providers: BTreeMap::new(),
        }
    }

    fn derived_call_name(checked: &crate::check::Checked<'_>, name: &str) -> String {
        let d = checked.ir.actors[0]
            .derived
            .iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("missing derive {name}"));
        match &d.value.kind {
            ExprKind::Call(call_name, _) => call_name.clone(),
            other => panic!("expected Call for {name}, got {other:?}"),
        }
    }

    #[test]
    fn tier1_to_3_conversions_resolve_to_exact_ir_contract_and_schema_version() {
        let source = r#"app "AllConv" {
            layout workspace;
            type Int8 = integer { bits: 8; signed: true; };
            type Int32 = integer { bits: 32; signed: true; };
            type Int64 = integer { bits: 64; signed: true; };
            type Money = decimal { precision: 10; scale: 2; };
            type BigMoney = decimal { precision: 14; scale: 4; };
            type SmallWhole = decimal { precision: 12; scale: 0; };
            type SmallDec = decimal { precision: 4; scale: 2; };
            type Day = date;
            type Stamp = instant;
            type Payload = json;
            type ShortText = text { max_utf8_bytes: 32; };
            record Item { id: Int32; label: text; }
            actor main {
                state s: text = "42";
                state st: ShortText = "42";
                state n: number = 12.5;
                state i8: Int8 = "7";
                state i32: Int32 = "42";
                state i64: Int64 = "9007199254740991";
                state sw: SmallWhole = "100";
                state m: Money = "12.50";
                state bm: BigMoney = "12.5000";
                state d: Day = "2024-03-10";
                state ts: Stamp = "2024-03-10T12:00:00.000Z";
                state raw: Payload = "{\"id\":1,\"label\":\"ok\"}";
                state item: Item = { id: "1", label: "ok" };
                state r: Rounding = "half_even";
                state z: Zone = "utc";

                // Tier 1
                derive t1_parse_num: option<number> = number(s);
                derive t1_parse_num_named: option<number> = number(st);
                derive t1_id_num: number = number(n);
                derive t1_to_num_i32: number = number(i32);
                derive t1_to_num_sw: number = number(sw);
                derive t1_exact_i64: option<number> = exact_number(i64);
                derive t1_exact_dec: option<number> = exact_number(m);
                derive t1_approx_i64: number = approx_number(i64);
                derive t1_approx_dec: number = approx_number(m);
                derive t1_bool: option<bool> = bool(s);
                derive t1_trunc: number = trunc(n);
                derive t1_int_parse_legacy: option<Int32> = Int32(s);
                derive t1_int_from_num: option<Int32> = Int32(n);
                derive t1_int_widen: Int32 = Int32(i8);
                derive t1_int_narrow: option<Int8> = Int8(i32);
                derive t1_dec_from_int_infallible: Money = Money(i8);
                derive t1_dec_from_int_fallible: option<SmallDec> = SmallDec(i8);
                derive t1_dec_widen: BigMoney = BigMoney(m);
                derive t1_dec_from_num: option<Money> = Money::from_number(n, r);
                derive t1_dec_rescale: option<Money> = Money::rescale(bm, r);
                derive t1_int_from_dec: option<Int32> = Int32::from_decimal(m, r);

                // Tier 2
                derive t2_parse_int: option<Int32> = Int32::parse(s);
                derive t2_parse_dec: option<Money> = Money::parse(s);
                derive t2_parse_dec_rnd: option<Money> = Money::parse_rounded(s, r);
                derive t2_to_fixed: option<text> = to_fixed(n, 2);
                derive t2_fmt_num_dyn: text = format_number(n, DecimalFormat { min_fraction: 1, max_fraction: 2, rounding: Rounding::literal("half_even"), grouping: Grouping::literal("grouped") });
                derive t2_fmt_num_const: text = format_number(1234.1, DecimalFormat { min_fraction: 1, max_fraction: 2, rounding: Rounding::literal("half_even"), grouping: Grouping::literal("grouped") });
                derive t2_try_text: option<text> = try_text(i32);
                derive t2_epoch_ms: number = epoch_ms(ts);
                derive t2_from_epoch_f: option<Stamp> = Stamp::from_epoch_ms(n);
                derive t2_from_epoch_i: option<Stamp> = Stamp::from_epoch_ms(i64);
                derive t2_date_utc: Day = Day::from_instant_utc(ts);
                derive t2_date_zone: option<Day> = Day::from_instant(ts, z);
                derive t2_inst_utc: Stamp = Stamp::from_date_utc(d);
                derive t2_inst_zone: option<Stamp> = Stamp::from_date(d, z);
                derive t2_parts: DateParts = date_parts(d);
                derive t2_from_parts: option<Day> = Day::from_parts(2024, 3, 10);

                // Tier 3
                derive t3_parse_rad: option<Int32> = Int32::parse_radix(s, 16);
                derive t3_fmt_rad_i: option<text> = format_radix(i32, 16);
                derive t3_fmt_rad_n: option<text> = format_radix(n, 2);
                derive t3_cp_at: option<number> = code_point_at(s, 0);
                derive t3_from_cp: option<text> = from_code_point(65);
                derive t3_decode: option<Item> = decode_json::<Item>(raw);
                derive t3_encode: option<Payload> = Payload::encode(item);

                view { <p>{t2_fmt_num_const}</p> }
            }
        }"#;
        let program = crate::parser::parse(source).unwrap();
        let policy = main_policy();
        let checked = crate::check::check_profile(&program, &policy, Profile::Uix1).unwrap();
        assert_eq!(checked.ir.schema_version, CONVERSION_SCHEMA_VERSION);
        assert!(checked.schemas.contains_key("DateParts"));
        assert!(checked.formatting.is_some());

        assert_eq!(derived_call_name(&checked, "t1_parse_num"), "$parse_number");
        assert_eq!(
            derived_call_name(&checked, "t1_parse_num_named"),
            "$parse_number"
        );
        // number(number) lowers directly to `n`
        let id_num = checked.ir.actors[0]
            .derived
            .iter()
            .find(|d| d.name == "t1_id_num")
            .unwrap();
        assert!(matches!(id_num.value.kind, ExprKind::Source(_)));
        assert!(id_num.value.dependencies.contains_key("state:n"));

        assert_eq!(derived_call_name(&checked, "t1_to_num_i32"), "$to_number");
        assert_eq!(derived_call_name(&checked, "t1_to_num_sw"), "$to_number");
        assert_eq!(derived_call_name(&checked, "t1_exact_i64"), "$exact_number");
        assert_eq!(derived_call_name(&checked, "t1_exact_dec"), "$exact_number");
        assert_eq!(
            derived_call_name(&checked, "t1_approx_i64"),
            "$approx_number"
        );
        assert_eq!(
            derived_call_name(&checked, "t1_approx_dec"),
            "$approx_number"
        );
        assert_eq!(derived_call_name(&checked, "t1_bool"), "$parse_bool");
        assert_eq!(derived_call_name(&checked, "t1_trunc"), "trunc");
        assert_eq!(
            derived_call_name(&checked, "t1_int_parse_legacy"),
            "$parse:Int32"
        );
        assert_eq!(
            derived_call_name(&checked, "t1_int_from_num"),
            "$from_number:Int32"
        );
        assert_eq!(
            derived_call_name(&checked, "t1_int_widen"),
            "$conv_int:Int32"
        );
        assert_eq!(
            derived_call_name(&checked, "t1_int_narrow"),
            "$conv_int:Int8"
        );
        assert_eq!(
            derived_call_name(&checked, "t1_dec_from_int_infallible"),
            "$int_to_dec:Money"
        );
        assert_eq!(
            derived_call_name(&checked, "t1_dec_from_int_fallible"),
            "$int_to_dec:SmallDec"
        );
        assert_eq!(
            derived_call_name(&checked, "t1_dec_widen"),
            "$widen_dec:BigMoney"
        );
        assert_eq!(
            derived_call_name(&checked, "t1_dec_from_num"),
            "$dec_from_number:Money"
        );
        assert_eq!(
            derived_call_name(&checked, "t1_dec_rescale"),
            "$dec_rescale:Money"
        );
        assert_eq!(
            derived_call_name(&checked, "t1_int_from_dec"),
            "$int_from_dec:Int32"
        );

        // Verify dependency merging across BOTH arguments of AssociatedCall
        let dec_from_num = checked.ir.actors[0]
            .derived
            .iter()
            .find(|d| d.name == "t1_dec_from_num")
            .unwrap();
        assert!(dec_from_num.value.dependencies.contains_key("state:n"));
        assert!(dec_from_num.value.dependencies.contains_key("state:r"));

        assert_eq!(
            derived_call_name(&checked, "t2_parse_int"),
            "$parse_int:Int32"
        );
        assert_eq!(
            derived_call_name(&checked, "t2_parse_dec"),
            "$parse_dec:Money"
        );
        assert_eq!(
            derived_call_name(&checked, "t2_parse_dec_rnd"),
            "$parse_dec_rounded:Money"
        );
        assert_eq!(derived_call_name(&checked, "t2_to_fixed"), "$to_fixed");
        assert_eq!(
            derived_call_name(&checked, "t2_fmt_num_dyn"),
            "format_number"
        );
        let fmt_const = checked.ir.actors[0]
            .derived
            .iter()
            .find(|d| d.name == "t2_fmt_num_const")
            .unwrap();
        assert!(matches!(
            &fmt_const.value.kind,
            ExprKind::Literal(ast::Value::Text(s)) if s == "1,234.1"
        ));
        assert_eq!(derived_call_name(&checked, "t2_try_text"), "$try_text");
        assert_eq!(derived_call_name(&checked, "t2_epoch_ms"), "$epoch_ms");
        assert_eq!(
            derived_call_name(&checked, "t2_from_epoch_f"),
            "$from_epoch_ms:Stamp"
        );
        assert_eq!(
            derived_call_name(&checked, "t2_from_epoch_i"),
            "$from_epoch_ms:Stamp"
        );
        assert_eq!(derived_call_name(&checked, "t2_date_utc"), "$date_utc:Day");
        assert_eq!(
            derived_call_name(&checked, "t2_date_zone"),
            "$date_zone:Day"
        );
        assert_eq!(
            derived_call_name(&checked, "t2_inst_utc"),
            "$instant_utc:Stamp"
        );
        assert_eq!(
            derived_call_name(&checked, "t2_inst_zone"),
            "$instant_zone:Stamp"
        );
        assert_eq!(derived_call_name(&checked, "t2_parts"), "$date_parts");
        assert_eq!(
            derived_call_name(&checked, "t2_from_parts"),
            "$date_from_parts:Day"
        );

        assert_eq!(
            derived_call_name(&checked, "t3_parse_rad"),
            "$parse_radix:Int32"
        );
        assert_eq!(derived_call_name(&checked, "t3_fmt_rad_i"), "$format_radix");
        assert_eq!(derived_call_name(&checked, "t3_fmt_rad_n"), "$format_radix");
        assert_eq!(derived_call_name(&checked, "t3_cp_at"), "$code_point_at");
        assert_eq!(
            derived_call_name(&checked, "t3_from_cp"),
            "$from_code_point"
        );
        assert_eq!(derived_call_name(&checked, "t3_decode"), "$decode_json");
        assert_eq!(
            derived_call_name(&checked, "t3_encode"),
            "$encode_json:Payload"
        );
    }

    #[test]
    fn backwards_compatibility_preserves_schema_version_user_fns_and_user_types() {
        let policy = main_policy();
        // 1. Unchanged legacy program keeps SCHEMA_VERSION (38) and does not leak DateParts.
        let unchanged = crate::parser::parse(
            r#"app "Legacy" { layout workspace; actor main { state x: number = 1; view { <p>{text(x)}</p> } } }"#,
        )
        .unwrap();
        let checked = crate::check::check_profile(&unchanged, &policy, Profile::Legacy).unwrap();
        assert_eq!(checked.ir.schema_version, SCHEMA_VERSION);
        assert!(!checked.schemas.contains_key("DateParts"));

        // 2. User-declared Rounding, DateParts, and functions named like new builtins keep precedence.
        let shadowed = crate::parser::parse(
            r#"app "Shadow" {
                layout workspace;
                record Rounding { mode: text; }
                record DateParts { label: text; }
                fn trunc(x: number) -> number = x + 1;
                fn to_fixed(x: number, y: number) -> number = x + y;
                fn format_number(x: number) -> number = x;
                fn decode_json(x: text) -> text = x;
                actor main {
                    state r: Rounding = { mode: "custom" };
                    state dp: DateParts = { label: "custom" };
                    derive a: number = trunc(2);
                    derive b: number = to_fixed(1, 2);
                    derive c: number = format_number(3);
                    derive d: text = decode_json(r.mode);
                    view { <p>{dp.label}</p> }
                }
            }"#,
        )
        .unwrap();
        let checked = crate::check::check_profile(&shadowed, &policy, Profile::Legacy).unwrap();
        assert_eq!(checked.ir.schema_version, SCHEMA_VERSION);

        // 3. Fallback Rounding and DateParts work in web-legacy when not declared by user.
        let legacy_conv = crate::parser::parse(
            r#"app "LegacyConv" {
                layout workspace;
                type Money = decimal { precision: 10; scale: 2; };
                type Day = date;
                actor main {
                    state n: number = 1.25;
                    state d: Day = "2024-03-10";
                    derive m: option<Money> = Money::from_number(n, Rounding::literal("half_even"));
                    derive parts: DateParts = date_parts(d);
                    derive yr: number = parts.year;
                    view { <p>{text(yr)}</p> }
                }
            }"#,
        )
        .unwrap();
        let checked = crate::check::check_profile(&legacy_conv, &policy, Profile::Legacy).unwrap();
        assert_eq!(checked.ir.schema_version, CONVERSION_SCHEMA_VERSION);
        assert!(checked.schemas.contains_key("DateParts"));
    }

    #[test]
    fn type_errors_reject_lossy_number_narrowing_dec_non_wire_and_legacy_tz() {
        let policy = main_policy();
        let bad_cases = [
            // number(Int64) rejected
            (
                r#"app "E1" { layout workspace; type I64 = integer { bits: 64; signed: true; }; actor main { state x: I64 = "1"; derive n: number = number(x); view { <p>x</p> } } }"#,
                Profile::Legacy,
                "TYPE",
            ),
            // number(Money) rejected
            (
                r#"app "E2" { layout workspace; type Money = decimal { precision: 10; scale: 2; }; actor main { state x: Money = "1.00"; derive n: number = number(x); view { <p>x</p> } } }"#,
                Profile::Legacy,
                "TYPE",
            ),
            // narrowing decimal without rescale rejected
            (
                r#"app "E3" { layout workspace; type D2 = decimal { precision: 10; scale: 2; }; type D4 = decimal { precision: 12; scale: 4; }; actor main { state x: D4 = "1.0000"; derive y: D2 = D2(x); view { <p>x</p> } } }"#,
                Profile::Legacy,
                "TYPE",
            ),
            // decode_json::<option<number>> rejected (nested option)
            (
                r#"app "E4" { layout workspace; type J = json; actor main { state j: J = "1"; derive y: option<number> = decode_json::<option<number>>(j); view { <p>x</p> } } }"#,
                Profile::Legacy,
                "TYPE",
            ),
            // decode_json::<element_ref<element>> rejected (non-Wire)
            (
                r#"app "E5" { layout workspace; type J = json; actor main { state j: J = "{}"; derive y: option<element_ref<element>> = decode_json::<element_ref<element>>(j); view { <p>x</p> } } }"#,
                Profile::Uix1,
                "TYPE",
            ),
            // retired built-in `document` type rejected with UNKNOWN_TYPE
            (
                r#"app "E5b" { layout workspace; type J = json; actor main { state j: J = "{}"; derive y: option<document> = decode_json::<document>(j); view { <p>x</p> } } }"#,
                Profile::Uix1,
                "UNKNOWN_TYPE",
            ),
            // Date::from_instant in web-legacy rejected
            (
                r#"app "E6" { layout workspace; type Day = date; type Ts = instant; actor main { state ts: Ts = "2024-01-01T00:00:00.000Z"; derive d: option<Day> = Day::from_instant(ts, "utc"); view { <p>x</p> } } }"#,
                Profile::Legacy,
                "UIX_PROFILE",
            ),
            // format_number in web-legacy rejected
            (
                r#"app "E7" { layout workspace; actor main { state n: number = 1; derive s: text = format_number(n, n); view { <p>{s}</p> } } }"#,
                Profile::Legacy,
                "UIX_FORMAT",
            ),
            // decode_json::<Zone> rejected in web-uix-1 (UIX-13 table-validated scalar)
            (
                r#"app "E8" { layout workspace; type J = json; actor main { state j: J = "\"utc\""; derive z: option<Zone> = decode_json::<Zone>(j); view { <p>x</p> } } }"#,
                Profile::Uix1,
                "TYPE",
            ),
            // decode_json::<CurrencyCode> rejected in web-uix-1
            (
                r#"app "E9" { layout workspace; type J = json; actor main { state j: J = "\"USD\""; derive c: option<CurrencyCode> = decode_json::<CurrencyCode>(j); view { <p>x</p> } } }"#,
                Profile::Uix1,
                "TYPE",
            ),
            // Json::encode(Zone) rejected in web-uix-1
            (
                r#"app "E10" { layout workspace; type J = json; actor main { state z: Zone = "utc"; derive j: option<J> = J::encode(z); view { <p>x</p> } } }"#,
                Profile::Uix1,
                "TYPE",
            ),
            // 0-arg scalar associated call emits TYPE (not SCALAR_LITERAL)
            (
                r#"app "E11" { layout workspace; type Money = decimal { precision: 10; scale: 2; }; actor main { derive m: option<Money> = Money::from_number(); view { <p>x</p> } } }"#,
                Profile::Legacy,
                "TYPE",
            ),
            (
                r#"app "E12" { layout workspace; type I32 = integer { bits: 32; signed: true; }; actor main { derive x: option<I32> = I32::parse(); view { <p>x</p> } } }"#,
                Profile::Legacy,
                "TYPE",
            ),
            // 0-arg literal still emits SCALAR_LITERAL
            (
                r#"app "E13" { layout workspace; type Money = decimal { precision: 10; scale: 2; }; actor main { derive m: Money = Money::literal(); view { <p>x</p> } } }"#,
                Profile::Legacy,
                "SCALAR_LITERAL",
            ),
            // decode_json::<UnknownType> emits UNKNOWN_TYPE
            (
                r#"app "E14" { layout workspace; type J = json; actor main { state j: J = "{}"; derive ok: bool = has_value(decode_json::<NoSuchType>(j)); view { <p>x</p> } } }"#,
                Profile::Legacy,
                "UNKNOWN_TYPE",
            ),
        ];
        for (src, profile, expected_code) in bad_cases {
            let program = crate::parser::parse(src).unwrap();
            let err = crate::check::check_profile(&program, &policy, profile)
                .err()
                .expect("expected check error");
            assert_eq!(
                err.code, expected_code,
                "source: {src}, msg: {}",
                err.message
            );
        }
    }

    #[test]
    fn decode_json_retains_formatting_and_image_event_schemas_in_uix1() {
        let policy = main_policy();
        let fmt_src = r#"app "FmtJson" {
            layout workspace;
            type J = json;
            actor main {
                state raw: J = "{}";
                derive ok: bool = has_value(decode_json::<DecimalFormat>(raw));
                view { <p>{text(ok)}</p> }
            }
        }"#;
        let fmt_program = crate::parser::parse(fmt_src).unwrap();
        let fmt_checked =
            crate::check::check_profile(&fmt_program, &policy, Profile::Uix1).unwrap();
        assert!(fmt_checked.formatting.is_some());
        assert!(fmt_checked.schemas.contains_key("DecimalFormat"));
        assert!(fmt_checked.unions.contains_key("FractionRule"));

        let img_src = r#"app "ImgJson" {
            layout workspace;
            type J = json;
            actor main {
                state raw: J = "{}";
                derive ok: bool = has_value(decode_json::<ImageEvent>(raw));
                view { <p>{text(ok)}</p> }
            }
        }"#;
        let img_program = crate::parser::parse(img_src).unwrap();
        let img_checked =
            crate::check::check_profile(&img_program, &policy, Profile::Uix1).unwrap();
        assert!(img_checked.schemas.contains_key("ImageEvent"));
    }

    #[test]
    fn flow_contract_preserves_taint_across_fallible_conversion_presence_check() {
        let source = r#"app "FlowConv" {
            layout workspace;
            data sink { ok: bool = false; }
            capability write_ok writes sink.ok;
            actor main {
                uses write_ok;
                state secret: text = "42";
                action check_it() {
                    invoke write_ok(has_value(number(secret)));
                }
                view {
                    <input input="secret_in" bind:value={secret}>
                    <button on:click={check_it()}>Go</button>
                }
            }
        }"#;
        let program = crate::parser::parse(source).unwrap();
        let mut policy = main_policy();
        policy.data.insert(
            "sink".into(),
            crate::check::DataPolicy {
                fields: BTreeMap::from([("ok".into(), ast::Type::Bool)]),
            },
        );
        policy.capabilities.insert(
            "write_ok".into(),
            crate::check::CapPolicy {
                store: "sink".into(),
                field: "ok".into(),
            },
        );
        policy
            .actors
            .get_mut("main")
            .unwrap()
            .uses
            .push("write_ok".into());
        let contract = crate::flow_contract::Contract::from_boundary(Some(
            &serde_json::json!({
                "schema_version": 1,
                "nodes": [
                    {"id": "src", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:main/secret_in", "field_path": []}},
                    {"id": "dst", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "write_ok", "field_path": []}}
                ],
                "edges": [{"id": "r1", "from": "src", "to": "dst", "label": "forbid"}]
            })
            .to_string(),
        ))
        .unwrap();
        let result = crate::check::check_profile_with_contract(
            &program,
            &policy,
            Profile::Legacy,
            crate::check::ContractOptions::new(&contract),
        );
        let failure = result
            .err()
            .expect("fallible conversion presence check must preserve taint");
        assert_eq!(failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION");
    }
}
