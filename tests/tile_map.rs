//! Integration tests for the bounded `tile_map` (`B19`) host view adapter across
//! Classic Web (`compile-web`), WebAssembly (`compile-wasm`), tight CSP `img-src`
//! emission, configuration & schema fail-closed admission, tree-shaking, and
//! flow-contract enforcement.

use serde_json::{Value, json};
use wodget::{
    check::{self, ContractOptions, Policy},
    flow_contract::{Contract, RuleStatus, vocabulary::DependencyKind},
    parser,
    wasm::{WasmEmitOptions, compile_wasm},
    web::{self, profile::Profile},
};

const TILE_MAP_SOURCE: &str = r##"
app "World Map Demo" {
  layout stack;

  record TileMapMarker {
    id: text;
    label: text;
    lat: number;
    lon: number;
    color: text;
    radius: number;
    dimmed: bool;
    tier: text;
  }

  record TileMapArc {
    id: text;
    from_lat: number;
    from_lon: number;
    to_lat: number;
    to_lon: number;
    color: text;
    dashed: bool;
  }

  record TileMapScene {
    center_lat: number;
    center_lon: number;
    zoom: number;
    markers: list<TileMapMarker>;
    arcs: list<TileMapArc>;
    selected_id: text;
    show_labels: bool;
    command: text;
    command_seq: number;
  }

  record TileMapEvent {
    kind: text;
    marker_id: text;
    center_lat: number;
    center_lon: number;
    zoom: number;
  }

  capability world_map view(TileMapScene) -> TileMapEvent;

  actor main {
    uses world_map;
    state selected: text = "houston";
    state cmd: text = "";
    state cmd_seq: number = 0;

    action handle_map(ev: TileMapEvent) {
      if (ev.kind == "select_marker") {
        set selected = ev.marker_id;
      }
    }

    action fit() {
      set cmd = "fit_view";
      set cmd_seq = cmd_seq + 1;
    }

    view {
      <section>
        <button on:click={fit()}>Fit</button>
        <host capability="world_map" value={TileMapScene {
          center_lat: 29.7604,
          center_lon: -95.3698,
          zoom: 5,
          markers: [
            TileMapMarker {
              id: "houston",
              label: "Houston Hub",
              lat: 29.7604,
              lon: -95.3698,
              color: "#2563eb",
              radius: 9,
              dimmed: false,
              tier: "hq"
            },
            TileMapMarker {
              id: "ruhr",
              label: "Ruhr Depot",
              lat: 51.4556,
              lon: 7.0116,
              color: "#0d9488",
              radius: 7,
              dimmed: false,
              tier: "regional"
            }
          ],
          arcs: [
            TileMapArc {
              id: "a1",
              from_lat: 29.7604,
              from_lon: -95.3698,
              to_lat: 51.4556,
              to_lon: 7.0116,
              color: "#2563eb",
              dashed: false
            }
          ],
          selected_id: selected,
          show_labels: true,
          command: cmd,
          command_seq: cmd_seq
        }} on:event={handle_map(event)}></host>
      </section>
    }
  }
}
"##;

fn tile_map_policy_json(configuration: Option<Value>) -> Value {
    let mut provider = json!({
        "transport": "host",
        "adapter": "tile_map"
    });
    if let Some(cfg) = configuration {
        provider["configuration"] = cfg;
    }
    json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "TileMapMarker": {
                "id": "text",
                "label": "text",
                "lat": "number",
                "lon": "number",
                "color": "text",
                "radius": "number",
                "dimmed": "bool",
                "tier": "text"
            },
            "TileMapArc": {
                "id": "text",
                "from_lat": "number",
                "from_lon": "number",
                "to_lat": "number",
                "to_lon": "number",
                "color": "text",
                "dashed": "bool"
            },
            "TileMapScene": {
                "center_lat": "number",
                "center_lon": "number",
                "zoom": "number",
                "markers": { "list": { "record": "TileMapMarker" } },
                "arcs": { "list": { "record": "TileMapArc" } },
                "selected_id": "text",
                "show_labels": "bool",
                "command": "text",
                "command_seq": "number"
            },
            "TileMapEvent": {
                "kind": "text",
                "marker_id": "text",
                "center_lat": "number",
                "center_lon": "number",
                "zoom": "number"
            }
        },
        "providers": {
            "world_map": provider
        },
        "operations": {
            "world_map": {
                "kind": "view",
                "binding": "world_map",
                "input": { "record": "TileMapScene" },
                "output": { "record": "TileMapEvent" }
            }
        },
        "actors": {
            "main": {
                "reads": [],
                "uses": ["world_map"]
            }
        }
    })
}

fn valid_osm_config() -> Value {
    json!({
        "tile_origin": "https://tile.openstreetmap.org",
        "tile_path_template": "/{z}/{x}/{y}.png",
        "min_zoom": 1,
        "max_zoom": 16,
        "attribution": "OpenStreetMap contributors"
    })
}

fn parse_policy(value: Value) -> Policy {
    Policy::from_json(&value.to_string()).expect("policy json must parse")
}

#[test]
fn admits_external_https_tile_origin_and_emits_tight_img_src_in_classic_and_wasm() {
    let policy = parse_policy(tile_map_policy_json(Some(valid_osm_config())));
    let program = parser::parse(TILE_MAP_SOURCE).expect("parse source");
    let checked = check::check_profile(&program, &policy, Profile::Uix1).expect("check tile_map");

    // Classic Web HTML & JS
    let web_artifacts = web::emit(&checked);
    let classic_html = web_artifacts.files.get("index.html").expect("index.html");
    assert!(
        classic_html.contains("img-src 'self' https://tile.openstreetmap.org;"),
        "expected tight img-src in Classic HTML, got: {classic_html}"
    );
    let classic_js = web_artifacts.files.get("app.js").expect("app.js");
    assert!(classic_js.contains("tile_map:{validate("));
    assert!(!classic_js.contains("canvas_points:{validate("));
    assert!(!classic_js.contains("force_graph:{validate("));
    let allocator = oxc_allocator::Allocator::default();
    let parsed_classic =
        oxc_parser::Parser::new(&allocator, classic_js, oxc_span::SourceType::cjs()).parse();
    assert!(
        parsed_classic.errors.is_empty(),
        "Classic app.js with tile_map failed JS parse: {:?}",
        parsed_classic.errors
    );

    // WASM bundle HTML, manifest & dom-shell.mjs
    let wasm = compile_wasm(
        TILE_MAP_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions::default(),
    )
    .expect("compile_wasm tile_map");
    let wasm_html = wasm.index_html.as_deref().expect("wasm index.html");
    assert!(
        wasm_html.contains("img-src 'self' https://tile.openstreetmap.org;"),
        "expected tight img-src in WASM HTML, got: {wasm_html}"
    );
    assert_eq!(
        wasm.manifest.img_origins,
        vec!["https://tile.openstreetmap.org".to_owned()]
    );
    assert!(wasm.manifest_json.contains("\"img_origins\""));
    assert!(wasm.manifest.dom_shell_features.has_tile_map);
    let has_adapter = |name: &str| {
        wasm.dom_shell_mjs.contains(&format!("'{name}'"))
            || wasm.dom_shell_mjs.contains(&format!("\"{name}\""))
            || wasm.dom_shell_mjs.contains(&format!("`{name}`"))
    };
    assert!(has_adapter("tile_map"));
    assert!(!has_adapter("canvas_points"));
    assert!(!has_adapter("force_graph"));
}

#[test]
fn admits_self_tile_origin_and_keeps_img_src_self_only() {
    let cfg = json!({
        "tile_origin": "'self'",
        "tile_path_template": "/tiles/{z}/{x}/{y}.png",
        "attribution": "Local Synthetic Tiles"
    });
    let policy = parse_policy(tile_map_policy_json(Some(cfg)));
    let program = parser::parse(TILE_MAP_SOURCE).expect("parse source");
    let checked = check::check_profile(&program, &policy, Profile::Uix1).expect("check self tile");

    let web_artifacts = web::emit(&checked);
    let classic_html = web_artifacts.files.get("index.html").expect("index.html");
    assert!(classic_html.contains("img-src 'self';"));

    let wasm = compile_wasm(
        TILE_MAP_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions::default(),
    )
    .expect("compile_wasm self tile");
    let wasm_html = wasm.index_html.as_deref().expect("wasm index.html");
    assert!(wasm_html.contains("img-src 'self';"));
    assert!(wasm.manifest.img_origins.is_empty());
    assert!(
        !wasm.manifest_json.contains("\"img_origins\""),
        "empty img_origins must be omitted from manifest.json"
    );
}

#[test]
fn admits_loopback_http_tile_origin() {
    for origin in [
        "http://localhost",
        "http://localhost:8080",
        "http://127.0.0.1",
        "http://127.0.0.1:9000",
    ] {
        let mut cfg = valid_osm_config();
        cfg["tile_origin"] = json!(origin);
        let policy = parse_policy(tile_map_policy_json(Some(cfg)));
        let program = parser::parse(TILE_MAP_SOURCE).expect("parse");
        let checked = check::check_profile(&program, &policy, Profile::Uix1)
            .unwrap_or_else(|e| panic!("expected {origin} to be admitted, got: {e}"));
        let html = web::emit(&checked).files.remove("index.html").unwrap();
        assert!(html.contains(&format!("img-src 'self' {origin};")));
    }
}

#[test]
fn rejects_missing_malformed_or_injected_tile_map_configuration() {
    let program = parser::parse(TILE_MAP_SOURCE).expect("parse");

    // Missing or non-object configuration
    for cfg in [None, Some(json!(null)), Some(json!([])), Some(json!("osm"))] {
        let policy = parse_policy(tile_map_policy_json(cfg.clone()));
        assert!(
            check::check_profile(&program, &policy, Profile::Uix1).is_err(),
            "expected configuration {cfg:?} to be rejected"
        );
    }

    // Unknown key
    let mut unknown = valid_osm_config();
    unknown["extra_key"] = json!(true);
    assert!(
        check::check_profile(
            &program,
            &parse_policy(tile_map_policy_json(Some(unknown))),
            Profile::Uix1
        )
        .is_err()
    );

    // Removed `disclosure` key rejected even at policy parse time or host validation
    let mut disclosure = valid_osm_config();
    disclosure["disclosure"] = json!("allow");
    let raw_disclosure_policy = tile_map_policy_json(Some(disclosure)).to_string();
    let disclosure_rejected = match Policy::from_json(&raw_disclosure_policy) {
        Err(_) => true,
        Ok(policy) => check::check_profile(&program, &policy, Profile::Uix1).is_err(),
    };
    assert!(
        disclosure_rejected,
        "disclosure key must be rejected fail-closed"
    );

    // Invalid tile_origin values
    for bad_origin in [
        "",
        "*",
        "http://example.com",
        "http://tile.openstreetmap.org",
        "https://tile.openstreetmap.org/path",
        "https://tile.openstreetmap.org/",
        "https://tile.openstreetmap.org?q=1",
        "https://tile.openstreetmap.org#frag",
        "https://user@tile.openstreetmap.org",
        "https://TILE.OPENSTREETMAP.ORG",
        "https://tile.openstreetmap.org:443",
        "http://127.0.0.1:80",
        "http://127.0.0.1:0",
        "https://tile.openstreetmap.org; script-src 'unsafe-inline'",
        "https://tile.openstreetmap.org https://evil.example",
        "https://tile.openstreetmap.org,https://evil.example",
        "https://tile.openstreetmap.org'evil",
        "https://tile.openstreetmap.org\"evil",
    ] {
        let mut cfg = valid_osm_config();
        cfg["tile_origin"] = json!(bad_origin);
        let policy = parse_policy(tile_map_policy_json(Some(cfg)));
        assert!(
            check::check_profile(&program, &policy, Profile::Uix1).is_err(),
            "expected bad tile_origin `{bad_origin}` to be rejected"
        );
    }

    // Invalid tile_path_template values
    let long_template = format!("/{}/{{z}}/{{x}}/{{y}}.png", "a".repeat(250));
    for bad_template in [
        "",
        "{z}/{x}/{y}.png",
        "/{z}/{x}.png",
        "/{z}/{y}.png",
        "/{x}/{y}.png",
        "/{z}/{x}/{y}/{secret}.png",
        "/{z}/{x}/{y}.png?token=1",
        "/{z}/{x}/{y}.png#frag",
        "/../{z}/{x}/{y}.png",
        "/{z}/../{x}/{y}.png",
        "/{z}\\{x}/{y}.png",
        "/{z}/{x}/{y} .png",
        "/{z}/{x}/{y/{z}}.png",
        "/{z}/{x}/{y}}.png",
        "/{z}/{x}/{y.png",
        long_template.as_str(),
    ] {
        let mut cfg = valid_osm_config();
        cfg["tile_path_template"] = json!(bad_template);
        let policy = parse_policy(tile_map_policy_json(Some(cfg)));
        assert!(
            check::check_profile(&program, &policy, Profile::Uix1).is_err(),
            "expected bad tile_path_template `{bad_template}` to be rejected"
        );
    }

    // Invalid zoom bounds
    for (min_z, max_z) in [
        (json!(10), json!(5)),
        (json!(-1), json!(10)),
        (json!(1), json!(21)),
        (json!(1.5), json!(10)),
        (json!("1"), json!(10)),
        (json!(1), json!(16.5)),
    ] {
        let mut cfg = valid_osm_config();
        cfg["min_zoom"] = min_z.clone();
        cfg["max_zoom"] = max_z.clone();
        let policy = parse_policy(tile_map_policy_json(Some(cfg)));
        assert!(
            check::check_profile(&program, &policy, Profile::Uix1).is_err(),
            "expected invalid zoom ({min_z}, {max_z}) to be rejected"
        );
    }

    // Invalid attribution
    let long_attr = "A".repeat(257);
    for bad_attr in [
        "",
        "   ",
        "Bad\nAttribution",
        "Bad\tAttr",
        long_attr.as_str(),
    ] {
        let mut cfg = valid_osm_config();
        cfg["attribution"] = json!(bad_attr);
        let policy = parse_policy(tile_map_policy_json(Some(cfg)));
        assert!(
            check::check_profile(&program, &policy, Profile::Uix1).is_err(),
            "expected invalid attribution {bad_attr:?} to be rejected"
        );
    }
}

#[test]
fn rejects_mismatched_tile_map_record_schema() {
    // Drop `tier` from TileMapMarker in both source and policy
    let bad_source = TILE_MAP_SOURCE
        .replace("    tier: text;\n", "")
        .replace("              tier: \"hq\"\n", "")
        .replace("              tier: \"regional\"\n", "")
        .replace(
            "              dimmed: false,\n            }",
            "              dimmed: false\n            }",
        );
    let mut bad_policy = tile_map_policy_json(Some(valid_osm_config()));
    bad_policy["records"]["TileMapMarker"]
        .as_object_mut()
        .unwrap()
        .remove("tier");

    let program = parser::parse(&bad_source).expect("parse mismatched schema source");
    let policy = parse_policy(bad_policy);
    let err = check::check_profile(&program, &policy, Profile::Uix1)
        .err()
        .expect("mismatched TileMapMarker schema must be rejected");
    assert_eq!(err.code, "HOST_SCHEMA");
}

#[test]
fn wasm_dom_shell_tree_shakes_tile_map_when_unused() {
    let minimal_source = r#"
app "No Map" {
  layout stack;
  actor main {
    view {
      <p>Hello</p>
    }
  }
}
"#;
    let minimal_policy = Policy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "providers": {},
  "operations": {},
  "actors": { "main": { "reads": [], "uses": [] } }
}"#,
    )
    .expect("parse minimal policy");

    let bundle = compile_wasm(
        minimal_source,
        &minimal_policy,
        Profile::Uix1,
        &WasmEmitOptions::default(),
    )
    .expect("compile minimal wasm");
    assert!(!bundle.manifest.dom_shell_features.has_tile_map);
    assert!(!bundle.dom_shell_mjs.contains("'tile_map'"));
    assert!(bundle.manifest.img_origins.is_empty());
    assert!(
        bundle
            .index_html
            .as_deref()
            .unwrap()
            .contains("img-src 'self';")
    );
}

#[test]
fn flow_contract_catches_sensitive_data_flowing_into_tile_map_argument() {
    let source = r##"
app "Flow Contract Tile Map" {
  layout stack;

  record SecretNote {
    secret_label: text;
  }

  record Empty {}

  record TileMapMarker {
    id: text;
    label: text;
    lat: number;
    lon: number;
    color: text;
    radius: number;
    dimmed: bool;
    tier: text;
  }

  record TileMapArc {
    id: text;
    from_lat: number;
    from_lon: number;
    to_lat: number;
    to_lon: number;
    color: text;
    dashed: bool;
  }

  record TileMapScene {
    center_lat: number;
    center_lon: number;
    zoom: number;
    markers: list<TileMapMarker>;
    arcs: list<TileMapArc>;
    selected_id: text;
    show_labels: bool;
    command: text;
    command_seq: number;
  }

  record TileMapEvent {
    kind: text;
    marker_id: text;
    center_lat: number;
    center_lon: number;
    zoom: number;
  }

  capability read_secret query(Empty) -> SecretNote;
  capability world_map view(TileMapScene) -> TileMapEvent;

  actor main {
    uses read_secret, world_map;
    resource secret: SecretNote = read_secret(Empty {});
    state selected: text = "";

    action on_map(ev: TileMapEvent) {
      set selected = ev.marker_id;
    }

    view {
      <host capability="world_map" value={TileMapScene {
        center_lat: 29.7604,
        center_lon: -95.3698,
        zoom: 4,
        markers: [
          TileMapMarker {
            id: "m1",
            label: value_or(secret.data, SecretNote { secret_label: "loading" }).secret_label,
            lat: 29.7604,
            lon: -95.3698,
            color: "#dc2626",
            radius: 8,
            dimmed: false,
            tier: "hq"
          }
        ],
        arcs: [],
        selected_id: selected,
        show_labels: true,
        command: "",
        command_seq: 0
      }} on:event={on_map(event)}></host>
    }
  }
}
"##;

    let mut policy_json = tile_map_policy_json(Some(valid_osm_config()));
    policy_json["records"]["SecretNote"] = json!({ "secret_label": "text" });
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
    policy_json["actors"]["main"]["uses"] = json!(["read_secret", "world_map"]);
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
                    "field_path": ["secret_label"]
                }
            },
            {
                "id": "map_sink",
                "kind": "sink",
                "endpoint": {
                    "kind": "capability_argument",
                    "capability": "world_map",
                    "field_path": []
                }
            }
        ],
        "edges": [
            {
                "id": "forbid_secret_to_map",
                "from": "secret_src",
                "to": "map_sink",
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
    .expect("flow contract must reject secret flowing into tile_map argument");
    assert_eq!(failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION");
    let report = failure.report.expect("flow contract report");
    let rule = report
        .rules
        .iter()
        .find(|r| r.id == "forbid_secret_to_map")
        .expect("rule in report");
    assert_eq!(rule.status, RuleStatus::Violated);
    assert_eq!(rule.dependency, Some(DependencyKind::Value));
}
