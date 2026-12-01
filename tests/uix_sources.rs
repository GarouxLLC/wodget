use std::collections::BTreeMap;
use wodget::{check::Policy, modules, parser};

#[test]
fn diagnostics_display_coordinates_only_for_authored_locations() {
    use wodget::{Diagnostic, ast::Span};
    let unlocated = Diagnostic::new("MODULE_IO", "missing file", 1, 1);
    assert_eq!(unlocated.to_string(), "MODULE_IO: missing file");
    let mut contextual = unlocated.clone();
    contextual.source = Some("app.ifc".into());
    assert_eq!(contextual.to_string(), "app.ifc: MODULE_IO: missing file");
    let located = Diagnostic::new("TYPE", "wrong type", 0, 0).at_span(Span::parsed(3, 7, 10, 11));
    assert_eq!(located.to_string(), "TYPE at 3:7: wrong type");
    assert_eq!(
        located.at_span(Span::default()).to_string(),
        "TYPE: wrong type"
    );
}

#[test]
fn malformed_imports_keep_distinct_files_and_equal_range_import_context() {
    let app = "app \"x\" {layout workspace; import {Panel} from \"./mid.ifc\"; actor main {view {<Panel></Panel>}}}";
    let mid = "module {                   import {Panel} from \"./bad.ifc\"; export {Panel};}";
    let bad = "module {export component Panel {view {<p>{missing + }</p>}}}";
    let sources = BTreeMap::from([
        ("app.ifc".into(), app.into()),
        ("mid.ifc".into(), mid.into()),
        ("bad.ifc".into(), bad.into()),
    ]);
    let check = |error: wodget::Diagnostic| {
        assert_eq!(error.source.as_deref(), Some("bad.ifc"));
        assert_eq!(error.file, Some(1));
        assert!(!error.generated);
        let range = error.range.unwrap();
        assert!(bad.get(range.start..range.end).is_some());
        assert_eq!(error.related.len(), 2);
        for (related, source, path, file) in [
            (&error.related[0], mid, "mid.ifc", 2),
            (&error.related[1], app, "app.ifc", 0),
        ] {
            assert_eq!(related.source.as_deref(), Some(path));
            assert_eq!(related.file, Some(file));
            let range = related.range.unwrap();
            assert!(source[range.start..range.end].starts_with("import {Panel}"));
        }
        assert_eq!(error.related[0].range, error.related[1].range);
    };
    check(modules::link("app.ifc", &sources).err().unwrap());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("uix-source-errors-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for (path, source) in &sources {
        std::fs::write(root.join(path), source).unwrap();
    }
    check(
        wodget::source_files::load(&root.join("app.ifc"), None)
            .err()
            .unwrap(),
    );
    let canonical = root.canonicalize().unwrap();
    let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .canonicalize()
        .unwrap();
    assert!(canonical.starts_with(target));
    std::fs::remove_dir_all(canonical).unwrap();
}

#[test]
fn behavior_statement_errors_keep_specific_range_and_expansion_context() {
    let app = "app \"Behavior\" {layout workspace; import {Counter} from \"./counter.ifc\"; actor main {use counter=Counter() lifetime actor {action run=run;} view {<p>ok</p>}}}";
    for statement in [
        "set missing=1;",
        "refresh missing;",
        "cancel missing;",
        "invoke missing(1);",
    ] {
        let library = format!(
            "module {{export behavior Counter() {{expose run; action run(){{if(true){{{statement}}}}}}}}}"
        );
        let error = modules::link(
            "app.ifc",
            &BTreeMap::from([
                ("app.ifc".into(), app.into()),
                ("counter.ifc".into(), library.clone()),
            ]),
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "BEHAVIOR", "{error}");
        assert_eq!(error.source.as_deref(), Some("counter.ifc"));
        assert_eq!(error.file, Some(1));
        let range = error.range.unwrap();
        assert_eq!(&library[range.start..range.end], statement);
        assert!(error.related.iter().any(|related| {
            related.source.as_deref() == Some("app.ifc")
                && related.file == Some(0)
                && related
                    .range
                    .is_some_and(|range| app[range.start..range.end].starts_with("counter=Counter"))
        }));
    }
}

fn spans(value: &serde_json::Value, output: &mut Vec<serde_json::Value>) {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(span) = object.get("span") {
                output.push(span.clone());
            }
            for value in object.values() {
                spans(value, output);
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                spans(value, output);
            }
        }
        _ => (),
    }
}

fn policy() -> Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
}

fn snippet(source: &str, span: wodget::ast::Span) -> &str {
    assert!(!span.generated);
    let range = span.range.expect("authored source span");
    &source[range.start..range.end]
}

#[test]
fn declarations_parameters_and_nested_statements_keep_complete_ranges() {
    use wodget::ast::Statement;
    let source = concat!(
        "app \"Ranges 😀\" {\r\nlayout workspace; ",
        "record Row { label:text; } union Choice { None; Some(number); } ",
        "fn identity(value:option<number>)->option<number>=value; ",
        "component Panel {prop title:text; slot children; view {<p>{title}</p>}} ",
        "actor main {state count:number=0; ",
        "action update(value:number) {set count=value; ",
        "if (value > 0) {set count=2;} else {set count=3;} ",
        "for item in [1,2] limit 2 {set count=item;} ",
        "refresh missing; cancel missing; cancel action missing; } ",
        "view {<p>{count}</p>}}}"
    );
    let p = parser::parse(source).unwrap();
    assert_eq!(snippet(source, p.span), source);
    assert_eq!(
        snippet(source, p.records[0].span),
        "record Row { label:text; }"
    );
    assert_eq!(snippet(source, p.records[0].fields[0].span), "label:text;");
    assert_eq!(
        snippet(source, p.functions[0].parameters[0].span),
        "value:option<number>"
    );
    assert_eq!(
        snippet(source, p.components[0].props[0].span),
        "prop title:text;"
    );
    assert_eq!(
        snippet(source, p.components[0].slots[0].span),
        "slot children;"
    );
    let actor = &p.actors[0];
    assert_eq!(
        snippet(source, actor.state[0].field.span),
        "state count:number=0;"
    );
    let action = &actor.actions[0];
    assert_eq!(snippet(source, action.parameters[0].span), "value:number");
    let expected = [
        "set count=value;",
        "if (value > 0) {set count=2;} else {set count=3;}",
        "for item in [1,2] limit 2 {set count=item;}",
        "refresh missing;",
        "cancel missing;",
        "cancel action missing;",
    ];
    for (statement, expected) in action.body.iter().zip(expected) {
        assert_eq!(snippet(source, statement.span()), expected);
    }
    let Statement::If { yes, no, .. } = &action.body[1] else {
        panic!("if")
    };
    assert_eq!(snippet(source, yes[0].span()), "set count=2;");
    assert_eq!(snippet(source, no[0].span()), "set count=3;");
}

#[test]
fn statement_and_parameter_errors_use_their_authored_ranges() {
    for statement in [
        "refresh missing;",
        "cancel missing;",
        "cancel action missing;",
    ] {
        let source = format!(
            "app \"x\" {{layout workspace; actor main {{action go() {{{statement}}} view {{<p>x</p>}}}}}}"
        );
        let linked = modules::link(
            "app.ifc",
            &BTreeMap::from([("app.ifc".into(), source.clone())]),
        )
        .unwrap();
        let error = linked.check(&policy()).err().unwrap();
        let range = error.range.unwrap();
        assert_eq!(&source[range.start..range.end], statement);
    }
    let app = "app \"x\" {layout workspace; import {bad} from \"./lib.ifc\"; actor main {view {<p>x</p>}}}";
    let library = "module {\r\nexport fn bad(value:Missing)->text=\"x\";}";
    let error = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("lib.ifc".into(), library.into()),
        ]),
    )
    .err()
    .unwrap();
    assert_eq!(error.source.as_deref(), Some("lib.ifc"));
    let range = error.range.unwrap();
    assert_eq!(&library[range.start..range.end], "value:Missing");
}

#[test]
fn checked_ir_keeps_statement_ranges_after_component_specialization() {
    let app = "app \"x\" {layout workspace; import {Counter} from \"./lib.ifc\"; actor main {view {<Counter></Counter>}}}";
    let library = "module { export component Counter { state n:number=0; action go() {set n=n+1;} view {<button on:click={go()}>Go</button>} }}";
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("lib.ifc".into(), library.into()),
        ]),
    )
    .unwrap();
    let out = linked.compile(&policy(), false).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let mut found = vec![];
    spans(&ir["actors"][0]["actions"], &mut found);
    assert!(found.iter().any(|span| {
        if span["file"] != 1 {
            return false;
        }
        let Some(start) = span["range"]["start"].as_u64() else {
            return false;
        };
        let Some(end) = span["range"]["end"].as_u64() else {
            return false;
        };
        &library[start as usize..end as usize] == "set n=n+1;"
    }));
}

#[test]
fn html_attributes_have_ranges_in_ast_ir_and_diagnostics() {
    use wodget::{ast::Node, web::profile::Profile};
    let source = "app \"😀\" {layout workspace; actor main {state title:text=\"x\"; derive frozen:text=title; action go() {} view {<input type=\"text\" bind:value={title}><button title={title} on:click={go()}>Go</button>}}}";
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([("app.ifc".into(), source.into())]),
    )
    .unwrap();
    let Node::Element { attributes, .. } = &linked.program.actors[0].view[0] else {
        panic!("element")
    };
    assert_eq!(snippet(source, attributes[0].span()), "type=\"text\"");
    assert_eq!(snippet(source, attributes[1].span()), "bind:value={title}");
    let out = linked
        .compile_profile(&policy(), false, Profile::Uix1)
        .unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let element = &ir["actors"][0]["view"][0]["Element"];
    let range = &element["attribute_spans"]["bind:value"]["range"];
    let start = range["start"].as_u64().unwrap() as usize;
    let end = range["end"].as_u64().unwrap() as usize;
    assert_eq!(&source[start..end], "bind:value={title}");
    assert_eq!(element["binding"]["span"]["range"], *range);

    for (bad, expected) in [
        (
            source.replace("title={title}", "mystery=\"bad\""),
            "mystery=\"bad\"",
        ),
        (
            source.replace("bind:value={title}", "bind:value={frozen}"),
            "bind:value={frozen}",
        ),
        (
            source.replace("on:click={go()}", "on:unsupported={go()}"),
            "on:unsupported={go()}",
        ),
    ] {
        let linked = modules::link(
            "app.ifc",
            &BTreeMap::from([("app.ifc".into(), bad.clone())]),
        )
        .unwrap();
        let error = linked
            .check_profile(&policy(), Profile::Uix1)
            .err()
            .unwrap();
        let range = error.range.unwrap();
        assert_eq!(&bad[range.start..range.end], expected, "{}", error.message);
    }
}

#[test]
fn expression_and_template_ranges_cover_original_syntax() {
    let source = concat!(
        "app \"😀\" {\r\nlayout workspace; actor main {\r\n",
        "state count:number=1; derive total:number=(count + 2) * 3;\r\n",
        "view {<div title={\"é\" + \"😀\"}>A&amp;B ",
        "{#if count > 0}<p>{(count + 2) * 3}</p>{/if}",
        "{#each [\"😀\", \"é\"] as item key item}<p>{item}</p>{/each}",
        "</div>} }}"
    );
    let program = parser::parse(source).unwrap();
    let mut found = vec![];
    spans(&serde_json::to_value(&program).unwrap(), &mut found);
    let snippets: Vec<_> = found
        .iter()
        .map(|span| {
            assert_eq!(span["file"], 0);
            assert_eq!(span["generated"], false);
            let start = span["range"]["start"].as_u64().unwrap() as usize;
            let end = span["range"]["end"].as_u64().unwrap() as usize;
            &source[start..end]
        })
        .collect();
    for expected in [
        "(count + 2) * 3",
        "(count + 2)",
        "count",
        "2",
        "3",
        "\"é\" + \"😀\"",
        "A&amp;B ",
        "count > 0",
        "[\"😀\", \"é\"]",
        "item",
        "<p>{item}</p>",
    ] {
        assert!(
            snippets.contains(&expected),
            "missing {expected:?} from {snippets:?}"
        );
    }
}

#[test]
fn imported_ir_ranges_resolve_to_their_definition_files() {
    let app = "app \"x\" {layout workspace; import {label} from \"./lib.ifc\"; actor main {view {<p>{label(\"😀\")}</p>}}}";
    let library = "module {\r\n export fn label(value:text)->text=\"é\" + value;\r\n}";
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("lib.ifc".into(), library.into()),
        ]),
    )
    .unwrap();
    let out = linked.compile(&policy(), false).unwrap();
    let mut found = vec![];
    spans(
        &serde_json::from_str(&out.files["ir.json"]).unwrap(),
        &mut found,
    );
    let mut definition = false;
    let mut argument = false;
    for span in found {
        if span["generated"] == true {
            continue;
        }
        let id = span["file"].as_u64().unwrap() as usize;
        let file = linked.manifest.files.iter().find(|f| f.id == id).unwrap();
        let start = span["range"]["start"].as_u64().unwrap() as usize;
        let end = span["range"]["end"].as_u64().unwrap() as usize;
        let range = file.source.range(start, end).unwrap();
        let text = &file.source.text()[range.start..range.end];
        definition |= file.path == "lib.ifc" && text == "\"é\" + value";
        argument |= file.path == "app.ifc" && text == "\"😀\"";
    }
    assert!(definition && argument);
}

#[test]
fn fragment_lexer_errors_and_bom_rejection_refer_to_acquired_bytes() {
    for source in [
        "app \"😀\" {\r\nlayout workspace; actor main {view {<p>{`}</p>}}}",
        "\u{feff}app \"x\" {layout workspace; actor main {view {<p>x</p>}}}",
    ] {
        let error = parser::parse(source).unwrap_err();
        let range = error.range.unwrap();
        assert!(source.is_char_boundary(range.start) && source.is_char_boundary(range.end));
        assert_eq!(
            &source[range.start..range.end],
            if source.starts_with('\u{feff}') {
                "\u{feff}"
            } else {
                "`"
            }
        );
    }
}

#[test]
fn imported_link_errors_preserve_local_line_and_full_expression() {
    let app = "app \"x\" {layout workspace; import {label} from \"./lib.ifc\"; actor main {view {<p>{label()}</p>}}}";
    let library = "module {\r\n export fn label()->text=missing(\"😀\");\r\n}";
    let error = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("lib.ifc".into(), library.into()),
        ]),
    )
    .err()
    .unwrap();
    assert_eq!(error.source.as_deref(), Some("lib.ifc"));
    assert_eq!(error.line, 2);
    assert_eq!(error.severity, wodget::Severity::Error);
    let range = error.range.unwrap();
    assert_eq!(&library[range.start..range.end], "missing(\"😀\")");
}

#[test]
fn function_specializations_retain_distinct_call_sites_and_error_context() {
    let app = "app \"x\" {layout workspace; import {label} from \"./lib.ifc\"; actor main {view {<p>{label(\"a\")}{label(\"b\")}</p>}}}";
    let library = "module {export fn label(value:text)->text=\"prefix\" + value;}";
    let files = BTreeMap::from([
        ("app.ifc".into(), app.into()),
        ("lib.ifc".into(), library.into()),
    ]);
    let linked = modules::link("app.ifc", &files).unwrap();
    let out = linked.compile(&policy(), false).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let mut found = vec![];
    spans(&ir, &mut found);
    let calls: Vec<_> = found
        .iter()
        .filter_map(|span| {
            if span["file"] != 0 {
                return None;
            }
            let start = span["range"]["start"].as_u64()? as usize;
            let end = span["range"]["end"].as_u64()? as usize;
            Some(&app[start..end])
        })
        .collect();
    assert!(calls.contains(&"label(\"a\")") && calls.contains(&"label(\"b\")"));
    assert_eq!(ir["sources"]["1"]["path"], "lib.ifc");
    assert!(!ir["sources"].to_string().contains("prefix"));

    let library = library.replace("\"prefix\"", "false");
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("lib.ifc".into(), library.clone()),
        ]),
    )
    .unwrap();
    let error = linked.check(&policy()).err().unwrap();
    assert_eq!(error.source.as_deref(), Some("lib.ifc"));
    let range = error.range.unwrap();
    assert_eq!(&library[range.start..range.end], "false + value");
    // Invalid definitions are checked before any caller is specialized.
    assert!(error.related.is_empty());

    let invalid_app = app.replace("label(\"a\")", "label(1)");
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), invalid_app.clone()),
            ("lib.ifc".into(), files["lib.ifc"].clone()),
        ]),
    )
    .unwrap();
    let error = linked.check(&policy()).err().unwrap();
    assert_eq!(error.source.as_deref(), Some("app.ifc"));
    let range = error.range.unwrap();
    assert_eq!(&invalid_app[range.start..range.end], "label(1)");
    let definition = error
        .related
        .iter()
        .find(|related| related.source.as_deref() == Some("lib.ifc"))
        .unwrap();
    let range = definition.range.unwrap();
    assert_eq!(
        &files["lib.ifc"][range.start..range.end],
        "\"prefix\" + value"
    );
}

#[test]
fn module_source_snapshots_preserve_exact_content_and_do_not_emit_it() {
    let source =
        "app \"Synthetic secret 😀\" {\r\n layout workspace; actor main {view {<p>Local</p>}}\r\n}";
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([("app.ifc".into(), source.into())]),
    )
    .unwrap();
    let snapshot = &linked.manifest.files[0].source;
    assert_eq!(snapshot.path(), "app.ifc");
    assert_eq!(snapshot.text(), source);
    assert_eq!(snapshot.digest().len(), 64);
    assert_eq!(snapshot.line_starts()[1], source.find('\n').unwrap() + 1);
    assert_eq!(linked.manifest.schema_version, 2);
    let manifest = serde_json::to_string(&linked.manifest).unwrap();
    assert!(!manifest.contains("Synthetic secret"));
    assert!(manifest.contains("sha256"));
}

#[test]
fn parse_diagnostic_byte_ranges_follow_original_unicode_and_crlf_bytes() {
    let source = "app \"😀\" {\r\n layout workspace; actor main {state n:number=;} }";
    let error = parser::parse(source).unwrap_err();
    let range = error.range.expect("source-backed parse diagnostic");
    assert_eq!(&source[range.start..range.end], ";");
    assert_eq!(range.start, source.find("=;").unwrap() + 1);
    assert_eq!(error.line, 2);
}

#[test]
fn imported_expression_diagnostics_use_the_library_snapshot() {
    let app = "app \"x\" {layout workspace; import {Panel} from \"./ui.ifc\"; actor main {view {<Panel></Panel>}}}";
    let library = "module {\r\n export component Panel { view {<p>😀 {missing}</p>} }\r\n}";
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("ui.ifc".into(), library.into()),
        ]),
    )
    .unwrap();
    let policy: Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let error = linked.check(&policy).err().unwrap();
    assert_eq!(error.source.as_deref(), Some("ui.ifc"));
    let range = error.range.expect("mapped library diagnostic");
    assert_eq!(range.start, library.find("missing").unwrap());
    assert_eq!(&library[range.start..range.end], "missing");
}

#[test]
fn css_locations_preserve_unicode_comments_crlf_and_imported_declarations() {
    let css =
        "/* 😀\r\n comment */ @media (min-width: 20px) { .card { color: red; padding: 2px; } }";
    let library = format!("module {{\r\n style {{{css}}}\r\n}}");
    let app =
        "app \"CSS\" {layout workspace; import \"./styles.ifc\"; actor main {view {<p>ok</p>}}}";
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("styles.ifc".into(), library.clone()),
        ]),
    )
    .unwrap();
    let style = &linked.program.styles[0];
    assert_eq!(style.span.file, Some(1));
    assert_eq!(
        snippet(&library, style.span),
        ".card { color: red; padding: 2px; }"
    );
    assert_eq!(snippet(&library, style.selector_span), ".card");
    assert_eq!(snippet(&library, style.property_spans[1]), "padding: 2px");
    assert_eq!(
        snippet(&library, style.media_spans[0]),
        "@media (min-width: 20px)"
    );
    linked.check(&policy()).unwrap();
    for (before, after, expected) in [
        ("padding: 2px", "padding: nonsense", "padding: nonsense"),
        (".card", ".card:unsupported", ".card:unsupported"),
        (
            "min-width: 20px",
            "nonsense: 20px",
            "@media (nonsense: 20px)",
        ),
        (
            "color: red",
            "color: var(--missing)",
            "color: var(--missing)",
        ),
    ] {
        let invalid = library.replace(before, after);
        let result = modules::link(
            "app.ifc",
            &BTreeMap::from([
                ("app.ifc".into(), app.into()),
                ("styles.ifc".into(), invalid.clone()),
            ]),
        );
        let error = match result {
            Ok(linked) => linked.check(&policy()).err().unwrap(),
            Err(error) => error,
        };
        assert_eq!(error.source.as_deref(), Some("styles.ifc"));
        let range = error.range.expect("CSS diagnostic range");
        assert_eq!(&invalid[range.start..range.end], expected);
    }
}

#[test]
fn conditional_and_keyed_view_ranges_survive_component_expansion() {
    let source = "app \"View\" {layout workspace; component Panel {view {{#if true}<p>yes</p>{/if}{#each [1,2] as n key n}<p>{n}</p>{/each}}} actor main {view {<Panel></Panel>}}}";
    let program = parser::parse(source).unwrap();
    let expected = [
        "{#if true}<p>yes</p>{/if}",
        "{#each [1,2] as n key n}<p>{n}</p>{/each}",
    ];
    for (node, expected) in program.components[0].view.iter().zip(expected) {
        assert_eq!(snippet(source, node.span()), expected);
    }
    let p = policy();
    let checked = wodget::check::check(&program, &p).unwrap();
    let out = wodget::web::emit(&checked);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let children = ir["actors"][0]["view"][0]["Scope"]["children"]
        .as_array()
        .unwrap();
    for (node, expected) in children.iter().zip(expected) {
        let metadata = node.as_object().unwrap().values().next().unwrap();
        let range = &metadata["span"]["range"];
        assert_eq!(
            &source[range["start"].as_u64().unwrap() as usize
                ..range["end"].as_u64().unwrap() as usize],
            expected
        );
    }
}

fn origins_at<'a>(
    value: &'a serde_json::Value,
    file: u64,
    start: usize,
    result: &mut Vec<&'a serde_json::Value>,
) {
    match value {
        serde_json::Value::Object(fields) => {
            if fields
                .get("span")
                .is_some_and(|span| span["file"] == file && span["range"]["start"] == start)
                && let Some(origins) = fields.get("origins")
            {
                result.push(origins);
            }
            for child in fields.values() {
                origins_at(child, file, start, result);
            }
        }
        serde_json::Value::Array(values) => {
            for child in values {
                origins_at(child, file, start, result);
            }
        }
        _ => (),
    }
}

#[test]
fn nested_components_aliases_and_fills_preserve_distinct_origin_chains() {
    let leaf = "module {export component Leaf {slot children; view {<section><p>library text</p><slot></slot></section>}}}";
    let barrel = "module {export {Leaf as Panel} from \"./leaf.ifc\";}";
    let app = "app \"Origins\" {layout workspace; import {Panel as Card} from \"./barrel.ifc\"; component Outer {view {<Card><fill name=\"children\"><b>fill text</b></fill></Card>}} actor main {view {<Outer></Outer><Outer></Outer>}}}";
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("leaf.ifc".into(), leaf.into()),
            ("barrel.ifc".into(), barrel.into()),
        ]),
    )
    .unwrap();
    let out = linked
        .compile_profile(&policy(), false, wodget::web::profile::Profile::Uix1)
        .unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let mut text_origins = vec![];
    origins_at(
        &ir["actors"][0]["view"],
        2,
        leaf.find("library text").unwrap(),
        &mut text_origins,
    );
    assert_eq!(text_origins.len(), 2);
    let outer_sites: Vec<_> = app.match_indices("<Outer>").map(|(n, _)| n).collect();
    for (origins, site) in text_origins.iter().zip(outer_sites) {
        let origins = origins.as_array().unwrap();
        assert!(origins.iter().any(|o| o["kind"] == "component_use"
            && o["span"]["file"] == 0
            && o["span"]["range"]["start"] == site));
        assert!(
            origins
                .iter()
                .any(|o| o["kind"] == "import_alias" && o["span"]["file"] == 1)
        );
        assert!(
            origins
                .iter()
                .any(|o| o["kind"] == "import_alias" && o["span"]["file"] == 0)
        );
    }
    assert_ne!(text_origins[0], text_origins[1]);
    let mut fill_origins = vec![];
    origins_at(
        &ir["actors"][0]["view"],
        0,
        app.find("fill text").unwrap(),
        &mut fill_origins,
    );
    assert_eq!(fill_origins.len(), 2);
    for origins in fill_origins {
        assert!(
            origins
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["kind"] == "slot_fill"
                    && o["span"]["range"]["start"] == app.find("<fill").unwrap())
        );
    }
}

#[test]
fn alias_errors_highlight_the_alias_and_warnings_are_structured() {
    let app = "app \"Alias\" {layout workspace; import {Missing as Card} from \"./lib.ifc\"; actor main {view {<p>ok</p>}}}";
    let library = "module {export component Panel {view {<p>ok</p>}}}";
    let error = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("lib.ifc".into(), library.into()),
        ]),
    )
    .err()
    .unwrap();
    let range = error.range.unwrap();
    assert_eq!(&app[range.start..range.end], "Missing as Card");
    assert_eq!(error.source.as_deref(), Some("app.ifc"));
    let app = "app \"Warnings\" {layout workspace; import {Panel} from \"./lib.ifc\"; actor main {view {<Panel></Panel>}}}";
    let library =
        "module {export component Panel {view {{#if true}<p role=\"status\">Saved</p>{/if}}}}";
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("lib.ifc".into(), library.into()),
        ]),
    )
    .unwrap();
    let out = linked
        .compile_profile(&policy(), false, wodget::web::profile::Profile::Uix1)
        .unwrap();
    let warning = &out.warnings[0];
    assert_eq!(warning.code, "UIX_LIVE_REGION_CONDITIONAL");
    assert_eq!(warning.severity, wodget::Severity::Warning);
    assert_eq!(warning.source.as_deref(), Some("lib.ifc"));
    let range = warning.range.unwrap();
    assert_eq!(
        &library[range.start..range.end],
        "<p role=\"status\">Saved</p>"
    );
}

#[test]
fn behavior_actions_keep_definition_and_instance_origins() {
    let app = "app \"Behavior\" {layout workspace; import {Counter} from \"./counter.ifc\"; actor main {use left=Counter(1) lifetime actor {output value=left_value;action increment=left_increment;} use right=Counter(2) lifetime actor {output value=right_value;action increment=right_increment;} view {<p>{left_value} {right_value}</p>}}}";
    let library = "module {export behavior Counter(step:number) {state count:number=0;output value:number=count;expose increment;action increment(){set count=count+step;}}}";
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("counter.ifc".into(), library.into()),
        ]),
    )
    .unwrap();
    let out = linked.compile(&policy(), false).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let actions = ir["actors"][0]["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 2);
    for (action, name) in actions.iter().zip(["left", "right"]) {
        let origins = action["origins"].as_array().unwrap();
        assert!(origins.iter().any(|o| o["kind"] == "behavior_use"
            && o["span"]["file"] == 0
            && o["span"]["range"]["start"] == app.find(&format!("{name}=Counter")).unwrap()));
        assert!(origins.iter().any(|o| o["kind"] == "import_alias"));
        assert_eq!(action["span"]["file"], 1);
        let span = &action["body"][0]["Set"]["span"]["range"];
        assert_eq!(
            &library
                [span["start"].as_u64().unwrap() as usize..span["end"].as_u64().unwrap() as usize],
            "set count=count+step;"
        );
    }
}

#[test]
fn union_variants_and_imported_type_errors_keep_declaration_ranges() {
    let app = "app \"Types\" {layout workspace; import {Choice} from \"./types.ifc\"; actor main {view {<p>ok</p>}}}";
    let library = "module {export union Choice {None; Some(Missing);}}";
    let error = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("types.ifc".into(), library.into()),
        ]),
    )
    .err()
    .unwrap();
    assert_eq!(error.source.as_deref(), Some("types.ifc"));
    let range = error.range.unwrap();
    assert_eq!(&library[range.start..range.end], "Some(Missing);");
    assert!(!error.generated);
    let error = wodget::language::formatter::format("app \"😀\" {\r\n`").unwrap_err();
    assert_eq!(error.code, "LEX_CHARACTER");
    assert!(error.range.is_some());
    assert!(!error.generated);
}

#[test]
fn quoted_component_props_retain_attribute_ranges_in_scope_and_rendered_values() {
    let app = "app \"Quoted\" {layout workspace; import {Panel} from \"./panel.ifc\"; actor main {view {<Panel title=\"hello 😀\"></Panel>}}}";
    let library = "module {export component Panel {prop title:text; view {<p>{title}</p>}}}";
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("panel.ifc".into(), library.into()),
        ]),
    )
    .unwrap();
    let out = linked.compile(&policy(), false).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let scope = &ir["actors"][0]["view"][0]["Scope"];
    for value in [
        &scope["props"]["title"],
        &scope["children"][0]["Element"]["children"][0]["Text"]["value"],
    ] {
        let span = &value["span"];
        assert_eq!(span["file"], 0);
        assert_eq!(span["generated"], false);
        let range = &span["range"];
        assert_eq!(
            &app[range["start"].as_u64().unwrap() as usize
                ..range["end"].as_u64().unwrap() as usize],
            "title=\"hello 😀\""
        );
    }
}

#[test]
fn linker_operation_and_requirement_errors_use_their_declaration() {
    for declaration in [
        "capability rows query(Missing)->text;",
        "capability rows query(text)->Missing;",
    ] {
        let app = format!(
            "app \"Types\" {{layout workspace; import \"./empty.ifc\"; {declaration} actor main {{view {{<p>ok</p>}}}}}}"
        );
        let error = modules::link(
            "app.ifc",
            &BTreeMap::from([
                ("app.ifc".into(), app.clone()),
                ("empty.ifc".into(), "module {}".into()),
            ]),
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "MODULE_NAME");
        assert!(!error.generated);
        let range = error.range.unwrap();
        assert_eq!(&app[range.start..range.end], declaration);
    }
    for requirement in [
        "requires read:query(Missing)->text;",
        "requires read:query(text)->Missing;",
    ] {
        let app = "app \"Types\" {layout workspace; import {Loader} from \"./loader.ifc\"; actor main {view {<p>ok</p>}}}";
        let library = format!("module {{export behavior Loader() {{{requirement}}}}}");
        let error = modules::link(
            "app.ifc",
            &BTreeMap::from([
                ("app.ifc".into(), app.into()),
                ("loader.ifc".into(), library.clone()),
            ]),
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "MODULE_NAME");
        assert_eq!(error.source.as_deref(), Some("loader.ifc"));
        let range = error.range.unwrap();
        assert_eq!(&library[range.start..range.end], requirement);
    }
}

#[test]
fn checked_match_arms_and_arm_diagnostics_retain_header_and_body_ranges() {
    let source = "app \"Match\" {layout workspace; union Choice {None; Some(number);} actor main {state choice:Choice={tag:\"None\",value:null}; state count:number=0; derive label:number=match(choice){None=>0;Some(value)=>value;}; action apply(){match(choice){None=>{set count=0;}Some(value)=>{set count=value;}}} view {<p>{label}</p>}}}";
    let out = wodget::compile(source, &policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let actor = &ir["actors"][0];
    let expr = &actor["derived"][0]["value"]["kind"]["Match"]["arms"][1];
    let statement = &actor["actions"][0]["body"][0]["Match"]["arms"][1];
    for (arm, expected) in [
        (expr, "Some(value)=>value;"),
        (statement, "Some(value)=>{set count=value;}"),
    ] {
        assert_eq!(arm["variant"], "Some");
        let range = &arm["span"]["range"];
        assert_eq!(
            &source[range["start"].as_u64().unwrap() as usize
                ..range["end"].as_u64().unwrap() as usize],
            expected
        );
    }
    for (before, after) in [
        ("Some(value)=>value;", "Unknown(value)=>value;"),
        ("Some(value)=>value;", "None=>1;"),
        ("Some(value)=>value;", "Some=>1;"),
        (
            "Some(value)=>{set count=value;}",
            "Unknown(value)=>{set count=value;}",
        ),
        ("Some(value)=>{set count=value;}", "None=>{set count=1;}"),
        ("Some(value)=>{set count=value;}", "Some=>{set count=1;}"),
    ] {
        let invalid = source.replace(before, after);
        let error = wodget::compile(&invalid, &policy()).err().unwrap();
        let range = error.range.unwrap();
        assert_eq!(&invalid[range.start..range.end], after);
    }
}
