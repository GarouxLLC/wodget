use wodget::{check, parser, web};
#[path = "support/flow_contract.rs"]
mod flow_contract;
const APP: &str = include_str!("../examples/document-review/app.wodget");
const POLICY: &str = include_str!("../examples/document-review/policy.json");
const HANDOFF: &str = include_str!("../examples/document-review/handoff.wodget");
const ROUTE: &str = include_str!("../examples/document-review/handoff.flow.json");
const GRANTS: &str = include_str!("../examples/document-review/handoff.policy.json");
#[test]
fn review_data_crosses_only_the_declared_store_and_send() {
    use web::profile::Profile::Uix1;
    let policy = serde_json::from_str(GRANTS).unwrap();
    let program = parser::parse(HANDOFF).unwrap();
    flow_contract::passed(&program, &policy, Uix1, ROUTE);
    let forbid = flow_contract::contract(
        vec![
            flow_contract::input("field", "actor:studio/packet"),
            flow_contract::argument("post", "dispatch_packet", serde_json::json!([])),
        ],
        &[("prevent_export", "field", "post")],
    );
    flow_contract::violated(&program, &policy, Uix1, &forbid);
    let leaked =
        parser::parse(&HANDOFF.replace("invoke handoff(packet)", "invoke handoff(notes)")).unwrap();
    flow_contract::violated(&leaked, &policy, Uix1, ROUTE);
    let detached = parser::parse(&HANDOFF.replace(
        "dispatch_packet(workspace.packet)",
        "dispatch_packet(\"fixed\")",
    ))
    .unwrap();
    flow_contract::passed(&detached, &policy, Uix1, &forbid);
    let mut restricted: serde_json::Value = serde_json::from_str(ROUTE).unwrap();
    restricted["restrictions"][0]["allow"] = serde_json::json!(["handoff"]);
    flow_contract::violated(&program, &policy, Uix1, &restricted.to_string());
}
#[cfg(feature = "release-evidence")]
#[test]
fn preview_evidence_round_trip() {
    use wodget::flow_contract::{Contract, evidence::*};
    let policy = serde_json::from_str(GRANTS).unwrap();
    let contract = Contract::from_boundary(Some(ROUTE)).unwrap();
    for (value, status) in [("packet", Status::Checked), ("notes", Status::RuleFailure)] {
        let program = parser::parse(&HANDOFF.replace(
            "invoke handoff(packet)",
            &format!("invoke handoff({value})"),
        ))
        .unwrap();
        let id = "d".repeat(64);
        let capture = Capture::new(id.clone());
        let result = check::check_profile_with_evidence(
            &program,
            &policy,
            web::profile::Profile::Uix1,
            check::ContractOptions::new(&contract),
            &capture,
        );
        assert_eq!(result.is_ok(), status == Status::Checked);
        let bytes = encode(&capture.snapshot().unwrap()).unwrap();
        assert_eq!(replay(&bytes, &id).unwrap().status, status);
    }
}
#[test]
fn preview_identity_and_visibility_reach_the_asset_request_sink() {
    let policy = serde_json::from_str(POLICY).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("notes", "actor:main/notes"),
            flow_contract::effect("preview", "asset_request"),
        ],
        &[("protect_notes", "notes", "preview")],
    );
    let app = APP.replace("<textarea class=", "<textarea input=\"notes\" class=");
    for source in [
        app.replace(
            "id: draft.parent, revision: draft.revision",
            "id: draft.parent, revision: draft.notes",
        ),
        app.replace("{#if preview}", "{#if preview && draft.notes != \"\"}"),
    ] {
        assert_ne!(source, app);
        let program = parser::parse(&source).unwrap();
        flow_contract::violated(&program, &policy, web::profile::Profile::Uix1, &contract);
    }
}
#[test]
fn closed_document_profile() {
    let program = parser::parse(APP).unwrap();
    let policy: check::Policy = serde_json::from_str(POLICY).unwrap();
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
    let files = web::emit_with_chrome(&checked, &Default::default()).files;
    assert!(files["index.html"].contains("frame-src https://documents.wodget.test"));
    assert!(files["app.js"].contains("document_preview"));
    assert!(!files["index.html"].contains("<iframe"));
    assert!(!files["index.html"].contains("/preview.pdf"));
    assert!(files["index.html"].contains("object-src 'none'"));
}
#[test]
fn reject_unapproved_hosts_and_substituted_shapes() {
    let accepts = |source: &str, policy: &str| {
        let Ok(program) = parser::parse(source) else {
            return false;
        };
        let Ok(policy) = serde_json::from_str::<check::Policy>(policy) else {
            return false;
        };
        check::check_profile(&program, &policy, web::profile::Profile::Uix1).is_ok()
    };
    assert!(accepts(APP, POLICY));
    for url in [
        "http://documents.wodget.test",
        "https://review.wodget.test",
        "https://documents.wodget.test/data",
        "https://other.invalid; connect-src *",
        "https://name@docs.invalid",
        "https://docs.invalid?redirect=1",
        "https://*.invalid",
    ] {
        assert!(!accepts(
            APP,
            &POLICY.replace("https://documents.wodget.test", url)
        ));
    }
    let policy: serde_json::Value = serde_json::from_str(POLICY).unwrap();
    for (name, value) in [
        ("version", serde_json::json!(2)),
        ("max_live_views", serde_json::json!(2)),
        ("url", serde_json::json!("https://other.invalid")),
        ("route", serde_json::json!("latest")),
    ] {
        let mut other = policy.clone();
        other["providers"]["preview_document"]["configuration"][name] = value;
        assert!(!accepts(APP, &other.to_string()));
    }
    let mut missing = policy.clone();
    missing["actors"]["main"]["uses"]
        .as_array_mut()
        .unwrap()
        .retain(|x| x != "preview_document");
    assert!(!accepts(APP, &missing.to_string()));
    for tag in ["iframe", "object", "embed"] {
        assert!(!accepts(
            &APP.replace("<host class=", &format!("<{tag} class="))
                .replace("</host>", &format!("</{tag}>")),
            POLICY
        ));
    }
    assert!(!accepts(
        &APP.replace("\"unavailable\"];", "\"rendered\"];"),
        &POLICY.replace("\"unavailable\"", "\"rendered\"")
    ));
}
