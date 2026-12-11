#[path = "support/uix_listbox.rs"]
mod fixture;
#[path = "support/uix_flow_rules.rs"]
mod flow_rules;

#[test]
fn listbox_is_an_ordinary_generic_component_with_versioned_key_metadata() {
    for static_mode in [false, true] {
        let out = fixture::compile(fixture::SOURCE, static_mode).unwrap();
        let features: wodget::web::profile::Features =
            serde_json::from_str(&out.files["features.json"]).unwrap();
        features.validate().unwrap();
        assert!(
            features
                .required_features
                .contains(&"UIX-02.key-time".into())
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&out.files["ir.json"]).unwrap()["schema_version"],
            56
        );
    }
}

#[test]
fn option_patterns_are_exhaustive_and_bind_the_declared_payload_type() {
    let source = r#"app "Option patterns" {
      layout workspace;
      fn fallback<T:Value>(value:option<T>,alternative:T)->T=match(value){Some(item)=>item;None=>alternative;};
      actor main {
        state value:option<number>=0;
        state result:number=99;
        action choose(){match(value){Some(item)=>{set result=item;}None=>{set result=-1;}}}
        view{<p>{fallback::<number>(value,42)}</p><button on:click={choose()}>Choose</button>}
      }
    }"#;
    fixture::compile(source, false).unwrap();
    for changed in [
        source.replace("None=>alternative;", ""),
        source.replace("Some(item)=>item", "Some=>alternative"),
        source.replace("None=>alternative", "None(item)=>alternative"),
        source.replace("Some(item)=>item", "Other(item)=>item"),
        source.replace(
            "Some(item)=>{set result=item;}",
            "Some(item)=>{set result=true;}",
        ),
        source.replace("None=>{set result=-1;}", ""),
    ] {
        assert!(fixture::compile(&changed, false).is_err());
    }
}

#[test]
fn option_slots_cannot_insert_interactive_descendants() {
    for markup in [
        "<button>Wrong</button>",
        "<span tabindex={0}>Wrong</span>",
        "<span focus-on-mount=\"true\">Wrong</span>",
        "<span on:click={clear()}>Wrong</span>",
    ] {
        let source = fixture::SOURCE.replace("<small> synthetic</small>", markup);
        assert_ne!(source, fixture::SOURCE);
        let error = fixture::compile(&source, false).err().unwrap();
        assert_eq!(error.code, "UIX_CONTENT", "{error}");
    }
}

#[test]
fn host_views_cannot_bypass_interactive_content_guards() {
    use wodget::{check, parser, web::profile::Profile};
    let policy: check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"records":{"CanvasPoint":{"id":"text","label":"text","x":"number","y":"number"},"CanvasScene":{"points":{"list":{"record":"CanvasPoint"}},"selected":"text"},"CanvasPick":{"id":"text"}},"capabilities":{},"actors":{"main":{"reads":[],"uses":["plot"]}},"operations":{"plot":{"binding":"plot","output":{"record":"CanvasPick"},"kind":"view","input":{"record":"CanvasScene"}}},"providers":{"plot":{"adapter":"canvas_points","transport":"host"}}}"#).unwrap();
    let source = r#"app "Host content" {layout workspace;
      record CanvasPoint{id:text;label:text;x:number;y:number;}
      record CanvasScene{points:list<CanvasPoint>;selected:text;}
      record CanvasPick{id:text;}
      capability plot view(CanvasScene)->CanvasPick;
      actor main{uses plot;action pick(){}view{
        <div><host capability="plot" value={CanvasScene{points:[],selected:""}} on:event={pick()}></host></div>
      }}}"#;
    check::check_profile(&parser::parse(source).unwrap(), &policy, Profile::Uix1).unwrap();
    let source = source
        .replace("<div>", "<div role=\"listbox\"><div role=\"option\">")
        .replace("</div>", "</div></div>");
    let error = check::check_profile(&parser::parse(&source).unwrap(), &policy, Profile::Uix1)
        .err()
        .unwrap();
    assert_eq!(error.code, "UIX_CONTENT", "{error}");
}

#[test]
fn a_named_input_violates_a_rule_through_an_option_match() {
    use wodget::{flow_contract::vocabulary::DependencyKind, web::profile::Profile};
    let policy = flow_rules::publish_policy("number");
    let contract = flow_rules::site_to_argument("actor:main/typed", "publish");
    let source = |body: &str| {
        format!(
            r#"app "Flow"{{layout workspace;data out{{value:number=0;}}capability publish writes out.value;actor main{{uses publish;state secret:option<number>=1;state typed:number=0;action take(){{set secret=if typed > 0 then typed else null;}}{body}}}}}"#
        )
        .replace(
            "@SITE@",
            r#"<input type="number" aria-label="Typed" input="typed" bind:value={typed}><button on:click={take()}>Take</button>"#,
        )
    };
    for body in [
        r#"action send(){match(secret){Some(value)=>{invoke publish(1);}None=>{invoke publish(0);}}}view{@SITE@<button on:click={send()}>Send</button>}"#,
        r#"action send(){invoke publish(match(secret){Some(value)=>1;None=>0;});}view{@SITE@<button on:click={send()}>Send</button>}"#,
    ] {
        flow_rules::violates(
            &source(body),
            &policy,
            Profile::Uix1,
            &contract,
            DependencyKind::Control,
        );
    }
    // A send that does not match on the option, and a tab order with no send.
    for body in [
        r#"action send(){invoke publish(1);}view{@SITE@<button on:click={send()}>Send</button>}"#,
        r#"view{@SITE@<div tabindex={if has_value(secret) then 0 else -1}>Focusable</div>}"#,
    ] {
        flow_rules::passes(&source(body), &policy, Profile::Uix1, &contract);
    }
}

#[test]
fn timed_key_payload_is_uix_only_and_feature_admission_is_closed() {
    use wodget::{
        check, parser,
        web::{
            self,
            profile::{Features, Profile},
        },
    };
    let policy: check::Policy =
        serde_json::from_str(include_str!("../examples/ui-listbox/policy.json")).unwrap();
    let source = r#"app "Key time"{layout workspace;actor main{state stamp:number=0;action key(value:number){set stamp=value;}view{<div tabindex="0" on:keydown={key(event.time_stamp)}>{stamp}</div>}}}"#;
    let program = parser::parse(source).unwrap();
    let output = web::emit(&check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let features: Features = serde_json::from_str(&output.files["features.json"]).unwrap();
    features.validate().unwrap();
    assert!(check::check_profile(&program, &policy, Profile::Legacy).is_err());
    let mut invalid = features.clone();
    invalid.profile = Profile::Legacy;
    assert!(invalid.validate().is_err());
    let mut duplicate = features;
    duplicate.required_features.push("UIX-02.key-time".into());
    duplicate.required_features.sort();
    assert!(duplicate.validate().is_err());
    let legacy = parser::parse(&source.replace("event.time_stamp", "length(event.key)")).unwrap();
    let out = web::emit(&check::check_profile(&legacy, &policy, Profile::Legacy).unwrap());
    assert!(!out.files["features.json"].contains("key-time"));
}
