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
    policy_overlay: Option<String>,
    flow_contract_path: Option<String>,
    flow_contract_json: Option<String>,
    flow_contract_overlay: Option<String>,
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
    /// confinement, [`MAX_WORKSPACE_FILES`], and [`MAX_OVERLAY_BYTES`].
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
        let existing_len = self.overlays.get(&normalized).map_or(0, String::len);
        let projected = self
            .overlay_bytes()
            .saturating_sub(existing_len)
            .saturating_add(content.len());
        if projected > MAX_OVERLAY_BYTES {
            return Err(IdeError::new(
                "OVERLAY_BUDGET_EXCEEDED",
                format!("overlay total ({projected} bytes) exceeds {MAX_OVERLAY_BYTES}-byte cap"),
            ));
        }
        self.overlays.insert(normalized.clone(), content);
        Ok(normalized)
    }

    /// Clears a single file overlay.
    pub fn clear_overlay(&mut self, path: &str) -> Result<Option<String>, IdeError> {
        let normalized = normalize_workspace_path(path)?;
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

    /// Sets a transient policy overlay, subject to [`MAX_OVERLAY_BYTES`].
    pub fn set_policy_overlay(&mut self, json: impl Into<String>) -> Result<(), IdeError> {
        let json = json.into();
        let existing_len = self.policy_overlay.as_ref().map_or(0, String::len);
        let projected = self
            .overlay_bytes()
            .saturating_sub(existing_len)
            .saturating_add(json.len());
        if projected > MAX_OVERLAY_BYTES {
            return Err(IdeError::new(
                "OVERLAY_BUDGET_EXCEEDED",
                format!("overlay total ({projected} bytes) exceeds {MAX_OVERLAY_BYTES}-byte cap"),
            ));
        }
        self.policy_overlay = Some(json);
        Ok(())
    }

    /// Clears the policy overlay.
    pub fn clear_policy_overlay(&mut self) {
        self.policy_overlay = None;
    }

    /// Returns the configured policy path, if any.
    pub fn policy_path(&self) -> Option<&str> {
        self.policy_path.as_deref()
    }

    /// Returns the effective policy JSON (overlay takes precedence over persisted policy,
    /// then any file at `policy_path` or `policy.json`).
    pub fn effective_policy(&self) -> Option<&str> {
        if let Some(overlay) = &self.policy_overlay {
            return Some(overlay.as_str());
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

    /// Sets a transient flow-contract overlay, subject to [`MAX_OVERLAY_BYTES`].
    pub fn set_flow_contract_overlay(&mut self, json: impl Into<String>) -> Result<(), IdeError> {
        let json = json.into();
        let existing_len = self.flow_contract_overlay.as_ref().map_or(0, String::len);
        let projected = self
            .overlay_bytes()
            .saturating_sub(existing_len)
            .saturating_add(json.len());
        if projected > MAX_OVERLAY_BYTES {
            return Err(IdeError::new(
                "OVERLAY_BUDGET_EXCEEDED",
                format!("overlay total ({projected} bytes) exceeds {MAX_OVERLAY_BYTES}-byte cap"),
            ));
        }
        self.flow_contract_overlay = Some(json);
        Ok(())
    }

    /// Clears the flow-contract overlay.
    pub fn clear_flow_contract_overlay(&mut self) {
        self.flow_contract_overlay = None;
    }

    /// Returns the configured flow-contract path, if any.
    pub fn flow_contract_path(&self) -> Option<&str> {
        self.flow_contract_path.as_deref()
    }

    /// Returns the effective flow-contract JSON.
    pub fn effective_flow_contract(&self) -> Option<&str> {
        if let Some(overlay) = &self.flow_contract_overlay {
            return Some(overlay.as_str());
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

    /// Returns current aggregate bytes stored across all overlays.
    pub fn overlay_bytes(&self) -> usize {
        let file_bytes: usize = self.overlays.values().map(String::len).sum();
        let policy_bytes = self.policy_overlay.as_ref().map_or(0, String::len);
        let contract_bytes = self.flow_contract_overlay.as_ref().map_or(0, String::len);
        file_bytes
            .saturating_add(policy_bytes)
            .saturating_add(contract_bytes)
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
