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

fn signed_decimal(value: &str) -> bool {
    decimal(value.strip_prefix('-').unwrap_or(value))
}

fn unit_interval(value: &str) -> bool {
    decimal(value) && value.parse::<f64>().is_ok_and(|n| (0.0..=1.0).contains(&n))
}

fn dash_array(value: &str) -> bool {
    if value == "none" {
        return true;
    }
    let mut count = 0usize;
    for segment in value.split(',') {
        let segment = segment.trim();
        if segment.is_empty() {
            return false;
        }
        for token in segment.split_whitespace() {
            count += 1;
            if count > 32 || !(decimal(token) || coordinate(token, false)) {
                return false;
            }
        }
    }
    count > 0
}

fn paint_order(value: &str) -> bool {
    if value == "normal" {
        return true;
    }
    let parts: Vec<_> = value.split_whitespace().collect();
    if !(1..=3).contains(&parts.len()) {
        return false;
    }
    let mut seen = [false; 3];
    parts.iter().all(|part| {
        let idx = match *part {
            "fill" => 0,
            "stroke" => 1,
            "markers" => 2,
            _ => return false,
        };
        let fresh = !seen[idx];
        seen[idx] = true;
        fresh
    })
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

fn gradient_stops(parts: Vec<&str>) -> bool {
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

/// Two through 64 color stops, each with zero, one, or two literal positions.
/// No hints, interpolation-space clause, repeating images, or resource URLs.
pub(super) fn gradient(arguments: &str) -> bool {
    let Ok(mut parts) = syntax::split(arguments, ',') else {
        return false;
    };
    if parts.first().is_some_and(|p| direction(p.trim())) {
        parts.remove(0);
    }
    gradient_stops(parts)
}

fn position_2d(parts: &[&str]) -> bool {
    let x = |v: &str| ["left", "right", "center"].contains(&v) || coordinate(v, true);
    let y = |v: &str| ["top", "bottom", "center"].contains(&v) || coordinate(v, true);
    let pair = |a: &str, b: &str| {
        x(a) && y(b)
            || ["top", "bottom"].contains(&a) && ["left", "right", "center"].contains(&b)
            || a == "center" && ["left", "right"].contains(&b)
    };
    match parts {
        [a] => x(a) || y(a),
        [a, b] => pair(a, b),
        _ => false,
    }
}

fn radial_prelude(value: &str) -> bool {
    let words: Vec<_> = value.split_whitespace().collect();
    match words.as_slice() {
        ["circle" | "ellipse"] => true,
        ["at", rest @ ..] => position_2d(rest),
        ["circle" | "ellipse", "at", rest @ ..] => position_2d(rest),
        _ => false,
    }
}

/// Optional shape (`circle` | `ellipse`), optional `at <origin>`, and 2..=64
/// literal color stops. No size keywords, interpolation-space clauses, or URLs.
pub(super) fn radial_gradient(arguments: &str) -> bool {
    let Ok(mut parts) = syntax::split(arguments, ',') else {
        return false;
    };
    if parts.first().is_some_and(|p| radial_prelude(p.trim())) {
        parts.remove(0);
    }
    gradient_stops(parts)
}

fn origin(value: &str) -> bool {
    let parts: Vec<_> = value.split_whitespace().collect();
    match parts.as_slice() {
        [a] => position_2d(&[a]),
        [a, b] => position_2d(&[a, b]),
        [a, b, z] => position_2d(&[a, b]) && !z.ends_with('%') && coordinate(z, true),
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
        "fill-opacity" | "stroke-opacity" => unit_interval(value),
        "stroke-dasharray" => dash_array(value),
        "stroke-dashoffset" => signed_decimal(value) || coordinate(value, true),
        "stroke-linecap" => matches!(value, "butt" | "round" | "square"),
        "stroke-linejoin" => matches!(value, "miter" | "round" | "bevel"),
        "vector-effect" => matches!(value, "none" | "non-scaling-stroke"),
        "paint-order" => paint_order(value),
        "dominant-baseline" => matches!(
            value,
            "auto"
                | "middle"
                | "central"
                | "hanging"
                | "alphabetic"
                | "text-before-edge"
                | "text-after-edge"
        ),
        "text-anchor" => matches!(value, "start" | "middle" | "end"),
        "shape-rendering" => matches!(value, "auto" | "crispEdges" | "geometricPrecision"),
        "background-image" => value == "none" || image(value),
        _ => return None,
    })
}

pub(super) fn image(value: &str) -> bool {
    value
        .strip_prefix("linear-gradient(")
        .and_then(|v| v.strip_suffix(')'))
        .is_some_and(gradient)
        || value
            .strip_prefix("radial-gradient(")
            .and_then(|v| v.strip_suffix(')'))
            .is_some_and(radial_gradient)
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
                    | "fill-opacity"
                    | "stroke-opacity"
                    | "stroke-dasharray"
                    | "stroke-dashoffset"
                    | "stroke-linecap"
                    | "stroke-linejoin"
                    | "vector-effect"
                    | "paint-order"
                    | "dominant-baseline"
                    | "text-anchor"
                    | "shape-rendering"
                    | "background-image"
            ) || functions(
                value,
                &["linear-gradient(", "radial-gradient(", "scaleX(", "scaleY("],
            )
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
    functions(value, &["linear-gradient(", "radial-gradient("])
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
