#[path = "support/uix.rs"]
#[allow(dead_code)]
mod fixture;
#[path = "support/uix_flow_rules.rs"]
mod flow_rules;
use wodget::{
    Diagnostic,
    artifacts::Artifacts,
    check,
    flow_contract::vocabulary::DependencyKind,
    modules, parser,
    web::{
        self,
        profile::{Features, Profile},
    },
};

fn compile(component: &str, call: &str, profile: Profile) -> Result<Artifacts, Diagnostic> {
    let source =
        format!(r#"app "Defaults"{{layout workspace;{component} actor main{{view{{{call}}}}}}}"#);
    let program = parser::parse(&source)?;
    Ok(web::emit(&check::check_profile(
        &program,
        &fixture::policy(),
        profile,
    )?))
}

#[test]
fn defaults_are_typed_on_unused_definitions_and_feature_gated() {
    compile(r#"component Card{prop subtitle?:text;prop summary:text=value_or(subtitle,"none");view{<p>{summary}</p>}}"#,r#"<Card subtitle="text"></Card>"#,Profile::Uix1).unwrap();
    let component = r#"component Card{prop title:text;prop suffix:text=title+"!";prop optional?:number;prop count:option<number>=1;view{<p>{suffix}{has_value(optional)}{has_value(count)}</p>}}"#;
    let output = compile(component, r#"<Card title="Hello"></Card>"#, Profile::Uix1).unwrap();
    let features: Features = serde_json::from_str(&output.files["features.json"]).unwrap();
    features.validate().unwrap();
    assert_eq!(
        features.required_features,
        vec!["UIX-01.core", "UIX-05.defaults", "UIX-14.v1"]
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&output.files["ir.json"]).unwrap()["schema_version"],
        38
    );
    assert_eq!(
        compile(component, r#"<p>unused</p>"#, Profile::Legacy)
            .err()
            .unwrap()
            .code,
        "UIX_PROFILE"
    );
    for props in [
        "prop x:number=\"bad\";",
        "prop x:number=y;prop y:number=1;",
        "prop x:number=x;",
        "prop x:number=secret;",
        "prop x?:number=1;",
        "prop x:number=unknown();",
        "event changed:text=\"x\";",
    ] {
        let c = format!("component Card{{{props} view{{<p>unused</p>}}}}");
        assert!(
            compile(&c, "<p>unused</p>", Profile::Uix1).is_err(),
            "{props}"
        );
    }
    for call in [
        "<Card></Card>",
        "<Card title={1}></Card>",
        "<Card title=\"x\" extra={1}></Card>",
        "<Card title=\"x\" title=\"y\"></Card>",
    ] {
        assert!(compile(component, call, Profile::Uix1).is_err(), "{call}");
    }
}

const NESTED_DEFAULTS: &str = r#"app "Flow"{layout workspace;data out{value:text="";}capability publish writes out.value;
      component Inner{prop value:text;event send:text;view{<button on:click={send(value)}>Send</button>}}
      component Outer{prop source:text;prop first:text=source;prop second:text=first;event send:text;view{<Inner value={second} on:send={send(event)}></Inner>}}
      actor main{uses publish;state secret:text="s";action send(value:text){invoke publish(value);}view{<input type="text" aria-label="Typed" input="typed" bind:value={secret}><Outer source={secret} on:send={send(event)}></Outer>}}}"#;

fn ignored_default() -> String {
    NESTED_DEFAULTS
        .replace(
            "layout workspace;",
            "layout workspace;fn ignore(value:text)->text=\"fixed\";",
        )
        .replace("prop first:text=source;", "prop first:text=ignore(source);")
}

#[test]
fn a_named_input_violates_a_rule_through_defaults_and_nested_outputs() {
    let policy = flow_rules::publish_policy("text");
    let contract = flow_rules::site_to_argument("actor:main/typed", "publish");
    flow_rules::violates(
        NESTED_DEFAULTS,
        &policy,
        Profile::Uix1,
        &contract,
        DependencyKind::Value,
    );
    // Counter-case: the same program with only the named input's state
    // replaced by a constant where it is passed to `Outer`.
    assert_eq!(NESTED_DEFAULTS.matches("source={secret}").count(), 1);
    flow_rules::passes(
        &NESTED_DEFAULTS.replace("source={secret}", "source=\"fixed input\""),
        &policy,
        Profile::Uix1,
        &contract,
    );
}

// The named input is passed as a prop that a default ignores or that the
// caller overrides. Under labels each shape was vetoed, the overridden ones
// because a rejected prop value withholds the send. The analysis does not
// follow rejected values or render faults (limits 25 and 26 of
// docs/flow-contract-analysis.md) and reports the rule as passed. This
// records the reports; it does not say the shapes have no flow.
#[test]
fn a_named_input_that_a_default_ignores_or_a_caller_overrides_is_reported_as_passed() {
    let policy = flow_rules::publish_policy("text");
    let contract = flow_rules::site_to_argument("actor:main/typed", "publish");
    let ignored = ignored_default();
    let overridden = ignored.replace(
        "source={secret}",
        "source={secret} second=\"fixed override\"",
    );
    let span = |text: &str| {
        text.replace("<button ", "<span ")
            .replace("</button>", "</span>")
    };
    for text in [
        ignored.clone(),
        overridden.clone(),
        span(&overridden),
        span(&NESTED_DEFAULTS.replace(
            "source={secret}",
            "source={secret} second=\"fixed override\"",
        )),
    ] {
        flow_rules::passes(&text, &policy, Profile::Uix1, &contract);
    }
}

#[test]
fn imported_defaults_resolve_private_pure_helpers_and_nominal_aliases() {
    let sources=[("app.ifc".into(),r#"app "Modules"{layout workspace;import {Card as Renamed} from "./lib.ifc";actor main{view{<Renamed></Renamed>}}}"#.into()),("lib.ifc".into(),r#"module{record Item{title:text;}fn make()->Item=Item{title:"From library"};export component Card{prop item:Item=make();view{<p>{item.title}</p>}}}"#.into())].into();
    let output = modules::link("app.ifc", &sources)
        .unwrap()
        .compile_profile(&fixture::policy(), false, Profile::Uix1)
        .unwrap();
    assert!(output.files["app.js"].contains("From library"));
}

#[test]
fn default_expansion_is_bounded_before_exponential_copying() {
    let mut props = "prop p0:text=\"x\";".to_owned();
    for i in 1..24 {
        props.push_str(&format!("prop p{i}:text=p{}+p{};", i - 1, i - 1));
    }
    let c = format!("component Bomb{{{props}view{{<p>{{p23}}</p>}}}}");
    let error = compile(&c, "<Bomb></Bomb>", Profile::Uix1).err().unwrap();
    // Origin copying has an independent bound and reaches it before the syntax
    // expansion bound in this source-authored exponential default chain.
    assert_eq!(error.code, "SOURCE_LIMIT");
}
