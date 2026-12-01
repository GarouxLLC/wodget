#[path = "control_invalid.rs"]
mod fixture;

const CHECKS: &str = r#"
 const q=s=>document.querySelector(s),wait=()=>new Promise(r=>setTimeout(r,80));
 const entry=q('.entry'),raw='😀'.repeat(1025);
 expect(raw.length<4096&&new TextEncoder().encode(raw).length>4096,'multibyte paste exceeds bytes but fits UTF16');
 entry.focus();entry.value=raw;entry.dispatchEvent(new InputEvent('input',{bubbles:true,inputType:'insertFromPaste',data:raw}));await wait();
 expect(q('.model').textContent==='old valid','rejected raw value never enters model');
 expect(q('.error').textContent==='rejected'&&q('.code').textContent==='value_rejected','typed refusal signal');
 expect(q('.refusals').textContent==='1','one refusal per attempted admission');
 entry.blur();await wait();
 expect(entry.value===raw&&q('.error').textContent==='rejected','invalid buffer and error survive blur');
 q('.send').click();await wait();
 expect(q('.submitted').textContent==='','form does not submit retained old valid draft');
 expect(entry.value===raw,'validation focus preserves invalid draft');
 entry.value='corrected';entry.dispatchEvent(new Event('input',{bubbles:true}));await wait();
 expect(q('.error').textContent==='ok'&&q('.model').textContent==='corrected','admitted correction recovers');
 entry.blur();q('.send').click();await wait();
 expect(q('.submitted').textContent==='corrected','corrected value can submit');
 entry.focus();entry.value=raw;entry.dispatchEvent(new Event('input',{bubbles:true}));await wait();
 q('.replace').click();await wait();
 expect(entry.value==='replacement'&&q('.model').textContent==='replacement','model change replaces rejected host buffer');
 expect(q('.refusals').textContent==='2','replacement and form validation do not duplicate control refusal');
 entry.dispatchEvent(new Event('invalid'));await wait();
 expect(q('.refusals').textContent==='2','native constraint invalid does not forge typed refusal');
"#;

#[test]
#[ignore = "requires installed Chromium"]
fn controlled_text_refusal_preserves_buffer_and_blocks_stale_submit() {
    for tag in ["textarea", "input"] {
        super::run_browser(
            super::fold_join_fixture::output(&fixture::source(tag, false)),
            CHECKS,
        );
    }
}

#[test]
#[ignore = "requires installed Chromium"]
fn bound_text_refusal_preserves_buffer_and_delivers_once() {
    for tag in ["textarea", "input"] {
        super::run_browser(
            super::fold_join_fixture::output(&fixture::source(tag, true)),
            CHECKS,
        );
    }
}

const NATIVE: &str = r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,80));
 const until=async(test,message)=>{for(let i=0;i<250;i++){if(test())return;await new Promise(r=>setTimeout(r,20));}expect(false,message);};
 const type=async text=>{document.documentElement.dataset.testType=text;await until(()=>!document.documentElement.dataset.testType,'native insertion');await pause();};
 const key=async key=>{document.documentElement.dataset.testKey=key;await until(()=>!document.documentElement.dataset.testKey,'native key');await pause();};
"#;

#[test]
#[ignore = "requires installed Chromium"]
fn control_refusal_real_change_cannot_clear_invalid_without_value_admission() {
    let source = fixture::source("textarea", false)
        .replace("action submit()", "action noop(){} action submit()")
        .replace(
            "on:input={changed(event.value)}",
            "on:input={changed(event.value)} on:change={noop()}",
        );
    super::run_browser(
        super::fold_join_fixture::output(&source),
        &format!(
            "{NATIVE}{}",
            r#"
 const entry=q('.entry');entry.focus();entry.select();await type('😀'.repeat(512));await type('😀'.repeat(512));
 const previous=q('.model').textContent;expect(new TextEncoder().encode(previous).length===4096,'admitted boundary value');
 await type('a');const raw=entry.value;expect(q('.error').textContent==='rejected','overbyte edit rejected');
 await key('Tab');expect(entry.value===raw,'real blur/change retains rejected buffer');
 q('.send').click();await pause();expect(q('.submitted').textContent==='','payload independent change cannot clear invalid');
 expect(q('.model').textContent===previous,'prior model retained across rejected edit and native change');
 entry.focus();entry.select();await type('corrected');await key('Tab');q('.send').click();await pause();
 expect(q('.submitted').textContent==='corrected','valid correction clears native invalid');
 "#
        ),
    );
}

#[test]
#[ignore = "requires installed Chromium"]
fn control_refusal_preflights_wide_and_document_bindings_before_commit() {
    for document in [false, true] {
        super::run_browser(
            super::fold_join_fixture::output(&fixture::wide_source(document)),
            &format!(
                "{NATIVE}{}",
                r#"
 const entry=q('.entry'),raw='😀'.repeat(1025);entry.focus();entry.value=raw;entry.dispatchEvent(new Event('input',{bubbles:true}));await pause();
 expect(q('.size').textContent==='0'&&q('.accepted').textContent==='','event rejection precedes wide/document binding commit');
 expect(q('.refused').textContent==='1','atomic refusal delivered once');entry.blur();expect(entry.value===raw,'rejected wide buffer retained');
 entry.value='valid';entry.dispatchEvent(new Event('input',{bubbles:true}));await pause();
 expect(q('.size').textContent==='5'&&q('.accepted').textContent==='valid','binding and event accept corrected input');
 "#
            ),
        );
    }
}

#[test]
#[ignore = "requires installed Chromium"]
fn control_refusal_short_invalid_draft_cannot_escape_focus_blur_or_keys() {
    super::run_browser(
        super::fold_join_fixture::output(fixture::SHORT_SOURCE),
        &format!(
            "{NATIVE}{}",
            r#"
 const entry=q('.entry');entry.focus();await pause();expect(q('.seen').textContent==='old','valid focus payload delivered');
 entry.select();await type('😀a');expect(entry.value==='😀a'&&q('.model').textContent==='old','short bound draft rejected');
 await key('ArrowRight');expect(q('.seen').textContent==='old','invalid draft does not escape textkeydown');
 expect(q('.gestures').textContent==='1','payload independent key gesture retained');
 await key('Tab');expect(q('.seen').textContent==='old'&&entry.value==='😀a','native blur retains but does not expose raw rejected draft');
 entry.focus();await pause();expect(q('.seen').textContent==='old','invalid draft does not escape focus');
 entry.value='ok';entry.dispatchEvent(new Event('input',{bubbles:true}));await pause();await key('ArrowRight');
 expect(q('.seen').textContent==='ok'&&q('.model').textContent==='ok','admitted correction restores payload delivery');
 entry.dispatchEvent(new CompositionEvent('compositionstart'));entry.value='😀a';
 entry.dispatchEvent(new FocusEvent('focus'));await key('ArrowRight');expect(q('.seen').textContent==='ok','composing raw draft is not projected into value events');
 entry.dispatchEvent(new CompositionEvent('compositionend'));await pause();expect(q('.refused').textContent==='2','composition admission emits one refusal');
 entry.dispatchEvent(new Event('input',{bubbles:true}));await pause();entry.blur();
 expect(q('.refused').textContent==='2'&&entry.value==='😀a','duplicate refused composition retains invalid buffer without another refusal');
 entry.focus();entry.dispatchEvent(new CompositionEvent('compositionstart'));entry.value='😀b';entry.dispatchEvent(new CompositionEvent('compositionend'));await pause();
 expect(q('.refused').textContent==='3','second retained composition refused');
 entry.select();await type('ok');entry.blur();await pause();
 expect(entry.value==='ok'&&q('.model').textContent==='ok'&&q('.seen').textContent==='ok','first correction to unchanged accepted model is not mistaken for absent composition duplicate');
 "#
        ),
    );
}

#[test]
#[ignore = "requires installed Chromium"]
fn control_refusal_respects_retained_readonly_editing_gate() {
    let source=fixture::source("textarea",false)
        .replace("state code:text", "state blocked:bool=false;state fault:bool=false;state code:text")
        .replace("action submit()", "action fail(){set blocked=true;set fault=true;}action recover(){set fault=false;}action submit()")
        .replace("class=\"entry\"", "class=\"entry\" readonly={blocked}")
        .replace("<form", "<p>{if fault then substring(\"x\",-1,1) else \"ok\"}</p><button class=\"fail\" on:click={fail()}>Fail</button><button class=\"recover\" on:click={recover()}>Recover</button><form");
    super::run_browser(
        super::fold_join_fixture::output(&source),
        &format!(
            "{NATIVE}{}",
            r#"
 q('.fail').click();await pause();expect(!!q('[data-ifc-runtime-error]'),'view is retained in recovery');
 const entry=q('.entry');expect(!entry.readOnly,'retained property differs from readonly candidate');
 entry.value='😀'.repeat(1025);entry.dispatchEvent(new Event('input',{bubbles:true}));await pause();
 q('.recover').click();await pause();expect(q('.refusals').textContent==='0','suppressed retained edit cannot dispatch refusal action');
 expect(q('.model').textContent==='old valid'&&entry.value==='old valid','suppressed refusal did not mark retained draft');
 "#
        ),
    );
}

#[test]
#[ignore = "requires installed Chromium"]
fn control_refusal_reports_enclosing_state_admission_failure() {
    super::run_browser(
        super::fold_join_fixture::output(&fixture::aggregate_source()),
        &format!(
            "{NATIVE}{}",
            r#"
 q('.prime').click();await until(()=>q('.padding').textContent==='5','aggregate state primed at byte ceiling');
 const entry=q('.entry');entry.focus();await type('a');
 expect(q('.model').textContent===''&&q('.refusals').textContent==='1','enclosing state refusal emits once without binding commit');
 entry.blur();expect(entry.value==='a','enclosing admission refusal preserves raw draft');
 entry.value='';entry.dispatchEvent(new Event('input',{bubbles:true}));await pause();entry.blur();
 expect(entry.value===''&&q('.refusals').textContent==='1','valid empty correction recovers without another refusal');
 "#
        ),
    );
}

#[test]
#[ignore = "requires installed Chromium"]
fn control_refusal_model_replacement_does_not_redeliver_rejected_attempt() {
    for bound in [false, true] {
        super::run_browser(
            super::fold_join_fixture::output(&fixture::replacement_source(bound)),
            &format!(
                "{NATIVE}const bound={bound};{}",
                r#"
 const entry=q('.entry'),raw=bound?'😀a':'😀'.repeat(1025);entry.focus();entry.select();
 if(bound){await type(raw);}else{entry.value=raw;entry.dispatchEvent(new Event('input',{bubbles:true}));await pause();}
 expect(q('.model').textContent==='new'&&entry.value==='new','refusal handler synchronously replaces model and buffer');
 expect(q('.refusals').textContent==='1'&&q('.inputs').textContent==='0','rejected native edit never delivers ordinary input after replacement');
 entry.select();await type('ok');expect(q('.inputs').textContent==='1','later valid edit is independent');
 entry.dispatchEvent(new CompositionEvent('compositionstart'));entry.value=raw;
 entry.dispatchEvent(new InputEvent('input',{bubbles:true,isComposing:true}));entry.dispatchEvent(new CompositionEvent('compositionend'));await pause();
 expect(q('.model').textContent==='new'&&q('.refusals').textContent==='2','composition refusal replaces model once');
 expect(q('.inputs').textContent==='1','rejected composition does not deliver direct input callback');
 entry.value=raw;entry.dispatchEvent(new Event('input',{bubbles:true}));await pause();
 expect(entry.value==='new'&&q('.inputs').textContent==='1'&&q('.refusals').textContent==='2','duplicate original composed raw restores author replacement without another refusal');
 entry.value='yes';entry.dispatchEvent(new Event('input',{bubbles:true}));await pause();
 expect(q('.inputs').textContent==='2'&&q('.model').textContent==='yes','subsequent valid input recovers normally');
 entry.dispatchEvent(new CompositionEvent('compositionstart'));entry.value=raw;entry.dispatchEvent(new CompositionEvent('compositionend'));await pause();
 entry.dispatchEvent(new Event('input',{bubbles:true}));await pause();
 expect(entry.value==='new'&&q('.inputs').textContent==='2'&&q('.refusals').textContent==='3','duplicate settled replacement value also remains suppressed');
 "#
            ),
        );
    }
}
