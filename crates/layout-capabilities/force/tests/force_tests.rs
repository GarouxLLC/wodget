use force_layout_v1::layout::handle;
use layout_cap_abi::{STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, invoke_json, parse};

fn sample_force_input() -> &'static str {
    r#"{
        "width": 600,
        "height": 400,
        "charge": -40,
        "link_distance": 50,
        "gravity": 0.1,
        "collision_pad": 3,
        "iterations": 80,
        "nodes": [
            {"id": "hub", "radius": 12, "x": 300, "y": 200, "fixed": true},
            {"id": "a", "radius": 8, "x": null, "y": null, "fixed": false},
            {"id": "b", "radius": 8},
            {"id": "c", "radius": 6},
            {"id": "d", "radius": 6}
        ],
        "links": [
            {"source": "hub", "target": "a", "weight": 1},
            {"source": "hub", "target": "b", "weight": 1},
            {"source": "hub", "target": "c", "weight": 1},
            {"source": "b", "target": "d", "weight": 0.5}
        ]
    }"#
}

#[test]
fn force_happy_path_determinism_and_pinning() {
    let (rc1, out1) = invoke_json(sample_force_input(), handle);
    let (rc2, out2) = invoke_json(sample_force_input(), handle);
    assert_eq!(rc1, STATUS_COMPLETE_OK);
    assert_eq!(rc2, STATUS_COMPLETE_OK);
    assert_eq!(
        out1, out2,
        "force output must be byte-for-byte deterministic"
    );
    assert!(!out1.contains("NaN"));
    assert!(!out1.contains("Infinity"));

    let parsed = parse(&out1).expect("valid JSON");
    let nodes = parsed.req_array("nodes").unwrap();
    assert_eq!(nodes.len(), 5);

    // Pinned node must remain at exact supplied coordinates.
    assert_eq!(nodes[0].req_str("id").unwrap(), "hub");
    assert!((nodes[0].req_f64("x").unwrap() - 300.0).abs() < 1e-6);
    assert!((nodes[0].req_f64("y").unwrap() - 200.0).abs() < 1e-6);

    let bounds = parsed.get("bounds").unwrap();
    assert!(bounds.req_f64("max_x").unwrap() > bounds.req_f64("min_x").unwrap());
    assert!(bounds.req_f64("max_y").unwrap() > bounds.req_f64("min_y").unwrap());
    let vb = parsed.req_str("view_box").unwrap();
    assert_eq!(vb.split(' ').count(), 4);
}

#[test]
fn force_barnes_hut_medium_graph_and_duplicate_coords() {
    // 120 nodes, half starting at identical duplicate (100, 100) coordinates.
    let mut input = String::from(
        r#"{"width":800,"height":600,"charge":-30,"link_distance":25,"gravity":0.08,"collision_pad":2,"iterations":40,"nodes":["#,
    );
    for i in 0..120 {
        if i > 0 {
            input.push(',');
        }
        if i < 60 {
            input.push_str(&format!(r#"{{"id":"n{i}","radius":4,"x":100,"y":100}}"#));
        } else {
            input.push_str(&format!(r#"{{"id":"n{i}","radius":4}}"#));
        }
    }
    input.push_str(r#"],"links":["#);
    for i in 1..120 {
        if i > 1 {
            input.push(',');
        }
        input.push_str(&format!(
            r#"{{"source":"n{}","target":"n{i}","weight":1}}"#,
            i / 2
        ));
    }
    input.push_str("]}");

    let (rc1, out1) = invoke_json(&input, handle);
    let (rc2, out2) = invoke_json(&input, handle);
    assert_eq!(rc1, STATUS_COMPLETE_OK);
    assert_eq!(rc2, STATUS_COMPLETE_OK);
    assert_eq!(out1, out2);
    assert!(!out1.contains("NaN"));
    assert!(!out1.contains("Infinity"));

    let parsed = parse(&out1).unwrap();
    let nodes = parsed.req_array("nodes").unwrap();
    assert_eq!(nodes.len(), 120);
    // Duplicate-coordinate nodes should have separated cleanly.
    let x0 = nodes[0].req_f64("x").unwrap();
    let y0 = nodes[0].req_f64("y").unwrap();
    let x1 = nodes[1].req_f64("x").unwrap();
    let y1 = nodes[1].req_f64("y").unwrap();
    assert!(((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt() > 1.0);
}

#[test]
fn force_numerical_hygiene_edge_cases() {
    let cases = [
        // Empty
        r#"{"width":600,"height":400,"nodes":[],"links":[]}"#,
        // 1 node
        r#"{"width":600,"height":400,"iterations":20,"nodes":[{"id":"a","radius":5}],"links":[]}"#,
        // Zero-weight link + disconnected components + 0 iterations
        r#"{"width":600,"height":400,"iterations":0,"nodes":[{"id":"a"},{"id":"b"},{"id":"c"}],"links":[{"source":"a","target":"b","weight":0}]}"#,
        // Extreme aspect ratio
        r#"{"width":10000,"height":2,"iterations":10,"nodes":[{"id":"a","x":0,"y":0},{"id":"b","x":0,"y":0}],"links":[]}"#,
        // Huge radii that overflow radius_a + radius_b + pad in collision resolution
        r#"{"width":600,"height":400,"collision_pad":5,"iterations":10,"nodes":[{"id":"a","radius":1e308,"x":100,"y":100},{"id":"b","radius":1e308,"x":110,"y":100}],"links":[]}"#,
    ];

    for case in cases {
        let (rc, out) = invoke_json(case, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "case={case} out={out}");
        assert!(!out.contains("NaN"));
        assert!(!out.contains("Infinity"));
    }
}

#[test]
fn force_rejects_invalid_and_budget_exceeded() {
    // Unknown link target
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":300,"nodes":[{"id":"a"}],"links":[{"source":"a","target":"missing"}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Iterations > 300 -> budget
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":300,"iterations":301,"nodes":[],"links":[]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // Nodes > 2000 -> budget
    let mut big = String::from(r#"{"width":400,"height":300,"nodes":["#);
    for i in 0..2001 {
        if i > 0 {
            big.push(',');
        }
        big.push_str(&format!(r#"{{"id":"n{i}"}}"#));
    }
    big.push_str(r#"],"links":[]}"#);
    let (rc, out) = invoke_json(&big, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");
}

#[test]
fn force_coincident_and_distant_nodes_finite_output() {
    let input = r#"{
        "width": 1000,
        "height": 1000,
        "charge": -30,
        "gravity": 0.05,
        "iterations": 30,
        "nodes": [
            {"id": "a", "x": 10, "y": 10, "radius": 5},
            {"id": "b", "x": 10, "y": 10, "radius": 5},
            {"id": "c", "x": 400, "y": 400, "radius": 5},
            {"id": "d", "x": 900, "y": 900, "radius": 5}
        ],
        "links": []
    }"#;
    let (rc, out) = invoke_json(input, handle);
    assert_eq!(rc, STATUS_COMPLETE_OK);
    assert!(!out.contains("NaN"));
    assert!(!out.contains("Infinity"));
    let parsed = parse(&out).unwrap();
    let nodes = parsed.req_array("nodes").unwrap();
    assert_eq!(nodes.len(), 4);
    for nd in nodes {
        assert!(nd.req_f64("x").unwrap().is_finite());
        assert!(nd.req_f64("y").unwrap().is_finite());
    }
}

#[test]
fn force_collinear_x_zero_2000_nodes_fast_and_finite() {
    // 2,000 nodes all sharing x = 0 spaced in y (adversarial 1D X-sweep case).
    let mut input = String::from(
        r#"{"width":800,"height":800,"charge":0,"gravity":0,"collision_pad":2,"iterations":50,"nodes":["#,
    );
    for i in 0..2000 {
        if i > 0 {
            input.push(',');
        }
        input.push_str(&format!(
            r#"{{"id":"n{i}","radius":5,"x":0,"y":{}}}"#,
            i * 20
        ));
    }
    input.push_str(r#"],"links":[]}"#);

    let (rc, out) = invoke_json(&input, handle);
    assert_eq!(rc, STATUS_COMPLETE_OK);
    assert!(!out.contains("NaN"));
    assert!(!out.contains("Infinity"));
    let parsed = parse(&out).unwrap();
    assert_eq!(parsed.req_array("nodes").unwrap().len(), 2000);
}
