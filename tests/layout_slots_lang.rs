use wodget::{
    ast::LayoutNode,
    check::{self, Policy},
    ir::{LAYOUT_SCHEMA_VERSION, PN_LAYOUT_SCHEMA_VERSION, SCHEMA_VERSION},
    parser, web,
};

fn policy_for(actors: &[&str]) -> Policy {
    let mut actor_map = serde_json::Map::new();
    for name in actors {
        actor_map.insert(
            (*name).to_owned(),
            serde_json::json!({"reads": [], "uses": []}),
        );
    }
    serde_json::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": actor_map,
    }))
    .expect("valid policy")
}

fn ir_json(artifacts: &wodget::artifacts::Artifacts) -> serde_json::Value {
    serde_json::from_str(&artifacts.files["ir.json"]).expect("valid ir.json")
}

#[test]
fn legacy_layout_and_bare_view_stay_backwards_compatible() {
    let source = r#"
app "Legacy" {
  layout workspace;
  actor main {
    state count: number = 1;
    view { <p>{count}</p> }
  }
}
"#;
    let program = parser::parse(source).expect("parse legacy");
    assert!(program.layout_nodes.is_empty());
    assert!(!program.actors[0].headless);
    assert!(program.actors[0].surfaces.is_empty());

    let policy = policy_for(&["main"]);
    let checked = check::check(&program, &policy).expect("check legacy");
    let artifacts = web::emit(&checked);
    let ir = ir_json(&artifacts);
    assert_eq!(ir["schema_version"], serde_json::json!(SCHEMA_VERSION));
    assert!(ir.get("layout_nodes").is_none());
    assert!(ir["actors"][0].get("headless").is_none());
    assert!(ir["actors"][0].get("surfaces").is_none());

    let app_js = &artifacts.files["app.js"];
    assert!(!app_js.contains("\"layout_nodes\""));
    assert!(!app_js.contains("\"headless\""));
    assert!(!app_js.contains("\"surfaces\""));
    assert!(!app_js.contains("buildLayoutTree"));
    assert!(!app_js.contains("initLayoutSlots"));
}

#[test]
fn bare_actor_without_view_still_fails_with_original_message() {
    let source = r#"
app "MissingView" {
  layout workspace;
  actor main {
    state count: number = 0;
  }
}
"#;
    let err = parser::parse(source).expect_err("bare actor without view must fail");
    assert!(
        err.message.contains("actor requires a view"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn static_layout_multi_surface_and_headless_actor_compile_and_emit() {
    let source = r#"
app "LayoutShell" {
  layout workspace {
    <div class="shell" id="root-shell" role="application" aria-label="Workspace" data-theme="light">
      <header class="top">
        <h1>Dashboard &amp; Tools</h1>
        <actor-slot name="top_bar" />
      </header>
      <main class="body">
        <aside class="nav-pane"><actor-slot name="sidebar"></actor-slot></aside>
        <section class="content"><actor-slot name="main_panel" /></section>
      </main>
    </div>
  }

  component Badge {
    prop label: text;
    view { <span class="badge">{label}</span> }
  }

  fn double_num(x: number) -> number = x * 2;

  headless actor coordinator {
    state ticks: number = 0;
    derive doubled: number = double_num(ticks);
    action tick() {
      set ticks = ticks + 1;
    }
  }

  actor chrome {
    state title: text = "Home";
    state nav_open: bool = true;
    action toggle() {
      set nav_open = !nav_open;
    }
    view in top_bar {
      <div>
        <Badge label={title}></Badge>
        <button on:click={toggle()}>Toggle</button>
      </div>
    }
    view in sidebar {
      <nav>
        {#if nav_open}<p>{title}</p>{/if}
      </nav>
    }
  }

  actor editor {
    state content: text = "Ready";
    view in main_panel {
      <article><p>{content}</p></article>
    }
  }
}
"#;
    let program = parser::parse(source).expect("parse static layout app");
    assert_eq!(program.layout, "workspace");
    assert_eq!(program.layout_nodes.len(), 1);
    let LayoutNode::Element {
        tag,
        attributes,
        children,
        ..
    } = &program.layout_nodes[0]
    else {
        panic!("expected root layout element");
    };
    assert_eq!(tag, "div");
    assert!(attributes.contains(&("class".to_owned(), "shell".to_owned())));
    assert!(attributes.contains(&("aria-label".to_owned(), "Workspace".to_owned())));
    assert!(attributes.contains(&("data-theme".to_owned(), "light".to_owned())));
    assert_eq!(children.len(), 2);

    assert!(program.actors[0].headless);
    assert!(program.actors[0].view.is_empty());
    assert!(program.actors[0].surfaces.is_empty());
    assert_eq!(program.actors[1].surfaces.len(), 2);
    assert_eq!(program.actors[1].surfaces[0].slot, "top_bar");
    assert_eq!(program.actors[1].surfaces[1].slot, "sidebar");
    assert_eq!(program.actors[2].surfaces.len(), 1);
    assert_eq!(program.actors[2].surfaces[0].slot, "main_panel");

    let policy = policy_for(&["coordinator", "chrome", "editor"]);
    let checked = check::check(&program, &policy).expect("check static layout app");
    let artifacts = web::emit(&checked);
    let ir = ir_json(&artifacts);
    assert_eq!(
        ir["schema_version"],
        serde_json::json!(LAYOUT_SCHEMA_VERSION)
    );
    assert_eq!(ir["layout_nodes"].as_array().unwrap().len(), 1);
    assert_eq!(ir["actors"][0]["headless"], serde_json::json!(true));
    assert_eq!(ir["actors"][1]["surfaces"].as_array().unwrap().len(), 2);
    // Reactivity must collect reads from BOTH surfaces of `chrome`.
    let view_deps: Vec<&str> = ir["actors"][1]["reactivity"]["view"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(view_deps.contains(&"state:title"));
    assert!(view_deps.contains(&"state:nav_open"));

    let app_js = &artifacts.files["app.js"];
    assert!(app_js.contains("\"layout_nodes\""));
    assert!(app_js.contains("\"headless\":true"));
    assert!(app_js.contains("\"surfaces\":["));
    assert!(app_js.contains("buildLayoutTree"));
    assert!(app_js.contains("data-wodget-slot"));
    assert!(app_js.contains("refreshSurfaces"));
    assert!(!app_js.contains("innerHTML"));
}

#[test]
fn named_surfaces_without_layout_nodes_allowed_for_embed_hosts() {
    let source = r#"
app "EmbedSlots" {
  layout workspace;
  headless actor sync {
    state active: bool = true;
  }
  actor panel {
    state label: text = "Panel";
    view in host_slot_a { <p>{label}</p> }
    view in host_slot_b { <span>{label}</span> }
  }
}
"#;
    let program = parser::parse(source).expect("parse embed slots");
    let policy = policy_for(&["sync", "panel"]);
    let checked = check::check(&program, &policy).expect("check embed slots");
    let artifacts = web::emit(&checked);
    let ir = ir_json(&artifacts);
    assert_eq!(
        ir["schema_version"],
        serde_json::json!(LAYOUT_SCHEMA_VERSION)
    );
    assert!(ir.get("layout_nodes").is_none());
    assert_eq!(ir["actors"][0]["headless"], serde_json::json!(true));
    assert_eq!(ir["actors"][1]["surfaces"].as_array().unwrap().len(), 2);

    let app_js = &artifacts.files["app.js"];
    assert!(!app_js.contains("\"layout_nodes\""));
    assert!(app_js.contains("\"headless\":true"));
    assert!(app_js.contains("\"surfaces\":["));
    assert!(app_js.contains("SURFACE_MISSING"));
}

#[test]
fn slot_admission_rejects_duplicate_unknown_and_unbound_slots() {
    // 1. Duplicate actor-slot in layout
    let dup_layout = r#"
app "DupLayout" {
  layout workspace {
    <div><actor-slot name="a" /><actor-slot name="a" /></div>
  }
  actor main { view in a { <p>ok</p> } }
}
"#;
    let p = parser::parse(dup_layout).expect("parse dup layout");
    let err = check::check(&p, &policy_for(&["main"]))
        .err()
        .expect("duplicate layout slot");
    assert_eq!(err.code, "DUPLICATE_SLOT");

    // 2. Duplicate view in same slot on same actor (caught at parse)
    let dup_same_actor = r#"
app "DupSame" {
  layout workspace;
  actor main {
    view in a { <p>1</p> }
    view in a { <p>2</p> }
  }
}
"#;
    let err = parser::parse(dup_same_actor).expect_err("duplicate slot on same actor");
    assert_eq!(err.code, "DUPLICATE_SLOT");

    // 3. Duplicate view in same slot across two actors (both with and without layout_nodes)
    let dup_two_actors = r#"
app "DupTwo" {
  layout workspace;
  actor a1 { view in shared_slot { <p>1</p> } }
  actor a2 { view in shared_slot { <p>2</p> } }
}
"#;
    let p = parser::parse(dup_two_actors).expect("parse dup two");
    let err = check::check(&p, &policy_for(&["a1", "a2"]))
        .err()
        .expect("duplicate across actors");
    assert_eq!(err.code, "DUPLICATE_SLOT");

    // 4. Unknown slot bound by actor
    let unknown_slot = r#"
app "UnknownSlot" {
  layout workspace {
    <div><actor-slot name="header" /></div>
  }
  actor main {
    view in header { <p>ok</p> }
    view in ghost { <p>nope</p> }
  }
}
"#;
    let p = parser::parse(unknown_slot).expect("parse unknown slot");
    let err = check::check(&p, &policy_for(&["main"]))
        .err()
        .expect("unknown slot");
    assert_eq!(err.code, "UNKNOWN_SLOT");

    // 5. Unbound slot declared in layout
    let unbound_slot = r#"
app "UnboundSlot" {
  layout workspace {
    <div><actor-slot name="header" /><actor-slot name="footer" /></div>
  }
  actor main {
    view in header { <p>ok</p> }
  }
}
"#;
    let p = parser::parse(unbound_slot).expect("parse unbound slot");
    let err = check::check(&p, &policy_for(&["main"]))
        .err()
        .expect("unbound slot");
    assert_eq!(err.code, "UNBOUND_SLOT");

    // 6. Bare view actor in app with static layout skeleton
    let bare_in_layout = r#"
app "BareInLayout" {
  layout workspace {
    <div><actor-slot name="header" /></div>
  }
  actor a1 { view in header { <p>ok</p> } }
  actor a2 { view { <p>bare</p> } }
}
"#;
    let p = parser::parse(bare_in_layout).expect("parse bare in layout");
    let err = check::check(&p, &policy_for(&["a1", "a2"]))
        .err()
        .expect("bare view in static layout");
    assert_eq!(err.code, "UNBOUND_SLOT");
}

#[test]
fn static_layout_rejects_forbidden_tags_attrs_expressions_and_bounds() {
    let bad_cases = [
        ("expr in text", r#"<div>{x}</div>"#),
        ("if block", r#"<div>{#if true}<p>a</p>{/if}</div>"#),
        (
            "each block",
            r#"<div>{#each xs as x key x}<p>a</p>{/each}</div>"#,
        ),
        ("match block", r#"<div>{#match x}</div>"#),
        ("on directive", r#"<div on:click={go()}></div>"#),
        ("bind directive", r#"<div bind:value={x}></div>"#),
        ("dynamic attr", r#"<div class={cls}></div>"#),
        ("style attr", r#"<div style="color:red"></div>"#),
        (
            "reserved data-wodget-*",
            r#"<div data-wodget-slot="a"></div>"#,
        ),
        (
            "reserved data-actor-root",
            r#"<div data-actor-root="a"></div>"#,
        ),
        (
            "reserved data-compartment",
            r#"<div data-compartment="a"></div>"#,
        ),
        (
            "reserved data-ifc-actor",
            r#"<div data-ifc-actor="a"></div>"#,
        ),
        ("script tag", r#"<script>alert(1)</script>"#),
        ("foreignObject tag", r#"<foreignObject></foreignObject>"#),
        ("slot tag", r#"<slot></slot>"#),
        ("unknown tag", r#"<iframe class="x"></iframe>"#),
        (
            "actor-slot children",
            r#"<actor-slot name="a"><span>bad</span></actor-slot>"#,
        ),
        (
            "actor-slot text child",
            r#"<actor-slot name="a">bad</actor-slot>"#,
        ),
        ("actor-slot missing name", r#"<actor-slot />"#),
        ("actor-slot invalid name", r#"<actor-slot name="9bad" />"#),
        (
            "actor-slot overlong name",
            r#"<actor-slot name="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" />"#,
        ),
        (
            "actor-slot extra attr",
            r#"<actor-slot name="a" class="x" />"#,
        ),
    ];

    for (label, body) in bad_cases {
        let source = format!(
            r#"app "Bad" {{ layout workspace {{ {body} }} headless actor h {{ state x: number = 0; }} }}"#
        );
        assert!(
            parser::parse(&source).is_err(),
            "expected layout parse error for case `{label}`"
        );
    }

    // Bound: >64 actor slots
    let mut many_slots = String::from("<div>");
    for i in 0..65 {
        many_slots.push_str(&format!(r#"<actor-slot name="s{i}" />"#));
    }
    many_slots.push_str("</div>");
    let source = format!(
        r#"app "TooManySlots" {{ layout workspace {{ {many_slots} }} headless actor h {{ state x: number = 0; }} }}"#
    );
    assert!(
        parser::parse(&source).is_err(),
        "must reject >64 actor slots"
    );

    // Bound: depth >32
    let mut deep = String::new();
    for _ in 0..33 {
        deep.push_str("<div>");
    }
    for _ in 0..33 {
        deep.push_str("</div>");
    }
    let source = format!(
        r#"app "TooDeep" {{ layout workspace {{ {deep} }} headless actor h {{ state x: number = 0; }} }}"#
    );
    assert!(parser::parse(&source).is_err(), "must reject depth >32");

    // Bound: >512 static nodes
    let mut many_nodes = String::from("<div>");
    for _ in 0..512 {
        many_nodes.push_str("<span></span>");
    }
    many_nodes.push_str("</div>");
    let source = format!(
        r#"app "TooManyNodes" {{ layout workspace {{ {many_nodes} }} headless actor h {{ state x: number = 0; }} }}"#
    );
    assert!(
        parser::parse(&source).is_err(),
        "must reject >512 static nodes"
    );
}

#[test]
fn headless_and_mixed_view_restrictions_fail_closed() {
    let cases = [
        (
            "view in headless",
            r#"app "H1" { layout workspace; headless actor h { view { <p>no</p> } } }"#,
        ),
        (
            "named view in headless",
            r#"app "H2" { layout workspace; headless actor h { view in a { <p>no</p> } } }"#,
        ),
        (
            "ref in headless",
            r#"app "H3" { layout workspace; headless actor h { ref r: element_ref<button>; } }"#,
        ),
        (
            "refs in headless",
            r#"app "H4" { layout workspace; headless actor h { refs r: element_ref<button> keyed text; } }"#,
        ),
        (
            "interaction in headless",
            r#"app "H5" { layout workspace; headless actor h { action drop_it(a: text, b: text) {} interaction d { source text; target text; drop drop_it; } } }"#,
        ),
        (
            "mix bare then named",
            r#"app "M1" { layout workspace; actor a { view { <p>1</p> } view in s { <p>2</p> } } }"#,
        ),
        (
            "mix named then bare",
            r#"app "M2" { layout workspace; actor a { view in s { <p>1</p> } view { <p>2</p> } } }"#,
        ),
    ];
    for (label, source) in cases {
        assert!(
            parser::parse(source).is_err(),
            "expected parse error for case `{label}`"
        );
    }
}

#[test]
fn flow_contract_traverses_named_surface_views() {
    let source = r#"
app "SurfaceFlow" {
  layout workspace {
    <div>
      <actor-slot name="input_slot" />
      <actor-slot name="action_slot" />
    </div>
  }
  capability send_out mutation (text) -> text;
  actor multi {
    uses send_out;
    state draft: text = "";
    action submit() {
      await send_out(draft);
    }
    view in input_slot {
      <input type="text" input="user_entry" bind:value={draft}>
    }
    view in action_slot {
      <button on:click={submit()}>Send</button>
    }
  }
}
"#;
    let program = parser::parse(source).expect("parse flow surface app");
    let policy: Policy = serde_json::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "providers": {
            "send_out": { "transport": "json", "path": "/demo-api/send_out" }
        },
        "operations": {
            "send_out": { "kind": "mutation", "input": "text", "output": "text", "binding": "send_out" }
        },
        "actors": { "multi": { "reads": [], "uses": ["send_out"] } }
    }))
    .expect("valid policy");

    let contract_json = serde_json::json!({
        "schema_version": 1,
        "nodes": [
            {
                "id": "src",
                "kind": "source",
                "endpoint": { "kind": "user_input", "input": "actor:multi/user_entry", "field_path": [] }
            },
            {
                "id": "sink",
                "kind": "sink",
                "endpoint": { "kind": "capability_argument", "capability": "send_out", "field_path": [] }
            }
        ],
        "edges": [
            { "id": "forbid_leak", "from": "src", "to": "sink", "label": "forbid" }
        ]
    })
    .to_string();
    let contract =
        wodget::flow_contract::Contract::from_boundary(Some(&contract_json)).expect("contract");

    let failure = check::check_profile_with_contract(
        &program,
        &policy,
        web::profile::Profile::Uix1,
        check::ContractOptions {
            contract: &contract,
            limits: wodget::flow_contract::analysis::Limits::default(),
        },
    )
    .err()
    .expect("flow contract must detect forbidden flow from input site in named surface");
    assert_eq!(failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION");
    let report = failure
        .report
        .expect("contract violation report should be present");
    assert!(report.status.is_none());
    assert!(
        report.rules.iter().any(|r| {
            r.id == "forbid_leak" && r.status == wodget::flow_contract::RuleStatus::Violated
        }),
        "expected forbid_leak rule to be violated across named surfaces, got: {:?}",
        report.rules
    );
}

#[test]
fn pn_layout_schema_version_constant_and_headless_with_named_surface_work() {
    assert_eq!(LAYOUT_SCHEMA_VERSION, 60);
    assert_eq!(PN_LAYOUT_SCHEMA_VERSION, 61);

    let source = r#"
app "PnLayout" {
  layout workspace;
  capability fetch_item query (text) -> text;
  headless actor worker {
    state count: number = 0;
  }
  actor viewer {
    uses fetch_item;
    resource item: text = fetch_item("k");
    view in slot_main {
      <p>{value_or(item.data, "")}</p>
    }
  }
}
"#;
    let program = parser::parse(source).expect("parse pn layout");
    let policy: Policy = serde_json::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "providers": {
            "p": { "transport": "json", "path": "/demo-api/items" }
        },
        "operations": {
            "fetch_item": { "kind": "query", "input": "text", "output": "text", "binding": "p" }
        },
        "actors": {
            "worker": { "reads": [], "uses": [] },
            "viewer": { "reads": [], "uses": ["fetch_item"] }
        }
    }))
    .expect("valid pn policy");
    let checked = check::check(&program, &policy).expect("check layout program");
    let artifacts = web::emit(&checked);
    let ir = ir_json(&artifacts);
    assert_eq!(
        ir["schema_version"],
        serde_json::json!(LAYOUT_SCHEMA_VERSION)
    );
    assert_eq!(ir["actors"][0]["headless"], serde_json::json!(true));
    assert_eq!(ir["actors"][1]["surfaces"][0]["slot"], "slot_main");

    let static_artifacts =
        web::static_execution::emit(&checked, None).expect("static execution emit");
    let static_js = &static_artifacts.files["app.js"];
    assert!(static_js.contains("staticActors"));
    assert!(static_js.contains("buildLayoutTree"));
    assert!(static_js.contains("refreshSurfaces"));
    assert!(!static_js.contains("new Compartment("));
}

#[test]
fn formatter_roundtrips_static_layout_and_named_surface_views() {
    let source = r#"app "FmtLayout" {
  layout workspace {
    <div class="shell"><header><actor-slot name="top_bar" /></header><main><actor-slot name="style" /></main></div>
  }
  style {
    .shell { display: grid; }
  }
  actor chrome {
    state label: text = "Hi";
    view in top_bar { <header><p>{label}</p></header> }
    view in style { <section><span>{label}</span></section> }
  }
}"#;
    let formatted = wodget::language::formatter::format(source).expect("format layout/surface app");
    assert!(formatted.contains("layout workspace {"));
    assert!(formatted.contains(r#"<actor-slot name="top_bar" />"#));
    assert!(formatted.contains("view in top_bar {"));
    assert!(formatted.contains("view in style {"));
    assert!(formatted.contains(".shell {\n"));
    let second =
        wodget::language::formatter::format(&formatted).expect("idempotent second format pass");
    assert_eq!(formatted, second);

    // Also verify `layout style { ... }` is routed to template::format, not style::format.
    let layout_named_style = r#"app "FmtStyleLayout" {
  layout style { <div><actor-slot name="main" /></div> }
  actor a { view in main { <p>ok</p> } }
}"#;
    let fmt2 =
        wodget::language::formatter::format(layout_named_style).expect("format layout named style");
    assert_eq!(
        fmt2,
        wodget::language::formatter::format(&fmt2).expect("idempotent layout style")
    );
}

#[test]
fn check_ids_scoped_per_surface_allows_same_id_across_surfaces_and_rejects_within_surface() {
    let across_surfaces = r#"
app "PerSurfaceIds" {
  layout workspace {
    <div><actor-slot name="left" /><actor-slot name="right" /></div>
  }
  actor panel {
    view in left { <div id="box"><p>L</p></div> }
    view in right { <div id="box"><p>R</p></div> }
  }
}
"#;
    let program = parser::parse(across_surfaces).expect("parse across surfaces");
    let panel_policy = policy_for(&["panel"]);
    let checked = check::check(&program, &panel_policy)
        .expect("same id in distinct surfaces must be allowed");
    let artifacts = web::emit(&checked);
    assert!(artifacts.files["app.js"].contains("refreshSurfaces"));

    let dup_in_same_surface = r#"
app "DupSameSurfaceId" {
  layout workspace {
    <div><actor-slot name="left" /></div>
  }
  actor panel {
    view in left { <div id="dup">1</div><div id="dup">2</div> }
  }
}
"#;
    let program = parser::parse(dup_in_same_surface).expect("parse dup same surface");
    let err = check::check(&program, &policy_for(&["panel"]))
        .err()
        .expect("duplicate id within same surface must fail");
    assert!(
        err.code.contains("ID") || err.message.contains("duplicate"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn validate_layout_enforces_surface_bounds_and_synthetic_slot_collision() {
    // 1. >64 surfaces on a single actor rejected at check time.
    let mut surfaces_src = String::new();
    for i in 0..65 {
        surfaces_src.push_str(&format!("    view in s_{i} {{ <p>{i}</p> }}\n"));
    }
    let too_many_surfaces = format!(
        "app \"TooMany\" {{\n  layout workspace;\n  actor big {{\n{surfaces_src}  }}\n}}\n"
    );
    let program = parser::parse(&too_many_surfaces).expect("parse 65 surfaces");
    let err = check::check(&program, &policy_for(&["big"]))
        .err()
        .expect(">64 surfaces on one actor must be rejected");
    assert_eq!(err.code, "LAYOUT_LIMIT");

    // 2. Bare-view actor 0 synthetic slot `a0` collides with named surface `view in a0`.
    let collide_a0 = r#"
app "CollideA0" {
  layout workspace;
  actor bare_first { view { <p>bare</p> } }
  actor named_second { view in a0 { <p>collision</p> } }
}
"#;
    let p = parser::parse(collide_a0).expect("parse collide a0");
    let err = check::check(&p, &policy_for(&["bare_first", "named_second"]))
        .err()
        .expect("a0 collision must be rejected");
    assert_eq!(err.code, "DUPLICATE_SLOT");

    // 3. Reverse order: named surface `view in a1` before bare-view actor 1.
    let collide_a1 = r#"
app "CollideA1" {
  layout workspace;
  actor named_first { view in a1 { <p>collision</p> } }
  actor bare_second { view { <p>bare</p> } }
}
"#;
    let p = parser::parse(collide_a1).expect("parse collide a1");
    let err = check::check(&p, &policy_for(&["named_first", "bare_second"]))
        .err()
        .expect("reverse-order a1 collision must be rejected");
    assert_eq!(err.code, "DUPLICATE_SLOT");
}

#[test]
fn cross_surface_anchor_cycle_is_rejected_statically() {
    let source = r#"
app "CrossSurfaceCycle" {
  layout workspace {
    <div><actor-slot name="left" /><actor-slot name="right" /></div>
  }
  actor main {
    state open: bool = true;
    ref r1: element_ref<element>;
    ref r2: element_ref<element>;
    view in left {
      <div anchor={r2} popover={open}><span ref={r1}>A</span></div>
    }
    view in right {
      <div anchor={r1} popover={open}><span ref={r2}>B</span></div>
    }
  }
}
"#;
    let program = parser::parse(source).expect("parse cross-surface anchor cycle");
    let err = check::check_profile(
        &program,
        &policy_for(&["main"]),
        web::profile::Profile::Uix1,
    )
    .err()
    .expect("cross-surface anchor cycle must fail check");
    assert!(
        err.message.contains("anchor relationship cycle"),
        "expected anchor cycle diagnostic, got: {err:?}"
    );
}

#[test]
fn static_layout_rejects_empty_block_overlong_attrs_and_control_chars() {
    // 1. Empty `layout workspace {}` and whitespace-only block.
    for empty in [
        r#"app "E1" { layout workspace {} headless actor h { state x: number = 0; } }"#,
        r#"app "E2" { layout workspace {   } headless actor h { state x: number = 0; } }"#,
    ] {
        let err = parser::parse(empty).expect_err("empty layout block must be rejected");
        assert_eq!(err.code, "PARSE");
    }

    // 2. Attribute exceeding `limits::attribute_bytes()`.
    let big = "a".repeat(wodget::limits::attribute_bytes() + 1);
    let big_attr = format!(
        r#"app "BigAttr" {{ layout workspace {{ <div class="{big}"><actor-slot name="s" /></div> }} actor a {{ view in s {{ <p>ok</p> }} }} }}"#
    );
    assert!(
        parser::parse(&big_attr).is_err(),
        "overlong layout attribute must be rejected"
    );

    // 3. Raw ASCII control character in layout attribute and in layout text.
    let ctrl_attr = "app \"CtrlA\" { layout workspace { <div class=\"ok\x07\"><actor-slot name=\"s\" /></div> } actor a { view in s { <p>ok</p> } } }";
    assert!(
        parser::parse(ctrl_attr).is_err(),
        "control char in layout attribute must be rejected"
    );
    let ctrl_text = "app \"CtrlT\" { layout workspace { <div>hi\x07<actor-slot name=\"s\" /></div> } actor a { view in s { <p>ok</p> } } }";
    assert!(
        parser::parse(ctrl_text).is_err(),
        "control char in layout text must be rejected"
    );
}

#[test]
fn classic_web_multi_surface_runtime_emits_parity_hooks_and_per_surface_paths() {
    let source = r#"
app "ClassicMultiParity" {
  layout workspace {
    <div><actor-slot name="left" /><actor-slot name="right" /></div>
  }
  actor main {
    state open: bool = false;
    state pick: option<text> = null;
    ref anchor_btn: element_ref<focusable>;
    view in left {
      <div>
        <button ref={anchor_btn}>Trigger</button>
        <input type="radio" group="g" option={"a"} bind:selected={pick}>
      </div>
    }
    view in right {
      <div anchor={anchor_btn} popover={open}><p>{value_or(pick, "")}</p></div>
    }
  }
}
"#;
    let program = parser::parse(source).expect("parse multi-surface anchor app");
    let main_policy = policy_for(&["main"]);
    let checked = check::check_profile(&program, &main_policy, web::profile::Profile::Uix1)
        .expect("check uix1 multi-surface app");
    let artifacts = web::emit(&checked);
    let app_js = &artifacts.files["app.js"];

    // Per-surface `$path` initialization in `$slots` (JSON-escaped inside actor `code`).
    assert!(app_js.contains(r#"$path:\"/s0\""#));
    assert!(app_js.contains(r#"$path:\"/s1\""#));

    // Shared `actorRoots`/`actorOwns` helpers and multi-surface recovery/reference/native hooks.
    assert!(app_js.contains("function actorRoots(a)"));
    assert!(app_js.contains("function actorOwns(a,el)"));
    assert!(app_js.contains("function surfaceTarget(a,r)"));
    assert!(app_js.contains("const existing=a.frames||a.frame"));
    assert!(app_js.contains("const scopePrefix=a.roots?'s'+si+'-':''"));
    assert!(app_js.contains("a.errorElement?.remove()"));

    // Anchor post-commit resolution runs inside `refreshSurfaces` as well as `refresh`.
    let rs_start = app_js
        .find("function refreshSurfaces(a)")
        .expect("refreshSurfaces");
    let rs_end = app_js[rs_start..]
        .find("\nfunction refresh(a){")
        .expect("end of refreshSurfaces");
    let rs_body = &app_js[rs_start..rs_start + rs_end];
    assert!(
        rs_body.contains("anchorResolve(r);anchorRetry(r);"),
        "refreshSurfaces must run post-commit anchor resolution"
    );

    // Embedded mode checks HTMLElement + isConnected + childNodes.length + pnMountedRoots + SURFACE_NESTING with root.
    let embed_source = r#"
app "EmbedParity" {
  layout workspace;
  actor bare { view { <p>bare</p> } }
  actor multi {
    view in slot_x { <p>x</p> }
    view in slot_y { <p>y</p> }
  }
}
"#;
    let ep = parser::parse(embed_source).expect("parse embed parity");
    let embed_policy = policy_for(&["bare", "multi"]);
    let inputs = wodget::providers::neutral::admission::Inputs::parse(
        r#"{"schema_version":1,"contracts":{},"bindings":{}}"#,
    )
    .expect("empty pn inputs");
    let approval = wodget::providers::neutral::admission::parse_policy(
        r#"{"schema_version":2,"bindings":{},"actors":{}}"#,
    )
    .expect("empty pn approval");
    let ec = wodget::providers::neutral::admission::check(
        &ep,
        &embed_policy,
        web::profile::Profile::Uix1,
        &inputs,
        &approval,
    )
    .expect("check embed parity");
    let embed_artifacts = web::embed::emit(&ec).expect("emit embed bundle");
    let app_mjs = &embed_artifacts.files["app.mjs"];
    assert!(app_mjs.contains("const pnMountedSurfaces=[]"));
    assert!(app_mjs.contains("pnMountedRoots.set(entry.el,reservation)"));
    assert!(app_mjs.contains(
        "if(!(el instanceof HTMLElement)||!el.isConnected||el.childNodes.length)fail('PN_ROOT')"
    ));
    assert!(
        app_mjs
            .contains("const containers=usesRoot?[...bound.map(b=>b.el),root]:bound.map(b=>b.el)")
    );
}

#[test]
fn migration_source_rewrite_traverses_named_surface_views() {
    let source = r#"
app "MigrateSurface" {
  layout workspace {
    <div><actor-slot name="nav" /></div>
  }
  capability go_ext mutation (text) -> text;
  actor main {
    uses go_ext;
    state note: text private = "";
    view in nav {
      <a external:go_ext={"https://example.com"}>Docs</a>
    }
  }
}
"#;
    let outcome = wodget::migration::source(source).expect("rewrite surface source");
    assert!(
        outcome
            .report
            .former_gates
            .iter()
            .any(|g| g.name == "go_ext" && g.effect == Some("external_open")),
        "expected external_open gate from named surface, got: {:?}",
        outcome.report.former_gates
    );
}

#[test]
fn classic_web_multi_surface_shares_budgets_and_retains_all_surfaces() {
    // 1. Multi-surface drag app: shared renderBudget/dragBudget/readerBudget/editorBudget
    //    and single contentRetain(a,preparation,vs) outside the per-surface loop.
    let drag_source = r#"
app "MultiSurfaceBudgets" {
  layout workspace {
    <div><actor-slot name="left" /><actor-slot name="right" /></div>
  }
  actor main {
    interaction transfer {
      source text;
      target text;
      placement container;
      keyboard linear-horizontal;
      accept(item, destination) = item != destination;
      drop moved;
    }
    action moved(item: text, destination: text) {}
    view in left {
      <div drag:surface={transfer}>
        <section drag:target={transfer} drag:key={"t1"} drag:value={"t1"} drag:label={"Target 1"}>
          <button drag:source={transfer} drag:key={"s1"} drag:value={"s1"} drag:label={"Source 1"}>Move 1</button>
        </section>
      </div>
    }
    view in right {
      <div drag:surface={transfer}>
        <section drag:target={transfer} drag:key={"t2"} drag:value={"t2"} drag:label={"Target 2"}>
          <button drag:source={transfer} drag:key={"s2"} drag:value={"s2"} drag:label={"Source 2"}>Move 2</button>
        </section>
      </div>
    }
  }
}
"#;
    let program = parser::parse(drag_source).expect("parse multi-surface drag app");
    let main_policy = policy_for(&["main"]);
    let checked = check::check_profile(&program, &main_policy, web::profile::Profile::Uix1)
        .expect("check multi-surface drag app");
    let app_js = web::emit(&checked).files["app.js"].clone();

    // Shared validator signature keeps default budget for legacy single-view refresh(a).
    assert!(
        app_js.contains("function validateDragPlan(a,nodes,v,budget={surfaces:0})"),
        "validateDragPlan must accept optional shared budget"
    );
    assert!(
        app_js.contains("if(++budget.surfaces>"),
        "validateDragPlan must increment budget.surfaces"
    );

    let rs_start = app_js
        .find("function refreshSurfaces(a)")
        .expect("refreshSurfaces");
    let rs_end = app_js[rs_start..]
        .find("\nfunction refresh(a){")
        .expect("end of refreshSurfaces");
    let rs_body = &app_js[rs_start..rs_start + rs_end];

    // P1 #2: One shared renderBudget across all surfaces, plus shared drag/reader/editor budgets.
    assert!(
        rs_body.contains("const renderBudget={n:0,actor:a};"),
        "refreshSurfaces must allocate a single renderBudget"
    );
    assert!(
        rs_body.contains(
            "a.config.surfaces.map((s,i)=>values(rawSurfaces[i],s.descriptors,renderBudget,a.nextInstances))"
        ),
        "refreshSurfaces must pass shared renderBudget to values()"
    );
    assert!(
        !rs_body.contains("values(rawSurfaces[i],s.descriptors,{n:0,actor:a}"),
        "refreshSurfaces must not reset render budget per surface"
    );
    assert!(
        rs_body.contains(
            "const dragBudget={surfaces:0},readerBudget={count:0,total:0},editorBudget={count:0};"
        ),
        "refreshSurfaces must allocate shared drag/reader/editor budgets before surface loop"
    );
    assert!(
        rs_body.contains(
            "validateDragPlan(a,s.template,v,dragBudget);validateDocumentReaders(a,s.template,v,readerBudget);validateDocumentEditors(a,s.template,v,editorBudget);"
        ),
        "refreshSurfaces must pass shared budgets to all per-surface validators"
    );

    // P1 #3: contentRetain runs ONCE over the full `vs` array outside the surface loop.
    assert_eq!(
        rs_body.matches("contentRetain(a,preparation,vs);").count(),
        1,
        "refreshSurfaces must retain all surfaces together via contentRetain(a,preparation,vs)"
    );
    assert!(
        !rs_body.contains("contentRetain(a,preparation,v);"),
        "refreshSurfaces must not overwrite preparation retention per surface"
    );
    let retain_pos = rs_body
        .find("contentRetain(a,preparation,vs);")
        .expect("contentRetain(a,preparation,vs)");
    let loop_pos = rs_body
        .find("for(let i=0;i<a.config.surfaces.length;i++)")
        .expect("surface validation loop");
    assert!(
        retain_pos < loop_pos,
        "contentRetain(a,preparation,vs) must run before the per-surface loop"
    );

    // 2. Document editor + reader (v1) + reader v2 shared budget signatures.
    let editor_src = include_str!("../examples/uix-document-editor.wodget");
    let editor_policy: Policy =
        serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json"))
            .expect("editor policy");
    let editor_prog = parser::parse(editor_src).expect("parse editor example");
    let editor_checked =
        check::check_profile(&editor_prog, &editor_policy, web::profile::Profile::Uix1)
            .expect("check editor example");
    let editor_js = &web::emit(&editor_checked).files["app.js"];
    assert!(
        editor_js
            .contains("function validateDocumentReaders(a,nodes,values,budget={count:0,total:0})"),
        "validateDocumentReaders must accept optional shared budget"
    );
    assert!(
        editor_js.contains("if(++budget.count>")
            && editor_js.contains("(budget.total+=snapshot.node_count)>"),
        "validateDocumentReaders must accumulate into budget.count and budget.total"
    );
    assert!(
        editor_js.contains("function validateDocumentEditors(a,nodes,values,budget={count:0})"),
        "validateDocumentEditors must accept optional shared budget"
    );
    assert!(
        editor_js.contains("if(++budget.count>8)fail('DOCUMENT_EDITOR_LIMIT')"),
        "validateDocumentEditors must increment budget.count"
    );

    // 3. Document reader v2 with multi-surface layout shares readerBudget across surfaces.
    let v2_src = include_str!("../examples/document-interaction.wodget").replacen(
        "    view {\n      <section class=\"documents\">",
        "    view in doc_slot {\n      <section class=\"documents\">",
        1,
    );
    let files = [
        ("examples/document-interaction.wodget".into(), v2_src),
        (
            "libraries/ui/anchored-popover.wodget".into(),
            include_str!("../libraries/ui/anchored-popover.wodget").into(),
        ),
    ]
    .into_iter()
    .collect();
    let v2_prog = wodget::modules::link("examples/document-interaction.wodget", &files)
        .expect("link multi-surface v2 reader")
        .program;
    let v2_policy: Policy =
        serde_json::from_str(include_str!("../examples/document-interaction-policy.json"))
            .expect("v2 policy");
    let v2_checked = check::check_profile(&v2_prog, &v2_policy, web::profile::Profile::Uix1)
        .expect("check multi-surface v2 reader");
    let v2_js = &web::emit(&v2_checked).files["app.js"];
    assert!(
        v2_js.contains("validateDocumentReaderV2Plan(a,nodes,values,budget);"),
        "multi-surface v2 reader must forward shared budget object"
    );
    assert!(
        v2_js.contains(
            "function validateDocumentReaderV2Plan(actor,nodes,values,budget={count:0,total:0})"
        ),
        "multi-surface validateDocumentReaderV2Plan must accept shared budget"
    );
    assert!(
        v2_js.contains("if(++budget.count>")
            && v2_js.contains("(budget.total+=plan.snapshot.node_count)>"),
        "multi-surface validateDocumentReaderV2Plan must accumulate into budget.count and budget.total"
    );
}

#[test]
fn classic_web_standalone_and_embed_implicit_slot_mounting_and_fail_closed_guards() {
    let source = r#"
app "ImplicitSlots" {
  layout workspace;
  actor panel {
    state label: text = "Ready";
    view in slot_a { <p>{label}</p> }
    view in slot_b { <span>{label}</span> }
  }
}
"#;
    let program = parser::parse(source).expect("parse implicit slots");
    let policy = policy_for(&["panel"]);
    let checked = check::check(&program, &policy).expect("check implicit slots");

    // Standalone Classic Web bundle: creates <div data-wodget-slot="..."> in root when !hasLayout,
    // deduplicates via !layoutSlots.has(s.slot), never references `admitted`, and keeps SURFACE_MISSING.
    let app_js = &web::emit(&checked).files["app.js"];
    let init_start = app_js
        .find("function initLayoutSlots()")
        .expect("standalone initLayoutSlots");
    let init_end = app_js[init_start..]
        .find("\nfunction startActor(")
        .expect("end of standalone initLayoutSlots");
    let init_body = &app_js[init_start..init_start + init_end];

    assert!(init_body.contains(
        "const hasLayout=Array.isArray(program.layout_nodes)&&program.layout_nodes.length>0;"
    ));
    assert!(
        init_body.contains("if(!hasLayout){"),
        "standalone initLayoutSlots must create implicit slots when layout_nodes is absent"
    );
    assert!(
        !init_body.contains("admitted"),
        "standalone initLayoutSlots must not reference embed-only `admitted`"
    );
    assert!(
        init_body.contains("if(!layoutSlots.has(s.slot)){"),
        "standalone implicit slot creation must deduplicate slots"
    );
    assert!(
        init_body.contains("el.setAttribute('data-wodget-slot',s.slot);"),
        "standalone implicit slots must set data-wodget-slot"
    );
    assert!(
        init_body.contains("root.append(el);") && init_body.contains("layoutSlots.set(s.slot,el);"),
        "standalone implicit slots must append to root and register in layoutSlots"
    );
    assert!(
        init_body.contains("if(!layoutSlots.has(s.slot))fail('SURFACE_MISSING');"),
        "initLayoutSlots must still fail closed with SURFACE_MISSING when layout_nodes omits a slot"
    );

    // Embedded Classic Web bundle: creates implicit slots only when !hasLayout && !admitted?.surfaces,
    // failing closed with SURFACE_MISSING whenever layout_nodes or admitted.surfaces omits a slot.
    let inputs = wodget::providers::neutral::admission::Inputs::parse(
        r#"{"schema_version":1,"contracts":{},"bindings":{}}"#,
    )
    .expect("empty pn inputs");
    let approval = wodget::providers::neutral::admission::parse_policy(
        r#"{"schema_version":2,"bindings":{},"actors":{}}"#,
    )
    .expect("empty pn approval");
    let ec = wodget::providers::neutral::admission::check(
        &program,
        &policy,
        web::profile::Profile::Uix1,
        &inputs,
        &approval,
    )
    .expect("check embed implicit slots");
    let app_mjs = &web::embed::emit(&ec).expect("emit embed bundle").files["app.mjs"];
    let e_start = app_mjs
        .find("function initLayoutSlots()")
        .expect("embed initLayoutSlots");
    let e_end = app_mjs[e_start..]
        .find("\nfunction startActor(")
        .expect("end of embed initLayoutSlots");
    let e_body = &app_mjs[e_start..e_start + e_end];

    assert!(
        e_body.contains("if(!hasLayout&&!admitted?.surfaces){"),
        "embed initLayoutSlots must only create implicit slots when both layout_nodes and admitted.surfaces are absent"
    );
    assert!(
        e_body.contains("if(!Object.hasOwn(admitted.surfaces,s.slot))fail('SURFACE_MISSING');"),
        "embed initLayoutSlots must fail closed when admitted.surfaces omits a declared slot"
    );
    assert!(
        e_body.contains("if(!layoutSlots.has(s.slot))fail('SURFACE_MISSING');"),
        "embed initLayoutSlots must fail closed when layout_nodes omits a declared slot"
    );
}
