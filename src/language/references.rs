//! Reference declarations and static type rules; no DOM identity or browser IO.
use crate::{Diagnostic, ast::*};
use std::collections::{BTreeMap, BTreeSet};

fn error(code: &str, message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span.line, span.column).at_span(span)
}

pub(crate) fn uses_syntax(program: &Program) -> bool {
    let mut pending: Vec<_> = program
        .actors
        .iter()
        .map(|a| a.view.as_slice())
        .chain(program.components.iter().map(|c| c.view.as_slice()))
        .collect();
    while let Some(nodes) = pending.pop() {
        for node in nodes {
            match node {
                Node::Element {
                    tag,
                    attributes,
                    children,
                    ..
                } => {
                    let native = !tag.chars().next().is_some_and(|c| c.is_ascii_uppercase());
                    if attributes.iter().any(|attribute| matches!(attribute, Attribute::Dynamic { name, .. }
                        if name.starts_with("ref:") || native && ["anchor", "ref", "focus-fallback", "for", "aria-controls", "aria-labelledby", "aria-describedby", "aria-activedescendant"].contains(&name.as_str()))) {
                        return true;
                    }
                    pending.push(children);
                }
                Node::If { yes, no, .. } => {
                    pending.push(yes);
                    pending.push(no);
                }
                Node::Each { children, .. } | Node::Outlet { children, .. } => {
                    pending.push(children)
                }
                Node::Text { .. } => (),
            }
        }
    }
    false
}

pub(crate) fn declarations(program: &Program) -> Result<(), Diagnostic> {
    let mut work = 0usize;
    for actor in &program.actors {
        let occupied = actor
            .state
            .iter()
            .map(|s| s.field.name.as_str())
            .chain(actor.derived.iter().map(|d| d.name.as_str()))
            .chain(actor.actions.iter().map(|a| a.name.as_str()))
            .chain(actor.resources.iter().map(|r| r.name.as_str()))
            .chain(actor.interactions.iter().map(|i| i.name.as_str()))
            .chain(program.data.iter().map(|d| d.name.as_str()))
            .collect();
        scope(program, &actor.references, occupied, &mut work)?;
    }
    for component in &program.components {
        let occupied = component
            .state
            .iter()
            .map(|s| s.field.name.as_str())
            .chain(component.actions.iter().map(|a| a.name.as_str()))
            .chain(component.props.iter().map(|p| p.name.as_str()))
            .chain(component.events.iter().map(|p| p.name.as_str()))
            .chain(component.slots.iter().map(|s| s.name.as_str()))
            .collect();
        scope(program, &component.references, occupied, &mut work)?;
        let references: BTreeMap<_, _> =
            component.references.iter().map(|r| (&r.name, r)).collect();
        for name in &component.exported_references {
            work += 1;
            if work > crate::limits::reference_declarations() {
                return Err(error(
                    "REFERENCE_LIMIT",
                    "reference declarations and exports exceed the aggregate budget",
                    Span::default(),
                ));
            }
            let Some(reference) = references.get(name) else {
                return Err(error(
                    "REFERENCE_EXPORT",
                    format!("{name} is not a local reference declaration"),
                    Span::default(),
                ));
            };
            if reference.key.is_some() {
                return Err(error(
                    "REFERENCE_EXPORT",
                    "export ref names a single local slot, not a keyed registry",
                    reference.span,
                ));
            }
        }
    }
    Ok(())
}

fn scope<'a>(
    program: &Program,
    references: &'a [Reference],
    mut names: BTreeSet<&'a str>,
    work: &mut usize,
) -> Result<(), Diagnostic> {
    for reference in references {
        *work += 1;
        if *work > crate::limits::reference_declarations() {
            return Err(error(
                "REFERENCE_LIMIT",
                "reference declarations exceed the aggregate budget",
                reference.span,
            ));
        }
        if reference.name == "event" || !names.insert(&reference.name) {
            return Err(error(
                "REFERENCE_NAME",
                "reference shadows another declaration",
                reference.span,
            ));
        }
        if let Some(key) = &reference.key
            && !matches!(
                key,
                Type::Text | Type::Number | Type::Abstract(_, Constraint::Key)
            )
            && crate::values::scalar(program, key).is_none()
        {
            return Err(error(
                "REFERENCE_KEY",
                "reference registry keys use the existing each-key scalar domain",
                reference.span,
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ir, parser, values::references::Kind};

    fn policy() -> crate::check::Policy {
        serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
    }

    #[test]
    fn reference_lookup_retains_key_and_control_dependencies() {
        let program = parser::parse(
            r#"app "Refs" {layout workspace; actor main {
          state secret:bool=true;
          refs rows:element_ref<option> keyed text;
          derive selected:element_ref<option> = rows[if secret then "a" else "b"];
          view {<p>Local</p>}
        }}"#,
        )
        .unwrap();
        let configuration = policy();
        let authority = super::super::authority::Authority::from(&configuration);
        let mut r = ir::Resolver::new(
            &program,
            &program.actors[0],
            &authority,
            &crate::web::native::TARGET,
        )
        .unwrap();
        let resolved = r.expression(&program.actors[0].derived[0].value).unwrap();
        assert_eq!(resolved.ty, Type::ElementRef(Kind::Option));
        assert!(resolved.dependencies.contains_key("state:secret"));
        assert!(resolved.dependencies["state:secret"].control);
        assert!(matches!(
            resolved.kind,
            ir::ExprKind::Reference {
                owner: None,
                declaration: 0,
                key: Some(_)
            }
        ));
        for expression in ["rows", "rows[1]", "[1][0]"] {
            assert!(
                r.expression(&crate::language::parser::expression(expression, 1, 1, 0).unwrap())
                    .is_err()
            );
        }
    }

    #[test]
    fn component_reference_uses_its_instance_owner_and_cannot_be_downcast() {
        let program = parser::parse(r#"app "Refs" {component Field {ref entry:element_ref<text_input>;view {<input ref={entry} value={""}>}} actor main {view {<p>Local</p>}}}"#).unwrap();
        let configuration = policy();
        let authority = super::super::authority::Authority::from(&configuration);
        let mut r = ir::Resolver::in_environment(
            &program,
            super::super::environment::Environment::component(&program.components[0]),
            &authority,
            &crate::web::native::TARGET,
        )
        .unwrap();
        let source = crate::language::parser::expression("entry", 1, 1, 0).unwrap();
        let resolved = r.expression(&source).unwrap();
        let ir::ExprKind::Reference {
            owner: Some(owner),
            declaration: 0,
            key: None,
        } = resolved.kind
        else {
            panic!("component reference must carry an instance owner");
        };
        assert!(
            matches!(owner.kind, ir::ExprKind::Source(ir::SourceRef::Local { name }) if name=="$scope0")
        );
        assert!(crate::types::assignable(
            &resolved.ty,
            &Type::ElementRef(Kind::Focusable)
        ));
        assert!(!crate::types::assignable(
            &Type::ElementRef(Kind::Element),
            &resolved.ty
        ));
    }

    #[test]
    fn component_exports_keep_nested_ownership_and_caller_key_dependencies() {
        let mut program = parser::parse(r#"app "Exports" {
          component Inner {ref entry:element_ref<text_input>;export ref entry;state content:text="";action edited(value:text){set content=value;}view {<input ref={entry} value={content} on:input={edited(event.value)}> }}
          component Outer {ref entry:element_ref<text_input>;export ref entry;view {<Inner ref:entry={entry}></Inner>}}
          actor main {state selected:text="a";refs fields:element_ref<focusable> keyed text;
            view {<Outer ref:entry={fields[selected]}></Outer>}}
        }"#).unwrap();
        program.native_profile = true;
        declarations(&program).unwrap();
        super::super::components::validate(&program).unwrap();
        let configuration = policy();
        let authority = super::super::authority::Authority::from(&configuration);
        let mut resolver = ir::Resolver::new(
            &program,
            &program.actors[0],
            &authority,
            &crate::web::native::TARGET,
        )
        .unwrap();
        let view =
            super::super::views::nodes(&mut resolver, &program.actors[0].view, false).unwrap();
        let ir::Node::Scope {
            reference_aliases,
            children,
            props,
            ..
        } = &view[0]
        else {
            panic!("outer scope")
        };
        assert!(props.is_empty(), "ref bindings are not component props");
        assert_eq!(reference_aliases.len(), 1);
        let outer = &reference_aliases[0];
        assert_eq!(outer.consumer.ty, Type::ElementRef(Kind::Focusable));
        assert!(outer.consumer.dependencies.contains_key("state:selected"));
        fn owner(e: &ir::Expr) -> Option<&str> {
            match &e.kind {
                ir::ExprKind::Reference {
                    owner: Some(owner), ..
                } => match &owner.kind {
                    ir::ExprKind::Source(ir::SourceRef::Local { name }) => Some(name),
                    _ => panic!("owner expression"),
                },
                ir::ExprKind::Reference { owner: None, .. } => None,
                _ => panic!("reference expression"),
            }
        }
        assert_eq!(owner(&outer.consumer), None);
        assert_eq!(owner(&outer.exported), Some("$scope1"));
        let ir::Node::Scope {
            reference_aliases, ..
        } = &children[0]
        else {
            panic!("inner scope")
        };
        assert_eq!(owner(&reference_aliases[0].consumer), Some("$scope1"));
        assert_eq!(owner(&reference_aliases[0].exported), Some("$scope2"));
        let reactivity = crate::analysis::dependencies::reactivity(&view, &[], &[]).unwrap();
        assert!(reactivity.view.contains("state:selected"));
    }

    #[test]
    fn component_ref_bindings_require_exported_compatible_single_slots() {
        for (exports, binding, caller_kind) in [
            ("", "ref:entry={field}", "text_input"),
            ("export ref entry;", "ref:missing={field}", "text_input"),
            ("export ref entry;", "ref:entry={field}", "option"),
            ("export ref entry;", "ref:entry={null}", "text_input"),
            ("export ref entry;", "ref:entry={\"name\"}", "text_input"),
        ] {
            let source = format!(
                "app \"Bad export\" {{component Field {{ref entry:element_ref<text_input>;{exports}view {{<p>Field</p>}}}} actor main {{ref field:element_ref<{caller_kind}>;view {{<Field {binding}></Field>}}}}}}"
            );
            let program = parser::parse(&source).unwrap();
            let configuration = policy();
            let authority = super::super::authority::Authority::from(&configuration);
            let mut resolver = ir::Resolver::new(
                &program,
                &program.actors[0],
                &authority,
                &crate::web::native::TARGET,
            )
            .unwrap();
            let result = super::super::views::nodes(&mut resolver, &program.actors[0].view, false);
            assert_eq!(result.unwrap_err().code, "REFERENCE_EXPORT", "{source}");
        }
    }
}
