#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    check::Policy,
    compile,
    flow_contract::{analysis::Report, vocabulary::DependencyKind},
    parser,
    render::reconcile::{Patch, reconcile},
    web::profile::Profile,
};
fn dependency(report: &Report, rule: &str) -> Option<DependencyKind> {
    report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"))
        .dependency
}
fn policy() -> Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"value":"text"}}},"capabilities":{"publish":{"store":"out","field":"value"}},"actors":{"writer":{"reads":[],"uses":["publish"]}}}"#).unwrap()
}
fn source(component: &str, view: &str) -> String {
    format!(
        r#"app "Composition" {{ layout workspace; data out {{ value: text = ""; }} capability publish writes out.value; {component} actor writer {{ uses publish; state value: text = ""; action edit(next:text){{set value=next;}} action send(next:text){{invoke publish(next);}} view{{{view}}} }} }} "#
    )
}
const INPUT: &str = r#"component Input {prop value:text; event change:text; view{<input value={value} on:input={change(event.value)}>}}"#;
#[test]
fn native_editing_contracts_admit_text_controls_and_closed_focus_payloads() {
    for kind in [
        "text",
        "search",
        "email",
        "tel",
        "url",
        "date",
        "datetime-local",
        "time",
        "month",
        "week",
    ] {
        let view = format!(
            r#"<input type="{kind}" bind:value={{value}} on:focus={{edit(event.value)}} on:blur={{edit(event.value)}}>"#
        );
        assert!(compile(&source("", &view), &policy()).is_ok(), "{kind}");
    }
    for view in [
        r#"<input type="date" value={42} on:input={edit(event.value)}>"#,
        r#"<input bind:value={value} on:blur={edit(event.target)}>"#,
        r#"<div on:blur={edit(event.value)}></div>"#,
        r#"<input type="file" bind:value={value}>"#,
    ] {
        assert!(compile(&source("", view), &policy()).is_err(), "{view}");
    }
}
#[test]
fn reusable_views_have_checked_props_events_and_scoped_identity() {
    let a=compile(&source(INPUT,r#"<Input value={value} on:change={edit(event)}></Input><Input value="other" on:change={edit(event)}></Input>"#),&policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&a.files["ir.json"]).unwrap();
    assert!(ir["actors"][0]["view"][0].get("Scope").is_some());
    assert!(a.files["app.js"].contains("interactionPayload"));
}
#[test]
fn component_contracts_reject_mismatches_and_missing_fields() {
    for view in [
        r#"<Input value={42} on:change={edit(event)}></Input>"#,
        r#"<Input on:change={edit(event)}></Input>"#,
        r#"<Input value="a" on:unknown={edit(event)}></Input>"#,
        r#"<Input value="a"></Input>"#,
        r#"<Input value="a" on:change={edit(event)}><fill name="missing"><p>Oops</p></fill></Input>"#,
    ] {
        assert!(compile(&source(INPUT, view), &policy()).is_err(), "{view}");
    }
}
#[test]
fn definitions_cannot_capture_authority_or_hide_invalid_unused_templates() {
    for component in [
        r#"component Bad {view{<p>{value}</p>}}"#,
        r#"component Bad {prop value:bool;view{<p>{value + 1}</p>}}"#,
        r#"component Bad {prop value:text;view{<input bind:value={value}>}}"#,
        r#"component Bad {view{<Bad></Bad>}}"#,
        r#"component Bad {view{<Missing></Missing>}}"#,
    ] {
        assert!(
            compile(&source(component, "<p>ok</p>"), &policy()).is_err(),
            "{component}"
        );
    }
}
#[test]
fn nested_outputs_and_named_slots_keep_callers_lexical_scope() {
    let component = format!(
        r#"{INPUT} component Wrap {{prop label:text;event changed:text;slot children;slot footer;view{{<section><Input value={{label}} on:change={{changed(event)}}></Input><slot></slot><slot name="footer"></slot></section>}}}}"#
    );
    compile(&source(&component,r#"<Wrap label={value} on:changed={edit(event)}><p>{value}</p><fill name="footer"><button on:click={send(value)}>Send</button></fill></Wrap>"#),&policy()).unwrap();
}
#[test]
fn a_component_site_and_a_gating_prop_reach_the_publish_argument() {
    let policy = policy();
    let published = || flow_contract::argument("published", "publish", json!([]));
    // What is typed at a site inside the component comes back through the
    // component's event and is published.
    let typed = INPUT.replace(
        "<input value={value}",
        r#"<input input="typed" value={value}"#,
    );
    assert_ne!(typed, INPUT);
    let code = source(
        &typed,
        r#"<Input value={value} on:change={send(event)}></Input>"#,
    );
    compile(&code, &policy).unwrap();
    let report = flow_contract::violated(
        &parser::parse(&code).unwrap(),
        &policy,
        Profile::Legacy,
        &flow_contract::contract(
            vec![
                flow_contract::input("typed", "component:Input/typed"),
                published(),
            ],
            &[("typed_is_not_published", "typed", "published")],
        ),
    );
    assert_eq!(
        dependency(&report, "typed_is_not_published"),
        Some(DependencyKind::Value)
    );
    // Counter-case: the same named site, its event kept in local state, and a
    // separate button that publishes a constant.
    let code = source(
        &typed,
        r#"<Input value={value} on:change={edit(event)}></Input><button on:click={send("constant")}>Send</button>"#,
    );
    compile(&code, &policy).unwrap();
    flow_contract::passed(
        &parser::parse(&code).unwrap(),
        &policy,
        Profile::Legacy,
        &flow_contract::contract(
            vec![
                flow_contract::input("typed", "component:Input/typed"),
                published(),
            ],
            &[("typed_is_not_published", "typed", "published")],
        ),
    );
    // A prop computed from a site decides whether the slotted button, whose
    // handler publishes a constant, exists.
    let component =
        r#"component Gate {prop open:bool;slot children;view{{#if open}<slot></slot>{/if}}}"#;
    let code = source(
        component,
        r#"<input type="text" input="draft" bind:value={value}><Gate open={length(value)>0}><button on:click={send("constant")}>Send</button></Gate>"#,
    );
    compile(&code, &policy).unwrap();
    let report = flow_contract::violated(
        &parser::parse(&code).unwrap(),
        &policy,
        Profile::Legacy,
        &flow_contract::contract(
            vec![
                flow_contract::input("draft", "actor:writer/draft"),
                published(),
            ],
            &[("draft_does_not_gate_publishing", "draft", "published")],
        ),
    );
    assert_eq!(
        dependency(&report, "draft_does_not_gate_publishing"),
        Some(DependencyKind::Control)
    );
    // Counter-case: the same named site and the same component, opened by a
    // constant.
    let constant = code.replace("open={length(value)>0}", "open={true}");
    assert_ne!(constant, code);
    compile(&constant, &policy).unwrap();
    flow_contract::passed(
        &parser::parse(&constant).unwrap(),
        &policy,
        Profile::Legacy,
        &flow_contract::contract(
            vec![
                flow_contract::input("draft", "actor:writer/draft"),
                published(),
            ],
            &[("draft_does_not_gate_publishing", "draft", "published")],
        ),
    );
}
#[test]
fn event_payloads_are_closed_and_native_event_types_must_match() {
    for view in [
        r#"<input value={value} on:input={edit(event.target)}>"#,
        r#"<button on:keydown={edit(event)}>Key</button>"#,
        r#"<div on:input={edit(event.value)}></div>"#,
        r#"<svg><foreignObject></foreignObject></svg>"#,
    ] {
        assert!(compile(&source("", view), &policy()).is_err(), "{view}");
    }
}
#[test]
fn all_three_examples_compile_deterministically() {
    for (s, p) in [
        (
            include_str!("../examples/crm.wodget"),
            include_str!("../examples/crm-policy.json"),
        ),
        (
            include_str!("../examples/chat.wodget"),
            include_str!("../examples/chat-policy.json"),
        ),
        (
            include_str!("../examples/map.wodget"),
            include_str!("../examples/map-policy.json"),
        ),
    ] {
        let p: Policy = serde_json::from_str(p).unwrap();
        assert_eq!(compile(s, &p).unwrap().files, compile(s, &p).unwrap().files);
    }
}
#[test]
fn stream_contract_and_resource_effects_are_checked() {
    let source = include_str!("../examples/chat.wodget");
    let p: Policy = serde_json::from_str(include_str!("../examples/chat-policy.json")).unwrap();
    for s in [
        source.replace("respond stream(text)", "respond query(text)"),
        source.replace("cancel reply;", "cancel missing;"),
        source.replace(
            "set answer = answer + chunk.text;",
            "set request = chunk.text;",
        ),
        source.replace(
            "action stop() { cancel reply; }",
            "action stop() { await respond(draft); }",
        ),
    ] {
        assert!(compile(&s, &p).is_err());
    }
    let mut p = p;
    p.providers.get_mut("local_chat").unwrap().transport = wodget::providers::Transport::Json;
    assert!(compile(source, &p).is_err());
}
fn permutations(prefix: Vec<String>, left: Vec<String>, out: &mut Vec<Vec<String>>) {
    out.push(prefix.clone());
    for i in 0..left.len() {
        let mut next = prefix.clone();
        next.push(left[i].clone());
        let mut rest = left.clone();
        rest.remove(i);
        permutations(next, rest, out);
    }
}
#[test]
fn keyed_reference_model_exhausts_insert_delete_move_combinations() {
    let mut cases = vec![];
    permutations(
        vec![],
        ["a", "b", "c", "d"].map(String::from).to_vec(),
        &mut cases,
    );
    for old in &cases {
        for new in &cases {
            let patches = reconcile(old, new).unwrap();
            let mut actual = old.clone();
            for p in patches {
                match p {
                    Patch::Remove { key } => actual.retain(|k| k != &key),
                    Patch::Place { key, before, reuse } => {
                        assert_eq!(reuse, old.contains(&key));
                        actual.retain(|k| k != &key);
                        let at = before
                            .map(|b| actual.iter().position(|k| k == &b).unwrap())
                            .unwrap_or(actual.len());
                        actual.insert(at, key);
                    }
                }
            }
            assert_eq!(&actual, new);
            if old == new {
                assert!(reconcile(old, new).unwrap().is_empty());
            }
        }
    }
    assert!(reconcile(&[], &["x".into(), "x".into()]).is_err());
}
