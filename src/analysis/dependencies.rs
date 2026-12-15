//! Deterministic execution dependency analysis; emitted backends consume its result.
use crate::ir::{Expr, SourceRef};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug, Serialize)]
pub struct Reactivity {
    pub view: BTreeSet<String>,
    pub resources: BTreeMap<String, BTreeSet<String>>,
    pub resource_order: Vec<String>,
    pub data_parents: BTreeMap<String, BTreeSet<String>>,
}
pub(crate) fn reads(e: &Expr, out: &mut BTreeSet<String>) {
    for d in e.dependencies.values() {
        match &d.source {
            SourceRef::State { name, .. } => {
                out.insert(format!("state:{name}"));
            }
            SourceRef::Data { store, field, .. } => {
                out.insert(format!("data:{store}.{field}"));
            }
            SourceRef::Resource { name, .. } => {
                out.insert(format!("resource:{name}"));
            }
            SourceRef::Action { name, .. } => {
                out.insert(format!("action:{name}"));
            }
            _ => (),
        }
    }
}
pub(crate) fn reactivity(
    view: &[crate::ir::Node],
    resources: &[crate::ir::Resource],
    actions: &[crate::ir::Action],
) -> Result<Reactivity, crate::Diagnostic> {
    fn nodes(ns: &[crate::ir::Node], out: &mut BTreeSet<String>) {
        use crate::ir::Node as N;
        for n in ns {
            match n {
                N::Host {
                    argument,
                    event,
                    reference,
                    ..
                } => {
                    reads(argument, out);
                    if let Some(reference) = reference {
                        reads(reference, out);
                    }
                    for e in &event.arguments {
                        reads(e, out);
                    }
                }
                N::Slot { .. } => (),
                N::Text { value } => reads(value, out),
                N::Scope {
                    children,
                    reference_aliases,
                    ..
                } => {
                    for alias in reference_aliases {
                        reads(&alias.consumer, out);
                        reads(&alias.exported, out);
                    }
                    nodes(children, out);
                }
                N::Fragment { children, .. } => nodes(children, out),
                N::If {
                    condition, yes, no, ..
                } => {
                    reads(condition, out);
                    nodes(yes, out);
                    nodes(no, out);
                }
                N::Each {
                    items,
                    key,
                    children,
                    ..
                } => {
                    reads(items, out);
                    reads(key, out);
                    nodes(children, out);
                }
                N::Element {
                    binding,
                    events,
                    dynamic,
                    children,
                    ..
                } => {
                    if let Some(e) = binding {
                        reads(&e.value, out);
                    }
                    for e in dynamic.values() {
                        reads(e, out);
                    }
                    for e in events.values() {
                        if let Some(activation) = &e.activation {
                            reads(&activation.argument, out);
                        }
                        if let Some(fields) = &e.policy {
                            for field in fields.iter() {
                                reads(field, out);
                            }
                        }
                        for a in &e.arguments {
                            reads(a, out);
                        }
                    }
                    nodes(children, out);
                }
            }
        }
    }
    let mut dependencies = BTreeSet::new();
    nodes(view, &mut dependencies);
    let mut plan = Reactivity {
        view: dependencies,
        resource_order: vec![],
        data_parents: resources
            .iter()
            .map(|r| {
                let parents = std::iter::once(&r.argument)
                    .chain(r.when.iter())
                    .chain(r.watch.iter())
                    .flat_map(|e| e.dependencies.values())
                    .filter_map(|d| match &d.source {
                        SourceRef::Resource { name, member } if member == "data" => {
                            Some(name.clone())
                        }
                        _ => None,
                    })
                    .collect();
                (r.name.clone(), parents)
            })
            .collect(),
        resources: resources
            .iter()
            .map(|r| {
                let mut out = BTreeSet::new();
                reads(&r.argument, &mut out);
                if let Some(e) = &r.when {
                    reads(e, &mut out);
                }
                if let Some(e) = &r.watch {
                    reads(e, &mut out);
                }
                (r.name.clone(), out)
            })
            .collect(),
    };
    // A ready initializer is a synchronous producer of local state. Readers of
    // that state depend on the originating resource, including its readiness.
    // Root-level tracking deliberately matches the state freshness boundary.
    fn writes(
        body: &[crate::ir::Statement],
        out: &mut BTreeSet<String>,
    ) -> Result<(), crate::Diagnostic> {
        use crate::ir::Statement as S;
        for statement in body {
            match statement {
                S::For { body, .. } => writes(body, out)?,
                S::Set { path, .. } | S::Update { path, .. } => {
                    out.insert(format!("state:{}", path[0]));
                }
                S::If { yes, no, .. } => {
                    writes(yes, out)?;
                    writes(no, out)?;
                }
                S::Match { arms, .. } => {
                    for crate::ir::MatchArm { body, .. } in arms {
                        writes(body, out)?;
                    }
                }
                _ => {
                    return Err(crate::Diagnostic::new(
                        "RESOURCE_FEEDBACK",
                        "ready handlers may only initialize local state",
                        0,
                        0,
                    )
                    .at_span(statement.span()));
                }
            }
        }
        Ok(())
    }
    if resources.iter().any(|origin| origin.ready.is_some()) {
        let actions: BTreeMap<_, _> = actions.iter().map(|a| (&a.name, a)).collect();
        let mut readers: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (name, dependencies) in &plan.resources {
            for dependency in dependencies {
                readers.entry(dependency).or_default().insert(name);
            }
        }
        // Own the index before adding lifecycle edges to the dependency map.
        let readers: BTreeMap<String, BTreeSet<String>> = readers
            .into_iter()
            .map(|(key, names)| {
                (
                    key.to_owned(),
                    names.into_iter().map(str::to_owned).collect(),
                )
            })
            .collect();
        for origin in resources {
            if let Some(ready) = &origin.ready {
                let action = actions[ready];
                let mut fields = BTreeSet::new();
                writes(&action.body, &mut fields)?;
                let affected: BTreeSet<_> = fields
                    .iter()
                    .filter_map(|field| readers.get(field))
                    .flatten()
                    .collect();
                for name in affected {
                    plan.resources
                        .get_mut(name)
                        .unwrap()
                        .insert(format!("resource:{}", origin.name));
                    plan.data_parents
                        .get_mut(name)
                        .unwrap()
                        .insert(origin.name.clone());
                }
            }
        }
    }
    // Iterative, deterministic ordering includes lifecycle reads as well as data.
    // Resolved expressions already expand derived values and pure-function reads.
    let graph: BTreeMap<String, BTreeSet<String>> = plan
        .resources
        .iter()
        .map(|(name, deps)| {
            (
                name.clone(),
                deps.iter()
                    .filter_map(|d| d.strip_prefix("resource:").map(str::to_owned))
                    .collect(),
            )
        })
        .collect();
    plan.resource_order = resource_order(&graph).map_err(|remaining| {
        let resource = resources
            .iter()
            .find(|r| remaining.contains_key(&r.name))
            .unwrap();
        crate::Diagnostic::new(
            "RESOURCE_CYCLE",
            "resource dependencies must form an acyclic graph",
            resource.argument.span.line,
            resource.argument.span.column,
        )
        .at_span(resource.argument.span)
    })?;
    Ok(plan)
}

/// Kahn ordering with a sorted ready set preserves the prior lexical tie-break
/// without scanning every remaining resource at each step. O((R + E) log R).
fn resource_order(
    graph: &BTreeMap<String, BTreeSet<String>>,
) -> Result<Vec<String>, BTreeMap<String, usize>> {
    let mut remaining: BTreeMap<_, _> = graph
        .iter()
        .map(|(name, parents)| (name.clone(), parents.len()))
        .collect();
    let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut ready = BTreeSet::new();
    for (name, parents) in graph {
        if parents.is_empty() {
            ready.insert(name.as_str());
        }
        for parent in parents {
            children.entry(parent).or_default().push(name);
        }
    }
    let mut order = Vec::with_capacity(graph.len());
    while let Some(name) = ready.pop_first() {
        remaining.remove(name);
        order.push(name.to_owned());
        if let Some(dependents) = children.get(name) {
            for child in dependents {
                let degree = remaining.get_mut(*child).expect("unvisited dependent");
                *degree -= 1;
                if *degree == 0 {
                    ready.insert(*child);
                }
            }
        }
    }
    if remaining.is_empty() {
        Ok(order)
    } else {
        Err(remaining)
    }
}

pub(crate) fn action_dependencies(body: &[crate::ir::Statement]) -> Vec<String> {
    use crate::ir::Statement as S;
    let mut keys = std::collections::BTreeSet::new();
    fn expression(e: &Expr, keys: &mut std::collections::BTreeSet<String>) {
        for d in e.dependencies.values() {
            if !d.capture {
                continue;
            }
            match &d.source {
                SourceRef::State { name, .. } => {
                    keys.insert(format!("state:{name}"));
                }
                SourceRef::Data { store, field, .. } => {
                    keys.insert(format!("data:{store}.{field}"));
                }
                _ => (),
            }
        }
    }
    fn statements(body: &[crate::ir::Statement], keys: &mut std::collections::BTreeSet<String>) {
        for s in body {
            match s {
                S::Emit {
                    argument,
                    arguments,
                    ..
                } => {
                    expression(argument, keys);
                    for value in arguments {
                        expression(value, keys);
                    }
                }
                S::For { items, body, .. } => {
                    expression(items, keys);
                    statements(body, keys);
                }
                S::ResourceCommand { key: Some(key), .. } => expression(key, keys),
                S::Invalidate { predicate, .. } => expression(predicate, keys),
                S::Update { value, .. } | S::InvokeUpdate { value, .. } => expression(value, keys),
                S::Set { path, value, .. } => {
                    keys.insert(format!("state:{}", path[0]));
                    expression(value, keys);
                }
                S::Invoke { argument, .. } | S::Await { argument, .. } => {
                    expression(argument, keys)
                }
                S::If {
                    condition, yes, no, ..
                } => {
                    expression(condition, keys);
                    statements(yes, keys);
                    statements(no, keys);
                }
                S::Match { value, arms, .. } => {
                    expression(value, keys);
                    for crate::ir::MatchArm { body, .. } in arms {
                        statements(body, keys);
                    }
                }
                _ => (),
            }
        }
    }
    statements(body, &mut keys);
    keys.into_iter().collect()
}

#[cfg(test)]
mod ordering_tests {
    use super::*;

    #[test]
    fn wide_and_deep_graphs_keep_deterministic_order() {
        let names: Vec<_> = (0..10_000).map(|i| format!("r{i:05}")).collect();
        let mut graph: BTreeMap<_, _> =
            names.iter().map(|n| (n.clone(), BTreeSet::new())).collect();
        assert_eq!(resource_order(&graph).unwrap(), names);
        for pair in names.windows(2) {
            graph.get_mut(&pair[0]).unwrap().insert(pair[1].clone());
        }
        assert_eq!(
            resource_order(&graph).unwrap(),
            names.iter().rev().cloned().collect::<Vec<_>>()
        );
    }

    #[test]
    fn ready_ties_cycles_and_missing_parents() {
        let mut graph = BTreeMap::from([
            ("a".into(), BTreeSet::from(["b".into()])),
            ("b".into(), BTreeSet::new()),
            ("c".into(), BTreeSet::new()),
        ]);
        assert_eq!(resource_order(&graph).unwrap(), ["b", "a", "c"]);
        graph.get_mut("b").unwrap().insert("a".into());
        assert_eq!(
            resource_order(&graph)
                .unwrap_err()
                .into_keys()
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        graph.get_mut("b").unwrap().clear();
        graph.get_mut("b").unwrap().insert("missing".into());
        assert!(resource_order(&graph).is_err());
    }
}
