#[path = "plan_review.rs"]
pub(super) mod fixture;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn plan_review_annotation_versions_feedback_and_decision() {
    let mut out = fixture::output();
    let marker = "try{\n for(const d of Object.values(program.data))";
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen(marker,&format!(r#"globalThis.reviewCopies=[];globalThis.reviewApp={{actors,dispatch}};
Object.defineProperty(navigator,'clipboard',{{configurable:true,value:{{writeText(text){{reviewCopies.push(text);return Promise.resolve();}}}}}});
{marker}"#),1);
    let result = super::run_browser_observed(
        out,
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
async function trustedClick(button){button.scrollIntoView();await pause();const r=button.getBoundingClientRect();document.documentElement.dataset.testClick=JSON.stringify([r.x+r.width/2,r.y+r.height/2]);await until(()=>!document.documentElement.dataset.testClick,'trusted click delivered');}
async function trustedPointer(kind,x,y){document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'trusted pointer delivered');await pause();}
await until(()=>q('.review-document h1'),'initial immutable plan');
expect(q('.copy-feedback').disabled,'empty export disabled');
const root=q('.review-document'),paragraph=root.querySelector('p'),walker=document.createTreeWalker(paragraph,NodeFilter.SHOW_TEXT),text=walker.nextNode(),selection=document.getSelection();
const headingText=document.createTreeWalker(root.querySelector('h1'),NodeFilter.SHOW_TEXT).nextNode();
const gapActor=reviewApp.actors.get('main');
selection.setBaseAndExtent(headingText,headingText.length,text,0);paragraph.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));
await until(()=>gapActor.config.state.selected.value?.start.node!==undefined&&gapActor.config.state.selected.value.start.node!==gapActor.config.state.selected.value.end.node,'reader delivered the adjacent-block gap selection');
expect([...document.querySelectorAll('.ui-selection-toolbar button')].every(b=>b.disabled),'structural-only selection cannot create an invisible decoration');
await reviewApp.dispatch(gapActor,'selection_action',['delete']);await reviewApp.dispatch(gapActor,'selection_action',['comment']);
expect(!q('.review-comment')&&gapActor.config.state.pending.value===null&&!q('[data-runtime-error]'),'structural-only action guards preserve valid rendered state');
const wordRange=document.createRange();wordRange.setStart(text,7);wordRange.setEnd(text,10);const wordRect=wordRange.getBoundingClientRect(),wordY=wordRect.top+wordRect.height/2;
await trustedPointer('down',wordRect.left+0.5,wordY);await trustedPointer('move',wordRect.right-0.5,wordY);await trustedPointer('up',wordRect.right-0.5,wordY);
const tool=()=>[...document.querySelectorAll('.ui-selection-toolbar button')];
await until(()=>!tool()[0].disabled,'selection toolbar enabled');await trustedClick(tool()[0]);
await until(()=>q('.pending-quote').textContent==='the','captured comment range');const quotedRange=structuredClone(gapActor.config.state.pending.value);
selection.removeAllRanges();document.dispatchEvent(new Event('selectionchange'));
let input=q('.review-comments .ui-comment-composer textarea');input.value='Add validation detail';input.dispatchEvent(new Event('input',{bubbles:true}));
await until(()=>q('.version-two').disabled,'draft blocks accidental version retargeting');
expect(q('.overall').disabled,'draft blocks overall retargeting');q('.overall').click();
const selectionB=document.createTreeWalker(paragraph,NodeFilter.SHOW_TEXT).nextNode();selection.setBaseAndExtent(selectionB,0,selectionB,6);paragraph.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await pause();
expect(tool()[0].disabled,'draft blocks a different selected target');tool()[0].click();expect(q('.pending-quote').textContent==='the','draft retains original quote and range');
q('.review-comments .ui-comment-composer button').click();
await until(()=>q('.review-comment'),'comment saved through local capability');
expect(q('.review-document')===root&&root.querySelector('.review-highlight'),'comment decorates retained document');
root.querySelector('.review-highlight').scrollIntoView({block:'center'});await pause();const decorated=root.querySelector('.review-highlight').firstChild,subrange=document.createRange();subrange.setStart(decorated,0);subrange.setEnd(decorated,2);
const small=subrange.getBoundingClientRect(),sy=small.top+small.height/2;
await trustedPointer('down',small.left+0.1,sy);await trustedPointer('move',small.right-0.1,sy);decorated.parentElement.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,pointerId:99,isPrimary:false,button:0}));document.dispatchEvent(new PointerEvent('pointercancel',{bubbles:true,pointerId:99,isPrimary:false}));document.dispatchEvent(new PointerEvent('pointerup',{bubbles:true,pointerId:99,isPrimary:false}));await trustedPointer('up',small.right-0.1,sy);
expect(!q('.review-status').textContent.startsWith('Annotation '),'drag does not activate the full annotation even when Chromium collapses an in-span selection');
selection.setBaseAndExtent(decorated,0,decorated,2);decorated.parentElement.dispatchEvent(new PointerEvent('pointerup',{bubbles:true,isPrimary:true}));await until(()=>gapActor.config.state.quote.value==='th','partial decorated selection delivered');
decorated.parentElement.dispatchEvent(new MouseEvent('click',{bubbles:true,detail:1}));await pause();expect(gapActor.config.state.quote.value==='th','trailing click cannot replace a new selection');
const nextText=document.createTreeWalker(paragraph,NodeFilter.SHOW_TEXT).nextNode();selection.setBaseAndExtent(nextText,0,nextText,6);paragraph.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));
await until(()=>!tool()[1].disabled,'deletion action enabled');tool()[1].click();
await until(()=>document.querySelectorAll('.review-comment').length===2,'deletion saved');expect(root.querySelector('.review-deletion'),'deletion range decorated');
const allText=document.createTreeWalker(paragraph,NodeFilter.SHOW_TEXT);let tail;for(let node;(node=allText.nextNode());){if(node.data.includes('requirements'))tail=node;}
selection.setBaseAndExtent(tail,tail.data.indexOf('requirements'),tail,tail.length);paragraph.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await until(()=>!tool()[1].disabled,'second selection');
tool()[1].focus();document.documentElement.dataset.testKey='Enter';await until(()=>!document.documentElement.dataset.testKey,'keyboard toolbar activation');
await until(()=>document.querySelectorAll('.review-comment').length===3,'second deletion saved');
root.querySelector('.review-highlight').click();await until(()=>q('.review-status').textContent==='Annotation 1','activate original annotation');await until(()=>q('.annotation-detail')?.closest('[popover]').matches(':popover-open'),'annotation detail anchored to key');
expect(q('.annotation-detail p').textContent==='Add validation detail','detail shows stored comment');
expect(q('.annotation-detail textarea'),'comment editor is next to activated highlight');
const detailBox=q('.annotation-detail').closest('[popover]').getBoundingClientRect(),highlightBox=root.querySelector('.review-highlight').getBoundingClientRect();
expect(Math.abs(detailBox.top-highlightBox.bottom-4)<3||Math.abs(detailBox.bottom-highlightBox.top+4)<3,'detail placed at highlight');
q('.detail-close').click();await until(()=>q('.review-comments textarea'),'sidebar alternative restored');input=q('.review-comments textarea');
await until(()=>q('.pending-quote').textContent==='the','decoration activation restores matching quote');
const actor=reviewApp.actors.get('main');await reviewApp.dispatch(actor,'reader_event',[{tag:'SelectionRejected',value:{revision:'1',reason:'unsupported_position'}}]);
expect(actor.config.state.selected.value===null&&actor.config.state.quote.value===null&&tool()[0].disabled,'selection rejection clears range and quote together');
q('.overall').click();input.value='Overall plan looks useful';input.dispatchEvent(new Event('input',{bubbles:true}));await pause();q('.review-comments .ui-comment-composer button').click();
await until(()=>document.querySelectorAll('.review-comment').length===4,'overall comment saved');expect(![...document.querySelectorAll('.review-comment')].at(-1).querySelector('blockquote'),'overall comment has no fictional preview');
q('.compare').click();await until(()=>q('.review-diff ins'),'aligned diff presented');expect(q('.review-diff del').textContent==='Release immediately.','deleted text semantics');
q('.version-two').click();await until(()=>q('.review-document')?.textContent.includes('validation checklist'),'version two loaded');
expect(q('.review-document')!==root,'reader lifetime keyed by immutable version');expect(document.querySelectorAll('.review-comment').length===0&&!q('.review-highlight'),'old annotations not applied to new version');
q('.version-one').click();await until(()=>q('.review-document')?.textContent.includes('Release immediately.'),'version one restored');
await until(()=>document.querySelectorAll('.review-comment').length===4,'version one annotations restored');expect(q('.review-highlight')&&q('.review-deletion'),'saved range decorations restored');
q('.deny').click();await until(()=>q('.decision').textContent==='Version 1: changes requested','deny capability');
q('.approve').click();await until(()=>q('.decision').textContent==='Version 1: approved','approve capability');
await trustedClick(q('.copy-feedback'));
await until(()=>reviewCopies.length,'trusted copy feedback');expect(reviewCopies[0].includes('Add validation detail')&&reviewCopies[0].includes('Remove selected text')&&reviewCopies[0].includes('Overall plan looks useful'),'all feedback built by typed join');
expect(reviewCopies[0].includes('Quote: not applicable (whole document).'),'overall export explains no quotation');expect(reviewCopies[0].includes('| deletion | #2')&&reviewCopies[0].includes('| deletion | #3')&&reviewCopies[0].includes('Quote: Define')&&reviewCopies[0].includes('Quote: requirements.')&&reviewCopies[0].includes('Range: 1 /'),'deletions retain distinct identity quotes and anchors');
actor.config.state.pending.value=quotedRange;actor.config.state.pending_quote.value='q'.repeat(4096);await reviewApp.dispatch(actor,'submit',['b'.repeat(4096)]);await trustedClick(q('.copy-feedback'));await until(()=>reviewCopies.length===2,'large valid annotation exported');expect(reviewCopies[1].includes('q'.repeat(4096))&&reviewCopies[1].includes('b'.repeat(4096)),'4096-byte quote and body remain lossless');
expect(document.documentElement.scrollWidth<=innerWidth+2,'unbroken valid annotation text stays within the page width');
expect(getComputedStyle(q('.review-comment p')).whiteSpace==='pre-wrap'&&getComputedStyle(q('.review-comment blockquote')).overflowWrap==='anywhere','annotation rendering preserves line breaks and wraps long tokens');
const updateTimes=[];for(let i=0;i<98;i++){const before=performance.now();await reviewApp.dispatch(actor,'submit',['x'.repeat(4096)]);updateTimes.push(performance.now()-before);}
document.body.dataset.reviewTiming=JSON.stringify({annotations:103,body_bytes:4096,update_ms:updateTimes});
await trustedClick(q('.copy-feedback'));await until(()=>q('.review-status').textContent.startsWith('Feedback could not be exported.'),'aggregate overflow is an explicit operation failure');expect(reviewCopies.length===2&&!q('[data-runtime-error]')&&document.querySelectorAll('.review-comment').length===103,'overflow retains annotations and rendered UI without clipboard transfer');
"#,
    );
    let html = std::fs::read_to_string(result.join("result.html")).unwrap();
    println!(
        "review timing {}",
        html.split("data-review-timing=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .replace("&quot;", "\"")
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn plan_review_components_reused_for_messages_and_controlled_resize() {
    super::run_browser(
        fixture::message_output(),
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
const divider=q('.ui-split-divider'),width=()=>Number(q('.width').textContent);
expect(divider.getAttribute('role')==='separator'&&divider.getAttribute('aria-orientation')==='vertical','accessible focusable separator');
divider.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight',bubbles:true}));await until(()=>width()===440,'keyboard resize');
const pointer=(type,delta,buttons=1)=>{const r=divider.getBoundingClientRect();divider.dispatchEvent(new PointerEvent(type,{pointerId:1,button:0,buttons,clientX:r.left+delta,clientY:r.top+4,bubbles:true}));};
pointer('pointerdown',5);await pause();pointer('pointermove',65);await until(()=>width()===500,'pointer resize');pointer('pointerup',25,0);await until(()=>width()===520,'release flushes final position');
q('.refuse').click();await pause();pointer('pointerdown',5);await pause();pointer('pointermove',105);await pause();expect(width()===520,'parent may refuse controlled resize');pointer('pointerup',105,0);await pause();q('.refuse').click();await pause();pointer('pointermove',205);await pause();expect(width()===520,'refused gesture leaves no pending movement');
pointer('pointerdown',5);await pause();pointer('pointercancel',5,0);await pause();pointer('pointermove',45);await pause();expect(width()===520,'cancel ends gesture');
pointer('pointerdown',5);await pause();const cancelRect=divider.getBoundingClientRect();divider.dispatchEvent(new PointerEvent('pointercancel',{pointerId:2,buttons:0,clientX:cancelRect.left+5,clientY:cancelRect.top+4,bubbles:true}));await pause();pointer('pointermove',25);await until(()=>width()===540,'unrelated pointer cancellation does not end active gesture');pointer('pointerup',5,0);await pause();
pointer('pointerdown',5);await pause();q('.disable').click();await pause();pointer('pointermove',65);await pause();q('.disable').click();await pause();pointer('pointermove',85);await pause();expect(width()===540,'disabled gesture cancels without later movement');
let input=q('.ui-comment-composer textarea');input.value='Reusable message component';input.dispatchEvent(new Event('input',{bubbles:true}));await pause();q('.ui-comment-composer button').click();await until(()=>q('.saved').textContent==='Reusable message component','composer is reusable outside review');
input.focus();input.value='😀'.repeat(1100);input.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>input.getAttribute('aria-invalid')==='true','reused composer rejects oversized empty-model draft');
q('.ui-selection-toolbar button').click();await until(()=>q('.ui-comment-composer textarea')!==input,'Clear explicitly resets the component lifetime even when model was empty');
expect(q('.ui-comment-composer textarea').value===''&&q('.ui-comment-composer textarea').getAttribute('aria-invalid')==='false','Clear removes rejected native buffer and local error');
q('.ui-document-outline button').click();await until(()=>q('.chosen').textContent==='compose','outline emits typed choice');
expect(!q('[data-runtime-error]'),'component composition renders without fault');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn plan_review_rejected_native_draft_requires_correction_or_discard() {
    super::run_browser(
        fixture::output(),
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
await until(()=>q('.review-document h1'),'document ready');
let input=q('.ui-comment-composer textarea');
const edit=value=>{input.value=value;input.dispatchEvent(new Event('input',{bubbles:true}));};
edit('Previously accepted');await until(()=>!q('.ui-comment-composer button').disabled,'accepted draft');
input.focus();expect(document.activeElement===input,'native draft focused before rejected paste');
edit('😀'.repeat(1100));await until(()=>input.getAttribute('aria-invalid')==='true','UTF8 rejection is surfaced');
expect(input.value==='😀'.repeat(1100)&&q('.ui-comment-composer button').disabled,'invalid native buffer retained and stale submit blocked');
q('.ui-comment-composer button').click();q('.compare').focus();await pause();expect(document.activeElement===q('.compare'),'focus moved to enabled target and dispatched blur');
expect(!q('.review-comment')&&input.value==='😀'.repeat(1100),'invalid blur does not restore old submittable draft');
expect(q('.version-two').disabled&&q('.overall').disabled&&!q('.discard').disabled,'invalid draft locks target and offers explicit discard');
edit('Corrected');await until(()=>input.getAttribute('aria-invalid')==='false'&&!q('.ui-comment-composer button').disabled,'valid correction clears local rejection');
q('.ui-comment-composer button').click();await until(()=>q('.review-comment')?.textContent.includes('Corrected'),'corrected value submitted');
edit('😀'.repeat(1100));await until(()=>!q('.discard').disabled,'invalid empty-model draft is discardable');q('.discard').click();
await until(()=>q('.ui-comment-composer textarea')!==input,'discard remounts scoped composer');input=q('.ui-comment-composer textarea');
expect(input.value===''&&input.getAttribute('aria-invalid')==='false'&&!q('.version-two').disabled&&q('.discard').disabled,'discard clears native rejected buffer and target guard');
expect(document.querySelectorAll('.review-comment').length===1&&!q('[data-runtime-error]'),'no stale accepted draft submitted');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn plan_review_split_pane_trusted_resize_preserves_both_panes() {
    super::run_browser_profile(
        fixture::message_output(),
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
const divider=q('.ui-split-divider'),width=()=>Number(q('.width').textContent);
async function key(value){divider.focus();document.documentElement.dataset.testKey=value;await until(()=>!document.documentElement.dataset.testKey,'trusted key');await pause();}
async function pointer(kind,x,y){document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'trusted pointer');await pause();}
const usable=()=>{const box=q('.ui-split-pane').getBoundingClientRect(),a=q('.ui-split-first').getBoundingClientRect(),b=q('.ui-split-second').getBoundingClientRect();expect(a.width>=160&&b.width>=239&&b.right<=box.right+1,'both panes remain usable inside container');};
await key('End');await until(()=>width()===1200,'preferred maximum');usable();
const capped=q('.ui-split-first').getBoundingClientRect().width,cr=divider.getBoundingClientRect(),cx=cr.left+cr.width/2,cy=cr.top+10;
await pointer('down',cx,cy);await pointer('move',cx-50,cy);await until(()=>Math.abs(width()-(capped-50))<1,'drag from clipped maximum follows physical position');
const moved=width();await pointer('move',cx-50,cy);expect(Math.abs(width()-moved)<1,'repeating identical pointer position does not accumulate resize');
await pointer('up',cx-50,cy);expect(Math.abs(width()-moved)<1,'release retains stable container-relative width');usable();
await key('Home');await until(()=>width()===160,'preferred minimum');
const r=divider.getBoundingClientRect(),x=r.left+r.width/2,y=r.top+10;
await pointer('down',x,y);await pointer('move',760,y);await pointer('up',760,y);await until(()=>width()>160,'trusted captured drag resized');usable();
expect(!q('[data-runtime-error]'),'trusted resize renders without fault');
"#,
        false,
        (800, 900),
        false,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn plan_review_split_pane_stacks_on_narrow_viewports() {
    super::run_browser_profile(
        fixture::message_output(),
        r#"
const q=s=>document.querySelector(s),a=q('.ui-split-first').getBoundingClientRect(),b=q('.ui-split-second').getBoundingClientRect();
expect(getComputedStyle(q('.ui-split-divider')).display==='none','narrow view removes inactive divider');
expect(a.width>=250&&b.width>=250&&b.top>=a.bottom,'narrow panes stack with usable widths');
expect(!q('[data-runtime-error]'),'responsive composition renders without fault');
"#,
        false,
        (390, 900),
        false,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn plan_review_composer_reconciles_external_changes_and_explicit_reset() {
    let mut out = fixture::message_output();
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    *js = js.replacen(
        marker,
        &format!("globalThis.composerTest={{actors,dispatch,publishObservations}};\n{marker}"),
        1,
    );
    super::run_browser(
        out,
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){for(let i=0;i<200;i++){if(f())return;await pause();}throw Error(m);}
 const actor=composerTest.actors.get('main'),input=q('.ui-comment-composer textarea'),submit=()=>q('.ui-comment-composer button');
 await composerTest.dispatch(actor,'edit',['Old accepted text']);
 await until(()=>input.value==='Old accepted text','external value');
 input.value='😀'.repeat(1100);input.dispatchEvent(new Event('input',{bubbles:true}));
 await until(()=>input.getAttribute('aria-invalid')==='true'&&submit().disabled,'refused paste');
 await composerTest.dispatch(actor,'edit',['']);await until(()=>input.value===''&&input.getAttribute('aria-invalid')==='false','external clear');
 await composerTest.dispatch(actor,'edit',['Old accepted text']);
 await until(()=>input.value==='Old accepted text'&&!submit().disabled,'old value no longer resurrects rejection');
 expect(q('.ui-comment-composer textarea')===input,'ordinary model changes retain the control lifetime');
 await until(()=>!actor.observationDraining,'observers idle');await pause();actor.observationDraining=true;
 await composerTest.dispatch(actor,'edit',['Queued old text']);
 const stale=actor.observationQueue.at(-1);expect(stale,'captured observation');
 await composerTest.dispatch(actor,'edit',['Current accepted text']);
 input.value='😀'.repeat(1100);input.dispatchEvent(new Event('input',{bubbles:true}));
 await until(()=>input.getAttribute('aria-invalid')==='true','refusal before queued reconciliation');
 actor.observationDraining=false;composerTest.publishObservations(actor,[stale]);
 await until(()=>!actor.observationDraining,'queued observers drained');
 expect(submit().disabled&&input.value==='😀'.repeat(1100)&&input.getAttribute('aria-invalid')==='true','stale queued value cannot clear refusal');
 input.value='😀'.repeat(1100);input.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>submit().disabled,'second refusal');
 await composerTest.dispatch(actor,'clear',['clear']);await until(()=>q('.ui-comment-composer textarea')!==input,'explicit reset replaces rejected buffer');
 const empty=q('.ui-comment-composer textarea');empty.value='😀'.repeat(1100);empty.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>empty.getAttribute('aria-invalid')==='true','empty-model refusal');
 await composerTest.dispatch(actor,'clear',['clear']);await until(()=>q('.ui-comment-composer textarea')!==empty,'same-value reset works');
 expect(q('.ui-comment-composer textarea').value===''&&q('.ui-comment-composer textarea').getAttribute('aria-invalid')==='false','reset clears model-independent refusal');await until(()=>q('.composer-valid').textContent==='true','reset publishes validity recovery');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn plan_review_stale_and_duplicate_annotations_are_quarantined() {
    let mut files = fixture::files();
    let source = files.get_mut("examples/plan-review/app.wodget").unwrap();
    *source=source.replace("actor main {","actor main { action restore_annotations(values:list<Annotation>){invoke save_annotations(values);}");
    let linked = wodget::modules::link("examples/plan-review/app.wodget", &files).unwrap();
    let mut out = wodget::web::emit(
        &wodget::check::check_profile(
            &linked.program,
            &fixture::policy(&linked.program),
            wodget::web::profile::Profile::Uix1,
        )
        .unwrap(),
    );
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    *js = js.replacen(
        marker,
        &format!(
            "globalThis.annotationTest={{actors,dispatch,contentImport,contentRelease}};\n{marker}"
        ),
        1,
    );
    super::run_browser(
        out,
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.review-document p'),'loaded');
 const actor=annotationTest.actors.get('main'),text=document.createTreeWalker(q('.review-document p'),NodeFilter.SHOW_TEXT).nextNode();
 document.getSelection().setBaseAndExtent(text,0,text,4);text.parentElement.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));
 await until(()=>actor.config.state.selected.value!==null,'selected');
 const range=structuredClone(actor.config.state.selected.value),version=actor.config.state.version.value;
 const row=(key,range,quote)=>({key,version,kind:'comment',range,quote,body:quote});
 await annotationTest.dispatch(actor,'restore_annotations',[[row('duplicate',{...range,revision:'old'},'stale'),row('duplicate',range,'correct'),row('duplicate',range,'duplicate'),row('😀'.repeat(1024),{...range,start:{...range.start,offset:4},end:{...range.end,offset:5}},'long id')]]);
 await until(()=>document.querySelectorAll('.review-comment').length===4,'all comments preserved');
 expect(!q('[data-runtime-error]')&&q('.annotation-warning')?.textContent.startsWith('2'),'invalid and duplicate highlights quarantined');
 q('.review-highlight').click();await until(()=>actor.config.state.quote.value==='correct','painted valid duplicate resolves correct comment');
 q('.review-comment button').click();await until(()=>document.querySelectorAll('.review-comment').length===3,'remove one storage row');
 expect([...document.querySelectorAll('.review-comment p')].some(p=>p.textContent==='correct'),'removing stale duplicate does not remove valid duplicate');
 [...document.querySelectorAll('.review-highlight')].at(-1).click();await until(()=>actor.config.state.quote.value==='long id','maximum-sized external id activates with bounded status');expect(!q('[data-runtime-error]'),'restored annotations cannot break reader or list');
 await annotationTest.dispatch(actor,'restore_annotations',[[row('1',range,'existing numeric id')]]);
 await annotationTest.dispatch(actor,'reader_event',[{tag:'SelectionChanged',value:{range,text:'Task'}}]);
 await annotationTest.dispatch(actor,'selection_action',['comment']);await annotationTest.dispatch(actor,'submit',['new after restore']);
 await until(()=>document.querySelectorAll('.review-comment').length===2,'new comment saved after restoration');
 expect(!q('.annotation-warning'),'new comment gets an unused ID rather than becoming a duplicate');
 const paragraphs=q('.review-document').querySelectorAll('p'),walker=document.createTreeWalker(q('.review-document h1'),NodeFilter.SHOW_TEXT);
 let first,last;while(first=walker.nextNode())last=first;const next=document.createTreeWalker(paragraphs[0],NodeFilter.SHOW_TEXT).nextNode();
 document.getSelection().setBaseAndExtent(last,last.length,next,0);paragraphs[0].dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));
 await until(()=>actor.config.state.selected.value?.start.node!==actor.config.state.selected.value?.end.node,'structural-only selection');
 const gap=structuredClone(actor.config.state.selected.value);
 // Exercise a missing-preview event defensively without bypassing document
 // admission: thousands of adjacent empty paragraphs are not in the subset.
 await annotationTest.dispatch(actor,'reader_event',[{tag:'SelectionChanged',value:{range:gap,text:null}}]);
 await until(()=>actor.config.state.quote.value===null,'missing preview path');
 expect([...document.querySelectorAll('.ui-selection-toolbar button')].every(b=>b.disabled),'structural-only range cannot enable annotation actions through placeholder text');
 await annotationTest.dispatch(actor,'selection_action',['delete']);await annotationTest.dispatch(actor,'selection_action',['comment']);
 expect(document.querySelectorAll('.review-comment').length===2&&actor.config.state.pending.value===null&&!q('[data-runtime-error]'),'action guards use semantic range validity');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO; bounded allocation timing evidence"]
fn plan_review_restored_id_allocation_bounds() {
    let mut files = fixture::files();
    let source = files.get_mut("examples/plan-review/app.wodget").unwrap();
    *source=source.replace("actor main {","actor main { action restore_annotations(values:list<Annotation>){invoke save_annotations(values);}");
    let linked = wodget::modules::link("examples/plan-review/app.wodget", &files).unwrap();
    let mut out = wodget::web::emit(
        &wodget::check::check_profile(
            &linked.program,
            &fixture::policy(&linked.program),
            wodget::web::profile::Profile::Uix1,
        )
        .unwrap(),
    );
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    *js=js.replacen(marker,&format!("globalThis.idTest={{actors,dispatch,read:()=>program.data.review.fields.annotations.value}};\n{marker}"),1);
    let directory = super::run_browser_observed(
        out,
        r#"
 const pause=()=>new Promise(r=>setTimeout(r,20)),actor=idTest.actors.get('main');
 for(let i=0;i<250&&!document.querySelector('.review-document');i++)await pause();
 const row=key=>({key,version:1,kind:'overall',range:null,quote:'',body:'restored'}),timings=[];
 for(const [rows,expected] of [[Array.from({length:950},()=>row('aaaa')),'951'],[Array.from({length:950},(_,i)=>row(String(i===949?951:i+1))),'950']]){
  await idTest.dispatch(actor,'restore_annotations',[rows]);const start=performance.now();
  await idTest.dispatch(actor,'submit',['saved']);timings.push(performance.now()-start);
  expect(idTest.read().length===951&&idTest.read().at(-1).key===expected,'restored IDs allocate unused bounded key without comparison-budget refusal');
  expect(!actor.actions.submit.error&&!document.querySelector('[data-runtime-error]'),'restored-key save succeeds');
 }
 document.body.dataset.idTiming=JSON.stringify(timings);
 "#,
    );
    let html = std::fs::read_to_string(directory.join("result.html")).unwrap();
    println!(
        "RESTORED_ID_TIMING {}",
        html.split("data-id-timing=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
    );
}

#[test]
#[ignore = "requires real Chromium and trusted clipboard activation"]
fn plan_review_absent_quote_preview_is_not_saved_as_placeholder() {
    let mut out = fixture::output();
    let marker = "try{\n for(const d of Object.values(program.data))";
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen(marker,&format!(r#"globalThis.quoteTest={{actors,dispatch,copies:[]}};Object.defineProperty(navigator,'clipboard',{{configurable:true,value:{{writeText(value){{quoteTest.copies.push(value);return Promise.resolve();}}}}}});{marker}"#),1);
    super::run_browser(
        out,
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
 await until(()=>q('.review-document p'),'loaded');
 const a=quoteTest.actors.get('main'),t=document.createTreeWalker(q('.review-document p'),NodeFilter.SHOW_TEXT).nextNode();
 document.getSelection().setBaseAndExtent(t,0,t,4);t.parentElement.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));
 await until(()=>a.config.state.selected.value!==null,'range');
 const range=structuredClone(a.config.state.selected.value);
 await quoteTest.dispatch(a,'reader_event',[{tag:'SelectionChanged',value:{range,text:null}}]);
 await quoteTest.dispatch(a,'selection_action',['comment']);await quoteTest.dispatch(a,'submit',['Long-range comment']);
 expect(q('.review-comment blockquote').textContent==='Quote preview omitted; see range.','absence is rendered explicitly');
 const button=q('.copy-feedback');button.scrollIntoView();const b=button.getBoundingClientRect();document.documentElement.dataset.testClick=JSON.stringify([b.x+b.width/2,b.y+b.height/2]);await until(()=>quoteTest.copies.length,'copied');
 expect(quoteTest.copies[0].includes('Quote preview omitted; see range.')&&quoteTest.copies[0].includes('Range: 1 /')&&!quoteTest.copies[0].includes('Long selection; stored by range')&&!quoteTest.copies[0].includes('Quote: Quote preview'),'UI placeholders never become document quotes');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn plan_review_anchored_comment_drafts_and_stable_identity() {
    let mut out = fixture::output();
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert_eq!(js.matches(marker).count(), 1);
    *js=js.replacen(marker,&format!("globalThis.detailTest={{actors,dispatch,read:()=>program.data.review.fields.annotations.value}};\n{marker}"),1);
    super::run_browser(
        out,
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
await until(()=>q('.review-document p'),'reader');const actor=detailTest.actors.get('main'),p=q('.review-document p'),text=document.createTreeWalker(p,NodeFilter.SHOW_TEXT).nextNode();
document.getSelection().setBaseAndExtent(text,0,text,6);p.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await until(()=>actor.config.state.selected.value,'range');
const range=structuredClone(actor.config.state.selected.value);
await detailTest.dispatch(actor,'selection_action',['comment']);await detailTest.dispatch(actor,'submit',['Original annotation']);
async function activate(){const identity=detailTest.read()[0].key;await until(()=>actor.config.state.annotation_keys.value.entries.some(k=>k.identity===identity),'registered key');const key=actor.config.state.annotation_keys.value.entries.find(k=>k.identity===identity).host;await detailTest.dispatch(actor,'reader_event',[{tag:'DecorationActivated',value:{key,range}}]);await until(()=>q('.annotation-detail').closest('[popover]').matches(':popover-open'),'detail');}
await activate();const input=q('.annotation-detail textarea');input.value='Accepted draft';input.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>actor.config.state.draft.value==='Accepted draft','draft');
q('.detail-close').click();await until(()=>!actor.config.state.detail_open.value,'close');expect(q('.review-comments textarea').value==='Accepted draft','accepted draft handed to sidebar');
await detailTest.dispatch(actor,'discard',[]);await activate();const refused=q('.annotation-detail textarea');refused.value='x'.repeat(4097);refused.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>actor.config.state.detail_rejected.value,'refused');
q('.detail-close').click();await until(()=>!actor.config.state.detail_open.value,'dismiss refused draft');expect(refused.isConnected&&refused.value.length===4097,'rejected native buffer retained');
expect(!actor.config.state.composer_valid.value&&q('.resume-detail').getClientRects().length>0,'explicit recovery and submission stays blocked');
q('.resume-detail').click();await until(()=>actor.config.state.detail_open.value,'resume');expect(q('.annotation-detail textarea')===refused&&refused.value.length===4097,'same editor resumes');
refused.value='Corrected comment';refused.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>!q('.annotation-detail button').disabled,'corrected');q('.annotation-detail .ui-comment-composer button').click();
await until(()=>detailTest.read().length===2&&!actor.config.state.detail_open.value,'submit closes detail');expect(detailTest.read()[1].range!==null&&detailTest.read()[1].kind==='comment','comment retains annotation range');
await activate();const second=q('.annotation-detail textarea');second.value='Second comment';second.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>!q('.annotation-detail .ui-comment-composer button').disabled,'second valid');q('.annotation-detail .ui-comment-composer button').click();await until(()=>detailTest.read().length===3,'second saved');expect(detailTest.read()[2].range!==null&&detailTest.read()[2].kind==='comment','repeated save is never overall');
await activate();const retained=q('.annotation-detail textarea');retained.value='z'.repeat(4097);retained.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>actor.config.state.detail_rejected.value,'refused before owner-key loss');
await detailTest.dispatch(actor,'remove',[0]);await until(()=>!actor.config.state.detail_open.value,'identity reuse retires detail');expect(actor.config.state.detail_recover.value,'same-range replacement cannot silently become selected annotation');
q('.resume-detail').click();await until(()=>q('.annotation-detail').closest('[popover]').matches(':popover-open'),'recover at sidebar fallback');
expect(q('.annotation-detail textarea')===retained&&retained.value.length===4097,'key loss never discards native draft');
retained.value='Recovered';retained.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>!actor.config.state.detail_rejected.value,'recovered value accepted');
expect(q('.annotation-detail').closest('[popover]').matches(':popover-open'),'correcting draft keeps recovery anchor live');
retained.value='Recovered continued';retained.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>actor.config.state.draft.value==='Recovered continued','continued recovery typing');
q('.annotation-detail .ui-comment-composer button').click();await until(()=>!actor.config.state.detail_open.value,'recovery submitted');
expect(detailTest.read().at(-1).body==='Recovered continued'&&detailTest.read().at(-1).range!==null,'recovery keeps range');
await activate();const dismissed=q('.annotation-detail textarea');dismissed.value='d'.repeat(4097);dismissed.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>actor.config.state.detail_rejected.value,'dismissed refusal');
q('.detail-close').click();await until(()=>!actor.config.state.detail_open.value,'dismiss before key removal');await detailTest.dispatch(actor,'remove',[0]);
q('.resume-detail').click();await until(()=>q('.annotation-detail').closest('[popover]').matches(':popover-open'),'one resume after dismissed key removal');
expect(actor.config.state.detail_recover.value&&q('.annotation-detail textarea')===dismissed&&dismissed.value.length===4097,'one activation recovers unchanged buffer');
await detailTest.dispatch(actor,'discard',[]);await until(()=>!actor.config.state.detail_open.value&&!actor.config.state.detail_rejected.value,'explicit discard');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn plan_review_stable_highlight_aliases_survive_unrelated_removal_and_recovery() {
    let mut files = fixture::files();
    let source = files.get_mut("examples/plan-review/app.wodget").unwrap();
    *source=source.replace("actor main {","actor main { action restore_annotations(values:list<Annotation>){invoke save_annotations(values);}");
    let linked = wodget::modules::link("examples/plan-review/app.wodget", &files).unwrap();
    let policy = fixture::policy(&linked.program);
    let mut out = wodget::web::emit(
        &linked
            .check_profile(&policy, wodget::web::profile::Profile::Uix1)
            .unwrap(),
    );
    let marker = "try{\n for(const d of Object.values(program.data))";
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen(marker,&format!("globalThis.aliasTest={{actors,dispatch,read:()=>program.data.review.fields.annotations.value}};\n{marker}"),1);
    super::run_browser(
        out,
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
await until(()=>q('.review-document p'),'reader');const actor=aliasTest.actors.get('main'),p=q('.review-document p'),text=document.createTreeWalker(p,NodeFilter.SHOW_TEXT).nextNode();
document.getSelection().setBaseAndExtent(text,0,text,6);p.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}));await until(()=>actor.config.state.selected.value,'range');
const range=structuredClone(actor.config.state.selected.value),long='😀'.repeat(1024);
const row=(key,start,end)=>({key,version:1,kind:'comment',range:{...range,start:{...range.start,offset:start},end:{...range.end,offset:end}},quote:key?key.slice(0,4):'empty ID',body:'Stored comment'});
const originals=[row('',0,2),row('other',2,4),row(long,4,6)];
await aliasTest.dispatch(actor,'restore_annotations',[originals]);await until(()=>actor.config.state.annotation_keys.value.entries.length===3,'registered aliases');
const alias=()=>actor.config.state.annotation_keys.value.entries.find(k=>k.identity===long)?.host,stable=alias();
expect(new TextEncoder().encode(stable).length<=128&&new Set(actor.config.state.annotation_keys.value.entries.map(k=>k.host)).size===3,'bounded collision-free aliases preserve empty and large IDs');
await aliasTest.dispatch(actor,'reader_event',[{tag:'DecorationActivated',value:{key:stable,range:originals[2].range}}]);await until(()=>q('.annotation-detail').closest('[popover]').matches(':popover-open'),'detail');
const input=q('.annotation-detail textarea');input.value='x'.repeat(4097);input.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>actor.config.state.detail_rejected.value,'refused draft');
q('.detail-close').click();await aliasTest.dispatch(actor,'remove',[0]);await until(()=>aliasTest.read().length===2,'earlier annotation removed');expect(alias()===stable,'unrelated removal retains alias');
q('.resume-detail').click();await until(()=>q('.annotation-detail').closest('[popover]').matches(':popover-open'),'resume at highlight');
expect(!actor.config.state.detail_recover.value&&input===q('.annotation-detail textarea')&&input.value.length===4097,'resume remains on surviving highlight with parked draft');
expect([...document.querySelectorAll('.review-highlight[aria-expanded=true]')].some(el=>el.getAttribute('aria-controls')?.split(' ').includes(q('.annotation-detail').closest('[popover]').id)),'highlight owns resumed relationship');
await aliasTest.dispatch(actor,'restore_annotations',[[originals[1]]]);await until(()=>!actor.config.state.detail_open.value&&actor.config.state.detail_recover.value,'selected key removed');
q('.resume-detail').click();await until(()=>q('.annotation-detail').closest('[popover]').matches(':popover-open'),'fallback');q('.detail-close').click();
await aliasTest.dispatch(actor,'restore_annotations',[[originals[1],originals[2]]]);await until(()=>alias()!==undefined,'selected annotation restored');
q('.resume-detail').click();await until(()=>q('.annotation-detail').closest('[popover]').matches(':popover-open'),'restored highlight');
expect(!actor.config.state.detail_recover.value&&input.value.length===4097,'every resume recomputes recovery mode and preserves draft');
"#,
    );
}
