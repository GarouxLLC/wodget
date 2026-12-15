use std::path::PathBuf;

use hierarchy_layout_v1::{cap_abi_version, cap_dispose, cap_input_ptr, layout::handle};
use layout_cap_abi::{
    ABI_VERSION, STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, STATUS_OK, invoke_json, invoke_json_op,
    parse, wasm_inspect::inspect_wasm_binary,
};

fn sample_hierarchy_items() -> &'static str {
    r#"[
        {"id": "root", "parent_id": "", "value": 0},
        {"id": "a", "parent_id": "root", "value": 0},
        {"id": "b", "parent_id": "root", "value": 0},
        {"id": "a1", "parent_id": "a", "value": 30},
        {"id": "a2", "parent_id": "a", "value": 20},
        {"id": "b1", "parent_id": "b", "value": 50},
        {"id": "b2", "parent_id": "b", "value": 10},
        {"id": "b3", "parent_id": "b", "value": 15}
    ]"#
}

fn assert_no_non_finite_tokens(json: &str) {
    assert!(!json.contains("NaN"), "output contains NaN: {json}");
    assert!(
        !json.contains("Infinity"),
        "output contains Infinity: {json}"
    );
}

#[test]
fn hierarchy_tree_linear_and_radial_determinism() {
    let linear_in = format!(
        r#"{{"width":800,"height":400,"mode":"tree","orientation":"horizontal","padding":20,"items":{}}}"#,
        sample_hierarchy_items()
    );
    let (rc1, out1) = invoke_json(&linear_in, handle);
    let (rc2, out2) = invoke_json(&linear_in, handle);
    assert_eq!(rc1, STATUS_COMPLETE_OK);
    assert_eq!(rc2, STATUS_COMPLETE_OK);
    assert_eq!(out1, out2);
    assert_no_non_finite_tokens(&out1);

    let parsed = parse(&out1).unwrap();
    let nodes = parsed.req_array("nodes").unwrap();
    let links = parsed.req_array("links").unwrap();
    assert_eq!(nodes.len(), 8);
    assert_eq!(links.len(), 7);
    assert!((nodes[0].req_f64("value").unwrap() - 125.0).abs() < 1e-6);
    for link in links {
        let d = link.req_str("path_d").unwrap();
        assert!(d.starts_with("M "), "bad path_d: {d}");
        assert!(d.contains(" C "), "expected cubic Bezier: {d}");
    }

    // Radial tree mode
    let radial_in = format!(
        r#"{{"width":600,"height":600,"mode":"tree","orientation":"radial","padding":30,"items":{}}}"#,
        sample_hierarchy_items()
    );
    let (rc, out) = invoke_json(&radial_in, handle);
    assert_eq!(rc, STATUS_COMPLETE_OK);
    assert_no_non_finite_tokens(&out);
    let rp = parse(&out).unwrap();
    assert_eq!(rp.req_array("nodes").unwrap().len(), 8);
    assert_eq!(rp.req_array("links").unwrap().len(), 7);
}

#[test]
fn hierarchy_cluster_leaf_alignment() {
    // Uneven depths: b1 is at depth 1, a1 is at depth 2 — cluster aligns all leaves at the right edge!
    let input = r#"{
        "width": 600,
        "height": 300,
        "orientation": "horizontal",
        "padding": 20,
        "items": [
            {"id": "root", "parent_id": ""},
            {"id": "a", "parent_id": "root"},
            {"id": "a1", "parent_id": "a", "value": 10},
            {"id": "a2", "parent_id": "a", "value": 20},
            {"id": "b_leaf", "parent_id": "root", "value": 30}
        ]
    }"#;
    let (rc, out) = invoke_json_op(1, input, handle);
    assert_eq!(rc, STATUS_COMPLETE_OK);
    assert_no_non_finite_tokens(&out);
    let parsed = parse(&out).unwrap();
    let nodes = parsed.req_array("nodes").unwrap();
    let a1_x = nodes[2].req_f64("x").unwrap();
    let a2_x = nodes[3].req_f64("x").unwrap();
    let b_x = nodes[4].req_f64("x").unwrap();
    assert!(
        (a1_x - b_x).abs() < 1e-6 && (a2_x - b_x).abs() < 1e-6,
        "leaves must align in cluster dendrogram: a1={a1_x}, a2={a2_x}, b={b_x}"
    );
}

#[test]
fn hierarchy_sunburst_arcs_and_labels() {
    let input = format!(
        r#"{{"width":500,"height":500,"mode":"sunburst","padding":10,"inner_radius":20,"items":{}}}"#,
        sample_hierarchy_items()
    );
    let (rc1, out1) = invoke_json(&input, handle);
    let (rc2, out2) = invoke_json_op(
        2,
        &format!(
            r#"{{"width":500,"height":500,"padding":10,"inner_radius":20,"items":{}}}"#,
            sample_hierarchy_items()
        ),
        handle,
    );
    assert_eq!(rc1, STATUS_COMPLETE_OK);
    assert_eq!(rc2, STATUS_COMPLETE_OK);
    assert_eq!(out1, out2);
    assert_no_non_finite_tokens(&out1);

    let parsed = parse(&out1).unwrap();
    let nodes = parsed.req_array("nodes").unwrap();
    assert_eq!(nodes.len(), 8);
    for nd in nodes {
        let d = nd.req_str("arc_d").unwrap();
        assert!(d.starts_with("M "), "expected arc_d: {d}");
        assert!(d.contains(" A "), "expected SVG arc command: {d}");
        assert!(nd.req_f64("label_x").unwrap().is_finite());
        assert!(nd.req_f64("label_y").unwrap().is_finite());
        assert!(nd.req_f64("angle_deg").unwrap().is_finite());
    }
}

#[test]
fn hierarchy_pack_front_chain_containment() {
    let input = format!(
        r#"{{"width":500,"height":500,"mode":"pack","padding":10,"items":{}}}"#,
        sample_hierarchy_items()
    );
    let (rc1, out1) = invoke_json(&input, handle);
    let (rc2, out2) = invoke_json(&input, handle);
    assert_eq!(rc1, STATUS_COMPLETE_OK);
    assert_eq!(rc2, STATUS_COMPLETE_OK);
    assert_eq!(out1, out2);
    assert_no_non_finite_tokens(&out1);

    let parsed = parse(&out1).unwrap();
    let nodes = parsed.req_array("nodes").unwrap();
    assert_eq!(nodes.len(), 8);

    // Every child circle must lie inside its root enclosing circle.
    let root_cx = nodes[0].req_f64("cx").unwrap();
    let root_cy = nodes[0].req_f64("cy").unwrap();
    let root_r = nodes[0].req_f64("r").unwrap();
    assert!(root_r > 0.0 && root_r <= 240.01);
    for nd in &nodes[1..] {
        let cx = nd.req_f64("cx").unwrap();
        let cy = nd.req_f64("cy").unwrap();
        let r = nd.req_f64("r").unwrap();
        let dist = ((cx - root_cx).powi(2) + (cy - root_cy).powi(2)).sqrt() + r;
        assert!(
            dist <= root_r + 0.5,
            "child {:?} overflows root circle: dist={dist} > root_r={root_r}",
            nd.req_str("id")
        );
    }
}

#[test]
fn hierarchy_pack_twelve_plus_siblings_non_overlap_and_enclosed() {
    for (label, values) in [
        ("equal", vec![10.0; 14]),
        (
            "varied",
            vec![
                100.0, 81.0, 64.0, 49.0, 36.0, 25.0, 20.0, 16.0, 12.0, 9.0, 6.0, 4.0, 2.0, 1.0,
            ],
        ),
    ] {
        let mut items = String::from(r#"[{"id":"root","parent_id":"","value":0}"#);
        for (i, v) in values.iter().enumerate() {
            items.push_str(&format!(
                r#",{{"id":"c{i}","parent_id":"root","value":{v}}}"#
            ));
        }
        items.push(']');
        let input =
            format!(r#"{{"width":1000,"height":1000,"mode":"pack","padding":10,"items":{items}}}"#);
        let (rc, out) = invoke_json(&input, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "{label}: {out}");
        assert_no_non_finite_tokens(&out);
        let parsed = parse(&out).unwrap();
        let nodes = parsed.req_array("nodes").unwrap();
        assert_eq!(nodes.len(), values.len() + 1);

        let root_cx = nodes[0].req_f64("cx").unwrap();
        let root_cy = nodes[0].req_f64("cy").unwrap();
        let root_r = nodes[0].req_f64("r").unwrap();
        let children = &nodes[1..];
        for (i, ci) in children.iter().enumerate() {
            let x1 = ci.req_f64("cx").unwrap();
            let y1 = ci.req_f64("cy").unwrap();
            let r1 = ci.req_f64("r").unwrap();
            let d_root = ((x1 - root_cx).powi(2) + (y1 - root_cy).powi(2)).sqrt();
            assert!(
                d_root + r1 <= root_r + 0.05,
                "{label}: child {i} overflows root: {} > {root_r}",
                d_root + r1
            );
            for (j, cj) in children.iter().enumerate().skip(i + 1) {
                let x2 = cj.req_f64("cx").unwrap();
                let y2 = cj.req_f64("cy").unwrap();
                let r2 = cj.req_f64("r").unwrap();
                let dist = ((x1 - x2).powi(2) + (y1 - y2).powi(2)).sqrt();
                assert!(
                    dist + 0.05 >= r1 + r2,
                    "{label}: children {i} and {j} overlap: dist={dist} < {}",
                    r1 + r2
                );
            }
        }
    }
}

#[test]
fn hierarchy_pack_extreme_value_scales_normalized_non_overlapping() {
    let cases = [
        ("tiny_1e-10", "1e-10", 4usize),
        ("tiny_1e-20", "1e-20", 4usize),
        ("large_1e22", "1e22", 8usize),
        ("huge_5e307", "5e307", 3usize),
    ];

    for (label, val_str, count) in cases {
        let mut items = String::from(r#"[{"id":"root","parent_id":"","value":0}"#);
        for i in 0..count {
            items.push_str(&format!(
                r#",{{"id":"c{i}","parent_id":"root","value":{val_str}}}"#
            ));
        }
        items.push(']');
        let input =
            format!(r#"{{"width":600,"height":600,"mode":"pack","padding":10,"items":{items}}}"#);
        let (rc, out) = invoke_json(&input, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "{label}: {out}");
        assert_no_non_finite_tokens(&out);

        let parsed = parse(&out).unwrap();
        let nodes = parsed.req_array("nodes").unwrap();
        assert_eq!(nodes.len(), count + 1, "{label}: node count");

        let root_cx = nodes[0].req_f64("cx").unwrap();
        let root_cy = nodes[0].req_f64("cy").unwrap();
        let root_r = nodes[0].req_f64("r").unwrap();
        assert!(
            root_r.is_finite() && root_r > 200.0 && root_r <= 290.01,
            "{label}: expected full-scale root_r, got {root_r}"
        );

        let children = &nodes[1..];
        for (i, ci) in children.iter().enumerate() {
            let x1 = ci.req_f64("cx").unwrap();
            let y1 = ci.req_f64("cy").unwrap();
            let r1 = ci.req_f64("r").unwrap();
            assert!(
                x1.is_finite() && y1.is_finite() && r1.is_finite() && r1 > 0.0,
                "{label}: child {i} invalid circle ({x1}, {y1}, {r1})"
            );
            let d_root = ((x1 - root_cx).powi(2) + (y1 - root_cy).powi(2)).sqrt();
            assert!(
                d_root + r1 <= root_r + 1e-2,
                "{label}: child {i} overflows root: {} > {root_r}",
                d_root + r1
            );
            for (j, cj) in children.iter().enumerate().skip(i + 1) {
                let x2 = cj.req_f64("cx").unwrap();
                let y2 = cj.req_f64("cy").unwrap();
                let r2 = cj.req_f64("r").unwrap();
                let dist = ((x1 - x2).powi(2) + (y1 - y2).powi(2)).sqrt();
                assert!(
                    dist + 0.05 >= r1 + r2,
                    "{label}: children {i} and {j} overlap: dist={dist} < {}",
                    r1 + r2
                );
            }
        }
    }
}

#[test]
fn hierarchy_sunburst_tiny_positive_values_preserve_angular_sweep() {
    let input = r#"{
        "width": 400,
        "height": 400,
        "mode": "sunburst",
        "items": [
            {"id": "root", "parent_id": "", "value": 0},
            {"id": "a", "parent_id": "root", "value": 1e-10},
            {"id": "b", "parent_id": "root", "value": 1e-10}
        ]
    }"#;
    let (rc, out) = invoke_json(input, handle);
    assert_eq!(rc, STATUS_COMPLETE_OK, "{out}");
    assert_no_non_finite_tokens(&out);
    let parsed = parse(&out).unwrap();
    let nodes = parsed.req_array("nodes").unwrap();
    assert_eq!(nodes.len(), 3);
    for child in &nodes[1..] {
        let sweep = child.req_f64("x1").unwrap() - child.req_f64("x0").unwrap();
        assert!(
            (sweep - std::f64::consts::PI).abs() < 0.01,
            "expected ~PI sweep for equal tiny siblings, got {sweep}"
        );
        assert!(
            child.req_str("arc_d").unwrap().starts_with("M "),
            "expected non-empty arc_d"
        );
    }
}

#[test]
fn hierarchy_numerical_hygiene_edge_cases() {
    let modes = ["tree", "cluster", "sunburst", "pack"];
    let payloads = [
        // Empty
        r#"{"width":400,"height":300,"mode":"MODE","items":[]}"#,
        // Single node
        r#"{"width":400,"height":300,"mode":"MODE","items":[{"id":"only","parent_id":"","value":10}]}"#,
        // All zero weights + multiple roots
        r#"{"width":400,"height":300,"mode":"MODE","items":[{"id":"r1","parent_id":"","value":0},{"id":"r2","parent_id":"","value":0},{"id":"c1","parent_id":"r1","value":0}]}"#,
        // Extreme aspect ratios
        r#"{"width":10000,"height":5,"mode":"MODE","items":[{"id":"r","parent_id":""},{"id":"a","parent_id":"r","value":5},{"id":"b","parent_id":"r","value":10}]}"#,
        r#"{"width":5,"height":10000,"mode":"MODE","items":[{"id":"r","parent_id":""},{"id":"a","parent_id":"r","value":5},{"id":"b","parent_id":"r","value":10}]}"#,
    ];

    for mode in modes {
        for tmpl in payloads {
            let case = tmpl.replace("MODE", mode);
            let (rc, out) = invoke_json(&case, handle);
            assert_eq!(rc, STATUS_COMPLETE_OK, "case failed: {case} -> {out}");
            assert_no_non_finite_tokens(&out);
            let _ = parse(&out).expect("valid JSON");
        }
    }
}

#[test]
fn hierarchy_rejects_cycles_negative_values_and_budgets() {
    // Cycle -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"mode":"tree","items":[{"id":"a","parent_id":"b","value":1},{"id":"b","parent_id":"a","value":1}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Negative value -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"mode":"pack","items":[{"id":"a","parent_id":"","value":-3}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Depth > 16 -> budget
    let mut deep = String::from(
        r#"{"width":400,"height":400,"mode":"tree","items":[{"id":"n0","parent_id":""}"#,
    );
    for d in 1..=17 {
        deep.push_str(&format!(r#",{{"id":"n{d}","parent_id":"n{}"}}"#, d - 1));
    }
    deep.push_str("]}");
    let (rc, out) = invoke_json(&deep, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // Nodes > 2000 -> budget
    let mut big = String::from(r#"{"width":400,"height":400,"mode":"tree","items":["#);
    for i in 0..2001 {
        if i > 0 {
            big.push(',');
        }
        big.push_str(&format!(r#"{{"id":"n{i}","parent_id":""}}"#));
    }
    big.push_str("]}");
    let (rc, out) = invoke_json(&big, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");
}

#[test]
fn hierarchy_c_abi_and_wasm_inspection() {
    assert_eq!(cap_abi_version(), ABI_VERSION);
    assert_eq!(cap_input_ptr(u32::MAX), 0);
    assert_eq!(cap_dispose(), STATUS_OK);

    let wasm_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace dir")
        .join("target")
        .join("wasm32-unknown-unknown")
        .join("release")
        .join("hierarchy_layout_v1.wasm");
    if wasm_path.exists() {
        let bytes = std::fs::read(&wasm_path).expect("read hierarchy wasm");
        assert!(
            bytes.len() <= 50 * 1024,
            "hierarchy_layout_v1.wasm exceeds 50 KiB: {} bytes",
            bytes.len()
        );
        let summary = inspect_wasm_binary(&bytes).expect("inspect hierarchy wasm");
        assert!(summary.imports.is_empty(), "imports={:?}", summary.imports);
        for req in [
            "memory",
            "cap_abi_version",
            "cap_input_ptr",
            "cap_output_ptr",
            "cap_output_len",
            "cap_start",
            "cap_dispose",
        ] {
            assert!(
                summary.exports.iter().any(|e| e == req),
                "missing export {req}"
            );
        }
    }
}
