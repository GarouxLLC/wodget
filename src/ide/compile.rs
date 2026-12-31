//! Deterministic in-memory compilation & confinement preview (spec Section 4.1E).

use crate::{
    backends::{
        wasm::{
            self, DOM_VOCAB_ABI_VERSION, LayoutManifestNode, WFRM_ABI_VERSION, WIR_VERSION,
            WasmEmitOptions,
        },
        web,
    },
    check::{Checked, ContractOptions, Policy},
    flow_contract::{self, Contract},
    ide::{
        cache::AnalysisCache, diagnostics::collect_layout_slots, snapshot::WorkspaceSnapshot,
        types::IdeError,
    },
    language::modules,
    providers::neutral::fetch_profile::{
        SesClassification, Status as FetchProfileStatus, classify_ses_checked,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Compilation target supported by [`compile_summary`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompileTarget {
    #[default]
    Wasm,
    Web,
}

impl CompileTarget {
    pub fn parse(raw: &str) -> Result<Self, IdeError> {
        match raw {
            "wasm" => Ok(Self::Wasm),
            "web" => Ok(Self::Web),
            _ => Err(IdeError::new(
                "INVALID_TARGET",
                format!("unknown compile target `{raw}`; expected `wasm` or `web`"),
            )),
        }
    }
}

/// Machine-readable reason emitted in [`FetchProfileSummary::reasons`] when
/// SES/Web fetch-profile classification runs without independent
/// provider-neutral admission evidence (`checked.neutral.is_none()`).
pub const PROVIDER_ADMISSION_UNAVAILABLE_REASON: &str = "provider_admission_unavailable";

/// Confinement eligibility projection from `fetch_profile`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchProfileSummary {
    pub scope: String,
    pub status: String,
    pub ses_required: bool,
    pub reasons: Vec<String>,
    pub assumptions: Vec<String>,
    pub claim_summary: String,
}

/// Projects a compiler-derived [`SesClassification`] into the IDE
/// [`FetchProfileSummary`] wire representation with exact compiler parity.
pub fn summarize_ses_classification(classification: &SesClassification) -> FetchProfileSummary {
    let status_str = match classification.status {
        FetchProfileStatus::ApplicableConditional => "applicable_conditional",
        FetchProfileStatus::Ineligible => "ineligible",
        FetchProfileStatus::Incomplete => "incomplete",
    };
    let mut reasons: Vec<String> = classification
        .reasons
        .iter()
        .map(|r| {
            serde_json::to_string(r)
                .unwrap_or_default()
                .trim_matches('"')
                .to_owned()
        })
        .collect();
    if !classification.provider_admission_available
        && classification.status == FetchProfileStatus::Incomplete
    {
        reasons.insert(0, PROVIDER_ADMISSION_UNAVAILABLE_REASON.to_owned());
    }
    FetchProfileSummary {
        scope: classification.scope.clone(),
        status: status_str.to_owned(),
        ses_required: classification.ses_required,
        reasons,
        assumptions: classification.assumptions.clone(),
        claim_summary: classification.claim_summary.clone(),
    }
}

/// Summarizes web fetch-profile confinement eligibility directly from a
/// compiler [`Checked`] program using the canonical
/// [`classify_ses_checked`] classifier.
pub fn summarize_web_fetch_profile_from_checked(
    checked: &Checked<'_>,
    static_execution: bool,
    source_pins: Option<&str>,
) -> FetchProfileSummary {
    let classification = classify_ses_checked(checked, static_execution, source_pins);
    summarize_ses_classification(&classification)
}

/// Deterministic in-memory compile preview returned by [`compile_summary`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileSummary {
    pub target: CompileTarget,
    pub profile: String,
    pub per_actor_isolation: bool,
    pub actors: Vec<String>,
    pub headless_actors: Vec<String>,
    pub layout_slots: Vec<String>,
    pub relay_edge_count: usize,
    pub relay_store_write_grants: usize,
    pub relay_store_read_grants: usize,
    pub relay_invalidation_edges: usize,
    pub bundle_bytes: BTreeMap<String, usize>,
    pub total_bundle_bytes: usize,
    pub wir_version: Option<u32>,
    pub wfrm_abi_version: u32,
    pub dom_vocab_abi_version: u32,
    pub runtime_profile: String,
    pub flow_contract_status: String,
    pub flow_contract_identity: String,
    pub fetch_profile: FetchProfileSummary,
}

/// Runs a deterministic, zero-IO, in-memory compile check and summarizes the
/// emitted actors, layout slots, relay edges, bundle byte breakdown, ABI
/// versions, and `fetch_profile` confinement eligibility.
pub fn compile_summary(
    snapshot: &WorkspaceSnapshot,
    _cache: &mut AnalysisCache,
    target: CompileTarget,
    per_actor_isolation: bool,
) -> Result<CompileSummary, IdeError> {
    compile_summary_with_options(snapshot, target, per_actor_isolation, Default::default())
}

fn compilation_error(error: crate::Diagnostic) -> IdeError {
    if error.quick_fix.is_some() {
        IdeError::new(error.code.clone(), error.to_string())
    } else {
        IdeError::new(error.code, error.message)
    }
}

pub(crate) fn compile_summary_with_options(
    snapshot: &WorkspaceSnapshot,
    target: CompileTarget,
    per_actor_isolation: bool,
    options: crate::check::CheckOptions,
) -> Result<CompileSummary, IdeError> {
    let entry = snapshot
        .resolved_entry()
        .ok_or_else(|| IdeError::new("ENTRY_MISSING", "no entrypoint found in workspace"))?;
    let policy_raw = snapshot
        .effective_policy()
        .ok_or_else(|| IdeError::new("POLICY_MISSING", "policy JSON is required"))?;
    let policy = Policy::from_json(policy_raw).map_err(|d| IdeError::new(d.code, d.message))?;
    let contract: Option<Contract> = match snapshot.effective_flow_contract() {
        Some(raw) => Some(
            flow_contract::parse(raw).map_err(|e| IdeError::new(e.code.name(), e.to_string()))?,
        ),
        None => None,
    };

    let wodget_sources = snapshot.effective_source_files();
    let profile = snapshot.profile();
    let profile_str = match profile {
        web::profile::Profile::Legacy => "web-legacy",
        web::profile::Profile::Uix1 => "web-uix-1",
    };

    snapshot.limits().run(|| {
        let linked =
            modules::link(&entry, &wodget_sources).map_err(|d| IdeError::new(d.code, d.message))?;
        let checked = match &contract {
            Some(c) => linked
                .check_profile_with_contract_and_options(
                    &policy,
                    profile,
                    ContractOptions::new(c),
                    options,
                )
                .map_err(|f| compilation_error(f.diagnostic))?,
            None => linked
                .check_profile_with_options(&policy, profile, options)
                .map_err(compilation_error)?,
        };

        let headless_actors: Vec<String> = checked
            .program
            .actors
            .iter()
            .filter(|a| a.headless)
            .map(|a| a.name.clone())
            .collect();
        let flow_contract_status = checked
            .flow_contract()
            .status
            .map_or("violated", |s| s.name())
            .to_owned();
        let flow_contract_identity = checked.flow_contract_identity().to_owned();

        match target {
            CompileTarget::Wasm => {
                let options = WasmEmitOptions {
                    per_actor_isolation,
                    staged_isolation: true,
                    ..WasmEmitOptions::default()
                };
                let bundle =
                    wasm::emit_wasm_linked_checked(&linked, &checked, Some(&policy), &options)
                        .map_err(|d| IdeError::new(d.code, d.message))?;
                let manifest = &bundle.manifest;

                let mut slot_set = BTreeSet::new();
                collect_manifest_slots(&manifest.layout_tree, &mut slot_set);
                for s in &manifest.surfaces {
                    slot_set.insert(s.slot_id.clone());
                }

                let (relay_edge_count, writes, reads, invs) = match &manifest.relays {
                    Some(relays) => (
                        relays.flow_graph_relays.len(),
                        relays.approved_writes.len(),
                        relays.approved_reads.len(),
                        relays.approved_invalidations.len(),
                    ),
                    None => (0, 0, 0, 0),
                };

                let mut bundle_bytes: BTreeMap<String, usize> = manifest
                    .artifacts
                    .iter()
                    .map(|(k, v)| (k.clone(), v.bytes))
                    .collect();
                bundle_bytes.insert("manifest.json".into(), bundle.manifest_json.len());
                let total_bundle_bytes: usize = bundle_bytes.values().sum();

                let fp = &manifest.fetch_profile;
                let status_str = match fp.status {
                    FetchProfileStatus::ApplicableConditional => "applicable_conditional",
                    FetchProfileStatus::Ineligible => "ineligible",
                    FetchProfileStatus::Incomplete => "incomplete",
                };
                let reasons: Vec<String> = fp
                    .reasons
                    .iter()
                    .map(|r| {
                        serde_json::to_string(r)
                            .unwrap_or_default()
                            .trim_matches('"')
                            .to_owned()
                    })
                    .collect();

                Ok(CompileSummary {
                    target,
                    profile: profile_str.to_owned(),
                    per_actor_isolation,
                    actors: manifest.actor_names.clone(),
                    headless_actors,
                    layout_slots: slot_set.into_iter().collect(),
                    relay_edge_count,
                    relay_store_write_grants: writes,
                    relay_store_read_grants: reads,
                    relay_invalidation_edges: invs,
                    bundle_bytes,
                    total_bundle_bytes,
                    wir_version: Some(manifest.wir_version),
                    wfrm_abi_version: manifest.wfrm_abi_version.unwrap_or(WFRM_ABI_VERSION),
                    dom_vocab_abi_version: manifest
                        .dom_vocab_abi_version
                        .unwrap_or(DOM_VOCAB_ABI_VERSION),
                    runtime_profile: manifest.runtime_profile.clone(),
                    flow_contract_status,
                    flow_contract_identity,
                    fetch_profile: FetchProfileSummary {
                        scope: fp.scope.clone(),
                        status: status_str.to_owned(),
                        ses_required: fp.ses_required,
                        reasons,
                        assumptions: fp.assumptions.clone(),
                        claim_summary: fp.claim_summary.clone(),
                    },
                })
            }
            CompileTarget::Web => {
                let artifacts =
                    linked.emit_checked_at(&checked, false, &web::ApplicationBase::default());
                let actors: Vec<String> = checked
                    .program
                    .actors
                    .iter()
                    .map(|a| a.name.clone())
                    .collect();
                let mut raw_slots = Vec::new();
                collect_layout_slots(&checked.program.layout_nodes, &mut raw_slots);
                let mut slot_set: BTreeSet<String> =
                    raw_slots.into_iter().map(|(n, _)| n).collect();
                for a in &checked.program.actors {
                    for s in &a.surfaces {
                        slot_set.insert(s.slot.clone());
                    }
                }
                let bundle_bytes: BTreeMap<String, usize> = artifacts
                    .files
                    .iter()
                    .map(|(k, v)| (k.clone(), v.len()))
                    .collect();
                let total_bundle_bytes: usize = bundle_bytes.values().sum();

                // Estimate cross-actor store relay count deterministically.
                let mut relay_edge_count = 0usize;
                for writer in &checked.program.actors {
                    let written_stores: BTreeSet<&str> = writer
                        .uses
                        .iter()
                        .filter_map(|cap| policy.capabilities.get(cap).map(|c| c.store.as_str()))
                        .collect();
                    for reader in &checked.program.actors {
                        if reader.name == writer.name {
                            continue;
                        }
                        for store in &reader.reads {
                            if written_stores.contains(store.as_str()) {
                                relay_edge_count += 1;
                            }
                        }
                    }
                }

                let fetch_profile = summarize_web_fetch_profile_from_checked(&checked, false, None);

                Ok(CompileSummary {
                    target,
                    profile: profile_str.to_owned(),
                    per_actor_isolation: false,
                    actors,
                    headless_actors,
                    layout_slots: slot_set.into_iter().collect(),
                    relay_edge_count,
                    relay_store_write_grants: 0,
                    relay_store_read_grants: 0,
                    relay_invalidation_edges: 0,
                    bundle_bytes,
                    total_bundle_bytes,
                    wir_version: Some(WIR_VERSION),
                    wfrm_abi_version: WFRM_ABI_VERSION,
                    dom_vocab_abi_version: DOM_VOCAB_ABI_VERSION,
                    runtime_profile: "web-ses".into(),
                    flow_contract_status,
                    flow_contract_identity,
                    fetch_profile,
                })
            }
        }
    })
}

fn collect_manifest_slots(nodes: &[LayoutManifestNode], out: &mut BTreeSet<String>) {
    for node in nodes {
        match node {
            LayoutManifestNode::Slot { slot_id } => {
                out.insert(slot_id.clone());
            }
            LayoutManifestNode::Element { children, .. } => collect_manifest_slots(children, out),
            LayoutManifestNode::Text { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        artifacts::Artifacts,
        backends::web::profile::Profile,
        parser,
        providers::neutral::{
            abi::{Delivery, InstanceScope, Trust},
            admission::{self, Inputs, Package, ProviderChecked},
            binding::{Configuration, Export, Manifest},
            contract::{
                self, Contract, Direction, EffectFamily, Kind, Limits, Operation, Port, Type,
            },
            fetch_profile::{
                self, Reason, Report, SCOPE_SES, SCOPE_WASM, SES_ASSUMPTIONS, Status,
                WASM_ASSUMPTIONS, build_ses_report, classify_ses_inputs,
            },
        },
    };
    use serde_json::json;

    const NEUTRAL_SOURCE: &str = r#"app "Fetch Parity" {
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

    fn neutral_policy() -> Policy {
        serde_json::from_value(json!({
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "actors": { "main": { "reads": [], "uses": ["echo"] } },
            "operations": { "echo": { "kind": "query", "input": "text", "output": "text", "binding": "svc" } },
            "providers": { "svc": { "transport": "neutral", "configuration": { "binding": "local.svc", "export": "echo" } } }
        }))
        .unwrap()
    }

    fn build_admitted<'a>(
        program: &'a crate::ast::Program,
        policy: &'a Policy,
        trust: Trust,
    ) -> ProviderChecked<'a> {
        use crate::boundary::admission as boundary;
        let hash = "a".repeat(64);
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
                custody: json!("browser"),
                value: json!({"tag": "bool", "value": false}),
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
        admission::check(program, policy, Profile::Uix1, &inputs, &approval).unwrap()
    }

    fn matching_pins_from(pc: &ProviderChecked<'_>) -> String {
        let artifacts = Artifacts {
            limits: crate::limits::CompilerLimits::default(),
            files: BTreeMap::new(),
            binary_files: BTreeMap::new(),
            warnings: Vec::new(),
        };
        let report = build_ses_report(pc, false, &artifacts, Some("{}")).unwrap();
        json!({
            "schema_version": 1,
            "normalization": "utf8-crlf-to-lf",
            "sources": report.compiler_sources,
        })
        .to_string()
    }

    fn report_status_str(status: Status) -> &'static str {
        match status {
            Status::ApplicableConditional => "applicable_conditional",
            Status::Ineligible => "ineligible",
            Status::Incomplete => "incomplete",
        }
    }

    fn report_reason_strs(reasons: &BTreeSet<Reason>) -> Vec<String> {
        reasons
            .iter()
            .map(|r| {
                serde_json::to_string(r)
                    .unwrap_or_default()
                    .trim_matches('"')
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn summarize_web_fetch_profile_matches_compiler_report_across_all_admitted_states() {
        let program = parser::parse(NEUTRAL_SOURCE).unwrap();
        let policy = neutral_policy();
        let probe_pc = build_admitted(&program, &policy, Trust::ConfinedAdapter);
        let valid_pins = matching_pins_from(&probe_pc);
        let empty_artifacts = || Artifacts {
            limits: crate::limits::CompilerLimits::default(),
            files: BTreeMap::new(),
            binary_files: BTreeMap::new(),
            warnings: Vec::new(),
        };

        let cases = [
            (
                Trust::ConfinedAdapter,
                false,
                Some(valid_pins.as_str()),
                "applicable_conditional",
                vec![],
                true,
            ),
            (
                Trust::TrustedHost,
                false,
                Some(valid_pins.as_str()),
                "ineligible",
                vec!["trusted_provider"],
                true,
            ),
            (
                Trust::ConfinedWasm,
                false,
                Some(valid_pins.as_str()),
                "ineligible",
                vec!["incompatible_trust"],
                true,
            ),
            (
                Trust::ConfinedAdapter,
                true,
                Some(valid_pins.as_str()),
                "ineligible",
                vec!["static_execution"],
                false,
            ),
            (
                Trust::ConfinedAdapter,
                false,
                Some("{}"),
                "incomplete",
                vec!["source_inventory"],
                true,
            ),
        ];

        for (trust, static_exec, pins, exp_status, exp_reasons, exp_ses) in cases {
            let pc = build_admitted(&program, &policy, trust);
            let summary = summarize_web_fetch_profile_from_checked(&pc.checked, static_exec, pins);
            let report = build_ses_report(&pc, static_exec, &empty_artifacts(), pins).unwrap();
            let parsed = Report::parse(&serde_json::to_string(&report).unwrap()).unwrap();

            assert_eq!(summary.status, exp_status);
            assert_eq!(
                summary.reasons,
                exp_reasons
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect::<Vec<_>>()
            );
            assert_eq!(summary.ses_required, exp_ses);
            assert_eq!(summary.scope, parsed.scope);
            assert_eq!(summary.status, report_status_str(parsed.status));
            assert_eq!(summary.reasons, report_reason_strs(&parsed.reasons));
            assert_eq!(summary.assumptions, parsed.assumptions);
        }

        // Direct parity against `fetch_profile::emit` (default built-in source_pins).
        let mut artifacts = empty_artifacts();
        fetch_profile::emit(&probe_pc.checked, false, &mut artifacts).unwrap();
        let emitted = Report::parse(&artifacts.files[fetch_profile::FILE]).unwrap();
        let summary_default =
            summarize_web_fetch_profile_from_checked(&probe_pc.checked, false, None);
        assert_eq!(summary_default.scope, emitted.scope);
        assert_eq!(summary_default.status, report_status_str(emitted.status));
        assert_eq!(
            summary_default.reasons,
            report_reason_strs(&emitted.reasons)
        );
        assert_eq!(summary_default.assumptions, emitted.assumptions);
    }

    #[test]
    fn summarize_web_fetch_profile_handles_unavailable_admission_and_host_legacy_rules() {
        let program = parser::parse(NEUTRAL_SOURCE).unwrap();
        let policy = neutral_policy();
        let probe_pc = build_admitted(&program, &policy, Trust::ConfinedAdapter);
        let valid_pins = matching_pins_from(&probe_pc);

        // 1. No admission evidence, clean program (zero neutral bindings), valid pins -> Incomplete (NOT applicable_conditional).
        let plain_app = r#"app "Plain" {
            layout main;
            actor main {
                state label:text = "ok";
                view { <p>{label}</p> }
            }
        }"#;
        let plain_policy: Policy = serde_json::from_value(json!({
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "actors": { "main": { "reads": [], "uses": [] } },
            "operations": {},
            "providers": {}
        }))
        .unwrap();
        let plain_program = parser::parse(plain_app).unwrap();
        let unchecked_neutral =
            crate::check::check_profile(&plain_program, &plain_policy, Profile::Uix1).unwrap();
        let sum_valid =
            summarize_web_fetch_profile_from_checked(&unchecked_neutral, false, Some(&valid_pins));
        assert_eq!(sum_valid.scope, SCOPE_SES);
        assert_eq!(sum_valid.status, "incomplete");
        assert!(sum_valid.ses_required);
        assert_eq!(
            sum_valid.reasons,
            vec![PROVIDER_ADMISSION_UNAVAILABLE_REASON.to_owned()]
        );
        assert_eq!(
            sum_valid.assumptions,
            SES_ASSUMPTIONS
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>()
        );
        assert!(
            sum_valid
                .claim_summary
                .contains("provider-neutral admission evidence")
        );

        // 2. No admission evidence + invalid pins -> Incomplete with both machine reasons.
        let sum_stale =
            summarize_web_fetch_profile_from_checked(&unchecked_neutral, false, Some("{}"));
        assert_eq!(sum_stale.status, "incomplete");
        assert_eq!(
            sum_stale.reasons,
            vec![
                PROVIDER_ADMISSION_UNAVAILABLE_REASON.to_owned(),
                "source_inventory".to_owned(),
            ]
        );

        // 3. No admission evidence + static_execution -> Ineligible (`static_execution`).
        let sum_static =
            summarize_web_fetch_profile_from_checked(&unchecked_neutral, true, Some(&valid_pins));
        assert_eq!(sum_static.status, "ineligible");
        assert!(!sum_static.ses_required);
        assert_eq!(sum_static.reasons, vec!["static_execution".to_owned()]);

        // 4. Unmapped host adapter (`session_info`) and legacy transport via pure classifier.
        let unmapped = summarize_ses_classification(&classify_ses_inputs(
            false,
            None::<std::iter::Empty<Trust>>,
            [Some("session_info")],
            false,
            true,
        ));
        assert_eq!(unmapped.status, "ineligible");
        assert_eq!(unmapped.reasons, vec!["unmapped_host".to_owned()]);

        let legacy = summarize_ses_classification(&classify_ses_inputs(
            false,
            None::<std::iter::Empty<Trust>>,
            std::iter::empty::<Option<&str>>(),
            true,
            true,
        ));
        assert_eq!(legacy.status, "ineligible");
        assert_eq!(legacy.reasons, vec!["legacy_transport".to_owned()]);
    }

    #[test]
    fn compile_summary_web_uses_compiler_classifier_and_preserves_wasm_path() {
        let app = r#"app "Minimal" {
            layout main;
            actor main {
                state label:text = "ok";
                view { <p>{label}</p> }
            }
        }"#;
        let clean_policy = json!({
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "actors": { "main": { "reads": [], "uses": [] } },
            "operations": {},
            "providers": {}
        })
        .to_string();

        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", app).unwrap();
        snap.set_policy(Some("policy.json"), clean_policy).unwrap();
        snap.set_entry("app.wodget").unwrap();

        let mut cache = AnalysisCache::new();
        let web_sum = compile_summary(&snap, &mut cache, CompileTarget::Web, false).unwrap();
        assert_eq!(web_sum.fetch_profile.scope, SCOPE_SES);
        assert_eq!(web_sum.fetch_profile.status, "incomplete");
        assert!(web_sum.fetch_profile.ses_required);
        assert!(
            web_sum
                .fetch_profile
                .reasons
                .iter()
                .any(|r| r == PROVIDER_ADMISSION_UNAVAILABLE_REASON)
        );
        assert_eq!(
            web_sum.fetch_profile.assumptions,
            SES_ASSUMPTIONS
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>()
        );

        // Unmapped host adapter (`session_info`) in CompileTarget::Web -> Ineligible (`unmapped_host`).
        let host_app = r#"app "Host Session" {
            layout main;
            record Empty {}
            record Session { available: bool; principal: text; name: text; }
            capability whoami query(Empty) -> Session;
            actor main {
                uses whoami;
                state authed:bool = false;
                action load() {
                    await settled res = whoami(Empty {});
                    match(res) {
                        Returned(info) => { set authed = info.available; }
                        Failed(e) => {}
                        Cancelled => {}
                        Unknown(r) => {}
                    }
                }
                view { <button on:click={load()}>Check</button> }
            }
        }"#;
        let host_policy = json!({
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "records": {
                "Empty": {},
                "Session": { "available": "bool", "principal": "text", "name": "text" }
            },
            "actors": { "main": { "reads": [], "uses": ["whoami"] } },
            "operations": { "whoami": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "Session" }, "binding": "sess" } },
            "providers": { "sess": { "transport": "host", "adapter": "session_info", "configuration": { "mode": "synthetic" } } }
        })
        .to_string();
        let mut host_snap = WorkspaceSnapshot::new();
        host_snap.set_file("app.wodget", host_app).unwrap();
        host_snap
            .set_policy(Some("policy.json"), host_policy)
            .unwrap();
        host_snap.set_entry("app.wodget").unwrap();
        let host_web = compile_summary(&host_snap, &mut cache, CompileTarget::Web, false).unwrap();
        assert_eq!(host_web.fetch_profile.status, "ineligible");
        assert!(
            host_web
                .fetch_profile
                .reasons
                .iter()
                .any(|r| r == "unmapped_host")
        );

        // Legacy JSON transport in CompileTarget::Web -> Ineligible (`legacy_transport`).
        let legacy_policy = json!({
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "actors": { "main": { "reads": [], "uses": ["echo"] } },
            "operations": { "echo": { "kind": "query", "input": "text", "output": "text", "binding": "legacy_api" } },
            "providers": { "legacy_api": { "transport": "json", "path": "/api/echo" } }
        })
        .to_string();
        let mut legacy_snap = WorkspaceSnapshot::new();
        legacy_snap.set_file("app.wodget", NEUTRAL_SOURCE).unwrap();
        legacy_snap
            .set_policy(Some("policy.json"), legacy_policy)
            .unwrap();
        legacy_snap.set_entry("app.wodget").unwrap();
        let legacy_web =
            compile_summary(&legacy_snap, &mut cache, CompileTarget::Web, false).unwrap();
        assert_eq!(legacy_web.fetch_profile.status, "ineligible");
        assert!(
            legacy_web
                .fetch_profile
                .reasons
                .iter()
                .any(|r| r == "legacy_transport")
        );

        // WASM target reporting path remains intact.
        let wasm_sum = compile_summary(&snap, &mut cache, CompileTarget::Wasm, true).unwrap();
        assert_eq!(wasm_sum.fetch_profile.scope, SCOPE_WASM);
        assert!(!wasm_sum.fetch_profile.ses_required);
        assert_eq!(
            wasm_sum.fetch_profile.assumptions,
            WASM_ASSUMPTIONS
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>()
        );
    }
}
