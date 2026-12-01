#[path = "support/flow_contract.rs"]
mod flow_contract;
#[path = "support/optional_types.rs"]
mod optional_types;
use wodget::{
    check::Policy, compile, flow_contract::vocabulary::DependencyKind, parser,
    web::profile::Profile,
};

#[test]
fn declared_optional_types_survive_derived_function_and_component_substitution() {
    let out = compile(optional_types::SOURCE, &optional_types::policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert!(ir.to_string().contains("option"));
    // Invalid narrowing must not become an unchecked cast.
    for (from, to) in [
        ("unwrap(1)", "unwrap(true)"),
        ("value={1}", "value={true}"),
        ("option<number>=1", "option<number>=true"),
    ] {
        assert!(
            compile(
                &optional_types::SOURCE.replace(from, to),
                &optional_types::policy()
            )
            .is_err(),
            "{from}"
        );
    }
}

#[test]
fn widening_declared_types_does_not_remove_the_dependency_on_what_is_typed() {
    let policy: Policy=serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"value":"number"}}},"capabilities":{"publish":{"store":"out","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]}}}"#).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("secret", "actor:main/secret"),
            flow_contract::argument("published", "publish", serde_json::json!([])),
        ],
        &[("secret_is_not_published", "secret", "published")],
    );
    let site = r#"<input type="number" input="secret" bind:value={secret}>"#;
    let action = |expr: &str| {
        format!(
            r#"app "Flow" {{layout workspace;data out{{value:number=0;}} capability publish writes out.value;
fn unwrap(v:option<number>)->number=value_or(v,0);
actor main{{uses publish;state secret:number=1;derive derived:option<number>=secret;
action send(){{invoke publish({expr});}} view{{{site}<button on:click={{send()}}>Send</button>}} }} }}"#
        )
    };
    let component = |value: &str| {
        format!(
            r#"app "Flow" {{layout workspace;data out{{value:number=0;}} capability publish writes out.value;
component Value {{prop value:option<number>;event choose:number;view{{<button on:click={{choose(value_or(value,0))}}>Send</button>}}}}
actor main{{uses publish;state secret:number=1;action send(v:number){{invoke publish(v);}}
view{{{site}<Value value={{{value}}} on:choose={{send(event)}}></Value>}}}}}}"#
        )
    };
    // Counter-cases: the same widening function and the same widening prop,
    // the input still named and bound, and a literal in place of what is typed.
    for source in [action("unwrap(2)"), component("2")] {
        compile(&source, &policy).unwrap();
        flow_contract::passed(
            &parser::parse(&source).unwrap(),
            &policy,
            Profile::Legacy,
            &contract,
        );
    }
    for source in [
        action("value_or(derived,0)"),
        action("unwrap(secret)"),
        component("secret"),
    ] {
        compile(&source, &policy).unwrap();
        let report = flow_contract::violated(
            &parser::parse(&source).unwrap(),
            &policy,
            Profile::Legacy,
            &contract,
        );
        assert_eq!(
            report.rules[0].dependency,
            Some(DependencyKind::Value),
            "{source}"
        );
    }
}

#[test]
fn shared_schema_authority_checks_reuse_graph_nodes_but_reject_mismatches() {
    let mut source = String::from("app \"Schema\" {layout workspace;record R0{value:text;}");
    let mut policy = optional_types::policy();
    policy.records.insert(
        "R0".into(),
        std::collections::BTreeMap::from([("value".into(), wodget::ast::Type::Text)]),
    );
    for level in 1..=15 {
        source.push_str(&format!("record R{level}{{"));
        let mut fields = std::collections::BTreeMap::new();
        for field in 0..5 {
            source.push_str(&format!("f{field}:R{};", level - 1));
            fields.insert(
                format!("f{field}"),
                wodget::ast::Type::Record(format!("R{}", level - 1)),
            );
        }
        source.push('}');
        policy.records.insert(format!("R{level}"), fields);
    }
    source.push_str("data store{value:option<R15>=null;}actor main{view{<p>OK</p>}}}");
    policy.data.insert(
        "store".into(),
        wodget::check::DataPolicy {
            fields: std::collections::BTreeMap::from([(
                "value".into(),
                wodget::ast::Type::Option(Box::new(wodget::ast::Type::Record("R15".into()))),
            )]),
        },
    );
    compile(&source, &policy).unwrap();
    policy
        .records
        .get_mut("R0")
        .unwrap()
        .insert("value".into(), wodget::ast::Type::Number);
    assert_eq!(
        compile(&source, &policy).err().unwrap().code,
        "SCHEMA_AUTHORITY"
    );
}
