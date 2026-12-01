use std::path::Path;
use wodget::{
    check::{self, Policy},
    source_files,
};
fn fixture() -> wodget::artifacts::Artifacts {
    let linked = source_files::load(Path::new("examples/crm-board/app.wodget"), None).unwrap();
    let p: Policy =
        serde_json::from_str(include_str!("../../examples/crm-board/policy.json")).unwrap();
    let mut out = wodget::web::emit(&check::check(&linked.program, &p).unwrap());
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.p8Test={actors,dispatch,resourceRead};\ntry{\n for(const d of Object.values(program.data))",1);
    out
}
const READY: &str = r#"
const until=async(f,m='P8 timeout')=>{for(let i=0;i<400;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error(m);};
const a=p8Test.actors.get('board'),state=a.config.state;
const entries=()=>p8Test.resourceRead(a,'columns','entries'),ready=()=>entries().length===6&&entries().every(e=>e.status==='ready'),log=()=>state.log.value;
await until(ready);
const cards=stage=>entries().find(e=>e.key===stage).data.items;
const ids=stage=>[...document.querySelector('[aria-label="'+stage+' column"]').querySelectorAll('[data-drag-source]')].map(n=>n.dataset.dragSource);
const originalFetch=globalThis.fetch;
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p8_column_drop_is_stage_only_sorted_and_same_column_is_noop() {
    super::run_browser(
        fixture(),
        &format!(
            "{READY}\n{}",
            r#"
const card=cards('new')[0];let calls=0,release,body;
globalThis.fetch=async(url,options)=>{if(url==='/demo-api/p8_move'){calls++;body=JSON.parse(options.body);await new Promise(r=>release=r);}return originalFetch(url,options);};
await p8Test.dispatch(a,'relocate',[card,'new']);expect(calls===0,'same-column drop is no-op');
const action=p8Test.dispatch(a,'relocate',[card,'screening']);await until(()=>release&&log().length===1);
expect(body.id===card.id&&Object.keys(body).sort().join(',')==='changes,id'&&JSON.stringify(body.changes)===JSON.stringify({stage:'screening'}),'exact one-field patch with no ordering arguments');
await until(()=>ids('screening')[0]===card.id&&!ids('new').includes(card.id));expect(ids('screening')[0]===card.id&&!ids('new').includes(card.id),'optimistic sorted move');
expect(!document.querySelector('.verify')&&!document.querySelector('.editor'),'ordering and versioned editor requirements removed');
release();await action;await until(ready);expect(ids('screening')[0]===card.id,'canonical stage read');expect(!document.querySelector('.intent')?.textContent,'saved projection retires after refreshed lists');
globalThis.fetch=originalFetch;await p8Test.dispatch(a,'refresh_all');await until(ready);expect(ids('screening')[0]===card.id,'stage survives ordinary reload');
const same=cards('screening')[0];await p8Test.dispatch(a,'relocate',[same,'screening']);expect(calls===1,'same-column rerelease never writes');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p8_unknown_and_refusal_keep_separate_projections() {
    super::run_browser(
        fixture(),
        &format!(
            "{READY}\n{}",
            r#"
const card=cards('new')[0];let calls=0;globalThis.fetch=async(url,options)=>{if(url==='/demo-api/p8_move'){calls++;await originalFetch(url,options);throw Error('lost after commit');}return originalFetch(url,options);};
await p8Test.dispatch(a,'relocate',[card,'screening']);await until(ready);expect(log().length===1&&log()[0].status==='unknown','lost reply is not rollback');
await p8Test.dispatch(a,'refresh_all');await until(ready);expect(log()[0].status==='unknown','reread cannot acknowledge unknown');
await p8Test.dispatch(a,'relocate',[{...card,stage:'screening'},'new']);expect(calls===1,'unknown entity cannot retry');
globalThis.fetch=async(url,options)=>url==='/demo-api/p8_move'?new Response(JSON.stringify({tag:'Denied',value:null})):originalFetch(url,options);
const another=cards('new')[0];await p8Test.dispatch(a,'relocate',[another,'meeting']);await until(ready);
expect(log().length===1&&log()[0].card.id===card.id,'other refusal preserves unknown');await until(()=>ids('new').includes(another.id));expect(ids('new').includes(another.id),'known refusal restores source');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p8_saved_projection_survives_failed_refresh_and_accepts_later_writer() {
    super::run_browser(
        fixture(),
        &format!(
            "{READY}\n{}",
            r#"
const card=cards('new')[0];let saved=false;globalThis.fetch=async(url,options)=>{if(url==='/demo-api/p8_move'){const r=await originalFetch(url,options);saved=true;return r;}if(url==='/demo-api/p8_page'&&saved)return new Response('',{status:503});return originalFetch(url,options);};
await p8Test.dispatch(a,'relocate',[card,'screening']);await until(()=>entries().every(e=>e.status==='error'));
await until(()=>ids('screening').includes(card.id));expect(log()[0].status==='saved'&&ids('screening').includes(card.id),'failed read retains acknowledged projection');
globalThis.fetch=originalFetch;await originalFetch('/demo-api/p8_move',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({id:card.id,changes:{stage:'meeting'}})});
await p8Test.dispatch(a,'refresh_all');await until(ready);await until(()=>ids('meeting').includes(card.id)&&!ids('screening').includes(card.id));expect(ids('meeting').includes(card.id)&&!ids('screening').includes(card.id),'later writer becomes canonical without version claim');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p8_native_drag_and_reduced_motion() {
    super::run_browser_profile(
        fixture(),
        &format!(
            "{READY}\n{}",
            r#"
const key=async value=>{document.documentElement.dataset.testKey=value;await until(()=>!document.documentElement.dataset.testKey);};
let release;globalThis.fetch=async(url,options)=>{if(url==='/demo-api/p8_move')await new Promise(r=>release=r);return originalFetch(url,options);};
const card=cards('new')[0];document.querySelector('[aria-label="new column"] .handle').focus();await key('Space');await key('ArrowRight');await key('Space');await until(()=>release);
await until(()=>ids('meeting').includes(card.id));expect(ids('meeting').includes(card.id),'native cross-column drop');release();await until(()=>!a.actions.relocate.pending&&ready());
document.documentElement.dataset.testMotion='reduce';await until(()=>!document.documentElement.dataset.testMotion);expect(matchMedia('(prefers-reduced-motion: reduce)').matches,'reduced motion active');
let animations=0;const animate=Element.prototype.animate;Element.prototype.animate=function(...args){animations++;return animate.apply(this,args);};
release=null;document.querySelector('[aria-label="new column"] .handle').focus();await key('Space');await key('ArrowRight');await key('Space');await until(()=>release);release();await until(()=>!a.actions.relocate.pending&&ready());expect(animations===0,'reduced motion skips layout animation');Element.prototype.animate=animate;
"#
        ),
        true,
        (1440, 1000),
        false,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p8_company_label_budget_preserves_every_card_relationship() {
    let mut out = fixture();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("globalThis.p8Test=",r#"const p8Fetch=globalThis.fetch;globalThis.fetch=async(url,options)=>{const response=await p8Fetch(url,options);if(url==='/demo-api/p8_page'){const q=JSON.parse(options.body),data=await response.json(),n=q.cursor===null?0:Number(q.cursor.replace('offset:',''));const stage=['new','screening','meeting','proposal','customer','lost'].indexOf(q.stage);return new Response(JSON.stringify({items:[0,1].map(j=>({...data.items[0],id:'00000000-0000-4000-8000-'+String(800000+stage*10+n+j).padStart(12,'0'),company_id:'00000000-0000-4000-8000-'+String(900000+stage*10+n+j).padStart(12,'0')})),next_cursor:n<4?'offset:'+String(n+2):null,has_more:n<4}));}return response;};globalThis.p8Test="#,1);
    // Always obtain a valid template independently of the synthetic continuation.
    *js=js.replace("const response=await p8Fetch(url,options);if(url==='/demo-api/p8_page')","const response=await p8Fetch(url,url==='/demo-api/p8_page'?{...options,body:JSON.stringify({...JSON.parse(options.body),cursor:null})}:options);if(url==='/demo-api/p8_page')");
    super::run_browser(
        out,
        &format!(
            "{READY}\n{}",
            r#"
for(let round=0;round<2;round++)for(const stage of ['new','screening','meeting','proposal','customer','lost']){await p8Test.dispatch(a,'more',[stage]);await until(()=>entries().find(e=>e.key===stage).status==='ready');}
await until(()=>p8Test.resourceRead(a,'companies','entries').length===32);
expect(document.querySelectorAll('.card').length===36,'36 cards loaded');expect([...document.querySelectorAll('.card')].every(c=>c.querySelector('.company-fallback').textContent.includes('Company ID:')),'every card retains relationship identity');expect(document.querySelector('.label-limit').textContent.includes('32'),'cap is visible');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p8_intent_library_reused_by_chat_and_map() {
    let linked = source_files::load(Path::new("examples/intent-playground.wodget"), None).unwrap();
    let p: Policy =
        serde_json::from_str(include_str!("../../examples/intent-playground-policy.json")).unwrap();
    super::run_browser(
        wodget::web::emit(&check::check(&linked.program, &p).unwrap()),
        r#"
document.querySelector('.send').click();document.querySelector('.delivered').click();expect(document.querySelector('[data-compartment=chat]').textContent.includes('applied'),'chat acknowledged');document.querySelector('.history').click();expect(!document.querySelector('[data-compartment=chat] li'),'history confirms chat');
document.querySelector('.annotate').click();document.querySelector('.lost').click();document.querySelector('.reread').click();expect(document.querySelector('[data-compartment=map] li').textContent.includes('unknown'),'map reread cannot confirm unknown');
"#,
    );
}

// Generic optional revision checking remains supported, but the stage-only board
// deliberately does not require a server revision.
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p8_optional_cursor_revision_remains_an_independent_language_feature() {
    let source = include_str!("../../examples/crm-board/app.wodget")
        .replace("record Page{items:", "record Page{revision:text;items:")
        .replace(
            "Page{items:[]",
            "Page{revision:\"a\";items:[]".replace(';', ",").as_str(),
        )
        .replace("more:has_more;", "more:has_more;revision:revision;");
    let mut policy: Policy =
        serde_json::from_str(include_str!("../../examples/crm-board/policy.json")).unwrap();
    policy
        .records
        .get_mut("Page")
        .unwrap()
        .insert("revision".into(), wodget::ast::Type::Text);
    let mut out = wodget::compile(&source, &policy).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js = js.replacen("try{\n for(const d of Object.values(program.data))",r#"const revisionFetch=globalThis.fetch;globalThis.fetch=async(url,options)=>{const r=await revisionFetch(url,options);if(url==='/demo-api/p8_page'){const body=await r.json();body.revision=JSON.parse(options.body).cursor?'b':'a';return new Response(JSON.stringify(body));}return r;};globalThis.p8Test={actors,dispatch,resourceRead};
try{
 for(const d of Object.values(program.data))"#,1);
    super::run_browser(
        out,
        &format!(
            "{READY}\n{}",
            r#"
const old=JSON.stringify(cards('new'));await p8Test.dispatch(a,'more',['new']);await until(()=>entries().find(e=>e.key==='new').status==='error');expect(JSON.stringify(cards('new'))===old,'optional revision rejects mixed continuation without losing accepted rows');expect(a.resources.columns.members.get('new').failure.code==='CURSOR_REVISION','revision failure code');
"#
        ),
    );
}
