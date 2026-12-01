//! Pure native-view contract supplied by compilation orchestration.
use crate::{Diagnostic, ast::*};
pub(crate) struct Target {
    pub profile: crate::backends::web::profile::Profile,
    pub links: fn(&Program, &crate::check::Policy) -> Result<(), Diagnostic>,
    pub styles: fn(&Program) -> Result<(), Diagnostic>,
    pub input_port: fn(&crate::providers::Binding, OperationKind) -> crate::providers::InputPort,
    pub scroll_service: fn(&crate::providers::Binding, OperationKind) -> bool,
    pub countdown_service: fn(&crate::providers::Binding, OperationKind) -> bool,
    /// Registered activation service; true observes the whole document.
    pub activation_service: fn(&crate::providers::Binding, OperationKind) -> Option<bool>,
    /// This host operation flushes and observes the actor's whole candidate view.
    pub observes_view_commit: fn(&crate::providers::Binding, OperationKind) -> bool,
    /// This host operation observes native modal state across actor roots.
    pub observes_modality: fn(&crate::providers::Binding, OperationKind) -> bool,
    /// Delivery of this adapter's events depends on document modal state.
    /// This is separate from publication of its input/view.
    pub events_observe_modality: fn(&crate::providers::Binding, OperationKind) -> bool,
    /// This view adapter can prevent native browser defaults, independently of
    /// author callback effects.
    pub changes_browser_defaults: fn(&crate::providers::Binding, OperationKind) -> bool,
    pub changes_browser_focus: fn(&crate::providers::Binding, OperationKind) -> bool,
    pub focusable_view: fn(&crate::providers::Binding, OperationKind) -> bool,
    pub document_effects:
        fn(&crate::providers::Binding, OperationKind) -> crate::analysis::DocumentEffects,
    pub shared_presentation: fn(&Program) -> bool,
    pub automatic_focus: fn(
        &crate::ir::Actor,
        &Program,
        &std::collections::BTreeSet<String>,
    ) -> std::collections::BTreeSet<crate::render::focus::Automatic>,
    pub host_binding: fn(
        &Program,
        &Operation,
        &crate::providers::Binding,
    ) -> Result<crate::providers::Binding, Diagnostic>,
    pub tag: fn(&str) -> bool,
    pub static_attribute: fn(&str, &str, &str) -> Result<(), Diagnostic>,
    pub binding_type: fn(&str, &str, &str) -> Result<Type, Diagnostic>,
    pub dynamic_type: fn(&str, &str, &str) -> Result<Type, Diagnostic>,
    pub event: fn(&str, &str, &str) -> Result<(), Diagnostic>,
    pub structure: fn(&str, &[Attribute], bool, bool) -> Result<(), Diagnostic>,
    pub check_ids: fn(&[Node]) -> Result<(), Diagnostic>,
}
