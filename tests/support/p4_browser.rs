use serde_json::json;
use wodget::{artifacts::Artifacts, check::Policy, forms};
fn fixture() -> Artifacts {
    let p: Policy =
        serde_json::from_str(include_str!("../../examples/p4-company-policy.json")).unwrap();
    let source = include_str!("../../examples/p4-company.wodget").replace(
        " record CompanyDraft",
        " record Pair {a:text;b:text;} record Nested {pair:Pair;} record CompanyDraft",
    );
    let mut out = wodget::compile(&source, &p).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.p4Test={actors,dispatch,formOp,formEdit,formInitial,typed};\ntry{\n for(const d of Object.values(program.data))",1);
    out
}
const READY: &str = r#"
const until=async f=>{for(let i=0;i<300;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('P4 timeout');};
const a=p4Test.actors.get('editor'),root=document.querySelector('[data-compartment=editor]'),value=n=>a.config.state[n].value;
await until(()=>value('loaded')&&!a.resources.company.pending);
expect(value('message')==='Ready','initial load clears loading status');
const edit=(selector,v)=>{const input=root.querySelector(selector);input.value=v;input.dispatchEvent(new Event('input',{bubbles:true}));};
const originalFetch=globalThis.fetch;
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p4_forms_validation_refresh_inflight_create_inline_and_unknown() {
    super::run_browser(
        fixture(),
        &format!(
            "{READY}\n{}",
            r#"
let calls=0,hold=false,release,readFailure=false,lost=false;globalThis.fetch=async(url,options)=>{if(readFailure&&options?.method==='GET')return new Response('{}',{status:503,headers:{'content-type':'application/json'}});const response=await originalFetch(url,options);if(options?.method==='PATCH'){calls++;if(hold)await new Promise(r=>release=r);if(lost)throw Error('lost response');}return response;};
edit('.name','');root.querySelector('.save').click();await until(()=>value('details').submitted);expect(calls===0&&root.textContent.includes('Company name is required'),'invalid drafts do not dispatch');
edit('.name','Draft');edit('.revenue','1.');root.querySelector('.save').click();expect(calls===0&&value('details').draft.revenue==='1.','raw invalid numeric draft survives');
const input=root.querySelector('.revenue');input.focus();input.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));input.value='12.30';input.dispatchEvent(new InputEvent('input',{bubbles:true,isComposing:true}));expect(value('details').draft.revenue==='1.','IME draft unpublished');input.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true}));await until(()=>value('details').draft.revenue==='12.30');expect(document.activeElement===input,'validation preserves focus');
root.querySelector('.refresh').click();await until(()=>!a.resources.company.pending);expect(value('details').draft.name==='Draft','dirty draft survives refresh');
hold=true;root.querySelector('.save').click();await until(()=>release);edit('.name','Newer');release();await until(()=>!a.actions.save.pending);hold=false;
expect(value('details').draft.name==='Newer'&&value('details').baseline.name==='Draft'&&value('details').dirty,'acknowledgement merges with in-flight edit');
root.querySelector('.save').click();await until(()=>!a.actions.save.pending&&calls===2);expect(!value('details').dirty,'retry/newer draft accepted');
edit('.inline-name','Inline');root.querySelector('.inline-save').click();await until(()=>!a.actions.save_inline.pending&&calls===3);expect(value('inline').baseline.name==='Inline'&&!value('inline').dirty,'inline form canonical acceptance');
edit('.create-name','Created here');edit('.create-domain','new.example');root.querySelector('.create').click();await until(()=>value('created')!=='');expect(!value('creator').dirty&&value('creator').baseline.name==='Created here','create form canonical acceptance');
edit('.name','Saved but unread');hold=true;release=null;root.querySelector('.save').click();await until(()=>release);readFailure=true;release();await until(()=>!a.actions.save.pending);expect(value('details').dirty&&root.textContent.includes('Saved; refresh unavailable'),'ID-only receipt does not commit form before canonical read');readFailure=false;hold=false;
await until(()=>!a.resources.company.pending);root.querySelector('.reset').click();await until(()=>!value('details').dirty);edit('.name','Unknown');lost=true;root.querySelector('.save').click();await until(()=>!a.actions.save.pending);expect(value('uncertain')&&value('details').dirty&&root.querySelector('.save').disabled,'unknown write retains draft and blocks blind retry');globalThis.fetch=originalFetch;
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p4_rust_and_browser_form_transitions_agree() {
    let initial = forms::initial(json!({"name":"old"}), 7);
    let edited = forms::edit(&initial, "name", json!("sent"));
    let ticket = forms::capture(&edited);
    let newer = forms::edit(&edited, "name", json!("old"));
    let expected = forms::accept(&newer, &ticket, json!({"name":"SENT"}));
    super::run_browser(
        fixture(),
        &format!(
            "{READY}\n{}",
            format_args!(
                r#"
const type={{form:{{record:'NameDraft'}}}},f=p4Test.typed({newer},type),ticket={ticket};
const accepted=p4Test.formOp('form_accept',type,f,ticket,{{name:'SENT'}});
expect(JSON.stringify(accepted.draft)===JSON.stringify({expected}.draft)&&accepted.dirty===true&&accepted.accepted==={expected}.accepted,'Rust/JS merge agreement');
const reset=p4Test.formOp('form_reset',type,f,{{name:'replacement'}});expect(p4Test.formOp('form_accept',type,reset,ticket,{{name:'late'}})===reset,'reset retires submission');
const other=p4Test.typed({{...f,owner:8}},type);expect(p4Test.formOp('form_accept',type,other,ticket,{{name:'wrong'}})===other,'owner isolation');
const issue=p4Test.formOp('server_issue',{{record:'NameDraft'}},{{name:'x'}},'unknown_server_key','server','Generic');expect(issue.field===null,'unknown server fields become form issues');
const staleErrors=p4Test.formOp('form_errors',type,f,ticket,[issue]);expect(staleErrors.server_issues.length===0,'late server errors do not label newer input');
const nestedType={{form:{{record:'Nested'}}}},initial=p4Test.typed(p4Test.formInitial({{pair:{{a:'old',b:'B'}}}}),nestedType),nestedTicket=p4Test.formOp('form_capture',nestedType,initial);
const edited=p4Test.typed(p4Test.formEdit(initial,'pair',{{a:'new',b:'B'}}),nestedType),merged=p4Test.formOp('form_accept',nestedType,edited,nestedTicket,{{pair:{{b:'B',a:'new'}}}});
expect(!merged.dirty&&!merged.dirty_fields.pair,'canonical field order cannot change structural dirty equality');
"#
            )
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p4_review_regressions_refresh_and_create_uncertainty() {
    super::run_browser(
        fixture(),
        &format!(
            "{READY}\n{}",
            r#"
let patchCalls=0,createCalls=0,renamed='Refresh one',hold=false,release;
globalThis.fetch=async(url,options)=>{
 const response=await originalFetch(url,options);
 if(options?.method==='GET'&&renamed){const data=await response.json();data.name=renamed;return new Response(JSON.stringify(data),{headers:{'content-type':'application/json'}});}
 if(options?.method==='PATCH'){patchCalls++;if(hold)await new Promise(r=>release=r);}
 if(String(url).includes('/demo-api/create_company')){createCalls++;throw Error('create committed but response lost');}
 return response;
};
root.querySelector('.save').click();await until(()=>!a.actions.save.pending);expect(patchCalls===0,'clean save is a no-op');
root.querySelector('.refresh').click();await until(()=>value('details').draft.name==='Refresh one');
edit('.name','');root.querySelector('.save').click();await until(()=>value('details').submitted);edit('.name','Refresh one');renamed='Refresh two';root.querySelector('.refresh').click();await until(()=>value('details').draft.name==='Refresh two');expect(!value('details').dirty,'reverting invalid submission does not freeze refresh');
renamed=null;edit('.name','Sent');hold=true;root.querySelector('.save').click();await until(()=>release);edit('.name','Refresh two');root.querySelector('.refresh').click();await until(()=>!a.resources.company.pending);expect(value('details').draft.name==='Refresh two'&&value('details').baseline.name==='Refresh two','explicit pending guard preserves reverted in-flight input');release();await until(()=>!a.actions.save.pending);hold=false;expect(value('details').draft.name==='Refresh two'&&value('details').baseline.name==='Sent','canonical completion keeps reverted edit');
edit('.create-name','Only once');root.querySelector('.create').click();await until(()=>value('create_uncertain'));root.querySelector('.reset').click();await until(()=>!a.actions.replace_record.pending&&!value('details').dirty);expect(value('create_uncertain')&&root.querySelector('.create').disabled,'reading existing company cannot reconcile unknown creation');root.querySelector('.create').click();expect(createCalls===1,'uncertain create is not repeated');globalThis.fetch=originalFetch;
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p4_component_forms_have_independent_owned_lifetimes() {
    let source = r#"app "Owned components" {layout workspace;
      record Draft {name:text;}
      component Editor {
        form local:Draft={name:""};
        action edit(value:text){set local.draft.name=value;} action reset(){update local using f=>form_reset(f,Draft {name:""});}
        view {<section><input value={local.draft.name} on:input={edit(event.value)}><p>{local.dirty}</p><button on:click={reset()}>Reset</button></section>}
      }
      actor main {
        state visible:bool=true;
        action toggle(){set visible=!visible;}
        view {<button class="toggle" on:click={toggle()}>Toggle</button>{#if visible}<Editor></Editor>{/if}<Editor></Editor>}
      }
    }"#;
    let p:Policy=serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap();
    let mut out = wodget::compile(source, &p).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.p4Components={actors,formOp};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        out,
        r#"
      const a=p4Components.actors.get('main'),root=document.querySelector('[data-compartment=main]');
      const forms=()=>[...a.instances.values()].flatMap(c=>Object.values(c.state)).filter(s=>s.type.form);
      const before=forms().map(s=>s.value.owner);expect(before.length===2&&before[0]!==before[1],'independent form owners');
      const input=root.querySelector('input');input.value='One';input.dispatchEvent(new Event('input',{bubbles:true}));await new Promise(r=>setTimeout(r,20));
      expect(root.querySelectorAll('input')[0].value==='One'&&root.querySelectorAll('input')[1].value==='','independent drafts');
      const old=forms()[0],ticket=p4Components.formOp('form_capture',old.type,old.value);
      root.querySelector('.toggle').click();await new Promise(r=>setTimeout(r,20));root.querySelector('.toggle').click();await new Promise(r=>setTimeout(r,20));
      const fresh=forms().find(s=>!before.includes(s.value.owner));expect(!!fresh,'remount creates fresh form owner');
      expect(p4Components.formOp('form_accept',fresh.type,fresh.value,ticket,{name:'Late'})===fresh.value,'disposed owner cannot accept late acknowledgement');
    "#,
    );
}
