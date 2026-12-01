use super::uix_countdown_fixture as fixture;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_countdown_emitted_reducer_matches_rust_model() {
    use wodget::web::countdown::{Input, transition};
    let mut prior = None;
    let mut cases = vec![];
    for step in 0..180 {
        let input = Input {
            milliseconds: if step % 31 == 0 { 0 } else { 300 },
            token: format!("token-{}", step / 17),
            paused: step % 7 < 3,
        };
        let now = f64::from(step) * 37.25;
        let tick = step % 2 == 0;
        let next = transition(prior.as_ref(), &input, now, tick).unwrap();
        cases.push(
            serde_json::json!({"prior":prior,"input":input,"now":now,"tick":tick,"expected":next}),
        );
        prior = Some(next.state);
    }
    let mut output = fixture::compile(fixture::SOURCE, false).unwrap();
    let js = output.files.get_mut("app.js").unwrap();
    *js = js.replace(
        "hostAdapters.timer_countdown={",
        "globalThis.countdownProbe=countdownTransition;globalThis.countdownValidate=validateCountdown;hostAdapters.timer_countdown={",
    );
    super::run_browser(
        output,
        &format!(
            "const stable=v=>v&&typeof v==='object'?Object.fromEntries(Object.entries(v).sort(([a],[b])=>a.localeCompare(b)).map(([k,value])=>[k,stable(value)])):v;for(const c of {}){{const actual=countdownProbe(c.prior,c.input,c.now,c.tick);expect(JSON.stringify(stable(actual))===JSON.stringify(stable(c.expected)),'countdown model at '+c.now);}}for(const token of ['x'.repeat(4096),'é'.repeat(2048),'🦊'.repeat(1024)]){{const input={{milliseconds:0,token,paused:false}};countdownValidate(input);expect(countdownProbe(null,input,0,true).expired,'4096 byte boundary');for(const check of [value=>countdownValidate(value),value=>countdownProbe(null,value,0,true)]){{let rejected=false;try{{check({{...input,token:token+'x'}});}}catch(e){{rejected=e.code==='TIMER_RANGE';}}expect(rejected,'4097 byte token rejected by adapter and reducer');}}}}",
            serde_json::to_string(&cases).unwrap()
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_countdown_pause_reset_and_disposal_cancel_pending_deliveries() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(fixture::SOURCE, static_mode).unwrap(),
            r#"
const q=s=>document.querySelector(s),originalSet=globalThis.setTimeout,originalClear=globalThis.clearTimeout,realNow=performance.now.bind(performance);let now=0,next=1;const pending=new Map(),all=new Map();
Object.defineProperty(performance,'now',{configurable:true,value:()=>now});globalThis.setTimeout=(fn,ms)=>{const id=next++;pending.set(id,{fn,ms});all.set(id,{fn,ms});return id;};globalThis.clearTimeout=id=>pending.delete(id);
const click=s=>q(s).click(),scheduled=()=>[...pending.values()],run=()=>{const [id,t]=[...pending][0];pending.delete(id);t.fn();},hits=()=>Number(q('.hits').textContent);
click('.show');expect(scheduled().length===1&&scheduled()[0].ms===200,'owned initial deadline');const old=scheduled()[0].fn;
now=50;click('.pause');expect(pending.size===0,'pause cancels browser task');old();expect(hits()===0,'queued old task refuses delivery');
now=500;click('.resume');expect(scheduled()[0].ms===150,'resume preserves remaining duration');click('.change');expect(scheduled()[0].ms===150,'unrelated render does not restart');
now=650;click('.pause');expect(pending.size===0,'pause wins before overdue callback');now=1000;click('.resume');expect(scheduled()[0].ms===0,'already elapsed remainder resumes at zero');run();expect(hits()===1&&q('.last').textContent==='first','expiry carries exact token');old();expect(hits()===1,'no duplicate delivery');
now=1200;click('.reset');expect(scheduled()[0].ms===200,'new token resets fired timer');const retired=scheduled()[0].fn;click('.hide');expect(pending.size===0,'unmount cancels');retired();expect(hits()===1,'retired callback suppressed');
click('.show');expect(scheduled()[0].ms===200,'new owner receives fresh countdown');now=1400;run();expect(hits()===2&&q('.last').textContent==='second','fresh owner completion');
globalThis.setTimeout=originalSet;globalThis.clearTimeout=originalClear;Object.defineProperty(performance,'now',{configurable:true,value:realNow});expect(!q('[data-runtime-error]'),'healthy');
"#,
        );
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_countdown_native_pointer_boundaries_do_not_toggle_between_children() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));
const move=async el=>{const r=el.getBoundingClientRect();document.documentElement.dataset.testPointer=JSON.stringify({kind:'move',x:r.x+r.width/2,y:r.y+r.height/2});for(let i=0;i<200&&document.documentElement.dataset.testPointer;i++)await pause();expect(!document.documentElement.dataset.testPointer,'native move');await pause();};
await move(q('.show'));await move(q('.first'));expect(q('.entered').textContent==='1'&&q('.left').textContent==='0','entered enclosing owner once');await move(q('.second'));expect(q('.entered').textContent==='1'&&q('.left').textContent==='0','child transition does not leave');await move(q('.show'));expect(q('.left').textContent==='1','left enclosing owner once');expect(!q('[data-runtime-error]'),'healthy');
"#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_countdown_real_timer_and_invalid_candidate_recovery() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        r#"
const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms));q('.pause').click();q('.show').click();await pause(250);expect(q('.hits').textContent==='0','paused mount does not run');q('.resume').click();for(let i=0;i<100&&q('.hits').textContent==='0';i++)await pause(20);expect(q('.hits').textContent==='1','real timer expires');
q('.invalid').click();expect(q('[data-runtime-error]'),'fractional duration candidate rejected');q('.valid').click();expect(!q('[data-runtime-error]'),'valid candidate recovers');await pause(250);expect(q('.hits').textContent==='1','recovery same fired token never replays');q('.zero').click();await pause(30);expect(q('.hits').textContent==='2','changed duration resets even same token');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_countdown_completion_survives_hidden_and_inert_presentation() {
    for (attribute, tag) in [
        ("hidden", "section"),
        ("inert", "section"),
        ("disabled", "fieldset"),
    ] {
        let source=fixture::SOURCE.replace("state visible:","state blocked:bool=false;action block(){set blocked=true;}action unblock(){set blocked=false;}state visible:")
            .replace("delay:number=200", "delay:number=80")
            .replace("<button class=\"show\"",r#"<button class="block" on:click={block()}>Block</button><button class="unblock" on:click={unblock()}>Unblock</button><button class="show""#)
            .replace("{#if visible}<host",&format!("{{#if visible}}<{tag} {attribute}={{blocked}}><host"))
            .replace("</host>{/if}",&format!("</host></{tag}>{{/if}}"));
        super::run_browser(
            fixture::compile(&source, false).unwrap(),
            r#"
const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms));
q('.show').click();q('.block').click();for(let i=0;i<100&&q('.hits').textContent==='0';i++)await pause(20);expect(q('.hits').textContent==='1','mounted blocked owner still receives passive expiry');
q('.reset').click();for(let i=0;i<100&&q('.hits').textContent==='1';i++)await pause(20);expect(q('.hits').textContent==='2'&&q('.last').textContent==='second','blocked owner accepts a new explicit reset');
q('.unblock').click();await pause(150);expect(q('.hits').textContent==='2','revealing does not replay expiry');
q('.hide').click();q('.show').click();q('.block').click();q('.hide').click();await pause(150);expect(q('.hits').textContent==='2','disposal still cancels blocked owner');expect(!q('[data-runtime-error]'),'healthy');
"#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_countdown_refused_expiry_waits_for_accepted_recovery_without_polling() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(fixture::SOURCE, static_mode).unwrap(),
            r#"
const q=s=>document.querySelector(s),originalSet=setTimeout,originalClear=clearTimeout,realNow=performance.now.bind(performance);let now=0,next=1;const tasks=new Map();
Object.defineProperty(performance,'now',{configurable:true,value:()=>now});globalThis.setTimeout=(fn,ms)=>{const id=next++;tasks.set(id,{fn,ms});return id;};globalThis.clearTimeout=id=>tasks.delete(id);
const click=s=>q(s).click(),run=()=>{expect(tasks.size===1,'one timer task');const [id,t]=[...tasks][0];tasks.delete(id);t.fn();},settle=async()=>{for(let i=0;i<8;i++)await Promise.resolve();},hits=()=>Number(q('.hits').textContent);
click('.show');click('.invalid');expect(q('[data-runtime-error]'),'invalid candidate retains accepted host');now=200;run();await settle();expect(hits()===0&&tasks.size===0,'refused expiry stays pending without polling');
click('.valid');await settle();expect(tasks.size===1&&[...tasks.values()][0].ms===0,'unchanged accepted input wakes expired completion');run();await settle();expect(hits()===1&&q('.last').textContent==='first'&&tasks.size===0,'admitted once');click('.change');await settle();expect(tasks.size===0,'later commits never replay');
click('.reset');click('.invalid');now=400;run();await settle();expect(hits()===1&&tasks.size===0,'second refused expiry');click('.pause');click('.valid');await settle();expect(tasks.size===0,'accepted pause holds pending completion');click('.resume');run();await settle();expect(hits()===2&&q('.last').textContent==='second','resume admits retained completion');
click('.zero');click('.invalid');run();await settle();expect(tasks.size===0,'third expiry refused');click('.hide');click('.valid');await settle();expect(tasks.size===0&&hits()===2,'disposed pending completion cannot replay');
globalThis.setTimeout=originalSet;globalThis.clearTimeout=originalClear;Object.defineProperty(performance,'now',{configurable:true,value:realNow});expect(!q('[data-runtime-error]'),'healthy recovery');
"#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_countdown_action_queue_and_drop_acknowledge_issuance_and_retire_owners() {
    for concurrency in ["queue", "drop"] {
        for replace_owner in [false, true] {
            let (source, policy) = fixture::concurrent(concurrency);
            let mut output = fixture::compile_policy(&source, false, &policy).unwrap();
            let js = output.files.get_mut("app.js").unwrap();
            *js = js.replacen(
                "try{\n for(const d of Object.values(program.data))",
                "globalThis.countdownActors=actors;try{\n for(const d of Object.values(program.data))",
                1,
            );
            super::run_browser(
                output,
                &format!(
                    r#"
const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms)),wait=async f=>{{for(let i=0;i<100;i++){{if(f())return;await pause(10);}}throw Error('countdown settlement timeout');}};
const original=fetch,releases=[];let requests=0;window.fetch=(url,options)=>url==='/wait'?(requests++,new Promise(resolve=>releases.push(()=>resolve(new Response('0',{{headers:{{'Content-Type':'application/json'}}}}))))):original(url,options);
q('.manual').click();await wait(()=>requests===1);q('.show').click();await pause(100);const actor=countdownActors.get('main');expect(requests===1,'busy handler has not admitted expiry');expect(actor.actions.tick.queue.length===('{concurrency}'==='queue'?1:0),'declared concurrency respected');
if({replace_owner}){{q('.hide').click();q('.reset').click();q('.show').click();await pause(100);}}
releases.shift()();await wait(()=>requests===2);expect(q('.hits').textContent==='1','only manual completion has settled');releases.shift()();await wait(()=>q('.hits').textContent==='2');expect(q('.last').textContent===({replace_owner}?'second':'first'),'only current owner delivers exact token');await pause(100);q('.change').click();await pause(30);expect(requests===2&&q('.hits').textContent==='2','acknowledgment prevents replay after settlement');window.fetch=original;
"#
                ),
            );
        }
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_countdown_admitted_actor_action_can_remove_host_and_continue() {
    for static_mode in [false, true] {
        let (source, policy) = fixture::concurrent("queue");
        let source = source.replace(
            "let result=await wait(0);",
            "set visible=false;let result=await wait(0);",
        );
        super::run_browser(
            fixture::compile_policy(&source, static_mode, &policy).unwrap(),
            r#"
const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms)),wait=async f=>{for(let i=0;i<100;i++){if(f())return;await pause(10);}throw Error('actor timer continuation timeout');};
let requests=0,release;const original=fetch;window.fetch=(url,options)=>url==='/wait'?(requests++,new Promise(resolve=>{release=()=>resolve(new Response('0',{headers:{'Content-Type':'application/json'}}));})):original(url,options);
q('.show').click();await wait(()=>release&&!q('[data-host]'));expect(requests===1&&q('.hits').textContent==='0','admitted handler removes own host before awaiting');release();await wait(()=>q('.hits').textContent==='1');expect(q('.last').textContent==='first','declared actor lifetime survives host disposal');await pause(100);expect(requests===1&&q('.hits').textContent==='1','removed timer cannot replay');window.fetch=original;
"#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_countdown_failed_admitted_action_does_not_replay_completion() {
    let source = fixture::SOURCE
        .replace("delay:number=200", "delay:number=20")
        .replace("set last=value;", "set last=substring(value,-1,1);");
    super::run_browser(
        fixture::compile(&source, false).unwrap(),
        r#"
const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms));q('.show').click();for(let i=0;i<100&&q('.hits').textContent==='0';i++)await pause(10);expect(q('.hits').textContent==='1'&&q('.last').textContent==='','handler fails after its first state write');q('.change').click();await pause(100);expect(q('.hits').textContent==='1','accepted later commit cannot replay an issued failed handler');q('.reset').click();await pause(100);expect(q('.hits').textContent==='2','explicit reset admits a fresh completion');
"#,
    );
}
