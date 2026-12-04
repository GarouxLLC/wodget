use wodget::{check::Policy, compile, limits::CompilerLimits};

fn instrument(mut out: wodget::artifacts::Artifacts) -> wodget::artifacts::Artifacts {
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js = js.replacen(
        marker,
        "globalThis.fnStepTest={actors,dispatch};\ntry{\n for(const d of Object.values(program.data))",
        1,
    );
    out
}

fn step_budget_source() -> &'static str {
    r#"app "Shared function steps runtime" {
  layout workspace;
  fn fa(x: text) -> text = "[fa-payload:" + x + "::" + x + "::" + x + "]";
  fn fb(x: text) -> text = "[fb-payload:" + x + "::" + x + "::" + x + "]";
  actor main {
    state s: text = "ok";
    state out: text = "init";
    state count: number = 0;
    action run_single() {
      set out = fa(s);
      set count = count + 1;
    }
    action run_siblings() {
      set out = fa(s) + "|" + fb(s);
      set count = count + 1;
    }
    action run_nested_eager() {
      set out = fa(fb(s));
      set count = count + 1;
    }
    action pad_usage() {
      set out = fa("1") + fa("2") + fa("3") + fa("4") + fb("1") + fb("2") + fb("3") + fb("4");
    }
    view {
      <p class="out">{out}</p>
      <p class="count">{count}</p>
    }
  }
}"#
}

fn base_policy() -> Policy {
    Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap()
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn shared_function_steps_enforces_top_level_evaluation_boundary_in_browser() {
    let policy = base_policy();

    // 1. With function_steps = 1: single shared call succeeds; sibling calls and nested
    //    eager-argument calls both reject with VALUE_REJECTED; counter resets cleanly after
    //    each rejection so subsequent independent evaluations succeed.
    let mut one_step = CompilerLimits::default();
    one_step.set("function_steps", 1usize).unwrap();
    let out_one = one_step
        .run(|| compile(step_budget_source(), &policy))
        .unwrap();
    assert!(out_one.files["app.js"].contains("const $run="));
    assert!(out_one.files["app.js"].contains("++$cb.n>1)"));

    super::run_browser_observed(
        instrument(out_one),
        r#"
const a = fnStepTest.actors.get('main');
const expectCode = (act, label) => {
  const code = a.actions[act].failure?.code || a.actions[act].error;
  expect(code === 'VALUE_REJECTED', label + ' expected VALUE_REJECTED, got ' + JSON.stringify(a.actions[act]));
};

await fnStepTest.dispatch(a, 'run_single', []);
expect(a.config.state.out.value === '[fa-payload:ok::ok::ok]', 'single call output');
expect(a.config.state.count.value === 1, 'single call count');

await fnStepTest.dispatch(a, 'run_siblings', []);
expectCode('run_siblings', 'sibling shared calls');
expect(a.config.state.count.value === 1, 'sibling rejection leaves state unchanged');

// Fresh budget after sibling rejection:
await fnStepTest.dispatch(a, 'run_single', []);
expect(a.config.state.count.value === 2, 'counter reset after sibling rejection');

await fnStepTest.dispatch(a, 'run_nested_eager', []);
expectCode('run_nested_eager', 'nested eager-arg shared calls');
expect(a.config.state.count.value === 2, 'nested eager rejection leaves state unchanged');

// Fresh budget after nested eager rejection:
await fnStepTest.dispatch(a, 'run_single', []);
expect(a.config.state.count.value === 3, 'counter reset after nested eager rejection');
"#,
    );

    // 2. With function_steps = 2: both sibling calls and nested eager-argument calls succeed.
    let mut two_steps = CompilerLimits::default();
    two_steps.set("function_steps", 2usize).unwrap();
    let out_two = two_steps
        .run(|| compile(step_budget_source(), &policy))
        .unwrap();
    super::run_browser_observed(
        instrument(out_two),
        r#"
const a = fnStepTest.actors.get('main');
await fnStepTest.dispatch(a, 'run_siblings', []);
expect(!a.actions.run_siblings.error && !a.actions.run_siblings.failure, 'siblings succeed at limit 2');
expect(a.config.state.out.value === '[fa-payload:ok::ok::ok]|[fb-payload:ok::ok::ok]', 'siblings output');

await fnStepTest.dispatch(a, 'run_nested_eager', []);
expect(!a.actions.run_nested_eager.error && !a.actions.run_nested_eager.failure, 'nested eager succeeds at limit 2');
expect(a.config.state.out.value.includes('[fb-payload:ok::ok::ok]'), 'nested eager output');
"#,
    );

    // 3. With fold_steps = 1 (and default function_steps): nested shared calls succeed.
    let mut fold_one = CompilerLimits::default();
    fold_one.set("fold_steps", 1usize).unwrap();
    let out_fold = fold_one
        .run(|| compile(step_budget_source(), &policy))
        .unwrap();
    super::run_browser_observed(
        instrument(out_fold),
        r#"
const a = fnStepTest.actors.get('main');
await fnStepTest.dispatch(a, 'run_nested_eager', []);
expect(!a.actions.run_nested_eager.error && !a.actions.run_nested_eager.failure, 'fold_steps=1 does not constrain shared calls');
expect(a.config.state.count.value === 1, 'fold_steps=1 completed action');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn per_actor_shared_outer_with_inlined_leaf_succeeds_at_function_steps_one_with_actor_b() {
    let single_actor_policy = Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"actor_a":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let two_actor_policy = Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"actor_a":{"reads":[],"uses":[]},"actor_b":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();

    let actor_a_body = r#"
  actor actor_a {
    state s: text = "alpha";
    state out: text = "";
    action run() { set out = outer(s); }
    action pad() {
      set out = outer("1") + outer("2") + outer("3") + outer("4") + outer("5")
        + outer("6") + outer("7") + outer("8") + outer("9");
    }
    view { <p class="a-out">{out}</p> }
  }"#;
    let actor_b_body = r#"
  actor actor_b {
    state t: text = "beta";
    state out: text = "";
    action run() { set out = outer(t); }
    action pad() {
      set out = outer("1") + outer("2") + outer("3") + outer("4") + outer("5")
        + outer("6") + outer("7") + outer("8") + outer("9")
        + leaf("1") + leaf("2") + leaf("3") + leaf("4") + leaf("5")
        + leaf("6") + leaf("7") + leaf("8") + leaf("9") + leaf("10");
    }
    view { <p class="b-out">{out}</p> }
  }"#;
    let shared_defs = r#"
  fn leaf(x: text) -> text = "[leaf-body-content:" + x + "::" + x + "::" + x + "]";
  fn outer(x: text) -> text = "[outer-body-prefix:" + leaf(x) + ":end]";"#;

    let only_a_src =
        format!("app \"Per-actor only A\" {{ layout workspace; {shared_defs} {actor_a_body} }}");
    let only_b_src =
        format!("app \"Per-actor only B\" {{ layout workspace; {shared_defs} {actor_b_body} }}");
    let both_src = format!(
        "app \"Per-actor A and B\" {{ layout workspace; {shared_defs} {actor_a_body} {actor_b_body} }}"
    );
    let only_b_policy = Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"actor_b":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();

    let mut one_step = CompilerLimits::default();
    one_step.set("function_steps", 1usize).unwrap();

    // 1. Actor A alone: outer inlines leaf -> succeeds at function_steps=1.
    let out_a = one_step
        .run(|| compile(&only_a_src, &single_actor_policy))
        .unwrap();
    super::run_browser_observed(
        instrument(out_a),
        r#"
const a = fnStepTest.actors.get('actor_a');
await fnStepTest.dispatch(a, 'run', []);
expect(!a.actions.run.error && !a.actions.run.failure, 'only_a: actor_a outer must succeed at function_steps=1');
expect(a.config.state.out.value === '[outer-body-prefix:[leaf-body-content:alpha::alpha::alpha]:end]', 'only_a: output');
"#,
    );

    // 2. Actor B alone: B shares both outer and leaf -> outer calls leaf (2 steps) -> rejects at function_steps=1.
    let out_b = one_step
        .run(|| compile(&only_b_src, &only_b_policy))
        .unwrap();
    super::run_browser_observed(
        instrument(out_b),
        r#"
const b = fnStepTest.actors.get('actor_b');
await fnStepTest.dispatch(b, 'run', []);
const code = b.actions.run.failure?.code || b.actions.run.error;
expect(code === 'VALUE_REJECTED', 'only_b: actor_b outer must reject at function_steps=1, got ' + JSON.stringify(b.actions.run));
"#,
    );

    // 3. Actor A and Actor B together: A still succeeds (1 step) AND B still rejects (2 steps).
    let out_both = one_step
        .run(|| compile(&both_src, &two_actor_policy))
        .unwrap();
    super::run_browser_observed(
        instrument(out_both),
        r#"
const a = fnStepTest.actors.get('actor_a');
const b = fnStepTest.actors.get('actor_b');
await fnStepTest.dispatch(a, 'run', []);
expect(!a.actions.run.error && !a.actions.run.failure, 'both: actor_a outer must still succeed at function_steps=1');
expect(a.config.state.out.value === '[outer-body-prefix:[leaf-body-content:alpha::alpha::alpha]:end]', 'both: actor_a output');

await fnStepTest.dispatch(b, 'run', []);
const code = b.actions.run.failure?.code || b.actions.run.error;
expect(code === 'VALUE_REJECTED', 'both: actor_b outer must still reject at function_steps=1 alongside actor_a, got ' + JSON.stringify(b.actions.run));
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn activation_and_event_policy_enforce_function_steps_before_host_effect() {
    use wodget::{
        check, parser,
        web::{self, profile::Profile},
    };

    // 1. Activation path: shared calls appear exclusively in activate:click arguments.
    let act_src = r#"app "Activation steps" {
  layout workspace;
  type ClipboardText = text { max_utf8_bytes: 400000; };
  type CopyStatus = enum { values: ["copied"]; };
  type ErrorCode = enum { values: ["denied","unsupported","invalid_input","stale_owner","stale_handle","limit_exceeded","busy","io_failure","activation_required","unknown_completion"]; };
  type Retry = enum { values: ["never","explicit","reconcile"]; };
  type Message = text { max_utf8_bytes: 512; };
  record Problem { code: ErrorCode; retry: Retry; message: Message; }
  record CopyInput { text: ClipboardText; }
  union CopyReply { Ok(CopyStatus); Error(Problem); }
  capability copy mutation(CopyInput) -> CopyReply;
  fn fb(x: text) -> text = "[fb-activation-prefix:" + x + "::" + x + "::" + x + "]";
  actor main {
    uses copy;
    state seed: text = "hi";
    state status: text = "ready";
    action copied(result: outcome<CopyReply>) {
      match (result) {
        Returned(reply) => {
          match (reply) {
            Ok(v) => { set status = text(v); }
            Error(e) => { set status = text(e.code); }
          }
        }
        Failed(e) => { set status = text(e.code); }
        Unknown(_) => { set status = "unknown"; }
        Cancelled => { set status = "cancelled"; }
      }
    }
    view {
      <div>
        <button class="two" activate:click={copy(CopyInput{text: value_or(ClipboardText(fb(seed) + fb(seed)), ClipboardText::literal("fallback"))})} on:activation={copied(event)}>Two</button>
        <button class="one" activate:click={copy(CopyInput{text: value_or(ClipboardText(fb(seed)), ClipboardText::literal("fallback"))})} on:activation={copied(event)}>One</button>
        <button class="p1" activate:click={copy(CopyInput{text: value_or(ClipboardText(fb("1")), ClipboardText::literal("fallback"))})} on:activation={copied(event)}>P1</button>
        <button class="p2" activate:click={copy(CopyInput{text: value_or(ClipboardText(fb("2")), ClipboardText::literal("fallback"))})} on:activation={copied(event)}>P2</button>
        <button class="p3" activate:click={copy(CopyInput{text: value_or(ClipboardText(fb("3")), ClipboardText::literal("fallback"))})} on:activation={copied(event)}>P3</button>
        <button class="p4" activate:click={copy(CopyInput{text: value_or(ClipboardText(fb("4")), ClipboardText::literal("fallback"))})} on:activation={copied(event)}>P4</button>
        <button class="p5" activate:click={copy(CopyInput{text: value_or(ClipboardText(fb("5")), ClipboardText::literal("fallback"))})} on:activation={copied(event)}>P5</button>
        <button class="p6" activate:click={copy(CopyInput{text: value_or(ClipboardText(fb("6")), ClipboardText::literal("fallback"))})} on:activation={copied(event)}>P6</button>
        <p class="status">{status}</p>
      </div>
    }
  }
}"#;
    let act_prog = parser::parse(act_src).unwrap();
    let act_policy = super::activation_fixture::policy(&act_prog);

    let mut one_step = CompilerLimits::default();
    one_step.set("function_steps", 1usize).unwrap();
    let out_act_one = one_step.run(|| {
        let checked = check::check_profile(&act_prog, &act_policy, Profile::Uix1).unwrap();
        web::emit(&checked)
    });
    assert!(out_act_one.files["app.js"].contains("const $fn="));
    assert!(out_act_one.files["app.js"].contains("const $run="));

    let clipboard_stub = r#"
const q = s => document.querySelector(s), pause = ms => new Promise(r => setTimeout(r, ms));
const wait = async f => { for (let i = 0; i < 200; i++) { if (f()) return; await pause(10); } throw Error('activation timeout'); };
await wait(() => document.documentElement.dataset.ready === 'true');
const click = async selector => {
  const b = q(selector).getBoundingClientRect();
  document.documentElement.dataset.testClick = JSON.stringify([b.x + b.width / 2, b.y + b.height / 2]);
  await wait(() => !document.documentElement.dataset.testClick);
};
let copyCalls = 0;
Object.defineProperty(navigator, 'clipboard', {
  configurable: true,
  value: { writeText: async (txt) => { copyCalls++; globalThis.__lastCopied = txt; } }
});
"#;
    super::run_browser(
        instrument(out_act_one),
        &format!(
            r#"{clipboard_stub}
await click('button.two');
await pause(40);
expect(copyCalls === 0, 'activation rejection at function_steps=1 must happen before clipboard host effect, got ' + copyCalls);

// Next independent activation evaluation starts with a fresh budget and succeeds:
await click('button.one');
await wait(() => copyCalls === 1);
expect(globalThis.__lastCopied === '[fb-activation-prefix:hi::hi::hi]', 'copied text mismatch: ' + globalThis.__lastCopied);
"#
        ),
    );

    let mut two_steps = CompilerLimits::default();
    two_steps.set("function_steps", 2usize).unwrap();
    let out_act_two = two_steps.run(|| {
        let checked = check::check_profile(&act_prog, &act_policy, Profile::Uix1).unwrap();
        web::emit(&checked)
    });
    super::run_browser(
        instrument(out_act_two),
        &format!(
            r#"{clipboard_stub}
await click('button.two');
await wait(() => copyCalls === 1);
expect(globalThis.__lastCopied === '[fb-activation-prefix:hi::hi::hi][fb-activation-prefix:hi::hi::hi]', 'two-call copied text mismatch');
"#
        ),
    );

    // 2. Event-policy path: shared calls appear exclusively in event:keydown policy evaluators.
    let pol_src = r#"app "Event policy steps" {
  layout workspace;
  fn is_nav_key(k: text) -> bool =
    k == "Enter" || k == "Space" || k == "ArrowDown" || k == "ArrowUp" || k == "Escape" || k == "Tab";
  actor main {
    state hits: number = 0;
    action on_key(k: text) { set hits = hits + 1; }
    view {
      <div>
        <button class="two" event:keydown={prevent: is_nav_key(event.key) && is_nav_key(event.key), stop: false} on:keydown={on_key(event.key)}>Two</button>
        <button class="one" event:keydown={prevent: is_nav_key(event.key), stop: false} on:keydown={on_key(event.key)}>One</button>
        <button class="p1" event:keydown={prevent: is_nav_key(event.key), stop: false} on:keydown={on_key(event.key)}>P1</button>
        <button class="p2" event:keydown={prevent: is_nav_key(event.key), stop: false} on:keydown={on_key(event.key)}>P2</button>
        <button class="p3" event:keydown={prevent: is_nav_key(event.key), stop: false} on:keydown={on_key(event.key)}>P3</button>
        <button class="p4" event:keydown={prevent: is_nav_key(event.key), stop: false} on:keydown={on_key(event.key)}>P4</button>
        <button class="p5" event:keydown={prevent: is_nav_key(event.key), stop: false} on:keydown={on_key(event.key)}>P5</button>
        <button class="p6" event:keydown={prevent: is_nav_key(event.key), stop: false} on:keydown={on_key(event.key)}>P6</button>
        <p class="hits">{hits}</p>
      </div>
    }
  }
}"#;
    let pol_prog = parser::parse(pol_src).unwrap();
    let base_pol = base_policy();

    let out_pol_one = one_step.run(|| {
        let checked = check::check_profile(&pol_prog, &base_pol, Profile::Uix1).unwrap();
        web::emit(&checked)
    });
    assert!(out_pol_one.files["app.js"].contains("const $fn="));
    assert!(out_pol_one.files["app.js"].contains("const $run="));

    super::run_browser_observed(
        instrument(out_pol_one),
        r#"
const a = fnStepTest.actors.get('main');
const pause = () => new Promise(r => setTimeout(r, 30));
const fire = (sel) => {
  const ev = new KeyboardEvent('keydown', { key: 'Enter', cancelable: true, bubbles: true });
  document.querySelector(sel).dispatchEvent(ev);
  return ev.defaultPrevented;
};
const preventedTwo = fire('button.two');
await pause();
expect(!preventedTwo, 'event.policy rejection at function_steps=1 must happen before preventDefault');
expect(a.config.state.hits.value === 0, 'event.policy rejection must prevent action dispatch');

// Next independent event.policy evaluation starts fresh and succeeds:
const preventedOne = fire('button.one');
await pause();
expect(preventedOne, 'next independent single-call event.policy must preventDefault');
expect(a.config.state.hits.value === 1, 'next independent event.policy must dispatch action');
"#,
    );

    let out_pol_two = two_steps.run(|| {
        let checked = check::check_profile(&pol_prog, &base_pol, Profile::Uix1).unwrap();
        web::emit(&checked)
    });
    super::run_browser_observed(
        instrument(out_pol_two),
        r#"
const a = fnStepTest.actors.get('main');
const pause = () => new Promise(r => setTimeout(r, 30));
const ev = new KeyboardEvent('keydown', { key: 'Enter', cancelable: true, bubbles: true });
document.querySelector('button.two').dispatchEvent(ev);
await pause();
expect(ev.defaultPrevented, 'two sibling shared calls in event.policy must succeed at function_steps=2');
expect(a.config.state.hits.value === 1, 'event.policy action must dispatch at function_steps=2');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn nested_view_slots_share_same_budget_in_eager_render_and_lazy_inspection() {
    let source = r#"app "Nested slot budgets" {
  layout workspace;
  fn fa(x: text) -> text = "[fa-nested-prefix:" + x + "::" + x + "::" + x + "]";
  fn fb(x: text) -> text = "[fb-nested-prefix:" + x + "::" + x + "::" + x + "]";
  actor main {
    state show_branch: bool = true;
    state show_overload: bool = false;
    state s: text = "ok";
    state pad_out: text = "";
    derive d_fb: text = fb(s);
    action enable_overload() { set show_overload = true; }
    action pad() {
      set pad_out = fa("1") + fa("2") + fa("3") + fa("4") + fa("5") + fa("6")
        + fb("1") + fb("2") + fb("3") + fb("4") + fb("5") + fb("6");
    }
    view {
      <div>
        {#if show_branch}
          <p class="c1">{fa(s)}</p>
          <p class="c2">{fb(s)}</p>
        {/if}
        {#if show_overload}
          <p class="over">{fa(s) + d_fb}</p>
        {/if}
      </div>
    }
  }
}"#;
    let mut one_step = CompilerLimits::default();
    one_step.set("function_steps", 1usize).unwrap();
    let out = one_step.run(|| compile(source, &base_policy())).unwrap();

    super::run_browser_observed(
        instrument(out),
        r#"
const a = fnStepTest.actors.get('main');
// 1. Eager rendering: both child slots inside #if succeed independently at function_steps=1.
expect(document.querySelector('p.c1').textContent === '[fa-nested-prefix:ok::ok::ok]', 'eager child 1');
expect(document.querySelector('p.c2').textContent === '[fb-nested-prefix:ok::ok::ok]', 'eager child 2');

// 2. Lazy inspection: evaluating the same nested #if children lazily also succeeds independently.
a.rendering = true;
try {
  const inspected = a.instance.inspect();
  const branchVal = inspected[0]();
  expect(branchVal[0] === true && branchVal[1].length === 2, 'inspect branch structure');
  expect(branchVal[1][0]() === '[fa-nested-prefix:ok::ok::ok]', 'lazy inspect child 1');
  expect(branchVal[1][1]() === '[fb-nested-prefix:ok::ok::ok]', 'lazy inspect child 2');

  // 3. One child slot making 2 calls (direct fa(s) + forced derived d_fb calling fb(s))
  //    must exceed function_steps=1 in BOTH lazy inspection and eager rendering.
  a.config.state.show_overload.value = true;
  const inspectedOver = a.instance.inspect();
  const overBranch = inspectedOver[1]();
  let lazyCode = null;
  try { overBranch[1][0](); } catch (e) { lazyCode = e?.code || String(e); }
  expect(lazyCode === 'VALUE_REJECTED', 'lazy inspect overloaded child expected VALUE_REJECTED, got ' + lazyCode);

  let eagerCode = null;
  try { a.instance.view(); } catch (e) { eagerCode = e?.code || String(e); }
  expect(eagerCode === 'VALUE_REJECTED', 'eager render overloaded child expected VALUE_REJECTED, got ' + eagerCode);
} finally {
  a.rendering = false;
}
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn inlined_bridge_to_shared_leaf_preserves_per_actor_function_steps() {
    let policy: Policy = serde_json::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "actor_a": { "reads": [], "uses": [] },
            "actor_b": { "reads": [], "uses": [] }
        }
    }))
    .unwrap();
    let source = r#"app "Bridge per-actor steps" {
  layout workspace;
  fn leaf(x: text) -> text = "[leaf-body-content:" + x + "::" + x + "::" + x + "]";
  fn bridge(x: text) -> text = "[b:" + leaf(x) + "]";
  fn outer(x: text) -> text = "[outer-body-prefix:" + bridge(x) + ":suffix]";
  actor actor_a {
    state s: text = "a";
    state out: text = "";
    action run_outer() { set out = outer(s); }
    action pad() {
      set out = outer("1") + outer("2") + outer("3") + outer("4") + outer("5")
        + outer("6") + outer("7") + outer("8") + outer("9") + outer("10");
    }
    view { <p class="a">{out}</p> }
  }
  actor actor_b {
    state t: text = "b";
    state out: text = "";
    action run_outer() { set out = outer(t); }
    action run_leaf() { set out = leaf(t); }
    action pad() {
      set out = outer("1") + outer("2") + outer("3") + outer("4") + outer("5")
        + outer("6") + outer("7") + outer("8") + outer("9") + outer("10")
        + leaf("1") + leaf("2") + leaf("3") + leaf("4") + leaf("5")
        + leaf("6") + leaf("7") + leaf("8") + leaf("9") + leaf("10");
    }
    view { <p class="b">{out}</p> }
  }
}"#;
    let mut one_step = CompilerLimits::default();
    one_step.set("function_steps", 1usize).unwrap();
    let out = one_step.run(|| compile(source, &policy)).unwrap();

    super::run_browser_observed(
        instrument(out),
        r#"
const a = fnStepTest.actors.get('actor_a');
const b = fnStepTest.actors.get('actor_b');
// actor_a shares outer and inlines bridge + leaf -> 1 shared call, succeeds at function_steps=1.
await fnStepTest.dispatch(a, 'run_outer', []);
expect(!a.actions.run_outer.error && !a.actions.run_outer.failure, 'actor_a run_outer must succeed at function_steps=1');
expect(a.config.state.out.value === '[outer-body-prefix:[b:[leaf-body-content:a::a::a]]:suffix]', 'actor_a run_outer output');

// actor_b shares outer and leaf (inlining bridge) -> outer reaches shared leaf (2 calls), must reject.
await fnStepTest.dispatch(b, 'run_outer', []);
const bOuterCode = b.actions.run_outer.failure?.code || b.actions.run_outer.error;
expect(bOuterCode === 'VALUE_REJECTED', 'actor_b run_outer expected VALUE_REJECTED, got ' + JSON.stringify(b.actions.run_outer));

// actor_b direct leaf call uses 1 shared call and starts with a fresh budget.
await fnStepTest.dispatch(b, 'run_leaf', []);
expect(!b.actions.run_leaf.error && !b.actions.run_leaf.failure, 'actor_b run_leaf must succeed at function_steps=1');
expect(b.config.state.out.value === '[leaf-body-content:b::b::b]', 'actor_b direct run_leaf output');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn formatting_wrapper_executes_repeated_unrelated_shared_arg_once() {
    let fmt_policy: Policy = serde_json::from_value(serde_json::json!({
        "schema_version": 3,
        "formatting": { "locale": "en-US", "zones": [] },
        "data": {},
        "capabilities": {},
        "scalars": { "Money": { "kind": "decimal", "precision": 12, "scale": 2 } },
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap();
    let source = r#"app "Formatting wrapper let runtime" {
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
    state pad_out: number = 0;
    action pad() {
      set pad_out = score(1) + score(2) + score(3) + score(4)
        + score(5) + score(6) + score(7) + score(8);
    }
    view { <p class="lbl">{label(score(seed), price)}</p> }
  }
}"#;
    let prog = wodget::parser::parse(source).unwrap();
    let mut one_step = CompilerLimits::default();
    one_step.set("function_steps", 1usize).unwrap();
    let out = one_step.run(|| {
        let checked =
            wodget::check::check_profile(&prog, &fmt_policy, wodget::web::profile::Profile::Uix1)
                .unwrap();
        wodget::web::emit(&checked)
    });
    assert!(out.files["app.js"].contains("const $fn="));
    super::run_browser_observed(
        instrument(out),
        r#"
expect(document.querySelector('p.lbl').textContent === '12.50', 'label(score(seed), price) must succeed at function_steps=1 because score(seed) is bound once via Let');
"#,
    );
}
