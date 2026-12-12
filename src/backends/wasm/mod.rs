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

pub mod bundle;
pub mod dom_shell;
pub mod ir_encode;
pub mod manifest;

pub use bundle::{WasmBundle, WasmEmitOptions, emit_bundle, emit_css, emit_index_html};
pub use dom_shell::DomShellFeatures;
pub use ir_encode::{WIR_MAGIC, WIR_VERSION, encode_checked, encode_program, encode_wir};
pub use manifest::{
    ArtifactDigest, CapabilityBindingEntry, CapabilityManifest, DerivedBroker,
    FlowContractManifest, HostOpConfig, MANIFEST_SCHEMA_VERSION, RouteRule, RuntimeRefs,
    WasmManifest, WireFieldRule, WireGrant, WirePlan, derive_broker,
};

use crate::{
    Diagnostic,
    backends::web::profile::Profile,
    check::{self, Checked, ContractFailure, ContractOptions, Policy},
    modules::LinkedProgram,
    parser,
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
