#[path = "support/fold_join.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow;
use wodget::{check, parser, web};

#[test]
fn use_case_fixtures_compile() {
    for source in [
        include_str!("../fixtures/plan-review/line-diff.ifc"),
        include_str!("../fixtures/plan-review/tokenizer.ifc"),
    ] {
        fixture::output(source);
    }
}

#[test]
fn retired_document_type_and_outline_builtin_are_rejected() {
    let source = r#"app "Outline" {layout workspace;
      record Heading {node:text;level:number;text:text;}
      actor main {state current:option<document>=null;
        state empty:list<Heading>=[];
        derive headings:list<Heading>=match(current){Some(doc)=>document_outline::<Heading>(doc);None=>empty;};
        view{<p>{length(headings)}</p>}}
    }"#;
    let parsed = parser::parse(source).unwrap();
    let error = check::check_profile(
        &parsed,
        &fixture::policy(source),
        web::profile::Profile::Uix1,
    )
    .err()
    .expect("retired built-in document type must be rejected");
    assert_eq!(error.code, "UNKNOWN_TYPE", "{error}");
}

#[test]
fn collection_types_and_explicit_join_result() {
    for (expression, ty) in [
        ("join::<NoteBody>([],\"\")", "NoteBody"),
        ("join::<NoteBody>(words,\" / \")", "NoteBody"),
        (
            "join::<NoteBody>([NoteBody::literal(\"x\")],\"\")",
            "NoteBody",
        ),
        ("split(NoteBody::literal(\"a b\"),\" \")", "list<NoteBody>"),
        ("item_at(nums,0)", "option<number>"),
        ("drop(nums,1)", "list<number>"),
        ("map_indexed(nums,(n,i)=>n+i)", "list<number>"),
        ("zip_with(nums,words,(n,w)=>text(n)+w)", "list<text>"),
        ("map_indexed(empty(),(n,i)=>n+i)", "list<number>"),
        ("zip_with(empty(),empty(),(a,b)=>a+b)", "list<number>"),
    ] {
        let out = fixture::output(&fixture::program(expression, ty));
        let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        assert_eq!(ir["schema_version"], 44, "{expression}");
    }
}

#[test]
fn collection_typing_and_binding_rejections() {
    for (expression, code) in [
        ("join::<number>(words,\"\")", "TYPE"),
        ("join::<text>(words,\"\")", "TYPE"),
        ("join::<NoteBody,NoteBody>(words,\"\")", "TYPE"),
        ("join::<NoteBody>(nums,\"\")", "TYPE"),
        ("join::<NoteBody>(words,1)", "TYPE"),
        ("split(12,\"\")", "TYPE"),
        ("item_at(1,0)", "TYPE"),
        ("item_at(nums,true)", "TYPE"),
        ("has_value(item_at([null],0))", "TYPE"),
        ("item_at([optional],0)", "TYPE"),
        ("item_at(nums)", "TYPE"),
        ("drop(nums,true)", "TYPE"),
        ("map_indexed(1,(x,i)=>x)", "TYPE"),
        ("map_indexed(nums,(x,x)=>x)", "DUPLICATE"),
        (
            "map_indexed(nums,(x,i)=>map_indexed(nums,(i,j)=>i))",
            "DUPLICATE",
        ),
        ("zip_with(nums,1,(x,y)=>x)", "TYPE"),
        ("zip_with(nums,words,(x,x)=>x)", "DUPLICATE"),
        ("map_indexed(nums,(x,i)=>x)+i", "UNKNOWN_STATE"),
    ] {
        let src = fixture::program(expression, "number");
        let parsed = parser::parse(&src).unwrap();
        let error =
            check::check_profile(&parsed, &fixture::policy(&src), web::profile::Profile::Uix1)
                .err()
                .unwrap();
        assert_eq!(error.code, code, "{expression}: {error}");
    }
    for expression in [
        "map(nums,(x,i)=>x)",
        "map_indexed(nums,(x,i,j)=>x)",
        "zip_with(nums,(x,y)=>x)",
    ] {
        assert!(
            parser::parse(&fixture::program(expression, "number")).is_err(),
            "{expression}"
        );
    }
}

#[test]
fn paired_callbacks_compose_and_format() {
    let source = r#"app "Compose" {layout workspace;
      type ExportText=text{max_utf8_bytes:400000;};
      fn lines(xs:list<text>)->ExportText=join::<ExportText>(map_indexed(xs,(x,i)=>text(i)+x),"\n");
      component Rows{prop xs:list<text>;view{<p>{length(zip_with(xs,xs,(a,b)=>a+b))}</p>}}
      actor main{state xs:list<text>=["a","b"];view{<Rows xs={xs}></Rows>
        {#each xs as row key row}<p>{join(map_indexed(xs,(x,i)=>row+x+text(i))," ")}</p>{/each}
        <p>{length(lines(xs))}</p>}}
    }"#;
    fixture::output(source);
    let formatted = wodget::language::formatter::format(source).unwrap();
    assert!(formatted.contains("join::<ExportText>"));
    fixture::output(&formatted);
    assert_eq!(
        formatted.replace("\r\n", "\n"),
        wodget::language::formatter::format(&formatted)
            .unwrap()
            .replace("\r\n", "\n")
    );
}

#[test]
fn typed_builtin_survives_generic_expansion() {
    let source = r#"app "Generic"{layout workspace;
      type ExportText=text{max_utf8_bytes:400000;};
      fn first<T:Value>(xs:list<T>)->option<T>=item_at(xs,0);
      fn output(xs:list<text>)->ExportText=join::<ExportText>(xs,"\n");
      actor main{view{<p>{length(output(["a"]))}</p><p>{value_or(first::<number>([1]),0)}</p>}}
    }"#;
    fixture::output(source);
}

#[test]
fn collection_results_keep_sources_and_controls() {
    for expression in [
        "value_or(item_at([secret],0),\"\")",
        "join(drop([secret],0),\"\")",
        "text(join::<ExportText>([secret],\"|\"))",
        "text(length(split(join::<ExportText>([secret],\"\"),\" \")))",
        "text(length(zip_with(split(secret,\" \"),[\"a\",\"b\"],(a,b)=>\"constant\")))",
        "join(map_indexed([\"x\"],(x,i)=>secret),\"\")",
        "join(map_indexed(split(secret,\" \"),(x,i)=>text(i)),\"\")",
        "join(zip_with([secret],[\"x\"],(a,b)=>a+b),\"\")",
        "join(zip_with([\"x\"],[secret],(a,b)=>a+b),\"\")",
        "join(zip_with([\"x\"],[\"y\"],(a,b)=>if secret==\"x\" then a else b),\"\")",
        "value_or(item_at([\"a\",\"b\"],if secret==\"x\" then 0 else 1),\"\")",
        "join(drop([\"a\",\"b\"],if secret==\"x\" then 0 else 1),\"\")",
    ] {
        let source = format!(
            r#"app "Flow"{{layout workspace;type ExportText=text{{max_utf8_bytes:400000;}};data out{{value:text="";}}capability send writes out.value;actor main{{uses send;state secret:text="";action go(){{invoke send({expression});}}view{{<input input="secret" bind:value={{secret}}><button on:click={{go()}}>Go</button>}}}}}}"#
        );
        let policy: check::Policy = serde_json::from_value(serde_json::json!({"schema_version":3,"scalars":parser::parse(&source).unwrap().scalars,"data":{"out":{"fields":{"value":"text"}}},"capabilities":{"send":{"store":"out","field":"value"}},"actors":{"main":{"reads":[],"uses":["send"]}}})).unwrap();
        let contract = flow::contract(
            vec![
                flow::input("source", "actor:main/secret"),
                flow::argument("sink", "send", serde_json::json!([])),
            ],
            &[("denied", "source", "sink")],
        );
        flow::violated(
            &parser::parse(&source).unwrap(),
            &policy,
            web::profile::Profile::Uix1,
            &contract,
        );
        let safe = source.replace(
            &format!("invoke send({expression})"),
            &format!(
                "invoke send({})",
                expression.replace("secret", "\"constant\"")
            ),
        );
        flow::passed(
            &parser::parse(&safe).unwrap(),
            &policy,
            web::profile::Profile::Uix1,
            &contract,
        );
    }
}

#[test]
fn existing_operations_keep_versions_and_codegen() {
    for (expression, ty, version) in [
        ("split(\"a b\",\" \")", "list<text>", 38),
        ("join(words,\"\")", "text", 42),
    ] {
        let out = fixture::output(&fixture::program(expression, ty));
        let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        assert_eq!(ir["schema_version"], version);
        assert!(!out.files["app.js"].contains("collection index limit"));
        assert!(!out.files["app.js"].contains("unequal lengths"));
    }
}

#[test]
fn existing_function_names_and_parenthesized_arguments_keep_precedence() {
    let definitions = r#"
      fn drop(a:number,b:number)->number=a+b;
      fn item_at(a:number,b:number)->number=a+b;
      fn document_outline(a:number)->number=a;
      fn map_indexed(a:number,b:number)->number=a+b;
      fn zip_with(a:number,b:number,c:number)->number=a+b+c;
    "#;
    let actor = r#"actor main{view{<p>{drop(1,2)+item_at(1,2)+document_outline(3)+map_indexed(1,(2))+zip_with(1,2,(3))}</p>}}"#;
    let source = format!("app \"Old names\"{{layout workspace;{definitions}{actor}}}");
    for profile in [web::profile::Profile::Legacy, web::profile::Profile::Uix1] {
        let parsed = parser::parse(&source).unwrap();
        let policy = fixture::policy(&source);
        let checked = check::check_profile(&parsed, &policy, profile).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&web::emit(&checked).files["ir.json"])
                .unwrap()["schema_version"],
            38
        );
    }
    let files = std::collections::BTreeMap::from([
        (
            "app.ifc".into(),
            format!(
                "app \"Old names\"{{layout workspace;import {{drop,item_at,document_outline,map_indexed,zip_with}} from \"./lib.ifc\";{actor}}}"
            ),
        ),
        (
            "lib.ifc".into(),
            format!("module {{{}}}", definitions.replace("fn ", "export fn ")),
        ),
    ]);
    let linked = wodget::modules::link("app.ifc", &files).unwrap();
    let policy = fixture::policy(&source);
    let checked =
        check::check_profile(&linked.program, &policy, web::profile::Profile::Uix1).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&web::emit(&checked).files["ir.json"]).unwrap()["schema_version"],
        38
    );
}

#[test]
fn retired_document_range_valid_builtin_is_rejected() {
    let source = r#"app "Ranges"{layout workspace;
      record Position{node:text;offset:number;}record Range{revision:text;start:Position;end:Position;}
      actor main{state range:Range={revision:"r",start:{node:"t",offset:0},end:{node:"t",offset:1}};
      derive valid:bool=document_range_valid("doc","r",range);
      view{<p>{valid}</p>}}}"#;
    let parsed = parser::parse(source).unwrap();
    let error = check::check_profile(
        &parsed,
        &fixture::policy(source),
        web::profile::Profile::Uix1,
    )
    .err()
    .expect("retired built-in document_range_valid must be rejected");
    assert_eq!(error.code, "TYPE", "{error}");
    assert!(
        error.message.contains("unknown function"),
        "expected unknown function error, got: {error}"
    );
}
