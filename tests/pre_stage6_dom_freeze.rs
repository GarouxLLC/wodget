//! C1 regression tests for Pre-Stage 6 DOM Shell Boundary Freeze
//! (Deliverables 3, 4, 5, and 6).
//!
//! Run with:
//!   cargo test --locked --test pre_stage6_dom_freeze

use wodget::{
    check::Policy as WodgetPolicy,
    providers::neutral::{
        abi::Trust,
        fetch_profile::{Execution, Reason, Status, classify_wasm_trusts},
    },
    wasm::{
        DOM_VOCAB_ABI_VERSION, WFRM_ABI_VERSION, WasmEmitOptions, compile_wasm, dom_shell,
        manifest::RuntimeCatalog,
    },
    web::profile::Profile,
};

fn slice_between<'a>(haystack: &'a str, start_marker: &str, end_marker: &str) -> &'a str {
    let start = haystack
        .find(start_marker)
        .unwrap_or_else(|| panic!("missing start marker: {start_marker}"));
    let end = haystack[start..]
        .find(end_marker)
        .unwrap_or_else(|| panic!("missing end marker `{end_marker}` after `{start_marker}`"));
    &haystack[start..start + end]
}

const SIMPLE_APP: &str = r#"
app "PreStage6Probe" {
  layout workspace;

  actor main {
    state count: number = 0;
    action inc() { set count = count + 1; }
    view {
      <section class="panel">
        <p>{count}</p>
        <button on:click={inc()}>Inc</button>
      </section>
    }
  }
}
"#;

const SIMPLE_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "actors": {
    "main": { "reads": [], "uses": [] }
  }
}"#;

#[test]
fn manifest_records_versioned_dom_vocab_and_wfrm_abi_versions() {
    let policy = WodgetPolicy::from_json(SIMPLE_POLICY).expect("parse policy");
    let bundle = compile_wasm(
        SIMPLE_APP,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile wasm");

    assert_eq!(
        bundle.manifest.dom_vocab_abi_version,
        Some(DOM_VOCAB_ABI_VERSION)
    );
    assert_eq!(bundle.manifest.wfrm_abi_version, Some(WFRM_ABI_VERSION));
    assert_eq!(DOM_VOCAB_ABI_VERSION, 1);
    assert_eq!(WFRM_ABI_VERSION, 1);

    let parsed: serde_json::Value =
        serde_json::from_str(&bundle.manifest_json).expect("valid manifest.json");
    assert_eq!(parsed["dom_vocab_abi_version"], 1);
    assert_eq!(parsed["wfrm_abi_version"], 1);

    // Built-in catalog uses single unified actor_wasm_runtime.wasm and updated fetch_broker_wasm.wasm.
    let catalog = RuntimeCatalog::builtin();
    let actor = catalog.actor.as_ref().expect("actor entry");
    let broker = catalog.broker.as_ref().expect("broker entry");
    assert_eq!(actor.filename, "actor_wasm_runtime.wasm");
    assert_eq!(broker.filename, "fetch_broker_wasm.wasm");
    assert_eq!(actor.sha256.len(), 64);
    assert_eq!(broker.sha256.len(), 64);
}

#[test]
fn dom_shell_wires_stateful_wfrm_broker_and_abi_version_checks() {
    let shell = dom_shell::emit_all_unminified();

    // Startup ABI version checks fail closed on mismatch.
    let validate_broker = slice_between(
        &shell,
        "function validateBrokerInstanceExports(ex, cfg = null)",
        "function parseRequiredCapabilities(",
    );
    for required_export in [
        "broker_dom_vocab_abi_version",
        "broker_wfrm_abi_version",
        "broker_wfrm_input_ptr",
        "broker_replay_input_ptr",
        "broker_init_dom_slots",
        "broker_reset_actor_dom",
        "broker_validate_frame",
        "broker_adopt_subtree",
        "broker_hydration_begin",
        "broker_hydration_mark_actor_bound",
        "broker_hydration_confirm",
        "broker_hydration_is_live",
        "broker_hydration_state",
        "broker_admit_replay_entry",
        "broker_evaluate_neutral_response",
        "broker_validate_credentials",
        "broker_admit_host_op",
        "broker_init_host_grants",
        "broker_admit_host_op_cached",
        "broker_init_replay_ops",
        "broker_validate_slot_table",
        "broker_admit_capability_pin",
    ] {
        assert!(
            validate_broker.contains(required_export),
            "validateBrokerInstanceExports must require {required_export}"
        );
    }
    assert!(validate_broker.contains("DOM_VOCAB_ABI_MISMATCH"));
    assert!(validate_broker.contains("WFRM_ABI_MISMATCH"));
    assert!(validate_broker.contains("cfg.dom_vocab_abi_version"));
    assert!(validate_broker.contains("cfg.wfrm_abi_version"));

    // applyFrame validates every WFRM frame via broker_validate_frame BEFORE any DOM mutation.
    let apply_frame = slice_between(
        &shell,
        "function applyFrame(bytes, triggerEvent = null, deferEffects = false, expectedActorIdx = null, isHydrateFrame = false)",
        "function buildCanonicalFetchRequest(",
    );
    assert!(
        apply_frame.contains("vfRes.rc === ERR_DOM_HYDRATION_MISMATCH")
            && apply_frame.contains("isHydrateFrame")
            && apply_frame.contains("new HydrationMismatchError("),
        "applyFrame must narrowly convert ERR_DOM_HYDRATION_MISMATCH (-21) during hydration into HydrationMismatchError"
    );
    let broker_check_pos = apply_frame
        .find("broker_validate_frame")
        .expect("applyFrame must call broker_validate_frame");
    let first_dom_mutation_pos = apply_frame
        .find("document.createElement")
        .expect("applyFrame contains createElement");
    assert!(
        broker_check_pos < first_dom_mutation_pos,
        "applyFrame must call broker_validate_frame BEFORE any DOM mutation"
    );
    assert!(
        shell.contains("broker_wfrm_input_ptr"),
        "dom-shell must write WFRM bytes via broker_wfrm_input_ptr"
    );

    // Declared slot initialization validates via both broker_validate_slot_table (AI-03) and broker_init_dom_slots.
    let init_surfaces = slice_between(
        &shell,
        "function registerBrokerDomSlots(",
        "domSlotsInitialized = true;",
    );
    assert!(init_surfaces.contains("broker_validate_slot_table"));
    assert!(init_surfaces.contains("registerFrameSlots("));
    assert!(shell.contains("return callWasm(brokerEx, 'broker', 'broker_init_dom_slots', bytes)"));
    let declaration = slice_between(
        &shell,
        "function initDeclaredSurfaces()",
        "function clearPureAncestors(",
    );
    assert_eq!(
        declaration
            .matches("registerBrokerDomSlots(declaredSurfaces, declaredActorCount)")
            .count(),
        2
    );
}

#[test]
fn dom_shell_wires_ssr_adopt_hydration_gate_and_replay_admission() {
    let shell = dom_shell::emit_all_unminified();

    // Deliverable 4: SSR adopt runs before ownership binding / hydrate frame application.
    assert!(shell.contains("function serializeAdoptSubtree("));
    assert!(shell.contains("broker_adopt_subtree"));
    assert!(shell.contains("function validateSwapFragmentWithBroker("));
    assert!(shell.contains("function adoptSubtreeBeforeHydrateFrame("));

    let flush_swaps = slice_between(
        &shell,
        "function flushSwaps(markHydrated = true)",
        "function replayPrefixMatches(",
    );
    let validate_pos = flush_swaps
        .find("validateSwapFragmentWithBroker")
        .expect("flushSwaps must validate swap template with broker");
    let swap_pos = flush_swaps
        .find("preHydrateJournal.swapSlot(")
        .expect("flushSwaps calls preHydrateJournal.swapSlot");
    assert!(
        validate_pos < swap_pos,
        "flushSwaps must validate template with broker_adopt_subtree BEFORE swapping into live DOM"
    );

    // Deliverable 5: HydrationGate + broker_admit_replay_entry wired in both per-actor and shared hydration.
    assert!(shell.contains("broker_hydration_begin"));
    assert!(shell.contains("broker_hydration_mark_actor_bound"));
    assert!(shell.contains("broker_hydration_confirm"));
    assert!(shell.contains("broker_hydration_is_live"));
    assert!(shell.contains("broker_admit_replay_entry"));
    assert!(shell.contains("function isHydrationGateBlocked()"));
    assert!(shell.contains("brokerResetActorDom"));

    // Finding 1: stream-swap.mjs gates swaps behind __WODGET_REGISTER_SWAP_ADMITTER__ (never mutating DOM unadmitted).
    let stream_swap = dom_shell::emit_stream_swap_mjs_unminified();
    assert!(stream_swap.contains("__WODGET_REGISTER_SWAP_ADMITTER__"));
    assert!(shell.contains("__WODGET_REGISTER_SWAP_ADMITTER__"));
    assert!(shell.contains("function registerBrokerSwapAdmitter()"));

    // Finding 3: listeners are staged in pendingListeners until HydrationGate === Live.
    assert!(shell.contains("const pendingListeners = new Map();"));
    assert!(shell.contains("function flushPendingListeners()"));
    assert!(shell.contains("function stageOrAttachComposition("));

    // Finding 5: broker-side payload-bound replay admission (no JS collectPlainJsonAtoms or caller data_limit).
    assert!(shell.contains("broker_replay_input_ptr"));
    assert!(shell.contains("broker_init_replay_ops"));
    assert!(!shell.contains("function collectPlainJsonAtoms("));
    assert!(!shell.contains("function brokerCheckDataPlainJson("));
    let admit_effect = slice_between(
        &shell,
        "function brokerAdmitReplayEffect(",
        "function brokerAdmitReplayStoreUpdate(",
    );
    assert!(!admit_effect.contains("collectPlainJsonAtoms"));
    assert!(!admit_effect.contains("rw.atoms("));
    assert!(admit_effect.contains("const replayKind = hostOp.adapter === 'history_watch'"));
    assert!(admit_effect.contains("callBrokerReplay(actorIdx, hw.out())"));
    let admit_store = slice_between(
        &shell,
        "function brokerAdmitReplayStoreUpdate(",
        "function serializeAdoptSubtree(",
    );
    assert!(!admit_store.contains("collectPlainJsonAtoms"));
    assert!(!admit_store.contains("sw.atoms("));

    // Finding 6: unified shared-instance namespace across adopt and validate_frame.
    assert!(shell.contains("function resolveDomBrokerNamespace("));
    assert!(shell.contains("const adoptNs = resolveDomBrokerNamespace(expectedActorIdx);"));

    // PR #35 Finding 1: Per-namespace monotonic synthetic adopt IDs with exhaustion guard
    // and isolated transient swap validation.
    assert!(shell.contains("const SYNTH_ADOPT_ID_MIN = 0x80000000;"));
    assert!(shell.contains("const SYNTH_ADOPT_ID_MAX = 0xffffffff;"));
    assert!(shell.contains("const adoptSynthIdCounters = new Map();"));
    assert!(shell.contains("function allocAdoptSynthId(nsKey)"));
    assert!(shell.contains("function makeTransientSynthIdAllocator()"));
    assert!(shell.contains("synthetic adopt node ID space exhausted"));
    let reset_fn = slice_between(
        &shell,
        "function brokerResetActorDom(actorIdx)",
        "const hostOpNameToId = new Map();",
    );
    assert!(
        reset_fn.contains("resetAdoptSynthIdCounter(actorIdx)"),
        "brokerResetActorDom must reset synthetic adopt ID counter for the reset namespace"
    );
    let swap_fn = slice_between(
        &shell,
        "function validateSwapFragmentWithBroker(slotId, fragment)",
        "function adoptSubtreeBeforeHydrateFrame(",
    );
    assert!(
        swap_fn.contains("makeTransientSynthIdAllocator()"),
        "validateSwapFragmentWithBroker must isolate transient swap synthetic IDs"
    );

    // Finding 8: descendant cleanup tracking + cached broker host-grant admission.
    assert!(shell.contains("const nodeChildren = new Map();"));
    assert!(shell.contains("const nodeListeners = new Map();"));
    assert!(shell.contains("broker_init_host_grants"));
    assert!(shell.contains("broker_admit_host_op_cached"));

    // Legacy non-per-actor hydration shell wraps flushSwaps(!confirmReplay) in try/catch to close HydrationGate cleanly.
    let legacy_hydrate_shell = dom_shell::emit_for_with_options(
        dom_shell::DomShellFeatures {
            has_hydration: true,
            has_per_actor_isolation: false,
            ..dom_shell::DomShellFeatures::default()
        },
        false,
    );
    let legacy_hydrate_fn = slice_between(
        &legacy_hydrate_shell,
        "async function hydrateSsr()",
        "const consumed = confirmReplay ? [] : null;",
    );
    assert!(
        legacy_hydrate_fn
            .contains("try {\n      flushSwaps(!confirmReplay);\n    } catch (swapErr) {")
            && legacy_hydrate_fn.contains("brokerEx.broker_hydration_confirm(0)")
            && legacy_hydrate_fn.contains("mountCsrFallback(domPrefix, savedFocus);"),
        "legacy hydrateSsr must wrap flushSwaps in try/catch with HydrationGate teardown and CSR fallback"
    );
}

#[test]
fn dom_shell_drops_js_neutral_fallback_and_wires_verified_fm06_fm07_fm08_ai02_exports() {
    let shell = dom_shell::emit_all_unminified();

    // Deliverable 6: No duplicate JS evaluateNeutralResponse fallback.
    let eval_fn = slice_between(
        &shell,
        "async function evaluateNeutralResponse(",
        "function evaluateNeutralStreamStart(",
    );
    assert!(
        eval_fn.contains("broker_evaluate_neutral_response"),
        "evaluateNeutralResponse must delegate to broker_evaluate_neutral_response"
    );
    assert!(
        eval_fn.contains("WASM_BROKER_REQUIRED"),
        "evaluateNeutralResponse must fail closed when broker export is missing"
    );
    assert!(
        !eval_fn.contains("for (const r of rules)"),
        "duplicate JS neutral rule matching loop must be deleted"
    );

    // FM-07 credentials validation wired with value-oblivious byte mask, post-Issue injection, and stats increment.
    assert!(shell.contains("function brokerValidateCredentials("));
    assert!(shell.contains("broker_validate_credentials"));
    assert!(shell.contains("function redactCredentialValueMask("));
    assert!(shell.contains("stats.brokerValidatedCredentials += 1;"));

    // FM-08 capability pin admission wired into both preload and run paths with stats increment.
    assert!(shell.contains("function brokerAdmitCapabilityPin("));
    assert!(shell.contains("broker_admit_capability_pin"));
    assert!(shell.contains("stats.brokerAdmittedCapPins += 1;"));

    // AI-02 host-op admission wired into dom-shell.
    assert!(shell.contains("function brokerAdmitHostOp("));
    assert!(shell.contains("broker_admit_host_op"));
}

#[test]
fn trusted_host_remains_ineligible_distinct_from_opaque_sync_host_adapters() {
    // Opaque OP_SYNC_HOST adapters (like document_editor) are fetch-free host views, NOT trusted_host JS capabilities.
    let host_view_only = classify_wasm_trusts(
        Execution::WasmEmbed,
        vec![Trust::ConfinedWasm],
        vec![Some("document_editor")],
        false,
    )
    .expect("classify wasm embed");
    assert_eq!(host_view_only.status, Status::ApplicableConditional);
    assert!(host_view_only.reasons.is_empty());

    // Any trusted_host JS capability remains explicitly ineligible (`trusted_provider`).
    let with_trusted_js = classify_wasm_trusts(
        Execution::WasmEmbed,
        vec![Trust::ConfinedWasm, Trust::TrustedHost],
        vec![Some("document_editor")],
        false,
    )
    .expect("classify wasm embed with trusted_host");
    assert_eq!(with_trusted_js.status, Status::Ineligible);
    assert!(with_trusted_js.reasons.contains(&Reason::TrustedProvider));
}
