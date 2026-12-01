//! LAB-036: provider results in an interactive native CRM surface mounted
//! under the `trusted_document_observers` host contract.
//! IFC-FLOW4 (P18, N17): the mount asserts the declared host contract and
//! nothing about labels. The cases below are the outcomes of `pnAdmit` for a
//! program that declares the contract; the outcome for a program that does not
//! is in `private_services_browser.rs`. Browser evidence only, and only when
//! this ignored test is run.
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use wodget::{
    boundary::admission as grants,
    providers::neutral::{admission, authoring, binding, build, contract},
    web::profile::Profile,
};

/// Served paths of the three altered copies of the emitted module.
const ALTERED: [&str; 3] = [
    "app-other-profile.mjs",
    "app-other-scope.mjs",
    "app-without-feature.mjs",
];

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn trusted_document_provider_crm_requires_host_contract_and_preserves_outward_boundary() {
    let invocation = json!({"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"});
    let plan_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&invocation).unwrap())
    );
    let ports = json!({
        "pn.identity":{"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":plan_digest},
        "pn.completion":{"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":plan_digest}
    });
    let raw: contract::Contract = serde_json::from_value(json!({
        "schema_version":1,"abi":"pn2","codec":"pn_value1","schemas":{},
        "operations":{"read":{"kind":"query","input":{"kind":"text"},"output":{"kind":"text"},"ports":[
            {"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}},
            {"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}
        ],"limits":contract::Limits::default(),"errors":"host_failure1","retry":"no_automatic_retry"}}
    })).unwrap();
    let checked_contract = contract::validate(raw.clone()).unwrap();
    let digest = checked_contract.digest();
    let manifest: binding::Manifest = serde_json::from_value(json!({
        "schema_version":1,"id":"local.private","abi":"pn2","codec":"pn_value1",
        "delivery":"runtime","trust":"trusted_host","instance_scope":"invocation","implementation_digest":"a".repeat(64),
        "configuration":{"contract_digest":digest,"schema":{"kind":"text"},"custody":"browser","value":{"tag":"text","value":""}},
        "exports":{"read":{"contract_digest":digest,"operation":"read","ports":ports}}
    })).unwrap();
    let binding_digest = binding::validate(
        manifest.clone(),
        &BTreeMap::from([(digest.clone(), checked_contract)]),
    )
    .unwrap()
    .digest()
    .to_owned();
    let authorized: BTreeMap<String, grants::BindingGrant> = serde_json::from_value(json!({
        "local.private":{"digest":binding_digest,"delivery":"runtime","trust":"trusted_host","exports":{
            "read":{"contract_digest":digest,"operation":"read","kind":"query","limits":contract::Limits::default(),"ports":ports}
        }}
    })).unwrap();
    let source = r#"app "Private provider CRM" {browser host contract trusted_document_observers;layout workspace;
        asset red:image from "./red.png";
        capability fetch_customer query(text)->text;
        actor main {uses fetch_customer;
            state customer:text="";state draft:text="";
            state page:text="list";state modal:bool=false;state fault:bool=false;
            resource initial:text=fetch_customer("initial") ready arrived;
            action arrived(value:text){set customer=value;set draft=value;}
            action load(){await settled result=fetch_customer("refresh");match(result){Returned(value)=>{set customer=value;set draft=value;}Failed(failure)=>{}Cancelled=>{}Unknown(receipt)=>{}}}
            action edit(){set draft=customer;set page="edit";}
            action save(){set customer=draft;set page="list";}
            action show(){set modal=true;}action close(){set modal=false;}
            action fail_view(){set fault=true;}action repair(){set fault=false;}
            view{
                <button class="load" on:click={load()}>Refresh</button>
                <button class="show" on:click={show()}>Details</button>
                <button class="fail" on:click={fail_view()}>Exercise rejected candidate</button>
                <button class="repair" on:click={repair()}>Repair candidate</button>
                <img class="logo" src={red} alt="Synthetic logo">
                <p class="page">{page}</p>
                <p class="candidate">{if fault then customer + customer else "Accepted"}</p>
                {#if page == "list"}<table><tbody><tr><td class="customer">{customer}</td><td><button class="edit" on:click={edit()}>Edit customer</button></td></tr></tbody></table>{/if}
                {#if page == "edit"}<form on:submit={save()}><label for="draft">Customer</label><input id="draft" class="draft" required="true" bind:value={draft}><button class="save" type="submit">Save</button></form>{/if}
                <dialog class="details" aria-label="Customer details" open={modal}><p>{customer}</p><button class="close" on:click={close()}>Close</button></dialog>
            }
        }
    }"#;
    let linked = super::uix_assets_browser::assets::link(source, "module {}").unwrap();
    let selections = BTreeMap::from([(
        "fetch_customer".into(),
        grants::UseGrant {
            binding: "local.private".into(),
            export: "read".into(),
        },
    )]);
    let prepared = authoring::derive(&linked.program, &selections, &authorized).unwrap();
    // F20: the derived operation carries no label member.
    let operation = serde_json::to_value(&prepared.policy.operations["fetch_customer"]).unwrap();
    assert!(
        operation.get("accepts").is_none() && operation.get("returns").is_none(),
        "{operation}"
    );
    let inputs = admission::Inputs::validate(admission::Package {
        schema_version: 1,
        contracts: BTreeMap::from([(digest, raw)]),
        bindings: BTreeMap::from([("local.private".into(), manifest)]),
    })
    .unwrap();
    let plan = build::Plan::parse(
        r#"{"schema_version":2,"target":"embed_static","materials":{},"asset_delivery":"inline"}"#,
    )
    .unwrap();
    let checked = plan
        .admit(
            &linked.program,
            &prepared.policy,
            Profile::Uix1,
            &inputs,
            &prepared.approval,
        )
        .unwrap();
    let mut out = plan.emit(&checked, &BTreeMap::new()).unwrap();
    out.files.insert("index.html".into(), "<!doctype html><html><head><meta charset=\"utf-8\"><link rel=\"stylesheet\" href=\"/app.css\"></head><body><script src=\"/ses.js\"></script><script src=\"/app.js\"></script></body></html>".into());
    out.files.insert("app.js".into(), "lockdown();".into());
    // P18, N17: three copies of the emitted module whose own requirement names
    // another profile or scope, or lacks the feature. The compiler never emits
    // these. They are served beside `app.mjs`, so the page imports them under
    // the policy it is really served with (`script-src 'self'`).
    let quoted = |value: serde_json::Value| {
        let text = serde_json::to_string(&value.to_string()).unwrap();
        text[1..text.len() - 1].to_owned()
    };
    let required = json!({"profile":"trusted-document-v1","scope":"document"});
    for (path, from, to) in [
        (
            ALTERED[0],
            quoted(required.clone()),
            quoted(json!({"profile":"other-document-v1","scope":"document"})),
        ),
        (
            ALTERED[1],
            quoted(required),
            quoted(json!({"profile":"trusted-document-v1","scope":"actor"})),
        ),
        (
            ALTERED[2],
            format!(",{}", quoted(json!("UIX-02.trusted-document-host"))),
            String::new(),
        ),
    ] {
        let module = &out.files["app.mjs"];
        assert_eq!(
            module.matches(from.as_str()).count(),
            1,
            "the module states this once: {from}"
        );
        let altered = module.replacen(from.as_str(), &to, 1);
        out.files.insert(path.into(), altered);
    }
    let body = format!(
        "const approval_digest={},plans={},altered={};\n{}",
        serde_json::to_string(checked.approval_digest()).unwrap(),
        json!({plan_digest:invocation}),
        json!(ALTERED),
        r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const until=async(f,m)=>{for(let i=0;i<300&&!f();i++)await new Promise(r=>setTimeout(r,10));expect(f(),m);};
const storageBefore=[JSON.stringify(Object.entries(localStorage)),JSON.stringify(Object.entries(sessionStorage))];
let pending=null,factories=0,calls=0,disposed=0,cancellations=0;const contexts=[];
const factory={create(){factories++;return {invoke(input,context){calls++;contexts.push(context);context.cancel.on(()=>cancellations++);return new Promise(resolve=>pending=resolve);},dispose(){disposed++;}};}};
const environment={bindings:{'local.private':{implementation_digest:'a'.repeat(64),factory}},plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest}};
const matching={presentation:{profile:'trusted-document-v1'}};
const outcome=async(candidate,env)=>{let code='MOUNTED',surface=null;try{surface=await candidate.mount(root,env);}catch(error){code=error?.code??'UNCODED';}if(surface)surface.dispose();expect(factories===0&&calls===0&&!root.childNodes.length,'admission precedes factories and actor surfaces: '+code);return code;};
// P18, N17: the program requires the profile and the host supplies none, or another one.
for(const extra of [{},{presentation:{profile:'public-document-v1'}},{presentation:{profile:'private-document-v1'}}])
 expect(await outcome(module,{...environment,...extra})==='CAP_DENIED','a host that does not supply the required profile is denied: '+JSON.stringify(extra));
// The host member is closed: the label-era `actors` member is not part of it.
expect(await outcome(module,{...environment,presentation:{profile:'trusted-document-v1',actors:{main:'private'}}})==='PROTOCOL_ERROR','the host presentation member admits exactly `profile`');
// P18, N17: a module whose own requirement names another profile or scope, or
// lacks the feature, is refused whatever the host supplies. The three altered
// copies are served beside `app.mjs` only to reach that branch.
expect(altered.length===3,'three altered modules');
for(const path of altered){const candidate=await import('/'+path);expect(candidate!==module,'the altered copy is its own module: '+path);expect(await outcome(candidate,{...environment,...matching})==='UIX_PROFILE','a requirement other than the trusted-document profile, scope and feature is a profile fault: '+path);}
// Present and matching: the mount is admitted.
const mounted=await module.mount(root,{...environment,...matching});
const q=s=>root.querySelector(s);
await until(()=>pending!==null,'private initial resource invoked');
let finish=pending;pending=null;finish({tag:'ok',value:{tag:'text',value:'Synthetic customer'}});
await until(()=>q('.customer')?.textContent==='Synthetic customer','private provider result rendered in native table');
await until(()=>q('.logo')?.complete&&q('.logo').naturalWidth===1,'inline image decoded');
expect(q('.logo').src.startsWith('data:image/png;base64,'),'private presentation uses sealed inline image');
q('.edit').click();await until(()=>q('.draft')!==null&&q('.page').textContent==='edit','private in-memory navigation opens editor');
q('.draft').value='';q('.draft').dispatchEvent(new Event('input',{bubbles:true}));q('.save').click();
await until(()=>document.activeElement===q('.draft'),'native invalid-form focus is permitted private presentation');
expect(q('.page').textContent==='edit','invalid submission retains editor');
q('.draft').value='Edited synthetic customer';q('.draft').dispatchEvent(new Event('input',{bubbles:true}));
document.documentElement.dataset.testKey='Tab';await until(()=>!document.documentElement.dataset.testKey,'native Tab delivered');
expect(document.activeElement===q('.save'),'private editing preserves native sequential interaction');
q('.save').click();await until(()=>q('.customer')?.textContent==='Edited synthetic customer','private form saves and navigates locally');
q('.show').click();await until(()=>q('.details').open,'private modal opens');q('.close').click();await until(()=>!q('.details').open,'private modal closes');
for(const text of ['Long synthetic customer '.repeat(150),'Short synthetic customer']){
 root.style.width='240px';q('.load').click();await until(()=>pending!==null,'private refresh invoked');
 finish=pending;pending=null;finish({tag:'ok',value:{tag:'text',value:text}});
 await until(()=>q('.customer')?.textContent===text,'private result permits reflow');window.scrollTo(0,document.body.scrollHeight);
 if(text.length>2048){
  // The provider result itself is valid. Only the private render expression
  // doubles it beyond the existing 4096-byte candidate text bound.
  const accepted=q('.customer'),actor=q('[data-compartment=main]'),load=q('.load');load.focus();q('.fail').click();
  await until(()=>actor.hasAttribute('data-runtime-error'),'genuine private candidate expression rejected');
  expect(actor.dataset.runtimeError==='VALUE_REJECTED','candidate text bound rejects the doubled private string');
  expect(q('.customer')===accepted&&accepted.textContent===text&&q('.candidate').textContent==='Accepted','rejected candidate preserves accepted private table and publishes no partial expression');
  expect(document.activeElement===load&&root.querySelector('[data-ifc-runtime-error]'),'retained candidate failure keeps focus and exposes owned recovery');
  expect(!actor.dataset.recoveryDiagnostic.includes(text),'recovery diagnostic contains no private value');
  const callsBeforeRepair=calls;q('.repair').click();
  await until(()=>!actor.hasAttribute('data-runtime-error')&&!root.querySelector('[data-ifc-runtime-error]'),'private candidate repair clears recovery');
  expect(q('.customer')===accepted&&calls===callsBeforeRepair,'repair retains accepted node and issues no provider effect');
 }
}
expect(calls===3&&factories===3,'one independently authorized invocation per query');
expect(!root.querySelector('[data-runtime-error]'),'private UI has no unresolved candidate recovery');
const retiredButton=q('.load');retiredButton.click();await until(()=>pending!==null,'deferred private refresh started before disposal');
const late=pending,retiredContext=contexts.at(-1);pending=null;
mounted.dispose();await until(()=>disposed===4,'pending private provider disposed with its mount');
expect(!root.childNodes.length&&cancellations===1&&retiredContext.cancel.cancelled,'retirement removes surface and delivers cancellation once');
let retiredRegistrationRejected=false;try{retiredContext.cancel.on(()=>{throw Error('retired callback retained');});}catch{retiredRegistrationRejected=true;}
expect(retiredRegistrationRejected,'retired invocation cannot retain a new callback');
const replacement=await module.mount(root,{...environment,...matching});
await until(()=>pending!==null,'replacement has a fresh initial resource');finish=pending;pending=null;
finish({tag:'ok',value:{tag:'text',value:'Replacement synthetic customer'}});
await until(()=>q('.customer')?.textContent==='Replacement synthetic customer'&&disposed===5,'fresh mount publishes only its own private completion');
await until(()=>q('.logo')?.complete&&q('.logo').naturalWidth===1,'replacement image decode settled');
await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
const replacementNode=q('.customer'),counts=[factories,calls,disposed,cancellations];let lateMutations=0;
const observer=new MutationObserver(records=>lateMutations+=records.length);observer.observe(root,{subtree:true,childList:true,characterData:true,attributes:true});
late({tag:'ok',value:{tag:'text',value:'Retired private result must never publish'}});retiredButton.click();
await new Promise(resolve=>setTimeout(resolve,50));observer.disconnect();
expect(q('.customer')===replacementNode&&replacementNode.textContent==='Replacement synthetic customer'&&lateMutations===0,'late private completion cannot republish or alter replacement DOM');
expect(JSON.stringify([factories,calls,disposed,cancellations])===JSON.stringify(counts),'retired controls and completion retain no invocation or callback effects');
expect(JSON.stringify(Object.entries(localStorage))===storageBefore[0]&&JSON.stringify(Object.entries(sessionStorage))===storageBefore[1],'presentation writes no persistent storage');
replacement.dispose();expect(!root.childNodes.length&&disposed===5,'replacement surface and all provider lifetimes retire');
"#
    );
    let evidence = super::run_browser_observed(out, &body);
    let events: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(evidence.join("network.json")).unwrap()).unwrap();
    let base = events
        .iter()
        .find(|event| {
            event["type"] == "Document" && event["url"].as_str().unwrap().starts_with("http:")
        })
        .unwrap()["url"]
        .as_str()
        .unwrap();
    for event in &events {
        let url = event["url"].as_str().unwrap();
        // The three altered modules are same-origin files of this test.
        assert!(
            url.starts_with("data:")
                || [
                    "",
                    "app.css",
                    "app.js",
                    "ses.js",
                    "browser-test.js",
                    "app.mjs",
                    "favicon.ico"
                ]
                .iter()
                .chain(&ALTERED)
                .any(|path| url == format!("{base}{path}")),
            "unexpected outward request: {event}"
        );
    }
}
