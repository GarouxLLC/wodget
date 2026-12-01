#[path = "support/shared_updates.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::{Value, json};
use wodget::{compile, flow_contract::vocabulary::DependencyKind, parser, web::profile::Profile};

#[test]
fn shared_updates_require_both_grants_and_keep_freshness() {
    let out = compile(fixture::SOURCE, &fixture::policy()).unwrap();
    let ir: Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    let action = |name: &str| {
        ir["actors"][0]["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .unwrap()
    };
    assert_eq!(action("append")["dependencies"], json!([]));
    assert_eq!(action("twice")["dependencies"], json!([]));
    assert_eq!(
        action("captured")["dependencies"],
        json!(["data:shared.queue"])
    );
    assert_eq!(action("guarded")["dependencies"], json!(["state:guard"]));
    for (field, code) in [("reads", "READ_DENIED"), ("uses", "CAP_DENIED")] {
        let mut p = fixture::policy();
        let actor = p.actors.get_mut("first").unwrap();
        if field == "reads" {
            actor.reads.clear();
        } else {
            actor.uses.retain(|n| n != "publish");
        }
        assert_eq!(
            compile(fixture::SOURCE, &p).err().unwrap().code,
            code,
            "operator grant {field}"
        );
    }
    let source = fixture::SOURCE.replace("reads shared;uses publish,echo;", "uses publish,echo;");
    assert_eq!(
        compile(&source, &fixture::policy()).err().unwrap().code,
        "READ_DENIED"
    );
    for expression in [
        "current.count+shared.queue.count",
        "shared.queue.count+current.count",
    ] {
        let out = compile(
            &fixture::SOURCE.replace("current.count+1", expression),
            &fixture::policy(),
        )
        .unwrap();
        let ir: Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        assert_eq!(
            ir["actors"][0]["actions"][0]["dependencies"],
            json!(["data:shared.queue"])
        );
    }
}

#[test]
fn shared_updates_reject_bad_results_shadowing_and_component_effects() {
    for (from, to) in [
        ("invoke publish using current", "invoke echo using current"),
        ("invoke publish using current", "invoke publish using guard"),
        (
            "invoke publish using current",
            "invoke publish using shared",
        ),
        ("count:current.count+1", "count:true"),
        (
            "items:append(current.items,result)",
            "items:append(current.items,true)",
        ),
        ("current.count+1", "current.absent+1"),
        ("current.count+1", "echo(current.count)"),
        (
            "action hide(){set visible=false;}",
            "action hide(){set guard=current.count;}",
        ),
    ] {
        assert!(
            compile(&fixture::SOURCE.replace(from, to), &fixture::policy()).is_err(),
            "{to}"
        );
    }
    let source=fixture::SOURCE.replace("actor first", "component Bad {action bad(){invoke publish using current=>current;}view{<p>Bad</p>}} actor first");
    assert_eq!(
        compile(&source, &fixture::policy()).err().unwrap().code,
        "COMPONENT"
    );
}

#[test]
fn a_guard_and_an_operand_of_a_shared_update_reach_the_publish_argument() {
    let policy = fixture::policy();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("guard", "actor:first/guard"),
            flow_contract::argument("published", "publish", json!([])),
        ],
        &[("guard_is_not_published", "guard", "published")],
    );
    // What is typed decides whether the guarded action publishes.
    let source = fixture::SOURCE.replace(
        "view{<button class=\"one\"",
        "view{<input type=\"number\" input=\"guard\" bind:value={guard}><button class=\"one\"",
    );
    assert_ne!(source, fixture::SOURCE);
    compile(&source, &policy).unwrap();
    let report = flow_contract::violated(
        &parser::parse(&source).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Control));
    // Counter-case: the input stays named and bound to `guard`, and nothing
    // is published under it.
    let unguarded = source.replace("if(guard==0)", "if(true)");
    assert_ne!(unguarded, source);
    compile(&unguarded, &policy).unwrap();
    flow_contract::passed(
        &parser::parse(&unguarded).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
    // With no guard, it is an operand of the published update.
    let operand = source.replace("if(guard==0)", "if(true)").replacen(
        "current.count+1",
        "current.count+guard",
        1,
    );
    assert!(operand.contains("if(true)") && operand.contains("current.count+guard"));
    compile(&operand, &policy).unwrap();
    let report = flow_contract::violated(
        &parser::parse(&operand).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Value));
}
