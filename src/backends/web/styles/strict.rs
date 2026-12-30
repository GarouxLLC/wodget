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
    ast::{Program, Span, Style, StyleScope},
};

use super::{scoped::is_overlay_slot_name, syntax};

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

/// Validates all styles in `program` under `--strict-css`.
pub fn validate_program(program: &Program) -> Result<(), Diagnostic> {
    let overlay_slots: std::collections::BTreeSet<&str> = program
        .actors
        .iter()
        .flat_map(|a| a.surfaces.iter().map(|s| s.slot.as_str()))
        .filter(|slot| is_overlay_slot_name(slot))
        .collect();

    // Collect all custom property definitions from light/dark tokens, style rules,
    // and `@parameter` declarations so `position: var(--...)` and `z-index: var(--...)`
    // cannot bypass strict CSS enforcement via indirection.
    let mut vars: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for block in &program.tokens {
        for tok in block.light.iter().chain(block.dark.iter()) {
            vars.entry(tok.name.clone())
                .or_default()
                .push(tok.value.clone());
        }
    }
    for style in &program.styles {
        if let Some(p) = &style.parameter {
            vars.entry(p.name.clone())
                .or_default()
                .push(format!("{}{}", p.initial, p.unit));
            continue;
        }
        for (key, value) in &style.properties {
            if key.starts_with("--") {
                vars.entry(key.clone()).or_default().push(value.clone());
            }
        }
    }

    for style in &program.styles {
        if style.parameter.is_some() {
            continue;
        }
        if style.keyframes.is_none() {
            validate_strict_selector(&style.selector, style.selector_span)?;
        }
        let allows_overlay = rule_targets_overlay(style, &overlay_slots);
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

fn compound_is_native_top_layer(compound: &str) -> bool {
    let lower = compound.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    // Native `<dialog>` element target (e.g. `dialog`, `dialog.ui-dialog`,
    // `dialog[open]`, `dialog::backdrop`), never a descendant like `dialog .spoof`.
    let tag_end = lower.find(['.', '#', '[', ':']).unwrap_or(lower.len());
    if &lower[..tag_end] == "dialog" {
        return true;
    }
    // Native Popover API target (`[popover]` / `[popover="manual"]` / `[popover="auto"]`).
    lower.contains("[popover]") || lower.contains("[popover=")
}

fn rule_targets_overlay(style: &Style, overlay_slots: &std::collections::BTreeSet<&str>) -> bool {
    if let Some(StyleScope::ActorIsolated { slots, .. } | StyleScope::Containment { slots, .. }) =
        &style.scope
        && !slots.is_empty()
        && slots
            .iter()
            .all(|slot| overlay_slots.contains(slot.as_str()) || is_overlay_slot_name(slot))
    {
        return true;
    }

    // Every comma-separated selector in the rule must have a rightmost (target)
    // compound that is a native top-layer surface (`dialog` or `[popover]`),
    // preventing class-name spoofing (`.ui-overlay`) or descendant escapes (`dialog .spoof`).
    let Ok(groups) = syntax::split(&style.selector, ',') else {
        return false;
    };
    !groups.is_empty()
        && groups
            .iter()
            .all(|group| compound_is_native_top_layer(rightmost_compound(group)))
}

/// Expands a CSS property value through any `var(--name[, fallback])` references
/// against `vars`. Returns `None` if any referenced variable is unresolved,
/// cyclic, exceeds depth bounds, or cannot be statically proven safe.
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
    let lower = trimmed.to_ascii_lowercase();
    if !lower.contains("var(") {
        return Some(vec![trimmed.to_owned()]);
    }
    // Only admit direct `var(--name)` or `var(--name, fallback)` expressions
    // when statically resolving strict-mode positioning/layering properties;
    // any complex/mixed expression fails closed (`None`).
    let inner = lower
        .starts_with("var(")
        .then(|| trimmed.get(4..trimmed.len().checked_sub(1)?))
        .flatten()?;
    let (var_name_raw, fallback_raw) = match syntax::until(inner, ',').ok()? {
        Some(pos) => (&inner[..pos], Some(inner[pos + 1..].trim())),
        None => (inner, None),
    };
    let var_name = var_name_raw.trim();
    if !var_name.starts_with("--") || !active.insert(var_name.to_owned()) {
        return None;
    }
    let mut resolved = Vec::new();
    let mut ok = true;
    if let Some(defs) = vars.get(var_name)
        && !defs.is_empty()
    {
        for def in defs {
            match resolve_possible_values(def, vars, depth + 1, active) {
                Some(vals) => {
                    resolved.extend(vals);
                    if resolved.len() > 64 {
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
    } else if let Some(fb) = fallback_raw {
        match resolve_possible_values(fb, vars, depth + 1, active) {
            Some(vals) => resolved.extend(vals),
            None => ok = false,
        }
    } else {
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
