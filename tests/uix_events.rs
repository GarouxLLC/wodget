#[path = "support/uix.rs"]
mod fixture;
#[path = "support/uix_flow_rules.rs"]
mod flow_rules;
use wodget::{
    check,
    flow_contract::vocabulary::DependencyKind,
    parser,
    web::profile::{Features, Profile},
};

fn policy_flow(view: &str) -> String {
    format!(
        r#"app "Policy flow"{{layout workspace;data out{{value:number=0;}}capability publish writes out.value;actor main{{uses publish;state secret:bool=true;state entry:text="";action send(){{invoke publish(1);}}action noop(){{}}view{{<input type="checkbox" aria-label="Gate" input="gate" bind:checked={{secret}}>{view}}}}}}}"#
    )
}

fn text_key_flow(view: &str) -> String {
    format!(
        r#"app "Text key flow"{{layout workspace;data out{{value:number=0;}}capability publish writes out.value;actor main{{uses publish;state secret:text="typed";state hidden:bool=true;state entry:text="";action send(){{invoke publish(1);}}action noop(){{}}view{{{view}}}}}}}"#
    )
}

#[test]
fn policies_are_closed_typed_and_feature_negotiated() {
    let view = r#"<button on:keydown={increment()} event:keydown={prevent:event.key=="ArrowDown" && !event.composing,stop:false}>Next</button>"#;
    let output = fixture::compile(view, Profile::Uix1).unwrap();
    let features: Features = serde_json::from_str(&output.files["features.json"]).unwrap();
    features.validate().unwrap();
    assert_eq!(
        features.required_features,
        vec![
            "UIX-01.core",
            "UIX-02.events",
            "UIX-02.key-time",
            "UIX-14.v1"
        ]
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&output.files["ir.json"]).unwrap()["schema_version"],
        38
    );
    assert!(fixture::compile(view, Profile::Legacy).is_err());
    for body in [
        "prevent:true",
        "stop:false",
        "prevent:true,stop:false,other:true",
        "prevent:true,prevent:false,stop:false",
        "prevent:1,stop:false",
        "prevent:increment(),stop:false",
    ] {
        let view =
            format!("<button on:keydown={{increment()}} event:keydown={{{body}}}>Next</button>");
        assert!(fixture::compile(&view, Profile::Uix1).is_err(), "{body}");
    }
    for view in [
        r#"<button event:keydown={prevent:true,stop:false}>No handler</button>"#,
        r#"<button on:click={increment()} event:click={prevent:true,stop:false}>Click</button>"#,
        r#"<button on:keydown={increment()} event:wheel={prevent:true,stop:false}>Wheel</button>"#,
    ] {
        assert!(fixture::compile(view, Profile::Uix1).is_err(), "{view}");
    }
}

#[test]
fn a_named_input_in_an_event_policy_or_a_listener_scope_violates_a_rule_to_the_send() {
    let policy = flow_rules::publish_policy("number");
    let contract = flow_rules::site_to_argument("actor:main/gate", "publish");
    for view in [
        r#"<button on:keydown={send()} event:keydown={prevent:secret,stop:false}>Send</button>"#,
        r#"<div on:click={send()}><button on:keydown={noop()} event:keydown={prevent:secret,stop:false}>Native activation</button></div>"#,
        r#"<div on:focuswithin={send()}>{#if secret}<input bind:value={entry}>{/if}</div>"#,
        r#"<div on:focuswithin={send()}><details open={secret}><summary>Open</summary><button>Target</button></details></div>"#,
        r#"<div on:keydown={send()}><button on:keydown={noop()} event:keydown={prevent:false,stop:secret}>Child</button></div>"#,
        r#"<div on:keydown={send()}>{#if secret}<button on:keydown={noop()} event:keydown={prevent:false,stop:true}>Child</button>{/if}</div>"#,
        r#"<div on:keydown={send()}><button disabled={secret} on:keydown={noop()} event:keydown={prevent:false,stop:true}>Child</button></div>"#,
        r#"<form on:submit={send()}><input bind:value={entry} on:keydown={noop()} event:keydown={prevent:secret,stop:false}><button type="submit">Submit</button></form>"#,
    ] {
        flow_rules::violates(
            &policy_flow(view),
            &policy,
            Profile::Uix1,
            &contract,
            DependencyKind::Control,
        );
    }
    // A constant policy, and policies with no send around them.
    for view in [
        r#"<button on:keydown={send()} event:keydown={prevent:false,stop:false}>Send</button>"#,
        r#"<button on:keydown={noop()} event:keydown={prevent:secret,stop:false}>Native effect only</button>"#,
        r#"{#if secret}<button on:keydown={noop()} event:keydown={prevent:true,stop:false}>Conditional policy</button>{/if}"#,
        r#"<input bind:value={entry} on:keydown={noop()} event:keydown={prevent:secret,stop:false}>"#,
    ] {
        flow_rules::passes(&policy_flow(view), &policy, Profile::Uix1, &contract);
    }
}

// The named input decides a render fault beside a focus listener that sends.
// The analysis does not follow what decides a render fault (limit 26 of
// docs/flow-contract-analysis.md), so the rule is reported as passed. This
// records the report for that shape; it does not say the shape has no flow.
#[test]
fn a_render_fault_decided_by_a_named_input_is_reported_as_passed_beside_a_focus_listener() {
    flow_rules::passes(
        &policy_flow(
            r#"<p>{if secret then substring("x",-1,1) else "safe"}</p><div on:focuswithin={send()}><input bind:value={entry}></div>"#,
        ),
        &flow_rules::publish_policy("number"),
        Profile::Uix1,
        &flow_rules::site_to_argument("actor:main/gate", "publish"),
    );
}

#[test]
fn conditional_descendants_do_not_change_handler_admission_in_either_profile() {
    let view =
        r#"<div on:keydown={increment()}>{#if enabled}<span>Conditional content</span>{/if}</div>"#;
    for profile in [Profile::Legacy, Profile::Uix1] {
        fixture::compile(view, profile).unwrap();
    }
}

#[test]
fn text_key_events_have_a_separate_closed_native_payload_and_feature() {
    let source = r#"app "Text keys" {layout workspace;actor main{
      state value:text="";action typed(event:TextKeyEvent){set value=event.value;}
      action key(event:KeyEvent){}view{
        <input bind:value={value} on:textkeydown={typed(event)}
          event:textkeydown={prevent:event.key.key=="Enter" && !event.key.composing,stop:false}>
        <textarea bind:value={value} on:textkeydown={key(event.key)}></textarea>
      }}}"#;
    let parsed = parser::parse(source).unwrap();
    let policy = fixture::policy();
    let checked = check::check_profile(&parsed, &policy, Profile::Uix1).unwrap();
    for output in [
        wodget::web::emit(&checked),
        wodget::web::static_execution::emit(&checked, None).unwrap(),
    ] {
        let features: Features = serde_json::from_str(&output.files["features.json"]).unwrap();
        features.validate().unwrap();
        assert!(
            features
                .required_features
                .contains(&"UIX-02.text-key".into())
        );
        assert!(
            features
                .required_features
                .contains(&"UIX-02.key-time".into())
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&output.files["ir.json"]).unwrap()["schema_version"],
            38
        );
        let mut invalid = features;
        invalid.profile = Profile::Legacy;
        assert!(invalid.validate().is_err());
    }
    assert!(check::check_profile(&parsed, &fixture::policy(), Profile::Legacy).is_err());
    for property in ["event.value", "event.target", "event.key.value"] {
        let bad = source.replace("key(event.key)", &format!("key({property})"));
        assert!(
            check::check_profile(
                &parser::parse(&bad).unwrap(),
                &fixture::policy(),
                Profile::Uix1
            )
            .is_err()
        );
    }
    for input_type in ["text", "search", "email", "tel", "url", "password"] {
        fixture::compile(
            &format!(
                "<input type=\"{input_type}\" bind:value={{text}} on:textkeydown={{increment()}}>"
            ),
            Profile::Uix1,
        )
        .unwrap();
    }
}

#[test]
fn text_key_event_owner_and_native_alias_rules_are_closed() {
    for view in [
        "<button on:textkeydown={increment()}>Wrong</button>",
        "<div on:textkeydown={increment()}>Wrong</div>",
        "<input type=\"number\" bind:value={amount} on:textkeydown={increment()}>",
        "<input type=\"checkbox\" bind:checked={enabled} on:textkeydown={increment()}>",
        "<select bind:value={text} on:textkeydown={increment()}><option value=\"one\">One</option></select>",
        "<input bind:value={text} on:keydown={increment()} on:textkeydown={increment()}>",
        "<input bind:value={text} on:textkeydown={increment()} event:keydown={prevent:true,stop:false}>",
        "<input bind:value={text} on:keydown={increment()} event:textkeydown={prevent:true,stop:false}>",
        "<input bind:value={text} on:textkeydown={increment()} event:textkeydown={prevent:event.key==\"Enter\",stop:false}>",
    ] {
        assert!(fixture::compile(view, Profile::Uix1).is_err(), "{view}");
    }
    // Ordinary key events keep their original payload; the live value is opt-in.
    assert!(
        fixture::compile(
            "<input bind:value={text} on:keydown={toggled(event.value==\"x\") }>",
            Profile::Uix1
        )
        .is_err()
    );
}

#[test]
fn a_named_text_input_violates_a_rule_to_a_send_from_a_text_key_event() {
    let policy = flow_rules::publish_policy("number");
    let typed = flow_rules::site_to_argument("actor:main/typed", "publish");
    let gate = flow_rules::site_to_argument("actor:main/gate", "publish");
    for view in [
        "<input input=\"typed\" bind:value={secret} on:textkeydown={send()}>",
        "<input input=\"typed\" bind:value={secret}><input value={secret} on:input={noop()} on:textkeydown={send()}>",
        "<input type=\"password\" input=\"typed\" bind:value={secret} on:textkeydown={send()}>",
    ] {
        flow_rules::violates(
            &text_key_flow(view),
            &policy,
            Profile::Uix1,
            &typed,
            DependencyKind::Control,
        );
    }
    for view in [
        "<input type=\"checkbox\" input=\"gate\" bind:checked={hidden}>{#if hidden}<input bind:value={entry} on:textkeydown={send()}>{/if}",
        "<input type=\"checkbox\" input=\"gate\" bind:checked={hidden}><input disabled={hidden} bind:value={entry} on:textkeydown={send()}>",
    ] {
        flow_rules::violates(
            &text_key_flow(view),
            &policy,
            Profile::Uix1,
            &gate,
            DependencyKind::Control,
        );
    }
    // A text key send on another input, and a policy with no send around it.
    for view in [
        "<input input=\"typed\" bind:value={secret}><input bind:value={entry} on:textkeydown={send()}>",
        "<input input=\"typed\" bind:value={secret} on:textkeydown={noop()} event:textkeydown={prevent:true,stop:false}>",
    ] {
        flow_rules::passes(&text_key_flow(view), &policy, Profile::Uix1, &typed);
    }
}

// A text key event that always stops, under an outer keydown listener that
// sends. Under labels the bound value was a dependency of the outer send.
// The analysis reports the rule as passed. This records the report for that
// shape; whether the shape has a flow was not determined here.
#[test]
fn a_stopped_text_key_event_under_a_keydown_send_is_reported_as_passed() {
    flow_rules::passes(
        &text_key_flow(
            "<div on:keydown={send()}><input input=\"typed\" bind:value={secret} on:textkeydown={noop()} event:textkeydown={prevent:false,stop:true}></div>",
        ),
        &flow_rules::publish_policy("number"),
        Profile::Uix1,
        &flow_rules::site_to_argument("actor:main/typed", "publish"),
    );
}

#[test]
fn text_key_payload_bounds_cover_bindings_controlled_values_and_constant_policies() {
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"scalars":{"Body":{"kind":"text","max_utf8_bytes":8192}},"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    for control in ["bind:value={body}", "value={body} on:input={noop()}"] {
        for handler in [
            "on:textkeydown={read(event.key.key)}",
            "on:textkeydown={read(event.value)}",
            "on:textkeydown={noop()} event:textkeydown={prevent:false,stop:false}",
        ] {
            let source = format!(
                r#"app "Long text"{{layout workspace;type Body=text{{max_utf8_bytes:8192;}};actor main{{state body:Body="";action noop(){{}}action read(value:text){{}}view{{<textarea {control} {handler}></textarea>}}}}}}"#
            );
            let error =
                check::check_profile(&parser::parse(&source).unwrap(), &policy, Profile::Uix1)
                    .err()
                    .unwrap();
            if control.starts_with("value=") {
                // Nominal long-text values are already outside the dynamic
                // value attribute's ordinary-text admission boundary.
                assert_eq!(error.code, "UIX_ATTRIBUTE_TYPE", "{error}");
                continue;
            }
            assert_eq!(error.code, "DOM_EVENT", "{error}");
            let bounded = source.replace("8192", "4096");
            let mut policy: check::Policy =
                serde_json::from_value(serde_json::to_value(&policy).unwrap()).unwrap();
            policy.scalars.insert(
                "Body".into(),
                wodget::values::Scalar::Text {
                    max_utf8_bytes: 4096,
                    max_utf16_units: None,
                },
            );
            check::check_profile(&parser::parse(&bounded).unwrap(), &policy, Profile::Uix1)
                .unwrap();
        }
    }
}
