use super::activation_fixture as fixture;

fn output(source: &str, static_mode: bool) -> wodget::artifacts::Artifacts {
    use wodget::{
        check, parser,
        web::{self, profile::Profile},
    };
    let p = parser::parse(source).unwrap();
    let policy = fixture::policy(&p);
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let mut out = if static_mode {
        web::static_execution::emit(&checked, None).unwrap()
    } else {
        fixture::compile(source).unwrap()
    };
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js=js.replacen(marker,&format!(r#"
 globalThis.activationProbe={{events:[],calls:[],prints:0,mode:'ok',held:[],gesture:false}};
 Object.defineProperty(navigator,'clipboard',{{configurable:true,value:{{writeText(text){{
  const p=activationProbe;p.calls.push({{text,active:navigator.userActivation.isActive,synchronous:p.gesture}});
  if(p.mode==='denied')return Promise.reject(new DOMException('Synthetic denial','NotAllowedError'));
  if(p.mode==='unknown')return Promise.reject(Error('Synthetic uncertain failure'));
  if(p.mode==='hold')return new Promise(resolve=>p.held.push(resolve));
  return Promise.resolve();
 }}}}}});
 window.print=()=>{{activationProbe.prints++;activationProbe.printSynchronous=activationProbe.gesture;}};
 {marker}
 "#),1);
    let gesture = " listen('click',event=>{";
    assert!(js.contains(gesture));
    *js=js.replacen(gesture," listen('click',event=>{ activationProbe.events.push({trusted:event.isTrusted,active:navigator.userActivation.isActive});activationProbe.gesture=true;queueMicrotask(()=>activationProbe.gesture=false);",1);
    out
}

const SETUP: &str = r#"
 const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms));
 const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(10);}throw Error('activation timeout '+f+' copy='+q('.copy-status')?.textContent+' print='+q('.print-status')?.textContent+' calls='+JSON.stringify(activationProbe.calls)+' events='+JSON.stringify(activationProbe.events));};
 await wait(()=>document.documentElement.dataset.ready==='true');
 const click=async selector=>{const b=q(selector).getBoundingClientRect();document.documentElement.dataset.testClick=JSON.stringify([b.x+b.width/2,b.y+b.height/2]);await wait(()=>!document.documentElement.dataset.testClick);};
 const key=async(selector,key)=>{q(selector).focus();document.documentElement.dataset.testKey=key;await wait(()=>!document.documentElement.dataset.testKey);};
"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_activation_native_pointer_keyboard_and_print_with_no_inherited_authority() {
    for static_mode in [false, true] {
        super::run_browser(
            output(fixture::SOURCE, static_mode),
            &format!(
                "{SETUP}{}",
                r#"
 q('.copy').click();await wait(()=>q('.copy-status').textContent==='activation_required');expect(activationProbe.calls.length===0,'synthetic click cannot issue clipboard');
 await click('.copy');await wait(()=>q('.copy-status').textContent==='copied'&&q('.follow').textContent==='activation_required');
 expect(activationProbe.calls.length===1&&activationProbe.calls[0].text==='Synthetic 😀','native pointer issues exact plain text once');
 expect(activationProbe.calls[0].active&&activationProbe.calls[0].synchronous,'API issuance precedes the first gesture microtask');
 q('.copy').click();await wait(()=>q('.copy-status').textContent==='activation_required');expect(activationProbe.calls.length===1,'synthetic click still refused while browser activation is active');
 await key('.copy','Enter');await wait(()=>activationProbe.calls.length===2&&q('.copy-status').textContent==='copied');
 expect(activationProbe.calls[1].synchronous,'native keyboard uses same synchronous gate');
 await click('.print');await wait(()=>q('.print-status').textContent==='requested');expect(activationProbe.prints===1&&activationProbe.printSynchronous,'whole-page print requested synchronously');
 q('.print').click();await wait(()=>q('.print-status').textContent==='activation_required');expect(activationProbe.prints===1,'synthetic print cannot issue API');
 "#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_activation_browser_refusal_and_uncertain_completion_are_distinct() {
    super::run_browser(
        output(fixture::SOURCE, false),
        &format!(
            "{SETUP}{}",
            r#"
 activationProbe.mode='denied';await click('.copy');await wait(()=>q('.copy-status').textContent==='denied');
 activationProbe.mode='unknown';await click('.copy');await wait(()=>q('.copy-status').textContent==='unknown');
 expect(activationProbe.calls.length===2,'no automatic retries');
 Object.defineProperty(navigator,'clipboard',{configurable:true,value:undefined});await click('.copy');await wait(()=>q('.copy-status').textContent==='unsupported');
 expect(activationProbe.calls.length===2,'unsupported service has no IO');
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_activation_argument_work_is_deferred_until_gesture_and_rejects_before_io() {
    let source=fixture::SOURCE.replace("state mounted:","state position:number=-1;state mounted:").replace("action change(){","action change(){set position=0;").replace("activate:click={copy(CopyInput{text:content})}","activate:click={copy(CopyInput{text:value_or(ClipboardText(substring(\"ab\",position,1)),ClipboardText::literal(\"\"))})}");
    super::run_browser(
        output(&source, false),
        &format!(
            "{SETUP}{}",
            r#"
 expect(q('.copy-status').textContent==='Ready'&&!q('[data-runtime-error]'),'invalid operation argument is not evaluated during rendering');
 await click('.copy');await wait(()=>q('.copy-status').textContent==='budget');expect(activationProbe.calls.length===0,'invalid pure argument fails before browser dispatch');
 q('.change').click();await click('.copy');await wait(()=>q('.copy-status').textContent==='copied');expect(activationProbe.calls[0].text==='a','gesture evaluates current committed inputs');
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_activation_pending_results_retire_with_binding_and_captured_inputs() {
    super::run_browser(
        output(fixture::SOURCE, false),
        &format!(
            "{SETUP}{}",
            r#"
 activationProbe.mode='hold';await click('.copy');await wait(()=>activationProbe.held.length===1);
 await click('.copy');await wait(()=>q('.copy-status').textContent==='busy');expect(activationProbe.calls.length===1,'one in-flight request per binding');
 q('.toggle').click();await wait(()=>!q('.copy'));q('.toggle').click();await wait(()=>q('.copy'));activationProbe.held.shift()();await pause(50);
 expect(q('.copy-status').textContent==='busy','retired reply cannot deliver into replacement');
 await click('.copy');await wait(()=>activationProbe.held.length===1);q('.change').click();activationProbe.held.shift()();await pause(50);
 expect(q('.copy-status').textContent==='busy','changed capture suppresses stale result');
 activationProbe.mode='ok';await click('.copy');await wait(()=>q('.copy-status').textContent==='copied');expect(activationProbe.calls.at(-1).text==='Changed','new gesture captures new committed value');
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_activation_deadline_preserves_uncertainty_without_duplicate_delivery() {
    super::run_browser(
        output(fixture::SOURCE, false),
        &format!(
            "{SETUP}{}",
            r#"
 const timeout=window.setTimeout;window.setTimeout=(fn,ms,...args)=>timeout(fn,ms===10000?50:ms,...args);
 activationProbe.mode='hold';await click('.copy');await wait(()=>q('.copy-status').textContent==='unknown');
 expect(activationProbe.calls.length===1,'deadline does not retry an issued operation');const complete=activationProbe.held[0];
 complete();await pause(50);expect(q('.copy-status').textContent==='unknown','late completion cannot deliver a second outcome');
 window.setTimeout=timeout;activationProbe.mode='ok';await click('.copy');await wait(()=>q('.copy-status').textContent==='copied');
 expect(activationProbe.calls.length===2,'deadline releases the binding for a fresh explicit gesture');
 "#
        ),
    );
}
