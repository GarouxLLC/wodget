use std::process::Command;
use wodget::{check, limits::CompilerLimits, parser, web};

const SOURCE: &str = r#"app "Limits" {layout workspace;actor main {view {<p>Hello</p>}}}"#;
fn compile(source: &str) -> Result<wodget::artifacts::Artifacts, wodget::Diagnostic> {
    let policy: check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    Ok(web::emit(&check::check(&parser::parse(source)?, &policy)?))
}
fn setting(name: &str, value: usize) -> CompilerLimits {
    let mut limits = CompilerLimits::default();
    limits.set(name, value).unwrap();
    limits
}

#[test]
fn every_registered_limit_has_a_valid_override_and_unknown_or_invalid_limits_fail() {
    let defaults = CompilerLimits::default();
    let entries = defaults.describe();
    let mut names = std::collections::BTreeSet::new();
    for entry in entries {
        assert!(names.insert(entry.name));
        let mut changed = defaults.clone();
        changed.set(entry.name, entry.minimum).unwrap();
        assert_eq!(
            changed
                .describe()
                .iter()
                .find(|v| v.name == entry.name)
                .unwrap()
                .value,
            entry.minimum
        );
        changed.set(entry.name, entry.default).unwrap();
        assert_eq!(changed, defaults);
    }
    for argument in [
        "",
        "unknown=1",
        "actors=0",
        "actors=-1",
        "actors=1.5",
        "actors=4294967296",
        "actors=1=2",
        "actors=+2",
        "request_timeout_ms=2147483648",
    ] {
        assert!(
            CompilerLimits::default().override_value(argument).is_err(),
            "{argument}"
        );
    }
}

#[test]
fn defaults_and_raised_nonbinding_limits_preserve_all_artifact_bytes() {
    let before = compile(SOURCE).unwrap().files;
    assert_eq!(
        before,
        CompilerLimits::default()
            .run(|| compile(SOURCE))
            .unwrap()
            .files
    );
    assert_eq!(
        before,
        setting("source_file_bytes", 1_000_000)
            .run(|| compile(SOURCE))
            .unwrap()
            .files
    );
}

#[test]
fn source_budget_can_be_lowered_and_raised() {
    let limits = setting("source_file_bytes", SOURCE.len() - 1);
    assert_eq!(
        limits.run(|| parser::parse(SOURCE)).err().unwrap().code,
        "LEX_SIZE"
    );
    assert!(parser::parse(SOURCE).is_ok());
    let large = format!("{}{}", " ".repeat(512 * 1024), SOURCE);
    assert_eq!(parser::parse(&large).err().unwrap().code, "LEX_SIZE");
    assert!(
        setting("source_file_bytes", large.len())
            .run(|| parser::parse(&large))
            .is_ok()
    );
}

#[test]
fn nested_scopes_restore_after_success_error_and_panic() {
    let strict = setting("source_file_bytes", 1);
    strict.run(|| {
        assert!(parser::parse(SOURCE).is_err());
        CompilerLimits::default().run(|| assert!(parser::parse(SOURCE).is_ok()));
        assert!(parser::parse(SOURCE).is_err());
        let result = std::panic::catch_unwind(|| CompilerLimits::default().run(|| panic!("test")));
        assert!(result.is_err());
        assert!(parser::parse(SOURCE).is_err());
    });
    assert!(parser::parse(SOURCE).is_ok());
}

#[test]
fn independent_threads_do_not_share_overrides() {
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let other = barrier.clone();
    let thread = std::thread::spawn(move || {
        setting("source_file_bytes", 1).run(|| {
            other.wait();
            assert!(parser::parse(SOURCE).is_err());
            other.wait();
        })
    });
    barrier.wait();
    assert!(parser::parse(SOURCE).is_ok());
    barrier.wait();
    thread.join().unwrap();
}

#[test]
fn template_and_css_work_limits_are_used() {
    assert!(
        setting("template_nodes", 1)
            .run(|| compile(SOURCE))
            .is_err()
    );
    let style = SOURCE.replace(
        "actor main",
        "style {.a {color:red;} .b {color:blue;}} actor main",
    );
    assert!(compile(&style).is_ok());
    assert!(setting("css_rules", 1).run(|| compile(&style)).is_err());
    assert!(setting("css_rules", 2).run(|| compile(&style)).is_ok());
}

#[test]
fn derives_above_previous_limit_can_compile() {
    let declarations: String = (0..512)
        .map(|n| format!("derive d{n}:number={n};"))
        .collect();
    let source = SOURCE
        .replace("view {", &format!("{declarations}view {{"))
        .replace("Hello", "{d511}");
    let default = compile(&source).unwrap();
    let err = setting("actor_derives", 511)
        .run(|| compile(&source))
        .err()
        .unwrap();
    assert_eq!(err.code, "IR_SIZE");
    assert!(err.message.contains("511") && err.message.contains("actor_derives"));
    let capped = setting("actor_derives", 512)
        .run(|| compile(&source))
        .unwrap();
    assert_eq!(default.files, capped.files);
}

#[test]
fn forward_derived_chains_have_no_separate_default_cap() {
    let mut declarations: String = (1..48)
        .rev()
        .map(|n| format!("derive d{n}:number=d{};", n - 1))
        .collect();
    declarations.push_str("derive d0:number=1;");
    let source = SOURCE
        .replace("view {", &format!("{declarations}view {{"))
        .replace("Hello", "{d47}");
    compile(&source).unwrap();
    for (key, limit) in [("derive_depth", 32), ("resolution_depth", 40)] {
        let err = setting(key, limit).run(|| compile(&source)).err().unwrap();
        assert_eq!(err.code, "IR_SIZE");
        assert!(err.message.contains(key) && err.message.contains(&limit.to_string()));
    }
}

#[test]
fn metadata_caps_are_independent_and_can_be_cleared() {
    let source = SOURCE.replace("Hello", "{1 + 2}");
    for key in ["metadata_work", "metadata_total_work"] {
        let mut limits = setting(key, 1);
        let err = limits.run(|| compile(&source)).err().unwrap();
        assert_eq!(err.code, "IR_SIZE");
        assert!(err.message.contains(key) && err.message.contains("1"));
        limits.set(key, 0).unwrap();
        limits.run(|| compile(&source)).unwrap();
    }
    assert!(
        CompilerLimits::default()
            .set("resolution_depth", 0)
            .is_err()
    );
}

#[test]
fn cli_lists_effective_limits_and_rejects_bad_or_duplicate_options() {
    let bin = env!("CARGO_BIN_EXE_wodget");
    let output = Command::new(bin)
        .args(["limits", "--limit=actors=7", "--limit=metadata_work=0"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let rows: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let actors = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "actors")
        .unwrap();
    assert_eq!(actors["value"], 7);
    assert_eq!(actors["default"], 4096);
    for name in [
        "actor_derives",
        "derive_depth",
        "metadata_work",
        "metadata_total_work",
    ] {
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap();
        assert_eq!(row["default"], 0);
        assert_eq!(row["minimum"], 0);
        assert_eq!(row["value"], 0);
    }
    for args in [
        vec!["limits", "--limit=actors=1", "--limit=actors=2"],
        vec!["limits", "--limit=unknown=2"],
        vec!["registry-check", "--limit=actors=2"],
    ] {
        assert!(
            !Command::new(bin)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}

#[test]
fn runtime_overrides_are_retained_by_checked_programs_and_artifacts() {
    let p = parser::parse(SOURCE).unwrap();
    let policy: check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let limits = setting("text_bytes", 8192);
    let checked = limits.run(|| check::check(&p, &policy)).unwrap();
    let out = web::emit(&checked);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 52);
    assert_eq!(ir["runtime_limits"]["text_bytes"], 8192);
    assert_eq!(out.limits, limits);
    assert!(out.files["app.js"].contains("8192"));
    assert!(
        !out.files["app.js"].contains("__IFC_LIMIT_"),
        "{}",
        out.files["app.js"]
            .lines()
            .filter(|line| line.contains("__IFC_LIMIT_"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let default = compile(SOURCE).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&default.files["ir.json"]).unwrap();
    assert!(ir.get("runtime_limits").is_none());
    assert_eq!(ir["schema_version"], 38);
}

#[test]
fn text_and_list_admission_and_wire_limits_share_configuration() {
    use wodget::{ast::Type, values::wire};
    let p = parser::parse(SOURCE).unwrap();
    assert!(wire::decode(&p, &Type::Text, r#""abcd""#).is_ok());
    setting("text_bytes", 3).run(|| {
        assert!(wire::decode(&p, &Type::Text, r#""abc""#).is_ok());
        assert!(wire::decode(&p, &Type::Text, r#""abcd""#).is_err());
        let source = SOURCE.replace("view {", r#"state message:text="abcd";view {"#);
        assert!(compile(&source).is_err());
    });
    let ty = Type::List(Box::new(Type::Number));
    setting("list_items", 2).run(|| {
        assert!(wire::decode(&p, &ty, "[1,2]").is_ok());
        assert!(wire::decode(&p, &ty, "[1,2,3]").is_err());
    });
    let long = format!("\"{}\"", "x".repeat(5000));
    assert!(wire::decode(&p, &Type::Text, &long).is_err());
    assert!(
        setting("text_bytes", 5000)
            .run(|| wire::decode(&p, &Type::Text, &long))
            .is_ok()
    );
}

#[test]
fn limit_markers_in_author_text_are_never_interpreted() {
    let source = SOURCE.replace("<p>Hello</p>", r#"<p>{"__IFC_LIMIT_text_bytes__"}</p>"#);
    let out = setting("text_bytes", 8192)
        .run(|| compile(&source))
        .unwrap();
    let ast: serde_json::Value = serde_json::from_str(&out.files["ast.json"]).unwrap();
    assert!(ast.to_string().contains("__IFC_LIMIT_text_bytes__"));
    assert!(out.files["app.js"].contains("__IFC_LIMIT_text_bytes__"));
}

#[test]
fn standalone_document_and_provider_sources_use_selected_limits() {
    use wodget::{providers::neutral, values::documents};
    let limits = setting("document_nodes", 12);
    let source = limits.run(documents::javascript);
    assert!(!source.contains("__IFC_LIMIT_"));
    assert!(source.contains("<=12"));
    let source = setting("provider_plan_nodes", 123).run(neutral::javascript::plan_source);
    assert!(source.contains("++nodes>123"));
    assert!(!source.contains("__IFC_LIMIT_"));
    let source = setting("provider_value_nodes", 123).run(neutral::javascript::codec_source);
    assert!(source.contains("nodes:123"));
    assert!(!source.contains("__IFC_LIMIT_"));
}

#[test]
fn representation_limits_and_nonterminating_dedup_configurations_reject() {
    assert!(
        setting("decimal_precision", 1)
            .set("decimal_precision", 65536)
            .is_err()
    );
    assert!(
        CompilerLimits::default()
            .set("editor_dedup_bytes", 2047)
            .is_err()
    );
}

#[test]
fn nested_action_work_saturates_without_overflow_and_reports_effective_limit() {
    let maximum = CompilerLimits::default()
        .describe()
        .into_iter()
        .find(|e| e.name == "action_loop_iterations")
        .unwrap()
        .maximum;
    let mut body = "set value=value+1;".to_owned();
    for i in 0..4 {
        body = format!("for item{i} in [1] limit {maximum}{{{body}}}");
    }
    let source = SOURCE.replace(
        "view {",
        &format!("state value:number=0;action run(){{{body}}}view {{"),
    );
    let limits = setting("action_loop_iterations", maximum as usize);
    let error = limits.run(|| compile(&source)).err().unwrap();
    assert_eq!(error.code, "ITERATION");
    assert!(error.message.contains("1000 bounded iterations"));
    let source = SOURCE.replace(
        "view {",
        "state value:number=0;action run(){for item in [1] limit 2{set value=value+1;}}view {",
    );
    let error = setting("action_iterations", 1)
        .run(|| compile(&source))
        .err()
        .unwrap();
    assert!(error.message.contains("1 bounded iterations"));
}

#[test]
fn formatting_cache_does_not_cross_limit_scopes() {
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let p = parser::parse(SOURCE).unwrap();
    let compile = || check::check_profile(&p, &policy, web::profile::Profile::Uix1);
    let tight = setting("formatting_currencies", 1);
    assert_eq!(tight.run(compile).err().unwrap().code, "UIX_FORMAT");
    assert!(compile().is_ok());
    assert_eq!(tight.run(compile).err().unwrap().code, "UIX_FORMAT");
    assert!(compile().is_ok());
}

#[test]
fn replay_accounting_preserves_u64_range_and_diagnostic_limits_are_configurable() {
    assert_eq!(
        setting("diagnostic_name_characters", 2).run(|| wodget::removed::name("abcd")),
        "ab...(2 more characters)"
    );
    assert_eq!(
        setting("diagnostic_excerpt_characters", 3).run(|| wodget::removed::excerpt("abcd")),
        "abc...(1 more characters)"
    );
    let mut limits = CompilerLimits::default();
    limits
        .override_value("flow_replay_total_work=18446744073709551615")
        .unwrap();
    assert_eq!(limits.run(wodget::limits::flow_replay_total_work), u64::MAX);
    assert_eq!(wodget::limits::flow_replay_total_work(), 50_000_000_000);
    let out = setting("render_depth", 600)
        .run(|| compile(SOURCE))
        .unwrap();
    assert!(out.files["app.js"].contains("current&&i<600"));
    assert!(out.files["app.js"].contains("depth<600"));
}

#[test]
fn independently_configured_contract_array_budgets_do_not_interfere() {
    use wodget::flow_contract;
    let nodes:Vec<_>=(0..3).map(|i|serde_json::json!({"id":format!("n{i}"),"kind":"sink","endpoint":{"kind":"capability_argument","capability":"save","field_path":[]}})).collect();
    let contract = serde_json::json!({"schema_version":1,"nodes":nodes,"edges":[]}).to_string();
    assert!(flow_contract::parse(&contract).is_ok());
    assert!(
        setting("flow_contract_edges", 1)
            .run(|| flow_contract::parse(&contract))
            .is_ok()
    );
}

#[test]
fn html_attribute_limits_are_independent_and_report_representation_ranges() {
    let source = SOURCE.replace("actor main {", "actor main {state draft:text=\"\";").replace(
        "<p>Hello</p>",
        "<textarea bind:value={draft} rows=\"2\"></textarea><table><tr><td colspan=\"3\">Cell</td></tr></table>",
    );
    setting("textarea_dimension", 2)
        .run(|| compile(&source))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(setting("table_span", 2).run(|| compile(&source)).is_err());
    for name in ["textarea_dimension", "table_span"] {
        assert!(CompilerLimits::default().set(name, 65536).is_err());
    }
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let p = parser::parse(
        &SOURCE
            .replace("actor main {", "actor main {state draft:text=\"\";")
            .replace(
                "<p>Hello</p>",
                "<input bind:value={draft} autocomplete=\"email\">",
            ),
    )
    .unwrap();
    let check = || check::check_profile(&p, &policy, web::profile::Profile::Uix1);
    check().unwrap_or_else(|e| panic!("{e}"));
    assert!(
        setting("autocomplete_attribute_bytes", 2)
            .run(check)
            .is_err()
    );
}

#[test]
fn content_frame_math_saturates_and_schema_work_counts_reachable_types() {
    use wodget::{ast::Type, values::documents};
    let source = SOURCE.replace(
        "layout workspace;",
        "layout workspace;record Unrelated{n:number;}",
    );
    let p = parser::parse(&source).unwrap();
    let larger = parser::parse(&source.replace(
        "record Unrelated{n:number;}",
        "record Unrelated{n:number;}record Other{x:text;}",
    ))
    .unwrap();
    assert!(
        setting("schema_work", 1)
            .run(|| documents::frame_limit(&larger, &Type::Document))
            .is_err()
    );
    let union = parser::parse(&source.replace(
        "layout workspace;",
        "layout workspace;union Choice{A;B(document);}",
    ))
    .unwrap();
    assert!(
        setting("document_schema_work", 2)
            .run(|| documents::frame_limit(&union, &Type::Record("Choice".into())))
            .is_err()
    );
    assert_eq!(
        setting("document_schema_work", 3)
            .run(|| documents::frame_limit(&union, &Type::Record("Choice".into())))
            .unwrap(),
        6 * 1024 * 1024
    );
    assert_eq!(
        setting("document_schema_work", 1)
            .run(|| documents::frame_limit(&p, &Type::Document))
            .unwrap(),
        6 * 1024 * 1024
    );
    assert!(
        setting("document_schema_work", 1)
            .run(|| documents::frame_limit(&p, &Type::List(Box::new(Type::Document))))
            .is_err()
    );
    let mut limits = setting("content_slots", 1024);
    limits.set("list_items", 1024).unwrap();
    assert_eq!(
        limits
            .run(|| documents::frame_limit(&p, &Type::List(Box::new(Type::Document))))
            .unwrap(),
        16 * 1024 * 1024
    );
}
