#[path = "support/match_defaults.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow_contract;
#[allow(dead_code)]
#[path = "../examples/provider-neutral/fixture.rs"]
mod neutral_fixture;
use serde_json::json;
use wodget::{check, compile, parser, web};

#[test]
fn parser_formatter_migration_preserve_both_forms_and_bindings() {
    for (expression, statement) in [
        (
            "match(v){Some(n)=>n;_=>0;}",
            "match(v){Some(n)=>{set answer=n;}_=>{set answer=0;}}",
        ),
        (
            "match(v){None=>0;_(n)=>n;}",
            "match(v){None=>{set answer=0;}_(n)=>{set answer=n;}}",
        ),
    ] {
        let source = fixture::program("option<number>", expression, statement);
        let parsed = parser::parse(&source).unwrap();
        let wodget::ast::ExprKind::Match { arms, .. } = &parsed.functions[0].body.kind else {
            panic!()
        };
        assert_eq!(arms.len(), 2);
        assert_eq!(arms[1].variant, "_");
        let wodget::ast::Statement::Match { arms, .. } = &parsed.actors[0].actions[0].body[0]
        else {
            panic!()
        };
        assert_eq!(arms.len(), 2);
        assert_eq!(arms[1].variant, "_");
        let formatted = wodget::language::formatter::format(&source).unwrap();
        assert_eq!(
            wodget::language::formatter::format(&formatted).unwrap(),
            formatted
        );
        assert_eq!(
            wodget::migration::source(&formatted).unwrap().text,
            formatted
        );
        let out = compile(&formatted, &fixture::policy(&source)).unwrap();
        assert!(out.files["app.js"].contains("default:"));
        let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        assert_eq!(ir["schema_version"], 40);
    }
}

#[test]
fn shared_admission_rejects_invalid_defaults_on_both_paths() {
    for (expr, stmt) in [
        (
            "A(a)=>a;_=>0;_=>1;",
            "A(a)=>{set answer=a;}_=>{set answer=0;}_=>{set answer=1;}",
        ),
        ("_=>0;A(a)=>a;", "_=>{set answer=0;}A(a)=>{set answer=a;}"),
        ("_(e)=>0;", "_(e)=>{set answer=0;}"),
        ("_=>0;", "_=>{set answer=0;}"),
        (
            "A(a)=>a;_(e)=>0;",
            "A(a)=>{set answer=a;}_(e)=>{set answer=0;}",
        ),
    ] {
        let src = fixture::program("Choice", &format!("match(v){{{expr}}}"), "");
        assert_eq!(
            compile(&src, &fixture::policy(&src)).err().unwrap().code,
            "MATCH",
            "{src}"
        );
        let src = fixture::program("Choice", "0", &format!("match(v){{{stmt}}}"));
        assert_eq!(
            compile(&src, &fixture::policy(&src)).err().unwrap().code,
            "MATCH",
            "{src}"
        );
    }
    for stmt in [false, true] {
        let src = if stmt {
            fixture::program("Choice", "0", "match(v){Empty=>{}_(e)=>{set answer=0;}}")
        } else {
            fixture::program("Choice", "match(v){Empty=>0;_(e)=>0;}", "")
        };
        let src = src.replace("B(number)", "B(text)");
        assert_eq!(
            compile(&src, &fixture::policy(&src)).err().unwrap().code,
            "MATCH"
        );
    }
    let src = fixture::program("Choice", "match(v){A(a)=>a;_=>true;}", "");
    let err = compile(&src, &fixture::policy(&src)).err().unwrap();
    assert_eq!(err.code, "TYPE");
    assert_eq!(err.message, "match arms must return the same type");
}

#[test]
fn named_arm_errors_and_missing_coverage_keep_legacy_diagnostics() {
    for (expr, stmt, ec, em, sc, sm) in [
        (
            "A(a)=>a;",
            "A(a)=>{}",
            "MATCH",
            "match must cover every variant exactly once",
            "TYPE",
            "match must cover every variant",
        ),
        (
            "Z=>0;_=>0;",
            "Z=>{}_=>{}",
            "MATCH",
            "unknown match arm",
            "TYPE",
            "unknown match variant",
        ),
        (
            "A(a)=>a;A(b)=>b;_=>0;",
            "A(a)=>{}A(b)=>{}_=>{}",
            "MATCH",
            "duplicate match arm",
            "TYPE",
            "duplicate variant or incorrect match binding",
        ),
        (
            "A=>0;_=>0;",
            "A=>{}_=>{}",
            "MATCH",
            "match payload binding must match variant",
            "TYPE",
            "duplicate variant or incorrect match binding",
        ),
        (
            "Empty(e)=>0;_=>0;",
            "Empty(e)=>{}_=>{}",
            "MATCH",
            "match payload binding must match variant",
            "TYPE",
            "duplicate variant or incorrect match binding",
        ),
    ] {
        for (source, code, message) in [
            (
                fixture::program("Choice", &format!("match(v){{{expr}}}"), ""),
                ec,
                em,
            ),
            (
                fixture::program("Choice", "0", &format!("match(v){{{stmt}}}")),
                sc,
                sm,
            ),
        ] {
            let err = compile(&source, &fixture::policy(&source)).err().unwrap();
            assert_eq!((err.code.as_str(), err.message.as_str()), (code, message));
        }
    }
}

#[test]
fn unreachable_defaults_warn_in_functions_components_and_actions() {
    let src = fixture::program(
        "option<number>",
        "match(v){Some(n)=>n;None=>0;_=>1;}",
        "match(v){Some(n)=>{set answer=n;}None=>{}_=>{set answer=1;}}",
    );
    let src=src.replace("actor main", "component Unused {prop value:option<number>;view{<p>{match(value){Some(n)=>n;None=>0;_=>1;}}</p>}} actor main");
    let p = parser::parse(&src).unwrap();
    let policy = fixture::policy(&src);
    let checked = check::check(&p, &policy).unwrap();
    assert_eq!(
        checked
            .warnings
            .iter()
            .filter(|w| w.code == "MATCH_UNREACHABLE")
            .count(),
        3
    );
    assert!(
        checked
            .warnings
            .iter()
            .all(|w| w.message == "default match arm is unreachable"
                && w.severity == wodget::Severity::Warning)
    );
}

#[test]
fn defaults_admit_every_existing_match_family_and_check_unreachable_bodies() {
    for (ty, expr, stmt) in [
        (
            "snapshot<number>",
            "match(v){Ready(n)=>n;_=>0;}",
            "match(v){Ready(n)=>{set answer=n;}_=>{set answer=0;}}",
        ),
        (
            "outcome<number>",
            "match(v){Returned(n)=>n;_=>0;}",
            "match(v){Returned(n)=>{set answer=n;}_=>{set answer=0;}}",
        ),
        (
            "Choice",
            "match(v){Empty=>0;_(n)=>n;}",
            "match(v){Empty=>{set answer=0;}_(n)=>{set answer=n;}}",
        ),
    ] {
        let src = fixture::program(ty, expr, stmt);
        compile(&src, &fixture::policy(&src)).unwrap();
    }
    for expr in [
        "match(v){Some(n)=>n;None=>0;_=>true;}",
        "match(v){Some(n)=>n;None=>0;_(n)=>n;}",
    ] {
        let src = fixture::program("option<number>", expr, "");
        let err = compile(&src, &fixture::policy(&src)).err().unwrap();
        assert_eq!(
            err.code,
            if expr.contains("_(n)") {
                "MATCH"
            } else {
                "TYPE"
            }
        );
    }
    let src = include_str!("../fixtures/match-defaults/reducer-105.ifc");
    assert_eq!(parser::parse(src).unwrap().unions[0].variants.len(), 105);
    compile(src, &fixture::policy(src)).unwrap();
}

#[test]
fn unused_generic_bodies_retain_unreachable_warnings() {
    let src = r#"app "Generic warnings"{layout workspace;
    fn unused<T:Value>(v:option<T>)->number=match(v){Some(x)=>1;None=>0;_=>2;};
    component Unused<T:Value>{prop value:option<T>;view{<p>{match(value){Some(x)=>1;None=>0;_=>2;}}</p>}}
    behavior UnusedBehavior<T:Value>(v:option<T>){output result:number=match(v){Some(x)=>1;None=>0;_=>2;};}
    actor main{view{<p>Unused</p>}}}"#;
    let p = parser::parse(src).unwrap();
    let policy = fixture::policy(src);
    let checked = check::check_profile(&p, &policy, web::profile::Profile::Uix1).unwrap();
    assert_eq!(
        checked
            .warnings
            .iter()
            .filter(|w| w.code == "MATCH_UNREACHABLE")
            .count(),
        3
    );
    assert!(
        checked
            .warnings
            .iter()
            .all(|w| w.severity == wodget::Severity::Warning)
    );
}

#[test]
fn underscore_variant_is_reserved_in_source_and_provider_contracts() {
    let src = fixture::program("Choice", "0", "").replace("Empty;", "_;");
    assert_eq!(
        compile(&src, &fixture::policy(&src)).err().unwrap().code,
        "MATCH"
    );
    use wodget::providers::neutral::contract::{self, Contract, Limits};
    let raw = json!({"schema_version":1,"abi":"pn2","codec":"pn_value1","schemas":{"Reply":{"kind":"union","variants":{"_":null}}},"operations":{"read":{"kind":"query","input":{"kind":"text"},"output":{"kind":"named","name":"Reply"},"ports":[],"limits":Limits::default(),"errors":"host_failure1","retry":"no_automatic_retry"}}});
    let c: Contract = serde_json::from_value(raw).unwrap();
    assert!(matches!(
        contract::validate(c),
        Err(wodget::providers::neutral::Error::Schema)
    ));
}

#[test]
fn provider_neutral_defaults_select_the_aware_ir_version() {
    use wodget::providers::neutral::{
        abi::{Delivery, Trust},
        admission::{self, Inputs},
    };
    let fixture = neutral_fixture::Fixture::new(
        "http://127.0.0.1:5180",
        Delivery::Runtime,
        Trust::TrustedHost,
    );
    let mut files = fixture.files();
    let source=files["app.wodget"].replace("actor notes {", "actor notes { state optional:option<number>=1; derive fallback:number=match(optional){None=>0;_(n)=>n;};");
    files.insert("app.wodget".into(), source);
    let linked = wodget::modules::link("app.wodget", &files).unwrap();
    let inputs = Inputs::validate(fixture.package).unwrap();
    let checked = admission::check(
        &linked.program,
        &fixture.policy,
        web::profile::Profile::Uix1,
        &inputs,
        &fixture.approval,
    )
    .unwrap();
    let out = checked.inspection_artifacts();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 41);
}

#[test]
fn payload_and_tag_flows_through_default_remain_in_the_graph() {
    let src = r#"app "Flow"{layout workspace;union Choice{A(text);B(text);C(text);}data out{value:text="";}capability publish writes out.value;
    fn reduce(v:Choice)->text=match(v){A(a)=>a;_(e)=>e;};
    actor main{uses publish;state secret:text="";action expr(){invoke publish(reduce(Choice::B(secret)));}action stmt(){match(Choice::C(secret)){A(a)=>{invoke publish(a);}_(e)=>{invoke publish(e);}}}action control(){match(secret=="" ){}}
    view{<input input="secret" bind:value={secret}><button on:click={expr()}>Expr</button><button on:click={stmt()}>Stmt</button>}}}"#;
    let src=src.replace("action control(){match(secret==\"\" ){}}", "action control(){match(if secret==\"\" then Choice::A(\"a\") else Choice::C(\"c\")){A(a)=>{}_=>{invoke publish(\"constant\");}}}");
    let policy:check::Policy=serde_json::from_value(json!({"schema_version":3,"data":{"out":{"fields":{"value":"text"}}},"capabilities":{"publish":{"store":"out","field":"value"}},"unions":{"Choice":{"A":"text","B":"text","C":"text"}},"actors":{"main":{"reads":[],"uses":["publish"]}}})).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("secret", "actor:main/secret"),
            flow_contract::argument("sink", "publish", json!([])),
        ],
        &[("no_flow", "secret", "sink")],
    );
    // Keep each route independent: another unsafe arm must not hide a missing
    // dependency in the route under test.
    for action in ["expr", "stmt", "control"] {
        let mut p = parser::parse(&src).unwrap();
        p.actors[0].actions.retain(|a| a.name == action);
        // A single real activation; preserve the input site and its source.
        let activation = parser::parse(
            &src.replace("on:click={expr()}", &format!("on:click={{{action}()}}"))
                .replace("on:click={stmt()}", &format!("on:click={{{action}()}}")),
        )
        .unwrap();
        p.actors[0].view = activation.actors[0].view.clone();
        flow_contract::violated(&p, &policy, web::profile::Profile::Uix1, &contract);
    }
}

#[test]
fn large_reducer_stays_compact_and_records_artifact_sizes() {
    let mut records = vec![];
    for (variants, named, exhaustive) in [
        (25, 0, false),
        (105, 0, false),
        (201, 0, false),
        (105, 8, false),
        (105, 0, true),
        (201, 0, true),
    ] {
        let source = fixture::large(variants, named, exhaustive);
        let p = parser::parse(&source).unwrap();
        let policy = fixture::policy(&source);
        let checked = check::check_profile(&p, &policy, web::profile::Profile::Uix1).unwrap();
        let out = web::static_execution::emit(&checked, None).unwrap();
        let standalone = web::emit(&checked);
        let ir = standalone.files["ir.json"].clone();
        let config = standalone.files["app.js"]
            .split_once("const program = ")
            .unwrap()
            .1
            .split_once(";\n")
            .unwrap()
            .0;
        let config: serde_json::Value = serde_json::from_str(config).unwrap();
        let code_bytes = config["actors"][0]["code"].as_str().unwrap().len();
        let js = &out.files["app.js"];
        let parsed: serde_json::Value = serde_json::from_str(&ir).unwrap();
        let arms = parsed["actors"][0]["derived"][0]["value"]["kind"]["Match"]["arms"]
            .as_array()
            .expect("one compact match");
        assert_eq!(arms.len(), if exhaustive { variants } else { named + 2 });
        if !exhaustive {
            assert!(js.contains("default:"));
        }
        records.push(json!({"variants":variants,"named_error_arms":named,"exhaustive":exhaustive,"arms":arms.len(),"ir.json":ir.len(),"app.mjs":js.len(),"actor_code":code_bytes}));
    }
    assert_eq!(records[0]["actor_code"], records[1]["actor_code"]);
    assert_eq!(records[1]["actor_code"], records[2]["actor_code"]);
    assert!(records[1]["ir.json"].as_u64().unwrap() * 4 < records[4]["ir.json"].as_u64().unwrap());
    assert!(records[1]["app.mjs"].as_u64().unwrap() < records[4]["app.mjs"].as_u64().unwrap());
    assert!(records[1]["ir.json"].as_u64().unwrap() < records[3]["ir.json"].as_u64().unwrap());
    println!(
        "MATCH_SIZE {}",
        serde_json::to_string_pretty(&records).unwrap()
    );
}
