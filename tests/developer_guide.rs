use std::{collections::BTreeMap, fs, path::Path};
use wodget::{
    check::Policy, flow_contract::vocabulary::DependencyKind, modules, web::profile::Profile,
};

#[path = "support/flow_contract.rs"]
mod contracts;

const APP: &str = include_str!("../examples/developer-guide/app.wodget");
const PANEL: &str = include_str!("../examples/developer-guide/ui/panel.wodget");
const POLICY: &str = include_str!("../examples/developer-guide/policy.json");
const CONTRACT: &str = include_str!("../examples/developer-guide/flow.contract.json");

fn sources(app: &str) -> BTreeMap<String, String> {
    [
        ("app.wodget".into(), app.into()),
        ("ui/panel.wodget".into(), PANEL.into()),
    ]
    .into()
}

#[test]
fn hello_world_published_files_compile_and_reject_bad_assignment() {
    let app = include_str!("../examples/hello-world/app.wodget");
    let policy = include_str!("../examples/hello-world/policy.json");
    let guide = include_str!("../docs/developers/hello-world.md").replace("\r\n", "\n");
    for source in [app, policy] {
        assert!(guide.contains(source.replace("\r\n", "\n").trim_end()));
    }
    let parsed_policy: Policy = serde_json::from_str(policy).unwrap();
    let files = [("app.wodget".into(), app.into())].into();
    let output = modules::link("app.wodget", &files)
        .unwrap()
        .compile(&parsed_policy, false)
        .unwrap();
    for path in [
        "index.html",
        "app.js",
        "app.css",
        "ir.json",
        "flow-contract.evidence.json",
    ] {
        assert!(output.files.contains_key(path), "missing {path}");
    }
    // A2: the flow graph the guide used to point at is not emitted.
    assert!(!output.files.contains_key("flow.json"));
    let invalid = app.replace("set count = count + 1;", "set count = \"two\";");
    assert_ne!(app, invalid);
    let files = [("app.wodget".into(), invalid)].into();
    assert!(
        modules::link("app.wodget", &files)
            .unwrap()
            .check(&parsed_policy)
            .is_err()
    );
}

#[test]
fn language_tour_value_component_and_template_fragments_compose() {
    let guide = include_str!("../docs/developers/language-tour.md").replace("\r\n", "\n");
    let blocks: Vec<_> = guide
        .split("```wodget\n")
        .skip(1)
        .map(|rest| rest.split("```").next().unwrap())
        .collect();
    let fragment = |prefix| blocks.iter().find(|text| text.starts_with(prefix)).unwrap();
    let policy: Policy = serde_json::from_value(serde_json::json!({
        "schema_version":3,"data":{},"capabilities":{},
        "actors":{"demo":{"reads":[],"uses":[]}}
    }))
    .unwrap();
    let component = format!(
        "app \"Component tour\" {{layout workspace;{} actor demo {{state count:number=0;{}}}}}",
        fragment("component CountButton"),
        fragment("action increase")
    );
    let values = format!(
        "app \"Value tour\" {{layout workspace;{} actor demo {{{} state query:text=\"\";action choose(person:Person){{set selected=person;}}{}}}}}",
        fragment("record Person"),
        fragment("state people"),
        fragment("view {")
    );
    for source in [component, values] {
        let files = [("app.wodget".into(), source)].into();
        modules::link("app.wodget", &files)
            .unwrap()
            .compile(&policy, false)
            .unwrap();
    }
}

#[test]
fn tutorial_compiles_and_published_source_blocks_match_the_runnable_files() {
    let policy: Policy = serde_json::from_str(POLICY).unwrap();
    let out = modules::link("app.wodget", &sources(APP))
        .unwrap()
        .compile(&policy, false)
        .unwrap();
    for file in [
        "index.html",
        "app.js",
        "app.css",
        "flow-contract.evidence.json",
        "modules.json",
    ] {
        assert!(out.files.contains_key(file), "missing {file}");
    }
    let tutorial = include_str!("../docs/developers/tutorial.md").replace("\r\n", "\n");
    for source in [APP, PANEL, POLICY, CONTRACT] {
        assert!(tutorial.contains(source.replace("\r\n", "\n").trim_end()));
    }
}

#[test]
fn hello_world_contract_keeps_the_typed_name_off_the_board() {
    // The guide publishes the contract, the program passes it, and the edits
    // the chapter suggests violate it only when the contract is given.
    let app = include_str!("../examples/hello-world/app.wodget").replace("\r\n", "\n");
    let policy_text = include_str!("../examples/hello-world/policy.json");
    let contract = include_str!("../examples/hello-world/flow.contract.json");
    let guide = include_str!("../docs/developers/hello-world.md").replace("\r\n", "\n");
    assert!(guide.contains(contract.replace("\r\n", "\n").trim_end()));
    let policy: Policy = serde_json::from_str(policy_text).unwrap();
    let link = |source: &str| {
        let files = [("app.wodget".into(), source.to_owned())].into();
        modules::link("app.wodget", &files).unwrap()
    };
    contracts::passed(&link(&app).program, &policy, Profile::Legacy, contract);
    let share = "invoke post(\"Someone clicked Add one \" + text(count) + \" times.\");";
    let post_name = "invoke post(\"Hello from \" + name + \"!\");";
    assert!(guide.contains(post_name));
    // Posting the greeting, which the guide also names, leaks through a derive.
    for edit in [post_name, "invoke post(greeting);"] {
        let source = app.replace(share, edit);
        assert_ne!(source, app);
        let linked = link(&source);
        linked.check(&policy).unwrap();
        let report = contracts::violated(&linked.program, &policy, Profile::Legacy, contract);
        assert_eq!(report.rules[0].id, "name_stays_off_the_board");
        assert_eq!(report.rules[0].dependency, Some(DependencyKind::Value));
    }
}

#[test]
fn tutorial_contract_rejects_payload_branch_and_interaction_gate() {
    // F1, invoke delivery into an operation: converted. The tutorial's rule is
    // a flow contract beside the source; the program compiles with or without
    // it, and each exercise edit violates it.
    let policy: Policy = serde_json::from_str(POLICY).unwrap();
    let linked = modules::link("app.wodget", &sources(APP)).unwrap();
    linked.check(&policy).unwrap();
    contracts::passed(&linked.program, &policy, Profile::Legacy, CONTRACT);
    for (source, kind) in [
        (
            APP.replace(
                "invoke post_message(announcement);",
                "invoke post_message(draft);",
            ),
            DependencyKind::Value,
        ),
        (
            APP.replace(
                "invoke post_message(announcement);",
                "if (draft == \"release\") { invoke post_message(\"A fixed sentence.\"); }",
            ),
            DependencyKind::Control,
        ),
        (
            APP.replace(
                "disabled={remaining < 0}",
                "disabled={draft == \"release\"}",
            ),
            DependencyKind::Control,
        ),
    ] {
        assert_ne!(source, APP);
        let linked = modules::link("app.wodget", &sources(&source)).unwrap();
        // Without the contract the edit is admitted: no flow rule is checked.
        linked.check(&policy).unwrap();
        let report = contracts::violated(&linked.program, &policy, Profile::Legacy, CONTRACT);
        assert_eq!(report.rules[0].id, "draft_stays_off_the_board");
        assert_eq!(report.rules[0].dependency, Some(kind));
    }
}

#[test]
fn tutorial_policy_does_not_allow_source_to_expand_reader_authority() {
    let policy: Policy = serde_json::from_str(POLICY).unwrap();
    let source = APP.replace("reads board;", "reads board, notebook;");
    let error = modules::link("app.wodget", &sources(&source))
        .unwrap()
        .check(&policy)
        .err()
        .expect("source cannot expand policy grants");
    assert_eq!(error.code, "READ_DENIED", "{error:?}");
}

#[test]
fn developer_guide_relative_links_resolve() {
    let root = Path::new("docs/developers");
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let content = fs::read_to_string(&path).unwrap();
        for rest in content.split("](").skip(1) {
            let target = rest.split(')').next().unwrap().split('#').next().unwrap();
            if target.is_empty() || target.contains("://") {
                continue;
            }
            assert!(root.join(target).exists(), "{}: {target}", path.display());
        }
    }
}
