//! Closed sRGB mixing syntax. Native CSS performs normalization and interpolation.
use super::{color, number, syntax};

pub(super) fn mix(arguments: &str) -> bool {
    let Ok(parts) = syntax::split(arguments, ',') else {
        return false;
    };
    if parts.len() != 3 || parts[0].split_whitespace().collect::<Vec<_>>() != ["in", "srgb"] {
        return false;
    }
    let (Some(a), Some(b)) = (stop(parts[1]), stop(parts[2])) else {
        return false;
    };
    // Omitted percentages complement the supplied percentage, or default to 50%.
    // Explicit totals below/above 100% are legal; only zero total is invalid.
    a != Some(0.0) || b != Some(0.0)
}

fn stop(value: &str) -> Option<Option<f64>> {
    let parts = syntax::words(value).ok()?;
    match parts.as_slice() {
        [ink] if color_or_variable(ink) => Some(None),
        [ink, weight] if color_or_variable(ink) => percentage(weight).map(Some),
        [weight, ink] if color_or_variable(ink) => percentage(weight).map(Some),
        _ => None,
    }
}

fn percentage(value: &str) -> Option<f64> {
    let token = value.strip_suffix('%')?;
    if !number(token) {
        return None;
    }
    token.parse::<f64>().ok().filter(|n| *n <= 100.0)
}

// Called after the lexical walker validates the complete value, including every
// nested var name/fallback and function. A whole variable can supply the color;
// variables cannot replace the interpolation space or literal weight grammar.
fn color_or_variable(value: &str) -> bool {
    color(value)
        || value.strip_prefix("var(").is_some_and(|tail| {
            !tail.is_empty()
                && syntax::until(tail, ')').is_ok_and(|end| end == Some(tail.len() - 1))
        })
}

pub(super) fn scrollbar(value: &str) -> bool {
    if value == "auto" {
        return true;
    }
    syntax::words(value)
        .is_ok_and(|parts| parts.len() == 2 && parts.iter().all(|part| color_or_variable(part)))
}
