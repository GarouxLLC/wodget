//! Pure in-memory workspace snapshot and bounded overlay management (spec Section 2.1 & 5).

use crate::{
    backends::web::profile::Profile,
    ide::types::{IdeError, normalize_workspace_path},
    language::source::is_source_path,
    limits::CompilerLimits,
};
use std::collections::BTreeMap;

/// Default maximum aggregate UTF-8 byte size across all active overlays (`4 MiB`).
pub const MAX_OVERLAY_BYTES: usize = 4 * 1024 * 1024;

/// Default maximum number of files held in a [`WorkspaceSnapshot`].
pub const MAX_WORKSPACE_FILES: usize = 1_024;

/// Storage backing for an active policy or flow-contract overlay.
///
/// Document-backed overlays point canonically into `WorkspaceSnapshot::overlays`
/// so a single JSON buffer is neither duplicated in memory nor double-counted
/// against [`MAX_OVERLAY_BYTES`].
#[derive(Clone, Debug, PartialEq, Eq)]
enum JsonOverlay {
    /// Inline transient overlay (e.g. from [`WorkspaceSnapshot::set_policy_overlay`]).
    Inline(String),
    /// Canonical reference to an entry in `WorkspaceSnapshot::overlays`.
    FilePath(String),
}

#[derive(Clone, Copy)]
enum JsonOverlaySize {
    None,
    FilePath,
    Inline(usize),
}

/// Pure in-memory representation of a Wodget workspace.
///
/// Performs zero filesystem or network IO. All paths are normalized portable
/// relative paths confined to the virtual workspace root.
#[derive(Clone, Debug)]
pub struct WorkspaceSnapshot {
    files: BTreeMap<String, String>,
    overlays: BTreeMap<String, String>,
    policy_path: Option<String>,
    policy_json: Option<String>,
    policy_overlay: Option<JsonOverlay>,
    flow_contract_path: Option<String>,
    flow_contract_json: Option<String>,
    flow_contract_overlay: Option<JsonOverlay>,
    entry: Option<String>,
    profile: Profile,
    limits: CompilerLimits,
}

impl Default for WorkspaceSnapshot {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceSnapshot {
    /// Creates an empty workspace snapshot defaulting to `web-uix-1` and default `CompilerLimits`.
    pub fn new() -> Self {
        Self {
            files: BTreeMap::new(),
            overlays: BTreeMap::new(),
            policy_path: None,
            policy_json: None,
            policy_overlay: None,
            flow_contract_path: None,
            flow_contract_json: None,
            flow_contract_overlay: None,
            entry: None,
            profile: Profile::Uix1,
            limits: CompilerLimits::default(),
        }
    }

    /// Sets the explicit entrypoint `.wodget`/`.ifc` path.
    pub fn set_entry(&mut self, path: &str) -> Result<(), IdeError> {
        let normalized = normalize_workspace_path(path)?;
        if !is_source_path(&normalized) {
            return Err(IdeError::new(
                "INVALID_ENTRY",
                format!("entrypoint `{normalized}` must end in `.wodget` or `.ifc`"),
            ));
        }
        self.entry = Some(normalized);
        Ok(())
    }

    /// Clears the explicit entrypoint path.
    pub fn clear_entry(&mut self) {
        self.entry = None;
    }

    /// Returns the explicit entrypoint path, if configured.
    pub fn entry(&self) -> Option<&str> {
        self.entry.as_deref()
    }

    /// Resolves the effective entrypoint path: explicit `entry`, or `app.wodget` / `app.ifc`,
    /// or the first source file containing an `app ` root declaration, or the first `.wodget`/`.ifc` file.
    pub fn resolved_entry(&self) -> Option<String> {
        if let Some(entry) = &self.entry {
            return Some(entry.clone());
        }
        let effective = self.effective_files();
        for candidate in ["app.wodget", "app.ifc"] {
            if effective.contains_key(candidate) {
                return Some(candidate.to_owned());
            }
        }
        for (path, text) in &effective {
            if is_source_path(path) && looks_like_app_root(text) {
                return Some(path.clone());
            }
        }
        effective.keys().find(|path| is_source_path(path)).cloned()
    }

    /// Sets the target profile (`web-uix-1` or `web-legacy`).
    pub fn set_profile(&mut self, profile: Profile) {
        self.profile = profile;
    }

    /// Returns the active target profile.
    pub fn profile(&self) -> Profile {
        self.profile
    }

    /// Sets custom [`CompilerLimits`] for analysis runs.
    pub fn set_limits(&mut self, limits: CompilerLimits) {
        self.limits = limits;
    }

    /// Returns the active [`CompilerLimits`].
    pub fn limits(&self) -> &CompilerLimits {
        &self.limits
    }

    /// Adds or replaces a persisted workspace file, enforcing path confinement
    /// and [`MAX_WORKSPACE_FILES`].
    pub fn set_file(&mut self, path: &str, content: impl Into<String>) -> Result<String, IdeError> {
        let normalized = normalize_workspace_path(path)?;
        if !self.files.contains_key(&normalized)
            && self.total_distinct_file_count_with(&normalized) > MAX_WORKSPACE_FILES
        {
            return Err(IdeError::new(
                "WORKSPACE_FILE_LIMIT",
                format!("workspace exceeds maximum of {MAX_WORKSPACE_FILES} files"),
            ));
        }
        self.files.insert(normalized.clone(), content.into());
        Ok(normalized)
    }

    /// Removes a persisted file from the workspace.
    pub fn remove_file(&mut self, path: &str) -> Result<Option<String>, IdeError> {
        let normalized = normalize_workspace_path(path)?;
        Ok(self.files.remove(&normalized))
    }

    /// Sets an unsaved buffer / transient overlay for `path`, enforcing path
    /// confinement, [`MAX_WORKSPACE_FILES`], and single-counted [`MAX_OVERLAY_BYTES`].
    pub fn set_overlay(
        &mut self,
        path: &str,
        content: impl Into<String>,
    ) -> Result<String, IdeError> {
        let normalized = normalize_workspace_path(path)?;
        let content = content.into();
        if !self.overlays.contains_key(&normalized)
            && self.total_distinct_file_count_with(&normalized) > MAX_WORKSPACE_FILES
        {
            return Err(IdeError::new(
                "WORKSPACE_FILE_LIMIT",
                format!("workspace exceeds maximum of {MAX_WORKSPACE_FILES} files"),
            ));
        }
        let projected = self.projected_overlay_bytes(
            Some((&normalized, Some(content.len()))),
            self.policy_overlay_size(),
            self.flow_contract_overlay_size(),
        );
        if projected > MAX_OVERLAY_BYTES {
            return Err(IdeError::new(
                "OVERLAY_BUDGET_EXCEEDED",
                format!("overlay total ({projected} bytes) exceeds {MAX_OVERLAY_BYTES}-byte cap"),
            ));
        }
        self.overlays.insert(normalized.clone(), content);
        Ok(normalized)
    }

    /// Transactionally sets a document overlay for `path` (including optional
    /// policy and/or flow-contract overlay binding), validating path
    /// confinement, [`MAX_WORKSPACE_FILES`], and single-counted
    /// [`MAX_OVERLAY_BYTES`] BEFORE mutating any field.
    ///
    /// If validation fails, `self` is left completely unchanged.
    pub fn set_document_overlay(
        &mut self,
        path: &str,
        content: impl Into<String>,
        is_policy: bool,
        is_flow_contract: bool,
    ) -> Result<String, IdeError> {
        let normalized = normalize_workspace_path(path)?;
        let content = content.into();
        if !self.overlays.contains_key(&normalized)
            && self.total_distinct_file_count_with(&normalized) > MAX_WORKSPACE_FILES
        {
            return Err(IdeError::new(
                "WORKSPACE_FILE_LIMIT",
                format!("workspace exceeds maximum of {MAX_WORKSPACE_FILES} files"),
            ));
        }
        let next_policy_size = if is_policy {
            JsonOverlaySize::FilePath
        } else {
            self.policy_overlay_size()
        };
        let next_contract_size = if is_flow_contract {
            JsonOverlaySize::FilePath
        } else {
            self.flow_contract_overlay_size()
        };
        let projected = self.projected_overlay_bytes(
            Some((&normalized, Some(content.len()))),
            next_policy_size,
            next_contract_size,
        );
        if projected > MAX_OVERLAY_BYTES {
            return Err(IdeError::new(
                "OVERLAY_BUDGET_EXCEEDED",
                format!("overlay total ({projected} bytes) exceeds {MAX_OVERLAY_BYTES}-byte cap"),
            ));
        }

        // All validation passed; commit atomically.
        self.overlays.insert(normalized.clone(), content);
        if is_policy {
            self.policy_overlay = Some(JsonOverlay::FilePath(normalized.clone()));
        }
        if is_flow_contract {
            self.flow_contract_overlay = Some(JsonOverlay::FilePath(normalized.clone()));
        }
        Ok(normalized)
    }

    /// Transactionally clears the overlay for `path` and reconciles persisted
    /// workspace state with `disk_content`:
    ///
    /// - If `disk_content` is `Some(disk)`: restores `files[path] = disk` (and
    ///   restores or promotes persisted `policy_json` / `flow_contract_json`
    ///   only when `path` is the persisted config or the active config draft
    ///   with no conflicting active overlay).
    /// - If `disk_content` is `None`: removes `path` from `files` and clears
    ///   the active overlay ONLY if it points to `path`, and clears persisted
    ///   `policy_json`/`policy_path` (or `flow_contract_json`/`flow_contract_path`)
    ///   ONLY if `path` matches the persisted config path. Closing an unrelated
    ///   alternate buffer never clears an active config overlay or persisted
    ///   configuration, and discarding an unsaved draft restores any prior
    ///   persisted configuration.
    pub fn clear_document_overlay(
        &mut self,
        path: &str,
        disk_content: Option<String>,
        is_policy: bool,
        is_flow_contract: bool,
    ) -> Result<(), IdeError> {
        let normalized = normalize_workspace_path(path)?;
        if disk_content.is_some()
            && !self.files.contains_key(&normalized)
            && !self.overlays.contains_key(&normalized)
            && self.total_distinct_file_count_with(&normalized) > MAX_WORKSPACE_FILES
        {
            return Err(IdeError::new(
                "WORKSPACE_FILE_LIMIT",
                format!("workspace exceeds maximum of {MAX_WORKSPACE_FILES} files"),
            ));
        }

        self.overlays.remove(&normalized);

        let matches_policy_overlay = matches!(
            &self.policy_overlay,
            Some(JsonOverlay::FilePath(p)) if p == &normalized
        );
        let has_other_policy_overlay =
            matches!(
                &self.policy_overlay,
                Some(JsonOverlay::FilePath(p)) if p != &normalized
            ) || matches!(&self.policy_overlay, Some(JsonOverlay::Inline(_)));
        let matches_policy_path = self.policy_path.as_deref() == Some(normalized.as_str());
        let promotes_persisted_policy = matches_policy_path
            || (self.policy_path.is_none()
                && (matches_policy_overlay || (is_policy && !has_other_policy_overlay)));

        let matches_contract_overlay = matches!(
            &self.flow_contract_overlay,
            Some(JsonOverlay::FilePath(p)) if p == &normalized
        );
        let has_other_contract_overlay =
            matches!(
                &self.flow_contract_overlay,
                Some(JsonOverlay::FilePath(p)) if p != &normalized
            ) || matches!(&self.flow_contract_overlay, Some(JsonOverlay::Inline(_)));
        let matches_contract_path = self.flow_contract_path.as_deref() == Some(normalized.as_str());
        let promotes_persisted_contract = matches_contract_path
            || (self.flow_contract_path.is_none()
                && (matches_contract_overlay || (is_flow_contract && !has_other_contract_overlay)));

        if matches_policy_overlay
            || (matches_policy_path && matches!(&self.policy_overlay, Some(JsonOverlay::Inline(_))))
        {
            self.policy_overlay = None;
        }
        if matches_contract_overlay
            || (matches_contract_path
                && matches!(&self.flow_contract_overlay, Some(JsonOverlay::Inline(_))))
        {
            self.flow_contract_overlay = None;
        }

        match disk_content {
            Some(disk) => {
                self.files.insert(normalized.clone(), disk.clone());
                if promotes_persisted_policy {
                    self.policy_path = Some(normalized.clone());
                    self.policy_json = Some(disk.clone());
                }
                if promotes_persisted_contract {
                    self.flow_contract_path = Some(normalized);
                    self.flow_contract_json = Some(disk);
                }
            }
            None => {
                self.files.remove(&normalized);
                if matches_policy_path {
                    self.policy_path = None;
                    self.policy_json = None;
                }
                if matches_contract_path {
                    self.flow_contract_path = None;
                    self.flow_contract_json = None;
                }
            }
        }
        Ok(())
    }

    /// Clears a single file overlay.
    pub fn clear_overlay(&mut self, path: &str) -> Result<Option<String>, IdeError> {
        let normalized = normalize_workspace_path(path)?;
        if matches!(&self.policy_overlay, Some(JsonOverlay::FilePath(p)) if p == &normalized) {
            self.policy_overlay = None;
        }
        if matches!(
            &self.flow_contract_overlay,
            Some(JsonOverlay::FilePath(p)) if p == &normalized
        ) {
            self.flow_contract_overlay = None;
        }
        Ok(self.overlays.remove(&normalized))
    }

    /// Clears all file, policy, and flow-contract overlays.
    pub fn clear_all_overlays(&mut self) {
        self.overlays.clear();
        self.policy_overlay = None;
        self.flow_contract_overlay = None;
    }

    /// Returns the base workspace files map.
    pub fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }

    /// Returns the active file overlays map.
    pub fn overlays(&self) -> &BTreeMap<String, String> {
        &self.overlays
    }

    /// Sets the persisted policy JSON and optional workspace-relative policy path.
    pub fn set_policy(
        &mut self,
        path: Option<&str>,
        json: impl Into<String>,
    ) -> Result<(), IdeError> {
        let norm_path = match path {
            Some(p) => Some(normalize_workspace_path(p)?),
            None => None,
        };
        let json = json.into();
        if let Some(p) = &norm_path {
            self.set_file(p, json.clone())?;
        }
        self.policy_path = norm_path;
        self.policy_json = Some(json);
        Ok(())
    }

    /// Clears the persisted policy path, persisted policy JSON, and any policy overlay.
    pub fn clear_policy(&mut self) {
        if let Some(path) = self.policy_path.take() {
            self.files.remove(&path);
            self.overlays.remove(&path);
        }
        if let Some(JsonOverlay::FilePath(path)) = self.policy_overlay.take() {
            self.overlays.remove(&path);
        }
        self.policy_json = None;
    }

    /// Sets a transient policy overlay, subject to single-counted [`MAX_OVERLAY_BYTES`].
    pub fn set_policy_overlay(&mut self, json: impl Into<String>) -> Result<(), IdeError> {
        let json = json.into();
        let projected = self.projected_overlay_bytes(
            None,
            JsonOverlaySize::Inline(json.len()),
            self.flow_contract_overlay_size(),
        );
        if projected > MAX_OVERLAY_BYTES {
            return Err(IdeError::new(
                "OVERLAY_BUDGET_EXCEEDED",
                format!("overlay total ({projected} bytes) exceeds {MAX_OVERLAY_BYTES}-byte cap"),
            ));
        }
        self.policy_overlay = Some(JsonOverlay::Inline(json));
        Ok(())
    }

    /// Clears the policy overlay.
    pub fn clear_policy_overlay(&mut self) {
        self.policy_overlay = None;
    }

    /// Returns the configured persisted policy path, if any.
    pub fn policy_path(&self) -> Option<&str> {
        self.policy_path.as_deref()
    }

    /// Returns the workspace-relative path of the active effective policy, if known.
    ///
    /// Prefers an active document-backed overlay path over the persisted
    /// `policy_path`, falling back to `"policy.json"` only when that file exists
    /// in `overlays` or `files`. Returns `None` for genuinely pathless inline
    /// policy inputs when no persisted `policy_path` is configured.
    pub fn effective_policy_path(&self) -> Option<&str> {
        if let Some(overlay) = &self.policy_overlay {
            match overlay {
                JsonOverlay::Inline(_) => return self.policy_path.as_deref(),
                JsonOverlay::FilePath(path) => {
                    if self.overlays.contains_key(path) {
                        return Some(path.as_str());
                    }
                }
            }
        }
        if let Some(path) = &self.policy_path {
            return Some(path.as_str());
        }
        if self.policy_json.is_some() {
            return None;
        }
        if self.overlays.contains_key("policy.json") || self.files.contains_key("policy.json") {
            return Some("policy.json");
        }
        None
    }

    /// Returns the effective policy JSON (overlay takes precedence over persisted policy,
    /// then any file at `policy_path` or `policy.json`).
    pub fn effective_policy(&self) -> Option<&str> {
        if let Some(overlay) = &self.policy_overlay {
            match overlay {
                JsonOverlay::Inline(json) => return Some(json.as_str()),
                JsonOverlay::FilePath(path) => {
                    if let Some(text) = self.overlays.get(path) {
                        return Some(text.as_str());
                    }
                }
            }
        }
        if let Some(path) = &self.policy_path
            && let Some(overlay) = self.overlays.get(path)
        {
            return Some(overlay.as_str());
        }
        if let Some(json) = &self.policy_json {
            return Some(json.as_str());
        }
        if let Some(path) = &self.policy_path
            && let Some(file) = self.files.get(path)
        {
            return Some(file.as_str());
        }
        self.overlays
            .get("policy.json")
            .or_else(|| self.files.get("policy.json"))
            .map(String::as_str)
    }

    /// Sets the persisted flow contract JSON and optional workspace-relative path.
    pub fn set_flow_contract(
        &mut self,
        path: Option<&str>,
        json: impl Into<String>,
    ) -> Result<(), IdeError> {
        let norm_path = match path {
            Some(p) => Some(normalize_workspace_path(p)?),
            None => None,
        };
        let json = json.into();
        if let Some(p) = &norm_path {
            self.set_file(p, json.clone())?;
        }
        self.flow_contract_path = norm_path;
        self.flow_contract_json = Some(json);
        Ok(())
    }

    /// Clears the persisted flow-contract path, persisted JSON, and any flow-contract overlay.
    pub fn clear_flow_contract(&mut self) {
        if let Some(path) = self.flow_contract_path.take() {
            self.files.remove(&path);
            self.overlays.remove(&path);
        }
        if let Some(JsonOverlay::FilePath(path)) = self.flow_contract_overlay.take() {
            self.overlays.remove(&path);
        }
        self.flow_contract_json = None;
    }

    /// Sets a transient flow-contract overlay, subject to single-counted [`MAX_OVERLAY_BYTES`].
    pub fn set_flow_contract_overlay(&mut self, json: impl Into<String>) -> Result<(), IdeError> {
        let json = json.into();
        let projected = self.projected_overlay_bytes(
            None,
            self.policy_overlay_size(),
            JsonOverlaySize::Inline(json.len()),
        );
        if projected > MAX_OVERLAY_BYTES {
            return Err(IdeError::new(
                "OVERLAY_BUDGET_EXCEEDED",
                format!("overlay total ({projected} bytes) exceeds {MAX_OVERLAY_BYTES}-byte cap"),
            ));
        }
        self.flow_contract_overlay = Some(JsonOverlay::Inline(json));
        Ok(())
    }

    /// Clears the flow-contract overlay.
    pub fn clear_flow_contract_overlay(&mut self) {
        self.flow_contract_overlay = None;
    }

    /// Returns the configured persisted flow-contract path, if any.
    pub fn flow_contract_path(&self) -> Option<&str> {
        self.flow_contract_path.as_deref()
    }

    /// Returns the workspace-relative path of the active effective flow contract, if known.
    ///
    /// Prefers an active document-backed overlay path over the persisted
    /// `flow_contract_path`, falling back to `"flow.contract.json"` only when
    /// that file exists in `overlays` or `files`. Returns `None` for genuinely
    /// pathless inline contract inputs when no persisted `flow_contract_path` is
    /// configured.
    pub fn effective_flow_contract_path(&self) -> Option<&str> {
        if let Some(overlay) = &self.flow_contract_overlay {
            match overlay {
                JsonOverlay::Inline(_) => return self.flow_contract_path.as_deref(),
                JsonOverlay::FilePath(path) => {
                    if self.overlays.contains_key(path) {
                        return Some(path.as_str());
                    }
                }
            }
        }
        if let Some(path) = &self.flow_contract_path {
            return Some(path.as_str());
        }
        if self.flow_contract_json.is_some() {
            return None;
        }
        if self.overlays.contains_key("flow.contract.json")
            || self.files.contains_key("flow.contract.json")
        {
            return Some("flow.contract.json");
        }
        None
    }

    /// Returns the effective flow-contract JSON.
    pub fn effective_flow_contract(&self) -> Option<&str> {
        if let Some(overlay) = &self.flow_contract_overlay {
            match overlay {
                JsonOverlay::Inline(json) => return Some(json.as_str()),
                JsonOverlay::FilePath(path) => {
                    if let Some(text) = self.overlays.get(path) {
                        return Some(text.as_str());
                    }
                }
            }
        }
        if let Some(path) = &self.flow_contract_path
            && let Some(overlay) = self.overlays.get(path)
        {
            return Some(overlay.as_str());
        }
        if let Some(json) = &self.flow_contract_json {
            return Some(json.as_str());
        }
        if let Some(path) = &self.flow_contract_path
            && let Some(file) = self.files.get(path)
        {
            return Some(file.as_str());
        }
        self.overlays
            .get("flow.contract.json")
            .or_else(|| self.files.get("flow.contract.json"))
            .map(String::as_str)
    }

    /// Returns the effective content of a single file (overlay overrides persisted file).
    pub fn effective_file(&self, path: &str) -> Option<&str> {
        let normalized = normalize_workspace_path(path).ok()?;
        self.overlays
            .get(&normalized)
            .or_else(|| self.files.get(&normalized))
            .map(String::as_str)
    }

    /// Returns a merged map of all effective files (overlays taking precedence).
    pub fn effective_files(&self) -> BTreeMap<String, String> {
        let mut merged = self.files.clone();
        for (path, text) in &self.overlays {
            merged.insert(path.clone(), text.clone());
        }
        merged
    }

    /// Returns only `.wodget`/`.ifc` source files with overlays applied.
    pub fn effective_source_files(&self) -> BTreeMap<String, String> {
        self.effective_files()
            .into_iter()
            .filter(|(path, _)| is_source_path(path))
            .collect()
    }

    /// Returns current aggregate UTF-8 bytes stored across all overlays,
    /// counting each active JSON buffer (policy and flow contract) exactly once.
    pub fn overlay_bytes(&self) -> usize {
        self.projected_overlay_bytes(
            None,
            self.policy_overlay_size(),
            self.flow_contract_overlay_size(),
        )
    }

    fn policy_overlay_size(&self) -> JsonOverlaySize {
        match &self.policy_overlay {
            None => JsonOverlaySize::None,
            Some(JsonOverlay::FilePath(_)) => JsonOverlaySize::FilePath,
            Some(JsonOverlay::Inline(json)) => JsonOverlaySize::Inline(json.len()),
        }
    }

    fn flow_contract_overlay_size(&self) -> JsonOverlaySize {
        match &self.flow_contract_overlay {
            None => JsonOverlaySize::None,
            Some(JsonOverlay::FilePath(_)) => JsonOverlaySize::FilePath,
            Some(JsonOverlay::Inline(json)) => JsonOverlaySize::Inline(json.len()),
        }
    }

    /// Computes single-counted aggregate overlay bytes for a hypothetical update
    /// without mutating or allocating.
    fn projected_overlay_bytes(
        &self,
        file_change: Option<(&str, Option<usize>)>,
        policy_overlay: JsonOverlaySize,
        contract_overlay: JsonOverlaySize,
    ) -> usize {
        let mut file_total: usize = self.overlays.values().map(String::len).sum();
        if let Some((path, new_len)) = file_change {
            let old_len = self.overlays.get(path).map_or(0, String::len);
            file_total = file_total.saturating_sub(old_len);
            if let Some(len) = new_len {
                file_total = file_total.saturating_add(len);
            }
        }
        let file_len_at = |key: &str| -> usize {
            if let Some((path, new_len)) = file_change
                && path == key
            {
                return new_len.unwrap_or(0);
            }
            self.overlays.get(key).map_or(0, String::len)
        };

        let policy_inline = match policy_overlay {
            JsonOverlaySize::Inline(len) => {
                Some((self.policy_path.as_deref().unwrap_or("policy.json"), len))
            }
            JsonOverlaySize::None | JsonOverlaySize::FilePath => None,
        };
        let contract_inline = match contract_overlay {
            JsonOverlaySize::Inline(len) => Some((
                self.flow_contract_path
                    .as_deref()
                    .unwrap_or("flow.contract.json"),
                len,
            )),
            JsonOverlaySize::None | JsonOverlaySize::FilePath => None,
        };

        match (policy_inline, contract_inline) {
            (None, None) => file_total,
            (Some((pk, plen)), None) => {
                file_total.saturating_add(plen.saturating_sub(file_len_at(pk)))
            }
            (None, Some((ck, clen))) => {
                file_total.saturating_add(clen.saturating_sub(file_len_at(ck)))
            }
            (Some((pk, plen)), Some((ck, clen))) if pk == ck => {
                file_total.saturating_add(plen.max(clen).saturating_sub(file_len_at(pk)))
            }
            (Some((pk, plen)), Some((ck, clen))) => file_total
                .saturating_add(plen.saturating_sub(file_len_at(pk)))
                .saturating_add(clen.saturating_sub(file_len_at(ck))),
        }
    }

    /// Clones this snapshot and applies transient overlays for speculative analysis
    /// without mutating the original snapshot.
    pub fn with_transient_overlays(
        &self,
        entry: Option<&str>,
        files_overlay: Option<&BTreeMap<String, String>>,
        policy_overlay: Option<&str>,
        contract_overlay: Option<&str>,
    ) -> Result<Self, IdeError> {
        let mut cloned = self.clone();
        if let Some(entry_path) = entry {
            cloned.set_entry(entry_path)?;
        }
        if let Some(map) = files_overlay {
            for (path, content) in map {
                cloned.set_overlay(path, content.clone())?;
            }
        }
        if let Some(policy) = policy_overlay {
            cloned.set_policy_overlay(policy)?;
        }
        if let Some(contract) = contract_overlay {
            cloned.set_flow_contract_overlay(contract)?;
        }
        Ok(cloned)
    }

    fn total_distinct_file_count_with(&self, candidate: &str) -> usize {
        let mut count = self.files.len();
        for key in self.overlays.keys() {
            if !self.files.contains_key(key) {
                count += 1;
            }
        }
        if !self.files.contains_key(candidate) && !self.overlays.contains_key(candidate) {
            count += 1;
        }
        count
    }
}

fn looks_like_app_root(source: &str) -> bool {
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with("app ") || trimmed.starts_with("app\"") {
            return true;
        }
        if trimmed.starts_with("module ") {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_counts_large_json_overlays_above_half_budget() {
        let three_mib = "x".repeat(3 * 1024 * 1024);

        // 1. Transactional document overlay API stores and counts the policy buffer ONCE.
        let mut snap = WorkspaceSnapshot::new();
        snap.set_document_overlay("policy.json", three_mib.clone(), true, false)
            .expect("3 MiB policy overlay must fit within 4 MiB cap");
        assert_eq!(snap.overlay_bytes(), three_mib.len());
        assert_eq!(snap.effective_policy(), Some(three_mib.as_str()));
        assert_eq!(snap.effective_file("policy.json"), Some(three_mib.as_str()));

        // 2. Transactional document overlay API for a custom-named flow contract when
        //    flow_contract_path is None also counts ONCE and exposes effective_flow_contract().
        let mut snap2 = WorkspaceSnapshot::new();
        snap2
            .set_document_overlay(
                "contracts/app.contract.json",
                three_mib.clone(),
                false,
                true,
            )
            .expect("3 MiB contract overlay must fit within 4 MiB cap");
        assert_eq!(snap2.overlay_bytes(), three_mib.len());
        assert_eq!(snap2.effective_flow_contract(), Some(three_mib.as_str()));
        assert_eq!(
            snap2.effective_file("contracts/app.contract.json"),
            Some(three_mib.as_str())
        );

        // 3. Legacy two-step callers (set_overlay + set_policy_overlay) also single-count.
        let mut snap3 = WorkspaceSnapshot::new();
        snap3
            .set_overlay("policy.json", three_mib.clone())
            .expect("set_overlay policy.json");
        snap3
            .set_policy_overlay(three_mib.clone())
            .expect("set_policy_overlay must not double-count policy.json");
        assert_eq!(snap3.overlay_bytes(), three_mib.len());

        // 4. Reverse order (set_policy_overlay then set_overlay) also single-counts.
        let mut snap4 = WorkspaceSnapshot::new();
        snap4
            .set_policy(Some("custom.policy.json"), "{}")
            .expect("set_policy");
        snap4
            .set_policy_overlay(three_mib.clone())
            .expect("set_policy_overlay first");
        snap4
            .set_overlay("custom.policy.json", three_mib.clone())
            .expect("set_overlay custom policy must not double-count");
        assert_eq!(snap4.overlay_bytes(), three_mib.len());

        // 5. Same for flow.contract.json via legacy two-step API.
        let mut snap5 = WorkspaceSnapshot::new();
        snap5
            .set_overlay("flow.contract.json", three_mib.clone())
            .expect("set_overlay flow.contract.json");
        snap5
            .set_flow_contract_overlay(three_mib.clone())
            .expect("set_flow_contract_overlay must not double-count");
        assert_eq!(snap5.overlay_bytes(), three_mib.len());
    }

    #[test]
    fn exact_4mib_cap_accepted_and_over_budget_rejected_transactionally() {
        let exact_4mb = "a".repeat(MAX_OVERLAY_BYTES);
        let over_4mb = "b".repeat(MAX_OVERLAY_BYTES + 1);

        let mut snap = WorkspaceSnapshot::new();
        snap.set_policy(Some("policy.json"), r#"{"persisted":true}"#)
            .unwrap();
        snap.set_document_overlay("policy.json", exact_4mb.clone(), true, false)
            .expect("exact 4 MiB overlay must succeed");
        assert_eq!(snap.overlay_bytes(), MAX_OVERLAY_BYTES);
        assert_eq!(snap.effective_policy(), Some(exact_4mb.as_str()));

        // Replacing with 4 MiB + 1 byte must fail atomically with zero state mutation.
        let err = snap
            .set_document_overlay("policy.json", over_4mb.clone(), true, false)
            .expect_err("4 MiB + 1 byte must be rejected");
        assert_eq!(err.code, "OVERLAY_BUDGET_EXCEEDED");
        assert_eq!(snap.overlay_bytes(), MAX_OVERLAY_BYTES);
        assert_eq!(snap.effective_policy(), Some(exact_4mb.as_str()));
        assert_eq!(snap.effective_file("policy.json"), Some(exact_4mb.as_str()));

        // Adding a 1-byte flow contract overlay on top of a full 4 MiB policy overlay
        // must fail atomically without touching overlays or flow_contract_overlay.
        let err2 = snap
            .set_document_overlay("flow.contract.json", "z", false, true)
            .expect_err("4 MiB + 1 byte across files must be rejected");
        assert_eq!(err2.code, "OVERLAY_BUDGET_EXCEEDED");
        assert_eq!(snap.overlay_bytes(), MAX_OVERLAY_BYTES);
        assert_eq!(snap.effective_file("flow.contract.json"), None);
        assert_eq!(snap.effective_flow_contract(), None);
        assert_eq!(snap.effective_policy(), Some(exact_4mb.as_str()));

        // 2 MiB app + 2 MiB policy = exact 4 MiB succeeds; 2 MiB + 2 MiB + 1 fails atomically.
        let two_mib = "m".repeat(2 * 1024 * 1024);
        let mut snap2 = WorkspaceSnapshot::new();
        snap2
            .set_document_overlay("app.wodget", two_mib.clone(), false, false)
            .unwrap();
        snap2
            .set_document_overlay("policy.json", two_mib.clone(), true, false)
            .unwrap();
        assert_eq!(snap2.overlay_bytes(), MAX_OVERLAY_BYTES);
        let err3 = snap2
            .set_document_overlay("policy.json", format!("{two_mib}!"), true, false)
            .expect_err("2 MiB + 2 MiB + 1 must fail");
        assert_eq!(err3.code, "OVERLAY_BUDGET_EXCEEDED");
        assert_eq!(snap2.effective_policy(), Some(two_mib.as_str()));
        assert_eq!(snap2.overlay_bytes(), MAX_OVERLAY_BYTES);
    }

    #[test]
    fn clear_document_overlay_restores_disk_and_discards_unsaved_or_deleted_json() {
        // Case 1: Disk-backed policy restored on close with Some(disk).
        let mut snap = WorkspaceSnapshot::new();
        snap.set_policy(Some("policy.json"), r#"{"v":1}"#).unwrap();
        snap.set_document_overlay("policy.json", r#"{"v":2}"#, true, false)
            .unwrap();
        assert_eq!(snap.effective_policy(), Some(r#"{"v":2}"#));

        snap.clear_document_overlay("policy.json", Some(r#"{"v":1}"#.into()), true, false)
            .unwrap();
        assert_eq!(snap.overlay_bytes(), 0);
        assert_eq!(snap.policy_path(), Some("policy.json"));
        assert_eq!(snap.effective_policy(), Some(r#"{"v":1}"#));
        assert_eq!(snap.effective_file("policy.json"), Some(r#"{"v":1}"#));

        // Case 2: Externally deleted disk-backed policy must NOT linger on close with None.
        snap.set_document_overlay("policy.json", r#"{"v":3}"#, true, false)
            .unwrap();
        snap.clear_document_overlay("policy.json", None, true, false)
            .unwrap();
        assert_eq!(snap.overlay_bytes(), 0);
        assert_eq!(snap.policy_path(), None);
        assert_eq!(snap.effective_policy(), None);
        assert_eq!(snap.effective_file("policy.json"), None);

        // Case 3: Unsaved new flow contract discarded on close with None must NOT linger.
        snap.set_document_overlay("flow.contract.json", r#"{"draft":true}"#, false, true)
            .unwrap();
        assert_eq!(snap.effective_flow_contract(), Some(r#"{"draft":true}"#));
        snap.clear_document_overlay("flow.contract.json", None, false, true)
            .unwrap();
        assert_eq!(snap.overlay_bytes(), 0);
        assert_eq!(snap.flow_contract_path(), None);
        assert_eq!(snap.effective_flow_contract(), None);
        assert_eq!(snap.effective_file("flow.contract.json"), None);

        // Case 4: Custom-named unsaved contract saved/closed with Some(disk) becomes persisted.
        snap.set_document_overlay("sub/custom.contract.json", r#"{"draft":true}"#, false, true)
            .unwrap();
        snap.clear_document_overlay(
            "sub/custom.contract.json",
            Some(r#"{"saved":true}"#.into()),
            false,
            true,
        )
        .unwrap();
        assert_eq!(snap.overlay_bytes(), 0);
        assert_eq!(snap.flow_contract_path(), Some("sub/custom.contract.json"));
        assert_eq!(snap.effective_flow_contract(), Some(r#"{"saved":true}"#));

        // Case 5: Closing a non-active secondary contract with None must not wipe the active one.
        snap.set_document_overlay("other.contract.json", r#"{"other":true}"#, false, false)
            .unwrap();
        snap.clear_document_overlay("other.contract.json", None, false, false)
            .unwrap();
        assert_eq!(snap.flow_contract_path(), Some("sub/custom.contract.json"));
        assert_eq!(snap.effective_flow_contract(), Some(r#"{"saved":true}"#));
    }

    #[test]
    fn clear_policy_and_clear_flow_contract_remove_persisted_and_overlay_state() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_policy(Some("policy.json"), r#"{"p":1}"#).unwrap();
        snap.set_document_overlay("policy.json", r#"{"p":2}"#, true, false)
            .unwrap();
        snap.clear_policy();
        assert_eq!(snap.policy_path(), None);
        assert_eq!(snap.effective_policy(), None);
        assert_eq!(snap.effective_file("policy.json"), None);
        assert_eq!(snap.overlay_bytes(), 0);

        snap.set_flow_contract(Some("flow.contract.json"), r#"{"c":1}"#)
            .unwrap();
        snap.set_document_overlay("flow.contract.json", r#"{"c":2}"#, false, true)
            .unwrap();
        snap.clear_flow_contract();
        assert_eq!(snap.flow_contract_path(), None);
        assert_eq!(snap.effective_flow_contract(), None);
        assert_eq!(snap.effective_file("flow.contract.json"), None);
        assert_eq!(snap.overlay_bytes(), 0);
    }

    #[test]
    fn set_document_overlay_enforces_workspace_file_limit_transactionally() {
        let mut snap = WorkspaceSnapshot::new();
        for i in 0..MAX_WORKSPACE_FILES {
            snap.set_file(&format!("f{i}.wodget"), "module m {}")
                .unwrap();
        }
        let err = snap
            .set_document_overlay("overflow.policy.json", "{}", true, false)
            .expect_err("exceeding MAX_WORKSPACE_FILES must fail");
        assert_eq!(err.code, "WORKSPACE_FILE_LIMIT");
        assert_eq!(snap.effective_policy(), None);
        assert_eq!(snap.overlay_bytes(), 0);
    }

    #[test]
    fn effective_config_paths_separate_overlay_from_persisted_and_protect_active_on_unrelated_close()
     {
        // 1. Unsaved alternate policy & contract preserve exact effective paths while persisted paths stay None.
        let mut snap = WorkspaceSnapshot::new();
        snap.set_document_overlay("config/app-policy.json", r#"{"p":1}"#, true, false)
            .unwrap();
        snap.set_document_overlay("config/app.contract.json", r#"{"c":1}"#, false, true)
            .unwrap();
        assert_eq!(snap.policy_path(), None);
        assert_eq!(snap.effective_policy_path(), Some("config/app-policy.json"));
        assert_eq!(snap.flow_contract_path(), None);
        assert_eq!(
            snap.effective_flow_contract_path(),
            Some("config/app.contract.json")
        );

        // 2. Closing an unrelated alternate buffer (even with is_policy/is_flow_contract=true)
        //    must NOT clear the active overlay or hijack persisted paths.
        snap.set_document_overlay("config/other-policy.json", r#"{"p":99}"#, false, false)
            .unwrap();
        snap.clear_document_overlay("config/other-policy.json", None, true, false)
            .unwrap();
        assert_eq!(snap.policy_path(), None);
        assert_eq!(snap.effective_policy_path(), Some("config/app-policy.json"));
        assert_eq!(snap.effective_policy(), Some(r#"{"p":1}"#));

        snap.set_document_overlay("config/other.contract.json", r#"{"c":99}"#, false, false)
            .unwrap();
        snap.clear_document_overlay(
            "config/other.contract.json",
            Some(r#"{"c":99}"#.into()),
            false,
            true,
        )
        .unwrap();
        assert_eq!(snap.flow_contract_path(), None);
        assert_eq!(
            snap.effective_flow_contract_path(),
            Some("config/app.contract.json")
        );
        assert_eq!(snap.effective_flow_contract(), Some(r#"{"c":1}"#));

        // 3. Opening a second active draft and closing the older inactive draft keeps the new active one.
        snap.set_document_overlay("config/second-policy.json", r#"{"p":2}"#, true, false)
            .unwrap();
        assert_eq!(
            snap.effective_policy_path(),
            Some("config/second-policy.json")
        );
        snap.clear_document_overlay("config/app-policy.json", None, true, false)
            .unwrap();
        assert_eq!(
            snap.effective_policy_path(),
            Some("config/second-policy.json")
        );
        assert_eq!(snap.effective_policy(), Some(r#"{"p":2}"#));

        // 4. Discarding an unsaved alternate draft restores prior persisted config.
        let mut snap2 = WorkspaceSnapshot::new();
        snap2
            .set_policy(Some("persisted/base-policy.json"), r#"{"base":true}"#)
            .unwrap();
        snap2
            .set_document_overlay("config/draft-policy.json", r#"{"draft":true}"#, true, false)
            .unwrap();
        assert_eq!(snap2.policy_path(), Some("persisted/base-policy.json"));
        assert_eq!(
            snap2.effective_policy_path(),
            Some("config/draft-policy.json")
        );
        snap2
            .clear_document_overlay("config/draft-policy.json", None, true, false)
            .unwrap();
        assert_eq!(snap2.policy_path(), Some("persisted/base-policy.json"));
        assert_eq!(
            snap2.effective_policy_path(),
            Some("persisted/base-policy.json")
        );
        assert_eq!(snap2.effective_policy(), Some(r#"{"base":true}"#));

        // 5. Genuinely pathless inline overlays return None when no persisted path exists.
        let mut snap3 = WorkspaceSnapshot::new();
        snap3.set_policy_overlay(r#"{"inline":true}"#).unwrap();
        snap3
            .set_flow_contract_overlay(r#"{"inline":true}"#)
            .unwrap();
        assert_eq!(snap3.effective_policy_path(), None);
        assert_eq!(snap3.effective_flow_contract_path(), None);
    }
}
