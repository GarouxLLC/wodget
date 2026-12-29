//! Flow-contract helpers for tests converted from label vetoes (LAB-043,
//! IFC-FLOW4). A converted test states, as a contract rule, the flow a label
//! used to veto. Test evidence only: `Violated` and `Passed` say what the
//! analysis reported for one synthetic program, not that a program is safe.
#![allow(dead_code)]
use serde_json::{Value, json};
use wodget::{
    ast::Program,
    check::{self, ContractFailure, ContractOptions, Policy},
    flow_contract::{Contract, ContractStatus, RuleStatus, analysis::Report},
    web::profile::Profile,
};

/// A source: the named input site `actor:<Actor>/<site>` or
/// `component:<Component>/<site>`, written `input="<site>"` on a bound native
/// control or a host view.
pub fn input(id: &str, site: &str) -> Value {
    json!({"id":id,"kind":"source","endpoint":{"kind":"user_input","input":site,"field_path":[]}})
}

/// A source: the result of a capability, whole (`[]`) or at a field path.
pub fn result(id: &str, capability: &str, path: Value) -> Value {
    json!({"id":id,"kind":"source","endpoint":{"kind":"capability_result","capability":capability,"field_path":path}})
}

/// A sink: the argument of a capability, whole (`[]`) or at a field path.
pub fn argument(id: &str, capability: &str, path: Value) -> Value {
    json!({"id":id,"kind":"sink","endpoint":{"kind":"capability_argument","capability":capability,"field_path":path}})
}

/// A sink: one selectable host effect (`external_open`, `route_publish`,
/// `clipboard_write`, `preference_store`, `asset_request`).
pub fn effect(id: &str, effect: &str) -> Value {
    json!({"id":id,"kind":"sink","endpoint":{"kind":"host_effect","effect":effect,"field_path":[]}})
}

/// A contract of `nodes` and `(rule id, source id, sink id)` forbidden edges.
pub fn contract(nodes: Vec<Value>, edges: &[(&str, &str, &str)]) -> String {
    json!({
        "schema_version":1,
        "nodes":nodes,
        "edges":edges.iter().map(|(id,from,to)| json!({"id":id,"from":from,"to":to,"label":"forbid"})).collect::<Vec<_>>()
    })
    .to_string()
}

/// Check `program` against the contract text.
pub fn run(
    program: &Program,
    policy: &Policy,
    profile: Profile,
    contract: &str,
) -> Result<Report, ContractFailure> {
    let contract =
        Contract::from_boundary(Some(contract)).unwrap_or_else(|error| panic!("{error:?}"));
    check::check_profile_with_contract(program, policy, profile, ContractOptions::new(&contract))
        .map(|checked| checked.flow_contract().clone())
}

/// Check `program` against `contract` using provider-neutral admission inputs
/// and operator approval.
pub fn run_neutral(
    program: &Program,
    policy: &Policy,
    profile: Profile,
    inputs: &wodget::providers::neutral::admission::Inputs,
    approval: &wodget::boundary::admission::Policy,
    contract: &str,
) -> Result<Report, ContractFailure> {
    let contract =
        Contract::from_boundary(Some(contract)).unwrap_or_else(|error| panic!("{error:?}"));
    wodget::providers::neutral::admission::check_with_contract(
        program,
        policy,
        profile,
        inputs,
        approval,
        ContractOptions::new(&contract),
    )
    .map(|checked| checked.checked().flow_contract().clone())
}

/// The report of a compilation that failed with `FLOW_CONTRACT_VIOLATION` under
/// provider-neutral admission.
pub fn violated_neutral(
    program: &Program,
    policy: &Policy,
    profile: Profile,
    inputs: &wodget::providers::neutral::admission::Inputs,
    approval: &wodget::boundary::admission::Policy,
    contract: &str,
) -> Report {
    let failure = match run_neutral(program, policy, profile, inputs, approval, contract) {
        Err(failure) => failure,
        Ok(report) => panic!("the contract passed: {:?}", report.rules),
    };
    assert_eq!(
        failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION",
        "{}",
        failure.diagnostic
    );
    *failure.report.expect("a violation carries the report")
}

/// The report of a compilation whose contract passed under provider-neutral admission.
pub fn passed_neutral(
    program: &Program,
    policy: &Policy,
    profile: Profile,
    inputs: &wodget::providers::neutral::admission::Inputs,
    approval: &wodget::boundary::admission::Policy,
    contract: &str,
) -> Report {
    let report = run_neutral(program, policy, profile, inputs, approval, contract)
        .unwrap_or_else(|f| panic!("{}", f.diagnostic));
    assert_eq!(report.status, Some(ContractStatus::Checked));
    report
}

/// The report of a compilation that failed with `FLOW_CONTRACT_VIOLATION`.
/// Panics when the program fails for another reason or compiles.
pub fn violated(program: &Program, policy: &Policy, profile: Profile, contract: &str) -> Report {
    let failure = match run(program, policy, profile, contract) {
        Err(failure) => failure,
        Ok(report) => panic!("the contract passed: {:?}", report.rules),
    };
    assert_eq!(
        failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION",
        "{}",
        failure.diagnostic
    );
    *failure.report.expect("a violation carries the report")
}

/// The report of a compilation whose contract was checked and passed.
pub fn passed(program: &Program, policy: &Policy, profile: Profile, contract: &str) -> Report {
    let report =
        run(program, policy, profile, contract).unwrap_or_else(|f| panic!("{}", f.diagnostic));
    assert_eq!(report.status, Some(ContractStatus::Checked));
    report
}

/// The status of one rule of a report.
pub fn status(report: &Report, rule: &str) -> RuleStatus {
    report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"))
        .status
}
