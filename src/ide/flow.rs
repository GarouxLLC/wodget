//! Flow-contract endpoint enumeration, full v1/v2 checking, and exact witness explanation.

use crate::{
    ast::{OperationKind, Type},
    backends::web::profile::Profile,
    check::{Checked, ContractOptions, Policy},
    flow_contract::{
        self, Contract, HostEffect, LifecyclePort, PortRole, ResultPort, Segment,
        analysis::{
            Inputs as FlowInputs, Limits as FlowLimits, PreparedFlowAnalysis, WitnessExplanation,
            WitnessSinkClass, explain_rule, has_matching_rule, record_site_collection,
        },
        kernel::Step,
        lower::{DocumentUse, Place},
        sites,
        vocabulary::{DependencyKind, operation_kind, port_role},
    },
    ide::{
        cache::AnalysisCache,
        diagnostics::diagnostic_span,
        snapshot::WorkspaceSnapshot,
        types::{
            IdeDiagnostic, IdeError, IdeSeverity, IdeSpan, compute_diagnostic_id, format_type,
        },
    },
    language::{
        modules,
        source::{SourceFile, is_source_path},
    },
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[doc(hidden)]
pub use crate::flow_contract::analysis::{
    FlowPrepCounts, flow_prep_counts, reset_flow_prep_counts,
};

/// Filter for [`list_flow_endpoints`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowEndpointFilter {
    #[default]
    All,
    Source,
    Sink,
}

impl FlowEndpointFilter {
    pub fn parse(raw: &str) -> Result<Self, IdeError> {
        match raw {
            "all" => Ok(Self::All),
            "source" => Ok(Self::Source),
            "sink" => Ok(Self::Sink),
            _ => Err(IdeError::new(
                "INVALID_ENDPOINT_FILTER",
                format!("unknown endpoint filter `{raw}`; expected all, source, or sink"),
            )),
        }
    }
}

/// One valid flow-contract endpoint with a canonical `schema_version: 2` JSON node snippet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowEndpointEntry {
    pub suggested_id: String,
    pub direction: String,
    pub category: String,
    pub endpoint_kind: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    pub node_snippet: serde_json::Value,
}

/// Output of [`list_flow_endpoints`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowEndpointsResult {
    pub schema_version: u64,
    pub entry: String,
    pub endpoints: Vec<FlowEndpointEntry>,
    pub state_fields: Vec<StateFieldEndpoint>,
}

/// Actor local state summary (informational; flow contracts anchor on `user_input` sites).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateFieldEndpoint {
    pub actor: String,
    pub state: String,
    pub ty: String,
}

/// Node resolution/usage entry returned by [`check_flow_contract`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowNodeStatus {
    pub id: String,
    pub kind: String,
    pub used: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unresolved: Option<String>,
}

/// Rule verdict returned by [`check_flow_contract`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowRuleStatus {
    pub id: String,
    pub from: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow: Option<Vec<String>>,
    pub grouped: bool,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependency: Option<String>,
}

/// Output of [`check_flow_contract`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowCheckResult {
    pub passed: bool,
    pub status: String,
    pub schema_version: u64,
    pub contract_identity: String,
    pub nodes: Vec<FlowNodeStatus>,
    pub rules: Vec<FlowRuleStatus>,
    pub graph_nodes: usize,
    pub graph_edges: usize,
    pub propagations: usize,
    pub diagnostics: Vec<IdeDiagnostic>,
}

/// One ordered hop in a dependency witness chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplanationHop {
    pub step_index: usize,
    pub file: String,
    pub line: usize,
    pub column: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<IdeSpan>,
    pub expression_or_statement: String,
    pub from_place: String,
    pub to_place: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor_or_store_transition: Option<String>,
    pub dependency: String,
}

/// Actionable remediation option for a flow violation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowRemediation {
    pub kind: String,
    pub title: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json_snippet: Option<serde_json::Value>,
}

/// Output of [`explain_flow_violation`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowViolationExplanation {
    pub rule_id: String,
    pub from: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    pub rule_kind: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependency: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub classification: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sink_description: Option<String>,
    pub message: String,
    pub hops: Vec<ExplanationHop>,
    pub remediations: Vec<FlowRemediation>,
}

/// Enumerates every valid flow-contract endpoint for the workspace program with
/// exact canonical `schema_version: 2` JSON node snippets.
pub fn list_flow_endpoints(
    snapshot: &WorkspaceSnapshot,
    _cache: &mut AnalysisCache,
    filter: FlowEndpointFilter,
) -> Result<FlowEndpointsResult, IdeError> {
    let entry = snapshot
        .resolved_entry()
        .ok_or_else(|| IdeError::new("ENTRY_MISSING", "no entrypoint found in workspace"))?;
    let wodget_sources = snapshot.effective_source_files();
    let linked = snapshot
        .limits()
        .run(|| modules::link(&entry, &wodget_sources))
        .map_err(|d| IdeError::new(d.code, d.message))?;

    let mut program_for_sites = linked.program.clone();
    record_site_collection();
    let collected_sites =
        sites::collect(&mut program_for_sites).map_err(|d| IdeError::new(d.code, d.message))?;

    let policy_opt = snapshot
        .effective_policy()
        .and_then(|raw| Policy::from_json(raw).ok());

    let include_sources = matches!(filter, FlowEndpointFilter::All | FlowEndpointFilter::Source);
    let include_sinks = matches!(filter, FlowEndpointFilter::All | FlowEndpointFilter::Sink);

    let mut endpoints = Vec::new();

    // 1. User-input sources (`input="..."`).
    if include_sources {
        for input_id in collected_sites.declared().keys() {
            let suggested_id = sanitize_node_id(&format!("input_{input_id}"));
            endpoints.push(FlowEndpointEntry {
                suggested_id: suggested_id.clone(),
                direction: "source".into(),
                category: "user_input".into(),
                endpoint_kind: "user_input".into(),
                description: format!("user_input {input_id}"),
                ty: None,
                node_snippet: serde_json::json!({
                    "id": suggested_id,
                    "kind": "source",
                    "endpoint": {
                        "kind": "user_input",
                        "input": input_id,
                        "field_path": []
                    }
                }),
            });
        }
    }

    // 2. Store-write capabilities (`capability NAME writes store.field;`).
    for cap in &linked.program.capabilities {
        let field_ty = linked
            .program
            .data
            .iter()
            .find(|s| s.name == cap.store)
            .and_then(|s| s.fields.iter().find(|f| f.name == cap.field))
            .map(|f| format_type(&f.ty));

        if include_sinks {
            let arg_id = sanitize_node_id(&format!("cap_{}", cap.name));
            endpoints.push(FlowEndpointEntry {
                suggested_id: arg_id.clone(),
                direction: "sink".into(),
                category: "store_write".into(),
                endpoint_kind: "capability_argument".into(),
                description: format!(
                    "store_write capability {} -> {}.{}",
                    cap.name, cap.store, cap.field
                ),
                ty: field_ty.clone(),
                node_snippet: serde_json::json!({
                    "id": arg_id,
                    "kind": "sink",
                    "endpoint": {
                        "kind": "capability_argument",
                        "capability": cap.name,
                        "field_path": []
                    }
                }),
            });
            let occ_id = sanitize_node_id(&format!("occ_{}", cap.name));
            endpoints.push(FlowEndpointEntry {
                suggested_id: occ_id.clone(),
                direction: "sink".into(),
                category: "capability_occurrence".into(),
                endpoint_kind: "capability_occurrence".into(),
                description: format!("invocation occurrence of capability {}", cap.name),
                ty: None,
                node_snippet: serde_json::json!({
                    "id": occ_id,
                    "kind": "sink",
                    "endpoint": {
                        "kind": "capability_occurrence",
                        "capability": cap.name
                    }
                }),
            });
        }
    }

    // 3. Operations (`query`, `mutation`, `stream`, `view`).
    let mut record_fields: BTreeMap<String, Vec<(String, Type)>> = BTreeMap::new();
    for rec in &linked.program.records {
        record_fields.insert(
            rec.name.clone(),
            rec.fields
                .iter()
                .map(|f| (f.name.clone(), f.ty.clone()))
                .collect(),
        );
    }
    if let Some(policy) = &policy_opt {
        for (rname, fields) in &policy.records {
            record_fields
                .entry(rname.clone())
                .or_insert_with(|| fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
        }
    }

    for op in &linked.program.operations {
        let fkind = operation_kind(op.kind);
        if include_sinks && port_role(fkind, LifecyclePort::Request) == PortRole::Sink {
            let arg_id = sanitize_node_id(&format!("cap_{}", op.name));
            endpoints.push(FlowEndpointEntry {
                suggested_id: arg_id.clone(),
                direction: "sink".into(),
                category: "capability".into(),
                endpoint_kind: "capability_argument".into(),
                description: format!("capability_argument {}", op.name),
                ty: Some(format_type(&op.input)),
                node_snippet: serde_json::json!({
                    "id": arg_id,
                    "kind": "sink",
                    "endpoint": {
                        "kind": "capability_argument",
                        "capability": op.name,
                        "field_path": []
                    }
                }),
            });
            // Top-level input record field endpoints for fine-grained allow_only rules.
            if let Type::Record(rname) = &op.input
                && let Some(fields) = record_fields.get(rname)
            {
                for (fname, fty) in fields {
                    let fid = sanitize_node_id(&format!("cap_{}_{fname}", op.name));
                    endpoints.push(FlowEndpointEntry {
                        suggested_id: fid.clone(),
                        direction: "sink".into(),
                        category: "capability".into(),
                        endpoint_kind: "capability_argument".into(),
                        description: format!("capability_argument {} [{fname}]", op.name),
                        ty: Some(format_type(fty)),
                        node_snippet: serde_json::json!({
                            "id": fid,
                            "kind": "sink",
                            "endpoint": {
                                "kind": "capability_argument",
                                "capability": op.name,
                                "field_path": [fname]
                            }
                        }),
                    });
                }
            }
            let occ_id = sanitize_node_id(&format!("occ_{}", op.name));
            endpoints.push(FlowEndpointEntry {
                suggested_id: occ_id.clone(),
                direction: "sink".into(),
                category: "capability_occurrence".into(),
                endpoint_kind: "capability_occurrence".into(),
                description: format!("capability_occurrence {}", op.name),
                ty: None,
                node_snippet: serde_json::json!({
                    "id": occ_id,
                    "kind": "sink",
                    "endpoint": {
                        "kind": "capability_occurrence",
                        "capability": op.name
                    }
                }),
            });
        }

        if include_sources {
            for (lport, rport) in [
                (LifecyclePort::Result, None),
                (LifecyclePort::Item, Some(ResultPort::Item)),
                (LifecyclePort::Error, Some(ResultPort::Error)),
                (LifecyclePort::Terminal, Some(ResultPort::Terminal)),
            ] {
                if let PortRole::Source { fields } = port_role(fkind, lport) {
                    let port_label = rport.map_or("result", ResultPort::name);
                    let src_id = sanitize_node_id(&format!("res_{}_{port_label}", op.name));
                    let mut ep = serde_json::json!({
                        "kind": "capability_result",
                        "capability": op.name,
                        "field_path": []
                    });
                    if let Some(p) = rport {
                        ep["port"] = serde_json::json!(p.name());
                    }
                    endpoints.push(FlowEndpointEntry {
                        suggested_id: src_id.clone(),
                        direction: "source".into(),
                        category: "capability_result".into(),
                        endpoint_kind: "capability_result".into(),
                        description: format!("capability_result {} {port_label}", op.name),
                        ty: fields.then(|| format_type(&op.output)),
                        node_snippet: serde_json::json!({
                            "id": src_id,
                            "kind": "source",
                            "endpoint": ep
                        }),
                    });
                }
            }
        }
    }

    // 4. Built-in host effects.
    if include_sinks {
        for &effect in HostEffect::ALL {
            let eff_id = sanitize_node_id(&format!("effect_{}", effect.name()));
            endpoints.push(FlowEndpointEntry {
                suggested_id: eff_id.clone(),
                direction: "sink".into(),
                category: "host_effect".into(),
                endpoint_kind: "host_effect".into(),
                description: format!("host_effect {}", effect.name()),
                ty: None,
                node_snippet: serde_json::json!({
                    "id": eff_id,
                    "kind": "sink",
                    "endpoint": {
                        "kind": "host_effect",
                        "effect": effect.name()
                    }
                }),
            });
        }
    }

    // 5. Actor state field summaries.
    let mut state_fields = Vec::new();
    for actor in &linked.program.actors {
        for st in &actor.state {
            state_fields.push(StateFieldEndpoint {
                actor: actor.name.clone(),
                state: st.field.name.clone(),
                ty: format_type(&st.field.ty),
            });
        }
    }

    Ok(FlowEndpointsResult {
        schema_version: flow_contract::contract::SCHEMA_VERSION_V2,
        entry,
        endpoints,
        state_fields,
    })
}

/// Runs full flow-contract analysis (`forbid` & `allow_only`, grouped `from`
/// per-source verdicts) against the current workspace snapshot.
pub fn check_flow_contract(
    snapshot: &WorkspaceSnapshot,
    _cache: &mut AnalysisCache,
    require_contract: bool,
) -> Result<FlowCheckResult, IdeError> {
    let entry = snapshot
        .resolved_entry()
        .ok_or_else(|| IdeError::new("ENTRY_MISSING", "no entrypoint found in workspace"))?;
    let policy_raw = snapshot
        .effective_policy()
        .ok_or_else(|| IdeError::new("POLICY_MISSING", "policy JSON is required"))?;
    let policy = Policy::from_json(policy_raw).map_err(|d| IdeError::new(d.code, d.message))?;

    let contract: Contract = match snapshot.effective_flow_contract() {
        Some(raw) => {
            flow_contract::parse(raw).map_err(|e| IdeError::new(e.code.name(), e.to_string()))?
        }
        None => {
            if require_contract {
                let err = flow_contract::require_contract(None).expect_err("required");
                return Err(IdeError::new(err.code, err.message));
            }
            Contract::empty()
        }
    };
    if require_contract {
        flow_contract::require_contract(Some(&contract))
            .map_err(|d| IdeError::new(d.code, d.message))?;
    }

    let effective_files = snapshot.effective_files();
    let wodget_sources: BTreeMap<String, String> = effective_files
        .iter()
        .filter(|(p, _)| is_source_path(p))
        .map(|(p, c)| (p.clone(), c.clone()))
        .collect();
    let source_map: BTreeMap<String, SourceFile> = effective_files
        .iter()
        .map(|(p, c)| (p.clone(), SourceFile::new(p.clone(), c)))
        .collect();

    let contract_identity = contract.identity();
    let schema_version = contract.schema_version();

    snapshot.limits().run(|| {
        let linked =
            modules::link(&entry, &wodget_sources).map_err(|d| IdeError::new(d.code, d.message))?;
        let options = ContractOptions::new(&contract);
        match linked.check_profile_with_contract(&policy, snapshot.profile(), options) {
            Ok(checked) => {
                let report = checked.flow_contract();
                Ok(report_to_result(
                    report,
                    schema_version,
                    contract_identity,
                    &entry,
                    &source_map,
                ))
            }
            Err(failure) => {
                if let Some(report) = failure.report {
                    Ok(report_to_result(
                        &report,
                        schema_version,
                        contract_identity,
                        &entry,
                        &source_map,
                    ))
                } else {
                    Err(IdeError::new(
                        failure.diagnostic.code,
                        failure.diagnostic.message,
                    ))
                }
            }
        }
    })
}

/// Prepares a single reusable [`PreparedFlowAnalysis`] for an already-checked
/// program, running `sites::collect` and `lower::lower` exactly once for all
/// witness explanations in this `(source, policy, contract, profile, limits)` pass.
pub(crate) fn prepare_flow_analysis_on_checked<'a>(
    program_for_sites: &crate::ast::Program,
    checked: &Checked<'_>,
    policy: &Policy,
    profile: Profile,
    contract: &'a Contract,
) -> Result<PreparedFlowAnalysis<'a>, IdeError> {
    let mut source_for_sites = program_for_sites.clone();
    record_site_collection();
    let collected_sites =
        sites::collect(&mut source_for_sites).map_err(|d| IdeError::new(d.code, d.message))?;

    let target = match profile {
        Profile::Legacy => &crate::backends::web::admission::TARGET,
        Profile::Uix1 => &crate::backends::web::native::TARGET,
    };
    let reader = |binding: &crate::providers::Binding, kind: OperationKind| {
        let effects = (target.document_effects)(binding, kind);
        DocumentUse {
            links: effects.reader_links,
            images: effects.images,
        }
    };

    let inputs = FlowInputs {
        contract,
        source: &checked.program,
        ir: &checked.ir,
        policy,
        bindings: &checked.deployment.operations,
        schemas: &checked.schemas,
        sites: &collected_sites,
        reader: &reader,
        asset_files: true,
        #[cfg(feature = "release-evidence")]
        capture: None,
    };

    PreparedFlowAnalysis::prepare(contract, &inputs, FlowLimits::default())
        .map_err(|d| IdeError::new(d.code, d.message))
}

/// Extracts the structured [`WitnessExplanation`] for a single rule against an
/// already-checked program, using the exact same [`PreparedFlowAnalysis`] code
/// path as batch IDE diagnostics quick-fixes.
pub(crate) fn explain_rule_on_checked(
    program_for_sites: &crate::ast::Program,
    checked: &Checked<'_>,
    policy: &Policy,
    profile: Profile,
    contract: &Contract,
    rule_id: &str,
    from: Option<&str>,
) -> Result<Option<WitnessExplanation>, IdeError> {
    if !contract.requests_analysis() || !has_matching_rule(contract, rule_id, from) {
        return Ok(None);
    }
    let mut source_for_sites = program_for_sites.clone();
    record_site_collection();
    let collected_sites =
        sites::collect(&mut source_for_sites).map_err(|d| IdeError::new(d.code, d.message))?;

    let target = match profile {
        Profile::Legacy => &crate::backends::web::admission::TARGET,
        Profile::Uix1 => &crate::backends::web::native::TARGET,
    };
    let reader = |binding: &crate::providers::Binding, kind: OperationKind| {
        let effects = (target.document_effects)(binding, kind);
        DocumentUse {
            links: effects.reader_links,
            images: effects.images,
        }
    };

    let inputs = FlowInputs {
        contract,
        source: &checked.program,
        ir: &checked.ir,
        policy,
        bindings: &checked.deployment.operations,
        schemas: &checked.schemas,
        sites: &collected_sites,
        reader: &reader,
        asset_files: true,
        #[cfg(feature = "release-evidence")]
        capture: None,
    };

    explain_rule(&inputs, FlowLimits::default(), rule_id, from)
        .map_err(|d| IdeError::new(d.code, d.message))
}

/// Extracts the exact dependency witness chain and actionable remediations for
/// a given `rule_id` (and optional `from` source ID for grouped rules).
pub fn explain_flow_violation(
    snapshot: &WorkspaceSnapshot,
    _cache: &mut AnalysisCache,
    rule_id: &str,
    from: Option<&str>,
) -> Result<FlowViolationExplanation, IdeError> {
    let entry = snapshot
        .resolved_entry()
        .ok_or_else(|| IdeError::new("ENTRY_MISSING", "no entrypoint found in workspace"))?;
    let policy_raw = snapshot
        .effective_policy()
        .ok_or_else(|| IdeError::new("POLICY_MISSING", "policy JSON is required"))?;
    let contract_raw = snapshot.effective_flow_contract().ok_or_else(|| {
        IdeError::new(
            "FLOW_CONTRACT_MISSING",
            "no flow contract JSON is configured in the workspace",
        )
    })?;

    let policy = Policy::from_json(policy_raw).map_err(|d| IdeError::new(d.code, d.message))?;
    let contract = flow_contract::parse(contract_raw)
        .map_err(|e| IdeError::new(e.code.name(), e.to_string()))?;

    let effective_files = snapshot.effective_files();
    let wodget_sources: BTreeMap<String, String> = effective_files
        .iter()
        .filter(|(p, _)| is_source_path(p))
        .map(|(p, c)| (p.clone(), c.clone()))
        .collect();

    snapshot.limits().run(|| {
        let linked =
            modules::link(&entry, &wodget_sources).map_err(|d| IdeError::new(d.code, d.message))?;
        // Check program without contract first to obtain checked IR, bindings, and schemas.
        let checked = linked
            .check_profile(&policy, snapshot.profile())
            .map_err(|d| IdeError::new(d.code, d.message))?;

        let explanation = explain_rule_on_checked(
            &linked.program,
            &checked,
            &policy,
            snapshot.profile(),
            &contract,
            rule_id,
            from,
        )?
        .ok_or_else(|| {
            IdeError::new(
                "RULE_NOT_FOUND",
                format!("flow contract has no rule `{rule_id}` matching the requested source"),
            )
        })?;

        let mut files_by_id: BTreeMap<usize, &SourceFile> = BTreeMap::new();
        for info in &linked.manifest.files {
            files_by_id.insert(info.id, &info.source);
        }

        let mut hops = Vec::with_capacity(explanation.hops.len());
        for (idx, hop) in explanation.hops.iter().enumerate() {
            let is_control = hop.steps.iter().any(|s| matches!(s, Step::Control));
            let (file, line, column, ide_span, excerpt) = match hop.span {
                Some(span) => {
                    let sf = span.file.and_then(|id| files_by_id.get(&id).copied());
                    let file_path = sf
                        .map(|s| s.path().to_owned())
                        .unwrap_or_else(|| entry.clone());
                    let ide_span = IdeSpan::from_ast_span(span, sf);
                    let snippet = sf
                        .map(|s| extract_source_excerpt(s, ide_span))
                        .unwrap_or_else(|| format_place(&hop.to_place));
                    (
                        file_path,
                        ide_span.start_line,
                        ide_span.start_col,
                        Some(ide_span),
                        snippet,
                    )
                }
                None => (
                    entry.clone(),
                    0,
                    0,
                    None,
                    format!(
                        "{} -> {}",
                        format_place(&hop.from_place),
                        format_place(&hop.to_place)
                    ),
                ),
            };
            let transition = describe_transition(&hop.from_place, &hop.to_place);
            hops.push(ExplanationHop {
                step_index: idx + 1,
                file,
                line,
                column,
                span: ide_span,
                expression_or_statement: excerpt,
                from_place: format_place(&hop.from_place),
                to_place: format_place(&hop.to_place),
                actor_or_store_transition: transition,
                dependency: if is_control { "control" } else { "value" }.into(),
            });
        }

        let classification = explanation.sink_class.map(|c| {
            match c {
                WitnessSinkClass::Payload => "payload",
                WitnessSinkClass::CapabilityOccurrence => "capability_occurrence",
                WitnessSinkClass::ListStructure => "list_structure",
                WitnessSinkClass::DirectEffect => "direct_effect",
            }
            .to_owned()
        });

        let remediations = build_remediations(&explanation);

        Ok(FlowViolationExplanation {
            rule_id: explanation.rule_id,
            from: explanation.from,
            to: explanation.to,
            rule_kind: explanation.rule_kind.to_owned(),
            status: explanation.status.name().to_owned(),
            dependency: explanation.dependency.map(|d| d.name().to_owned()),
            classification,
            sink_description: explanation.sink_description,
            message: explanation.message,
            hops,
            remediations,
        })
    })
}

fn report_to_result(
    report: &flow_contract::analysis::Report,
    schema_version: u64,
    contract_identity: String,
    default_file: &str,
    source_map: &BTreeMap<String, SourceFile>,
) -> FlowCheckResult {
    let nodes = report
        .nodes
        .iter()
        .map(|n| FlowNodeStatus {
            id: n.id.clone(),
            kind: n.kind.name().to_owned(),
            used: n.used,
            unresolved: n.unresolved.map(|u| u.name().to_owned()),
        })
        .collect();
    let rules = report
        .rules
        .iter()
        .map(|r| FlowRuleStatus {
            id: r.id.clone(),
            from: r.from.clone(),
            to: (!r.to.is_empty()).then(|| r.to.clone()),
            allow: r.allow.as_ref().map(|a| a.to_vec()),
            grouped: r.grouped,
            status: r.status.name().to_owned(),
            dependency: r.dependency.map(|d| d.name().to_owned()),
        })
        .collect();
    let mut occurrence_counts: BTreeMap<(String, String, usize, usize, String), usize> =
        BTreeMap::new();
    let diagnostics = report
        .diagnostics
        .iter()
        .map(|d| {
            let file = d
                .source
                .as_deref()
                .filter(|s| *s != "input.ifc")
                .unwrap_or(default_file)
                .to_owned();
            let sf = source_map.get(&file);
            let span = diagnostic_span(d, sf);
            let key = (
                file.clone(),
                d.code.clone(),
                span.start_byte,
                span.end_byte,
                d.message.clone(),
            );
            let occ = *occurrence_counts
                .entry(key)
                .and_modify(|c| *c += 1)
                .or_insert(0);
            let diagnostic_id = compute_diagnostic_id(
                &contract_identity,
                &file,
                IdeSeverity::Error,
                &d.code,
                span,
                &d.message,
                occ,
            );
            IdeDiagnostic {
                wcag_sc: Vec::new(),
                quick_fix: None,
                diagnostic_id,
                code: d.code.clone(),
                severity: IdeSeverity::Error,
                file,
                span,
                message: d.message.clone(),
                related: Vec::new(),
                expected: None,
                actual: None,
                candidates: Vec::new(),
                quick_fixes: Vec::new(),
            }
        })
        .collect();
    let passed = report.status.is_some() && report.diagnostics.is_empty();
    let status = report.status.map_or("violated", |s| s.name()).to_owned();

    FlowCheckResult {
        passed,
        status,
        schema_version,
        contract_identity,
        nodes,
        rules,
        graph_nodes: report.work.graph_nodes,
        graph_edges: report.work.graph_edges,
        propagations: report.work.propagations,
        diagnostics,
    }
}

fn format_place(place: &Place) -> String {
    match place {
        Place::State { actor, name, .. } => format!("state:{actor}.{name}"),
        Place::Store(s) => format!("store:{s}"),
        Place::Member {
            actor,
            owner,
            member,
        } => format!("member:{actor}.{owner}.{member}"),
        Place::Request { actor, capability } => format!("request:{actor}->{capability}"),
        Place::RequestPayload { actor, capability } => {
            format!("request_payload:{actor}->{capability}")
        }
        Place::RequestListStructure { actor, capability } => {
            format!("request_list_structure:{actor}->{capability}")
        }
        Place::RequestOccurrence { actor, capability } => {
            format!("request_occurrence:{actor}->{capability}")
        }
        Place::Port {
            actor,
            capability,
            port,
        } => format!("port:{actor}:{capability}.{}", port.name()),
        Place::Called { actor, action } => format!("action_called:{actor}.{action}"),
        Place::Parameter {
            actor,
            action,
            name,
        } => format!("param:{actor}.{action}.{name}"),
        Place::Site(id) => format!("user_input:{id}"),
        Place::Derived { actor, index } => format!("derived:{actor}#{index}"),
        Place::Effect(eff) => format!("host_effect:{}", eff.name()),
        Place::DirectEffect(eff) => format!("direct_effect:{}", eff.name()),
        Place::Preference(p) => format!("preference:{p}"),
        Place::Navigation => "channel:navigation".into(),
        Place::Layers => "channel:layers".into(),
        Place::Keys => "channel:keys".into(),
        Place::Focus => "channel:focus".into(),
        Place::Pointer => "channel:pointer".into(),
        Place::Scroll => "channel:scroll".into(),
        Place::Selection => "channel:selection".into(),
        Place::Layout => "channel:layout".into(),
        Place::Documents => "channel:documents".into(),
        Place::Lost => "lost".into(),
        Place::Unknown => "unknown".into(),
        Place::Temp(id) => format!("temp:{id}"),
    }
}

fn describe_transition(from: &Place, to: &Place) -> Option<String> {
    match (from, to) {
        (Place::Site(site), Place::State { actor, name, .. }) => Some(format!(
            "user input `{site}` bound into actor `{actor}` state `{name}`"
        )),
        (_, Place::Store(store_field)) => Some(format!("write to shared store `{store_field}`")),
        (Place::Store(store_field), Place::State { actor, .. })
        | (Place::Store(store_field), Place::Derived { actor, .. })
        | (Place::Store(store_field), Place::Request { actor, .. })
        | (Place::Store(store_field), Place::RequestPayload { actor, .. })
        | (Place::Store(store_field), Place::RequestOccurrence { actor, .. }) => Some(format!(
            "store relay `{store_field}` read by actor `{actor}`"
        )),
        (_, Place::RequestOccurrence { actor, capability }) => Some(format!(
            "actor `{actor}` triggers occurrence of `{capability}`"
        )),
        (_, Place::RequestListStructure { actor, capability }) => Some(format!(
            "actor `{actor}` leaks list cardinality/structure to `{capability}`"
        )),
        (_, Place::RequestPayload { actor, capability })
        | (_, Place::Request { actor, capability }) => {
            Some(format!("actor `{actor}` invokes capability `{capability}`"))
        }
        (_, Place::DirectEffect(eff)) | (_, Place::Effect(eff)) => {
            Some(format!("outward host effect `{}`", eff.name()))
        }
        _ => None,
    }
}

fn extract_source_excerpt(sf: &SourceFile, span: IdeSpan) -> String {
    let text = sf.text();
    if span.start_byte < span.end_byte && span.end_byte <= text.len() {
        let slice = text[span.start_byte..span.end_byte].trim();
        if !slice.is_empty() {
            return slice.chars().take(120).collect();
        }
    }
    let line_idx = span.start_line.saturating_sub(1);
    text.lines()
        .nth(line_idx)
        .map(|l| l.trim().chars().take(120).collect())
        .unwrap_or_default()
}

fn build_remediations(exp: &flow_contract::analysis::WitnessExplanation) -> Vec<FlowRemediation> {
    if exp.status != flow_contract::RuleStatus::Violated {
        return Vec::new();
    }
    let mut out = Vec::new();
    let is_control = exp.dependency == Some(DependencyKind::Control);

    // 1. Code-change remediation tailored to classification & dependency kind.
    let code_desc = match exp.sink_class {
        Some(WitnessSinkClass::CapabilityOccurrence) => {
            "Remove the sensitive condition/branch/loop controlling whether this capability is invoked, or move the invocation outside the sensitive control-flow guard."
        }
        Some(WitnessSinkClass::ListStructure) => {
            "Avoid filtering, sizing, or conditionally constructing the list passed to this capability using the restricted source (list cardinality leaks through RequestListStructure)."
        }
        Some(WitnessSinkClass::DirectEffect) => {
            "Remove the restricted source from the direct host effect (external link, route navigation, clipboard, preference, or asset request)."
        }
        _ if is_control => {
            "Eliminate the control-flow dependency (e.g., `if`/`match` branch on the restricted source) that guards writes or arguments reaching this sink."
        }
        _ => {
            "Stop passing the restricted source value (or derived fields/stores carrying it) into the disallowed capability argument."
        }
    };
    out.push(FlowRemediation {
        kind: "code_change".into(),
        title: "Break the disallowed flow in Wodget code".into(),
        description: code_desc.into(),
        json_snippet: None,
    });

    // 2. Narrow schema_version: 2 contract remediation snippet when an exact
    //    narrow endpoint is established (never emit over-broad `field_path: []`
    //    under structured-payload ambiguity or list-structure leaks).
    if !exp.sink_exact_narrow {
        return out;
    }
    if let Some(cap) = &exp.sink_capability {
        match exp.sink_class {
            Some(WitnessSinkClass::CapabilityOccurrence) => {
                let node_id = sanitize_node_id(&format!("allow_occ_{cap}"));
                out.push(FlowRemediation {
                    kind: "contract_allow_occurrence".into(),
                    title: format!("Explicitly permit invocation occurrence of `{cap}` (without permitting payload)"),
                    description: format!(
                        "Add a `capability_occurrence` sink node for `{cap}` and include `{node_id}` in the `allow_only` restriction."
                    ),
                    json_snippet: Some(serde_json::json!({
                        "schema_version": 2,
                        "node": {
                            "id": node_id,
                            "kind": "sink",
                            "endpoint": {
                                "kind": "capability_occurrence",
                                "capability": cap
                            }
                        },
                        "restriction_allow_entry": node_id
                    })),
                });
            }
            _ => {
                let field_path_json: Vec<serde_json::Value> = exp
                    .sink_field_path
                    .iter()
                    .map(|seg| match seg {
                        Segment::Field(name) => serde_json::json!(name),
                        Segment::Each => serde_json::json!({"each": true}),
                        Segment::Variant(name) => serde_json::json!({"variant": name}),
                    })
                    .collect();
                let node_id = sanitize_node_id(&format!("allow_{cap}"));
                out.push(FlowRemediation {
                    kind: "contract_allow_only".into(),
                    title: format!("Add narrow `allow_only` sink for `{cap}`"),
                    description: format!(
                        "If `{}` is intentionally permitted to reach `{cap}`, declare this sink node and add it to the rule's `allow` list.",
                        exp.from
                    ),
                    json_snippet: Some(serde_json::json!({
                        "schema_version": 2,
                        "node": {
                            "id": node_id,
                            "kind": "sink",
                            "endpoint": {
                                "kind": "capability_argument",
                                "capability": cap,
                                "field_path": field_path_json
                            }
                        },
                        "restriction": {
                            "id": exp.rule_id,
                            "from": exp.from,
                            "label": "allow_only",
                            "allow": [node_id]
                        }
                    })),
                });
            }
        }
    } else if let Some(effect) = exp.sink_host_effect {
        let node_id = sanitize_node_id(&format!("allow_effect_{}", effect.name()));
        out.push(FlowRemediation {
            kind: "contract_allow_only".into(),
            title: format!("Explicitly permit host_effect `{}`", effect.name()),
            description: format!(
                "Declare a `host_effect` sink node for `{}` and include it in `allow_only`.",
                effect.name()
            ),
            json_snippet: Some(serde_json::json!({
                "schema_version": 2,
                "node": {
                    "id": node_id,
                    "kind": "sink",
                    "endpoint": {
                        "kind": "host_effect",
                        "effect": effect.name()
                    }
                },
                "restriction_allow_entry": node_id
            })),
        });
    }

    out
}

fn sanitize_node_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || !out.as_bytes()[0].is_ascii_alphabetic() {
        out.insert(0, 'n');
    }
    out
}
