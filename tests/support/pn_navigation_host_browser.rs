use serde_json::json;
use wodget::{
    boundary::admission::Policy,
    providers::neutral::{
        admission::{self, Inputs},
        build,
    },
    web,
};

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_virtual_navigation_in_opaque_frame_keeps_checked_routes_and_guards() {
    let source = super::navigation_fixture::SOURCE
        .replace("actor main { uses observe,go,replace;", r#"
record GuardInput {dirty:bool;answer:number;allow:bool;}
record GuardEvent {id:number;}
capability guard view(GuardInput)->GuardEvent;
actor main { uses observe,go,replace,guard;
state dirty:bool=false;state answer:number=0;state allow:bool=false;state asked:number=0;
action mark(){set dirty=true;} action clean(){set dirty=false;}
action guarded(e:GuardEvent){set asked=e.id;}
action deny(){set answer=asked;set allow=false;}
action permit(){set answer=asked;set allow=true;}
action stop_navigation(){cancel action item;cancel action home;}
action replace_linked() lifetime actor {await replace(Route::Item(Id{id:"linked"}));}
"#)
        .replace("view {", r#"view {
<host capability="guard" value={GuardInput{dirty:dirty,answer:answer,allow:allow}} on:event={guarded(event)}></host>
<button class="dirty" on:click={mark()}>Dirty</button><button class="clean" on:click={clean()}>Clean</button>
<button class="deny" on:click={deny()}>Deny</button><button class="permit" on:click={permit()}>Permit</button><p class="asked">{asked}</p>
<button class="cancel-navigation" on:click={stop_navigation()}>Cancel navigation</button><button class="replace-linked" on:click={replace_linked()}>Replace linked</button>
<a class="route-link" route:go={Route::Item(Id{id:"linked"})}>Item link</a>
"#)
        .replace("<button on:click={item()}", "<button class=\"item\" on:click={item()}")
        .replace("<button on:click={search()}", "<button class=\"search\" on:click={search()}")
        .replace("<button on:click={home()}", "<button class=\"home\" on:click={home()}")
        .replace("<button on:click={collision()}", "<button class=\"collision\" on:click={collision()}");
    let program = wodget::parser::parse(&source).unwrap();
    let mut policy = serde_json::to_value(super::navigation_fixture::policy()).unwrap();
    policy["records"]["GuardInput"] = json!({"dirty":"bool","answer":"number","allow":"bool"});
    policy["records"]["GuardEvent"] = json!({"id":"number"});
    policy["actors"]["main"]["uses"] = json!(["observe", "go", "replace", "guard"]);
    policy["operations"]["guard"] = json!({"kind":"view","input":{"record":"GuardInput"},"output":{"record":"GuardEvent"},"binding":"guard"});
    policy["providers"]["guard"] = json!({"transport":"host","adapter":"navigation_guard"});
    let policy = serde_json::from_value(policy).unwrap();
    let approval: Policy =
        serde_json::from_value(json!({"schema_version":2,"bindings":{},"actors":{}})).unwrap();
    let inputs = Inputs::parse(r#"{"schema_version":1,"contracts":{},"bindings":{}}"#).unwrap();
    let checked = admission::check(
        &program,
        &policy,
        web::profile::Profile::Uix1,
        &inputs,
        &approval,
    )
    .unwrap();
    let plan = build::Plan::parse(r#"{"schema_version":2,"target":"embed_static","materials":{},"application_base":"/interfaces/example/app/"}"#).unwrap();
    let mut out = plan
        .emit(&checked, &std::collections::BTreeMap::new())
        .unwrap();
    // This host serves the exact static module inside an opaque srcdoc frame.
    // The frame has its own no-eval CSP; no emitted module bytes are rewritten.
    out.files.remove("execution.profile.json");
    out.files.insert("index.html".into(), "<!doctype html><html><head><meta charset=\"utf-8\"></head><body><script src=\"/interfaces/example/app/app.js\"></script></body></html>".into());
    out.files.insert("app.js".into(), String::new());
    let frame_body = format!(
        "const approval_digest={};\n{}",
        serde_json::to_string(checked.approval_digest()).unwrap(),
        r#"
const expect=(v,m)=>{if(!v)throw Error(m);},until=async(f,m)=>{for(let i=0;i<300&&!f();i++)await new Promise(r=>setTimeout(r,10));expect(f(),m);};
expect(location.href==='about:srcdoc'&&origin==='null','real opaque srcdoc host');
let evalBlocked=false;try{(0,eval)('1');}catch{evalBlocked=true;}expect(evalBlocked,'frame CSP denies eval');
const module=await import(moduleUrl),root=document.createElement('main');document.body.append(root);
const base='/interfaces/example/app/',env={bindings:{},plans:{},session:null,signal:new AbortController().signal,approved_environment:{approval_digest}};
let entries=[{pathname:base,search:'',state:null}],index=0,notify=null,disposed=0,reads=0,writes=0;
const snapshot=()=>structuredClone(entries[index]);
const assign=(state,url,push)=>{writes++;const u=new URL(url,'https://virtual.invalid');const value={pathname:u.pathname,search:u.search,state:structuredClone(state)};if(push){entries.splice(++index);entries.push(value);}else entries[index]=value;};
let delayedNotifications=false;
const go=delta=>{const next=index+delta;if(next<0||next>=entries.length)return;index=next;const value=snapshot(),callback=notify;if(delayedNotifications)setTimeout(()=>callback?.(value),15);else callback?.(value);};
const host={read(){reads++;return snapshot();},push(state,url){assign(state,url,true);},replace(state,url){assign(state,url,false);},go,subscribe(callback){notify=callback;callback(snapshot());return {dispose(){disposed++;notify=null;}};}};
const original={...host};
let getterCalls=0;
for(const invalid of [null,{},false,{...host,extra:1},{...host,read:1},Object.defineProperty({...host},'read',{get(){getterCalls++;return ()=>snapshot();},enumerable:true})]){
 let rejected=false;try{await module.mount(root,{...env,navigation:invalid});}catch{rejected=true;}expect(rejected&&!root.childNodes.length&&writes===0,'bad navigation rejects before history/startup');
}expect(getterCalls===0,'admission does not invoke getters');
for(const mode of ['read','snapshot','subscribe','subscription']){
 let rejected=false;const bad={...host,read(){if(mode==='read')throw Error('read');if(mode==='snapshot')return {...snapshot(),extra:true};return snapshot();},subscribe(callback){if(mode==='subscribe')throw Error('subscribe');if(mode==='subscription')return {};return host.subscribe(callback);}};
 try{await module.mount(root,{...env,navigation:bad});}catch{rejected=true;}expect(rejected&&!root.childNodes.length&&writes===0,'invalid virtual startup has no history fallback: '+mode);
}
const mounted=await module.mount(root,{...env,navigation:host});
const route=()=>root.querySelector('.route')?.textContent,click=name=>root.querySelector('.'+name).click();
await until(()=>route()==='home','virtual initial route');expect(location.href==='about:srcdoc','virtual initialization leaves actual location alone');
host.push=()=>{throw Error('replacement must not be captured');};host.read=()=>{throw Error('replacement must not be captured');};
click('item');await until(()=>route()==='a/b %☃','encoded route delivered');expect(snapshot().pathname===base+'items/a%2Fb%20%25%E2%98%83','application base plus encoded path');
click('search');await until(()=>route()==='x y&?','query delivered');expect(new URLSearchParams(snapshot().search).get('q')==='x y&?','query remains checked');
click('dirty');await new Promise(r=>setTimeout(r,20));go(-1);
await until(()=>Number(root.querySelector('.asked').textContent)>0,'back asks guard');expect(route()==='x y&?'&&snapshot().pathname===base+'search/all','speculative back restored before publication');
click('deny');await new Promise(r=>setTimeout(r,20));expect(route()==='x y&?'&&snapshot().pathname===base+'search/all','denied back retained');
const asked=Number(root.querySelector('.asked').textContent);go(-1);await until(()=>Number(root.querySelector('.asked').textContent)>asked,'second guard request');click('permit');await until(()=>route()==='a/b %☃','approved back commits');
click('clean');await new Promise(r=>setTimeout(r,20));go(1);await until(()=>route()==='x y&?','forward commits');
const anchor=root.querySelector('.route-link');expect(anchor.getAttribute('href')===base+'items/linked','checked link uses virtual application base');
for(const event of [new MouseEvent('click',{bubbles:true,cancelable:true,ctrlKey:true}),new MouseEvent('auxclick',{bubbles:true,cancelable:true,button:1}),new MouseEvent('contextmenu',{bubbles:true,cancelable:true})]){anchor.dispatchEvent(event);expect(event.defaultPrevented,'virtual alternate opening blocked');}
anchor.click();await until(()=>route()==='linked','ordinary link uses checked navigation');
click('dirty');await new Promise(r=>setTimeout(r,20));const writeAsked=Number(root.querySelector('.asked').textContent);
click('item');await until(()=>Number(root.querySelector('.asked').textContent)>writeAsked,'programmatic push asks guard');
delayedNotifications=true;go(-1);click('permit');await until(()=>route()==='a/b %☃','approved push after concurrent traversal');
click('clean');await new Promise(r=>setTimeout(r,30));go(-1);await until(()=>route()==='linked','guarded push preserves previous committed entry');
click('dirty');await new Promise(r=>setTimeout(r,20));
for(const action of ['item','home'])for(const answer of ['deny','cancel-navigation']){
 const before=JSON.stringify(entries),beforeAsked=Number(root.querySelector('.asked').textContent),beforeWrites=writes;
 click(action);await until(()=>Number(root.querySelector('.asked').textContent)>beforeAsked,action+' guard before '+answer);
 go(-1);click(answer);await new Promise(r=>setTimeout(r,70));
 expect(route()==='linked'&&snapshot().pathname===base+'items/linked'&&JSON.stringify(entries)===before&&writes===beforeWrites,'pending '+action+' '+answer+' restores committed cursor without a write');
 expect(Number(root.querySelector('.asked').textContent)===beforeAsked+1,'cancelled write does not reopen a guard from delayed notifications');
}
const replaceAsked=Number(root.querySelector('.asked').textContent),replaceLength=entries.length;
click('home');await until(()=>Number(root.querySelector('.asked').textContent)>replaceAsked,'programmatic replace asks guard');
go(-1);await new Promise(r=>setTimeout(r,20));click('permit');await until(()=>route()==='home','replace permits after traversal restoration');
await new Promise(r=>setTimeout(r,50));expect(entries.length===replaceLength&&snapshot().pathname===base,'stale bounce cannot undo guarded replace');
click('clean');await new Promise(r=>setTimeout(r,30));go(-1);await until(()=>route()==='x y&?','guarded replace leaves previous committed entry intact');go(1);await until(()=>route()==='home','replace remains at original committed position');
click('replace-linked');await until(()=>route()==='linked','restore linked entry for subsequent traversal tests');
delayedNotifications=false;
click('dirty');await new Promise(r=>setTimeout(r,20));const burstAsked=Number(root.querySelector('.asked').textContent);
go(-1);go(-1);go(-1);await until(()=>Number(root.querySelector('.asked').textContent)>burstAsked,'burst asks guard');
click('deny');await new Promise(r=>setTimeout(r,50));expect(route()==='linked'&&snapshot().pathname===base+'items/linked','denied burst restores committed virtual entry');
delayedNotifications=true;
const delayedAsked=Number(root.querySelector('.asked').textContent);go(-1);go(-1);go(-1);await until(()=>Number(root.querySelector('.asked').textContent)>delayedAsked,'delayed burst asks guard');
expect(route()==='linked'&&snapshot().pathname===base+'items/linked','delayed burst restored before asking');
go(-1);go(-1);click('permit');await until(()=>route()==='home'&&snapshot().pathname===base,'allowed burst commits intended entry despite movement during guard');
click('clean');await new Promise(r=>setTimeout(r,30));go(3);await until(()=>route()==='linked','delayed forward restores linked');
click('dirty');await new Promise(r=>setTimeout(r,20));const pendingAsked=Number(root.querySelector('.asked').textContent);go(-1);await until(()=>Number(root.querySelector('.asked').textContent)>pendingAsked,'delayed traversal asks guard');
go(-1);go(-1);click('deny');await new Promise(r=>setTimeout(r,70));expect(route()==='linked'&&snapshot().pathname===base+'items/linked','denial restores committed entry despite delayed movement during guard');
expect(Number(root.querySelector('.asked').textContent)===pendingAsked+1,'stale notifications do not reopen denied guard');
delayedNotifications=false;
click('clean');await new Promise(r=>setTimeout(r,20));
const beforeCollision=snapshot().pathname;click('collision');await new Promise(r=>setTimeout(r,20));expect(snapshot().pathname===beforeCollision,'typed collision rejected');
const late=notify;mounted.dispose();expect(!root.childNodes.length&&notify===null&&disposed===1,'navigation listener disposed once');late({pathname:base+'items/late',search:'',state:null});await new Promise(r=>setTimeout(r,20));expect(!root.childNodes.length&&location.href==='about:srcdoc','late callback cannot revive mount');
const raced=await module.mount(root,{...env,navigation:{...original,subscribe(callback){entries[index]={pathname:base+'items/race',search:'',state:null};return original.subscribe(callback);}}});
await until(()=>route()==='race','subscribe reread closes startup race');
notify({pathname:'//invalid',search:'',state:null});await until(()=>!root.childNodes.length,'invalid notification retires mount');expect(disposed===2&&notify===null&&location.href==='about:srcdoc','invalid notification has no native fallback');raced.dispose();
const failed=await module.mount(root,{...env,navigation:{...original,push(){throw Error('host write failure');}}});await until(()=>route()==='race','remount after notification failure');click('item');await until(()=>!root.childNodes.length,'host write exception retires mount');expect(disposed===3&&location.href==='about:srcdoc','host write failure has no native fallback');failed.dispose();
"#
    );
    let body = format!(
        r#"
const moduleBytes={},sesBytes={},testBody={};
const frame=document.createElement('iframe');frame.sandbox='allow-scripts';
const result=new Promise((resolve,reject)=>{{const timer=setTimeout(()=>reject(Error('opaque navigation frame timeout')),20000);window.addEventListener('message',function receive(event){{if(event.source!==frame.contentWindow)return;clearTimeout(timer);window.removeEventListener('message',receive);event.data.ok?resolve():reject(Error(event.data.error));}});}});
const bootstrap=`const moduleBytes=${{JSON.stringify(moduleBytes)}},sesBytes=${{JSON.stringify(sesBytes)}}; (async()=>{{try{{const script=document.createElement('script');script.src=URL.createObjectURL(new Blob([sesBytes],{{type:'text/javascript'}}));const ready=new Promise((r,j)=>{{script.onload=r;script.onerror=j;}});document.head.append(script);await ready;lockdown();const moduleUrl=URL.createObjectURL(new Blob([moduleBytes],{{type:'text/javascript'}}));${{testBody}};parent.postMessage({{ok:true}},'*');}}catch(e){{parent.postMessage({{ok:false,error:e.stack||String(e)}},'*');}}}})();`;
frame.srcdoc='<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src \'none\';script-src \'unsafe-inline\' blob:;style-src \'unsafe-inline\';connect-src \'none\'"><body><script>'+bootstrap.replace(/<\/script/gi,'<\\/script')+'</script>';
document.body.append(frame);await result;frame.remove();
"#,
        serde_json::to_string(&out.files["app.mjs"]).unwrap(),
        serde_json::to_string(&out.files["ses.js"]).unwrap(),
        serde_json::to_string(&frame_body).unwrap()
    );
    super::run_browser(out, &body);
}
