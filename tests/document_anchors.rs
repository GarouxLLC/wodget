use wodget::{
    check::{self, Policy},
    parser,
    web::{self, profile::Profile},
};

fn policy() -> Policy {
    serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap()
}
fn source(declarations: &str, body: &str) -> String {
    format!(
        r#"app "Anchors" {{ layout workspace; actor main {{ ref at:element_ref<focusable>; state open:bool=true; {declarations} action close(){{set open=false;}} view {{<button ref={{at}}>Target</button>{body}}} }} }}"#
    )
}
fn code(src: &str) -> String {
    let p = parser::parse(src).unwrap();
    check::check_profile(&p, &policy(), Profile::Uix1)
        .err()
        .unwrap()
        .code
}
#[test]
fn element_anchor_selects_feature_and_ir() {
    let p=parser::parse(&source("",r#"<aside anchor={at} popover={open} on:cancel={close()} on:anchorlost={close()}><button>Inside</button></aside>"#)).unwrap();
    let policy = policy();
    let c = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let out = web::emit(&c);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 50);
    assert!(out.files["app.js"].contains("function anchorPreflight"));
    assert!(out.files["app.js"].contains("UIX-02.refs.anchors"));
}
#[test]
fn anchor_type_does_not_enter_data_or_computation() {
    for declaration in [
        "state a:anchor=null;",
        "derive a:anchor=at;",
        "action use(a:anchor){}",
    ] {
        assert_eq!(code(&source(declaration, "")), "TYPE", "{declaration}");
    }
    for declaration in [
        "record Box {value:anchor;}",
        "record Box {value:list<anchor>;}",
        "fn same(a:anchor)->anchor=a;",
    ] {
        let s = source("", "").replace("actor main", &format!("{declaration} actor main"));
        assert_eq!(code(&s), "TYPE", "{declaration}");
    }
    assert_eq!(
        code(&source("", r#"<div>{text(range_anchor(at,"x"))}</div>"#)),
        "TYPE"
    );
}
#[test]
fn anchors_require_controlled_popover_and_registered_reader() {
    assert_eq!(
        code(&source("", r#"<aside anchor={at}></aside>"#)),
        "DOM_POPOVER"
    );
    assert_eq!(
        code(&source("", r#"<aside on:anchorlost={close()}></aside>"#)),
        "DOM_POPOVER"
    );
    assert_eq!(
        code(&source(
            "",
            r#"<aside anchor={key_anchor(at,"x")} popover={open}></aside>"#
        )),
        "TYPE"
    );
    assert_eq!(
        code(&source(
            "ref reader:element_ref<reader>;",
            r#"<div ref={reader}></div>"#
        )),
        "REFERENCE_TYPE"
    );
}
#[test]
fn programs_without_anchors_do_not_emit_anchor_runtime() {
    let p = parser::parse(&source("", "<p>Plain</p>")).unwrap();
    let policy = policy();
    let out = web::emit(&check::check_profile(&p, &policy, Profile::Uix1).unwrap());
    assert!(!out.files["app.js"].contains("anchorBrands"));
    assert!(!out.files["app.js"].contains("UIX-02.refs.anchors"));
}

#[test]
fn document_anchor_example_compiles() {
    let files = [
        (
            "examples/document-interaction.wodget".into(),
            include_str!("../examples/document-interaction.wodget").into(),
        ),
        (
            "libraries/ui/anchored-popover.wodget".into(),
            include_str!("../libraries/ui/anchored-popover.wodget").into(),
        ),
    ]
    .into_iter()
    .collect();
    let linked = wodget::modules::link("examples/document-interaction.wodget", &files).unwrap();
    let policy =
        serde_json::from_str(include_str!("../examples/document-interaction-policy.json")).unwrap();
    let c = linked.check_profile(&policy, Profile::Uix1).unwrap();
    web::emit(&c);
}

#[test]
fn editor_selection_feature_is_independent_and_local() {
    let src = include_str!("../examples/uix-document-editor.wodget");
    let policy =
        serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json")).unwrap();
    for source in [
        src.to_owned(),
        src.replace(
            "anchor={selection_anchor(edit)}",
            "anchor={if bubble_open then selection_anchor(edit) else edit}",
        ),
    ] {
        let p = parser::parse(&source).unwrap();
        let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
        let output = web::emit(&checked);
        assert!(output.files["features.json"].contains("UIX-07.editor.anchors"));
        assert!(output.files["app.js"].contains("function anchorGeometry"));
    }
    for expression in [
        "selection_anchor(at)",
        "selection_anchor()",
        "selection_anchor(at, at)",
    ] {
        assert_eq!(
            code(&source(
                "",
                &format!("<aside anchor={{{expression}}} popover={{open}}></aside>")
            )),
            "TYPE"
        );
    }
    let forwarded=src.replace("selection_anchor(edit)","edit")
        .replace("  actor main {", "  component Forward { prop target:anchor; state open:bool=false; action toggle(){set open=!open;} view{<aside anchor={target} popover={open}><button on:click={toggle()}>Tools</button></aside>}}\n  actor main {")
        .replace("<h1>Project notebook</h1>","<Forward target={selection_anchor(edit)}></Forward><h1>Project notebook</h1>");
    let p = parser::parse(&forwarded).unwrap();
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    assert!(web::emit(&checked).files["features.json"].contains("UIX-07.editor.anchors"));
}

#[test]
fn editor_only_anchor_loss_tracks_retained_state_but_not_plain_popup_text() {
    use serde_json::json;
    for controlled in [false, true] {
        let mut src=include_str!("../fixtures/provider-neutral/legacy-sources/uix-document-editor.ifc").replace("\r\n","\n")
            .replace("  actor main {", "  capability post mutation(text)->text;\n  actor main { uses post; state secret:bool=false; action anchor_lost(){let v=await post(\"constant\");}")
            .replace("        <h1>Project notebook</h1>", "<input type=\"checkbox\" input=\"secret\" bind:checked={secret}><aside anchor={selection_anchor(edit)} popover={true} on:anchorlost={anchor_lost()}><p>{secret}</p><button>Tools</button></aside><h1>Project notebook</h1>");
        if controlled {
            src = src.replace(
                "reset_epoch: reset_epoch, images:",
                "reset_epoch: if secret then U64::literal(\"1\") else U64::literal(\"0\"), images:",
            );
        }
        let mut policy: serde_json::Value =
            serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json"))
                .unwrap();
        policy["actors"]["main"]["uses"]
            .as_array_mut()
            .unwrap()
            .push(json!("post"));
        policy["operations"]["post"] =
            json!({"kind":"mutation","input":"text","output":"text","binding":"post"});
        policy["providers"]["post"] = json!({"transport":"json","path":"/demo-api/post"});
        let policy = serde_json::from_value(policy).unwrap();
        let p = parser::parse(&src).unwrap();
        let contract = flow_contract::contract(
            vec![
                flow_contract::input("s", "actor:main/secret"),
                flow_contract::argument("p", "post", json!([])),
            ],
            &[("retained", "s", "p")],
        );
        if controlled {
            flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
        } else {
            flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
        }
    }
}

#[test]
fn forwarding_conditional_and_formatter_preserve_anchor_type() {
    let src=source("ref other:element_ref<element>;",r#"<div ref={other}></div><Relay at={if open then at else other} open={open}><fill name="content"><button>Action</button></fill></Relay>"#)
        .replace("actor main",r#"component Relay {prop at:anchor;prop open:bool;slot content;view{<aside anchor={at} popover={open}><slot name="content"></slot></aside>}} actor main"#);
    let formatted = wodget::language::formatter::format(&src).unwrap();
    assert_eq!(
        wodget::language::formatter::format(&formatted).unwrap(),
        formatted
    );
    let p = parser::parse(&formatted).unwrap();
    check::check_profile(&p, &policy(), Profile::Uix1).unwrap();
    let src=source("",r#"<Relay at={at}><fill name="content" let:target="target"><aside anchor={target} popover={open}>Popover</aside></fill></Relay>"#)
        .replace("actor main",r#"component Relay {prop at:anchor;slot content(target:anchor);view{<slot name="content" target={at}></slot>}} actor main"#);
    let p = parser::parse(&src).unwrap();
    check::check_profile(&p, &policy(), Profile::Uix1).unwrap();
}

#[test]
fn obvious_anchor_cycles_fail_before_emission() {
    let src = source(
        "ref own:element_ref<element>;",
        r#"<aside anchor={own} popover={open}><div ref={own}>Cycle</div></aside>"#,
    );
    assert_eq!(code(&src), "TYPE");
    let src = source(
        "ref one:element_ref<element>;ref two:element_ref<element>;",
        r#"<aside ref={one} anchor={two} popover={open}></aside><aside ref={two} anchor={one} popover={open}></aside>"#,
    );
    assert_eq!(code(&src), "TYPE");
}

#[path = "support/flow_contract.rs"]
mod flow_contract;
#[test]
fn anchor_mount_and_popup_keyboard_eligibility_are_control_dependencies() {
    use serde_json::json;
    for (controlled, view) in [
        (
            true,
            r#"<aside anchor={at} popover={open} on:anchorlost={send()}><button disabled={secret}>Inside</button></aside>"#,
        ),
        (
            true,
            r#"<aside anchor={at} popover={open}>{#if secret}<button>Inside</button>{/if}</aside>"#,
        ),
        (
            false,
            r#"<aside anchor={at} popover={open}><p>{secret}</p><button>Inside</button></aside>"#,
        ),
    ] {
        let src=source("state secret:bool=false;",view)
            .replace("actor main", "capability post mutation(text)->text;actor main")
            .replace("ref at:", "uses post;action send(){let result=await post(\"constant\");}ref at:")
            .replace("<button ref=", "<input type=\"checkbox\" input=\"secret\" bind:checked={secret}><button on:click={send()} ref=");
        let p = parser::parse(&src).unwrap();
        let mut policy = serde_json::to_value(policy()).unwrap();
        policy["actors"]["main"]["uses"] = json!(["post"]);
        policy["operations"] =
            json!({"post":{"kind":"mutation","input":"text","output":"text","binding":"post"}});
        policy["providers"] = json!({"post":{"transport":"json","path":"/demo-api/post"}});
        let policy = serde_json::from_value(policy).unwrap();
        let contract = flow_contract::contract(
            vec![
                flow_contract::input("s", "actor:main/secret"),
                flow_contract::argument("p", "post", json!([])),
            ],
            &[("anchor", "s", "p")],
        );
        if controlled {
            flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
        } else {
            flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
        }
    }
}

#[test]
fn reader_revision_key_membership_and_target_control_loss_but_css_geometry_does_not() {
    use serde_json::json;
    for (kind, controlled) in [
        ("revision", true),
        ("key", true),
        ("target", true),
        ("paint", false),
        ("host_paint", false),
    ] {
        let original = include_str!("../fixtures/document-anchors/reader-base.ifc");
        let prefix = &original[..original.find("  actor main {").unwrap()];
        let mut src = format!(
            "{prefix}{}",
            r#"
        capability post mutation(text)->text;
        actor main {uses reader,load,post;ref host:element_ref<reader>;state secret:bool=false;state revision:number=0;
        state current:option<document>=null;state empty:list<document>=[];state decorations:list<Decoration>=[];
        derive snapshots:list<document>=match(current){Some(v)=>[v];None=>empty;};
        resource initial:Loaded=load(LoadInput{large:false}) ready loaded;
        action loaded(v:Loaded){set current=v.document;}action reader_event(v:ReaderEvent){}action lost(){let reply=await post("constant");}
        view {<input type="checkbox" input="secret" bind:checked={secret}>
        <aside anchor={key_anchor(host, "selected")} popover={true} on:anchorlost={lost()}><p>Related</p></aside>
        {#each snapshots as snapshot key "current"}<host ref={host} capability="reader" value={ReaderInput{revision:text(revision), decorations:decorations, scroll:null,document:snapshot,images:[],references:[],interactive:true,style:DocumentStyle{root:"",paragraph:"",heading:"",list:"",table:"",cell:"",code:"",image:"",reference:"",selection:""}}} on:event={reader_event(event)}></host>{/each}}
        }}"#
        );
        src=match kind {
            "revision"=>src.replace("revision:text(revision), decorations:","revision:if secret then \"a\" else \"b\", decorations:"),
            "key"=>src.replace("decorations:decorations,", "decorations:map(decorations, d => Decoration{key:if secret then \"a\" else d.key,range:d.range,class:d.class}),"),
            "host_paint"=>src.replace("  style {", "  style {.a {color:#ff0000;} .b {color:#0000ff;}").replace("{#each snapshots", "<div class={if secret then \"a\" else \"b\"}>{#each snapshots").replace("</host>{/each}", "</host>{/each}</div>"),
            "target"=>src.replace("key_anchor(host, \"selected\")", "key_anchor(host, if secret then \"a\" else \"b\")"),
            _=>src.replace("<p>Related</p>", "<p class={if secret then \"a\" else \"b\"}>Related</p>"),
        };
        let p = parser::parse(&src).unwrap();
        let mut policy: serde_json::Value =
            serde_json::from_str(include_str!("../examples/document-interaction-policy.json"))
                .unwrap();
        policy["actors"]["main"]["uses"] = json!(["reader", "load", "post"]);
        policy["operations"]["post"] =
            json!({"kind":"mutation","input":"text","output":"text","binding":"post"});
        policy["providers"]["post"] = json!({"transport":"json","path":"/demo-api/post"});
        let policy = serde_json::from_value(policy).unwrap();
        let contract = flow_contract::contract(
            vec![
                flow_contract::input("s", "actor:main/secret"),
                flow_contract::argument("p", "post", json!([])),
            ],
            &[("semantic", "s", "p")],
        );
        if controlled {
            flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
        } else {
            flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
        }
    }
}

#[test]
fn anchor_rejection_fixtures_and_wrong_host_diagnostics() {
    for source in [
        include_str!("../fixtures/document-anchors/state.ifc"),
        include_str!("../fixtures/document-anchors/derive.ifc"),
        include_str!("../fixtures/document-anchors/function.ifc"),
        include_str!("../fixtures/document-anchors/action.ifc"),
        include_str!("../fixtures/document-anchors/record.ifc"),
        include_str!("../fixtures/document-anchors/list.ifc"),
        include_str!("../fixtures/document-anchors/wrong-host.ifc"),
    ] {
        assert_eq!(code(source), "TYPE");
    }
    let p = parser::parse(include_str!("../fixtures/document-anchors/wrong-host.ifc")).unwrap();
    let policy = policy();
    let diagnostic = check::check_profile(&p, &policy, Profile::Uix1)
        .err()
        .unwrap();
    assert!(diagnostic.message.contains("reader hosts support"));
    assert!(diagnostic.message.contains("editor hosts support"));
}
