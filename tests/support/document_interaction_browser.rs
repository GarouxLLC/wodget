use wodget::{
    check,
    values::documents as doc,
    web::{self, profile::Profile},
};

fn output() -> wodget::artifacts::Artifacts {
    output_source(include_str!("../../examples/document-interaction.wodget"))
}
fn output_source(source: &str) -> wodget::artifacts::Artifacts {
    let files = [
        ("examples/document-interaction.wodget".into(), source.into()),
        (
            "libraries/ui/anchored-popover.wodget".into(),
            include_str!("../../libraries/ui/anchored-popover.wodget").into(),
        ),
    ]
    .into_iter()
    .collect();
    let linked = wodget::modules::link("examples/document-interaction.wodget", &files).unwrap();
    let p = &linked.program;
    let policy = serde_json::from_str(include_str!(
        "../../examples/document-interaction-policy.json"
    ))
    .unwrap();
    let mut out = web::emit(&check::check_profile(p, &policy, Profile::Uix1).unwrap());
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    *js=js.replacen(marker,&format!("globalThis.readerTest={{outline:(a,d)=>apiFor(a).contentOutline(d),rangeValid:(a,d,r,x)=>apiFor(a).contentRangeValid(d,r,x),actors,dispatch,render,hostAdapters,contentImport,contentRelease,contentState,contentKey,documentInteractionPlan,processor:createDocumentProcessor,store:()=>contentStore}};\n{marker}"),1);
    out
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_interaction_selection_highlights_outline_and_revision() {
    let expected = doc::parse(
        "# Heading\n\nEmoji 😀 and **marked** text.\n\n- One\n- Two\n",
        doc::Format::Markdown,
        doc::ParseOptions::default(),
        &doc::NoLinks,
    )
    .unwrap()
    .document;
    super::run_browser(
        output(),
        &format!(
            r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){{for(let i=0;i<250;i++){{if(f())return;await pause();}}throw Error(m);}}
 await until(()=>q('.doc-root h1'),'initial document');
 const markdown='# Heading\n\nEmoji 😀 and **marked** text.\n\n- One\n- Two\n';
 const processor=readerTest.processor({{allowsRoute:()=>false,allowsExternal:()=>false}});
 const expected={expected};expect(processor.parse(markdown,'markdown',{{references:false}}).document.canonical===expected,'Rust and JavaScript node identity parity');
 expect(processor.parse(markdown,'markdown',{{references:false}}).document.canonical===expected,'repeat parser identities');
 q('.source').value=markdown;q('.source').dispatchEvent(new Event('input',{{bubbles:true}}));q('.parse').click();
 await until(()=>q('.doc-root h1')?.textContent==='Heading','parsed revision');
 expect(q('.outline button').textContent==='Heading','pure outline in application');
 const actor=readerTest.actors.get('main'),root=q('.doc-root'),paragraph=root.querySelector('p'),walker=document.createTreeWalker(paragraph,NodeFilter.SHOW_TEXT),text=walker.nextNode();
 const selection=document.getSelection();selection.setBaseAndExtent(text,6,text,8);paragraph.dispatchEvent(new PointerEvent('pointerup',{{bubbles:true}}));
 await until(()=>q('.selected-text').textContent==='😀','scalar selection');
 const range=actor.config.state.selected.value;expect(range.start.offset===6&&range.end.offset===7,'Unicode scalar offsets');
 q('.highlight-selection').click();await until(()=>root.querySelector('.highlight'),'decoration applied');
 expect(q('.doc-root')===root&&q('.doc-root p')===paragraph,'annotation-only update retains document DOM');
 expect(selection.toString()==='😀','owned selection restored after segment update');
 const highlight=root.querySelector('.highlight');highlight.dispatchEvent(new KeyboardEvent('keydown',{{key:'Enter',bubbles:true}}));
 await until(()=>q('.reader-status').textContent.startsWith('Activated decoration'),'keyboard decoration activation');
 q('.scroll-selection').click();await pause();expect(q('.doc-root')===root,'scroll command retains DOM');
 q('.remove-highlights').click();await until(()=>!root.querySelector('.highlight'),'remove decoration');expect(selection.toString()==='😀','selection remains after removing decoration');
 selection.removeAllRanges();paragraph.dispatchEvent(new KeyboardEvent('keyup',{{key:'Escape',bubbles:true}}));await until(()=>q('.selected-text').textContent==='','selection cleared');
 q('.source').value='# Second\n\n'+('x'.repeat(5000));q('.source').dispatchEvent(new Event('input',{{bubbles:true}}));q('.parse').click();await until(()=>q('.doc-root h1')?.textContent==='Second','second revision');
 const long=q('.doc-root p span').firstChild;selection.setBaseAndExtent(long,0,long,5000);long.parentElement.dispatchEvent(new PointerEvent('pointerup',{{bubbles:true}}));await until(()=>q('.selected-text').textContent==='Selection is longer than the text preview limit','long selection remains actionable without truncated text');
 expect(actor.config.state.selected.value.revision!==range.revision,'new revision bound into selection');
 q('.clear').click();await until(()=>!q('.doc-root'),'reader disposal');expect(readerTest.store().usage(actor.contentActor).bytes===0,'reader and state release owned content');
 "#,
            expected = serde_json::to_string(expected.canonical()).unwrap()
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_interaction_limits_atomicity_and_large_update_timing() {
    let root = super::run_browser_observed(
        output(),
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.doc-root'),'ready');const actor=readerTest.actors.get('main'),holder={},surface=document.createElement('div');q('[data-compartment="main"]').append(surface);
 const raw={version:1,root:'r',nodes:[{id:'r',content:{tag:'document',value:{children:[]}}}]};for(let i=0;i<400;i++){raw.nodes[0].content.value.children.push('p'+i);raw.nodes.push({id:'p'+i,content:{tag:'paragraph',value:{children:['t'+i]}}},{id:'t'+i,content:{tag:'text',value:{text:'x'.repeat(1000),marks:[]}}});}
 const documentValue=readerTest.contentImport(actor,holder,'document',JSON.stringify(raw)),style={root:'performance-document',paragraph:'performance-paragraph',heading:'',list:'',table:'',cell:'',code:'',image:'',reference:'',selection:''};
 let input={document:documentValue,images:[],references:[],style,interactive:true,revision:'large',decorations:[],scroll:null};const delivered=[];const host=readerTest.hostAdapters.document_reader_v2.create(surface,e=>{delivered.push(e);return true;},{actor,readCurrent:()=>input});
 const start=performance.now();host.update(input);host.activate();const initial=performance.now()-start;await pause();const root=surface.firstChild,first=root.firstChild;
 const decoration=(key,start,end)=>({key,class:'highlight',range:{revision:'large',start:{node:'t0',offset:start},end:{node:'t0',offset:end}}});
 const samples=[];for(let round=0;round<5;round++){input={...input,decorations:Array.from({length:1000},(_,i)=>({key:'d'+i,class:'highlight',range:{revision:'large',start:{node:'t'+(i%400),offset:round},end:{node:'t'+(i%400),offset:100+round}}}))};const before=performance.now();host.update(input);samples.push(performance.now()-before);expect(surface.firstChild===root&&root.firstChild===first,'400 KB DOM retained during 1000 decoration updates');}
 const single=[];for(let round=0;round<5;round++){const decorations=input.decorations.slice();decorations[0]={...decorations[0],range:{...decorations[0].range,end:{...decorations[0].range.end,offset:110+round}}};input={...input,decorations};const before=performance.now();host.update(input);single.push(performance.now()-before);}
 const reject=value=>{let failed=false;try{host.update(value);}catch(e){failed=e.code==='VALUE_REJECTED';}expect(failed,'invalid range rejected');expect(surface.firstChild===root&&root.firstChild===first,'failure preserves previous DOM');};
 reject({...input,decorations:[{key:'gap',class:'highlight',range:{revision:'large',start:{node:'t0',offset:1000},end:{node:'t1',offset:0}}}]});reject({...input,decorations:[decoration('x',0,1001)]});reject({...input,decorations:[decoration('x',10,1)]});reject({...input,decorations:[decoration('x',0,1),decoration('x',1,2)]});reject({...input,decorations:[{...decoration('x',0,1),class:'lab-host'}]});reject({...input,decorations:[{...decoration('x',0,1),range:{...decoration('x',0,1).range,revision:'stale'}}]});reject({...input,decorations:Array.from({length:1001},(_,i)=>decoration(String(i),0,1))});
 const other=readerTest.contentImport(actor,holder,'document',JSON.stringify({version:1,root:'other',nodes:[{id:'other',content:{tag:'document',value:{children:[]}}}]}));reject({...input,document:other});
 input={...input,decorations:[decoration('first',0,10),decoration('second',5,15)]};host.update(input);const overlaps=[...surface.querySelectorAll('.highlight')];expect(overlaps.length===3,'overlap splits deterministic intervals');overlaps[1].click();await pause();expect(delivered.some(e=>e.tag==='DecorationActivated'&&e.value.key==='first'),'first declared overlap wins activation');
 document.body.dataset.readerTiming=JSON.stringify({bytes:400000,decorations:1000,initial_dom_ms:initial,all_decorations_ms:samples,single_decoration_ms:single});host.dispose();readerTest.contentRelease(actor,holder);surface.remove();
 "#,
    );
    let html = std::fs::read_to_string(root.join("result.html")).unwrap();
    let timing = html
        .split("data-reader-timing=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    println!(
        "DOCUMENT_INTERACTION_TIMING {}",
        timing.replace("&quot;", "\"")
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_interaction_hidden_readiness_revision_and_precommit_guard() {
    let source=include_str!("../../examples/document-interaction.wodget").replace("\r\n","\n")
 .replace("state revision:","state hidden:bool=true;state modal:bool=false;state ready_count:number=0;state ready_revision:text=\"\";action hide(){set hidden=true;}action reveal(){set hidden=false;}action advance(){set modal=true;set revision=revision+1;}action close_modal(){set modal=false;}action conflict(){set current=copied;}state revision:")
 .replace("Ready(info) => {","Ready(info) => {set ready_count=ready_count+1;set ready_revision=info.revision;")
 .replace("{#each snapshots as snapshot key \"current\"}","<dialog open={modal} aria-label=\"Notice\"><button class=\"close-modal\" on:click={close_modal()}>Close</button></dialog><button class=\"advance\" on:click={advance()}>Next revision</button><button class=\"reveal\" on:click={reveal()}>Reveal</button><button class=\"conflict\" on:click={conflict()}>Conflict</button><p class=\"ready-count\">{ready_count}</p><p class=\"ready-revision\">{ready_revision}</p><div hidden={hidden}>{#each snapshots as snapshot key \"current\"}")
 .replace("</host>\n        {/each}", "</host>\n        {/each}</div>");
    super::run_browser(
        output_source(&source),
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.doc-root'),'hidden reader mounted');await pause();expect(q('.ready-count').textContent==='0','hidden readiness waits');q('.reveal').click();await until(()=>q('.ready-count').textContent==='1','ready after reveal');
 const root=q('.doc-root'),text=root.querySelector('h1 span').firstChild;document.getSelection().setBaseAndExtent(text,0,text,4);text.parentElement.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await until(()=>q('.selected-text').textContent!=='','selected');
 const a=readerTest.actors.get('main');await readerTest.dispatch(a,'hide',[]);await pause();
 expect(document.getSelection().isCollapsed,'hidden reader retires native selection');
 await readerTest.dispatch(a,'reveal',[]);await until(()=>q('.selected-text').textContent==='','same-revision reveal clears stale selection');
 document.getSelection().setBaseAndExtent(text,0,text,4);text.parentElement.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await until(()=>q('.selected-text').textContent!=='','select again');
 q('.advance').click();await until(()=>q('dialog').open,'modal opened');await pause();expect(q('.ready-count').textContent==='1','modal defers revision lifecycle');expect(q('.doc-root')===root,'revision-only change does not rebuild document');expect(document.getSelection().isCollapsed,'revision retires native selection');q('.close-modal').click();await until(()=>q('.ready-count').textContent==='2','new revision Ready after modal');await until(()=>q('.selected-text').textContent==='','new revision cleared event');expect(q('.ready-revision').textContent==='2','Ready carries actual new revision');
 q('.capture').click();await pause();q('.source').value='# Changed\n\nReplacement';q('.source').dispatchEvent(new Event('input',{bubbles:true}));q('.parse').click();await until(()=>q('.doc-root h1')?.textContent==='Changed','replacement document');const retained=q('.doc-root');q('.conflict').click();await until(()=>q('[data-runtime-error]'),'conflicting revision rejects');expect(q('[data-runtime-error]').dataset.runtimeError==='VALUE_REJECTED','structured render refusal');expect(q('.doc-root')===retained,'precommit failure retains existing DOM');const actor=readerTest.actors.get('main');readerTest.render(actor);readerTest.render(actor);await pause();expect(q('.doc-root')===retained&&q('.doc-root h1').textContent==='Changed','retry cannot remount and accept conflicting revision');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_interaction_atomic_positions_and_paragraph_boundaries() {
    let markdown = "# References\n\n[[ref:record|Record label]] after.\n\nSecond paragraph.\n";
    let document = doc::parse(
        markdown,
        doc::Format::Markdown,
        doc::ParseOptions { references: true },
        &doc::NoLinks,
    )
    .unwrap()
    .document;
    let raw: serde_json::Value = serde_json::from_str(document.canonical()).unwrap();
    let reference = raw["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["content"]["tag"] == "reference")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let mut out = output();
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    *js=js.replacen(marker,&format!("const originalReaderFetch=globalThis.fetch;globalThis.fetch=(url,options)=>String(url).endsWith('/demo-api/document_load')?Promise.resolve(new Response(JSON.stringify({{document:{raw},source:{source}}}),{{headers:{{'content-type':'application/json'}}}})):originalReaderFetch(url,options);\n{marker}",raw=document.canonical(),source=serde_json::to_string(markdown).unwrap()),1);
    super::run_browser(
        out,
        &format!(
            r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){{for(let i=0;i<250;i++){{if(f())return;await pause();}}throw Error(m);}}
 await until(()=>q('.doc-reference'),'reference document');const actor=readerTest.actors.get('main'),reference=q('.doc-reference'),selection=document.getSelection();selection.setBaseAndExtent(reference.firstChild,0,reference.firstChild,reference.textContent.length);reference.dispatchEvent(new PointerEvent('pointerup',{{bubbles:true}}));await until(()=>actor.config.state.selected.value!==null,'reference selected');let range=actor.config.state.selected.value;expect(range.start.node==={reference}&&range.end.node==={reference}&&range.start.offset===0&&range.end.offset===1,'reference is a semantic atomic unit');q('.highlight-selection').click();await until(()=>reference.classList.contains('highlight'),'atomic decoration applied');reference.dispatchEvent(new KeyboardEvent('keydown',{{key:'Enter',bubbles:true}}));await until(()=>q('.reader-status').textContent.startsWith('Activated decoration'),'atomic decoration keyboard activation');
 q('.remove-highlights').click();await until(()=>!reference.classList.contains('highlight'),'atomic decoration removed');expect(!reference.hasAttribute('tabindex')&&!reference.hasAttribute('role'),'atomic semantics restored');
 const paragraphs=q('.doc-root').querySelectorAll('p'),one=paragraphs[0].lastChild.firstChild,two=paragraphs[1].firstChild.firstChild;selection.setBaseAndExtent(one,one.length,two,0);paragraphs[1].dispatchEvent(new PointerEvent('pointerup',{{bubbles:true}}));await until(()=>actor.config.state.selected.value?.start.node!=={reference},'paragraph boundary selected');range=actor.config.state.selected.value;expect(range.start.node!==range.end.node,'equal text offsets in different paragraphs are not collapsed');
  selection.setBaseAndExtent(reference.firstChild,1,reference.firstChild,2);reference.dispatchEvent(new PointerEvent('pointerup',{{bubbles:true}}));await until(()=>q('.reader-status').textContent==='unsupported_position','partial atomic selection explicitly rejected');expect(actor.config.state.selected.value===null,'application handles explicit rejection');
 for(const prefix of [true,false]){{selection.setBaseAndExtent(reference.firstChild,0,reference.firstChild,reference.textContent.length);reference.dispatchEvent(new PointerEvent('pointerup',{{bubbles:true}}));await until(()=>actor.config.state.selected.value?.start.node==={reference},'same valid selection republishes after rejection');if(prefix)selection.setBaseAndExtent(reference.firstChild,0,reference.firstChild,1);else selection.setBaseAndExtent(reference.firstChild,2,one,2);reference.dispatchEvent(new PointerEvent('pointerup',{{bubbles:true}}));await until(()=>actor.config.state.selected.value===null,'prefix and mixed partial-atom ranges explicitly reject');}}
 "#,
            reference = serde_json::to_string(reference).unwrap()
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_interaction_scroll_command_identity_and_last_success() {
    super::run_browser(
        output(),
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.doc-root'),'reader ready');const actor=readerTest.actors.get('main'),value=actor.config.state.current.value,snapshot=readerTest.store().read(readerTest.contentState(actor),value),node=JSON.parse(snapshot.canonical).root;
 const surface=document.createElement('div');surface.style.height='100px';surface.style.overflow='auto';q('[data-compartment="main"]').append(surface);
 const style={root:'command-document',paragraph:'',heading:'',list:'',table:'',cell:'',code:'',image:'',reference:'',selection:''};
 let input={document:value,images:[],references:[],style,interactive:true,revision:'r',decorations:[],scroll:null},calls=0;const native=surface.scrollTo.bind(surface);surface.scrollTo=options=>{calls++;native(options);};
 const host=readerTest.hostAdapters.document_reader_v2.create(surface,(_event,receipt)=>{receipt?.admitted?.();return true;},{actor,readCurrent:()=>input});host.update(input);host.activate();await pause();
 const command=async(revision,request)=>{input={...input,revision,scroll:request===null?null:{revision,node,request}};host.update(input);await pause();};
 await command('r','A');expect(calls===1,'A applies');await command('r','A');expect(calls===1,'consecutive A is suppressed');await command('r','B');expect(calls===2,'B applies');await command('r','A');expect(calls===3,'A after B intentionally reapplies');await command('r',null);await command('r','A');expect(calls===3,'null does not erase last success');
 await command('a\u0000b','c');expect(calls===4,'first NUL-bearing command applies');await command('a','b\u0000c');expect(calls===5,'different pair cannot collide through NUL separator');await command('a','b\u0000c');expect(calls===5,'exact NUL-bearing pair duplicate suppresses');
 host.dispose();surface.remove();
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_interaction_semantic_quotes_tasks_and_decoration_focus() {
    super::run_browser(
        output(),
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.doc-root'),'ready');
 const actor=readerTest.actors.get('main'),holder={},surface=document.createElement('div');q('[data-compartment="main"]').append(surface);
 const raw={version:1,root:'r',nodes:[
 {id:'r',content:{tag:'document',value:{children:['tasks','p2','rule']}}},
 {id:'tasks',content:{tag:'task_list',value:{children:['task']}}},
 {id:'task',content:{tag:'task_item',value:{checked:true,children:['p']}}},
 {id:'p',content:{tag:'paragraph',value:{children:['t','br','t2']}}},
 {id:'t',content:{tag:'text',value:{text:'Task One',marks:[]}}},
 {id:'br',content:{tag:'hard_break',value:null}},
 {id:'t2',content:{tag:'text',value:{text:'continued',marks:[]}}},
 {id:'p2',content:{tag:'paragraph',value:{children:['im','ref']}}},
 {id:'im',content:{tag:'image',value:{resource_key:'picture',alt:'',caption:null}}},
 {id:'ref',content:{tag:'reference',value:{reference_key:'target',label:'Document label'}}},
 {id:'rule',content:{tag:'horizontal_rule',value:null}}]};
 const doc=readerTest.contentImport(actor,holder,'document',JSON.stringify(raw));
 const style={root:'semantic-document',paragraph:'semantic-paragraph',heading:'',list:'',table:'',cell:'',code:'',image:'semantic-image',reference:'semantic-reference',selection:''};
 let input={document:doc,revision:'v1',images:[],references:[{key:'target',label:'HOST RESOLUTION',enabled:false}],style,interactive:true,decorations:[],scroll:null};
 const events=[],host=readerTest.hostAdapters.document_reader_v2.create(surface,(event,receipt)=>{events.push(event);receipt?.admitted?.();return true;},{actor,readCurrent:()=>input});
 host.update(input);host.activate();await pause();
 const select=async(a,ao,b,bo)=>{document.getSelection().removeAllRanges();surface.dispatchEvent(new KeyboardEvent('keyup',{bubbles:true}));await pause();events.length=0;document.getSelection().setBaseAndExtent(a,ao,b,bo);surface.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await pause();return events.findLast(e=>e.tag==='SelectionChanged');};
 const taskText=surface.querySelector('p span').firstChild,marker=surface.querySelector('li > span').firstChild;
 let event=await select(marker,0,taskText,taskText.length);expect(event?.value.text==='Task One','task marker maps to semantic start without generated checkbox text');
 event=await select(taskText,taskText.length,marker,1);expect(event?.value.range.start.offset===0&&event.value.text==='Task One','backward marker selection maps deterministically');
 const reference=surface.querySelector('.semantic-reference'),image=surface.querySelector('.semantic-image');
 event=await select(image.firstChild,0,reference.firstChild,reference.textContent.length);expect(event?.value.text==='Document label','quote excludes image fallback and resolved reference text');
 const sheet=document.createElement('style');sheet.textContent='.secret-format .semantic-paragraph{text-transform:uppercase;white-space:normal;}';document.head.append(sheet);
 document.getSelection().removeAllRanges();surface.dispatchEvent(new KeyboardEvent('keyup',{bubbles:true}));await pause();
 surface.className='secret-format';event=await select(taskText,0,taskText,taskText.length);expect(event?.value.text==='Task One','secret CSS does not change semantic quote');
 const range={revision:'v1',start:{node:'t',offset:0},end:{node:'t2',offset:9}};
 expect(readerTest.rangeValid(actor,doc,'v1',range),'pure range check accepts renderable range');
 for(const invalid of [{...range,revision:'old'},{...range,end:{node:'t',offset:50}},{...range,start:{node:'missing',offset:0}},{...range,start:range.end,end:range.start}]){
  expect(!readerTest.rangeValid(actor,doc,'v1',invalid),'pure range check rejects stale or invalid range');
  let rejected=false;try{host.prepare({...input,decorations:[{key:'x',class:'mark',range:invalid}]});}catch(e){rejected=e.code==='VALUE_REJECTED';}expect(rejected,'host and pure checker agree');
 }
 input={...input,decorations:[{key:'one',class:'mark-a',range:{...range,end:{node:'rule',offset:1}}}]};host.update(input);
 expect(surface.querySelectorAll('[role="button"][tabindex="0"]').length===1,'one tab stop per logical annotation across text and atoms');
 expect(!surface.querySelector('br').hasAttribute('tabindex')&&!surface.querySelector('hr').hasAttribute('tabindex'),'breaks and rules are never tab stops');
 const focused=surface.querySelector('[role="button"][tabindex="0"]');focused.focus();expect(document.activeElement===focused,'decoration focused');
 input={...input,decorations:[{...input.decorations[0],class:'mark-b'}]};host.update(input);
 expect(document.activeElement===focused&&focused.className==='mark-b','restyling preserves focused DOM node');
 focused.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true}));await pause();expect(events.some(e=>e.tag==='DecorationActivated'&&e.value.key==='one'),'logical representative activates annotation');
 input={...input,interactive:false};host.update(input);const passive=surface.querySelector('p > span').firstElementChild;
 input={...input,decorations:[{...input.decorations[0],class:'passive-paint'}]};host.update(input);
 expect(passive.className==='passive-paint'&&!passive.hasAttribute('tabindex'),'passive decoration restyles in place');
 input={...input,interactive:true};host.update(input);
 const owner=surface.querySelector('p > span'),anchor=document.createElement('a');owner.replaceWith(anchor);anchor.append(owner);
 input={...input,decorations:[{...input.decorations[0],range:{...range,start:{node:'t',offset:1}}}]};host.update(input);const linked=owner.querySelector('span');
 input={...input,decorations:[{...input.decorations[0],class:'link-paint'}]};host.update(input);
 expect(linked.className==='link-paint'&&!linked.hasAttribute('tabindex'),'nested link decoration paints without introducing a nested control');
 host.dispose();readerTest.contentRelease(actor,holder);surface.remove();sheet.remove();
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_interaction_range_predicate_ownership_and_outline_limits() {
    super::run_browser(
        output(),
        r#"
 const pause=()=>new Promise(r=>setTimeout(r,20));for(let i=0;i<250&&!document.querySelector('.doc-root');i++)await pause();
 const a=readerTest.actors.get('main'),holder={};
 const raw=(count,size)=>({version:1,root:'r',nodes:[{id:'r',content:{tag:'document',value:{children:Array.from({length:count},(_,i)=>'h'+i)}}},...Array.from({length:count},(_,i)=>[{id:'h'+i,content:{tag:'heading',value:{level:1,children:['t'+i]}}},{id:'t'+i,content:{tag:'text',value:{text:'x'.repeat(size),marks:[]}}}]).flat()]});
 const load=(count,size)=>readerTest.contentImport(a,holder,'document',JSON.stringify(raw(count,size)));
 const fail=(fn,code,label)=>{let got;try{fn();}catch(e){got=e.code;}expect(got===code,label+': '+got);};
 const thousand=load(1000,1);expect(readerTest.outline(a,thousand).length===1000,'exact heading limit');
 const tooMany=load(1001,1);fail(()=>readerTest.outline(a,tooMany),'VALUE_REJECTED','heading count overflow');
 const exact=load(1,4096);expect(readerTest.outline(a,exact)[0].text.length===4096,'exact heading byte limit');
 const tooLong=load(1,4097);fail(()=>readerTest.outline(a,tooLong),'VALUE_REJECTED','heading text overflow');
 const d=load(2,8),range=(start,end,revision='r')=>({revision,start,end}),point=(node,offset)=>({node,offset});
 const cases=[
  [range(point('t0',0),point('t0',8)),true],
  [range(point('t0',0),point('t1',8)),true],
  [range(point('t0',0),point('t0',0)),false],
  [range(point('t0',8),point('t1',0)),false],
  [range(point('t0',8),point('t0',0)),false],
  [range(point('t0',0),point('t0',9)),false],
  [range(point('missing',0),point('t0',1)),false],
  [range(point('t0',0),point('t0',1),'old'),false],
  [range(point('t0',0.5),point('t0',1)),false]
 ];
 const style={root:'',paragraph:'',heading:'',list:'',table:'',cell:'',code:'',image:'',reference:'',selection:''};
 for(const [r,want]of cases){expect(readerTest.rangeValid(a,d,'r',r)===want,'range predicate');let accepted=true;try{readerTest.documentInteractionPlan(a,{document:d,revision:'r',interactive:true,images:[],references:[],style,scroll:null,decorations:[{key:'one',class:'',range:r}]});}catch(e){expect(e.code==='VALUE_REJECTED','range admission category');accepted=false;}expect(accepted===want,'predicate and reader agree');}
 const r=cases[0][0];
 fail(()=>readerTest.rangeValid({...a,contentRetired:true},d,'r',r),'DOCUMENT_OWNER','retired actor');
 fail(()=>readerTest.rangeValid({...a,contentActor:undefined},d,'r',r),'DOCUMENT_OWNER','foreign actor');
 readerTest.contentRelease(a,holder);
 fail(()=>readerTest.rangeValid(a,d,'r',r),'DOCUMENT_OWNER','retired handle');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_interaction_pending_clear_survives_revision_change() {
    super::run_browser(
        output(),
        r#"
 const pause=()=>new Promise(r=>setTimeout(r,20));for(let i=0;i<250&&!document.querySelector('.doc-root');i++)await pause();
 const a=readerTest.actors.get('main'),holder={},surface=document.createElement('div');a.root.append(surface);
 const raw={version:1,root:'r',nodes:[{id:'r',content:{tag:'document',value:{children:['p']}}},{id:'p',content:{tag:'paragraph',value:{children:['t']}}},{id:'t',content:{tag:'text',value:{text:'select this text',marks:[]}}}]};
 const documentValue=readerTest.contentImport(a,holder,'document',JSON.stringify(raw)),style={root:'clear-test',paragraph:'',heading:'',list:'',table:'',cell:'',code:'',image:'',reference:'',selection:''};
 let input={document:documentValue,revision:'r1',interactive:true,images:[],references:[],style,decorations:[],scroll:null},acceptClear=false;
 const delivered=[],host=readerTest.hostAdapters.document_reader_v2.create(surface,(event,receipt)=>{if(event.tag==='SelectionCleared'&&!acceptClear)return false;receipt?.admitted?.();delivered.push(event);return true;},{actor:a,readCurrent:()=>input});
 host.update(input);host.activate();await pause();
 const text=surface.querySelector('span').firstChild;document.getSelection().setBaseAndExtent(text,0,text,6);surface.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await pause();expect(delivered.some(e=>e.tag==='SelectionChanged'),'observed selection');
 surface.hidden=true;host.retry();expect(document.getSelection().isCollapsed,'hide retires native selection');
 surface.hidden=false;host.retry();await pause();expect(!delivered.some(e=>e.tag==='SelectionCleared'),'clear admission held');
  input={...input,revision:'r2'};host.update(input);await pause();
 document.getSelection().setBaseAndExtent(text,7,text,11);surface.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await pause();
 const changes=delivered.filter(e=>e.tag==='SelectionChanged').length;acceptClear=true;host.retry();await pause();
 expect(delivered.filter(e=>e.tag==='SelectionChanged').length===changes+1&&delivered.at(-1).tag==='SelectionChanged'&&delivered.at(-1).value.text==='this','new visible selection delivered after held clear settles');
 expect(delivered.filter(e=>e.tag==='SelectionCleared').length===1&&delivered.find(e=>e.tag==='SelectionCleared').value.revision==='r2','clear obligation survives replaced lifecycle');
 host.retry();await pause();expect(delivered.filter(e=>e.tag==='SelectionCleared').length===1,'clear acknowledged once');
 host.dispose();readerTest.contentRelease(a,holder);surface.remove();
 "#,
    );
}
