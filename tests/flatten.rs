#[path = "support/flatten.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow_contract;
use wodget::{
    check::Policy, compile, flow_contract::vocabulary::DependencyKind, parser,
    web::profile::Profile,
};

#[test]
fn flatten_requires_nested_lists() {
    let source = fixture::source();
    let p = fixture::policy();
    compile(&source, &p).unwrap();
    for invalid in ["flatten(values)", "flatten(1)", "flatten(rows,rows)"] {
        assert_eq!(
            compile(&source.replace("flatten(rows)", invalid), &p)
                .err()
                .unwrap()
                .code,
            "TYPE"
        );
    }
    // Exactly one level is removed, including for lists deeper than two levels.
    let deeper = source.replace(
        "list<list<number>>=[[],[2,1],[2]]",
        "list<list<list<number>>>=[[[2,1]],[[2]]]",
    );
    assert_ne!(deeper, source);
    assert_eq!(compile(&deeper, &p).err().unwrap().code, "TYPE");
}

/// F1, invoke delivery (the classification half of
/// `flatten_requires_nested_lists_and_preserves_classification`):
/// what is typed stays a value dependency of what `flatten` returns.
#[test]
fn what_is_typed_reaches_the_publish_argument_through_flatten() {
    let policy: Policy = serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"values":{"list":"number"}}}},"capabilities":{"publish":{"store":"out","field":"values"}},"actors":{"main":{"reads":[],"uses":["publish"]}}}"#).unwrap();
    let program = |rows: &str| {
        format!(
            r#"app "Flatten flow" {{layout workspace;data out {{values:list<number>=[];}}capability publish writes out.values;
actor main {{uses publish;state secret:number=1;action send(){{invoke publish(flatten({rows}));}}
view{{<input type="number" input="secret" bind:value={{secret}}><button on:click={{send()}}>Send</button>}}}}}}"#
        )
    };
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("secret", "actor:main/secret"),
            flow_contract::argument("published", "publish", serde_json::json!([])),
        ],
        &[("secret_is_not_published", "secret", "published")],
    );
    let source = program("[[secret],[2]]");
    compile(&source, &policy).unwrap();
    let report = flow_contract::violated(
        &parser::parse(&source).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Value));
    // Counter-case: the same input named and bound, and lists that do not
    // contain it.
    let source = program("[[1],[2]]");
    compile(&source, &policy).unwrap();
    flow_contract::passed(
        &parser::parse(&source).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
}
