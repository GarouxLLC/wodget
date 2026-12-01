//! Editor browser checks: pure-model parity, native surface mechanics, owned
//! values and receipts, visual controls, and compiled source capability wiring.
use super::uix_fixture as fixture;
use serde_json::json;
use wodget::values::documents::{
    self as doc,
    editor_model::{Model, Position, Selection, TableCommand},
};
use wodget::web::profile::Profile;

fn editor_css_variation(index: usize) {
    let (name, css) = [
        (
            "Notebook",
            ".editor-surface {background:#fffdf5;border-color:#d7ceb4;border-radius:3px;} .doc-heading {font-family:Georgia,serif;color:#5b4330;} .doc-paragraph {color:#453d32;line-height:1.8;} .toolbar {background:#eee9dc;border-radius:3px;} .tool {border-color:#c8bda3;color:#51432f;background:#fffdf5;}",
        ),
        (
            "Midnight",
            "body {background:#0b1524;color:#e5edf8;} .editor-surface {background:#142338;border-color:#334d69;} .doc-heading {color:#77ddcf;} .doc-code {background:#24384f;color:#d9f3ff;} .doc-root blockquote.doc-list {background:#24384f;border-color:#77ddcf;} .doc-list[aria-label=Tasks] > .doc-list > [role=checkbox] {color:#77ddcf;} .toolbar {background:#1c3048;} .tool {background:#28435e;border-color:#466179;color:#eef6ff;} .status {color:#a6c8e7;} .doc-cell {border-color:#466179;}",
        ),
        (
            "Editorial",
            ".editor-surface {border:0;border-left:8px solid #e15940;border-radius:0;} .doc-heading {font-family:Georgia,serif;color:#1e2942;} .doc-paragraph {line-height:1.8;} .toolbar {background:#ffffff;border-bottom:2px solid #e15940;border-radius:0;} .tool {border-radius:0;border-color:#e5e8ef;} .doc-cell {border:0;border-bottom:2px solid #e5e8ef;}",
        ),
    ][index];
    let source = include_str!("../../examples/uix-document-editor.wodget")
        .replace("\r\n", "\n")
        .replace(
            "  }\n  type Pressed =",
            &format!("    {css}\n  }}\n  type Pressed ="),
        )
        .replace(
            "Project notebook</h1>",
            &format!("Project notebook · {name}</h1>"),
        );
    assert!(source.contains(css));
    let policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-editor-policy.json"
    ))
    .unwrap();
    let program = wodget::parser::parse(&source).unwrap();
    let artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    super::run_browser_capture(
        artifacts,
        r#"
      const tick=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}await until(()=>document.querySelector('.doc-root strong'),'formatted source');
      expect(document.querySelector('.doc-root strong')&&document.querySelector('.editor-surface').contentEditable==='true','formatted editor is ready');
      const editor=document.querySelector('.editor-surface');function select(p){editor.focus();const text=document.createTreeWalker(p,NodeFilter.SHOW_TEXT).nextNode();document.getSelection().setBaseAndExtent(text,0,text,0);}
      select(editor.querySelector('p'));await tick();document.querySelector('.quote').click();await until(()=>editor.querySelector('blockquote')&&document.querySelector('.status').textContent==='Draft updated','quote presentation');
      select(editor.querySelector('li p'));await tick();document.querySelector('.tasks').click();await until(()=>editor.querySelectorAll('[role=checkbox]').length===2&&document.querySelector('.status').textContent==='Draft updated','task presentation');
      expect(document.querySelector('.toolbar button')&&document.querySelector('.save')&&document.querySelector('.reload'),'ordinary source controls accompany owned editor');window.scrollTo(0,0);
    "#,
        true,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_css_notebook() {
    editor_css_variation(0);
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_css_midnight() {
    editor_css_variation(1);
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_css_editorial() {
    editor_css_variation(2);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_large_native_input_measurement() {
    let source = include_str!("../../examples/uix-document-editor.wodget")
        .replace("large: false", "large: true");
    let program = wodget::parser::parse(&source).unwrap();
    let policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-editor-policy.json"
    ))
    .unwrap();
    let mut artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replace("const next=options.transact(command,selected);if(next)options.apply(next);return true;","const started=performance.now();const next=options.transact(command,selected);if(next)options.apply(next);globalThis.editorNativeMs=performance.now()-started;return true;");
    super::run_browser(
        artifacts,
        r#"
      const tick=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<750;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>document.querySelector('.status')?.textContent==='Ready to edit','large editor ready');const root=document.querySelector('.editor-surface'),p=root.querySelector('p'),walker=document.createTreeWalker(p,NodeFilter.SHOW_TEXT),text=walker.nextNode();expect(root.querySelectorAll('*').length>3000,'realistic large native document');root.focus();document.getSelection().setBaseAndExtent(text,text.length,text,text.length);
      document.documentElement.dataset.testType='!';await until(()=>!document.documentElement.dataset.testType&&Number.isFinite(globalThis.editorNativeMs),'native input handler measured');await until(()=>document.querySelector('.status').textContent==='Draft updated','large edited snapshot delivered');
      const report=document.createElement('pre');report.id='editor-native-measurement';report.textContent=JSON.stringify({native_handler_ms:globalThis.editorNativeMs,rendered_elements:root.querySelectorAll('*').length});document.body.append(report);
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_newer_edit_flushes_after_obsolete_hash() {
    let source = include_str!("../../examples/uix-document-editor.wodget")
        .replace("set formatting = v;", "");
    let program = wodget::parser::parse(&source).unwrap();
    let policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-editor-policy.json"
    ))
    .unwrap();
    let mut artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replace("async function editorFingerprint(text){","async function editorFingerprint(text){if(globalThis.editorPauseHash){const gate=globalThis.editorPauseHash;globalThis.editorPauseHash=null;globalThis.editorHashEntered=true;await gate;}")
        .replace("const instance={actor,root,","const instance={actor,root,testDirty:()=>session?.dirty(),");
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.editorIsDirty=()=>documentEditors.get(document.querySelector('.editor-surface'))?.testDirty();\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        r#"
      const tick=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>document.querySelector('.status')?.textContent==='Ready to edit','editor ready');const root=document.querySelector('.editor-surface'),p=root.querySelector('p'),walker=document.createTreeWalker(p,NodeFilter.SHOW_TEXT);let n,last;while(n=walker.nextNode())last=n;root.focus();document.getSelection().setBaseAndExtent(last,last.length,last,last.length);
      let release;globalThis.editorPauseHash=new Promise(r=>release=r);document.documentElement.dataset.testType='X';await until(()=>globalThis.editorHashEntered&&!document.documentElement.dataset.testType,'first snapshot hashing suspended');
      document.documentElement.dataset.testType='Y';await until(()=>!document.documentElement.dataset.testType,'second edit');await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));release();
      await until(()=>document.querySelector('.status').textContent==='Draft updated'&&!editorIsDirty(),'newest snapshot published and acknowledged without another interaction');expect(p.textContent.includes('XY'),'newer native edit retained');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_typing_work_and_large_document_measurements() {
    let mut artifacts =
        fixture::compile("<p>Editor transaction measurements</p>", Profile::Uix1).unwrap();
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replace("function parseWire(source,format,options={references:false},readerCodec=codec){","function parseWire(source,format,options={references:false},readerCodec=codec){globalThis.editorMeasuredParses=(globalThis.editorMeasuredParses||0)+1;")
        .replace("function decodeParsed(wire,numberLexeme,inputBytes){","function decodeParsed(wire,numberLexeme,inputBytes){globalThis.editorMeasuredAdmissions=(globalThis.editorMeasuredAdmissions||0)+1;");
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.editorMeasurements={createDocumentEditorModel,createDocumentEditorController,createDocumentProcessor};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        r#"
      const policy={allowsExternal:()=>false,allowsRoute:()=>false},processor=editorMeasurements.createDocumentProcessor(policy),reports=[];
      for(const [name,source]of [['realistic',Array.from({length:2000},(_,i)=>'Paragraph '+i).join('\n\n')],['node ceiling',Array.from({length:4999},(_,i)=>'Paragraph '+i).join('\n\n')],['text ceiling','a'.repeat(399900)]]){
        const snapshot=processor.parse(source,'markdown').document,model=editorMeasurements.createDocumentEditorModel(snapshot,policy);let selection={anchor:model.first(),focus:model.first()};globalThis.editorMeasuredParses=0;globalThis.editorMeasuredAdmissions=0;let maximumWork=0;
        const begin=performance.now();for(let i=0;i<100;i++){const change=model.insertText(selection,'x');maximumWork=Math.max(maximumWork,change.touched_nodes);selection=change.selection;}const typing=(performance.now()-begin)/100;
        const snapshotStart=performance.now();const next=model.snapshot();const snapshotMs=performance.now()-snapshotStart;
        expect(maximumWork<=3,'ordinary text edit only replaces its leaf and ancestors');expect(editorMeasuredParses===0&&editorMeasuredAdmissions===0,'typing and snapshots perform zero Markdown parses and full-document codec admissions');
        const controller=editorMeasurements.createDocumentEditorController(snapshot,policy),controllerStart=performance.now();for(let i=0;i<100;i++)controller.transaction({tag:'insert_text',value:{text:'x'}});const controllerMs=(performance.now()-controllerStart)/100;controller.dispose();expect(editorMeasuredParses===0&&editorMeasuredAdmissions===0,'controller history and context handling also perform no reparsing');
        reports.push({name,nodes:snapshot.node_count,wire_bytes:snapshot.canonical.length,typing_mean_ms:typing,controller_mean_ms:controllerMs,snapshot_ms:snapshotMs,maximum_touched_nodes:maximumWork});expect(next.node_count===snapshot.node_count,'snapshot preserves node count');
      }
      const report=document.createElement('pre');report.id='editor-measurements';report.textContent=JSON.stringify(reports);document.body.append(report);
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_commands_dedup_eviction_and_admission() {
    let source = include_str!("../../examples/uix-document-editor.wodget");
    let program = wodget::parser::parse(source).unwrap();
    let policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-editor-policy.json"
    ))
    .unwrap();
    let mut artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.editorCommandTest=()=>documentEditors.get(document.querySelector('.editor-surface'));\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        r#"
      const tick=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>document.querySelector('.status')?.textContent==='Ready to edit','editor ready');const editor=editorCommandTest(),signal=new AbortController().signal,query=()=>editor.service({session_id:'local-draft'},true,signal,()=>true,{});
      let reply=await query();expect(reply.tag==='Ok','state query');let state=reply.value;
      const args=(id,s=state)=>({session_id:'local-draft',incarnation:s.incarnation,request_id:id,expected_sequence:s.state.sequence,dedup_epoch:s.state.dedup_epoch,command:{tag:'toggle_strong',value:null}});
      const first=args('first'),result=await editor.service(first,false,signal,()=>true,{});expect(result.tag==='Ok','first command');expect(JSON.stringify(await editor.service(first,false,signal,()=>true,{}))===JSON.stringify(result),'exact duplicate returns retained result');
      expect((await editor.service({...first,command:{tag:'toggle_emphasis',value:null}},false,signal,()=>true,{})).tag==='Error','request ID argument mismatch refuses');
      expect((await editor.service({...first,request_id:'detached'},false,signal,()=>false,{})).value.code==='stale_owner','attachment rechecked after asynchronous fingerprint');
      const root=editor.root;root.hidden=true;expect((await editor.service(args('hidden'),false,signal,()=>true,{})).value.code==='busy','hidden editor cannot accept commands');root.hidden=false;
      let epochChanged=false;for(let i=0;i<270;i++){const r=await editor.service(args('request-'+i),false,signal,()=>true,{});if(r.tag==='Error'){const fresh=await query();expect(fresh.tag==='Ok','refresh after capacity eviction');state=fresh.value;epochChanged=true;expect((await editor.service(args('retry-'+i),false,signal,()=>true,{})).tag==='Ok','new intent uses refreshed epoch');}}
      expect(epochChanged,'bounded dedup storage evicts and changes epoch');expect((await editor.service(first,false,signal,()=>true,{})).tag==='Error','evicted original cannot execute again with its stale epoch');
      const before=await query();expect((await editor.service({...args('wrong-owner'),incarnation:'retired'},false,signal,()=>true,{})).value.code==='stale_owner','wrong incarnation rejected before lookup');const after=await query();expect(before.value.state.sequence===after.value.state.sequence,'refusals preserve sequence');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_session_receipts_and_zero_copy_value_ownership() {
    let mut artifacts = fixture::compile("<p>Editor ownership</p>", Profile::Uix1).unwrap();
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.editorOwnership={createDocumentEditorSession,createDocumentValueStore,createDocumentEditorModel};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        r#"
     const fingerprint=n=>({digest:String(n).repeat(64),bytes:100});let input={session_id:'draft',revision:'1',reset_epoch:'0',ack_sequence:null,ack_incarnation:null,fingerprint:fingerprint(0)};
     const s=editorOwnership.createDocumentEditorSession(input,'mount-1');s.edited(fingerprint(1));s.published(fingerprint(1));s.edited(fingerprint(2));s.published(fingerprint(2));
     expect(s.update({...input,revision:'2',ack_sequence:'1',ack_incarnation:'mount-1',fingerprint:fingerprint(1)},'unused')==='acknowledged'&&s.dirty()&&s.sequence()==='2','delayed echo keeps later edit');
     expect(s.update({...input,revision:'3',fingerprint:fingerprint(3)},'unused')==='conflict','dirty remote replacement conflicts');
     expect(s.update({...input,revision:'3',ack_sequence:'3',ack_incarnation:'mount-1'},'unused')==='invalid_ack','future ack rejects');
     expect(s.update({...input,reset_epoch:'1'},'mount-2')==='explicit_reset'&&s.sequence()==='0','reset starts fresh ownership');
     expect(s.update({...input,reset_epoch:'1',revision:'2',ack_sequence:'1',ack_incarnation:'mount-1'},'unused')==='stale_owner','previous incarnation cannot acknowledge reset');
     for(let i=0;i<300;i++){s.edited(fingerprint(1));s.published(fingerprint(1));}expect(s.update({...input,reset_epoch:'1',revision:'2',ack_sequence:'1',ack_incarnation:'mount-2',fingerprint:fingerprint(1)},'unused')==='ack_expired','evicted receipt cannot acknowledge reused sequence');
     const store=editorOwnership.createDocumentValueStore(),actor=store.actor(),other=store.actor(),root=store.open(actor),source=store.import(actor,root,'doc_text',JSON.stringify('Editable 😀')),imported=store.parse(actor,root,source,'markdown').document;
     const before=store.usage(actor),local=store.convert(actor,imported,'document_value'),snapshot=store.convert(actor,local,'document');expect(store.equal(actor,imported,snapshot)&&store.usage(actor).bytes===before.bytes&&store.usage(actor).documents===before.documents,'explicit conversions share immutable backing without quota growth');
     let rejected=false;try{store.convert(other,local,'document');}catch{rejected=true;}expect(rejected,'conversion cannot cross actors');
     const editor=editorOwnership.createDocumentEditorModel(store.read(actor,local),{allowsExternal:()=>false,allowsRoute:()=>false});const selected={anchor:editor.first(),focus:editor.first()};editor.insertText(selected,'New ');const out=store.open(actor),value=store.editorSnapshot(actor,out,callback=>editor.snapshot(callback));expect(store.check(actor,value,'document_value')===value&&store.read(actor,value).canonical.includes('New Editable'),'closed model snapshot is admitted without reparsing');
     const work=store.reserveWork(actor,4096);expect(store.usage(actor).bytes>=before.bytes+4096,'working model counts toward actor limits');work();store.close(actor,out);store.close(actor,root);expect(store.usage(actor).bytes===0&&store.sessionBytes()===0,'editor roots and working bytes release');store.retire(actor);store.retire(other);
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_source_capabilities_native_typing_echo_toolbar_and_save() {
    let program =
        wodget::parser::parse(include_str!("../../examples/uix-document-editor.wodget")).unwrap();
    let policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-editor-policy.json"
    ))
    .unwrap();
    let mut artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replace("const instance={actor,root,","const instance={actor,root,debug:()=>({active,available:available(),inputCurrent:inputCurrent(),processing,processed,updateEpoch,dirtySnapshot,snapshotJob:!!snapshotJob,queue:queue.map(x=>x.payload.event.tag),draining:!!draining,sequence:session?.sequence()}),");
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.editorDebug=()=>documentEditors.get(document.querySelector('.editor-surface'))?.debug();\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        r#"
     const tick=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<300;i++){if(f())return;await tick();}throw Error(m+' / '+JSON.stringify(editorDebug())+' / '+document.body.textContent.slice(-1500));}
     await until(()=>document.querySelector('.editor-surface p')&&document.querySelector('.status').textContent==='Ready to edit','owned editor');
     const editor=document.querySelector('.editor-surface');expect(editor.contentEditable==='true'&&editor.getAttribute('role')==='textbox','source host owns visual editing surface');
     const paragraph=editor.querySelector('p'),walker=document.createTreeWalker(paragraph,NodeFilter.SHOW_TEXT);let text=walker.nextNode();expect(text,'paragraph has native text');editor.focus();document.getSelection().setBaseAndExtent(text,text.length,text,text.length);
     document.documentElement.dataset.testType=' visual edit';await until(()=>!document.documentElement.dataset.testType,'native type');await until(()=>document.querySelector('.status').textContent==='Draft updated','typed snapshot reaches parent');
     await tick();text=[...editor.querySelectorAll('p')].find(p=>p.textContent.includes('visual edit')).firstChild;while(text.firstChild)text=text.firstChild;const chosen=text.data.slice(0,Math.min(4,text.length));editor.focus();document.getSelection().setBaseAndExtent(text,0,text,Math.min(4,text.length));await tick();document.querySelector('.bold').click();
     await until(()=>[...editor.querySelectorAll('strong')].some(el=>el.textContent===chosen)&&document.querySelector('.status').textContent==='Draft updated','typed toolbar capability');
     await until(()=>document.querySelector('.bold').getAttribute('aria-pressed')==='true'&&!document.querySelector('.undo').disabled,'toolbar reflects selection and history');
     await tick();document.querySelector('.set-link').click();await until(()=>editor.querySelector('[role=link]')?.textContent===chosen,'approved link formatting');expect(!editor.querySelector('[href]'),'editor link remains inert while editing');
     await tick();document.querySelector('.insert-image').click();await until(()=>editor.querySelector('[role=img]')?.textContent==='Project image','inert image placeholder');
     await tick();document.querySelector('.insert-reference').click();await until(()=>editor.querySelector('button.doc-reference')?.textContent==='Demo opportunity','resolved inline reference');
     editor.focus();document.documentElement.dataset.testType=' continuation';await until(()=>!document.documentElement.dataset.testType&&editor.textContent.includes('continuation'),'native typing after reference');
     document.querySelector('.save').click();await until(()=>document.querySelector('.status').textContent==='Saved as Markdown','explicit save flush and export');
     expect(editor.textContent.includes('isual edit'),'parent echo preserves unselected local draft');expect(!document.querySelector('.editor-page textarea'),'users never need to type Markdown');
     const beforePaste=editor.textContent,rich=new DataTransfer();rich.setData('text/plain','Rich link');rich.setData('text/html','<a href="https://example.test/notes">Rich link</a>');editor.dispatchEvent(new ClipboardEvent('paste',{bubbles:true,cancelable:true,clipboardData:rich}));await until(()=>document.querySelector('.status').textContent==='paste_rejected','unsupported rich paste reports rejection');expect(editor.textContent===beforePaste,'rich paste cannot silently flatten into plain text');
     const savedText=editor.textContent;let tail=[...editor.querySelectorAll('p')].at(-1);const last=document.createTreeWalker(tail,NodeFilter.SHOW_TEXT);let leaf;while(text=last.nextNode())leaf=text;editor.focus();document.getSelection().setBaseAndExtent(leaf,leaf.length,leaf,leaf.length);document.documentElement.dataset.testType=' UNSAVED';await until(()=>!document.documentElement.dataset.testType&&editor.textContent.includes('UNSAVED'),'unsaved change');
     document.querySelector('.reload').click();await until(()=>editor.textContent===savedText,'saved Markdown reload replaces draft');expect(editor.querySelector('[role=img]')&&editor.querySelector('button.doc-reference'),'reload retains image and reference nodes');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_source_tasks_and_compact_toolbar() {
    let source = include_str!("../../examples/uix-document-editor.wodget");
    let program = wodget::parser::parse(source).unwrap();
    let policy = serde_json::from_str(include_str!(
        "../../examples/uix-document-editor-policy.json"
    ))
    .unwrap();
    let artifacts =
        wodget::web::emit(&wodget::check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    super::run_browser(
        artifacts,
        r#"
      const tick=()=>new Promise(r=>setTimeout(r,30));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m+' / '+document.querySelector('.status')?.textContent);}
      await until(()=>document.querySelector('.status')?.textContent==='Ready to edit','editor ready');
      const editor=document.querySelector('.editor-surface');
      expect(document.querySelector('.bold').getAttribute('aria-label')==='Bold'&&document.querySelector('.bold').textContent==='B','format icons retain accessible names');
      expect(document.querySelector('.bold').getBoundingClientRect().height<=32,'compact toolbar buttons');
      function end(el){const walker=document.createTreeWalker(el,NodeFilter.SHOW_TEXT);let n,last;while(n=walker.nextNode())last=n;editor.focus();document.getSelection().setBaseAndExtent(last,last.length,last,last.length);}
      end(editor.querySelector('p'));await tick();document.querySelector('.tasks').click();
      await until(()=>editor.querySelector('[role=checkbox]')&&document.querySelector('.status').textContent==='Draft updated','source task conversion');
      let checkbox=editor.querySelector('[role=checkbox]');expect(checkbox.getAttribute('aria-checked')==='false','new task is unchecked');
      const list=checkbox.closest('ul');expect(getComputedStyle(list).listStyleType==='none','task list has no duplicate bullet');
      const marker=checkbox.getBoundingClientRect(),paragraph=checkbox.parentElement.querySelector('p').getBoundingClientRect();expect(Math.abs(marker.top-paragraph.top)<8&&marker.right<=paragraph.left+1,'checkbox aligns alongside task text');
      checkbox.focus();document.documentElement.dataset.testKey='Space';await until(()=>!document.documentElement.dataset.testKey,'native checkbox activation');
      await until(()=>editor.querySelector('[role=checkbox]').getAttribute('aria-checked')==='true'&&document.querySelector('.status').textContent==='Draft updated','task checkbox persists');
      end(editor.querySelector('[role=checkbox]').parentElement.querySelector('p'));await tick();document.documentElement.dataset.testKey='Enter';await until(()=>!document.documentElement.dataset.testKey&&editor.querySelectorAll('[role=checkbox]').length===2,'Enter creates next task');
      expect(editor.querySelectorAll('[role=checkbox]')[1].getAttribute('aria-checked')==='false','next task starts unchecked');
      document.documentElement.dataset.testType='Next task';await until(()=>!document.documentElement.dataset.testType&&editor.textContent.includes('Next task'),'native typing in next task');
      document.querySelector('.save').click();await until(()=>document.querySelector('.status').textContent==='Saved as Markdown','save tasks');
      editor.querySelector('[role=checkbox]').click();await until(()=>editor.querySelector('[role=checkbox]').getAttribute('aria-checked')==='false'&&document.querySelector('.status').textContent==='Draft updated','unsaved task completion change');
      document.querySelector('.reload').click();await until(()=>editor.querySelector('[role=checkbox]')?.getAttribute('aria-checked')==='true','reload restores saved task completion');
      expect(editor.querySelectorAll('[role=checkbox]').length===2&&editor.textContent.includes('Next task'),'task completion and content survive Markdown persistence');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_visual_toolbar_history_lists_tables_and_paste() {
    let mut artifacts = fixture::compile("<p>Visual editor controls</p>", Profile::Uix1).unwrap();
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.editorUI={createDocumentEditorController,createDocumentEditorDom,createDocumentProcessor};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        r#"
     const tick=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
     await until(()=>document.documentElement.dataset.ready==='true','runtime');
     const policy={allowsExternal:()=>false,allowsRoute:()=>false},processor=editorUI.createDocumentProcessor(policy),controller=editorUI.createDocumentEditorController(processor.parse('A visual draft','markdown').document,policy);
     const toolbar=document.createElement('div'),root=document.createElement('section'),status=document.createElement('p');document.body.append(toolbar,root,status);toolbar.setAttribute('role','toolbar');toolbar.setAttribute('aria-label','Document formatting');
     const style=Object.fromEntries(['root','paragraph','heading','list','table','cell','code','image','reference','selection'].map(k=>[k,''])),resolution={references:new Map()};let editor,errors=[];
     const present=s=>editor.present(controller.wire(),style,resolution,s),apply=c=>{if(c.changed){if(c.text_patch)editor.patchText(c.text_patch.id,c.text_patch.text,c.selection);else present(c.selection);}else editor.restore(c.selection);status.textContent=JSON.stringify(controller.state());};
     const run=(tag,value=null)=>{try{apply(controller.transaction({tag,value}));}catch(e){errors.push(e.message);status.textContent=e.message;}};
     editor=editorUI.createDocumentEditorDom(root,{current:()=>true,rejected:e=>errors.push(e.message),selection:s=>controller.selection(s),flush:()=>{},restoreModel:()=>present(controller.selected()),transact:(c,s)=>controller.transaction(c,s),apply,
       paste:(data,s)=>apply(controller.transaction({tag:'insert_text',value:{text:data.getData('text/plain')}},s))});
     for(const [label,tag,value]of [['Bold','toggle_strong'],['Italic','toggle_emphasis'],['Strike','toggle_strike'],['Code','toggle_code'],['Heading','heading',{level:2}],['Paragraph','paragraph'],['Bullets','bullet_list'],['Numbered','ordered_list'],['Tasks','task_list'],['Quote','blockquote'],['Table','insert_table',{rows:2,columns:2}],['Add row','add_row_after'],['Add column','add_column_after'],['Delete table','delete_table'],['Undo','undo'],['Redo','redo']]){
       const b=document.createElement('button');b.textContent=label;b.addEventListener('pointerdown',e=>e.preventDefault());b.addEventListener('click',()=>run(tag,value));toolbar.append(b);
     }
     const click=label=>[...toolbar.children].find(b=>b.textContent===label).click(),select=(a,b=a)=>{const s={anchor:a,focus:b};controller.selection(s);editor.restore(s);};
     present(null);editor.activate();editor.editable(true);root.focus();let id=controller.selected().anchor.id;
     select({id,offset:0},{id,offset:1});click('Bold');expect(root.querySelector('strong').textContent==='A','toolbar bold selection');click('Undo');expect(!root.querySelector('strong'),'undo format');click('Redo');expect(root.querySelector('strong'),'redo format');
     select(controller.selected().focus);click('Italic');document.documentElement.dataset.testType='!';await until(()=>!document.documentElement.dataset.testType,'native text');expect(root.querySelector('em')?.textContent==='!','caret formatting applies to next typed text');
     click('Heading');expect(root.querySelector('h2'),'visual heading');click('Paragraph');click('Bullets');expect(root.querySelector('ul li'),'bullet list');click('Numbered');expect(root.querySelector('ol li'),'list conversion');click('Tasks');expect(root.querySelector('li').textContent.startsWith('☐'),'task markers');click('Tasks');expect(!root.querySelector('li'),'toggle list off');click('Quote');expect(root.querySelector('blockquote'),'blockquote');click('Quote');
     click('Table');expect(root.querySelectorAll('tr').length===2&&root.querySelectorAll('th').length===2,'table headers and body');click('Add row');click('Add column');expect(root.querySelectorAll('tr').length===3&&root.querySelectorAll('th').length===3,'row and column commands');click('Heading');expect(errors.at(-1)==='unsupported_context'&&!root.querySelector('td h2'),'table rejects block formatting');click('Delete table');expect(!root.querySelector('table'),'delete table retains editable paragraph');
     root.focus();editor.restore(controller.selected());const clipboard=new DataTransfer();clipboard.setData('text/plain','Pasted first\nPasted second');root.dispatchEvent(new ClipboardEvent('paste',{bubbles:true,cancelable:true,clipboardData:clipboard}));expect(root.textContent.includes('Pasted first')&&root.textContent.includes('Pasted second'),'plain paste creates visual paragraphs');
     const saved=processor.export(controller.snapshot(),'markdown');expect(saved.includes('**')&&saved.includes('Pasted second'),'explicit save exports formatted draft');const loaded=processor.parse(saved,'markdown').document;controller.reset(loaded);present(controller.selected());expect(root.querySelector('strong')&&root.textContent.includes('Pasted second'),'reload preserves rich text');
     controller.reset(processor.parse('- [ ] Complete task','markdown').document);present(controller.selected());root.querySelector('[role=checkbox]').click();expect(root.querySelector('[role=checkbox]').getAttribute('aria-checked')==='true'&&processor.export(controller.snapshot(),'markdown').includes('[x]'),'task checkbox changes persisted document');click('Undo');expect(root.querySelector('[role=checkbox]').getAttribute('aria-checked')==='false','task toggle is undoable');
     controller.reset(processor.parse('1000000. First\n1000000. Second','markdown').document);let start=controller.selected().anchor;controller.transaction({tag:'delete_selection'},{anchor:start,focus:{...start,offset:5}});const beforeExit=JSON.stringify(controller.wire());let overflow=false;try{controller.transaction({tag:'insert_paragraph'});}catch{overflow=true;}expect(overflow&&JSON.stringify(controller.wire())===beforeExit,'ordered-list split refuses an invalid start atomically');
     for(const source of ['', 'Text']){controller.reset(processor.parse(source,'markdown').document);let position=controller.selected().anchor;position={...position,offset:source.length};controller.transaction({tag:'insert_break'},{anchor:position,focus:position});expect(processor.export(controller.snapshot(),'markdown')===source,'trailing hard break is a transient editing placeholder');controller.transaction({tag:'insert_text',value:{text:'Next'}});processor.decode(controller.snapshot().canonical);expect(processor.export(controller.snapshot(),'markdown').includes('Next'),'typing after break becomes persistable content');}
     controller.reset(processor.parse('## Title','markdown').document);let unsupported=false;try{controller.transaction({tag:'insert_break'});}catch{unsupported=true;}expect(unsupported,'heading break refuses unsupported shape');
     controller.reset(processor.parse('Text','markdown').document);start={...controller.selected().anchor,offset:2};controller.transaction({tag:'insert_break'},{anchor:start,focus:start});unsupported=false;try{controller.transaction({tag:'heading',value:{level:2}});}catch{unsupported=true;}expect(unsupported,'heading conversion rejects existing hard break');processor.decode(controller.snapshot().canonical);
     for(const newline of ['\r','\r\n','\n']){controller.reset(processor.parse('```\ntext\n```','markdown').document);start={...controller.selected().anchor,offset:2};controller.transaction({tag:'insert_text',value:{text:newline}},{anchor:start,focus:start});expect(processor.export(controller.snapshot(),'markdown').includes('te\nxt'),'code input normalizes CR and CRLF');processor.decode(controller.snapshot().canonical);}
     expect(errors.length===1,'only deliberate table-context refusal');editor.dispose();controller.dispose();
     let resets=0,charge=0;const large=editorUI.createDocumentEditorController(processor.parse(Array.from({length:2000},(_,i)=>'Paragraph '+i).join('\n\n'),'markdown').document,policy,{notify:()=>resets++,reserve:n=>{charge=n;return {commit(){},rollback(){}};}}),before=charge;
     for(let i=0;i<100;i++)large.transaction({tag:'insert_text',value:{text:'x'}});expect(resets===0&&charge<before+8388608,'large documents retain 100 small edits without charging shared subtrees repeatedly');
     for(let i=0;i<100;i++){expect(large.state().can_undo,'all 100 transactions remain undoable');large.transaction({tag:'undo'});}expect(!large.state().can_undo,'history reaches initial model');large.dispose();
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_structured_model_rust_target_parity_and_visual_typing() {
    let document = doc::parse(
        "Hello 😀 world",
        doc::Format::Markdown,
        doc::ParseOptions::default(),
        &doc::NoLinks,
    )
    .unwrap()
    .document;
    let mut model = Model::new(&document).unwrap();
    let id = model.first_position().id;
    let caret = |offset| Selection {
        anchor: Position {
            id: id.clone(),
            offset,
        },
        focus: Position {
            id: id.clone(),
            offset,
        },
    };
    let mut cases = vec![];
    let selection = caret(7);
    let change = model.replace_text(&selection, "!").unwrap();
    cases.push(json!({"operation":"text","selection":selection,"text":"!","wire":model.wire(),"canonical":model.snapshot().unwrap().canonical(),"selected":change.selection}));
    let selection = Selection {
        anchor: Position {
            id: id.clone(),
            offset: 0,
        },
        focus: Position {
            id: id.clone(),
            offset: 5,
        },
    };
    let change = model
        .mark(
            &selection,
            "strong",
            Some(serde_json::Value::Null),
            &doc::NoLinks,
        )
        .unwrap();
    cases.push(json!({"operation":"mark","selection":selection,"mark":"strong","wire":model.wire(),"canonical":model.snapshot().unwrap().canonical(),"selected":change.selection}));
    let position = change.selection.anchor;
    let change = model.set_block(&position, "heading", Some(2)).unwrap();
    cases.push(json!({"operation":"block","position":position,"kind":"heading","level":2,"wire":model.wire(),"canonical":model.snapshot().unwrap().canonical(),"selected":change.selection}));
    let selection = change.selection;
    let change = model.insert_paragraph(&selection).unwrap();
    cases.push(json!({"operation":"paragraph","selection":selection,"wire":model.wire(),"canonical":model.snapshot().unwrap().canonical(),"selected":change.selection}));
    let position = change.selection.anchor;
    let change = model.toggle_container(&position, "bullet_list").unwrap();
    cases.push(json!({"operation":"container","position":position,"kind":"bullet_list","wire":model.wire(),"canonical":model.snapshot().unwrap().canonical(),"selected":change.selection}));
    let selection = change.selection;
    let change = model
        .insert_image(&selection, "logo", "Local logo")
        .unwrap();
    cases.push(json!({"operation":"image","selection":selection,"key":"logo","alt":"Local logo","wire":model.wire(),"canonical":model.snapshot().unwrap().canonical(),"selected":change.selection}));
    let selection = change.selection;
    let change = model
        .insert_reference(&selection, "deal", "Opportunity")
        .unwrap();
    cases.push(json!({"operation":"reference","selection":selection,"key":"deal","label":"Opportunity","wire":model.wire(),"canonical":model.snapshot().unwrap().canonical(),"selected":change.selection}));
    let selection = change.selection;
    let change = model.delete(&selection, true).unwrap();
    cases.push(json!({"operation":"remove","selection":selection,"backward":true,"wire":model.wire(),"canonical":model.snapshot().unwrap().canonical(),"selected":change.selection}));
    let position = change.selection.anchor;
    let change = model.insert_table(&position, 2, 2).unwrap();
    cases.push(json!({"operation":"table","position":position,"rows":2,"columns":2,"wire":model.wire(),"canonical":model.snapshot().unwrap().canonical(),"selected":change.selection}));
    let mut position = change.selection.anchor;
    for (command, name) in [
        (TableCommand::AddRowAfter, "add_row_after"),
        (TableCommand::AddColumnAfter, "add_column_after"),
        (TableCommand::DeleteRow, "delete_row"),
        (TableCommand::DeleteColumn, "delete_column"),
        (TableCommand::DeleteTable, "delete_table"),
    ] {
        let change = model.table_command(&position, command).unwrap();
        cases.push(json!({"operation":"table_command","position":position,"command":name,"wire":model.wire(),"canonical":model.snapshot().unwrap().canonical(),"selected":change.selection}));
        position = change.selection.anchor;
    }
    let mut artifacts =
        fixture::compile("<p>Structured visual editing</p>", Profile::Uix1).unwrap();
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.editorTest={createDocumentEditorModel,createDocumentEditorDom,createDocumentProcessor};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        &format!(
            r#"
      const tick=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){{for(let i=0;i<250;i++){{if(f())return;await tick();}}throw Error(m);}}
      await until(()=>document.documentElement.dataset.ready==='true','runtime');
      const policy={{allowsExternal:()=>false,allowsRoute:()=>false}},processor=editorTest.createDocumentProcessor(policy);
      let model=editorTest.createDocumentEditorModel(processor.decode({raw}),policy);
      for(const [i,c]of {cases}.entries()){{const result=({{text:()=>model.insertText(c.selection,c.text),mark:()=>model.mark(c.selection,c.mark,null),block:()=>model.block(c.position,c.kind,c.level),paragraph:()=>model.paragraph(c.selection),container:()=>model.container(c.position,c.kind),image:()=>model.image(c.selection,c.key,c.alt),reference:()=>model.reference(c.selection,c.key,c.label),remove:()=>model.remove(c.selection,c.backward),table:()=>model.insertTable(c.position,c.rows,c.columns),table_command:()=>model.tableCommand(c.position,c.command)}})[c.operation]();
        expect(JSON.stringify(result.selection)===JSON.stringify(c.selected),'selection parity '+i);
        expect(model.snapshot().canonical===c.canonical,'immutable snapshot parity '+i);
        expect(JSON.stringify(model.wire().nodes.map(n=>[n.id,n.content.tag]))===JSON.stringify(c.wire.nodes.map(n=>[n.id,n.content.tag])),'stable node IDs '+i);
      }}
      model=editorTest.createDocumentEditorModel(processor.parse('Hello 😀','markdown').document,policy);
      const root=document.createElement('section'),bold=document.createElement('button'),save=document.createElement('button');bold.textContent='Bold';save.textContent='Save';document.body.append(bold,save,root);
      const style=Object.fromEntries(['root','paragraph','heading','list','table','cell','code','image','reference','selection'].map(k=>[k,''])),resolution={{references:new Map()}};
      let editor,saved=null,commands=0;const present=s=>editor.present(model.wire(),style,resolution,s);
      editor=editorTest.createDocumentEditorDom(root,{{current:()=>true,rejected:e=>{{throw e;}},selection:()=>{{}},flush:()=>{{}},paste:()=>{{}},restoreModel:()=>present(null),
        transact(command,selection){{commands++;expect(command.tag==='insert_text','native typed command');return model.insertText(selection,command.value.text);}},
        apply(change){{if(change.text_patch)editor.patchText(change.text_patch.id,change.text_patch.text,change.selection);else present(change.selection);}} }});
      present(null);editor.activate();editor.editable(true);editor.surface.focus();const id=model.first().id;editor.restore({{anchor:{{id,offset:7}},focus:{{id,offset:7}}}});
      document.documentElement.dataset.testType='!';await until(()=>!document.documentElement.dataset.testType,'native typing');expect(commands===1&&editor.surface.textContent==='Hello 😀!','persistent model drives live visual content');
      editor.restore({{anchor:{{id,offset:0}},focus:{{id,offset:5}}}});bold.addEventListener('click',()=>{{const change=model.mark(editor.selection(),'strong',null);present(change.selection);}});bold.click();expect(editor.surface.querySelector('strong').textContent==='Hello','visual formatting command');
      save.addEventListener('click',()=>{{saved=processor.export(model.snapshot(),'markdown');}});save.click();expect(saved.includes('**Hello**'),'explicit save produces readable Markdown');
      model=editorTest.createDocumentEditorModel(processor.parse(saved,'markdown').document,policy);present(null);expect(editor.surface.textContent==='Hello 😀!'&&editor.surface.querySelector('strong'),'save/reload preserves formatted content');
      editor.dispose();
    "#,
            raw = serde_json::to_string(document.canonical()).unwrap(),
            cases = serde_json::to_string(&cases).unwrap()
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_editor_native_surface_unicode_composition_and_retirement() {
    let mut artifacts = fixture::compile("<p>Editor surface mechanics</p>", Profile::Uix1).unwrap();
    let js = artifacts.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.editorDomTest=createDocumentEditorDom;\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        artifacts,
        r#"
      const tick=()=>new Promise(r=>setTimeout(r,20));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await tick();}throw Error(m);}
      await until(()=>document.documentElement.dataset.ready==='true','runtime');
      const root=document.createElement('section');document.body.append(root);let calls=0,current=true,last=null,rejected=0;
      let wire={version:1,root:'root',nodes:[{id:'root',content:{tag:'document',value:{children:['p']}}},{id:'p',content:{tag:'paragraph',value:{children:['text']}}},{id:'text',content:{tag:'text',value:{text:'Hello 😀',marks:[{tag:'strong',value:null}]}}}]};
      const style=Object.fromEntries(['root','paragraph','heading','list','table','cell','code','image','reference','selection'].map(k=>[k,''])),resolution={references:new Map()};
      let editor;const present=selected=>editor.present(wire,style,resolution,selected);
      editor=editorDomTest(root,{current:()=>current,rejected:()=>rejected++,selection:()=>{},flush:()=>{},paste:()=>{},restoreModel:()=>present(null),
       transact(command,selection){calls++;last={command,selection};if(command.tag!=='insert_text')throw Error('unsupported_context');const chars=Array.from(wire.nodes[2].content.value.text),from=selection.anchor.offset,to=selection.focus.offset;chars.splice(Math.min(from,to),Math.abs(to-from),...Array.from(command.value.text));wire.nodes[2].content.value.text=chars.join('');const offset=Math.min(from,to)+Array.from(command.value.text).length;return {anchor:{id:'text',offset},focus:{id:'text',offset}};},
       apply:present});
      present(null);editor.activate();editor.editable(true);editor.surface.focus();editor.restore({anchor:{id:'text',offset:7},focus:{id:'text',offset:7}});
      expect(editor.surface.querySelector('strong').textContent==='Hello 😀','formatted visual content without Markdown source');
      document.documentElement.dataset.testType='!';await until(()=>!document.documentElement.dataset.testType,'native text entry');
      expect(calls===1&&editor.surface.textContent==='Hello 😀!','native beforeinput produces typed edit');expect(last.selection.anchor.offset===7,'UTF16 selection maps to Unicode scalar offset');
      const text=editor.surface.querySelector('strong').firstChild;document.getSelection().setBaseAndExtent(text,7,text,7);expect(editor.selection()===null,'half surrogate selection rejected');
      editor.restore({anchor:{id:'text',offset:8},focus:{id:'text',offset:8}});
      editor.surface.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
      editor.surface.dispatchEvent(new InputEvent('beforeinput',{bubbles:true,cancelable:true,inputType:'insertCompositionText',data:'仮',isComposing:true}));
      expect(calls===1&&editor.composing(),'composition is local until terminal commit');
      editor.surface.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true,data:'日本'}));expect(calls===2&&editor.surface.textContent==='Hello 😀!日本','one structured IME commit');
      editor.surface.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));editor.editable(false);editor.surface.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true,data:'discard'}));expect(calls===2&&!editor.composing(),'readonly transition retires composition');
      editor.editable(true);current=false;const event=new InputEvent('beforeinput',{bubbles:true,cancelable:true,inputType:'insertText',data:'stale'});editor.surface.dispatchEvent(event);expect(event.defaultPrevented&&calls===2,'stale owner cannot edit');
      const detached=editor.surface;editor.dispose();detached.dispatchEvent(new InputEvent('beforeinput',{bubbles:true,cancelable:true,inputType:'insertText',data:'retired'}));expect(calls===2&&detached.textContent==='','retirement removes listeners and text');expect(rejected===0,'admitted operations need no fallback');
    "#,
    );
}
