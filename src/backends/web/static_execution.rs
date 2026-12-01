//! AOT execution of checked actors without dynamic evaluation.
use crate::{Diagnostic, artifacts::Artifacts, check::Checked};

pub fn emit(
    checked: &Checked<'_>,
    authenticated_adapter: Option<&str>,
) -> Result<Artifacts, Diagnostic> {
    emit_at(
        checked,
        authenticated_adapter,
        &super::ApplicationBase::default(),
    )
}
pub fn emit_at(
    checked: &Checked<'_>,
    authenticated_adapter: Option<&str>,
    base: &super::ApplicationBase,
) -> Result<Artifacts, Diagnostic> {
    checked
        .limits
        .run(|| emit_at_scoped(checked, authenticated_adapter, base))
}
fn emit_at_scoped(
    checked: &Checked<'_>,
    authenticated_adapter: Option<&str>,
    base: &super::ApplicationBase,
) -> Result<Artifacts, Diagnostic> {
    if authenticated_adapter.is_some() {
        return Err(error(
            "Static checked web execution does not accept external adapter bytes; pass `-`",
        ));
    }
    let mut out = super::emit_at(checked, base);
    out.files.get_mut("index.html").unwrap().replace_range(
        ..,
        &super::html::emit_at(checked, &super::Chrome::default(), base)
            .replace(" 'unsafe-eval'", ""),
    );
    let js = super::javascript::emit_mode_at(checked, true, base);
    out.files.insert("app.js".into(), js);
    out.files.insert(
        "execution.json".into(),
        "{\"schema_version\":1,\"mode\":\"static_checked\"}\n".into(),
    );
    Ok(out)
}
fn error(message: &str) -> Diagnostic {
    Diagnostic::new("STATIC_EXECUTION", message, 1, 1)
}
