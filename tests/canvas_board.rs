//! Integration tests for the interactive spatial `canvas_board` (`B19`) host view
//! adapter and upgraded `canvas_points` (`B19`) adapter across Classic Web
//! (`compile-web`), WebAssembly (`compile-wasm`), fail-closed schema/config
//! admission, tree-shaking, and flow-contract enforcement.

use serde_json::{Value, json};
use wodget::{
    check::{self, ContractOptions, Policy},
    flow_contract::{Contract, RuleStatus, vocabulary::DependencyKind},
    parser,
    wasm::{WasmEmitOptions, compile_wasm},
    web::{self, profile::Profile},
};

const CANVAS_BOARD_SOURCE: &str = r##"
app "Whiteboard Demo" {
  layout stack;

  record BoardNode {
    id: text;
    kind: text;
    title: text;
    body: text;
    x: number;
    y: number;
    w: number;
    h: number;
    color: text;
  }

  record BoardEdge {
    id: text;
    from_id: text;
    to_id: text;
    label: text;
    dashed: bool;
  }

  record BoardScene {
    nodes: list<BoardNode>;
    edges: list<BoardEdge>;
    selected_id: text;
    selected_edge_id: text;
    tool: text;
    snap_grid: bool;
    show_grid: bool;
    command: text;
    command_seq: number;
  }

  record BoardEvent {
    kind: text;
    node_id: text;
    target_id: text;
    edge_id: text;
    text_val: text;
    x: number;
    y: number;
    w: number;
    h: number;
    zoom: number;
  }

  capability board view(BoardScene) -> BoardEvent;

  actor main {
    uses board;
    state selected: text = "n1";
    state note_x: number = 80;
    state note_y: number = 80;

    action handle_board(ev: BoardEvent) {
      if (ev.kind == "select") {
        set selected = ev.node_id;
      } else {
        if (ev.kind == "move_node") {
          set selected = ev.node_id;
          set note_x = ev.x;
          set note_y = ev.y;
        }
      }
    }

    view {
      <section>
        <host capability="board" value={BoardScene {
          nodes: [
            BoardNode {
              id: "n1",
              kind: "sticky",
              title: "Architecture",
              body: "Confined B19 whiteboard",
              x: note_x,
              y: note_y,
              w: 180,
              h: 110,
              color: "#fef08a"
            },
            BoardNode {
              id: "n2",
              kind: "card",
              title: "Broker",
              body: "Zero network egress",
              x: 320,
              y: 120,
              w: 190,
              h: 110,
              color: "#12786a"
            }
          ],
          edges: [
            BoardEdge {
              id: "e1",
              from_id: "n1",
              to_id: "n2",
              label: "typed",
              dashed: false
            }
          ],
          selected_id: selected,
          selected_edge_id: "",
          tool: "select",
          snap_grid: true,
          show_grid: true,
          command: "",
          command_seq: 0
        }} on:event={handle_board(event)}></host>
      </section>
    }
  }
}
"##;

fn canvas_board_policy_json(configuration: Option<Value>) -> Value {
    let mut provider = json!({
        "transport": "host",
        "adapter": "canvas_board"
    });
    if let Some(cfg) = configuration {
        provider["configuration"] = cfg;
    }
    json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "BoardNode": {
                "id": "text",
                "kind": "text",
                "title": "text",
                "body": "text",
                "x": "number",
                "y": "number",
                "w": "number",
                "h": "number",
                "color": "text"
            },
            "BoardEdge": {
                "id": "text",
                "from_id": "text",
                "to_id": "text",
                "label": "text",
                "dashed": "bool"
            },
            "BoardScene": {
                "nodes": { "list": { "record": "BoardNode" } },
                "edges": { "list": { "record": "BoardEdge" } },
                "selected_id": "text",
                "selected_edge_id": "text",
                "tool": "text",
                "snap_grid": "bool",
                "show_grid": "bool",
                "command": "text",
                "command_seq": "number"
            },
            "BoardEvent": {
                "kind": "text",
                "node_id": "text",
                "target_id": "text",
                "edge_id": "text",
                "text_val": "text",
                "x": "number",
                "y": "number",
                "w": "number",
                "h": "number",
                "zoom": "number"
            }
        },
        "actors": {
            "main": {
                "reads": [],
                "uses": ["board"]
            }
        },
        "operations": {
            "board": {
                "binding": "board",
                "kind": "view",
                "input": { "record": "BoardScene" },
                "output": { "record": "BoardEvent" }
            }
        },
        "providers": {
            "board": provider
        }
    })
}

fn parse_policy(value: Value) -> Policy {
    Policy::from_json(&value.to_string()).expect("policy json must parse")
}

#[test]
fn canvas_board_admits_and_emits_classic_and_wasm_cleanly() {
    let policy = parse_policy(canvas_board_policy_json(None));
    let program = parser::parse(CANVAS_BOARD_SOURCE).expect("parse source");
    let checked = check::check_profile(&program, &policy, Profile::Uix1)
        .expect("canvas_board should admit cleanly");

    // 1. Classic Web emission & Oxc parse verification
    let web_artifacts = web::emit(&checked);
    let classic_js = web_artifacts.files.get("app.js").expect("app.js present");
    assert!(
        classic_js.contains("canvas_board:{validate("),
        "Classic app.js must include canvas_board adapter"
    );
    assert!(
        !classic_js.contains("tile_map:{validate("),
        "Classic app.js must tree-shake unused tile_map adapter"
    );
    assert!(
        !classic_js.contains("force_graph:{validate("),
        "Classic app.js must tree-shake unused force_graph adapter"
    );
    let allocator = oxc_allocator::Allocator::default();
    let parsed_classic =
        oxc_parser::Parser::new(&allocator, classic_js, oxc_span::SourceType::cjs()).parse();
    assert!(
        parsed_classic.errors.is_empty(),
        "Classic app.js with canvas_board failed JS parse: {:?}",
        parsed_classic.errors
    );

    // 2. WASM emission + manifest feature flag + fetch-free classification
    let wasm = compile_wasm(
        CANVAS_BOARD_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions::default(),
    )
    .expect("compile_wasm canvas_board");
    let has_adapter = |name: &str| {
        wasm.dom_shell_mjs.contains(&format!("'{name}'"))
            || wasm.dom_shell_mjs.contains(&format!("\"{name}\""))
            || wasm.dom_shell_mjs.contains(&format!("`{name}`"))
    };
    assert!(has_adapter("canvas_board"));
    assert!(!has_adapter("canvas_points"));
    assert!(!has_adapter("tile_map"));
    assert!(!has_adapter("force_graph"));
    assert!(wasm.manifest.dom_shell_features.has_canvas_board);
    assert!(!wasm.manifest.dom_shell_features.has_canvas);
    assert!(wasm.manifest.img_origins.is_empty());
    let manifest: Value = serde_json::from_str(&wasm.manifest_json).expect("parse manifest_json");
    assert_eq!(
        manifest["fetch_profile"]["status"],
        json!("applicable_conditional"),
        "zero-network canvas_board must remain fetch-free (applicable_conditional)"
    );
}

#[test]
fn upgraded_canvas_points_parses_cleanly_in_classic_and_wasm() {
    let source = r##"
app "Scatter Demo" {
  layout stack;
  record CanvasPoint { id: text; label: text; x: number; y: number; }
  record CanvasScene { points: list<CanvasPoint>; selected: text; }
  record CanvasPick { id: text; }
  capability plot view(CanvasScene) -> CanvasPick;
  actor main {
    uses plot;
    state selected: text = "p1";
    action pick(id: text) { set selected = id; }
    view {
      <host capability="plot" value={CanvasScene {
        points: [CanvasPoint { id: "p1", label: "Alpha", x: 25, y: 40 }],
        selected: selected
      }} on:event={pick(event.id)}></host>
    }
  }
}
"##;
    let policy = parse_policy(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "CanvasPoint": { "id": "text", "label": "text", "x": "number", "y": "number" },
            "CanvasScene": {
                "points": { "list": { "record": "CanvasPoint" } },
                "selected": "text"
            },
            "CanvasPick": { "id": "text" }
        },
        "actors": { "main": { "reads": [], "uses": ["plot"] } },
        "operations": {
            "plot": {
                "binding": "plot",
                "kind": "view",
                "input": { "record": "CanvasScene" },
                "output": { "record": "CanvasPick" }
            }
        },
        "providers": {
            "plot": { "transport": "host", "adapter": "canvas_points" }
        }
    }));
    let program = parser::parse(source).expect("parse scatter source");
    let checked = check::check_profile(&program, &policy, Profile::Uix1).expect("check scatter");
    let web_artifacts = web::emit(&checked);
    let classic_js = web_artifacts.files.get("app.js").expect("app.js");
    assert!(classic_js.contains("canvas_points:{validate("));
    assert!(!classic_js.contains("canvas_board:{validate("));
    let allocator = oxc_allocator::Allocator::default();
    let parsed =
        oxc_parser::Parser::new(&allocator, classic_js, oxc_span::SourceType::cjs()).parse();
    assert!(
        parsed.errors.is_empty(),
        "Classic app.js with upgraded canvas_points failed JS parse: {:?}",
        parsed.errors
    );
    let wasm = compile_wasm(source, &policy, Profile::Uix1, &WasmEmitOptions::default())
        .expect("compile_wasm scatter");
    assert!(wasm.manifest.dom_shell_features.has_canvas);
    assert!(!wasm.manifest.dom_shell_features.has_canvas_board);
}

#[test]
fn canvas_board_rejects_configuration_and_invalid_schema() {
    let program = parser::parse(CANVAS_BOARD_SOURCE).expect("parse source");
    let cfg_policy = parse_policy(canvas_board_policy_json(Some(json!({ "extra": true }))));
    let err = check::check_profile(&program, &cfg_policy, Profile::Uix1)
        .err()
        .expect("canvas_board must reject unexpected configuration");
    assert_eq!(err.code, "PROVIDER_BINDING");

    let bad_source = CANVAS_BOARD_SOURCE
        .replace("    color: text;\n", "")
        .replace(
            "              h: 110,\n              color: \"#fef08a\"\n",
            "              h: 110\n",
        )
        .replace(
            "              h: 110,\n              color: \"#12786a\"\n",
            "              h: 110\n",
        );
    let mut bad_policy_json = canvas_board_policy_json(None);
    bad_policy_json["records"]["BoardNode"]
        .as_object_mut()
        .unwrap()
        .remove("color");
    let bad_program = parser::parse(&bad_source).expect("parse bad source");
    let bad_policy = parse_policy(bad_policy_json);
    let err = check::check_profile(&bad_program, &bad_policy, Profile::Uix1)
        .err()
        .expect("missing field must fail closed");
    assert_eq!(err.code, "HOST_SCHEMA");
}

#[test]
fn canvas_board_is_tree_shaken_when_unused() {
    let minimal = r#"
app "Minimal" {
  layout stack;
  actor main {
    view { <p>Hello</p> }
  }
}
"#;
    let policy = parse_policy(json!({
        "schema_version": 3,
        "data": {},
        "records": {},
        "capabilities": {},
        "actors": { "main": { "reads": [], "uses": [] } },
        "operations": {},
        "providers": {}
    }));
    let program = parser::parse(minimal).expect("parse minimal");
    let checked = check::check_profile(&program, &policy, Profile::Uix1).expect("check minimal");
    let wasm = compile_wasm(minimal, &policy, Profile::Uix1, &WasmEmitOptions::default())
        .expect("wasm compile");
    assert!(
        !wasm.dom_shell_mjs.contains("canvas_board"),
        "unused canvas_board must be omitted from dom-shell.mjs"
    );
    let web_artifacts = web::emit(&checked);
    assert!(
        !web_artifacts
            .files
            .get("app.js")
            .unwrap()
            .contains("canvas_board:{validate("),
        "unused canvas_board must be omitted from app.js"
    );
}

#[test]
fn canvas_board_host_input_remains_selectable_flow_contract_sink() {
    let source = r##"
app "Board Flow Check" {
  layout stack;

  record Empty {}
  record SecretNote { secret_title: text; }

  record BoardNode {
    id: text;
    kind: text;
    title: text;
    body: text;
    x: number;
    y: number;
    w: number;
    h: number;
    color: text;
  }

  record BoardEdge {
    id: text;
    from_id: text;
    to_id: text;
    label: text;
    dashed: bool;
  }

  record BoardScene {
    nodes: list<BoardNode>;
    edges: list<BoardEdge>;
    selected_id: text;
    selected_edge_id: text;
    tool: text;
    snap_grid: bool;
    show_grid: bool;
    command: text;
    command_seq: number;
  }

  record BoardEvent {
    kind: text;
    node_id: text;
    target_id: text;
    edge_id: text;
    text_val: text;
    x: number;
    y: number;
    w: number;
    h: number;
    zoom: number;
  }

  capability read_secret query(Empty) -> SecretNote;
  capability board view(BoardScene) -> BoardEvent;

  actor main {
    uses read_secret, board;
    resource secret: SecretNote = read_secret(Empty {});
    state selected: text = "n1";

    action noop(ev: BoardEvent) {
      if (ev.kind == "select") {
        set selected = ev.node_id;
      }
    }

    view {
      <host capability="board" value={BoardScene {
        nodes: [
          BoardNode {
            id: "n1",
            kind: "sticky",
            title: value_or(secret.data, SecretNote { secret_title: "safe" }).secret_title,
            body: "body",
            x: 40,
            y: 40,
            w: 180,
            h: 110,
            color: "#fef08a"
          }
        ],
        edges: [],
        selected_id: selected,
        selected_edge_id: "",
        tool: "select",
        snap_grid: true,
        show_grid: true,
        command: "",
        command_seq: 0
      }} on:event={noop(event)}></host>
    }
  }
}
"##;
    let mut policy_json = canvas_board_policy_json(None);
    policy_json["records"]["SecretNote"] = json!({ "secret_title": "text" });
    policy_json["records"]["Empty"] = json!({});
    policy_json["providers"]["read_secret"] = json!({
        "transport": "json",
        "path": "/api/secret"
    });
    policy_json["operations"]["read_secret"] = json!({
        "kind": "query",
        "binding": "read_secret",
        "input": { "record": "Empty" },
        "output": { "record": "SecretNote" }
    });
    policy_json["actors"]["main"]["uses"] = json!(["read_secret", "board"]);
    let policy = parse_policy(policy_json);

    let contract_json = json!({
        "schema_version": 1,
        "nodes": [
            {
                "id": "secret_src",
                "kind": "source",
                "endpoint": {
                    "kind": "capability_result",
                    "capability": "read_secret",
                    "field_path": ["secret_title"]
                }
            },
            {
                "id": "board_sink",
                "kind": "sink",
                "endpoint": {
                    "kind": "capability_argument",
                    "capability": "board",
                    "field_path": []
                }
            }
        ],
        "edges": [
            {
                "id": "forbid_secret_to_board",
                "from": "secret_src",
                "to": "board_sink",
                "label": "forbid"
            }
        ]
    })
    .to_string();

    let contract = Contract::from_boundary(Some(&contract_json)).expect("parse flow contract");
    let program = parser::parse(source).expect("parse flow contract source");
    let failure = check::check_profile_with_contract(
        &program,
        &policy,
        Profile::Uix1,
        ContractOptions::new(&contract),
    )
    .err()
    .expect("flow contract must reject secret flowing into canvas_board argument");
    assert_eq!(failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION");
    let report = failure.report.expect("flow contract report");
    let rule = report
        .rules
        .iter()
        .find(|r| r.id == "forbid_secret_to_board")
        .expect("rule in report");
    assert_eq!(rule.status, RuleStatus::Violated);
    assert_eq!(rule.dependency, Some(DependencyKind::Value));
}
