//! Pre-R1 compatibility and syntax trials. Neither test grants file access.
use wodget::{check, parser, web::profile::Profile};

#[test]
fn local_file_and_grant_names_are_still_application_types() {
    let source = r#"
    app "Existing names" {
      layout workspace;
      record file_ref { name:text; }
      record file { name:text; }
      record upload_grant { title:text; }
      record local<T:Value> { item:T; }
      actor main {
        state rows:list<local<file_ref>>=[];
        state files:list<local<file>>=[];
        state ticket:option<upload_grant>=null;
        view { <p>{length(rows)+length(files)}</p> }
      }
    }"#;
    let program = parser::parse(source).unwrap();
    let policy = check::Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    ).unwrap();
    check::check_profile(&program, &policy, Profile::Uix1).unwrap();
}

#[test]
fn attachment_trial_reuses_existing_operation_action_and_template_syntax() {
    // Substitute only the two proposed type spellings. These unresolved
    // placeholders let the parser check the rest without faking authority.
    // Replace with direct parsing and checked fixtures when T1 syntax lands.
    let draft = include_str!("../docs/t1-attachment.wodget.txt");
    let trial = draft
        .replace("local::file", "TrialFile")
        .replace("local::upload_grant", "TrialGrant");
    let app = parser::parse(&trial).unwrap();
    let sample: serde_json::Value =
        serde_json::from_str(include_str!("../docs/t1-delegated-put.example.json")).unwrap();
    let family = &sample["families"][0];
    let actor = &app.actors[0];
    assert_eq!(family["actor"], actor.name);
    let roles = [
        "picker", "prepare", "transfer", "confirm", "status", "cancel", "release",
    ];
    let mut names = std::collections::BTreeSet::new();
    for role in roles {
        let name = family[role].as_str().unwrap();
        assert!(names.insert(name), "duplicate role binding {name}");
        let op = app.operations.iter().find(|op| op.name == name).unwrap();
        let expected = if role == "status" {
            wodget::ast::OperationKind::Query
        } else {
            wodget::ast::OperationKind::Mutation
        };
        assert_eq!(op.kind, expected, "{role}");
        assert!(actor.uses.contains(&op.name));
    }
    assert_eq!(app.operations.len(), roles.len());
    assert_eq!(actor.uses.len(), roles.len());
}
