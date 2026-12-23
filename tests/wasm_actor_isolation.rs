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
            has_documents: true,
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
        helper_body.contains("const actorRoot = actorRoots.get(actorIdx);"),
        "findActorElementById/resolveActorTargetElement must scope lookups to actorRoots"
    );
    assert!(
        helper_body.contains("if (!actorRoot || !rootEl.contains(actorRoot)) return null;"),
        "actor-scoped lookup must require a mounted actor root inside rootEl"
    );
    assert!(
        helper_body.contains(
            "if (fast && actorRoot.contains(fast) && nodeActorIdx(fast) === actorIdx) return fast;"
        ),
        "fast-path getElementById lookup must verify actorRoot containment and owning actorIdx"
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
            "return (el && actorRoot.contains(el) && nodeActorIdx(el) === actorIdx) ? el : null;"
        ),
        "numeric node-id target resolution must verify actorRoot containment and nodeActorIdx"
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
fn unmount_and_mount_error_invoke_actor_dispose() {
    let shell = dom_shell::emit_all_unminified();

    let dispose_on_err = slice_between(
        &shell,
        "disposeOnMountError = () => {",
        "function deliverJson(id, val)",
    );
    assert!(
        dispose_on_err.contains("if (actorEx && typeof actorEx.actor_dispose === 'function')"),
        "disposeOnMountError must guard actor_dispose export check"
    );
    assert!(
        dispose_on_err.contains("actorEx.actor_dispose();"),
        "disposeOnMountError must invoke actorEx.actor_dispose()"
    );
    assert!(
        dispose_on_err.contains("brokerDispose();"),
        "disposeOnMountError must still invoke brokerDispose()"
    );

    let unmount_fn = slice_between(&shell, "function unmount() {", "mountCommitted = true;");
    assert!(
        unmount_fn.contains("if (actorEx && typeof actorEx.actor_dispose === 'function')"),
        "unmount() must guard actor_dispose export check"
    );
    let actor_dispose_pos = unmount_fn
        .find("actorEx.actor_dispose();")
        .expect("unmount() must call actorEx.actor_dispose()");
    let broker_dispose_pos = unmount_fn
        .find("brokerDispose();")
        .expect("unmount() must call brokerDispose()");
    assert!(
        actor_dispose_pos < broker_dispose_pos,
        "unmount() should dispose actor runtime cleanly alongside brokerDispose()"
    );
    assert!(
        unmount_fn.contains("actorRoots.clear();"),
        "unmount() must clear actorRoots registry"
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
        "function syncHostView(nodeId, op, lid, argJson)",
        "function encodeDomEvent(",
    );
    assert!(
        sync_hv.contains("const opAllowed = actorAllowedHostOps(actorIdx).includes(op);"),
        "syncHostView must gate strictly on actorAllowedHostOps(actorIdx)"
    );

    let run_effect = slice_between(
        &shell,
        "async function runEffect(ef, triggerEvent = null)",
        "function runAmbient()",
    );
    assert!(
        run_effect.contains("const hostOpAllowed = actorAllowedHostOps(ef.actor).includes(ef.op);"),
        "runEffect must gate strictly on actorAllowedHostOps(ef.actor)"
    );

    let sync_ext = slice_between(
        &shell,
        "function syncExternalLink(el)",
        "let dragSession = null;",
    );
    assert_eq!(
        sync_ext
            .matches("const opAllowed = actorOps.includes(op);")
            .count(),
        2,
        "syncExternalLink must fail closed on both click and sync paths"
    );

    let sync_route = slice_between(
        &shell,
        "function syncRouteHref(el)",
        "let activePendingDomSync = null;",
    );
    assert!(
        sync_route
            .contains("const opAllowed = actorAllowedHostOps(nodeActorIdx(el)).includes(clickOp);"),
        "syncRouteHref click handler must fail closed via actorAllowedHostOps"
    );
    assert!(
        sync_route.contains("const opAllowed = actorAllowedHostOps(actorIdx).includes(op);"),
        "syncRouteHref sync path must fail closed via actorAllowedHostOps"
    );

    let hydrate_fn = slice_between(
        &shell,
        "async function hydrateSsr()",
        "function mountCsrFallback(",
    );
    assert!(
        hydrate_fn
            .contains("const replayHostOpAllowed = actorAllowedHostOps(ef.actor).includes(ef.op);"),
        "hydration replay history_watch registration must fail closed via actorAllowedHostOps"
    );
}

#[test]
fn wfrm_patcher_enforces_per_actor_node_ownership() {
    let shell = dom_shell::emit_all_unminified();

    let apply_frame = slice_between(
        &shell,
        "function applyFrame(bytes, triggerEvent = null, deferEffects = false, expectedActorIdx = null)",
        "function buildCanonicalFetchRequest(",
    );

    // MountRoot registers actor root and guards against cross-actor root collision.
    let op_mount_root = slice_between(apply_frame, "if (op === 0) {", "} else if (op === 1) {");
    assert!(op_mount_root.contains("d._actorIdx = actorIdx;"));
    assert!(op_mount_root.contains("d._isActorRoot = true;"));
    assert!(op_mount_root.contains("actorRoots.set(actorIdx, d);"));
    assert!(op_mount_root.contains("cross-actor MountRoot denied"));

    // CreateElement and CreateText reject node id collisions.
    let op_create_el = slice_between(
        apply_frame,
        "} else if (op === 1) {",
        "} else if (op === 2) {",
    );
    assert!(op_create_el.contains("if (nodes.has(id))"));
    let op_create_txt = slice_between(
        apply_frame,
        "} else if (op === 2) {",
        "} else if (op === 3) {",
    );
    assert!(op_create_txt.contains("if (nodes.has(id))"));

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
    assert!(op_insert.contains("if (pActor >= 0) stampSubtreeActor(c, pActor);"));

    // RemoveNode protects actor roots and blocks cross-actor / out-of-root removals.
    let op_remove = slice_between(
        apply_frame,
        "} else if (op === 9) {",
        "} else if (op === 10) {",
    );
    assert!(op_remove.contains("n._isActorRoot"));
    assert!(op_remove.contains("!rootEl.contains(n)"));
    assert!(op_remove.contains("!ownerRoot || !ownerRoot.contains(n)"));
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

    // Hydration BindRoot and BindNode track actorRoots and stamp _actorIdx on bound nodes.
    let op_bind_root = slice_between(
        apply_frame,
        "} else if (op === 14) {",
        "} else if (op === 15) {",
    );
    assert!(op_bind_root.contains("el._actorIdx = actorIdx;"));
    assert!(op_bind_root.contains("el._isActorRoot = true;"));
    assert!(op_bind_root.contains("actorRoots.set(actorIdx, el);"));

    let op_bind_node = slice_between(
        apply_frame,
        "} else if (op === 15) {",
        "activePendingDomSync = prevPendingDomSync;",
    );
    assert!(op_bind_node.contains("const parentActor = nodeActorIdx(parent);"));
    assert!(op_bind_node.contains("cross-actor bind conflict on node"));
    assert!(op_bind_node.contains("tn._actorIdx = parentActor;"));
    assert!(op_bind_node.contains("child._actorIdx = parentActor;"));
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
    assert!(bundle.dom_shell_mjs.contains("actorEx.actor_dispose()"));
    assert!(
        !bundle
            .dom_shell_mjs
            .contains("(!Array.isArray(config.actor_host_ops) && !hasExplicitGrants)")
    );
}
