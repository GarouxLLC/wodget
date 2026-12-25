//! Bounded static specialization. No authority, runtime singleton or dynamic loading.
use crate::{Diagnostic, ast::*};
use std::collections::{BTreeMap, BTreeSet};
type Names = BTreeMap<String, String>;

// Count a stable structural representation. Coordinates and origin chains must
// not change the behavior expansion allowance. User record keys remain data.
fn definition_size(behavior: &Behavior) -> Result<usize, Diagnostic> {
    struct Normalize;
    impl super::source_visit::Visitor for Normalize {
        fn span(&mut self, span: &mut Span) {
            *span = Span::default();
        }
        fn expression(&mut self, expr: &mut Expr) {
            expr.origins.clear();
        }
        fn node(&mut self, node: &mut Node) {
            node.origins_mut().clear();
        }
        fn action(&mut self, action: &mut Action) {
            action.origins.clear();
        }
    }
    let mut normalized = behavior.clone();
    normalized.span = Span::default();
    for parameter in &mut normalized.parameters {
        parameter.span = Span::default();
    }
    for operation in &mut normalized.requires {
        operation.span = Span::default();
    }
    for use_ in &mut normalized.body.behavior_uses {
        use_.origins.clear();
    }
    super::source_visit::actor_spans(&mut normalized.body, &mut Normalize);
    serde_json::to_vec(&normalized)
        .map(|bytes| bytes.len())
        .map_err(|_| error(behavior.span, "invalid behavior"))
}
fn error(span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("BEHAVIOR", message, span.line, span.column).at_span(span)
}
fn rename(n: &mut String, names: &Names, span: Span) -> Result<(), Diagnostic> {
    *n = names
        .get(n)
        .cloned()
        .ok_or_else(|| error(span, format!("undeclared behavior member/capture {n}")))?;
    Ok(())
}
fn expression(e: &mut Expr, names: &Names) -> Result<(), Diagnostic> {
    use ExprKind::*;
    match &mut e.kind {
        PairTransform {
            items,
            other,
            first,
            second,
            body,
            ..
        } => {
            expression(items, names)?;
            if let Some(other) = other {
                expression(other, names)?;
            }
            let mut inner = names.clone();
            inner.insert(first.clone(), first.clone());
            inner.insert(second.clone(), second.clone());
            expression(body, &inner)?;
        }
        Name(n) => rename(n, names, e.span)?,
        Data(..) => return Err(error(e.span, "behavior cannot capture shared data")),
        Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            expression(items, names)?;
            expression(initial, names)?;
            let mut inner = names.clone();
            inner.insert(accumulator.clone(), accumulator.clone());
            inner.insert(binding.clone(), binding.clone());
            expression(body, &inner)?;
        }
        Transform {
            items,
            binding,
            body,
            ..
        } => {
            expression(items, names)?;
            let mut inner = names.clone();
            inner.insert(binding.clone(), binding.clone());
            expression(body, &inner)?;
        }
        Match { value, arms } => {
            expression(value, names)?;
            for arm in arms {
                let mut inner = names.clone();
                if let Some(n) = &arm.binding {
                    inner.insert(n.clone(), n.clone());
                }
                expression(&mut arm.body, &inner)?;
            }
        }
        Variant { value, .. } => {
            if let Some(v) = value {
                expression(v, names)?;
            }
        }
        Binary(_, a, b) | Index(a, b) => {
            expression(a, names)?;
            expression(b, names)?;
        }
        Unary(_, a) | Length(a) | Field(a, _) => expression(a, names)?,
        If(a, b, c) => {
            expression(a, names)?;
            expression(b, names)?;
            expression(c, names)?;
        }
        Record(_, fields) | Patch(_, fields) => {
            for (_, v) in fields {
                expression(v, names)?;
            }
        }
        Call(_, args)
        | List(args)
        | AssociatedCall {
            arguments: args, ..
        } => {
            for arg in args {
                expression(arg, names)?;
            }
        }
        Literal(_) => (),
    }
    Ok(())
}
struct Members<'a> {
    effects: &'a Names,
    states: &'a Names,
    actions: &'a Names,
    resources: &'a Names,
    queries: &'a Names,
}
fn statements(
    body: &mut [Statement],
    names: &Names,
    members: &Members<'_>,
) -> Result<(), Diagnostic> {
    let Members {
        effects,
        states,
        actions,
        resources,
        queries,
    } = members;
    let mut locals = names.clone();
    for s in body {
        let span = s.span();
        match s {
            Statement::Emit { .. } | Statement::Deliver { .. } => {
                return Err(error(span, "emit belongs to component local actions"));
            }
            Statement::For {
                binding,
                items,
                body,
                ..
            } => {
                expression(items, &locals)?;
                let mut inner = locals.clone();
                inner.insert(binding.clone(), binding.clone());
                statements(body, &inner, members)?;
            }
            Statement::Set { path, value, .. } => {
                rename(&mut path[0], states, span)?;
                expression(value, &locals)?;
            }
            Statement::Update {
                path,
                binding,
                value,
                ..
            } => {
                rename(&mut path[0], states, span)?;
                let mut inner = locals.clone();
                inner.insert(binding.clone(), binding.clone());
                expression(value, &inner)?;
            }
            Statement::InvokeUpdate { .. } => {
                return Err(error(
                    span,
                    "behavior operations require typed operation holes",
                ));
            }
            Statement::Invoke {
                capability,
                argument,
                ..
            } => {
                rename(capability, effects, span)?;
                expression(argument, &locals)?;
            }
            Statement::Await {
                capability,
                argument,
                name,
                ..
            } => {
                rename(capability, effects, span)?;
                expression(argument, &locals)?;
                if let Some(n) = name {
                    locals.insert(n.clone(), n.clone());
                }
            }
            Statement::If {
                condition, yes, no, ..
            } => {
                expression(condition, &locals)?;
                statements(yes, &locals, members)?;
                statements(no, &locals, members)?;
            }
            Statement::Match { value, arms, .. } => {
                expression(value, &locals)?;
                for arm in arms {
                    let mut inner = locals.clone();
                    if let Some(n) = &arm.binding {
                        inner.insert(n.clone(), n.clone());
                    }
                    statements(&mut arm.body, &inner, members)?;
                }
            }
            Statement::CancelAction(n, _) => rename(n, actions, span)?,
            Statement::Refresh(n, _) | Statement::Cancel(n, _) => rename(n, resources, span)?,
            Statement::ResourceCommand { name, key, .. } => {
                rename(name, resources, span)?;
                if let Some(k) = key {
                    expression(k, &locals)?;
                }
            }
            Statement::Invalidate {
                query,
                input,
                result,
                predicate,
                ..
            } => {
                rename(query, queries, span)?;
                let mut inner = locals.clone();
                inner.insert(input.clone(), input.clone());
                inner.insert(result.clone(), result.clone());
                expression(predicate, &inner)?;
            }
        }
    }
    Ok(())
}
fn map(names: impl Iterator<Item = String>, prefix: &str, span: Span) -> Result<Names, Diagnostic> {
    let mut out = Names::new();
    for n in names {
        if out.insert(n.clone(), format!("{prefix}{n}")).is_some() {
            return Err(error(span, format!("duplicate behavior member {n}")));
        }
    }
    Ok(out)
}
fn aliases(
    pairs: &[(String, String)],
    available: &[String],
    names: &mut Names,
    span: Span,
) -> Result<(), Diagnostic> {
    let mut seen = BTreeSet::new();
    for (from, to) in pairs {
        if !available.contains(from) || !seen.insert(from) {
            return Err(error(
                span,
                format!("unknown or repeated exported member {from}"),
            ));
        }
        names.insert(from.clone(), to.clone());
    }
    Ok(())
}
pub(crate) fn lower(mut p: Program) -> Result<Program, Diagnostic> {
    if super::generics::present(&p) {
        return Ok(p);
    }
    let definitions = map(
        p.behaviors.iter().map(|b| b.name.clone()),
        "",
        Span::default(),
    )?;
    let mut count = 0;
    let mut budget = 0;
    let mut origin_work = 0;
    let mut definition_sizes = BTreeMap::new();
    for actor in &mut p.actors {
        let mut instances = BTreeSet::new();
        for u in std::mem::take(&mut actor.behavior_uses) {
            if !u.type_arguments.is_empty() {
                return Err(error(u.span, "unknown or unspecialized generic behavior"));
            }
            count += 1;
            if count > crate::limits::behavior_instances() || !instances.insert(u.name.clone()) {
                return Err(error(
                    u.span,
                    "duplicate behavior instance or more than 64 instances",
                ));
            }
            if !definitions.contains_key(&u.definition) {
                return Err(error(u.span, "unknown behavior definition"));
            }
            let b = p.behaviors.iter().find(|b| b.name == u.definition).unwrap();
            let guard = if u.view_owned {
                if actor.headless {
                    return Err(error(
                        u.span,
                        "headless actor cannot use view-owned behaviors",
                    ));
                }
                let views: Vec<&[Node]> = actor.all_views().collect();
                Some(view_guard(&views, &u.name, u.span)?)
            } else {
                None
            };
            let size = match definition_sizes.get(&b.name) {
                Some(size) => *size,
                None => {
                    let size = definition_size(b)?;
                    definition_sizes.insert(b.name.clone(), size);
                    size
                }
            };
            budget += size;
            if budget > crate::limits::behavior_bytes() {
                return Err(error(
                    u.span,
                    "behavior expansion exceeds 2 MiB of normalized definitions",
                ));
            }
            if b.parameters.len() != u.arguments.len() {
                return Err(error(u.span, "behavior argument count mismatch"));
            }
            if !b.body.behavior_uses.is_empty()
                || !b.body.reads.is_empty()
                || !b.body.uses.is_empty()
                || !b.body.view.is_empty()
                || !b.body.surfaces.is_empty()
                || b.body.headless
                || !b.body.interactions.is_empty()
            {
                return Err(error(
                    b.span,
                    "behavior cannot declare authority, nested behaviors or views",
                ));
            }
            let mut definition = b.clone();
            let mut chain = u.origins.clone();
            chain.push(super::source::Origin {
                kind: super::source::OriginKind::BehaviorUse,
                span: u.span,
            });
            let mut expansion = super::source::Expansion::new(chain, &mut origin_work);
            super::source_visit::actor_spans(&mut definition.body, &mut expansion);
            expansion.finish(u.span)?;
            let b = &definition;
            let prefix = format!("$behavior${}$", u.name);
            let mut names = map(
                b.parameters
                    .iter()
                    .map(|p| p.name.clone())
                    .chain(b.body.state.iter().map(|s| s.field.name.clone()))
                    .chain(b.body.derived.iter().map(|d| d.name.clone()))
                    .chain(b.body.resources.iter().map(|r| r.name.clone())),
                &prefix,
                b.span,
            )?;
            let states = map(
                b.body.state.iter().map(|s| s.field.name.clone()),
                &prefix,
                b.span,
            )?;
            let resources = map(
                b.body.resources.iter().map(|r| r.name.clone()),
                &prefix,
                b.span,
            )?;
            let mut queries = Names::new();
            for resource in &b.body.resources {
                if let Some(name) = &resource.query
                    && !queries.contains_key(name)
                {
                    let mut definition = p
                        .queries
                        .iter()
                        .find(|q| &q.name == name)
                        .cloned()
                        .ok_or_else(|| error(b.span, "unknown behavior query definition"))?;
                    definition.name =
                        format!("$behavior${}$instance${}$query${name}", actor.name, u.name);
                    queries.insert(name.clone(), definition.name.clone());
                    p.queries.push(definition);
                }
            }
            let mut actions = map(
                b.body.actions.iter().map(|a| a.name.clone()),
                &prefix,
                b.span,
            )?;
            for n in &b.actions {
                if !actions.contains_key(n) {
                    return Err(error(b.span, "expose requires a declared action"));
                }
            }
            for n in &b.outputs {
                if !b.body.derived.iter().any(|d| &d.name == n) {
                    return Err(error(b.span, "output requires a declared derived value"));
                }
            }
            // Output aliases are read-only derived fields. Internals always keep
            // their qualified identity, including when an alias is exported.
            let mut output_aliases = names.clone();
            aliases(&u.outputs, &b.outputs, &mut output_aliases, u.span)?;
            aliases(&u.actions, &b.actions, &mut actions, u.span)?;
            for (from, to) in &actions {
                if names.insert(from.clone(), to.clone()).is_some() {
                    return Err(error(b.span, "action shadows a behavior value"));
                }
            }
            let mut effects = Names::new();
            for (hole, actual) in &u.bindings {
                let req = b
                    .requires
                    .iter()
                    .find(|r| &r.name == hole)
                    .ok_or_else(|| error(u.span, "unknown operation hole"))?;
                let op = p
                    .operations
                    .iter()
                    .find(|o| &o.name == actual)
                    .ok_or_else(|| error(u.span, "binding requires an operation"))?;
                if req.kind != op.kind
                    || req.input != op.input
                    || req.output != op.output
                    || !actor.uses.contains(actual)
                    || effects.insert(hole.clone(), actual.clone()).is_some()
                {
                    return Err(error(
                        u.span,
                        "operation binding has wrong type/kind, is repeated, or lacks actor grant",
                    ));
                }
            }
            if effects.len() != b.requires.len() {
                return Err(error(
                    u.span,
                    "every operation requirement must be bound exactly once",
                ));
            }
            for (parameter, value) in b.parameters.iter().zip(u.arguments) {
                actor.derived.push(Derived {
                    span: Default::default(),
                    name: names[&parameter.name].clone(),
                    ty: parameter.ty.clone(),
                    value,
                });
            }
            for mut s in b.body.state.clone() {
                s.field.name = states[&s.field.name].clone();
                actor.state.push(s);
            }
            for mut d in b.body.derived.clone() {
                d.name = names[&d.name].clone();
                expression(&mut d.value, &names)?;
                actor.derived.push(d);
            }
            for (from, to) in &u.outputs {
                let d = b.body.derived.iter().find(|d| &d.name == from).unwrap();
                actor.derived.push(Derived {
                    span: Default::default(),
                    name: to.clone(),
                    ty: d.ty.clone(),
                    value: Expr {
                        type_arguments: vec![],
                        origins: vec![],
                        kind: ExprKind::Name(names[from].clone()),
                        span: u.span,
                    },
                });
            }
            for mut r in b.body.resources.clone() {
                if let Some(q) = &mut r.query {
                    rename(q, &queries, b.span)?;
                }
                r.name = resources[&r.name].clone();
                rename(&mut r.operation, &effects, b.span)?;
                expression(&mut r.argument, &names)?;
                for e in [&mut r.when, &mut r.watch].into_iter().flatten() {
                    expression(e, &names)?;
                }
                if let Some(g) = &guard {
                    r.when = Some(match r.when {
                        Some(w) => and(g.clone(), w),
                        None => g.clone(),
                    });
                }
                if let Some(n) = &mut r.ready {
                    rename(n, &actions, b.span)?;
                }
                actor.resources.push(r);
            }
            for mut a in b.body.actions.clone() {
                a.name = actions[&a.name].clone();
                let mut local = names.clone();
                for param in &a.parameters {
                    local.insert(param.name.clone(), param.name.clone());
                }
                statements(
                    &mut a.body,
                    &local,
                    &Members {
                        effects: &effects,
                        states: &states,
                        actions: &actions,
                        resources: &resources,
                        queries: &queries,
                    },
                )
                .map_err(|mut error| {
                    for origin in &a.origins {
                        error = error.related_span("expanded from here", origin.span);
                    }
                    error
                })?;
                if let Some(g) = &guard {
                    if a.lifetime == Lifetime::Actor {
                        return Err(error(
                            b.span,
                            "view-owned behavior actions cannot escape to actor lifetime",
                        ));
                    }
                    a.body = vec![Statement::If {
                        span: Default::default(),
                        condition: g.clone(),
                        yes: a.body,
                        no: vec![],
                    }];
                }
                actor.actions.push(a);
            }
            if let Some(g) = guard {
                // Reset on unmount is a state write controlled by visibility too.
                // It is an ordinary generated action, checked like any other.
                actor.actions.push(Action {
                    origins: vec![super::source::Origin {
                        kind: super::source::OriginKind::Generated,
                        span: u.span,
                    }],
                    span: Default::default(),
                    name: format!("{prefix}$reset"),
                    parameters: vec![],
                    concurrency: Concurrency::Drop,
                    lifetime: Lifetime::Scope,
                    body: vec![Statement::If {
                        span: Default::default(),
                        condition: g,
                        yes: b
                            .body
                            .state
                            .iter()
                            .map(|s| Statement::Set {
                                span: Default::default(),
                                path: vec![states[&s.field.name].clone()],
                                value: Expr {
                                    type_arguments: vec![],
                                    origins: vec![],
                                    kind: ExprKind::Name(states[&s.field.name].clone()),
                                    span: u.span,
                                },
                            })
                            .collect(),
                        no: vec![],
                    }],
                });
                actor.behavior_scopes.push(BehaviorScope {
                    name: u.name,
                    states: states.values().cloned().collect(),
                    actions: actions.values().cloned().collect(),
                    resources: resources.values().cloned().collect(),
                });
            }
        }
    }
    for actor in &mut p.actors {
        links(&mut actor.view, &p.operations, &mut actor.actions)?;
        for surface in &mut actor.surfaces {
            links(&mut surface.view, &p.operations, &mut actor.actions)?;
        }
    }
    Ok(p)
}
fn and(a: Expr, b: Expr) -> Expr {
    let span = a.span;
    Expr {
        type_arguments: vec![],
        origins: vec![],
        kind: ExprKind::Binary(BinaryOp::And, Box::new(a), Box::new(b)),
        span,
    }
}
fn view_guard(views: &[&[Node]], name: &str, span: Span) -> Result<Expr, Diagnostic> {
    fn visit(
        nodes: &[Node],
        name: &str,
        guard: Expr,
        repeated: bool,
        found: &mut Vec<Expr>,
    ) -> Result<(), Diagnostic> {
        for node in nodes {
            match node {
                Node::If {
                    condition, yes, no, ..
                } => {
                    visit(
                        yes,
                        name,
                        and(guard.clone(), condition.clone()),
                        repeated,
                        found,
                    )?;
                    visit(
                        no,
                        name,
                        and(
                            guard.clone(),
                            Expr {
                                type_arguments: vec![],
                                origins: vec![],
                                kind: ExprKind::Unary(UnaryOp::Not, Box::new(condition.clone())),
                                span: condition.span,
                            },
                        ),
                        repeated,
                        found,
                    )?;
                }
                Node::Each { children, .. } => visit(children, name, guard.clone(), true, found)?,
                Node::Element {
                    tag,
                    attributes,
                    children,
                    ..
                } => {
                    if attributes.iter().any(|a|matches!(a,Attribute::Static{name:n,value, .. } if n=="behavior-scope"&&value==name)) {
                    if repeated||!matches!(tag.as_str(),"div"|"section"|"article") {return Err(error(guard.span,"behavior scope must be a single native container outside repeated/component scopes"));}
                    found.push(guard.clone());
                }
                    visit(
                        children,
                        name,
                        guard.clone(),
                        repeated || tag.chars().next().is_some_and(char::is_uppercase),
                        found,
                    )?;
                }
                _ => (),
            }
        }
        Ok(())
    }
    let mut found = vec![];
    for nodes in views {
        visit(
            nodes,
            name,
            Expr {
                type_arguments: vec![],
                origins: vec![],
                kind: ExprKind::Literal(Value::Bool(true)),
                span,
            },
            false,
            &mut found,
        )?;
    }
    if found.len() != 1 {
        return Err(error(
            span,
            "view-owned behavior requires exactly one behavior-scope container",
        ));
    }
    Ok(found.remove(0))
}
fn links(
    nodes: &mut [Node],
    operations: &[Operation],
    actions: &mut Vec<Action>,
) -> Result<(), Diagnostic> {
    for node in nodes {
        match node {
            Node::Text { .. } => (),
            Node::If { yes, no, .. } => {
                links(yes, operations, actions)?;
                links(no, operations, actions)?;
            }
            Node::Each { children, .. } | Node::Outlet { children, .. } => {
                links(children, operations, actions)?
            }
            Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                let descriptors: Vec<_> = attributes
                    .iter()
                    .filter_map(|a| match a {
                        Attribute::Dynamic { name, value, .. }
                            if name.starts_with("route:") || name.starts_with("external:") =>
                        {
                            Some((name.clone(), value.clone()))
                        }
                        _ => None,
                    })
                    .collect();
                if !descriptors.is_empty() {
                    let (name, value) = &descriptors[0];
                    if tag != "a"
                        || descriptors.len() != 1
                        || attributes.iter().any(|a| {
                            matches!(a,Attribute::Event {event,..} if event=="click")
                                || a.name() == "href"
                                || a.name() == "target"
                        })
                    {
                        return Err(error(
                            value.span,
                            "native link requires one descriptor on an anchor without href, target or on:click",
                        ));
                    }
                    let capability = name.split_once(':').unwrap().1;
                    let op = operations
                        .iter()
                        .find(|o| o.name == capability && o.kind == OperationKind::Mutation)
                        .ok_or_else(|| {
                            error(value.span, "native link requires a mutation operation")
                        })?;
                    let action = format!("$link${}", actions.len());
                    actions.push(Action {
                        origins: vec![super::source::Origin {
                            kind: super::source::OriginKind::Generated,
                            span: value.span,
                        }],
                        span: Default::default(),
                        name: action.clone(),
                        parameters: vec![Parameter {
                            span: Default::default(),
                            name: "destination".into(),
                            ty: op.input.clone(),
                        }],
                        concurrency: Concurrency::Drop,
                        lifetime: Lifetime::Actor,
                        body: vec![Statement::Await {
                            span: Default::default(),
                            settled: false,
                            name: None,
                            capability: capability.into(),
                            argument: Expr {
                                type_arguments: vec![],
                                origins: vec![],
                                kind: ExprKind::Name("destination".into()),
                                span: value.span,
                            },
                        }],
                    });
                    attributes.push(Attribute::Event {
                        span: Default::default(),
                        event: "click".into(),
                        action,
                        arguments: vec![value.clone()],
                    });
                }
                links(children, operations, actions)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn behavior_size_ignores_locations_and_origins_but_counts_application_data() {
        let unit = crate::parser::parse_unit(r#"module {export behavior Counter() {state count:number=0;expose run;action run(){set count=count+1;}}}"#).unwrap();
        let mut definition = unit.program.behaviors[0].clone();
        let before = definition_size(&definition).unwrap();
        definition.span = Span::parsed(9999, 9999, 99999, 199999);
        let chain = (0..16)
            .map(|i| super::super::source::Origin {
                kind: super::super::source::OriginKind::BehaviorUse,
                span: Span::parsed(1, i + 1, i, i + 1),
            })
            .collect();
        let mut work = 0;
        let mut expansion = super::super::source::Expansion::new(chain, &mut work);
        super::super::source_visit::actor_spans(&mut definition.body, &mut expansion);
        expansion.finish(definition.span).unwrap();
        assert_eq!(definition_size(&definition).unwrap(), before);
        definition.body.state[0].field.initial = Value::Object(BTreeMap::from([(
            "origins".into(),
            Value::Text("x".repeat(4096)),
        )]));
        assert!(definition_size(&definition).unwrap() > before + 4096);
    }
}
