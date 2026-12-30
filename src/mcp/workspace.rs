//! Workspace confinement, discovery, and atomic safe disk I/O for `wodget mcp`.
//!
//! Security invariants (spec Section 5):
//! - Every path is normalized and verified via component-wise `symlink_metadata`
//!   (rejecting symlinks and Windows reparse points) and `fs::canonicalize`
//!   checked against the canonicalized `--workspace` root.
//! - Path traversal (`..`), absolute escapes, drive prefixes, backslashes in
//!   tool paths, NUL/control bytes, and symlinks fail closed.
//! - `--readonly` strictly forbids all disk writes while allowing read and
//!   dry-run inspection.
//! - Disk writes use atomic temp-file + `sync_all` + unchanged verification +
//!   rename beside the target, rejecting symlinks and read-only files.

use crate::{
    ide::{
        IdeError, MAX_OVERLAY_BYTES, MAX_WORKSPACE_FILES, WorkspaceSnapshot,
        normalize_workspace_path,
    },
    language::source::is_source_path,
    mcp::McpConfig,
};
use std::{
    collections::{BTreeSet, VecDeque},
    fmt, fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

static TMP_WRITE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Returns the path-specific maximum UTF-8 byte length permitted when reading
/// or writing `rel_path` in the confined MCP workspace.
///
/// - `.wodget` and `.ifc` source files use the active compiler source limit
///   (`crate::limits::source_file_bytes()`, 512 KiB by default).
/// - Policy/flow-contract JSON and other confined workspace files use
///   [`MAX_OVERLAY_BYTES`] (4 MiB).
pub fn max_file_bytes_for_path(rel_path: &str) -> usize {
    if is_source_path(rel_path) {
        crate::limits::source_file_bytes()
    } else {
        MAX_OVERLAY_BYTES
    }
}

/// A single file mutation participating in a transactional multi-file write batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingWrite {
    pub rel_path: String,
    pub expected_original: String,
    pub new_content: String,
}

/// Structured error returned by [`ConfinedWorkspace::write_batch_transactional`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BatchWriteError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rolled_back_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rollback_conflicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unrecovered_paths: Vec<String>,
}

impl BatchWriteError {
    fn preflight(
        code: impl Into<String>,
        message: impl Into<String>,
        failed_path: Option<String>,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            failed_path,
            actual_bytes: None,
            limit_bytes: None,
            rolled_back_paths: Vec::new(),
            rollback_conflicts: Vec::new(),
            unrecovered_paths: Vec::new(),
        }
    }

    fn file_too_large(path: String, actual_bytes: usize, limit_bytes: usize) -> Self {
        Self {
            code: "FILE_TOO_LARGE".to_owned(),
            message: format!(
                "proposed content for `{path}` ({actual_bytes} bytes) exceeds {limit_bytes}-byte limit"
            ),
            failed_path: Some(path),
            actual_bytes: Some(actual_bytes),
            limit_bytes: Some(limit_bytes),
            rolled_back_paths: Vec::new(),
            rollback_conflicts: Vec::new(),
            unrecovered_paths: Vec::new(),
        }
    }

    fn from_ide_error(err: IdeError, failed_path: Option<String>) -> Self {
        Self::preflight(err.code, err.message, failed_path)
    }

    /// Converts this batch error into an [`IdeError`] whose message retains the
    /// failure reason, rolled-back paths, and any unrecovered / conflicted paths.
    pub fn into_ide_error(self) -> IdeError {
        IdeError::new(self.code, self.message)
    }
}

impl fmt::Display for BatchWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for BatchWriteError {}

/// Deterministic fault-injection points inside [`ConfinedWorkspace::write_batch_transactional_with_hook`]
/// and post-commit workspace refresh reconciliation.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteFaultPoint {
    BeforeStage { index: usize, rel_path: String },
    AfterStage { index: usize, rel_path: String },
    BeforeReplace { index: usize, rel_path: String },
    AfterReplace { index: usize, rel_path: String },
    BeforeRollback { index: usize, rel_path: String },
    AfterCommitBeforeRefresh { committed_paths: Vec<String> },
}

/// Action returned by a [`WriteFaultHook`] at a [`WriteFaultPoint`].
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteFaultAction {
    Continue,
    Fail { code: String, message: String },
}

/// Callback type for [`WriteFaultHook::Callback`].
#[doc(hidden)]
pub type WriteFaultCallback =
    Arc<dyn Fn(&WriteFaultPoint, &Path) -> WriteFaultAction + Send + Sync>;

/// Deterministic fault-injection hook for Rust unit/integration testing of
/// multi-file transactional writes. Never exposed on CLI or wire.
#[doc(hidden)]
#[derive(Clone)]
pub enum WriteFaultHook {
    /// Fail staging of target at 0-based `index`.
    FailStageAt(usize),
    /// Fail replacement of target at 0-based `index`.
    FailReplaceAt(usize),
    /// Fail rollback of target at 0-based `index`.
    FailRollbackAt(usize),
    /// Fail post-commit workspace refresh after all targets have committed on disk.
    FailPostCommitRefresh,
    /// Custom callback invoked at every fault point with `(point, workspace_root)`.
    Callback(WriteFaultCallback),
}

impl fmt::Debug for WriteFaultHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FailStageAt(idx) => f.debug_tuple("FailStageAt").field(idx).finish(),
            Self::FailReplaceAt(idx) => f.debug_tuple("FailReplaceAt").field(idx).finish(),
            Self::FailRollbackAt(idx) => f.debug_tuple("FailRollbackAt").field(idx).finish(),
            Self::FailPostCommitRefresh => f.write_str("FailPostCommitRefresh"),
            Self::Callback(_) => f.write_str("Callback(..)"),
        }
    }
}

impl WriteFaultHook {
    pub(crate) fn evaluate(&self, point: &WriteFaultPoint, root: &Path) -> WriteFaultAction {
        match self {
            Self::FailStageAt(target) => match point {
                WriteFaultPoint::BeforeStage { index, rel_path } if index == target => {
                    WriteFaultAction::Fail {
                        code: "WORKSPACE_IO".into(),
                        message: format!(
                            "injected staging failure for `{rel_path}` (index {index})"
                        ),
                    }
                }
                _ => WriteFaultAction::Continue,
            },
            Self::FailReplaceAt(target) => match point {
                WriteFaultPoint::BeforeReplace { index, rel_path } if index == target => {
                    WriteFaultAction::Fail {
                        code: "WORKSPACE_IO".into(),
                        message: format!(
                            "injected replacement failure for `{rel_path}` (index {index})"
                        ),
                    }
                }
                _ => WriteFaultAction::Continue,
            },
            Self::FailRollbackAt(target) => match point {
                WriteFaultPoint::BeforeRollback { index, rel_path } if index == target => {
                    WriteFaultAction::Fail {
                        code: "WORKSPACE_IO".into(),
                        message: format!(
                            "injected rollback failure for `{rel_path}` (index {index})"
                        ),
                    }
                }
                _ => WriteFaultAction::Continue,
            },
            Self::FailPostCommitRefresh => match point {
                WriteFaultPoint::AfterCommitBeforeRefresh { committed_paths } => {
                    WriteFaultAction::Fail {
                        code: "WORKSPACE_IO".into(),
                        message: format!(
                            "injected post-commit refresh failure after committing [{}]",
                            committed_paths.join(", ")
                        ),
                    }
                }
                _ => WriteFaultAction::Continue,
            },
            Self::Callback(cb) => cb(point, root),
        }
    }
}

/// Directories skipped during recursive workspace discovery.
const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", ".wodget", ".hg", ".svn"];

/// Workspace-confined filesystem boundary for `wodget mcp`.
#[derive(Clone, Debug)]
pub struct ConfinedWorkspace {
    root: PathBuf,
    readonly: bool,
    policy_path: Option<String>,
    flow_contract_path: Option<String>,
}

impl ConfinedWorkspace {
    /// Opens and canonicalizes the workspace root and validates optional
    /// `--policy` and `--flow-contract` paths strictly inside the root.
    pub fn open(config: &McpConfig) -> Result<Self, IdeError> {
        let meta = fs::metadata(&config.workspace).map_err(|e| {
            IdeError::new(
                "WORKSPACE_IO",
                format!(
                    "cannot access workspace `{}`: {e}",
                    config.workspace.display()
                ),
            )
        })?;
        if !meta.is_dir() {
            return Err(IdeError::new(
                "WORKSPACE_INVALID",
                format!(
                    "workspace `{}` is not a directory",
                    config.workspace.display()
                ),
            ));
        }
        let root = fs::canonicalize(&config.workspace).map_err(|e| {
            IdeError::new(
                "WORKSPACE_IO",
                format!(
                    "cannot canonicalize workspace `{}`: {e}",
                    config.workspace.display()
                ),
            )
        })?;

        let mut ws = Self {
            root,
            readonly: config.readonly,
            policy_path: None,
            flow_contract_path: None,
        };

        if let Some(policy) = &config.policy {
            let rel = ws.resolve_cli_confined_file(policy, "policy")?;
            ws.policy_path = Some(rel);
        }
        if let Some(contract) = &config.flow_contract {
            let rel = ws.resolve_cli_confined_file(contract, "flow-contract")?;
            ws.flow_contract_path = Some(rel);
        }

        Ok(ws)
    }

    /// Returns the canonicalized workspace root path.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns whether `--readonly` mode is active.
    pub fn is_readonly(&self) -> bool {
        self.readonly
    }

    /// Returns the configured `--policy` workspace-relative path, if any.
    pub fn configured_policy_path(&self) -> Option<&str> {
        self.policy_path.as_deref()
    }

    /// Returns the configured `--flow-contract` workspace-relative path, if any.
    pub fn configured_flow_contract_path(&self) -> Option<&str> {
        self.flow_contract_path.as_deref()
    }

    /// Discovers `.wodget`/`.ifc` source files plus configured or default
    /// `policy.json` and `flow.contract.json` strictly within `--workspace`.
    pub fn discover_snapshot(&self) -> Result<WorkspaceSnapshot, IdeError> {
        let mut snapshot = WorkspaceSnapshot::new();
        snapshot.set_limits(crate::limits::CompilerLimits::current());
        let mut queue: VecDeque<(PathBuf, String)> = VecDeque::new();
        queue.push_back((self.root.clone(), String::new()));

        let mut file_count = 0usize;

        while let Some((dir_path, rel_prefix)) = queue.pop_front() {
            let read_dir = fs::read_dir(&dir_path).map_err(|e| {
                IdeError::new(
                    "WORKSPACE_IO",
                    format!("failed to read directory `{}`: {e}", dir_path.display()),
                )
            })?;

            let mut entries: Vec<(String, PathBuf)> = Vec::new();
            for entry_res in read_dir {
                let Ok(entry) = entry_res else {
                    continue;
                };
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                entries.push((name, entry.path()));
            }
            entries.sort_by(|a, b| a.0.cmp(&b.0));

            for (name, full_path) in entries {
                let Ok(meta) = fs::symlink_metadata(&full_path) else {
                    continue;
                };
                if is_symlink_or_reparse(&meta) {
                    continue;
                }
                let rel = if rel_prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{rel_prefix}/{name}")
                };

                if meta.is_dir() {
                    if SKIP_DIRS.contains(&name.as_str()) {
                        continue;
                    }
                    // Verify canonical subdirectory remains strictly inside root.
                    let Ok(canon) = fs::canonicalize(&full_path) else {
                        continue;
                    };
                    if canon.starts_with(&self.root) {
                        queue.push_back((canon, rel));
                    }
                } else if meta.is_file() && is_source_path(&rel) {
                    file_count += 1;
                    if file_count > MAX_WORKSPACE_FILES {
                        return Err(IdeError::new(
                            "WORKSPACE_FILE_LIMIT",
                            format!("workspace exceeds maximum of {MAX_WORKSPACE_FILES} files"),
                        ));
                    }
                    let normalized = normalize_workspace_path(&rel)?;
                    let content =
                        self.read_confined_file(&normalized, max_file_bytes_for_path(&normalized))?;
                    snapshot.set_file(&normalized, content)?;
                }
            }
        }

        // Load configured or default `policy.json`.
        if let Some(policy_rel) = &self.policy_path {
            let content =
                self.read_confined_file(policy_rel, max_file_bytes_for_path(policy_rel))?;
            snapshot.set_policy(Some(policy_rel), content)?;
        } else {
            match self.verify_confined_existing_file("policy.json") {
                Ok(_) => {
                    let content = self.read_confined_file(
                        "policy.json",
                        max_file_bytes_for_path("policy.json"),
                    )?;
                    snapshot.set_policy(Some("policy.json"), content)?;
                }
                Err(e) if e.code == "FILE_NOT_FOUND" => {}
                Err(e) => return Err(e),
            }
        }

        // Load configured or default `flow.contract.json`.
        if let Some(contract_rel) = &self.flow_contract_path {
            let content =
                self.read_confined_file(contract_rel, max_file_bytes_for_path(contract_rel))?;
            snapshot.set_flow_contract(Some(contract_rel), content)?;
        } else {
            match self.verify_confined_existing_file("flow.contract.json") {
                Ok(_) => {
                    let content = self.read_confined_file(
                        "flow.contract.json",
                        max_file_bytes_for_path("flow.contract.json"),
                    )?;
                    snapshot.set_flow_contract(Some("flow.contract.json"), content)?;
                }
                Err(e) if e.code == "FILE_NOT_FOUND" => {}
                Err(e) => return Err(e),
            }
        }

        Ok(snapshot)
    }

    /// Reads a workspace-confined regular UTF-8 file up to `max_bytes`.
    pub fn read_confined_file(&self, rel: &str, max_bytes: usize) -> Result<String, IdeError> {
        let (canonical, meta) = self.verify_confined_existing_file(rel)?;
        if meta.len() > max_bytes as u64 {
            return Err(IdeError::new(
                "FILE_TOO_LARGE",
                format!(
                    "file `{rel}` ({} bytes) exceeds {max_bytes}-byte limit",
                    meta.len()
                ),
            ));
        }
        let file = fs::File::open(&canonical)
            .map_err(|e| IdeError::new("WORKSPACE_IO", format!("failed to open `{rel}`: {e}")))?;
        let mut bytes = Vec::new();
        file.take(max_bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| IdeError::new("WORKSPACE_IO", format!("failed to read `{rel}`: {e}")))?;
        if bytes.len() > max_bytes {
            return Err(IdeError::new(
                "FILE_TOO_LARGE",
                format!(
                    "file `{rel}` ({} bytes or more) exceeds {max_bytes}-byte limit",
                    bytes.len()
                ),
            ));
        }
        String::from_utf8(bytes).map_err(|e| {
            IdeError::new(
                "INVALID_UTF8",
                format!("file `{rel}` is not valid UTF-8: {e}"),
            )
        })
    }

    /// Verifies that `rel` stays strictly inside `--workspace` and does not
    /// traverse or target any symlink or Windows reparse point if it exists.
    pub fn reject_symlink_if_present(&self, rel: &str) -> Result<String, IdeError> {
        let norm = normalize_workspace_path(rel)?;
        let mut cur = self.root.clone();
        let segments: Vec<&str> = norm.split('/').collect();
        for (idx, seg) in segments.iter().enumerate() {
            cur.push(seg);
            match fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if is_symlink_or_reparse(&meta) {
                        return Err(IdeError::new(
                            "SYMLINK_DISALLOWED",
                            format!(
                                "path `{norm}` traverses or targets a symlink or reparse point"
                            ),
                        ));
                    }
                    if idx + 1 < segments.len() && !meta.is_dir() {
                        return Err(IdeError::new(
                            "INVALID_PATH",
                            format!("parent segment of `{norm}` is not a directory"),
                        ));
                    }
                    if idx + 1 == segments.len() && !meta.is_file() {
                        return Err(IdeError::new(
                            "INVALID_PATH",
                            format!("path `{norm}` is not a regular file"),
                        ));
                    }
                    let canon = fs::canonicalize(&cur).map_err(|e| {
                        IdeError::new("WORKSPACE_IO", format!("cannot resolve `{norm}`: {e}"))
                    })?;
                    if !canon.starts_with(&self.root) {
                        return Err(IdeError::new(
                            "PATH_OUTSIDE_WORKSPACE",
                            format!("path `{norm}` escapes workspace root"),
                        ));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    break;
                }
                Err(e) => {
                    return Err(IdeError::new(
                        "WORKSPACE_IO",
                        format!("failed to inspect `{norm}`: {e}"),
                    ));
                }
            }
        }
        Ok(norm)
    }

    /// Verifies that `rel` resolves to an existing regular file strictly inside
    /// `--workspace` with no symlink or Windows reparse-point segments.
    pub fn verify_confined_existing_file(
        &self,
        rel: &str,
    ) -> Result<(PathBuf, fs::Metadata), IdeError> {
        let norm = normalize_workspace_path(rel)?;
        let mut cur = self.root.clone();
        let segments: Vec<&str> = norm.split('/').collect();
        for (idx, seg) in segments.iter().enumerate() {
            cur.push(seg);
            let meta = fs::symlink_metadata(&cur).map_err(|e| {
                let code = if e.kind() == std::io::ErrorKind::NotFound {
                    "FILE_NOT_FOUND"
                } else {
                    "WORKSPACE_IO"
                };
                IdeError::new(code, format!("cannot access `{norm}`: {e}"))
            })?;
            if is_symlink_or_reparse(&meta) {
                return Err(IdeError::new(
                    "SYMLINK_DISALLOWED",
                    format!("path `{norm}` traverses or targets a symlink or reparse point"),
                ));
            }
            if idx + 1 < segments.len() && !meta.is_dir() {
                return Err(IdeError::new(
                    "INVALID_PATH",
                    format!("path `{norm}` has non-directory parent component"),
                ));
            }
            if idx + 1 == segments.len() && !meta.is_file() {
                return Err(IdeError::new(
                    "INVALID_PATH",
                    format!("path `{norm}` must be a regular file"),
                ));
            }
        }
        let canonical = fs::canonicalize(&cur).map_err(|e| {
            IdeError::new("WORKSPACE_IO", format!("cannot canonicalize `{norm}`: {e}"))
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(IdeError::new(
                "PATH_OUTSIDE_WORKSPACE",
                format!("path `{norm}` escapes workspace root"),
            ));
        }
        let meta = fs::symlink_metadata(&canonical)
            .map_err(|e| IdeError::new("WORKSPACE_IO", format!("cannot stat `{norm}`: {e}")))?;
        if is_symlink_or_reparse(&meta) || !meta.is_file() {
            return Err(IdeError::new(
                "SYMLINK_DISALLOWED",
                format!("path `{norm}` must be a regular non-symlink file"),
            ));
        }
        Ok((canonical, meta))
    }

    /// Checks that `rel` is writable under `--workspace` confinement and
    /// `--readonly` policy (without modifying disk).
    pub fn verify_writable_confined(&self, rel: &str) -> Result<(PathBuf, fs::Metadata), IdeError> {
        if self.readonly {
            return Err(IdeError::new(
                "READONLY_WORKSPACE",
                "write operations are disabled in --readonly mode",
            ));
        }
        let (canonical, meta) = self.verify_confined_existing_file(rel)?;
        if meta.permissions().readonly() {
            return Err(IdeError::new(
                "FILE_READONLY",
                format!("cannot overwrite read-only file `{rel}`"),
            ));
        }
        Ok((canonical, meta))
    }

    /// Atomically replaces an existing confined workspace file using a sibling
    /// temporary file, `sync_all`, unchanged-content check, and `fs::rename`.
    pub fn write_confined_file(
        &self,
        rel: &str,
        expected_original: Option<&str>,
        new_content: &str,
    ) -> Result<(), IdeError> {
        let norm_path = normalize_workspace_path(rel)?;
        let max_bytes = max_file_bytes_for_path(&norm_path);
        if new_content.len() > max_bytes {
            return Err(IdeError::new(
                "FILE_TOO_LARGE",
                format!(
                    "proposed content for `{norm_path}` ({} bytes) exceeds {max_bytes}-byte limit",
                    new_content.len()
                ),
            ));
        }
        let (canonical, meta) = self.verify_writable_confined(&norm_path)?;
        let parent = canonical.parent().ok_or_else(|| {
            IdeError::new(
                "WORKSPACE_IO",
                format!("file `{rel}` has no parent directory"),
            )
        })?;
        if !parent.starts_with(&self.root) {
            return Err(IdeError::new(
                "PATH_OUTSIDE_WORKSPACE",
                format!("parent directory of `{rel}` escapes workspace root"),
            ));
        }

        let seq = TMP_WRITE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let mut tmp_path = PathBuf::new();
        let mut opened = None;
        for attempt in 0..100u32 {
            let candidate = parent.join(format!(".wodget-mcp-{pid}-{seq}-{attempt}.tmp"));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    tmp_path = candidate;
                    opened = Some(file);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(IdeError::new(
                        "WORKSPACE_IO",
                        format!("cannot create temporary file for `{rel}`: {e}"),
                    ));
                }
            }
        }
        let mut tmp_file = opened.ok_or_else(|| {
            IdeError::new(
                "WORKSPACE_IO",
                format!("cannot allocate temporary file beside `{rel}`"),
            )
        })?;

        let write_result = (|| -> Result<(), IdeError> {
            tmp_file
                .write_all(new_content.as_bytes())
                .map_err(|e| IdeError::new("WORKSPACE_IO", format!("write `{rel}` failed: {e}")))?;
            tmp_file
                .sync_all()
                .map_err(|e| IdeError::new("WORKSPACE_IO", format!("sync `{rel}` failed: {e}")))?;
            drop(tmp_file);

            fs::set_permissions(&tmp_path, meta.permissions()).map_err(|e| {
                IdeError::new(
                    "WORKSPACE_IO",
                    format!("set permissions for `{rel}` failed: {e}"),
                )
            })?;

            // Re-verify confinement and optional unchanged content right before rename.
            let (rechecked_canonical, rechecked_meta) = self.verify_writable_confined(rel)?;
            if rechecked_canonical != canonical || is_symlink_or_reparse(&rechecked_meta) {
                return Err(IdeError::new(
                    "CONCURRENT_MODIFICATION",
                    format!("target `{rel}` changed location or became a link before rename"),
                ));
            }
            if let Some(expected) = expected_original {
                let current = self.read_confined_file(&norm_path, max_bytes)?;
                if current != expected {
                    return Err(IdeError::new(
                        "CONCURRENT_MODIFICATION",
                        format!(
                            "`{norm_path}` changed on disk while tool ran; refusing to overwrite"
                        ),
                    ));
                }
            }

            fs::rename(&tmp_path, &canonical).map_err(|e| {
                IdeError::new("WORKSPACE_IO", format!("atomic rename `{rel}` failed: {e}"))
            })?;
            Ok(())
        })();

        if write_result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        write_result
    }

    /// Transactionally writes a batch of existing confined workspace files:
    /// 1. Rejects immediately under `--readonly` before touching disk.
    /// 2. Preflights every target (confinement, regular non-symlink, writable,
    ///    size cap, and `current_disk == expected_original`) before creating
    ///    any temporary file.
    /// 3. Stages every target to a synced sibling temporary file with matching
    ///    permissions before replacing any target.
    /// 4. Sequentially re-checks `current_disk == expected_original` and
    ///    atomically renames each staged file into place.
    /// 5. On any failure after replacing one or more targets, cleans up all
    ///    remaining staged temp files and attempts safe reverse rollback —
    ///    restoring an earlier file ONLY if its current disk content still
    ///    equals the `new_content` just written, never clobbering concurrent
    ///    external edits.
    pub fn write_batch_transactional(
        &self,
        writes: &[PendingWrite],
    ) -> Result<(), Box<BatchWriteError>> {
        self.write_batch_transactional_with_hook(writes, None)
    }

    /// Same as [`Self::write_batch_transactional`], with an optional
    /// deterministic [`WriteFaultHook`] for Rust tests (zero overhead when `None`).
    #[doc(hidden)]
    pub fn write_batch_transactional_with_hook(
        &self,
        writes: &[PendingWrite],
        hook: Option<&WriteFaultHook>,
    ) -> Result<(), Box<BatchWriteError>> {
        // 1. Reject immediately if --readonly is active (before touching disk).
        if self.readonly {
            return Err(Box::new(BatchWriteError::preflight(
                "READONLY_WORKSPACE",
                "write operations are disabled in --readonly mode",
                None,
            )));
        }

        if writes.is_empty() {
            return Ok(());
        }

        // 2. Preflight ALL targets before creating any temp file or mutating any target.
        struct PreflightTarget {
            norm_path: String,
            canonical: PathBuf,
            parent: PathBuf,
            permissions: fs::Permissions,
            expected_original: String,
            new_content: String,
        }

        let mut preflighted = Vec::with_capacity(writes.len());
        let mut seen_paths = BTreeSet::new();

        for write in writes {
            let norm_path = normalize_workspace_path(&write.rel_path).map_err(|e| {
                Box::new(BatchWriteError::from_ide_error(
                    e,
                    Some(write.rel_path.clone()),
                ))
            })?;
            let max_bytes = max_file_bytes_for_path(&norm_path);
            if write.new_content.len() > max_bytes {
                return Err(Box::new(BatchWriteError::file_too_large(
                    norm_path,
                    write.new_content.len(),
                    max_bytes,
                )));
            }
            if !seen_paths.insert(norm_path.clone()) {
                return Err(Box::new(BatchWriteError::preflight(
                    "DUPLICATE_WRITE_TARGET",
                    format!("duplicate target `{norm_path}` in transactional write batch"),
                    Some(norm_path),
                )));
            }
            let (canonical, meta) = self.verify_writable_confined(&norm_path).map_err(|e| {
                Box::new(BatchWriteError::from_ide_error(e, Some(norm_path.clone())))
            })?;
            if meta.len() > max_bytes as u64 {
                let actual = usize::try_from(meta.len()).unwrap_or(usize::MAX);
                return Err(Box::new(BatchWriteError {
                    code: "FILE_TOO_LARGE".to_owned(),
                    message: format!(
                        "existing file `{norm_path}` ({} bytes) exceeds {max_bytes}-byte limit",
                        meta.len()
                    ),
                    failed_path: Some(norm_path),
                    actual_bytes: Some(actual),
                    limit_bytes: Some(max_bytes),
                    rolled_back_paths: Vec::new(),
                    rollback_conflicts: Vec::new(),
                    unrecovered_paths: Vec::new(),
                }));
            }
            let parent = canonical
                .parent()
                .ok_or_else(|| {
                    Box::new(BatchWriteError::preflight(
                        "WORKSPACE_IO",
                        format!("file `{norm_path}` has no parent directory"),
                        Some(norm_path.clone()),
                    ))
                })?
                .to_path_buf();
            if !parent.starts_with(&self.root) {
                return Err(Box::new(BatchWriteError::preflight(
                    "PATH_OUTSIDE_WORKSPACE",
                    format!("parent directory of `{norm_path}` escapes workspace root"),
                    Some(norm_path),
                )));
            }
            let current = self
                .read_confined_file(&norm_path, max_bytes)
                .map_err(|e| {
                    Box::new(BatchWriteError::from_ide_error(e, Some(norm_path.clone())))
                })?;
            if current != write.expected_original {
                return Err(Box::new(BatchWriteError::preflight(
                    "CONCURRENT_MODIFICATION",
                    format!("`{norm_path}` changed on disk before staging; refusing to overwrite"),
                    Some(norm_path),
                )));
            }
            preflighted.push(PreflightTarget {
                norm_path,
                canonical,
                parent,
                permissions: meta.permissions(),
                expected_original: write.expected_original.clone(),
                new_content: write.new_content.clone(),
            });
        }

        // 3. Stage ALL changed files into sibling temporary files before replacing ANY target.
        struct StagedTarget {
            index: usize,
            norm_path: String,
            canonical: PathBuf,
            parent: PathBuf,
            permissions: fs::Permissions,
            expected_original: String,
            new_content: String,
            tmp_path: PathBuf,
            tmp_consumed: bool,
        }

        let mut staged: Vec<StagedTarget> = Vec::with_capacity(preflighted.len());
        let cleanup_staged = |items: &[StagedTarget]| {
            for item in items {
                if !item.tmp_consumed {
                    let _ = fs::remove_file(&item.tmp_path);
                }
            }
        };

        for (index, target) in preflighted.into_iter().enumerate() {
            if let Some(h) = hook {
                let point = WriteFaultPoint::BeforeStage {
                    index,
                    rel_path: target.norm_path.clone(),
                };
                if let WriteFaultAction::Fail { code, message } = h.evaluate(&point, &self.root) {
                    cleanup_staged(&staged);
                    return Err(Box::new(BatchWriteError::preflight(
                        code,
                        message,
                        Some(target.norm_path),
                    )));
                }
            }

            let tmp_path = match self.stage_temp_file(
                &target.parent,
                &target.norm_path,
                &target.new_content,
                &target.permissions,
            ) {
                Ok(path) => path,
                Err(e) => {
                    cleanup_staged(&staged);
                    return Err(Box::new(BatchWriteError::from_ide_error(
                        e,
                        Some(target.norm_path),
                    )));
                }
            };

            let rel_for_hook = target.norm_path.clone();
            staged.push(StagedTarget {
                index,
                norm_path: target.norm_path,
                canonical: target.canonical,
                parent: target.parent,
                permissions: target.permissions,
                expected_original: target.expected_original,
                new_content: target.new_content,
                tmp_path,
                tmp_consumed: false,
            });

            if let Some(h) = hook {
                let point = WriteFaultPoint::AfterStage {
                    index,
                    rel_path: rel_for_hook.clone(),
                };
                if let WriteFaultAction::Fail { code, message } = h.evaluate(&point, &self.root) {
                    cleanup_staged(&staged);
                    return Err(Box::new(BatchWriteError::preflight(
                        code,
                        message,
                        Some(rel_for_hook),
                    )));
                }
            }
        }

        // 4. Replace each target sequentially with a final per-file unchanged check.
        struct ReplacedTarget {
            index: usize,
            norm_path: String,
            canonical: PathBuf,
            parent: PathBuf,
            permissions: fs::Permissions,
            expected_original: String,
            new_content: String,
        }

        let mut replaced: Vec<ReplacedTarget> = Vec::with_capacity(staged.len());
        let mut failure: Option<(String, String, String)> = None;

        for (idx, item) in staged.iter_mut().enumerate() {
            let rel_path = item.norm_path.clone();

            if let Some(h) = hook {
                let point = WriteFaultPoint::BeforeReplace {
                    index: idx,
                    rel_path: rel_path.clone(),
                };
                if let WriteFaultAction::Fail { code, message } = h.evaluate(&point, &self.root) {
                    failure = Some((code, message, rel_path));
                    break;
                }
            }

            // Final confinement + unchanged-on-disk verification right before rename.
            let check_and_rename = (|| -> Result<(), IdeError> {
                let (rechecked_canonical, rechecked_meta) =
                    self.verify_writable_confined(&item.norm_path)?;
                if rechecked_canonical != item.canonical || is_symlink_or_reparse(&rechecked_meta) {
                    return Err(IdeError::new(
                        "CONCURRENT_MODIFICATION",
                        format!(
                            "target `{}` changed location or became a link before rename",
                            item.norm_path
                        ),
                    ));
                }
                let max_bytes = max_file_bytes_for_path(&item.norm_path);
                let current = match self.read_confined_file(&item.norm_path, max_bytes) {
                    Ok(content) => content,
                    Err(e) if e.code == "FILE_TOO_LARGE" => {
                        return Err(IdeError::new(
                            "CONCURRENT_MODIFICATION",
                            format!(
                                "`{}` changed on disk after staging (exceeded {max_bytes}-byte limit); refusing to overwrite",
                                item.norm_path
                            ),
                        ));
                    }
                    Err(e) => return Err(e),
                };
                if current != item.expected_original {
                    return Err(IdeError::new(
                        "CONCURRENT_MODIFICATION",
                        format!(
                            "`{}` changed on disk after staging; refusing to overwrite",
                            item.norm_path
                        ),
                    ));
                }
                fs::rename(&item.tmp_path, &item.canonical).map_err(|e| {
                    IdeError::new(
                        "WORKSPACE_IO",
                        format!("atomic rename `{}` failed: {e}", item.norm_path),
                    )
                })?;
                Ok(())
            })();

            match check_and_rename {
                Ok(()) => {
                    item.tmp_consumed = true;
                    replaced.push(ReplacedTarget {
                        index: item.index,
                        norm_path: item.norm_path.clone(),
                        canonical: item.canonical.clone(),
                        parent: item.parent.clone(),
                        permissions: item.permissions.clone(),
                        expected_original: item.expected_original.clone(),
                        new_content: item.new_content.clone(),
                    });

                    if let Some(h) = hook {
                        let point = WriteFaultPoint::AfterReplace {
                            index: idx,
                            rel_path: rel_path.clone(),
                        };
                        if let WriteFaultAction::Fail { code, message } =
                            h.evaluate(&point, &self.root)
                        {
                            failure = Some((code, message, rel_path));
                            break;
                        }
                    }
                }
                Err(e) => {
                    failure = Some((e.code, e.message, rel_path));
                    break;
                }
            }
        }

        let Some((fail_code, fail_message, failed_path)) = failure else {
            return Ok(());
        };

        // 5. Clean up all remaining unconsumed staged temp files.
        cleanup_staged(&staged);

        // Attempt safe reverse rollback of earlier replaced files.
        let mut rolled_back_paths = Vec::new();
        let mut rollback_conflicts = Vec::new();
        let mut unrecovered_paths = Vec::new();

        for rep in replaced.iter().rev() {
            if let Some(h) = hook {
                let point = WriteFaultPoint::BeforeRollback {
                    index: rep.index,
                    rel_path: rep.norm_path.clone(),
                };
                if let WriteFaultAction::Fail { .. } = h.evaluate(&point, &self.root) {
                    unrecovered_paths.push(rep.norm_path.clone());
                    continue;
                }
            }

            let rollback_outcome = (|| -> Result<(), IdeError> {
                let (rechecked_canonical, rechecked_meta) =
                    self.verify_writable_confined(&rep.norm_path)?;
                if rechecked_canonical != rep.canonical || is_symlink_or_reparse(&rechecked_meta) {
                    return Err(IdeError::new(
                        "ROLLBACK_CONFLICT",
                        format!(
                            "`{}` changed path or became a link before rollback",
                            rep.norm_path
                        ),
                    ));
                }
                let max_bytes = max_file_bytes_for_path(&rep.norm_path);
                let current = match self.read_confined_file(&rep.norm_path, max_bytes) {
                    Ok(content) => content,
                    Err(e) if e.code == "FILE_TOO_LARGE" => {
                        return Err(IdeError::new(
                            "ROLLBACK_CONFLICT",
                            format!(
                                "`{}` was modified concurrently before rollback; leaving external edit intact",
                                rep.norm_path
                            ),
                        ));
                    }
                    Err(e) => return Err(e),
                };
                if current != rep.new_content {
                    return Err(IdeError::new(
                        "ROLLBACK_CONFLICT",
                        format!(
                            "`{}` was modified concurrently before rollback; leaving external edit intact",
                            rep.norm_path
                        ),
                    ));
                }
                let tmp_rollback = self.stage_temp_file(
                    &rep.parent,
                    &rep.norm_path,
                    &rep.expected_original,
                    &rep.permissions,
                )?;
                let rename_res = (|| -> Result<(), IdeError> {
                    // Re-check right before rename so we never clobber a concurrent edit.
                    let recheck = match self.read_confined_file(&rep.norm_path, max_bytes) {
                        Ok(content) => content,
                        Err(e) if e.code == "FILE_TOO_LARGE" => {
                            return Err(IdeError::new(
                                "ROLLBACK_CONFLICT",
                                format!(
                                    "`{}` was modified concurrently right before rollback rename",
                                    rep.norm_path
                                ),
                            ));
                        }
                        Err(e) => return Err(e),
                    };
                    if recheck != rep.new_content {
                        return Err(IdeError::new(
                            "ROLLBACK_CONFLICT",
                            format!(
                                "`{}` was modified concurrently right before rollback rename",
                                rep.norm_path
                            ),
                        ));
                    }
                    fs::rename(&tmp_rollback, &rep.canonical).map_err(|e| {
                        IdeError::new(
                            "WORKSPACE_IO",
                            format!("rollback rename `{}` failed: {e}", rep.norm_path),
                        )
                    })
                })();
                if rename_res.is_err() {
                    let _ = fs::remove_file(&tmp_rollback);
                }
                rename_res
            })();

            match rollback_outcome {
                Ok(()) => rolled_back_paths.push(rep.norm_path.clone()),
                Err(e) if e.code == "ROLLBACK_CONFLICT" => {
                    rollback_conflicts.push(rep.norm_path.clone());
                    unrecovered_paths.push(rep.norm_path.clone());
                }
                Err(_) => {
                    unrecovered_paths.push(rep.norm_path.clone());
                }
            }
        }

        let final_code = if !rollback_conflicts.is_empty() {
            "BATCH_WRITE_ROLLBACK_CONFLICT".to_owned()
        } else if !unrecovered_paths.is_empty() {
            "BATCH_WRITE_ROLLBACK_INCOMPLETE".to_owned()
        } else {
            fail_code
        };

        let mut summary = fail_message;
        if !rolled_back_paths.is_empty() {
            summary.push_str(&format!("; rolled back [{}]", rolled_back_paths.join(", ")));
        }
        if !rollback_conflicts.is_empty() {
            summary.push_str(&format!(
                "; rollback conflicts (external edits preserved) [{}]",
                rollback_conflicts.join(", ")
            ));
        }
        if !unrecovered_paths.is_empty() {
            summary.push_str(&format!(
                "; unrecovered paths [{}]",
                unrecovered_paths.join(", ")
            ));
        }

        Err(Box::new(BatchWriteError {
            code: final_code,
            message: summary,
            failed_path: Some(failed_path),
            actual_bytes: None,
            limit_bytes: None,
            rolled_back_paths,
            rollback_conflicts,
            unrecovered_paths,
        }))
    }

    fn stage_temp_file(
        &self,
        parent: &Path,
        rel: &str,
        content: &str,
        permissions: &fs::Permissions,
    ) -> Result<PathBuf, IdeError> {
        let seq = TMP_WRITE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let mut tmp_path = PathBuf::new();
        let mut opened = None;
        for attempt in 0..100u32 {
            let candidate = parent.join(format!(".wodget-mcp-{pid}-{seq}-{attempt}.tmp"));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    tmp_path = candidate;
                    opened = Some(file);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(IdeError::new(
                        "WORKSPACE_IO",
                        format!("cannot create temporary file for `{rel}`: {e}"),
                    ));
                }
            }
        }
        let mut tmp_file = opened.ok_or_else(|| {
            IdeError::new(
                "WORKSPACE_IO",
                format!("cannot allocate temporary file beside `{rel}`"),
            )
        })?;

        let stage_res = (|| -> Result<(), IdeError> {
            tmp_file
                .write_all(content.as_bytes())
                .map_err(|e| IdeError::new("WORKSPACE_IO", format!("write `{rel}` failed: {e}")))?;
            tmp_file
                .sync_all()
                .map_err(|e| IdeError::new("WORKSPACE_IO", format!("sync `{rel}` failed: {e}")))?;
            drop(tmp_file);
            fs::set_permissions(&tmp_path, permissions.clone()).map_err(|e| {
                IdeError::new(
                    "WORKSPACE_IO",
                    format!("set permissions for `{rel}` failed: {e}"),
                )
            })?;
            Ok(())
        })();

        if let Err(err) = stage_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(tmp_path)
    }

    fn resolve_cli_confined_file(&self, raw: &Path, label: &str) -> Result<String, IdeError> {
        let raw_str = raw.to_str().ok_or_else(|| {
            IdeError::new(
                "INVALID_PATH",
                format!("--{label} path must be valid UTF-8"),
            )
        })?;
        if raw_str.is_empty() || raw_str.bytes().any(|b| b == 0) {
            return Err(IdeError::new(
                "INVALID_PATH",
                format!("--{label} path is empty or contains NUL bytes"),
            ));
        }

        let rel = if raw.is_absolute() {
            // Reject symlink directly on the given path before canonicalizing.
            let meta = fs::symlink_metadata(raw).map_err(|e| {
                IdeError::new(
                    "WORKSPACE_IO",
                    format!("cannot access --{label} `{}`: {e}", raw.display()),
                )
            })?;
            if is_symlink_or_reparse(&meta) || !meta.is_file() {
                return Err(IdeError::new(
                    "SYMLINK_DISALLOWED",
                    format!(
                        "--{label} `{}` must be a regular non-symlink file",
                        raw.display()
                    ),
                ));
            }
            let canon = fs::canonicalize(raw).map_err(|e| {
                IdeError::new(
                    "WORKSPACE_IO",
                    format!("cannot canonicalize --{label} `{}`: {e}", raw.display()),
                )
            })?;
            let stripped = canon.strip_prefix(&self.root).map_err(|_| {
                IdeError::new(
                    "PATH_OUTSIDE_WORKSPACE",
                    format!(
                        "--{label} `{}` escapes workspace root `{}`",
                        raw.display(),
                        self.root.display()
                    ),
                )
            })?;
            let rel_str = stripped
                .to_str()
                .ok_or_else(|| {
                    IdeError::new(
                        "INVALID_PATH",
                        format!("--{label} relative path must be valid UTF-8"),
                    )
                })?
                .replace('\\', "/");
            normalize_workspace_path(&rel_str)?
        } else {
            let mut segments = Vec::new();
            for comp in raw.components() {
                match comp {
                    Component::CurDir => continue,
                    Component::Normal(os) => {
                        let s = os.to_str().ok_or_else(|| {
                            IdeError::new(
                                "INVALID_PATH",
                                format!("--{label} path must be valid UTF-8"),
                            )
                        })?;
                        segments.push(s.to_owned());
                    }
                    Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                        return Err(IdeError::new(
                            "PATH_OUTSIDE_WORKSPACE",
                            format!(
                                "--{label} `{}` cannot traverse outside workspace",
                                raw.display()
                            ),
                        ));
                    }
                }
            }
            let joined = segments.join("/");
            normalize_workspace_path(&joined)?
        };

        // Walk every segment from canonical root to enforce non-symlink confinement.
        self.verify_confined_existing_file(&rel)?;
        Ok(rel)
    }
}

/// Returns `true` if `metadata` represents a POSIX symlink or Windows reparse point.
pub(crate) fn is_symlink_or_reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    metadata.file_type().is_symlink() || reparse
}
