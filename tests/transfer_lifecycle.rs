//! Connect the T1.2 compiler review to the same pure model used for the traces.
#[path = "../crates/transfer-core/tests/lifecycle.rs"]
mod traces;

use serde_json::{Value, json};
use wodget::{
    language::transfer::{self, model::*},
    parser,
};

const SOURCE: &str = include_str!("../docs/t1-upload.wodget.txt");
const PLAN: &str = include_str!("../docs/t1-upload.plan.json");
const POLICY: &str = include_str!("../docs/t1-upload.policy.json");

fn parse(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap()
}
fn checked(source: &str, policy: &str, plan: &str) -> Binding {
    let p = parser::parse(source).unwrap();
    let report = transfer::requirements(&p, policy, plan).unwrap();
    let mut approved = serde_json::to_value(report).unwrap();
    let binding = transfer::reviewed_binding(&p, policy, plan, &approved.to_string()).unwrap();
    approved["actions"] = json!({});
    assert!(transfer::reviewed_binding(&p, policy, plan, &approved.to_string()).is_err());
    binding
}

#[test]
fn reviewed_steps_limits_and_action_sites_are_the_only_inputs() {
    let direct = checked(SOURCE, POLICY, PLAN);
    assert_eq!(direct.network["upload_document"][0].kind, Kind::Direct);
    assert_eq!(direct.actions["send"], ["upload_document"]);
    assert_eq!(direct.limits.bytes, 131072);
    assert_eq!(direct.mount.bytes, 262144);
    assert_eq!(direct.limits.dispatches, 2);
    assert!(direct.save.is_none() && direct.read.is_none() && direct.release.is_none());
    let mut plan = parse(PLAN);
    plan["network"]["upload_document"]["protocol"] =
        parse(include_str!("../docs/t1-delegated.steps.json"));
    let delegated = checked(SOURCE, POLICY, &plan.to_string());
    assert_ne!(direct.plan, delegated.plan);
    assert_eq!(
        delegated.network["upload_document"]
            .iter()
            .map(|s| s.kind)
            .collect::<Vec<_>>(),
        [Kind::Prepare, Kind::Put, Kind::Confirm]
    );
    plan["network"]["upload_document"]["protocol"]["steps"][1]["path"] = json!("/newstage/");
    let changed = checked(SOURCE, POLICY, &plan.to_string());
    assert_ne!(
        changed.network["upload_document"][1].fingerprint,
        delegated.network["upload_document"][1].fingerprint
    );

    let local_plan = json!({
        "schema_version": 3,
        "local": parse(include_str!("../docs/t1-local.example.json")),
        "network": {}
    });
    let local = checked(
        include_str!("../docs/t1-local.wodget.txt"),
        include_str!("../docs/t1-local.policy.json"),
        &local_plan.to_string(),
    );
    assert!(local.network.is_empty());
    assert_eq!(local.limits.bodies, 0);
    assert!(local.read.is_some() && local.save.is_some() && local.release.is_some());
    for b in [direct, delegated, local] {
        let mut broker = Broker::new(7, b.mount).unwrap();
        let owner = broker
            .bind(
                Scope {
                    instance: 1,
                    generation: 1,
                    session: 1,
                    policy_revision: 1,
                    public_namespace: 42,
                },
                b,
            )
            .unwrap();
        assert!(
            broker
                .apply(Clock::default(), owner, Event::Begin("picked"))
                .is_err()
        );
    }
}

#[test]
fn public_row_id_requires_an_approved_text_projection() {
    let s = SOURCE
        .replace("SelectedFile { file:", "SelectedFile { selection_id:")
        .replace("item.file", "item.selection_id");
    let mut policy = parse(POLICY);
    let fields = policy["records"]["SelectedFile"].as_object_mut().unwrap();
    fields.remove("file");
    fields.insert("selection_id".into(), json!("local::file"));
    policy["ports"]["choose_file"]["kind"]["select"]["file"] = json!("selection_id");
    assert!(
        !checked(&s, &policy.to_string(), PLAN)
            .picker
            .unwrap()
            .row_ids
    );
    let mut policy = parse(POLICY);
    policy["records"]["SelectedFile"]["selection_id"] = json!("text");
    let s = SOURCE.replace(
        "SelectedFile { file:",
        "SelectedFile { selection_id:text; file:",
    );
    assert!(
        checked(&s, &policy.to_string(), PLAN)
            .picker
            .unwrap()
            .row_ids
    );
}

#[test]
fn review_checks_every_execution_path_before_admission() {
    let call = r#"await settled result=upload_document(UploadRequest{file:item.file,document_id:"document-17"});"#;
    assert!(SOURCE.contains(call));
    let first = call.replace("result=", "prior=");
    for s in [
        SOURCE.replace(call, &format!("{first} {call}")),
        SOURCE.replace(
            call,
            &format!(r#"for pass in ["one","two"] limit 2 {{ {first} }} {call}"#),
        ),
        SOURCE.replace("concurrency drop", "concurrency queue"),
        SOURCE.replace("lifetime actor", "lifetime scope"),
    ] {
        let p = parser::parse(&s).unwrap();
        let Err(d) = transfer::requirements(&p, POLICY, PLAN) else {
            panic!("accepted unsupported action")
        };
        assert_eq!(d.code, "TRANSFER_ACTION");
    }
    let end = SOURCE.find("          match(result)").unwrap();
    let close = SOURCE[end..].find("\n          }").unwrap() + end + "\n          }".len();
    let s = format!(
        "{} if (item.size == 1) {{ {first} }} else {{ {call} }} {}",
        SOURCE[..end].replace(call, ""),
        &SOURCE[close..]
    );
    checked(&s, POLICY, PLAN);
}
