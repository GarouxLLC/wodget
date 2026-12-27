use std::collections::BTreeMap;
use wodget::{Diagnostic, artifacts::Artifacts, check::Policy, language::modules, web};

pub const SOURCE: &str = include_str!("../../examples/ui-listbox/app.wodget");

pub fn compile(source: &str, static_mode: bool) -> Result<Artifacts, Diagnostic> {
    let files = BTreeMap::from([
        ("examples/ui-listbox/app.wodget".into(), source.into()),
        (
            "libraries/ui/listbox.wodget".into(),
            include_str!("../../libraries/ui/listbox.wodget").into(),
        ),
        (
            "libraries/ui/selection.wodget".into(),
            include_str!("../../libraries/ui/selection.wodget").into(),
        ),
    ]);
    let linked = modules::link("examples/ui-listbox/app.wodget", &files)?;
    let policy: Policy =
        serde_json::from_str(include_str!("../../examples/ui-listbox/policy.json")).unwrap();
    let checked = linked.check_profile(&policy, web::profile::Profile::Uix1)?;
    if static_mode {
        web::static_execution::emit(&checked, None)
    } else {
        Ok(web::emit(&checked))
    }
}
