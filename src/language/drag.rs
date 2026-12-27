//! Typed drag declarations and conservative source/control propagation.
use crate::{Diagnostic, ast::*, check::err, ir};
use std::collections::BTreeMap;
pub(crate) fn role(attributes: &[Attribute]) -> Result<Option<(&str, &str)>, Diagnostic> {
    let mut found = None;
    for a in attributes {
        if let Attribute::Dynamic { name, value, .. } = a
            && ["drag:surface", "drag:source", "drag:target"].contains(&name.as_str())
        {
            let ExprKind::Name(declaration) = &value.kind else {
                return Err(err("DRAG_BINDING", "role requires an interaction name"));
            };
            if found.is_some() {
                return Err(err("DRAG_BINDING", "one drag role per element"));
            }
            found = Some((name.as_str(), declaration.as_str()));
        }
    }
    Ok(found)
}
pub(crate) fn attribute(
    r: &mut ir::Resolver<'_>,
    tag: &str,
    attributes: &[Attribute],
    name: &str,
    source: &Expr,
) -> Result<(Option<String>, Option<ir::Expr>), Diagnostic> {
    if ["drag:surface", "drag:source", "drag:target"].contains(&name) {
        let (_, decl) = role(attributes)?.ok_or_else(|| err("DRAG_BINDING", "missing role"))?;
        if !r.actor.interactions.iter().any(|d| d.name == decl) {
            return Err(err(
                "DRAG_BINDING",
                "unknown interaction in this lexical scope",
            ));
        }
        if (name == "drag:source"
            && (tag != "button"
                || crate::template::static_attr(attributes, "type").is_some_and(|t| t != "button")))
            || (name != "drag:source" && !["div", "section", "article", "li"].contains(&tag))
        {
            return Err(err("DRAG_BINDING", "unsupported role element"));
        }
        return Ok((Some(decl.into()), None));
    }
    if name == "drag:preview" || name == "drag:animate" {
        let ExprKind::Literal(Value::Text(v)) = &source.kind else {
            return Err(err(
                "DRAG_BINDING",
                "preview/animation option must be static",
            ));
        };
        if (name == "drag:preview" && !["clone", "none"].contains(&v.as_str()))
            || (name == "drag:animate" && v != "layout")
        {
            return Err(err("DRAG_BINDING", "unsupported preview/animation option"));
        }
        return Ok((Some(v.clone()), None));
    }
    let (role, decl) =
        role(attributes)?.ok_or_else(|| err("DRAG_BINDING", "binding requires a drag role"))?;
    let d = r
        .actor
        .interactions
        .iter()
        .find(|d| d.name == decl)
        .ok_or_else(|| err("DRAG_BINDING", "unknown interaction"))?;
    let e = r.expression(source)?;
    let valid = match name {
        "drag:key" => {
            role != "drag:surface"
                && matches!(e.ty, Type::Text | Type::Number)
                && (d.placement != "insert" || role != "drag:source" || e.ty == Type::Text)
        }
        "drag:value" => {
            role != "drag:surface"
                && e.ty
                    == if role == "drag:source" {
                        d.source.clone()
                    } else {
                        d.target.clone()
                    }
        }
        "drag:label" => role != "drag:surface" && e.ty == Type::Text,
        "drag:order" => role == "drag:target" && e.ty == Type::Number,
        "drag:disabled" => e.ty == Type::Bool,
        _ => false,
    };
    if !valid {
        return Err(err("DRAG_BINDING", format!("invalid {name} type or role")));
    }
    Ok((None, Some(e)))
}
fn merge(a: &mut ir::Expr, b: &ir::Expr, control: bool) {
    for (k, d) in &b.dependencies {
        let e = a.dependencies.entry(k.clone()).or_insert_with(|| d.clone());
        e.control |= control || d.control;
        e.capture |= d.capture;
        e.via.extend(d.via.iter().cloned());
    }
    a.computed_fields.extend(b.computed_fields.iter().cloned());
}
pub(crate) fn compile(
    r: &mut ir::Resolver<'_>,
    views: &[&[ir::Node]],
) -> Result<Vec<ir::Interaction>, Diagnostic> {
    crate::check::unique(
        r.actor.interactions.iter().map(|d| d.name.as_str()),
        "interaction",
    )?;
    let mut out = vec![];
    for d in r.actor.interactions {
        if !["container", "insert"].contains(&d.placement.as_str())
            || !["linear-horizontal", "linear-vertical"].contains(&d.keyboard.as_str())
            || !["clone", "none"].contains(&d.preview.as_str())
        {
            return Err(err("DRAG_POLICY", "unsupported interaction policy"));
        }
        let parameters = r
            .parameters(&d.action)
            .ok_or_else(|| err("DRAG_ACTION", "unknown receiving action"))?
            .to_vec();
        let mut types = vec![d.source.clone(), d.target.clone()];
        if d.placement == "insert" {
            types.push(Type::Record("InsertPlacement".into()));
        }
        if parameters.len() != types.len() || parameters.iter().zip(&types).any(|(p, t)| &p.ty != t)
        {
            return Err(err(
                "DRAG_ACTION",
                "drop action signature does not match placement",
            ));
        }
        r.locals.clear();
        let mut accept = if let Some((a, b, expression)) = &d.accept {
            if a == b
                || [a, b].iter().any(|n| {
                    r.actor.state.iter().any(|s| &s.field.name == *n)
                        || r.actor.derived.iter().any(|s| &s.name == *n)
                        || r.actor.resources.iter().any(|s| &s.name == *n)
                        || r.program.data.iter().any(|s| &s.name == *n)
                })
            {
                return Err(err(
                    "DUPLICATE",
                    "acceptance parameters cannot shadow fields",
                ));
            }
            for (name, internal, ty) in
                [(a, "$dragSource", &d.source), (b, "$dragTarget", &d.target)]
            {
                let mut e = crate::actions::local(
                    internal,
                    ty.clone(),
                    "event:drag".into(),
                    Span::default(),
                );
                for dep in e.dependencies.values_mut() {
                    dep.source = ir::SourceRef::Interaction {
                        event: "drag".into(),
                    };
                }
                r.locals.insert(name.clone(), e);
            }
            let e = r.expression(expression)?;
            if e.ty != Type::Bool {
                return Err(err("TYPE", "acceptance must return bool"));
            }
            e
        } else {
            r.expression(&Expr {
                type_arguments: vec![],
                origins: vec![],
                kind: ExprKind::Literal(Value::Bool(true)),
                span: Span::default(),
            })?
        };
        r.locals.clear();
        let mut values: BTreeMap<String, ir::Expr> = BTreeMap::new();
        let empty = r.expression(&Expr {
            type_arguments: vec![],
            origins: vec![],
            kind: ExprKind::Literal(Value::Bool(true)),
            span: Span::default(),
        })?;
        fn visit(
            nodes: &[ir::Node],
            name: &str,
            surface: Option<&str>,
            pc: &ir::Expr,
            values: &mut BTreeMap<String, ir::Expr>,
        ) -> Result<(), Diagnostic> {
            for n in nodes {
                match n {
                    ir::Node::If {
                        condition, yes, no, ..
                    } => {
                        let mut p = pc.clone();
                        merge(&mut p, condition, true);
                        visit(yes, name, surface, &p, values)?;
                        visit(no, name, surface, &p, values)?;
                    }
                    ir::Node::Each {
                        items,
                        key,
                        children,
                        ..
                    } => {
                        let mut p = pc.clone();
                        merge(&mut p, items, true);
                        merge(&mut p, key, true);
                        visit(children, name, surface, &p, values)?;
                    }
                    ir::Node::Scope { children, .. } | ir::Node::Fragment { children, .. } => {
                        visit(children, name, surface, pc, values)?
                    }
                    ir::Node::Element {
                        attributes,
                        dynamic,
                        children,
                        ..
                    } => {
                        let here = attributes
                            .get("drag:surface")
                            .map(String::as_str)
                            .or(surface);
                        let mut p = pc.clone();
                        for e in dynamic.values() {
                            merge(&mut p, e, true);
                        }
                        for role in ["drag:source", "drag:target"] {
                            if attributes.get(role).is_some_and(|v| v == name) {
                                if here != Some(name) {
                                    return Err(err(
                                        "DRAG_BINDING",
                                        "source/target must belong to its matching nearest surface",
                                    ));
                                }
                                for required in ["drag:key", "drag:value", "drag:label"] {
                                    if !dynamic.contains_key(required) {
                                        return Err(err(
                                            "DRAG_BINDING",
                                            format!("missing {required}"),
                                        ));
                                    }
                                }
                                let mut e = dynamic["drag:value"].clone();
                                merge(&mut e, &p, true);
                                if let Some(old) = values.get_mut(role) {
                                    merge(old, &e, true);
                                } else {
                                    values.insert(role.into(), e);
                                }
                            }
                        }
                        visit(children, name, here, &p, values)?;
                    }
                    _ => (),
                }
            }
            Ok(())
        }
        for view in views {
            visit(view, &d.name, None, &empty, &mut values)?;
        }
        let mut args = vec![];
        if let (Some(source), Some(target)) = (values.get("drag:source"), values.get("drag:target"))
        {
            let mut all = source.clone();
            merge(&mut all, target, true);
            merge(&mut all, &accept, true);
            let event = crate::language::events::local_type(Type::Text, "drag");
            merge(&mut all, &event, true);
            // The aggregate carries dependencies; each argument retains its actual typed binding expression.
            for (i, ty) in types.iter().enumerate() {
                let mut e = if i == 0 {
                    source.clone()
                } else if i == 1 {
                    target.clone()
                } else {
                    crate::language::events::local_type(ty.clone(), "drag")
                };
                merge(&mut e, &all, true);
                args.push(e);
            }
        }
        // Acceptance local parameters are supplied only to the pure evaluator. They never become state reads.
        accept.dependencies.retain(|k, _| k != "event:drag");
        out.push(ir::Interaction {
            span: d.span,
            name: d.name.clone(),
            source: d.source.clone(),
            target: d.target.clone(),
            placement: d.placement.clone(),
            keyboard: d.keyboard.clone(),
            preview: d.preview.clone(),
            action: d.action.clone(),
            accept,
            arguments: args,
        });
    }
    Ok(out)
}
