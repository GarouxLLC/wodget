//! One document language and base direction per build, independent of formatting.
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Ltr,
    Rtl,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ltr => "ltr",
            Self::Rtl => "rtl",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentPolicy {
    #[serde(deserialize_with = "language")]
    language: String,
    pub direction: Direction,
}

impl Default for DocumentPolicy {
    fn default() -> Self {
        Self {
            language: "en".into(),
            direction: Direction::Ltr,
        }
    }
}

impl DocumentPolicy {
    pub fn language(&self) -> &str {
        &self.language
    }
}

// Structural subset of BCP 47. No registry or OS locale lookup. Keep the
// supplied spelling stable across policy, manifest, ledger and HTML.
fn language<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let tag = String::deserialize(deserializer)?;
    let mut parts = tag.split('-').peekable();
    let alpha = |s: &str| s.bytes().all(|b| b.is_ascii_alphabetic());
    let primary = parts
        .next()
        .is_some_and(|s| (2..=3).contains(&s.len()) && alpha(s));
    if parts.peek().is_some_and(|s| s.len() == 4 && alpha(s)) {
        parts.next();
    }
    let region = parts.next().is_none_or(|s| {
        (s.len() == 2 && alpha(s)) || (s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
    });
    if !primary || !region || parts.next().is_some() {
        return Err(serde::de::Error::custom(
            "document.language requires a two- or three-letter language, optional script and optional region",
        ));
    }
    Ok(tag)
}
