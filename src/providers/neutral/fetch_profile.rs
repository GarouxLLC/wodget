//! Closed applicability metadata, not a runtime proof or authentication token.
//! Actual conditional claims require the matching verified build and F-A1..F-A6.
mod sources;
use super::{
    abi::{Delivery, Trust},
    admission::ProviderChecked,
};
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
pub const SCOPE_SES: &str = "pn2.embed.ses.confined.fetch.v1";
pub const SCOPE_WASM: &str = "pn3.embed.wasm.confined.v1";
pub const SES_ASSUMPTIONS: &[&str] = &["F-A1", "F-A2", "F-A3", "F-A4", "F-A5", "F-A6"];
pub const WASM_ASSUMPTIONS: &[&str] = &["W-A1", "W-A2", "W-A3", "W-A4", "W-A5"];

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
    IncompatibleTrust,
    UnmappedHost,
    LegacyTransport,
    SourceInventory,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Execution {
    EmbedSes,
    Static,
    WasmEmbed,
    WasmStandalone,
}

impl Execution {
    /// Returns true if this execution mode runs actors in WebAssembly (zero SES).
    pub const fn is_wasm(self) -> bool {
        matches!(self, Self::WasmEmbed | Self::WasmStandalone)
    }

    /// Returns the closed profile scope identifier for this execution mode.
    pub const fn scope(self) -> &'static str {
        if self.is_wasm() {
            SCOPE_WASM
        } else {
            SCOPE_SES
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub binding_sha256: String,
    pub source_sha256: Option<String>,
    pub implementation_sha256: String,
    pub delivery: Delivery,
    pub trust: Trust,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_imports: Vec<String>,
}

/// Closed applicability summary for first-class WebAssembly bundles
/// (`pn3.embed.wasm.confined.v1`). Pure deterministic classification — not a
/// runtime proof or host authentication token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WasmClassification {
    pub scope: String,
    pub execution: Execution,
    pub status: Status,
    pub reasons: BTreeSet<Reason>,
    pub ses_required: bool,
    pub isolation_mechanism: String,
    pub broker: String,
    pub assumptions: Vec<String>,
    pub claim_summary: String,
}

/// Closed applicability summary for SES/Web bundles
/// (`pn2.embed.ses.confined.fetch.v1`). Pure deterministic classification — not
/// a runtime proof or host authentication token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SesClassification {
    pub scope: String,
    pub execution: Execution,
    pub status: Status,
    pub reasons: BTreeSet<Reason>,
    pub ses_required: bool,
    pub provider_admission_available: bool,
    pub assumptions: Vec<String>,
    pub claim_summary: String,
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
        | HostAdapter::ClipboardWrite
        | HostAdapter::PrintPage
        | HostAdapter::Focus
        | HostAdapter::ScrollTo
        | HostAdapter::Shortcut
        | HostAdapter::DocumentPreview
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
        | HostAdapter::CanvasPoints
        | HostAdapter::CanvasBoard
        | HostAdapter::ForceGraph
        | HostAdapter::TileMap => true,
    }
}

/// Pure closed applicability classification for the first-class WebAssembly
/// target (`pn3.embed.wasm.confined.v1`).
///
/// - Exclusively `Trust::ConfinedWasm` capabilities (or zero external PN
///   providers) with fetch-free host adapters and no legacy transports ->
///   `Status::ApplicableConditional` (zero SES required; isolation via WASM
///   linear memory + import-table check; `O(1)` verified `fetch_broker_wasm.wasm`;
///   conditional on `W-A1..W-A5`).
/// - Mixed `Trust::ConfinedWasm` + `Trust::TrustedHost` (injected JS
///   capabilities) -> `Status::Ineligible` with `Reason::TrustedProvider`
///   (honest claim hygiene: actor is isolated in WASM, injected JS capabilities
///   are host-trusted).
/// - Any `Trust::ConfinedAdapter` (SES JS adapter) -> `Status::Ineligible` with
///   `Reason::IncompatibleTrust`.
pub fn classify_wasm_trusts<'a>(
    execution: Execution,
    providers: impl IntoIterator<Item = Trust>,
    host_adapters: impl IntoIterator<Item = Option<&'a str>>,
    has_legacy_transport: bool,
) -> Result<WasmClassification, &'static str> {
    if !execution.is_wasm() {
        return Err("wasm classification requires WasmEmbed or WasmStandalone execution");
    }
    let mut reasons = BTreeSet::new();
    for trust in providers {
        match trust {
            Trust::ConfinedWasm => (),
            Trust::TrustedHost => {
                reasons.insert(Reason::TrustedProvider);
            }
            Trust::ConfinedAdapter => {
                reasons.insert(Reason::IncompatibleTrust);
            }
        }
    }
    for adapter in host_adapters {
        if !adapter
            .and_then(HostAdapter::parse)
            .is_some_and(host_fetch_free)
        {
            reasons.insert(Reason::UnmappedHost);
        }
    }
    if has_legacy_transport {
        reasons.insert(Reason::LegacyTransport);
    }
    let status = if reasons.is_empty() {
        Status::ApplicableConditional
    } else {
        Status::Ineligible
    };
    let claim_summary = if status == Status::ApplicableConditional {
        "Actor and all capabilities confined in WebAssembly linear memory with import-table checks and O(1) verified fetch_broker_wasm.wasm; zero SES required; conditional on W-A1..W-A5."
    } else if reasons.contains(&Reason::TrustedProvider) {
        "Ineligible for unconditional fetch-impossibility: actor is isolated in WebAssembly, but one or more injected capabilities are host-trusted (trusted_host)."
    } else {
        "Ineligible for pn3.embed.wasm.confined.v1 due to excluded provider trust, host adapter, or legacy transport."
    };
    Ok(WasmClassification {
        scope: SCOPE_WASM.into(),
        execution,
        status,
        reasons,
        ses_required: false,
        isolation_mechanism: "wasm_linear_memory_and_import_table_check".into(),
        broker: "fetch_broker_wasm.wasm".into(),
        assumptions: WASM_ASSUMPTIONS.iter().map(|s| (*s).to_owned()).collect(),
        claim_summary: claim_summary.into(),
    })
}

/// Pure closed WASM applicability classification for an admitted
/// [`ProviderChecked`] program.
pub fn classify_wasm_checked(
    checked: &ProviderChecked<'_>,
    execution: Execution,
) -> Result<WasmClassification, &'static str> {
    let core = &checked.checked;
    let approved = core.neutral.as_ref().expect("provider checked boundary");
    let mut host_adapters = Vec::new();
    let mut has_legacy_transport = false;
    for binding in core.deployment.operations.values() {
        match binding.transport {
            Transport::Neutral => (),
            Transport::Host => host_adapters.push(binding.adapter.as_deref()),
            Transport::Wire | Transport::Json | Transport::Ndjson => {
                has_legacy_transport = true;
            }
        }
    }
    classify_wasm_trusts(
        execution,
        approved.bindings.values().map(|b| b.manifest().trust),
        host_adapters,
        has_legacy_transport,
    )
}

/// Builds a closed `fetch-mediation.profile.json` [`Report`] for a first-class
/// WebAssembly bundle (`Execution::WasmEmbed` or `Execution::WasmStandalone`,
/// scope `pn3.embed.wasm.confined.v1`).
///
/// When `source_pins` is `None`, the built-in `verification/actor-fetch/runtime-sources.json`
/// pin document is checked.
pub fn build_wasm_report(
    checked: &ProviderChecked<'_>,
    execution: Execution,
    artifacts: &Artifacts,
    source_pins: Option<&str>,
) -> Result<Report, Diagnostic> {
    if !execution.is_wasm() {
        return Err(Diagnostic::new(
            "PN_PROFILE",
            "WASM fetch profile requires WasmEmbed or WasmStandalone execution",
            0,
            0,
        ));
    }
    let core = &checked.checked;
    let approved = core.neutral.as_ref().expect("provider checked boundary");
    let classification = classify_wasm_checked(checked, execution)
        .map_err(|msg| Diagnostic::new("PN_PROFILE", msg, 0, 0))?;
    let mut reasons = classification.reasons;
    let mut providers = BTreeMap::new();
    for (id, binding) in &approved.bindings {
        let manifest = binding.manifest();
        providers.insert(
            id.clone(),
            Provider {
                binding_sha256: binding.digest().into(),
                source_sha256: manifest.source_digest.clone(),
                implementation_sha256: manifest.implementation_digest.clone(),
                delivery: manifest.delivery,
                trust: manifest.trust,
                allowed_imports: manifest.allowed_imports.clone(),
            },
        );
    }
    let compiler_sources = hashes();
    let pins_raw = source_pins.unwrap_or(include_str!(
        "../../../verification/actor-fetch/runtime-sources.json"
    ));
    if !pinned(&compiler_sources, pins_raw) {
        reasons.insert(Reason::SourceInventory);
    }
    let status = if reasons.is_empty() {
        Status::ApplicableConditional
    } else if reasons.iter().all(|r| *r == Reason::SourceInventory) {
        Status::Incomplete
    } else {
        Status::Ineligible
    };
    let bundle = artifacts
        .manifest()?
        .entries
        .into_iter()
        .filter(|entry| entry.path != FILE)
        .collect();
    Ok(Report {
        schema_version: 1,
        scope: SCOPE_WASM.into(),
        status,
        reasons,
        execution,
        profile: core.features.profile,
        approval_sha256: approved.approval_digest.clone(),
        providers,
        compiler_sources,
        bundle,
        assumptions: WASM_ASSUMPTIONS.iter().map(|s| (*s).to_owned()).collect(),
    })
}

/// Emits `fetch-mediation.profile.json` into `artifacts` for a first-class
/// WebAssembly bundle (`pn3.embed.wasm.confined.v1`) and returns the report.
pub fn emit_wasm(
    checked: &ProviderChecked<'_>,
    execution: Execution,
    artifacts: &mut Artifacts,
) -> Result<Report, Diagnostic> {
    let report = build_wasm_report(checked, execution, artifacts, None)?;
    artifacts.files.insert(
        FILE.into(),
        serde_json::to_string_pretty(&report).expect("closed report"),
    );
    Ok(report)
}

/// Pure closed applicability classification for the SES/Web target
/// (`pn2.embed.ses.confined.fetch.v1`).
///
/// - When `providers` is `Some(iter)`, every admitted provider trust is checked
///   (`ConfinedAdapter` is eligible; `TrustedHost` -> `Reason::TrustedProvider`;
///   `ConfinedWasm` -> `Reason::IncompatibleTrust`).
/// - When `providers` is `None`, independent provider-neutral admission
///   evidence is unavailable: disqualifying reasons (`StaticExecution`,
///   `UnmappedHost`, `LegacyTransport`) still yield `Status::Ineligible`, and
///   otherwise the status is `Status::Incomplete` (never falsely claiming
///   `Status::ApplicableConditional`).
pub fn classify_ses_inputs<'a>(
    static_execution: bool,
    providers: Option<impl IntoIterator<Item = Trust>>,
    host_adapters: impl IntoIterator<Item = Option<&'a str>>,
    has_legacy_transport: bool,
    source_inventory_valid: bool,
) -> SesClassification {
    let execution = if static_execution {
        Execution::Static
    } else {
        Execution::EmbedSes
    };
    let mut reasons = BTreeSet::new();
    if static_execution {
        reasons.insert(Reason::StaticExecution);
    }
    let provider_admission_available = match providers {
        Some(trusts) => {
            for trust in trusts {
                match trust {
                    Trust::ConfinedAdapter => (),
                    Trust::TrustedHost => {
                        reasons.insert(Reason::TrustedProvider);
                    }
                    Trust::ConfinedWasm => {
                        reasons.insert(Reason::IncompatibleTrust);
                    }
                }
            }
            true
        }
        None => false,
    };
    for adapter in host_adapters {
        if !adapter
            .and_then(HostAdapter::parse)
            .is_some_and(host_fetch_free)
        {
            reasons.insert(Reason::UnmappedHost);
        }
    }
    if has_legacy_transport {
        reasons.insert(Reason::LegacyTransport);
    }
    if !source_inventory_valid {
        reasons.insert(Reason::SourceInventory);
    }

    let has_disqualifying = reasons.iter().any(|r| *r != Reason::SourceInventory);
    let status = if has_disqualifying {
        Status::Ineligible
    } else if !provider_admission_available || !reasons.is_empty() {
        Status::Incomplete
    } else {
        Status::ApplicableConditional
    };

    let claim_summary = match status {
        Status::ApplicableConditional => {
            "Web SES bundle with confined adapters, fetch-free host adapters, no legacy transports, and verified source-pin inventory; conditional on F-A1..F-A6."
        }
        Status::Incomplete => {
            if !provider_admission_available && reasons.contains(&Reason::SourceInventory) {
                "Incomplete for pn2.embed.ses.confined.fetch.v1: provider-neutral admission evidence is required to establish conditional fetch-profile applicability, and compiler/runtime source-pin inventory is stale or unverified."
            } else if !provider_admission_available {
                "Incomplete for pn2.embed.ses.confined.fetch.v1: provider-neutral admission evidence is required to establish conditional fetch-profile applicability."
            } else {
                "Incomplete for pn2.embed.ses.confined.fetch.v1: compiler/runtime source-pin inventory is stale or unverified."
            }
        }
        Status::Ineligible => {
            if reasons.contains(&Reason::StaticExecution) {
                "Ineligible for pn2.embed.ses.confined.fetch.v1: static execution mode does not run under SES confinement."
            } else if reasons.contains(&Reason::TrustedProvider) {
                "Ineligible for pn2.embed.ses.confined.fetch.v1: one or more admitted providers are host-trusted (trusted_host)."
            } else if reasons.contains(&Reason::IncompatibleTrust) {
                "Ineligible for pn2.embed.ses.confined.fetch.v1: one or more admitted providers use incompatible trust (confined_wasm) for SES execution."
            } else {
                "Ineligible for pn2.embed.ses.confined.fetch.v1 due to excluded provider trust, unmapped host adapter, or legacy transport."
            }
        }
    };

    SesClassification {
        scope: SCOPE_SES.into(),
        execution,
        status,
        reasons,
        ses_required: !static_execution,
        provider_admission_available,
        assumptions: SES_ASSUMPTIONS.iter().map(|s| (*s).to_owned()).collect(),
        claim_summary: claim_summary.into(),
    }
}

fn classify_ses_checked_with_sources(
    checked: &Checked<'_>,
    static_execution: bool,
    compiler_sources: &BTreeMap<String, String>,
    source_pins: Option<&str>,
) -> SesClassification {
    let providers: Option<Vec<Trust>> = checked.neutral.as_ref().map(|approved| {
        approved
            .bindings
            .values()
            .map(|b| b.manifest().trust)
            .collect()
    });
    let mut host_adapters = Vec::new();
    let mut has_legacy_transport = false;
    for binding in checked.deployment.operations.values() {
        match binding.transport {
            Transport::Neutral => (),
            Transport::Host => host_adapters.push(binding.adapter.as_deref()),
            Transport::Wire | Transport::Json | Transport::Ndjson => {
                has_legacy_transport = true;
            }
        }
    }
    let pins_raw = source_pins.unwrap_or(include_str!(
        "../../../verification/actor-fetch/runtime-sources.json"
    ));
    let source_inventory_valid = pinned(compiler_sources, pins_raw);
    classify_ses_inputs(
        static_execution,
        providers,
        host_adapters,
        has_legacy_transport,
        source_inventory_valid,
    )
}

/// Pure closed SES/Web applicability classification for a [`Checked`] program.
///
/// When `source_pins` is `None`, the built-in
/// `verification/actor-fetch/runtime-sources.json` pin document is checked.
/// When `checked.neutral` is `None`, provider-neutral admission evidence is
/// marked unavailable so the status is never falsely promoted to
/// `Status::ApplicableConditional`.
pub fn classify_ses_checked(
    checked: &Checked<'_>,
    static_execution: bool,
    source_pins: Option<&str>,
) -> SesClassification {
    let compiler_sources = hashes();
    classify_ses_checked_with_sources(checked, static_execution, &compiler_sources, source_pins)
}

/// Builds a closed `fetch-mediation.profile.json` [`Report`] for an SES/Web
/// bundle (`Execution::EmbedSes` or `Execution::Static`, scope
/// `pn2.embed.ses.confined.fetch.v1`).
///
/// When `source_pins` is `None`, the built-in
/// `verification/actor-fetch/runtime-sources.json` pin document is checked.
pub fn build_ses_report(
    checked: &ProviderChecked<'_>,
    static_execution: bool,
    artifacts: &Artifacts,
    source_pins: Option<&str>,
) -> Result<Report, Diagnostic> {
    build_ses_report_checked(&checked.checked, static_execution, artifacts, source_pins)
}

fn build_ses_report_checked(
    checked: &Checked<'_>,
    static_execution: bool,
    artifacts: &Artifacts,
    source_pins: Option<&str>,
) -> Result<Report, Diagnostic> {
    let approved = checked.neutral.as_ref().expect("provider checked boundary");
    let compiler_sources = hashes();
    let classification = classify_ses_checked_with_sources(
        checked,
        static_execution,
        &compiler_sources,
        source_pins,
    );
    let mut providers = BTreeMap::new();
    for (id, binding) in &approved.bindings {
        let manifest = binding.manifest();
        providers.insert(
            id.clone(),
            Provider {
                binding_sha256: binding.digest().into(),
                source_sha256: manifest.source_digest.clone(),
                implementation_sha256: manifest.implementation_digest.clone(),
                delivery: manifest.delivery,
                trust: manifest.trust,
                allowed_imports: manifest.allowed_imports.clone(),
            },
        );
    }
    let bundle = artifacts
        .manifest()?
        .entries
        .into_iter()
        .filter(|entry| entry.path != FILE)
        .collect();
    Ok(Report {
        schema_version: 1,
        scope: classification.scope,
        status: classification.status,
        reasons: classification.reasons,
        execution: classification.execution,
        profile: checked.features.profile,
        approval_sha256: approved.approval_digest.clone(),
        providers,
        compiler_sources,
        bundle,
        assumptions: classification.assumptions,
    })
}

pub(crate) fn emit(
    checked: &Checked<'_>,
    static_execution: bool,
    artifacts: &mut Artifacts,
) -> Result<(), Diagnostic> {
    let report = build_ses_report_checked(checked, static_execution, artifacts, None)?;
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
        let expected_scope = value.execution.scope();
        let expected_assumptions: Vec<String> = if value.execution.is_wasm() {
            WASM_ASSUMPTIONS.iter().map(|s| (*s).to_owned()).collect()
        } else {
            SES_ASSUMPTIONS.iter().map(|s| (*s).to_owned()).collect()
        };
        if value.schema_version != 1
            || value.scope != expected_scope
            || value.assumptions != expected_assumptions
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
        let has_trusted = value
            .providers
            .values()
            .any(|p| p.trust == Trust::TrustedHost);
        let has_incompatible = if value.execution.is_wasm() {
            value
                .providers
                .values()
                .any(|p| p.trust == Trust::ConfinedAdapter)
        } else {
            value
                .providers
                .values()
                .any(|p| p.trust == Trust::ConfinedWasm)
        };
        let invalid_provider = value.providers.values().any(|p| {
            let mut seen_imports = BTreeSet::new();
            !crate::boundary::admission::digest(&p.binding_sha256)
                || !crate::boundary::admission::digest(&p.implementation_sha256)
                || p.source_sha256
                    .as_ref()
                    .is_some_and(|s| !crate::boundary::admission::digest(s))
                || (p.trust.requires_source_digest() && p.source_sha256.is_none())
                || (!p.trust.is_confined_wasm() && !p.allowed_imports.is_empty())
                || p.allowed_imports.len() > crate::limits::provider_declarations()
                || p.allowed_imports.iter().any(|imp| {
                    !super::binding::wasm_import_identifier(imp)
                        || !seen_imports.insert(imp.as_str())
                })
        });
        if value.status != structural
            || (value.execution == Execution::Static
                && !value.reasons.contains(&Reason::StaticExecution))
            || (has_trusted && !value.reasons.contains(&Reason::TrustedProvider))
            || (has_incompatible && !value.reasons.contains(&Reason::IncompatibleTrust))
            || invalid_provider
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
                } else if path.extension().is_some_and(|v| v == "rs")
                    || relative.starts_with("src/backends/wasm/dom_shell/assets/")
                    || relative.starts_with("crates/wodget-ssr/src/shell/")
                {
                    paths.insert(relative);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut paths = BTreeSet::new();
        for directory in [
            "crates/flow-kernel-checked/src",
            "crates/fetch-boundary-checked/src",
            "crates/actor-broker-checked/src",
            "crates/actor-wasm-runtime/src",
            "crates/fetch-broker-wasm/src",
            "crates/gateway-capability-wasm/src",
            "crates/wodget-dom-vocab/src",
            "crates/wodget-ssr/src",
            "src/providers/neutral",
            "src/boundary",
            "src/backends/wasm",
            "src/runtime",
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
                "crates/actor-broker-checked/Cargo.toml",
                "crates/actor-broker-checked/Cargo.lock",
                "crates/actor-wasm-runtime/Cargo.toml",
                "crates/actor-wasm-runtime/Cargo.lock",
                "crates/fetch-broker-wasm/Cargo.toml",
                "crates/fetch-broker-wasm/Cargo.lock",
                "crates/gateway-capability-wasm/Cargo.toml",
                "crates/gateway-capability-wasm/Cargo.lock",
                "crates/wodget-dom-vocab/Cargo.toml",
                "crates/wodget-dom-vocab/Cargo.lock",
                "crates/wodget-ssr/Cargo.toml",
                "crates/wodget-ssr/Cargo.lock",
                "vendor/ses-2.3.0.umd.min.js",
                "vendor/SES-LICENSE",
                "src/backends/web/mod.rs",
                "src/backends/web/embed.rs",
                "src/backends/web/javascript.rs",
                "src/backends/web/formatting.rs",
                "src/backends/web/formatting.js",
                "src/backends/web/bootstrap.rs",
                "src/backends/web/dom.rs",
                "src/backends/web/patch.rs",
                "src/backends/web/patch.mjs",
                "src/backends/web/move_child.mjs",
                "src/backends/web/page.html",
                "src/backends/web/host.rs",
                "src/backends/web/host_adapters.rs",
                "crates/document-preview/lib.rs",
                "src/backends/web/document_preview.rs",
                "src/backends/web/preview.mjs",
                "src/backends/web/navigation_service.mjs",
                "src/backends/web/session_service.mjs",
                "src/backends/web/preview_web.mjs",
                "src/backends/web/preview_vm.mjs",
                "src/backends/web/services.rs",
                "src/backends/web/html.rs",
                "src/backends/web/default-document-attributes.html",
                "src/backends/web/document-attributes.html",
                "src/language/document.rs",
                "src/backends/web/navigation.rs",
                "src/backends/web/navigation_runtime.rs",
                "src/backends/web/static_execution.rs",
                "src/providers/mod.rs",
                "src/providers/host.rs",
                "src/providers/wire.rs",
                "src/limits.rs",
                "src/language/check.rs",
                "src/language/authority.rs",
                "src/language/stdlib.rs",
                "src/values/functional.js",
                "src/source_files.rs",
                "src/server.rs",
                "src/main.rs",
                "src/flow_contract/verified_bridge.rs",
                "src/flow_contract/kernel.rs",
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
            !actual.contains_key("src/language/parser.rs"),
            "unrelated compiler sources must stay outside the scoped confinement pin inventory"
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

    #[test]
    fn wasm_runtime_crates_are_pinned_and_tampering_marks_profile_incomplete() {
        const REQUIRED_WASM_SOURCES: &[&str] = &[
            "crates/actor-broker-checked/src/lib.rs",
            "crates/fetch-broker-wasm/src/wire.rs",
            "crates/actor-wasm-runtime/src/vm.rs",
            "crates/gateway-capability-wasm/src/engine.rs",
        ];
        let actual = hashes();
        for path in REQUIRED_WASM_SOURCES {
            let digest = actual
                .get(*path)
                .unwrap_or_else(|| panic!("missing WASM runtime source pin: {path}"));
            assert!(
                crate::boundary::admission::digest(digest),
                "invalid digest for {path}"
            );
        }

        let probe_src = "app \"pin\" { layout main; actor main { view { <p></p> } } }";
        let probe_policy = crate::check::Policy::from_json(
            r#"{"schema_version":3,"data":{},"capabilities":{},"records":{},"providers":{},"operations":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap();
        let program = crate::parser::parse(probe_src).unwrap();
        let inputs = crate::providers::neutral::admission::Inputs::validate(
            crate::providers::neutral::admission::Package {
                schema_version: 1,
                contracts: BTreeMap::new(),
                bindings: BTreeMap::new(),
            },
        )
        .unwrap();
        let approval = crate::providers::neutral::admission::parse_policy(
            r#"{"schema_version":2,"actors":{},"bindings":{}}"#,
        )
        .unwrap();
        let checked = crate::providers::neutral::admission::check(
            &program,
            &probe_policy,
            Profile::Uix1,
            &inputs,
            &approval,
        )
        .unwrap();
        let artifacts = Artifacts {
            limits: crate::limits::CompilerLimits::default(),
            files: BTreeMap::new(),
            binary_files: BTreeMap::new(),
            warnings: Vec::new(),
        };

        let baseline = build_wasm_report(&checked, Execution::WasmEmbed, &artifacts, None).unwrap();
        assert_eq!(baseline.status, Status::ApplicableConditional);
        assert!(baseline.reasons.is_empty());
        for path in REQUIRED_WASM_SOURCES {
            assert!(
                baseline.compiler_sources.contains_key(*path),
                "report missing WASM runtime source: {path}"
            );
        }

        let pins_json: serde_json::Value = serde_json::from_str(include_str!(
            "../../../verification/actor-fetch/runtime-sources.json"
        ))
        .unwrap();
        for path in REQUIRED_WASM_SOURCES {
            assert!(
                pins_json["sources"].get(*path).is_some(),
                "runtime-sources.json missing WASM runtime source: {path}"
            );

            let mut tampered = pins_json.clone();
            let original = tampered["sources"][*path].as_str().unwrap();
            let flipped = if let Some(rest) = original.strip_prefix('0') {
                format!("1{rest}")
            } else {
                format!("0{}", &original[1..])
            };
            tampered["sources"][*path] = serde_json::Value::String(flipped);
            let report = build_wasm_report(
                &checked,
                Execution::WasmEmbed,
                &artifacts,
                Some(&tampered.to_string()),
            )
            .unwrap();
            assert_eq!(report.status, Status::Incomplete, "tampered {path}");
            assert_eq!(
                report.reasons,
                BTreeSet::from([Reason::SourceInventory]),
                "tampered {path}"
            );

            let mut omitted = pins_json.clone();
            omitted["sources"].as_object_mut().unwrap().remove(*path);
            let report = build_wasm_report(
                &checked,
                Execution::WasmEmbed,
                &artifacts,
                Some(&omitted.to_string()),
            )
            .unwrap();
            assert_eq!(report.status, Status::Incomplete, "omitted {path}");
            assert_eq!(
                report.reasons,
                BTreeSet::from([Reason::SourceInventory]),
                "omitted {path}"
            );
        }
    }

    #[test]
    fn classify_ses_inputs_covers_all_canonical_states_and_missing_admission() {
        let expected_assumptions: Vec<String> =
            SES_ASSUMPTIONS.iter().map(|s| (*s).to_owned()).collect();

        // 1. Eligible: ConfinedAdapter + fetch-free host + no legacy + valid pins.
        let ok = classify_ses_inputs(
            false,
            Some([Trust::ConfinedAdapter]),
            [Some("focus"), Some("clipboard_write")],
            false,
            true,
        );
        assert_eq!(ok.scope, SCOPE_SES);
        assert_eq!(ok.execution, Execution::EmbedSes);
        assert_eq!(ok.status, Status::ApplicableConditional);
        assert!(ok.reasons.is_empty());
        assert!(ok.ses_required);
        assert!(ok.provider_admission_available);
        assert_eq!(ok.assumptions, expected_assumptions);

        // 2. TrustedHost -> Ineligible + TrustedProvider.
        let trusted = classify_ses_inputs(
            false,
            Some([Trust::ConfinedAdapter, Trust::TrustedHost]),
            std::iter::empty::<Option<&str>>(),
            false,
            true,
        );
        assert_eq!(trusted.status, Status::Ineligible);
        assert_eq!(trusted.reasons, BTreeSet::from([Reason::TrustedProvider]));

        // 3. ConfinedWasm under SES -> Ineligible + IncompatibleTrust.
        let wasm_in_ses = classify_ses_inputs(
            false,
            Some([Trust::ConfinedWasm]),
            std::iter::empty::<Option<&str>>(),
            false,
            true,
        );
        assert_eq!(wasm_in_ses.status, Status::Ineligible);
        assert_eq!(
            wasm_in_ses.reasons,
            BTreeSet::from([Reason::IncompatibleTrust])
        );

        // 4. UnmappedHost (session_info / session_end / unknown / None) -> Ineligible.
        for bad_host in [
            Some("session_info"),
            Some("session_end"),
            Some("bogus"),
            None,
        ] {
            let cls = classify_ses_inputs(
                false,
                Some([Trust::ConfinedAdapter]),
                [bad_host],
                false,
                true,
            );
            assert_eq!(cls.status, Status::Ineligible, "host={bad_host:?}");
            assert_eq!(
                cls.reasons,
                BTreeSet::from([Reason::UnmappedHost]),
                "host={bad_host:?}"
            );
        }

        // 5. LegacyTransport -> Ineligible.
        let legacy = classify_ses_inputs(
            false,
            Some([Trust::ConfinedAdapter]),
            std::iter::empty::<Option<&str>>(),
            true,
            true,
        );
        assert_eq!(legacy.status, Status::Ineligible);
        assert_eq!(legacy.reasons, BTreeSet::from([Reason::LegacyTransport]));

        // 6. StaticExecution -> Ineligible, ses_required == false.
        let static_exec = classify_ses_inputs(
            true,
            Some([Trust::ConfinedAdapter]),
            std::iter::empty::<Option<&str>>(),
            false,
            true,
        );
        assert_eq!(static_exec.execution, Execution::Static);
        assert_eq!(static_exec.status, Status::Ineligible);
        assert!(!static_exec.ses_required);
        assert_eq!(
            static_exec.reasons,
            BTreeSet::from([Reason::StaticExecution])
        );

        // 7. Stale source inventory alone -> Incomplete + SourceInventory.
        let stale = classify_ses_inputs(
            false,
            Some([Trust::ConfinedAdapter]),
            std::iter::empty::<Option<&str>>(),
            false,
            false,
        );
        assert_eq!(stale.status, Status::Incomplete);
        assert_eq!(stale.reasons, BTreeSet::from([Reason::SourceInventory]));

        // 8. Stale source inventory + disqualifying reason -> Ineligible with both reasons.
        let stale_and_trusted = classify_ses_inputs(
            false,
            Some([Trust::TrustedHost]),
            std::iter::empty::<Option<&str>>(),
            false,
            false,
        );
        assert_eq!(stale_and_trusted.status, Status::Ineligible);
        assert_eq!(
            stale_and_trusted.reasons,
            BTreeSet::from([Reason::TrustedProvider, Reason::SourceInventory])
        );

        // 9. Missing provider-neutral admission evidence (providers = None):
        //    never falsely ApplicableConditional!
        let unverified_clean = classify_ses_inputs(
            false,
            None::<std::iter::Empty<Trust>>,
            [Some("focus")],
            false,
            true,
        );
        assert_eq!(unverified_clean.status, Status::Incomplete);
        assert!(unverified_clean.reasons.is_empty());
        assert!(!unverified_clean.provider_admission_available);
        assert!(
            unverified_clean
                .claim_summary
                .contains("provider-neutral admission evidence")
        );

        let unverified_stale = classify_ses_inputs(
            false,
            None::<std::iter::Empty<Trust>>,
            [Some("focus")],
            false,
            false,
        );
        assert_eq!(unverified_stale.status, Status::Incomplete);
        assert_eq!(
            unverified_stale.reasons,
            BTreeSet::from([Reason::SourceInventory])
        );
        assert!(!unverified_stale.provider_admission_available);

        // Missing admission + disqualifying host/legacy/static -> Ineligible.
        let unverified_host = classify_ses_inputs(
            false,
            None::<std::iter::Empty<Trust>>,
            [Some("session_info")],
            false,
            true,
        );
        assert_eq!(unverified_host.status, Status::Ineligible);
        assert_eq!(
            unverified_host.reasons,
            BTreeSet::from([Reason::UnmappedHost])
        );

        let unverified_legacy = classify_ses_inputs(
            false,
            None::<std::iter::Empty<Trust>>,
            std::iter::empty::<Option<&str>>(),
            true,
            true,
        );
        assert_eq!(unverified_legacy.status, Status::Ineligible);
        assert_eq!(
            unverified_legacy.reasons,
            BTreeSet::from([Reason::LegacyTransport])
        );
    }

    #[test]
    fn classify_ses_checked_matches_build_ses_report_and_emit() {
        use crate::providers::neutral::{
            abi::{Delivery, InstanceScope, Trust},
            admission::{self, Inputs, Package},
            binding::{Configuration, Export, Manifest},
            contract::{
                self, Contract, Direction, EffectFamily, Kind, Limits, Operation, Port, Type,
            },
        };

        let matching_pins = serde_json::json!({
            "schema_version": 1,
            "normalization": "utf8-crlf-to-lf",
            "sources": hashes(),
        })
        .to_string();

        let probe_src = r#"app "ses parity" {
            layout main;
            capability echo query(text) -> text;
            actor main {
                uses echo;
                state out:text = "";
                action go() {
                    await settled res = echo("hi");
                    match(res) {
                        Returned(v) => { set out = v; }
                        Failed(e) => { set out = "err"; }
                        Cancelled => { set out = "cancel"; }
                        Unknown(r) => { set out = "unk"; }
                    }
                }
                view { <p>{out}</p> }
            }
        }"#;
        let probe_policy: crate::check::Policy = serde_json::from_value(serde_json::json!({
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "actors": { "main": { "reads": [], "uses": ["echo"] } },
            "operations": { "echo": { "kind": "query", "input": "text", "output": "text", "binding": "svc" } },
            "providers": { "svc": { "transport": "neutral", "configuration": { "binding": "local.svc", "export": "echo" } } }
        }))
        .unwrap();
        let program = crate::parser::parse(probe_src).unwrap();

        // Without provider admission (`checked.neutral == None`), classifier marks Incomplete.
        let plain_src = r#"app "plain" { layout main; actor main { view { <p></p> } } }"#;
        let plain_policy: crate::check::Policy = serde_json::from_value(serde_json::json!({
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "actors": { "main": { "reads": [], "uses": [] } },
            "operations": {},
            "providers": {}
        }))
        .unwrap();
        let plain_program = crate::parser::parse(plain_src).unwrap();
        let plain_checked =
            crate::check::check_profile(&plain_program, &plain_policy, Profile::Uix1).unwrap();
        let plain_cls = classify_ses_checked(&plain_checked, false, Some(&matching_pins));
        assert_eq!(plain_cls.status, Status::Incomplete);
        assert!(!plain_cls.provider_admission_available);
        assert!(plain_cls.reasons.is_empty());

        let hash = "a".repeat(64);
        let build_admitted = |trust: Trust| {
            use crate::boundary::admission as boundary;
            let ports = vec![
                Port {
                    id: "pn.identity".into(),
                    direction: Direction::Ingress,
                    family: EffectFamily::Identity,
                    schema: Type::Text,
                },
                Port {
                    id: "pn.completion".into(),
                    direction: Direction::Ingress,
                    family: EffectFamily::Completion,
                    schema: Type::Bool,
                },
            ];
            let c = Contract {
                schema_version: 1,
                abi: "pn2".into(),
                codec: "pn_value1".into(),
                schemas: BTreeMap::new(),
                operations: BTreeMap::from([(
                    "echo".into(),
                    Operation {
                        kind: Kind::Query,
                        input: Type::Text,
                        output: Type::Text,
                        ports: ports.clone(),
                        limits: Limits::default(),
                        errors: "host_failure1".into(),
                        retry: "no_automatic_retry".into(),
                    },
                )]),
            };
            let cid = contract::validate(c.clone()).unwrap().digest();
            let port_grants: BTreeMap<_, _> = ports
                .into_iter()
                .map(|p| {
                    (
                        p.id,
                        boundary::PortGrant {
                            direction: p.direction,
                            family: p.family,
                            audience: "current_invocation".into(),
                            destination: "host:invocation".into(),
                            plan_digest: hash.clone(),
                        },
                    )
                })
                .collect();
            let manifest = Manifest {
                schema_version: 1,
                id: "local.svc".into(),
                abi: "pn2".into(),
                codec: "pn_value1".into(),
                delivery: Delivery::Runtime,
                trust,
                instance_scope: InstanceScope::Invocation,
                implementation_digest: hash.clone(),
                source_digest: trust.requires_source_digest().then(|| hash.clone()),
                allowed_imports: vec![],
                configuration: Configuration {
                    contract_digest: cid.clone(),
                    schema: Type::Bool,
                    custody: serde_json::json!("browser"),
                    value: serde_json::json!({"tag": "bool", "value": false}),
                },
                exports: BTreeMap::from([(
                    "echo".into(),
                    Export {
                        contract_digest: cid.clone(),
                        operation: "echo".into(),
                        ports: port_grants.clone(),
                    },
                )]),
            };
            let binding_digest = crate::providers::neutral::binding::validate(
                manifest.clone(),
                &BTreeMap::from([(cid.clone(), contract::validate(c.clone()).unwrap())]),
            )
            .unwrap()
            .digest()
            .to_owned();
            let approval = boundary::Policy {
                schema_version: 2,
                relays: vec![],
                bindings: BTreeMap::from([(
                    "local.svc".into(),
                    boundary::BindingGrant {
                        digest: binding_digest,
                        delivery: Delivery::Runtime,
                        trust,
                        exports: BTreeMap::from([(
                            "echo".into(),
                            boundary::ExportGrant {
                                contract_digest: cid.clone(),
                                operation: "echo".into(),
                                kind: Kind::Query,
                                limits: Limits::default(),
                                ports: port_grants,
                            },
                        )]),
                    },
                )]),
                actors: BTreeMap::from([(
                    "main".into(),
                    BTreeMap::from([(
                        "echo".into(),
                        boundary::UseGrant {
                            binding: "local.svc".into(),
                            export: "echo".into(),
                        },
                    )]),
                )]),
            };
            let pkg = Package {
                schema_version: 1,
                contracts: BTreeMap::from([(cid, c)]),
                bindings: BTreeMap::from([("local.svc".into(), manifest)]),
            };
            let inputs = Inputs::validate(pkg).unwrap();
            admission::check(&program, &probe_policy, Profile::Uix1, &inputs, &approval).unwrap()
        };

        let empty_artifacts = || Artifacts {
            limits: crate::limits::CompilerLimits::default(),
            files: BTreeMap::new(),
            binary_files: BTreeMap::new(),
            warnings: Vec::new(),
        };

        for (trust, static_exec, pins, expected_status, expected_reasons) in [
            (
                Trust::ConfinedAdapter,
                false,
                Some(matching_pins.as_str()),
                Status::ApplicableConditional,
                BTreeSet::new(),
            ),
            (
                Trust::TrustedHost,
                false,
                Some(matching_pins.as_str()),
                Status::Ineligible,
                BTreeSet::from([Reason::TrustedProvider]),
            ),
            (
                Trust::ConfinedWasm,
                false,
                Some(matching_pins.as_str()),
                Status::Ineligible,
                BTreeSet::from([Reason::IncompatibleTrust]),
            ),
            (
                Trust::ConfinedAdapter,
                true,
                Some(matching_pins.as_str()),
                Status::Ineligible,
                BTreeSet::from([Reason::StaticExecution]),
            ),
            (
                Trust::ConfinedAdapter,
                false,
                Some("{}"),
                Status::Incomplete,
                BTreeSet::from([Reason::SourceInventory]),
            ),
        ] {
            let pc = build_admitted(trust);
            let cls = classify_ses_checked(&pc.checked, static_exec, pins);
            let report = build_ses_report(&pc, static_exec, &empty_artifacts(), pins).unwrap();
            let parsed = Report::parse(&serde_json::to_string(&report).unwrap()).unwrap();
            assert_eq!(cls.status, expected_status);
            assert_eq!(cls.reasons, expected_reasons);
            assert_eq!(cls.status, parsed.status);
            assert_eq!(cls.reasons, parsed.reasons);
            assert_eq!(cls.scope, parsed.scope);
            assert_eq!(cls.execution, parsed.execution);
            assert_eq!(cls.assumptions, parsed.assumptions);
        }

        // Verify `emit(...)` directly produces identical metadata to `classify_ses_checked(..., None)`.
        let pc = build_admitted(Trust::ConfinedAdapter);
        let mut emitted_artifacts = empty_artifacts();
        emit(&pc.checked, false, &mut emitted_artifacts).unwrap();
        let emitted_report = Report::parse(&emitted_artifacts.files[FILE]).unwrap();
        let cls_default = classify_ses_checked(&pc.checked, false, None);
        assert_eq!(cls_default.status, emitted_report.status);
        assert_eq!(cls_default.reasons, emitted_report.reasons);
        assert_eq!(cls_default.scope, emitted_report.scope);
        assert_eq!(cls_default.execution, emitted_report.execution);
        assert_eq!(cls_default.assumptions, emitted_report.assumptions);
    }
}
