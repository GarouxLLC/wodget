//! Shared raw external navigation syntax for SSR and the isolated host.
const MAX_EXTERNAL_URL_BYTES: usize = 65_536;

fn is_valid_external_hostname(host: &str) -> bool {
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    for label in host.split('.') {
        if label.is_empty() || label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return false;
        }
    }
    true
}

/// Validate the original spelling before any URL parser normalizes it.
/// Returns the authority and the original path, query and fragment.
pub fn split(raw: &str) -> Option<(&str, &str)> {
    if raw.is_empty() || raw.len() > MAX_EXTERNAL_URL_BYTES {
        return None;
    }
    if raw.bytes().any(|b| b <= 0x20 || b == 0x7F || b == b'\\') {
        return None;
    }
    if raw.len() < 8 || !raw.as_bytes()[..8].eq_ignore_ascii_case(b"https://") {
        return None;
    }
    let after_scheme = &raw[8..];
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let rest = &after_scheme[authority_end..];
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains(':')
        || authority.contains('[')
        || authority.contains(']')
    {
        return None;
    }
    if !is_valid_external_hostname(authority) {
        return None;
    }
    if rest.bytes().any(|b| {
        !b.is_ascii_graphic()
            || matches!(
                b,
                b'\\' | b'"' | b'<' | b'>' | b'`' | b'{' | b'}' | b'|' | b'^'
            )
    }) {
        return None;
    }
    Some((authority, rest))
}
