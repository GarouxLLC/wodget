use super::pn_example_browser::fixture;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use wodget::{
    artifacts::Artifacts,
    boundary::admission as boundary,
    modules,
    providers::neutral::{
        abi::{Delivery, Trust},
        admission::{self, Inputs},
        binding, contract, material,
    },
    web::{self, profile::Profile},
};

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn fixture(
    actors: usize,
    rows: usize,
    paragraph_bytes: usize,
    delivery: Delivery,
    trust: Trust,
) -> (Artifacts, Value, String) {
    let mut f = fixture::Fixture::new("http://127.0.0.1:19876", delivery, trust);
    let (delivery, trust) = (f.delivery, f.trust);
    let provider = format!(
        r#"({{create(){{return {{async invoke(input){{
        const count={paragraph_bytes}>0&&input.value.endsWith(':true')?700:{rows};
        const items=Array.from({{length:count}},(_,i)=>({{tag:'record',type:'types.ifc::Note',fields:[['body',{{tag:'text',value:'Control '+i+'x'.repeat({paragraph_bytes})}}],['id',{{tag:'text',value:String(i)}}]]}}));
        if(input.value.endsWith(':true'))items.reverse();
        return {{tag:'ok',value:{{tag:'list',items}}}};
    }},dispose(){{}}}};}}}})"#
    );
    let actor = r#"actor NAME {
        uses list_notes;
        state reverse:bool=false; state chosen:text="";
        resource rows:list<Note>=list_notes("NAME:"+text(reverse));
        derive items:list<Note>=value_or(rows.data,[]);
        action reorder(){set reverse=!reverse;}
        action select(id:text){set chosen=id;}
        view{<section><h2>NAME</h2><button class="reorder" on:click={reorder()}>Reverse</button>
        <p class="choice">{chosen}</p><p class="status">{rows.status}</p><div class="controls">
        {#each items as item key item.id}<button class="item" on:click={select(item.id)}>{item.body}</button>{/each}
        </div></section>}
    }"#;
    let actor = if paragraph_bytes > 0 {
        actor.replace(r#"{#each items as item key item.id}<button class="item" on:click={select(item.id)}>{item.body}</button>{/each}"#,r#"<p class="paragraph-count">{length(items)}</p><button class="store" on:click={remember()}>Store</button><p class="stored">{length(saved)}</p><p class="store-error">{value_or(remember.error, "")}</p>"#)
            .replace("action reorder()", "state saved:list<Note>=[]; action remember(){set saved=items;} action reorder()")
    } else {
        actor.into()
    };
    let source = format!(
        "app \"PN capacity\" {{import {{Note}} from \"./types.ifc\"; layout workspace;capability list_notes query(text)->list<Note>;style {{.controls {{display:flex;flex-wrap:wrap;gap:4px;}} .item {{padding:4px;}}}} {} }}",
        (0..actors)
            .map(|i| actor.replace("NAME", &format!("actor_{i}")))
            .collect::<String>()
    );
    let mut files = f.files();
    files.insert("app.ifc".into(), source.clone());
    let linked = modules::link("app.ifc", &files).unwrap();
    f.policy.operations.retain(|name, _| name == "list_notes");
    f.policy.providers.retain(|name, _| name == "list_notes");
    f.policy.actors = (0..actors)
        .map(|i| {
            (
                format!("actor_{i}"),
                serde_json::from_value(json!({"reads":[],"uses":["list_notes"]})).unwrap(),
            )
        })
        .collect();
    let mut raw = f.package.contracts.values().next().unwrap().clone();
    raw.operations.retain(|name, _| name == "list_notes");
    raw.operations
        .get_mut("list_notes")
        .unwrap()
        .ports
        .retain(|port| port.id.starts_with("pn."));
    let checked_contract = contract::validate(raw.clone()).unwrap();
    let digest = checked_contract.digest().to_owned();
    let mut manifest = f.package.bindings["notes.service"].clone();
    manifest.implementation_digest = hash(provider.as_bytes());
    manifest.source_digest = if delivery == Delivery::Bundled || trust == Trust::ConfinedAdapter {
        Some(hash(provider.as_bytes()))
    } else {
        None
    };
    manifest.configuration.contract_digest = digest.clone();
    manifest.exports.retain(|name, _| name == "list_notes");
    let export = manifest.exports.get_mut("list_notes").unwrap();
    export.contract_digest = digest.clone();
    export.ports.retain(|name, _| name.starts_with("pn."));
    let binding = binding::validate(
        manifest.clone(),
        &BTreeMap::from([(digest.clone(), checked_contract)]),
    )
    .unwrap();
    f.package.contracts = BTreeMap::from([(digest.clone(), raw.clone())]);
    f.package.bindings.insert("notes.service".into(), manifest);
    let mut grant = f.approval.bindings["notes.service"].clone();
    grant.digest = binding.digest().into();
    grant.exports.retain(|name, _| name == "list_notes");
    let export = grant.exports.get_mut("list_notes").unwrap();
    export.contract_digest = digest;
    export.ports.retain(|name, _| name.starts_with("pn."));
    f.approval.bindings.insert("notes.service".into(), grant);
    f.approval.actors = (0..actors)
        .map(|i| {
            (
                format!("actor_{i}"),
                BTreeMap::from([(
                    "list_notes".into(),
                    boundary::UseGrant {
                        binding: "notes.service".into(),
                        export: "list_notes".into(),
                    },
                )]),
            )
        })
        .collect();
    let inputs = Inputs::validate(f.package).unwrap();
    let checked = admission::check(
        &linked.program,
        &f.policy,
        Profile::Uix1,
        &inputs,
        &f.approval,
    )
    .unwrap();
    let material = material::validate(material::Material {
        source: provider.clone(),
        licenses: BTreeMap::from([("synthetic".into(), "Synthetic capacity fixture.\n".into())]),
        dependencies: vec![],
    })
    .unwrap();
    let mut out = if delivery == Delivery::Bundled {
        web::embed::emit_with_materials(
            &checked,
            &BTreeMap::from([("notes.service".into(), material)]),
        )
        .unwrap()
    } else {
        web::embed::emit(&checked).unwrap()
    };
    let metadata_bytes: usize = out
        .files
        .iter()
        .filter(|(name, _)| name.ends_with(".json"))
        .map(|(_, body)| body.len())
        .sum();
    let module_bytes = out.files["app.mjs"].len();
    let plans: serde_json::Map<String, Value> = f.environment["plans"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, plan)| plan["family"] != "transport")
        .map(|(id, plan)| (id.clone(), plan.clone()))
        .collect();
    let env = json!({"approval_digest":hash(&serde_json::to_vec(&serde_json::to_value(&f.approval).unwrap()).unwrap()),"implementation_digest":hash(provider.as_bytes()),"plans":plans,
        "source_bytes":source.len(),"material_bytes":provider.len(),"metadata_bytes":metadata_bytes,"module_bytes":module_bytes,"actors":actors,"controls":actors*rows,"contract":raw});
    out.files.insert("index.html".into(),"<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none';script-src 'self' 'unsafe-eval';style-src 'self';connect-src 'none'\"><link rel=\"stylesheet\" href=\"/app.css\"></head><body><script src=\"/ses.js\"></script><script src=\"/app.js\"></script></body></html>".into());
    out.files.insert("app.js".into(), "lockdown();".into());
    (out, env, provider)
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_rendered_hundred_actors_and_6400_keyed_controls() {
    for (delivery, trust) in [
        (Delivery::Runtime, Trust::TrustedHost),
        (Delivery::Bundled, Trust::ConfinedAdapter),
    ] {
        let start = std::time::Instant::now();
        let (mut out, environment, provider) = fixture(100, 64, 0, delivery, trust);
        let compile_ms = start.elapsed().as_millis();
        out.files
            .get_mut("app.js")
            .unwrap()
            .push_str(&wodget::providers::neutral::javascript::codec_source());
        let body = format!(
            r#"
const approved={environment},source={},trusted={},bundled={};
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const counts={{live:0,peak:0,created:0,disposed:0}},implementation={provider};
const factory={{create(args){{const instance=implementation.create(args);counts.created++;counts.live++;counts.peak=Math.max(counts.peak,counts.live);return {{invoke:instance.invoke,dispose(){{counts.live--;counts.disposed++;return instance.dispose();}}}};}}}};
const begin=performance.now();
const mount=await module.mount(root,{{bindings:bundled?{{}}:{{'notes.service':{{implementation_digest:approved.implementation_digest,factory}}}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{{approval_digest:approved.approval_digest}}}});
async function until(predicate){{for(let i=0;i<1000;i++){{if(predicate())return;await new Promise(resolve=>setTimeout(resolve,10));}}throw Error('capacity timeout: '+root.querySelectorAll('.item').length);}}
await until(()=>root.querySelectorAll('.item').length===6400);
const initialMs=Math.round(performance.now()-begin),actors=[...root.querySelectorAll('[data-compartment]')];
expect(actors.length===100,'100 live actor surfaces');
const before=actors.map(actor=>[...actor.querySelectorAll('.item')]);
for(const actor of actors)actor.querySelector('.reorder').click();
await until(()=>actors.every(actor=>actor.querySelector('.item').textContent==='Control 63'));
for(let a=0;a<actors.length;a++){{const buttons=[...actors[a].querySelectorAll('.item')];expect(buttons.length===64&&buttons.every((button,i)=>button===before[a][63-i]),'keyed nodes preserved for actor '+a);buttons[0].click();}}
await until(()=>actors.every(actor=>actor.querySelector('.choice').textContent==='63'));
const nodes=root.querySelectorAll('*').length;
const codec=pnCodec(approved.contract,approved.contract.operations.list_notes.limits),sample=Array.from({{length:64}},(_,i)=>({{id:String(i),body:'Control '+i}}));
const frame=codec.decodeFrame(approved.contract.operations.list_notes.output,codec.encode(approved.contract.operations.list_notes.output,sample));
const metrics={{...approved,contract:undefined,plans:undefined,initial_ms:initialMs,total_ms:Math.round(performance.now()-begin),dom_elements:nodes,payload_bytes_per_actor:frame.bytes,actor_payload_bytes:frame.bytes*100,ready_queue_items:0,mounts:1,invocation_peak:trusted?counts.peak:null,created:trusted?counts.created:null}};
mount.dispose();expect(root.childNodes.length===0,'capacity mount releases all actor surfaces');if(trusted)expect(counts.live===0&&counts.created===counts.disposed,'all measured invocations disposed');
document.body.dataset.capacity=JSON.stringify(metrics);
"#,
            serde_json::to_string(&provider).unwrap(),
            trust == Trust::TrustedHost,
            delivery == Delivery::Bundled
        );
        let root = super::run_browser_observed(out, &body);
        let html = std::fs::read_to_string(root.join("result.html")).unwrap();
        let encoded = html
            .split("data-capacity=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .replace("&quot;", "\"")
            .replace("&amp;", "&");
        let mut report: Value = serde_json::from_str(&encoded).unwrap();
        report["compile_ms"] = json!(compile_ms);
        report["delivery"] = json!(delivery);
        report["trust"] = json!(trust);
        std::fs::write(
            root.join("capacity.json"),
            serde_json::to_vec_pretty(&report).unwrap(),
        )
        .unwrap();
        eprintln!(
            "rendered PN capacity: {report}; evidence {}",
            root.display()
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_large_portable_paragraph_delivery_obeys_downstream_actor_budget() {
    let (out, environment, _) = fixture(1, 512, 3000, Delivery::Bundled, Trust::ConfinedAdapter);
    let body = format!(
        r#"
const approved={environment},module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const start=performance.now();
const mounted=await module.mount(root,{{bindings:{{}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{{approval_digest:approved.approval_digest}}}});
async function until(predicate){{for(let i=0;i<500;i++){{if(predicate())return;await new Promise(resolve=>setTimeout(resolve,10));}}throw Error('portable paragraph timeout: '+root.textContent);}}
await until(()=>root.querySelector('.paragraph-count')?.textContent==='512');
const acceptedMs=Math.round(performance.now()-start);
root.querySelector('.store').click();
await until(()=>root.querySelector('.stored').textContent==='512');
root.querySelector('.reorder').click();
await until(()=>root.querySelector('.paragraph-count').textContent==='700');
root.querySelector('.store').click();
await until(()=>root.querySelector('.store-error').textContent!=='');
expect(root.querySelector('.stored').textContent==='512','state write rejects over-budget value without replacing prior state');
expect(root.querySelector('.status').textContent==='ready','PN resource independently admits its larger approved payload');
document.body.dataset.paragraphDeliveryMs=String(acceptedMs);
document.body.dataset.paragraphBytes=String(Array.from({{length:512}},(_,i)=>3000+('Control '+i).length+String(i).length).reduce((a,b)=>a+b,0));
mounted.dispose();expect(root.childNodes.length===0,'portable paragraph data retires with actor');
"#
    );
    let evidence = super::run_browser_observed(out, &body);
    let html = std::fs::read_to_string(evidence.join("result.html")).unwrap();
    let metric = |name: &str| {
        html.split(&format!("{name}=\""))
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_owned()
    };
    eprintln!(
        "portable paragraph delivery: {} text bytes / {} ms; >2 MB state-write rejection verified; evidence {}",
        metric("data-paragraph-bytes"),
        metric("data-paragraph-delivery-ms"),
        evidence.display()
    );
}
