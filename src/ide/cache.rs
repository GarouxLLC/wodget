//! SHA-256 content-keyed incremental memoization cache (spec Section 2.1).

use crate::{
    ide::{diagnostics::ParsedFileData, symbols::WorkspaceIndex, types::DiagnoseResult},
    web::profile::Profile,
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

const MAX_FILE_CACHE_ENTRIES: usize = 512;
const MAX_PROGRAM_CACHE_ENTRIES: usize = 16;

/// Computes lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Content-addressed key for a single parsed file.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FileCacheKey {
    pub path: String,
    pub sha256: String,
}

/// Content-addressed key for a whole-workspace analysis pass.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProgramCacheKey {
    pub fingerprint: String,
}

impl ProgramCacheKey {
    /// Builds a deterministic SHA-256 fingerprint over all workspace inputs.
    pub fn compute(
        entry: Option<&str>,
        profile: Profile,
        files: &BTreeMap<String, String>,
        policy: Option<&str>,
        contract: Option<&str>,
    ) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"wodget-ide-program-v1\0");
        match entry {
            Some(e) => {
                hasher.update(b"E1:");
                hasher.update(e.as_bytes());
            }
            None => hasher.update(b"E0"),
        }
        hasher.update(match profile {
            Profile::Legacy => b"P:legacy\0".as_slice(),
            Profile::Uix1 => b"P:uix1\0".as_slice(),
        });
        for (path, content) in files {
            hasher.update(b"F:");
            hasher.update((path.len() as u64).to_le_bytes());
            hasher.update(path.as_bytes());
            hasher.update(Sha256::digest(content.as_bytes()));
        }
        if let Some(p) = policy {
            hasher.update(b"POL:");
            hasher.update(Sha256::digest(p.as_bytes()));
        }
        if let Some(c) = contract {
            hasher.update(b"CON:");
            hasher.update(Sha256::digest(c.as_bytes()));
        }
        Self {
            fingerprint: format!("{:x}", hasher.finalize()),
        }
    }
}

/// Incremental memoization cache tracking per-file parses and whole-program
/// indices/diagnostics keyed by content SHA-256.
#[derive(Default)]
pub struct AnalysisCache {
    files: BTreeMap<FileCacheKey, Arc<ParsedFileData>>,
    indices: BTreeMap<ProgramCacheKey, Arc<WorkspaceIndex>>,
    diagnostics: BTreeMap<(ProgramCacheKey, bool), DiagnoseResult>,
    file_parse_hits: u64,
    file_parse_misses: u64,
    program_hits: u64,
    program_misses: u64,
}

impl AnalysisCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all cached entries and resets stats.
    pub fn clear(&mut self) {
        self.files.clear();
        self.indices.clear();
        self.diagnostics.clear();
        self.file_parse_hits = 0;
        self.file_parse_misses = 0;
        self.program_hits = 0;
        self.program_misses = 0;
    }

    /// Returns cached per-file parse data if `(path, sha256)` is already known,
    /// otherwise parses via `compute` and stores it under a bounded cap.
    pub fn get_or_parse_file(
        &mut self,
        path: &str,
        source: &str,
        compute: impl FnOnce(&str, &str) -> ParsedFileData,
    ) -> Arc<ParsedFileData> {
        let key = FileCacheKey {
            path: path.to_owned(),
            sha256: sha256_hex(source.as_bytes()),
        };
        if let Some(entry) = self.files.get(&key) {
            self.file_parse_hits += 1;
            return Arc::clone(entry);
        }
        self.file_parse_misses += 1;
        if self.files.len() >= MAX_FILE_CACHE_ENTRIES {
            // Evict oldest key deterministically to bound memory.
            if let Some(first_key) = self.files.keys().next().cloned() {
                self.files.remove(&first_key);
            }
        }
        let parsed = Arc::new(compute(path, source));
        self.files.insert(key, Arc::clone(&parsed));
        parsed
    }

    /// Looks up a cached [`WorkspaceIndex`] for `key`.
    pub fn get_index(&mut self, key: &ProgramCacheKey) -> Option<Arc<WorkspaceIndex>> {
        let hit = self.indices.get(key).cloned();
        if hit.is_some() {
            self.program_hits += 1;
        }
        hit
    }

    /// Stores a [`WorkspaceIndex`] for `key` under a bounded entry cap.
    pub fn insert_index(&mut self, key: ProgramCacheKey, index: Arc<WorkspaceIndex>) {
        self.program_misses += 1;
        if self.indices.len() >= MAX_PROGRAM_CACHE_ENTRIES
            && let Some(first) = self.indices.keys().next().cloned()
        {
            self.indices.remove(&first);
        }
        self.indices.insert(key, index);
    }

    /// Looks up cached [`DiagnoseResult`] for `(key, include_warnings)`.
    pub fn get_diagnostics(
        &mut self,
        key: &ProgramCacheKey,
        include_warnings: bool,
    ) -> Option<DiagnoseResult> {
        let hit = self
            .diagnostics
            .get(&(key.clone(), include_warnings))
            .cloned();
        if hit.is_some() {
            self.program_hits += 1;
        }
        hit
    }

    /// Stores a [`DiagnoseResult`] for `(key, include_warnings)`.
    pub fn insert_diagnostics(
        &mut self,
        key: ProgramCacheKey,
        include_warnings: bool,
        result: DiagnoseResult,
    ) {
        if self.diagnostics.len() >= MAX_PROGRAM_CACHE_ENTRIES * 2
            && let Some(first) = self.diagnostics.keys().next().cloned()
        {
            self.diagnostics.remove(&first);
        }
        self.diagnostics.insert((key, include_warnings), result);
    }

    /// Cache performance statistics for benchmarking and tests.
    pub fn stats(&self) -> CacheStats {
        CacheStats {
            cached_files: self.files.len(),
            cached_programs: self.indices.len(),
            file_parse_hits: self.file_parse_hits,
            file_parse_misses: self.file_parse_misses,
            program_hits: self.program_hits,
            program_misses: self.program_misses,
        }
    }
}

/// Memoization cache metrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CacheStats {
    pub cached_files: usize,
    pub cached_programs: usize,
    pub file_parse_hits: u64,
    pub file_parse_misses: u64,
    pub program_hits: u64,
    pub program_misses: u64,
}
