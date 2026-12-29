//! Regression tests for Finding 6: standalone `examples/document-editor`
//! Markdown export must serialize from the structured `DocDocument` model and
//! preserve rich formatting, links, headings, lists, task states, code blocks,
//! tables, references, and hard breaks.

use std::{fs, path::Path};
use wodget::{
    check::Policy,
    providers::document_fixture::markdown_to_doc_record,
    source_files,
    values::documents::{self, Format, NoLinks, ParseOptions},
    wasm::{WasmEmitOptions, compile_wasm_linked},
    web::{self, profile::Profile},
};

#[test]
fn standalone_document_editor_source_serializes_structured_inlines_and_tables() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let app_path = repo_root.join("examples/document-editor/app.wodget");
    let policy_path = repo_root.join("examples/document-editor/policy.json");
    let source = fs::read_to_string(&app_path).expect("read app.wodget");
    let policy =
        Policy::from_json(&fs::read_to_string(&policy_path).expect("read policy.json")).unwrap();

    // Must remain standalone-compatible (ordinary web-uix-1 check + compile-wasm).
    let linked = source_files::load(&app_path, Some(repo_root)).expect("load linked app");
    let checked = linked
        .check_profile(&policy, Profile::Uix1)
        .expect("check examples/document-editor under web-uix-1");
    let _web_bundle = web::emit(&checked);
    let wasm_bundle = compile_wasm_linked(
        &linked,
        &policy,
        Profile::Uix1,
        None,
        &WasmEmitOptions::default(),
    )
    .expect("compile examples/document-editor to WASM");
    assert!(wasm_bundle.manifest.dom_shell_features.has_document_editor);

    // Export must read structured `block.inlines` / `marks` / `block.rows` / `block.start`,
    // NOT discard formatting by falling back to plain `block.text`!
    assert!(
        source.contains("block.inlines"),
        "examples/document-editor/app.wodget must serialize structured block.inlines, not plain block.text"
    );
    assert!(
        source.contains("block.rows"),
        "examples/document-editor/app.wodget must serialize structured GFM tables from block.rows"
    );
    assert!(
        source.contains("hard_break") && source.contains("reference"),
        "examples/document-editor/app.wodget must preserve hard_break and reference inlines"
    );
    for mark in [
        "\"strong\"",
        "\"emphasis\"",
        "\"strike\"",
        "\"code\"",
        "\"link\"",
    ] {
        assert!(
            source.contains(mark),
            "examples/document-editor/app.wodget must serialize mark {mark}"
        );
    }
}

#[test]
fn standalone_document_editor_initial_fixture_contains_rich_structured_document() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let initial_md = fs::read_to_string(repo_root.join("examples/document-editor/initial.md"))
        .expect("read initial.md")
        .replace("\r\n", "\n");

    let doc = markdown_to_doc_record(&initial_md).expect("parse initial.md into DocDocument");
    let blocks = doc["blocks"].as_array().expect("blocks array");
    assert!(
        blocks.len() >= 5,
        "expected rich multi-block initial fixture"
    );

    // Verify paragraph contains structured rich marks (strong, emphasis, code).
    let para = blocks
        .iter()
        .find(|b| b["kind"] == "paragraph")
        .expect("paragraph block");
    let inlines = para["inlines"].as_array().expect("paragraph inlines");
    let mark_kinds: Vec<&str> = inlines
        .iter()
        .flat_map(|i| i["marks"].as_array().into_iter().flatten())
        .filter_map(|m| m["kind"].as_str())
        .collect();
    assert!(
        mark_kinds.contains(&"strong"),
        "initial fixture paragraph should include strong mark; got marks={mark_kinds:?}"
    );
    assert!(
        mark_kinds.contains(&"code"),
        "initial fixture paragraph should include code mark; got marks={mark_kinds:?}"
    );
    assert!(
        blocks.iter().any(|b| b["kind"] == "table"),
        "initial fixture should include a table block"
    );
    assert!(
        blocks.iter().any(|b| b["kind"] == "task_list"),
        "initial fixture should include a task_list block"
    );

    // Ensure initial.md parses cleanly with zero document parser errors.
    let parsed = documents::parse(
        &initial_md,
        Format::Markdown,
        ParseOptions { references: true },
        &NoLinks,
    )
    .expect("parse initial.md");
    assert!(!parsed.document.canonical().is_empty());
}
