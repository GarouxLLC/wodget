//! Workspace confinement, `file://` URI <-> portable relative path mapping,
//! disk discovery, and unsaved LSP document overlay management.

use crate::{
    ide::{
        IdeEngine, IdeError, MAX_OVERLAY_BYTES, MAX_WORKSPACE_FILES, WorkspaceSnapshot,
        normalize_workspace_path,
    },
    language::source::{SourceFile, Utf16Position, is_source_path},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::{Path, PathBuf},
};

/// Directories skipped during workspace discovery.
const SKIPPED_DIRS: &[&str] = &[".git", "target", "node_modules", "test-output", ".tmp"];

/// Workspace confinement or overlay error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceError {
    pub code: &'static str,
    pub message: String,
}

impl WorkspaceError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for WorkspaceError {}

/// LSP `Position` (0-based line and UTF-16 code-unit character).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct LspPosition {
    pub line: u32,
    pub character: u32,
}

/// LSP `Range` (0-based UTF-16 half-open range).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct LspRange {
    pub start: LspPosition,
    pub end: LspPosition,
}

/// LSP `TextDocumentContentChangeEvent` (supports full and incremental ranged edits).
#[derive(Clone, Debug, Deserialize)]
pub struct TextDocumentContentChangeEvent {
    #[serde(default)]
    pub range: Option<LspRange>,
    pub text: String,
}

/// Confined LSP workspace wrapping [`IdeEngine`] and tracking open editor overlays.
pub struct LspWorkspace {
    root: PathBuf,
    root_posix: String,
    engine: IdeEngine,
    open_documents: BTreeSet<String>,
    desynced_documents: BTreeSet<String>,
    unavailable_sources: BTreeSet<String>,
    disk_limit_errors: BTreeMap<String, WorkspaceError>,
    published_diagnostic_files: BTreeSet<String>,
}

impl LspWorkspace {
    /// Creates and loads a confined workspace rooted at `dir`.
    pub fn from_dir(dir: &Path) -> Result<Self, WorkspaceError> {
        let canonical = fs::canonicalize(dir).map_err(|err| {
            WorkspaceError::new(
                "WORKSPACE_ROOT_INVALID",
                format!(
                    "cannot canonicalize workspace root `{}`: {err}",
                    dir.display()
                ),
            )
        })?;
        let meta = fs::metadata(&canonical).map_err(|err| {
            WorkspaceError::new(
                "WORKSPACE_ROOT_INVALID",
                format!(
                    "cannot stat workspace root `{}`: {err}",
                    canonical.display()
                ),
            )
        })?;
        if !meta.is_dir() {
            return Err(WorkspaceError::new(
                "WORKSPACE_ROOT_INVALID",
                format!(
                    "workspace root `{}` is not a directory",
                    canonical.display()
                ),
            ));
        }

        let root_posix = path_to_normalized_posix(&canonical)?;
        let (snapshot, disk_limit_errors, unavailable_sources) =
            load_workspace_snapshot(&canonical)?;
        Ok(Self {
            root: canonical,
            root_posix,
            engine: IdeEngine::new(snapshot),
            open_documents: BTreeSet::new(),
            desynced_documents: BTreeSet::new(),
            unavailable_sources,
            disk_limit_errors,
            published_diagnostic_files: BTreeSet::new(),
        })
    }

    /// Creates a confined workspace from a `file://` URI (used for `initialize.rootUri`).
    pub fn from_file_uri(uri: &str) -> Result<Self, WorkspaceError> {
        let path = file_uri_to_path_buf(uri)?;
        Self::from_dir(&path)
    }

    /// Canonical filesystem path of the workspace root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Shared immutable access to the incremental [`IdeEngine`].
    pub fn engine(&self) -> &IdeEngine {
        &self.engine
    }

    /// Mutable access to the incremental [`IdeEngine`].
    pub fn engine_mut(&mut self) -> &mut IdeEngine {
        &mut self.engine
    }

    /// Set of relative file paths for which diagnostics were most recently published.
    pub fn published_diagnostic_files(&self) -> &BTreeSet<String> {
        &self.published_diagnostic_files
    }

    /// Updates the set of relative file paths with active published diagnostics.
    pub fn set_published_diagnostic_files(&mut self, files: BTreeSet<String>) {
        self.published_diagnostic_files = files;
    }

    /// Returns `true` if `rel_path` is currently desynchronized after a rejected
    /// `didOpen`, `didChange`, or `didSave` and requires a full-text sync, save, reopen, or close.
    pub fn is_desynced(&self, rel_path: &str) -> bool {
        if self.desynced_documents.contains(rel_path) {
            return true;
        }
        normalize_workspace_path(rel_path)
            .ok()
            .is_some_and(|norm| self.desynced_documents.contains(&norm))
    }

    /// Set of relative file paths currently marked desynchronized.
    pub fn desynced_documents(&self) -> &BTreeSet<String> {
        &self.desynced_documents
    }

    /// Active on-disk file-size limit errors (e.g. oversized `policy.json`,
    /// `flow.contract.json`, or `.wodget`/`.ifc` files) surfaced as LSP diagnostics.
    pub fn disk_limit_errors(&self) -> &BTreeMap<String, WorkspaceError> {
        &self.disk_limit_errors
    }

    /// Returns the active on-disk file-size limit error for `rel_path`, if any.
    pub fn disk_limit_error(&self, rel_path: &str) -> Option<&WorkspaceError> {
        if let Some(err) = self.disk_limit_errors.get(rel_path) {
            return Some(err);
        }
        let norm = normalize_workspace_path(rel_path).ok()?;
        self.disk_limit_errors.get(&norm)
    }

    /// Returns `true` if `rel_path` is a `.wodget`/`.ifc` source file currently marked
    /// unavailable (for example after an oversized startup, `didSave`, or `didClose` read)
    /// until valid content is loaded.
    pub fn is_unavailable_source(&self, rel_path: &str) -> bool {
        if self.unavailable_sources.contains(rel_path) {
            return true;
        }
        normalize_workspace_path(rel_path)
            .ok()
            .is_some_and(|norm| self.unavailable_sources.contains(&norm))
    }

    /// Set of relative `.wodget`/`.ifc` source file paths currently unavailable.
    pub fn unavailable_sources(&self) -> &BTreeSet<String> {
        &self.unavailable_sources
    }

    /// Validates and maps an incoming `file://` URI to a normalized workspace-relative
    /// POSIX path (e.g., `"app.wodget"` or `"ui/badge.wodget"`).
    ///
    /// Fails closed on non-`file://` schemes, remote authorities, path traversal (`..`),
    /// paths outside the workspace root, symlinks, and Windows reparse points.
    pub fn uri_to_relative_path(&self, uri: &str) -> Result<String, WorkspaceError> {
        let decoded_posix = parse_file_uri_to_posix(uri)?;

        // Reject lexical traversal or backslashes before touching the filesystem.
        if decoded_posix.contains('\\') {
            return Err(WorkspaceError::new(
                "URI_ESCAPE",
                format!("URI `{uri}` contains disallowed backslash separator"),
            ));
        }
        for segment in decoded_posix.split('/') {
            if segment == ".." {
                return Err(WorkspaceError::new(
                    "URI_ESCAPE",
                    format!("URI `{uri}` contains disallowed `..` path traversal"),
                ));
            }
        }

        let rel_raw = strip_root_prefix(&decoded_posix, &self.root_posix).ok_or_else(|| {
            WorkspaceError::new(
                "URI_OUTSIDE_WORKSPACE",
                format!("URI `{uri}` escapes configured workspace root"),
            )
        })?;

        let normalized = normalize_workspace_path(rel_raw)
            .map_err(|err| WorkspaceError::new("URI_INVALID_PATH", err.message))?;

        // Fail-closed symlink / reparse point check along every component inside root.
        verify_confined_relative_path(&self.root, &normalized)?;
        Ok(normalized)
    }

    /// Converts a normalized workspace-relative POSIX path back to a `file://` URI.
    pub fn relative_path_to_uri(&self, rel_path: &str) -> Result<String, WorkspaceError> {
        let normalized = normalize_workspace_path(rel_path)
            .map_err(|err| WorkspaceError::new("INVALID_PATH", err.message))?;
        let full_posix = if self.root_posix.ends_with('/') {
            format!("{}{}", self.root_posix, normalized)
        } else {
            format!("{}/{}", self.root_posix, normalized)
        };
        Ok(posix_path_to_file_uri(&full_posix))
    }

    /// Handles `textDocument/didOpen`, transactionally installing the editor buffer as a
    /// single-counted overlay. If rejected (e.g. per-file size limit or overlay budget exceeded),
    /// leaves the snapshot unchanged and marks the document desynchronized.
    pub fn did_open(&mut self, uri: &str, text: String) -> Result<String, WorkspaceError> {
        let rel = self.uri_to_relative_path(uri)?;
        let limit = self.max_file_bytes_for(&rel);
        if let Err(err) = check_file_byte_limit(&rel, text.len(), limit) {
            self.desynced_documents.insert(rel);
            return Err(err);
        }
        let (is_policy, is_flow_contract) = self.classify_json_roles(&rel);
        match self.engine.snapshot_mut().set_document_overlay(
            &rel,
            text,
            is_policy,
            is_flow_contract,
        ) {
            Ok(normalized) => {
                self.open_documents.insert(normalized.clone());
                self.desynced_documents.remove(&normalized);
                self.disk_limit_errors.remove(&normalized);
                self.unavailable_sources.remove(&normalized);
                Ok(normalized)
            }
            Err(err) => {
                self.desynced_documents.insert(rel);
                Err(ide_error_to_workspace_error(err))
            }
        }
    }

    /// Handles `textDocument/didChange`, supporting both full and incremental UTF-16 ranged edits.
    ///
    /// All-or-nothing: if range validation, per-file byte limit, or single-counted overlay
    /// budgeting fails, leaves the snapshot completely unchanged and marks the document
    /// desynchronized. While desynchronized, incremental ranged edits against the stale base are
    /// refused until a full-text `didChange`, `didOpen`, `didSave`, or `didClose` succeeds.
    pub fn did_change(
        &mut self,
        uri: &str,
        changes: &[TextDocumentContentChangeEvent],
    ) -> Result<String, WorkspaceError> {
        let rel = self.uri_to_relative_path(uri)?;
        if self.desynced_documents.contains(&rel) || self.unavailable_sources.contains(&rel) {
            let starts_with_full_sync = changes.first().is_some_and(|c| c.range.is_none());
            if !starts_with_full_sync {
                if self.unavailable_sources.contains(&rel)
                    && !self.desynced_documents.contains(&rel)
                {
                    return Err(WorkspaceError::new(
                        "FILE_TOO_LARGE",
                        format!(
                            "source `{rel}` is unavailable after an oversized disk read; incremental edits are refused until valid content is loaded via a full-text sync, save, or reopen"
                        ),
                    ));
                }
                return Err(WorkspaceError::new(
                    "DOCUMENT_DESYNCED",
                    format!(
                        "document `{rel}` is desynchronized after a previously rejected edit; incremental edits are refused until a full-text sync, save, reopen, or close succeeds"
                    ),
                ));
            }
        }

        let current = self
            .engine
            .snapshot()
            .effective_file(&rel)
            .unwrap_or_default()
            .to_owned();
        let updated = match apply_content_changes(&rel, &current, changes) {
            Ok(text) => text,
            Err(err) => {
                self.desynced_documents.insert(rel);
                return Err(err);
            }
        };

        let limit = self.max_file_bytes_for(&rel);
        if let Err(err) = check_file_byte_limit(&rel, updated.len(), limit) {
            self.desynced_documents.insert(rel);
            return Err(err);
        }

        let (is_policy, is_flow_contract) = self.classify_json_roles(&rel);
        match self.engine.snapshot_mut().set_document_overlay(
            &rel,
            updated,
            is_policy,
            is_flow_contract,
        ) {
            Ok(normalized) => {
                self.open_documents.insert(normalized.clone());
                self.desynced_documents.remove(&normalized);
                self.disk_limit_errors.remove(&normalized);
                self.unavailable_sources.remove(&normalized);
                Ok(normalized)
            }
            Err(err) => {
                self.desynced_documents.insert(rel);
                Err(ide_error_to_workspace_error(err))
            }
        }
    }

    /// Handles `textDocument/didSave`, transactionally updating persisted file state from payload
    /// or confined disk read and keeping any open document overlay synchronized and single-counted.
    pub fn did_save(&mut self, uri: &str, text: Option<String>) -> Result<String, WorkspaceError> {
        let rel = self.uri_to_relative_path(uri)?;
        let limit = self.max_file_bytes_for(&rel);
        let (is_policy, is_flow_contract) = self.classify_json_roles(&rel);
        let keep_overlay =
            self.open_documents.contains(&rel) || self.desynced_documents.contains(&rel);

        let saved_text = match text {
            Some(content) => {
                if let Err(err) = check_file_byte_limit(&rel, content.len(), limit) {
                    if keep_overlay {
                        self.desynced_documents.insert(rel);
                    }
                    return Err(err);
                }
                Some(content)
            }
            None => match read_confined_file_if_exists(&self.root, &rel, limit) {
                Ok(content) => content,
                Err(err) if err.code == "FILE_TOO_LARGE" => {
                    if is_policy || is_flow_contract || is_source_path(&rel) {
                        // Do not retain a discarded overlay or stale persisted copy when the
                        // persisted policy, flow contract, or source file on disk exceeds limits.
                        let _ = self.engine.snapshot_mut().clear_document_overlay(
                            &rel,
                            None,
                            is_policy,
                            is_flow_contract,
                        );
                    }
                    if self.open_documents.contains(&rel) {
                        self.desynced_documents.insert(rel.clone());
                    }
                    if is_source_path(&rel) {
                        self.unavailable_sources.insert(rel.clone());
                    }
                    self.disk_limit_errors.insert(rel, err.clone());
                    return Err(err);
                }
                Err(err) => {
                    if self.open_documents.contains(&rel) {
                        self.desynced_documents.insert(rel);
                    }
                    return Err(err);
                }
            },
        };
        let Some(content) = saved_text else {
            self.disk_limit_errors.remove(&rel);
            self.unavailable_sources.remove(&rel);
            if !self.open_documents.contains(&rel) {
                let _ = self.engine.snapshot_mut().clear_document_overlay(
                    &rel,
                    None,
                    is_policy,
                    is_flow_contract,
                );
                self.desynced_documents.remove(&rel);
            }
            return Ok(rel);
        };

        let mut preview = self.engine.snapshot().clone();
        if let Err(err) = apply_persisted_file_on_snapshot(
            &mut preview,
            &rel,
            content.clone(),
            is_policy,
            is_flow_contract,
        ) {
            if keep_overlay {
                self.desynced_documents.insert(rel);
            }
            return Err(err);
        }
        if keep_overlay
            && let Err(err) = preview
                .set_document_overlay(&rel, content, is_policy, is_flow_contract)
                .map_err(ide_error_to_workspace_error)
        {
            self.desynced_documents.insert(rel);
            return Err(err);
        }
        *self.engine.snapshot_mut() = preview;
        if keep_overlay {
            self.open_documents.insert(rel.clone());
        }
        self.desynced_documents.remove(&rel);
        self.disk_limit_errors.remove(&rel);
        self.unavailable_sources.remove(&rel);
        Ok(rel)
    }

    /// Handles `textDocument/didClose`, transactionally clearing the unsaved overlay and
    /// reconciling persisted workspace state (including policy and flow-contract JSON) against
    /// confined disk contents so unsaved, externally deleted, or oversized files never leave
    /// stale overlays or stale persisted copies lingering in the snapshot.
    pub fn did_close(&mut self, uri: &str) -> Result<String, WorkspaceError> {
        let rel = self.uri_to_relative_path(uri)?;
        let limit = self.max_file_bytes_for(&rel);
        let (is_policy, is_flow_contract) = self.classify_json_roles(&rel);
        match read_confined_file_if_exists(&self.root, &rel, limit) {
            Ok(disk_content) => {
                self.engine
                    .snapshot_mut()
                    .clear_document_overlay(&rel, disk_content, is_policy, is_flow_contract)
                    .map_err(ide_error_to_workspace_error)?;
                self.open_documents.remove(&rel);
                self.desynced_documents.remove(&rel);
                self.disk_limit_errors.remove(&rel);
                self.unavailable_sources.remove(&rel);
                Ok(rel)
            }
            Err(err) if err.code == "FILE_TOO_LARGE" => {
                // Invalidate BOTH the editor overlay AND any stale persisted copy so an
                // oversized on-disk source or configuration file cannot leave stale edits
                // or declarations available after close.
                let _ = self.engine.snapshot_mut().clear_document_overlay(
                    &rel,
                    None,
                    is_policy,
                    is_flow_contract,
                );
                self.open_documents.remove(&rel);
                self.desynced_documents.remove(&rel);
                if is_source_path(&rel) {
                    self.unavailable_sources.insert(rel.clone());
                }
                self.disk_limit_errors.insert(rel, err.clone());
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    fn max_file_bytes_for(&self, rel_path: &str) -> usize {
        let (is_policy, is_flow_contract) = self.classify_json_roles(rel_path);
        if is_policy || is_flow_contract {
            MAX_OVERLAY_BYTES
        } else {
            self.engine
                .snapshot()
                .limits()
                .run(|| max_file_bytes_for_path(rel_path))
        }
    }

    fn classify_json_roles(&self, rel: &str) -> (bool, bool) {
        let snapshot = self.engine.snapshot();
        let active_policy = snapshot.effective_policy_path();
        let is_policy = snapshot.policy_path() == Some(rel)
            || active_policy == Some(rel)
            || (snapshot.policy_path().is_none()
                && active_policy.is_none()
                && is_policy_filename(rel));
        let active_contract = snapshot.effective_flow_contract_path();
        let is_flow_contract = snapshot.flow_contract_path() == Some(rel)
            || active_contract == Some(rel)
            || (snapshot.flow_contract_path().is_none()
                && active_contract.is_none()
                && is_flow_contract_filename(rel));
        (is_policy, is_flow_contract)
    }
}

/// Returns the per-file maximum UTF-8 byte size for a workspace-relative path.
///
/// - `.wodget` and `.ifc` source files use `crate::limits::source_file_bytes()`
///   (default 512 KiB).
/// - Policy and flow-contract JSON files (including recognized alternate filenames)
///   use `MAX_OVERLAY_BYTES` (4 MiB).
pub fn max_file_bytes_for_path(rel_path: &str) -> usize {
    if is_source_path(rel_path) {
        crate::limits::source_file_bytes()
    } else if rel_path.ends_with(".json") {
        MAX_OVERLAY_BYTES
    } else {
        crate::limits::source_file_bytes()
    }
}

fn check_file_byte_limit(
    rel: &str,
    actual_bytes: usize,
    limit_bytes: usize,
) -> Result<(), WorkspaceError> {
    if actual_bytes > limit_bytes {
        let kind = if is_source_path(rel) {
            "source"
        } else if rel.ends_with(".json") {
            "JSON"
        } else {
            "file"
        };
        return Err(WorkspaceError::new(
            "FILE_TOO_LARGE",
            format!(
                "{kind} file `{rel}` ({actual_bytes} bytes) exceeds maximum byte limit ({limit_bytes} bytes)"
            ),
        ));
    }
    Ok(())
}

fn ide_error_to_workspace_error(err: IdeError) -> WorkspaceError {
    let code: &'static str = match err.code.as_str() {
        "OVERLAY_BUDGET_EXCEEDED" => "OVERLAY_BUDGET_EXCEEDED",
        "WORKSPACE_FILE_LIMIT" => "WORKSPACE_FILE_LIMIT",
        "INVALID_PATH" => "URI_INVALID_PATH",
        _ => "OVERLAY_FAILED",
    };
    WorkspaceError::new(code, err.message)
}

fn apply_persisted_file_on_snapshot(
    snapshot: &mut WorkspaceSnapshot,
    rel: &str,
    content: String,
    is_policy: bool,
    is_flow_contract: bool,
) -> Result<(), WorkspaceError> {
    if is_policy {
        snapshot
            .set_policy(Some(rel), content.clone())
            .map_err(ide_error_to_workspace_error)?;
    }
    if is_flow_contract {
        snapshot
            .set_flow_contract(Some(rel), content.clone())
            .map_err(ide_error_to_workspace_error)?;
    }
    if !is_policy && !is_flow_contract {
        snapshot
            .set_file(rel, content)
            .map_err(ide_error_to_workspace_error)?;
    }
    Ok(())
}

/// Converts a 0-based UTF-16 LSP position into a UTF-8 byte offset within `sf`,
/// cleanly handling EOF lines and clamping mid-surrogate positions safely.
pub fn utf16_position_to_byte_offset(sf: &SourceFile, pos: LspPosition) -> usize {
    if (pos.line as usize) >= sf.line_count() {
        return sf.len_bytes();
    }
    let u16_pos = Utf16Position {
        line: pos.line,
        character: pos.character,
    };
    sf.offset_from_utf16_position(u16_pos)
        .unwrap_or_else(|| sf.offset_from_utf16_clamped(u16_pos))
}

/// Converts a 0-based UTF-16 LSP position into a 1-based Unicode scalar `(line, column)`
/// suitable for `wodget::ide` query APIs.
pub fn lsp_position_to_scalar(sf: &SourceFile, pos: LspPosition) -> (usize, usize) {
    let offset = utf16_position_to_byte_offset(sf, pos);
    sf.position(offset)
        .unwrap_or((pos.line as usize + 1, pos.character as usize + 1))
}

/// Applies an ordered list of LSP `TextDocumentContentChangeEvent` updates to `initial`.
pub fn apply_content_changes(
    rel_path: &str,
    initial: &str,
    changes: &[TextDocumentContentChangeEvent],
) -> Result<String, WorkspaceError> {
    let mut text = initial.to_owned();
    for change in changes {
        match change.range {
            None => {
                text = change.text.clone();
            }
            Some(range) => {
                let sf = SourceFile::new(rel_path.to_owned(), &text);
                let start = sf.offset_from_utf16_position(Utf16Position {
                    line: range.start.line,
                    character: range.start.character,
                });
                let end = sf.offset_from_utf16_position(Utf16Position {
                    line: range.end.line,
                    character: range.end.character,
                });
                let (Some(start), Some(end)) = (start, end) else {
                    return Err(WorkspaceError::new(
                        "INVALID_CHANGE_RANGE",
                        format!(
                            "invalid UTF-16 incremental edit range ({}:{}..{}:{}) in `{rel_path}`",
                            range.start.line,
                            range.start.character,
                            range.end.line,
                            range.end.character
                        ),
                    ));
                };
                if start > end
                    || end > text.len()
                    || !text.is_char_boundary(start)
                    || !text.is_char_boundary(end)
                {
                    return Err(WorkspaceError::new(
                        "INVALID_CHANGE_RANGE",
                        format!(
                            "invalid incremental edit range ({}:{}..{}:{}) in `{rel_path}`",
                            range.start.line,
                            range.start.character,
                            range.end.line,
                            range.end.character
                        ),
                    ));
                }
                text.replace_range(start..end, &change.text);
            }
        }
    }
    Ok(text)
}

/// Loads `.wodget`/`.ifc` sources plus discovered policy and flow-contract JSON files
/// from `root`, rejecting symlinks/reparse points, enforcing [`MAX_WORKSPACE_FILES`]
/// consistently with [`WorkspaceSnapshot`], applying path-specific byte limits
/// (`source_file_bytes()` for sources, `MAX_OVERLAY_BYTES` for JSON), and explicitly
/// recording any oversized source or configuration files so they are never silently ignored.
#[allow(clippy::type_complexity)]
fn load_workspace_snapshot(
    root: &Path,
) -> Result<
    (
        WorkspaceSnapshot,
        BTreeMap<String, WorkspaceError>,
        BTreeSet<String>,
    ),
    WorkspaceError,
> {
    let mut discovered_sources: BTreeMap<String, String> = BTreeMap::new();
    let mut discovered_json: BTreeMap<String, String> = BTreeMap::new();
    let mut oversized_sources: BTreeMap<String, WorkspaceError> = BTreeMap::new();
    let mut oversized_json: BTreeMap<String, WorkspaceError> = BTreeMap::new();

    scan_directory(
        root,
        root,
        "",
        &mut discovered_sources,
        &mut discovered_json,
        &mut oversized_sources,
        &mut oversized_json,
    )?;

    // Select primary policy JSON (`policy.json` preferred, then `*.policy.json` / `*-policy.json`,
    // then schema match). If the selected primary policy file exceeds the JSON byte limit,
    // record it explicitly instead of silently falling back or treating it as absent.
    let policy_candidate = if oversized_json.contains_key("policy.json")
        || discovered_json.contains_key("policy.json")
    {
        Some("policy.json".to_owned())
    } else {
        discovered_json
            .keys()
            .chain(oversized_json.keys())
            .filter(|p| is_policy_filename(p))
            .min()
            .cloned()
            .or_else(|| {
                discovered_json
                    .iter()
                    .find(|(_, content)| looks_like_policy_json(content))
                    .map(|(p, _)| p.clone())
            })
            .or_else(|| {
                oversized_json
                    .keys()
                    .find(|p| p.ends_with("policy.json"))
                    .cloned()
            })
    };

    // Select primary flow-contract JSON (`flow.contract.json` preferred, then `flow-contract.json`
    // / `*.contract.json` / `*-contract.json`, then schema match). Surface oversized contracts
    // explicitly rather than treating them as absent.
    let contract_candidate = if oversized_json.contains_key("flow.contract.json")
        || discovered_json.contains_key("flow.contract.json")
    {
        Some("flow.contract.json".to_owned())
    } else {
        discovered_json
            .keys()
            .chain(oversized_json.keys())
            .filter(|p| {
                policy_candidate.as_deref() != Some(p.as_str()) && is_flow_contract_filename(p)
            })
            .min()
            .cloned()
            .or_else(|| {
                discovered_json
                    .iter()
                    .find(|(p, content)| {
                        policy_candidate.as_deref() != Some(p.as_str())
                            && looks_like_flow_contract_json(content)
                    })
                    .map(|(p, _)| p.clone())
            })
            .or_else(|| {
                oversized_json
                    .keys()
                    .find(|p| {
                        policy_candidate.as_deref() != Some(p.as_str())
                            && p.ends_with("contract.json")
                    })
                    .cloned()
            })
    };

    // Count distinct eligible files consistently with `WorkspaceSnapshot`'s
    // `MAX_WORKSPACE_FILES` budget: `.wodget`/`.ifc` sources plus the selected
    // policy and flow-contract configuration files (never ignored dirs/files/symlinks).
    let mut eligible_paths: BTreeSet<&str> = BTreeSet::new();
    for path in discovered_sources.keys().chain(oversized_sources.keys()) {
        eligible_paths.insert(path.as_str());
    }
    if let Some(path) = &policy_candidate {
        eligible_paths.insert(path.as_str());
    }
    if let Some(path) = &contract_candidate {
        eligible_paths.insert(path.as_str());
    }
    if eligible_paths.len() > MAX_WORKSPACE_FILES {
        return Err(WorkspaceError::new(
            "WORKSPACE_FILE_LIMIT",
            format!(
                "workspace has {} eligible files, exceeding maximum of {MAX_WORKSPACE_FILES} files",
                eligible_paths.len()
            ),
        ));
    }

    let mut snapshot = WorkspaceSnapshot::new();
    snapshot.set_limits(crate::limits::CompilerLimits::current());
    let unavailable_sources: BTreeSet<String> = oversized_sources.keys().cloned().collect();
    let mut disk_limit_errors = oversized_sources;

    for (rel, content) in discovered_sources {
        snapshot
            .set_file(&rel, content)
            .map_err(ide_error_to_workspace_error)?;
    }

    if let Some(policy_path) = &policy_candidate {
        if let Some(err) = oversized_json.get(policy_path) {
            disk_limit_errors.insert(policy_path.clone(), err.clone());
        } else if let Some(content) = discovered_json.get(policy_path) {
            snapshot
                .set_policy(Some(policy_path), content.clone())
                .map_err(ide_error_to_workspace_error)?;
        }
    }

    if let Some(contract_path) = &contract_candidate {
        if let Some(err) = oversized_json.get(contract_path) {
            disk_limit_errors.insert(contract_path.clone(), err.clone());
        } else if let Some(content) = discovered_json.get(contract_path) {
            snapshot
                .set_flow_contract(Some(contract_path), content.clone())
                .map_err(ide_error_to_workspace_error)?;
        }
    }

    // Surface any other oversized recognized policy/contract JSON files explicitly too.
    for (rel, err) in oversized_json {
        if is_policy_filename(&rel) || is_flow_contract_filename(&rel) {
            disk_limit_errors.entry(rel).or_insert(err);
        }
    }

    Ok((snapshot, disk_limit_errors, unavailable_sources))
}

fn scan_directory(
    root: &Path,
    dir: &Path,
    rel_prefix: &str,
    sources: &mut BTreeMap<String, String>,
    jsons: &mut BTreeMap<String, String>,
    oversized_sources: &mut BTreeMap<String, WorkspaceError>,
    oversized_json: &mut BTreeMap<String, WorkspaceError>,
) -> Result<(), WorkspaceError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };

    let mut children: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        children.push((name_str.to_owned(), entry.path()));
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in children {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        // Never follow symlinks or Windows reparse points.
        if is_symlink_or_reparse(&meta) {
            continue;
        }
        let rel = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };
        if meta.is_dir() {
            if SKIPPED_DIRS.contains(&name.as_str()) || name.starts_with('.') {
                continue;
            }
            scan_directory(
                root,
                &path,
                &rel,
                sources,
                jsons,
                oversized_sources,
                oversized_json,
            )?;
        } else if meta.is_file() {
            let want_source = is_source_path(&rel);
            let want_json = is_candidate_json_filename(&rel);
            if !want_source && !want_json {
                continue;
            }
            if normalize_workspace_path(&rel).is_err() {
                continue;
            }
            if verify_confined_relative_path(root, &rel).is_err() {
                continue;
            }
            if want_source
                && !sources.contains_key(&rel)
                && !oversized_sources.contains_key(&rel)
                && sources.len().saturating_add(oversized_sources.len()) >= MAX_WORKSPACE_FILES
            {
                return Err(WorkspaceError::new(
                    "WORKSPACE_FILE_LIMIT",
                    format!(
                        "workspace exceeds maximum of {MAX_WORKSPACE_FILES} eligible files (additional source `{rel}`)"
                    ),
                ));
            }
            let limit = max_file_bytes_for_path(&rel);
            let file_len = meta.len();
            if file_len > limit as u64 {
                let err = WorkspaceError::new(
                    "FILE_TOO_LARGE",
                    format!(
                        "{} file `{rel}` ({file_len} bytes) exceeds maximum byte limit ({limit} bytes)",
                        if want_source { "source" } else { "JSON" }
                    ),
                );
                if want_source {
                    oversized_sources.insert(rel, err);
                } else {
                    oversized_json.insert(rel, err);
                }
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            if let Err(err) = check_file_byte_limit(&rel, content.len(), limit) {
                if want_source {
                    oversized_sources.insert(rel, err);
                } else {
                    oversized_json.insert(rel, err);
                }
                continue;
            }
            if want_source {
                sources.insert(rel, content);
            } else {
                jsons.insert(rel, content);
            }
        }
    }
    Ok(())
}

fn read_confined_file_if_exists(
    root: &Path,
    rel: &str,
    max_bytes: usize,
) -> Result<Option<String>, WorkspaceError> {
    verify_confined_relative_path(root, rel)?;
    let full = join_relative(root, rel);
    if !full.exists() {
        return Ok(None);
    }
    let meta = fs::symlink_metadata(&full)
        .map_err(|err| WorkspaceError::new("IO_ERROR", err.to_string()))?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(WorkspaceError::new(
            "URI_ESCAPE",
            format!("path `{rel}` is a symlink or non-regular file"),
        ));
    }
    let file_len = meta.len();
    if file_len > max_bytes as u64 {
        let kind = if is_source_path(rel) {
            "source"
        } else if rel.ends_with(".json") {
            "JSON"
        } else {
            "file"
        };
        return Err(WorkspaceError::new(
            "FILE_TOO_LARGE",
            format!(
                "{kind} file `{rel}` ({file_len} bytes) exceeds maximum byte limit ({max_bytes} bytes)"
            ),
        ));
    }
    let text = fs::read_to_string(&full)
        .map_err(|err| WorkspaceError::new("IO_ERROR", err.to_string()))?;
    check_file_byte_limit(rel, text.len(), max_bytes)?;
    Ok(Some(text))
}

fn verify_confined_relative_path(root: &Path, rel: &str) -> Result<(), WorkspaceError> {
    let mut cur = root.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    let mut deepest_existing = root.to_path_buf();

    for (idx, part) in parts.iter().enumerate() {
        cur.push(part);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err(WorkspaceError::new(
                        "URI_SYMLINK_ESCAPE",
                        format!("path `{rel}` traverses a symlink or reparse point"),
                    ));
                }
                let is_last = idx + 1 == parts.len();
                if !is_last && !meta.is_dir() {
                    return Err(WorkspaceError::new(
                        "URI_INVALID_PATH",
                        format!("non-directory component `{part}` in `{rel}`"),
                    ));
                }
                if is_last && !meta.is_file() {
                    return Err(WorkspaceError::new(
                        "URI_INVALID_PATH",
                        format!("path `{rel}` is not a regular file"),
                    ));
                }
                deepest_existing = cur.clone();
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Allow unsaved new buffers inside an existing confined workspace directory,
                // as long as the deepest existing ancestor stays confined within `root`.
                break;
            }
            Err(err) => {
                return Err(WorkspaceError::new(
                    "URI_INVALID_PATH",
                    format!("cannot inspect path `{rel}`: {err}"),
                ));
            }
        }
    }

    let canonical_existing = fs::canonicalize(&deepest_existing).map_err(|err| {
        WorkspaceError::new(
            "URI_ESCAPE",
            format!("cannot canonicalize `{rel}` inside workspace: {err}"),
        )
    })?;
    if !canonical_existing.starts_with(root) {
        return Err(WorkspaceError::new(
            "URI_OUTSIDE_WORKSPACE",
            format!("canonical path for `{rel}` escapes workspace root"),
        ));
    }
    Ok(())
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn join_relative(root: &Path, rel: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for seg in rel.split('/') {
        path.push(seg);
    }
    path
}

fn is_policy_filename(rel: &str) -> bool {
    let base = rel.rsplit('/').next().unwrap_or(rel);
    base == "policy.json" || base.ends_with(".policy.json") || base.ends_with("-policy.json")
}

fn is_flow_contract_filename(rel: &str) -> bool {
    let base = rel.rsplit('/').next().unwrap_or(rel);
    base == "flow.contract.json"
        || base == "flow-contract.json"
        || base.ends_with(".contract.json")
        || base.ends_with("-contract.json")
}

fn is_candidate_json_filename(rel: &str) -> bool {
    rel.ends_with(".json")
        && (is_policy_filename(rel)
            || is_flow_contract_filename(rel)
            || rel.ends_with("policy.json")
            || rel.ends_with("contract.json"))
}

fn looks_like_policy_json(content: &str) -> bool {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(content) else {
        return false;
    };
    val.get("schema_version").is_some()
        && val.get("actors").is_some()
        && (val.get("capabilities").is_some() || val.get("operations").is_some())
}

fn looks_like_flow_contract_json(content: &str) -> bool {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(content) else {
        return false;
    };
    val.get("nodes").is_some() && (val.get("edges").is_some() || val.get("restrictions").is_some())
}

/// Converts a canonical `Path` to a normalized POSIX path string (stripping Windows `\\?\`,
/// normalizing drive letter to uppercase, using `/` separators, trimming trailing `/`).
fn path_to_normalized_posix(path: &Path) -> Result<String, WorkspaceError> {
    let raw = path.to_str().ok_or_else(|| {
        WorkspaceError::new("WORKSPACE_ROOT_INVALID", "workspace path must be UTF-8")
    })?;
    let without_verbatim = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!("//{rest}"))
        .or_else(|| raw.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or_else(|| raw.to_owned());
    let mut posix = without_verbatim.replace('\\', "/");
    if is_windows_drive_path(&posix) {
        let drive = posix.as_bytes()[0].to_ascii_uppercase() as char;
        posix = format!("{drive}{}", &posix[1..]);
    }
    while posix.len() > 1
        && posix.ends_with('/')
        && !(posix.len() == 3 && is_windows_drive_path(&posix))
    {
        posix.pop();
    }
    Ok(posix)
}

/// Parses a `file://` URI into a normalized POSIX absolute path string.
///
/// Handles `file:///C:/...`, `file:///c%3A/...`, `file://localhost/...`, `file:///home/...`,
/// percent-decoding, and rejects non-`file://` schemes, remote hosts, NUL/control bytes,
/// and invalid percent-encoding.
pub fn parse_file_uri_to_posix(uri: &str) -> Result<String, WorkspaceError> {
    if uri.len() < 7 || !uri[..7].eq_ignore_ascii_case("file://") {
        return Err(WorkspaceError::new(
            "URI_UNSUPPORTED_SCHEME",
            format!("URI `{uri}` must use the `file://` scheme"),
        ));
    }
    let rest = &uri[7..];
    // Strip optional query/fragment? Reject them to keep path mapping exact and fail-closed.
    if rest.contains('?') || rest.contains('#') {
        return Err(WorkspaceError::new(
            "URI_INVALID",
            format!("URI `{uri}` must not contain query or fragment components"),
        ));
    }

    let path_part = if let Some(after_slash) = rest.strip_prefix('/') {
        format!("/{after_slash}")
    } else if let Some(slash_idx) = rest.find('/') {
        let authority = &rest[..slash_idx];
        if authority.eq_ignore_ascii_case("localhost") {
            rest[slash_idx..].to_owned()
        } else {
            return Err(WorkspaceError::new(
                "URI_REMOTE_AUTHORITY",
                format!("URI `{uri}` uses disallowed remote authority `{authority}`"),
            ));
        }
    } else {
        return Err(WorkspaceError::new(
            "URI_INVALID",
            format!("URI `{uri}` has no path component"),
        ));
    };

    let decoded = percent_decode_utf8(&path_part)?;
    if decoded.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7F) {
        return Err(WorkspaceError::new(
            "URI_INVALID",
            format!("URI `{uri}` decodes to NUL or control characters"),
        ));
    }

    // Handle Windows drive paths encoded as `/C:/...` or `/c:/...`.
    let mut normalized = if decoded.len() >= 3
        && decoded.as_bytes()[0] == b'/'
        && decoded.as_bytes()[1].is_ascii_alphabetic()
        && decoded.as_bytes()[2] == b':'
        && (decoded.len() == 3 || decoded.as_bytes()[3] == b'/')
    {
        let drive = decoded.as_bytes()[1].to_ascii_uppercase() as char;
        format!("{drive}{}", &decoded[2..])
    } else {
        decoded
    };

    while normalized.len() > 1
        && normalized.ends_with('/')
        && !(normalized.len() == 3 && is_windows_drive_path(&normalized))
    {
        normalized.pop();
    }
    Ok(normalized)
}

/// Converts a `file://` URI into a [`PathBuf`] for workspace root initialization.
pub fn file_uri_to_path_buf(uri: &str) -> Result<PathBuf, WorkspaceError> {
    let posix = parse_file_uri_to_posix(uri)?;
    if posix.contains('\\') || posix.split('/').any(|s| s == "..") {
        return Err(WorkspaceError::new(
            "URI_ESCAPE",
            format!("URI `{uri}` contains disallowed path traversal"),
        ));
    }
    #[cfg(windows)]
    {
        Ok(PathBuf::from(posix.replace('/', "\\")))
    }
    #[cfg(not(windows))]
    {
        Ok(PathBuf::from(posix))
    }
}

/// Converts a normalized POSIX absolute path (`C:/foo/bar` or `/home/foo/bar`) to a `file://` URI.
pub fn posix_path_to_file_uri(posix: &str) -> String {
    let mut out = String::from("file://");
    if is_windows_drive_path(posix) {
        out.push('/');
        // Preserve `C:` drive prefix verbatim, percent-encode subsequent segments.
        out.push_str(&posix[..2]);
        for seg in posix[2..].split('/') {
            if !seg.is_empty() {
                out.push('/');
                percent_encode_segment(seg, &mut out);
            }
        }
    } else {
        for seg in posix.split('/') {
            if !seg.is_empty() {
                out.push('/');
                percent_encode_segment(seg, &mut out);
            }
        }
        if out == "file://" {
            out.push('/');
        }
    }
    out
}

fn strip_root_prefix<'a>(candidate: &'a str, root: &str) -> Option<&'a str> {
    let root_trimmed = root.trim_end_matches('/');
    if root_trimmed.is_empty() {
        // Unix filesystem root `/`
        return candidate.strip_prefix('/');
    }
    if let Some(rest) = candidate.strip_prefix(root_trimmed) {
        return rest.strip_prefix('/');
    }
    // On Windows, tolerate case differences in the workspace root prefix itself
    // (e.g. `c:/users/...` vs `C:/Users/...`) before canonical verification.
    #[cfg(windows)]
    {
        if candidate.len() > root_trimmed.len()
            && candidate.is_char_boundary(root_trimmed.len())
            && candidate[..root_trimmed.len()].eq_ignore_ascii_case(root_trimmed)
        {
            return candidate[root_trimmed.len()..].strip_prefix('/');
        }
    }
    None
}

fn is_windows_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'/')
}

fn percent_decode_utf8(input: &str) -> Result<String, WorkspaceError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(WorkspaceError::new(
                    "URI_INVALID_ENCODING",
                    "truncated percent-escape in URI",
                ));
            }
            let hi = hex_val(bytes[i + 1]).ok_or_else(|| {
                WorkspaceError::new("URI_INVALID_ENCODING", "invalid hex digit in URI escape")
            })?;
            let lo = hex_val(bytes[i + 2]).ok_or_else(|| {
                WorkspaceError::new("URI_INVALID_ENCODING", "invalid hex digit in URI escape")
            })?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out)
        .map_err(|_| WorkspaceError::new("URI_INVALID_ENCODING", "URI is not valid UTF-8"))
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_encode_segment(segment: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in segment.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_and_unix_file_uris_and_percent_encoding() {
        assert_eq!(
            parse_file_uri_to_posix("file:///C:/Users/dev/app.wodget").unwrap(),
            "C:/Users/dev/app.wodget"
        );
        assert_eq!(
            parse_file_uri_to_posix("file:///c%3A/Users/dev/my%20app.wodget").unwrap(),
            "C:/Users/dev/my app.wodget"
        );
        assert_eq!(
            parse_file_uri_to_posix("file://localhost/home/dev/app.wodget").unwrap(),
            "/home/dev/app.wodget"
        );
        assert!(parse_file_uri_to_posix("https://example.com/app.wodget").is_err());
        assert!(parse_file_uri_to_posix("file://evil.example/share/app.wodget").is_err());
        assert!(parse_file_uri_to_posix("file:///home/dev/bad%00.wodget").is_err());
    }

    #[test]
    fn incremental_utf16_changes_handle_surrogates_and_full_replace() {
        let initial = "let msg = \"a😀b\";\n";
        // Line 0: `let msg = "a` is 12 UTF-16 units; `😀` is 2 UTF-16 units (12..14); `b` is at 14..15.
        let updated = apply_content_changes(
            "app.wodget",
            initial,
            &[TextDocumentContentChangeEvent {
                range: Some(LspRange {
                    start: LspPosition {
                        line: 0,
                        character: 14,
                    },
                    end: LspPosition {
                        line: 0,
                        character: 15,
                    },
                }),
                text: "Z".into(),
            }],
        )
        .unwrap();
        assert_eq!(updated, "let msg = \"a😀Z\";\n");

        let replaced = apply_content_changes(
            "app.wodget",
            &updated,
            &[TextDocumentContentChangeEvent {
                range: None,
                text: "app \"New\" {}\n".into(),
            }],
        )
        .unwrap();
        assert_eq!(replaced, "app \"New\" {}\n");
    }

    #[test]
    fn path_specific_limits_and_alternate_config_filenames_are_consistent() {
        let src_limit = crate::limits::source_file_bytes();
        assert_eq!(max_file_bytes_for_path("app.wodget"), src_limit);
        assert_eq!(max_file_bytes_for_path("ui/mod.ifc"), src_limit);
        assert_eq!(max_file_bytes_for_path("policy.json"), MAX_OVERLAY_BYTES);
        assert_eq!(
            max_file_bytes_for_path("app-policy.json"),
            MAX_OVERLAY_BYTES
        );
        assert_eq!(
            max_file_bytes_for_path("cfg/app.policy.json"),
            MAX_OVERLAY_BYTES
        );
        assert_eq!(
            max_file_bytes_for_path("flow.contract.json"),
            MAX_OVERLAY_BYTES
        );
        assert_eq!(
            max_file_bytes_for_path("app.contract.json"),
            MAX_OVERLAY_BYTES
        );
        assert_eq!(
            max_file_bytes_for_path("app-contract.json"),
            MAX_OVERLAY_BYTES
        );

        assert!(is_policy_filename("policy.json"));
        assert!(is_policy_filename("app-policy.json"));
        assert!(is_policy_filename("dir/app.policy.json"));
        assert!(!is_policy_filename("flow.contract.json"));

        assert!(is_flow_contract_filename("flow.contract.json"));
        assert!(is_flow_contract_filename("flow-contract.json"));
        assert!(is_flow_contract_filename("app.contract.json"));
        assert!(is_flow_contract_filename("dir/app-contract.json"));
        assert!(!is_flow_contract_filename("policy.json"));
    }
}
