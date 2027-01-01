//! Selection is an activation-only, synchronous transaction. This pass runs
//! after behavior expansion, before ordinary resource and event resolution.
use crate::{Diagnostic, ast::*, language::components::names};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn activation(picker: &str, span: Span) -> Diagnostic {
    crate::check::err(
        "TRANSFER_ACTIVATION",
        format!("{picker} requires one actor-owned native button and a dedicated synchronous on:activation handler taking only event"),
    ).at_span(span)
}

struct Element<'a> {
    tag: &'a str,
    attributes: &'a [Attribute],
    span: Span,
}

fn elements<'a>(nodes: &'a [Node], out: &mut Vec<Element<'a>>) {
    for node in nodes {
        match node {
            Node::Element {
                tag,
                attributes,
                span,
                children,
                ..
            } => {
                out.push(Element {
                    tag,
                    attributes,
                    span: *span,
                });
                elements(children, out);
            }
            Node::Each { children, .. } | Node::Outlet { children, .. } => elements(children, out),
            Node::If { yes, no, .. } => {
                elements(yes, out);
                elements(no, out);
            }
            Node::Text { .. } => (),
        }
    }
}

fn handler<'a>(
    program: &Program,
    actor: &'a Actor,
    picker: &str,
    view: &[Element<'a>],
) -> Result<&'a Action, Diagnostic> {
    let error = |span| activation(picker, span);
    let op = program
        .operations
        .iter()
        .find(|op| op.name == picker)
        .ok_or_else(|| error(actor.span))?;
    if !program.native_profile
        || op.kind != OperationKind::Mutation
        || !actor.uses.iter().any(|name| name == picker)
        || !actor.behavior_uses.is_empty()
    {
        return Err(error(op.span));
    }
    let mut binding = None;
    for element in view {
        let attrs = element.attributes;
        let Some((name, value, args, span)) = attrs.iter().find_map(|attr| {
            let Attribute::Dynamic { name, value, span } = attr else {
                return None;
            };
            let ExprKind::Call(callee, args) = &value.kind else {
                return None;
            };
            (name.starts_with("activate:") && callee == picker).then_some((name, value, args, span))
        }) else {
            continue;
        };
        let [options] = args.as_slice() else {
            return Err(error(*span));
        };
        let ExprKind::Record(_, fields) = &options.kind else {
            return Err(error(options.span));
        };
        if !matches!(fields.as_slice(), [(key, flag)] if key == "multiple" &&
            matches!(flag.kind, ExprKind::Literal(Value::Bool(multiple))
                if multiple == matches!(op.output, Type::List(_))))
        {
            return Err(crate::check::err(
                "TRANSFER_PORT",
                format!("{picker} requires a literal multiple flag matching its approved result"),
            )
            .at_span(options.span));
        }
        let mut events = attrs
            .iter()
            .filter(|a| matches!(a, Attribute::Event { .. }));
        let Some(Attribute::Event {
            event,
            action,
            arguments,
            ..
        }) = events.next()
        else {
            return Err(error(*span));
        };
        if binding.is_some()
            || element.tag != "button"
            || name != "activate:click"
            || !value.type_arguments.is_empty()
            || events.next().is_some()
            || event != "activation"
            || !matches!(arguments.as_slice(), [expr] if matches!(&expr.kind, ExprKind::Name(n) if n == "event"))
            || attrs
                .iter()
                .filter(|a| a.name().starts_with("activate:"))
                .count()
                != 1
            || attrs.iter().any(|a| {
                let key = a.name();
                key == "type" && !matches!(a, Attribute::Static { value, .. } if value == "button")
                    || ["route:", "external:", "drag:", "event:"]
                        .iter()
                        .any(|prefix| key.starts_with(prefix))
            })
        {
            return Err(error(*span));
        }
        binding = Some((action, *span));
    }
    let (name, span) = binding.ok_or_else(|| error(op.span))?;
    let mut actions = actor.actions.iter().filter(|a| &a.name == name);
    let action = actions.next().ok_or_else(|| error(span))?;
    if actions.next().is_some()
        || action.concurrency != Concurrency::Drop
        || !matches!(action.parameters.as_slice(), [p] if matches!(&p.ty, Type::Outcome(ty) if **ty == op.output))
        || actor
            .resources
            .iter()
            .any(|r| r.ready.as_ref() == Some(name) || r.operation == picker)
        || actor.interactions.iter().any(|i| &i.action == name)
    {
        return Err(error(action.span));
    }
    if view
        .iter()
        .flat_map(|e| e.attributes)
        .filter(|attr| matches!(attr, Attribute::Event {action, ..} if action == name))
        .count()
        != 1
    {
        return Err(error(span));
    }
    Ok(action)
}

fn effect(handler: &Action, span: Span, path: &str) -> Diagnostic {
    crate::check::err(
        "TRANSFER_PICK_EFFECT",
        format!(
            "picker handler {} reaches {path}. Move the effect to a separate explicit action",
            handler.name
        ),
    )
    .at_span(span)
    .related_span("picker result handler", handler.span)
}

/// The resolver restricts ready callbacks to local initializers. Track their
/// control reads too, since copying into a different root can change a query.
#[derive(Default)]
struct Dependencies<'a> {
    reads: BTreeSet<String>,
    writes: BTreeSet<&'a str>,
    effect: Option<Span>,
}

impl<'a> Dependencies<'a> {
    fn collect(&mut self, body: &'a [Statement], picker: &str) -> Result<(), Diagnostic> {
        use Statement::*;
        for statement in body {
            match statement {
                Set { path, value, .. } | Update { path, value, .. } => {
                    names(value, &mut self.reads);
                    if let Some(root) = path.first() {
                        self.writes.insert(root);
                    } else {
                        return Err(activation(picker, statement.span()));
                    }
                }
                For { items, body, .. } => {
                    names(items, &mut self.reads);
                    self.collect(body, picker)?;
                }
                If {
                    condition, yes, no, ..
                } => {
                    names(condition, &mut self.reads);
                    self.collect(yes, picker)?;
                    self.collect(no, picker)?;
                }
                Match { value, arms, .. } => {
                    names(value, &mut self.reads);
                    for arm in arms {
                        self.collect(&arm.body, picker)?;
                    }
                }
                Await { capability, .. }
                | Invoke { capability, .. }
                | InvokeUpdate { capability, .. }
                    if capability == picker =>
                {
                    return Err(activation(picker, statement.span()));
                }
                Await { .. }
                | Invoke { .. }
                | InvokeUpdate { .. }
                | Emit { .. }
                | Deliver { .. }
                | Refresh(..)
                | Cancel(..)
                | CancelAction(..)
                | Invalidate { .. }
                | ResourceCommand { .. } => {
                    self.effect.get_or_insert(statement.span());
                }
            }
        }
        Ok(())
    }
}

pub(super) fn validate(
    program: &Program,
    actor: &Actor,
    picker: &str,
) -> Result<String, Diagnostic> {
    let mut view = Vec::new();
    for nodes in actor.all_views() {
        elements(nodes, &mut view);
    }
    let handler = handler(program, actor, picker, &view)?;
    let mut edges: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for d in &actor.derived {
        let mut reads = BTreeSet::new();
        names(&d.value, &mut reads);
        for input in reads {
            edges.entry(input).or_default().push(&d.name);
        }
    }
    let ready: BTreeSet<_> = actor
        .resources
        .iter()
        .filter_map(|r| r.ready.as_ref())
        .collect();
    for action in &actor.actions {
        // Direct use of the picker in any action is illegal, including inside
        // a nested branch of a later, otherwise independent explicit action.
        let mut deps = Dependencies::default();
        deps.collect(&action.body, picker)?;
        if action.name != handler.name && !ready.contains(&action.name) {
            continue;
        }
        if let Some(span) = deps.effect {
            return Err(effect(
                handler,
                span,
                &format!("an effect in {}", action.name),
            ));
        }
        if action.name != handler.name {
            for read in deps.reads {
                edges.entry(read).or_default().push(&action.name);
            }
        }
        edges
            .entry(action.name.clone())
            .or_default()
            .extend(deps.writes);
    }

    // Seed the status itself, even when no outcome writes any field. Keep
    // only the first predecessor per name and materialize one bounded witness.
    let root = handler.name.as_str();
    let mut reached = BTreeMap::from([(root, None)]);
    let mut queue = VecDeque::from([root]);
    while let Some(from) = queue.pop_front() {
        for &to in edges.get(from).into_iter().flatten() {
            if let std::collections::btree_map::Entry::Vacant(entry) = reached.entry(to) {
                entry.insert(Some(from));
                queue.push_back(to);
            }
        }
    }
    // The first automatic resource is already a forbidden effect. Cache
    // identity, family keys, refresh, streams and all descendants start here.
    for r in &actor.resources {
        for (kind, input) in [
            ("argument", Some(&r.argument)),
            ("when", r.when.as_ref()),
            ("watch", r.watch.as_ref()),
        ] {
            let Some(input) = input else { continue };
            let mut reads = BTreeSet::new();
            names(input, &mut reads);
            if let Some(mut name) = reads
                .iter()
                .map(String::as_str)
                .find(|s| reached.contains_key(s))
            {
                let mut path = format!("resource {} {kind}", r.name);
                while name != root && path.len() < 240 {
                    path.push_str(" via ");
                    path.push_str(name);
                    name = reached[name].unwrap_or(root);
                }
                return Err(effect(handler, input.span, &path));
            }
        }
    }
    check_render(program, view, handler)?;
    Ok(handler.name.clone())
}

/// Commit can remount a host or trigger layout, observation and focus events
/// even when the callback arguments are constants. Follow nested components
/// once each. Fail closed on unmodeled automatic events and output bindings.
fn check_render<'a>(
    program: &'a Program,
    mut view: Vec<Element<'a>>,
    handler: &Action,
) -> Result<(), Diagnostic> {
    let mut visited = BTreeSet::new();
    while let Some(Element {
        tag,
        attributes,
        span,
    }) = view.pop()
    {
        if tag == "host" {
            return Err(effect(handler, span, "an automatic host binding"));
        }
        let component = tag.starts_with(|c: char| c.is_ascii_uppercase());
        if component && visited.insert(tag) {
            let Some(definition) = program.components.iter().find(|c| c.name == tag) else {
                return Err(effect(handler, span, "an unresolved component"));
            };
            elements(&definition.view, &mut view);
        }
        for attr in attributes {
            if let Attribute::Event { event, .. } = attr
                && (component
                    || !matches!(
                        event.as_str(),
                        "click"
                            | "activation"
                            | "keydown"
                            | "keyup"
                            | "textkeydown"
                            | "input"
                            | "change"
                            | "submit"
                            | "pointerdown"
                            | "pointerup"
                            | "drop"
                    ))
            {
                return Err(effect(
                    handler,
                    attr.span(),
                    &format!("an automatic or unmodeled on:{event} binding"),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRAFT: &str = include_str!("../../../docs/t1-upload.wodget.txt");

    fn check(source: &str) -> Result<String, Diagnostic> {
        let mut p = crate::parser::parse(source)?;
        p.native_profile = true;
        validate(&p, &p.actors[0], "choose_file")
    }

    fn with_query(source: &str, declarations: &str) -> String {
        source
            .replace(
                "actor main",
                "capability lookup query(text) -> text; actor main",
            )
            .replace("uses choose_file", "uses lookup,choose_file")
            .replace("action picked", &format!("{declarations} action picked"))
    }

    #[test]
    fn local_projections_and_explicit_actions_are_allowed() {
        let source = with_query(DRAFT, r#"resource unrelated:text=lookup("constant");"#);
        assert_eq!(check(&source).unwrap(), "picked");
        let mismatch = DRAFT.replace("multiple:false", "multiple:true");
        assert_eq!(check(&mismatch).unwrap_err().code, "TRANSFER_PORT");
    }

    #[test]
    fn cardinality_reaches_indirect_watch() {
        let source = DRAFT
            .replace("multiple:false", "multiple:true")
            .replace("-> SelectedFile;", "-> list<SelectedFile>;")
            .replace("outcome<SelectedFile>", "outcome<list<SelectedFile>>")
            .replace(
                "state selection:",
                "state files:list<SelectedFile>=[]; state selection:",
            )
            .replace("set selection=item", "set files=item");
        let source = with_query(
            &source,
            r#"
            derive count:number=length(files);
            derive present:bool=count>0;
            resource results:text=lookup("") watch present;
        "#,
        );
        let error = check(&source).unwrap_err();
        assert_eq!(error.code, "TRANSFER_PICK_EFFECT");
        for name in ["picked", "files", "count", "present", "results", "watch"] {
            assert!(error.message.contains(name), "{error:?}");
        }
        assert!(error.range.is_some());
        assert!(!error.related.is_empty());
    }

    #[test]
    fn cancellation_alone_and_status_can_trigger_effects() {
        let source = DRAFT
            .replace(r#"set message="Ready";"#, "")
            .replace(r#"set message="Selection failed";"#, "")
            .replace(r#"set message="Check selection";"#, "");
        for declarations in [
            "resource results:text=lookup(message);",
            r#"resource results:text=lookup("") when message!="";"#,
            r#"resource results:text=lookup("") watch picked.pending;"#,
            r#"derive problem:bool=has_value(picked.error); resource results:text=lookup("") when problem;"#,
            r#"state copy:text=""; resource first:text=lookup("") ready copy_status;
               action copy_status(value:text){if(message!=""){set copy=value;}}
               resource results:text=lookup(copy);"#,
        ] {
            let error = check(&with_query(&source, declarations)).unwrap_err();
            assert_eq!(
                error.code, "TRANSFER_PICK_EFFECT",
                "{declarations}: {error:?}"
            );
        }
    }

    #[test]
    fn nested_effects_and_automatic_bindings_fail_closed() {
        for (before, after) in [
            ("set selection=item;", "if(true){refresh results;}"),
            ("set selection=item;", "emit changed(item.name);"),
            ("set selection=item;", "await store(item.name);"),
            ("set selection=item;", "invoke store(item.name);"),
            ("<div>", r#"<div on:observe={send()}>"#),
            (
                "<div>",
                r#"<div><host capability="sink" value={message} on:event={send()}></host>"#,
            ),
        ] {
            let error = check(&DRAFT.replace(before, after)).unwrap_err();
            assert_eq!(error.code, "TRANSFER_PICK_EFFECT", "{after}: {error:?}");
        }
    }

    #[test]
    fn native_activation_is_the_only_entry() {
        for (before, after) in [
            ("picked(event)", "picked(event,selection)"),
            ("picked(event)", "picked(selection)"),
            ("picked(result:", "picked(extra:text,result:"),
            (
                "outcome<SelectedFile>) {",
                "outcome<SelectedFile>) concurrency queue {",
            ),
            ("on:activation", "on:click"),
            ("on:click={send()}", "on:click={picked(event)}"),
            (r#"type="button" disabled"#, r#"type="submit" disabled"#),
            ("<button", "<div"),
            (
                "await settled result=upload_document",
                "await settled result=choose_file",
            ),
        ] {
            let mut source = DRAFT.replace(before, after);
            if before == "<button" {
                source = source.replace("</button>", "</div>");
            }
            let error = check(&source).unwrap_err();
            assert_eq!(error.code, "TRANSFER_ACTIVATION", "{after}: {error:?}");
        }
        let source = with_query(DRAFT, r#"resource results:text=lookup("") ready picked;"#);
        assert_eq!(check(&source).unwrap_err().code, "TRANSFER_ACTIVATION");
    }
}
