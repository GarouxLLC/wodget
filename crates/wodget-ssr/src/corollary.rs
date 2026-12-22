//! Corollary Platform SSR host context hooks.
//!
//! Carries per-request authenticated viewer metadata, the page-binding token
//! stamped onto `<html data-corollary-binding="...">` for `409 session.changed`
//! detection during post-hydration mutations, and vetted forwarding headers
//! propagated to [`crate::transport::SsrTransport`].
//!
//! Any real backend or Corollary provider retains full server-side
//! authorization; this context never bypasses broker mediation or server-side
//! access control.

use std::{collections::BTreeMap, io};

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

/// Per-request Corollary Platform host metadata passed into SSR streaming.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CorollaryHostContext {
    /// Serialized JSON payload for `session_info` / `platform.current_viewer`
    /// effects fulfilled during SSR.
    pub viewer_json: Option<String>,
    /// Opaque binding token stamped onto `<html data-corollary-binding="...">`
    /// so the client can detect session transitions (`409 session.changed`).
    pub page_binding_token: Option<String>,
    /// Explicit headers forwarded to [`crate::transport::SsrTransport`] query
    /// requests (keys normalized to lowercase ASCII).
    pub forward_headers: BTreeMap<String, String>,
}

impl CorollaryHostContext {
    /// Creates an empty Corollary host context.
    pub const fn new() -> Self {
        Self {
            viewer_json: None,
            page_binding_token: None,
            forward_headers: BTreeMap::new(),
        }
    }

    /// Sets the serialized JSON viewer payload for `session_info` /
    /// `platform.current_viewer`.
    pub fn with_viewer_json(mut self, viewer_json: impl Into<String>) -> Self {
        self.viewer_json = Some(viewer_json.into());
        self
    }

    /// Sets the page binding token stamped onto `<html data-corollary-binding="...">`.
    pub fn with_page_binding_token(mut self, token: impl Into<String>) -> Self {
        self.page_binding_token = Some(token.into());
        self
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
