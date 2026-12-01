#[path = "support/uix_flow_rules.rs"]
mod flow_rules;
use wodget::{
    Diagnostic,
    artifacts::Artifacts,
    check,
    flow_contract::vocabulary::DependencyKind,
    parser,
    web::{self, profile::Profile},
};
fn policy() -> check::Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
}
fn compile(source: &str, profile: Profile) -> Result<Artifacts, Diagnostic> {
    let p = parser::parse(source)?;
    Ok(web::emit(&check::check_profile(&p, &policy(), profile)?))
}
const CARD: &str = r#"component Card{slot item(value:option<number>) required;view{<slot name="item" value={1}></slot>}}"#;
fn app(component: &str, call: &str) -> String {
    format!("app \"Slots\"{{layout workspace;{component} actor main{{view{{{call}}}}}}}")
}

#[test]
fn scoped_slot_admission_is_closed_and_unused_definitions_are_checked() {
    let call =
        r#"<Card><fill name="item" let:value="number"><p>{value_or(number,0)}</p></fill></Card>"#;
    let out = compile(&app(CARD, call), Profile::Uix1).unwrap();
    assert!(out.files["features.json"].contains("UIX-05.slots"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out.files["ir.json"]).unwrap()["schema_version"],
        38
    );
    assert!(compile(&app(CARD, call), Profile::Legacy).is_err());
    for bad in [
        "<Card></Card>",
        r#"<Card><fill name="item" let:missing="x"><p>no</p></fill></Card>"#,
        r#"<Card><fill name="item" let:value="event"><p>no</p></fill></Card>"#,
        r#"<Card><fill name="item" let:value="x" let:value="y"><p>no</p></fill></Card>"#,
        r#"<Card><fill name="item" let:value="x.y"><p>no</p></fill></Card>"#,
        r#"<Card><fill name="item"><p>{value}</p></fill></Card>"#,
    ] {
        assert!(compile(&app(CARD, bad), Profile::Uix1).is_err(), "{bad}");
    }
    for bad in [
        CARD.replace("value={1}", "value={true}"),
        CARD.replace("value={1}", ""),
        CARD.replace("value={1}", "value={1} other={1}"),
        CARD.replace("value={1}", "value={1} value={1}"),
        CARD.replace("value:option<number>", "value:Missing"),
        CARD.replace("value:option<number>", "value:number,value:number"),
    ] {
        assert!(
            compile(&app(&bad, "<p>unused</p>"), Profile::Uix1).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn fallback_is_checked_in_receiver_scope_and_fill_locals_are_read_only() {
    let c = r#"component Card{prop title:text;slot item(value:option<text>);view{<slot name="item" value={title}><p>{value_or(value,"none")}</p></slot>}}"#;
    compile(&app(c, r#"<Card title="Title"></Card>"#), Profile::Uix1).unwrap();
    assert!(
        compile(
            &app(
                &c.replace("value_or(value,\"none\")", "missing"),
                r#"<Card title="x"><fill name="item"><p>override</p></fill></Card>"#
            ),
            Profile::Uix1
        )
        .is_err()
    );
    assert!(compile(&app(c,r#"<Card title="Title"><fill name="item" let:value="text"><input bind:value={text}></fill></Card>"#),Profile::Uix1).is_err());
    let shadow = r#"app "x"{layout workspace;component Card{slot item(value:text);view{<slot name="item" value="x"></slot>}}actor main{state text:text="";view{<Card><fill name="item" let:value="text"><p>{text}</p></fill></Card>}}}"#;
    assert!(compile(shadow, Profile::Uix1).is_err());
}

#[test]
fn a_named_input_violates_a_rule_through_receiver_visibility_and_used_outlet_values() {
    let policy = flow_rules::publish_policy("number");
    let contract = flow_rules::site_to_argument("actor:main/gate", "publish");
    let source = r#"app "Flow"{layout workspace;data out{value:number=0;}capability publish writes out.value;
     component Card{prop value:bool;slot item(secret:bool);view{<slot name="item" secret={value}></slot>}}
     actor main{uses publish;state hidden:bool=true;state other:bool=true;action send(){invoke publish(1);}view{<input type="checkbox" aria-label="Gate" input="gate" bind:checked={hidden}><Card value={hidden}><fill name="item"><button on:click={send()}>Send</button></fill></Card>}}}"#;
    let fill = "<fill name=\"item\"><button on:click={send()}>Send</button></fill>";
    for text in [
        source.replace(
            "<slot name=\"item\" secret={value}></slot>",
            "{#if value}<slot name=\"item\" secret={false}></slot>{/if}",
        ),
        source.replace(
            fill,
            "<fill name=\"item\" let:secret=\"shown\">{#if shown}<button on:click={send()}>Send</button>{/if}</fill>",
        ),
        source.replace(
            fill,
            "<fill name=\"item\" let:secret=\"shown\"><button disabled={shown} on:click={send()}>Send</button></fill>",
        ),
    ] {
        assert_ne!(text, source);
        flow_rules::violates(
            &text,
            &policy,
            Profile::Uix1,
            &contract,
            DependencyKind::Control,
        );
    }
    // An outlet value the fill does not use, and a receiver given other state:
    // no dependency is reported. The label analysis rejected the first shape
    // as `FLOW_DENIED`; the second is a new counter-case. This records the
    // reports; it does not say the first shape has no flow.
    for text in [
        source.to_owned(),
        source.replace("<Card value={hidden}>", "<Card value={other}>"),
    ] {
        flow_rules::passes(&text, &policy, Profile::Uix1, &contract);
    }
}

#[test]
fn module_slot_types_and_forwarded_fills_keep_defining_and_caller_scopes() {
    let sources=[("app.ifc".into(),r#"app "Library"{layout workspace;import {Relay} from "./lib.ifc";actor main{view{<Relay><fill name="out" let:value="item"><p>{value_or(item,null_item()).title}</p></fill></Relay>}}fn null_item()->Item=Item{title:"fallback"};import {Item} from "./lib.ifc";}"#.into()),("lib.ifc".into(),r#"module{export record Item{title:text;}component Leaf{slot inner(payload:option<Item>) required;view{<slot name="inner" payload={Item{title:"library"}}></slot>}}export component Relay{slot out(value:option<Item>) required;view{<Leaf><fill name="inner" let:payload="local"><slot name="out" value={local}></slot></fill></Leaf>}}}"#.into())].into();
    wodget::modules::link("app.ifc", &sources)
        .unwrap()
        .compile_profile(&policy(), false, Profile::Uix1)
        .unwrap();
}

#[test]
fn slot_expansion_charges_static_nodes_and_text_before_copying() {
    let c = format!(
        "component Repeat{{slot item;view{{{}}}}}",
        r#"<slot name="item"></slot>"#.repeat(600)
    );
    let call = format!(
        "<Repeat><fill name=\"item\">{}</fill></Repeat>",
        "<div></div>".repeat(1000)
    );
    for profile in [Profile::Uix1, Profile::Legacy] {
        let error = compile(&app(&c, &call), profile).err().unwrap();
        assert_eq!(error.code, "UIX_SLOT");
        assert!(error.message.contains("500000"));
    }
    let payload = format!("<p>{}</p>", "x".repeat(4096)).repeat(20);
    let call = format!("<Repeat><fill name=\"item\">{payload}</fill></Repeat>");
    assert_eq!(
        compile(&app(&c, &call), Profile::Uix1).err().unwrap().code,
        "UIX_SLOT"
    );
}

#[test]
fn separate_fills_and_fallbacks_have_independent_id_admission() {
    let c = r#"component Pair{slot a;slot b;view{<slot name="a"><div id="same"></div></slot><slot name="b"><div id="same"></div></slot>}}"#;
    let call = r#"<Pair><fill name="a"><div id="same"></div></fill><fill name="b"><div id="same"></div></fill></Pair>"#;
    compile(&app(c, call), Profile::Uix1).unwrap();
    compile(&app(c, "<Pair></Pair>"), Profile::Uix1).unwrap();
    let bad = call.replace(
        "<div id=\"same\"></div>",
        "<div id=\"same\"></div><div id=\"same\"></div>",
    );
    assert!(compile(&app(c, &bad), Profile::Uix1).is_err());
    let legacy = c.replace("<div id=\"same\"></div>", "");
    assert!(compile(&app(&legacy, call), Profile::Legacy).is_err());
}

#[test]
fn overridden_fallbacks_validate_known_native_context_and_preserve_unknown_parents() {
    let c = r#"component Card{slot item;view{<slot name="item"><button><button>Nested</button></button></slot>}}"#;
    for call in [
        "<p>unused</p>",
        r#"<Card><fill name="item"><p>Override</p></fill></Card>"#,
    ] {
        assert_eq!(
            compile(&app(c, call), Profile::Uix1).err().unwrap().code,
            "UIX_CONTENT"
        );
    }
    let c = r#"type Left=enum{values:["same"];};type Right=enum{values:["same"];};component Card{prop choice:text;event changed:text;slot item;view{<select value={choice} on:change={changed(event.value)}><slot name="item"><option value={Right::literal("same")}>Wrong type</option></slot></select>}}"#;
    let p = parser::parse(&app(c, "<p>unused</p>")).unwrap();
    assert_eq!(
        check::check_profile(&p, &policy(), Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "UIX_SELECTION"
    );
    let source = r#"app "Caller context"{layout workspace;component Options{slot item;view{<slot name="item"><option value="a">A</option></slot>}}actor main{state choice:text="a";view{<select bind:value={choice}><Options></Options></select>}}}"#;
    compile(source, Profile::Uix1).unwrap();
}
