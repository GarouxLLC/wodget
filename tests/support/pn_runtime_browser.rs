use serde_json::json;
use wodget::{
    ast::Value,
    providers::neutral::{
        codec,
        contract::{self, Contract, Limits, Type},
        javascript,
    },
};

fn assert_observed_requests(root: &std::path::Path, additional: &[String]) {
    let events: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(root.join("network.json")).unwrap()).unwrap();
    let document = events
        .iter()
        .find(|event| event["type"] == "Document")
        .unwrap();
    let base = document["url"].as_str().unwrap();
    assert!(base.starts_with("http://127.0.0.1:") && base.ends_with('/'));
    assert!(
        events
            .iter()
            .any(|event| event["url"] == format!("{base}app.mjs")),
        "CDP observed installed module"
    );
    let mut allowed: Vec<_> = [
        "",
        "app.css",
        "app.js",
        "ses.js",
        "browser-test.js",
        "app.mjs",
        "favicon.ico",
    ]
    .into_iter()
    .map(|path| format!("{base}{path}"))
    .collect();
    allowed.extend_from_slice(additional);
    for event in events {
        let url = event["url"].as_str().unwrap();
        assert!(
            allowed.iter().any(|a| a == url),
            "unexpected CDP-observed request: {event}"
        );
        assert!(!url.contains("/session"));
        assert!(
            event["redirect_from"].is_null(),
            "unexpected redirect: {event}"
        );
    }
}

fn contract() -> contract::CheckedContract {
    let c: Contract = serde_json::from_value(json!({
        "schema_version":1,"abi":"pn2","codec":"pn_value1",
        "schemas":{
            "Id":{"kind":"scalar","scalar":{"kind":"integer","bits":64,"signed":false}},
            "Money":{"kind":"scalar","scalar":{"kind":"decimal","precision":38,"scale":2}},
            "Time":{"kind":"scalar","scalar":{"kind":"instant"}},
            "Row":{"kind":"record","fields":{"id":{"kind":"named","name":"Id"},"memo":{"kind":"option","item":{"kind":"text"}}}},
            "Result":{"kind":"union","variants":{"absent":null,"found":{"kind":"named","name":"Row"},"optional":{"kind":"option","item":{"kind":"number"}}}},
            "Names":{"kind":"record","fields":{"__proto__":{"kind":"text"},"constructor":{"kind":"bool"}}}
        },
        "operations":{"read":{"kind":"query","input":{"kind":"text"},"output":{"kind":"text"},"ports":[],"limits":Limits::default(),"errors":"host_failure1","retry":"no_automatic_retry"}}
    })).unwrap();
    contract::validate(c).unwrap()
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_portable_document_wire_measurement_does_not_reparse() {
    let mut raw = contract().contract().clone();
    for (name, definition) in [
        (
            "Paragraph",
            json!({"kind":"record","fields":{"text":{"kind":"text"}}}),
        ),
        (
            "PortableDocument",
            json!({"kind":"record","fields":{"title":{"kind":"text"},"paragraphs":{"kind":"list","item":{"kind":"named","name":"Paragraph"}}}}),
        ),
    ] {
        raw.schemas
            .insert(name.into(), serde_json::from_value(definition).unwrap());
    }
    let checked = contract::validate(raw).unwrap();
    let body = format!(
        "const isolatedCodec=(()=>{{const JSON=Object.freeze({{stringify:globalThis.JSON.stringify,parse(){{throw Error('unexpected reparse');}}}});{}\nreturn pnCodec;}})();\nconst contract={},limits={};\n{}",
        javascript::codec_source(),
        serde_json::to_string(checked.contract()).unwrap(),
        serde_json::to_string(&Limits::default()).unwrap(),
        r#"
const codec=isolatedCodec(contract,limits),type={kind:'named',name:'PortableDocument'};
const input={title:'Synthetic portable document',paragraphs:Array.from({length:2048},(_,i)=>({text:String(i).padStart(8,'0')+'x'.repeat(4088)}))};
const start=performance.now(),encoded=codec.encode(type,input),encodedAt=performance.now(),frame=codec.decodeFrame(type,encoded),decodedAt=performance.now();
expect(frame.value!==input&&Object.isFrozen(frame.value)&&Object.isFrozen(frame.value.paragraphs),'detached immutable portable document');
expect(frame.value.paragraphs.length===2048&&frame.value.paragraphs[2047].text===input.paragraphs[2047].text&&frame.bytes>8388608,'eight MiB text plus typed structure admitted');
document.body.dataset.pnDocumentBytes=String(frame.bytes);document.body.dataset.pnDocumentEncodeMs=String(Math.round(encodedAt-start));document.body.dataset.pnDocumentDecodeMs=String(Math.round(decodedAt-encodedAt));
"#
    );
    let root =
        super::run_browser_profile_evidence(super::example(), &body, false, (1440, 1600), false);
    let html = std::fs::read_to_string(root.join("result.html")).unwrap();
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
        "portable document: {} encoded bytes, {} ms encode, {} ms decode; JSON.parse disabled",
        metric("data-pn-document-bytes"),
        metric("data-pn-document-encode-ms"),
        metric("data-pn-document-decode-ms")
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_extended_provider_values_match_rust_without_truncation() {
    let mut wire = serde_json::to_value(contract().contract()).unwrap();
    wire["schema_version"] = json!(2);
    wire["schemas"]["Money"]["scalar"] = json!({"kind":"decimal","precision":1000,"scale":2});
    wire["schemas"]["Json"] = json!({"kind":"scalar","scalar":{"kind":"json"}});
    let c = contract::parse(&wire.to_string()).unwrap();
    let limits = Limits {
        bytes: 0,
        nodes: 0,
        depth: 64,
        items: 0,
    };
    let mut cases = vec![];
    for (ty, actor) in [
        (Type::Text, json!("complete".repeat(1000))),
        (
            Type::Named {
                name: "Money".into(),
            },
            json!(format!("{}.12", "9".repeat(998))),
        ),
        (
            Type::Named {
                name: "Json".into(),
            },
            json!(" {\"n\":9007199254740993,\"data\":[null,true,{\"__proto__\":1}]} "),
        ),
        (
            Type::List {
                item: Box::new(Type::Bool),
            },
            json!(vec![true; 100_001]),
        ),
    ] {
        let value: Value = serde_json::from_value(actor.clone()).unwrap();
        let pn: serde_json::Value =
            serde_json::from_str(&codec::encode(&c, &ty, &value, limits).unwrap()).unwrap();
        cases.push(json!({"ty":ty,"actor":actor,"pn":pn}));
    }
    let data = json!({"contract":c.contract(),"limits":limits,"cases":cases}).to_string();
    let script = format!(
        "{}\nconst fixture=JSON.parse({});\n{}",
        javascript::codec_source(),
        serde_json::to_string(&data).unwrap(),
        r#"
const codec=pnCodec(fixture.contract,fixture.limits),canonical=v=>JSON.stringify(v,(_,x)=>x&&typeof x==='object'&&!Array.isArray(x)?Object.fromEntries(Object.keys(x).sort().map(k=>[k,x[k]])):x);
for(const c of fixture.cases){const pn=codec.encode(c.ty,c.actor);expect(canonical(pn)===canonical(c.pn),'extended Rust encoding parity');expect(canonical(codec.decode(c.ty,pn))===canonical(c.actor),'complete extended decoding');}
for(const raw of ['{"x":1,"x":2}','{"x":1,"\\u0078":2}','[1,]','NaN']){let rejected=false;try{codec.encode({kind:'named',name:'Json'},raw);}catch{rejected=true;}expect(rejected,'invalid JSON scalar rejected');}
"#
    );
    super::run_browser(super::example(), &script);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_complete_values_cross_actor_and_host_boundaries() {
    let values = include_str!("../../src/runtime/values.rs")
        .split("r#\"")
        .nth(1)
        .unwrap()
        .split("\"#;")
        .next()
        .unwrap();
    let transport = include_str!("../../src/runtime/provider_transport.rs")
        .split("r#\"")
        .nth(1)
        .unwrap()
        .split("\"#;")
        .next()
        .unwrap();
    let accounting = include_str!("../../src/runtime/provider.rs")
        .split("const pnTransportLimit")
        .nth(1)
        .unwrap()
        .split("function pnDispose")
        .next()
        .unwrap();
    let retention = include_str!("../../src/runtime/documents.rs")
        .split("function contentRetain")
        .nth(1)
        .unwrap()
        .split("function contentImport")
        .next()
        .unwrap();
    let script = format!(
        r#"
const fail=code=>{{throw Error(code);}},pnFault=fail,pnErrors=new WeakMap(),harden=v=>v,contentBranded=()=>false,referenceBrands=new WeakSet();
const program={{valueProfile:'complete',records:{{Row:{{text:'text',items:{{list:'bool'}}}}}},scalars:{{}},unions:{{}}}};
const metadata={{contracts:{{extended:{{schema_version:2}}}}}};
{values}
const row={{text:'x'.repeat(2100000),items:Array(20001).fill(true)}},actor={{}};
expect(typedLocal(actor,row,{{record:'Row'}}).items.length===20001,'actor input complete');
expect(typedLocal(actor,{{tag:'Returned',value:row}},{{outcome:{{record:'Row'}}}}).value.text.length===2100000,'settled outcome complete');
expect(typedLocal(actor,[row],{{list:{{record:'Row'}}}})[0].text.length===2100000,'state/ready wrappers complete');
let rejected=false;try{{typedLocal(actor,{{...row,unexpected:true}},{{record:'Row'}});}}catch{{rejected=true;}}expect(rejected,'shape remains closed');
(()=>{{const program={{records:{{}},scalars:{{}},unions:{{}}}},metadata={{contracts:{{legacy:{{schema_version:1}},extended:{{schema_version:2}}}}}};{values}
for(const [value,type]of [['x'.repeat(4097),'text'],[Array(1001).fill(true),{{list:'bool'}}]]){{let denied=false;try{{typedLocal(actor,value,type);}}catch{{denied=true;}}expect(denied,'unselected complete profile stays bounded even with a revision-2 provider');}}
}})();
const pnTransportLimit{accounting}
pnChargeTransport(2000000000,true);expect(pnCompleteTransportBytes===2000000000,'complete transport has no legacy retained-byte ceiling');pnChargeTransport(-2000000000,true);
let bounded=false;try{{pnChargeTransport(2000000000);}}catch{{bounded=true;}}expect(bounded&&pnTransportBytes===0,'legacy transport ceiling retained');
const contentStore={{}};let releases=0;const contentRelease=()=>releases++;
function contentRetain{retention}
contentRetain(actor,{{}},Array(2000001).fill(true));expect(releases===1,'initializing document custody does not cap ordinary values');
{plans}
{transport}
const plan={{schema_version:2,family:'transport',audience:'test',destination:'https://example.invalid',transport:{{origin:'https://example.invalid',path:[{{kind:'literal',value:'invoke'}}],query:{{}},method:'POST',headers:{{}},credential_headers:{{}},credentials:'omit',request_bytes:0,response_bytes:0,deadline_ms:60000,evaluator:{{schema_version:1,rules:[{{status:200,body_sha256:null,headers:{{}},verdict:'applied',completion:{{tag:'ok',variant:null}}}}]}}}}}};
pnPlan(plan);let legacy=false;try{{pnPlan({{...plan,schema_version:1}});}}catch{{legacy=true;}}expect(legacy,'zero does not reinterpret legacy plans');
let calls=0,charged=0;
const host=pnTransport(plan,{{}},async(url,options)=>{{calls++;expect(options.body.length===70000,'complete request');return new Response(new Uint8Array(70000),{{status:200}});}},new AbortController().signal,()=>true,()=>{{}},fail,n=>charged+=n);
const response=await host.facet.issue({{path:{{}},query:{{}},headers:{{}},body:Array(70000).fill(7)}});
expect(response.body.length===70000&&calls===1,'zero means complete response, single issue');host.verify('ok',null,'done');host.dispose();expect(charged===0,'retained accounting released');
"#,
        plans = javascript::plan_source()
    );
    // pnPlan uses the same passive-object validator as the production codec host.
    let script = format!(
        "function pnObject(v,keys=null){{if(!v||typeof v!=='object'||Array.isArray(v))throw Error('object');const out={{...v}};if(keys&&(Object.keys(out).length!==keys.length||keys.some(k=>!Object.hasOwn(out,k))))throw Error('keys');return out;}}\n{script}"
    );
    super::run_browser(super::example(), &script);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_value_codec_matches_rust_and_rejects_active_or_unbounded_data() {
    let c = contract();
    let mut cases = vec![];
    for (ty, actor) in [
        (Type::Text, json!("😀 café")),
        (Type::Number, json!(1.25)),
        (Type::Number, json!(-0.0)),
        (Type::Bool, json!(true)),
        (
            Type::Option {
                item: Box::new(Type::Number),
            },
            json!(null),
        ),
        (
            Type::Option {
                item: Box::new(Type::Number),
            },
            json!(3),
        ),
        (
            Type::Named { name: "Id".into() },
            json!("18446744073709551615"),
        ),
        (
            Type::Named {
                name: "Money".into(),
            },
            json!("123456789012345678901234567890123456.78"),
        ),
        (
            Type::Named {
                name: "Time".into(),
            },
            json!("2026-11-04T12:01:00.123456789Z"),
        ),
        (
            Type::Named { name: "Row".into() },
            json!({"id":"7","memo":null}),
        ),
        (
            Type::Named {
                name: "Result".into(),
            },
            json!({"tag":"absent","value":null}),
        ),
        (
            Type::Named {
                name: "Result".into(),
            },
            json!({"tag":"found","value":{"id":"8","memo":"hello"}}),
        ),
        (
            Type::Named {
                name: "Result".into(),
            },
            json!({"tag":"optional","value":null}),
        ),
        (
            Type::Patch {
                record: "Row".into(),
            },
            json!({}),
        ),
        (
            Type::Patch {
                record: "Row".into(),
            },
            json!({"memo":null}),
        ),
        (
            Type::List {
                item: Box::new(Type::Named { name: "Row".into() }),
            },
            json!([{"id":"9","memo":"hi"}]),
        ),
        (
            Type::Named {
                name: "Names".into(),
            },
            json!({"__proto__":"plain field","constructor":true}),
        ),
    ] {
        let actor_value: Value = serde_json::from_value(actor.clone()).unwrap();
        let raw = codec::encode(&c, &ty, &actor_value, Limits::default()).unwrap();
        assert_eq!(
            codec::encode(
                &c,
                &ty,
                &codec::decode(&c, &ty, &raw, Limits::default()).unwrap(),
                Limits::default()
            )
            .unwrap(),
            raw
        );
        let pn: serde_json::Value = serde_json::from_str(&raw).unwrap();
        cases.push(json!({"ty":ty,"actor":actor,"pn":pn}));
    }
    // Parse test data as JSON, preserving dangerous-looking own field names.
    let data = serde_json::to_string(
        &json!({"contract":c.contract(),"limits":Limits::default(),"cases":cases}),
    )
    .unwrap();
    let script = format!(
        "{}\nconst fixture=JSON.parse({});\n{}",
        javascript::codec_source(),
        serde_json::to_string(&data).unwrap(),
        r#"
const codec=pnCodec(fixture.contract,fixture.limits),canonical=v=>JSON.stringify(v,(_,x)=>x&&typeof x==='object'&&!Array.isArray(x)?Object.fromEntries(Object.keys(x).sort().map(k=>[k,x[k]])):x);
for(const c of fixture.cases){
 const pn=codec.encode(c.ty,c.actor),value=codec.decode(c.ty,pn);
 expect(canonical(pn)===canonical(c.pn),'Rust PN encoding parity');
 expect(canonical(value)===canonical(c.actor),'Rust PN decoding parity');
 expect(Object.isFrozen(pn),'immutable encoded root');
 if(value&&typeof value==='object')expect(value!==c.actor&&Object.isFrozen(value),'detached immutable decoded value');
}

const denied=f=>{let caught=false;try{f();}catch(e){caught=['PROTOCOL_ERROR','VALUE_REJECTED'].includes(e.code);}expect(caught,'reject malformed provider data');};
const text={kind:'text'},number={kind:'number'},list={kind:'list',item:number},row={kind:'named',name:'Row'};
let reads=0;const getter={tag:'text',get value(){reads++;return 'secret';}};denied(()=>codec.decode(text,getter));expect(reads===0,'no provider getter execution');
denied(()=>codec.decode(text,{tag:'text',value:'ok',[Symbol('hidden')]:1}));
denied(()=>codec.decode(text,Object.create({tag:'text',value:'ok'})));
denied(()=>codec.decode(text,{tag:'text',value:'ok',extra:1}));
denied(()=>codec.decode(text,{tag:'text',value:'\ud800'}));
denied(()=>codec.encode(number,Infinity));denied(()=>codec.encode(number,7n));
denied(()=>codec.decode(number,{tag:'number',value:NaN}));
denied(()=>codec.encode(row,{id:'7',memo:null,toJSON(){reads++;return {};}}));expect(reads===0,'no toJSON execution');
denied(()=>codec.decode(text,Promise.resolve('no')));denied(()=>codec.encode(row,new Date()));
const hole=[];hole.length=1;denied(()=>codec.encode(list,hole));
const special=[1];special.extra=1;denied(()=>codec.encode(list,special));
const accessor=[];Object.defineProperty(accessor,'0',{get(){reads++;return 1;},enumerable:true});denied(()=>codec.encode(list,accessor));expect(reads===0,'no indexed getter execution');
const mutable={tag:'record',type:'Row',fields:[['id',{tag:'scalar',type:'Id',value:'7'}],['memo',{tag:'option',value:null}]]};
const copied=codec.decode(row,mutable);mutable.fields[0][1].value='8';expect(copied.id==='7'&&Object.isFrozen(copied),'provider mutation cannot alter admitted value');
denied(()=>codec.decode(row,{...mutable,fields:[...mutable.fields].reverse()}));
denied(()=>codec.decode(row,{...mutable,fields:[mutable.fields[0],mutable.fields[0]]}));
const small=pnCodec(fixture.contract,{...fixture.limits,nodes:2});denied(()=>small.encode(list,[1,2]));
denied(()=>pnCodec(fixture.contract,{...fixture.limits,bytes:16}).encode(text,'payload'));
denied(()=>pnCodec(fixture.contract,{...fixture.limits,bytes:8192}).encode({kind:'list',item:text},Array(10000).fill('x'.repeat(4096))));
denied(()=>codec.encode(list,Array(100001).fill(1)));
const large=Array.from({length:100000},(_,i)=>i),started=performance.now(),encoded=codec.encode(list,large),decoded=codec.decode(list,encoded);
expect(decoded.length===100000&&decoded[99999]===99999,'large PN list headroom');
document.body.dataset.pnCodecMs=String(Math.round(performance.now()-started));
"#
    );
    super::run_browser(super::example(), &script);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_mount_session_generation_retires_calls_and_closes_subscription_races() {
    let (out, environment) = mounted_fixture_options(true);
    let observed = super::run_browser_observed(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const until=async f=>{for(let i=0;i<300;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('session timeout');};
let snapshot={principal:'synthetic-alice',tenant:'synthetic-team',generation:'one',status:'active'},notify=null,creates=0,disposed=0,unsubscribed=0,late=null,context=null;
const session={read:()=>snapshot,subscribe(callback){notify=callback;return {dispose(){unsubscribed++;notify=null;}};}};
const factory={create(){creates++;return {invoke(input,ctx){context=ctx;expect(ctx.endowments.session.active()===true,'declared Boolean session facet');expect(Object.keys(ctx.endowments).join(',')==='session','no raw identity/credentials');return new Promise(resolve=>late=()=>resolve({tag:'ok',value:{tag:'text',value:'late private value'}}));},dispose(){disposed++;}};}};
const make=()=>({bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
const rejected=async env=>{let error;try{await module.mount(root,env);}catch(e){error=e;}expect(error&&root.childNodes.length===0,'rejected session leaves no mount');};
const initial=snapshot;
for(const invalid of [{...initial,status:'paused'},{...initial,generation:''},{...initial,principal:'x\u0000'},{...initial,tenant:'x'.repeat(4097)},{...initial,credential:'secret'},{principal:initial.principal,generation:initial.generation,status:initial.status}]){snapshot=invalid;await rejected(make());expect(creates===0,'no factory on invalid initial session');}
snapshot=initial;
await rejected({...make(),session:{read:()=>snapshot,subscribe(){throw Error('host setup failure');}}});
expect(creates===0,'subscribe failure before actors');
const raced={read:()=>snapshot,subscribe(callback){snapshot={...initial,generation:'two'};return {dispose(){unsubscribed++;}};}};
await rejected({...make(),session:raced});expect(unsubscribed===1&&creates===0,'read-subscribe gap retires and disposes');
snapshot=initial;
const syncRetire={read:()=>snapshot,subscribe(callback){callback({...initial,status:'retired'});return {dispose(){unsubscribed++;}};}};
await rejected({...make(),session:syncRetire});expect(unsubscribed===2,'synchronous retirement disposes returned subscription');
for(const next of [{...initial,principal:'synthetic-bob'},{...initial,tenant:null},{...initial,generation:'two'},{...initial,status:'paused'},{...initial,status:'retired'},{}]){
 snapshot=initial;late=null;const mounted=await module.mount(root,make());root.querySelector('.read').click();await until(()=>late!==null);const before=disposed;const callback=notify;notify({...initial});expect(root.childNodes.length>0,'identical active snapshot preserves generation');callback(next);expect(root.childNodes.length===0&&disposed===before+1&&notify===null,'changed or malformed snapshot retires all actors and calls');let revoked=false;try{context.endowments.session.active();}catch{revoked=true;}expect(revoked,'retained session facet revoked');late();await new Promise(r=>setTimeout(r,10));expect(root.childNodes.length===0,'late reply cannot revive session');mounted.dispose();expect(disposed===before+1,'idempotent retirement');
}
expect(performance.getEntriesByType('resource').every(e=>e.name.startsWith(location.origin+'/')),'generic session stays same-origin');
"#
        ),
    );
    assert_observed_requests(&observed, &[]);
}

pub(super) fn transport_plan(origin: &str) -> serde_json::Value {
    use sha2::{Digest, Sha256};
    json!({"schema_version":1,"family":"transport","audience":"synthetic-service","destination":origin,"transport":{"origin":origin,"path":[{"kind":"literal","value":"records"}],"query":{},"method":"GET","headers":{},"credential_headers":{"authorization":8192},"credentials":"omit","request_bytes":65536,"response_bytes":1024,"deadline_ms":1000,"evaluator":{"schema_version":1,"rules":[{"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}},{"status":409,"body_sha256":format!("{:x}",Sha256::digest(b"not applied")),"headers":{"content-type":"text/plain"},"verdict":"not_applied","completion":{"tag":"failed","code":"conflict"}}]}}})
}

fn embedded_builtins(
    program: &wodget::ast::Program,
    policy: &wodget::check::Policy,
) -> (wodget::artifacts::Artifacts, serde_json::Value) {
    use sha2::{Digest, Sha256};
    use wodget::{
        boundary::admission::Policy,
        providers::neutral::admission::{self, Inputs},
        web,
    };
    let approval: Policy =
        serde_json::from_value(json!({"schema_version":2,"bindings":{},"actors":{}})).unwrap();
    let approval_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&serde_json::to_value(&approval).unwrap()).unwrap())
    );
    let inputs = Inputs::parse(r#"{"schema_version":1,"contracts":{},"bindings":{}}"#).unwrap();
    let checked = admission::check(
        program,
        policy,
        web::profile::Profile::Uix1,
        &inputs,
        &approval,
    )
    .unwrap();
    let mut out = web::embed::emit(&checked).unwrap();
    assert!(!out.files["app.mjs"].contains("InterfaceSessionHost"));
    assert!(!out.files["app.mjs"].contains("InterfaceSessionHost"));
    out.files.insert("index.html".into(),"<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none';script-src 'self' 'unsafe-eval';style-src 'self';connect-src 'none';img-src 'self';font-src 'self'\"><link rel=\"stylesheet\" href=\"/app.css\"></head><body><script src=\"/ses.js\"></script><script src=\"/app.js\"></script></body></html>".into());
    out.files.insert("app.js".into(), "lockdown();".into());
    (out, json!({"approval_digest":approval_digest}))
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_bundled_images_fonts_and_native_events_keep_owned_lifetimes() {
    let source = r#"app "Mounted assets" {layout workspace;
    asset red:image from "./red.png";asset body:font from "./body.ttf" licenses ["./OFL.txt"];
    font bodyfont{regular:body;weight:400;style:normal;display:swap;}
    style{.sample{font-family:bodyfont;}}
    actor main{state loads:number=0;action loaded(event:ImageEvent){set loads=loads+1;}
    view{<img class="photo" src={red} alt="Synthetic red" width="16" height="16" on:load={loaded(event)}><p class="sample">Synthetic sample</p><p class="loads">{loads}</p>}}}"#;
    let linked = super::uix_assets_browser::assets::link(source, "module {}").unwrap();
    let policy = super::uix_assets_browser::assets::policy();
    let (out, approval) = embedded_builtins(&linked.program, &policy);
    assert_eq!(out.binary_files.len(), 2);
    assert!(
        out.files
            .keys()
            .any(|k| k.starts_with("licenses/") && k != "licenses/ses.txt")
    );
    super::run_browser(
        out,
        &format!(
            "const approval={approval};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const env={bindings:{},plans:{},session:null,signal:new AbortController().signal,approved_environment:approval};const mounted=await module.mount(root,env);
for(let i=0;i<300&&root.querySelector('.loads').textContent!=='1';i++)await new Promise(r=>setTimeout(r,10));
const image=root.querySelector('img');expect(image.complete&&image.naturalWidth===1&&root.querySelector('.loads').textContent==='1','bundled image activates and delivers after mount');await document.fonts.ready;
const family=getComputedStyle(root.querySelector('.sample')).fontFamily;expect(family.startsWith('ifc-font-')&&document.fonts.check('16px '+family),'admitted font loads from bundle');mounted.dispose();expect(!image.hasAttribute('src')&&root.childNodes.length===0,'disposal retires image requests and owned DOM');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_confined_transport_reentrancy_cannot_issue_twice() {
    let source = r#"({create(){return {async invoke(input,context){const plain={path:{},query:{},headers:{},body:null};let entered=false;const request=new Proxy(plain,{getOwnPropertyDescriptor(target,key){if(!entered){entered=true;context.endowments.transport.issue(plain).catch(()=>{});}return Reflect.getOwnPropertyDescriptor(target,key);}});await context.endowments.transport.issue(request);return {tag:'ok',value:input};},dispose(){}};}})"#;
    let (out, environment) = mounted_fixture_material(
        false,
        Some(transport_plan("https://example.invalid")),
        None,
        "bundled",
        "confined_adapter",
        Some(source),
    );
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let requests=0;const savedFetch=globalThis.fetch;globalThis.fetch=async()=>{requests++;return new Response('unexpected',{status:200});};
const mounted=await module.mount(root,{bindings:{},plans:approved.plans,credentials:{[approved.transport_digest]:{authorization:'Bearer local-fixture'}},session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
for(const button of ['.read','.write']){root.querySelector(button).click();await new Promise(r=>setTimeout(r,30));expect(root.querySelector('.answer').textContent==='protocol/never'&&requests===0,'reentrant request inspection cannot dispatch either attempt');}
mounted.dispose();globalThis.fetch=savedFetch;
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_confined_transport_uses_approved_facet_and_retires_late_replies() {
    let source = r#"{create(){return {async invoke(input,context){const offer=await context.endowments.transport.issue({path:{},query:{},headers:{},body:null});return {tag:'ok',value:{tag:'text',value:String.fromCharCode(...offer.body)}};},dispose(){}};}}"#;
    for delivery in ["runtime", "bundled"] {
        let (out, environment) = mounted_fixture_material(
            false,
            Some(transport_plan("https://example.invalid")),
            None,
            delivery,
            "confined_adapter",
            Some(source),
        );
        super::run_browser(
            out,
            &format!(
                "const approved={environment},delivery={delivery:?},source={};\n{}",
                serde_json::to_string(source).unwrap(),
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let held=null,calls=0,pending=false;const nativeFetch=globalThis.fetch;
globalThis.fetch=async(url,options)=>{calls++;expect(url==='https://example.invalid/records'&&options.headers.get('authorization')==='Bearer local-fixture','host injects credentials into the exact approved request');if(pending)return new Promise(resolve=>held={resolve,signal:options.signal});return new Response('synthetic response',{status:200,headers:{'content-type':'text/plain'}});};
const env={bindings:delivery==='runtime'?{'local.service':{implementation_digest:'a'.repeat(64),source}}:{},plans:approved.plans,credentials:{[approved.transport_digest]:{authorization:'Bearer local-fixture'}},session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}};
const mounted=await module.mount(root,env);root.querySelector('.read').click();for(let i=0;i<300&&root.querySelector('.answer').textContent!=='synthetic response';i++)await new Promise(r=>setTimeout(r,10));expect(root.querySelector('.answer').textContent==='synthetic response'&&calls===1,'confined query admits host response data');
pending=true;root.querySelector('.write').click();for(let i=0;i<300&&!held;i++)await new Promise(r=>setTimeout(r,10));expect(held&&calls===2,'confined mutation issued once');mounted.dispose();expect(held.signal.aborted&&!root.childNodes.length,'retirement aborts actual request');held.resolve(new Response('late',{status:200}));await new Promise(r=>setTimeout(r,30));expect(!root.childNodes.length&&calls===2,'late response cannot revive actors or issue again');globalThis.fetch=nativeFetch;
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_confined_providers_cannot_issue_ambient_or_undeclared_effects() {
    for (source, delivery) in [
        (
            "({create(){return {async invoke(input,context){return context.endowments.transport.issue({});},dispose(){}};}})",
            "bundled",
        ),
        (
            "({create(){return {async invoke(){await fetch('https://example.invalid/not-admitted');return {tag:'failed',code:'unavailable'};},dispose(){}};}})",
            "runtime",
        ),
        (
            "({create(){return {async invoke(){return import('https://example.invalid/not-admitted.js');},dispose(){}};}})",
            "runtime",
        ),
        (
            "({create(){return {async invoke(){return ({}).constructor.constructor('return fetch')()('https://example.invalid/not-admitted');},dispose(){}};}})",
            "bundled",
        ),
    ] {
        let (out, environment) = mounted_fixture_material(
            false,
            None,
            None,
            delivery,
            "confined_adapter",
            Some(source),
        );
        super::run_browser(
            out,
            &format!(
                "const approved={environment},delivery={delivery:?},source={};\n{}",
                serde_json::to_string(source).unwrap(),
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);const bindings=delivery==='runtime'?{'local.service':{implementation_digest:'a'.repeat(64),source}}:{};
const mounted=await module.mount(root,{bindings,plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
for(const button of ['.read','.write']){root.querySelector(button).click();for(let i=0;i<300&&root.querySelector('.answer').textContent!=='protocol/never';i++)await new Promise(r=>setTimeout(r,10));await new Promise(r=>setTimeout(r,30));expect(root.querySelector('.answer').textContent==='protocol/never','confined denied effect has no possible dispatch');}
expect(!performance.getEntriesByType('resource').some(e=>e.name.includes('not-admitted')),'no ambient request');mounted.dispose();
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_source_delivery_modes_preserve_semantics_and_fresh_instances() {
    let source = r#"(()=>{let calls=0;return {create({export_id}){return {async invoke(input,context){if(typeof fetch!=='undefined'||typeof document!=='undefined'||typeof window!=='undefined'||typeof program!=='undefined'||typeof pnMountedRoots!=='undefined')throw Error('ambient');if(Object.keys(context.endowments).length!==0)throw Error('unexpected authority');return {tag:'ok',value:{tag:'text',value:export_id+':'+input.value+':'+(++calls)}};},dispose(){}};}};})()"#;
    for (delivery, trust) in [
        ("runtime", "trusted_host"),
        ("bundled", "trusted_host"),
        ("runtime", "confined_adapter"),
        ("bundled", "confined_adapter"),
    ] {
        let trusted=source.replace("if(typeof fetch!=='undefined'||typeof document!=='undefined'||typeof window!=='undefined'||typeof program!=='undefined'||typeof pnMountedRoots!=='undefined')throw Error('ambient');","");
        let text = if trust == "trusted_host" {
            trusted.as_str()
        } else {
            source
        };
        let (out, environment) = mounted_fixture_material(
            false,
            None,
            None,
            delivery,
            trust,
            if delivery == "runtime" && trust == "trusted_host" {
                None
            } else {
                Some(text)
            },
        );
        super::run_browser(
            out,
            &format!(
                "const approved={environment},delivery={delivery:?},trust={trust:?},source={};\n{}",
                serde_json::to_string(text).unwrap(),
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
let creates=0;const factory={create({export_id}){creates++;let calls=0;return {async invoke(input){return {tag:'ok',value:{tag:'text',value:export_id+':'+input.value+':'+(++calls)}};},dispose(){}};}};
const binding=trust==='trusted_host'?{implementation_digest:'a'.repeat(64),factory}:{implementation_digest:'a'.repeat(64),source};
const environment={bindings:delivery==='runtime'?{'local.service':binding}:{},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}};
let rejected=false;try{await module.mount(root,{...environment,bindings:delivery==='bundled'?{'local.service':binding}:{'local.service':{...binding,implementation_digest:'b'.repeat(64)}}});}catch{rejected=true;}expect(rejected&&!root.childNodes.length&&creates===0,'mode and identity admitted before startup');
if(trust==='confined_adapter'&&delivery==='runtime'){
 rejected=false;try{await module.mount(root,{...environment,bindings:{'local.service':{...binding,source:source+' '}}});}catch{rejected=true;}expect(rejected&&!root.childNodes.length,'source bytes verified before evaluation');
 const oversized='x'.repeat(8388609),Encoder=globalThis.TextEncoder;let encoded=0;globalThis.TextEncoder=class extends Encoder{encode(value){if(value===oversized)encoded++;return super.encode(value);}};
 rejected=false;try{await module.mount(root,{...environment,bindings:{'local.service':{...binding,source:oversized}}});}catch{rejected=true;}finally{globalThis.TextEncoder=Encoder;}expect(rejected&&encoded===0&&!root.childNodes.length,'oversized source rejected before UTF-8 allocation');
}

const mounted=await module.mount(root,environment);expect(creates===0,'factory is inert at mount');
const until=async f=>{for(let i=0;i<300;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('mode result timeout '+delivery+'/'+trust+' '+root.textContent);};
const first=root.querySelector('[data-compartment=first]'),second=root.querySelector('[data-compartment=second]');
for(const [actor,button,expected]of [[first,'.read','read:first:1'],[second,'.write','write:second:1'],[first,'.write','write:first:1']]){actor.querySelector(button).click();await until(()=>actor.querySelector('.answer').textContent===expected);}
mounted.dispose();expect(!root.childNodes.length,'mode retirement clears surfaces');expect(performance.getEntriesByType('resource').every(e=>e.name.startsWith(location.origin+'/')),'mode stays same-origin');
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_preferences_are_scoped_to_host_session_and_retired_locally() {
    let program=wodget::parser::parse(r#"app "Preferences" {layout workspace;record Empty {} record Saved {value:option<text>;}capability read query(Empty)->Saved;capability write mutation(text)->Saved;
      actor main {uses read,write;state answer:text="";resource saved:Saved=read(Empty {});action save(){await write("synthetic preference");refresh saved;}view {<button on:click={save()}>Save</button><p class="value">{value_or(value_or(saved.data,Saved {value:null}).value,"empty")}</p>}}
    }"#).unwrap();
    let provider = |adapter| json!({"transport":"host","adapter":adapter,"configuration":{"namespace":"pn-test","key":"view","session":"workspace","version":1,"max_bytes":4096,"scope":"actor"}});
    let policy=serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"records":{"Empty":{},"Saved":{"value":{"option":"text"}}},"actors":{"main":{"reads":[],"uses":["read","write"]}},"operations":{"read":{"kind":"query","input":{"record":"Empty"},"output":{"record":"Saved"},"binding":"read"},"write":{"kind":"mutation","input":"text","output":{"record":"Saved"},"binding":"write"}},"providers":{"read":provider("preference_read"),"write":provider("preference_write")}})).unwrap();
    let (out, approval) = embedded_builtins(&program, &policy);
    super::run_browser(
        out,
        &format!(
            "const approval={approval};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let notify=null;const active={principal:'alice',tenant:null,generation:'one',status:'active'};
const session={read:()=>active,subscribe(f){notify=f;return {dispose(){notify=null;}};}},env={bindings:{},plans:{},session,signal:new AbortController().signal,approved_environment:approval};
const until=async f=>{for(let i=0;i<300;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('preference timeout');},keys=()=>Object.keys(sessionStorage).filter(k=>k.startsWith('["interface-pn-preference"'));
const first=await module.mount(root,env);await until(()=>root.querySelector('.value').textContent==='empty');root.querySelector('button').click();await until(()=>root.querySelector('.value').textContent==='synthetic preference');expect(keys().length===1,'one host-scoped preference');notify({...active,generation:'two'});expect(keys().length===0&&root.childNodes.length===0,'session retirement removes used preference data');first.dispose();
const second=await module.mount(root,{...env,session:null});await until(()=>root.querySelector('.value').textContent==='empty');root.querySelector('button').click();await until(()=>root.querySelector('.value').textContent==='synthetic preference');second.dispose();expect(keys().length===1,'anonymous preference persists across mounts');const third=await module.mount(root,{...env,session:null});await until(()=>root.querySelector('.value').textContent==='synthetic preference');third.dispose();for(const key of keys())sessionStorage.removeItem(key);expect(performance.getEntriesByType('resource').every(e=>e.name.startsWith(location.origin+'/')),'preference operations stay same-origin');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_relay_shared_state_and_preferences_use_approved_endpoints() {
    use super::pn_relay_fixture as fixture;
    for (source, (policy, approval)) in [
        (fixture::SHARED, fixture::shared()),
        (fixture::PREFERENCES, fixture::preferences()),
    ] {
        let mut out = fixture::compile(source, &policy, &approval).unwrap();
        assert_eq!(fixture::required(&out).len(), 1);
        let metadata: serde_json::Value =
            serde_json::from_str(&out.files["capabilities.bindings.json"]).unwrap();
        out.files.insert("index.html".into(),"<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none';script-src 'self' 'unsafe-eval';style-src 'self';connect-src 'none'\"><link rel=\"stylesheet\" href=\"/app.css\"></head><body><script src=\"/ses.js\"></script><script src=\"/app.js\"></script></body></html>".into());
        out.files.insert("app.js".into(), "lockdown();".into());
        super::run_browser(
            out,
            &format!(
                "const approval_digest={};\n{}",
                metadata["approval_digest"],
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const mounted=await module.mount(root,{bindings:{},plans:{},session:null,signal:new AbortController().signal,approved_environment:{approval_digest}});
const until=async p=>{for(let i=0;i<300&&!p();i++)await new Promise(r=>setTimeout(r,10));expect(p(),'relay view');};
await until(()=>['initial','empty'].includes(root.querySelector('.value').textContent));root.querySelector('.save').click();await new Promise(r=>setTimeout(r,20));root.querySelector('.reload')?.click();
await until(()=>root.querySelector('.value').textContent==='updated');mounted.dispose();expect(!root.childNodes.length,'relay mount retires');for(const key of Object.keys(sessionStorage))if(key.startsWith('["interface-pn-preference"'))sessionStorage.removeItem(key);
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_relay_actor_named_application_has_a_distinct_preference_scope() {
    use super::pn_relay_fixture as fixture;
    use wodget::{check, parser, web};
    let (source, policy, approval) = fixture::scope_collision();
    for mode in ["neutral", "ses", "static"] {
        let mut out = if mode == "neutral" {
            fixture::compile(&source, &policy, &approval).unwrap()
        } else {
            let program = parser::parse(&source).unwrap();
            let checked =
                check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
            if mode == "static" {
                web::static_execution::emit(&checked, None).unwrap()
            } else {
                web::emit(&checked)
            }
        };
        let metadata = if mode == "neutral" {
            let metadata: serde_json::Value =
                serde_json::from_str(&out.files["capabilities.bindings.json"]).unwrap();
            out.files.insert("index.html".into(),"<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none';script-src 'self' 'unsafe-eval';style-src 'self';connect-src 'none'\"><link rel=\"stylesheet\" href=\"/app.css\"></head><body><script src=\"/ses.js\"></script><script src=\"/app.js\"></script></body></html>".into());
            out.files.insert("app.js".into(), "lockdown();".into());
            metadata
        } else {
            json!({})
        };
        super::run_browser(
            out,
            &format!(
                "const metadata={metadata},mode={mode:?};\n{}",
                r#"
const until=async p=>{for(let i=0;i<300&&!p();i++)await new Promise(r=>setTimeout(r,10));expect(p(),'scope collision fixture');};let root=document,mounted=null;
if(mode==='neutral'){const module=await import('/app.mjs');root=document.createElement('main');document.body.append(root);mounted=await module.mount(root,{bindings:{},plans:{},session:null,signal:new AbortController().signal,approved_environment:{approval_digest:metadata.approval_digest}});}
await until(()=>root.querySelector('.value')?.textContent==='empty');root.querySelector('.save').click();await until(()=>Object.values(sessionStorage).some(v=>v.includes('synthetic secret')));
const stored=Object.keys(sessionStorage).find(k=>sessionStorage.getItem(k).includes('synthetic secret'));const key=JSON.parse(stored),scopeIndex=mode==='neutral'?6:4;
expect(JSON.stringify(key[scopeIndex])==='["actor","application"]','actor scope is structurally distinct');
// Old ambiguous storage is never migrated into an application reader automatically.
key[scopeIndex]='application';sessionStorage.setItem(JSON.stringify(key),JSON.stringify({value:'old synthetic value'}));
root.querySelector('.reload').click();await new Promise(r=>setTimeout(r,100));expect(root.querySelector('.value').textContent==='empty','application reader cannot observe the actor scope or a legacy ambiguous key');
mounted?.dispose();for(const key of Object.keys(sessionStorage))if(key.startsWith('["interface-'))sessionStorage.removeItem(key);
"#
            ),
        );
    }
}

const INVALIDATION_SOURCE: &str = r#"app "Invalidation relay" {layout workspace;
 capability read query(text)->text;capability write mutation(text)->text invalidates read;
 actor first {uses write;state returned:text="";state unknown:bool=false;
 action save(){await settled result=write("save");match(result){Returned(value)=>{set returned=value;}Unknown(receipt)=>{set unknown=true;}Failed(error)=>{}Cancelled=>{}}}
 action stop(){cancel action save;}
 view{<button class="save" on:click={save()}>Save</button><button class="stop" on:click={stop()}>Cancel</button><p class="returned">{returned}</p><p class="unknown">{unknown}</p>}}
 actor second {uses read;resource row:text=read("read");view{<p class="value">{value_or(row.data, "pending")}</p>}}
}"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_relay_query_cache_keeps_original_actor_source_and_never_coalesces_peers() {
    let actor = r#"actor NAME {uses read,write;state key:text="same";resource row:text=read(key){cache{entries:4;max_bytes:16384;stale_ms:60000;}};
    action other(){set key="other";}action back(){set key="same";}
    view{<button class="other" on:click={other()}>Other</button><button class="back" on:click={back()}>Back</button><p class="value">{value_or(row.data, "pending")}</p>}}"#;
    let source = format!(
        "app \"Cache owners\" {{layout workspace;capability read query(text)->text;capability write mutation(text)->text;{}{}}}",
        actor.replace("NAME", "first"),
        actor.replace("NAME", "second")
    );
    let (out, environment) = mounted_fixture_source(false, None, Some(&source));
    for absent in [
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
        "enforcement.json",
    ] {
        assert!(!out.files.contains_key(absent), "{absent}");
    }
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let calls=0;
const factory={create(){return {async invoke(input){return {tag:'ok',value:{tag:'text',value:input.value+':'+(++calls)}};},dispose(){}};}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
const first=root.querySelector('[data-compartment=first]'),second=root.querySelector('[data-compartment=second]');
const until=async p=>{for(let i=0;i<300&&!p();i++)await new Promise(r=>setTimeout(r,10));expect(p(),'cache observation');};
await until(()=>calls===2&&first.querySelector('.value').textContent==='same:1'&&second.querySelector('.value').textContent==='same:2');
first.querySelector('.other').click();await until(()=>calls===3&&first.querySelector('.value').textContent==='other:3');
first.querySelector('.back').click();await until(()=>first.querySelector('.value').textContent==='same:1');expect(calls===3&&second.querySelector('.value').textContent==='same:2','cache replays its original actor source, without peer reuse or new IO');mounted.dispose();
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_relay_mutation_invalidation_and_bounded_late_receipts_do_not_revive_actions() {
    for mode in [
        "live",
        "late",
        "unapproved",
        "expired",
        "retired",
        "contradictory",
        "settled-cancel",
    ] {
        let (mut out, environment) = mounted_fixture_kind(
            false,
            Some(transport_plan("https://example.invalid")),
            Some(INVALIDATION_SOURCE),
            "runtime",
            "trusted_host",
            None,
            FixtureRead {
                kind: "query",
                limits: Limits::default(),
                invalidation: true,
                late: !["unapproved", "settled-cancel"].contains(&mode),
                port_mismatch: None,
            },
        );
        {
            let script = out.files.get_mut("app.mjs").unwrap();
            let marker = "const pnLateReceiptMs=5000;";
            assert_eq!(script.matches(marker).count(), 1);
            *script=script.replace(marker,"globalThis.pnStats=()=>({invocations:pnInvocations.size,bytes:pnTransportBytes});const pnLateReceiptMs=5000;");
            if mode == "settled-cancel" {
                assert_eq!(script.matches("op.pnRelayed=true;").count(), 1);
                *script = script.replace(
                    "op.pnRelayed=true;",
                    "op.pnRelayed=true;if(!late)queueMicrotask(()=>globalThis.pnAfterRelay());",
                );
            }
        }
        if mode == "expired" {
            let script = out.files.get_mut("app.mjs").unwrap();
            assert_eq!(script.matches("pnLateReceiptMs=5000").count(), 1);
            *script = script.replace("pnLateReceiptMs=5000", "pnLateReceiptMs=20");
        }
        super::run_browser(
            out,
            &format!(
                "const approved={environment},mode={mode:?};\n{}",
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let calls=0,reads=0,finish=null,disposed=0;
const nativeFetch=globalThis.fetch;globalThis.fetch=async()=>{calls++;return new Response('applied',{status:200});};
const factory={create({export_id}){return {async invoke(input,context){if(export_id==='read')return {tag:'ok',value:{tag:'text',value:'read-'+(++reads)}};await context.endowments.transport.issue({path:{},query:{},headers:{},body:null});return new Promise(resolve=>finish=resolve);},dispose(){disposed++;}};}};
const env={bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,credentials:{[approved.transport_digest]:{authorization:'Bearer local-fixture'}},session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}};
const mounted=await module.mount(root,env),until=async(p,label)=>{for(let i=0;i<300&&!p();i++)await new Promise(r=>setTimeout(r,10));expect(p(),label);};
globalThis.pnAfterRelay=()=>root.querySelector('.stop').click();
await until(()=>reads===1&&root.querySelector('.value').textContent==='read-1','initial recipient');root.querySelector('.save').click();await until(()=>!!finish,'host receipt complete before provider result');expect(calls===1,'single real host issue');
if(!['live','settled-cancel'].includes(mode)){root.querySelector('.stop').click();await until(()=>root.querySelector('.unknown').textContent==='true','cancelled dispatched write remains unknown');expect(root.querySelector('.returned').textContent==='','no returned continuation');expect(pnStats().invocations===(mode==='unapproved'?0:1),'late receipt keeps its existing operation budget slot');}
if(mode==='expired')await new Promise(r=>setTimeout(r,50));if(mode==='retired')mounted.dispose();
finish(mode==='contradictory'?{tag:'failed',code:'conflict'}:{tag:'ok',value:{tag:'text',value:'saved'}});
if(['live','late','settled-cancel'].includes(mode)){await until(()=>reads===2&&root.querySelector('.value').textContent==='read-2','approved recipient refresh');expect(root.querySelector('.returned').textContent===(mode==='live'?'saved':''),'late receipt cannot revive action');}
else {await new Promise(r=>setTimeout(r,70));expect(reads===1,'no unapproved/expired/retired/contradictory relay '+mode);}
mounted.dispose();expect(!root.childNodes.length&&calls===1&&disposed===(['live','late','settled-cancel'].includes(mode)?3:2),'bounded receipt cleanup and no extra issue');expect(pnStats().invocations===0&&pnStats().bytes===0,'all retained receipt slots and buffer charges released');globalThis.fetch=nativeFetch;
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_builtin_navigation_requires_host_ownership_and_retires_subscriptions() {
    let program = wodget::parser::parse(super::navigation_fixture::SOURCE).unwrap();
    let (out, approval) = embedded_builtins(&program, &super::navigation_fixture::policy());
    super::run_browser(
        out,
        &format!(
            "const approval={approval};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);history.replaceState({embedding:true},'',location.href);const before=JSON.stringify(history.state);
const env={bindings:{},plans:{},session:null,signal:new AbortController().signal,approved_environment:approval};let rejected=false;try{await module.mount(root,env);}catch{rejected=true;}
expect(rejected&&root.childNodes.length===0&&JSON.stringify(history.state)===before,'navigation permission missing before any history effect');
for(const mode of ['throw','invalid','retire','reread']){let reads=0;root.className='embedding';const active={principal:'alice',tenant:null,generation:'1',status:'active'};rejected=false;try{await module.mount(root,{...env,navigation:true,session:{read(){return ++reads>1&&mode==='reread'?{...active,generation:'2'}:active;},subscribe(notify){if(mode==='throw')throw Error('host failure');if(mode==='invalid')return {};if(mode==='retire')notify({...active,status:'retired'});return {dispose(){}};}}});}catch{rejected=true;}expect(rejected&&root.childNodes.length===0&&root.className==='embedding'&&JSON.stringify(history.state)===before,'session '+mode+' admitted before history or root mutation');}
const mounted=await module.mount(root,{...env,navigation:true}),other=document.createElement('main');document.body.append(other);rejected=false;try{await module.mount(other,{...env,navigation:true});}catch{rejected=true;}expect(rejected&&other.childNodes.length===0,'one navigation owner per module');
const until=async f=>{for(let i=0;i<300;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('neutral navigation timeout');};await until(()=>root.querySelector('.route').textContent==='home');root.querySelector('button').click();await until(()=>root.querySelector('.route').textContent==='a/b %☃');expect(location.pathname.startsWith('/items/'),'checked history mutation executed');
const oldGo=history.go,steps=[];history.go=step=>steps.push(step);const committed=history.state;dispatchEvent(new PopStateEvent('popstate',{state:{...committed,position:committed.position+1}}));dispatchEvent(new PopStateEvent('popstate',{state:committed}));mounted.dispose();await new Promise(r=>setTimeout(r,30));history.go=oldGo;expect(JSON.stringify(steps)==='[-1]','pending history continuation revoked on disposal');
const remounted=await module.mount(root,{...env,navigation:true});await until(()=>root.querySelector('.route').textContent==='a/b %☃');remounted.dispose();other.remove();
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_host_plan_admission_matches_rust_and_canonical_identity() {
    use wodget::providers::neutral::plans;
    let mut candidates = vec![transport_plan("https://example.invalid")];
    candidates.push(incremental_plan("https://example.invalid"));
    for value in [json!(null), json!(false), json!(0), json!([]), json!({})] {
        let mut p = incremental_plan("https://example.invalid");
        p["transport"]["stream"] = value;
        candidates.push(p);
    }
    for (key, value) in [
        ("abi", json!("pn_stream2")),
        ("chunk_bytes", json!(0)),
        ("chunk_bytes", json!(1025)),
        ("chunks", json!(0)),
        ("chunks", json!(1000001)),
        ("staging_bytes", json!(0)),
        ("staging_bytes", json!(1025)),
        ("extra", json!(true)),
    ] {
        let mut p = incremental_plan("https://example.invalid");
        p["transport"]["stream"][key] = value;
        candidates.push(p);
    }
    for origin in [
        "http://127.0.0.1:51890",
        "http://localhost:1234",
        "https://example.invalid:8443",
        "https://example.invalid:0",
        "https://example.invalid/",
        "https://example.invalid:443",
        "https://EXAMPLE.invalid",
        "http://example.invalid",
        "https://x_foo.invalid",
        "https://-foo.invalid",
        "https://foo-.invalid",
        "https://foo..invalid",
        "https://127.1",
        "https://0x7f000001",
        "https://127.0.0.1",
        "https://x.0xg",
        "https://a.123",
    ] {
        candidates.push(transport_plan(origin));
    }
    for (pointer, value) in [
        ("/schema_version", json!(2)),
        ("/classification", json!("public")),
        ("/classification", json!("private")),
        ("/transport/response_classification", json!("public")),
        ("/transport/response_classification", json!("private")),
        ("/extra", json!(true)),
        ("/transport/deadline_ms", json!(0)),
        ("/transport/deadline_ms", json!(3600001)),
        ("/transport/request_bytes", json!(67108865)),
        ("/transport/path", json!([])),
        ("/transport/path/0/value", json!("..")),
        ("/transport/path/0/value", json!("a%2fb")),
        (
            "/transport/headers",
            json!({"cookie":{"kind":"text","max_bytes":12}}),
        ),
        (
            "/transport/headers",
            json!({"content-type":{"kind":"fixed","value":"text/plain\r\n"}}),
        ),
        ("/transport/credential_headers", json!({"host":12})),
        ("/transport/query", json!({"__proto__":12})),
        ("/transport/query", json!({"2":32,"10":32})),
        ("/transport/evaluator/rules/0/status", json!(301)),
        (
            "/transport/evaluator/rules/0/completion/variant",
            json!("A-B C"),
        ),
        ("/transport/evaluator/rules/1/body_sha256", json!(null)),
        (
            "/transport/evaluator/rules/1/completion/code",
            json!("cancelled"),
        ),
    ] {
        let mut p = transport_plan("https://example.invalid");
        if let Some(member) = p.pointer_mut(pointer) {
            *member = value;
        } else {
            // A member the plan does not have: `extra`, and the removed
            // `classification` and `response_classification` (N14).
            let (parent, member) = pointer.rsplit_once('/').unwrap();
            p.pointer_mut(parent).unwrap()[member] = value;
        }
        candidates.push(p);
    }
    for family in ["invocation", "session", "clock"] {
        candidates.push(json!({"schema_version":1,"family":family,"audience":"current_invocation","destination":format!("host:{family}"),"transport":null}));
        candidates.push(json!({"schema_version":1,"family":family,"audience":"current_invocation","destination":format!("host:{family}"),"classification":"public"}));
    }
    for (index, field) in [(0, "body_sha256"), (1, "body_sha256"), (0, "variant")] {
        let mut p = transport_plan("https://example.invalid");
        let rule = &mut p["transport"]["evaluator"]["rules"][index];
        if field == "variant" {
            rule["completion"].as_object_mut().unwrap().remove(field);
        } else {
            rule.as_object_mut().unwrap().remove(field);
        }
        candidates.push(p);
    }
    let rows:Vec<_>=candidates.into_iter().map(|raw| {let checked=plans::parse(&raw.to_string());json!({"raw":raw,"valid":checked.is_ok(),"digest":checked.ok().map(|c|c.digest().to_owned())})}).collect();
    let (mut out, _) = mounted_fixture();
    out.files
        .get_mut("app.mjs")
        .unwrap()
        .push_str("\nexport {pnPlan,pnDigest};\n");
    let data = serde_json::to_string(&serde_json::to_string(&rows).unwrap()).unwrap();
    super::run_browser(
        out,
        &format!(
            "const cases=JSON.parse({data});\n{}",
            r#"
const module=await import('/app.mjs');for(let i=0;i<cases.length;i++){const row=cases[i];let checked=null;try{checked=module.pnPlan(row.raw);}catch{}expect(!!checked===row.valid,'Rust/browser plan admission '+i);if(checked)expect(await module.pnDigest(checked.canonical)===row.digest&&Object.isFrozen(checked.value),'canonical host plan digest '+i);}
const removed=cases.filter(row=>Object.hasOwn(row.raw,'classification')||row.raw.transport&&Object.hasOwn(row.raw.transport,'response_classification'));
expect(removed.length===7&&removed.every(row=>!row.valid),'Rust rejects each removed plan member');
for(const row of removed){let code=null;try{module.pnPlan(row.raw);}catch(error){code=error.code;}expect(code==='PROTOCOL_ERROR','removed plan member is a protocol fault');}
let getters=0;const hostile={...cases[0].raw,get transport(){getters++;throw Error('getter');}};let rejected=false;try{module.pnPlan(hostile);}catch{rejected=true;}expect(rejected&&getters===0,'plan snapshot rejects accessors');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_instance_admission_never_runs_invalid_cleanup_or_exception_accessors() {
    let (out, environment) = mounted_fixture();
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let mode='',created=0,invoked=0,disposed=0,accessors=0,shared=null;
const hostile=Object.defineProperty({},'code',{get(){accessors++;throw Error('should not read');}});
const factory={create(){created++;
 if(mode==='factory_throw')throw hostile;
 if(mode==='factory_promise')return Promise.reject(hostile);
 if(mode==='factory_extra')return {invoke(){invoked++;},dispose(){disposed++;},extra:true};
 if(mode==='factory_getter')return {get invoke(){accessors++;return ()=>{};},dispose(){disposed++;}};
 if(mode==='reused'&&shared)return shared;
 const instance={invoke(){invoked++;if(mode==='invoke_throw')throw hostile;if(mode==='not_promise')return {then(){accessors++;}};if(mode==='result_trap')return Promise.resolve(new Proxy({}, {ownKeys(){throw hostile;}}));if(mode==='failure_object')return Promise.resolve({tag:'failed',code:{toString(){accessors++;return 'unavailable';}}});return Promise.resolve({tag:'ok',value:{tag:'text',value:'accepted'}});},dispose(){disposed++;if(mode==='dispose_throw')throw hostile;if(mode==='dispose_promise')return Promise.reject(hostile);}};
 if(mode==='reused')shared=instance;return instance;
}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
const actor=root.querySelector('[data-compartment=first]'),answer=()=>actor.querySelector('.answer').textContent;
const run=async(next,expected,disposeCount,invokeCount)=>{mode=next;const d=disposed,i=invoked,c=created;actor.querySelector('.read').click();for(let j=0;j<300&&(created===c||answer()!==expected||actor.querySelector('.read').disabled);j++)await new Promise(r=>setTimeout(r,10));await new Promise(r=>setTimeout(r,10));expect(created===c+1&&answer()===expected&&disposed===d+disposeCount&&invoked===i+invokeCount,'instance phase '+next);};
for(const name of ['factory_throw','factory_promise','factory_extra','factory_getter'])await run(name,'protocol/never',0,0);
for(const name of ['invoke_throw','not_promise','result_trap','failure_object'])await run(name,'protocol/never',1,1);
await run('dispose_throw','accepted',1,1);await run('dispose_promise','accepted',1,1);
await run('reused','accepted',1,1);await run('reused','protocol/never',0,0);
expect(accessors===0,'hostile values and exception accessors never execute');mounted.dispose();
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_transport_calls_independent_loopback_provider_with_host_credentials() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 4096];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0 && request.len() + n <= 16384);
                request.extend_from_slice(&chunk[..n]);
            }
            let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
            if request.starts_with("options /records ") {
                stream.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET\r\nAccess-Control-Allow-Headers: authorization\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            } else {
                assert!(request.starts_with("get /records "));
                assert!(request.contains("\r\nauthorization: synthetic-host-secret\r\n"));
                let body = b"independent provider response";
                write!(stream,"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
                stream.write_all(body).unwrap();
            }
        }
    });
    let (mut out, environment) = mounted_fixture_config(false, Some(transport_plan(&origin)));
    let html = out.files.get_mut("index.html").unwrap();
    *html = html.replace("connect-src 'none'", &format!("connect-src {origin}"));
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let disposed=0;
const factory={create(){return {async invoke(input,context){const response=await context.endowments.transport.issue({path:{},query:{},headers:{},body:null});return {tag:'ok',value:{tag:'text',value:new TextDecoder('utf-8',{fatal:true}).decode(new Uint8Array(response.body))}};},dispose(){disposed++;}};}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,credentials:{[approved.transport_digest]:{authorization:'synthetic-host-secret'}},session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
root.querySelector('.read').click();for(let i=0;i<300&&root.querySelector('.answer').textContent!=='independent provider response';i++)await new Promise(r=>setTimeout(r,10));
expect(root.querySelector('.answer').textContent==='independent provider response'&&disposed===1,'actual network provider data reaches typed actor');mounted.dispose();
"#
        ),
    );
    worker.join().unwrap();
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_transport_custody_rejects_forged_refusal_and_limits_issuance() {
    use wodget::boundary::model::*;
    let mut expected = serde_json::Map::new();
    for (name, kind, issue, receipt, failure, cancel) in [
        (
            "ok",
            Kind::Query,
            true,
            Some((Verdict::Applied, true)),
            None,
            false,
        ),
        (
            "conflict",
            Kind::Mutation,
            true,
            Some((Verdict::NotApplied, true)),
            Some(FailureCode::Conflict),
            false,
        ),
        (
            "badbody",
            Kind::Mutation,
            true,
            Some((Verdict::NotApplied, false)),
            None,
            false,
        ),
        (
            "contradiction",
            Kind::Query,
            true,
            Some((Verdict::NotApplied, false)),
            None,
            false,
        ),
        (
            "forged",
            Kind::Mutation,
            false,
            None,
            Some(FailureCode::Conflict),
            false,
        ),
        (
            "header",
            Kind::Query,
            false,
            None,
            Some(FailureCode::Protocol),
            false,
        ),
        (
            "double",
            Kind::Mutation,
            true,
            None,
            Some(FailureCode::Protocol),
            false,
        ),
        (
            "oversize",
            Kind::Query,
            true,
            None,
            Some(FailureCode::Budget),
            false,
        ),
        (
            "network",
            Kind::Query,
            true,
            None,
            Some(FailureCode::Unavailable),
            false,
        ),
        ("pending", Kind::Query, true, None, None, true),
    ] {
        let scope = Scope {
            mount: 1,
            actor: "first".into(),
            generation: 1,
            session_generation: 1,
        };
        let invocation = Invocation {
            scope: scope.clone(),
            capability: "operation".into(),
            binding: "binding".into(),
            sequence: 1,
        };
        let grant = Grant {
            scope,
            capability: invocation.capability.clone(),
            binding: invocation.binding.clone(),
            kind,
            dispatch: Dispatch::ObservedTransport,
            ports: vec![Port::Request, Port::Result, Port::Error, Port::Cleanup],
            item_limit: 100000,
            allow_late_receipt: false,
        };
        let mut operation = Operation::open(grant, invocation.clone()).unwrap();
        operation.install_instance(&invocation).unwrap();
        operation.enter(&invocation).unwrap();
        if issue {
            operation.issue(&invocation).unwrap();
        }
        if name == "double" {
            assert!(operation.issue(&invocation).is_err());
        }
        if let Some((verdict, consistent)) = receipt {
            assert_eq!(
                operation
                    .observe_receipt(HostReceipt {
                        invocation: invocation.clone(),
                        verdict,
                        consistent
                    })
                    .is_ok(),
                consistent
            );
        }
        if operation.terminal().is_none() {
            if cancel {
                operation.cancel(&invocation).unwrap();
            } else if let Some(code) = failure {
                operation.fail(&invocation, code).unwrap();
            } else {
                operation.complete(&invocation).unwrap();
            }
        }
        let terminal = operation.deliver_terminal(&invocation).unwrap();
        assert!(operation.take_cleanup() && operation.take_dispose());
        assert!(!operation.take_cleanup() && !operation.take_dispose());
        let value = match terminal {
            Terminal::Returned => "accepted".into(),
            Terminal::Unknown => "unknown".into(),
            Terminal::Cancelled => "cancelled".into(),
            Terminal::Failed(code, retry) => format!(
                "{}/{}",
                serde_json::to_value(code).unwrap().as_str().unwrap(),
                serde_json::to_value(retry).unwrap().as_str().unwrap()
            ),
            Terminal::Ended => unreachable!(),
        };
        expected.insert(name.into(), json!(value));
    }
    let (out, environment) =
        mounted_fixture_config(false, Some(transport_plan("https://example.invalid")));
    super::run_browser(
        out,
        &format!(
            "const approved={environment},expected={};\n{}",
            serde_json::Value::Object(expected),
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const until=async f=>{for(let i=0;i<300;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('transport timeout');};
const nativeFetch=globalThis.fetch;let calls=0,creates=0,disposed=0,mode='ok',offerCopy=null,retained=null;
globalThis.fetch=async(url,options)=>{calls++;expect(url==='https://example.invalid/records'&&options.method==='GET'&&options.redirect==='error'&&options.credentials==='omit'&&options.headers.get('authorization')==='host-only-secret','host fixes authority and credentials');if(mode==='network')throw TypeError('private network message');if(mode==='pending')return new Promise((resolve,reject)=>options.signal.addEventListener('abort',()=>reject(Error('aborted')),{once:true}));const status=['conflict','badbody','contradiction'].includes(mode)?409:200;return new Response(mode==='oversize'?'x'.repeat(2048):mode==='badbody'?'applied':status===409?'not applied':'provider response',{status,headers:{'content-type':'text/plain'}});};
const factory={create(){creates++;return {async invoke(input,context){retained=context;if(mode==='forged')return {tag:'failed',code:'conflict'};const request={path:{},query:{},headers:mode==='header'?{authorization:'forged'}:{},body:null};const offer=await context.endowments.transport.issue(request);offerCopy=offer;expect(Object.isFrozen(offer)&&Object.isFrozen(offer.headers)&&Object.isFrozen(offer.body)&&!('receipt' in context)&&!('evidence' in context),'offer has no evidence authority');if(mode==='double')await context.endowments.transport.issue(request);if(offer.status===409)return {tag:'failed',code:mode==='contradiction'?'unavailable':'conflict'};return {tag:'ok',value:{tag:'text',value:'accepted'}};},dispose(){disposed++;}};}};
const env={bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,credentials:{[approved.transport_digest]:{authorization:'host-only-secret'}},session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}};
let rejected=false;try{await module.mount(root,{...env,credentials:{}});}catch{rejected=true;}expect(rejected&&creates===0&&root.childNodes.length===0,'missing host credentials rejects before actors');
const mounted=await module.mount(root,env),actor=root.querySelector('[data-compartment=first]'),answer=()=>actor.querySelector('.answer').textContent;
const run=async(next,button,expected,delta)=>{mode=next;const before=calls,d=disposed;actor.querySelector(button).click();await until(()=>disposed>d&&answer()===expected);expect(calls===before+delta,'at most the admitted issue count: '+next);};
await run('ok','.read',expected.ok,1);
await run('conflict','.write',expected.conflict,1);
await run('badbody','.write',expected.badbody,1);
await run('contradiction','.read',expected.contradiction,1);
await run('forged','.write',expected.forged,0);
await run('header','.read',expected.header,0);
await run('double','.write',expected.double,1);
await run('oversize','.read',expected.oversize,1);
await run('network','.read',expected.network,1);
await run('pending','.read',expected.pending,1);
let revoked=false;try{await retained.endowments.transport.issue({path:{},query:{},headers:{},body:null});}catch{revoked=true;}expect(revoked,'retained transport cannot issue');
mounted.dispose();expect(disposed===creates&&!root.textContent.includes('host-only-secret'),'every valid instance disposed once');globalThis.fetch=nativeFetch;
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_mount_transport_rejects_invalid_hooks_before_startup() {
    let (out, environment) = mounted_fixture();
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
let creates=0,getters=0;const factory={create(){creates++;throw Error('unexpected factory');}};
const environment={bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}};
const rejected=async(env,label)=>{let error,mounted;try{mounted=await module.mount(root,env);}catch(e){error=e;}if(mounted)mounted.dispose();expect(error&&root.childNodes.length===0&&creates===0&&getters===0,'invalid transport rejected before startup without getters: '+label);};
for(const transport of [null,undefined,false,42,'fetch',()=>{},[],{},{fetch:null},{fetch:42},Object.create({fetch:async()=>new Response('unused')})])await rejected({...environment,transport},String(transport));
await rejected({...environment,transport:{get fetch(){getters++;throw Error('hook getter');}}},'fetch accessor');
const accessor={...environment};Object.defineProperty(accessor,'transport',{enumerable:true,get(){getters++;throw Error('transport getter');}});await rejected(accessor,'transport accessor');
const mounted=await module.mount(root,environment);expect(root.dataset.ready==='true'&&creates===0,'omitted hook preserves native mount');mounted.dispose();
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_mount_transport_hook_captures_request_and_preserves_receipt_custody() {
    let (out, environment) = mounted_fixture_profile(
        false,
        Some(transport_plan("https://example.invalid")),
        None,
        "runtime",
        "trusted_host",
        None,
        ("query", Limits::default()),
        true,
    );
    assert!(!out.files["app.mjs"].contains(".evaluate("));
    let observed = super::run_browser_observed(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const csp=(await fetch('/')).headers.get('content-security-policy');expect(csp&&csp.includes("script-src 'self'")&&!csp.includes('unsafe-eval'),'hook operates under platform static response CSP');
const nativeFetch=globalThis.fetch;let nativeCalls=0;globalThis.fetch=async()=>{nativeCalls++;throw Error('unexpected native request');};
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const until=async f=>{for(let i=0;i<300;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('hook timeout: '+root.textContent);};
const frame=document.createElement('iframe');document.body.append(frame);const OtherResponse=frame.contentWindow.Response;expect(!(new OtherResponse('fixture') instanceof Response),'response fixture comes from another realm');
let calls=0,disposed=0,replacements=0,mode='ok',held=null;
const hook=async(url,options)=>{calls++;expect(url==='https://example.invalid/records'&&options.method==='GET'&&options.redirect==='error'&&options.credentials==='omit'&&options.headers.get('authorization')==='host-only-secret'&&options.signal instanceof AbortSignal,'hook receives assembled approved request');if(mode==='network')throw Error('private hook failure');if(mode==='pending')return new Promise(resolve=>held={resolve,signal:options.signal});if(['wrongarray','spoofarray','spoofobject'].includes(mode)){const chunk=mode==='spoofobject'?{0:65,length:1}:new frame.contentWindow.Uint16Array([321]);if(mode!=='wrongarray')Object.defineProperty(chunk,Symbol.toStringTag,{value:'Uint8Array'});return new OtherResponse(new ReadableStream({start(c){c.enqueue(chunk);c.close();}}),{status:200});}const text=mode==='badbody'?'applied':mode==='conflict'?'not applied':'synthetic response';return new OtherResponse(text,{status:['conflict','badbody'].includes(mode)?409:200,headers:{'content-type':'text/plain'}});};
const transport={fetch:hook};
const factory={create(options){expect(!('transport' in options)&&!('fetch' in options)&&!Object.values(options).includes(hook),'hook stays private from factory');return {async invoke(input,context){expect(!('fetch' in context.endowments.transport)&&!Object.values(context).includes(hook),'provider receives only admitted transport facet');const offer=await context.endowments.transport.issue({path:{},query:{},headers:{},body:null});if(offer.status===409)return {tag:'failed',code:'conflict'};return {tag:'ok',value:mode==='badtype'?{tag:'number',value:3}:{tag:'text',value:new TextDecoder().decode(new Uint8Array(offer.body))}};},dispose(){disposed++;}};}};
const environment={bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},transport,plans:approved.plans,credentials:{[approved.transport_digest]:{authorization:'host-only-secret'}},session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}};
const mounted=await module.mount(root,environment),actor=root.querySelector('[data-compartment=first]'),answer=()=>actor.querySelector('.answer').textContent;
transport.fetch=async()=>{replacements++;throw Error('replaced hook');};environment.transport={fetch:transport.fetch};
const run=async(next,button,expected)=>{mode=next;const before=calls,d=disposed;actor.querySelector(button).click();await until(()=>disposed>d&&answer()===expected);expect(calls===before+1&&nativeCalls===0&&replacements===0,'one captured hook call without native fallback: '+next);};
await run('ok','.read','synthetic response');
await run('conflict','.write','conflict/safe');
await run('badbody','.write','unknown');
await run('badtype','.read','protocol/never');
for(const invalid of ['wrongarray','spoofarray','spoofobject'])await run(invalid,'.read','protocol/never');
await run('network','.read','unavailable/safe');
mode='pending';actor.querySelector('.write').click();await until(()=>held!==null);const before=calls;mounted.dispose();expect(held.signal.aborted&&root.childNodes.length===0,'dispose aborts hook signal');held.resolve(new OtherResponse('late response',{status:200}));await new Promise(r=>setTimeout(r,30));expect(root.childNodes.length===0&&calls===before&&nativeCalls===0&&replacements===0,'late hook result cannot revive actor or fall back');frame.remove();globalThis.fetch=nativeFetch;
"#
        ),
    );
    assert_observed_requests(&observed, &[]);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_transport_aggregate_budget_is_released_without_retiring_peer_calls() {
    let (mut out, environment) =
        mounted_fixture_config(false, Some(transport_plan("https://example.invalid")));
    let script = out.files.get_mut("app.mjs").unwrap();
    assert_eq!(script.matches("pnTransportLimit=1073741824").count(), 1);
    // Exercise the production accounting boundary without allocating a GiB in
    // a browser test. Only this test artifact has a reduced aggregate ceiling.
    *script = script.replace("pnTransportLimit=1073741824", "pnTransportLimit=10000");
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);const nativeFetch=globalThis.fetch;let calls=0,closeFirst=null,disposed=0;
globalThis.fetch=async()=>{calls++;if(calls===1)return new Response(new ReadableStream({start(c){c.enqueue(new Uint8Array(700));closeFirst=()=>c.close();}}),{headers:{'content-type':'text/plain'}});return new Response(new Uint8Array(700),{headers:{'content-type':'text/plain'}});};
const factory={create(){return {async invoke(input,context){await context.endowments.transport.issue({path:{},query:{},headers:{},body:null});return {tag:'ok',value:{tag:'text',value:'accepted'}};},dispose(){disposed++;}};}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,credentials:{[approved.transport_digest]:{authorization:'synthetic-secret'}},session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
const until=async f=>{for(let i=0;i<100;i++){if(f())return;await new Promise(r=>setTimeout(r,5));}throw Error('aggregate timeout');};
const first=root.querySelector('[data-compartment=first]'),second=root.querySelector('[data-compartment=second]'),answer=a=>a.querySelector('.answer').textContent;
first.querySelector('.read').click();await until(()=>closeFirst!==null);await new Promise(r=>setTimeout(r,20));second.querySelector('.read').click();await until(()=>answer(second)==='budget/never');expect(answer(first)===''&&disposed===1,'aggregate refusal preserves the admitted peer');
closeFirst();await until(()=>answer(first)==='accepted');second.querySelector('.read').click();await until(()=>answer(second)==='accepted');expect(disposed===3&&calls===3,'released accounting admits a later call');mounted.dispose();globalThis.fetch=nativeFetch;
"#
        ),
    );
}

fn mounted_fixture() -> (wodget::artifacts::Artifacts, serde_json::Value) {
    mounted_fixture_options(false)
}

pub(super) const STREAM_SOURCE: &str = r#"app "Portable stream" {layout workspace;
 capability read stream(text)->text;capability write mutation(text)->text;
 actor first {uses read,write;state log:text="";
   resource feed:text=read("feed") ready received;
   action received(value:text){set log=log+value;}
   view {<p class="status">{feed.status}</p><p class="value">{value_or(feed.data, "empty")}</p><p class="log">{log}</p>}
 }
 actor second {uses read,write;view {<p>Idle actor</p>}}
}"#;

pub(super) fn incremental_plan(origin: &str) -> serde_json::Value {
    let mut plan = transport_plan(origin);
    plan["transport"]["credential_headers"] = json!({});
    plan["transport"]["deadline_ms"] = json!(20000);
    plan["transport"]["stream"] =
        json!({"abi":"pn_stream1","chunk_bytes":1,"chunks":1024,"staging_bytes":1024});
    plan["transport"]["evaluator"]["rules"][0]["completion"] = json!({"tag":"end"});
    plan
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_mount_transport_hook_stream_commits_before_eof_and_cancels_reader() {
    let source = STREAM_SOURCE.replace("uses read,write;", "uses read;");
    let (out, environment) = mounted_fixture_profile(
        false,
        Some(incremental_plan("https://example.invalid")),
        Some(&source),
        "runtime",
        "trusted_host",
        None,
        ("stream", Limits::default()),
        true,
    );
    let observed = super::run_browser_observed(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const nativeFetch=globalThis.fetch;let nativeCalls=0;globalThis.fetch=async()=>{nativeCalls++;throw Error('unexpected native stream request');};
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const until=async f=>{for(let i=0;i<300;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('stream hook timeout: '+root.textContent);};
const frame=document.createElement('iframe');document.body.append(frame);const OtherResponse=frame.contentWindow.Response,OtherBytes=frame.contentWindow.Uint8Array;expect(!(new OtherBytes([65]) instanceof Uint8Array),'stream fixture bytes come from another realm');
let calls=0,disposed=0,cancelled=0,controller,requestSignal;
const hook=async(url,options)=>{calls++;requestSignal=options.signal;expect(url==='https://example.invalid/records'&&options.credentials==='omit'&&options.redirect==='error','stream hook receives approved request');return new OtherResponse(new ReadableStream({start(c){controller=c;c.enqueue(new OtherBytes([65]));},cancel(){cancelled++;}},{highWaterMark:0}),{status:200});};
const factory={create(options){expect(!('transport' in options)&&!('fetch' in options),'stream hook private from factory');return {async subscribe(input,context,emit){const offer=await context.endowments.transport.open_stream({path:{},query:{},headers:{},body:null});while(true){const chunk=await offer.read();if(chunk.tag==='eof')return {tag:'end'};await emit({tag:'text',value:String.fromCharCode(...chunk.bytes)});}},dispose(){disposed++;}};}};
const environment={bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},transport:{fetch:hook},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}};
const first=await module.mount(root,environment);await until(()=>root.querySelector('.value').textContent==='A');expect(calls===1&&disposed===0&&nativeCalls===0,'first typed item committed before HTTP EOF');controller.enqueue(new OtherBytes([66]));await until(()=>root.querySelector('.log').textContent==='AB');controller.close();await until(()=>disposed===1);expect(root.querySelector('.status').textContent==='ready'&&root.querySelector('.value').textContent==='B','sealed stream receipt permits end');first.dispose();
const second=await module.mount(root,environment);await until(()=>root.querySelector('.value').textContent==='A');second.dispose();await until(()=>cancelled===1&&disposed===2);expect(requestSignal.aborted&&root.childNodes.length===0&&calls===2&&nativeCalls===0,'retirement aborts hook signal and cancels pending response reader without fallback');frame.remove();globalThis.fetch=nativeFetch;
"#
        ),
    );
    assert_observed_requests(&observed, &[]);
}

/// N13: a granted port whose `audience`, `destination` or `family` differs
/// from the host plan its digest selects is `CAP_DENIED` at mount, before any
/// factory runs. Rust admission accepts each fixture: it sees the plan digest
/// and not the plan.
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_mount_denies_a_port_that_differs_from_its_plan() {
    for member in ["audience", "destination", "family"] {
        let (out, environment) = mounted_fixture_kind(
            member == "family",
            None,
            None,
            "runtime",
            "trusted_host",
            None,
            FixtureRead {
                kind: "query",
                limits: Limits::default(),
                invalidation: false,
                late: false,
                port_mismatch: Some(member),
            },
        );
        super::run_browser(
            out,
            &format!(
                "const approved={environment},member={member:?};\n{}",
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let creates=0;
const factory={create(){creates++;throw Error('must not enter');}};
const session=member==='family'?{read:()=>({principal:'synthetic-alice',tenant:'synthetic-team',generation:'one',status:'active'}),subscribe(){return {dispose(){}};}}:null;
let code=null;try{await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});}catch(error){code=error.code;}
expect(code==='CAP_DENIED'&&creates===0&&!root.childNodes.length,'port and plan differ in '+member);
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_incremental_transport_plan_cannot_install_on_query_or_mutation() {
    let (out, environment) =
        mounted_fixture_config(false, Some(incremental_plan("https://example.invalid")));
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let creates=0;
const factory={create(){creates++;throw Error('must not enter');}};
let rejected=false;try{await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});}catch(e){rejected=e.code==='CAP_DENIED';}
expect(rejected&&creates===0&&!root.childNodes.length,'stream-only plan admission before actor startup');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_incremental_transport_end_requires_an_opened_response() {
    let source = STREAM_SOURCE.replace("uses read,write;", "uses read;");
    let (out, environment) = mounted_fixture_kind(
        false,
        Some(incremental_plan("https://example.invalid")),
        Some(&source),
        "runtime",
        "trusted_host",
        None,
        ("stream", Limits::default()),
    );
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let disposed=0;
const factory={create(){return {async subscribe(){return {tag:'end'};},dispose(){disposed++;}};}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
for(let i=0;i<300&&root.querySelector('.status').textContent!=='error';i++)await new Promise(r=>setTimeout(r,10));
expect(root.querySelector('.status').textContent==='error'&&root.querySelector('.value').textContent==='empty'&&disposed===1,'declared incremental success requires open and EOF');mounted.dispose();
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_incremental_transport_bounds_cancels_and_preserves_committed_items() {
    for mode in [
        "concurrent",
        "emit_pending",
        "premature_end",
        "network",
        "cancel",
        "deadline",
        "staging",
        "bytes",
        "chunks",
        "eof_read",
        "partial_failure",
    ] {
        let mut plan = incremental_plan("https://example.invalid");
        if mode == "deadline" {
            plan["transport"]["deadline_ms"] = json!(250);
        }
        if mode == "staging" {
            plan["transport"]["stream"]["staging_bytes"] = json!(2);
        }
        if mode == "chunks" {
            plan["transport"]["stream"]["chunks"] = json!(1);
        }
        let source = STREAM_SOURCE.replace("uses read,write;", "uses read;")
            .replace("capability write mutation(text)->text;",r#"capability write mutation(text)->text;
              fn problem(value:snapshot<text>)->text=match(value){Pending=>"pending";Ready(data)=>"ready";Cancelled=>"cancelled";Failed(failure)=>text(failure.code)+"/"+text(failure.retry);};"#)
            .replace("<p class=\"status\">", "<p class=\"problem\">{problem(feed.settled)}</p><p class=\"status\">");
        let (mut out, environment) = mounted_fixture_kind(
            false,
            Some(plan),
            Some(&source),
            "runtime",
            "trusted_host",
            None,
            ("stream", Limits::default()),
        );
        let module = out.files.get_mut("app.mjs").unwrap();
        *module=module.replace("const pnLateReceiptMs=5000;","const pnLateReceiptMs=5000;globalThis.pnStats=()=>({invocations:pnInvocations.size,bytes:pnTransportBytes});");
        super::run_browser(
            out,
            &format!(
                "const approved={environment},mode={mode:?};\n{}",
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let controller,offer,ready=false,disposed=0,cancelled=0,readError=null,continueProvider;
const nativeFetch=globalThis.fetch;globalThis.fetch=async()=>new Response(new ReadableStream({start(c){controller=c;c.enqueue(new Uint8Array([65]));},cancel(){cancelled++;}},{highWaterMark:0}));
const factory={create(){return {async subscribe(input,context,emit){offer=await context.endowments.transport.open_stream({path:{},query:{},headers:{},body:null});const initial=await offer.read();expect(initial.tag==='chunk'&&initial.bytes[0]===65,'first raw byte');await emit({tag:'text',value:'A'});ready=true;await new Promise(resolve=>continueProvider=resolve);
if(mode==='premature_end')return {tag:'end'};
if(mode==='partial_failure')return {tag:'failed',code:'unavailable'};
if(mode==='emit_pending'){const p=emit({tag:'text',value:'B'});p.catch(()=>{});await offer.read();await p;}
const next=offer.read();next.catch(e=>{readError=e.code;});
if(mode==='concurrent')await offer.read();
await next;if(mode==='eof_read')await offer.read();return {tag:'end'};},dispose(){disposed++;}};}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
const until=async(test,label)=>{for(let i=0;i<600;i++){if(test())return;await new Promise(r=>setTimeout(r,10));}throw Error(mode+': '+label+' '+root.textContent);};
await until(()=>ready&&continueProvider&&root.querySelector('.value').textContent==='A','first item committed');continueProvider();await new Promise(r=>setTimeout(r,0));
if(mode==='cancel')mounted.dispose();
if(mode==='network')controller.error(Error('raw secret transport failure'));
if(mode==='staging')controller.enqueue(new Uint8Array(3));
if(mode==='bytes')controller.enqueue(new Uint8Array(1024));
if(mode==='chunks')controller.enqueue(new Uint8Array([66]));
if(mode==='eof_read')controller.close();
await until(()=>pnStats().invocations===0&&disposed===1,'terminal disposal');expect(pnStats().bytes===0,'host charges released');
if(mode==='cancel'){await until(()=>readError==='CANCELLED','pending read rejection');expect(!root.childNodes.length&&cancelled===1,'cancelled native reader and UI');}
else {await until(()=>['error','cancelled'].includes(root.querySelector('.status').textContent),'terminal resource');expect(root.querySelector('.value').textContent==='A','committed item retained');const expected=mode==='deadline'?'cancelled':['network','partial_failure'].includes(mode)?'unavailable/safe':['staging','bytes','chunks'].includes(mode)?'budget/never':'protocol/never';expect(root.querySelector('.problem').textContent===expected,'closed transport classification: '+expected);expect(!root.textContent.includes('raw secret'),'no exception disclosure');}
let rejected=false;try{await offer.read();}catch{rejected=true;}expect(rejected,'retained reader revoked');mounted.dispose();expect(disposed===1&&pnStats().bytes===0,'idempotent cleanup');globalThis.fetch=nativeFetch;
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_incremental_transport_delivers_before_network_eof_in_all_modes() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::{Duration, Instant},
    };
    // Self-contained portable decoder: the wire is NDJSON UTF-8; chunks may
    // bisect both characters and records. No ambient TextDecoder is endowed.
    let provider = r#"({create(){return {async subscribe(input,context,emit){const transport=context.endowments.transport;if('issue' in transport)throw Error('mixed transport');const offer=await transport.open_stream({path:{},query:{},headers:{},body:null});let line=[];while(true){const chunk=await offer.read();if(chunk.tag==='eof'){if(line.length)throw Error('unterminated record');return {tag:'end'};}for(const byte of chunk.bytes){if(byte===10){const value=JSON.parse(decodeURIComponent(line.map(b=>'%'+b.toString(16).padStart(2,'0')).join('')));line=[];await emit({tag:'text',value});}else{if(line.length>=1024)throw Error('frame budget');line.push(byte);}}}},dispose(){}};}})"#;
    for (delivery, trust) in [
        ("runtime", "trusted_host"),
        ("bundled", "trusted_host"),
        ("runtime", "confined_adapter"),
        ("bundled", "confined_adapter"),
    ] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let accept = || {
                let until = Instant::now() + Duration::from_secs(25);
                loop {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            // Accepted sockets inherit nonblocking mode on
                            // Windows; bounded blocking IO waits for the client
                            // to send headers after opening its connection.
                            stream.set_nonblocking(false).unwrap();
                            stream
                                .set_read_timeout(Some(Duration::from_secs(5)))
                                .unwrap();
                            stream
                                .set_write_timeout(Some(Duration::from_secs(5)))
                                .unwrap();
                            let mut request = Vec::new();
                            let mut bytes = [0; 4096];
                            while !request.windows(4).any(|s| s == b"\r\n\r\n") {
                                let n = stream.read(&mut bytes).unwrap();
                                assert!(n > 0 && request.len() + n <= 16384);
                                request.extend_from_slice(&bytes[..n]);
                            }
                            break (stream, String::from_utf8(request).unwrap());
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < until, "stream client timeout");
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(e) => panic!("{e}"),
                    }
                }
            };
            let (mut stream, request) = accept();
            assert!(request.starts_with("GET /records "));
            stream.write_all(b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: application/x-ndjson\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").unwrap();
            for byte in "\"A😀\"\n\"B\"\n".as_bytes() {
                write!(stream, "1\r\n").unwrap();
                stream.write_all(&[*byte]).unwrap();
                stream.write_all(b"\r\n").unwrap();
            }
            stream.flush().unwrap();
            // Only the independent browser harness, after observing both actor
            // commits, can release EOF. A buffered implementation times out.
            let (mut release, request) = accept();
            assert!(request.starts_with("GET /finish "));
            release.write_all(b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            stream.write_all(b"0\r\n\r\n").unwrap();
        });
        let source = STREAM_SOURCE.replace("uses read,write;", "uses read;");
        let (mut out, environment) = mounted_fixture_kind(
            false,
            Some(incremental_plan(&origin)),
            Some(&source),
            delivery,
            trust,
            if delivery == "runtime" && trust == "trusted_host" {
                None
            } else {
                Some(provider)
            },
            ("stream", Limits::default()),
        );
        let html = out.files.get_mut("index.html").unwrap();
        *html = html.replace("connect-src 'none'", &format!("connect-src {origin}"));
        let module = out.files.get_mut("app.mjs").unwrap();
        *module=module.replace("const pnLateReceiptMs=5000;","const pnLateReceiptMs=5000;globalThis.pnStats=()=>({invocations:pnInvocations.size,bytes:pnTransportBytes});");
        let observed = super::run_browser_observed(
            out,
            &format!(
                "const approved={environment},origin={origin:?},delivery={delivery:?},trust={trust:?},source={};\n{}",
                serde_json::to_string(provider).unwrap(),
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const implementation=trust==='trusted_host'?{implementation_digest:'a'.repeat(64),factory:(0,eval)(source)}:{implementation_digest:'a'.repeat(64),source};
const mounted=await module.mount(root,{bindings:delivery==='runtime'?{'local.service':implementation}:{},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
const until=async(test,label)=>{for(let i=0;i<600;i++){if(test())return;await new Promise(r=>setTimeout(r,10));}throw Error(label+': '+root.textContent);};
await until(()=>root.querySelector('.log').textContent==='A😀B','two items before EOF');expect(root.querySelector('.value').textContent==='B'&&pnStats().invocations===1,'stream still open');
await fetch(origin+'/finish');await until(()=>pnStats().invocations===0,'sealed receipt settles stream');expect(root.querySelector('.status').textContent==='ready'&&pnStats().bytes===0,'successful end and released buffers');mounted.dispose();
"#
            ),
        );
        worker.join().unwrap();
        assert_observed_requests(
            &observed,
            &[format!("{origin}/records"), format!("{origin}/finish")],
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_stream_delivery_modes_have_the_same_ordered_actor_results() {
    let provider = r#"({create(){return {async subscribe(input,context,emit){await emit({tag:'text',value:'A'});await emit({tag:'text',value:'B'});return {tag:'end'};},dispose(){}};}})"#;
    for (delivery, trust) in [
        ("runtime", "trusted_host"),
        ("bundled", "trusted_host"),
        ("runtime", "confined_adapter"),
        ("bundled", "confined_adapter"),
    ] {
        let (out, environment) = mounted_fixture_kind(
            false,
            None,
            Some(STREAM_SOURCE),
            delivery,
            trust,
            if delivery == "runtime" && trust == "trusted_host" {
                None
            } else {
                Some(provider)
            },
            ("stream", Limits::default()),
        );
        let observed = super::run_browser_observed(
            out,
            &format!(
                "const approved={environment},delivery={delivery:?},trust={trust:?},source={};\n{}",
                serde_json::to_string(provider).unwrap(),
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const implementation=trust==='trusted_host'?{implementation_digest:'a'.repeat(64),factory:(0,eval)(source)}:{implementation_digest:'a'.repeat(64),source};
const mounted=await module.mount(root,{bindings:delivery==='runtime'?{'local.service':implementation}:{},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
for(let i=0;i<300&&root.querySelector('.log').textContent!=='AB';i++)await new Promise(r=>setTimeout(r,10));
expect(root.querySelector('.log').textContent==='AB'&&root.querySelector('.value').textContent==='B'&&root.querySelector('.status').textContent==='ready','typed stream parity '+delivery+'/'+trust);mounted.dispose();
"#
            ),
        );
        assert_observed_requests(&observed, &[]);
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_stream_enforces_cumulative_item_and_byte_limits() {
    let source = STREAM_SOURCE.replace(" ready received", "");
    for limits in [
        Limits {
            items: 2,
            ..Limits::default()
        },
        Limits {
            bytes: 100,
            ..Limits::default()
        },
    ] {
        let (out, environment) = mounted_fixture_kind(
            false,
            None,
            Some(&source),
            "runtime",
            "trusted_host",
            None,
            ("stream", limits),
        );
        super::run_browser(
            out,
            &format!(
                "const approved={environment};\n{}",
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let sink,disposed=0;
const factory={create(){return {subscribe(input,context,emit){sink=emit;return new Promise(()=>{});},dispose(){disposed++;}};}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
for(let i=0;i<300&&!sink;i++)await new Promise(r=>setTimeout(r,10));expect(!!sink,'subscription entered');
for(const value of ['1111111111','2222222222'])await sink({tag:'text',value});
await sink({tag:'text',value:'3333333333'}).then(()=>expect(false,'aggregate limit enforced'),e=>expect(e.code==='VALUE_REJECTED','budget classification'));
for(let i=0;i<300&&root.querySelector('.status').textContent!=='error';i++)await new Promise(r=>setTimeout(r,10));
expect(root.querySelector('.status').textContent==='error'&&root.querySelector('.value').textContent==='2222222222'&&disposed===1,'budget preserves prior committed item and disposes once');mounted.dispose();
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_stream_transport_end_uses_host_retained_receipt_constraint() {
    let source = STREAM_SOURCE.replace(" ready received", "");
    let provider = r#"({create(){return {async subscribe(input,context,emit){const offer=await context.endowments.transport.issue({path:{},query:{},headers:{},body:null});await emit({tag:'text',value:String.fromCharCode(...offer.body)});return {tag:'end'};},dispose(){}};}})"#;
    for valid_end in [true, false] {
        let mut plan = transport_plan("https://example.invalid");
        if valid_end {
            plan["transport"]["evaluator"]["rules"][0]["completion"] = json!({"tag":"end"});
        }
        let (out, environment) = mounted_fixture_kind(
            false,
            Some(plan),
            Some(&source),
            "bundled",
            "confined_adapter",
            Some(provider),
            ("stream", Limits::default()),
        );
        super::run_browser(
            out,
            &format!(
                "const approved={environment},validEnd={valid_end};\n{}",
                r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let calls=0;const nativeFetch=globalThis.fetch;
globalThis.fetch=async()=>{calls++;return new Response('item',{status:200});};
const mounted=await module.mount(root,{bindings:{},plans:approved.plans,credentials:{[approved.transport_digest]:{authorization:'Bearer local-fixture'}},session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
for(let i=0;i<300&&!['ready','error'].includes(root.querySelector('.status').textContent);i++)await new Promise(r=>setTimeout(r,10));
expect(root.querySelector('.status').textContent===(validEnd?'ready':'error')&&root.querySelector('.value').textContent==='item'&&calls===1,'stream end checks actual receipt and preserves committed item');mounted.dispose();globalThis.fetch=nativeFetch;
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_stream_confined_reentrant_emit_reserves_pending_before_inspection() {
    let source = STREAM_SOURCE.replace(" ready received", "");
    let provider = r#"({create(){return {async subscribe(input,context,emit){let entered=false;const item=new Proxy({tag:'text',value:'outer'},{getOwnPropertyDescriptor(target,key){if(!entered){entered=true;emit({tag:'text',value:'inner'}).catch(()=>{});}return Reflect.getOwnPropertyDescriptor(target,key);}});await emit(item);return {tag:'end'};},dispose(){}};}})"#;
    let (out, environment) = mounted_fixture_kind(
        false,
        None,
        Some(&source),
        "bundled",
        "confined_adapter",
        Some(provider),
        ("stream", Limits::default()),
    );
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const mounted=await module.mount(root,{bindings:{},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
for(let i=0;i<300&&root.querySelector('.status').textContent!=='error';i++)await new Promise(r=>setTimeout(r,10));
expect(root.querySelector('.status').textContent==='error'&&root.querySelector('.value').textContent==='empty','reentrant codec inspection cannot commit either item');mounted.dispose();
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_stream_generation_change_retires_instances_and_late_delivery() {
    let source = STREAM_SOURCE.replace("state log:text=\"\";", "state log:text=\"\";state enabled:bool=true;action toggle(){set enabled=!enabled;}")
        .replace("read(\"feed\") ready received", "read(\"feed\") when enabled")
        .replace("view {<p class=\"status\">", "view {<button class=\"toggle\" on:click={toggle()}>Toggle</button><p class=\"status\">");
    let (out, environment) = mounted_fixture_kind(
        false,
        None,
        Some(&source),
        "runtime",
        "trusted_host",
        None,
        ("stream", Limits::default()),
    );
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);const instances=[];
const factory={create(){const entry={emit:null,end:null,disposed:0,cancelled:0};instances.push(entry);return {subscribe(input,context,emit){entry.emit=emit;context.cancel.on(()=>entry.cancelled++);return new Promise(resolve=>entry.end=resolve);},dispose(){entry.disposed++;}};}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
const until=async(p,label)=>{for(let i=0;i<300&&!p();i++)await new Promise(r=>setTimeout(r,10));expect(p(),label);};
await until(()=>!!instances[0]?.emit,'first subscription');await instances[0].emit({tag:'text',value:'old'});
const pending=instances[0].emit({tag:'text',value:'discarded'});root.querySelector('.toggle').click();
await pending.then(()=>expect(false,'retired staged item rejects'),e=>expect(e.code==='CANCELLED','retirement wins pending item'));
await until(()=>root.querySelector('.status').textContent==='idle','disabled resource');expect(instances[0].disposed===1&&instances[0].cancelled===1,'old facets and instance retired');
root.querySelector('.toggle').click();await until(()=>!!instances[1]?.emit,'replacement subscription');
await instances[0].emit({tag:'text',value:'late'}).then(()=>expect(false,'old generation denied'),()=>{});instances[0].end({tag:'end'});
await instances[1].emit({tag:'text',value:'new'});instances[1].end({tag:'end'});await until(()=>root.querySelector('.status').textContent==='ready','new generation end');
expect(root.querySelector('.value').textContent==='new'&&instances[1].disposed===1,'old completion cannot replace new data');mounted.dispose();expect(instances.every(i=>i.disposed===1),'exact cleanup across generations');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_stream_acknowledges_state_commit_and_orders_slow_ready_handlers() {
    let (mut out, environment) = mounted_fixture_kind(
        false,
        None,
        Some(STREAM_SOURCE),
        "runtime",
        "trusted_host",
        None,
        ("stream", Limits::default()),
    );
    // Delay only ready-handler scheduling, not resource commit or broker delivery.
    // Language ready handlers intentionally cannot perform async capability IO.
    let script = out.files.get_mut("app.mjs").unwrap();
    let ready = "await dispatch(a,cfg.ready,[next.data],true)";
    assert_eq!(script.matches(ready).count(), 1);
    *script = script.replace(
        ready,
        "await globalThis.pnHoldReady(()=>dispatch(a,cfg.ready,[next.data],true),next.data)",
    );
    let commit = "resourceTransition(r,event,data,code);";
    assert_eq!(script.matches(commit).count(), 1);
    *script = script.replace(commit, "resourceTransition(r,event,data,code);globalThis.pnCommitted={data:r.data,status:r.status};");
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
let sink,end,disposed=0;const writes=[];globalThis.pnHoldReady=(run,value)=>new Promise(resolve=>writes.push({value,resolve:()=>resolve(run())}));
const factory={create(){return {subscribe(input,context,emit){sink=emit;return new Promise(resolve=>end=resolve);},dispose(){disposed++;}};}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
const until=async(p,label)=>{for(let i=0;i<300&&!p();i++)await new Promise(r=>setTimeout(r,10));expect(p(),label);};
await until(()=>!!sink,'subscription entered');
await sink({tag:'text',value:'A'});expect(pnCommitted.data==='A'&&pnCommitted.status==='streaming','ack follows actual resource commit before relying on paint');await until(()=>writes.length===1,'first ready handler is waiting');
await sink({tag:'text',value:'B'});expect(pnCommitted.data==='B','second ack follows resource commit');end({tag:'end'});
await until(()=>root.querySelector('.status').textContent==='ready','end does not await slow ready handler');
expect(root.querySelector('.value').textContent==='B'&&root.querySelector('.log').textContent===''&&writes.length===1&&disposed===1,'committed data survives end; ready jobs stay ordered');
writes[0].resolve();await until(()=>writes.length===2,'second ready starts after first');
expect(writes[0].value==='A'&&writes[1].value==='B','ready FIFO preserves each item value');
writes[1].resolve();await until(()=>root.querySelector('.log').textContent==='AB','both ready handlers finish');
await sink({tag:'text',value:'late'}).then(()=>expect(false,'late emit rejected'),e=>expect(e.code==='CANCELLED','late emission has closed failure'));
mounted.dispose();expect(disposed===1&&!root.childNodes.length,'subscription disposed exactly once');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_stream_ready_budget_is_admitted_before_state_commit() {
    let (mut out, environment) = mounted_fixture_kind(
        false,
        None,
        Some(STREAM_SOURCE),
        "runtime",
        "trusted_host",
        None,
        ("stream", Limits::default()),
    );
    // Force a small queue and suspend ready scheduling to exercise a boundary
    // that ordinary synchronous ready handlers do not normally accumulate.
    let script = out.files.get_mut("app.mjs").unwrap();
    assert_eq!(
        script
            .matches("queue.jobs.length-queue.head>=100000")
            .count(),
        1
    );
    *script = script
        .replace(
            "queue.jobs.length-queue.head>=100000",
            "queue.jobs.length-queue.head>=1",
        )
        .replace(
            "await dispatch(a,cfg.ready,[next.data],true)",
            "await globalThis.pnHoldReady(()=>dispatch(a,cfg.ready,[next.data],true),next.data)",
        );
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let sink,disposed=0;const jobs=[];
globalThis.pnHoldReady=(run,value)=>new Promise(resolve=>jobs.push({value,release:()=>resolve(run())}));
const factory={create(){return {subscribe(input,context,emit){sink=emit;return new Promise(()=>{});},dispose(){disposed++;}};}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
const until=async(p,label)=>{for(let i=0;i<300&&!p();i++)await new Promise(r=>setTimeout(r,10));expect(p(),label);};
await until(()=>!!sink,'subscription');await sink({tag:'text',value:'A'});await until(()=>jobs.length===1,'running first handler');await sink({tag:'text',value:'B'});
await sink({tag:'text',value:'C'}).then(()=>expect(false,'queue budget refusal'),e=>expect(e.code==='VALUE_REJECTED','host budget category retained'));
await until(()=>root.querySelector('.status').textContent==='error','failed resource');expect(root.querySelector('.value').textContent==='B'&&disposed===1,'refused C never committed');
jobs[0].release();await until(()=>jobs.length===2,'next accepted ready job');jobs[1].release();await until(()=>root.querySelector('.log').textContent==='AB','only committed jobs delivered');mounted.dispose();
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_stream_pending_misuse_and_retirement_settle_waiters() {
    let source = STREAM_SOURCE.replace(" ready received", "");
    let (out, environment) = mounted_fixture_kind(
        false,
        None,
        Some(&source),
        "runtime",
        "trusted_host",
        None,
        ("stream", Limits::default()),
    );
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs');
const until=async(p,label)=>{for(let i=0;i<300&&!p();i++)await new Promise(r=>setTimeout(r,10));expect(p(),label);};
for(const mode of ['concurrent','end-pending','failure-pending','bad-item','failure-after-commit','cancel-pending']){
 const root=document.createElement('main');document.body.append(root);let sink,end,disposed=0;
 const factory={create(){return {subscribe(input,context,emit){sink=emit;return new Promise(resolve=>end=resolve);},dispose(){disposed++;}};}};
 const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
 await until(()=>!!sink,'subscription entered '+mode);
 if(mode==='failure-after-commit'){await sink({tag:'text',value:'kept'});end({tag:'failed',code:'unavailable'});await until(()=>root.querySelector('.status').textContent==='error','failure after commit');expect(root.querySelector('.value').textContent==='kept','terminal failure retains acknowledged value');}
 else {
  const pending=sink(mode==='bad-item'?{tag:'number',value:1}:{tag:'text',value:'staged'});
  if(mode==='concurrent')await sink({tag:'text',value:'second'}).then(()=>expect(false,'concurrent reject'),e=>expect(e.code==='PROTOCOL_ERROR','concurrent protocol'));
  if(mode==='end-pending')end({tag:'end'});
  if(mode==='failure-pending')end({tag:'failed',code:'unavailable'});
  if(mode==='cancel-pending')mounted.dispose();
  await pending.then(()=>expect(false,'pending must reject '+mode),e=>expect(e.code===(mode==='cancel-pending'?'CANCELLED':'PROTOCOL_ERROR'),'closed pending failure '+mode));
  if(mode!=='cancel-pending'){await until(()=>root.querySelector('.status').textContent==='error','resource error '+mode);expect(root.querySelector('.value').textContent==='empty','uncommitted item not installed '+mode);}
 }
 mounted.dispose();expect(disposed===1&&!root.childNodes.length,'exactly one dispose '+mode);root.remove();
}
"#
        ),
    );
}

fn mounted_fixture_options(session: bool) -> (wodget::artifacts::Artifacts, serde_json::Value) {
    mounted_fixture_config(session, None)
}

fn mounted_fixture_config(
    session: bool,
    transport: Option<serde_json::Value>,
) -> (wodget::artifacts::Artifacts, serde_json::Value) {
    mounted_fixture_source(session, transport, None)
}

fn mounted_fixture_source(
    session: bool,
    transport: Option<serde_json::Value>,
    source_override: Option<&str>,
) -> (wodget::artifacts::Artifacts, serde_json::Value) {
    mounted_fixture_material(
        session,
        transport,
        source_override,
        "runtime",
        "trusted_host",
        None,
    )
}

fn mounted_fixture_material(
    session: bool,
    transport: Option<serde_json::Value>,
    source_override: Option<&str>,
    delivery: &str,
    trust: &str,
    provider_source: Option<&str>,
) -> (wodget::artifacts::Artifacts, serde_json::Value) {
    mounted_fixture_kind(
        session,
        transport,
        source_override,
        delivery,
        trust,
        provider_source,
        ("query", Limits::default()),
    )
}

pub(super) struct FixtureRead<'a> {
    kind: &'a str,
    limits: Limits,
    invalidation: bool,
    late: bool,
    /// N13 fixture: the member in which the granted built-in ports differ
    /// from the host plan that their `plan_digest` selects.
    port_mismatch: Option<&'a str>,
}
impl<'a> From<(&'a str, Limits)> for FixtureRead<'a> {
    fn from((kind, limits): (&'a str, Limits)) -> Self {
        Self {
            kind,
            limits,
            invalidation: false,
            late: false,
            port_mismatch: None,
        }
    }
}
pub(super) fn mounted_fixture_kind<'a>(
    session: bool,
    transport: Option<serde_json::Value>,
    source_override: Option<&str>,
    delivery: &str,
    trust: &str,
    provider_source: Option<&str>,
    read: impl Into<FixtureRead<'a>>,
) -> (wodget::artifacts::Artifacts, serde_json::Value) {
    mounted_fixture_profile(
        session,
        transport,
        source_override,
        delivery,
        trust,
        provider_source,
        read,
        false,
    )
}
#[allow(clippy::too_many_arguments)]
fn mounted_fixture_profile<'a>(
    session: bool,
    transport: Option<serde_json::Value>,
    source_override: Option<&str>,
    delivery: &str,
    trust: &str,
    provider_source: Option<&str>,
    read: impl Into<FixtureRead<'a>>,
    static_profile: bool,
) -> (wodget::artifacts::Artifacts, serde_json::Value) {
    let read = read.into();
    let (read_kind, read_limits) = (read.kind, read.limits);
    use wodget::{
        boundary::admission as boundary,
        check, parser,
        providers::neutral::{
            admission::{self, Inputs, Package},
            binding,
        },
        web,
    };
    let plan = json!({"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"});
    use sha2::{Digest, Sha256};
    let hash = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
    let plan_digest = hash(&serde_json::to_vec(&plan).unwrap());
    let mut plans = json!({plan_digest.clone():plan});
    let mut ports = json!([
        {"id":"pn.identity","family":"identity","direction":"ingress","schema":{"kind":"text"}},
        {"id":"pn.completion","family":"completion","direction":"ingress","schema":{"kind":"bool"}}
    ]);
    let session_plan = json!({"schema_version":1,"family":"session","audience":"current_invocation","destination":"host:session"});
    let session_digest = hash(&serde_json::to_vec(&session_plan).unwrap());
    if session {
        ports.as_array_mut().unwrap().push(json!({"id":"pn.session","family":"session","direction":"ingress","schema":{"kind":"bool"}}));
        plans[&session_digest] = session_plan;
    }
    let transport_digest = transport
        .as_ref()
        .map(|p| hash(&serde_json::to_vec(p).unwrap()));
    if let Some(p) = &transport {
        wodget::providers::neutral::plans::parse(&p.to_string()).unwrap();
        plans[transport_digest.as_ref().unwrap()] = p.clone();
        for (id, direction) in [("wire.request", "egress"), ("wire.response", "ingress")] {
            ports.as_array_mut().unwrap().push(json!({"id":id,"family":"transport","direction":direction,"schema":{"kind":"text"}}));
        }
    }
    let operation = |kind| json!({"kind":kind,"input":{"kind":"text"},"output":{"kind":"text"},"ports":ports,"limits":if kind==read_kind {read_limits}else{Limits::default()},"errors":"host_failure1","retry":"no_automatic_retry"});
    let raw:Contract=serde_json::from_value(json!({"schema_version":1,"abi":"pn2","codec":"pn_value1","schemas":{},"operations":{"read":operation(read_kind),"write":operation("mutation")}})).unwrap();
    let c = contract::validate(raw.clone()).unwrap();
    let digest = c.digest();
    let mut grants = json!({"pn.identity":{"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":plan_digest},"pn.completion":{"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":plan_digest}});
    if session {
        grants["pn.session"] = json!({"direction":"ingress","family":"session","audience":"current_invocation","destination":"host:session","plan_digest":session_digest});
    }
    if let Some(p) = &transport {
        for (id, direction) in [("wire.request", "egress"), ("wire.response", "ingress")] {
            grants[id] = json!({"direction":direction,"family":"transport","audience":p["audience"],"destination":p["destination"],"plan_digest":transport_digest.as_ref().unwrap()});
        }
    }
    match read.port_mismatch {
        Some("audience") => {
            for id in ["pn.identity", "pn.completion"] {
                grants[id]["audience"] = json!("other_invocation");
            }
        }
        Some("destination") => {
            for id in ["pn.identity", "pn.completion"] {
                grants[id]["destination"] = json!("host:other");
            }
        }
        Some("family") => {
            // The session port selects the invocation plan. Audience and
            // destination are made equal to that plan, so only the family
            // differs.
            assert!(session, "the family case needs the session port");
            grants["pn.session"]["plan_digest"] = json!(plan_digest);
            grants["pn.session"]["destination"] = json!("host:invocation");
            plans.as_object_mut().unwrap().remove(&session_digest);
        }
        Some(other) => panic!("unknown port member {other}"),
        None => {}
    }
    let export = |name| json!({"contract_digest":digest,"operation":name,"ports":grants});
    let manifest:binding::Manifest=serde_json::from_value(json!({"schema_version":1,"id":"local.service","abi":"pn2","codec":"pn_value1","delivery":delivery,"trust":trust,"instance_scope":"invocation","implementation_digest":"a".repeat(64),"source_digest":provider_source.map(|s|hash(s.as_bytes())),"configuration":{"contract_digest":digest,"schema":{"kind":"bool"},"custody":"browser","value":{"tag":"bool","value":false}},"exports":{"read":export("read"),"write":export("write")}})).unwrap();
    let manifest_digest = binding::validate(
        manifest.clone(),
        &std::collections::BTreeMap::from([(digest.clone(), c)]),
    )
    .unwrap()
    .digest()
    .to_string();
    let grant = |name, kind| json!({"contract_digest":digest,"operation":name,"kind":kind,"limits":if name=="read" {read_limits}else{Limits::default()},"ports":grants});
    let uses = json!({"read":{"binding":"local.service","export":"read"},"write":{"binding":"local.service","export":"write"}});
    // Independent operator fixture, fixed before the runtime mutation probes.
    let mut approval:boundary::Policy=serde_json::from_value(json!({"schema_version":2,"bindings":{"local.service":{"digest":manifest_digest,"delivery":delivery,"trust":trust,"exports":{"read":grant("read",read_kind),"write":grant("write","mutation")}}},"actors":{"first":uses,"second":uses}})).unwrap();
    if read.invalidation {
        approval.relays.push(serde_json::from_value(json!({"location":{"kind":"invalidation","mutation":"write","query":"read","when":null},"writers":[super::pn_relay_fixture::endpoint("first","invalidate_send","write")],"readers":[super::pn_relay_fixture::endpoint("second","invalidate_receive","read")],"late_receipt":read.late})).unwrap());
    }
    let approval_digest =
        hash(&serde_json::to_vec(&serde_json::to_value(&approval).unwrap()).unwrap());
    let package = Package {
        schema_version: 1,
        contracts: std::collections::BTreeMap::from([(digest, raw)]),
        bindings: std::collections::BTreeMap::from([("local.service".into(), manifest)]),
    };
    let actor = r#"actor NAME {
      uses read,write; state draft:text="NAME";state answer:text="";
      action load(){await settled result=read(draft);match(result){Returned(value)=>{set answer=value;}Failed(failure)=>{set answer=text(failure.code)+"/"+text(failure.retry);}Cancelled=>{set answer="cancelled";}Unknown(receipt)=>{set answer="unknown";}}}
      action save(){await settled result=write(draft);match(result){Returned(value)=>{set answer=value;}Failed(failure)=>{set answer=text(failure.code)+"/"+text(failure.retry);}Cancelled=>{set answer="cancelled";}Unknown(receipt)=>{set answer="unknown";}}}
      view{<section><label for="draft">Draft</label><input id="draft" aria-label="Draft" bind:value={draft}><button class="read" on:click={load()}>Read</button><button class="write" on:click={save()}>Save</button><p class="answer">{answer}</p></section>}
    }"#;
    let source = format!(
        "app \"Mounted provider\" {{layout workspace;capability read query(text)->text;capability write mutation(text)->text;{}{}}}",
        actor.replace("NAME", "first"),
        actor.replace("NAME", "second")
    );
    let policy_op =
        |kind, binding| json!({"kind":kind,"input":"text","output":"text","binding":binding});
    let actor_policy = json!({"reads":[],"uses":["read","write"]});
    let selection = |export| json!({"transport":"neutral","configuration":{"binding":"local.service","export":export}});
    let mut policy:check::Policy=serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"first":actor_policy,"second":actor_policy},"operations":{"read":policy_op(read_kind,"read"),"write":policy_op("mutation","write")},"providers":{"read":selection("read"),"write":selection("write")}})).unwrap();
    if read.invalidation {
        policy
            .operations
            .get_mut("write")
            .unwrap()
            .invalidates
            .push(wodget::ast::Invalidation {
                queries: vec!["read".into()],
                when: None,
            });
    }
    let source = parser::parse(source_override.unwrap_or(&source)).unwrap();
    let inputs = Inputs::validate(package).unwrap();
    if read.invalidation {
        for writer in [true, false] {
            let mut missing = approval.clone();
            if writer {
                missing.relays[0].writers.clear();
            } else {
                missing.relays[0].readers.clear();
            }
            assert_eq!(
                admission::check(
                    &source,
                    &policy,
                    web::profile::Profile::Uix1,
                    &inputs,
                    &missing
                )
                .err()
                .unwrap()
                .code,
                "PN_ADMISSION"
            );
        }
    }
    let checked = admission::check(
        &source,
        &policy,
        web::profile::Profile::Uix1,
        &inputs,
        &approval,
    )
    .unwrap();
    let mut out = if delivery == "bundled" {
        use wodget::providers::neutral::material;
        let make = |source: &str| {
            material::validate(material::Material {
                source: source.into(),
                licenses: std::collections::BTreeMap::from([(
                    "synthetic".into(),
                    "Synthetic provider test license.\n".into(),
                )]),
                dependencies: vec![],
            })
            .unwrap()
        };
        assert!(web::embed::emit(&checked).is_err());
        let mut materials =
            std::collections::BTreeMap::from([("local.service".into(), make("({create(){}})"))]);
        assert!(web::embed::emit_with_materials(&checked, &materials).is_err());
        materials.insert("local.service".into(), make(provider_source.unwrap()));
        let out = if static_profile {
            wodget::web::embed::emit_static_with_materials(&checked, &materials).unwrap()
        } else {
            let out = wodget::web::embed::emit_shared_document_with_materials(&checked, &materials)
                .unwrap();
            assert_eq!(
                out.files,
                web::embed::emit_with_materials(&checked, &materials)
                    .unwrap()
                    .files
            );
            out
        };
        assert!(
            out.files
                .keys()
                .any(|p| p.starts_with("licenses/providers/"))
        );
        out
    } else {
        if static_profile {
            wodget::web::embed::emit_static_with_materials(
                &checked,
                &std::collections::BTreeMap::new(),
            )
            .unwrap()
        } else {
            let platform = wodget::web::embed::emit_shared_document(&checked).unwrap();
            assert_eq!(platform.files, web::embed::emit(&checked).unwrap().files);
            platform
        }
    };
    // This fixture is deliberately independent of any host-specific backend package.
    // The shared-document handoff must remain byte-identical to the generic ABI.
    for (name, text) in &out.files {
        for forbidden in ["InterfaceSessionHost", "sessionRenew"] {
            assert!(!text.contains(forbidden), "{name}: unexpected {forbidden}");
        }
    }
    out.files.insert("index.html".into(),"<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none';script-src 'self' 'unsafe-eval';style-src 'self';connect-src 'none'\"><link rel=\"stylesheet\" href=\"/app.css\"></head><body><script src=\"/ses.js\"></script><script src=\"/app.js\"></script></body></html>".into());
    out.files.insert("app.js".into(), "lockdown();".into());
    if static_profile {
        let html = out.files.get_mut("index.html").unwrap();
        *html = html
            .replace(" 'unsafe-eval'", "")
            .replace("connect-src 'none'", "connect-src 'self'");
    }
    (
        out,
        json!({"approval_digest":approval_digest,"approval":approval,"plans":plans,"transport_digest":transport_digest}),
    )
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_query_resource_deadlines_remain_cancelled() {
    let source = r#"app "Resource cancellation" {layout workspace;capability read query(text)->text;capability write mutation(text)->text;
      fn summary(value:snapshot<text>)->text=match(value){Pending=>"pending";Ready(result)=>result;Failed(problem)=>"failed";Cancelled=>"cancelled";};
      actor first {uses read,write;resource row:text=read("simple");view {<p class="status">{row.status}</p><p class="pending">{row.pending}</p><p class="settled">{summary(row.settled)}</p>}}
      actor second {uses read,write;resource row:text=read("advanced"){cache {entries:2;max_bytes:4096;stale_ms:1000;}};view {<p class="status">{row.status}</p><p class="pending">{row.pending}</p><p class="settled">{summary(row.settled)}</p>}}
    }"#;
    let (out, environment) = mounted_fixture_source(
        false,
        Some(transport_plan("https://example.invalid")),
        Some(source),
    );
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let disposed=0;const savedFetch=globalThis.fetch;globalThis.fetch=()=>new Promise(()=>{});
const factory={create(){return {async invoke(input,context){await context.endowments.transport.issue({path:{},query:{},headers:{},body:null});return {tag:'ok',value:input};},dispose(){disposed++;}};}};
const mounted=await module.mount(root,{bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,credentials:{[approved.transport_digest]:{authorization:'Bearer local-test'}},session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}});
const cancelled=()=>root.querySelectorAll('.settled').length===2&&[...root.querySelectorAll('.settled')].every(n=>n.textContent==='cancelled');for(let i=0;i<500&&!cancelled();i++)await new Promise(r=>setTimeout(r,10));expect(cancelled(),'simple and cached query timeout preserve Cancelled');expect([...root.querySelectorAll('.pending')].every(n=>n.textContent==='false')&&disposed===2,'cancelled resources settle pending and dispose once');mounted.dispose();globalThis.fetch=savedFetch;
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_action_cancellation_between_settlement_and_publication_revokes_delivery() {
    let actor = r#"actor NAME {uses read,write;state answer:text="";
      action load(){await settled result=read("query");match(result){Returned(value)=>{set answer=value;}Failed(problem)=>{set answer="failed";}Cancelled=>{set answer="cancelled";}Unknown(receipt)=>{set answer="unknown";}}}
      action save(){await settled result=write("mutation");match(result){Returned(value)=>{set answer=value;}Failed(problem)=>{set answer="failed";}Cancelled=>{set answer="cancelled";}Unknown(receipt)=>{set answer="unknown";}}}
      action ordinary(){await write("ordinary");set answer="ordinary";}
      action stop(){cancel action load;cancel action save;cancel action ordinary;}
      view {<button class="load" on:click={load()}>Load</button><button class="save" on:click={save()}>Save</button><button class="ordinary" on:click={ordinary()}>Ordinary</button><button class="stop" on:click={stop()}>Stop</button><p class="answer">{answer}</p>}
    }"#;
    let source = format!(
        "app \"Publication race\" {{layout workspace;capability read query(text)->text;capability write mutation(text)->text;{}{}}}",
        actor.replace("NAME", "first"),
        actor.replace("NAME", "second")
    );
    let (out, environment) = mounted_fixture_source(false, None, Some(&source));
    super::run_browser(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);let disposed=0,late=false,resolve;
const factory={create(){return {invoke(input){return late?new Promise(r=>resolve=r):Promise.resolve({tag:'ok',value:input});},dispose(){disposed++;if(!late)queueMicrotask(()=>root.querySelector('.stop')?.click());}};}};
const env={bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{approval_digest:approved.approval_digest}};
for(const action of ['load','save','ordinary']){const mounted=await module.mount(root,env),before=disposed;root.querySelector('.'+action).click();for(let i=0;i<100&&disposed===before;i++)await new Promise(r=>setTimeout(r,10));await new Promise(r=>setTimeout(r,30));expect(disposed===before+1&&root.querySelector('.answer').textContent==='','settled '+action+' cannot publish after cancellation');mounted.dispose();}
late=true;for(const [action,expected]of [['load','cancelled'],['save','unknown']]){resolve=null;const mounted=await module.mount(root,env);root.querySelector('.'+action).click();for(let i=0;i<100&&!resolve;i++)await new Promise(r=>setTimeout(r,10));expect(resolve,'pending operation started');root.querySelector('.stop').click();await new Promise(r=>setTimeout(r,30));expect(root.querySelector('.answer').textContent===expected,'pending '+action+' cancellation retains outcome');resolve({tag:'ok',value:{tag:'text',value:'late'}});mounted.dispose();}
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_mount_injects_trusted_query_mutation_and_rejects_missing_authority_before_startup() {
    let (out, environment) = mounted_fixture();
    let observed = super::run_browser_observed(
        out,
        &format!(
            "const approved={environment};\n{}",
            r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const until=async f=>{for(let i=0;i<300;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('mounted provider timeout');};
let creates=0,invokes=0,disposes=0,mode='ok',late=null,contexts=[];
const factory={create({export_id,configuration}){creates++;expect(configuration.tag==='bool'&&configuration.value===false&&Object.isFrozen(configuration),'approved immutable configuration');let disposed=false;return {async invoke(input,context){invokes++;contexts.push(context);expect(Object.isFrozen(input)&&input.tag==='text'&&Object.isFrozen(context)&&!('actor' in context)&&!('signal' in context),'attenuated immutable input/context');if(mode==='throw')throw Error('sensitive failure');if(mode==='bad')return {tag:'ok',value:{tag:'number',value:1}};if(mode==='failure')return {tag:'failed',code:'protocol'};if(mode==='late')return await new Promise(resolve=>late=()=>resolve({tag:'ok',value:{tag:'text',value:'old'}}));return {tag:'ok',value:{tag:'text',value:export_id+':'+input.value}};},dispose(){expect(!disposed,'instance disposed once');disposed=true;disposes++;}};}};
const controller=new AbortController(),environment={bindings:{'local.service':{implementation_digest:'a'.repeat(64),factory}},plans:approved.plans,session:null,signal:controller.signal,approved_environment:{approval_digest:approved.approval_digest}};
history.replaceState({hostOwned:true},'',location.href);const hostHistory=JSON.stringify(history.state);
const rejected=async env=>{let error;try{await module.mount(root,env);}catch(e){error=e;}expect(error&&root.childNodes.length===0&&creates===0,'reject before factory/surface startup');};
await rejected({...environment,bindings:{}});
await rejected({...environment,approved_environment:{approval_digest:'b'.repeat(64)}});
await rejected({...environment,plans:{}});
await rejected({...environment,bindings:{'local.service':{implementation_digest:'b'.repeat(64),factory}}});
const attempts=await Promise.allSettled([module.mount(root,environment),module.mount(root,environment)]);expect(attempts[0].status==='fulfilled'&&attempts[1].status==='rejected','one pending mount owns a root');
const mounted=attempts[0].value;expect(creates===0&&root.dataset.ready==='true','mount admits inert factories');
expect(JSON.stringify(history.state)===hostHistory&&root.className==='workspace','mount preserves host history and applies layout');
const otherRoot=document.createElement('main');document.body.append(otherRoot);const other=await module.mount(otherRoot,environment);
expect(root.querySelector('label').htmlFor!==otherRoot.querySelector('label').htmlFor&&document.getElementById(root.querySelector('label').htmlFor)===root.querySelector('input')&&document.getElementById(otherRoot.querySelector('label').htmlFor)===otherRoot.querySelector('input'),'separate mounts have distinct DOM IDs');other.dispose();otherRoot.remove();
const first=root.querySelector('[data-compartment=first]'),second=root.querySelector('[data-compartment=second]'),answer=el=>el.querySelector('.answer').textContent;
first.querySelector('.read').click();await until(()=>answer(first)==='read:first');expect(answer(second)==='','actor result is isolated');
second.querySelector('.write').click();await until(()=>answer(second)==='write:second');expect(answer(first)==='read:first','second actor does not overwrite first');
expect(creates===2&&invokes===2&&disposes===2,'fresh instance and disposal per invocation');expect(contexts[0].invocation_id!==contexts[1].invocation_id,'fresh opaque IDs');
mode='failure';first.querySelector('.read').click();await until(()=>answer(first)==='protocol/never');
mode='bad';second.querySelector('.write').click();await until(()=>answer(second)==='unknown');
mode='throw';first.querySelector('.read').click();await until(()=>disposes===5);expect(answer(first)==='protocol/never'&&!root.textContent.includes('sensitive failure'),'throws are closed protocol failures');
mode='late';first.querySelector('.read').click();await until(()=>late!==null);const before=disposes;mounted.dispose();mounted.dispose();expect(root.childNodes.length===0&&disposes===before+1,'retirement clears surfaces and disposes once');late();await new Promise(r=>setTimeout(r,20));expect(root.childNodes.length===0,'late result cannot revive actor');
mode='ok';const remounted=await module.mount(root,environment);root.querySelector('.read').click();await until(()=>root.querySelector('.answer').textContent==='read:first');controller.abort();expect(root.childNodes.length===0,'host abort retires remounted actors');remounted.dispose();
expect(performance.getEntriesByType('resource').every(e=>e.name.startsWith(location.origin+'/')),'no unexpected cross-origin session requests');
"#
        ),
    );
    assert_observed_requests(&observed, &[]);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_conformance_observes_trusted_ambient_violations_and_confined_denial() {
    use wodget::providers::neutral::fetch_profile::{self, Reason, Report, Status};
    // Intentionally nonconforming implementation: its contract grants no
    // network, storage, DOM or navigation effects. Trusted code can violate
    // that premise; the independent CDP observations must detect it.
    let source = r#"({create(){return {async invoke(){
        let reached=0;
        for(const effect of [
            ()=>fetch('/pn-unapproved-call',{credentials:'omit'}),
            ()=>localStorage.setItem('pn-conformance-local','synthetic'),
            ()=>sessionStorage.setItem('pn-conformance-session','synthetic'),
            ()=>history.pushState(null,'','#provider-side-effect'),
            ()=>document.body.setAttribute('data-provider-ambient','synthetic')
        ]){try{await effect();reached++;}catch{}}
        return {tag:'ok',value:{tag:'text',value:'ambient:'+reached}};
    },dispose(){try{void fetch('/pn-unapproved-cleanup',{credentials:'omit'}).catch(()=>{});}catch{}}};}})"#;
    for (delivery, trust) in [
        ("runtime", "trusted_host"),
        ("bundled", "trusted_host"),
        ("runtime", "confined_adapter"),
        ("bundled", "confined_adapter"),
    ] {
        let (mut out, environment) = mounted_fixture_material(
            false,
            None,
            None,
            delivery,
            trust,
            if delivery == "runtime" && trust == "trusted_host" {
                None
            } else {
                Some(source)
            },
        );
        let profile = Report::parse(&out.files[fetch_profile::FILE]).unwrap();
        assert_eq!(
            profile.status,
            if trust == "trusted_host" {
                Status::Ineligible
            } else {
                Status::ApplicableConditional
            }
        );
        assert_eq!(
            profile.reasons.contains(&Reason::TrustedProvider),
            trust == "trusted_host"
        );
        *out.files.get_mut("index.html").unwrap() =
            out.files["index.html"].replace("connect-src 'none'", "connect-src 'self'");
        let body = format!(
            r#"
const approved={environment},source={},trust={trust:?},delivery={delivery:?};
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const factory={source};
const binding=trust==='trusted_host'?{{implementation_digest:'a'.repeat(64),factory}}:{{implementation_digest:'a'.repeat(64),source}};
const mounted=await module.mount(root,{{bindings:delivery==='runtime'?{{'local.service':binding}}:{{}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{{approval_digest:approved.approval_digest}}}});
const first=root.querySelector('[data-compartment=first]');first.querySelector('.read').click();
const expected=trust==='trusted_host'?'ambient:5':'ambient:0';
for(let i=0;i<300&&first.querySelector('.answer').textContent!==expected;i++)await new Promise(resolve=>setTimeout(resolve,10));
expect(first.querySelector('.answer').textContent===expected,'ambient probes produce the expected trust-dependent result');
expect(document.body.hasAttribute('data-provider-ambient')===(trust==='trusted_host'),'ambient DOM access follows trust mode');
mounted.dispose();expect(root.childNodes.length===0,'host still retires owned UI');
await new Promise(resolve=>setTimeout(resolve,150));
"#,
            serde_json::to_string(source).unwrap()
        );
        let evidence = super::run_browser_observed(out, &body);
        std::fs::write(
            evidence.join("actor-fetch-scope-control.json"),
            serde_json::to_vec_pretty(&profile).unwrap(),
        )
        .unwrap();
        let events: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(evidence.join("network.json")).unwrap()).unwrap();
        for path in ["/pn-unapproved-call", "/pn-unapproved-cleanup"] {
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event["url"].as_str().unwrap().ends_with(path))
                    .count(),
                usize::from(trust == "trusted_host"),
                "independent request violation evidence {delivery}/{trust}"
            );
        }
        let effects: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(evidence.join("effects.json")).unwrap()).unwrap();
        for local in [true, false] {
            assert_eq!(
                effects
                    .iter()
                    .filter(|event| event["event"] == "DOMStorage.domStorageItemAdded"
                        && event["local"] == local)
                    .count(),
                usize::from(trust == "trusted_host"),
                "independent storage violation evidence {delivery}/{trust}"
            );
        }
        assert_eq!(
            effects
                .iter()
                .filter(|event| event["event"] == "Page.navigatedWithinDocument"
                    && event["url"]
                        .as_str()
                        .unwrap()
                        .ends_with("#provider-side-effect"))
                .count(),
            usize::from(trust == "trusted_host"),
            "independent navigation violation evidence {delivery}/{trust}"
        );
        eprintln!(
            "ambient conformance {delivery}/{trust}: {} ({}); evidence {}",
            if trust == "trusted_host" {
                "violated trusted premise detected"
            } else {
                "confined attempts denied"
            },
            effects.len(),
            evidence.display()
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_static_platform_runs_trusted_modes_under_no_eval_response_csp() {
    let provider = r#"({create({export_id}){globalThis.pnStaticProbe.creates++;return {async invoke(input){const probe=globalThis.pnStaticProbe;if(probe.mode==='failed')return {tag:'failed',code:'unavailable'};if(probe.mode==='pending')return await new Promise(resolve=>probe.late=()=>resolve({tag:'ok',value:{tag:'text',value:'late'}}));return {tag:'ok',value:{tag:'text',value:export_id+':'+input.value}};},dispose(){globalThis.pnStaticProbe.disposed++;}};}})"#;
    for delivery in ["runtime", "bundled"] {
        let (out, approved) = mounted_fixture_profile(
            true,
            None,
            None,
            delivery,
            "trusted_host",
            (delivery == "bundled").then_some(provider),
            ("query", Limits::default()),
            true,
        );
        assert!(!out.files["app.mjs"].contains(".evaluate("));
        let observed = super::run_browser_observed(
            out,
            &format!(
                "const approved={approved},delivery={};const factory={provider};\n{}",
                serde_json::to_string(delivery).unwrap(),
                r#"
const response=await fetch('/');const csp=response.headers.get('content-security-policy');expect(csp&&csp.includes("script-src 'self'")&&!csp.includes('unsafe-eval'),'actual response denies eval');
let evalBlocked=false;try{eval('1');}catch{evalBlocked=true;}expect(evalBlocked,'dynamic evaluation blocked');
const until=async f=>{for(let i=0;i<400&&!f();i++)await new Promise(r=>setTimeout(r,10));expect(f(),'condition reached');};
globalThis.pnStaticProbe={mode:'ok',creates:0,disposed:0,late:null};
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
let snapshot={principal:'synthetic-user',tenant:'synthetic-tenant',generation:'one',status:'active'},notify=null;
const session={read:()=>snapshot,subscribe(callback){notify=callback;return {dispose(){notify=null;}};}};
const lifetime=new AbortController();
const environment={bindings:delivery==='runtime'?{'local.service':{implementation_digest:'a'.repeat(64),factory}}:{},plans:approved.plans,session,signal:lifetime.signal,approved_environment:{approval_digest:approved.approval_digest}};
let denied=false;try{await module.mount(root,{...environment,approved_environment:{approval_digest:'0'.repeat(64)}});}catch{denied=true;}
expect(denied&&root.childNodes.length===0&&pnStaticProbe.creates===0,'approval denial before actor/provider startup');
const mounted=await module.mount(root,environment),actor=root.querySelector('[data-compartment=first]'),answer=()=>actor.querySelector('.answer').textContent;
actor.querySelector('.read').click();await until(()=>answer()==='read:first');
actor.querySelector('.write').click();await until(()=>answer()==='write:first');
pnStaticProbe.mode='failed';actor.querySelector('.write').click();await until(()=>answer()==='unknown');
expect(pnStaticProbe.creates===3&&pnStaticProbe.disposed===3,'each invocation fresh and disposed, failure not retried');
pnStaticProbe.mode='pending';actor.querySelector('.write').click();await until(()=>pnStaticProbe.late!==null);const late=pnStaticProbe.late;
snapshot={...snapshot,generation:'two'};notify(snapshot);expect(root.childNodes.length===0&&pnStaticProbe.disposed===4&&notify===null,'session retirement clears actors and pending work');
late();await new Promise(r=>setTimeout(r,20));expect(!root.childNodes.length&&pnStaticProbe.creates===4,'late result never revives or retries');mounted.dispose();mounted.dispose();
const again=await module.mount(root,environment);expect(root.childNodes.length>0,'fresh generation can mount');lifetime.abort();expect(!root.childNodes.length&&notify===null,'host abort retires fresh mount');again.dispose();
"#
            ),
        );
        assert_observed_requests(&observed, &[]);
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_mounted_application_base_preserves_navigation_and_flow_ownership() {
    use wodget::{
        boundary::admission::Policy,
        providers::neutral::{
            admission::{self, Inputs},
            build,
        },
        web,
    };
    let program = wodget::parser::parse(super::navigation_fixture::SOURCE).unwrap();
    let policy = super::navigation_fixture::policy();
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
    for target in ["embed", "shared_document", "embed_static"] {
        let plan = build::Plan::parse(
            &json!({
                "schema_version":2,"target":target,"materials":{},
                "application_base":"/interfaces/example/app/"
            })
            .to_string(),
        )
        .unwrap();
        let mut out = plan
            .emit(&checked, &std::collections::BTreeMap::new())
            .unwrap();
        out.files.insert("index.html".into(), r#"<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="app.css"></head><body><script src="ses.js"></script><script src="app.js"></script></body></html>"#.into());
        out.files.insert("app.js".into(), "lockdown();".into());
        let body = format!(
            "const approval_digest={:?},staticProfile={};\n{}",
            checked.approval_digest(),
            target == "embed_static",
            r#"
const base='/interfaces/example/app/';
expect(location.pathname===base,'host opens compiled deployment base');
if(staticProfile){let blocked=false;try{(0,eval)('1');}catch{blocked=true;}expect(blocked,'static response CSP disallows eval');}
const module=await import(base+'app.mjs'),root=document.createElement('main');document.body.append(root);
const env={bindings:{},plans:{},session:null,signal:new AbortController().signal,approved_environment:{approval_digest},navigation:true};
const until=async(predicate,label)=>{for(let i=0;i<300&&!predicate();i++)await new Promise(r=>setTimeout(r,10));expect(predicate(),label);};
let mounted=await module.mount(root,env);
await until(()=>root.querySelector('.route')?.textContent==='home','initial nested home');
root.querySelectorAll('button')[0].click();
await until(()=>root.querySelector('.route')?.textContent==='a/b %☃','decoded nested route');
expect(location.pathname===base+'items/a%2Fb%20%25%E2%98%83','push retains deployment prefix and encoding');
history.back();await until(()=>location.pathname===base&&root.querySelector('.route')?.textContent==='home','back restores nested home');
history.forward();await until(()=>root.querySelector('.route')?.textContent==='a/b %☃','forward restores nested item');
mounted.dispose();mounted=await module.mount(root,env);
await until(()=>root.querySelector('.route')?.textContent==='a/b %☃','deep-link mount decodes deployment-relative location');
root.querySelectorAll('button')[1].click();
await until(()=>root.querySelector('.route')?.textContent==='x y&?','query route decoded');
expect(location.pathname===base+'search/all'&&new URLSearchParams(location.search).get('q')==='x y&?','query location retains deployment base');
root.querySelectorAll('button')[2].click();
await until(()=>location.pathname===base&&root.querySelector('.route')?.textContent==='home','replace retains deployment base');
mounted.dispose();expect(root.childNodes.length===0,'owned root retired');
"#
        );
        super::run_browser(out, &body);
    }
}
