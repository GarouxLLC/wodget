//! UIX-07 deterministic document foundation. No DOM, network or host handles.
//! Pure codecs and retention decisions; source/runtime integration is separate.
mod codec;
pub mod editor_model;
mod editor_model_javascript;
pub mod editor_session;
mod editor_session_javascript;
mod export;
mod export_javascript;
mod javascript;
mod markdown;
mod markdown_javascript;
mod markdown_scan;
mod profile;
pub mod retention;
mod retention_javascript;
mod shape;
mod store_javascript;
mod text;
pub use codec::{Error, LinkAdmission, NoLinks, WireDocument, decode as decode_wire};
pub use export::{export, semantic};
pub use markdown::{Format, ParseOptions, ParseResult, ParseWarning, WarningCode, parse};
pub use profile::{Document, decode};
pub use shape::{contains, frame_limit};
pub use text::DocText;

/// Pure target routines, shared by the runtime and the real-browser parity gate.
pub fn javascript() -> String {
    crate::limits::javascript(
        &[
            javascript::SOURCE,
            markdown_javascript::SOURCE,
            export_javascript::SOURCE,
            editor_model_javascript::SOURCE,
            editor_session_javascript::SOURCE,
        ]
        .concat(),
    )
}

/// Emitted immutable-value ownership layer, including its pure dependencies.
pub fn store_javascript() -> String {
    crate::limits::javascript(
        &[
            javascript(),
            retention::javascript(),
            store_javascript::SOURCE.into(),
        ]
        .concat(),
    )
}

pub const MAX_NODES: usize = crate::limits::DEFAULT.document_nodes;
pub const MAX_DEPTH: usize = crate::limits::DEFAULT.document_depth;
pub const MAX_TEXT_BYTES: usize = crate::limits::DEFAULT.document_text_bytes;
pub const MAX_WIRE_BYTES: usize = crate::limits::DEFAULT.document_wire_bytes;
pub const MAX_SOURCE_BYTES: usize = crate::limits::DEFAULT.document_source_bytes;
pub const MAX_MEDIA_REFERENCES: usize = crate::limits::DEFAULT.document_media;
pub const MAX_TABLES: usize = crate::limits::DEFAULT.document_tables;
pub const MAX_TABLE_ROWS: usize = crate::limits::DEFAULT.document_rows;
pub const MAX_TABLE_COLUMNS: usize = crate::limits::DEFAULT.document_columns;

/// Validate the standalone doc_text wire value without widening ordinary text.
pub fn decode_text(raw: &str) -> Result<String, Error> {
    // A UTF-8 byte can require at most six JSON bytes (e.g. a control escape).
    if raw.len() > crate::limits::document_text_wire_bytes() {
        return Err(Error::LimitExceeded);
    }
    let value: String = serde_json::from_str(raw).map_err(|_| Error::InvalidInput)?;
    if value.len() > crate::limits::document_source_bytes() {
        return Err(Error::LimitExceeded);
    }
    Ok(value)
}
