use wodget::{
    artifacts::Artifacts,
    backends::web,
    check::{self, Policy},
    source_files,
};
fn example() -> Artifacts {
    // Compile the unchanged source once per test process. Every journey still
    // owns detached artifacts, a fresh browser and an independent fixture store.
    static BASE: std::sync::OnceLock<Artifacts> = std::sync::OnceLock::new();
    let base = BASE.get_or_init(compile_example);
    Artifacts {
        limits: base.limits.clone(),
        files: base.files.clone(),
        binary_files: base.binary_files.clone(),
        warnings: base.warnings.clone(),
    }
}
fn compile_example() -> Artifacts {
    let start = std::time::Instant::now();
    let linked = source_files::load(std::path::Path::new("examples/crm/app.wodget"), None).unwrap();
    let p: Policy = serde_json::from_str(include_str!("../../examples/crm/policy.json")).unwrap();
    let mut out = web::emit(&check::check(&linked.program, &p).unwrap());
    let js = out.files.get_mut("app.js").unwrap();
    *js = js.replacen(
        "try{\n for(const d of Object.values(program.data))",
        "globalThis.p7Test={actors,dispatch,data:program.data,formOp};\ntry{\n for(const d of Object.values(program.data))",
        1,
    );
    eprintln!(
        "modular CRM fixture: {} actors, {} source modules, {} JSON metadata bytes, {} ms compile/emission",
        linked.program.actors.len(),
        linked.manifest.files.len(),
        out.files
            .iter()
            .filter(|(path, _)| path.ends_with(".json"))
            .map(|(_, value)| value.len())
            .sum::<usize>(),
        start.elapsed().as_millis()
    );
    out
}
const SETUP: &str = r#"
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('timed out '+f+' '+document.body.innerText.slice(-1800));};
await wait(()=>document.documentElement.dataset.ready==='true');
const root=name=>document.querySelector('[data-compartment='+name+']'),q=(name,s)=>root(name).querySelector(s==='dialog'?'dialog:not(.guard)':s),a=name=>p7Test.actors.get(name);
const input=(name,s,value)=>{if(name==='search'&&!q(name,s))q(name,'.open-search').click();const el=q(name,s);el.value=value;el.dispatchEvent(new Event('input',{bubbles:true}));};
await wait(()=>a("workspace_member").config.state.found.value!==null&&!a("workspace_member").actions.bootstrap.pending);
const go=async name=>{[...root('shell').querySelectorAll('nav a,nav button')].find(el=>el.textContent.trim().toLowerCase()===name).click();await wait(()=>q(name==='companies'?'company':name==='people'?'person':name==='members'?'workspace_member':name==='favorites'?'favorite':name==='notes'?'note':name==='tasks'?'task':'opportunity','h1'));};
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_personalization_save_denial_unknown_and_theme() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
if(sessionStorage.getItem('personalization-reload')) {
await wait(()=>q('shell','.session-name').textContent==='Unsaved'&&q('shell','.sidebar').classList.contains('theme-dark'));expect(location.pathname==='/personalization','personalization route survives reload');expect(q('workspace_member','input[aria-label="Profile email"]').value==='taylor@example.test','profile survives reload');
} else {
await wait(()=>q('shell','.session-name').textContent==='Aster 1');
expect(!q('shell','.theme-switch'),'appearance is no longer in sidebar');
await go('members');expect(!q('workspace_member','input')&&!q('workspace_member','.register'),'read-only directory');
q('shell','.profile-badge').click();await wait(()=>location.pathname==='/personalization'&&q('workspace_member','.profile-fields')&&a('workspace_member').config.state.profile_loaded.value);
expect(q('workspace_member','input[aria-label="Display name"]').value==='Aster 1','loads saved name');
input('workspace_member','input[aria-label="Display name"]','Taylor CRM');input('workspace_member','input[aria-label="Profile email"]','taylor@example.test');
expect(q('shell','.session-name').textContent==='Aster 1','draft does not change badge');
q('workspace_member','.save-profile').click();await wait(()=>root('workspace_member').textContent.includes('Profile saved')&&q('shell','.session-name').textContent==='Taylor CRM');
await go('members');await wait(()=>root('workspace_member').textContent.includes('Taylor CRM'));expect(root('workspace_member').textContent.includes('taylor@example.test'),'directory invalidated');
q('shell','.profile-badge').click();await wait(()=>q('workspace_member','.save-profile'));
input('workspace_member','input[aria-label="Display name"]','Unsaved');
[...root('shell').querySelectorAll('nav a')].find(el=>el.textContent.trim()==='members').click();await wait(()=>q('workspace_member','.guard').open);expect(location.pathname==='/personalization','dirty navigation guarded');q('workspace_member','.guard button').click();await wait(()=>!q('workspace_member','.guard').open);
const original=globalThis.fetch;
globalThis.fetch=(url,opts)=>String(url)==='/demo-api/p9_update_member'?Promise.resolve(new Response(JSON.stringify({tag:'Denied',value:null}),{headers:{'content-type':'application/json'}})):original(url,opts);
q('workspace_member','.save-profile').click();await wait(()=>root('workspace_member').textContent.includes('cannot update'));expect(q('workspace_member','input[aria-label="Display name"]').value==='Unsaved','denial retains draft');expect(q('shell','.session-name').textContent==='Taylor CRM','denial retains badge');
globalThis.fetch=(url,opts)=>String(url)==='/demo-api/p9_update_member'?original(url,opts).then(()=>Promise.reject(new Error('response lost after commit'))):original(url,opts);
q('workspace_member','.save-profile').click();await wait(()=>a('workspace_member').config.state.profile_unknown.value);expect(q('workspace_member','.save-profile').disabled,'unknown save cannot retry blindly');
globalThis.fetch=original;q('workspace_member','.reload-profile').click();await wait(()=>!a('workspace_member').config.state.profile_unknown.value&&q('workspace_member','input[aria-label="Display name"]').value==='Unsaved'&&q('shell','.session-name').textContent==='Unsaved');
[...q('workspace_member','.theme-switch').querySelectorAll('button')].find(el=>el.textContent==='Dark').click();await wait(()=>q('shell','.sidebar').classList.contains('theme-dark'));expect(q('workspace_member','.personalization').classList.contains('theme-dark'),'appearance applies throughout app');
const profile=await original('/demo-api/p7_list_members',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({cursor:null,page_size:10,sort:'name_asc',id_in:null})}).then(r=>r.json());expect(profile.items.find(m=>m.name==='Unsaved').email==='taylor@example.test','saved profile persists in provider');
sessionStorage.setItem('personalization-reload','1');location.reload();await new Promise(()=>{});
}

"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_member_discovery_resumes_after_bounded_window() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
const member=a('workspace_member'),id=member.config.state.found.value,original=globalThis.fetch;let calls=0;
member.config.state.found.value=null;member.config.state.member_cursor.value=null;member.config.state.member_more.value=true;
globalThis.fetch=(url,options)=>{if(String(url)==='/demo-api/p7_list_members'){const n=Number(JSON.parse(options.body).cursor||0);calls++;return Promise.resolve(new Response(JSON.stringify({items:n===10?[{id,name:'Current',email:'current@example.test',principal:'user:local:synthetic-user',created_at:'2026-01-01T00:00:00.000Z'}]:[],next_cursor:n===10?null:String(n+1),has_more:n<10}),{headers:{'content-type':'application/json'}}));}return original(url,options);};
await p7Test.dispatch(member,'bootstrap');expect(calls===10&&member.config.state.found.value===null,'bounded first discovery window');expect(member.config.state.member_cursor.value==='10','continuation retained');await p7Test.dispatch(member,'bootstrap');expect(calls===11&&member.config.state.found.value===id,'next invocation resumes to current member');await p7Test.dispatch(member,'bootstrap');expect(calls===11&&member.config.state.found.value===id,'resolved membership retained');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_route_commit_precedes_navigation_continuation_without_stale_drafts() {
    let mut output = example();
    let js = output.files.get_mut("app.js").unwrap();
    let needle = "if(!adapter.startsWith('preference_'))return historyRequest(op,arg,signal,onItem,navigationCurrent);";
    assert!(js.contains(needle));
    *js=js.replace(needle,"if(!adapter.startsWith('preference_')){const value=await historyRequest(op,arg,signal,onItem,navigationCurrent);if(adapter==='history_push')await new Promise(r=>setTimeout(r,100));return value;}");
    super::run_browser(
        output,
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','.open'));q('company','.open').click();await wait(()=>q('company','.edit-name').value==='Aster 3'&&!a('company').actions.open.pending);q('company','.close').click();await wait(()=>!q('company','dialog')?.open&&!a('company').actions.close.pending);expect(!a('company').config.state.editing.value,'close continuation outlives old dialog');q('company','.new').click();await wait(()=>location.pathname==='/companies/new'&&!a('company').actions.new_record.pending);expect(q('company','.edit-name').value===''&&a('company').config.state.creating.value,'committed New route initializes new form');expect(!a('company').actions.new_record.failure,'navigation did not stale its own initialization');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_board_preserves_bounded_unicode_names() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
const name='漢'.repeat(2000);const r=await fetch('/demo-api/p7_update_opportunity',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({id:'00000000-0000-4000-8000-000000000301',changes:{name}})});expect(r.ok,'fixture setup');await go('opportunities');await wait(()=>q('opportunity','.show-board'));q('opportunity','.show-board').click();await wait(()=>q('board','.card-title'));const settled=()=>![...root('board').querySelectorAll('[role=status]')].some(e=>e.textContent.includes('Loading'));await wait(settled);while(![...root('board').querySelectorAll('.card-title')].some(e=>e.textContent===name)){const more=[...root('board').querySelectorAll('.more')].find(e=>!e.disabled);expect(more,'more page for long title');more.click();await new Promise(r=>setTimeout(r,20));await wait(settled);}expect(!root('board').dataset.runtimeError,'valid full title renders');const card=[...root('board').querySelectorAll('.card')].find(e=>e.textContent.includes(name));expect(Array.from(card.querySelector('.handle').getAttribute('aria-label')).filter(c=>c==='漢').length===500,'announcement has a bounded summary');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_inline_patch_and_new_route_preserve_owned_drafts() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','.inline-employees'));let patch=null;const original=globalThis.fetch;globalThis.fetch=(url,options)=>{if(String(url)==='/demo-api/p7_update_company')patch=JSON.parse(options.body).changes;return original(url,options);};
q('company','.inline-employees').click();input('company','.inline-input','not a number');expect(q('company','.inline-save').disabled,'typed cell rejects malformed integer');input('company','.inline-input','42');
[...root('shell').querySelectorAll('a')].find(e=>e.textContent==='people').click();await wait(()=>q('company','.guard').open);q('company','.stay').click();await wait(()=>!q('company','.guard').open);q('company','.inline-save').click();await wait(()=>patch&&!a('company').actions.save_inline.pending);expect(Object.keys(patch).join(',')==='employees'&&String(patch.employees)==='42','one-field patch only');
q('company','.new').click();await wait(()=>location.pathname==='/companies/new'&&q('company','dialog')?.open);input('company','.edit-name','Retained new draft');await p7Test.dispatch(a('company'),'new_record');expect(q('company','.edit-name').value==='Retained new draft','repeated New does not reset draft');q('company','.close').click();await wait(()=>q('company','.guard').open);q('company','.leave').click();await wait(()=>!q('company','dialog')?.open);q('company','.new').click();await wait(()=>q('company','dialog')?.open);expect(q('company','.edit-name').value==='','confirmed Leave discards the previous New draft');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_preference_reload_and_session_controls() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('shell','.session-name').textContent==='Aster 1');expect(q('shell','.profile-badge'),'saved CRM identity links to personalization');
if(sessionStorage.getItem('p9-preference-test')){
 await wait(()=>a('opportunity').resources.view_pref.data?.value===true);expect(location.pathname==='/opportunities','route restored');expect(p7Test.data.workspace.fields.pipeline.value===false,'current demo defaults to the table independently of stored preference');expect(q('opportunity','h1'),'explicit table default is visible');[...root('shell').querySelectorAll('nav button')].find(el=>el.textContent.trim()==='Pipeline').click();await wait(()=>q('board','.card-title'));q('board','.show-table').click();await wait(()=>q('opportunity','h1'));q('shell','.sign-out').click();await wait(()=>!document.querySelector('#app').children.length);expect(!document.querySelector('[data-session-status]').hidden,'session retirement has visible no-access state');
}else{await go('opportunities');await wait(()=>q('opportunity','.show-board'));q('opportunity','.show-board').click();await wait(()=>q('board','.card-title')&&!a('opportunity').actions.show_board.pending);sessionStorage.setItem('p9-preference-test','1');location.reload();await new Promise(()=>{});}
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_related_pages_and_backlinks() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
const call=async(path,arg)=>{const r=await fetch('/demo-api/p7_'+path,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(arg)});expect(r.ok,'synthetic setup');return r.json();};
let row=await call('get_note',{id:'00000000-0000-4000-8000-000000000401'});delete row.id;delete row.created_at;delete row.created_by;row.company_id='00000000-0000-4000-8000-000000000103';for(let i=0;i<3;i++)await call('create_note',{...row,title:'Related '+i});
await wait(()=>q('company','.open'));q('company','.open').click();await wait(()=>q('company','.edit-name').value==='Aster 3');[...q('company','dialog').querySelectorAll('nav button')].find(b=>b.textContent==='Notes').click();await wait(()=>a('company').resources.related_note.data?.items.length===1);q('company','.more-notes').click();await wait(()=>a('company').resources.related_note.data?.items.length===2);q('company','.more-notes').click();await wait(()=>a('company').resources.related_note.data?.items.length===3);expect(q('company','.more-notes').disabled,'all pages consumed');q('company','.open-related').click();await wait(()=>location.pathname.startsWith('/notes/')&&q('note','dialog')?.open);expect(!q('company','dialog')?.open,'old dialog closed by committed route');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_native_history_guards_and_reload() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
if(sessionStorage.getItem('p9-reload')){
 await wait(()=>q('company','dialog')?.open&&q('company','.edit-name').value==='Aster 3');
 expect(location.pathname.endsWith('/00000000-0000-4000-8000-000000000103'),'deep link survives reload');sessionStorage.removeItem('p9-reload');
}else{
 await wait(()=>q('company','tbody tr'));expect(location.pathname==='/companies','root canonicalizes');
 const people=[...root('shell').querySelectorAll('a')].find(e=>e.textContent==='people');expect(people.getAttribute('href')==='/people','real native href');
 q('company','.open').click();await wait(()=>q('company','dialog')?.open&&q('company','.edit-name').value==='Aster 3');
 const path=location.pathname;input('company','.edit-name','Unsaved private draft');q('company','.close').click();await wait(()=>q('company','.guard').open);
 q('company','.stay').click();await wait(()=>!q('company','.guard').open&&!a('company').actions.close.pending);expect(location.pathname===path,'Stay preserves committed URL');
 q('company','.close').click();await wait(()=>q('company','.guard').open);q('company','.leave').click();await wait(()=>location.pathname==='/companies'&&!q('company','dialog')?.open);people.click();await wait(()=>location.pathname==='/people'&&q('person','h1'));
 history.go(-2);await wait(()=>location.pathname===path&&q('company','dialog')?.open&&q('company','.edit-name').value==='Aster 3');expect(!a('company').config.state.editor.value.dirty,'history does not revive explicitly discarded edits');
 q('company','.discard').click();await wait(()=>q('company','.edit-name').value==='Aster 3');sessionStorage.setItem('p9-reload','1');location.reload();await new Promise(()=>{});
}
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_reference_tokens_and_responsive_board() {
    for (viewport, dark) in [((1440, 1100), false), ((640, 1100), true)] {
        super::run_browser_profile(
            example(),
            &format!(
                "{SETUP}{}",
                r#"
await go('opportunities');await wait(()=>q('opportunity','tbody tr'));q('opportunity','.show-board').click();await wait(()=>q('board','.card-title'));
q('search','.global-search')?.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));
const dark=matchMedia('(prefers-color-scheme:dark)').matches;expect(getComputedStyle(document.body).backgroundColor===(dark?'rgb(20, 20, 20)':'rgb(247, 247, 247)'),'reference background token');
expect(root('board').querySelectorAll('.column').length===6,'six columns');expect(q('board','.board').scrollWidth>q('board','.board').clientWidth,'board scrolls rather than shrinking cards');
document.documentElement.dataset.testMotion='reduce';await wait(()=>!document.documentElement.dataset.testMotion);expect(matchMedia('(prefers-reduced-motion:reduce)').matches,'reduced motion profile');
"#
            ),
            true,
            viewport,
            dark,
        );
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_visual_table_drawer_and_error_states() {
    for (viewport, dark) in [((1440, 1100), false), ((640, 1100), true)] {
        for state in ["table", "drawer", "error"] {
            let script = format!(
                "{SETUP}const visualState={state:?};{}",
                r#"
await wait(()=>q('company','tbody tr'));q('search','.global-search')?.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));
expect(getComputedStyle(q('company','th')).height==='32px','reference table density');expect(getComputedStyle(document.body).fontSize==='13px','reference typography');
if(visualState==='table'){q('company','tbody input').click();}
else{if(visualState==='error'){const original=globalThis.fetch;globalThis.fetch=(url,options)=>String(url)==='/demo-api/p7_get_company'?Promise.resolve(new Response('{}',{status:403})):original(url,options);}
q('company','.open').click();await wait(()=>q('company','dialog')?.open);if(visualState==='error')await wait(()=>a('company').resources.record.error);else await wait(()=>q('company','.edit-name').value==='Aster 3');
const r=q('company','dialog').getBoundingClientRect();expect(r.left>=0&&r.right<=innerWidth&&r.bottom<=innerHeight,'drawer fits viewport');}
"#
            );
            super::run_browser_profile(example(), &script, true, viewport, dark);
        }
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_board_and_editor_share_records_and_unknown_lock() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await go('opportunities');await wait(()=>q('opportunity','tbody tr'));q('opportunity','.show-board').click();
await wait(()=>q('board','.handle')&&!q('board','.handle').disabled);
const title=q('board','.card-title').textContent,handle=q('board','.handle');handle.focus();handle.dispatchEvent(new KeyboardEvent('keydown',{key:' ',bubbles:true}));handle.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true}));
await wait(()=>[...root('board').querySelectorAll('.column')].find(c=>c.getAttribute('aria-label')==='screening column')?.textContent.includes(title));
await wait(()=>!a('board').actions.relocate.pending);[...root('board').querySelectorAll('.open-card')].find(e=>e.textContent===title).click();
await wait(()=>q('opportunity','dialog')?.open&&q('opportunity','.edit-stage').value==='screening');
q('opportunity','.close').click();await wait(()=>!q('opportunity','dialog')?.open);q('opportunity','.show-board').click();await wait(()=>q('board','.handle')&&!q('board','.handle').disabled);
const original=globalThis.fetch;globalThis.fetch=(url,options)=>String(url)==='/demo-api/p7_update_opportunity'?Promise.reject(new TypeError('lost reply')):original(url,options);
const h=q('board','.handle');h.focus();h.dispatchEvent(new KeyboardEvent('keydown',{key:' ',bubbles:true}));h.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true}));
await wait(()=>p7Test.data.workspace.fields.uncertain.value);expect(!a('board').actions.relocate.pending,'unknown settled');
q('board','.show-table').click();await wait(()=>q('opportunity','h1'));const before=a('opportunity').config.state.creating.value;
q('opportunity','.new').click();await new Promise(r=>setTimeout(r,100));expect(a('opportunity').config.state.creating.value===before,'unknown cannot be bypassed through editor');
q('opportunity','.show-board').click();await wait(()=>q('board','.recover-move'));q('board','.recover-move').click();await wait(()=>!p7Test.data.workspace.fields.uncertain.value&&a('board').config.state.log.value.length===0);expect(!a('board').actions.relocate.pending,'explicit refresh does not replay move');

"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_entity_forms_search_timeline_and_bulk_undo() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));
q('company','.open').click();await wait(()=>q('company','dialog')?.open&&q('company','.edit-name').value.startsWith('Aster'));
input('company','.edit-name','Edited company');q('company','.save').click();await wait(()=>q('company','dialog').textContent.includes('Saved;'));
[...q('company','dialog').querySelectorAll('nav button')].find(b=>b.textContent==='Timeline').click();await wait(()=>q('company','.timeline-event'));
q('company','.close').click();await wait(()=>!q('company','dialog')?.open);
await wait(()=>q('company','tbody input')&&!a('company').resources.rows.pending);
q('company','tbody input').click();q('company','.bulk-delete').click();await wait(()=>q('company','.batch-report').textContent.includes('Acknowledged'));
expect(a('company').config.state.undo_ids.value.length===1,'only acknowledged deletion eligible');q('company','.undo').click();await wait(()=>a('company').config.state.undo_ids.value.length===0);
for(const name of ['people','opportunities','notes','tasks','favorites']){await go(name);const n={people:'person',opportunities:'opportunity',notes:'note',tasks:'task',favorites:'favorite'}[name];await wait(()=>q(n,'tbody tr'));}
await go('members');await wait(()=>root('workspace_member').textContent.includes('Aster'));expect(!q('workspace_member','.register')&&!q('workspace_member','input'),'team directory is read only');
input('search','.global-search','aster');await wait(()=>q('search','.search-hit'));expect(root('search').querySelectorAll('.search-hit').length<=15,'search bounded per kind');
q('search','.search-hit').click();await wait(()=>q('company','dialog')?.open);
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_bulk_refusal_stops_and_undo_only_restores_acknowledged_items() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>root('company').querySelectorAll('tbody tr').length===3);
for(const el of root('company').querySelectorAll('tbody input[aria-label="Select record"]'))el.click();
const fetchOriginal=globalThis.fetch;let deletes=0,restores=0;
globalThis.fetch=async(url,options)=>{if(String(url)==='/demo-api/p9_delete_company'&&++deletes===2)return new Response(JSON.stringify({tag:'Denied',value:null}),{headers:{'content-type':'application/json'}});if(String(url)==='/demo-api/p7_restore_company')restores++;return fetchOriginal(url,options);};
q('company','.bulk-delete').click();await wait(()=>!a('company').actions.bulk_delete.pending&&a('company').config.state.reports.value.length===3);
const reports=a('company').config.state.reports.value;expect(reports.map(r=>r.tag).join(',')==='Done,Refused,NotStarted','per item refusal and suffix');expect(deletes===2,'stop first refusal');
q('company','.undo').click();await wait(()=>restores===1&&!a('company').actions.undo.pending);expect(restores===1&&a('company').config.state.undo_ids.value.length===0,'undo only receipt IDs');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_unknown_write_and_partial_search_are_explicit() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));const fetchOriginal=globalThis.fetch;let deletes=0;
globalThis.fetch=async(url,options)=>{if(String(url)==='/demo-api/p9_delete_company'){deletes++;throw new TypeError('connection lost');}if(String(url)==='/demo-api/p7_list_people')return new Response('{}',{status:403});return fetchOriginal(url,options);};
for(const el of root('company').querySelectorAll('tbody input[aria-label="Select record"]'))el.click();q('company','.bulk-delete').click();await wait(()=>a('company').config.state.uncertain.value);
expect(deletes===1&&a('company').config.state.undo_ids.value.length===0,'unknown is never retried or offered for Undo');expect(q('company','.bulk-delete').disabled,'unknown locks writes pending reconciliation');
input('search','.global-search','aster');await wait(()=>root('search').textContent.includes('Partial results'));expect(!!q('search','.search-hit'),'successful legs retained');
input('company','.filter-employees_gte','invalid');await wait(()=>q('company','.filter-error'));expect(!a('company').resources.rows.pending,'invalid filter never widens query');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_review_record_switch_never_applies_another_records_draft() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>root('company').querySelectorAll('.open').length===3);q('company','.open').click();await wait(()=>q('company','.edit-name').value==='Aster 3');
input('company','.edit-name','Unsaved A');q('company','.close').click();await wait(()=>q('company','.guard').open);q('company','.leave').click();await wait(()=>!q('company','dialog')?.open);root('company').querySelectorAll('.open')[1].click();await wait(()=>q('company','dialog')?.open);
await wait(()=>q('company','.edit-name').value==='Aster 2');expect(a('company').config.state.editor_id.value===a('company').config.state.selected_id.value,'new record owns its loaded draft');const targetId=a('company').config.state.selected_id.value,original=globalThis.fetch;let savedId=null;globalThis.fetch=(url,options)=>{if(String(url)==='/demo-api/p7_update_company')savedId=JSON.parse(options.body).id;return original(url,options);};
input('company','.edit-name','Updated B');q('company','.save').click();await wait(()=>q('company','dialog').textContent.includes('Saved;'));expect(savedId===targetId,'write targets B after A was explicitly discarded');globalThis.fetch=original;
q('company','.close').click();await wait(()=>!q('company','dialog')?.open);q('company','.new').click();await wait(()=>q('company','dialog')?.open);input('company','.edit-name','Unsaved new');q('company','.close').click();await wait(()=>q('company','.guard').open);q('company','.leave').click();await wait(()=>!q('company','dialog')?.open);
input('search','.global-search','Aster');await wait(()=>q('search','.search-hit'));q('search','.search-hit').click();await wait(()=>q('company','dialog')?.open&&q('company','.edit-name').value.startsWith('Aster'));expect(!a('company').config.state.creating.value&&a('company').config.state.editor_id.value===a('company').config.state.selected_id.value,'search owns its record and cannot inherit discarded New mode');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_review_long_notes_and_current_member_favorites() {
    let mut output = example();
    let js = output.files.get_mut("app.js").unwrap();
    *js = js.replacen(
        "globalThis.p7Test={actors,dispatch,data:program.data,formOp};",
        "globalThis.p7Test={actors,dispatch,data:program.data,formOp,requestFailures:[]};",
        1,
    );
    // Observe the existing failure branch without wrapping promises or changing
    // successful request scheduling (important for intermittent IO failures).
    let failure = "}catch(error){\n   return classifyOutcome(";
    assert_eq!(js.matches(failure).count(), 1);
    *js = js.replacen(failure, "}catch(error){\n   p7Test.requestFailures.push({operation:name,code:error.code,name:error.name,message:error.message});\n   return classifyOutcome(", 1);
    let setup = SETUP.replace("document.body.innerText.slice(-1800)", "document.body.innerText.slice(-1800)+' request failures='+JSON.stringify(p7Test.requestFailures)");
    super::run_browser(
        output,
        &format!(
            "{setup}{}",
            r#"
await wait(()=>root('saved').querySelector('.saved-link'));await go('notes');await wait(()=>q('note','tbody tr'));q('note','.open').click();await wait(()=>q('note','dialog')?.open&&q('note','.edit-title').value.startsWith('Aster'));
input('note','.edit-body','漢'.repeat(100000));q('note','.save').click();await wait(()=>q('note','dialog').textContent.includes('Saved;'));expect(a('note').config.state.editor.value.baseline.body.length===100000,'max admitted long text round trips');q('note','.close').click();await wait(()=>!q('note','dialog')?.open);
await go('companies');await wait(()=>q('company','tbody tr'));q('company','.open').click();await wait(()=>q('company','.favorite-toggle')&&!q('company','.favorite-toggle').disabled);input('company','.edit-name','漢'.repeat(2000));q('company','.save').click();await wait(()=>q('company','dialog').textContent.includes('Saved;'));expect(a('company').config.state.editor.value.baseline.name.length===2000,'full UTF-16 text field budget');await wait(()=>!q('company','.favorite-toggle').disabled);q('company','.favorite-toggle').click();await wait(()=>q('company','.favorite-toggle').textContent==='Remove favorite'&&!q('company','.favorite-toggle').disabled);q('company','.favorite-toggle').click();await wait(()=>q('company','.favorite-toggle').textContent==='Add favorite');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_review_total_search_failure_and_missing_main_record() {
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
fn p9_review_tasks_are_scoped_and_all_tasks_is_explicit() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>root('saved').querySelector('.saved-link'));await go('tasks');await wait(()=>q('task','tbody tr'));expect(root('task').querySelectorAll('tbody tr').length===1,'Tasks scoped to current assignee');
[...root('shell').querySelectorAll('a')].find(el=>el.textContent==='All tasks').click();await wait(()=>a('task').resources.rows.input?.assignee_id===null&&!a('task').resources.rows.pending);q('task','.more').click();await wait(()=>root('task').querySelectorAll('tbody tr').length===2);q('task','.more').click();await wait(()=>root('task').querySelectorAll('tbody tr').length===3);
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_iteration_snapshot_and_limit_preflight() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));const fetchOriginal=globalThis.fetch;let deletes=0,finish;
globalThis.fetch=(url,options)=>{if(String(url)==='/demo-api/p9_delete_company'){deletes++;if(deletes===1)return new Promise(resolve=>{finish=()=>resolve(fetchOriginal(url,options));});}return fetchOriginal(url,options);};
const ids=a('company').resources.rows.data.items.map(r=>r.id);await p7Test.dispatch(a('company'),'bulk_delete',[Array(101).fill(ids[0])]);expect(deletes===0,'bound checked before iteration effects');
const snapshot=ids.slice(),running=p7Test.dispatch(a('company'),'bulk_delete',[snapshot]);await wait(()=>!!finish);snapshot.splice(0,snapshot.length);await p7Test.dispatch(a('company'),'select',[ids[0]]);finish();await running;expect(deletes===3,'original typed snapshot consumed despite selection changes');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_search_modal_close_backdrop_escape_and_viewport() {
    for (viewport, dark) in [((1440, 1000), false), ((390, 844), true)] {
        super::run_browser_profile(
            example(),
            &format!(
                "{SETUP}{}",
                r#"
q('search','.open-search').click();await wait(()=>q('search','.search-dialog')?.open);
const dialog=q('search','.search-dialog'),opener=q('search','.open-search');
const click=async(x,y)=>{document.documentElement.dataset.testClick=JSON.stringify([x,y]);await wait(()=>!document.documentElement.dataset.testClick);};
let bounds=dialog.getBoundingClientRect(),close=q('search','.close-search').getBoundingClientRect();
const viewportWidth=document.documentElement.clientWidth;
expect(bounds.width<=600&&bounds.left>=15&&bounds.right<=viewportWidth-15&&bounds.bottom<innerHeight,'bounded modal fits viewport '+JSON.stringify(bounds));
expect(Math.abs(bounds.left-(viewportWidth-bounds.width)/2)<2,'search centered');
expect(close.right<=bounds.right&&close.left>bounds.left+bounds.width/2&&close.top<bounds.top+60,'close control at upper right');
expect(q('search','.close-search').getAttribute('aria-label')==='Close search','accessible close button');
expect(document.activeElement===q('search','.global-search'),'search receives initial focus');
await click(bounds.left+bounds.width/2,bounds.top+100);expect(dialog.open,'click inside keeps search open');
await click(close.left+close.width/2,close.top+close.height/2);await wait(()=>!dialog.open);
opener.focus();opener.click();await wait(()=>dialog.open);bounds=dialog.getBoundingClientRect();
await click(bounds.left-8,bounds.top+20);await wait(()=>!dialog.open);expect(document.activeElement===opener,'backdrop restores opener focus');
opener.click();await wait(()=>dialog.open);document.documentElement.dataset.testKey='Escape';await wait(()=>!document.documentElement.dataset.testKey);await wait(()=>!dialog.open);
opener.click();await wait(()=>dialog.open);input('search','.global-search','aster');await wait(()=>q('search','.search-hit'));q('search','.search-hit').click();await wait(()=>q('company','dialog')?.open);expect(!dialog.open,'result opens record after dismissing search');
"#
            ),
            true,
            viewport,
            dark,
        );
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_search_debounces_and_supports_keyboard_selection() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));const fetchOriginal=globalThis.fetch;let calls=0;globalThis.fetch=(url,options)=>{if(['/demo-api/p7_list_companies','/demo-api/p7_list_people','/demo-api/p7_list_opportunities'].includes(String(url)))calls++;return fetchOriginal(url,options);};
input('search','.global-search','a');input('search','.global-search','as');input('search','.global-search','aster');await new Promise(r=>setTimeout(r,40));expect(calls===0,'debounce retires superseded tokens');await wait(()=>q('search','.search-hit'));expect(calls<=9,'at most nine casing reads');
q('search','.global-search')?.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));await wait(()=>!q('search','.global-search'));document.dispatchEvent(new KeyboardEvent('keydown',{key:'k',ctrlKey:true,bubbles:true}));await wait(()=>q('search','.global-search'));
q('search','.global-search').dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true}));await wait(()=>a('search').config.state.cursor.value===1);q('search','.global-search').dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true}));await wait(()=>q('company','dialog')?.open);
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_review_two_pending_write_blocks_navigation_and_preserves_unknown() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));q('company','.new').click();await wait(()=>q('company','dialog')?.open);input('company','.edit-name','Possibly created');
const fetchOriginal=globalThis.fetch;let finish,creates=0;globalThis.fetch=async(url,options)=>{if(String(url)==='/demo-api/p7_create_company'){creates++;await fetchOriginal(url,options);return new Promise((resolve,reject)=>{finish=()=>reject(new TypeError('lost applied response'));});}return fetchOriginal(url,options);};
q('company','.save').click();await wait(()=>!!finish);const route=JSON.stringify(p7Test.data.workspace.fields.route.value);
expect(q('company','.close').disabled&&q('company','.refresh').disabled,'conflicting native controls disabled');await p7Test.dispatch(a('company'),'close');await p7Test.dispatch(a('company'),'reload');await p7Test.dispatch(a('company'),'open',['00000000-0000-4000-8000-000000000101']);await p7Test.dispatch(a('shell'),'go',[{tag:'People',value:null}]);
expect(JSON.stringify(p7Test.data.workspace.fields.route.value)===route&&q('company','dialog')?.open,'action-level guards preserve write owner');
finish();await wait(()=>!a('company').actions.save.pending);expect(a('company').config.state.uncertain.value,'lost response remains unknown');expect(!p7Test.data.workspace.fields.busy.value,'lock released after settled unknown');expect(q('company','.save').disabled&&creates===1,'retry blocked');
q('company','.close').click();await wait(()=>q('company','.guard')?.open);q('company','.leave').click();await wait(()=>!q('company','dialog')?.open);await go('people');await go('companies');q('company','.refresh').click();q('company','.recover').click();await wait(()=>!a('company').config.state.uncertain.value&&!p7Test.data.workspace.fields.uncertain.value);expect(creates===1,'explicit recovery must not replay lost write');

"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_review_two_bulk_and_save_are_mutually_exclusive() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>q('company','tbody tr'));const id=a('company').resources.rows.data.items[0].id;q('company','.open').click();await wait(()=>q('company','.edit-name').value==='Aster 3');input('company','.edit-name','Queued draft');const ticket=p7Test.formOp('form_capture',a('company').config.state.editor.type.form,a('company').config.state.editor.value);
const fetchOriginal=globalThis.fetch;let finish,deletes=0,updates=0;globalThis.fetch=async(url,options)=>{if(String(url)==='/demo-api/p9_delete_company'){deletes++;const response=await fetchOriginal(url,options);return new Promise(resolve=>{finish=()=>resolve(response);});}if(String(url)==='/demo-api/p7_update_company')updates++;return fetchOriginal(url,options);};
const running=p7Test.dispatch(a('company'),'bulk_delete',[[id]]);await wait(()=>!!finish);expect(q('company','.save').disabled,'Save disabled during delete');await p7Test.dispatch(a('company'),'save',[ticket]);await p7Test.dispatch(a('company'),'reload');await p7Test.dispatch(a('company'),'open',['00000000-0000-4000-8000-000000000101']);expect(updates===0,'action guard blocks save during delete');finish();await running;
expect(a('company').config.state.undo_ids.value.length===1,'acknowledged deletion retained for Undo despite attempted navigation');await p7Test.dispatch(a('company'),'undo',[[id]]);await wait(()=>a('company').resources.record.data!==null);input('company','.edit-name','Saved draft');
finish=null;globalThis.fetch=async(url,options)=>{if(String(url)==='/demo-api/p7_update_company'){updates++;const response=await fetchOriginal(url,options);return new Promise(resolve=>{finish=()=>resolve(response);});}if(String(url)==='/demo-api/p9_delete_company')deletes++;return fetchOriginal(url,options);};q('company','.save').click();await wait(()=>!!finish);await p7Test.dispatch(a('company'),'bulk_delete',[[id]]);expect(deletes===1,'reverse ordering blocks delete during save');finish();await wait(()=>!a('company').actions.save.pending);expect(q('company','dialog').textContent.includes('Saved;'),'successful outcome survives attempted conflict');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_review_two_maximum_body_pages_remain_bounded() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
const call=async(op,value)=>{const response=await fetch('/demo-api/p7_'+op,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(value)});expect(response.ok,'fixture setup '+op);return response.json();};
for(const [name,id] of [['note','00000000-0000-4000-8000-000000000401'],['task','00000000-0000-4000-8000-000000000501']]){const row=await call('get_'+name,{id});delete row.id;delete row.created_at;delete row.created_by;row.body='漢'.repeat(100000);for(let i=0;i<7;i++)await call('create_'+name,row);}
const fetchOriginal=globalThis.fetch,reads=[];globalThis.fetch=(url,options)=>{if(['/demo-api/p7_list_notes','/demo-api/p7_list_tasks'].includes(String(url)))reads.push(JSON.parse(options.body).page_size);return fetchOriginal(url,options);};
await go('notes');await wait(()=>q('note','tbody tr'));expect(!a('note').resources.rows.error&&a('note').resources.rows.data.items.length===1,'note window admits one full body');await go('tasks');await wait(()=>q('task','tbody tr'));expect(!a('task').resources.rows.error&&a('task').resources.rows.data.items.length===1,'task window admits one full body');
await go('companies');await wait(()=>root('company').querySelectorAll('.open').length===3);root('company').querySelectorAll('.open')[2].click();await wait(()=>q('company','.edit-name').value==='Aster 1');[...q('company','dialog').querySelectorAll('nav button')].find(b=>b.textContent==='Timeline').click();await wait(()=>q('company','dialog').textContent.includes('Partial timeline'));expect(reads.every(n=>n===1),'all body-bearing table and timeline calls bound page size exactly');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_general_iteration_rejects_oversize_before_first_effect() {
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

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p9_personalization_responsive_layout() {
    for (viewport, dark) in [((1440, 1000), false), ((640, 1000), true)] {
        super::run_browser_profile(
            example(),
            &format!(
                "{SETUP}{}",
                r#"
q('shell','.profile-badge').click();await wait(()=>q('workspace_member','.profile-fields')&&a('workspace_member').config.state.profile_loaded.value);
expect(!q('shell','.theme-switch'),'theme controls moved from sidebar');
expect(q('workspace_member','.theme-switch').querySelectorAll('button').length===3,'all appearance choices present');
for(const element of root('workspace_member').querySelectorAll('input,button')) {
 if(!element.getClientRects().length) continue;
 const bounds=element.getBoundingClientRect();expect(bounds.left>=0&&bounds.right<=innerWidth,'personalization controls fit viewport');
}
"#
            ),
            true,
            viewport,
            dark,
        );
    }
}
