//! Pure selection of renderer-issued automatic focus effects. The analysis
//! layer receives effect identities, not HTML tags or browser implementation.
use crate::{
    ir::{Actor, Node},
    render::focus::Automatic,
};
use std::collections::BTreeSet;

pub(crate) fn shared_presentation(program: &crate::ast::Program) -> bool {
    // Actor containers are stable siblings, but their :empty state follows
    // child/text membership. Shared selectors can observe that state and style
    // another actor; do not guess which selector/layout branch wins.
    program
        .styles
        .iter()
        .any(|style| style.selector.contains(":empty"))
}

pub(crate) fn automatic(
    actor: &Actor,
    program: &crate::ast::Program,
    focusable_hosts: &BTreeSet<String>,
) -> BTreeSet<Automatic> {
    fn visit(nodes: &[Node], hosts: &BTreeSet<String>, out: &mut BTreeSet<Automatic>) {
        for node in nodes {
            match node {
                Node::Element {
                    tag,
                    attributes,
                    dynamic,
                    events,
                    children,
                    ..
                } => {
                    let linked = attributes.keys().chain(dynamic.keys()).any(|key| {
                        key == "href" || key.starts_with("route:") || key.starts_with("external:")
                    });
                    let input = tag == "input"
                        && attributes.get("type").is_none_or(|kind| kind != "hidden");
                    if input
                        || [
                            "button", "select", "textarea", "summary", "details", "dialog",
                        ]
                        .contains(&tag.as_str())
                        || tag == "a" && linked
                        || attributes.contains_key("tabindex")
                        || dynamic.contains_key("tabindex")
                    {
                        out.insert(Automatic::Native);
                    }
                    if tag == "dialog" {
                        out.insert(Automatic::Modal);
                    }
                    if attributes.contains_key("autofocus")
                        || attributes
                            .get("focus-on-mount")
                            .is_some_and(|v| v == "true")
                    {
                        out.insert(Automatic::Mount);
                    }
                    if dynamic.contains_key("popover") {
                        out.insert(Automatic::Popover);
                    }
                    // This is the generated submit listener's validation path,
                    // even when the author's submit action does nothing.
                    if tag == "form" && events.contains_key("submit") {
                        out.insert(Automatic::Validation);
                    }
                    visit(children, hosts, out);
                }
                Node::Scope { children, .. }
                | Node::Fragment { children, .. }
                | Node::Each { children, .. } => visit(children, hosts, out),
                Node::If { yes, no, .. } => {
                    visit(yes, hosts, out);
                    visit(no, hosts, out);
                }
                Node::Host { operation, .. } if hosts.contains(operation) => {
                    out.insert(Automatic::Native);
                }
                Node::Host { .. } | Node::Text { .. } | Node::Slot { .. } => (),
            }
        }
    }
    let mut effects = BTreeSet::new();
    for view in actor.all_views() {
        visit(view, focusable_hosts, &mut effects);
    }
    // Chromium can include scroll containers in sequential focus even without
    // tabindex. Styles are shared and responsive; conservatively account for
    // any admitted scroll rule without guessing selector/layout outcomes.
    if actor.has_any_view()
        && program.styles.iter().any(|style| {
            style.properties.iter().any(|(name, value)| {
                ["overflow", "overflow-x", "overflow-y"].contains(&name.as_str())
                    && ["auto", "scroll"].contains(&value.as_str())
            })
        })
    {
        effects.insert(Automatic::Native);
    }
    if !actor.references.is_empty()
        || !actor.scope_references.is_empty()
        || effects.contains(&Automatic::Native)
        || effects.contains(&Automatic::Mount)
    {
        effects.insert(Automatic::Restore);
    }
    if !actor.interactions.is_empty() {
        effects.insert(Automatic::Drag);
    }
    effects
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ast, check, parser, values::references::Kind};

    #[test]
    fn restoration_selection_includes_component_owned_reference_scopes() {
        let p =
            parser::parse(r#"app "Scopes" {layout workspace;actor main {view {<p>Static</p>}}}"#)
                .unwrap();
        let policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
        let mut checked = check::check(&p, &policy).unwrap();
        let actor = &mut checked.ir.actors[0];
        assert!(automatic(actor, &p, &BTreeSet::new()).is_empty());
        let reference = ast::Reference {
            name: "target".into(),
            kind: Kind::Focusable,
            key: None,
            span: ast::Span::default(),
        };
        actor.references.push(reference.clone());
        assert_eq!(
            automatic(actor, &p, &BTreeSet::new()),
            BTreeSet::from([Automatic::Restore])
        );
        actor.references.clear();
        actor
            .scope_references
            .entry(1)
            .or_default()
            .insert(0, reference);
        assert_eq!(
            automatic(actor, &p, &BTreeSet::new()),
            BTreeSet::from([Automatic::Restore])
        );
    }
}
