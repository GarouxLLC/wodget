//! Additional local-only CSS graphics. No URL/image-reference grammar.
use super::{color, length, number, syntax};

fn coordinate(value: &str, signed: bool) -> bool {
    let value = if signed {
        value.strip_prefix('-').unwrap_or(value)
    } else {
        value
    };
    let numeric = value.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
    !numeric.ends_with('.') && length(value, false)
}

fn decimal(value: &str) -> bool {
    !value.ends_with('.') && number(value)
}

/// Strict local colors, without changing the established color-property grammar.
fn paint_color(value: &str) -> bool {
    if !color(value) {
        return false;
    }
    if let Some(args) = value
        .strip_prefix("color-mix(")
        .and_then(|v| v.strip_suffix(')'))
    {
        let Ok(parts) = syntax::split(args, ',') else {
            return false;
        };
        return parts.len() == 3
            && parts[1..].iter().all(|stop| {
                let Ok(words) = syntax::words(stop.trim()) else {
                    return false;
                };
                let weight = |v: &str| v.strip_suffix('%').is_some_and(decimal);
                match words.as_slice() {
                    [ink] => paint_color(ink),
                    [ink, percent] => {
                        paint_color(ink) && weight(percent) || weight(ink) && paint_color(percent)
                    }
                    _ => false,
                }
            });
    }
    if let Some((_, args)) = value.split_once('(') {
        let Some(args) = args.strip_suffix(')') else {
            return false;
        };
        return args
            .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '/')
            .filter(|token| !token.is_empty())
            .all(|token| {
                decimal(
                    token
                        .strip_suffix('%')
                        .or_else(|| token.strip_suffix("deg"))
                        .unwrap_or(token),
                )
            });
    }
    true
}

pub(super) fn scale(value: &str) -> bool {
    let token = value.strip_prefix('-').unwrap_or(value);
    !token.ends_with('.') && number(token)
}

fn angle(value: &str) -> bool {
    ["deg", "grad", "rad", "turn"].iter().any(|unit| {
        value.strip_suffix(unit).is_some_and(|n| {
            let token = n.strip_prefix('-').unwrap_or(n);
            !token.is_empty()
                && !token.ends_with('.')
                && token.bytes().all(|c| c.is_ascii_digit() || c == b'.')
                && n.parse::<f64>()
                    .is_ok_and(|n| n.is_finite() && n.abs() <= crate::limits::css_angle() as f64)
        })
    })
}

fn direction(value: &str) -> bool {
    if angle(value) {
        return true;
    }
    let words: Vec<_> = value.split_whitespace().collect();
    let horizontal = |v: &str| ["left", "right"].contains(&v);
    let vertical = |v: &str| ["top", "bottom"].contains(&v);
    match words.as_slice() {
        ["to", a] => horizontal(a) || vertical(a),
        ["to", a, b] => horizontal(a) && vertical(b) || vertical(a) && horizontal(b),
        _ => false,
    }
}

/// Two through 64 color stops, each with zero, one, or two literal positions.
/// No hints, interpolation-space clause, repeating images, or resource URLs.
pub(super) fn gradient(arguments: &str) -> bool {
    let Ok(mut parts) = syntax::split(arguments, ',') else {
        return false;
    };
    if parts.first().is_some_and(|p| direction(p.trim())) {
        parts.remove(0);
    }
    (2..=crate::limits::css_gradient_stops()).contains(&parts.len())
        && parts.into_iter().all(|part| {
            let Ok(words) = syntax::words(part.trim()) else {
                return false;
            };
            (1..=3).contains(&words.len())
                && paint_color(words[0])
                && words[1..].iter().all(|position| coordinate(position, true))
        })
}

fn origin(value: &str) -> bool {
    let parts: Vec<_> = value.split_whitespace().collect();
    let x = |v: &str| ["left", "right", "center"].contains(&v) || coordinate(v, true);
    let y = |v: &str| ["top", "bottom", "center"].contains(&v) || coordinate(v, true);
    let pair = |a: &str, b: &str| {
        x(a) && y(b)
            || ["top", "bottom"].contains(&a) && ["left", "right", "center"].contains(&b)
            || a == "center" && ["left", "right"].contains(&b)
    };
    match parts.as_slice() {
        [a] => x(a) || y(a),
        [a, b] => pair(a, b),
        [a, b, z] => pair(a, b) && !z.ends_with('%') && coordinate(z, true),
        _ => false,
    }
}

pub(super) fn property(key: &str, value: &str) -> Option<bool> {
    Some(match key {
        "touch-action" => matches!(value, "auto" | "manipulation"),
        "transform-origin" => origin(value),
        "transform-box" => matches!(
            value,
            "content-box" | "border-box" | "fill-box" | "stroke-box" | "view-box"
        ),
        "fill" | "stroke" => value == "none" || paint_color(value),
        "stroke-width" => decimal(value) || coordinate(value, false),
        "background-image" => value == "none" || image(value),
        _ => return None,
    })
}

pub(super) fn image(value: &str) -> bool {
    value
        .strip_prefix("linear-gradient(")
        .and_then(|v| v.strip_suffix(')'))
        .is_some_and(gradient)
}

pub(crate) fn present(styles: &[crate::ast::Style]) -> bool {
    styles.iter().any(|s| {
        s.properties.iter().any(|(key, value)| {
            matches!(
                key.as_str(),
                "touch-action"
                    | "transform-origin"
                    | "transform-box"
                    | "fill"
                    | "stroke"
                    | "stroke-width"
                    | "background-image"
            ) || functions(value, &["linear-gradient(", "scaleX(", "scaleY("])
        })
    })
}

pub(crate) fn touch(styles: &[crate::ast::Style]) -> bool {
    styles
        .iter()
        .any(|s| s.properties.iter().any(|(key, _)| key == "touch-action"))
}

// The content grammar admits arbitrary function-like text in quoted literals.
// Feature negotiation must inspect tokens, not substrings inside those strings.
pub(super) fn contains_gradient(value: &str) -> bool {
    functions(value, &["linear-gradient("])
}

fn functions(value: &str, names: &[&str]) -> bool {
    let mut quote = None;
    for (index, c) in value.char_indices() {
        if let Some(end) = quote {
            if c == end {
                quote = None;
            }
        } else if matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if names.iter().any(|name| value[index..].starts_with(name))
            && (index == 0
                || !value.as_bytes()[index - 1].is_ascii_alphanumeric()
                    && !matches!(value.as_bytes()[index - 1], b'-' | b'_'))
        {
            return true;
        }
    }
    false
}
