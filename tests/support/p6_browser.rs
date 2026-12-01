use wodget::{artifacts::Artifacts, check::Policy, compile};
fn example() -> Artifacts {
    example_source(include_str!("../../examples/p6-workspace.wodget"))
}
fn example_source(source: &str) -> Artifacts {
    let p: Policy =
        serde_json::from_str(include_str!("../../examples/p6-workspace-policy.json")).unwrap();
    let mut out = compile(source, &p).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.p6Test={actors,dispatch,hostMounts,navigationGuards,viewServices,historySubscribers,operation,browserRequest};\ntry{\n for(const d of Object.values(program.data))",1);
    out
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p6_removed_behavior_rejects_late_mutation_and_retires_query() {
    let source=include_str!("../../examples/p6-workspace.wodget")
 .replace("use people_picker=Picker(2) lifetime actor","use people_picker=Picker(2) lifetime view")
 .replace("state current:Route", "state show_picker:bool=true; action hide_picker(){set show_picker=false;} state current:Route")
 .replace("<header><h1>","{#if show_picker}<div behavior-scope=\"people_picker\"><button class=\"hide-picker\" on:click={hide_picker()}>Hide picker</button></div>{/if}<header><h1>");
    super::run_browser(
        example_source(&source),
        &format!(
            "{SETUP}{}",
            r#"
const fetchOriginal=globalThis.fetch;let finish,signal;
globalThis.fetch=(url,options)=>{if(String(url)==='/demo-api/create_company'){signal=options.signal;const row=JSON.parse(options.body);return new Promise(resolve=>{finish=()=>resolve(new Response(JSON.stringify({...row,id:'p6-delayed',owner:null,version:1}),{headers:{'content-type':'application/json'}}));});}return fetchOriginal(url,options);};
input('.secondary-name','Delayed result');q('.secondary-save').click();await wait(()=>!!finish);
q('.people-link').click();await wait(()=>q('dialog').open);q('.leave').click();await wait(()=>!q('.secondary-name'));
expect(signal.aborted,'view removal aborts IO');finish();await new Promise(r=>setTimeout(r,60));
expect(a.config.state['$behavior$secondary$message'].value==='','late response cannot restore removed behavior state');
q('.companies-link').click();await wait(()=>q('.secondary-name'));
expect(!a.actions.secondary_save.pending&&!a.actions.secondary_save.failure,'remount does not inherit stale execution failure');
q('.hide-picker').click();await wait(()=>!q('.hide-picker'));expect(a.resources['$behavior$people_picker$page'].data===null,'view removal retires resource data');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p6_external_policy_and_preference_session_are_enforced() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
const anchor=q('a[href="https://example.com/"]');expect(!!anchor,'approved external href');
const op=p6Test.operation(a,'write_preference','mutation');await p6Test.browserRequest(op,'compact',new AbortController().signal);
const read=p6Test.operation(a,'read_preference','query');const rotated={...read,provider:{...read.provider,configuration:{...read.provider.configuration,session:'different'}}};expect((await p6Test.browserRequest(rotated,{},new AbortController().signal)).value===null,'session scope isolation');
let rejected=false;try{await p6Test.browserRequest(op,'x'.repeat(500),new AbortController().signal);}catch(e){rejected=e.code==='VALUE_REJECTED';}expect(rejected,'preference aggregate size checked before write');
expect((await p6Test.browserRequest(read,{},new AbortController().signal)).value==='compact','rejected write preserves prior value');
const setItem=Storage.prototype.setItem;Storage.prototype.setItem=function(){throw new DOMException('synthetic quota','QuotaExceededError');};
let unavailable=null;try{await p6Test.browserRequest(op,'comfortable',new AbortController().signal);}catch(e){unavailable=e.code;}finally{Storage.prototype.setItem=setItem;}
expect(unavailable==='PREFERENCE_UNAVAILABLE','storage failure is a preference fault, not a DOMException code');
expect((await p6Test.browserRequest(read,{},new AbortController().signal)).value==='compact','failed storage write preserves prior value');
"#
        ),
    );
}
const SETUP: &str = r#"
const wait=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('timed out: '+f+' phase '+globalThis.p6Phase+' '+JSON.stringify([...p6Test.actors.values()].map(a=>({actions:a.actions,state:a.config.state,message:a.message}))));};
await wait(()=>document.documentElement.dataset.ready==='true');
const root=document.querySelector('[data-compartment=crm]'),q=s=>root.querySelector(s),a=p6Test.actors.get('crm');
const input=(s,value)=>{const el=q(s);el.value=value;el.dispatchEvent(new Event('input',{bubbles:true}));};
await wait(()=>q('li')&&q('li').textContent.length>0);
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p6_review_external_confirmation_outlives_io_deadline() {
    let mut out = example();
    let js = out.files.get_mut("app.js").unwrap();
    assert!(js.contains("location.assign(url)"));
    *js = js.replace(
        "location.assign(url)",
        "globalThis.p6ExternalDestination=url;const unload=new Event('beforeunload',{cancelable:true});dispatchEvent(unload);globalThis.p6DuplicateWarning=unload.defaultPrevented",
    );
    super::run_browser(
        out,
        &format!(
            "{SETUP}{}",
            r#"
input('.primary-name','Unsaved');q('a[href="https://example.com/"]').click();await wait(()=>q('dialog').open);
await new Promise(r=>setTimeout(r,11000));expect(q('dialog').open,'decision UI remains open after ordinary IO deadline');
q('.leave').click();await wait(()=>globalThis.p6ExternalDestination==='https://example.com/');
expect(!globalThis.p6DuplicateWarning,'accepted external navigation consumes one unload permission');
const later=new Event('beforeunload',{cancelable:true});dispatchEvent(later);expect(later.defaultPrevented,'later unconfirmed unload still warns about retained dirty drafts');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p6_review_query_invalidation_is_instance_local() {
    let source=include_str!("../../examples/p6-workspace.wodget")
 .replace("behavior Picker", "querydef Pages(input:Query)->Page {requires fetch:query(Query)->Page;request fetch(input);} behavior Picker")
 .replace("resource page:Page=read(Query {search:search,stage:\"\",sort:\"asc\",cursor:null,limit:limit});", "resource page:Page=use Pages(Query {search:search,stage:\"\",sort:\"asc\",cursor:null,limit:limit}){bind fetch=read;};")
 .replace("expose find;", "expose reload;action reload(){invalidate Pages where (input,result)=>true;} expose find;")
 .replace("action find=find_company;", "action find=find_company;action reload=reload_company;");
    super::run_browser(
        example_source(&source),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>a.resources['$behavior$company_picker$page'].status==='ready'&&a.resources['$behavior$people_picker$page'].status==='ready');
const originalFetch=globalThis.fetch;let companies=0,people=0;globalThis.fetch=(url,options)=>{if(String(url)==='/demo-api/p5_companies')companies++;if(String(url)==='/demo-api/p5_people')people++;return originalFetch(url,options);};
await p6Test.dispatch(a,'reload_company',[]);await wait(()=>companies===1&&a.resources['$behavior$company_picker$page'].status==='ready');
expect(people===0,'behavior invalidation cannot reach sibling query instance');
expect(a.config.resources['$behavior$company_picker$page'].query!==a.config.resources['$behavior$people_picker$page'].query,'query identities specialized per owner');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p6_review_popovers_follow_ancestor_visibility() {
    let source=include_str!("../../examples/p6-workspace.wodget")
 .replace("state current:Route","state outer_open:bool=true;state parent_open:bool=true;state child_open:bool=true;action outer_close(){set outer_open=false;}action outer_show(){set outer_open=true;}action parent_close(){set parent_open=false;}state current:Route")
 .replace("<header><h1>",r#"<button class="outer-show" on:click={outer_show()}>Open</button><dialog class="outer-dialog" open={outer_open} aria-label="Nested owner" on:cancel={outer_close()}><button id="parent-anchor">Parent anchor</button><aside class="parent-popup" anchor="parent-anchor" popover={parent_open} on:cancel={parent_close()}><button id="child-anchor">Child anchor</button><div class="child-popup" anchor="child-anchor" popover={child_open} on:cancel={parent_close()}><button class="outer-close" on:click={outer_close()}>Close dialog</button><button class="parent-close" on:click={parent_close()}>Close parent</button></div></aside></dialog><header><h1>"#);
    super::run_browser(
        example_source(&source),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>root.querySelectorAll(':popover-open').length===2);q('.outer-close').click();await wait(()=>!q('.outer-dialog').open);expect(root.querySelectorAll(':popover-open').length===0,'closing modal hides nested top-layer popovers');
expect(a.config.state.parent_open.value&&a.config.state.child_open.value,'closure did not rely on resetting application booleans');
q('.outer-show').click();await wait(()=>root.querySelectorAll(':popover-open').length===2);q('.parent-close').click();await wait(()=>root.querySelectorAll(':popover-open').length===0);expect(a.config.state.child_open.value,'child hidden by ancestor ownership');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p6_two_pickers_and_forms_are_independent() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
input('.company-search','Aster');await wait(()=>q('.company-search').value==='Aster');expect(q('.people-search').value==='','picker inputs independent');
input('.primary-name','P6 Main');input('.secondary-name','P6 Quick');
q('.primary-save').click();q('.secondary-save').click();
await wait(()=>q('.primary-result').textContent==='P6 Main'&&q('.secondary-result').textContent==='P6 Quick');
expect(q('.primary-name').value==='P6 Main'&&q('.secondary-name').value==='P6 Quick','independent owned form drafts');
expect(a.config.state['$behavior$primary$entry'].value.owner!==a.config.state['$behavior$secondary$entry'].value.owner,'separate form owners');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p6_native_links_guard_history_and_view_lifetime() {
    super::run_browser(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
expect(q('.people-link').getAttribute('href')==='/people','real href');
const modified=new MouseEvent('click',{bubbles:true,cancelable:true,ctrlKey:true,button:0});q('.people-link').dispatchEvent(modified);expect(!modified.defaultPrevented,'modified activation stays native');
globalThis.p6Phase='first';input('.secondary-name','Retire this draft');q('.people-link').click();await wait(()=>q('dialog').open);expect(location.pathname!=='/people','guard precedes navigation');
q('.stay').click();await wait(()=>!q('dialog').open&&!Object.values(a.actions).some(x=>x.pending));expect(q('.secondary-name').value==='Retire this draft','cancel preserves view');
globalThis.p6Phase='second';q('.people-link').click();await wait(()=>q('dialog').open);q('.leave').click();await wait(()=>location.pathname==='/people'&&!q('.secondary-name'));
expect(a.config.state['$behavior$secondary$entry'].value.draft.name==='','view owned state reset');
expect(a.config.state['$behavior$secondary$edited'].value===false,'view owned public intent reset');
history.back();await wait(()=>location.pathname!=='/people'&&q('.secondary-name'));expect(q('.secondary-name').value==='','fresh view state');
globalThis.p6Phase='forward cancel';input('.primary-name','Retained draft');history.forward();await wait(()=>q('dialog').open);q('.stay').click();await wait(()=>!q('dialog').open&&!Object.values(a.actions).some(x=>x.pending));expect(location.pathname!=='/people','back/forward cancellation restores entry');
globalThis.p6Phase='forward confirm';history.forward();await wait(()=>q('dialog').open);q('.leave').click();await wait(()=>location.pathname==='/people');expect(q('.primary-name').value==='Retained draft','actor state survives outlet');
expect(p6Test.navigationGuards.size===1&&p6Test.historySubscribers.size===1,'one guard and history subscription');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p6_owned_services_popover_preferences_and_mobile() {
    super::run_browser_profile(
        example(),
        &format!(
            "{SETUP}{}",
            r#"
await wait(()=>a.config.state.clock_value.value>0);
q('.settings').focus();document.dispatchEvent(new KeyboardEvent('keydown',{key:'k',ctrlKey:true,bubbles:true,cancelable:true}));
await wait(()=>q('aside').matches(':popover-open'));expect(q('aside').contains(document.activeElement),'popover focus');
q('.density').click();await wait(()=>q('.muted').textContent.includes('Compact'));
const read=p6Test.operation(a,'read_preference','query');const saved=await p6Test.browserRequest(read,{},new AbortController().signal);expect(saved.value==='compact','schema preference persisted');
const foreign=await p6Test.browserRequest({...read,actor:'other'}, {},new AbortController().signal);expect(foreign.value===null,'actor preference isolation');
document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));await wait(()=>!q('aside').matches(':popover-open'));expect(document.activeElement===q('.settings'),'focus restored');
q('.primary-name').focus();q('.primary-name').dispatchEvent(new KeyboardEvent('keydown',{key:'k',ctrlKey:true,bubbles:true,cancelable:true}));expect(!q('aside').matches(':popover-open'),'shortcut ignores editable fields');
const lifetime=a.lifetime;lifetime.dispose();expect(p6Test.hostMounts.size===0&&p6Test.navigationGuards.size===0&&p6Test.viewServices.size===0,'all browser services released');
"#
        ),
        false,
        (390, 844),
        false,
    );
}
