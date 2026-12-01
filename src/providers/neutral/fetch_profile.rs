//! Closed applicability metadata, not a runtime proof or authentication token.
//! Actual conditional claims require the matching verified build and F-A1..F-A6.
mod sources;
use super::abi::{Delivery, Trust};
use crate::{
    Diagnostic,
    artifacts::{Artifacts, BundleEntry, BundleManifest, digest},
    check::Checked,
    providers::{Transport, host::HostAdapter},
    web::profile::Profile,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const FILE: &str = "fetch-mediation.profile.json";
const SCOPE: &str = "pn2.embed.ses.confined.fetch.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    ApplicableConditional,
    Ineligible,
    Incomplete,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    StaticExecution,
    TrustedProvider,
    UnmappedHost,
    LegacyTransport,
    SourceInventory,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Execution {
    EmbedSes,
    Static,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub binding_sha256: String,
    pub source_sha256: Option<String>,
    pub implementation_sha256: String,
    pub delivery: Delivery,
    pub trust: Trust,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub schema_version: u32,
    pub scope: String,
    pub status: Status,
    pub reasons: BTreeSet<Reason>,
    pub execution: Execution,
    pub profile: Profile,
    pub approval_sha256: String,
    pub providers: BTreeMap<String, Provider>,
    pub compiler_sources: BTreeMap<String, String>,
    /// Every emitted entry other than this self-referential report. The outer
    /// bundle manifest hashes this report too; neither manifest authenticates it.
    pub bundle: Vec<BundleEntry>,
    pub assumptions: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pins {
    schema_version: u32,
    normalization: String,
    sources: BTreeMap<String, String>,
}

fn hashes() -> BTreeMap<String, String> {
    sources::SOURCES
        .iter()
        .map(|(name, bytes)| {
            let hash = std::str::from_utf8(bytes)
                .ok()
                .map(|s| digest(s.replace("\r\n", "\n").as_bytes()));
            ((*name).into(), hash.unwrap_or_default())
        })
        .collect()
}
fn pinned(actual: &BTreeMap<String, String>, raw: &str) -> bool {
    let Ok(pins) = serde_json::from_str::<Pins>(raw) else {
        return false;
    };
    pins.schema_version == 1
        && pins.normalization == "utf8-crlf-to-lf"
        && !actual.is_empty()
        && pins.sources == *actual
        && actual
            .values()
            .all(|s| crate::boundary::admission::digest(s))
}

/// Closed host registry classification. Adding an adapter requires deciding
/// whether it can cause native Fetch API calls in the selected emitted profile.
fn host_fetch_free(adapter: HostAdapter) -> bool {
    match adapter {
        HostAdapter::SessionInfo | HostAdapter::SessionEnd => false,
        HostAdapter::DocumentEditor
        | HostAdapter::EditorCommand
        | HostAdapter::EditorState
        | HostAdapter::DocumentReader
        | HostAdapter::DocumentReaderV2
        | HostAdapter::DocumentParse
        | HostAdapter::DocumentExport
        | HostAdapter::ClipboardWrite
        | HostAdapter::PrintPage
        | HostAdapter::Focus
        | HostAdapter::ScrollTo
        | HostAdapter::Shortcut
        | HostAdapter::Visibility
        | HostAdapter::RelativeClock
        | HostAdapter::NavigationGuard
        | HostAdapter::ExternalOpen
        | HostAdapter::PreferenceRead
        | HostAdapter::PreferenceWrite
        | HostAdapter::TimerOnce
        | HostAdapter::TimerCountdown
        | HostAdapter::HistoryWatch
        | HostAdapter::HistoryPush
        | HostAdapter::HistoryReplace
        | HostAdapter::CanvasPoints => true,
    }
}

pub(crate) fn emit(
    checked: &Checked<'_>,
    static_execution: bool,
    artifacts: &mut Artifacts,
) -> Result<(), Diagnostic> {
    let approved = checked.neutral.as_ref().expect("provider checked boundary");
    let mut reasons = BTreeSet::new();
    if static_execution {
        reasons.insert(Reason::StaticExecution);
    }
    let mut providers = BTreeMap::new();
    for (id, binding) in &approved.bindings {
        let manifest = binding.manifest();
        if manifest.trust != Trust::ConfinedAdapter {
            reasons.insert(Reason::TrustedProvider);
        }
        providers.insert(
            id.clone(),
            Provider {
                binding_sha256: binding.digest().into(),
                source_sha256: manifest.source_digest.clone(),
                implementation_sha256: manifest.implementation_digest.clone(),
                delivery: manifest.delivery,
                trust: manifest.trust,
            },
        );
    }
    for binding in checked.deployment.operations.values() {
        match binding.transport {
            Transport::Neutral => (),
            Transport::Host => {
                if !binding
                    .adapter
                    .as_deref()
                    .and_then(HostAdapter::parse)
                    .is_some_and(host_fetch_free)
                {
                    reasons.insert(Reason::UnmappedHost);
                }
            }
            Transport::Wire | Transport::Json | Transport::Ndjson => {
                reasons.insert(Reason::LegacyTransport);
            }
        }
    }
    let compiler_sources = hashes();
    if !pinned(
        &compiler_sources,
        include_str!("../../../verification/actor-fetch/runtime-sources.json"),
    ) {
        reasons.insert(Reason::SourceInventory);
    }
    let status = if reasons.is_empty() {
        Status::ApplicableConditional
    } else if reasons.iter().all(|r| *r == Reason::SourceInventory) {
        Status::Incomplete
    } else {
        Status::Ineligible
    };
    let report = Report {
        schema_version: 1,
        scope: SCOPE.into(),
        status,
        reasons,
        execution: if static_execution {
            Execution::Static
        } else {
            Execution::EmbedSes
        },
        profile: checked.features.profile,
        approval_sha256: approved.approval_digest.clone(),
        providers,
        compiler_sources,
        bundle: artifacts.manifest()?.entries,
        assumptions: (1..=6).map(|i| format!("F-A{i}")).collect(),
    };
    artifacts.files.insert(
        FILE.into(),
        serde_json::to_string_pretty(&report).expect("closed report"),
    );
    Ok(())
}

impl Report {
    /// Strict maintainer evidence reader. This is structural validation, not
    /// proof of the emitter, source inventory completeness or host authenticity.
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        if raw.len() > crate::limits::profile_evidence_bytes() {
            return Err("profile evidence budget");
        }
        let tree = super::parse_tree(
            raw,
            crate::limits::profile_evidence_nodes(),
            crate::limits::profile_evidence_items(),
        )
        .map_err(|_| "closed profile tree")?;
        let value: Self = serde_json::from_value(tree).map_err(|_| "closed profile schema")?;
        if value.schema_version != 1
            || value.scope != SCOPE
            || value.assumptions != (1..=6).map(|i| format!("F-A{i}")).collect::<Vec<_>>()
            || !crate::boundary::admission::digest(&value.approval_sha256)
            || value.compiler_sources.is_empty()
            || value
                .compiler_sources
                .values()
                .any(|s| !crate::boundary::admission::digest(s))
        {
            return Err("unknown/incomplete profile identity");
        }
        BundleManifest {
            schema: crate::artifacts::BUNDLE_SCHEMA,
            entries: value.bundle.clone(),
        }
        .validate()
        .map_err(|_| "invalid bundle identity")?;
        if value.bundle.iter().any(|e| e.path == FILE) {
            return Err("self-referential bundle identity");
        }
        let structural = if value.reasons.is_empty() {
            Status::ApplicableConditional
        } else if value.reasons.iter().all(|r| *r == Reason::SourceInventory) {
            Status::Incomplete
        } else {
            Status::Ineligible
        };
        if value.status != structural
            || value.execution == Execution::Static
                && !value.reasons.contains(&Reason::StaticExecution)
            || value
                .providers
                .values()
                .any(|p| p.trust == Trust::TrustedHost)
                && !value.reasons.contains(&Reason::TrustedProvider)
            || value.providers.values().any(|p| {
                !crate::boundary::admission::digest(&p.binding_sha256)
                    || !crate::boundary::admission::digest(&p.implementation_sha256)
                    || p.source_sha256
                        .as_ref()
                        .is_some_and(|s| !crate::boundary::admission::digest(s))
                    || p.trust == Trust::ConfinedAdapter && p.source_sha256.is_none()
            })
        {
            return Err("inconsistent profile status");
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compiler_source_inventory_is_complete_and_current() {
        fn walk(root: &std::path::Path, directory: &str, paths: &mut BTreeSet<String>) {
            for entry in std::fs::read_dir(root.join(directory)).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let relative = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if path.is_dir() {
                    walk(root, &relative, paths);
                } else if path.extension().is_some_and(|v| v == "rs") {
                    paths.insert(relative);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut paths = BTreeSet::new();
        for directory in [
            "src",
            "crates/flow-kernel-checked/src",
            "crates/fetch-boundary-checked/src",
        ] {
            walk(root, directory, &mut paths);
        }
        paths.extend(
            [
                "Cargo.toml",
                "Cargo.lock",
                "rust-toolchain.toml",
                "crates/flow-kernel-checked/Cargo.toml",
                "crates/flow-kernel-checked/Cargo.lock",
                "crates/fetch-boundary-checked/Cargo.toml",
                "crates/fetch-boundary-checked/Cargo.lock",
                "vendor/ses-2.3.0.umd.min.js",
                "vendor/SES-LICENSE",
            ]
            .map(str::to_owned),
        );
        let actual = hashes();
        assert_eq!(paths, actual.keys().cloned().collect());
        assert_eq!(
            actual.len(),
            sources::SOURCES.len(),
            "no duplicate inventory entries"
        );
        assert!(
            pinned(
                &actual,
                include_str!("../../../verification/actor-fetch/runtime-sources.json")
            ),
            "source changed: regenerate candidate pins and review the effect inventory"
        );
    }
    #[test]
    fn pin_changes_unknown_versions_and_empty_inventories_fail_closed() {
        let actual = BTreeMap::from([("src/a.rs".into(), "a".repeat(64))]);
        let valid = serde_json::json!({"schema_version":1,"normalization":"utf8-crlf-to-lf","sources":actual});
        assert!(pinned(&actual, &valid.to_string()));
        let mut changed = valid.clone();
        changed["schema_version"] = 2.into();
        assert!(!pinned(&actual, &changed.to_string()));
        changed = valid.clone();
        changed["sources"]["src/a.rs"] = "b".repeat(64).into();
        assert!(!pinned(&actual, &changed.to_string()));
        assert!(!pinned(&BTreeMap::new(), "{}"));
    }
}
