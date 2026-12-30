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
    BundleReadLock, DEFAULT_PIN_LEASE_TTL_SECS, GENERATION_ARCHIVE_EXT, GENERATION_ARCHIVE_MAGIC,
    GENERATION_PINS_DIR_NAME, GENERATION_PUBLISH_INTENT_FILE, GENERATION_STATE_FILE,
    GENERATION_STATE_SCHEMA_VERSION, GENERATIONS_DIR_NAME, GenerationArchive,
    GenerationArchiveEntry, GenerationArchiveIndex, GenerationState, MAX_PINNED_GENERATIONS,
    MAX_RETAINED_GENERATIONS, PendingCleanupEntry, PublishOutcome, RecoveryOutcome, WasmBundle,
    WasmEmitOptions, acquire_bundle_read_lock, active_bundle_root, emit_bundle,
    emit_bundle_with_approval, emit_css, emit_index_html, emit_stream_swap_mjs,
    emit_stream_swap_mjs_with_options, escape_json_for_html_script, generation_exists,
    is_generation_accessible, is_valid_generation_id, list_active_pinned_generations,
    needs_managed_recovery, open_generation_archive, pin_generation, pin_generation_ms,
    read_generation_entry, read_generation_state, recover_flat_from_active_generation,
    recover_managed_bundle, resolve_generation_archive_path, resolve_generation_dir,
    unpin_generation, verify_generation_archive_integrity,
};
pub use dom_shell::DomShellFeatures;
pub use ir_encode::{
    WIR_LAYOUT_VERSION, WIR_MAGIC, WIR_VERSION, encode_actor_slice, encode_actor_slice_default,
    encode_checked, encode_program, encode_wir,
};
pub use manifest::{
    ACTOR_CAP_HYDRATE, ACTOR_CAP_ISOLATED_BIND, ACTOR_CAP_NEEDS_WIR, ACTOR_CAP_SSR_HTML,
    ActorGrantEntry, ActorIsolationMode, ActorModuleRef, ArtifactDigest, CapabilityBindingEntry,
    CapabilityManifest, DEFAULT_MAX_RELAY_PASSES, DOM_VOCAB_ABI_VERSION, DerivedBroker,
    FlowContractManifest, HostOpConfig, LayoutManifestNode, MANIFEST_SCHEMA_VERSION,
    NeutralResponseCompletion, NeutralResponseRule, NeutralStreamLimits, QueryParamSpec,
    RELAY_KIND_INVALIDATION, RELAY_KIND_STORE, RUNTIME_ABI_VERSION, RUNTIME_CATALOG_SCHEMA_VERSION,
    RelayFlowEdge, RelayInvalidationEdge, RelayManifest, RelayStoreReadGrant, RelayStoreWriteGrant,
    RouteRule, RuntimeCatalog, RuntimeCatalogEntry, RuntimeRefs, SurfaceManifestEntry,
    WFRM_ABI_VERSION, WasmManifest, WireBodyPlan, WireFieldRule, WireGrant, WireParamMapping,
    WirePlan, WireRequestPlan, WireResponseRule, compute_required_capabilities, derive_broker,
    derive_broker_with_neutral, derive_relay_manifest, render_layout_html,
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
    let check_options = check::CheckOptions {
        strict_css: options.strict_css,
        require_wcag_aa: options.require_wcag_aa,
    };
    let checked = check::check_profile_with_options(&program, policy, profile, check_options)?;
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
    let check_options = check::CheckOptions {
        strict_css: options.strict_css,
        require_wcag_aa: options.require_wcag_aa,
    };
    let checked = match contract {
        Some(opts) => check::check_profile_with_contract_and_options(
            &program,
            policy,
            profile,
            opts,
            check_options,
        )?,
        None => check::check_profile_with_options(&program, policy, profile, check_options)
            .map_err(|diagnostic| ContractFailure {
                diagnostic,
                report: None,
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
    if options.strict_css {
        crate::css::strict::validate_program(&checked.checked.program)?;
    }
    if options.require_wcag_aa {
        let locale = policy
            .formatting
            .as_ref()
            .map(|f| f.locale.as_str())
            .unwrap_or("en");
        let (a11y_diags, _) = crate::analysis::a11y::analyse_ir(
            &checked.checked.program,
            &checked.checked.ir,
            locale,
            true,
        );
        if let Some(first) = a11y_diags.into_iter().next() {
            return Err(first);
        }
    }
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
    if options.strict_css {
        crate::css::strict::validate_program(&checked.checked.program).map_err(|diagnostic| {
            ContractFailure {
                diagnostic: locate_linked_diagnostic(diagnostic, linked),
                report: None,
            }
        })?;
    }
    if options.require_wcag_aa {
        let locale = policy
            .formatting
            .as_ref()
            .map(|f| f.locale.as_str())
            .unwrap_or("en");
        let (a11y_diags, _) = crate::analysis::a11y::analyse_ir(
            &checked.checked.program,
            &checked.checked.ir,
            locale,
            true,
        );
        if let Some(first) = a11y_diags.into_iter().next() {
            return Err(ContractFailure {
                diagnostic: locate_linked_diagnostic(first, linked),
                report: None,
            });
        }
    }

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
    bundle.refresh_published_files();
    bundle.manifest_json =
        serde_json::to_string_pretty(&bundle.manifest).map_err(|e| ContractFailure {
            diagnostic: Diagnostic::new("WASM_MANIFEST", e.to_string(), 0, 0),
            report: None,
        })?;
    Ok(bundle)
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

/// Emits a multi-file [`LinkedProgram`] WASM bundle (attaching `modules.json`)
/// from an already-checked [`Checked`] program without re-running type-checking
/// or flow-contract analysis.
pub fn emit_wasm_linked_checked(
    linked: &LinkedProgram,
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    let mut bundle = emit_bundle(checked, policy, options)?;
    let modules_json = serde_json::to_string_pretty(&linked.manifest)
        .map_err(|e| Diagnostic::new("WASM_MODULES", e.to_string(), 0, 0))?;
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
    bundle.refresh_published_files();
    bundle.manifest_json = serde_json::to_string_pretty(&bundle.manifest)
        .map_err(|e| Diagnostic::new("WASM_MANIFEST", e.to_string(), 0, 0))?;
    Ok(bundle)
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
    let check_options = check::CheckOptions {
        strict_css: options.strict_css,
        require_wcag_aa: options.require_wcag_aa,
    };
    let checked = match contract {
        Some(opts) => {
            linked.check_profile_with_contract_and_options(policy, profile, opts, check_options)?
        }
        None => linked
            .check_profile_with_options(policy, profile, check_options)
            .map_err(|diagnostic| ContractFailure {
                diagnostic,
                report: None,
            })?,
    };
    emit_wasm_linked_checked(linked, &checked, Some(policy), options).map_err(|diagnostic| {
        ContractFailure {
            diagnostic,
            report: None,
        }
    })
}
