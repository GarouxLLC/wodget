//! First-class WebAssembly compilation target for Wodget.
//!
//! Compiles checked Wodget programs directly into deterministic `WIR1` v4
//! binary IR (`app.wir` with deduplicated `StringTable`), compiled styles
//! (`app.css`), a modular feature-gated ES module DOM shell (`dom-shell.mjs`)
//! with dual injected WASM & JS capability support, optional standalone
//! `index.html` (`script-src 'self' 'wasm-unsafe-eval'`), and `manifest.json`
//! with SHA-256 digests, verified `fetch-boundary-checked` broker plans,
//! capability bindings, runtime profile (`core` vs `full`), and flow-contract
//! evidence.
//!
//! Emits ZERO `app.js` and ZERO `ses.js`.

pub use crate::providers::neutral::build::ValueProfile;
pub mod bundle;
pub mod dom_shell;
pub mod ir_encode;
pub mod manifest;

pub use bundle::{
    WasmBundle, WasmEmitOptions, emit_bundle, emit_bundle_with_approval, emit_css, emit_index_html,
    emit_stream_swap_mjs, emit_stream_swap_mjs_with_options, escape_json_for_html_script,
};
pub use dom_shell::DomShellFeatures;
pub use ir_encode::{
    WIR_LAYOUT_VERSION, WIR_MAGIC, WIR_VERSION, encode_actor_slice, encode_actor_slice_default,
    encode_checked, encode_program, encode_wir,
};
pub use manifest::{
    ActorGrantEntry, ActorModuleRef, ArtifactDigest, CapabilityBindingEntry, CapabilityManifest,
    DEFAULT_MAX_RELAY_PASSES, DerivedBroker, FlowContractManifest, HostOpConfig,
    LayoutManifestNode, MANIFEST_SCHEMA_VERSION, NeutralResponseCompletion, NeutralResponseRule,
    NeutralStreamLimits, QueryParamSpec, RELAY_KIND_INVALIDATION, RELAY_KIND_STORE, RelayFlowEdge,
    RelayInvalidationEdge, RelayManifest, RelayStoreReadGrant, RelayStoreWriteGrant, RouteRule,
    RuntimeRefs, SurfaceManifestEntry, WasmManifest, WireBodyPlan, WireFieldRule, WireGrant,
    WireParamMapping, WirePlan, WireRequestPlan, WireResponseRule, actor_needs_doc_engine,
    derive_broker, derive_broker_with_neutral, derive_relay_manifest, render_layout_html,
};

use crate::{
    Diagnostic,
    backends::web::profile::Profile,
    boundary::admission as boundary,
    check::{self, Checked, ContractFailure, ContractOptions, Policy},
    modules::LinkedProgram,
    parser,
    providers::neutral::admission as neutral_admission,
};

/// Emits a standalone WASM bundle (`app.wir`, `app.css`, `dom-shell.mjs`,
/// `index.html`, `manifest.json`) from a checker-issued [`Checked`] program.
pub fn emit(checked: &Checked<'_>) -> Result<WasmBundle, Diagnostic> {
    emit_bundle(checked, None, &WasmEmitOptions::default())
}

/// Emits an embeddable WASM module bundle (`app.wir`, `app.css`,
/// `dom-shell.mjs`, `manifest.json` — no `index.html`) from a checker-issued
/// [`Checked`] program.
pub fn emit_embed(checked: &Checked<'_>) -> Result<WasmBundle, Diagnostic> {
    emit_bundle(checked, None, &WasmEmitOptions::embed())
}

/// Emits a WASM bundle with explicit options and optional source [`Policy`]
/// (used to preserve exact provider binding names in `manifest.json`).
pub fn emit_with_options(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    emit_bundle(checked, policy, options)
}

/// Parses, checks, and compiles a single-file Wodget source string to a WASM
/// bundle with the given profile and options.
pub fn compile_wasm(
    source: &str,
    policy: &Policy,
    profile: Profile,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    let program = parser::parse(source)?;
    let checked = check::check_profile(&program, policy, profile)?;
    emit_bundle(&checked, Some(policy), options)
}

/// Parses, checks (including optional flow contract enforcement), and compiles
/// a single-file Wodget source string to a WASM bundle.
pub fn compile_wasm_with_contract(
    source: &str,
    policy: &Policy,
    profile: Profile,
    contract: Option<ContractOptions<'_>>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, ContractFailure> {
    let program = parser::parse(source).map_err(|diagnostic| ContractFailure {
        diagnostic,
        report: None,
    })?;
    let checked = match contract {
        Some(opts) => check::check_profile_with_contract(&program, policy, profile, opts)?,
        None => check::check_profile(&program, policy, profile).map_err(|diagnostic| {
            ContractFailure {
                diagnostic,
                report: None,
            }
        })?,
    };
    emit_bundle(&checked, Some(policy), options).map_err(|diagnostic| ContractFailure {
        diagnostic,
        report: None,
    })
}

/// Parses, checks, and compiles a single-file Wodget source string into an
/// embeddable WASM module bundle ready for host `mount()`.
pub fn compile_wasm_embed(
    source: &str,
    policy: &Policy,
    profile: Profile,
) -> Result<WasmBundle, Diagnostic> {
    compile_wasm(source, policy, profile, &WasmEmitOptions::embed())
}

/// Emits a WASM bundle from an independently admitted provider-neutral
/// [`neutral_admission::ProviderChecked`] program.
pub fn emit_neutral(
    checked: &neutral_admission::ProviderChecked<'_>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    bundle::emit_bundle_with_provider_checked(Some(checked), &checked.checked, None, None, options)
}

/// Parses, runs real provider-neutral admission against `inputs` and independent
/// operator `approval`, and compiles a single-file Wodget source string to a WASM
/// bundle (including `Transport::Neutral` broker routes & `ConfinedWasm` manifest pins).
pub fn compile_wasm_neutral(
    source: &str,
    policy: &Policy,
    profile: Profile,
    inputs: &neutral_admission::Inputs,
    approval: &boundary::Policy,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    let program = parser::parse(source)?;
    let checked = neutral_admission::check(&program, policy, profile, inputs, approval)?;
    bundle::emit_bundle_with_provider_checked(
        Some(&checked),
        &checked.checked,
        Some(policy),
        Some(approval),
        options,
    )
}

/// Runs real provider-neutral admission against `inputs` and independent operator
/// `approval`, and compiles a multi-file [`LinkedProgram`] into a WASM bundle,
/// attaching `modules.json`.
pub fn compile_wasm_neutral_linked(
    linked: &LinkedProgram,
    policy: &Policy,
    profile: Profile,
    inputs: &neutral_admission::Inputs,
    approval: &boundary::Policy,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    compile_wasm_neutral_linked_with_contract(
        linked, policy, profile, inputs, approval, None, options,
    )
    .map_err(|failure| failure.diagnostic)
}

/// Runs real provider-neutral admission against `inputs` and independent operator
/// `approval`, enforces an optional flow contract (`ContractOptions`) with
/// fail-closed semantics, compiles a multi-file [`LinkedProgram`] into a WASM
/// bundle (attaching `modules.json`), and verifies `AI-06` relay-table coverage
/// when `options.per_actor_isolation` is enabled.
pub fn compile_wasm_neutral_linked_with_contract(
    linked: &LinkedProgram,
    policy: &Policy,
    profile: Profile,
    inputs: &neutral_admission::Inputs,
    approval: &boundary::Policy,
    contract: Option<ContractOptions<'_>>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, ContractFailure> {
    let mut checked = neutral_admission::check(&linked.program, policy, profile, inputs, approval)
        .map_err(|diagnostic| ContractFailure {
            diagnostic: locate_linked_diagnostic(diagnostic, linked),
            report: None,
        })?;

    if let Some(opts) = contract {
        let mut source_for_sites = linked.program.clone();
        let sites =
            crate::flow_contract::sites::collect(&mut source_for_sites).map_err(|diagnostic| {
                ContractFailure {
                    diagnostic: locate_linked_diagnostic(diagnostic, linked),
                    report: None,
                }
            })?;
        let target = match profile {
            Profile::Legacy => &crate::backends::web::admission::TARGET,
            Profile::Uix1 => &crate::backends::web::native::TARGET,
        };
        let reader = |binding: &crate::providers::Binding, kind: crate::ast::OperationKind| {
            let effects = (target.document_effects)(binding, kind);
            crate::flow_contract::lower::DocumentUse {
                links: effects.reader_links,
                images: effects.images,
            }
        };
        let report = crate::flow_contract::analysis::analyse(
            &crate::flow_contract::analysis::Inputs {
                contract: opts.contract,
                source: &checked.checked.program,
                ir: &checked.checked.ir,
                policy,
                bindings: &checked.checked.deployment.operations,
                schemas: &checked.checked.schemas,
                sites: &sites,
                reader: &reader,
                asset_files: true,
                #[cfg(feature = "release-evidence")]
                capture: None,
            },
            opts.limits,
        )
        .map_err(|diagnostic| ContractFailure {
            diagnostic: locate_linked_diagnostic(diagnostic, linked),
            report: None,
        })?;
        if let Some(first) = report.diagnostics.first().cloned() {
            let mut located_report = report;
            located_report.diagnostics = located_report
                .diagnostics
                .into_iter()
                .map(|diagnostic| locate_linked_diagnostic(diagnostic, linked))
                .collect();
            return Err(ContractFailure {
                diagnostic: locate_linked_diagnostic(first, linked),
                report: Some(Box::new(located_report)),
            });
        }
        if report.status.is_none()
            || report
                .rules
                .iter()
                .any(|rule| rule.status != crate::flow_contract::RuleStatus::Passed)
        {
            return Err(ContractFailure {
                diagnostic: locate_linked_diagnostic(
                    Diagnostic::new(
                        "FLOW_CONTRACT_INCOMPLETE",
                        "flow contract analysis did not produce a passing verdict for every rule",
                        0,
                        0,
                    ),
                    linked,
                ),
                report: Some(Box::new(report)),
            });
        }
        checked.checked.flow_contract = report;
        checked.checked.flow_contract_identity = opts.contract.identity();
    }

    let mut bundle = bundle::emit_bundle_with_provider_checked(
        Some(&checked),
        &checked.checked,
        Some(policy),
        Some(approval),
        options,
    )
    .map_err(|diagnostic| ContractFailure {
        diagnostic: locate_linked_diagnostic(diagnostic, linked),
        report: None,
    })?;

    if options.per_actor_isolation {
        let relays = bundle.manifest.relays.as_ref().ok_or_else(|| ContractFailure {
            diagnostic: Diagnostic::new(
                "WASM_RELAY_COVERAGE",
                "per-actor isolation bundle is missing derived relay manifest for AI-06 coverage",
                0,
                0,
            ),
            report: None,
        })?;
        verify_relay_ai06_coverage(relays).map_err(|diagnostic| ContractFailure {
            diagnostic,
            report: None,
        })?;
    }

    let modules_json =
        serde_json::to_string_pretty(&linked.manifest).map_err(|e| ContractFailure {
            diagnostic: Diagnostic::new("WASM_MODULES", e.to_string(), 0, 0),
            report: None,
        })?;
    bundle.manifest.artifacts.insert(
        "modules.json".to_owned(),
        ArtifactDigest {
            bytes: modules_json.len(),
            sha256: crate::artifacts::digest(modules_json.as_bytes()),
        },
    );
    bundle
        .extra_text_files
        .insert("modules.json".to_owned(), modules_json);
    bundle.manifest_json =
        serde_json::to_string_pretty(&bundle.manifest).map_err(|e| ContractFailure {
            diagnostic: Diagnostic::new("WASM_MANIFEST", e.to_string(), 0, 0),
            report: None,
        })?;
    Ok(bundle)
}

/// Verifies `AI-06` broker-to-flow-graph relay coverage matching
/// `actor_broker_checked::relay::{check_store_grants_covered, check_invalidation_grants_covered}`:
/// every `declared ∩ approved` store write/read pair and every `declared ∩ approved`
/// query invalidation edge must appear in `relays.flow_graph_relays`.
fn verify_relay_ai06_coverage(relays: &RelayManifest) -> Result<(), Diagnostic> {
    for write in &relays.declared_writes {
        if !relays.approved_writes.contains(write) {
            continue;
        }
        for read in &relays.approved_reads {
            if read.store_id != write.store_id {
                continue;
            }
            let expected = RelayFlowEdge {
                kind: RELAY_KIND_STORE,
                writer_actor: write.writer_actor,
                reader_actor: read.reader_actor,
                channel_id: write.store_id,
                sub_id: write.field_id,
            };
            if !relays.flow_graph_relays.contains(&expected) {
                return Err(Diagnostic::new(
                    "WASM_RELAY_COVERAGE",
                    format!(
                        "AI-06 store relay coverage failed: writer actor {} -> reader actor {} on store {} field {} is missing from flow_graph_relays",
                        write.writer_actor, read.reader_actor, write.store_id, write.field_id
                    ),
                    0,
                    0,
                ));
            }
        }
    }
    for inv in &relays.declared_invalidations {
        if !relays.approved_invalidations.contains(inv) {
            continue;
        }
        let expected = RelayFlowEdge {
            kind: RELAY_KIND_INVALIDATION,
            writer_actor: inv.writer_actor,
            reader_actor: inv.reader_actor,
            channel_id: inv.op_id,
            sub_id: inv.query_id,
        };
        if !relays.flow_graph_relays.contains(&expected) {
            return Err(Diagnostic::new(
                "WASM_RELAY_COVERAGE",
                format!(
                    "AI-06 invalidation relay coverage failed: writer actor {} -> reader actor {} on op {} query {} is missing from flow_graph_relays",
                    inv.writer_actor, inv.reader_actor, inv.op_id, inv.query_id
                ),
                0,
                0,
            ));
        }
    }
    Ok(())
}

fn locate_linked_diagnostic(mut diagnostic: Diagnostic, linked: &LinkedProgram) -> Diagnostic {
    diagnostic = diagnostic
        .with_fallback_span(linked.program.span)
        .locate(&linked.program.sources);
    let files = &linked.manifest.files;
    for related in &mut diagnostic.related {
        if let Some(file) = files.iter().find(|file| Some(file.id) == related.file) {
            related.source = Some(file.path.clone());
            if let Some(range) = related.range
                && let Some((line, column)) = file.source.position(range.start)
            {
                related.line = line;
                related.column = column;
            }
        }
    }
    if let Some(file) = files.iter().find(|file| Some(file.id) == diagnostic.file) {
        diagnostic.source = Some(file.path.clone());
        if let Some(range) = diagnostic.range
            && let Some((line, column)) = file.source.position(range.start)
        {
            diagnostic.line = line;
            diagnostic.column = column;
        }
        diagnostic.file = Some(file.id);
    }
    diagnostic
}

/// Checks (with optional flow contract enforcement) and compiles a multi-file
/// [`LinkedProgram`] into a WASM bundle, attaching `modules.json`.
pub fn compile_wasm_linked(
    linked: &LinkedProgram,
    policy: &Policy,
    profile: Profile,
    contract: Option<ContractOptions<'_>>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, ContractFailure> {
    let checked = match contract {
        Some(opts) => linked.check_profile_with_contract(policy, profile, opts)?,
        None => linked
            .check_profile(policy, profile)
            .map_err(|diagnostic| ContractFailure {
                diagnostic,
                report: None,
            })?,
    };
    let mut bundle =
        emit_bundle(&checked, Some(policy), options).map_err(|diagnostic| ContractFailure {
            diagnostic,
            report: None,
        })?;
    let modules_json =
        serde_json::to_string_pretty(&linked.manifest).map_err(|e| ContractFailure {
            diagnostic: Diagnostic::new("WASM_MODULES", e.to_string(), 0, 0),
            report: None,
        })?;
    bundle.manifest.artifacts.insert(
        "modules.json".to_owned(),
        ArtifactDigest {
            bytes: modules_json.len(),
            sha256: crate::artifacts::digest(modules_json.as_bytes()),
        },
    );
    bundle
        .extra_text_files
        .insert("modules.json".to_owned(), modules_json);
    bundle.manifest_json =
        serde_json::to_string_pretty(&bundle.manifest).map_err(|e| ContractFailure {
            diagnostic: Diagnostic::new("WASM_MANIFEST", e.to_string(), 0, 0),
            report: None,
        })?;
    Ok(bundle)
}
