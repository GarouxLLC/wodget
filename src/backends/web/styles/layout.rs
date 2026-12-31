//! Audit-driven layout and print additions. No URL-bearing or timed effects.
use super::{color, length, lengths, signed_length};

pub(super) fn signed_spacing(value: &str, max: usize) -> bool {
    let parts: Vec<_> = value.split_whitespace().collect();
    !parts.is_empty()
        && parts.len() <= max
        && parts
            .iter()
            .all(|value| *value == "auto" || signed_length(value))
}

/// Shared by grammar and the UIX availability gate, so adding a display keyword
/// cannot silently bypass or drift away from control-dependency classification.
pub(super) fn display(value: &str) -> bool {
    [
        "contents",
        "grid",
        "inline-grid",
        "flex",
        "inline-flex",
        "block",
        "inline",
        "inline-block",
        "none",
        "table",
        "inline-table",
        "table-row-group",
        "table-header-group",
        "table-footer-group",
        "table-row",
        "table-column-group",
        "table-column",
        "table-cell",
        "table-caption",
        "-webkit-box",
    ]
    .contains(&value)
}

pub(super) fn property(key: &str, value: &str) -> Option<bool> {
    Some(match key {
        "padding-inline" | "padding-block" => lengths(value, 2, false),
        "padding-inline-start"
        | "padding-inline-end"
        | "padding-block-start"
        | "padding-block-end" => length(value, false),
        "margin-inline" | "margin-block" | "inset-inline" | "inset-block" => {
            signed_spacing(value, 2)
        }
        "margin-inline-start"
        | "margin-inline-end"
        | "margin-block-start"
        | "margin-block-end"
        | "inset-inline-start"
        | "inset-inline-end"
        | "inset-block-start"
        | "inset-block-end" => signed_spacing(value, 1),
        "border-block"
        | "border-inline"
        | "border-inline-start"
        | "border-inline-end"
        | "border-block-start"
        | "border-block-end" => super::property("border", value).is_ok(),
        "inline-size" | "block-size" | "min-inline-size" | "min-block-size" => {
            value == "auto" || super::dimension(value)
        }
        "max-inline-size" | "max-block-size" => value == "none" || super::dimension(value),
        "contain" => {
            ["none", "strict", "content"].contains(&value) || {
                let parts: Vec<_> = value.split_whitespace().collect();
                !parts.is_empty()
                    && parts.len() <= 4
                    && parts
                        .iter()
                        .all(|p| ["size", "inline-size", "layout", "style", "paint"].contains(p))
            }
        }
        "container-type" => ["normal", "size", "inline-size"].contains(&value),
        "container-name" => {
            value == "none"
                || (!value.is_empty() && value.split_whitespace().all(super::identifier))
        }
        "container" => {
            let parts: Vec<_> = value.split('/').map(str::trim).collect();
            match parts.as_slice() {
                [name] => *name == "none" || super::identifier(name),
                [name, ty] => {
                    (*name == "none" || super::identifier(name))
                        && ["normal", "size", "inline-size"].contains(ty)
                }
                _ => false,
            }
        }
        "border-left-color" | "border-right-color" | "border-top-color" | "caret-color" => {
            value == "auto" && key == "caret-color" || color(value)
        }
        "border-top-left-radius"
        | "border-top-right-radius"
        | "border-bottom-left-radius"
        | "border-bottom-right-radius" => lengths(value, 2, false),
        "word-wrap" => ["normal", "break-word", "anywhere"].contains(&value),
        "direction" => ["ltr", "rtl"].contains(&value),
        "text-indent" => signed_length(value),
        "text-wrap" => ["wrap", "nowrap", "balance"].contains(&value),
        "font-variant-numeric" => [
            "normal",
            "tabular-nums",
            "proportional-nums",
            "lining-nums",
            "oldstyle-nums",
        ]
        .contains(&value),
        "table-layout" => ["auto", "fixed"].contains(&value),
        "break-before" | "break-after" => [
            "auto",
            "avoid",
            "page",
            "avoid-page",
            "left",
            "right",
            "column",
            "avoid-column",
        ]
        .contains(&value),
        "break-inside" => ["auto", "avoid", "avoid-page", "avoid-column"].contains(&value),
        "print-color-adjust" => ["economy", "exact"].contains(&value),
        "scrollbar-width" => ["auto", "thin", "none"].contains(&value),
        "scrollbar-color" => super::colors::scrollbar(value),
        "-webkit-box-orient" => value == "vertical",
        "-webkit-line-clamp" => {
            ["none", "initial", "unset", "revert"].contains(&value)
                || value.bytes().all(|b| b.is_ascii_digit())
                    && value
                        .parse::<usize>()
                        .is_ok_and(|n| (1..=crate::limits::css_line_clamp()).contains(&n))
        }
        "overscroll-behavior" => {
            let parts: Vec<_> = value.split_whitespace().collect();
            (1..=2).contains(&parts.len())
                && parts
                    .iter()
                    .all(|part| ["auto", "contain", "none"].contains(part))
        }
        "appearance" => ["auto", "none", "base-select"].contains(&value),
        "field-sizing" => ["fixed", "content"].contains(&value),
        _ => return None,
    })
}
