use super::{drag_engine_fixture, run_browser};
use wodget::compile;

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn uix_drag_shadow_presentation_confines_author_selectors_and_preserves_visuals() {
    use wodget::{check, parser, web};
    let card = "<article class=\"preview\" drag:preview=\"clone\" drag:animate=\"layout\"><button class=\"source\" drag:source={transfer} drag:key={\"stable-key\"} drag:value={payload} drag:label={label}>Move</button><p>Card preview</p></article>";
    let source = drag_engine_fixture::SOURCE
        .replace("style {", "style {.preview{background:#123456;color:#fedcba;}.source + p{color:#f0a020;}.preview ~ div{height:91px;background:#ff0000;}.surface ~ div{display:none;}")
        .replace("state count:number", "state at:text=\"one\";state count:number")
        .replace("placement container;", "placement insert;")
        .replace("destination:text){", "destination:text,position:InsertPlacement){set at=destination;")
        .replace("<article class=\"preview\" drag:preview=\"clone\"><button class=\"source\" drag:source={transfer} drag:key={\"stable-key\"} drag:value={payload} drag:label={label}>Move</button><p>Card preview</p></article>", &format!("{{#if at==\"one\"}}{card}{{/if}}"))
        .replace("<button class=\"after\">", &format!("{{#if at==\"two\"}}{card}{{/if}}<button class=\"after\">"));
    for modal in [false, true] {
        let source = if modal {
            source
                .replace("<div class=\"surface\" drag:surface", "<dialog open={visible} aria-label=\"Move records\"><div class=\"surface\" drag:surface")
                .replace("</div>{/if}", "</div></dialog>{/if}")
        } else {
            source.clone()
        };
        let program = parser::parse(&source).unwrap();
        let policy = drag_engine_fixture::policy();
        let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
        run_browser(
            web::emit(&checked),
            r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<180;i++){if(f())return;await pause(20);}throw Error(m);};
const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'native pointer');};
const source=document.querySelector('.source'),origin=document.querySelector('.preview'),b=source.getBoundingClientRect(),target=document.querySelector('.two').getBoundingClientRect(),background=getComputedStyle(origin).backgroundColor,childColor=getComputedStyle(origin.querySelector('p')).color;
const motions=[],animate=Element.prototype.animate;Element.prototype.animate=function(frames,options){if(this.classList.contains('lab-drag-motion'))motions.push({isolated:this.getRootNode() instanceof ShadowRoot,background:getComputedStyle(this).backgroundColor});return animate.call(this,frames,options);};
await pointer('down',b.left+8,b.top+8);await pointer('move',target.left+40,target.top+70);
await until(()=>dragOverlay('.lab-drag-insertion'),'pointer insertion marker');
const preview=dragOverlay('.lab-drag-overlay'),marker=dragOverlay('.lab-drag-insertion'),host=preview.getRootNode().host;
expect(preview.getRootNode()===marker.getRootNode()&&host.className==='lab-drag-layer'&&!host.childNodes.length,'only reserved host enters light DOM');
expect(!document.querySelector('.lab-drag-overlay')&&document.querySelectorAll('.preview').length===1,'author preview classes do not escape actor subtree');
expect(getComputedStyle(preview).backgroundColor===background&&getComputedStyle(preview.querySelector('p')).color===childColor,'element and sibling-dependent visuals snapshotted');
expect(getComputedStyle(marker).height==='3px'&&getComputedStyle(marker).backgroundColor==='rgb(25, 97, 237)','author sibling rule cannot restyle host insertion marker');
expect(getComputedStyle(host).display==='contents'&&marker.getBoundingClientRect().width>0,'modal author sibling rule cannot hide presentation host');
expect(preview.inert&&preview.getAttribute('aria-hidden')==='true'&&!preview.querySelector('[data-drag-source]'),'cloned interaction state stripped');
const modal=document.querySelector('dialog:modal');expect(!modal||modal.contains(host),'shadow presentation retains modal context');
await pointer('up',target.left+40,target.top+70);
await until(()=>document.querySelector('.count').textContent==='1','typed drop delivered');
expect(motions.length===1&&motions[0].isolated&&motions[0].background===background,'cross-container motion uses same isolated computed visuals');
await until(()=>!dragOverlay('.lab-drag-motion')&&!dragOverlay('.lab-drag-status'),'motion and terminal announcement cleanup');
expect(!document.querySelector('.lab-drag-layer'),'empty isolated layer disposed');
Element.prototype.animate=animate;
"#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn crm_drag_optimistic_insertion_animation_confirmation_and_rollback() {
    let mut out = super::crm();
    let js = out.files.get_mut("app.js").unwrap();
    *js = js.replacen(
        "try{\n for(const d of Object.values(program.data))",
        "globalThis.dragTest={actors};\ntry{\n for(const d of Object.values(program.data))",
        1,
    );
    run_browser(
        out,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<250;i++){if(f())return;await pause(20);}throw Error(m);};
const key=async(value)=>{document.documentElement.dataset.testKey=value;await until(()=>!document.documentElement.dataset.testKey,'native key');};
document.querySelector('[data-action=opportunities]').click();const board=document.querySelector('[data-compartment=pipeline]'),a=dragTest.actors.get('pipeline');
const handle=id=>board.querySelector('[data-drag-source="'+id+'"]'),column=name=>board.querySelector('[data-drop-target="'+name+'"]'),ids=name=>[...column(name).querySelectorAll('[data-drag-source]')].map(e=>e.dataset.dragSource);
await until(()=>handle('opportunity-01')&&!a.resources.results.pending&&column('Screening').textContent.includes('Alex Morgan'),'board ready');
const original=fetch,pending=[],reads=[];let holdReads=false;
window.fetch=(url,init)=>url==='/demo-api/move_opportunity'?new Promise(resolve=>pending.push({url,init,resolve})):url==='/demo-api/opportunity_board'&&holdReads?new Promise(resolve=>reads.push({url,init,resolve})):original(url,init);
const motions=[],animate=Element.prototype.animate;Element.prototype.animate=function(frames,options){if(this.classList.contains('card'))motions.push(frames[0].transform);return animate.call(this,frames,options);};
handle('opportunity-01').focus();await key('Space');await key('ArrowRight');await key('ArrowUp');
expect(dragOverlay('.lab-drag-insertion')&&dragOverlay('.lab-drag-status').textContent.includes('before Pipeline project 32'),'vertical insertion marker and announcement');
await key('Space');await until(()=>pending.length===1&&ids('Screening')[1]==='opportunity-01','optimistic placement before response');
expect(!ids('New').includes('opportunity-01')&&handle('opportunity-01').disabled,'single optimistic card and mutation guard');
expect(motions.some(t=>{const n=t.match(/translate\(([-.\d]+)px,([-.\d]+)px\)/);return n&&Math.abs(+n[1])>100&&Math.abs(+n[2])>40;}),'animation has both horizontal and vertical displacement');
const request=JSON.parse(pending[0].init.body);expect(request.before==='opportunity-32'&&request.expected.tag==='New'&&request.to.tag==='Screening'&&request.order_revision===1,'typed insertion request');
holdReads=true;const first=pending.shift();first.resolve(await original(first.url,first.init));await until(()=>reads.length>0&&!a.actions.move.pending,'save accepted, refresh held');
expect(ids('Screening')[1]==='opportunity-01'&&handle('opportunity-01').disabled,'accepted move stays optimistic until revision confirmation');
holdReads=false;for(const q of reads.splice(0))q.resolve(await original(q.url,q.init));await until(()=>!handle('opportunity-01').disabled,'confirmed board');expect(document.activeElement===handle('opportunity-01'),'focus follows moved card');
// Same-column vertical placement, then a domain conflict rolls it back.
handle('opportunity-01').focus();await key('Space');await key('ArrowUp');await key('ArrowUp');await key('Space');await until(()=>pending.length===1&&ids('Screening')[0]==='opportunity-01','optimistic reorder');
pending.shift().resolve(new Response(JSON.stringify({tag:'Conflict',value:null}),{headers:{'Content-Type':'application/json'}}));await until(()=>ids('Screening')[1]==='opportunity-01'&&!handle('opportunity-01').disabled,'conflict rollback');expect(document.querySelector('.toast.error'),'conflict notice');
// A transport error also rolls back and unrelated successful queries cannot clear it.
handle('opportunity-01').focus();await key('Space');await key('ArrowRight');await key('Space');await until(()=>pending.length===1&&ids('Meeting').includes('opportunity-01'),'second optimistic move');
pending.shift().resolve(new Response('{}',{status:503}));await until(()=>ids('Screening')[1]==='opportunity-01'&&a.actions.move.error!==null,'transport rollback');
board.querySelector('[data-action=retry]').click();await pause(200);expect(a.actions.move.error!==null&&!ids('Meeting').includes('opportunity-01'),'query cannot erase unrelated action failure');
document.documentElement.dataset.testMotion='reduce';await until(()=>!document.documentElement.dataset.testMotion,'reduced motion preference');await pause(300);motions.length=0;
handle('opportunity-01').focus();await key('Space');await key('ArrowRight');await key('Space');await until(()=>pending.length===1&&ids('Meeting').includes('opportunity-01'),'reduced motion placement');
expect(matchMedia('(prefers-reduced-motion: reduce)').matches&&motions.length===0&&!dragOverlay('.lab-drag-motion'),'reduced motion skips layout animation');
const reduced=pending.shift();reduced.resolve(await original(reduced.url,reduced.init));await until(()=>!handle('opportunity-01').disabled,'reduced move confirmed');
Element.prototype.animate=animate;window.fetch=original;
"#,
    );
}
#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn typed_drag_registry_snapshots_predicates_tab_and_prepare_failure() {
    let mut out = compile(drag_engine_fixture::SOURCE, &drag_engine_fixture::policy()).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.dragTest={stats:dragStats,surfaces:dragSurfaces};\ntry{\n for(const d of Object.values(program.data))",1);
    run_browser(
        out,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<180;i++){if(f())return;await pause(20);}throw Error(m);};
const key=async(value)=>{document.documentElement.dataset.testKey=value;await until(()=>!document.documentElement.dataset.testKey,'native key');};
const source=document.querySelector('.source'),two=document.querySelector('.two');source.setAttribute('data-drag-source','forged');two.setAttribute('data-drop-target','forged');
source.focus();await key('Space');expect(dragOverlay('.lab-drag-status').textContent.includes('First card'),'human label');await key('ArrowRight');await key('Space');expect(document.querySelector('.last').textContent==='first:two','typed values ignore mirrored attributes');
source.focus();await key('Space');await key('Tab');expect(document.activeElement===document.querySelector('.after')&&!document.querySelector('[data-dragging]'),'Tab cancels and traverses normally');
source.focus();await key('Space');document.querySelector('.change').click();expect(!document.querySelector('[data-dragging]'),'source value revision cancels');
source.focus();await key('Space');await key('ArrowRight');document.querySelector('.deny').click();await key('Space');expect(document.querySelector('.count').textContent==='1','changed acceptance cannot deliver');
const surface=[...dragTest.surfaces][0],registered=surface.targets[1];document.querySelector('.duplicate').click();expect(document.querySelector('[data-runtime-error]')&&document.querySelector('.two')===two&&surface.targets[1]===registered,'failed prospective registry preserves accepted tree');document.querySelector('.recover').click();expect(!document.querySelector('[data-runtime-error]'),'recovered accepted registry');
expect(dragTest.stats.discoveries===0,'no descendant discovery during interaction');document.querySelector('.hide').click();expect(dragTest.surfaces.size===0&&!dragOverlay('.lab-drag-status'),'owned registration and announcement disposal');
"#,
    );
}
#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn typed_drag_modal_overlay_lifetime_and_shape_validation() {
    let source=drag_engine_fixture::SOURCE.replace("<div class=\"surface\" drag:surface", "<dialog open={visible} aria-label=\"Move records\"><div class=\"surface\" drag:surface").replace("</div>{/if}","</div></dialog>{/if}");
    super::run_browser_capture(
        compile(
            &source.replace(
                "action hide(){set visible=false;}",
                "action hide(){set visible=!visible;}",
            ),
            &drag_engine_fixture::policy(),
        )
        .unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<180;i++){if(f())return;await pause(20);}throw Error(m);};
const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'pointer');};
const source=document.querySelector('.source'),b=source.getBoundingClientRect();await pointer('down',b.left+8,b.top+8);await pointer('move',b.left+30,b.top+20);
const dialog=document.querySelector('dialog:modal');expect(dialog.contains(dragOverlay('.lab-drag-overlay').getRootNode().host),'preview inside modal visual context');expect(dragOverlay('.lab-drag-overlay').inert,'clone inert');
document.querySelector('.change').click();expect(!dragOverlay('.lab-drag-overlay')&&!document.querySelector('[data-runtime-error]'),'commit accepts only owned overlay slot and cancels changed source');await pointer('up',b.left+30,b.top+20);
document.querySelector('.hide').click();expect(!document.querySelector('.lab-drag-layer'),'modal disposal removes presentation slot');
document.querySelector('.hide').click();const next=document.querySelector('.source').getBoundingClientRect();await pointer('down',next.left+8,next.top+8);await pointer('move',next.left+30,next.top+20);expect(document.querySelector('dialog:modal').contains(dragOverlay('.lab-drag-overlay').getRootNode().host),'remounted modal preview');
"#,
        true,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn typed_drag_large_registry_caches_geometry_and_predicates() {
    let items = (0..200)
        .map(|i| format!("\"item-{i}\""))
        .collect::<Vec<_>>()
        .join(",");
    let source = drag_engine_fixture::SOURCE
        .replace(
            "state count:number",
            &format!("state items:list<text>=[{items}];state count:number"),
        )
        .replace("width:650px;", "width:650px;height:240px;")
        .replace(
            "<article class=\"preview\"",
            "{#each items as item key item}<article class=\"preview\"",
        )
        .replace("</article>", "</article>{/each}")
        .replace("drag:key={\"stable-key\"}", "drag:key={item}")
        .replace("drag:value={payload}", "drag:value={payload+item}");
    let mut out = compile(&source, &drag_engine_fixture::policy()).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.dragTest={stats:dragStats,surfaces:dragSurfaces};\ntry{\n for(const d of Object.values(program.data))",1);
    run_browser(
        out,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<160;i++){if(f())return;await pause(20);}throw Error(m);};
const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'native pointer');};
const source=document.querySelector('.source'),b=source.getBoundingClientRect();expect([...dragTest.surfaces][0].sources.length===200,'committed bounded registry');
await pointer('down',b.left+8,b.top+8);await pointer('move',b.left+28,b.top+15);await pause(100);
const before={...dragTest.stats};await pause(150);expect(dragTest.stats.frames>before.frames+2,'animation frames ran');expect(dragTest.stats.measurements===before.measurements&&dragTest.stats.acceptance===before.acceptance,'stationary frames reuse geometry and eligibility');
document.querySelector('.two').style.height='190px';await until(()=>dragTest.stats.measurements>before.measurements,'registered element resize invalidates geometry');
document.querySelector('.change').click();expect(!document.querySelector('[data-dragging]')&&!dragOverlay('.lab-drag-overlay'),'changed snapshot cancels');await pointer('up',b.left+28,b.top+15);
expect(document.querySelector('.count').textContent==='0'&&dragTest.stats.discoveries===0,'cancelled cached session delivers nothing');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn typed_drag_target_revisions_input_guards_and_preview_fallback() {
    let source = drag_engine_fixture::SOURCE
        .replace(
            "state count:number",
            "state target_value:text=\"two\";state count:number",
        )
        .replace(
            "action change(){set payload=\"changed\";}",
            "action change(){set target_value=\"replacement\";}",
        )
        .replace("drag:value={\"two\"}", "drag:value={target_value}");
    super::run_browser_capture(
        compile(&source, &drag_engine_fixture::policy()).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<160;i++){if(f())return;await pause(20);}throw Error(m);};
const key=async(value)=>{document.documentElement.dataset.testKey=value;await until(()=>!document.documentElement.dataset.testKey,'native key');};
const pointer=async(kind,x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind,x,y});await until(()=>!document.documentElement.dataset.testPointer,'native pointer');};
const source=document.querySelector('.source');source.focus();
for(const options of [{repeat:true},{isComposing:true},{ctrlKey:true},{altKey:true},{metaKey:true}])source.dispatchEvent(new KeyboardEvent('keydown',{key:' ',bubbles:true,...options}));
expect(!document.querySelector('[data-dragging]'),'modified/composing/repeat pickup ignored');
await key('Space');await key('ArrowRight');document.querySelector('.change').click();expect(!document.querySelector('[data-drag-over]'),'target revision invalidates selection');await key('Space');expect(document.querySelector('.count').textContent==='0','stale target emits no intent');
source.focus();await key('Space');document.querySelector('.after').focus();await key('Escape');expect(document.activeElement===document.querySelector('.after'),'cancel does not steal user focus');
await until(()=>!dragOverlay('.lab-drag-status'),'terminal announcement expires');
// Host-rendered unsupported content falls back to a label; no cloned canvas.
const canvas=document.createElement('canvas');document.querySelector('.preview').append(canvas);const b=source.getBoundingClientRect();await pointer('down',b.left+8,b.top+8);await pointer('move',b.left+30,b.top+20);
expect(dragOverlay('.lab-drag-fallback')?.textContent==='First card'&&dragOverlay('.lab-drag-fallback').inert&&!dragOverlay('.lab-drag-overlay canvas'),'unsupported preview uses label');canvas.remove();await key('Escape');await pointer('up',b.left+30,b.top+20);
expect(document.querySelector('.count').textContent==='0'&&!dragOverlay('.lab-drag-overlay'),'cancelled pointer cannot deliver');
"#,
        true,
    );
}
