//! Shared spec-compliant synthetic WebAssembly runtime fixtures for `wodget-ssr`
//! integration tests that exercise `--runtime-dir` packaging or HTTP `.wasm`
//! serving without building full `wasm32-unknown-unknown` runtimes.
#![allow(dead_code)]

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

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
pub fn build_synthetic_runtime_wasm(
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
        push_wasm_name(&mut custom, "wodget_ssr_test_tag");
        custom.extend_from_slice(custom_tag);
        push_wasm_section(&mut wasm, 0, &custom);
    }
    wasm
}

/// Builds a spec-compliant synthetic actor runtime module (`actor_wasm_runtime.wasm`).
pub fn synthetic_actor_runtime_wasm(tag: &[u8]) -> Vec<u8> {
    const P0: &[u8] = &[];
    const P1: &[u8] = &[0x7F];
    const P2: &[u8] = &[0x7F, 0x7F];
    const R1: &[u8] = &[0x7F];
    // CAP_NEEDS_WIR (1) | CAP_SSR_HTML (2) | CAP_HYDRATE (4) | CAP_ISOLATED_BIND (16)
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

/// Builds a spec-compliant synthetic broker runtime module (`fetch_broker_wasm.wasm`).
pub fn synthetic_broker_runtime_wasm(tag: &[u8]) -> Vec<u8> {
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
        ("broker_init_host_grants", P1, R1, 0),
        ("broker_admit_host_op_cached", P3, R1, 1),
        ("broker_init_replay_ops", P1, R1, 0),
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
    build_synthetic_runtime_wasm(exports, tag)
}

/// RAII temporary runtime directory populated with spec-compliant synthetic
/// `actor_wasm_runtime.wasm` and `fetch_broker_wasm.wasm` binaries.
pub struct SyntheticRuntimeDir {
    dir: PathBuf,
}

impl SyntheticRuntimeDir {
    pub fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "wodget-ssr-synth-rt-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir synthetic runtime dir");
        fs::write(
            dir.join("actor_wasm_runtime.wasm"),
            synthetic_actor_runtime_wasm(b"actor"),
        )
        .expect("write actor_wasm_runtime.wasm");
        fs::write(
            dir.join("fetch_broker_wasm.wasm"),
            synthetic_broker_runtime_wasm(b"broker"),
        )
        .expect("write fetch_broker_wasm.wasm");
        Self { dir }
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for SyntheticRuntimeDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
