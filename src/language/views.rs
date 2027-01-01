//! Language view checking; native contracts are provided by the selected target.
use crate::language::template::static_attr;
use crate::{
    Diagnostic,
    ast::*,
    check::{err, unique},
};
use std::collections::BTreeMap;
pub(crate) fn nodes(
    resolver: &mut crate::ir::Resolver<'_>,
    ns: &[Node],
    in_form: bool,
) -> Result<Vec<crate::ir::Node>, Diagnostic> {
    let mut result = vec![];
    for node in ns {
        let checked =
            nodes_inner(resolver, std::slice::from_ref(node), in_form).map_err(|mut error| {
                error = error.with_fallback_span(node.span());
                for origin in node.origins() {
                    error = error.related_span("expanded from here", origin.span);
                }
                error
            })?;
        result.extend(checked);
    }
    Ok(result)
}
fn nodes_inner(
    resolver: &mut crate::ir::Resolver<'_>,
    ns: &[Node],
    in_form: bool,
) -> Result<Vec<crate::ir::Node>, Diagnostic> {
    let a = resolver.actor;
    let mut result = vec![];
    for n in ns {
        match n {
            Node::Outlet {
                isolated,
                bindings,
                children,
                ..
            } => {
                let mut arguments = Vec::new();
                let mut fmt = super::resolver::PropFmtCtx::new(resolver.program, resolver.fn_info);
                for (p, e) in bindings {
                    let arg_fmt = fmt.nodes(children, &p.name, 0);
                    fmt.account(&mut resolver.composition_work)?;
                    if arg_fmt {
                        resolver.in_formatting_context += 1;
                    }
                    let resolved = resolver.expression_expected(e, &p.ty);
                    if arg_fmt {
                        resolver.in_formatting_context -= 1;
                    }
                    let mut value = resolved?;
                    if !crate::types::assignable(&value.ty, &p.ty) {
                        return Err(super::slots::error("slot argument has wrong type"));
                    }
                    value.ty = p.ty.clone();
                    arguments.push((p.name.clone(), value));
                }
                let mut condition = resolver.expression(&Expr {
                    type_arguments: vec![],
                    origins: vec![],
                    kind: ExprKind::Literal(Value::Bool(true)),
                    span: Span::default(),
                })?;
                let mut old = Vec::new();
                for (name, value) in arguments {
                    resolver.retain_dependencies(&mut condition, &value)?;
                    old.push((name.clone(), resolver.locals.insert(name, value)));
                }
                let children = nodes(resolver, children, in_form)?;
                for (name, value) in old {
                    if let Some(value) = value {
                        resolver.locals.insert(name, value);
                    } else {
                        resolver.locals.remove(&name);
                    }
                }
                if *isolated {
                    result.push(crate::ir::Node::Fragment {
                        span: n.span(),
                        origins: n.origins().to_vec(),
                        children: vec![crate::ir::Node::If {
                            span: n.span(),
                            origins: n.origins().to_vec(),
                            condition,
                            yes: children,
                            no: vec![],
                        }],
                    });
                } else {
                    result.extend(children);
                }
                continue;
            }
            Node::If {
                condition, yes, no, ..
            } => {
                let condition = resolver.expression(condition)?;
                if condition.ty != Type::Bool {
                    return Err(err("TYPE", "view if condition must be bool"));
                }
                let yes = nodes(resolver, yes, in_form)?;
                let no = nodes(resolver, no, in_form)?;
                result.push(crate::ir::Node::If {
                    span: n.span(),
                    origins: n.origins().to_vec(),
                    condition,
                    yes,
                    no,
                });
                continue;
            }
            Node::Each {
                items,
                name,
                key,
                children,
                ..
            } => {
                if resolver.actor.actions.iter().any(|a| &a.name == name)
                    || resolver.locals.contains_key(name)
                    || a.state.iter().any(|s| &s.field.name == name)
                    || a.resources.iter().any(|r| &r.name == name)
                    || a.derived.iter().any(|d| &d.name == name)
                    || a.references.iter().any(|r| &r.name == name)
                    || resolver.scoped_references.contains_key(name)
                    || resolver.program.data.iter().any(|d| &d.name == name)
                {
                    return Err(err("DUPLICATE", "each variable cannot shadow a field"));
                }
                let items = resolver.expression(items)?;
                super::transfer::portable(resolver.program, &items.ty, items.span, "each rows")?;
                let Type::List(item) = &items.ty else {
                    return Err(err("TYPE", "each requires list<T>"));
                };
                let mut local = items.clone();
                local.ty = *item.clone();
                local.kind =
                    crate::ir::ExprKind::Source(crate::ir::SourceRef::Local { name: name.clone() });
                resolver.locals.insert(name.clone(), local);
                let key = resolver.expression(key)?;
                super::transfer::portable(resolver.program, &key.ty, key.span, "each key")?;
                if !matches!(
                    key.ty,
                    Type::Text | Type::Number | Type::Abstract(_, Constraint::Key)
                ) && crate::values::scalar(resolver.program, &key.ty).is_none()
                {
                    return Err(err("TYPE", "each key must be text or number"));
                }
                let children = nodes(resolver, children, in_form)?;
                resolver.locals.remove(name);
                result.push(crate::ir::Node::Each {
                    span: n.span(),
                    origins: n.origins().to_vec(),
                    items,
                    name: name.clone(),
                    key,
                    children,
                });
                continue;
            }
            _ => (),
        }
        let Node::Element {
            span,
            tag,
            attributes,
            children,
            ..
        } = n
        else {
            let Node::Text { value } = n else {
                unreachable!()
            };
            let value = resolver.expression(value)?;
            super::transfer::portable(resolver.program, &value.ty, value.span, "rendered text")?;
            if !matches!(value.ty, Type::Text | Type::Number | Type::Bool)
                && crate::values::scalar(resolver.program, &value.ty).is_none()
            {
                return Err(err(
                    "TYPE",
                    "text interpolation requires a scalar; unwrap/format structured values explicitly",
                ));
            }
            result.push(crate::ir::Node::Text { value });
            continue;
        };
        if tag == "slot" && a.component {
            let name = static_attr(attributes, "name").unwrap_or("children");
            let slot = a
                .slots
                .iter()
                .find(|s| s.name == name)
                .ok_or_else(|| super::slots::error("unknown slot"))?;
            let mut args = BTreeMap::new();
            let mut fmt = super::resolver::PropFmtCtx::new(resolver.program, resolver.fn_info);
            for (p, e) in super::slots::arguments(slot, attributes)? {
                let arg_fmt = fmt.nodes(children, &p.name, 0);
                fmt.account(&mut resolver.composition_work)?;
                if arg_fmt {
                    resolver.in_formatting_context += 1;
                }
                let resolved = resolver.expression_expected(&e, &p.ty);
                if arg_fmt {
                    resolver.in_formatting_context -= 1;
                }
                let mut value = resolved?;
                if !crate::types::assignable(&value.ty, &p.ty) {
                    return Err(super::slots::error("slot argument has wrong type"));
                }
                value.ty = p.ty;
                args.insert(p.name, value);
            }
            let old: Vec<_> = args
                .iter()
                .map(|(name, e)| {
                    (
                        name.clone(),
                        resolver.locals.insert(name.clone(), e.clone()),
                    )
                })
                .collect();
            let replaced_only = resolver.current_component_id.is_some_and(|cid| {
                resolver
                    .active_slot_fallbacks
                    .is_some_and(|active| !active.contains(&(cid, name.to_string())))
            });
            if replaced_only {
                resolver.fallback_to_compile_shared += 1;
            }
            let fallback_res = nodes(resolver, children, in_form);
            if replaced_only {
                resolver.fallback_to_compile_shared -= 1;
            }
            let fallback = fallback_res?;
            for (name, value) in old {
                if let Some(value) = value {
                    resolver.locals.insert(name, value);
                } else {
                    resolver.locals.remove(&name);
                }
            }
            result.push(crate::ir::Node::Slot {
                span: n.span(),
                origins: n.origins().to_vec(),
                name: name.into(),
                arguments: args,
                fallback,
            });
            continue;
        }
        if tag.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            if resolver.component_stack.len() >= crate::limits::component_depth() {
                return Err(err("COMPONENT", "composition depth exceeds 16"));
            }
            let expanded_instance = crate::language::components::instantiate(
                resolver,
                tag,
                *span,
                n.origins(),
                attributes,
                children,
            )?;
            let expanded = expanded_instance.nodes;
            let definition = crate::ir::DefinitionId(
                resolver
                    .program
                    .components
                    .iter()
                    .position(|c| c.name == *tag)
                    .unwrap(),
            );
            let instance = crate::ir::UseId(resolver.component_count);
            let mut props = BTreeMap::new();
            for attr in attributes {
                match attr {
                    Attribute::Dynamic { name, .. } if name.starts_with("ref:") => (),
                    Attribute::Dynamic { name, value, .. } => {
                        let expected = &resolver.program.components[definition.0]
                            .props
                            .iter()
                            .find(|p| &p.name == name)
                            .unwrap()
                            .ty;
                        props.insert(name.clone(), resolver.expression_expected(value, expected)?);
                    }
                    Attribute::Static { name, value, .. } => {
                        props.insert(
                            name.clone(),
                            resolver.expression(&Expr {
                                type_arguments: vec![],
                                origins: vec![],
                                kind: ExprKind::Literal(Value::Text(value.clone())),
                                span: attr.span(),
                            })?,
                        );
                    }
                    _ => (),
                }
            }
            for (name, value) in &mut props {
                value.ty = resolver.program.components[definition.0]
                    .props
                    .iter()
                    .find(|p| &p.name == name)
                    .unwrap()
                    .ty
                    .clone();
            }
            (resolver.target.check_ids)(&expanded)?;
            resolver.component_stack.push(tag.clone());
            let children = nodes(resolver, &expanded, in_form)?;
            resolver.component_stack.pop();
            result.push(crate::ir::Node::Scope {
                span: n.span(),
                origins: n.origins().to_vec(),
                name: tag.clone(),
                definition,
                instance,
                props,
                reference_aliases: expanded_instance.reference_aliases,
                children,
            });
            continue;
        }
        if tag == "host" {
            if !children.is_empty() {
                return Err(err("HOST_VIEW", "host adapters own their mounted content"));
            }
            unique(
                attributes
                    .iter()
                    .map(Attribute::name)
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str),
                "host attribute",
            )?;
            let name = static_attr(attributes, "capability")
                .ok_or_else(|| err("HOST_VIEW", "host requires a capability"))?;
            let op = resolver
                .program
                .operations
                .iter()
                .find(|o| o.name == name && o.kind == OperationKind::View)
                .ok_or_else(|| err("HOST_VIEW", "expected a view capability"))?;
            if !a.component && !a.uses.iter().any(|n| n == name) {
                return Err(err(
                    "CAP_DENIED",
                    "actor has not declared this view capability",
                ));
            }
            let mut input = None;
            let mut reference = None;
            let mut handler = None;
            let mut attrs = BTreeMap::new();
            for attr in attributes {
                match attr {
                    Attribute::Static { name, value, .. } if name == "capability" => {
                        let _ = value;
                    }
                    Attribute::Static { name, value, .. } => {
                        (resolver.target.static_attribute)("div", name, value)?;
                        attrs.insert(name.clone(), value.clone());
                    }
                    Attribute::Dynamic { name, value, .. } if name == "value" => {
                        input = Some(value)
                    }
                    Attribute::Dynamic { name, value, .. }
                        if name == "ref" && resolver.program.native_profile =>
                    {
                        let value = resolver.expression(value)?;
                        if !matches!(
                            value.ty,
                            Type::ElementRef(
                                crate::values::references::Kind::Editor
                                    | crate::values::references::Kind::Reader
                                    | crate::values::references::Kind::Element
                            )
                        ) {
                            return Err(err(
                                "REFERENCE_TYPE",
                                "host ref requires an element or registered editor reference",
                            ));
                        }
                        reference = Some(value);
                    }
                    Attribute::Event {
                        event,
                        action,
                        arguments,
                        ..
                    } if event == "event" => handler = Some((action, arguments)),
                    _ => {
                        return Err(err(
                            "HOST_VIEW",
                            "host accepts value, on:event and static presentation attributes",
                        ));
                    }
                }
            }
            let argument = resolver.expression_expected(
                input.ok_or_else(|| err("HOST_VIEW", "missing host value"))?,
                &op.input,
            )?;
            if !crate::types::assignable(&argument.ty, &op.input) {
                return Err(err("TYPE", "host input type mismatch"));
            }
            let (action, args) =
                handler.ok_or_else(|| err("HOST_VIEW", "missing typed host output handler"))?;
            let parameters = resolver
                .parameters(action)
                .ok_or_else(|| err("UNKNOWN_ACTION", action))?
                .to_vec();
            if parameters.len() != args.len() {
                return Err(err("TYPE", "host output handler arity mismatch"));
            }
            let saved = resolver.locals.insert(
                "event".into(),
                crate::language::events::local_type(op.output.clone(), &format!("host:{name}")),
            );
            let mut arguments = vec![];
            for (e, p) in args.iter().zip(&parameters) {
                let e = resolver.expression(e)?;
                if !crate::types::assignable(&e.ty, &p.ty) {
                    return Err(err("TYPE", "host event argument type mismatch"));
                }
                arguments.push(e);
            }
            if let Some(old) = saved {
                resolver.locals.insert("event".into(), old);
            } else {
                resolver.locals.remove("event");
            }
            result.push(crate::ir::Node::Host {
                span: n.span(),
                origins: n.origins().to_vec(),
                operation: name.into(),
                reference,
                argument,
                event: Box::new(crate::ir::Event {
                    activation: None,
                    span: *span,
                    policy: None,
                    action: action.clone(),
                    arguments,
                    payload: op.output.clone(),
                }),
                attributes: attrs,
            });
            continue;
        }
        if !(resolver.target.tag)(tag) {
            return Err(err("DOM_TAG", format!("unsupported element {tag}")));
        }
        let names: Vec<_> = attributes.iter().map(Attribute::name).collect();
        unique(names.iter().map(String::as_str), "attribute")?;
        let input_type = static_attr(attributes, "type").unwrap_or("text");
        let button_type = static_attr(attributes, "type").unwrap_or("button");
        let activation = crate::language::activation::binding(resolver, tag, attributes)?;

        let mut binding = None;
        let mut events = BTreeMap::new();
        let mut policies = BTreeMap::new();
        let mut dynamic = BTreeMap::new();
        let mut drag_attributes = BTreeMap::new();

        for attr in attributes {
            (|| -> Result<(), Diagnostic> { match attr {
                Attribute::Types { .. } => return Err(err("GENERIC", "type applications must be specialized before view checking")),
                Attribute::Static { name, value, .. } => {
                    if name == "behavior-scope"
                        && (a.component
                            || !resolver
                                .program
                                .actors
                                .iter()
                                .find(|actor| actor.name == a.name)
                                .is_some_and(|actor| {
                                    actor
                                        .behavior_scopes
                                        .iter()
                                        .any(|scope| scope.name == *value)
                                }))
                    {
                        return Err(err(
                            "BEHAVIOR",
                            "scope marker requires an owning view behavior instance",
                        ));
                    }
                    (resolver.target.static_attribute)(tag, name, value)
                        .map_err(|e| e.at_span(attr.span()))?;
                }
                Attribute::Bind {
                    property, state, ..
                } => {
                    let expected = (resolver.target.binding_type)(tag, input_type, property)?;
                    if a.derived.iter().any(|d| &d.name == state) {
                        return Err(err(
                            "DERIVED_READ_ONLY",
                            format!("computed field {state} cannot be an input binding"),
                        ));
                    }
                    let path: Vec<_> = state.split('.').collect();
                    let index = a
                        .state
                        .iter()
                        .position(|s| s.field.name == path[0])
                        .ok_or_else(|| err("UNKNOWN_STATE", state))?;
                    let mut value = resolver.state(index, attr.span());
                    crate::forms::language::writable(
                        &value.ty,
                        &path.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                    )?;
                    for field in &path[1..] {
                        let ty = crate::types::field(resolver.program, &value.ty, field)?;
                        let mut next = value.clone();
                        next.kind = crate::ir::ExprKind::Field(Box::new(value), field.to_string());
                        next.ty = ty;
                        value = next;
                    }
                    let ty = value.ty.clone();
                    let compatible = ty == expected
                        || expected == Type::Text
                            && crate::values::text_type(resolver.program, &ty);
                    let compatible =
                        if resolver.target.profile == crate::web::profile::Profile::Uix1 {
                            crate::web::native::binding_accepts(
                                resolver.program,
                                tag,
                                input_type,
                                property,
                                &ty,
                                attributes,
                            )
                            .unwrap_or(compatible)
                        } else {
                            compatible
                        };
                    if !compatible {
                        return Err(err("TYPE", "binding state type does not match control"));
                    }
                    binding = Some(crate::ir::Binding {
                        span: attr.span(),
                        property: property.clone(),
                        path: path.iter().map(|p| p.to_string()).collect(),
                        value,
                    });
                }
                Attribute::Dynamic { name, value, .. } => {
                    if name.starts_with("activate:") { return Ok(()); }
                    if let Some(event) = name.strip_prefix("event:") {
                        if resolver.target.profile != crate::web::profile::Profile::Uix1
                            || !["keydown", "textkeydown", "pointerdown"].contains(&event)
                        {
                            return Err(err(
                                "UIX_EVENT_POLICY",
                                "event policy requires the native profile and keydown, textkeydown or pointerdown; editor beforeinput requires its future adapter",
                            ));
                        }
                        if attributes.iter().any(|a| {
                            a.name().starts_with("route:")
                                || a.name().starts_with("external:")
                                || a.name().starts_with("drag:")
                        }) {
                            return Err(err(
                                "UIX_EVENT_POLICY",
                                "managed navigation and drag surfaces own their default-action policy",
                            ));
                        }
                        let ExprKind::List(fields) = &value.kind else {
                            return Err(err(
                                "UIX_EVENT_POLICY",
                                "expected prevent and stop fields",
                            ));
                        };
                        if fields.len() != 2 {
                            return Err(err(
                                "UIX_EVENT_POLICY",
                                "expected prevent and stop fields",
                            ));
                        }
                        let payload = crate::language::events::local(event)?;
                        let saved = resolver.locals.insert("event".into(), payload);
                        let compiled: Result<Vec<_>, _> = fields
                            .iter()
                            .map(|field| resolver.expression(field))
                            .collect();
                        if let Some(saved) = saved {
                            resolver.locals.insert("event".into(), saved);
                        } else {
                            resolver.locals.remove("event");
                        }
                        let compiled = compiled?;
                        if compiled.iter().any(|e| e.ty != Type::Bool) {
                            return Err(err(
                                "UIX_EVENT_POLICY",
                                "prevent and stop must be pure boolean expressions",
                            ));
                        }
                        policies
                            .insert(event.to_owned(), [compiled[0].clone(), compiled[1].clone()]);
                        return Ok(());
                    }
                    if let Some((kind, operation)) = name.split_once(':')
                        && ["route", "external"].contains(&kind)
                    {
                        if a.component || tag != "a" || !a.uses.iter().any(|n| n == operation) {
                            return Err(err(
                                "CAP_DENIED",
                                "native links require the owning actor's explicit operation",
                            ));
                        }
                        let op = resolver
                            .program
                            .operations
                            .iter()
                            .find(|o| o.name == operation)
                            .ok_or_else(|| err("CAP_DENIED", "unknown native link operation"))?;
                        let value = resolver.expression(value)?;
                        if value.ty != op.input {
                            return Err(err(
                                "REFERENCE_TYPE",
                                "native link requires a destination of its declared type",
                            ));
                        }
                        dynamic.insert(name.clone(), value);
                        return Ok(());
                    }
                    if name.starts_with("drag:") {
                        let (attribute, expression) =
                            super::drag::attribute(resolver, tag, attributes, name, value)?;
                        if let Some(v) = attribute {
                            drag_attributes.insert(name.clone(), v);
                        }
                        if let Some(e) = expression {
                            dynamic.insert(name.clone(), e);
                        }
                        return Ok(());
                    }
                    let value = if name == "anchor" {
                        resolver.expression_expected(value, &Type::Anchor)?
                    } else { resolver.expression(value)? };
                    super::transfer::portable(resolver.program, &value.ty, value.span, "DOM attribute")?;
                    if resolver.target.profile == crate::web::profile::Profile::Uix1
                        && let Some(accepted) =
                            crate::web::native::reference_accepts(tag, attributes, name, &value.ty)
                    {
                        if !accepted {
                            return Err(crate::Diagnostic::new(
                                "REFERENCE_TYPE",
                                "reference attachment kind or relationship value shape is incompatible with this element",
                                value.span.line,

                                value.span.column,

                                ).at_span(value.span));
                        }
                        dynamic.insert(name.clone(), value);
                        return Ok(());
                    }
                    if name.starts_with("style:") {
                        crate::web::typed_styles::check_binding(resolver.program,name)?;
                        if value.ty!=Type::Number { return Err(err("TYPE","style parameters require number values")); }
                        dynamic.insert(name.clone(),value);
                        return Ok(());
                    }
                    let expected = (resolver.target.dynamic_type)(tag, input_type, name)?;
                    let matches = if resolver.target.profile == crate::web::profile::Profile::Uix1 {
                        crate::web::native::dynamic_accepts(resolver.program, tag, name, &value.ty)
                            .unwrap_or(value.ty == expected)
                    } else {
                        value.ty == expected
                    };
                    if !matches {
                        if resolver.target.profile == crate::web::profile::Profile::Uix1 {
                            return Err(crate::Diagnostic::new(
                                "UIX_ATTRIBUTE_TYPE",
                                format!(
                                    "{name} requires {expected:?}; change the expression to the declared attribute type"
                                ),
                                value.span.line,

                                value.span.column,

                                ).at_span(value.span));
                        }
                        return Err(err("TYPE", "dynamic attribute type mismatch"));
                    }
                    dynamic.insert(name.clone(), value);
                }
                Attribute::Event {
                    event,
                    action,
                    arguments,
                    ..
                } => {
                    if resolver.parameters(action).is_none() {
                        return Err(err("UNKNOWN_ACTION", action));
                    }
                    let payload = if event=="activation" {
                        let descriptor=activation.as_ref().ok_or_else(||err("UIX_ACTIVATION","activation result requires an operation binding"))?;
                        crate::language::events::local_type(Type::Outcome(Box::new(descriptor.output.clone())),&format!("activation:{}",descriptor.operation))
                    } else {
                        (resolver.target.event)(tag, button_type, event)?;
                        crate::language::events::local(event)?
                    };
                    let payload_type=payload.ty.clone();
                    let old_event = resolver.locals.insert("event".into(), payload);
                    let parameters = resolver.parameters(action).unwrap().to_vec();
                    if parameters.len() != arguments.len() {
                        return Err(err(
                            if a.component { "COMPONENT" } else { "TYPE" },
                            "event/action arity mismatch",
                        ));
                    }
                    let mut args = vec![];
                    for (source, parameter) in arguments.iter().zip(&parameters) {
                        let value = resolver.expression(source)?;
                        if event != "activation" || arguments.len() != 1 || !matches!(&source.kind, ExprKind::Name(n) if n == "event") {
                            super::transfer::portable(resolver.program, &value.ty, source.span, "event capture")?;
                        }
                        if !crate::types::assignable(&value.ty, &parameter.ty) {
                            return Err(err(
                                if a.component { "COMPONENT" } else { "TYPE" },
                                "event argument type mismatch",
                            ));
                        }
                        args.push(value);
                    }
                    if let Some(old) = old_event {
                        resolver.locals.insert("event".into(), old);
                    } else {
                        resolver.locals.remove("event");
                    }
                    events.insert(
                        event.clone(),
                        crate::ir::Event {
                            activation: if event=="activation" { activation.clone() } else { None },
                            span: attr.span(),
                            policy: None,
                            action: action.clone(),
                            payload: payload_type,
                            arguments: args,
                        },
                    );
                }
            }
            Ok(()) })().map_err(|error| error.with_fallback_span(attr.span()))?;
        }
        for (name, policy) in policies {
            let Some(event) = events.get_mut(&name) else {
                return Err(err(
                    "UIX_EVENT_POLICY",
                    "event policy requires its matching on:event handler",
                ));
            };
            event.policy = Some(Box::new(policy));
        }
        if let Some(value) = binding.as_ref().map(|b| &b.value).or_else(|| {
            if events.contains_key("textkeydown") {
                dynamic.get("value")
            } else {
                None
            }
        }) && let Some(crate::values::Scalar::Text {
            max_utf8_bytes,
            max_utf16_units,
        }) = crate::values::scalar(resolver.program, &value.ty)
            && *max_utf8_bytes > crate::limits::text_bytes()
            && max_utf16_units.is_none_or(|n| n.saturating_mul(3) > crate::limits::text_bytes())
            && events.iter().any(|(name, event)| {
                ["input", "change", "focus", "blur", "textkeydown"].contains(&name.as_str())
                    && (name == "textkeydown" && event.policy.is_some()
                        || event
                            .arguments
                            .iter()
                            .chain(event.policy.iter().flat_map(|policy| policy.iter()))
                            .any(|arg| {
                                arg.dependencies.values().any(|d| {
                                    matches!(d.source, crate::ir::SourceRef::Interaction { .. })
                                })
                            }))
            })
        {
            return Err(err(
                "DOM_EVENT",
                "text-valued events carry ordinary text; capture the bound state for long-text control handlers",
            ));
        }
        (resolver.target.structure)(tag, attributes, !children.is_empty(), in_form)
            .map_err(|e| e.at_span(*span))?;
        if resolver.target.profile == crate::web::profile::Profile::Uix1 {
            crate::web::native::radio(binding.as_ref(), &dynamic)?;
            drag_attributes.extend(crate::web::native::attributes(
                tag,
                attributes,
                &mut resolver.view_work,
                &mut resolver.view_plans,
            )?);
        }
        let children = nodes(resolver, children, in_form || tag == "form")?;
        result.push(crate::ir::Node::Element {
            origins: n.origins().to_vec(),
            span: *span,
            attribute_spans: attributes
                .iter()
                .map(|attribute| (attribute.name(), attribute.span()))
                .collect(),
            tag: tag.clone(),
            attributes: attributes
                .iter()
                .filter_map(|a| {
                    if let Attribute::Static { name, value, .. } = a {
                        Some((name.clone(), value.clone()))
                    } else {
                        None
                    }
                })
                .chain(drag_attributes)
                .collect(),
            binding,
            events,
            dynamic,
            children,
        });
    }
    Ok(result)
}
