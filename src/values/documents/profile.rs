//! Language-facing documents are the Markdown-representable subset of the
//! lower-level wire tree. Structural validation alone does not create one.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub(super) wire: std::sync::Arc<WireDocument>,
}
impl serde::Serialize for Document {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Reuse the private immutable normalized tree, never parse our own wire.
        self.wire.normalized().serialize(serializer)
    }
}
impl Document {
    pub fn canonical(&self) -> &str {
        self.wire.canonical()
    }
    pub fn digest(&self) -> &[u8; 32] {
        self.wire.digest()
    }
    pub fn node_count(&self) -> usize {
        self.wire.node_count()
    }
    pub fn accounting_bytes(&self) -> usize {
        self.wire.accounting_bytes()
    }
}

pub fn decode(raw: &str, policy: &impl LinkAdmission) -> Result<Document, Error> {
    admit(decode_wire(raw, policy)?, policy)
}

pub(super) fn admit(wire: WireDocument, policy: &impl LinkAdmission) -> Result<Document, Error> {
    // There is no serialized-data escape hatch. A single bounded render/reparse
    // checks semantic fidelity, independent of node IDs and source whitespace.
    // parse_wire calls only the structural codec, so this does not recurse.
    let options = ParseOptions { references: true };
    let markdown = super::export::render(&wire, Format::Markdown, options, policy)?;
    let restored = super::markdown::parse_wire(&markdown, Format::Markdown, options, policy)?;
    if super::export::semantic_wire(&wire)? != super::export::semantic_wire(&restored.document)? {
        return Err(Error::InvalidInput);
    }
    Ok(Document {
        wire: std::sync::Arc::new(wire),
    })
}
