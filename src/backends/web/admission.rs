//! Deterministic native HTML/SVG admission used while constructing the checked tree.
use crate::{Diagnostic, ast::*, check::err};
use std::collections::BTreeMap;
pub(crate) static TARGET: crate::language::target::Target = crate::language::target::Target {
    profile: super::profile::Profile::Legacy,
    styles,
    host_binding: super::host_adapters::validate,
    input_port: super::host_adapters::input_port,
    scroll_service: super::interaction_services::is_scroll,
    countdown_service: super::countdown::is_countdown,
    activation_service: super::activation::observation,
    observes_view_commit: super::host_adapters::observes_view_commit,
    observes_modality: super::host_adapters::observes_modality,
    events_observe_modality: super::host_adapters::events_observe_modality,
    changes_browser_defaults: super::host_adapters::changes_browser_defaults,
    changes_browser_focus: super::host_adapters::changes_browser_focus,
    focusable_view: super::host_adapters::focusable_view,
    document_effects: super::host_adapters::document_effects,
    shared_presentation: super::focus_effects::shared_presentation,
    automatic_focus: super::focus_effects::automatic,
    links: super::navigation::admit_links,
    tag: |tag| TAGS.contains(&tag),
    static_attribute,
    binding_type,
    dynamic_type,
    event,
    structure,
    check_ids,
};
fn styles(program: &Program) -> Result<(), Diagnostic> {
    styles_shared(program)?;
    if let Some(style) = program
        .styles
        .iter()
        .find(|style| super::styles::animations::new_rule(style))
    {
        return Err(err(
            "UIX_STYLE_PROFILE",
            "animations and generated/selection styling require web-uix-1",
        )
        .at_span(style.span));
    }
    Ok(())
}
pub(crate) fn styles_shared(program: &Program) -> Result<(), Diagnostic> {
    if !crate::css::identifier(&program.layout) {
        return Err(err("STYLE", "layout requires a class name"));
    }
    crate::css::validate(&program.styles)?;
    super::typed_styles::validate(program)
}
pub const TAGS: &[&str] = &[
    "section", "div", "article", "header", "footer", "main", "nav", "aside", "h1", "h2", "h3",
    "h4", "h5", "h6", "p", "span", "strong", "em", "small", "b", "i", "ul", "ol", "li", "dl", "dt",
    "dd", "table", "caption", "thead", "tbody", "tfoot", "tr", "th", "td", "label", "input",
    "textarea", "button", "form", "output", "br", "hr", "select", "option", "svg", "g", "circle",
    "rect", "line", "path", "text", "polyline", "polygon", "dialog", "a",
];
const TEXT_INPUT_TYPES: &[&str] = &[
    "text",
    "search",
    "email",
    "tel",
    "url",
    "date",
    "datetime-local",
    "time",
    "month",
    "week",
];
pub(crate) fn check_ids(nodes: &[Node]) -> Result<(), Diagnostic> {
    check_ids_mode(nodes, false)
}
pub(crate) fn check_ids_mode(nodes: &[Node], isolated_fills: bool) -> Result<(), Diagnostic> {
    let mut ids = BTreeMap::new();
    let mut references = vec![];
    let mut pending: Vec<_> = nodes.iter().collect();
    while let Some(node) = pending.pop() {
        match node {
            Node::If { yes, no, .. } => {
                pending.extend(yes);
                pending.extend(no);
            }
            Node::Each { children, .. }
            | Node::Outlet {
                isolated: true,
                children,
                ..
            } => check_ids_mode(children, isolated_fills)?,
            Node::Outlet { children, .. } => pending.extend(children),
            _ => (),
        }
        if let Node::Element {
            tag,
            attributes,
            children,
            ..
        } = node
        {
            if isolated_fills && ["fill", "slot"].contains(&tag.as_str()) {
                check_ids_mode(children, isolated_fills)?;
                continue;
            }
            if static_attr(attributes, "id")
                .is_some_and(|id| ids.insert(id, tag.as_str()).is_some())
            {
                return Err(err("DUPLICATE", "duplicate actor-local id"));
            }
            for key in ["for", "aria-labelledby", "aria-describedby", "anchor"] {
                if let Some(value) = static_attr(attributes, key) {
                    for id in value.split_whitespace() {
                        references.push((key, id));
                    }
                }
            }
            if tag.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                check_ids_mode(children, isolated_fills)?;
            } else {
                pending.extend(children);
            }
        }
    }
    for (key, id) in references {
        let Some(tag) = ids.get(id) else {
            return Err(err("DOM_REFERENCE", format!("unknown actor-local id {id}")));
        };
        if key == "for" && !["input", "textarea", "select", "button", "output"].contains(tag) {
            return Err(err(
                "DOM_REFERENCE",
                "label target must be a labelable control",
            ));
        }
    }
    Ok(())
}

pub(crate) fn svg_tag(tag: &str) -> bool {
    [
        "svg", "g", "circle", "rect", "line", "path", "text", "polyline", "polygon",
    ]
    .contains(&tag)
}
pub(crate) fn paint(value: &str) -> bool {
    value == "none"
        || value == "currentColor"
        || value.bytes().all(|b| b.is_ascii_alphabetic())
        || (value.starts_with('#')
            && [4, 7, 9].contains(&value.len())
            && value[1..].bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) fn static_attribute(tag: &str, name: &str, value: &str) -> Result<(), Diagnostic> {
    if value.len() > crate::limits::attribute_bytes() {
        return Err(err("VALUE_SIZE", "attribute too long"));
    }
    let valid = match name {
        "data-drag-scope" | "data-drag-preview" => {
            value == "true" && ["div", "section", "article"].contains(&tag)
        }
        "data-drag-source" => tag == "button" && !value.is_empty(),
        "data-drop-target" => {
            ["div", "section", "article", "li"].contains(&tag) && !value.is_empty()
        }
        "data-drag-disabled" => ["true", "false"].contains(&value),
        "data-runtime-status" => value == "true" && ["p", "span", "div", "output"].contains(&tag),
        "class" => !value.is_empty() && value.split_whitespace().all(crate::css::identifier),
        "id" => crate::css::identifier(value),
        "behavior-scope" => {
            ["div", "section", "article"].contains(&tag) && crate::css::identifier(value)
        }
        "anchor" => ["aside", "div", "section"].contains(&tag) && crate::css::identifier(value),
        "focus-on-mount" => value == "true" && tag != "dialog",
        "scroll-key" => !value.is_empty() && value.len() <= crate::limits::scroll_key_bytes(),
        "title" | "aria-label" | "aria-live" => true,
        "tabindex" => tag != "dialog" && (value == "0" || value == "-1"),
        "closedby" if tag == "dialog" => ["any", "closerequest", "none"].contains(&value),
        "autofocus" => {
            ["input", "textarea", "select", "button"].contains(&tag)
                && (value.is_empty() || value == "autofocus")
        }
        "value" if tag == "option" => true,
        "viewBox" if tag == "svg" => {
            value.split_whitespace().count() == 4
                && value
                    .split_whitespace()
                    .all(|v| v.parse::<f64>().is_ok_and(f64::is_finite))
        }
        "width" | "height" | "cx" | "cy" | "r" | "x" | "y" | "x1" | "x2" | "y1" | "y2"
        | "stroke-width"
            if svg_tag(tag) =>
        {
            value.parse::<f64>().is_ok_and(f64::is_finite)
        }
        "fill" | "stroke" if svg_tag(tag) => paint(value),
        "stroke-linecap" if svg_tag(tag) => ["butt", "round", "square"].contains(&value),
        "stroke-linejoin" if svg_tag(tag) => ["miter", "round", "bevel"].contains(&value),
        "text-anchor" if tag == "text" => ["start", "middle", "end"].contains(&value),
        "d" | "points" if svg_tag(tag) => value
            .bytes()
            .all(|b| b.is_ascii_digit() || b"MmLlHhVvCcSsQqTtAaZzEe+-. ,".contains(&b)),
        "aria-labelledby" | "aria-describedby" => {
            !value.is_empty() && value.split_whitespace().all(crate::css::identifier)
        }
        "for" if tag == "label" => crate::css::identifier(value),
        "role" => [
            "status", "alert", "note", "group", "region", "img", "log", "button",
        ]
        .contains(&value),
        "type" if tag == "input" => {
            TEXT_INPUT_TYPES.contains(&value) || ["number", "checkbox"].contains(&value)
        }
        "type" if tag == "button" => ["button", "submit"].contains(&value),
        "placeholder" if tag == "input" || tag == "textarea" => true,
        "rows" if tag == "textarea" => value
            .parse::<u16>()
            .is_ok_and(|n| (1..=crate::limits::textarea_dimension()).contains(&(n as usize))),
        "colspan" | "rowspan" if tag == "td" || tag == "th" => value
            .parse::<u16>()
            .is_ok_and(|n| (1..=crate::limits::table_span()).contains(&(n as usize))),
        "scope" if tag == "th" => ["row", "col", "rowgroup", "colgroup"].contains(&value),
        _ => false,
    };
    if !valid {
        return Err(err(
            "DOM_ATTRIBUTE",
            format!("unsupported {tag} attribute {name} or value"),
        ));
    }
    Ok(())
}

pub(crate) fn binding_type(
    tag: &str,
    input_type: &str,
    property: &str,
) -> Result<Type, Diagnostic> {
    let expected = match (tag, input_type, property) {
        ("input", "checkbox", "checked") => Type::Bool,
        ("input", "number", "value") => Type::Number,
        ("input", input_type, "value") if TEXT_INPUT_TYPES.contains(&input_type) => Type::Text,
        ("textarea" | "select", _, "value") => Type::Text,
        _ => {
            return Err(err(
                "TYPE",
                "binding property is incompatible with element/type",
            ));
        }
    };

    Ok(expected)
}

pub(crate) fn dynamic_type(tag: &str, input_type: &str, name: &str) -> Result<Type, Diagnostic> {
    let expected = if name == "data-drag-disabled" {
        Type::Bool
    } else if (name == "data-drag-source" && tag == "button")
        || (name == "data-drop-target" && ["div", "section", "article", "li"].contains(&tag))
    {
        Type::Text
    } else if svg_tag(tag)
        && [
            "width",
            "height",
            "cx",
            "cy",
            "r",
            "x",
            "y",
            "x1",
            "x2",
            "y1",
            "y2",
            "stroke-width",
        ]
        .contains(&name)
    {
        Type::Number
    } else if svg_tag(tag) && ["viewBox", "d", "points"].contains(&name) {
        Type::Text
    } else if name == "value" && ["input", "textarea", "select", "option"].contains(&tag) {
        if tag == "input" && input_type == "number" {
            Type::Number
        } else {
            Type::Text
        }
    } else if (name == "checked" && tag == "input" && input_type == "checkbox")
        || (name == "open" && tag == "dialog")
        || (name == "popover" && ["aside", "div", "section"].contains(&tag))
        || (name == "disabled" && ["button", "input", "textarea", "select"].contains(&tag))
    {
        Type::Bool
    } else if [
        "class",
        "title",
        "aria-label",
        "aria-expanded",
        "aria-selected",
    ]
    .contains(&name)
    {
        Type::Text
    } else {
        return Err(err("DOM_ATTRIBUTE", "unsupported dynamic attribute"));
    };

    Ok(expected)
}

pub(crate) fn event(tag: &str, button_type: &str, event: &str) -> Result<(), Diagnostic> {
    match event {
        "invalid" if ["input", "textarea"].contains(&tag) => {
            return Err(err(
                "DOM_EVENT",
                "use on:valuerejected for value-admission refusals; on:invalid is supported on forms",
            ));
        }
        "drop" if ["div", "section", "article"].contains(&tag) => (),
        "cancel" if ["dialog", "aside", "div", "section"].contains(&tag) => (),
        "submit" if tag == "form" => (),
        "input" | "change" | "focus" | "blur" if ["input", "textarea", "select"].contains(&tag) => {
        }
        "click" if tag != "button" || button_type == "button" => (),
        "keydown" | "keyup" | "pointerdown" | "pointermove" | "pointerup" | "pointercancel" => (),
        _ => {
            return Err(err(
                "DOM_EVENT",
                "interaction is incompatible with this element",
            ));
        }
    }

    Ok(())
}

pub(crate) fn structure(
    tag: &str,
    attributes: &[Attribute],
    has_children: bool,
    in_form: bool,
) -> Result<(), Diagnostic> {
    structure_mode(tag, attributes, has_children, in_form, false)
}

pub(crate) fn structure_mode(
    tag: &str,
    attributes: &[Attribute],
    has_children: bool,
    in_form: bool,
    anchors: bool,
) -> Result<(), Diagnostic> {
    if static_attr(attributes, "data-runtime-status").is_some() && has_children {
        return Err(err(
            "DOM_STRUCTURE",
            "runtime status outlets cannot have application children",
        ));
    }
    let input_type = static_attr(attributes, "type").unwrap_or("text");
    let button_type = static_attr(attributes, "type").unwrap_or("button");
    let bindings = attributes
        .iter()
        .filter(|a| matches!(a, Attribute::Bind { .. }))
        .count();
    let dynamic: std::collections::BTreeSet<&str> = attributes
        .iter()
        .filter_map(|a| {
            if let Attribute::Dynamic { name, .. } = a {
                Some(name.as_str())
            } else {
                None
            }
        })
        .collect();
    let events: std::collections::BTreeSet<&str> = attributes
        .iter()
        .filter_map(|a| {
            if let Attribute::Event { event, .. } = a {
                Some(event.as_str())
            } else {
                None
            }
        })
        .collect();
    let submit = events.contains("submit");
    if dynamic.contains("popover")
        != (static_attr(attributes, "anchor").is_some() || anchors && dynamic.contains("anchor"))
    {
        return Err(err("DOM_POPOVER", "popover requires an actor-local anchor"));
    }
    if events.contains("anchorlost")
        && !(anchors && dynamic.contains("anchor") && dynamic.contains("popover"))
    {
        return Err(err(
            "DOM_POPOVER",
            "anchorlost requires a dynamic anchored popover",
        ));
    }
    if events.contains("cancel") && tag != "dialog" && !dynamic.contains("popover") {
        return Err(err(
            "DOM_POPOVER",
            "cancel requires a dialog or controlled popover",
        ));
    }
    let drag_scope = static_attr(attributes, "data-drag-scope") == Some("true");
    if drag_scope != events.contains("drop") {
        return Err(err(
            "DOM_DRAG",
            "drag surface requires data-drag-scope and on:drop together",
        ));
    }
    if (dynamic.contains("data-drag-source")
        || static_attr(attributes, "data-drag-source").is_some())
        && button_type != "button"
    {
        return Err(err("DOM_DRAG", "drag sources must be non-submit buttons"));
    }
    if tag == "dialog"
        && (!dynamic.contains("open")
            || !(static_attr(attributes, "aria-label").is_some_and(|s| !s.trim().is_empty())
                || static_attr(attributes, "aria-labelledby").is_some()
                || dynamic.contains("aria-label")))
    {
        return Err(err(
            "DOM_DIALOG",
            "dialog requires a boolean open expression and accessible name",
        ));
    }
    let controlled = dynamic.contains(if input_type == "checkbox" {
        "checked"
    } else {
        "value"
    }) && (events.contains("input") || events.contains("change"));
    if matches!(tag, "input" | "textarea" | "select") && bindings + usize::from(controlled) != 1 {
        return Err(err("TYPE", "control requires exactly one typed binding"));
    }
    if matches!(tag, "input" | "textarea" | "br" | "hr") && has_children {
        return Err(err(
            "DOM_CHILDREN",
            "void/bound control cannot have children",
        ));
    }
    if static_attr(attributes, "data-runtime-status") == Some("true")
        && (has_children || !matches!(tag, "p" | "div" | "span" | "output"))
    {
        return Err(err(
            "DOM_CHILDREN",
            "status must be an empty p/div/span/output managed by the host",
        ));
    }
    if tag == "form" && (in_form || !submit) {
        return Err(err(
            "DOM_FORM",
            "form requires on:submit and cannot be nested",
        ));
    }
    if tag == "button" && button_type == "submit" && !in_form {
        return Err(err("DOM_FORM", "submit button requires a form"));
    }

    Ok(())
}

pub(crate) use crate::language::template::static_attr;
