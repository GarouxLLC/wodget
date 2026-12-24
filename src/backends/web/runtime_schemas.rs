//! Prune unreachable imported module schemas from emitted runtime config.
//! Compile-time admission and `Checked` retain every declared schema; the
//! browser `program` table drops `M$...` module records, unions, and scalars
//! that no actor, shared store, or operation port can reach at run time.
use crate::{
    ast::Type,
    check::Checked,
    ir::{Expr, ExprKind, MatchArm, Node, Statement},
    values::Scalar,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct RuntimeSchemas {
    pub records: BTreeMap<String, BTreeMap<String, Type>>,
    pub unions: BTreeMap<String, BTreeMap<String, Type>>,
    pub scalars: BTreeMap<String, Scalar>,
}

struct Reachable<'a> {
    checked: &'a Checked<'a>,
    records: BTreeSet<String>,
    unions: BTreeSet<String>,
    scalars: BTreeSet<String>,
    visited_fns: BTreeSet<String>,
}

impl<'a> Reachable<'a> {
    fn visit_name(&mut self, name: &str) {
        if let Some(fields) = self.checked.schemas.get(name)
            && self.records.insert(name.to_owned())
        {
            for ty in fields.values() {
                self.visit_type(ty);
            }
        }
        if let Some(variants) = self.checked.unions.get(name)
            && self.unions.insert(name.to_owned())
        {
            for ty in variants.values() {
                self.visit_type(ty);
            }
        }
        if self.checked.program.scalars.contains_key(name)
            || crate::language::builtins::fallback_scalar(&self.checked.program, name).is_some()
        {
            self.scalars.insert(name.to_owned());
        }
    }

    fn visit_type(&mut self, ty: &Type) {
        match ty {
            Type::Record(name) => self.visit_name(name),
            Type::List(inner)
            | Type::Option(inner)
            | Type::Patch(inner)
            | Type::Outcome(inner)
            | Type::Form(inner)
            | Type::Submission(inner)
            | Type::Issue(inner)
            | Type::Flags(inner)
            | Type::Snapshot(inner)
            | Type::QueryEntry(inner) => self.visit_type(inner),
            Type::Application(_)
            | Type::Abstract(_, _)
            | Type::Asset(_)
            | Type::ElementRef(_)
            | Type::Anchor
            | Type::Text
            | Type::Document
            | Type::DocumentValue
            | Type::DocText
            | Type::Number
            | Type::Bool
            | Type::Null
            | Type::Never => (),
        }
    }

    fn visit_expr(&mut self, e: &Expr) {
        self.visit_type(&e.ty);
        match &e.kind {
            ExprKind::Let { bindings, body } => {
                for (_, value) in bindings {
                    self.visit_expr(value);
                }
                self.visit_expr(body);
            }
            ExprKind::PairTransform {
                items, other, body, ..
            } => {
                self.visit_expr(items);
                if let Some(other) = other {
                    self.visit_expr(other);
                }
                self.visit_expr(body);
            }
            ExprKind::Fold {
                items,
                initial,
                body,
                ..
            } => {
                self.visit_expr(items);
                self.visit_expr(initial);
                self.visit_expr(body);
            }
            ExprKind::Reference { owner, key, .. } => {
                if let Some(owner) = owner {
                    self.visit_expr(owner);
                }
                if let Some(key) = key {
                    self.visit_expr(key);
                }
            }
            ExprKind::Transform { items, body, .. } => {
                self.visit_expr(items);
                self.visit_expr(body);
            }
            ExprKind::Match { value, arms } => {
                self.visit_expr(value);
                for MatchArm { body, .. } in arms {
                    self.visit_expr(body);
                }
            }
            ExprKind::Binary(_, a, b) => {
                self.visit_expr(a);
                self.visit_expr(b);
            }
            ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => {
                self.visit_expr(a);
            }
            ExprKind::If(a, b, c) => {
                self.visit_expr(a);
                self.visit_expr(b);
                self.visit_expr(c);
            }
            ExprKind::Record(fields) => {
                for (_, value) in fields {
                    self.visit_expr(value);
                }
            }
            ExprKind::List(values) => {
                for value in values {
                    self.visit_expr(value);
                }
            }
            ExprKind::Call(name, args) => {
                if let Some(target) = name
                    .strip_prefix("$join:")
                    .or_else(|| name.strip_prefix("$parse:"))
                    .or_else(|| name.strip_prefix("$from_number:"))
                    .or_else(|| name.strip_prefix("$conv_int:"))
                    .or_else(|| name.strip_prefix("$int_to_dec:"))
                    .or_else(|| name.strip_prefix("$widen_dec:"))
                    .or_else(|| name.strip_prefix("$dec_from_number:"))
                    .or_else(|| name.strip_prefix("$dec_rescale:"))
                    .or_else(|| name.strip_prefix("$int_from_dec:"))
                    .or_else(|| name.strip_prefix("$parse_int:"))
                    .or_else(|| name.strip_prefix("$parse_dec:"))
                    .or_else(|| name.strip_prefix("$parse_dec_rounded:"))
                    .or_else(|| name.strip_prefix("$from_epoch_ms:"))
                    .or_else(|| name.strip_prefix("$date_utc:"))
                    .or_else(|| name.strip_prefix("$date_zone:"))
                    .or_else(|| name.strip_prefix("$instant_utc:"))
                    .or_else(|| name.strip_prefix("$instant_zone:"))
                    .or_else(|| name.strip_prefix("$date_from_parts:"))
                    .or_else(|| name.strip_prefix("$parse_radix:"))
                    .or_else(|| name.strip_prefix("$encode_json:"))
                {
                    self.visit_name(target);
                }
                for arg in args {
                    self.visit_expr(arg);
                }
            }
            ExprKind::UserCall { name, arguments } => {
                for arg in arguments {
                    self.visit_expr(arg);
                }
                if self.visited_fns.insert(name.clone())
                    && let Some(f) = self.checked.ir.functions.iter().find(|f| f.name == *name)
                {
                    for param in &f.parameters {
                        self.visit_type(&param.ty);
                    }
                    self.visit_type(&f.result);
                    self.visit_expr(&f.body);
                }
            }
            ExprKind::Literal(_) | ExprKind::Source(_) | ExprKind::Derived { .. } => (),
        }
    }

    fn visit_statements(&mut self, body: &[Statement]) {
        for stmt in body {
            match stmt {
                Statement::Emit {
                    argument,
                    arguments,
                    ..
                } => {
                    self.visit_expr(argument);
                    for arg in arguments {
                        self.visit_expr(arg);
                    }
                }
                Statement::For { items, body, .. } => {
                    self.visit_expr(items);
                    self.visit_statements(body);
                }
                Statement::ResourceCommand { key: Some(key), .. } => self.visit_expr(key),
                Statement::ResourceCommand { key: None, .. }
                | Statement::Refresh(_, _)
                | Statement::Cancel(_, _)
                | Statement::CancelAction(_, _) => (),
                Statement::Invalidate { predicate, .. } => self.visit_expr(predicate),
                Statement::InvokeUpdate { current, value, .. }
                | Statement::Update { current, value, .. } => {
                    self.visit_expr(current);
                    self.visit_expr(value);
                }
                Statement::Set { value, .. } => self.visit_expr(value),
                Statement::Invoke { argument, .. } | Statement::Await { argument, .. } => {
                    self.visit_expr(argument);
                }
                Statement::Match { value, arms, .. } => {
                    self.visit_expr(value);
                    for MatchArm { body, .. } in arms {
                        self.visit_statements(body);
                    }
                }
                Statement::If {
                    condition, yes, no, ..
                } => {
                    self.visit_expr(condition);
                    self.visit_statements(yes);
                    self.visit_statements(no);
                }
            }
        }
    }

    fn visit_event(&mut self, event: &crate::ir::Event) {
        self.visit_type(&event.payload);
        if let Some(activation) = &event.activation {
            self.visit_type(&activation.output);
            self.visit_expr(&activation.argument);
        }
        if let Some(policy) = &event.policy {
            for expr in policy.iter() {
                self.visit_expr(expr);
            }
        }
        for arg in &event.arguments {
            self.visit_expr(arg);
        }
    }

    fn visit_nodes(&mut self, nodes: &[Node]) {
        for node in nodes {
            match node {
                Node::Fragment { children, .. } => self.visit_nodes(children),
                Node::Host {
                    argument,
                    event,
                    reference,
                    ..
                } => {
                    self.visit_expr(argument);
                    self.visit_event(event);
                    if let Some(reference) = reference {
                        self.visit_expr(reference);
                    }
                }
                Node::Slot {
                    arguments,
                    fallback,
                    ..
                } => {
                    for expr in arguments.values() {
                        self.visit_expr(expr);
                    }
                    self.visit_nodes(fallback);
                }
                Node::Scope {
                    props,
                    reference_aliases,
                    children,
                    ..
                } => {
                    for expr in props.values() {
                        self.visit_expr(expr);
                    }
                    for alias in reference_aliases {
                        self.visit_expr(&alias.consumer);
                        self.visit_expr(&alias.exported);
                    }
                    self.visit_nodes(children);
                }
                Node::If {
                    condition, yes, no, ..
                } => {
                    self.visit_expr(condition);
                    self.visit_nodes(yes);
                    self.visit_nodes(no);
                }
                Node::Each {
                    items,
                    key,
                    children,
                    ..
                } => {
                    self.visit_expr(items);
                    self.visit_expr(key);
                    self.visit_nodes(children);
                }
                Node::Text { value } => self.visit_expr(value),
                Node::Element {
                    binding,
                    events,
                    dynamic,
                    children,
                    ..
                } => {
                    if let Some(binding) = binding {
                        self.visit_expr(&binding.value);
                    }
                    for event in events.values() {
                        self.visit_event(event);
                    }
                    for expr in dynamic.values() {
                        self.visit_expr(expr);
                    }
                    self.visit_nodes(children);
                }
            }
        }
    }
}

pub(super) fn select(checked: &Checked<'_>) -> RuntimeSchemas {
    let p = &checked.program;
    let mut visitor = Reachable {
        checked,
        records: BTreeSet::new(),
        unions: BTreeSet::new(),
        scalars: BTreeSet::new(),
        visited_fns: BTreeSet::new(),
    };
    // Built-in and entry-app schemas stay unconditionally available; imported
    // module schemas (`M$...`) are included only when transitively reachable.
    for name in checked.schemas.keys() {
        if !name.starts_with("M$") {
            visitor.visit_name(name);
        }
    }
    for name in checked.unions.keys() {
        if !name.starts_with("M$") {
            visitor.visit_name(name);
        }
    }
    for name in p.scalars.keys() {
        if !name.starts_with("M$") {
            visitor.visit_name(name);
        }
    }
    for store in &p.data {
        for field in &store.fields {
            visitor.visit_type(&field.ty);
        }
    }
    for op in &p.operations {
        visitor.visit_type(&op.input);
        visitor.visit_type(&op.output);
    }
    for op in checked.authority.operations.values() {
        visitor.visit_type(&op.input);
        visitor.visit_type(&op.output);
    }
    for actor in &checked.ir.actors {
        for r in &actor.references {
            if let Some(key) = &r.key {
                visitor.visit_type(key);
            }
        }
        for refs in actor.scope_references.values() {
            for r in refs.values() {
                if let Some(key) = &r.key {
                    visitor.visit_type(key);
                }
            }
        }
        for state in &actor.state {
            visitor.visit_type(&state.field.ty);
        }
        for fields in actor.scope_fields.values() {
            for state in fields {
                visitor.visit_type(&state.field.ty);
            }
        }
        for interaction in &actor.interactions {
            visitor.visit_type(&interaction.source);
            visitor.visit_type(&interaction.target);
            visitor.visit_expr(&interaction.accept);
            for arg in &interaction.arguments {
                visitor.visit_expr(arg);
            }
        }
        for derived in &actor.derived {
            visitor.visit_expr(&derived.value);
        }
        for resource in &actor.resources {
            visitor.visit_type(&resource.ty);
            visitor.visit_expr(&resource.argument);
            if let Some(when) = &resource.when {
                visitor.visit_expr(when);
            }
            if let Some(watch) = &resource.watch {
                visitor.visit_expr(watch);
            }
        }
        for action in &actor.actions {
            for param in &action.parameters {
                visitor.visit_type(&param.ty);
            }
            visitor.visit_statements(&action.body);
        }
        for view in actor.all_views() {
            visitor.visit_nodes(view);
        }
    }
    let records = checked
        .schemas
        .iter()
        .filter(|(name, _)| visitor.records.contains(*name))
        .map(|(name, fields)| (name.clone(), fields.clone()))
        .collect();
    let unions = checked
        .unions
        .iter()
        .filter(|(name, _)| visitor.unions.contains(*name))
        .map(|(name, variants)| (name.clone(), variants.clone()))
        .collect();
    let mut scalars = crate::language::builtins::scalars().clone();
    if checked.formatting.is_some() {
        scalars.extend(crate::language::formatting::scalars().clone());
    }
    if visitor.scalars.contains("Rounding")
        && let Some(rounding) = crate::language::builtins::fallback_scalar(p, "Rounding")
    {
        scalars.insert("Rounding".into(), rounding.clone());
    }
    for (name, scalar) in &p.scalars {
        if visitor.scalars.contains(name) {
            scalars.insert(name.clone(), scalar.clone());
        }
    }
    RuntimeSchemas {
        records,
        unions,
        scalars,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::{ActorPolicy, POLICY_SCHEMA_VERSION, Policy};
    use std::collections::BTreeMap;

    #[test]
    fn retains_imported_scalars_referenced_by_conversion_calls_and_legacy_rounding() {
        let mut sources = BTreeMap::new();
        sources.insert(
            "types.wodget".into(),
            r#"module {
                type Money = decimal { precision: 10; scale: 2; };
                type Payload = json;
                export { Money, Payload };
            }"#
            .into(),
        );
        sources.insert(
            "app.wodget".into(),
            r#"app "ImportedConv" {
                layout workspace;
                import { Money, Payload } from "./types.wodget";
                actor main {
                    state n: number = 1.25;
                    derive m: option<Money> = Money::from_number(n, Rounding::literal("half_even"));
                    derive j: option<Payload> = Payload::encode(n);
                    view { <p>{text(has_value(m))}</p><p>{text(has_value(j))}</p> }
                }
            }"#
            .into(),
        );
        let linked = crate::language::modules::link("app.wodget", &sources).unwrap();
        let policy = Policy {
            formatting: None,
            scalars: BTreeMap::new(),
            unions: BTreeMap::new(),
            schema_version: POLICY_SCHEMA_VERSION,
            data: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            actors: BTreeMap::from([(
                "main".into(),
                ActorPolicy {
                    reads: vec![],
                    uses: vec![],
                },
            )]),
            operations: BTreeMap::new(),
            records: BTreeMap::new(),
            providers: BTreeMap::new(),
        };
        let checked = linked.check(&policy).unwrap();
        let selected = select(&checked);
        assert!(selected.scalars.contains_key("M$types.wodget::Money"));
        assert!(selected.scalars.contains_key("M$types.wodget::Payload"));
        assert!(selected.scalars.contains_key("Rounding"));

        // Unchanged legacy app does not include Rounding in RuntimeSchemas.
        let unchanged = crate::parser::parse(
            r#"app "Plain" { layout workspace; actor main { state n: number = 1; view { <p>{text(n)}</p> } } }"#,
        )
        .unwrap();
        let plain_checked = crate::check::check(&unchanged, &policy).unwrap();
        let plain_selected = select(&plain_checked);
        assert!(!plain_selected.scalars.contains_key("Rounding"));
    }
}
