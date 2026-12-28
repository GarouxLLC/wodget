#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::Value;
use wodget::values::documents::{
    self as doc,
    editor_model::{EditError, Model, Position, Selection, TableCommand},
};

const EDITOR_SOURCE: &str = include_str!("../examples/uix-document-editor.wodget");
const TEST_DOC_MARKDOWN_DIGEST: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

fn editor_policy() -> wodget::check::Policy {
    serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json")).unwrap()
}

fn editor_neutral(
    policy: &wodget::check::Policy,
) -> (
    wodget::providers::neutral::admission::Inputs,
    wodget::boundary::admission::Policy,
) {
    wodget::providers::neutral::doc_markdown::admission_for_policy(policy, TEST_DOC_MARKDOWN_DIGEST)
        .expect("build doc_markdown_v1 neutral admission")
}

#[test]
fn editor_source_abi_feature_and_ordinary_record_boundary() {
    use wodget::{
        parser,
        providers::neutral::admission,
        web::{self, profile::Profile},
    };
    let p = parser::parse(EDITOR_SOURCE).unwrap();
    let mut policy = editor_policy();
    let (inputs, approval) = editor_neutral(&policy);
    let checked = admission::check(&p, &policy, Profile::Uix1, &inputs, &approval).unwrap();
    let artifacts = web::emit(checked.checked());
    assert!(artifacts.files["features.json"].contains("UIX-07.editor"));
    assert!(!artifacts.files["app.js"].contains("actor_doc_call"));
    assert!(!artifacts.files["app.js"].contains("createDocumentValueStore"));
    // Built-in `document` / `document_value` / `doc_text` keywords are retired from core language.
    let retired = EDITOR_SOURCE.replace("document: DocDocument;", "document: document_value;");
    let p_retired = parser::parse(&retired).unwrap();
    assert!(admission::check(&p_retired, &policy, Profile::Uix1, &inputs, &approval).is_err());
    // Wrong adapter binding for EditorInput/EditorEvent fails schema admission.
    policy.providers.get_mut("editor").unwrap().adapter = Some("canvas_points".into());
    assert!(admission::check(&p, &policy, Profile::Uix1, &inputs, &approval).is_err());
}
#[test]
fn editor_events_require_exact_record_shapes() {
    use wodget::{ast::Type, parser, providers::neutral::admission, web::profile::Profile};
    let mutated = EDITOR_SOURCE.replace(
        "  record EditorReady {\n    revision: number;\n    blocks: number;\n  }",
        "  record EditorReady {\n    revision: number;\n    blocks: number;\n    extra: bool;\n  }",
    );
    assert_ne!(mutated, EDITOR_SOURCE);
    let p = parser::parse(&mutated).unwrap();
    let mut policy = editor_policy();
    policy
        .records
        .get_mut("EditorReady")
        .unwrap()
        .insert("extra".into(), Type::Bool);
    let (inputs, approval) = editor_neutral(&policy);
    assert_eq!(
        admission::check(&p, &policy, Profile::Uix1, &inputs, &approval)
            .err()
            .unwrap()
            .code,
        "HOST_SCHEMA"
    );
}
/// F1 host delivery into an operation: a loaded document reaching the editor's
/// argument is tracked as a value dependency, and removing the store eliminates
/// the dependency cleanly (no hidden global document ledger control channel).
#[test]
fn editor_contract_forbids_a_loaded_document_reaching_the_editor() {
    use wodget::{
        flow_contract::RuleStatus, parser, providers::neutral::admission, web::profile::Profile,
    };
    let p = parser::parse(EDITOR_SOURCE).unwrap();
    let policy = editor_policy();
    let (inputs, approval) = editor_neutral(&policy);
    admission::check(&p, &policy, Profile::Uix1, &inputs, &approval).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::result("loaded", "load", serde_json::json!(["document"])),
            flow_contract::argument("edited", "editor", serde_json::json!(["document"])),
        ],
        &[("r1", "loaded", "edited")],
    );
    let report =
        flow_contract::violated_neutral(&p, &policy, Profile::Uix1, &inputs, &approval, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(
        report.rules[0].dependency,
        Some(wodget::flow_contract::vocabulary::DependencyKind::Value)
    );
    // Counter-case: when `loaded` does not store `v.document`, the loaded document
    // no longer flows into the editor at all.
    const HANDLER: &str = "action loaded(v: Loaded) {";
    const STORE: &str = "set current = v.document;";
    let (head, tail) = EDITOR_SOURCE.split_once(HANDLER).unwrap();
    assert!(tail.trim_start().starts_with(STORE));
    let unloaded = format!("{head}{HANDLER}{}", tail.replacen(STORE, "", 1));
    let p = parser::parse(&unloaded).unwrap();
    admission::check(&p, &policy, Profile::Uix1, &inputs, &approval).unwrap();
    let report =
        flow_contract::passed_neutral(&p, &policy, Profile::Uix1, &inputs, &approval, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
}
/// N6 (kept): a host ref is an element or a registered editor reference.
#[test]
fn editor_host_ref_requires_an_element_or_editor_reference() {
    use wodget::{parser, providers::neutral::admission, web::profile::Profile};
    let source = EDITOR_SOURCE
        .replace(
            "ref edit: element_ref<editor>;",
            "ref edit: element_ref<editor>;\n    ref other: element_ref<focusable>;",
        )
        .replace("ref={edit}", "ref={other}");
    assert!(source.contains("ref={other}") && source.contains("ref other:"));
    let p = parser::parse(&source).unwrap();
    let policy = editor_policy();
    let (inputs, approval) = editor_neutral(&policy);
    let error = admission::check(&p, &policy, Profile::Uix1, &inputs, &approval)
        .err()
        .unwrap();
    assert_eq!(error.code, "REFERENCE_TYPE", "{error}");
    assert!(
        error
            .message
            .contains("host ref requires an element or registered editor reference"),
        "{error}"
    );
}
#[test]
fn retired_document_types_are_rejected_from_policy_deserialization() {
    for retired in ["\"document\"", "\"document_value\"", "\"doc_text\""] {
        let parsed: Result<wodget::ast::Type, _> = serde_json::from_str(retired);
        assert!(
            parsed.is_err(),
            "retired type {retired} must not deserialize as a built-in ast::Type"
        );
    }
}

fn model(source: &str) -> Model {
    Model::new(
        &doc::parse(
            source,
            doc::Format::Markdown,
            doc::ParseOptions { references: true },
            &doc::NoLinks,
        )
        .unwrap()
        .document,
    )
    .unwrap()
}
fn caret(position: Position) -> Selection {
    Selection {
        anchor: position.clone(),
        focus: position,
    }
}
fn text_position(model: &Model, text: &str, offset: usize) -> Position {
    let wire = model.wire();
    let node = wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["content"]["value"]["text"] == text)
        .unwrap();
    Position {
        id: node["id"].as_str().unwrap().into(),
        offset,
    }
}
fn admitted(model: &Model) -> String {
    let snapshot = model.snapshot().unwrap();
    let checked = doc::decode(snapshot.canonical(), &doc::NoLinks).unwrap();
    assert_eq!(checked.canonical(), snapshot.canonical());
    let source = doc::export(
        &snapshot,
        doc::Format::Markdown,
        doc::ParseOptions { references: true },
        &doc::NoLinks,
    )
    .unwrap();
    let restored = doc::parse(
        &source,
        doc::Format::Markdown,
        doc::ParseOptions { references: true },
        &doc::NoLinks,
    )
    .unwrap()
    .document;
    assert_eq!(
        doc::semantic(&snapshot).unwrap(),
        doc::semantic(&restored).unwrap()
    );
    source
}

#[test]
fn editor_breaks_and_code_newlines_preserve_persisted_subset() {
    for source in ["", "Text"] {
        let mut value = model(source);
        let end = if source.is_empty() {
            value.first_position()
        } else {
            text_position(&value, source, source.len())
        };
        let inserted = value.insert_break(&caret(end)).unwrap();
        assert_eq!(admitted(&value), source);
        value.replace_text(&inserted.selection, "Next").unwrap();
        assert!(admitted(&value).contains("Next"));
    }
    let mut heading = model("## Title");
    let selected = caret(text_position(&heading, "Title", 2));
    let before = heading.wire();
    assert!(heading.insert_break(&selected).is_err());
    assert_eq!(heading.wire(), before);
    let mut paragraph = model("Text");
    let inserted = paragraph
        .insert_break(&caret(text_position(&paragraph, "Text", 2)))
        .unwrap();
    let before = paragraph.wire();
    assert!(
        paragraph
            .set_block(&inserted.selection.focus, "heading", Some(2))
            .is_err()
    );
    assert_eq!(paragraph.wire(), before);
    admitted(&paragraph);
    for newline in ["\r", "\r\n", "\n"] {
        let mut code = model("```\ntext\n```");
        code.replace_text(&caret(text_position(&code, "text", 2)), newline)
            .unwrap();
        assert!(admitted(&code).contains("te\nxt"));
    }
}

#[test]
fn editor_atomic_inline_boundaries_accept_typing_and_selected_replacement() {
    for kind in ["image", "reference", "break"] {
        let mut value = model("Text");
        let end = caret(text_position(&value, "Text", 4));
        let inserted = match kind {
            "image" => value.insert_image(&end, "image", "Image"),
            "reference" => value.insert_reference(&end, "ref", "Reference"),
            _ => value.insert_break(&end),
        }
        .unwrap();
        let atomic = inserted.selection.focus.id.clone();
        let typed = value.replace_text(&inserted.selection, " after").unwrap();
        assert_eq!(value.text(&typed.selection.focus.id), Some(" after"));
        admitted(&value);
        value
            .replace_text(
                &Selection {
                    anchor: Position {
                        id: atomic.clone(),
                        offset: 0,
                    },
                    focus: Position {
                        id: atomic,
                        offset: 1,
                    },
                },
                "replacement",
            )
            .unwrap();
        assert!(admitted(&value).contains("replacement after"));
    }
}

#[test]
fn editor_ordered_list_exit_cannot_exceed_start_bound() {
    let mut value = model("1000000. First\n1000000. Second");
    let selection = Selection {
        anchor: text_position(&value, "First", 0),
        focus: text_position(&value, "First", 5),
    };
    let emptied = value.replace_text(&selection, "").unwrap();
    let previous = value.wire();
    assert!(value.insert_paragraph(&emptied.selection).is_err());
    assert_eq!(value.wire(), previous);
    admitted(&value);
}

#[test]
fn editor_task_checkbox_is_a_persisted_model_edit() {
    let mut value = model("- [ ] Finish draft");
    let wire: Value = serde_json::from_str(value.snapshot().unwrap().canonical()).unwrap();
    let id = wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["content"]["tag"] == "task_item")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    value.toggle_task(id).unwrap();
    assert_eq!(admitted(&value), "- [x] Finish draft");
    value.toggle_task(id).unwrap();
    assert_eq!(admitted(&value), "- [ ] Finish draft");
}

#[test]
fn editor_replaces_paragraph_ranges_and_exits_empty_lists() {
    let mut value = model("First line\n\nMiddle\n\nLast line");
    let selection = Selection {
        anchor: text_position(&value, "First line", 5),
        focus: text_position(&value, "Last line", 4),
    };
    value.replace_text(&selection, " joined").unwrap();
    assert_eq!(admitted(&value), "First joined line");
    let mut value = model("- First");
    let end = text_position(&value, "First", 5);
    let next = value.insert_paragraph(&caret(end)).unwrap();
    let next = value.insert_paragraph(&next.selection).unwrap();
    value.replace_text(&next.selection, "Outside").unwrap();
    assert_eq!(admitted(&value), "- First\n\nOutside");
    let mut value = model("```\n😀z\n```");
    let selected = text_position(&value, "😀z", 1);
    value.delete(&caret(selected), true).unwrap();
    assert!(admitted(&value).contains("\nz\n"));
}

#[test]
fn editor_typing_is_unicode_atomic_and_shares_unchanged_tree_paths() {
    let source = format!(
        "Hello 😀\n\n{}",
        (0..2000)
            .map(|i| format!("Paragraph {i}\n\n"))
            .collect::<String>()
    );
    let mut m = model(&source);
    let saved = m.clone();
    let p = text_position(&m, "Hello 😀", 7);
    let change = m.replace_text(&caret(p), "!").unwrap();
    assert!(change.touched_nodes <= 3);
    assert_eq!(m.text(&change.selection.anchor.id), Some("Hello 😀!"));
    assert!(admitted(&m).contains("Hello 😀\\!"));
    assert!(admitted(&saved).contains("Hello 😀"));
    let before = m.wire();
    assert!(
        m.replace_text(
            &caret(Position {
                id: change.selection.anchor.id,
                offset: 999
            }),
            "x"
        )
        .is_err()
    );
    assert_eq!(m.wire(), before);
}

#[test]
fn editor_inline_formatting_media_and_references_preserve_markdown_subset() {
    let mut m = model("Hello world");
    let p = text_position(&m, "Hello world", 0);
    let selected = Selection {
        anchor: p.clone(),
        focus: Position { offset: 5, ..p },
    };
    let change = m
        .mark(&selected, "strong", Some(Value::Null), &doc::NoLinks)
        .unwrap();
    assert!(admitted(&m).contains("**Hello**"));
    m.mark(&change.selection, "strong", None, &doc::NoLinks)
        .unwrap();
    assert_eq!(admitted(&m), "Hello world");
    let pos = text_position(&m, " world", 6);
    let image = m.insert_image(&caret(pos), "logo", "Team emblem").unwrap();
    assert!(admitted(&m).contains("![Team emblem](logo)"));
    let reference = m
        .insert_reference(&image.selection, "record", "Evidence")
        .unwrap();
    assert!(admitted(&m).contains("[[ref:record|Evidence]]"));
    let before = m.wire();
    assert_eq!(
        m.insert_reference(&reference.selection, "record", &"x".repeat(513))
            .unwrap_err(),
        EditError::Limit
    );
    assert_eq!(m.wire(), before);
}

#[test]
fn editor_heading_lists_quotes_and_paragraph_splitting() {
    let mut m = model("First second");
    let p = text_position(&m, "First second", 6);
    m.set_block(&p, "heading", Some(2)).unwrap();
    assert!(admitted(&m).starts_with("## "));
    m.set_block(&p, "paragraph", None).unwrap();
    m.toggle_container(&p, "bullet_list").unwrap();
    assert!(admitted(&m).starts_with("- "));
    let next = m.insert_paragraph(&caret(p)).unwrap();
    assert!(admitted(&m).contains("- First&#32;\n- second"));
    m.toggle_container(&next.selection.anchor, "task_list")
        .unwrap();
    assert!(admitted(&m).starts_with("- [ ]"));
    m.toggle_container(&next.selection.anchor, "task_list")
        .unwrap();
    assert!(!admitted(&m).contains("- [ ]"));
    m.toggle_container(&next.selection.anchor, "blockquote")
        .unwrap();
    assert!(admitted(&m).contains("> second"));
    m.toggle_container(&next.selection.anchor, "blockquote")
        .unwrap();
    admitted(&m);
}

#[test]
fn editor_empty_caret_blocks_are_transient_and_initial_empty_identity_is_stable() {
    let original = doc::parse(
        "",
        doc::Format::Markdown,
        doc::ParseOptions::default(),
        &doc::NoLinks,
    )
    .unwrap()
    .document;
    let mut m = Model::new(&original).unwrap();
    assert_eq!(m.snapshot().unwrap().canonical(), original.canonical());
    let next = m.replace_text(&caret(m.first_position()), "Draft").unwrap();
    let end = m.insert_paragraph(&next.selection).unwrap();
    assert_eq!(admitted(&m), "Draft");
    m.replace_text(&end.selection, "Next").unwrap();
    assert_eq!(admitted(&m), "Draft\n\nNext");
}

#[test]
fn editor_tables_keep_rectangular_headers_and_inline_cell_contract() {
    let mut m = model("Before table");
    let inserted = m.insert_table(&m.first_position(), 3, 2).unwrap();
    admitted(&m);
    let typed = m.replace_text(&inserted.selection, "Cell text").unwrap();
    admitted(&m);
    let before = m.wire();
    assert_eq!(
        m.set_block(&typed.selection.anchor, "heading", Some(2))
            .unwrap_err(),
        EditError::UnsupportedContext
    );
    assert_eq!(
        m.insert_paragraph(&typed.selection).unwrap_err(),
        EditError::UnsupportedContext
    );
    assert_eq!(m.wire(), before);
    let c = m
        .table_command(&typed.selection.anchor, TableCommand::AddColumnAfter)
        .unwrap();
    admitted(&m);
    let c = m
        .table_command(&c.selection.anchor, TableCommand::AddRowAfter)
        .unwrap();
    admitted(&m);
    let c = m
        .table_command(&c.selection.anchor, TableCommand::DeleteColumn)
        .unwrap();
    admitted(&m);
    let c = m
        .table_command(&c.selection.anchor, TableCommand::DeleteRow)
        .unwrap();
    admitted(&m);
    m.table_command(&c.selection.anchor, TableCommand::DeleteTable)
        .unwrap();
    assert_eq!(admitted(&m), "Before table");
}

#[test]
fn editor_model_bounds_fail_without_replacing_accepted_content() {
    let mut m = model("Accepted");
    let before = m.wire();
    assert_eq!(
        m.replace_text(&caret(m.first_position()), &"x".repeat(doc::MAX_TEXT_BYTES))
            .unwrap_err(),
        EditError::Limit
    );
    assert_eq!(m.wire(), before);
    assert_eq!(
        m.insert_table(&m.first_position(), 101, 2).unwrap_err(),
        EditError::Limit
    );
    assert_eq!(m.wire(), before);
    assert_eq!(
        m.insert_table(&m.first_position(), 2, 33).unwrap_err(),
        EditError::Limit
    );
    assert_eq!(m.wire(), before);
}
