//! Pure slot declaration/argument admission and hygienic caller-content substitution.
use crate::{Diagnostic, ast::*};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn error(message: impl Into<String>) -> Diagnostic {
    crate::check::err("UIX_SLOT", message)
}
fn cost(work: &mut usize, units: usize) -> Result<(), Diagnostic> {
    *work = work.saturating_add(units);
    if *work > crate::limits::composition_work() {
        return Err(error(
            "composition expansion exceeds 500000 syntax/text units per owner; reduce repeated fills or split the component",
        ));
    }
    Ok(())
}
/// Charge original syntax and text before cloning, including unused fill bodies.
/// Text uses one unit per 64 bytes in addition to each syntax/value node.
pub(super) fn charge(nodes: &[Node], work: &mut usize) -> Result<(), Diagnostic> {
    enum Part<'a> {
        Node(&'a Node),
        Expr(&'a Expr),
        Value(&'a Value),
    }
    let mut pending: Vec<_> = nodes.iter().map(Part::Node).collect();
    while let Some(part) = pending.pop() {
        cost(work, 1)?;
        match part {
            Part::Node(node) => match node {
                Node::Text { value } => pending.push(Part::Expr(value)),
                Node::If {
                    condition, yes, no, ..
                } => {
                    pending.push(Part::Expr(condition));
                    pending.extend(yes.iter().chain(no).map(Part::Node));
                }
                Node::Each {
                    items,
                    name,
                    key,
                    children,
                    ..
                } => {
                    cost(work, name.len().div_ceil(64))?;
                    pending.extend([Part::Expr(items), Part::Expr(key)]);
                    pending.extend(children.iter().map(Part::Node));
                }
                Node::Outlet {
                    bindings, children, ..
                } => {
                    for (p, e) in bindings {
                        cost(work, 1 + p.name.len().div_ceil(64))?;
                        pending.push(Part::Expr(e));
                    }
                    pending.extend(children.iter().map(Part::Node));
                }
                Node::Element {
                    tag,
                    attributes,
                    children,
                    ..
                } => {
                    cost(work, tag.len().div_ceil(64))?;
                    for a in attributes {
                        cost(work, 1)?;
                        match a {
                            Attribute::Types { .. } => {
                                return Err(error(
                                    "type applications must be specialized before slot expansion",
                                ));
                            }
                            Attribute::Static { name, value, .. } => {
                                cost(work, (name.len() + value.len()).div_ceil(64))?
                            }
                            Attribute::Bind {
                                property, state, ..
                            } => cost(work, (property.len() + state.len()).div_ceil(64))?,
                            Attribute::Dynamic { name, value, .. } => {
                                cost(work, name.len().div_ceil(64))?;
                                pending.push(Part::Expr(value));
                            }
                            Attribute::Event {
                                event,
                                action,
                                arguments,
                                ..
                            } => {
                                cost(work, (event.len() + action.len()).div_ceil(64))?;
                                pending.extend(arguments.iter().map(Part::Expr));
                            }
                        }
                    }
                    pending.extend(children.iter().map(Part::Node));
                }
            },
            Part::Expr(e) => match &e.kind {
                ExprKind::Literal(v) => pending.push(Part::Value(v)),
                ExprKind::Name(n) => cost(work, n.len().div_ceil(64))?,
                ExprKind::Data(a, b) => cost(work, (a.len() + b.len()).div_ceil(64))?,
                ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
                    pending.extend([Part::Expr(a), Part::Expr(b)])
                }
                ExprKind::Unary(_, a) | ExprKind::Length(a) => pending.push(Part::Expr(a)),
                ExprKind::If(a, b, c) => {
                    pending.extend([Part::Expr(a), Part::Expr(b), Part::Expr(c)])
                }
                ExprKind::Field(a, n) => {
                    cost(work, n.len().div_ceil(64))?;
                    pending.push(Part::Expr(a));
                }
                ExprKind::List(es) => pending.extend(es.iter().map(Part::Expr)),
                ExprKind::Call(n, es) => {
                    cost(work, n.len().div_ceil(64))?;
                    pending.extend(es.iter().map(Part::Expr));
                }
                ExprKind::Record(n, fs) | ExprKind::Patch(n, fs) => {
                    cost(work, n.len().div_ceil(64))?;
                    for (n, e) in fs {
                        cost(work, 1 + n.len().div_ceil(64))?;
                        pending.push(Part::Expr(e));
                    }
                }
                ExprKind::Fold {
                    items,
                    initial,
                    accumulator,
                    binding,
                    body,
                } => {
                    cost(work, (accumulator.len() + binding.len()).div_ceil(64))?;
                    pending.extend([Part::Expr(items), Part::Expr(initial), Part::Expr(body)]);
                }
                ExprKind::PairTransform {
                    name,
                    items,
                    other,
                    first,
                    second,
                    body,
                } => {
                    cost(work, (name.len() + first.len() + second.len()).div_ceil(64))?;
                    pending.extend([Part::Expr(items), Part::Expr(body)]);
                    if let Some(other) = other {
                        pending.push(Part::Expr(other));
                    }
                }
                ExprKind::Transform {
                    name,
                    syntax_spans,
                    items,
                    binding,
                    body,
                } => {
                    cost(work, syntax_spans.len())?;
                    cost(work, (name.len() + binding.len()).div_ceil(64))?;
                    pending.extend([Part::Expr(items), Part::Expr(body)]);
                }
                ExprKind::Variant {
                    union,
                    variant,
                    value,
                } => {
                    cost(work, (union.len() + variant.len()).div_ceil(64))?;
                    if let Some(e) = value {
                        pending.push(Part::Expr(e));
                    }
                }
                ExprKind::AssociatedCall {
                    target,
                    method,
                    arguments,
                } => {
                    cost(work, (target.len() + method.len()).div_ceil(64))?;
                    pending.extend(arguments.iter().map(Part::Expr));
                }
                ExprKind::Match { value, arms } => {
                    pending.push(Part::Expr(value));
                    for arm in arms {
                        cost(
                            work,
                            1 + (arm.variant.len() + arm.binding.as_ref().map_or(0, String::len))
                                .div_ceil(64),
                        )?;
                        pending.push(Part::Expr(&arm.body));
                    }
                }
            },
            Part::Value(v) => match v {
                Value::Text(s) => cost(work, s.len().div_ceil(64))?,
                Value::List(values) => pending.extend(values.iter().map(Part::Value)),
                Value::Object(fields) => {
                    for (n, v) in fields {
                        cost(work, 1 + n.len().div_ceil(64))?;
                        pending.push(Part::Value(v));
                    }
                }
                _ => (),
            },
        }
    }
    Ok(())
}
pub(super) fn charge_fills(
    nodes: &[Node],
    fills: &BTreeMap<String, Fill>,
    work: &mut usize,
) -> Result<(), Diagnostic> {
    let mut pending: Vec<_> = nodes.iter().collect();
    while let Some(node) = pending.pop() {
        match node {
            Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "slot"
                    && let Some(fill) = fills
                        .get(crate::template::static_attr(attributes, "name").unwrap_or("children"))
                {
                    charge(&fill.body, work)?;
                }
                pending.extend(children);
            }
            Node::Each { children, .. } | Node::Outlet { children, .. } => pending.extend(children),
            Node::If { yes, no, .. } => pending.extend(yes.iter().chain(no)),
            _ => (),
        }
    }
    Ok(())
}
pub(super) fn extended(c: &Component) -> bool {
    fn fallback(nodes: &[Node]) -> bool {
        nodes.iter().any(|n| match n {
            Node::Element { tag, children, .. } => {
                tag == "slot" && !children.is_empty() || fallback(children)
            }
            Node::Each { children, .. } | Node::Outlet { children, .. } => fallback(children),
            Node::If { yes, no, .. } => fallback(yes) || fallback(no),
            _ => false,
        })
    }
    c.slots
        .iter()
        .any(|s| s.required || !s.parameters.is_empty())
        || fallback(&c.view)
}
pub(super) fn arguments(
    slot: &Slot,
    attributes: &[Attribute],
) -> Result<Vec<(Parameter, Expr)>, Diagnostic> {
    let mut args = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for attr in attributes {
        let name = attr.name();
        if !seen.insert(name.clone()) {
            return Err(error("duplicate slot outlet argument"));
        }
        if name == "name" {
            if !matches!(attr, Attribute::Static { .. }) {
                return Err(error("slot name must be static"));
            }
            continue;
        }
        let value = match attr {
            Attribute::Dynamic { value, .. } => value.clone(),
            Attribute::Static { value, .. } => Expr {
                type_arguments: vec![],
                origins: vec![],
                kind: ExprKind::Literal(Value::Text(value.clone())),
                span: attr.span(),
            },
            _ => {
                return Err(error(
                    "slot outlets accept only their declared value arguments",
                ));
            }
        };
        if !slot.parameters.iter().any(|p| p.name == name) {
            return Err(error(format!("unknown slot argument {name}")));
        }
        args.insert(name, value);
    }
    slot.parameters
        .iter()
        .map(|p| {
            Ok((
                p.clone(),
                args.remove(&p.name)
                    .ok_or_else(|| error(format!("missing slot argument {}", p.name)))?,
            ))
        })
        .collect()
}
#[derive(Clone)]
pub(super) struct SelectedFill<'a> {
    pub bindings: BTreeMap<&'a str, &'a str>,
    pub body: Vec<&'a Node>,
}

/// Extracts caller-supplied `<fill>` overrides and any implicit `"children"` fill
/// (containing only ordinary non-`<fill>` children) from a component element's child
/// AST nodes, matching the exact partitioning rules of `components::instantiate`.
pub(super) fn select_fills<'a>(children: &'a [Node]) -> BTreeMap<&'a str, SelectedFill<'a>> {
    let mut fills: BTreeMap<&'a str, SelectedFill<'a>> = BTreeMap::new();
    let mut default_children: Vec<&'a Node> = Vec::new();
    for child in children {
        if let Node::Element {
            tag,
            attributes,
            children: cbody,
            ..
        } = child
            && tag == "fill"
        {
            let Some(fname) = attributes.iter().find_map(|a| match a {
                Attribute::Static { name, value, .. } if name == "name" => Some(value.as_str()),
                _ => None,
            }) else {
                continue;
            };
            let mut bindings = BTreeMap::new();
            for a in attributes {
                if let Attribute::Static { name, value, .. } = a
                    && let Some(param) = name.strip_prefix("let:")
                {
                    bindings.insert(param, value.as_str());
                }
            }
            fills.insert(
                fname,
                SelectedFill {
                    bindings,
                    body: cbody.iter().collect(),
                },
            );
        } else {
            default_children.push(child);
        }
    }
    if !default_children.is_empty() && !fills.contains_key("children") {
        fills.insert(
            "children",
            SelectedFill {
                bindings: BTreeMap::new(),
                body: default_children,
            },
        );
    }
    fills
}

#[derive(Clone)]
pub(super) struct Fill {
    pub span: Span,
    pub bindings: BTreeMap<String, String>,
    pub body: Vec<Node>,
}
pub(super) fn fill(
    slot: &Slot,
    span: Span,
    attributes: &[Attribute],
    body: &[Node],
) -> Result<Fill, Diagnostic> {
    let mut bindings = BTreeMap::new();
    let mut locals = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for attr in attributes {
        let Attribute::Static { name, value, .. } = attr else {
            return Err(error("fill bindings must be static local names"));
        };
        if !seen.insert(name) {
            return Err(error("duplicate fill binding"));
        }
        if name == "name" {
            continue;
        }
        let parameter = name
            .strip_prefix("let:")
            .ok_or_else(|| error("fill accepts name and let:parameter bindings only"))?;
        if !slot.parameters.iter().any(|p| p.name == parameter) {
            return Err(error(format!("unknown slot parameter {parameter}")));
        }
        let parsed = crate::parser::expression(value, 1, 1, 0)
            .map_err(|_| error("fill local must be a unique identifier other than event"))?;
        if !matches!(&parsed.kind, ExprKind::Name(name) if name == value && name != "event")
            || !locals.insert(value.clone())
        {
            return Err(error(
                "fill local must be a unique identifier other than event",
            ));
        }
        bindings.insert(parameter.into(), value.clone());
    }
    Ok(Fill {
        span,
        bindings,
        body: body.to_vec(),
    })
}

/// Rewrite values only. Actions and nested slot fills retain caller ownership.
pub(super) fn substitute(nodes: &[Node], env: &BTreeMap<String, Expr>) -> Vec<Node> {
    use super::components::expression;
    nodes
        .iter()
        .map(|node| match node {
            Node::Text { value } => Node::Text {
                value: expression(value, env),
            },
            Node::If {
                condition, yes, no, ..
            } => Node::If {
                span: node.span(),
                origins: node.origins().to_vec(),
                condition: expression(condition, env),
                yes: substitute(yes, env),
                no: substitute(no, env),
            },
            Node::Each {
                items,
                name,
                key,
                children,
                ..
            } => {
                let mut nested = env.clone();
                nested.remove(name);
                Node::Each {
                    span: node.span(),
                    origins: node.origins().to_vec(),
                    items: expression(items, env),
                    name: name.clone(),
                    key: expression(key, &nested),
                    children: substitute(children, &nested),
                }
            }
            Node::Outlet {
                isolated,
                bindings,
                children,
                ..
            } => Node::Outlet {
                span: node.span(),
                origins: node.origins().to_vec(),
                isolated: *isolated,
                bindings: bindings
                    .iter()
                    .map(|(p, e)| (p.clone(), expression(e, env)))
                    .collect(),
                children: substitute(children, env),
            },
            Node::Element {
                span,
                tag,
                attributes,
                children,
                ..
            } => {
                let mut nested = env.clone();
                if tag == "fill" {
                    for a in attributes {
                        if let Attribute::Static { name, value, .. } = a
                            && name.starts_with("let:")
                        {
                            nested.remove(value);
                        }
                    }
                }
                let attributes = attributes
                    .iter()
                    .map(|a| match a {
                        Attribute::Dynamic { name, value, .. } => Attribute::Dynamic {
                            span: a.span(),
                            name: name.clone(),
                            value: expression(value, env),
                        },
                        Attribute::Event {
                            event,
                            action,
                            arguments,
                            ..
                        } => Attribute::Event {
                            span: a.span(),
                            event: event.clone(),
                            action: action.clone(),
                            arguments: arguments.iter().map(|e| expression(e, env)).collect(),
                        },
                        Attribute::Bind {
                            property, state, ..
                        } => {
                            let root = state.split('.').next().unwrap();
                            let state = if let Some(Expr {
                                kind: ExprKind::Name(alias),
                                ..
                            }) = env.get(root)
                            {
                                format!("{alias}{}", &state[root.len()..])
                            } else {
                                state.clone()
                            };
                            Attribute::Bind {
                                span: a.span(),
                                property: property.clone(),
                                state,
                            }
                        }
                        x => x.clone(),
                    })
                    .collect();
                Node::Element {
                    origins: node.origins().to_vec(),
                    span: *span,
                    tag: tag.clone(),
                    attributes,
                    children: substitute(children, &nested),
                }
            }
        })
        .collect()
}
