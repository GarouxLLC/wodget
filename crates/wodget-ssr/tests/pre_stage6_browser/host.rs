use super::*;
use actor_wasm_runtime::ir_bin::{EffectIntent, PatchOp::*, encode::encode_response_frame};
use fetch_broker_wasm::dom_broker::{DomSlotDecl, InitDomSlotsInput, encode_init_dom_slots};

pub(super) fn adapter_fixture(mut bundle: wodget::wasm::WasmBundle) -> wodget::wasm::WasmBundle {
    let before = bundle.manifest.runtime.adapters.clone();
    if bundle.manifest.dom_shell_features.has_hydration {
        bundle
            .attach_staged_ssr(&candidate_runtime(), true)
            .unwrap();
    } else {
        bundle
            .attach_staged_csr(&candidate_runtime(), true)
            .unwrap();
    }
    assert_eq!(
        serde_json::to_value(before).unwrap(),
        serde_json::to_value(&bundle.manifest.runtime.adapters).unwrap()
    );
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
            .join("crates/fetch-broker-wasm/target/candidate")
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
#[ignore = "real Chromium and synthetic provider replies"]
fn cdp_staged_transport() {
    let policy = WodgetPolicy::from_json(TWO_ACTOR_SSR_POLICY).unwrap();
    let source = TWO_ACTOR_SSR_SOURCE
        .replace(
            "action bump() {",
            r#"action save() {
      let res = await save_item(MutReq { v: "local" });
      if (res.ok) { set clicks = clicks + 1; }
    }
    action bump() {"#,
        )
        .replace(
            "<span class=\"alpha-clicks\">",
            r#"<button class="save" on:click={save()}>Save</button>
    <span class="alpha-clicks">"#,
        );
    let mut b = compile_wasm(
        &source,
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
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("transport.html");
    let outcome=browser.cdp.eval_promise(r#"(async()=>{
      const {mount}=await import('/dom-shell.mjs'), root=document.querySelector('main');
      const pause=()=>new Promise(r=>setTimeout(r,10));
      const summaries=[];
      const bytes=new Uint8Array(await (await fetch('/gateway.wasm')).arrayBuffer());
      const expectedDigest=await (await fetch('/gateway.digest')).text();
      const plan={version:1,ops:[{op_id:0,kind:'http',origin_id:1,method:'POST',
        credentials:0,path_template:'/api/load',fixed_headers:[['content-type','application/json']],
        body_mode:'json_arg',max_body_bytes:65536,max_response_bytes:262144,response_unwrap:'data'}]};
      for(const mode of ['ok','lost','refused','disposed','cap','cap-lost','cap-header-throw',
          'neutral-ok','neutral-refused','neutral-unknown','neutral-mismatch',
          'cap-neutral-ok','cap-neutral-refused','cap-neutral-mismatch']){
        // Synthetic host metadata exercises WHST independently of policy lowering.
        const config=await (await fetch('/manifest.json')).json();
        if(mode.includes('neutral')){
          for(const route of config.routes){
            route.transport='neutral';
            route.neutral_responses=[
              {status:200,verdict:'applied',completion:{tag:'ok'}},
              {status:403,verdict:'not_applied',completion:{tag:'failed',code:'denied'}},
              {status:502,verdict:'indeterminate',completion:{tag:'failed',code:'unavailable'}}
            ];
            if(route.kind==='mutation' && mode.endsWith('mismatch'))
              route.neutral_responses[0].completion.variant='saved';
          }
        }
        const injected=mode.startsWith('cap');
        const timers=new Set(), timerMs=59483;
        const schedule=window.setTimeout, clear=window.clearTimeout;
        let armed=0, badHeaders=0;
        for(const route of config.routes)route.deadline_ms=timerMs;
        window.setTimeout=function(fn,ms,...args){
          const id=schedule(fn,ms,...args);
          if(ms===timerMs){timers.add(id);armed++;}
          return id;
        };
        window.clearTimeout=function(id){timers.delete(id);return clear(id);};
        try{
          const capabilities=injected?{
            p_load:{kind:'wasm',bytes,plan,expectedDigest,opId:0},
            p_save:{kind:'js',create(ctx){
              return {async invoke(arg){
                const headers=mode==='cap-header-throw'?{
                  entries(){badHeaders++;throw Error('synthetic header conversion');}
                }:{'content-type':'application/json'};
                const res=await ctx.transport.fetch('/api/save',{method:'POST',
                  headers,body:JSON.stringify(arg)});
                if(!res.ok)return {tag:'failed',code:'denied'};
                return res.json();
              }};
            }}
          }:{};
          let calls=[],release=null;
          const fetcher=async(url,options)=>{
            const path=new URL(url,location.href).pathname;
            if(!path.startsWith('/api/'))return fetch(url,options);
            calls.push(path);
            if(path==='/api/load'){
              if(mode==='disposed')await new Promise(resolve=>{release=resolve;});
              return Response.json(injected?{data:{label:'loaded'}}:{label:'loaded'});
            }
            if(mode.endsWith('lost'))throw Error('synthetic transport error');
            if(mode.endsWith('refused'))return new Response(null,{status:403});
            if(mode.endsWith('unknown'))return new Response(null,{status:502});
            return Response.json({ok:true});
          };
          const app=await mount(root,{config,assetBase:location.origin+'/',transport:{fetch:fetcher},capabilities});
          if(mode==='disposed'){
            for(let i=0;i<60 && !release;i++)await pause();
            app.unmount();
            if(timers.size)throw Error('retained transport deadline on unmount');
            release();
            await pause();
          }else{
            for(let i=0;i<60 && root.querySelector('.alpha-label')?.textContent!=='loaded';i++)await pause();
            if(root.querySelector('.alpha-label')?.textContent!=='loaded')throw Error(JSON.stringify(app.getStats()));
            root.querySelector('.save').click();
            for(let i=0;i<60 && app.getStats().activeEffectMappings;i++)await pause();
          }
          const s=app.getStats();
          summaries.push({mode,calls,armed,badHeaders,timers:timers.size,inFlight:s.inFlight,
            clicks:root.querySelector('.alpha-clicks')?.textContent,
            active:s.activeEffectMappings,terminal:s.terminalEffectMappings,faults:s.isolatedActorFaults,
            error:s.error,last:s.lastErrors,dispatches:s.dispatches});
          app.unmount();
        }finally{window.setTimeout=schedule;window.clearTimeout=clear;}
      }
      return summaries;
    })()"#).unwrap();
    println!("synthetic transport {outcome}");
    assert_eq!(outcome.as_array().unwrap().len(), 14);
    for v in outcome.as_array().unwrap() {
        let mode = v["mode"].as_str().unwrap();
        assert_eq!(v["active"], 0);
        assert_eq!(v["terminal"], 0);
        assert_eq!(v["faults"], 0);
        assert_eq!(v["armed"], if mode == "disposed" { 1 } else { 2 }, "{v}");
        assert_eq!(v["timers"], 0, "{v}");
        assert_eq!(
            v["badHeaders"],
            usize::from(mode == "cap-header-throw"),
            "{v}"
        );
        if mode != "disposed" {
            assert_eq!(v["inFlight"], 0, "{v}");
        }
        assert_eq!(
            v["dispatches"],
            if matches!(mode, "disposed" | "cap-header-throw") {
                1
            } else {
                2
            },
            "{v}"
        );
        assert!(v["error"].is_null(), "{v}");
        if matches!(mode, "disposed" | "cap-header-throw") {
            assert_eq!(v["calls"], json!(["/api/load"]));
        } else {
            assert_eq!(v["calls"], json!(["/api/load", "/api/save"]));
            let success = mode == "cap" || mode.ends_with("ok");
            assert_eq!(v["clicks"], if success { "1" } else { "0" }, "{v}");
            let uncertain = ["lost", "unknown", "mismatch"]
                .iter()
                .any(|tail| mode.ends_with(tail));
            assert_eq!(
                v.to_string().contains("unknown_completion"),
                uncertain,
                "{v}"
            );
            if mode.ends_with("neutral-refused") {
                assert!(v.to_string().contains("denied"), "{v}");
            }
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
    let server = StaticServer::start(routes);
    let mut browser = server.open_fixture("stream.html");
    let outcome=browser.cdp.eval_promise(r#"(async()=>{
      const {mount}=await import('/dom-shell.mjs'),root=document.querySelector('main');
      const pause=()=>new Promise(r=>setTimeout(r,10));
      const summaries=[];
      for(const mode of ['split','bad','cancel','neutral','rejected']){
        const config=await (await fetch('/manifest.json')).json();
        if(mode==='neutral'||mode==='rejected'){
          const route=config.routes[config.op_to_slot.respond];
          route.transport='neutral';
          route.neutral_responses=[{status:200,headers:{'x-test':'local'},
            verdict:'applied',completion:{tag:'end'}}];
        }
        let calls=0,reader;
        const fetcher=async(url,options)=>{
          if(!new URL(url,location.href).pathname.endsWith('/chat'))return fetch(url,options);
          calls++;
          return new Response(new ReadableStream({start(c){
            reader=c;
            const data=new TextEncoder().encode('{"text":"🌱"}\n{"text":"x"}');
            c.enqueue(data.slice(0,11));
            if(mode==='bad'){c.close();return;}
            c.enqueue(data.slice(11));
            if(mode!=='cancel')c.close();
          }}),{headers:{'X-Test':mode==='rejected'?'wrong':'local'}});
        };
        const app=await mount(root,{config,assetBase:location.origin+'/',transport:{fetch:fetcher}});
        for(let i=0;i<100 && (!calls || (mode==='cancel'?app.getStats().streamItems<1:app.getStats().activeEffectMappings));i++)await pause();
        if(mode==='cancel'){
          root.querySelector('button').click();
          try{reader.close();}catch{}
          await pause();
        }
        const s=app.getStats();
        summaries.push({mode,calls,items:s.streamItems,active:s.activeEffectMappings,terminal:s.terminalEffectMappings,
          errors:s.lastErrors,faults:s.isolatedActorFaults,received:root.textContent.includes('🌱x')});
        app.unmount();
      }
      return summaries;
    })()"#).unwrap();
    println!("stream {outcome}");
    for i in 0..5 {
        let v = &outcome[i];
        assert_eq!(v["calls"], 1);
        assert_eq!(v["items"], [2, 0, 1, 2, 0][i]);
        assert_eq!(v["active"], 0);
        assert_eq!(v["terminal"], 0);
        assert_eq!(v["faults"], 0);
    }
    assert_eq!(outcome[0]["received"], true);
    assert_eq!(outcome[3]["received"], true);
    assert_eq!(outcome[3]["errors"], json!([]));
    assert_eq!(outcome[4]["errors"][0]["code"], "protocol");
    assert_eq!(outcome[1]["errors"][0]["code"], "protocol");
}

#[test]
#[ignore = "isolated hydration and replay with a real Chromium DOM"]
fn cdp_staged_hydration() {
    let mut b = compile_two_actor_bundle();
    b.attach_staged_ssr(&candidate_runtime(), false).unwrap();
    for old in [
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
    let outcome=browser.cdp.eval_promise(r#"(async()=>{
      const {mount}=await import('/dom-shell.mjs');
      const html=await (await fetch('/fixture')).text();
      const summaries=[];
      for(const mode of ['strict','reject','mismatch','recover']){
        const doc=new DOMParser().parseFromString(html,'text/html');
        for(const script of doc.body.querySelectorAll('script[type=module]'))script.remove();
        const main=document.querySelector('main');
        main.innerHTML=doc.body.innerHTML;
        const root=main.querySelector('[data-wodget-ssr=true]');
        // The streamed result legitimately replaces the loading template.
        // Capture the adopted button before the second actor can recover.
        let alpha=null,early=null;
        if(mode==='recover'||mode==='mismatch')root.querySelector('.beta-msg').textContent='different';
        let calls=0,inside=null,count=-1,confirmed=0;
        const opts={config:'/manifest.json',onFrameCommit:event=>{
          if(event.actorIdx===0 && !alpha){
            alpha=root.querySelector('.alpha-btn');
            alpha.click();
            early=root.querySelector('.alpha-clicks').textContent;
          }
        },transport:{fetch:async(url,init)=>{
          if(String(url).includes('/api/')){calls++;throw Error('unexpected dispatch');}
          return fetch(url,init);
        }}};
        if(mode!=='recover')opts.confirmReplay=receipt=>{
          confirmed++;
          if(!Object.isFrozen(receipt)||!Object.isFrozen(receipt.consumed))throw Error('mutable receipt');
          count=receipt.consumed.length;
          alpha.click();
          inside=root.querySelector('.alpha-clicks').textContent;
          return mode!=='reject';
        };
        try{
          const app=await mount(root,opts);
          alpha.click();
          const stats=app.getStats();
          summaries.push({mode,early,inside,calls,count,confirmed,clicks:root.querySelector('.alpha-clicks')?.textContent,
            label:root.querySelector('.alpha-label')?.textContent,beta:root.querySelector('.beta-msg')?.textContent,
            same:alpha===root.querySelector('.alpha-btn'),fallback:stats.hydrationFallback,terminal:stats.terminalEffectMappings,
            faults:stats.isolatedActorFaults,hydrated:stats.hydrated});
          app.unmount();
        }catch(err){summaries.push({mode,inside,calls,count,confirmed,error:String(err),trace:String(err.stack).slice(0,480)});}
      }
      return summaries;
    })()"#).unwrap();
    println!("staged SSR {outcome}");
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
    let rows=browser.cdp.eval_promise(r#"(async()=>{
        const {mount}=await import('/dom-shell.mjs');
        const root=document.querySelector('main'),rows=[];
        const native=Object.getOwnPropertyDescriptor(Node.prototype,'nodeValue');
        let previous=null;
        for(const mode of ['focus','nested','dispose','remount']){
          const commits=[];
          const app=await mount(root,{config:'/manifest.json',onFrameCommit:e=>commits.push(e.frameApplyCount)});
          const button=root.querySelector('button'),input=root.querySelector('input');
          const text=button.firstChild;
          let during=null,seen=null,focus=0;
          input.addEventListener('focus',()=>focus++);
          Object.defineProperty(text,'nodeValue',{configurable:true,get:native.get,set(value){
            delete this.nodeValue;
            native.set.call(this,value);
            during=app.getStats().frameApplyCount;
            input.focus();
            seen=root.querySelector('.seen').textContent;
            if(mode==='nested')button.dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true}));
            if(mode==='dispose')app.unmount();
          }});
          previous?.click();
          button.click();
          const stats=app.getStats();
          const row={mode,during,seen,focus,events:stats.eventCount,after:root.querySelector('.seen')?.textContent,
            faults:stats.isolatedActorFaults,frames:stats.frameApplyCount,
            terminal:stats.terminalEffectMappings,commits};
          app.unmount();
          previous=button;
          rows.push({...row,children:root.childNodes.length});
        }
        return rows;
    })()"#).unwrap();
    println!("reentrant writes {rows}");
    for row in rows.as_array().unwrap() {
        assert_eq!(row["during"], 1, "{row}");
        assert_eq!(row["focus"], 1, "{row}");
        assert_eq!(row["seen"], "0", "{row}");
        assert_eq!(row["terminal"], 0, "{row}");
        assert_eq!(row["children"], 0, "{row}");
        if row["mode"] == "focus" || row["mode"] == "remount" {
            assert_eq!(row["after"], "1", "{row}");
            assert_eq!(row["commits"], json!([1, 2, 3]), "{row}");
            assert_eq!(row["faults"], 0, "{row}");
        } else {
            assert_eq!(row["commits"], json!([1]), "{row}");
            assert_eq!(row["frames"], 1, "{row}");
            if row["mode"] == "nested" {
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

#[test]
#[ignore = "paired compiled list and grid workloads in Chromium"]
fn cdp_staged_large_updates() {
    let mut gates = Gates::default();
    let policy=WodgetPolicy::from_json(r#"{"schema_version":3,"data":{},"capabilities":{},"records":{},"providers":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    for (kind, n) in [("grid", 1000), ("list", 100), ("list", 500), ("list", 2000)] {
        let grid = kind == "grid";
        let src = if grid {
            workloads::gen_grid_app_source(10, n / 10)
        } else {
            workloads::gen_keyed_list_source(n)
        };
        let b = compile_wasm(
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
        .unwrap();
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

const LARGE: &str = r#"async (k,grid)=>{
  const root=document.querySelector('main');
  const {mount}=await import(k?'/dom-shell.mjs':'/reference.mjs');
  const app=await mount(root,{config:k?'/manifest.json':'/reference.json'});
  const samples=[];
  if(!grid)root.querySelector('.seed-btn').click();
  const buttons=(grid?['.bump-btn']:['.ins-btn','.rev-btn','.rem-btn']).map(q=>root.querySelector(q));
  for(let i=0;i<10;i++){
    const now=performance.now();
    for(const b of buttons)b.click();
    samples.push(performance.now()-now);
  }
  const stats=app.getStats(),nodes=root.querySelectorAll(grid?'.cell':'.row-item');
  const last=grid?root.querySelector('.tick-out').textContent:nodes[0]?.textContent;
  app.unmount();
  return {samples,length:nodes.length,last,retained:stats.activeEffectMappings+stats.terminalEffectMappings,
    children:root.childNodes.length,memory:stats.actorMemoryBytes+stats.brokerMemoryBytes};
}"#;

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

const SCALE: &str = r#"async (k,dense)=>{
  if(!crossOriginIsolated)throw Error('timing unavailable');
  const root=document.querySelector('main');
  const {mount}=await import(k?'/dom-shell.mjs':'/reference.mjs');
  const t=performance.now(),app=await mount(root,{config:k?'/manifest.json':'/reference.json'});
  const ms=performance.now()-t,nodes=root.querySelectorAll(dense?'button,span':'button'),clicks=[];
  const button=root.querySelector('button');
  for(let i=0;i<10;i++){
    const start=performance.now();button.click();clicks.push((performance.now()-start)*1000);
  }
  const stats=app.getStats(),last=nodes[nodes.length-1].textContent;
  app.unmount();
  return {count:nodes.length,last,mount:ms,clicks,live:root.childNodes.length,
    frames:stats.frameApplyCount,memory:stats.actorMemoryBytes+stats.brokerMemoryBytes,
    retained:stats.activeEffectMappings+stats.terminalEffectMappings};
}"#;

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

// Run after the acceptance samples in an independent page. Wrapping calls
// adds overhead, so the component timings are diagnostic only.
fn profile_fresh_clicks() {
    let (_server, mut browser, _) = paired_counters();
    let script = r#"(async()=>{
      const root=document.querySelector('main');
      const modules=await Promise.all([import('/reference.mjs'),import('/dom-shell.mjs')]);
      const instantiate=WebAssembly.instantiate;
      const rows=[[],[]];
      let sample=null;
      WebAssembly.instantiate=async(...args)=>{
        const instance=await instantiate(...args);
        const exports=Object.assign(Object.create(null),instance.exports);
        for(const name of ['actor_dispatch_event','broker_validate_frame','broker_host_step']){
          const target=exports[name];
          if(!target)continue;
          exports[name]=(...params)=>{
            if(!sample)return target(...params);
            const key=name==='actor_dispatch_event'?'actor':sample.count++===0?'validate':'finish';
            const t=performance.now();
            const result=target(...params);
            sample[key]+=(performance.now()-t)*1000;
            return result;
          };
        }
        return {exports};
      };
      try {
        for(let i=0;i<100;i++)for(const k of [i%2,1-i%2]){
          const app=await modules[k].mount(root,{config:k?'/manifest.json':'/reference.json'});
          const button=root.querySelector('button');
          for(let j=0;j<10;j++){
            const row={actor:0,validate:0,finish:0,count:0};
            sample=row;
            const t=performance.now();
            button.click();
            row.total=(performance.now()-t)*1000;
            sample=null;
            if(row.count!==1+k || button.textContent!==String(j+1))throw Error('unexpected turn');
            row.other=row.total-row.actor-row.validate-row.finish;
            rows[k].push(row);
          }
          app.unmount();
        }
        return rows;
      }finally{WebAssembly.instantiate=instantiate;}
    })()"#;
    let data = browser.cdp.eval_promise(script).unwrap();
    for k in 0..2 {
        let events = data[k].as_array().unwrap();
        assert_eq!(events.len(), 1000);
        for first in [true, false] {
            let group: Vec<_> = events
                .iter()
                .enumerate()
                .filter_map(|(i, e)| ((i % 10 == 0) == first).then_some(e))
                .collect();
            for label in ["actor", "validate", "finish", "other", "total"] {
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

const MEASURE: &str = r#"async (k,alias)=>{
    if(!crossOriginIsolated)throw Error('high-resolution timing unavailable');
    const root=document.querySelector('main');
    const {mount}=await import((k?'/dom-shell.mjs':'/reference.mjs')+alias);
    const start=performance.now();
    const app=await mount(root,{config:k?'/manifest.json':'/reference.json'});
    const ms=performance.now()-start;
    const [a,b]=root.querySelectorAll('button'),clicks=[];
    for(let i=0;i<10;i++){
      const t=performance.now();a.click();clicks.push((performance.now()-t)*1000);
    }
    const stats=app.getStats();
    app.unmount();
    return {ms,clicks,alpha:a.textContent,beta:b.textContent,frames:stats.frameApplyCount,
      terminal:stats.terminalEffectMappings,live:root.childNodes.length,brokerBytes:stats.brokerMemoryBytes};
}"#;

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
        "<!doctype html><meta charset=utf-8><main></main><script type=module>{bridge}\nconst frames={frames}.map(a=>new Uint8Array(a));\n{EXPERIMENT}</script>"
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
    assert_eq!(result["ok"]["timers"], json!([[42, 10]]));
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

const EXPERIMENT: &str = r#"
window.runHost=async function(){
  const owner=new Uint8Array(20).fill(7);
  function ticket(size){
    const check=new Read(size);
    check.bytes.set(owner,12);
    check.view.setBigUint64(32,1n,true);
    check.pos=12;
    return check;
  }
  guard(decodeBatch(ticket(52),1024,null,owner,1n).ops.length===0);
  for(const size of [47,48,51,52]){
    const check=ticket(size);
    let invalid=false;
    try{decodeBatch(check,1024,null,owner,size===52?2n:1n);}catch{invalid=true;}
    guard(invalid);
  }
  const check=ticket(40);
  check.bytes[31]^=1;
  let wrongActor=false;
  try{check.retirement(owner);}catch{wrongActor=true;}
  guard(wrongActor);
  for(const value of ['', 'A\0B', '12345678', '123456789', 'abcé', '\uFEFFa', '🙂']){
    const bytes=new TextEncoder().encode(value);
    const r=new Read(5+bytes.length);
    r.view.setUint32(0,bytes.length,true);
    r.bytes.set(bytes,4);
    r.bytes[4+bytes.length]=42;
    guard(r.s()===value && r.y()===42);
    r.end();
  }
  for(const bytes of [[2,0,0,0,65],[2,0,0,0,65,255],[1,0,0,0,195]]){
    const r=new Read(bytes.length);
    r.bytes.set(bytes);
    let invalid=false;
    try{r.s();}catch{invalid=true;}
    guard(invalid);
  }
  const module=await WebAssembly.compileStreaming(fetch('/broker.wasm'));
  const [slots,mount,click,update,remove]=frames;
  const long=new Uint8Array(await (await fetch('/long.frame')).arrayBuffer());
  async function attempt(fail){
    const root=document.querySelector('main');
    const timers=[];
    let events=0,accepted=null;
    const ex=(await WebAssembly.instantiate(module,{})).exports;
    const host=createFixtureHost(ex,root,slots,(id,flags,e)=>{
      guard(id===17 && e.type==='click');
      events++;
      accepted=host.run(click);
    },(id,delay)=>timers.push([id,delay]));
    const initial=host.metrics.calls;
    guard(host.run(mount));
    const button=root.firstChild;
    // Removing the anchor externally makes the final insert fail after a text write.
    if(fail)button.firstChild.remove();
    button.click();
    guard(accepted===!fail);
    const text=root.textContent;
    const calls=host.metrics.calls-initial;
    const copied=host.metrics.copied;
    let meanUs=0,textChars=0,textCopyBytes=0;
    if(!fail){
      guard(host.run(long));
      textCopyBytes=host.metrics.copied-copied;
      textChars=button.lastChild.data.length;
      guard(button.lastChild.data==='é'.repeat(131072));
      for(let i=0;i<100;i++)guard(host.run(update));
      const start=performance.now();
      for(let i=0;i<1000;i++)guard(host.run(update));
      meanUs=performance.now()-start;
      guard(host.run(remove));
    }
    button.click();
    host.close();
    return {events,timers,text,calls,copied,live:root.childNodes.length,meanUs,textChars,textCopyBytes};
  }
  return {ok:await attempt(false),failed:await attempt(true)};
};
"#;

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
