#[path = "p2.rs"]
mod fixture;
fn instrument(extra: bool) -> wodget::artifacts::Artifacts {
    let mut source = fixture::SOURCE.to_owned();
    if extra {
        source=source.replace("  action stop()",r#"
 state last:outcome<SaveResult>={tag:"Cancelled",value:null};
 state read_last:outcome<Company>={tag:"Cancelled",value:null};
 state deliveries:number=0;
 action probe(p:patch<CompanyEdit>) concurrency latest {
  await settled result=update_company(SaveCompany {id:company_id,changes:p});set last=result;update deliveries using n=>n+1;
 }
 action read_probe() {await settled result=read_company(CompanyKey {id:company_id});set read_last=result;}
 action stop_probe(){cancel action probe;cancel action read_probe;}
 action faulty(p:patch<CompanyEdit>){await settled result=update_company(SaveCompany {id:company_id,changes:p});set deliveries=1/0;}
 action stop()"#);
    }
    let mut out = wodget::compile(&source, &fixture::policy()).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.p2Test={actors,request,typed,wireEncode,wireDecode,wireParse,patchChanges,outcomeTable,dispatch,lifetime,abortable};\ntry{\n for(const d of Object.values(program.data))",1);
    out
}
const READY: &str = r#"
const until=async f=>{for(let i=0;i<200;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('P2 timeout');};
const a=p2Test.actors.get('editor'),state=a.config.state,root=document.querySelector('[data-compartment=editor]');
await until(()=>state.loaded.value&&!a.resources.company.pending);
const originalFetch=globalThis.fetch,id=state.company_id.value,patch={name:'Changed'},sleep=ms=>new Promise(r=>setTimeout(r,ms));
const value=n=>state[n].value;
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p2_malformed_replies_are_protocol_failures_without_reclassifying_network_errors() {
    let body = format!(
        "{READY}\n{}",
        r#"
let body='{"name":"\\q"}',status=200,network=false;
globalThis.fetch=async()=>{if(network)throw TypeError('synthetic network outage');return new Response(body,{status,headers:{'content-type':'application/json'}});};
const binding=program.providers.read_company,transport=binding.transport;
for(const mode of ['wire','json']){binding.transport=mode;
 for(const bad of ['{"name":"\\q"}',new Uint8Array([0xff]),new Uint8Array([0xe2,0x82]),'{']){
  body=bad;await p2Test.dispatch(a,'read_probe');const result=value('read_last');expect(result.tag==='Failed'&&result.value.code==='protocol'&&result.value.retry==='never',mode+' malformed reply '+JSON.stringify(result));
 }
 network=true;await p2Test.dispatch(a,'read_probe');const result=value('read_last');expect(result.tag==='Failed'&&result.value.code==='unavailable'&&result.value.retry==='safe',mode+' network classification');network=false;
}
binding.transport=transport;
for(const bad of ['{"id":"\\q"}',new Uint8Array([0xff])]){body=bad;status=200;await p2Test.dispatch(a,'probe',[patch]);expect(value('last').tag==='Unknown','malformed mutation receipt remains unknown');status=403;await p2Test.dispatch(a,'probe',[patch]);expect(value('last').tag==='Failed'&&value('last').value.code==='protocol'&&value('last').value.retry==='never','declared refusal malformed body is protocol failure');}
globalThis.fetch=originalFetch;
"#
    );
    super::run_browser(instrument(true), &body);
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p2_company_presence_concurrent_edits_and_lost_reply() {
    let body = format!(
        "{READY}\n{}",
        r#"
const sent=[];let delay=false,lost=false,release;
globalThis.fetch=async(url,options)=>{const response=await originalFetch(url,options);if(options?.method==='PATCH'){sent.push(JSON.parse(options.body));if(lost)throw Error('lost reply after commit');if(delay)await new Promise(r=>release=r);}return response;};
const edit=(selector,v)=>{const input=root.querySelector(selector);input.value=v;input.dispatchEvent(new Event('input',{bubbles:true}));};
edit('.domain','old.example');root.querySelector('.save').click();await until(()=>!a.actions.save.pending&&sent.length===1);expect(JSON.stringify(sent[0])==='{"domain_name":"old.example"}','only domain sent');
delay=true;edit('.name','First edit');root.querySelector('.save').click();await until(()=>release);edit('.name','Newer edit');release();await until(()=>!a.actions.save.pending);delay=false;
expect(JSON.stringify(sent[1])==='{"name":"First edit"}','one-field name patch');expect(value('draft').name==='Newer edit'&&value('baseline').name==='First edit','in-flight edit preserved');
root.querySelector('.save').click();await until(()=>!a.actions.save.pending&&sent.length===3);
await until(()=>document.querySelector('[data-compartment=observer] .observed').textContent==='Newer edit / old.example');
root.querySelector('.clear').click();root.querySelector('.save').click();await until(()=>!a.actions.save.pending&&sent.length===4);expect(JSON.stringify(sent[3])==='{"domain_name":null}','explicit null clears');
let row=await (await originalFetch('/api/companies/'+id)).json();expect(row.name==='Newer edit'&&row.domain_name===null&&row.employees===84&&row.annual_recurring_revenue==='9999999999999999.99','unmentioned values preserved');
lost=true;edit('.name','Committed without reply');root.querySelector('.save').click();await until(()=>value('uncertain')&&!a.actions.save.pending);expect(root.querySelector('.save').disabled&&value('message').includes('unconfirmed'),'unknown write blocks blind retry');
row=await (await originalFetch('/api/companies/'+id)).json();expect(row.name==='Committed without reply','unknown really applied');expect(sent.length===5,'no automatic replay');
lost=false;root.querySelector('.reload').click();await until(()=>!a.actions.reload.pending&&!value('uncertain'));expect(value('draft').name==='Committed without reply','explicit reconciliation rereads');globalThis.fetch=originalFetch;
"#
    );
    super::run_browser_profile(instrument(false), &body, true, (1440, 1200), false);
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p2_settled_terminal_cases_and_busy_cleanup() {
    let body = format!(
        "{READY}\n{}",
        r#"
let mode='success',calls=0;
globalThis.fetch=async(url,options)=>{if(options?.method!=='PATCH')return originalFetch(url,options);calls++;switch(mode){
case 'success':return new Response(JSON.stringify({id}),{headers:{'content-type':'application/json'}});
case 'denied':return new Response(null,{status:403});
case 'missing':return new Response(null,{status:404});
case 'malformed-refusal':return new Response('garbage',{status:403});
case 'unlisted-refusal':return new Response(null,{status:401});
case 'bad':return new Response('{}',{headers:{'content-type':'application/json'}});
case 'huge':return new Response('x'.repeat(5000),{headers:{'content-type':'application/json'}});
case 'network':throw Error('private server diagnostics');
case 'hang':return new Promise(()=>{});
}};
for(const [m,tag,domain] of [['success','Returned','Saved'],['denied','Returned','Rejected'],['missing','Returned','Missing'],['malformed-refusal','Failed',null],['unlisted-refusal','Unknown',null],['bad','Unknown',null],['huge','Unknown',null],['network','Unknown',null]]){
mode=m;await p2Test.dispatch(a,'probe',[patch]);const result=value('last');expect(result.tag===tag,m+': '+JSON.stringify(result));if(domain)expect(result.value.tag===domain,'typed domain '+m);expect(!a.actions.probe.pending,'busy cleared '+m);expect(!JSON.stringify(result).includes('private server'),'closed error details');}
const receipt=value('last').value.id;await p2Test.dispatch(a,'probe',[patch]);const other=value('last').value.id;
expect(/^local-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(receipt)&&receipt!==other,'opaque receipts are independent nonces, not shared invocation counters');
const before=calls;await p2Test.dispatch(a,'probe',[{}]);expect(value('last').tag==='Failed'&&value('last').value.code==='budget'&&calls===before,'nonempty preflight fails without dispatch');
const uses=a.config.uses;a.config.uses=uses.filter(n=>n!=='update_company');await p2Test.dispatch(a,'probe',[patch]);a.config.uses=uses;
expect(value('last').tag==='Failed'&&value('last').value.code==='denied'&&calls===before,'unendowed settled call cannot reach transport');
const originalTimeout=globalThis.setTimeout;globalThis.setTimeout=(f,ms,...args)=>originalTimeout(f,ms===10000?5:ms,...args);mode='hang';
await p2Test.dispatch(a,'probe',[patch]);globalThis.setTimeout=originalTimeout;
expect(value('last').tag==='Unknown'&&!a.actions.probe.pending,'timeout after dispatch is unknown and releases busy');
mode='success';await p2Test.dispatch(a,'faulty',[patch]);expect(!a.actions.faulty.pending&&a.actions.faulty.failure!==null,'handler fault still releases busy');globalThis.fetch=originalFetch;
"#
    );
    super::run_browser(instrument(true), &body);
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p2_cancel_latest_disposal_and_late_receipts() {
    let body = format!(
        "{READY}\n{}",
        r#"
let held=[],holdGet=false;
globalThis.fetch=(url,options)=>{if(options?.method==='PATCH'||holdGet)return new Promise(resolve=>held.push({resolve,options}));return originalFetch(url,options);};
let pending=p2Test.dispatch(a,'probe',[patch]);await until(()=>held.length===1);await p2Test.dispatch(a,'stop_probe');await pending;expect(value('last').tag==='Unknown'&&!a.actions.probe.pending,'mutation abort is unknown even if transport ignores abort');
const delivered=value('deliveries');held.shift().resolve(new Response(JSON.stringify({id}),{headers:{'content-type':'application/json'}}));await sleep(30);expect(value('deliveries')===delivered,'late receipt does not replay continuation');
holdGet=true;pending=p2Test.dispatch(a,'read_probe');await until(()=>held.length>0);await p2Test.dispatch(a,'stop_probe');await pending;expect(value('read_last').tag==='Cancelled'&&!a.actions.read_probe.pending,'live query cancellation');holdGet=false;for(const h of held.splice(0))h.resolve(await originalFetch('/api/companies/'+id));await sleep(20);
const before=value('deliveries');const first=p2Test.dispatch(a,'probe',[{name:'Old'}]);await until(()=>held.length===1);const second=p2Test.dispatch(a,'probe',[{name:'New'}]);await until(()=>held.length===2);await first;expect(value('deliveries')===before,'latest retires old handler');held[1].resolve(new Response(JSON.stringify({id}),{headers:{'content-type':'application/json'}}));await second;expect(value('deliveries')===before+1,'latest delivers new handler');held[0].resolve(new Response(JSON.stringify({id}),{headers:{'content-type':'application/json'}}));held=[];await sleep(30);
const scope=p2Test.lifetime(),owner={scope,current:()=>scope.live};pending=p2Test.dispatch(a,'probe',[patch],false,owner);await until(()=>held.length===1);const deliveries=value('deliveries');scope.dispose();await pending;expect(value('deliveries')===deliveries&&!a.actions.probe.pending,'disposal retires and releases busy');held[0].resolve(new Response(JSON.stringify({id}),{headers:{'content-type':'application/json'}}));await sleep(30);expect(value('deliveries')===deliveries,'disposed owner never resumes');globalThis.fetch=originalFetch;
"#
    );
    super::run_browser(instrument(true), &body);
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p2_patch_runtime_and_rust_agree() {
    let p = wodget::parser::parse(fixture::SOURCE).unwrap();
    let before = serde_json::json!({"name":"A","domain_name":"old","annual_recurring_revenue":"9999999999999999.99"});
    let after = serde_json::json!({"name":"A","domain_name":null,"annual_recurring_revenue":"9999999999999999.99"});
    let expected = wodget::values::patches::changes(
        &p,
        &wodget::ast::Type::Record("CompanyEdit".into()),
        &serde_json::from_value(before.clone()).unwrap(),
        &serde_json::from_value(after.clone()).unwrap(),
    )
    .unwrap();
    let body = format!(
        "{READY}\nconst before={before},after={after},expected={};\n{}",
        serde_json::to_string(&expected).unwrap(),
        r#"
const delta=p2Test.patchChanges({record:'CompanyEdit'},before,after);expect(JSON.stringify(delta)===JSON.stringify(expected),'structural presence parity');const t={patch:{record:'CompanyEdit'}};
for(const v of [{},{name:'A'},{domain_name:null},{annual_recurring_revenue:'9999999999999999.99'}]){const raw=p2Test.wireEncode(v,t);expect(JSON.stringify(p2Test.wireDecode(p2Test.wireParse(raw),t))===JSON.stringify(v),'patch roundtrip');}
for(const raw of ['{"name":null}','{"id":"x"}','{"domain_name":1}','{"name":"a","name":"b"}']){let rejected=false;try{p2Test.wireDecode(p2Test.wireParse(raw),t);}catch{rejected=true;}expect(rejected,'bad patch '+raw);}
expect(p2Test.outcomeTable.length===16&&p2Test.outcomeTable[13]==='Unknown'&&p2Test.outcomeTable[5]==='Cancelled','shared Rust outcome table');
let listener=null;const signal={aborted:false,addEventListener:(n,f)=>listener=f,removeEventListener:()=>listener=null};
const cancelled=p2Test.abortable(new Promise(()=>{}),signal).catch(e=>e.code);listener();expect(await cancelled==='CANCELLED'&&listener===null,'abort releases listener even if IO never settles');
signal.aborted=true;expect(await p2Test.abortable(Promise.reject(Error('late IO')),signal).catch(e=>e.code)==='CANCELLED','already aborted race observes late IO rejection');
"#
    );
    super::run_browser(instrument(false), &body);
}
