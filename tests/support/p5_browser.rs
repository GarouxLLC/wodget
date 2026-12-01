use wodget::{artifacts::Artifacts, check::Policy};
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p5_invalidation_reloads_admitted_falsy_inputs() {
    let cases = [
        ("Empty", "text", "\"\"", serde_json::json!("text")),
        ("Zero", "number", "0", serde_json::json!("number")),
        ("False", "bool", "false", serde_json::json!("bool")),
        (
            "Sentinel",
            "text",
            "\"api.invalidateQuery(\"",
            serde_json::json!("text"),
        ),
        (
            "Null",
            "option<text>",
            "null",
            serde_json::json!({"option":"text"}),
        ),
    ];
    let mut source = String::from("app \"Falsy inputs\" {layout grid;");
    let mut resources = String::new();
    let mut statements = String::new();
    let mut operations = serde_json::Map::new();
    let mut providers = serde_json::Map::new();
    let mut names = vec![];
    for (name, ty, value, wire_type) in cases {
        source.push_str(&format!("querydef {name}(input:{ty})->text {{requires read:query({ty})->text;request read(input);}} capability {name} query({ty})->text;"));
        resources.push_str(&format!("resource r{name}:text=use {name}({value}){{bind read={name};cache {{entries:2;max_bytes:4096;stale_ms:10000;}}}};"));
        let predicate = if name == "Sentinel" {
            "input==\"api.invalidateQuery(\""
        } else {
            "true"
        };
        statements.push_str(&format!(
            "invalidate {name} where (input,result)=>{predicate};"
        ));
        names.push(name);
        operations.insert(
            name.into(),
            serde_json::json!({"kind":"query","input":wire_type,"output":"text","binding":name}),
        );
        providers.insert(
            name.into(),
            serde_json::json!({"transport":"json","path":format!("/demo-api/echo_{name}")}),
        );
    }
    source.push_str(&format!("actor a {{uses {};{resources}action again(){{{statements}}}view {{<button on:click={{again()}}>Again</button>}}}}}}",names.join(",")));
    let policy:Policy=serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"a":{"reads":[],"uses":names}},"operations":operations,"providers":providers})).unwrap();
    let mut out = wodget::compile(&source, &policy).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))",r#"globalThis.p5Test={actors,dispatch};globalThis.echoCalls=0;const echoFetch=globalThis.fetch;globalThis.fetch=(url,options)=>String(url).startsWith('/demo-api/echo_')?Promise.resolve(new Response(JSON.stringify('result-'+(++echoCalls)),{headers:{'content-type':'application/json'}})):echoFetch(url,options);
try{
 for(const d of Object.values(program.data))"#,1);
    super::run_browser(
        out,
        r#"
const a=p5Test.actors.get('a');const ready=()=>Object.values(a.resources).every(r=>r.status==='ready');for(let i=0;i<300&&!ready();i++)await new Promise(r=>setTimeout(r,10));expect(ready()&&echoCalls===5,'five admitted primitive inputs loaded');
await p5Test.dispatch(a,'again',[]);for(let i=0;i<300&&(!ready()||echoCalls<10);i++)await new Promise(r=>setTimeout(r,10));expect(ready()&&echoCalls===10,'invalidation restarts falsy inputs and preserves literal API-like text');
"#,
    );
}
fn fixture() -> Artifacts {
    fixture_source(include_str!("../../examples/p5-company.wodget"))
}
fn fixture_source(source: &str) -> Artifacts {
    let p: Policy =
        serde_json::from_str(include_str!("../../examples/p5-company-policy.json")).unwrap();
    let mut out = wodget::compile(source, &p).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.p5Test={actors,dispatch,setState,flushResources,resourceRead,queryCommand,queryMerge,queryRetire,invalidateQuery,retireAll:()=>{for(const a of actors.values()){a.live=false;a.lifetime.dispose();}}};\ntry{\n for(const d of Object.values(program.data))",1);
    out
}
const READY: &str = r#"
const until=async f=>{for(let i=0;i<400;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('P5 timeout');};
const a=p5Test.actors.get('crm'),r=a.resources,root=document.querySelector('[data-compartment=crm]'),read=(name,member)=>p5Test.resourceRead(a,name,member);
const set=(name,value)=>{p5Test.setState(a,[name],value);p5Test.flushResources(a);};
await until(()=>r.companies.status==='ready'&&r.picker.status==='ready'&&r.board.status==='ready'&&r.notes.status==='ready'&&r.tasks.status==='error');
const originalFetch=globalThis.fetch;
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p5_family_inactive_phases_and_cancelled_append_are_consistent() {
    let source=include_str!("../../examples/p5-company.wodget")
      .replace("  resource family board:","  state family_enabled:bool=true;state company_enabled:bool=true;resource family board:")
      .replace("  };\n  resource notes:","  } watch company.data when family_enabled;\n  resource notes:")
      .replace("} watch refresh_key;","} watch refresh_key when company_enabled;")
      .replace("  action reload()","  action stop(){cancel companies;}action reload()");
    assert!(source.contains("watch company.data when family_enabled"));
    super::run_browser(
        fixture_source(&source),
        &format!(
            "{READY}\n{}",
            r#"
set('family_enabled',false);expect(r.board.status==='idle'&&!r.board.complete&&r.board.members.size===0,'disabled family stays idle');set('family_enabled',true);await until(()=>r.board.status==='ready');
await p5Test.dispatch(a,'choose',['missing']);await until(()=>r.company.status==='error');expect(r.board.status==='waiting'&&!r.board.complete&&r.board.members.size===0,'blocked family stays waiting');await p5Test.dispatch(a,'choose',['c1']);await until(()=>r.board.status==='ready');
let release;globalThis.fetch=async(url,options)=>{const response=await originalFetch(url,options);if(String(url).includes('p5_companies')&&JSON.parse(options.body).cursor)await new Promise(r=>release=r);return response;};
await p5Test.dispatch(a,'more_companies',[]);await until(()=>release);await p5Test.dispatch(a,'stop',[]);expect(r.companies.status==='cancelled'&&!r.companies.pending&&!r.companies.appending&&read('companies','settled').tag==='Cancelled','cancel clears active append phase');release();await new Promise(r=>setTimeout(r,20));expect(!r.companies.appending&&r.companies.data.items.length===2,'retired append cannot restore flags or rows');
await p5Test.dispatch(a,'reload',[]);await until(()=>r.companies.status==='ready');release=null;await p5Test.dispatch(a,'more_companies',[]);await until(()=>release);set('company_enabled',false);expect(r.companies.status==='idle'&&!r.companies.pending&&!r.companies.appending,'disable during append clears phase');release();globalThis.fetch=originalFetch;
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p5_cached_initializers_and_settled_dependency_edges() {
    let source=include_str!("../../examples/p5-company.wodget")
      .replace("resource company:Row=use CompanyQuery(Key {id:selected}){bind read=company_read;};", "state hydrated:text=\"\";action hydrate(value:Row){set hydrated=value.label;}resource company:Row=use CompanyQuery(Key {id:selected}){bind read=company_read;cache {entries:2;max_bytes:4096;stale_ms:15000;}} ready hydrate;")
      .replace("derive note_status:text", "resource after_failure:Page=notes_page(Query {search:summary(tasks.settled),stage:\"\",sort:\"asc\",cursor:null,limit:2}) when tasks.status==\"error\";derive note_status:text");
    super::run_browser(
        fixture_source(&source),
        &format!(
            "{READY}\n{}",
            r#"
await until(()=>r.after_failure.status==='ready');expect(read('tasks','settled').tag==='Failed','settled dependency does not require successful sibling data');
let calls=0;globalThis.fetch=async(url,options)=>{if(String(url).endsWith('p5_company'))calls++;return originalFetch(url,options);};
await p5Test.dispatch(a,'choose',['c2']);await until(()=>a.config.state.hydrated.value==='Beacon Works'&&r.tasks.status==='ready');
await p5Test.dispatch(a,'choose',['c1']);await until(()=>a.config.state.hydrated.value==='Aster Labs'&&r.tasks.status==='error');expect(calls===1,'cache hit runs its ready initializer');
globalThis.fetch=originalFetch;
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p5_cache_budget_failure_is_visible_without_accepting_rows() {
    let source = include_str!("../../examples/p5-company.wodget").replacen(
        "max_bytes:131072",
        "max_bytes:1",
        1,
    );
    super::run_browser(
        fixture_source(&source),
        r#"
const a=p5Test.actors.get('crm');for(let i=0;i<300&&a.resources.companies.status!=='error';i++)await new Promise(r=>setTimeout(r,10));
const r=a.resources.companies;expect(r.status==='error'&&r.data===null&&(!r.cache||r.cache.size===0),'cache allocation failure rejects before acceptance');expect(p5Test.resourceRead(a,'companies','settled').value.code==='budget','budget failure exposed');
"#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p5_cursor_picker_stages_partial_timeline_and_caps() {
    super::run_browser(
        fixture(),
        &format!(
            "{READY}\n{}",
            r#"
expect(root.querySelectorAll('.column').length===6,'six keyed stages rendered');expect(read('notes','settled').tag==='Ready'&&read('tasks','settled').tag==='Failed','partial timeline settles independently');
let calls=0;globalThis.fetch=async(url,options)=>{if(String(url).includes('p5_companies'))calls++;return originalFetch(url,options);};
await p5Test.dispatch(a,'more_companies',[]);await p5Test.dispatch(a,'more_companies',[]);await until(()=>r.companies.data.items.length===4&&!r.companies.pending);expect(calls===1,'concurrent append coalesces');
await p5Test.dispatch(a,'more_companies',[]);await until(()=>r.companies.data.items.length===6&&!r.companies.pending);expect(r.companies.capped&&!r.companies.complete&&root.textContent.includes('Display limit reached'),'cap visible, not end of data');
await p5Test.dispatch(a,'more_companies',[]);expect(calls===2,'cap cannot dispatch another append');
set('search','Aster');await until(()=>r.companies.status==='ready'&&r.companies.data.items.length===1);expect(r.companies.pages===1&&r.companies.complete,'filter resets cursor');
set('search','');await until(()=>r.companies.status==='ready'&&r.companies.data.items.length===6);expect(calls===3,'cache restores accepted bounded sequence');
await p5Test.dispatch(a,'more_stage',['new']);await until(()=>r.board.members.get('new').data.items.length===4);expect(r.board.members.get('won').data.items.length===2,'independent stage pagination');
await p5Test.dispatch(a,'more_people',[]);await until(()=>r.picker.data.items.length===4);expect(r.picker.complete,'relationship picker pages');
await p5Test.dispatch(a,'choose_person',['p2']);await until(()=>r.person.status==='ready'&&r.person.data.id==='p2');set('picker_search','Maya');await until(()=>r.picker.status==='ready'&&r.picker.data.items.length===1);expect(r.person.data.label==='Theo Grant','selected relationship label survives search-page replacement');
await p5Test.dispatch(a,'choose_person',['missing']);await until(()=>r.person.status==='error');expect(root.textContent.includes('Unknown person (missing)'),'missing relationship label has explicit fallback');
await p5Test.dispatch(a,'choose',['c2']);await until(()=>r.tasks.status==='ready'&&r.notes.status==='ready');expect(r.tasks.data.items[0].id==='c2-task','timeline generation follows successful main record');
await p5Test.dispatch(a,'choose',['missing']);await until(()=>r.company.status==='error');expect(r.notes.status==='idle'||r.notes.status==='waiting','timeline gated after missing main record');expect(root.textContent.includes('Unknown company'),'missing label fallback');globalThis.fetch=originalFetch;
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p5_stale_arrivals_invalidation_retry_and_cursor_protocol() {
    super::run_browser(
        fixture(),
        &format!(
            "{READY}\n{}",
            r#"
let release,hold=false,mode='',calls=0;
globalThis.fetch=async(url,options)=>{const response=await originalFetch(url,options);if(!String(url).includes('p5_companies'))return response;calls++;const arg=JSON.parse(options.body);if(hold)await new Promise(r=>release=r);if(mode==='fail'&&arg.cursor)return new Response('{}',{status:503});if(mode==='loop'&&arg.cursor){const page=await response.json();page.next=arg.cursor;page.more=true;return new Response(JSON.stringify(page),{headers:{'content-type':'application/json'}});}if(mode==='duplicate'&&arg.cursor){const page=await response.json();page.items=[page.items[0],page.items[0]];return new Response(JSON.stringify(page),{headers:{'content-type':'application/json'}});}return response;};
mode='fail';await p5Test.dispatch(a,'more_companies',[]);await until(()=>r.companies.status==='error');expect(r.companies.data.items.length===2&&r.companies.next==='cursor-one','append failure retains accepted pages and retry cursor');
mode='';await p5Test.dispatch(a,'more_companies',[]);await until(()=>r.companies.status==='ready'&&r.companies.data.items.length===4);
await p5Test.dispatch(a,'reconcile',[]);await until(()=>r.companies.status==='ready'&&r.companies.data.items.length===2);expect(r.companies.pages===1,'targeted invalidation resets the chain');
mode='loop';await p5Test.dispatch(a,'more_companies',[]);await until(()=>r.companies.status==='error');expect(read('companies','settled').value.code==='protocol'&&r.companies.data.items.length===2,'cursor loop rejected atomically');
mode='duplicate';await p5Test.dispatch(a,'more_companies',[]);await until(()=>r.companies.status==='error');expect(r.companies.data.items.length===2,'duplicate within page rejected');
mode='';hold=true;await p5Test.dispatch(a,'more_companies',[]);await until(()=>release);hold=false;set('search','Beacon');await until(()=>r.companies.status==='ready');release();await new Promise(r=>setTimeout(r,30));expect(r.companies.data.items.length===1&&r.companies.data.items[0].label==='Beacon Works','late append cannot enter changed filter');globalThis.fetch=originalFetch;
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p5_family_admission_removal_cache_identity_and_budget() {
    super::run_browser(
        fixture(),
        &format!(
            "{READY}\n{}",
            r#"
const old=r.board.members.get('new');let release;
globalThis.fetch=async(url,options)=>{const response=await originalFetch(url,options);if(String(url).includes('p5_stages')&&JSON.parse(options.body).stage==='new')await new Promise(r=>release=r);return response;};
await p5Test.dispatch(a,'more_stage',['new']);await until(()=>release);set('stages',['won','lost']);expect(r.board.members.size===2&&!r.board.members.has('new'),'removed key retired');release();await new Promise(r=>setTimeout(r,30));expect(old.data.items.length===2,'late removed-key response discarded');globalThis.fetch=originalFetch;
set('stages',['won','won']);expect(r.board.status==='error'&&r.board.members.size===0,'duplicate set rejects before issuing requests and retires old generation');
set('stages',['new','won']);await until(()=>r.board.status==='ready');expect(r.board.members.size===2,'family recovers after rejection');
let companies=0;globalThis.fetch=async(url,options)=>{if(String(url).includes('p5_companies'))companies++;return originalFetch(url,options);};
set('sorting','desc');await until(()=>r.companies.status==='ready'&&r.companies.data.items[0].label==='Harbor Data');expect(companies===1,'complete arguments change identity');
set('refresh_key',1);await until(()=>r.companies.status==='ready');expect(companies===2,'watch changes identity');
for(const search of ['Aster','Beacon','Cedar','Delta','Ember']){set('search',search);await until(()=>r.companies.status==='ready');}expect(r.companies.cache.size<=4,'inactive cache entries evicted');
const merged=p5Test.queryMerge([{id:'a',label:'old'},{id:'b',label:'B'}],[{id:'a',label:'new'},{id:'c',label:'C'}],'id',3,1000);expect(merged[0].label==='new'&&merged[1].id==='b'&&merged[2].id==='c','stable first position latest value');
globalThis.fetch=originalFetch;p5Test.retireAll();expect(!a.live&&r.companies.cache.size===0&&r.board.members.size===0,'authority retirement clears cache and families');
"#
        ),
    );
}
