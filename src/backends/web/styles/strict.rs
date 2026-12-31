//! Opt-in static CSS security admission (`--strict-css`).
//!
//! Enforces:
//! - Rejects attribute-value exfiltration selectors (`^=`, `$=`, `*=`, `~=`, `|=`
//!   and exact-value matching on data/value-carrying attributes such as `value`,
//!   `data-secret`, `href`, `src`, `title`, `placeholder`).
//! - Rejects external unapproved `url(...)` references (admitting only bundled
//!   local assets and declared font pins).
//! - Restricts `position: fixed` and arbitrary `z-index` layering to explicitly
//!   declared overlay/dialog elements or overlay/dialog slots.
//! - Admits safe `@keyframes`, CSS `transition`, `@container` queries, and CSS
//!   logical properties (`margin-inline`, `padding-block`, `inset-inline`, etc.).

use crate::{
    Diagnostic,
    ast::{LayoutNode, Program, Span, Style, StyleScope},
};

use super::{scoped::scope_token, syntax};

/// Attributes whose exact values may safely be matched in `--strict-css`
/// selectors (ARIA/semantic control states and compiler-controlled scope/drag
/// attributes, never user-supplied text/secret attributes like `value` or
/// arbitrary `data-*`).
const SAFE_VALUE_MATCH_ATTRS: &[&str] = &[
    "class",
    "id",
    "role",
    "type",
    "open",
    "popover",
    "hidden",
    "inert",
    "disabled",
    "checked",
    "readonly",
    "required",
    "multiple",
    "data-selected",
    "data-dragging",
    "data-drag-over",
    "data-w-s",
    "data-wodget-slot",
    "data-compartment",
];

fn collect_declared_overlay_slots<'a>(
    nodes: &'a [LayoutNode],
    out: &mut std::collections::BTreeSet<&'a str>,
) {
    for node in nodes {
        match node {
            LayoutNode::Element { children, .. } => {
                collect_declared_overlay_slots(children, out);
            }
            LayoutNode::ActorSlot {
                name,
                overlay: true,
                ..
            } => {
                out.insert(name.as_str());
            }
            LayoutNode::ActorSlot { overlay: false, .. } | LayoutNode::Text { .. } => {}
        }
    }
}

/// Validates all styles in `program` under `--strict-css`.
pub fn validate_program(program: &Program) -> Result<(), Diagnostic> {
    validate_rules(program).map_err(|diag| {
        let hint = match diag.code.as_str() {
            "STRICT_CSS_EXTERNAL_URL" => "Use a declared local asset or font.",
            "STRICT_CSS_ATTR_SELECTOR" | "STRICT_CSS_SELECTOR" => {
                "Use a class selector scoped to the component or actor."
            }
            "STRICT_CSS_POSITION_FIXED" => {
                "Use normal layout or move the fixed element to a declared overlay slot."
            }
            "STRICT_CSS_Z_INDEX" => {
                "Use a bounded local stacking value or a declared overlay slot."
            }
            _ => return diag,
        };
        diag.with_quick_fix(hint)
    })
}

fn validate_rules(program: &Program) -> Result<(), Diagnostic> {
    // Only slots explicitly declared `<actor-slot name="..." overlay="true" />`
    // in the static layout receive overlay/layering privileges (never substring
    // heuristics on slot names).
    let mut overlay_slots = std::collections::BTreeSet::new();
    collect_declared_overlay_slots(&program.layout_nodes, &mut overlay_slots);

    // An actor's scoped rules receive overlay privileges only when the actor
    // mounts exclusively into declared `overlay="true"` slot(s). If a
    // multi-surface actor targets any non-overlay slot, its actor-wide rules
    // cannot rely on overlay-slot permission.
    let overlay_actor_tokens: std::collections::BTreeSet<String> = program
        .actors
        .iter()
        .filter(|actor| {
            !actor.surfaces.is_empty()
                && actor
                    .surfaces
                    .iter()
                    .all(|surface| overlay_slots.contains(surface.slot.as_str()))
        })
        .map(|actor| scope_token("actor", &actor.name))
        .collect();

    // Collect all custom property definitions from the shared model (light/dark
    // tokens, ordinary/scoped style rules, and `@parameter` declarations) so
    // `position: var(--...)` and `z-index: var(--...)` cannot bypass strict CSS
    // enforcement via indirection.
    let mut vars: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for def in super::collect_custom_properties(&program.styles, &program.tokens) {
        vars.entry(def.name).or_default().push(def.value);
    }

    for style in &program.styles {
        if style.parameter.is_some() {
            continue;
        }
        if style.keyframes.is_none() {
            validate_strict_selector(&style.selector, style.selector_span)?;
        }
        let allows_overlay = rule_targets_overlay(style, &overlay_slots, &overlay_actor_tokens);
        for (idx, (key, value)) in style.properties.iter().enumerate() {
            let span = style.property_spans.get(idx).copied().unwrap_or(style.span);
            validate_strict_property(key, value, &vars, allows_overlay, span)?;
        }
    }
    Ok(())
}

/// Validates a raw CSS string directly under `--strict-css` rules (catching
/// exfiltration selectors and external `url(...)` before or alongside standard
/// CSS validation).
pub fn validate_raw_css(source: &str, allowed_local_assets: &[&str]) -> Result<(), Diagnostic> {
    // Scan for `url(...)` calls anywhere in the raw stylesheet.
    let lower = source.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(pos) = lower[cursor..].find("url(") {
        let start = cursor + pos + 4;
        let rest = &source[start..];
        let end = rest.find(')').ok_or_else(|| {
            Diagnostic::new(
                "STRICT_CSS_EXTERNAL_URL",
                "unterminated url(...) in CSS under --strict-css",
                1,
                1,
            )
        })?;
        let target = rest[..end].trim().trim_matches(|c| c == '"' || c == '\'');
        if !is_approved_local_url(target, allowed_local_assets) {
            return Err(Diagnostic::new(
                "STRICT_CSS_EXTERNAL_URL",
                format!(
                    "external or unapproved url({target}) is rejected under --strict-css; only bundled local assets or declared font pins are admitted"
                ),
                1,
                1,
            ));
        }
        cursor = start + end + 1;
    }

    // Scan bracketed attribute selectors for exfiltration operators (`^=`, `$=`, `*=`, `~=`, `|=`)
    // and disallowed value matchers even before standard selector syntax rejects them.
    let mut rest = source;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        if let Some(close) = after.find(']') {
            let attr_expr = after[..close].trim();
            check_attribute_selector_token(attr_expr, Span::default())?;
            rest = &after[close + 1..];
        } else {
            break;
        }
    }
    Ok(())
}

fn is_approved_local_url(target: &str, allowed_local_assets: &[&str]) -> bool {
    if target.is_empty() {
        return false;
    }
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("//")
        || lower.starts_with("data:")
        || lower.starts_with("javascript:")
        || lower.starts_with("blob:")
        || lower.starts_with("file:")
        || target.contains("..")
    {
        return false;
    }
    allowed_local_assets.contains(&target)
}

fn validate_strict_selector(selector: &str, span: Span) -> Result<(), Diagnostic> {
    let groups = syntax::split(selector, ',').map_err(|e| e.at_span(span))?;
    for group in groups {
        let mut rest = group.trim();
        while let Some(open) = rest.find('[') {
            let tail = &rest[open + 1..];
            let close = syntax::until(tail, ']')
                .map_err(|e| e.at_span(span))?
                .ok_or_else(|| {
                    Diagnostic::new(
                        "STRICT_CSS_SELECTOR",
                        "unterminated attribute selector",
                        0,
                        0,
                    )
                    .at_span(span)
                })?;
            check_attribute_selector_token(tail[..close].trim(), span)?;
            rest = &tail[close + 1..];
        }
    }
    Ok(())
}

fn check_attribute_selector_token(attr_expr: &str, span: Span) -> Result<(), Diagnostic> {
    for op in ["^=", "$=", "*=", "~=", "|="] {
        if attr_expr.contains(op) {
            return Err(Diagnostic::new(
                "STRICT_CSS_ATTR_SELECTOR",
                format!(
                    "attribute-value exfiltration selector `[{attr_expr}]` using `{op}` is rejected under --strict-css"
                ),
                0,
                0,
            )
            .at_span(span));
        }
    }
    if let Some((raw_name, _raw_value)) = attr_expr.split_once('=') {
        let name = raw_name.trim().to_ascii_lowercase();
        let allowed = SAFE_VALUE_MATCH_ATTRS.contains(&name.as_str()) || name.starts_with("aria-");
        if !allowed {
            return Err(Diagnostic::new(
                "STRICT_CSS_ATTR_SELECTOR",
                format!(
                    "attribute-value selector `[{attr_expr}]` on `{name}` is rejected under --strict-css to prevent CSS exfiltration"
                ),
                0,
                0,
            )
            .at_span(span));
        }
    }
    Ok(())
}

fn rightmost_compound(selector: &str) -> &str {
    let bytes = selector.as_bytes();
    let mut depth_paren = 0usize;
    let mut depth_bracket = 0usize;
    let mut quote: Option<u8> = None;
    let mut last_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            i += 1;
            continue;
        }
        match b {
            b'(' => depth_paren += 1,
            b')' => depth_paren = depth_paren.saturating_sub(1),
            b'[' => depth_bracket += 1,
            b']' => depth_bracket = depth_bracket.saturating_sub(1),
            _ if depth_paren == 0
                && depth_bracket == 0
                && (b.is_ascii_whitespace() || matches!(b, b'>' | b'+' | b'~')) =>
            {
                while i < bytes.len()
                    && (bytes[i].is_ascii_whitespace() || matches!(bytes[i], b'>' | b'+' | b'~'))
                {
                    i += 1;
                }
                if i < bytes.len() {
                    last_start = i;
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    selector[last_start..].trim()
}

fn find_matching_delim(bytes: &[u8], start: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn is_positive_popover_attr(attr_inner: &str) -> bool {
    let inner = attr_inner.trim();
    if inner.is_empty() {
        return false;
    }
    let name_end = inner
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or(inner.len());
    let attr_name = &inner[..name_end];
    if !attr_name.eq_ignore_ascii_case("popover") {
        return false;
    }
    let rest = inner[name_end..].trim_start();
    // Accept `[popover]` presence or exact `[popover="auto"|"manual"|"hint"]` match only.
    if rest.is_empty() {
        return true;
    }
    let Some(raw_val) = rest.strip_prefix('=') else {
        return false;
    };
    let val = raw_val.trim();
    let unquoted = if val.starts_with(['"', '\'']) {
        if val.len() < 2 || !val.ends_with(val.chars().next().unwrap()) {
            return false;
        }
        &val[1..val.len() - 1]
    } else {
        val
    };
    matches!(
        unquoted.to_ascii_lowercase().as_str(),
        "auto" | "manual" | "hint"
    )
}

/// Parses a single rightmost compound selector into top-level simple selectors
/// and returns `true` ONLY when it positively targets a native top-layer
/// surface: a leading `dialog` type selector OR a top-level `[popover]` /
/// `[popover=...]` attribute selector.
///
/// Rejects negations (`:not(dialog)`, `:not([popover])`), relational pseudos
/// (`:has([popover])`), quoted attribute values (`[data-x="[popover]"]`),
/// non-popover attribute names (`[data-popover="true"]`), and class/descendant
/// spoofs.
fn compound_is_native_top_layer(compound: &str) -> bool {
    let trimmed = compound.trim();
    if trimmed.is_empty() {
        return false;
    }
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;

    // Optional leading type selector (stops at `.`, `#`, `[`, `:`).
    if !matches!(bytes[0], b'.' | b'#' | b'[' | b':') {
        let tag_end = trimmed.find(['.', '#', '[', ':']).unwrap_or(trimmed.len());
        if trimmed[..tag_end].eq_ignore_ascii_case("dialog") {
            return true;
        }
        i = tag_end;
    }

    // Parse remaining top-level simple selectors in this compound.
    while i < bytes.len() {
        match bytes[i] {
            b'.' | b'#' => {
                i += 1;
                while i < bytes.len() && !matches!(bytes[i], b'.' | b'#' | b'[' | b':') {
                    i += 1;
                }
            }
            b'[' => {
                let Some(close) = find_matching_delim(bytes, i, b'[', b']') else {
                    return false;
                };
                if is_positive_popover_attr(&trimmed[i + 1..close]) {
                    return true;
                }
                i = close + 1;
            }
            b':' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b':' {
                    i += 1;
                }
                while i < bytes.len() && !matches!(bytes[i], b'(' | b'.' | b'#' | b'[' | b':') {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b'(' {
                    let Some(close) = find_matching_delim(bytes, i, b'(', b')') else {
                        return false;
                    };
                    i = close + 1;
                }
            }
            _ => return false,
        }
    }
    false
}

fn rule_targets_overlay(
    style: &Style,
    overlay_slots: &std::collections::BTreeSet<&str>,
    overlay_actor_tokens: &std::collections::BTreeSet<String>,
) -> bool {
    match &style.scope {
        Some(StyleScope::ActorIsolated { slots, .. } | StyleScope::Containment { slots, .. })
            if !slots.is_empty()
                && slots
                    .iter()
                    .all(|slot| overlay_slots.contains(slot.as_str())) =>
        {
            return true;
        }
        Some(StyleScope::Token(tok)) if overlay_actor_tokens.contains(tok) => {
            return true;
        }
        _ => {}
    }

    // Every comma-separated selector in the rule must have a rightmost (target)
    // compound that is a native top-layer surface (`dialog` or `[popover]`),
    // preventing class-name spoofing (`.ui-overlay`), `:not(dialog)`,
    // `[data-x="[popover]"]`, or descendant escapes (`dialog .spoof`).
    let Ok(groups) = syntax::split(&style.selector, ',') else {
        return false;
    };
    !groups.is_empty()
        && groups
            .iter()
            .all(|group| compound_is_native_top_layer(rightmost_compound(group)))
}

const MAX_STRICT_VAR_CANDIDATES: usize = 64;

/// Expands a CSS property value through any `var(--name[, fallback])` references
/// against `vars`.
///
/// Under `--strict-css`, custom properties may be defined in narrower selectors,
/// `@media` blocks, or dark themes and remain unset at runtime on another
/// element. Therefore whenever a `var(--name, fallback)` has a fallback, BOTH
/// all matching definitions in `vars` (case-sensitive `--Foo` != `--foo`) AND
/// the fallback expression are evaluated and checked. Returns `None` (fails
/// closed) if any referenced variable without fallback is undefined, any
/// fallback is empty, any branch is cyclic/unresolved, or candidate expansion
/// exceeds depth/count bounds.
fn resolve_possible_values(
    raw: &str,
    vars: &std::collections::BTreeMap<String, Vec<String>>,
    depth: usize,
    active: &mut std::collections::BTreeSet<String>,
) -> Option<Vec<String>> {
    if depth > crate::limits::css_variable_depth() {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.contains("var(") {
        return Some(vec![trimmed.to_owned()]);
    }
    // Only admit a single top-level `var(--name)` or `var(--name, fallback)`
    // expression whose closing `)` matches the opening `var(`; any complex or
    // mixed expression (e.g. `var(--a) var(--b)`) fails closed (`None`).
    if !lower.starts_with("var(") {
        return None;
    }
    let after_open = trimmed.get(4..)?;
    let close_pos = syntax::until(after_open, ')').ok()??;
    if close_pos + 1 != after_open.len() {
        return None;
    }
    let inner = &after_open[..close_pos];
    let (var_name_raw, fallback_raw) = match syntax::until(inner, ',').ok()? {
        Some(pos) => (&inner[..pos], Some(inner[pos + 1..].trim())),
        None => (inner, None),
    };
    let var_name = var_name_raw.trim();
    if !var_name.starts_with("--") || var_name.len() <= 2 || !active.insert(var_name.to_owned()) {
        return None;
    }

    let mut resolved = Vec::new();
    let mut ok = true;
    let has_defs = vars.get(var_name).is_some_and(|defs| !defs.is_empty());

    if let Some(defs) = vars.get(var_name) {
        for def in defs {
            match resolve_possible_values(def, vars, depth + 1, active) {
                Some(vals) => {
                    resolved.extend(vals);
                    if resolved.len() > MAX_STRICT_VAR_CANDIDATES {
                        ok = false;
                        break;
                    }
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
    }

    if ok && let Some(fb) = fallback_raw {
        match resolve_possible_values(fb, vars, depth + 1, active) {
            Some(vals) => {
                resolved.extend(vals);
                if resolved.len() > MAX_STRICT_VAR_CANDIDATES {
                    ok = false;
                }
            }
            None => ok = false,
        }
    } else if !has_defs {
        // Undefined custom property with no fallback -> fail closed.
        ok = false;
    }

    active.remove(var_name);
    if ok && !resolved.is_empty() {
        Some(resolved)
    } else {
        None
    }
}

fn validate_strict_property(
    key: &str,
    value: &str,
    vars: &std::collections::BTreeMap<String, Vec<String>>,
    allows_overlay: bool,
    span: Span,
) -> Result<(), Diagnostic> {
    if value.to_ascii_lowercase().contains("url(") {
        return Err(Diagnostic::new(
            "STRICT_CSS_EXTERNAL_URL",
            format!(
                "unapproved url(...) in `{key}: {value}` is rejected under --strict-css; use declared font/asset pins"
            ),
            0,
            0,
        )
        .at_span(span));
    }
    if key.eq_ignore_ascii_case("position") && !allows_overlay {
        let mut active = std::collections::BTreeSet::new();
        let Some(candidates) = resolve_possible_values(value, vars, 0, &mut active) else {
            return Err(Diagnostic::new(
                "STRICT_CSS_POSITION_FIXED",
                format!(
                    "unresolved `position: {value}` is rejected outside declared overlay/dialog elements or overlay slots under --strict-css"
                ),
                0,
                0,
            )
            .at_span(span));
        };
        if candidates
            .iter()
            .any(|v| v.trim().eq_ignore_ascii_case("fixed"))
        {
            return Err(Diagnostic::new(
                "STRICT_CSS_POSITION_FIXED",
                "`position: fixed` is restricted to declared overlay/dialog elements or overlay slots under --strict-css",
                0,
                0,
            )
            .at_span(span));
        }
    }
    if key.eq_ignore_ascii_case("z-index") && !allows_overlay {
        let mut active = std::collections::BTreeSet::new();
        let Some(candidates) = resolve_possible_values(value, vars, 0, &mut active) else {
            return Err(Diagnostic::new(
                "STRICT_CSS_Z_INDEX",
                format!(
                    "unresolved `z-index: {value}` is restricted to declared overlay/dialog elements or overlay slots under --strict-css"
                ),
                0,
                0,
            )
            .at_span(span));
        };
        for cand in candidates {
            let v = cand.trim();
            let v_lower = v.to_ascii_lowercase();
            let trivial = matches!(v_lower.as_str(), "auto" | "0" | "1");
            if !trivial {
                return Err(Diagnostic::new(
                    "STRICT_CSS_Z_INDEX",
                    format!(
                        "arbitrary `z-index: {v}` (from `{value}`) is restricted to declared overlay/dialog elements or overlay slots under --strict-css"
                    ),
                    0,
                    0,
                )
                .at_span(span));
            }
        }
    }
    Ok(())
}
