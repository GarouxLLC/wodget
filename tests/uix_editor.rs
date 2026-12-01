#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::Value;
use wodget::values::documents::{
    self as doc,
    editor_model::{EditError, Model, Position, Selection, TableCommand},
};

const EDITOR_SOURCE: &str = include_str!("../examples/uix-document-editor.wodget");
fn editor_policy() -> wodget::check::Policy {
    serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json")).unwrap()
}
#[test]
fn editor_source_abi_feature_and_actor_local_boundary() {
    use wodget::{
        ast::Type,
        check, parser,
        web::{self, profile::Profile},
    };
    // The legacy editor contract remains IR 38; the live demo now opts into anchors.
    let p = parser::parse(include_str!(
        "../fixtures/provider-neutral/legacy-sources/uix-document-editor.ifc"
    ))
    .unwrap();
    let mut policy = editor_policy();
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let artifacts = web::emit(&checked);
    let ir: Value = serde_json::from_str(&artifacts.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert!(artifacts.files["features.json"].contains("UIX-07.editor"));
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Legacy)
            .err()
            .unwrap()
            .code,
        "UIX_PROFILE"
    );
    policy.providers.get_mut("editor").unwrap().adapter = Some("canvas_points".into());
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "DOCUMENT_LOCAL_ONLY"
    );
    let mut p = parser::parse(EDITOR_SOURCE).unwrap();
    let mut policy = editor_policy();
    p.records
        .iter_mut()
        .find(|r| r.name == "Loaded")
        .unwrap()
        .fields
        .iter_mut()
        .find(|f| f.name == "document")
        .unwrap()
        .ty = Type::DocumentValue;
    policy
        .records
        .get_mut("Loaded")
        .unwrap()
        .insert("document".into(), Type::DocumentValue);
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "DOCUMENT_LOCAL_ONLY"
    );
}
#[test]
fn editor_commands_require_exact_shapes() {
    use wodget::{check, parser, web::profile::Profile};
    let mut p = parser::parse(EDITOR_SOURCE).unwrap();
    let mut policy = editor_policy();
    p.unions
        .iter_mut()
        .find(|u| u.name == "EditorCommand")
        .unwrap()
        .variants
        .push(("unexpected".into(), None));
    policy
        .unions
        .get_mut("EditorCommand")
        .unwrap()
        .insert("unexpected".into(), None);
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "HOST_SCHEMA"
    );
}
/// F1 host delivery into an operation, converted: the label veto on the
/// document handed to the editor is stated as a contract from the loaded
/// document to the editor's argument. F29 (editor command input within
/// presentation clearance) is retired with no endpoint.
#[test]
fn editor_contract_forbids_a_loaded_document_reaching_the_editor() {
    use wodget::{check, flow_contract::RuleStatus, parser, web::profile::Profile};
    let p = parser::parse(EDITOR_SOURCE).unwrap();
    let policy = editor_policy();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::result("loaded", "load", serde_json::json!(["document"])),
            flow_contract::argument("edited", "editor", serde_json::json!(["document"])),
        ],
        &[("r1", "loaded", "edited")],
    );
    let report = flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(
        report.rules[0].dependency,
        Some(wodget::flow_contract::vocabulary::DependencyKind::Value)
    );
    // Counter-case: the same rule on a program that differs only in that the
    // load handler no longer stores the loaded document, which then no
    // longer reaches the editor as a value. Before the coverage reviews of
    // 2026-11-14 the rule passed. The page retains the arriving document and
    // counts it against its document ceilings, which decide how the calls
    // that carry a document end (limit 39 of docs/flow-contract-analysis.md),
    // so it stays a control dependency.
    const HANDLER: &str = "action loaded(v: Loaded) {";
    const STORE: &str = "set current = document_value(v.document);";
    let (head, tail) = EDITOR_SOURCE.split_once(HANDLER).unwrap();
    assert!(tail.trim_start().starts_with(STORE));
    let unloaded = format!("{head}{HANDLER}{}", tail.replacen(STORE, "", 1));
    let p = parser::parse(&unloaded).unwrap();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let report = flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(
        report.rules[0].dependency,
        Some(wodget::flow_contract::vocabulary::DependencyKind::Control)
    );
}
/// N6 (kept): a host ref is an element or a registered editor reference.
#[test]
fn editor_host_ref_requires_an_element_or_editor_reference() {
    use wodget::{check, parser, web::profile::Profile};
    let source = EDITOR_SOURCE
        .replace(
            "ref edit: element_ref<editor>;",
            "ref edit: element_ref<editor>;\n    ref other: element_ref<focusable>;",
        )
        .replace("ref={edit}", "ref={other}");
    assert!(source.contains("ref={other}") && source.contains("ref other:"));
    let p = parser::parse(&source).unwrap();
    let error = check::check_profile(&p, &editor_policy(), Profile::Uix1)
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
fn editor_value_cannot_escape_through_rust_wire_encoding() {
    use wodget::{
        ast::{Type, Value as AstValue},
        parser,
        values::wire,
    };
    let p = parser::parse(EDITOR_SOURCE).unwrap();
    let value = model("Document").snapshot().unwrap();
    let local = AstValue::DocumentValue(value);
    assert!(wire::encode(&p, &Type::DocumentValue, &local).is_err());
    assert!(wire::encode(&p, &Type::Document, &local).is_err());
    assert!(wire::decode(&p, &Type::DocumentValue, "{}").is_err());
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
