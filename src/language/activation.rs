//! Checked activation descriptors. Provider/DOM/gesture checks belong to the target.
use crate::{
    Diagnostic,
    ast::*,
    ir::{self, Resolver},
};

pub(crate) fn operations(nodes: &[ir::Node], out: &mut std::collections::BTreeSet<String>) {
    for node in nodes {
        match node {
            ir::Node::Element {
                events, children, ..
            } => {
                for event in events.values() {
                    if let Some(a) = &event.activation {
                        out.insert(a.operation.clone());
                    }
                }
                operations(children, out);
            }
            ir::Node::If { yes, no, .. } => {
                operations(yes, out);
                operations(no, out);
            }
            ir::Node::Scope { children, .. }
            | ir::Node::Fragment { children, .. }
            | ir::Node::Each { children, .. } => operations(children, out),
            _ => (),
        }
    }
}

pub(crate) fn binding(
    r: &mut Resolver<'_>,
    tag: &str,
    attrs: &[Attribute],
) -> Result<Option<ir::Activation>, Diagnostic> {
    let directives: Vec<_> = attrs
        .iter()
        .filter(|a| a.name().starts_with("activate:"))
        .collect();
    let handler = attrs
        .iter()
        .any(|a| matches!(a,Attribute::Event{event,..} if event=="activation"));
    if directives.is_empty() {
        return if handler {
            Err(crate::check::err(
                "UIX_ACTIVATION",
                "on:activation requires activate:click",
            ))
        } else {
            Ok(None)
        };
    }
    let error =
        |message| crate::check::err("UIX_ACTIVATION", message).at_span(directives[0].span());
    if !r.program.native_profile
        || r.actor.component
        || tag != "button"
        || crate::language::template::static_attr(attrs, "type").is_some_and(|ty| ty != "button")
        || directives.len() != 1
        || !handler
        || attrs.iter().any(|a| {
            matches!(a,Attribute::Event{event,..} if event=="click")
                || a.name().starts_with("route:")
                || a.name().starts_with("external:")
                || a.name().starts_with("drag:")
                || a.name().starts_with("event:")
        })
    {
        return Err(error(
            "activation requires an actor-owned native button, a result handler, and no click/navigation/drag/event-policy binding",
        ));
    }
    let Attribute::Dynamic { name, value, .. } = directives[0] else {
        return Err(error("expected activate:click={operation(argument)}"));
    };
    if !value.type_arguments.is_empty() {
        return Err(error("activation operations do not take type arguments"));
    }
    let ExprKind::Call(operation, args) = &value.kind else {
        return Err(error("expected activate:click={operation(argument)}"));
    };
    if name != "activate:click" || args.len() != 1 {
        return Err(error("expected activate:click={operation(argument)}"));
    }
    if !r.actor.uses.contains(operation) {
        return Err(error("activation operation is not granted to the actor"));
    }
    let op = r
        .program
        .operations
        .iter()
        .find(|op| op.name == *operation)
        .ok_or_else(|| error("unknown activation operation"))?;
    if !r.policy.operations.contains_key(operation) {
        return Err(error("activation operation lacks operator authority"));
    }
    if op.kind != OperationKind::Mutation {
        return Err(error("activation requires a mutation operation"));
    }
    let mut argument = r.expression_expected(&args[0], &op.input)?;
    if !crate::types::assignable(&argument.ty, &op.input) {
        return Err(error("activation input type mismatch"));
    }
    argument.ty = op.input.clone();
    Ok(Some(ir::Activation {
        operation: operation.clone(),
        argument,
        output: op.output.clone(),
    }))
}
