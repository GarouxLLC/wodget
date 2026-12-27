//! Anchor relationships are local view values, never data or capability inputs.
use crate::ast::{Program, Type};

pub(crate) fn target(
    kind: crate::values::references::Kind,
    builtin: &str,
) -> Option<crate::providers::host::AnchorTarget> {
    use crate::providers::host::HostAdapter;
    HostAdapter::ALL
        .iter()
        .filter(|adapter| adapter.anchor_reference() == Some(kind))
        .flat_map(|adapter| adapter.anchor_targets())
        .copied()
        .find(|target| target.builtin() == builtin)
}

pub(crate) fn range_type(program: &Program, ty: &Type) -> bool {
    let fields = |ty: &Type| {
        program
            .records
            .iter()
            .find(|r| matches!(ty, Type::Record(n) if &r.name == n))
    };
    fields(ty).is_some_and(|r| {
        let get = |name| r.fields.iter().find(|f| f.name == name).map(|f| &f.ty);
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
    })
}

pub(crate) fn present(nodes: &[crate::ir::Node]) -> bool {
    use crate::ir::Node;
    nodes.iter().any(|n| match n {
        Node::Element {
            dynamic, children, ..
        } => dynamic.contains_key("anchor") || present(children),
        Node::Each { children, .. }
        | Node::Scope { children, .. }
        | Node::Fragment { children, .. } => present(children),
        Node::If { yes, no, .. } => present(yes) || present(no),
        Node::Slot { fallback, .. } => present(fallback),
        _ => false,
    })
}

pub(crate) fn editor_selection(nodes: &[crate::ir::Node]) -> bool {
    use crate::ir::{Expr, ExprKind, Node};
    fn expression(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Call(name, _) => name == "selection_anchor",
            ExprKind::If(_, yes, no) => expression(yes) || expression(no),
            ExprKind::Let { bindings, body } => {
                bindings.iter().any(|(_, v)| expression(v)) || expression(body)
            }
            _ => false,
        }
    }
    nodes.iter().any(|node| match node {
        Node::Element {
            dynamic, children, ..
        } => dynamic.get("anchor").is_some_and(expression) || editor_selection(children),
        Node::Scope {
            props, children, ..
        } => props.values().any(expression) || editor_selection(children),
        Node::Each { children, .. } | Node::Fragment { children, .. } => editor_selection(children),
        Node::If { yes, no, .. } => editor_selection(yes) || editor_selection(no),
        Node::Slot {
            arguments,
            fallback,
            ..
        } => arguments.values().any(expression) || editor_selection(fallback),
        _ => false,
    })
}

/// Diagnose unconditional actor-reference cycles statically. Conditional,
/// keyed and component alias relationships receive the same check at preflight.
pub(crate) fn validate_cycles<'a>(
    views: impl IntoIterator<Item = &'a [crate::ir::Node]>,
) -> Result<(), crate::Diagnostic> {
    use crate::ir::{Expr, ExprKind, Node};
    use std::collections::{BTreeMap, BTreeSet};
    fn reference(e: &Expr) -> Option<usize> {
        match &e.kind {
            ExprKind::Reference {
                owner: None,
                declaration,
                key: None,
            } => Some(*declaration),
            ExprKind::Call(n, args)
                if matches!(
                    n.as_str(),
                    "range_anchor" | "key_anchor" | "selection_anchor"
                ) =>
            {
                args.first().and_then(reference)
            }
            ExprKind::Let { body, .. } => reference(body),
            _ => None,
        }
    }
    type Popup = (crate::ast::Span, Option<usize>, Vec<usize>);
    fn walk(
        nodes: &[Node],
        parents: &[usize],
        popups: &mut Vec<Popup>,
        attached: &mut BTreeMap<usize, Vec<usize>>,
    ) {
        for node in nodes {
            match node {
                Node::Element {
                    span,
                    dynamic,
                    children,
                    ..
                } => {
                    let mut parents = parents.to_vec();
                    if let Some(anchor) = dynamic.get("anchor") {
                        let id = popups.len();
                        popups.push((*span, reference(anchor), parents.clone()));
                        parents.push(id);
                    }
                    if let Some(reference) = dynamic.get("ref").and_then(reference) {
                        attached.insert(reference, parents.clone());
                    }
                    walk(children, &parents, popups, attached);
                }
                Node::Host {
                    reference: Some(r), ..
                } => {
                    if let Some(r) = reference(r) {
                        attached.insert(r, parents.to_vec());
                    }
                }
                Node::Fragment { children, .. } => walk(children, parents, popups, attached),
                _ => (),
            }
        }
    }
    let mut popups = Vec::new();
    let mut attached = BTreeMap::new();
    for nodes in views {
        walk(nodes, &[], &mut popups, &mut attached);
    }
    let edges: Vec<_> = popups
        .iter()
        .map(|(_, r, parents)| {
            parents
                .iter()
                .copied()
                .chain(
                    r.and_then(|r| attached.get(&r))
                        .into_iter()
                        .flatten()
                        .copied(),
                )
                .collect::<Vec<_>>()
        })
        .collect();
    let mut done = BTreeSet::new();
    let mut active = BTreeSet::new();
    for start in 0..popups.len() {
        if done.contains(&start) {
            continue;
        }
        let mut stack = vec![(start, 0)];
        active.insert(start);
        while let Some((node, index)) = stack.last_mut() {
            if *index == edges[*node].len() {
                done.insert(*node);
                active.remove(node);
                stack.pop();
                continue;
            }
            let next = edges[*node][*index];
            *index += 1;
            if done.contains(&next) {
                continue;
            }
            if !active.insert(next) {
                return Err(crate::check::err("TYPE","anchor relationship cycle: a popover cannot depend on itself or its descendants").at_span(popups[next].0));
            }
            stack.push((next, 0));
        }
    }
    Ok(())
}
