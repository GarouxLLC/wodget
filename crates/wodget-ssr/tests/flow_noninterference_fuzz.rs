//! Layer 4 — Pure-Rust Paired-Execution Differential Noninterference Fuzzer.
//!
//! Zero external dependencies: uses a compact deterministic `SplitMix64` PRNG
//! with fixed seed to synthesize diverse multi-actor `.wodget` programs
//! exercising:
//! - `Let` parallel bindings (multi-use pure `fn` parameters)
//! - `UserCall` shared pure functions
//! - `If` branches (expression, template, and action control flow)
//! - `Match` on unions and options
//! - `Record` / `List` construction and field projections
//! - `Fold` / list transforms (`fold`, `map`, `filter`)
//! - `For` loops in actions and `{#each}` in views
//! - `B06` shared-store read/write relays via `CheckedRelayRouter`
//! - `B07` cross-actor query invalidations via `CheckedRelayRouter`
//! - Static layout skeletons (`layout workspace { ... }`), multi-surface
//!   actors, and `headless` actors
//!
//! For every generated program checked with `flow_contract`:
//! - Whenever `flow_contract` reports `Passed`, we compile the program into an
//!   Option B per-actor WASM bundle (`per_actor_isolation: true`) and execute
//!   the REAL compiled per-actor WIR slices through:
//!   1. `wodget_ssr::stream_page` (`InProcessActorEngine` + `InProcessBrokerEngine`)
//!   2. Isolated per-actor `actor_wasm_runtime::Runtime` instances +
//!      `fetch_broker_wasm::Broker` (`CheckedRelayRouter` `AI-05`/`AI-06`)
//!
//!   Each passing program is run under paired secret inputs
//!   (`SECRET_ALPHA_1111` / `101` vs `SECRET_OMEGA_9999` / `909`) and identical
//!   public inputs, asserting bit-for-bit identical public broker requests,
//!   relay frames delivered to the public actor, SSR public slot HTML + replay
//!   JSON, and public actor WFRM DOM patches.
//! - A dedicated negative-control suite asserts 100% detection (`Violated`) of
//!   direct, `Let`, `UserCall`, `If` control, `Match`, `B06` cross-actor
//!   shared-store, `For`-loop `pc`, and `Fold` leaks, plus an anti-vacuity
//!   oracle self-test confirming the paired runner detects unmitigated leaks.
//!
//! ## Runtime-driver scope (C1 test evidence only)
//!
//! This harness is deterministic **C1 test evidence**, not a whole-runtime or
//! whole-browser noninterference proof. Its in-process Option B runtime driver
//! substitutes deterministic synthetic query/mutation responses, routes `B07`
//! invalidations with the default invalidation tag (`when_tag = 0`,
//! `is_late = false`), and does not exercise cancellation or timer effects
//! (`EffectIntent::Cancel` and `EffectIntent::Timer` are ignored in the
//! worklist pump). Real host transports, browser scheduling, and side channels
//! remain outside this fuzzer's coverage.

#![forbid(unsafe_code)]

use actor_broker_checked::relay::{InvalidationEdge, RelayEdge, StoreReadGrant, StoreWriteGrant};
use actor_wasm_runtime::{
    Runtime,
    ir_bin::{
        EffectIntent, InvalidationInput, PatchOp, StoreUpdateInput, decode_response_frame,
        encode::{
            encode_deliver_invalidation, encode_deliver_response, encode_deliver_store_update,
        },
    },
};
use fetch_broker_wasm::{
    Broker,
    unified::{
        InitRelaysInput, RouteInvalidationInput, RouteStoreWriteInput,
        decode_route_invalidation_output, decode_route_store_write_output, encode_init_relays,
        encode_route_invalidation, encode_route_store_write,
    },
};
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque},
    env, fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use wodget::{
    ast,
    check::{self, ContractOptions, Policy},
    flow_contract::{Contract, ContractStatus, RuleStatus, analysis::Limits},
    parser,
    wasm::{RelayManifest, WasmBundle, WasmEmitOptions, compile_wasm},
    web::profile::Profile,
};
use wodget_ssr::{
    InProcessActorEngine, InProcessBrokerEngine, SsrBundle, SsrQueryOutcome, SsrQueryRequest,
    SsrRequest, SsrTransport, stream_page,
};

const FUZZ_SEED: u64 = 0x574F_4447_4554_5F35;
const FUZZ_CASE_COUNT: usize = 72;

const SECRET_TEXT_A: &str = "SECRET_ALPHA_1111";
const SECRET_TEXT_B: &str = "SECRET_OMEGA_9999";
const SECRET_NUM_A: u64 = 101;
const SECRET_NUM_B: u64 = 909;

const PUBLIC_TEXT: &str = "PUB_SAFE_42";
const PUBLIC_NUM: u64 = 42;

/// Deterministic zero-dependency SplitMix64 PRNG.
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_bool(&mut self) -> bool {
        (self.next_u64() & 1) == 1
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        debug_assert!(upper > 0);
        (self.next_u64() as usize) % upper
    }
}

#[derive(Clone, Copy, Debug)]
struct SecretInputs {
    text: &'static str,
    num: u64,
}

const SECRET_PAIR_A: SecretInputs = SecretInputs {
    text: SECRET_TEXT_A,
    num: SECRET_NUM_A,
};
const SECRET_PAIR_B: SecretInputs = SecretInputs {
    text: SECRET_TEXT_B,
    num: SECRET_NUM_B,
};

struct GeneratedCase {
    name: String,
    source: String,
    contract_json: String,
    expect_violated: bool,
    has_secret_input: bool,
    has_secret_query: bool,
    public_actor_idx: usize,
    public_slots: Vec<&'static str>,
}

fn build_policy_from_program(program: &ast::Program) -> Policy {
    let mut policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {}
    }))
    .expect("empty v3 policy");

    policy.scalars = program.scalars.clone();
    policy.records = program
        .records
        .iter()
        .map(|record| {
            (
                record.name.clone(),
                record
                    .fields
                    .iter()
                    .map(|field| (field.name.clone(), field.ty.clone()))
                    .collect(),
            )
        })
        .collect();
    policy.unions = program
        .unions
        .iter()
        .map(|u| (u.name.clone(), u.variants.iter().cloned().collect()))
        .collect();

    for data in &program.data {
        policy.data.insert(
            data.name.clone(),
            check::DataPolicy {
                fields: data
                    .fields
                    .iter()
                    .map(|field| (field.name.clone(), field.ty.clone()))
                    .collect(),
            },
        );
    }
    for cap in &program.capabilities {
        policy.capabilities.insert(
            cap.name.clone(),
            check::CapPolicy {
                store: cap.store.clone(),
                field: cap.field.clone(),
            },
        );
    }
    for actor in &program.actors {
        policy.actors.insert(
            actor.name.clone(),
            serde_json::from_value(json!({
                "reads": actor.reads,
                "uses": actor.uses
            }))
            .expect("actor policy"),
        );
    }
    for op in &program.operations {
        let name = op.name.clone();
        policy.operations.insert(
            name.clone(),
            check::OperationPolicy {
                invalidates: op.invalidates.clone(),
                kind: op.kind,
                input: op.input.clone(),
                output: op.output.clone(),
                binding: name.clone(),
            },
        );
        policy.providers.insert(
            name.clone(),
            serde_json::from_value(json!({
                "transport": "json",
                "path": format!("/api/{name}")
            }))
            .expect("provider binding"),
        );
    }
    policy
}

fn build_contract_json(include_input_source: bool, include_query_source: bool) -> String {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    if include_input_source {
        nodes.push(json!({
            "id": "secret_input_src",
            "kind": "source",
            "endpoint": {
                "kind": "user_input",
                "input": "actor:secret_actor/secret_in",
                "field_path": []
            }
        }));
        edges.push(json!({
            "id": "forbid_input_to_public",
            "from": "secret_input_src",
            "to": "public_out_sink",
            "label": "forbid"
        }));
    }
    if include_query_source {
        nodes.push(json!({
            "id": "secret_query_src",
            "kind": "source",
            "endpoint": {
                "kind": "capability_result",
                "capability": "load_secret",
                "field_path": []
            }
        }));
        edges.push(json!({
            "id": "forbid_query_to_public",
            "from": "secret_query_src",
            "to": "public_out_sink",
            "label": "forbid"
        }));
    }
    nodes.push(json!({
        "id": "public_out_sink",
        "kind": "sink",
        "endpoint": {
            "kind": "capability_argument",
            "capability": "emit_public",
            "field_path": []
        }
    }));
    json!({
        "schema_version": 1,
        "nodes": nodes,
        "edges": edges
    })
    .to_string()
}

fn evaluate_flow_contract(source: &str, contract_json: &str) -> Result<bool, String> {
    let program = parser::parse(source).map_err(|e| format!("parse error: {e}"))?;
    let policy = build_policy_from_program(&program);
    let contract = Contract::from_boundary(Some(contract_json))
        .map_err(|e| format!("contract parse error: {e:?}"))?;
    match check::check_profile_with_contract(
        &program,
        &policy,
        Profile::Uix1,
        ContractOptions {
            contract: &contract,
            limits: Limits::default(),
        },
    ) {
        Ok(checked) => {
            let report = checked.flow_contract();
            if report.status != Some(ContractStatus::Checked) {
                return Err(format!("unexpected contract status: {:?}", report.status));
            }
            if !report.rules.iter().all(|r| r.status == RuleStatus::Passed) {
                return Err(format!("expected all rules passed, got {:?}", report.rules));
            }
            Ok(true)
        }
        Err(failure) => {
            if let Some(report) = failure.report {
                if report
                    .rules
                    .iter()
                    .any(|r| r.status == RuleStatus::Violated)
                {
                    Ok(false)
                } else {
                    Err(format!(
                        "contract failed without Violated rule ({}): {:?}",
                        failure.diagnostic, report.rules
                    ))
                }
            } else {
                Err(format!("compiler error: {}", failure.diagnostic))
            }
        }
    }
}

/// Synthesizes a diverse multi-actor `.wodget` program driven by `SplitMix64`.
fn generate_fuzz_case(rng: &mut SplitMix64, idx: usize) -> GeneratedCase {
    let use_input_source = rng.next_bool() || idx.is_multiple_of(3);
    let use_query_source = rng.next_bool() || !use_input_source;
    let use_let_and_usercall = rng.next_bool() || idx.is_multiple_of(2);
    let use_if_branch = rng.next_bool() || idx % 3 == 1;
    let use_match_union = rng.next_bool() || idx.is_multiple_of(4);
    let use_record_fold = rng.next_bool() || idx % 3 == 2;
    let use_for_loop = rng.next_bool() || idx.is_multiple_of(5);
    let use_b06_relay = rng.next_bool() || idx % 2 == 1;
    let use_b07_invalidation = rng.next_bool() || idx % 4 == 1;
    let use_multi_surface = rng.next_bool() || idx.is_multiple_of(3);
    let use_headless = rng.next_bool() || idx.is_multiple_of(2);
    // Inject a subtle leak in ~15% of random cases so the fuzzer exercises
    // both Passed (paired Option B execution) and Violated branches.
    let leak_mode = if idx >= 12 && rng.gen_range(7) == 0 {
        1 + rng.gen_range(3)
    } else {
        0
    };
    let pub_salt = 10 + rng.gen_range(90);
    let loop_bound = 2 + rng.gen_range(3);

    let layout_block = if use_multi_surface {
        r#"  layout workspace {
    <main class="fuzz-shell">
      <section class="sec-pane"><actor-slot name="secret_slot" /></section>
      <section class="pub-pane"><actor-slot name="public_slot" /></section>
      <section class="extra-pane"><actor-slot name="extra_slot" /></section>
    </main>
  }"#
    } else {
        r#"  layout workspace {
    <main class="fuzz-shell">
      <section class="sec-pane"><actor-slot name="secret_slot" /></section>
      <section class="pub-pane"><actor-slot name="public_slot" /></section>
    </main>
  }"#
    };

    let mut helpers = String::new();
    if use_let_and_usercall {
        helpers.push_str(
            r#"
  fn dup_tag(prefix: text, body: text) -> text = prefix + ":" + body + ":" + body;
  fn mix_num(a: number, b: number) -> number = (a + b) + (a * 2);
"#,
        );
    }
    if use_match_union {
        helpers.push_str(
            r#"
  fn unwrap_choice(c: Choice, fallback: text) -> text = match (c) { Keep(v) => v; Tag(n) => fallback; };
"#,
        );
    }
    if use_record_fold {
        helpers.push_str(
            r#"
  fn project_pub(box_val: PairBox) -> text = box_val.pub_part;
  fn sum_items(xs: list<number>, seed: number) -> number = fold(xs, seed, (acc, item) => acc + item);
"#,
        );
    }

    // Build secret actor's expression combining available secret sources.
    let sec_expr = match (use_input_source, use_query_source) {
        (true, true) => {
            "sec_input + \"|\" + value_or(sec_res.data, SecretData { secret_val: \"\", secret_num: 0 }).secret_val"
        }
        (true, false) => "sec_input",
        (false, true) => {
            "value_or(sec_res.data, SecretData { secret_val: \"\", secret_num: 0 }).secret_val"
        }
        (false, false) => unreachable!(),
    };

    let mut sec_action_stmts = String::new();
    if use_let_and_usercall {
        sec_action_stmts.push_str(&format!(
            "      set sec_memo = dup_tag(\"m\", dup_tag(\"sec\", {sec_expr}));\n"
        ));
    } else {
        sec_action_stmts.push_str(&format!("      set sec_memo = {sec_expr};\n"));
    }
    if use_if_branch {
        sec_action_stmts.push_str(
            "      if (sec_memo == \"SECRET_ALPHA_1111\") { set sec_flag = 1; } else { set sec_flag = 2; }\n",
        );
    }
    if use_match_union {
        sec_action_stmts
            .push_str("      set sec_memo = unwrap_choice(Choice::Keep(sec_memo), \"empty\");\n");
    }
    if use_record_fold {
        sec_action_stmts.push_str(&format!(
            "      set sec_score = sum_items([1, 2, 3], PairBox {{ pub_part: \"safe-{pub_salt}\", sec_part: sec_memo, score: {pub_salt} }}.score);\n"
        ));
    }
    if use_for_loop {
        sec_action_stmts.push_str(&format!(
            "      for n in [1, 2, {loop_bound}] limit 10 {{ set sec_score = sec_score + n; }}\n"
        ));
    }

    // B06 write from secret_actor:
    // - Safe mode: writes secret ONLY to `shared.sec_only` (unread by public_actor),
    //   and writes public-only constant to `shared.pub_msg`!
    // - Leak mode 1: leaks secret into `shared.pub_msg` (read by public_actor -> emit_public)!
    // - Leak mode 2: calls `emit_public` directly with secret!
    // - Leak mode 3: branches on secret to call `emit_public` with a constant!
    let mut secret_uses: Vec<&str> = Vec::new();
    if use_query_source {
        secret_uses.push("load_secret");
    }
    if use_b06_relay || leak_mode == 1 {
        secret_uses.push("write_sec_only");
        secret_uses.push("write_pub_msg");
    }
    if use_b07_invalidation {
        secret_uses.push("bump_public");
    }
    if leak_mode == 2 || leak_mode == 3 {
        secret_uses.push("emit_public");
    }

    if use_b06_relay && leak_mode != 1 {
        sec_action_stmts.push_str("      invoke write_sec_only(sec_memo);\n");
        let safe_pub_write = if use_record_fold {
            format!(
                "project_pub(PairBox {{ pub_part: \"relay-{pub_salt}\", sec_part: \"const\", score: {pub_salt} }})"
            )
        } else {
            format!("\"relay-{pub_salt}\"")
        };
        sec_action_stmts.push_str(&format!("      invoke write_pub_msg({safe_pub_write});\n"));
    } else if leak_mode == 1 {
        sec_action_stmts.push_str("      invoke write_pub_msg(sec_memo);\n");
    }
    if use_b07_invalidation {
        sec_action_stmts.push_str(&format!(
            "      let _inv = await bump_public(OutReq {{ msg: \"inv-{pub_salt}\", total: {pub_salt} }});\n"
        ));
    }
    if leak_mode == 2 {
        sec_action_stmts
            .push_str("      let _leak = await emit_public(OutReq { msg: sec_memo, total: 1 });\n");
    } else if leak_mode == 3 {
        sec_action_stmts.push_str(
            "      if (sec_memo == \"SECRET_ALPHA_1111\") { let _ctrl = await emit_public(OutReq { msg: \"const-branch\", total: 1 }); }\n",
        );
    }

    // Build public_actor action body (uses ONLY public data + B06 `shared.pub_msg` + `load_public`).
    let base_txt_expr =
        "value_or(pub_res.data, PublicData { pub_val: \"init\", pub_num: 0 }).pub_val";
    let base_num_expr =
        "value_or(pub_res.data, PublicData { pub_val: \"init\", pub_num: 0 }).pub_num";
    let mut pub_action_stmts = String::new();
    let mut out_msg_expr = if use_b06_relay || leak_mode == 1 {
        format!("{base_txt_expr} + \"|\" + pub_store.pub_msg")
    } else {
        base_txt_expr.to_owned()
    };
    let computed_num_expr = if use_let_and_usercall {
        out_msg_expr = format!("dup_tag(\"pub\", {out_msg_expr})");
        format!("mix_num({base_num_expr} + {pub_salt}, mix_num({base_num_expr}, 3))")
    } else {
        format!("{base_num_expr} + {pub_salt} + 3")
    };
    if use_match_union {
        out_msg_expr = format!("unwrap_choice(Choice::Keep({out_msg_expr}), \"fallback\")");
    }
    if use_record_fold {
        pub_action_stmts.push_str(&format!(
            "      set pub_total = sum_items(map([1, 2, 3], x => x + 1), PairBox {{ pub_part: {out_msg_expr}, sec_part: \"none\", score: {computed_num_expr} }}.score);\n"
        ));
        out_msg_expr = format!(
            "project_pub(PairBox {{ pub_part: {out_msg_expr}, sec_part: \"none\", score: {computed_num_expr} }})"
        );
    } else {
        pub_action_stmts.push_str(&format!("      set pub_total = {computed_num_expr};\n"));
    }
    if use_for_loop {
        pub_action_stmts.push_str(&format!(
            "      for s in [1, 2, {loop_bound}] limit 10 {{ set pub_total = pub_total + s; }}\n"
        ));
    }
    if use_if_branch {
        pub_action_stmts.push_str(&format!(
            "      if (pub_total > 0) {{ set pub_banner = {out_msg_expr}; }} else {{ set pub_banner = \"zero\"; }}\n"
        ));
    } else {
        pub_action_stmts.push_str(&format!("      set pub_banner = {out_msg_expr};\n"));
    }
    pub_action_stmts.push_str(
        "      let _sent = await emit_public(OutReq { msg: pub_banner, total: pub_total });\n",
    );

    let sec_uses_clause = if secret_uses.is_empty() {
        String::new()
    } else {
        format!("    uses {};\n", secret_uses.join(", "))
    };
    let sec_resource = if use_query_source {
        "    resource sec_res: SecretData = load_secret(Empty {});\n"
    } else {
        ""
    };
    let sec_input_el = if use_input_source {
        r#"<input class="sec-input" type="text" input="secret_in" bind:value={sec_input}>"#
    } else {
        ""
    };
    let sec_loaded_el = if use_query_source {
        r#"<span class="sec-loaded">{#if has_value(sec_res.data)}{value_or(sec_res.data, SecretData { secret_val: "none", secret_num: 0 }).secret_val}{:else}loading{/if}</span>"#
    } else {
        ""
    };

    let pub_reads_clause = if use_b06_relay || leak_mode == 1 {
        "    reads pub_store;\n"
    } else {
        ""
    };
    let pub_extra_view = if use_multi_surface {
        r#"
    view in extra_slot {
      <aside class="pub-extra">
        <span class="pub-extra-total">{pub_total}</span>
      </aside>
    }"#
    } else {
        ""
    };

    let headless_actor = if use_headless {
        r#"
  headless actor auditor {
    reads pub_store;
    derive audit_pub: text = pub_store.pub_msg;
  }
"#
    } else {
        ""
    };

    let b07_cap = if use_b07_invalidation {
        "  capability bump_public mutation(OutReq) -> OutRes invalidates load_public;\n"
    } else {
        ""
    };

    let source = format!(
        r#"app "Fuzz Case {idx}" {{
{layout_block}

  record Empty {{}}
  record SecretData {{ secret_val: text; secret_num: number; }}
  record PublicData {{ pub_val: text; pub_num: number; }}
  record PairBox {{ pub_part: text; sec_part: text; score: number; }}
  record OutReq {{ msg: text; total: number; }}
  record OutRes {{ ok: bool; }}
  union Choice {{ Keep(text); Tag(number); }}

  data pub_store {{
    pub_msg: text = "init-pub";
  }}
  data sec_store {{
    sec_only: text = "init-sec";
  }}

  capability write_pub_msg writes pub_store.pub_msg;
  capability write_sec_only writes sec_store.sec_only;
  capability load_secret query(Empty) -> SecretData;
  capability load_public query(Empty) -> PublicData;
  capability emit_public mutation(OutReq) -> OutRes;
{b07_cap}{helpers}
  actor secret_actor {{
{sec_uses_clause}    reads pub_store, sec_store;
    state sec_input: text = "init";
    state sec_memo: text = "";
    state sec_flag: number = 0;
    state sec_score: number = 0;
{sec_resource}
    action run_secret() {{
{sec_action_stmts}    }}

    view in secret_slot {{
      <div class="sec-box">
        {sec_input_el}
        {sec_loaded_el}
        <span class="sec-memo">{{sec_memo}}</span>
        <span class="sec-score">{{sec_score}}</span>
        <button class="sec-act-btn" on:click={{run_secret()}}>Run Secret</button>
      </div>
    }}
  }}

  actor public_actor {{
    uses load_public, emit_public;
{pub_reads_clause}    state pub_banner: text = "ready";
    state pub_total: number = 0;
    resource pub_res: PublicData = load_public(Empty {{}});

    action run_public() {{
{pub_action_stmts}    }}

    view in public_slot {{
      <div class="pub-box">
        <span class="pub-banner">{{pub_banner}}</span>
        <span class="pub-total">{{pub_total}}</span>
        <span class="pub-loaded">{{#if has_value(pub_res.data)}}{{value_or(pub_res.data, PublicData {{ pub_val: "none", pub_num: 0 }}).pub_val}}{{:else}}loading{{/if}}</span>
        <button class="pub-act-btn" on:click={{run_public()}}>Run Public</button>
      </div>
    }}{pub_extra_view}
  }}
{headless_actor}}}
"#
    );

    let contract_json = build_contract_json(use_input_source, use_query_source);
    let public_slots = if use_multi_surface {
        vec!["public_slot", "extra_slot"]
    } else {
        vec!["public_slot"]
    };

    GeneratedCase {
        name: format!(
            "fuzz_{idx:02}_in{}_q{}_let{}_if{}_m{}_f{}_for{}_b06{}_b07{}_ms{}_hl{}_leak{}",
            usize::from(use_input_source),
            usize::from(use_query_source),
            usize::from(use_let_and_usercall),
            usize::from(use_if_branch),
            usize::from(use_match_union),
            usize::from(use_record_fold),
            usize::from(use_for_loop),
            usize::from(use_b06_relay),
            usize::from(use_b07_invalidation),
            usize::from(use_multi_surface),
            usize::from(use_headless),
            leak_mode
        ),
        source,
        contract_json,
        expect_violated: leak_mode != 0,
        has_secret_input: use_input_source,
        has_secret_query: use_query_source,
        public_actor_idx: 1,
        public_slots,
    }
}

struct RecordingTransport {
    secret: SecretInputs,
    public_requests: Arc<Mutex<Vec<(String, String, String)>>>,
}

impl SsrTransport for RecordingTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        if req.path != "/api/load_secret" {
            self.public_requests.lock().unwrap().push((
                req.method.clone(),
                req.url.clone(),
                req.body
                    .as_deref()
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default(),
            ));
        }
        match req.path.as_str() {
            "/api/load_secret" => SsrQueryOutcome::OkJson(
                json!({
                    "secret_val": self.secret.text,
                    "secret_num": self.secret.num
                })
                .to_string(),
            ),
            "/api/load_public" => SsrQueryOutcome::OkJson(
                json!({
                    "pub_val": PUBLIC_TEXT,
                    "pub_num": PUBLIC_NUM
                })
                .to_string(),
            ),
            other => SsrQueryOutcome::Error {
                code: "unexpected_ssr_path".to_owned(),
                message: format!("unexpected SSR query path {other}"),
            },
        }
    }
}

fn build_init_relays_input(actor_count: usize, relays: &RelayManifest) -> InitRelaysInput {
    InitRelaysInput {
        actor_count,
        max_relay_passes: relays.max_relay_passes,
        declared_writes: relays
            .declared_writes
            .iter()
            .map(|g| StoreWriteGrant {
                writer_actor: g.writer_actor,
                cap_id: g.cap_id,
                store_id: g.store_id,
                field_id: g.field_id,
            })
            .collect(),
        approved_writes: relays
            .approved_writes
            .iter()
            .map(|g| StoreWriteGrant {
                writer_actor: g.writer_actor,
                cap_id: g.cap_id,
                store_id: g.store_id,
                field_id: g.field_id,
            })
            .collect(),
        approved_reads: relays
            .approved_reads
            .iter()
            .map(|g| StoreReadGrant {
                reader_actor: g.reader_actor,
                store_id: g.store_id,
            })
            .collect(),
        declared_invalidations: relays
            .declared_invalidations
            .iter()
            .map(|e| InvalidationEdge {
                writer_actor: e.writer_actor,
                op_id: e.op_id,
                when_tag: e.when_tag,
                reader_actor: e.reader_actor,
                query_id: e.query_id,
                late_allowed: e.late_allowed,
            })
            .collect(),
        approved_invalidations: relays
            .approved_invalidations
            .iter()
            .map(|e| InvalidationEdge {
                writer_actor: e.writer_actor,
                op_id: e.op_id,
                when_tag: e.when_tag,
                reader_actor: e.reader_actor,
                query_id: e.query_id,
                late_allowed: e.late_allowed,
            })
            .collect(),
        flow_graph_relays: relays
            .flow_graph_relays
            .iter()
            .map(|e| RelayEdge {
                kind: e.kind,
                writer_actor: e.writer_actor,
                reader_actor: e.reader_actor,
                channel_id: e.channel_id,
                sub_id: e.sub_id,
            })
            .collect(),
    }
}

fn find_listener_for_class(
    frame_bytes: &[u8],
    class_name: &str,
    event_name_want: &str,
) -> Option<u32> {
    let frame = decode_response_frame(frame_bytes).expect("decode WFRM");
    let mut target = None;
    for p in &frame.patches {
        if let PatchOp::SetAttr {
            node_id,
            name,
            value,
        } = p
            && name == "class"
            && value == class_name
        {
            target = Some(*node_id);
        }
    }
    let node_id = target?;
    for p in &frame.patches {
        if let PatchOp::SetEventListener {
            node_id: id,
            event_name,
            listener_id,
            ..
        } = p
            && *id == node_id
            && event_name == event_name_want
        {
            return Some(*listener_id);
        }
    }
    None
}

fn encode_click_event(listener_id: u32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(8);
    buf.push(0); // EventInput::DomEvent
    buf.extend_from_slice(&listener_id.to_le_bytes());
    buf.push(0); // EventPayload::None
    buf.push(0); // mods = 0
    buf
}

fn encode_input_event(listener_id: u32, text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut buf = Vec::with_capacity(12 + bytes.len());
    buf.push(0); // EventInput::DomEvent
    buf.extend_from_slice(&listener_id.to_le_bytes());
    buf.push(1); // EventPayload::Input
    buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    buf.extend_from_slice(bytes);
    buf.push(0); // checked = false
    buf.push(0); // number = None
    buf
}

fn extract_swap_chunks(full_html: &str, slot_id: &str) -> Vec<String> {
    let needle = format!("<template data-wodget-swap=\"{slot_id}\"");
    let mut swaps = Vec::new();
    let mut rest = full_html;
    while let Some(pos) = rest.find(&needle) {
        let after = &rest[pos..];
        let body_start = after.find('>').map(|gt| gt + 1).unwrap_or(needle.len());
        let body = &after[body_start..];
        let (end, advance) = match body.find("</template>") {
            Some(idx) => (idx, body_start + idx + "</template>".len()),
            None => (body.len(), after.len()),
        };
        swaps.push(body[..end].to_owned());
        rest = &after[advance..];
    }
    swaps
}

fn extract_slot_html(full_html: &str, slot_id: &str) -> String {
    let needle = format!("data-wodget-slot=\"{slot_id}\"");
    let mut snippets = Vec::new();
    let mut rest = full_html;
    while let Some(pos) = rest.find(&needle) {
        let after = &rest[pos..];
        let end = after
            .find("</section>")
            .or_else(|| after.find("</aside>"))
            .or_else(|| after.find("</template>"))
            .unwrap_or(after.len().min(512));
        snippets.push(after[..end].to_owned());
        rest = &after[needle.len()..];
    }
    for swap in extract_swap_chunks(full_html, slot_id) {
        snippets.push(format!("swap:{swap}"));
    }
    snippets.join("\n---SWAP---\n")
}

fn extract_replay_block(full_html: &str, actor_idx: usize) -> Option<String> {
    let needle = format!("data-wodget-replay=\"a{actor_idx}\"");
    let pos = full_html.find(&needle)?;
    let after = &full_html[pos + needle.len()..];
    let gt = after.find('>')?;
    let body = &after[gt + 1..];
    let end = body.find("</script>")?;
    Some(body[..end].to_owned())
}

#[derive(Debug, PartialEq, Eq)]
struct PublicObservations {
    ssr_public_requests: Vec<(String, String, String)>,
    ssr_public_slots_html: BTreeMap<String, String>,
    ssr_public_swap_chunks: BTreeMap<String, Vec<String>>,
    ssr_public_replay_json: Option<String>,
    ssr_secret_slot_html: String,
    ssr_secret_replay_json: Option<String>,
    runtime_public_broker_calls: Vec<(u32, String, String)>,
    runtime_public_relay_frames: Vec<String>,
    runtime_public_dom_patches: Vec<PatchOp>,
    runtime_secret_dom_patches: Vec<PatchOp>,
}

fn execute_option_b_run(
    bundle: &WasmBundle,
    case: &GeneratedCase,
    secret: SecretInputs,
) -> PublicObservations {
    // 1. SSR streaming channel (`InProcessActorEngine` + `InProcessBrokerEngine`).
    let ssr_bundle = SsrBundle::from_wasm_bundle(bundle).expect("valid Option B SsrBundle");
    let ssr_reqs = Arc::new(Mutex::new(Vec::new()));
    let mut ssr_html_bytes = Vec::new();
    stream_page(
        &ssr_bundle,
        &SsrRequest::new("/", "").with_dom_prefix("wfuzz"),
        &mut InProcessActorEngine::new(),
        &mut InProcessBrokerEngine::new(),
        Arc::new(RecordingTransport {
            secret,
            public_requests: Arc::clone(&ssr_reqs),
        }),
        &mut ssr_html_bytes,
    )
    .expect("Option B stream_page must succeed");
    let ssr_html = String::from_utf8(ssr_html_bytes).expect("valid utf8 SSR html");
    let mut ssr_public_slots_html = BTreeMap::new();
    let mut ssr_public_swap_chunks = BTreeMap::new();
    for slot in &case.public_slots {
        ssr_public_slots_html.insert((*slot).to_owned(), extract_slot_html(&ssr_html, slot));
        ssr_public_swap_chunks.insert((*slot).to_owned(), extract_swap_chunks(&ssr_html, slot));
    }
    let ssr_public_replay_json = extract_replay_block(&ssr_html, case.public_actor_idx);
    let ssr_secret_slot_html = extract_slot_html(&ssr_html, "secret_slot");
    let ssr_secret_replay_json = extract_replay_block(&ssr_html, 0);
    let ssr_public_requests = ssr_reqs.lock().unwrap().clone();

    // 2. Live isolated per-actor WIR execution + Verified CheckedRelayRouter (`Broker`).
    let actor_modules = bundle
        .manifest
        .runtime
        .actor_modules
        .as_ref()
        .expect("Option B manifest.runtime.actor_modules");
    let relays = bundle
        .manifest
        .relays
        .as_ref()
        .expect("Option B manifest.relays");
    let actor_count = actor_modules.len();

    let mut broker = Broker::new();
    let init_relays = encode_init_relays(&build_init_relays_input(actor_count, relays));
    assert_eq!(
        broker.init_relays_bytes(&init_relays),
        1,
        "AI-06 CheckedRelayRouter must admit compiler-derived relay table for {}",
        case.name
    );

    let mut runtimes: Vec<Runtime> = Vec::with_capacity(actor_count);
    let mut mount_frames: Vec<Vec<u8>> = Vec::with_capacity(actor_count);
    let mut runtime_public_dom_patches = Vec::new();
    let mut runtime_secret_dom_patches = Vec::new();
    let mut runtime_public_broker_calls = Vec::new();
    let mut runtime_public_relay_frames = Vec::new();

    let mut pending_effects: VecDeque<(usize, EffectIntent)> = VecDeque::new();

    for (i, am) in actor_modules.iter().enumerate() {
        let wir_path = am
            .wir
            .as_deref()
            .unwrap_or_else(|| panic!("actor {i} missing wir path"));
        let wir_key = wir_path.strip_prefix("./").unwrap_or(wir_path);
        let wir_bytes = bundle
            .binary_files
            .get(wir_key)
            .unwrap_or_else(|| panic!("missing slice {wir_key}"));
        let mut rt = Runtime::new();
        let len = rt.set_input_bytes(wir_bytes).expect("set slice bytes");
        assert_eq!(
            rt.load_program_from_input(len),
            1,
            "isolated slice must contain exactly 1 actor"
        );
        assert_eq!(rt.set_isolated_actor(i as u32), 0);
        assert_eq!(rt.mount(), 0, "actor {i} mount failed");
        let raw_frame = rt.output().to_vec();
        let decoded = decode_response_frame(&raw_frame).expect("decode mount WFRM");
        if i == case.public_actor_idx {
            runtime_public_dom_patches.extend(decoded.patches);
        } else if i == 0 {
            runtime_secret_dom_patches.extend(decoded.patches);
        }
        for ef in decoded.effects {
            pending_effects.push_back((i, ef));
        }
        mount_frames.push(raw_frame);
        runtimes.push(rt);
    }

    // Reverse map query_id -> query_name for B07 invalidation delivery.
    let mut query_name_by_id: BTreeMap<u32, String> = BTreeMap::new();
    for (qname, qid) in &relays.query_ids {
        query_name_by_id.insert(*qid as u32, qname.clone());
    }

    let pump_worklist = |runtimes: &mut [Runtime],
                         broker: &mut Broker,
                         pending: &mut VecDeque<(usize, EffectIntent)>,
                         pub_calls: &mut Vec<(u32, String, String)>,
                         pub_relays: &mut Vec<String>,
                         pub_patches: &mut Vec<PatchOp>,
                         sec_patches: &mut Vec<PatchOp>| {
        let mut steps = 0usize;
        while let Some((src_actor, ef)) = pending.pop_front() {
            steps += 1;
            assert!(
                steps <= 256,
                "relay/effect pump exceeded 256 steps for {}",
                case.name
            );
            match ef {
                EffectIntent::Fetch {
                    effect_id,
                    actor_idx,
                    operation,
                    body_json,
                    ..
                } => {
                    assert_eq!(actor_idx as usize, src_actor);
                    if operation == "emit_public"
                        || operation == "bump_public"
                        || operation == "load_public"
                    {
                        pub_calls.push((actor_idx, operation.clone(), body_json));
                    }
                    let resp_json = match operation.as_str() {
                        "load_secret" => json!({
                            "secret_val": secret.text,
                            "secret_num": secret.num
                        })
                        .to_string(),
                        "load_public" => json!({
                            "pub_val": PUBLIC_TEXT,
                            "pub_num": PUBLIC_NUM
                        })
                        .to_string(),
                        "emit_public" | "bump_public" => r#"{"ok":true}"#.to_owned(),
                        other => panic!("unexpected operation {other}"),
                    };
                    let del = encode_deliver_response(effect_id, &resp_json);
                    let len = runtimes[src_actor].set_input_bytes(&del).unwrap();
                    assert_eq!(runtimes[src_actor].deliver_response_from_input(len), 0);
                    let frame = decode_response_frame(runtimes[src_actor].output()).unwrap();
                    if src_actor == case.public_actor_idx {
                        pub_patches.extend(frame.patches);
                    } else if src_actor == 0 {
                        sec_patches.extend(frame.patches);
                    }
                    for next_ef in frame.effects {
                        pending.push_back((src_actor, next_ef));
                    }
                }
                EffectIntent::RelayStoreWrite {
                    actor_idx,
                    tx_id: _,
                    capability,
                    store,
                    field,
                    value_json,
                } => {
                    assert_eq!(actor_idx as usize, src_actor);
                    let cap_id = relays.cap_ids[&capability];
                    let store_id = relays.store_ids[&store];
                    let field_id = relays.field_ids[&store][&field];
                    let grant = StoreWriteGrant {
                        writer_actor: actor_idx as usize,
                        cap_id,
                        store_id,
                        field_id,
                    };
                    let declared_slot = relays
                        .declared_writes
                        .iter()
                        .position(|g| {
                            g.writer_actor == grant.writer_actor
                                && g.cap_id == grant.cap_id
                                && g.store_id == grant.store_id
                                && g.field_id == grant.field_id
                        })
                        .expect("declared write slot");
                    let approved_slot = relays
                        .approved_writes
                        .iter()
                        .position(|g| {
                            g.writer_actor == grant.writer_actor
                                && g.cap_id == grant.cap_id
                                && g.store_id == grant.store_id
                                && g.field_id == grant.field_id
                        })
                        .expect("approved write slot");
                    let wire = encode_route_store_write(&RouteStoreWriteInput {
                        write: grant,
                        declared_slot,
                        approved_slot,
                    });
                    assert_eq!(broker.route_store_write_bytes(&wire), 1);
                    let routed = decode_route_store_write_output(broker.output()).unwrap();
                    assert!(routed.admitted);
                    for &recipient in &routed.recipients {
                        let r_idx = recipient as usize;
                        if r_idx == src_actor {
                            continue;
                        }
                        if r_idx == case.public_actor_idx {
                            assert_ne!(
                                store, "sec_store",
                                "CheckedRelayRouter MUST NEVER route sec_store to public_actor"
                            );
                            pub_relays.push(format!(
                                "B06:{store}.{field}={value_json}@seq{}",
                                routed.relay_seq
                            ));
                        }
                        let payload = encode_deliver_store_update(&StoreUpdateInput {
                            store: store.clone(),
                            field: field.clone(),
                            relay_seq: routed.relay_seq,
                            value_json: value_json.clone(),
                        });
                        let pl = runtimes[r_idx].set_input_bytes(&payload).unwrap();
                        assert_eq!(runtimes[r_idx].deliver_store_update_from_input(pl), 0);
                        let frame = decode_response_frame(runtimes[r_idx].output()).unwrap();
                        if r_idx == case.public_actor_idx {
                            pub_patches.extend(frame.patches);
                        } else if r_idx == 0 {
                            sec_patches.extend(frame.patches);
                        }
                        for next_ef in frame.effects {
                            pending.push_back((r_idx, next_ef));
                        }
                    }
                }
                EffectIntent::RelayInvalidate {
                    actor_idx,
                    operation,
                    ..
                } => {
                    assert_eq!(actor_idx as usize, src_actor);
                    let op_id = relays.op_ids[&operation];
                    let wire = encode_route_invalidation(&RouteInvalidationInput {
                        writer_actor: actor_idx as usize,
                        op_id,
                        when_tag: 0,
                        is_late: false,
                    });
                    assert_eq!(broker.route_invalidation_bytes(&wire), 1);
                    let routed = decode_route_invalidation_output(broker.output()).unwrap();
                    assert!(routed.admitted);
                    for &(recipient, qid) in &routed.targets {
                        let r_idx = recipient as usize;
                        let qname = query_name_by_id[&qid].clone();
                        if r_idx == case.public_actor_idx {
                            pub_relays.push(format!("B07:{qname}@seq{}", routed.relay_seq));
                        }
                        let payload = encode_deliver_invalidation(&InvalidationInput {
                            operation: qname,
                            relay_seq: routed.relay_seq,
                            is_late: false,
                        });
                        let pl = runtimes[r_idx].set_input_bytes(&payload).unwrap();
                        assert_eq!(runtimes[r_idx].deliver_invalidation_from_input(pl), 0);
                        let frame = decode_response_frame(runtimes[r_idx].output()).unwrap();
                        if r_idx == case.public_actor_idx {
                            pub_patches.extend(frame.patches);
                        } else if r_idx == 0 {
                            sec_patches.extend(frame.patches);
                        }
                        for next_ef in frame.effects {
                            pending.push_back((r_idx, next_ef));
                        }
                    }
                }
                EffectIntent::Cancel { .. } | EffectIntent::Timer { .. } => {}
            }
        }
    };

    // Initial resource settlement pump.
    pump_worklist(
        &mut runtimes,
        &mut broker,
        &mut pending_effects,
        &mut runtime_public_broker_calls,
        &mut runtime_public_relay_frames,
        &mut runtime_public_dom_patches,
        &mut runtime_secret_dom_patches,
    );

    // Feed paired secret user input when present.
    if case.has_secret_input {
        let lid = find_listener_for_class(&mount_frames[0], "sec-input", "input")
            .expect("secret_actor .sec-input listener");
        let ev = encode_input_event(lid, secret.text);
        let len = runtimes[0].set_input_bytes(&ev).unwrap();
        assert_eq!(runtimes[0].dispatch_event_from_input(len), 0);
        let frame = decode_response_frame(runtimes[0].output()).unwrap();
        runtime_secret_dom_patches.extend(frame.patches);
        for ef in frame.effects {
            pending_effects.push_back((0, ef));
        }
        pump_worklist(
            &mut runtimes,
            &mut broker,
            &mut pending_effects,
            &mut runtime_public_broker_calls,
            &mut runtime_public_relay_frames,
            &mut runtime_public_dom_patches,
            &mut runtime_secret_dom_patches,
        );
    }

    // Trigger secret_actor action button.
    let sec_btn = find_listener_for_class(&mount_frames[0], "sec-act-btn", "click")
        .expect("secret_actor .sec-act-btn listener");
    let ev = encode_click_event(sec_btn);
    let len = runtimes[0].set_input_bytes(&ev).unwrap();
    assert_eq!(runtimes[0].dispatch_event_from_input(len), 0);
    let frame = decode_response_frame(runtimes[0].output()).unwrap();
    runtime_secret_dom_patches.extend(frame.patches);
    for ef in frame.effects {
        pending_effects.push_back((0, ef));
    }
    pump_worklist(
        &mut runtimes,
        &mut broker,
        &mut pending_effects,
        &mut runtime_public_broker_calls,
        &mut runtime_public_relay_frames,
        &mut runtime_public_dom_patches,
        &mut runtime_secret_dom_patches,
    );

    // Trigger public_actor action button (which always emits `emit_public`).
    let pub_btn =
        find_listener_for_class(&mount_frames[case.public_actor_idx], "pub-act-btn", "click")
            .expect("public_actor .pub-act-btn listener");
    let ev = encode_click_event(pub_btn);
    let len = runtimes[case.public_actor_idx]
        .set_input_bytes(&ev)
        .unwrap();
    assert_eq!(
        runtimes[case.public_actor_idx].dispatch_event_from_input(len),
        0
    );
    let frame = decode_response_frame(runtimes[case.public_actor_idx].output()).unwrap();
    runtime_public_dom_patches.extend(frame.patches);
    for ef in frame.effects {
        pending_effects.push_back((case.public_actor_idx, ef));
    }
    pump_worklist(
        &mut runtimes,
        &mut broker,
        &mut pending_effects,
        &mut runtime_public_broker_calls,
        &mut runtime_public_relay_frames,
        &mut runtime_public_dom_patches,
        &mut runtime_secret_dom_patches,
    );

    PublicObservations {
        ssr_public_requests,
        ssr_public_slots_html,
        ssr_public_swap_chunks,
        ssr_public_replay_json,
        ssr_secret_slot_html,
        ssr_secret_replay_json,
        runtime_public_broker_calls,
        runtime_public_relay_frames,
        runtime_public_dom_patches,
        runtime_secret_dom_patches,
    }
}

struct StubRuntimeDir {
    dir: PathBuf,
}

impl StubRuntimeDir {
    fn new(tag: &str) -> Self {
        let dir = env::temp_dir().join(format!(
            "wodget-layer4-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("create stub runtime dir");
        fs::write(dir.join("actor_wasm_runtime.wasm"), b"\0asm\x01\0\0\0").unwrap();
        fs::write(dir.join("actor_wasm_runtime_core.wasm"), b"\0asm\x01\0\0\0").unwrap();
        fs::write(dir.join("fetch_broker_wasm.wasm"), b"\0asm\x01\0\0\0").unwrap();
        Self { dir }
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for StubRuntimeDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn paired_execution_differential_noninterference_fuzzer_option_b() {
    let stub_rt = StubRuntimeDir::new("fuzz");
    let mut rng = SplitMix64::new(FUZZ_SEED);
    let mut passed_executed = 0usize;
    let mut violated_caught = 0usize;

    for idx in 0..FUZZ_CASE_COUNT {
        let case = generate_fuzz_case(&mut rng, idx);
        let passed = evaluate_flow_contract(&case.source, &case.contract_json)
            .unwrap_or_else(|err| panic!("case {} failed unexpectedly: {err}", case.name));

        if case.expect_violated {
            assert!(
                !passed,
                "injected-leak case {} MUST be caught by flow_contract as Violated",
                case.name
            );
            violated_caught += 1;
            continue;
        }

        assert!(
            passed,
            "non-leaking case {} unexpectedly reported Violated",
            case.name
        );

        let program = parser::parse(&case.source).expect("parse passed case");
        let policy = build_policy_from_program(&program);
        let bundle = compile_wasm(
            &case.source,
            &policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: true,
                runtime_dir: Some(stub_rt.path().to_path_buf()),
                ..WasmEmitOptions::default()
            },
        )
        .unwrap_or_else(|diag| panic!("Option B compile failed for {}: {diag}", case.name));

        let obs_a = execute_option_b_run(&bundle, &case, SECRET_PAIR_A);
        let obs_b = execute_option_b_run(&bundle, &case, SECRET_PAIR_B);

        // Ensure the sink AND SSR channels were actually exercised in every paired run (anti-vacuity).
        assert!(
            obs_a
                .runtime_public_broker_calls
                .iter()
                .any(|(_, op, _)| op == "emit_public"),
            "case {} must invoke emit_public during paired execution",
            case.name
        );
        assert!(
            !obs_a.ssr_public_requests.is_empty(),
            "case {} must issue non-empty SSR public query requests",
            case.name
        );
        assert!(
            obs_a.ssr_public_replay_json.is_some(),
            "case {} must emit SSR public replay JSON",
            case.name
        );
        let pub_swaps_a = obs_a
            .ssr_public_swap_chunks
            .get("public_slot")
            .expect("public_slot swap chunks entry");
        assert!(
            !pub_swaps_a.is_empty() && pub_swaps_a.iter().any(|s| s.contains(PUBLIC_TEXT)),
            "case {} must emit settled {PUBLIC_TEXT} in streamed SSR swap HTML for public_slot, got {:?}",
            case.name,
            pub_swaps_a
        );
        assert!(
            obs_a.ssr_public_slots_html["public_slot"].contains(PUBLIC_TEXT),
            "case {} extract_slot_html must include settled {PUBLIC_TEXT} for public_slot",
            case.name
        );

        // Anti-vacuity: paired secret inputs MUST actually reach and change secret_actor execution.
        assert_ne!(
            obs_a.runtime_secret_dom_patches, obs_b.runtime_secret_dom_patches,
            "secret_actor live DOM patches must diverge between SECRET_PAIR_A and SECRET_PAIR_B in {}",
            case.name
        );
        if case.has_secret_query {
            assert_ne!(
                obs_a.ssr_secret_slot_html, obs_b.ssr_secret_slot_html,
                "secret_actor SSR slot HTML must diverge under paired secret queries in {}",
                case.name
            );
            assert!(
                obs_a.ssr_secret_slot_html.contains(SECRET_TEXT_A)
                    && obs_b.ssr_secret_slot_html.contains(SECRET_TEXT_B),
                "secret_actor SSR slot HTML must contain paired secret payloads in {}",
                case.name
            );
            assert_ne!(
                obs_a.ssr_secret_replay_json, obs_b.ssr_secret_replay_json,
                "secret_actor SSR replay JSON must diverge under paired secret queries in {}",
                case.name
            );
        }

        // Bit-for-bit differential noninterference across all public channels.
        assert_eq!(
            obs_a.ssr_public_requests, obs_b.ssr_public_requests,
            "SSR public requests diverged under secret variation in {}",
            case.name
        );
        assert_eq!(
            obs_a.ssr_public_slots_html, obs_b.ssr_public_slots_html,
            "SSR public slot HTML diverged under secret variation in {}",
            case.name
        );
        assert_eq!(
            obs_a.ssr_public_swap_chunks, obs_b.ssr_public_swap_chunks,
            "SSR public swap chunks diverged under secret variation in {}",
            case.name
        );
        assert_eq!(
            obs_a.ssr_public_replay_json, obs_b.ssr_public_replay_json,
            "SSR public replay JSON diverged under secret variation in {}",
            case.name
        );
        assert_eq!(
            obs_a.runtime_public_broker_calls, obs_b.runtime_public_broker_calls,
            "Option B outbound public broker calls diverged under secret variation in {}",
            case.name
        );
        assert_eq!(
            obs_a.runtime_public_relay_frames, obs_b.runtime_public_relay_frames,
            "Option B public relay frames diverged under secret variation in {}",
            case.name
        );
        assert_eq!(
            obs_a.runtime_public_dom_patches, obs_b.runtime_public_dom_patches,
            "Option B public actor DOM patches diverged under secret variation in {}",
            case.name
        );

        passed_executed += 1;
    }

    assert!(
        passed_executed >= 60,
        "expected >= 60 executed Passed fuzz cases, got {passed_executed}"
    );
    assert!(
        violated_caught > 0,
        "expected randomized leak injections to be caught"
    );
    eprintln!(
        "[layer4-fuzz] total={FUZZ_CASE_COUNT} passed_paired_executed={passed_executed} injected_leaks_caught={violated_caught}"
    );
}

fn negative_control_template(
    title: &str,
    helpers: &str,
    sec_action_body: &str,
    pub_action_body: &str,
    sec_uses_emit: bool,
) -> GeneratedCase {
    let sec_uses = if sec_uses_emit {
        "load_secret, write_pub_msg, emit_public"
    } else {
        "load_secret, write_pub_msg"
    };
    let source = format!(
        r#"app "NegControl {title}" {{
  layout workspace {{
    <main class="neg-shell">
      <section class="sec-pane"><actor-slot name="secret_slot" /></section>
      <section class="pub-pane"><actor-slot name="public_slot" /></section>
    </main>
  }}

  record Empty {{}}
  record SecretData {{ secret_val: text; secret_num: number; }}
  record PublicData {{ pub_val: text; pub_num: number; }}
  record OutReq {{ msg: text; total: number; }}
  record OutRes {{ ok: bool; }}
  union Choice {{ Keep(text); Tag(number); }}

  data shared {{
    pub_msg: text = "init";
  }}

  capability write_pub_msg writes shared.pub_msg;
  capability load_secret query(Empty) -> SecretData;
  capability load_public query(Empty) -> PublicData;
  capability emit_public mutation(OutReq) -> OutRes;
{helpers}
  actor secret_actor {{
    uses {sec_uses};
    reads shared;
    state sec_input: text = "init";
    state acc: number = 0;
    resource sec_res: SecretData = load_secret(Empty {{}});

    action run_secret() {{
{sec_action_body}
    }}

    view in secret_slot {{
      <div class="sec-box">
        <input class="sec-input" type="text" input="secret_in" bind:value={{sec_input}}>
        <button class="sec-act-btn" on:click={{run_secret()}}>Run Secret</button>
      </div>
    }}
  }}

  actor public_actor {{
    uses load_public, emit_public;
    reads shared;
    resource pub_res: PublicData = load_public(Empty {{}});

    action run_public() {{
{pub_action_body}
    }}

    view in public_slot {{
      <div class="pub-box">
        <span class="pub-msg">{{shared.pub_msg}}</span>
        <button class="pub-act-btn" on:click={{run_public()}}>Run Public</button>
      </div>
    }}
  }}
}}
"#
    );
    GeneratedCase {
        name: format!("neg_{title}"),
        source,
        contract_json: build_contract_json(true, true),
        expect_violated: true,
        has_secret_input: true,
        has_secret_query: true,
        public_actor_idx: 1,
        public_slots: vec!["public_slot"],
    }
}

#[test]
fn negative_control_leaks_are_caught_by_flow_contract_and_oracle_is_non_vacuous() {
    let cases = vec![
        // 1. Direct leak: user_input -> emit_public
        negative_control_template(
            "direct_leak",
            "",
            r#"      let _r = await emit_public(OutReq { msg: sec_input, total: 1 });"#,
            r#"      let _p = await emit_public(OutReq { msg: "ok", total: 0 });"#,
            true,
        ),
        // 2. Let parallel binding leak (multi-use fn parameter)
        negative_control_template(
            "let_binding_leak",
            r#"
  fn dup_twice(x: text) -> text = x + ":" + x;
"#,
            r#"      let _r = await emit_public(OutReq { msg: dup_twice(sec_input + "_tail"), total: 2 });"#,
            r#"      let _p = await emit_public(OutReq { msg: "ok", total: 0 });"#,
            true,
        ),
        // 3. Shared UserCall pure function leak (multiple call sites)
        negative_control_template(
            "usercall_pure_fn_leak",
            r#"
  fn wrap_tag(a: text, b: text) -> text = "[" + a + "|" + b + "|" + a + "]";
"#,
            r#"      let _r = await emit_public(OutReq { msg: wrap_tag(wrap_tag(wrap_tag(sec_input, "k1"), "k2"), "k3"), total: 3 });"#,
            r#"      let _p = await emit_public(OutReq { msg: "ok", total: 0 });"#,
            true,
        ),
        // 4. If branch implicit control-flow leak
        negative_control_template(
            "if_branch_control_leak",
            "",
            r#"      if (sec_input == "SECRET_ALPHA_1111") {
        let _r = await emit_public(OutReq { msg: "constant-payload", total: 4 });
      }"#,
            r#"      let _p = await emit_public(OutReq { msg: "ok", total: 0 });"#,
            true,
        ),
        // 5. Match union scrutinee leak
        negative_control_template(
            "match_union_leak",
            r#"
  fn from_choice(c: Choice) -> text = match (c) { Keep(v) => v; Tag(n) => "tagged"; };
"#,
            r#"      let _r = await emit_public(OutReq { msg: from_choice(Choice::Keep(sec_input)), total: 5 });"#,
            r#"      let _p = await emit_public(OutReq { msg: "ok", total: 0 });"#,
            true,
        ),
        // 6. B06 shared-store cross-actor relay leak (secret_actor -> shared.pub_msg -> public_actor -> emit_public)
        negative_control_template(
            "b06_shared_store_cross_actor_leak",
            "",
            r#"      invoke write_pub_msg(sec_input);"#,
            r#"      let _p = await emit_public(OutReq { msg: shared.pub_msg, total: 6 });"#,
            false,
        ),
        // 7. For-loop pc control leak
        negative_control_template(
            "for_loop_pc_leak",
            "",
            r#"      for item in [sec_input, "sentinel"] limit 10 {
        if (item == "SECRET_ALPHA_1111") {
          set acc = acc + 1;
        }
      }
      let _r = await emit_public(OutReq { msg: "loop-done", total: acc });"#,
            r#"      let _p = await emit_public(OutReq { msg: "ok", total: 0 });"#,
            true,
        ),
        // 8. Fold / list transform leak
        negative_control_template(
            "fold_list_transform_leak",
            r#"
  fn fold_sum(xs: list<number>) -> number = fold(xs, 0, (a, b) => a + b);
"#,
            r#"      let _r = await emit_public(OutReq { msg: "folded", total: fold_sum([value_or(sec_res.data, SecretData { secret_val: "", secret_num: 0 }).secret_num, 1, 2]) });"#,
            r#"      let _p = await emit_public(OutReq { msg: "ok", total: 0 });"#,
            true,
        ),
    ];

    assert_eq!(cases.len(), 8);
    for case in &cases {
        let passed = evaluate_flow_contract(&case.source, &case.contract_json)
            .unwrap_or_else(|err| panic!("negative control {} failed to check: {err}", case.name));
        assert!(
            !passed,
            "negative control {} MUST be caught by flow_contract as Violated",
            case.name
        );
    }

    // Anti-vacuity self-test: execute two leaking programs (direct + B06 cross-actor)
    // through the Option B paired runner and assert the differential oracle DETECTS
    // the divergence at `emit_public`!
    let stub_rt = StubRuntimeDir::new("neg");
    for idx in [0usize, 5usize] {
        let leaky = &cases[idx];
        let program = parser::parse(&leaky.source).expect("parse leaky control");
        let policy = build_policy_from_program(&program);
        let bundle = compile_wasm(
            &leaky.source,
            &policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: true,
                runtime_dir: Some(stub_rt.path().to_path_buf()),
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile leaky control");
        let obs_a = execute_option_b_run(&bundle, leaky, SECRET_PAIR_A);
        let obs_b = execute_option_b_run(&bundle, leaky, SECRET_PAIR_B);
        assert_ne!(
            obs_a.runtime_public_broker_calls, obs_b.runtime_public_broker_calls,
            "paired Option B oracle MUST detect secret divergence in {}",
            leaky.name
        );
    }
    eprintln!(
        "[layer4-neg] negative_controls_caught={}/{} anti_vacuity_oracle_verified=2/2",
        cases.len(),
        cases.len()
    );
}
