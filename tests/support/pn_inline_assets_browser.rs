//! Opaque-frame inline asset browser evidence.
use serde_json::json;
use std::collections::BTreeMap;
use wodget::{
    artifacts::Artifacts,
    check::Policy,
    providers::neutral::{
        admission::{self, Inputs},
        build::Plan,
    },
    web::profile::Profile,
};

fn compile(source: &str, policy: &Policy) -> (Artifacts, String) {
    let linked = super::uix_assets_browser::assets::link(source, "module {}").unwrap();
    let inputs = Inputs::parse(r#"{"schema_version":1,"contracts":{},"bindings":{}}"#).unwrap();
    let approval =
        serde_json::from_value(json!({"schema_version":2,"bindings":{},"actors":{}})).unwrap();
    let checked =
        admission::check(&linked.program, policy, Profile::Uix1, &inputs, &approval).unwrap();
    let plan = Plan::parse(
        r#"{"schema_version":2,"target":"embed_static","materials":{},"asset_delivery":"inline"}"#,
    )
    .unwrap();
    (
        plan.emit(&checked, &BTreeMap::new()).unwrap(),
        checked.approval_digest().into(),
    )
}

fn opaque(mut out: Artifacts, approval_digest: &str, probe: &str) {
    // Only the surrounding test harness selects the ordinary loopback server.
    // The exact static module and stylesheet below run under the child's CSP.
    let module = out.files["app.mjs"].clone();
    let css = out.files["app.css"].clone();
    out.files.remove("execution.profile.json");
    out.files.insert("index.html".into(), "<!doctype html><html><head><meta charset=\"utf-8\"></head><body><script src=\"app.js\"></script></body></html>".into());
    out.files.insert("app.js".into(), String::new());
    let frame_body = format!(
        "const approval_digest={};\n{}\n{}",
        serde_json::to_string(approval_digest).unwrap(),
        r#"
const expect=(v,m)=>{if(!v)throw Error(m);},until=async(f,m)=>{for(let i=0;i<300&&!f();i++)await new Promise(r=>setTimeout(r,10));expect(f(),m);};
expect(location.href==='about:srcdoc'&&origin==='null','opaque srcdoc host');
let evalBlocked=false;try{(0,eval)('1');}catch{evalBlocked=true;}expect(evalBlocked,'CSP denies eval');
const violations=[];document.addEventListener('securitypolicyviolation',event=>{if(event.blockedURI!=='eval')violations.push(event.violatedDirective);});
const style=document.createElement('style');style.textContent=cssBytes;document.head.append(style);
const module=await import(moduleUrl),root=document.createElement('main');document.body.append(root);
const env={bindings:{},plans:{},session:null,signal:new AbortController().signal,approved_environment:{approval_digest}};
let mounted=await module.mount(root,env);
const q=s=>root.querySelector(s);
"#,
        probe
    );
    let body = format!(
        r#"
const moduleBytes={},cssBytes={},sesBytes={},testBody={};
const frame=document.createElement('iframe');frame.sandbox='allow-scripts';
const result=new Promise((resolve,reject)=>{{const timer=setTimeout(()=>reject(Error('opaque asset frame timeout')),20000);window.addEventListener('message',function receive(event){{if(event.source!==frame.contentWindow)return;clearTimeout(timer);window.removeEventListener('message',receive);event.data.ok?resolve():reject(Error(event.data.error));}});}});
const bootstrap=`const moduleBytes=${{JSON.stringify(moduleBytes)}},cssBytes=${{JSON.stringify(cssBytes)}},sesBytes=${{JSON.stringify(sesBytes)}}; (async()=>{{try{{const script=document.createElement('script');script.src=URL.createObjectURL(new Blob([sesBytes],{{type:'text/javascript'}}));const ready=new Promise((r,j)=>{{script.onload=r;script.onerror=j;}});document.head.append(script);await ready;lockdown();const moduleUrl=URL.createObjectURL(new Blob([moduleBytes],{{type:'text/javascript'}}));${{testBody}};parent.postMessage({{ok:true}},'*');}}catch(e){{parent.postMessage({{ok:false,error:e.stack||String(e)}},'*');}}}})();`;
frame.srcdoc='<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src \'none\';script-src \'unsafe-inline\' blob:;style-src \'unsafe-inline\';img-src data:;font-src data:;connect-src \'none\';base-uri \'none\';object-src \'none\'"><body><script>'+bootstrap.replace(/<\/script/gi,'<\\/script')+'</script>';
document.body.append(frame);await result;frame.remove();
"#,
        serde_json::to_string(&module).unwrap(),
        serde_json::to_string(&css).unwrap(),
        serde_json::to_string(&out.files["ses.js"]).unwrap(),
        serde_json::to_string(&frame_body).unwrap()
    );
    let evidence = super::run_browser_observed(out, &body);
    let events: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(evidence.join("network.json")).unwrap()).unwrap();
    let document = events
        .iter()
        .find(|event| {
            event["type"] == "Document" && event["url"].as_str().unwrap().starts_with("http:")
        })
        .unwrap();
    let base = document["url"].as_str().unwrap();
    for event in &events {
        let url = event["url"].as_str().unwrap();
        assert!(
            url.starts_with("data:")
                || url.starts_with("blob:null/")
                || url == "about:srcdoc"
                || ["", "app.js", "browser-test.js", "favicon.ico"]
                    .iter()
                    .any(|path| url == format!("{base}{path}")),
            "unexpected network request: {event}"
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_inline_assets_decode_images_and_load_fonts_in_opaque_frame() {
    let source = r#"app "Opaque assets" {layout workspace;
asset red:image from "./red.png";asset body:font from "./body.ttf" licenses ["./OFL.txt"];
font bodyfont{regular:body;weight:400;style:normal;display:swap;}
style{.sample{font-family:bodyfont;}}
actor main{state loads:number=0;action loaded(event:ImageEvent){set loads=loads+1;}
view{<img class="photo" src={red} alt="Synthetic red" on:load={loaded(event)}><p class="loads">{loads}</p><p class="sample">Synthetic sample</p>}}}"#;
    let policy = super::uix_assets_browser::assets::policy();
    let (out, digest) = compile(source, &policy);
    opaque(
        out,
        &digest,
        r#"
await until(()=>q('.loads')?.textContent==='1','image load event delivered');
const image=q('.photo');expect(image.complete&&image.naturalWidth===1&&image.src.startsWith('data:image/png;base64,'),'checked image decoded');
const family=getComputedStyle(q('.sample')).fontFamily;
const fonts=await document.fonts.load('16px '+family);await document.fonts.ready;
expect(fonts.length===1&&fonts[0].status==='loaded'&&family.startsWith('ifc-font-'),'real checked font loaded');
expect(violations.length===0,'asset loading requires no CSP exception');
mounted.dispose();expect(!image.hasAttribute('src')&&!root.childNodes.length,'image and root retire');
mounted=await module.mount(root,env);await until(()=>q('.loads')?.textContent==='1','fresh mount decodes image');mounted.dispose();
"#,
    );
}

fn document_fixture(editor: bool) -> (String, Policy) {
    let (source, policy) = if editor {
        (
            include_str!("../../examples/uix-document-editor.wodget"),
            include_str!("../../examples/uix-document-editor-policy.json"),
        )
    } else {
        (
            include_str!("../../examples/uix-document-reader.wodget"),
            include_str!("../../examples/uix-document-reader-policy.json"),
        )
    };
    let mut source = source
        .replace("\r\n", "\n")
        .replace(
            "layout workspace;",
            "layout workspace;asset red:image from \"./red.png\";",
        )
        .replace("uses load,", "uses")
        .replace("  capability load query(LoadInput) -> Loaded;", "");
    let start = source.find("    resource initial: Loaded = load(").unwrap();
    let end = start + source[start..].find("ready loaded;").unwrap() + "ready loaded;".len();
    source.replace_range(start..end, "");
    source = source.replace(
        "images: []",
        "images: [DocumentImage {key:\"logo\",image:red}]",
    );
    if editor {
        source = source.replace("<section class=\"editor-page\">", "<section class=\"editor-page\"><textarea class=\"source\" bind:value={saved}></textarea>")
            .replace("    parse,\n    open_link;", "    parse;")
            .replace("  capability open_link mutation(text) -> Opened;", "");
    }
    let mut policy: Policy = serde_json::from_str(policy).unwrap();
    for name in ["load", "open_link"] {
        policy.operations.remove(name);
        policy.providers.remove(name);
    }
    policy
        .actors
        .get_mut("main")
        .unwrap()
        .uses
        .retain(|name| name != "load" && name != "open_link");
    (source, policy)
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_inline_assets_document_reader_and_editor_images_in_opaque_frame() {
    for editor in [false, true] {
        let (source, policy) = document_fixture(editor);
        let (out, digest) = compile(&source, &policy);
        opaque(
            out,
            &digest,
            &format!(
                r#"
q('.source').value='![Synthetic logo](logo)';q('.source').dispatchEvent(new Event('input',{{bubbles:true}}));
await new Promise(r=>setTimeout(r,20));q('{}').click();
await until(()=>q('.doc-root img')?.naturalWidth===1,'document image decoded');
expect(q('.doc-root img').src.startsWith('data:image/png;base64,'),'document image uses checked inline payload');
expect(violations.length===0,'document image requires no network or CSP exception');mounted.dispose();expect(!root.childNodes.length,'document owner retired');
"#,
                if editor { ".reload" } else { ".parse" }
            ),
        );
    }
}
