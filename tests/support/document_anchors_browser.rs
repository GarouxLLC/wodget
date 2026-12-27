use wodget::{
    check, parser,
    web::{self, profile::Profile},
};

fn output(source: &str, policy: &str) -> wodget::artifacts::Artifacts {
    let p = parser::parse(source).unwrap();
    let policy = serde_json::from_str(policy).unwrap();
    let mut out = web::emit(&check::check_profile(&p, &policy, Profile::Uix1).unwrap());
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert_eq!(js.matches(marker).count(), 1);
    *js=js.replacen(marker,&format!("globalThis.anchorTest={{observing:()=>!!anchorObserver,actors,dispatch,render,anchorRecords,anchorBrands,editors:documentEditors,dispatchFault:(enabled)=>{{dispatch=enabled?(()=>{{throw Object.assign(Error('bounded'),{{code:'ACTION_LIMIT'}});}}):anchorTest.dispatch;}},anchorTick:()=>{{cancelAnimationFrame(anchorFrame);anchorTick();}},indexTimings:[],contentImport,contentState,processor:createDocumentProcessor}};\n{marker}"),1);
    *js=js.replacen("try{release=contentStore.reserveWork(owner,utf8(snapshot.canonical));", "try{release=contentStore.reserveWork(owner,utf8(snapshot.canonical));if(globalThis.anchorHashGate){const gate=globalThis.anchorHashGate;globalThis.anchorHashGate=null;globalThis.anchorHashEntered=true;await gate;}",1);
    *js=js.replacen("enqueue('reset',{reset_epoch:session.resetEpoch()", "if(globalThis.anchorResetProbe&&reason==='explicit_reset'){surface.surface.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));globalThis.anchorResetFrozen=surface.anchor(controller.selected());surface.surface.dispatchEvent(new CompositionEvent('compositionend',{data:'',bubbles:true}));}enqueue('reset',{reset_epoch:session.resetEpoch()",1);
    *js = js.replacen(
        "function restore(selected){",
        "function restore(selected){globalThis.anchorFocusTrace?.push('selectionRestore');",
        1,
    );
    *js=js.replacen("const attempt=()=>{if(!current())return;", "const attempt=()=>{globalThis.anchorReturnDebug={phase:s.phase,cycle:s.cycle===cycle,epoch:epoch===anchorInteraction,revision:revision===a.focusExplicitRevision,host:host?.live,semantic:anchorSemantic(host),root:root.isConnected,live:r.live,ready:resolved.ready(),focus:document.activeElement.className,selected:document.getSelection().toString()};if(!current())return;",1);
    *js = js.replacen(marker, &format!(r#"globalThis.anchorKeyInput=async key=>{{document.documentElement.dataset.testKey=key;for(let i=0;i<250;i++){{if(!document.documentElement.dataset.testKey)return;await new Promise(r=>setTimeout(r,20));}}throw Error('trusted key timeout');}};
{marker}"#), 1);
    *js = js.replacen("anchorObserver=new MutationObserver(records=>{", "anchorObserver=new MutationObserver(records=>{records=records.filter(m=>!m.attributeName?.startsWith('data-test-'));", 1);
    *js = js.replacen(
        "function anchorTick(){",
        "function anchorTick(){globalThis.anchorTicks=(globalThis.anchorTicks||0)+1;",
        1,
    );
    out
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_element_lifecycle_and_keyboard() {
    let source = r#"app "Element anchor" {layout workspace;
    style {.target {margin:40px;} .panel {padding:12px;display:flex;}}
    actor main {ref at:element_ref<focusable>;state open:bool=false;state hidden:bool=false;state losses:number=0;
    action show(){set open=true;} action close(){set open=false;} action hide(){set hidden=true;} action reveal(){set hidden=false;} action lost(){set losses=losses+1;}
    view {<button class="target" ref={at} hidden={hidden} on:click={show()}>Open</button>
    <button class="hide" on:click={hide()}>Hide target</button><button class="reveal" on:click={reveal()}>Reveal target</button><button class="close" on:click={close()}>Close</button>
    <aside class="panel" anchor={at} popover={open} on:cancel={close()} on:anchorlost={lost()}><button class="inside">Inside</button></aside><p class="losses">{losses}</p>}}
    }"#;
    super::run_browser(
        output(
            source,
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        ),
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){for(let i=0;i<200;i++){if(f())return;await pause();}throw Error(m);}
 q('.target').click();await until(()=>q('.panel').matches(':popover-open')&&getComputedStyle(q('.panel')).visibility==='visible','element popup opens');
 expect(document.activeElement===q('.inside'),'element initial focus');const target=q('.target').getBoundingClientRect(),popup=q('.panel').getBoundingClientRect();expect(Math.abs(popup.top-target.bottom-4)<2,'below target');
 const paint=q('.losses').animate([{color:'#000000'},{color:'#ffffff'}],{duration:100,iterations:Infinity});anchorTest.anchorTick();await new Promise(r=>setTimeout(r,120));const paintTicks=anchorTicks;await new Promise(r=>setTimeout(r,150));expect(anchorTicks-paintTicks<=1,'unrelated infinite paint animation does not poll anchors');paint.cancel();
 const spinner=q('.losses').animate([{transform:'rotate(0deg)'},{transform:'rotate(360deg)'}],{duration:100,iterations:Infinity});anchorTest.anchorTick();await new Promise(r=>setTimeout(r,120));const spinnerTicks=anchorTicks;await new Promise(r=>setTimeout(r,150));expect(anchorTicks-spinnerTicks<=1,'unobserved transform spinner does not poll anchors');spinner.cancel();
 await anchorKeyInput('ShiftF6');expect(document.activeElement===q('.target'),'Shift F6 returns');
 await anchorKeyInput('F6');expect(document.activeElement===q('.inside'),'F6 enters');
 await anchorKeyInput('Escape');await until(()=>!q('.panel').matches(':popover-open'),'Escape closes');expect(q('.panel').getClientRects().length===0,'author display cannot reveal a closed popup');await until(()=>!q('.target').hasAttribute('aria-keyshortcuts'),'last popup close removes owned shortcut');await until(()=>!anchorTest.observing(),'last closed popup disconnects placement observer');
 q('.target').click();await until(()=>q('.panel').matches(':popover-open')&&getComputedStyle(q('.panel')).visibility==='visible','reopened');anchorTest.dispatchFault(true);await anchorKeyInput('Escape');await pause();const record=[...anchorTest.anchorRecords][0];expect(record.anchorState.flight===null,'sync dispatch failure clears ticket');anchorTest.dispatchFault(false);anchorTest.render(anchorTest.actors.get('main'));await until(()=>!q('.panel').matches(':popover-open'),'cancel retries after sync rejection');q('.target').click();await until(()=>q('.panel').matches(':popover-open'),'reopen after retry');q('.hide').click();await until(()=>q('.losses').textContent==='1','anchor loss once');expect(!q('.panel').matches(':popover-open'),'loss hides');q('.reveal').click();await pause();expect(!q('.panel').matches(':popover-open'),'same cycle cannot resurrect');q('.close').click();q('.target').click();await until(()=>q('.panel').matches(':popover-open'),'new cycle may reopen');
 "#,
    );
}

fn reader_source() -> String {
    include_str!("../../fixtures/document-anchors/reader-base.ifc").replace("\r\n","\n").replace("  actor main {",r#"  actor main {
      ref reader_ref:element_ref<reader>;
      state bubble:bool=false;
      state key_bubble:bool=false;
      state key:option<text>=null;
      state losses:number=0;
      action close_bubble(){set bubble=false;set key_bubble=false;}
      action lost_bubble(){set losses=losses+1;}
      action open_bubble(){set bubble=true;}
    "#).replace("class=\"reader-viewport\" capability=\"reader\"","class=\"reader-viewport\" capability=\"reader\" ref={reader_ref}")
    .replace("<h1>Document interaction showcase</h1>",r#"<aside class="range-bubble" anchor={range_anchor(reader_ref,selected)} popover={bubble} on:cancel={close_bubble()} on:anchorlost={lost_bubble()}><button class="bubble-button">Annotate</button></aside>
    <aside class="key-bubble" anchor={key_anchor(reader_ref,key)} popover={key_bubble} on:cancel={close_bubble()} on:anchorlost={lost_bubble()}><button>Details</button></aside>
    <button class="open-bubble" on:click={open_bubble()}>Show selection</button><p class="anchor-losses">{losses}</p><h1>Document interaction showcase</h1>"#)
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_endpoint_corpus() {
    use wodget::values::documents as doc;
    let parsed = doc::parse("😀 Unicode\n\n- [ ] Task\n\n| Header |\n| --- |\n| Cell |\n\n```\ncode\n```\n\n[[ref:record|Record]]\n\n---\n", doc::Format::Markdown, doc::ParseOptions { references:true }, &doc::NoLinks).unwrap().document;
    let script = r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m+' '+JSON.stringify([...anchorTest.anchorRecords].map(r=>({phase:r.anchorState.phase,identity:r.anchorState.resolved?.identity,endpoints:r.anchorState.resolved?.endpoints().map(x=>x?.rect)}))))}
 await until(()=>q('.doc-root'),'ready');const actor=anchorTest.actors.get('main'),holder={},raw=CORPUS;
 actor.config.state.current.value=anchorTest.contentImport(actor,holder,'document',JSON.stringify(raw));actor.config.state.revision.value=77;anchorTest.render(actor);await pause();
 const endpoints=raw.nodes.filter(n=>['text','code_block','reference','horizontal_rule'].includes(n.content.tag));expect(endpoints.length>=7,'diverse endpoint corpus');
 for(const node of endpoints){if(node.content.tag==='horizontal_rule')q('.doc-root hr').scrollIntoView({block:'center'});const text=node.content.value?.text;const end=text===undefined?1:Array.from(text).length;actor.config.state.bubble.value=false;anchorTest.render(actor);actor.config.state.selected.value={revision:'77',start:{node:node.id,offset:0},end:{node:node.id,offset:end}};actor.config.state.bubble.value=true;anchorTest.render(actor);await until(()=>q('.range-bubble').matches(':popover-open')&&getComputedStyle(q('.range-bubble')).visibility==='visible','corpus '+node.content.tag);
 const record=[...anchorTest.anchorRecords].find(r=>r.el===q('.range-bubble')),points=record.anchorState.resolved.endpoints(),box=q('.range-bubble').getBoundingClientRect();
 const endBox=points[1].rect,startBox=points[0].rect;
 const expectedX=Math.max(4,Math.min(endBox.left,innerWidth-box.width-4));
 expect(Math.abs(box.left-expectedX)<2,'corpus horizontal endpoint '+node.content.tag);
 expect(Math.abs(box.top-endBox.bottom-4)<2||Math.abs(box.bottom-startBox.top+4)<2||Math.abs(box.top-4)<2,'corpus vertical endpoint '+node.content.tag);
}
 expect(q('.anchor-losses').textContent==='0','corpus no semantic loss');
 "#.replace("CORPUS",parsed.canonical());
    super::run_browser(
        output(
            &reader_source(),
            include_str!("../../examples/document-interaction-policy.json"),
        ),
        &script,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_editor_selection_format_link_composition_and_reset() {
    super::run_browser(
        output(
            include_str!("../../examples/uix-document-editor.wodget"),
            include_str!("../../examples/uix-document-editor-policy.json"),
        ),
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m+' '+JSON.stringify({debug:globalThis.anchorReturnDebug,focus:document.activeElement.className,selection:document.getSelection().toString()}));}
 await until(()=>q('.editor-surface .doc-root p'),'editor ready');const host=q('.editor-surface'),selection=document.getSelection();host.focus();let text=document.createTreeWalker(host.querySelector('p'),NodeFilter.SHOW_TEXT).nextNode();selection.setBaseAndExtent(text,0,text,Math.min(4,text.length));await pause();const quote=selection.toString();
 q('.selection-tools').click();await until(()=>q('.editor-bubble').matches(':popover-open')&&getComputedStyle(q('.editor-bubble')).visibility==='visible','editor bubble');expect(document.activeElement===host,'semantic opening retains editor focus');
 await anchorKeyInput('F6');expect(document.activeElement===q('.bubble-strong'),'F6 bubble');globalThis.anchorFocusTrace=[];host.addEventListener('focus',()=>globalThis.anchorFocusTrace.push('focus'),{once:true});await anchorKeyInput('ShiftF6');await pause();expect(document.activeElement===host&&selection.toString()===quote,'return restores retained selection');expect(anchorFocusTrace.indexOf('focus')>=0&&anchorFocusTrace.indexOf('selectionRestore')>anchorFocusTrace.indexOf('focus'),'selection restoration follows successful focus arbitration');globalThis.anchorFocusTrace=null;
 q('.bubble-strong').click();await until(()=>q('.status').textContent==='Draft updated','format command');expect(host.textContent.includes(quote),'format preserves text');const leaves=[],walk=document.createTreeWalker(host.querySelector('p'),NodeFilter.SHOW_TEXT);let leaf;while(leaf=walk.nextNode())leaves.push(leaf);expect(leaves.length>=2,'formatted/plain leaf corpus');for(const reverse of [false,true]){const first=leaves[0],last=leaves.at(-1);host.focus();selection.setBaseAndExtent(reverse?last:first,reverse?1:0,reverse?first:last,reverse?0:1);await pause();const resolved=anchorTest.editors.get(host).anchor.resolve('selection_anchor'),points=resolved.endpoints();expect(points[0].node===first&&points[1].node===last,'endpoint order follows actual nodes');}selection.setBaseAndExtent(leaves[0],0,leaves[0],Math.min(quote.length,leaves[0].length));await pause();
 q('.bubble-link').click();await until(()=>q('.bubble-address'),'link entry');q('.bubble-address').focus();let release;globalThis.anchorHashGate=new Promise(r=>release=r);const pendingActor=anchorTest.actors.get('main');pendingActor.config.state.revision.value=String(BigInt(pendingActor.config.state.revision.value)+1n);anchorTest.render(pendingActor);await until(()=>globalThis.anchorHashEntered,'input hashing entered');anchorTest.anchorTick();expect(!q('.editor-bubble').matches(':popover-open'),'pending update suspends '+JSON.stringify([...anchorTest.anchorRecords].map(r=>({phase:r.anchorState.phase,pending:anchorTest.editors.get(host).anchor.resolve('selection_anchor')?.pending}))));release();await until(()=>q('.editor-bubble').matches(':popover-open')&&document.activeElement===q('.bubble-address'),'pending update restores field focus');globalThis.anchorHashEntered=false;globalThis.anchorHashGate=new Promise(r=>release=r);pendingActor.config.state.revision.value=String(BigInt(pendingActor.config.state.revision.value)+1n);anchorTest.render(pendingActor);await until(()=>globalThis.anchorHashEntered,'second pending');anchorTest.anchorTick();q('.save').focus();release();await until(()=>q('.editor-bubble').matches(':popover-open')&&getComputedStyle(q('.editor-bubble')).visibility==='visible','resume after outside focus');expect(document.activeElement===q('.save'),'pending return never steals newer focus');q('.bubble-address').focus();q('.bubble-address').value='https://example.test/related';q('.bubble-address').dispatchEvent(new Event('input',{bubbles:true}));await pause();q('.bubble-apply').click();await until(()=>host.querySelector('[role=link]'),'link command uses retained selection');
 q('.bubble-close').focus();q('.bubble-close').click();await until(()=>!q('.editor-bubble').matches(':popover-open'),'close');await until(()=>document.activeElement===host&&selection.toString()===quote,'Close restores retained selection');q('.selection-tools').click();await until(()=>q('.editor-bubble').matches(':popover-open')&&getComputedStyle(q('.editor-bubble')).visibility==='visible','reopen for Escape');await anchorKeyInput('F6');await anchorKeyInput('Escape');await until(()=>!q('.editor-bubble').matches(':popover-open'),'Escape');await until(()=>document.activeElement===host&&selection.toString()===quote,'Escape restores retained selection');host.focus();text=document.createTreeWalker(host.querySelector('p'),NodeFilter.SHOW_TEXT).nextNode();selection.setBaseAndExtent(text,0,text,0);await pause();q('.selection-tools').click();await until(()=>q('.editor-bubble').matches(':popover-open')&&getComputedStyle(q('.editor-bubble')).visibility==='visible','caret bubble');
 const before=q('.editor-bubble').getBoundingClientRect().top;host.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));text.data+=' transient';selection.setBaseAndExtent(text,text.length,text,text.length);await pause();expect(Math.abs(q('.editor-bubble').getBoundingClientRect().top-before)<1,'composition freezes committed position');host.dispatchEvent(new KeyboardEvent('keydown',{key:'F6',isComposing:true,bubbles:true}));expect(document.activeElement===host,'composition does not enter controls');host.dispatchEvent(new CompositionEvent('compositionend',{data:'Ω',bubbles:true}));await until(()=>host.textContent.includes('Ω')&&!host.textContent.includes('transient'),'composition commits through model');
 globalThis.anchorResetProbe=true;const actor=anchorTest.actors.get('main');actor.config.state.reset_epoch.value='1';anchorTest.render(actor);await until(()=>!q('.editor-bubble').matches(':popover-open')&&!actor.config.state.bubble_open.value,'reset retires anchor');expect(globalThis.anchorResetFrozen===null,'reset before composition has no stale cached rectangles');q('.selection-tools').click();await until(()=>q('.editor-bubble').matches(':popover-open'),'new opening after reset');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO; records timing evidence"]
fn document_anchors_editor_large_endpoint_timing() {
    let source = include_str!("../../examples/uix-document-editor.wodget")
        .replace("large: false", "large: true");
    let root = super::run_browser_observed(
        output(
            &source,
            include_str!("../../examples/uix-document-editor-policy.json"),
        ),
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<750;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.status')?.textContent==='Ready to edit','large editor');const host=q('.editor-surface'),walker=document.createTreeWalker(host,NodeFilter.SHOW_TEXT),first=walker.nextNode();let last=first,next;while(next=walker.nextNode())last=next;host.focus();document.getSelection().setBaseAndExtent(first,0,last,last.length);await pause();q('.selection-tools').click();await until(()=>q('.editor-bubble').matches(':popover-open')&&getComputedStyle(q('.editor-bubble')).visibility==='visible','long selection');
 let created=0,measured=0;const create=document.createRange.bind(document),rects=Range.prototype.getClientRects;document.createRange=()=>{created++;return create();};Range.prototype.getClientRects=function(){measured++;return rects.call(this);};const times=[];for(let i=0;i<120;i++){host.style.transform='translateY('+(i%2)+'px)';const start=performance.now();anchorTest.anchorTick();times.push(performance.now()-start);}document.createRange=create;Range.prototype.getClientRects=rects;times.sort((a,b)=>a-b);
 expect(created===0,'warm frames reuse DOM ranges');expect(measured===240,'exactly two endpoint measurements per frame');document.body.dataset.editorAnchorTiming=JSON.stringify({rendered_elements:host.querySelectorAll('*').length,text_bytes:new TextEncoder().encode(host.textContent).length,frames:120,ranges_created:created,endpoint_measurements:measured,median_ms:times[60],p95_ms:times[114],max_ms:times[119]});
 "#,
    );
    let html = std::fs::read_to_string(root.join("result.html")).unwrap();
    let data = html
        .split("data-editor-anchor-timing=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    println!("EDITOR_ANCHOR_TIMING {}", data.replace("&quot;", "\""));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_editor_pending_close_and_reference_retarget() {
    let mut source =
        include_str!("../../examples/uix-document-editor.wodget").replace("\r\n", "\n");
    let start = source.find("          <host").unwrap();
    let end = start + source[start..].find("</host>").unwrap() + "</host>".len();
    let second = source[start..end]
        .replace("ref={edit}", "ref={second}")
        .replace("class=\"editor-surface\"", "class=\"editor-secondary\"");
    source.insert_str(end, &second);
    source=source.replace("ref edit: element_ref<editor>;","ref edit: element_ref<editor>;ref second:element_ref<editor>;state alternate:bool=false;")
        .replace("anchor={selection_anchor(edit)}", "anchor={if alternate then selection_anchor(second) else selection_anchor(edit)}");
    super::run_browser(
        output(
            &source,
            include_str!("../../examples/uix-document-editor-policy.json"),
        ),
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.editor-secondary .doc-root p'),'two editors');const actor=anchorTest.actors.get('main'),host=q('.editor-surface');
 for(const retarget of [false,true]){host.focus();const text=document.createTreeWalker(host.querySelector('p'),NodeFilter.SHOW_TEXT).nextNode();document.getSelection().setBaseAndExtent(text,0,text,1);await pause();q('.selection-tools').click();await until(()=>q('.editor-bubble').matches(':popover-open')&&getComputedStyle(q('.editor-bubble')).visibility==='visible','open');q('.bubble-link').click();await until(()=>q('.bubble-address')&&!anchorTest.editors.get(host).anchor.resolve('selection_anchor')?.pending,'link input');q('.bubble-address').focus();let release;globalThis.anchorHashEntered=false;globalThis.anchorHashGate=new Promise(r=>release=r);actor.config.state.revision.value=String(BigInt(actor.config.state.revision.value)+1n);anchorTest.render(actor);await until(()=>anchorHashEntered,'pending');anchorTest.anchorTick();expect(!q('.editor-bubble').matches(':popover-open'),'suspended before close');actor.config.state.bubble_open.value=false;actor.config.state.alternate.value=retarget;anchorTest.render(actor);release();await until(()=>!anchorTest.editors.get(host).anchor.resolve('selection_anchor')?.pending,'settled');await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));if(retarget){expect(document.activeElement!==host&&document.activeElement!==q('.editor-secondary'),'retargeted closed relationship cannot restore either editor');}else{await until(()=>document.activeElement===host,'closing pending popup returns to same live editor');}}
 "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_reader_range_key_clipping_revision() {
    super::run_browser(
        output(
            &reader_source(),
            include_str!("../../examples/document-interaction-policy.json"),
        ),
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.doc-root p span'),'reader loaded');const actor=anchorTest.actors.get('main'),text=q('.doc-root p span').firstChild,selection=document.getSelection();selection.setBaseAndExtent(text,0,text,Math.min(5,text.length));text.parentElement.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await until(()=>actor.config.state.selected.value,'selection');
 q('.open-bubble').click();await until(()=>q('.range-bubble').matches(':popover-open')&&getComputedStyle(q('.range-bubble')).visibility==='visible','range opens');expect(document.activeElement!==q('.bubble-button'),'range does not steal focus');
 const paragraph=text.parentElement.closest('p');paragraph.style.height='0px';paragraph.style.overflow='hidden';await until(()=>!q('.range-bubble').matches(':popover-open'),'internal endpoint clipping');expect(q('.anchor-losses').textContent==='0','internal clipping silent');paragraph.style.removeProperty('height');paragraph.style.removeProperty('overflow');await until(()=>q('.range-bubble').matches(':popover-open')&&getComputedStyle(q('.range-bubble')).visibility==='visible','internal clip resumes');const host=q('.reader-viewport');host.tabIndex=-1;host.focus();await anchorKeyInput('F6');expect(document.activeElement===q('.bubble-button'),'reader F6 entry');await anchorKeyInput('ShiftF6');expect(document.activeElement===host,'reader F6 return');const button=q('.bubble-button'),link=document.createElement('a');link.href='#';link.textContent='Related link';button.replaceWith(link);await anchorKeyInput('F6');expect(document.activeElement===link,'link-only popup F6');link.replaceWith(button);
 const before=q('.range-bubble').getBoundingClientRect().top;host.style.transform='translateY(25px)';await until(()=>Math.abs(q('.range-bubble').getBoundingClientRect().top-before-25)<2,'position only update');host.style.removeProperty('transform');
 host.style.visibility='hidden';await until(()=>!q('.range-bubble').matches(':popover-open'),'geometric suspension');expect(q('.anchor-losses').textContent==='0','no geometry event');host.style.removeProperty('visibility');await until(()=>q('.range-bubble').matches(':popover-open'),'resume');
 actor.config.state.decorations.value=[{key:'a',range:actor.config.state.selected.value,class:'highlight'}];actor.config.state.key.value='a';actor.config.state.key_bubble.value=true;anchorTest.render(actor);await until(()=>q('.key-bubble').matches(':popover-open'),'key popup');await until(()=>q('.highlight[aria-expanded="true"]'),'key ARIA');
 const stop=q('.highlight[aria-expanded="true"]');expect(stop.getAttribute('aria-controls').split(' ').includes(q('.key-bubble').id),'key controls owned popup');
 stop.focus();await anchorKeyInput('F6');expect(document.activeElement===q('.key-bubble button'),'key keyboard entry');await anchorKeyInput('ShiftF6');expect(document.activeElement===stop,'key returns to decoration stop');
 q('.key-bubble button').focus();
 actor.config.state.decorations.value=[];anchorTest.render(actor);await until(()=>q('.anchor-losses').textContent==='1','removed key loss');expect(!q('.key-bubble').matches(':popover-open'),'missing key hidden');expect(document.activeElement===host,'removed key returns to live host');expect(!stop.hasAttribute('aria-controls')&&!stop.hasAttribute('aria-expanded'),'retired key ARIA cleaned');
 q('.bubble-button').focus();let retiredFocus=0;host.addEventListener('focus',()=>retiredFocus++);actor.config.state.revision.value++;anchorTest.render(actor);await until(()=>q('.anchor-losses').textContent==='2','revision loss');expect(!q('.range-bubble').matches(':popover-open'),'old range hidden');expect(retiredFocus===1&&document.activeElement===host,'retired range returns to still-live host without restoring stale selection');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_nested_suspension_and_candidate_budget() {
    let items = (0..64).map(|n| n.to_string()).collect::<Vec<_>>().join(",");
    let src = format!(
        r#"app "Anchor bounds" {{layout workspace;actor main {{
    ref at:element_ref<focusable>;ref child:element_ref<focusable>;ref self_ref:element_ref<element>;
    state over:bool=false;state cycle:bool=false;state nested:bool=true;state losses:number=0;state rows:list<number>=[{items}];
    action overflow(){{set over=true;}}action reset(){{set over=false;set cycle=false;}}action cyclic(){{set cycle=true;}}action lost(){{set losses=losses+1;}}
    view {{<button class="target" ref={{at}}>Target</button><button class="overflow" on:click={{overflow()}}>Overflow</button><button class="cyclic" on:click={{cyclic()}}>Cycle</button><button class="reset" on:click={{reset()}}>Reset</button>
    <aside class="outer" anchor={{at}} popover={{nested}} on:anchorlost={{lost()}}><button class="inner-target" ref={{child}}>Inner target</button><aside class="inner" anchor={{child}} popover={{nested}} on:anchorlost={{lost()}}><button>Inner</button></aside></aside>
    {{#each rows as row key row}}<aside class="many" anchor={{at}} popover={{if row < 62 then true else over}}><p>{{row}}</p></aside>{{/each}}
    <aside class="cyclical" ref={{self_ref}} anchor={{if cycle then self_ref else at}} popover={{false}}></aside><p class="losses">{{losses}}</p>
    }} }} }}"#
    );
    super::run_browser(
        output(
            &src,
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        ),
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.inner').matches(':popover-open')&&getComputedStyle(q('.inner')).visibility==='visible','nested open');expect(document.querySelectorAll(':popover-open').length===64,'64 admitted');
 await new Promise(r=>setTimeout(r,150));const oldInner=q('.inner').getBoundingClientRect();q('.target').style.transform='translateY(25.453125px)';
 await until(()=>Math.abs(q('.inner').getBoundingClientRect().top-oldInner.top-25.453125)<2,'settled child follows one parent translation');await new Promise(r=>setTimeout(r,120));const fractionalTicks=anchorTicks;await new Promise(r=>setTimeout(r,150));expect(anchorTicks-fractionalTicks<=1,'fractional nested placement goes idle');
 q('.target').style.removeProperty('transform');await until(()=>Math.abs(q('.inner').getBoundingClientRect().top-oldInner.top)<2,'nested translation returns');
 q('.target').style.visibility='hidden';await until(()=>!q('.outer').matches(':popover-open')&&!q('.inner').matches(':popover-open'),'nested suspension');expect(q('.losses').textContent==='0','suspension stays silent');q('.target').style.removeProperty('visibility');await until(()=>q('.inner').matches(':popover-open'),'nested resumes');
 q('.overflow').click();await until(()=>q('[data-runtime-error]'),'overflow candidate rejected');expect(document.querySelectorAll(':popover-open').length===64,'accepted popovers retained after failed candidate');expect(q('.losses').textContent==='0','rejection emits no loss');
 q('.reset').click();await until(()=>!q('[data-runtime-error]'),'recover');q('.cyclic').click();await until(()=>q('[data-runtime-error]'),'conditional cycle preflight');expect(document.querySelectorAll(':popover-open').length===64,'cycle retains candidate');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO; records timing evidence"]
fn document_anchors_large_document_endpoint_timing() {
    let list = (0..64).map(|n| n.to_string()).collect::<Vec<_>>().join(",");
    let source=reader_source().replace("ref reader_ref:",&format!("state many:list<number>=[{list}];state many_open:bool=false;ref reader_ref:"))
        .replace("<h1>Document interaction showcase</h1>",r#"{#each many as item key item}<aside class="measured-anchor" anchor={range_anchor(reader_ref,selected)} popover={many_open}><p>Related controls</p></aside>{/each}<h1>Document interaction showcase</h1>"#);
    let mut artifacts = output(
        &source,
        include_str!("../../examples/document-interaction-policy.json"),
    );
    let js = artifacts.files.get_mut("app.js").unwrap();
    let begin = "function refresh(state){if(epoch===state.generation)return;";
    assert_eq!(js.matches(begin).count(), 1);
    *js = js.replacen(
        begin,
        &format!("{begin}const anchorIndexStart=performance.now();"),
        1,
    );
    let end = " }\n function point(state,p,last)";
    assert_eq!(js.matches(end).count(), 1);
    *js=js.replacen(end," anchorTest.indexTimings.push(performance.now()-anchorIndexStart);\n }\n function point(state,p,last)",1);
    let root = super::run_browser_observed(
        artifacts,
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<300;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.doc-root'),'ready');const actor=anchorTest.actors.get('main'),holder={};
 const raw={version:1,root:'r',nodes:[{id:'r',content:{tag:'document',value:{children:[]}}}]};for(let i=0;i<400;i++){raw.nodes[0].content.value.children.push('p'+i);raw.nodes.push({id:'p'+i,content:{tag:'paragraph',value:{children:['t'+i]}}},{id:'t'+i,content:{tag:'text',value:{text:'x'.repeat(1000),marks:[]}}});}
 const doc=anchorTest.contentImport(actor,holder,'document',JSON.stringify(raw));actor.config.state.current.value=doc;actor.config.state.revision.value=999;
 actor.config.state.decorations.value=Array.from({length:1000},(_,i)=>({key:'d'+i,class:'highlight',range:{revision:'999',start:{node:'t'+(i%400),offset:0},end:{node:'t'+(i%400),offset:100}}}));
 actor.config.state.selected.value={revision:'999',start:{node:'t0',offset:0},end:{node:'t0',offset:10}};actor.config.state.many_open.value=true;
 const begin=performance.now();anchorTest.render(actor);await until(()=>document.querySelectorAll('.measured-anchor:popover-open').length===64,'64 range anchors');const initial=performance.now()-begin;
 const host=q('.reader-viewport');host.scrollTop=0;await pause();
 const measure=()=>{const samples=[];for(let i=0;i<60;i++){host.style.transform='translateY('+(i%2)+'px)';const start=performance.now();anchorTest.anchorTick();samples.push(performance.now()-start);}samples.sort((a,b)=>a-b);return {median_ms:samples[30],p95_ms:samples[57],max_ms:samples[59]};};
 const short=measure();actor.config.state.selected.value={revision:'999',start:{node:'t0',offset:0},end:{node:'t399',offset:999}};const update=performance.now();anchorTest.render(actor);await pause();const retarget=performance.now()-update,long=measure();
 expect(document.querySelectorAll('.measured-anchor:popover-open').length===64,'start-only long ranges remain positioned');
 const measuredRecord=[...anchorTest.anchorRecords].find(r=>r.el.matches('.measured-anchor')),startPoint=measuredRecord.anchorState.resolved.endpoints()[0].rect,startBox=measuredRecord.el.getBoundingClientRect();
 const startTop=startPoint.top-startBox.height-4>=4?startPoint.top-startBox.height-4:Math.max(4,Math.min(startPoint.bottom+4,innerHeight-startBox.height-4));
 expect(Math.abs(startBox.top-startTop)<2,'start-only range uses visible start endpoint');
 host.scrollTop=host.scrollHeight;host.scrollLeft=host.scrollWidth;await pause();await until(()=>measuredRecord.el.matches(':popover-open')&&getComputedStyle(measuredRecord.el).visibility==='visible','end-only range');
 const endPoint=measuredRecord.anchorState.resolved.endpoints()[1].rect,endBox=measuredRecord.el.getBoundingClientRect(),endTop=endPoint.bottom+4+endBox.height<=innerHeight-4?endPoint.bottom+4:endPoint.top-endBox.height-4;
 expect(Math.abs(endBox.top-endTop)<2,'end-only range uses visible end endpoint');
 document.body.dataset.anchorTiming=JSON.stringify({bytes:400000,decorations:1000,popovers:64,index_build_ms:anchorTest.indexTimings,initial_commit_and_settle_ms:initial,retarget_and_settle_ms:retarget,short,long});
 "#,
    );
    let html = std::fs::read_to_string(root.join("result.html")).unwrap();
    let data = html
        .split("data-anchor-timing=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    println!("ANCHOR_TIMING {}", data.replace("&quot;", "\""));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_scroll_modal_inert_hidden_and_narrow_viewport() {
    let source = reader_source()
        .replace("state bubble:bool=false;", "state bubble:bool=false;state blocked:bool=false;state concealed:bool=false;state modal:bool=false;action close_modal(){set modal=false;}")
        .replace("{#each snapshots as snapshot key \"current\"}", "<div hidden={concealed} inert={blocked}>{#each snapshots as snapshot key \"current\"}")
        .replace("</host>\n        {/each}", "</host>\n        {/each}</div>")
        .replace("<h1>Document interaction showcase</h1>", "<dialog open={modal} aria-label=\"Modal\" on:cancel={close_modal()}><button class=\"modal-control\" focus-on-mount=\"true\">Modal control</button></dialog><h1>Document interaction showcase</h1>");
    super::run_browser_profile(
        output(
            &source,
            include_str!("../../examples/document-interaction-policy.json"),
        ),
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
await until(()=>q('.doc-root p span'),'reader');
const actor=anchorTest.actors.get('main'),host=q('.reader-viewport'),text=q('.doc-root p span').firstChild;host.style.height='150px';
document.getSelection().setBaseAndExtent(text,0,text,Math.min(5,text.length));text.parentElement.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await until(()=>actor.config.state.selected.value,'selected');
const retainedRange=structuredClone(actor.config.state.selected.value);let opens=0;async function open(){opens++;actor.config.state.selected.value=retainedRange;actor.config.state.bubble.value=false;anchorTest.render(actor);actor.config.state.bubble.value=true;anchorTest.render(actor);await until(()=>q('.range-bubble').matches(':popover-open')&&getComputedStyle(q('.range-bubble')).visibility==='visible','open '+opens+' '+JSON.stringify([...anchorTest.anchorRecords].map(r=>({phase:r.anchorState.phase,rect:r.anchorState.resolved?.endpoints().map(p=>p?.rect),host:host.getBoundingClientRect()}))));}
await open();
const box=q('.range-bubble').getBoundingClientRect();expect(box.left>=0&&box.right<=innerWidth&&box.top>=0&&box.bottom<=innerHeight,'narrow viewport fits');
expect(!host.querySelector('[id]'),'no author or semantic node IDs on host internals');
await new Promise(r=>setTimeout(r,150));const idle=anchorTicks;await new Promise(r=>setTimeout(r,180));expect(anchorTicks-idle<=1,'idle popup stops animation-frame polling');
const before=q('.range-bubble').getBoundingClientRect().top;host.scrollTop=10;await until(()=>Math.abs(q('.range-bubble').getBoundingClientRect().top-before+10)<2,'reader scroll follows actual scroll');
const outer=document.createElement('div');outer.style.height='200px';outer.style.overflow='auto';host.before(outer);outer.append(host);const spacer=document.createElement('div');spacer.style.height='400px';outer.append(spacer);await pause();const outerBefore=q('.range-bubble').getBoundingClientRect().top;outer.scrollTop=8;await until(()=>Math.abs(q('.range-bubble').getBoundingClientRect().top-outerBefore+8)<2,'ancestor scroll follows');
outer.before(host);outer.remove();host.scrollTop=0;await pause();
for(const field of ['blocked','concealed','modal']){
 await open();q('.bubble-button').focus();const losses=Number(q('.anchor-losses').textContent);
 actor.config.state[field].value=true;anchorTest.render(actor);
 await until(()=>Number(q('.anchor-losses').textContent)===losses+1,'semantic loss '+field);
 expect(!q('.range-bubble').matches(':popover-open'),'hidden on '+field);
 if(field==='modal')expect(document.activeElement===q('.modal-control'),'modal retains focus');
 else expect(document.activeElement!==host,'ineligible host never receives focus');
 actor.config.state[field].value=false;anchorTest.render(actor);await pause();expect(!q('.range-bubble').matches(':popover-open'),'loss stays latched');
}
"#,
        false,
        (390, 844),
        false,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_editor_follows_trusted_typing() {
    super::run_browser(
        output(
            include_str!("../../examples/uix-document-editor.wodget"),
            include_str!("../../examples/uix-document-editor-policy.json"),
        ),
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
await until(()=>q('.status')?.textContent==='Ready to edit','editor');
const host=q('.editor-surface'),text=document.createTreeWalker(host.querySelector('p'),NodeFilter.SHOW_TEXT).nextNode();
host.focus();document.getSelection().setBaseAndExtent(text,0,text,0);await pause();q('.selection-tools').click();
await until(()=>q('.editor-bubble').matches(':popover-open')&&getComputedStyle(q('.editor-bubble')).visibility==='visible','bubble');
const before=q('.editor-bubble').getBoundingClientRect();
document.documentElement.dataset.testType='Several new words ';
await until(()=>!document.documentElement.dataset.testType,'trusted text input');
await until(()=>host.textContent.includes('Several new words'),'model accepts typing');
await until(()=>{const box=q('.editor-bubble').getBoundingClientRect();return Math.abs(box.left-before.left)>2||Math.abs(box.top-before.top)>2;},'bubble follows committed caret');
expect(document.activeElement===host,'typing retains editor focus');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_trusted_active_movement_and_forced_flip() {
    let source = r#"app "Active anchor" {layout workspace;
    style {.target {margin-top:140px;} .target:active {transform:translateY(15px);} .panel {padding:15px;}}
    actor main {ref target:element_ref<focusable>;view{
    <button class="target" ref={target}>Target</button>
    <aside class="panel" anchor={target} popover={true}><button>Control</button></aside>}}}"#;
    super::run_browser_profile(
        output(
            source,
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        ),
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
await until(()=>q('.panel').matches(':popover-open')&&getComputedStyle(q('.panel')).visibility==='visible','open');
const target=q('.target').getBoundingClientRect(),box=q('.panel').getBoundingClientRect();expect(Math.abs(box.bottom-target.top+4)<2,'bottom edge forces above placement');
async function pointer(kind,x,y){document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'trusted pointer');}
await pointer('move',target.left+target.width/2,target.top+target.height/2);
q('.target').focus();await pause();
await pointer('down',target.left+target.width/2,target.top+target.height/2);
await until(()=>Math.abs(q('.panel').getBoundingClientRect().top-box.top-15)<2,'active static transform follows held pointer');
await pointer('up',target.left+target.width/2,target.top+target.height/2+15);
await until(()=>Math.abs(q('.panel').getBoundingClientRect().top-box.top)<2,'release returns without other input');
"#,
        false,
        (390, 200),
        false,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_reusable_reader_sample_independent_close() {
    let files = [
        (
            "examples/document-interaction.wodget".into(),
            include_str!("../../examples/document-interaction.wodget").into(),
        ),
        (
            "libraries/ui/anchored-popover.wodget".into(),
            include_str!("../../libraries/ui/anchored-popover.wodget").into(),
        ),
    ]
    .into_iter()
    .collect();
    let linked = wodget::modules::link("examples/document-interaction.wodget", &files).unwrap();
    let policy = serde_json::from_str(include_str!(
        "../../examples/document-interaction-policy.json"
    ))
    .unwrap();
    let mut out = web::emit(&linked.check_profile(&policy, Profile::Uix1).unwrap());
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    *js = js.replacen(
        marker,
        &format!("globalThis.readerSample={{actors,render}};\n{marker}"),
        1,
    );
    super::run_browser(
        out,
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
await until(()=>q('.doc-root p span'),'reader');const text=q('.doc-root p span').firstChild;
document.getSelection().setBaseAndExtent(text,0,text,Math.min(5,text.length));text.parentElement.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));
const range=()=>q('[popover][aria-label="Selection actions"]'),key=()=>q('[popover][aria-label="Annotation details"]');
await until(()=>range().matches(':popover-open'),'selection component');range().querySelector('button').click();await until(()=>q('.highlight'),'decoration');
q('.highlight').click();await until(()=>key().matches(':popover-open'),'key component');
const actor=readerSample.actors.get('main');actor.config.state.range_open.value=true;readerSample.render(actor);await until(()=>range().matches(':popover-open'),'both independently open');actor.config.state.key_open.value=false;readerSample.render(actor);actor.config.state.key_open.value=true;readerSample.render(actor);await until(()=>key().matches(':popover-open')&&getComputedStyle(key()).visibility==='visible','key most recently opened');
key().querySelector('button').focus();document.documentElement.dataset.testKey='Escape';await until(()=>!document.documentElement.dataset.testKey&&!key().matches(':popover-open'),'Escape closes key component');
expect(range().matches(':popover-open'),'closing key component leaves range component open');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn document_anchors_layout_sibling_transition_moves_anchor_without_resize() {
    let source = r#"app "Layout motion" {layout workspace;
    style {.frame {height:300px;} .spacer {height:0px;transition:height 0.4s;} .panel {padding:8px;}}
    actor main {ref target:element_ref<focusable>;view{
    <section class="frame"><div class="spacer"></div><button class="target" ref={target}>Target</button></section>
    <aside class="panel" anchor={target} popover={true}><button>Control</button></aside>}}}"#;
    super::run_browser(
        output(
            source,
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        ),
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
await until(()=>q('.panel').matches(':popover-open')&&getComputedStyle(q('.panel')).visibility==='visible','open');
const target=q('.target'),before=target.getBoundingClientRect(),parent=q('.frame').getBoundingClientRect();
q('.spacer').style.height='80px';
await until(()=>target.getBoundingClientRect().top>before.top+10&&target.getBoundingClientRect().top<before.top+70,'transition in progress');
const moving=target.getBoundingClientRect(),popup=q('.panel').getBoundingClientRect();expect(Math.abs(popup.top-moving.bottom-4)<10,'popup tracks sibling layout transition in progress');
await until(()=>Math.abs(target.getBoundingClientRect().top-before.top-80)<1&&Math.abs(q('.panel').getBoundingClientRect().top-target.getBoundingClientRect().bottom-4)<2,'final sibling position');
expect(q('.frame').getBoundingClientRect().height===parent.height&&target.getBoundingClientRect().height===before.height,'target and parent sizes unchanged');
"#,
    );
}
