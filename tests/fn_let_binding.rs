#[path = "support/flow_contract.rs"]
mod flow_contract;

use serde_json::json;
use wodget::{
    check::{self, Policy},
    compile,
    flow_contract::vocabulary::DependencyKind,
    parser,
    web::profile::Profile,
};

fn base_policy() -> Policy {
    Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap()
}

#[test]
fn nested_multi_use_function_calls_bind_arguments_once_and_stay_linear() {
    let fns: String = (1..=15)
        .map(|i| format!("fn step{i}(x: text) -> text = if x != \"\" then x + \":{i}:\" + x else \"empty\";\n"))
        .collect();
    let call = (1..=15).fold("seed + \"_unique_seed_marker\"".to_owned(), |acc, i| {
        format!("step{i}({acc})")
    });
    let source = format!(
        r#"app "Linear let chain" {{
  layout workspace;
  {fns}
  actor main {{
    state seed: text = "ok";
    derive computed_out: text = {call};
    view {{
      <p>{{computed_out}}</p>
    }}
  }}
}}"#
    );
    let out = compile(&source, &base_policy()).unwrap();
    let ir_raw = &out.files["ir.json"];
    let js_raw = &out.files["app.js"];
    let ir: serde_json::Value = serde_json::from_str(ir_raw).unwrap();
    let compact_ir = serde_json::to_string(&ir).unwrap();
    let config_raw = js_raw
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let config: serde_json::Value = serde_json::from_str(config_raw).unwrap();
    let actor_code = config["actors"][0]["code"].as_str().unwrap();
    assert_eq!(ir["schema_version"], 54);
    assert_eq!(
        ir_raw.matches("\"Let\"").count(),
        15,
        "each of the 15 nested multi-use calls should emit exactly one Let node"
    );
    assert_eq!(
        js_raw.matches("_unique_seed_marker").count(),
        1,
        "base argument expression must be emitted once rather than cloned 3^15 times"
    );
    assert!(
        !js_raw.contains("let foldBudget=null;") && !js_raw.contains("documentInteractionIndex"),
        "LET_SCHEMA_VERSION must not inject fold or document_outline helpers into fold-free/doc-free apps"
    );
    assert!(
        actor_code.len() < 8_000,
        "expected linear actor JS size (< 8 KB) for 15-deep tripling chain, got {} bytes",
        actor_code.len()
    );
    assert!(
        compact_ir.len() < 80_000,
        "expected linear compact IR size (< 80 KB) for 15-deep tripling chain, got {} bytes (pretty={})",
        compact_ir.len(),
        ir_raw.len()
    );
}

#[test]
fn single_use_functions_keep_baseline_schema_version_without_let_wrappers() {
    let source = r#"
app "Single use" {
  layout workspace;
  fn decorate(x: text) -> text = "[" + x + "]";
  fn once(x: text) -> text = "prefix:" + x;
  actor main {
    state label: text = "hello";
    view {
      <p>{once(label + "!")}</p>
    }
  }
}
"#;
    let out = compile(source, &base_policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert!(!out.files["ir.json"].contains("\"Let\""));
}

#[test]
fn flow_contracts_preserve_field_sensitivity_and_control_dependencies_across_let_bindings() {
    let source = r#"
app "Let flow precision" {
  layout workspace;
  record Pair { secret: text; public_label: text; }
  data board { out: text = ""; }
  capability publish writes board.out;
  fn select_public_twice(p: Pair) -> text = p.public_label + ":" + p.public_label;
  fn leak_secret_twice(p: Pair) -> text = p.secret + ":" + p.secret;
  fn gate_on_secret(p: Pair) -> text = if p.secret == "yes" then p.public_label else "no";
  actor main {
    uses publish;
    state secret_in: text = "";
    state pub_in: text = "ok";
    action send_safe() {
      invoke publish(select_public_twice(Pair { secret: secret_in, public_label: pub_in }));
    }
    action send_value_leak() {
      invoke publish(leak_secret_twice(Pair { secret: secret_in, public_label: pub_in }));
    }
    action send_control_leak() {
      invoke publish(gate_on_secret(Pair { secret: secret_in, public_label: pub_in }));
    }
    view {
      <input input="secret" bind:value={secret_in}>
      <button on:click={send_safe()}>Safe</button>
    }
  }
}
"#;
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": { "board": { "fields": { "out": "text" } } },
        "capabilities": { "publish": { "store": "board", "field": "out" } },
        "records": { "Pair": { "secret": "text", "public_label": "text" } },
        "actors": { "main": { "reads": [], "uses": ["publish"] } }
    }))
    .unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("secret", "actor:main/secret"),
            flow_contract::argument("sink", "publish", json!([])),
        ],
        &[("no_secret_to_publish", "secret", "sink")],
    );

    let run_only = |action_name: &str| {
        let mut p = parser::parse(source).unwrap();
        p.actors[0].actions.retain(|a| a.name == action_name);
        let view_prog = parser::parse(&source.replace(
            "on:click={send_safe()}",
            &format!("on:click={{{action_name}()}}"),
        ))
        .unwrap();
        p.actors[0].view = view_prog.actors[0].view.clone();
        // Confirm Let node is actually exercised in IR.
        let checked = check::check(&p, &policy).unwrap();
        let ir = wodget::web::emit(&checked).files.remove("ir.json").unwrap();
        assert!(
            ir.contains("\"Let\""),
            "expected Let binding in IR for {action_name}"
        );
        p
    };

    flow_contract::passed(&run_only("send_safe"), &policy, Profile::Legacy, &contract);
    let value_report = flow_contract::violated(
        &run_only("send_value_leak"),
        &policy,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(
        value_report.rules[0].dependency,
        Some(DependencyKind::Value)
    );
    let control_report = flow_contract::violated(
        &run_only("send_control_leak"),
        &policy,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(
        control_report.rules[0].dependency,
        Some(DependencyKind::Control)
    );
}

#[test]
fn guarded_conditional_let_parameters_are_lazy_and_base_tier_helpers_stay_omitted() {
    let source = r#"
app "Guarded let" {
  layout workspace;
  fn get_twice(ok: bool, v: option<text>) -> text =
    if ok then value_or(v, "") + ":" + value_or(v, "") else "none";
  actor main {
    state items: list<text> = ["alpha"];
    state idx: number = -1;
    derive safe: text = get_twice(idx >= 0, item_at(items, idx));
    view {
      <p>{safe}</p>
    }
  }
}
"#;
    let p = parser::parse(source).unwrap();
    let policy = base_policy();
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let out = wodget::web::emit(&checked);
    let js = &out.files["app.js"];
    assert!(
        js.contains("$letlazy") && js.contains("$th(()=>"),
        "conditional Let binding must wrap guarded argument in a memoized lazy thunk"
    );
    assert!(
        !js.contains("documentInteractionIndex"),
        "document-free apps must not emit document_outline helpers"
    );

    // value_or(opt, fb + fb) short-circuits fb when opt is non-null, so fb must also be lazy.
    let vo_source = r#"
app "Guarded value_or let" {
  layout workspace;
  fn fallback_twice(opt: option<text>, fb: text) -> text =
    value_or(opt, fb + ":" + fb);
  actor main {
    state items: list<text> = ["alpha"];
    state idx: number = -1;
    derive safe: text = fallback_twice(item_at(items, 0), value_or(item_at(items, idx), ""));
    view { <p>{safe}</p> }
  }
}
"#;
    let p_vo = parser::parse(vo_source).unwrap();
    let checked_vo = check::check_profile(&p_vo, &policy, Profile::Uix1).unwrap();
    let vo_js = wodget::web::emit(&checked_vo)
        .files
        .remove("app.js")
        .unwrap();
    assert!(
        vo_js.contains("$letlazy") && vo_js.contains("$th(()=>"),
        "value_or fallback Let binding must be lazy because value_or short-circuits"
    );
}

#[test]
fn let_bindings_preserve_evaluation_depth_ceiling_event_capture_and_formatting_checks() {
    // 1. Composing functions whose combined evaluation_depth exceeds resolution_depth (64)
    //    while each function stays within expression_syntax_depth (32) must reject with IR_SIZE.
    let nest_24 = |seed: &str| {
        let mut e = seed.to_owned();
        for _ in 0..24 {
            e = format!("({e} + 1)");
        }
        e
    };
    let deep_src = format!(
        r#"app "Too deep" {{
  layout workspace;
  fn f1(n: number) -> number = {} + n;
  fn f2(n: number) -> number = f1({}) + n;
  fn f3(n: number) -> number = f2({}) + n;
  actor main {{
    state s: number = 1;
    view {{ <p>{{f3(s + 1)}}</p> }}
  }}
}}"#,
        nest_24("n"),
        nest_24("n"),
        nest_24("n"),
    );
    let err = compile(&deep_src, &base_policy()).err().unwrap();
    assert_eq!(err.code, "IR_SIZE");

    // 2. Self-contained Let in an event handler coalesces into a single $capture0 slot.
    let event_src = r#"
app "Event capture" {
  layout workspace;
  record Pair { secret: text; pub_label: text; }
  fn label_twice(p: Pair) -> text = p.pub_label + ":" + p.pub_label;
  actor main {
    state s: text = "hidden";
    state pub_v: text = "shown";
    state out: text = "";
    action save(v: text) { set out = v; }
    view {
      <button on:click={save(label_twice(Pair { secret: s, pub_label: pub_v }))}>{out}</button>
    }
  }
}
"#;
    let event_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "Pair": { "secret": "text", "pub_label": "text" } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let event_out = compile(event_src, &event_policy).unwrap();
    let js = &event_out.files["app.js"];
    assert!(js.contains("$capture0"));
    assert!(
        !js.contains("$capture1"),
        "self-contained Let expression must be captured as one scalar slot, not decomposed"
    );

    // 3. UIX-13 formatting functions keep compile-time constant currency & option validation.
    let valid_ccy = r#"
app "Formatting valid" {
  layout workspace;
  type Money = decimal { precision: 12; scale: 2; };
  fn fmt_twice(amt: Money) -> text =
    format_currency(amt, CurrencyCode::literal("USD"), CurrencyFormat {
      fraction: FractionRule::currency_default(),
      rounding: Rounding::literal("half_even")
    }) + " (" + format_currency(amt, CurrencyCode::literal("USD"), CurrencyFormat {
      fraction: FractionRule::currency_default(),
      rounding: Rounding::literal("half_even")
    }) + ")";
  actor main {
    state price: Money = "12.50";
    view { <p>{fmt_twice(price)}</p> }
  }
}
"#;
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let p_valid = parser::parse(valid_ccy).unwrap();
    check::check_profile(&p_valid, &fmt_policy, Profile::Uix1).unwrap();

    let invalid_opt = r#"
app "Formatting invalid" {
  layout workspace;
  type Money = decimal { precision: 12; scale: 2; };
  fn bad_twice(amt: Money, opt: DecimalFormat) -> text =
    format_decimal(amt, opt) + ":" + format_decimal(amt, opt);
  actor main {
    state price: Money = "12.50";
    view {
      <p>{bad_twice(price, DecimalFormat {
        min_fraction: 5,
        max_fraction: 2,
        rounding: Rounding::literal("half_even"),
        grouping: Grouping::literal("grouped")
      })}</p>
    }
  }
}
"#;
    let p_invalid = parser::parse(invalid_opt).unwrap();
    let fmt_err = check::check_profile(&p_invalid, &fmt_policy, Profile::Uix1)
        .err()
        .unwrap();
    assert_eq!(fmt_err.code, "UIX_FORMAT_INVALID_INPUT");

    // 4. Helper functions constructing formatting options with multi-use parameters must not
    //    wrap their result in ExprKind::Let, which would hide FractionRule::digits(2) or
    //    invalid DecimalFormat fields from the formatting checker.
    let helper_fmt_valid = r#"
app "Formatting helper valid" {
  layout workspace;
  type Money = decimal { precision: 12; scale: 2; };
  fn make_fixed_format(flag: bool) -> CurrencyFormat = CurrencyFormat {
    fraction: FractionRule::digits(if flag && flag then 2 else 2),
    rounding: Rounding::literal("half_even")
  };
  actor main {
    state price: Money = "12.50";
    state code: CurrencyCode = "USD";
    state use_fixed: bool = true;
    view {
      <p>{format_currency(price, code, make_fixed_format(use_fixed && true))}</p>
    }
  }
}
"#;
    let p_helper_valid = parser::parse(helper_fmt_valid).unwrap();
    check::check_profile(&p_helper_valid, &fmt_policy, Profile::Uix1).unwrap();

    let helper_const_invalid = r#"
app "Formatting helper const invalid" {
  layout workspace;
  type Money = decimal { precision: 12; scale: 2; };
  fn bad_decimal_const(tag: text) -> DecimalFormat = DecimalFormat {
    min_fraction: 5,
    max_fraction: 2,
    rounding: if tag == tag then Rounding::literal("half_even") else Rounding::literal("half_up"),
    grouping: Grouping::literal("grouped")
  };
  actor main {
    state price: Money = "12.50";
    state mode: text = "a";
    view {
      <p>{format_decimal(price, bad_decimal_const(mode + "!"))}</p>
    }
  }
}
"#;
    let p_helper_invalid = parser::parse(helper_const_invalid).unwrap();
    let helper_err = check::check_profile(&p_helper_invalid, &fmt_policy, Profile::Uix1)
        .err()
        .unwrap();
    assert_eq!(helper_err.code, "UIX_FORMAT_INVALID_INPUT");
}
