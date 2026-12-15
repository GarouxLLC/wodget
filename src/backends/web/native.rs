//! Opt-in native semantics; resource-backed elements remain closed until admitted.
pub(crate) use super::reference_admission::accepts as reference_accepts;
use super::{admission as legacy, profile::Profile};
use crate::{Diagnostic, ast::*, check::err};

pub(crate) static TARGET: crate::language::target::Target = crate::language::target::Target {
    profile: Profile::Uix1,
    links: legacy::TARGET.links,
    styles: super::styles::profile::validate,
    host_binding: legacy::TARGET.host_binding,
    input_port: legacy::TARGET.input_port,
    scroll_service: legacy::TARGET.scroll_service,
    countdown_service: legacy::TARGET.countdown_service,
    activation_service: legacy::TARGET.activation_service,
    observes_view_commit: legacy::TARGET.observes_view_commit,
    observes_modality: legacy::TARGET.observes_modality,
    events_observe_modality: legacy::TARGET.events_observe_modality,
    changes_browser_defaults: legacy::TARGET.changes_browser_defaults,
    changes_browser_focus: legacy::TARGET.changes_browser_focus,
    focusable_view: legacy::TARGET.focusable_view,
    document_effects: legacy::TARGET.document_effects,
    shared_presentation: legacy::TARGET.shared_presentation,
    automatic_focus: legacy::TARGET.automatic_focus,
    tag: |tag| legacy::TAGS.contains(&tag) || CORE_TAGS.contains(&tag),
    static_attribute,
    binding_type,
    dynamic_type,
    event,
    structure,
    check_ids: |nodes| legacy::check_ids_mode(nodes, true),
};
const CORE_TAGS: &[&str] = &[
    "img",
    "fieldset",
    "legend",
    "optgroup",
    "details",
    "summary",
    "pre",
    "code",
    "blockquote",
    "mark",
    "s",
    "del",
    "ins",
    "kbd",
    "figure",
    "figcaption",
    "progress",
    "meter",
];
const ARIA_BOOL: &[&str] = &[
    "aria-atomic",
    "aria-expanded",
    "aria-selected",
    "aria-disabled",
    "aria-busy",
    "aria-required",
    "aria-readonly",
    "aria-multiselectable",
];
const ROLES: &[&str] = &[
    "tablist",
    "tab",
    "tabpanel",
    "combobox",
    "listbox",
    "option",
    "grid",
    "row",
    "rowgroup",
    "gridcell",
    "columnheader",
    "rowheader",
    "menu",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "textbox",
    "searchbox",
    "checkbox",
    "radio",
    "radiogroup",
    "switch",
    "separator",
    "tooltip",
    "progressbar",
    "dialog",
];
const ARIA_NUMBER: &[&str] = &[
    "aria-valuemin",
    "aria-valuemax",
    "aria-valuenow",
    "aria-rowcount",
    "aria-colcount",
    "aria-rowindex",
    "aria-colindex",
    "aria-setsize",
    "aria-posinset",
];
fn aria_enum(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "aria-live" => &["off", "polite", "assertive"],
        "aria-relevant" => &[
            "additions",
            "removals",
            "text",
            "all",
            "additions removals",
            "additions text",
            "removals additions",
            "removals text",
            "text additions",
            "text removals",
            "additions removals text",
            "additions text removals",
            "removals additions text",
            "removals text additions",
            "text additions removals",
            "text removals additions",
        ],
        "aria-checked" | "aria-pressed" => &["true", "false", "mixed"],
        "aria-orientation" => &["horizontal", "vertical"],
        "aria-autocomplete" => &["none", "inline", "list", "both"],
        "aria-haspopup" => &["false", "menu", "listbox", "tree", "grid", "dialog"],
        "aria-sort" => &["none", "ascending", "descending", "other"],
        "aria-current" => &["false", "page", "step", "location", "date", "time", "true"],
        "aria-invalid" => &["false", "true", "grammar", "spelling"],
        _ => return None,
    })
}
pub(crate) fn dynamic_accepts(program: &Program, tag: &str, name: &str, ty: &Type) -> Option<bool> {
    if tag == "option" && name == "value" {
        return Some(key_type(program, ty));
    }
    if name == "option" {
        return Some(key_type(program, ty));
    }
    aria_enum(name).map(|allowed|matches!(crate::values::scalar(program,ty),Some(crate::values::Scalar::Enum{values}) if values.iter().all(|v|allowed.contains(&v.as_str()))))
}

fn boolean(tag: &str, name: &str) -> bool {
    match name {
        "hidden" | "inert" | "spellcheck" => true,
        "disabled" => [
            "button", "input", "textarea", "select", "fieldset", "optgroup", "option",
        ]
        .contains(&tag),
        "required" => ["input", "textarea", "select"].contains(&tag),
        "multiple" => tag == "select",
        "readonly" => ["input", "textarea"].contains(&tag),
        "indeterminate" => tag == "input",
        "open" => tag == "details",
        _ => false,
    }
}
fn numeric(tag: &str, name: &str) -> bool {
    match tag {
        "progress" => ["value", "max"].contains(&name),
        "meter" => ["value", "min", "max", "low", "high", "optimum"].contains(&name),
        _ => false,
    }
}
fn static_attribute(tag: &str, name: &str, value: &str) -> Result<(), Diagnostic> {
    if value.len() > crate::limits::attribute_bytes() {
        return Err(err(
            "VALUE_SIZE",
            "static native attribute exceeds 4096 UTF-8 bytes; shorten the value",
        ));
    }
    let valid = if boolean(tag, name) || ARIA_BOOL.contains(&name) {
        ["true", "false"].contains(&value)
    } else if numeric(tag, name) || ARIA_NUMBER.contains(&name) {
        value.parse::<f64>().is_ok_and(f64::is_finite)
    } else if let Some(values) = aria_enum(name) {
        values.contains(&value)
    } else {
        match name {
            "scroll-root"
                if [
                    "div", "section", "article", "aside", "nav", "ul", "ol", "pre",
                ]
                .contains(&tag) =>
            {
                ["true", "false"].contains(&value)
            }
            "alt" if tag == "img" => true,
            "loading" if tag == "img" => ["eager", "lazy"].contains(&value),
            "width" | "height" if tag == "img" => value.parse::<u32>().is_ok_and(|v| {
                (1..=crate::limits::native_image_dimension()).contains(&(v as usize))
            }),
            "role" if ROLES.contains(&value) => true,
            "aria-valuetext" => true,
            "type" if tag == "input" && ["password", "range", "radio"].contains(&value) => true,
            "group" if tag == "input" => crate::css::identifier(value),
            "min" | "max" | "step" if tag == "input" => {
                !value.is_empty()
                    && value.len() <= crate::limits::native_constraint_bytes()
                    && !value.chars().any(char::is_whitespace)
            }
            "label" if tag == "optgroup" => !value.trim().is_empty(),
            "autocomplete" if ["input", "textarea", "select", "form"].contains(&tag) => {
                autocomplete(value, tag == "form")
            }
            "minlength" | "maxlength" if ["input", "textarea"].contains(&tag) => {
                value.bytes().all(|b| b.is_ascii_digit())
                    && value
                        .parse::<u32>()
                        .is_ok_and(|v| v as usize <= crate::limits::native_text_length())
            }
            "inputmode" if ["input", "textarea"].contains(&tag) => [
                "none", "text", "decimal", "numeric", "tel", "search", "email", "url",
            ]
            .contains(&value),
            "enterkeyhint" if ["input", "textarea"].contains(&tag) => {
                ["enter", "done", "go", "next", "previous", "search", "send"].contains(&value)
            }
            _ => return legacy::static_attribute(tag, name, value),
        }
    };
    if !valid {
        return Err(err(
            "UIX_ATTRIBUTE",
            "invalid native attribute; use an admitted literal value",
        ));
    }
    Ok(())
}
fn dynamic_type(tag: &str, input_type: &str, name: &str) -> Result<Type, Diagnostic> {
    if name == "tabindex" && tag != "dialog" && !legacy::svg_non_interactive_tag(tag) {
        return Ok(Type::Number);
    }
    if tag == "img" {
        if name == "src" {
            return Ok(Type::Asset(crate::assets::bundle::AssetKind::Image));
        }
        if name == "alt" {
            return Ok(Type::Text);
        }
        if ["width", "height"].contains(&name) {
            return Ok(Type::Number);
        }
    }
    if (tag, input_type, name) == ("input", "radio", "option") {
        return Ok(Type::Text);
    }
    if aria_enum(name).is_some() || name == "aria-valuetext" {
        return Ok(Type::Text);
    }
    if (tag, input_type, name) == ("input", "range", "value") {
        return Ok(Type::Number);
    }
    if boolean(tag, name) || ARIA_BOOL.contains(&name) {
        return Ok(Type::Bool);
    }
    if numeric(tag, name) || ARIA_NUMBER.contains(&name) {
        return Ok(Type::Number);
    }
    legacy::dynamic_type(tag, input_type, name)
}
fn binding_type(tag: &str, input_type: &str, property: &str) -> Result<Type, Diagnostic> {
    if (tag, input_type, property) == ("input", "radio", "selected") {
        return Ok(Type::Option(Box::new(Type::Text)));
    }
    if (tag, input_type, property) == ("input", "range", "value") {
        return Ok(Type::Number);
    }
    if (tag, input_type, property) == ("input", "password", "value") {
        return Ok(Type::Text);
    }
    legacy::binding_type(tag, input_type, property)
}
fn event(tag: &str, button_type: &str, event: &str) -> Result<(), Diagnostic> {
    if legacy::svg_non_interactive_tag(tag) {
        return Err(err(
            "DOM_EVENT",
            "interaction is incompatible with this element",
        ));
    }
    if event == "anchorlost" && ["aside", "div", "section"].contains(&tag) {
        return Ok(());
    }
    if event == "textkeydown" && ["input", "textarea"].contains(&tag) {
        return Ok(());
    }
    if tag == "img" && ["load", "error"].contains(&event) {
        return Ok(());
    }
    if ["focuswithin", "observe", "pointerenter", "pointerleave"].contains(&event) {
        return Ok(());
    }
    if (tag == "form" && event == "invalid")
        || (["input", "textarea"].contains(&tag) && event == "valuerejected")
    {
        return Ok(());
    }
    if tag == "details" && event == "toggle" {
        return Ok(());
    }
    legacy::event(tag, button_type, event)
}
fn structure(
    tag: &str,
    attributes: &[Attribute],
    children: bool,
    in_form: bool,
) -> Result<(), Diagnostic> {
    legacy::structure_mode(tag, attributes, children, in_form, true)?;
    super::native_aria::validate(tag, attributes)?;
    let has = |name: &str| attributes.iter().any(|a| a.name() == name);
    if has("on:textkeydown") {
        let input_type = crate::template::static_attr(attributes, "type").unwrap_or("text");
        if !(tag == "textarea"
            || tag == "input"
                && ["text", "search", "email", "tel", "url", "password"].contains(&input_type))
        {
            return Err(err(
                "DOM_EVENT",
                "textkeydown requires a native text input or textarea",
            ));
        }
        if has("on:keydown") {
            return Err(err(
                "DOM_EVENT",
                "keydown and textkeydown share one native handler slot",
            ));
        }
    }
    if tag == "img"
        && (children
            || !has("alt")
            || !attributes
                .iter()
                .any(|a| matches!(a, Attribute::Dynamic{name,..} if name=="src")))
    {
        return Err(err(
            "UIX_IMAGE",
            "img requires src={asset<image>}, alt, and no children",
        ));
    }
    if tag == "option" && !has("value") {
        return Err(err(
            "UIX_SELECTION",
            "option requires an explicit typed value key",
        ));
    }
    if tag == "select"
        && has("multiple")
        && !attributes
            .iter()
            .any(|a| matches!(a,Attribute::Bind{property,..} if property=="value"))
    {
        return Err(err(
            "UIX_SELECTION",
            "multiple select requires bind:value to a list of typed keys",
        ));
    }
    if tag == "details"
        && !attributes
            .iter()
            .any(|a| matches!(a,Attribute::Dynamic{name,..} if name=="open"))
    {
        return Err(err(
            "UIX_CONTROL",
            "details requires open={boolean}; handle on:toggle to accept user changes",
        ));
    }
    if tag == "meter" && !has("value") {
        return Err(err(
            "UIX_BOUNDS",
            "meter requires a finite value within its bounds",
        ));
    }
    let input_type = legacy::static_attr(attributes, "type").unwrap_or("text");
    if tag == "input" && input_type == "range" && has("required") {
        return Err(err(
            "UIX_ATTRIBUTE",
            "required is not applicable to range inputs",
        ));
    }
    let text_input = ["text", "search", "email", "tel", "url", "password"].contains(&input_type);
    if tag == "input"
        && ((has("minlength") || has("maxlength")) && !text_input
            || has("readonly") && ["checkbox", "radio", "range"].contains(&input_type)
            || (has("min") || has("max") || has("step"))
                && ![
                    "number",
                    "range",
                    "date",
                    "time",
                    "datetime-local",
                    "month",
                    "week",
                ]
                .contains(&input_type))
    {
        return Err(err(
            "UIX_ATTRIBUTE",
            "native edit constraint does not apply to this input type; use text length constraints on text inputs and numeric bounds on numeric inputs",
        ));
    }
    if tag == "input"
        && input_type == "radio"
        && (!has("group")
            || !has("option")
            || !attributes
                .iter()
                .any(|a| matches!(a,Attribute::Bind{property,..} if property=="selected")))
    {
        return Err(err(
            "UIX_SELECTION",
            "radio requires a static group, option={key} and bind:selected={option_state}",
        ));
    }
    if has("group") && (tag != "input" || input_type != "radio") {
        return Err(err("UIX_SELECTION", "group is reserved for radio inputs"));
    }
    if tag == "input"
        && ((has("indeterminate") && input_type != "checkbox")
            || (has("readonly") && input_type == "checkbox"))
    {
        return Err(err(
            "UIX_ATTRIBUTE",
            "attribute is incompatible with input type; use indeterminate only on checkbox and readonly only on editable text or numeric controls",
        ));
    }
    let bound = |name| legacy::static_attr(attributes, name).and_then(|v| v.parse::<u32>().ok());
    if let (Some(min), Some(max)) = (bound("minlength"), bound("maxlength"))
        && min > max
    {
        return Err(err(
            "UIX_BOUNDS",
            "minlength exceeds maxlength; use ordered UTF-16 limits",
        ));
    }
    let number = |name| legacy::static_attr(attributes, name).and_then(|v| v.parse::<f64>().ok());
    if tag == "input" {
        for name in ["min", "max"] {
            if let Some(s) = legacy::static_attr(attributes, name)
                && super::native_dates::value(input_type, s).is_none()
            {
                return Err(err(
                    "UIX_BOUNDS",
                    "invalid native bound; use the input type's canonical date/time or finite numeric format",
                ));
            }
        }
        if let Some(step) = legacy::static_attr(attributes, "step")
            && step != "any"
            && !step.parse::<f64>().is_ok_and(|v| {
                v.is_finite()
                    && v > 0.0
                    && (!["date", "month", "week"].contains(&input_type) || v.fract() == 0.0)
            })
        {
            return Err(err(
                "UIX_BOUNDS",
                "step requires a positive finite interval (whole units for date/month/week) or any",
            ));
        }
        let bounds = legacy::static_attr(attributes, "min")
            .and_then(|s| super::native_dates::value(input_type, s))
            .zip(
                legacy::static_attr(attributes, "max")
                    .and_then(|s| super::native_dates::value(input_type, s)),
            );
        if bounds.is_some_and(|(min, max)| min > max) {
            return Err(err(
                "UIX_BOUNDS",
                "minimum exceeds maximum; use ordered native bounds",
            ));
        }
    }
    if tag == "progress"
        && (number("max").is_some_and(|v| v <= 0.0) || number("value").is_some_and(|v| v < 0.0))
    {
        return Err(err(
            "UIX_BOUNDS",
            "progress requires positive max and nonnegative value",
        ));
    }
    if tag == "input"
        && input_type == "number"
        && (number("step").is_some_and(|v| v <= 0.0)
            || number("min")
                .zip(number("max"))
                .is_some_and(|(min, max)| min > max))
    {
        return Err(err(
            "UIX_BOUNDS",
            "number input requires ordered bounds and positive step",
        ));
    }
    Ok(())
}

pub(crate) fn warnings(nodes: &[crate::ir::Node], out: &mut Vec<Diagnostic>) {
    warnings_in(nodes, out, false);
}

fn warnings_in(nodes: &[crate::ir::Node], out: &mut Vec<Diagnostic>, conditional: bool) {
    use crate::ir::Node;
    for node in nodes {
        let warning = |code, message| {
            node.origins().iter().fold(
                Diagnostic::warning(code, message, node.span()),
                |warning, origin| warning.related_span("expanded from here", origin.span),
            )
        };
        match node {
            Node::Element {
                attributes,
                dynamic,
                children,
                ..
            } => {
                let may_announce = if let Some(live) = attributes.get("aria-live") {
                    live != "off"
                } else if let Some(live) = dynamic.get("aria-live") {
                    !matches!(&live.kind, crate::ir::ExprKind::Literal(crate::ast::Value::Text(value)) if value == "off")
                } else if let Some(role) = dynamic.get("role") {
                    match &role.kind {
                        crate::ir::ExprKind::Literal(crate::ast::Value::Text(role)) => {
                            ["status", "alert", "log"].contains(&role.as_str())
                        }
                        _ => true,
                    }
                } else {
                    attributes
                        .get("role")
                        .is_some_and(|role| ["status", "alert", "log"].contains(&role.as_str()))
                };
                if conditional && may_announce {
                    out.push(warning("UIX_LIVE_REGION_CONDITIONAL", "keep the live region mounted and update its content after commit so assistive technology can observe the message.", ));
                }
                warnings_in(children, out, conditional);
            }
            Node::If { yes, no, .. } => {
                warnings_in(yes, out, true);
                warnings_in(no, out, true);
            }
            Node::Each { children, .. } => warnings_in(children, out, true),
            Node::Scope { children, .. } | Node::Fragment { children, .. } => {
                warnings_in(children, out, conditional)
            }
            Node::Slot { fallback, .. } => warnings_in(fallback, out, conditional),
            _ => (),
        }
    }
}

pub(crate) fn attributes(
    tag: &str,
    attrs: &[Attribute],
    work: &mut usize,
    plans: &mut std::collections::BTreeMap<(String, String, String), String>,
) -> Result<Vec<(String, String)>, Diagnostic> {
    let mut normalized = vec![];
    if tag == "input"
        && legacy::static_attr(attrs, "type").is_some_and(|t| ["range", "number"].contains(&t))
    {
        for name in ["min", "max", "step"] {
            if let Some(s) = legacy::static_attr(attrs, name)
                && s != "any"
                && let Ok(value) = s.parse::<f64>()
            {
                normalized.push((name.into(), value.to_string()));
            }
        }
    }
    if tag == "input" && legacy::static_attr(attrs, "type") == Some("range") {
        let get = |name| {
            legacy::static_attr(attrs, name).ok_or_else(|| {
                err(
                    "UIX_RANGE",
                    "range requires static min, max and step; specify all three bounds",
                )
            })
        };
        let key = (
            get("min")?.to_owned(),
            get("max")?.to_owned(),
            get("step")?.to_owned(),
        );
        let plan = if let Some(plan) = plans.get(&key) {
            plan.clone()
        } else {
            let plan = super::native_range::plan_bounded(&key.0, &key.1, &key.2, work)?;
            let encoded = serde_json::to_string(&plan).expect("range plan");
            plans.insert(key, encoded.clone());
            encoded
        };
        normalized.push(("native:range".into(), plan));
    }
    Ok(normalized)
}

fn key_type(program: &Program, ty: &Type) -> bool {
    ty == &Type::Text
        || matches!(
            crate::values::scalar(program, ty),
            Some(crate::values::Scalar::Enum { .. })
        )
}

fn autocomplete(value: &str, form: bool) -> bool {
    if value.len() > crate::limits::autocomplete_attribute_bytes() {
        return false;
    }
    let value = value.to_ascii_lowercase();
    let mut tokens = value.split_ascii_whitespace().peekable();
    if ["on", "off"].contains(&value.as_str()) {
        return true;
    }
    if form {
        return false;
    }
    if tokens.peek().is_some_and(|s| s.starts_with("section-")) {
        let section = tokens.next().unwrap();
        if section.len() == 8
            || !section[8..]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return false;
        }
    }
    if tokens
        .peek()
        .is_some_and(|s| ["shipping", "billing"].contains(s))
    {
        tokens.next();
    }
    let contact = tokens
        .peek()
        .is_some_and(|s| ["home", "work", "mobile", "fax", "pager"].contains(s));
    if contact {
        tokens.next();
    }
    let Some(field) = tokens.next() else {
        return false;
    };
    let contact_fields = [
        "tel",
        "tel-country-code",
        "tel-national",
        "tel-area-code",
        "tel-local",
        "tel-local-prefix",
        "tel-local-suffix",
        "tel-extension",
        "email",
        "impp",
    ];
    let fields = [
        "name",
        "honorific-prefix",
        "given-name",
        "additional-name",
        "family-name",
        "honorific-suffix",
        "nickname",
        "username",
        "new-password",
        "current-password",
        "one-time-code",
        "organization-title",
        "organization",
        "street-address",
        "address-line1",
        "address-line2",
        "address-line3",
        "address-level4",
        "address-level3",
        "address-level2",
        "address-level1",
        "country",
        "country-name",
        "postal-code",
        "cc-name",
        "cc-given-name",
        "cc-additional-name",
        "cc-family-name",
        "cc-number",
        "cc-exp",
        "cc-exp-month",
        "cc-exp-year",
        "cc-csc",
        "cc-type",
        "transaction-currency",
        "transaction-amount",
        "language",
        "bday",
        "bday-day",
        "bday-month",
        "bday-year",
        "sex",
        "url",
        "photo",
    ];
    if !(contact_fields.contains(&field) || !contact && fields.contains(&field)) {
        return false;
    }
    match tokens.next() {
        None => true,
        Some("webauthn") => tokens.next().is_none(),
        _ => false,
    }
}
pub(crate) fn binding_accepts(
    program: &Program,
    tag: &str,
    input: &str,
    property: &str,
    ty: &Type,
    attrs: &[Attribute],
) -> Option<bool> {
    if tag == "textarea"
        && property == "value"
        && (ty == &Type::DocText || matches!(ty, Type::Option(t) if **t==Type::DocText))
    {
        return Some(true);
    }
    if tag == "select" && property == "value" {
        return Some(if attrs.iter().any(|a| a.name() == "multiple") {
            matches!(ty,Type::List(key) if key_type(program,key))
        } else {
            key_type(program, ty)
        });
    }
    if (tag, input, property) == ("input", "radio", "selected") {
        return Some(matches!(ty,Type::Option(key) if key_type(program,key)));
    }
    None
}
pub(crate) fn radio(
    binding: Option<&crate::ir::Binding>,
    dynamic: &std::collections::BTreeMap<String, crate::ir::Expr>,
) -> Result<(), Diagnostic> {
    if let Some(binding) = binding
        && binding.property == "selected"
    {
        let Some(option) = dynamic.get("option") else {
            return Err(err("UIX_SELECTION", "radio requires an option expression"));
        };
        if binding.value.ty != Type::Option(Box::new(option.ty.clone())) {
            return Err(err(
                "UIX_SELECTION",
                "radio option must have the group's exact key type",
            ));
        }
    }
    Ok(())
}

/// Validate knowable parent/descendant constraints. Branch-dependent ordering is
/// revalidated against the fully evaluated candidate before browser mutation.
pub(crate) fn content(
    nodes: &[crate::ir::Node],
    parent: Option<&str>,
    interactive: bool,
) -> Result<(), Diagnostic> {
    content_context(nodes, parent, interactive, true)
}
pub(crate) fn definition_content(nodes: &[crate::ir::Node]) -> Result<(), Diagnostic> {
    content_context(nodes, None, false, false)
}
fn content_context(
    nodes: &[crate::ir::Node],
    parent: Option<&str>,
    interactive: bool,
    parent_known: bool,
) -> Result<(), Diagnostic> {
    use crate::ir::Node;
    let fail = || {
        err(
            "UIX_CONTENT",
            "invalid native content relationship; move legend/summary first under its owner, options under select/optgroup, and interactive controls outside button/option",
        )
    };
    let mut fixed_first = true;
    for node in nodes {
        match node {
            Node::Element {
                tag,
                attributes,
                events,
                dynamic,
                children,
                ..
            } => {
                let invalid = match tag.as_str() {
                    "legend" => parent_known && parent != Some("fieldset") || !fixed_first,
                    "summary" => parent_known && parent != Some("details") || !fixed_first,
                    "option" => parent_known && !matches!(parent, Some("select" | "optgroup")),
                    "optgroup" => parent_known && parent != Some("select"),
                    _ => false,
                };
                if invalid
                    || parent == Some("select") && !matches!(tag.as_str(), "option" | "optgroup")
                    || parent == Some("optgroup") && tag != "option"
                    || interactive
                        && ([
                            "button", "input", "select", "textarea", "a", "summary", "details",
                            "dialog",
                        ]
                        .contains(&tag.as_str())
                            || events.keys().any(|event| {
                                tag != "img" || !["load", "error"].contains(&event.as_str())
                            })
                            || attributes.contains_key("tabindex")
                            || dynamic.contains_key("tabindex")
                            || attributes.contains_key("focus-on-mount")
                            || dynamic.contains_key("focus-on-mount")
                            || attributes.contains_key("autofocus")
                            || dynamic.contains_key("autofocus"))
                {
                    return Err(node
                        .origins()
                        .iter()
                        .fold(fail().at_span(node.span()), |error, origin| {
                            error.related_span("expanded from here", origin.span)
                        }));
                }
                content_context(
                    children,
                    Some(tag),
                    interactive
                        || ["button", "option"].contains(&tag.as_str())
                        || attributes.get("role").is_some_and(|role| role == "option"),
                    true,
                )?;
                fixed_first = false;
            }
            Node::If { yes, no, .. } => {
                content_context(yes, parent, interactive, parent_known)?;
                content_context(no, parent, interactive, parent_known)?;
            }
            Node::Each { children, .. }
            | Node::Scope { children, .. }
            | Node::Fragment { children, .. } => {
                content_context(children, parent, interactive, parent_known)?
            }
            Node::Slot { fallback, .. } => {
                content_context(fallback, parent, interactive, parent_known)?
            }
            Node::Text { .. } => fixed_first = false,
            Node::Host { .. } if interactive => {
                return Err(fail().at_span(node.span()));
            }
            _ => (),
        }
    }
    Ok(())
}

#[cfg(test)]
mod warning_tests {
    use super::*;

    #[test]
    fn warnings_walk_slot_fallbacks_and_conservatively_handle_dynamic_roles() {
        let program = crate::parser::parse(
            r#"app "Warnings" {layout workspace;
          actor main {state role:text="status";state password:text="";
          view{<p title={role}>Saved</p><input type="password" bind:value={password}>}}}"#,
        )
        .unwrap();
        let policy: crate::check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
        let checked = crate::check::check_profile(&program, &policy, Profile::Uix1).unwrap();
        let mut children = checked.ir.actors[0].view.clone();
        let crate::ir::Node::Element { dynamic, .. } = &mut children[0] else {
            panic!()
        };
        // Dynamic roles are not admitted from source today. Exercise the warning
        // visitor at the IR boundary without broadening attribute admission.
        let role = dynamic.remove("title").unwrap();
        dynamic.insert("role".into(), role);
        let slot = crate::ir::Node::Slot {
            span: program.span,
            origins: vec![],
            name: "content".into(),
            arguments: Default::default(),
            fallback: children,
        };
        let mut warnings = vec![];
        warnings_in(&[slot], &mut warnings, true);
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "UIX_LIVE_REGION_CONDITIONAL")
        );
        // A password input raises no warning of its own: masking was only
        // ever a statement about the removed labels.
        assert!(
            warnings
                .iter()
                .all(|warning| warning.code == "UIX_LIVE_REGION_CONDITIONAL"),
            "{warnings:?}"
        );
        let invalid = crate::parser::parse(r#"app "Rejected" {layout workspace;actor main {state role:text="status";view{<p role={role}>Message</p>}}}"#).unwrap();
        assert_eq!(
            crate::check::check_profile(&invalid, &policy, Profile::Uix1)
                .err()
                .unwrap()
                .code,
            "DOM_ATTRIBUTE"
        );
    }
}
