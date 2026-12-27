#[path = "support/uix.rs"]
mod fixture;
use wodget::web::profile::{Features, Profile};

#[test]
fn live_region_warnings_distinguish_off_and_active_priorities() {
    for (element, expected) in [
        (r#"<p aria-live="off">Quiet</p>"#, false),
        (
            r#"<p aria-live={Priority::literal("off")}>Quiet</p>"#,
            false,
        ),
        (r#"<p role="button">Button</p>"#, false),
        (r#"<p role="status">Saved</p>"#, true),
        (
            r#"<p aria-live={if enabled then Priority::literal("polite") else Priority::literal("off")}>Status</p>"#,
            true,
        ),
    ] {
        let source = fixture::source(&format!("{{#if enabled}}{element}{{/if}}")).replace(
            "layout workspace;",
            r#"layout workspace; type Priority=enum{values:["off","polite"];};"#,
        );
        let program = wodget::parser::parse(&source).unwrap();
        let policy = fixture::policy();
        let out = wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap();
        assert_eq!(
            out.warnings
                .iter()
                .any(|warning| warning.code == "UIX_LIVE_REGION_CONDITIONAL"),
            expected,
            "{element}"
        );
    }
}

#[test]
fn slot_fallback_live_warnings_keep_conditional_context() {
    let source = r#"app "Fallback" {layout workspace;
      component Panel {slot content;
        view {<slot name="content"><p role="status">Saved</p></slot>}}
      actor main {state visible:bool=true; view {{#if visible}<Panel></Panel>{/if}}}
    }"#;
    let program = wodget::parser::parse(source).unwrap();
    let policy = fixture::policy();
    let checked = wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    assert!(
        checked
            .warnings
            .iter()
            .any(|warning| warning.code == "UIX_LIVE_REGION_CONDITIONAL")
    );
}

#[test]
fn live_region_types_roles_and_conditional_warnings() {
    for view in [
        r#"<div role="status" aria-live="polite" aria-atomic={enabled} aria-relevant="text additions">Saved</div>"#,
        r#"<div role="alert" aria-live="assertive">Failed</div>"#,
        r#"<div role="log" aria-relevant="all">History</div>"#,
    ] {
        fixture::compile(view, Profile::Uix1).unwrap();
    }
    for view in [
        r#"<div aria-live="loud">Message</div>"#,
        r#"<div aria-live={text}>Message</div>"#,
        r#"<div aria-atomic={text}>Message</div>"#,
        r#"<div aria-relevant="text text">Message</div>"#,
        r#"<div aria-relevant="all text">Message</div>"#,
        r#"<div role="status" aria-live="assertive">Message</div>"#,
        r#"<div role="alert" aria-live="off">Message</div>"#,
    ] {
        assert!(fixture::compile(view, Profile::Uix1).is_err(), "{view}");
    }
    fixture::compile(r#"<div aria-live="polite">Legacy</div>"#, Profile::Legacy).unwrap();
    let out = fixture::compile(
        r#"{#if enabled}<div><p role="status">Saved</p></div>{/if}"#,
        Profile::Uix1,
    )
    .unwrap();
    assert!(
        out.warnings
            .iter()
            .any(|w| w.code == "UIX_LIVE_REGION_CONDITIONAL")
    );
    let out = fixture::compile(
        r#"<p role="status">{#if enabled}Saved{/if}</p>"#,
        Profile::Uix1,
    )
    .unwrap();
    assert!(
        !out.warnings
            .iter()
            .any(|w| w.code == "UIX_LIVE_REGION_CONDITIONAL")
    );
}

#[test]
fn profile_metadata_is_closed_and_versioned() {
    let out = fixture::compile("<p>Legacy</p>", Profile::Legacy).unwrap();
    let features: Features = serde_json::from_str(&out.files["features.json"]).unwrap();
    features.validate().unwrap();
    assert!(features.required_features.is_empty());
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out.files["ir.json"]).unwrap()["schema_version"],
        38
    );
    assert!(Profile::parse("web-uix-2").is_err());
    let mut features = features;
    features.required_features.push("UIX-03.v1".into());
    assert!(features.validate().is_err());
    assert!(
        serde_json::from_str::<Features>(
            r#"{"schema_version":1,"profile":"web-legacy","required_features":[],"extra":true}"#
        )
        .is_err()
    );
}
#[test]
fn uix_types_aria_states_without_reinterpreting_legacy_text() {
    let legacy = "<button aria-expanded={text} on:click={toggle()}>Toggle</button>";
    fixture::compile(legacy, Profile::Legacy).unwrap();
    assert!(fixture::compile(legacy, Profile::Uix1).is_err());
    fixture::compile(
        "<button aria-expanded={enabled} on:click={toggle()}>Toggle</button>",
        Profile::Uix1,
    )
    .unwrap();
}
#[test]
fn native_attribute_admission_remains_closed() {
    for view in [
        "<input type=\"password\" bind:value={text}>",
        "<fieldset disabled={enabled}><legend>Name</legend><input type=\"text\" minlength=\"2\" maxlength=\"4\" bind:value={text}></fieldset>",
        "<progress value={amount} max=\"1\"></progress><meter value={amount}></meter>",
        "<pre><code>Example</code></pre><figure><figcaption>Caption</figcaption></figure>",
    ] {
        fixture::compile(view, Profile::Uix1).unwrap();
    }
    for view in [
        "<input type=\"file\" bind:value={text}>",
        "<input type=\"text\" indeterminate={enabled} bind:value={text}>",
        "<input type=\"text\" minlength=\"5\" maxlength=\"4\" bind:value={text}>",
        "<input type=\"text\" pattern=\".*\" bind:value={text}>",
        "<progress max=\"NaN\"></progress>",
    ] {
        assert!(fixture::compile(view, Profile::Uix1).is_err(), "{view}");
    }
}

#[test]
fn native_matrices_reject_bad_groups_roles_bounds_and_preserve_locations() {
    for view in [
        r#"<input type="radio" group="g" option={"same"} bind:selected={selected}><input type="radio" group="g" option={"same"} bind:selected={selected}>"#,
        r#"<input type="checkbox" role="textbox" bind:checked={enabled}>"#,
        r#"<button aria-checked="mixed" on:click={toggle()}>Wrong role</button>"#,
        r#"<div><summary>Wrong parent</summary></div>"#,
        r#"<input type="date" min="2023-02-29" bind:value={text}>"#,
        r#"<input type="time" min="24:00" bind:value={text}>"#,
        r#"<input type="text" autocomplete="home name" bind:value={text}>"#,
    ] {
        assert!(fixture::compile(view, Profile::Uix1).is_err(), "{view}");
    }
    for view in [
        r#"<input type="date" min="2024-02-29" max="2024-12-31" step="1" bind:value={text}>"#,
        r#"<input type="time" min="09:00" max="17:30" step="0.001" bind:value={text}>"#,
        r#"<input type="email" autocomplete="section-contact shipping work email" bind:value={text}>"#,
        r#"<input type="password" autocomplete="current-password" bind:value={text}>"#,
    ] {
        fixture::compile(view, Profile::Uix1).unwrap();
    }
    let e = fixture::compile(
        "\n<input type=\"text\" minlength=\"9\" maxlength=\"2\" bind:value={text}>",
        Profile::Uix1,
    )
    .err()
    .unwrap();
    assert!(e.line > 1);
    assert_eq!(e.column, 1);
    // F35: a state carries no label, so no warning names a "public" password.
    let warnings = fixture::compile(
        r#"<input type="password" bind:value={text}>"#,
        Profile::Uix1,
    )
    .unwrap()
    .warnings;
    assert!(
        warnings.iter().all(|w| !w.code.contains("PASSWORD")),
        "{:?}",
        warnings.iter().map(|w| &w.code).collect::<Vec<_>>()
    );
}

#[test]
fn select_options_preserve_nominal_enum_identity() {
    use wodget::{check, parser};
    let source = r#"app "Typed choices" {layout workspace;
      type Left=enum {values:["same"];};type Right=enum {values:["same"];};
      actor main {state chosen:list<Left>=[];view{<select multiple="true" bind:value={chosen}><option value={Right::literal("same")}>Same</option></select>}}
    }"#;
    let policy = fixture::policy();
    let program = parser::parse(source).unwrap();
    assert_eq!(
        check::check_profile(&program, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "UIX_SELECTION"
    );
    let program =
        parser::parse(&source.replace("value={Right::literal", "value={Left::literal")).unwrap();
    check::check_profile(&program, &policy, Profile::Uix1).unwrap();
}

#[test]
fn static_native_attributes_retain_the_ordinary_byte_ceiling() {
    let too_long = "x".repeat(4097);
    for view in [
        format!(r#"<progress aria-valuetext="{too_long}"></progress>"#),
        format!(
            r#"<select bind:value={{text}}><optgroup label="{too_long}"><option value="a">A</option></optgroup></select>"#
        ),
    ] {
        assert_eq!(
            fixture::compile(&view, Profile::Uix1).err().unwrap().code,
            "VALUE_SIZE"
        );
    }
}

#[test]
fn native_builtins_do_not_reserve_legacy_user_type_names() {
    use wodget::{check, modules, parser};
    for name in [
        "ToggleEvent",
        "FormValidationEvent",
        "FormValidationIssue",
        "FocusEvent",
    ] {
        let source = format!(
            r#"app "Legacy type" {{layout workspace;record {name}{{value:text;}} actor main{{state v:{name}={{value:"legacy"}};view{{<p>{{v.value}}</p>}}}}}}"#
        );
        let program = parser::parse(&source).unwrap();
        let policy = fixture::policy();
        check::check_profile(&program, &policy, Profile::Legacy).unwrap();
        assert!(check::check_profile(&program, &policy, Profile::Uix1).is_err());
        let source = source.replace("v.value", "v.open");
        let program = parser::parse(&source).unwrap();
        assert_eq!(
            check::check_profile(&program, &policy, Profile::Legacy)
                .err()
                .unwrap()
                .code,
            "UNKNOWN_FIELD"
        );
    }
    let files=std::collections::BTreeMap::from([
        ("app.ifc".into(),r#"app "Legacy imported type" {import {ToggleEvent} from "./types.ifc";layout workspace;actor main {state v:ToggleEvent={value:"kept"};view{<p>{v.value}</p>}}}"#.into()),
        ("types.ifc".into(),"module {export record ToggleEvent{value:text;}}".into()),
    ]);
    modules::link("app.ifc", &files)
        .unwrap()
        .check_profile(&fixture::policy(), Profile::Legacy)
        .unwrap();
    let source = r#"app "Unselected builtin" {layout workspace;actor main{state v:ToggleEvent={open:false};view{<p>{v.open}</p>}}}"#;
    let program = parser::parse(source).unwrap();
    let policy = fixture::policy();
    assert!(check::check_profile(&program, &policy, Profile::Legacy).is_err());
    check::check_profile(&program, &policy, Profile::Uix1).unwrap();
}

/// F1 (was `native_visibility_and_form_validity_control_capability_effects`).
/// At `77c95bc` each of the nine views was `FLOW_DENIED`, and none by row F8.
/// Eight were F1 invoke deliveries into an operation: a private state
/// (`secret`, or for the radio `private_choice`) decided by control whether
/// the `publish` invoke of `send` ran. The `select multiple` view with no send
/// was an F1 binding to state: `secret` decided by control the public state
/// the select binds. Every program now compiles. The invoke deliveries are a
/// contract rule from the named control to the capability argument: the gate
/// violates it, an unrelated control does not. The binding to state has no
/// endpoint and is reported passed. Test evidence only.
#[test]
fn a_contract_rule_follows_native_visibility_and_form_validity_into_a_capability() {
    use wodget::{
        check::{self, ContractOptions},
        flow_contract::{Contract, RuleStatus, vocabulary::DependencyKind},
        parser,
    };
    const GATE: &str = r#"<input type="checkbox" input="gate" bind:checked={secret}>"#;
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"value":"number"}}},"capabilities":{"publish":{"store":"out","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]}}}"#).unwrap();
    let contract = Contract::from_boundary(Some(
        r#"{"schema_version":1,"nodes":[
            {"id":"gate","kind":"source","endpoint":{"kind":"user_input","input":"actor:main/gate","field_path":[]}},
            {"id":"other","kind":"source","endpoint":{"kind":"user_input","input":"actor:main/other","field_path":[]}},
            {"id":"publish","kind":"sink","endpoint":{"kind":"capability_argument","capability":"publish","field_path":[]}}],
          "edges":[{"id":"r1","from":"gate","to":"publish","label":"forbid"},{"id":"r2","from":"other","to":"publish","label":"forbid"}]}"#,
    ))
    .unwrap();
    for (expected, view) in [
        (RuleStatus::Violated, format!(r#"{GATE}<div inert={{secret}}><button on:click={{send()}}>Send</button></div>"#)),
        (RuleStatus::Violated, format!(r#"{GATE}<div hidden={{secret}}><button on:click={{send()}}>Send</button></div>"#)),
        (RuleStatus::Violated, format!(r#"{GATE}<details open={{secret}} on:toggle={{send()}}><summary>Show</summary></details>"#)),
        (RuleStatus::Violated, r#"<form on:submit={send()}><input type="checkbox" input="gate" bind:checked={secret} required="true"><button type="submit">Send</button></form>"#.to_string()),
        (RuleStatus::Violated, r#"<form on:submit={noop()} on:invalid={send()}><input type="checkbox" input="gate" bind:checked={secret} required="true"><button type="submit">Send</button></form>"#.to_string()),
        (RuleStatus::Violated, r#"<input type="radio" input="gate" group="g" option={"one"} bind:selected={choice} on:change={send()}>"#.to_string()),
        (RuleStatus::Passed, format!(r#"{GATE}<select multiple={{secret}} bind:value={{choices}}><option value="a">A</option><option value="b">B</option></select>"#)),
        (RuleStatus::Violated, format!(r#"{GATE}<select multiple={{secret}} bind:value={{choices}} on:change={{send()}}><option value="a">A</option><option value="b">B</option></select>"#)),
        (RuleStatus::Violated, format!(r#"{GATE}<select value={{"a"}} on:change={{send()}}><option value="a">A</option><option value="b" disabled={{secret}}>B</option></select>"#)),
        (RuleStatus::Violated, format!(r#"{GATE}<select value={{"a"}} on:change={{send()}}><option value="a">A</option>{{#if !secret}}<option value="b">B</option>{{/if}}</select>"#)),
    ] {
        let source = format!(
            r#"app "Native flow" {{layout workspace;data out{{value:number=0;}}capability publish writes out.value;actor main{{uses publish;state secret:bool=true;state unrelated:bool=false;state choice:option<text>=null;state choices:list<text>=[];action send(){{invoke publish(1);}}action noop(){{}}view{{<input type="checkbox" input="other" bind:checked={{unrelated}}>{view}}}}}}}"#
        );
        let program = parser::parse(&source).unwrap();
        check::check_profile(&program, &policy, Profile::Uix1)
            .unwrap_or_else(|error| panic!("{view}: {error}"));
        let (rules, code) = match check::check_profile_with_contract(
            &program,
            &policy,
            Profile::Uix1,
            ContractOptions::new(&contract),
        ) {
            Ok(checked) => (checked.flow_contract().rules.clone(), None),
            Err(failure) => (
                failure
                    .report
                    .unwrap_or_else(|| panic!("{view}: {}", failure.diagnostic))
                    .rules
                    .clone(),
                Some(failure.diagnostic.code),
            ),
        };
        assert_eq!(rules[0].status, expected, "{view}");
        assert_eq!(rules[1].status, RuleStatus::Passed, "{view}");
        if expected == RuleStatus::Violated {
            assert_eq!(code.as_deref(), Some("FLOW_CONTRACT_VIOLATION"), "{view}");
            // `publish(1)` carries a constant: the gate only decides that it runs.
            assert_eq!(rules[0].dependency, Some(DependencyKind::Control), "{view}");
        } else {
            // F1 binding to state: the old veto here was on the bound state,
            // which is no endpoint.
            assert_eq!(code, None, "{view}");
        }
    }
}
