use layout_cap_abi::{
    ABI_VERSION, STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, STATUS_OK, invoke_json, parse,
};
use sankey_layout_v1::{cap_abi_version, cap_dispose, cap_input_ptr, layout::handle};

fn sample_sankey_input() -> &'static str {
    r#"{
        "width": 800,
        "height": 400,
        "node_width": 18,
        "node_padding": 12,
        "iterations": 24,
        "nodes": [
            {"id": "solar", "label": "Solar", "stage": 0, "group": "gen"},
            {"id": "wind", "label": "Wind", "stage": 0, "group": "gen"},
            {"id": "grid", "label": "Grid", "stage": 1, "group": "tx"},
            {"id": "storage", "label": "Storage", "stage": 1, "group": "tx"},
            {"id": "homes", "label": "Homes", "stage": 2, "group": "use"},
            {"id": "industry", "label": "Industry", "stage": 2, "group": "use"}
        ],
        "links": [
            {"id": "l1", "source": "solar", "target": "grid", "value": 60},
            {"id": "l2", "source": "solar", "target": "storage", "value": 20},
            {"id": "l3", "source": "wind", "target": "grid", "value": 50},
            {"id": "l4", "source": "storage", "target": "homes", "value": 20},
            {"id": "l5", "source": "grid", "target": "homes", "value": 45},
            {"id": "l6", "source": "grid", "target": "industry", "value": 65}
        ]
    }"#
}

fn assert_no_non_finite_tokens(json: &str) {
    assert!(!json.contains("NaN"), "output contains NaN: {json}");
    assert!(
        !json.contains("Infinity"),
        "output contains Infinity: {json}"
    );
}

#[test]
fn sankey_happy_path_determinism_and_reachability() {
    let (rc1, out1) = invoke_json(sample_sankey_input(), handle);
    let (rc2, out2) = invoke_json(sample_sankey_input(), handle);
    assert_eq!(rc1, STATUS_COMPLETE_OK);
    assert_eq!(rc2, STATUS_COMPLETE_OK);
    assert_eq!(out1, out2, "output must be byte-for-byte deterministic");
    assert_no_non_finite_tokens(&out1);

    let parsed = parse(&out1).expect("valid output JSON");
    let nodes = parsed.req_array("nodes").unwrap();
    let links = parsed.req_array("links").unwrap();
    assert_eq!(nodes.len(), 6);
    assert_eq!(links.len(), 6);

    // Check value conservation and multi-hop upstream/downstream sets.
    let solar = &nodes[0];
    assert_eq!(solar.req_str("id").unwrap(), "solar");
    assert_eq!(solar.req_usize("stage").unwrap(), 0);
    assert!((solar.req_f64("value").unwrap() - 80.0).abs() < 1e-6);
    let solar_up: Vec<&str> = solar
        .req_array("upstream_ids")
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let solar_down: Vec<&str> = solar
        .req_array("downstream_ids")
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(solar_up.is_empty());
    assert_eq!(solar_down, vec!["grid", "homes", "industry", "storage"]);

    let homes = &nodes[4];
    let homes_up: Vec<&str> = homes
        .req_array("upstream_ids")
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(homes_up, vec!["grid", "solar", "storage", "wind"]);

    // Verify all links produce cubic-Bezier paths.
    for link in links {
        let d = link.req_str("path_d").unwrap();
        assert!(d.starts_with("M "), "expected M prefix: {d}");
        assert!(d.contains(" C "), "expected cubic Bezier C command: {d}");
        assert!(link.req_f64("stroke_width").unwrap() > 0.0);
    }
}

#[test]
fn sankey_topological_auto_stage_assignment() {
    let input = r#"{
        "width": 600,
        "height": 300,
        "nodes": [
            {"id": "a", "label": "A", "stage": -1, "group": "g"},
            {"id": "b", "label": "B", "stage": -1, "group": "g"},
            {"id": "c", "label": "C", "stage": -1, "group": "g"}
        ],
        "links": [
            {"id": "ab", "source": "a", "target": "b", "value": 10},
            {"id": "bc", "source": "b", "target": "c", "value": 10}
        ]
    }"#;
    let (rc, out) = invoke_json(input, handle);
    assert_eq!(rc, STATUS_COMPLETE_OK);
    let parsed = parse(&out).unwrap();
    let nodes = parsed.req_array("nodes").unwrap();
    assert_eq!(nodes[0].req_usize("stage").unwrap(), 0);
    assert_eq!(nodes[1].req_usize("stage").unwrap(), 1);
    assert_eq!(nodes[2].req_usize("stage").unwrap(), 2);
}

#[test]
fn sankey_numerical_hygiene_edge_cases() {
    let cases = [
        // Empty graph
        r#"{"width":800,"height":400,"node_width":16,"node_padding":10,"iterations":16,"nodes":[],"links":[]}"#,
        // 1-node isolated graph
        r#"{"width":800,"height":400,"node_width":16,"node_padding":10,"iterations":16,"nodes":[{"id":"solo","label":"Solo","stage":0,"group":"a"}],"links":[]}"#,
        // Disconnected components + zero-weight links
        r#"{"width":800,"height":400,"node_width":16,"node_padding":10,"iterations":16,"nodes":[{"id":"a","stage":0},{"id":"b","stage":1},{"id":"c","stage":0}],"links":[{"id":"z","source":"a","target":"b","value":0}]}"#,
        // Extreme aspect ratios and oversized padding/node_width
        r#"{"width":10,"height":10000,"node_width":500,"node_padding":50000,"iterations":8,"nodes":[{"id":"a","stage":0},{"id":"b","stage":0},{"id":"c","stage":1}],"links":[{"id":"l1","source":"a","target":"c","value":5},{"id":"l2","source":"b","target":"c","value":5}]}"#,
        r#"{"width":10000,"height":4,"node_width":12,"node_padding":50,"iterations":0,"nodes":[{"id":"a","stage":0},{"id":"b","stage":1}],"links":[{"id":"l1","source":"a","target":"b","value":100}]}"#,
    ];

    for case in cases {
        let (rc, out) = invoke_json(case, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "case failed: {case} -> {out}");
        assert_no_non_finite_tokens(&out);
        let parsed = parse(&out).expect("valid JSON");
        for node in parsed.req_array("nodes").unwrap() {
            assert!(node.req_f64("x").unwrap().is_finite());
            assert!(node.req_f64("y").unwrap().is_finite());
            assert!(node.req_f64("w").unwrap() >= 0.0);
            assert!(node.req_f64("h").unwrap() >= 0.0);
        }
    }
}

#[test]
fn sankey_limits_are_checked_before_narrowing_to_wasm_indices() {
    for (iterations, stage) in [
        (65, 0),
        (4_294_967_297_i64, 0),
        (1, 16),
        (1, 4_294_967_296_i64),
    ] {
        let graph = format!(
            r#"{{"width":400,"height":200,"iterations":{iterations},"nodes":[{{"id":"a","stage":{stage}}}],"links":[]}}"#
        );
        let (rc, out) = invoke_json(&graph, handle);
        assert_eq!(rc, STATUS_COMPLETE_ERR);
        assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");
    }
}

#[test]
fn sankey_rejects_cycles_invalid_inputs_and_budgets() {
    // Cycle
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":200,"nodes":[{"id":"a","stage":0},{"id":"b","stage":1}],"links":[{"id":"1","source":"a","target":"b","value":10},{"id":"2","source":"b","target":"a","value":5}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Negative weight
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":200,"nodes":[{"id":"a","stage":0},{"id":"b","stage":1}],"links":[{"id":"1","source":"a","target":"b","value":-1}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Duplicate node id
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":200,"nodes":[{"id":"a","stage":0},{"id":"a","stage":1}],"links":[]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Unknown link target
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":200,"nodes":[{"id":"a","stage":0}],"links":[{"id":"1","source":"a","target":"missing","value":1}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Iterations > 64 -> budget
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":200,"iterations":65,"nodes":[],"links":[]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // Stages >= 16 -> budget
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":200,"nodes":[{"id":"a","stage":16}],"links":[]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // Nodes > 500 -> budget
    let mut big = String::from(r#"{"width":400,"height":200,"nodes":["#);
    for i in 0..501 {
        if i > 0 {
            big.push(',');
        }
        big.push_str(&format!(r#"{{"id":"n{i}","stage":0}}"#));
    }
    big.push_str(r#"],"links":[]}"#);
    let (rc, out) = invoke_json(&big, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // Extreme-float flow sum overflow (1e308 + 1e308 -> Inf) -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":200,"nodes":[{"id":"a","stage":0},{"id":"b","stage":1},{"id":"c","stage":1}],"links":[{"id":"l1","source":"a","target":"b","value":1e308},{"id":"l2","source":"a","target":"c","value":1e308}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Extreme-float column sum overflow -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":200,"nodes":[{"id":"a1","stage":0},{"id":"a2","stage":0},{"id":"b1","stage":1},{"id":"b2","stage":1}],"links":[{"id":"l1","source":"a1","target":"b1","value":1e308},{"id":"l2","source":"a2","target":"b2","value":1e308}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );
}

#[test]
fn sankey_c_abi_exports_smoke() {
    assert_eq!(cap_abi_version(), ABI_VERSION);
    assert_eq!(cap_input_ptr(u32::MAX), 0);
    assert_eq!(cap_dispose(), STATUS_OK);
}
