use std::path::PathBuf;

use layout_cap_abi::{
    ABI_VERSION, AbiState, CapError, ERR_BAD_INPUT_LEN, JsonVal, JsonWriter, MAX_INPUT_BYTES,
    STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, STATUS_OK, fmt_num, invoke_json, parse, round2,
    wasm_inspect::inspect_wasm_binary,
};

#[test]
fn json_parse_numbers_strings_and_escapes() {
    let val =
        parse(r#"{"a":12.345,"b":-0.5e2,"c":"hi\n\"\\u\u0041\uD83D\uDE00","d":[true,false,null]}"#)
            .expect("parse valid json");
    assert!((val.req_f64("a").unwrap() - 12.345).abs() < 1e-9);
    assert!((val.req_f64("b").unwrap() - (-50.0)).abs() < 1e-9);
    assert_eq!(val.req_str("c").unwrap(), "hi\n\"\\uA\u{1F600}");
    let arr = val.req_array("d").unwrap();
    assert_eq!(arr.len(), 3);
    assert_eq!(arr[0].as_bool(), Some(true));
    assert_eq!(arr[1].as_bool(), Some(false));
    assert!(arr[2].is_null());
}

#[test]
fn fmt_num_and_round2_never_emit_nan_or_inf_or_neg_zero() {
    assert_eq!(round2(f64::NAN), 0.0);
    assert_eq!(round2(f64::INFINITY), 0.0);
    assert_eq!(round2(f64::NEG_INFINITY), 0.0);
    assert_eq!(round2(-0.0001).to_bits(), 0.0_f64.to_bits());
    assert_eq!(round2(12.346), 12.35);

    let cases = [
        (0.0, "0"),
        (-0.0, "0"),
        (-0.001, "0"),
        (f64::NAN, "0"),
        (f64::INFINITY, "0"),
        (f64::NEG_INFINITY, "0"),
        (12.0, "12"),
        (12.50, "12.5"),
        (12.345, "12.35"),
        (-3.07, "-3.07"),
    ];
    for (input, expected) in cases {
        let mut s = String::new();
        fmt_num(&mut s, input);
        assert_eq!(s, expected, "input={input}");
    }
}

#[test]
fn json_writer_and_abi_state_contracts() {
    fn echo(_op: u32, input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
        let x = input.req_f64("x")?;
        out.begin_obj();
        out.field_num("x", x);
        out.field_str("msg", "a\"b\nc");
        out.end_obj();
        Ok(())
    }

    assert_eq!(ABI_VERSION, 1);

    let (rc, out) = invoke_json(r#"{"x":3.14159}"#, echo);
    assert_eq!(rc, STATUS_COMPLETE_OK);
    assert_eq!(out, r#"{"x":3.14,"msg":"a\"b\nc"}"#);

    let (rc, err_out) = invoke_json(r#"{"x":"bad"}"#, echo);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    let parsed = parse(&err_out).expect("error payload is valid JSON");
    assert_eq!(parsed.req_str("code").unwrap(), "invalid_input");

    let (rc, err_out) = invoke_json(r#"{malformed"#, echo);
    assert_eq!(rc, STATUS_COMPLETE_ERR);
    let parsed = parse(&err_out).expect("syntax error is valid JSON");
    assert_eq!(parsed.req_str("code").unwrap(), "invalid_input");

    let mut state = AbiState::new();
    assert!(state.reserve_input(MAX_INPUT_BYTES + 1).is_none());
    assert!(state.reserve_input(64).is_some());
    assert_eq!(state.start(0, 128, echo), ERR_BAD_INPUT_LEN);
    assert_eq!(state.dispose(), STATUS_OK);
    assert!(state.output().is_empty());
}

#[test]
fn wasm_inspect_detects_imports_and_validates_built_modules() {
    // Minimal synthetic WASM with 1 import ("env"."fetch") to confirm parser catches imports.
    let mut rogue = Vec::new();
    rogue.extend_from_slice(b"\0asm\x01\x00\x00\x00");
    // Type section (id=1): 1 func type () -> ()
    rogue.extend_from_slice(&[1, 4, 1, 0x60, 0, 0]);
    // Import section (id=2): 1 func import env.fetch type 0
    rogue.extend_from_slice(&[
        2, 13, 1, 3, b'e', b'n', b'v', 5, b'f', b'e', b't', b'c', b'h', 0x00, 0,
    ]);
    let summary = inspect_wasm_binary(&rogue).expect("parse synthetic rogue wasm");
    assert_eq!(summary.imports.len(), 1);
    assert_eq!(summary.imports[0].module, "env");
    assert_eq!(summary.imports[0].name, "fetch");

    // Inspect compiled release WASM modules when present.
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let release_dir = manifest_dir
        .parent()
        .expect("workspace dir")
        .join("target")
        .join("wasm32-unknown-unknown")
        .join("release");

    let modules = [
        "sankey_layout_v1.wasm",
        "treemap_layout_v1.wasm",
        "force_layout_v1.wasm",
        "contour_layout_v1.wasm",
        "hierarchy_layout_v1.wasm",
        "chord_layout_v1.wasm",
        "geo_project_layout_v1.wasm",
    ];
    let required_exports = [
        "memory",
        "cap_abi_version",
        "cap_input_ptr",
        "cap_output_ptr",
        "cap_output_len",
        "cap_start",
        "cap_dispose",
    ];

    for name in modules {
        let path = release_dir.join(name);
        if !path.exists() {
            continue;
        }
        let bytes = std::fs::read(&path).expect("read wasm artifact");
        assert!(
            bytes.len() <= 50 * 1024,
            "{name} exceeds 50 KiB raw budget: {} bytes",
            bytes.len()
        );
        let summary = inspect_wasm_binary(&bytes).expect("inspect compiled wasm");
        assert!(
            summary.imports.is_empty(),
            "{name} must have 0 WASM imports, found {:?}",
            summary.imports
        );
        for req in required_exports {
            assert!(
                summary.exports.iter().any(|e| e == req),
                "{name} missing required export '{req}', exports={:?}",
                summary.exports
            );
        }
    }
}

#[test]
fn json_parse_leading_fractional_zeros() {
    let cases: [(&str, f64); 7] = [
        ("0.05", 0.05),
        ("0.001", 0.001),
        ("-0.00025", -0.00025),
        ("0.005e-2", 0.00005),
        ("0.0000", 0.0),
        ("1.005", 1.005),
        ("0.0000001", 0.0000001),
    ];
    for (src, expected) in cases {
        let val = parse(src).unwrap_or_else(|e| panic!("failed to parse {src}: {e:?}"));
        let got = val.as_f64().expect("number");
        let tol = (expected.abs() * 1e-12).max(1e-15);
        assert!(
            (got - expected).abs() <= tol,
            "src={src}: expected {expected}, got {got}"
        );
    }
}

#[test]
fn json_object_duplicate_keys_last_wins_and_large_object_linear() {
    let dup = parse(r#"{"a":1,"b":2,"a":3,"b":4,"a":5}"#).expect("parse dup keys");
    assert_eq!(dup.req_i64("a").unwrap(), 5);
    assert_eq!(dup.req_i64("b").unwrap(), 4);

    // 20,000 distinct keys should parse quickly in O(K) time (well under node limit).
    let mut big = String::with_capacity(20_000 * 14);
    big.push('{');
    for i in 0..20_000 {
        if i > 0 {
            big.push(',');
        }
        big.push('"');
        big.push('k');
        big.push_str(&i.to_string());
        big.push_str("\":");
        big.push_str(&i.to_string());
    }
    big.push('}');
    let parsed = parse(&big).expect("parse 20k-key object");
    assert_eq!(parsed.req_i64("k0").unwrap(), 0);
    assert_eq!(parsed.req_i64("k19999").unwrap(), 19_999);
}

#[test]
fn wasm_inspect_rejects_malformed_sections() {
    // sec_id = 2 (Import), sec_len = 0, followed by a valid custom section.
    // Without section slicing, read_varu32 could read past sec_end into the next section.
    let mut bad_zero_len_import = Vec::new();
    bad_zero_len_import.extend_from_slice(b"\0asm\x01\x00\x00\x00");
    bad_zero_len_import.extend_from_slice(&[2, 0]);
    bad_zero_len_import.extend_from_slice(&[0, 1, 0]);
    assert!(
        inspect_wasm_binary(&bad_zero_len_import).is_err(),
        "empty import section (missing count) must fail"
    );

    // Import section with trailing garbage byte after 0-count.
    let mut trailing_import = Vec::new();
    trailing_import.extend_from_slice(b"\0asm\x01\x00\x00\x00");
    trailing_import.extend_from_slice(&[2, 2, 0, 0xff]);
    assert!(
        inspect_wasm_binary(&trailing_import).is_err(),
        "import section with trailing bytes must fail"
    );

    // Export section with sec_len = 0 followed by trailing section.
    let mut bad_zero_len_export = Vec::new();
    bad_zero_len_export.extend_from_slice(b"\0asm\x01\x00\x00\x00");
    bad_zero_len_export.extend_from_slice(&[7, 0, 0, 1, 0]);
    assert!(
        inspect_wasm_binary(&bad_zero_len_export).is_err(),
        "empty export section must fail"
    );

    // Export section with trailing garbage byte.
    let mut trailing_export = Vec::new();
    trailing_export.extend_from_slice(b"\0asm\x01\x00\x00\x00");
    trailing_export.extend_from_slice(&[7, 2, 0, 0xaa]);
    assert!(
        inspect_wasm_binary(&trailing_export).is_err(),
        "export section with trailing bytes must fail"
    );
}

#[test]
fn cap_error_to_json_never_truncates_into_invalid_json() {
    let huge_ascii = CapError::invalid("x".repeat(10_000));
    let json1 = huge_ascii.to_json();
    let parsed1 = parse(&json1).expect("oversized ASCII error must still be valid JSON");
    assert_eq!(parsed1.req_str("code").unwrap(), "invalid_input");
    assert!(!parsed1.req_str("message").unwrap().is_empty());

    // Control chars expand 6x (`\u0001`), overflowing 4096 bytes even for 1000 chars.
    let ctrl_bomb = CapError::budget("\x01".repeat(1_000));
    let json2 = ctrl_bomb.to_json();
    let parsed2 = parse(&json2).expect("control-char bomb error must still be valid JSON");
    assert_eq!(parsed2.req_str("code").unwrap(), "budget");
    assert!(!parsed2.req_str("message").unwrap().is_empty());

    // Multibyte UTF-8 characters near truncation boundary.
    let utf8_huge = CapError::invalid("\u{1F600}".repeat(2_000));
    let json3 = utf8_huge.to_json();
    let parsed3 = parse(&json3).expect("multibyte UTF-8 oversized error must be valid JSON");
    assert_eq!(parsed3.req_str("code").unwrap(), "invalid_input");
}
