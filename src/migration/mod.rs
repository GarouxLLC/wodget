//! The label migration command: rewrite label-era source and policy into the
//! label-free form this compiler reads.
//!
//! The rewrites are a closed list, frozen in `docs/flow-contract-freeze.md`
//! section 3:
//!
//! 1. Source: delete the `public` or `private` keyword of an action
//!    parameter, a data compartment, a form state, a component state and an
//!    actor state.
//! 2. Source: delete the `accepts <label> returns <label>` clause of a host
//!    capability.
//! 3. Source: delete `browser presentation public;` and replace
//!    `browser presentation private;` with
//!    `browser host contract trusted_document_observers;`. That declaration is
//!    the only text the command ever writes into a source.
//! 4. Source and policy: delete the `disclosure` member of a host
//!    configuration. A configuration left with no member is deleted.
//! 5. Policy: delete operation `accepts` and `returns`, data `label` and actor
//!    `clearance`, and set `schema_version` to `3`.
//!
//! Every other byte is left as written. The command does not touch provider
//! contracts, bindings, approvals, plans or build plans; those are generated
//! again. It writes no flow contract and infers no forbidden edge: what a
//! label used to forbid is listed in the report for a person to decide.
//!
//! An input that is neither label-era nor label-free fails, and then nothing
//! is rewritten. An input that is already label-free is returned unchanged
//! with an empty report.

pub mod files;
mod json;
mod policy;
mod source;

pub use policy::policy;
pub use source::source;

use crate::Diagnostic;
use serde::Serialize;

/// The code of a failure of the migration itself. A source the parser rejects
/// keeps the parser's code.
pub const CODE: &str = "LABEL_MIGRATION";

/// The one declaration the command writes.
pub const HOST_CONTRACT_DECLARATION: &str = "browser host contract trusted_document_observers;";

/// The `disclosure` settings of the label era. The first approved nothing;
/// the other two approved a private value reaching a URL or browser storage.
pub(crate) const DISCLOSURE_SETTINGS: [&str; 3] =
    ["public_only", "private_to_url", "private_to_storage"];

/// A named place in the migrated input.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub line: usize,
    pub column: usize,
    /// What kind of construct this is, from a fixed vocabulary.
    pub construct: &'static str,
    /// The declaration it belongs to.
    pub name: String,
}

/// A declaration the label system guarded against private data. The gate is
/// gone; the endpoint is what a flow contract rule would name to state it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Gate {
    pub line: usize,
    pub column: usize,
    pub name: String,
    /// `capability_argument` or `host_effect`.
    pub endpoint: &'static str,
    /// The selectable effect of a `host_effect` endpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<&'static str>,
}

/// What one migration did, by location and name only. No value of the input
/// is copied into it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Where rewrite 3 wrote the host contract declaration.
    pub declarations_written: Vec<Entry>,
    /// Each annotation and member removed.
    pub removed: Vec<Entry>,
    /// Each declaration that was `private`. No rule now protects it.
    pub private_sources: Vec<Entry>,
    /// Each declaration that rejected private data: an operation or host
    /// capability that accepted only public data, a capability that writes a
    /// store that was `public`, an asset request, and a native `route:` or
    /// `external:` link, whose destination had to be public whatever its
    /// capability accepted. No rule now guards it.
    ///
    /// The list is what one file states, so it is not every gate the label
    /// system kept:
    ///
    /// - a source that carries no label is returned unchanged with an empty
    ///   report, so its asset requests and links are not listed;
    /// - a store write is reported from a source only for a store that file
    ///   declares, and a policy states the label of every store;
    /// - a query invalidated by a mutation is not listed for the
    ///   invalidation, only for what the query itself accepted;
    /// - a gate in a provider-neutral document (an egress port, a relay
    ///   writer) is not reported: those documents are not rewritten.
    pub former_gates: Vec<Gate>,
    /// Each `private_to_url` or `private_to_storage` setting removed.
    pub disclosure_settings: Vec<Entry>,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// A migrated input. `text` is the input itself when nothing was rewritten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub text: String,
    pub report: Report,
}

/// A refusal at the line and column of the input it names. The command
/// prints the position with the message.
fn failure(message: impl Into<String>, line: usize, column: usize) -> Diagnostic {
    let mut diagnostic = Diagnostic::new(CODE, message, line, column);
    diagnostic.generated = false;
    diagnostic
}

/// A refusal that no one position of the input explains: the input as a
/// whole, or a fault of the migration itself. No position is printed.
fn unplaced(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(CODE, message, 1, 1)
}

/// One-based lines and columns of the byte offsets of one text, columns
/// counted in characters. The text is read once; a lookup then reads at most
/// `Positions::STRIDE` bytes however long the text or its lines are.
struct Positions<'a> {
    bytes: &'a [u8],
    /// Byte offset of the first byte of each line.
    lines: Vec<usize>,
    /// Characters that start before byte `index * STRIDE`.
    characters: Vec<usize>,
}

impl<'a> Positions<'a> {
    const STRIDE: usize = 64;

    fn new(text: &'a str) -> Self {
        let bytes = text.as_bytes();
        let mut lines = vec![0];
        let mut characters = Vec::with_capacity(bytes.len() / Self::STRIDE + 1);
        let mut count = 0;
        for (at, byte) in bytes.iter().enumerate() {
            if at % Self::STRIDE == 0 {
                characters.push(count);
            }
            // A UTF-8 continuation byte starts no character.
            count += usize::from(byte & 0xC0 != 0x80);
            if *byte == b'\n' {
                lines.push(at + 1);
            }
        }
        if bytes.len().is_multiple_of(Self::STRIDE) {
            characters.push(count);
        }
        Self {
            bytes,
            lines,
            characters,
        }
    }

    /// Characters that start before `offset`.
    fn before(&self, offset: usize) -> usize {
        let mark = offset / Self::STRIDE;
        self.characters[mark]
            + self.bytes[mark * Self::STRIDE..offset]
                .iter()
                .filter(|byte| **byte & 0xC0 != 0x80)
                .count()
    }

    /// The position of `offset`, which is at most the length of the text.
    fn at(&self, offset: usize) -> (usize, usize) {
        let line = self.lines.partition_point(|start| *start <= offset);
        (
            line,
            1 + self.before(offset) - self.before(self.lines[line - 1]),
        )
    }
}

/// Apply replacements of disjoint byte ranges. Overlapping ranges are a fault
/// of the migration, not of the input, and nothing is produced.
fn apply(text: &str, mut edits: Vec<(usize, usize, &str)>) -> Result<String, Diagnostic> {
    edits.sort_by_key(|(start, end, _)| (*start, *end));
    if edits
        .windows(2)
        .any(|pair| pair[0].1 > pair[1].0 || pair[0].0 > pair[0].1)
        || edits.last().is_some_and(|(_, end, _)| *end > text.len())
    {
        return Err(unplaced(
            "internal error: rewrites overlap; nothing was rewritten",
        ));
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (start, end, replacement) in edits {
        out.push_str(&text[at..start]);
        out.push_str(replacement);
        at = end;
    }
    out.push_str(&text[at..]);
    Ok(out)
}

/// Where a former gate would be named in a flow contract: the selectable
/// effect of the host adapter when it has one, and otherwise the argument of
/// the capability.
fn endpoint(adapter: Option<&str>) -> (&'static str, Option<&'static str>) {
    use crate::flow_contract::vocabulary::{AdapterEffect, host_adapter_effect};
    match adapter
        .and_then(crate::providers::host::HostAdapter::parse)
        .map(host_adapter_effect)
    {
        Some(AdapterEffect::Selectable(effect)) => ("host_effect", Some(effect.name())),
        _ => ("capability_argument", None),
    }
}

#[cfg(test)]
mod tests {
    use super::Positions;

    /// The definition the table replaces: scan the text before the offset.
    fn scanned(text: &str, offset: usize) -> (usize, usize) {
        let before = &text[..offset];
        let line_start = before.rfind('\n').map_or(0, |at| at + 1);
        (
            1 + before.bytes().filter(|b| *b == b'\n').count(),
            1 + before[line_start..].chars().count(),
        )
    }

    #[test]
    fn a_position_is_the_line_and_the_character_column_of_a_byte_offset() {
        let long = "é".repeat(200);
        for text in [
            String::new(),
            "a".into(),
            "\n".into(),
            "a\r\nbé\n\ncd".into(),
            format!("{long}\n{long}x\n"),
            "x".repeat(Positions::STRIDE),
            "x".repeat(Positions::STRIDE * 3 + 1),
            format!("{}\n", "y".repeat(Positions::STRIDE - 1)),
        ] {
            let positions = Positions::new(&text);
            for offset in (0..=text.len()).filter(|at| text.is_char_boundary(*at)) {
                assert_eq!(
                    positions.at(offset),
                    scanned(&text, offset),
                    "{offset} in {text:?}"
                );
            }
        }
    }
}
