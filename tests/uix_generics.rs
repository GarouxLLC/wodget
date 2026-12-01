#[path = "support/flow_contract.rs"]
mod flow_contract;
use wodget::{
    check,
    flow_contract::RuleStatus,
    parser,
    web::{self, profile::Profile},
};

fn compile(source: &str) -> Result<wodget::artifacts::Artifacts, wodget::Diagnostic> {
    let policy: check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let p = parser::parse(source)?;
    Ok(web::emit(&check::check_profile(
        &p,
        &policy,
        Profile::Uix1,
    )?))
}
fn app(definitions: &str, body: &str) -> String {
    format!("app \"Generics\" {{ layout workspace; {definitions} actor main {{ {body} }} }}")
}

#[test]
fn behavior_specialization_budget_points_to_the_triggering_use() {
    let mut definitions = String::from("behavior Keep<T:Value>(){output value:number=0;}\n");
    let mut body = String::new();
    for index in 0..257 {
        definitions.push_str(&format!("record Row{index}{{}}\n"));
        body.push_str(&format!(
            "use keep{index}=Keep<Row{index}>() lifetime actor{{output value=value{index};}}\n"
        ));
    }
    body.push_str("view{<p>Budget</p>}");
    let source = app(&definitions, &body);
    let parsed = parser::parse(&source).unwrap();
    let expected = parsed.actors[0].behavior_uses.last().unwrap().span;
    let declaration = parsed.behaviors[0].span;
    let error = compile(&source).err().unwrap();
    assert_eq!(error.code, "GENERIC");
    assert!(error.message.contains("concrete specialization"));
    assert!(error.message.contains("256 instances"));
    assert_eq!(error.range, expected.range);
    assert_eq!(error.file, expected.file);
    assert_eq!((error.line, error.column), (expected.line, expected.column));
    assert!(
        error
            .related
            .iter()
            .any(|related| related.message == "generic declared here"
                && related.range == declaration.range)
    );
}

#[test]
fn canonical_abstract_binders_keep_parameters_constraints_and_wrappers_distinct() {
    for definition in [
        "fn wrong<A:Value,B:Value>(a:A,b:B)->B=a;",
        "fn wrong<A:Key,B:Ordered>(a:A,b:B)->B=a;",
        "fn wrong<A:Value,B:Value>(a:list<A>,b:list<B>)->list<B>=a;",
        "fn first<A:Value,B:Value>(a:A,b:B)->A=a;fn wrong<A:Value,B:Value>(a:A,b:B)->A=first::<B,A>(b,a);",
    ] {
        assert!(
            compile(&app(definition, "view{<p>unused</p>}")).is_err(),
            "{definition}"
        );
    }
    compile(&app("fn first<A:Value,B:Value>(a:A,b:B)->A=a;fn swap<A:Value,B:Value>(a:A,b:B)->B=first::<B,A>(b,a);", "view{<p>unused</p>}")).unwrap();
}

#[test]
fn abstract_helpers_deduplicate_and_unused_bodies_still_check() {
    let mut definitions = String::from("fn identity<T:Value>(value:T)->T=value;");
    for index in 0..50 {
        definitions.push_str(&format!(
            "fn helper{index}<T:Value>(value:T)->T=identity::<T>(value);"
        ));
    }
    let source = app(&definitions, "view{<p>unused</p>}");
    let parsed = parser::parse(&source).unwrap();
    let report = wodget::language::schema_policy::inspect(&parsed).unwrap();
    assert_eq!(report.specialization[0].instances, 0);
    assert_eq!(report.specialization[1].instances, 51);
    assert!(report.specialization[1].cache_hits >= 50);
    compile(&source).unwrap();
    definitions.push_str("fn bad<A:Value,B:Value>(a:A,b:B)->B=a;");
    assert!(compile(&app(&definitions, "view{<p>unused</p>}")).is_err());
}

#[test]
fn explicit_types_functions_and_components_specialize() {
    let source = app(
        r#"
        record Boxed<T:Value> { value:T; }
        union Choice<T:Value> { Some(T); Empty; }
        fn identity<T:Value>(value:T)->T=value;
        component Show<T:Value> { prop value:T; slot item(value:T) required; view { <slot name="item" value={value}></slot> } }
    "#,
        r#"
        derive boxed:Boxed<number>=Boxed<number>{value:identity::<number>(7)};
        derive choice:Choice<number>=Choice<number>::Some(boxed.value);
        view { <Show types={number} value={boxed.value}><fill name="item" let:value="v"><p>{text(v)}</p></fill></Show> }
    "#,
    );
    let out = compile(&source).unwrap();
    assert!(!out.files["ir.json"].contains("Abstract"));
    assert!(out.files["features.json"].contains("UIX-05.generics"));
    let formatted = wodget::language::formatter::format(&source).unwrap();
    compile(&formatted).unwrap();
}

#[test]
fn generic_behavior_and_ordered_function_check_abstractly() {
    compile(&app(
        r#"
      fn sorted<T:Ordered>(values:list<T>)->list<T>=sort_by(values,v=>v);
      behavior Choice<T:Value>(initial:T) { output value:T=initial; }
    "#,
        r#"
      use selected=Choice<number>(5) lifetime actor {output value=selected_value;}
      derive values:list<number>=sorted::<number>([3,1,2]);
      view {<p>{text(selected_value)}</p>}
    "#,
    ))
    .unwrap();
    assert!(
        compile(&app(
            "behavior Bad<T:Value>(initial:T){output value:number=initial+1;}",
            "view{<p>unused</p>}"
        ))
        .is_err()
    );
}

#[test]
fn unused_bodies_are_checked_against_constraints() {
    for bad in [
        "fn bad<T:Value>(v:T)->number=v.id;",
        "fn bad<T:Ordered>(v:T)->number=v+1;",
        "fn bad<T:Key>(v:T)->text=lower_ascii(v);",
        "component Bad<T:Value> { prop value:T; view { <p>{value.id}</p> } }",
        "record Loop<T:Value> { value:Loop<T>; }",
        "fn again<T:Value>(v:T)->T=again::<T>(v);",
        "record Boxed<T:Value>{value:T;} record Row{value:Boxed<Row>;}",
        "behavior Bad<T:Value>(x:Missing){output value:number=0;}",
        "behavior Bad<T:Value>(){action bad(x:Missing){}}",
        "behavior Bad<T:Value>(){expose missing;}",
        "behavior Bad<T:Value>(x:T){state x:number=0;}",
        "component Bad<T:Value>{export ref missing;view{<p>x</p>}}",
        "component Bad<T:Value>{refs rows:element_ref<focusable> keyed bool;view{<p>x</p>}}",
    ] {
        assert!(
            compile(&app(bad, "view { <p>unused</p> }")).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn arguments_are_explicit_and_constraints_are_closed() {
    let defs = "fn same<T:Value>(v:T)->T=v; record Keyed<K:Key>{key:K;}";
    for body in [
        "derive x:list<number>=map::<Missing>([1],v=>v); view{<p>x</p>}",
        "derive x:number=same(1); view {<p>x</p>}",
        "derive x:number=same::<bool>(1); view {<p>x</p>}",
        "derive x:Keyed<bool>=Keyed<bool>{key:true}; view {<p>x</p>}",
        "view {<div types={number}></div>}",
    ] {
        assert!(compile(&app(defs, body)).is_err(), "{body}");
    }
}

#[test]
fn imported_aliases_share_a_canonical_component_specialization() {
    use std::collections::BTreeMap;
    let sources = BTreeMap::from([
        (
            "app.ifc".into(),
            app(
                r#"import {Cell as First, Cell as Second} from "./cells.ifc";"#,
                r#"view {<First types={number} value={1}></First><Second types={number} value={2}></Second>}"#,
            ),
        ),
        (
            "cells.ifc".into(),
            r#"module { export component Cell<T:Value>{prop value:T;view{<p>cell</p>}} }"#.into(),
        ),
    ]);
    let linked = wodget::modules::link("app.ifc", &sources).unwrap();
    let policy: check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let out = linked
        .compile_profile(&policy, false, Profile::Uix1)
        .unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["components"].as_array().unwrap().len(), 1);
    assert_eq!(
        out.files,
        linked
            .compile_profile(&policy, false, Profile::Uix1)
            .unwrap()
            .files
    );
}

#[test]
fn wire_constraints_reject_local_references_and_budget_precedes_expansion() {
    let defs = "record Boxed<T:Wire>{value:T;}";
    assert!(
        compile(&app(
            defs,
            "derive x:option<Boxed<element_ref<focusable>>>=null;view{<p>x</p>}"
        ))
        .is_err()
    );
    assert!(
        compile(&app(
            "fn bad<T:Value>(v:T)->Boxed<T>=Boxed<T>{value:v};record Boxed<T:Wire>{value:T;}",
            "view{<p>x</p>}"
        ))
        .is_err()
    );
    let mut definitions = String::from("record Boxed<T:Value>{value:T;}");
    for i in 0..257 {
        definitions.push_str(&format!("record Row{i}{{value:number;}}"));
    }
    definitions.push_str("record All{");
    for i in 0..257 {
        definitions.push_str(&format!("f{i}:Boxed<Row{i}>;"));
    }
    definitions.push('}');
    let error = compile(&app(&definitions, "view{<p>x</p>}")).err().unwrap();
    assert_eq!(error.code, "GENERIC");
    assert!(error.message.contains("256"));
}

#[test]
fn finite_reused_constructors_and_immutable_patch_values_remain_admitted() {
    compile(&app("record Boxed<T:Value>{value:T;} record Outer{value:Boxed<Row>;} record Row{value:Boxed<number>;}", "view{<p>x</p>}")).unwrap();
    for constraint in ["Value", "Wire"] {
        compile(&app(
            &format!("record Row{{value:number;}} fn same<T:{constraint}>(v:T)->T=v;"),
            "derive x:patch<Row>=same::<patch<Row>>(patch Row{}); view{<p>x</p>}",
        ))
        .unwrap();
    }
    compile(&app("record Row{value:number;} fn same<T:Value>(v:T)->T=v;", "derive x:issue<Row>=same::<issue<Row>>(field_issue(Row{value:1},\"value\",\"invalid\",\"Invalid\"));view{<p>x</p>}")).unwrap();
    assert!(compile(&app("record Row{value:number;} fn same<T:Wire>(v:T)->T=v;", "derive x:issue<Row>=same::<issue<Row>>(field_issue(Row{value:1},\"value\",\"invalid\",\"Invalid\"));view{<p>x</p>}")).is_err());
}

#[test]
fn constraint_graphs_are_cached_and_aggregate_bytes_are_bounded() {
    let mut defs = String::from("record R0{value:number;} fn same<T:Wire>(v:T)->T=v;");
    for i in 1..9 {
        defs.push_str(&format!("record R{i}{{"));
        for f in 0..5 {
            defs.push_str(&format!("f{f}:R{};", i - 1));
        }
        defs.push('}');
    }
    defs.push_str("fn keep(v:R8)->R8=same::<R8>(v);");
    compile(&app(&defs, "view{<p>x</p>}")).unwrap();
    let mut wide = String::from("record Wide<T:Value>{");
    for i in 0..1500 {
        wide.push_str(&format!("f{i}:T;"));
    }
    wide.push('}');
    for i in 0..40 {
        wide.push_str(&format!("record R{i}{{}}"));
    }
    wide.push_str("record All{");
    for i in 0..40 {
        wide.push_str(&format!("f{i}:Wide<R{i}>;"));
    }
    wide.push('}');
    let error = compile(&app(&wide, "view{<p>x</p>}")).err().unwrap();
    assert_eq!(error.code, "GENERIC");
    assert!(error.message.contains("8 MiB"), "{}", error.message);
}

/// F1 invoke into an operation, converted: a typed value passed as a generic
/// slot argument is followed into a fill that shows its control only for some
/// of that argument's values. A fill that does not bind the argument, the
/// shape the label rule rejected, is reported as not depending on it.
#[test]
fn generic_slot_argument_contract_follows_the_argument_a_fill_binds() {
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"value":"number"}}},"capabilities":{"publish":{"store":"out","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]}}}"#).unwrap();
    let source = |fill: &str| {
        format!(
            r#"app "Flow"{{layout workspace;data out{{value:number=0;}}capability publish writes out.value;
      component Card<T:Value>{{prop value:T;slot item(chosen:T);view{{<slot name="item" chosen={{value}}></slot>}}}}
      actor main{{uses publish;state hidden:bool=true;action send(){{invoke publish(1);}}view{{<input type="checkbox" input="hidden_box" bind:checked={{hidden}}><Card types={{bool}} value={{hidden}}>{fill}</Card>}}}}}}"#
        )
    };
    let text = flow_contract::contract(
        vec![
            flow_contract::input("hidden", "actor:main/hidden_box"),
            flow_contract::argument("publish", "publish", serde_json::json!([])),
        ],
        &[("r1", "hidden", "publish")],
    );
    let gated = parser::parse(&source(
        r#"<fill name="item" let:chosen="c">{#if c}<button on:click={send()}>Send</button>{/if}</fill>"#,
    ))
    .unwrap();
    check::check_profile(&gated, &policy, Profile::Uix1).unwrap();
    let report = flow_contract::violated(&gated, &policy, Profile::Uix1, &text);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(
        report.rules[0].dependency,
        Some(wodget::flow_contract::vocabulary::DependencyKind::Control)
    );
    let unused = parser::parse(&source(
        r#"<fill name="item"><button on:click={send()}>Send</button></fill>"#,
    ))
    .unwrap();
    check::check_profile(&unused, &policy, Profile::Uix1).unwrap();
    let report = flow_contract::passed(&unused, &policy, Profile::Uix1, &text);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
}

#[test]
fn parameter_depth_and_abstract_boundary_limits_are_explicit() {
    let parameters = (0..8)
        .map(|i| format!("T{i}:Value"))
        .collect::<Vec<_>>()
        .join(",");
    compile(&app(
        &format!("fn unused<{parameters}>()->number=1;"),
        "view{<p>x</p>}",
    ))
    .unwrap();
    assert!(
        compile(&app(
            &format!("fn unused<{parameters},T8:Value>()->number=1;"),
            "view{<p>x</p>}"
        ))
        .is_err()
    );
    let nested = format!("{}number{}", "option<".repeat(17), ">".repeat(17));
    assert!(
        compile(&app(
            &format!("record Boxed<T:Value>{{value:T;}}record Holder{{value:Boxed<{nested}>;}}"),
            "view{<p>x</p>}"
        ))
        .is_err()
    );
    let mut p = parser::parse(&app(
        "fn identity(value:number)->number=value;",
        "view{<p>x</p>}",
    ))
    .unwrap();
    p.functions[0].parameters[0].ty =
        wodget::ast::Type::Abstract("opaque".into(), wodget::ast::Constraint::Wire);
    let policy: check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "GENERIC"
    );
}

#[test]
fn behavior_shadowing_and_generic_reference_keys_use_ordinary_rules() {
    compile(&app(
        "behavior B<T:Value>(x:T){action a(x:number){} expose a;}",
        "view{<p>x</p>}",
    ))
    .unwrap();
    compile(&app(
        "behavior B<T:Value>(value:T){state x:number=0;action a(x:number){set x=x;} expose a;}",
        "view{<p>x</p>}",
    ))
    .unwrap();
    compile(&app(
        "component Registry<K:Key>{refs rows:element_ref<focusable> keyed K;view{<p>x</p>}}",
        "view{<p>x</p>}",
    ))
    .unwrap();
}

#[test]
fn constructor_lookahead_preserves_comparisons_without_copying_the_token_stream() {
    let mut defs = String::new();
    for i in 0..3000 {
        defs.push_str(&format!("fn f{i}(v:number)->bool=v<1;"));
    }
    let p = parser::parse(&app(&defs, "view{<p>x</p>}")).unwrap();
    assert_eq!(p.functions.len(), 3000);
    compile(&app(
        "fn ordered(a:number,b:number,c:number)->bool=a<b>=c;",
        "view{<p>x</p>}",
    ))
    .err()
    .unwrap();
    let p = parser::parse(&app(
        "fn less(a:number,b:number)->bool=a<b;fn greater(a:number,b:number)->bool=a>=b;",
        "view{<p>x</p>}",
    ))
    .unwrap();
    assert_eq!(p.functions.len(), 2);
}

#[test]
fn comma_separated_comparisons_remain_two_arguments_in_both_profiles() {
    use wodget::{
        ast::{BinaryOp, ExprKind},
        language::formatter::format,
    };
    let policy: check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    for expression in [
        "both(a < b, c > (d))",
        "both(a<b,c>(d))",
        "both(a < b,c > ((d)))",
        "both(a\n<\nb, c\n>\n(d))",
    ] {
        let source = app(
            "fn both(left:bool,right:bool)->bool=left&&right;",
            &format!(
                "state a:number=1;state b:number=2;state c:number=3;state d:number=2;derive result:bool={expression};view{{<p>{{{expression}}}</p>}}"
            ),
        );
        let formatted = format(&source).unwrap();
        assert_eq!(format(&formatted).unwrap(), formatted);
        for source in [&source, &formatted] {
            let parsed = parser::parse(source).unwrap();
            let ExprKind::Call(name, arguments) = &parsed.actors[0].derived[0].value.kind else {
                panic!("expected a call with comparison arguments");
            };
            assert_eq!(name, "both");
            assert_eq!(arguments.len(), 2);
            assert!(matches!(
                arguments[0].kind,
                ExprKind::Binary(BinaryOp::Less, _, _)
            ));
            assert!(matches!(
                arguments[1].kind,
                ExprKind::Binary(BinaryOp::Greater, _, _)
            ));
            assert!(
                arguments
                    .iter()
                    .all(|argument| argument.type_arguments.is_empty())
            );
            for profile in [Profile::Legacy, Profile::Uix1] {
                check::check_profile(&parsed, &policy, profile).unwrap();
            }
        }
    }
}

#[test]
fn explicit_calls_preserve_imported_aliases_and_lowercase_nominal_types() {
    use std::collections::BTreeMap;
    let sources = BTreeMap::from([
        (
            "app.ifc".into(),
            app(
                r#"import {keep as apply, row as item} from "./values.ifc";"#,
                "derive value:item=apply::<item>(item{value:1});view{<p>{apply::<item>(value).value}</p>}",
            ),
        ),
        (
            "values.ifc".into(),
            "module{export record row{value:number;}export fn keep<T:Value>(value:T)->T=value;}"
                .into(),
        ),
    ]);
    let policy: check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    for sources in [
        sources.clone(),
        sources
            .into_iter()
            .map(|(name, source)| (name, wodget::language::formatter::format(&source).unwrap()))
            .collect(),
    ] {
        wodget::modules::link("app.ifc", &sources)
            .unwrap()
            .compile_profile(&policy, false, Profile::Uix1)
            .unwrap();
    }
}

#[test]
fn explicit_call_arguments_are_required_and_malformed_lists_are_rejected() {
    let definitions = "fn keep<T:Value>(value:T)->T=value;";
    compile(&app(definitions, "derive value:list<list<number>>=keep::<list<list<number>>>([[1]]);view{<p>{length(keep::<list<list<number>>>(value))}</p>}")).unwrap();
    for expression in [
        "keep::<>(1)",
        "keep::<number,>(1)",
        "keep::<number>",
        "keep::<number>{value:1}",
    ] {
        let error = parser::parse(&app(
            definitions,
            &format!("derive value:number={expression};view{{<p>x</p>}}"),
        ))
        .unwrap_err();
        assert_eq!(error.code, "PARSE", "{expression}: {error}");
    }
    // Bare angle syntax has comparison meaning, never an implicit type call.
    assert!(
        compile(&app(
            definitions,
            "derive value:number=keep<number>(1);view{<p>x</p>}"
        ))
        .is_err()
    );
}

#[test]
fn generic_operation_holes_preserve_exact_types_and_actor_grants() {
    use std::collections::BTreeMap;
    let sources=BTreeMap::from([
      ("app.ifc".into(),r#"app "Two actors"{import {Fetch,Empty} from "./fetch.ifc";layout workspace;capability read_a query(Empty)->text;capability read_b query(Empty)->text;
       actor a{uses read_a;use fetch=Fetch<text>() lifetime actor{bind read=read_a;output value=value;}view{<p>{value_or(value,"pending")}</p>}}
       actor b{uses read_b;use fetch=Fetch<text>() lifetime actor{bind read=read_b;output value=value;}view{<p>{value_or(value,"pending")}</p>}}}"#.into()),
      ("fetch.ifc".into(),r#"module{export record Empty{} export behavior Fetch<T:Wire>(){requires read:query(Empty)->T;resource result:T=read(Empty{});output value:option<T>=result.data;}}"#.into()),
    ]);
    let mut policy:check::Policy=serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"records":{"M$fetch.ifc::Empty":{}},"actors":{"a":{"reads":[],"uses":["read_a"]},"b":{"reads":[],"uses":["read_b"]}},"operations":{"read_a":{"kind":"query","input":{"record":"M$fetch.ifc::Empty"},"output":"text","binding":"a"},"read_b":{"kind":"query","input":{"record":"M$fetch.ifc::Empty"},"output":"text","binding":"b"}},"providers":{"a":{"transport":"json","path":"/demo-api/a"},"b":{"transport":"json","path":"/demo-api/b"}}})).unwrap();
    let linked = wodget::modules::link("app.ifc", &sources).unwrap();
    linked
        .compile_profile(&policy, false, Profile::Uix1)
        .unwrap();
    for replacement in ["bind read=read_b", "bind read=read_a"] {
        let mut bad = sources.clone();
        let source = if replacement.ends_with("read_b") {
            sources["app.ifc"].replace("bind read=read_a", replacement)
        } else {
            sources["app.ifc"].replace("Fetch<text>", "Fetch<number>")
        };
        bad.insert("app.ifc".into(), source);
        let linked = wodget::modules::link("app.ifc", &bad).unwrap();
        assert!(linked.check_profile(&policy, Profile::Uix1).is_err());
    }
    policy.actors.get_mut("a").unwrap().uses.clear();
    assert!(linked.check_profile(&policy, Profile::Uix1).is_err());
}
