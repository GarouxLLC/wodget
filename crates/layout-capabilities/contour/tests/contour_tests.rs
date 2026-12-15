use std::path::PathBuf;

use contour_layout_v1::{cap_abi_version, cap_dispose, cap_input_ptr, layout::handle};
use layout_cap_abi::{
    ABI_VERSION, STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, STATUS_OK, invoke_json, invoke_json_op,
    parse, wasm_inspect::inspect_wasm_binary,
};

fn assert_no_non_finite_tokens(json: &str) {
    assert!(!json.contains("NaN"), "output contains NaN: {json}");
    assert!(
        !json.contains("Infinity"),
        "output contains Infinity: {json}"
    );
}

#[test]
fn contour_grid_marching_squares_determinism_and_paths() {
    // 4x4 grid with a clean central peak.
    let input = r#"{
        "width": 300,
        "height": 300,
        "cols": 4,
        "rows": 4,
        "levels": [0.25, 0.5, 0.75],
        "values": [
            0.0, 0.1, 0.1, 0.0,
            0.1, 0.9, 0.8, 0.1,
            0.1, 0.8, 1.0, 0.1,
            0.0, 0.1, 0.1, 0.0
        ]
    }"#;

    let (rc1, out1) = invoke_json(input, handle);
    let (rc2, out2) = invoke_json(input, handle);
    assert_eq!(rc1, STATUS_COMPLETE_OK);
    assert_eq!(rc2, STATUS_COMPLETE_OK);
    assert_eq!(out1, out2, "output must be byte-for-byte deterministic");
    assert_no_non_finite_tokens(&out1);

    let parsed = parse(&out1).expect("valid output JSON");
    let bands = parsed.req_array("bands").unwrap();
    let lines = parsed.req_array("lines").unwrap();
    assert_eq!(bands.len(), 3);
    assert_eq!(lines.len(), 3);

    for (i, band) in bands.iter().enumerate() {
        assert_eq!(band.req_usize("level_idx").unwrap(), i);
        let d = band.req_str("path_d").unwrap();
        assert!(d.starts_with("M "), "expected closed band path: {d}");
        assert!(d.ends_with(" Z"), "expected Z closure on band path: {d}");
    }
    for (i, line) in lines.iter().enumerate() {
        assert_eq!(line.req_usize("level_idx").unwrap(), i);
        let d = line.req_str("path_d").unwrap();
        assert!(d.starts_with("M "), "expected isoline path: {d}");
    }
}

#[test]
fn contour_kde_mode_and_op_id_dispatch() {
    let input = r#"{
        "width": 400,
        "height": 300,
        "cols": 32,
        "rows": 24,
        "bandwidth": 35,
        "levels": [0.3, 0.8, 1.5],
        "points": [
            {"x": 120, "y": 140},
            {"x": 125, "y": 145},
            {"x": 130, "y": 135},
            {"x": 280, "y": 160},
            {"x": 285, "y": 155},
            {"x": 275, "y": 165}
        ]
    }"#;

    let (rc1, out1) = invoke_json_op(1, input, handle);
    let (rc2, out2) = invoke_json(input, handle);
    assert_eq!(rc1, STATUS_COMPLETE_OK);
    assert_eq!(rc2, STATUS_COMPLETE_OK);
    assert_eq!(out1, out2);
    assert_no_non_finite_tokens(&out1);

    let parsed = parse(&out1).unwrap();
    let bands = parsed.req_array("bands").unwrap();
    assert_eq!(bands.len(), 3);
    assert!(!bands[0].req_str("path_d").unwrap().is_empty());
    assert!(bands[0].req_str("path_d").unwrap().ends_with(" Z"));
}

#[test]
fn contour_numerical_hygiene_edge_cases() {
    let cases = [
        // Empty grid
        r#"{"width":400,"height":300,"cols":0,"rows":0,"values":[],"levels":[0.5]}"#,
        // 1x1 grid
        r#"{"width":400,"height":300,"cols":1,"rows":1,"values":[1.0],"levels":[0.5]}"#,
        // Flat constant grid (all equal)
        r#"{"width":400,"height":300,"cols":3,"rows":3,"values":[5,5,5,5,5,5,5,5,5]}"#,
        // All-above threshold (boundary closure test)
        r#"{"width":200,"height":100,"cols":2,"rows":2,"values":[10,10,10,10],"levels":[5]}"#,
        // Saddle point disambiguation
        r#"{"width":100,"height":100,"cols":2,"rows":2,"values":[1,0,0,1],"levels":[0.5]}"#,
        // Empty KDE points
        r#"{"width":400,"height":300,"mode":"kde","points":[],"bandwidth":20}"#,
        // 1-point KDE + zero-weight point
        r#"{"width":400,"height":300,"mode":"kde","cols":16,"rows":16,"points":[{"x":200,"y":150,"weight":1.0},{"x":50,"y":50,"weight":0.0}],"bandwidth":30}"#,
        // Extreme aspect ratios
        r#"{"width":10000,"height":2,"cols":4,"rows":2,"values":[0,1,1,0,0,1,1,0],"levels":[0.5]}"#,
        r#"{"width":2,"height":10000,"cols":2,"rows":4,"values":[0,0,1,1,1,1,0,0],"levels":[0.5]}"#,
    ];

    for case in cases {
        let (rc, out) = invoke_json(case, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "case failed: {case} -> {out}");
        assert_no_non_finite_tokens(&out);
        let parsed = parse(&out).expect("valid JSON");
        assert!(parsed.req_array("bands").is_ok());
        assert!(parsed.req_array("lines").is_ok());
    }
}

#[test]
fn contour_budget_and_validation_errors() {
    // Grid cells > 16384 -> budget
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"cols":129,"rows":128,"values":[]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // Levels > 32 -> budget
    let mut lvls = String::from(
        r#"{"width":400,"height":400,"cols":2,"rows":2,"values":[0,1,1,0],"levels":["#,
    );
    for i in 0..33 {
        if i > 0 {
            lvls.push(',');
        }
        lvls.push_str(&format!("{i}"));
    }
    lvls.push_str("]}");
    let (rc, out) = invoke_json(&lvls, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // KDE points > 5000 -> budget
    let mut pts = String::from(r#"{"width":400,"height":400,"mode":"kde","points":["#);
    for i in 0..5001 {
        if i > 0 {
            pts.push(',');
        }
        pts.push_str(r#"{"x":1,"y":1}"#);
    }
    pts.push_str("]}");
    let (rc, out) = invoke_json(&pts, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // KDE dim > 128 -> budget
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"mode":"kde","cols":129,"rows":64,"points":[]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // Negative bandwidth -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"mode":"kde","bandwidth":-5,"points":[]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Mismatched values length -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"cols":3,"rows":3,"values":[1,2,3]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Extreme-float grid value span overflow (-1e308 to 1e308) -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"cols":2,"rows":2,"values":[-1e308,1e308,0,0]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Extreme-float KDE weight sum overflow (1e308 + 1e308) -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"mode":"kde","cols":8,"rows":8,"points":[{"x":100,"y":100,"weight":1e308},{"x":100,"y":100,"weight":1e308}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Extreme-float KDE domain span overflow -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"mode":"kde","x_min":-1e308,"x_max":1e308,"points":[{"x":0,"y":0}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );
}

#[test]
fn contour_c_abi_and_wasm_inspection() {
    assert_eq!(cap_abi_version(), ABI_VERSION);
    assert_eq!(cap_input_ptr(u32::MAX), 0);
    assert_eq!(cap_dispose(), STATUS_OK);

    let wasm_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace dir")
        .join("target")
        .join("wasm32-unknown-unknown")
        .join("release")
        .join("contour_layout_v1.wasm");
    if wasm_path.exists() {
        let bytes = std::fs::read(&wasm_path).expect("read contour wasm");
        assert!(
            bytes.len() <= 50 * 1024,
            "contour_layout_v1.wasm exceeds 50 KiB: {} bytes",
            bytes.len()
        );
        let summary = inspect_wasm_binary(&bytes).expect("inspect contour wasm");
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
