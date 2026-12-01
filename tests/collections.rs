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
fn outline_uses_an_author_named_exact_record_and_an_owned_document() {
    let source = r#"app "Outline" {layout workspace;
      record Heading {node:text;level:number;text:text;}
      actor main {state current:option<document>=null;
        state empty:list<Heading>=[];
        derive headings:list<Heading>=match(current){Some(doc)=>document_outline::<Heading>(doc);None=>empty;};
        view{<p>{length(headings)}</p>}}
    }"#;
    let out = fixture::output(source);
    assert!(out.files["app.js"].contains("contentOutline:"));
    for changed in [
        source.replace("level:number", "level:text"),
        source.replace("node:text", "id:text"),
        source.replace(
            "document_outline::<Heading>(doc)",
            "document_outline::<Heading>(1)",
        ),
        source.replace(
            "document_outline::<Heading>(doc)",
            "document_outline::<text>(doc)",
        ),
    ] {
        let parsed = parser::parse(&changed).unwrap();
        let error = check::check_profile(
            &parsed,
            &fixture::policy(&changed),
            web::profile::Profile::Uix1,
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "TYPE", "{error}");
    }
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
fn document_range_valid_is_typed_and_actor_owned() {
    let source = r#"app "Ranges"{layout workspace;
      record Position{node:text;offset:number;}record Range{revision:text;start:Position;end:Position;}
      actor main{state doc:option<document>=null;state range:Range={revision:"r",start:{node:"t",offset:0},end:{node:"t",offset:1}};
      derive valid:bool=match(doc){Some(d)=>document_range_valid(d,"r",range);None=>false;};
      view{<p>{valid}</p>}}}"#;
    let out = fixture::output(source);
    assert!(out.files["app.js"].contains("api.contentRangeValid("));
    assert!(!out.files["app.js"].contains("text:selected.toString()"));
    for changed in [
        source.replace("offset:number", "offset:text"),
        source.replace(
            "document_range_valid(d,\"r\",range)",
            "document_range_valid(1,\"r\",range)",
        ),
        source.replace(
            "document_range_valid(d,\"r\",range)",
            "document_range_valid(d,1,range)",
        ),
    ] {
        assert!(
            parser::parse(&changed)
                .and_then(|p| check::check_profile(
                    &p,
                    &fixture::policy(&changed),
                    web::profile::Profile::Uix1
                )
                .map(|_| ()))
                .is_err()
        );
    }
}

#[test]
fn document_range_valid_keeps_argument_dependencies() {
    for expression in [
        "document_range_valid(d,secret,range)",
        "document_range_valid(d,\"r\",Range {revision:secret,start:range.start,end:range.end})",
        "document_range_valid(d,\"r\",Range {revision:\"r\",start:Position {node:secret,offset:0},end:range.end})",
        "document_range_valid(d,\"r\",Range {revision:\"r\",start:Position {node:\"t\",offset:if secret==\"yes\" then 0 else 1},end:range.end})",
    ] {
        let source = format!(
            r#"app "Range flow"{{layout workspace;
        record Position{{node:text;offset:number;}} record Range{{revision:text;start:Position;end:Position;}}
        data out{{value:text="";}} capability send writes out.value;
        actor main{{uses send;state secret:text="";state doc:option<document>=null;
        state range:Range={{revision:"r",start:{{node:"t",offset:0}},end:{{node:"t",offset:1}}}};
        action go(){{match(doc){{Some(d)=>{{invoke send(text({expression}));}}None=>{{}}}}}}
        view{{<input input="secret" bind:value={{secret}}><button on:click={{go()}}>Go</button>}}}}}}"#
        );
        let mut policy = serde_json::to_value(fixture::policy(&source)).unwrap();
        policy["data"] = serde_json::json!({"out":{"fields":{"value":"text"}}});
        policy["capabilities"] = serde_json::json!({"send":{"store":"out","field":"value"}});
        let policy = serde_json::from_value(policy).unwrap();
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
            &format!("text({expression})"),
            &format!("text({})", expression.replace("secret", "\"constant\"")),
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
fn outline_infers_context_through_typed_boundaries() {
    let prefix = r#"app "Outline context"{layout workspace;
    record Heading{node:text;level:number;text:text;}
    record Envelope{headings:list<Heading>;}
    fn use_headings(h:list<Heading>)->number=length(h);
    fn outline(doc:document)->list<Heading>=document_outline(doc);
    fn wrap(doc:document)->Envelope=Envelope{headings:document_outline(doc)};
    actor main{state current:option<document>=null;state empty:list<Heading>=[];
    "#;
    for expression in [
        "document_outline(doc)",
        "if true then document_outline(doc) else empty",
        "outline(doc)",
        "wrap(doc).headings",
    ] {
        let source = format!(
            "{prefix} derive headings:list<Heading>=match(current){{Some(doc)=>{expression};None=>empty;}};view{{<p>{{length(headings)}}</p>}}}}}}"
        );
        fixture::output(&source);
        let formatted = wodget::language::formatter::format(&source).unwrap();
        fixture::output(&formatted);
    }
    let source = format!(
        "{prefix} derive count:number=match(current){{Some(doc)=>use_headings(document_outline(doc));None=>0;}};view{{<p>{{count}}</p>}}}}}}"
    );
    fixture::output(&source);
    let missing = source.replace(
        "use_headings(document_outline(doc))",
        "length(document_outline(doc))",
    );
    let p = parser::parse(&missing).unwrap();
    let e = check::check_profile(&p, &fixture::policy(&missing), web::profile::Profile::Uix1)
        .err()
        .unwrap();
    assert_eq!(e.code, "TYPE");
    assert!(e.message.contains("context"));
}

#[test]
fn contextual_outline_survives_component_scope_and_assignment() {
    let source = r#"app "Context component"{layout workspace;
    record Heading{node:text;level:number;text:text;}
    component Outline{prop headings:list<Heading>;view{<p>{length(headings)}</p>}}
    actor main{state documents:list<document>=[];state headings:list<Heading>=[];
      action refresh(doc:document){set headings=document_outline(doc);}
      view{{#each documents as doc key length(document_outline::<Heading>(doc))}
        <Outline headings={document_outline(doc)}></Outline>
      {/each}}
    }}"#;
    fixture::output(source);
}
