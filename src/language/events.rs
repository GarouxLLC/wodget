//! Closed interaction payloads. No DOM node, browser event object or ambient authority crosses this boundary.
use crate::{
    Diagnostic,
    ast::{Span, Type},
    ir::{self, SourceRef},
};
use std::collections::BTreeMap;
pub(crate) fn has_policies(nodes: &[ir::Node]) -> bool {
    nodes.iter().any(|node| match node {
        ir::Node::Element {
            events, children, ..
        } => {
            events.contains_key("focuswithin")
                || events.values().any(|e| e.policy.is_some())
                || has_policies(children)
        }
        ir::Node::If { yes, no, .. } => has_policies(yes) || has_policies(no),
        ir::Node::Each { children, .. }
        | ir::Node::Scope { children, .. }
        | ir::Node::Fragment { children, .. } => has_policies(children),
        _ => false,
    })
}
pub(crate) fn has_keyboard(nodes: &[ir::Node]) -> bool {
    nodes.iter().any(|node| match node {
        ir::Node::Element {
            events, children, ..
        } => {
            events.contains_key("keydown")
                || events.contains_key("keyup")
                || events.contains_key("textkeydown")
                || has_keyboard(children)
        }
        ir::Node::If { yes, no, .. } => has_keyboard(yes) || has_keyboard(no),
        ir::Node::Each { children, .. }
        | ir::Node::Scope { children, .. }
        | ir::Node::Fragment { children, .. } => has_keyboard(children),
        _ => false,
    })
}
pub(crate) fn has_text_keyboard(nodes: &[ir::Node]) -> bool {
    nodes.iter().any(|node| match node {
        ir::Node::Element {
            events, children, ..
        } => events.contains_key("textkeydown") || has_text_keyboard(children),
        ir::Node::If { yes, no, .. } => has_text_keyboard(yes) || has_text_keyboard(no),
        ir::Node::Each { children, .. }
        | ir::Node::Scope { children, .. }
        | ir::Node::Fragment { children, .. } => has_text_keyboard(children),
        _ => false,
    })
}
pub(crate) fn has_observers(nodes: &[ir::Node]) -> bool {
    nodes.iter().any(|node| match node {
        ir::Node::Element {
            events, children, ..
        } => events.contains_key("observe") || has_observers(children),
        ir::Node::If { yes, no, .. } => has_observers(yes) || has_observers(no),
        ir::Node::Each { children, .. }
        | ir::Node::Scope { children, .. }
        | ir::Node::Fragment { children, .. } => has_observers(children),
        _ => false,
    })
}
pub(crate) fn has_pointer_boundaries(nodes: &[ir::Node]) -> bool {
    nodes.iter().any(|node| match node {
        ir::Node::Element {
            events, children, ..
        } => {
            events.contains_key("pointerenter")
                || events.contains_key("pointerleave")
                || has_pointer_boundaries(children)
        }
        ir::Node::If { yes, no, .. } => has_pointer_boundaries(yes) || has_pointer_boundaries(no),
        ir::Node::Each { children, .. }
        | ir::Node::Scope { children, .. }
        | ir::Node::Fragment { children, .. } => has_pointer_boundaries(children),
        _ => false,
    })
}
pub fn schemas() -> BTreeMap<String, BTreeMap<String, Type>> {
    use Type::*;
    let modifiers = BTreeMap::from([
        ("alt".into(), Bool),
        ("ctrl".into(), Bool),
        ("shift".into(), Bool),
        ("meta".into(), Bool),
    ]);
    let mut key = modifiers.clone();
    key.extend([
        ("key".into(), Text),
        ("code".into(), Text),
        ("repeat".into(), Bool),
        ("composing".into(), Bool),
    ]);
    let mut pointer = modifiers;
    pointer.extend(["x", "y", "button", "buttons", "pointer_id"].map(|n| (n.into(), Number)));
    BTreeMap::from([
        (
            "InsertPlacement".into(),
            BTreeMap::from([("before".into(), Option(Box::new(Text)))]),
        ),
        (
            "DropEvent".into(),
            BTreeMap::from([("source".into(), Text), ("target".into(), Text)]),
        ),
        (
            "DialogEvent".into(),
            BTreeMap::from([("reason".into(), Text)]),
        ),
        ("KeyEvent".into(), key),
        ("PointerEvent".into(), pointer),
        (
            "InputEvent".into(),
            BTreeMap::from([
                ("value".into(), Text),
                ("checked".into(), Bool),
                ("number".into(), Option(Box::new(Number))),
            ]),
        ),
        (
            "ActivationEvent".into(),
            BTreeMap::from([
                ("alt".into(), Bool),
                ("ctrl".into(), Bool),
                ("shift".into(), Bool),
                ("meta".into(), Bool),
            ]),
        ),
    ])
}
pub(crate) fn payload(event: &str) -> Result<Type, Diagnostic> {
    let name = match event {
        "load" | "error" => "ImageEvent",
        "toggle" => "ToggleEvent",
        "focuswithin" => "FocusEvent",
        "observe" => "ObservationEvent",
        "invalid" | "valuerejected" => "FormValidationEvent",
        "cancel" | "anchorlost" => "DialogEvent",
        "drop" => "DropEvent",
        "keydown" | "keyup" => "KeyEvent",
        "textkeydown" => "TextKeyEvent",
        "pointerdown" | "pointermove" | "pointerup" | "pointercancel" | "pointerenter"
        | "pointerleave" => "PointerEvent",
        "input" | "change" | "focus" | "blur" => "InputEvent",
        "click" | "submit" => "ActivationEvent",
        _ => {
            return Err(Diagnostic::new(
                "DOM_EVENT",
                "unsupported typed interaction",
                1,
                1,
            ));
        }
    };
    Ok(Type::Record(name.into()))
}
pub(crate) fn native_schemas() -> BTreeMap<String, BTreeMap<String, Type>> {
    use Type::*;
    let mut key = schemas().remove("KeyEvent").expect("closed key schema");
    key.insert("time_stamp".into(), Number);
    BTreeMap::from([
        ("KeyEvent".into(), key),
        (
            "TextKeyEvent".into(),
            BTreeMap::from([
                ("key".into(), Record("KeyEvent".into())),
                ("value".into(), Text),
            ]),
        ),
        (
            "ImageEvent".into(),
            BTreeMap::from([("loaded".into(), Bool)]),
        ),
        (
            "FocusEvent".into(),
            BTreeMap::from([("within".into(), Bool)]),
        ),
        ("ObservationEvent".into(), BTreeMap::new()),
        (
            "ToggleEvent".into(),
            BTreeMap::from([("open".into(), Bool)]),
        ),
        (
            "FormValidationIssue".into(),
            BTreeMap::from([("index".into(), Number), ("code".into(), Text)]),
        ),
        (
            "FormValidationEvent".into(),
            BTreeMap::from([(
                "issues".into(),
                List(Box::new(Record("FormValidationIssue".into()))),
            )]),
        ),
    ])
}
pub(crate) fn local(event: &str) -> Result<ir::Expr, Diagnostic> {
    Ok(local_type(payload(event)?, event))
}
pub(crate) fn local_type(ty: Type, event: &str) -> ir::Expr {
    let mut e = crate::actions::local("event", ty, format!("event:{event}"), Span::default());
    let source = SourceRef::Interaction {
        event: event.into(),
    };
    e.kind = ir::ExprKind::Source(source.clone());
    for dep in e.dependencies.values_mut() {
        dep.source = source.clone();
    }
    e
}
