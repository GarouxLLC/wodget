#[path = "support/fold_join.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow;
use wodget::{check, parser, web};
fn source(styles: &str, value: &str) -> String {
    format!(
        r#"app "Parameters"{{layout workspace;style{{@parameter --pane-width{{unit:px;min:100;max:800;initial-value:300;}}.pane{{width:var(--pane-width);}}{styles}}}actor main{{state width:number=300;view{{<section class="pane" style:--pane-width={{{value}}}>Content</section>}}}}}}"#
    )
}
#[test]
fn numeric_parameters_compile_and_roundtrip() {
    let original = source("", "width");
    let out = fixture::output(&original);
    assert!(out.files["app.css"].contains(":root{--pane-width:300px;}"));
    assert!(!out.files["app.css"].contains("@parameter"));
    assert!(out.files["app.js"].contains("el.style.setProperty"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out.files["ir.json"]).unwrap()["schema_version"],
        46
    );
    let formatted = wodget::language::formatter::format(&original).unwrap();
    fixture::output(&formatted);
    fixture::output(&source(
        ".pane::before{content:'var(--pane-width)';}",
        "width",
    ));
}
#[test]
fn style_parameters_reject_untyped_or_unsafe_uses() {
    for (extra, value) in [
        (
            ".pane{--d:var(--c);--c:var(--b);--b:var(--a);--a:var(--pane-width);color:var(--d);}",
            "width",
        ),
        (".pane{opacity:var(--pane-width);}", "width"),
        (
            ".pane{--alias:var(--pane-width);opacity:var(--alias);}",
            "width",
        ),
        (".pane{--pane-width:12px;}", "width"),
        ("", "\"300px\""),
    ] {
        let source = source(extra, value);
        let parsed = parser::parse(&source).unwrap();
        assert!(
            check::check_profile(
                &parsed,
                &fixture::policy(&source),
                web::profile::Profile::Uix1
            )
            .is_err(),
            "{source}"
        );
    }
    for fields in [
        "unit:px;min:10;max:1;initial-value:5;",
        "unit:em;min:0;max:100;initial-value:1;",
        "unit:px;min:0;max:100;initial-value:1;initial-value:2;",
        "unit:px;min:0;max:100;initial-value:101;",
    ] {
        assert!(parser::parse(&format!("app \"Bad\"{{layout workspace;style{{@parameter --x{{{fields}}}}}actor main{{view{{<p>Hi</p>}}}}}} ")).is_err());
    }
    let source = source("", "width");
    let parsed = parser::parse(&source).unwrap();
    assert!(check::check(&parsed, &fixture::policy(&source)).is_err());
}
#[test]
fn dynamic_layout_conservatively_controls_other_actor_interactions() {
    let source = r#"app "Layout flow"{layout workspace;style{@parameter --size{unit:px;min:0;max:800;initial-value:100;}.pane{width:var(--size);}}data out{value:text="";}capability send writes out.value;actor first{state size:number=100;view{<input type="number" input="size" bind:value={size}><div class="pane" style:--size={size}>Resize</div>}}actor second{uses send;action go(){invoke send("clicked");}view{<button on:click={go()}>Send</button>}}}"#;
    let policy:check::Policy=serde_json::from_value(serde_json::json!({"schema_version":3,"data":{"out":{"fields":{"value":"text"}}},"capabilities":{"send":{"store":"out","field":"value"}},"actors":{"first":{"reads":[],"uses":[]},"second":{"reads":[],"uses":["send"]}}})).unwrap();
    let contract = flow::contract(
        vec![
            flow::input("source", "actor:first/size"),
            flow::argument("sink", "send", serde_json::json!([])),
        ],
        &[("denied", "source", "sink")],
    );
    flow::violated(
        &parser::parse(source).unwrap(),
        &policy,
        web::profile::Profile::Uix1,
        &contract,
    );
    let safe = source.replace("style:--size={size}", "style:--size={100}");
    flow::passed(
        &parser::parse(&safe).unwrap(),
        &policy,
        web::profile::Profile::Uix1,
        &contract,
    );
}

#[test]
fn parameter_uses_initial_value_spelling() {
    use wodget::parser;
    let source = r#"app "Parameter"{layout workspace;style{@parameter --size{unit:px;min:0;max:100;initial:10;}}actor main{view{<p>Text</p>}}}"#;
    assert!(parser::parse(source).is_err());
}

#[test]
fn animated_and_static_geometry_share_the_documented_flow_exclusion() {
    for style in [
        "",
        "@keyframes tint{to{color:red;}}.pane{animation:tint 1s;}",
        "@keyframes unused{to{opacity:0;}}",
        "@keyframes move{to{opacity:0.5;transform:translateX(50px);}}.pane{animation:move 1s;}",
        "@keyframes move{to{opacity:0;}}.pane:hover{animation:move 1s;}",
        ".pane:hover{opacity:0;}",
        ".pane{transform:translateX(50px);}",
        ".pane{transition:transform 1s;}.pane:hover{transform:scale(0);}",
    ] {
        for body in [
            "Constant",
            r#"{value_or(secret.data, "")}"#,
            r#"<span class={value_or(secret.data, "")}>Content</span>"#,
            r#"{#if length(value_or(secret.data, "")) > 0}<span>Content</span>{/if}"#,
        ] {
            let source = format!(
                r#"app "Motion flow"{{layout workspace;
        style{{{style}}}
        capability read query(text)->text;capability send mutation(text)->text;
        actor first{{uses read;resource secret:text=read("");view{{<div class="pane">{body}</div>}}}}
        actor second{{uses send;action go(){{let result=await send("click");}}view{{<button on:click={{go()}}>Send</button>}}}}}}"#,
                body = body
            );
            let mut policy:check::Policy=serde_json::from_value(serde_json::json!({
            "schema_version":3,"data":{},"capabilities":{},
            "actors":{"first":{"reads":[],"uses":["read"]},"second":{"reads":[],"uses":["send"]}},
            "operations":{"read":{"kind":"query","input":"text","output":"text","binding":"read"},"send":{"kind":"mutation","input":"text","output":"text","binding":"send"}},
            "providers":{"read":{"transport":"json","path":"/demo-api/read"},"send":{"transport":"json","path":"/demo-api/send"}}
        })).unwrap();
            let contract = flow::contract(
                vec![
                    flow::result("source", "read", serde_json::json!([])),
                    flow::argument("sink", "send", serde_json::json!([])),
                ],
                &[("motion", "source", "sink")],
            );
            let parsed = parser::parse(&source).unwrap();
            flow::passed(&parsed, &policy, web::profile::Profile::Uix1, &contract);
            // Ordinary value-to-capability dependencies remain modeled.
            let direct = source.replace("uses read;",r#"uses read,send;action disclose(){let result=await send(value_or(secret.data, ""));}"#)
            .replace(r#"<div class="pane">"#,r#"<button on:click={disclose()}>Disclose</button><div class="pane">"#);
            policy
                .actors
                .get_mut("first")
                .unwrap()
                .uses
                .push("send".into());
            flow::violated(
                &parser::parse(&direct).unwrap(),
                &policy,
                web::profile::Profile::Uix1,
                &contract,
            );
        }
    }
}
