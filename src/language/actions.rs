//! Typed action statements and parameter scopes. Effects remain named capabilities.
use crate::{Diagnostic, ast::*, ir};
use std::collections::{BTreeMap, BTreeSet};
fn error(code: &str, message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span.line, span.column).at_span(span)
}
pub(crate) fn local(name: &str, ty: Type, key: String, span: Span) -> ir::Expr {
    let source = ir::SourceRef::Local { name: name.into() };
    ir::Expr {
        origins: vec![],
        kind: ir::ExprKind::Source(source.clone()),
        ty,
        span,
        dependencies: BTreeMap::from([(
            key,
            ir::Dependency {
                capture: true,
                source,
                span,
                via: BTreeSet::new(),
                control: false,
            },
        )]),
        computed_fields: BTreeSet::new(),
        derived_depth: 0,
        evaluation_depth: 1,
    }
}
pub(crate) fn compile(
    resolver: &mut ir::Resolver<'_>,
    action: &Action,
) -> Result<ir::Action, Diagnostic> {
    compile_inner(resolver, action).map_err(|error| {
        action
            .origins
            .iter()
            .fold(error.with_fallback_span(action.span), |error, origin| {
                error.related_span("expanded from here", origin.span)
            })
    })
}
fn compile_inner(
    resolver: &mut ir::Resolver<'_>,
    action: &Action,
) -> Result<ir::Action, Diagnostic> {
    fn bindings(body: &[Statement], names: &mut BTreeSet<String>) -> Result<(), Diagnostic> {
        for s in body {
            match s {
                Statement::For { body, .. } => bindings(body, names)?,
                Statement::Await {
                    name: Some(name),
                    argument,
                    ..
                } => {
                    if !names.insert(name.clone()) {
                        return Err(error(
                            "DUPLICATE",
                            "result binding names must be unique throughout an action",
                            argument.span,
                        ));
                    }
                }
                Statement::Match { arms, .. } => {
                    for arm in arms {
                        bindings(&arm.body, names)?;
                    }
                }
                Statement::If { yes, no, .. } => {
                    bindings(yes, names)?;
                    bindings(no, names)?;
                }
                _ => (),
            }
        }
        Ok(())
    }
    bindings(&action.body, &mut BTreeSet::new())?;
    resolver.locals.clear();
    let parameters = action.parameters.clone();
    for parameter in &parameters {
        if resolver
            .program
            .data
            .iter()
            .any(|d| d.name == parameter.name)
            || resolver
                .actor
                .actions
                .iter()
                .any(|a| a.name == parameter.name)
            || resolver.locals.contains_key(&parameter.name)
            || resolver.reference_named(&parameter.name)
            || resolver
                .actor
                .state
                .iter()
                .any(|s| s.field.name == parameter.name)
            || resolver
                .actor
                .derived
                .iter()
                .any(|d| d.name == parameter.name)
            || resolver
                .actor
                .resources
                .iter()
                .any(|r| r.name == parameter.name)
        {
            return Err(error(
                "DUPLICATE",
                "action parameters cannot shadow actor fields",
                parameter.span,
            ));
        }
        resolver.locals.insert(
            parameter.name.clone(),
            local(
                &parameter.name,
                parameter.ty.clone(),
                format!("parameter:{}.{}", action.name, parameter.name),
                parameter.span,
            ),
        );
    }
    let body = statements(resolver, &action.name, &action.body)?;
    fn iterations(body: &[ir::Statement]) -> usize {
        body.iter()
            .map(|s| match s {
                ir::Statement::For { limit, body, .. } => {
                    limit.saturating_mul(iterations(body).saturating_add(1))
                }
                ir::Statement::If { yes, no, .. } => iterations(yes).max(iterations(no)),
                ir::Statement::Match { arms, .. } => arms
                    .iter()
                    .map(|crate::ir::MatchArm { body: b, .. }| iterations(b))
                    .max()
                    .unwrap_or(0),
                _ => 0,
            })
            .fold(0, usize::saturating_add)
    }
    if iterations(&body) > crate::limits::action_iterations() {
        return Err(error(
            "ITERATION",
            format!(
                "action exceeds {} bounded iterations",
                crate::limits::action_iterations()
            ),
            Span::default(),
        ));
    }
    fn effects(body: &[ir::Statement]) -> usize {
        body.iter()
            .map(|s| match s {
                ir::Statement::For { limit, body, .. } => limit.saturating_mul(effects(body)),
                ir::Statement::If { yes, no, .. } => effects(yes).max(effects(no)),
                ir::Statement::Match { arms, .. } => arms
                    .iter()
                    .map(|crate::ir::MatchArm { body: b, .. }| effects(b))
                    .max()
                    .unwrap_or(0),
                ir::Statement::Await { .. }
                | ir::Statement::Invoke { .. }
                | ir::Statement::InvokeUpdate { .. }
                | ir::Statement::Refresh(_, _)
                | ir::Statement::ResourceCommand { .. }
                | ir::Statement::Invalidate { .. }
                | ir::Statement::Cancel(_, _)
                | ir::Statement::CancelAction(_, _) => 1,
                _ => 0,
            })
            .fold(0, usize::saturating_add)
    }
    if effects(&body) > crate::limits::action_effects() {
        return Err(error(
            "ITERATION",
            format!(
                "action exceeds {} bounded effects",
                crate::limits::action_effects()
            ),
            Span::default(),
        ));
    }
    resolver.locals.clear();
    Ok(ir::Action {
        origins: action.origins.clone(),
        span: action.span,
        scope: None,
        concurrency: action.concurrency,
        lifetime: action.lifetime,
        name: action.name.clone(),
        parameters,
        dependencies: crate::analysis::dependencies::action_dependencies(&body),
        body,
    })
}
/// A fresh binding changes action-version capture, never what the value depends on.
fn update(
    r: &mut ir::Resolver<'_>,
    path: &[String],
    binding: &str,
    expression: &Expr,
) -> Result<ir::Statement, Diagnostic> {
    let root_type = r
        .scoped_states
        .get(&path[0])
        .map(|(_, s)| &s.field.ty)
        .or_else(|| {
            r.actor
                .state
                .iter()
                .find(|s| s.field.name == path[0])
                .map(|s| &s.field.ty)
        });
    if let Some(t) = root_type {
        crate::forms::language::writable(t, path)?;
    }
    let scope = if let Some((scope, _)) = r.scoped_states.get(&path[0]) {
        Some(*scope)
    } else {
        if !r.actor.state.iter().any(|s| s.field.name == path[0]) {
            return Err(error(
                "UNKNOWN_STATE",
                "update targets local mutable state only",
                expression.span,
            ));
        }
        r.actor.component.then_some(ir::UseId(0))
    };
    let mut target = Expr {
        type_arguments: vec![],
        origins: vec![],
        kind: ExprKind::Name(path[0].clone()),
        span: expression.span,
    };
    for field in &path[1..] {
        target = Expr {
            type_arguments: vec![],
            origins: vec![],
            kind: ExprKind::Field(Box::new(target), field.clone()),
            span: expression.span,
        };
    }
    let current = r.expression(&target)?;
    let (current, value) = fresh_value(r, current, binding, expression)?;
    Ok(ir::Statement::Update {
        span: Default::default(),
        scope,
        path: path.to_vec(),
        binding: binding.into(),
        current,
        value,
    })
}

fn fresh_value(
    r: &mut ir::Resolver<'_>,
    mut current: ir::Expr,
    binding: &str,
    expression: &Expr,
) -> Result<(ir::Expr, ir::Expr), Diagnostic> {
    if binding == "event"
        || r.locals.contains_key(binding)
        || r.scoped_states.contains_key(binding)
        || r.reference_named(binding)
        || r.actor.state.iter().any(|s| s.field.name == binding)
        || r.actor.derived.iter().any(|d| d.name == binding)
        || r.actor.resources.iter().any(|d| d.name == binding)
        || r.actor.actions.iter().any(|d| d.name == binding)
        || r.program.data.iter().any(|d| d.name == binding)
    {
        return Err(error(
            "DUPLICATE",
            "update binding cannot shadow an existing field",
            expression.span,
        ));
    }
    for dependency in current.dependencies.values_mut() {
        dependency.capture = false;
    }
    let mut bound = current.clone();
    bound.kind = ir::ExprKind::Source(ir::SourceRef::Local {
        name: binding.into(),
    });
    r.locals.insert(binding.into(), bound);
    let result = r.expression_expected(expression, &current.ty);
    r.locals.remove(binding);
    let value = result?;
    if !crate::types::assignable(&value.ty, &current.ty) {
        return Err(error(
            "TYPE",
            "update result does not match target field",
            value.span,
        ));
    }
    Ok((current, value))
}

fn statements(
    r: &mut ir::Resolver<'_>,
    action: &str,
    body: &[Statement],
) -> Result<Vec<ir::Statement>, Diagnostic> {
    let mut out = vec![];
    for s in body {
        let span = s.span();
        let mut compiled = (|| -> Result<ir::Statement, Diagnostic> { Ok(match s {
            Statement::Emit{event,argument, .. }=>{
                let output = r.actor.outputs.iter().find(|o| o.name == *event).ok_or_else(|| super::outputs::error("emit is only allowed for a declared component output"))?;
                super::outputs::compile(r,None,&output.ty.clone(),argument,&[])?
            },
            Statement::Deliver{target,ty,argument,arguments, .. }=>super::outputs::compile(r,target.as_deref(),ty,argument,arguments)?,
            Statement::For{binding,items,limit,body, .. }=>{
                if !(1..=crate::limits::action_loop_iterations()).contains(limit){return Err(error("ITERATION","iteration limit must be 1..100",items.span));}
                let items=r.expression(items)?;
                let Type::List(element)=&items.ty else{return Err(error("TYPE","for requires a list",items.span));};
                if binding=="event" || r.locals.contains_key(binding) || r.reference_named(binding) || r.program.data.iter().any(|s|&s.name==binding) || r.actor.state.iter().any(|s|&s.field.name==binding) || r.actor.derived.iter().any(|s|&s.name==binding) || r.actor.resources.iter().any(|s|&s.name==binding) || r.actor.actions.iter().any(|s|&s.name==binding){return Err(error("DUPLICATE","iteration binding shadows a value",items.span));}
                let saved=r.locals.clone();let mut item=items.clone();item.ty=(**element).clone();item.kind=ir::ExprKind::Source(ir::SourceRef::Local{name:binding.clone()});r.locals.insert(binding.clone(),item);
                let body=statements(r,action,body)?;r.locals=saved;
                ir::Statement::For{ span,binding:binding.clone(),items,limit:*limit,body}
            }
            Statement::ResourceCommand{command,name,key, .. }=>{
                let resource=r.actor.resources.iter().find(|x|&x.name==name).ok_or_else(||error("UNKNOWN_RESOURCE",name,span))?;
                if !["append","refresh"].contains(&command.as_str()) || (command=="append" && resource.options.cursor.is_none()) || key.is_some()!=resource.options.family.is_some(){return Err(error("QUERY","append requires a cursor; family commands require a key",span));}
                let key=key.as_ref().map(|e|r.expression(e)).transpose()?;
                if key.as_ref().is_some_and(|e|e.ty!=Type::Text && crate::values::scalar(r.program,&e.ty).is_none()){return Err(error("TYPE","family key must be text",span));}
                ir::Statement::ResourceCommand{ span,command:command.clone(),name:name.clone(),key}
            }
            Statement::Invalidate{query,input,result,predicate, .. }=>{
                let q=r.program.queries.iter().find(|q|&q.name==query).ok_or_else(||error("QUERY","unknown query definition",predicate.span))?;
                let targets:Vec<_>=r.actor.resources.iter().filter(|x|x.query.as_ref()==Some(query)).map(|x|x.name.clone()).collect();
                if targets.is_empty(){return Err(error("QUERY","invalidation requires a query bound by this actor",predicate.span));}
                if input==result{return Err(error("DUPLICATE","invalidation bindings must differ",predicate.span));}
                let saved=r.locals.clone();
                for (name,ty) in [(input,q.input.clone()),(result,Type::Option(Box::new(q.output.clone())))]{
                    if name=="event" || r.locals.contains_key(name) || r.actor.state.iter().any(|s|&s.field.name==name) || r.actor.resources.iter().any(|s|&s.name==name) || r.actor.derived.iter().any(|s|&s.name==name) || r.actor.actions.iter().any(|s|&s.name==name) || r.program.data.iter().any(|s|&s.name==name){return Err(error("DUPLICATE","invalidation binding shadows a value",predicate.span));}
                    let mut value=local(name,ty,String::new(),predicate.span);value.dependencies.clear();
                    for target in &targets{
                        let src=Expr{ type_arguments: vec![], origins: vec![], kind:ExprKind::Field(Box::new(Expr{ type_arguments: vec![], origins: vec![], kind:ExprKind::Name(target.clone()),span:predicate.span}),"settled".into()),span:predicate.span};
                        // Family snapshot dependencies use entries, with the same query provenance.
                        let src=if r.actor.resources.iter().find(|s|&s.name==target).unwrap().options.family.is_some(){Expr{ type_arguments: vec![], origins: vec![], kind:ExprKind::Field(Box::new(Expr{ type_arguments: vec![], origins: vec![], kind:ExprKind::Name(target.clone()),span:predicate.span}),"entries".into()),span:predicate.span}}else{src};
                        let dependency=r.expression(&src)?;value.dependencies.extend(dependency.dependencies);
                    }
                    for d in value.dependencies.values_mut(){d.capture=false;}
                    r.locals.insert(name.clone(),value);
                }
                let resolved=r.expression(predicate);r.locals=saved;let predicate=resolved?;
                if predicate.ty!=Type::Bool{return Err(error("TYPE","invalidation predicate must be bool",predicate.span));}
                ir::Statement::Invalidate{ span,query:query.clone(),input:input.clone(),result:result.clone(),predicate,targets}
            }
            Statement::InvokeUpdate{capability,binding,value, .. }=>{
                if !r.actor.uses.contains(capability){return Err(error("CAP_DENIED",capability,value.span));}
                let (index,cap)=r.program.capabilities.iter().enumerate().find(|(_,c)|&c.name==capability).ok_or_else(||error("CAP_DENIED","invoke using expects a shared write capability",value.span))?;
                let capability=ir::CapabilityRef{index,name:cap.name.clone(),store:cap.store.clone(),field:cap.field.clone()};
                let target=Expr{ type_arguments: vec![], origins: vec![], kind:ExprKind::Field(Box::new(Expr{ type_arguments: vec![], origins: vec![], kind:ExprKind::Name(capability.store.clone()),span:value.span}),capability.field.clone()),span:value.span};
                // Resolving the target independently requires the existing read grant.
                let current=r.expression(&target)?;
                let (current,value)=fresh_value(r,current,binding,value)?;
                ir::Statement::InvokeUpdate{ span,capability,binding:binding.clone(),current,value}
            }
            Statement::Update{path,binding,value, .. }=>update(r,path,binding,value)?,
            Statement::Set{path,value, .. }=>{
                let (scope,state)=if let Some((scope,state))=r.scoped_states.get(&path[0]){(Some(*scope),state)}else{(r.actor.component.then_some(ir::UseId(0)),r.actor.state.iter().find(|s|s.field.name==path[0]).ok_or_else(||error("UNKNOWN_STATE","set targets local mutable state only",value.span))?)};
                crate::forms::language::writable(&state.field.ty,path)?;
                let mut ty=state.field.ty.clone();for name in &path[1..]{ty=crate::types::field(r.program,&ty,name)?;}
                let value=r.expression_expected(value,&ty)?;
                if !crate::types::assignable(&value.ty,&ty){return Err(error("TYPE","assigned value does not match state field",value.span));}
                ir::Statement::Set{ span,scope,path:path.clone(),value}
            }
            Statement::Invoke{capability,argument, .. }=>{
                if !r.actor.uses.contains(capability){return Err(error("CAP_DENIED",capability,argument.span));}
                let (index,cap)=r.program.capabilities.iter().enumerate().find(|(_,c)|&c.name==capability).ok_or_else(||error("CAP_DENIED","invoke expects a local write capability; remote mutations require await",argument.span))?;
                let target=&r.program.data.iter().find(|s|s.name==cap.store).unwrap().fields.iter().find(|f|f.name==cap.field).unwrap().ty;
                let argument=r.expression_expected(argument,target)?;
                if !crate::types::assignable(&argument.ty,target){return Err(error("TYPE","capability argument type mismatch",argument.span));}
                ir::Statement::Invoke{ span,capability:ir::CapabilityRef{index,name:cap.name.clone(),store:cap.store.clone(),field:cap.field.clone()},argument}
            }
            Statement::Await{name,capability,argument,settled, .. }=>{
                if !r.actor.uses.contains(capability){return Err(error("CAP_DENIED",capability,argument.span));}
                let op=r.program.operations.iter().find(|o|&o.name==capability).ok_or_else(||error("CAP_DENIED","unknown operation",argument.span))?;
                if op.kind==OperationKind::Stream || (!settled && op.kind!=OperationKind::Mutation){return Err(error("EFFECT","queries require settled await or resources; streams require resources",argument.span));}
                let argument=r.expression_expected(argument,&op.input)?;
                if !crate::types::assignable(&argument.ty,&op.input){return Err(error("TYPE","operation argument type mismatch",argument.span));}
                if let Some(name)=name {
                    if r.program.data.iter().any(|d|&d.name==name)||r.actor.actions.iter().any(|a|&a.name==name)||r.locals.contains_key(name)||r.actor.state.iter().any(|s|&s.field.name==name)||r.actor.derived.iter().any(|d|&d.name==name)||r.actor.resources.iter().any(|x|&x.name==name){return Err(error("DUPLICATE","result binding shadows an existing field",argument.span));}
                    r.locals.insert(name.clone(),local(name,if *settled {Type::Outcome(Box::new(op.output.clone()))}else{op.output.clone()},format!("result:{action}.{name}"),argument.span));
                }
                ir::Statement::Await{ span,name:name.clone(),operation:capability.clone(),argument,settled:*settled,effect:op.kind}
            }
            Statement::CancelAction(name, _)=>{
                if !r.actor.actions.iter().any(|a|&a.name==name){return Err(error("UNKNOWN_ACTION",name,span));}
                ir::Statement::CancelAction(name.clone(), span)
            }
            Statement::Match{value,arms, .. }=>{
                let value=r.expression(value)?;
                let variants=crate::language::builtins::match_variants(r.program,&value.ty).ok_or_else(||error("TYPE","match requires an option, tagged union or outcome",value.span))?;
                let plan=super::match_patterns::check(&variants,arms.iter().map(|a|(a.variant.as_str(),a.binding.is_some(),a.span)),value.span,super::match_patterns::Form::Statement)?;
                r.warnings.extend(plan.warning);
                r.has_default_match |= arms.iter().any(|arm|arm.variant=="_");
                let scope=r.locals.clone();let mut compiled=vec![];
                for (arm,payload) in arms.iter().zip(&plan.payloads) {
                    if let Some(binding)=&arm.binding {
                        if binding=="event" || r.locals.contains_key(binding)||r.reference_named(binding)||r.actor.state.iter().any(|s|&s.field.name==binding)||r.actor.derived.iter().any(|s|&s.name==binding)||r.actor.resources.iter().any(|s|&s.name==binding)||r.actor.actions.iter().any(|s|&s.name==binding)||r.program.data.iter().any(|s|&s.name==binding){return Err(error("DUPLICATE","match binding shadows an existing name",arm.span));}
                        let mut bound=value.clone();bound.ty=payload.clone().unwrap();bound.kind=ir::ExprKind::Source(ir::SourceRef::Local{name:binding.clone()});r.locals.insert(binding.clone(),bound);
                    }
                    let body=statements(r,action,&arm.body)?;r.locals=scope.clone();
                    compiled.push(ir::MatchArm {span:arm.span,variant:ir::MatchPattern::from_source(&arm.variant),binding:arm.binding.clone(),body});
                }
                ir::Statement::Match{ span,value,arms:compiled}
            }
            Statement::Refresh(name, _)|Statement::Cancel(name, _)=>{
                if !r.actor.resources.iter().any(|x|&x.name==name){return Err(error("UNKNOWN_RESOURCE",name,span));}
                if matches!(s,Statement::Cancel(_, _)){ir::Statement::Cancel(name.clone(), span)}else{ir::Statement::Refresh(name.clone(), span)}
            }
            Statement::If{condition,yes,no, .. }=>{
                let condition=r.expression(condition)?;if condition.ty!=Type::Bool{return Err(error("TYPE","action if condition must be bool",condition.span));}
                let scope=r.locals.clone();
                let yes=statements(r,action,yes)?;r.locals=scope.clone();
                let no=statements(r,action,no)?;r.locals=scope;
                ir::Statement::If{ span,condition,yes,no}
            }
        }) })().map_err(|error| error.with_fallback_span(span))?;
        *compiled.span_mut() = span;
        out.push(compiled);
    }
    Ok(out)
}
pub(crate) fn resources(r: &mut ir::Resolver<'_>) -> Result<Vec<ir::Resource>, Diagnostic> {
    let mut out = vec![];
    for resource in r.actor.resources {
        let op = r
            .program
            .operations
            .iter()
            .find(|o| o.name == resource.operation)
            .ok_or_else(|| {
                error(
                    "CAP_DENIED",
                    "unknown resource operation",
                    resource.argument.span,
                )
            })?;
        if !matches!(op.kind, OperationKind::Query | OperationKind::Stream)
            || !r.actor.uses.contains(&op.name)
        {
            return Err(error(
                "CAP_DENIED",
                "resource requires an approved query capability",
                resource.argument.span,
            ));
        }
        if op.output != resource.ty {
            return Err(error(
                "TYPE",
                "resource result type differs from operation",
                resource.argument.span,
            ));
        }
        crate::resources::language::validate(r.program, resource, op)?;
        let expected = if resource.options.family.is_some() {
            Type::List(Box::new(op.input.clone()))
        } else {
            op.input.clone()
        };
        let argument = r.expression_expected(&resource.argument, &expected)?;
        if !crate::types::assignable(&argument.ty, &expected) {
            return Err(error(
                "TYPE",
                "query arguments do not match operation",
                argument.span,
            ));
        }
        let when = resource
            .when
            .as_ref()
            .map(|e| r.expression(e))
            .transpose()?;
        if when.as_ref().is_some_and(|e| e.ty != Type::Bool) {
            return Err(error("TYPE", "resource when must be bool", argument.span));
        }
        let watch = resource
            .watch
            .as_ref()
            .map(|e| r.expression(e))
            .transpose()?;
        // Resource dependencies are admitted as a DAG after all resources resolve.
        for expr in std::iter::once(&argument)
            .chain(when.iter())
            .chain(watch.iter())
        {
            if expr.dependencies.keys().any(|k| k.starts_with("action:")) {
                return Err(error(
                    "RESOURCE_CYCLE",
                    "resource inputs cannot depend on action lifecycle state",
                    expr.span,
                ));
            }
        }
        if let Some(name) = &resource.ready {
            let action = r
                .actor
                .actions
                .iter()
                .find(|a| &a.name == name)
                .ok_or_else(|| error("UNKNOWN_ACTION", name, argument.span))?;
            if action.parameters.len() != 1 || action.parameters[0].ty != resource.ty {
                return Err(error(
                    "TYPE",
                    "resource ready handler requires one result parameter",
                    argument.span,
                ));
            }
        }
        out.push(ir::Resource {
            span: resource.span,
            query: resource.query.clone(),
            options: resource.options.clone(),
            name: resource.name.clone(),
            ty: resource.ty.clone(),
            operation: op.name.clone(),
            argument,
            when,
            watch,
            ready: resource.ready.clone(),
        });
    }
    Ok(out)
}
