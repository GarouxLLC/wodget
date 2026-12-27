use super::uix_notices_fixture as fixture;
const SETUP: &str = r#"
const q=s=>document.querySelector(s),all=s=>[...document.querySelectorAll(s)],pause=()=>new Promise(r=>setTimeout(r,30));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('notice timeout '+f);};
const click=async s=>{q(s).click();await pause();},cards=()=>all('.paper .ui-notice'),card=t=>cards().find(el=>el.querySelector('.ui-notice-message').textContent===t);
const healthy=()=>expect(!q('[data-runtime-error],[data-ifc-runtime-error]'),'no render failure');
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause();};
await wait(()=>cards().length===2);healthy();
"#;
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_notices_live_regions_actions_slots_and_independent_themes() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(fixture::SOURCE, static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
const polite=q('.paper [role=status]'),errors=q('.paper [role=alert]');expect(polite&&errors,'always-mounted announcement channels');expect(!polite.querySelector('button,input')&&!errors.querySelector('button,input'),'announcements contain messages only');
expect(q('.unstyled .ui-notice')&&q('.compact .ui-notice'),'unstyled and second theme');const saved=card('Synthetic company saved');saved.querySelector('.detail').click();await pause();expect(saved.querySelector('.detail-count').textContent==='1','typed slot local state');
q('.outside').focus();await click('.add');expect(document.activeElement===q('.outside'),'arrival never steals focus');expect(saved===card('Synthetic company saved')&&saved.querySelector('.detail-count').textContent==='1','keyed slot state retained');expect(polite===q('.paper [role=status]')&&errors===q('.paper [role=alert]'),'live regions retained');
card('Synthetic company archived').querySelector('.ui-notice-action').focus();await key('Enter');expect(q('.result').textContent==='undo archive'&&!card('Synthetic company archived'),'typed Undo activated by keyboard');
await click('.disable');saved.querySelector('.ui-notice-dismiss').click();await pause();expect(card('Synthetic company saved'),'disabled dismissal suppressed');await click('.disable');
document.body.style.width='320px';document.body.style.zoom='2';saved.querySelector('.ui-notice-dismiss').focus();await key('Space');expect(!card('Synthetic company saved')&&q('.result').textContent==='dismissed:saved','native dismissal at narrow zoom');expect(q('.compact .ui-notice'),'other queue unaffected');
await click('.mount');expect(!q('.paper'),'unmounted');await click('.mount');expect(cards().every(el=>el.querySelector('.detail-count').textContent==='0'),'new slot lifetime');healthy();
"#
            ),
        );
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_notices_overflow_records_drops_and_retains_pending_errors() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
for(let i=0;i<6;i++)await click('.add');expect(cards().length===4&&q('.drops').textContent==='4'&&q('.total').textContent==='4','oldest nonerrors dropped with receipts');expect(!card('Synthetic company saved')&&card('Queued synthetic notice 6'),'newest nonerrors retained');
for(let i=0;i<6;i++)await click('.add-error');expect(cards().length===4&&cards().every(el=>el.classList.contains('ui-notice-error')),'errors prioritized');expect(q('.total').textContent==='6'&&q('.drops').textContent==='8','no error silently dropped');expect(q('.ui-notices-pending').textContent.startsWith('2 '),'pending error count visible');
cards()[0].querySelector('.ui-notice-dismiss').click();await pause();expect(cards().length===4&&q('.total').textContent==='5'&&q('.ui-notices-pending').textContent.startsWith('1 '),'dismissal reveals waiting error');await click('.narrow');expect(cards().length===2&&q('.total').textContent==='5'&&q('.ui-notices-pending').textContent.startsWith('3 '),'smaller capacity preserves pending errors');healthy();
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_notices_duplicate_in_nonvisible_queue_rejects_candidate() {
    let source = fixture::SOURCE.replace(
        "key: \"saved\",\n          token: \"duplicate\"",
        "key: \"e1\",\n          token: \"duplicate\"",
    );
    assert_ne!(source, fixture::SOURCE);
    super::run_browser(
        fixture::compile(&source, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
for(let i=0;i<5;i++)await click('.add-error');const before=q('.paper').innerHTML;await click('.duplicate');expect(q('[data-runtime-error]'),'duplicate excluded nonerror still rejects');expect(q('.paper').innerHTML===before,'last accepted view retained');
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_notices_pure_queue_matrix_and_factory_defaults() {
    let mut rows = vec![];
    let mut expected = vec![];
    for count in 0..=8usize {
        for error_count in 0..=count {
            for maximum in [0usize, 1, 2, 4, 5] {
                let capacity = if (1..=4).contains(&maximum) {
                    maximum
                } else {
                    4
                };
                let errors: Vec<_> = (0..count).filter(|i| *i < error_count).collect();
                let nonerrors: Vec<_> = (0..count).filter(|i| *i >= error_count).collect();
                let non_capacity = capacity.saturating_sub(error_count);
                let visible: Vec<_> = errors
                    .iter()
                    .take(capacity)
                    .chain(
                        nonerrors
                            .iter()
                            .skip(nonerrors.len().saturating_sub(non_capacity)),
                    )
                    .copied()
                    .collect();
                let dropped: Vec<_> = nonerrors
                    .iter()
                    .take(count.saturating_sub(capacity))
                    .copied()
                    .collect();
                let items = (0..count).map(|i| format!("{{identity:{{key:{i},token:\"v1\"}},kind:\"{}\",message:\"Item\",action:null,timeout:null}}", if i < error_count {"error"} else {"info"})).collect::<Vec<_>>().join(",");
                rows.push(format!(
                    "{{id:{},maximum:{maximum},items:[{items}]}}",
                    rows.len()
                ));
                expected.push(serde_json::json!({"visible":visible,"dropped":dropped,"pending":error_count.saturating_sub(capacity)}));
            }
        }
    }
    let source = format!(
        r#"app "Queue matrix"{{import {{Notice,NoticeIdentity,NoticeKind,notice,visible_notices,dropped_notices,pending_errors}} from "../../libraries/ui/notices.wodget";layout workspace;
record Case{{id:number;maximum:number;items:list<Notice<number,text>>;}}
actor main{{state cases:list<Case>=[{}];view{{
<p class="defaults">{{has_value(notice::<number,text>(NoticeIdentity<number>{{key:0,token:"v"}},NoticeKind::literal("error"),"Error",null).timeout)}}|{{value_or(notice::<number,text>(NoticeIdentity<number>{{key:1,token:"v"}},NoticeKind::literal("info"),"Info",null).timeout,0)}}</p>
{{#each cases as c key c.id}}<section class="case"><p class="visible">{{#each visible_notices::<number,text>(c.items,c.maximum) as n key n.identity.key}}<span>{{n.identity.key}}</span>{{/each}}</p><p class="dropped">{{#each dropped_notices::<number,text>(c.items,c.maximum) as n key n.key}}<span>{{n.key}}</span>{{/each}}</p><p class="pending">{{pending_errors::<number,text>(c.items,c.maximum)}}</p></section>{{/each}}
}}}}}}"#,
        rows.join(",")
    );
    let mut policy = fixture::policy();
    policy.operations.clear();
    policy.providers.clear();
    policy.actors.get_mut("main").unwrap().uses.clear();
    super::run_browser(
        fixture::compile_policy(&source, false, &policy).unwrap(),
        &format!(
            r#"expect(document.querySelector('.defaults').textContent==='false|5000','factory timeout defaults');const expected={};const cases=[...document.querySelectorAll('.case')];expect(cases.length===expected.length,'entire matrix');for(let i=0;i<cases.length;i++){{const c=cases[i],e=expected[i];for(const key of ['visible','dropped'])expect(JSON.stringify([...c.querySelectorAll('.'+key+' span')].map(n=>Number(n.textContent)))===JSON.stringify(e[key]),key+' case '+i);expect(Number(c.querySelector('.pending').textContent)===e.pending,'pending case '+i);}}expect(!document.querySelector('[data-runtime-error]'),'healthy matrix');"#,
            serde_json::to_string(&expected).unwrap()
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_notices_timer_replacement_hover_focus_and_unmount() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
const originalSet=globalThis.setTimeout,originalClear=globalThis.clearTimeout,realNow=performance.now.bind(performance);let now=0,next=1;const pending=new Map();
Object.defineProperty(performance,'now',{configurable:true,value:()=>now});globalThis.setTimeout=(fn,ms)=>{const id=next++;pending.set(id,{fn,ms});return id;};globalThis.clearTimeout=id=>pending.delete(id);
const settle=async()=>{for(let i=0;i<20;i++)await Promise.resolve();},act=async s=>{q(s).click();await settle();},scheduled=()=>[...pending.values()],run=()=>{const [id,t]=[...pending][0];pending.delete(id);t.fn();};
await act('.timed');expect(scheduled().length===1&&scheduled()[0].ms===500,'explicit owned timer');const timed=card('Timed Undo'),old=scheduled()[0].fn;
now=100;timed.dispatchEvent(new PointerEvent('pointerenter'));await settle();expect(pending.size===0,'hover pauses');timed.querySelector('.ui-notice-action').focus();await settle();timed.dispatchEvent(new PointerEvent('pointerleave'));await settle();expect(pending.size===0,'focus independently keeps paused');
now=900;q('.outside').focus();await settle();expect(scheduled()[0].ms===400,'resumes remaining time only after both exit');old();await settle();expect(card('Timed Undo'),'cancelled callback cannot expire');
await act('.replace');expect(card('Replacement timed notice')&&scheduled()[0].ms===500,'new token resets timer');await act('.stale');expect(card('Replacement timed notice'),'old token receipt cannot dismiss replacement');
now=1400;run();await settle();expect(!card('Replacement timed notice')&&q('.result').textContent==='expired:timed','matching expiry removes only current token');
await act('.timed');const retired=scheduled()[0].fn;await act('.mount');expect(pending.size===0,'unmount cancels');retired();await settle();await act('.mount');expect(card('Timed Undo')&&scheduled()[0].ms===500,'fresh mount starts fresh owner');
globalThis.setTimeout=originalSet;globalThis.clearTimeout=originalClear;Object.defineProperty(performance,'now',{configurable:true,value:realNow});healthy();
"#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_notices_native_hover_focus_and_real_expiry() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
await click('.pause');await click('.timed');const timed=card('Timed Undo');timed.querySelector('.ui-notice-action').focus();await pause();await click('.pause');await new Promise(r=>setTimeout(r,550));expect(card('Timed Undo'),'native focus keeps action reachable');
const move=async el=>{el.scrollIntoView();const r=el.getBoundingClientRect();document.documentElement.dataset.testPointer=JSON.stringify({kind:'move',x:r.x+r.width/2,y:r.y+r.height/2});await wait(()=>!document.documentElement.dataset.testPointer);await pause();};
await move(timed.querySelector('.ui-notice-message'));q('.outside').focus();await pause();await new Promise(r=>setTimeout(r,550));expect(card('Timed Undo'),'native hover independently keeps action reachable');await move(q('.outside'));await wait(()=>!card('Timed Undo'));expect(q('.result').textContent==='expired:timed','real expiry after boundaries leave');healthy();
"#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_notices_commit_removal_reconciles_focus_pause_and_tokens_never_replay() {
    let source=fixture::SOURCE.replace("state mounted:","state detail_visible:bool=true;action remove_controls(){set detail_visible=false;set items=map(items,item=>Notice<text,text>{identity:item.identity,kind:item.kind,message:item.message,action:null,timeout:item.timeout});}state mounted:")
        .replace("<Detail></Detail>","{#if detail_visible}<Detail></Detail>{/if}")
        .replace("<h1>","<button class=\"remove-controls\" on:click={remove_controls()}>Remove controls</button><h1>");
    for selector in [".ui-notice-action", ".detail"] {
        super::run_browser(
            fixture::compile(&source, false).unwrap(),
            &format!(
                "{SETUP}{}",
                format_args!(
                    r#"
await click('.pause');await click('.timed');card('Timed Undo').querySelector('{selector}').focus();await pause();await click('.pause');await new Promise(r=>setTimeout(r,550));expect(card('Timed Undo'),'focus paused before removal');
await click('.remove-controls');expect(!card('Timed Undo').querySelector('{selector}'),'focused control removed without a new focus gesture');await wait(()=>!card('Timed Undo'));expect(q('.result').textContent==='expired:timed','accepted removal releases pause');
await click('.timed');expect(card('Timed Undo'),'new occurrence cannot consume retained old receipt');await click('.replace');await new Promise(r=>setTimeout(r,150));await click('.replace');expect(card('Replacement timed notice'),'every replacement gets a fresh token');await wait(()=>!card('Replacement timed notice'));healthy();
"#
                )
            ),
        );
    }
}
