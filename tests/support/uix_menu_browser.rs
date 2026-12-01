use super::uix_menu_fixture as fixture;
const SETUP: &str = r#"
const q=s=>document.querySelector(s),all=s=>[...document.querySelectorAll(s)],pause=()=>new Promise(r=>setTimeout(r,40));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('menu timeout '+f);};
const trigger=()=>q('.paper .ui-menu-trigger'),item=label=>all('.paper .ui-menu-item').find(el=>el.textContent.startsWith(label));
const open=()=>trigger().getAttribute('aria-expanded')==='true',focused=()=>document.activeElement?.textContent.split(' ')[0];
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause();};
const click=async s=>{q(s).click();await pause();};
const healthy=()=>expect(!q('[data-runtime-error],[data-ifc-runtime-error]'),'no render failure');
await wait(()=>trigger());healthy();
const closedVisually=()=>all('.ui-menu-panel[hidden]').every(el=>getComputedStyle(el).display==='none'&&el.getClientRects().length===0);
expect(closedVisually(),'closed menus have no rendered box under all themes');
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_menu_empty_and_all_disabled_preserve_trigger_exit() {
    let source=fixture::SOURCE.replace("state open:",r#"action clear_items(){set items=[];}action disable_items(){set items=map(items,item=>MenuItem<text>{key:item.key,label:item.label,checked:item.checked,disabled:true});}state open:"#).replace("<h1>",r#"<button class="clear-items" on:click={clear_items()}>Clear</button><button class="disable-items" on:click={disable_items()}>Disable items</button><h1>"#);
    super::run_browser(
        fixture::compile(&source, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
await click('.disable-items');trigger().focus();await key('ArrowDown');expect(open()&&document.activeElement===trigger(),'all-disabled open retains trigger');await key('Escape');expect(!open(),'Escape works from trigger');
await click('.clear-items');trigger().focus();await key('Enter');expect(open()&&document.activeElement===trigger(),'empty open retains trigger');await key('Escape');expect(!open()&&document.activeElement===trigger(),'empty popup exits');healthy();
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_menu_native_open_navigation_choose_and_escape() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(fixture::SOURCE, static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
trigger().focus();await key('Enter');expect(open()&&focused()==='Archive','Enter opens first enabled');
await key('ArrowDown');expect(focused()==='Compact','disabled skipped');await key('ArrowDown');expect(focused()==='Details','next');await key('ArrowDown');expect(focused()==='Archive','wrap');await key('End');expect(focused()==='Details','End');await key('Home');expect(focused()==='Archive','Home');
await key('Escape');expect(!open()&&document.activeElement===trigger(),'Escape closes and restores trigger');
await key('ArrowUp');expect(open()&&focused()==='Details','trigger Up opens last');await key('Enter');expect(!open()&&q('.result').textContent==='d'&&document.activeElement===trigger(),'native Enter chooses after close');
await key('Space');expect(open()&&focused()==='Archive','Space opens');await key('Escape');healthy();
"#
            ),
        );
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_menu_checked_state_pointer_and_tab_defaults() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
trigger().focus();await key('ArrowDown');expect(item('Compact').getAttribute('role')==='menuitemcheckbox'&&item('Compact').getAttribute('aria-checked')==='false','checked item has typed semantics');
const rect=item('Compact').getBoundingClientRect();document.documentElement.dataset.testClick=JSON.stringify([rect.x+rect.width/2,rect.y+rect.height/2]);await wait(()=>!document.documentElement.dataset.testClick);await pause();expect(!open()&&closedVisually()&&q('.result').textContent==='c','native pointer activation closes visually and emits');trigger().focus();await key('Enter');expect(item('Compact').getAttribute('aria-checked')==='true','controlled checked echo');
await key('Tab');expect(!open()&&document.activeElement===q('.after'),'Tab closes and follows native order');
trigger().focus();await key('Enter');const send=(k,extra={})=>{const e=new KeyboardEvent('keydown',{key:k,bubbles:true,cancelable:true,...extra});document.activeElement.dispatchEvent(e);return e;};
expect(!send('Escape',{isComposing:true}).defaultPrevented,'IME default');expect(!send('ArrowDown',{ctrlKey:true}).defaultPrevented,'modified default');await pause();expect(open()&&focused()==='Archive','ignored keys retain selection');await key('Escape');healthy();
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_menu_closes_before_intent_even_without_parent_echo() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
trigger().focus();await key('Enter');await click('.refuse');item('Archive').click();await pause();expect(!open()&&closedVisually()&&q('.paper [role=menu]').hidden&&q('.result').textContent==='a','local close precedes intent even when parent refuses false echo');
trigger().click();await pause();expect(open(),'new explicit trigger gesture can reopen');await click('.close');expect(!open(),'external false closes');await click('.refuse');trigger().click();await pause();expect(open(),'later normal echo opens');healthy();
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_menu_refused_open_cannot_focus_on_later_external_open() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(&fixture::refusal_source(), static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
await click('.refuse');trigger().focus();await key('ArrowUp');expect(!open()&&document.activeElement===trigger(),'parent refused opening');
await click('.external-open');expect(open()&&document.activeElement===trigger(),'unrelated opening cannot consume refused gesture focus');
await click('.close');await click('.refuse');trigger().focus();await key('ArrowDown');expect(open()&&focused()==='Archive','new accepted gesture still focuses');healthy();
"#
            ),
        );
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_menu_reorder_removal_disablement_and_lifetimes() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
trigger().focus();await key('ArrowDown');await key('ArrowDown');await click('.reverse');expect(focused()==='Compact','reorder retains keyed node');await click('.remove');expect(!item('Compact'),'removed option retired');
trigger().focus();await key('ArrowUp');const old=q('.result').textContent,retired=item('Details');await click('.disable');retired.click();await pause();expect(!open()&&trigger().disabled&&q('.result').textContent===old,'disabled popup cannot choose');
await click('.disable');trigger().click();await pause();const stale=item('Details');await click('.mount');stale.click();await pause();expect(q('.result').textContent===old,'retired lifetime cannot choose');await click('.mount');healthy();
expect(q('.compact .ui-menu-trigger').getAttribute('aria-expanded')==='false','other instance independent');
document.body.style.width='320px';document.body.style.zoom='2';trigger().focus();await key('ArrowDown');expect(open(),'narrow zoom keyboard opens');healthy();await click('.duplicate');expect(q('[data-runtime-error]'),'duplicate open candidate rejects');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_menu_delayed_open_focus_is_owned_by_the_requesting_gesture() {
    let source = fixture::SOURCE
        .replace("state open:", "state opening_pending:bool=false;state open:")
        .replace("open={open}", "open={open} opening={opening_pending}")
        .replace(
            "capability focus_input mutation",
            "capability delay mutation(bool)->bool; capability focus_input mutation",
        )
        .replace("uses focus_input;", "uses focus_input,delay;")
        .replace(
            "set open = value;",
            "set opening_pending=value;let accepted = await delay(value); set open = accepted;set opening_pending=false;",
        );
    let mut policy = serde_json::to_value(fixture::policy()).unwrap();
    policy["actors"]["main"]["uses"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("delay"));
    policy["operations"]["delay"] =
        serde_json::json!({"kind":"mutation","input":"bool","output":"bool","binding":"delay"});
    policy["providers"]["delay"] = serde_json::json!({"transport":"json","path":"/demo-api/open"});
    let policy = serde_json::from_value(policy).unwrap();
    super::run_browser(
        fixture::compile_policy(&source, false, &policy).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
const original=globalThis.fetch,calls=[];globalThis.fetch=(url,init)=>{if(String(url)==='/demo-api/open'){if(!JSON.parse(init.body))return Promise.resolve(new Response('false',{headers:{'content-type':'application/json'}}));return new Promise(resolve=>calls.push(()=>resolve(new Response('true',{headers:{'content-type':'application/json'}}))));}return original(url,init);};
trigger().focus();await key('ArrowUp');await wait(()=>calls.length===1);expect(!open()&&document.activeElement===trigger(),'pending parent acceptance keeps focus');calls[0]();await wait(()=>open()&&focused()==='Details');expect(item('Details').tabIndex===0,'delayed last-item focus matches active');await key('Enter');expect(!open()&&q('.result').textContent==='d','delayed open supports normal choice');
trigger().focus();await key('Enter');await wait(()=>calls.length===2);q('.after').focus();await pause();calls[1]();await wait(()=>open());expect(document.activeElement===q('.after'),'leaving cancels pending focus even if parent later opens');await click('.close');
trigger().focus();await key('ArrowDown');await wait(()=>calls.length===3);await click('.disable');q('.after').focus();calls[2]();await pause();await click('.disable');await pause();expect(document.activeElement===q('.after'),'disable cancels pending focus');healthy();
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_menu_open_focus_survives_an_earlier_async_output() {
    let source = fixture::SOURCE
        .replace(
            "capability focus_input mutation",
            "capability delay mutation(text)->bool; capability focus_input mutation",
        )
        .replace("uses focus_input;", "uses focus_input,delay;")
        .replace(
            "action choose(key: text) {",
            "action choose(key: text) {let accepted=await delay(key);",
        );
    let mut policy = serde_json::to_value(fixture::policy()).unwrap();
    policy["actors"]["main"]["uses"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("delay"));
    policy["operations"]["delay"] =
        serde_json::json!({"kind":"mutation","input":"text","output":"bool","binding":"delay"});
    policy["providers"]["delay"] =
        serde_json::json!({"transport":"json","path":"/demo-api/choose"});
    let policy = serde_json::from_value(policy).unwrap();
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile_policy(&source, static_mode, &policy).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
const original=globalThis.fetch,calls=[];globalThis.fetch=(url,init)=>String(url)==='/demo-api/choose'?new Promise(resolve=>calls.push(()=>resolve(new Response('true',{headers:{'content-type':'application/json'}})))):original(url,init);
trigger().focus();await key('Enter');expect(open()&&focused()==='Archive','initial synchronous opening focuses');await key('Enter');await wait(()=>calls.length===1);expect(!open()&&q('.result').textContent==='','earlier chosen output remains awaiting IO');
trigger().focus();await key('ArrowUp');expect(open()&&focused()==='Details','unrelated async output does not delay changed handler or consume its focus request');calls[0]();await wait(()=>q('.result').textContent==='a');expect(open()&&focused()==='Details','older completion does not steal focus');await key('Escape');healthy();
"#
            ),
        );
    }
}
