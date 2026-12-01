//! Real Chromium evidence for source-owned local host capabilities. These tests
//! derive local policy exclusively from IFC; the PN package and grants are empty.
use std::collections::BTreeMap;
use wodget::{
    artifacts::Artifacts,
    parser,
    providers::neutral::{admission, authoring, build},
    web,
};

fn source_mount(source: &str) -> (Artifacts, String) {
    let program = parser::parse(source).unwrap();
    let prepared = authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    assert!(prepared.used_bindings.is_empty());
    assert!(prepared.approval.bindings.is_empty());
    let inputs =
        admission::Inputs::parse(r#"{"schema_version":1,"contracts":{},"bindings":{}}"#).unwrap();
    let checked = admission::check(
        &program,
        &prepared.policy,
        web::profile::Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .unwrap();
    let plan = build::Plan::parse(r#"{"schema_version":2,"target":"embed_static","materials":{}}"#)
        .unwrap();
    let mut out = plan.emit(&checked, &BTreeMap::new()).unwrap();
    let digest = serde_json::to_string(checked.approval_digest()).unwrap();
    // The harness hosts the unmodified static module, then mounts it explicitly.
    out.files.remove("execution.profile.json");
    out.files.insert("index.html".into(), "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none';script-src 'self';style-src 'self';connect-src 'none'\"><link rel=\"stylesheet\" href=\"/app.css\"></head><body><script src=\"/ses.js\"></script><script src=\"/app.js\"></script></body></html>".into());
    out.files.insert("app.js".into(), "lockdown();".into());
    (out, digest)
}

fn run_source(source: &str, journey: &str) {
    let (out, digest) = source_mount(source);
    super::run_browser(
        out,
        &format!(
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const env={{bindings:{{}},plans:{{}},session:null,signal:new AbortController().signal,approved_environment:{{approval_digest:{digest}}}}};
const pause=ms=>new Promise(resolve=>setTimeout(resolve,ms));
const until=async(predicate,message)=>{{for(let i=0;i<300;i++){{if(predicate())return;await pause(10);}}throw Error(message);}};
const actor=name=>root.querySelector('[data-compartment="'+name+'"]'),click=(name,selector)=>actor(name).querySelector(selector).click();
{journey}
expect(performance.getEntriesByType('resource').every(entry=>entry.name.startsWith(location.origin+'/')),'source host journey stays same-origin');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn source_host_native_navigation_guard_and_cancellation() {
    run_source(
        r#"app "Source navigation" {layout workspace;
record Empty {} record Id {id:text;} union Route {Home;Item(Id);}
record Location {route:option<Route>;}
record GuardInput {dirty:bool;answer:number;allow:bool;} record GuardEvent {id:number;}
capability observe stream(Empty)->Location host history_watch configuration {routes:{Home:{path:"/"},Item:{path:"/items/:id"}},fallback:"Home"};
capability go mutation(Route)->Location host history_push configuration {routes:{Home:{path:"/"},Item:{path:"/items/:id"}},fallback:"Home"};
capability replace mutation(Route)->Location host history_replace configuration {routes:{Home:{path:"/"},Item:{path:"/items/:id"}},fallback:"Home"};
capability guard view(GuardInput)->GuardEvent host navigation_guard;
fn title(route:Route)->text=match(route){Home=>"home";Item(id)=>id.id;};
actor main {uses observe,go,replace,guard;
state dirty:bool=false;state answer:number=0;state allow:bool=false;state asked:number=0;
resource location:Location=observe(Empty{});
derive current:Route=value_or(value_or(location.data,Location{route:null}).route,Route::Home());
action item() lifetime actor {await go(Route::Item(Id{id:"synthetic / item"}));}
action home() lifetime actor {await replace(Route::Home());}
action mark(){set dirty=true;}action clean(){set dirty=false;}
action request(e:GuardEvent){set asked=e.id;}
action deny(){set answer=asked;set allow=false;}action permit(){set answer=asked;set allow=true;}
action stop(){cancel action item;cancel action home;}
view {
<host capability="guard" value={GuardInput{dirty:dirty,answer:answer,allow:allow}} on:event={request(event)}></host>
<button class="item" on:click={item()}>Item</button><button class="home" on:click={home()}>Home</button>
<button class="dirty" on:click={mark()}>Dirty</button><button class="clean" on:click={clean()}>Clean</button>
<button class="deny" on:click={deny()}>Deny</button><button class="permit" on:click={permit()}>Permit</button><button class="stop" on:click={stop()}>Cancel</button>
<p class="route">{title(current)}</p><p class="asked">{asked}</p>
}}
}"#,
        r#"
const mounted=await module.mount(root,{...env,navigation:true});
const route=()=>actor('main').querySelector('.route').textContent,asked=()=>Number(actor('main').querySelector('.asked').textContent);
await until(()=>route()==='home','source history watch starts');
click('main','.item');await until(()=>route()==='synthetic / item','source push publishes');
expect(location.pathname==='/items/synthetic%20%2F%20item','source route encodes path parameter');
click('main','.dirty');const first=asked();click('main','.home');await until(()=>asked()>first,'source guard asks before replace');
click('main','.deny');await pause(40);expect(route()==='synthetic / item'&&location.pathname.startsWith('/items/'),'denied replace preserves route');
const second=asked();click('main','.home');await until(()=>asked()>second,'guard asks before cancellable replace');
click('main','.stop');click('main','.permit');await pause(40);expect(route()==='synthetic / item','cancelled guarded action cannot publish after late permit');
const third=asked();click('main','.home');await until(()=>asked()>third,'next replace obtains fresh guard request');
const length=history.length;click('main','.permit');await until(()=>route()==='home'&&location.pathname==='/','permitted source replace commits');expect(history.length===length,'replace retains history length');
click('main','.clean');click('main','.item');await until(()=>route()==='synthetic / item','second source push');
click('main','.dirty');const fourth=asked();history.back();await until(()=>asked()>fourth,'native traversal asks source guard');
click('main','.deny');await pause(80);expect(route()==='synthetic / item'&&location.pathname.startsWith('/items/'),'denied native traversal restores committed route');
click('main','.clean');history.back();await until(()=>route()==='home'&&location.pathname==='/','clean native traversal publishes');
mounted.dispose();expect(!root.childNodes.length,'navigation mount disposed');
const again=await module.mount(root,{...env,navigation:true});await until(()=>route()==='home','disposed navigation ownership released');again.dispose();
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn source_host_application_preferences_share_and_actor_preferences_stay_isolated() {
    run_source(
        r#"app "Source preferences" {layout workspace;
record Empty {} record Saved {value:option<text>;}
capability read query(Empty)->Saved host preference_read configuration {namespace:"source-host",key:"view",session:"workspace",version:1,max_bytes:4096,scope:"application"};
capability write mutation(text)->Saved host preference_write configuration {namespace:"source-host",key:"view",session:"workspace",version:1,max_bytes:4096,scope:"application"};
capability own_read query(Empty)->Saved host preference_read configuration {namespace:"source-host",key:"view",session:"workspace",version:1,max_bytes:4096,scope:"actor"};
capability own_write mutation(text)->Saved host preference_write configuration {namespace:"source-host",key:"view",session:"workspace",version:1,max_bytes:4096,scope:"actor"};
actor application {uses write,own_read,own_write;
resource own:Saved=own_read(Empty{});
action share(){await write("synthetic shared");}action save(){await own_write("synthetic first");refresh own;}
view{<button class="share" on:click={share()}>Share</button><button class="save" on:click={save()}>Save</button><p class="own">{value_or(value_or(own.data,Saved{value:null}).value,"empty")}</p>}}
actor reader {uses read,own_read,own_write;
resource shared:Saved=read(Empty{});resource own:Saved=own_read(Empty{});
action reload(){refresh shared;refresh own;}action save(){await own_write("synthetic second");refresh own;}
view{<button class="reload" on:click={reload()}>Reload</button><button class="save" on:click={save()}>Save</button><p class="shared">{value_or(value_or(shared.data,Saved{value:null}).value,"empty")}</p><p class="own">{value_or(value_or(own.data,Saved{value:null}).value,"empty")}</p>}}
}"#,
        r#"
const keys=()=>Object.keys(sessionStorage).filter(key=>key.startsWith('["interface-pn-preference"'));
const text=(name,selector)=>actor(name).querySelector(selector).textContent;
const mounted=await module.mount(root,env);await until(()=>text('reader','.shared')==='empty'&&text('reader','.own')==='empty','source preferences begin empty');
click('application','.save');await until(()=>text('application','.own')==='synthetic first','actor preference writes');
click('reader','.reload');await pause(50);expect(text('reader','.shared')==='empty'&&text('reader','.own')==='empty','actor named application cannot disclose into application scope or another actor');
click('application','.share');await until(()=>keys().length===2,'application preference stored');click('reader','.reload');await until(()=>text('reader','.shared')==='synthetic shared','source-derived cross-actor application relay reads');
expect(text('reader','.own')==='empty','shared write preserves isolated actor preference');
click('reader','.save');await until(()=>text('reader','.own')==='synthetic second','second actor owns independent preference');expect(text('application','.own')==='synthetic first'&&keys().length===3,'same namespace and key retain distinct scopes');
mounted.dispose();const again=await module.mount(root,env);await until(()=>text('reader','.shared')==='synthetic shared'&&text('reader','.own')==='synthetic second'&&text('application','.own')==='synthetic first','remount retains application and actor separation');again.dispose();for(const key of keys())sessionStorage.removeItem(key);
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn source_host_timers_pause_cancel_and_dispose_owned_deliveries() {
    run_source(
        r#"app "Source timers" {layout workspace;
record Deadline {milliseconds:number;token:text;}record Tick {}
record Countdown {milliseconds:number;token:text;paused:bool;}record Expiry {token:text;}
capability once view(Deadline)->Tick host timer_once;
capability countdown view(Countdown)->Expiry host timer_countdown;
actor main {uses once,countdown;
state visible:bool=false;state paused:bool=false;state once_hits:number=0;state countdown_hits:number=0;state last:text="";
action show(){set visible=true;}action hide(){set visible=false;}action pause(){set paused=true;}action resume(){set paused=false;}
action tick(){set once_hits=once_hits+1;}action expire(token:text){set countdown_hits=countdown_hits+1;set last=token;}
view{<button class="show" on:click={show()}>Show</button><button class="hide" on:click={hide()}>Hide</button><button class="pause" on:click={pause()}>Pause</button><button class="resume" on:click={resume()}>Resume</button>
<p class="once">{once_hits}</p><p class="countdown">{countdown_hits}</p><p class="last">{last}</p>
{#if visible}<host capability="once" value={Deadline{milliseconds:150,token:"one"}} on:event={tick()}></host><host capability="countdown" value={Countdown{milliseconds:200,token:"synthetic-token",paused:paused}} on:event={expire(event.token)}></host>{/if}
}}
}"#,
        r#"
const hits=kind=>Number(actor('main').querySelector('.'+kind).textContent);
const mounted=await module.mount(root,env);click('main','.show');click('main','.hide');await pause(300);expect(hits('once')===0&&hits('countdown')===0,'removing host cancels both pending source timers');
click('main','.pause');click('main','.show');await until(()=>hits('once')===1,'source one-shot delivers');await pause(250);expect(hits('once')===1&&hits('countdown')===0,'one-shot stays single and paused countdown waits');
click('main','.resume');await until(()=>hits('countdown')===1,'source countdown resumes and expires');expect(actor('main').querySelector('.last').textContent==='synthetic-token','countdown delivers typed token');await pause(250);expect(hits('once')===1&&hits('countdown')===1,'timers do not redeliver after expiry');
click('main','.hide');click('main','.show');const retired=actor('main');mounted.dispose();await pause(300);expect(!root.childNodes.length&&retired.querySelector('.once').textContent==='1'&&retired.querySelector('.countdown').textContent==='1','mount disposal cancels owned pending timer deliveries');
const again=await module.mount(root,env);expect(hits('once')===0&&hits('countdown')===0,'remount starts fresh actor timer state');click('main','.show');await until(()=>hits('once')===1&&hits('countdown')===1,'fresh owners deliver after prior disposal');again.dispose();
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn source_host_preference_storage_failure_is_reported_as_unavailable() {
    run_source(
        r#"app "Source preference failure" {layout workspace;
record Empty {} record Saved {value:option<text>;}
capability own_read query(Empty)->Saved host preference_read configuration {namespace:"source-host",key:"failure",session:"workspace",version:1,max_bytes:4096,scope:"actor"};
capability own_write mutation(text)->Saved host preference_write configuration {namespace:"source-host",key:"failure",session:"workspace",version:1,max_bytes:4096,scope:"actor"};
actor main {uses own_read,own_write;
resource own:Saved=own_read(Empty{});
action save(){await own_write("synthetic");refresh own;}
view{<button class="save" on:click={save()}>Save</button><p class="own">{value_or(value_or(own.data,Saved{value:null}).value,"empty")}</p><p class="status" data-runtime-status="true"></p>}}
}"#,
        r#"
const text=selector=>actor('main').querySelector(selector).textContent;
const mounted=await module.mount(root,env);await until(()=>text('.own')==='empty','preference begins empty');
const setItem=Storage.prototype.setItem;Storage.prototype.setItem=function(){throw new DOMException('synthetic quota','QuotaExceededError');};
try{click('main','.save');await until(()=>text('.status').startsWith('Rejected: '),'storage failure rejects the action');}finally{Storage.prototype.setItem=setItem;}
expect(text('.status')==='Rejected: PREFERENCE_UNAVAILABLE','storage failure is a preference fault, not a DOMException code: '+text('.status'));
expect(text('.own')==='empty','failed storage write stores nothing');
click('main','.save');await until(()=>text('.own')==='synthetic','storage recovers once writable');
mounted.dispose();for(const key of Object.keys(sessionStorage).filter(key=>key.startsWith('["interface-pn-preference"')))sessionStorage.removeItem(key);
"#,
    );
}
