use super::super::{DomShellFeatures, emit_for, emit_for_unminified};

#[test]
fn receipt_follows_delivery_and_precedes_dispatch() {
    let source = super::super::legacy::MOUNT_HYDRATE_MID;
    let delivery = source.find("res.rc !== 0").unwrap();
    let consumed = source
        .find("consumed.push(")
        .expect("missing delivery evidence");
    let hydrated = source.find("applyFrame(hydrateRes.out").unwrap();
    let confirm = source.find("confirmReplay(").expect("missing receipt");
    let dispatch = source.find("dispatchEffects(deferredEffects").unwrap();
    assert!(delivery < consumed && consumed < hydrated && hydrated < confirm && confirm < dispatch);
}

#[test]
fn per_actor_receipt_follows_delivery_and_precedes_dispatch() {
    let source = super::MOUNT_HYDRATE_PER_ACTOR;
    let store_delivery = source
        .find("hydration store_update failed")
        .expect("missing store_update delivery check");
    let store_consumed = source[store_delivery..]
        .find("consumed.push(")
        .map(|off| store_delivery + off)
        .expect("missing store_update delivery evidence");
    let effect_delivery = source
        .find("hydration replay delivery failed")
        .expect("missing effect delivery check");
    let effect_consumed = source[effect_delivery..]
        .find("consumed.push(")
        .map(|off| effect_delivery + off)
        .expect("missing effect delivery evidence");
    let hydrated = source
        .find("applyFrameForActor(r, hydrateRes.out")
        .expect("missing per-actor hydrate frame");
    let confirm = source
        .find("confirmReplay(receipt)")
        .expect("missing per-actor receipt confirmation");
    let dispatch = source
        .find("dispatchEffects(batch, null)")
        .expect("missing per-actor deferred dispatch");
    assert!(store_delivery < store_consumed && store_consumed < effect_delivery);
    assert!(
        effect_delivery < effect_consumed
            && effect_consumed < hydrated
            && hydrated < confirm
            && confirm < dispatch
    );
}

#[test]
fn confirm_replay_rejects_non_hydration_paths() {
    let tail = super::MOUNT_HYDRATE_TAIL;
    assert!(
        !tail.contains("hostEnv.confirmReplay"),
        "hydration paths must use the mount-entry captured confirmReplay, never re-read hostEnv.confirmReplay"
    );
    assert!(tail.contains("if (confirmReplay) throw new Error('SSR context rejected');"));
    assert!(tail.contains("if (confirmReplay) throw new Error('SSR hydration unavailable');"));
    assert!(tail.contains("throw new Error('SSR document required');"));
}

#[test]
fn f1_mount_entry_captures_validates_and_rejects_non_ssr_before_load() {
    for per_actor in [false, true] {
        let non_ssr = DomShellFeatures {
            has_hydration: false,
            has_per_actor_isolation: per_actor,
            has_wasm_caps: true,
            ..DomShellFeatures::default()
        };
        let src = emit_for_unminified(non_ssr);
        let min_src = emit_for(non_ssr);

        let raw_capture = src
            .find("const rawConfirmReplay = hostEnv ? hostEnv.confirmReplay : undefined;")
            .expect("missing mount-entry confirmReplay capture");
        let type_err = src
            .find("throw new TypeError('SSR confirmReplay must be a function');")
            .expect("missing malformed confirmReplay TypeError");
        let non_ssr_reject = src
            .find("if (confirmReplay) throw new Error('SSR hydration unavailable');")
            .expect("missing immediate non-SSR confirmReplay rejection");
        let load_config = src.find("await loadConfig(").expect("missing loadConfig");
        let mount_csr = src.find("mountCsrFresh();").expect("missing mountCsrFresh");
        assert!(
            raw_capture < type_err
                && type_err < non_ssr_reject
                && non_ssr_reject < load_config
                && load_config < mount_csr,
            "non-SSR shell (per_actor={per_actor}) must capture, validate, and fail closed before loadConfig/WASM/CSR"
        );
        assert!(
            src.matches("hostEnv.confirmReplay").count() == 1,
            "hostEnv.confirmReplay must be read exactly once at mount entry"
        );
        assert!(
            min_src.contains("SSR confirmReplay must be a function")
                && min_src.contains("SSR hydration unavailable"),
            "minified non-SSR shell must retain F1 error messages"
        );
    }

    for per_actor in [false, true] {
        let ssr = DomShellFeatures {
            has_hydration: true,
            has_per_actor_isolation: per_actor,
            has_wasm_caps: true,
            ..DomShellFeatures::default()
        };
        let src = emit_for_unminified(ssr);
        let min_src = emit_for(ssr);
        assert_eq!(
            src.matches("hostEnv.confirmReplay").count(),
            1,
            "SSR shell (per_actor={per_actor}) must read hostEnv.confirmReplay exactly once at mount entry"
        );
        let missing_ssr_early = src
            .find("if (confirmReplay && !(rootEl.dataset && rootEl.dataset.wodgetSsr === 'true'))")
            .expect("missing early SSR markup check");
        let load_config = src.find("await loadConfig(").expect("missing loadConfig");
        assert!(
            missing_ssr_early < load_config,
            "SSR shell must reject missing data-wodget-ssr before loadConfig/WASM/providers"
        );
        assert!(
            src.contains("if (!confirmReplay) await preloadWasmCapabilities();"),
            "SSR shell must defer WASM capability preloading until after confirmReplay approval"
        );
        assert!(
            min_src.contains("SSR document required")
                && min_src.contains("SSR context rejected")
                && min_src.contains("SSR replay not confirmed"),
            "minified SSR shell must preserve F1 rejection messages"
        );
    }
}

#[test]
fn f2_strict_hydration_hold_defers_activations_gates_ingress_and_cleans_up() {
    let features = DomShellFeatures::all();
    let src = emit_for_unminified(features);
    let min_src = emit_for(features);

    for required in [
        "let strictHydrationHold = false;",
        "const MAX_PENDING_STRICT_EVENTS = 256;",
        "const MAX_PENDING_STRICT_BYTES = 65536;",
        "const deferredHostViewSyncs = [];",
        "const pendingStrictEvents = [];",
        "const shellDomAbort = new AbortController();",
        "const strictHydrateCommentSwaps = [];",
        "function measureStrictEventBytes(item)",
        "function queueStrictEvent(item, prepend = false)",
        "function assertStrictQueueWithinBounds()",
        "function ingestPreHydrateJournalIntoStrictQueue()",
        "function discardStrictHydrationHold()",
        "function flushDeferredHostViews()",
        "function flushPendingStrictEvents(savedFocus = undefined)",
        "function removeAllDomListeners(nodeMap, listenerMap)",
        "function clearNodeShellProps(nodeMap)",
        "if (stats.disposed || strictHydrationHold) return false;",
        "if (stats.disposed || strictHydrationHold) return;",
        "queueStrictEvent({ kind: 'dom_activation', run: applyDialog });",
        "queueStrictEvent({ kind: 'dom_activation', run: applyPopover });",
        "queueStrictEvent({ kind: 'dom_activation', run: applyFocus });",
        "deferredHostViewSyncs.push([hid, hop, hlid, harg, hActor >= 0 ? hActor : expectedActorIdx]);",
        "if (confirmReplay) strictHydrationHold = true;",
        "flushSwaps(!confirmReplay);",
        "hydratedCount !== actorSlots.length",
        "try { shellDomAbort.abort(); } catch {}",
        "removeAllDomListeners(slot.nodes, slot.listeners);",
        "removeAllDomListeners(nodes, listeners);",
        "try { preHydrateJournal.clearRoot(rootEl); } catch {}",
        "STRICT_HYDRATION_QUEUE_OVERFLOW",
    ] {
        assert!(
            src.contains(required),
            "F2 strict hydration guard missing `{required}`"
        );
    }

    let legacy_ssr_src = emit_for_unminified(DomShellFeatures {
        has_hydration: true,
        has_per_actor_isolation: false,
        ..DomShellFeatures::default()
    });
    assert!(
        legacy_ssr_src.contains("const pending = deferredEffects.length + hydrateEffects.length;"),
        "legacy SSR shell must compute receipt.pending across deferred + hydrate effects"
    );

    assert!(
        min_src.contains("SSR replay not confirmed")
            && min_src.contains("strict_hydration_queue_overflow"),
        "minified shell must retain F2 strict hydration error codes"
    );
}

#[test]
fn f5_strict_replay_validation_and_o1_deferred_cancellation_lookup() {
    let features = DomShellFeatures::all();
    let src = emit_for_unminified(features);
    let min_src = emit_for(features);

    let legacy_ssr_src = emit_for_unminified(DomShellFeatures {
        has_hydration: true,
        has_per_actor_isolation: false,
        ..DomShellFeatures::default()
    });
    // F5 / Finding 4 strict Option A + Option B single-scan replay validation guards
    for required in [
        "const STRICT_EFFECT_KEYS = new Set(",
        "const STRICT_STORE_UPDATE_KEYS = new Set(",
        "const STRICT_ENVELOPE_KEYS = new Set(",
        "const CANONICAL_ACTOR_TAG_RE = /^a(0|[1-9]\\d*)$/;",
        "function indexReplayScripts(domPrefix, isPerActorMode, actorCount = 0)",
        "function isPlainReplayObject(v)",
        "function isValidU32(v)",
        "function isValidPosU32(v)",
        "function validateStrictReplayEffectEntry(entry, expectedActorIdx = null)",
        "function validateStrictReplayStoreUpdate(su, actorIdx)",
        "unexpected per-actor replay envelope",
        "duplicate per-actor replay envelope",
        "unsupported per-actor replay schema_version",
        "per-actor replay actor_name mismatch",
        "non-contiguous relay_batch",
        "inconsistent tx_id within relay_batch",
        "non-canonical per-actor replay tag",
        "unknown replay tag",
        "out-of-range per-actor replay script",
        "unexpected non-per-actor replay script",
    ] {
        assert!(
            src.contains(required),
            "F5 strict replay validation missing `{required}`"
        );
    }
    assert!(
        legacy_ssr_src.contains("strict replay batch must be a JSON array"),
        "legacy SSR shell must enforce strict replay JSON array validation"
    );

    // O(1) deferred cancellation lookup in core.rs and hydrate.rs (no backward linear scan)
    assert!(
        src.contains("const pendingNonRelayById = new Map();")
            && src.contains("const queuedSlot = pendingNonRelayById.get(ef.id);")
            && src.contains("const deferredTimers = new Map();")
            && src
                .contains("activeEffects.delete(ef.localId) || deferredTimers.delete(ef.localId)")
            && legacy_ssr_src
                .contains("!activeEffects.delete(ef.id) && !deferredTimers.delete(ef.id)"),
        "O(1) Map-indexed deferred cancellation lookup must replace linear scans"
    );
    assert!(
        !src.contains(
            "for (let i = pendingNonRelayEffects.length - 1; i >= pendingNonRelayHead; i--)"
        ),
        "linear backward scan over pendingNonRelayEffects must be removed"
    );
    assert!(
        min_src.contains("duplicate per-actor replay envelope")
            && min_src.contains("non-contiguous relay_batch"),
        "minified shell must preserve F5 diagnostic errors"
    );
}

#[test]
fn strict_hydration_drains_prehydrate_journal_after_preload_and_before_flush_listeners() {
    for (label, source) in [
        ("per-actor", super::MOUNT_HYDRATE_PER_ACTOR),
        ("shared", super::super::legacy::MOUNT_HYDRATE_MID),
    ] {
        let confirm = source
            .find("confirmReplay(receipt)")
            .expect("confirmReplay");
        let preload = source
            .find("await preloadWasmCapabilities();")
            .expect("preloadWasmCapabilities");
        let ingest = source
            .find("ingestPreHydrateJournalIntoStrictQueue();")
            .expect("ingestPreHydrateJournalIntoStrictQueue");
        let flush_listeners = source
            .find("flushPendingListeners();")
            .expect("flushPendingListeners");
        assert!(
            confirm < preload && preload < ingest && ingest < flush_listeners,
            "{label}: expected confirmReplay < preloadWasmCapabilities < ingestPreHydrateJournalIntoStrictQueue < flushPendingListeners"
        );
    }
}
