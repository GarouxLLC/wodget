use super::uix_recovery_fixture as fixture;
const SETUP: &str = r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30)),click=async s=>{q(s).click();await pause();};
const frame=()=>q('[data-ifc-actor=main]'),root=()=>q('[data-compartment=main]'),notice=()=>frame().querySelector('[data-ifc-runtime-error]'),status=()=>notice().shadowRoot.querySelector('[role=status]'),reload=()=>notice().shadowRoot.querySelector('button');
const geometry=()=>JSON.stringify([...document.querySelectorAll('.healthy,.box,.draft')].map(el=>{const r=el.getBoundingClientRect();return [r.x,r.y,r.width,r.height,el.scrollLeft,el.scrollTop];}));
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_retains_geometry_drafts_and_reloads_only_one_actor() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(fixture::SOURCE, static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
await click('.tick');await click('.after-tick');q('.draft').value='Unsaved local draft';q('.draft').dispatchEvent(new Event('input',{bubbles:true}));await pause();q('.draft').focus();
let resized=0,visibility=0;const ro=new ResizeObserver(()=>resized++),io=new IntersectionObserver(()=>visibility++,{threshold:[0,0.5,1]});for(const el of document.querySelectorAll('.healthy')){ro.observe(el);io.observe(el);}await pause();await pause();const observations=[resized,visibility],extent=[document.documentElement.scrollWidth,document.documentElement.scrollHeight];const oldRoot=root(),oldDraft=q('.draft'),before=geometry(),scroll=[scrollX,scrollY];await click('.fail');await pause();expect(resized===observations[0]&&visibility===observations[1],'healthy actor size/visibility observations unchanged');expect(document.documentElement.scrollWidth===extent[0]&&document.documentElement.scrollHeight===extent[1],'document scroll extent unchanged');ro.disconnect();io.disconnect();
expect(notice()&&status().textContent.includes('Unable to display'),'host recovery notice');expect(root()===oldRoot&&q('.draft')===oldDraft&&q('.draft').value==='Unsaved local draft','accepted nodes/draft retained');expect(geometry()===before&&scrollX===scroll[0]&&scrollY===scroll[1],'retained failure changes no geometry or scroll');expect(document.activeElement===oldDraft,'failure does not steal focus');expect(getComputedStyle(notice()).position==='fixed'&&getComputedStyle(notice()).visibility==='visible','visible overlay');
await click('.recover');expect(!notice()&&q('.counter').textContent==='1','successful update clears degradation without state reset');await click('.fail');reload().click();await pause();expect(!notice()&&root()!==oldRoot&&q('.counter').textContent==='0'&&q('.draft').value==='Initial draft','explicit reload replaces actor lifetime and initial state');expect(q('.after-count').textContent==='1','healthy sibling state survives');expect(document.documentElement.dataset.ready==='true','page remains ready');
"#
            ),
        );
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_first_failure_is_local_and_healthy_actors_continue() {
    let source = fixture::SOURCE.replace("bad:bool=false", "bad:bool=true");
    super::run_browser(
        fixture::compile(&source, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
expect(notice()&&getComputedStyle(notice()).position==='static','first failure uses normal flow');expect(root().childNodes.length===0,'no partial first view');await click('.after-tick');expect(q('.after-count').textContent==='1','other actors remain interactive');reload().click();await pause();expect(notice()&&document.documentElement.dataset.ready==='true','repeated initial fault remains contained without restart loop');expect(q('.after-count').textContent==='1','sibling preserved across repeated fault');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_notices_follow_owned_top_layers_without_closing_them() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
await click('.modal');const dialog=q('[data-compartment=main] dialog');await click('.modal-fail');expect(dialog.matches(':modal')&&dialog.querySelector('[data-ifc-runtime-error]'),'copy in active owned modal');expect(frame().querySelectorAll('[data-ifc-runtime-error]').length===2,'primary and modal copy');await click('.modal-recover');expect(!notice()&&dialog.matches(':modal'),'successful update removes both without closing dialog');dialog.querySelector('button:last-child').click();await pause();
await click('.popup');const popup=q('.popup-panel');await click('.popup-fail');expect(popup.matches(':popover-open')&&popup.querySelector('[data-ifc-runtime-error]'),'copy in owned popover');await click('.popup-recover');expect(!notice()&&popup.matches(':popover-open'),'popup stays open');
await click('.fail');await click('.after-modal');expect(q('.after dialog').matches(':modal'),'other modal remains top');expect(!q('.after dialog [data-ifc-runtime-error]'),'no cross-actor copy');expect(status().getAttribute('aria-live')==='off','inert primary does not announce behind other modal');await click('.after-close');expect(status().getAttribute('aria-live')==='polite'&&status().textContent.includes('Unable'),'announces when available');
"#
        ),
    );
}

fn stale_source(change: &str, control: &str) -> String {
    format!(
        r#"app "Stale controls"{{layout workspace;data output{{value:number=0;}}capability publish writes output.value;
 actor main{{uses publish;state bad:bool=false;state selected:number=1;state blocked:bool=false;state opened:bool=true;state rows:list<number>=[1,2];state draft:text="Original";
 action invalidate(){{{change}set bad=true;}}action recover(){{set bad=false;}}action send(value:number){{invoke publish(value);}}action unchanged(){{invoke publish(9);}}action edit(){{invoke publish(length(draft));}}
 view{{<section class="box"><p>{{if bad then substring("x",-1,1) else "Accepted"}}</p>{control}<button class="invalidate" on:click={{invalidate()}}>Invalidate</button><button class="recover" on:click={{recover()}}>Recover</button><button class="unchanged" on:click={{unchanged()}}>Unchanged</button><button class="edit" on:click={{edit()}}>Read draft</button></section>}}}}
 actor after{{reads output;view{{<p class="delivered">{{output.value}}</p>}}}}}}"#
    )
}
fn stale_policy() -> wodget::check::Policy {
    serde_json::from_value(serde_json::json!({"schema_version":3,"data":{"output":{"fields":{"value":"number"}}},"capabilities":{"publish":{"store":"output","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]},"after":{"reads":["output"],"uses":[]}}})).unwrap()
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_stale_arguments_gates_and_keyed_membership_suppress_delivery() {
    for (change, control) in [
        (
            "set selected=2;",
            r#"<button class="stale" on:click={send(selected)}>Delete selected</button>"#,
        ),
        (
            "set blocked=true;",
            r#"<button class="stale" disabled={blocked} on:click={send(1)}>Disabled</button>"#,
        ),
        (
            "set blocked=true;",
            r#"<section hidden={blocked}><button class="stale" on:click={send(1)}>Hidden</button></section>"#,
        ),
        (
            "set blocked=true;",
            r#"<section inert={blocked}><button class="stale" on:click={send(1)}>Inert</button></section>"#,
        ),
        (
            "set opened=false;",
            r#"{#if opened}<button class="stale" on:click={send(1)}>Conditional</button>{/if}"#,
        ),
        (
            "set rows=[2];",
            r#"{#each rows as row key row}<button class="stale" on:click={send(row)}>{row}</button>{/each}"#,
        ),
        (
            "set opened=false;",
            r#"<dialog open={opened} aria-label="Selected record"><button class="stale" on:click={send(1)}>Modal delete</button></dialog>"#,
        ),
    ] {
        super::run_browser(
            fixture::compile_policy(&stale_source(change, control), false, &stale_policy())
                .unwrap(),
            r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));const stale=q('.stale');q('.invalidate').click();await pause();expect(q('[data-runtime-error]'),'candidate failed');stale.click();await pause();expect(q('.delivered').textContent==='0','stale control dispatched nothing');const notice=q('[data-ifc-runtime-error]').shadowRoot.querySelector('[role=status]');expect(notice.textContent.includes('Some controls'),'suppression explained to user');q('.unchanged').click();await pause();expect(q('.delivered').textContent==='9','unchanged arguments still work despite unrelated render fault');q('.recover').click();await pause();expect(!q('[data-runtime-error]'),'unchanged recovery control works');
"#,
        );
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_native_edits_cannot_overwrite_a_changed_or_blocked_target() {
    for change in ["set draft=\"New canonical\";", "set blocked=true;"] {
        let source = stale_source(
            change,
            r#"<input class="stale" bind:value={draft} readonly={blocked}>"#,
        );
        super::run_browser(
            fixture::compile_policy(&source, true, &stale_policy()).unwrap(),
            r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));q('.invalidate').click();await pause();q('.stale').value='Should never publish';q('.stale').dispatchEvent(new Event('input',{bubbles:true}));await pause();q('.recover').click();await pause();expect(['Original','New canonical'].includes(q('.stale').value),'current model survives stale edit');expect(!q('[data-runtime-error]'),'recovered');
"#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_reload_checks_current_dirty_guard_and_exposes_only_coded_diagnostics() {
    for (newly_mounted, dirty) in [(false, true), (true, true), (false, false)] {
        let source=fixture::SOURCE.replace("style{", "record Guard{dirty:bool;answer:number;allow:bool;}record Prompt{id:number;}capability guard view(Guard)->Prompt;style{")
 .replace("actor main{", "actor main{uses guard;action ignored(){}")
 .replace("action fail_view(){set bad=true;}","action fail_view(){set draft=\"Unsaved secret marker\";set bad=true;}")
 .replace("view{<section class=\"box\">","view{<host capability=\"guard\" value={Guard{dirty:draft!=\"Initial draft\",answer:0,allow:false}} on:event={ignored()}></host><section class=\"box\">");
        let mut raw = serde_json::to_value(fixture::policy()).unwrap();
        raw["records"] = serde_json::json!({"Guard":{"dirty":"bool","answer":"number","allow":"bool"},"Prompt":{"id":"number"}});
        raw["actors"]["main"]["uses"] = serde_json::json!(["guard"]);
        raw["operations"] = serde_json::json!({"guard":{"kind":"view","input":{"record":"Guard"},"output":{"record":"Prompt"},"binding":"guard"}});
        raw["providers"] =
            serde_json::json!({"guard":{"transport":"host","adapter":"navigation_guard"}});
        let policy = serde_json::from_value(raw).unwrap();
        let source = if dirty {
            source
        } else {
            source.replace("set draft=\"Unsaved secret marker\";", "")
        };
        let source = if newly_mounted {
            source
                .replace(
                    "<host capability=\"guard\"",
                    "{#if bad}<host capability=\"guard\"",
                )
                .replace("</host><section", "</host>{/if}<section")
        } else {
            source
        };
        if !dirty {
            super::run_browser(
                fixture::compile_policy(&source, false, &policy).unwrap(),
                &format!(
                    "{SETUP}{}",
                    r#"window.confirm=()=>{throw Error('clean guard must not prompt');};await click('.fail');const prior=root();reload().click();await pause();expect(root()!==prior&&!notice(),'clean guard reloads without prompting');"#
                ),
            );
            continue;
        }
        super::run_browser(
            fixture::compile_policy(&source, false, &policy).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
let prompts=0,allow=false;window.confirm=()=>{prompts++;return allow;};await click('.fail');const prior=root();const diagnostic=JSON.parse(root().dataset.recoveryDiagnostic);expect(diagnostic.code&&diagnostic.binding&&diagnostic.source.line>0&&diagnostic.source.range,'stable binding and source diagnostic');expect(!root().dataset.recoveryDiagnostic.includes('Unsaved secret marker')&&!status().textContent.includes('Unsaved secret marker'),'diagnostics contain no state values');reload().click();await pause();expect(prompts===1&&root()===prior&&notice(),'current dirty guard prompts even though failed candidate never updated adapter');allow=true;reload().click();await pause();expect(prompts===2&&root()!==prior&&!notice(),'approval reloads only owning lifetime');
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_native_selection_rechecks_current_option_identity_and_availability() {
    for (change, control, interact) in [
        (
            "set option_id=\"b\";",
            r#"<input class="stale" type="radio" group="choice" option={option_id} bind:selected={choice}>"#,
            "el.checked=true;el.dispatchEvent(new Event('input',{bubbles:true}));",
        ),
        (
            "set rows=[\"b\"];",
            r#"<select class="stale" bind:value={selected}>{#each rows as row key row}<option value={row}>{row}</option>{/each}</select>"#,
            "el.selectedIndex=0;el.dispatchEvent(new Event('change',{bubbles:true}));",
        ),
        (
            "set blocked=true;",
            r#"<select class="stale" bind:value={selected}><option value="a">One</option><optgroup label="Group" disabled={blocked}><option value="b">Two</option></optgroup></select>"#,
            "el.selectedIndex=1;el.dispatchEvent(new Event('change',{bubbles:true}));",
        ),
        (
            "set opened=false;",
            r#"<select class="stale" multiple={opened} bind:value={choices}><option value="a">A</option><option value="b">B</option></select>"#,
            "el.options[0].selected=true;el.options[1].selected=true;el.dispatchEvent(new Event('change',{bubbles:true}));",
        ),
        (
            "set blocked=true;",
            r#"<select class="stale" bind:value={selected}><option value="a">One</option><option value="b" hidden={blocked}>Two</option></select>"#,
            "el.selectedIndex=1;el.dispatchEvent(new Event('change',{bubbles:true}));",
        ),
        (
            "set blocked=true;",
            r#"<select class="stale" bind:value={selected}><option value="a">One</option><optgroup label="Group" inert={blocked}><option value="b">Two</option></optgroup></select>"#,
            "el.selectedIndex=1;el.dispatchEvent(new Event('change',{bubbles:true}));",
        ),
    ] {
        let source=stale_source(change,control).replace("state bad:","state choice:option<text>=null;state option_id:text=\"a\";state choices:list<text>=[];state bad:").replace("<button class=\"edit\"",r#"<p class="selection">{value_or(choice,"none")}|{selected}|{length(choices)}</p><button class="edit""#);
        let source = source
            .replace("state selected:number=1", "state selected:text=\"a\"")
            .replace(
                "state rows:list<number>=[1,2]",
                "state rows:list<text>=[\"a\",\"b\"]",
            );
        super::run_browser(
            fixture::compile_policy(&source, false, &stale_policy()).unwrap(),
            &format!(
                r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));q('.invalidate').click();await pause();const el=q('.stale');{interact}await pause();q('.recover').click();await pause();expect(q('.selection').textContent==='none|a|0','stale native selection never changes current model');
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_host_notice_focus_and_escape_do_not_dispatch_actor_handlers() {
    let source = fixture::SOURCE
        .replace(
            "action show_popup(){set popup=true;}",
            "action show_popup(){set popup=true;}action observed(){set count=count+1;}",
        )
        .replace(
            "<section class=\"box\">",
            "<section class=\"box\" on:keydown={observed()}>",
        )
        .replace(
            "<p>Popup content</p>",
            "<input class=\"popup-input\" bind:value={draft} on:blur={observed()}><p>Popup content</p>",
        );
    super::run_browser(
        fixture::compile(&source, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
await click('.popup');q('.popup-input').focus();await pause();await click('.popup-fail');const panel=q('.popup-panel'),copy=panel.querySelector('[data-ifc-runtime-error]');copy.shadowRoot.querySelector('button').focus();await pause();document.documentElement.dataset.testKey='Escape';for(let i=0;i<200&&document.documentElement.dataset.testKey;i++)await pause();expect(!document.documentElement.dataset.testKey,'native Escape delivered');await pause();await click('.popup-recover');expect(panel.matches(':popover-open'),'host Escape did not invoke popup cancellation');expect(q('.counter').textContent==='0','host focus and key did not invoke actor blur or key handlers');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_stale_links_and_forms_cancel_browser_defaults() {
    let source=super::navigation_fixture::SOURCE.replace("actor main {", "actor main {state bad:bool=false;state destination:text=\"first\";action invalidate(){set destination=\"second\";set bad=true;}action recover(){set bad=false;}action form_item(target:text) lifetime actor{await go(Route::Item(Id{id:target}));}")
 .replace("view {",r#"view {<p>{if bad then substring("x",-1,1) else "Good"}</p><button class="invalidate" on:click={invalidate()}>Invalidate</button><button class="recover" on:click={recover()}>Recover</button><a class="stale-link" route:go={Route::Item(Id{id:destination})}>Go</a><form class="stale-form" on:submit={form_item(destination)}><button type="submit">Submit</button></form>"#);
    let source = source.replace("destination", "link_id");
    let output =
        fixture::compile_policy(&source, false, &super::navigation_fixture::policy()).unwrap();
    super::run_browser(
        output,
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30));q('.invalidate').click();await pause();const before=location.href,link=q('.stale-link');
for(const event of [new MouseEvent('click',{bubbles:true,cancelable:true,button:0}),new MouseEvent('click',{bubbles:true,cancelable:true,button:0,ctrlKey:true}),new MouseEvent('auxclick',{bubbles:true,cancelable:true,button:1})]){link.dispatchEvent(event);expect(event.defaultPrevented,'stale link default cancelled for every activation mode');}
const submit=new Event('submit',{bubbles:true,cancelable:true});q('.stale-form').dispatchEvent(submit);expect(submit.defaultPrevented,'submission stays host controlled');await pause();expect(location.href===before,'no stale navigation');
link.focus();document.documentElement.dataset.testKey='Enter';for(let i=0;i<200&&document.documentElement.dataset.testKey;i++)await pause();expect(!document.documentElement.dataset.testKey,'native Enter delivered');await pause();expect(location.href===before,'trusted stale activation cannot navigate');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_overlay_tracks_transformed_host_without_changing_actor_boxes() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
document.body.style.transform='translate(25px,15px) scale(0.8)';const before=geometry();await click('.fail');const box=root().getBoundingClientRect(),overlay=notice().getBoundingClientRect();expect(geometry()===before,'transformed retained failure changes no layout');expect(Math.abs(overlay.left-Math.max(0,box.left))<1&&Math.abs(overlay.top-Math.max(0,box.top))<1,'overlay compensates transformed fixed containing block '+JSON.stringify({box:box.toJSON(),overlay:overlay.toJSON(),style:notice().getAttribute('style')}));expect(Math.abs(overlay.width-box.width)<1,'overlay uses viewport width');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_out_of_flow_content_keeps_a_visible_reload_control() {
    let source = fixture::SOURCE.replace(
        ".box{",
        ".box{position:absolute;top:120px;left:20px;width:400px;",
    );
    super::run_browser(
        fixture::compile(&source, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
expect(root().getBoundingClientRect().height===0,'out-of-flow fixture');const before=geometry();await click('.fail');const box=q('.box').getBoundingClientRect(),overlay=notice().getBoundingClientRect();expect(geometry()===before,'no flow or position change');expect(overlay.width>0&&overlay.height>0&&Math.abs(overlay.top-box.top)<1&&Math.abs(overlay.left-box.left)<1,'notice overlays visible owned content despite empty root');reload().focus();expect(document.activeElement===notice(),'reload can receive focus');reload().click();await pause();expect(!notice()&&q('.draft').value==='Initial draft','out-of-flow actor reloads');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_notice_pointer_boundaries_are_not_actor_interactions() {
    let source = fixture::SOURCE.replace(
        "<section class=\"box\">",
        "<section class=\"box\" on:pointerenter={tick()} on:pointerleave={tick()}>",
    );
    super::run_browser(
        fixture::compile(&source, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
const move=async(x,y)=>{document.documentElement.dataset.testPointer=JSON.stringify({kind:'move',x,y});for(let i=0;i<200&&document.documentElement.dataset.testPointer;i++)await pause();expect(!document.documentElement.dataset.testPointer,'native pointer move');await pause();};
const box=q('.box').getBoundingClientRect();await move(box.left+10,box.bottom-10);expect(q('.counter').textContent==='1','ordinary enter dispatches');await click('.fail');const overlay=notice().getBoundingClientRect();await move(overlay.left+10,overlay.top+10);await move(box.left+10,box.bottom-10);await click('.recover');expect(q('.counter').textContent==='1','notice leave/enter transitions dispatch nothing');const outside=q('.before').getBoundingClientRect();await move(outside.left+5,outside.top+5);expect(q('.counter').textContent==='2','ordinary leave still dispatches');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_boxless_text_view_keeps_a_recovery_notice() {
    let source = r#"app "Text recovery"{layout workspace;style{div{display:contents;}}data output{value:number=0;}capability publish writes output.value;
actor main{uses publish;action fail_view(){invoke publish(1);}view{<button class="fail" on:click={fail_view()}>Fail text</button>}}
actor after{reads output;view{{if output.value>0 then substring("x",-1,1) else "Accepted text"}}}}"#;
    super::run_browser(
        fixture::compile_policy(source, false, &stale_policy()).unwrap(),
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30)),target=q('[data-compartment=after]');expect(target.getBoundingClientRect().height===0,'boxless text fixture');const range=document.createRange();range.selectNodeContents(target);const before=range.getBoundingClientRect();q('.fail').click();await pause();const notice=q('[data-ifc-actor=after] [data-ifc-runtime-error]'),rect=notice.getBoundingClientRect();expect(rect.width>0&&rect.height>0&&Math.abs(rect.top-before.top)<1,'visible text supplies recovery bounds');expect(target.textContent==='Accepted text','accepted text retained');const button=notice.shadowRoot.querySelector('button');button.focus();expect(document.activeElement===notice,'reload remains keyboard reachable');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_recovery_queued_actor_lifetime_drag_rechecks_admission_before_issuance() {
    let source=super::drag_engine_fixture::SOURCE.replace("actor main {","capability wait mutation(number)->number;actor main {uses wait;")
 .replace("action dropped(item:text,destination:text){", "action dropped(item:text,destination:text) concurrency queue lifetime actor{let result=await wait(0);");
    let mut raw = serde_json::to_value(super::drag_engine_fixture::policy()).unwrap();
    raw["actors"]["main"]["uses"] = serde_json::json!(["wait"]);
    raw["operations"] = serde_json::json!({"wait":{"kind":"mutation","input":"number","output":"number","binding":"wait"}});
    raw["providers"] = serde_json::json!({"wait":{"transport":"json","path":"/wait"}});
    let policy = serde_json::from_value(raw).unwrap();
    let mut output = fixture::compile_policy(&source, false, &policy).unwrap();
    let js = output.files.get_mut("app.js").unwrap();
    *js = js.replacen(
        "try{\n for(const d of Object.values(program.data))",
        "globalThis.recoveryDrag={actors};try{\n for(const d of Object.values(program.data))",
        1,
    );
    super::run_browser(
        output,
        r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,30)),wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('drag queue timeout');};const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause();};
let requests=0,release;const original=fetch;window.fetch=(url,options)=>url==='/wait'?(requests++,new Promise(resolve=>{release=()=>resolve(new Response('0',{headers:{'Content-Type':'application/json'}}));})):original(url,options);
const drop=async()=>{q('.source').focus();await key('Space');await key('ArrowRight');await key('Space');};await drop();await wait(()=>release);await drop();const actor=recoveryDrag.actors.get('main');expect(actor.actions.dropped.queue.length===1,'second typed drop queued');q('.duplicate').click();await pause();expect(q('[data-runtime-error]'),'candidate fails while drop waits');release();await wait(()=>!actor.actions.dropped.pending&&!actor.actions.dropped.queue.length);expect(requests===1&&actor.config.state.count.value===1,'started work keeps result; queued stale drag is never issued');q('.recover').click();await pause();expect(q('.count').textContent==='1','recovery retains only completed first drop');
"#,
    );
}
