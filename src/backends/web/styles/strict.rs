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
            validate_strict_property(key, value, allows_overlay, span)?;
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

    // Every comma-separated selector in the rule must target a declared
    // overlay/dialog/popover surface so a rule cannot combine `.modal, .card`.
    let Ok(groups) = syntax::split(&style.selector, ',') else {
        return false;
    };
    !groups.is_empty()
        && groups.iter().all(|group| {
            let s = group.trim().to_ascii_lowercase();
            s.starts_with("dialog")
                || s.contains(" dialog")
                || s.contains(">dialog")
                || s.contains("[role=\"dialog\"]")
                || s.contains("[role='dialog']")
                || s.contains("[role=\"alertdialog\"]")
                || s.contains("[role='alertdialog']")
                || s.contains("[popover]")
                || s.contains(".ui-dialog")
                || s.contains(".ui-drawer")
                || s.contains(".ui-overlay")
                || s.contains(".ui-popover")
                || s.contains(".ui-toast")
                || s.contains(".ui-notices-announcer")
        })
}

fn validate_strict_property(
    key: &str,
    value: &str,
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
    if key == "position" && value.trim() == "fixed" && !allows_overlay {
        return Err(Diagnostic::new(
            "STRICT_CSS_POSITION_FIXED",
            "`position: fixed` is restricted to declared overlay/dialog elements or overlay slots under --strict-css",
            0,
            0,
        )
        .at_span(span));
    }
    if key == "z-index" {
        let v = value.trim();
        let trivial = matches!(v, "auto" | "0" | "1");
        if !trivial && !allows_overlay {
            return Err(Diagnostic::new(
                "STRICT_CSS_Z_INDEX",
                format!(
                    "arbitrary `z-index: {v}` is restricted to declared overlay/dialog elements or overlay slots under --strict-css"
                ),
                0,
                0,
            )
            .at_span(span));
        }
    }
    Ok(())
}
