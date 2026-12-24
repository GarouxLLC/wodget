use super::*;
use crate::flow_contract::{Contract, kernel, verified_bridge};

fn inputs() -> (ast::Program, check::Policy, Contract) {
    let program = crate::parser::parse(
        r#"app "Bounded capture" {layout workspace;
data out{value:text="";} capability send writes out.value;
actor A{uses send;state x:text="";action post(){invoke send("fixed");}
view{<input type="text" input="source" bind:value={x}><button on:click={post()}>Send</button>}}}"#,
    )
    .unwrap();
    let policy=serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"value":"text"}}},"capabilities":{"send":{"store":"out","field":"value"}},"actors":{"A":{"reads":[],"uses":["send"]}}}"#).unwrap();
    let contract=Contract::from_boundary(Some(r#"{"schema_version":1,"nodes":[{"id":"a","kind":"source","endpoint":{"kind":"user_input","input":"actor:A/source","field_path":[]}},{"id":"b","kind":"sink","endpoint":{"kind":"capability_argument","capability":"send","field_path":[]}}],"edges":[{"id":"forbid","from":"a","to":"b","label":"forbid"}]}"#)).unwrap();
    (program, policy, contract)
}

#[test]
fn parallel_edge_lookup_tables_exhaust_capture_before_any_run_is_retained() {
    let (program, policy, contract) = inputs();
    let capture = Capture::new("a".repeat(64));
    let _observation = capture.begin(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
    );
    let before = capture.retained.get();
    capture.limit.set(before + 4096);
    let graph = kernel::Graph {
        nodes: 2,
        edges: (0..2048)
            .map(|_| kernel::Edge {
                from: 0,
                to: 1,
                steps: vec![],
                site: 0,
            })
            .collect(),
    };
    let seeds = vec![kernel::Seed {
        node: 0,
        path: vec![],
    }];
    let (solution, _) = kernel::solve_within(
        &graph,
        &kernel::Index::new(&graph).unwrap(),
        &seeds,
        &[true, true],
        10_000,
    )
    .unwrap();
    assert_eq!(solution.facts.iter().map(|row| row.len()).sum::<usize>(), 2);
    let verified =
        verified_bridge::certify(&graph, &[1], &seeds, &[true, true], &solution).unwrap();
    assert!(
        verified
            .capture(&capture, &[1], &seeds, &solution)
            .is_none()
    );
    assert!(capture.failed.get());
    assert_eq!(
        capture.retained.get(),
        before,
        "failed reservation is atomic"
    );
    let data = capture.data.borrow();
    assert!(data.as_ref().unwrap().runs.is_empty());
    assert!(data.as_ref().unwrap().numeric_graph.is_none());
}

#[test]
fn capture_budget_exhaustion_does_not_change_compiler_admission() {
    let (program, policy, contract) = inputs();
    let normal = check::check_profile_with_contract(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
    )
    .unwrap();
    let capture = Capture::new("a".repeat(64));
    capture.limit.set(4096);
    let observed = check::check_profile_with_evidence(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
        &capture,
    )
    .unwrap();
    assert_eq!(observed.flow_contract(), normal.flow_contract());
    assert_eq!(
        crate::web::emit(&observed).files,
        crate::web::emit(&normal).files
    );
    assert!(capture.failed.get());
    assert!(capture.snapshot().is_err());
}

#[test]
fn reentrant_and_abandoned_recorders_cannot_export_an_observation() {
    let (program, policy, contract) = inputs();
    let capture = Capture::new("a".repeat(64));
    let outer = capture.begin(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
    );
    let inner = capture.begin(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
    );
    drop(inner);
    assert!(capture.active.get());
    drop(outer);
    assert!(!capture.active.get());
    assert!(capture.snapshot().is_err());
    check::check_profile_with_evidence(
        &program,
        &policy,
        Profile::Uix1,
        check::ContractOptions::new(&contract),
        &capture,
    )
    .unwrap();
    assert_eq!(capture.snapshot().unwrap().status, Status::Checked);
}
