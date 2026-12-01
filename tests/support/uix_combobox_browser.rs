use super::uix_combobox_fixture as fixture;
const SETUP: &str = r#"
const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,40));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('combobox timeout '+f);};
const p='.paper .ui-combobox-input',c='.compact .ui-combobox-input';
const active=s=>document.getElementById(q(s).getAttribute('aria-activedescendant'))?.getAttribute('aria-label')??null;
const open=s=>q(s).getAttribute('aria-expanded')==='true';
const key=async(s,key)=>{q(s).focus();document.documentElement.dataset.testKey=key;await wait(()=>!document.documentElement.dataset.testKey);await pause();};
const input=async(s,value)=>{q(s).focus();q(s).value=value;q(s).dispatchEvent(new Event('input',{bubbles:true}));await pause();};
const click=async s=>{q(s).click();await pause();};
const healthy=()=>expect(!q('[data-runtime-error],[data-ifc-runtime-error]'),'no render failure');
await wait(()=>q(p));healthy();
"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_combobox_free_text_commits_native_value_when_parent_refuses_query_echo() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(&fixture::refused_query_source(), static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
await input(c,'Unaccepted query');expect(q('.observed').textContent==='Unaccepted query'&&q(c).value==='','parent sees edit and its unchanged controlled query is rendered');
q(c).value='Native final';await key(c,'Enter');expect(q('.result').textContent==='free:Native final'&&!open(c),'Enter captures current native text even without a new input event');
await click('.external-query');expect(q(c).value==='Parent','changed parent prop still controls rendered value');
await input(c,'Ignored edit');expect(open(c)&&active(c)===null,'editing clears active option');q(c).value='';await key(c,'Enter');expect(q('.result').textContent==='free:'&&!open(c),'empty current native text is committed instead of parent prop');
await input(c,'Second native draft');const displayed=q(c).value;await key(c,'Enter');expect(q('.result').textContent==='free:'+displayed,'commit agrees with text currently displayed after controlled reconciliation');healthy();
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_combobox_search_debounces_and_rejects_late_generations() {
    super::run_browser(
        fixture::compile_policy(fixture::SEARCH_SOURCE, false, &fixture::search_policy()).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
 const original=globalThis.fetch,calls=[];
 globalThis.fetch=(url,init)=>{if(String(url)==='/demo-api/search')return new Promise(resolve=>calls.push({query:JSON.parse(init.body),signal:init.signal,finish:rows=>resolve(new Response(JSON.stringify(rows),{headers:{'content-type':'application/json'}}))}));return original(url,init);};
 await input(p,'a');await new Promise(r=>setTimeout(r,200));expect(calls.length===0&&q('.pending').textContent==='false','minimum query length avoids IO and pending');
 for(const term of ['ap','apr']){q(p).value=term;q(p).dispatchEvent(new Event('input',{bubbles:true}));}
 expect(calls.length===0,'debounce has not elapsed');await wait(()=>calls.length===1);expect(calls[0].query==='apr','pending debounce restarts with latest draft');
 await input(p,'ch');expect(calls[0].signal.aborted,'new generation retires in-flight query');await wait(()=>calls.length===2);
 calls[1].finish([{id:'c',name:'Cherry'}]);await wait(()=>q('.paper [role=option]')?.textContent==='Cherry');
 calls[0].finish([{id:'a',name:'Apple'}]);await pause();expect(q('.paper [role=option]').textContent==='Cherry','late old result ignored');
 await key(p,'ArrowDown');await key(p,'Escape');expect(!open(p),'closed');
 await input(p,'da');await wait(()=>calls.length===3);await key(p,'Escape');expect(calls[2].signal.aborted,'close retires current query');
 calls[2].finish([{id:'d',name:'Date'}]);await pause();expect(!open(p)&&!q('.paper [role=option]'),'late result cannot reopen popup or restore options');
 await input(p,'el');const before=calls.length;await key(p,'Escape');await new Promise(r=>setTimeout(r,200));expect(calls.length===before,'close cancels owned debounce timer');healthy();
 "#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_combobox_native_navigation_commit_and_pointer_focus() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(fixture::SOURCE, static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
 await key(p,'ArrowDown');expect(open(p)&&active(p)==='Apple','Down opens at first enabled');
 await key(p,'ArrowDown');expect(active(p)==='Cherry','disabled skipped');
 await key(p,'ArrowDown');expect(active(p)==='Cherry','clamps');
 await key(p,'Enter');expect(!open(p)&&q('.result').textContent==='chosen:c','Enter commits and closes');
 expect(q(p).value==='','controlled query not silently replaced');
 await key(p,'ArrowUp');expect(active(p)==='Cherry','Up opens at last');
 await key(p,'Escape');expect(!open(p)&&q('.result').textContent==='chosen:c','Escape does not change selection');
 await input(p,'a');expect(open(p)&&active(p)===null,'typing opens without implicit selection');
 await key(p,'ArrowDown');expect(active(p)==='Apple','navigation chooses filtered option');
 const option=q('.paper [role=option]'),r=option.getBoundingClientRect();
 document.documentElement.dataset.testClick=JSON.stringify([r.x+r.width/2,r.y+r.height/2]);await wait(()=>!document.documentElement.dataset.testClick);await pause();
 expect(document.activeElement===q(p)&&!open(p)&&q('.result').textContent==='chosen:a','pointer keeps input focus and commits');
 expect(q(c).value==='','other instance unchanged');healthy();
 "#
            ),
        );
    }
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_combobox_ime_editing_defaults_free_text_and_tab() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
 await input(p,'Zebra');
 const send=async(s,k,extra={})=>{const e=new KeyboardEvent('keydown',{key:k,bubbles:true,cancelable:true,...extra});q(s).dispatchEvent(e);await pause();return e;};
 expect(!(await send(p,'Enter')).defaultPrevented&&open(p),'no active option preserves form Enter');
 await input(p,'');await key(p,'ArrowDown');
 for(const k of ['Home','End','ArrowLeft','ArrowRight'])expect(!(await send(p,k)).defaultPrevented,'native text editing '+k);
 expect(!(await send(p,'Escape',{isComposing:true})).defaultPrevented&&open(p),'IME Escape preserves popup');
 expect(!(await send(p,'Enter',{isComposing:true})).defaultPrevented&&open(p),'IME Enter cannot commit');
 expect(!(await send(p,'ArrowDown',{ctrlKey:true})).defaultPrevented&&active(p)==='Apple','modified arrows untouched');
 await key(p,'Tab');expect(!open(p)&&document.activeElement!==q(p),'Tab closes and traverses');
 await input(c,'Zebra');await key(c,'Enter');expect(!open(c)&&q('.result').textContent==='free:Zebra','explicit free text mode');healthy();
 "#
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_combobox_controlled_updates_slots_lifetimes_and_status() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
 await key(p,'ArrowUp');await click('.reverse');expect(active(p)==='Cherry','reorder retains active stable key');
 await click('.remove');expect(active(p)===null,'removed active clears relationship');
 await click('.busy');await key(p,'ArrowDown');expect(q('.paper [role=status]').textContent==='Loading','loading announced outside selectable options');
 await click('.busy');await click('.fail');expect(q('.paper [role=status]').textContent==='Search failed','error is passive status');
 await click('.disable');expect(q(p).disabled&&!open(p)&&active(p)===null,'disabled input and popup');
 const previous=q('.result').textContent;q('.paper [role=option]').click();await pause();expect(q('.result').textContent===previous,'disabled synthetic click emits nothing');
 await click('.disable');await key(p,'ArrowDown');
 const retired=q('.paper [role=option]');await click('.mount');retired.click();await pause();expect(q('.result').textContent===previous,'retired option inert');
 await click('.mount');expect(!open(p)&&active(p)===null,'fresh lifetime is closed');
 document.body.style.width='320px';document.body.style.zoom='2';await key(p,'ArrowDown');expect(open(p),'narrow zoom interaction');healthy();
 await click('.duplicate');expect(q('[data-runtime-error]'),'duplicate candidates rejected');
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_observation_acceptance_order_retirement_and_static_execution() {
    let source = r#"app "Observe lifecycle"{layout workspace;actor main{
 state value:number=1;state amount:number=1;state present:bool=true;state calls:number=0;state history:text="";
 action seen(next:number){set calls=calls+1;set history=history+text(next);}
 action two(){set value=2;}action three(){set value=3;}action hide(){set present=false;}action show(){set present=true;}
 action bad(){set value=4;set amount=2;}action good(){set amount=1;}
 view{<button class="two" on:click={two()}>Two</button><button class="three" on:click={three()}>Three</button><button class="hide" on:click={hide()}>Hide</button><button class="show" on:click={show()}>Show</button><button class="bad" on:click={bad()}>Bad</button><button class="good" on:click={good()}>Good</button><meter min="0" max="1" value={amount}></meter>{#if present}<p on:observe={seen(value)}>Observed</p>{/if}<p class="history">{history}</p><p class="calls">{calls}</p>}
 }}"#;
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(source, static_mode).unwrap(),
            r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,50));await pause();
 expect(q('.history').textContent==='1','initial accepted snapshot');
 q('.two').click();q('.three').click();await pause();expect(q('.history').textContent==='123','each committed snapshot delivered in order');
 q('.two').click();q('.hide').click();await pause();expect(q('.history').textContent==='123','retired owner discards queued observation');
 q('.show').click();await pause();expect(q('.history').textContent==='1232','new owner receives initial observation');
 q('.bad').click();await pause();expect(q('[data-runtime-error]')&&q('.history').textContent==='1232','failed candidate does not publish');
 q('.good').click();await pause();expect(q('.history').textContent==='12324'&&!q('[data-runtime-error]'),'accepted recovery publishes latest input');
 await pause();expect(q('.calls').textContent==='5','unchanged arguments do not loop');
 "#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_combobox_invalidated_active_key_does_not_resurrect() {
    let source=fixture::SOURCE.replace("action remove()",r#"action restore(){set items=append(items,SelectionItem<text>{key:"c",label:"Cherry",disabled:false});}action toggle_cherry(){set items=map(items,item=>SelectionItem<text>{key:item.key,label:item.label,disabled:if item.key=="c" then !item.disabled else item.disabled});}action remove()"#)
 .replace("<h1>",r#"<button class="restore" on:click={restore()}>Restore</button><button class="toggle-cherry" on:click={toggle_cherry()}>Toggle Cherry</button><h1>"#);
    super::run_browser(
        fixture::compile(&source, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
 await key(p,'ArrowUp');expect(active(p)==='Cherry','initial highlight');
 q('.remove').click();q('.restore').click();await pause();expect(active(p)===null,'remove and restore before observation drain does not resurrect highlight');
 await key(p,'ArrowUp');expect(active(p)==='Cherry','explicit navigation highlights again');
 await click('.toggle-cherry');expect(active(p)===null,'disabled key clears');await click('.toggle-cherry');expect(active(p)===null,'reenabling does not restore stale highlight');
 await key(p,'Enter');expect(open(p)&&q('.result').textContent==='','no implicit commit after restoration');healthy();
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_combobox_invalid_timer_configuration_uses_safe_fallback() {
    for delay in ["150.5", "-1", "60001"] {
        let source = fixture::SEARCH_SOURCE
            .replace("(2,150)", &format!("(2,{delay})"))
            .replace(
                "<p class=\"pending\">",
                "<p class=\"delay\">{deadline.milliseconds}</p><p class=\"pending\">",
            );
        super::run_browser(
            fixture::compile_policy(&source, false, &fixture::search_policy()).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
   expect(q('.delay').textContent==='150','invalid configured delay becomes integer default');
   const original=globalThis.fetch;let called=false;
   globalThis.fetch=(url,init)=>{if(String(url)==='/demo-api/search'){called=true;return Promise.resolve(new Response('[]',{headers:{'content-type':'application/json'}}));}return original(url,init);};
   await input(p,'ab');await wait(()=>called);healthy();
  "#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_observation_caps_self_triggered_cascades() {
    let source = r#"app "Bounded observation"{layout workspace;actor main{state value:number=0;action advance(n:number){set value=n+1;}view{<p class="value" on:observe={advance(value)}>{value}</p><button>Still usable</button>}}}"#;
    super::run_browser(
        fixture::compile(source, false).unwrap(),
        r#"
 for(let i=0;i<200&&!document.querySelector('[data-observation-error]');i++)await new Promise(r=>setTimeout(r,20));
 expect(document.querySelector('[data-observation-error="OBSERVER_LIMIT"]'),'self-triggering cascade is explicitly capped');
 expect(document.querySelector('.value').textContent==='4096','no delivery beyond budget');
 document.querySelector('button').focus();expect(document.activeElement.tagName==='BUTTON','other native interaction remains available');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_observation_cancels_async_actor_lifetime_action_on_owner_retirement() {
    let source=fixture::SEARCH_SOURCE.replace("state selected:",r#"state observing:bool=false;state observed:number=0;action begin(){set observing=true;}action end(){set observing=false;}action observe() lifetime actor{let rows=await slow("observe");set observed=length(rows);}state selected:"#)
 .replace("capability search query", "capability slow mutation(text)->list<Row>;capability search query").replace("uses search,alarm;", "uses search,alarm,slow;")
 .replace("view{<section",r#"view{<button class="begin" on:click={begin()}>Begin</button><button class="end" on:click={end()}>End</button><p class="observed">{observed}</p>{#if observing}<p on:observe={observe()}>Owned observer</p>{/if}<section"#);
    super::run_browser(
        fixture::compile_policy(&source, false, &fixture::slow_policy()).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
  const original=globalThis.fetch;let signal,finish;
  globalThis.fetch=(url,init)=>{if(String(url)==='/demo-api/slow'){signal=init.signal;return new Promise(resolve=>{finish=()=>resolve(new Response('[{"id":"a","name":"Apple"}]',{headers:{'content-type':'application/json'}}));});}return original(url,init);};
  await click('.begin');await wait(()=>!!finish);await click('.end');expect(signal.aborted,'observer retains owner even when callback requests actor lifetime');
  finish();await pause();expect(q('.observed').textContent==='0','late completion cannot modify retired observation');healthy();
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_observation_child_retirement_cancels_view_behavior_without_stalling_other_observers() {
    let source=fixture::SEARCH_SOURCE.replace("actor main{",r#"behavior Watcher(){requires read:mutation(text)->list<Row>;state count:number=0;output total:number=count;expose run;action run(){let rows=await read("observe");set count=length(rows);}}actor main{"#)
 .replace("capability search query", "capability slow mutation(text)->list<Row>;capability search query").replace("uses search,alarm;", "uses search,alarm,slow;")
 .replace("state selected:",r#"use watch=Watcher() lifetime view{bind read=slow;output total=observed;action run=observe;}state observing:bool=false;state other:number=0;state seen:number=0;action begin(){set observing=true;}action end(){set observing=false;set other=1;}action accepted(n:number){set seen=n;}state selected:"#)
 .replace("view{<section",r#"view{<div behavior-scope="watch"><button class="begin" on:click={begin()}>Begin</button><button class="end" on:click={end()}>End</button>{#if observing}<p on:observe={observe()}>Owned child</p>{/if}<p class="observed">{observed}</p></div><p class="seen" on:observe={accepted(other)}>{seen}</p><section"#);
    super::run_browser(
        fixture::compile_policy(&source, false, &fixture::slow_policy()).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
  const original=globalThis.fetch,requests=[];
  globalThis.fetch=(url,init)=>{if(String(url)==='/demo-api/slow')return new Promise(resolve=>requests.push({signal:init.signal,finish:()=>resolve(new Response('[{"id":"a","name":"Apple"}]',{headers:{'content-type':'application/json'}}))}));return original(url,init);};
  await click('.begin');await wait(()=>requests.length===1);await click('.end');expect(requests[0].signal.aborted,'child lifetime aborts running view-behavior request');
  await wait(()=>q('.seen').textContent==='1');expect(q('.observed').textContent==='0','enclosing behavior stays mounted without late update');
  await click('.begin');await wait(()=>requests.length===2);expect(!requests[1].signal.aborted,'retired execution does not occupy remounted callback concurrency');
  requests[0].finish();await pause();expect(q('.observed').textContent==='0','ignored abort cannot commit later');
  requests[1].finish();await wait(()=>q('.observed').textContent==='1');healthy();
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_observation_retirement_defers_pending_view_and_live_queue_until_after_commit() {
    let source=fixture::SEARCH_SOURCE.replace("actor main{",r#"behavior Watcher(){requires read:mutation(text)->list<Row>;state count:number=0;output total:number=count;expose run;action run() concurrency queue{let rows=await read("observe");set count=length(rows);}}actor main{"#)
 .replace("capability search query", "capability slow mutation(text)->list<Row>;capability search query").replace("uses search,alarm;", "uses search,alarm,slow;")
 .replace("state selected:",r#"use watch=Watcher() lifetime view{bind read=slow;output total=observed;action run=observe;}state observing:bool=false;action begin(){set observing=true;}action end(){set observing=false;}state selected:"#)
 .replace("view{<section",r#"view{<div behavior-scope="watch"><button class="begin" on:click={begin()}>Begin</button><button class="end" on:click={end()}>End</button><button class="enqueue" on:click={observe()}>Queue</button>{#if observing}<p on:observe={observe()}>Owned child</p>{/if}<p class="observed">{observed}</p><p class="watch-pending">{observe.pending}</p></div><section"#);
    super::run_browser(
        fixture::compile_policy(&source, false, &fixture::slow_policy()).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
 const original=globalThis.fetch,requests=[];
 globalThis.fetch=(url,init)=>{if(String(url)==='/demo-api/slow')return new Promise(resolve=>requests.push({signal:init.signal,finish:()=>resolve(new Response('[{"id":"a","name":"Apple"}]',{headers:{'content-type':'application/json'}}))}));return original(url,init);};
 await click('.begin');await wait(()=>requests.length===1);expect(q('.watch-pending').textContent==='true','pending is a rendered dependency');
 await click('.enqueue');expect(requests.length===1,'ordinary queue waits');await click('.end');await wait(()=>requests.length===2);
 expect(requests[0].signal.aborted&&!requests[1].signal.aborted,'retirement cancels old execution and starts live queued intent');
 expect(!q('[data-recovery-error]'),'retirement does not recursively recover half-committed tree');healthy();
 requests[0].finish();await pause();expect(q('.observed').textContent==='0','old result stays stale');
 requests[1].finish();await wait(()=>q('.observed').textContent==='1'&&q('.watch-pending').textContent==='false');healthy();
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_observation_latest_cancellation_unblocks_fifo_without_unmount() {
    let source=fixture::SEARCH_SOURCE.replace("capability search query", "capability slow mutation(text)->list<Row>;capability search query").replace("uses search,alarm;", "uses search,alarm,slow;")
 .replace("state selected:",r#"state observing:bool=false;state other:number=0;state seen:number=0;state observed:number=0;action begin(){set observing=true;}action change(){set other=1;}action accepted(n:number){set seen=n;}action observe() concurrency latest lifetime actor{let rows=await slow("observe");set observed=length(rows);}state selected:"#)
 .replace("view{<section",r#"view{<button class="begin" on:click={begin()}>Begin</button><button class="external" on:click={observe()}>Replace observer</button><button class="change" on:click={change()}>Change</button>{#if observing}<p class="owner" on:observe={observe()}>Still mounted</p>{/if}<p class="seen" on:observe={accepted(other)}>{seen}</p><p class="observed">{observed}</p><section"#);
    super::run_browser(
        fixture::compile_policy(&source, false, &fixture::slow_policy()).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
 const original=globalThis.fetch,requests=[];
 globalThis.fetch=(url,init)=>{if(String(url)==='/demo-api/slow')return new Promise(resolve=>requests.push({signal:init.signal,finish:()=>resolve(new Response('[{"id":"a","name":"Apple"}]',{headers:{'content-type':'application/json'}}))}));return original(url,init);};
 await click('.begin');await wait(()=>requests.length===1);await click('.change');expect(q('.seen').textContent==='0','unrelated observer waits behind pending callback');
 await click('.external');await wait(()=>requests.length===2);expect(requests[0].signal.aborted&&q('.owner'),'latest cancels old request without retiring DOM');
 await wait(()=>q('.seen').textContent==='1');expect(q('.observed').textContent==='0','retired callback releases FIFO before either transport responds');
 requests[0].finish();await pause();expect(q('.observed').textContent==='0','late old callback stays stale');requests[1].finish();await wait(()=>q('.observed').textContent==='1');healthy();
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_observation_invalid_deferred_argument_rejects_candidate_and_all_siblings() {
    let source = r#"app "Observation argument admission"{layout workspace;actor main{
 state invalid:bool=false;state value:number=1;state calls:number=0;
 action bad(){set invalid=true;set value=2;}action good(){set invalid=false;}
 action seen(n:number){set calls=calls+1;}action receive(n:number){}
 view{<button class="bad" on:click={bad()}>Bad</button><button class="good" on:click={good()}>Good</button><p on:observe={seen(value)}>Sibling</p><p class="candidate" on:observe={receive(if invalid then 1/(length([event])-1) else value)}>{value}</p><p class="calls">{calls}</p>}
 }}"#;
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(source, static_mode).unwrap(),
            r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,60));await pause();expect(q('.calls').textContent==='1','initial valid observer');
 q('.bad').click();await pause();expect(q('[data-runtime-error="VALUE_REJECTED"]')&&q('.candidate').textContent==='1','nonfinite deferred argument rejects whole candidate');
 expect(!q('[data-recovery-error]'),'retained snapshot restored');q('.good').click();await pause();
 expect(q('.candidate').textContent==='2'&&q('.calls').textContent==='2','recovery delivers once; invalid candidate never delivered sibling');
 expect(!q('[data-runtime-error],[data-ifc-runtime-error]'),'valid recovery healthy');
 "#,
        );
    }
}
