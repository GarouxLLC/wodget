//! Pure web backend. Public entry points require the checker-issued AST wrapper.
//! Internal target modules cannot admit unchecked source or perform filesystem IO.
mod anchors;
mod assets;
mod base;
mod editor_anchors;
pub use base::ApplicationBase;
pub(crate) mod activation;
mod bootstrap;
pub(crate) mod control_invalid;
mod controls;
pub mod countdown;
mod css;
mod dialogs;
mod document_editor;
mod document_editor_controller;
mod document_editor_dom;
mod document_editor_runtime;
mod document_links;
mod document_outline;
mod document_reader;
mod document_reader_v2;
mod documents;
mod dom;
mod drag;
pub mod embed;
mod focus;
mod focus_effects;
mod focus_restoration;
mod focus_runtime;
mod formatting;
mod host;
pub(crate) mod host_adapters;
pub(crate) mod html;
pub(crate) mod interaction_services;
mod javascript;
mod lowering;
pub(crate) mod native;
mod native_aria;
mod native_dates;
pub(crate) mod native_range;
mod native_runtime;
pub(crate) mod native_selection;
pub mod navigation;
mod navigation_runtime;
pub mod observations;
mod patch;
pub mod profile;
mod recovery;
mod reference_admission;
mod references;
mod runtime_schemas;
mod service_contracts;
mod services;
pub mod static_execution;
mod timers;
pub(crate) mod typed_styles;
mod view_services;

use crate::{artifacts::Artifacts, check::Checked};
use std::collections::BTreeMap;

/// The file that records which flow contract this compilation was given and
/// its status.
pub(crate) const FLOW_EVIDENCE_FILE: &str = "flow-contract.evidence.json";

/// Flow contract evidence: the identity of the contract the compilation was
/// given (the empty contract when none was) and its status. `checked` says
/// the contract's rules were checked against this program. It does not say
/// the program is safe, and `not_requested` says no rule was checked.
pub(crate) fn insert_flow_evidence(checked: &Checked<'_>, files: &mut BTreeMap<String, String>) {
    let status = checked
        .flow_contract()
        .status
        .expect("a checked program has a flow contract status");
    files.insert(
        FLOW_EVIDENCE_FILE.into(),
        serde_json::json!({
            "schema_version": 2,
            "contract_identity": checked.flow_contract_identity(),
            "status": status.name()
        })
        .to_string(),
    );
}

/// Optional host presentation supplied by trusted Rust application code.
/// These are raw HTML/CSS fragments, never unchecked DSL content or user input.
/// A shell may include an element with `data-web-status` for runtime messages.
/// In UIX, host chrome MUST use only reserved `lab-*` classes/IDs (or the
/// reserved app/flow-inspector IDs) and never `data-selected`. Nonreserved
/// class/ID markers are checked as actor-local CSS anchors. This raw trusted
/// boundary does not parse or sanitize fragments; violating its structural
/// contract invalidates the UIX selector confinement checks.
#[derive(Default)]
pub struct Chrome {
    pub before_app: String,
    pub after_app: String,
    pub css: String,
}

/// Emit an application without demo branding.
pub fn emit(checked: &Checked<'_>) -> Artifacts {
    emit_with_chrome(checked, &Chrome::default())
}

pub fn emit_at(checked: &Checked<'_>, base: &ApplicationBase) -> Artifacts {
    emit_with_chrome_at(checked, &Chrome::default(), base)
}

/// Emit the same checked application with an optional trusted host shell.
pub fn emit_with_chrome(checked: &Checked<'_>, chrome: &Chrome) -> Artifacts {
    emit_with_chrome_at(checked, chrome, &ApplicationBase::default())
}

pub fn emit_with_chrome_at(
    checked: &Checked<'_>,
    chrome: &Chrome,
    base: &ApplicationBase,
) -> Artifacts {
    checked
        .limits
        .run(|| emit_with_chrome_at_scoped(checked, chrome, base))
}
fn emit_with_chrome_at_scoped(
    checked: &Checked<'_>,
    chrome: &Chrome,
    base: &ApplicationBase,
) -> Artifacts {
    let mut files = BTreeMap::new();
    insert_flow_evidence(checked, &mut files);
    formatting::artifacts(checked, &mut files);
    if base.as_str() != "/" {
        files.insert(
            "application.json".into(),
            serde_json::json!({"schema_version":1,"base":base.as_str()}).to_string(),
        );
    }
    files.insert(
        "features.json".into(),
        serde_json::to_string_pretty(&checked.features).expect("features serialization"),
    );
    files.insert("index.html".into(), html::emit_at(checked, chrome, base));
    files.insert("app.css".into(), css::emit(checked, &chrome.css));
    files.insert(
        "app.js".into(),
        javascript::emit_mode_at(checked, false, base),
    );
    let routes = navigation::plans(checked);
    if !routes.is_empty() {
        files.insert(
            "routes.json".into(),
            serde_json::to_string_pretty(&routes).expect("routes serialization"),
        );
    }
    files.insert(
        "ses.js".into(),
        include_str!("../../../vendor/ses-2.3.0.umd.min.js").into(),
    );
    files.insert(
        "ast.json".into(),
        serde_json::to_string_pretty(&checked.program).expect("AST serialization"),
    );
    files.insert(
        "ir.json".into(),
        serde_json::to_string_pretty(&checked.ir).expect("typed IR serialization"),
    );
    let mut artifacts = Artifacts {
        limits: checked.limits.clone(),
        files,
        binary_files: BTreeMap::new(),
        warnings: checked.warnings.clone(),
    };
    if !checked.assets.manifest.assets.is_empty() {
        checked
            .assets
            .clone()
            .insert_into(&mut artifacts)
            .expect("checked asset package and fixed backend paths");
    }
    artifacts
}

pub(crate) mod admission;
pub mod styles;
