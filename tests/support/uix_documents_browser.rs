use super::uix_fixture as fixture;
use serde_json::{Value, json};
use wodget::{values::documents as doc, web::profile::Profile};

fn reader_policy() -> wodget::check::Policy {
    serde_json::from_str(include_str!(
        "../../examples/uix-document-reader-policy.json"
    ))
    .unwrap()
}
fn reader_artifacts(source: &str, policy: &wodget::check::Policy) -> wodget::artifacts::Artifacts {
    super::uix_assets_browser::assets::compile_with_policy(source, "module {}", policy).unwrap()
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_reader_readiness_retries_after_reveal_and_modality() {
    let source=include_str!("../../examples/uix-document-reader.wodget")
        .replace("state format:","state hidden:bool=true;state ready_count:number=0;state modal:bool=false;action open_modal(){set modal=true;} action close_modal(){set modal=false;} action reveal(){set hidden=false;} state format:")
        .replace("Ready(info) => {", "Ready(info) => {set ready_count=ready_count+1;")
        .replace("{#each snapshots as snapshot key \"current\"}", "<dialog open={modal} aria-label=\"Notice\"><button class=\"close-modal\" on:click={close_modal()}>Close</button></dialog><button class=\"open-modal\" on:click={open_modal()}>Open notice</button><button class=\"reveal\" on:click={reveal()}>Reveal</button><p class=\"ready-count\">{ready_count}</p><div hidden={hidden}>{#each snapshots as snapshot key \"current\"}")
        .replace("{/each}", "{/each}</div>");
    let mut artifacts = reader_artifacts(&source, &reader_policy());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))", "globalThis.documentTest={actors,retryHostEvents};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));
      async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>q('.doc-root'),'hidden reader mounted');await tick();expect(q('.ready-count').textContent==='0','hidden readiness is pending');
      q('.reveal').click();await until(()=>q('.ready-count').textContent==='1','same input ready after reveal');
      const a=documentTest.actors.get('main');documentTest.retryHostEvents(a);documentTest.retryHostEvents(a);await tick();expect(q('.ready-count').textContent==='1','readiness delivered exactly once');
      const source=q('.source');source.value='# Next';source.dispatchEvent(new Event('input',{bubbles:true}));q('.parse').click();q('.open-modal').click();
      await until(()=>q('.doc-root h1')?.textContent==='Next','next reader committed under modal');await tick();expect(q('.ready-count').textContent==='1','modal readiness remains pending');
      q('.close-modal').click();await until(()=>q('.ready-count').textContent==='2','modality release delivers pending readiness');
    "#,
    );
}

fn reader_css_variation(index: usize) {
    let themes = [
        (
            "Notebook",
            ".doc-root { background:#fffdf5; border:1px solid #d7ceb4; border-radius:3px; padding:38px; } .doc-heading { font-family:Georgia,serif; color:#5b4330; } .doc-paragraph { line-height:1.8; color:#453d32; } .doc-cell { border:1px solid #d7ceb4; padding:12px; }",
        ),
        (
            "Midnight",
            ".doc-root { background:#142338; color:#e5edf8; border:1px solid #334d69; border-radius:18px; padding:38px; } .doc-heading { color:#77ddcf; letter-spacing:1px; } .doc-code { background:#24384f; color:#d9f3ff; padding:12px; border-radius:8px; } .doc-cell { border:1px solid #466179; padding:12px; }",
        ),
        (
            "Editorial",
            ".doc-root { background:#ffffff; border:0; border-left:8px solid #e15940; border-radius:0; padding:38px; } .doc-heading { font-family:Georgia,serif; color:#1e2942; } .doc-paragraph { line-height:1.8; } .doc-cell { border-bottom:2px solid #e5e8ef; padding:12px; }",
        ),
    ];
    {
        let (name, css) = themes[index];
        let source = include_str!("../../examples/uix-document-reader.wodget")
            // Put the theme last so it overrides the base part styles.
            .replace("@media print", &format!("{css} @media print"))
            .replace("state format:", "state showcase:bool=false; state format:")
            .replace("set show = false;", "set show = false;set showcase=true;")
            .replace(
                "<h1>Document reader showcase</h1>",
                "{#if !showcase}<h1>Document reader showcase</h1>",
            )
            .replace("</section>", "{/if}</section>");
        let artifacts = reader_artifacts(&source, &reader_policy());
        super::run_browser_capture(
            artifacts,
            &format!(
                r#"
          const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));
          async function until(f,m){{for(let i=0;i<250;i++){{if(f())return;await tick();}}throw Error(m);}}
          await until(()=>q('.doc-root'),'reader');
          const source=q('.source');source.value='# Field notes · {name}\n\nA shared space for **clear decisions**, useful context, and the next step.\n\n## Launch readiness\n\n- Design review complete\n- Customer feedback incorporated\n- Release checklist assigned\n\n| Workstream | Status |\n| --- | --- |\n| Interface | Ready |\n| Documentation | In review |\n\n> Small, well-defined components make complex applications easier to understand.\n\n`Release candidate · November 2026`';source.dispatchEvent(new Event('input',{{bubbles:true}}));q('.parse').click();
          await until(()=>q('.doc-root h1')?.textContent==='Field notes · {name}','styled content');q('.remove').click();await until(()=>!q('.source'),'showcase only');
          expect(q('.doc-root table')&&q('.doc-root strong'),'same semantic reader across CSS treatments');window.scrollTo(0,0);
        "#
            ),
            true,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_reader_css_notebook() {
    reader_css_variation(0);
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_reader_css_midnight() {
    reader_css_variation(1);
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_reader_css_editorial() {
    reader_css_variation(2);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_reader_routes_media_references_and_print() {
    let source = include_str!("../../examples/uix-document-reader.wodget")
        .replace("layout workspace;", "layout workspace; asset red: image from \"./red.png\"; record Empty {} record Id {id:text;} record Search {category:text;q:option<text>;page:option<number>;archived:option<bool>;} union Route { Home; Item(Id); New; Search(Search); } record Location {route:option<Route>;} capability go mutation(Route)->Location;")
        .replace("uses load,", "uses load, go,")
        .replace("state format:", "state interactive: bool=true; action print_mode(){set interactive=!interactive;} state format:")
        .replace("<h1>", "<button class=\"print-mode\" on:click={print_mode()}>Print layout</button><h1>")
        .replace("images: [], references: [], interactive: true", "images: [DocumentImage {key:\"logo\",image:red}], references: [DocumentReference {key:\"record\",label:\"Approved record\",enabled:true},DocumentReference {key:\"disabled\",label:\"Unavailable record\",enabled:false}], interactive: interactive");
    let mut policy = reader_policy();
    let mut navigation = super::navigation_fixture::policy();
    policy.records.extend(navigation.records);
    policy.unions.extend(navigation.unions);
    policy
        .operations
        .insert("go".into(), navigation.operations.remove("go").unwrap());
    policy
        .providers
        .insert("go".into(), navigation.providers.remove("go").unwrap());
    policy
        .actors
        .get_mut("main")
        .unwrap()
        .uses
        .push("go".into());
    policy.providers.get_mut("parse").unwrap().configuration = Some(json!({"references":true}));
    policy.providers.get_mut("export").unwrap().configuration = Some(json!({"references":true}));
    let mut artifacts = reader_artifacts(&source, &policy);
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js = js.replacen(
        "try{\n for(const d of Object.values(program.data))",
        "globalThis.documentTest={actors,guard:()=>{let id=0;const guard=hostAdapters.navigation_guard.create(document.createElement('div'),event=>{id=event.id;},{actor:actors.get('main')});guard.activate();guard.update({dirty:true,answer:0,allow:false});return {guard,id:()=>id};}};\ntry{\n for(const d of Object.values(program.data))",
        1,
    );
    super::run_browser(
        artifacts,
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));
      async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>q('.doc-root'),'reader');
      const source=q('.source');source.value='# Field report\n\n![Team emblem](logo) ![Missing picture](missing)\n\n[[ref:record|Stored label]] [[ref:disabled|Disabled]] [[ref:missing|Unresolved]]\n\n[Search](/search/all?archived=false&page=2&q=field%20notes)';source.dispatchEvent(new Event('input',{bubbles:true}));q('.parse').click();
      await until(()=>q('.doc-root img')?.naturalWidth===1,'bundled image decoded');
      const root=q('.doc-root');expect(root.querySelector('[role=img]').textContent==='Missing picture','missing image labelled without request');
      expect(root.querySelectorAll('button').length===1&&root.textContent.includes('Unavailable record')&&root.textContent.includes('Unresolved'),'disabled and unresolved references inert');
      root.querySelector('button').click();await until(()=>q('.reader-status').textContent==='record','reference identity event');
      q('.export').click();await until(()=>q('.message').textContent==='Exported','reference export');expect(q('.exported').value.includes('ref:record|Stored label'),'resolution does not overwrite stored label');
      let anchor=q('.doc-root a');expect(anchor?.getAttribute('href')==='/search/all?archived=false&page=2&q=field%20notes','typed canonical route href');
      const delayed=documentTest.guard();anchor.click();await until(()=>delayed.id()>0,'navigation waits for guard');q('.print-mode').click();await until(()=>!q('.doc-root a'),'input revision changed');delayed.guard.update({dirty:true,answer:delayed.id(),allow:true});await tick();expect(location.pathname==='/','old revision navigation cancelled');delayed.guard.dispose();
      q('.print-mode').click();await until(()=>q('.doc-root a'),'interactive restored');anchor=q('.doc-root a');
      const stale=documentTest.guard();anchor.click();await until(()=>stale.id()>0,'second guard');const actor=documentTest.actors.get('main'),saved=actor.config.state.current.value;actor.config.state.current.value=null;stale.guard.update({dirty:true,answer:stale.id(),allow:true});await tick();expect(location.pathname==='/','uncommitted stale input cannot navigate');actor.config.state.current.value=saved;stale.guard.dispose();
      let modifierAllowed=false;anchor.addEventListener('click',e=>{modifierAllowed=!e.defaultPrevented;e.preventDefault();},{once:true});anchor.dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true,ctrlKey:true}));expect(modifierAllowed,'modified activation keeps native href behavior');
      anchor.click();await until(()=>location.pathname==='/search/all','normal route activation');expect(location.search==='?archived=false&page=2&q=field%20notes','route query scalar codec');
      q('.print-mode').click();await until(()=>!q('.doc-root a')&&!q('.doc-root button'),'noninteractive print reader');
      document.documentElement.dataset.testMedia='print';await until(()=>!document.documentElement.dataset.testMedia&&matchMedia('print').matches,'print media');
      expect(getComputedStyle(q('.doc-root')).paddingTop==='0px'&&q('.doc-root h1').textContent==='Field report','semantic print layout');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_reader_stale_media_and_atomic_candidate_limits() {
    let source = include_str!("../../examples/uix-document-reader.wodget")
        .replace(
            "layout workspace;",
            "layout workspace; asset red:image from \"./red.png\";",
        )
        .replace(
            "images: [],",
            "images: [DocumentImage {key:\"logo\",image:red}],",
        );
    let mut artifacts = reader_artifacts(&source, &reader_policy());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))",r#"
      globalThis.documentTest={actors,validateDocumentReaders,documentReaderInput,store:()=>contentStore};
      globalThis.pendingImages=[];HTMLImageElement.prototype.decode=function(){return new Promise((resolve,reject)=>pendingImages.push({image:this,resolve,reject}));};
      try{
       for(const d of Object.values(program.data))
    "#,1);
    super::run_browser(
        artifacts,
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));
      async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>q('.doc-root'),'reader');
      const source=q('.source');source.value='![First](logo)';source.dispatchEvent(new Event('input',{bubbles:true}));q('.parse').click();await until(()=>pendingImages.length===1,'pending decode');
      const stale=pendingImages[0];source.value='# Replacement';source.dispatchEvent(new Event('input',{bubbles:true}));q('.parse').click();await until(()=>q('.doc-root h1')?.textContent==='Replacement','replacement committed');stale.reject(Error('decode'));
      await tick();expect(!stale.image.hasAttribute('src')&&q('.reader-status').textContent==='Document ready','late media failure cannot mutate current reader');
      const a=documentTest.actors.get('main'),doc=a.config.state.current.value;
      const style=Object.fromEntries(['root','paragraph','heading','list','table','cell','code','image','reference','selection'].map(k=>[k,'']));
      const input={document:doc,images:[],references:[],style,interactive:true};
      const host={kind:'host',operation:'reader',slot:0};
      documentTest.validateDocumentReaders(a,Array(64).fill(host),[input]);
      let error;try{documentTest.validateDocumentReaders(a,Array(65).fill(host),[input]);}catch(e){error=e.message;}expect(error==='DOCUMENT_READER_LIMIT','65th reader rejected');
      for(const bad of [{...input,style:{...style,root:'lab-hidden'}},{...input,references:[{key:'r',label:'one',enabled:true},{key:'r',label:'two',enabled:true}]}]){let denied=false;try{documentTest.documentReaderInput(a,bad);}catch{denied=true;}expect(denied,'closed styles and unique resolution keys');}
      q('.large').click();await until(()=>q('.doc-root li')&&q('.source').value.length===900*1024,'large reader');
      input.document=a.config.state.current.value;documentTest.validateDocumentReaders(a,Array(10).fill(host),[input]);
      error=null;try{documentTest.validateDocumentReaders(a,Array(11).fill(host),[input]);}catch(e){error=e.message;}expect(error==='DOCUMENT_READER_LIMIT','50000 node aggregate enforced');
      expect(q('.doc-root').querySelectorAll('li').length===1500,'failed candidate validation preserves accepted subtree');
      q('.clear').click();await tick();expect(documentTest.store().usage(a.contentActor).bytes===0,'reader/media roots released');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_compiled_source_storage_components_services_and_teardown() {
    let program =
        wodget::parser::parse(include_str!("../../examples/uix-document-values.wodget")).unwrap();
    let policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-values-policy.json"
    ))
    .unwrap();
    let checked = wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    let mut artifacts = wodget::web::emit(&checked);
    let js = artifacts.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js = js.replacen(marker, "globalThis.documentTest={actors,store:()=>contentStore};\ntry{\n for(const d of Object.values(program.data))", 1);
    super::run_browser(
        artifacts,
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));
      async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>q('.message')?.textContent==='Loaded','source fixture load');
      const a=documentTest.actors.get('main'),store=documentTest.store(),usage=()=>store.usage(a.contentActor);
      expect(q('.source').value.includes('Project notes'),'typed provider doc_text renders in storage control');
      q('.capture').click();await until(()=>q('.same').textContent==='true','component prop, local state and typed output');
      const source=q('.source');source.value='# Edited\n\n**Visual** content';source.dispatchEvent(new Event('input',{bubbles:true}));
      await until(()=>q('.characters').textContent===String(source.value.length),'doc_text native binding');
      q('.parse').click();await until(()=>q('.message').textContent==='Parsed','host parse service');
      expect(q('.same').textContent==='false','new document identity differs');
      q('.export').click();await until(()=>q('.message').textContent==='Exported','host export service');
      expect(q('.exported').value.includes('Edited')&&q('.exported').value.includes('**Visual**'),'Markdown exported from admitted value');
      q('.large').click();await until(()=>q('.source').value.length===900*1024,'large compiled provider frame');
      expect(store.read(a.contentActor,a.config.state.current.value).node_count===5000,'5000 nodes through source-declared provider/state/view');
      q('.clear').click();await tick();expect(usage().documents===1,'component retains its snapshot after actor/resource release');
      q('.forward').click();await until(()=>q('.message').textContent==='Copied','component snapshot usable after actor clear');
      q('.remove').click();q('.clear').click();await tick();expect(usage().bytes===0,'component teardown and cleared resource/state/view release every backing');
    "#,
    );
}
use std::collections::BTreeMap;

struct Links;
impl doc::LinkAdmission for Links {
    fn route_href(&self, name: &str, params: &BTreeMap<String, String>) -> Option<String> {
        self.allows_route(name, params)
            .then(|| "/records/r1".into())
    }
    fn route_target(&self, href: &str) -> Option<(String, BTreeMap<String, String>)> {
        (href == "/records/r1").then(|| {
            (
                "record".into(),
                BTreeMap::from([("id".into(), "r1".into())]),
            )
        })
    }
    fn allows_external(&self, href: &str) -> bool {
        href == "https://example.test/page"
    }
    fn allows_route(&self, name: &str, params: &BTreeMap<String, String>) -> bool {
        name == "record" && params == &BTreeMap::from([("id".into(), "r1".into())])
    }
}
fn error(e: doc::Error) -> &'static str {
    match e {
        doc::Error::InvalidInput => "invalid_input",
        doc::Error::LimitExceeded => "limit_exceeded",
        doc::Error::LinkRejected => "link_rejected",
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_action_locals_retain_sole_state_backing() {
    let source = include_str!("../../examples/uix-document-values.wodget")
        .replace("state format:", "state vault: option<document> = null; derive remembered: option<document> = vault; state format:")
        .replace("set source = value.source;", "set vault=value.document; set source=value.source;")
        .replace("action load_large()", "action local_copy() { match(remembered) { Some(saved) => { set vault=null; set vault=saved; set message=\"Retained\"; } None => {} } } action drop_vault() { set vault=null; } action load_large()")
        .replace("<h1>", "<button class=\"local-copy\" on:click={local_copy()}>Round trip local</button><button class=\"drop-vault\" on:click={drop_vault()}>Drop</button><h1>");
    let program = wodget::parser::parse(&source).unwrap();
    let policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-values-policy.json"
    ))
    .unwrap();
    let mut artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js = js.replacen("try{\n for(const d of Object.values(program.data))", "globalThis.documentTest={actors,store:()=>contentStore};\ntry{\n for(const d of Object.values(program.data))", 1);
    super::run_browser(
        artifacts,
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));
      async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>q('.message')?.textContent==='Loaded','load');
      const a=documentTest.actors.get('main'),store=documentTest.store(),usage=()=>store.usage(a.contentActor);
      q('.clear').click();await tick();expect(usage().documents===1,'non-rendered vault owns only backing');
      q('.local-copy').click();await until(()=>q('.message').textContent==='Retained','action local survives clearing sole state root');
      expect(usage().documents===1,'restore shares original backing');
      q('.drop-vault').click();await tick();expect(usage().bytes===0,'execution read root released at completion');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_compiled_stream_releases_each_delivered_item() {
    let source = include_str!("../../examples/uix-document-values.wodget")
        .replace("capability load query", "capability load stream");
    let program = wodget::parser::parse(&source).unwrap();
    let mut policy: wodget::check::Policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-values-policy.json"
    ))
    .unwrap();
    policy.operations.get_mut("load").unwrap().kind = wodget::ast::OperationKind::Stream;
    policy.providers.get_mut("load").unwrap().transport = wodget::providers::Transport::Ndjson;
    let mut artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js = js.replacen("try{\n for(const d of Object.values(program.data))", r#"
      globalThis.documentTest={actors,store:()=>contentStore};
      const originalFetch=globalThis.fetch;
      globalThis.fetch=(url,options)=>{
        if(url!=='/demo-api/document_load')return originalFetch(url,options);
        const doc={version:1,root:'r',nodes:[{id:'r',content:{tag:'document',value:{children:[]}}}]};
        const body=Array.from({length:5},(_,i)=>JSON.stringify({document:doc,source:String(i).repeat(900*1024)})).join('\n')+'\n';
        return Promise.resolve(new Response(body,{headers:{'content-type':'application/x-ndjson'}}));
      };
      try{
       for(const d of Object.values(program.data))
    "#,1);
    super::run_browser(
        artifacts,
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));
      async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>q('.source')?.value.startsWith('44444'),'all five large stream frames delivered');
      const a=documentTest.actors.get('main'),store=documentTest.store();
      await until(()=>a.resources.initial.status==='ready','stream complete');
      expect(store.usage(a.contentActor).documents===1,'past stream items are not retained by request');
      q('.clear').click();await tick();expect(store.usage(a.contentActor).bytes===0,'stream/state/view roots fully released');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_drag_tokens_deliver_and_invalidate_owned_snapshots() {
    let source = include_str!("../../examples/uix-document-values.wodget")
        .replace("state format:", "interaction movement { source option<document>; target option<document>; placement container; drop moved; } action moved(item: option<document>, destination: option<document>) { set copied=item; set message=\"Moved\"; } state format:")
        .replace("<h1>", "<div drag:surface={movement}><button class=\"drag-content\" drag:source={movement} drag:key={\"content\"} drag:value={current} drag:label={\"Document\"}>Move document</button><div class=\"document-target\" drag:target={movement} drag:key={\"destination\"} drag:value={current} drag:label={\"Collection\"}>Collection</div></div><h1>");
    let program = wodget::parser::parse(&source).unwrap();
    let policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-values-policy.json"
    ))
    .unwrap();
    let mut artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js = js.replacen("try{\n for(const d of Object.values(program.data))", "globalThis.documentTest={actors,session:()=>dragSession,store:()=>contentStore};\ntry{\n for(const d of Object.values(program.data))", 1);
    super::run_browser(
        artifacts,
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));
      async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      const key=async key=>{document.documentElement.dataset.testKey=key;await until(()=>!document.documentElement.dataset.testKey,'native key');};
      await until(()=>q('.message')?.textContent==='Loaded','load');
      q('.drag-content').focus();await key('Space');expect(documentTest.session()!==null,'document drag picked up');await key('Space');
      await until(()=>q('.message').textContent==='Moved','document drop dispatched');expect(q('.same').textContent==='true','source document preserved');
      await new Promise(r=>setTimeout(r,510));q('.drag-content').focus();await key('Space');expect(documentTest.session()!==null,'second pickup');
      q('.large').click();await until(()=>q('.source').value.length===900*1024,'replacement loaded');
      expect(documentTest.session()===null,'changed opaque token invalidates active drag');
      q('.clear').click();await tick();const a=documentTest.actors.get('main');expect(documentTest.store().usage(a.contentActor).bytes===0,'drop and cancellation roots released');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_reader_renders_semantics_and_releases_owned_subtree() {
    let program =
        wodget::parser::parse(include_str!("../../examples/uix-document-reader.wodget")).unwrap();
    let policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-reader-policy.json"
    ))
    .unwrap();
    let mut artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.documentTest={actors,store:()=>contentStore};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));
      async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>q('.doc-root h1')?.textContent==='Project notes','formatted document loaded');
      expect(q('.doc-root strong')?.textContent==='formatted'&&q('.doc-root ul')?.children.length===2,'native strong/list semantics');
      await until(()=>q('.reader-status').textContent==='Document ready','ready after commit');
      const source=q('.source');source.value='# Reader\n\n| First | Second |\n| --- | --- |\n| **One** | Two |\n\n```text\n<script>inert</script>\n```';source.dispatchEvent(new Event('input',{bubbles:true}));q('.parse').click();
      await until(()=>q('.doc-root table')!==null,'table rendered');expect(q('.doc-root thead th').scope==='col'&&q('.doc-root tbody td strong').textContent==='One','table header/body semantics');
      expect(q('.doc-root pre code').textContent.includes('<script>inert</script>')&&!q('.doc-root script'),'literal code never interpreted as HTML');
      q('.large').click();await until(()=>q('.doc-root ul')?.children.length===1500,'large list bypasses ordinary template limits');
      expect(q('.doc-root p').textContent.length===20000,'long document text remains intact');
      q('.clear').click();await tick();expect(!q('.doc-root'),'owned reader removed');const a=documentTest.actors.get('main');expect(documentTest.store().usage(a.contentActor).bytes===0,'reader backing released');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_reader_links_use_existing_actor_grants() {
    let source=include_str!("../../examples/uix-document-reader.wodget")
        .replace("record DocumentStyle", "record Empty {} capability open_external mutation(text) -> Empty; record DocumentStyle")
        .replace("uses load,", "uses load, open_external,");
    let program = wodget::parser::parse(&source).unwrap();
    let mut policy: wodget::check::Policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-reader-policy.json"
    ))
    .unwrap();
    policy
        .actors
        .get_mut("main")
        .unwrap()
        .uses
        .push("open_external".into());
    policy.records.insert("Empty".into(), Default::default());
    policy.operations.insert("open_external".into(),serde_json::from_value(json!({"kind":"mutation","input":"text","output":{"record":"Empty"},"binding":"external"})).unwrap());
    policy.providers.insert("external".into(),serde_json::from_value(json!({"transport":"host","adapter":"external_open","configuration":{"hosts":["example.test"]}})).unwrap());
    let mut artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))",r#"
      globalThis.readerNavigation=[];const originalRequest=browserRequest;
      browserRequest=(op,arg,...rest)=>{if(op.provider.adapter==='external_open'){readerNavigation.push({name:op.actor,arg});return Promise.resolve({});}return originalRequest(op,arg,...rest);};
      try{\n for(const d of Object.values(program.data))
    "#.replace("\\n","\n").as_str(),1);
    super::run_browser(
        artifacts,
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));
      async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>q('.doc-root')!==null,'reader');
      const source=q('.source');source.value='[Allowed](https://example.test/page) and [Denied](https://other.test/page)';source.dispatchEvent(new Event('input',{bubbles:true}));q('.parse').click();
      await until(()=>q('.doc-root a')!==null,'admitted native link');const anchor=q('.doc-root a');
      expect(anchor.href==='https://example.test/page'&&q('.doc-root').querySelectorAll('a').length===1,'ungranted host remains literal content');
      anchor.click();await until(()=>readerNavigation.length===1,'normal click uses admitted external operation');
      expect(readerNavigation[0].name==='main'&&readerNavigation[0].arg===anchor.href,'actor-bound native link target');
      q('.clear').click();anchor.click();await tick();expect(readerNavigation.length===1,'detached link cannot navigate');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_retention_kernel_matches_rust_atomic_ownership_and_limits() {
    use doc::retention::{Kind, Ledger};
    // Explicit trace covers reservation adjustment, duplicate aliases, rejected
    // cross-actor roots, temporary capacity, teardown and stale identities.
    let steps = json!([
        ["reserve", 0, 1000, "document"],
        ["admit", 0, 0, 600, "document"],
        ["retain", 0, [0, 0]],
        ["retain", 1, [0]],
        ["release", 1, 0],
        ["reserve", 0, 200, "text"],
        ["admit", 0, 2, 201, "text"],
        ["admit", 0, 2, 20, "document"],
        ["admit", 0, 2, 100, "text"],
        ["replace", 0, 1, [0, 1]],
        ["release", 0, 0],
        ["release", 0, 2],
        ["replace", 0, 1, [1]],
        ["retain", 0, [0]],
        ["reserve", 1, 67108864, "text"],
        ["reserve", 1, 1, "text"],
        ["reserve", 2, 67108764, "text"],
        ["reserve", 2, 1, "text"],
        ["release", 0, 1],
        ["reserve", 2, 100, "text"],
        ["retire", 1],
        ["release", 1, 3],
        ["retire", 2],
        ["retire", 0]
    ]);
    let mut ledger = Ledger::new().unwrap();
    let actors: Vec<_> = (0..3).map(|_| ledger.actor().unwrap()).collect();
    let mut roots = vec![];
    let mut backings = vec![];
    let mut expected = vec![];
    for step in steps.as_array().unwrap() {
        let at = |i: usize| step[i].as_u64().unwrap() as usize;
        let actor = actors[at(1)];
        let kind = |i| {
            if step[i] == "document" {
                Kind::Document
            } else {
                Kind::Text
            }
        };
        let retired = |values: Vec<_>| {
            json!(
                values
                    .iter()
                    .map(|b| backings.iter().position(|v| v == b).unwrap())
                    .collect::<Vec<_>>()
            )
        };
        let result = match step[0].as_str().unwrap() {
            "reserve" => ledger.reserve(actor, at(2), kind(3)).map(|root| {
                roots.push(root);
                json!(roots.len() - 1)
            }),
            "admit" => ledger
                .admit(actor, roots[at(2)], at(3), kind(4))
                .map(|backing| {
                    backings.push(backing);
                    json!(backings.len() - 1)
                }),
            "retain" => {
                let aliases: Vec<_> = step[2]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| backings[v.as_u64().unwrap() as usize])
                    .collect();
                ledger.retain(actor, &aliases).map(|root| {
                    roots.push(root);
                    json!(roots.len() - 1)
                })
            }
            "replace" => {
                let aliases: Vec<_> = step[3]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| backings[v.as_u64().unwrap() as usize])
                    .collect();
                ledger.replace(actor, roots[at(2)], &aliases).map(retired)
            }
            "release" => ledger.release(actor, roots[at(2)]).map(retired),
            "retire" => ledger.retire(actor).map(retired),
            _ => unreachable!(),
        };
        let result = match result {
            Ok(v) => json!({"value":v}),
            Err(e) => json!({"error":format!("{e:?}")}),
        };
        let usage: Vec<_> = actors
            .iter()
            .map(|actor| {
                ledger
                    .usage(*actor)
                    .ok()
                    .map(|u| json!({"bytes":u.bytes,"documents":u.documents,"roots":u.roots}))
            })
            .collect();
        expected.push(json!({"result":result,"usage":usage,"bytes":ledger.session_bytes()}));
    }
    let routines = doc::retention::javascript();
    super::run_browser(
        fixture::compile("<p>Document accounting</p>", Profile::Uix1).unwrap(),
        &format!(
            r#"
      {routines}
      const ledger=createDocumentRetention(),actors=[ledger.actor(),ledger.actor(),ledger.actor()],roots=[],backings=[];
      const steps={steps},expected={expected};
      for(const [i,step]of steps.entries()){{let result;const [op,a,...args]=step,actor=actors[a];try{{let value;
        if(op==='reserve'){{roots.push(ledger.reserve(actor,...args));value=roots.length-1;}}
        else if(op==='admit'){{backings.push(ledger.admit(actor,roots[args[0]],args[1],args[2]));value=backings.length-1;}}
        else if(op==='retain'){{roots.push(ledger.retain(actor,args[0].map(i=>backings[i])));value=roots.length-1;}}
        else {{const retired=op==='replace'?ledger.replace(actor,roots[args[0]],args[1].map(i=>backings[i])):op==='release'?ledger.release(actor,roots[args[0]]):ledger.retire(actor);value=retired.map(b=>backings.indexOf(b)).sort((a,b)=>a-b);}}
        result={{value}};
      }}catch(e){{result={{error:e.message}};}}
      const usage=actors.map(a=>{{try{{return ledger.usage(a);}}catch{{return null;}}}}),actual={{bytes:ledger.sessionBytes(),result,usage}};
      expect(JSON.stringify(actual)===JSON.stringify(expected[i]),'retention trace '+i+': '+JSON.stringify(actual));
      }}
      const other=createDocumentRetention(),a=other.actor();let rejected=false;try{{other.retain(a,[backings[0]]);}}catch(e){{rejected=e.message==='Retired';}}expect(rejected,'session ownership');
      const bounded=createDocumentRetention(),b=bounded.actor(),slots=[];
      for(let i=0;i<256;i++)slots.push(bounded.reserve(b,1,'document'));
      rejected=false;try{{bounded.reserve(b,0,'document');}}catch(e){{rejected=e.message==='Limit';}}expect(rejected,'256 document slots include reservations');
      bounded.retire(b);expect(bounded.sessionBytes()===0,'retirement releases reservations');
    "#,
            expected = serde_json::to_string(&expected).unwrap()
        ),
    );
}
fn expected(raw: String) -> Value {
    match doc::decode_wire(&raw, &Links) {
        Ok(d) => {
            json!({"raw":raw,"value":{"canonical":d.canonical(),"node_count":d.node_count(),"accounting_bytes":d.accounting_bytes()}})
        }
        Err(e) => json!({"raw":raw,"error":error(e)}),
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_provider_state_view_admission_is_atomic_and_owned() {
    let service_source = "# Hello\n\n**Formatted** text";
    let service_document = doc::parse(
        service_source,
        doc::Format::Markdown,
        doc::ParseOptions::default(),
        &Links,
    )
    .unwrap()
    .document;
    let service_export = serde_json::to_string(
        &doc::export(
            &service_document,
            doc::Format::Markdown,
            doc::ParseOptions::default(),
            &Links,
        )
        .unwrap(),
    )
    .unwrap();
    let source = format!(
        "{}\n\n{}\n{}",
        "x".repeat(20_000),
        "- item\n".repeat(1500),
        "paragraph\n\n".repeat(248)
    );
    let document = doc::parse(
        &source,
        doc::Format::Markdown,
        doc::ParseOptions::default(),
        &Links,
    )
    .unwrap()
    .document;
    assert_eq!(document.node_count(), 5000);
    let mut wire: Value = serde_json::from_str(document.canonical()).unwrap();
    let ids: std::collections::BTreeMap<_, _> = wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, n)| {
            (
                n["id"].as_str().unwrap().to_owned(),
                format!("{i:06}{}", "\0".repeat(45)),
            )
        })
        .collect();
    wire["root"] = json!(ids[wire["root"].as_str().unwrap()]);
    for node in wire["nodes"].as_array_mut().unwrap() {
        node["id"] = json!(ids[node["id"].as_str().unwrap()]);
        if let Some(children) = node["content"]["value"]
            .get_mut("children")
            .and_then(Value::as_array_mut)
        {
            for child in children {
                *child = json!(ids[child.as_str().unwrap()]);
            }
        }
    }
    let raw = serde_json::to_string(
        &json!({"body":wire,"source":"a".repeat(900*1024),"title":"Title","small":["item"]})
            .to_string(),
    )
    .unwrap();
    let mut artifacts =
        fixture::compile("<p>Provider document lifecycle</p>", Profile::Uix1).unwrap();
    let js = artifacts.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js=js.replacen(marker,"globalThis.contentTest={actors,records:program.records,scalars:program.scalars,unions:program.unions,contentDecode,contentEncode,contentRelease,contentRetain,typedLocal,setState,refresh,request,store:()=>contentStore};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        &format!(
            r#"
      const t=contentTest,a=t.actors.get('main'),holder={{}},raw={raw},type={{record:'ContentResponse'}};
      t.records.ContentResponse={{body:'document',source:'doc_text',title:'text',small:{{list:'text'}}}};t.records.ContentRequest={{}};
      const op={{kind:'query',input:{{record:'ContentRequest'}},output:type,provider:{{transport:'wire',path:'/content',configuration:{{parameters:[],request_bytes:2000000,response_bytes:16777216}}}}}};
      const savedFetch=globalThis.fetch;let body=raw;
      globalThis.fetch=async()=>new Response(body,{{status:200,headers:{{'content-type':'application/json'}}}});
      try{{
       const value=await t.request(op,{{}},new AbortController().signal,null,undefined,{{actor:a,holder,live:()=>a.live}});
       const store=t.store(),usage=()=>store.usage(a.contentActor);
       expect(usage().documents===1,'provider document admitted once');
       expect(store.read(a.contentActor,value.body).node_count===5000,'5000 document nodes bypass only the special list budget');
       expect(store.read(a.contentActor,value.source).length===900*1024,'large doc_text remains special');
       const encoded=t.contentEncode(a,value,type);expect(JSON.parse(encoded).body.nodes.length===5000,'provider argument uses the special reverse codec');
       a.config.state.content={{type:{{option:type}},value:null}};t.setState(a,['content'],value);t.contentRelease(a,holder);
       const originalView=a.instance.view;a.config.descriptors=[...a.config.descriptors,{{kind:'value',type:{{option:'document'}}}}];a.instance={{...a.instance,view:()=>[...originalView(),value.body]}};
       t.refresh(a);t.setState(a,['content'],null);expect(usage().documents===1,'accepted view retains after state replacement');
       const retained=usage().bytes;
       for(const edit of [v=>v.title='x'.repeat(4097),v=>v.small=Array(1001).fill('x'),v=>v.body.nodes[1].extra=true]){{
        const invalid=JSON.parse(raw);edit(invalid);body=JSON.stringify(invalid);let error;
        try{{await t.request(op,{{}},new AbortController().signal,null,undefined,{{actor:a,holder,live:()=>true}});}}catch(e){{error=e.code;}}
        expect(!!error&&usage().bytes===retained&&usage().documents===1,'invalid response leaves accepted view and accounting unchanged');
       }}
       body=raw;let error;try{{await t.request(op,{{}},new AbortController().signal,null,undefined,{{actor:a,holder,live:()=>false}});}}catch(e){{error=e.code;}}
       expect(error==='CANCELLED'&&usage().bytes===retained,'late response cannot publish a backing');
       t.records.ManyContent={{items:{{list:'doc_text'}}}};error=null;
       try{{t.contentDecode(a,holder,JSON.stringify({{items:Array(9).fill('x')}}),{{record:'ManyContent'}});}}catch(e){{error=e.code;}}
       expect(error==='DOCUMENT_LIMIT'&&usage().bytes===retained,'eight-field ceiling rejects atomically');
       a.instance={{...a.instance,view:()=>[...originalView(),null]}};t.refresh(a);expect(usage().bytes===0,'last accepted-view root releases document and text');
       Object.assign(t.scalars,{{DocumentFormat:{{kind:'enum',values:['markdown','plain']}},DocumentCount:{{kind:'integer',bits:32,signed:false}},DocumentWarning:{{kind:'enum',values:['unsupported_syntax','raw_html','link_rejected','image_rejected','reference_invalid','table_irregular','depth_flattened']}}}});
       Object.assign(t.records,{{DocumentError:{{code:'text',retry:'text',message:'text'}},DocumentParseInput:{{source:'doc_text',format:{{record:'DocumentFormat'}}}},DocumentExportInput:{{document:'document',format:{{record:'DocumentFormat'}}}},DocumentWarningRecord:{{code:{{record:'DocumentWarning'}},line:'number',column:'number'}},DocumentParsed:{{document:'document',warnings:{{list:{{record:'DocumentWarningRecord'}}}},omitted_warnings:{{record:'DocumentCount'}}}},DocumentExported:{{text:'doc_text'}}}});
       t.unions.DocumentParseReply={{Ok:{{record:'DocumentParsed'}},Error:{{record:'DocumentError'}}}};t.unions.DocumentExportReply={{Ok:{{record:'DocumentExported'}},Error:{{record:'DocumentError'}}}};
       const text=t.contentDecode(a,holder,JSON.stringify('# Hello\n\n**Formatted** text'),'doc_text');
       const parseOp={{actor:'main',kind:'query',input:{{record:'DocumentParseInput'}},output:{{record:'DocumentParseReply'}},provider:{{transport:'host',adapter:'document_parse'}}}},exportOp={{actor:'main',kind:'query',input:{{record:'DocumentExportInput'}},output:{{record:'DocumentExportReply'}},provider:{{transport:'host',adapter:'document_export'}}}},ctx={{actor:a,holder,live:()=>a.live}};
       const parsed=await t.request(parseOp,{{source:text,format:'markdown'}},new AbortController().signal,null,undefined,ctx);
       expect(parsed.tag==='Ok'&&parsed.value.omitted_warnings==='0'&&parsed.value.warnings.length===0,'parse service produces the typed success envelope');
       const exported=await t.request(exportOp,{{document:parsed.value.document,format:'markdown'}},new AbortController().signal,null,undefined,ctx);
       expect(exported.tag==='Ok'&&store.read(a.contentActor,exported.value.text)==={service_export},'Markdown storage round trip through actual host services: '+JSON.stringify(exported.tag==='Ok'?store.read(a.contentActor,exported.value.text):exported));
       const tooLarge=t.contentDecode(a,holder,JSON.stringify('x'.repeat(400001)),'doc_text'),beforeFailure=usage().bytes;
       const failed=await t.request(parseOp,{{source:tooLarge,format:'plain'}},new AbortController().signal,null,undefined,ctx);
       expect(failed.tag==='Error'&&failed.value.code==='limit_exceeded'&&usage().bytes===beforeFailure,'parse error is a domain reply without partial backing');
       t.contentRelease(a,holder);expect(usage().bytes===0,'parse/export result lifetimes release together');
       a.live=false;a.lifetime.dispose();expect(store.sessionBytes()===0,'provider fixture teardown');
      }}finally{{globalThis.fetch=savedFetch;}}
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_runtime_state_action_and_output_roots_preserve_values() {
    let document = doc::parse(
        "Retained",
        doc::Format::Plain,
        doc::ParseOptions::default(),
        &Links,
    )
    .unwrap()
    .document;
    let raw = serde_json::to_string(document.canonical()).unwrap();
    let mut artifacts = fixture::compile("<p>Runtime document roots</p>", Profile::Uix1).unwrap();
    let js = artifacts.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js=js.replacen(marker,"globalThis.contentTest={actors,contentImport,contentRelease,contentRetain,typed,typedLocal,setState,dispatch,apiFor,lifetime,store:()=>contentStore};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        &format!(
            r#"
      const t=contentTest,a=t.actors.get('main'),holder={{}},raw={raw};
      const value=t.contentImport(a,holder,'document',raw),store=t.store(),usage=()=>store.usage(a.contentActor);
      a.config.state.doc={{type:{{option:'document'}},value:null}};
      a.config.state.copy={{type:{{option:'document'}},value:null}};
      t.setState(a,['doc'],value);t.setState(a,['copy'],value);t.contentRelease(a,holder);
      expect(usage().documents===1,'state aliases share one backing');
      let code;try{{t.typed(value,{{record:'NeverDeclared'}});}}catch(e){{code=e.code;}}expect(code==='DOCUMENT_TYPE','opaque content never masquerades as ordinary record');
      const other={{...a,contentActor:null,contentRetired:false,lifetime:t.lifetime()}};code=null;
      try{{t.typedLocal(other,value,'document');}}catch(e){{code=e.code;}}expect(code==='DOCUMENT_OWNER','typed local rejects another actor');other.lifetime.dispose();
      const releases=[],received=[],api=t.apiFor(a);
      const functions={{receive:(_token,v)=>{{received.push(v);t.setState(a,['doc'],v);}},hold:(token,v)=>new Promise(resolve=>releases.push(()=>{{api.emit(token,0,v,[v]);resolve();}})),bad:(token,v)=>{{api.emit(token,0,v,[v]);throw Error('intentional');}}}};
      a.instance={{...a.instance,actions:{{...a.instance.actions,...functions}}}};
      for(const name of Object.keys(functions)){{a.config.actions[name]=[{{name:'value',ty:'document'}}];a.config.actionPolicies[name]={{concurrency:'queue',lifetime:'actor',scope:null}};a.actions[name]={{pending:false,error:null,active:new Set(),queue:[],generation:0}};}}
      a.config.outputs={{...a.config.outputs,hold:{{0:{{target:'receive',type:'document'}}}},bad:{{0:{{target:'receive',type:'document'}}}}}};
      const first=t.dispatch(a,'hold',[value]),second=t.dispatch(a,'hold',[value]);
      t.setState(a,['doc'],null);t.setState(a,['copy'],null);expect(usage().documents===1,'active and queued actions retain cleared state values');
      releases.shift()();expect(await first===true,'first action completes');await Promise.resolve();
      expect(releases.length===1&&usage().documents===1,'queue handoff retains before previous root release');
      releases.shift()();expect(await second===true,'second action completes');await Promise.resolve();await Promise.resolve();
      expect(received.length===2&&received.every(v=>v===value),'queued outputs preserve identity');
      expect(await t.dispatch(a,'bad',[value])===false,'failed output segment discarded');await Promise.resolve();expect(received.length===2,'failed output is not delivered');
      t.setState(a,['doc'],null);expect(usage().documents===0,'finished actions and delivered/discarded outputs release all roots');
      code=null;try{{t.typedLocal(a,value,'document');}}catch(e){{code=e.code;}}expect(code==='DOCUMENT_OWNER','unretained value cannot revive');
      const next=t.contentImport(a,holder,'document',raw);t.setState(a,['doc'],next);t.contentRelease(a,holder);
      a.live=false;a.lifetime.dispose();expect(store.sessionBytes()===0,'actor teardown releases state');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_owned_values_reserve_once_share_roots_and_retire() {
    let document = doc::parse(
        "# Hello\n\nWorld",
        doc::Format::Markdown,
        doc::ParseOptions::default(),
        &Links,
    )
    .unwrap()
    .document;
    let raw = serde_json::to_string(document.canonical()).unwrap();
    let charge = document.accounting_bytes();
    let routines = doc::store_javascript();
    super::run_browser(
        fixture::compile("<p>Owned document values</p>", Profile::Uix1).unwrap(),
        &format!(
            r#"
      {routines}
      let parses=0;const nativeJSON=globalThis.JSON,JSON={{parse:(...args)=>{{parses++;return nativeJSON.parse(...args);}},stringify:nativeJSON.stringify}};
      const raw={raw},charge={charge},store=createDocumentValueStore(),a=store.actor(),b=store.actor(),initial=store.open(a),state=store.open(a),event=store.open(a),foreign=store.open(b);
      function rejects(code,run){{let actual;try{{run();}}catch(e){{actual=e.message;}}expect(actual===code,'expected '+code+', got '+actual);}}
      const value=store.import(a,initial,'document',raw);expect(Object.isFrozen(value)&&Object.keys(value).length===0,'opaque immutable actor value');
      expect(store.usage(a).bytes===charge&&store.usage(a).documents===1,'temporary roots and input reservations released');
      parses=0;store.set(a,state,[value,value]);store.set(a,event,[value]);store.check(a,value,'document');expect(parses===0,'assignment, props, queues and checks never reparse');
      store.close(a,initial);expect(store.usage(a).bytes===charge,'aliases charged once');
      rejects('Owner',()=>store.set(b,foreign,[value]));rejects('Type',()=>store.check(a,value,'doc_text'));rejects('Retired',()=>store.check(a,{{}},'document'));
      const before=JSON.stringify(store.usage(a));
      const bad=JSON.parse(raw);bad.nodes.find(n=>n.content.tag==='paragraph').content.value.children=[];
      // Orphaned wire rejects before publication and preserves accepted roots.
      rejects('invalid_input',()=>store.import(a,state,'document',JSON.stringify(bad)));
      expect(JSON.stringify(store.usage(a))===before,'failed import restores exact ledger usage');
      const independent=store.import(a,state,'document',raw);expect(store.usage(a).documents===2&&store.equal(a,value,independent),'equal content imports are independently charged');
      store.set(a,state,[independent]);store.close(a,event);rejects('Retired',()=>store.read(a,value));expect(store.usage(a).documents===1,'last alias frees its payload');
      const text=store.import(a,state,'doc_text',JSON.stringify('😀'.repeat(10000)));expect(store.read(a,text).length===20000,'long special text is retained');
      store.retire(a);rejects('Retired',()=>store.read(a,independent));store.retire(b);expect(store.sessionBytes()===0,'actor retirement releases every backing');
      const bounded=createDocumentValueStore(),owner=bounded.actor(),root=bounded.open(owner);
      for(let i=0;i<256;i++)bounded.import(owner,root,'document',raw);
      const used=JSON.stringify(bounded.usage(owner));rejects('Limit',()=>bounded.import(owner,root,'document',raw));expect(JSON.stringify(bounded.usage(owner))===used,'over-limit normalized admission is atomic');
      bounded.retire(owner);expect(bounded.sessionBytes()===0,'reservation failure leaves no leaked roots');
      const charges=[];createDocumentProcessor({{allowsRoute:()=>false,allowsExternal:()=>false}},n=>charges.push(n)).decode(raw);
      expect(charges.length===1&&charges[0]===charge,'exact backing reservation occurs once, not during comparison scratch reparse');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_immutable_export_avoids_readmission_and_measures_large_values() {
    let source = format!("{}\n{}", "x".repeat(20000), "x\n".repeat(2499));
    let document = doc::parse(
        &source,
        doc::Format::Plain,
        doc::ParseOptions::default(),
        &Links,
    )
    .unwrap()
    .document;
    let mut wire: Value = serde_json::from_str(document.canonical()).unwrap();
    let ids: BTreeMap<_, _> = wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, n)| {
            (
                n["id"].as_str().unwrap().to_owned(),
                format!("{i:06}{}", "\0".repeat(45)),
            )
        })
        .collect();
    wire["root"] = json!(ids[wire["root"].as_str().unwrap()]);
    for node in wire["nodes"].as_array_mut().unwrap() {
        node["id"] = json!(ids[node["id"].as_str().unwrap()]);
        if let Some(children) = node["content"]["value"]
            .get_mut("children")
            .and_then(Value::as_array_mut)
        {
            for child in children {
                *child = json!(ids[child.as_str().unwrap()]);
            }
        }
    }
    let raw = serde_json::to_string(&wire.to_string()).unwrap();
    let routines = doc::javascript();
    super::run_browser(
        fixture::compile("<p>Document performance</p>", Profile::Uix1).unwrap(),
        &format!(
            r#"
      {routines}
      let parses=0;const nativeJSON=globalThis.JSON,JSON={{parse:(...args)=>{{parses++;return nativeJSON.parse(...args);}},stringify:nativeJSON.stringify}};
      let checks=0;const policy={{allowsRoute:()=>false,allowsExternal:href=>{{checks++;return href==='https://example.test/page';}}}},processor=createDocumentProcessor(policy);
      const linked=processor.parse('[Link](https://example.test/page)','markdown').document;checks=0;
      processor.export(linked,'markdown');expect(checks===1,'one link policy scan on immutable export');
      for(const invalid of [{{...linked}},createDocumentCodec(policy).decode(linked.canonical)]){{let error;try{{processor.export(invalid,'markdown');}}catch(e){{error=e.message;}}expect(error==='invalid_input','unadmitted value cannot bypass admission');}}
      const denied=createDocumentProcessor({{allowsRoute:()=>false,allowsExternal:()=>false}});let error;
      try{{denied.export(linked,'plain');}}catch(e){{error=e.message;}}expect(error==='link_rejected','new destination policy still enforced');
      const raw={raw},value=processor.decode(raw);parses=0;
      processor.export(value,'markdown');
      expect(parses===0,'immutable export reuses normalized backing without JSON or Markdown parsing: '+parses);
      const normalized=normalizedDocumentWire(value);
      expect(Object.isFrozen(normalized)&&Object.isFrozen(normalized.nodes)&&normalized.nodes.every(n=>Object.isFrozen(n)&&Object.isFrozen(n.content)&&(!n.content.value||Object.isFrozen(n.content.value))),'normalized backing is deeply immutable');
      function measure(run){{run();const start=performance.now();for(let i=0;i<5;i++)run();return (performance.now()-start)/5;}}
      const report={{nodes:value.node_count,wire_bytes:new TextEncoder().encode(raw).length,samples:5,admission_ms:measure(()=>processor.decode(raw)),immutable_export_ms:measure(()=>processor.export(value,'markdown'))}};
      const pre=document.createElement('pre');pre.id='document-performance';pre.textContent=JSON.stringify(report);document.body.append(pre);
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_target_codec_matches_rust_normalization_and_rejections() {
    let source = "# Heading\n\n**Bold** _em_ ~~strike~~ `code` [link](https://example.test/page) ![alt](key) [[ref:r|label]]\n\n> Quoted\n\n- [x] Done\n\n2. Ordered\n\n```rust\nx\n```\n\n---\n\n| A | B |\n| --- | --- |\n| C | D |";
    let d = doc::parse(
        source,
        doc::Format::Markdown,
        doc::ParseOptions { references: true },
        &Links,
    )
    .unwrap()
    .document;
    let wire: Value = serde_json::from_str(d.canonical()).unwrap();
    let mut cases = vec![expected(d.canonical().into())];
    for (path, value) in [
        ("/version", json!(2)),
        ("/root", json!("missing")),
        ("/root", json!("")),
        ("/nodes/0/content/tag", json!("paragraph")),
        ("/nodes/0/id", json!("x")),
        ("/nodes/0/content/value/children", json!([wire["root"]])),
        ("/nodes/0/content/value/children", json!([])),
        ("/nodes/1/content/value/level", json!(0)),
        ("/nodes/1/content/value/level", json!(1.5)),
    ] {
        let mut changed = wire.clone();
        *changed.pointer_mut(path).unwrap() = value;
        cases.push(expected(changed.to_string()));
    }
    let mut reversed = wire.clone();
    reversed["nodes"].as_array_mut().unwrap().reverse();
    cases.push(expected(reversed.to_string()));
    for version in [
        "1.0",
        "1e0",
        "10e-1",
        "1.00000000000000000001",
        "1e9999999999999999999999",
        "-1",
        "0",
        "true",
    ] {
        cases.push(expected(
            d.canonical()
                .replace("\"version\":1", &format!("\"version\":{version}")),
        ));
    }
    cases.push(expected(d.canonical().replacen(
        "\"root\":",
        "\"root\":\"duplicate\",\"root\":",
        1,
    )));
    cases.push(expected(d.canonical().replace("Heading", "\\ud800")));
    cases.push(expected(
        d.canonical()
            .replace("https://example.test/page", "javascript:bad"),
    ));
    for text in [
        "",
        "😀 café\n\t\u{0}",
        "<script>&\"\\",
        &"😀".repeat(100_000),
        &"x".repeat(400_001),
    ] {
        cases.push(expected(
            json!({"version":1,"root":"r","nodes":[
                {"id":"r","content":{"tag":"document","value":{"children":["p"]}}},
                {"id":"p","content":{"tag":"paragraph","value":{"children":["t"]}}},
                {"id":"t","content":{"tag":"text","value":{"text":text,"marks":[]}}}
            ]})
            .to_string(),
        ));
    }
    cases.push(expected(json!({"version":1,"root":"r","nodes":[{"id":"r","content":{"tag":"document","value":{"children":[]}}}]}).to_string()));
    let routines = doc::javascript();
    let cases = serde_json::to_string(&cases).unwrap();
    let artifacts = fixture::compile("<p>Document core</p>", Profile::Uix1).unwrap();
    super::run_browser(
        artifacts,
        &format!(
            r#"
        {routines}
        const codec=createDocumentCodec({{allowsExternal:href=>href==='https://example.test/page',allowsRoute:(name,params)=>name==='record'&&params.size===1&&params.get('id')==='r1'}});
        const cases={cases};
        for(let i=0;i<cases.length;i++){{const row=cases[i];let value,error;
            try{{value=codec.decode(row.raw);}}catch(e){{error=e.message;}}
            expect(row.error?error===row.error:error===undefined&&codec.canonical(value)===codec.canonical(row.value),'document codec '+i+': '+JSON.stringify({{error,value,expected:row.error||row.value}}));
        }}
        let rejected=false;try{{codec.decode('\ud800');}}catch(e){{rejected=e.message==='invalid_input';}}expect(rejected,'non-scalar raw frame');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_markdown_target_matches_rust_sources_locations_and_limits() {
    let mut sources: Vec<String> = vec![
        "",
        "# Heading",
        "````~rust\n```\n````",
        "![alt](a<b)",
        "![alt](a`b) more `text`",
        "[](/denied)",
        "a `x  \ny`",
        "a `x\\\ny`",
        "a `x\ny`",
        "![alt](a<b) **bold**",
        "![alt](a`b) **bold** `text`",
        "a\n\n[](/denied)\n\nb",
        "> [](/denied)",
        "- [](/denied)",
        "| [](/denied) |\n| --- |",
        "[](/denied)\n\n[](/denied)",
        "A **bold** and *soft* ~~deleted~~ `code`.",
        "*outer **inner** outer*",
        "**outer `**` outer**",
        "*outer `*` outer*",
        "~~outer `~~` outer~~",
        "**outer <b title='**'> outer**",
        "<b title='> **x**'>",
        "<b title=\"> **x**\">",
        "<!-- > **x** -->",
        "<![CDATA[ > **x** ]]>",
        "<? > **x** ?>",
        "<b title='> **unclosed**",
        "**outer <b title='> **'> outer**",
        "## 😀 Heading\n\nParagraph\ncontinued\\\nline",
        "> Quote\n>\n> - nested\n> - list",
        "- First\n  continuation\n- Second",
        "17. Seventeen\n18. Eighteen",
        "- [x] Done\n- [ ] Pending",
        "~~~rust\nlet a = `1`;\n~~~",
        "---",
        "| A | B |\n| --- | --- |\n| One | Two |",
        "| A\\|B | C |\n| --- | --- |\n| D\\\\ | E |",
        "[**approved**](https://example.test/page)",
        "[Record](/records/r1)",
        "[`a](b`](https://example.test/page)",
        "[`a[b`](https://example.test/page)",
        "1000000. a\n1000000. b",
        "| `a\\|b` |\n| --- |",
        "| [[ref:a\\|x]] |\n| --- |",
        "| `a\\\\\\|b` |\n| --- |",
        "| [[ref:a&#124;b\\|x&#124;y]] |\n| --- |",
        "&#32;   **x**",
        "&#x1f600; &#42;literal&#42;",
        "\\&#32;",
        "&#9;\n\n&#32;",
        "&#10;",
        "&#13;",
        "&#1114112;",
        "&#55296;",
        "![image](key)",
        "[[ref:r|citation]]",
        r"Literal \*stars\* and \[brackets\] \| bars",
        "``one ` tick``",
        "😀 soft\r\ntext <b>\r> 😀 [x](blocked)\n- 😀 <i>\n\n| 😀 | a\\| <u> |\n| --- | --- |",
        "| **A** | B |\n| --- | --- |\n| C |",
        "a\\\\\nb\n\nc\\\nd\n\ne  \nf",
        "<b title='**x**'>",
        "    **indented**",
        "[^note]: *text*",
        "[[ref:missing **separator**]]",
        "\u{85}\n# x\n\u{feff}",
        ":::document-wire-v1\n{}\n:::",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    sources.extend([
        format!("![]({})", "a".repeat(129)),
        format!("{}text", "> ".repeat(80)),
        "😀 <b> [x](blocked)\n".repeat(80),
        "[".repeat(40_000),
        "![".repeat(40_000),
        "[[ref:".repeat(40_000),
        format!("{}# Report", "\n".repeat(900 * 1024)),
        format!("~~~\n{}\n~~~", "`".repeat(350_000)),
        format!("{}a\nb", "\\".repeat(200_000)),
        format!("| a{}b |\n| --- |", " ".repeat(200_000)),
        format!("| a |\n| a{}b |", ":".repeat(200_000)),
        "x".repeat(doc::MAX_TEXT_BYTES + 1),
        "x".repeat(doc::MAX_SOURCE_BYTES + 1),
    ]);
    let mut cases = Vec::new();
    for source in sources {
        for (format, name) in [
            (doc::Format::Markdown, "markdown"),
            (doc::Format::Plain, "plain"),
        ] {
            let mut row = json!({"source":source,"format":name,"references":true});
            match doc::parse(
                &source,
                format,
                doc::ParseOptions { references: true },
                &Links,
            ) {
                Ok(p) => {
                    row["value"] = json!({"document":{"canonical":p.document.canonical(),"node_count":p.document.node_count(),"accounting_bytes":p.document.accounting_bytes()},"warnings":p.warnings,"omitted_warnings":p.omitted_warnings});
                    for (format, name) in [
                        (doc::Format::Markdown, "markdown"),
                        (doc::Format::Plain, "plain"),
                    ] {
                        row[name] = match doc::export(
                            &p.document,
                            format,
                            doc::ParseOptions { references: true },
                            &Links,
                        ) {
                            Ok(text) => json!({"text":text}),
                            Err(e) => json!({"error":error(e)}),
                        };
                    }
                }
                Err(e) => row["error"] = json!(error(e)),
            }
            cases.push(row);
        }
    }
    let routines = doc::javascript();
    let cases = serde_json::to_string(&cases).unwrap();
    let artifacts = fixture::compile("<p>Document parser</p>", Profile::Uix1).unwrap();
    super::run_browser(
        artifacts,
        &format!(
            r#"
        {routines}
        const processor=createDocumentProcessor({{allowsExternal:href=>href==='https://example.test/page',allowsRoute:(name,p)=>name==='record'&&p.size===1&&p.get('id')==='r1',routeHref:()=>'/records/r1',routeTarget:href=>href==='/records/r1'?{{name:'record',parameters:new Map([['id','r1']])}}:null}});
        const cases={cases};
        for(let i=0;i<cases.length;i++){{const row=cases[i];let value,error;
            try{{value=processor.parse(row.source,row.format,{{references:row.references}});}}catch(e){{error=e.message;}}
            expect(row.error?error===row.error:error===undefined&&processor.canonical(value)===processor.canonical(row.value),'document parser '+i+': '+JSON.stringify({{error,value,expected:row.error||row.value}}));
            if(value)for(const format of ['markdown','plain']){{let text,error;try{{text=exportDocument(processor,value.document.canonical,format,{{references:true}});}}catch(e){{error=e.message;}}
                expect(row[format].error?row[format].error===error:error===undefined&&text===row[format].text,'document export '+i+'/'+format+': '+JSON.stringify({{error,text,expected:row[format]}}));
            }}
        }}
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_markdown_admission_target_rejects_unsupported_shapes() {
    let parse = |s| {
        doc::parse(
            s,
            doc::Format::Markdown,
            doc::ParseOptions { references: true },
            &Links,
        )
        .unwrap()
        .document
    };
    let mut wires = vec![];
    let image = parse("![alt](key)");
    for caption in ["Caption 😀".into(), "\0".repeat(200_000)] {
        let mut wire: Value = serde_json::from_str(image.canonical()).unwrap();
        wire["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["content"]["tag"] == "image")
            .unwrap()["content"]["value"]["caption"] = json!(caption);
        wires.push(wire);
    }
    let table = parse("| A | B |\n| --- | --- |\n| C | D |");
    let mut wire: Value = serde_json::from_str(table.canonical()).unwrap();
    let nodes = wire["nodes"].as_array_mut().unwrap();
    let cell = nodes
        .iter_mut()
        .find(|n| n["content"]["tag"] == "table_cell")
        .unwrap();
    cell["content"]["value"]["header"] = json!(false);
    cell["content"]["value"]["children"]
        .as_array_mut()
        .unwrap()
        .push(json!("extra"));
    nodes.push(json!({"id":"extra","content":{"tag":"paragraph","value":{"children":[]}}}));
    wires.push(wire);
    let links = parse("[**link**](https://example.test/page) [[ref:r|citation]]");
    let mut wire: Value = serde_json::from_str(links.canonical()).unwrap();
    let mark = wire["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| {
            n["content"]["value"]["marks"]
                .as_array()
                .is_some_and(|a| a.iter().any(|m| m["tag"] == "link"))
        })
        .unwrap()["content"]["value"]["marks"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|m| m["tag"] == "link")
        .unwrap();
    mark["value"] =
        json!({"tag":"Route","value":{"name":"record","parameters":[{"name":"id","value":"r1"}]}});
    wires.push(wire);
    let large = doc::parse(
        &"word\n".repeat(2500),
        doc::Format::Plain,
        doc::ParseOptions::default(),
        &Links,
    )
    .unwrap()
    .document;
    wires.push(serde_json::from_str(large.canonical()).unwrap());
    let mut cases = vec![];
    for wire in wires {
        for references in [false, true] {
            for (format, name) in [
                (doc::Format::Markdown, "markdown"),
                (doc::Format::Plain, "plain"),
            ] {
                let raw = wire.to_string();
                let mut row = json!({"raw":raw,"format":name,"references":references});
                match doc::decode(&raw, &Links).and_then(|document| {
                    doc::export(&document, format, doc::ParseOptions { references }, &Links)
                }) {
                    Ok(text) => {
                        row["text"] = json!(text);
                        let imported =
                            doc::parse(&text, format, doc::ParseOptions { references }, &Links)
                                .unwrap();
                        row["imported"] = json!(imported.document.canonical());
                    }
                    Err(e) => row["error"] = json!(error(e)),
                }
                cases.push(row);
            }
        }
    }
    let routines = doc::javascript();
    let cases = serde_json::to_string(&cases).unwrap();
    let linked = serde_json::to_string(links.canonical()).unwrap();
    super::run_browser(
        fixture::compile("<p>Lossless export</p>", Profile::Uix1).unwrap(),
        &format!(
            r#"
        {routines}
        const processor=createDocumentProcessor({{allowsExternal:href=>href==='https://example.test/page',allowsRoute:(name,params)=>name==='record'&&params.size===1&&params.get('id')==='r1',routeHref:()=>'/records/r1',routeTarget:href=>href==='/records/r1'?{{name:'record',parameters:new Map([['id','r1']])}}:null}});
        for(const [i,row]of {cases}.entries()){{let text,error;try{{text=exportDocument(processor,row.raw,row.format,{{references:row.references}});}}catch(e){{error=e.message;}}
            expect(row.error?error===row.error:error===undefined&&text===row.text,'lossless export '+i+': '+JSON.stringify({{error,expectedError:row.error,length:text?.length}}));
            if(text!==undefined)expect(processor.parse(text,row.format,{{references:row.references}}).document.canonical===row.imported,'lossless import '+i);
        }}
        const denied=createDocumentProcessor({{allowsExternal:()=>false,allowsRoute:()=>false}});let error;
        try{{exportDocument(denied,{linked},'plain');}}catch(e){{error=e.message;}}expect(error==='link_rejected','destination admission is rechecked even for plain export');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_admitted_inline_marks_and_large_code_match_rust() {
    let mut inputs = vec![];
    for text in [
        "hello", " ", "  x  ", "*", "`", "``", "a\\", " a ", "a|b", "<x>", "😀", "&#32;",
    ] {
        for mask in 0..32 {
            let marks:Vec<_>=["strong","emphasis","strike","code","link"].into_iter().enumerate().filter(|(bit,_)|mask&(1<<bit)!=0).map(|(_,tag)|json!({"tag":tag,"value":if tag=="link"{json!({"tag":"External","value":{"href":"https://example.test/page"}})}else{Value::Null}})).collect();
            inputs.push((text.to_owned(), marks));
        }
    }
    inputs.push((
        "`".repeat(doc::MAX_TEXT_BYTES),
        vec![json!({"tag":"code","value":null})],
    ));
    let mut cases = vec![];
    for (text, marks) in inputs {
        let raw = json!({"version":1,"root":"r","nodes":[
            {"id":"r","content":{"tag":"document","value":{"children":["p"]}}},
            {"id":"p","content":{"tag":"paragraph","value":{"children":["t"]}}},
            {"id":"t","content":{"tag":"text","value":{"text":text,"marks":marks}}}
        ]})
        .to_string();
        let d = doc::decode(&raw, &Links).unwrap();
        let markdown = doc::export(
            &d,
            doc::Format::Markdown,
            doc::ParseOptions { references: true },
            &Links,
        )
        .unwrap();
        cases.push(json!({"raw":raw,"canonical":d.canonical(),"markdown":markdown,"accounting":d.accounting_bytes()}));
    }
    let routines = doc::javascript();
    let cases = serde_json::to_string(&cases).unwrap();
    super::run_browser(
        fixture::compile("<p>Markdown mark combinations</p>", Profile::Uix1).unwrap(),
        &format!(
            r#"
      {routines}
      const processor=createDocumentProcessor({{allowsExternal:href=>href==='https://example.test/page',allowsRoute:()=>false}});
      for(const [i,row]of {cases}.entries()){{const value=processor.decode(row.raw),markdown=exportDocument(processor,row.raw,'markdown',{{references:true}});
        expect(value.canonical===row.canonical&&value.accounting_bytes===row.accounting,'admission '+i);
        expect(markdown===row.markdown,'Markdown bytes '+i);
        expect(documentSemantic(processor,processor.parse(markdown,'markdown',{{references:true}}).document.canonical)===documentSemantic(processor,row.canonical),'semantic round trip '+i);
      }}
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_documents_export_utf8_work_is_linear_for_large_prefix_many_blocks() {
    let source = format!("{}\n{}", "a".repeat(300_000), "x\n".repeat(4000));
    let d = doc::parse(
        &source,
        doc::Format::Plain,
        doc::ParseOptions::default(),
        &Links,
    )
    .unwrap()
    .document;
    assert_eq!(d.node_count(), 8003);
    let markdown = doc::export(
        &d,
        doc::Format::Markdown,
        doc::ParseOptions::default(),
        &Links,
    )
    .unwrap();
    let raw = serde_json::to_string(d.canonical()).unwrap();
    let expected = serde_json::to_string(&markdown).unwrap();
    let routines = doc::javascript();
    super::run_browser(
        fixture::compile("<p>Bounded export work</p>", Profile::Uix1).unwrap(),
        &format!(
            r#"
      {routines}
      const raw={raw},expected={expected},processor=createDocumentProcessor({{allowsExternal:()=>false,allowsRoute:()=>false}});
      const saved=globalThis.TextEncoder;let encoded=0;
      globalThis.TextEncoder=class extends saved{{encode(s=''){{encoded+=s.length;return super.encode(s);}}}};
      try{{const text=exportDocument(processor,raw,'markdown');expect(text===expected,'large-prefix export content');}}
      finally{{globalThis.TextEncoder=saved;}}
      // Count actual encoder input, rather than imposing a machine-dependent
      // timing threshold. Re-encoding every growing prefix exceeds this by >10x.
      expect(encoded>0&&encoded<100*raw.length,'bounded encoder work: '+encoded+' for '+raw.length);
    "#
        ),
    );
}
