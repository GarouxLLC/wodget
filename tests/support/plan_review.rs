#![allow(dead_code)]
use serde_json::json;
use std::collections::BTreeMap;
use wodget::{
    artifacts::Artifacts,
    ast::Program,
    check::{self, Policy},
    modules::{self, LinkedProgram},
    web::{self, profile::Profile},
};

pub fn files() -> BTreeMap<String, String> {
    [
        (
            "libraries/ui/anchored-popover.wodget",
            include_str!("../../libraries/ui/anchored-popover.wodget"),
        ),
        (
            "examples/plan-review/app.wodget",
            include_str!("../../examples/plan-review/app.wodget"),
        ),
        (
            "examples/plan-review/document-contracts.wodget",
            include_str!("../../examples/plan-review/document-contracts.wodget"),
        ),
        (
            "examples/plan-review/theme.wodget",
            include_str!("../../examples/plan-review/theme.wodget"),
        ),
        (
            "libraries/ui/split-pane.wodget",
            include_str!("../../libraries/ui/split-pane.wodget"),
        ),
        (
            "libraries/ui/selection-toolbar.wodget",
            include_str!("../../libraries/ui/selection-toolbar.wodget"),
        ),
        (
            "libraries/ui/comment-composer.wodget",
            include_str!("../../libraries/ui/comment-composer.wodget"),
        ),
        (
            "libraries/ui/document-outline.wodget",
            include_str!("../../libraries/ui/document-outline.wodget"),
        ),
    ]
    .into_iter()
    .map(|(path, source)| (path.into(), source.into()))
    .collect()
}
pub fn linked() -> LinkedProgram {
    modules::link("examples/plan-review/app.wodget", &files()).unwrap()
}
pub fn policy(program: &Program) -> Policy {
    let actors: BTreeMap<_, _> = program
        .actors
        .iter()
        .map(|a| (&a.name, json!({"reads":a.reads,"uses":a.uses})))
        .collect();
    let records: BTreeMap<_, _> = program
        .records
        .iter()
        .map(|r| {
            (
                &r.name,
                r.fields
                    .iter()
                    .map(|f| (&f.name, &f.ty))
                    .collect::<BTreeMap<_, _>>(),
            )
        })
        .collect();
    let unions: BTreeMap<_, _> = program
        .unions
        .iter()
        .map(|u| {
            (
                &u.name,
                u.variants.iter().cloned().collect::<BTreeMap<_, _>>(),
            )
        })
        .collect();
    let data:BTreeMap<_,_>=program.data.iter().map(|d|(&d.name,json!({"fields":d.fields.iter().map(|f|(&f.name,&f.ty)).collect::<BTreeMap<_,_>>()}))).collect();
    let capabilities: BTreeMap<_, _> = program
        .capabilities
        .iter()
        .map(|c| (&c.name, json!({"store":c.store,"field":c.field})))
        .collect();
    let operations: BTreeMap<_, _> = program
        .operations
        .iter()
        .map(|op| {
            (
                &op.name,
                json!({"kind":op.kind,"input":op.input,"output":op.output,"binding":op.name}),
            )
        })
        .collect();
    let providers: BTreeMap<_, _> = program
        .operations
        .iter()
        .map(|op| {
            (
                &op.name,
                match op.name.as_str() {
                    "reader" => json!({"transport":"host","adapter":"document_reader_v2"}),
                    "copy" => json!({"transport":"host","adapter":"clipboard_write"}),
                    "load" => json!({"transport":"json","path":"/demo-api/review_version"}),
                    _ => panic!("unexpected fixture operation"),
                },
            )
        })
        .collect();
    serde_json::from_value(json!({"schema_version":3,"data":data,"capabilities":capabilities,"actors":actors,"records":records,"unions":unions,"scalars":program.scalars,"operations":operations,"providers":providers})).unwrap()
}
pub fn output() -> Artifacts {
    let linked = linked();
    let policy = policy(&linked.program);
    web::emit(&check::check_profile(&linked.program, &policy, Profile::Uix1).unwrap())
}
pub fn message_output() -> Artifacts {
    let linked = message_linked();
    let policy = policy(&linked.program);
    web::emit(&check::check_profile(&linked.program, &policy, Profile::Uix1).unwrap())
}
pub fn message_linked() -> LinkedProgram {
    let mut files = files();
    files.insert(
        "examples/message-workspace.wodget".into(),
        include_str!("../../examples/message-workspace.wodget").into(),
    );
    modules::link("examples/message-workspace.wodget", &files).unwrap()
}
