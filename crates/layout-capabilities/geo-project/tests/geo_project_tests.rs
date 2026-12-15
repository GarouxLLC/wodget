use std::path::PathBuf;

use geo_project_layout_v1::{cap_abi_version, cap_dispose, cap_input_ptr, layout::handle};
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

fn sample_us_features() -> &'static str {
    r#"[
        {
            "id": "colorado",
            "rings": [[[-109.05, 41.0], [-102.05, 41.0], [-102.05, 37.0], [-109.05, 37.0], [-109.05, 41.0]]]
        },
        {
            "id": "alaska",
            "polygons": [[
                [[-160.0, 62.0], [-145.0, 62.0], [-145.0, 58.0], [-160.0, 58.0], [-160.0, 62.0]]
            ]]
        },
        {
            "id": "hawaii",
            "rings": [[[-158.0, 21.5], [-155.0, 21.5], [-155.0, 19.0], [-158.0, 19.0], [-158.0, 21.5]]]
        }
    ]"#
}

#[test]
fn geo_project_all_four_projections_determinism_and_fit() {
    for proj in ["mercator", "albers_usa", "equal_earth", "orthographic"] {
        let input = format!(
            r#"{{"width":800,"height":500,"padding":20,"projection":"{proj}","center_lon":-100,"center_lat":40,"features":{}}}"#,
            sample_us_features()
        );
        let (rc1, out1) = invoke_json(&input, handle);
        let (rc2, out2) = invoke_json(&input, handle);
        assert_eq!(rc1, STATUS_COMPLETE_OK, "proj {proj} failed: {out1}");
        assert_eq!(rc2, STATUS_COMPLETE_OK);
        assert_eq!(out1, out2, "proj {proj} must be deterministic");
        assert_no_non_finite_tokens(&out1);

        let parsed = parse(&out1).expect("valid JSON");
        assert_eq!(parsed.req_str("view_box").unwrap(), "0 0 800 500");
        let bounds = parsed.get("bounds").unwrap();
        assert!(bounds.req_f64("min_x").unwrap() >= 19.99);
        assert!(bounds.req_f64("max_x").unwrap() <= 780.01);
        assert!(bounds.req_f64("min_y").unwrap() >= 19.99);
        assert!(bounds.req_f64("max_y").unwrap() <= 480.01);

        let feats = parsed.req_array("features").unwrap();
        assert_eq!(feats.len(), 3);
        for f in feats {
            let d = f.req_str("path_d").unwrap();
            assert!(d.starts_with("M "), "bad path_d: {d}");
            assert!(d.ends_with(" Z"), "expected closed polygon ring: {d}");
            assert!(f.req_f64("cx").unwrap().is_finite());
            assert!(f.req_f64("cy").unwrap().is_finite());
        }
    }
}

#[test]
fn geo_project_rdp_simplification_reduces_collinear_vertices() {
    let base = r#"{
        "width": 600,
        "height": 400,
        "projection": "mercator",
        "simplify_tolerance": TOL,
        "features": [{
            "id": "box",
            "rings": [[
                [0, 0], [1, 0.001], [2, 0.0], [3, 0.001], [4, 0], [5, 0],
                [5, 5], [2.5, 5.001], [0, 5], [0, 0]
            ]]
        }]
    }"#;

    let (rc0, out0) = invoke_json(&base.replace("TOL", "0"), handle);
    let (rc1, out1) = invoke_json(&base.replace("TOL", "2.0"), handle);
    assert_eq!(rc0, STATUS_COMPLETE_OK);
    assert_eq!(rc1, STATUS_COMPLETE_OK);

    let p0 = parse(&out0).unwrap().req_array("features").unwrap()[0]
        .req_str("path_d")
        .unwrap()
        .to_owned();
    let p1 = parse(&out1).unwrap().req_array("features").unwrap()[0]
        .req_str("path_d")
        .unwrap()
        .to_owned();
    assert!(
        p1.len() < p0.len(),
        "expected simplified path to be shorter: raw={p0}, simp={p1}"
    );
    assert!(p1.ends_with(" Z"));
}

#[test]
fn geo_project_numerical_hygiene_edge_cases() {
    let cases = [
        // Empty features
        r#"{"width":600,"height":400,"projection":"equal_earth","features":[]}"#,
        // 1-point degenerate feature
        r#"{"width":600,"height":400,"projection":"mercator","features":[{"id":"pt","rings":[[[10,20]]]}]}"#,
        // Polar latitudes in Mercator (must clamp without Infinity/NaN)
        r#"{"width":600,"height":400,"projection":"mercator","features":[{"id":"pole","rings":[[[-180,90],[180,90],[180,-90],[-180,-90]]]}]}"#,
        // Back-hemisphere points in orthographic
        r#"{"width":600,"height":400,"projection":"orthographic","center_lon":0,"center_lat":0,"features":[{"id":"far","rings":[[[170,10],[180,10],[180,-10],[170,-10]]]}]}"#,
        // Extreme aspect ratios + object vertex syntax
        r#"{"width":10000,"height":4,"projection":"equal_earth","features":[{"id":"obj","rings":[[{"lon":-10,"lat":10},{"lon":10,"lat":10},{"lon":0,"lat":-10}]]}]}"#,
    ];

    for case in cases {
        let (rc, out) = invoke_json(case, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "case failed: {case} -> {out}");
        assert_no_non_finite_tokens(&out);
        let parsed = parse(&out).expect("valid JSON");
        assert!(parsed.req_array("features").is_ok());
    }
}

#[test]
fn geo_project_rejects_invalid_inputs_and_budgets() {
    // Unknown projection -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":400,"projection":"winkel","features":[]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Features > 1000 -> budget
    let mut big_f = String::from(r#"{"width":400,"height":400,"features":["#);
    for i in 0..1001 {
        if i > 0 {
            big_f.push(',');
        }
        big_f.push_str(&format!(r#"{{"id":"f{i}","rings":[]}}"#));
    }
    big_f.push_str("]}");
    let (rc, out) = invoke_json(&big_f, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // Vertices > 50000 -> budget
    let mut big_v =
        String::from(r#"{"width":400,"height":400,"features":[{"id":"huge","rings":[["#);
    for i in 0..50001 {
        if i > 0 {
            big_v.push(',');
        }
        big_v.push_str("[0,0]");
    }
    big_v.push_str("]]}]}");
    let (rc, out) = invoke_json(&big_v, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");
}

#[test]
fn geo_project_rdp_adversarial_alternating_ring_and_overflow_guard() {
    // 50,000-vertex adversarial alternating ring through full ABI handler.
    let mut ring = String::with_capacity(50_000 * 10 + 128);
    ring.push_str(
        r#"{"width":800,"height":400,"projection":"mercator","simplify_tolerance":0.001,"features":[{"id":"saw","rings":[["#,
    );
    for i in 0..50_000usize {
        if i > 0 {
            ring.push(',');
        }
        let y = if i % 2 == 0 { 0 } else { 50 };
        ring.push('[');
        ring.push_str(&i.to_string());
        ring.push(',');
        ring.push_str(&y.to_string());
        ring.push(']');
    }
    ring.push_str("]]}]}");
    let (rc, out) = invoke_json(&ring, handle);
    assert_eq!(rc, STATUS_COMPLETE_OK, "adversarial ring failed: {out}");
    assert_no_non_finite_tokens(&out);
    let parsed = parse(&out).unwrap();
    let d = parsed.req_array("features").unwrap()[0]
        .req_str("path_d")
        .unwrap();
    assert!(d.starts_with("M "));

    // Extreme-float coordinate difference overflow (1e308 - (-1e308) -> Inf) -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":600,"height":400,"projection":"mercator","center_lon":-1e308,"features":[{"id":"ovf","rings":[[[1e308,0],[1e308,10],[0,10]]]}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );
}

#[test]
fn geo_project_c_abi_and_wasm_inspection() {
    assert_eq!(cap_abi_version(), ABI_VERSION);
    assert_eq!(cap_input_ptr(u32::MAX), 0);
    assert_eq!(cap_dispose(), STATUS_OK);

    let wasm_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace dir")
        .join("target")
        .join("wasm32-unknown-unknown")
        .join("release")
        .join("geo_project_layout_v1.wasm");
    if wasm_path.exists() {
        let bytes = std::fs::read(&wasm_path).expect("read geo_project wasm");
        assert!(
            bytes.len() <= 50 * 1024,
            "geo_project_layout_v1.wasm exceeds 50 KiB: {} bytes",
            bytes.len()
        );
        let summary = inspect_wasm_binary(&bytes).expect("inspect geo_project wasm");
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
