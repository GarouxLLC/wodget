use serde::Deserialize;
use serde_json::Value;
use wodget::values::formatting::{self as f, Data, Error};
#[path = "support/uix_flow_rules.rs"]
mod flow_rules;
#[path = "support/formatting.rs"]
mod source;

#[test]
fn document_selection_is_validated_and_independent_of_formatting() {
    use serde_json::json;
    use wodget::{
        check::{Policy, check_profile},
        parser,
        web::{self, profile::Profile},
    };
    let app = parser::parse(
        r#"app "Invoice" { layout workspace; actor main {view {<h1>Invoice</h1>}} }"#,
    )
    .unwrap();
    let mut policy: Value =
        serde_json::from_str(include_str!("../examples/uix-formatting-policy.json")).unwrap();
    let default = Policy::from_json(&policy.to_string()).unwrap();
    let checked = check_profile(&app, &default, Profile::Uix1).unwrap();
    assert!(web::emit(&checked).files["index.html"].contains(r#"<html lang="en">"#));
    assert_eq!(checked.a11y_ledger().document, Default::default());
    for (tag, dir) in [
        ("ar", "rtl"),
        ("ar-EG", "rtl"),
        ("es-419", "ltr"),
        ("zh-Hant-TW", "ltr"),
        ("fil", "ltr"),
    ] {
        policy["document"] = json!({"language":tag,"direction":dir});
        let p = Policy::from_json(&policy.to_string()).unwrap();
        let checked = check_profile(&app, &p, Profile::Uix1).unwrap();
        let out = web::emit(&checked);
        assert!(out.files["index.html"].contains(&format!(r#"<html lang="{tag}" dir="{dir}">"#)));
        assert!(!out.files.contains_key("formatting.json"));
        let ledger = checked.a11y_ledger();
        assert_eq!(ledger.locale, "en-US");
        assert_eq!(
            serde_json::to_value(&ledger.document).unwrap(),
            policy["document"]
        );
        assert_eq!(
            serde_json::to_value(&p).unwrap()["document"],
            policy["document"]
        );
    }
    for tag in [
        "",
        "a",
        "123",
        "en_Us",
        "ar-",
        " ar",
        "en--US",
        "ar-SA-x",
        "en-12",
        "en-US-Latn",
        "en\" dir=\"rtl",
        "éé",
    ] {
        policy["document"] = json!({"language":tag,"direction":"rtl"});
        assert!(Policy::from_json(&policy.to_string()).is_err(), "{tag}");
    }
    for document in [
        json!(["ar", "rtl"]),
        json!(null),
        json!({"language":"en"}),
        json!({"direction":"ltr"}),
        json!({"language":"en","direction":"auto"}),
        json!({"language":"ar","direction":"rtl","locale":"ar"}),
    ] {
        policy["document"] = document;
        assert!(Policy::from_json(&policy.to_string()).is_err());
        assert!(Policy::from_value(policy.clone()).is_err());
        assert!(serde_json::from_value::<Policy>(policy.clone()).is_err());
    }
}

#[test]
fn source_functions_fold_and_emit_only_admitted_data() {
    use sha2::{Digest, Sha256};
    let out = source::compile(&source::constant_source(), false).unwrap();
    for (_, expected) in source::EXPECTED {
        assert!(out.files["app.js"].contains(expected), "{expected}");
    }
    assert!(!out.files["app.js"].contains("api.format("));
    let metadata: Value = serde_json::from_str(&out.files["features.json"]).unwrap();
    assert_eq!(
        metadata["formatting"]["data_sha256"],
        format!(
            "{:x}",
            Sha256::digest(out.files["formatting.json"].as_bytes())
        )
    );
    let features: wodget::web::profile::Features = serde_json::from_value(metadata).unwrap();
    features.validate().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&out.files["ir.json"]).unwrap()["schema_version"],
        38
    );
    let dynamic = source::compile(source::SOURCE, false).unwrap();
    assert!(dynamic.files["app.js"].contains("api.format("));
    assert_eq!(
        dynamic.files["formatting.json"],
        out.files["formatting.json"]
    );
    let static_out = source::compile(source::SOURCE, true).unwrap();
    assert_eq!(
        static_out.files["formatting.json"],
        out.files["formatting.json"]
    );
}

#[test]
fn formatting_rejects_invalid_literals_and_options() {
    for (before, after, code) in [
        (
            "Grouping::literal(\"grouped\")",
            "Grouping::literal(\"unknown\")",
            "SCALAR_LITERAL",
        ),
        (
            "Zone::literal(\"America/New_York\")",
            "Zone::literal(\"Asia/Tokyo\")",
            "SCALAR_LITERAL",
        ),
        (
            "min_fraction:2",
            "min_fraction:21",
            "UIX_FORMAT_INVALID_INPUT",
        ),
        (
            "min_fraction:2",
            "min_fraction:1.5",
            "UIX_FORMAT_INVALID_INPUT",
        ),
        (
            "FractionRule::digits(2)",
            "FractionRule::digits(21)",
            "UIX_FORMAT_INVALID_INPUT",
        ),
        (
            "format_integer(count,",
            "format_integer(amount,",
            "UIX_FORMAT",
        ),
    ] {
        let invalid = source::SOURCE.replace(before, after);
        assert_ne!(invalid, source::SOURCE);
        let error = source::compile(&invalid, false)
            .err()
            .unwrap_or_else(|| panic!("{after} compiled"));
        assert_eq!(error.code, code, "{after}: {error}");
    }
    let invalid_bounds = source::SOURCE
        .replace(
            "actor main {",
            "actor main {state grouping:Grouping=\"grouped\";",
        )
        .replace(
            "min_fraction:2,max_fraction:max_fraction",
            "min_fraction:3,max_fraction:2",
        )
        .replace(
            "grouping:Grouping::literal(\"grouped\")",
            "grouping:grouping",
        );
    assert_eq!(
        source::compile(&invalid_bounds, false).err().unwrap().code,
        "UIX_FORMAT_INVALID_INPUT"
    );
}

/// F1 set of local state is retired (`removed`, no endpoint): a formatted
/// value may be stored in actor state whatever it was formatted from.
#[test]
fn formatted_values_may_be_stored_in_actor_state() {
    for expression in [
        "format_relative_day(instant,now,zone)",
        "format_elapsed(instant,now,ElapsedStyle::literal(\"short\"))",
        "format_currency(amount,currency,CurrencyFormat {fraction:FractionRule::digits(2),rounding:Rounding::literal(\"down\")})",
        "plural(count,\"same\",\"same\")",
        "format_decimal(amount,DecimalFormat {min_fraction:0,max_fraction:max_fraction,rounding:Rounding::literal(\"down\"),grouping:Grouping::literal(\"plain\")})",
    ] {
        let stored = source::SOURCE.replace(
            "actor main {",
            &format!(
                "actor main {{state published:text=\"\";action keep(){{set published={expression};}}"
            ),
        );
        assert_ne!(stored, source::SOURCE);
        if let Err(error) = source::compile(&stored, false) {
            panic!("{expression}: {error}");
        }
    }
}

/// LAB-043 (IFC-FLOW4). The label analysis rejected a private formatting
/// argument whose formatted text was stored in public actor state. Local state
/// has no endpoint, so that veto has no successor (F1, local-state hop). What a
/// contract can state is that a named input does not reach a capability
/// argument. This pins that the analysis follows the input through a
/// formatting function, by value, when the formatted text is sent. Test
/// evidence for these shapes only.
#[test]
fn a_named_input_reaches_a_capability_argument_through_a_formatting_function() {
    use wodget::{check::Policy, flow_contract::vocabulary::DependencyKind, web::profile::Profile};
    let policy: Policy = serde_json::from_value(serde_json::json!({
        "schema_version":3,
        "formatting":{"locale":"en-US","zones":["America/New_York","Europe/London"]},
        "data":{"out":{"fields":{"value":"text"}}},
        "capabilities":{"publish":{"store":"out","field":"value"}},
        "actors":{"main":{"reads":[],"uses":["publish"]}}
    }))
    .unwrap();
    let contract = flow_rules::site_to_argument("actor:main/typed", "publish");
    const DIGITS: &str =
        r#"<input type="number" aria-label="Digits" input="typed" bind:value={digits}>"#;
    const KEEP: &str = r#"<input type="number" aria-label="Digits" input="typed" bind:value={digits}><button on:click={keep()}>Keep</button>"#;
    const WORD: &str = r#"<input aria-label="Word" input="typed" bind:value={word}>"#;
    const ZONE: &str = r#"<input aria-label="Zone" input="typed" bind:value={zone}>"#;
    const CURRENCY: &str = r#"<input aria-label="Currency" input="typed" bind:value={currency}>"#;
    const PLURAL: &str = "action send(){invoke publish(plural(count,word,\"items\"));}";
    const RELATIVE: &str = "action send(){invoke publish(format_relative_day(instant,now,zone));}";
    const MONEY: &str = "action send(){invoke publish(format_currency(amount,currency,CurrencyFormat {fraction:FractionRule::digits(2),rounding:Rounding::literal(\"down\")}));}";
    let program = |control: &str, actions: &str| {
        format!(
            r#"app "Format flow" {{layout workspace;
  type Amount = decimal {{ precision: 18; scale: 2; }};
  type Count = integer {{ bits: 64; signed: false; }};
  type Moment = instant;
  data out {{value:text="";}}
  capability publish writes out.value;
  actor main {{uses publish;
    state amount:Amount="1234.50";
    state count:Count="12345";
    state instant:Moment="2026-10-30T15:05:09.000Z";
    state now:Moment="2026-10-30T15:10:09.000Z";
    state zone:Zone="utc";
    state currency:CurrencyCode="USD";
    state digits:number=2;
    state word:text="item";
    state kept:text="";
    {actions}
    view {{
      {control}
      <button on:click={{send()}}>Send</button>
    }}
  }}
}}"#
        )
    };
    let decimal = |digits: &str| {
        format!(
            "format_decimal(amount,DecimalFormat {{min_fraction:0,max_fraction:{digits},rounding:Rounding::literal(\"down\"),grouping:Grouping::literal(\"plain\")}})"
        )
    };
    for (control, actions) in [
        // An option of the format, sent directly.
        (
            DIGITS,
            format!("action send(){{invoke publish({});}}", decimal("digits")),
        ),
        // The label-era shape: the formatted text is first stored in state.
        (
            KEEP,
            format!(
                "action keep(){{set kept={};}}action send(){{invoke publish(kept);}}",
                decimal("digits")
            ),
        ),
        // A plural form, a zone and a currency code.
        (WORD, PLURAL.to_owned()),
        (ZONE, RELATIVE.to_owned()),
        (CURRENCY, MONEY.to_owned()),
    ] {
        flow_rules::violates(
            &program(control, &actions),
            &policy,
            Profile::Uix1,
            &contract,
            DependencyKind::Value,
        );
    }
    // Counter-cases: the same programs where the format does not read the
    // input, and where the formatting function that is sent reads other state.
    for (control, actions) in [
        (
            DIGITS,
            format!("action send(){{invoke publish({});}}", decimal("2")),
        ),
        // The label-era shape, where the stored text is formatted without the
        // input.
        (
            KEEP,
            format!(
                "action keep(){{set kept={};}}action send(){{invoke publish(kept);}}",
                decimal("2")
            ),
        ),
        (DIGITS, PLURAL.to_owned()),
        (ZONE, MONEY.to_owned()),
        (CURRENCY, RELATIVE.to_owned()),
        (
            WORD,
            format!("action send(){{invoke publish({});}}", decimal("digits")),
        ),
    ] {
        flow_rules::passes(
            &program(control, &actions),
            &policy,
            Profile::Uix1,
            &contract,
        );
    }
}

#[test]
fn modules_and_all_web_backends_keep_formatting_types_and_artifacts() {
    use std::collections::BTreeMap;
    use wodget::{check, modules, parser, web};
    let sources = BTreeMap::from([
        ("app.ifc".into(), r#"app "Module formatting" {layout workspace;import {Price} from "./price.ifc";actor main {view{<Price></Price>}}}"#.into()),
        ("price.ifc".into(), r#"module {
          type Amount=decimal{precision:18;scale:2;};
          fn money(value:Amount,currency:CurrencyCode)->text=format_currency(value,currency,CurrencyFormat {fraction:FractionRule::digits(2),rounding:Rounding::literal("half_even")});
          export component Price {prop currency:CurrencyCode=CurrencyCode::literal("USD");state amount:Amount="12.00";view{<p>{money(amount,currency)}</p>}}
        }"#.into()),
    ]);
    let policy = source::policy();
    let linked = modules::link("app.ifc", &sources).unwrap();
    let checked = linked
        .check_profile(&policy, web::profile::Profile::Uix1)
        .unwrap();
    let web = web::emit(&checked);
    let static_out = web::static_execution::emit(&checked, None).unwrap();
    assert_eq!(
        static_out.files["formatting.json"],
        web.files["formatting.json"]
    );
    assert_eq!(
        static_out.files["formatting-license.txt"],
        web.files["formatting-license.txt"]
    );
    assert!(static_out.files["app.js"].contains("api.format("));
    assert!(
        linked
            .check_profile(&policy, web::profile::Profile::Legacy)
            .is_err()
    );
    // Standalone scalar parsing also needs the closed zone table at runtime.
    for expression in [
        r#"Zone::literal("utc")"#,
        r#"value_or(Zone("utc"),Zone::literal("utc"))"#,
    ] {
        let program = parser::parse(&format!(
            r#"app "Zones" {{layout workspace;actor main {{view{{<p>{{{expression}}}</p>}}}}}}"#
        ))
        .unwrap();
        let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
        assert!(web::emit(&checked).files.contains_key("formatting.json"));
    }
}

#[test]
fn unused_formatting_has_no_payload_and_zone_policy_is_rechecked() {
    use wodget::{check, parser, web};
    let program =
        parser::parse(r#"app "Plain" {layout workspace;actor main{view{<p>Plain</p>}}}"#).unwrap();
    let mut policy = source::policy();
    let selected =
        web::emit(&check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap());
    policy.formatting = None;
    let default =
        web::emit(&check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap());
    assert_eq!(selected.files, default.files);
    assert!(!default.files.contains_key("formatting.json"));
    assert!(!default.files["app.js"].contains("formattingData"));
    assert!(!default.files["features.json"].contains("UIX-13"));
    let program = parser::parse(source::SOURCE).unwrap();
    // Same parsed AST checked with a different policy must not retain grants.
    check::check_profile(&program, &source::policy(), web::profile::Profile::Uix1).unwrap();
    assert!(check::check_profile(&program, &policy, web::profile::Profile::Uix1).is_err());
    for formatting in [
        serde_json::json!({"locale":"fr-FR","zones":[]}),
        serde_json::json!({"locale":"en-US","zones":["Unknown/Zone"]}),
        serde_json::json!({"locale":"en-US","zones":["Europe/London","Europe/London"]}),
    ] {
        policy.formatting = Some(serde_json::from_value(formatting).unwrap());
        assert_eq!(
            check::check_profile(&program, &policy, web::profile::Profile::Uix1)
                .err()
                .unwrap()
                .code,
            "UIX_FORMAT"
        );
    }
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Golden {
    function: String,
    args: Vec<Value>,
    expected: Option<String>,
    error: Option<String>,
}
fn eval(data: &Data, case: &Golden) -> f::Result<String> {
    let text = |i: usize| case.args[i].as_str().unwrap();
    fn option<T: serde::de::DeserializeOwned>(case: &Golden, i: usize) -> T {
        serde_json::from_value(case.args[i].clone()).unwrap()
    }
    match case.function.as_str() {
        "format_integer" => f::integer(text(0), option(case, 1)),
        "format_decimal" => f::decimal(text(0), option(case, 1)),
        "format_currency" => data.currency(text(0), text(1), option(case, 2)),
        "format_percent" => f::percent(text(0), option(case, 1)),
        "format_bytes" => f::bytes(text(0), option(case, 1)),
        "format_date" => f::date(text(0), option(case, 1)),
        "format_time" => data.time(text(0), text(1), option(case, 2)),
        "format_instant" => data.instant(text(0), text(1), option(case, 2), option(case, 3)),
        "format_elapsed" => data.elapsed(text(0), text(1), option(case, 2)),
        "format_relative_day" => data.relative_day(text(0), text(1), text(2)),
        "plural" => f::plural(text(0), text(1), text(2)),
        _ => panic!("unknown golden function"),
    }
}
#[test]
fn all_formatters_match_shared_golden_bytes() {
    let data = f::pinned::generate(&["America/New_York".into(), "Europe/London".into()])
        .unwrap()
        .data()
        .unwrap();
    let cases: Vec<Golden> =
        serde_json::from_str(include_str!("../fixtures/formatting/goldens.json")).unwrap();
    for (i, case) in cases.iter().enumerate() {
        assert_ne!(case.expected.is_some(), case.error.is_some());
        let output = eval(&data, case);
        if let Some(expected) = &case.expected {
            assert_eq!(
                &output.unwrap_or_else(|e| panic!("case {i} {case:?}: {e}")),
                expected,
                "case {i}: {case:?}"
            );
        } else {
            assert_eq!(
                output.unwrap_err().to_string(),
                *case.error.as_ref().unwrap(),
                "case {i}: {case:?}"
            );
        }
    }
    assert_eq!(
        cases
            .iter()
            .map(|c| &c.function)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        11
    );
}
#[test]
fn generated_data_is_pinned_selective_and_reproducible() {
    let names = vec!["Europe/London".into(), "America/New_York".into()];
    let artifact = f::pinned::generate(&names).unwrap();
    assert_eq!(
        artifact.json().unwrap(),
        include_str!("../fixtures/formatting/tables.json")
    );
    assert_eq!(artifact.tables.zones.len(), 2);
    assert_eq!(artifact.tables.currencies["JPY"], Some(0));
    assert_eq!(artifact.tables.currencies["KWD"], Some(3));
    assert!(f::pinned::generate(&[]).unwrap().tables.zones.is_empty());
    for names in [
        vec!["Mars/Olympus".into()],
        vec!["america/new_york".into()],
        vec!["Europe/London".into(), "Europe/London".into()],
    ] {
        assert!(f::pinned::generate(&names).is_err());
    }
    let default = f::pinned::generate(&[]).unwrap().data().unwrap();
    assert!(!default.zone_valid("Europe/London"));
    assert!(default.zone_valid("utc"));
    assert!(default.zone_valid("-03:30"));
}
#[test]
fn tables_options_and_outputs_reject_invalid_shapes_and_bounds() {
    let artifact = f::pinned::generate(&["Europe/London".into()]).unwrap();
    let mut bad = artifact.tables.clone();
    bad.zones
        .get_mut("Europe/London")
        .unwrap()
        .transitions
        .reverse();
    assert!(Data::new(bad).is_err());
    let mut bad = artifact.tables.clone();
    bad.start = bad.end;
    assert!(Data::new(bad).is_err());
    let mut bad = artifact.tables.clone();
    bad.currencies.insert("BAD".into(), Some(21));
    assert!(Data::new(bad).is_err());
    for json in [
        r#"{"min_fraction":0,"max_fraction":2,"rounding":"ceiling","grouping":"plain"}"#,
        r#"{"min_fraction":0,"max_fraction":2,"rounding":"down","grouping":"plain","extra":true}"#,
    ] {
        assert!(serde_json::from_str::<f::DecimalFormat>(json).is_err());
    }
    assert_eq!(
        f::plural("0", &"x".repeat(4097), "other"),
        Err(Error::TooLarge)
    );
    // The pinned window is narrower, but the core also guards years after offset
    // conversion. Exercise the primitive with explicitly wider test data.
    let mut wide = artifact.tables;
    wide.zones.clear();
    wide.start = -62135596800;
    wide.end = 253402300800;
    let wide = Data::new(wide).unwrap();
    assert!(
        wide.time("0001-01-01T00:00:00Z", "-00:01", f::TimeStyle::H24)
            .is_err()
    );
    assert!(
        wide.time("9999-12-31T23:59:59Z", "+00:01", f::TimeStyle::H24)
            .is_err()
    );
}
#[test]
fn known_currency_without_minor_units_rejects_default_for_dynamic_amount() {
    for rounding in ["Rounding::literal(\"half_even\")", "rounding"] {
        let program = format!(
            r#"app "Currency options" {{layout workspace;
          type Amount=decimal{{precision:18;scale:2;}};
          actor main{{state amount:Amount="1.00";
            state rounding:Rounding="half_even";
            view{{<p>{{format_currency(amount,CurrencyCode::literal("XXX"),CurrencyFormat{{fraction:FractionRule::currency_default(),rounding:{rounding}}})}}</p>}}
          }} }}"#
        );
        let error = source::compile(&program, false).err().unwrap();
        assert_eq!(error.code, "UIX_FORMAT_INVALID_INPUT");
        assert!(error.range.is_some());
        source::compile(&program.replace("currency_default()", "digits(2)"), false).unwrap();
        source::compile(&program.replace("\"XXX\"", "\"JPY\""), false).unwrap();
    }
}

#[test]
fn dynamic_currency_requires_explicit_fraction_in_state_functions_and_components() {
    let program = r#"app "Dynamic currency" {layout workspace;
      type Amount=decimal{precision:18;scale:2;};
      actor main{state amount:Amount="1.00";
        state currency:CurrencyCode="XXX";
        state precision:number=2;
        view{<p>{format_currency(amount,currency,CurrencyFormat{fraction:FractionRule::currency_default(),rounding:Rounding::literal("half_even")})}</p>}
      }}"#;
    for source in [
        program.to_string(),
        program.replace("\"XXX\"", "\"USD\""),
        program.replace("actor main{", "fn money(amount:Amount,currency:CurrencyCode)->text=format_currency(amount,currency,CurrencyFormat{fraction:FractionRule::currency_default(),rounding:Rounding::literal(\"half_even\")}); actor main{"),
        program.replace("actor main{", "component Price{prop currency:CurrencyCode;state amount:Amount=\"1.00\";view{<p>{format_currency(amount,currency,CurrencyFormat{fraction:FractionRule::currency_default(),rounding:Rounding::literal(\"half_even\")})}</p>}} actor main{"),
    ] {
        assert_eq!(source::compile(&source, false).err().unwrap().code, "UIX_FORMAT_INVALID_INPUT");
        source::compile(&source.replace("currency_default()", "digits(2)"), false).unwrap();
    }
    source::compile(
        &program.replace("currency_default()", "digits(precision)"),
        false,
    )
    .unwrap();
    let dynamic_options = program.replace("state precision:number=2;", "state precision:number=2; state options:CurrencyFormat={fraction:{tag:\"digits\",value:2},rounding:\"half_even\"};")
        .replace("format_currency(amount,currency,CurrencyFormat{fraction:FractionRule::currency_default(),rounding:Rounding::literal(\"half_even\")})", "format_currency(amount,currency,options)");
    assert_eq!(
        source::compile(&dynamic_options, false).err().unwrap().code,
        "UIX_FORMAT_INVALID_INPUT"
    );
}
