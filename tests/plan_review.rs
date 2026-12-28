#[path = "support/plan_review.rs"]
mod fixture;
#[test]
fn components_are_reused_by_a_message_workspace_without_capabilities() {
    fixture::message_output();
}
#[test]
fn modular_review_example_compiles_with_actor_owned_capabilities() {
    let out = fixture::output();
    assert!(!out.files["app.js"].contains("document_reader_v2"));
    assert!(out.files["app.js"].contains("review-document"));
    assert!(out.files["app.css"].contains("--ui-pane-width"));
}
#[test]
fn committed_example_policy_matches_linked_contracts() {
    let linked = fixture::linked();
    let saved: serde_json::Value =
        serde_json::from_str(include_str!("../examples/plan-review/policy.json")).unwrap();
    assert_eq!(
        saved,
        serde_json::to_value(fixture::policy(&linked.program)).unwrap()
    );
}
#[test]
#[ignore = "explicit fixture policy refresh; writes only the example policy"]
fn refresh_plan_review_policy() {
    let linked = fixture::linked();
    let policy = fixture::policy(&linked.program);
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/plan-review/policy.json");
    std::fs::write(path, serde_json::to_string_pretty(&policy).unwrap() + "\n").unwrap();
    let linked = fixture::message_linked();
    let policy = fixture::policy(&linked.program);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples/message-workspace-policy.json");
    std::fs::write(path, serde_json::to_string_pretty(&policy).unwrap() + "\n").unwrap();
}
