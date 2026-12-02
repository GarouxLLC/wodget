//! Name/type resolution and bounded expression dependency construction.
use super::ir::*;
use crate::{Diagnostic, ast};
use std::collections::{BTreeMap, BTreeSet};

/// Independent owner allowances plus a whole checking-pass ceiling. Abstract
/// body checks discard their ledger; concrete checking has a fresh ledger.
#[derive(Default)]
pub(crate) struct WorkBudget {
    pub collection_feature: bool,
    metadata: usize,
    composition: usize,
    origins: usize,
}
impl WorkBudget {
    pub(crate) fn retain(&mut self, resolver: &Resolver<'_>) -> Result<(), Diagnostic> {
        self.collection_feature |= resolver.collection_feature;
        self.metadata = self.metadata.saturating_add(resolver.metadata_count);
        self.composition = self.composition.saturating_add(resolver.composition_work);
        self.origins = self.origins.saturating_add(resolver.origin_work());
        if self.metadata > crate::limits::metadata_total_work() {
            return Err(crate::check::err(
                "IR_SIZE",
                "resolution exceeds 32000000 aggregate expression/dependency entries",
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

fn count_parameter_uses(expr: &ast::Expr, param: &str) -> usize {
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
        A::List(items) | A::Call(_, items) => {
            items.iter().map(|v| count_parameter_uses(v, param)).sum()
        }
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
        A::List(items) => items.iter().any(|v| ast_must_eval(program, v, param)),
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
        A::List(items) => items
            .iter()
            .any(|v| ast_calls_formatting(program, v, visited)),
        A::Call(callee, items) => {
            super::formatting::FUNCTIONS.contains(&callee.as_str())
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
fn merge(
    target: &mut BTreeMap<String, Dependency>,
    other: &BTreeMap<String, Dependency>,
    control: bool,
) {
    for (name, dep) in other {
        let current = target.entry(name.clone()).or_insert_with(|| dep.clone());
        current.control |= control || dep.control;
        current.capture |= dep.capture;
        current.via.extend(dep.via.iter().cloned());
    }
}

// Inlining a parameter can copy an already expanded tree. Charge that copy before
// allocating it, including metadata, so nested doubling functions stay bounded.
fn charge_clone(
    value: &Expr,
    count: &mut usize,
    origins: &mut usize,
    span: ast::Span,
) -> Result<(), Diagnostic> {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        *count += 1 + value.dependencies.len() + value.computed_fields.len();
        super::source::charge_origins(origins, value.origins.len(), span)?;
        if *count > crate::limits::metadata_work() {
            return Err(error(
                "IR_SIZE",
                "expanded expressions exceed 2000000 expression/dependency entries per owner",
                span,
            ));
        }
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
            ExprKind::List(values) | ExprKind::Call(_, values) => pending.extend(values),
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
    Ok(())
}

/// A per-actor resolver with memoized definitions and bounded dependency metadata.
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
    derived: Vec<Option<Derived>>,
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
        if actor.derived.len() > crate::limits::actor_derives() {
            return Err(error(
                "IR_SIZE",
                "at most 128 computed fields per actor",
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
            derived: vec![None; actor.derived.len()],
            visiting: vec![],
            metadata_count: 0,
            expression_depth: 0,
        })
    }
    pub fn definitions(&mut self) -> Result<Vec<Derived>, Diagnostic> {
        // Resolve in topological order without consuming the native stack for forward chains.
        let edges: Vec<Vec<usize>> = self
            .actor
            .derived
            .iter()
            .map(|d| {
                let mut names = BTreeSet::new();
                super::components::names(&d.value, &mut names);
                self.actor
                    .derived
                    .iter()
                    .enumerate()
                    .filter_map(|(i, d)| names.contains(&d.name).then_some(i))
                    .collect()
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
            .iter()
            .map(|d| d.clone().expect("resolved definition"))
            .collect())
    }
    fn derive(&mut self, index: usize, span: ast::Span) -> Result<(), Diagnostic> {
        if self.derived[index].is_some() {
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
        if self.visiting.len() >= crate::limits::derive_depth() {
            return Err(error(
                "IR_SIZE",
                "computed dependency chain exceeds 32 fields",
                span,
            ));
        }
        self.visiting.push(index);
        let definition = &self.actor.derived[index];
        let mut value = self.expression_expected(&definition.value, &definition.ty)?;
        if value.derived_depth >= crate::limits::derive_depth() {
            return Err(error(
                "IR_SIZE",
                "computed dependency chain exceeds 32 fields",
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
        let dependencies = BTreeMap::from([(
            format!("state:{}", state.field.name),
            Dependency {
                capture: true,
                source: source.clone(),
                span,
                via: BTreeSet::new(),
                control: false,
            },
        )]);
        Expr {
            origins: vec![],
            kind: ExprKind::Source(source),
            ty: state.field.ty.clone(),
            span,
            dependencies,
            derived_depth: 0,
            evaluation_depth: 1,
            computed_fields: BTreeSet::new(),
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
        self.metadata_count += reference.dependencies.len() + reference.computed_fields.len();
        if self.metadata_count > crate::limits::metadata_work() {
            return Err(error(
                "IR_SIZE",
                "composition dependencies exceed 2000000 expression/dependency entries per owner",
                value.span,
            ));
        }
        merge(&mut value.dependencies, &reference.dependencies, false);
        value
            .computed_fields
            .extend(reference.computed_fields.iter().cloned());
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
        if !source.type_arguments.is_empty()
            && !matches!(&source.kind, ast::ExprKind::Call(n, _) if (n == "join" || n == "document_outline") && !self.program.functions.iter().any(|f| &f.name == n))
        {
            return Err(error(
                "GENERIC",
                "unknown or unspecialized type application",
                source.span,
            ));
        }
        if self.expression_depth >= crate::limits::resolution_depth() {
            return Err(error(
                "IR_SIZE",
                "combined expression/computation depth exceeds 64",
                source.span,
            ));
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
        self.collection_feature |= matches!(&value.kind, ExprKind::PairTransform { .. })
            || matches!(&value.kind, ExprKind::Call(n, args) if n.starts_with("$join:") || n == "document_outline" || n == "document_range_valid" || n == "item_at" || n == "drop" || (n == "split" && args[0].ty != ast::Type::Text));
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
                | A::Match { .. }
        ) {
            return self.composite(source, depth, context);
        }
        let span = source.span;
        if depth > crate::limits::resolution_depth() {
            return Err(error("IR_SIZE", "expression depth exceeds 64", span));
        }
        let mut dependencies = BTreeMap::new();
        let mut derived_depth = 0;
        let mut computed_fields = BTreeSet::new();
        let mut evaluation_depth = 1;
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
                        merge(&mut dependencies, &value.dependencies, false);
                        computed_fields.extend(value.computed_fields.iter().cloned());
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
                        dependencies.insert(
                            format!("resource:{root}.{name}"),
                            Dependency {
                                capture: true,
                                source: reference.clone(),
                                span,
                                via: BTreeSet::new(),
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
                        dependencies.insert(
                            format!("action:{root}.{name}"),
                            Dependency {
                                capture: true,
                                source: reference.clone(),
                                span,
                                via: BTreeSet::new(),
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
                        merge(&mut dependencies, &value.dependencies, false);
                        computed_fields.extend(value.computed_fields.iter().cloned());
                        derived_depth = value.derived_depth;
                        evaluation_depth = value.evaluation_depth + 1;
                        (ExprKind::Field(Box::new(value), name.clone()), ty)
                    }
                } else {
                    let value = self.expression_at(base, depth + 1)?;
                    let ty = crate::types::field(self.program, &value.ty, name)?;
                    merge(&mut dependencies, &value.dependencies, false);
                    computed_fields.extend(value.computed_fields.iter().cloned());
                    derived_depth = value.derived_depth;
                    evaluation_depth = value.evaluation_depth + 1;
                    (ExprKind::Field(Box::new(value), name.clone()), ty)
                }
            }
            A::Record(name, fields) | A::Patch(name, fields) => {
                let patch = matches!(&source.kind, A::Patch(..));
                let builtin = crate::language::builtins::record_for(self.program, name);
                let definition = self
                    .program
                    .records
                    .iter()
                    .find(|r| &r.name == name)
                    .or(builtin.as_ref())
                    .ok_or_else(|| error("UNKNOWN_TYPE", name, span))?;
                let mut seen = BTreeSet::new();
                let mut out = vec![];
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
                    let value = self.expression_context(value, depth + 1, Some(&expected.ty))?;
                    if !crate::types::assignable(&value.ty, &expected.ty) {
                        return Err(error(
                            "TYPE",
                            format!("wrong type for field {name}"),
                            value.span,
                        ));
                    }
                    merge(&mut dependencies, &value.dependencies, false);
                    computed_fields.extend(value.computed_fields.iter().cloned());
                    derived_depth = derived_depth.max(value.derived_depth);
                    evaluation_depth = evaluation_depth.max(value.evaluation_depth + 1);
                    out.push((name.clone(), value));
                }
                if !patch && fields.len() != definition.fields.len() {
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
                let mut out = vec![];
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
                    let value = self.expression_context(value, depth + 1, expected)?;
                    if value.ty == Type::Anchor {
                        return Err(error(
                            "TYPE",
                            "anchor cannot enter a collection or function call",
                            span,
                        ));
                    }
                    merge(&mut dependencies, &value.dependencies, false);
                    computed_fields.extend(value.computed_fields.iter().cloned());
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
                        let saved = std::mem::take(&mut self.locals);
                        let environment = self.actor;
                        self.actor = super::environment::Environment::function(function);
                        let mut pending_bindings = Vec::new();
                        let mut visited_fmt = BTreeSet::from([name.clone()]);
                        let allow_let =
                            !type_contains_ref_or_anchor(self.program, &function.result)
                                && !type_contains_formatting_option(self.program, &function.result)
                                && !ast_calls_formatting(
                                    self.program,
                                    &function.body,
                                    &mut visited_fmt,
                                );
                        for (parameter, mut value) in function.parameters.iter().zip(out) {
                            value.ty = parameter.ty.clone();
                            let bind_let = allow_let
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
                                result
                                    .computed_fields
                                    .extend(arg.computed_fields.iter().cloned());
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
                            self.metadata_count +=
                                1 + result.dependencies.len() + result.computed_fields.len();
                            if result.evaluation_depth > crate::limits::resolution_depth() {
                                return Err(error(
                                    "IR_SIZE",
                                    "combined expression/computation depth exceeds 64",
                                    span,
                                ));
                            }
                            if self.metadata_count > crate::limits::metadata_work() {
                                return Err(error(
                                    "IR_SIZE",
                                    "expanded expressions exceed 2000000 expression/dependency entries per owner",
                                    span,
                                ));
                            }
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
                    let ty = match (name.as_str(), out.as_slice()) {
                        (name, _) if super::formatting::FUNCTIONS.contains(&name) => {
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
                                .is_some()
                                && crate::values::text_type(self.program, &a.ty) =>
                        {
                            Type::Option(Box::new(Type::Record(n.into())))
                        }
                        ("checked_add", [a, b])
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
                        ("compare", [a, b])
                            if a.ty == b.ty && crate::values::ordered(self.program, &a.ty) =>
                        {
                            Type::Number
                        }
                        ("trim" | "lower_ascii" | "upper_ascii", [a])
                            if crate::values::text_type(self.program, &a.ty) =>
                        {
                            a.ty.clone()
                        }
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
                        ("range_anchor" | "key_anchor" | "selection_anchor", _) => {
                            return Err(error(
                                "TYPE",
                                format!(
                                    "{name} requires {}; reader hosts support range_anchor(reader, Range | option<Range>) and key_anchor(reader, text | option<text>); editor hosts support selection_anchor(editor)",
                                    if name == "selection_anchor" {
                                        "one element_ref<editor>"
                                    } else {
                                        "an element_ref<reader> and one target"
                                    }
                                ),
                                span,
                            ));
                        }
                        ("document_range_valid", [a, b, c])
                            if a.ty == Type::Document && b.ty == Type::Text =>
                        {
                            let fields = |ty: &Type| {
                                self.program
                                    .records
                                    .iter()
                                    .find(|r| matches!(ty,Type::Record(n) if &r.name == n))
                            };
                            let valid = fields(&c.ty).is_some_and(|r| {
                                let get =
                                    |name| r.fields.iter().find(|f| f.name == name).map(|f| &f.ty);
                                r.fields.len() == 3
                                    && get("revision") == Some(&Type::Text)
                                    && get("start") == get("end")
                                    && get("start").and_then(fields).is_some_and(|p| {
                                        p.fields.len() == 2
                                            && p.fields
                                                .iter()
                                                .any(|f| f.name == "node" && f.ty == Type::Text)
                                            && p.fields
                                                .iter()
                                                .any(|f| f.name == "offset" && f.ty == Type::Number)
                                    })
                            });
                            if !valid {
                                return Err(error(
                                    "TYPE",
                                    "document_range_valid requires a range {revision:text,start:Position,end:Position}, where Position is {node:text,offset:number}",
                                    span,
                                ));
                            }
                            Type::Bool
                        }
                        ("document_outline", [a]) if a.ty == Type::Document => {
                            let inferred = match context {
                                Some(Type::List(item)) => Some(item.as_ref()),
                                _ => None,
                            };
                            let result = match source.type_arguments.as_slice() {
                                [] => inferred,
                                [ty] => Some(ty),
                                _ => None,
                            };
                            let Some(Type::Record(name)) = result else {
                                return Err(error(
                                    "TYPE",
                                    "document_outline needs a contextual list<Heading> type or explicit ::<Heading>, with {node:text, level:number, text:text}",
                                    span,
                                ));
                            };
                            let valid = self
                                .program
                                .records
                                .iter()
                                .find(|r| r.name == *name)
                                .is_some_and(|r| {
                                    r.fields.len() == 3
                                        && [
                                            ("node", Type::Text),
                                            ("level", Type::Number),
                                            ("text", Type::Text),
                                        ]
                                        .iter()
                                        .all(
                                            |(name, ty)| {
                                                r.fields
                                                    .iter()
                                                    .any(|f| f.name == *name && f.ty == *ty)
                                            },
                                        )
                                });
                            if !valid {
                                return Err(error(
                                    "TYPE",
                                    "document_outline result record must have exactly node:text, level:number and text:text",
                                    span,
                                ));
                            }
                            Type::List(Box::new(Type::Record(name.clone())))
                        }
                        ("document_value", [a]) if a.ty == Type::Document => Type::DocumentValue,
                        ("document_snapshot", [a]) if a.ty == Type::DocumentValue => Type::Document,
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
                                format!("unknown function or invalid arguments: {name}"),
                                span,
                            ));
                        }
                    };
                    let folded = if super::formatting::FUNCTIONS.contains(&name.as_str()) {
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
                                if name == "join" && !source.type_arguments.is_empty() {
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
                    let value = &self.derived[index].as_ref().unwrap().value;
                    derived_depth = value.derived_depth + 1;
                    evaluation_depth = value.evaluation_depth + 1;
                    computed_fields = value.computed_fields.clone();
                    computed_fields.insert(name.clone());
                    dependencies = value.dependencies.clone();
                    for dep in dependencies.values_mut() {
                        dep.via.insert(name.clone());
                    }
                    (
                        ExprKind::Derived {
                            index,
                            name: name.clone(),
                        },
                        value.ty.clone(),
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
                    return Err(error(
                        "UNKNOWN_STATE",
                        format!("unknown local or computed field {}.{name}", self.actor.name),
                        span,
                    ));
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
                dependencies.insert(
                    format!("{store}.{field}"),
                    Dependency {
                        capture: true,
                        source: reference.clone(),
                        span,
                        via: BTreeSet::new(),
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
                        && (matches!(value.ty, Type::List(_) | Type::DocText)
                            || crate::values::text_type(self.program, &value.ty)))
                {
                    return Err(error(
                        "TYPE",
                        format!("operator expects {expected:?}, got {:?}", value.ty),
                        span,
                    ));
                }
                merge(&mut dependencies, &value.dependencies, false);
                derived_depth = value.derived_depth;
                evaluation_depth = value.evaluation_depth + 1;
                computed_fields.extend(value.computed_fields.iter().cloned());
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
                                Type::Text
                                    | Type::Number
                                    | Type::Bool
                                    | Type::Null
                                    | Type::Document
                                    | Type::DocumentValue
                                    | Type::DocText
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
                computed_fields.extend(
                    left.computed_fields
                        .iter()
                        .chain(&right.computed_fields)
                        .cloned(),
                );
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
                if context == Some(&Type::Anchor)
                    && crate::types::assignable(&yes.ty, &Type::Anchor)
                    && crate::types::assignable(&no.ty, &Type::Anchor)
                {
                    yes.ty = Type::Anchor;
                    no.ty = Type::Anchor;
                } else if crate::types::assignable(&yes.ty, &no.ty) {
                    yes.ty = no.ty.clone();
                } else if crate::types::assignable(&no.ty, &yes.ty) {
                    no.ty = yes.ty.clone();
                } else if yes.ty == Type::Null {
                    yes.ty = Type::Option(Box::new(no.ty.clone()));
                    no.ty = yes.ty.clone();
                } else if no.ty == Type::Null {
                    no.ty = Type::Option(Box::new(yes.ty.clone()));
                    yes.ty = no.ty.clone();
                } else {
                    return Err(error(
                        "TYPE",
                        format!("if branches differ: {:?} and {:?}", yes.ty, no.ty),
                        span,
                    ));
                }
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
                computed_fields.extend(
                    condition
                        .computed_fields
                        .iter()
                        .chain(&yes.computed_fields)
                        .chain(&no.computed_fields)
                        .cloned(),
                );
                let ty = yes.ty.clone();
                (
                    ExprKind::If(Box::new(condition), Box::new(yes), Box::new(no)),
                    ty,
                )
            }
        };
        self.metadata_count += 1 + dependencies.len() + computed_fields.len();
        if evaluation_depth > crate::limits::resolution_depth() {
            return Err(error(
                "IR_SIZE",
                "combined expression/computation depth exceeds 64",
                span,
            ));
        }
        if self.metadata_count > crate::limits::metadata_work() {
            return Err(error(
                "IR_SIZE",
                "owner exceeds 2000000 expression/dependency entries",
                span,
            ));
        }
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
        self.metadata_count += 1
            + usize::from(scope.is_some())
            + key_metadata.map_or(0, |k| k.dependencies.len() + k.computed_fields.len());
        if self.metadata_count > crate::limits::metadata_work()
            || key_metadata.is_some_and(|k| k.evaluation_depth >= crate::limits::resolution_depth())
        {
            return Err(error(
                "IR_SIZE",
                "reference lookup exceeds expression/dependency budget",
                span,
            ));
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
                .max(usize::from(scope.is_some())),
        };
        let owner = scope.map(|scope| {
            Box::new(Expr {
                origins: vec![],
                kind: ExprKind::Source(SourceRef::Local {
                    name: format!("$scope{}", scope.0),
                }),
                ty: ast::Type::Text,
                span,
                dependencies: BTreeMap::new(),
                computed_fields: BTreeSet::new(),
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
        let mut dependencies = BTreeMap::new();
        let mut computed_fields = BTreeSet::new();
        let mut derived_depth;
        let mut evaluation_depth;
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
                let local = |source: &Expr, name: String, ty: Type| Expr {
                    origins: source.origins.clone(),
                    kind: ExprKind::Source(SourceRef::Local { name }),
                    ty,
                    span: source.span,
                    dependencies: source.dependencies.clone(),
                    computed_fields: source.computed_fields.clone(),
                    derived_depth: source.derived_depth,
                    evaluation_depth: source.evaluation_depth,
                };
                self.locals.insert(
                    first.clone(),
                    local(&items, first_symbol.clone(), *item.clone()),
                );
                self.locals.insert(
                    second.clone(),
                    local(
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
                    computed_fields.extend(part.computed_fields.iter().cloned());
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
                fn local(source: &Expr, name: String, ty: Type) -> Expr {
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
                let acc = local(&initial, acc_symbol.clone(), initial.ty.clone());
                let element = local(&items, item_symbol.clone(), *item.clone());
                self.locals.insert(accumulator.clone(), acc);
                self.locals.insert(binding.clone(), element);
                let body = self.expression_context(body, depth + 1, Some(&initial.ty));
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
                    computed_fields.extend(part.computed_fields.iter().cloned());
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
                items,
                binding,
                body,
            } => {
                let items = self.expression_at(items, depth + 1)?;
                let Type::List(item) = &items.ty else {
                    return Err(error("TYPE", "collection operation requires a list", span));
                };
                if self.locals.contains_key(binding) {
                    return Err(error(
                        "DUPLICATE",
                        "collection binding shadows a lexical value",
                        span,
                    ));
                }
                self.binding_count += 1;
                let symbol = format!("$lambda{}", self.binding_count);
                let mut local = items.clone();
                local.ty = *item.clone();
                local.kind = ExprKind::Source(SourceRef::Local {
                    name: symbol.clone(),
                });
                self.locals.insert(binding.clone(), local);
                let body = self.expression_at(body, depth + 1);
                self.locals.remove(binding);
                let body = body?;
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
                    "find" => Type::Option(item.clone()),
                    "any" | "all" => Type::Bool,
                    _ => return Err(error("TYPE", "unknown collection operation", span)),
                };
                merge(&mut dependencies, &items.dependencies, false);
                merge(&mut dependencies, &body.dependencies, name != "map");
                computed_fields.extend(
                    items
                        .computed_fields
                        .iter()
                        .chain(&body.computed_fields)
                        .cloned(),
                );
                derived_depth = items.derived_depth.max(body.derived_depth);
                evaluation_depth = items.evaluation_depth.max(body.evaluation_depth) + 1;
                (
                    ExprKind::Transform {
                        name: name.clone(),
                        items: Box::new(items),
                        binding: symbol,
                        body: Box::new(body),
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
                let value = match (payload, value) {
                    (Some(ty), Some(value)) => {
                        let e = self.expression_at(value, depth + 1)?;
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
                merge(&mut dependencies, &value.dependencies, false);
                computed_fields.extend(value.computed_fields.iter().cloned());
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
                computed_fields.extend(value.computed_fields.iter().cloned());
                derived_depth = value.derived_depth;
                evaluation_depth = value.evaluation_depth + 1;
                for (arm, payload) in arms.iter().zip(&plan.payloads) {
                    let saved = self.locals.clone();
                    let binding = match (payload, &arm.binding) {
                        (Some(t), Some(n)) => {
                            if saved.contains_key(n) {
                                return Err(error(
                                    "DUPLICATE",
                                    "match binding shadows lexical value",
                                    arm.span,
                                ));
                            }
                            self.binding_count += 1;
                            let symbol = format!("$match{}", self.binding_count);
                            let mut local = value.clone();
                            local.ty = t.clone();
                            local.kind = ExprKind::Source(SourceRef::Local {
                                name: symbol.clone(),
                            });
                            self.locals.insert(n.clone(), local);
                            Some(symbol)
                        }
                        (None, None) => None,
                        _ => {
                            return Err(error(
                                "MATCH",
                                "match payload binding must match variant",
                                arm.span,
                            ));
                        }
                    };
                    let body = self.expression_context(&arm.body, depth + 1, context);
                    self.locals = saved;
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
                    computed_fields.extend(body.computed_fields.iter().cloned());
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
        self.metadata_count += 1 + dependencies.len() + computed_fields.len();
        if evaluation_depth > crate::limits::resolution_depth() {
            return Err(error(
                "IR_SIZE",
                "combined expression/computation depth exceeds 64",
                span,
            ));
        }
        if self.metadata_count > crate::limits::metadata_work() {
            return Err(error(
                "IR_SIZE",
                "owner exceeds 2000000 expression/dependency entries",
                span,
            ));
        }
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
            metadata: crate::limits::metadata_total_work() - resolver.metadata_count,
            composition: 0,
            origins: 0,
            collection_feature: false,
        };
        work.retain(&resolver).unwrap();
        assert_eq!(work.metadata, crate::limits::metadata_total_work());
        assert_eq!(work.retain(&resolver).unwrap_err().code, "IR_SIZE");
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
            dependencies: BTreeMap::new(),
            derived_depth: 0,
            evaluation_depth: 1,
            computed_fields: BTreeSet::new(),
            origins: vec![
                super::super::source::Origin {
                    kind: super::super::source::OriginKind::Substitution,
                    span
                };
                128
            ],
        };
        let mut syntax = crate::limits::metadata_work() - 1;
        let mut origins = 0;
        charge_clone(&value, &mut syntax, &mut origins, span).unwrap();
        assert_eq!(syntax, crate::limits::metadata_work());
        assert_eq!(origins, 128);
        assert_eq!(
            charge_clone(&value, &mut syntax, &mut origins, span)
                .unwrap_err()
                .code,
            "IR_SIZE"
        );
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
