#[path = "support/uix_recovery.rs"]
mod fixture;
#[path = "support/uix_flow_rules.rs"]
mod flow_rules;
use wodget::{check, flow_contract::vocabulary::DependencyKind, parser, web::profile::Profile};

fn gated(view: &str) -> String {
    format!(
        r#"app "Gated send"{{layout workspace;data out{{value:number=0;}}capability publish writes out.value;actor main{{uses publish;state secret:bool=true;state draft:text="";action send(){{invoke publish(1);}}action noop(){{}}view{{<input type="checkbox" aria-label="Gate" input="gate" bind:checked={{secret}}>{view}}}}}}}"#
    )
}
#[test]
fn recovery_compiles_both_execution_targets() {
    for static_mode in [false, true] {
        fixture::compile(fixture::SOURCE, static_mode).unwrap();
    }
}
#[test]
fn a_named_input_that_decides_whether_a_send_is_shown_violates_the_rule() {
    let policy = flow_rules::publish_policy("number");
    let contract = flow_rules::site_to_argument("actor:main/gate", "publish");
    flow_rules::violates(
        &gated(r#"{#if secret}<button on:click={send()}>Send</button>{/if}"#),
        &policy,
        Profile::Uix1,
        &contract,
        DependencyKind::Control,
    );
    // Counter-case: the same send shown under a condition the gate does not
    // decide; the named input and its state are unchanged.
    flow_rules::passes(
        &gated(r#"{#if draft==""}<button on:click={send()}>Send</button>{/if}"#),
        &policy,
        Profile::Uix1,
        &contract,
    );
}
// The same named input decides a render fault beside one of three controls:
// a button that sends, a bound text input, and a key listener with a native
// effect. Only the first has a send. A failed render withholds what the
// control does; the analysis does not follow what decides a render fault
// (limit 26 of docs/flow-contract-analysis.md), so the rule is reported as
// passed. This records the report for each shape; it does not say the shapes
// have no flow.
#[test]
fn a_render_fault_decided_by_a_named_input_is_reported_as_passed_beside_three_controls() {
    let policy = flow_rules::publish_policy("number");
    for control in [
        r#"<button on:click={send()}>Send</button>"#,
        r#"<input bind:value={draft}>"#,
        r#"<button on:keydown={noop()} event:keydown={prevent:true,stop:false}>Native effect</button>"#,
    ] {
        let source = gated(&format!(
            r#"<p>{{if secret then substring("x",-1,1) else "Safe"}}</p>{control}"#
        ));
        let parsed = parser::parse(&source).unwrap();
        check::check_profile(&parsed, &policy, Profile::Uix1).unwrap();
        flow_rules::passes(
            &source,
            &policy,
            Profile::Uix1,
            &flow_rules::site_to_argument("actor:main/gate", "publish"),
        );
    }
}
