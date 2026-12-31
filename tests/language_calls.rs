use serde_json::Value;
use wodget::{
    check::{Policy, check_profile},
    ide::{IdeEngine, WorkspaceSnapshot, list_resources, read_resource},
    language::formatter,
    modules, parser, wasm,
    web::{self, profile::Profile},
};

const POLICY: &str =
    r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"demo":{"reads":[],"uses":[]}}}"#;

fn engine(source: &str, profile: Profile) -> IdeEngine {
    let mut snap = WorkspaceSnapshot::new();
    snap.set_profile(profile);
    snap.set_file("app.wodget", source).unwrap();
    snap.set_policy(Some("policy.json"), POLICY).unwrap();
    snap.set_entry("app.wodget").unwrap();
    IdeEngine::new(snap)
}

fn catalog() -> Vec<Value> {
    let uri = "wodget://docs/builtins";
    assert!(list_resources().iter().any(|r| r.uri == uri));
    let data: Value = serde_json::from_str(&read_resource(uri).unwrap().text).unwrap();
    data["calls"].as_array().unwrap().clone()
}

#[test]
fn mcp_and_editor_agree_on_names_signatures_and_profiles() {
    let src = r#"app "Calls" { layout workspace; actor demo {
        state xs:list<number>=[1,2];
        derive count:number = length(map(xs, x => x));
        view {<p>{count}</p>}
    }}"#;
    let calls = catalog();
    let refresh = calls
        .iter()
        .find(|row| row["name"] == "form_refresh")
        .unwrap();
    assert_eq!(refresh["min_arity"], 2);
    assert_eq!(refresh["max_arity"], 3);
    assert_eq!(
        refresh["signature"],
        "form_refresh(form, value[, locked]) -> form<T>"
    );
    for retired in [
        "document_outline",
        "document_range_valid",
        "key_anchor",
        "range_anchor",
        "unique_by",
    ] {
        assert!(!calls.iter().any(|row| row["name"] == retired), "{retired}");
    }
    for (profile, label) in [
        (Profile::Legacy, "web-legacy"),
        (Profile::Uix1, "web-uix-1"),
    ] {
        let mut ide = engine(src, profile);
        let items = ide.completions("app.wodget", 3, 1);
        for row in &calls {
            let name = row["name"].as_str().unwrap();
            let item = items.iter().find(|i| i.label == name);
            let supported = row["profiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == label);
            assert_eq!(item.is_some(), supported, "{label} {name}");
            if let Some(item) = item {
                assert!(
                    item.detail
                        .as_ref()
                        .unwrap()
                        .starts_with(row["signature"].as_str().unwrap()),
                    "{name}"
                );
            }
        }
        for name in ["map", "length"] {
            let col = src.lines().nth(2).unwrap().find(name).unwrap() + 1;
            let hover = ide.hover("app.wodget", 3, col).unwrap();
            assert_eq!(hover.kind, "builtin");
            assert_eq!(
                hover.contents,
                items
                    .iter()
                    .find(|i| i.label == name)
                    .unwrap()
                    .detail
                    .clone()
                    .unwrap()
            );
        }
        assert_eq!(
            items.iter().any(|i| i.label == "format_number"),
            profile == Profile::Uix1
        );
    }
}

#[test]
fn advertised_reservations_match_module_and_standalone_declarations() {
    let policy = Policy::from_json(POLICY).unwrap();
    for row in catalog() {
        let name = row["name"].as_str().unwrap();
        let src = format!(
            r#"app "Reservation" {{ layout workspace;
            fn {name}(x:number)->number=x;
            actor demo {{ view {{<p>Hi</p>}} }}
        }}"#
        );
        let program = parser::parse(&src).unwrap_or_else(|e| panic!("{name}: {e}"));
        // An entry with no imports uses the standalone namespace.
        let entry = format!(
            r#"app "Module" {{
            import {{ identity as {name} }} from "./lib.wodget";
            layout workspace; actor demo {{ view {{<p>Hi</p>}} }}
        }}"#
        );
        let lib = "module { export fn identity(x:number)->number=x; }";
        let files = [
            ("app.wodget".into(), entry),
            ("lib.wodget".into(), lib.into()),
        ]
        .into();
        let error = modules::link("app.wodget", &files).err();
        assert_eq!(row["reserved_module"], error.is_some(), "{name}: {error:?}");
        if let Some(e) = error {
            assert_eq!(e.code, "MODULE_BINDING", "{name}: {e}");
        }
        for (profile, label) in [
            (Profile::Legacy, "web-legacy"),
            (Profile::Uix1, "web-uix-1"),
        ] {
            let error = check_profile(&program, &policy, profile).err();
            assert_eq!(
                row["reserved_function"][label],
                error.is_some(),
                "{label} {name}: {error:?}"
            );
            if let Some(e) = error {
                assert_eq!(e.code, "FUNCTION", "{label} {name}: {e}");
            }
        }
    }
}

#[test]
fn indexed_callback_resolves_record_fields_on_the_first_binding() {
    let src = r#"app "Rows" { layout workspace;
        record Row { amount:number; }
        actor demo {
            state rows:list<Row>=[];
            derive sums:list<number>=map_indexed(rows, (row, index) => row.amount + index);
            view {<p>{length(sums)}</p>}
        }
    }"#;
    let mut ide = engine(src, Profile::Uix1);
    let line = src.lines().nth(4).unwrap();
    let col = |name: &str| line.rfind(name).unwrap() + 1;
    let row = ide.hover("app.wodget", 5, col("row")).unwrap();
    assert_eq!(row.ty.as_deref(), Some("Row"), "{row:?}");
    let index = ide.hover("app.wodget", 5, col("index")).unwrap();
    assert_ne!(index.ty.as_deref(), Some("Row"));
    let fields = ide.goto_definition("app.wodget", 5, col("amount"));
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].span.start_line, 2);
    let refs = ide.find_references(&wodget::ide::SymbolQuery::Position {
        file: "app.wodget".into(),
        line: 2,
        column: fields[0].span.start_col,
    });
    assert!(
        refs.iter()
            .any(|r| r.span.start_line == 5 && r.span.start_col == col("amount"))
    );
}

#[test]
fn every_inline_callback_parses_links_checks_formats_and_emits() {
    let mut derives = String::new();
    let mut view = String::new();
    let mut count = 0;
    for row in catalog().iter().filter(|r| r["callback"] != "ordinary") {
        let name = row["name"].as_str().unwrap();
        let (args, result) = match name {
            "map" | "sort_by" | "sort_desc_by" | "distinct_by" => ("xs, x => x", "list<number>"),
            "filter" | "take_while" | "drop_while" => ("xs, x => x > 0", "list<number>"),
            "any" | "all" => ("xs, x => x > 0", "bool"),
            "find" => ("xs, x => x > 0", "option<number>"),
            "map_indexed" => ("xs, (x, i) => x + i", "list<number>"),
            "filter_map" => ("xs, x => item_at(xs,x)", "list<number>"),
            "flat_map" => ("xs, x => [x,x]", "list<number>"),
            "group_by" => ("xs, x => x", "list<Bucket>"),
            "map_option" => ("item_at(xs,0), x => x+1", "option<number>"),
            "and_then" => ("item_at(xs,0), x => item_at(xs,x)", "option<number>"),
            "zip_with" => ("xs, xs, (x, y) => x + y", "list<number>"),
            "fold" => ("xs, 0, (a, x) => a + x", "number"),
            _ => panic!("missing callback case for {name}"),
        };
        let arity = if matches!(name, "zip_with" | "fold") {
            3
        } else {
            2
        };
        assert_eq!(row["min_arity"], arity);
        assert_eq!(row["max_arity"], arity);
        let id = format!("case_{name}");
        derives.push_str(&format!("derive {id}:{result}={name}({args});\n"));
        let display = match result {
            "list<number>" | "list<Bucket>" => format!("length({id})"),
            "option<number>" => format!("value_or({id}, 0)"),
            _ => id,
        };
        view.push_str(&format!("<p>{{text({display})}}</p>"));
        count += 1;
    }
    assert_eq!(count, 18);
    let src = format!(
        r#"app "Callbacks" {{ import {{ numbers }} from "./lib.wodget";
        layout workspace; record Bucket {{ key: number; items: list<number>; }} actor demo {{
        derive xs:list<number>=numbers(); {derives} view {{ {view} }} }} }}"#
    );
    let formatted = formatter::format(&src).unwrap();
    assert_eq!(formatter::format(&formatted).unwrap(), formatted);
    let lib = "module { export fn numbers()->list<number>=[1,2]; }";
    let files = [
        ("app.wodget".into(), formatted),
        ("lib.wodget".into(), lib.into()),
    ]
    .into();
    let linked = modules::link("app.wodget", &files).unwrap();
    let policy = Policy::from_json(&POLICY.replace(
        "\"data\"",
        r#""records":{"Bucket":{"key":"number","items":{"list":"number"}}},"data""#,
    ))
    .unwrap();
    for profile in [Profile::Legacy, Profile::Uix1] {
        let checked = linked.check_profile(&policy, profile).unwrap();
        assert!(web::emit(&checked).files.contains_key("app.js"));
        wasm::emit(&checked).unwrap();
    }
}

#[test]
fn declarations_and_imported_aliases_win_over_fallbacks() {
    let src = r#"app "Aliases" {
        import { original as map_indexed, other as drop, identity as label } from "./lib.wodget";
        layout workspace;
        fn let(n:number)->number=n;
        fn group_by(n:number)->number=let(n);
        actor demo {
            state n-1:number=7;
            derive result:number=group_by((map_indexed(n-1, (2)))) + label(drop(3));
            view {<p>{result}</p>}
        }
    }"#;
    let lib = "module { export fn original(a:number,b:number)->number=a+b; export fn other(n:number)->number=n; export fn identity(n:number)->number=n; }";
    let files = [
        ("app.wodget".into(), src.into()),
        ("lib.wodget".into(), lib.into()),
    ]
    .into();
    let linked = modules::link("app.wodget", &files).unwrap();
    let policy = Policy::from_json(POLICY).unwrap();
    for profile in [Profile::Legacy, Profile::Uix1] {
        let checked = linked.check_profile(&policy, profile).unwrap();
        wasm::emit(&checked).unwrap();
    }
    let mut snap = WorkspaceSnapshot::new();
    snap.set_file("app.wodget", src).unwrap();
    snap.set_file("lib.wodget", lib).unwrap();
    snap.set_entry("app.wodget").unwrap();
    let mut ide = IdeEngine::new(snap);
    let col = src.lines().nth(7).unwrap().find("map_indexed").unwrap() + 1;
    let hover = ide.hover("app.wodget", 8, col).unwrap();
    assert!(hover.contents.contains("original"), "{hover:?}");
    let items = ide.completions("app.wodget", 8, 1);
    assert!(
        items.iter().any(
            |i| i.label == "label" && i.detail.as_ref().is_some_and(|d| d.contains("identity"))
        )
    );
    assert!(!items.iter().any(|i| i.label == "identity"));
    assert!(
        items.iter().any(|i| i.label == "map_indexed"
            && i.detail.as_ref().is_some_and(|d| d.contains("original")))
    );
    let mut bad = files;
    bad.insert(
        "app.wodget".into(),
        src.replace("n-1, (2)", "[1], (x,i)=>x"),
    );
    let error = modules::link("app.wodget", &bad).err().unwrap();
    assert!(error.message.contains("inline callback"), "{error}");
}

#[test]
fn invalid_calls_and_subtraction_have_actionable_diagnostics() {
    let policy = Policy::from_json(POLICY).unwrap();
    for (expr, code, hint) in [
        (
            "scan(xs,x=>[x])",
            "PARSE",
            "does not support inline callbacks",
        ),
        (
            "zip(xs,xs,(x,y)=>x)",
            "PARSE",
            "does not support inline callbacks",
        ),
        ("map(xs,(x,i)=>x)", "PARSE", "map(items, item =>"),
        ("fold(xs,0,x=>x)", "PARSE", "(accumulator, item)"),
        ("map(xs,trim)", "TYPE", "inline callback"),
        ("zip_with(xs,xs,trim)", "TYPE", "(a, b)"),
        ("substring(\"x\",0)", "TYPE", "start, count"),
        ("n-1", "UNKNOWN_STATE", "n - 1"),
    ] {
        let src = format!(
            r#"app "Bad" {{layout workspace; actor demo {{
            state n:number=0; state xs:list<number>=[];
            derive bad:number={expr}; view {{ <p>Hi</p> }} }} }}"#
        );
        let err = match parser::parse(&src) {
            Ok(p) => check_profile(&p, &policy, Profile::Uix1).err().unwrap(),
            Err(e) => e,
        };
        assert_eq!(err.code, code, "{expr} {err}");
        assert!(
            err.message.contains(hint) && err.range.is_some(),
            "{expr} {err}"
        );
        let report = engine(&src, Profile::Uix1).diagnose(false);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == code && d.message.contains(hint)),
            "{expr} {:?}",
            report.diagnostics
        );
    }
}
