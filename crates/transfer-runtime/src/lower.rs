//! No raw syntax or caller-supplied renderer is executed. Reject IR outside
//! the opt-in checked subset at packaging time.
use super::{author::*, *};
use wodget::{ast, ir, language::transfer::ReviewedProgram};
fn literal(x: &ast::Value) -> Result<Expr> {
    use ast::Value as V;
    Ok(match x {
        V::Text(v) => Expr::Text(v.clone()),
        V::Number(n) => Expr::Num(*n),
        V::Bool(b) => Expr::Bool(*b),
        V::Null => Expr::Null,
        V::List(xs) => Expr::List(xs.iter().map(literal).collect::<Result<_>>()?),
        _ => return Err(Error::Pairing),
    })
}
fn arm<T, U>(a: &ir::MatchArm<T>, lower: impl FnOnce(&T) -> Result<U>) -> Result<Arm<U>> {
    let ir::MatchPattern::Named(v) = &a.variant else {
        return Err(Error::Pairing);
    };
    Ok(Arm(v.clone(), a.binding.clone(), lower(&a.body)?))
}
fn expr(e: &ir::Expr) -> Result<Expr> {
    use ir::{ExprKind as K, SourceRef as S};
    let sub = |v: &ir::Expr| expr(v).map(Box::new);
    Ok(match &e.kind {
        K::Literal(v) => literal(v)?,
        K::Source(S::State {
            scope: None, name, ..
        }) => Expr::State(name.clone()),
        K::Source(S::Local { name }) => Expr::Local(name.clone()),
        K::Source(S::Action { name, member }) if member == "pending" => Expr::Pending(name.clone()),
        K::Field(x, k) => Expr::Field(sub(x)?, k.clone()),
        K::List(xs) => Expr::List(xs.iter().map(expr).collect::<Result<_>>()?),
        K::Record(xs) => Expr::Record(
            xs.iter()
                .map(|(k, x)| Ok((k.clone(), expr(x)?)))
                .collect::<Result<_>>()?,
        ),
        K::Transform {
            name,
            items,
            binding,
            body,
        } if name == "find" => Expr::Find(sub(items)?, binding.clone(), sub(body)?),
        K::Transform {
            name,
            items,
            binding,
            body,
        } if name == "filter" => Expr::Filter(sub(items)?, binding.clone(), sub(body)?),
        K::Binary(op @ (ast::BinaryOp::Equal | ast::BinaryOp::NotEqual), x, y)
            if x.ty == ast::Type::Text && y.ty == ast::Type::Text =>
        {
            Expr::Compare(sub(x)?, sub(y)?, matches!(op, ast::BinaryOp::Equal))
        }
        K::Match { value, arms } => Expr::Match(
            sub(value)?,
            arms.iter().map(|a| arm(a, expr)).collect::<Result<_>>()?,
        ),
        K::If(test, yes, no) => Expr::If(sub(test)?, sub(yes)?, sub(no)?),
        K::Call(name, args)
            if name == "text"
                && args.len() == 1
                && matches!(&args[0].ty,ast::Type::Record(n) if matches!(n.as_str(),"HostFailureCode"|"RetryDisposition")) =>
        {
            expr(&args[0])?
        }
        K::Call(name, args) if name == "has_value" && args.len() == 1 => Expr::Has(sub(&args[0])?),
        K::Unary(ast::UnaryOp::Not, x) => Expr::Not(sub(x)?),
        K::Binary(ast::BinaryOp::Or, x, y) => Expr::Or(sub(x)?, sub(y)?),
        _ => return Err(Error::Pairing),
    })
}
fn block(xs: &[ir::Statement]) -> Result<Vec<Op>> {
    use ir::Statement as S;
    xs.iter()
        .map(|stmt| {
            Ok(match stmt {
                S::Set {
                    scope: None,
                    path,
                    value,
                    ..
                } if path.len() == 1 => Op::Set(path[0].clone(), expr(value)?),
                S::Match { value, arms, .. } => Op::Match(
                    expr(value)?,
                    arms.iter()
                        .map(|a| arm(a, |xs| block(xs)))
                        .collect::<Result<_>>()?,
                ),
                S::Await {
                    settled: true,
                    operation,
                    name: Some(name),
                    argument,
                    ..
                } => Op::Await(operation.clone(), name.clone(), expr(argument)?),
                _ => return Err(Error::Pairing),
            })
        })
        .collect()
}
// The transfer renderer synthesizes its controls. Never silently discard
// authored availability restrictions when replacing the original element.
fn button_guard(
    attributes: &std::collections::BTreeMap<String, String>,
    dynamic: &std::collections::BTreeMap<String, ir::Expr>,
) -> Result<Option<Expr>> {
    if !attributes.iter().all(|(k, v)| match k.as_str() {
        "type" => v == "button",
        "disabled" => !dynamic.contains_key(k) && matches!(v.as_str(), "true" | "false"),
        _ => false,
    }) || dynamic.keys().any(|k| k != "disabled")
    {
        return Err(Error::Pairing);
    }
    if let Some(value) = attributes.get("disabled") {
        Ok(Some(Expr::Bool(value == "true")))
    } else {
        dynamic.get("disabled").map(expr).transpose()
    }
}

// The permission set deduplicates operation names. Count actual sites along
// a path, adding sequential statements and taking the longest match arm.
pub(crate) fn await_bound(ops: &[Op]) -> usize {
    ops.iter()
        .map(|op| match op {
            Op::Await(..) => 1,
            Op::Set(..) => 0,
            Op::Match(_, arms) => arms.iter().map(|a| await_bound(&a.2)).max().unwrap_or(0),
        })
        .sum()
}
fn visit(nodes: &[ir::Node], p: &mut Program, save: Option<&str>) -> Result<()> {
    for n in nodes {
        match n {
            ir::Node::Each {
                items,
                key,
                name,
                children,
                ..
            } => {
                // Only a keyed, public selection_id may reach the remove button.
                let ir::ExprKind::Transform {
                    name: transform,
                    binding,
                    body,
                    items: source,
                } = &items.kind
                else {
                    return Err(Error::Pairing);
                };
                let Expr::Field(row, field) = expr(body)? else {
                    return Err(Error::Pairing);
                };
                let [
                    ir::Node::Element {
                        tag,
                        attributes,
                        events,
                        dynamic,
                        binding: None,
                        ..
                    },
                ] = children.as_slice()
                else {
                    return Err(Error::Pairing);
                };
                let event = events.get("click").ok_or(Error::Pairing)?;
                let [arg] = event.arguments.as_slice() else {
                    return Err(Error::Pairing);
                };
                let Expr::State(state) = expr(source)? else {
                    return Err(Error::Pairing);
                };
                if transform != "map"
                    || field != "selection_id"
                    || !matches!(*row,Expr::Local(ref k) if k==binding)
                    || !matches!(expr(key)?,Expr::Local(ref k) if k==name)
                    || !matches!(expr(arg)?,Expr::Local(ref k) if k==name)
                    || tag != "button"
                    || events.len() != 1
                    || event.activation.is_some()
                    || p.picker_ui.remove.is_some()
                {
                    return Err(Error::Pairing);
                }
                p.picker_ui.remove = Some(picker::Removal {
                    action: event.action.clone(),
                    parameter: String::new(),
                    state,
                    key: name.clone(),
                    disabled: button_guard(attributes, dynamic)?,
                });
            }
            ir::Node::Fragment { children, .. } => visit(children, p, save)?,
            ir::Node::Element {
                tag,
                attributes,
                events,
                children,
                dynamic,
                binding: None,
                ..
            } if tag == "button"
                && events.len() == 1
                && dynamic.keys().all(|k| k == "disabled") =>
            {
                let guard = button_guard(attributes, dynamic)?;
                for (kind, event) in events {
                    if let Some(a) = &event.activation {
                        if a.operation == p.picker && p.handler.is_empty() {
                            let Expr::Record(opts) = expr(&a.argument)? else {
                                return Err(Error::Pairing);
                            };
                            if !matches!(opts.get("multiple"),Some(Expr::Bool(b)) if *b==p.multiple)
                            {
                                return Err(Error::Pairing);
                            }
                            let [ir::Node::Text { value }] = children.as_slice() else {
                                return Err(Error::Pairing);
                            };
                            let Expr::Text(label) = expr(value)? else {
                                return Err(Error::Pairing);
                            };
                            if label.trim().is_empty() {
                                return Err(Error::Pairing);
                            }
                            p.picker_ui.label = label;
                            p.handler = event.action.clone();
                            p.disabled = guard.clone();
                        } else if Some(a.operation.as_str()) == save && p.save.is_none() {
                            let [ir::Node::Text { value }] = children.as_slice() else {
                                return Err(Error::Pairing);
                            };
                            let Expr::Text(label) = expr(value)? else {
                                return Err(Error::Pairing);
                            };
                            if label.trim().is_empty() {
                                return Err(Error::Pairing);
                            }
                            if !matches!(event.arguments.as_slice(),[v] if v.ty == event.payload &&
                                matches!(&v.kind,ir::ExprKind::Source(ir::SourceRef::Interaction{event}) if event == &format!("activation:{}",a.operation)))
                            {
                                return Err(Error::Pairing);
                            }
                            p.save = Some(author::SaveButton {
                                label,
                                operation: a.operation.clone(),
                                argument: expr(&a.argument)?,
                                disabled: guard.clone(),
                                handler: event.action.clone(),
                                parameter: String::new(),
                            });
                        } else {
                            return Err(Error::Pairing);
                        }
                    } else if kind != "click"
                        || !event.arguments.is_empty()
                        || p.clicks
                            .insert(event.action.clone(), guard.clone())
                            .is_some()
                    {
                        return Err(Error::Pairing);
                    }
                }
            }
            ir::Node::Element {
                tag,
                attributes,
                events,
                children,
                dynamic,
                binding: None,
                ..
            } if matches!(tag.as_str(), "p" | "div")
                && events.is_empty()
                && dynamic.is_empty()
                && attributes.iter().all(|(k, v)| k == "role" && v == "status") =>
            {
                if attributes.contains_key("role") {
                    let [ir::Node::Text { value }] = children.as_slice() else {
                        return Err(Error::Pairing);
                    };
                    if p.status.replace(expr(value)?).is_some() {
                        return Err(Error::Pairing);
                    }
                }
                visit(children, p, save)?
            }
            ir::Node::Text { value }
                if value.ty == ast::Type::Text || matches!(value.ty, ast::Type::Record(_)) =>
            {
                p.text.push(expr(value)?)
            }
            _ => return Err(Error::Pairing),
        }
    }
    Ok(())
}
pub fn compile(src: &ast::Program, r: &ReviewedProgram) -> Result<Program> {
    let b = &r.binding;
    let picker = b.picker.as_ref();
    if picker.is_none() && (b.save.is_none() || b.read.is_some() || !b.network.is_empty()) {
        return Err(Error::Pairing);
    }
    let source =
        digest(&serde_json::to_vec(&(src, &r.actions, &r.views)).map_err(|_| Error::Pairing)?);
    let mut p = Program {
        schema: r.schema_version,
        transport: None,
        save: None,
        picker_ui: picker::Config {
            native: true,
            file_field: picker.map(|p| p.file_field.clone()).unwrap_or_default(),
            label: String::new(),
            multiple: picker.is_some_and(|p| p.multiple),
            media: picker.map(|p| p.media_types.clone()).unwrap_or_default(),
            max_file: picker.map_or(0, |p| p.file_bytes),
            max_files: b.limits.files,
            max_bytes: b.limits.bytes,
            remove: None,
        },
        source,
        initial: src.actors[0]
            .state
            .iter()
            .map(|s| Ok((s.field.name.clone(), literal(&s.field.initial)?)))
            .collect::<Result<_>>()?,
        actions: Default::default(),
        clicks: Default::default(),
        picker: picker.map(|p| p.operation.clone()).unwrap_or_default(),
        multiple: picker.is_some_and(|p| p.multiple),
        handler: String::new(),
        parameter: String::new(),
        disabled: None,
        text: vec![],
        status: None,
        read: b.read.as_ref().map(|v| v.operation.clone()),
        release: b.release.clone(),
    };
    visit(
        &r.views,
        &mut p,
        b.save.as_ref().map(|v| v.operation.as_str()),
    )?;
    for a in &r.actions {
        if a.name == p.handler {
            let [param] = a.parameters.as_slice() else {
                return Err(Error::Pairing);
            };
            p.parameter = param.name.clone();
        } else if p.clicks.contains_key(&a.name)
            && (!a.parameters.is_empty() || !b.actions.contains_key(&a.name))
        {
            return Err(Error::Pairing);
        }
        let ops = block(&a.body)?;
        if let Some(remove) = &mut p.picker_ui.remove
            && remove.action == a.name
        {
            let [param] = a.parameters.as_slice() else {
                return Err(Error::Pairing);
            };
            let Some(release) = &p.release else {
                return Err(Error::Pairing);
            };
            if param.ty != ast::Type::Text
                || !picker.is_some_and(|p| p.row_ids)
                || await_bound(&ops) != 1
                || p.clicks.contains_key(&a.name)
                || !matches!(b.actions.get(&a.name).map(Vec::as_slice),Some([op]) if op==release)
            {
                return Err(Error::Pairing);
            }
            remove.parameter = param.name.clone();
        }
        if let Some(button) = &mut p.save
            && button.handler == a.name
        {
            let [parameter] = a.parameters.as_slice() else {
                return Err(Error::Pairing);
            };
            if await_bound(&ops) != 0 {
                return Err(Error::Pairing);
            }
            button.parameter = parameter.name.clone();
        }
        p.actions.insert(a.name.clone(), ops);
    }
    if (picker.is_some() && p.parameter.is_empty())
        || p.text.is_empty()
        || p.save.as_ref().is_some_and(|s| s.parameter.is_empty())
    {
        return Err(Error::Pairing);
    }
    // Both network and synthetic result adapters decode only {id:text}.
    for name in b.network.keys() {
        let op = src
            .operations
            .iter()
            .find(|o| &o.name == name)
            .ok_or(Error::Pairing)?;
        let ast::Type::Record(output) = &op.output else {
            return Err(Error::Pairing);
        };
        let record = src
            .records
            .iter()
            .find(|v| &v.name == output)
            .ok_or(Error::Pairing)?;
        if !matches!(record.fields.as_slice(),[f] if f.name=="id"&&f.ty==ast::Type::Text) {
            return Err(Error::Pairing);
        }
    }
    p.project(&p.init()?, None)?;
    Ok(p)
}
pub fn renderer(d: &Deployment) -> Result<Vec<u8>> {
    use wodget::{check, parser, wasm::ir_encode};
    if d.path.web() {
        return Ok(PROJECTION.as_bytes().to_vec());
    }
    let mut policy =
        serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"actors":{}});
    let mut actors = String::new();
    for (i, name) in d.slots.iter().enumerate() {
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return Err(Error::Pairing);
        }
        policy["actors"][name] = serde_json::json!({"uses":[],"reads":[]});
        let source = if i == d.actor as usize {
            include_str!("../assets/view.wodget")
        } else {
            include_str!("../assets/slot.wodget")
        };
        actors.push_str(&source.replace("ACTOR", name));
    }
    let program =
        parser::parse(&include_str!("../assets/layout.wodget").replace("ACTORS", &actors))
            .map_err(|_| Error::Pairing)?;
    let policy = check::Policy::from_json(&policy.to_string()).map_err(|_| Error::Pairing)?;
    let checked = check::check(&program, &policy).map_err(|_| Error::Pairing)?;
    if d.path == Path::Shared {
        ir_encode::encode_checked(&checked)
    } else {
        ir_encode::encode_actor_slice_default(&checked, Some(&policy), d.actor as usize)
    }
    .map_err(|_| Error::Pairing)
}
