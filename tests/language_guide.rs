//! Compile the published fragments in small synthetic contexts. The site
//! builder separately checks demo= excerpts against their runnable apps.
use serde_json::json;
use std::collections::BTreeMap;
use wodget::{ast::OperationKind, check::Policy, modules, web::profile::Profile};

const GUIDE: &str = include_str!("../docs/developers/language.md");
const TOUR: &str = include_str!("../docs/developers/language-tour.md");

fn blocks(doc: &str) -> Vec<(&str, &str)> {
    doc.split("```wodget")
        .skip(1)
        .map(|block| {
            let (label, body) = block.split_once('\n').unwrap();
            (label.trim(), body.split_once("```").unwrap().0.trim())
        })
        .collect()
}

fn take<'a>(blocks: &mut Vec<(&str, &'a str)>, prefix: &str) -> &'a str {
    let pos = blocks
        .iter()
        .position(|(tag, body)| tag.is_empty() && body.starts_with(prefix))
        .unwrap_or_else(|| panic!("missing example {prefix}"));
    blocks.remove(pos).1
}

// Static fixtures only. Never dispatch an operation or read a project policy.
fn compile(source: &str, imports: &[(&str, &str)]) {
    let mut files = BTreeMap::from([("app.wodget".into(), source.into())]);
    for (path, contents) in imports {
        files.insert((*path).into(), (*contents).into());
    }
    let linked = modules::link("app.wodget", &files).unwrap_or_else(|e| panic!("{e}\n{source}"));
    let p = &linked.program;
    let mut policy = json!({"schema_version":3,"data":{},"capabilities":{},"actors":{},
        "scalars": p.scalars, "records":{}, "unions":{}, "operations":{}, "providers":{}});
    for record in &p.records {
        let fields: BTreeMap<_, _> = record.fields.iter().map(|f| (&f.name, &f.ty)).collect();
        policy["records"][&record.name] = json!(fields);
    }
    for union in &p.unions {
        let variants: BTreeMap<_, _> = union.variants.iter().cloned().collect();
        policy["unions"][&union.name] = json!(variants);
    }
    for a in &p.actors {
        policy["actors"][&a.name] = json!({"reads":a.reads,"uses":a.uses});
    }
    for data in &p.data {
        let fields: BTreeMap<_, _> = data.fields.iter().map(|f| (&f.name, &f.ty)).collect();
        policy["data"][&data.name] = json!({"fields":fields});
    }
    for cap in &p.capabilities {
        policy["capabilities"][&cap.name] = json!({"store":cap.store,"field":cap.field});
    }
    for op in &p.operations {
        let transport = if matches!(op.kind, OperationKind::Stream) {
            "ndjson"
        } else {
            "json"
        };
        policy["operations"][&op.name] =
            json!({"kind":op.kind,"input":op.input,"output":op.output,"binding":op.name});
        policy["providers"][&op.name] =
            json!({"transport":transport,"path":format!("/demo-api/{}",op.name)});
    }
    let policy: Policy = serde_json::from_value(policy).unwrap();
    let checked = linked
        .check_profile(&policy, Profile::Uix1)
        .unwrap_or_else(|e| panic!("{e}\n{source}"));
    assert!(wodget::web::emit(&checked).files.contains_key("app.js"));
    wodget::wasm::emit(&checked).unwrap_or_else(|e| panic!("{e}\n{source}"));
}

fn example(declarations: &str, members: &str) {
    compile(
        &format!(
            r#"app "Guide" {{layout workspace; {declarations}
        actor demo {{ {members} view {{<p>Example</p>}} }} }}"#
        ),
        &[],
    );
}

#[test]
fn language_reference() {
    let doc = GUIDE.replace("\r\n", "\n");
    let mut b = blocks(&doc);
    let types = take(&mut b, "type Id");
    let state = take(&mut b, "state selected");
    let display = take(&mut b, "fn display(");
    let search = take(&mut b, "state query");
    let lists = take(&mut b, "derive visible");
    let view = take(&mut b, "view {");
    compile(
        &format!(
            r#"app "Search" {{layout workspace; {types} {display}
        actor demo {{ {state} {search} state companies:list<Company>=[];
        action choose(item:Company){{set selected=item;}} {lists} {view} }} }}"#
        ),
        &[],
    );
    example(take(&mut b, "type Int32"), "");
    example(take(&mut b, "fn display_name"), "");
    example(take(&mut b, "component Counter"), "");
    let slot = take(&mut b, "slot item");
    example(
        &format!(
            r#"record Row {{ id:text; }} component Show {{prop value: Row; {slot}
        view {{<slot name="item" row={{value}}></slot>}} }}"#
        ),
        "",
    );
    let update = take(&mut b, "update messages");
    example(
        "",
        &format!("state messages:list<text>=[]; action accept(accepted_message:text){{{update}}}"),
    );
    example(
        "record Edit { id:text; } capability update_record mutation(Edit) -> text;",
        &format!(
            r#"uses update_record; state message:text=""; {}"#,
            take(&mut b, "action save")
        ),
    );
    example(
        r#"data board {message:text="";} capability publish writes board.message;"#,
        &format!("uses publish; {}", take(&mut b, "action publish_batch")),
    );
    example(
        "record Company { name:text; } record Page {items:list<Company>;} record Search {query:text;} capability list_companies query(Search) -> Page;",
        &format!(
            r#"uses list_companies; state query:text=""; {}"#,
            take(&mut b, "resource results")
        ),
    );
    let (model, import) = take(&mut b, "// In a library")
        .split_once("// In a consumer:")
        .unwrap();
    compile(
        &format!(
            r#"app "Consumer" {{ {import} layout workspace;
        actor demo {{view {{<p>{{title(Item {{id:"1",title:"Welcome"}})}}</p>}} }} }}"#
        ),
        &[("model.wodget", &format!("module {{\n{model}\n}}"))],
    );
    compile(
        take(&mut b, "app \"Outline\""),
        &[(
            "libraries/ui/document-outline.wodget",
            include_str!("../libraries/ui/document-outline.wodget"),
        )],
    );
    let cap = take(&mut b, "capability editor");
    let editor = include_str!("../examples/document-editor/app.wodget");
    assert!(editor.contains(cap));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let app = wodget::source_files::load(
        &root.join("examples/document-editor/app.wodget"),
        Some(root),
    )
    .unwrap();
    let policy =
        Policy::from_json(include_str!("../examples/document-editor/policy.json")).unwrap();
    let checked = app.check_profile(&policy, Profile::Uix1).unwrap();
    assert!(wodget::web::emit(&checked).files.contains_key("app.js"));
    wodget::wasm::emit(&checked).unwrap();
    assert_eq!(b.len(), 2);
    for (label, body) in b {
        let code = label
            .strip_prefix("reject=")
            .expect("uncovered guide example");
        let src = format!(
            r#"app "Invalid" {{ layout workspace; {body} actor demo {{view {{<p>Hi</p>}}}} }}"#
        );
        let policy=Policy::from_json(r#"{"schema_version":3,"actors":{"demo":{"reads":[],"uses":[]}},"capabilities":{},"data":{}}"#).unwrap();
        let program = wodget::parser::parse(&src).unwrap();
        let err = wodget::check::check_profile(&program, &policy, Profile::Uix1)
            .err()
            .unwrap();
        assert_eq!(err.code, code, "{err}");
    }
}

#[test]
fn tour_fragments() {
    let doc = TOUR.replace("\r\n", "\n");
    let mut b = blocks(&doc);
    let (decls, members) = take(&mut b, "type Int32").split_once("derive qty").unwrap();
    example(
        decls,
        &format!(
            r#"state i32:Int32="2"; state i64:Int64="3"; state n:number=1;
       state raw:text="123"; state note:NoteBody="note"; state payload:Payload="{{}}";
       state ts:Moment="2026-01-01T00:00:00.000Z"; state z:Zone="utc"; derive qty{members}"#
        ),
    );
    example(
        take(&mut b, "data board"),
        "uses publish; action share(){invoke publish(\"ok\");}",
    );
    let ops = take(&mut b, "capability list_notes");
    example(
        &format!("record Note {{name:text;}} record SaveInput {{id:text;}} {ops}"),
        &format!(
            r#"uses list_notes, save_note, events; state filter:text=""; {}"#,
            take(&mut b, "resource rows")
        ),
    );
    let import = take(&mut b, "import { Panel");
    compile(
        &format!(
            r#"app "Panel" {{ {import} layout workspace; actor demo {{view {{<Panel title="Welcome"></Panel>}} }} }}"#
        ),
        &[(
            "ui/panel.wodget",
            include_str!("../examples/developer-guide/ui/panel.wodget"),
        )],
    );
    // The other five fragments compose in tests/developer_guide.rs.
    for prefix in [
        "record Person",
        "state people",
        "component CountButton",
        "action increase",
        "view {",
    ] {
        take(&mut b, prefix);
    }
    assert!(b.iter().all(|(tag, _)| tag.starts_with("demo=")), "{b:?}");
}
