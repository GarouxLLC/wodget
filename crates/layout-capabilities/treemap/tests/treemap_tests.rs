use layout_cap_abi::{STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, invoke_json, parse};
use treemap_layout_v1::layout::handle;

fn sample_treemap_input(tiling: &str) -> String {
    format!(
        r#"{{
            "width": 800,
            "height": 500,
            "padding_outer": 6,
            "padding_inner": 4,
            "header_height": 18,
            "tiling": "{tiling}",
            "items": [
                {{"id": "root", "parent_id": "", "value": 0}},
                {{"id": "compute", "parent_id": "root", "value": 0}},
                {{"id": "storage", "parent_id": "root", "value": 0}},
                {{"id": "ec2", "parent_id": "compute", "value": 45}},
                {{"id": "lambda", "parent_id": "compute", "value": 15}},
                {{"id": "s3", "parent_id": "storage", "value": 25}},
                {{"id": "rds", "parent_id": "storage", "value": 15}}
            ]
        }}"#
    )
}

#[test]
fn treemap_all_tiling_modes_deterministic_and_contained() {
    for mode in ["squarify", "binary", "slice_dice"] {
        let input = sample_treemap_input(mode);
        let (rc1, out1) = invoke_json(&input, handle);
        let (rc2, out2) = invoke_json(&input, handle);
        assert_eq!(rc1, STATUS_COMPLETE_OK, "mode={mode} err={out1}");
        assert_eq!(rc2, STATUS_COMPLETE_OK);
        assert_eq!(out1, out2, "mode={mode} must be deterministic");
        assert!(!out1.contains("NaN"));
        assert!(!out1.contains("Infinity"));

        let parsed = parse(&out1).expect("valid JSON");
        let groups = parsed.req_array("groups").unwrap();
        let leaves = parsed.req_array("leaves").unwrap();
        assert_eq!(groups.len(), 3);
        assert_eq!(leaves.len(), 4);

        // Verify share_pct sums to 100 and every leaf fits inside viewport.
        let mut share_sum = 0.0;
        for leaf in leaves {
            let x = leaf.req_f64("x").unwrap();
            let y = leaf.req_f64("y").unwrap();
            let w = leaf.req_f64("w").unwrap();
            let h = leaf.req_f64("h").unwrap();
            assert!(x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0);
            assert!(x + w <= 800.01 && y + h <= 500.01);
            share_sum += leaf.req_f64("share_pct").unwrap();
        }
        assert!(
            (share_sum - 100.0).abs() < 0.05,
            "mode={mode} share_sum={share_sum}"
        );
    }
}

#[test]
fn treemap_numerical_hygiene_edge_cases() {
    let cases = [
        // Empty
        r#"{"width":400,"height":300,"items":[]}"#,
        // Single item
        r#"{"width":400,"height":300,"items":[{"id":"only","parent_id":"","value":42}]}"#,
        // Zero values
        r#"{"width":400,"height":300,"items":[{"id":"a","parent_id":"","value":0},{"id":"b","parent_id":"","value":0}]}"#,
        // Extreme padding larger than canvas + extreme aspect ratio
        r#"{"width":20,"height":10000,"padding_outer":50,"padding_inner":30,"header_height":40,"items":[{"id":"g","parent_id":"","value":0},{"id":"a","parent_id":"g","value":10},{"id":"b","parent_id":"g","value":5}]}"#,
    ];

    for case in cases {
        let (rc, out) = invoke_json(case, handle);
        assert_eq!(rc, STATUS_COMPLETE_OK, "case={case} out={out}");
        assert!(!out.contains("NaN"));
        assert!(!out.contains("Infinity"));
        let parsed = parse(&out).unwrap();
        for leaf in parsed.req_array("leaves").unwrap() {
            assert!(leaf.req_f64("w").unwrap() >= 0.0);
            assert!(leaf.req_f64("h").unwrap() >= 0.0);
        }
    }
}

#[test]
fn treemap_rejects_negative_values_cycles_and_budgets() {
    // Negative value
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":300,"items":[{"id":"a","parent_id":"","value":-5}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Cyclic parent_id
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":300,"items":[{"id":"a","parent_id":"b","value":1},{"id":"b","parent_id":"a","value":1}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Depth > 8 -> budget (chain of 10 nodes -> depth 9)
    let mut deep = String::from(r#"{"width":400,"height":300,"items":["#);
    for d in 0..10 {
        if d > 0 {
            deep.push(',');
        }
        let parent = if d == 0 {
            String::new()
        } else {
            format!("n{}", d - 1)
        };
        deep.push_str(&format!(
            r#"{{"id":"n{d}","parent_id":"{parent}","value":1}}"#
        ));
    }
    deep.push_str("]}");
    let (rc, out) = invoke_json(&deep, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // > 2000 nodes -> budget
    let mut many = String::from(r#"{"width":400,"height":300,"items":["#);
    for i in 0..2001 {
        if i > 0 {
            many.push(',');
        }
        many.push_str(&format!(r#"{{"id":"n{i}","parent_id":"","value":1}}"#));
    }
    many.push_str("]}");
    let (rc, out) = invoke_json(&many, handle);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(parse(&out).unwrap().req_str("code").unwrap(), "budget");

    // Extreme-float aggregated child sum overflow (1e308 + 1e308 -> Inf) -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":300,"items":[{"id":"r","parent_id":"","value":0},{"id":"a","parent_id":"r","value":1e308},{"id":"b","parent_id":"r","value":1e308}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Extreme-float root sum overflow (1e308 + 1e308 -> Inf) -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":400,"height":300,"items":[{"id":"a","parent_id":"","value":1e308},{"id":"b","parent_id":"","value":1e308}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );

    // Work rect area overflow via padding_inner on extreme viewport -> invalid_input
    let (rc, out) = invoke_json(
        r#"{"width":1e154,"height":1e154,"padding_inner":1e154,"tiling":"squarify","items":[{"id":"a","parent_id":"","value":10},{"id":"b","parent_id":"","value":20}]}"#,
        handle,
    );
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        parse(&out).unwrap().req_str("code").unwrap(),
        "invalid_input"
    );
}

#[test]
fn treemap_squarify_tiny_values_and_extreme_viewport_stay_finite() {
    // Tiny positive values (5e-306): total_area / total_val would overflow f64,
    // but (agg_value / total_val) * total_area stays exact and finite.
    let tiny_in = r#"{
        "width": 800,
        "height": 500,
        "tiling": "squarify",
        "items": [
            {"id": "a", "parent_id": "", "value": 5e-306},
            {"id": "b", "parent_id": "", "value": 5e-306},
            {"id": "c", "parent_id": "", "value": 5e-306}
        ]
    }"#;
    let (rc, out) = invoke_json(tiny_in, handle);
    assert_eq!(rc, STATUS_COMPLETE_OK, "tiny_in failed: {out}");
    assert!(!out.contains("NaN"));
    assert!(!out.contains("Infinity"));
    let parsed = parse(&out).unwrap();
    let leaves = parsed.req_array("leaves").unwrap();
    assert_eq!(leaves.len(), 3);
    let mut area_sum = 0.0;
    for leaf in leaves {
        let w = leaf.req_f64("w").unwrap();
        let h = leaf.req_f64("h").unwrap();
        assert!(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0);
        area_sum += w * h;
    }
    assert!(
        (area_sum - 400_000.0).abs() < 10.0,
        "expected full viewport coverage, got area_sum={area_sum}"
    );

    // Extreme finite viewport (1e154 x 1e154 -> area 1e308 < f64::MAX)
    let extreme_in = r#"{
        "width": 1e154,
        "height": 1e154,
        "tiling": "squarify",
        "items": [
            {"id": "a", "parent_id": "", "value": 60},
            {"id": "b", "parent_id": "", "value": 30},
            {"id": "c", "parent_id": "", "value": 10}
        ]
    }"#;
    let (rc, out) = invoke_json(extreme_in, handle);
    assert_eq!(rc, STATUS_COMPLETE_OK, "extreme_in failed: {out}");
    assert!(!out.contains("NaN"));
    assert!(!out.contains("Infinity"));
    let parsed = parse(&out).unwrap();
    let leaves = parsed.req_array("leaves").unwrap();
    assert_eq!(leaves.len(), 3);
    for leaf in leaves {
        let x = leaf.req_f64("x").unwrap();
        let y = leaf.req_f64("y").unwrap();
        let w = leaf.req_f64("w").unwrap();
        let h = leaf.req_f64("h").unwrap();
        assert!(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite());
        assert!(w > 0.0 && h > 0.0);
    }
}
