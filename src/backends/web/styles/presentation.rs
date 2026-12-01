//! Closed value grammars for the required Presentation styling additions.
use super::{color, identifier, length, number, signed_length, syntax};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn property(key: &str, value: &str) -> Option<bool> {
    Some(match key {
        "visibility" => ["visible", "hidden", "collapse"].contains(&value),
        "pointer-events" => ["auto", "none"].contains(&value),
        "font-style" => ["normal", "italic"].contains(&value),
        "vertical-align" => [
            "baseline",
            "top",
            "middle",
            "bottom",
            "text-top",
            "text-bottom",
        ]
        .contains(&value),
        "overflow-wrap" => ["normal", "anywhere", "break-word"].contains(&value),
        "word-break" => ["normal", "break-all", "keep-all"].contains(&value),
        "list-style-position" => ["inside", "outside"].contains(&value),
        "list-style-type" => counter(value),
        "list-style" => {
            let mut kind = false;
            let mut position = false;
            let parts: Vec<_> = value.split_whitespace().collect();
            (1..=2).contains(&parts.len())
                && parts.iter().all(|part| {
                    if counter(part) && !kind {
                        kind = true;
                        true
                    } else if ["inside", "outside"].contains(part) && !position {
                        position = true;
                        true
                    } else {
                        false
                    }
                })
        }
        "aspect-ratio" => ratio(value),
        "object-fit" => ["fill", "contain", "cover", "none", "scale-down"].contains(&value),
        "object-position" => position(value),
        "grid-template-areas" => areas(value),
        "grid-area" => value == "auto" || area_name(value),
        "text-decoration-line" => lines(value),
        "text-decoration-style" => decoration_style(value),
        "text-decoration-color" => color(value),
        "text-decoration-thickness" => {
            ["auto", "from-font"].contains(&value) || length(value, false)
        }
        "text-underline-offset" => value == "auto" || signed_length(value),
        "text-decoration" => decoration(value),
        "transition-property" => value == "none" || list(value, transition_property),
        "transition-duration" => list(value, |value| time(value, false)),
        "transition-delay" => list(value, |value| time(value, true)),
        "transition-timing-function" => list(value, timing),
        "transition" => value == "none" || list(value, transition),
        _ => return None,
    })
}

/// These grammars have aggregate bounds that cannot be hidden in a var().
pub(super) fn literal_bounded(key: &str) -> bool {
    key == "transition"
        || key.starts_with("transition-")
        || key == "grid-template-areas"
        || key == "-webkit-line-clamp"
        || key == "-webkit-box-orient"
        || key == "scrollbar-color"
}

fn list(value: &str, check: impl Fn(&str) -> bool) -> bool {
    syntax::split(value, ',').is_ok_and(|parts| {
        (1..=crate::limits::css_transitions()).contains(&parts.len())
            && parts.iter().all(|part| check(part.trim()))
    })
}
fn counter(value: &str) -> bool {
    [
        "none",
        "disc",
        "circle",
        "square",
        "decimal",
        "decimal-leading-zero",
        "lower-alpha",
        "upper-alpha",
        "lower-latin",
        "upper-latin",
        "lower-roman",
        "upper-roman",
    ]
    .contains(&value)
}
fn ratio(value: &str) -> bool {
    if value == "auto" {
        return true;
    }
    let value = value.strip_prefix("auto ").unwrap_or(value).trim();
    let parts: Vec<_> = value.split('/').collect();
    (1..=2).contains(&parts.len())
        && parts
            .iter()
            .all(|part| number(part.trim()) && part.trim().parse::<f64>().is_ok_and(|n| n > 0.0))
}
fn position(value: &str) -> bool {
    let parts: Vec<_> = value.split_whitespace().collect();
    let horizontal = |s: &str| ["left", "right", "center"].contains(&s) || signed_length(s);
    let vertical = |s: &str| ["top", "bottom", "center"].contains(&s) || signed_length(s);
    match parts.as_slice() {
        [a] => horizontal(a) || vertical(a),
        [a, b] => {
            horizontal(a) && vertical(b)
                || ["top", "bottom"].contains(a) && ["left", "right", "center"].contains(b)
                || *a == "center" && ["left", "right"].contains(b)
        }
        _ if parts.len() == 4 => {
            let mut axes = BTreeSet::new();
            let mut centers = 0;
            let mut index = 0;
            while index < parts.len() {
                let axis = match parts[index] {
                    "left" | "right" => 0,
                    "top" | "bottom" => 1,
                    "center" => 2,
                    _ => return false,
                };
                if axis == 2 {
                    centers += 1;
                } else if !axes.insert(axis) {
                    return false;
                }
                index += 1;
                if axis != 2 && index < parts.len() && signed_length(parts[index]) {
                    index += 1;
                }
            }
            axes.len() + centers == 2 && centers <= 1
        }
        _ => false,
    }
}
fn area_name(value: &str) -> bool {
    identifier(value)
        && ![
            "auto",
            "none",
            "span",
            "initial",
            "inherit",
            "unset",
            "revert",
            "revert-layer",
        ]
        .contains(&value)
}
fn areas(value: &str) -> bool {
    if value == "none" {
        return true;
    }
    let mut rest = value.trim();
    let mut rows = vec![];
    while !rest.is_empty() {
        let Some(quote) = rest.chars().next().filter(|c| ['\'', '"'].contains(c)) else {
            return false;
        };
        let Some(end) = rest[1..].find(quote).map(|n| n + 1) else {
            return false;
        };
        let row: Vec<_> = rest[1..end].split_whitespace().collect();
        if row.is_empty()
            || row.len() > crate::limits::css_grid_areas()
            || rows.len() == crate::limits::css_grid_areas()
            || row
                .iter()
                .any(|cell| !cell.bytes().all(|b| b == b'.') && !area_name(cell))
        {
            return false;
        }
        if rows
            .first()
            .is_some_and(|old: &Vec<&str>| old.len() != row.len())
        {
            return false;
        }
        rows.push(row);
        rest = rest[end + 1..].trim_start();
    }
    let mut bounds: BTreeMap<&str, (usize, usize, usize, usize, usize)> = BTreeMap::new();
    for (y, row) in rows.iter().enumerate() {
        for (x, name) in row.iter().enumerate() {
            if name.starts_with('.') {
                continue;
            }
            let b = bounds.entry(name).or_insert((x, x, y, y, 0));
            b.0 = b.0.min(x);
            b.1 = b.1.max(x);
            b.2 = b.2.min(y);
            b.3 = b.3.max(y);
            b.4 += 1;
        }
    }
    !rows.is_empty()
        && bounds
            .values()
            .all(|&(x0, x1, y0, y1, count)| count == (x1 - x0 + 1) * (y1 - y0 + 1))
}
fn lines(value: &str) -> bool {
    if value == "none" {
        return true;
    }
    let mut seen = BTreeSet::new();
    let parts: Vec<_> = value.split_whitespace().collect();
    !parts.is_empty()
        && parts.iter().all(|part| {
            ["underline", "overline", "line-through"].contains(part) && seen.insert(*part)
        })
}
fn decoration_style(value: &str) -> bool {
    ["solid", "double", "dotted", "dashed", "wavy"].contains(&value)
}
fn decoration(value: &str) -> bool {
    let Ok(parts) = syntax::split(value, ' ') else {
        return false;
    };
    let mut line = vec![];
    let (mut style, mut ink, mut thickness) = (false, false, false);
    let mut count = 0;
    for part in parts.into_iter().filter(|part| !part.is_empty()) {
        count += 1;
        if lines(part) {
            line.push(part);
        } else if decoration_style(part) && !style {
            style = true;
        } else if color(part) && !ink {
            ink = true;
        } else if (["auto", "from-font"].contains(&part) || length(part, false)) && !thickness {
            thickness = true;
        } else {
            return false;
        }
    }
    count > 0 && (line.is_empty() || lines(&line.join(" ")))
}
fn transition_property(value: &str) -> bool {
    [
        "opacity",
        "transform",
        "color",
        "background-color",
        "background",
        "margin",
        "margin-top",
        "margin-right",
        "margin-bottom",
        "margin-left",
        "padding",
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
        "border-color",
        "border-bottom-color",
        "filter",
        "box-shadow",
        "width",
        "height",
        "min-width",
        "min-height",
        "max-width",
        "max-height",
        "text-decoration-color",
    ]
    .contains(&value)
}
fn time(value: &str, signed: bool) -> bool {
    let (value, limit) = if let Some(n) = value.strip_suffix("ms") {
        (n, crate::limits::css_transition_ms() as f64)
    } else if let Some(n) = value.strip_suffix('s') {
        (n, crate::limits::css_transition_ms() as f64 / 1000.0)
    } else {
        return false;
    };
    let token = if signed {
        value.strip_prefix('-').unwrap_or(value)
    } else {
        value
    };
    number(token) && token.parse::<f64>().is_ok_and(|n| n <= limit)
}
pub(super) fn timing(value: &str) -> bool {
    if [
        "ease",
        "ease-in",
        "ease-out",
        "ease-in-out",
        "linear",
        "step-start",
        "step-end",
    ]
    .contains(&value)
    {
        return true;
    }
    if let Some(args) = value
        .strip_prefix("cubic-bezier(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<_> = args.split(',').map(str::trim).collect();
        return parts.len() == 4
            && parts.iter().enumerate().all(|(i, p)| {
                let token = p.strip_prefix('-').unwrap_or(p);
                number(token)
                    && p.parse::<f64>()
                        .is_ok_and(|n| i == 1 || i == 3 || (0.0..=1.0).contains(&n))
            });
    }
    if let Some(args) = value
        .strip_prefix("steps(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<_> = args.split(',').map(str::trim).collect();
        return (1..=2).contains(&parts.len())
            && parts[0].parse::<usize>().is_ok_and(|n| {
                (1..=crate::limits::css_timing_steps()).contains(&n)
                    && (parts.len() == 1
                        || [
                            "start",
                            "end",
                            "jump-start",
                            "jump-end",
                            "jump-none",
                            "jump-both",
                        ]
                        .contains(&parts[1])
                            && (parts[1] != "jump-none" || n >= 2))
            });
    }
    false
}
fn transition(value: &str) -> bool {
    let Ok(parts) = syntax::split(value, ' ') else {
        return false;
    };
    let (mut property, mut curve, mut times) = (false, false, 0);
    for part in parts.into_iter().filter(|part| !part.is_empty()) {
        if transition_property(part) && !property {
            property = true;
        } else if timing(part) && !curve {
            curve = true;
        } else if times < 2 && time(part, times == 1) {
            times += 1;
        } else {
            return false;
        }
    }
    property
}
