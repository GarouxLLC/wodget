#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    check::Policy,
    compile,
    flow_contract::{analysis::Report, vocabulary::DependencyKind},
    parser,
    web::profile::Profile,
};
fn dependency(report: &Report, rule: &str) -> Option<DependencyKind> {
    report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"))
        .dependency
}
fn policy() -> Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
}
fn app(definitions: &str, body: &str) -> String {
    format!(r#"app "Maturity" {{layout workspace;{definitions} actor main {{{body}}}}}"#)
}
#[test]
fn unions_are_exhaustive_and_functions_are_lexically_pure() {
    let defs = r#"union Choice {Empty; Selected(text);} fn describe(c:Choice)->text = match(c){Empty => "None";Selected(value)=>value;};"#;
    let body = r#"state choice:Choice={tag:"Empty",value:null}; action select(){set choice=Choice::Selected("yes");} view{<button on:click={select()}>Select</button><p>{describe(choice)}</p>}"#;
    let source = app(defs, body);
    let out = compile(&source, &policy()).unwrap();
    assert!(out.files["app.js"].contains("switch(matched.tag)"));
    for invalid in [
        source.replace("Empty => \"None\";", ""),
        source.replace(
            "Selected(value)=>value;",
            "Selected(value)=>value;Selected(other)=>other;",
        ),
        source.replace("Choice::Selected(\"yes\")", "Choice::Selected(1)"),
        source.replace("Selected(value)=>value;", "Selected(value)=>choice;"),
    ] {
        assert!(compile(&invalid, &policy()).is_err(), "{invalid}");
    }
}
#[test]
fn collection_transforms_check_scopes_and_predicates() {
    let s = app(
        "fn twice(n:number)->number=n*2;",
        r#"state values:list<number>=[1,2,3];derive doubled:list<number>=map(values,item=>twice(item));derive chosen:list<number>=filter(doubled,item=>item>2);view{<p>{length(chosen)}</p><p>{any(values,item=>item>2)}</p>}"#,
    );
    assert!(compile(&s, &policy()).is_ok());
    assert!(compile(&s.replace("item=>item>2", "item=>item+2"), &policy()).is_err());
    assert!(compile(&s.replace("n*2", "values"), &policy()).is_err());
}
#[test]
fn unused_pure_functions_cannot_capture_or_recurse() {
    for defs in [
        "fn bad()->text=secret;",
        "fn bad(n:number)->number=bad(n);",
        "fn a(n:number)->number=b(n);fn b(n:number)->number=a(n);",
        "fn bad(n:number)->bool=n;",
    ] {
        assert!(
            compile(
                &app(defs, "state secret:text=\"x\";view{<p>ok</p>}"),
                &policy()
            )
            .is_err()
        );
    }
}
#[test]
fn component_definitions_and_dependency_plans_are_preserved() {
    let out=compile(&app("component Label {prop value:text;view{<p>{value}</p>}}","state value:text=\"x\";action change(){set value=\"next\";}view{<Label value={value}></Label>}"),&policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["components"][0]["name"], "Label");
    assert_eq!(ir["actors"][0]["view"][0]["Scope"]["definition"], 0);
    assert_eq!(
        ir["actors"][0]["reactivity"]["view"],
        serde_json::json!(["state:value"])
    );
}
#[test]
fn component_state_is_scoped_and_cannot_acquire_actor_effects() {
    let defs = r#"component Counter { prop title:text; state count:number=0; action increment(){set count=count+1;} view{<section><h3>{title}</h3><button on:click={increment()}>Add</button><p>{count}</p></section>} }"#;
    let source = app(
        defs,
        r#"state rows:list<text>=["a","b"];view{{#each rows as row key row}<Counter title={row}></Counter>{/each}}"#,
    );
    let out = compile(&source, &policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(
        ir["actors"][0]["scope_fields"]["1"][0]["field"]["name"],
        "$c1_count"
    );
    assert!(
        compile(
            &source.replace("set count=count+1;", "invoke forbidden(count);"),
            &policy()
        )
        .is_err()
    );
    assert!(
        compile(
            &source.replace("set count=count+1;", "set rows=[];"),
            &policy()
        )
        .is_err()
    );
}
#[test]
fn host_adapters_are_granted_capability_sinks_and_a_gate_controls_what_they_are_given() {
    let source = include_str!("../examples/map.wodget");
    let mut policy: Policy =
        serde_json::from_str(include_str!("../examples/map-policy.json")).unwrap();
    compile(source, &policy).unwrap();
    assert_eq!(
        compile(
            &source.replace("uses select_point, plot;", "uses select_point;"),
            &policy
        )
        .err()
        .unwrap()
        .code,
        "CAP_DENIED"
    );
    // A checkbox decides whether the host view exists, so it decides whether
    // the plot capability is given a scene.
    let gated = source.replace(
        "{#if plot_visible}<host capability=\"plot\"",
        "<input type=\"checkbox\" input=\"shown\" bind:checked={plot_visible}>{#if plot_visible}<host capability=\"plot\"",
    );
    assert_ne!(gated, source);
    compile(&gated, &policy).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("shown", "actor:chart/shown"),
            flow_contract::argument("scene", "plot", json!([])),
        ],
        &[("visibility_does_not_reach_the_plot", "shown", "scene")],
    );
    let report = flow_contract::violated(
        &parser::parse(&gated).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(
        dependency(&report, "visibility_does_not_reach_the_plot"),
        Some(DependencyKind::Control)
    );
    // Counter-case: the checkbox stays named and bound to `plot_visible`, and
    // the host view no longer depends on it.
    let always = gated.replace("{#if plot_visible}<host", "{#if true}<host");
    assert_ne!(always, gated);
    compile(&always, &policy).unwrap();
    flow_contract::passed(
        &parser::parse(&always).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
    policy.providers.get_mut("plot").unwrap().adapter = Some("arbitrary_js".into());
    assert_eq!(
        compile(source, &policy).err().unwrap().code,
        "PROVIDER_BINDING"
    );
}

#[test]
fn component_callbacks_do_not_capture_caller_loop_bindings() {
    let source = app(
        r#"component Pick {prop value:number;prop values:list<number>;event choose:number;view{<button on:click={choose(length(map(values,item=>item+value)))}>Choose</button>}}"#,
        r#"state rows:list<number>=[1,2];state selected:number=0;action select(n:number){set selected=n;}view{{#each rows as item key item}<Pick value={item} values={rows} on:choose={select(event)}></Pick>{/each}}"#,
    );
    compile(&source, &policy()).unwrap();
    for name in ["map", "filter", "any", "all", "find", "match"] {
        assert!(
            compile(
                &app(
                    &format!("fn {name}(n:number)->number=n;"),
                    "view{<p>ok</p>}"
                ),
                &policy()
            )
            .is_err()
        );
    }
}

#[test]
fn deployment_rebinding_does_not_change_checked_semantics() {
    let source = include_str!("../examples/map.wodget");
    let mut p: Policy = serde_json::from_str(include_str!("../examples/map-policy.json")).unwrap();
    let first = compile(source, &p).unwrap();
    let binding = p.providers.remove("plot").unwrap();
    p.providers.insert("approved_canvas".into(), binding);
    p.operations.get_mut("plot").unwrap().binding = "approved_canvas".into();
    let second = compile(source, &p).unwrap();
    assert_eq!(first.files["ir.json"], second.files["ir.json"]);
    assert!(!second.files["app.js"].contains("approved_canvas"));
}

#[test]
fn shared_union_schemas_need_independent_approval() {
    let source = app(
        "union Choice {Empty;Selected(number);} data shared {choice:Choice={tag:\"Empty\",value:null};}",
        "reads shared;view{<p>{match(shared.choice){Empty=>0;Selected(n)=>n;}}</p>}",
    );
    let mut p:Policy=serde_json::from_str(r#"{"schema_version":3,"data":{"shared":{"fields":{"choice":{"record":"Choice"}}}},"unions":{"Choice":{"Empty":null,"Selected":"number"}},"capabilities":{},"actors":{"main":{"reads":["shared"],"uses":[]}}}"#).unwrap();
    compile(&source, &p).unwrap();
    p.unions
        .get_mut("Choice")
        .unwrap()
        .insert("Selected".into(), Some(wodget::ast::Type::Text));
    assert!(compile(&source, &p).is_err());
    p.unions.clear();
    assert!(compile(&source, &p).is_err());
}

#[test]
fn pure_function_inlining_is_bounded_before_copying_expanded_arguments() {
    let definitions = "fn twice(n:number)->number=n+n;";
    let nested = |depth| {
        let mut expression = "1".to_string();
        for _ in 0..depth {
            expression = format!("twice({expression})");
        }
        app(definitions, &format!("view{{<p>{{{expression}}}</p>}}"))
    };
    compile(&nested(8), &policy()).unwrap();
    // Call-by-value Let binding keeps nested multi-use argument chains linear.
    compile(&nested(24), &policy()).unwrap();

    // Functions that stay on the inline specialization path (such as unused-parameter
    // specialization) remain bounded by metadata/origin allowances before copying an
    // unbounded expansion. Exact edges are unit-tested.
    let mut diamond = "fn d0(n:number,ignored:number)->number=n+n;".to_string();
    for i in 1..=24 {
        let prev = i - 1;
        diamond.push_str(&format!(
            "fn d{i}(n:number,ignored:number)->number=d{prev}(n,0)+d{prev}(n,0);"
        ));
    }
    let error = compile(&app(&diamond, "view{<p>{d24(1,0)}</p>}"), &policy())
        .err()
        .unwrap();
    assert!(
        matches!(error.code.as_str(), "IR_SIZE" | "SOURCE_LIMIT"),
        "{error}"
    );
}
