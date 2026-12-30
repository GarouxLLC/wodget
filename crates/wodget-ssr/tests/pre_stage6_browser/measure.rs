//! Cost of the pinned isolated bundle, with and without strict replay.
use super::*;
use std::time::Instant;

fn build(profile: usize, ssr: bool, runtime: &Path) -> wodget::wasm::WasmBundle {
    let mut b = if ssr {
        compile_wasm(
            TWO_ACTOR_SSR_SOURCE,
            &WodgetPolicy::from_json(TWO_ACTOR_SSR_POLICY).unwrap(),
            Profile::Legacy,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: true,
                minify_js: true,
                ..Default::default()
            },
        )
        .unwrap()
    } else {
        counter_bundle()
    };
    match (profile, ssr) {
        (0, _) => b.attach_runtime_dir(runtime),
        (1, true) => b.attach_staged_ssr(runtime, true),
        (1, false) => b.attach_staged_csr(runtime, true),
        _ => unreachable!(),
    }
    .unwrap();
    b
}

#[test]
#[ignore = "100 alternating pairs including runtime validation and local file reads"]
fn paired_compilation() {
    let dirs = [stage_runtime_dir(), candidate_runtime()];
    for ssr in [false, true] {
        let mut runs = [Vec::new(), Vec::new()];
        for i in 0..=100 {
            for k in [i % 2, 1 - i % 2] {
                let start = Instant::now();
                let bundle = build(k, ssr, &dirs[k]);
                let us = start.elapsed().as_micros();
                let mask = bundle.manifest.dom_shell_features.bitmask();
                if i == 0 {
                    println!(
                        "first compile {mask:04x} profile={k} us={us} js={}",
                        bundle.dom_shell_mjs.len()
                    );
                } else {
                    runs[k].push(us);
                }
            }
        }
        for (k, mut samples) in runs.into_iter().enumerate() {
            samples.sort_unstable();
            println!(
                "compile+attach ssr={ssr} profile={k} us={}/{}",
                samples[49], samples[94]
            );
        }
    }
}

fn launch(profile: usize, ssr: bool, runtime: &Path) -> (StaticServer, BrowserSession) {
    let b = build(profile, ssr, runtime);
    let mut routes = BTreeMap::new();
    add_bundle_routes(&mut routes, &b);
    let html = if ssr {
        render_two_actor_ssr_html(&b)
    } else {
        b.index_html.clone().unwrap()
    };
    routes.insert(
        "/page".into(),
        ("text/plain;charset=utf-8".into(), html.into_bytes()),
    );
    routes.insert(
        "/start.html".into(),
        ("text/html".into(), b"<!doctype html><main></main>".to_vec()),
    );
    let server = StaticServer::start(routes);
    let mut browser = BrowserSession::launch();
    browser.navigate(&format!("{}/start.html", server.base_url));
    (server, browser)
}

#[test]
#[ignore = "100 alternating strict hydration pairs and no-store transfer accounting"]
fn paired_startup() {
    let dirs = [stage_runtime_dir(), candidate_runtime()];
    for ssr in [false, true] {
        // Separate origins and module graphs. Never rename a pinned resource.
        let mut mounts = [launch(0, ssr, &dirs[0]), launch(1, ssr, &dirs[1])];
        let mut times = [Vec::new(), Vec::new()];
        let mut peaks = [0, 0];
        for i in 0..100 {
            for k in [i % 2, 1 - i % 2] {
                let result = mounts[k]
                    .1
                    .cdp
                    .eval_promise(&format!("({STARTUP})({ssr})"))
                    .unwrap();
                assert_eq!(result["confirmed"], usize::from(ssr), "{result}");
                assert_eq!(result["value"], "1", "{result}");
                for key in ["unexpected", "faults", "terminal", "children"] {
                    assert_eq!(result[key], 0, "{key} {result}");
                }
                times[k].push(result["ms"].as_f64().unwrap());
                peaks[k] = peaks[k].max(result["memory"].as_u64().unwrap());
                if i < 2 {
                    println!("ssr={ssr} profile={k} sample={i} {result}");
                }
            }
        }
        for (k, mut samples) in times.into_iter().enumerate() {
            samples.sort_by(f64::total_cmp);
            let gzip = mounts[k].1.cdp.eval_promise(GZIP).unwrap();
            println!(
                "startup ssr={ssr} profile={k} ms={:.3}/{:.3} peak={} gzip={gzip}",
                samples[49], samples[94], peaks[k]
            );
        }
    }
}

// The fixture page and stylesheet are fetched explicitly. Time only mount,
// including all of its manifest and runtime loads. Resource Timing records
// the material actually fetched by this no-store harness, including modules.
const STARTUP: &str = r#"async ssr=>{
    performance.clearResourceTimings();
    const html=await (await fetch('/page')).text();
    await (await fetch('/app.css')).arrayBuffer();
    const main=document.querySelector('main');
    if(ssr){
        const doc=new DOMParser().parseFromString(html,'text/html');
        for(const s of doc.body.querySelectorAll('script[type=module]'))s.remove();
        main.replaceChildren(...doc.body.childNodes);
    }
    const root=ssr?main.querySelector('[data-wodget-ssr=true]'):main;
    const {mount}=await import('/dom-shell.mjs');
    let unexpected=0,confirmed=0;
    const opts={config:'/manifest.json',transport:{fetch:(url,init)=>{
        if(String(url).includes('/api/')){unexpected++;throw Error('extra request');}
        return fetch(url,init);
    }}};
    if(ssr)opts.confirmReplay=r=>{confirmed++;return r.consumed.length===1;};
    const start=performance.now();
    const app=await mount(root,opts);
    const ms=performance.now()-start;
    const stats=app.getStats();
    if(ssr&&(!stats.hydrated||stats.hydrationFallback))throw Error('expected strict adoption');
    root.querySelector(ssr?'.alpha-btn':'button').click();
    const value=root.querySelector(ssr?'.alpha-clicks':'button').textContent;
    app.unmount();
    const loads=performance.getEntriesByType('resource').map(x=>[new URL(x.name).pathname,x.encodedBodySize,x.transferSize]);
    const samples=globalThis.startupResources??=[];
    if(samples.length<2)samples.push(loads);
    return {ms,loads,body:loads.reduce((s,e)=>s+e[1],0),transfer:loads.reduce((s,e)=>s+e[2],0),
        memory:stats.actorMemoryBytes+stats.brokerMemoryBytes,unexpected,confirmed,value,
        faults:stats.isolatedActorFaults,terminal:stats.terminalEffectMappings,children:root.childNodes.length};
}"#;

// Compress the exact local route bodies after the timing series. Verify the
// size and retain multiplicity so a redundant runtime load is charged twice.
const GZIP: &str = r#"(async()=>{
    const sizes=new Map(),totals=[];
    for(const loads of globalThis.startupResources){
      let total=0;
      for(const [path,n] of loads){
        if(!sizes.has(path)){
          const resp=await fetch(path,{mode:'same-origin'});
          if(!resp.ok)throw Error(path);
          const data=await resp.arrayBuffer();
          const stream=new Blob([data]).stream().pipeThrough(new CompressionStream('gzip'));
          sizes.set(path,[data.byteLength,(await new Response(stream).arrayBuffer()).byteLength]);
        }
        const [raw,zipped]=sizes.get(path);
        if(n!==raw)throw Error('resource size mismatch '+path);
        total+=zipped;
      }
      totals.push(total);
    }
    return totals;
})()"#;
