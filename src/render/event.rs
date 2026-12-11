//! Pure event evaluation phases shared by the flow-contract lowering and web lowering.
use crate::ir::{Expr, ExprKind, SourceRef};

pub(crate) fn reads_payload(e: &Expr) -> bool {
    e.dependencies
        .values()
        .any(|d| matches!(d.source, SourceRef::Interaction { .. }))
}

fn children<'a, E>(
    e: &'a Expr,
    visit: &mut impl FnMut(&'a Expr) -> Result<(), E>,
) -> Result<(), E> {
    use ExprKind::*;
    match &e.kind {
        Let { bindings, body } => {
            for (_, value) in bindings {
                visit(value)?;
            }
            visit(body)?;
        }
        PairTransform {
            items, other, body, ..
        } => {
            visit(items)?;
            if let Some(other) = other {
                visit(other)?;
            }
            visit(body)?;
        }
        Reference { owner, key, .. } => {
            for child in owner.iter().chain(key.iter()) {
                visit(child)?;
            }
        }
        Fold {
            items,
            initial,
            body,
            ..
        } => {
            visit(items)?;
            visit(initial)?;
            visit(body)?;
        }
        Transform { items, body, .. } => {
            visit(items)?;
            visit(body)?;
        }
        Match { value, arms } => {
            visit(value)?;
            for crate::ir::MatchArm { body, .. } in arms {
                visit(body)?;
            }
        }
        Binary(_, a, b) => {
            visit(a)?;
            visit(b)?;
        }
        Unary(_, a) | Length(a) | Field(a, _) => visit(a)?,
        If(a, b, c) => {
            visit(a)?;
            visit(b)?;
            visit(c)?;
        }
        Record(fields) => {
            for (_, value) in fields {
                visit(value)?;
            }
        }
        List(values)
        | Call(_, values)
        | UserCall {
            arguments: values, ..
        } => {
            for value in values {
                visit(value)?;
            }
        }
        Literal(_) | Source(_) | Derived { .. } => (),
    }
    Ok(())
}

fn bound<E>(e: &Expr, charge: &mut impl FnMut(usize) -> Result<(), E>) -> Result<bool, E> {
    let mut active_lets = std::collections::BTreeSet::new();
    bound_in(e, &mut active_lets, charge)
}

fn bound_in<'a, E>(
    e: &'a Expr,
    active_lets: &mut std::collections::BTreeSet<&'a str>,
    charge: &mut impl FnMut(usize) -> Result<(), E>,
) -> Result<bool, E> {
    charge(1)?;
    if let ExprKind::Source(SourceRef::Local { name }) = &e.kind {
        return Ok(name.starts_with("$match")
            || name.starts_with("$lambda")
            || (name.starts_with("$let") && !active_lets.contains(name.as_str())));
    }
    if let ExprKind::Let { bindings, body } = &e.kind {
        let mut found = false;
        for (_, value) in bindings {
            found |= bound_in(value, active_lets, charge)?;
        }
        let mut added = Vec::with_capacity(bindings.len());
        for (name, _) in bindings {
            if active_lets.insert(name.as_str()) {
                added.push(name.as_str());
            }
        }
        let body_res = bound_in(body, active_lets, charge);
        for name in added {
            active_lets.remove(name);
        }
        return Ok(found || body_res?);
    }
    let mut found = false;
    children(e, &mut |child| {
        found |= bound_in(child, active_lets, charge)?;
        Ok(())
    })?;
    Ok(found)
}

fn capture<E>(e: &Expr, charge: &mut impl FnMut(usize) -> Result<(), E>) -> Result<bool, E> {
    charge(1 + e.dependencies.len())?;
    if reads_payload(e) {
        return Ok(false);
    }
    Ok(!bound(e, charge)?)
}

/// Enumerate exactly the expressions evaluated into render slots, not the event
/// payload or operations that wait for it. Both branches' captures remain eager,
/// as in the emitted event program. Analysis supplies its aggregate work budget.
pub(crate) fn captures<'a, E>(
    e: &'a Expr,
    out: &mut Vec<&'a Expr>,
    charge: &mut impl FnMut(usize) -> Result<(), E>,
) -> Result<(), E> {
    if capture(e, charge)? {
        out.push(e);
        return Ok(());
    }
    children(e, &mut |child| captures(child, out, charge))
}

/// Replace the same capture frontier with local slots. The caller decides where
/// to store each typed capture; no browser effects or target syntax live here.
pub(crate) fn lower(e: &Expr, slot: &mut impl FnMut(&Expr) -> usize) -> Expr {
    lower_phase(e, slot, false)
}

fn activation_capture<E>(
    e: &Expr,
    charge: &mut impl FnMut(usize) -> Result<(), E>,
) -> Result<bool, E> {
    charge(1)?;
    Ok(match &e.kind {
        ExprKind::Source(SourceRef::Local { name }) => {
            !name.starts_with("$match") && !name.starts_with("$lambda") && !name.starts_with("$let")
        }
        ExprKind::Source(SourceRef::Interaction { .. }) => false,
        ExprKind::Source(_) | ExprKind::Derived { .. } => true,
        ExprKind::Reference { .. } => !bound(e, charge)?,
        _ => false,
    })
}

pub(crate) fn activation_captures<'a, E>(
    e: &'a Expr,
    out: &mut Vec<&'a Expr>,
    charge: &mut impl FnMut(usize) -> Result<(), E>,
) -> Result<(), E> {
    charge(1 + e.dependencies.len())?;
    if activation_capture(e, charge)? {
        out.push(e);
        return Ok(());
    }
    children(e, &mut |child| activation_captures(child, out, charge))
}

/// Activation captures committed inputs, evaluating its pure expression only
/// when the native gesture arrives, before the host API is invoked.
pub(crate) fn lower_activation(e: &Expr, slot: &mut impl FnMut(&Expr) -> usize) -> Expr {
    lower_phase(e, slot, true)
}

fn lower_phase(e: &Expr, slot: &mut impl FnMut(&Expr) -> usize, activation: bool) -> Expr {
    let mut out = e.clone();
    let eager = if activation {
        activation_capture(e, &mut |_| Ok::<_, std::convert::Infallible>(())).unwrap()
    } else {
        capture(e, &mut |_| Ok::<_, std::convert::Infallible>(())).unwrap()
    };
    if eager {
        out.kind = ExprKind::Source(SourceRef::Local {
            name: format!("$capture{}", slot(e)),
        });
        return out;
    }
    let mut lower = |e: &Expr| lower_phase(e, slot, activation);
    use ExprKind::*;
    out.kind = match &e.kind {
        Let { bindings, body } => Let {
            bindings: bindings
                .iter()
                .map(|(name, value)| (name.clone(), lower(value)))
                .collect(),
            body: Box::new(lower(body)),
        },
        PairTransform {
            name,
            items,
            other,
            first,
            second,
            body,
        } => PairTransform {
            name: name.clone(),
            items: Box::new(lower(items)),
            other: other.as_ref().map(|e| Box::new(lower(e))),
            first: first.clone(),
            second: second.clone(),
            body: Box::new(lower(body)),
        },
        Reference {
            owner,
            key,
            declaration,
        } => Reference {
            owner: owner.as_deref().map(|e| Box::new(lower(e))),
            key: key.as_deref().map(|e| Box::new(lower(e))),
            declaration: *declaration,
        },
        Source(SourceRef::Interaction { .. }) => e.kind.clone(),
        Source(SourceRef::Local { name })
            if name.starts_with("$match")
                || name.starts_with("$lambda")
                || name.starts_with("$let") =>
        {
            e.kind.clone()
        }
        Match { value, arms } => Match {
            value: Box::new(lower(value)),
            arms: arms
                .iter()
                .map(|arm| crate::ir::MatchArm {
                    span: arm.span,
                    variant: arm.variant.clone(),
                    binding: arm.binding.clone(),
                    body: lower(&arm.body),
                })
                .collect(),
        },
        Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => Fold {
            items: Box::new(lower(items)),
            initial: Box::new(lower(initial)),
            accumulator: accumulator.clone(),
            binding: binding.clone(),
            body: Box::new(lower(body)),
        },
        Transform {
            name,
            items,
            binding,
            body,
        } => Transform {
            name: name.clone(),
            items: Box::new(lower(items)),
            binding: binding.clone(),
            body: Box::new(lower(body)),
        },
        Binary(op, a, b) => Binary(*op, Box::new(lower(a)), Box::new(lower(b))),
        Unary(op, a) => Unary(*op, Box::new(lower(a))),
        If(a, b, c) => If(Box::new(lower(a)), Box::new(lower(b)), Box::new(lower(c))),
        Length(a) => Length(Box::new(lower(a))),
        Field(a, n) => Field(Box::new(lower(a)), n.clone()),
        Record(fields) => Record(fields.iter().map(|(n, e)| (n.clone(), lower(e))).collect()),
        List(values) => List(values.iter().map(&mut lower).collect()),
        Call(n, values) => Call(n.clone(), values.iter().map(&mut lower).collect()),
        UserCall { name, arguments } => UserCall {
            name: name.clone(),
            arguments: arguments.iter().map(&mut lower).collect(),
        },
        Literal(_) if activation => e.kind.clone(),
        _ => unreachable!("interaction dependency on leaf"),
    };
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{BinaryOp, Span, Type};
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn activation_defers_pure_work_but_captures_committed_inputs_with_a_budget() {
        let state =
            crate::actions::local("value", Type::Number, "state:value".into(), Span::default());
        let literal = node(ExprKind::Literal(crate::ast::Value::Number(1.)), &[]);
        let expression = node(
            ExprKind::Binary(BinaryOp::Divide, Box::new(literal), Box::new(state.clone())),
            &[&state],
        );
        let mut captures = vec![];
        activation_captures(&expression, &mut captures, &mut |_| Ok::<_, ()>(())).unwrap();
        assert_eq!(captures.len(), 1);
        assert!(matches!(captures[0].kind, ExprKind::Source(_)));
        let mut count = 0;
        let lowered = lower_activation(&expression, &mut |_| {
            count += 1;
            count - 1
        });
        assert_eq!(count, 1);
        assert!(matches!(lowered.kind, ExprKind::Binary(..)));
        assert!(activation_captures(&expression, &mut vec![], &mut |_| Err(())).is_err());
    }

    fn node(kind: ExprKind, inputs: &[&Expr]) -> Expr {
        Expr {
            origins: vec![],
            kind,
            ty: Type::Text,
            dependencies: inputs.iter().flat_map(|e| e.dependencies.clone()).collect(),
            computed_fields: BTreeSet::new(),
            span: Span::default(),
            derived_depth: 0,
            evaluation_depth: 1,
        }
    }

    #[test]
    fn event_locals_and_keys_are_deferred_while_scope_owners_and_state_are_captured() {
        let mut payload =
            crate::actions::local("event", Type::Text, "event:host".into(), Span::default());
        let source = SourceRef::Interaction {
            event: "host".into(),
        };
        payload.kind = ExprKind::Source(source.clone());
        payload.dependencies.get_mut("event:host").unwrap().source = source;
        let prefix =
            crate::actions::local("prefix", Type::Text, "state:prefix".into(), Span::default());
        let lambda = node(
            ExprKind::Source(SourceRef::Local {
                name: "$lambda0".into(),
            }),
            &[],
        );
        let matched = node(
            ExprKind::Source(SourceRef::Local {
                name: "$match0".into(),
            }),
            &[],
        );
        let owner = node(
            ExprKind::Source(SourceRef::Local {
                name: "$scope1".into(),
            }),
            &[],
        );
        let body = node(
            ExprKind::Binary(BinaryOp::Add, Box::new(lambda), Box::new(prefix.clone())),
            &[&prefix],
        );
        let mapped = node(
            ExprKind::Transform {
                name: "map".into(),
                items: Box::new(payload.clone()),
                binding: "$lambda0".into(),
                body: Box::new(body),
            },
            &[&payload, &prefix],
        );
        let matched_body = node(
            ExprKind::Binary(BinaryOp::Add, Box::new(matched), Box::new(prefix.clone())),
            &[&prefix],
        );
        let match_expr = node(
            ExprKind::Match {
                value: Box::new(payload.clone()),
                arms: vec![crate::ir::MatchArm {
                    span: Default::default(),
                    variant: "Value".into(),
                    binding: Some("$match0".into()),
                    body: matched_body,
                }],
            },
            &[&payload, &prefix],
        );
        let reference = node(
            ExprKind::Reference {
                owner: Some(Box::new(owner)),
                declaration: 0,
                key: Some(Box::new(payload.clone())),
            },
            &[&payload],
        );
        let expression = node(
            ExprKind::Record(vec![
                ("map".into(), mapped),
                ("match".into(), match_expr),
                ("ref".into(), reference),
            ]),
            &[&payload, &prefix],
        );
        let before = serde_json::to_value(&expression).unwrap();
        let mut captured = vec![];
        let mut work = 0;
        captures(&expression, &mut captured, &mut |n| {
            work += n;
            Ok::<_, ()>(())
        })
        .unwrap();
        let names = |values: &[&Expr]| {
            values
                .iter()
                .map(|e| match &e.kind {
                    ExprKind::Source(SourceRef::Local { name }) => name.clone(),
                    _ => panic!("unexpected capture"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&captured), ["prefix", "prefix", "$scope1"]);
        assert!(work > captured.len());
        let mut emitted = vec![];
        let lowered = lower(&expression, &mut |e| {
            let i = emitted.len();
            emitted.push(e.clone());
            i
        });
        assert_eq!(names(&emitted.iter().collect::<Vec<_>>()), names(&captured));
        assert!(reads_payload(&lowered));
        assert_eq!(serde_json::to_value(&expression).unwrap(), before);
    }

    #[test]
    fn capture_phase_traversal_honors_the_callers_aggregate_budget() {
        let input = node(
            ExprKind::Literal(crate::ast::Value::Text("value".into())),
            &[],
        );
        let mut out = vec![];
        let mut remaining: usize = 2;
        let mut budget = |count: usize| -> Result<(), &'static str> {
            remaining = remaining.checked_sub(count).ok_or("budget")?;
            Ok(())
        };
        captures(&input, &mut out, &mut budget).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(
            captures(&input, &mut out, &mut budget).unwrap_err(),
            "budget"
        );
        assert_eq!(out.len(), 1);
        // No fake event dependency is required for a bound lexical local.
        let local = Expr {
            origins: vec![],
            dependencies: BTreeMap::new(),
            ..node(
                ExprKind::Source(SourceRef::Local {
                    name: "$match1".into(),
                }),
                &[],
            )
        };
        let mut captures_out = vec![];
        captures(&local, &mut captures_out, &mut |_| Ok::<_, ()>(())).unwrap();
        assert!(captures_out.is_empty());
    }
}
