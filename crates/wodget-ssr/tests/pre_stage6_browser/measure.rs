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
    let mut gates = Gates::default();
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
        for (k, samples) in runs.iter_mut().enumerate() {
            samples.sort_unstable();
            println!(
                "compile+attach ssr={ssr} profile={k} us={}/{}",
                samples[49], samples[94]
            );
        }
        gates.compiler(&format!("counter ssr={ssr}"), &runs);
    }
    gates.finish();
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
    let mut gates = Gates::default();
    let dirs = [stage_runtime_dir(), candidate_runtime()];
    for ssr in [false, true] {
        // Separate origins and module graphs. Never rename a pinned resource.
        let mut mounts = [launch(0, ssr, &dirs[0]), launch(1, ssr, &dirs[1])];
        let mut times = [Vec::new(), Vec::new()];
        let mut peaks = [0, 0];
        let mut cold = [0; 2];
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
        for (k, samples) in times.iter_mut().enumerate() {
            samples.sort_by(f64::total_cmp);
            let gzip = mounts[k].1.cdp.eval_promise(GZIP).unwrap();
            cold[k] = gzip[0].as_u64().unwrap();
            println!(
                "startup ssr={ssr} profile={k} ms={:.3}/{:.3} peak={} gzip={gzip}",
                samples[49], samples[94], peaks[k]
            );
        }
        let name = format!("startup ssr={ssr}");
        gates.cold(&name, cold);
        gates.mount(&name, &times);
        gates.memory(&name, peaks);
    }
    gates.finish();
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
pub(super) const GZIP: &str = r#"(async()=>{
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

// Synchronous click timings exclude rendering. Match the marker immediately
// before each click to the end of the first main-thread Paint in its frame.
// Trace collection is outside the ordinary throughput and mount samples.
#[test]
#[ignore = "paired Chromium renderer traces, 1,000 clicks per profile"]
fn paired_click_paint() {
    let mut gates = Gates::default();
    let (_server, mut browser, _) = paired_counters();
    let cdp = &mut browser.cdp;
    cdp.eval_promise(PAINT_SETUP).unwrap();
    let mut times = [Vec::new(), Vec::new()];
    for block in 0..10 {
        cdp.call(
            "Tracing.start",
            json!({
                "categories":"devtools.timeline,blink.user_timing",
                "transferMode":"ReportEvents",
            }),
        )
        .unwrap();
        let scores = cdp.eval_promise(PAINT_CLICKS).unwrap();
        let expected = ((block + 1) * 100).to_string();
        assert_eq!(scores, json!([expected, expected]));
        let marks = read_paint_trace(cdp);
        let mut active = None;
        let mut n = 0;
        for (ts, pid, tid, kind, duration) in marks {
            if kind < 2 {
                assert!(
                    active.is_none(),
                    "missing paint before mark {n} in block {block}"
                );
                assert_eq!(kind, [0, 1, 1, 0][n % 4]);
                active = Some((kind, pid, tid, ts));
                n += 1;
            } else if let Some((k, p, t, start)) = active
                && (pid, tid) == (p, t)
            {
                times[k].push(ts - start + duration);
                active = None;
            }
        }
        assert_eq!(n, 200, "trace mark count");
        assert!(active.is_none(), "missing final paint");
    }
    cdp.eval_promise(
        r#"Promise.resolve(paintRows.forEach(({app,root})=>{
        const s=app.getStats();
        app.unmount();
        if(s.frameApplyCount!==1002||s.isolatedActorFaults||s.dispatches||s.terminalEffectMappings||
          s.activeEffectMappings||root.childNodes.length)throw Error('paint fixture cleanup');
    }))"#,
    )
    .unwrap();
    for (k, samples) in times.iter_mut().enumerate() {
        assert_eq!(samples.len(), 1000);
        samples.sort_unstable();
        println!(
            "click to first Paint end profile={k} us={}/{}/{}",
            samples[499], samples[949], samples[989]
        );
    }
    gates.tails(
        "first Paint end us",
        times.each_ref().map(|v| v[949] as f64),
        times.each_ref().map(|v| v[989] as f64),
    );
    gates.finish();
}

// Tracing.end can interleave trace chunks with the response. Consume both
// before returning the socket to the ordinary request/reply driver.
fn read_paint_trace(cdp: &mut CdpClient) -> Vec<(u64, u64, u64, usize, u64)> {
    cdp.next_id += 1;
    let id = cdp.next_id;
    let request = json!({"id":id,"method":"Tracing.end","params":{}}).to_string();
    cdp.send_frame(request.as_bytes()).unwrap();
    let (mut reply, mut complete) = (false, false);
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(25);
    while !reply || !complete {
        assert!(Instant::now() < deadline, "trace collection timed out");
        let message = cdp.recv_frame().unwrap();
        if message["id"] == id {
            assert!(message["error"].is_null());
            reply = true;
        }
        match message["method"].as_str() {
            Some("Tracing.tracingComplete") => {
                assert_ne!(message["params"]["dataLossOccurred"], true);
                complete = true;
            }
            Some("Tracing.dataCollected") => {
                for e in message["params"]["value"].as_array().unwrap() {
                    let kind = match e["name"].as_str() {
                        Some("whst0") => 0,
                        Some("whst1") => 1,
                        Some("Paint") if e["ph"] == "X" => 2,
                        _ => continue,
                    };
                    events.push((
                        e["ts"].as_u64().unwrap(),
                        e["pid"].as_u64().unwrap(),
                        e["tid"].as_u64().unwrap(),
                        kind,
                        e["dur"].as_u64().unwrap_or(0),
                    ));
                }
            }
            _ => {}
        }
    }
    events.sort_unstable();
    events
}

const PAINT_SETUP: &str = r#"(async()=>{
    globalThis.paintRows=[];
    for(const k of [0,1]){
      const root=document.createElement('main');
      root.style.cssText='position:fixed;left:0;top:'+(k*100)+'px';
      document.body.append(root);
      const {mount}=await import(k?'/dom-shell.mjs':'/reference.mjs');
      const app=await mount(root,{config:k?'/manifest.json':'/reference.json'});
      const button=root.querySelector('button');
      if(button.getBoundingClientRect().height<=0)throw Error('hidden fixture');
      paintRows.push({app,root,button});
    }
    await new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(()=>done())));
})()"#;

const PAINT_CLICKS: &str = r#"(async()=>{
    for(let i=0;i<100;i++){
      for(const k of [i%2,1-i%2]){
        await new Promise(resolve=>requestAnimationFrame(()=>{
          performance.mark('whst'+k);
          paintRows[k].button.click();
          resolve();
        }));
      }
    }
    await new Promise(done=>requestAnimationFrame(()=>done()));
    performance.clearMarks('whst0');
    performance.clearMarks('whst1');
    return paintRows.map(row=>row.button.textContent);
})()"#;
