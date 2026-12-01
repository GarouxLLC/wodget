//! Assertions shared by the `uix_` tests converted from label vetoes
//! (LAB-043, IFC-FLOW4). Each converted test names an input site, states the
//! formerly vetoed flow as one forbidden rule `r1`, and asserts what the
//! contract analysis reports for a synthetic program. Test evidence only:
//! `violates` and `passes` say what was reported, not that a program is safe.
#![allow(dead_code)]
#[path = "flow_contract.rs"]
pub mod flow_contract;
use serde_json::json;
use wodget::{
    check::{self, Policy},
    flow_contract::{RuleStatus, vocabulary::DependencyKind},
    parser,
    web::profile::Profile,
};

/// A policy with one write capability, `publish`, of `out.value`, used by
/// the actor `main`.
pub fn publish_policy(value: &str) -> Policy {
    serde_json::from_value(json!({
        "schema_version":3,
        "data":{"out":{"fields":{"value":value}}},
        "capabilities":{"publish":{"store":"out","field":"value"}},
        "actors":{"main":{"reads":[],"uses":["publish"]}}
    }))
    .unwrap()
}

/// One forbidden rule, `r1`: what the input site `site` reports must not
/// reach the argument of `capability`.
pub fn site_to_argument(site: &str, capability: &str) -> String {
    flow_contract::contract(
        vec![
            flow_contract::input("site", site),
            flow_contract::argument("sink", capability, json!([])),
        ],
        &[("r1", "site", "sink")],
    )
}

/// `source` compiles with no contract and fails with
/// `FLOW_CONTRACT_VIOLATION` under `contract`, whose rule `r1` is reported
/// violated by a dependency of `kind`.
pub fn violates(
    source: &str,
    policy: &Policy,
    profile: Profile,
    contract: &str,
    kind: DependencyKind,
) {
    let program = parser::parse(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    check::check_profile(&program, policy, profile)
        .unwrap_or_else(|error| panic!("{source}: {error}"));
    let report = flow_contract::violated(&program, policy, profile, contract);
    assert_eq!(
        flow_contract::status(&report, "r1"),
        RuleStatus::Violated,
        "{source}"
    );
    let rule = report.rules.iter().find(|rule| rule.id == "r1").unwrap();
    assert_eq!(rule.dependency, Some(kind), "{source}");
}

/// `source` compiles under `contract`, whose rule `r1` is reported passed.
pub fn passes(source: &str, policy: &Policy, profile: Profile, contract: &str) {
    let program = parser::parse(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    let report = flow_contract::passed(&program, policy, profile, contract);
    assert_eq!(
        flow_contract::status(&report, "r1"),
        RuleStatus::Passed,
        "{source}"
    );
}
