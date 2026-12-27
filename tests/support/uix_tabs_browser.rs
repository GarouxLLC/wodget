use super::uix_tabs_fixture as fixture;
const SETUP: &str = r#"
const q=s=>document.querySelector(s),all=s=>[...document.querySelectorAll(s)],pause=()=>new Promise(r=>setTimeout(r,40));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('tabs timeout '+f);};
const tab=(label,root='.paper')=>all(root+' [role=tab]').find(el=>el.textContent.startsWith(label));
const selected=(root='.paper')=>q(root+' [role=tab][aria-selected=true]')?.textContent.split(' ')[0]??null;
const focus=()=>document.activeElement?.textContent.split(' ')[0];
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause();};
const click=async s=>{q(s).click();await pause();};
const healthy=()=>expect(!q('[data-runtime-error],[data-ifc-runtime-error]'),'no render failure');
await wait(()=>q('.paper [role=tab]'));healthy();
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_tabs_manual_navigation_and_relationships() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(fixture::SOURCE, static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
tab('Overview').focus();await key('ArrowRight');expect(focus()==='Activity'&&selected()==='Overview','manual skips disabled and only moves focus');
expect(all('.paper [role=tab][tabindex="0"]').length===1&&tab('Activity').tabIndex===0,'one roving tab stop');
await key('Enter');expect(selected()==='Activity','native Enter selects');
const panel=q('.paper [role=tabpanel]');expect(panel.id===tab('Activity').getAttribute('aria-controls')&&panel.getAttribute('aria-labelledby')===tab('Activity').id,'typed relationships');
await key('ArrowRight');expect(focus()==='History','next');await key('ArrowRight');expect(focus()==='Overview','wrap');await key('End');expect(focus()==='History','End');await key('Home');expect(focus()==='Overview','Home');await key('Space');expect(selected()==='Overview','native Space selects');
expect(selected('.compact')==='Overview'&&selected('.unstyled')==='Overview','other instances independent');healthy();
"#
            ),
        );
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_tabs_axis_rtl_automatic_and_native_defaults() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
await click('.automatic');tab('Overview').focus();await key('ArrowRight');expect(focus()==='Activity'&&selected()==='Activity','automatic movement selects');
await click('.direction');tab('Activity').focus();await key('ArrowRight');expect(focus()==='Overview'&&selected()==='Overview','RTL reverses horizontal arrows');
await click('.vertical');tab('Overview').focus();await key('ArrowDown');expect(focus()==='Activity','vertical down ignores RTL');
const send=(k,extra={})=>{const e=new KeyboardEvent('keydown',{key:k,bubbles:true,cancelable:true,...extra});document.activeElement.dispatchEvent(e);return e;};
expect(!send('ArrowRight').defaultPrevented,'off-axis native default');expect(!send('ArrowDown',{isComposing:true}).defaultPrevented,'IME untouched');expect(!send('ArrowDown',{ctrlKey:true}).defaultPrevented,'modified native default');await pause();expect(selected()==='Activity','ignored keys do not select');
await key('Tab');expect(!document.activeElement.matches('[role=tab]'),'Tab leaves roving list');healthy();
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_tabs_reconciliation_empty_reorder_and_disablement() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
tab('Activity').click();await pause();await click('.remove');expect(selected()==='History'&&q('.result').textContent==='d','removed selection picks next in old order');
await click('.reverse');expect(selected()==='History','reorder preserves controlled key');
await click('.remove');expect(selected()==='Overview','removed selection skips disabled');
await click('.disable');expect(all('.paper [role=tab]').every(t=>t.disabled&&t.tabIndex===-1),'globally disabled');
const before=q('.result').textContent;tab('Overview').dispatchEvent(new MouseEvent('click',{bubbles:true}));await pause();expect(q('.result').textContent===before,'disabled intent blocked');
await click('.disable');await click('.empty');expect(!q('.paper [role=tab]')&&!q('.paper [role=tabpanel]')&&q('.result').textContent==='empty','empty reconciliation emits null');healthy();
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_tabs_panel_lifetimes_controlled_echo_and_slots() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
await click('.paper .increment');expect(q('.paper .count').textContent==='1','slot owns state');tab('Activity').click();await pause();tab('Overview').click();await pause();expect(q('.paper .count').textContent==='0','default unmount resets panel state');
await click('.retain');await click('.paper [role=tabpanel]:not([hidden]) .increment');tab('Activity').click();await pause();expect(all('.paper [role=tabpanel][hidden]').every(p=>p.inert),'inactive retained panels hidden and inert');tab('Overview').click();await pause();expect(q('.paper [role=tabpanel]:not([hidden]) .count').textContent==='1','kept panel state survives');
tab('Overview').focus();await key('ArrowRight');await click('.external');expect(selected()==='History'&&tab('Activity').tabIndex===0,'controlled echo preserves transient active key');
document.body.style.width='320px';document.body.style.zoom='2';tab('Activity').focus();await key('Enter');expect(selected()==='Activity','narrow zoom keyboard usability');
const retired=tab('Activity');await click('.mount');retired.click();await pause();await click('.mount');expect(selected()==='Activity'&&tab('Activity').tabIndex===0,'fresh lifetime starts from controlled selection');healthy();
const original=all('.paper [role=tab]');await click('.duplicate');expect(q('[data-runtime-error]')&&all('.paper [role=tab]').every((t,i)=>t===original[i]),'duplicate candidate rejects atomically');
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_tabs_nearest_key_transition_matrix() {
    let source = r#"app "Nearest tabs"{import {nearest_tab} from "../../libraries/ui/tabs.wodget";layout workspace;actor main{view{
<p class="next">{value_or(nearest_tab::<text>(["a","d"],["a","b","c","d"],"c"),"none")}</p>
<p class="previous">{value_or(nearest_tab::<text>(["a"],["a","b","c","d"],"c"),"none")}</p>
<p class="new">{value_or(nearest_tab::<text>(["x"],["a","b"],"b"),"none")}</p>
<p class="empty">{value_or(nearest_tab::<text>([],["a"],"a"),"none")}</p>
<p class="numeric">{value_or(nearest_tab::<number>([0,3],[0,1,2,3],2),-1)}</p>
}}}"#;
    super::run_browser(
        fixture::compile(source, false).unwrap(),
        r#"const q=s=>document.querySelector(s).textContent;expect(q('.next')==='d'&&q('.previous')==='a'&&q('.new')==='x'&&q('.empty')==='none'&&q('.numeric')==='3','pure transition matrix including numeric keys');"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_tabs_panel_focus_falls_back_when_replaced_or_hidden() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
q('.paper .increment').focus();await click('.external');expect(focus()==='Overview'&&tab('Overview').tabIndex===0,'unmounted panel focus repairs to active tab');await key('ArrowRight');expect(focus()==='Activity','navigation continues from restored active tab');
await click('.retain');tab('Overview').click();await pause();q('.paper [role=tabpanel]:not([hidden]) .increment').focus();await click('.external');expect(focus()==='Overview'&&tab('Overview').tabIndex===0,'hidden inert panel focus repairs to active tab');await key('ArrowRight');expect(focus()==='Activity','retained panel restoration preserves navigation origin');healthy();
"#
        ),
    );
}
