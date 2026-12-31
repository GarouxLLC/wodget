//! Shared pure-Rust data types, coordinates, diffs, and text helpers for `wodget::ide`.

use crate::{
    ast::{Span, Type},
    language::source::{ByteRange, SourceFile},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Zero-based line and UTF-16 code-unit column for LSP clients.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Utf16Position {
    pub line: usize,
    pub character: usize,
}

/// Unified source span carrying 1-based scalar coordinates, UTF-8 byte offsets,
/// and 0-based UTF-16 coordinates for LSP interoperability.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdeSpan {
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub utf16_start: Utf16Position,
    pub utf16_end: Utf16Position,
}

impl IdeSpan {
    /// Builds an [`IdeSpan`] from a UTF-8 byte range in `source`.
    pub fn from_byte_range(source: &SourceFile, range: ByteRange) -> Self {
        let len = source.text().len();
        let start = clamp_char_boundary(source.text(), range.start.min(len));
        let end = clamp_char_boundary(source.text(), range.end.max(start).min(len));
        let (start_line, start_col) = source.position(start).unwrap_or((1, 1));
        let (end_line, end_col) = source.position(end).unwrap_or((start_line, start_col));
        let (u16_sl, u16_sc) = source.position_utf16(start).unwrap_or((1, 1));
        let (u16_el, u16_ec) = source.position_utf16(end).unwrap_or((u16_sl, u16_sc));
        Self {
            start_line,
            start_col,
            end_line,
            end_col,
            start_byte: start,
            end_byte: end,
            utf16_start: Utf16Position {
                line: u16_sl.saturating_sub(1),
                character: u16_sc.saturating_sub(1),
            },
            utf16_end: Utf16Position {
                line: u16_el.saturating_sub(1),
                character: u16_ec.saturating_sub(1),
            },
        }
    }

    /// Builds an [`IdeSpan`] from a compiler [`Span`] and optional [`SourceFile`].
    pub fn from_ast_span(span: Span, source: Option<&SourceFile>) -> Self {
        if let Some(sf) = source {
            if let Some(range) = span.range {
                return Self::from_byte_range(sf, range);
            }
            if span.line > 0
                && span.column > 0
                && let Some(range) = sf.point(span.line, span.column)
            {
                return Self::from_byte_range(sf, range);
            }
        }
        let line = span.line.max(1);
        let col = span.column.max(1);
        let (start_byte, end_byte) = span.range.map_or((0, 0), |r| (r.start, r.end));
        Self {
            start_line: line,
            start_col: col,
            end_line: line,
            end_col: col,
            start_byte,
            end_byte,
            utf16_start: Utf16Position {
                line: line.saturating_sub(1),
                character: col.saturating_sub(1),
            },
            utf16_end: Utf16Position {
                line: line.saturating_sub(1),
                character: col.saturating_sub(1),
            },
        }
    }

    /// Builds a point span at 1-based `(line, col)` in `source`.
    pub fn point_in_source(source: &SourceFile, line: usize, col: usize) -> Self {
        let line = line.max(1);
        let col = col.max(1);
        if let Some(range) = source.point(line, col) {
            Self::from_byte_range(source, range)
        } else {
            Self {
                start_line: line,
                start_col: col,
                end_line: line,
                end_col: col,
                start_byte: 0,
                end_byte: 0,
                utf16_start: Utf16Position {
                    line: line.saturating_sub(1),
                    character: col.saturating_sub(1),
                },
                utf16_end: Utf16Position {
                    line: line.saturating_sub(1),
                    character: col.saturating_sub(1),
                },
            }
        }
    }

    /// Returns `true` if 1-based `(line, column)` lies within this span (inclusive of start/end).
    pub fn contains_position(&self, line: usize, column: usize) -> bool {
        if line < self.start_line || line > self.end_line {
            return false;
        }
        if line == self.start_line && column < self.start_col {
            return false;
        }
        if line == self.end_line && column > self.end_col.max(self.start_col) {
            return false;
        }
        true
    }
}

fn clamp_char_boundary(text: &str, mut byte: usize) -> usize {
    if byte > text.len() {
        byte = text.len();
    }
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

/// Diagnostic severity level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdeSeverity {
    Error,
    Warning,
    Info,
}

/// A file-scoped text replacement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEdit {
    pub file: String,
    pub span: IdeSpan,
    pub new_text: String,
}

/// Deterministic set of workspace text edits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceEdit {
    pub edits: Vec<TextEdit>,
}

impl WorkspaceEdit {
    pub fn single(file: impl Into<String>, span: IdeSpan, new_text: impl Into<String>) -> Self {
        Self {
            edits: vec![TextEdit {
                file: file.into(),
                span,
                new_text: new_text.into(),
            }],
        }
    }

    /// Applies all edits belonging to each file, returning updated contents per touched file.
    pub fn apply_to_files(
        &self,
        files: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, IdeError> {
        let mut by_file: BTreeMap<&str, Vec<&TextEdit>> = BTreeMap::new();
        for edit in &self.edits {
            by_file.entry(edit.file.as_str()).or_default().push(edit);
        }
        let mut updated = BTreeMap::new();
        for (path, mut file_edits) in by_file {
            let Some(original) = files.get(path) else {
                return Err(IdeError::new(
                    "EDIT_FILE_NOT_FOUND",
                    format!("cannot apply edit: file `{path}` is not in the workspace"),
                ));
            };
            // Sort descending by start_byte so earlier offsets stay valid.
            file_edits.sort_by(|a, b| {
                b.span
                    .start_byte
                    .cmp(&a.span.start_byte)
                    .then(b.span.end_byte.cmp(&a.span.end_byte))
            });
            let mut text = original.clone();
            let mut last_start = usize::MAX;
            for edit in file_edits {
                let start = edit.span.start_byte;
                let end = edit.span.end_byte;
                if start > end
                    || end > text.len()
                    || end > last_start
                    || !text.is_char_boundary(start)
                    || !text.is_char_boundary(end)
                {
                    return Err(IdeError::new(
                        "EDIT_INVALID_RANGE",
                        format!("invalid or overlapping edit range {start}..{end} in `{path}`"),
                    ));
                }
                text.replace_range(start..end, &edit.new_text);
                last_start = start;
            }
            updated.insert(path.to_owned(), text);
        }
        Ok(updated)
    }
}

/// Machine-applicable quick fix attached to a diagnostic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickFix {
    pub title: String,
    pub kind: String,
    pub edits: WorkspaceEdit,
}

/// Related diagnostic location.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedLocation {
    pub file: String,
    pub span: IdeSpan,
    pub message: String,
}

/// Enriched compiler/IDE diagnostic (spec Sections 2.2 & 4.1A).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdeDiagnostic {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wcag_sc: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_fix: Option<String>,
    /// Deterministic snapshot-bound diagnostic identifier for unambiguous quick-fix targeting.
    #[serde(default)]
    pub diagnostic_id: String,
    pub code: String,
    pub severity: IdeSeverity,
    pub file: String,
    pub span: IdeSpan,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<RelatedLocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick_fixes: Vec<QuickFix>,
}

/// Computes a deterministic, snapshot-bound diagnostic identifier.
///
/// The ID binds to `snapshot_fingerprint` (so edits invalidate stale IDs) and
/// incorporates `(file, severity, code, start_byte, end_byte, message, occurrence_index)`
/// so diagnostics sharing file/code/line remain uniquely addressable.
pub(crate) fn compute_diagnostic_id(
    snapshot_fingerprint: &str,
    file: &str,
    severity: IdeSeverity,
    code: &str,
    span: IdeSpan,
    message: &str,
    occurrence_index: usize,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"wodget-ide-diag-v1\0");
    hasher.update(snapshot_fingerprint.as_bytes());
    hasher.update(b"\0");
    hasher.update(file.as_bytes());
    hasher.update(b"\0");
    hasher.update(match severity {
        IdeSeverity::Error => b"error\0".as_slice(),
        IdeSeverity::Warning => b"warning\0".as_slice(),
        IdeSeverity::Info => b"info\0".as_slice(),
    });
    hasher.update(code.as_bytes());
    hasher.update(b"\0");
    hasher.update((span.start_byte as u64).to_le_bytes());
    hasher.update((span.end_byte as u64).to_le_bytes());
    hasher.update(message.as_bytes());
    hasher.update(b"\0");
    hasher.update((occurrence_index as u64).to_le_bytes());
    let digest = format!("{:x}", hasher.finalize());
    format!("diag_{}", &digest[..16])
}

/// Output of [`crate::ide::IdeEngine::diagnose`].
///
/// For application workspaces, `valid` is `true` only when `error_count == 0`
/// **and** `semantic_checks_run` is `true`. For standalone library-only
/// workspaces (every `.wodget`/`.ifc` file is a `module`), parse and link
/// checks run without requiring `policy.json`; `semantic_checks_run` is `false`
/// with `"policy_and_app_checks"` in `checks_skipped`, and `valid` reflects
/// whether parse/link checks succeeded (`error_count == 0`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnoseResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y_report: Option<crate::analysis::a11y::WcagLedger>,
    pub valid: bool,
    #[serde(default)]
    pub semantic_checks_run: bool,
    #[serde(default)]
    pub checks_skipped: Vec<String>,
    pub error_count: usize,
    pub warning_count: usize,
    pub diagnostics: Vec<IdeDiagnostic>,
}

/// Error returned by IDE operations (invalid path, budget exceeded, missing file, etc.).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdeError {
    pub code: String,
    pub message: String,
}

impl IdeError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for IdeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for IdeError {}

/// Location pointing to a file and span.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub file: String,
    pub span: IdeSpan,
}

/// Pretty-prints a Wodget AST [`Type`] in canonical source syntax.
pub fn format_type(ty: &Type) -> String {
    match ty {
        Type::Application(app) => {
            let args: Vec<String> = app.arguments.iter().map(format_type).collect();
            format!("{}<{}>", app.name, args.join(", "))
        }
        Type::Abstract(name, _) => name.to_string(),
        Type::Asset(kind) => format!("asset<{kind:?}>").to_lowercase(),
        Type::ElementRef(kind) => format!("ref<{kind:?}>").to_lowercase(),
        Type::Local(kind) => kind.spelling().into(),
        Type::Anchor => "anchor".into(),
        Type::Text => "text".into(),
        Type::Number => "number".into(),
        Type::Bool => "bool".into(),
        Type::Record(name) => name.clone(),
        Type::List(inner) => format!("list<{}>", format_type(inner)),
        Type::Option(inner) => format!("option<{}>", format_type(inner)),
        Type::Patch(inner) => format!("patch<{}>", format_type(inner)),
        Type::Outcome(inner) => format!("outcome<{}>", format_type(inner)),
        Type::Form(inner) => format!("form<{}>", format_type(inner)),
        Type::Submission(inner) => format!("submission<{}>", format_type(inner)),
        Type::Issue(inner) => format!("issue<{}>", format_type(inner)),
        Type::Flags(inner) => format!("flags<{}>", format_type(inner)),
        Type::Snapshot(inner) => format!("snapshot<{}>", format_type(inner)),
        Type::QueryEntry(inner) => format!("query_entry<{}>", format_type(inner)),
        Type::Null => "null".into(),
        Type::Never => "never".into(),
    }
}

/// Computes bounded Levenshtein edit distance between two ASCII/UTF-8 strings.
pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.is_empty() {
        return b_chars.len();
    }
    if b_chars.is_empty() {
        return a_chars.len();
    }
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

/// Ranks candidate identifiers closest to `needle` by edit distance (with
/// prefix and case-insensitive bonus), returning up to `limit` unique names.
pub fn rank_candidates<'a>(
    needle: &str,
    pool: impl IntoIterator<Item = &'a str>,
    limit: usize,
) -> Vec<String> {
    if needle.is_empty() || limit == 0 {
        return Vec::new();
    }
    let needle_lower = needle.to_ascii_lowercase();
    let max_dist = match needle.chars().count() {
        0..=2 => 1,
        3..=5 => 2,
        6..=10 => 3,
        _ => 4,
    };
    let mut scored: Vec<(usize, usize, String)> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for cand in pool {
        if cand.is_empty() || cand == needle || !seen.insert(cand) {
            continue;
        }
        let cand_lower = cand.to_ascii_lowercase();
        let dist = levenshtein_distance(&needle_lower, &cand_lower);
        let prefix_match =
            cand_lower.starts_with(&needle_lower) || needle_lower.starts_with(&cand_lower);
        if dist <= max_dist || (prefix_match && dist <= max_dist + 2) {
            let bonus = usize::from(!prefix_match);
            scored.push((dist, bonus, cand.to_owned()));
        }
    }
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    scored.into_iter().take(limit).map(|(_, _, s)| s).collect()
}

/// Generates a deterministic unified diff between `old_text` and `new_text` for `path`.
pub fn unified_diff(path: &str, old_text: &str, new_text: &str) -> String {
    if old_text == new_text {
        return String::new();
    }
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();

    // Find common prefix and suffix to emit compact, deterministic hunks.
    let mut prefix = 0usize;
    let min_len = old_lines.len().min(new_lines.len());
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (old_lines.len() - prefix).min(new_lines.len() - prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let ctx = 3usize;
    let old_change_start = prefix;
    let old_change_end = old_lines.len() - suffix;
    let new_change_start = prefix;
    let new_change_end = new_lines.len() - suffix;

    let hunk_old_start = old_change_start.saturating_sub(ctx);
    let hunk_old_end = (old_change_end + ctx).min(old_lines.len());
    let hunk_new_start = new_change_start.saturating_sub(ctx);
    let hunk_new_end = (new_change_end + ctx).min(new_lines.len());

    let old_count = hunk_old_end - hunk_old_start;
    let new_count = hunk_new_end - hunk_new_start;
    let old_disp_start = if old_count == 0 {
        hunk_old_start
    } else {
        hunk_old_start + 1
    };
    let new_disp_start = if new_count == 0 {
        hunk_new_start
    } else {
        hunk_new_start + 1
    };

    let mut out = String::new();
    out.push_str(&format!("--- a/{path}\n"));
    out.push_str(&format!("+++ b/{path}\n"));
    out.push_str(&format!(
        "@@ -{old_disp_start},{old_count} +{new_disp_start},{new_count} @@\n"
    ));
    for line in &old_lines[hunk_old_start..old_change_start] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[old_change_start..old_change_end] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in &new_lines[new_change_start..new_change_end] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[old_change_end..hunk_old_end] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Validates and normalizes a workspace-relative portable path.
///
/// Rejects `..`, absolute paths, backslashes, Windows drive prefixes, NUL or
/// control characters, empty segments, and Windows reserved device names.
pub fn normalize_workspace_path(raw: &str) -> Result<String, IdeError> {
    if raw.is_empty() {
        return Err(IdeError::new(
            "INVALID_PATH",
            "workspace path cannot be empty",
        ));
    }
    if raw.len() > crate::limits::module_specifier_bytes() {
        return Err(IdeError::new(
            "INVALID_PATH",
            "workspace path exceeds maximum length",
        ));
    }
    if raw.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7F) {
        return Err(IdeError::new(
            "INVALID_PATH",
            "workspace path contains NUL or control characters",
        ));
    }
    if raw.contains('\\') {
        return Err(IdeError::new(
            "INVALID_PATH",
            "workspace path must use forward slashes `/`",
        ));
    }
    if raw.starts_with('/') {
        return Err(IdeError::new(
            "INVALID_PATH",
            "workspace path must be relative, not absolute",
        ));
    }
    // Reject Windows drive letter prefixes like `C:` or `c:/foo`.
    if raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':' {
        return Err(IdeError::new(
            "INVALID_PATH",
            "workspace path cannot contain a drive prefix",
        ));
    }
    let stripped = raw.strip_prefix("./").unwrap_or(raw);
    let mut parts = Vec::new();
    for segment in stripped.split('/') {
        match segment {
            "" => {
                return Err(IdeError::new(
                    "INVALID_PATH",
                    "workspace path contains an empty segment or trailing slash",
                ));
            }
            "." => continue,
            ".." => {
                return Err(IdeError::new(
                    "INVALID_PATH",
                    "workspace path cannot contain `..` traversal",
                ));
            }
            seg => {
                if seg.ends_with('.') || seg.ends_with(' ') {
                    return Err(IdeError::new(
                        "INVALID_PATH",
                        format!("invalid path segment `{seg}`"),
                    ));
                }
                let stem = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
                if matches!(
                    stem.as_str(),
                    "CON"
                        | "PRN"
                        | "AUX"
                        | "NUL"
                        | "COM1"
                        | "COM2"
                        | "COM3"
                        | "COM4"
                        | "COM5"
                        | "COM6"
                        | "COM7"
                        | "COM8"
                        | "COM9"
                        | "LPT1"
                        | "LPT2"
                        | "LPT3"
                        | "LPT4"
                        | "LPT5"
                        | "LPT6"
                        | "LPT7"
                        | "LPT8"
                        | "LPT9"
                ) {
                    return Err(IdeError::new(
                        "INVALID_PATH",
                        format!("reserved path segment `{seg}` is not allowed"),
                    ));
                }
                parts.push(seg);
            }
        }
    }
    if parts.is_empty() {
        return Err(IdeError::new(
            "INVALID_PATH",
            "workspace path resolves to empty root",
        ));
    }
    if parts.len() > crate::limits::module_path_segments() {
        return Err(IdeError::new(
            "INVALID_PATH",
            "workspace path exceeds segment depth limit",
        ));
    }
    Ok(parts.join("/"))
}

/// Checks whether a string is a valid Wodget identifier.
pub fn is_valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Returns `true` if `name` is a Wodget language keyword.
pub fn is_keyword(name: &str) -> bool {
    matches!(
        name,
        "app"
            | "module"
            | "import"
            | "export"
            | "from"
            | "as"
            | "layout"
            | "style"
            | "data"
            | "capability"
            | "writes"
            | "operation"
            | "query"
            | "mutation"
            | "stream"
            | "view"
            | "in"
            | "host"
            | "actor"
            | "headless"
            | "reads"
            | "uses"
            | "state"
            | "derive"
            | "action"
            | "resource"
            | "component"
            | "prop"
            | "event"
            | "slot"
            | "record"
            | "union"
            | "scalar"
            | "function"
            | "behavior"
            | "asset"
            | "font"
            | "set"
            | "update"
            | "invoke"
            | "await"
            | "emit"
            | "refresh"
            | "cancel"
            | "invalidate"
            | "if"
            | "else"
            | "match"
            | "for"
            | "true"
            | "false"
            | "null"
            | "text"
            | "number"
            | "bool"
            | "list"
            | "option"
            | "patch"
            | "outcome"
            | "form"
            | "browser"
            | "contract"
            | "interaction"
            | "ref"
    )
}
