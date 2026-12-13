use gateway_capability_wasm::{
    GatewayEngine,
    engine::{
        CAP_ABI_VERSION, ERR_BAD_INPUT_LEN, ERR_BAD_STATE, ERR_INVALID_PLAN, ERR_LIMIT_EXCEEDED,
        ERR_UNINITIALIZED, ERR_UNKNOWN_OP, ERR_UTF8, STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK,
        STATUS_NEED_TRANSPORT, STATUS_OK, STATUS_YIELD_ITEM,
    },
    json::{JsonValue, parse_json},
};

fn init_plan(eng: &mut GatewayEngine, plan_json: &str) {
    let len = eng.set_input_bytes(plan_json.as_bytes()).expect("set plan");
    assert_eq!(eng.init_plan_from_input(len), STATUS_OK);
}

fn start_op(eng: &mut GatewayEngine, op_id: u32, arg_json: &str) -> (i32, JsonValue) {
    let len = eng.set_input_bytes(arg_json.as_bytes()).expect("set arg");
    let rc = eng.start_from_input(op_id, len);
    let out = std::str::from_utf8(eng.output()).expect("utf8 out");
    let val = if out.is_empty() {
        JsonValue::Null
    } else {
        parse_json(out).expect("parse out json")
    };
    (rc, val)
}

fn on_response(eng: &mut GatewayEngine, status: u32, body: &[u8]) -> (i32, JsonValue) {
    let len = eng.set_input_bytes(body).expect("set resp");
    let rc = eng.on_response_from_input(status, len);
    let out = std::str::from_utf8(eng.output()).expect("utf8 out");
    let val = if out.is_empty() {
        JsonValue::Null
    } else {
        parse_json(out).expect("parse out json")
    };
    (rc, val)
}

fn on_chunk(eng: &mut GatewayEngine, chunk: &[u8], is_eof: bool) -> (i32, String) {
    let len = eng.set_input_bytes(chunk).expect("set chunk");
    let rc = eng.on_chunk_from_input(len, u32::from(is_eof));
    let out = std::str::from_utf8(eng.output())
        .expect("utf8 chunk out")
        .to_owned();
    (rc, out)
}

#[test]
fn get_with_param_substitution_query_and_projection() {
    assert_eq!(gateway_capability_wasm::cap_abi_version(), CAP_ABI_VERSION);

    let plan = r#"{
        "version": 1,
        "ops": [
            {
                "op_id": 0,
                "kind": "http",
                "origin_id": 1,
                "method": "GET",
                "credentials": 0,
                "path_template": "/api/accounts/:account_id/deals/:deal_id",
                "query_params": [
                    { "name": "stage", "arg_field": "stage", "required": true, "max_bytes": 64 },
                    { "name": "limit", "arg_field": "limit", "required": false, "max_bytes": 16 }
                ],
                "fixed_headers": [["accept", "application/json"]],
                "allowed_headers": [{ "name": "x-trace-id", "arg_field": "trace", "max_bytes": 64 }],
                "response_unwrap": "data.deal",
                "response_project": ["id", "title"]
            }
        ]
    }"#;

    let mut eng = GatewayEngine::new();
    init_plan(&mut eng, plan);

    let (rc, req) = start_op(
        &mut eng,
        0,
        r#"{"account_id":"acct-7","deal_id":42,"stage":"negotiation","limit":10,"trace":"tr-9"}"#,
    );
    assert_eq!(rc, STATUS_NEED_TRANSPORT);
    assert_eq!(req.get("origin_id"), Some(&JsonValue::Int(1)));
    assert_eq!(req.get("method"), Some(&JsonValue::Int(0)));
    assert_eq!(req.get("method_name"), None);
    assert_eq!(req.get("credentials"), Some(&JsonValue::Int(0)));
    assert_eq!(req.get("has_body"), Some(&JsonValue::Bool(false)));
    assert_eq!(req.get("body_bytes"), Some(&JsonValue::Array(vec![])));
    assert_eq!(
        req.get("path_segments"),
        Some(&JsonValue::Array(vec![
            JsonValue::Str("api".into()),
            JsonValue::Str("accounts".into()),
            JsonValue::Str("acct-7".into()),
            JsonValue::Str("deals".into()),
            JsonValue::Str("42".into()),
        ]))
    );
    assert_eq!(
        req.get("query_pairs"),
        Some(&JsonValue::Array(vec![
            JsonValue::Array(vec![
                JsonValue::Str("stage".into()),
                JsonValue::Str("negotiation".into()),
            ]),
            JsonValue::Array(vec![
                JsonValue::Str("limit".into()),
                JsonValue::Str("10".into()),
            ]),
        ]))
    );
    assert_eq!(
        req.get("header_pairs"),
        Some(&JsonValue::Array(vec![
            JsonValue::Array(vec![
                JsonValue::Str("accept".into()),
                JsonValue::Str("application/json".into()),
            ]),
            JsonValue::Array(vec![
                JsonValue::Str("x-trace-id".into()),
                JsonValue::Str("tr-9".into()),
            ]),
        ]))
    );

    let raw_resp =
        br#"{"meta":{"ts":1},"data":{"deal":{"title":"Acme","secret":"redact","id":"d-42"}}}"#;
    let (resp_rc, out) = on_response(&mut eng, 200, raw_resp);
    assert_eq!(resp_rc, STATUS_COMPLETE_OK);
    // Canonical JSON sorts keys lexicographically and strips non-projected fields.
    assert_eq!(
        std::str::from_utf8(eng.output()).unwrap(),
        r#"{"id":"d-42","title":"Acme"}"#
    );
    assert_eq!(out.get("secret"), None);
    assert_eq!(eng.dispose(), STATUS_OK);
    assert!(eng.output().is_empty());
}

#[test]
fn post_with_json_body_and_body_budget() {
    let plan = r#"{
        "version": 1,
        "ops": [
            {
                "op_id": 1,
                "kind": "http",
                "origin_id": 1,
                "method": "POST",
                "path_template": "/api/notes",
                "fixed_headers": [["content-type", "application/json"]],
                "body_mode": "json_arg",
                "max_body_bytes": 64
            },
            {
                "op_id": 2,
                "kind": "http",
                "origin_id": 1,
                "method": "PATCH",
                "path_template": "/api/notes/:id",
                "body_mode": "json_field",
                "body_field": "patch",
                "max_body_bytes": 64
            }
        ]
    }"#;

    let mut eng = GatewayEngine::new();
    init_plan(&mut eng, plan);

    let (rc, req) = start_op(&mut eng, 1, r#"{"text":"hello","pinned":true}"#);
    assert_eq!(rc, STATUS_NEED_TRANSPORT);
    assert_eq!(req.get("method"), Some(&JsonValue::Int(1)));
    assert_eq!(req.get("has_body"), Some(&JsonValue::Bool(true)));
    let body_bytes: Vec<u8> = req
        .get("body_bytes")
        .and_then(JsonValue::as_array)
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(
        std::str::from_utf8(&body_bytes).unwrap(),
        r#"{"pinned":true,"text":"hello"}"#
    );

    // Oversized body triggers closed FailureCode::Budget.
    let big = format!(r#"{{"text":"{}"}}"#, "a".repeat(128));
    let (big_rc, big_err) = start_op(&mut eng, 1, &big);
    assert_eq!(big_rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        big_err.get("code"),
        Some(&JsonValue::Str("budget".to_owned()))
    );

    // json_field extracts only the designated field into body_bytes.
    let (patch_rc, patch_req) =
        start_op(&mut eng, 2, r#"{"id":"n-1","patch":{"title":"Updated"}}"#);
    assert_eq!(patch_rc, STATUS_NEED_TRANSPORT);
    assert_eq!(patch_req.get("method"), Some(&JsonValue::Int(3)));
    let patch_body: Vec<u8> = patch_req
        .get("body_bytes")
        .and_then(JsonValue::as_array)
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(
        std::str::from_utf8(&patch_body).unwrap(),
        r#"{"title":"Updated"}"#
    );
}

#[test]
fn pure_local_capability_completes_without_network() {
    let plan = r#"{
        "version": 1,
        "ops": [
            {
                "op_id": 10,
                "kind": "local",
                "local_mode": "static",
                "local_result": {"version": 1, "ready": true}
            },
            {
                "op_id": 11,
                "kind": "local",
                "local_mode": "project",
                "response_project": ["id", "label"]
            }
        ]
    }"#;

    let mut eng = GatewayEngine::new();
    init_plan(&mut eng, plan);

    let (rc1, _) = start_op(&mut eng, 10, "{}");
    assert_eq!(rc1, STATUS_COMPLETE_OK);
    assert_eq!(
        std::str::from_utf8(eng.output()).unwrap(),
        r#"{"ready":true,"version":1}"#
    );

    let (rc2, _) = start_op(&mut eng, 11, r#"{"label":"Alpha","secret":"drop","id":7}"#);
    assert_eq!(rc2, STATUS_COMPLETE_OK);
    assert_eq!(
        std::str::from_utf8(eng.output()).unwrap(),
        r#"{"id":7,"label":"Alpha"}"#
    );

    // Calling on_response after a local op is rejected with ERR_BAD_STATE.
    let len = eng.set_input_bytes(b"{}").unwrap();
    assert_eq!(eng.on_response_from_input(200, len), ERR_BAD_STATE);
}

#[test]
fn ndjson_streaming_chunks_split_and_multi_line() {
    let plan = r#"{
        "version": 1,
        "ops": [
            {
                "op_id": 0,
                "kind": "stream",
                "origin_id": 1,
                "method": "GET",
                "path_template": "/api/events",
                "response_project": ["seq", "kind"],
                "max_response_bytes": 512
            }
        ]
    }"#;

    let mut eng = GatewayEngine::new();
    init_plan(&mut eng, plan);

    let (rc, req) = start_op(&mut eng, 0, "{}");
    assert_eq!(rc, STATUS_NEED_TRANSPORT);
    assert_eq!(
        req.get("path_segments"),
        Some(&JsonValue::Array(vec![
            JsonValue::Str("api".into()),
            JsonValue::Str("events".into()),
        ]))
    );

    // Partial chunk -> STATUS_OK (NEED_MORE).
    let (c1, o1) = on_chunk(&mut eng, br#"{"kind":"open","extra":1,"#, false);
    assert_eq!(c1, STATUS_OK);
    assert!(o1.is_empty());

    // Chunk completing line 1 + full line 2 + blank line + start of line 3.
    let (c2, o2) = on_chunk(
        &mut eng,
        b"\"seq\":1}\r\n\n{\"seq\":2,\"kind\":\"tick\"}\n{\"seq\":3",
        false,
    );
    assert_eq!(c2, STATUS_YIELD_ITEM);
    assert_eq!(o2, r#"{"kind":"open","seq":1}"#);

    // Drain second buffered item with empty chunk.
    let (c3, o3) = on_chunk(&mut eng, b"", false);
    assert_eq!(c3, STATUS_YIELD_ITEM);
    assert_eq!(o3, r#"{"kind":"tick","seq":2}"#);

    // No more complete lines until more bytes arrive.
    let (c4, o4) = on_chunk(&mut eng, b"", false);
    assert_eq!(c4, STATUS_OK);
    assert!(o4.is_empty());

    // Final chunk with EOF completes line 3 without trailing newline.
    let (c5, o5) = on_chunk(&mut eng, br#","kind":"close"}"#, true);
    assert_eq!(c5, STATUS_YIELD_ITEM);
    assert_eq!(o5, r#"{"kind":"close","seq":3}"#);

    // Next drain finishes the stream with STATUS_COMPLETE_OK.
    let (c6, o6) = on_chunk(&mut eng, b"", true);
    assert_eq!(c6, STATUS_COMPLETE_OK);
    assert!(o6.is_empty());
}

#[test]
fn http_error_statuses_map_to_closed_failure_codes() {
    let plan = r#"{
        "version": 1,
        "ops": [{ "op_id": 0, "method": "GET", "path_template": "/api/item" }]
    }"#;
    let cases = [
        (400u32, "protocol"),
        (401, "auth_required"),
        (403, "forbidden"),
        (404, "not_found"),
        (409, "conflict"),
        (413, "budget"),
        (429, "budget"),
        (500, "unavailable"),
        (503, "unavailable"),
    ];

    let mut eng = GatewayEngine::new();
    init_plan(&mut eng, plan);

    for (status, expected_code) in cases {
        let (rc, _) = start_op(&mut eng, 0, "{}");
        assert_eq!(rc, STATUS_NEED_TRANSPORT);
        let (resp_rc, err) = on_response(&mut eng, status, b"{\"error\":\"boom\"}");
        assert_eq!(resp_rc, STATUS_COMPLETE_ERR);
        assert_eq!(
            err.get("code"),
            Some(&JsonValue::Str(expected_code.to_owned())),
            "status {status} should map to {expected_code}"
        );
    }
}

#[test]
fn path_traversal_and_control_char_rejection() {
    let plan = r#"{
        "version": 1,
        "ops": [
            {
                "op_id": 0,
                "method": "GET",
                "path_template": "/api/items/:id",
                "query_params": [{ "name": "q", "arg_field": "q" }],
                "allowed_headers": [{ "name": "x-tag", "arg_field": "tag" }]
            }
        ]
    }"#;

    let mut eng = GatewayEngine::new();
    init_plan(&mut eng, plan);

    for bad_id in [
        "..", ".", "a/b", r"a\b", "a%2fb", "a?b=1", "a#frag", "", "x\ny",
    ] {
        let arg = JsonValue::Object(vec![("id".into(), JsonValue::Str(bad_id.into()))])
            .to_canonical_json();
        let (rc, err) = start_op(&mut eng, 0, &arg);
        assert_eq!(rc, STATUS_COMPLETE_ERR, "bad_id {bad_id:?} must reject");
        assert_eq!(
            err.get("code"),
            Some(&JsonValue::Str("denied".to_owned())),
            "bad_id {bad_id:?} should return denied"
        );
    }

    // Control byte in query param value must be denied.
    let (q_rc, q_err) = start_op(&mut eng, 0, r#"{"id":"ok","q":"abc\nxyz"}"#);
    assert_eq!(q_rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        q_err.get("code"),
        Some(&JsonValue::Str("denied".to_owned()))
    );

    // Control byte in header value must be denied.
    let (h_rc, h_err) = start_op(
        &mut eng,
        0,
        r#"{"id":"ok","q":"ok","tag":"abc\r\nevil: 1"}"#,
    );
    assert_eq!(h_rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        h_err.get("code"),
        Some(&JsonValue::Str("denied".to_owned()))
    );
}

#[test]
fn malformed_inputs_and_plans_never_panic() {
    let mut eng = GatewayEngine::new();

    // Uninitialized start fails cleanly.
    assert_eq!(eng.start_from_input(0, 0), ERR_UNINITIALIZED);
    assert_eq!(eng.on_response_from_input(200, 0), ERR_BAD_STATE);
    assert_eq!(eng.on_chunk_from_input(0, 1), ERR_BAD_STATE);

    // Invalid UTF-8 plan.
    let len = eng.set_input_bytes(&[0xFF, 0xFE, 0xFD]).unwrap();
    assert_eq!(eng.init_plan_from_input(len), ERR_UTF8);

    // Invalid plan JSON / bad version / traversal in template / forbidden actor header / GET with body.
    for bad_plan in [
        "",
        "{not json",
        r#"{"version":2,"ops":[]}"#,
        r#"{"version":1,"ops":[{"path_template":"/api/../secret"}]}"#,
        r#"{"version":1,"ops":[{"path_template":"no-leading-slash"}]}"#,
        r#"{"version":1,"ops":[{"path_template":"/api/x","method":"GET","body_mode":"json_arg"}]}"#,
        r#"{"version":1,"ops":[{"path_template":"/api/x","allowed_headers":[{"name":"authorization"}]}]}"#,
        r#"{"version":1,"ops":[{"op_id":1,"path_template":"/a"},{"op_id":1,"path_template":"/b"}]}"#,
    ] {
        let len = eng.set_input_bytes(bad_plan.as_bytes()).unwrap();
        assert_eq!(
            eng.init_plan_from_input(len),
            ERR_INVALID_PLAN,
            "plan must be rejected: {bad_plan}"
        );
    }

    // Valid plan loaded, then malformed arg / unknown op / oversized len / bad response JSON.
    init_plan(
        &mut eng,
        r#"{"version":1,"ops":[{"op_id":0,"path_template":"/api/x","max_response_bytes":32}]}"#,
    );
    assert_eq!(eng.start_from_input(99, 0), ERR_UNKNOWN_OP);
    assert_eq!(eng.start_from_input(0, 999_999), ERR_BAD_INPUT_LEN);

    let (arg_rc, arg_err) = start_op(&mut eng, 0, "{bad json");
    assert_eq!(arg_rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        arg_err.get("code"),
        Some(&JsonValue::Str("protocol".to_owned()))
    );

    // Oversized response returns budget error.
    let (s_rc, _) = start_op(&mut eng, 0, "{}");
    assert_eq!(s_rc, STATUS_NEED_TRANSPORT);
    let (r_rc, r_err) = on_response(&mut eng, 200, b"{\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\":1}");
    assert_eq!(r_rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        r_err.get("code"),
        Some(&JsonValue::Str("budget".to_owned()))
    );

    // Malformed response JSON returns protocol error.
    let (s_rc, _) = start_op(&mut eng, 0, "{}");
    assert_eq!(s_rc, STATUS_NEED_TRANSPORT);
    let (r_rc, r_err) = on_response(&mut eng, 200, b"not-json");
    assert_eq!(r_rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        r_err.get("code"),
        Some(&JsonValue::Str("protocol".to_owned()))
    );

    // Deeply nested JSON never overflows stack.
    let deep = format!("{}{}", "[".repeat(80), "]".repeat(80));
    let (d_rc, d_err) = start_op(&mut eng, 0, &deep);
    assert_eq!(d_rc, STATUS_COMPLETE_ERR);
    assert_eq!(
        d_err.get("code"),
        Some(&JsonValue::Str("budget".to_owned()))
    );

    // Oversized input reservation returns None / ERR_LIMIT_EXCEEDED.
    assert!(eng.reserve_input(2 * 1024 * 1024).is_none());
    assert_eq!(
        eng.set_input_bytes(&vec![0u8; 2 * 1024 * 1024]),
        Err(ERR_LIMIT_EXCEEDED)
    );
}

#[test]
fn decimal_preservation_array_projection_and_empty_204_response() {
    let plan = r#"{
        "version": 1,
        "ops": [
            {
                "op_id": 0,
                "method": "GET",
                "credentials": "same-origin",
                "path_template": "/api/prices",
                "response_unwrap": "items",
                "response_project": ["sku", "amount"]
            },
            {
                "op_id": 1,
                "method": "DELETE",
                "path_template": "/api/prices/:sku"
            }
        ]
    }"#;
    let mut eng = GatewayEngine::new();
    init_plan(&mut eng, plan);

    let (rc, req) = start_op(&mut eng, 0, "{}");
    assert_eq!(rc, STATUS_NEED_TRANSPORT);
    assert_eq!(req.get("credentials"), Some(&JsonValue::Int(1)));

    let (r_rc, _) = on_response(
        &mut eng,
        200,
        br#"{"items":[{"sku":"A1","amount":19.90,"internal":true},{"sku":"B2","amount":0.05}]}"#,
    );
    assert_eq!(r_rc, STATUS_COMPLETE_OK);
    // Exact decimal representation preserved without IEEE float drift.
    assert_eq!(
        std::str::from_utf8(eng.output()).unwrap(),
        r#"[{"amount":19.90,"sku":"A1"},{"amount":0.05,"sku":"B2"}]"#
    );

    // DELETE returning 204 No Content with empty body completes cleanly with null.
    let (d_rc, d_req) = start_op(&mut eng, 1, r#"{"sku":"A1"}"#);
    assert_eq!(d_rc, STATUS_NEED_TRANSPORT);
    assert_eq!(d_req.get("method"), Some(&JsonValue::Int(4)));
    assert_eq!(d_req.get("has_body"), Some(&JsonValue::Bool(false)));
    let (resp_rc, _) = on_response(&mut eng, 204, b"");
    assert_eq!(resp_rc, STATUS_COMPLETE_OK);
    assert_eq!(std::str::from_utf8(eng.output()).unwrap(), "null");
}

#[test]
fn canonical_request_omits_method_name_and_rejects_forbidden_or_duplicate_headers() {
    let plan = r#"{
        "version": 1,
        "ops": [
            { "op_id": 0, "method": "GET", "path_template": "/a" },
            { "op_id": 1, "method": "POST", "path_template": "/a" },
            { "op_id": 2, "method": "PUT", "path_template": "/a" },
            { "op_id": 3, "method": "PATCH", "path_template": "/a" },
            { "op_id": 4, "method": "DELETE", "path_template": "/a" }
        ]
    }"#;
    let mut eng = GatewayEngine::new();
    init_plan(&mut eng, plan);
    for expected_method in 0..=4i64 {
        let (rc, req) = start_op(&mut eng, expected_method as u32, "{}");
        assert_eq!(rc, STATUS_NEED_TRANSPORT);
        assert_eq!(req.get("method"), Some(&JsonValue::Int(expected_method)));
        assert_eq!(req.get("method_name"), None);
    }

    // Forbidden host-custody headers in fixed_headers and duplicate headers must be rejected.
    for bad_plan in [
        r#"{"version":1,"ops":[{"path_template":"/a","fixed_headers":[["authorization","Bearer x"]]}]}"#,
        r#"{"version":1,"ops":[{"path_template":"/a","fixed_headers":[["cookie","sid=1"]]}]}"#,
        r#"{"version":1,"ops":[{"path_template":"/a","fixed_headers":[["accept","a"],["accept","b"]]}]}"#,
        r#"{"version":1,"ops":[{"path_template":"/a","fixed_headers":[["x-id","1"]],"allowed_headers":[{"name":"x-id"}]}]}"#,
    ] {
        let len = eng.set_input_bytes(bad_plan.as_bytes()).unwrap();
        assert_eq!(
            eng.init_plan_from_input(len),
            ERR_INVALID_PLAN,
            "plan must be rejected: {bad_plan}"
        );
    }
}

#[test]
fn approved_third_party_origin_propagation_and_omitted_optional_query_params() {
    let plan = r#"{
        "version": 1,
        "ops": [
            {
                "op_id": 0,
                "kind": "http",
                "origin_id": 2,
                "origin": "https://api.partner.example:8443",
                "method": "GET",
                "path_template": "/v1/deals",
                "query_params": [
                    { "name": "stage", "arg_field": "stage", "required": true, "max_bytes": 32 },
                    { "name": "cursor", "arg_field": "cursor", "required": false, "max_bytes": 64 }
                ]
            },
            {
                "op_id": 1,
                "kind": "http",
                "origin_id": 3,
                "origin": "http://127.0.0.1:41234",
                "method": "GET",
                "path_template": "/ping"
            }
        ]
    }"#;

    let mut eng = GatewayEngine::new();
    init_plan(&mut eng, plan);

    // Omitted optional query param `cursor` MUST still emit `["cursor", null]`
    // in canonical plan order so 2-field `CHANNEL_QUERY` broker fields align.
    let (rc, req) = start_op(&mut eng, 0, r#"{"stage":"open"}"#);
    assert_eq!(rc, STATUS_NEED_TRANSPORT);
    assert_eq!(req.get("origin_id"), Some(&JsonValue::Int(2)));
    assert_eq!(
        req.get("origin"),
        Some(&JsonValue::Str("https://api.partner.example:8443".into()))
    );
    assert_eq!(
        req.get("query_pairs"),
        Some(&JsonValue::Array(vec![
            JsonValue::Array(vec![
                JsonValue::Str("stage".into()),
                JsonValue::Str("open".into()),
            ]),
            JsonValue::Array(vec![JsonValue::Str("cursor".into()), JsonValue::Null]),
        ]))
    );

    // Distinct origin_id=3 and loopback HTTP origin preserved verbatim.
    let (rc2, req2) = start_op(&mut eng, 1, "{}");
    assert_eq!(rc2, STATUS_NEED_TRANSPORT);
    assert_eq!(req2.get("origin_id"), Some(&JsonValue::Int(3)));
    assert_eq!(
        req2.get("origin"),
        Some(&JsonValue::Str("http://127.0.0.1:41234".into()))
    );

    // Reject invalid origins and reserved origin_id=0 on HTTP/stream ops.
    for bad_plan in [
        r#"{"version":1,"ops":[{"kind":"http","origin_id":0,"path_template":"/a"}]}"#,
        r#"{"version":1,"ops":[{"kind":"stream","origin_id":0,"path_template":"/a"}]}"#,
        r#"{"version":1,"ops":[{"kind":"http","origin_id":2,"origin":"https://api.example.com/path","path_template":"/a"}]}"#,
        r#"{"version":1,"ops":[{"kind":"http","origin_id":2,"origin":"https://api.example.com/","path_template":"/a"}]}"#,
        r#"{"version":1,"ops":[{"kind":"http","origin_id":2,"origin":"https://user@api.example.com","path_template":"/a"}]}"#,
        r#"{"version":1,"ops":[{"kind":"http","origin_id":2,"origin":"javascript:alert(1)","path_template":"/a"}]}"#,
        r#"{"version":1,"ops":[{"kind":"http","origin_id":2,"origin":"https://api.example.com:0","path_template":"/a"}]}"#,
        r#"{"version":1,"ops":[{"kind":"local","origin":"https://api.example.com"}]}"#,
    ] {
        let len = eng.set_input_bytes(bad_plan.as_bytes()).unwrap();
        assert_eq!(
            eng.init_plan_from_input(len),
            ERR_INVALID_PLAN,
            "plan must be rejected: {bad_plan}"
        );
    }
}

#[test]
fn required_query_params_default_true_reject_missing_and_preserve_empty_string() {
    let plan = r#"{
        "version": 1,
        "ops": [
            {
                "op_id": 0,
                "kind": "http",
                "origin_id": 1,
                "method": "GET",
                "path_template": "/api/search",
                "query_params": [
                    { "name": "q", "arg_field": "q", "max_bytes": 64 },
                    { "name": "tag", "arg_field": "tag", "required": true, "max_bytes": 32 },
                    { "name": "cursor", "arg_field": "cursor", "required": false, "max_bytes": 64 }
                ]
            }
        ]
    }"#;

    let mut eng = GatewayEngine::new();
    init_plan(&mut eng, plan);

    // Missing required query param (`q` omitted `required` in plan -> defaults to `true`) MUST fail with `rc = 3`, `protocol`.
    let (rc_missing_default, err_missing_default) = start_op(&mut eng, 0, r#"{"tag":"v1"}"#);
    assert_eq!(rc_missing_default, STATUS_COMPLETE_ERR);
    assert_eq!(
        err_missing_default.get("code"),
        Some(&JsonValue::Str("protocol".into()))
    );

    // Explicit JSON `null` for required query param MUST fail with `rc = 3`, `protocol`.
    let (rc_null_default, err_null_default) = start_op(&mut eng, 0, r#"{"q":null,"tag":"v1"}"#);
    assert_eq!(rc_null_default, STATUS_COMPLETE_ERR);
    assert_eq!(
        err_null_default.get("code"),
        Some(&JsonValue::Str("protocol".into()))
    );
    let (rc_null_explicit, err_null_explicit) = start_op(&mut eng, 0, r#"{"q":"ok","tag":null}"#);
    assert_eq!(rc_null_explicit, STATUS_COMPLETE_ERR);
    assert_eq!(
        err_null_explicit.get("code"),
        Some(&JsonValue::Str("protocol".into()))
    );

    // Present empty string `""` for required query params MUST be emitted as `[name, ""]` (NOT omitted/null),
    // while omitted optional `cursor` emits `["cursor", null]`.
    let (rc_empty, req_empty) = start_op(&mut eng, 0, r#"{"q":"","tag":""}"#);
    assert_eq!(rc_empty, STATUS_NEED_TRANSPORT);
    assert_eq!(
        req_empty.get("query_pairs"),
        Some(&JsonValue::Array(vec![
            JsonValue::Array(vec![JsonValue::Str("q".into()), JsonValue::Str("".into())]),
            JsonValue::Array(vec![
                JsonValue::Str("tag".into()),
                JsonValue::Str("".into())
            ]),
            JsonValue::Array(vec![JsonValue::Str("cursor".into()), JsonValue::Null]),
        ]))
    );

    // Optional `cursor` given explicit `""` emits `["cursor", ""]` (distinct from omitted `["cursor", null]`).
    let (rc_opt_empty, req_opt_empty) =
        start_op(&mut eng, 0, r#"{"q":"alpha","tag":"t","cursor":""}"#);
    assert_eq!(rc_opt_empty, STATUS_NEED_TRANSPORT);
    assert_eq!(
        req_opt_empty.get("query_pairs"),
        Some(&JsonValue::Array(vec![
            JsonValue::Array(vec![
                JsonValue::Str("q".into()),
                JsonValue::Str("alpha".into()),
            ]),
            JsonValue::Array(vec![
                JsonValue::Str("tag".into()),
                JsonValue::Str("t".into()),
            ]),
            JsonValue::Array(vec![
                JsonValue::Str("cursor".into()),
                JsonValue::Str("".into()),
            ]),
        ]))
    );

    // Non-boolean `required` in plan JSON MUST be rejected with ERR_INVALID_PLAN.
    let bad_plan = r#"{"version":1,"ops":[{"path_template":"/a","query_params":[{"name":"q","required":"yes"}]}]}"#;
    let len = eng.set_input_bytes(bad_plan.as_bytes()).unwrap();
    assert_eq!(eng.init_plan_from_input(len), ERR_INVALID_PLAN);
}
