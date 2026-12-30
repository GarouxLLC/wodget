//! Cold route inventory and observable first render for local applications.
//! Use separate origins and instances. Operation attempts receive the same
//! local refusal on each run. No demo backend or tile service is contacted.
use super::*;

const PAGE: &str = r#"<!doctype html>
<meta http-equiv="Content-Security-Policy" content="default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:">
<main></main>"#;

const MOUNT: &str = r#"(async()=>{
  performance.setResourceTimingBufferSize(2048);
  performance.clearResourceTimings();
  const main=document.querySelector('main');
  const {mount}=await import('/dom-shell.mjs');
  const attempts=[];
  const transport={fetch:(url,init)=>{
    const u=new URL(url,location.href);
    if(u.origin!==location.origin)throw Error('nonlocal fixture');
    if(init?.method && init.method!=='GET'){
      attempts.push([init.method,u.pathname]);
      return Promise.resolve(new Response('{}',{status:503}));
    }
    return fetch(url,init);
  }};
  const start=performance.now();
  const app=await mount(main,{config:'/manifest.json',transport});
  const ms=performance.now()-start;
  const stats=app.getStats(), nodes=main.querySelectorAll('*').length;
  const text=main.textContent.length;
  app.unmount();
  const loads=performance.getEntriesByType('resource')
    .filter(e=>e.encodedBodySize>0 && new URL(e.name).origin===location.origin)
    .map(e=>[new URL(e.name).pathname,e.encodedBodySize,e.transferSize]);
  const samples=globalThis.startupResources??=[];
  if(!samples.length){
    for(const name of ['dom-shell.mjs','manifest.json','actor_wasm_runtime.wasm','fetch_broker_wasm.wasm']){
      if(!loads.some(([path])=>path.endsWith('/'+name)))throw Error('missing transfer '+name);
    }
    samples.push(loads);
  }
  return {ms,nodes,text,attempts,frames:stats.frameApplyCount,patches:stats.patchTotal,
    memory:stats.actorMemoryBytes+stats.brokerMemoryBytes,faults:stats.isolatedActorFaults,
    live:app.getStats().terminalEffectMappings,children:main.childNodes.length,
    adapters:loads.filter(e=>e[0].startsWith('/adapters/')).map(e=>e[0]).sort()};
})()"#;

fn application(name: &str) -> wodget::wasm::WasmBundle {
    let root = repo_root();
    let dir = root.join("examples").join(name);
    // The module root participates in linked policy type names.
    let root = matches!(
        name,
        "plan-review" | "ui-controls" | "canvas-board" | "viz-force-graph"
    )
    .then_some(root.as_path());
    let linked = wodget::source_files::load(&dir.join("app.wodget"), root).unwrap();
    let policy =
        WodgetPolicy::from_json(&fs::read_to_string(dir.join("policy.json")).unwrap()).unwrap();
    wodget::wasm::compile_wasm_linked(
        &linked,
        &policy,
        Profile::Uix1,
        None,
        &WasmEmitOptions {
            per_actor_isolation: true,
            minify_js: true,
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{name} {:?}", e.diagnostic))
}

fn open(name: &str, profile: usize, dir: &Path) -> (StaticServer, BrowserSession) {
    let mut b = application(name);
    let original = b.manifest.runtime.adapters.clone();
    let layout = checked_adapter_layout(&b);
    if profile == 0 {
        b.attach_runtime_dir(dir)
    } else {
        b.attach_staged_csr(dir, true)
    }
    .unwrap();
    assert_eq!(layout, checked_adapter_layout(&b));
    if profile == 0 {
        assert_eq!(original, b.manifest.runtime.adapters);
    }
    let pins = serde_json::to_value(&b.manifest.runtime.adapters).unwrap();
    println!(
        "{name} profile={profile} mask={:04x} js={} pins={pins}",
        b.manifest.dom_shell_features.bitmask(),
        b.dom_shell_mjs.len()
    );
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &b);
    routes.insert(
        "/start.html".into(),
        ("text/html".into(), PAGE.as_bytes().to_vec()),
    );
    let server = StaticServer::start(routes);
    let browser = BrowserSession::measurement_page(&server, "start.html");
    (server, browser)
}

#[test]
#[ignore = "paired local application mounts with Chromium and both release brokers"]
fn paired_applications() {
    let mut gates = Gates::default();
    let dirs = [stage_runtime_dir(), candidate_runtime()];
    for name in [
        "crm",
        "crm-board",
        "wasm-actor-prototype/apps/interactive-map",
        "plan-review",
        "ui-controls",
        "canvas-board",
        "viz-force-graph",
    ] {
        let mut mounts = [open(name, 0, &dirs[0]), open(name, 1, &dirs[1])];
        let mut times = [Vec::new(), Vec::new()];
        let mut peaks = [0, 0];
        for i in 0..100 {
            let mut pair = [Value::Null, Value::Null];
            for k in [i % 2, 1 - i % 2] {
                let v = mounts[k]
                    .1
                    .cdp
                    .eval_promise(MOUNT)
                    .unwrap_or_else(|e| panic!("{name} profile={k}: {e:?}"));
                if i == 0 {
                    println!("{name} profile={k} first={v}");
                    let expected = match name {
                        "crm-board" => Some("drag"),
                        "wasm-actor-prototype/apps/interactive-map" => Some("canvas"),
                        "canvas-board" => Some("canvas-board"),
                        "viz-force-graph" => Some("force-graph"),
                        _ => None,
                    };
                    if let Some(module) = expected {
                        assert_eq!(v["adapters"], json!([format!("/adapters/{module}.mjs")]));
                    }
                }
                for key in ["faults", "live", "children"] {
                    assert_eq!(v[key], 0, "{name} profile={k} {key} {v}");
                }
                assert!(v["nodes"].as_u64().unwrap() > 0, "{name} {v}");
                times[k].push(v["ms"].as_f64().unwrap());
                peaks[k] = peaks[k].max(v["memory"].as_u64().unwrap());
                pair[k] = v;
            }
            for key in ["nodes", "text", "attempts", "frames", "patches", "adapters"] {
                assert_eq!(pair[0][key], pair[1][key], "{name} {key} {pair:?}");
            }
        }
        let mut cold = [0; 2];
        for (k, samples) in times.iter_mut().enumerate() {
            samples.sort_by(f64::total_cmp);
            let gzip = mounts[k].1.cdp.eval_promise(super::measure::GZIP).unwrap();
            cold[k] = gzip[0].as_u64().unwrap();
            println!(
                "application {name} profile={k} ms={:.3}/{:.3} peak={} gzip={gzip}",
                samples[49], samples[94], peaks[k]
            );
        }
        gates.cold(name, cold);
        gates.memory(name, peaks);
        gates.mount(name, &times);
    }
    gates.finish();
}
