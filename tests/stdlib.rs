use std::path::Path;
#[cfg(feature = "wasm-validate")]
use wodget::providers::neutral::doc_markdown;
use wodget::{
    check::Policy,
    language::{formatter, stdlib},
};

const APP: &str = include_str!("../fixtures/language/stdlib/app.wodget");
const POLICY: &str = include_str!("../fixtures/language/stdlib/policy.json");
const MANIFEST: &str = include_str!("../fixtures/language/stdlib/manifest.json");
const ENTRY: &str = "fixtures/language/stdlib/app.wodget";
#[test]
fn editor_describes_the_catalog_without_admitting_it() {
    use wodget::ide::{IdeEngine, WorkspaceSnapshot};
    let mut snapshot = WorkspaceSnapshot::new();
    snapshot.set_file("app.wodget", APP).unwrap();
    snapshot.set_entry("app.wodget").unwrap();
    let mut ide = IdeEngine::new(snapshot);
    let items = ide.completions("app.wodget", 5, 19);
    assert_eq!(items.len(), 4, "{items:?}");
    let hover = ide.hover("app.wodget", 5, 20).unwrap();
    assert!(
        hover
            .contents
            .contains("parse_document(ParseInput) -> ParseOutput")
    );
}
fn resolve(text: &str, policy: &str) -> Result<stdlib::Resolved, wodget::Diagnostic> {
    stdlib::load(
        Path::new(ENTRY),
        None,
        Policy::from_json(policy)?,
        text.as_bytes(),
    )
}
#[test]
fn manifest_is_a_closed_exact_selection() {
    let pin =
        serde_json::from_str::<serde_json::Value>(MANIFEST).unwrap()["dependencies"][0].clone();
    for (input, code) in [
        (
            MANIFEST.replace("std/markdown", "../markdown"),
            "STD_PACKAGE",
        ),
        (MANIFEST.replace("1.0.0", "^1.0.0"), "STD_VERSION"),
        (
            MANIFEST.replace(stdlib::MARKDOWN_SHA256, "000"),
            "STD_DIGEST",
        ),
        (
            MANIFEST.replace("\"name\"", "\"url\":\"file.wasm\",\"name\""),
            "STD_MANIFEST",
        ),
        (
            MANIFEST.replace("\"version\"", "\"version\":\"2\",\"version\""),
            "STD_MANIFEST",
        ),
        (
            serde_json::json!({"schema_version":1,"dependencies":[pin,pin]}).to_string(),
            "STD_DUPLICATE",
        ),
        (
            r#"{"schema_version":1,"dependencies":[]}"#.to_owned(),
            "STD_SELECTION",
        ),
        (" ".repeat(stdlib::MANIFEST_BYTES + 1), "STD_MANIFEST"),
    ] {
        assert_eq!(resolve(&input, POLICY).err().unwrap().code, code);
    }
    assert_eq!(wodget::parser::parse(APP).unwrap_err().code, "STD_MANIFEST");
}
#[test]
fn preserves_names_and_formatting() {
    let source = APP
        .replace("# Sales", "markdown_parse_document")
        .replace("use std", "// library\nuse std");
    let formatted = formatter::format(&source).unwrap();
    assert!(formatted.contains("\"markdown_parse_document\""));
    assert_eq!(formatted.matches("markdown.parse_document").count(), 2);
    assert_eq!(formatter::format(&formatted).unwrap(), formatted);
    for (source, code) in [
        (
            APP.replace("use std", "use std/markdown; use std"),
            "STD_DUPLICATE",
        ),
        (
            APP.replace("markdown.parse_document", "markdown.unknown"),
            "STD_EXPORT",
        ),
        (
            APP.replace("state count", "state markdown"),
            "STD_COLLISION",
        ),
        (
            APP.replace("state count", "state markdown_parse_document"),
            "STD_COLLISION",
        ),
        (APP.replace("std/markdown", "std/other"), "STD_PACKAGE"),
        (APP.replace("std/markdown", "std/markdown as md"), "STD_USE"),
    ] {
        let e = formatter::format(&source).unwrap_err();
        assert_eq!(e.code, code, "{e}");
        assert!(e.line > 0 && e.column > 0);
    }
}
#[test]
fn empty_manifest_preserves_the_ordinary_program() {
    let entry = Path::new("fixtures/language/workflows/app.wodget");
    let policy =
        Policy::from_json(include_str!("../fixtures/language/workflows/policy.json")).unwrap();
    let resolved = stdlib::load(
        entry,
        None,
        policy,
        br#"{"schema_version":1,"dependencies":[]}"#,
    )
    .unwrap();
    assert!(resolved.admission.is_none());
    let original = wodget::source_files::load(entry, None).unwrap();
    assert_eq!(
        serde_json::to_value(original.program).unwrap(),
        serde_json::to_value(resolved.linked.program).unwrap()
    );
}
#[test]
#[cfg(feature = "wasm-validate")]
fn only_explicit_local_queries_are_admitted() {
    let resolved = resolve(MANIFEST, POLICY).unwrap();
    assert!(resolved.admission.is_some());
    let policy = resolved.policy;
    let (inputs, approval) = resolved.admission.unwrap();
    let bundle = wodget::wasm::compile_wasm_neutral_linked(
        &resolved.linked,
        &policy,
        wodget::web::profile::Profile::Uix1,
        &inputs,
        &approval,
        &wodget::wasm::WasmEmitOptions {
            embed: true,
            ..Default::default()
        },
    )
    .unwrap();
    let route = &bundle.manifest.routes[bundle.manifest.op_to_slot["markdown_parse_document"]];
    assert!(route.local_only && route.origin.is_none() && route.method == "NONE");
    let caps = &bundle.manifest.capabilities.approved;
    assert_eq!(caps.len(), 1);
    assert_eq!(caps[0].trust, "confined_wasm");
    assert!(caps[0].allowed_imports.is_empty());
    assert_eq!(
        caps[0].source_digest.as_deref(),
        Some(stdlib::MARKDOWN_SHA256)
    );
    assert_eq!(policy.actors["main"].uses, ["markdown_parse_document"]);
    assert_eq!(policy.operations.len(), 1);
    assert_eq!(
        doc_markdown::op_ids_for_policy(&policy)["markdown_parse_document"],
        0
    );
    let (package, _) =
        doc_markdown::package_and_approval_for_policy(&policy, stdlib::MARKDOWN_SHA256).unwrap();
    let binding = &package.bindings[doc_markdown::BINDING_ID];
    assert!(binding.allowed_imports.is_empty());
    assert_eq!(binding.implementation_digest, stdlib::MARKDOWN_SHA256);
    for (p, code) in [
        (
            POLICY.replace("\"markdown_parse_document\"", ""),
            "STD_GRANT",
        ),
        (POLICY.replace("parse_document", "unknown"), "STD_EXPORT"),
        (
            POLICY.replace("\"data\"", "\"records\":{\"ParseInput\":{}},\"data\""),
            "STD_COLLISION",
        ),
    ] {
        assert_eq!(resolve(MANIFEST, &p).err().unwrap().code, code);
    }
}
#[cfg(not(feature = "wasm-validate"))]
#[test]
fn cannot_skip_inspection() {
    assert_eq!(resolve(MANIFEST, POLICY).err().unwrap().code, "STD_WASM");
}
