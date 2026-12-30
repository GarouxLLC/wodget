use super::*;
use actor_wasm_runtime::ir_bin::{EffectIntent, PatchOp::*, encode::encode_response_frame};
use fetch_broker_wasm::dom_broker::{DomSlotDecl, InitDomSlotsInput, encode_init_dom_slots};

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
    let mut browser = BrowserSession::launch();
    browser.navigate(&format!("{}/host.html", server.base_url));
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
    let mut browser = BrowserSession::launch();
    browser.navigate(&format!("{}/counter.html", server.base_url));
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
