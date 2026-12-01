use wodget::{
    check, parser,
    web::{self, profile::Profile},
};
fn run(source: &str, script: &str) {
    let program = parser::parse(source).unwrap();
    let mut out = web::emit(
        &check::check_profile(&program, &super::uix_fixture::policy(), Profile::Uix1).unwrap(),
    );
    let js = out.files.get_mut("app.js").unwrap();
    *js = js.replacen(
        "try{\n for(const d of Object.values(program.data))",
        "globalThis.outputsTest={actors};\ntry{\n for(const d of Object.values(program.data))",
        1,
    );
    super::run_browser(out, script);
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_outputs_commit_child_state_before_delivering_and_consume_omitted_listeners() {
    run(
        include_str!("../../examples/uix-outputs.wodget"),
        r#"
      const first=document.querySelectorAll('.counter')[0],second=document.querySelectorAll('.counter')[1];
      first.querySelector('button').click();
      expect(first.querySelector('span').textContent==='1','child state committed synchronously');
      expect(document.querySelector('.received').textContent==='0','parent not reentered');
      await Promise.resolve();
      expect(document.querySelector('.received').textContent==='1','queued parent delivery: '+outputsTest.actors.get('main').message);
      second.querySelector('button').click();await Promise.resolve();
      expect(second.querySelector('span').textContent==='1'&&document.querySelector('.received').textContent==='1','optional omission preserves local update');
      expect(!document.querySelector('[data-runtime-error]'),'no runtime rejection');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_outputs_forward_fifo_payloads_and_lexical_keyed_captures() {
    run(
        r#"app "Forward"{layout workspace;
      component Inner{event changed:number;state value:number=0;action send(){set value=value+1;emit changed(value);set value=value+1;emit changed(value);}view{<button class="send" on:click={send()}>Send</button>}}
      component Outer{prop key:text;event changed:text;action forward(v:number){emit changed(key+if v==1 then "a" else "b");}view{<Inner on:changed={forward(event)}></Inner>}}
      actor main{state rows:list<text>=["A","B"];state log:text="";action receive(row:text,value:text){set log=log+row+value;}action reverse_rows(){set rows=reverse(rows);}view{<button class="reverse" on:click={reverse_rows()}>Reverse</button>{#each rows as row key row}<Outer key={row} on:changed={receive(row,event)}></Outer>{/each}<p>{log}</p>}}}"#,
        r#"
      document.querySelector('.send').click();await Promise.resolve();await Promise.resolve();
      expect(document.querySelector('p').textContent==='AAaAAb','nested FIFO and captured payloads');
      document.querySelector('.reverse').click();document.querySelector('.send').click();await Promise.resolve();await Promise.resolve();
      expect(document.querySelector('p').textContent==='AAaAAbBBaBBb','keyed reorder retains correct output captures');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_outputs_capture_parent_component_state_in_nested_listeners() {
    run(
        r#"app "Parent state"{layout workspace;
      component Inner{event changed:number;action send(){emit changed(1);}view{<button class="send" on:click={send()}>Send</button>}}
      component Outer{event changed:number;state n:number=5;action increment(){set n=n+1;}action forward(v:number,base:number){emit changed(base+v);}view{<button class="increment" on:click={increment()}>Increment</button><Inner on:changed={forward(event,n)}></Inner>}}
      actor main{state value:number=0;action receive(v:number){set value=v;}view{<Outer on:changed={receive(event)}></Outer><p>{value}</p>}}}"#,
        r#"
      document.querySelector('.send').click();await Promise.resolve();expect(document.querySelector('p').textContent==='6','nested listener captures parent state');
      document.querySelector('.increment').click();document.querySelector('.send').click();await Promise.resolve();expect(document.querySelector('p').textContent==='7','capture refreshed by committed parent state');
      expect(!document.querySelector('[data-runtime-error]'),'no inaccessible parent scope');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_outputs_drop_on_failure_detach_and_segment_overflow() {
    run(
        r#"app "Failure"{layout workspace;
      component Child{event changed:number;state n:number=0;action fail_after(){set n=1;emit changed(1);set n=1/0;}action burst(){for item in [1,2,3,4,5,6,7,8,9] limit 9 {for other in [1,2,3,4,5,6,7,8,9] limit 9 {emit changed(item);}}}action send(){emit changed(2);}view{<button class="fail" on:click={fail_after()}>Fail</button><button class="burst" on:click={burst()}>Burst</button><button class="send" on:click={send()}>Send</button><span>{n}</span>}}
      actor main{state open:bool=true;state value:number=0;action toggle(){set open=!open;}action receive(v:number){set value=value+v;}view{<button class="toggle" on:click={toggle()}>Toggle</button>{#if open}<Child on:changed={receive(event)}></Child>{/if}<p>{value}</p>}}}"#,
        r#"
      document.querySelector('.fail').click();await Promise.resolve();expect(document.querySelector('p').textContent==='0'&&document.querySelector('span').textContent==='1','failed segment discards emissions without rolling back writes');
      document.querySelector('.burst').click();await Promise.resolve();expect(document.querySelector('p').textContent==='0','overflow discards entire undelivered segment');
      document.querySelector('.send').click();document.querySelector('.toggle').click();document.querySelector('.toggle').click();await Promise.resolve();expect(document.querySelector('p').textContent==='0','detach and same-slot remount cannot receive stale output');
      document.querySelector('.send').click();await Promise.resolve();expect(document.querySelector('p').textContent==='2','fresh scope recovers after failures');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_outputs_failed_candidate_and_actor_budget_do_not_deliver_partial_segments() {
    let source = r#"app "Commit and bounds"{layout workspace;
      component Child{event changed:number;state max:number=10;action invalid(){set max=0;emit changed(1);}action repair(){set max=10;}action burst(){for a in [1,2,3,4,5,6,7,8] limit 8 {for b in [1,2,3,4,5,6,7,8] limit 8 {emit changed(1);}}}view{<button class="invalid" on:click={invalid()}>Invalid</button><button class="repair" on:click={repair()}>Repair</button><button class="burst" on:click={burst()}>Burst</button><meter min={0} max={max} value={1}></meter>}}
      actor main{state n:number=0;action receive(v:number){set n=n+v;}view{<Child on:changed={receive(event)}></Child><p class="result">{n}</p>}}}"#;
    run(
        source,
        r#"
      document.querySelector('.invalid').click();await Promise.resolve();expect(document.querySelector('.result').textContent==='0'&&!!document.querySelector('[data-runtime-error]'),'rejected candidate discards emissions');
      document.querySelector('.repair').click();expect(!document.querySelector('[data-runtime-error]'),'render recovers');
      for(let i=0;i<5;i++)document.querySelector('.burst').click();
      expect(outputsTest.actors.get('main').pendingOutputs===256,'actor pending bound reserves accepted segments only');
      await Promise.resolve();expect(document.querySelector('.result').textContent==='256','fifth segment rejected without partial delivery');
      expect(outputsTest.actors.get('main').pendingOutputs===0,'reservations drained');
      document.querySelector('.burst').click();await Promise.resolve();expect(document.querySelector('.result').textContent==='320','budget reusable after drain');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_outputs_parent_queue_overflow_does_not_strand_later_listeners() {
    let source = r#"app "Queue overflow"{layout workspace;capability hold mutation(number)->number;
      component Child{event changed:number;event done:number;action burst(){for a in [1,2,3,4,5] limit 5 {for b in [1,2,3,4,5,6,7,8] limit 8 {emit changed(1);}}emit done(1);}view{<button on:click={burst()}>Burst</button>}}
      actor main{uses hold;state count:number=0;state completed:number=0;action receive(v:number) concurrency queue lifetime actor {await hold(v);set count=count+1;}action finish(v:number){set completed=completed+v;}view{<Child on:changed={receive(event)} on:done={finish(event)}></Child><p class="count">{count}</p><p class="done">{completed}</p>}}}"#;
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":["hold"]}},"operations":{"hold":{"kind":"mutation","input":"number","output":"number","binding":"hold"}},"providers":{"hold":{"transport":"json","path":"/demo-api/hold"}}}"#).unwrap();
    let program = parser::parse(source).unwrap();
    let mut out = web::emit(&check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))",r#"globalThis.outputsTest={actors,replies:[]};globalThis.fetch=()=>new Promise(resolve=>outputsTest.replies.push(()=>resolve(new Response('1',{status:200,headers:{'Content-Type':'application/json'}}))));
try{
 for(const d of Object.values(program.data))"#,1);
    super::run_browser(
        out,
        r#"
      let unhandled=0;const listener=()=>{unhandled++;};window.addEventListener('error',listener);
      for(let i=0;i<3;i++)document.querySelector('button').click();await Promise.resolve();
      const actor=outputsTest.actors.get('main');
      expect(actor.actions.receive.queue.length===64,'parent queue reaches its own bound');
      expect(document.querySelector('.done').textContent==='3','later independent listener survives rejected parent dispatch');
      expect(actor.pendingOutputs===0&&actor.outputQueue.length===0,'no stranded outputs');
      for(let i=0;i<1000&&actor.actions.receive.pending;i++){outputsTest.replies.shift()?.();await new Promise(r=>setTimeout(r,1));}
      expect(document.querySelector('.count').textContent==='65','accepted parent jobs complete in queue order');
      expect(unhandled===0,'dispatch refusal is contained');window.removeEventListener('error',listener);
    "#,
    );
}
