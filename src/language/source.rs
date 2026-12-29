//! Immutable source snapshots and Unicode-safe byte coordinates. No filesystem IO.
/// Canonical source suffix; legacy files remain valid without implicit rewrites.
pub const CANONICAL_EXTENSION: &str = "wodget";
pub const LEGACY_EXTENSION: &str = "ifc";

pub fn is_source_path(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| matches!(extension, CANONICAL_EXTENSION | LEGACY_EXTENSION))
}

pub const MAX_ORIGINS: usize = crate::limits::DEFAULT.origin_chain;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ByteRange {
    pub start: usize,
    pub end: usize,
}

/// 0-based UTF-16 line/character coordinate matching the LSP specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Utf16Position {
    pub line: u32,
    pub character: u32,
}

/// 0-based UTF-16 half-open range matching the LSP specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Utf16Range {
    pub start: Utf16Position,
    pub end: Utf16Position,
}

/// 1-based Unicode scalar line/column coordinate matching Wodget diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ScalarPosition {
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Origin {
    pub kind: OriginKind,
    pub span: super::ast::Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    Substitution,
    FunctionCall,
    ComponentUse,
    BehaviorUse,
    SlotFill,
    ImportAlias,
    Generated,
}

pub(crate) fn charge_origins(
    work: &mut usize,
    units: usize,
    span: super::ast::Span,
) -> Result<(), crate::Diagnostic> {
    *work = work.saturating_add(units);
    if *work > crate::limits::origin_work() {
        return Err(crate::Diagnostic::new(
            "SOURCE_LIMIT",
            "expansion origin budget exceeded",
            0,
            0,
        )
        .at_span(span));
    }
    Ok(())
}

/// Expansion annotation uses a dedicated origin budget, separate from syntax work. Never silently
/// truncate a chain and then report a successful check.
pub(crate) struct Expansion<'a> {
    chain: Vec<Origin>,
    work: &'a mut usize,
    overflow: bool,
}
impl<'a> Expansion<'a> {
    pub fn new(chain: Vec<Origin>, work: &'a mut usize) -> Self {
        Self {
            chain,
            work,
            overflow: false,
        }
    }
    fn append(&mut self, origins: &mut Vec<Origin>, span: super::ast::Span) {
        for origin in &self.chain {
            if origins.contains(origin) {
                continue;
            }
            *self.work = self.work.saturating_add(1);
            if *self.work > crate::limits::origin_work()
                || origins.len() >= crate::limits::origin_chain()
            {
                self.overflow = true;
                return;
            }
            origins.push(origin.clone());
        }
        if span.generated && !origins.iter().any(|o| o.kind == OriginKind::Generated) {
            *self.work = self.work.saturating_add(1);
            if origins.len() >= crate::limits::origin_chain()
                || *self.work > crate::limits::origin_work()
            {
                self.overflow = true;
                return;
            }
            origins.push(Origin {
                kind: OriginKind::Generated,
                span,
            });
        }
    }
    pub fn finish(self, span: super::ast::Span) -> Result<(), crate::Diagnostic> {
        if self.overflow {
            Err(
                crate::Diagnostic::new("SOURCE_LIMIT", "expansion origin budget exceeded", 0, 0)
                    .at_span(span),
            )
        } else {
            Ok(())
        }
    }
}
impl super::source_visit::Visitor for Expansion<'_> {
    fn span(&mut self, _span: &mut super::ast::Span) {}
    fn expression(&mut self, expr: &mut super::ast::Expr) {
        self.append(&mut expr.origins, expr.span);
    }
    fn action(&mut self, action: &mut super::ast::Action) {
        self.append(&mut action.origins, action.span);
    }
    fn node(&mut self, node: &mut super::ast::Node) {
        if !matches!(node, super::ast::Node::Text { .. }) {
            let span = node.span();
            self.append(node.origins_mut(), span);
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SourceFile {
    path: String,
    sha256: String,
    bytes: usize,
    line_starts: Vec<usize>,
    /// Source text stays in the compiler; metadata never embeds it in artifacts.
    #[serde(skip)]
    text: String,
}

impl SourceFile {
    /// `path` is a canonical project-relative identity from the source loader.
    pub fn new(path: String, text: &str) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(offset, _)| offset + 1));
        Self {
            path,
            sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
            bytes: text.len(),
            line_starts,
            text: text.into(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn digest(&self) -> &str {
        &self.sha256
    }

    pub fn len_bytes(&self) -> usize {
        self.bytes
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    pub fn line_starts(&self) -> &[usize] {
        &self.line_starts
    }

    pub fn range(&self, start: usize, end: usize) -> Option<ByteRange> {
        (start <= end
            && end <= self.bytes
            && self.text.is_char_boundary(start)
            && self.text.is_char_boundary(end))
        .then_some(ByteRange { start, end })
    }

    /// Existing parser coordinates use one-based Unicode scalar columns, not
    /// bytes or UTF-16 units. CRLF bytes are retained; LF starts the next line.
    pub fn offset(&self, line: usize, column: usize) -> Option<usize> {
        let start = *self.line_starts.get(line.checked_sub(1)?)?;
        let end = self.line_starts.get(line).copied().unwrap_or(self.bytes);
        let wanted = column.checked_sub(1)?;
        let mut chars = self.text[start..end].char_indices();
        if let Some((offset, _)) = chars.nth(wanted) {
            Some(start + offset)
        } else if wanted == self.text[start..end].chars().count() && line == self.line_starts.len()
        {
            Some(end)
        } else {
            None
        }
    }

    pub fn position(&self, offset: usize) -> Option<(usize, usize)> {
        self.range(offset, offset)?;
        let line = self.line_starts.partition_point(|start| *start <= offset);
        let start = self.line_starts[line - 1];
        Some((line, self.text[start..offset].chars().count() + 1))
    }

    /// One-based UTF-16 coordinates for editor clients. A column in the middle
    /// of a surrogate pair is invalid, rather than rounded to another scalar.
    pub fn offset_utf16(&self, line: usize, column: usize) -> Option<usize> {
        let start = *self.line_starts.get(line.checked_sub(1)?)?;
        let end = self.line_starts.get(line).copied().unwrap_or(self.bytes);
        let wanted = column.checked_sub(1)?;
        let mut units = 0;
        for (offset, ch) in self.text[start..end].char_indices() {
            if units == wanted {
                return Some(start + offset);
            }
            units += ch.len_utf16();
            if units > wanted {
                return None;
            }
        }
        (units == wanted && line == self.line_starts.len()).then_some(end)
    }

    pub fn position_utf16(&self, offset: usize) -> Option<(usize, usize)> {
        let (line, _) = self.position(offset)?;
        let start = self.line_starts[line - 1];
        Some((line, self.text[start..offset].encode_utf16().count() + 1))
    }

    /// 0-based UTF-16 position (LSP coordinates) for a UTF-8 byte offset.
    pub fn utf16_position(&self, offset: usize) -> Option<Utf16Position> {
        let (line, column) = self.position_utf16(offset)?;
        Some(Utf16Position {
            line: u32::try_from(line - 1).ok()?,
            character: u32::try_from(column - 1).ok()?,
        })
    }

    /// UTF-8 byte offset for a 0-based UTF-16 position (LSP coordinates).
    /// Returns `None` if out of bounds or in the middle of a UTF-16 surrogate pair.
    pub fn offset_from_utf16_position(&self, position: Utf16Position) -> Option<usize> {
        let line = usize::try_from(position.line).ok()?.checked_add(1)?;
        let column = usize::try_from(position.character).ok()?.checked_add(1)?;
        self.offset_utf16(line, column)
    }

    /// Clamps a 0-based UTF-16 position to the nearest valid UTF-8 char boundary on
    /// that line (snapping mid-surrogate positions back to the scalar start and
    /// clamping past-end positions to line content end). Useful for editor queries.
    pub fn offset_from_utf16_clamped(&self, position: Utf16Position) -> usize {
        if self.line_starts.is_empty() {
            return 0;
        }
        let line_idx = (position.line as usize).min(self.line_starts.len() - 1);
        let start = self.line_starts[line_idx];
        let mut end = self
            .line_starts
            .get(line_idx + 1)
            .copied()
            .unwrap_or(self.bytes);
        if end > start && self.text.as_bytes()[end - 1] == b'\n' {
            end -= 1;
            if end > start && self.text.as_bytes()[end - 1] == b'\r' {
                end -= 1;
            }
        }
        let wanted = position.character as usize;
        let mut units = 0usize;
        for (offset, ch) in self.text[start..end].char_indices() {
            if units >= wanted {
                return start + offset;
            }
            let next = units + ch.len_utf16();
            if next > wanted {
                return start + offset;
            }
            units = next;
        }
        end
    }

    /// Convert a UTF-8 `ByteRange` to a 0-based UTF-16 `Utf16Range`.
    pub fn utf16_range(&self, range: ByteRange) -> Option<Utf16Range> {
        let validated = self.range(range.start, range.end)?;
        Some(Utf16Range {
            start: self.utf16_position(validated.start)?,
            end: self.utf16_position(validated.end)?,
        })
    }

    /// Convert a 0-based UTF-16 `Utf16Range` to a UTF-8 `ByteRange`.
    pub fn byte_range_from_utf16(&self, range: Utf16Range) -> Option<ByteRange> {
        let start = self.offset_from_utf16_position(range.start)?;
        let end = self.offset_from_utf16_position(range.end)?;
        self.range(start, end)
    }

    /// Convert a compiler `Span` (using its byte range or falling back to its
    /// 1-based scalar line/column point) into a 0-based UTF-16 `Utf16Range`.
    pub fn utf16_range_for_span(&self, span: super::ast::Span) -> Option<Utf16Range> {
        let range = span.range.or_else(|| self.point(span.line, span.column))?;
        self.utf16_range(range)
    }

    /// Convert a 1-based Unicode scalar position to a 0-based UTF-16 position.
    pub fn scalar_to_utf16(&self, position: ScalarPosition) -> Option<Utf16Position> {
        let offset = self.offset(position.line, position.column)?;
        self.utf16_position(offset)
    }

    /// Convert a 0-based UTF-16 position to a 1-based Unicode scalar position.
    pub fn utf16_to_scalar(&self, position: Utf16Position) -> Option<ScalarPosition> {
        let offset = self.offset_from_utf16_position(position)?;
        let (line, column) = self.position(offset)?;
        Some(ScalarPosition { line, column })
    }

    /// A diagnostic with only a start coordinate highlights one actual scalar,
    /// or an empty interval at EOF. It never invents a containing expression.
    pub fn point(&self, line: usize, column: usize) -> Option<ByteRange> {
        let start = self.offset(line, column)?;
        let end = start + self.text[start..].chars().next().map_or(0, char::len_utf8);
        self.range(start, end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expansion_budgets_reject_instead_of_truncating_successful_metadata() {
        use crate::language::{
            ast::{Expr, ExprKind, Span, Value},
            source_visit::Visitor,
        };
        let site = Span::parsed(1, 1, 0, 1);
        let origin = Origin {
            kind: OriginKind::ComponentUse,
            span: site,
        };
        let mut expr = Expr {
            type_arguments: Vec::new(),
            kind: ExprKind::Literal(Value::Null),
            span: site,
            origins: vec![],
        };
        let mut work = crate::limits::origin_work();
        let mut expansion = Expansion::new(vec![origin.clone()], &mut work);
        expansion.expression(&mut expr);
        assert_eq!(expansion.finish(site).unwrap_err().code, "SOURCE_LIMIT");
        assert!(expr.origins.is_empty());
        expr.origins = (0..crate::limits::origin_chain())
            .map(|start| Origin {
                kind: OriginKind::Substitution,
                span: Span::parsed(1, start + 1, start, start + 1),
            })
            .collect();
        let mut work = 0;
        let mut expansion = Expansion::new(vec![origin.clone()], &mut work);
        expansion.expression(&mut expr);
        assert_eq!(expansion.finish(site).unwrap_err().code, "SOURCE_LIMIT");
        assert_eq!(expr.origins.len(), crate::limits::origin_chain());
        let mut generated = Expr {
            type_arguments: Vec::new(),
            kind: ExprKind::Literal(Value::Null),
            span: Span::default(),
            origins: vec![],
        };
        let mut expansion = Expansion::new(vec![origin], &mut work);
        expansion.expression(&mut generated);
        expansion.finish(site).unwrap();
        assert!(
            generated
                .origins
                .iter()
                .any(|o| o.kind == OriginKind::Generated)
        );
    }
    #[test]
    fn repeated_expansion_annotations_only_charge_new_retained_origins() {
        use crate::language::{
            ast::{Expr, ExprKind, Span, Value},
            source_visit::Visitor,
        };
        let span = Span::parsed(1, 1, 0, 1);
        let origin = Origin {
            kind: OriginKind::ComponentUse,
            span,
        };
        let mut expr = Expr {
            type_arguments: vec![],
            kind: ExprKind::Literal(Value::Null),
            span,
            origins: vec![origin.clone()],
        };
        let mut work = crate::limits::origin_work();
        let mut expansion = Expansion::new(vec![origin.clone(); 128], &mut work);
        expansion.expression(&mut expr);
        expansion.finish(span).unwrap();
        assert_eq!(work, crate::limits::origin_work());
        assert_eq!(expr.origins, vec![origin]);
        let mut expansion = Expansion::new(
            vec![Origin {
                kind: OriginKind::FunctionCall,
                span,
            }],
            &mut work,
        );
        expansion.expression(&mut expr);
        assert_eq!(expansion.finish(span).unwrap_err().code, "SOURCE_LIMIT");
        assert_eq!(expr.origins.len(), 1);
    }
    #[test]
    fn unicode_crlf_and_eof_round_trip_without_splitting_scalars() {
        let file = SourceFile::new("ui/view.ifc".into(), "a😀\r\nβ\n");
        assert_eq!(file.line_starts, [0, 7, 10]);
        assert_eq!(file.offset(1, 2), Some(1));
        assert_eq!(file.point(1, 2), Some(ByteRange { start: 1, end: 5 }));
        assert_eq!(file.offset(2, 1), Some(7));
        assert_eq!(file.point(3, 1), Some(ByteRange { start: 10, end: 10 }));
        for offset in 0..=file.bytes {
            if let Some((line, column)) = file.position(offset) {
                assert_eq!(file.offset(line, column), Some(offset));
            } else {
                assert!(!file.text().is_char_boundary(offset));
            }
        }
        assert_eq!(file.range(2, 5), None);
        assert_eq!(file.offset(1, 100), None);
        assert_eq!(file.offset(2, 3), None);
        assert_eq!(file.offset(0, 1), None);
        assert_eq!(file.offset(1, 0), None);
        assert_eq!(file.offset_utf16(1, 2), Some(1));
        assert_eq!(file.offset_utf16(1, 3), None);
        assert_eq!(file.offset_utf16(1, 4), Some(5));
        assert_eq!(file.offset_utf16(2, 3), None);
        for offset in 0..=file.bytes {
            if let Some((line, column)) = file.position_utf16(offset) {
                assert_eq!(file.offset_utf16(line, column), Some(offset));
            }
        }
    }

    #[test]
    fn metadata_preserves_exact_bytes_without_embedding_source() {
        let a = SourceFile::new("app.ifc".into(), "secret\r\n");
        let b = SourceFile::new("app.ifc".into(), "secret\n");
        assert_ne!(a.sha256, b.sha256);
        assert_eq!(a.sha256.len(), 64);
        assert!(!serde_json::to_string(&a).unwrap().contains("secret"));
        let bom = SourceFile::new("app.ifc".into(), "\u{feff}a");
        assert_eq!(bom.point(1, 1), Some(ByteRange { start: 0, end: 3 }));
        assert_eq!(
            SourceFile::new("empty.ifc".into(), "").offset(1, 1),
            Some(0)
        );
    }

    #[test]
    fn lsp_utf16_positions_ranges_and_scalar_conversions_handle_multibyte_and_surrogates() {
        let file = SourceFile::new("ui/app.wodget".into(), "a😀中\r\nβ𝄞z");
        // Line 0: 'a' (1B, 1u16), '😀' (4B, 2u16), '中' (3B, 1u16), '\r' (1B, 1u16), '\n' (1B, 1u16)
        // Line 1 starts at byte 10: 'β' (2B, 1u16), '𝄞' (4B, 2u16), 'z' (1B, 1u16)
        assert_eq!(file.len_bytes(), 17);
        assert_eq!(file.line_count(), 2);

        // Byte offset <-> 0-based UTF-16 position
        assert_eq!(
            file.utf16_position(0),
            Some(Utf16Position {
                line: 0,
                character: 0
            })
        );
        assert_eq!(
            file.utf16_position(1),
            Some(Utf16Position {
                line: 0,
                character: 1
            })
        );
        assert_eq!(
            file.utf16_position(5),
            Some(Utf16Position {
                line: 0,
                character: 3
            })
        );
        assert_eq!(
            file.utf16_position(8),
            Some(Utf16Position {
                line: 0,
                character: 4
            })
        );
        assert_eq!(
            file.utf16_position(12),
            Some(Utf16Position {
                line: 1,
                character: 1
            })
        );
        assert_eq!(
            file.utf16_position(16),
            Some(Utf16Position {
                line: 1,
                character: 3
            })
        );
        assert_eq!(
            file.utf16_position(17),
            Some(Utf16Position {
                line: 1,
                character: 4
            })
        );
        // Interior UTF-8 bytes are rejected
        assert_eq!(file.utf16_position(2), None);
        assert_eq!(file.utf16_position(13), None);

        // Mid-surrogate UTF-16 column is rejected strictly, clamped cleanly by clamped helper
        assert_eq!(
            file.offset_from_utf16_position(Utf16Position {
                line: 0,
                character: 2
            }),
            None
        );
        assert_eq!(
            file.offset_from_utf16_clamped(Utf16Position {
                line: 0,
                character: 2
            }),
            1
        );
        assert_eq!(
            file.offset_from_utf16_clamped(Utf16Position {
                line: 0,
                character: 99
            }),
            8
        );
        assert_eq!(
            file.offset_from_utf16_clamped(Utf16Position {
                line: 1,
                character: 2
            }),
            12
        );
        assert_eq!(
            file.offset_from_utf16_clamped(Utf16Position {
                line: 99,
                character: 99
            }),
            17
        );

        // ByteRange <-> Utf16Range round-trip spanning surrogate pair across lines
        let br = ByteRange { start: 1, end: 16 };
        let ur = file.utf16_range(br).unwrap();
        assert_eq!(
            ur,
            Utf16Range {
                start: Utf16Position {
                    line: 0,
                    character: 1
                },
                end: Utf16Position {
                    line: 1,
                    character: 3
                },
            }
        );
        assert_eq!(file.byte_range_from_utf16(ur), Some(br));

        // 1-based ScalarPosition <-> 0-based Utf16Position
        assert_eq!(
            file.scalar_to_utf16(ScalarPosition { line: 1, column: 3 }),
            Some(Utf16Position {
                line: 0,
                character: 3
            })
        );
        assert_eq!(
            file.utf16_to_scalar(Utf16Position {
                line: 1,
                character: 3
            }),
            Some(ScalarPosition { line: 2, column: 3 })
        );

        // Span conversion (with range and with line/column fallback)
        let span_with_range = crate::language::ast::Span::parsed(1, 2, 1, 5);
        assert_eq!(
            file.utf16_range_for_span(span_with_range),
            Some(Utf16Range {
                start: Utf16Position {
                    line: 0,
                    character: 1
                },
                end: Utf16Position {
                    line: 0,
                    character: 3
                },
            })
        );
        let span_point_only = crate::language::ast::Span {
            line: 2,
            column: 2,
            file: Some(0),
            range: None,
            generated: false,
        };
        assert_eq!(
            file.utf16_range_for_span(span_point_only),
            Some(Utf16Range {
                start: Utf16Position {
                    line: 1,
                    character: 1
                },
                end: Utf16Position {
                    line: 1,
                    character: 3
                },
            })
        );
    }
}
