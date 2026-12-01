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
    pub(crate) fn new(path: String, text: &str) -> Self {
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
}
