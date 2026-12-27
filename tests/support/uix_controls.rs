use std::collections::BTreeMap;
use wodget::{Diagnostic, artifacts::Artifacts, check::Policy, language::modules, web};

pub const SOURCE: &str = include_str!("../../examples/ui-controls/app.wodget");

pub fn compile(source: &str, static_mode: bool) -> Result<Artifacts, Diagnostic> {
    let sources = BTreeMap::from([
        ("examples/ui-controls/app.wodget".into(), source.into()),
        (
            "libraries/ui/disclosure.wodget".into(),
            include_str!("../../libraries/ui/disclosure.wodget").into(),
        ),
        (
            "libraries/ui/form-field.wodget".into(),
            include_str!("../../libraries/ui/form-field.wodget").into(),
        ),
    ]);
    let linked = modules::link("examples/ui-controls/app.wodget", &sources)?;
    let policy: Policy =
        serde_json::from_str(include_str!("../../examples/ui-controls/policy.json")).unwrap();
    let checked = linked.check_profile(&policy, web::profile::Profile::Uix1)?;
    if static_mode {
        web::static_execution::emit(&checked, None)
    } else {
        Ok(web::emit(&checked))
    }
}
