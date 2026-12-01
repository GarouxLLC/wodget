//! Bounded native font shorthand. Serialization keeps the original shorthand,
//! including its CSS reset semantics; this is not a longhand expansion.
use super::{identifier, length, number, property};

pub(super) fn families(value: &str) -> bool {
    value.split(',').all(|family| {
        let family = family.trim();
        if family.starts_with(['\'', '"']) {
            family.len() > 2
                && family[1..].find(family.chars().next().unwrap()) == Some(family.len() - 2)
        } else {
            !family.is_empty()
                && family.split_whitespace().all(|part| {
                    identifier(part.strip_prefix('-').unwrap_or(part))
                        && ![
                            "inherit",
                            "initial",
                            "unset",
                            "revert",
                            "revert-layer",
                            "default",
                        ]
                        .iter()
                        .any(|keyword| part.eq_ignore_ascii_case(keyword))
                })
        }
    })
}

fn word<'a>(rest: &mut &'a str) -> &'a str {
    *rest = rest.trim_start();
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '/')
        .unwrap_or(rest.len());
    let value = &rest[..end];
    *rest = &rest[end..];
    value
}

pub(super) fn font(value: &str) -> bool {
    family(value).is_some()
}

/// Locate a literal shorthand's family tail without interpreting family tokens
/// as style/weight keywords. Callers must not rename the prefix.
pub(super) fn family(value: &str) -> Option<&str> {
    let mut rest = value;
    let (mut style, mut weight) = (false, false);
    // At most one style and one weight, in either order, followed by size.
    // Variable-bearing declarations use the common lexical/variable-graph path.
    for _ in 0..3 {
        let token = word(&mut rest);
        if length(token, false) {
            rest = rest.trim_start();
            if let Some(tail) = rest.strip_prefix('/') {
                rest = tail;
                let height = word(&mut rest);
                if !(height == "normal" || number(height) || length(height, false)) {
                    return None;
                }
                rest = rest.trim_start();
            }
            // A CSS-wide keyword is not an unquoted family in a shorthand.
            // Explicit quotes can still name a font with that spelling.
            return (!rest.is_empty()
                && rest.split(',').all(|family| {
                    ![
                        "inherit",
                        "initial",
                        "unset",
                        "revert",
                        "revert-layer",
                        "default",
                    ]
                    .contains(&family.trim())
                })
                && property("font-family", rest).is_ok())
            .then_some(rest);
        }
        if !style && ["normal", "italic"].contains(&token) {
            style = true;
        } else if !weight
            && ["normal", "bold", "400", "500", "600", "700", "800", "900"].contains(&token)
        {
            weight = true;
        } else {
            return None;
        }
    }
    None
}
