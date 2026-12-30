//! Integration tests for serving standalone WebAssembly bundles with
//! `wodget::server` (`wodget serve`) while preserving Classic bundle serving
//! and path-traversal protections.

#[path = "support/navigation.rs"]
mod navigation_fixture;

use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use wodget::{
    boundary::admission as boundary,
    check::Policy,
    providers::neutral::{
        abi::{Delivery, Trust},
        admission::{Inputs as NeutralInputs, Package as NeutralPackage},
        binding::{self as neutral_binding, Manifest as NeutralManifest},
        contract::{
            self as neutral_contract, Contract as NeutralContract, Limits as NeutralLimits,
        },
        plans as neutral_plans,
    },
    server, source_files,
    wasm::{
        GENERATIONS_DIR_NAME, MAX_RETAINED_GENERATIONS, WIR_MAGIC, WasmEmitOptions, WasmManifest,
        compile_wasm, compile_wasm_linked, compile_wasm_neutral, generation_exists,
        is_valid_generation_id, read_generation_state, unpin_generation,
    },
    web::{ApplicationBase, profile::Profile},
};

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn extract_http_csp(headers: &str) -> Option<&str> {
    headers
        .lines()
        .find_map(|line| line.strip_prefix("Content-Security-Policy: "))
}

fn extract_html_attr<'a>(html: &'a str, attr: &str) -> Option<&'a str> {
    let marker = format!("{attr}=\"");
    let start = html.find(&marker)? + marker.len();
    let rest = &html[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn extract_meta_csp(html: &str) -> Option<&str> {
    let marker = r#"<meta http-equiv="Content-Security-Policy" content=""#;
    let start = html.find(marker)? + marker.len();
    let rest = &html[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-wasm-serve-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Minimal valid WebAssembly binary module (magic + version 1 + custom section)
/// for opaque capability `.wasm` fixtures served statically by `wodget serve`.
fn synthetic_wasm_module(tag: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    // Custom section (id 0): name length + name bytes
    bytes.push(0x00);
    bytes.push((1 + tag.len()) as u8);
    bytes.push(tag.len() as u8);
    bytes.extend_from_slice(tag);
    bytes
}

fn push_uleb128(out: &mut Vec<u8>, mut value: u32) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn push_sleb128(out: &mut Vec<u8>, mut value: i32) {
    loop {
        let byte = (value & 0x7F) as u8;
        value >>= 7;
        let done = (value == 0 && (byte & 0x40) == 0) || (value == -1 && (byte & 0x40) != 0);
        if done {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

fn push_wasm_name(out: &mut Vec<u8>, name: &str) {
    push_uleb128(out, name.len() as u32);
    out.extend_from_slice(name.as_bytes());
}

fn push_wasm_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
    out.push(id);
    push_uleb128(out, payload.len() as u32);
    out.extend_from_slice(payload);
}

/// Builds a structurally valid synthetic runtime WASM module exporting `memory`
/// plus every function signature and constant ABI/capability getter expected by
/// the Finding 4 static validator.
fn build_synthetic_runtime_wasm(
    exports: &[(&str, &[u8], &[u8], i32)],
    custom_tag: &[u8],
) -> Vec<u8> {
    const I32: u8 = 0x7F;
    let mut types: Vec<(Vec<u8>, Vec<u8>)> = vec![(vec![I32], vec![])];
    let mut defined_types = Vec::with_capacity(exports.len());
    for (_, params, results, _) in exports {
        let key = (params.to_vec(), results.to_vec());
        let idx = if let Some(pos) = types.iter().position(|t| *t == key) {
            pos as u32
        } else {
            types.push(key);
            (types.len() - 1) as u32
        };
        defined_types.push(idx);
    }

    let mut wasm = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];

    let mut type_sec = Vec::new();
    push_uleb128(&mut type_sec, types.len() as u32);
    for (params, results) in &types {
        type_sec.push(0x60);
        push_uleb128(&mut type_sec, params.len() as u32);
        type_sec.extend_from_slice(params);
        push_uleb128(&mut type_sec, results.len() as u32);
        type_sec.extend_from_slice(results);
    }
    push_wasm_section(&mut wasm, 1, &type_sec);

    let mut imp_sec = Vec::new();
    push_uleb128(&mut imp_sec, 1);
    push_wasm_name(&mut imp_sec, "wasi_snapshot_preview1");
    push_wasm_name(&mut imp_sec, "proc_exit");
    imp_sec.push(0x00);
    push_uleb128(&mut imp_sec, 0);
    push_wasm_section(&mut wasm, 2, &imp_sec);

    let mut func_sec = Vec::new();
    push_uleb128(&mut func_sec, defined_types.len() as u32);
    for &tidx in &defined_types {
        push_uleb128(&mut func_sec, tidx);
    }
    push_wasm_section(&mut wasm, 3, &func_sec);

    let mut mem_sec = Vec::new();
    push_uleb128(&mut mem_sec, 1);
    mem_sec.push(0x00);
    push_uleb128(&mut mem_sec, 1);
    push_wasm_section(&mut wasm, 5, &mem_sec);

    let mut exp_sec = Vec::new();
    push_uleb128(&mut exp_sec, (exports.len() + 1) as u32);
    push_wasm_name(&mut exp_sec, "memory");
    exp_sec.push(0x02);
    push_uleb128(&mut exp_sec, 0);
    for (i, (name, _, _, _)) in exports.iter().enumerate() {
        push_wasm_name(&mut exp_sec, name);
        exp_sec.push(0x00);
        push_uleb128(&mut exp_sec, (i + 1) as u32);
    }
    push_wasm_section(&mut wasm, 7, &exp_sec);

    let mut code_sec = Vec::new();
    push_uleb128(&mut code_sec, exports.len() as u32);
    for (_, _, _, ret_val) in exports {
        let mut body = Vec::new();
        push_uleb128(&mut body, 0);
        body.push(0x41);
        push_sleb128(&mut body, *ret_val);
        body.push(0x0B);
        push_uleb128(&mut code_sec, body.len() as u32);
        code_sec.extend_from_slice(&body);
    }
    push_wasm_section(&mut wasm, 10, &code_sec);

    if !custom_tag.is_empty() {
        let mut custom = Vec::new();
        push_wasm_name(&mut custom, "wodget_test_tag");
        custom.extend_from_slice(custom_tag);
        push_wasm_section(&mut wasm, 0, &custom);
    }
    wasm
}

fn synthetic_actor_runtime_wasm(tag: &[u8]) -> Vec<u8> {
    const P0: &[u8] = &[];
    const P1: &[u8] = &[0x7F];
    const P2: &[u8] = &[0x7F, 0x7F];
    const R1: &[u8] = &[0x7F];
    let caps = 1 | 2 | 4 | 16;
    let exports: &[(&str, &[u8], &[u8], i32)] = &[
        ("actor_abi_version", P0, R1, 1),
        ("actor_capabilities_flags", P0, R1, caps),
        ("actor_input_ptr", P1, R1, 0),
        ("actor_output_ptr", P0, R1, 0),
        ("actor_output_len", P0, R1, 0),
        ("actor_load_program", P1, R1, 0),
        ("actor_set_isolated_actor", P1, R1, 0),
        ("actor_bind_isolated_actor", P2, R1, 0),
        ("actor_load_program_for_actor", P2, R1, 0),
        ("actor_set_dom_prefix", P1, R1, 0),
        ("actor_mount", P0, R1, 0),
        ("actor_set_ssr_context", P1, R1, 0),
        ("actor_mount_ssr", P0, R1, 0),
        ("actor_hydrate_prepare", P0, R1, 0),
        ("actor_hydrate", P0, R1, 0),
        ("actor_dispatch_event", P1, R1, 0),
        ("actor_deliver_response", P1, R1, 0),
        ("actor_deliver_tagged_response", P1, R1, 0),
        ("actor_deliver_error", P1, R1, 0),
        ("actor_deliver_store_update", P1, R1, 0),
        ("actor_deliver_store_update_batch", P1, R1, 0),
        ("actor_deliver_invalidation", P1, R1, 0),
        ("actor_cancel", P1, R1, 0),
        ("actor_stream_complete", P1, R1, 0),
        ("actor_dispose", P0, R1, 0),
    ];
    build_synthetic_runtime_wasm(exports, tag)
}

fn synthetic_broker_runtime_wasm(tag: &[u8]) -> Vec<u8> {
    synthetic_broker_for_protocol(tag, false)
}

fn synthetic_broker_for_protocol(tag: &[u8], host: bool) -> Vec<u8> {
    const P0: &[u8] = &[];
    const P1: &[u8] = &[0x7F];
    const P2: &[u8] = &[0x7F, 0x7F];
    const P3: &[u8] = &[0x7F, 0x7F, 0x7F];
    const R1: &[u8] = &[0x7F];
    let exports: &[(&str, &[u8], &[u8], i32)] = &[
        ("broker_abi_version", P0, R1, 1),
        ("broker_dom_vocab_abi_version", P0, R1, 1),
        ("broker_wfrm_abi_version", P0, R1, 1),
        ("broker_transport_abi_version", P0, R1, 1),
        ("broker_input_ptr", P1, R1, 0),
        ("broker_neutral_input_ptr", P1, R1, 0),
        ("broker_wfrm_input_ptr", P1, R1, 0),
        ("broker_replay_input_ptr", P1, R1, 0),
        ("broker_output_ptr", P0, R1, 0),
        ("broker_output_len", P0, R1, 0),
        ("broker_frame_count", P0, R1, 0),
        ("broker_reset", P0, R1, 0),
        ("broker_init", P1, R1, 0),
        ("broker_check_plan", P1, R1, 0),
        ("broker_step", P1, R1, 0),
        ("broker_check_data", P1, R1, 0),
        ("broker_admit_dispatch", P1, R1, 0),
        ("broker_execute_trace", P1, R1, 0),
        ("broker_evaluate_neutral_response", P1, R1, 0),
        ("broker_validate_credentials", P1, R1, 0),
        ("broker_admit_host_op", P1, R1, 0),
        ("broker_init_host_grants", P1, R1, 1),
        ("broker_admit_host_op_cached", P3, R1, 1),
        ("broker_init_replay_ops", P1, R1, 1),
        ("broker_validate_slot_table", P1, R1, 0),
        ("broker_admit_dom_op", P1, R1, 0),
        ("broker_admit_capability_pin", P1, R1, 0),
        ("broker_init_dom_slots", P1, R1, 1),
        ("broker_reset_actor_dom", P1, R1, 1),
        ("broker_validate_frame", P2, R1, 1),
        ("broker_adopt_subtree", P2, R1, 1),
        ("broker_hydration_begin", P1, R1, 1),
        ("broker_hydration_mark_actor_bound", P1, R1, 1),
        ("broker_hydration_confirm", P1, R1, 1),
        ("broker_hydration_is_live", P0, R1, 1),
        ("broker_hydration_state", P0, R1, 3),
        ("broker_admit_replay_entry", P2, R1, 1),
        ("broker_transport_input_ptr", P1, R1, 1024),
        ("broker_lower_transport_request", P1, R1, 1),
        ("broker_check_request_budget", P1, R1, 1),
        ("broker_measure_response_headers", P1, R1, 1),
        ("broker_match_stream_start", P1, R1, 1),
        ("broker_check_relay_coverage", P1, R1, 0),
        ("broker_check_routing_tables_covered", P1, R1, 0),
        ("broker_init_relays", P1, R1, 0),
        ("broker_retire_actor", P1, R1, 0),
        ("broker_begin_relay_drain", P0, R1, 0),
        ("broker_route_store_write", P1, R1, 0),
        ("broker_route_store_write_batch", P1, R1, 0),
        ("broker_route_invalidation", P1, R1, 0),
    ];
    let mut entries = exports.to_vec();
    if host {
        entries.extend([
            ("broker_host_abi_version", P0, R1, 1),
            ("broker_register_host_operations", P1, R1, 1),
            ("broker_host_input_ptr", P1, R1, 1024),
            ("broker_host_step", P1, R1, 1),
        ]);
    }
    build_synthetic_runtime_wasm(&entries, tag)
}

fn send_raw_http(port: u16, raw: &[u8]) -> (String, Vec<u8>) {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket.write_all(raw).unwrap();
    let mut bytes = Vec::new();
    socket.read_to_end(&mut bytes).unwrap();
    let split = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response header terminator")
        + 4;
    (
        String::from_utf8(bytes[..split].to_vec()).unwrap(),
        bytes[split..].to_vec(),
    )
}

fn http_request(port: u16, method: &str, path: &str) -> (String, Vec<u8>) {
    let raw = format!("{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
    send_raw_http(port, raw.as_bytes())
}

#[test]
fn isolated_host_rollback_serves_each_pinned_navigation_as_one_protocol() {
    // Synthetic images check the static loader contract. The CDP suite
    // separately exercises these exports with the real broker.
    let runtime_dir = unique_temp_dir("protocol-runtimes");
    let output = unique_temp_dir("protocol-rollback");
    fs::write(
        runtime_dir.join("actor_wasm_runtime.wasm"),
        synthetic_actor_runtime_wasm(b"actor"),
    )
    .unwrap();
    let policy=Policy::from_json(r#"{"schema_version":3,"data":{},"capabilities":{},"providers":{},"actors":{"counter":{"reads":[],"uses":[]}}}"#).unwrap();
    let build = |staged: bool| {
        let mut bundle = compile_wasm(
            r#"app "Protocol" { layout shell; actor counter { view { <p>ready</p> } } }"#,
            &policy,
            Profile::Legacy,
            &WasmEmitOptions {
                per_actor_isolation: true,
                enable_ssr: false,
                ..Default::default()
            },
        )
        .unwrap();
        fs::write(
            runtime_dir.join("fetch_broker_wasm.wasm"),
            synthetic_broker_for_protocol(b"broker", staged),
        )
        .unwrap();
        if staged {
            bundle.attach_staged_csr(&runtime_dir, true).unwrap();
        } else {
            bundle.attach_runtime_dir(&runtime_dir).unwrap();
        }
        assert_eq!(bundle.manifest.host_abi_version, staged.then_some(1));
        bundle
    };
    let immediate = build(false);
    let staged = build(true);
    assert_ne!(
        immediate.generation_id().unwrap(),
        staged.generation_id().unwrap()
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = output.clone();
    let mut pinned = BTreeMap::new();
    let mut listener = Some(listener);
    for current in [&immediate, &staged, &immediate] {
        let generation = current
            .write_to_with_outcome(&output)
            .unwrap()
            .generation_id;
        if let Some(listener) = listener.take() {
            let dir = served.clone();
            thread::spawn(move || server::serve_listener(dir, listener).unwrap());
        }
        let (headers, html) = http_request(port, "GET", "/");
        assert!(headers.starts_with("HTTP/1.1 200 OK"));
        assert!(String::from_utf8_lossy(&html).contains(&format!("/_wodget_gen/{generation}/")));
        pinned.insert(generation, current);
        for (id, bundle) in &pinned {
            let get = |name: &str| {
                let (headers, bytes) =
                    http_request(port, "GET", &format!("/_wodget_gen/{id}/{name}"));
                assert!(
                    headers.starts_with("HTTP/1.1 200 OK"),
                    "{id} {name} {headers}"
                );
                bytes
            };
            assert_eq!(get("manifest.json"), bundle.manifest_json.as_bytes());
            for name in [
                "dom-shell.mjs",
                "fetch_broker_wasm.wasm",
                "actor_wasm_runtime.wasm",
                "actor-0.wir",
            ] {
                let bytes = get(name);
                let pin = &bundle.manifest.artifacts[name];
                assert_eq!(bytes.len(), pin.bytes);
                assert_eq!(sha256_hex(&bytes), pin.sha256);
            }
        }
    }
    let _ = fs::remove_dir_all(&runtime_dir);
    let _ = fs::remove_dir_all(&output);
}

#[test]
fn standalone_wasm_bundle_serves_all_artifacts_wasm_runtimes_and_bundled_assets() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime_dir = unique_temp_dir("runtimes");
    let bundle_dir = unique_temp_dir("standalone");

    let actor_wasm = synthetic_actor_runtime_wasm(b"actor_unified");
    let broker_wasm = synthetic_broker_runtime_wasm(b"fetch_broker");
    let gateway_cap_wasm = synthetic_wasm_module(b"gateway_cap");
    let versioned_cap_wasm = synthetic_wasm_module(b"cap_v1_0");

    fs::write(runtime_dir.join("actor_wasm_runtime.wasm"), &actor_wasm).unwrap();
    fs::write(runtime_dir.join("fetch_broker_wasm.wasm"), &broker_wasm).unwrap();

    // Compile a real multi-file Wodget app with bundled font + image assets.
    let policy: Policy = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/uix-presentation/policy.json")).unwrap(),
    )
    .unwrap();
    let linked = source_files::load(
        &repo_root.join("examples/uix-presentation/app.wodget"),
        Some(&repo_root.join("examples/uix-presentation")),
    )
    .unwrap();
    let options = WasmEmitOptions {
        runtime_dir: Some(runtime_dir.clone()),
        ..WasmEmitOptions::default()
    };
    let bundle = compile_wasm_linked(&linked, &policy, Profile::Uix1, None, &options)
        .expect("compile_wasm_linked should succeed");
    bundle.write_to(&bundle_dir).unwrap();

    // Also place capability .wasm modules at bundle root.
    fs::write(
        bundle_dir.join("gateway_capability_wasm.wasm"),
        &gateway_cap_wasm,
    )
    .unwrap();
    fs::write(bundle_dir.join("cap-v1.0.wasm"), &versioned_cap_wasm).unwrap();

    // Place adversarial / unallowlisted files that must NEVER be served.
    fs::write(bundle_dir.join("secret.txt"), "top secret").unwrap();
    fs::write(bundle_dir.join("evil.js"), "alert(1)").unwrap();
    fs::write(bundle_dir.join("unlisted.mjs"), "export default 1;").unwrap();
    fs::write(bundle_dir.join(".hidden.wasm"), &gateway_cap_wasm).unwrap();
    fs::create_dir_all(bundle_dir.join("nested")).unwrap();
    fs::write(bundle_dir.join("nested/secret.wasm"), &gateway_cap_wasm).unwrap();
    fs::write(bundle_dir.join("assets/unlisted.png"), b"not-in-manifest").unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    thread::spawn(move || server::serve_listener(served_dir, listener).unwrap());

    // 1. HTML document (/ and /index.html) with WASM CSP ('wasm-unsafe-eval', font-src 'self', no 'unsafe-eval').
    for path in ["/", "/index.html"] {
        let (headers, body) = http_request(port, "GET", path);
        assert!(
            headers.starts_with("HTTP/1.1 200 OK\r\n"),
            "{path}: {headers}"
        );
        assert!(
            headers.contains("Content-Type: text/html; charset=utf-8\r\n"),
            "{path}: {headers}"
        );
        assert!(headers.contains("X-Content-Type-Options: nosniff\r\n"));
        assert!(
            headers.contains("Content-Security-Policy:"),
            "{path}: missing CSP header: {headers}"
        );
        assert!(
            headers.contains("script-src 'self' 'wasm-unsafe-eval'"),
            "{path}: CSP must allow wasm-unsafe-eval: {headers}"
        );
        assert!(
            headers.contains("font-src 'self'"),
            "{path}: CSP must allow bundled fonts: {headers}"
        );
        assert!(
            headers.contains("connect-src 'self';"),
            "{path}: bundle without third-party origins must keep connect-src 'self': {headers}"
        );
        assert!(
            !headers.contains("'unsafe-eval'"),
            "{path}: WASM CSP must not grant unsafe-eval: {headers}"
        );
        assert!(!body.is_empty());
        let expected_html = bundle.index_html.as_ref().unwrap();
        let served_html = String::from_utf8(body.clone()).unwrap();
        let expected_gen = bundle.generation_id().unwrap();
        assert_eq!(
            extract_html_attr(&served_html, "data-wodget-manifest"),
            Some(format!("/_wodget_gen/{expected_gen}/manifest.json").as_str()),
            "{path}: HTML must pin data-wodget-manifest to active generation"
        );
        assert_eq!(
            extract_html_attr(&served_html, "data-app-base"),
            Some("/"),
            "{path}: HTML must preserve data-app-base"
        );
        assert!(
            served_html.contains(&format!(
                "src=\"/_wodget_gen/{expected_gen}/dom-shell.mjs\""
            )),
            "{path}: HTML must pin dom-shell.mjs to active generation"
        );
        assert!(
            served_html.contains(&format!("href=\"/_wodget_gen/{expected_gen}/app.css\"")),
            "{path}: HTML must pin app.css to active generation"
        );
        assert_eq!(
            extract_http_csp(&headers),
            extract_meta_csp(&served_html),
            "{path}: HTTP CSP header must match served index.html <meta> CSP"
        );
        assert_eq!(
            extract_http_csp(&headers),
            extract_meta_csp(expected_html),
            "{path}: HTTP CSP header must match emitted index.html <meta> CSP"
        );
    }

    // 2. /dom-shell.mjs
    let (headers, body) = http_request(port, "GET", "/dom-shell.mjs");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: text/javascript; charset=utf-8\r\n"));
    assert!(!body.is_empty());
    assert_eq!(body, bundle.dom_shell_mjs.as_bytes());

    // 3. /manifest.json
    let (headers, body) = http_request(port, "GET", "/manifest.json");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: application/json; charset=utf-8\r\n"));
    assert!(!body.is_empty());
    let served_manifest: WasmManifest =
        serde_json::from_slice(&body).expect("manifest.json must parse as WasmManifest");
    assert_eq!(served_manifest.target, "wasm-standalone");
    assert!(!served_manifest.assets.is_empty());

    // 4. Per-actor /actor-0.wir served; undeclared /app.wir returns 404
    let slice0 = bundle
        .binary_files
        .get("actor-0.wir")
        .expect("default per-actor bundle emits actor-0.wir");
    let (headers, body) = http_request(port, "GET", "/actor-0.wir");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: application/octet-stream\r\n"));
    assert!(body.starts_with(WIR_MAGIC));
    assert_eq!(&body, slice0);
    let (app_wir_headers, _) = http_request(port, "GET", "/app.wir");
    assert!(
        app_wir_headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "per-actor bundle must not serve undeclared /app.wir: {app_wir_headers}"
    );

    // 5. /app.css and /modules.json
    let (headers, body) = http_request(port, "GET", "/app.css");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: text/css; charset=utf-8\r\n"));
    assert_eq!(body, bundle.app_css.as_bytes());

    let (headers, body) = http_request(port, "GET", "/modules.json");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: application/json; charset=utf-8\r\n"));
    assert!(!body.is_empty());

    // 6. Root runtime & capability .wasm files
    for (path, expected) in [
        ("/actor_wasm_runtime.wasm", &actor_wasm),
        ("/fetch_broker_wasm.wasm", &broker_wasm),
        ("/gateway_capability_wasm.wasm", &gateway_cap_wasm),
        ("/cap-v1.0.wasm", &versioned_cap_wasm),
    ] {
        let (headers, body) = http_request(port, "GET", path);
        assert!(
            headers.starts_with("HTTP/1.1 200 OK\r\n"),
            "{path}: {headers}"
        );
        assert!(
            headers.contains("Content-Type: application/wasm\r\n"),
            "{path}: {headers}"
        );
        assert!(headers.contains("X-Content-Type-Options: nosniff\r\n"));
        assert_eq!(&body, expected, "{path}: body mismatch");
    }

    // 7. Bundled assets (font + image), licenses, and assets.json
    let (headers, body) = http_request(port, "GET", "/assets.json");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: application/json; charset=utf-8\r\n"));
    assert!(!body.is_empty());

    let mut saw_font = false;
    let mut saw_image = false;
    for asset in served_manifest.assets.values() {
        let req_path = format!("/{}", asset.path);
        let (headers, body) = http_request(port, "GET", &req_path);
        assert!(
            headers.starts_with("HTTP/1.1 200 OK\r\n"),
            "{req_path}: {headers}"
        );
        assert!(
            headers.contains(&format!("Content-Type: {}\r\n", asset.mime)),
            "{req_path}: expected MIME {}, got {headers}",
            asset.mime
        );
        assert_eq!(body.len(), asset.bytes, "{req_path}: byte count mismatch");
        if asset.mime.starts_with("font/") {
            saw_font = true;
        }
        if asset.mime.starts_with("image/") {
            saw_image = true;
        }
        for license in &asset.licenses {
            let lic_path = format!("/{license}");
            let (lic_headers, lic_body) = http_request(port, "GET", &lic_path);
            assert!(
                lic_headers.starts_with("HTTP/1.1 200 OK\r\n"),
                "{lic_path}: {lic_headers}"
            );
            assert!(
                lic_headers.contains("Content-Type: text/plain; charset=utf-8\r\n"),
                "{lic_path}: {lic_headers}"
            );
            assert!(!lic_body.is_empty());
        }
    }
    assert!(saw_font, "expected bundled font asset in uix-presentation");
    assert!(
        saw_image,
        "expected bundled image asset in uix-presentation"
    );

    // 8. HEAD requests return matching Content-Length and empty body.
    let (_, pinned_index_body) = http_request(port, "GET", "/");
    for (path, expected_len) in [
        ("/", pinned_index_body.len()),
        ("/dom-shell.mjs", bundle.dom_shell_mjs.len()),
        ("/actor-0.wir", slice0.len()),
        ("/fetch_broker_wasm.wasm", broker_wasm.len()),
    ] {
        let (headers, body) = http_request(port, "HEAD", path);
        assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "HEAD {path}");
        assert!(
            headers.contains(&format!("Content-Length: {expected_len}\r\n")),
            "HEAD {path}: {headers}"
        );
        assert!(body.is_empty(), "HEAD {path} must have empty body");
    }

    // 9. Unallowlisted, traversal, nested, and malformed .wasm paths return 404.
    for denied in [
        "/secret.txt",
        "/../Cargo.toml",
        "/%2e%2e/Cargo.toml",
        "/evil.js",
        "/unlisted.mjs",
        "/nested/secret.wasm",
        "/../secret.wasm",
        "/..\\secret.wasm",
        "/sub\\secret.wasm",
        "/.wasm",
        "/.hidden.wasm",
        "/..wasm",
        "/a..b.wasm",
        "/a..wasm",
        "/%2e%2e%2fsecret.wasm",
        "/gateway_capability_wasm.WASM",
        "/missing.wasm",
        "/assets/unlisted.png",
        "/flow-contract.evidence.json",
    ] {
        let (headers, _) = http_request(port, "GET", denied);
        assert!(
            headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "expected 404 for {denied}, got: {headers}"
        );
    }

    // Null byte inside a .wasm request path must be rejected with 404.
    let mut nul_req = b"GET /evil\x00.wasm HTTP/1.1\r\nHost: localhost:".to_vec();
    nul_req.extend_from_slice(port.to_string().as_bytes());
    nul_req.extend_from_slice(b"\r\n\r\n");
    let (headers, _) = send_raw_http(port, &nul_req);
    assert!(
        headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "expected 404 for NUL byte .wasm path, got: {headers}"
    );

    let _ = fs::remove_dir_all(&runtime_dir);
    let _ = fs::remove_dir_all(&bundle_dir);
}

#[test]
fn standalone_wasm_bundle_without_fonts_enforces_font_src_none_and_supports_base_and_routes() {
    let runtime_dir = unique_temp_dir("base-runtimes");
    let bundle_dir = unique_temp_dir("base-bundle");

    let actor_wasm = synthetic_actor_runtime_wasm(b"nav_actor_unified");
    let broker_wasm = synthetic_broker_runtime_wasm(b"nav_broker");
    fs::write(runtime_dir.join("actor_wasm_runtime.wasm"), &actor_wasm).unwrap();
    fs::write(runtime_dir.join("fetch_broker_wasm.wasm"), &broker_wasm).unwrap();

    let options = WasmEmitOptions {
        base: ApplicationBase::parse("/apps/demo/").unwrap(),
        runtime_dir: Some(runtime_dir.clone()),
        ..WasmEmitOptions::default()
    };
    let bundle = compile_wasm(
        navigation_fixture::SOURCE,
        &navigation_fixture::policy(),
        Profile::Legacy,
        &options,
    )
    .expect("compile_wasm with base_path and routes should succeed");
    bundle.write_to(&bundle_dir).unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    thread::spawn(move || server::serve_listener(served_dir, listener).unwrap());

    // Document at configured base path gets font-src 'none' and wasm-unsafe-eval.
    let (headers, body) = http_request(port, "GET", "/apps/demo/");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
    assert!(headers.contains("Content-Type: text/html; charset=utf-8\r\n"));
    assert!(headers.contains("script-src 'self' 'wasm-unsafe-eval'"));
    assert!(headers.contains("connect-src 'self';"));
    assert!(headers.contains("font-src 'none'"));
    assert!(!headers.contains("'unsafe-eval'"));
    let expected_html = bundle.index_html.as_ref().unwrap();
    let expected_gen = bundle.generation_id().unwrap();
    let served_html = String::from_utf8(body.clone()).unwrap();
    assert_eq!(
        extract_html_attr(&served_html, "data-wodget-manifest"),
        Some(format!("/apps/demo/_wodget_gen/{expected_gen}/manifest.json").as_str())
    );
    assert_eq!(
        extract_html_attr(&served_html, "data-app-base"),
        Some("/apps/demo/")
    );
    assert!(served_html.contains(&format!(
        "src=\"/apps/demo/_wodget_gen/{expected_gen}/dom-shell.mjs\""
    )));
    assert_eq!(
        extract_http_csp(&headers),
        extract_meta_csp(expected_html),
        "HTTP CSP header must match index.html <meta> CSP"
    );

    // WASM artifacts under base path succeed with exact MIME types.
    for (path, mime) in [
        ("/apps/demo/dom-shell.mjs", "text/javascript; charset=utf-8"),
        (
            "/apps/demo/manifest.json",
            "application/json; charset=utf-8",
        ),
        ("/apps/demo/actor-0.wir", "application/octet-stream"),
        ("/apps/demo/actor_wasm_runtime.wasm", "application/wasm"),
        ("/apps/demo/fetch_broker_wasm.wasm", "application/wasm"),
    ] {
        let (headers, body) = http_request(port, "GET", path);
        assert!(
            headers.starts_with("HTTP/1.1 200 OK\r\n"),
            "{path}: {headers}"
        );
        assert!(
            headers.contains(&format!("Content-Type: {mime}\r\n")),
            "{path}: {headers}"
        );
        assert!(!body.is_empty(), "{path}: empty body");
    }

    // Admitted deep-link route from manifest.json serves generation-pinned index.html.
    let (headers, route_body) = http_request(port, "GET", "/apps/demo/items/company-01");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
    assert!(headers.contains("Content-Type: text/html; charset=utf-8\r\n"));
    assert_eq!(route_body, body);

    // Paths outside base path or missing .wasm return 404.
    for denied in ["/", "/dom-shell.mjs", "/apps/demo/missing.wasm"] {
        let (headers, _) = http_request(port, "GET", denied);
        assert!(
            headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "expected 404 for {denied}, got: {headers}"
        );
    }

    let _ = fs::remove_dir_all(&runtime_dir);
    let _ = fs::remove_dir_all(&bundle_dir);
}

#[test]
fn classic_bundle_serving_and_strict_csp_remain_unchanged() {
    let dir = unique_temp_dir("classic");
    let policy: Policy = serde_json::from_str(include_str!("../examples/policy.json")).unwrap();
    wodget::modules::link(
        "app.ifc",
        &BTreeMap::from([(
            "app.ifc".into(),
            include_str!("../examples/studio.wodget").into(),
        )]),
    )
    .unwrap()
    .compile(&policy, true)
    .unwrap()
    .write_to(&dir)
    .unwrap();
    fs::write(dir.join("secret.txt"), "do not serve").unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = dir.clone();
    thread::spawn(move || server::serve_listener(served_dir, listener).unwrap());

    let (headers, body) = http_request(port, "GET", "/");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: text/html; charset=utf-8\r\n"));
    assert!(
        !headers.contains("Content-Security-Policy:"),
        "Classic bundle HTTP headers must remain unchanged: {headers}"
    );
    assert!(!headers.contains("wasm-unsafe-eval"));
    let html = String::from_utf8(body).unwrap();
    assert!(html.contains("script-src 'self' 'unsafe-eval'"));
    assert!(html.contains("connect-src 'none'"));

    for (path, mime) in [
        ("/app.js", "text/javascript; charset=utf-8"),
        ("/ses.js", "text/javascript; charset=utf-8"),
        ("/app.css", "text/css; charset=utf-8"),
        ("/ir.json", "application/json; charset=utf-8"),
        ("/modules.json", "application/json; charset=utf-8"),
    ] {
        let (headers, body) = http_request(port, "GET", path);
        assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{path}");
        assert!(
            headers.contains(&format!("Content-Type: {mime}\r\n")),
            "{path}: {headers}"
        );
        assert!(!body.is_empty(), "{path}");
    }

    for missing in [
        "/dom-shell.mjs",
        "/manifest.json",
        "/app.wir",
        "/actor_wasm_runtime.wasm",
        "/fetch_broker_wasm.wasm",
        "/secret.txt",
    ] {
        let (headers, _) = http_request(port, "GET", missing);
        assert!(
            headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "expected 404 for {missing}, got: {headers}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn malformed_wasm_manifest_rejects_before_dispatch() {
    let dir = unique_temp_dir("invalid-manifest");
    fs::write(dir.join("dom-shell.mjs"), "export function mount() {}").unwrap();
    for manifest in [
        r#"{"base_path":"//outside/"}"#.to_owned(),
        r#"{"base_path":"relative/path/"}"#.to_owned(),
        "{".to_owned(),
    ] {
        fs::write(dir.join("manifest.json"), manifest).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        assert!(server::serve_listener(dir.clone(), listener).is_err());
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn provider_neutral_wasm_bundle_emits_approved_origins_in_http_csp_and_rejects_tampered_origins() {
    let source = r#"
app "Neutral CSP Serve Test" {
  layout main;
  record Note { id: text; body: text; }
  capability list_notes query(text) -> list<Note>;
  actor notes {
    uses list_notes;
    resource all_notes: list<Note> = list_notes("");
    view {
      <section><p>Notes</p></section>
    }
  }
}
"#;
    let origin = "http://127.0.0.1:43211";
    let invocation_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let invocation_digest = sha256_hex(&serde_json::to_vec(&invocation_plan).unwrap());

    let transport_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "notes-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "notes"}],
            "query": {"prefix": 128},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 65536,
            "response_bytes": 65536,
            "deadline_ms": 10000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": {"tag": "ok", "variant": null}
                    }
                ]
            }
        }
    });
    let checked_plan = neutral_plans::parse(&transport_json.to_string()).unwrap();
    let plan_digest = checked_plan.digest().to_owned();
    let checked_plans = BTreeMap::from([(plan_digest.clone(), checked_plan)]);

    let ports = vec![
        json!({"id": "pn.identity", "direction": "ingress", "family": "identity", "schema": {"kind": "text"}}),
        json!({"id": "pn.completion", "direction": "ingress", "family": "completion", "schema": {"kind": "bool"}}),
        json!({"id": "request", "direction": "egress", "family": "transport", "schema": {"kind": "text"}}),
        json!({"id": "response", "direction": "ingress", "family": "transport", "schema": {"kind": "text"}}),
    ];
    let grants = json!({
        "pn.identity": {
            "direction": "ingress",
            "family": "identity",
            "audience": "current_invocation",
            "destination": "host:invocation",
            "plan_digest": &invocation_digest
        },
        "pn.completion": {
            "direction": "ingress",
            "family": "completion",
            "audience": "current_invocation",
            "destination": "host:invocation",
            "plan_digest": &invocation_digest
        },
        "request": {
            "direction": "egress",
            "family": "transport",
            "audience": "notes-api",
            "destination": origin,
            "plan_digest": &plan_digest
        },
        "response": {
            "direction": "ingress",
            "family": "transport",
            "audience": "notes-api",
            "destination": origin,
            "plan_digest": &plan_digest
        }
    });

    let raw_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "Note": {"kind": "record", "fields": {"id": {"kind": "text"}, "body": {"kind": "text"}}}
        },
        "operations": {
            "list_notes": {
                "kind": "query",
                "input": {"kind": "text"},
                "output": {"kind": "list", "item": {"kind": "named", "name": "Note"}},
                "ports": ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(raw_contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();

    let wasm_digest = sha256_hex(b"\0asm\x01\0\0\0synthetic-neutral-csp-cap");
    let manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "notes.wasm_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &wasm_digest,
        "source_digest": &wasm_digest,
        "allowed_imports": [
            "wasi_snapshot_preview1.fd_write",
            "wasi_snapshot_preview1.proc_exit"
        ],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": {"kind": "bool"},
            "custody": "browser",
            "value": {"tag": "bool", "value": false}
        },
        "exports": {
            "list_notes": {
                "contract_digest": &contract_digest,
                "operation": "list_notes",
                "ports": grants.clone()
            }
        }
    }))
    .unwrap();
    let checked_binding = neutral_binding::validate(
        manifest.clone(),
        &BTreeMap::from([(contract_digest.clone(), checked_contract)]),
    )
    .unwrap();

    let package = NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest.clone(), raw_contract)]),
        bindings: BTreeMap::from([("notes.wasm_cap".into(), manifest)]),
    };
    let inputs = NeutralInputs::validate(package).expect("validate neutral package");
    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "notes.wasm_cap": {
                "digest": checked_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "list_notes": {
                        "contract_digest": &contract_digest,
                        "operation": "list_notes",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": grants
                    }
                }
            }
        },
        "actors": {
            "notes": {
                "list_notes": {"binding": "notes.wasm_cap", "export": "list_notes"}
            }
        }
    }))
    .unwrap();
    let policy = Policy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "Note": {"id": "text", "body": "text"}
        },
        "actors": {"notes": {"reads": [], "uses": ["list_notes"]}},
        "operations": {
            "list_notes": {
                "kind": "query",
                "input": "text",
                "output": {"list": {"record": "Note"}},
                "binding": "list_notes"
            }
        },
        "providers": {
            "list_notes": {
                "transport": "neutral",
                "configuration": {"binding": "notes.wasm_cap", "export": "list_notes"}
            }
        }
    }))
    .unwrap();

    let options = WasmEmitOptions {
        neutral_plans: checked_plans,
        ..WasmEmitOptions::default()
    };
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &options,
    )
    .expect("compile_wasm_neutral with third-party origin should succeed");

    let bundle_dir = unique_temp_dir("neutral-origin-csp");
    bundle.write_to(&bundle_dir).unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    thread::spawn(move || server::serve_listener(served_dir, listener).unwrap());

    let (headers, body) = http_request(port, "GET", "/");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
    let expected_html = bundle.index_html.as_ref().unwrap();
    let served_html = String::from_utf8(body).unwrap();
    let expected_gen = bundle.generation_id().unwrap();
    assert_eq!(
        extract_html_attr(&served_html, "data-wodget-manifest"),
        Some(format!("/_wodget_gen/{expected_gen}/manifest.json").as_str())
    );

    let http_csp = extract_http_csp(&headers).expect("HTTP Content-Security-Policy header");
    let meta_csp = extract_meta_csp(expected_html).expect("index.html <meta> CSP");
    assert!(
        http_csp.contains("connect-src 'self' http://127.0.0.1:43211;"),
        "HTTP CSP must include approved third-party origin: {http_csp}"
    );
    assert_eq!(
        http_csp, meta_csp,
        "HTTP CSP header must match index.html <meta> CSP byte-for-byte"
    );

    // Tampered manifest.json on a flat-only deployment (without `.wodget-generations`)
    // with invalid or injection origins must fail closed before dispatch.
    let tampered_dir = unique_temp_dir("tampered-origin-csp");
    bundle.write_to(&tampered_dir).unwrap();
    fs::remove_dir_all(tampered_dir.join(wodget::wasm::GENERATIONS_DIR_NAME)).unwrap();
    for bad_origin in [
        "https://evil.com; script-src 'unsafe-inline'",
        "https://evil.com/path",
        "https://evil.com?q=1",
        "https://evil.com#frag",
        "https://user@evil.com",
        "https://evil.com,https://other.com",
        "https://evil.com https://other.com",
        "https://evil.com\r\nX-Injected: 1",
        "http://evil.com",
        "https://evil.com:443",
        "javascript:alert(1)",
    ] {
        let mut parsed: serde_json::Value = serde_json::from_str(&bundle.manifest_json).unwrap();
        parsed["origins"] = json!({ bad_origin: 2 });
        fs::write(
            tampered_dir.join("manifest.json"),
            serde_json::to_string_pretty(&parsed).unwrap(),
        )
        .unwrap();
        let rejected_listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        assert!(
            server::serve_listener(tampered_dir.clone(), rejected_listener).is_err(),
            "serve_listener must fail closed for tampered origin {bad_origin:?}"
        );
    }

    let _ = fs::remove_dir_all(&bundle_dir);
    let _ = fs::remove_dir_all(&tampered_dir);
}

#[test]
fn ssr_enabled_wasm_bundle_serves_stream_swap_with_strict_csp_and_rejects_symlink() {
    let bundle_dir = unique_temp_dir("ssr-stream-swap");
    let outside_dir = unique_temp_dir("ssr-stream-swap-outside");
    let options = WasmEmitOptions {
        enable_ssr: true,
        ..WasmEmitOptions::default()
    };
    let bundle = compile_wasm(
        navigation_fixture::SOURCE,
        &navigation_fixture::policy(),
        Profile::Legacy,
        &options,
    )
    .expect("compile_wasm with enable_ssr should succeed");
    bundle.write_to(&bundle_dir).unwrap();

    let expected_swap = bundle
        .extra_text_files
        .get("stream-swap.mjs")
        .expect("stream-swap.mjs emitted when enable_ssr=true");

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    thread::spawn(move || server::serve_listener(served_dir, listener).unwrap());

    // 1. Regular /stream-swap.mjs serves with text/javascript; charset=utf-8 and strict WASM CSP.
    let (headers, body) = http_request(port, "GET", "/stream-swap.mjs");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
    assert!(
        headers.contains("Content-Type: text/javascript; charset=utf-8\r\n"),
        "{headers}"
    );
    assert!(headers.contains("X-Content-Type-Options: nosniff\r\n"));
    let http_csp = extract_http_csp(&headers).expect("strict CSP header on /stream-swap.mjs");
    assert!(http_csp.contains("script-src 'self' 'wasm-unsafe-eval'"));
    assert!(!http_csp.contains("'unsafe-eval'"));
    assert!(!http_csp.contains("'unsafe-inline'"));
    assert_eq!(body, expected_swap.as_bytes());

    let (head_headers, head_body) = http_request(port, "HEAD", "/stream-swap.mjs");
    assert!(head_headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(head_headers.contains(&format!("Content-Length: {}\r\n", expected_swap.len())));
    assert!(head_body.is_empty());

    // 2. On a flat-only deployment (without `.wodget-generations`), replacing
    //    stream-swap.mjs with a symlink (or non-regular file) must fail closed with 404.
    let flat_dir = unique_temp_dir("ssr-stream-swap-flat");
    bundle.write_to(&flat_dir).unwrap();
    fs::remove_dir_all(flat_dir.join(wodget::wasm::GENERATIONS_DIR_NAME)).unwrap();
    let flat_listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let flat_port = flat_listener.local_addr().unwrap().port();
    let flat_served = flat_dir.clone();
    thread::spawn(move || server::serve_listener(flat_served, flat_listener).unwrap());

    let swap_path = flat_dir.join("stream-swap.mjs");
    let secret_target = outside_dir.join("secret-swap.mjs");
    fs::write(&secret_target, "export const leaked = true;\n").unwrap();
    fs::remove_file(&swap_path).unwrap();

    #[cfg(unix)]
    let symlink_created = std::os::unix::fs::symlink(&secret_target, &swap_path).is_ok();
    #[cfg(windows)]
    let symlink_created = match std::os::windows::fs::symlink_file(&secret_target, &swap_path) {
        Ok(()) => true,
        Err(err) if err.raw_os_error() == Some(1314) => false,
        Err(err) => panic!("unexpected symlink_file error: {err}"),
    };

    if symlink_created {
        let (sym_headers, sym_body) = http_request(flat_port, "GET", "/stream-swap.mjs");
        assert!(
            sym_headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "symlinked /stream-swap.mjs must return 404, got: {sym_headers}"
        );
        assert!(
            !String::from_utf8_lossy(&sym_body).contains("leaked"),
            "symlink target must never leak"
        );
        let _ = fs::remove_file(&swap_path);
    }

    // Non-regular directory at stream-swap.mjs also fails closed with 404 on every OS.
    fs::create_dir(&swap_path).unwrap();
    let (dir_headers, _) = http_request(flat_port, "GET", "/stream-swap.mjs");
    assert!(
        dir_headers.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "non-regular /stream-swap.mjs must return 404, got: {dir_headers}"
    );

    let _ = fs::remove_dir_all(&flat_dir);
    let _ = fs::remove_dir_all(&bundle_dir);
    let _ = fs::remove_dir_all(&outside_dir);
}

#[test]
fn serve_coordinates_with_concurrent_bundle_rebuilds_via_bundle_read_lock() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let policy = Policy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "records": {},
  "actors": { "solo": { "reads": [], "uses": [] } }
}"#,
    )
    .unwrap();
    let gen1 = Arc::new(
        compile_wasm(
            r#"app "ServeConcGen1" { layout workspace; actor solo { state v: text = "gen1"; view { <p>{v}</p> } } }"#,
            &policy,
            Profile::Legacy,
            &WasmEmitOptions::default(),
        )
        .unwrap(),
    );
    let gen2 = Arc::new(
        compile_wasm(
            r#"app "ServeConcGen2" { layout workspace; actor solo { state v: text = "gen2-updated"; view { <p>{v}</p> } } }"#,
            &policy,
            Profile::Legacy,
            &WasmEmitOptions::default(),
        )
        .unwrap(),
    );

    let g1_wir_sha = sha256_hex(&gen1.binary_files["actor-0.wir"]);
    let g2_wir_sha = sha256_hex(&gen2.binary_files["actor-0.wir"]);

    let bundle_dir = unique_temp_dir("serve-concurrent-rebuild");
    gen1.write_to(&bundle_dir).unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    thread::spawn(move || {
        let _ = server::serve_listener(served_dir, listener);
    });

    let done = Arc::new(AtomicBool::new(false));
    let writer_dir = bundle_dir.clone();
    let w_done = Arc::clone(&done);
    let w_gen1 = Arc::clone(&gen1);
    let w_gen2 = Arc::clone(&gen2);
    let writer = thread::spawn(move || {
        for i in 0..12 {
            let b = if i % 2 == 0 { &w_gen2 } else { &w_gen1 };
            b.write_to(&writer_dir)
                .expect("concurrent bundle rebuild should succeed cleanly");
        }
        w_done.store(true, Ordering::Relaxed);
    });

    let mut checks = 0usize;
    while !done.load(Ordering::Relaxed) || checks < 8 {
        let (m_headers, m_body) = http_request(port, "GET", "/manifest.json");
        assert!(m_headers.starts_with("HTTP/1.1 200 OK\r\n"), "{m_headers}");
        let parsed: WasmManifest =
            serde_json::from_slice(&m_body).expect("manifest.json must parse cleanly");
        assert!(
            parsed.title == "ServeConcGen1" || parsed.title == "ServeConcGen2",
            "unexpected manifest title: {}",
            parsed.title
        );

        let (w_headers, w_body) = http_request(port, "GET", "/actor-0.wir");
        assert!(w_headers.starts_with("HTTP/1.1 200 OK\r\n"), "{w_headers}");
        let got_sha = sha256_hex(&w_body);
        assert!(
            got_sha == g1_wir_sha || got_sha == g2_wir_sha,
            "actor-0.wir must match a complete generation digest, got {got_sha}"
        );
        checks += 1;
    }

    writer.join().expect("writer thread panicked");
    for entry in fs::read_dir(&bundle_dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with('.') || name == GENERATIONS_DIR_NAME,
            "served bundle directory must not contain lock/temp dotfiles: `{name}`"
        );
    }

    let _ = fs::remove_dir_all(&bundle_dir);
}

#[test]
fn f3_live_http_barrier_rebuilds_preserve_in_flight_generations_and_update_fresh_navigations() {
    use std::sync::{Arc, Barrier};

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime_dir = unique_temp_dir("f3-barrier-rt");
    let bundle_dir = unique_temp_dir("f3-barrier-bundle");

    let actor_v1 = synthetic_actor_runtime_wasm(b"f3_actor_v1");
    let broker_v1 = synthetic_broker_runtime_wasm(b"f3_broker_v1");
    fs::write(runtime_dir.join("actor_wasm_runtime.wasm"), &actor_v1).unwrap();
    fs::write(runtime_dir.join("fetch_broker_wasm.wasm"), &broker_v1).unwrap();

    let two_actor_policy = Policy::from_json(
        r#"{
  "schema_version": 3,
  "data": { "Shared": { "fields": { "note": "text" } } },
  "capabilities": { "write_note": { "store": "Shared", "field": "note" } },
  "operations": {},
  "providers": {},
  "actors": {
    "writer": { "reads": [], "uses": ["write_note"] },
    "reader": { "reads": ["Shared"], "uses": [] }
  }
}"#,
    )
    .unwrap();
    let two_actor_src = r#"
app "F3BarrierTwoActor" {
  layout workspace;
  data Shared { note: text = "gen1"; }
  capability write_note writes Shared.note;
  actor writer {
    uses write_note;
    action send() { invoke write_note("hi"); }
    view { <button on:click={send()}>{"Send"}</button> }
  }
  actor reader {
    reads Shared;
    view { <p>{Shared.note}</p> }
  }
}
"#;

    let one_actor_policy_json = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "actors": { "solo": { "reads": [], "uses": [] } }
}"#;
    let one_actor_policy = Policy::from_json(one_actor_policy_json).unwrap();

    // Gen 1: 2-actor isolated at base "/" with core runtime, font-src 'none'.
    let gen1 = compile_wasm(
        two_actor_src,
        &two_actor_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            runtime_dir: Some(runtime_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();

    // Gen 2: 2-actor SHARED (`app.wir`) at base "/".
    let gen2_shared = compile_wasm(
        two_actor_src,
        &two_actor_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: false,
            runtime_dir: Some(runtime_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();

    // Gen 3: 1-actor isolated with bundled fonts/images (`font-src 'self'`) at base "/apps/v2/".
    let pres_policy: Policy = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/uix-presentation/policy.json")).unwrap(),
    )
    .unwrap();
    let pres_linked = source_files::load(
        &repo_root.join("examples/uix-presentation/app.wodget"),
        Some(&repo_root.join("examples/uix-presentation")),
    )
    .unwrap();
    let gen3_assets_base = compile_wasm_linked(
        &pres_linked,
        &pres_policy,
        Profile::Uix1,
        None,
        &WasmEmitOptions {
            base: ApplicationBase::parse("/apps/v2/").unwrap(),
            runtime_dir: Some(runtime_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();

    // Gen 4: Navigation routes at base "/apps/nav/" with updated runtime bytes.
    let runtime_dir_v2 = unique_temp_dir("f3-barrier-rt-v2");
    let actor_core_v2 = synthetic_actor_runtime_wasm(b"f3_actor_v2_changed");
    let broker_v2 = synthetic_broker_runtime_wasm(b"f3_broker_v2_changed");
    fs::write(
        runtime_dir_v2.join("actor_wasm_runtime.wasm"),
        &actor_core_v2,
    )
    .unwrap();
    fs::write(runtime_dir_v2.join("fetch_broker_wasm.wasm"), &broker_v2).unwrap();
    let gen4_routes = compile_wasm(
        navigation_fixture::SOURCE,
        &navigation_fixture::policy(),
        Profile::Legacy,
        &WasmEmitOptions {
            base: ApplicationBase::parse("/apps/nav/").unwrap(),
            runtime_dir: Some(runtime_dir_v2.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();

    // Publish Gen 1 and start live HTTP server.
    let g1_out = gen1.write_to_with_outcome(&bundle_dir).unwrap();
    assert!(is_valid_generation_id(&g1_out.generation_id));

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    thread::spawn(move || {
        let _ = server::serve_listener(served_dir, listener);
    });

    // Deterministic barriers between Gen 1 document/manifest fetch and slice/runtime fetches!
    let before_rebuilds = Arc::new(Barrier::new(2));
    let after_rebuilds = Arc::new(Barrier::new(2));

    let b1 = Arc::clone(&before_rebuilds);
    let b2 = Arc::clone(&after_rebuilds);
    let writer_dir = bundle_dir.clone();
    let g2_id = gen2_shared.generation_id().unwrap();
    let g3_id = gen3_assets_base.generation_id().unwrap();
    let g4_id = gen4_routes.generation_id().unwrap();
    let w_g2_id = g2_id.clone();
    let w_g3_id = g3_id.clone();
    let w_g4_id = g4_id.clone();
    let mut bad_bundle = compile_wasm(
        r#"app "BadGen" { layout workspace; actor solo { view { <p>{"bad"}</p> } } }"#,
        &one_actor_policy,
        Profile::Legacy,
        &WasmEmitOptions::default(),
    )
    .unwrap();
    bad_bundle
        .extra_text_files
        .insert("../escape.txt".to_owned(), "nope".to_owned());

    let writer = thread::spawn(move || {
        // Wait until in-flight client has loaded Gen 1's index.html & manifest.json.
        b1.wait();

        // Rebuild 1: switch isolated (2 actors) -> shared (`app.wir`).
        let o2 = gen2_shared.write_to_with_outcome(&writer_dir).unwrap();
        assert_eq!(o2.generation_id, w_g2_id);
        assert!(o2.cleanup_warnings.is_empty());

        // Rebuild 2: switch shared -> isolated with fonts/assets and base `/apps/v2/`.
        let o3 = gen3_assets_base.write_to_with_outcome(&writer_dir).unwrap();
        assert_eq!(o3.generation_id, w_g3_id);
        assert!(o3.cleanup_warnings.is_empty());

        // Rebuild 3: switch to navigation routes at `/apps/nav/` with updated runtime bytes.
        let o4 = gen4_routes.write_to_with_outcome(&writer_dir).unwrap();
        assert_eq!(o4.generation_id, w_g4_id);
        assert!(o4.cleanup_warnings.is_empty());

        // Inject a failed replacement (invalid non-portable output) and verify active Gen 4 survives!
        assert!(bad_bundle.write_to_with_outcome(&writer_dir).is_err());

        // Signal in-flight client to finish fetching Gen 1's slices & runtimes.
        b2.wait();
    });

    // Step 1 (in-flight old navigation): fetch `/` and pinned manifest BEFORE rebuilds.
    let (doc_headers, doc_body) = http_request(port, "GET", "/");
    assert!(
        doc_headers.starts_with("HTTP/1.1 200 OK\r\n"),
        "{doc_headers}"
    );
    assert!(doc_headers.contains("font-src 'none'"));
    let doc_html = String::from_utf8(doc_body).unwrap();
    let manifest_href =
        extract_html_attr(&doc_html, "data-wodget-manifest").expect("data-wodget-manifest");
    assert_eq!(
        manifest_href,
        format!("/_wodget_gen/{}/manifest.json", g1_out.generation_id)
    );
    let (m1_headers, m1_body) = http_request(port, "GET", manifest_href);
    assert!(
        m1_headers.starts_with("HTTP/1.1 200 OK\r\n"),
        "{m1_headers}"
    );
    let m1: WasmManifest = serde_json::from_slice(&m1_body).unwrap();
    assert_eq!(m1.title, "F3BarrierTwoActor");
    assert_eq!(m1.actor_count, 2);

    // Pause at barrier while writer executes 3 live rebuilds + 1 failed replacement!
    before_rebuilds.wait();
    after_rebuilds.wait();
    writer.join().expect("writer panicked");

    // Step 2 (in-flight old navigation resumes AFTER Gen 2, Gen 3, Gen 4 committed!):
    // Every pinned Gen 1 resource MUST still serve 200 OK with exact SHA-256 digest agreement!
    let gen1_prefix = format!("/_wodget_gen/{}", g1_out.generation_id);
    for (rel, expected_mime) in [
        ("dom-shell.mjs", "text/javascript; charset=utf-8"),
        ("app.css", "text/css; charset=utf-8"),
        ("actor-0.wir", "application/octet-stream"),
        ("actor-1.wir", "application/octet-stream"),
        ("actor_wasm_runtime.wasm", "application/wasm"),
        ("fetch_broker_wasm.wasm", "application/wasm"),
    ] {
        let req_path = format!("{gen1_prefix}/{rel}");
        let (h, b) = http_request(port, "GET", &req_path);
        assert!(
            h.starts_with("HTTP/1.1 200 OK\r\n"),
            "in-flight gen1 resource `{req_path}` must remain servable: {h}"
        );
        assert!(h.contains(&format!("Content-Type: {expected_mime}\r\n")));
        assert!(
            h.contains("font-src 'none'"),
            "gen1 resource must keep gen1 CSP: {h}"
        );
        let art = m1
            .artifacts
            .get(rel)
            .unwrap_or_else(|| panic!("gen1 manifest missing artifact `{rel}`"));
        assert_eq!(b.len(), art.bytes, "gen1 `{rel}` length mismatch");
        assert_eq!(sha256_hex(&b), art.sha256, "gen1 `{rel}` sha256 mismatch");
    }
    // Gen 1 never declared `app.wir`, so `/_wodget_gen/<g1>/app.wir` must 404.
    let (g1_app_wir_h, _) = http_request(port, "GET", &format!("{gen1_prefix}/app.wir"));
    assert!(g1_app_wir_h.starts_with("HTTP/1.1 404 Not Found\r\n"));

    // Retained Gen 2 (shared) still serves its `app.wir` cleanly, and retained Gen 3 serves
    // its fonts/assets under `/apps/v2/_wodget_gen/<g3>/...` with `font-src 'self'`!
    let (g2_wir_h, g2_wir_b) = http_request(port, "GET", &format!("/_wodget_gen/{g2_id}/app.wir"));
    assert!(g2_wir_h.starts_with("HTTP/1.1 200 OK\r\n"), "{g2_wir_h}");
    assert!(g2_wir_b.starts_with(WIR_MAGIC));

    let (g3_m_h, g3_m_b) = http_request(
        port,
        "GET",
        &format!("/apps/v2/_wodget_gen/{g3_id}/manifest.json"),
    );
    assert!(g3_m_h.starts_with("HTTP/1.1 200 OK\r\n"), "{g3_m_h}");
    assert!(
        g3_m_h.contains("font-src 'self'"),
        "gen3 with fonts must emit font-src 'self': {g3_m_h}"
    );
    let m3: WasmManifest = serde_json::from_slice(&g3_m_b).unwrap();
    for asset in m3.assets.values() {
        let asset_url = format!("/apps/v2/_wodget_gen/{g3_id}/{}", asset.path);
        let (ah, ab) = http_request(port, "GET", &asset_url);
        assert!(ah.starts_with("HTTP/1.1 200 OK\r\n"), "{asset_url}: {ah}");
        assert_eq!(ab.len(), asset.bytes);
    }

    // Step 3 (fresh navigation sees Gen 4's updated base `/apps/nav/`, routes, CSP, and runtime v2!):
    let (old_root_h, _) = http_request(port, "GET", "/");
    assert!(
        old_root_h.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "after base changed to /apps/nav/, old `/` must 404: {old_root_h}"
    );
    let (nav_h, nav_body) = http_request(port, "GET", "/apps/nav/items/company-01");
    assert!(nav_h.starts_with("HTTP/1.1 200 OK\r\n"), "{nav_h}");
    let nav_html = String::from_utf8(nav_body).unwrap();
    assert_eq!(
        extract_html_attr(&nav_html, "data-wodget-manifest"),
        Some(format!("/apps/nav/_wodget_gen/{g4_id}/manifest.json").as_str())
    );
    assert_eq!(
        extract_html_attr(&nav_html, "data-app-base"),
        Some("/apps/nav/")
    );
    let (rt4_h, rt4_b) = http_request(
        port,
        "GET",
        &format!("/apps/nav/_wodget_gen/{g4_id}/actor_wasm_runtime.wasm"),
    );
    assert!(rt4_h.starts_with("HTTP/1.1 200 OK\r\n"), "{rt4_h}");
    assert_eq!(rt4_b, actor_core_v2);
    // Stale removed `actor-1.wir` and `app.wir` must 404 on active root!
    for stale in ["/apps/nav/app.wir", "/apps/nav/actor-1.wir"] {
        let (sh, _) = http_request(port, "GET", stale);
        assert!(
            sh.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "stale `{stale}` must 404 on active generation: {sh}"
        );
    }

    // Step 4: Publish two more generations so Gen 1 leaves MAX_RETAINED_GENERATIONS (4).
    // Finding 2: because Gen 1 acquired a bounded navigation pin lease during Step 1, it MUST
    // still be servable across >4 publishes until its lease is released or expires!
    let mut last_extra_bundle = None;
    for extra in 5..=6 {
        let extra_bundle = compile_wasm(
            &format!(
                r#"app "F3Extra{extra}" {{ layout workspace; actor solo {{ state s: text = "v{extra}"; view {{ <p>{{s}}</p> }} }} }}"#
            ),
            &one_actor_policy,
            Profile::Legacy,
            &WasmEmitOptions::default(),
        )
        .unwrap();
        extra_bundle.write_to_with_outcome(&bundle_dir).unwrap();
        last_extra_bundle = Some(extra_bundle);
    }
    let final_state = read_generation_state(&bundle_dir).unwrap().unwrap();
    assert!(final_state.retained_generations.len() <= MAX_RETAINED_GENERATIONS);
    assert!(
        !final_state
            .retained_generations
            .contains(&g1_out.generation_id),
        "gen1 should leave retained_generations after 6 distinct generations"
    );
    // While pinned, in-flight Gen 1 remains servable (Finding 2)!
    let (pinned_g1_h, pinned_g1_b) = http_request(
        port,
        "GET",
        &format!("/_wodget_gen/{}/manifest.json", g1_out.generation_id),
    );
    assert!(
        pinned_g1_h.starts_with("HTTP/1.1 200 OK\r\n"),
        "pinned gen1 must survive >4 publishes while lease is active: {pinned_g1_h}"
    );
    assert_eq!(pinned_g1_b, m1_body);

    // Once unpinned and a publish triggers reclamation, evicted gen1 is removed and returns 404!
    unpin_generation(&bundle_dir, &g1_out.generation_id).unwrap();
    last_extra_bundle
        .unwrap()
        .write_to_with_outcome(&bundle_dir)
        .unwrap();
    assert!(
        !generation_exists(&bundle_dir, &g1_out.generation_id).unwrap(),
        "unpinned retired gen1 archive must be reclaimed from disk"
    );
    for rejected in [
        format!("/_wodget_gen/{}/manifest.json", g1_out.generation_id),
        "/_wodget_gen/gen-zzzzzzzzzzzzzzzz/manifest.json".to_owned(),
        "/_wodget_gen/../manifest.json".to_owned(),
        format!("/_wodget_gen/{}/state.json", final_state.active_generation),
    ] {
        let (rh, _) = http_request(port, "GET", &rejected);
        assert!(
            rh.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "expected 404 for `{rejected}`, got: {rh}"
        );
    }

    let _ = fs::remove_dir_all(&runtime_dir);
    let _ = fs::remove_dir_all(&runtime_dir_v2);
    let _ = fs::remove_dir_all(&bundle_dir);
}

#[test]
fn finding2_in_flight_navigation_survives_six_publishes_with_external_runtime_and_reclaims_on_ttl()
{
    use std::sync::{Arc, Barrier};

    let bundle_dir = unique_temp_dir("f2-six-publishes");
    let one_actor_policy_json = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "actors": { "solo": { "reads": [], "uses": [] } }
}"#;
    let one_actor_policy = Policy::from_json(one_actor_policy_json).unwrap();
    let two_actor_policy = Policy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "actors": {
    "a": { "reads": [], "uses": [] },
    "b": { "reads": [], "uses": [] }
  }
}"#,
    )
    .unwrap();

    // Provision EXTERNAL (non-packaged) runtime files in `bundle_dir` before publishing Gen 0.
    let ext_actor_v0 = synthetic_actor_runtime_wasm(b"f2_ext_actor_v0");
    let ext_broker_v0 = synthetic_broker_runtime_wasm(b"f2_ext_broker_v0");
    fs::write(bundle_dir.join("actor_wasm_runtime.wasm"), &ext_actor_v0).unwrap();
    fs::write(bundle_dir.join("fetch_broker_wasm.wasm"), &ext_broker_v0).unwrap();

    let gen0 = compile_wasm(
        r#"app "F2Gen0" { layout workspace; actor a { view { <p>{"a0"}</p> } } actor b { view { <p>{"b0"}</p> } } }"#,
        &two_actor_policy,
        Profile::Legacy,
        &WasmEmitOptions::default(),
    )
    .unwrap();
    let g0_out = gen0.write_to_with_outcome(&bundle_dir).unwrap();

    // Pre-compile all 6 subsequent generations BEFORE opening the short-TTL pin lease so
    // the 6 publishes between HTTP barriers run purely as disk publishes (~30ms << 1500ms TTL).
    let ext_actor_v6 = synthetic_actor_runtime_wasm(b"f2_ext_actor_v6_mutated");
    let mut precompiled_publishes = Vec::new();
    for i in 1..=6 {
        let ext_bytes = if i == 6 {
            ext_actor_v6.clone()
        } else {
            synthetic_actor_runtime_wasm(format!("f2_ext_actor_v{i}").as_bytes())
        };
        let b = compile_wasm(
            &format!(
                r#"app "F2Gen{i}" {{ layout workspace; actor solo {{ state s: text = "v{i}"; view {{ <p>{{s}}</p> }} }} }}"#
            ),
            &one_actor_policy,
            Profile::Legacy,
            &WasmEmitOptions {
                per_actor_isolation: i % 2 == 1,
                base: if i == 6 {
                    ApplicationBase::parse("/final/").unwrap()
                } else {
                    ApplicationBase::default()
                },
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        precompiled_publishes.push((ext_bytes, b));
    }

    // Serve with a 1500ms pin TTL so we test both >4-publish survival AND real TTL reclamation!
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    thread::spawn(move || {
        let _ = server::serve_listener_with_pin_ttl_ms(served_dir, listener, 1500);
    });

    let before_rebuilds = Arc::new(Barrier::new(2));
    let after_rebuilds = Arc::new(Barrier::new(2));
    let b1 = Arc::clone(&before_rebuilds);
    let b2 = Arc::clone(&after_rebuilds);
    let w_dir = bundle_dir.clone();

    let writer = thread::spawn(move || {
        b1.wait();
        // Publish 6 MORE distinct generations (>4!) switching modes, actor counts, bases,
        // and mutating the external runtime `.wasm` bytes on disk!
        for (ext_bytes, b) in precompiled_publishes {
            fs::write(w_dir.join("actor_wasm_runtime.wasm"), &ext_bytes).unwrap();
            b.write_to_with_outcome(&w_dir).unwrap();
        }
        b2.wait();
    });

    // Old client starts navigation on Gen 0 (pins Gen 0 with 250ms lease).
    let (h0, body0) = http_request(port, "GET", "/");
    assert!(h0.starts_with("HTTP/1.1 200 OK\r\n"), "{h0}");
    let html0 = String::from_utf8(body0).unwrap();
    let manifest_href = extract_html_attr(&html0, "data-wodget-manifest").unwrap();
    assert_eq!(
        manifest_href,
        format!("/_wodget_gen/{}/manifest.json", g0_out.generation_id)
    );

    // Wait while 6 distinct publishes execute (>4)!
    before_rebuilds.wait();
    after_rebuilds.wait();
    writer.join().expect("writer panicked");

    // Old client finishes fetching Gen 0's external `.wasm` and slices:
    // MUST receive exact ORIGINAL `ext_actor_v0` bytes (NEVER root's mutated `ext_actor_v6`!).
    let (rt0_h, rt0_b) = http_request(
        port,
        "GET",
        &format!(
            "/_wodget_gen/{}/actor_wasm_runtime.wasm",
            g0_out.generation_id
        ),
    );
    assert!(
        rt0_h.starts_with("HTTP/1.1 200 OK\r\n"),
        "pinned gen0 external wasm must remain servable after 6 publishes: {rt0_h}"
    );
    assert_eq!(
        rt0_b, ext_actor_v0,
        "server MUST NEVER substitute current root external wasm for an older pinned generation"
    );

    // Fresh navigation sees Gen 6 at `/final/` with `ext_actor_v6`.
    let (h6, body6) = http_request(port, "GET", "/final/");
    assert!(h6.starts_with("HTTP/1.1 200 OK\r\n"), "{h6}");
    let html6 = String::from_utf8(body6).unwrap();
    let m6_href = extract_html_attr(&html6, "data-wodget-manifest").unwrap();
    let g6_prefix = m6_href.strip_suffix("/manifest.json").unwrap();
    let (rt6_h, rt6_b) = http_request(port, "GET", &format!("{g6_prefix}/actor_wasm_runtime.wasm"));
    assert!(rt6_h.starts_with("HTTP/1.1 200 OK\r\n"), "{rt6_h}");
    assert_eq!(rt6_b, ext_actor_v6);

    // Wait past the 1500ms TTL, trigger a rebuild, and verify Gen 0 is reclaimed from disk and 404s!
    thread::sleep(Duration::from_millis(1650));
    let trigger = compile_wasm(
        r#"app "F2Gen6" { layout workspace; actor solo { state s: text = "v6"; view { <p>{s}</p> } } }"#,
        &one_actor_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: false,
            base: ApplicationBase::parse("/final/").unwrap(),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    trigger.write_to_with_outcome(&bundle_dir).unwrap();
    assert!(
        !generation_exists(&bundle_dir, &g0_out.generation_id).unwrap(),
        "expired gen0 archive must be reclaimed from disk"
    );
    let (expired_h, _) = http_request(
        port,
        "GET",
        &format!("/_wodget_gen/{}/manifest.json", g0_out.generation_id),
    );
    assert!(
        expired_h.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "expired gen0 must return 404: {expired_h}"
    );

    let _ = fs::remove_dir_all(&bundle_dir);
}

#[test]
fn finding8_cached_generation_serving_reads_only_requested_asset_and_supports_keepalive() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let bundle_dir = unique_temp_dir("f8-cached-assets");

    let pres_policy: Policy = serde_json::from_str(
        &fs::read_to_string(repo_root.join("examples/uix-presentation/policy.json")).unwrap(),
    )
    .unwrap();
    let pres_linked = source_files::load(
        &repo_root.join("examples/uix-presentation/app.wodget"),
        Some(&repo_root.join("examples/uix-presentation")),
    )
    .unwrap();
    let bundle = compile_wasm_linked(
        &pres_linked,
        &pres_policy,
        Profile::Uix1,
        None,
        &WasmEmitOptions::default(),
    )
    .unwrap();
    let out = bundle.write_to_with_outcome(&bundle_dir).unwrap();
    assert!(
        bundle.manifest.assets.len() >= 2,
        "uix-presentation fixture must have >= 2 bundled assets"
    );
    let first_asset = bundle.manifest.assets.values().next().unwrap().clone();
    let total_all_asset_bytes: usize = bundle.manifest.assets.values().map(|a| a.bytes).sum();
    assert!(
        total_all_asset_bytes > first_asset.bytes,
        "bundle must have multiple assets so single-asset read is distinguishable"
    );

    let diag = std::sync::Arc::new(server::ServeDiagnostics::default());
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    let diag_srv = std::sync::Arc::clone(&diag);
    thread::spawn(move || {
        if let Err(err) =
            server::serve_listener_with_diagnostics(served_dir, listener, 60_000, diag_srv)
        {
            eprintln!("r2 test server 1 exited with error: {err}");
        }
    });

    // Warm up the generation cache once via `/`.
    let (h0, _) = http_request(port, "GET", "/");
    assert!(h0.starts_with("HTTP/1.1 200 OK\r\n"), "{h0}");

    // Reset per-server diagnostics and issue 8 requests for ONLY `first_asset` over persistent HTTP/1.1 keep-alive!
    diag.reset();
    let req_path = format!("/_wodget_gen/{}/{}", out.generation_id, first_asset.path);
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    for i in 0..8 {
        let conn = if i == 7 { "close" } else { "keep-alive" };
        write!(
            socket,
            "GET {req_path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: {conn}\r\n\r\n"
        )
        .unwrap();
        let mut hdr = Vec::new();
        let mut byte = [0u8; 1];
        while !hdr.windows(4).any(|w| w == b"\r\n\r\n") {
            socket.read_exact(&mut byte).unwrap();
            hdr.push(byte[0]);
        }
        let hdr_str = String::from_utf8(hdr).unwrap();
        assert!(hdr_str.starts_with("HTTP/1.1 200 OK\r\n"), "{hdr_str}");
        if i < 7 {
            assert!(
                hdr_str.contains("Connection: keep-alive\r\n"),
                "expected keep-alive on req {i}: {hdr_str}"
            );
        }
        let cl: usize = hdr_str
            .lines()
            .find_map(|l| l.strip_prefix("Content-Length: "))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(cl, first_asset.bytes);
        let mut body = vec![0u8; cl];
        socket.read_exact(&mut body).unwrap();
    }

    let snap = diag.snapshot();
    assert_eq!(
        snap.gen_cache_hits, 8,
        "all 8 pinned asset requests must hit the cached generation index"
    );
    assert_eq!(snap.gen_cache_misses, 0);
    assert_eq!(
        snap.resource_reads, 8,
        "must read ONLY the single requested asset per request (never rescanning all assets)"
    );
    assert_eq!(
        snap.asset_bytes_hashed,
        (first_asset.bytes as u64) * 8,
        "must hash ONLY the requested asset bytes, not the entire asset directory"
    );

    let _ = fs::remove_dir_all(&bundle_dir);
}

#[test]
fn r2_finding1_finding2_finding3_authoritative_archive_repair_and_lease_fail_closed() {
    let bundle_dir = unique_temp_dir("r2-f1-f2-f3-serve");
    let make_bundle = |title: &str, actors: usize| {
        let mut src = format!("app \"{title}\" {{\n  layout workspace;\n");
        let mut actors_json = String::new();
        for i in 0..actors {
            src.push_str(&format!(
                "  actor a{i} {{ state x: text = \"{title}-{i}\"; view {{ <div><p>{{x}}</p></div> }} }}\n"
            ));
            if i > 0 {
                actors_json.push(',');
            }
            actors_json.push_str(&format!("\"a{i}\":{{\"reads\":[],\"uses\":[]}}"));
        }
        src.push_str("}\n");
        let policy = Policy::from_json(&format!(
            "{{\"schema_version\":3,\"operations\":{{}},\"providers\":{{}},\"actors\":{{{actors_json}}},\"capabilities\":{{}},\"data\":{{}}}}"
        ))
        .unwrap();
        compile_wasm(
            &src,
            &policy,
            Profile::Legacy,
            &WasmEmitOptions {
                per_actor_isolation: true,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap()
    };

    // 1. Finding 1: Mutating flat `manifest.json` on a managed bundle NEVER switches
    //    `server.rs` back to mutable flat files; committed `.wgen` stays authoritative!
    let b1 = make_bundle("AuthV1", 2);
    let out1 = b1.write_to_with_outcome(&bundle_dir).unwrap();
    fs::write(bundle_dir.join("manifest.json"), b"{\"corrupt\":true").unwrap();

    let diag = std::sync::Arc::new(server::ServeDiagnostics::default());
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let served_dir = bundle_dir.clone();
    let diag_srv = std::sync::Arc::clone(&diag);
    thread::spawn(move || {
        if let Err(err) =
            server::serve_listener_with_diagnostics(served_dir, listener, 60_000, diag_srv)
        {
            eprintln!("r2 test server 1 exited with error: {err}");
        }
    });

    let (h_doc, body_doc) = http_request(port, "GET", "/");
    assert!(h_doc.starts_with("HTTP/1.1 200 OK\r\n"), "{h_doc}");
    assert!(
        String::from_utf8_lossy(&body_doc)
            .contains(&format!("/_wodget_gen/{}/", out1.generation_id))
    );
    let (h_man, body_man) = http_request(port, "GET", "/manifest.json");
    assert!(h_man.starts_with("HTTP/1.1 200 OK\r\n"), "{h_man}");
    assert_eq!(body_man, b1.manifest_json.as_bytes());

    // 2. Finding 2: Corrupt a payload byte inside `.wgen` while index stays intact ->
    //    HTTP read of that asset fails closed -> unchanged rebuild repairs `.wgen` ->
    //    running server immediately invalidates stale cache and serves valid bytes!
    let arch_path =
        wodget::wasm::resolve_generation_archive_path(&bundle_dir, &out1.generation_id).unwrap();
    let arch = wodget::wasm::open_generation_archive(&bundle_dir, &out1.generation_id).unwrap();
    let css_entry = arch.index.entries.get("app.css").unwrap().clone();
    let mut raw = fs::read(&arch_path).unwrap();
    raw[css_entry.offset as usize] ^= 0xFF;
    fs::write(&arch_path, &raw).unwrap();

    let css_url = format!("/_wodget_gen/{}/app.css", out1.generation_id);
    let (h_corrupt, _) = http_request(port, "GET", &css_url);
    assert!(
        h_corrupt.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "corrupted archive entry must fail closed, got: {h_corrupt}"
    );
    let repaired_out = b1.write_to_with_outcome(&bundle_dir).unwrap();
    assert_eq!(repaired_out.generation_id, out1.generation_id);
    let (h_ok, body_ok) = http_request(port, "GET", &css_url);
    assert!(
        h_ok.starts_with("HTTP/1.1 200 OK\r\n"),
        "repaired archive must invalidate server cache and serve 200, got: {h_ok}"
    );
    assert_eq!(body_ok, b1.app_css.as_bytes());

    // 3. Finding 3: 64-actor navigation performs O(1) pin disk ops (1 for doc, 0 for 64 slices)!
    let b64 = make_bundle("Actors64", 64);
    let out64 = b64.write_to_with_outcome(&bundle_dir).unwrap();
    diag.reset();
    let (h64, _) = http_request(port, "GET", "/");
    assert!(h64.starts_with("HTTP/1.1 200 OK\r\n"), "{h64}");
    for i in 0..64 {
        let slice_url = format!("/_wodget_gen/{}/actor-{i}.wir", out64.generation_id);
        let (hs, _) = http_request(port, "GET", &slice_url);
        assert!(hs.starts_with("HTTP/1.1 200 OK\r\n"), "actor-{i}.wir: {hs}");
    }
    let snap64 = diag.snapshot();
    assert_eq!(
        snap64.pin_disk_ops, 1,
        "64-actor navigation must incur exactly 1 pin disk op on doc nav and 0 on all 64 slice requests"
    );

    // 4. Finding 3: Fill all 16 pin slots with distinct generations -> 17th generation navigation
    //    MUST fail closed with 503 Service Unavailable (NEVER issuing an unleased pinned doc)!
    let cap_dir = unique_temp_dir("r2-f3-pin-capacity");
    let mut cap_gens = Vec::new();
    for i in 0..wodget::wasm::MAX_PINNED_GENERATIONS {
        let bi = make_bundle(&format!("CapNav{i}"), 1);
        let gi = bi.write_to_with_outcome(&cap_dir).unwrap().generation_id;
        assert!(wodget::wasm::pin_generation_ms(&cap_dir, &gi, 60_000).unwrap());
        cap_gens.push(gi);
    }
    let b17 = make_bundle("CapNav17", 1);
    let _g17 = b17.write_to_with_outcome(&cap_dir).unwrap().generation_id;

    let cap_diag = std::sync::Arc::new(server::ServeDiagnostics::default());
    let cap_listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let cap_port = cap_listener.local_addr().unwrap().port();
    let cap_served = cap_dir.clone();
    let cap_diag_srv = std::sync::Arc::clone(&cap_diag);
    thread::spawn(move || {
        if let Err(err) =
            server::serve_listener_with_diagnostics(cap_served, cap_listener, 60_000, cap_diag_srv)
        {
            eprintln!("r2 test server 2 exited with error: {err}");
        }
    });

    let (h503, body503) = http_request(cap_port, "GET", "/");
    assert!(
        h503.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
        "refused pin lease at capacity must return 503, got: {h503}"
    );
    assert!(
        !String::from_utf8_lossy(&body503).contains("_wodget_gen/"),
        "503 response must NEVER issue a pinned HTML document"
    );
    assert_eq!(cap_diag.snapshot().pin_refusals, 1);

    // Unpin one slot -> 17th generation now succeeds with 200 OK!
    wodget::wasm::unpin_generation(&cap_dir, &cap_gens[0]).unwrap();
    let (h200, _) = http_request(cap_port, "GET", "/");
    assert!(
        h200.starts_with("HTTP/1.1 200 OK\r\n"),
        "after freeing a lease slot, navigation must succeed, got: {h200}"
    );

    // Lease persistence I/O failure on a fresh generation: replace pins dir with a regular file ->
    // server MUST fail closed with 503 Service Unavailable!
    let b18 = make_bundle("CapNav18", 1);
    let _g18 = b18.write_to_with_outcome(&cap_dir).unwrap().generation_id;
    let pins_dir = cap_dir
        .join(wodget::wasm::GENERATIONS_DIR_NAME)
        .join(wodget::wasm::GENERATION_PINS_DIR_NAME);
    fs::remove_dir_all(&pins_dir).unwrap();
    fs::write(&pins_dir, b"not-a-directory").unwrap();
    let (h_io_503, _) = http_request(cap_port, "GET", "/");
    assert!(
        h_io_503.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
        "lease persistence I/O error must fail closed with 503, got: {h_io_503}"
    );

    let _ = fs::remove_dir_all(&cap_dir);
    let _ = fs::remove_dir_all(&bundle_dir);
}
