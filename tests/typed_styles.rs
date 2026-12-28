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
    assert!(
        check::check_profile(
            &parsed,
            &fixture::policy(&source),
            web::profile::Profile::Legacy,
        )
        .is_err()
    );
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

#[test]
fn signed_parameters_admitted_for_offsets_and_translate_only() {
    let valid_cases = [
        (
            r#"@parameter --tip-x{unit:px;min:-500;max:500;initial-value:-10;}@parameter --tip-y{unit:%;min:-100;max:100;initial-value:0;}.tip{translate:var(--tip-x) var(--tip-y);}"#,
            r#"<div class="tip" style:--tip-x={x} style:--tip-y={y}>Tip</div>"#,
        ),
        (
            r#"@parameter --shift{unit:rem;min:-20;max:20;initial-value:-1.5;}.tip{translate:var(--shift);}"#,
            r#"<div class="tip" style:--shift={x}>Tip</div>"#,
        ),
        (
            r#"@parameter --dx{unit:px;min:-1000000;max:1000000;initial-value:-24;}.tip{left:var(--dx);top:var(--dx);right:var(--dx);bottom:var(--dx);inset:var(--dx);inset-inline-start:var(--dx);margin-left:var(--dx);margin-inline:var(--dx);}"#,
            r#"<div class="tip" style:--dx={x}>Tip</div>"#,
        ),
        (
            r#"@parameter --pos-x{unit:px;min:0;max:500;initial-value:12;}.tip{translate:var(--pos-x) 0;}"#,
            r#"<div class="tip" style:--pos-x={x}>Tip</div>"#,
        ),
    ];
    for (styles, view) in valid_cases {
        let src = format!(
            r#"app "SignedParams"{{layout workspace;style{{{styles}}}actor main{{state x:number=0;state y:number=0;view{{{view}}}}}}}"#
        );
        let out = fixture::output(&src);
        assert!(out.files["app.js"].contains("typedStyleValue"));
    }

    // Signed parameters must be rejected on dimension properties (directly and through aliases).
    for prop in [
        "width",
        "height",
        "min-width",
        "max-width",
        "min-height",
        "max-height",
        "padding",
        "padding-left",
        "gap",
        "row-gap",
        "column-gap",
        "flex-basis",
        "grid-template-columns",
        "grid-template-rows",
        "grid-auto-columns",
        "grid-auto-rows",
    ] {
        for rule in [
            format!(".box{{{prop}:var(--neg);}}"),
            format!(".box{{--alias:var(--neg);{prop}:var(--alias);}}"),
        ] {
            let src = format!(
                r#"app "NegDim"{{layout workspace;style{{@parameter --neg{{unit:px;min:-50;max:200;initial-value:0;}}{rule}}}actor main{{state x:number=0;view{{<div class="box" style:--neg={{x}}>Hi</div>}}}}}}"#
            );
            let parsed = parser::parse(&src).unwrap();
            let err =
                check::check_profile(&parsed, &fixture::policy(&src), web::profile::Profile::Uix1)
                    .err()
                    .unwrap_or_else(|| {
                        panic!("expected rejection for signed param reaching {prop}: {rule}")
                    });
            assert_eq!(err.code, "STYLE_PARAMETER");
        }
    }

    // `fr` cannot be negative and cannot reach `translate`.
    for bad_decl in [
        "unit:fr;min:-1;max:5;initial-value:1;",
        "unit:px;min:-1000001;max:0;initial-value:0;",
        "unit:px;min:-10;max:10;initial-value:-11;",
    ] {
        let src = format!(
            r#"app "BadParam"{{layout workspace;style{{@parameter --x{{{bad_decl}}}}}actor main{{view{{<p>Hi</p>}}}}}}"#
        );
        assert!(parser::parse(&src).is_err(), "{bad_decl}");
    }
    let fr_translate = r#"app "FrTranslate"{layout workspace;style{@parameter --f{unit:fr;min:0;max:5;initial-value:1;}.tip{translate:var(--f);}}actor main{state f:number=1;view{<div class="tip" style:--f={f}>Tip</div>}}}"#;
    let parsed = parser::parse(fr_translate).unwrap();
    let err = check::check_profile(
        &parsed,
        &fixture::policy(fr_translate),
        web::profile::Profile::Uix1,
    )
    .err()
    .unwrap();
    assert_eq!(err.code, "STYLE_PARAMETER");

    // Literal CSS `translate` validation.
    for ok in ["none", "10px", "-10px 50%", "0 -2rem 4px"] {
        wodget::css::property("translate", ok).unwrap();
    }
    for bad in [
        "red",
        "10px 20px 30%",
        "var(--x) 0 30%",
        "1fr",
        "10px 20px 30px 40px",
    ] {
        assert!(wodget::css::property("translate", bad).is_err(), "{bad}");
    }

    // Valid Z component with px/rem parameters (and % allowed in X/Y).
    for (styles, view) in [
        (
            r#"@parameter --z-px{unit:px;min:-50;max:50;initial-value:0;}.tip{translate:0 0 var(--z-px);}"#,
            r#"<div class="tip" style:--z-px={x}>Tip</div>"#,
        ),
        (
            r#"@parameter --pct{unit:%;min:-100;max:100;initial-value:0;}@parameter --z-rem{unit:rem;min:0;max:10;initial-value:1;}.tip{translate:var(--pct) var(--pct) var(--z-rem);}"#,
            r#"<div class="tip" style:--pct={x} style:--z-rem={y}>Tip</div>"#,
        ),
        (
            r#"@parameter --tx{unit:px;min:-50;max:50;initial-value:0;}@parameter --ty{unit:px;min:-50;max:50;initial-value:0;}.tip{translate:var(--tx) var(--ty);}"#,
            r#"<div class="tip" style:--tx={x} style:--ty={y}>Tip</div>"#,
        ),
        (
            r#"@parameter --px{unit:px;min:-50;max:50;initial-value:0;}@parameter --pct{unit:%;min:-100;max:100;initial-value:0;}.tip{translate:var(--px) var(--pct);}"#,
            r#"<div class="tip" style:--px={x} style:--pct={y}>Tip</div>"#,
        ),
        (
            r#"@parameter --tx{unit:px;min:-50;max:50;initial-value:0;}@parameter --ty{unit:px;min:-50;max:50;initial-value:0;}@parameter --tz-px{unit:px;min:-50;max:50;initial-value:0;}.tip{translate:var(--tx) var(--ty) var(--tz-px);}"#,
            r#"<div class="tip" style:--tx={x} style:--ty={y} style:--tz-px={x}>Tip</div>"#,
        ),
    ] {
        let src = format!(
            r#"app "ValidTranslateZ"{{layout workspace;style{{{styles}}}actor main{{state x:number=0;state y:number=1;view{{{view}}}}}}}"#
        );
        fixture::output(&src);
    }

    // `%`-unit @parameter cannot reach the 3rd (Z) component of `translate` (directly,
    // via alias, via multi-token custom properties, via var() fallbacks, or via calc()).
    for (params, rule) in [
        (
            r#"@parameter --pct{unit:%;min:0;max:100;initial-value:10;}"#,
            ".tip{translate:0 0 var(--pct);}",
        ),
        (
            r#"@parameter --pct{unit:%;min:-100;max:100;initial-value:0;}"#,
            ".tip{translate:0 0 var(--pct);}",
        ),
        (
            r#"@parameter --pct{unit:%;min:0;max:100;initial-value:10;}"#,
            ".tip{--z:var(--pct);translate:0 0 var(--z);}",
        ),
        (
            r#"@parameter --pct{unit:%;min:0;max:100;initial-value:10;}"#,
            ".tip{--pair:0 var(--pct);translate:0 var(--pair);}",
        ),
        (
            r#"@parameter --pct{unit:%;min:0;max:100;initial-value:10;}"#,
            ".tip{--triple:0 0 var(--pct);translate:var(--triple);}",
        ),
        (
            r#"@parameter --pct{unit:%;min:0;max:100;initial-value:10;}"#,
            ":root{--xy:10px 20px;}.tip{translate:var(--xy) var(--pct);}",
        ),
        (
            r#"@parameter --pct{unit:%;min:0;max:100;initial-value:10;}"#,
            ":root{--xy:10px 20px;--triple:var(--xy) var(--pct);}.tip{translate:var(--triple);}",
        ),
        (
            r#"@parameter --pct{unit:%;min:0;max:100;initial-value:10;}"#,
            ":root{--other:10px;}.tip{translate:10px 20px var(--other, var(--pct));}",
        ),
        (
            r#"@parameter --pct{unit:%;min:0;max:100;initial-value:10;}"#,
            ":root{--other:10px;}.tip{translate:var(--other, 10px 20px) var(--pct);}",
        ),
        (
            r#"@parameter --pct{unit:%;min:0;max:100;initial-value:10;}"#,
            ":root{--a:10px;}.alt{--a:10px 20px;}.tip{translate:var(--a) var(--pct);}",
        ),
        (
            r#"@parameter --pct{unit:%;min:0;max:100;initial-value:10;}"#,
            ":root{--x:10px;}.tip{translate:var(--x) 20px calc(var(--pct) + 1px);}",
        ),
    ] {
        let src = format!(
            r#"app "BadTranslateZ"{{layout workspace;style{{{params}{rule}}}actor main{{state x:number=0;view{{<div class="tip" style:--pct={{x}}>Tip</div>}}}}}}"#
        );
        let parsed = parser::parse(&src).unwrap();
        let err =
            check::check_profile(&parsed, &fixture::policy(&src), web::profile::Profile::Uix1)
                .err()
                .unwrap_or_else(|| panic!("expected rejection for percent translate Z: {rule}"));
        assert_eq!(err.code, "STYLE_PARAMETER", "{rule}");
    }

    // Non-% @parameter in a multi-token custom property shifting a static `%` literal into Z
    // must also be rejected.
    let shifted_static_pct = r#"app "BadTranslateZStatic"{layout workspace;style{@parameter --tx{unit:px;min:0;max:100;initial-value:10;}:root{--xy-p:var(--tx) 20px;}.tip{translate:var(--xy-p) 5%;}}actor main{state x:number=0;view{<div class="tip" style:--tx={x}>Tip</div>}}}"#;
    let parsed = parser::parse(shifted_static_pct).unwrap();
    let err = check::check_profile(
        &parsed,
        &fixture::policy(shifted_static_pct),
        web::profile::Profile::Uix1,
    )
    .err()
    .expect("expected rejection for multi-token param shifting static % into translate Z");
    assert_eq!(err.code, "STYLE_VALUE");
}
