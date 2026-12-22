//! Host-neutral SSR request context hooks.
//!
//! Carries optional per-request authenticated viewer metadata, host-configured
//! read-only viewer operation names, validated `<html data-*>` attributes (such
//! as a host session-binding token for post-hydration session-change detection),
//! and vetted forwarding headers propagated to [`crate::transport::SsrTransport`]
//! on same-origin routes.
//!
//! Any real backend or provider retains full server-side authorization; this
//! context never bypasses broker mediation or server-side access control.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

const MAX_HTML_DATA_ATTR_NAME_BYTES: usize = 64;

/// Validates an HTTP header token name (RFC 7230 tchar, non-empty, no CR/LF/NUL/whitespace).
pub(crate) fn is_valid_http_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// Validates an HTTP header value (rejects CR, LF, NUL, and ASCII control characters).
pub(crate) fn is_valid_http_header_value(value: &str) -> bool {
    !value.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// Validates a host `<html data-*>` attribute name (lowercase ASCII `data-<suffix>`,
/// excluding reserved `data-wodget-*`, `data-app-base`, and `data-ready` attributes).
pub(crate) fn is_valid_html_data_attr_name(name: &str) -> bool {
    if name.len() > MAX_HTML_DATA_ATTR_NAME_BYTES {
        return false;
    }
    let Some(suffix) = name.strip_prefix("data-") else {
        return false;
    };
    if suffix.is_empty()
        || name.starts_with("data-wodget-")
        || matches!(name, "data-app-base" | "data-ready")
    {
        return false;
    }
    let bytes = suffix.as_bytes();
    (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Validates an `<html data-*>` attribute value (rejects ASCII control characters).
pub(crate) fn is_valid_html_data_attr_value(value: &str) -> bool {
    !value.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// Per-request host metadata passed into SSR streaming.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SsrHostContext {
    /// Serialized JSON payload for `session_info` host adapters and any
    /// explicitly listed [`Self::viewer_operations`] fulfilled during SSR.
    pub viewer_json: Option<String>,
    /// Explicit read-only `OP_QUERY` operation names (beyond the `session_info`
    /// host adapter) that may be fulfilled from [`Self::viewer_json`] when the
    /// calling actor holds an approved read-only grant for that operation.
    pub viewer_operations: BTreeSet<String>,
    /// Validated `data-*` attributes stamped onto the root `<html>` element
    /// (keys normalized to lowercase ASCII; reserved `data-wodget-*`,
    /// `data-app-base`, and `data-ready` attributes are rejected).
    pub html_data_attrs: BTreeMap<String, String>,
    /// Explicit headers forwarded to [`crate::transport::SsrTransport`] same-origin
    /// query requests (keys normalized to lowercase ASCII).
    pub forward_headers: BTreeMap<String, String>,
}

impl SsrHostContext {
    /// Creates an empty host context.
    pub const fn new() -> Self {
        Self {
            viewer_json: None,
            viewer_operations: BTreeSet::new(),
            html_data_attrs: BTreeMap::new(),
            forward_headers: BTreeMap::new(),
        }
    }

    /// Sets the serialized JSON viewer payload for `session_info` and any
    /// configured [`Self::viewer_operations`].
    pub fn with_viewer_json(mut self, viewer_json: impl Into<String>) -> Self {
        self.viewer_json = Some(viewer_json.into());
        self
    }

    /// Registers an explicit read-only `OP_QUERY` operation name that may be
    /// fulfilled from [`Self::viewer_json`] when the actor holds an approved
    /// read-only grant for it.
    ///
    /// Fail-closed: empty names or names containing ASCII control characters
    /// are ignored.
    pub fn with_viewer_operation(mut self, operation: impl Into<String>) -> Self {
        let operation = operation.into();
        if !operation.is_empty() && !operation.bytes().any(|b| b < 0x20 || b == 0x7f) {
            self.viewer_operations.insert(operation);
        }
        self
    }

    /// Inserts a validated `<html data-*>` attribute (normalized to lowercase
    /// ASCII name).
    ///
    /// Fail-closed: names that do not start with `data-`, contain invalid
    /// characters, collide with reserved `data-wodget-*` / `data-app-base` /
    /// `data-ready` attributes, or values containing ASCII control characters
    /// are ignored.
    pub fn with_html_data_attr(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        let lower = name.into().to_ascii_lowercase();
        let value = value.into();
        if is_valid_html_data_attr_name(&lower) && is_valid_html_data_attr_value(&value) {
            self.html_data_attrs.insert(lower, value);
        }
        self
    }

    /// Fallible variant of [`Self::with_html_data_attr`] that rejects invalid
    /// or reserved attribute names and values containing control characters.
    pub fn try_with_html_data_attr(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> io::Result<Self> {
        let raw_name = name.into();
        let lower = raw_name.to_ascii_lowercase();
        let value = value.into();
        if !is_valid_html_data_attr_name(&lower) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid or reserved HTML data attribute name {raw_name:?}"),
            ));
        }
        if !is_valid_html_data_attr_value(&value) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid HTML data attribute value for {raw_name:?}"),
            ));
        }
        self.html_data_attrs.insert(lower, value);
        Ok(self)
    }

    /// Inserts a validated forwarded header (normalized to lowercase ASCII name).
    ///
    /// Fail-closed: headers with invalid token names or values containing CR, LF,
    /// NUL, or other ASCII control characters are ignored.
    pub fn with_forward_header(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        let name = name.into();
        let value = value.into();
        if is_valid_http_header_name(&name) && is_valid_http_header_value(&value) {
            self.forward_headers
                .insert(name.to_ascii_lowercase(), value);
        }
        self
    }

    /// Fallible variant of [`Self::with_forward_header`] that rejects invalid
    /// header names or values containing CR, LF, NUL, or control characters.
    pub fn try_with_forward_header(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> io::Result<Self> {
        let name = name.into();
        let value = value.into();
        if !is_valid_http_header_name(&name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid HTTP forward header name {name:?}"),
            ));
        }
        if !is_valid_http_header_value(&value) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid HTTP forward header value for {name:?}"),
            ));
        }
        self.forward_headers
            .insert(name.to_ascii_lowercase(), value);
        Ok(self)
    }
}
