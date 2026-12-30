//! Focused C1 regression tests for Stage 0 Part 1B DOM shell actor-isolation
//! hardening (`src/backends/wasm/dom_shell/`).
//!
//! Run with:
//!   cargo test --locked --test wasm_actor_isolation

use wodget::{
    check::Policy as WodgetPolicy,
    wasm::{WasmEmitOptions, compile_wasm, dom_shell},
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

fn assert_valid_es_module(label: &str, source: &str) {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse();
    assert!(
        parsed.errors.is_empty(),
        "{label} failed ES module parse: {:?}",
        parsed.errors
    );
}

#[test]
fn dom_shell_actor_isolation_parses_and_minifies_across_feature_matrix() {
    let cases = [
        dom_shell::DomShellFeatures::default(),
        dom_shell::DomShellFeatures::all(),
        dom_shell::DomShellFeatures {
            has_hydration: true,
            ..dom_shell::DomShellFeatures::default()
        },
        dom_shell::DomShellFeatures {
            has_history: true,
            has_clipboard_print: true,
            ..dom_shell::DomShellFeatures::default()
        },
        dom_shell::DomShellFeatures {
            has_hydration: true,
            has_history: true,
            has_clipboard_print: true,
            has_document_editor: true,
            ..dom_shell::DomShellFeatures::default()
        },
    ];

    for features in cases {
        let unminified = dom_shell::emit_for_unminified(features);
        let minified = dom_shell::emit_for(features);
        assert_valid_es_module(&format!("unminified {features:?}"), &unminified);
        assert_valid_es_module(&format!("minified {features:?}"), &minified);
    }
}

#[test]
fn focus_and_scroll_to_require_owning_actor_and_forbid_global_get_element_by_id() {
    let shell = dom_shell::emit_all_unminified();

    let helper_body = slice_between(
        &shell,
        "function findActorElementById(actorIdx, id)",
        "function resolveAssetUrl(symbol)",
    );
    assert!(
        helper_body.contains("const roots = actorRoots.get(actorIdx);"),
        "findActorElementById must scope lookups to actorRoots Set"
    );
    assert!(
        helper_body.contains("if (!roots || roots.size === 0) return null;"),
        "actor-scoped lookup must fail closed when actor owns no roots"
    );
    assert!(
        helper_body.contains(
            "if (fast && isWithinActorRoots(actorIdx, fast) && nodeActorIdx(fast) === actorIdx) return fast;"
        ),
        "fast-path getElementById lookup must verify isWithinActorRoots containment and owning actorIdx"
    );
    assert!(
        helper_body.contains("for (const actorRoot of roots)"),
        "duplicate-id fallback must iterate only the owning actor's root containers"
    );
    assert!(
        helper_body.contains("if (!isActiveActorRoot(actorRoot)) continue;"),
        "duplicate-id fallback must require each root container to be active"
    );
    assert!(
        helper_body.contains("for (const cand of actorRoot.querySelectorAll('[id]'))"),
        "duplicate-id fallback must scan only the owning actor root subtree"
    );
    assert!(
        helper_body.contains("if (cand.id === id && nodeActorIdx(cand) === actorIdx) return cand;"),
        "duplicate-id fallback must compare exact id string and verify nodeActorIdx"
    );
    assert!(
        helper_body.contains(
            "return (el && isWithinActorRoots(actorIdx, el) && nodeActorIdx(el) === actorIdx) ? el : null;"
        ),
        "numeric node-id target resolution must verify isWithinActorRoots containment and nodeActorIdx"
    );

    let run_host_op = slice_between(
        &shell,
        "async function runHostOp(ef, hostOp, triggerEvent = null)",
        "async function runEffect(ef, triggerEvent = null)",
    );
    assert!(
        !run_host_op.contains("document.getElementById("),
        "runHostOp must not perform raw global document.getElementById lookups"
    );

    let focus_section = slice_between(
        run_host_op,
        "if (adapter === 'focus')",
        "if (adapter === 'scroll_to')",
    );
    assert!(
        focus_section.contains("const el = resolveActorTargetElement(ef.actor, t);"),
        "focus adapter must resolve targets through resolveActorTargetElement(ef.actor, t)"
    );
    assert!(
        focus_section.contains("if (el && nodeActorIdx(el) === ef.actor && el.focus)"),
        "focus adapter must fail closed unless nodeActorIdx(el) === ef.actor"
    );

    let scroll_section = slice_between(
        run_host_op,
        "if (adapter === 'scroll_to')",
        "if (adapter === 'history_watch')",
    );
    assert!(
        scroll_section.contains("const el = resolveActorTargetElement(ef.actor, t);"),
        "scroll_to adapter must resolve targets through resolveActorTargetElement(ef.actor, t)"
    );
    assert!(
        scroll_section.contains(
            "const canScroll = Boolean(el && nodeActorIdx(el) === ef.actor && el.scrollIntoView);"
        ),
        "scroll_to adapter must fail closed unless nodeActorIdx(el) === ef.actor"
    );
}

#[test]
fn popover_anchor_and_focus_fallback_are_scoped_to_owning_actor() {
    let shell = dom_shell::emit_all_unminified();

    let pos_popover = slice_between(
        &shell,
        "function positionAnchoredPopover(el)",
        "function dispatchEffects(effects, triggerEvent = null)",
    );
    assert!(
        !pos_popover.contains("document.getElementById("),
        "positionAnchoredPopover must not perform raw global document.getElementById lookups"
    );
    assert!(
        pos_popover.contains("const ownerActor = nodeActorIdx(el);"),
        "positionAnchoredPopover must resolve the popover's owning actor"
    );
    assert!(
        pos_popover.contains("if (ownerActor < 0) return;"),
        "positionAnchoredPopover must fail closed when popover has no owning actor"
    );
    assert!(
        pos_popover.contains("const anchor = findActorElementById(ownerActor, aid);"),
        "positionAnchoredPopover must look up anchor strictly within owning actor subtree"
    );
    assert!(
        pos_popover.contains("if (!anchor || nodeActorIdx(anchor) !== ownerActor) return;"),
        "positionAnchoredPopover must verify anchor belongs to ownerActor"
    );

    let sync_popover = slice_between(&shell, "} else if (op === 11) {", "} else if (op === 12) {");
    assert!(
        !sync_popover.contains("document.getElementById("),
        "SyncPopover focusFallback must not perform raw global document.getElementById lookups"
    );
    assert!(
        sync_popover
            .contains("const fb = findActorElementById(ownerActor, el.dataset.focusFallback);"),
        "SyncPopover focusFallback must resolve fallback strictly within owning actor subtree"
    );
    assert!(
        sync_popover
            .contains("if (fb && nodeActorIdx(fb) === ownerActor && fb.focus) fb.focus({ preventScroll: true });"),
        "SyncPopover focusFallback must verify nodeActorIdx(fb) === ownerActor before focusing"
    );
}

#[test]
fn unmount_and_mount_error_invoke_full_teardown_in_safe_order() {
    let shell = dom_shell::emit_all_unminified();

    // P2-2: Only one window popstate listener is installed (no duplicate onHistoryPopState).
    assert!(
        !shell.contains("onHistoryPopState"),
        "duplicate onHistoryPopState listener must be removed"
    );
    assert_eq!(
        shell.matches("window.addEventListener('popstate'").count(),
        1,
        "emitted dom-shell.mjs must install exactly one window popstate listener"
    );
    assert_eq!(
        shell
            .matches("window.removeEventListener('popstate', onPopState)")
            .count(),
        1,
        "unmount() must remove the single window popstate listener"
    );

    // P2-2: disposeOnMountError reuses the full unmount() teardown helper.
    let dispose_on_err = slice_between(
        &shell,
        "disposeOnMountError = () =>",
        "function deliverJson(id, val)",
    );
    assert!(
        dispose_on_err.contains("unmount()"),
        "disposeOnMountError must reuse the full unmount() teardown helper"
    );

    let unmount_fn = slice_between(&shell, "function unmount() {", "mountCommitted = true;");
    let hv_dispose_pos = unmount_fn
        .find("hv.inst.dispose();")
        .expect("unmount() must dispose hostViews");
    let actor_dispose_pos = unmount_fn
        .find("slot.ex.actor_dispose();")
        .expect("per-actor unmount() must call slot.ex.actor_dispose()");
    let broker_dispose_pos = unmount_fn
        .find("brokerDispose();")
        .expect("unmount() must call brokerDispose()");
    assert!(
        hv_dispose_pos < actor_dispose_pos,
        "unmount() must dispose hostViews BEFORE calling slot.ex.actor_dispose()"
    );
    assert!(
        actor_dispose_pos < broker_dispose_pos,
        "unmount() should dispose actor runtimes cleanly alongside brokerDispose()"
    );
    for required in [
        "try { cancelBrokerEffect(effectId); } catch {}",
        "try { hv.inst.dispose(); } catch {}",
        "if (slot.ex && typeof slot.ex.actor_dispose === 'function') try { slot.ex.actor_dispose(); } catch {}",
        "try { brokerDispose(); } catch {}",
        "try { endFallbackRecovery(); } catch {}",
        "releaseAdapters();",
        "releaseHistoryResources();",
        "releaseHydrationResources();",
        "releaseCapabilityResources();",
        "releaseMountResources();",
    ] {
        assert!(
            unmount_fn.contains(required),
            "per-actor unmount() missing fault-isolated teardown step: {required}"
        );
    }
    let adapters = slice_between(&shell, "function releaseAdapters()", "\n  }");
    assert!(adapters.contains("try { cancelDragSession(); } catch {}"));
    let history = slice_between(&shell, "function releaseHistoryResources()", "\n  }");
    assert!(
        history.contains("try { window.removeEventListener('popstate', onPopState); } catch {}")
    );
    let resources = slice_between(&shell, "function releaseMountResources()", "\n  }");
    for required in [
        "try { c.abort(); } catch {}",
        "try { clearTimeout(t); } catch {}",
        "try { rootEl.replaceChildren(); } catch {}",
        "nodes.clear();",
        "actorRoots.clear();",
        "listeners.clear();",
        "mountedRoots.delete(rootEl);",
    ] {
        assert!(
            resources.contains(required),
            "resource cleanup missing {required}"
        );
    }
    let legacy_shell = dom_shell::emit_for_unminified(dom_shell::DomShellFeatures {
        has_per_actor_isolation: false,
        has_hydration: true,
        has_history: true,
        ..dom_shell::DomShellFeatures::default()
    });
    assert!(
        legacy_shell.contains("if (actorEx && typeof actorEx.actor_dispose === 'function') try { actorEx.actor_dispose(); } catch {}"),
        "legacy unmount() must call actorEx.actor_dispose()"
    );
}

#[test]
fn actor_host_ops_fails_closed_without_permissive_legacy_fallback() {
    let shell = dom_shell::emit_all_unminified();

    assert!(
        !shell.contains("(!Array.isArray(config.actor_host_ops) && !hasExplicitGrants)"),
        "dom-shell.mjs must never fall back to ambient allow-all when actor_host_ops is absent"
    );

    let allowed_fn = slice_between(
        &shell,
        "function actorAllowedHostOps(actorIdx)",
        "function subtreeHasForeignActor(",
    );
    assert!(
        allowed_fn.contains("if (Array.isArray(config.actor_host_ops))"),
        "actorAllowedHostOps must check Array.isArray(config.actor_host_ops)"
    );
    assert_eq!(
        allowed_fn.matches("return [];").count(),
        2,
        "actorAllowedHostOps must return an empty array both for out-of-bounds/invalid actorIdx and missing/non-array actor_host_ops"
    );

    let sync_hv = slice_between(
        &shell,
        "function syncHostView(nodeId, op, lid, argJson, expectedActorIdx = null)",
        "function encodeDomEvent(",
    );
    assert!(
        sync_hv.contains(
            "const authActorIdx = expectedActorIdx !== null ? expectedActorIdx : actorIdx;"
        ),
        "syncHostView must derive authoritative actor index from expectedActorIdx when supplied"
    );
    assert!(
        sync_hv.contains("const opAllowed = brokerAdmitHostOp(authActorIdx, op);"),
        "syncHostView must gate strictly on brokerAdmitHostOp(authActorIdx, op)"
    );

    let run_effect = slice_between(
        &shell,
        "async function runEffect(ef, triggerEvent = null)",
        "function runAmbient()",
    );
    assert!(
        run_effect.contains("const hostOpAllowed = brokerAdmitHostOp(ef.actor, ef.op);"),
        "runEffect must gate strictly on brokerAdmitHostOp(ef.actor, ef.op)"
    );

    let sync_ext = slice_between(
        &shell,
        "function syncExternalLink(el)",
        "const LAZY_ADAPTER_FEATURES = Object.freeze({",
    );
    assert_eq!(
        sync_ext
            .matches("const opAllowed = brokerAdmitHostOp(")
            .count(),
        2,
        "syncExternalLink must fail closed via brokerAdmitHostOp on both click and sync paths"
    );

    let sync_route = slice_between(
        &shell,
        "function syncRouteHref(el)",
        "let activePendingDomSync = null;",
    );
    assert!(
        sync_route.contains("const opAllowed = brokerAdmitHostOp(nodeActorIdx(el), clickOp);"),
        "syncRouteHref click handler must fail closed via brokerAdmitHostOp"
    );
    assert!(
        sync_route.contains("const opAllowed = brokerAdmitHostOp(actorIdx, op);"),
        "syncRouteHref sync path must fail closed via brokerAdmitHostOp"
    );

    let hydrate_fn = slice_between(
        &shell,
        "async function hydrateSsrPerActor()",
        "const hydrateSsr = hydrateSsrPerActor;",
    );
    assert!(
        hydrate_fn.contains("brokerAdmitReplayEffect(r, ef, entry)"),
        "per-actor hydration replay must fail closed via brokerAdmitReplayEffect"
    );
    let legacy_shell = dom_shell::emit_for_unminified(dom_shell::DomShellFeatures {
        has_hydration: true,
        has_history: true,
        has_per_actor_isolation: false,
        ..dom_shell::DomShellFeatures::default()
    });
    let legacy_hydrate_fn = slice_between(
        &legacy_shell,
        "async function hydrateSsr()",
        "function mountCsrFallback(",
    );
    assert!(
        legacy_hydrate_fn
            .contains("const replayHostOpAllowed = brokerAdmitHostOp(ef.actor, ef.op);"),
        "legacy hydration replay history_watch registration must fail closed via brokerAdmitHostOp"
    );
}

#[test]
fn wfrm_patcher_enforces_per_actor_node_ownership() {
    let shell = dom_shell::emit_all_unminified();

    let apply_frame = slice_between(
        &shell,
        "function applyFrame(bytes, triggerEvent = null, deferEffects = false, expectedActorIdx = null, isHydrateFrame = false)",
        "function buildCanonicalFetchRequest(",
    );

    // MountRoot registers actor root and guards against cross-actor / duplicate root collisions.
    let op_mount_root = slice_between(apply_frame, "if (op === 0) {", "} else if (op === 1) {");
    assert!(
        op_mount_root.contains("if (expectedActorIdx !== null && actorIdx !== expectedActorIdx)")
    );
    assert!(op_mount_root.contains("d._actorIdx = actorIdx;"));
    assert!(op_mount_root.contains("d._isActorRoot = true;"));
    assert!(op_mount_root.contains("addActorRoot(actorIdx, d);"));
    assert!(
        op_mount_root
            .contains("} else if (!(existingNode && hasActorRoot(actorIdx, existingNode))) {")
    );
    assert!(op_mount_root.contains("cross-actor MountRoot denied"));

    // CreateElement and CreateText reject node id collisions and stamp expectedActorIdx.
    let op_create_el = slice_between(
        apply_frame,
        "} else if (op === 1) {",
        "} else if (op === 2) {",
    );
    assert!(op_create_el.contains("if (nodes.has(id))"));
    assert!(op_create_el.contains("if (expectedActorIdx !== null) {"));
    assert!(op_create_el.contains("el._actorIdx = expectedActorIdx;"));
    assert!(op_create_el.contains("el._pureActor = expectedActorIdx;"));
    let op_create_txt = slice_between(
        apply_frame,
        "} else if (op === 2) {",
        "} else if (op === 3) {",
    );
    assert!(op_create_txt.contains("if (nodes.has(id))"));
    assert!(op_create_txt.contains("if (expectedActorIdx !== null) {"));
    assert!(op_create_txt.contains("tn._actorIdx = expectedActorIdx;"));
    assert!(op_create_txt.contains("tn._pureActor = expectedActorIdx;"));

    // SetText, SetAttr, RemoveAttr, SetProp, SetEventListener enforce canMutatePatchNode.
    let patch_guard = slice_between(
        &shell,
        "function canMutatePatchNode(el, expectedActor = null)",
        "function findActorElementById(",
    );
    assert!(patch_guard.contains("if (!el || el._isActorRoot) return false;"));
    assert!(patch_guard.contains(
        "if (el.isConnected || isWithinAnyMountedRoot(el)) {\n      return canMutateActorNode(el, expectedActor);"
    ));
    // Connected nodes must reach an active root of the expected owner.
    // Only detached, freshly stamped nodes can skip the ancestor walk.
    assert!(
        patch_guard
            .contains("rootEl.isConnected && !el.isConnected && el._pureActor !== undefined")
    );
    let owner_guard = slice_between(
        &shell,
        "function canMutateActorNode(el, expectedActor = null)",
        "function canMutatePatchNode(",
    );
    assert!(owner_guard.contains("expectedActor !== null && ownerActor !== expectedActor"));
    assert!(owner_guard.contains("if (roots.has(cur)) {\n        return isActiveActorRoot(cur);"));
    assert!(owner_guard.contains("cur = cur.parentNode;\n    }\n    return false;"));

    let op_set_text = slice_between(
        apply_frame,
        "} else if (op === 3) {",
        "} else if (op === 4) {",
    );
    assert!(op_set_text.contains("if (!canMutatePatchNode(n, expectedActorIdx))"));
    assert!(op_set_text.contains("cross-actor SetText denied"));

    let op_set_attr = slice_between(
        apply_frame,
        "} else if (op === 4) {",
        "} else if (op === 5) {",
    );
    assert!(op_set_attr.contains("if (!canMutatePatchNode(el, expectedActorIdx))"));
    assert!(op_set_attr.contains("cross-actor SetAttr denied"));

    let op_rem_attr = slice_between(
        apply_frame,
        "} else if (op === 5) {",
        "} else if (op === 6) {",
    );
    assert!(op_rem_attr.contains("if (!canMutatePatchNode(el, expectedActorIdx))"));
    assert!(op_rem_attr.contains("cross-actor RemoveAttr denied"));

    let op_set_prop = slice_between(
        apply_frame,
        "} else if (op === 6) {",
        "} else if (op === 7) {",
    );
    assert_eq!(
        op_set_prop
            .matches("if (!canMutatePatchNode(el, expectedActorIdx))")
            .count(),
        2,
        "SetProp must enforce canMutatePatchNode on both value and boolean branches"
    );
    assert!(op_set_prop.contains("cross-actor SetProp denied"));

    let op_set_ev = slice_between(
        apply_frame,
        "} else if (op === 7) {",
        "} else if (op === 8) {",
    );
    assert!(op_set_ev.contains("if (el && !canMutatePatchNode(el, expectedActorIdx))"));
    assert!(op_set_ev.contains("cross-actor SetEventListener denied"));

    // InsertChild prevents cross-actor reparenting, moving actor roots, and foreign beforeNode;
    // stamps subtree _actorIdx on mount into owned parent.
    let op_insert = slice_between(
        apply_frame,
        "} else if (op === 8) {",
        "} else if (op === 9) {",
    );
    assert!(op_insert.contains("if (c._isActorRoot)"));
    assert!(op_insert.contains("subtreeHasForeignActor(c, pActor)"));
    assert!(op_insert.contains("subtreeHasAnyActor(c)"));
    assert!(op_insert.contains("cross-actor InsertChild denied"));
    assert!(op_insert.contains("stampSubtreeActor(c, pActor);"));

    // RemoveNode protects actor roots and blocks cross-actor / out-of-root removals.
    let op_remove = slice_between(
        apply_frame,
        "} else if (op === 9) {",
        "} else if (op === 10) {",
    );
    assert!(op_remove.contains("n._isActorRoot"));
    assert!(op_remove.contains("!isWithinAnyMountedRoot(n)"));
    assert!(op_remove.contains("!isWithinActorRoots(nActor, n)"));
    assert!(op_remove.contains("cross-actor RemoveNode denied"));

    // SyncDialog, SyncPopover, FocusNode gate on canMutateActorNode and defer detached mounts.
    let op_dialog = slice_between(
        apply_frame,
        "} else if (op === 10) {",
        "} else if (op === 11) {",
    );
    assert!(op_dialog.contains("if (!canMutateActorNode(el, expectedActorIdx))"));
    assert!(op_dialog.contains("cross-actor SyncDialog denied"));
    assert!(op_dialog.contains("pendingActorOps.push(applyDialog)"));

    let op_popover = slice_between(
        apply_frame,
        "} else if (op === 11) {",
        "} else if (op === 12) {",
    );
    assert!(op_popover.contains("if (!canMutateActorNode(el, expectedActorIdx))"));
    assert!(op_popover.contains("cross-actor SyncPopover denied"));
    assert!(op_popover.contains("pendingActorOps.push(applyPopover)"));

    let op_focus = slice_between(
        apply_frame,
        "} else if (op === 12) {",
        "} else if (op === 13) {",
    );
    assert!(op_focus.contains("if (!canMutateActorNode(el, expectedActorIdx))"));
    assert!(op_focus.contains("cross-actor FocusNode denied"));
    assert!(op_focus.contains("pendingActorOps.push(applyFocus)"));

    assert!(
        apply_frame.contains("for (const runOp of pendingActorOps)"),
        "applyFrame must flush deferred bottom-up actor DOM operations after InsertChild/SyncHost"
    );

    // SyncHost rejects actor roots, enforces canMutateActorNode when Live (and canMutatePatchNode
    // while HydrationGate holds detached live-region subtrees before flushing via syncHostView,
    // which re-verifies canMutateActorNode once connected), and forwards authoritative actor index.
    let host_flush = slice_between(
        apply_frame,
        "for (const [hid, hop, hlid, harg] of pendingHostViews)",
        "for (const runOp of pendingActorOps)",
    );
    assert!(
        host_flush.contains("const gateHolding = strictHydrationHold || isHydrationGateBlocked();")
    );
    assert!(host_flush.contains(
        "(!hEl._isActorRoot && (gateHolding ? canMutatePatchNode(hEl, expectedActorIdx) : canMutateActorNode(hEl, expectedActorIdx)))"
    ));
    assert!(host_flush.contains("cross-actor SyncHost denied"));
    assert!(
        host_flush.contains(
            "syncHostView(hid, hop, hlid, harg, hActor >= 0 ? hActor : expectedActorIdx);"
        )
    );

    // Hydration BindRoot and BindNode track actorRoots, restrict BindRoot to direct children,
    // reject duplicates/cross-actor collisions, and stamp _actorIdx on bound nodes.
    let op_bind_root = slice_between(
        apply_frame,
        "} else if (op === 14) {",
        "} else if (op === 15) {",
    );
    assert!(
        !op_bind_root.contains("rootEl.querySelector("),
        "OP_BIND_ROOT must never use rootEl.querySelector matching nested descendants"
    );
    assert!(op_bind_root.contains("for (const cand of rootEl.children)"));
    assert!(
        op_bind_root.contains("if (expectedActorIdx !== null && actorIdx !== expectedActorIdx)")
    );
    assert!(op_bind_root.contains("if (nodes.has(rid) || hasActorRoot(actorIdx))"));
    assert!(op_bind_root.contains("el.parentNode !== rootEl"));
    assert!(op_bind_root.contains("el._actorIdx = actorIdx;"));
    assert!(op_bind_root.contains("el._isActorRoot = true;"));
    assert!(op_bind_root.contains("addActorRoot(actorIdx, el);"));

    let op_bind_node = slice_between(
        apply_frame,
        "} else if (op === 15) {",
        "} else if (op === 17) {",
    );
    assert!(op_bind_node.contains("if (nodes.has(id))"));
    assert!(op_bind_node.contains("const parentActor = nodeActorIdx(parent);"));
    assert!(
        op_bind_node.contains("if (expectedActorIdx !== null && parentActor !== expectedActorIdx)")
    );
    assert!(op_bind_node.contains("if (!isWithinActorRoots(parentActor, parent))"));
    assert!(op_bind_node.contains("child._isActorRoot || (typeof child._actorIdx === 'number' && child._actorIdx !== parentActor)"));
    assert!(op_bind_node.contains("cross-actor bind conflict on node"));
    assert!(op_bind_node.contains("tn._actorIdx = parentActor;"));
    assert!(op_bind_node.contains("child._actorIdx = parentActor;"));
}

#[test]
fn document_editor_is_isolated_behind_sync_host_with_zero_actor_doc_call() {
    let shell = dom_shell::emit_all_unminified();

    assert!(
        !shell.contains("callDocEngine"),
        "dom-shell.mjs must not contain callDocEngine after Pre-Stage 6 decoupling"
    );
    assert!(
        !shell.contains("actor_doc_call"),
        "dom-shell.mjs must not contain actor_doc_call after Pre-Stage 6 decoupling"
    );
    assert!(
        !shell.contains("CAP_DOC_ENGINE"),
        "dom-shell.mjs must not contain CAP_DOC_ENGINE after Pre-Stage 6 decoupling"
    );

    let editor_block = dom_shell::emit_adapter_module_by_key("document_editor", false)
        .expect("standalone document_editor adapter ES module");
    assert!(
        !shell.contains("tag: 'CommandApplied'"),
        "dom-shell.mjs must not inline document_editor implementation"
    );
    assert!(editor_block.contains("export function mountAdapter("));
    assert!(editor_block.contains("const events = new AbortController();"));
    assert!(editor_block.contains("tag: 'Changed'"));
    assert!(editor_block.contains("tag: 'SelectionChanged'"));
    assert!(editor_block.contains("tag: 'CommandApplied'"));
    assert!(editor_block.contains("events.abort();"));
    assert!(editor_block.contains("el.replaceChildren();"));
}

#[test]
fn drag_adapter_scopes_surfaces_targets_and_visual_cleanup_to_source_actor() {
    let shell = dom_shell::emit_all_unminified();
    assert!(
        !shell.contains("function hitTestDragTarget("),
        "dom-shell.mjs must not inline drag adapter implementation"
    );

    let drag_block = dom_shell::emit_adapter_module_by_key("drag", false)
        .expect("standalone drag adapter ES module");
    assert!(drag_block.contains("export function createDragAdapter("));
    assert!(
        !drag_block.contains("|| rootEl"),
        "drag adapter must never fall back to rootEl when [data-drag-surface] is missing"
    );
    assert!(
        drag_block.contains("function resolveDragSurface(el)"),
        "drag adapter must resolve drag surface strictly within source actor root"
    );
    assert!(
        drag_block.contains("const actorRoot = findContainingActorRoot(sourceActor, el);"),
        "resolveDragSurface must resolve containing actor root via findContainingActorRoot"
    );
    assert!(
        drag_block
            .contains("Array.from(actorRoots.get(sourceActor) || []).filter(isActiveActorRoot)"),
        "hitTestDragTarget and keyboard drag must scope to active roots owned by sourceActor"
    );
    assert!(
        drag_block.contains("if (nodeActorIdx(el) !== sourceActor) return false;"),
        "hitTestDragTarget isEligible must require nodeActorIdx(el) === sourceActor"
    );
    assert!(
        drag_block.contains("nodeActorIdx(n) === sourceActor"),
        "keyboard drag allTargets and clearDragVisuals must filter strictly on sourceActor"
    );
    let clear_fn = slice_between(
        &drag_block,
        "function clearDragVisuals(sourceActor)",
        "function setDragTargetOver(",
    );
    assert!(
        clear_fn.contains("if (n.nodeType === 1 && nodeActorIdx(n) === sourceActor)"),
        "clearDragVisuals must scope attribute removal strictly to sourceActor"
    );
}

#[test]
fn compiled_multi_actor_bundle_emits_scoped_actor_host_ops_and_hardened_shell() {
    let source = r#"
app "Actor Isolation Scoped Host Ops" {
  layout main;

  record Empty {}
  record RouteState { route: option<NavRoute>; }
  union NavRoute { Home; }

  capability open_docs mutation(text) -> Empty;
  capability go_page mutation(NavRoute) -> RouteState;

  actor owner_actor {
    uses open_docs, go_page;

    action go() {
      let r1 = await open_docs("https://docs.example.test/guide");
      let r2 = await go_page(NavRoute::Home());
    }

    view {
      <div>
        <button id="own-btn" on:click={go()}>Open</button>
      </div>
    }
  }

  actor isolated_actor {
    view {
      <div>
        <p id="foreign-secret">keep-out</p>
      </div>
    }
  }
}
"#;

    let policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Empty": {},
    "RouteState": { "route": { "option": { "record": "NavRoute" } } }
  },
  "unions": {
    "NavRoute": { "Home": null }
  },
  "providers": {
    "open_docs": {
      "transport": "host",
      "adapter": "external_open",
      "configuration": { "hosts": ["docs.example.test"] }
    },
    "go_page": {
      "transport": "host",
      "adapter": "history_push",
      "configuration": { "routes": { "Home": { "path": "/home" } } }
    }
  },
  "operations": {
    "open_docs": { "kind": "mutation", "input": "text", "output": { "record": "Empty" }, "binding": "open_docs" },
    "go_page": { "kind": "mutation", "input": { "record": "NavRoute" }, "output": { "record": "RouteState" }, "binding": "go_page" }
  },
  "actors": {
    "owner_actor": { "reads": [], "uses": ["open_docs", "go_page"] },
    "isolated_actor": { "reads": [], "uses": [] }
  }
}"#,
    )
    .expect("parse multi-actor isolation policy");

    let bundle = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile multi-actor isolation app");

    let owner_idx = bundle
        .manifest
        .actor_names
        .iter()
        .position(|n| n == "owner_actor")
        .expect("owner_actor in manifest.actor_names");
    let isolated_idx = bundle
        .manifest
        .actor_names
        .iter()
        .position(|n| n == "isolated_actor")
        .expect("isolated_actor in manifest.actor_names");

    assert_eq!(bundle.manifest.actor_host_ops.len(), 2);
    assert_eq!(
        bundle.manifest.actor_host_ops[owner_idx],
        vec!["go_page".to_owned(), "open_docs".to_owned()]
    );
    assert!(
        bundle.manifest.actor_host_ops[isolated_idx].is_empty(),
        "isolated_actor must not inherit owner_actor's host ops"
    );

    // Serialized manifest JSON must always include actor_host_ops.
    let manifest_json: serde_json::Value =
        serde_json::to_value(&bundle.manifest).expect("serialize manifest");
    assert!(
        manifest_json
            .get("actor_host_ops")
            .and_then(|v| v.as_array())
            .is_some_and(|arr| arr.len() == 2),
        "serialized manifest.json must emit actor_host_ops array"
    );

    assert_valid_es_module("compiled bundle dom-shell.mjs", &bundle.dom_shell_mjs);
    assert!(
        bundle
            .dom_shell_mjs
            .contains("resolveActorTargetElement(ef.actor, t)")
    );
    assert!(
        bundle
            .dom_shell_mjs
            .contains("nodeActorIdx(el) === ef.actor")
    );
    assert!(bundle.dom_shell_mjs.contains("slot.ex.actor_dispose()"));
    assert!(
        !bundle
            .dom_shell_mjs
            .contains("(!Array.isArray(config.actor_host_ops) && !hasExplicitGrants)")
    );
}

#[test]
fn slot_root_ops_and_set_attr_enforce_stage1_actor_isolation_guards() {
    let shell = dom_shell::emit_all_unminified();
    let apply_frame = slice_between(
        &shell,
        "function applyFrame(bytes, triggerEvent = null, deferEffects = false, expectedActorIdx = null, isHydrateFrame = false)",
        "function buildCanonicalFetchRequest(",
    );

    // P0-1: SetAttr rejects reserved shell attributes while preserving controlled data-wodget-cid.
    let op_set_attr = slice_between(
        apply_frame,
        "} else if (op === 4) {",
        "} else if (op === 5) {",
    );
    assert!(
        op_set_attr.contains("} else if (isReservedShellAttr(k, true)) {"),
        "op 4 SetAttr must block reserved shell attributes"
    );
    assert!(
        op_set_attr.contains("reserved attribute SetAttr denied"),
        "op 4 SetAttr must record denial for reserved shell attributes"
    );

    // P0-2 & P1-2: op 16 MountSlotRoot fails closed unconditionally on slotOwners, actor_names, and nestsWithAnyActorRoot.
    let op_mount_slot = slice_between(
        apply_frame,
        "} else if (op === 16) {",
        "} else if (op === 14) {",
    );
    assert!(!op_mount_slot.contains("slotOwners.size > 0"));
    assert!(op_mount_slot.contains("slotOwners.get(slotId) !== actorIdx"));
    assert!(op_mount_slot.contains("!actorNameMatchesManifest(actorIdx, name)"));
    assert!(op_mount_slot.contains("nestsWithAnyActorRoot(slotEl)"));

    // P0-1, P0-2 & P1-2: op 17 BindSlotRoot fails closed unconditionally, rejects nested slot decoys,
    // verifies actor_names, and checks nestsWithAnyActorRoot.
    let op_bind_slot = slice_between(
        apply_frame,
        "} else if (op === 17) {",
        "      }\n    }\n    } finally {",
    );
    assert!(!op_bind_slot.contains("slotOwners.size > 0"));
    assert!(op_bind_slot.contains("if (slotOwners.get(slotId) !== actorIdx)"));
    assert!(op_bind_slot.contains("if (!actorNameMatchesManifest(actorIdx, name))"));
    assert!(op_bind_slot.contains("if (hasSlotAncestorWithin(cand, rootEl)) continue;"));
    assert!(op_bind_slot.contains("if (nestsWithAnyActorRoot(cand)) continue;"));
    assert!(op_bind_slot.contains("nestsWithAnyActorRoot(el)"));

    // P1-3: Hydration fallback/error paths clear hostSurfaceElements in both isolated and legacy shells.
    let per_actor_swap_catch = slice_between(
        &shell,
        "recordError('hydration_swap_rejected'",
        "const hydrateSsr = hydrateSsrPerActor;",
    );
    assert!(per_actor_swap_catch.contains("clearHostSurfaceElements(false);"));
    let legacy_shell = dom_shell::emit_for_unminified(dom_shell::DomShellFeatures {
        has_hydration: true,
        has_per_actor_isolation: false,
        ..dom_shell::DomShellFeatures::default()
    });
    let legacy_hydrate_catch = slice_between(
        &legacy_shell,
        "recordError('hydration_fallback'",
        "function mountCsrFallback(",
    );
    assert!(legacy_hydrate_catch.contains("clearHostSurfaceElements(false);"));

    let stale_check = slice_between(
        &shell,
        "if (hostEnv.onStaleContext === 'csr_fallback') {",
        "if (rootEl.dataset.wodgetSsr === 'true') {",
    );
    assert!(stale_check.contains("clearHostSurfaceElements(false);"));
    assert!(stale_check.contains("clearHostSurfaceElements(true);"));

    let cap_hydrate_fallback = slice_between(
        &shell,
        "if ((capFlags & 4) !== 0 && typeof actorEx.actor_hydrate === 'function') {",
        "} else {\n    mountCsrFresh();",
    );
    assert!(cap_hydrate_fallback.contains("clearHostSurfaceElements(false);"));
}

fn build_store_fanout_app(
    writers: usize,
    readers: usize,
    extra_edge: bool,
) -> (String, WodgetPolicy) {
    let total_actors = writers.max(readers);
    let mut src = String::from("app \"RelayFanoutIntegration\" {\n  layout workspace;\n");
    src.push_str("  data Shared { v: text = \"init\"; }\n");
    src.push_str("  capability write_shared writes Shared.v;\n");
    if extra_edge {
        src.push_str("  data Extra { v: text = \"e\"; }\n");
        src.push_str("  capability write_extra writes Extra.v;\n");
    }

    let mut actors_json = serde_json::Map::new();
    for i in 0..total_actors {
        let is_writer = i < writers;
        let is_reader = i < readers;
        let writes_extra = extra_edge && i == 0;
        let reads_extra = extra_edge && i == 1.min(total_actors.saturating_sub(1));

        src.push_str(&format!("  actor a{i} {{\n"));
        let mut reads = Vec::new();
        let mut uses = Vec::new();
        if is_reader {
            src.push_str("    reads Shared;\n");
            reads.push(serde_json::Value::String("Shared".to_owned()));
        }
        if reads_extra {
            src.push_str("    reads Extra;\n");
            reads.push(serde_json::Value::String("Extra".to_owned()));
        }
        if is_writer {
            src.push_str("    uses write_shared;\n");
            uses.push(serde_json::Value::String("write_shared".to_owned()));
        }
        if writes_extra {
            src.push_str("    uses write_extra;\n");
            uses.push(serde_json::Value::String("write_extra".to_owned()));
        }
        if is_writer || writes_extra {
            src.push_str("    action run() {\n");
            if is_writer {
                src.push_str("      invoke write_shared(\"v\");\n");
            }
            if writes_extra {
                src.push_str("      invoke write_extra(\"e\");\n");
            }
            src.push_str("    }\n");
        }
        match (is_writer || writes_extra, is_reader, reads_extra) {
            (true, true, true) => {
                src.push_str(
                    "    view { <button on:click={run()}>{Shared.v}{Extra.v}</button> }\n",
                );
            }
            (true, true, false) => {
                src.push_str("    view { <button on:click={run()}>{Shared.v}</button> }\n");
            }
            (true, false, true) => {
                src.push_str("    view { <button on:click={run()}>{Extra.v}</button> }\n");
            }
            (true, false, false) => {
                src.push_str("    view { <button on:click={run()}>{\"w\"}</button> }\n");
            }
            (false, true, true) => {
                src.push_str("    view { <p>{Shared.v}{Extra.v}</p> }\n");
            }
            (false, true, false) => {
                src.push_str("    view { <p>{Shared.v}</p> }\n");
            }
            (false, false, true) => {
                src.push_str("    view { <p>{Extra.v}</p> }\n");
            }
            (false, false, false) => {
                src.push_str("    view { <p>{\"idle\"}</p> }\n");
            }
        }
        src.push_str("  }\n");
        actors_json.insert(
            format!("a{i}"),
            serde_json::json!({ "reads": reads, "uses": uses }),
        );
    }
    src.push_str("}\n");

    let mut data_json = serde_json::Map::new();
    data_json.insert(
        "Shared".to_owned(),
        serde_json::json!({ "fields": { "v": "text" } }),
    );
    let mut caps_json = serde_json::Map::new();
    caps_json.insert(
        "write_shared".to_owned(),
        serde_json::json!({ "store": "Shared", "field": "v" }),
    );
    if extra_edge {
        data_json.insert(
            "Extra".to_owned(),
            serde_json::json!({ "fields": { "v": "text" } }),
        );
        caps_json.insert(
            "write_extra".to_owned(),
            serde_json::json!({ "store": "Extra", "field": "v" }),
        );
    }
    let policy = WodgetPolicy::from_json(
        &serde_json::json!({
            "schema_version": 3,
            "data": data_json,
            "capabilities": caps_json,
            "operations": {},
            "providers": {},
            "actors": actors_json,
        })
        .to_string(),
    )
    .expect("parse store fanout policy");
    (src, policy)
}

#[test]
fn relay_budget_boundary_4095_4096_4097_and_dense_65x64_and_sparse_64_actors() {
    use wodget::{
        check::check_profile,
        parser,
        wasm::manifest::{
            MAX_RELAY_TABLE_LEN, checked_relay_init_wire_bytes, derive_relay_manifest,
            derive_relay_manifest_with_lowered, lower_flow_graph_for_relays,
            validate_relay_manifest_budget, verify_relay_ai06_coverage,
        },
    };

    // 1. Exact 4,095 (65 writers x 63 readers) passes.
    let (src_4095, pol_4095) = build_store_fanout_app(65, 63, false);
    let prog_4095 = parser::parse(&src_4095).expect("parse 4095");
    let checked_4095 = check_profile(&prog_4095, &pol_4095, Profile::Legacy).expect("check 4095");
    let relays_4095 =
        derive_relay_manifest(&checked_4095, Some(&pol_4095)).expect("4,095 relays pass");
    assert_eq!(relays_4095.flow_graph_relays.len(), 4095);
    assert_eq!(
        checked_relay_init_wire_bytes(&relays_4095),
        Some(32 + 65 * 16 + 65 * 16 + 63 * 8 + 4095 * 17)
    );
    validate_relay_manifest_budget(&relays_4095).expect("4,095 budget passes");
    verify_relay_ai06_coverage(&relays_4095).expect("4,095 AI-06 passes");

    // 2. Exact 4,096 (64 writers x 64 readers) passes and reuses pre-lowered graph identically.
    let (src_4096, pol_4096) = build_store_fanout_app(64, 64, false);
    let prog_4096 = parser::parse(&src_4096).expect("parse 4096");
    let checked_4096 = check_profile(&prog_4096, &pol_4096, Profile::Legacy).expect("check 4096");
    let prelowered = lower_flow_graph_for_relays(&checked_4096, &pol_4096);
    let relays_4096 =
        derive_relay_manifest_with_lowered(&checked_4096, Some(&pol_4096), Some(&prelowered))
            .expect("4,096 relays pass");
    assert_eq!(relays_4096.flow_graph_relays.len(), MAX_RELAY_TABLE_LEN);
    validate_relay_manifest_budget(&relays_4096).expect("4,096 budget passes");
    verify_relay_ai06_coverage(&relays_4096).expect("4,096 AI-06 passes");

    // 3. Exact 4,097 (64x64 + 1 extra store edge) fails with WASM_RELAY_BUDGET.
    let (src_4097, pol_4097) = build_store_fanout_app(64, 64, true);
    let prog_4097 = parser::parse(&src_4097).expect("parse 4097");
    let checked_4097 = check_profile(&prog_4097, &pol_4097, Profile::Legacy).expect("check 4097");
    let err_4097 = derive_relay_manifest(&checked_4097, Some(&pol_4097))
        .expect_err("4,097 relays must fail with WASM_RELAY_BUDGET");
    assert_eq!(err_4097.code, "WASM_RELAY_BUDGET");
    assert!(err_4097.message.contains("flow_graph_relays"));

    // 4. Dense 65 x 64 = 4,160 fan-out rejected cleanly by full `compile_wasm` with per-actor isolation.
    let (src_dense, pol_dense) = build_store_fanout_app(65, 64, false);
    let dense_err = match compile_wasm(
        &src_dense,
        &pol_dense,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    ) {
        Ok(_) => panic!("65x64 dense fan-out must be rejected by compile_wasm"),
        Err(err) => err,
    };
    assert_eq!(dense_err.code, "WASM_RELAY_BUDGET");
    assert!(dense_err.message.contains("flow_graph_relays"));
    assert!(dense_err.message.contains("MAX_RELAY_TABLE_LEN"));

    // 5. Sparse 64-actor app (32 disjoint store pairs) compiles cleanly with per-actor isolation.
    let pairs = 32usize;
    let mut sparse_src = String::from("app \"Sparse64Integration\" {\n  layout workspace;\n");
    let mut data_json = serde_json::Map::new();
    let mut caps_json = serde_json::Map::new();
    let mut actors_json = serde_json::Map::new();
    for p in 0..pairs {
        sparse_src.push_str(&format!("  data S{p} {{ v: text = \"init\"; }}\n"));
        sparse_src.push_str(&format!("  capability w{p} writes S{p}.v;\n"));
        sparse_src.push_str(&format!(
            "  actor writer{p} {{\n    uses w{p};\n    action run() {{ invoke w{p}(\"x\"); }}\n    view {{ <button on:click={{run()}}>{{\"w\"}}</button> }}\n  }}\n"
        ));
        sparse_src.push_str(&format!(
            "  actor reader{p} {{\n    reads S{p};\n    view {{ <p>{{S{p}.v}}</p> }}\n  }}\n"
        ));
        data_json.insert(
            format!("S{p}"),
            serde_json::json!({ "fields": { "v": "text" } }),
        );
        caps_json.insert(
            format!("w{p}"),
            serde_json::json!({ "store": format!("S{p}"), "field": "v" }),
        );
        actors_json.insert(
            format!("writer{p}"),
            serde_json::json!({ "reads": [], "uses": [format!("w{p}")] }),
        );
        actors_json.insert(
            format!("reader{p}"),
            serde_json::json!({ "reads": [format!("S{p}")], "uses": [] }),
        );
    }
    sparse_src.push_str("}\n");
    let sparse_policy = WodgetPolicy::from_json(
        &serde_json::json!({
            "schema_version": 3,
            "data": data_json,
            "capabilities": caps_json,
            "operations": {},
            "providers": {},
            "actors": actors_json,
        })
        .to_string(),
    )
    .expect("parse sparse64 policy");

    let sparse_bundle = compile_wasm(
        &sparse_src,
        &sparse_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("sparse 64-actor isolated bundle must compile cleanly");
    assert_eq!(sparse_bundle.manifest.actor_count, 64);
    assert_eq!(
        sparse_bundle
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .expect("actor_modules")
            .len(),
        64
    );
    let sparse_relays = sparse_bundle
        .manifest
        .relays
        .as_ref()
        .expect("relays present");
    assert_eq!(sparse_relays.declared_writes.len(), pairs);
    assert_eq!(sparse_relays.approved_reads.len(), pairs);
    assert_eq!(sparse_relays.flow_graph_relays.len(), pairs);
}
