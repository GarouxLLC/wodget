//! Maintained source inventory corresponding to docs/actor-capability-boundary-inventory.md.
use crate::providers::Transport;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Application,
    Loader,
    Session,
    Status,
    Coordinator,
}

/// Proposed port families, not an implemented capability ABI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    Request,
    Result,
    Present,
    Input,
    Observe,
    Control,
    Cleanup,
    Local,
}

#[derive(Clone, Copy, Debug)]
pub struct Boundary {
    pub id: &'static str,
    pub name: &'static str,
    pub sources: &'static [&'static str],
    pub owners: &'static [Owner],
    pub ports: &'static [Port],
    pub steps: &'static [&'static str],
    pub assessment: Assessment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Package,
    Provider,
    Shared,
    Session,
    Surface,
    Resource,
    Content,
    Device,
    Navigation,
    Environment,
    Lifecycle,
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurrentStatus {
    /// Existing checks/effects, not unified AM/CB port admission.
    CheckedPath,
    /// Same-actor computation; boundary effects are catalogued separately.
    LocalComputation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limitation {
    NotImplemented(&'static str),
    /// Design restriction of the future strict profile, not a legacy rejection.
    PlannedStrictExclusion(&'static str),
}

#[derive(Clone, Copy, Debug)]
pub struct Assessment {
    pub family: Family,
    pub current: CurrentStatus,
    pub current_checks: &'static str,
    pub limitations: &'static [Limitation],
    pub evidence_owner: &'static str,
    /// Existing suites/design evidence; listing a suite does not claim it ran.
    pub evidence: &'static [&'static str],
}

macro_rules! assessment {
    ($family:ident, $checks:literal, $limit:ident($reason:literal), $owner:literal, [$($evidence:literal),+]) => {
        Assessment { family: Family::$family, current: CurrentStatus::CheckedPath,
            current_checks: $checks, limitations: &[Limitation::$limit($reason)],
            evidence_owner: $owner, evidence: &[$($evidence),+] }
    }
}

// This match is also consumed during const construction: an uncatalogued ID
// cannot silently inherit a generic support/assurance description.
const fn assessment_for(id: &str) -> Assessment {
    match id.as_bytes() {
        b"B01" => assessment!(
            Package,
            "Checked assets, static envelope and startup",
            NotImplemented("approved loader/initialization port model"),
            "web bootstrap",
            ["tests/uix_assets.rs", "tests/developer_guide.rs"]
        ),
        b"B02" => assessment!(
            Package,
            "Checked AOT and embedded module handoff",
            NotImplemented("general provider injection/bundling"),
            "web targets",
            ["tests/provider_admission.rs", "tests/provider_neutral.rs"]
        ),
        b"B03" => assessment!(
            Provider,
            "Declared/approved uses, typed bounded results",
            NotImplemented("provider-neutral registry and receipt ABI"),
            "provider broker",
            ["tests/p2.rs"]
        ),
        b"B04" => assessment!(
            Provider,
            "Fixed JSON/NDJSON and closed Wire plans",
            NotImplemented("arbitrary transport plugins"),
            "provider transport",
            ["tests/p2.rs", "tests/provider_neutral.rs"]
        ),
        b"B05" => assessment!(
            Provider,
            "Provider-neutral binding admission and closed transport failures",
            NotImplemented("general remote provider registry"),
            "provider binding",
            ["tests/provider_admission.rs", "tests/provider_plans.rs"]
        ),
        b"B06" => assessment!(
            Shared,
            "Declared/policy reads and fixed-field writes",
            NotImplemented("explicit duplex shared-port identities"),
            "actor authority",
            ["tests/shared_updates.rs"]
        ),
        b"B07" => assessment!(
            Shared,
            "Approved invalidation, typed cache and live resource generation",
            NotImplemented("capability-complete cross-actor invalidation relay"),
            "query scheduler",
            ["tests/invalidation.rs"]
        ),
        b"B08" => assessment!(
            Shared,
            "Typed bounded preferences with session namespace",
            NotImplemented("explicit application-scope relay graph"),
            "browser services",
            ["tests/p9.rs"]
        ),
        b"B09" => assessment!(
            Session,
            "Host session continuity and fail-closed retirement",
            PlannedStrictExclusion("redirect renewal and arbitrary completion callbacks"),
            "session runtime",
            ["tests/provider_admission.rs"]
        ),
        b"B10" => assessment!(
            Session,
            "Typed info/end services",
            NotImplemented("bounded system-role port contracts"),
            "session presentation",
            ["tests/p9.rs"]
        ),
        b"B11" => assessment!(
            Surface,
            "Owned DOM, typed events and keyed lifetimes",
            NotImplemented("implicit native-default port lowering"),
            "native renderer",
            ["tests/uix_native.rs", "tests/updates.rs"]
        ),
        b"B12" => assessment!(
            Surface,
            "Closed ARIA/reference plans; foreign ID scan still present",
            PlannedStrictExclusion("foreign DOM-ID discovery in actor preparation"),
            "native/reference admission",
            ["tests/uix_references.rs", "tests/uix_reference_source.rs"]
        ),
        b"B13" => assessment!(
            Surface,
            "Closed CSS and selector/availability flow checks",
            PlannedStrictExclusion("unmodeled cross-root occlusion or geometry influences"),
            "style admission",
            ["tests/uix_styles.rs"]
        ),
        b"B14" => assessment!(
            Resource,
            "Exact bundled assets and generation-checked image decoding",
            NotImplemented("actor resource ports for cloned resource installations"),
            "resource renderer",
            ["tests/uix_assets.rs", "tests/uix_asset_rendering.rs"]
        ),
        b"B15" => assessment!(
            Surface,
            "Same-actor references and committed focus intents",
            NotImplemented("coordinator focus/arbitration ports"),
            "focus runtime",
            ["tests/uix_focus_flows.rs"]
        ),
        b"B16" => assessment!(
            Surface,
            "Owned scroll roots, geometry checks and cancellation",
            NotImplemented("explicit environment and restoration ports"),
            "scroll runtime",
            ["tests/uix_scroll.rs"]
        ),
        b"B17" => assessment!(
            Surface,
            "Modal stack and visibility dependencies",
            NotImplemented("complete cross-root coordination graph"),
            "modal runtime",
            ["tests/uix_modal_flows.rs", "tests/dialogs.rs"]
        ),
        b"B18" => assessment!(
            Surface,
            "Owned sessions, revision-checked drop and shadow previews",
            NotImplemented("clone resource grant propagation"),
            "drag runtime",
            ["tests/drag_engine.rs"]
        ),
        b"B19" => assessment!(
            Surface,
            "Fixed canvas_points, canvas_board, force_graph, and policy-owned tile_map schemas (tile_origin, tile_path_template, img-src scoping) and owned events",
            NotImplemented("custom map/chart renderer admission"),
            "canvas adapter",
            [
                "tests/composition.rs",
                "tests/tile_map.rs",
                "tests/canvas_board.rs"
            ]
        ),
        b"B20" => assessment!(
            Surface,
            "Scoped shortcut and visibility services",
            NotImplemented("complete foreign-geometry observation dependencies"),
            "interaction services",
            ["tests/p9.rs"]
        ),
        b"B21" => assessment!(
            Content,
            "Owned editor revisions, IME/input and plain paste",
            NotImplemented("explicit native clipboard ingress capability"),
            "document editor",
            ["tests/uix_editor.rs"]
        ),
        b"B22" => assessment!(
            Content,
            "Structured reader and checked links/resources",
            PlannedStrictExclusion("native links creating another document"),
            "document reader",
            [
                "tests/uix_document_reader.rs",
                "tests/document_interaction.rs"
            ]
        ),
        b"B23" => assessment!(
            Content,
            "Bounded codecs and actor-local retained roots",
            NotImplemented("portable actor-local document handles"),
            "document store/codec",
            [
                "tests/uix_document_wire.rs",
                "tests/uix_document_retention.rs"
            ]
        ),
        b"B24" => assessment!(
            Device,
            "Clipboard/print activation and opt-in paired transfer operations",
            PlannedStrictExclusion("whole-page print in every strict target"),
            "activation and paired transfer services",
            [
                "tests/uix_activation.rs",
                "tests/transfer_admission.rs",
                "crates/transfer-runtime/tests/browser.rs"
            ]
        ),
        b"B25" => assessment!(
            Navigation,
            "Typed routes and checked external hosts",
            PlannedStrictExclusion("external_open and native new-document links"),
            "navigation runtime",
            ["tests/navigation.rs"]
        ),
        b"B26" => assessment!(
            Navigation,
            "History ownership bookkeeping and typed guards",
            NotImplemented("approved initialization and dirty-state coordinator ports"),
            "navigation coordinator",
            ["tests/navigation.rs"]
        ),
        b"B27" => assessment!(
            Environment,
            "Owned timers/countdown and degraded delivery handling",
            NotImplemented("environment tick/clock ports"),
            "timer runtime",
            ["tests/timers.rs", "tests/uix_countdown.rs"]
        ),
        b"B28" => assessment!(
            Environment,
            "Scoped native geometry/preference reads",
            NotImplemented("complete observation classifications and precision policy"),
            "native environment",
            ["tests/uix_scroll.rs", "tests/drag_engine.rs"]
        ),
        b"B29" => assessment!(
            Environment,
            "Host UUID/deadline/cache clock use",
            NotImplemented("explicit entropy/deadline port dependencies"),
            "provider/lifetime runtime",
            ["tests/p2.rs"]
        ),
        b"B30" => assessment!(
            Lifecycle,
            "Actor-local recovery notice; native confirm still used",
            PlannedStrictExclusion("browser-modal recovery confirmation"),
            "recovery runtime",
            ["tests/uix_recovery.rs"]
        ),
        b"B31" => assessment!(
            Lifecycle,
            "Startup rejection and session status surfaces",
            PlannedStrictExclusion("raw exception-message startup fallback"),
            "bootstrap/status",
            ["tests/uix_recovery.rs"]
        ),
        b"B32" => assessment!(
            Lifecycle,
            "Pagehide/disposal retirement and bfcache reload",
            NotImplemented("approved page lifecycle/reload ports"),
            "web lifecycle",
            ["tests/provider_admission.rs"]
        ),
        b"B33" => assessment!(
            Lifecycle,
            "Actor/view/execution generations and cleanup",
            NotImplemented("unified monotonic capability revocation model"),
            "lifetime/resource runtime",
            ["tests/uix_document_retention.rs", "tests/updates.rs"]
        ),
        b"B34" => Assessment {
            current: CurrentStatus::LocalComputation,
            ..assessment!(
                Local,
                "Same-actor pure/state/output computation",
                NotImplemented("cross-actor local-output transfer (requires an explicit relay)"),
                "local evaluation",
                [
                    "tests/composition.rs",
                    "tests/uix_outputs.rs",
                    "tests/uix_formatting.rs"
                ]
            )
        },
        _ => panic!("boundary assessment is required"),
    }
}

use Owner::{Application as A, Coordinator as C, Loader as L, Session as S, Status as H};
use Port::{Cleanup, Control, Input, Local, Observe, Present, Request, Result};

macro_rules! boundaries {
    ($($id:literal, $name:literal, [$($source:literal),+], [$($owner:ident),+], [$($port:ident),+], [$($step:literal),+];)+) => {
        pub const ALL: &[Boundary] = &[$(Boundary {
            id: $id, name: $name, sources: &[$($source),+], owners: &[$($owner),+],
            ports: &[$($port),+], steps: &[$($step),+],
            assessment: assessment_for($id),
        }),+];
    }
}

boundaries! {
    "B01", "package loading and initialization", ["src/backends/web/html.rs", "src/backends/web/css.rs", "src/backends/web/bootstrap.rs"], [L,A], [Request,Present,Input,Cleanup], ["BC04"];
    "B02", "embedded and static handoff", ["src/backends/web/static_execution.rs", "src/backends/web/embed.rs"], [L,S,A], [Request,Input,Cleanup], ["BC04","BC05","BC11"];
    "B03", "operation broker", ["src/runtime/broker.rs", "src/providers/mod.rs"], [A], [Request,Result,Cleanup], ["BC05"];
    "B04", "JSON NDJSON and wire transport", ["src/runtime/broker.rs", "src/providers/wire.rs"], [A], [Request,Result,Cleanup], ["BC05"];
    "B05", "provider-neutral binding admission", ["src/providers/neutral/admission.rs", "src/providers/neutral/build.rs"], [A,S], [Request,Result,Cleanup], ["BC05"];
    "B06", "shared store relay", ["src/runtime/authority.rs"], [A], [Request,Result,Control], ["BC06"];
    "B07", "query cache and invalidation", ["src/runtime/invalidation.rs", "src/runtime/queries.rs", "src/runtime/scheduler.rs"], [A], [Request,Result,Control,Observe], ["BC06"];
    "B08", "preferences", ["src/backends/web/services.rs"], [A,S], [Request,Result,Cleanup], ["BC06"];
    "B09", "session and renewal continuations", ["src/providers/neutral/session.rs", "src/runtime/provider.rs"], [S,A], [Request,Result,Control,Cleanup], ["BC05"];
    "B10", "session service and notices", ["src/backends/web/services.rs", "src/execution/session.rs"], [A,S,H], [Request,Result,Present,Input,Control], ["BC05","BC10"];
    "B11", "owned native DOM", ["src/backends/web/dom.rs", "src/backends/web/patch.rs", "src/backends/web/lowering.rs"], [A], [Present,Input,Control,Cleanup], ["BC07"];
    "B12", "native validity accessibility and reference discovery", ["src/backends/web/native_runtime.rs", "src/backends/web/native.rs", "src/backends/web/control_invalid.rs", "src/backends/web/references.rs"], [A,C], [Present,Input,Observe,Control], ["BC04","BC07","BC10"];
    "B13", "CSS effects", ["src/backends/web/styles.rs", "src/backends/web/styles/selectors.rs", "src/backends/web/styles/animations.rs", "src/backends/web/typed_styles.rs", "src/backends/web/css.rs"], [A], [Present,Observe,Request], ["BC08"];
    "B14", "image font and cloned resources", ["src/backends/web/assets.rs", "src/assets/mod.rs", "src/backends/web/drag/presentation.rs"], [A,L], [Request,Result,Present,Cleanup], ["BC08"];
    "B15", "focus", ["src/backends/web/focus_runtime.rs", "src/backends/web/focus_effects.rs", "src/backends/web/focus_restoration.rs"], [A,C], [Request,Input,Observe,Control,Cleanup], ["BC07","BC10"];
    "B16", "scroll and placement", ["src/backends/web/interaction_services.rs", "src/backends/web/view_services.rs"], [A,C], [Request,Result,Observe,Cleanup], ["BC07","BC10"];
    "B17", "modal and popover coordination", ["src/backends/web/dialogs.rs", "src/backends/web/view_services.rs"], [A,C], [Present,Input,Control,Cleanup], ["BC10"];
    "B18", "drag preview drop and animation", ["src/backends/web/drag/mod.rs", "src/backends/web/drag/presentation.rs", "src/backends/web/drag/input.rs"], [A,C], [Input,Present,Request,Observe,Cleanup], ["BC07","BC08","BC10"];
    "B19", "canvas view", ["src/backends/web/host_adapters.rs", "src/backends/web/services.rs"], [A], [Present,Input,Observe,Cleanup], ["BC07"];
    "B20", "shortcut and visibility", ["src/backends/web/services.rs"], [A,C], [Input,Observe,Control,Cleanup], ["BC07","BC10"];
    "B21", "native editor and clipboard paste", ["src/backends/web/document_editor.rs", "src/backends/wasm/dom_shell/documents.rs"], [A], [Present,Input,Request,Result,Cleanup], ["BC09"];
    "B22", "document reader and links", ["src/backends/web/host_adapters.rs", "src/backends/web/assets.rs"], [A], [Present,Input,Request,Result,Cleanup], ["BC09"];
    "B23", "document codec and retention", ["src/runtime/documents.rs", "src/runtime/document_wire.rs"], [A], [Local,Request,Result,Cleanup], ["BC06","BC09"];
    "B24", "app activation and paired file transfer", ["src/backends/web/activation.rs", "src/backends/web/host_adapters.rs", "src/backends/web/embed.rs", "crates/transfer-runtime/src/abi.rs", "crates/transfer-runtime/src/local.rs", "crates/transfer-runtime/src/transport/exchange.rs"], [A], [Input,Local,Request,Result,Present,Cleanup], ["BC09"];
    "B25", "navigation", ["src/backends/web/navigation_runtime.rs", "src/backends/web/dom.rs", "src/backends/web/services.rs"], [A,C], [Request,Result,Observe,Control], ["BC10"];
    "B26", "history initialization and guards", ["src/backends/web/navigation_runtime.rs", "src/backends/web/services.rs"], [C,A], [Request,Observe,Input,Control], ["BC04","BC10"];
    "B27", "timers and clocks", ["src/backends/web/timers.rs", "src/backends/web/countdown.rs", "src/backends/web/services.rs"], [A], [Request,Input,Observe,Cleanup], ["BC07"];
    "B28", "environment geometry and preferences", ["src/backends/web/interaction_services.rs", "src/backends/web/drag/presentation.rs", "src/backends/web/styles.rs"], [A,C], [Observe,Control], ["BC07","BC08","BC10"];
    "B29", "protocol entropy and deadlines", ["src/runtime/outcomes.rs", "src/runtime/queries.rs", "src/backends/web/navigation_runtime.rs", "src/runtime/lifetime.rs"], [A,S,C], [Observe,Control], ["BC02","BC05","BC06","BC07"];
    "B30", "recovery and confirmation", ["src/backends/web/host.rs", "src/backends/web/recovery.rs", "src/backends/web/dom.rs"], [A,H,C], [Input,Present,Control,Cleanup], ["BC10"];
    "B31", "startup and session status", ["src/backends/web/bootstrap.rs", "src/execution/session.rs"], [L,S,H], [Present,Input,Control], ["BC04","BC10"];
    "B32", "page lifecycle and reload", ["src/backends/web/dom.rs", "src/backends/web/embed.rs"], [C,L,S,A], [Observe,Control,Request,Cleanup], ["BC04","BC10","BC11"];
    "B33", "lifetime revocation and retained roots", ["src/runtime/lifetime.rs", "src/runtime/resources.rs", "src/runtime/reference_registry.rs", "src/runtime/documents.rs", "src/backends/web/references.rs"], [A,C], [Local,Control,Cleanup], ["BC02","BC04","BC05","BC06","BC07","BC10","BC11"];
    "B34", "actor-local computations and outputs", ["src/runtime/authority.rs", "src/runtime/outputs.rs", "src/backends/web/observations.rs", "src/runtime/values.rs", "src/backends/web/formatting.rs"], [A], [Local], ["BC02","BC06"];
}

/// Exhaustive match: adding a transport requires an explicit inventory decision.
pub fn transport_boundaries(transport: &Transport) -> &'static [&'static str] {
    match transport {
        Transport::Neutral => &["B01", "B02", "B03", "B04", "B05", "B09", "B29", "B33"],
        Transport::Wire => &["B03", "B04", "B33"],
        Transport::Host => &["B03"], // Adapter-specific entries come from HostAdapter.
        Transport::Json | Transport::Ndjson => &["B03", "B04", "B09", "B33"],
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoverageError {
    Duplicate(String),
    Incomplete(String),
    Unknown(String),
}

/// Structural inventory coverage only. This never admits a grant/profile.
/// Callers supply required effects independently of the entries being checked.
pub fn check_coverage(
    catalog: &[Boundary],
    required: &[&str],
) -> std::result::Result<(), CoverageError> {
    let mut ids = BTreeSet::new();
    for entry in catalog {
        if !ids.insert(entry.id) {
            return Err(CoverageError::Duplicate(entry.id.into()));
        }
        if entry.id.is_empty()
            || entry.name.is_empty()
            || entry.sources.is_empty()
            || entry.owners.is_empty()
            || entry.ports.is_empty()
            || entry.steps.is_empty()
            || entry.assessment.current_checks.is_empty()
            || entry.assessment.limitations.is_empty()
            || entry.assessment.evidence_owner.is_empty()
            || entry.assessment.evidence.is_empty()
            || entry.assessment.evidence.iter().any(|path| path.is_empty())
            || entry
                .assessment
                .limitations
                .iter()
                .any(|limit| match limit {
                    Limitation::NotImplemented(reason)
                    | Limitation::PlannedStrictExclusion(reason) => reason.is_empty(),
                })
        {
            return Err(CoverageError::Incomplete(entry.id.into()));
        }
    }
    for id in required {
        if !ids.contains(id) {
            return Err(CoverageError::Unknown((*id).into()));
        }
    }
    Ok(())
}

/// Closed disposition categories for `docs/coverage-ledger.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageDisposition {
    Proved,
    EliminatedByOptionB,
    C1Tested,
    ExplicitExclusion,
}

/// Single boundary or flow-path entry in `docs/coverage-ledger.json`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoverageEntry {
    pub id: String,
    pub disposition: CoverageDisposition,
    pub reference: String,
    pub rationale: String,
}

/// Machine-checked coverage ledger schema (`docs/coverage-ledger.json`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoverageLedger {
    pub schema_version: u32,
    pub boundaries: Vec<CoverageEntry>,
    pub flow_paths: Vec<CoverageEntry>,
}

/// Summary counts returned by [`validate_coverage_ledger`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoverageLedgerSummary {
    pub boundaries: usize,
    pub flow_paths: usize,
    pub proved: usize,
    pub eliminated_by_option_b: usize,
    pub c1_tested: usize,
    pub explicit_exclusion: usize,
}

const VALID_OBLIGATIONS: &[&str] = &[
    "FG-01", "FG-02", "FG-03", "FG-04", "FG-05", "FG-06", "FG-07", "FM-01", "FM-02", "FM-03",
    "FM-04", "FM-05", "FM-06", "FM-07", "FM-08", "AI-02", "AI-03", "AI-04", "AI-05", "AI-06",
    "FL-01", "FL-02", "FL-03", "FS-01",
];

const VALID_OPTION_B_MECHANISMS: &[&str] = &[
    "disjoint_wasm_linear_memory",
    "non_nested_dom_slots",
    "per_actor_wir_slice",
    "physical_actor_id_stamping",
];

const VALID_EXCLUSION_PREMISES: &[&str] = &[
    "W-A1", "W-A2", "W-A3", "W-A4", "W-A5", "F-A1", "F-A2", "F-A3", "F-A4", "F-A5", "F-A6", "L-A1",
    "L-A2", "L-A3", "G-A1", "G-A2", "G-A3",
];

fn is_flow_path_family_id(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() == 3
        && matches!(bytes[0], b'S' | b'K' | b'P' | b'U' | b'F' | b'H')
        && bytes[1].is_ascii_digit()
        && bytes[2].is_ascii_digit()
}

/// Extracts all flow-path family IDs from Sections 1-6 of `docs/flow-path-inventory.md`.
pub fn extract_flow_path_inventory_ids(
    inventory_markdown: &str,
) -> std::result::Result<BTreeSet<String>, String> {
    let mut ids = BTreeSet::new();
    for line in inventory_markdown.lines() {
        if line.starts_with("## 7.") {
            break;
        }
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix('|') else {
            continue;
        };
        let Some(first_cell) = rest.split('|').next() else {
            continue;
        };
        let candidate = first_cell.trim();
        if is_flow_path_family_id(candidate) && !ids.insert(candidate.to_owned()) {
            return Err(format!(
                "duplicate flow-path family ID `{candidate}` in inventory"
            ));
        }
    }
    if ids.is_empty() {
        return Err("no flow-path family IDs found in inventory".into());
    }
    Ok(ids)
}

fn split_nonempty_unique_refs<'a>(
    entry_id: &str,
    reference: &'a str,
) -> std::result::Result<Vec<&'a str>, String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in reference.split(',') {
        let token = raw.trim();
        if token.is_empty() {
            return Err(format!(
                "entry `{entry_id}` contains an empty reference token"
            ));
        }
        if !seen.insert(token) {
            return Err(format!(
                "entry `{entry_id}` duplicates reference token `{token}`"
            ));
        }
        out.push(token);
    }
    if out.is_empty() {
        return Err(format!("entry `{entry_id}` has an empty reference"));
    }
    Ok(out)
}

const VERIFIED_THEOREM_STATUSES: &[&str] = &[
    "verified",
    "verified_shared_core",
    "verified_reference_model",
];

fn is_valid_rust_ident(segment: &str) -> bool {
    let mut chars = segment.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn load_verification_obligation_statuses(
    repo_root: &std::path::Path,
) -> std::result::Result<BTreeMap<String, String>, String> {
    let verification_dir = repo_root.join("verification");
    let entries = std::fs::read_dir(&verification_dir).map_err(|err| {
        format!(
            "failed to read verification directory {}: {err}",
            verification_dir.display()
        )
    })?;
    let mut theorem_files = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|err| format!("failed to enumerate {}: {err}", verification_dir.display()))?;
        let candidate = entry.path().join("theorems.json");
        if candidate.is_file() {
            theorem_files.push(candidate);
        }
    }
    theorem_files.sort();
    if theorem_files.is_empty() {
        return Err(format!(
            "no verification/*/theorems.json files found under {}",
            verification_dir.display()
        ));
    }
    let mut statuses: BTreeMap<String, String> = BTreeMap::new();
    for path in theorem_files {
        let raw = std::fs::read_to_string(&path)
            .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
        let doc: serde_json::Value = serde_json::from_str(&raw)
            .map_err(|err| format!("invalid JSON in {}: {err}", path.display()))?;
        let obligations = doc
            .get("obligations")
            .and_then(|v| v.as_object())
            .ok_or_else(|| format!("missing `obligations` object in {}", path.display()))?;
        for (id, meta) in obligations {
            let status = meta.get("status").and_then(|v| v.as_str()).ok_or_else(|| {
                format!(
                    "missing string `status` for obligation `{id}` in {}",
                    path.display()
                )
            })?;
            if let Some(existing) = statuses.get(id)
                && existing != status
            {
                return Err(format!(
                    "conflicting status for obligation `{id}` across theorems.json (`{existing}` vs `{status}`)"
                ));
            }
            statuses.insert(id.clone(), status.to_owned());
        }
    }
    Ok(statuses)
}

fn validate_entry(
    entry: &CoverageEntry,
    repo_root: Option<&std::path::Path>,
    obligation_statuses: Option<&BTreeMap<String, String>>,
) -> std::result::Result<(), String> {
    if entry.rationale.trim().is_empty()
        || entry.rationale.contains('\n')
        || entry.rationale.contains('\r')
    {
        return Err(format!(
            "entry `{}` must have a non-empty single-line rationale",
            entry.id
        ));
    }
    let refs = split_nonempty_unique_refs(&entry.id, &entry.reference)?;
    match entry.disposition {
        CoverageDisposition::Proved => {
            for token in refs {
                if !VALID_OBLIGATIONS.contains(&token) {
                    return Err(format!(
                        "entry `{}` has invalid proved obligation `{token}`",
                        entry.id
                    ));
                }
                if let Some(statuses) = obligation_statuses {
                    let status = statuses.get(token).ok_or_else(|| {
                        format!(
                            "entry `{}` references proved obligation `{token}` missing from verification/*/theorems.json",
                            entry.id
                        )
                    })?;
                    if !VERIFIED_THEOREM_STATUSES.contains(&status.as_str()) {
                        return Err(format!(
                            "entry `{}` references proved obligation `{token}` with non-verified status `{status}`",
                            entry.id
                        ));
                    }
                }
            }
        }
        CoverageDisposition::EliminatedByOptionB => {
            for token in refs {
                if !VALID_OPTION_B_MECHANISMS.contains(&token) {
                    return Err(format!(
                        "entry `{}` has invalid Option B mechanism `{token}`",
                        entry.id
                    ));
                }
            }
        }
        CoverageDisposition::C1Tested => {
            for token in refs {
                let (path_part, symbol_suffix) = match token.split_once("::") {
                    Some((path, suffix)) => (path, Some(suffix)),
                    None => (token, None),
                };
                if !(path_part.starts_with("tests/") || path_part.starts_with("crates/"))
                    || !path_part.ends_with(".rs")
                    || path_part.contains("..")
                    || path_part.contains('\\')
                    || path_part.contains(':')
                    || path_part.chars().any(char::is_whitespace)
                {
                    return Err(format!(
                        "entry `{}` has invalid c1_tested reference `{token}`",
                        entry.id
                    ));
                }
                if let Some(suffix) = symbol_suffix
                    && (suffix.is_empty() || !suffix.split("::").all(is_valid_rust_ident))
                {
                    return Err(format!(
                        "entry `{}` has malformed c1_tested symbol suffix in `{token}`",
                        entry.id
                    ));
                }
                if let Some(root) = repo_root
                    && !root.join(path_part).is_file()
                {
                    return Err(format!(
                        "entry `{}` references missing test file `{path_part}`",
                        entry.id
                    ));
                }
            }
        }
        CoverageDisposition::ExplicitExclusion => {
            for token in refs {
                if !VALID_EXCLUSION_PREMISES.contains(&token) {
                    return Err(format!(
                        "entry `{}` has invalid exclusion premise `{token}`",
                        entry.id
                    ));
                }
            }
        }
    }
    Ok(())
}

fn validate_bijection(
    section: &str,
    entries: &[CoverageEntry],
    expected: &BTreeSet<String>,
    repo_root: Option<&std::path::Path>,
    obligation_statuses: Option<&BTreeMap<String, String>>,
    summary: &mut CoverageLedgerSummary,
) -> std::result::Result<(), String> {
    let mut seen = BTreeSet::new();
    for entry in entries {
        if !seen.insert(entry.id.clone()) {
            return Err(format!("duplicate {section} ID `{}` in ledger", entry.id));
        }
        if !expected.contains(&entry.id) {
            return Err(format!("unknown {section} ID `{}` in ledger", entry.id));
        }
        validate_entry(entry, repo_root, obligation_statuses)?;
        match entry.disposition {
            CoverageDisposition::Proved => summary.proved += 1,
            CoverageDisposition::EliminatedByOptionB => summary.eliminated_by_option_b += 1,
            CoverageDisposition::C1Tested => summary.c1_tested += 1,
            CoverageDisposition::ExplicitExclusion => summary.explicit_exclusion += 1,
        }
    }
    for id in expected {
        if !seen.contains(id) {
            return Err(format!("missing {section} ID `{id}` in ledger"));
        }
    }
    Ok(())
}

/// Validates `docs/coverage-ledger.json` against `catalog::ALL` and `docs/flow-path-inventory.md`.
pub fn validate_coverage_ledger(
    ledger_json: &str,
    inventory_markdown: &str,
    repo_root: Option<&std::path::Path>,
) -> std::result::Result<CoverageLedgerSummary, String> {
    let ledger: CoverageLedger = serde_json::from_str(ledger_json)
        .map_err(|err| format!("invalid coverage-ledger JSON: {err}"))?;
    if ledger.schema_version != 1 {
        return Err(format!(
            "unsupported coverage-ledger schema_version {}",
            ledger.schema_version
        ));
    }
    let obligation_statuses = match repo_root {
        Some(root) => Some(load_verification_obligation_statuses(root)?),
        None => None,
    };
    let expected_boundaries: BTreeSet<String> = ALL.iter().map(|b| b.id.to_owned()).collect();
    let expected_flow_paths = extract_flow_path_inventory_ids(inventory_markdown)?;
    let mut summary = CoverageLedgerSummary {
        boundaries: expected_boundaries.len(),
        flow_paths: expected_flow_paths.len(),
        proved: 0,
        eliminated_by_option_b: 0,
        c1_tested: 0,
        explicit_exclusion: 0,
    };
    validate_bijection(
        "boundary",
        &ledger.boundaries,
        &expected_boundaries,
        repo_root,
        obligation_statuses.as_ref(),
        &mut summary,
    )?;
    validate_bijection(
        "flow_path",
        &ledger.flow_paths,
        &expected_flow_paths,
        repo_root,
        obligation_statuses.as_ref(),
        &mut summary,
    )?;
    Ok(summary)
}

/// Reads and validates `docs/coverage-ledger.json` and `docs/flow-path-inventory.md` from disk.
pub fn validate_coverage_ledger_files(
    ledger_path: &std::path::Path,
    inventory_path: &std::path::Path,
    repo_root: Option<&std::path::Path>,
) -> std::result::Result<CoverageLedgerSummary, String> {
    let ledger_json = std::fs::read_to_string(ledger_path)
        .map_err(|err| format!("failed to read {}: {err}", ledger_path.display()))?;
    let inventory_markdown = std::fs::read_to_string(inventory_path)
        .map_err(|err| format!("failed to read {}: {err}", inventory_path.display()))?;
    validate_coverage_ledger(&ledger_json, &inventory_markdown, repo_root)
}
