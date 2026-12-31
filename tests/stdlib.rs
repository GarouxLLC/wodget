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
    let emit = |linked: &wodget::modules::LinkedProgram| {
        wodget::wasm::compile_wasm_linked(
            linked,
            &resolved.policy,
            wodget::web::profile::Profile::Uix1,
            None,
            &wodget::wasm::WasmEmitOptions {
                embed: true,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let a = emit(&original);
    let b = emit(&resolved.linked);
    assert_eq!(a.manifest_json, b.manifest_json);
    assert_eq!(a.dom_shell_mjs, b.dom_shell_mjs);
    assert_eq!(a.binary_files, b.binary_files);
    assert_eq!(a.app_wir, b.app_wir);
    assert_eq!(a.extra_text_files, b.extra_text_files);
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

#[cfg(feature = "wasm-validate")]
#[path = "support/package_examples.rs"]
mod package_examples;

#[cfg(feature = "wasm-validate")]
mod packages {
    use super::*;
    use serde_json::json;
    use wodget::{
        check::ContractOptions,
        flow_contract::{Contract, RuleStatus, analysis::Report},
        providers::neutral::{admission, fetch_profile::Status},
        wasm::{self, WasmBundle, WasmEmitOptions},
        web::profile::Profile,
    };

    #[test]
    fn unused_imports_and_grants_emit_no_package_payload() {
        let chart = include_str!("../examples/sankey-wasm-layout/app.std.json");
        let pin = |s: &str| {
            serde_json::from_str::<serde_json::Value>(s).unwrap()["dependencies"][0].clone()
        };
        let manifest =
            json!({"schema_version":1,"dependencies":[pin(MANIFEST),pin(chart)]}).to_string();
        let entry = Path::new("fixtures/language/stdlib/unused.wodget");
        let emit = |app: &wodget::modules::LinkedProgram, policy: &Policy| {
            wasm::compile_wasm_linked(
                app,
                policy,
                Profile::Uix1,
                None,
                &WasmEmitOptions {
                    embed: true,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let source = include_str!("../fixtures/language/stdlib/unused.wodget")
            .replace("use std/markdown;", "")
            .replace("use std/charts;", "")
            .replace("uses charts.sankey;", "");
        let plain = wodget::modules::link(
            "unused.wodget",
            &std::collections::BTreeMap::from([("unused.wodget".into(), source)]),
        )
        .unwrap();
        let empty = POLICY.replace("\"markdown_parse_document\"", "");
        let baseline = emit(&plain, &Policy::from_json(&empty).unwrap());
        for policy in [
            empty,
            POLICY.replace(
                "\"markdown_parse_document\"",
                "\"markdown_parse_document\",\"charts_sankey\"",
            ),
        ] {
            let app = stdlib::load(
                entry,
                None,
                Policy::from_json(&policy).unwrap(),
                manifest.as_bytes(),
            )
            .unwrap();
            assert!(app.admission.is_none());
            assert!(app.policy.providers.is_empty() && app.policy.operations.is_empty());
            assert!(app.policy.actors["main"].uses.is_empty());
            assert!(app.linked.program.actors[0].uses.is_empty());
            let actual = emit(&app.linked, &app.policy);
            assert!(actual.manifest.routes.is_empty());
            assert!(actual.manifest.capabilities.approved.is_empty());
            assert_eq!(baseline.dom_shell_mjs.len(), actual.dom_shell_mjs.len());
            assert_eq!(baseline.dom_shell_mjs, actual.dom_shell_mjs);
            assert_eq!(baseline.total_wir_bytes(), actual.total_wir_bytes());
            assert_eq!(baseline.app_wir, actual.app_wir);
        }
    }

    #[test]
    fn unused_export_is_pruned_without_removing_a_live_sibling() {
        let policy = POLICY.replace(
            "\"markdown_parse_document\"",
            "\"markdown_parse_document\",\"markdown_export_document\"",
        );
        let app = resolve(MANIFEST, &policy).unwrap();
        assert_eq!(app.policy.actors["main"].uses, ["markdown_parse_document"]);
        assert_eq!(app.admission.as_ref().unwrap().1.actors["main"].len(), 1);
        assert_eq!(bundle(&app).manifest.routes.len(), 1);
    }

    fn report(app: &stdlib::Resolved, editor: bool) -> Report {
        let (source, sink) = if editor {
            ("markdown_parse_document", "markdown_export_document")
        } else {
            ("charts_sankey", "charts_sankey")
        };
        let spec=json!({"schema_version":1,"nodes":[
          {"id":"output","kind":"source","endpoint":{"kind":"capability_result","capability":source,"field_path":[]}},
          {"id":"input","kind":"sink","endpoint":{"kind":"capability_argument","capability":sink,"field_path":[]}}
        ],"edges":[{"id":"test","from":"output","to":"input","label":"forbid"}]}).to_string();
        let contract = Contract::from_boundary(Some(&spec)).unwrap();
        let (inputs, approval) = app.admission.as_ref().unwrap();
        match admission::check_with_contract(
            &app.linked.program,
            &app.policy,
            Profile::Uix1,
            inputs,
            approval,
            ContractOptions::new(&contract),
        ) {
            Ok(checked) => checked.checked().flow_contract().clone(),
            Err(e) => *e.report.unwrap_or_else(|| panic!("{}", e.diagnostic)),
        }
    }

    fn bundle(app: &stdlib::Resolved) -> WasmBundle {
        let (inputs, approval) = app.admission.as_ref().unwrap();
        wasm::compile_wasm_neutral_linked(
            &app.linked,
            &app.policy,
            Profile::Uix1,
            inputs,
            approval,
            &WasmEmitOptions {
                embed: true,
                per_actor_isolation: true,
                staged_isolation: true,
                value_profile: Some(wasm::ValueProfile::Complete),
                strict_css: true,
                require_wcag_aa: true,
                ..Default::default()
            },
        )
        .unwrap()
    }

    // Cold application files (excluding build-only reports and modules.json) before compression. The runtime pair and the
    // independently registered provider bytes are identical for both builds.
    fn bytes(b: &WasmBundle) -> usize {
        b.app_css.len()
            + b.dom_shell_mjs.len()
            + b.manifest_json.len()
            + b.index_html.as_ref().map_or(0, String::len)
            + b.app_wir.as_ref().map_or(0, Vec::len)
            + b.binary_files.values().map(Vec::len).sum::<usize>()
            + b.extra_text_files
                .iter()
                .filter(|(name, _)| name.ends_with(".mjs") || name.ends_with(".js"))
                .map(|(_, s)| s.len())
                .sum::<usize>()
    }

    #[test]
    fn combined_pins_and_entry_imports_are_exact_and_independent() {
        let chart = include_str!("../examples/sankey-wasm-layout/app.std.json");
        let pin = |text: &str| {
            serde_json::from_str::<serde_json::Value>(text).unwrap()["dependencies"][0].clone()
        };
        let manifest =
            json!({"schema_version":1,"dependencies":[pin(MANIFEST),pin(chart)]}).to_string();
        let policy = POLICY.replace(
            "\"markdown_parse_document\"",
            "\"markdown_parse_document\",\"charts_sankey\"",
        );
        let load = |manifest: &str, pol: &str| {
            stdlib::load(
                Path::new("fixtures/language/stdlib/combined.wodget"),
                None,
                Policy::from_json(pol).unwrap(),
                manifest.as_bytes(),
            )
        };
        let app = load(&manifest, &policy).unwrap();
        let (_, approval) = app.admission.as_ref().unwrap();
        assert_eq!(approval.bindings.len(), 2);
        assert_eq!(approval.actors["main"].len(), 2);
        assert_eq!(bundle(&app).manifest.routes.len(), 2);
        for (m, p, code) in [
            (
                manifest.replace(stdlib::CHARTS_SHA256, stdlib::MARKDOWN_SHA256),
                policy.clone(),
                "STD_DIGEST",
            ),
            (MANIFEST.to_owned(), policy.clone(), "STD_SELECTION"),
            (manifest.clone(), POLICY.to_owned(), "STD_GRANT"),
            (
                manifest.clone(),
                policy.replace("charts_sankey", "charts_other"),
                "STD_EXPORT",
            ),
        ] {
            assert_eq!(load(&m, &p).err().unwrap().code, code);
        }
    }

    #[test]
    fn explicit_and_packaged_apps_preserve_grants_reports_and_payloads() {
        for editor in [true, false] {
            let app = package_examples::example(Path::new("examples"), editor, false);
            let manual = package_examples::example(Path::new("examples"), editor, true);
            assert_eq!(
                serde_json::to_value(&app.admission.as_ref().unwrap().1).unwrap(),
                serde_json::to_value(&manual.admission.as_ref().unwrap().1).unwrap()
            );
            let actual = report(&app, editor);
            let expected = report(&manual, editor);
            assert_eq!(actual.rules, expected.rules);
            assert_eq!(actual.nodes, expected.nodes);
            assert_eq!(actual.status, expected.status);
            assert_eq!(actual.rules.len(), 1, "{actual:?}");
            assert_eq!(
                actual.rules[0].status,
                if editor {
                    RuleStatus::Violated
                } else {
                    RuleStatus::Passed
                }
            );
            let a = bundle(&app);
            let b = bundle(&manual);
            eprintln!(
                "editor={editor}, package={} explicit={} WIR={}/{} module={}",
                bytes(&a),
                bytes(&b),
                a.total_wir_bytes(),
                b.total_wir_bytes(),
                if editor {
                    stdlib::MARKDOWN_WASM.len()
                } else {
                    stdlib::CHARTS_WASM.len()
                }
            );
            assert_eq!(
                a.manifest.fetch_profile.status,
                Status::ApplicableConditional,
                "{:?}",
                a.manifest.fetch_profile.reasons
            );
            assert_eq!(
                a.manifest.capabilities.approved,
                b.manifest.capabilities.approved
            );
            let caps = &a.manifest.capabilities.approved;
            assert_eq!(caps.len(), if editor { 2 } else { 1 });
            let wasm = caps
                .iter()
                .filter(|c| c.trust == "confined_wasm")
                .collect::<Vec<_>>();
            assert_eq!(wasm.len(), 1);
            assert!(wasm[0].allowed_imports.is_empty());
            assert_eq!(
                wasm[0].source_digest.as_deref(),
                Some(if editor {
                    stdlib::MARKDOWN_SHA256
                } else {
                    stdlib::CHARTS_SHA256
                })
            );
            assert_eq!(a.manifest.op_to_slot, b.manifest.op_to_slot);
            for r in &a.manifest.routes {
                assert!(r.local_only && r.origin.is_none() && r.method == "NONE");
            }
            assert_eq!(a.dom_shell_mjs, b.dom_shell_mjs);
            assert_eq!(a.app_css, b.app_css);
            assert_eq!(a.total_wir_bytes(), b.total_wir_bytes());
            assert_eq!(bytes(&a), bytes(&b));
        }
    }
}

#[test]
fn formatting_and_hover_select_the_right_package() {
    use wodget::ide::{IdeEngine, WorkspaceSnapshot};
    let app = include_str!("../fixtures/language/stdlib/combined.wodget");
    let formatted = formatter::format(app).unwrap();
    assert_eq!(formatted.matches("charts.sankey").count(), 2);
    assert_eq!(formatted.matches("markdown.parse_document").count(), 2);
    assert_eq!(formatter::format(&formatted).unwrap(), formatted);
    let mut workspace = WorkspaceSnapshot::new();
    workspace.set_file("app.wodget", app).unwrap();
    workspace.set_entry("app.wodget").unwrap();
    let mut ide = IdeEngine::new(workspace);
    let hover = ide.hover("app.wodget", 6, 19).unwrap();
    assert_eq!(hover.owner.as_deref(), Some("std/charts"));
    assert!(
        hover
            .contents
            .contains("sankey(SankeyLayoutInput) -> SankeyLayoutOutput")
    );
    assert_eq!(ide.completions("app.wodget", 6, 17)[0].label, "sankey");
    for (from, to, code) in [
        ("charts.sankey", "charts.compute_sankey", "STD_EXPORT"),
        ("charts.sankey", "charts_sankey", "STD_COLLISION"),
        ("std/markdown", "std/charts", "STD_DUPLICATE"),
    ] {
        assert_eq!(
            formatter::format(&app.replace(from, to)).unwrap_err().code,
            code
        );
    }
    let plain = APP
        .replace("state count", "state charts_total")
        .replace("set count", "set charts_total")
        .replace("{count}", "{charts_total}");
    assert!(formatter::format(&plain).unwrap().contains("charts_total"));
}

#[test]
fn web_rejects_package_manifest_before_writing_output() {
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "compile-web",
            ENTRY,
            "fixtures/language/stdlib/policy.json",
            "target/unsupported-std-web",
            "--std-manifest=fixtures/language/stdlib/manifest.json",
        ])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("STD_TARGET"));
}
