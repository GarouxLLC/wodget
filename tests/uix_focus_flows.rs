use wodget::{artifacts::Artifacts, check, parser, web, web::profile::Profile};
#[path = "support/drag_engine.rs"]
mod drag;
#[path = "support/uix_flow_rules.rs"]
mod flow_rules;

fn policy() -> check::Policy {
    serde_json::from_value(serde_json::json!({
        "schema_version":3,"data":{},"capabilities":{},
        "actors":{"main":{"reads":[],"uses":[]}}
    }))
    .unwrap()
}

fn source(view: &str) -> String {
    format!(
        r#"app "Automatic focus" {{layout workspace;
        actor main {{state secret:bool=true;state draft:text="";
            action noop(){{}}
            view {{{view}}}
        }}
    }}"#
    )
}

fn compiles(text: &str, policy: &check::Policy) -> Artifacts {
    let program = parser::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"));
    let checked = check::check_profile(&program, policy, Profile::Uix1)
        .unwrap_or_else(|error| panic!("{text}: {error}"));
    web::emit(&checked)
}

#[test]
fn views_with_automatic_focus_commands_compile_under_state_dependent_availability() {
    for view in [
        r#"<dialog aria-label="Modal" open={secret}></dialog>"#,
        r#"{#if secret}<input aria-label="Entry" autofocus="autofocus" bind:value={draft}>{/if}"#,
        r#"<section hidden={secret}><div focus-on-mount="true">Mount</div></section>"#,
        r#"<button id="anchor">Menu</button><aside anchor="anchor" popover={secret}><button>Item</button></aside>"#,
        r#"<form on:submit={noop()}><input aria-label="Entry" required="true" bind:value={draft}><button type="submit">Submit</button></form>"#,
    ] {
        let output = compiles(&source(view), &policy());
        assert!(output.files.contains_key("ir.json"));
        for removed in [
            "flow.json",
            "flow.svg",
            "flow-allowed.svg",
            "enforcement.json",
        ] {
            assert!(!output.files.contains_key(removed), "{view}: {removed}");
        }
    }
}

#[test]
fn dialogs_compile_under_state_dependent_membership_and_nesting() {
    for view in [
        r#"{#if secret}<dialog aria-label="Modal" open={true}></dialog>{/if}"#,
        r#"<section hidden={secret}><dialog aria-label="Modal" open={true}></dialog></section>"#,
        r#"<dialog aria-label="Outer" open={true}><dialog aria-label="Inner" open={secret}></dialog></dialog>"#,
        r#"<dialog aria-label="Modal" open={false}></dialog><p>{draft}</p>"#,
        r#"{#each [secret] as visible key text(visible)}<dialog aria-label="Modal" open={visible}></dialog>{/each}"#,
    ] {
        compiles(&source(view), &policy());
    }
}

#[test]
fn a_component_dialog_opened_by_a_prop_compiles() {
    let text = source("<Modal visible={secret}></Modal>").replace(
        "actor main",
        r#"
        component Modal {prop visible:bool;
            view {<dialog aria-label="Component modal" open={visible}></dialog>}}
        actor main"#,
    );
    compiles(&text, &policy());
}

#[test]
fn a_mount_focus_request_beside_a_foreign_dialog_grants_no_reads() {
    let text = source("<div focus-on-mount=\"true\">Mounted</div>").replace(
        "actor main",
        r#"actor other {state open:bool=true;
            view {<dialog aria-label="Other" open={open}></dialog>}}
        actor main"#,
    );
    let mut policy = policy();
    policy.actors.insert(
        "other".into(),
        check::ActorPolicy {
            reads: vec![],
            uses: vec![],
        },
    );
    let output = compiles(&text, &policy);
    let ir: serde_json::Value = serde_json::from_str(&output.files["ir.json"]).unwrap();
    assert!(
        ir["actors"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["reads"].as_array().unwrap().is_empty())
    );
}

#[test]
fn focus_targets_compile_under_state_dependent_availability() {
    for view in [
        r#"<button disabled={secret}>Target</button>"#,
        r#"<section hidden={secret}><button>Target</button></section>"#,
        r#"<section inert={secret}><div tabindex="0">Target</div></section>"#,
        r#"{#if secret}<button>Target</button>{/if}"#,
        r#"{#each [secret] as row key text(row)}<button>Target</button>{/each}"#,
        r#"<details open={secret}><summary>Details</summary><p>Content</p></details>"#,
        r#"<button class={if secret then "hidden" else "shown"}>Target</button>"#,
        r#"<input aria-label="Entry" bind:value={draft}>"#,
        r#"<p>{draft}</p>"#,
    ] {
        compiles(&source(view), &policy());
    }
}

#[test]
fn a_scroll_container_showing_state_compiles() {
    let text = source("<section class=\"scroll\"><p>{draft}</p></section>").replace(
        "layout workspace;",
        "layout workspace;style {.scroll{height:64px;overflow:auto;}}",
    );
    compiles(&text, &policy());
}

#[test]
fn shared_empty_availability_selectors_are_rejected() {
    for (rules, expected) in [
        (
            "div:empty ~ div button{display:none;} div:empty ~ div span{display:none;}",
            "UIX_STYLE_HOST_SELECTOR",
        ),
        (
            ".source:empty ~ .target button{display:none;} .source:empty ~ .target span{display:none;}",
            "UIX_STYLE_STATE",
        ),
    ] {
        for target in [
            "<button>Target</button>",
            "<span on:click={noop()}>Target</span>",
        ] {
            let text = source(target)
            .replace("layout workspace;", &format!("layout workspace;style {{{rules}}}"))
            .replace("actor main", r#"actor other {state flag:bool=false;view{{#if flag}<p>Present</p>{/if}}} actor main"#)
            .replace("action noop(){}", "state seen:number=0;action noop(){set seen=1;}");
            let mut policy = policy();
            policy.actors.insert(
                "other".into(),
                check::ActorPolicy {
                    reads: vec![],
                    uses: vec![],
                },
            );
            let program = parser::parse(&text).unwrap();
            let error = check::check_profile(&program, &policy, Profile::Uix1)
                .err()
                .unwrap();
            assert_eq!(error.code, expected);
        }
    }
}

// F1, native focus (the drag focus sink `native:focus:automatic:drag`). At
// `77c95bc` the fixture, with its state writes removed as here, was rejected
// when its drag data was private. It now compiles. The state writes are
// removed, so this test shows nothing about a state write.
#[test]
fn the_keyboard_drag_fixture_compiles_without_its_state_writes() {
    let mut source = drag::SOURCE.to_owned();
    for statement in [
        "set count=count+1;set last=item+\":\"+destination;",
        "set visible=false;",
        "set payload=\"changed\";",
        "set allow=false;",
        "set duplicate=true;",
        "set duplicate=false;",
    ] {
        assert!(source.contains(statement));
        source = source.replace(statement, "");
    }
    assert!(!source.contains("set "));
    compiles(&source, &drag::policy());
}

// F1, intermediate hops (binding to state, drag arguments, set of local
// state). What is typed at a named input is bound to the state the drag
// source carries, passed to the drop action as its `item` argument, stored in
// `last`, and sent. The rule from the input to the `publish` argument is
// violated by value. Counter-case: the same program whose drag source carries
// a constant, so only that dependency is removed. Test evidence for this
// shape only.
#[test]
fn a_typed_drag_value_is_followed_through_the_drop_action_and_state_into_a_capability() {
    let source = |value: &str| {
        let mut source = drag::SOURCE.to_owned();
        for (from, to) in [
            (
                "{layout workspace;",
                "{layout workspace;data out{value:text=\"\";}capability publish writes out.value;"
                    .to_owned(),
            ),
            (
                "actor main {",
                "actor main {uses publish;action send(){invoke publish(last);}".to_owned(),
            ),
            ("drag:value={payload}", format!("drag:value={{{value}}}")),
            (
                "<p class=\"last\">{last}</p>",
                "<p class=\"last\">{last}</p><input aria-label=\"Value\" input=\"typed\" bind:value={payload}><button class=\"send\" on:click={send()}>Send</button>"
                    .to_owned(),
            ),
        ] {
            assert_eq!(source.matches(from).count(), 1, "{from}");
            source = source.replace(from, &to);
        }
        source
    };
    let policy = flow_rules::publish_policy("text");
    let contract = flow_rules::site_to_argument("actor:main/typed", "publish");
    flow_rules::violates(
        &source("payload"),
        &policy,
        Profile::Uix1,
        &contract,
        wodget::flow_contract::vocabulary::DependencyKind::Value,
    );
    flow_rules::passes(&source("\"first\""), &policy, Profile::Uix1, &contract);
}
