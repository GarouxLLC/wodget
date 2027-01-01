//! Closed PDF viewer. Installation supplies both origins. No author URLs.
use crate::{Diagnostic, check::Checked, providers::Binding};
use serde_json::Value;
pub(crate) fn origin(config: &Value) -> Option<&str> {
    let origin = config.get("origin")?.as_str()?;
    let parent = config.get("parent_origin")?.as_str()?;
    if origin == parent
        || ![origin, parent]
            .into_iter()
            .all(|s| s.starts_with("https://") && super::host_adapters::is_valid_csp_origin(s))
    {
        return None;
    }
    (config==&serde_json::json!({"origin":origin,"parent_origin":parent,"version":1,"route":"revision_pdf_v1","max_live_views":1})).then_some(origin)
}
pub(crate) fn admit(
    p: &crate::ast::Program,
    op: &crate::ast::Operation,
    b: &Binding,
) -> Result<Binding, Diagnostic> {
    use crate::ast::{OperationKind, Type};
    let schema = |name: &str, fields: &[(&str, Type)]| {
        p.records.iter().any(|r| {
            r.name == name
                && r.fields.len() == fields.len()
                && fields
                    .iter()
                    .all(|(n, t)| r.fields.iter().any(|f| f.name == *n && &f.ty == t))
        })
    };
    if !b.path.is_empty()
        || b.configuration.as_ref().and_then(origin).is_none()
        || op.kind != OperationKind::View
        || op.input != Type::Record("PreviewInput".into())
        || op.output != Type::Record("PreviewEvent".into())
        || !schema(
            "PreviewInput",
            &[("id", Type::Text), ("revision", Type::Text)],
        )
        || !schema(
            "PreviewEvent",
            &[("state", Type::Record("PreviewState".into()))],
        )
        || !matches!(p.scalars.get("PreviewState"),Some(crate::values::Scalar::Enum{values}) if values==&["requested","unavailable"])
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "document_preview requires PreviewInput -> PreviewEvent and an exact revision_pdf_v1 installation",
            1,
            1,
        ));
    }
    Ok(b.clone())
}
pub(crate) fn csp<'a>(configs: impl Iterator<Item = &'a Value>) -> String {
    let origins = configs
        .filter_map(origin)
        .collect::<std::collections::BTreeSet<_>>();
    if origins.is_empty() {
        return String::new();
    }
    format!(
        "; frame-src {}",
        origins.into_iter().collect::<Vec<_>>().join(" ")
    )
}
pub(crate) fn frame_policy(checked: &Checked<'_>) -> String {
    csp(checked
        .deployment
        .operations
        .values()
        .filter(|b| b.adapter.as_deref() == Some("document_preview"))
        .filter_map(|b| b.configuration.as_ref()))
}
pub(crate) fn emit(web: bool) -> String {
    let module = include_bytes!("../../../crates/document-preview/preview.wasm");
    use sha2::{Digest, Sha256};
    assert_eq!(
        format!("{:x}", Sha256::digest(module)),
        "9dca3470ec75e8c2ca73d947d526a7126ca13d249dc884157b04c86873610e7c"
    );
    let mut hex = String::with_capacity(module.len() * 2);
    for b in module {
        use std::fmt::Write;
        write!(hex, "{b:02x}").unwrap();
    }
    let entry = if web {
        include_str!("preview_web.mjs")
    } else {
        include_str!("preview_vm.mjs")
    };
    include_str!("preview.mjs").replace("__PREVIEW_MODULE__", &hex) + entry
}
