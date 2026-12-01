#[path = "support/invalidation.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    ast::{Invalidation, OperationKind},
    compile,
    flow_contract::{RuleStatus, analysis::Report, vocabulary::DependencyKind},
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

#[test]
fn approved_invalidation_gives_the_mutation_control_of_the_query_and_is_not_a_read_grant() {
    let policy = fixture::policy();
    compile(fixture::SOURCE, &policy).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::result("changed", "change", json!([])),
            flow_contract::argument("read", "read", json!([])),
            flow_contract::argument("audit", "audit", json!([])),
        ],
        &[
            ("change_does_not_reach_read", "changed", "read"),
            ("change_does_not_reach_audit", "changed", "audit"),
        ],
    );
    // The writer never reads: its mutation's outcome decides when the other
    // actors' `read` queries are sent again, and nothing else.
    let report = flow_contract::violated(
        &parser::parse(fixture::SOURCE).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(
        dependency(&report, "change_does_not_reach_read"),
        Some(DependencyKind::Control)
    );
    assert_eq!(
        flow_contract::status(&report, "change_does_not_reach_audit"),
        RuleStatus::Passed
    );
    // Without the invalidation the same rules pass.
    let mut unapproved = fixture::policy();
    unapproved
        .operations
        .get_mut("change")
        .unwrap()
        .invalidates
        .clear();
    let source = fixture::SOURCE.replace(" invalidates read when Applied", "");
    assert_ne!(source, fixture::SOURCE);
    compile(&source, &unapproved).unwrap();
    flow_contract::passed(
        &parser::parse(&source).unwrap(),
        &unapproved,
        Profile::Legacy,
        &contract,
    );
    let source =
        fixture::SOURCE.replace("let result=await change(1);", "let result=await read(1);");
    assert_eq!(compile(&source, &policy).err().unwrap().code, "CAP_DENIED");
}

#[test]
fn invalidation_requires_independent_approval_and_declared_query_targets() {
    let mut p = fixture::policy();
    p.operations.get_mut("change").unwrap().invalidates.clear();
    assert_eq!(
        compile(fixture::SOURCE, &p).err().unwrap().code,
        "CAP_AUTHORITY"
    );
    for target in ["missing", "change", "read, read"] {
        let mut p = fixture::policy();
        p.operations.get_mut("change").unwrap().invalidates[0].queries =
            target.split(", ").map(str::to_owned).collect();
        let source = fixture::SOURCE.replace(
            "invalidates read when",
            &format!("invalidates {target} when"),
        );
        assert_eq!(compile(&source, &p).err().unwrap().code, "INVALIDATION");
    }
    let mut p = fixture::policy();
    p.operations.get_mut("change").unwrap().invalidates[0].when = Some("Unknown".into());
    assert_eq!(
        compile(&fixture::SOURCE.replace("when Applied", "when Unknown"), &p)
            .err()
            .unwrap()
            .code,
        "INVALIDATION"
    );
    let mut p = fixture::policy();
    p.operations.get_mut("change").unwrap().kind = OperationKind::Query;
    assert_eq!(
        compile(
            &fixture::SOURCE.replace("change mutation", "change query"),
            &p
        )
        .err()
        .unwrap()
        .code,
        "INVALIDATION"
    );
    // Multiple clauses can select distinct outcomes; matching query names are deduplicated at runtime.
    let mut p = fixture::policy();
    p.operations
        .get_mut("change")
        .unwrap()
        .invalidates
        .push(Invalidation {
            queries: vec!["audit".into()],
            when: Some("Denied".into()),
        });
    compile(
        &fixture::SOURCE.replace(
            "invalidates read when Applied;",
            "invalidates read when Applied invalidates audit when Denied;",
        ),
        &p,
    )
    .unwrap();
}
