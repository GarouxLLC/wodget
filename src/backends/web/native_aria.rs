//! Versioned native role/state compatibility tables shared with emitted checking.
use crate::{Diagnostic, ast::Attribute, check::err};
use std::collections::BTreeMap;
pub(crate) fn roles() -> BTreeMap<&'static str, &'static [&'static str]> {
    BTreeMap::from([
        (
            "button",
            &[
                "button",
                "checkbox",
                "radio",
                "switch",
                "tab",
                "menuitem",
                "menuitemcheckbox",
                "menuitemradio",
                "option",
                "treeitem",
            ][..],
        ),
        ("input:text", &["textbox", "searchbox", "combobox"][..]),
        ("input:checkbox", &["checkbox", "switch"][..]),
        ("input:radio", &["radio", "menuitemradio"][..]),
        ("input:range", &["slider"][..]),
        ("input:number", &["spinbutton"][..]),
        ("textarea", &["textbox"][..]),
        ("select", &["combobox", "listbox"][..]),
        ("option", &["option"][..]),
        ("progress", &["progressbar"][..]),
        ("meter", &["meter"][..]),
        ("dialog", &["dialog", "alertdialog"][..]),
        ("table", &["table", "grid"][..]),
        ("tr", &["row"][..]),
        ("th", &["columnheader", "rowheader"][..]),
        ("td", &["cell", "gridcell"][..]),
    ])
}
pub(crate) fn states() -> BTreeMap<&'static str, &'static [&'static str]> {
    BTreeMap::from([
        (
            "aria-checked",
            &[
                "checkbox",
                "radio",
                "switch",
                "menuitemcheckbox",
                "menuitemradio",
            ][..],
        ),
        ("aria-pressed", &["button"][..]),
        (
            "aria-selected",
            &["option", "tab", "row", "gridcell", "treeitem"][..],
        ),
        (
            "aria-expanded",
            &[
                "button",
                "combobox",
                "row",
                "menuitem",
                "menuitemcheckbox",
                "menuitemradio",
                "tab",
                "treeitem",
            ][..],
        ),
        (
            "aria-autocomplete",
            &["combobox", "textbox", "searchbox"][..],
        ),
        ("aria-sort", &["columnheader", "rowheader"][..]),
        (
            "aria-multiselectable",
            &["listbox", "grid", "tablist", "tree"][..],
        ),
        (
            "aria-orientation",
            &[
                "listbox",
                "tablist",
                "menu",
                "menubar",
                "radiogroup",
                "separator",
                "slider",
                "tree",
            ][..],
        ),
        ("aria-modal", &["dialog", "alertdialog"][..]),
        (
            "aria-valuemin",
            &["slider", "spinbutton", "progressbar", "meter", "separator"][..],
        ),
        (
            "aria-valuemax",
            &["slider", "spinbutton", "progressbar", "meter", "separator"][..],
        ),
        (
            "aria-valuenow",
            &["slider", "spinbutton", "progressbar", "meter", "separator"][..],
        ),
        (
            "aria-valuetext",
            &["slider", "spinbutton", "progressbar", "meter", "separator"][..],
        ),
    ])
}
pub(crate) fn validate(tag: &str, attrs: &[Attribute]) -> Result<(), Diagnostic> {
    let role = super::admission::static_attr(attrs, "role");
    let implied_live = match role {
        Some("status" | "log") => Some("polite"),
        Some("alert") => Some("assertive"),
        _ => None,
    };
    if let (Some(expected), Some(actual)) = (
        implied_live,
        super::admission::static_attr(attrs, "aria-live"),
    ) && expected != actual
    {
        return Err(err(
            "UIX_ARIA_LIVE",
            "aria-live conflicts with the role's announcement priority; use its implied value",
        ));
    }
    let input = super::admission::static_attr(attrs, "type").unwrap_or("text");
    let key = if tag == "input" {
        format!(
            "input:{}",
            if ["text", "search", "email", "password", "tel", "url"].contains(&input) {
                "text"
            } else {
                input
            }
        )
    } else {
        tag.into()
    };
    let roles = roles();
    if let Some(role) = role
        && roles
            .get(key.as_str())
            .is_some_and(|allowed| !allowed.contains(&role))
    {
        return Err(err(
            "UIX_ARIA_ROLE",
            "role conflicts with native element semantics; use a compatible role or an appropriate native element",
        ));
    }
    let role = role
        .or_else(|| {
            (tag == "select" && super::admission::static_attr(attrs, "multiple") == Some("true"))
                .then_some("listbox")
        })
        .or_else(|| roles.get(key.as_str()).map(|rs| rs[0]))
        .unwrap_or("generic");
    if tag == "select"
        && super::admission::static_attr(attrs, "multiple") == Some("true")
        && role != "listbox"
    {
        return Err(err(
            "UIX_ARIA_ROLE",
            "multiple select requires listbox semantics",
        ));
    }
    for (state, allowed) in states() {
        if attrs.iter().any(|a| a.name() == state) && !allowed.contains(&role) {
            return Err(err(
                "UIX_ARIA_STATE",
                format!(
                    "{state} is incompatible with role {role}; use an appropriate control role"
                ),
            ));
        }
    }
    if super::admission::static_attr(attrs, "aria-checked") == Some("mixed")
        && !["checkbox", "menuitemcheckbox"].contains(&role)
    {
        return Err(err(
            "UIX_ARIA_STATE",
            "mixed checked state requires checkbox or menuitemcheckbox",
        ));
    }
    Ok(())
}
