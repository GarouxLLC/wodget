#[path = "support/updates.rs"]
mod fixture;
use serde_json::{Value, json};
use wodget::{compile, flow_contract::vocabulary::DependencyKind, parser, web::profile::Profile};

#[path = "support/flow_contract.rs"]
mod contracts;
use contracts::{argument, contract, input, passed, violated};

#[test]
fn updates_distinguish_fresh_binding_from_captured_reads() {
    let out = compile(fixture::SOURCE, &fixture::policy()).unwrap();
    let ir: Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    let actor = &ir["actors"][0];
    let action = |name: &str| {
        actor["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .unwrap()
    };
    assert_eq!(action("merge")["dependencies"], json!([]));
    assert_eq!(action("twice")["dependencies"], json!([]));
    assert_eq!(action("captured")["dependencies"], json!(["state:model"]));
    assert_eq!(action("replace")["dependencies"], json!(["state:model"]));
    assert_eq!(action("guarded")["dependencies"], json!(["state:guard"]));
    for expression in [
        "latest+model.count",
        "model.count+latest",
        "if latest>0 then latest else model.count",
    ] {
        let source = fixture::SOURCE.replace("latest+amount", expression);
        let out = compile(&source, &fixture::policy()).unwrap();
        let ir: Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        let merge = ir["actors"][0]["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == "merge")
            .unwrap();
        assert_eq!(
            merge["dependencies"],
            json!(["state:model"]),
            "{expression}"
        );
    }
}

#[test]
fn updates_reject_bad_types_targets_scope_escape_and_implicit_shadowing() {
    // A component's lexical binder must not capture an unrelated actor field.
    compile(
        &fixture::SOURCE.replace(
            "update count using latest=>latest+1;",
            "update count using guard=>guard+1;",
        ),
        &fixture::policy(),
    )
    .unwrap();
    for replacement in [
        "update model.count using latest=>true;",
        "update model.absent using latest=>latest;",
        "update guard.absent using latest=>latest;",
        "update echo using latest=>latest;",
        "update model.count using model=>model+1;",
        "update model.count using delta=>delta+1;",
        "update model.count using latest=>latest+amount;set guard=latest;",
        "update model.count using latest=>echo(latest);",
    ] {
        let source = fixture::SOURCE.replace(
            "update model.count using latest=>latest+amount;",
            replacement,
        );
        assert!(
            compile(&source, &fixture::policy()).is_err(),
            "{replacement}"
        );
    }
    for replacement in [
        "update count using count=>count+1;",
        "update model.count using latest=>latest+1;",
    ] {
        let source = fixture::SOURCE.replace("update count using latest=>latest+1;", replacement);
        assert!(
            compile(&source, &fixture::policy()).is_err(),
            "{replacement}"
        );
    }
}

/// F1 (invoke delivery, control and value through an update): the successor of
/// the label test `updates_preserve_private_data_and_control_flow_rejection`.
/// That test marked `guard` private and expected `FLOW_DENIED` twice. Here the
/// guard is a named input site and the sink is the argument of `echo`, the one
/// capability of the fixture. A state assignment has no endpoint, so the rule
/// cannot name `model.count` itself.
#[test]
fn a_guard_is_a_control_dependency_of_the_capability_called_under_it() {
    let policy = fixture::policy();
    let named = fixture::SOURCE.replace(
        "<p class=\"count\">",
        "<input type=\"number\" input=\"guard\" bind:value={guard}><p class=\"count\">",
    );
    assert_ne!(named, fixture::SOURCE);
    compile(&named, &policy).unwrap();
    let text = contract(
        vec![
            input("guard", "actor:main/guard"),
            argument("echo", "echo", json!([])),
        ],
        &[("rule", "guard", "echo")],
    );
    // `guarded` calls `echo(2)` only when `guard==0`.
    let report = violated(
        &parser::parse(&named).unwrap(),
        &policy,
        Profile::Legacy,
        &text,
    );
    assert_eq!(report.rules[0].id, "rule");
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Control));
    // Counter-case: the same input is present and bound, and no call is made
    // under it.
    let unguarded = named.replace("if(guard==0)", "if(true)");
    assert_ne!(unguarded, named);
    compile(&unguarded, &policy).unwrap();
    passed(
        &parser::parse(&unguarded).unwrap(),
        &policy,
        Profile::Legacy,
        &text,
    );
    // The second half of the label test: the guard is an operand of the
    // update. What is typed is merged into `model.count`, which `captured`
    // passes to `echo`.
    let operand = unguarded.replace("latest+amount", "latest+amount+guard");
    assert_ne!(operand, unguarded);
    compile(&operand, &policy).unwrap();
    let report = violated(
        &parser::parse(&operand).unwrap(),
        &policy,
        Profile::Legacy,
        &text,
    );
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Value));
}
