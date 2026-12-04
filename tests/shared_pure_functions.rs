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
fn forwarded_slot_binding_counts_only_mounts_with_plain_fills() {
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {}, "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    for plain in [0, 9, 10] {
        let mounts = (0..10)
            .map(|i| {
                let fill = if i < plain {
                    r#"<fill name="out" let:q="amount"><p>{amount}</p></fill>"#
                } else {
                    ""
                };
                format!(r#"<Relay price={{price}} seed={{seed + {i}}}>{fill}</Relay>"#)
            })
            .collect::<String>();
        let source = r#"app "Forwarded binding counts" {
  layout workspace;
  type Money = decimal { precision: 12; scale: 2; };
  fn badge(x: number) -> number =
    if x < 0 then 0 else ((x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6)) - ((x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6)) + 1;
  component Leaf {
    prop seed: number;
    slot body(v: number);
    view { <slot name="body" v={badge(seed)}><p>{v}</p></slot> }
  }
  component Relay {
    prop price: Money;
    prop seed: number;
    slot out(q: number);
    view {
      <Leaf seed={seed}>
        <fill name="body" let:v="forwarded">
          <slot name="out" q={forwarded}>
            <p>{format_decimal(price, DecimalFormat {
              min_fraction: q, max_fraction: 2, rounding: Rounding::literal("half_even"),
              grouping: Grouping::literal("grouped")
            })}</p>
          </slot>
        </fill>
      </Leaf>
    }
  }
  actor main {
    state price: Money = "12.50";
    state seed: number = 1;
    view { <div>MOUNTS</div> }
  }
}"#
        .replace("MOUNTS", &mounts);
        let program = parser::parse(&source).unwrap();
        let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
        let output = wodget::web::emit(&checked);
        let ir: serde_json::Value = serde_json::from_str(&output.files["ir.json"]).unwrap();
        assert_eq!(
            count_named_user_calls(&ir["actors"][0]["view"], "badge"),
            plain,
            "{plain} mounts replaced the formatting fallback"
        );
        assert_eq!(ir.get("functions").is_some(), plain != 0);
    }
}

#[test]
fn repeated_forwarded_binding_queries_stay_bounded_by_the_component_graph() {
    let mut components = String::from(
        r#"component Relay0 {
    prop x: number;
    slot body(v: number);
    view { <slot name="body" v={badge(x)}><p>{v}</p></slot> }
  }"#,
    );
    for level in 1..=12 {
        let prev = level - 1;
        let mount = format!(
            r#"<Relay{prev} x={{x}}><fill name="body" let:v="n"><slot name="body" v={{n}}></slot></fill></Relay{prev}>"#
        );
        components.push_str(&format!(
            r#"component Relay{level} {{
    prop x: number;
    slot body(v: number);
    view {{ <div>{mount}{mount}</div> }}
  }}"#
        ));
    }
    let source = format!(
        r#"app "Repeated binding queries" {{
  layout workspace;
  fn badge(x: number) -> number = (x + 1) * (x + 2);
  {components}
  actor main {{
    state x: number = 1;
    view {{ <Relay12 x={{x}}><fill name="body" let:v="value"><p>{{value}}</p></fill></Relay12> }}
  }}
}}"#
    );
    let program = parser::parse(&source).unwrap();
    let (visits, _) = check::shared_planner_work_counts(&program);
    assert!(visits < 256, "12 levels of relays needed {visits} visits");
}

#[test]
fn deferred_call_planning_obeys_owner_and_aggregate_composition_limits() {
    use wodget::limits::CompilerLimits;

    let actor = r#"actor alpha {
    state x: number = 1;
    view { <div><Card x={bump(x)}></Card><Card x={bump(x + 1)}></Card></div> }
  }"#;
    let source = format!(
        r#"app "Deferred planning limits" {{
  layout workspace;
  fn bump(x: number) -> number = x + 1;
  component Card {{ prop x: number; view {{ <p>{{x}}</p> }} }}
  {actor}
  {}
}}"#,
        actor.replace("alpha", "beta")
    );
    let both = parser::parse(&source).unwrap();
    let mut one = both.clone();
    one.actors.pop();
    let admitted = |program, name: &str, limit| {
        let mut limits = CompilerLimits::default();
        limits.set(name, limit).unwrap();
        limits.run(|| check::shared_planner_work_counts(program).0 != usize::MAX)
    };
    assert!(!admitted(&one, "composition_work", 1));
    let bound = |name| (2..256).find(|&limit| admitted(&one, name, limit)).unwrap();
    let per_actor = bound("composition_work");
    assert!(admitted(&both, "composition_work", per_actor));

    let mut limits = CompilerLimits::default();
    limits.set("composition_work", per_actor).unwrap();
    let one_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3, "data": {}, "capabilities": {},
        "actors": {"alpha": {"reads": [], "uses": []}}
    }))
    .unwrap();
    let error = limits
        .run(|| check::check_profile(&one, &one_policy, Profile::Uix1))
        .err()
        .unwrap();
    assert_eq!(error.code, "UIX_SLOT");

    limits
        .set("composition_total_work", bound("composition_total_work"))
        .unwrap();
    let rejected = limits.run(|| check::shared_planner_work_counts(&both));
    assert_eq!(rejected, (usize::MAX, usize::MAX));
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3, "data": {}, "capabilities": {},
        "actors": {"alpha": {"reads": [], "uses": []}, "beta": {"reads": [], "uses": []}}
    }))
    .unwrap();
    let error = limits
        .run(|| check::check_profile(&both, &policy, Profile::Uix1))
        .err()
        .unwrap();
    assert_eq!(error.code, "UIX_SLOT");
    assert_eq!(error.line, both.actors[1].span.line);
}

#[test]
fn unmounted_template_pays_for_collecting_omitted_defaults_on_each_child() {
    let props = (0..12)
        .map(|i| format!("prop p{i}: number = bump({i});\n"))
        .collect::<String>();
    let source = |mounts| {
        let children = "<Card></Card>".repeat(mounts);
        format!(
            r#"app "Unused summary budget" {{
  layout workspace;
  fn bump(x: number) -> number = x + 1;
  component Card {{ {props} view {{ <p>{{p0}}</p> }} }}
  component Unused {{ view {{ <div>{children}</div> }} }}
  actor main {{ view {{ <p>Idle</p> }} }}
}}"#
        )
    };
    let mut limits = wodget::limits::CompilerLimits::default();
    limits.set("composition_work", 256).unwrap();
    let small = parser::parse(&source(1)).unwrap();
    let large = parser::parse(&source(16)).unwrap();
    assert_ne!(
        limits.run(|| check::shared_planner_work_counts(&small).0),
        usize::MAX
    );
    let policy = base_policy();
    let error = limits
        .run(|| check::check_profile(&large, &policy, Profile::Uix1))
        .err()
        .unwrap();
    assert_eq!(error.code, "UIX_SLOT");
    assert_eq!(error.line, large.components[1].span.line);
}

#[test]
fn diamond_call_graph_compiles_in_linear_ir_and_js_size() {
    // 15-step quadrupling diamond (16 call levels == default function_depth):
    // 4^15 = 1,073,741,824 virtual leaf expansions without shared pure functions.
    let mut defs = String::from("fn q0(x: number) -> number = (x + x) + (x + x);\n");
    for i in 1..=15 {
        let prev = i - 1;
        defs.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let source = format!(
        r#"app "Diamond shared fns" {{
  layout workspace;
  {defs}
  actor main {{
    state seed: number = 1;
    derive total: number = q15(seed);
    view {{
      <p>{{total}}</p>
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

    assert_eq!(ir["schema_version"], 56);
    assert_eq!(
        ir["functions"].as_array().unwrap().len(),
        15,
        "q0..q14 are each called >= 2 times and should be emitted once in ir.functions"
    );
    assert!(
        actor_code.contains("const $fn=harden("),
        "actor code should emit hardened $fn table"
    );
    assert!(
        actor_code.len() < 8_000,
        "expected linear actor JS size (< 8 KB) for 4^15 diamond call graph, got {} bytes",
        actor_code.len()
    );
    assert!(
        compact_ir.len() < 120_000,
        "expected linear compact IR size (< 120 KB) for 4^15 diamond call graph, got {} bytes",
        compact_ir.len()
    );

    // Exceeding function_depth (17 > 16) must still fail closed with FUNCTION_CYCLE.
    let too_deep = source
        .replace(
            "actor main {",
            "fn q16(x: number) -> number = q15(x) + q15(x);\n  actor main {",
        )
        .replace("q15(seed)", "q16(seed)");
    assert_eq!(
        compile(&too_deep, &base_policy()).err().unwrap().code,
        "FUNCTION_CYCLE"
    );
}

#[test]
fn multi_call_helper_body_is_emitted_once_per_actor_while_single_call_stays_inline() {
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "alpha": { "reads": [], "uses": [] },
            "beta": { "reads": [], "uses": [] }
        }
    }))
    .unwrap();
    let source = r#"
app "Per-actor shared fns" {
  layout workspace;
  fn badge(s: text) -> text = "[__shared_badge_marker__:" + s + "::" + s + "::" + s + "]";
  fn once_only(s: text) -> text = "(__once_marker__:" + s + ")";
  actor alpha {
    state a: text = "one";
    state b: text = "two";
    view {
      <div>
        <span>{badge(a)}</span>
        <span>{badge(b)}</span>
        <span>{badge(a + b)}</span>
        <span>{badge(b + a)}</span>
        <span>{badge(a + ":" + b)}</span>
        <span>{badge(a + "!" + b)}</span>
        <span>{badge(b + "!" + a)}</span>
        <span>{badge(a + "-" + b)}</span>
        <span>{once_only(a)}</span>
      </div>
    }
  }
  actor beta {
    state c: text = "three";
    view {
      <p>{badge(c)}</p>
    }
  }
}
"#;
    let out = compile(source, &policy).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 56);
    let fn_names: Vec<&str> = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(fn_names, vec!["badge"]);

    let config_raw = out.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let config: serde_json::Value = serde_json::from_str(config_raw).unwrap();
    let alpha_code = config["actors"][0]["code"].as_str().unwrap();
    let beta_code = config["actors"][1]["code"].as_str().unwrap();

    assert_eq!(
        alpha_code.matches("__shared_badge_marker__").count(),
        1,
        "shared function body marker must appear once in alpha's $fn table despite 5 call sites"
    );
    assert_eq!(alpha_code.matches("__once_marker__").count(), 1);
    assert!(
        !beta_code.contains("$fn") && !beta_code.contains("$call"),
        "beta only calls badge once and must keep it inline without $fn or $call"
    );
    assert_eq!(
        beta_code.matches("__shared_badge_marker__").count(),
        1,
        "beta should inline its single call to badge"
    );
}

#[test]
fn flow_contracts_preserve_call_site_field_and_control_precision_across_shared_functions() {
    let source = r#"
app "Shared fn flow precision" {
  layout workspace;
  record Pair { first: text; second: text; }
  data board { out: text = ""; }
  capability publish writes board.out;
  fn pick_second(p: Pair) -> text = "[picked-second-value-prefix:" + p.second + "::" + p.second + "::" + p.second + "]";
  fn gate_first(p: Pair) -> text = if p.first == "allow" then "[allowed-second-value:" + p.second + "::" + p.second + "]" else "[denied-access-result-value]";
  actor main {
    uses publish;
    state secret_in: text = "";
    state pub_in: text = "ok";
    derive benign_preview: text =
      pick_second(Pair { first: "a", second: pub_in })
      + pick_second(Pair { first: "b", second: pub_in })
      + pick_second(Pair { first: "c", second: pub_in })
      + pick_second(Pair { first: "d", second: pub_in })
      + pick_second(Pair { first: "e", second: pub_in })
      + pick_second(Pair { first: "f", second: pub_in })
      + gate_first(Pair { first: "allow", second: pub_in })
      + gate_first(Pair { first: "allow", second: pub_in })
      + gate_first(Pair { first: "allow", second: pub_in })
      + gate_first(Pair { first: "allow", second: pub_in })
      + gate_first(Pair { first: "allow", second: pub_in })
      + gate_first(Pair { first: "allow", second: pub_in });
    action send_safe() {
      invoke publish(pick_second(Pair { first: secret_in, second: pub_in }));
    }
    action send_value_leak() {
      invoke publish(pick_second(Pair { first: pub_in, second: secret_in }));
    }
    action send_control_leak() {
      invoke publish(gate_first(Pair { first: secret_in, second: pub_in }));
    }
    view {
      <p>{benign_preview}</p>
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
        "records": { "Pair": { "first": "text", "second": "text" } },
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
        let checked = check::check(&p, &policy).unwrap();
        let ir = wodget::web::emit(&checked).files.remove("ir.json").unwrap();
        assert!(
            ir.contains("\"UserCall\""),
            "expected UserCall in IR for {action_name}"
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
fn unused_and_generic_accompanied_diamonds_compile_without_polluting_live_ir() {
    let mut defs = String::from("fn q0(x: number) -> number = (x + x) + (x + x);\n");
    for i in 1..=15 {
        let prev = i - 1;
        defs.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }

    // 1. Unused 15-deep diamond compiles cleanly without IR_SIZE and leaves live IR at 38.
    let unused_src = format!(
        r#"app "Unused diamond" {{
  layout workspace;
  {defs}
  actor main {{
    view {{ <p>Idle</p> }}
  }}
}}"#
    );
    let unused_out = compile(&unused_src, &base_policy()).unwrap();
    let unused_ir: serde_json::Value = serde_json::from_str(&unused_out.files["ir.json"]).unwrap();
    assert_eq!(unused_ir["schema_version"], 38);
    assert!(unused_ir.get("functions").is_none());

    // 2. Diamond alongside a generic declaration compiles under web-uix-1 without IR_SIZE.
    let generic_src = format!(
        r#"app "Generic + diamond" {{
  layout workspace;
  fn id<T:Value>(v: T) -> T = v;
  {defs}
  actor main {{
    state seed: number = 1;
    derive total: number = q15(id::<number>(seed));
    view {{ <p>{{total}}</p> }}
  }}
}}"#
    );
    let p_gen = parser::parse(&generic_src).unwrap();
    let policy = base_policy();
    let checked_gen = check::check_profile(&p_gen, &policy, Profile::Uix1).unwrap();
    let gen_out = wodget::web::emit(&checked_gen);
    assert!(gen_out.files["app.js"].contains("const $call="));
    assert!(gen_out.files["app.js"].contains("100000"));
}

#[test]
fn shared_functions_enforce_lazy_conditional_params_eval_depth_and_deep_flow_dag() {
    // 1. Conditional parameter in multi-call shared function wraps guarded argument in $th.
    let lazy_src = r#"
app "Guarded shared fn" {
  layout workspace;
  fn get_or_none(ok: bool, v: option<text>) -> text =
    if ok then "[guarded-value-prefix:" + value_or(v, "") + "::" + value_or(v, "") + "::" + value_or(v, "") + "]" else "[guarded-none-placeholder-text]";
  actor main {
    state items: list<text> = ["alpha"];
    state idx: number = -1;
    derive a: text = get_or_none(idx >= 0, item_at(items, idx));
    derive b: text = get_or_none(true, item_at(items, 0));
    derive c: text = get_or_none(idx == 0, item_at(items, 0));
    derive d: text = get_or_none(idx > 0, item_at(items, idx));
    derive e: text = get_or_none(idx < 0, item_at(items, idx));
    derive f: text = get_or_none(idx != 0, item_at(items, idx));
    view { <p>{a + ":" + b + ":" + c + ":" + d + ":" + e + ":" + f}</p> }
  }
}
"#;
    let p_lazy = parser::parse(lazy_src).unwrap();
    let policy = base_policy();
    let checked_lazy = check::check_profile(&p_lazy, &policy, Profile::Uix1).unwrap();
    let lazy_js = wodget::web::emit(&checked_lazy)
        .files
        .remove("app.js")
        .unwrap();
    assert!(
        lazy_js.contains("$th(()=>") && lazy_js.contains("locals[\\\"v\\\"]()"),
        "shared function must pass and read conditionally-evaluated parameter lazily"
    );

    // 2. Combined evaluation_depth > 64 across UserCall chain rejects monotonically with IR_SIZE.
    let nest_24 = |seed: &str| {
        let mut e = seed.to_owned();
        for _ in 0..24 {
            e = format!("({e} + 1)");
        }
        e
    };
    let deep_shared = format!(
        r#"app "Deep UserCall" {{
  layout workspace;
  fn f1(n: number) -> number = {};
  fn f2(n: number) -> number = f1({}) + f1(1);
  fn f3(n: number) -> number = f2({}) + f2(1);
  actor main {{
    state s: number = 1;
    view {{ <p>{{f3(s + 1) + f3(2)}}</p> }}
  }}
}}"#,
        nest_24("n"),
        nest_24("n"),
        nest_24("n"),
    );
    assert_eq!(
        compile(&deep_shared, &base_policy()).err().unwrap().code,
        "IR_SIZE"
    );

    // 3. 15-deep UserCall DAG with field projection + arithmetic passes flow-contract lowering
    //    without step-chain blowup or FLOW_CONTRACT_INCOMPLETE.
    let mut flow_defs = String::from("fn d0(x: number) -> number = (x + 1) + (x + 2);\n");
    for i in 1..=15 {
        let prev = i - 1;
        flow_defs.push_str(&format!(
            "fn d{i}(x: number) -> number = d{prev}(x + 1) + d{prev}(x + 2);\n"
        ));
    }
    let flow_src = format!(
        r#"app "Deep flow DAG" {{
  layout workspace;
  record Pair {{ secret: text; pub_n: number; }}
  data board {{ out: number = 0; }}
  capability publish writes board.out;
  {flow_defs}
  actor main {{
    uses publish;
    state secret_in: text = "";
    state pub_in: number = 1;
    action send() {{
      invoke publish(d15((Pair {{ secret: secret_in, pub_n: pub_in }}).pub_n));
    }}
    view {{
      <input input="secret" bind:value={{secret_in}}>
      <button on:click={{send()}}>Send</button>
    }}
  }}
}}"#
    );
    let flow_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": { "board": { "fields": { "out": "number" } } },
        "capabilities": { "publish": { "store": "board", "field": "out" } },
        "records": { "Pair": { "secret": "text", "pub_n": "number" } },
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
    let flow_prog = parser::parse(&flow_src).unwrap();
    flow_contract::passed(&flow_prog, &flow_policy, Profile::Legacy, &contract);
}

#[test]
fn round2_value_or_laziness_transform_eval_depth_lazy_diamond_and_unused_component() {
    // 1. value_or(opt, fb) short-circuits fb, so shared fn must wrap fb in $th.
    let vo_src = r#"
app "Shared value_or" {
  layout workspace;
  fn fallback(opt: option<text>, fb: text) -> text =
    "[fallback-prefix-text:" + value_or(opt, fb) + "::" + value_or(opt, fb) + "::" + value_or(opt, fb) + "]";
  actor main {
    state items: list<text> = ["alpha"];
    state idx: number = -1;
    derive a: text = fallback(item_at(items, 0), value_or(item_at(items, idx), ""));
    derive b: text = fallback(item_at(items, 0), "ok-b");
    derive c: text = fallback(item_at(items, 0), "ok-c");
    derive d: text = fallback(item_at(items, 0), "ok-d");
    derive e: text = fallback(item_at(items, 0), "ok-e");
    derive f: text = fallback(item_at(items, 0), "ok-f");
    view { <p>{a + b + c + d + e + f}</p> }
  }
}
"#;
    let p_vo = parser::parse(vo_src).unwrap();
    let policy = base_policy();
    let checked_vo = check::check_profile(&p_vo, &policy, Profile::Uix1).unwrap();
    let vo_js = wodget::web::emit(&checked_vo)
        .files
        .remove("app.js")
        .unwrap();
    assert!(
        vo_js.contains("$th(()=>") && vo_js.contains("locals[\\\"fb\\\"]()"),
        "value_or fallback parameter in shared fn must be lazy"
    );

    // 2. compute_param_eval_depth must propagate through Transform (map) bindings.
    let mut inner = "item".to_owned();
    for _ in 0..25 {
        inner = format!("({inner} + 1)");
    }
    let map_deep = format!(
        r#"app "Deep map UserCall" {{
  layout workspace;
  fn map_deep(xs: list<number>) -> list<number> = map(xs, item => {inner});
  actor main {{
    state seed: list<number> = [1];
    derive a: list<number> = map_deep(map_deep(map_deep(seed)));
    derive b: list<number> = map_deep(seed);
    view {{ <p>{{length(a) + length(b)}}</p> }}
  }}
}}"#
    );
    assert_eq!(
        compile(&map_deep, &base_policy()).err().unwrap().code,
        "IR_SIZE"
    );

    // 3. 15-level 4-way diamond with a guarded/lazy parameter must emit in linear time.
    let mut lazy_defs =
        String::from("fn q0(ok: bool, x: number) -> number = if ok then x + x else 0;\n");
    for i in 1..=15 {
        let prev = i - 1;
        lazy_defs.push_str(&format!(
            "fn q{i}(ok: bool, x: number) -> number = (q{prev}(ok, x) + q{prev}(ok, x)) + (q{prev}(ok, x) + q{prev}(ok, x));\n"
        ));
    }
    let lazy_diamond = format!(
        r#"app "Lazy diamond" {{
  layout workspace;
  {lazy_defs}
  actor main {{
    state flag: bool = false;
    state seed: number = 1;
    derive total: number = q15(flag, seed);
    view {{ <p>{{total}}</p> }}
  }}
}}"#
    );
    let lazy_out = compile(&lazy_diamond, &base_policy()).unwrap();
    assert!(lazy_out.files["app.js"].contains("$th(()=>"));

    // 4. Unused component calling a leaf helper twice must not pollute ir.functions or schema 56.
    let unused_comp = r#"
app "Unused component" {
  layout workspace;
  fn helper(x: text) -> text = "[" + x + ":" + x + "]";
  component Unused {
    view { <p>{helper("a") + helper("b")}</p> }
  }
  actor main {
    view { <p>Idle</p> }
  }
}
"#;
    let unused_out = compile(unused_comp, &base_policy()).unwrap();
    let unused_ir: serde_json::Value = serde_json::from_str(&unused_out.files["ir.json"]).unwrap();
    assert_eq!(unused_ir["schema_version"], 38);
    assert!(unused_ir.get("functions").is_none());
}

#[test]
fn formatting_options_stay_visible_across_one_and_multiple_helper_calls() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();

    // Helper returning CurrencyFormat with explicit FractionRule::digits(2):
    // must succeed with a dynamic CurrencyCode at both 1 call site and 2+ call sites.
    let one_call = r#"
app "Format helper one call" {
  layout workspace;
  type Money = decimal { precision: 12; scale: 2; };
  fn fixed_currency() -> CurrencyFormat = CurrencyFormat {
    fraction: FractionRule::digits(2),
    rounding: Rounding::literal("half_even")
  };
  actor main {
    state price: Money = "12.50";
    state code: CurrencyCode = "USD";
    view { <p>{format_currency(price, code, fixed_currency())}</p> }
  }
}
"#;
    let p1 = parser::parse(one_call).unwrap();
    check::check_profile(&p1, &fmt_policy, Profile::Uix1).unwrap();

    let multi_call = r#"
app "Format helper multi call" {
  layout workspace;
  type Money = decimal { precision: 12; scale: 2; };
  fn fixed_currency() -> CurrencyFormat = CurrencyFormat {
    fraction: FractionRule::digits(2),
    rounding: Rounding::literal("half_even")
  };
  actor main {
    state price_a: Money = "12.50";
    state price_b: Money = "99.95";
    state code: CurrencyCode = "USD";
    view {
      <div>
        <p>{format_currency(price_a, code, fixed_currency())}</p>
        <p>{format_currency(price_b, code, fixed_currency())}</p>
        <p>{format_currency(price_a, code, fixed_currency())}</p>
        <p>{format_currency(price_b, code, fixed_currency())}</p>
        <p>{format_currency(price_a, code, fixed_currency())}</p>
        <p>{format_currency(price_b, code, fixed_currency())}</p>
      </div>
    }
  }
}
"#;
    let p2 = parser::parse(multi_call).unwrap();
    check::check_profile(&p2, &fmt_policy, Profile::Uix1).unwrap();

    // Invalid options constructed by a multi-call helper must still be rejected.
    let invalid_default_dynamic = r#"
app "Format helper invalid default" {
  layout workspace;
  type Money = decimal { precision: 12; scale: 2; };
  fn default_currency() -> CurrencyFormat = CurrencyFormat {
    fraction: FractionRule::currency_default(),
    rounding: Rounding::literal("half_even")
  };
  actor main {
    state price: Money = "12.50";
    state code: CurrencyCode = "USD";
    view {
      <div>
        <p>{format_currency(price, code, default_currency())}</p>
        <p>{format_currency(price, code, default_currency())}</p>
      </div>
    }
  }
}
"#;
    let p_bad_ccy = parser::parse(invalid_default_dynamic).unwrap();
    assert_eq!(
        check::check_profile(&p_bad_ccy, &fmt_policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "UIX_FORMAT_INVALID_INPUT"
    );

    let invalid_decimal = r#"
app "Format helper invalid decimal" {
  layout workspace;
  type Money = decimal { precision: 12; scale: 2; };
  fn bad_decimal() -> DecimalFormat = DecimalFormat {
    min_fraction: 5,
    max_fraction: 2,
    rounding: Rounding::literal("half_even"),
    grouping: Grouping::literal("grouped")
  };
  actor main {
    state price: Money = "12.50";
    view {
      <div>
        <p>{format_decimal(price, bad_decimal())}</p>
        <p>{format_decimal(price, bad_decimal())}</p>
      </div>
    }
  }
}
"#;
    let p_bad_dec = parser::parse(invalid_decimal).unwrap();
    assert_eq!(
        check::check_profile(&p_bad_dec, &fmt_policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "UIX_FORMAT_INVALID_INPUT"
    );
}

#[test]
fn shared_call_budget_uses_function_steps_independently_of_fold_steps() {
    let source = r#"
app "Nested shared calls" {
  layout workspace;
  fn leaf(x: text) -> text = "[leaf-payload-prefix:" + x + "::" + x + "::" + x + "]";
  fn outer(x: text) -> text = "[outer-payload-prefix:" + leaf(x) + "::" + leaf(x) + "::" + leaf(x) + "]";
  actor main {
    state s: text = "ok";
    view {
      <div>
        <p>{outer(s)}</p>
        <p>{outer(s + "1")}</p>
        <p>{outer(s + "2")}</p>
        <p>{outer(s + "3")}</p>
        <p>{outer(s + "4")}</p>
        <p>{outer(s + "5")}</p>
        <p>{outer(s + "6")}</p>
        <p>{outer(s + "7")}</p>
      </div>
    }
  }
}
"#;
    let mut fold_one = wodget::limits::CompilerLimits::default();
    fold_one.set("fold_steps", 1usize).unwrap();
    let out_fold_one = fold_one.run(|| compile(source, &base_policy())).unwrap();
    let ir_fold_one: serde_json::Value =
        serde_json::from_str(&out_fold_one.files["ir.json"]).unwrap();
    let js_fold_one = &out_fold_one.files["app.js"];
    assert!(
        js_fold_one.contains("++$cb.n>100000"),
        "fold_steps=1 must not constrain $call in a fold-free app"
    );
    assert!(
        !js_fold_one.contains("++$cb.n>1)"),
        "$call must not read fold_steps"
    );
    assert_eq!(ir_fold_one["runtime_limits"]["fold_steps"], 1);
    assert!(
        ir_fold_one["runtime_limits"]
            .get("function_steps")
            .is_none()
    );

    let mut fn_two = wodget::limits::CompilerLimits::default();
    fn_two.set("function_steps", 2usize).unwrap();
    let out_fn_two = fn_two.run(|| compile(source, &base_policy())).unwrap();
    let ir_fn_two: serde_json::Value = serde_json::from_str(&out_fn_two.files["ir.json"]).unwrap();
    assert!(
        out_fn_two.files["app.js"].contains("++$cb.n>2"),
        "function_steps override must be substituted into $call"
    );
    assert_eq!(ir_fn_two["runtime_limits"]["function_steps"], 2);
}

#[test]
fn compile_only_sharing_never_leaks_into_unused_component_ir() {
    let source = r#"
app "Compile-only unused component" {
  layout workspace;
  fn helper(x: text) -> text = "[helper-body:" + x + "::" + x + "::" + x + "]";
  fn unused_caller(x: text) -> text = helper(x) + ":" + helper(x);
  component UnusedCard {
    view {
      <p>{helper("unused")}</p>
    }
  }
  actor main {
    view {
      <p>Static live text</p>
    }
  }
}
"#;
    let out = compile(source, &base_policy()).unwrap();
    let ir_raw = &out.files["ir.json"];
    let ir: serde_json::Value = serde_json::from_str(ir_raw).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert!(ir.get("functions").is_none());
    assert!(
        !ir_raw.contains("\"UserCall\""),
        "unused component must not retain a dangling UserCall from compile-only sharing"
    );

    // Unused declarations must still be type-checked.
    let bad_unused = source.replace(r#"helper("unused")"#, "helper(123)");
    assert!(compile(&bad_unused, &base_policy()).is_err());
}

#[test]
fn per_actor_cost_model_keeps_small_and_cross_actor_single_calls_inline() {
    let two_actor_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "alpha": { "reads": [], "uses": [] },
            "beta": { "reads": [], "uses": [] }
        }
    }))
    .unwrap();

    // Two actors each calling a helper once must keep it inline in both actors.
    let cross_actor = r#"
app "Cross actor single calls" {
  layout workspace;
  fn label(x: text) -> text = "[label-prefix:" + x + ":suffix]";
  actor alpha {
    state a: text = "one";
    view { <p>{label(a)}</p> }
  }
  actor beta {
    state b: text = "two";
    view { <p>{label(b)}</p> }
  }
}
"#;
    let out_cross = compile(cross_actor, &two_actor_policy).unwrap();
    let ir_cross: serde_json::Value = serde_json::from_str(&out_cross.files["ir.json"]).unwrap();
    assert_eq!(ir_cross["schema_version"], 38);
    assert!(ir_cross.get("functions").is_none());
    assert!(!out_cross.files["ir.json"].contains("\"UserCall\""));
    assert!(!out_cross.files["app.js"].contains("const $fn="));
    assert!(!out_cross.files["app.js"].contains("const $call="));

    // A single actor calling a tiny helper twice where the $fn/$call wrapper costs more than
    // inlining must keep it inline.
    let tiny_two_calls = r#"
app "Tiny helper two calls" {
  layout workspace;
  fn wrap(x: text) -> text = "[" + x + "]";
  actor main {
    state a: text = "one";
    state b: text = "two";
    view { <p>{wrap(a) + wrap(b)}</p> }
  }
}
"#;
    let out_tiny = compile(tiny_two_calls, &base_policy()).unwrap();
    let ir_tiny: serde_json::Value = serde_json::from_str(&out_tiny.files["ir.json"]).unwrap();
    assert_eq!(ir_tiny["schema_version"], 38);
    assert!(ir_tiny.get("functions").is_none());
    assert!(!out_tiny.files["app.js"].contains("const $fn="));
}

#[test]
fn unused_component_calling_deep_diamond_checks_bounded_without_polluting_ir() {
    let mut defs = String::from("fn q0(x: number) -> number = (x + x) + (x + x);\n");
    for i in 1..=15 {
        let prev = i - 1;
        defs.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let source = format!(
        r#"app "Unused diamond component" {{
  layout workspace;
  {defs}
  component UnusedDiamond {{
    view {{ <p>{{q15(1)}}</p> }}
  }}
  actor main {{
    view {{ <p>Static live text</p> }}
  }}
}}"#
    );
    let out = compile(&source, &base_policy()).unwrap();
    let ir_raw = &out.files["ir.json"];
    let ir: serde_json::Value = serde_json::from_str(ir_raw).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert!(ir.get("functions").is_none());
    assert!(
        !ir_raw.contains("\"UserCall\""),
        "serialized IR must contain no dangling UserCall from an unused diamond component"
    );

    // A genuine type error in the unused component must still be rejected.
    let bad = source.replace("q15(1)", r#"q15("not-a-number")"#);
    let err = compile(&bad, &base_policy()).err().unwrap();
    assert_eq!(err.code, "TYPE");
}

#[test]
fn formatting_constants_are_preserved_through_wrappers_and_identity_helpers_stay_inline() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();

    let make_src = |min_arg: usize, extra_calls: usize| {
        let extras: String = (0..extra_calls)
            .map(|i| format!("<p>{{choose_digits(seed + {i})}}</p>\n"))
            .collect();
        format!(
            r#"app "Formatting wrapper constants" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn choose_digits(very_long_formal_parameter_name_for_fraction_digits: number) -> number =
    very_long_formal_parameter_name_for_fraction_digits;
  fn show(amt: Money, digits: number) -> text =
    format_decimal(amt, DecimalFormat {{
      min_fraction: digits,
      max_fraction: 2,
      rounding: Rounding::literal("half_even"),
      grouping: Grouping::literal("grouped")
    }});
  actor main {{
    state price: Money = "12.50";
    state seed: number = 1;
    view {{
      <div>
        <p>{{show(price, choose_digits({min_arg}))}}</p>
        {extras}
      </div>
    }}
  }}
}}"#
        )
    };

    // Valid (2, 2) compiles and invalid (5, 2) rejects with UIX_FORMAT_INVALID_INPUT
    // regardless of how many times choose_digits is called elsewhere.
    for extra_calls in [0_usize, 30] {
        let p_valid = parser::parse(&make_src(2, extra_calls)).unwrap();
        let checked_valid = check::check_profile(&p_valid, &fmt_policy, Profile::Uix1).unwrap();
        let out_valid = wodget::web::emit(&checked_valid);
        let ir_valid: serde_json::Value =
            serde_json::from_str(&out_valid.files["ir.json"]).unwrap();
        assert!(
            ir_valid.get("functions").is_none(),
            "identity helper choose_digits must stay inline even with a long parameter name and {extra_calls} extra calls"
        );
        assert!(!out_valid.files["app.js"].contains("const $fn="));

        let p_invalid = parser::parse(&make_src(5, extra_calls)).unwrap();
        assert_eq!(
            check::check_profile(&p_invalid, &fmt_policy, Profile::Uix1)
                .err()
                .unwrap()
                .code,
            "UIX_FORMAT_INVALID_INPUT"
        );
    }

    // Compare emitted actor-code bytes of the 30-call identity helper app against a manually
    // inlined baseline: keeping identity inline matches the manual baseline byte-for-byte.
    let extract_actor_code = |js: &str| -> String {
        let cfg_raw = js
            .split_once("const program = ")
            .unwrap()
            .1
            .split_once(";\n")
            .unwrap()
            .0;
        let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
        cfg["actors"][0]["code"].as_str().unwrap().to_owned()
    };
    let manual_extras: String = (0..30)
        .map(|i| format!("<p>{{seed + {i}}}</p>\n"))
        .collect();
    let manual_src = format!(
        r#"app "Formatting wrapper constants" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn show(amt: Money, digits: number) -> text =
    format_decimal(amt, DecimalFormat {{
      min_fraction: digits,
      max_fraction: 2,
      rounding: Rounding::literal("half_even"),
      grouping: Grouping::literal("grouped")
    }});
  actor main {{
    state price: Money = "12.50";
    state seed: number = 1;
    view {{
      <div>
        <p>{{show(price, 2)}}</p>
        {manual_extras}
      </div>
    }}
  }}
}}"#
    );
    let p_id = parser::parse(&make_src(2, 30)).unwrap();
    let id_checked = check::check_profile(&p_id, &fmt_policy, Profile::Uix1).unwrap();
    let p_manual = parser::parse(&manual_src).unwrap();
    let manual_checked = check::check_profile(&p_manual, &fmt_policy, Profile::Uix1).unwrap();
    let id_code = extract_actor_code(&wodget::web::emit(&id_checked).files["app.js"]);
    let manual_code = extract_actor_code(&wodget::web::emit(&manual_checked).files["app.js"]);
    println!(
        "IDENTITY_SIZE_COMPARE identity_actor_bytes={} manual_inline_bytes={}",
        id_code.len(),
        manual_code.len()
    );
    assert_eq!(
        id_code.len(),
        manual_code.len(),
        "inlined identity helper should match manually inlined actor code size"
    );

    // Also verify a genuinely shared non-identity text helper inside a formatting wrapper
    // preserves constant formatting validation when called via wrapper arguments.
    let shared_wrapper_src = |bad_suffix: bool| {
        let extras: String = (0..10)
            .map(|i| format!("<p>{{tag_value(seed + \"{i}\")}}</p>\n"))
            .collect();
        let min_d = if bad_suffix { 5 } else { 2 };
        format!(
            r#"app "Shared helper plus formatting wrapper" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn tag_value(x: text) -> text = "[shared-tag-prefix:" + x + "::" + x + "::" + x + "]";
  fn show(amt: Money, digits: number) -> text =
    format_decimal(amt, DecimalFormat {{
      min_fraction: digits,
      max_fraction: 2,
      rounding: Rounding::literal("half_even"),
      grouping: Grouping::literal("grouped")
    }});
  actor main {{
    state price: Money = "12.50";
    state seed: text = "a";
    view {{
      <div>
        <p>{{show(price, {min_d})}}</p>
        {extras}
      </div>
    }}
  }}
}}"#
        )
    };
    let ok_p = parser::parse(&shared_wrapper_src(false)).unwrap();
    let ok_checked = check::check_profile(&ok_p, &fmt_policy, Profile::Uix1).unwrap();
    let ok_ir: serde_json::Value =
        serde_json::from_str(&wodget::web::emit(&ok_checked).files["ir.json"]).unwrap();
    let names: Vec<&str> = ok_ir["functions"]
        .as_array()
        .expect("genuinely size-saving helper tag_value must still share")
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["tag_value"]);

    let bad_p = parser::parse(&shared_wrapper_src(true)).unwrap();
    assert_eq!(
        check::check_profile(&bad_p, &fmt_policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "UIX_FORMAT_INVALID_INPUT"
    );
}

#[test]
fn surviving_call_site_reassessment_inlines_single_use_leaf_inside_shared_outer() {
    let single_leaf_src = r#"
app "Nested single leaf" {
  layout workspace;
  fn leaf(x: text) -> text = "[leaf-payload-content:" + x + "::" + x + "]";
  fn outer(x: text) -> text = "[outer-wrapper-prefix:" + leaf(x) + ":suffix]";
  actor main {
    state s: text = "ok";
    view {
      <div>
        <p>{outer(s)}</p>
        <p>{outer(s + "1")}</p>
        <p>{outer(s + "2")}</p>
        <p>{outer(s + "3")}</p>
        <p>{outer(s + "4")}</p>
        <p>{outer(s + "5")}</p>
        <p>{outer(s + "6")}</p>
        <p>{outer(s + "7")}</p>
        <p>{outer(s + "8")}</p>
        <p>{outer(s + "9")}</p>
      </div>
    }
  }
}
"#;
    let out_single = compile(single_leaf_src, &base_policy()).unwrap();
    let ir_single: serde_json::Value = serde_json::from_str(&out_single.files["ir.json"]).unwrap();
    let single_names: Vec<&str> = ir_single["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        single_names,
        vec!["outer"],
        "sharing outer leaves only 1 call site for leaf, so leaf must stay inline inside outer"
    );

    let extract_actor_code = |js: &str| -> String {
        let cfg_raw = js
            .split_once("const program = ")
            .unwrap()
            .1
            .split_once(";\n")
            .unwrap()
            .0;
        let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
        cfg["actors"][0]["code"].as_str().unwrap().to_owned()
    };
    let single_actor_code = extract_actor_code(&out_single.files["app.js"]);
    assert!(single_actor_code.contains(r#"["outer"]:"#));
    assert!(!single_actor_code.contains(r#"["leaf"]:"#));
    assert!(single_actor_code.contains("const $run="));
    assert_eq!(
        single_actor_code.matches("leaf-payload-content").count(),
        1,
        "leaf body should be inlined once inside $fn[\"outer\"]"
    );

    // When leaf is genuinely repeated across surviving call sites, both outer and leaf share.
    let repeated_leaf_src = r#"
app "Nested repeated leaf" {
  layout workspace;
  fn leaf(x: text) -> text = "[leaf-payload-content-repeated:" + x + "::" + x + "::" + x + "]";
  fn outer(x: text) -> text =
    "[outer:" + leaf(x) + "|" + leaf(x + "a") + "|" + leaf(x + "b") + "|" + leaf(x + "c") + "]";
  actor main {
    state s: text = "ok";
    view {
      <div>
        <p>{outer(s)}</p>
        <p>{outer(s + "1")}</p>
        <p>{outer(s + "2")}</p>
        <p>{outer(s + "3")}</p>
        <p>{outer(s + "4")}</p>
        <p>{outer(s + "5")}</p>
        <p>{outer(s + "6")}</p>
        <p>{outer(s + "7")}</p>
        <p>{outer(s + "8")}</p>
        <p>{outer(s + "9")}</p>
      </div>
    }
  }
}
"#;
    let out_repeated = compile(repeated_leaf_src, &base_policy()).unwrap();
    let ir_repeated: serde_json::Value =
        serde_json::from_str(&out_repeated.files["ir.json"]).unwrap();
    let repeated_names: Vec<&str> = ir_repeated["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(repeated_names, vec!["leaf", "outer"]);
    let repeated_actor_code = extract_actor_code(&out_repeated.files["app.js"]);
    assert!(repeated_actor_code.contains(r#"["leaf"]:"#));
    assert!(repeated_actor_code.contains(r#"["outer"]:"#));
    assert_eq!(
        repeated_actor_code
            .matches("leaf-payload-content-repeated")
            .count(),
        1
    );

    // Compare emitted actor-code bytes: inlining the single-use leaf inside outer saves the
    // table entry + $call wrapper compared to emitting a separate $fn["leaf"] entry.
    let manual_inlined_src = r#"
app "Manual inline baseline" {
  layout workspace;
  fn outer(x: text) -> text =
    "[outer-wrapper-prefix:" + ("[leaf-payload-content:" + x + "::" + x + "]") + ":suffix]";
  actor main {
    state s: text = "ok";
    view {
      <div>
        <p>{outer(s)}</p>
        <p>{outer(s + "1")}</p>
        <p>{outer(s + "2")}</p>
        <p>{outer(s + "3")}</p>
        <p>{outer(s + "4")}</p>
        <p>{outer(s + "5")}</p>
        <p>{outer(s + "6")}</p>
        <p>{outer(s + "7")}</p>
        <p>{outer(s + "8")}</p>
        <p>{outer(s + "9")}</p>
      </div>
    }
  }
}
"#;
    let manual_actor_code =
        extract_actor_code(&compile(manual_inlined_src, &base_policy()).unwrap().files["app.js"]);
    assert!(
        single_actor_code.len() <= manual_actor_code.len() + 64,
        "reassessed single-use leaf actor code ({} B) should match manual inline ({} B) without separate $fn[\"leaf\"] overhead",
        single_actor_code.len(),
        manual_actor_code.len()
    );
}

#[test]
fn static_actors_trigger_zero_additional_estimator_visits() {
    let fns: String = (0..12)
        .map(|i| {
            format!("fn helper{i}(x: text) -> text = \"[helper-{i}:\" + x + \"::\" + x + \"]\";\n")
        })
        .collect();
    let static_only = format!(
        r#"app "Static only" {{
  layout workspace;
  {fns}
  actor s0 {{ view {{ <p>Static</p> }} }}
}}"#
    );
    let p_static = parser::parse(&static_only).unwrap();
    assert_eq!(
        check::shared_planner_estimator_visits(&p_static),
        0,
        "a static actor must not traverse unreachable function bodies"
    );

    let one_active = format!(
        r#"app "Active base" {{
  layout workspace;
  {fns}
  actor active {{
    state s: text = "ok";
    view {{
      <div>
        <p>{{helper0(s)}}</p>
        <p>{{helper0(s + "1")}}</p>
        <p>{{helper0(s + "2")}}</p>
        <p>{{helper0(s + "3")}}</p>
        <p>{{helper0(s + "4")}}</p>
      </div>
    }}
  }}
}}"#
    );
    let p_active = parser::parse(&one_active).unwrap();
    let base_visits = check::shared_planner_estimator_visits(&p_active);
    assert!(base_visits > 0);

    let extra_statics: String = (1..=6)
        .map(|i| format!("  actor static{i} {{ view {{ <p>Static {i}</p> }} }}\n"))
        .collect();
    let with_statics = format!(
        r#"app "Active plus statics" {{
  layout workspace;
  {fns}
  actor active {{
    state s: text = "ok";
    view {{
      <div>
        <p>{{helper0(s)}}</p>
        <p>{{helper0(s + "1")}}</p>
        <p>{{helper0(s + "2")}}</p>
        <p>{{helper0(s + "3")}}</p>
        <p>{{helper0(s + "4")}}</p>
      </div>
    }}
  }}
{extra_statics}}}"#
    );
    let p_with_statics = parser::parse(&with_statics).unwrap();
    assert_eq!(
        check::shared_planner_estimator_visits(&p_with_statics),
        base_visits,
        "adding static actors must not trigger any additional function-body estimator visits"
    );
}

#[test]
fn per_actor_sharing_keeps_leaf_inline_inside_actor_a_outer_when_actor_b_shares_leaf() {
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "actor_a": { "reads": [], "uses": [] },
            "actor_b": { "reads": [], "uses": [] }
        }
    }))
    .unwrap();
    let source = r#"
app "Per-actor shared body" {
  layout workspace;
  fn leaf(x: text) -> text = "[leaf-payload-content:" + x + "::" + x + "::" + x + "]";
  fn outer(x: text) -> text = "[outer-wrapper-prefix:" + leaf(x) + ":suffix]";
  actor actor_a {
    state s: text = "a";
    view {
      <div>
        <p>{outer(s)}</p>
        <p>{outer(s + "1")}</p>
        <p>{outer(s + "2")}</p>
        <p>{outer(s + "3")}</p>
        <p>{outer(s + "4")}</p>
        <p>{outer(s + "5")}</p>
        <p>{outer(s + "6")}</p>
        <p>{outer(s + "7")}</p>
        <p>{outer(s + "8")}</p>
        <p>{outer(s + "9")}</p>
      </div>
    }
  }
  actor actor_b {
    state t: text = "b";
    view {
      <div>
        <p>{leaf(t)}</p>
        <p>{leaf(t + "1")}</p>
        <p>{leaf(t + "2")}</p>
        <p>{leaf(t + "3")}</p>
        <p>{leaf(t + "4")}</p>
        <p>{leaf(t + "5")}</p>
        <p>{leaf(t + "6")}</p>
        <p>{leaf(t + "7")}</p>
        <p>{leaf(t + "8")}</p>
        <p>{leaf(t + "9")}</p>
      </div>
    }
  }
}
"#;
    let out = compile(source, &policy).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(fn_names.contains("outer") && fn_names.contains("leaf"));

    // Verify every serialized UserCall in ir.json resolves to a serialized function in ir.functions.
    fn collect_user_calls<'a>(v: &'a serde_json::Value, out: &mut Vec<&'a str>) {
        match v {
            serde_json::Value::Object(map) => {
                if let Some(uc) = map.get("UserCall")
                    && let Some(name) = uc.get("name").and_then(serde_json::Value::as_str)
                {
                    out.push(name);
                }
                for child in map.values() {
                    collect_user_calls(child, out);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    collect_user_calls(item, out);
                }
            }
            _ => (),
        }
    }
    let mut all_calls = Vec::new();
    collect_user_calls(&ir, &mut all_calls);
    assert!(!all_calls.is_empty());
    for callee in &all_calls {
        assert!(
            fn_names.contains(callee),
            "serialized UserCall({callee}) must resolve to a serialized ir.function"
        );
    }

    // Actor A's emitted code must share outer with leaf inlined (no $fn["leaf"]).
    let cfg_raw = out.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
    let code_a = cfg["actors"][0]["code"].as_str().unwrap();
    let code_b = cfg["actors"][1]["code"].as_str().unwrap();
    assert!(code_a.contains(r#"["outer"]:"#));
    assert!(
        !code_a.contains(r#"["leaf"]:"#),
        "adding actor_b must leave leaf inline inside actor_a's outer"
    );
    assert!(code_b.contains(r#"["leaf"]:"#));
    assert!(!code_b.contains(r#"["outer"]:"#));
}

#[test]
fn pruning_unused_child_with_compile_only_helper_also_prunes_unused_parent() {
    let source = r#"
app "Unused parent child pruning" {
  layout workspace;
  fn helper(x: text) -> text = "[compile-only-helper:" + x + "::" + x + "::" + x + "]";
  fn unused_caller(x: text) -> text = helper(x) + ":" + helper(x);
  component UnusedChild {
    state out: text = "";
    action run() { set out = helper("child"); }
    view { <button on:click={run()}>{out}</button> }
  }
  component UnusedParent {
    view { <div><UnusedChild></UnusedChild></div> }
  }
  actor main {
    view { <p>Static live text</p> }
  }
}
"#;
    let out = compile(source, &base_policy()).unwrap();
    let ir_raw = &out.files["ir.json"];
    let ir: serde_json::Value = serde_json::from_str(ir_raw).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert!(ir.get("functions").is_none());
    assert!(!ir_raw.contains("\"UserCall\""));

    // Verify every retained Scope.definition resolves to a serialized component in ir.components.
    let comp_ids: std::collections::BTreeSet<u64> = ir["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_u64().unwrap())
        .collect();
    fn assert_scopes_resolve(v: &serde_json::Value, comp_ids: &std::collections::BTreeSet<u64>) {
        match v {
            serde_json::Value::Object(map) => {
                if let Some(scope) = map.get("Scope")
                    && let Some(def) = scope.get("definition").and_then(serde_json::Value::as_u64)
                {
                    assert!(
                        comp_ids.contains(&def),
                        "retained Scope.definition {def} must resolve to a serialized component"
                    );
                }
                for child in map.values() {
                    assert_scopes_resolve(child, comp_ids);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    assert_scopes_resolve(item, comp_ids);
                }
            }
            _ => (),
        }
    }
    assert_scopes_resolve(&ir, &comp_ids);
    assert!(
        comp_ids.is_empty(),
        "both UnusedChild and UnusedParent should be pruned when UnusedChild uses a compile-only helper"
    );

    // Genuine type errors in either UnusedChild or UnusedParent must still be rejected.
    let bad_child = source.replace(r#"helper("child")"#, "helper(123)");
    assert_eq!(
        compile(&bad_child, &base_policy()).err().unwrap().code,
        "TYPE"
    );
    let bad_parent = source.replace(
        "<UnusedChild></UnusedChild>",
        r#"<UnusedChild></UnusedChild><p>{1 + "bad"}</p>"#,
    );
    assert!(compile(&bad_parent, &base_policy()).is_err());
}

#[test]
fn activation_and_event_policy_only_shared_calls_emit_run_budget() {
    let policy_src = r#"
app "Event policy only shared" {
  layout workspace;
  fn check_key(k: text) -> bool =
    k == "Enter" || k == "Space" || k == "ArrowDown" || k == "ArrowUp" || k == "Escape" || k == "Tab";
  actor main {
    state count: number = 0;
    action on_key(k: text) { set count = count + 1; }
    view {
      <div>
        <button event:keydown={prevent: check_key(event.key) || check_key(event.key), stop: false} on:keydown={on_key(event.key)}>A</button>
        <button event:keydown={prevent: check_key(event.key), stop: false} on:keydown={on_key(event.key)}>B</button>
        <button event:keydown={prevent: check_key(event.key), stop: false} on:keydown={on_key(event.key)}>C</button>
        <button event:keydown={prevent: check_key(event.key), stop: false} on:keydown={on_key(event.key)}>D</button>
        <button event:keydown={prevent: check_key(event.key), stop: false} on:keydown={on_key(event.key)}>E</button>
        <button event:keydown={prevent: check_key(event.key), stop: false} on:keydown={on_key(event.key)}>F</button>
        <button event:keydown={prevent: check_key(event.key), stop: false} on:keydown={on_key(event.key)}>G</button>
      </div>
    }
  }
}
"#;
    let p = parser::parse(policy_src).unwrap();
    let policy = base_policy();
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let out = wodget::web::emit(&checked);
    let cfg_raw = out.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
    let actor_code = cfg["actors"][0]["code"].as_str().unwrap();
    assert!(
        actor_code.contains("const $fn=") && actor_code.contains("const $run="),
        "event.policy-only shared calls must emit $fn and $run"
    );
    assert!(
        actor_code.contains("return $run(()=>(harden(["),
        "event.policy evaluator must run inside $run"
    );
}

#[test]
fn both_actors_sharing_outer_preserve_independent_nested_leaf_decisions() {
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "actor_a": { "reads": [], "uses": [] },
            "actor_b": { "reads": [], "uses": [] }
        }
    }))
    .unwrap();
    let source = r#"
app "Independent per-actor outer variants" {
  layout workspace;
  fn leaf(x: text) -> text = "[leaf-body-content:" + x + "::" + x + "::" + x + "]";
  fn outer(x: text) -> text = "[outer-body-prefix:" + leaf(x) + ":suffix]";
  actor actor_a {
    state s: text = "a";
    view {
      <div>
        <p>{outer(s)}</p>
        <p>{outer(s + "1")}</p>
        <p>{outer(s + "2")}</p>
        <p>{outer(s + "3")}</p>
        <p>{outer(s + "4")}</p>
        <p>{outer(s + "5")}</p>
        <p>{outer(s + "6")}</p>
        <p>{outer(s + "7")}</p>
        <p>{outer(s + "8")}</p>
        <p>{outer(s + "9")}</p>
      </div>
    }
  }
  actor actor_b {
    state t: text = "b";
    view {
      <div>
        <p>{outer(t)}</p>
        <p>{outer(t + "1")}</p>
        <p>{outer(t + "2")}</p>
        <p>{outer(t + "3")}</p>
        <p>{outer(t + "4")}</p>
        <p>{outer(t + "5")}</p>
        <p>{outer(t + "6")}</p>
        <p>{outer(t + "7")}</p>
        <p>{outer(t + "8")}</p>
        <p>{outer(t + "9")}</p>
        <p>{leaf(t)}</p>
        <p>{leaf(t + "1")}</p>
        <p>{leaf(t + "2")}</p>
        <p>{leaf(t + "3")}</p>
        <p>{leaf(t + "4")}</p>
        <p>{leaf(t + "5")}</p>
        <p>{leaf(t + "6")}</p>
        <p>{leaf(t + "7")}</p>
        <p>{leaf(t + "8")}</p>
        <p>{leaf(t + "9")}</p>
      </div>
    }
  }
}
"#;
    let out = compile(source, &policy).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(fn_names.contains("outer"));
    assert!(fn_names.contains("leaf"));
    assert!(
        fn_names.len() == 3,
        "expected distinct outer variants for actor_a (inlined leaf) and actor_b (shared leaf), got {fn_names:?}"
    );

    let cfg_raw = out.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
    let code_a = cfg["actors"][0]["code"].as_str().unwrap();
    let code_b = cfg["actors"][1]["code"].as_str().unwrap();
    assert!(code_a.contains(r#"["outer"]:"#) && !code_a.contains(r#"["leaf"]:"#));
    assert!(code_b.contains(r#"["leaf"]:"#) && code_b.contains(r#"["outer$1"]:"#));
    assert!(
        code_b.contains(r#"$call($fn["leaf"],"#),
        "actor_b's outer variant must still call shared $fn[\"leaf\"] even when actor_a is present"
    );
}

#[test]
fn unrelated_argument_to_formatting_wrapper_retains_normal_sharing() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let mut defs = String::from("fn q0(x: number) -> number = (x + x) + (x + x);\n");
    for i in 1..=12 {
        let prev = i - 1;
        defs.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let source = format!(
        r#"app "Formatting wrapper unrelated arg" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  {defs}
  fn label(flag_val: number, amt: Money) -> text =
    if flag_val > 0 then format_decimal(amt, DecimalFormat {{
      min_fraction: 2,
      max_fraction: 2,
      rounding: Rounding::literal("half_even"),
      grouping: Grouping::literal("grouped")
    }}) else "zero";
  actor main {{
    state seed: number = 1;
    state price: Money = "12.50";
    view {{ <p>{{label(q12(seed), price)}}</p> }}
  }}
}}"#
    );
    let p = parser::parse(&source).unwrap();
    let checked = check::check_profile(&p, &fmt_policy, Profile::Uix1).unwrap();
    let out = wodget::web::emit(&checked);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 56);
    assert_eq!(
        ir["functions"].as_array().unwrap().len(),
        12,
        "q0..q11 inside unrelated argument of label(...) must retain normal sharing"
    );
}

#[test]
fn formatting_only_forced_inline_calls_do_not_trigger_sharing_for_one_ordinary_call() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Count": { "kind": "integer", "bits": 32, "signed": true } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let fmt_calls: String = (0..12)
        .map(|i| {
            format!(
                r#"<p>{{plural(count, fmt_word(seed + "{i}"), "items")}}</p>
"#
            )
        })
        .collect();
    let source = format!(
        r#"app "Formatting call-site eligibility parity" {{
  layout workspace;
  type Count = integer {{ bits: 32; signed: true; }};
  fn fmt_word(x: text) -> text = "[formatted-word-prefix:" + x + "::" + x + "::" + x + "]";
  actor main {{
    state count: Count = "1";
    state seed: text = "a";
    view {{
      <div>
        <p>{{fmt_word(seed)}}</p>
        {fmt_calls}
      </div>
    }}
  }}
}}"#
    );
    let p = parser::parse(&source).unwrap();
    let checked = check::check_profile(&p, &fmt_policy, Profile::Uix1).unwrap();
    let out = wodget::web::emit(&checked);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert!(
        ir.get("functions").is_none(),
        "12 forced-inline formatting calls + 1 ordinary call must not share fmt_word"
    );
    assert!(!out.files["app.js"].contains("const $fn="));
    assert!(!out.files["app.js"].contains("const $run="));
}

#[test]
fn unrelated_view_slots_omit_run_wrapper_while_shared_and_derived_slots_keep_it() {
    let source = r#"
app "Selective $run emission" {
  layout workspace;
  fn badge(x: text) -> text = "[badge-payload-prefix:" + x + "::" + x + "::" + x + "]";
  actor main {
    state s0: text = "zero";
    state s1: text = "one";
    state s2: text = "two";
    state s3: text = "three";
    derive d_plain: text = s0 + ":" + s1;
    derive d_shared: text = badge(s0);
    view {
      <div>
        <p>{s0}</p>
        <p>{s1}</p>
        <p>{s2}</p>
        <p>{s3}</p>
        <p>{d_plain}</p>
        <p>{d_shared}</p>
        <p>{badge(s0)}</p>
        <p>{badge(s1)}</p>
        <p>{badge(s2)}</p>
        <p>{badge(s3)}</p>
        <p>{badge(s0 + s1)}</p>
        <p>{badge(s1 + s2)}</p>
        <p>{badge(s2 + s3)}</p>
        <p>{badge(s3 + s0)}</p>
      </div>
    }
  }
}
"#;
    let out = compile(source, &base_policy()).unwrap();
    let cfg_raw = out.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
    let code = cfg["actors"][0]["code"].as_str().unwrap();
    assert!(code.contains("const $fn=") && code.contains("const $run="));
    // 1 derived (d_shared) + 1 slot reading d_shared + 8 direct badge(...) slots = 10 `$run(` calls
    // (plus 1 `const $run=` declaration). Plain slots s0..s3 and d_plain must NOT be wrapped.
    assert_eq!(
        code.matches("$run(").count(),
        10,
        "only expressions that reach a UserCall (directly or via derived) should emit $run("
    );
}

#[test]
fn shared_callee_through_inlined_bridge_stays_shared_and_distinct_per_actor() {
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "actor_a": { "reads": [], "uses": [] },
            "actor_b": { "reads": [], "uses": [] }
        }
    }))
    .unwrap();
    let source = r#"
app "Transitive shared callee through inlined bridge" {
  layout workspace;
  fn leaf(x: text) -> text = "[leaf-body-content:" + x + "::" + x + "::" + x + "]";
  fn bridge(x: text) -> text = "[b:" + leaf(x) + "]";
  fn outer(x: text) -> text = "[outer-body-prefix:" + bridge(x) + ":suffix]";
  actor actor_a {
    state s: text = "a";
    view {
      <div>
        <p>{outer(s)}</p>
        <p>{outer(s + "1")}</p>
        <p>{outer(s + "2")}</p>
        <p>{outer(s + "3")}</p>
        <p>{outer(s + "4")}</p>
        <p>{outer(s + "5")}</p>
        <p>{outer(s + "6")}</p>
        <p>{outer(s + "7")}</p>
        <p>{outer(s + "8")}</p>
        <p>{outer(s + "9")}</p>
      </div>
    }
  }
  actor actor_b {
    state t: text = "b";
    view {
      <div>
        <p>{outer(t)}</p>
        <p>{outer(t + "1")}</p>
        <p>{outer(t + "2")}</p>
        <p>{outer(t + "3")}</p>
        <p>{outer(t + "4")}</p>
        <p>{outer(t + "5")}</p>
        <p>{outer(t + "6")}</p>
        <p>{outer(t + "7")}</p>
        <p>{outer(t + "8")}</p>
        <p>{outer(t + "9")}</p>
        <p>{leaf(t)}</p>
        <p>{leaf(t + "1")}</p>
        <p>{leaf(t + "2")}</p>
        <p>{leaf(t + "3")}</p>
        <p>{leaf(t + "4")}</p>
        <p>{leaf(t + "5")}</p>
        <p>{leaf(t + "6")}</p>
        <p>{leaf(t + "7")}</p>
        <p>{leaf(t + "8")}</p>
        <p>{leaf(t + "9")}</p>
      </div>
    }
  }
}
"#;
    let out = compile(source, &policy).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(fn_names.contains("outer"));
    assert!(fn_names.contains("leaf"));
    assert!(!fn_names.contains("bridge"), "bridge must remain inlined");
    assert_eq!(
        fn_names.len(),
        3,
        "expected distinct outer variants across inlined bridge, got {fn_names:?}"
    );

    let cfg_raw = out.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
    let code_a = cfg["actors"][0]["code"].as_str().unwrap();
    let code_b = cfg["actors"][1]["code"].as_str().unwrap();
    assert!(code_a.contains(r#"["outer"]:"#) && !code_a.contains(r#"["leaf"]:"#));
    assert!(code_b.contains(r#"["leaf"]:"#) && code_b.contains(r#"["outer$1"]:"#));
    assert!(
        code_b.contains(r#"$call($fn["leaf"],"#),
        "actor_b's outer variant must call shared $fn[\"leaf\"] through inlined bridge"
    );
}

#[test]
fn deep_acyclic_function_chain_fails_with_function_cycle_without_stack_overflow() {
    let mut defs = String::from("fn c0(x: number) -> number = x + 1;\n");
    for i in 1..=150 {
        let prev = i - 1;
        defs.push_str(&format!("fn c{i}(x: number) -> number = c{prev}(x) + 1;\n"));
    }
    let source = format!(
        r#"app "Deep acyclic chain" {{
  layout workspace;
  {defs}
  actor main {{
    view {{ <p>static</p> }}
  }}
}}"#
    );
    let err = compile(&source, &base_policy())
        .err()
        .expect("chain > function_depth must fail");
    assert_eq!(
        err.code, "FUNCTION_CYCLE",
        "expected FUNCTION_CYCLE for over-depth acyclic chain, got {err:?}"
    );
}

#[test]
fn multiple_shared_variants_each_charge_aggregate_metadata_budget() {
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "actor_a": { "reads": [], "uses": [] },
            "actor_b": { "reads": [], "uses": [] }
        }
    }))
    .unwrap();
    // Balanced large `outer` body (shallow eval depth, large metadata count) so a second
    // distinct variant of `outer` adds hundreds of metadata entries.
    let pair = |a: &str, b: &str| format!("({a} + {b})");
    let mut terms: Vec<String> = (0..32).map(|i| format!(r#"(x + ":{i}:" + x)"#)).collect();
    while terms.len() > 1 {
        terms = terms.chunks(2).map(|c| pair(&c[0], &c[1])).collect();
    }
    let big_tree = &terms[0];
    let make_src = |actor_a_extra_leaf_calls: bool| {
        let extra = if actor_a_extra_leaf_calls {
            (0..10)
                .map(|i| format!(r#"<p>{{leaf(s + "{i}")}}</p>"#))
                .collect::<Vec<_>>()
                .join("\n        ")
        } else {
            String::new()
        };
        format!(
            r#"app "Variant budget accounting" {{
  layout workspace;
  fn leaf(x: text) -> text = "[leaf-body-content:" + x + "::" + x + "::" + x + "]";
  fn outer(x: text) -> text = ("[outer:" + leaf(x)) + ({big_tree} + "]");
  actor actor_a {{
    state s: text = "a";
    view {{
      <div>
        <p>{{outer(s)}}</p>
        <p>{{outer(s + "1")}}</p>
        <p>{{outer(s + "2")}}</p>
        <p>{{outer(s + "3")}}</p>
        <p>{{outer(s + "4")}}</p>
        <p>{{outer(s + "5")}}</p>
        <p>{{outer(s + "6")}}</p>
        <p>{{outer(s + "7")}}</p>
        <p>{{outer(s + "8")}}</p>
        <p>{{outer(s + "9")}}</p>
        {extra}
      </div>
    }}
  }}
  actor actor_b {{
    state t: text = "b";
    view {{
      <div>
        <p>{{outer(t)}}</p>
        <p>{{outer(t + "1")}}</p>
        <p>{{outer(t + "2")}}</p>
        <p>{{outer(t + "3")}}</p>
        <p>{{outer(t + "4")}}</p>
        <p>{{outer(t + "5")}}</p>
        <p>{{outer(t + "6")}}</p>
        <p>{{outer(t + "7")}}</p>
        <p>{{outer(t + "8")}}</p>
        <p>{{outer(t + "9")}}</p>
        <p>{{leaf(t)}}</p>
        <p>{{leaf(t + "1")}}</p>
        <p>{{leaf(t + "2")}}</p>
        <p>{{leaf(t + "3")}}</p>
        <p>{{leaf(t + "4")}}</p>
        <p>{{leaf(t + "5")}}</p>
        <p>{{leaf(t + "6")}}</p>
        <p>{{leaf(t + "7")}}</p>
        <p>{{leaf(t + "8")}}</p>
        <p>{{leaf(t + "9")}}</p>
      </div>
    }}
  }}
}}"#
        )
    };
    let one_variant_src = make_src(true);
    let two_variant_src = make_src(false);

    let min_budget = |src: &str| -> usize {
        let mut lo = 1usize;
        let mut hi = 20_000usize;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let mut limits = wodget::limits::CompilerLimits::default();
            limits.set("metadata_total_work", mid).unwrap();
            if limits.run(|| compile(src, &policy)).is_ok() {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo
    };

    let one_min = min_budget(&one_variant_src);
    let two_min = min_budget(&two_variant_src);
    assert!(
        two_min > one_min,
        "two distinct variants of outer must charge strictly more aggregate metadata work than one cached variant (two_min={two_min}, one_min={one_min})"
    );
    let mut tight = wodget::limits::CompilerLimits::default();
    tight.set("metadata_total_work", one_min).unwrap();
    assert!(tight.run(|| compile(&one_variant_src, &policy)).is_ok());
    let err = tight
        .run(|| compile(&two_variant_src, &policy))
        .err()
        .expect("two-variant program must exceed one-variant metadata_total_work ceiling");
    assert_eq!(err.code, "IR_SIZE");
}

#[test]
fn formatting_wrapper_binds_repeated_unrelated_argument_once_via_let() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let source = r#"
app "Formatting wrapper let binding" {
  layout workspace;
  type Money = decimal { precision: 12; scale: 2; };
  fn score(x: number) -> number =
    (x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6) + (x + 7) * (x + 8);
  fn label(flag_val: number, amt: Money) -> text =
    if flag_val + flag_val > 0 then format_decimal(amt, DecimalFormat {
      min_fraction: 2,
      max_fraction: 2,
      rounding: Rounding::literal("half_even"),
      grouping: Grouping::literal("grouped")
    }) else "zero";
  actor main {
    state seed: number = 1;
    state price: Money = "12.50";
    view {
      <div>
        <p>{label(score(seed), price)}</p>
        <p>{score(seed + 1)}</p>
        <p>{score(seed + 2)}</p>
        <p>{score(seed + 3)}</p>
        <p>{score(seed + 4)}</p>
        <p>{score(seed + 5)}</p>
        <p>{score(seed + 6)}</p>
        <p>{score(seed + 7)}</p>
        <p>{score(seed + 8)}</p>
      </div>
    }
  }
}
"#;
    let p = parser::parse(source).unwrap();
    let checked = check::check_profile(&p, &fmt_policy, Profile::Uix1).unwrap();
    let out = wodget::web::emit(&checked);
    assert!(
        out.files["ir.json"].contains(r#""Let""#),
        "repeated unrelated argument to formatting wrapper must be bound via Let"
    );
    let cfg_raw = out.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
    let code = cfg["actors"][0]["code"].as_str().unwrap();
    // 1 call inside label(score(seed), price) + 8 sibling calls = 9 `$call($fn["score"],` calls total.
    assert_eq!(
        code.matches(r#"$call($fn["score"],"#).count(),
        9,
        "label(score(seed), price) must evaluate score(seed) once via Let, not twice"
    );
}

#[test]
fn unused_generic_function_and_component_reject_invalid_formatting_constant_through_shared_helper()
{
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let make_src = |digits: u8, in_component: bool| {
        let generic_decl = if in_component {
            format!(
                r#"component UnusedGen<T: Value> {{
    prop item: T;
    prop amt: Money;
    view {{ <p>{{show(amt, pass({digits}))}}</p> }}
  }}"#
            )
        } else {
            format!(
                r#"fn unused_gen<T: Value>(item: T, amt: Money) -> text = show(amt, pass({digits}));"#
            )
        };
        format!(
            r#"app "Abstract generic formatting masks" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn id(d: number) -> number = d;
  fn pass(d: number) -> number = id(d);
  fn use_pass_twice(x: number) -> number = pass(x) + pass(x + 1);
  fn show(amt: Money, digits: number) -> text = format_decimal(amt, DecimalFormat {{
    min_fraction: digits,
    max_fraction: 2,
    rounding: Rounding::literal("half_even"),
    grouping: Grouping::literal("grouped")
  }});
  {generic_decl}
  actor main {{
    view {{ <p>static</p> }}
  }}
}}"#
        )
    };

    for in_component in [false, true] {
        let bad = parser::parse(&make_src(5, in_component)).unwrap();
        let err = check::check_profile(&bad, &fmt_policy, Profile::Uix1)
            .err()
            .expect("unused generic with min_fraction=5 > max_fraction=2 must fail");
        assert_eq!(
            err.code, "UIX_FORMAT_INVALID_INPUT",
            "expected UIX_FORMAT_INVALID_INPUT (in_component={in_component}), got {err:?}"
        );

        let good = parser::parse(&make_src(2, in_component)).unwrap();
        assert!(
            check::check_profile(&good, &fmt_policy, Profile::Uix1).is_ok(),
            "unused generic with valid (2, 2) must succeed (in_component={in_component})"
        );
    }
}

#[test]
fn long_chain_ending_in_cycle_fails_with_function_cycle_without_stack_overflow() {
    let mut defs = String::from(
        "fn c0(x: number) -> number = c1(x) + 1;\nfn c1(x: number) -> number = c0(x) + 1;\n",
    );
    for i in 2..=200 {
        let prev = i - 1;
        defs.push_str(&format!("fn c{i}(x: number) -> number = c{prev}(x) + 1;\n"));
    }
    let source = format!(
        r#"app "Long chain ending in cycle" {{
  layout workspace;
  {defs}
  actor main {{
    view {{ <p>static</p> }}
  }}
}}"#
    );
    let err = compile(&source, &base_policy())
        .err()
        .expect("long chain ending in cycle must fail");
    assert_eq!(
        err.code, "FUNCTION_CYCLE",
        "expected FUNCTION_CYCLE for long chain ending in cycle, got {err:?}"
    );
}

#[test]
fn fold_only_callee_does_not_create_duplicate_shared_function_variants() {
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "actor_a": { "reads": [], "uses": [] },
            "actor_b": { "reads": [], "uses": [] }
        }
    }))
    .unwrap();
    let source = r#"
app "Fold-only callee variant dedup" {
  layout workspace;
  fn leaf(x: number) -> number = (x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6);
  fn outer(xs: list<number>, bias: number) -> number =
    fold(xs, bias, (acc, x) => acc + leaf(x)) + (bias + 1) * (bias + 2) + (bias + 3) * (bias + 4);
  actor actor_a {
    state xs: list<number> = [1, 2];
    view {
      <div>
        <p>{outer(xs, 1)}</p>
        <p>{outer(xs, 2)}</p>
        <p>{outer(xs, 3)}</p>
        <p>{outer(xs, 4)}</p>
        <p>{outer(xs, 5)}</p>
        <p>{outer(xs, 6)}</p>
        <p>{outer(xs, 7)}</p>
        <p>{outer(xs, 8)}</p>
      </div>
    }
  }
  actor actor_b {
    state ys: list<number> = [3, 4];
    state n: number = 1;
    view {
      <div>
        <p>{outer(ys, 1)}</p>
        <p>{outer(ys, 2)}</p>
        <p>{outer(ys, 3)}</p>
        <p>{outer(ys, 4)}</p>
        <p>{outer(ys, 5)}</p>
        <p>{outer(ys, 6)}</p>
        <p>{outer(ys, 7)}</p>
        <p>{outer(ys, 8)}</p>
        <p>{leaf(n)}</p>
        <p>{leaf(n + 1)}</p>
        <p>{leaf(n + 2)}</p>
        <p>{leaf(n + 3)}</p>
        <p>{leaf(n + 4)}</p>
        <p>{leaf(n + 5)}</p>
        <p>{leaf(n + 6)}</p>
        <p>{leaf(n + 7)}</p>
        <p>{leaf(n + 8)}</p>
      </div>
    }
  }
}
"#;
    let out = compile(source, &policy).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        fn_names,
        std::collections::BTreeSet::from(["leaf", "outer"]),
        "fold-only call to leaf inside outer must not create a duplicate outer$1 variant"
    );
}

#[test]
fn shared_helper_discarding_parameter_through_callee_does_not_cause_resource_cycle() {
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "operations": {
            "fetch_items": {
                "kind": "query",
                "input": "text",
                "output": "text",
                "binding": "fetch_items",
                "invalidates": []
            }
        },
        "providers": {
            "fetch_items": { "transport": "json", "path": "/fetch_items" }
        },
        "actors": { "main": { "reads": [], "uses": ["fetch_items"] } }
    }))
    .unwrap();
    let make_src = |use_busy: bool| {
        let label_body = if use_busy {
            r#"if busy then "[shared-label-prefix:" + t + "::" + t + "::" + t + "]" else "[shared-label-prefix:" + t + "]""#
        } else {
            r#""[shared-label-prefix:" + first(t, busy) + "::" + first(t, busy) + "::" + first(t, busy) + "]""#
        };
        format!(
            r#"app "Discarded param resource cycle" {{
  layout workspace;
  capability fetch_items query(text) -> text;
  fn first(a: text, b: bool) -> text = a;
  fn label(t: text, busy: bool) -> text = {label_body};
  actor main {{
    uses fetch_items;
    state query: text = "q";
    state done: bool = false;
    action save() {{ set done = true; }}
    resource items: text = fetch_items(label(query, save.pending));
    view {{
      <div>
        <p>{{label(query, false)}}</p>
        <p>{{label(query + "1", false)}}</p>
        <p>{{label(query + "2", false)}}</p>
        <p>{{label(query + "3", false)}}</p>
        <p>{{label(query + "4", false)}}</p>
        <p>{{label(query + "5", false)}}</p>
        <p>{{label(query + "6", false)}}</p>
        <p>{{label(query + "7", false)}}</p>
        <p>{{label(query + "8", false)}}</p>
        <p>{{label(query + "9", false)}}</p>
        <button on:click={{save()}}>Save</button>
      </div>
    }}
  }}
}}"#
        )
    };
    let ok_out = compile(&make_src(false), &policy).expect(
        "discarded save.pending parameter must not cause RESOURCE_CYCLE when label is shared",
    );
    let ir: serde_json::Value = serde_json::from_str(&ok_out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .expect("label must actually be shared to exercise UserCall dependency merging")
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(fn_names.contains("label"));

    // Negative control: when label actually uses busy, RESOURCE_CYCLE is still reported.
    let err = compile(&make_src(true), &policy)
        .err()
        .expect("resource depending on save.pending through shared helper must fail");
    assert_eq!(err.code, "RESOURCE_CYCLE");
}

#[test]
fn discarded_argument_bytes_do_not_trigger_sharing_for_identity_wrapper() {
    let wrapped_src = r#"
app "Discarded arg size estimate" {
  layout workspace;
  fn first(a: text, b: text) -> text = a;
  fn wrapper(x: text) -> text =
    first(x, "very-long-discarded-literal-that-never-reaches-the-bundle-0123456789-0123456789-0123456789");
  actor main {
    state s: text = "ok";
    view {
      <div>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
        <p>{wrapper(s)}</p>
      </div>
    }
  }
}
"#;
    let manual_inline_src = r#"
app "Discarded arg size estimate" {
  layout workspace;
  actor main {
    state s: text = "ok";
    view {
      <div>
        <p>{s}</p>
        <p>{s}</p>
        <p>{s}</p>
        <p>{s}</p>
        <p>{s}</p>
        <p>{s}</p>
        <p>{s}</p>
        <p>{s}</p>
        <p>{s}</p>
        <p>{s}</p>
        <p>{s}</p>
        <p>{s}</p>
      </div>
    }
  }
}
"#;
    let wrapped = compile(wrapped_src, &base_policy()).unwrap();
    let baseline = compile(manual_inline_src, &base_policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&wrapped.files["ir.json"]).unwrap();
    assert!(
        ir.get("functions").is_none(),
        "identity wrapper discarding a long literal must not be selected for sharing"
    );
    assert!(!wrapped.files["app.js"].contains("const $fn="));
    let actor_code = |js: &str| -> String {
        let cfg_raw = js
            .split_once("const program = ")
            .unwrap()
            .1
            .split_once(";\n")
            .unwrap()
            .0;
        let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
        cfg["actors"][0]["code"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        actor_code(&wrapped.files["app.js"]),
        actor_code(&baseline.files["app.js"]),
        "wrapped identity helper must emit the exact same actor JS as manually inlined baseline"
    );
}

#[test]
fn abstract_generic_behavior_uses_compile_only_sharing_and_formatting_masks() {
    let mut defs = String::from("fn q0(x: number) -> number = (x + x) + (x + x);\n");
    for i in 1..=12 {
        let prev = i - 1;
        defs.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let diamond_behavior_src = format!(
        r#"app "Generic behavior diamond" {{
  layout workspace;
  {defs}
  behavior UnusedDiamond<T: Value>(seed: T) {{
    output result: number = q12(1);
  }}
  actor main {{
    view {{ <p>static</p> }}
  }}
}}"#
    );
    let diamond_prog = parser::parse(&diamond_behavior_src).unwrap();
    let policy = base_policy();
    let checked = check::check_profile(&diamond_prog, &policy, Profile::Uix1).expect(
        "unused generic behavior calling q12 diamond must stay bounded via compile-only sharing",
    );
    let out = wodget::web::emit(&checked);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert!(ir.get("functions").is_none());

    // Formatting masks must also apply inside abstract generic behaviors.
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let make_fmt_behavior = |digits: u8| {
        format!(
            r#"app "Generic behavior formatting" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn id(d: number) -> number = d;
  fn pass(d: number) -> number = id(d);
  fn use_pass_twice(x: number) -> number = pass(x) + pass(x + 1);
  fn show(amt: Money, digits: number) -> text = format_decimal(amt, DecimalFormat {{
    min_fraction: digits,
    max_fraction: 2,
    rounding: Rounding::literal("half_even"),
    grouping: Grouping::literal("grouped")
  }});
  behavior UnusedFmt<T: Value>(item: T, amt: Money) {{
    output label: text = show(amt, pass({digits}));
  }}
  actor main {{
    view {{ <p>static</p> }}
  }}
}}"#
        )
    };
    let bad = parser::parse(&make_fmt_behavior(5)).unwrap();
    let err = check::check_profile(&bad, &fmt_policy, Profile::Uix1)
        .err()
        .expect("unused generic behavior with invalid formatting constant must fail");
    assert_eq!(err.code, "UIX_FORMAT_INVALID_INPUT");

    let good = parser::parse(&make_fmt_behavior(2)).unwrap();
    assert!(check::check_profile(&good, &fmt_policy, Profile::Uix1).is_ok());
}

#[test]
fn event_handler_omits_discarded_argument_from_capture_and_emission() {
    let source = r#"
app "Event handler discarded arg" {
  layout workspace;
  fn first(a: text, b: number) -> text = a;
  fn label(t: text, unused: number) -> text =
    "[shared-event-label:" + first(t, unused) + "::" + first(t, unused) + "::" + first(t, unused) + "]";
  fn expensive(xs: list<number>) -> number = fold(xs, 0, (acc, x) => acc + x);
  actor main {
    state xs: list<number> = [1, 2, 3, 4];
    state saved: text = "";
    action save(v: text) { set saved = v; }
    view {
      <div>
        <input value={saved} on:input={save(label(event.value, expensive(xs)))}>
        <p>{label("a", 1)}</p>
        <p>{label("b", 2)}</p>
        <p>{label("c", 3)}</p>
        <p>{label("d", 4)}</p>
        <p>{label("e", 5)}</p>
        <p>{label("f", 6)}</p>
        <p>{label("g", 7)}</p>
        <p>{label("h", 8)}</p>
        <p>{label("i", 9)}</p>
        <p>{label("j", 10)}</p>
      </div>
    }
  }
}
"#;
    let out = compile(source, &base_policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let label_fn = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "label")
        .expect("label must be shared");
    assert_eq!(
        label_fn["parameters"].as_array().unwrap().len(),
        1,
        "unused parameter must be omitted from shared ir.functions signature"
    );
    let cfg_raw = out.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
    // Find the lowered input event in the web plan and verify it has zero captures
    // (event.value is read at dispatch, and the discarded expensive(xs) fold must not be captured).
    fn find_input_event(v: &serde_json::Value) -> Option<&serde_json::Value> {
        match v {
            serde_json::Value::Object(map) => {
                if let Some(events) = map.get("events").and_then(serde_json::Value::as_object)
                    && let Some(input) = events.get("input")
                {
                    return Some(input);
                }
                for child in map.values() {
                    if let Some(found) = find_input_event(child) {
                        return Some(found);
                    }
                }
                None
            }
            serde_json::Value::Array(items) => items.iter().find_map(find_input_event),
            _ => None,
        }
    }
    let input_event = find_input_event(&cfg["actors"][0]).expect("input event in web plan");
    assert_eq!(
        input_event["captures"].as_array().unwrap().len(),
        0,
        "discarded expensive(xs) argument must produce zero event captures: {input_event}"
    );
    let code = cfg["actors"][0]["code"].as_str().unwrap();
    assert!(
        !code.contains("fold step limit") && !code.contains("state.xs"),
        "discarded expensive(xs) argument must not be captured or emitted in actor JS"
    );

    // Argument type checking must still reject ill-typed discarded arguments.
    let bad_src = source.replace("expensive(xs)", r#""wrong_type""#);
    let err = compile(&bad_src, &base_policy())
        .err()
        .expect("ill-typed discarded argument must still be rejected");
    assert_eq!(err.code, "TYPE");
}

#[test]
fn discarded_argument_does_not_inflate_evaluation_depth_direct_or_nested() {
    // Deep expression of depth 15 inside call arg (total resolver depth 16 == resolution_depth).
    // If discarded argument contributed to UserCall evaluation_depth, inner/outer would exceed 16.
    let mut deep_expr = String::from("n");
    for i in 1..=14 {
        deep_expr = format!("({deep_expr} + {i})");
    }
    let source = format!(
        r#"app "Discarded arg depth" {{
  layout workspace;
  fn first(a: text, b: number) -> text = a;
  fn inner(t: text, unused: number) -> text =
    "[inner-shared-prefix:" + first(t, unused) + "::" + first(t, unused) + "::" + first(t, unused) + "]";
  fn outer(t: text, unused: number) -> text =
    "[outer-shared-prefix:" + inner(t, unused) + "::" + t + "]";
  actor main {{
    state s: text = "ok";
    state n: number = 0;
    view {{
      <div>
        <p>{{inner(s, {deep_expr})}}</p>
        <p>{{outer(s, {deep_expr})}}</p>
        <p>{{inner(s + "1", 1)}}</p>
        <p>{{inner(s + "2", 2)}}</p>
        <p>{{inner(s + "3", 3)}}</p>
        <p>{{inner(s + "4", 4)}}</p>
        <p>{{inner(s + "5", 5)}}</p>
        <p>{{inner(s + "6", 6)}}</p>
        <p>{{inner(s + "7", 7)}}</p>
        <p>{{inner(s + "8", 8)}}</p>
        <p>{{outer(s + "1", 1)}}</p>
        <p>{{outer(s + "2", 2)}}</p>
        <p>{{outer(s + "3", 3)}}</p>
        <p>{{outer(s + "4", 4)}}</p>
        <p>{{outer(s + "5", 5)}}</p>
        <p>{{outer(s + "6", 6)}}</p>
        <p>{{outer(s + "7", 7)}}</p>
        <p>{{outer(s + "8", 8)}}</p>
      </div>
    }}
  }}
}}"#
    );
    let mut limits = wodget::limits::CompilerLimits::default();
    limits.set("resolution_depth", 16usize).unwrap();
    let out = limits
        .run(|| compile(&source, &base_policy()))
        .expect("discarded deep argument must not inflate evaluation depth of shared calls");
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(fn_names.contains("inner") && fn_names.contains("outer"));
}

#[test]
fn discarded_calls_in_unused_arguments_do_not_trigger_sharing() {
    let source = r#"
app "Discarded calls in unused args" {
  layout workspace;
  fn first(a: text, b: text) -> text = a;
  fn badge(x: text) -> text = "[badge-payload-prefix:" + x + "::" + x + "::" + x + "]";
  actor main {
    state s: text = "ok";
    view {
      <div>
        <p>{badge(s)}</p>
        <p>{first(s, badge(s))}</p>
        <p>{first(s, badge(s))}</p>
        <p>{first(s, badge(s))}</p>
        <p>{first(s, badge(s))}</p>
        <p>{first(s, badge(s))}</p>
        <p>{first(s, badge(s))}</p>
        <p>{first(s, badge(s))}</p>
        <p>{first(s, badge(s))}</p>
        <p>{first(s, badge(s))}</p>
        <p>{first(s, badge(s))}</p>
      </div>
    }
  }
}
"#;
    let out = compile(source, &base_policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert!(
        ir.get("functions").is_none(),
        "10 discarded badge(s) calls + 1 direct call must not share badge"
    );
    assert!(!out.files["app.js"].contains("const $fn="));
    assert!(!out.files["app.js"].contains("const $run="));
}

#[test]
fn discarded_argument_calling_deep_diamond_checks_bounded_without_emitting_shared_functions() {
    let mut defs = String::from("fn q0(x: number) -> number = (x + x) + (x + x);\n");
    for i in 1..=12 {
        let prev = i - 1;
        defs.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let source = format!(
        r#"app "Discarded deep diamond arg" {{
  layout workspace;
  {defs}
  fn first(a: text, b: number) -> text = a;
  actor main {{
    state s: text = "ok";
    state seed: number = 1;
    view {{ <p>{{first(s, q12(seed))}}</p> }}
  }}
}}"#
    );
    let out = compile(&source, &base_policy())
        .expect("discarded q12(seed) argument must stay bounded via compile-only sharing");
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert!(ir.get("functions").is_none());
    assert!(!out.files["app.js"].contains("const $fn="));

    // Type errors inside the discarded diamond argument must still be rejected.
    let bad = source.replace("q12(seed)", r#"q12("bad")"#);
    let err = compile(&bad, &base_policy())
        .err()
        .expect("ill-typed discarded diamond argument must still fail");
    assert_eq!(err.code, "TYPE");
}

#[test]
fn discarded_parameter_with_long_name_does_not_inflate_fn_overhead() {
    let make_src = |unused_param: &str| {
        format!(
            r#"app "Long discarded param overhead" {{
  layout workspace;
  fn first(a: text, b: number) -> text = a;
  fn tag(x: text, {unused_param}: number) -> text =
    "[shared-tag-prefix:" + first(x, {unused_param}) + "::" + first(x, {unused_param}) + "]";
  actor main {{
    state s: text = "ok";
    view {{
      <div>
        <p>{{tag(s, 1)}}</p>
        <p>{{tag(s, 2)}}</p>
        <p>{{tag(s, 3)}}</p>
        <p>{{tag(s, 4)}}</p>
        <p>{{tag(s, 5)}}</p>
        <p>{{tag(s, 6)}}</p>
        <p>{{tag(s, 7)}}</p>
        <p>{{tag(s, 8)}}</p>
        <p>{{tag(s, 9)}}</p>
        <p>{{tag(s, 10)}}</p>
        <p>{{tag(s, 11)}}</p>
        <p>{{tag(s, 12)}}</p>
        <p>{{tag(s, 13)}}</p>
        <p>{{tag(s, 14)}}</p>
        <p>{{tag(s, 15)}}</p>
        <p>{{tag(s, 16)}}</p>
        <p>{{tag(s, 17)}}</p>
        <p>{{tag(s, 18)}}</p>
      </div>
    }}
  }}
}}"#
        )
    };
    let short_out = compile(&make_src("u"), &base_policy()).unwrap();
    let long_param = "very_long_transitively_discarded_parameter_name_".repeat(12);
    let long_out = compile(&make_src(&long_param), &base_policy()).unwrap();
    for (label, out) in [("short", &short_out), ("long", &long_out)] {
        let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        let tag_fn = ir["functions"]
            .as_array()
            .and_then(|fns| fns.iter().find(|f| f["name"] == "tag"))
            .unwrap_or_else(|| panic!("{label}: tag must be selected for sharing"));
        assert_eq!(
            tag_fn["parameters"].as_array().unwrap().len(),
            1,
            "{label}: discarded parameter must be omitted from shared signature"
        );
    }
}

#[test]
fn live_component_with_discarded_diamond_argument_checks_bounded_without_sharing_diamond() {
    let mut defs = String::from("fn q0(x: number) -> number = (x + x) + (x + x);\n");
    for i in 1..=12 {
        let prev = i - 1;
        defs.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let source = format!(
        r#"app "Live component discarded diamond" {{
  layout workspace;
  {defs}
  fn first(a: text, b: number) -> text = a;
  component Card {{
    prop s: text;
    prop seed: number;
    view {{ <p>{{first(s, q12(seed))}}</p> }}
  }}
  actor main {{
    state s: text = "ok";
    state seed: number = 1;
    view {{ <Card s={{s}} seed={{seed}}></Card> }}
  }}
}}"#
    );
    let out = compile(&source, &base_policy())
        .expect("live component containing first(s, q12(seed)) must stay bounded");
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert!(ir.get("functions").is_none());
    assert!(!out.files["app.js"].contains("const $fn="));
}

#[test]
fn formatting_option_with_discarded_diamond_argument_checks_bounded_and_validates_inner_formatting()
{
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let mut defs = String::from("fn q0(x: number) -> number = (x + x) + (x + x);\n");
    for i in 1..=12 {
        let prev = i - 1;
        defs.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let make_src = |min_expr: &str| {
        format!(
            r#"app "Formatting option discarded diamond" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  {defs}
  fn first_num(a: number, b: number) -> number = a;
  fn first_num_text(a: number, b: text) -> number = a;
  actor main {{
    state price: Money = "12.50";
    state seed: number = 1;
    view {{
      <p>{{format_decimal(price, DecimalFormat {{
        min_fraction: {min_expr},
        max_fraction: 2,
        rounding: Rounding::literal("half_even"),
        grouping: Grouping::literal("grouped")
      }})}}</p>
    }}
  }}
}}"#
        )
    };
    let ok_prog = parser::parse(&make_src("first_num(2, q12(seed))")).unwrap();
    let ok_checked = check::check_profile(&ok_prog, &fmt_policy, Profile::Uix1)
        .expect("discarded q12(seed) inside DecimalFormat option must stay bounded");
    let ok_out = wodget::web::emit(&ok_checked);
    let ok_ir: serde_json::Value = serde_json::from_str(&ok_out.files["ir.json"]).unwrap();
    assert!(ok_ir.get("functions").is_none());

    // Invalid kept option value must still be rejected.
    let bad_outer = parser::parse(&make_src("first_num(5, q12(seed))")).unwrap();
    let err_outer = check::check_profile(&bad_outer, &fmt_policy, Profile::Uix1)
        .err()
        .expect("min_fraction=5 > max_fraction=2 must fail");
    assert_eq!(err_outer.code, "UIX_FORMAT_INVALID_INPUT");

    // Invalid formatting nested inside the discarded argument must still be validated and rejected.
    let bad_inner = parser::parse(&make_src(
        r#"first_num_text(2, format_decimal(price, DecimalFormat {
            min_fraction: 5,
            max_fraction: 2,
            rounding: Rounding::literal("half_even"),
            grouping: Grouping::literal("grouped")
        }))"#,
    ))
    .unwrap();
    let err_inner = check::check_profile(&bad_inner, &fmt_policy, Profile::Uix1)
        .err()
        .expect("invalid formatting inside discarded subtree must still fail");
    assert_eq!(err_inner.code, "UIX_FORMAT_INVALID_INPUT");
}

#[test]
fn shared_helper_with_discarded_diamond_argument_stays_shared() {
    let mut defs = String::from("fn q0(x: number) -> number = (x + x) + (x + x);\n");
    for i in 1..=12 {
        let prev = i - 1;
        defs.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let source = format!(
        r#"app "Shared helper discarded diamond" {{
  layout workspace;
  {defs}
  fn first(a: text, b: number) -> text = a;
  fn tag(x: text) -> text =
    "[shared-tag-prefix:" + first(x, q12(1)) + "::" + x + "::" + x + "]";
  actor main {{
    state s: text = "ok";
    view {{
      <div>
        <p>{{tag(s)}}</p>
        <p>{{tag(s + "1")}}</p>
        <p>{{tag(s + "2")}}</p>
        <p>{{tag(s + "3")}}</p>
        <p>{{tag(s + "4")}}</p>
        <p>{{tag(s + "5")}}</p>
        <p>{{tag(s + "6")}}</p>
        <p>{{tag(s + "7")}}</p>
        <p>{{tag(s + "8")}}</p>
        <p>{{tag(s + "9")}}</p>
      </div>
    }}
  }}
}}"#
    );
    let out = compile(&source, &base_policy())
        .expect("shared helper calling first(x, q12(1)) must compile cleanly");
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .expect("tag must remain shared rather than silently falling back to inlining")
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        fn_names,
        std::collections::BTreeSet::from(["tag"]),
        "only tag should be emitted in ir.functions; discarded q0..q12 must stay compile-only"
    );
}

#[test]
fn discarded_parameter_feeding_formatting_preserves_constant_validation() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let make_src = |digits: u8| {
        format!(
            r#"app "Discarded param feeding formatting" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn id(d: number) -> number = d;
  fn pass(d: number) -> number = id(d);
  fn use_pass_twice(x: number) -> number = pass(x) + pass(x + 1);
  fn first(a: text, b: text) -> text = a;
  fn show(amt: Money, digits: number) -> text = format_decimal(amt, DecimalFormat {{
    min_fraction: digits,
    max_fraction: 2,
    rounding: Rounding::literal("half_even"),
    grouping: Grouping::literal("grouped")
  }});
  fn wrap(amt: Money, digits: number) -> text = first("ok", show(amt, digits));
  actor main {{
    state price: Money = "12.50";
    view {{ <p>{{wrap(price, pass({digits}))}}</p> }}
  }}
}}"#
        )
    };
    let bad = parser::parse(&make_src(5)).unwrap();
    let err = check::check_profile(&bad, &fmt_policy, Profile::Uix1)
        .err()
        .expect("wrap(price, pass(5)) must reject min_fraction=5 > max_fraction=2");
    assert_eq!(err.code, "UIX_FORMAT_INVALID_INPUT");

    let good = parser::parse(&make_src(2)).unwrap();
    assert!(check::check_profile(&good, &fmt_policy, Profile::Uix1).is_ok());
}

#[test]
fn unused_component_reuses_actor_shared_helper_instead_of_inlining_copies() {
    let source = r#"
app "Unused component reuses actor shared helper" {
  layout workspace;
  fn label(x: text) -> text = "[shared-label-body-marker:" + x + "::" + x + "::" + x + "]";
  component UnusedCard {
    prop s: text;
    view {
      <div>
        <p>{label(s)}</p>
        <p>{label(s + "1")}</p>
        <p>{label(s + "2")}</p>
        <p>{label(s + "3")}</p>
      </div>
    }
  }
  actor main {
    state s: text = "ok";
    view {
      <div>
        <p>{label(s)}</p>
        <p>{label(s + "1")}</p>
        <p>{label(s + "2")}</p>
        <p>{label(s + "3")}</p>
        <p>{label(s + "4")}</p>
        <p>{label(s + "5")}</p>
        <p>{label(s + "6")}</p>
        <p>{label(s + "7")}</p>
        <p>{label(s + "8")}</p>
        <p>{label(s + "9")}</p>
      </div>
    }
  }
}
"#;
    let out = compile(source, &base_policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(fn_names.contains("label"));

    let unused_comp = ir["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "UnusedCard")
        .expect("UnusedCard using live shared helper should be retained in ir.components");
    let comp_json = serde_json::to_string(unused_comp).unwrap();
    assert!(
        comp_json.contains(r#""UserCall""#),
        "UnusedCard should emit UserCall to actor-shared label"
    );
    assert!(
        !comp_json.contains("[shared-label-body-marker:"),
        "UnusedCard must not inline copies of actor-shared label body"
    );
}

#[test]
fn record_diamond_fmt_fact_extraction_stays_bounded() {
    // 12-deep 4-way record-building diamond (4^12 = 16.7M trees if FmtFact were unbounded).
    let mut decls = String::from(
        "record R0 { a: number; b: number; c: number; d: number; }\nfn r0(x: number) -> R0 = R0 { a: x, b: x, c: x, d: x };\n",
    );
    for i in 1..=12 {
        let prev = i - 1;
        decls.push_str(&format!(
            "record R{i} {{ a: R{prev}; b: R{prev}; c: R{prev}; d: R{prev}; }}\nfn r{i}(x: number) -> R{i} = R{i} {{ a: r{prev}(x), b: r{prev}(x), c: r{prev}(x), d: r{prev}(x) }};\n"
        ));
    }
    let source = format!(
        r#"app "Record diamond fmt fact bound" {{
  layout workspace;
  {decls}
  actor main {{
    view {{ <p>static</p> }}
  }}
}}"#
    );
    let out = compile(&source, &base_policy())
        .expect("12-deep record-building diamond must compile quickly with bounded FmtFact");
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert!(ir.get("functions").is_none());
}

#[test]
fn unused_caller_of_outer_does_not_alias_actor_a_and_actor_b_variants() {
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "actor_a": { "reads": [], "uses": [] },
            "actor_b": { "reads": [], "uses": [] }
        }
    }))
    .unwrap();
    let source = r#"
app "Compile-cached outer does not alias live actor variants" {
  layout workspace;
  fn leaf(x: text) -> text = "[leaf-body-content:" + x + "::" + x + "::" + x + "]";
  fn outer(x: text) -> text = "[outer-body-prefix:" + leaf(x) + ":suffix]";
  fn unused_outer_caller(x: text) -> text = outer(x) + outer(x);
  actor actor_a {
    state s: text = "a";
    view {
      <div>
        <p>{outer(s)}</p>
        <p>{outer(s + "1")}</p>
        <p>{outer(s + "2")}</p>
        <p>{outer(s + "3")}</p>
        <p>{outer(s + "4")}</p>
        <p>{outer(s + "5")}</p>
        <p>{outer(s + "6")}</p>
        <p>{outer(s + "7")}</p>
        <p>{outer(s + "8")}</p>
        <p>{outer(s + "9")}</p>
      </div>
    }
  }
  actor actor_b {
    state t: text = "b";
    view {
      <div>
        <p>{outer(t)}</p>
        <p>{outer(t + "1")}</p>
        <p>{outer(t + "2")}</p>
        <p>{outer(t + "3")}</p>
        <p>{outer(t + "4")}</p>
        <p>{outer(t + "5")}</p>
        <p>{outer(t + "6")}</p>
        <p>{outer(t + "7")}</p>
        <p>{outer(t + "8")}</p>
        <p>{outer(t + "9")}</p>
        <p>{leaf(t)}</p>
        <p>{leaf(t + "1")}</p>
        <p>{leaf(t + "2")}</p>
        <p>{leaf(t + "3")}</p>
        <p>{leaf(t + "4")}</p>
        <p>{leaf(t + "5")}</p>
        <p>{leaf(t + "6")}</p>
        <p>{leaf(t + "7")}</p>
        <p>{leaf(t + "8")}</p>
        <p>{leaf(t + "9")}</p>
      </div>
    }
  }
}
"#;
    let out = compile(source, &policy).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        fn_names,
        std::collections::BTreeSet::from(["leaf", "outer", "outer$1"]),
        "actor_a (inlined leaf) and actor_b (shared leaf) must emit distinct outer variants even when compile_plan cached outer"
    );
    let cfg_raw = out.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let cfg: serde_json::Value = serde_json::from_str(cfg_raw).unwrap();
    let code_a = cfg["actors"][0]["code"].as_str().unwrap();
    let code_b = cfg["actors"][1]["code"].as_str().unwrap();
    assert!(code_a.contains(r#"["outer"]:"#) && !code_a.contains(r#"["leaf"]:"#));
    assert!(code_b.contains(r#"["leaf"]:"#) && code_b.contains(r#"["outer$1"]:"#));
    assert!(
        code_b.contains(r#"$call($fn["leaf"],"#),
        "actor_b's promoted outer$1 variant must still call shared $fn[\"leaf\"]"
    );
}

#[test]
fn discarded_large_list_argument_does_not_suppress_formatting_validation() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let big_list = (0..260)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let make_src = |digits: u8| {
        format!(
            r#"app "Discarded list fmt fact" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn first_num(a: number, b: list<number>) -> number = a;
  fn choose(d: number) -> number = first_num(d, [{big_list}]);
  fn use_choose_twice(x: number) -> number = choose(x) + choose(x + 1);
  component Card {{
    prop price: Money;
    slot body(d: number);
    view {{
      <slot name="body" d={{choose({digits})}}>
        <p>{{format_decimal(price, DecimalFormat {{
          min_fraction: d,
          max_fraction: 2,
          rounding: Rounding::literal("half_even"),
          grouping: Grouping::literal("grouped")
        }})}}</p>
      </slot>
    }}
  }}
  actor main {{
    state price: Money = "12.50";
    view {{ <Card price={{price}}></Card> }}
  }}
}}"#
        )
    };
    let bad = parser::parse(&make_src(5)).unwrap();
    let err = check::check_profile(&bad, &fmt_policy, Profile::Uix1)
        .err()
        .expect("choose(5) with discarded 260-element list must still reject min_fraction=5 > 2");
    assert_eq!(err.code, "UIX_FORMAT_INVALID_INPUT");

    let good = parser::parse(&make_src(2)).unwrap();
    assert!(check::check_profile(&good, &fmt_policy, Profile::Uix1).is_ok());
}

#[test]
fn shared_scalar_literal_helper_folds_cleanly_in_component_slot_formatting() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Amount": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let source = r#"
app "Shared scalar literal in slot fallback" {
  layout workspace;
  type Amount = decimal { precision: 12; scale: 2; };
  fn keep_amt(a: Amount, tag: text) -> Amount = a;
  fn default_amount(tag: text) -> Amount =
    keep_amt(Amount::literal("12.50"), tag + ":scalar-padding-text:" + tag);
  fn use_twice(t: text) -> list<Amount> = [default_amount(t), default_amount(t + "1")];
  component PriceBox {
    slot amount(amt: Amount);
    view {
      <slot name="amount" amt={default_amount("slot")}>
        <p>{format_decimal(amt, DecimalFormat {
          min_fraction: 2,
          max_fraction: 2,
          rounding: Rounding::literal("half_even"),
          grouping: Grouping::literal("grouped")
        })}</p>
      </slot>
    }
  }
  actor main {
    view { <PriceBox></PriceBox> }
  }
}
"#;
    let prog = parser::parse(source).unwrap();
    let checked = check::check_profile(&prog, &fmt_policy, Profile::Uix1)
        .expect("normalized scalar FmtFact must fold cleanly in format_decimal");
    let out = wodget::web::emit(&checked);
    assert!(out.files["app.js"].contains("12.50"));
}

#[test]
fn mixed_use_formatting_call_inlines_while_ordinary_calls_share() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Count": { "kind": "integer", "bits": 32, "signed": true } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let ordinary_calls: String = (0..10)
        .map(|i| format!(r#"<p class="ord">{{badge(seed + "{i}")}}</p>"#))
        .collect::<Vec<_>>()
        .join("\n        ");
    let source = format!(
        r#"app "Mixed use formatting and ordinary calls" {{
  layout workspace;
  type Count = integer {{ bits: 32; signed: true; }};
  fn badge(x: text) -> text = "[badge-payload-prefix:" + x + "::" + x + "::" + x + "]";
  actor main {{
    state count: Count = "1";
    state seed: text = "a";
    view {{
      <div>
        <p class="fmt">{{plural(count, badge(seed), "items")}}</p>
        {ordinary_calls}
      </div>
    }}
  }}
}}"#
    );
    let prog = parser::parse(&source).unwrap();
    let checked = check::check_profile(&prog, &fmt_policy, Profile::Uix1).unwrap();
    let out = wodget::web::emit(&checked);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .expect("10 ordinary calls must share badge")
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(fn_names, std::collections::BTreeSet::from(["badge"]));

    // Count UserCall nodes in actor view: exactly 10 (ordinary slots); the plural(...)
    // formatting call must have inlined badge(seed) with 0 UserCall nodes inside it.
    fn count_user_calls(v: &serde_json::Value) -> usize {
        match v {
            serde_json::Value::Object(map) => {
                usize::from(map.contains_key("UserCall"))
                    + map.values().map(count_user_calls).sum::<usize>()
            }
            serde_json::Value::Array(items) => items.iter().map(count_user_calls).sum(),
            _ => 0,
        }
    }
    let children = ir["actors"][0]["view"][0]["Element"]["children"]
        .as_array()
        .unwrap();
    assert_eq!(
        count_user_calls(&children[0]),
        0,
        "formatting-sensitive plural(..., badge(seed), ...) call must stay inline"
    );
    assert_eq!(
        children[1..].iter().map(count_user_calls).sum::<usize>(),
        10,
        "all 10 ordinary badge(...) calls must lower to UserCall"
    );
}

#[test]
fn slot_binding_inlines_formatting_call_for_mounted_and_unused_components() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": {
            "Money": { "kind": "decimal", "precision": 12, "scale": 2 },
            "Count": { "kind": "integer", "bits": 32, "signed": true }
        },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let make_src = |digits: u8, mounted: bool| {
        let mount = if mounted {
            r#"<Card price={price} count={count} seed={seed}></Card>"#
        } else {
            ""
        };
        let ordinary_calls: String = (0..10)
            .map(|i| format!(r#"<p>{{badge(seed + "{i}")}}</p>"#))
            .collect::<Vec<_>>()
            .join("\n        ");
        format!(
            r#"app "Slot formatting mounted and unused" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  type Count = integer {{ bits: 32; signed: true; }};
  fn id_num(d: number) -> number = d;
  fn choose(d: number) -> number = id_num(d);
  fn use_choose_twice(x: number) -> number = choose(x) + choose(x + 1);
  fn badge(x: text) -> text = "[badge-slot-prefix:" + x + "::" + x + "::" + x + "]";
  component Card {{
    prop price: Money;
    prop count: Count;
    prop seed: text;
    slot body(d: number, lbl: text);
    view {{
      <slot name="body" d={{choose({digits})}} lbl={{badge(seed)}}>
        <p>{{format_decimal(price, DecimalFormat {{
          min_fraction: d,
          max_fraction: 2,
          rounding: Rounding::literal("half_even"),
          grouping: Grouping::literal("grouped")
        }})}}</p>
        <p>{{plural(count, lbl, "items")}}</p>
      </slot>
    }}
  }}
  actor main {{
    state price: Money = "12.50";
    state count: Count = "1";
    state seed: text = "a";
    view {{
      <div>
        {mount}
        {ordinary_calls}
      </div>
    }}
  }}
}}"#
        )
    };
    fn count_user_calls(v: &serde_json::Value) -> usize {
        match v {
            serde_json::Value::Object(map) => {
                usize::from(map.contains_key("UserCall"))
                    + map.values().map(count_user_calls).sum::<usize>()
            }
            serde_json::Value::Array(items) => items.iter().map(count_user_calls).sum(),
            _ => 0,
        }
    }
    for mounted in [false, true] {
        let bad = parser::parse(&make_src(5, mounted)).unwrap();
        let err = check::check_profile(&bad, &fmt_policy, Profile::Uix1)
            .err()
            .expect("slot choose(5) feeding min_fraction with max_fraction=2 must fail");
        assert_eq!(
            err.code, "UIX_FORMAT_INVALID_INPUT",
            "mounted={mounted}: expected UIX_FORMAT_INVALID_INPUT, got {err:?}"
        );

        let good = parser::parse(&make_src(2, mounted)).unwrap();
        let checked = check::check_profile(&good, &fmt_policy, Profile::Uix1).unwrap();
        let out = wodget::web::emit(&checked);
        let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert_eq!(fn_names, std::collections::BTreeSet::from(["badge"]));
        // The 10 ordinary actor calls use UserCall("badge"); the slot's formatting-sensitive
        // lbl={badge(seed)} stays inline so total UserCall count in actor view is exactly 10.
        assert_eq!(
            count_user_calls(&ir["actors"][0]["view"]),
            10,
            "mounted={mounted}: only the 10 ordinary badge calls should lower to UserCall"
        );
    }
}

#[test]
fn discarded_diamond_and_unrelated_declarations_preserve_formatting_diagnostic() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    // 30 unrelated functions returning 200-element lists (6000+ nodes, exceeding any fixed
    // 4096-node summary budget) plus a 12-deep diamond q0..q12.
    let big_list = (0..200)
        .map(|i| format!(r#""unrelated-payload-{i}""#))
        .collect::<Vec<_>>()
        .join(", ");
    let mut noise = String::new();
    for i in 0..30 {
        noise.push_str(&format!(
            "fn unrelated_{i}() -> list<text> = [{big_list}];\n"
        ));
    }
    let mut diamond = String::from("fn q0(x: number) -> number = (x + x) + (x + x);\n");
    for i in 1..=12 {
        let prev = i - 1;
        diamond.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let make_src = |digits: u8, via_slot: bool| {
        let body = if via_slot {
            format!(
                r#"component Card {{
    prop price: Money;
    prop seed: number;
    slot body(d: number);
    view {{
      <slot name="body" d={{first_num({digits}, q12(seed))}}>
        <p>{{format_decimal(price, DecimalFormat {{
          min_fraction: d,
          max_fraction: 2,
          rounding: Rounding::literal("half_even"),
          grouping: Grouping::literal("grouped")
        }})}}</p>
      </slot>
    }}
  }}
  actor main {{
    state price: Money = "12.50";
    state seed: number = 1;
    view {{ <Card price={{price}} seed={{seed}}></Card> }}
  }}"#
            )
        } else {
            format!(
                r#"actor main {{
    state price: Money = "12.50";
    state seed: number = 1;
    view {{
      <p>{{format_decimal(price, DecimalFormat {{
        min_fraction: first_num({digits}, q12(seed)),
        max_fraction: 2,
        rounding: Rounding::literal("half_even"),
        grouping: Grouping::literal("grouped")
      }})}}</p>
    }}
  }}"#
            )
        };
        format!(
            r#"app "Unrelated declarations and discarded diamond" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  {noise}
  {diamond}
  fn first_num(a: number, b: number) -> number = a;
  {body}
}}"#
        )
    };
    for via_slot in [false, true] {
        let ok_prog = parser::parse(&make_src(2, via_slot)).unwrap();
        let ok_checked = check::check_profile(&ok_prog, &fmt_policy, Profile::Uix1)
            .expect("first_num(2, q12(seed)) must compile bounded");
        let ok_out = wodget::web::emit(&ok_checked);
        let ok_ir: serde_json::Value = serde_json::from_str(&ok_out.files["ir.json"]).unwrap();
        assert!(
            ok_ir.get("functions").is_none(),
            "via_slot={via_slot}: discarded q0..q12 must not emit into ir.functions"
        );

        let bad_prog = parser::parse(&make_src(5, via_slot)).unwrap();
        let err = check::check_profile(&bad_prog, &fmt_policy, Profile::Uix1)
            .err()
            .expect(
                "first_num(5, q12(seed)) must reject min_fraction=5 > 2 despite unrelated decls",
            );
        assert_eq!(
            err.code, "UIX_FORMAT_INVALID_INPUT",
            "via_slot={via_slot}: expected UIX_FORMAT_INVALID_INPUT, got {err:?}"
        );
    }
}

#[test]
fn nested_slot_forwarding_preserves_formatting_validation() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let make_src = |digits: u8, mounted: bool| {
        let mount_node = if mounted {
            "<Card price={price}></Card>"
        } else {
            "<p>idle</p>"
        };
        format!(
            r#"app "Nested slot forwarding" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn id_num(d: number) -> number = d;
  fn choose(d: number) -> number = id_num(d);
  fn use_choose_twice(x: number) -> number = choose(x) + choose(x + 1);
  component Card {{
    prop price: Money;
    slot outer(d: number);
    slot inner(q: number);
    view {{
      <slot name="outer" d={{choose({digits})}}>
        <slot name="inner" q={{d}}>
          <p>{{format_decimal(price, DecimalFormat {{
            min_fraction: q,
            max_fraction: 2,
            rounding: Rounding::literal("half_even"),
            grouping: Grouping::literal("grouped")
          }})}}</p>
        </slot>
      </slot>
    }}
  }}
  actor main {{
    state price: Money = "12.50";
    view {{
      <div>
        {mount_node}
      </div>
    }}
  }}
}}"#
        )
    };
    for mounted in [true, false] {
        let bad = parser::parse(&make_src(5, mounted)).unwrap();
        let err = check::check_profile(&bad, &fmt_policy, Profile::Uix1)
            .err()
            .expect("nested slot forwarding choose(5) must reject min_fraction=5 > 2");
        assert_eq!(
            err.code, "UIX_FORMAT_INVALID_INPUT",
            "mounted={mounted}: expected UIX_FORMAT_INVALID_INPUT, got {err:?}"
        );

        let good = parser::parse(&make_src(2, mounted)).unwrap();
        assert!(
            check::check_profile(&good, &fmt_policy, Profile::Uix1).is_ok(),
            "mounted={mounted}: nested slot forwarding choose(2) must succeed"
        );
    }
}

#[test]
fn component_prop_and_default_forwarding_preserve_formatting_validation() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let make_src = |digits: u8, mode: &str| {
        let (decls, actor_body) = match mode {
            "mounted_prop" => (
                String::new(),
                format!("<Card price={{price}} digits={{choose({digits})}}></Card>"),
            ),
            "unused_parent_prop" => (
                format!(
                    r#"component UnusedParent {{
    prop price: Money;
    view {{ <Card price={{price}} digits={{choose({digits})}}></Card> }}
  }}"#
                ),
                "<p>idle</p>".to_string(),
            ),
            "prop_default" => (
                format!(
                    r#"component DefaultCard {{
    prop price: Money;
    prop digits: number = choose({digits});
    view {{ <Card price={{price}} digits={{digits}}></Card> }}
  }}"#
                ),
                "<DefaultCard price={price}></DefaultCard>".to_string(),
            ),
            "chained_default" => (
                r#"component ChainedCard {
    prop price: Money;
    prop base: number;
    prop digits: number = base;
    view { <Card price={price} digits={digits}></Card> }
  }"#
                .to_string(),
                format!("<ChainedCard price={{price}} base={{choose({digits})}}></ChainedCard>"),
            ),
            _ => unreachable!(),
        };
        format!(
            r#"app "Component prop formatting" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn id_num(d: number) -> number = d;
  fn choose(d: number) -> number = id_num(d);
  fn use_choose_twice(x: number) -> number = choose(x) + choose(x + 1);
  component Card {{
    prop price: Money;
    prop digits: number;
    view {{
      <p>{{format_decimal(price, DecimalFormat {{
        min_fraction: digits,
        max_fraction: 2,
        rounding: Rounding::literal("half_even"),
        grouping: Grouping::literal("grouped")
      }})}}</p>
    }}
  }}
  {decls}
  actor main {{
    state price: Money = "12.50";
    view {{
      <div>
        {actor_body}
      </div>
    }}
  }}
}}"#
        )
    };
    for mode in [
        "mounted_prop",
        "unused_parent_prop",
        "prop_default",
        "chained_default",
    ] {
        let bad = parser::parse(&make_src(5, mode)).unwrap();
        let err = check::check_profile(&bad, &fmt_policy, Profile::Uix1)
            .err()
            .unwrap_or_else(|| panic!("mode={mode}: choose(5) must reject min_fraction=5 > 2"));
        assert_eq!(
            err.code, "UIX_FORMAT_INVALID_INPUT",
            "mode={mode}: expected UIX_FORMAT_INVALID_INPUT, got {err:?}"
        );

        let good = parser::parse(&make_src(2, mode)).unwrap();
        assert!(
            check::check_profile(&good, &fmt_policy, Profile::Uix1).is_ok(),
            "mode={mode}: choose(2) must succeed"
        );
    }
}

#[test]
fn discarded_slot_argument_in_formatting_option_does_not_expand_diamond() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let mut diamond = String::from("fn q0(x: number) -> number = x + 1;\n");
    for i in 1..=12 {
        let prev = i - 1;
        diamond.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let make_src = |digits: u8, mounted: bool| {
        let mount_node = if mounted {
            "<Card price={price} seed={seed}></Card>"
        } else {
            "<p>idle</p>"
        };
        format!(
            r#"app "Discarded slot diamond" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  {diamond}
  fn first_num(a: number, b: number) -> number = a;
  component Card {{
    prop price: Money;
    prop seed: number;
    slot body(d: number);
    view {{
      <slot name="body" d={{q12(seed)}}>
        <p>{{format_decimal(price, DecimalFormat {{
          min_fraction: first_num({digits}, d),
          max_fraction: 2,
          rounding: Rounding::literal("half_even"),
          grouping: Grouping::literal("grouped")
        }})}}</p>
      </slot>
    }}
  }}
  actor main {{
    state price: Money = "12.50";
    state seed: number = 1;
    view {{ {mount_node} }}
  }}
}}"#
        )
    };
    for mounted in [true, false] {
        let ok_prog = parser::parse(&make_src(2, mounted)).unwrap();
        let ok_checked =
            check::check_profile(&ok_prog, &fmt_policy, Profile::Uix1).unwrap_or_else(|e| {
                panic!("mounted={mounted}: discarded slot diamond must compile bounded, got {e:?}")
            });
        let ok_out = wodget::web::emit(&ok_checked);
        let ok_ir: serde_json::Value = serde_json::from_str(&ok_out.files["ir.json"]).unwrap();
        if !mounted {
            assert!(
                ok_ir.get("functions").is_none(),
                "unused component diamond must not leak into ir.functions"
            );
        }

        let bad_prog = parser::parse(&make_src(5, mounted)).unwrap();
        let err = check::check_profile(&bad_prog, &fmt_policy, Profile::Uix1)
            .err()
            .unwrap_or_else(|| {
                panic!("mounted={mounted}: first_num(5, d) must still reject min_fraction=5 > 2")
            });
        assert_eq!(
            err.code, "UIX_FORMAT_INVALID_INPUT",
            "mounted={mounted}: expected UIX_FORMAT_INVALID_INPUT, got {err:?}"
        );
    }
}

#[test]
fn replaced_slot_fallback_formatting_does_not_block_sharing_for_filled_uses() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let make_src = |use_fill: bool| {
        let cards = (0..10)
            .map(|i| {
                if use_fill {
                    format!(
                        r#"        <Card price={{price}} seed={{seed + {i}}}><fill name="body" let:lbl="lbl"><p>{{lbl}}</p></fill></Card>
"#
                    )
                } else {
                    format!(
                        r#"        <Card price={{price}} seed={{seed + {i}}}></Card>
"#
                    )
                }
            })
            .collect::<String>();
        format!(
            r#"app "Replaced slot fallback planner" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn badge(x: number) -> number =
    if x < 0 then 0 else ((x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6)) - ((x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6)) + 1;
  component Card {{
    prop price: Money;
    prop seed: number;
    slot body(lbl: number);
    view {{
      <slot name="body" lbl={{badge(seed)}}>
        <p>{{format_decimal(price, DecimalFormat {{
          min_fraction: lbl,
          max_fraction: 2,
          rounding: Rounding::literal("half_even"),
          grouping: Grouping::literal("grouped")
        }})}}</p>
      </slot>
    }}
  }}
  actor main {{
    state price: Money = "12.50";
    state seed: number = 1;
    view {{
      <div>
{cards}
      </div>
    }}
  }}
}}"#
        )
    };
    fn count_user_calls(v: &serde_json::Value) -> usize {
        match v {
            serde_json::Value::Object(map) => {
                usize::from(map.contains_key("UserCall"))
                    + map.values().map(count_user_calls).sum::<usize>()
            }
            serde_json::Value::Array(items) => items.iter().map(count_user_calls).sum(),
            _ => 0,
        }
    }

    // When all 10 uses replace the formatting fallback with a plain display fill,
    // `badge` must be shared in ir.functions and called via UserCall at all 10 sites.
    let filled_prog = parser::parse(&make_src(true)).unwrap();
    let filled_checked = check::check_profile(&filled_prog, &fmt_policy, Profile::Uix1)
        .expect("filled cards must compile cleanly");
    let filled_out = wodget::web::emit(&filled_checked);
    let filled_ir: serde_json::Value = serde_json::from_str(&filled_out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = filled_ir["functions"]
        .as_array()
        .expect("badge must be shared when formatting fallback is replaced by plain fills")
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(
        fn_names.contains("badge"),
        "expected badge in ir.functions, got {fn_names:?}"
    );
    assert_eq!(
        count_user_calls(&filled_ir["actors"][0]["view"]),
        10,
        "all 10 filled Card uses should emit shared UserCall to badge"
    );

    // Negative control: when the formatting fallback is active (no fill), `badge` is
    // forced inline at every formatting site and must not be emitted in ir.functions.
    let fallback_prog = parser::parse(&make_src(false)).unwrap();
    let fallback_checked = check::check_profile(&fallback_prog, &fmt_policy, Profile::Uix1)
        .expect("fallback cards must compile cleanly");
    let fallback_out = wodget::web::emit(&fallback_checked);
    let fallback_ir: serde_json::Value =
        serde_json::from_str(&fallback_out.files["ir.json"]).unwrap();
    assert!(
        fallback_ir.get("functions").is_none(),
        "formatting fallback must keep badge inline rather than emitting ir.functions"
    );
}

#[test]
fn independent_and_chained_prop_defaults_stay_linear_in_work_counter() {
    let independent_props = (0..16)
        .map(|i| format!("    prop p{i}: number = {i};\n"))
        .collect::<String>();
    let independent_src = format!(
        r#"app "Independent defaults" {{
  layout workspace;
  component ManyDefaults {{
{independent_props}    view {{ <p>plain</p> }}
  }}
  actor main {{
    view {{ <p>static</p> }}
  }}
}}"#
    );
    let indep_prog = parser::parse(&independent_src).unwrap();
    let indep_visits = check::prop_formatting_analysis_visits(&indep_prog, "ManyDefaults");
    assert_eq!(
        indep_visits, 16,
        "16 independent literal defaults must visit each prop once (got {indep_visits})"
    );
    assert!(
        check::check_profile(&indep_prog, &base_policy(), Profile::Uix1).is_ok(),
        "16 independent prop defaults must compile cleanly"
    );

    let mut chained_props = String::from("    prop p0: number = 1;\n");
    for i in 1..16 {
        let prev = i - 1;
        chained_props.push_str(&format!("    prop p{i}: number = p{prev};\n"));
    }
    let chained_src = format!(
        r#"app "Chained defaults" {{
  layout workspace;
  component ChainedDefaults {{
{chained_props}    view {{ <p>{{p15}}</p> }}
  }}
  actor main {{
    view {{ <p>static</p> }}
  }}
}}"#
    );
    let chained_prog = parser::parse(&chained_src).unwrap();
    let chained_visits = check::prop_formatting_analysis_visits(&chained_prog, "ChainedDefaults");
    assert_eq!(
        chained_visits, 16,
        "16 chained defaults must memoize to 16 visits (got {chained_visits})"
    );
    assert!(
        check::check_profile(&chained_prog, &base_policy(), Profile::Uix1).is_ok(),
        "16 chained prop defaults must compile cleanly"
    );
}

#[test]
fn replaced_fallback_with_child_and_diamond_preserves_ir_references_and_bounded_check() {
    let mut diamond = String::from("fn q0(x: number) -> number = x + 1;\n");
    for i in 1..=12 {
        let prev = i - 1;
        diamond.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let source = format!(
        r#"app "Replaced fallback integrity" {{
  layout workspace;
  {diamond}
  component Child {{
    prop seed: number;
    view {{ <p>{{q12(seed)}}</p> }}
  }}
  component Panel {{
    prop seed: number;
    slot body();
    view {{
      <slot name="body">
        <div>
          <Child seed={{seed}}></Child>
          <p>{{q12(seed)}}</p>
        </div>
      </slot>
    }}
  }}
  actor main {{
    state seed: number = 1;
    view {{
      <Panel seed={{seed}}>
        <fill name="body"><p>replaced</p></fill>
      </Panel>
    }}
  }}
}}"#
    );
    let policy = base_policy();
    let prog = parser::parse(&source).unwrap();
    let checked = check::check_profile(&prog, &policy, Profile::Uix1).expect(
        "mounted Panel whose replaced fallback uses Child + q12 must compile bounded with valid IR references",
    );
    let out = wodget::web::emit(&checked);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();

    // Every serialized Scope.definition and UserCall in ir.json must resolve.
    let comp_ids: std::collections::BTreeSet<u64> = ir["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_u64().unwrap())
        .collect();
    let fn_names: std::collections::BTreeSet<&str> = ir
        .get("functions")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().map(|f| f["name"].as_str().unwrap()).collect())
        .unwrap_or_default();

    fn check_refs(
        v: &serde_json::Value,
        comp_ids: &std::collections::BTreeSet<u64>,
        fn_names: &std::collections::BTreeSet<&str>,
    ) {
        match v {
            serde_json::Value::Object(map) => {
                if let Some(scope) = map.get("Scope") {
                    let def = scope["definition"].as_u64().unwrap();
                    assert!(
                        comp_ids.contains(&def),
                        "dangling Scope.definition {def}; defined={comp_ids:?}"
                    );
                }
                if let Some(call) = map.get("UserCall") {
                    let name = call["name"].as_str().unwrap();
                    assert!(
                        fn_names.contains(name),
                        "dangling UserCall {name}; defined={fn_names:?}"
                    );
                }
                for child in map.values() {
                    check_refs(child, comp_ids, fn_names);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    check_refs(item, comp_ids, fn_names);
                }
            }
            _ => (),
        }
    }
    check_refs(&ir, &comp_ids, &fn_names);

    // The actor's emitted JS code must NOT include q0..q12 because the fallback was replaced.
    let config_raw = out.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let config: serde_json::Value = serde_json::from_str(config_raw).unwrap();
    let actor_code = config["actors"][0]["code"].as_str().unwrap();
    assert!(
        !actor_code.contains("$fn") && !actor_code.contains("$call"),
        "replaced fallback diamond must not bloat emitted actor JS code"
    );
}

#[test]
fn caller_supplied_fill_formatting_forwarded_prop_preserves_constant_validation() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let make_src = |digits: u8, in_unused_parent: bool| {
        let call_site = format!(
            r#"<Card x={{choose({digits})}}>
          <fill name="body" let:v="v">
            <p>{{format_decimal(price, DecimalFormat {{
              min_fraction: v,
              max_fraction: 2,
              rounding: Rounding::literal("half_even"),
              grouping: Grouping::literal("grouped")
            }})}}</p>
          </fill>
        </Card>"#
        );
        let (extra_comp, actor_view) = if in_unused_parent {
            (
                format!(
                    r#"component UnusedParent {{
    prop price: Money;
    view {{ {call_site} }}
  }}"#
                ),
                "<p>idle</p>".to_string(),
            )
        } else {
            (String::new(), call_site)
        };
        format!(
            r#"app "Caller fill formats forwarded prop" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn id_num(d: number) -> number = d;
  fn choose(d: number) -> number = id_num(d);
  fn use_choose_twice(x: number) -> number = choose(x) + choose(x + 1);
  component Card {{
    prop x: number;
    slot body(v: number);
    view {{
      <slot name="body" v={{x}}><p>{{v}}</p></slot>
    }}
  }}
  {extra_comp}
  actor main {{
    state price: Money = "12.50";
    view {{ {actor_view} }}
  }}
}}"#
        )
    };
    for in_unused_parent in [false, true] {
        let bad = parser::parse(&make_src(5, in_unused_parent)).unwrap();
        let err = check::check_profile(&bad, &fmt_policy, Profile::Uix1)
            .err()
            .unwrap_or_else(|| {
                panic!(
                    "in_unused_parent={in_unused_parent}: choose(5) must reject min_fraction=5 > 2"
                )
            });
        assert_eq!(
            err.code, "UIX_FORMAT_INVALID_INPUT",
            "in_unused_parent={in_unused_parent}: expected UIX_FORMAT_INVALID_INPUT, got {err:?}"
        );

        let good = parser::parse(&make_src(2, in_unused_parent)).unwrap();
        assert!(
            check::check_profile(&good, &fmt_policy, Profile::Uix1).is_ok(),
            "in_unused_parent={in_unused_parent}: choose(2) must succeed"
        );
    }
}

#[test]
fn repeated_outlets_reusing_one_fill_share_helper_and_reduce_actor_code_bytes() {
    let outlets = (0..10)
        .map(|i| format!(r#"        <slot name="cell" v={{seed + {i}}}><p>{{v}}</p></slot>"#))
        .collect::<Vec<_>>()
        .join("\n");
    let shared_src = format!(
        r#"app "Repeated outlets fill sharing" {{
  layout workspace;
  fn badge(x: number) -> number =
    ((x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6) + (x + 7) * (x + 8));
  component Grid {{
    prop seed: number;
    slot cell(v: number);
    view {{
      <div>
{outlets}
      </div>
    }}
  }}
  actor main {{
    state seed: number = 1;
    view {{
      <Grid seed={{seed}}>
        <fill name="cell" let:v="v"><p>{{badge(v)}}</p></fill>
      </Grid>
    }}
  }}
}}"#
    );
    let manual_inlined_cells = (0..10)
        .map(|i| {
            format!(
                r#"        <p>{{(((seed + {i}) + 1) * ((seed + {i}) + 2) + ((seed + {i}) + 3) * ((seed + {i}) + 4) + ((seed + {i}) + 5) * ((seed + {i}) + 6) + ((seed + {i}) + 7) * ((seed + {i}) + 8))}}</p>"#
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let inlined_src = format!(
        r#"app "Repeated outlets fill sharing" {{
  layout workspace;
  actor main {{
    state seed: number = 1;
    view {{
      <div>
{manual_inlined_cells}
      </div>
    }}
  }}
}}"#
    );

    let policy = base_policy();
    let shared_prog = parser::parse(&shared_src).unwrap();
    let shared_checked = check::check_profile(&shared_prog, &policy, Profile::Uix1).unwrap();
    let shared_out = wodget::web::emit(&shared_checked);
    let inlined_prog = parser::parse(&inlined_src).unwrap();
    let inlined_checked = check::check_profile(&inlined_prog, &policy, Profile::Uix1).unwrap();
    let inlined_out = wodget::web::emit(&inlined_checked);
    let ir: serde_json::Value = serde_json::from_str(&shared_out.files["ir.json"]).unwrap();
    let fn_names: std::collections::BTreeSet<&str> = ir["functions"]
        .as_array()
        .expect("badge must be shared across 10 outlets reusing one fill")
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(fn_names.contains("badge"));

    fn count_user_calls(v: &serde_json::Value) -> usize {
        match v {
            serde_json::Value::Object(map) => {
                usize::from(map.contains_key("UserCall"))
                    + map.values().map(count_user_calls).sum::<usize>()
            }
            serde_json::Value::Array(items) => items.iter().map(count_user_calls).sum(),
            _ => 0,
        }
    }
    assert_eq!(
        count_user_calls(&ir["actors"][0]["view"]),
        10,
        "10 outlets reusing one fill must emit 10 UserCall sites"
    );

    let extract_actor_code = |js: &str| -> String {
        let raw = js
            .split_once("const program = ")
            .unwrap()
            .1
            .split_once(";\n")
            .unwrap()
            .0;
        let cfg: serde_json::Value = serde_json::from_str(raw).unwrap();
        cfg["actors"][0]["code"].as_str().unwrap().to_string()
    };
    let shared_code = extract_actor_code(&shared_out.files["app.js"]);
    let inlined_code = extract_actor_code(&inlined_out.files["app.js"]);
    assert!(
        shared_code.len() < inlined_code.len(),
        "sharing badge across 10 outlets must reduce actor JS bytes ({} >= {})",
        shared_code.len(),
        inlined_code.len()
    );
}

#[test]
fn sharing_on_and_off_produce_identical_diagnostics_on_small_fixtures() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let fixtures: Vec<(&str, String)> = vec![
        (
            "prop_bad",
            r#"component Card {
    prop price: Money;
    prop digits: number;
    view { <p>{format_decimal(price, DecimalFormat { min_fraction: digits, max_fraction: 2, rounding: Rounding::literal("half_even"), grouping: Grouping::literal("grouped") })}</p> }
  }
  actor main { state price: Money = "12.50"; view { <Card price={price} digits={choose(5)}></Card> } }"#.into(),
        ),
        (
            "prop_good",
            r#"component Card {
    prop price: Money;
    prop digits: number;
    view { <p>{format_decimal(price, DecimalFormat { min_fraction: digits, max_fraction: 2, rounding: Rounding::literal("half_even"), grouping: Grouping::literal("grouped") })}</p> }
  }
  actor main { state price: Money = "12.50"; view { <Card price={price} digits={choose(2)}></Card> } }"#.into(),
        ),
        (
            "fill_bad",
            r#"component Card {
    prop x: number;
    slot body(v: number);
    view { <slot name="body" v={x}><p>{v}</p></slot> }
  }
  actor main {
    state price: Money = "12.50";
    view {
      <Card x={choose(5)}>
        <fill name="body" let:v="v">
          <p>{format_decimal(price, DecimalFormat { min_fraction: v, max_fraction: 2, rounding: Rounding::literal("half_even"), grouping: Grouping::literal("grouped") })}</p>
        </fill>
      </Card>
    }
  }"#.into(),
        ),
        (
            "nested_slot_bad",
            r#"component Card {
    prop price: Money;
    slot outer(d: number);
    slot inner(q: number);
    view {
      <slot name="outer" d={choose(5)}>
        <slot name="inner" q={d}>
          <p>{format_decimal(price, DecimalFormat { min_fraction: q, max_fraction: 2, rounding: Rounding::literal("half_even"), grouping: Grouping::literal("grouped") })}</p>
        </slot>
      </slot>
    }
  }
  actor main { state price: Money = "12.50"; view { <Card price={price}></Card> } }"#.into(),
        ),
    ];

    for (label, body) in fixtures {
        let make_prog = |enable_sharing: bool| {
            let sharing_driver = if enable_sharing {
                "fn use_choose_twice(x: number) -> number = choose(x) + choose(x + 1);"
            } else {
                ""
            };
            format!(
                r#"app "Equivalence {label}" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn id_num(d: number) -> number = d;
  fn choose(d: number) -> number = id_num(d);
  {sharing_driver}
  {body}
}}"#
            )
        };
        let off = parser::parse(&make_prog(false)).unwrap();
        let on = parser::parse(&make_prog(true)).unwrap();
        let res_off = check::check_profile(&off, &fmt_policy, Profile::Uix1)
            .err()
            .map(|e| e.code);
        let res_on = check::check_profile(&on, &fmt_policy, Profile::Uix1)
            .err()
            .map(|e| e.code);
        assert_eq!(
            res_off, res_on,
            "fixture {label}: sharing off ({res_off:?}) and sharing on ({res_on:?}) must produce identical diagnostics"
        );
    }
}

fn count_named_user_calls(v: &serde_json::Value, target: &str) -> usize {
    match v {
        serde_json::Value::Object(map) => {
            let hit = usize::from(
                map.get("UserCall")
                    .and_then(|c| c.get("name"))
                    .and_then(|n| n.as_str())
                    == Some(target),
            );
            hit + map
                .values()
                .map(|child| count_named_user_calls(child, target))
                .sum::<usize>()
        }
        serde_json::Value::Array(items) => items
            .iter()
            .map(|item| count_named_user_calls(item, target))
            .sum(),
        _ => 0,
    }
}

#[test]
fn unfilled_outer_slot_preserves_inner_fill_for_prop_formatting_validation() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let make_src = |digits: u8, in_unused_parent: bool| {
        let call_site = format!(
            r#"<Card digits={{choose({digits})}}>
          <fill name="inner" let:q="q">
            <p>{{format_decimal(price, DecimalFormat {{
              min_fraction: q,
              max_fraction: 2,
              rounding: Rounding::literal("half_even"),
              grouping: Grouping::literal("grouped")
            }})}}</p>
          </fill>
        </Card>"#
        );
        let (extra_comp, actor_view) = if in_unused_parent {
            (
                format!(
                    r#"component UnusedParent {{
    prop price: Money;
    view {{ {call_site} }}
  }}"#
                ),
                "<p>idle</p>".to_string(),
            )
        } else {
            (String::new(), call_site)
        };
        format!(
            r#"app "Unfilled outer preserves inner fill" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn id_num(d: number) -> number = d;
  fn choose(d: number) -> number = id_num(d);
  fn use_choose_twice(x: number) -> number = choose(x) + choose(x + 1);
  component Card {{
    prop digits: number;
    slot outer(d: number);
    slot inner(q: number);
    view {{
      <slot name="outer" d={{digits}}>
        <slot name="inner" q={{d}}>
          <p>{{q}}</p>
        </slot>
      </slot>
    }}
  }}
  {extra_comp}
  actor main {{
    state price: Money = "12.50";
    view {{ {actor_view} }}
  }}
}}"#
        )
    };
    for in_unused_parent in [false, true] {
        let bad = parser::parse(&make_src(5, in_unused_parent)).unwrap();
        let err = check::check_profile(&bad, &fmt_policy, Profile::Uix1)
            .err()
            .unwrap_or_else(|| {
                panic!(
                    "in_unused_parent={in_unused_parent}: choose(5) forwarded through unfilled outer slot to formatting inner fill must reject"
                )
            });
        assert_eq!(
            err.code, "UIX_FORMAT_INVALID_INPUT",
            "in_unused_parent={in_unused_parent}: expected UIX_FORMAT_INVALID_INPUT, got {err:?}"
        );

        let good = parser::parse(&make_src(2, in_unused_parent)).unwrap();
        assert!(
            check::check_profile(&good, &fmt_policy, Profile::Uix1).is_ok(),
            "in_unused_parent={in_unused_parent}: choose(2) must succeed"
        );
    }
}

#[test]
fn two_component_slot_relay_preserves_prop_formatting_validation() {
    let fmt_policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let make_src = |digits: u8, in_unused_parent: bool| {
        let call_site = format!(
            r#"<Middle x={{choose({digits})}}>
          <fill name="out" let:q="q">
            <p>{{format_decimal(price, DecimalFormat {{
              min_fraction: q,
              max_fraction: 2,
              rounding: Rounding::literal("half_even"),
              grouping: Grouping::literal("grouped")
            }})}}</p>
          </fill>
        </Middle>"#
        );
        let (extra_comp, actor_view) = if in_unused_parent {
            (
                format!(
                    r#"component UnusedParent {{
    prop price: Money;
    view {{ {call_site} }}
  }}"#
                ),
                "<p>idle</p>".to_string(),
            )
        } else {
            (String::new(), call_site)
        };
        format!(
            r#"app "Two-component slot relay formatting" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  fn id_num(d: number) -> number = d;
  fn choose(d: number) -> number = id_num(d);
  fn use_choose_twice(x: number) -> number = choose(x) + choose(x + 1);
  component Leaf {{
    prop x: number;
    slot body(v: number);
    view {{
      <slot name="body" v={{x}}><p>{{v}}</p></slot>
    }}
  }}
  component Middle {{
    prop x: number;
    slot out(q: number);
    view {{
      <Leaf x={{x}}>
        <fill name="body" let:v="v">
          <slot name="out" q={{v}}><p>{{q}}</p></slot>
        </fill>
      </Leaf>
    }}
  }}
  {extra_comp}
  actor main {{
    state price: Money = "12.50";
    view {{ {actor_view} }}
  }}
}}"#
        )
    };
    for in_unused_parent in [false, true] {
        let bad = parser::parse(&make_src(5, in_unused_parent)).unwrap();
        let err = check::check_profile(&bad, &fmt_policy, Profile::Uix1)
            .err()
            .unwrap_or_else(|| {
                panic!(
                    "in_unused_parent={in_unused_parent}: choose(5) relayed through Middle -> Leaf -> Middle.out must reject"
                )
            });
        assert_eq!(
            err.code, "UIX_FORMAT_INVALID_INPUT",
            "in_unused_parent={in_unused_parent}: expected UIX_FORMAT_INVALID_INPUT, got {err:?}"
        );

        let good = parser::parse(&make_src(2, in_unused_parent)).unwrap();
        assert!(
            check::check_profile(&good, &fmt_policy, Profile::Uix1).is_ok(),
            "in_unused_parent={in_unused_parent}: choose(2) relay must succeed"
        );
    }
}

#[test]
fn inner_fill_and_coexisting_children_with_named_fill_count_exact_outlets() {
    let policy = base_policy();

    // Part 1: Unfilled outer slot fallback contains 10 nested `inner` outlets.
    // The caller's `inner` fill replaces those 10 fallbacks: `inner_badge` must be
    // shared across all 10 outlets while `fallback_only` is excluded.
    let inner_outlets = (0..10)
        .map(|i| {
            format!(
                r#"          <slot name="inner" v={{seed + {i}}}><p>{{fallback_only(v)}}</p></slot>"#
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let nested_src = format!(
        r#"app "Inner fill call counting" {{
  layout workspace;
  fn inner_badge(x: number) -> number =
    ((x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6) + (x + 7) * (x + 8));
  fn fallback_only(x: number) -> number =
    ((x + 9) * (x + 10) + (x + 11) * (x + 12) + (x + 13) * (x + 14) + (x + 15) * (x + 16));
  component Panel {{
    prop seed: number;
    slot outer();
    slot inner(v: number);
    view {{
      <slot name="outer">
        <div>
{inner_outlets}
        </div>
      </slot>
    }}
  }}
  actor main {{
    state seed: number = 1;
    view {{
      <Panel seed={{seed}}>
        <fill name="inner" let:v="v"><p>{{inner_badge(v)}}</p></fill>
      </Panel>
    }}
  }}
}}"#
    );
    let nested_prog = parser::parse(&nested_src).unwrap();
    let nested_checked = check::check_profile(&nested_prog, &policy, Profile::Uix1).unwrap();
    let nested_out = wodget::web::emit(&nested_checked);
    let nested_ir: serde_json::Value = serde_json::from_str(&nested_out.files["ir.json"]).unwrap();
    let nested_fns: std::collections::BTreeSet<&str> = nested_ir["functions"]
        .as_array()
        .expect("inner_badge must be shared across 10 inner outlets")
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(nested_fns.contains("inner_badge"));
    assert!(
        !nested_fns.contains("fallback_only"),
        "replaced inner fallback helper must not be shared into ir.functions"
    );
    assert_eq!(
        count_named_user_calls(&nested_ir["actors"][0]["view"], "inner_badge"),
        10,
        "actor view must emit 10 UserCall sites for inner_badge"
    );
    assert_eq!(
        count_named_user_calls(&nested_ir["actors"][0]["view"], "fallback_only"),
        0,
        "replaced inner fallback must emit 0 UserCall sites"
    );

    // Part 2: Ordinary children coexisting with a named `<fill name="aside">`.
    // `BoxCard` has 10 default `children` outlets and 1 `aside` outlet; `aside_once`
    // must be counted once (staying inline) rather than leaking into the implicit
    // `children` fill and being counted 11 times.
    let children_outlets = (0..10)
        .map(|_| r#"        <slot></slot>"#)
        .collect::<Vec<_>>()
        .join("\n");
    let coexist_src = format!(
        r#"app "Coexisting children and named fill" {{
  layout workspace;
  fn aside_once(x: number) -> number =
    ((x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6) + (x + 7) * (x + 8));
  component BoxCard {{
    slot children();
    slot aside();
    view {{
      <div>
{children_outlets}
        <slot name="aside"></slot>
      </div>
    }}
  }}
  actor main {{
    state seed: number = 1;
    view {{
      <BoxCard>
        <p>ordinary</p>
        <fill name="aside"><p>{{aside_once(seed)}}</p></fill>
      </BoxCard>
    }}
  }}
}}"#
    );
    let coexist_prog = parser::parse(&coexist_src).unwrap();
    let coexist_checked = check::check_profile(&coexist_prog, &policy, Profile::Uix1).unwrap();
    let coexist_out = wodget::web::emit(&coexist_checked);
    let coexist_ir: serde_json::Value =
        serde_json::from_str(&coexist_out.files["ir.json"]).unwrap();
    assert!(
        coexist_ir.get("functions").is_none(),
        "named fill helper used at 1 aside outlet must stay inline when coexisting with ordinary children"
    );
    assert_eq!(
        count_named_user_calls(&coexist_ir["actors"][0]["view"], "aside_once"),
        0,
        "single aside outlet must not emit a shared UserCall for aside_once"
    );
}

#[test]
fn fibonacci_prop_defaults_with_unrelated_fill_stay_linear_in_planner() {
    let mut props = String::from("    prop p0: number = 1;\n    prop p1: number = 2;\n");
    for i in 2..18 {
        let a = i - 1;
        let b = i - 2;
        props.push_str(&format!("    prop p{i}: number = p{a} + p{b};\n"));
    }
    let source = format!(
        r#"app "Fibonacci defaults with unrelated fill" {{
  layout workspace;
  fn bump(x: number) -> number = x + 1;
  component FibDefaults {{
{props}    slot extra();
    view {{
      <div>
        <p>{{bump(p17)}}</p>
        <slot name="extra"><p>fallback</p></slot>
      </div>
    }}
  }}
  actor main {{
    view {{
      <FibDefaults p0={{bump(1)}}>
        <fill name="extra"><p>unrelated</p></fill>
      </FibDefaults>
    }}
  }}
}}"#
    );
    let prog = parser::parse(&source).unwrap();
    let (_, prop_fmt_visits) = check::shared_planner_work_counts(&prog);
    // p0 feeds p2 through p17. The independent p1 default needs no demand query.
    // Unmemoized Fibonacci(18) would exceed 4,000 visits.
    assert!(
        (17..=64).contains(&prop_fmt_visits),
        "expected 17..=64 formatting analysis visits for Fibonacci defaults with unrelated fill, got {prop_fmt_visits}"
    );
    let policy = base_policy();
    assert!(
        check::check_profile(&prog, &policy, Profile::Uix1).is_ok(),
        "Fibonacci defaults component with unrelated fill must check cleanly"
    );
}

#[test]
fn deep_nested_four_outlet_components_stay_linear_in_production_planner() {
    // 12 nested components each multiplying the `body` outlet by 4 (4^12 = 16,777,216
    // logical outlets). The production planner must summarize each fill once per level
    // and saturate multiplicities in O(12) node visits.
    let mut comps = String::from(
        r#"  component C0 {
    slot body();
    view {
      <div>
        <slot name="body"></slot>
        <slot name="body"></slot>
        <slot name="body"></slot>
        <slot name="body"></slot>
      </div>
    }
  }
"#,
    );
    for i in 1..12 {
        let prev = i - 1;
        comps.push_str(&format!(
            r#"  component C{i} {{
    slot body();
    view {{
      <C{prev}>
        <fill name="body">
          <div>
            <slot name="body"></slot>
            <slot name="body"></slot>
            <slot name="body"></slot>
            <slot name="body"></slot>
          </div>
        </fill>
      </C{prev}>
    }}
  }}
"#
        ));
    }
    let deep_src = format!(
        r#"app "Deep 4^12 outlet planner" {{
  layout workspace;
  fn badge(x: number) -> number =
    ((x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6) + (x + 7) * (x + 8));
{comps}  actor main {{
    state seed: number = 1;
    view {{
      <C11>
        <fill name="body"><p>{{badge(seed)}}</p></fill>
      </C11>
    }}
  }}
}}"#
    );
    let deep_prog = parser::parse(&deep_src).unwrap();
    let (node_visits, _) = check::shared_planner_work_counts(&deep_prog);
    assert!(
        node_visits < 256,
        "12 nested 4-outlet components must stay O(levels) in planner node visits (< 256), got {node_visits}"
    );

    // End-to-end check on a 3-level (4^3 = 64) hierarchy within the 512-instance expansion limit:
    // verifies the exact emitted UserCall count across all 64 expanded outlets.
    let small_src = r#"app "Small 4^3 outlet expansion" {
  layout workspace;
  fn badge(x: number) -> number =
    ((x + 1) * (x + 2) + (x + 3) * (x + 4) + (x + 5) * (x + 6) + (x + 7) * (x + 8));
  component C0 {
    slot body();
    view {
      <div>
        <slot name="body"></slot>
        <slot name="body"></slot>
        <slot name="body"></slot>
        <slot name="body"></slot>
      </div>
    }
  }
  component C1 {
    slot body();
    view {
      <C0>
        <fill name="body">
          <div>
            <slot name="body"></slot>
            <slot name="body"></slot>
            <slot name="body"></slot>
            <slot name="body"></slot>
          </div>
        </fill>
      </C0>
    }
  }
  component C2 {
    slot body();
    view {
      <C1>
        <fill name="body">
          <div>
            <slot name="body"></slot>
            <slot name="body"></slot>
            <slot name="body"></slot>
            <slot name="body"></slot>
          </div>
        </fill>
      </C1>
    }
  }
  actor main {
    state seed: number = 1;
    view {
      <C2>
        <fill name="body"><p>{badge(seed)}</p></fill>
      </C2>
    }
  }
}"#;
    let policy = base_policy();
    let small_prog = parser::parse(small_src).unwrap();
    let small_checked = check::check_profile(&small_prog, &policy, Profile::Uix1).unwrap();
    let small_out = wodget::web::emit(&small_checked);
    let small_ir: serde_json::Value = serde_json::from_str(&small_out.files["ir.json"]).unwrap();
    assert_eq!(
        count_named_user_calls(&small_ir["actors"][0]["view"], "badge"),
        64,
        "4^3 nested outlets must emit 64 shared UserCall sites for badge"
    );
}

#[test]
fn mounted_component_single_use_helper_stays_inline_despite_unused_double_caller() {
    let policy = base_policy();
    let make_src = |include_unused_twice: bool, in_active_fallback: bool| {
        let unused = if include_unused_twice {
            "fn unused_twice(x: number) -> number = tiny(x) + tiny(x + 1);"
        } else {
            ""
        };
        let (slot_decl, card_view, actor_view) = if in_active_fallback {
            (
                "    slot body();\n",
                r#"<slot name="body"><p>{tiny(x)}</p></slot>"#,
                r#"<Card x={n}></Card>"#,
            )
        } else {
            ("", r#"<p>{tiny(x)}</p>"#, r#"<Card x={n}></Card>"#)
        };
        format!(
            r#"app "Single-use component helper stays inline" {{
  layout workspace;
  fn tiny(x: number) -> number = (x + 1) * (x + 2) + (x + 3);
  {unused}
  component Card {{
    prop x: number;
{slot_decl}    view {{ {card_view} }}
  }}
  actor main {{
    state n: number = 1;
    view {{ {actor_view} }}
  }}
}}"#
        )
    };

    for in_active_fallback in [false, true] {
        let base_prog = parser::parse(&make_src(false, in_active_fallback)).unwrap();
        let base_checked = check::check_profile(&base_prog, &policy, Profile::Uix1).unwrap();
        let base_out = wodget::web::emit(&base_checked);
        let base_ir: serde_json::Value = serde_json::from_str(&base_out.files["ir.json"]).unwrap();

        let with_unused_prog = parser::parse(&make_src(true, in_active_fallback)).unwrap();
        let with_unused_checked =
            check::check_profile(&with_unused_prog, &policy, Profile::Uix1).unwrap();
        let with_unused_out = wodget::web::emit(&with_unused_checked);
        let with_unused_ir: serde_json::Value =
            serde_json::from_str(&with_unused_out.files["ir.json"]).unwrap();

        assert!(
            with_unused_ir.get("functions").is_none(),
            "in_active_fallback={in_active_fallback}: single-use helper in mounted component must not emit ir.functions even when unused_twice calls it twice"
        );
        assert_eq!(
            with_unused_ir["schema_version"], base_ir["schema_version"],
            "in_active_fallback={in_active_fallback}: single-use helper must not trigger a shared-function schema_version upgrade"
        );
        assert_eq!(
            count_named_user_calls(&with_unused_ir["actors"][0]["view"], "tiny"),
            0,
            "in_active_fallback={in_active_fallback}: actor view must inline tiny"
        );
        assert_eq!(
            count_named_user_calls(&with_unused_ir["components"][0]["view"], "tiny"),
            0,
            "in_active_fallback={in_active_fallback}: mounted component template must inline tiny"
        );
    }
}

#[test]
fn only_mounts_that_omit_a_prop_count_its_default_helper() {
    let policy = base_policy();
    for omitted in [0, 1, 8] {
        let mounts = (0..12)
            .map(|i| match i {
                i if i < omitted => r#"<Card seed={seed}></Card>"#,
                i if i % 2 == 0 => r#"<Card seed={seed} label="supplied"></Card>"#,
                _ => r#"<Card seed={seed} label={seed}></Card>"#,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let source = format!(
            r#"app "Default helper calls" {{
  layout workspace;
  fn badge(s: text) -> text = "[default label for this card, rendered when the label prop is omitted: " + s + ":" + s + ":" + s + "]";
  component Card {{
    prop seed: text;
    prop label: text = badge(seed);
    view {{ <p>{{label}}</p> }}
  }}
  actor main {{
    state seed: text = "seed";
    view {{ <div>{mounts}</div> }}
  }}
}}"#
        );
        let prog = parser::parse(&source).unwrap();
        let checked = check::check_profile(&prog, &policy, Profile::Uix1).unwrap();
        let out = wodget::web::emit(&checked);
        let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        assert_eq!(
            ir.get("functions").is_some(),
            omitted == 8,
            "number of mounts selecting the default: {omitted}"
        );
        assert_eq!(
            count_named_user_calls(&ir["actors"][0]["view"], "badge"),
            if omitted == 8 { omitted } else { 0 },
            "number of mounts selecting the default: {omitted}"
        );
    }
}

#[test]
fn overridden_diamond_default_is_checked_without_emitting_its_helpers() {
    let mut helpers = String::from("fn q0(x: number) -> number = x + 1;\n");
    for i in 1..=12 {
        let prev = i - 1;
        helpers.push_str(&format!(
            "fn q{i}(x: number) -> number = (q{prev}(x) + q{prev}(x)) + (q{prev}(x) + q{prev}(x));\n"
        ));
    }
    let source = format!(
        r#"app "Overridden diamond default" {{
  layout workspace;
  type Money = decimal {{ precision: 12; scale: 2; }};
  {helpers}
  fn show(amt: Money, digits: number) -> text = format_decimal(amt, DecimalFormat {{
    min_fraction: digits, max_fraction: 2,
    rounding: Rounding::literal("half_even"), grouping: Grouping::literal("grouped")
  }});
  component Card {{
    prop price: Money;
    prop seed: number;
    prop value: number = q12(seed);
    view {{ <p>{{show(price, value)}}</p> }}
  }}
  component Pair {{
    prop price: Money;
    prop n: number;
    view {{ <div>
      <Card price={{price}} seed={{n}} value={{n}}></Card>
      <Card price={{price}} seed={{n}} value={{n}}></Card>
    </div> }}
  }}
  actor main {{
    state price: Money = "12.50";
    state n: number = 1;
    view {{ <Pair price={{price}} n={{n}}></Pair> }}
  }}
}}"#
    );
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {}, "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let prog = parser::parse(&source).unwrap();
    let checked = check::check_profile(&prog, &policy, Profile::Uix1).unwrap();
    let out = wodget::web::emit(&checked);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert!(ir.get("functions").is_none());

    let invalid = source.replace(
        "prop value: number = q12(seed);",
        "prop value: number = true;",
    );
    let prog = parser::parse(&invalid).unwrap();
    let error = check::check_profile(&prog, &policy, Profile::Uix1)
        .err()
        .expect("the overridden default must still satisfy its declared type");
    assert_eq!(error.code, "UIX_PROP_DEFAULT");

    let invalid = source.replace("q12(seed);", "show(price, 5);");
    let prog = parser::parse(&invalid).unwrap();
    let error = check::check_profile(&prog, &policy, Profile::Uix1)
        .err()
        .expect("formatting calls inside an overridden default must validate their options");
    assert_eq!(error.code, "UIX_FORMAT_INVALID_INPUT");
}
