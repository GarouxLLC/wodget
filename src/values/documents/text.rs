//! Immutable doc_text backing. The language's ordinary text codec stays bounded
//! to 4096 bytes; this type is admitted only through the document-specific path.
use super::Error;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocText {
    text: Arc<str>,
    accounting_bytes: usize,
}
impl serde::Serialize for DocText {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}
impl DocText {
    pub fn new(text: &str) -> Result<Self, Error> {
        if text.len() > crate::limits::document_source_bytes() {
            return Err(Error::LimitExceeded);
        }
        // Count canonical JSON string bytes without allocating another encoded
        // copy: quotes and control escapes matter for pending exports as well.
        let encoded = 2 + text
            .chars()
            .map(|c| match c {
                '"' | '\\' | '\u{8}' | '\u{c}' | '\n' | '\r' | '\t' => 2,
                '\u{0}'..='\u{1f}' => 6,
                _ => c.len_utf8(),
            })
            .sum::<usize>();
        let accounting_bytes = encoded.max(4 * text.encode_utf16().count());
        Ok(Self {
            text: Arc::from(text),
            accounting_bytes,
        })
    }
    pub fn decode(raw: &str) -> Result<Self, Error> {
        Self::new(&super::decode_text(raw)?)
    }
    pub fn as_str(&self) -> &str {
        &self.text
    }
    pub fn accounting_bytes(&self) -> usize {
        self.accounting_bytes
    }
}
