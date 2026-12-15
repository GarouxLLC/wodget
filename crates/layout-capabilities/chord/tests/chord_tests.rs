use std::path::PathBuf;

use chord_layout_v1::{cap_abi_version, cap_dispose, cap_input_ptr, layout::handle};
use layout_cap_abi::{
    ABI_VERSION, STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, STATUS_OK, invoke_json, parse,
    wasm_inspect::inspect_wasm_binary,
};

fn assert_no_non_finite_tokens(json: &str) {
    assert!(!json.contains("NaN"), "output contains NaN: {json}");
    assert!(
        !json.contains("Infinity"),
        "output contains Infinity: {json}"
    );
}

#[test]
fn chord_happy_path_determinism_and_crossing_minimization() {
    let input = r#"{
        "width": 600,
        "height": 600,
        "pad_angle": 0.05,
        "labels": ["North", "East", "South", "West"],
        "matrix": [
            [10, 30, 15, 25],
            [20,  0, 40, 10],
            [15, 35,  5, 20],
            [30, 10, 25,  0]
        ]
    }"#;

    let (rc1, out1) = invoke_json(input, handle);
    let (rc2, out2) = invoke_json(input, handle);
    assert_eq!(rc1, STATUS_COMPLETE_OK);
    assert_eq!(rc2, STATUS_COMPLETE_OK);
    assert_eq!(out1, out2);
    assert_no_non_finite_tokens(&out1);

    let parsed = parse(&out1).expect("valid JSON");
    let groups = parsed.req_array("groups").unwrap();
    let ribbons = parsed.req_array("ribbons").unwrap();
    assert_eq!(groups.len(), 4);
    assert_eq!(ribbons.len(), 8); // 6 cross-pairs + 2 non-zero self-loops (0,0) and (2,2)

    for (idx, g) in groups.iter().enumerate() {
        assert_eq!(g.req_usize("index").unwrap(), idx);
        let d = g.req_str("path_d").unwrap();
        assert!(d.starts_with("M "), "expected arc path: {d}");
        assert!(d.contains(" A "), "expected SVG arc: {d}");
        assert!(g.req_f64("label_x").unwrap().is_finite());
        assert!(g.req_f64("label_y").unwrap().is_finite());
        assert!(g.req_f64("angle_deg").unwrap().is_finite());
    }

    // Verify crossing minimization: within group 0, ribbon (0,3) starts BEFORE ribbon (0,1).
    let r_01 = ribbons
        .iter()
        .find(|r| r.req_usize("source").unwrap() == 0 && r.req_usize("target").unwrap() == 1)
        .unwrap();
    let r_03 = ribbons
        .iter()
        .find(|r| r.req_usize("source").unwrap() == 0 && r.req_usize("target").unwrap() == 3)
        .unwrap();
    assert!(
        r_03.req_f64("source_start_angle").unwrap() < r_01.req_f64("source_start_angle").unwrap(),
        "ribbon (0,3) should precede ribbon (0,1) clockwise along group 0 to avoid crossings"
    );

    for r in ribbons {
        let d = r.req_str("path_d").unwrap();
        assert!(d.starts_with("M "), "bad ribbon path: {d}");
        assert!(d.contains(" Q "), "expected quadratic Bezier ribbon: {d}");
        assert!(d.ends_with(" Z"), "expected closed ribbon: {d}");
    }
}

#[test]
fn chord_numerical_hygiene_edge_cases() {
    let cases = [
        // Empty matrix
        r#"{"width":400,"height":400,"matrix":[]}"#,
        // 1x1 matrix (self-loop full circle)
        r#"{"width":400,"height":400,"matrix":[[42]]}"#,
        // All-zero matrix
        r#"{"width":400,"height":400,"matrix":[[0,0],[0,0]]}"#,
        // Asymmetric one-way flow
        r#"{"width":400,"height":400,"matrix":[[0,50],[0,0]]}"#,
        // Oversized pad_angle and extreme aspect ratio
        r#"{"width":10000,"height":10,"pad_angle":3.0,"matrix":[[1,2,3],[4,5,6],[7,8,9]]}"#,
    ];

    for case in cases {
        let (rc, out) = invoke_json(case, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "case failed: {case} -> {out}");
        assert_no_non_finite_tokens(&out);
        let parsed = parse(&out).expect("valid JSON");
        assert!(parsed.req_array("groups").is_ok());
        assert!(parsed.req_array("ribbons").is_ok());
    }
}

#[test]
fn chord_full_circle_ribbons_split_into_two_valid_half_arcs() {
    let cases = [
        // Single-group self-loop (s_sweep == 2*PI)
        r#"{"width":400,"height":400,"pad_angle":0,"matrix":[[42]]}"#,
        // Two-group one-way flow with pad_angle=0 (s_sweep == 2*PI)
        r#"{"width":400,"height":400,"pad_angle":0,"matrix":[[0,50],[0,0]]}"#,
        // Two-group reverse one-way flow with pad_angle=0 (t_sweep == 2*PI)
        r#"{"width":400,"height":400,"pad_angle":0,"matrix":[[0,0],[50,0]]}"#,
    ];

    for (idx, case) in cases.iter().enumerate() {
        let (rc, out) = invoke_json(case, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "case failed: {case} -> {out}");
        assert_no_non_finite_tokens(&out);
        let parsed = parse(&out).unwrap();
        let ribbons = parsed.req_array("ribbons").unwrap();
        assert_eq!(ribbons.len(), 1, "case={case}");
        let d = ribbons[0].req_str("path_d").unwrap();
        let arc_count = d.matches(" A ").count();
        assert_eq!(
            arc_count, 2,
            "full-circle ribbon must split into 2 half-arcs, got {arc_count} in {d}"
        );
        // Each split arc uses large_arc=0 (not a degenerate 360-degree single arc with identical endpoints).
        assert!(
            !d.contains(" 0 1,1 "),
            "full-circle split arcs should use large_arc=0, got {d}"
        );
        if idx == 0 {
            assert!(
                !d.contains(" Q "),
                "full-circle self-loop should omit center-to-rim quad spur, got {d}"
            );
        }
    }
}

#[test]
fn chord_tiny_positive_matrix_preserves_angular_sweep() {
    let input = r#"{"width":400,"height":400,"pad_angle":0,"matrix":[[0,1e-10],[1e-10,0]]}"#;
    let (rc, out) = invoke_json(input, handle);
    assert_eq!(rc, STATUS_COMPLETE_OK, "{out}");
    assert_no_non_finite_tokens(&out);
    let parsed = parse(&out).unwrap();
    let groups = parsed.req_array("groups").unwrap();
    assert_eq!(groups.len(), 2);
    for g in groups {
        let sweep = g.req_f64("end_angle").unwrap() - g.req_f64("start_angle").unwrap();
        assert!(
            (sweep - std::f64::consts::PI).abs() < 0.01,
            "expected ~PI group sweep for equal tiny flows, got {sweep}"
        );
        assert!(g.req_str("path_d").unwrap().starts_with("M "));
    }
}

#[test]
fn chord_rejects_invalid_inputs_and_budgets() {
    // Non-square matrix -> invalid_input
    let (rc, out) = invoke_json(r#"{"width":400,"height":400,"matrix":[[1,2],[3]]}"#, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Negative entry -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"matrix":[[1,-2],[3,4]]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Groups > 64 -> budget
    let mut big = String::from(r#"{"width":400,"height":400,"matrix":["#);
    for i in 0..65 {
        if i > 0 {
            big.push(',');
        }
        big.push_str("[]");
    }
    big.push_str("]}");
    let (rc, out) = invoke_json(&big, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");
}

#[test]
fn chord_c_abi_and_wasm_inspection() {
    assert_eq!(cap_abi_version(), ABI_VERSION);
    assert_eq!(cap_input_ptr(u32::MAX), 0);
    assert_eq!(cap_dispose(), STATUS_OK);

    let wasm_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace dir")
        .join("target")
        .join("wasm32-unknown-unknown")
        .join("release")
        .join("chord_layout_v1.wasm");
    if wasm_path.exists() {
        let bytes = std::fs::read(&wasm_path).expect("read chord wasm");
        assert!(
            bytes.len() <= 50 * 1024,
            "chord_layout_v1.wasm exceeds 50 KiB: {} bytes",
            bytes.len()
        );
        let summary = inspect_wasm_binary(&bytes).expect("inspect chord wasm");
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
