use serde_json::json;
use wodget::{
    check,
    flow_contract::{RuleStatus, vocabulary::DependencyKind},
    parser, web,
    web::profile::Profile,
};
#[path = "support/flow_contract.rs"]
mod flow_contract;
#[path = "support/uix_modal_hosts.rs"]
mod hosts;

fn emitted(source: &str, policy: &check::Policy) -> wodget::artifacts::Artifacts {
    let program = parser::parse(source).unwrap_or_else(|error| panic!("{error}"));
    let checked = check::check_profile(&program, policy, Profile::Uix1)
        .unwrap_or_else(|error| panic!("{source}: {error}"));
    web::emit(&checked)
}

// A host event payload stored in actor state, beside automatic focus and the
// host's browser default, has no flow-contract endpoint. The programs compile
// and no label graph is emitted.
#[test]
fn host_event_payloads_compile_beside_automatic_focus() {
    for expression in [
        "event.id",
        "if event.id == \"a\" then prefix + \"A\" else prefix + \"B\"",
        "text(length(map([event.id], item => prefix + item)))",
    ] {
        let (source, policy) = hosts::event_payload(expression);
        assert_eq!(source.matches("<host capability").count(), 1);
        let source = source.replace(
            "<host capability",
            "<span focus-on-mount=\"true\">Ready</span><host capability",
        );
        let output = emitted(&source, &policy);
        assert!(output.files.contains_key("ir.json"));
        for removed in ["flow.json", "flow.svg", "flow-allowed.svg"] {
            assert!(!output.files.contains_key(removed), "{removed}");
        }
    }
}

// A host provider carries no path. The host views themselves compile beside a
// dialog another actor opens, with or without an effect in the callback.
#[test]
fn host_provider_paths_are_rejected_and_host_views_compile_beside_a_foreign_dialog() {
    for adapter in ["canvas_points", "shortcut", "relative_clock", "visibility"] {
        let (source, policy) = hosts::fixture(adapter);
        emitted(&source, &policy);
        emitted(
            &source.replace("action receive(){set count=count+1;}", "action receive(){}"),
            &policy,
        );
        let mut with_path: check::Policy =
            serde_json::from_value(serde_json::to_value(&policy).unwrap()).unwrap();
        with_path.providers.get_mut("operator_choice").unwrap().path = "/ignored".into();
        let program = parser::parse(&source).unwrap();
        let error = check::check_profile(&program, &with_path, Profile::Uix1)
            .err()
            .unwrap();
        assert_eq!(error.code, "PROVIDER_BINDING", "{adapter}: {error}");
    }
}

// HEAD's `modal_controls_follow_host_callbacks_into_reusable_behaviors`
// asserted that the label graph carried another actor's dialog into the state
// of a reusable behaviour through a host callback. Behaviour state is local
// state, which has no flow-contract endpoint (F1, local-state hop), so only
// the compile is kept.
#[test]
fn host_callbacks_compile_into_reusable_behaviors_beside_a_foreign_dialog() {
    let (source, policy) = hosts::fixture("shortcut");
    let source = source
        .replace(
            "actor main {uses chosen_name;state count:number=0;",
            r#"
        behavior Counter() {state value:number=0; output current:number=value;
            expose add;action add(){set value=value+1;}}
        actor main {uses chosen_name;
            use counter=Counter() lifetime actor {output current=count;action add=receive;}
        "#,
        )
        .replace("action receive(){set count=count+1;}", "");
    assert!(source.contains("use counter=Counter()"));
    emitted(&source, &policy);
}

#[test]
fn host_views_compile_under_state_dependent_input_and_membership() {
    let (base, policy) = hosts::fixture("shortcut");
    let base = base
        .replace(
            "state count:number=0;",
            "state count:number=0;state secret:bool=true;",
        )
        .replace("action receive(){set count=count+1;}", "action receive(){}");
    // Each chained replacement below changes the one host element.
    for pattern in ["<host capability", "</host>"] {
        assert_eq!(base.matches(pattern).count(), 1, "{pattern}");
    }
    for source in [
        base.replace("enabled:true", "enabled:secret"),
        base.replace("<host capability", "{#if secret}<host capability")
            .replace("</host>", "</host>{/if}"),
        base.replace(
            "<host capability",
            "<section hidden={secret}><host capability",
        )
        .replace("</host>", "</host></section>"),
        base.replace("<p class=\"count\">", "<p>{secret}</p><p class=\"count\">"),
    ] {
        assert_ne!(source, base);
        emitted(&source, &policy);
    }
}

fn policy() -> check::Policy {
    serde_json::from_value(json!({
        "schema_version":3,
        "data":{"out":{"fields":{"value":"number"}}},
        "capabilities":{"publish":{"store":"out","field":"value"}},
        "actors":{
            "main":{"reads":[],"uses":["publish"]},
            "modal_owner":{"reads":[],"uses":[]}
        }
    }))
    .unwrap()
}

// `gate` is the named input site that selects `secret` in `modal_owner`.
fn source(main: &str, modal: &str) -> String {
    format!(
        r#"app "Modal input controls" {{layout workspace;
        data out {{value:number=0;}} capability publish writes out.value;
        component Control {{ event send:bool;
            view {{<button on:click={{send(true)}}>Send</button>}}
        }}
        component Modal {{prop visible:bool;
            view {{<dialog aria-label="Modal" open={{visible}}><p>Modal</p></dialog>}}
        }}
        actor main {{uses publish;
            state saved:number=0;state entry:text="";
            action send() {{invoke publish(1);}}
            action save() {{set saved=1;}}
            action noop() {{}}
            view {{{main}}}
        }}
        actor modal_owner {{state secret:bool=true;
            view {{<input type="checkbox" aria-label="Gate" input="gate" bind:checked={{secret}}>{modal}}}}}
    }}"#
    )
}

const MODAL: &str = r#"<dialog aria-label="Modal" open={secret}><p>Modal</p></dialog>"#;

// The forbidden flow: what the `gate` site reports must not reach `publish`.
fn gate_to_publish() -> String {
    flow_contract::contract(
        vec![
            flow_contract::input("gate", "actor:modal_owner/gate"),
            flow_contract::argument("out", "publish", json!([])),
        ],
        &[("r1", "gate", "out")],
    )
}

fn control_violation(text: &str, policy: &check::Policy, contract: &str) {
    let program = parser::parse(text).unwrap_or_else(|error| panic!("{error}"));
    let report = flow_contract::violated(&program, policy, Profile::Uix1, contract);
    assert_eq!(
        flow_contract::status(&report, "r1"),
        RuleStatus::Violated,
        "{text}"
    );
    assert_eq!(
        report.rules[0].dependency,
        Some(DependencyKind::Control),
        "{text}"
    );
    // The same program compiles when no contract is supplied.
    check::check_profile(&program, policy, Profile::Uix1)
        .unwrap_or_else(|error| panic!("{text}: {error}"));
}

fn passed_rule(text: &str, policy: &check::Policy, contract: &str) {
    let program = parser::parse(text).unwrap_or_else(|error| panic!("{error}"));
    let report = flow_contract::passed(&program, policy, Profile::Uix1, contract);
    assert_eq!(
        flow_contract::status(&report, "r1"),
        RuleStatus::Passed,
        "{text}"
    );
}

// The host fixture of `uix_modal_hosts` with a callback that sends: `receive`
// invokes `publish`, and a checkbox at the input site `gate` of `modal_owner`
// selects `open`, the state that opens that actor's dialog. With `gate_opens`
// false the checkbox selects another state, so the dialog no longer depends
// on the gate and nothing else changes.
fn sending_host(adapter: &str, gate_opens: bool) -> (String, check::Policy) {
    let (mut source, policy) = hosts::fixture(adapter);
    let bound = if gate_opens { "open" } else { "other" };
    for (from, to) in [
        (
            "layout workspace;",
            "layout workspace;data out{value:number=0;}capability publish writes out.value;"
                .to_owned(),
        ),
        (
            "actor main {uses chosen_name;",
            "actor main {uses chosen_name,publish;".to_owned(),
        ),
        (
            "action receive(){set count=count+1;}",
            "action receive(){invoke publish(1);}".to_owned(),
        ),
        (
            "state open:bool=false;",
            "state open:bool=false;state other:bool=false;".to_owned(),
        ),
        (
            "<button class=\"show\"",
            format!(
                "<input type=\"checkbox\" aria-label=\"Gate\" input=\"gate\" bind:checked={{{bound}}}><button class=\"show\""
            ),
        ),
    ] {
        assert_eq!(source.matches(from).count(), 1, "{adapter}: {from}");
        source = source.replace(from, &to);
    }
    let mut policy = serde_json::to_value(&policy).unwrap();
    policy["data"] = json!({"out":{"fields":{"value":"number"}}});
    policy["capabilities"] = json!({"publish":{"store":"out","field":"value"}});
    policy["actors"]["main"]["uses"] = json!(["chosen_name", "publish"]);
    (source, serde_json::from_value(policy).unwrap())
}

// The forbidden flow: what the `gate` site reports must not reach the view
// argument of the host capability.
fn gate_to_view() -> String {
    flow_contract::contract(
        vec![
            flow_contract::input("gate", "actor:modal_owner/gate"),
            flow_contract::argument("shown", "chosen_name", json!([])),
        ],
        &[("r1", "gate", "shown")],
    )
}

// Successor of HEAD's
// `host_input_delivery_is_modal_controlled_but_view_publication_is_not` (F1,
// host delivery into an operation). A dialog in another actor, opened by the
// named input `gate`, decides whether a host callback that sends runs: the
// rule from `gate` to the `publish` argument is violated by control, and
// passed when the gate no longer opens the dialog. The view argument of the
// host capability does not depend on the dialog: the rule from `gate` to the
// `chosen_name` argument is passed. Test evidence for these shapes only.
#[test]
fn a_foreign_dialog_opened_by_a_named_input_decides_a_host_callback_but_not_its_view() {
    for adapter in ["canvas_points", "shortcut"] {
        let (source, policy) = sending_host(adapter, true);
        control_violation(&source, &policy, &gate_to_publish());
        passed_rule(&source, &policy, &gate_to_view());
        let (source, policy) = sending_host(adapter, false);
        passed_rule(&source, &policy, &gate_to_publish());
    }
}

// HEAD's `autonomous_host_callbacks_do_not_acquire_document_input_controls`
// asserted that the label graph gave a `relative_clock` or `visibility`
// callback no control dependency on another actor's open dialog. The contract
// analysis reports the opposite: the rule from `gate` to the `publish`
// argument is violated by control when the gate opens the dialog, and passed
// when it does not. This pins the report, which the stage record lists as a
// difference from the label analysis; it is not a statement about the flow.
#[test]
fn an_autonomous_host_callback_is_reported_as_decided_by_a_foreign_dialog() {
    for adapter in ["relative_clock", "visibility"] {
        let (source, policy) = sending_host(adapter, true);
        control_violation(&source, &policy, &gate_to_publish());
        passed_rule(&source, &policy, &gate_to_view());
        let (source, policy) = sending_host(adapter, false);
        passed_rule(&source, &policy, &gate_to_publish());
    }
}

#[test]
fn a_dialog_opened_by_a_named_input_decides_a_sibling_send_in_its_own_actor() {
    let main = |open: &str| {
        source(
            &format!(
                r#"<input type="text" aria-label="Entry" input="typed" bind:value={{entry}}><dialog aria-label="Own modal" open={{{open}}}></dialog><button on:click={{send()}}>Send</button>"#
            ),
            "<p>No modal</p>",
        )
    };
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("typed", "actor:main/typed"),
            flow_contract::argument("out", "publish", json!([])),
        ],
        &[("r1", "typed", "out")],
    );
    control_violation(&main(r#"entry == "x""#), &policy(), &contract);
    // A dialog the typed entry does not open decides nothing with it.
    let program = parser::parse(&main("saved > 0")).unwrap();
    let report = flow_contract::passed(&program, &policy(), Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
}

// HEAD's `background_query_and_ready_action_remain_independent_of_native_input`
// asserted that neither a resource request nor its ready action had a control
// dependency on another actor's dialog. Only the request has an endpoint: the
// rule from `gate` to the `fetch` argument is passed. A ready handler may only
// initialise local state (`RESOURCE_FEEDBACK` when it invokes a capability),
// so no rule can name what the ready action does, and that half has no
// contract successor (F1, local-state hop). This test follows no hop.
#[test]
fn a_resource_argument_does_not_depend_on_a_foreign_dialog() {
    let text = source("<p>Background</p>", MODAL)
        .replace("capability publish writes out.value;", "capability publish writes out.value; capability fetch query(number)->number;")
        .replace("actor main {uses publish;", "actor main {uses publish,fetch; resource loaded:number=fetch(0) ready receive; action receive(value:number){set saved=value;}");
    assert!(text.contains("resource loaded:number=fetch(0) ready receive;"));
    let mut authority = policy();
    authority
        .actors
        .get_mut("main")
        .unwrap()
        .uses
        .push("fetch".into());
    authority.operations.insert(
        "fetch".into(),
        serde_json::from_value(json!({
            "kind":"query","input":"number","output":"number","binding":"fetch"
        }))
        .unwrap(),
    );
    authority.providers.insert(
        "fetch".into(),
        serde_json::from_value(json!({
            "transport":"json","path":"/fetch"
        }))
        .unwrap(),
    );
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("gate", "actor:modal_owner/gate"),
            flow_contract::argument("asked", "fetch", json!([])),
        ],
        &[("r1", "gate", "asked")],
    );
    let program = parser::parse(&text).unwrap();
    let report = flow_contract::passed(&program, &authority, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
}

#[test]
fn a_foreign_dialog_opened_by_a_named_input_decides_every_kind_of_send() {
    for modal in [
        MODAL,
        r#"{#if secret}<dialog aria-label="Modal" open={true}></dialog>{/if}"#,
        r#"{#each [1,2] as key key key}<Modal visible={secret}></Modal>{/each}"#,
        r#"<section hidden={secret}><dialog aria-label="Modal" open={true}></dialog></section>"#,
    ] {
        for main in [
            r#"<button on:click={send()}>Send</button>"#,
            r#"<button on:keydown={send()}>Send</button>"#,
            r#"<button on:pointerup={send()}>Send</button>"#,
            r#"<form on:submit={send()}><button type="submit">Send</button></form>"#,
            r#"<Control on:send={send()}></Control>"#,
            r#"{#each [1,2] as key key key}<Control on:send={send()}></Control>{/each}"#,
            r#"<dialog aria-label="Other modal" open={true} on:cancel={send()}></dialog>"#,
        ] {
            control_violation(&source(main, modal), &policy(), &gate_to_publish());
        }
    }
}

// A bound control and an event policy beside a foreign dialog have no
// flow-contract endpoint: the programs compile. Neither program sends, so the
// `passed` report is vacuous: it says only that there is no send for the
// dialog to decide.
#[test]
fn bindings_and_event_policies_compile_beside_a_foreign_dialog() {
    for main in [
        r#"<input bind:value={entry}>"#,
        r#"<button on:keydown={noop()} event:keydown={prevent:true,stop:false}>No action effects</button>"#,
    ] {
        emitted(&source(main, MODAL), &policy());
        let program = parser::parse(&source(main, MODAL)).unwrap();
        let report = flow_contract::passed(&program, &policy(), Profile::Uix1, &gate_to_publish());
        assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
    }
}

#[test]
fn a_foreign_dialog_does_not_grant_reads_or_enter_the_actions_beside_it() {
    let output = emitted(
        &source(r#"<button on:click={save()}>Save</button>"#, MODAL),
        &policy(),
    );
    let ir: serde_json::Value = serde_json::from_str(&output.files["ir.json"]).unwrap();
    assert_eq!(ir["actors"][0]["name"], "main");
    assert!(ir["actors"][0]["reads"].as_array().unwrap().is_empty());
    assert!(
        !ir["actors"][0]["actions"]
            .to_string()
            .contains("modal_owner")
    );
}

// The first program has no send, so its `passed` report is vacuous. The
// second sends, beside a foreign view that shows the gated state with no
// dialog: the view does not decide the send.
#[test]
fn a_foreign_view_without_a_dialog_decides_no_send() {
    for (main, modal) in [
        ("<p>No action trigger</p>", MODAL),
        (
            r#"<button on:click={send()}>Send</button>"#,
            "<p>{secret}</p>",
        ),
    ] {
        let program = parser::parse(&source(main, modal)).unwrap();
        let report = flow_contract::passed(&program, &policy(), Profile::Uix1, &gate_to_publish());
        assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
    }
    // The legacy profile compiles the dialog program as before.
    let program =
        parser::parse(&source(r#"<button on:click={send()}>Send</button>"#, MODAL)).unwrap();
    check::check_profile(&program, &policy(), Profile::Legacy).unwrap();
}

// A foreign view that only shows the selected value beside a dialog that is
// never open. A rejected publication of that view could keep an older dialog
// open; the analysis does not follow what decides a render fault (limit 26 of
// docs/flow-contract-analysis.md), so the rule is reported as passed. This
// records the report for that shape; it does not say the shape has no flow.
#[test]
fn a_closed_foreign_dialog_beside_a_shown_value_is_reported_as_passed() {
    let program = parser::parse(&source(
        r#"<button on:click={send()}>Send</button>"#,
        r#"<dialog aria-label="Modal" open={false}></dialog><p>{secret}</p>"#,
    ))
    .unwrap();
    let report = flow_contract::passed(&program, &policy(), Profile::Uix1, &gate_to_publish());
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
}
