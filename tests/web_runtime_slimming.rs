use std::{fs, path::Path, thread};
use wodget::{
    check::Policy,
    source_files,
    web::{self, profile::Profile},
};

fn compile_example(source: &str, policy_path: &str, profile: Profile) -> String {
    let source = source.to_owned();
    let policy_path = policy_path.to_owned();
    thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            let linked = source_files::load(Path::new(&source), None).unwrap();
            let policy = Policy::from_json(&fs::read_to_string(&policy_path).unwrap()).unwrap();
            let checked = linked.check_profile(&policy, profile).unwrap();
            web::emit(&checked).files.remove("app.js").unwrap()
        })
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn view_and_inspect_share_one_emitted_slot_program() {
    let source = r#"
app "Slot dedup" {
  layout workspace;
  actor main {
    state label: text = "unique_slot_marker_alpha";
    view {
      <section>
        <p>{label + "_suffix_marker_beta"}</p>
      </section>
    }
  }
}
"#;
    let policy = Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let program = wodget::parser::parse(source).unwrap();
    let checked = wodget::check::check(&program, &policy).unwrap();
    let js = web::emit(&checked).files.remove("app.js").unwrap();
    assert_eq!(
        js.matches("_suffix_marker_beta").count(),
        1,
        "view and inspect must share one emitted slot expression program"
    );
    assert!(
        js.contains("view:()=>$slots(false),inspect:()=>$slots(true)"),
        "actor code should dispatch view and inspect through shared $slots helper"
    );
}

#[test]
fn unused_runtime_subsystems_are_omitted_while_used_ones_stay_enabled() {
    let hello_js = compile_example(
        "examples/hello-world/app.wodget",
        "examples/hello-world/policy.json",
        Profile::Legacy,
    );
    println!("hello-world app.js bytes: {}", hello_js.len());
    assert!(
        hello_js.len() < 230_000,
        "expected slimmed hello-world bundle under 230 KB, got {} bytes",
        hello_js.len()
    );
    assert!(!hello_js.contains("createDocumentEditorDom"));
    assert!(!hello_js.contains("hostAdapters.document_reader"));
    assert!(!hello_js.contains("const dragSurfaces=new Set()"));
    assert!(!hello_js.contains("hostAdapters.canvas_points"));
    assert!(!hello_js.contains("hostAdapters.timer_once"));
    assert!(!hello_js.contains("hostAdapters.timer_countdown"));

    let map_js = compile_example(
        "examples/map.wodget",
        "examples/map-policy.json",
        Profile::Legacy,
    );
    assert!(map_js.contains("canvas_points"));
    assert!(!map_js.contains("createDocumentEditorDom"));

    let crm_js = compile_example(
        "examples/crm/app.wodget",
        "examples/crm/policy.json",
        Profile::Legacy,
    );
    println!("crm app.js bytes: {}", crm_js.len());
    assert!(crm_js.contains("const dragSurfaces=new Set()"));

    let editor_js = {
        let linked =
            source_files::load(Path::new("examples/uix-document-editor.wodget"), None).unwrap();
        let policy =
            Policy::from_json(include_str!("../examples/uix-document-editor-policy.json")).unwrap();
        let (inputs, approval) = wodget::providers::neutral::doc_markdown::admission_for_policy(
            &policy,
            "0000000000000000000000000000000000000000000000000000000000000000",
        )
        .unwrap();
        let checked = wodget::providers::neutral::admission::check(
            &linked.program,
            &policy,
            Profile::Uix1,
            &inputs,
            &approval,
        )
        .unwrap();
        web::emit(checked.checked()).files.remove("app.js").unwrap()
    };
    assert!(!editor_js.contains("createDocumentValueStore"));
    assert!(editor_js.contains("hostAdapters.document_editor"));

    let reader_js = {
        let linked = source_files::load(
            Path::new("examples/document-interaction.wodget"),
            Some(Path::new(".")),
        )
        .unwrap();
        let policy =
            Policy::from_json(include_str!("../examples/document-interaction-policy.json"))
                .unwrap();
        let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
        web::emit(&checked).files.remove("app.js").unwrap()
    };
    println!("document-interaction app.js bytes: {}", reader_js.len());
    assert!(!reader_js.contains("hostAdapters.document_reader_v2="));
    assert!(!reader_js.contains("hostAdapters.document_editor"));
}

#[test]
fn read_only_document_example_emits_without_editor_or_doc_store_runtime() {
    let linked = source_files::load(
        Path::new("examples/plan-review/app.wodget"),
        Some(Path::new(".")),
    )
    .unwrap();
    let policy = Policy::from_json(include_str!("../examples/plan-review/policy.json")).unwrap();
    let checked = wodget::check::check_profile(&linked.program, &policy, Profile::Uix1).unwrap();
    let js = web::emit(&checked).files.remove("app.js").unwrap();
    assert!(!js.contains("hostAdapters.document_reader_v2="));
    assert!(!js.contains("hostAdapters.document_editor"));
    assert!(!js.contains("createDocumentValueStore"));
}

#[test]
fn unmounted_editor_selection_anchor_emits_without_editor_runtime() {
    let source = r#"
app "Unmounted editor selection anchor" {
  layout workspace;
  actor main {
    ref ed: element_ref<editor>;
    state open: bool = false;
    view {
      <div popover={open} anchor={selection_anchor(ed)}><p>Toolbar</p></div>
    }
  }
}
"#;
    let policy = Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let program = wodget::parser::parse(source).unwrap();
    let checked = wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    let mut emitted = web::emit(&checked);
    let js = emitted.files.remove("app.js").unwrap();
    assert!(js.contains("\"UIX-02.refs.anchors\""));
    assert!(!js.contains("\"UIX-07.editor\""));
    assert!(js.contains("selection_anchor"));
    assert!(!js.contains("hostAdapters.document_editor"));
    assert!(!js.contains("createDocumentEditorDom"));
}
