use super::uix_scaling_fixture as fixture;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scaling_ten_actor_four_control_workload_mounts_and_interacts() {
    super::run_browser(
        fixture::compile(10, 1, false).unwrap(),
        r#"
const pause=()=>new Promise(r=>setTimeout(r,30));for(let i=0;i<100;i++){if(document.querySelectorAll('[role=tab]').length===20)break;await pause();}
expect(document.querySelectorAll('[data-compartment]').length===10,'ten independent actors');expect(document.querySelectorAll('.controls').length===10,'forty library controls');
for(const actor of document.querySelectorAll('[data-compartment]')){actor.querySelector('[role=tab]:last-child').click();await pause();expect(actor.querySelectorAll('[role=tab][aria-selected=true]').length===1,'tabs remain controlled');actor.querySelector('.ui-menu-trigger').click();await pause();expect(actor.querySelector('[role=menu]:not([hidden])'),'each menu responds');}
expect(!document.querySelector('[data-runtime-error],[data-observation-error]'),'representative workload remains healthy');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scaling_observation_budget_matches_rust_at_binding_and_actor_edges() {
    use wodget::web::observations::{
        ACTOR_ENTRIES, ACTOR_UNITS, BINDING_ENTRIES, BINDING_UNITS, Usage, admit,
    };
    let empty = Usage::default();
    let mut cases = vec![];
    for (binding, actor) in [
        (empty, empty),
        (
            Usage {
                entries: BINDING_ENTRIES - 1,
                units: BINDING_UNITS - 1,
            },
            empty,
        ),
        (
            empty,
            Usage {
                entries: ACTOR_ENTRIES - 1,
                units: ACTOR_UNITS - 1,
            },
        ),
    ] {
        for incoming in [
            Usage {
                entries: 1,
                units: 1,
            },
            Usage {
                entries: 2,
                units: 2,
            },
            Usage {
                entries: 1,
                units: BINDING_UNITS,
            },
            Usage {
                entries: 1,
                units: BINDING_UNITS + 1,
            },
        ] {
            cases.push(serde_json::json!({"binding":binding,"actor":actor,"incoming":incoming,"expected":admit(binding,actor,incoming).err()}));
        }
    }
    let mut output = fixture::compile_observers(1, 1, 1).unwrap();
    let js = output.files.get_mut("app.js").unwrap();
    *js = js.replace(
        "function prepareObservations(a){",
        "globalThis.observationBudgetProbe=observationCapacity;function prepareObservations(a){",
    );
    super::run_browser(
        output,
        &format!(
            "for(const c of {}){{expect(observationBudgetProbe(c.binding,c.actor,c.incoming)===c.expected,'Rust and emitted capacity decisions agree');}}",
            serde_json::to_string(&cases).unwrap()
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scaling_many_observers_preserve_large_accepted_snapshots_in_fifo_order() {
    let mut output = fixture::compile_observers(8, 500, 320).unwrap();
    let js = output.files.get_mut("app.js").unwrap();
    *js = js.replacen(
        "try{\n for(const d of Object.values(program.data))",
        "globalThis.observationActors=actors;try{\n for(const d of Object.values(program.data))",
        1,
    );
    super::run_browser(
        output,
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20)),until=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('observation workload timeout');};
let release;const original=fetch;window.fetch=(url,options)=>url==='/wait'?new Promise(resolve=>{release=()=>resolve(new Response('0',{headers:{'Content-Type':'application/json'}}));}):original(url,options);
q('.start').click();await until(()=>release);q('.advance').click();q('.advance').click();q('.advance').click();const actor=observationActors.get('main');expect(actor.observationUnits>1048576&&actor.observationUnits<8388608,'measured pending UTF16 snapshot units exceed prior actor limit within aggregate ceiling');expect(!q('[data-observation-error]'),'independent bindings share capacity without premature rejection');
const expected=Array.from({length:4},(_,stamp)=>Array.from({length:8},(_,id)=>id+':'+stamp+';').join('')).join('');release();await until(()=>q('.history').textContent===expected);expect(actor.observationUnits===0&&actor.observationQueue.length===0,'retained accounting returns to zero');expect(!q('[data-runtime-error],[data-observation-error]'),'FIFO preserves every accepted historical tuple');window.fetch=original;
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scaling_aggregate_observation_storage_still_stops_bounded_work() {
    let mut output = fixture::compile_observers(9, 500, 320).unwrap();
    let js = output.files.get_mut("app.js").unwrap();
    *js = js.replacen(
        "try{\n for(const d of Object.values(program.data))",
        "globalThis.observationActors=actors;try{\n for(const d of Object.values(program.data))",
        1,
    );
    // Exercise runtime refusal with a scaled trusted-host budget; the separate
    // model parity test checks the full production limits without huge heaps.
    *js=js.replace("function prepareObservations(a){","Object.assign(observationLimits,{bindingUnits:1048576,actorUnits:8388608});function prepareObservations(a){");
    super::run_browser(
        output,
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));let release;const original=fetch;window.fetch=(url,options)=>url==='/wait'?new Promise(resolve=>{release=()=>resolve(new Response('0',{headers:{'Content-Type':'application/json'}}));}):original(url,options);
q('.start').click();for(let i=0;i<100&&!release;i++)await pause();expect(release,'first callback held');for(let i=0;i<5;i++)q('.advance').click();const actor=observationActors.get('main');expect(actor.observationBlocked&&q('[data-observation-error=OBSERVER_LIMIT]'),'aggregate limit remains enforced across independent bindings');expect(actor.observationQueue.length===0&&actor.observationUnits===0,'aggregate refusal releases pending storage');release();window.fetch=original;
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scaling_noisy_observation_binding_does_not_block_peer_delivery() {
    let source = r#"app "Observer fairness"{layout workspace;actor main{state value:number=0;state signal:number=0;state seen:number=0;state mounted:bool=true;state running:bool=true;state resumed:number=0;action loop(n:number){if (running){set value=n+1;}else{set resumed=resumed+1;}}action receive(n:number){set seen=seen+1;}action advance(){set signal=signal+1;}action hide(){set mounted=false;}action show(){set running=false;set mounted=true;}view{{#if mounted}<p class="loop" on:observe={loop(value)}>{value}</p>{/if}<p class="peer" on:observe={receive(signal)}>{seen}</p><p class="resumed">{resumed}</p><button class="advance" on:click={advance()}>Advance peer</button><button class="hide" on:click={hide()}>Hide</button><button class="show" on:click={show()}>Show</button>}}}"#;
    let policy = super::uix_fixture::policy();
    let program = wodget::parser::parse(source).unwrap();
    let checked =
        wodget::check::check_profile(&program, &policy, wodget::web::profile::Profile::Uix1)
            .unwrap();
    super::run_browser(
        wodget::web::emit(&checked),
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));for(let i=0;i<200&&!q('.loop[data-observation-error]');i++)await pause();expect(q('.loop').textContent==='4096','perbinding cascade is bounded');expect(q('.peer').textContent==='1'&&!q('.peer[data-observation-error]'),'unrelated peer completed initial delivery');q('.advance').click();for(let i=0;i<100&&q('.peer').textContent==='1';i++)await pause();expect(q('.peer').textContent==='2','blocked noisy binding cannot disable future peer observations');q('.hide').click();q('.show').click();for(let i=0;i<100&&q('.resumed').textContent==='0';i++)await pause();expect(q('.resumed').textContent==='1'&&!q('.loop[data-observation-error]'),'new owner recovers observation after binding retirement');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scaling_oversized_observation_binding_keeps_peer_snapshots() {
    let (source, policy) = fixture::observer_workload(1, 500, 320);
    let source = source.replace(
        "{#if mounted}",
        "{#if mounted}<p class=\"peer\" on:observe={seen(1,[],version)}>Peer</p>",
    );
    let program = wodget::parser::parse(&source).unwrap();
    let checked =
        wodget::check::check_profile(&program, &policy, wodget::web::profile::Profile::Uix1)
            .unwrap();
    let mut output = wodget::web::emit(&checked);
    let js = output.files.get_mut("app.js").unwrap();
    *js = js.replace(
        "function prepareObservations(a){",
        "Object.assign(observationLimits,{bindingUnits:131072});function prepareObservations(a){",
    );
    super::run_browser(
        output,
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));q('.start').click();for(let i=0;i<100&&!q('.history').textContent;i++)await pause();expect(q('.observer[data-observation-error=OBSERVER_LIMIT]'),'oversized binding is individually rejected');expect(q('.history').textContent==='1:0;'&&!q('.peer[data-observation-error]'),'peer initial tuple survives oversized sibling');q('.advance').click();for(let i=0;i<100&&q('.history').textContent==='1:0;';i++)await pause();expect(q('.history').textContent==='1:0;1:1;','peer remains in accepted FIFO after binding refusal');
"#,
    );
}
