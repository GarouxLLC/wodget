//! Layout bounds and names shared by static emission and runtime planning.
pub const MAX_LAYOUT_DEPTH: usize = 32;
pub const MAX_LAYOUT_NODES: usize = 512;
pub const MAX_LAYOUT_SLOTS: usize = 64;

pub fn is_valid_layout_slot_id(slot_id: &str) -> bool {
    let bytes = slot_id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

pub fn is_allowed_layout_tag(tag: &str) -> bool {
    [
        "div",
        "section",
        "main",
        "header",
        "footer",
        "nav",
        "aside",
        "article",
        "span",
        "p",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "ul",
        "ol",
        "li",
        "figure",
        "figcaption",
    ]
    .iter()
    .any(|name| tag.eq_ignore_ascii_case(name))
}

pub fn is_allowed_layout_attr(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    if matches!(name, "class" | "id" | "role") {
        return true;
    }
    if let Some(suffix) = name.strip_prefix("aria-") {
        return !suffix.is_empty()
            && suffix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    }
    if let Some(suffix) = name.strip_prefix("data-") {
        if name == "data-wodget"
            || name.starts_with("data-wodget-")
            || matches!(
                name,
                "data-actor-root" | "data-compartment" | "data-ifc-actor"
            )
        {
            return false;
        }
        return !suffix.is_empty()
            && suffix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    }
    false
}
