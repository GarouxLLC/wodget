use std::collections::BTreeMap;
use wodget::{Diagnostic, artifacts::Artifacts, check::Policy, language::modules, web};
pub const SOURCE: &str = include_str!("../../examples/ui-menu/app.wodget");
pub fn refusal_source() -> String {
    SOURCE
        .replace(
            "state open:",
            "action external_open(){set open=true;}state open:",
        )
        .replace(
            "<h1>",
            "<button class=\"external-open\" on:click={external_open()}>External open</button><h1>",
        )
}
pub fn policy() -> Policy {
    serde_json::from_str(include_str!("../../examples/ui-menu/policy.json")).unwrap()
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
        ("examples/ui-menu/app.wodget".into(), source.into()),
        (
            "libraries/ui/menu-button.wodget".into(),
            include_str!("../../libraries/ui/menu-button.wodget").into(),
        ),
        (
            "libraries/ui/focus.wodget".into(),
            include_str!("../../libraries/ui/focus.wodget").into(),
        ),
        (
            "libraries/ui/selection.wodget".into(),
            include_str!("../../libraries/ui/selection.wodget").into(),
        ),
    ]);
    let linked = modules::link("examples/ui-menu/app.wodget", &sources)?;
    let checked = linked.check_profile(policy, web::profile::Profile::Uix1)?;
    if static_mode {
        web::static_execution::emit(&checked, None)
    } else {
        Ok(web::emit(&checked))
    }
}
