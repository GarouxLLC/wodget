use super::*;
use actor_wasm_runtime::ir_bin::{EffectIntent, PatchOp::*, encode::encode_response_frame};
use fetch_broker_wasm::dom_broker::{DomSlotDecl, InitDomSlotsInput, encode_init_dom_slots};

// Staged adapters delegate decisions to the broker. Their source changes,
// while module paths and feature selection must stay identical.
fn checked_adapter_layout(bundle: &wodget::wasm::WasmBundle) -> BTreeMap<String, (String, String)> {
    use sha2::{Digest, Sha256};

    let mut layout = BTreeMap::new();
    for (name, pin) in &bundle.manifest.runtime.adapters {
        let path = pin.module.strip_prefix("./").unwrap();
        let bytes = bundle.extra_text_files[path].as_bytes();
        let artifact = &bundle.manifest.artifacts[path];
        assert_eq!(pin.bytes, bytes.len(), "{name}");
        assert_eq!(pin.sha256, format!("{:x}", Sha256::digest(bytes)), "{name}");
        assert_eq!(artifact.bytes, pin.bytes, "{name}");
        assert_eq!(artifact.sha256, pin.sha256, "{name}");
        layout.insert(name.clone(), (pin.module.clone(), pin.feature.clone()));
    }
    layout
}

pub(super) fn adapter_fixture(mut bundle: wodget::wasm::WasmBundle) -> wodget::wasm::WasmBundle {
    let before = checked_adapter_layout(&bundle);
    if bundle.manifest.dom_shell_features.has_hydration {
        bundle
            .attach_staged_ssr(&candidate_runtime(), true)
            .unwrap();
    } else {
        bundle
            .attach_staged_csr(&candidate_runtime(), true)
            .unwrap();
    }
    assert_eq!(before, checked_adapter_layout(&bundle));
    bundle
}

pub(super) fn candidate_runtime() -> RuntimeFixture {
    // Keep the actor fixed while comparing the two broker targets.
    let target = if env::var_os("WODGET_TEST_IMPORT_FREE_HOST").is_some() {
        "wasm32-unknown-unknown"
    } else {
        "wasm32-wasip1"
    };
    runtime_fixture(
        &repo_root()
            .join("crates/fetch-broker-wasm/target")
            .join(if env::var_os("WODGET_TEST_CORE_HOST").is_some() {
                "core"
            } else {
                "candidate"
            })
            .join(target)
            .join("release"),
    )
}

fn assert_event_wire(browser: &mut BrowserSession) {
    use actor_wasm_runtime::ir_bin::{decode_event_input, encode::encode_event_input};
    let bytes = browser
        .cdp
        .eval_promise(
            r#"(async()=>{
      const w=await import('/event-codec.mjs'), id=0x12345678;
      return [w.domNone(id,9), w.domInput(id,'é',true,null), w.domInput(id,'',false,-1),
        w.domKey(id,'k','K',2,true,false,'',1),
        w.domPointer(id,5,1,-1,-2,256,3),w.domToggle(id,true),
        w.domCancel(id,'x'),w.domJson(id,'{}')].map(b=>Array.from(b));
    })()"#,
        )
        .unwrap();
    // Literal little-endian vectors independent of both generated writers.
    let golden: &[&[u8]] = &[
        &[0, 9],
        &[1, 2, 0, 0, 0, 195, 169, 1, 0],
        &[1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 240, 191],
        &[
            2, 1, 0, 0, 0, 107, 1, 0, 0, 0, 75, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 240, 63,
        ],
        &[
            3, 5, 0, 0, 0, 0, 0, 0, 240, 63, 0, 0, 0, 0, 0, 0, 240, 191, 254, 255, 255, 255, 0, 1,
            0, 0, 3, 0, 0, 0,
        ],
        &[4, 1],
        &[5, 1, 0, 0, 0, 120],
        &[6, 2, 0, 0, 0, 123, 125],
    ];
    assert_eq!(bytes.as_array().unwrap().len(), golden.len());
    for (i, payload) in golden.iter().enumerate() {
        let mut wire = vec![0, 120, 86, 52, 18];
        wire.extend_from_slice(payload);
        assert_eq!(bytes[i], json!(wire), "DOM payload {i}");
        let event = decode_event_input(&wire).unwrap();
        assert_eq!(encode_event_input(&event), wire);
    }
}

#[test]
#[ignore = "compiled CSR forms, history and shortcuts in real Chromium"]
fn cdp_staged_live_events() {
    let (source, policy) = staged_listener_program();
    let mut bundle = compile_wasm(
        source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            minify_js: false,
            ..Default::default()
        },
    )
    .unwrap();
    bundle
        .attach_staged_csr(&candidate_runtime(), false)
        .unwrap();
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &bundle);
    // Test-only export of the writers in the actual unminified module.
    // The app itself imports the unmodified, pinned entry point.
    routes.insert("/event-codec.mjs".into(),("application/javascript".into(),
        format!("{}\nexport {{ domNone, domInput, domKey, domPointer, domToggle, domCancel, domJson }};\n",bundle.dom_shell_mjs).into_bytes()));
    routes.insert(
        "/events.html".into(),
        ("text/html".into(), b"<!doctype html><main></main>".to_vec()),
    );
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("events.html");
    assert_event_wire(&mut browser);
    let result=browser.cdp.eval_promise(r#"(async()=>{
      const {mount}=await import('/dom-shell.mjs');
      const root=document.querySelector('main');
      const app=await mount(root,{config:'/manifest.json'});
      const get=s=>root.querySelector('.'+s);
      const input=get('key-box'),button=get('act-btn');
      input.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
      input.value='ab';
      const before=app.getStats().frameApplyCount;
      input.dispatchEvent(new Event('input',{bubbles:true}));
      const held=app.getStats().frameApplyCount===before;
      input.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true}));
      input.dispatchEvent(new Event('input',{bubbles:true}));
      input.dispatchEvent(new KeyboardEvent('keydown',{key:'a',bubbles:true}));
      button.click();
      get('sub-btn').click();
      const shortcut=()=>document.dispatchEvent(new KeyboardEvent('keydown',{key:'k',ctrlKey:true,bubbles:true,cancelable:true}));
      const prevented=!shortcut();
      const link=get('nav-link');
      const nav=!link.dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true}));
      await Promise.resolve();
      const stats=app.getStats();
      const counts=['clicks','submits','keys','shortcuts'].map(k=>get('c-'+k).textContent);
      const data={counts,held,prevented,nav,path:location.pathname,value:input.value,
        faults:stats.isolatedActorFaults,commit:stats.frameApplyCount,terminal:stats.terminalEffectMappings};
      app.unmount();
      return {...data,removed:shortcut(),live:root.childNodes.length};
    })()"#).unwrap();
    println!("live events {result}");
    assert_eq!(result["counts"], json!(["1", "1", "1", "1"]));
    assert_eq!(result["value"], "ab");
    assert_eq!(result["path"], "/about");
    for key in ["held", "prevented", "nav", "removed"] {
        assert_eq!(result[key], true, "{key}");
    }
    for key in ["faults", "terminal", "live"] {
        assert_eq!(result[key], 0, "{key}");
    }
}

fn store_fixture(enable_ssr: bool) -> wodget::wasm::WasmBundle {
    let policy=WodgetPolicy::from_json(r#"{
      "schema_version":3,
      "data":{"shared":{"fields":{"count":"number","theme":"text"}}},
      "capabilities":{"set_theme":{"store":"shared","field":"theme"},"set_count":{"store":"shared","field":"count"}},
      "records":{},"providers":{},
      "actors":{"writer":{"reads":["shared"],"uses":["set_theme","set_count"]},
                "reader":{"reads":["shared"],"uses":[]},"second":{"reads":["shared"],"uses":[]}}
    }"#).unwrap();
    compile_wasm(r#"app "Store updates" {
      layout workspace {
        <main><actor-slot name="buttons" /><actor-slot name="first" /><actor-slot name="last" /></main>
      }
      data shared { count: number = 0; theme: text = "light"; }
      capability set_theme writes shared.theme;
      capability set_count writes shared.count;
      actor writer {
        uses set_theme, set_count;
        reads shared;
        action bump(){ invoke set_theme("dark"); invoke set_count(shared.count + 1); }
        view in buttons { <button on:click={bump()}>Bump</button> }
      }
      actor reader {
        reads shared;
        view in first { <span class="first">{shared.theme} {shared.count}</span> }
      }
      actor second {
        reads shared;
        view in last { <span class="last">{shared.count}</span> }
      }
    }"#,&policy,Profile::Legacy,&WasmEmitOptions{
      enable_ssr,per_actor_isolation:true,minify_js:false,..Default::default()
    }).unwrap()
}

#[test]
#[ignore = "staged store replay in real Chromium"]
fn cdp_staged_hydration_store_replay() {
    let mut bundle = store_fixture(true);
    bundle
        .attach_staged_ssr(&candidate_runtime(), false)
        .unwrap();
    let html = render_two_actor_ssr_html(&bundle);
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &bundle);
    routes.insert(
        "/fixture".into(),
        ("text/plain;charset=utf-8".into(), html.into_bytes()),
    );
    routes.insert("/ssr.html".into(), ("text/html".into(), Vec::new()));
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("ssr.html");
    let outcomes = browser
        .cdp
        .eval_promise(include_str!("store_replay.mjs"))
        .unwrap();
    assert_eq!(outcomes[0]["hydrated"], true, "{outcomes}");
    assert_eq!(outcomes[0]["confirmations"], 1);
    assert_eq!(outcomes[0]["text"], "light 0");
    assert_eq!(outcomes.as_array().unwrap().len(), 6);
    for (index, reason) in [
        "inconsistent tx_id within relay_batch 5",
        "inconsistent tx_id within relay_batch 5",
        "non-contiguous relay_batch 5",
        "non-contiguous relay_batch 5",
    ]
    .iter()
    .enumerate()
    {
        let bad = &outcomes[index + 2];
        assert_eq!(bad["confirmations"], 0, "{bad}");
        assert_eq!(bad["frames"], 0, "{bad}");
        assert!(
            bad["error"].as_str().is_some_and(|e| e.contains(reason)),
            "{bad}"
        );
    }
    assert_eq!(outcomes[1]["confirmations"], 0);
    assert!(
        outcomes[1]["error"]
            .as_str()
            .unwrap()
            .contains("SSR_REPLAY_DENIED"),
        "{outcomes}"
    );
}

#[test]
#[ignore = "real Chromium and local WHST runtimes"]
fn cdp_staged_store_transactions() {
    let mut bundle = store_fixture(false);
    bundle
        .attach_staged_csr(&candidate_runtime(), false)
        .unwrap();
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &bundle);
    routes.insert(
        "/store.html".into(),
        ("text/html".into(), b"<!doctype html><main></main>".to_vec()),
    );
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("store.html");
    let result=browser.cdp.eval_promise(r#"(async()=>{
      const {mount}=await import('/dom-shell.mjs');
      const root=document.querySelector('main'),trace=[], observed=[];
      const text=()=>root.querySelector('.first')?.textContent.replace(/\s/g,'');
      const app=await mount(root,{config:'/manifest.json',onFrameCommit:e=>{
        trace.push(e.actorIdx);
        if(e.actorIdx===1)observed.push(text());
      }});
      trace.length=observed.length=0;
      const button=root.querySelector('button');
      for(let i=0;i<40;i++)button.click();
      const stats=app.getStats();
      const summary={observed,trace,first:text(),last:root.querySelector('.last').textContent,
        faults:stats.isolatedActorFaults,writes:stats.relayStoreWrites,terminal:stats.terminalEffectMappings};
      app.unmount();
      return {...summary,live:root.childNodes.length};
    })()"#).unwrap();
    println!("store summary {result}");
    assert_eq!(result["writes"], 80);
    assert_eq!(result["trace"], json!([0, 1, 2].repeat(40)));
    assert_eq!(
        result["observed"],
        json!((1..=40).map(|n| format!("dark{n}")).collect::<Vec<_>>())
    );
    assert_eq!(result["last"], "40");
    for key in ["faults", "terminal", "live"] {
        assert_eq!(result[key], 0, "{key}");
    }
}

#[test]
#[ignore = "paired local Chromium wire mutation replies"]
fn cdp_staged_wire_receipts() {
    let policy = WodgetPolicy::from_json(
        r#"{
      "schema_version":3,"data":{},"capabilities":{},
      "scalars":{"Sequence":{"kind":"integer","bits":64,"signed":true}},
      "records":{"Edit":{"v":"number"},"Change":{"body":{"patch":{"record":"Edit"}}},
                 "Accepted":{"seq":{"record":"Sequence"}}},
      "unions":{"Receipt":{"Saved":{"record":"Accepted"},"Refused":null}},
      "providers":{"save_api":{"transport":"wire","path":"/api/edits","configuration":{
        "schema_version":2,"operation_id":"local.save","method":"PATCH","parameters":[],
        "body":{"field":"body","nonempty":true},"request_bytes":512,"response_bytes":512,
        "responses":[{"status":409,"variant":"Refused","body":"empty","effect":"not_applied"},
                     {"status":200,"variant":"Saved","body":"json","effect":"applied"}]}}},
      "operations":{"save_edit":{"kind":"mutation","input":{"record":"Change"},
                      "output":{"record":"Receipt"},"binding":"save_api"}},
      "actors":{"main":{"reads":[],"uses":["save_edit"]}}
    }"#,
    )
    .unwrap();
    for minify_js in [false, true] {
        let b = compile_wasm(
            r#"app "Receipts" {
          layout main;
          type Sequence = integer { bits: 64; signed: true; };
          record Edit { v: number; }
          record Change { body: patch<Edit>; }
          record Accepted { seq: Sequence; }
          union Receipt { Saved(Accepted); Refused; }
          capability save_edit mutation(Change) -> Receipt;
          actor main {
            uses save_edit;
            state result: text = "idle";
            action save() {
              await settled r = save_edit(Change { body: patch Edit { v: 1 } });
              match (r) {
                Returned(receipt) => {
                  match (receipt) {
                    Saved(item) => { set result = text(item.seq); }
                    Refused => { set result = "refused"; }
                  }
                }
                Failed(_) => { set result = "failed"; }
                Unknown(_) => { set result = "unknown"; }
                Cancelled => { set result = "cancelled"; }
              }
            }
            view { <button on:click={save()}>{result}</button> }
          }
        }"#,
            &policy,
            Profile::Legacy,
            &WasmEmitOptions {
                per_actor_isolation: true,
                enable_ssr: false,
                minify_js,
                ..Default::default()
            },
        )
        .unwrap();
        let (_server, mut browser, _) = paired_shells(b, minify_js);
        let observations = browser
            .cdp
            .eval_promise(include_str!("wire_receipts.mjs"))
            .unwrap();
        println!("wire receipts minified={minify_js} {observations}");
        for profile in 0..2 {
            assert_eq!(
                observations[profile],
                json!([
                    "9007199254740993",
                    "refused",
                    "failed",
                    "unknown",
                    "unknown",
                    "failed"
                ])
            );
        }
    }
}

#[test]
#[ignore = "real Chromium and synthetic provider replies"]
fn cdp_staged_transport() {
    let mut policy: serde_json::Value = serde_json::from_str(TWO_ACTOR_SSR_POLICY).unwrap();
    policy["actors"]["beta"]["uses"] = json!(["save_item"]);
    let policy = WodgetPolicy::from_json(&policy.to_string()).unwrap();
    let mut b = compile_wasm(
        include_str!("transport.wodget"),
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: true,
            enable_ssr: false,
            minify_js: false,
            ..Default::default()
        },
    )
    .unwrap();
    b.attach_staged_csr(&candidate_runtime(), false).unwrap();
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &b);
    routes.insert(
        "/transport.html".into(),
        ("text/html".into(), b"<!doctype html><main></main>".to_vec()),
    );
    let cap = read_prebuilt_wasm(
        "crates/gateway-capability-wasm",
        "wasm32-wasip1",
        "gateway_capability_wasm.wasm",
    );
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(&cap));
    routes.insert("/gateway.wasm".into(), ("application/wasm".into(), cap));
    routes.insert(
        "/gateway.digest".into(),
        ("text/plain".into(), digest.into_bytes()),
    );
    // Derive a chunk-only test module in memory. The compiled gateway
    // decoder and its plan are unchanged. Pin the fixture's own bytes.
    let mut chunk_only = routes["/gateway.wasm"].1.clone();
    let name = b"cap_on_response";
    let offsets: Vec<_> = chunk_only
        .windows(name.len())
        .enumerate()
        .filter_map(|(i, bytes)| (bytes == name).then_some(i))
        .collect();
    assert_eq!(offsets.len(), 1);
    chunk_only[offsets[0]] = b'_';
    let digest = format!("{:x}", Sha256::digest(&chunk_only));
    routes.insert(
        "/chunks.wasm".into(),
        ("application/wasm".into(), chunk_only),
    );
    routes.insert(
        "/chunks.digest".into(),
        ("text/plain".into(), digest.into_bytes()),
    );
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("transport.html");
    let outcome = browser
        .cdp
        .eval_promise(include_str!("transport.mjs"))
        .unwrap();
    println!("synthetic transport {outcome}");
    let expected = [
        ("ok", None),
        ("lost", Some("unknown_completion")),
        ("refused", Some("forbidden")),
        ("disposed", None),
        ("cap", None),
        ("cap-lost", Some("unknown_completion")),
        ("cap-header-throw", Some("unavailable")),
        ("neutral-ok", None),
        ("neutral-refused", Some("denied")),
        ("neutral-unknown", Some("unknown_completion")),
        ("neutral-mismatch", Some("unknown_completion")),
        ("cap-neutral-ok", None),
        ("cap-neutral-refused", Some("denied")),
        ("cap-neutral-mismatch", Some("unknown_completion")),
        ("cap-neutral-throw", Some("unknown_completion")),
        ("cap-neutral-wrong-code", Some("unknown_completion")),
        ("cap-neutral-thrown-code", Some("denied")),
        ("cap-neutral-suppressed", Some("unknown_completion")),
        ("cap-neutral-second-denied", Some("unknown_completion")),
        ("cap-local-denial", Some("denied")),
        ("direct-budget", Some("budget")),
        ("direct-neutral-invalid", Some("unknown_completion")),
        ("direct-neutral-negative-invalid", Some("protocol")),
        ("direct-load-unavailable", Some("unavailable")),
        ("wire-negative-invalid", Some("protocol")),
        ("wire-applied-invalid", Some("unknown_completion")),
        ("wire-missing", Some("unknown_completion")),
        ("direct-neutral-headers-refused", Some("unknown_completion")),
        ("direct-neutral-negative-mismatch", Some("protocol")),
        ("wasm-ok", None),
        ("wasm-budget", Some("budget")),
        ("wasm-lost", Some("unknown_completion")),
        ("wasm-refused", Some("forbidden")),
        ("wasm-unknown", Some("unknown_completion")),
        ("wasm-neutral-ok", None),
        ("wasm-neutral-mismatch", Some("unknown_completion")),
        ("wasm-neutral-refused", Some("forbidden")),
        ("wasm-neutral-wrong-refused", Some("unknown_completion")),
        ("wasm-neutral-headers-refused", Some("unknown_completion")),
        ("direct-cred-ok", None),
        ("wasm-cred-ok", None),
        ("cap-cred-ok", None),
        ("direct-cred-origin", Some("denied")),
        ("direct-cred-exact-ok", None),
        ("direct-cred-short", Some("budget")),
        ("direct-cred-base", Some("budget")),
        ("direct-cred-overflow", Some("budget")),
        ("wasm-cred-exact-ok", None),
        ("wasm-cred-short", Some("budget")),
        ("wasm-cred-base", Some("budget")),
        ("wasm-cred-overflow", Some("budget")),
        ("cap-cred-exact-ok", None),
        ("cap-cred-short", Some("budget")),
        ("cap-cred-base", Some("budget")),
        ("cap-cred-overflow", Some("budget")),
        ("direct-cred-digest", Some("denied")),
        ("cap-cred-override", Some("denied")),
        ("wasm-cred-missing", Some("auth_required")),
        ("direct-cred-duplicate", Some("denied")),
        ("direct-cred-invalid", Some("denied")),
        ("direct-cred-large", Some("budget")),
        ("cap-cred-accessor", Some("denied")),
        ("cap-cred-name", Some("denied")),
        ("direct-cred-late", None),
        ("direct-cred-declaration", Some("denied")),
        ("direct-cred-width", Some("denied")),
        ("direct-cred-rejected", Some("auth_required")),
        ("cap-duplicate-issue", Some("unknown_completion")),
        ("cap-buffer-parallel-ok", None),
        ("wasm-single-ok", None),
        ("wasm-single-neutral-ok", None),
        ("wasm-single-tail", None),
        ("wasm-single-empty", Some("unknown_completion")),
        ("wasm-single-two", Some("unknown_completion")),
        ("wasm-single-limit", Some("unknown_completion")),
        ("direct-buffer-ok", None),
        ("direct-buffer-bytes", Some("unknown_completion")),
        ("direct-buffer-staging", Some("unknown_completion")),
        ("direct-buffer-chunks", Some("unknown_completion")),
        ("wasm-buffer-ok", None),
        ("wasm-buffer-bytes", Some("unknown_completion")),
        ("wasm-buffer-staging", Some("unknown_completion")),
        ("wasm-buffer-chunks", Some("unknown_completion")),
        ("cap-buffer-ok", None),
        ("cap-buffer-bytes", Some("unknown_completion")),
        ("cap-buffer-staging", Some("unknown_completion")),
        ("cap-buffer-chunks", Some("unknown_completion")),
    ];
    let rows = outcome.as_array().unwrap();
    assert_eq!(rows.len(), expected.len());
    for (v, (mode, error)) in rows.iter().zip(expected) {
        assert_eq!(v["mode"], mode, "{v}");
        let errors = v["last"].as_array().unwrap();
        assert_eq!(errors.len(), usize::from(error.is_some()), "{v}");
        if let Some(code) = error {
            assert_eq!(errors[0]["code"], code, "{v}");
        }
        assert_eq!(v["active"], 0);
        assert_eq!(v["terminal"], 0);
        assert_eq!(v["faults"], 0);
        if mode.starts_with("wasm-single-") {
            assert_eq!(v["beforeEof"], "0", "{v}");
            let diagnostic = match mode {
                "wasm-single-empty" => Some("decoded 0 items"),
                "wasm-single-two" => Some("decoded 2 items"),
                "wasm-single-limit" => Some("STREAM_ITEMS_EXCEEDED"),
                _ => None,
            };
            if let Some(text) = diagnostic {
                assert!(errors[0]["message"].as_str().unwrap().contains(text), "{v}");
            }
        }
        let expected_deadlines = match mode {
            "disposed" | "direct-load-unavailable" => 1,
            "cap-neutral-second-denied" | "cap-duplicate-issue" | "cap-buffer-parallel-ok" => 3,
            _ => 2,
        };
        assert_eq!(v["armed"], expected_deadlines, "{v}");
        assert_eq!(v["timers"], 0, "{v}");
        assert_eq!(
            v["badHeaders"],
            usize::from(mode == "cap-header-throw"),
            "{v}"
        );
        if mode != "disposed" {
            assert_eq!(v["inFlight"], 0, "{v}");
        }
        let credentials = mode.contains("-cred-");
        assert_eq!(
            v["cancellations"],
            usize::from(mode.contains("-buffer-") && error.is_some()),
            "{v}"
        );
        let before_acquisition = matches!(
            mode,
            "direct-cred-origin"
                | "direct-cred-digest"
                | "cap-cred-override"
                | "direct-cred-declaration"
                | "direct-cred-width"
        );
        let budget_denied = mode.ends_with("-cred-base") || mode.ends_with("-cred-overflow");
        assert_eq!(
            v["acquired"],
            usize::from(credentials && !before_acquisition && !budget_denied),
            "{v}"
        );
        let approved = credentials && mode.ends_with("-ok");
        assert_eq!(v["attached"], usize::from(approved), "{v}");
        assert_eq!(
            v["checks"],
            usize::from(credentials && !before_acquisition) + usize::from(approved),
            "{v}"
        );
        let no_save = (credentials && !approved)
            || matches!(
                mode,
                "disposed"
                    | "direct-load-unavailable"
                    | "cap-header-throw"
                    | "cap-local-denial"
                    | "direct-budget"
                    | "wasm-budget"
            );
        assert!(v["error"].is_null(), "{v}");
        if mode == "cap-buffer-parallel-ok" {
            assert_eq!(v["dispatches"], 3, "{v}");
            assert_eq!(
                v["calls"],
                json!(["/api/load", "/api/save", "/api/save"]),
                "{v}"
            );
            assert_eq!(v["completed"], json!([2, 1]), "{v}");
            assert_eq!(v["clicks"], "1", "{v}");
            assert_eq!(v["other"], "done", "{v}");
            continue;
        } else if no_save {
            assert_eq!(v["dispatches"], 1, "{v}");
            assert_eq!(v["calls"], json!(["/api/load"]), "{v}");
        } else {
            assert_eq!(v["dispatches"], 2, "{v}");
            assert_eq!(v["calls"], json!(["/api/load", "/api/save"]), "{v}");
            if mode == "cap-duplicate-issue" {
                assert_eq!(v["completed"], json!([1]), "{v}");
                assert!(
                    errors[0]["message"]
                        .as_str()
                        .unwrap()
                        .contains("WASM_BROKER_DENIED"),
                    "{v}"
                );
            }
        }
        if !matches!(mode, "disposed" | "direct-cred-late") {
            assert_eq!(v["clicks"], if error.is_some() { "0" } else { "1" }, "{v}");
        }
    }
}

#[test]
#[ignore = "real Chromium, synthetic split NDJSON"]
fn cdp_staged_transport_stream() {
    let policy =
        WodgetPolicy::from_json(include_str!("../../../../examples/chat-policy.json")).unwrap();
    let mut b = compile_wasm(
        r#"app "Stream" {
          layout conversation;
          record Chunk { text: text; }
          capability respond stream(text) -> Chunk;
          actor conversation {
            uses respond;
            state answer: text = "";
            resource reply: Chunk = respond("local") ready receive;
            action receive(chunk: Chunk) { set answer = answer + chunk.text; }
            action stop() { cancel reply; }
            view { <p>{answer}</p><button on:click={stop()}>Stop</button> }
          }
        }"#,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: true,
            enable_ssr: false,
            minify_js: false,
            ..Default::default()
        },
    )
    .unwrap();
    b.attach_staged_csr(&candidate_runtime(), false).unwrap();
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &b);
    routes.insert(
        "/stream.html".into(),
        ("text/html".into(), b"<!doctype html><main></main>".to_vec()),
    );
    let cap = read_prebuilt_wasm(
        "crates/gateway-capability-wasm",
        "wasm32-wasip1",
        "gateway_capability_wasm.wasm",
    );
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(&cap));
    routes.insert("/gateway.wasm".into(), ("application/wasm".into(), cap));
    routes.insert(
        "/gateway.digest".into(),
        ("text/plain".into(), digest.into_bytes()),
    );
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("stream.html");
    let outcome = browser
        .cdp
        .eval_promise(include_str!("transport_stream.mjs"))
        .unwrap();
    println!("stream {outcome}");
    let rows = outcome.as_array().unwrap();
    let expected = [
        ("split", 2, None),
        ("bad", 0, Some("protocol")),
        ("cancel", 1, None),
        ("neutral", 2, None),
        ("rejected", 0, Some("protocol")),
        ("chunks", 0, Some("budget")),
        ("items", 1, Some("budget")),
        ("empty", 0, Some("budget")),
        ("staging", 0, Some("budget")),
        ("partial", 1, Some("budget")),
        ("slices", 2, None),
    ];
    assert_eq!(rows.len(), 2 * expected.len());
    for (i, v) in rows.iter().enumerate() {
        let (mode, items, code) = expected[i % expected.len()];
        let confined = i >= expected.len();
        assert_eq!(v["confined"], confined, "{v}");
        assert_eq!(v["mode"], mode, "{v}");
        assert_eq!(v["calls"], 1, "{v}");
        assert_eq!(v["items"], items, "{v}");
        if matches!(mode, "partial" | "staging") {
            assert_eq!(v["cancels"], 1, "{v}");
        }
        assert_eq!(v["active"], 0, "{v}");
        assert_eq!(v["terminal"], 0, "{v}");
        assert_eq!(v["faults"], 0, "{v}");
        assert_eq!(v["completed"], usize::from(confined && items == 2), "{v}");
        assert_eq!(v["received"], items == 2, "{v}");
        let errors = v["errors"].as_array().unwrap();
        assert_eq!(errors.len(), usize::from(code.is_some()), "{v}");
        if let Some(code) = code {
            assert_eq!(errors[0]["code"], code, "{v}");
        }
    }
}

#[test]
#[ignore = "isolated hydration and replay with a real Chromium DOM"]
fn cdp_staged_hydration() {
    let mut b = compile_two_actor_bundle();
    b.attach_staged_ssr(&candidate_runtime(), false).unwrap();
    for old in [
        "broker_adopt_subtree",
        "broker_init_dom_slots",
        "broker_wfrm_input_ptr",
        "broker_reset_actor_dom",
        "brokerResetActorDom",
        "decodeHydrateEffects(",
        "adoptSubtreeBeforeHydrateFrame(",
        "nodeChildren",
        "nodeParent",
        "shellEffectMeta",
        "allocShellEffectId(",
    ] {
        assert!(
            !b.dom_shell_mjs.contains(old),
            "obsolete staged reader or index {old}"
        );
    }
    let html = render_two_actor_ssr_html(&b);
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &b);
    routes.insert(
        "/fixture".into(),
        ("text/plain;charset=utf-8".into(), html.into_bytes()),
    );
    routes.insert(
        "/ssr.html".into(),
        ("text/html".into(), b"<!doctype html><main></main>".to_vec()),
    );
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("ssr.html");
    let outcome = browser
        .cdp
        .eval_promise(include_str!("hydration.mjs"))
        .unwrap();
    println!("staged SSR {outcome}");
    assert_eq!(outcome[0]["swaps"], serde_json::json!([]));
    assert_eq!(
        outcome[3]["swaps"],
        serde_json::json!([
            "ok", "denied", "denied", "ok", "mounted", "ok", "denied", "denied"
        ])
    );
    for i in [0, 3] {
        let v = &outcome[i];
        assert_eq!(v["calls"], 0);
        assert_eq!(v["same"], true);
        assert_eq!(v["early"], "0");
        assert_eq!(v["label"], "ssr-loaded");
        assert_eq!(v["beta"], "beta-ready");
        assert_eq!(v["clicks"], "1");
        assert_eq!(v["hydrated"], true);
        assert_eq!(v["fallback"], i == 3);
        assert_eq!(v["faults"], 0);
        assert_eq!(v["terminal"], 0);
    }
    for i in [0, 1] {
        assert_eq!(outcome[i]["inside"], "0");
        assert_eq!(outcome[i]["count"], 1);
        assert_eq!(outcome[i]["confirmed"], 1);
    }
    assert!(
        outcome[1]["error"]
            .as_str()
            .unwrap()
            .contains("not confirmed")
    );
    assert_eq!(outcome[2]["confirmed"], 0);
    assert!(outcome[2]["error"].as_str().unwrap().contains("MISMATCH"));
    assert_eq!(outcome[4]["hydrated"], true);
    assert!(
        outcome[7]["error"]
            .as_str()
            .unwrap()
            .contains("physical journal capacity")
    );
    for i in [5, 6, 7] {
        assert_eq!(outcome[i]["code"], "STRICT_HYDRATION_QUEUE_OVERFLOW");
        assert_eq!(outcome[i]["confirmed"], 1);
        assert!(
            outcome[i]["error"]
                .as_str()
                .unwrap()
                .contains("STRICT_HYDRATION_QUEUE_OVERFLOW")
        );
    }
}

#[test]
#[ignore = "nested focus, cancellation, stats and disposal at a real DOM write"]
fn cdp_staged_reentrant_write() {
    let policy=WodgetPolicy::from_json(r#"{"schema_version":3,"data":{},"capabilities":{},"records":{},"providers":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let mut b = compile_wasm(
        r#"app "Nested" {
      layout shell;
      actor main {
        state clicks: number = 0;
        state seen: number = 0;
        state draft: text = "";
        action bump() { set clicks = clicks + 1; }
        action observe() { set seen = seen + 1; }
        view {
          <section>
            <button on:click={bump()}>{clicks}</button>
            <input type="text" bind:value={draft} on:focus={observe()}>
            <span class="seen">{seen}</span>
          </section>
        }
      }
    }"#,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions::default(),
    )
    .unwrap();
    b.attach_staged_csr(&candidate_runtime(), true).unwrap();
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &b);
    routes.insert(
        "/nested.html".into(),
        ("text/html".into(), b"<!doctype html><main></main>".to_vec()),
    );
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("nested.html");
    browser
        .cdp
        .call(
            "Emulation.setFocusEmulationEnabled",
            json!({"enabled":true}),
        )
        .unwrap();
    let rows = browser
        .cdp
        .eval_promise(include_str!("reentrant_write.mjs"))
        .unwrap();
    println!("reentrant writes {rows}");
    for row in rows.as_array().unwrap() {
        assert_eq!(row["during"], 1, "{row}");
        assert_eq!(row["afterInput"], 1, "{row}");
        let count = match row["mode"].as_str().unwrap() {
            "limit" => 256,
            "overflow" => 257,
            "cancelable" | "captureError" | "recursiveCapture" => 2,
            _ => 1,
        };
        assert_eq!(row["focus"], count, "{row}");
        assert_eq!(row["seen"], "0", "{row}");
        assert_eq!(row["terminal"], 0, "{row}");
        assert_eq!(row["children"], 0, "{row}");
        if matches!(row["mode"].as_str(), Some("focus" | "remount" | "limit")) {
            assert_eq!(row["after"], count.to_string(), "{row}");
            assert_eq!(
                row["commits"],
                json!((1..=count + 2).collect::<Vec<_>>()),
                "{row}"
            );
            assert_eq!(row["faults"], 0, "{row}");
        } else {
            assert_eq!(row["commits"], json!([1]), "{row}");
            assert_eq!(row["frames"], 1, "{row}");
            if row["mode"] != "dispose" {
                assert_eq!(row["faults"], 1, "{row}");
            }
        }
    }
}

fn counter_bundle() -> wodget::wasm::WasmBundle {
    counter_source(true)
}

fn counter_source(minify_js: bool) -> wodget::wasm::WasmBundle {
    let policy = WodgetPolicy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"records":{},"providers":{},
            "actors":{"alpha":{"reads":[],"uses":[]},"beta":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    compile_wasm(
        r#"app "Counters" {
          layout shell;
          actor alpha {
            state clicks: number = 0;
            action bump() { set clicks = clicks + 1; }
            view { <button on:click={bump()}>{clicks}</button> }
          }
          actor beta {
            state clicks: number = 10;
            action bump() { set clicks = clicks + 1; }
            view { <button on:click={bump()}>{clicks}</button> }
          }
        }"#,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            minify_js,
            ..Default::default()
        },
    )
    .unwrap()
}

fn paired_counters() -> (StaticServer, BrowserSession, [usize; 2]) {
    paired_bundle(counter_bundle())
}

#[test]
#[ignore = "requires real Chromium and both pinned broker profiles"]
fn cdp_staged_host_registration() {
    for minify in [false, true] {
        let (_server, mut browser, _) = paired_shells(counter_source(minify), minify);
        let result = browser
            .cdp
            .eval_promise(include_str!("host_registration.mjs"))
            .unwrap();
        assert_eq!(result, json!({"rejected":6,"frames":2}));
    }
}

#[test]
#[ignore = "requires real Chromium and both pinned broker profiles"]
fn cdp_staged_publication_counters() {
    for minify in [false, true] {
        let (_server, mut browser, _) = paired_shells(counter_source(minify), minify);
        let pair = browser
            .cdp
            .eval_promise(include_str!("publication.mjs"))
            .unwrap();
        assert_eq!(pair[0]["hooks"].as_array().unwrap().len(), 6);
        assert_eq!(pair[0]["snapshots"].as_array().unwrap().len(), 6);
        assert_eq!(pair[0], pair[1], "minify={minify}");
    }
}

#[path = "applications.rs"]
mod applications;

#[path = "gates.rs"]
mod gates;
use gates::Gates;

#[path = "measure.rs"]
mod measure;

#[path = "site.rs"]
mod site;

#[path = "workloads.rs"]
mod workloads;

fn update_bundle(grid: bool, n: usize) -> wodget::wasm::WasmBundle {
    let policy=WodgetPolicy::from_json(r#"{"schema_version":3,"data":{},"capabilities":{},"records":{},"providers":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let src = if grid {
        workloads::gen_grid_app_source(10, n / 10)
    } else {
        workloads::gen_keyed_list_source(n)
    };
    compile_wasm(
        &src,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            minify_js: true,
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
#[ignore = "paired compiled list and grid workloads in Chromium"]
fn cdp_staged_large_updates() {
    let mut gates = Gates::default();
    for (kind, n) in [("grid", 1000), ("list", 100), ("list", 500), ("list", 2000)] {
        let grid = kind == "grid";
        let b = update_bundle(grid, n);
        let (_server, mut browser, _) = paired_bundle(b);
        let mut timings = [Vec::new(), Vec::new()];
        let mut pages = [0; 2];
        for i in 0..100 {
            for k in [i % 2, 1 - i % 2] {
                let row = browser
                    .cdp
                    .eval_promise(&format!("({LARGE})({k},{grid})"))
                    .unwrap();
                assert_eq!(row["length"], n, "{kind} {n} {row}");
                assert_eq!(
                    row["last"],
                    if grid { "10" } else { "k0" },
                    "{kind} {n} {row}"
                );
                assert_eq!(row["retained"], 0, "{row}");
                assert_eq!(row["children"], 0, "{row}");
                timings[k].extend(
                    row["samples"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_f64().unwrap()),
                );
                pages[k] = pages[k].max(row["memory"].as_u64().unwrap());
            }
        }
        for k in 0..2 {
            timings[k].sort_by(f64::total_cmp);
            let t = &timings[k];
            println!(
                "{kind} n={n} profile={k} ms={:.3}/{:.3}/{:.3} peak={}",
                t[499], t[949], t[989], pages[k]
            );
        }
        let name = format!("{kind} {n} ms");
        gates.interaction(&name, &timings);
        gates.memory(&name, pages);
    }
    gates.finish();
}

const LARGE: &str = include_str!("large.mjs");

fn scale_bundle(count: usize, dense: bool) -> wodget::wasm::WasmBundle {
    let mut policy = json!({"schema_version":3,"data":{},"capabilities":{},"records":{},"providers":{},"actors":{}});
    let mut source = String::from("app \"Scale\" { layout shell; ");
    if dense {
        policy["data"] = json!({"shared":{"fields":{"count":"number","theme":"text"}}});
        policy["capabilities"] = json!({"set_count":{"store":"shared","field":"count"},"set_theme":{"store":"shared","field":"theme"}});
        source.push_str(
            r#"data shared { count: number = 0; theme: text = "light"; }
          capability set_count writes shared.count; capability set_theme writes shared.theme;"#,
        );
    }
    for i in 0..count {
        let name = format!("unit{i:02}");
        policy["actors"][&name] = if dense {
            json!({"reads":["shared"],"uses":if i==0 {vec!["set_theme","set_count"]}else{vec![]}})
        } else {
            json!({"reads":[],"uses":[]})
        };
        source.push_str(&format!(" actor {name} {{ "));
        source.push_str(match (dense, i) {
            (true, 0) => {
                r#"uses set_count,set_theme; reads shared;
            action bump(){invoke set_theme("dark");invoke set_count(shared.count + 1);}
            view { <button on:click={bump()}>{shared.count}</button> }"#
            }
            (true, _) => r#"reads shared; view { <span>{shared.count}</span> }"#,
            _ => {
                r#"state clicks: number = 0;
            action bump(){set clicks = clicks + 1;}
            view { <button on:click={bump()}>{clicks}</button> }"#
            }
        });
        source.push('}');
    }
    source.push('}');
    compile_wasm(
        &source,
        &WodgetPolicy::from_json(&policy.to_string()).unwrap(),
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            minify_js: true,
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
#[ignore = "paired local actor and relay scaling in Chromium"]
fn cdp_staged_scale() {
    let mut gates = Gates::default();
    for (count, dense) in [(1, false), (8, false), (32, false), (64, false), (32, true)] {
        let (_server, mut browser, _) = paired_bundle(scale_bundle(count, dense));
        let mut mounts = [Vec::new(), Vec::new()];
        let mut clicks = [Vec::new(), Vec::new()];
        let mut peak = [0; 2];
        for i in 0..100 {
            for k in [i % 2, 1 - i % 2] {
                let row = browser
                    .cdp
                    .eval_promise(&format!("({SCALE})({k},{dense})"))
                    .unwrap();
                assert_eq!(row["count"], count, "{row}");
                assert_eq!(
                    row["last"],
                    if dense || count == 1 { "10" } else { "0" },
                    "{row}"
                );
                assert_eq!(
                    row["frames"],
                    if dense {
                        // The writer renders its update in the initiating frame.
                        count + 10 * count
                    } else {
                        count + 10
                    },
                    "{row}"
                );
                assert_eq!(row["live"], 0);
                assert_eq!(row["retained"], 0);
                mounts[k].push(row["mount"].as_f64().unwrap());
                clicks[k].extend(
                    row["clicks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|t| t.as_f64().unwrap()),
                );
                peak[k] = peak[k].max(row["memory"].as_u64().unwrap());
            }
        }
        for k in 0..2 {
            mounts[k].sort_by(f64::total_cmp);
            clicks[k].sort_by(f64::total_cmp);
            println!(
                "actors={count} dense={dense} profile={k} ms={:.3}/{:.3} us={:.1}/{:.1}/{:.1} peak={}",
                mounts[k][49],
                mounts[k][94],
                clicks[k][499],
                clicks[k][949],
                clicks[k][989],
                peak[k]
            );
        }
        let name = format!("{count} actors dense={dense}");
        gates.mount(&name, &mounts);
        gates.interaction(&name, &clicks);
        gates.memory(&name, peak);
    }
    gates.finish();
}

const SCALE: &str = include_str!("scale.mjs");

fn paired_bundle(b: wodget::wasm::WasmBundle) -> (StaticServer, BrowserSession, [usize; 2]) {
    paired_shells(b, true)
}

fn paired_shells(
    mut b: wodget::wasm::WasmBundle,
    minify: bool,
) -> (StaticServer, BrowserSession, [usize; 2]) {
    b.attach_runtime_dir(&stage_runtime_dir()).unwrap();
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &b);
    let broker = "fetch_broker_wasm.wasm";
    let old = routes.remove(&format!("/{broker}")).unwrap();
    routes.insert("/reference.wasm".to_owned(), old);
    routes.insert(
        "/reference.json".to_owned(),
        (
            "application/json".into(),
            b.manifest_json
                .replace(broker, "reference.wasm")
                .into_bytes(),
        ),
    );
    let js = routes.remove("/dom-shell.mjs").unwrap();
    let original_bytes = js.1.len();
    routes.insert("/reference.mjs".into(), js);
    b.attach_staged_csr(&candidate_runtime(), minify).unwrap();
    add_bundle_routes(&mut routes, &b);
    routes.insert(
        "/perf.html".into(),
        ("text/html".into(), b"<!doctype html><main></main>".to_vec()),
    );
    let server = StaticServer::start(routes);
    let browser = BrowserSession::measurement_page(&server, "perf.html");
    (server, browser, [original_bytes, b.dom_shell_mjs.len()])
}

// Use an independent, unminified mount so command names survive in CDP.
// Keep profiler overhead out of both sets of measured samples.
fn profile_clicks() {
    let (_server, mut browser, _) = paired_shells(counter_source(false), false);
    let cdp = &mut browser.cdp;
    cdp.call("Profiler.enable", json!({})).unwrap();
    cdp.call("Profiler.setSamplingInterval", json!({"interval":100}))
        .unwrap();
    for staged in [false, true] {
        cdp.eval_promise(&format!("({PROFILE_MOUNT})({staged})"))
            .unwrap();
        cdp.call("Profiler.start", json!({})).unwrap();
        let result = cdp
            .eval_promise("Promise.resolve(window.clickSample())")
            .unwrap();
        let profile = cdp.call("Profiler.stop", json!({})).unwrap();
        assert_eq!(result, "51000");
        let mut hits = BTreeMap::<String, u64>::new();
        for node in profile["profile"]["nodes"].as_array().unwrap() {
            let frame = &node["callFrame"];
            let name = if frame["url"].as_str().unwrap_or("").starts_with("wasm:") {
                "WASM"
            } else {
                frame["functionName"].as_str().unwrap_or("")
            };
            *hits.entry(name.to_owned()).or_default() += node["hitCount"].as_u64().unwrap_or(0);
        }
        let mut rows: Vec<_> = hits.into_iter().collect();
        rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        rows.truncate(25);
        println!("CPU sample staged={staged} {rows:?}");
    }
    cdp.call("Profiler.disable", json!({})).unwrap();
}

const PROFILE_MOUNT: &str = r#"async staged=>{
  const root=document.querySelector('main');
  const {mount}=await import(staged?'/dom-shell.mjs':'/reference.mjs');
  const app=await mount(root,{config:staged?'/manifest.json':'/reference.json'});
  const button=root.querySelector('button');
  for(let i=0;i<1000;i++)button.click();
  window.clickSample=()=>{
    for(let i=0;i<50000;i++)button.click();
    const count=button.textContent;
    app.unmount();
    delete window.clickSample;
    return count;
  };
}"#;

#[test]
#[ignore = "paired sustained Chromium run, 100000 clicks per profile"]
fn cdp_staged_sustained() {
    let mut gates = Gates::default();
    let (_server, mut browser, _) = paired_counters();
    let summaries=browser.cdp.eval_promise(r#"(async()=>{
      if(!crossOriginIsolated)throw Error('high-resolution timing unavailable');
      const mounts=[];
      for(const k of [0,1]){
        const root=document.createElement('main');
        document.body.append(root);
        const {mount}=await import(k?'/dom-shell.mjs':'/reference.mjs');
        const app=await mount(root,{config:k?'/manifest.json':'/reference.json'});
        const samples=new Float64Array(100000);
        const button=root.querySelector('button');
        mounts.push({app,root,button,samples,peak:0,actor:0});
      }
      for(let i=0;i<100;i++){
        for(const k of [i%2,1-i%2]){
          const row=mounts[k],{samples,button,app}=row;
          for(let j=0;j<1000;j++){
            const t=performance.now();
            button.click();
            samples[1000*i+j]=(performance.now()-t)*1000;
          }
          const stats=app.getStats();
          if(button.textContent!==String(1000*(i+1)) || stats.activeEffectMappings || stats.terminalEffectMappings ||
            stats.isolatedActorFaults || stats.dispatches || stats.frameApplyCount!==1000*(i+1)+2)
            throw Error(JSON.stringify(stats));
          row.peak=Math.max(row.peak,stats.brokerMemoryBytes);
          row.actor=Math.max(row.actor,stats.actorMemoryBytes);
        }
        if(i%5===0)await new Promise(resolve=>setTimeout(resolve,0));
      }
      return mounts.map(({app,root,button,samples,peak,actor})=>{
        const count=button.textContent;
        const s=app.getStats();
        app.unmount();
        samples.sort();
        return {count,live:root.childNodes.length,peak,actor,frames:s.frameApplyCount,
          median:samples[49999],p95:samples[94999],p99:samples[98999],
          mean:samples.reduce((acc,v)=>acc+v,0)/samples.length};
      });
    })()"#).unwrap();
    println!("100000 sustained clicks, reference then candidate {summaries}");
    for i in 0..2 {
        assert_eq!(summaries[i]["count"], "100000");
        assert_eq!(summaries[i]["live"], 0);
        assert_eq!(summaries[i]["frames"], 100002);
    }
    let values = |key: &str| [0usize, 1].map(|k| summaries[k][key].as_f64().unwrap());
    gates.tails("100000 sustained us", values("p95"), values("p99"));
    gates.memory(
        "100000 sustained",
        [0usize, 1].map(|k| {
            summaries[k]["actor"].as_u64().unwrap() + summaries[k]["peak"].as_u64().unwrap()
        }),
    );
    gates.finish();
    if std::env::var_os("WODGET_PROFILE_CLICKS").is_some() {
        profile_clicks();
    }
}

#[test]
#[ignore = "paired local Chromium measurements using release WASI runtimes"]
fn cdp_staged_measure_mounted() {
    let mut gates = Gates::default();
    let (_server, mut browser, bytes) = paired_counters();
    let (rows, clicks) = measure_counters(&mut browser, bytes, [0, 1]);
    gates.mount("two actors", &rows);
    gates.interaction("two actors us", &clicks);
    if env::var_os("WODGET_PROFILE_FRESH").is_some() {
        profile_fresh_clicks();
    }
    if env::var_os("WODGET_CALIBRATE_6C").is_some() {
        // Each alias has its own module state and JIT feedback. Measure
        // noise separately. No control result can clear a missed gate.
        for profile in [0, 1] {
            let (mounts, events) = measure_counters(&mut browser, bytes, [profile; 2]);
            let delta = |runs: &[Vec<f64>; 2], i: usize| (runs[1][i] / runs[0][i] - 1.0) * 100.0;
            println!(
                "6C calibration profile={profile} mount p95={:+.2}% click p95={:+.2}% p99={:+.2}%",
                delta(&mounts, 94),
                delta(&events, 949),
                delta(&events, 989)
            );
        }
    }
    gates.finish();
}

#[test]
#[ignore = "counter warm-up diagnostic in a separate local Chromium page"]
fn cdp_staged_click_batches() {
    let (_server, mut browser, _) = paired_counters();
    report_batches::<2>(&mut browser, "before");
    report_batches::<4>(&mut browser, "long");
    report_batches::<2>(&mut browser, "after");
}

fn report_batches<const N: usize>(browser: &mut BrowserSession, series: &str) {
    let script = include_str!("click_batches.mjs");
    measure_intervals::<N>(browser, series, script, false);
}

#[test]
#[ignore = "broker-only short traces on fresh mounts in a separate local Chromium page"]
fn cdp_staged_broker_batches() {
    let (_server, mut browser, _) = paired_counters();
    let script = include_str!("broker_replay_cost.mjs");
    measure_intervals::<1>(&mut browser, "before", script, true);
    measure_intervals::<3>(&mut browser, "long", script, true);
    measure_intervals::<1>(&mut browser, "after", script, true);
}

fn measure_intervals<const N: usize>(
    browser: &mut BrowserSession,
    series: &str,
    script: &str,
    replay: bool,
) {
    let mut captured = None;
    let long = N > 2;
    let label = if replay { "broker" } else { "counter" };
    let mut pairs = Vec::new();
    for i in 0..100 {
        let mut pair = [[0.0; N]; 2];
        for k in [i % 2, 1 - i % 2] {
            let row = browser
                .cdp
                .eval_promise(&format!("({script})({k},{long})"))
                .unwrap();
            let values = if replay {
                let frame = row["frame"].as_array().unwrap();
                assert_eq!(frame.len(), 50);
                assert_eq!(captured.get_or_insert_with(|| frame.clone()), frame);
                &row["times"]
            } else {
                &row
            };
            let values = values.as_array().unwrap();
            assert_eq!(values.len(), N);
            pair[k] = std::array::from_fn(|i| values[i].as_f64().unwrap());
        }
        pairs.push(pair);
    }
    for (i, turns) in ["1", "2-10", "11-100", "101-1000"]
        .into_iter()
        .skip(usize::from(replay))
        .take(N)
        .enumerate()
    {
        let median = |mut v: Vec<f64>| {
            v.sort_by(f64::total_cmp);
            (v[49] + v[50]) / 2.0
        };
        let [reference, staged] = [0, 1].map(|k| median(pairs.iter().map(|p| p[k][i]).collect()));
        let delta = median(pairs.iter().map(|p| p[1][i] - p[0][i]).collect());
        let slower = pairs.iter().filter(|p| p[1][i] > p[0][i]).count();
        println!(
            "{label} batch {series} {turns}, median us/turn {reference:.3} -> {staged:.3}, paired delta {delta:.3}, staged slower in {slower}/100"
        );
    }
}

#[test]
#[ignore = "broker-only counter replay in a dedicated local Chromium page"]
fn cdp_staged_broker_replay_cost() {
    let (_server, mut browser, _) = paired_counters();
    let result = browser
        .cdp
        .eval_promise(&format!("({})()", include_str!("broker_replay_cost.mjs")))
        .unwrap();
    let samples = |i: usize| {
        result["samples"][i]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect::<Vec<_>>()
    };
    let (reference, staged) = (samples(0), samples(1));
    let delta = reference.iter().zip(&staged).map(|(r, s)| s - r).collect();
    for (name, mut values) in [
        ("reference", reference),
        ("staged", staged),
        ("paired delta", delta),
    ] {
        assert_eq!(values.len(), 31);
        values.sort_by(f64::total_cmp);
        println!(
            "broker replay {name}, {} frame bytes, ns per operation median={:.2} p95={:.2}",
            result["bytes"], values[15], values[29]
        );
    }
}

#[test]
#[ignore = "diagnostic only, requires both runtime pairs and real Chromium"]
fn cdp_staged_boundary_cost() {
    let (_server, mut browser, _) = paired_counters();
    let results = browser
        .cdp
        .eval_promise(include_str!("boundary_cost.mjs"))
        .unwrap();
    for name in ["version", "outputLength", "effectCounts"] {
        let mut times: Vec<f64> = results[name]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        assert_eq!(times.len(), 31);
        times.sort_by(f64::total_cmp);
        println!(
            "broker control {name}, ns per operation median={:.2} p95={:.2}",
            times[15], times[29]
        );
    }
}

#[test]
#[ignore = "diagnostic only, requires both runtime pairs and real Chromium"]
fn cdp_staged_click_phases() {
    profile_fresh_clicks();
    let (_server, mut browser, _) = paired_bundle(update_bundle(false, 100));
    report_click_phases(&mut browser, "list100");
}

// Run after the acceptance samples in an independent page. Wrapping calls
// adds overhead, so the component timings are diagnostic only.
fn profile_fresh_clicks() {
    let (_server, mut browser, _) = paired_counters();
    report_click_phases(&mut browser, "counter");
}

fn report_click_phases(browser: &mut BrowserSession, workload: &str) {
    let script = include_str!("fresh_clicks.mjs");
    let data = browser
        .cdp
        .eval_promise(&format!("({script})({})", workload == "list100"))
        .unwrap();
    println!("click phases workload={workload}");
    for k in 0..2 {
        let events = data[k].as_array().unwrap();
        assert_eq!(events.len(), 1000);
        // Keep phases from the same click together. Sorting each phase
        // separately cannot tell us which work occurred in slow clicks.
        let mut ranked: Vec<_> = events.iter().enumerate().collect();
        ranked.sort_by(|(_, a), (_, b)| {
            a["total"]
                .as_f64()
                .unwrap()
                .total_cmp(&b["total"].as_f64().unwrap())
        });
        for (start, end) in [(0, 900), (900, 950), (950, 990), (990, 1000)] {
            let band = &ranked[start..end];
            let first = band.iter().filter(|(i, _)| i % 10 == 0).count();
            let mean = |key: &str| {
                band.iter()
                    .map(|(_, row)| row[key].as_f64().unwrap())
                    .sum::<f64>()
                    / band.len() as f64
            };
            let input = mean("before") + mean("handoff");
            let prepare = mean("prepareIO") + mean("validate");
            let finish = mean("finishIO") + mean("finish");
            // Immediate publication is included in its apply interval.
            let browser = mean("apply") + mean("publish");
            let actor = mean("actor");
            let total = mean("total");
            assert!((input + actor + prepare + browser + finish - total).abs() < 0.001);
            println!(
                "click band us profile={k} ranks={}-{end} first={first} input={input:.2} actor={actor:.2} prepare={prepare:.2} apply_publish={browser:.2} finish={finish:.2} total={total:.2}",
                start + 1
            );
        }
        for first in [true, false] {
            let group: Vec<_> = events
                .iter()
                .enumerate()
                .filter_map(|(i, e)| ((i % 10 == 0) == first).then_some(e))
                .collect();
            for label in [
                "before",
                "actor",
                "handoff",
                "prepareIO",
                "validate",
                "apply",
                "finishIO",
                "finish",
                "publish",
                "other",
                "total",
            ] {
                let mut samples: Vec<_> =
                    group.iter().map(|e| e[label].as_f64().unwrap()).collect();
                samples.sort_by(f64::total_cmp);
                println!(
                    "component us profile={k} first={first} {label} mean={:.2} p50={:.2} p95={:.2}",
                    samples.iter().sum::<f64>() / samples.len() as f64,
                    samples[samples.len() / 2 - 1],
                    samples[samples.len() * 95 / 100 - 1]
                );
            }
        }
    }
}

fn measure_counters(
    browser: &mut BrowserSession,
    bytes: [usize; 2],
    profiles: [usize; 2],
) -> ([Vec<f64>; 2], [Vec<f64>; 2]) {
    let mut rows = [Vec::new(), Vec::new()];
    let mut clicks = [Vec::new(), Vec::new()];
    for i in 0..100 {
        for k in [i % 2, 1 - i % 2] {
            let profile = profiles[k];
            let alias = if profiles[0] == profiles[1] {
                format!("?control={k}")
            } else {
                String::new()
            };
            let value = browser
                .cdp
                .eval_promise(&format!("({MEASURE})({profile},'{alias}')"))
                .unwrap();
            rows[k].push(value["ms"].as_f64().unwrap());
            assert_eq!(value["alpha"], "10", "{value}");
            assert_eq!(value["beta"], "10", "{value}");
            assert_eq!(value["frames"], 12);
            assert_eq!(value["terminal"], 0);
            assert_eq!(value["live"], 0);
            clicks[k].extend(
                value["clicks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap()),
            );
            if i == 0 {
                println!("first mount {k} {value}");
            }
        }
    }
    for k in 0..2 {
        let mut first = Vec::new();
        let mut rest = Vec::new();
        let (batches, trailing) = clicks[k].as_chunks::<10>();
        assert!(trailing.is_empty());
        for batch in batches {
            first.push(batch[0]);
            rest.extend_from_slice(&batch[1..]);
        }
        assert_eq!((first.len(), rest.len()), (100, 900));
        first.sort_by(f64::total_cmp);
        rest.sort_by(f64::total_cmp);
        println!(
            "profile {k} first click us p50={} p95={} later p50={} p95={}",
            first[49], first[94], rest[449], rest[854]
        );
        rows[k].sort_by(f64::total_cmp);
        clicks[k].sort_by(f64::total_cmp);
        println!(
            "profile {k} js={} mount ms p50={} p95={} click us p50={} p95={} p99={}",
            bytes[profiles[k]],
            rows[k][49],
            rows[k][94],
            clicks[k][499],
            clicks[k][949],
            clicks[k][989]
        );
    }
    (rows, clicks)
}

const MEASURE: &str = include_str!("measure.mjs");

fn check_staged_catalog(dir: &Path, bundle: &wodget::wasm::WasmBundle, minify: bool) {
    let mut catalog = wodget::wasm::RuntimeCatalog::builtin();
    for entry in [
        catalog.actor.as_mut().unwrap(),
        catalog.broker.as_mut().unwrap(),
    ] {
        let pin = &bundle.manifest.artifacts[&entry.filename];
        entry.bytes = pin.bytes;
        entry.sha256 = pin.sha256.clone();
    }
    catalog.broker.as_mut().unwrap().host_abi_version = Some(1);
    let policy = WodgetPolicy::from_json(TWO_ACTOR_SSR_POLICY).unwrap();
    let compile = |options: &WasmEmitOptions| {
        compile_wasm(TWO_ACTOR_SSR_SOURCE, &policy, Profile::Legacy, options)
    };
    let mut options = WasmEmitOptions {
        runtime_catalog: Some(catalog.clone()),
        minify_js: minify,
        ..Default::default()
    };
    for local in [false, true] {
        options.runtime_dir = local.then(|| dir.to_owned());
        let emitted = compile(&options).unwrap();
        assert_eq!(emitted.manifest.host_abi_version, Some(1));
        let shell = &emitted.manifest.artifacts["dom-shell.mjs"];
        assert_eq!(shell.bytes, emitted.dom_shell_mjs.len());
        assert_eq!(
            shell.sha256,
            format!(
                "{:x}",
                <sha2::Sha256 as sha2::Digest>::digest(emitted.dom_shell_mjs.as_bytes())
            )
        );
    }
    options.runtime_dir = None;
    options.per_actor_isolation = false;
    assert!(compile(&options).is_err());
    options.per_actor_isolation = true;
    catalog.broker.as_mut().unwrap().host_abi_version = Some(2);
    options.runtime_catalog = Some(catalog.clone());
    assert!(compile(&options).is_err());
    catalog.broker.as_mut().unwrap().host_abi_version = Some(1);
    catalog.actor.as_mut().unwrap().host_abi_version = Some(1);
    options.runtime_catalog = Some(catalog);
    assert!(compile(&options).is_err());
}

#[test]
#[ignore = "real Chromium and release candidate host WASM"]
fn cdp_staged_bundle() {
    let mut b = counter_bundle();
    let immediate = b.dom_shell_mjs.clone();
    let original = b.manifest_json.clone();
    let err = b
        .attach_staged_csr(&stage_runtime_dir(), false)
        .unwrap_err();
    assert!(err.to_string().contains("broker_host_abi_version"), "{err}");
    assert_eq!(original, b.manifest_json);
    let dir = candidate_runtime();
    // A cached parse of a staged-only module must not authorize an
    // immediate mount, either before or after staged attachment.
    assert!(b.attach_runtime_dir(&dir).is_err());
    assert_eq!(original, b.manifest_json);
    for minify in [false, true] {
        b.attach_staged_csr(&dir, minify).unwrap();
        assert_eq!(b.manifest.host_abi_version, Some(1));
        check_staged_catalog(&dir, &b, minify);
        let mut ordinary = counter_bundle();
        assert!(ordinary.attach_runtime_dir(&dir).is_err());
        let pinned = b.manifest_json.clone();
        assert!(b.attach_runtime_dir(&stage_runtime_dir()).is_err());
        assert_eq!(pinned, b.manifest_json);
        let mut routes = BTreeMap::new();
        add_bundle_routes(&mut routes, &b);
        routes.insert(
            "/immediate.mjs".into(),
            (
                "application/javascript".into(),
                immediate.as_bytes().to_vec(),
            ),
        );
        routes.insert(
            "/mount.html".into(),
            ("text/html".into(), b"<!doctype html><main></main>".to_vec()),
        );
        let server = StaticServer::start(routes);
        let mut browser = server.open_fixture("mount.html");
        let result=browser.cdp.eval_promise(r#"(async()=>{
          const root=document.querySelector('main'), commits=[];
          const ambient=[];
          for(const key of ['clearRelayState','inspectHydration','routeTable','syncExternalLink',
            'startTransport','historyWatchers','notifyHistoryWatchers','registerEarlyBrokerSwapAdmitter']){
            Object.defineProperty(window,key,{get(){ambient.push(key);return undefined;},configurable:true});
          }
          const {mount}=await import('/dom-shell.mjs');
          const legacy=await import('/immediate.mjs');
          const config=await (await fetch('/manifest.json')).json();
          for(const [load,version] of [[legacy.mount,1],[mount,undefined],[mount,2]]){
            const cfg={...config,host_abi_version:version};
            if(version===undefined)delete cfg.host_abi_version;
            let mismatch=false;
            try{await load(root,{config:cfg,assetBase:location.origin+'/',onFrameCommit:r=>commits.push(r)});}
            catch(err){mismatch=String(err).includes('HOST_ABI_MISMATCH');}
            if(!mismatch||commits.length||root.childNodes.length)throw Error('host protocol downgrade');
          }
          for(const isolation of [undefined,null,'shared','not_applicable']){
            const cfg={...config,actor_isolation:isolation};
            if(isolation===undefined)delete cfg.actor_isolation;
            let rejected=false;
            try{await mount(root,{config:cfg,assetBase:location.origin+'/',onFrameCommit:r=>commits.push(r)});}
            catch(err){rejected=err.code==='ACTOR_ISOLATION_MISMATCH';}
            if(!rejected||commits.length||root.childNodes.length)throw Error('host isolation downgrade');
          }
          const isolationCode='ACTOR_ISOLATION_MISMATCH', actorCode='ACTOR_MODULE_DIGEST_MISMATCH';
          const emptyModule=await WebAssembly.compile(new Uint8Array([0,97,115,109,1,0,0,0]));
          const noIO=[
            ['INVALID_ACTOR_MODULES',c=>delete c.runtime.actor_modules[1]],
            ['INVALID_ACTOR_MODULES',c=>c.runtime.actor_modules.reverse()],
            [isolationCode,c=>c.runtime.wir='./app.wir'],
            [isolationCode,()=>{}, {wir:new Uint8Array()}],
            [actorCode,()=>{}, {actorWasm:emptyModule}],
            ['BROKER_MODULE_DIGEST_MISMATCH',()=>{}, {brokerWasm:emptyModule}],
            ['BROKER_MODULE_DIGEST_MISMATCH',c=>c.artifacts={}],
            [actorCode,()=>{}, {actorWasm:config.runtime.broker_wasm}],
            [actorCode,()=>{}, {brokerWasm:'./moved.wasm',actorWasm:config.runtime.broker_wasm}],
            [actorCode,c=>c.runtime.actor_modules[1].sha256='a'.repeat(64)],
          ];
          for(const [code,change,extra] of noIO){
            const cfg=structuredClone(config);
            change(cfg);
            let error=null, reads=0;
            try{
              await mount(root,{config:cfg,assetBase:location.origin+'/',...extra,
                transport:{fetch(){reads++;throw Error('premature loader IO');}},
                onFrameCommit:r=>commits.push(r)});
            }catch(err){error=err;}
            if(error?.code!==code||reads||commits.length||root.childNodes.length)
              throw Error('loader preflight expected '+code+' got '+error+' reads='+reads);
          }
          const modules=config.runtime.actor_modules;
          const runtime=await (await fetch(modules[0].wasm)).arrayBuffer();
          const inline={};
          for(const m of modules)if(m.needs_wir)
            inline[m.actor_name]=new Uint8Array(await (await fetch(m.wir)).arrayBuffer());
          const broker=await (await fetch(config.runtime.broker_wasm)).arrayBuffer();
          const starting=mount(root,{config,assetBase:location.origin+'/',brokerWasm:broker,
            actorWasm:{0:runtime,1:modules[1].wasm},actorWir:inline});
          new Uint8Array(runtime).fill(0);
          new Uint8Array(broker).fill(0);
          const overrides=await starting;
          const [first,second]=root.querySelectorAll('button');
          second.click();
          if(first.textContent!=='0'||second.textContent!=='11')throw Error('misbound override');
          overrides.unmount();
          if(root.childNodes.length)throw Error('override retained children');
          const rich={...config,dom_shell_features:{...config.dom_shell_features,has_canvas:true}};
          let refused=false;
          try{await mount(root,{config:rich,assetBase:location.origin+'/'});}
          catch(err){refused=String(err).includes('ADAPTER_UNDECLARED');}
          if(!refused || root.childNodes.length)throw Error('mismatched loader accepted');
          const app=await mount(root,{config:'/manifest.json',onFrameCommit:r=>commits.push(r)});
          const [a,b]=root.querySelectorAll('button');
          if(!a || !b) throw Error(JSON.stringify(app.getStats()));
          for(let i=0;i<100;i++)a.click();
          b.click();
          const stats=app.getStats(), values=[a.textContent,b.textContent];
          app.unmount();
          a.click();
          for(const move of ['none','text','root']){
            const displaced=move!=='none';
            const trial=await mount(root,{config:'/manifest.json'});
            const [alpha,beta]=root.querySelectorAll('button');
            const text=alpha.firstChild;
            const alphaRoot=alpha.closest('[data-actor-root]'),target=beta.parentNode;
            if(move==='text')target.appendChild(text);
            else Object.defineProperty(text,'nodeValue',{set(){
              if(move==='root')target.appendChild(alphaRoot);
              throw Error('synthetic failed write');
            }});
            alpha.click();
            beta.click();
            const after=trial.getStats();
            const faults=displaced?2:1;
            if(after.isolatedActorFaults!==faults || after.frameApplyCount!==(displaced?2:3) ||
               beta.textContent!==(displaced?'10':'11') || after.terminalEffectMappings ||
               (move==='text' && text.parentNode!==target) ||
               (move==='root' && alphaRoot.parentNode!==target))
              throw Error('quarantine '+move+' '+JSON.stringify(after));
            trial.unmount();
            if(root.childNodes.length)throw Error('quarantine retained host children');
          }
          if(ambient.length)throw Error('ambient feature lookup '+ambient.join(','));
          return {values,commits:commits.length,frames:stats.frameApplyCount,validated:stats.wfrmValidatedFrames,
            rejected:stats.wfrmRejectedFrames,remaining:root.querySelectorAll('button').length};
        })()"#).unwrap();
        println!(
            "WHST mount minify={minify} JS={} {result}",
            b.dom_shell_mjs.len()
        );
        assert_eq!(result["values"], json!(["100", "11"]));
        assert_eq!(result["commits"], 103);
        assert_eq!(result["frames"], result["commits"]);
        assert_eq!(result["validated"], result["frames"]);
        assert_eq!(result["rejected"], 0);
        assert_eq!(result["remaining"], 0);
    }
}

#[test]
#[ignore = "real Chromium and release candidate host WASM"]
fn cdp_staged_click_and_failed_insert() {
    let module=fs::read(repo_root().join("crates/fetch-broker-wasm/target/candidate/wasm32-unknown-unknown/release/fetch_broker_wasm.wasm")).expect("build candidate-host in target/candidate");
    let slots = encode_init_dom_slots(&InitDomSlotsInput {
        actor_count: 1,
        slots: vec![DomSlotDecl {
            slot_id: 1,
            actor_idx: 0,
            parent_slot: None,
            slot_name: "a0".into(),
        }],
        nested_pairs: vec![],
    });
    let insert = |parent_id, child_id, before_id| InsertChild {
        parent_id,
        child_id,
        before_id,
    };
    let mount = encode_response_frame(
        &[
            MountRoot {
                root_id: 1,
                actor_idx: 0,
                actor_name: "A".into(),
            },
            CreateElement {
                node_id: 7,
                tag: "button".into(),
                is_svg: false,
            },
            CreateText {
                node_id: 8,
                text: "before".into(),
            },
            SetEventListener {
                node_id: 7,
                event_name: "click".into(),
                listener_id: 17,
                policy_flags: 0,
            },
            insert(7, 8, 0),
            insert(1, 7, 0),
        ],
        &[],
        Default::default(),
    );
    let click = encode_response_frame(
        &[
            SetText {
                node_id: 8,
                text: "after".into(),
            },
            CreateText {
                node_id: 9,
                text: "new ".into(),
            },
            insert(7, 9, 8),
        ],
        &[EffectIntent::Timer {
            effect_id: 42,
            delay_ms: 10,
        }],
        Default::default(),
    );
    let update = encode_response_frame(
        &[SetText {
            node_id: 8,
            text: "again".into(),
        }],
        &[],
        Default::default(),
    );
    let remove = encode_response_frame(&[RemoveNode { node_id: 7 }], &[], Default::default());
    let long_text = encode_response_frame(
        &[SetText {
            node_id: 8,
            text: "é".repeat(131072),
        }],
        &[],
        Default::default(),
    );
    let frames = json!([slots, mount, click, update, remove]);
    let bridge = wodget::wasm::dom_shell::host::emit();
    let body = format!(
        include_str!("frame_fixture.html"),
        bridge = bridge,
        frames = frames,
        experiment = include_str!("frame_fixture.mjs"),
    );
    let server = StaticServer::start(BTreeMap::from([
        (
            "/long.frame".to_owned(),
            ("application/octet-stream".to_owned(), long_text),
        ),
        (
            "/host.html".to_owned(),
            ("text/html; charset=utf-8".to_owned(), body.into_bytes()),
        ),
        (
            "/broker.wasm".to_owned(),
            ("application/wasm".to_owned(), module),
        ),
    ]));
    let mut browser = server.open_fixture("host.html");
    for _ in 0..200 {
        if let Ok(v) = browser
            .cdp
            .eval_promise("Promise.resolve(typeof window.runHost)")
            && v.as_str() == Some("function")
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let result = browser
        .cdp
        .eval_promise("window.runHost()")
        .expect("run staged DOM fixture");
    println!("staged CSR {result}");
    assert_eq!(result["ok"]["text"], "new after");
    // Record the issued handle. The actor's timer ID 42 stays in Rust.
    assert_eq!(result["ok"]["timers"], json!([[1, 10]]));
    assert_eq!(result["ok"]["calls"], 4);
    assert_eq!(result["ok"]["textChars"], 131072);
    assert!(result["ok"]["textCopyBytes"].as_u64().unwrap() < 263000);
    assert_eq!(result["failed"]["timers"], json!([]));
    assert_eq!(result["failed"]["text"], "");
    assert_eq!(result["failed"]["calls"], 4);
    for key in ["ok", "failed"] {
        assert_eq!(result[key]["events"], 1);
        assert_eq!(result[key]["live"], 0);
    }
}

// Run the same one-actor program through the default and staged paths.
// Synthetic input and a recording sink keep both mounts free of external IO.
#[test]
#[ignore = "real Chromium and release candidate host WASM"]
fn cdp_staged_compiled_counter() {
    use actor_wasm_runtime::ir_bin::{EventInput, EventPayload, encode::encode_event_input};
    let policy = WodgetPolicy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"records":{},"providers":{},
            "actors":{"counter":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let mut bundle = compile_wasm(
        r#"app "Counter" {
      layout shell;
      actor counter {
        state clicks: number = 0;
        action bump() { set clicks = clicks + 1; }
        view { <button on:click={bump()}>{clicks}</button> }
      }
    }"#,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: false,
            per_actor_isolation: true,
            minify_js: false,
            ..Default::default()
        },
    )
    .unwrap();
    bundle.attach_runtime_dir(&stage_runtime_dir()).unwrap();
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &bundle);
    let wir = routes
        .iter()
        .find(|(path, _)| path.ends_with(".wir"))
        .expect("isolated actor program")
        .1
        .clone();
    routes.insert("/counter.wir".into(), wir);
    let wasm = read_prebuilt_wasm(
        "crates/actor-wasm-runtime",
        "wasm32-wasip1",
        "actor_wasm_runtime.wasm",
    );
    // Let the fixture instantiate exactly the same actor bytes with the
    // reference loader's WASI bindings. Only this local test route exports it.
    routes
        .get_mut("/dom-shell.mjs")
        .unwrap()
        .1
        .extend_from_slice(b"\nexport { makeWasiImports };\n");
    routes.insert("/counter.wasm".into(), ("application/wasm".into(), wasm));
    let broker=fs::read(repo_root().join("crates/fetch-broker-wasm/target/candidate/wasm32-unknown-unknown/release/fetch_broker_wasm.wasm")).unwrap();
    routes.insert(
        "/candidate.wasm".into(),
        ("application/wasm".into(), broker),
    );
    let slots = encode_init_dom_slots(&InitDomSlotsInput {
        actor_count: 1,
        slots: vec![DomSlotDecl {
            slot_id: 1,
            actor_idx: 0,
            parent_slot: None,
            slot_name: "a0".into(),
        }],
        nested_pairs: vec![],
    });
    let event = encode_event_input(&EventInput::DomEvent {
        listener_id: 0,
        payload: EventPayload::Pointer {
            mods: 0,
            x: 0.,
            y: 0.,
            button: 0,
            buttons: 0,
            pointer_id: -1,
        },
    });
    let fixture = json!([slots, event]);
    let bridge = wodget::wasm::dom_shell::host::emit();
    let body = format!(
        "<!doctype html><meta charset=utf-8><main></main><aside></aside><script type=module>{bridge}\nconst inputs={fixture}.map(a=>new Uint8Array(a));\n{COUNTER}</script>"
    );
    routes.insert(
        "/counter.html".into(),
        ("text/html; charset=utf-8".into(), body.into_bytes()),
    );
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("counter.html");
    for _ in 0..200 {
        if let Ok(v) = browser
            .cdp
            .eval_promise("Promise.resolve(typeof window.runCounter)")
            && v.as_str() == Some("function")
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let result = browser
        .cdp
        .eval_promise("window.runCounter()")
        .expect("run real actor counter");
    println!("compiled CSR {result}");
    assert_eq!(result["reference"], "1100");
    assert_eq!(result["candidate"], result["reference"]);
    assert_eq!(result["calls"], 2203);
    assert_eq!(result["live"], 0);
}

const COUNTER: &str = r#"
window.runCounter=async function(){
  const [slots,input]=inputs;
  const load=async url=>(await WebAssembly.instantiateStreaming(fetch(url),{})).instance.exports;
  const [ex,actorModule,program,reference]=await Promise.all([
    load('/candidate.wasm'),WebAssembly.compileStreaming(fetch('/counter.wasm')),
    fetch('/counter.wir').then(r=>r.arrayBuffer()).then(b=>new Uint8Array(b)),
    import('/dom-shell.mjs')]);
  let actor;
  actor=(await WebAssembly.instantiate(actorModule,reference.makeWasiImports(()=>actor.memory))).exports;
  const root=document.querySelector('main'), old=document.querySelector('aside');
  const app=await reference.mount(old,{config:'/manifest.json'});
  function write(src){
    const p=actor.actor_input_ptr(src.length)>>>0;
    guard(p!==0);
    new Uint8Array(actor.memory.buffer,p,src.length).set(src);
    return src.length;
  }
  function output(){
    const p=actor.actor_output_ptr()>>>0,n=actor.actor_output_len()>>>0;
    return new Uint8Array(actor.memory.buffer,p,n).slice();
  }
  guard(actor.actor_load_program(write(program))===1);
  guard(actor.actor_bind_isolated_actor(0,write(new TextEncoder().encode('counter')))===0);
  let failures=0;
  const host=createFixtureHost(ex,root,slots,(lid,flags,e)=>{
    try{
      new DataView(input.buffer).setUint32(1,lid,true);
      const rc=actor.actor_dispatch_event(write(input));
      guard(rc>=0);
      if(rc&1)e.preventDefault();
      if(rc&2)e.stopPropagation();
      guard(host.run(output()));
    }catch(err){failures++;console.error(err);}
  },()=>{throw Error('unexpected timer');});
  guard(actor.actor_mount()>=0);
  if(!host.run(output()))throw Error('fixture mask rejected during mount');
  const before=old.querySelector('button'),after=root.querySelector('button');
  const measure=(node,count)=>{
    const t=performance.now();
    for(let i=0;i<count;i++)node.click();
    return (performance.now()-t)*1000/count;
  };
  measure(before,100);measure(after,100);
  const paired=[];
  for(let i=0;i<40;i++){
    paired.push(i%2?[measure(after,25),measure(before,25)].reverse():[measure(before,25),measure(after,25)]);
    if(failures || before.textContent!==after.textContent)throw Error('counter mismatch '+before.textContent+' vs '+after.textContent+' failures '+failures);
  }
  const quantiles=[0,1].map(k=>paired.map(v=>v[k]).sort((a,b)=>a-b));
  const summary={reference:before.textContent,candidate:after.textContent,...host.metrics,
    medians:quantiles.map(v=>v[19]),batchP95:quantiles.map(v=>v[37])};
  host.close();
  app.unmount();
  return {...summary,live:root.childNodes.length};
};
"#;
