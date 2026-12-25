use super::{
    drag_engine_fixture, optional_types_fixture, run_browser, runtime_regressions_fixture,
};
use wodget::{artifacts::Artifacts, check::Policy, compile};

fn inspect_drag(mut out: Artifacts, hold_frames: bool) -> Artifacts {
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js=js.replacen(marker,"globalThis.dragTest={stats:dragStats,surfaces:dragSurfaces,session:()=>dragSession};\ntry{\n for(const d of Object.values(program.data))",1);
    if hold_frames {
        // Keep real native input, but deterministically hold only the drag RAF.
        // This recreates a move/up sequence before the next selection frame.
        let frame = "requestAnimationFrame(t=>dragFrame(s,t))";
        assert!(js.contains(frame));
        *js = js.replace(frame, "globalThis.dragTestFrame(t=>dragFrame(s,t))");
    }
    out
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_optional_declared_types_render_and_deliver_without_coercion() {
    run_browser(
        compile(
            optional_types_fixture::SOURCE,
            &optional_types_fixture::policy(),
        )
        .unwrap(),
        r#"
expect(document.querySelector('.derived').textContent==='true:1:false','declared derive types');
expect(document.querySelector('.functions').textContent==='1:9:0','function parameter types');
expect(document.querySelector('.item').textContent==='1','widened list element');
const buttons=document.querySelectorAll('.value');expect([...buttons].map(b=>b.textContent).join(',')==='1,9,1','nested component prop types');
buttons[0].click();expect(document.querySelector('.selected').textContent==='1','present output');
buttons[1].click();expect(document.querySelector('.selected').textContent==='9','null output');
document.querySelector('.clear').click();expect(document.querySelector('.slot').textContent==='9'&&buttons[2].textContent==='9','caller slot and reactive optional prop');
buttons[2].click();expect(document.querySelector('.selected').textContent==='9'&&!document.querySelector('[data-runtime-error]'),'no coercion runtime failure');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_dialog_native_escape_dispatches_the_cancel_action() {
    let policy:wodget::check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"value":"number"}}},"capabilities":{"publish":{"store":"out","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]}}}"#).unwrap();
    let source = r#"app "Modal flow" {layout workspace;data out{value:number=0;}capability publish writes out.value;
actor main{uses publish;state visible:bool=true;action send(){invoke publish(1);}view{<dialog open={visible} aria-label="Dismiss" on:cancel={send()}><p>Escape</p></dialog>}}}"#;
    // The label veto retired here was not presentation only. With `visible`
    // private the label-era compiler reported `(main, state:visible) ->
    // (main, publish) -> out.value`, a control dependency through the action
    // `send` (F1, invoke delivery into a capability). This program has no
    // named input, so no rule is stated here; the contract successor is
    // `dialogs::dialog_open_controls_constant_handlers_descendants_and_nested_dialogs`,
    // whose first case is this dialog gated by a named input. The native
    // Escape delivery is kept here.
    run_browser(
        compile(source, &policy).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));document.documentElement.dataset.testKey='Escape';
for(let i=0;i<180&&document.documentElement.dataset.testKey;i++)await pause(20);
expect(!document.documentElement.dataset.testKey&&program.data.out.fields.value.value===1,'modal Escape remains supported');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_drag_release_flushes_pending_position_without_a_frame() {
    let source = drag_engine_fixture::SOURCE
        .replace("state count:number", "state target_snapshot:text=\"two\";state count:number")
        .replace("action hide()", "action change_target(){set target_snapshot=\"replacement\";}action hide()")
        .replace("<button class=\"hide\"", "<button class=\"change-target\" on:click={change_target()}>Change target</button><button class=\"hide\"")
        .replace("drag:value={\"two\"}", "drag:value={target_snapshot}");
    run_browser(
        inspect_drag(
            compile(&source, &drag_engine_fixture::policy()).unwrap(),
            true,
        ),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<180;i++){if(f())return;await pause(20);}throw Error(m);};
const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'native pointer');};
let frames=[];globalThis.dragTestFrame=fn=>{frames.push(fn);return requestAnimationFrame(()=>{});};
const source=document.querySelector('.source'),one=document.querySelector('.one'),two=document.querySelector('.two'),center=el=>{const b=el.getBoundingClientRect();return [b.left+b.width/2,b.top+b.height/2];};
// No hit-test has run: release at the exact coordinates of the last move.
await pointer('down',...center(source));await pointer('move',...center(two));expect(dragTest.session().selectionPending&&dragTest.session().target===null,'selection waiting for frame');
await pointer('up',...center(two));expect(document.querySelector('.last').textContent==='first:two'&&document.querySelector('.count').textContent==='1','release flushes initial target');
frames=[];await pointer('down',...center(source));await pointer('move',...center(one));frames.shift()(performance.now());expect(dragTest.session().target.el===one,'previous target selected');
await pointer('move',...center(two));expect(dragTest.session().target.el===one,'next frame held');await pointer('up',...center(two));expect(document.querySelector('.last').textContent==='first:two'&&document.querySelector('.count').textContent==='2','release does not deliver previous target');
frames=[];await pointer('down',...center(source));await pointer('move',...center(two));frames.shift()(performance.now());
const shifted=center(two);shifted[0]+=5;await pointer('move',...shifted);document.querySelector('.change-target').click();await pointer('up',...shifted);expect(document.querySelector('.count').textContent==='2','release flush cannot re-admit a revision-invalidated selection');
// Pending movement is not permission to deliver a changed source or denied target.
frames=[];await pointer('down',...center(source));await pointer('move',...center(two));document.querySelector('.change').click();await pointer('up',...center(two));expect(document.querySelector('.count').textContent==='2','source revision still cancels');
frames=[];await pointer('down',...center(source));await pointer('move',...center(two));document.querySelector('.deny').click();await pointer('up',...center(two));expect(document.querySelector('.count').textContent==='2'&&!document.querySelector('[data-runtime-error]'),'acceptance revision still checked');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_drag_spacing_motion_refreshes_midpoints_and_release_geometry() {
    let source=drag_engine_fixture::SOURCE
        .replace("placement container;","placement insert;")
        .replace("destination:text)","destination:text,placement:InsertPlacement)")
        .replace("set last=item+\":\"+destination;","set last=value_or(placement.before,\"end\");")
        .replace("style {","style {.anchor{display:block;height:80px;width:100px;} .anchor.a{margin-top:0;transition:margin-top 2s linear;} .anchor.a.shifted{margin-top:-160px;}")
        .replace("min-height:150px;","min-height:450px;")
        .replace("state count:number", "state shifted:bool=false;action shift(){set shifted=true;}state count:number")
        .replace("<button class=\"hide\"", "<button class=\"shift\" on:click={shift()}>Shift</button><button class=\"hide\"")
        .replace("<button class=\"after\">Next focus</button>",r#"<button class="after">Next focus</button><button class={if shifted then "anchor a shifted" else "anchor a"} drag:source={transfer} drag:key={"a"} drag:value={"a"} drag:label={"A"}>A</button><button class="anchor b" drag:source={transfer} drag:key={"b"} drag:value={"b"} drag:label={"B"}>B</button><button class="anchor c" drag:source={transfer} drag:key={"c"} drag:value={"c"} drag:label={"C"}>C</button>"#);
    run_browser(
        inspect_drag(
            compile(&source, &drag_engine_fixture::policy()).unwrap(),
            true,
        ),
        r#"
      const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<180;i++){if(f())return;await pause(20);}throw Error(m);};
      const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'native pointer');};
      let frames=[];globalThis.dragTestFrame=fn=>{frames.push(fn);return requestAnimationFrame(()=>{});};
      const frame=()=>{expect(frames.length>0,'queued drag frame');frames.shift()(performance.now());};
      const source=document.querySelector('.source'),anchor=document.querySelector('.a'),start=source.getBoundingClientRect(),target=anchor.getBoundingClientRect(),x=target.left+30,y=target.top+20;
      await pointer('down',start.left+10,start.top+10);await pointer('move',x,y);frame();expect(dragTest.session().before.key==='a','initial anchor');
      document.querySelector('.shift').click();const animation=anchor.getAnimations()[0];expect(animation&&animation.transitionProperty==='margin-top','author spacing transition');animation.pause();animation.currentTime=0;frame();
      const measurements=dragTest.stats.measurements,oldWidth=target.width,oldHeight=target.height;
      animation.currentTime=1000;const midpoint=anchor.getBoundingClientRect();expect(midpoint.width===oldWidth&&midpoint.height===oldHeight&&midpoint.top<target.top-70,'anchor moves without resizing');
      frame();expect(dragTest.stats.measurements>measurements&&dragTest.session().before.key==='b','frame refreshes moving midpoint');
      // Change the position again with no drag frame; release must measure it.
      animation.currentTime=2000;expect(dragTest.session().before.key==='b','previous selection retained until release');
      await pointer('up',x,y);expect(document.querySelector('.last').textContent==='c'&&document.querySelector('.count').textContent==='1','release uses current final geometry');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_drag_ancestor_and_document_scroll_refresh_insertion_geometry() {
    let source=drag_engine_fixture::SOURCE
        .replace("placement container;","placement insert;")
        .replace("destination:text)","destination:text,placement:InsertPlacement)")
        .replace("set last=item+\":\"+destination;","set last=value_or(placement.before,\"end\");")
        .replace("style {","style {.outer{height:350px;overflow:auto;} .space{height:80px;} .tail{height:2200px;} .anchor{display:block;height:80px;width:100px;}")
        .replace("min-height:150px;","min-height:450px;")
        .replace("{#if visible}<div class=\"surface\"","{#if visible}<div class=\"outer\"><div class=\"space\"></div><div class=\"surface\"")
        .replace("</div>{/if}","</div></div><div class=\"tail\"></div>{/if}")
        .replace("<button class=\"after\">Next focus</button>",r#"<button class="after">Next focus</button><button class="anchor a" drag:source={transfer} drag:key={"a"} drag:value={"a"} drag:label={"A"}>A</button><button class="anchor b" drag:source={transfer} drag:key={"b"} drag:value={"b"} drag:label={"B"}>B</button><button class="anchor c" drag:source={transfer} drag:key={"c"} drag:value={"c"} drag:label={"C"}>C</button>"#);
    run_browser(
        inspect_drag(
            compile(&source, &drag_engine_fixture::policy()).unwrap(),
            false,
        ),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<180;i++){if(f())return;await pause(20);}throw Error(m);};
const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'native pointer');};
const outer=document.querySelector('.outer'),surface=[...dragTest.surfaces][0],source=document.querySelector('.source'),anchor=document.querySelector('.a');
for(const mode of ['ancestor','document']){
 window.scrollTo(0,0);outer.scrollTop=0;await pause(80);
 const start=source.getBoundingClientRect(),target=anchor.getBoundingClientRect(),x=target.left+30,y=target.top+20;
 await pointer('down',start.left+10,start.top+10);await pointer('move',x,y);await until(()=>dragTest.session()?.before?.key==='a','initial insertion');
 const before=dragTest.stats.measurements;
 if(mode==='ancestor')outer.scrollTop=70;else window.scrollTo(0,70);
 await until(()=>dragTest.stats.measurements>before,'outer scroll invalidates cached viewport rectangles');
 const rows=[...document.querySelectorAll('.anchor')],expected=rows.find(el=>{const b=el.getBoundingClientRect();return y<b.top+b.height/2;})?.dataset.dragSource||'end';
 expect(expected!=='a','scroll changes expected anchor');await until(()=>(dragTest.session()?.before?.key||'end')===expected,'anchor follows new midpoint');
 await pointer('up',x,y);expect(document.querySelector('.last').textContent===expected,mode+' delivers current placement');
}
document.querySelector('.hide').click();expect(!surface.live&&surface.controller.signal.aborted,'outer listeners owned by disposed surface');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_drag_nested_modal_uses_source_owner_and_cleans_up() {
    let source=drag_engine_fixture::SOURCE
        .replace("state count:number","state inner:bool=true;state count:number")
        .replace("action hide(){set visible=false;}","action hide(){set visible=false;}action close_inner(){set inner=false;}")
        .replace("<div class=\"surface\" drag:surface", "<dialog class=\"outer-modal\" open={visible} aria-label=\"Outer\"><dialog class=\"inner-modal\" open={inner} aria-label=\"Inner\"><button class=\"close-inner\" on:click={close_inner()}>Close inner</button><div class=\"surface\" drag:surface")
        .replace("</div>{/if}","</div></dialog></dialog>{/if}");
    run_browser(
        inspect_drag(
            compile(&source, &drag_engine_fixture::policy()).unwrap(),
            false,
        ),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<180;i++){if(f())return;await pause(20);}throw Error(m);};
const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'native pointer');};
const inner=document.querySelector('.inner-modal'),outer=document.querySelector('.outer-modal'),source=document.querySelector('.source');expect(inner.matches(':modal')&&outer.matches(':modal'),'nested modal stack open');
let b=source.getBoundingClientRect();await pointer('down',b.left+8,b.top+8);await pointer('move',b.left+30,b.top+20);
expect(dragOverlay('.lab-drag-overlay').getRootNode().host.closest('dialog')===inner,'preview in active inner modal');expect(dragOverlay('.lab-drag-status').getRootNode().host.closest('dialog')===inner,'announcement in source owning modal');
document.querySelector('.close-inner').click();expect(!dragTest.session()&&!dragOverlay('.lab-drag-overlay'),'closing inner cancels and removes preview');await pointer('up',b.left+30,b.top+20);
await until(()=>!dragOverlay('.lab-drag-status'),'inactive modal status expires');expect(outer.matches(':modal')&&!inner.open&&document.querySelector('.count').textContent==='0','no stale delivery into outer context');
document.querySelector('.hide').click();expect(!document.querySelector('.lab-drag-layer')&&!document.querySelector('[data-runtime-error]'),'owned layers disposed');
"#,
    );
}

fn inspect_runtime(mut out: Artifacts) -> Artifacts {
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "const apiFor=a=>";
    assert!(js.contains(marker));
    *js = js.replacen(
        marker,
        "globalThis.runtimeTest={program,actors,dispatch,wireParse,wireDecode,wireEncode,get host(){return host;}};\nconst apiFor=a=>",
        1,
    );
    out
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_derives_follow_resource_commands_and_text_refusal_is_reported() {
    run_browser(
        inspect_runtime(
            compile(
                runtime_regressions_fixture::SOURCE,
                &runtime_regressions_fixture::policy(),
            )
            .unwrap(),
        ),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));const until=async(f,m)=>{for(let i=0;i<180;i++){if(f())return;await pause(20);}throw Error(m);};
const q=s=>document.querySelector(s),text=s=>q(s).textContent;
const input=q('.name'),type=v=>{input.value=v;input.dispatchEvent(new Event('input',{bubbles:true}));};
const quiet=text('.status');type('synthetic');await until(()=>text('.echo')==='synthetic','accepted text publishes');expect(text('.status')===quiet,'accepted text is quiet');
const wide='\u{1F600}'.repeat(1100);expect(wide.length<=input.maxLength&&new TextEncoder().encode(wide).length>4096,'draft fits the control and exceeds the byte bound');
type(wide);await until(()=>text('.status')==='Input rejected: INPUT_REJECTED','text refused for its byte length is reported');
expect(text('.echo')==='synthetic'&&input.value===wide,'refused text leaves state unchanged and keeps the draft');
const held=[];window.fetch=(url,init)=>new Promise(resolve=>held.push({resolve,signal:init.signal}));
q('.again').click();await until(()=>held.length>0,'read issued');
await until(()=>text('.seen')==='pending','derive read after refresh observes the read it started');
q('.stop').click();await until(()=>held.every(h=>h.signal.aborted),'cancel reaches the request');
await until(()=>text('.seen')==='settled','derive read after cancel observes the cancelled resource');
"#,
    );
}

/// The accepted and refused cases are the ones `tests/compiler.rs` holds the
/// Rust codec to, so the two codecs answer the same wire text the same way.
#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_wire_codec_matches_rust_for_inherited_type_names_and_unions() {
    let accepted = serde_json::to_string(&runtime_regressions_fixture::wire_accepted()).unwrap();
    let rejected = serde_json::to_string(runtime_regressions_fixture::SHAPE_REJECTED).unwrap();
    run_browser(
        inspect_runtime(
            compile(
                runtime_regressions_fixture::SOURCE,
                &runtime_regressions_fixture::policy(),
            )
            .unwrap(),
        ),
        &format!(
            r#"
const {{program,wireParse,wireDecode,wireEncode}}=runtimeTest,refuses=f=>{{try{{f();return false;}}catch{{return true;}}}};
for(const table of ['records','scalars','unions'])expect(Object.getPrototypeOf(program[table])===null,'type table holds declared names only: '+table);
for(const [name,raw,canonical] of {accepted}){{const t={{record:name}};expect(wireEncode(wireDecode(wireParse(raw),t),t)===canonical,'accepted wire text round trips: '+raw);}}
for(const raw of {rejected})expect(refuses(()=>wireDecode(wireParse(raw),{{record:'Shape'}})),'refused union wire text: '+raw);
for(const name of ['toString','hasOwnProperty','isPrototypeOf'])expect(refuses(()=>wireDecode(wireParse('{{}}'),{{record:name}}))&&refuses(()=>wireEncode({{}},{{record:name}})),'inherited name is not a declared type: '+name);
"#
        ),
    );
}

/// No admitted source is known to queue a job that throws while starting, so
/// the fault is injected through the host admission receipt.
#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_queued_action_that_cannot_start_is_refused_without_stranding_the_queue() {
    let policy: Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":["hold"]}},"operations":{"hold":{"kind":"mutation","input":"number","output":"number","binding":"hold"}},"providers":{"hold":{"transport":"json","path":"/demo-api/hold"}}}"#).unwrap();
    let source = r#"app "Queue refusal"{layout workspace;capability hold mutation(number)->number;
 actor main{uses hold;state count:number=0;
  action receive(v:number) concurrency queue lifetime actor {await hold(v);set count=count+1;}
  view{<button on:click={receive(1)}>Go</button><p class="count">{count}</p><p class="status" data-runtime-status="true"></p>}}}"#;
    run_browser(
        inspect_runtime(compile(source, &policy).unwrap()),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));const until=async(f,m)=>{for(let i=0;i<180;i++){if(f())return;await pause(20);}throw Error(m);};
const replies=[];window.fetch=()=>new Promise(resolve=>replies.push(()=>resolve(new Response('1',{status:200,headers:{'Content-Type':'application/json'}}))));
const {actors,dispatch}=runtimeTest,a=actors.get('main');
const first=dispatch(a,'receive',[1]);await until(()=>replies.length===1,'first execution issued');
const owner={scope:{executions:new Set()},admissionOnly:true,current:()=>true,admitted(){throw Object.assign(new Error('refused'),{code:'TEST_REFUSED'});}};
const second=dispatch(a,'receive',[2],false,owner),third=dispatch(a,'receive',[3]);
expect(a.actions.receive.queue.length===2,'two jobs wait behind the active execution');
replies.shift()();await first;
expect(await Promise.race([second,pause(1000).then(()=>'stranded')])===false,'job that cannot start receives an answer');
expect(document.querySelector('.status').textContent==='Rejected: TEST_REFUSED','refusal is reported');
await until(()=>replies.length===1,'job behind the refusal starts');replies.shift()();await third;
await until(()=>document.querySelector('.count').textContent==='2','job behind the refusal completes');
expect(a.actions.receive.queue.length===0&&!a.actions.receive.pending,'queue drained');
"#,
    );
}

/// A host completion callback that throws after an asynchronous action has
/// finished its body must not leave the execution active: the caller is
/// answered, the fault is reported and the job queued behind it runs. A
/// failure callback that throws propagates to its caller, and the job queued
/// behind it still runs. No shipped host callback is known to throw; both
/// faults are injected.
#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_completion_callback_fault_retires_the_execution_and_drains_the_queue() {
    let policy: Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":["hold"]}},"operations":{"hold":{"kind":"mutation","input":"number","output":"number","binding":"hold"}},"providers":{"hold":{"transport":"json","path":"/demo-api/hold"}}}"#).unwrap();
    let source = r#"app "Completion fault"{layout workspace;capability hold mutation(number)->number;
 actor main{uses hold;state count:number=0;
  action receive(v:number) concurrency queue lifetime actor {await hold(v);set count=count+1;}
  view{<button on:click={receive(1)}>Go</button><p class="count">{count}</p><p class="status" data-runtime-status="true"></p>}}}"#;
    run_browser(
        inspect_runtime(compile(source, &policy).unwrap()),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));const until=async(f,m)=>{for(let i=0;i<180;i++){if(f())return;await pause(20);}throw Error(m);};
const replies=[];window.fetch=()=>new Promise((resolve,reject)=>replies.push(ok=>ok===false?reject(new TypeError('offline')):resolve(new Response('1',{status:200,headers:{'Content-Type':'application/json'}}))));
const {actors,dispatch,host}=runtimeTest,a=actors.get('main'),state=a.actions.receive;
const first=dispatch(a,'receive',[1]);await until(()=>replies.length===1,'first execution issued');
const second=dispatch(a,'receive',[2]);expect(state.queue.length===1,'one job waits behind the active execution');
const complete=host.actionComplete;let faults=0;
host.actionComplete=(...args)=>{host.actionComplete=complete;faults++;throw Object.assign(new Error('completion'),{code:'TEST_COMPLETION'});};
replies.shift()();
const answer=await Promise.race([first.then(v=>v,e=>'escaped '+e?.code),pause(1000).then(()=>'unanswered')]);
expect(faults===1,'completion callback faulted once');
expect(answer===false,'faulted completion answers its caller as a failed action: '+answer);
expect(document.querySelector('.status').textContent==='Rejected: TEST_COMPLETION','completion fault is reported');
await until(()=>replies.length===1,'job behind the faulted completion starts');replies.shift()();
expect(await Promise.race([second,pause(1000).then(()=>'stranded')])===true,'job behind the faulted completion completes');
expect(state.active.size===0&&state.queue.length===0&&!state.pending,'no execution is left active');
const third=dispatch(a,'receive',[3]);await until(()=>replies.length===1,'third execution issued');
const fourth=dispatch(a,'receive',[4]);expect(state.queue.length===1,'one job waits behind the failing execution');
const rejected=host.rejected;let reports=0;
host.rejected=(...args)=>{host.rejected=rejected;reports++;throw Object.assign(new Error('report'),{code:'TEST_REPORT'});};
replies.shift()(false);
const outcome=await Promise.race([third.then(v=>'answered '+v,e=>'escaped '+e?.code),pause(1000).then(()=>'unanswered')]);
expect(reports===1,'failure callback faulted once');
expect(outcome==='escaped TEST_REPORT','failure callback fault reaches its caller: '+outcome);
await until(()=>replies.length===1,'job behind the faulted failure report starts');replies.shift()();
expect(await Promise.race([fourth,pause(1000).then(()=>'stranded')])===true,'job behind the faulted failure report completes');
expect(state.active.size===0&&state.queue.length===0&&!state.pending,'no execution is left active after a faulted failure report');
expect(document.querySelector('.count').textContent==='3','the three bodies that ran to their end committed, including the one whose completion callback faulted: '+document.querySelector('.count').textContent);
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_standalone_classic_web_implicit_slots_and_shared_render_budget() {
    let policy: Policy = serde_json::from_str(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"panel":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let source = r#"app "ImplicitSlots" {
  layout workspace;
  actor panel {
    state label: text = "Ready";
    state items: list<number> = [1, 2];
    action bump() { set label = "Updated"; }
    action grow() { set items = [1, 2, 3, 4]; }
    view in slot_a {
      <button class="bump" on:click={bump()}>{label}</button>
      <button class="grow" on:click={grow()}>Grow</button>
      {#each items as n key n}<span class="a-item">{n}</span>{/each}
    }
    view in slot_b {
      <p class="mirror">{label}</p>
      {#each items as n key n}<span class="b-item">{n}</span>{/each}
    }
  }
}"#;
    let mut limits = wodget::limits::CompilerLimits::default();
    // Each surface with 4 items uses ~10 values individually (<= 15), but across
    // both surfaces combined exceeds 15 and must trip the shared actor budget.
    limits.set("render_values", 15).unwrap();
    let program = limits.run(|| wodget::parser::parse(source)).unwrap();
    let checked = limits
        .run(|| wodget::check::check(&program, &policy))
        .unwrap();
    let out = wodget::web::emit(&checked);
    run_browser(
        out,
        r#"
expect(!document.querySelector('[data-runtime-error]'),'standalone named views without static layout mount without SURFACE_MISSING');
expect(document.querySelector('[data-wodget-slot="slot_a"] .bump')?.textContent==='Ready','implicit slot_a mounted');
expect(document.querySelector('[data-wodget-slot="slot_b"] .mirror')?.textContent==='Ready','implicit slot_b mounted');
document.querySelector('[data-wodget-slot="slot_a"] .bump').click();
expect(document.querySelector('[data-wodget-slot="slot_a"] .bump').textContent==='Updated','slot_a updated');
expect(document.querySelector('[data-wodget-slot="slot_b"] .mirror').textContent==='Updated','slot_b updated');
document.querySelector('[data-wodget-slot="slot_a"] .grow').click();
expect(!!document.querySelector('[data-runtime-error]'),'shared render_values budget rejects combined multi-surface overflow');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn regression_multi_surface_document_retention_preserves_first_surface() {
    let policy: Policy = serde_json::from_str(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"panel":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let source = r#"app "MultiSurfaceRetention" {
  layout workspace {
    <main>
      <actor-slot name="first" />
      <actor-slot name="second" />
    </main>
  }
  actor panel {
    state doc: option<doc_text> = null;
    view in first { <textarea class="first-slot" bind:value={doc}></textarea> }
    view in second { <p class="second-slot">plain</p> }
  }
}"#;
    let program = wodget::parser::parse(source).unwrap();
    let checked =
        wodget::check::check_profile(&program, &policy, wodget::web::profile::Profile::Uix1)
            .unwrap();
    let mut out = wodget::web::emit(&checked);
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js = js.replacen(
        marker,
        "globalThis.retainTest={actors,contentFromText,contentRelease,contentRoots,contentCheck,refreshSurfaces};\ntry{\n for(const d of Object.values(program.data))",
        1,
    );
    run_browser(
        out,
        r#"
const a=retainTest.actors.get('panel');
const temp={};
const branded=retainTest.contentFromText(a,temp,'hello from first surface');
// Place branded doc_text in surface 0 while surface 1 has only plain text.
a.config.state.doc.value=branded;
retainTest.refreshSurfaces(a);
expect(document.querySelector('.first-slot')?.value==='hello from first surface','first surface rendered branded doc_text');
// Clear state and release temp so ONLY the actor view holder (transferred from preparation) retains `branded`.
a.config.state.doc.value=null;
retainTest.contentRelease(a,temp);
const retainedEntry=retainTest.contentRoots.get(a);
expect(!!retainedEntry,'actor view holder retains document root across surfaces');
expect(retainTest.contentCheck(a,branded,'doc_text')===branded,'document from first surface remains retained after second surface renders');
"#,
    );
}
