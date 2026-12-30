//! Comprehensive positive, negative, overflow, and injection tests for
//! Pre-Stage 6B Rust transport lowering, byte-budget accounting, response
//! header measurement, and neutral stream-start rule matching in
//! `fetch-broker-wasm`.

use fetch_broker_wasm::{
    Broker,
    transport::{
        DirectRouteLowerInput, DirectWirePlan, ERR_KIND_BUDGET, ERR_KIND_DENIED, ERR_KIND_PROTOCOL,
        LOWER_MODE_DIRECT_ROUTE, LOWER_MODE_RAW_FETCH, LOWER_MODE_WASM_CAP,
        NEUTRAL_MAX_TRANSPORT_URL_BYTES, RESP_HDR_BYTES_EXCEEDED, RESP_HDR_COUNT_EXCEEDED,
        RESP_HDR_OK, RequestBudgetInput, RouteMeta, StreamStartRule, TRANSPORT_NEUTRAL,
        TRANSPORT_OTHER, TRANSPORT_WIRE, WIRE_MAX_ROUTE_URL_BYTES, WIRE_PARAM_PATH,
        WIRE_PARAM_QUERY, WasmCapLowerInput, check_request_byte_budget, lower_direct_route_request,
        lower_raw_fetch_request, lower_wasm_cap_request, match_stream_start_rules,
        measure_response_headers,
    },
    unified::{COMPLETION_END, COMPLETION_FAILED, COMPLETION_OK},
    wire::{
        CHANNEL_HEADER, CHANNEL_PATH, CHANNEL_QUERY, ERR_INVALID_TAG, ERR_TRAILING_BYTES,
        ERR_TRUNCATED, METHOD_GET, METHOD_POST, ORIGIN_SAME,
    },
};

fn base_meta() -> RouteMeta {
    RouteMeta {
        local_only: false,
        transport: TRANSPORT_NEUTRAL,
        has_stream_limits: false,
        has_request_bytes: true,
        request_bytes: 4096,
        has_route_origin: true,
        route_origin: "https://api.example.com".to_owned(),
        route_plan_origin: 2,
        page_origin: "https://app.example.com".to_owned(),
        page_href: "https://app.example.com/".to_owned(),
        origins: vec![("https://api.example.com".to_owned(), 2)],
    }
}

fn push_u32(out: &mut Vec<u8>, v: usize) {
    out.extend_from_slice(&(v as u32).to_le_bytes());
}

fn push_bytes(out: &mut Vec<u8>, b: &[u8]) {
    push_u32(out, b.len());
    out.extend_from_slice(b);
}

#[test]
fn credential_charge_uses_checked_canonical_measurements() {
    let mut broker = Broker::new();
    let request = |kind, limit, headers, fields, body| {
        let mut bytes = vec![kind | 0x80, 0, 0, 1];
        push_u32(&mut bytes, limit);
        push_bytes(&mut bytes, b"https://example.org/x");
        for n in [headers, fields, body] {
            push_u32(&mut bytes, n);
        }
        bytes
    };
    let http = request(TRANSPORT_NEUTRAL, 36, 10, 7, 5);
    if !cfg!(feature = "candidate-host") {
        assert_eq!(broker.check_request_budget_bytes(&http), ERR_INVALID_TAG);
        return;
    }
    for (input, base, unbounded) in [
        (http.clone(), 36, 0),
        (request(TRANSPORT_OTHER, 45, 10, 40, 5), 45, 0),
        (request(TRANSPORT_NEUTRAL, 0, 10, 40, 5), 45, 1),
        // Wire admission uses the relative path and body. Any later
        // credential injection must still fit the full canonical charge.
        (request(TRANSPORT_WIRE, 7, 10, 40, 5), 45, 0),
    ] {
        assert_eq!(broker.check_request_budget_bytes(&input), 1);
        assert_eq!(broker.output(), &[1, base, 0, 0, 0, unbounded]);
    }
    for input in [
        request(TRANSPORT_NEUTRAL, 35, 10, 7, 5),
        request(TRANSPORT_OTHER, 44, 10, 40, 5),
        request(TRANSPORT_WIRE, 6, 10, 40, 5),
        request(TRANSPORT_NEUTRAL, 0, u32::MAX as usize, 0, 0),
        request(TRANSPORT_NEUTRAL, 0, 0, u32::MAX as usize, 1),
    ] {
        assert_eq!(broker.check_request_budget_bytes(&input), 0);
        assert_eq!(broker.output(), &[0]);
    }
    for index in [1, 2] {
        let mut bounded = request(TRANSPORT_NEUTRAL, 0, 0, 0, 0);
        bounded[index] = 1;
        assert_eq!(broker.check_request_budget_bytes(&bounded), 0);
    }
    for end in 0..http.len() {
        assert_eq!(
            broker.check_request_budget_bytes(&http[..end]),
            ERR_TRUNCATED
        );
        assert!(broker.output().is_empty());
    }
    for (index, value) in [(0, 0x83), (3, 0)] {
        let mut bad = http.clone();
        bad[index] = value;
        assert_eq!(broker.check_request_budget_bytes(&bad), ERR_INVALID_TAG);
    }
    let mut extra = http;
    extra.push(0);
    assert_eq!(
        broker.check_request_budget_bytes(&extra),
        ERR_TRAILING_BYTES
    );
    assert!(broker.output().is_empty());
}

fn encode_route_meta(out: &mut Vec<u8>, m: &RouteMeta) {
    out.push(u8::from(m.local_only));
    out.push(m.transport);
    out.push(u8::from(m.has_stream_limits));
    out.push(u8::from(m.has_request_bytes));
    push_u32(out, m.request_bytes);
    out.push(u8::from(m.has_route_origin));
    push_bytes(out, m.route_origin.as_bytes());
    push_u32(out, m.route_plan_origin);
    push_bytes(out, m.page_origin.as_bytes());
    push_bytes(out, m.page_href.as_bytes());
    push_u32(out, m.origins.len());
    for (orig, id) in &m.origins {
        push_bytes(out, orig.as_bytes());
        push_u32(out, *id);
    }
}

// ---------------------------------------------------------------------------
// Mode 0: Canonical URL / path / query / header construction

#[test]
fn raw_fetch_canonicalizes_url_query_headers_and_origin() {
    let meta = base_meta();
    let res = lower_raw_fetch_request(
        b"HTTPS://API.Example.COM:443/v1/items?q=hello+world&tag=a%2Fb#frag",
        METHOD_GET,
        0,
        false,
        0,
        &[
            (b"X-Custom-Hdr".to_vec(), b"value-1".to_vec()),
            (b"Accept".to_vec(), b"application/json".to_vec()),
        ],
        &meta,
        true,
    )
    .expect("valid request");

    assert_eq!(res.origin_id, 2);
    assert_eq!(res.method_code, METHOD_GET);
    assert_eq!(
        res.url,
        "https://api.example.com/v1/items?q=hello+world&tag=a%2Fb"
    );
    assert_eq!(
        res.headers,
        vec![
            ("x-custom-hdr".to_owned(), "value-1".to_owned()),
            ("accept".to_owned(), "application/json".to_owned()),
        ]
    );
    // 2 path segments + 4 query fields (2 pairs) + 4 header fields (2 pairs) = 10 fields.
    assert_eq!(res.fields.len(), 10);
    assert_eq!(res.fields[0].channel, CHANNEL_PATH);
    assert_eq!(res.fields[0].value, b"v1");
    assert_eq!(res.fields[1].value, b"items");
    assert_eq!(res.fields[2].channel, CHANNEL_QUERY);
    assert_eq!(res.fields[2].value, b"q");
    assert_eq!(res.fields[3].value, b"hello world");
    assert_eq!(res.fields[4].value, b"tag");
    assert_eq!(res.fields[5].value, b"a/b");
    assert_eq!(res.fields[6].channel, CHANNEL_HEADER);
    assert_eq!(res.fields[6].value, b"x-custom-hdr");
    assert_eq!(res.fields[7].value, b"value-1");
}

#[test]
fn raw_fetch_rejects_smuggling_traversal_userinfo_and_crlf_headers() {
    let meta = base_meta();
    let bad_urls: &[&[u8]] = &[
        b"",
        b"//evil.example/v1",
        b"https://user:pass@api.example.com/v1",
        b"https://evil.example.com/v1",
        b"javascript:alert(1)",
        b"file:///etc/passwd",
        b"/v1/../secret",
        b"/v1/./secret",
        b"/v1//secret",
        b"/v1/%2e%2e/secret",
        b"/v1\\secret",
        b"/v1/bad\r\npath",
        b"/v1/has space",
        b"/v1/has{brace}",
    ];
    for &u in bad_urls {
        let err = lower_raw_fetch_request(u, METHOD_GET, 0, false, 0, &[], &meta, true)
            .expect_err(&format!("must reject {:?}", String::from_utf8_lossy(u)));
        assert_eq!(err.kind, ERR_KIND_DENIED);
    }

    // Header CRLF / NUL injection rejected fail-closed.
    for &(hk, hv) in &[
        (&b"x-bad\r\n"[..], &b"ok"[..]),
        (&b"x-ok"[..], &b"val\r\nInjected: yes"[..]),
        (&b"x-ok"[..], &b"val\0nul"[..]),
        (&b""[..], &b"val"[..]),
    ] {
        let err = lower_raw_fetch_request(
            b"/v1/items",
            METHOD_GET,
            0,
            false,
            0,
            &[(hk.to_vec(), hv.to_vec())],
            &meta,
            true,
        )
        .expect_err("must reject unsafe header");
        assert_eq!(err.kind, ERR_KIND_DENIED);
    }

    // Nested page_href divergence for relative path without leading slash.
    let mut same_origin_meta = base_meta();
    same_origin_meta.has_route_origin = false;
    same_origin_meta.route_origin.clear();
    same_origin_meta.page_href = "https://app.example.com/sub/page".to_owned();
    let err = lower_raw_fetch_request(
        b"relative/item",
        METHOD_GET,
        0,
        false,
        0,
        &[],
        &same_origin_meta,
        true,
    )
    .expect_err("must reject relative path diverging on nested base");
    assert_eq!(err.kind, ERR_KIND_DENIED);

    // Leading-slash relative path on same origin succeeds cleanly.
    let ok = lower_raw_fetch_request(
        b"/api/item",
        METHOD_GET,
        0,
        false,
        0,
        &[],
        &same_origin_meta,
        true,
    )
    .expect("leading-slash path succeeds");
    assert_eq!(ok.origin_id, ORIGIN_SAME);
    assert_eq!(ok.url, "https://app.example.com/api/item");
}

// ---------------------------------------------------------------------------
// Mode 1: WASM capability request lowering

#[test]
fn wasm_cap_lowering_handles_required_and_optional_query_encoding() {
    let meta = base_meta();
    let input = WasmCapLowerInput {
        method_code: METHOD_POST,
        cap_origin_id: 2,
        cap_origin_str: Some("https://api.example.com".to_owned()),
        credentials_code: 0,
        has_body: true,
        body_len: 16,
        path_segments: vec![b"v1".to_vec(), b"item 42".to_vec()],
        query_pairs: vec![
            (b"req".to_vec(), Some(b"a b".to_vec())),
            (b"opt_none".to_vec(), None),
            (b"opt_empty".to_vec(), Some(b"".to_vec())),
            (b"opt_val".to_vec(), Some(b"x&y".to_vec())),
        ],
        header_pairs: vec![(b"Content-Type".to_vec(), b"application/json".to_vec())],
        route_query_params: vec![
            (b"req".to_vec(), true),
            (b"opt_none".to_vec(), false),
            (b"opt_empty".to_vec(), false),
            (b"opt_val".to_vec(), false),
        ],
    };

    let lowered = lower_wasm_cap_request(&input, &meta).expect("valid cap request");
    assert_eq!(
        lowered.url,
        "https://api.example.com/v1/item%2042?req=a+b&opt_empty=&opt_val=x%26y"
    );
    // Optional absent sends b"-"; optional empty sends b"="; optional val sends b"=x&y".
    assert_eq!(lowered.fields[3].value, b"a b");
    assert_eq!(lowered.fields[5].value, b"-");
    assert_eq!(lowered.fields[7].value, b"=");
    assert_eq!(lowered.fields[9].value, b"=x&y");
}

#[test]
fn wasm_cap_lowering_rejects_bad_origin_missing_required_query_and_traversal() {
    let meta = base_meta();
    let base_cap = WasmCapLowerInput {
        method_code: METHOD_GET,
        cap_origin_id: 2,
        cap_origin_str: None,
        credentials_code: 0,
        has_body: false,
        body_len: 0,
        path_segments: vec![b"v1".to_vec()],
        query_pairs: vec![(b"q".to_vec(), None)],
        header_pairs: vec![],
        route_query_params: vec![(b"q".to_vec(), true)],
    };
    let err = lower_wasm_cap_request(&base_cap, &meta).expect_err("missing required query");
    assert_eq!(err.kind, ERR_KIND_PROTOCOL);

    let mut bad_seg = base_cap.clone_for_test();
    bad_seg.query_pairs[0].1 = Some(b"ok".to_vec());
    bad_seg.path_segments.push(b"..".to_vec());
    let err = lower_wasm_cap_request(&bad_seg, &meta).expect_err("traversal segment");
    assert_eq!(err.kind, ERR_KIND_DENIED);

    let mut bad_origin = base_cap.clone_for_test();
    bad_origin.query_pairs[0].1 = Some(b"ok".to_vec());
    bad_origin.cap_origin_id = 999;
    let err = lower_wasm_cap_request(&bad_origin, &meta).expect_err("unapproved origin_id");
    assert_eq!(err.kind, ERR_KIND_DENIED);
}

trait CloneCap {
    fn clone_for_test(&self) -> Self;
}

impl CloneCap for WasmCapLowerInput {
    fn clone_for_test(&self) -> Self {
        Self {
            method_code: self.method_code,
            cap_origin_id: self.cap_origin_id,
            cap_origin_str: self.cap_origin_str.clone(),
            credentials_code: self.credentials_code,
            has_body: self.has_body,
            body_len: self.body_len,
            path_segments: self.path_segments.clone(),
            query_pairs: self.query_pairs.clone(),
            header_pairs: self.header_pairs.clone(),
            route_query_params: self.route_query_params.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// Mode 2: Direct Wire & Neutral plan lowering

#[test]
fn direct_wire_plan_lowers_path_query_and_exact_64bit_body_projection() {
    let mut meta = base_meta();
    meta.transport = TRANSPORT_WIRE;
    meta.request_bytes = 2048;

    let input = DirectRouteLowerInput {
        method_code: METHOD_POST,
        credentials_code: 1,
        route_path: "/items/{id}".to_owned(),
        arg_json: br#"{"id":42,"filter":"a b","opt":null,"payload":{"big":9007199254740993,"emoji":"\uD83D\uDE00"}}"#.to_vec(),
        emit_content_type: true,
        wire_plan: Some(DirectWirePlan {
            path_template: "/items/{id}".to_owned(),
            parameters: vec![
                fetch_broker_wasm::transport::WireParamSpec {
                    field: "id".to_owned(),
                    location: WIRE_PARAM_PATH,
                    name: "id".to_owned(),
                },
                fetch_broker_wasm::transport::WireParamSpec {
                    field: "filter".to_owned(),
                    location: WIRE_PARAM_QUERY,
                    name: "f".to_owned(),
                },
                fetch_broker_wasm::transport::WireParamSpec {
                    field: "opt".to_owned(),
                    location: WIRE_PARAM_QUERY,
                    name: "o".to_owned(),
                },
            ],
            body: Some(fetch_broker_wasm::transport::WireBodySpec {
                field: Some("payload".to_owned()),
                nonempty: true,
            }),
            route_query_params: vec![("f".to_owned(), true), ("o".to_owned(), false)],
        }),
    };

    let lowered = lower_direct_route_request(&input, &meta).expect("valid wire route");
    assert_eq!(lowered.url, "https://api.example.com/items/42?f=a+b");
    assert!(lowered.has_body);
    assert_eq!(
        String::from_utf8(lowered.body_bytes).unwrap(),
        r#"{"big":9007199254740993,"emoji":"\uD83D\uDE00"}"#
    );
    assert_eq!(
        lowered.headers,
        vec![("content-type".to_owned(), "application/json".to_owned())]
    );
}

#[test]
fn direct_wire_plan_rejects_empty_nonempty_body_and_path_injection() {
    let mut meta = base_meta();
    meta.transport = TRANSPORT_WIRE;

    let empty_body_input = DirectRouteLowerInput {
        method_code: METHOD_POST,
        credentials_code: 0,
        route_path: "/items/{id}".to_owned(),
        arg_json: br#"{"id":"ok","payload":{}}"#.to_vec(),
        emit_content_type: true,
        wire_plan: Some(DirectWirePlan {
            path_template: "/items/{id}".to_owned(),
            parameters: vec![fetch_broker_wasm::transport::WireParamSpec {
                field: "id".to_owned(),
                location: WIRE_PARAM_PATH,
                name: "id".to_owned(),
            }],
            body: Some(fetch_broker_wasm::transport::WireBodySpec {
                field: Some("payload".to_owned()),
                nonempty: true,
            }),
            route_query_params: vec![],
        }),
    };
    let err = lower_direct_route_request(&empty_body_input, &meta).expect_err("empty body");
    assert_eq!(err.kind, ERR_KIND_BUDGET);

    let mut inj = empty_body_input;
    inj.arg_json = br#"{"id":"..","payload":{"x":1}}"#.to_vec();
    let err = lower_direct_route_request(&inj, &meta).expect_err("path traversal");
    assert_eq!(err.kind, ERR_KIND_DENIED);

    inj.arg_json = b"{not-json".to_vec();
    let err = lower_direct_route_request(&inj, &meta).expect_err("malformed json");
    assert_eq!(err.kind, ERR_KIND_PROTOCOL);
}

// ---------------------------------------------------------------------------
// Request byte budget (exact boundaries + overflow)

#[test]
fn request_byte_budget_enforces_exact_limits_and_overflow_safety() {
    // Wire: rel_url ("/a") = 2 B + body 10 B = 12 B.
    let wire_ok = RequestBudgetInput {
        transport: TRANSPORT_WIRE,
        local_only: false,
        has_stream_limits: false,
        has_request_bytes: true,
        request_bytes: 12,
        url: b"https://api.example.com/a".to_vec(),
        header_bytes: 999, // Wire ignores header bytes, checks relUrl + body.
        field_value_bytes: 0,
        body_bytes: 10,
    };
    assert!(check_request_byte_budget(&wire_ok));
    let mut wire_over = wire_ok.clone();
    wire_over.body_bytes = 11;
    assert!(!check_request_byte_budget(&wire_over));

    // Wire URL > WIRE_MAX_ROUTE_URL_BYTES rejected even if request_bytes is huge.
    let mut wire_long_url = wire_ok.clone();
    wire_long_url.request_bytes = 1_000_000;
    wire_long_url.url = format!(
        "https://api.example.com/{}",
        "a".repeat(WIRE_MAX_ROUTE_URL_BYTES)
    )
    .into_bytes();
    assert!(!check_request_byte_budget(&wire_long_url));

    // Neutral complete profile (`request_bytes == 0`) permits unbounded unless URL > 65536.
    let neutral_complete = RequestBudgetInput {
        transport: TRANSPORT_NEUTRAL,
        local_only: false,
        has_stream_limits: false,
        has_request_bytes: true,
        request_bytes: 0,
        url: b"https://api.example.com/v1".to_vec(),
        header_bytes: 500,
        field_value_bytes: 500,
        body_bytes: 500,
    };
    assert!(check_request_byte_budget(&neutral_complete));
    let mut neutral_huge_url = neutral_complete.clone();
    neutral_huge_url.url = format!(
        "https://api.example.com/{}",
        "x".repeat(NEUTRAL_MAX_TRANSPORT_URL_BYTES)
    )
    .into_bytes();
    assert!(!check_request_byte_budget(&neutral_huge_url));

    // Arithmetic overflow fails closed.
    let overflow = RequestBudgetInput {
        transport: TRANSPORT_OTHER,
        local_only: false,
        has_stream_limits: false,
        has_request_bytes: true,
        request_bytes: usize::MAX,
        url: b"https://api.example.com/v1".to_vec(),
        header_bytes: usize::MAX,
        field_value_bytes: 1,
        body_bytes: 10,
    };
    assert!(!check_request_byte_budget(&overflow));
}

// ---------------------------------------------------------------------------
// Response header measurement

#[test]
fn response_header_measurement_handles_set_cookie_trim_folding_and_limits() {
    // Wire transport does not charge response headers against maxRespBytes.
    let wire_res = measure_response_headers(
        true,
        true,
        1024,
        10,
        &[(b"X-Big".to_vec(), vec![b'a'; 2000])],
    );
    assert!(wire_res.ok);
    assert_eq!(wire_res.header_count, 0);
    assert_eq!(wire_res.header_bytes, 0);
    assert_eq!(wire_res.remaining_body_bytes, 1024);

    // Neutral: excludes Set-Cookie, trims SP/HTAB, folds duplicates with ", " (+2 bytes).
    let res = measure_response_headers(
        false,
        true,
        100,
        2,
        &[
            (b"Set-Cookie".to_vec(), b"session=secret1234567890".to_vec()),
            (b"X-Test".to_vec(), b"  abc \t".to_vec()), // 6 + 3 = 9
            (b"x-test".to_vec(), b" def ".to_vec()),    // +2 + 3 = 5 => 14
            (b"Content-Type".to_vec(), b"text/plain".to_vec()), // 12 + 10 = 22 => 36
        ],
    );
    assert!(res.ok);
    assert_eq!(res.err_code, RESP_HDR_OK);
    assert_eq!(res.header_count, 2);
    assert_eq!(res.header_bytes, 36);
    assert_eq!(res.remaining_body_bytes, 64);

    // Exceeding header count rejected.
    let over_count = measure_response_headers(
        false,
        true,
        1000,
        1,
        &[
            (b"a".to_vec(), b"1".to_vec()),
            (b"b".to_vec(), b"2".to_vec()),
        ],
    );
    assert!(!over_count.ok);
    assert_eq!(over_count.err_code, RESP_HDR_COUNT_EXCEEDED);

    // Exceeding byte limit rejected.
    let over_bytes =
        measure_response_headers(false, true, 5, 10, &[(b"abc".to_vec(), b"def".to_vec())]);
    assert!(!over_bytes.ok);
    assert_eq!(over_bytes.err_code, RESP_HDR_BYTES_EXCEEDED);
}

// ---------------------------------------------------------------------------
// Stream-start rule matching

#[test]
fn stream_start_rule_matching_covers_exact_ambiguity_hash_and_set_cookie_rejection() {
    let obs_headers = vec![
        (b"Content-Type".to_vec(), b" application/x-ndjson ".to_vec()),
        (b"X-Stream".to_vec(), b"a".to_vec()),
        (b"x-stream".to_vec(), b" b ".to_vec()),
        (b"Set-Cookie".to_vec(), b"sid=1".to_vec()),
    ];

    let ok_rule = StreamStartRule {
        valid_rule: true,
        status: 200,
        has_body_sha256: false,
        completion_tag: COMPLETION_END,
        headers_valid: true,
        headers: vec![
            (b"content-type".to_vec(), b"application/x-ndjson".to_vec()),
            (b"X-Stream".to_vec(), b"a, b".to_vec()),
        ],
    };

    // Single exact match admitted.
    let r1 = match_stream_start_rules(200, &obs_headers, std::slice::from_ref(&ok_rule));
    assert!(r1.matched);
    assert_eq!(r1.first_match_idx, 0);
    assert_eq!(r1.match_count, 1);
    assert!(!r1.has_hash_rules);

    // Ambiguous 2 matches without body_sha256 rejected.
    let r2 = match_stream_start_rules(200, &obs_headers, &[ok_rule.clone(), ok_rule.clone()]);
    assert!(!r2.matched);
    assert_eq!(r2.match_count, 2);

    // 2 matches with body_sha256 deferred to EOF -> admitted at stream start.
    let mut hash_rule = ok_rule.clone();
    hash_rule.has_body_sha256 = true;
    let r3 = match_stream_start_rules(200, &obs_headers, &[ok_rule.clone(), hash_rule]);
    assert!(r3.matched);
    assert_eq!(r3.match_count, 2);
    assert!(r3.has_hash_rules);

    // Failed completion tag never matches stream-start.
    let mut failed_rule = ok_rule.clone();
    failed_rule.completion_tag = COMPLETION_FAILED;
    let r4 = match_stream_start_rules(200, &obs_headers, &[failed_rule]);
    assert!(!r4.matched);

    // Rule referencing Set-Cookie never matches.
    let mut cookie_rule = ok_rule.clone();
    cookie_rule
        .headers
        .push((b"Set-Cookie".to_vec(), b"sid=1".to_vec()));
    let r5 = match_stream_start_rules(200, &obs_headers, &[cookie_rule]);
    assert!(!r5.matched);

    // Status > 65535 rejected cleanly.
    let r6 = match_stream_start_rules(70_000, &obs_headers, &[ok_rule]);
    assert!(!r6.matched);
}

// ---------------------------------------------------------------------------
// Wire ABI end-to-end tests through `Broker`

#[test]
fn broker_wire_abi_roundtrips_all_four_transport_entrypoints_and_rejects_malformed_frames() {
    let mut broker = Broker::new();
    let meta = base_meta();

    // 1. broker_lower_transport_request (Mode 0)
    let mut buf = Vec::new();
    buf.push(LOWER_MODE_RAW_FETCH);
    encode_route_meta(&mut buf, &meta);
    push_bytes(&mut buf, b"/v1/items?k=v");
    buf.push(METHOD_GET);
    buf.push(0); // credentials
    buf.push(0); // has_body
    push_u32(&mut buf, 0); // body_len
    buf.push(1); // check_budget
    push_u32(&mut buf, 1); // 1 header
    push_bytes(&mut buf, b"Accept");
    push_bytes(&mut buf, b"application/json");
    assert_eq!(broker.lower_transport_request_bytes(&buf), 1);
    assert_eq!(broker.output()[0], 1);

    // Trailing byte rejected cleanly.
    buf.push(0xAA);
    assert_eq!(
        broker.lower_transport_request_bytes(&buf),
        ERR_TRAILING_BYTES
    );

    // Truncated & invalid mode rejected cleanly.
    assert_eq!(broker.lower_transport_request_bytes(&[]), ERR_TRUNCATED);
    assert_eq!(broker.lower_transport_request_bytes(&[99]), ERR_TRUNCATED);
    let mut bad_mode = Vec::new();
    bad_mode.push(99);
    encode_route_meta(&mut bad_mode, &meta);
    assert_eq!(
        broker.lower_transport_request_bytes(&bad_mode),
        ERR_INVALID_TAG
    );

    // 2. broker_check_request_budget
    let mut bbuf = vec![TRANSPORT_NEUTRAL, 0, 0, 1];
    push_u32(&mut bbuf, 64);
    push_bytes(&mut bbuf, b"https://api.example.com/x");
    push_u32(&mut bbuf, 10); // header_bytes
    push_u32(&mut bbuf, 10); // field_value_bytes
    push_u32(&mut bbuf, 5); // body_bytes
    assert_eq!(broker.check_request_budget_bytes(&bbuf), 1);
    assert_eq!(broker.output(), &[1]);

    // 3. broker_measure_response_headers
    let mut hbuf = Vec::new();
    hbuf.push(0); // is_wire
    hbuf.push(1); // has_byte_limit
    push_u32(&mut hbuf, 200);
    push_u32(&mut hbuf, 8);
    push_u32(&mut hbuf, 1);
    push_bytes(&mut hbuf, b"X-A");
    push_bytes(&mut hbuf, b" 123 ");
    assert_eq!(broker.measure_response_headers_bytes(&hbuf), 1);
    assert_eq!(broker.output().len(), 15);
    assert_eq!(broker.output()[0], 1);

    // 4. broker_match_stream_start
    let mut sbuf = Vec::new();
    push_u32(&mut sbuf, 200);
    push_u32(&mut sbuf, 1);
    push_bytes(&mut sbuf, b"Content-Type");
    push_bytes(&mut sbuf, b"application/x-ndjson");
    push_u32(&mut sbuf, 1);
    sbuf.push(1); // valid_rule
    push_u32(&mut sbuf, 200);
    sbuf.push(0); // has_body_sha256
    sbuf.push(COMPLETION_OK);
    sbuf.push(1); // headers_valid
    push_u32(&mut sbuf, 1);
    push_bytes(&mut sbuf, b"content-type");
    push_bytes(&mut sbuf, b"application/x-ndjson");
    assert_eq!(broker.match_stream_start_bytes(&sbuf), 1);
    assert_eq!(broker.output().len(), 10);
    assert_eq!(broker.output()[0], 1);

    // Check Mode 1 and Mode 2 wire dispatch smoke test too.
    let mut cap_buf = Vec::new();
    cap_buf.push(LOWER_MODE_WASM_CAP);
    encode_route_meta(&mut cap_buf, &meta);
    cap_buf.push(METHOD_GET);
    push_u32(&mut cap_buf, 2); // cap_origin_id
    cap_buf.push(0); // has_cap_origin
    cap_buf.push(0); // credentials
    cap_buf.push(0); // has_body
    push_u32(&mut cap_buf, 0); // body_len
    push_u32(&mut cap_buf, 1); // 1 path seg
    push_bytes(&mut cap_buf, b"ping");
    push_u32(&mut cap_buf, 0); // query_pairs
    push_u32(&mut cap_buf, 0); // header_pairs
    push_u32(&mut cap_buf, 0); // route_query_params
    assert_eq!(broker.lower_transport_request_bytes(&cap_buf), 1);

    let mut dir_buf = Vec::new();
    dir_buf.push(LOWER_MODE_DIRECT_ROUTE);
    encode_route_meta(&mut dir_buf, &meta);
    dir_buf.push(METHOD_POST);
    dir_buf.push(0); // credentials
    push_bytes(&mut dir_buf, b"/rpc");
    push_bytes(&mut dir_buf, br#"{"x":1}"#);
    dir_buf.push(1); // emit_content_type
    dir_buf.push(0); // has_wire_plan
    assert_eq!(broker.lower_transport_request_bytes(&dir_buf), 1);
}

#[test]
fn transport_abi_version_and_response_header_error_wire_layout() {
    assert_eq!(
        fetch_broker_wasm::broker_transport_abi_version(),
        fetch_broker_wasm::TRANSPORT_BROKER_ABI_VERSION
    );
    assert_eq!(fetch_broker_wasm::TRANSPORT_BROKER_ABI_VERSION, 1);

    let mut broker = Broker::new();

    // Case 1: header count exceeded with NO byte limit (`has_remaining == 0`) —
    // wire output MUST stay 15 bytes with fixed u32 remaining=0 at bytes 10..14
    // and err_code = RESP_HDR_COUNT_EXCEEDED (1) at byte 14!
    let mut count_buf = Vec::new();
    count_buf.push(0); // is_wire = false
    count_buf.push(0); // has_byte_limit = false
    push_u32(&mut count_buf, 0); // max_resp_bytes
    push_u32(&mut count_buf, 2); // max_headers = 2
    push_u32(&mut count_buf, 3); // 3 headers -> count exceeded
    for (k, v) in [
        (b"x-a".as_slice(), b"1".as_slice()),
        (b"x-b".as_slice(), b"2".as_slice()),
        (b"x-c".as_slice(), b"3".as_slice()),
    ] {
        push_bytes(&mut count_buf, k);
        push_bytes(&mut count_buf, v);
    }
    assert_eq!(broker.measure_response_headers_bytes(&count_buf), 0);
    let out = broker.output();
    assert_eq!(out.len(), 15);
    assert_eq!(out[0], 0); // ok = false
    assert_eq!(u32::from_le_bytes(out[1..5].try_into().unwrap()), 3); // header_count = 3
    assert_eq!(out[9], 0); // has_remaining = false
    assert_eq!(u32::from_le_bytes(out[10..14].try_into().unwrap()), 0); // fixed u32 padding
    assert_eq!(out[14], RESP_HDR_COUNT_EXCEEDED);

    // Case 2: header bytes exceeded (`has_byte_limit == true`) -> err_code = RESP_HDR_BYTES_EXCEEDED (2).
    let mut bytes_buf = Vec::new();
    bytes_buf.push(0); // is_wire = false
    bytes_buf.push(1); // has_byte_limit = true
    push_u32(&mut bytes_buf, 8); // max_resp_bytes = 8
    push_u32(&mut bytes_buf, 16); // max_headers = 16
    push_u32(&mut bytes_buf, 1);
    push_bytes(&mut bytes_buf, b"x-big");
    push_bytes(&mut bytes_buf, b"1234567890");
    assert_eq!(broker.measure_response_headers_bytes(&bytes_buf), 0);
    let out2 = broker.output();
    assert_eq!(out2.len(), 15);
    assert_eq!(out2[0], 0); // ok = false
    assert_eq!(out2[9], 0); // has_remaining = false on failure
    assert_eq!(u32::from_le_bytes(out2[10..14].try_into().unwrap()), 0);
    assert_eq!(out2[14], RESP_HDR_BYTES_EXCEEDED);
}
