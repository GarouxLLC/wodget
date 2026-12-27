use std::collections::BTreeMap;
use wodget::{Diagnostic, artifacts::Artifacts, check::Policy, language::modules, web};
pub const SOURCE: &str = include_str!("../../examples/ui-notices/app.wodget");
pub fn policy() -> Policy {
    serde_json::from_str(include_str!("../../examples/ui-notices/policy.json")).unwrap()
}
pub fn compile(source: &str, static_mode: bool) -> Result<Artifacts, Diagnostic> {
    compile_policy(source, static_mode, &policy())
}
pub fn compile_policy(
    source: &str,
    static_mode: bool,
    policy: &Policy,
) -> Result<Artifacts, Diagnostic> {
    let sources = BTreeMap::from([
        ("examples/ui-notices/app.wodget".into(), source.into()),
        (
            "libraries/ui/notices.wodget".into(),
            include_str!("../../libraries/ui/notices.wodget").into(),
        ),
        (
            "libraries/ui/countdown.wodget".into(),
            include_str!("../../libraries/ui/countdown.wodget").into(),
        ),
    ]);
    let linked = modules::link("examples/ui-notices/app.wodget", &sources)?;
    let checked = linked.check_profile(policy, web::profile::Profile::Uix1)?;
    if static_mode {
        web::static_execution::emit(&checked, None)
    } else {
        Ok(web::emit(&checked))
    }
}
