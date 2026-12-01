#[path = "support/fold_join.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow;
#[allow(dead_code)]
#[path = "../examples/provider-neutral/fixture.rs"]
mod neutral;
use wodget::{check, parser, web};

#[test]
#[ignore = "manual compiler timing evidence, not a latency assertion"]
fn fold_join_compiler_benchmark() {
    use std::time::Instant;
    for calls in [1, 8] {
        let numbers = (0..1000)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let declarations = (0..calls)
            .map(|i| format!("derive r{i}:number=fold([{numbers}],0,(a,x)=>a+x);"))
            .collect::<String>();
        let source = format!(
            "app \"Compiler timing\"{{layout workspace;actor main{{{declarations}view{{<p>{{r0}}</p>}}}}}}"
        );
        let policy = fixture::policy(&source);
        for sample in 0..7 {
            let start = Instant::now();
            let parsed = parser::parse(std::hint::black_box(&source)).unwrap();
            let parsed_at = Instant::now();
            let checked =
                check::check_profile(&parsed, &policy, web::profile::Profile::Uix1).unwrap();
            let checked_at = Instant::now();
            let out = web::emit(&checked);
            println!(
                "FOLD_COMPILER calls={calls} sample={sample} parse_ms={:.3} check_ms={:.3} emit_ms={:.3} js={} ir={}",
                (parsed_at - start).as_secs_f64() * 1000.,
                (checked_at - parsed_at).as_secs_f64() * 1000.,
                checked_at.elapsed().as_secs_f64() * 1000.,
                out.files["app.js"].len(),
                out.files["ir.json"].len()
            );
            std::hint::black_box(out);
        }
    }
}

#[test]
fn append_specialization_requires_exact_numeric_binders() {
    let fast = fixture::output(&fixture::program(
        "fold(nums,empty(),(a,x)=>append(a,x))",
        "list<number>",
    ));
    assert!(fast.files["app.js"].contains("scratch.push(value)"));
    for body in [
        "append(a,x+1)",
        "append(reverse(a),x)",
        "if x==1 then append(a,x) else a",
    ] {
        let out = fixture::output(&fixture::program(
            &format!("fold(nums,empty(),(a,x)=>{body})"),
            "list<number>",
        ));
        assert!(
            !out.files["app.js"].contains("scratch.push(value)"),
            "{body}"
        );
    }
    let text = fixture::output(&fixture::program(
        "fold(words,words,(a,x)=>append(a,x))",
        "list<text>",
    ));
    assert!(!text.files["app.js"].contains("scratch.push(value)"));
}

#[test]
fn types_and_bindings_are_checked() {
    for (expr, ty) in [
        ("fold(nums,0,(n,x)=>n+x)", "number"),
        ("fold(nums,empty(),(a,x)=>append(a,x))", "list<number>"),
        ("fold(nums,optional,(a,x)=>x)", "option<number>"),
        (
            "fold(nums,find(empty(),z=>true),(a,x)=>x)",
            "option<number>",
        ),
        ("fold(nums,null,(a,x)=>a)", "option<number>"),
        ("fold(nums,0,(a,x)=>fold(nums,a,(b,y)=>b+y))", "number"),
        ("join(words,\" \")", "text"),
        (
            "join([NoteBody::literal(\"a\"),NoteBody::literal(\"b\")],\" \")",
            "NoteBody",
        ),
    ] {
        fixture::output(&fixture::program(expr, ty));
    }
    for (expr, code) in [
        ("fold(1,0,(a,x)=>a)", "TYPE"),
        ("fold(nums,0,(a,x)=>true)", "TYPE"),
        ("fold(nums,[],(a,x)=>a)", "TYPE"),
        ("fold(nums,find([],z=>true),(a,x)=>a)", "TYPE"),
        ("fold(nums,find([[]],z=>true),(a,x)=>a)", "TYPE"),
        ("fold(nums,[find([],z=>true)],(a,x)=>a)", "TYPE"),
        ("fold(nums,0,(a,a)=>a)", "DUPLICATE"),
        ("map(nums,x=>fold(nums,0,(x,y)=>x+y))", "DUPLICATE"),
        ("fold(nums,0)", "TYPE"),
        ("join(nums,\" \")", "TYPE"),
        ("join(words,0)", "TYPE"),
        ("join(words)", "TYPE"),
    ] {
        let src = fixture::program(expr, "number");
        let p = parser::parse(&src).unwrap();
        let err = check::check(&p, &fixture::policy(&src)).err().unwrap();
        assert_eq!(err.code, code, "{expr}: {err}");
        if expr.contains("[],") || expr.contains("[[]]") {
            assert!(err.message.contains("initial value a type"));
        }
    }
    for expr in [
        "map(nums,(a,b)=>a)",
        "fold(nums,0,(a,b)=>a,0)",
        "fold(nums,0,a=>a)",
    ] {
        assert!(
            parser::parse(&fixture::program(expr, "number")).is_err(),
            "{expr}"
        );
    }
}

#[test]
fn formatter_roundtrips_and_fold_has_its_own_ir_node() {
    let src = fixture::program(r#"fold(nums,0,(n,x)=>n+length(join(words," ")))"#, "number");
    let formatted = wodget::language::formatter::format(&src.replace("\r\n", "\n")).unwrap();
    assert_eq!(
        wodget::language::formatter::format(&formatted).unwrap(),
        formatted
    );
    let out = fixture::output(&formatted);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 42);
    assert!(out.files["ir.json"].contains("\"Fold\""));
    assert!(out.files["app.js"].contains("foldBudget"));
    assert_eq!(
        wodget::migration::source(&formatted).unwrap().text,
        formatted
    );
}

#[test]
fn legacy_program_keeps_its_version_and_has_no_fold_runtime() {
    let out = fixture::output(&fixture::program("length(nums)", "number"));
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert!(!out.files["app.js"].contains("foldBudget"));
    assert!(!out.files["app.js"].contains("foldCheck:"));
}

#[test]
fn pure_functions_components_and_each_preserve_both_lexical_bindings() {
    let src = r#"app "Compose" {layout workspace;
    fn total(xs:list<number>)->number=fold(xs,0,(n,x)=>n+x);
    component Count {prop rows:list<number>;view{<p>{fold(rows,0,(a,x)=>a+x)}</p>}}
    actor main {state rows:list<number>=[1,2,3];view{
      <Count rows={rows}></Count>
      {#each rows as row key row}<p>{fold(rows,row,(a,x)=>a+x)}</p>{/each}
      <output>{total(rows)}</output>
    }}
    }"#;
    fixture::output(src);
}

#[test]
fn fold_and_join_flow_dependencies_and_controls_are_retained() {
    for expression in [
        "fold([1,2],secret,(a,x)=>a)",
        "fold(split(secret,\" \"),\"\",(a,x)=>x)",
        "fold([1,2],\"\",(a,x)=>secret)",
        // First iteration places secret into the accumulator. Only a later
        // iteration moves its dependency to the returned value's control.
        "fold([1,2],\"\",(a,x)=>if x==1 then secret else if a==\"s\" then \"yes\" else \"no\")",
        "join([secret],\"\")",
        "join([\"a\",\"b\"],secret)",
    ] {
        let source = format!(
            r#"app "Flow"{{layout workspace;data out{{value:text="";}}capability send writes out.value;actor main{{uses send;state secret:text="";action go(){{invoke send({expression});}}view{{<input input="secret" bind:value={{secret}}><button on:click={{go()}}>Go</button>}}}}}}"#
        );
        let policy:check::Policy=serde_json::from_value(serde_json::json!({"schema_version":3,"data":{"out":{"fields":{"value":"text"}}},"capabilities":{"send":{"store":"out","field":"value"}},"actors":{"main":{"reads":[],"uses":["send"]}}})).unwrap();
        let contract = flow::contract(
            vec![
                flow::input("secret", "actor:main/secret"),
                flow::argument("sink", "send", serde_json::json!([])),
            ],
            &[("no_flow", "secret", "sink")],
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
                expression.replace("secret", "\"public\"")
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
fn provider_neutral_selects_43_and_defaults_remain_a_superset() {
    use wodget::providers::neutral::{
        abi::{Delivery, Trust},
        admission::{self, Inputs},
    };
    let f = neutral::Fixture::new(
        "http://127.0.0.1:5180",
        Delivery::Runtime,
        Trust::TrustedHost,
    );
    let mut files = f.files();
    let source=files["app.wodget"].replace("actor notes {","actor notes { derive count:number=fold([1,2],0,(a,x)=>a+x); derive missing:number=match(find([1],x=>true)){None=>0;_(n)=>n;};");
    files.insert("app.wodget".into(), source);
    let linked = wodget::modules::link("app.wodget", &files).unwrap();
    let inputs = Inputs::validate(f.package).unwrap();
    let checked = admission::check(
        &linked.program,
        &f.policy,
        web::profile::Profile::Uix1,
        &inputs,
        &f.approval,
    )
    .unwrap();
    let out = checked.inspection_artifacts();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 43);
}

#[test]
fn recursion_and_binding_escape_remain_rejected() {
    let src = r#"app "Cycle"{layout workspace;fn f(xs:list<number>)->number=fold(xs,0,(a,x)=>f(xs));actor main{view{<p>{f([1])}</p>}}}"#;
    let p = parser::parse(src).unwrap();
    assert_eq!(
        check::check(&p, &fixture::policy(src)).err().unwrap().code,
        "FUNCTION_CYCLE"
    );
    let src = fixture::program("fold(nums,0,(a,x)=>a+x)+a", "number");
    let p = parser::parse(&src).unwrap();
    assert_eq!(
        check::check(&p, &fixture::policy(&src)).err().unwrap().code,
        "UNKNOWN_STATE"
    );
}

#[test]
fn result_growth_has_preflight_before_the_allocation() {
    // Inspect the actor's actual executable code, rather than accepting any
    // eventual VALUE_REJECTED from its post-step validator.
    for body in [
        "a+a",
        "match(find([a],z=>true)){Some(v)=>v+v;None=>a;}",
        "(if true then Boxed{value:a+a} else Boxed{value:a}).value",
        "value_or(find(empty(),z=>true),a+a)",
        "join(map([a],v=>v+v),\"\")",
        "join(append(empty(),a+a),\"\")",
        "value_or(find(emptyBoxes(),z=>true),Boxed{value:a+a}).value",
    ] {
        let src = format!(
            r#"app "Allocation"{{layout workspace;record Boxed{{value:text;}}fn emptyBoxes()->list<Boxed>=[];fn empty()->list<text>=[];actor main{{state seed:text="x";derive result:text=fold([1],seed,(a,x)=>{body});view{{<p>{{result}}</p>}}}}}}"#
        );
        let out = fixture::output(&src);
        let config = out.files["app.js"]
            .split_once("const program = ")
            .unwrap()
            .1
            .split_once(";\n")
            .unwrap()
            .0;
        let config: serde_json::Value = serde_json::from_str(config).unwrap();
        let code = config["actors"][0]["code"].as_str().unwrap();
        assert!(code.contains("foldText(["), "{body}: {code}");
        assert!(!code.contains(" + locals["), "{body}: unguarded growth");
        for guard in ["if(u>bytes||u>units)throw", "if(n>bytes)throw"] {
            assert!(code.find(guard).unwrap() < code.find("items.join(separator)").unwrap());
        }
    }
}
