use super::{crm, drag_fixture, run_browser, run_browser_profile};
use wodget::compile;

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn drag_native_pointer_keyboard_and_owner_cancellation() {
    run_browser(
        compile(drag_fixture::SOURCE, &drag_fixture::policy()).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<200;i++){if(f())return;await pause(20);}throw Error(m);};
const key=async(value)=>{document.documentElement.dataset.testKey=value;await until(()=>!document.documentElement.dataset.testKey,'native key');};
const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'native pointer');};
const center=el=>{const b=el.getBoundingClientRect();return [b.left+b.width/2,b.top+b.height/2];},source=()=>document.querySelector('.source'),count=()=>Number(document.querySelector('.count').textContent);
source().focus();await key('Space');expect(!!document.querySelector('[data-dragging=true]'),'keyboard starts');await key('ArrowRight');expect(document.querySelector('.two').getAttribute('data-drag-over')==='true','keyboard target');await key('Space');expect(count()===1&&document.querySelector('.last').textContent==='first:two','closed keyboard payload');expect(document.activeElement===source(),'source retains focus');
source().focus();await key('Enter');await key('ArrowRight');await key('Escape');expect(count()===1&&!document.querySelector('[data-dragging]'),'escape cancels');
let [x,y]=center(source());await pointer('down',x,y);await pointer('move',x+3,y);expect(!dragOverlay('.lab-drag-overlay'),'distance threshold');let [tx,ty]=center(document.querySelector('.two'));await pointer('move',tx,ty);expect(dragOverlay('.lab-drag-overlay')?.textContent.includes('Card preview'),'inert card overlay');expect(getComputedStyle(dragOverlay('.lab-drag-overlay')).position==='fixed','overlay style under CSP');await pointer('up',tx,ty);expect(count()===2&&!dragOverlay('.lab-drag-overlay'),'pointer drop and cleanup');
[x,y]=center(source());await pointer('down',x,y);[tx,ty]=center(document.querySelector('.foreign'));await pointer('move',tx,ty);await pointer('up',tx,ty);expect(count()===2,'foreign scope is not a target');
document.querySelector('.primary').dispatchEvent(new DragEvent('drop',{bubbles:true}));expect(count()===2,'native external drop cannot deliver');
source().focus();await key('Space');document.querySelector('.replace').click();expect(!document.querySelector('[data-dragging]')&&dragOverlay('.lab-drag-status')?.textContent==='Move cancelled.','source identity replacement cancels');
source().focus();await key('Space');document.querySelector('.hide').click();expect(!dragOverlay('.lab-drag-status'),'scope disposal cancels');document.querySelector('.show').click();
source().focus();await key('Space');document.querySelector('.disable').click();expect(!document.querySelector('[data-dragging]'),'disable cancels');document.querySelector('.show').click();document.querySelector('.duplicate').click();source().focus();await key('Space');expect(!document.querySelector('[data-dragging]')&&count()===2,'duplicate IDs reject interaction');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn crm_board_native_drag_moves_and_keyboard_cancels() {
    run_browser(
        crm(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<220;i++){if(f())return;await pause(20);}throw Error(m);};
const key=async(value)=>{document.documentElement.dataset.testKey=value;await until(()=>!document.documentElement.dataset.testKey,'native key');};
const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'native pointer');};
const center=el=>{const b=el.getBoundingClientRect();return [b.left+b.width/2,b.top+b.height/2];};
document.querySelector('[data-action=opportunities]').click();const board=document.querySelector('[data-compartment=pipeline]');await until(()=>board.querySelectorAll('.column').length===6,'board');
let source=board.querySelector('[data-drag-source="opportunity-01"]');source.focus();await key('Space');await key('ArrowRight');await key('ArrowRight');await key('Space');
await until(()=>board.querySelector('[data-drop-target="Meeting"]')?.textContent.includes('Aster expansion'),'keyboard move');expect(location.pathname==='/opportunities','drag does not activate record');
await until(()=>document.activeElement===board.querySelector('[data-drag-source="opportunity-01"]'),'focus follows moved source');
source=board.querySelector('[data-drag-source="opportunity-02"]');source.scrollIntoView({block:'nearest'});source.focus();await key('Space');await key('ArrowRight');await key('Escape');expect(source.closest('[data-drop-target]').getAttribute('data-drop-target')==='New','escape preserves stage');
let [x,y]=center(source);const target=board.querySelector('[data-drop-target="Screening"]'),b=target.getBoundingClientRect();await pointer('down',x,y);await pointer('move',b.left+50,b.top+70);await pointer('up',b.left+50,b.top+70);
await until(()=>board.querySelector('[data-drop-target="Screening"]')?.textContent.includes('Pipeline project 02'),'pointer move');expect(location.pathname==='/opportunities'&&!dragOverlay('.lab-drag-overlay'),'drop cleanup without navigation');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn drag_narrow_surface_scrolls_and_pointer_cancel_releases_preview() {
    run_browser_profile(
        compile(
            &drag_fixture::SOURCE.replace("width:650px", "width:320px"),
            &drag_fixture::policy(),
        )
        .unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<220;i++){if(f())return;await pause(20);}throw Error(m);};
const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'pointer');};
const root=document.querySelector('.primary'),source=document.querySelector('.source'),b=source.getBoundingClientRect(),r=root.getBoundingClientRect();
await pointer('down',b.left+10,b.top+10);await pointer('move',r.right-3,b.top+10);await until(()=>root.scrollLeft>200,'owned horizontal autoscroll');expect(document.documentElement.scrollLeft===0,'page did not scroll horizontally');
await pointer('up',r.right-3,b.top+10);expect(document.querySelector('.last').textContent==='first:three','previously hidden target receives drop');
root.scrollLeft=0;const next=source.getBoundingClientRect();await pointer('down',next.left+10,next.top+10);await pointer('move',next.left+30,next.top+20);expect(!!dragOverlay('.lab-drag-overlay'),'preview active');
source.dispatchEvent(new PointerEvent('pointercancel',{bubbles:true,pointerId:1}));expect(!dragOverlay('.lab-drag-overlay')&&!document.querySelector('[data-dragging]'),'pointer cancellation cleanup');await pointer('up',next.left+30,next.top+20);expect(document.querySelector('.count').textContent==='1','cancel cannot deliver drop');
"#,
        true,
        (390, 844),
        true,
    );
}
