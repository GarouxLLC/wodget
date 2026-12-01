use wodget::{
    artifacts::Artifacts,
    backends::web,
    check::{self, Policy},
    source_files,
};
fn example() -> Artifacts {
    let linked =
        source_files::load(std::path::Path::new("examples/crm-app/app.wodget"), None).unwrap();
    let p: Policy =
        serde_json::from_str(include_str!("../../examples/crm-app/policy.json")).unwrap();
    let mut out = web::emit(&check::check(&linked.program, &p).unwrap());
    let js = out.files.get_mut("app.js").unwrap();
    *js = js.replacen(
        "try{\n for(const d of Object.values(program.data))",
        "globalThis.p7Test={actors,dispatch,data:program.data,formOp};\ntry{\n for(const d of Object.values(program.data))",
        1,
    );
    out
}
const SETUP: &str = r#"
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('timed out '+f+' '+document.body.innerText.slice(-1800));};
await wait(()=>document.documentElement.dataset.ready==='true');
const root=name=>document.querySelector('[data-compartment='+name+']'),q=(name,s)=>root(name).querySelector(s),a=name=>p7Test.actors.get(name);
const input=(name,s,value)=>{const el=q(name,s);el.value=value;el.dispatchEvent(new Event('input',{bubbles:true}));};
await wait(()=>a("workspace_member").config.state.found.value!==null&&!a("workspace_member").actions.bootstrap.pending);
const go=async name=>{[...root('shell').querySelectorAll('a')].find(el=>el.textContent===name).click();await wait(()=>q(name==='companies'?'company':name==='people'?'person':name==='members'?'workspace_member':name==='favorites'?'favorite':name==='notes'?'note':name==='tasks'?'task':'opportunity','h1'));};
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_entity_forms_search_timeline_and_bulk_undo() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));
q('company','.open').click();await wait(()=>q('company','dialog').open&&q('company','.edit-name').value.startsWith('Aster'));
input('company','.edit-name','Edited company');q('company','.save').click();await wait(()=>q('company','dialog').textContent.includes('Saved;'));
[...q('company','dialog').querySelectorAll('nav button')].find(b=>b.textContent==='Timeline').click();await wait(()=>q('company','.timeline-event'));
q('company','.close').click();await wait(()=>!q('company','dialog').open);
q('company','tbody input').click();q('company','.bulk-delete').click();await wait(()=>q('company','.batch-report').textContent.includes('Acknowledged'));
expect(a('company').config.state.undo_ids.value.length===1,'only acknowledged deletion eligible');q('company','.undo').click();await wait(()=>a('company').config.state.undo_ids.value.length===0);
for(const name of ['people','opportunities','notes','tasks','favorites']){await go(name);const n={people:'person',opportunities:'opportunity',notes:'note',tasks:'task',favorites:'favorite'}[name];await wait(()=>q(n,'tbody tr'));}
await go('members');await wait(()=>root('workspace_member').textContent.includes('Aster'));q('workspace_member','.register').click();await wait(()=>root('workspace_member').textContent.includes('Already registered'));
input('search','.global-search','aster');await wait(()=>q('search','.search-hit'));expect(root('search').querySelectorAll('.search-hit').length<=15,'search bounded per kind');
q('search','.search-hit').click();await wait(()=>q('company','dialog').open);
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_bulk_refusal_stops_and_undo_only_restores_acknowledged_items() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>root('company').querySelectorAll('tbody tr').length===3);
for(const el of root('company').querySelectorAll('tbody input'))el.click();
const fetchOriginal=globalThis.fetch;let deletes=0,restores=0;
globalThis.fetch=async(url,options)=>{if(String(url)==='/demo-api/p7_delete_company'&&++deletes===2)return new Response(JSON.stringify({tag:'Denied',value:null}),{headers:{'content-type':'application/json'}});if(String(url)==='/demo-api/p7_restore_company')restores++;return fetchOriginal(url,options);};
q('company','.bulk-delete').click();await wait(()=>!a('company').actions.bulk_delete.pending&&a('company').config.state.reports.value.length===3);
const reports=a('company').config.state.reports.value;expect(reports.map(r=>r.tag).join(',')==='Done,Refused,NotStarted','per item refusal and suffix');expect(deletes===2,'stop first refusal');
q('company','.undo').click();await wait(()=>restores===1&&!a('company').actions.undo.pending);expect(restores===1&&a('company').config.state.undo_ids.value.length===0,'undo only receipt IDs');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_unknown_write_and_partial_search_are_explicit() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));const fetchOriginal=globalThis.fetch;let deletes=0;
globalThis.fetch=async(url,options)=>{if(String(url)==='/demo-api/p7_delete_company'){deletes++;throw new TypeError('connection lost');}if(String(url)==='/demo-api/p7_list_people')return new Response('{}',{status:403});return fetchOriginal(url,options);};
for(const el of root('company').querySelectorAll('tbody input'))el.click();q('company','.bulk-delete').click();await wait(()=>a('company').config.state.uncertain.value);
expect(deletes===1&&a('company').config.state.undo_ids.value.length===0,'unknown is never retried or offered for Undo');expect(q('company','.bulk-delete').disabled,'unknown locks writes pending reconciliation');
input('search','.global-search','aster');await wait(()=>root('search').textContent.includes('Partial results'));expect(!!q('search','.search-hit'),'successful legs retained');
input('company','.filter-employees_gte','invalid');await wait(()=>q('company','.filter-error'));expect(!a('company').resources.rows.pending,'invalid filter never widens query');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_review_record_switch_never_applies_another_records_draft() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>root('company').querySelectorAll('.open').length===3);q('company','.open').click();await wait(()=>q('company','.edit-name').value==='Aster 3');
input('company','.edit-name','Unsaved A');q('company','.close').click();await wait(()=>!q('company','dialog').open);root('company').querySelectorAll('.open')[1].click();await wait(()=>q('company','dialog').open);
expect(q('company','.save').disabled,'ownership checked immediately before new read');await new Promise(r=>setTimeout(r,70));expect(q('company','.edit-name').value==='Unsaved A','dirty old draft retained');expect(q('company','.save').disabled,'cannot write A draft into B');
q('company','.discard').click();await wait(()=>q('company','.edit-name').value==='Aster 2');input('company','.edit-name','Updated B');q('company','.save').click();await wait(()=>q('company','dialog').textContent.includes('Saved;'));
q('company','.close').click();await wait(()=>!q('company','dialog').open);q('company','.new').click();await wait(()=>q('company','dialog').open);input('company','.edit-name','Unsaved new');q('company','.close').click();await wait(()=>!q('company','dialog').open);
input('search','.global-search','Aster');await wait(()=>q('search','.search-hit'));q('search','.search-hit').click();await wait(()=>q('company','dialog').open);expect(q('company','.save').disabled,'search cannot inherit New mode');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_review_long_notes_and_current_member_favorites() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>root('saved').querySelector('.saved-link'));await go('notes');await wait(()=>q('note','tbody tr'));q('note','.open').click();await wait(()=>q('note','dialog').open&&q('note','.edit-title').value.startsWith('Aster'));
input('note','.edit-body','漢'.repeat(100000));q('note','.save').click();await wait(()=>q('note','dialog').textContent.includes('Saved;'));expect(a('note').config.state.editor.value.baseline.body.length===100000,'max admitted long text round trips');q('note','.close').click();await wait(()=>!q('note','dialog').open);
await go('companies');await wait(()=>q('company','tbody tr'));q('company','.open').click();await wait(()=>q('company','.favorite-toggle')&&!q('company','.favorite-toggle').disabled);input('company','.edit-name','漢'.repeat(2000));q('company','.save').click();await wait(()=>q('company','dialog').textContent.includes('Saved;'));expect(a('company').config.state.editor.value.baseline.name.length===2000,'full UTF-16 text field budget');await wait(()=>!q('company','.favorite-toggle').disabled);q('company','.favorite-toggle').click();await wait(()=>q('company','.favorite-toggle').textContent==='Remove favorite'&&!q('company','.favorite-toggle').disabled);q('company','.favorite-toggle').click();await wait(()=>q('company','.favorite-toggle').textContent==='Add favorite');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_review_total_search_failure_and_missing_main_record() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));const fetchOriginal=globalThis.fetch;
globalThis.fetch=(url,options)=>{if(['/demo-api/p7_list_companies','/demo-api/p7_list_people','/demo-api/p7_list_opportunities','/demo-api/p7_get_company'].includes(String(url)))return Promise.resolve(new Response('{}',{status:403}));return fetchOriginal(url,options);};
q('company','.open').click();await wait(()=>hasError());function hasError(){return !!a('company').resources.record.error;}
[...q('company','dialog').querySelectorAll('nav button')].find(b=>b.textContent==='Timeline').click();await wait(()=>q('company','dialog').textContent.includes('Main record'));expect(!q('company','dialog').textContent.includes('Complete timeline'),'missing main never complete');
input('search','.global-search','aster');await wait(()=>root('search').textContent.includes('Search unauthorized'));expect(!q('search','.search-hit'),'no unauthorized results');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_review_tasks_are_scoped_and_all_tasks_is_explicit() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>root('saved').querySelector('.saved-link'));await go('tasks');await wait(()=>q('task','tbody tr'));expect(root('task').querySelectorAll('tbody tr').length===1,'Tasks scoped to current assignee');
[...root('shell').querySelectorAll('a')].find(el=>el.textContent==='All tasks').click();await wait(()=>!a('task').resources.rows.pending);q('task','.more').click();await wait(()=>root('task').querySelectorAll('tbody tr').length===2);q('task','.more').click();await wait(()=>root('task').querySelectorAll('tbody tr').length===3);
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_iteration_snapshot_and_limit_preflight() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));const fetchOriginal=globalThis.fetch;let deletes=0,finish;
globalThis.fetch=(url,options)=>{if(String(url)==='/demo-api/p7_delete_company'){deletes++;if(deletes===1)return new Promise(resolve=>{finish=()=>resolve(fetchOriginal(url,options));});}return fetchOriginal(url,options);};
const ids=a('company').resources.rows.data.items.map(r=>r.id);await p7Test.dispatch(a('company'),'bulk_delete',[Array(101).fill(ids[0])]);expect(deletes===0,'bound checked before iteration effects');
const snapshot=ids.slice(),running=p7Test.dispatch(a('company'),'bulk_delete',[snapshot]);await wait(()=>!!finish);snapshot.splice(0,snapshot.length);await p7Test.dispatch(a('company'),'select',[ids[0]]);finish();await running;expect(deletes===3,'original typed snapshot consumed despite selection changes');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_search_debounces_and_supports_keyboard_selection() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));const fetchOriginal=globalThis.fetch;let calls=0;globalThis.fetch=(url,options)=>{if(['/demo-api/p7_list_companies','/demo-api/p7_list_people','/demo-api/p7_list_opportunities'].includes(String(url)))calls++;return fetchOriginal(url,options);};
input('search','.global-search','a');input('search','.global-search','as');input('search','.global-search','aster');await new Promise(r=>setTimeout(r,40));expect(calls===0,'debounce retires superseded tokens');await wait(()=>q('search','.search-hit'));expect(calls<=9,'at most nine casing reads');
q('search','.global-search').dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));await wait(()=>!q('search','.global-search'));document.dispatchEvent(new KeyboardEvent('keydown',{key:'k',ctrlKey:true,bubbles:true}));await wait(()=>q('search','.global-search'));
q('search','.global-search').dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true}));await wait(()=>a('search').config.state.cursor.value===1);q('search','.global-search').dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true}));await wait(()=>q('company','dialog').open);
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_review_two_pending_write_blocks_navigation_and_preserves_unknown() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));q('company','.new').click();await wait(()=>q('company','dialog').open);input('company','.edit-name','Possibly created');
const fetchOriginal=globalThis.fetch;let finish,creates=0;globalThis.fetch=async(url,options)=>{if(String(url)==='/demo-api/p7_create_company'){creates++;await fetchOriginal(url,options);return new Promise((resolve,reject)=>{finish=()=>reject(new TypeError('lost applied response'));});}return fetchOriginal(url,options);};
q('company','.save').click();await wait(()=>!!finish);const route=JSON.stringify(p7Test.data.workspace.fields.route.value);
expect(q('company','.close').disabled&&q('company','.refresh').disabled,'conflicting native controls disabled');await p7Test.dispatch(a('company'),'close');await p7Test.dispatch(a('company'),'reload');await p7Test.dispatch(a('company'),'open',['00000000-0000-4000-8000-000000000101']);await p7Test.dispatch(a('shell'),'go',[{tag:'People',value:null}]);
expect(JSON.stringify(p7Test.data.workspace.fields.route.value)===route&&q('company','dialog').open,'action-level guards preserve write owner');
finish();await wait(()=>!a('company').actions.save.pending);expect(a('company').config.state.uncertain.value,'lost response remains unknown');expect(!p7Test.data.workspace.fields.busy.value,'lock released after settled unknown');expect(q('company','.save').disabled&&creates===1,'retry blocked');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_review_two_bulk_and_save_are_mutually_exclusive() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));q('company','.open').click();await wait(()=>q('company','.edit-name').value==='Aster 3');input('company','.edit-name','Queued draft');const ticket=p7Test.formOp('form_capture',{record:'companyDraft'},a('company').config.state.editor.value);
const fetchOriginal=globalThis.fetch;let finish,deletes=0,updates=0;globalThis.fetch=async(url,options)=>{if(String(url)==='/demo-api/p7_delete_company'){deletes++;const response=await fetchOriginal(url,options);return new Promise(resolve=>{finish=()=>resolve(response);});}if(String(url)==='/demo-api/p7_update_company')updates++;return fetchOriginal(url,options);};
const id=a('company').resources.rows.data.items[0].id,running=p7Test.dispatch(a('company'),'bulk_delete',[[id]]);await wait(()=>!!finish);expect(q('company','.save').disabled,'Save disabled during delete');await p7Test.dispatch(a('company'),'save',[ticket]);await p7Test.dispatch(a('company'),'reload');await p7Test.dispatch(a('company'),'open',['00000000-0000-4000-8000-000000000101']);expect(updates===0,'action guard blocks save during delete');finish();await running;
expect(a('company').config.state.undo_ids.value.length===1,'acknowledged deletion retained for Undo despite attempted navigation');await p7Test.dispatch(a('company'),'undo',[[id]]);await wait(()=>a('company').resources.record.data!==null);input('company','.edit-name','Saved draft');
finish=null;globalThis.fetch=async(url,options)=>{if(String(url)==='/demo-api/p7_update_company'){updates++;const response=await fetchOriginal(url,options);return new Promise(resolve=>{finish=()=>resolve(response);});}if(String(url)==='/demo-api/p7_delete_company')deletes++;return fetchOriginal(url,options);};q('company','.save').click();await wait(()=>!!finish);await p7Test.dispatch(a('company'),'bulk_delete',[[id]]);expect(deletes===1,'reverse ordering blocks delete during save');finish();await wait(()=>!a('company').actions.save.pending);expect(q('company','dialog').textContent.includes('Saved;'),'successful outcome survives attempted conflict');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_review_two_maximum_body_pages_remain_bounded() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
const call=async(op,value)=>{const response=await fetch('/demo-api/p7_'+op,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(value)});expect(response.ok,'fixture setup '+op);return response.json();};
for(const [name,id] of [['note','00000000-0000-4000-8000-000000000401'],['task','00000000-0000-4000-8000-000000000501']]){const row=await call('get_'+name,{id});delete row.id;delete row.created_at;delete row.created_by;row.body='漢'.repeat(100000);for(let i=0;i<7;i++)await call('create_'+name,row);}
const fetchOriginal=globalThis.fetch,reads=[];globalThis.fetch=(url,options)=>{if(['/demo-api/p7_list_notes','/demo-api/p7_list_tasks'].includes(String(url)))reads.push(JSON.parse(options.body).page_size);return fetchOriginal(url,options);};
await go('notes');await wait(()=>q('note','tbody tr'));expect(!a('note').resources.rows.error&&a('note').resources.rows.data.items.length===1,'note window admits one full body');await go('tasks');await wait(()=>q('task','tbody tr'));expect(!a('task').resources.rows.error&&a('task').resources.rows.data.items.length===1,'task window admits one full body');
await go('companies');await wait(()=>root('company').querySelectorAll('.open').length===3);root('company').querySelectorAll('.open')[2].click();
try{await wait(()=>q('company','.edit-name').value==='Aster 1');}catch(error){
  const actor=a('company'),state=actor.config.state,record=actor.resources.record;
  throw Error(error.message+'\nEditor initialization: '+JSON.stringify({busy:p7Test.data.workspace.fields.busy.value,selected:state.selected_id.value,editor:state.editor_id.value,dirty:state.editor.value.dirty,draft:state.editor.value.draft.name,dom:q('company','.edit-name').value,record:{status:record.status,error:record.error,id:record.data?.id,name:record.data?.name,initializing:record.initializing},loaded:{pending:actor.actions.loaded.pending,failure:actor.actions.loaded.failure},open:{pending:actor.actions.open.pending,failure:actor.actions.open.failure}}));
}
[...q('company','dialog').querySelectorAll('nav button')].find(b=>b.textContent==='Timeline').click();await wait(()=>q('company','dialog').textContent.includes('Partial timeline'));expect(reads.every(n=>n===1),'all body-bearing table and timeline calls bound page size exactly');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p7_general_iteration_rejects_oversize_before_first_effect() {
    let source = r#"app "Bounded iteration"{layout workspace;data output{count:number=0;}capability write writes output.count;actor main{uses write;derive pieces:list<text>=split("😀","");state items:list<number>=[1,2,3];action run(){for x in items limit 2{invoke write(x);}}action shorten(){set items=[1,2];}view{<p class="split">{text(length(pieces))}</p><button class="run" on:click={run()}>Run</button><button class="short" on:click={shorten()}>Shorten</button>}}}"#;
    let p:Policy=serde_json::from_value(serde_json::json!({"schema_version":3,"data":{"output":{"fields":{"count":"number"}}},"capabilities":{"write":{"store":"output","field":"count"}},"actors":{"main":{"reads":[],"uses":["write"]}}})).unwrap();
    let mut out = wodget::compile(source, &p).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.iterationTest={actors,data:program.data};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        out,
        r#"const wait=async f=>{for(let i=0;i<100;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('timeout');};await wait(()=>document.documentElement.dataset.ready==='true');expect(document.querySelector('.split').textContent==='1','empty separator preserves Unicode scalars');document.querySelector('.run').click();await wait(()=>iterationTest.actors.get('main').actions.run.failure);expect(iterationTest.data.output.fields.count.value===0,'no prefix effects on oversize');document.querySelector('.short').click();expect(document.querySelector('.split').textContent==='1','empty separator preserves Unicode scalars');document.querySelector('.run').click();await wait(()=>iterationTest.data.output.fields.count.value===2);"#,
    );
}
