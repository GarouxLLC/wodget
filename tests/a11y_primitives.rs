use std::path::Path;
use wodget::{
    check::{CheckOptions, Policy},
    source_files,
    wasm::{WasmEmitOptions, compile_wasm_linked, dom_shell},
    web::{self, profile::Profile},
};

fn primitives_app_source() -> String {
    r#"
app "Accessible Primitives Showcase" {
  import {
    Dialog,
    Drawer,
    Tabs,
    Accordion,
    AccordionItem,
    Menu,
    MenuItem,
    Combobox,
    TreeView,
    TreeNode,
    LiveAnnouncer,
    SelectionItem
  } from "./libraries/ui/a11y.wodget";
  import {
    FocusInput,
    FocusReply
  } from "./libraries/ui/focus.wodget";

  layout workspace {
    <main class="shell">
      <actor-slot name="primitives_stage" />
      <actor-slot name="announcer_slot" />
    </main>
  }

  tokens {
    light {
      --bg: #ffffff;
      --surface: #f4f6f4;
      --text: #1a1f1a;
      --border: #4a554a;
      --accent: #0f5f54;
    }
    dark {
      --bg: #111614;
      --surface: #1b221f;
      --text: #eef3ef;
      --border: #8fa094;
      --accent: #66decc;
    }
  }

  capability focus_input mutation(FocusInput) -> FocusReply;

  data announcements {
    polite: text = "";
    assertive: text = "";
  }
  capability announce_polite writes announcements.polite;
  capability announce_assertive writes announcements.assertive;

  actor announcer isolated_style {
    reads announcements;
    view in announcer_slot {
      <LiveAnnouncer polite={announcements.polite} assertive={announcements.assertive}></LiveAnnouncer>
    }
  }

  actor stage isolated_style {
    uses focus_input, announce_polite, announce_assertive;
    ref open_dialog_btn: element_ref<focusable>;
    ref open_drawer_btn: element_ref<focusable>;
    state dialog_open: bool = false;
    state drawer_open: bool = false;
    state tab_selected: option<text> = "overview";
    state acc_expanded: option<text> = "faq1";
    state menu_open: bool = false;
    state menu_chosen: text = "";
    state combo_query: text = "";
    state combo_selected: option<text> = null;
    state tree_expanded: list<text> = ["src"];
    state tree_selected: option<text> = "src";

    state tab_items: list<SelectionItem<text>> = [
      { key: "overview", label: "Overview", disabled: false },
      { key: "details", label: "Details", disabled: false },
      { key: "audit", label: "Audit", disabled: false }
    ];
    state acc_items: list<AccordionItem<text>> = [
      { key: "faq1", heading: "Keyboard support", disabled: false },
      { key: "faq2", heading: "Focus management", disabled: false }
    ];
    state menu_items: list<MenuItem<text>> = [
      { key: "copy", label: "Copy", disabled: false },
      { key: "duplicate", label: "Duplicate", disabled: false },
      { key: "rename", label: "Rename", disabled: false }
    ];
    state combo_items: list<SelectionItem<text>> = [
      { key: "alpha", label: "Alpha", disabled: false },
      { key: "beta", label: "Beta", disabled: false },
      { key: "gamma", label: "Gamma", disabled: false }
    ];
    state tree_nodes: list<TreeNode<text>> = [
      { key: "src", label: "src", parent: null, level: 1, expandable: true, disabled: false },
      { key: "main", label: "main.rs", parent: "src", level: 2, expandable: false, disabled: false },
      { key: "lib", label: "lib.rs", parent: "src", level: 2, expandable: false, disabled: false },
      { key: "docs", label: "docs", parent: null, level: 1, expandable: false, disabled: false }
    ];

    action focus(target: element_ref<focusable>) concurrency latest lifetime actor {
      let reply = await focus_input(FocusInput { target: target, prevent_scroll: true });
    }
    action open_dialog() { set dialog_open = true; invoke announce_polite("Dialog opened"); }
    action close_dialog(reason: text) { set dialog_open = false; invoke announce_polite("Dialog closed"); }
    action open_drawer() { set drawer_open = true; }
    action close_drawer(reason: text) { set drawer_open = false; }
    action pick_tab(k: option<text>) { set tab_selected = k; }
    action toggle_acc(k: option<text>) { set acc_expanded = k; }
    action set_menu_open(v: bool) { set menu_open = v; }
    action pick_menu(k: text) { set menu_chosen = k; invoke announce_polite("Menu selected: " + k); }
    action set_combo_query(q: text) { set combo_query = q; }
    action pick_combo(k: text) { set combo_selected = k; }
    action pick_tree(k: text) { set tree_selected = k; }
    action toggle_tree(k: text) {
      if (any(tree_expanded, item => item == k)) {
        set tree_expanded = filter(tree_expanded, item => item != k);
      } else {
        set tree_expanded = append(tree_expanded, k);
      }
    }
    action trigger_alert() { invoke announce_assertive("Critical alert"); }

    view in primitives_stage {
      <section>
        <h1>Accessible Primitives</h1>
        <button type="button" ref={open_dialog_btn} class="open-dialog" on:click={open_dialog()}>Open Dialog</button>
        <button type="button" ref={open_drawer_btn} class="open-drawer" on:click={open_drawer()}>Open Drawer</button>
        <button type="button" class="trigger-alert" on:click={trigger_alert()}>Alert</button>

        <Dialog open={dialog_open} title="Confirm Action" return_to={open_dialog_btn} on:dismissed={close_dialog(event)} on:focus_requested={focus(event)}>
          <fill name="body"><p>Dialog content</p></fill>
          <fill name="footer"><button type="button" class="dlg-ok" on:click={close_dialog("confirm")}>Confirm</button></fill>
        </Dialog>

        <Drawer open={drawer_open} title="Inspector" return_to={open_drawer_btn} on:dismissed={close_drawer(event)} on:focus_requested={focus(event)}>
          <fill name="body"><p>Drawer content</p></fill>
        </Drawer>

        <Tabs types={text} items={tab_items} selected={tab_selected} label="Workspace sections" on:changed={pick_tab(event)} on:focus_requested={focus(event)}></Tabs>

        <Accordion types={text} items={acc_items} expanded={acc_expanded} label="Help topics" on:changed={toggle_acc(event)} on:focus_requested={focus(event)}>
          <fill name="panel" let:value="item" let:expanded="is_open"><p>{item.heading} details</p></fill>
        </Accordion>

        <Menu types={text} items={menu_items} open={menu_open} label="Row actions" on:changed={set_menu_open(event)} on:chosen={pick_menu(event)} on:focus_requested={focus(event)}></Menu>

        <Combobox types={text} items={combo_items} selected={combo_selected} query={combo_query} label="Choose option" on:query_changed={set_combo_query(event)} on:chosen={pick_combo(event)}></Combobox>

        <TreeView types={text} nodes={tree_nodes} expanded={tree_expanded} selected={tree_selected} label="Project files" on:selected_changed={pick_tree(event)} on:toggled={toggle_tree(event)} on:focus_requested={focus(event)}></TreeView>

        <p class="menu-chosen">{menu_chosen}</p>
      </section>
    }
  }
}
"#
    .to_owned()
}

fn primitives_policy() -> Policy {
    Policy::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {
            "announcements": { "fields": { "polite": "text", "assertive": "text" } }
        },
        "capabilities": {
            "announce_polite": { "store": "announcements", "field": "polite" },
            "announce_assertive": { "store": "announcements", "field": "assertive" }
        },
        "scalars": {
            "M$libraries/ui/focus.wodget::FocusStatus": { "kind": "enum", "values": ["focused", "not_mounted", "not_focusable", "blocked_by_modal"] },
            "M$libraries/ui/focus.wodget::FocusError": { "kind": "enum", "values": ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"] },
            "M$libraries/ui/focus.wodget::FocusRetry": { "kind": "enum", "values": ["never", "explicit", "reconcile"] },
            "M$libraries/ui/focus.wodget::FocusMessage": { "kind": "text", "max_utf8_bytes": 512 }
        },
        "records": {
            "M$libraries/ui/focus.wodget::FocusProblem": {
                "code": { "record": "M$libraries/ui/focus.wodget::FocusError" },
                "retry": { "record": "M$libraries/ui/focus.wodget::FocusRetry" },
                "message": { "record": "M$libraries/ui/focus.wodget::FocusMessage" }
            },
            "M$libraries/ui/focus.wodget::FocusInput": {
                "target": { "elementref": "focusable" },
                "prevent_scroll": "bool"
            }
        },
        "unions": {
            "M$libraries/ui/focus.wodget::FocusReply": {
                "Ok": { "record": "M$libraries/ui/focus.wodget::FocusStatus" },
                "Error": { "record": "M$libraries/ui/focus.wodget::FocusProblem" }
            }
        },
        "operations": {
            "focus_input": {
                "kind": "mutation",
                "input": { "record": "M$libraries/ui/focus.wodget::FocusInput" },
                "output": { "record": "M$libraries/ui/focus.wodget::FocusReply" },
                "binding": "focus_host"
            }
        },
        "providers": {
            "focus_host": { "transport": "host", "adapter": "focus", "path": "" }
        },
        "actors": {
            "announcer": { "reads": ["announcements"], "uses": [] },
            "stage": { "reads": [], "uses": ["focus_input", "announce_polite", "announce_assertive"] }
        }
    }))
    .expect("valid policy")
}

#[test]
fn all_accessible_primitives_pass_strict_css_and_require_wcag_aa_in_web_and_wasm() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tmp_app = repo_root.join(".tmp_a11y_primitives_test.wodget");
    std::fs::write(&tmp_app, primitives_app_source()).expect("write temp app");
    let linked = source_files::load(&tmp_app, Some(repo_root));
    let _ = std::fs::remove_file(&tmp_app);
    let linked = linked.expect("link accessible primitives app");

    let policy = primitives_policy();
    let checked = linked
        .check_profile_with_options(
            &policy,
            Profile::Uix1,
            CheckOptions {
                strict_css: true,
                require_wcag_aa: true,
            },
        )
        .expect("all 8 accessible primitives must pass --strict-css and --require-wcag-aa");

    let ledger = checked.a11y_ledger();
    assert!(
        ledger.tier1_static.passed,
        "unexpected Tier 1 violations: {:?}",
        ledger.tier1_static.diagnostics
    );
    assert!(ledger.tier3_human_review.composite_widgets.len() >= 6);
    assert!(ledger.tier3_human_review.error_copy.len() >= 2);

    // Classic web emission
    let web_out = web::emit(&checked);
    assert!(
        web_out.files["app.css"]
            .contains("[data-wodget-slot=\"primitives_stage\"]{contain:layout style paint;}")
    );
    assert!(
        web_out.files["app.css"]
            .contains("[data-wodget-slot=\"announcer_slot\"]{contain:layout style paint;}")
    );

    // WASM emission with SSR + strict CSS + WCAG AA
    let wasm_bundle = compile_wasm_linked(
        &linked,
        &policy,
        Profile::Uix1,
        None,
        &WasmEmitOptions {
            enable_ssr: true,
            minify_js: false,
            strict_css: true,
            require_wcag_aa: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile wasm with all accessible primitives");
    assert_eq!(web_out.files["app.css"], wasm_bundle.app_css);
}

#[test]
fn dom_shell_gates_aria_live_announcements_behind_hydration_gate_and_restores_dialog_focus() {
    let shell = dom_shell::emit_all_unminified();
    assert!(
        shell.contains("function isLiveRegionEl(el)")
            && shell.contains("function subtreeHasLiveRegion(root)")
            && shell.contains(
                "el.closest('[aria-live],[role=\"status\"],[role=\"alert\"],[role=\"log\"]')"
            )
            && shell.contains("gateBlocked && n.isConnected && isLiveRegionEl(n.parentElement)")
            && shell.contains("subtreeHasLiveRegion(c)")
            && shell.contains("const pendingDeferredInserts = new Map();")
            && shell.contains("const pendingChildrenByParent = new Map();")
            && shell.contains("const pendingLogicalOrder = new Map();")
            && shell.contains("function flushPendingDeferredDomOps()"),
        "dom_shell must gate explicit aria-live, implicit live roles, RemoveAttr, and newly introduced live-region subtrees behind HydrationGate === Live using logical pending child order"
    );
    // R3-01: Deferred structural DOM mutations must flush BEFORE dependent listeners/aux bindings/host views/activations
    // in BOTH per-actor and legacy shared-VM hydration paths.
    let expected_order = "flushPendingDeferredDomOps();\n    flushPendingListeners();\n    flushDeferredHostViews();\n    flushDeferredImgNotifies();\n    flushPendingDomActivations();";
    let expected_legacy_order = "flushPendingDeferredDomOps();\n      flushPendingListeners();\n      flushDeferredHostViews();\n      flushDeferredImgNotifies();\n      flushPendingDomActivations();";
    assert!(
        shell.contains(expected_order) && shell.contains(expected_legacy_order),
        "dom_shell must commit deferred structural DOM ops before listeners, aux bindings, host views, and native activations in both per-actor and legacy paths"
    );
    assert!(
        shell.contains("function canMutatePatchNode(el, expectedActor = null) {\n    if (!el || el._isActorRoot) return false;")
            && shell.contains("function canInsertIntoParent(p, expectedActor = null)")
            && shell.contains("!canInsertIntoParent(p, expectedActorIdx)"),
        "dom_shell must keep canMutatePatchNode rejecting actor roots while validating OP_INSERT_CHILD parents via canInsertIntoParent"
    );
    assert!(
        shell.contains("el._returnFocus = document.activeElement")
            && shell.contains("canMutateActorNode(returnTarget, expectedActorIdx)"),
        "dom_shell must restore dialog focus cleanly while enforcing AI-03 actor ownership"
    );
}
