use actor_broker_checked::relay::{RelayEdge, StoreReadGrant, StoreWriteGrant};
use actor_wasm_runtime::{
    ir_bin::{
        decode_program,
        encode::{encode_deliver_store_update, encode_deliver_store_update_batch, encode_program},
        Expr, Stmt, StoreUpdateInput,
    },
    Runtime,
};
use fetch_broker_wasm::{
    unified::{
        decode_route_store_write_output, encode_init_relays, encode_route_store_write,
        InitRelaysInput, RouteStoreWriteInput,
    },
    Broker,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use wodget::{
    check::{ContractOptions, Policy},
    flow_contract::Contract,
    source_files,
    wasm::{emit_bundle, WasmEmitOptions, RELAY_KIND_STORE},
    web::profile::Profile,
};
use wodget_ssr::{
    prerender_route, stream_page_prepared, ClosureSsrTransport, InProcessActorEngine,
    InProcessBrokerEngine, PreparedBundle, SsrQueryOutcome, SsrRequest,
};

#[derive(Serialize)]
struct CompilePhaseResult {
    revision: String,
    target_profile: String,
    per_actor_isolation: bool,
    embed: bool,
    enable_ssr: bool,
    flow_contract: bool,
    load_parse_ms: f64,
    check_ms: f64,
    emit_ms: f64,
    attach_validate_ms: f64,
    write_ms: f64,
    total_ms: f64,
    actor_count: usize,
    wir_bytes: usize,
    slice_count: usize,
    slice_bytes_total: usize,
    has_aggregate_wir: bool,
    relay_edge_count: usize,
    needs_doc_engine: bool,
}

#[derive(Serialize)]
struct SsrBenchResult {
    mode: String,
    per_actor_isolation: bool,
    iters: usize,
    warmup: usize,
    samples_ms: Vec<f64>,
    html_bytes: usize,
    replay_entries: usize,
    queries_dispatched: usize,
    queries_completed: usize,
}

#[derive(Serialize)]
struct RuntimeBenchResult {
    scenario: String,
    target_profile: String,
    total_ms: f64,
    ops: usize,
    samples_us: Vec<f64>,
    extra: serde_json::Value,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn elapsed_ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn elapsed_us(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1_000_000.0
}

fn profile_name(profile: Profile) -> &'static str {
    match profile {
        Profile::Legacy => "web-legacy",
        Profile::Uix1 => "web-uix-1",
    }
}

fn parse_profile(s: Option<&str>) -> Result<Profile, String> {
    match s {
        None => Err(
            "missing required --target-profile=<web-legacy|web-uix-1> flag (no implicit fallback)"
                .to_owned(),
        ),
        Some("web-legacy") | Some("legacy") => Ok(Profile::Legacy),
        Some("web-uix-1") | Some("uix1") => Ok(Profile::Uix1),
        Some(other) => Err(format!("unknown profile: {other}")),
    }
}

fn load_runtime(rt: &mut Runtime, wir: &[u8]) -> Result<(), String> {
    let len = rt
        .set_input_bytes(wir)
        .map_err(|rc| format!("set_input_bytes rc={rc}"))?;
    let rc = rt.load_program_for_actor_from_input(len, 0);
    if rc < 0 {
        return Err(format!("load_program_for_actor_from_input rc={rc}"));
    }
    let mrc = rt.mount();
    if mrc < 0 {
        return Err(format!("mount rc={mrc}"));
    }
    Ok(())
}

fn cmd_compile_iso(args: &[String]) -> Result<(), String> {
    let mut per_actor_isolation = false;
    let mut embed = false;
    let mut enable_ssr = false;
    let mut no_minify = false;
    let mut contract_path: Option<PathBuf> = None;
    let mut root_dir: Option<PathBuf> = None;
    let mut runtime_dir: Option<PathBuf> = None;
    let mut profile_str: Option<String> = None;
    let mut pos = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--per-actor-isolation" {
            per_actor_isolation = true;
        } else if a == "--shared-instance" {
            per_actor_isolation = false;
        } else if a == "--embed" {
            embed = true;
        } else if a == "--enable-ssr" {
            enable_ssr = true;
        } else if a == "--no-minify" {
            no_minify = true;
        } else if let Some(v) = a.strip_prefix("--flow-contract=") {
            contract_path = Some(PathBuf::from(v));
        } else if let Some(v) = a.strip_prefix("--target-profile=") {
            profile_str = Some(v.to_owned());
        } else if let Some(v) = a.strip_prefix("--runtime-dir=") {
            runtime_dir = Some(PathBuf::from(v));
        } else if a == "--root" && i + 1 < args.len() {
            i += 1;
            root_dir = Some(PathBuf::from(&args[i]));
        } else if let Some(v) = a.strip_prefix("--root=") {
            root_dir = Some(PathBuf::from(v));
        } else {
            pos.push(a.clone());
        }
        i += 1;
    }

    if pos.len() != 3 {
        return Err("usage: compile-iso [flags] <source> <policy> <out_dir>".to_owned());
    }
    let source = PathBuf::from(&pos[0]);
    let policy_path = PathBuf::from(&pos[1]);
    let out_dir = PathBuf::from(&pos[2]);
    let profile = parse_profile(profile_str.as_deref())?;

    let t_total = Instant::now();

    let t0 = Instant::now();
    let policy_text = fs::read_to_string(&policy_path)
        .map_err(|e| format!("read policy {}: {e}", policy_path.display()))?;
    let policy = Policy::from_json(&policy_text).map_err(|e| format!("policy: {e}"))?;
    let contract_opt = if let Some(cp) = &contract_path {
        let txt = fs::read_to_string(cp).map_err(|e| format!("read contract: {e}"))?;
        let c = Contract::from_boundary(Some(&txt))
            .map_err(|e| format!("contract parse error: {e:?}"))?;
        Some(c)
    } else {
        None
    };
    let linked = source_files::load(&source, root_dir.as_deref())
        .map_err(|e| format!("load source: {e}"))?;
    let load_parse_ms = elapsed_ms(t0);

    let t1 = Instant::now();
    let checked = match &contract_opt {
        Some(c) => linked
            .check_profile_with_contract(&policy, profile, ContractOptions::new(c))
            .map_err(|e| format!("check+contract: {}", e.diagnostic))?,
        None => linked
            .check_profile(&policy, profile)
            .map_err(|e| format!("check: {e}"))?,
    };
    let check_ms = elapsed_ms(t1);

    let mut options = if embed {
        WasmEmitOptions::embed()
    } else {
        WasmEmitOptions::default()
    };
    options.per_actor_isolation = per_actor_isolation;
    options.enable_ssr = enable_ssr;
    if no_minify {
        options.minify_js = false;
    }

    let t2 = Instant::now();
    let mut bundle =
        emit_bundle(&checked, Some(&policy), &options).map_err(|e| format!("emit: {e}"))?;
    let modules_json = serde_json::to_string_pretty(&linked.manifest).map_err(|e| e.to_string())?;
    bundle.manifest.artifacts.insert(
        "modules.json".to_owned(),
        wodget::wasm::ArtifactDigest {
            bytes: modules_json.len(),
            sha256: sha256_hex(modules_json.as_bytes()),
        },
    );
    bundle
        .extra_text_files
        .insert("modules.json".to_owned(), modules_json);
    bundle.manifest_json =
        serde_json::to_string_pretty(&bundle.manifest).map_err(|e| e.to_string())?;
    let emit_ms = elapsed_ms(t2);

    let t3 = Instant::now();
    if let Some(rdir) = &runtime_dir {
        bundle
            .attach_runtime_dir(rdir)
            .map_err(|e| format!("attach_runtime_dir: {e}"))?;
    }
    let attach_validate_ms = elapsed_ms(t3);

    // Validate mode strictly before reporting success.
    let actual_iso = bundle.manifest.runtime.actor_modules.is_some();
    if actual_iso != per_actor_isolation {
        return Err(format!(
            "mode mismatch: expected per_actor_isolation={per_actor_isolation}, got actor_modules.is_some()={actual_iso}"
        ));
    }

    let t4 = Instant::now();
    bundle
        .write_to(&out_dir)
        .map_err(|e| format!("write_to: {e}"))?;
    let write_ms = elapsed_ms(t4);
    let total_ms = elapsed_ms(t_total);

    let mut slice_count = 0usize;
    let mut slice_bytes_total = 0usize;
    for (k, v) in &bundle.binary_files {
        if k.starts_with("actor-") && k.ends_with(".wir") {
            slice_count += 1;
            slice_bytes_total += v.len();
        }
    }
    let relay_edge_count = bundle
        .manifest
        .relays
        .as_ref()
        .map(|r| r.flow_graph_relays.len())
        .unwrap_or(0);

    let res = CompilePhaseResult {
        revision: "d014ef1".to_owned(),
        target_profile: profile_name(profile).to_owned(),
        per_actor_isolation,
        embed,
        enable_ssr,
        flow_contract: contract_opt.is_some(),
        load_parse_ms,
        check_ms,
        emit_ms,
        attach_validate_ms,
        write_ms,
        total_ms,
        actor_count: bundle.manifest.actor_count,
        wir_bytes: bundle.app_wir.len(),
        slice_count,
        slice_bytes_total,
        has_aggregate_wir: !bundle.app_wir.is_empty(),
        relay_edge_count,
        needs_doc_engine: bundle.manifest.needs_doc_engine,
    };
    println!("{}", serde_json::to_string(&res).unwrap());
    Ok(())
}

fn synthetic_fixture_transport() -> ClosureSsrTransport {
    ClosureSsrTransport::new(|req| {
        let json_body = if req.path.contains("boot") {
            r#"{"theme":"dark","count":7}"#.to_owned()
        } else if req.path.contains("notes") {
            r#"{"items":["n1","n2"],"version":1}"#.to_owned()
        } else if req.path.contains("list_companies") {
            r#"{"items":[],"total":0,"offset":0,"limit":20}"#.to_owned()
        } else {
            r#"{"ok":true,"payload":"ok"}"#.to_owned()
        };
        SsrQueryOutcome::OkJson(json_body)
    })
}

fn cmd_ssr_bench(args: &[String]) -> Result<(), String> {
    if args.len() < 3 {
        return Err("usage: ssr-bench <bundle_dir> <iters> <warmup> [--prerender]".to_owned());
    }
    let bundle_dir = PathBuf::from(&args[0]);
    let iters: usize = args[1].parse().map_err(|e| format!("iters: {e}"))?;
    let warmup: usize = args[2].parse().map_err(|e| format!("warmup: {e}"))?;
    let prerender = args.iter().any(|a| a == "--prerender");

    let prepared =
        PreparedBundle::from_dir(&bundle_dir).map_err(|e| format!("load bundle: {e}"))?;
    let per_actor = prepared.bundle().manifest.runtime.actor_modules.is_some();
    let transport = Arc::new(synthetic_fixture_transport());

    let mut samples_ms = Vec::with_capacity(iters);
    let mut last_html_bytes = 0usize;
    let mut last_replay_entries = 0usize;
    let mut last_q_disp = 0usize;
    let mut last_q_comp = 0usize;

    for iter in 0..(warmup + iters) {
        let req = SsrRequest::new("/", "");
        let t0 = Instant::now();
        if prerender {
            let page =
                prerender_route(prepared.bundle(), &req).map_err(|e| format!("prerender: {e}"))?;
            let dt = elapsed_ms(t0);
            if iter >= warmup {
                samples_ms.push(dt);
            }
            last_html_bytes =
                page.root_html.len() + page.replay_json.as_deref().map_or(0, str::len);
        } else {
            let mut actor = InProcessActorEngine::new();
            let mut broker = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            let report = stream_page_prepared(
                &prepared,
                &req,
                &mut actor,
                &mut broker,
                transport.clone(),
                &mut out,
            )
            .map_err(|e| format!("stream_page_prepared: {e}"))?;
            let dt = elapsed_ms(t0);
            if iter >= warmup {
                samples_ms.push(dt);
            }
            last_html_bytes = out.len();
            last_replay_entries = report.replay_entries_emitted;
            last_q_disp = report.queries_dispatched;
            last_q_comp = report.queries_completed;
        }
    }

    let res = SsrBenchResult {
        mode: if prerender {
            "prerender".to_owned()
        } else {
            "stream".to_owned()
        },
        per_actor_isolation: per_actor,
        iters,
        warmup,
        samples_ms,
        html_bytes: last_html_bytes,
        replay_entries: last_replay_entries,
        queries_dispatched: last_q_disp,
        queries_completed: last_q_comp,
    };
    println!("{}", serde_json::to_string(&res).unwrap());
    Ok(())
}

fn build_fanout_source(readers: usize) -> (String, String) {
    let mut src = String::from(
        "app \"SSR Fanout Bench\" {\n  layout workspace;\n  record Empty {}\n  record Payload { blob: text; }\n  data shared { blob: text = \"init\"; }\n  capability set_blob writes shared.blob;\n  capability fetch_blob query(Empty) -> Payload;\n  actor writer {\n    uses fetch_blob, set_blob;\n    reads shared;\n    state last_blob: text = \"\";\n    resource p: Payload = fetch_blob(Empty {}) ready apply_blob;\n    action apply_blob(val: Payload) { set last_blob = val.blob; }\n    action publish_blob() { invoke set_blob(\"x\"); }\n    view { <div><span>{last_blob}</span></div> }\n  }\n",
    );
    let mut actors = serde_json::Map::new();
    actors.insert(
        "writer".to_owned(),
        serde_json::json!({ "reads": ["shared"], "uses": ["fetch_blob", "set_blob"] }),
    );
    for r in 0..readers {
        src.push_str(&format!(
            "  actor r{r} {{\n    reads shared;\n    view {{ <div><span>{{shared.blob}}</span></div> }}\n  }}\n"
        ));
        actors.insert(
            format!("r{r}"),
            serde_json::json!({ "reads": ["shared"], "uses": [] }),
        );
    }
    src.push_str("}\n");
    let policy = serde_json::json!({
        "schema_version": 3,
        "data": { "shared": { "fields": { "blob": "text" } } },
        "capabilities": { "set_blob": { "store": "shared", "field": "blob" } },
        "records": { "Empty": {}, "Payload": { "blob": "text" } },
        "providers": { "p_fetch": { "transport": "json", "path": "/api/blob" } },
        "operations": {
            "fetch_blob": {
                "kind": "query",
                "input": { "record": "Empty" },
                "output": { "record": "Payload" },
                "binding": "p_fetch"
            }
        },
        "actors": actors
    });
    (src, serde_json::to_string_pretty(&policy).unwrap())
}

fn cmd_ssr_fanout(args: &[String]) -> Result<(), String> {
    if args.len() < 4 {
        return Err(
            "usage: ssr-fanout <readers> <payload_bytes> <iters> <warmup> [--per-actor-isolation]"
                .to_owned(),
        );
    }
    let readers: usize = args[0].parse().map_err(|e| format!("readers: {e}"))?;
    let payload_bytes: usize = args[1].parse().map_err(|e| format!("payload_bytes: {e}"))?;
    let iters: usize = args[2].parse().map_err(|e| format!("iters: {e}"))?;
    let warmup: usize = args[3].parse().map_err(|e| format!("warmup: {e}"))?;
    let per_actor = args.iter().any(|a| a == "--per-actor-isolation");
    let profile_str = args
        .iter()
        .find_map(|a| a.strip_prefix("--target-profile="));
    let profile = parse_profile(profile_str)?;

    let (src, pol_str) = build_fanout_source(readers);
    let policy = Policy::from_json(&pol_str).map_err(|e| format!("policy: {e}"))?;
    let mut opts = WasmEmitOptions::default();
    opts.per_actor_isolation = per_actor;
    opts.enable_ssr = true;
    let mut bundle = wodget::wasm::compile_wasm(&src, &policy, profile, &opts)
        .map_err(|e| format!("compile: {e}"))?;
    let invoke_stmt = Stmt::Invoke {
        capability: "set_blob".to_owned(),
        store: "shared".to_owned(),
        field: "blob".to_owned(),
        argument: Expr::Field {
            base: Box::new(Expr::SrcResource {
                name: "p".to_owned(),
                member: "data".to_owned(),
            }),
            name: "blob".to_owned(),
        },
    };
    if per_actor {
        let raw = bundle
            .binary_files
            .get("actor-0.wir")
            .ok_or("missing actor-0.wir")?;
        let mut prog = decode_program(raw).map_err(|e| format!("decode actor-0.wir: {e}"))?;
        let act = prog.actors[0]
            .actions
            .iter_mut()
            .find(|a| a.name == "apply_blob")
            .ok_or("missing apply_blob")?;
        act.body = vec![invoke_stmt];
        let patched = encode_program(&prog);
        let new_sha = sha256_hex(&patched);
        let new_len = patched.len();
        bundle
            .binary_files
            .insert("actor-0.wir".to_owned(), patched);
        if let Some(a) = bundle.manifest.artifacts.get_mut("actor-0.wir") {
            a.sha256 = new_sha;
            a.bytes = new_len;
        }
        if let Some(mods) = bundle.manifest.runtime.actor_modules.as_mut() {
            for m in mods {
                if m.sha256.len() != 64 {
                    m.sha256 = "0".repeat(64);
                }
            }
        }
    } else {
        let mut prog =
            decode_program(&bundle.app_wir).map_err(|e| format!("decode app.wir: {e}"))?;
        let act = prog.actors[0]
            .actions
            .iter_mut()
            .find(|a| a.name == "apply_blob")
            .ok_or("missing apply_blob")?;
        act.body = vec![invoke_stmt];
        let patched = encode_program(&prog);
        let new_sha = sha256_hex(&patched);
        let new_len = patched.len();
        bundle.app_wir = patched;
        if let Some(a) = bundle.manifest.artifacts.get_mut("app.wir") {
            a.sha256 = new_sha;
            a.bytes = new_len;
        }
    }
    bundle.manifest_json =
        serde_json::to_string_pretty(&bundle.manifest).map_err(|e| e.to_string())?;
    let tmp = env::temp_dir().join(format!(
        "wodget-fanout-base-{}-{}-{}",
        readers,
        payload_bytes,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    bundle.write_to(&tmp).map_err(|e| format!("write: {e}"))?;
    let prepared = PreparedBundle::from_dir(&tmp).map_err(|e| format!("prepare: {e}"))?;
    let blob = "x".repeat(payload_bytes);
    let body = format!(r#"{{"blob":"{blob}"}}"#);
    let transport = Arc::new(ClosureSsrTransport::new(move |_req| {
        SsrQueryOutcome::OkJson(body.clone())
    }));

    let mut samples_ms = Vec::with_capacity(iters);
    let mut last_html = 0usize;
    let mut last_replay = 0usize;
    let mut last_q_disp = 0usize;
    let mut last_q_comp = 0usize;
    for iter in 0..(warmup + iters) {
        let req = SsrRequest::new("/", "");
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let t0 = Instant::now();
        let report = stream_page_prepared(
            &prepared,
            &req,
            &mut actor,
            &mut broker,
            transport.clone(),
            &mut out,
        )
        .map_err(|e| format!("stream: {e}"))?;
        let dt = elapsed_ms(t0);
        if iter >= warmup {
            samples_ms.push(dt);
        }
        last_html = out.len();
        last_replay = report.replay_entries_emitted;
        last_q_disp = report.queries_dispatched;
        last_q_comp = report.queries_completed;
    }
    let _ = fs::remove_dir_all(&tmp);
    let res = SsrBenchResult {
        mode: format!("fanout_r{readers}_b{payload_bytes}"),
        per_actor_isolation: per_actor,
        iters,
        warmup,
        samples_ms,
        html_bytes: last_html,
        replay_entries: last_replay,
        queries_dispatched: last_q_disp,
        queries_completed: last_q_comp,
    };
    println!("{}", serde_json::to_string(&res).unwrap());
    Ok(())
}

fn build_store_reader_program(unrelated_fields: usize, profile: Profile) -> Vec<u8> {
    let mut state_defs = vec![("v".to_owned(), "\"0\"".to_owned())];
    for u in 0..unrelated_fields {
        state_defs.push((
            format!("pad_{u}"),
            format!("\"unrelated_payload_segment_{u}_0123456789\""),
        ));
    }
    let mut src = String::from(
        "app \"Runtime Bench\" {\n  layout workspace;\n  data shared { f0: number = 0; f1: number = 0; f2: number = 0; f3: number = 0; f4: number = 0; }\n  actor reader {\n    reads shared;\n",
    );
    for (k, v) in &state_defs {
        src.push_str(&format!("    state {k}: text = {v};\n"));
    }
    src.push_str(
        "    view { <div><span>{shared.f0}</span><span>{shared.f1}</span></div> }\n  }\n}\n",
    );
    let policy = serde_json::json!({
        "schema_version": 3,
        "data": { "shared": { "fields": { "f0": "number", "f1": "number", "f2": "number", "f3": "number", "f4": "number" } } },
        "capabilities": {},
        "records": {},
        "providers": {},
        "operations": {},
        "actors": { "reader": { "reads": ["shared"], "uses": [] } }
    });
    let pol = Policy::from_json(&policy.to_string()).unwrap();
    let opts = WasmEmitOptions::default();
    let bundle = wodget::wasm::compile_wasm(&src, &pol, profile, &opts).unwrap();
    bundle.app_wir
}

fn parse_runtime_bench_profile(args: &[String]) -> Result<Profile, String> {
    let mut profile_str: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        if let Some(v) = args[i].strip_prefix("--target-profile=") {
            profile_str = Some(v);
        } else if args[i] == "--target-profile" && i + 1 < args.len() {
            i += 1;
            profile_str = Some(args[i].as_str());
        }
        i += 1;
    }
    parse_profile(profile_str)
}

fn cmd_runtime_bench(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err(
            "usage: runtime-bench <sustained-100k|single-field-unrelated|burst-tx> --target-profile=<web-legacy|web-uix-1>"
                .to_owned(),
        );
    }
    let scenario = args[0].as_str();
    let profile = parse_runtime_bench_profile(&args[1..])?;
    let target_profile = profile_name(profile).to_owned();
    match scenario {
        "sustained-100k" => {
            let wir = build_store_reader_program(0, profile);
            let mut rt = Runtime::new();
            load_runtime(&mut rt, &wir)?;

            let mut broker = Broker::new();
            let write_grant = StoreWriteGrant {
                writer_actor: 0,
                cap_id: 0,
                store_id: 0,
                field_id: 0,
            };
            let init_frame = encode_init_relays(&InitRelaysInput {
                actor_count: 2,
                max_relay_passes: 64,
                declared_writes: vec![write_grant],
                approved_writes: vec![write_grant],
                approved_reads: vec![StoreReadGrant {
                    reader_actor: 1,
                    store_id: 0,
                }],
                declared_invalidations: vec![],
                approved_invalidations: vec![],
                flow_graph_relays: vec![RelayEdge {
                    kind: RELAY_KIND_STORE,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 0,
                    sub_id: 0,
                }],
            });
            let rc_init = broker.init_relays_bytes(&init_frame);
            if rc_init != 1 {
                return Err(format!("broker init_relays rc={rc_init}"));
            }

            let total_ops = 100_000usize;
            let mut samples_us = Vec::with_capacity(1000);
            let t_all = Instant::now();
            for seq in 1..=total_ops {
                let sample_this = seq % 100 == 0;
                let t0 = if sample_this {
                    Some(Instant::now())
                } else {
                    None
                };
                let _ = broker.begin_relay_drain();
                let route_in = encode_route_store_write(&RouteStoreWriteInput {
                    write: write_grant,
                    declared_slot: 0,
                    approved_slot: 0,
                });
                let rc_b = broker.route_store_write_bytes(&route_in);
                if rc_b != 1 {
                    return Err(format!(
                        "broker route_store_write failed at seq {seq}: rc={rc_b}"
                    ));
                }
                let routed = decode_route_store_write_output(broker.output())
                    .map_err(|e| format!("decode route output: {e}"))?;
                let upd = encode_deliver_store_update(&StoreUpdateInput {
                    store: "shared".to_owned(),
                    field: "f0".to_owned(),
                    relay_seq: routed.relay_seq,
                    value_json: format!("{seq}"),
                });
                let len = rt
                    .set_input_bytes(&upd)
                    .map_err(|rc| format!("set_input_bytes rc={rc}"))?;
                let rc_r = rt.deliver_store_update_from_input(len);
                if rc_r < 0 {
                    return Err(format!(
                        "deliver_store_update failed at seq {seq}: rc={rc_r}"
                    ));
                }
                if let Some(st) = t0 {
                    samples_us.push(elapsed_us(st));
                }
            }
            let total_ms = elapsed_ms(t_all);
            let res = RuntimeBenchResult {
                scenario: "sustained-100k".to_owned(),
                target_profile,
                total_ms,
                ops: total_ops,
                samples_us,
                extra: serde_json::json!({ "ops_per_sec": (total_ops as f64) / (total_ms / 1000.0) }),
            };
            println!("{}", serde_json::to_string(&res).unwrap());
            Ok(())
        }
        "single-field-unrelated" => {
            let sizes = [0usize, 50, 200, 500];
            let mut by_size = BTreeMap::new();
            let mut all_samples = Vec::new();
            let t_all = Instant::now();
            for sz in sizes {
                let wir = build_store_reader_program(sz, profile);
                let mut rt = Runtime::new();
                load_runtime(&mut rt, &wir)?;
                let mut samples = Vec::with_capacity(1000);
                for seq in 1..=1000u32 {
                    let upd = encode_deliver_store_update_batch(&[StoreUpdateInput {
                        store: "shared".to_owned(),
                        field: "f0".to_owned(),
                        relay_seq: seq,
                        value_json: format!("{seq}"),
                    }]);
                    let t0 = Instant::now();
                    let (rc, _) = rt.deliver_store_update_batch(&upd);
                    let dt = elapsed_us(t0);
                    if rc < 0 {
                        return Err(format!("batch rc={rc} at sz={sz} seq={seq}"));
                    }
                    samples.push(dt);
                }
                if sz == 200 {
                    all_samples = samples.clone();
                }
                by_size.insert(format!("unrelated_{sz}"), samples);
            }
            let res = RuntimeBenchResult {
                scenario: "single-field-unrelated".to_owned(),
                target_profile,
                total_ms: elapsed_ms(t_all),
                ops: 4000,
                samples_us: all_samples,
                extra: serde_json::to_value(by_size).unwrap(),
            };
            println!("{}", serde_json::to_string(&res).unwrap());
            Ok(())
        }
        "burst-tx" => {
            let wir = build_store_reader_program(20, profile);
            let mut rt = Runtime::new();
            load_runtime(&mut rt, &wir)?;
            let mut samples_us = Vec::with_capacity(1000);
            let t_all = Instant::now();
            let mut seq = 1u32;
            let field_names = ["f0", "f1", "f2", "f3", "f4"];
            for _burst in 0..1000usize {
                let mut batch = Vec::with_capacity(5);
                for &fname in &field_names {
                    batch.push(StoreUpdateInput {
                        store: "shared".to_owned(),
                        field: fname.to_owned(),
                        relay_seq: seq,
                        value_json: format!("{seq}"),
                    });
                    seq += 1;
                }
                let encoded = encode_deliver_store_update_batch(&batch);
                let t0 = Instant::now();
                let (rc, _) = rt.deliver_store_update_batch(&encoded);
                let dt = elapsed_us(t0);
                if rc < 0 {
                    return Err(format!("burst-tx rc={rc}"));
                }
                samples_us.push(dt);
            }
            let res = RuntimeBenchResult {
                scenario: "burst-tx".to_owned(),
                target_profile,
                total_ms: elapsed_ms(t_all),
                ops: 5000,
                samples_us,
                extra: serde_json::json!({ "fields_per_tx": 5, "tx_count": 1000 }),
            };
            println!("{}", serde_json::to_string(&res).unwrap());
            Ok(())
        }
        other => Err(format!("unknown runtime-bench scenario: {other}")),
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: iso_runner_base <compile-iso|ssr-bench|ssr-fanout|runtime-bench> ...");
        std::process::exit(2);
    }
    let res = match args[0].as_str() {
        "compile-iso" => cmd_compile_iso(&args[1..]),
        "ssr-bench" => cmd_ssr_bench(&args[1..]),
        "ssr-fanout" => cmd_ssr_fanout(&args[1..]),
        "runtime-bench" => cmd_runtime_bench(&args[1..]),
        other => Err(format!("unknown subcommand: {other}")),
    };
    if let Err(e) = res {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
