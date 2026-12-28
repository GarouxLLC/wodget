use wodget::{
    check::{self, Policy},
    parser,
    web::{self, profile::Profile},
};

const SOURCE: &str = include_str!("../examples/document-interaction.wodget");

fn reader_program(source: &str) -> wodget::ast::Program {
    let files = [
        ("examples/document-interaction.wodget".into(), source.into()),
        (
            "libraries/ui/anchored-popover.wodget".into(),
            include_str!("../libraries/ui/anchored-popover.wodget").into(),
        ),
    ]
    .into_iter()
    .collect();
    wodget::modules::link("examples/document-interaction.wodget", &files)
        .unwrap()
        .program
}

fn policy() -> Policy {
    serde_json::from_str(include_str!("../examples/document-interaction-policy.json")).unwrap()
}

#[test]
fn document_interaction_example_uses_ordinary_records_without_reader_v2() {
    let p = reader_program(SOURCE);
    let policy = policy();
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let files = web::emit(&checked).files;
    assert!(!files["app.js"].contains("document_reader_v2"));
    assert!(!files["app.js"].contains("documentInteraction"));
    assert!(files["app.js"].contains("doc-root"));

    let p = parser::parse(include_str!("../examples/uix-document-reader.wodget")).unwrap();
    let policy: Policy =
        serde_json::from_str(include_str!("../examples/uix-document-reader-policy.json")).unwrap();
    let (inputs, approval) = wodget::providers::neutral::doc_markdown::admission_for_policy(
        &policy,
        "0000000000000000000000000000000000000000000000000000000000000000",
    )
    .unwrap();
    let checked = wodget::providers::neutral::admission::check(
        &p,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
    )
    .unwrap();
    let files = web::emit(checked.checked()).files;
    assert!(!files["app.js"].contains("document_reader"));
}

#[test]
fn retired_document_reader_v2_adapter_is_rejected() {
    let p = reader_program(SOURCE);
    let mut policy = policy();
    policy.providers.insert(
        "load".into(),
        serde_json::from_value(
            serde_json::json!({"transport":"host","adapter":"document_reader_v2"}),
        )
        .unwrap(),
    );
    assert!(check::check_profile(&p, &policy, Profile::Uix1).is_err());
}

#[test]
fn markdown_node_ids_repeat_deterministically() {
    use wodget::values::documents as doc;
    let source = "# Heading\n\nEmoji 😀 and **marked** text.\n\n- One\n- Two\n";
    let first = doc::parse(
        source,
        doc::Format::Markdown,
        doc::ParseOptions::default(),
        &doc::NoLinks,
    )
    .unwrap()
    .document;
    for _ in 0..10 {
        let again = doc::parse(
            source,
            doc::Format::Markdown,
            doc::ParseOptions::default(),
            &doc::NoLinks,
        )
        .unwrap()
        .document;
        assert_eq!(first.canonical(), again.canonical());
    }
}
