//! Data-only, bounded canonical evidence transport. No generated source/code.
use super::*;
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};

/// Evidence is an opt-in maintainer artifact, often much larger than source.
/// These limits do not change normal compiler admission or solver budgets.
pub const MAX_BYTES: usize = crate::limits::DEFAULT.flow_evidence_bytes;
pub const MAX_VALUES: usize = crate::limits::DEFAULT.flow_evidence_values;

struct Counter<'a>(&'a mut usize);
impl<'de> DeserializeSeed<'de> for Counter<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        *self.0 = self
            .0
            .checked_sub(1)
            .ok_or_else(|| serde::de::Error::custom("evidence value budget"))?;
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Counter<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("bounded JSON data")
    }
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<(), A::Error> {
        while a.next_element_seed(Counter(self.0))?.is_some() {}
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<(), A::Error> {
        while a.next_key_seed(Counter(self.0))?.is_some() {
            a.next_value_seed(Counter(self.0))?;
        }
        Ok(())
    }
}
pub fn decode(bytes: &[u8]) -> Result<Evidence, String> {
    if bytes.len() > crate::limits::flow_evidence_bytes() {
        return Err("evidence byte budget".into());
    }
    let mut remaining = crate::limits::flow_evidence_values();
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    Counter(&mut remaining)
        .deserialize(&mut parser)
        .map_err(|e| e.to_string())?;
    parser.end().map_err(|e| e.to_string())?;
    let data: Evidence = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if data.schema != "flow-kernel-evidence-v1" || data.model != "flow-kernel-model-v1" {
        return Err("unsupported evidence/model version".into());
    }
    // Also rejects duplicate keys, unknown unit-variant members, whitespace,
    // alternate numeric spellings, and values lost during decoding.
    if canonical(&data)? != bytes {
        return Err("evidence is not canonical".into());
    }
    Ok(data)
}

struct Size {
    bytes: usize,
}
impl std::io::Write for Size {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(bytes.len())
            .filter(|n| *n <= crate::limits::flow_evidence_bytes())
            .ok_or_else(|| std::io::Error::other("evidence byte budget"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub(super) fn size<T: serde::Serialize>(value: &T) -> Result<usize, String> {
    let mut out = Size { bytes: 0 };
    serde_json::to_writer(&mut out, value).map_err(|e| e.to_string())?;
    Ok(out.bytes)
}
pub fn encode(data: &Evidence) -> Result<Vec<u8>, String> {
    size(data)?;
    let bytes = canonical(data)?;
    // Export and import use precisely the same version and limits.
    decode(&bytes)?;
    Ok(bytes)
}
