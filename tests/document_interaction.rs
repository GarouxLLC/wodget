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
fn reader_v2_admits_version_bound_ranges_and_keeps_legacy_source_isolated() {
    let p = reader_program(SOURCE);
    let policy = policy();
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let files = web::emit(&checked).files;
    assert!(files["app.js"].contains("hostAdapters.document_reader_v2="));
    assert!(files["app.js"].contains("documentInteraction?.prepare(fragment)"));
    let p = parser::parse(include_str!("../examples/uix-document-reader.wodget")).unwrap();
    let policy =
        serde_json::from_str(include_str!("../examples/uix-document-reader-policy.json")).unwrap();
    let files = web::emit(&check::check_profile(&p, &policy, Profile::Uix1).unwrap()).files;
    assert!(!files["app.js"].contains("documentInteraction"));
}
#[test]
fn reader_v2_rejects_configuration_and_wrong_adapter_contract() {
    let p = reader_program(SOURCE);
    let mut policy = policy();
    policy.providers.get_mut("reader").unwrap().configuration =
        Some(serde_json::json!({"html":true}));
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "HOST_SCHEMA"
    );
    policy.providers.get_mut("reader").unwrap().configuration = None;
    policy.providers.get_mut("reader").unwrap().adapter = Some("document_reader".into());
    // The shipped example's reader reference rejects the v1 adapter before its payload schema.
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "REFERENCE_TYPE"
    );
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

#[path = "support/flow_contract.rs"]
mod flow_contract;
#[test]
fn reader_scroll_controls_another_actors_visibility_event() {
    use serde_json::json;
    use wodget::flow_contract::RuleStatus;
    for controlled in [false, true] {
        let mut source=SOURCE.replace("  actor main {", "record Watch {enabled:bool;threshold:number;} record Visible {visible:bool;} capability seen view(Watch)->Visible;capability post mutation(text)->text;actor main {")
   .replace("    state revision:", "state secret:bool=false;state revision:")
   .replace("<section class=\"documents\">","<section class=\"documents\"><input type=\"checkbox\" input=\"secret\" bind:checked={secret}>")
   .replace("scroll: scroll",if controlled {"scroll:DocumentScroll{revision:text(revision),node:if secret then \"n0\" else \"n1\",request:\"jump\"}"}else{"scroll:DocumentScroll{revision:text(revision),node:\"n0\",request:\"jump\"}"});
        let end = source.rfind('}').unwrap();
        source.insert_str(end,"actor observer {uses seen,post;action observed(value:Visible){let result=await post(\"seen\");}view{<host capability=\"seen\" value={Watch{enabled:true,threshold:0}} on:event={observed(event)}></host>}}");
        let p = reader_program(&source);
        let mut policy = serde_json::to_value(policy()).unwrap();
        policy["records"]["Watch"] = json!({"enabled":"bool","threshold":"number"});
        policy["records"]["Visible"] = json!({"visible":"bool"});
        policy["actors"]["observer"] = json!({"reads":[],"uses":["seen","post"]});
        policy["operations"]["seen"] = json!({"kind":"view","input":{"record":"Watch"},"output":{"record":"Visible"},"binding":"seen"});
        policy["providers"]["seen"] = json!({"transport":"host","adapter":"visibility"});
        policy["operations"]["post"] =
            json!({"kind":"mutation","input":"text","output":"text","binding":"post"});
        policy["providers"]["post"] = json!({"transport":"json","path":"/demo-api/post"});
        let policy = serde_json::from_value(policy).unwrap();
        let contract = flow_contract::contract(
            vec![
                flow_contract::input("choice", "actor:main/secret"),
                flow_contract::argument("write", "post", json!([])),
            ],
            &[("scroll", "choice", "write")],
        );
        let report = if controlled {
            flow_contract::violated(&p, &policy, Profile::Uix1, &contract)
        } else {
            flow_contract::passed(&p, &policy, Profile::Uix1, &contract)
        };
        assert_eq!(
            flow_contract::status(&report, "scroll"),
            if controlled {
                RuleStatus::Violated
            } else {
                RuleStatus::Passed
            }
        );
    }
}
#[test]
fn selected_document_reaches_the_selection_handler_sink() {
    use serde_json::json;
    let source = SOURCE
        .replace(
            "  actor main {",
            "capability post mutation(text)->text;actor main {",
        )
        .replace("    uses load,", "    uses post,load,")
        .replace(
            "SelectionChanged(info) => {",
            "SelectionChanged(info) => {let reply=await post(value_or(info.text,\"\"));",
        );
    let p = reader_program(&source);
    let mut policy = serde_json::to_value(policy()).unwrap();
    policy["actors"]["main"]["uses"]
        .as_array_mut()
        .unwrap()
        .push(json!("post"));
    policy["operations"]["post"] =
        json!({"kind":"mutation","input":"text","output":"text","binding":"post"});
    policy["providers"]["post"] = json!({"transport":"json","path":"/demo-api/post"});
    let policy = serde_json::from_value(policy).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::result("loaded", "load", json!(["document"])),
            flow_contract::argument("write", "post", json!([])),
        ],
        &[("selection", "loaded", "write")],
    );
    flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
}

#[test]
fn editor_and_focus_changes_control_another_actors_reader_selection() {
    use serde_json::json;
    use wodget::ast;
    for path in ["input", "mount", "command", "focus", "native"] {
        for controlled in [false, true] {
            let mut source=include_str!("../examples/uix-document-editor.wodget").replace("\r\n","\n")
    .replace("    state current:","state secret:bool=false;state current:")
    .replace("<section class=\"editor-page\">","<section class=\"editor-page\"><input type=\"checkbox\" input=\"secret\" bind:checked={secret}>");
            match path {
    "input" if controlled=>source=source.replace("root: \"doc-root\"","root: if secret then \"doc-root\" else \"other-root\""),
    "mount"=>{source=source.replace("        {#each snapshots as snapshot key \"draft\"}", if controlled {"{#if secret}{#each snapshots as snapshot key \"draft\"}"}else{"{#if true}{#each snapshots as snapshot key \"draft\"}"}).replace("        {/each}","{/each}{/if}");},
    "command" if controlled=>source=source.replace("command: value","command: if secret then EditorCommand::toggle_strong() else EditorCommand::toggle_emphasis()"),
    "focus"=>source=source.replace("<h1>Project notebook</h1>",if controlled{"{#if secret}<button focus-on-mount=\"true\">Focus</button>{/if}"}else{"{#if true}<button focus-on-mount=\"true\">Focus</button>{/if}"}),
    _=>{}
   }
            if path == "native" {
                source = source.replace(
                    "capability=\"editor\"",
                    "input=\"editor_input\" capability=\"editor\"",
                );
            }
            let mut p = parser::parse(&source).unwrap();
            if path == "native" {
                p.actors[0]
                    .actions
                    .iter_mut()
                    .find(|a| a.name == "changed")
                    .unwrap()
                    .body
                    .clear();
            }
            let reader = reader_program(SOURCE);
            let wanted = [
                "DocumentPosition",
                "DocumentRange",
                "Decoration",
                "DocumentScroll",
                "DocumentSelection",
                "DocumentRevision",
                "SelectionProblem",
                "DecorationKey",
                "ReaderInput",
                "ReaderReady",
                "ReferenceKey",
                "LinkHref",
            ];
            for record in reader
                .records
                .iter()
                .filter(|r| wanted.contains(&r.name.as_str()))
            {
                if !p.records.iter().any(|r| r.name == record.name) {
                    p.records.push(record.clone());
                }
            }
            p.unions.push(
                reader
                    .unions
                    .iter()
                    .find(|u| u.name == "ReaderEvent")
                    .unwrap()
                    .clone(),
            );
            p.operations.push(
                reader
                    .operations
                    .iter()
                    .find(|op| op.name == "reader")
                    .unwrap()
                    .clone(),
            );
            let observer=parser::parse(r#"app "Selection observer" {layout workspace;capability post mutation(text)->text;
    actor observer {uses load,reader,post;state current:option<document>=null;state empty:list<document>=[];
     derive snapshots:list<document>=match(current){Some(v)=>[v];None=>empty;};
     resource initial:Loaded=load(LoadInput{large:false}) ready loaded;
     action loaded(v:Loaded){set current=v.document;}
     action event(e:ReaderEvent){match(e){SelectionCleared(v)=>{let reply=await post("cleared");}_=>{}}}
     view {{#each snapshots as snapshot key "reader"}<host capability="reader" value={ReaderInput{document:snapshot,images:[],references:[],interactive:true,revision:"r",decorations:[],scroll:null,style:DocumentStyle{root:"",paragraph:"",heading:"",list:"",table:"",cell:"",code:"",image:"",reference:"",selection:""}}} on:event={event(event)}></host>{/each}}
    }}"#).unwrap();
            p.operations.extend(observer.operations);
            p.actors.extend(observer.actors);
            let mut policy: Policy =
                serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json"))
                    .unwrap();
            for record in &p.records {
                policy.records.insert(
                    record.name.clone(),
                    record
                        .fields
                        .iter()
                        .map(|f| (f.name.clone(), f.ty.clone()))
                        .collect(),
                );
            }
            policy.unions.insert(
                "ReaderEvent".into(),
                p.unions
                    .iter()
                    .find(|u| u.name == "ReaderEvent")
                    .unwrap()
                    .variants
                    .iter()
                    .cloned()
                    .collect(),
            );
            let mut reader_policy = super_reader_policy();
            policy.operations.insert(
                "reader".into(),
                reader_policy.operations.remove("reader").unwrap(),
            );
            policy.providers.insert(
                "reader".into(),
                reader_policy.providers.remove("reader").unwrap(),
            );
            policy.operations.insert(
                "post".into(),
                check::OperationPolicy {
                    kind: ast::OperationKind::Mutation,
                    input: ast::Type::Text,
                    output: ast::Type::Text,
                    binding: "post".into(),
                    invalidates: vec![],
                },
            );
            policy.providers.insert(
                "post".into(),
                serde_json::from_value(json!({"transport":"json","path":"/demo-api/post"}))
                    .unwrap(),
            );
            policy.actors.insert(
                "observer".into(),
                serde_json::from_value(json!({"reads":[],"uses":["load","reader","post"]}))
                    .unwrap(),
            );
            let contract = flow_contract::contract(
                vec![
                    flow_contract::input(
                        "secret",
                        if path == "native" && controlled {
                            "actor:main/editor_input"
                        } else {
                            "actor:main/secret"
                        },
                    ),
                    flow_contract::argument("write", "post", json!([])),
                ],
                &[("selection", "secret", "write")],
            );
            let report = flow_contract::run(&p, &policy, Profile::Uix1, &contract);
            if controlled {
                let failure = report.unwrap_err();
                assert_eq!(
                    failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION",
                    "{path}: {}",
                    failure.diagnostic
                );
            } else {
                assert!(
                    report.is_ok(),
                    "{path}: {:?}",
                    report.err().map(|f| f.diagnostic)
                );
            }
        }
    }
}
fn super_reader_policy() -> Policy {
    policy()
}

#[test]
fn frozen_reader_baseline_does_not_install_anchor_runtime() {
    let p = parser::parse(include_str!("../fixtures/document-anchors/reader-base.ifc")).unwrap();
    let policy = policy();
    let out = web::emit(&check::check_profile(&p, &policy, Profile::Uix1).unwrap());
    assert!(!out.files["app.js"].contains("anchorBrands"));
    assert!(!out.files["features.json"].contains("UIX-02.refs.anchors"));
}
