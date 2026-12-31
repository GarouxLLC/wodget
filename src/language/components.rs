//! Hygienic, bounded view composition. Components have no actor state or authority.
use crate::{Diagnostic, ast::*, ir};
use std::collections::{BTreeMap, BTreeSet};
fn err(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("COMPONENT", message, 1, 1)
}
type Substitutions = BTreeMap<String, Expr>;
pub(super) fn expression(e: &Expr, env: &Substitutions) -> Expr {
    let mut e = e.clone();
    use ExprKind::*;
    e.kind = match &e.kind {
        PairTransform {
            name,
            items,
            other,
            first,
            second,
            body,
        } => {
            let mut nested = env.clone();
            let mut alias = |name: &String| {
                let alias = format!("$sub{}_{}", e.span.symbol_key(), name);
                nested.insert(
                    name.clone(),
                    Expr {
                        type_arguments: vec![],
                        origins: vec![],
                        kind: Name(alias.clone()),
                        span: e.span,
                    },
                );
                alias
            };
            let first = alias(first);
            let second = alias(second);
            PairTransform {
                name: name.clone(),
                items: Box::new(expression(items, env)),
                other: other.as_ref().map(|e| Box::new(expression(e, env))),
                first,
                second,
                body: Box::new(expression(body, &nested)),
            }
        }
        Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            let mut nested = env.clone();
            let mut alias = |name: &String| {
                let alias = format!("$sub{}_{}", e.span.symbol_key(), name);
                nested.insert(
                    name.clone(),
                    Expr {
                        type_arguments: vec![],
                        origins: vec![],
                        kind: Name(alias.clone()),
                        span: e.span,
                    },
                );
                alias
            };
            let accumulator = alias(accumulator);
            let binding = alias(binding);
            Fold {
                items: Box::new(expression(items, env)),
                initial: Box::new(expression(initial, env)),
                accumulator,
                binding,
                body: Box::new(expression(body, &nested)),
            }
        }
        Transform {
            name,
            syntax_spans,
            items,
            binding,
            body,
        } => {
            let mut nested = env.clone();
            // A copy has no author-visible binder. Preserve the resolver's
            // implicit base across component substitution and nested copies.
            let alias = if name == "$with" {
                binding.clone()
            } else {
                format!("$sub{}_{}", e.span.symbol_key(), binding)
            };
            nested.insert(
                binding.clone(),
                Expr {
                    type_arguments: vec![],
                    origins: vec![],
                    kind: Name(alias.clone()),
                    span: e.span,
                },
            );
            Transform {
                name: name.clone(),
                syntax_spans: syntax_spans.clone(),
                items: Box::new(expression(items, env)),
                binding: alias,
                body: Box::new(expression(body, &nested)),
            }
        }
        Variant {
            union,
            variant,
            value,
        } => Variant {
            union: union.clone(),
            variant: variant.clone(),
            value: value.as_ref().map(|v| Box::new(expression(v, env))),
        },
        AssociatedCall {
            target,
            method,
            arguments,
        } => AssociatedCall {
            target: target.clone(),
            method: method.clone(),
            arguments: arguments.iter().map(|e| expression(e, env)).collect(),
        },
        Match { value, arms } => Match {
            value: Box::new(expression(value, env)),
            arms: arms
                .iter()
                .map(|arm| {
                    let mut nested = env.clone();
                    let binding = arm.binding.as_ref().map(|binding| {
                        let alias = format!("$sub{}_{}", e.span.symbol_key(), binding);
                        nested.insert(
                            binding.clone(),
                            Expr {
                                type_arguments: vec![],
                                origins: vec![],
                                kind: Name(alias.clone()),
                                span: e.span,
                            },
                        );
                        alias
                    });
                    MatchArm {
                        span: arm.span,
                        variant: arm.variant.clone(),
                        binding,
                        body: expression(&arm.body, &nested),
                    }
                })
                .collect(),
        },
        Name(n) => {
            return if let Some(value) = env.get(n) {
                let mut value = value.clone();
                value.origins.extend(e.origins);
                value.origins.push(super::source::Origin {
                    kind: super::source::OriginKind::Substitution,
                    span: e.span,
                });
                value
            } else {
                e
            };
        }
        Index(a, b) => Index(Box::new(expression(a, env)), Box::new(expression(b, env))),
        Binary(op, a, b) => Binary(
            *op,
            Box::new(expression(a, env)),
            Box::new(expression(b, env)),
        ),
        Unary(op, a) => Unary(*op, Box::new(expression(a, env))),
        If(a, b, c) => If(
            Box::new(expression(a, env)),
            Box::new(expression(b, env)),
            Box::new(expression(c, env)),
        ),
        Length(a) => Length(Box::new(expression(a, env))),
        Field(a, n) => Field(Box::new(expression(a, env)), n.clone()),
        Patch(n, fs) => Patch(
            n.clone(),
            fs.iter()
                .map(|(n, e)| (n.clone(), expression(e, env)))
                .collect(),
        ),
        Record(n, fs) => Record(
            n.clone(),
            fs.iter()
                .map(|(n, e)| (n.clone(), expression(e, env)))
                .collect(),
        ),
        List(es) => List(es.iter().map(|e| expression(e, env)).collect()),
        Call(n, es) => Call(n.clone(), es.iter().map(|e| expression(e, env)).collect()),
        x => x.clone(),
    };
    e
}
pub(crate) fn names(e: &Expr, out: &mut BTreeSet<String>) {
    use ExprKind::*;
    match &e.kind {
        PairTransform {
            items,
            other,
            first,
            second,
            body,
            ..
        } => {
            names(items, out);
            if let Some(other) = other {
                names(other, out);
            }
            let mut nested = BTreeSet::new();
            names(body, &mut nested);
            nested.remove(first);
            nested.remove(second);
            out.extend(nested);
        }
        Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            names(items, out);
            names(initial, out);
            let mut nested = BTreeSet::new();
            names(body, &mut nested);
            nested.remove(accumulator);
            nested.remove(binding);
            out.extend(nested);
        }
        Transform {
            items,
            binding,
            body,
            ..
        } => {
            names(items, out);
            let mut nested = BTreeSet::new();
            names(body, &mut nested);
            nested.remove(binding);
            out.extend(nested);
        }
        Variant { value, .. } => {
            if let Some(e) = value {
                names(e, out);
            }
        }
        AssociatedCall { arguments, .. } => {
            for e in arguments {
                names(e, out);
            }
        }
        Match { value, arms } => {
            names(value, out);
            for arm in arms {
                let mut bound = BTreeSet::new();
                names(&arm.body, &mut bound);
                if let Some(n) = &arm.binding {
                    bound.remove(n);
                }
                out.extend(bound);
            }
        }
        Name(n) => {
            out.insert(n.clone());
        }
        Data(a, _) => {
            out.insert(a.clone());
        }
        Binary(_, a, b) | Index(a, b) => {
            names(a, out);
            names(b, out);
        }
        Unary(_, a) | Length(a) | Field(a, _) => names(a, out),
        If(a, b, c) => {
            names(a, out);
            names(b, out);
            names(c, out);
        }
        Record(_, fs) | Patch(_, fs) => {
            for (_, e) in fs {
                names(e, out)
            }
        }
        List(es) | Call(_, es) => {
            for e in es {
                names(e, out)
            }
        }
        Literal(_) => (),
    }
}
fn lexical(
    ns: &[Node],
    allowed: &BTreeSet<String>,
    events: &BTreeMap<String, usize>,
    slots: &BTreeMap<String, Slot>,
) -> Result<(), Diagnostic> {
    let check = |e: &Expr, interaction: bool| -> Result<(), Diagnostic> {
        let mut found = BTreeSet::new();
        names(e, &mut found);
        for n in found {
            if !allowed.contains(&n) && !(interaction && n == "event") {
                return Err(Diagnostic::new(
                    "COMPONENT",
                    format!("component cannot capture actor name {n}; declare a prop"),
                    e.span.line,
                    e.span.column,
                )
                .at_span(e.span));
            }
        }
        Ok(())
    };
    for n in ns {
        match n {
            Node::Outlet { .. } => {
                return Err(err("outlets are created only during specialization"));
            }
            Node::Text { value } => check(value, false)?,
            Node::If {
                condition, yes, no, ..
            } => {
                check(condition, false)?;
                lexical(yes, allowed, events, slots)?;
                lexical(no, allowed, events, slots)?;
            }
            Node::Each {
                items,
                name,
                key,
                children,
                ..
            } => {
                check(items, false)?;
                if allowed.contains(name) || name == "event" {
                    return Err(err("each alias shadows component prop"));
                }
                let mut nested = allowed.clone();
                nested.insert(name.clone());
                let mut found = BTreeSet::new();
                names(key, &mut found);
                if !found.is_subset(&nested) {
                    return Err(err("unbound component key"));
                }
                lexical(children, &nested, events, slots)?;
            }
            Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "slot" {
                    let name = crate::check::static_attr(attributes, "name").unwrap_or("children");
                    let slot = slots.get(name).ok_or_else(|| err("unknown slot"))?;
                    for (_, value) in super::slots::arguments(slot, attributes)? {
                        check(&value, false)?;
                    }
                    let mut allowed = allowed.clone();
                    allowed.extend(slot.parameters.iter().map(|p| p.name.clone()));
                    lexical(children, &allowed, events, slots)?;
                    continue;
                }
                if tag == "fill" {
                    let mut allowed = allowed.clone();
                    for attr in attributes {
                        if let Attribute::Static { name, value, .. } = attr
                            && name.starts_with("let:")
                            && !allowed.insert(value.clone())
                        {
                            return Err(super::slots::error(
                                "fill local cannot shadow a caller member",
                            ));
                        }
                    }
                    lexical(children, &allowed, events, slots)?;
                    continue;
                }
                for a in attributes {
                    match a {
                        Attribute::Dynamic { name, value, .. } => {
                            check(value, name.starts_with("event:"))?
                        }
                        Attribute::Event {
                            action, arguments, ..
                        } => {
                            if !events.contains_key(action) {
                                return Err(err("component events must target a declared output"));
                            }
                            if arguments.len() != events[action] {
                                return Err(err("component outputs carry exactly one typed value"));
                            }
                            for e in arguments {
                                check(e, true)?;
                            }
                        }
                        Attribute::Bind { .. } => {
                            return Err(err(
                                "component props are read-only; use value and on:input",
                            ));
                        }
                        _ => (),
                    }
                }
                lexical(children, allowed, events, slots)?;
            }
        }
    }
    Ok(())
}
pub(crate) fn validate(p: &Program) -> Result<(), Diagnostic> {
    let mut found = BTreeSet::new();
    for c in &p.components {
        (|| -> Result<(), Diagnostic> {
        if !c.defaults.is_empty() && !p.native_profile {
            return Err(crate::check::err(
                "UIX_PROFILE",
                "component defaults require --target-profile=web-uix-1",
            ));
        }
        if super::slots::extended(c) && !p.native_profile {
            return Err(crate::check::err(
                "UIX_PROFILE",
                "typed, required and fallback slots require --target-profile=web-uix-1",
            ));
        }
        if !c
            .name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase())
            || !found.insert(&c.name)
        {
            return Err(err("component names must be unique and start uppercase"));
        }
        // Asset names have already been resolved in their defining module. They
        // are immutable globals, never captures of the actor using this component.
        let mut props: BTreeSet<_> = p.assets.iter().map(|asset| asset.name.clone()).collect();
        if super::outputs::extended(c) && !p.native_profile {
            return Err(crate::check::err(
                "UIX_PROFILE",
                "optional outputs and emit require --target-profile=web-uix-1",
            ));
        }
        let mut events = BTreeMap::new();
        let mut slots = BTreeMap::new();
        for prop in &c.props {
            if let Some(default) = c.defaults.get(&prop.name) {
                let mut used = BTreeSet::new();
                names(default, &mut used);
                if !used.is_subset(&props) {
                    return Err(Diagnostic::new(
                        "UIX_PROP_DEFAULT",
                        "a prop default may reference only earlier props, immutable assets and pure functions; move the dependency earlier or supply the prop explicitly",
                        default.span.line,

                        default.span.column,

                        ).at_span(default.span));
                }
            }
            if prop.name == "event" || !props.insert(prop.name.clone()) {
                return Err(err("duplicate/reserved prop"));
            }
        }
        for event in &c.events {
            if events.insert(event.name.clone(), 1).is_some() {
                return Err(err("duplicate output"));
            }
        }
        for slot in &c.slots {
            if slots.insert(slot.name.clone(), slot.clone()).is_some() {
                return Err(err("duplicate slot"));
            }
            let mut names = BTreeSet::new();
            for p in &slot.parameters {
                if p.name == "event" || !names.insert(&p.name) {
                    return Err(super::slots::error("duplicate/reserved slot parameter"));
                }
            }
        }
        for state in &c.state {
            if state.field.name == "event" || !props.insert(state.field.name.clone()) {
                return Err(err("duplicate component member"));
            }
            if !crate::types::value_matches(p, &state.field.initial, &state.field.ty, 0) {
                return Err(err("invalid component state initializer"));
            }
        }
        for reference in &c.references {
            if reference.name == "event" || !props.insert(reference.name.clone()) {
                return Err(err("duplicate/reserved component reference"));
            }
        }
        fn body(
            c: &Component,
            ns: &[Statement],
            allowed: &BTreeSet<String>,
        ) -> Result<(), Diagnostic> {
            let check = |e: &Expr| {
                let mut found = BTreeSet::new();
                names(e, &mut found);
                if found.is_subset(allowed) {
                    Ok(())
                } else {
                    Err(err("component action captures an undeclared value"))
                }
            };
            for s in ns {
                match s {
                    Statement::Emit {
                        event, argument, ..
                    } => {
                        if !c.events.iter().any(|e| e.name == *event) {
                            return Err(super::outputs::error(
                                "emit must name a declared component output",
                            ));
                        }
                        check(argument)?;
                    }
                    Statement::Update {
                        path,
                        binding,
                        value,
                        ..
                    } => {
                        if !c.state.iter().any(|s| s.field.name == path[0]) {
                            return Err(err("component actions write their own state only"));
                        }
                        if binding == "event"
                            || allowed.contains(binding)
                            || c.actions.iter().any(|a| a.name == *binding)
                        {
                            return Err(err("update binding shadows a component member"));
                        }
                        let mut found = BTreeSet::new();
                        names(value, &mut found);
                        found.remove(binding);
                        if !found.is_subset(allowed) {
                            return Err(err("component action captures an undeclared value"));
                        }
                    }
                    Statement::Set { path, value, .. } => {
                        if !c.state.iter().any(|s| s.field.name == path[0]) {
                            return Err(err("component actions write their own state only"));
                        }
                        check(value)?;
                    }
                    Statement::If {
                        condition, yes, no, ..
                    } => {
                        check(condition)?;
                        body(c, yes, allowed)?;
                        body(c, no, allowed)?;
                    }
                    Statement::For {
                        binding,
                        items,
                        body: nested,
                        ..
                    } => {
                        check(items)?;
                        let mut allowed = allowed.clone();
                        if binding == "event" || !allowed.insert(binding.clone()) {
                            return Err(err("iteration binding shadows a component member"));
                        }
                        body(c, nested, &allowed)?;
                    }
                    Statement::Match { value, arms, .. } => {
                        check(value)?;
                        for arm in arms {
                            let mut allowed = allowed.clone();
                            if let Some(binding) = &arm.binding
                                && (binding == "event" || !allowed.insert(binding.clone()))
                            {
                                return Err(err("match binding shadows a component member"));
                            }
                            body(c, &arm.body, &allowed)?;
                        }
                    }
                    _ => {
                        return Err(err(
                            "component actions cannot acquire effects; emit an output to an actor",
                        ));
                    }
                }
            }
            Ok(())
        }
        for action in &c.actions {
            if events
                .insert(action.name.clone(), action.parameters.len())
                .is_some()
                || props.contains(&action.name)
            {
                return Err(err("duplicate component member"));
            }
            if action.lifetime != Lifetime::Scope {
                return Err(err("component actions belong to their instance scope"));
            }
            let mut allowed = props.clone();
            for parameter in &action.parameters {
                if !allowed.insert(parameter.name.clone()) {
                    return Err(err("component action parameter shadows a member"));
                }
            }
            body(c, &action.body, &allowed)?;
        }
        lexical(&c.view, &props, &events, &slots)?;
        Ok(())
        })().map_err(|e| e.with_fallback_span(c.span))?;
    }
    fn visit(
        p: &Program,
        name: &str,
        path: &mut Vec<String>,
        heights: &mut BTreeMap<String, usize>,
    ) -> Result<usize, Diagnostic> {
        if path.iter().any(|n| n == name) || path.len() >= crate::limits::component_depth() {
            return Err(err("recursive/deep component composition"));
        }
        if let Some(&height) = heights.get(name) {
            if path.len() + height > crate::limits::component_depth() {
                return Err(err("recursive/deep component composition"));
            }
            return Ok(height);
        }
        let c = p
            .components
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| err(format!("unknown component {name}")))?;
        path.push(name.into());
        let mut height = 1;
        let mut pending: Vec<_> = c.view.iter().collect();
        while let Some(n) = pending.pop() {
            match n {
                Node::Element { tag, children, .. } => {
                    if tag.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                        height = height.max(1 + visit(p, tag, path, heights)?);
                    }
                    pending.extend(children);
                }
                Node::Each { children, .. } => pending.extend(children),
                Node::If { yes, no, .. } => {
                    pending.extend(yes);
                    pending.extend(no);
                }
                _ => (),
            }
        }
        path.pop();
        heights.insert(name.into(), height);
        Ok(height)
    }
    let mut heights = BTreeMap::new();
    for c in &p.components {
        visit(p, &c.name, &mut vec![], &mut heights)?;
    }
    Ok(())
}
pub(crate) struct Instance {
    pub nodes: Vec<Node>,
    pub reference_aliases: Vec<ir::ReferenceAlias>,
}
pub(crate) fn instantiate(
    r: &mut ir::Resolver<'_>,
    name: &str,
    site: Span,
    origins: &[super::source::Origin],
    attrs: &[Attribute],
    children: &[Node],
) -> Result<Instance, Diagnostic> {
    let c = r
        .program
        .components
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| err(format!("unknown component {name}")))?;
    if r.component_count >= crate::limits::component_instances() {
        return Err(err("component expansion exceeds 512 instances"));
    }
    r.component_count += 1;
    super::slots::charge(&c.view, &mut r.composition_work)?;
    super::slots::charge(children, &mut r.composition_work)?;
    let mut component = c.clone();
    let mut chain = origins.to_vec();
    chain.push(super::source::Origin {
        kind: super::source::OriginKind::ComponentUse,
        span: site,
    });
    let mut expansion = super::source::Expansion::new(chain, &mut r.composition_origin_work);
    super::source_visit::component_spans(&mut component, &mut expansion);
    expansion.finish(site)?;
    let c = &component;
    let instance = ir::UseId(r.component_count);
    // Charge reference specialization before copying declarations into the actor.
    for reference in &c.references {
        let key_bytes = match &reference.key {
            Some(Type::Record(name)) => name.len(),
            _ => 0,
        };
        r.composition_work = r
            .composition_work
            .saturating_add(1 + reference.name.len().div_ceil(64) + key_bytes.div_ceil(64));
        if r.composition_work > crate::limits::composition_work() {
            return Err(err(
                "reference specialization exceeds the shared composition budget",
            ));
        }
    }
    let reference_names: BTreeMap<_, _> = c
        .references
        .iter()
        .enumerate()
        .map(|(index, reference)| {
            let alias = format!("$c{}_ref_{}", instance.0, reference.name);
            r.scoped_references
                .insert(alias.clone(), (instance, index, reference.clone()));
            (reference.name.clone(), alias)
        })
        .collect();
    let state_names: BTreeMap<_, _> = c
        .state
        .iter()
        .map(|s| {
            (
                s.field.name.clone(),
                format!("$c{}_{}", instance.0, s.field.name),
            )
        })
        .collect();
    for state in &c.state {
        let mut state = state.clone();
        state.field.name = state_names[&state.field.name].clone();
        r.scoped_states
            .insert(state.field.name.clone(), (instance, state));
    }
    let mut prop_fmt_ctx = super::resolver::PropFmtCtx::new(r.program, r.fn_info);
    let mut prop_fmt_frame = None;
    let mut prop_formats = |name: &str, work: &mut usize| -> Result<bool, Diagnostic> {
        let frame = *prop_fmt_frame.get_or_insert_with(|| {
            prop_fmt_ctx.intern_fills(&super::slots::select_fills(children), 0, c, attrs)
        });
        let formats = prop_fmt_ctx.component_prop(c, name, frame);
        prop_fmt_ctx.account(work)?;
        Ok(formats)
    };
    let mut env = Substitutions::new();
    let mut reference_aliases = vec![];
    let mut handlers = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for attr in attrs {
        if !seen.insert(attr.name()) {
            return Err(err("duplicate component attribute"));
        }
        match attr {
            Attribute::Dynamic { name, value, .. } if name.starts_with("ref:") => {
                let exported_name = &name[4..];
                let reference = c.references.iter().find(|d| d.name == exported_name);
                let Some(reference) = reference
                    .filter(|d| c.exported_references.contains(exported_name) && d.key.is_none())
                else {
                    return Err(Diagnostic::new(
                        "REFERENCE_EXPORT",
                        "ref binding must name an exported single reference slot",
                        value.span.line,
                        value.span.column,
                    )
                    .at_span(value.span));
                };
                let consumer = r.expression(value)?;
                if !matches!(&consumer.ty, Type::ElementRef(kind) if reference.kind.admits(*kind)) {
                    return Err(Diagnostic::new(
                        "REFERENCE_EXPORT",
                        "exported reference kind must fit the caller's reference slot",
                        value.span.line,
                        value.span.column,
                    )
                    .at_span(value.span));
                }
                let exported = r.expression(&Expr {
                    type_arguments: vec![],
                    origins: vec![],
                    kind: ExprKind::Name(reference_names[exported_name].clone()),
                    span: value.span,
                })?;
                reference_aliases.push(ir::ReferenceAlias { consumer, exported });
            }
            Attribute::Dynamic { name, value, .. } => {
                let prop = c
                    .props
                    .iter()
                    .find(|p| p.name == *name)
                    .ok_or_else(|| err(format!("unknown prop {name}")))?;
                let prop_fmt = prop_formats(&prop.name, &mut r.composition_work)?;
                if prop_fmt {
                    r.in_formatting_context += 1;
                }
                let resolved = r.expression_expected(value, &prop.ty);
                if prop_fmt {
                    r.in_formatting_context -= 1;
                }
                let mut typed = resolved?;
                if !crate::types::assignable(&typed.ty, &prop.ty) {
                    return Err(err(format!("prop {name} has wrong type")));
                }
                // Substitute a hygienic typed binding, not the narrower source
                // expression. Values/dependencies remain those of the caller.
                typed.ty = prop.ty.clone();
                let alias = format!("$c{}_value_{}", instance.0, name);
                r.locals.insert(alias.clone(), typed);
                env.insert(
                    name.clone(),
                    Expr {
                        type_arguments: vec![],
                        origins: vec![],
                        kind: ExprKind::Name(alias),
                        span: value.span,
                    },
                );
            }
            Attribute::Static { name, value, .. } => {
                let prop = c
                    .props
                    .iter()
                    .find(|p| p.name == *name)
                    .ok_or_else(|| err(format!("unknown prop {name}")))?;
                if !crate::types::assignable(&Type::Text, &prop.ty) {
                    return Err(err("quoted props are text; use braces for other types"));
                }
                let mut typed = r.expression(&Expr {
                    type_arguments: vec![],
                    origins: vec![],
                    kind: ExprKind::Literal(Value::Text(value.clone())),
                    span: attr.span(),
                })?;
                typed.ty = prop.ty.clone();
                let alias = format!("$c{}_value_{}", instance.0, name);
                r.locals.insert(alias.clone(), typed);
                env.insert(
                    name.clone(),
                    Expr {
                        type_arguments: vec![],
                        origins: vec![],
                        kind: ExprKind::Name(alias),
                        span: attr.span(),
                    },
                );
            }
            Attribute::Event {
                event,
                action,
                arguments,
                ..
            } => {
                if !c.events.iter().any(|e| e.name == *event) {
                    return Err(err("unknown component output"));
                }
                handlers.insert(event.clone(), (action.clone(), arguments.clone()));
            }
            _ => return Err(err("component attributes must be props or output handlers")),
        }
    }
    for prop in &c.props {
        if env.contains_key(&prop.name) {
            continue;
        }
        let default = c
            .defaults
            .get(&prop.name)
            .ok_or_else(|| err(format!("missing required prop {} on {name}", prop.name)))?;
        let value = expression(default, &env);
        let prop_fmt = prop_formats(&prop.name, &mut r.composition_work)?;
        if prop_fmt {
            r.in_formatting_context += 1;
        }
        let resolved = r.expression_expected(&value, &prop.ty);
        if prop_fmt {
            r.in_formatting_context -= 1;
        }
        let mut typed = resolved?;
        let mut referenced = BTreeSet::new();
        names(default, &mut referenced);
        for name in referenced {
            if let Some(value) = env.get(&name) {
                let reference = r.expression(value)?;
                r.retain_dependencies(&mut typed, &reference)?;
            }
        }
        if !crate::types::assignable(&typed.ty, &prop.ty) {
            return Err(Diagnostic::new(
                "UIX_PROP_DEFAULT",
                format!(
                    "default for {name}.{} has wrong type; supply a value assignable to the declared prop type",
                    prop.name
                ),
                default.span.line,

                default.span.column,

                ).at_span(default.span));
        }
        typed.ty = prop.ty.clone();
        let alias = format!("$c{}_value_{}", instance.0, prop.name);
        r.locals.insert(alias.clone(), typed);
        env.insert(
            prop.name.clone(),
            Expr {
                type_arguments: vec![],
                origins: vec![],
                kind: ExprKind::Name(alias),
                span: default.span,
            },
        );
    }
    if c.events
        .iter()
        .any(|e| !handlers.contains_key(&e.name) && !c.optional_events.contains(&e.name))
    {
        return Err(err("missing required output handler"));
    }
    for output in &c.events {
        let Some((target, args)) = handlers.get(&output.name) else {
            continue;
        };
        let parameters = r
            .parameters(target)
            .map(<[_]>::to_vec)
            .ok_or_else(|| err("unknown component output handler"))?;
        if args.len() != parameters.len() {
            return Err(err("output handler arity mismatch"));
        }
        let old = r.locals.insert(
            "event".into(),
            crate::actions::local(
                "event",
                output.ty.clone(),
                "component".into(),
                Span::default(),
            ),
        );
        for (e, p) in args.iter().zip(&parameters) {
            let e = r.expression(e)?;
            if !crate::types::assignable(&e.ty, &p.ty) {
                return Err(err("output handler argument type mismatch"));
            }
        }
        if let Some(old) = old {
            r.locals.insert("event".into(), old);
        } else {
            r.locals.remove("event");
        }
    }
    let mut fills = BTreeMap::new();
    let mut defaults = vec![];
    for n in children {
        if let Node::Element {
            tag,
            attributes,
            children,
            ..
        } = n
            && tag == "fill"
        {
            let slot = crate::check::static_attr(attributes, "name")
                .ok_or_else(|| err("fill requires a name"))?;
            let declaration = c
                .slots
                .iter()
                .find(|s| s.name == slot)
                .ok_or_else(|| super::slots::error("unknown slot fill"))?;
            let fill = super::slots::fill(declaration, n.span(), attributes, children)
                .map_err(|error| error.with_fallback_span(n.span()))?;
            for name in fill.bindings.values() {
                if r.locals.contains_key(name)
                    || r.reference_named(name)
                    || r.actor.state.iter().any(|s| &s.field.name == name)
                    || r.actor.derived.iter().any(|d| &d.name == name)
                    || r.actor.resources.iter().any(|d| &d.name == name)
                    || r.actor.actions.iter().any(|a| &a.name == name)
                    || r.program.data.iter().any(|d| &d.name == name)
                {
                    return Err(super::slots::error(
                        "fill local cannot shadow a caller member",
                    ));
                }
            }
            if fills.insert(slot.into(), fill).is_some() {
                return Err(err("duplicate/invalid fill"));
            }
        } else {
            defaults.push(n.clone());
        }
    }
    if !defaults.is_empty()
        && fills
            .insert(
                "children".into(),
                super::slots::Fill {
                    span: site,
                    bindings: BTreeMap::new(),
                    body: defaults,
                },
            )
            .is_some()
    {
        return Err(err("duplicate default slot"));
    }
    for fill in fills.values_mut() {
        let mut chain = origins.to_vec();
        chain.push(super::source::Origin {
            kind: super::source::OriginKind::ComponentUse,
            span: site,
        });
        chain.push(super::source::Origin {
            kind: super::source::OriginKind::SlotFill,
            span: fill.span,
        });
        let mut expansion = super::source::Expansion::new(chain, &mut r.composition_origin_work);
        super::source_visit::nodes(&mut fill.body, &mut expansion);
        expansion.finish(fill.span)?;
    }
    if fills.keys().any(|n| !c.slots.iter().any(|s| &s.name == n)) {
        return Err(err("unknown slot"));
    }
    if c.slots
        .iter()
        .any(|s| s.required && !fills.contains_key(&s.name))
    {
        return Err(super::slots::error("missing required slot fill"));
    }
    super::slots::charge_fills(&c.view, &fills, &mut r.composition_work)?;
    let scope_name = format!("$scope{}", instance.0);
    let mut scope_value =
        crate::actions::local(&scope_name, Type::Text, String::new(), Span::default());
    scope_value.dependencies.clear();
    r.locals.insert(scope_name.clone(), scope_value);
    let mut local_actions = BTreeMap::new();
    fn name_expr(name: &str) -> Expr {
        Expr {
            type_arguments: vec![],
            origins: vec![],
            kind: ExprKind::Name(name.into()),
            span: Span::default(),
        }
    }
    fn statements(
        body: &[Statement],
        env: &Substitutions,
        outputs: &super::outputs::Bindings,
    ) -> Vec<Statement> {
        body.iter()
            .map(|s| match s {
                Statement::Emit {
                    event, argument, ..
                } => {
                    let (ty, handler) = &outputs[event];
                    Statement::Deliver {
                        span: s.span(),
                        target: handler.as_ref().map(|(name, _)| name.clone()),
                        ty: ty.clone(),
                        argument: expression(argument, env),
                        arguments: handler
                            .as_ref()
                            .map(|(_, args)| args.clone())
                            .unwrap_or_default(),
                    }
                }
                Statement::Update {
                    path,
                    binding,
                    value,
                    ..
                } => {
                    let mut path = path.clone();
                    if let ExprKind::Name(n) = &env[&path[0]].kind {
                        path[0] = n.clone();
                    }
                    let mut env = env.clone();
                    let alias = format!("$update{}_{}", value.span.symbol_key(), binding);
                    env.insert(binding.clone(), name_expr(&alias));
                    Statement::Update {
                        span: s.span(),
                        path,
                        binding: alias,
                        value: expression(value, &env),
                    }
                }
                Statement::Set { path, value, .. } => {
                    let mut path = path.clone();
                    if let ExprKind::Name(n) = &env[&path[0]].kind {
                        path[0] = n.clone();
                    }
                    Statement::Set {
                        span: s.span(),
                        path,
                        value: expression(value, env),
                    }
                }
                Statement::If {
                    condition, yes, no, ..
                } => Statement::If {
                    span: s.span(),
                    condition: expression(condition, env),
                    yes: statements(yes, env, outputs),
                    no: statements(no, env, outputs),
                },
                Statement::For {
                    binding,
                    items,
                    limit,
                    body,
                    ..
                } => {
                    let mut inner = env.clone();
                    let alias = format!("$for{}_{}", items.span.symbol_key(), binding);
                    inner.insert(binding.clone(), name_expr(&alias));
                    Statement::For {
                        span: s.span(),
                        binding: alias,
                        items: expression(items, env),
                        limit: *limit,
                        body: statements(body, &inner, outputs),
                    }
                }
                Statement::Match { value, arms, .. } => Statement::Match {
                    span: s.span(),
                    value: expression(value, env),
                    arms: arms
                        .iter()
                        .map(|arm| {
                            let mut nested = env.clone();
                            let binding = arm.binding.as_ref().map(|binding| {
                                let alias =
                                    format!("$match{}_{}", value.span.symbol_key(), binding);
                                nested.insert(binding.clone(), name_expr(&alias));
                                alias
                            });
                            StatementArm {
                                span: arm.span,
                                variant: arm.variant.clone(),
                                binding,
                                body: statements(&arm.body, &nested, outputs),
                            }
                        })
                        .collect(),
                },
                _ => unreachable!("validated pure component action"),
            })
            .collect()
    }
    for action in &c.actions {
        let mut mapping: Substitutions = state_names
            .iter()
            .chain(reference_names.iter())
            .map(|(a, b)| (a.clone(), name_expr(b)))
            .collect();
        let mut parameters = vec![Parameter {
            span: Default::default(),
            name: scope_name.clone(),
            ty: Type::Text,
        }];
        let mut prefix = vec![name_expr(&scope_name)];
        for prop in &c.props {
            let name = format!("$c{}_prop_{}", instance.0, prop.name);
            r.expression(&env[&prop.name])?;
            parameters.push(Parameter {
                span: Default::default(),
                name: name.clone(),
                ty: prop.ty.clone(),
            });
            mapping.insert(prop.name.clone(), name_expr(&name));
            prefix.push(env[&prop.name].clone());
        }
        let captures = if super::outputs::emits(&action.body) {
            super::outputs::charge(action, &handlers, &mut r.composition_work)?;
            super::outputs::capture_handlers(r, &handlers, instance, &mut parameters, &mut prefix)?
        } else {
            BTreeMap::new()
        };
        let outputs = if super::outputs::emits(&action.body) {
            c.events
                .iter()
                .map(|e| {
                    let handler = handlers.get(&e.name).map(|(target, args)| {
                        (
                            target.clone(),
                            args.iter().map(|e| expression(e, &captures)).collect(),
                        )
                    });
                    (e.name.clone(), (e.ty.clone(), handler))
                })
                .collect()
        } else {
            BTreeMap::new()
        };
        for param in &action.parameters {
            let name = format!("$c{}_arg_{}", instance.0, param.name);
            let mut p = param.clone();
            p.name = name.clone();
            parameters.push(p);
            mapping.insert(param.name.clone(), name_expr(&name));
        }
        let name = format!("$c{}_{}", instance.0, action.name);
        let declaration = Action {
            origins: action.origins.clone(),
            span: action.span,
            name: name.clone(),
            parameters,
            body: statements(&action.body, &mapping, &outputs),
            concurrency: action.concurrency,
            lifetime: action.lifetime,
        };
        let saved = r.locals.clone();
        let mut checked = crate::actions::compile(r, &declaration)?;
        r.locals = saved;
        checked.scope = Some(instance);
        r.component_actions.push(checked);
        r.scoped_declarations.insert(name.clone(), declaration);
        local_actions.insert(action.name.clone(), (name, prefix));
    }
    for output in &c.events {
        if handlers.contains_key(&output.name) {
            continue;
        }
        let name = format!("$c{}_discard_{}", instance.0, output.name);
        let declaration = Action {
            origins: vec![super::source::Origin {
                kind: super::source::OriginKind::Generated,
                span: site,
            }],
            span: Default::default(),
            name: name.clone(),
            parameters: vec![
                Parameter {
                    span: Default::default(),
                    name: scope_name.clone(),
                    ty: Type::Text,
                },
                Parameter {
                    span: Default::default(),
                    name: "$payload".into(),
                    ty: output.ty.clone(),
                },
            ],
            body: vec![],
            concurrency: Concurrency::Drop,
            lifetime: Lifetime::Scope,
        };
        let saved = r.locals.clone();
        let mut checked = crate::actions::compile(r, &declaration)?;
        r.locals = saved;
        checked.scope = Some(instance);
        r.component_actions.push(checked);
        r.scoped_declarations.insert(name.clone(), declaration);
        local_actions.insert(output.name.clone(), (name, vec![name_expr(&scope_name)]));
    }
    for (name, hidden) in state_names.iter().chain(reference_names.iter()) {
        env.insert(name.clone(), name_expr(hidden));
    }
    fn rewrite(
        ns: &[Node],
        env: &Substitutions,
        handlers: &BTreeMap<String, (String, Vec<Expr>)>,
        fills: &BTreeMap<String, super::slots::Fill>,
        slots: &[Slot],
        context: (usize, bool),
        local_actions: &BTreeMap<String, (String, Vec<Expr>)>,
    ) -> Vec<Node> {
        let (serial, isolated) = context;
        let mut out = vec![];
        for n in ns {
            out.push(match n {
                Node::Outlet { .. } => unreachable!("outlet nodes are created below"),
                Node::Text { value } => Node::Text {
                    value: expression(value, env),
                },
                Node::If {
                    condition, yes, no, ..
                } => Node::If {
                    span: n.span(),
                    origins: n.origins().to_vec(),
                    condition: expression(condition, env),
                    yes: rewrite(yes, env, handlers, fills, slots, context, local_actions),
                    no: rewrite(no, env, handlers, fills, slots, context, local_actions),
                },
                Node::Each {
                    items,
                    name,
                    key,
                    children,
                    ..
                } => {
                    let alias = format!("$c{serial}_{name}");
                    let mut nested = env.clone();
                    nested.insert(
                        name.clone(),
                        Expr {
                            type_arguments: vec![],
                            origins: vec![],
                            kind: ExprKind::Name(alias.clone()),
                            span: items.span,
                        },
                    );
                    Node::Each {
                        span: n.span(),
                        origins: n.origins().to_vec(),
                        items: expression(items, env),
                        name: alias,
                        key: expression(key, &nested),
                        children: rewrite(
                            children,
                            &nested,
                            handlers,
                            fills,
                            slots,
                            context,
                            local_actions,
                        ),
                    }
                }
                Node::Element {
                    span,
                    tag,
                    attributes,
                    children,
                    ..
                } => {
                    if tag == "slot" {
                        let name =
                            crate::check::static_attr(attributes, "name").unwrap_or("children");
                        let slot = slots
                            .iter()
                            .find(|s| s.name == name)
                            .expect("checked slot declaration");
                        let mut fallback = env.clone();
                        let mut args = BTreeMap::new();
                        let bindings = super::slots::arguments(slot, attributes)
                            .expect("checked slot arguments")
                            .into_iter()
                            .map(|(mut p, e)| {
                                let alias =
                                    format!("$slot{serial}_{}_{}", span.symbol_key(), p.name);
                                let value = Expr {
                                    type_arguments: vec![],
                                    origins: vec![],
                                    kind: ExprKind::Name(alias.clone()),
                                    span: *span,
                                };
                                fallback.insert(p.name.clone(), value.clone());
                                args.insert(p.name.clone(), value);
                                p.name = alias;
                                (p, expression(&e, env))
                            })
                            .collect();
                        let body = if let Some(fill) = fills.get(name) {
                            let env = fill
                                .bindings
                                .iter()
                                .map(|(p, local)| (local.clone(), args[p].clone()))
                                .collect();
                            super::slots::substitute(&fill.body, &env)
                        } else {
                            rewrite(
                                children,
                                &fallback,
                                handlers,
                                fills,
                                slots,
                                context,
                                local_actions,
                            )
                        };
                        out.push(Node::Outlet {
                            span: n.span(),
                            origins: n.origins().to_vec(),
                            isolated,
                            bindings,
                            children: body,
                        });
                        continue;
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
                            } => {
                                if let Some((target, prefix)) = local_actions.get(action) {
                                    let mut args = prefix.clone();
                                    args.extend(arguments.iter().map(|e| expression(e, env)));
                                    return Attribute::Event {
                                        span: a.span(),
                                        event: event.clone(),
                                        action: target.clone(),
                                        arguments: args,
                                    };
                                }
                                let (target, args) = &handlers[action];
                                let payload = expression(&arguments[0], env);
                                let subst = BTreeMap::from([("event".into(), payload)]);
                                Attribute::Event {
                                    span: a.span(),
                                    event: event.clone(),
                                    action: target.clone(),
                                    arguments: args.iter().map(|e| expression(e, &subst)).collect(),
                                }
                            }
                            a => a.clone(),
                        })
                        .collect();
                    Node::Element {
                        origins: n.origins().to_vec(),
                        span: *span,
                        tag: tag.clone(),
                        attributes,
                        children: rewrite(
                            children,
                            env,
                            handlers,
                            fills,
                            slots,
                            context,
                            local_actions,
                        ),
                    }
                }
            });
        }
        out
    }
    Ok(Instance {
        nodes: rewrite(
            &c.view,
            &env,
            &handlers,
            &fills,
            &c.slots,
            (instance.0, r.program.native_profile),
            &local_actions,
        ),
        reference_aliases,
    })
}

#[cfg(test)]
pub(crate) fn check_templates(
    p: &Program,
    policy: &super::authority::Authority<'_>,
    target: &'static super::target::Target,
    work: &mut super::resolver::WorkBudget,
) -> Result<Vec<ir::Component>, Diagnostic> {
    check_templates_with_warnings(
        p,
        policy,
        target,
        None,
        None,
        None,
        None,
        work,
        &mut vec![],
        &mut false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn check_templates_with_warnings(
    p: &Program,
    policy: &super::authority::Authority<'_>,
    target: &'static super::target::Target,
    live_shared_functions: Option<
        &BTreeMap<String, std::sync::Arc<super::resolver::SharedFunction>>,
    >,
    compile_shared_functions: Option<
        &BTreeMap<String, std::sync::Arc<super::resolver::SharedFunction>>,
    >,
    live_plan: Option<&super::check::LiveSharedPlan>,
    fn_info: Option<&super::resolver::ProgramFunctionInfo>,
    work: &mut super::resolver::WorkBudget,
    warnings: &mut Vec<Diagnostic>,
    has_default_match: &mut bool,
) -> Result<Vec<ir::Component>, Diagnostic> {
    let mut definitions = vec![];
    for (id, c) in p.components.iter().enumerate() {
        let mut r = ir::Resolver::in_environment(
            p,
            super::environment::Environment::component(c),
            policy,
            target,
        )?;
        r.composition_work = live_plan.map_or(0, |plan| plan.component_work[id]);
        let is_live = live_plan.is_none_or(|plan| plan.live_components.contains(&id));
        let is_replaced_fallback_only =
            is_live && live_plan.is_some_and(|plan| !plan.active_components.contains(&id));
        let shared_for_component = if is_live {
            live_shared_functions
        } else {
            compile_shared_functions.or(live_shared_functions)
        };
        if let Some(shared) = shared_for_component {
            r = r.with_shared_functions(shared);
        }
        if let Some(compile_shared) = compile_shared_functions {
            r = r.with_compile_shared_functions(compile_shared);
            if is_replaced_fallback_only {
                r.fallback_to_compile_shared = 1;
            }
        }
        r.current_component_id = Some(id);
        if let Some(plan) = live_plan {
            r = r.with_active_slot_fallbacks(&plan.active_slot_fallbacks);
        }
        if let Some(info) = fn_info {
            r = r.with_function_info(info);
        }
        for prop in &c.props {
            if let Some(default) = c.defaults.get(&prop.name) {
                // Template validation discards this value. Its own formatting
                // calls validate their inputs. A mount applies the consuming
                // prop's formatting context when it actually selects the default.
                r.fallback_to_compile_shared += 1;
                let resolved = r.expression(default);
                r.fallback_to_compile_shared -= 1;
                let value = resolved?;
                if !crate::types::assignable(&value.ty, &prop.ty) {
                    return Err(Diagnostic::new(
                        "UIX_PROP_DEFAULT",
                        format!(
                            "default for {}.{} must fit its declared type",
                            c.name, prop.name
                        ),
                        default.span.line,
                        default.span.column,
                    )
                    .at_span(default.span));
                }
            }
            r.locals.insert(
                prop.name.clone(),
                crate::actions::local(
                    &prop.name,
                    prop.ty.clone(),
                    format!("prop:{}", prop.name),
                    Span::default(),
                ),
            );
        }
        let mut checked_actions = vec![];
        for action in &c.actions {
            let mut declaration = action.clone();
            declaration.parameters = c
                .props
                .iter()
                .cloned()
                .chain(action.parameters.iter().cloned())
                .collect();
            let saved = r.locals.clone();
            checked_actions.push(crate::actions::compile(&mut r, &declaration)?);
            r.locals = saved;
        }
        let view = crate::language::views::nodes(&mut r, &c.view, false)?;
        (target.check_ids)(&c.view)?;
        work.retain(&r)
            .map_err(|error| error.with_fallback_span(c.span))?;
        warnings.extend(r.warnings);
        *has_default_match |= r.has_default_match;
        definitions.push(ir::Component {
            span: c.span,
            references: c.references.clone(),
            exported_references: c.exported_references.clone(),
            optional_outputs: c.optional_events.clone(),
            scoped_slots: c
                .slots
                .iter()
                .filter(|s| s.required || !s.parameters.is_empty())
                .cloned()
                .collect(),
            state: c.state.clone(),
            actions: checked_actions,
            id: ir::DefinitionId(id),
            name: c.name.clone(),
            props: c.props.clone(),
            outputs: c.events.clone(),
            slots: c.slots.iter().map(|s| s.name.clone()).collect(),
            view,
        });
    }
    Ok(definitions)
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn composition_depth_is_independent_of_declaration_order() {
        let limit = crate::limits::component_depth();
        let mut declarations = vec!["component C0 { view { <p>leaf</p> } }".to_string()];
        for i in 1..=limit {
            let child = i - 1;
            declarations.push(format!(
                "component C{i} {{ view {{ <C{child}></C{child}> }} }}"
            ));
        }
        for depth in [limit, limit + 1] {
            let decls = &declarations[..depth];
            for ordered in [
                decls.join("\n"),
                decls.iter().rev().cloned().collect::<Vec<_>>().join("\n"),
            ] {
                let source = format!(
                    r#"app "Depth" {{ layout workspace; {ordered} actor main {{ view {{ <p>ok</p> }} }} }}"#
                );
                let program = crate::parser::parse(&source).unwrap();
                assert_eq!(validate(&program).is_ok(), depth == limit);
            }
        }
    }

    #[test]
    fn nested_origins_and_repeated_fills_do_not_spend_syntax_budget() {
        let program = crate::parser::parse(r#"app "Budget" {layout workspace;
          component Panel {slot item;view{<slot name="item"></slot><slot name="item"></slot><slot name="item"></slot>}}
          actor main {view{<Panel><fill name="item"><p>Fill</p></fill></Panel>}}}"#).unwrap();
        let policy: crate::check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
        let authority = super::super::authority::Authority::from(&policy);
        let actor = &program.actors[0];
        let Node::Element {
            span,
            attributes,
            children,
            ..
        } = &actor.view[0]
        else {
            panic!()
        };
        let origins: Vec<_> = (0..16)
            .map(|i| super::super::source::Origin {
                kind: super::super::source::OriginKind::ComponentUse,
                span: Span::parsed(1, i + 1, i, i + 1),
            })
            .collect();
        for (syntax_work, origin_work, expected) in [
            (crate::limits::composition_work() - 90, 0, None),
            (crate::limits::composition_work(), 0, Some("UIX_SLOT")),
            (0, crate::limits::origin_work(), Some("SOURCE_LIMIT")),
        ] {
            let mut resolver = super::super::resolver::Resolver::new(
                &program,
                actor,
                &authority,
                &crate::web::native::TARGET,
            )
            .unwrap();
            resolver.composition_work = syntax_work;
            resolver.composition_origin_work = origin_work;
            let result = instantiate(
                &mut resolver,
                "Panel",
                *span,
                &origins,
                attributes,
                children,
            );
            match expected {
                Some(code) => assert_eq!(result.err().unwrap().code, code),
                None => {
                    if let Err(error) = result {
                        panic!("{error}");
                    }
                    assert!(resolver.composition_work <= crate::limits::composition_work());
                    assert!(
                        resolver.composition_work + resolver.composition_origin_work
                            > crate::limits::composition_work()
                    );
                }
            }
        }
    }
}
