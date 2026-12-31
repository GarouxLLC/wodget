//! Component intent delivery: deterministic specialization and typed admission.
use crate::{Diagnostic, ast::*, ir};
use std::collections::{BTreeMap, BTreeSet};
pub(crate) type Bindings = BTreeMap<String, (Type, Option<(String, Vec<Expr>)>)>;

pub(crate) fn error(message: &str) -> Diagnostic {
    crate::check::err("UIX_OUTPUT", message)
}

pub(crate) fn validate_source(program: &Program) -> Result<(), Diagnostic> {
    fn body(statements: &[Statement]) -> Result<(), Diagnostic> {
        for s in statements {
            match s {
                Statement::Deliver { .. } => {
                    return Err(error(
                        "output bindings must be produced by checked component specialization",
                    ));
                }
                Statement::If { yes, no, .. } => {
                    body(yes)?;
                    body(no)?;
                }
                Statement::For { body: nested, .. } => body(nested)?,
                Statement::Match { arms, .. } => {
                    for arm in arms {
                        body(&arm.body)?;
                    }
                }
                _ => (),
            }
        }
        Ok(())
    }
    for action in program
        .actors
        .iter()
        .flat_map(|a| &a.actions)
        .chain(program.components.iter().flat_map(|c| &c.actions))
        .chain(program.behaviors.iter().flat_map(|b| &b.body.actions))
    {
        body(&action.body)?;
    }
    Ok(())
}

pub(crate) fn emits(body: &[Statement]) -> bool {
    body.iter().any(|s| match s {
        Statement::Emit { .. } => true,
        Statement::If { yes, no, .. } => emits(yes) || emits(no),
        Statement::For { body, .. } => emits(body),
        Statement::Match { arms, .. } => arms.iter().any(|a| emits(&a.body)),
        _ => false,
    })
}
pub(crate) fn extended(c: &Component) -> bool {
    !c.optional_events.is_empty() || c.actions.iter().any(|a| emits(&a.body))
}

pub(crate) fn capture_handlers(
    r: &mut ir::Resolver<'_>,
    handlers: &BTreeMap<String, (String, Vec<Expr>)>,
    instance: ir::UseId,
    parameters: &mut Vec<Parameter>,
    prefix: &mut Vec<Expr>,
) -> Result<BTreeMap<String, Expr>, Diagnostic> {
    let mut names = BTreeSet::new();
    for (_, args) in handlers.values() {
        for e in args {
            super::components::names(e, &mut names);
        }
    }
    names.remove("event");
    let mut env = BTreeMap::new();
    for (i, name) in names.into_iter().enumerate() {
        // A parent keyed registry is not a first-class value. Capture its owning
        // instance path; the key may depend on the output payload at delivery.
        if let Some((scope, _, _)) = r.scoped_references.get(&name) {
            let owner = format!("$scope{}", scope.0);
            if !parameters.iter().any(|p| p.name == owner) {
                parameters.push(Parameter {
                    span: Default::default(),
                    name: owner.clone(),
                    ty: Type::Text,
                });
                prefix.push(Expr {
                    type_arguments: vec![],
                    origins: vec![],
                    kind: ExprKind::Name(owner),
                    span: Span::default(),
                });
            }
            continue;
        }
        // Actor fields remain ordinary reads at emission; lexical captures must
        // cross the generated local-action boundary with their types.
        if !r.locals.contains_key(&name) && !r.scoped_states.contains_key(&name) {
            continue;
        }
        let value = Expr {
            type_arguments: vec![],
            origins: vec![],
            kind: ExprKind::Name(name.clone()),
            span: Span::default(),
        };
        let typed = r.expression(&value)?;
        super::transfer::portable(r.program, &typed.ty, typed.span, "output capture")?;
        let alias = format!("$c{}_output_capture_{i}", instance.0);
        parameters.push(Parameter {
            span: Default::default(),
            name: alias.clone(),
            ty: typed.ty,
        });
        prefix.push(value);
        env.insert(
            name,
            Expr {
                type_arguments: vec![],
                origins: vec![],
                kind: ExprKind::Name(alias),
                span: Span::default(),
            },
        );
    }
    Ok(env)
}

pub(crate) fn charge(
    action: &Action,
    handlers: &BTreeMap<String, (String, Vec<Expr>)>,
    work: &mut usize,
) -> Result<(), Diagnostic> {
    // Count serialized syntax without allocating an expanded clone or buffer.
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(bytes.len());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    fn count(body: &[Statement]) -> usize {
        body.iter()
            .map(|s| match s {
                Statement::Emit { .. } => 1,
                Statement::If { yes, no, .. } => count(yes) + count(no),
                Statement::For { body, .. } => count(body),
                Statement::Match { arms, .. } => arms.iter().map(|a| count(&a.body)).sum(),
                _ => 0,
            })
            .sum()
    }
    let mut body = Counter(0);
    let mut bindings = Counter(0);
    serde_json::to_writer(&mut body, action).expect("source AST serializes");
    serde_json::to_writer(&mut bindings, handlers).expect("source bindings serialize");
    let cost = body
        .0
        .saturating_add(bindings.0.saturating_mul(1 + count(&action.body)))
        .div_ceil(64);
    *work = work.saturating_add(cost);
    if *work > crate::limits::composition_work() {
        return Err(error(
            "output specialization exceeds the shared 500000-unit composition budget per owner",
        ));
    }
    Ok(())
}

pub(crate) fn compile(
    r: &mut ir::Resolver<'_>,
    target: Option<&str>,
    ty: &Type,
    argument: &Expr,
    arguments: &[Expr],
) -> Result<ir::Statement, Diagnostic> {
    if !r.program.native_profile {
        return Err(error("emit requires --target-profile=web-uix-1"));
    }
    let mut payload = r.expression_expected(argument, ty)?;
    super::transfer::portable(r.program, &payload.ty, argument.span, "output payload")?;
    if !crate::types::assignable(&payload.ty, ty) {
        return Err(error("output payload does not match its declared type"));
    }
    payload.ty = ty.clone();
    r.binding_count += 1;
    let binding = format!("$output{}", r.binding_count);
    let mut local = payload.clone();
    local.kind = ir::ExprKind::Source(ir::SourceRef::Local {
        name: binding.clone(),
    });
    let saved = r.locals.insert("event".into(), local);
    let result = (|| {
        let parameters = target
            .map(|name| {
                r.parameters(name)
                    .map(<[_]>::to_vec)
                    .ok_or_else(|| error("unknown output listener"))
            })
            .transpose()?
            .unwrap_or_default();
        if parameters.len() != arguments.len() {
            return Err(error("output listener arity mismatch"));
        }
        let mut values = vec![];
        for (value, parameter) in arguments.iter().zip(&parameters) {
            let mut value = r.expression(value)?;
            super::transfer::portable(r.program, &value.ty, value.span, "output listener")?;
            if !crate::types::assignable(&value.ty, &parameter.ty) {
                return Err(error("output listener argument type mismatch"));
            }
            value.ty = parameter.ty.clone();
            values.push(value);
        }
        Ok(ir::Statement::Emit {
            span: Default::default(),
            binding,
            target: target.map(str::to_owned),
            parameters: parameters.iter().map(|p| p.name.clone()).collect(),
            argument: payload,
            arguments: values,
        })
    })();
    if let Some(saved) = saved {
        r.locals.insert("event".into(), saved);
    } else {
        r.locals.remove("event");
    }
    result
}
