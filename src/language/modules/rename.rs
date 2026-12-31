//! Resolve global references while preserving local values, fields, variants,
//! event names, slots and instance-state bindings. Never rewrite source text.
use super::{Bindings, Kind, error};
use crate::{Diagnostic, ast::*};

#[derive(Clone, Copy)]
pub(super) struct SourceContext {
    pub file: usize,
}
impl SourceContext {
    fn locate(self, span: &mut Span) {
        if span.range.is_some() {
            span.file = Some(self.file);
        }
    }
}
fn name(n: &mut String, kind: Kind, env: &Bindings) -> Result<(), Diagnostic> {
    if let Some(s) = env.get(n) {
        if s.kind != kind {
            return Err(error(
                "MODULE_KIND",
                format!("{n} has the wrong declaration kind"),
            ));
        }
        *n = s.identity.clone();
        Ok(())
    } else if (kind == Kind::Function && crate::language::calls::lookup(n).is_some())
        || (kind == Kind::Type
            && (crate::language::builtins::reserved(n)
                || crate::language::formatting::type_name(n)
                || crate::language::events::native_schemas().contains_key(n)
                || n == "DateParts"))
    {
        Ok(())
    } else {
        Err(error(
            "MODULE_NAME",
            format!("{n} is not declared or imported in this file"),
        ))
    }
}
fn ty(t: &mut Type, env: &Bindings) -> Result<(), Diagnostic> {
    match t {
        Type::Application(application) => {
            name(&mut application.name, Kind::Type, env)?;
            for arg in &mut application.arguments {
                ty(arg, env)?;
            }
            Ok(())
        }
        Type::Record(n) => name(n, Kind::Type, env),
        Type::List(t)
        | Type::Option(t)
        | Type::Patch(t)
        | Type::Outcome(t)
        | Type::Form(t)
        | Type::Submission(t)
        | Type::Issue(t)
        | Type::Flags(t) => ty(t, env),
        Type::Snapshot(t) | Type::QueryEntry(t) => ty(t, env),
        _ => Ok(()),
    }
}
fn parameters(ps: &mut [Parameter], env: &Bindings) -> Result<(), Diagnostic> {
    for p in ps {
        ty(&mut p.ty, env).map_err(|error| error.with_fallback_span(p.span))?;
    }
    Ok(())
}
fn type_scope(parameters: &[TypeParameter], env: &Bindings) -> Result<Bindings, Diagnostic> {
    let mut inner = env.clone();
    for parameter in parameters {
        if inner.contains_key(&parameter.name) || super::reserved_name(&parameter.name) {
            return Err(error(
                "GENERIC",
                "type parameter shadows a declaration or reserved name",
            )
            .at_span(parameter.span));
        }
        inner.insert(
            parameter.name.clone(),
            super::Symbol {
                identity: parameter.name.clone(),
                kind: Kind::Type,
                origins: Vec::new(),
                origin_paths: Vec::new(),
            },
        );
    }
    Ok(inner)
}
fn references(rs: &mut [Reference], env: &Bindings) -> Result<(), Diagnostic> {
    for r in rs {
        if let Some(key) = &mut r.key {
            ty(key, env).map_err(|e| e.with_fallback_span(r.span))?;
        }
    }
    Ok(())
}
fn expression(e: &mut Expr, env: &Bindings) -> Result<(), Diagnostic> {
    for argument in &mut e.type_arguments {
        ty(argument, env)?;
    }
    let span = e.span;
    let global = match &e.kind {
        ExprKind::Call(name, _) | ExprKind::Record(name, _) | ExprKind::Patch(name, _) => {
            Some(name)
        }
        ExprKind::Variant { union, .. } | ExprKind::AssociatedCall { target: union, .. } => {
            Some(union)
        }
        _ => None,
    };
    if let Some(symbol) = global.and_then(|name| env.get(name)) {
        e.origins.extend(symbol.origins.iter().cloned());
    }
    expression_kind(&mut e.kind, env).map_err(|error| error.with_fallback_span(span))
}
fn expression_kind(kind: &mut ExprKind, env: &Bindings) -> Result<(), Diagnostic> {
    use ExprKind::*;
    match kind {
        Variant { union, value, .. } => {
            name(union, Kind::Type, env)?;
            if let Some(v) = value {
                expression(v, env)?;
            }
        }
        AssociatedCall {
            target, arguments, ..
        } => {
            name(target, Kind::Type, env)?;
            for arg in arguments {
                expression(arg, env)?;
            }
        }
        Record(n, fields) | Patch(n, fields) => {
            if n != "$with" {
                name(n, Kind::Type, env)?;
            }
            for (_, v) in fields {
                expression(v, env)?;
            }
        }
        Call(n, args) => {
            name(
                n,
                if env.get(n).is_some_and(|s| s.kind == Kind::Type)
                    || (!env.contains_key(n) && crate::language::formatting::type_name(n))
                {
                    Kind::Type
                } else {
                    Kind::Function
                },
                env,
            )?;
            for v in args {
                expression(v, env)?;
            }
        }
        Fold {
            items,
            initial,
            body,
            ..
        } => {
            expression(items, env)?;
            expression(initial, env)?;
            expression(body, env)?;
        }
        PairTransform {
            name,
            items,
            other,
            body,
            ..
        } => {
            if env.contains_key(name.as_str()) {
                return Err(error(
                    "TYPE",
                    format!(
                        "{name} resolves to a declaration in this module and cannot take an inline callback"
                    ),
                ));
            }
            expression(items, env)?;
            if let Some(other) = other {
                expression(other, env)?;
            }
            expression(body, env)?;
        }
        Transform {
            name, items, body, ..
        } => {
            if env.contains_key(name) {
                return Err(error(
                    "TYPE",
                    format!("{name} resolves to a declaration and cannot take an inline callback"),
                ));
            }
            expression(items, env)?;
            expression(body, env)?;
        }
        Match { value, arms } => {
            expression(value, env)?;
            for a in arms {
                expression(&mut a.body, env)?;
            }
        }
        Binary(_, a, b) | Index(a, b) => {
            expression(a, env)?;
            expression(b, env)?;
        }
        Unary(_, a) | Length(a) | Field(a, _) => expression(a, env)?,
        If(a, b, c) => {
            expression(a, env)?;
            expression(b, env)?;
            expression(c, env)?;
        }
        List(items) => {
            for e in items {
                expression(e, env)?;
            }
        }
        Literal(_) | Name(_) | Data(_, _) => (),
    }
    Ok(())
}
fn statements(ss: &mut [Statement], env: &Bindings) -> Result<(), Diagnostic> {
    for s in ss {
        match s {
            Statement::For { items, body, .. } => {
                expression(items, env)?;
                statements(body, env)?;
            }
            Statement::ResourceCommand { key, .. } => {
                if let Some(e) = key {
                    expression(e, env)?;
                }
            }
            Statement::Invalidate {
                query,
                predicate,
                span,
                ..
            } => {
                name(query, Kind::Query, env).map_err(|e| e.with_fallback_span(*span))?;
                expression(predicate, env)?;
            }
            Statement::Set { value, .. }
            | Statement::Update { value, .. }
            | Statement::InvokeUpdate { value, .. } => expression(value, env)?,
            Statement::Emit { argument, .. }
            | Statement::Invoke { argument, .. }
            | Statement::Await { argument, .. } => expression(argument, env)?,
            Statement::If {
                condition, yes, no, ..
            } => {
                expression(condition, env)?;
                statements(yes, env)?;
                statements(no, env)?;
            }
            Statement::Match { value, arms, .. } => {
                expression(value, env)?;
                for arm in arms {
                    statements(&mut arm.body, env)?;
                }
            }
            Statement::Cancel(_, _) | Statement::CancelAction(_, _) | Statement::Refresh(_, _) => {}
            Statement::Deliver { .. } => {
                return Err(error(
                    "MODULE",
                    "output bindings are created only after module linking",
                ));
            }
        }
    }
    Ok(())
}
fn actions(actions: &mut [Action], env: &Bindings) -> Result<(), Diagnostic> {
    for a in actions {
        parameters(&mut a.parameters, env)?;
        statements(&mut a.body, env)?;
    }
    Ok(())
}
fn nodes(ns: &mut [Node], env: &Bindings, library: bool) -> Result<(), Diagnostic> {
    for n in ns {
        match n {
            Node::Outlet {
                bindings, children, ..
            } => {
                for (p, e) in bindings {
                    ty(&mut p.ty, env).map_err(|e| e.with_fallback_span(p.span))?;
                    expression(e, env)?;
                }
                nodes(children, env, library)?;
            }
            Node::Text { value } => expression(value, env)?,
            Node::If {
                condition, yes, no, ..
            } => {
                expression(condition, env)?;
                nodes(yes, env, library)?;
                nodes(no, env, library)?;
            }
            Node::Each {
                items,
                key,
                children,
                ..
            } => {
                expression(items, env)?;
                expression(key, env)?;
                nodes(children, env, library)?;
            }
            Node::Element {
                span,
                origins,
                tag,
                attributes,
                children,
                ..
            } => {
                if tag.starts_with(|c: char| c.is_ascii_uppercase()) {
                    if let Some(symbol) = env.get(tag) {
                        origins.extend(symbol.origins.iter().cloned());
                    }
                    name(tag, Kind::Component, env)
                        .map_err(|error| error.with_fallback_span(*span))?;
                }
                if library && tag == "host" {
                    return Err(error(
                        "MODULE_AUTHORITY",
                        "host capability bindings belong in the app; pass app-owned host content through a slot",
                    ));
                }
                for a in attributes {
                    match a {
                        Attribute::Types { arguments, .. } => {
                            for argument in arguments {
                                ty(argument, env)?;
                            }
                        }
                        Attribute::Dynamic { name, value, .. } if name.starts_with("activate:") => {
                            // Capabilities are app-owned, not library declarations.
                            // Rename argument types/helpers without treating the operation as a pure function.
                            if let ExprKind::Call(_, arguments) = &mut value.kind {
                                for argument in arguments {
                                    expression(argument, env)?;
                                }
                            } else {
                                return Err(error("UIX_ACTIVATION", "expected an operation call"));
                            }
                        }
                        Attribute::Dynamic { value, .. } => expression(value, env)?,
                        Attribute::Event { arguments, .. } => {
                            for e in arguments {
                                expression(e, env)?;
                            }
                        }
                        _ => (),
                    }
                }
                nodes(children, env, library)?;
            }
        }
    }
    Ok(())
}
pub(super) fn program(
    p: &mut Program,
    env: &Bindings,
    source: SourceContext,
    library: bool,
) -> Result<(), Diagnostic> {
    super::super::source_visit::program(p, &mut |span: &mut crate::ast::Span| source.locate(span));
    super::asset_names::program(p, env);
    for style in &mut p.styles {
        for (index, (property, value)) in style.properties.iter_mut().enumerate() {
            if property == "font-family" || property.starts_with("--") {
                *value = super::font_names::rewrite(value, env);
            } else if property == "font" {
                *value = super::font_names::shorthand(value, env).map_err(|error| {
                    error.at_span(
                        style
                            .property_spans
                            .get(index)
                            .copied()
                            .unwrap_or(style.span),
                    )
                })?;
            }
        }
    }
    for asset in &mut p.assets {
        name(&mut asset.name, Kind::Asset, env).map_err(|e| e.with_fallback_span(asset.span))?;
    }
    for font in &mut p.fonts {
        name(&mut font.name, Kind::Font, env).map_err(|e| e.with_fallback_span(font.span))?;
        name(&mut font.regular, Kind::Asset, env).map_err(|e| e.with_fallback_span(font.span))?;
    }
    let mut scalars = std::collections::BTreeMap::new();
    let mut scalar_spans = std::collections::BTreeMap::new();
    for (mut n, s) in std::mem::take(&mut p.scalars) {
        let span = p.scalar_spans.remove(&n).unwrap_or_default();
        name(&mut n, Kind::Type, env).map_err(|e| e.with_fallback_span(span))?;
        scalar_spans.insert(n.clone(), span);
        scalars.insert(n, s);
    }
    p.scalars = scalars;
    p.scalar_spans = scalar_spans;
    for r in &mut p.records {
        name(&mut r.name, Kind::Type, env).map_err(|e| e.with_fallback_span(r.span))?;
        let inner = type_scope(&r.type_parameters, env)?;
        let env = &inner;
        parameters(&mut r.fields, env)?;
    }
    for u in &mut p.unions {
        name(&mut u.name, Kind::Type, env).map_err(|e| e.with_fallback_span(u.span))?;
        let inner = type_scope(&u.type_parameters, env)?;
        let env = &inner;
        for (index, (_, t)) in u.variants.iter_mut().enumerate() {
            if let Some(t) = t {
                ty(t, env).map_err(|error| {
                    error.with_fallback_span(u.variant_spans.get(index).copied().unwrap_or(u.span))
                })?;
            }
        }
    }
    for q in &mut p.queries {
        name(&mut q.name, Kind::Query, env).map_err(|e| e.with_fallback_span(q.span))?;
        ty(&mut q.input, env).map_err(|e| e.with_fallback_span(q.span))?;
        ty(&mut q.output, env).map_err(|e| e.with_fallback_span(q.span))?;
    }
    for f in &mut p.functions {
        name(&mut f.name, Kind::Function, env).map_err(|e| e.with_fallback_span(f.span))?;
        let inner = type_scope(&f.type_parameters, env)?;
        let env = &inner;
        parameters(&mut f.parameters, env)?;
        ty(&mut f.result, env).map_err(|e| e.with_fallback_span(f.span))?;
        expression(&mut f.body, env)?;
    }
    for c in &mut p.components {
        name(&mut c.name, Kind::Component, env).map_err(|e| e.with_fallback_span(c.span))?;
        let inner = type_scope(&c.type_parameters, env)?;
        let env = &inner;
        references(&mut c.references, env)?;
        parameters(&mut c.props, env)?;
        for default in c.defaults.values_mut() {
            expression(default, env)?;
        }
        parameters(&mut c.events, env)?;
        for slot in &mut c.slots {
            parameters(&mut slot.parameters, env)?;
        }
        for s in &mut c.state {
            ty(&mut s.field.ty, env).map_err(|e| e.with_fallback_span(s.field.span))?;
        }
        actions(&mut c.actions, env)?;
        nodes(&mut c.view, env, library)?;
    }
    for d in &mut p.data {
        for f in &mut d.fields {
            ty(&mut f.ty, env).map_err(|e| e.with_fallback_span(f.span))?;
        }
    }
    for op in &mut p.operations {
        ty(&mut op.input, env).map_err(|e| e.with_fallback_span(op.span))?;
        ty(&mut op.output, env).map_err(|e| e.with_fallback_span(op.span))?;
    }
    for a in &mut p.actors {
        actor(a, env, library)?;
    }
    for b in &mut p.behaviors {
        name(&mut b.name, Kind::Behavior, env).map_err(|e| e.with_fallback_span(b.span))?;
        let inner = type_scope(&b.type_parameters, env)?;
        let env = &inner;
        parameters(&mut b.parameters, env)?;
        for op in &mut b.requires {
            ty(&mut op.input, env).map_err(|e| e.with_fallback_span(op.span))?;
            ty(&mut op.output, env).map_err(|e| e.with_fallback_span(op.span))?;
        }
        actor(&mut b.body, env, library)?;
    }
    Ok(())
}
fn actor(a: &mut Actor, env: &Bindings, library: bool) -> Result<(), Diagnostic> {
    references(&mut a.references, env)?;
    for u in &mut a.behavior_uses {
        for argument in &mut u.type_arguments {
            ty(argument, env)?;
        }
        if let Some(symbol) = env.get(&u.definition) {
            u.origins.extend(symbol.origins.iter().cloned());
        }
        name(&mut u.definition, Kind::Behavior, env).map_err(|e| e.with_fallback_span(u.span))?;
        for arg in &mut u.arguments {
            expression(arg, env)?;
        }
    }
    for s in &mut a.state {
        ty(&mut s.field.ty, env).map_err(|e| e.with_fallback_span(s.field.span))?;
    }
    for d in &mut a.derived {
        ty(&mut d.ty, env).map_err(|e| e.with_fallback_span(d.span))?;
        expression(&mut d.value, env)?;
    }
    for r in &mut a.resources {
        if let Some(q) = &mut r.query {
            name(q, Kind::Query, env).map_err(|e| e.with_fallback_span(r.span))?;
        }
        ty(&mut r.ty, env).map_err(|e| e.with_fallback_span(r.span))?;
        expression(&mut r.argument, env)?;
        for e in [&mut r.when, &mut r.watch].into_iter().flatten() {
            expression(e, env)?;
        }
    }
    for i in &mut a.interactions {
        ty(&mut i.source, env).map_err(|e| e.with_fallback_span(i.span))?;
        ty(&mut i.target, env).map_err(|e| e.with_fallback_span(i.span))?;
        if let Some((_, _, e)) = &mut i.accept {
            expression(e, env)?;
        }
    }
    actions(&mut a.actions, env)?;
    nodes(&mut a.view, env, library)?;
    for surface in &mut a.surfaces {
        nodes(&mut surface.view, env, library)?;
    }
    Ok(())
}
