//! Lexical binding of immutable asset constants. Local binders shadow constants;
//! global function/type/component names are handled by the separate rename pass.
use super::{Bindings, Kind};
use crate::ast::*;
use std::collections::BTreeSet;
type Locals = BTreeSet<String>;
fn with(locals: &Locals, names: impl IntoIterator<Item = String>) -> Locals {
    locals.iter().cloned().chain(names).collect()
}
fn expression(e: &mut Expr, env: &Bindings, locals: &Locals) {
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
            expression(items, env, locals);
            if let Some(other) = other {
                expression(other, env, locals);
            }
            expression(body, env, &with(locals, [first.clone(), second.clone()]));
        }
        Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            expression(items, env, locals);
            expression(initial, env, locals);
            expression(
                body,
                env,
                &with(locals, [accumulator.clone(), binding.clone()]),
            );
        }
        Name(name) => {
            if !locals.contains(name)
                && let Some(symbol) = env.get(name).filter(|s| s.kind == Kind::Asset)
            {
                *name = symbol.identity.clone();
                e.origins.extend(symbol.origins.iter().cloned());
            }
        }
        Transform {
            items,
            binding,
            body,
            ..
        } => {
            expression(items, env, locals);
            expression(body, env, &with(locals, [binding.clone()]));
        }
        Match { value, arms } => {
            expression(value, env, locals);
            for arm in arms {
                expression(
                    &mut arm.body,
                    env,
                    &with(locals, arm.binding.iter().cloned()),
                );
            }
        }
        Variant { value, .. } => {
            if let Some(e) = value {
                expression(e, env, locals);
            }
        }
        Record(_, fields) | Patch(_, fields) => {
            for (_, e) in fields {
                expression(e, env, locals);
            }
        }
        Call(_, args)
        | List(args)
        | AssociatedCall {
            arguments: args, ..
        } => {
            for e in args {
                expression(e, env, locals);
            }
        }
        Binary(_, a, b) | Index(a, b) => {
            expression(a, env, locals);
            expression(b, env, locals);
        }
        Unary(_, e) | Length(e) | Field(e, _) => expression(e, env, locals),
        If(a, b, c) => {
            expression(a, env, locals);
            expression(b, env, locals);
            expression(c, env, locals);
        }
        Literal(_) | Data(_, _) => (),
    }
}
fn statements(body: &mut [Statement], env: &Bindings, outer: &Locals) {
    let mut locals = outer.clone();
    for statement in body {
        match statement {
            Statement::For {
                items,
                binding,
                body,
                ..
            } => {
                expression(items, env, &locals);
                statements(body, env, &with(&locals, [binding.clone()]));
            }
            Statement::Invalidate {
                predicate,
                input,
                result,
                ..
            } => expression(
                predicate,
                env,
                &with(&locals, [input.clone(), result.clone()]),
            ),
            Statement::Update { binding, value, .. }
            | Statement::InvokeUpdate { binding, value, .. } => {
                expression(value, env, &with(&locals, [binding.clone()]))
            }
            Statement::Set { value, .. } => expression(value, env, &locals),
            Statement::Emit { argument, .. } | Statement::Invoke { argument, .. } => {
                expression(argument, env, &locals)
            }
            Statement::Await { argument, name, .. } => {
                expression(argument, env, &locals);
                locals.extend(name.iter().cloned());
            }
            Statement::If {
                condition, yes, no, ..
            } => {
                expression(condition, env, &locals);
                statements(yes, env, &locals);
                statements(no, env, &locals);
            }
            Statement::Match { value, arms, .. } => {
                expression(value, env, &locals);
                for arm in arms {
                    statements(
                        &mut arm.body,
                        env,
                        &with(&locals, arm.binding.iter().cloned()),
                    );
                }
            }
            Statement::ResourceCommand { key, .. } => {
                if let Some(e) = key {
                    expression(e, env, &locals);
                }
            }
            Statement::Deliver {
                argument,
                arguments,
                ..
            } => {
                expression(argument, env, &locals);
                for e in arguments {
                    expression(e, env, &locals);
                }
            }
            Statement::Cancel(..) | Statement::CancelAction(..) | Statement::Refresh(..) => (),
        }
    }
}
fn actions(actions: &mut [Action], env: &Bindings, locals: &Locals) {
    for action in actions {
        statements(
            &mut action.body,
            env,
            &with(locals, action.parameters.iter().map(|p| p.name.clone())),
        );
    }
}
fn nodes(nodes: &mut [Node], env: &Bindings, locals: &Locals) {
    for node in nodes {
        match node {
            Node::Text { value } => expression(value, env, locals),
            Node::If {
                condition, yes, no, ..
            } => {
                expression(condition, env, locals);
                self::nodes(yes, env, locals);
                self::nodes(no, env, locals);
            }
            Node::Each {
                items,
                name,
                key,
                children,
                ..
            } => {
                expression(items, env, locals);
                let locals = with(locals, [name.clone()]);
                expression(key, env, &locals);
                self::nodes(children, env, &locals);
            }
            Node::Outlet {
                bindings,
                children,
                isolated,
                ..
            } => {
                for (_, value) in bindings.iter_mut() {
                    expression(value, env, locals);
                }
                let base = if *isolated {
                    Locals::new()
                } else {
                    locals.clone()
                };
                self::nodes(
                    children,
                    env,
                    &with(&base, bindings.iter().map(|(p, _)| p.name.clone())),
                );
            }
            Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                for attribute in attributes.iter_mut() {
                    match attribute {
                        Attribute::Dynamic { value, .. } => expression(value, env, locals),
                        Attribute::Event { arguments, .. } => {
                            let locals = with(locals, ["event".into()]);
                            for e in arguments {
                                expression(e, env, &locals);
                            }
                        }
                        _ => (),
                    }
                }
                let child_locals = if tag == "fill" {
                    with(
                        locals,
                        attributes.iter().filter_map(|a| match a {
                            Attribute::Static { name, value, .. } if name.starts_with("let:") => {
                                Some(value.clone())
                            }
                            _ => None,
                        }),
                    )
                } else if tag == "slot" {
                    with(
                        locals,
                        attributes.iter().filter_map(|a| match a {
                            Attribute::Static { name, .. } | Attribute::Dynamic { name, .. }
                                if name != "name" =>
                            {
                                Some(name.clone())
                            }
                            _ => None,
                        }),
                    )
                } else {
                    locals.clone()
                };
                self::nodes(children, env, &child_locals);
            }
        }
    }
}
fn actor(actor: &mut Actor, env: &Bindings, outer: &Locals) {
    let locals = with(
        outer,
        actor
            .state
            .iter()
            .map(|s| s.field.name.clone())
            .chain(actor.derived.iter().map(|d| d.name.clone()))
            .chain(actor.resources.iter().map(|r| r.name.clone()))
            .chain(actor.references.iter().map(|r| r.name.clone()))
            .chain(actor.actions.iter().map(|a| a.name.clone()))
            .chain(actor.interactions.iter().map(|i| i.name.clone()))
            .chain(actor.behavior_uses.iter().flat_map(|b| {
                b.outputs
                    .iter()
                    .chain(&b.actions)
                    .map(|(_, alias)| alias.clone())
            })),
    );
    for use_ in &mut actor.behavior_uses {
        for e in &mut use_.arguments {
            expression(e, env, &locals);
        }
    }
    for derived in &mut actor.derived {
        expression(&mut derived.value, env, &locals);
    }
    for resource in &mut actor.resources {
        expression(&mut resource.argument, env, &locals);
        for e in [&mut resource.when, &mut resource.watch]
            .into_iter()
            .flatten()
        {
            expression(e, env, &locals);
        }
    }
    for interaction in &mut actor.interactions {
        if let Some((source, target, e)) = &mut interaction.accept {
            expression(e, env, &with(&locals, [source.clone(), target.clone()]));
        }
    }
    actions(&mut actor.actions, env, &locals);
    nodes(&mut actor.view, env, &locals);
    for surface in &mut actor.surfaces {
        nodes(&mut surface.view, env, &locals);
    }
}
pub(super) fn program(program: &mut Program, env: &Bindings) {
    if !env.values().any(|s| s.kind == Kind::Asset) {
        return;
    }
    let empty = Locals::new();
    for function in &mut program.functions {
        expression(
            &mut function.body,
            env,
            &with(&empty, function.parameters.iter().map(|p| p.name.clone())),
        );
    }
    for component in &mut program.components {
        let mut props = Locals::new();
        for prop in &component.props {
            if let Some(default) = component.defaults.get_mut(&prop.name) {
                expression(default, env, &props);
            }
            props.insert(prop.name.clone());
        }
        let locals = with(
            &props,
            component
                .state
                .iter()
                .map(|s| s.field.name.clone())
                .chain(component.references.iter().map(|r| r.name.clone())),
        );
        actions(&mut component.actions, env, &locals);
        nodes(&mut component.view, env, &locals);
    }
    for value in &mut program.actors {
        actor(value, env, &empty);
    }
    for behavior in &mut program.behaviors {
        actor(
            &mut behavior.body,
            env,
            &with(&empty, behavior.parameters.iter().map(|p| p.name.clone())),
        );
    }
}
