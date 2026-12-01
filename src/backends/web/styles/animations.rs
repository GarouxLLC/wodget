//! Closed literal animations and generated-content admission. Geometry and
//! occlusion are excluded from flow analysis (limit 11), as for static CSS.
use super::{error, identifier, presentation, syntax};
use crate::{Diagnostic, ast::Style};

pub(crate) fn name(value: &str) -> bool {
    identifier(value)
        && !value.starts_with("ifc-")
        && !value.starts_with("lab-")
        && ![
            "none",
            "initial",
            "inherit",
            "unset",
            "revert",
            "revert-layer",
            "default",
            "ease",
            "ease-in",
            "ease-out",
            "ease-in-out",
            "linear",
            "step-start",
            "step-end",
            "infinite",
            "normal",
            "reverse",
            "alternate",
            "alternate-reverse",
            "forwards",
            "backwards",
            "both",
            "running",
            "paused",
        ]
        .contains(&value)
}
pub(crate) fn emitted_name(value: &str) -> String {
    format!("ifc-animation-{value}")
}
pub(super) fn step(value: &str) -> Result<(), Diagnostic> {
    let steps = syntax::split(value, ',')?;
    if steps.is_empty()
        || steps.len() > crate::limits::css_keyframe_offsets()
        || !steps.iter().all(|part| {
            let part = part.trim();
            ["from", "to"].contains(&part)
                || part.strip_suffix('%').is_some_and(|n| {
                    !n.is_empty()
                        && !n.ends_with('.')
                        && n.bytes().all(|c| c.is_ascii_digit() || c == b'.')
                        && n.parse::<f64>()
                            .is_ok_and(|n| n.is_finite() && (0.0..=100.0).contains(&n))
                })
        })
    {
        return Err(error(
            "keyframe steps require from, to, or percentages between 0 and 100",
        ));
    }
    Ok(())
}
/// Closed generated-content repertoire; no implicit format/zero-width controls.
pub(super) fn literal_content(value: &str) -> bool {
    value.len() >= 2
        && value.starts_with(['\'', '"'])
        && value.ends_with(value.chars().next().unwrap())
        && value[1..value.len() - 1].chars().all(|c| {
            c != value.chars().next().unwrap()
                && (c.is_ascii_alphanumeric()
                    || matches!(c, ' '..='!' | '#'..='&' | '('..=';' | '=' | '?'..='@' | '[' | ']'..='`' | '{'..='~' | '•' | '·' | '…' | '–' | '—' | '←' | '→' | '↑' | '↓' | '✓' | '✗'))
        })
}
fn time(value: &str, signed: bool) -> bool {
    let (raw, maximum) = if let Some(raw) = value.strip_suffix("ms") {
        (raw, crate::limits::css_animation_ms() as f64)
    } else if let Some(raw) = value.strip_suffix('s') {
        (raw, crate::limits::css_animation_ms() as f64 / 1000.0)
    } else {
        return false;
    };
    let token = if signed {
        raw.strip_prefix('-').unwrap_or(raw)
    } else {
        raw
    };
    !token.is_empty()
        && !token.ends_with('.')
        && token.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && token
            .parse::<f64>()
            .is_ok_and(|n| n.is_finite() && (0.0..=maximum).contains(&n))
}
fn iterations(value: &str) -> bool {
    value == "infinite"
        || value
            .parse::<u32>()
            .is_ok_and(|n| (1..=crate::limits::css_animation_iterations()).contains(&(n as usize)))
}
fn direction(value: &str) -> bool {
    ["normal", "reverse", "alternate", "alternate-reverse"].contains(&value)
}
fn fill(value: &str) -> bool {
    ["none", "forwards", "backwards", "both"].contains(&value)
}
fn play(value: &str) -> bool {
    ["running", "paused"].contains(&value)
}

/// A single animation per declaration, with an explicit unambiguous name first.
/// Longhands permit the complete admitted contract without shorthand guessing.
fn shorthand(value: &str) -> Option<&str> {
    if value == "none" {
        return Some("none");
    }
    let parts = syntax::words(value).ok()?;
    let first = *parts.first()?;
    if !name(first) || parts.len() < 2 {
        return None;
    }
    let (mut times, mut curve, mut count, mut way, mut mode, mut state) =
        (0, false, false, false, false, false);
    for part in &parts[1..] {
        if times < 2 && time(part, times == 1) {
            times += 1;
        } else if !curve && presentation::timing(part) {
            curve = true;
        } else if !count && iterations(part) {
            count = true;
        } else if !way && direction(part) {
            way = true;
        } else if !mode && fill(part) {
            mode = true;
        } else if !state && play(part) {
            state = true;
        } else {
            return None;
        }
    }
    (times > 0).then_some(first)
}
pub(super) fn property(key: &str, value: &str) -> Option<bool> {
    Some(match key {
        "animation" => shorthand(value).is_some(),
        "animation-name" => value == "none" || name(value),
        "animation-duration" => time(value, false),
        "animation-delay" => time(value, true),
        "animation-timing-function" => presentation::timing(value),
        "animation-iteration-count" => iterations(value),
        "animation-direction" => direction(value),
        "animation-fill-mode" => fill(value),
        "animation-play-state" => play(value),
        _ => return None,
    })
}
pub(crate) fn emitted_value(key: &str, value: &str) -> String {
    if key == "animation-name" && value != "none" {
        return emitted_name(value);
    }
    if key == "animation"
        && let Some(name) = shorthand(value).filter(|n| *n != "none")
    {
        return format!("{}{}", emitted_name(name), &value[name.len()..]);
    }
    value.into()
}
pub(crate) fn new_rule(style: &Style) -> bool {
    style.keyframes.is_some()
        || style.selector.contains("::selection")
        || style.selector.contains("::before")
        || style.selector.contains("::after")
        || style
            .properties
            .iter()
            .any(|(key, _)| key == "content" || key.starts_with("animation"))
}
pub(super) fn validate_rule(
    style: &Style,
    names: &std::collections::BTreeSet<&str>,
) -> Result<(), Diagnostic> {
    let selectors = syntax::split(&style.selector, ',')?;
    for (index, (key, value)) in style.properties.iter().enumerate() {
        let invalid = if style.keyframes.is_some() {
            let admitted = match key.as_str() {
                "color" | "background-color" | "border-color" | "text-decoration-color" => {
                    super::color(value)
                }
                "opacity" | "transform" => super::property(key, value).is_ok(),
                _ => false,
            };
            !admitted
                || ["inherit", "initial", "unset", "revert", "revert-layer"]
                    .contains(&value.as_str())
                || !super::variable_references(value)?.is_empty()
        } else if selectors.iter().any(|s| s.trim().ends_with("::selection")) {
            !["color", "background-color"].contains(&key.as_str())
                || !super::color(value)
                || !super::variable_references(value)?.is_empty()
        } else {
            false
        };
        let span = style
            .property_spans
            .get(index)
            .copied()
            .unwrap_or(style.span);
        if invalid {
            return Err(error(
                "keyframes require literal color, opacity or transform; selection styles require literal paint",
            )
            .at_span(span));
        }
        if key == "content"
            && !selectors
                .iter()
                .all(|s| s.trim().ends_with("::before") || s.trim().ends_with("::after"))
        {
            return Err(
                error("content is admitted only on before/after pseudo-elements").at_span(span),
            );
        }
        let animation = if key == "animation-name" {
            Some(value.as_str())
        } else if key == "animation" {
            shorthand(value)
        } else {
            None
        };
        if animation.is_some_and(|name| name != "none" && !names.contains(name)) {
            return Err(error("animation refers to undeclared keyframes").at_span(span));
        }
    }
    Ok(())
}

pub(crate) fn geometric(styles: &[Style]) -> bool {
    styles.iter().any(|style| {
        style.keyframes.is_some()
            && style
                .properties
                .iter()
                .any(|(key, _)| matches!(key.as_str(), "opacity" | "transform"))
    })
}
