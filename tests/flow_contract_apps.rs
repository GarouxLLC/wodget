//! Flow contracts over the repository's two largest example applications.
//!
//! Test evidence for these programs, these contracts and these profiles
//! only. Both applications hold synthetic data and are checked, never run:
//! no capability is invoked. Nothing here is a proof and nothing here is
//! installed acceptance.
use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};
use wodget::{
    ast,
    check::{ContractFailure, ContractOptions, Policy},
    flow_contract::{
        Contract, ContractStatus, RuleStatus,
        analysis::{Report, Work},
        vocabulary::DependencyKind,
    },
    modules::LinkedProgram,
    source_files,
    web::profile::Profile,
};

/// One example application: its entry file, its policy and the profile it
/// compiles under.
struct App {
    name: &'static str,
    profile: Profile,
    linked: LinkedProgram,
    policy: Policy,
}

fn app(name: &'static str, profile: Profile) -> App {
    let root = Path::new("examples").join(name);
    let linked = source_files::load(&root.join("app.wodget"), None)
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    let policy = serde_json::from_str(&fs::read_to_string(root.join("policy.json")).unwrap())
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    App {
        name,
        profile,
        linked,
        policy,
    }
}

/// The modular CRM. It compiles under the legacy profile only.
fn crm() -> App {
    app("crm", Profile::Legacy)
}

impl App {
    fn run(&self, contract: &str) -> Result<Report, ContractFailure> {
        let contract = Contract::from_boundary(Some(contract))
            .unwrap_or_else(|error| panic!("{}: {error:?}", self.name));
        self.linked
            .check_profile_with_contract(
                &self.policy,
                self.profile,
                ContractOptions::new(&contract),
            )
            .map(|checked| checked.flow_contract().clone())
    }

    /// The contract report, whether or not a rule failed the compilation.
    fn report(&self, contract: &str) -> Report {
        match self.run(contract) {
            Ok(report) => report,
            Err(failure) => *failure.report.unwrap_or_else(|| {
                panic!(
                    "{}: not a contract failure: {}",
                    self.name, failure.diagnostic
                )
            }),
        }
    }
}

fn result(id: &str, capability: &str, path: Value) -> Value {
    json!({"id":id,"kind":"source","endpoint":{"kind":"capability_result","capability":capability,"field_path":path}})
}
fn argument(id: &str, capability: &str, path: Value) -> Value {
    json!({"id":id,"kind":"sink","endpoint":{"kind":"capability_argument","capability":capability,"field_path":path}})
}
fn effect(id: &str) -> Value {
    json!({"id":id,"kind":"sink","endpoint":{"kind":"host_effect","effect":id,"field_path":[]}})
}
fn contract(nodes: Vec<Value>, edges: &[(&str, &str)]) -> String {
    json!({
        "schema_version":1,
        "nodes":nodes,
        "edges":edges.iter().map(|(from,to)| json!({"id":format!("{from}__{to}"),"from":from,"to":to,"label":"forbid"})).collect::<Vec<_>>()
    })
    .to_string()
}

/// The status and dependency kind of the rule from `from` to `to`.
fn rule(report: &Report, from: &str, to: &str) -> (RuleStatus, Option<DependencyKind>) {
    let id = format!("{from}__{to}");
    let rule = report
        .rules
        .iter()
        .find(|rule| rule.id == id)
        .unwrap_or_else(|| panic!("no rule {id}"));
    (rule.status, rule.dependency)
}

const PASSED: (RuleStatus, Option<DependencyKind>) = (RuleStatus::Passed, None);
const VALUE: (RuleStatus, Option<DependencyKind>) =
    (RuleStatus::Violated, Some(DependencyKind::Value));
const CONTROL: (RuleStatus, Option<DependencyKind>) =
    (RuleStatus::Violated, Some(DependencyKind::Control));

const EFFECTS: [&str; 5] = [
    "clipboard_write",
    "external_open",
    "route_publish",
    "preference_store",
    "asset_request",
];

/// A note is read in two ways by the CRM: one note for its page, and the
/// list of notes for a record. The body of the one that is opened is edited
/// and saved; the bodies in the list are only shown.
#[test]
fn crm_rules_follow_a_note_through_the_modules_that_handle_it() {
    let crm = crm();
    let mut nodes = vec![
        result("opened_body", "get_note", json!(["body"])),
        result(
            "listed_body",
            "list_notes",
            json!(["items", {"each":true}, "body"]),
        ),
        result(
            "listed_id",
            "list_notes",
            json!(["items", {"each":true}, "id"]),
        ),
        argument("saved_changes", "update_note", json!(["changes"])),
        argument("new_note_body", "create_note", json!(["body"])),
        argument("new_task_body", "create_task", json!(["body"])),
        argument("company", "update_company", json!([])),
        argument("navigate", "navigate", json!([])),
    ];
    nodes.extend(EFFECTS.iter().map(|name| effect(name)));
    let sinks = [
        "saved_changes",
        "new_note_body",
        "new_task_body",
        "company",
        "navigate",
        "clipboard_write",
        "external_open",
        "route_publish",
        "preference_store",
        "asset_request",
    ];
    let mut edges: Vec<(&str, &str)> = Vec::new();
    for source in ["opened_body", "listed_body", "listed_id"] {
        edges.extend(sinks.iter().map(|sink| (source, *sink)));
    }
    let report = crm.report(&contract(nodes, &edges));

    // The opened note's body is the value that is saved back, and the value
    // a new note is created with.
    assert_eq!(rule(&report, "opened_body", "saved_changes"), VALUE);
    assert_eq!(rule(&report, "opened_body", "new_note_body"), VALUE);
    // It decides, and is not carried by, what other modules send.
    for sink in [
        "new_task_body",
        "company",
        "navigate",
        "route_publish",
        "preference_store",
    ] {
        assert_eq!(rule(&report, "opened_body", sink), CONTROL, "{sink}");
    }
    // A body that is only listed is carried to no sink. It is counted
    // against the byte limit of the cursor that lists it, and a page past
    // that limit fails the resource, so it decides what the modules that
    // read that resource go on to send.
    for sink in [
        "saved_changes",
        "new_note_body",
        "new_task_body",
        "company",
        "navigate",
        "route_publish",
        "preference_store",
    ] {
        assert_eq!(rule(&report, "listed_body", sink), CONTROL, "{sink}");
    }
    // The identity beside it in the same row is what navigation is given:
    // the list is followed field by field.
    assert_eq!(rule(&report, "listed_id", "navigate"), VALUE);
    // The CRM copies nothing, opens nothing and requests no asset.
    for source in ["opened_body", "listed_body", "listed_id"] {
        for sink in ["clipboard_write", "external_open", "asset_request"] {
            assert_eq!(rule(&report, source, sink), PASSED, "{source} {sink}");
        }
    }
    // No rule fell to a value the analysis could not trace.
    assert!(
        report
            .rules
            .iter()
            .all(|rule| rule.status != RuleStatus::Unsupported),
        "{:?}",
        report.diagnostics
    );
    assert_eq!(report.status, None);
    // One propagation for each of the three sources and none for untraced
    // values, of which this program has none.
    assert_eq!(report.work.propagations, 3, "{:?}", report.work);

    // The rules that pass, alone, are a compilation that succeeds.
    let passing = crm
        .run(&contract(
            vec![
                result(
                    "listed_body",
                    "list_notes",
                    json!(["items", {"each":true}, "body"]),
                ),
                effect("clipboard_write"),
                effect("asset_request"),
            ],
            &[
                ("listed_body", "clipboard_write"),
                ("listed_body", "asset_request"),
            ],
        ))
        .unwrap_or_else(|failure| panic!("{}", failure.diagnostic));
    assert_eq!(passing.status, Some(ContractStatus::Checked));
}

/// A contract without rules asks nothing of a program however large it is:
/// the flow graph is not built.
#[test]
fn a_contract_without_rules_builds_no_graph_of_a_large_program() {
    let app = crm();
    let empty = contract(vec![effect("clipboard_write")], &[]);
    let report = app
        .run(&empty)
        .unwrap_or_else(|failure| panic!("{}", failure.diagnostic));
    assert_eq!(report.status, Some(ContractStatus::NotRequested));
    assert_eq!(report.work, Work::default(), "{}", app.name);
}

/// The verdict of a rule does not depend on which other rules the contract
/// holds, in an application of this size as in the notes program.
#[test]
fn a_rule_of_a_broad_contract_has_the_verdict_it_has_alone() {
    let crm = crm();
    let broad = crm.report(&every_pair(&crm));
    let pairs = [
        ("get_note", "update_note"),
        ("get_note", "navigate"),
        ("list_notes", "create_task"),
        ("list_companies", "delete_note"),
    ];
    for (from, to) in pairs {
        let alone = crm.report(&contract(
            vec![
                result(&format!("r_{from}"), from, json!([])),
                argument(&format!("a_{to}"), to, json!([])),
            ],
            &[(&format!("r_{from}"), &format!("a_{to}"))],
        ));
        assert_eq!(
            rule(&alone, &format!("r_{from}"), &format!("a_{to}")),
            rule(&broad, &format!("r_{from}"), &format!("a_{to}")),
            "{from} {to}"
        );
        assert!(alone.work.slice_nodes <= broad.work.slice_nodes);
    }
}

/// Every whole result of a query or mutation against every whole argument
/// and every host effect.
fn every_pair(app: &App) -> String {
    let mut nodes = Vec::new();
    let mut sources = Vec::new();
    let mut sinks = Vec::new();
    for operation in &app.linked.program.operations {
        if matches!(
            operation.kind,
            ast::OperationKind::Query | ast::OperationKind::Mutation
        ) {
            sources.push(format!("r_{}", operation.name));
            nodes.push(result(sources.last().unwrap(), &operation.name, json!([])));
        }
        sinks.push(format!("a_{}", operation.name));
        nodes.push(argument(sinks.last().unwrap(), &operation.name, json!([])));
    }
    for name in EFFECTS {
        sinks.push(name.to_owned());
        nodes.push(effect(name));
    }
    let mut edges: Vec<(&str, &str)> = Vec::new();
    for source in &sources {
        edges.extend(sinks.iter().map(|sink| (source.as_str(), sink.as_str())));
    }
    contract(nodes, &edges)
}

/// Measurements for `docs/flow-contract-analysis.md` section 9.2. Run with
/// `cargo test [--release] --test flow_contract_apps -- --ignored --nocapture
/// --test-threads=1`. The times are wall-clock times of whole checks on one
/// machine, taken once each after one unmeasured check; they are not a
/// statement about any hosted service.
#[test]
#[ignore = "prints measurements; asserts only that every check completes"]
fn measure_contracts_of_four_shapes_on_the_example_applications() {
    println!(
        "build: {}",
        if cfg!(debug_assertions) {
            "debug (unoptimized)"
        } else {
            "release (optimized)"
        }
    );
    let app = crm();
    let (narrow, overlapping) = (
        contract(
            vec![
                result(
                    "listed_body",
                    "list_notes",
                    json!(["items", {"each":true}, "body"]),
                ),
                argument("new_task_body", "create_task", json!(["body"])),
            ],
            &[("listed_body", "new_task_body")],
        ),
        {
            let sinks = [
                "update_note",
                "create_note",
                "create_task",
                "update_company",
                "navigate",
            ];
            let mut nodes = vec![
                result("body", "get_note", json!(["body"])),
                result("title", "get_note", json!(["title"])),
            ];
            nodes.extend(sinks.iter().map(|name| argument(name, name, json!([]))));
            let mut edges: Vec<(&str, &str)> = Vec::new();
            for source in ["body", "title"] {
                edges.extend(sinks.iter().map(|sink| (source, *sink)));
            }
            contract(nodes, &edges)
        },
    );
    let shapes = [
        ("empty", contract(vec![effect("clipboard_write")], &[])),
        ("narrow", narrow),
        ("overlapping", overlapping),
        ("broad", every_pair(&app)),
    ];
    // The same contracts as files, for measuring the command-line
    // compiler's peak memory from outside the process.
    if let Ok(directory) = std::env::var("FLOW_CONTRACT_MEASURE_OUT") {
        for (shape, text) in &shapes {
            fs::write(
                Path::new(&directory).join(format!("{}-{shape}.json", app.name)),
                text,
            )
            .unwrap();
        }
    }
    // One unmeasured check, so the first measured one does not pay for
    // what the process does once.
    let _ = app.run(&shapes[0].1);
    for (shape, text) in &shapes {
        let started = Instant::now();
        let outcome = app.run(text);
        let elapsed = started.elapsed();
        let (rules, tally, work) = match &outcome {
            Ok(report) => (report.rules.len(), tally(report), Some(report.work)),
            Err(failure) => match &failure.report {
                Some(report) => (report.rules.len(), tally(report), Some(report.work)),
                // A check that is not the contract's rejected the program.
                None => (0, failure.diagnostic.code.clone(), None),
            },
        };
        println!(
            "{} {shape}: {rules} rules [{tally}] {:.1} ms {}",
            app.name,
            elapsed.as_secs_f64() * 1000.0,
            work.map_or_else(String::new, |work| format!("{work:?}")),
        );
    }
}

fn tally(report: &Report) -> String {
    let count = |status: RuleStatus| {
        report
            .rules
            .iter()
            .filter(|rule| rule.status == status)
            .count()
    };
    format!(
        "passed {} violated {} unsupported {} unresolved {}",
        count(RuleStatus::Passed),
        count(RuleStatus::Violated),
        count(RuleStatus::Unsupported),
        count(RuleStatus::Unresolved)
    )
}
