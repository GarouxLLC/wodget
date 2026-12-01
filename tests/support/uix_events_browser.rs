use wodget::web::profile::Profile;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_host_commit_focus_updates_other_actor_without_author_delivery() {
    use wodget::{check, parser, web};
    let source = r#"app "Cross actor focus"{layout workspace;
      actor main {state shown:bool=false;state text:text="";action show(){set shown=true;}
        view{<button class="show" on:click={show()}>Show</button>{#if shown}<input class="mounted" focus-on-mount="true" bind:value={text}>{/if}}}
      actor observer {state text:text="";state count:number=0;action edge(){set count=count+1;}
        view{<section on:focuswithin={edge()}><input class="probe" bind:value={text}></section><p class="count">{count}</p>}}
    }"#;
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]},"observer":{"reads":[],"uses":[]}}}"#).unwrap();
    // F1 (automatic mount focus, presentation only): the label veto on the
    // mounted input's membership has no successor. The runtime suppression of
    // author focus events for a host-committed focus is what this case observes.
    let program = parser::parse(source).unwrap();
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    super::run_browser(
        web::emit(&checked),
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,0));
      q('.probe').focus();await tick();expect(q('.count').textContent==='1','ordinary enter delivered');
      q('.show').click();await tick();expect(document.activeElement===q('.mounted'),'host commit focused mounted input');
      expect(q('.count').textContent==='1','another actor receives no host-controlled leave');
      q('.probe').focus();await tick();expect(q('.count').textContent==='2','baseline updated so ordinary reentry is delivered');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_ancestor_policies_respect_composing_target_controls() {
    let output=super::uix_fixture::compile(r#"<section on:pointerdown={increment()} event:pointerdown={prevent:true,stop:true} on:keydown={toggled(event.composing)} event:keydown={prevent:true,stop:true}><input bind:value={text}></section><p class="count">{count}</p><p class="composing">{enabled}</p>"#,Profile::Uix1).unwrap();
    super::run_browser(
        output,
        r#"
      const input=document.querySelector('input');input.focus();input.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
      let e=new PointerEvent('pointerdown',{bubbles:true,cancelable:true});input.dispatchEvent(e);expect(!e.defaultPrevented,'ancestor pointer policy preserves composing target default');
      e=new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true,cancelable:true});input.dispatchEvent(e);expect(!e.defaultPrevented&&document.querySelector('.composing').textContent==='true','ancestor key payload observes target composition');
      input.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true}));e=new PointerEvent('pointerdown',{bubbles:true,cancelable:true});input.dispatchEvent(e);expect(e.defaultPrevented,'policy resumes after composition');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_sample_compiles_and_handles_keyboard_and_focus() {
    use wodget::{check, source_files};
    let source =
        source_files::load(std::path::Path::new("examples/uix-events.wodget"), None).unwrap();
    let policy: check::Policy =
        serde_json::from_str(include_str!("../../examples/uix-native-policy.json")).unwrap();
    super::run_browser(
        source
            .compile_profile(&policy, false, Profile::Uix1)
            .unwrap(),
        r#"
      const panel=document.querySelector('.stepper'),tick=()=>new Promise(r=>setTimeout(r,0));
      panel.focus();await tick();expect(document.querySelector('[role=status]').textContent.includes('within'),'typed focus output');
      let e=new KeyboardEvent('keydown',{key:'ArrowUp',bubbles:true,cancelable:true});panel.dispatchEvent(e);expect(e.defaultPrevented&&document.querySelector('.value').textContent==='1','typed component key output');
      panel.querySelector('button').click();expect(document.querySelector('.value').textContent==='0','ordinary button output');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_focuswithin_coalesces_children_and_retires_pending_delivery() {
    let output=super::uix_fixture::compile(r#"{#if !enabled}<section on:focuswithin={increment()}><input class="first" bind:value={text}><input class="second" bind:value={text}></section>{/if}<button class="outside" on:click={toggle()}>Remove</button><p class="count">{count}</p>"#,Profile::Uix1).unwrap();
    super::run_browser(
        output,
        r#"
      const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,0));
      q('.first').focus();await tick();expect(q('.count').textContent==='1','entered composite once');
      const rect=q('.second').getBoundingClientRect();document.documentElement.dataset.testClick=JSON.stringify([rect.x+rect.width/2,rect.y+rect.height/2]);for(let i=0;i<200&&document.documentElement.dataset.testClick;i++)await new Promise(r=>setTimeout(r,20));await tick();expect(!document.documentElement.dataset.testClick&&document.activeElement===q('.second')&&q('.count').textContent==='1','native pointer focus stays within composite across browser microtask checkpoints');
      q('.second').focus();await tick();expect(q('.count').textContent==='1','child-to-child move has no leave/enter pair');
      q('.outside').focus();await tick();expect(q('.count').textContent==='2','left composite once');
      q('.first').focus();q('.outside').click();await tick();expect(q('.count').textContent==='2','detached owner cannot deliver pending focus edge');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_internal_focus_destination_invalidated_during_transfer_reports_exit() {
    for destination in [
        r#"{#if !enabled}<input class="second" bind:value={text}>{/if}"#,
        r#"<div inert={enabled}><input class="second" bind:value={text}></div>"#,
        r#"<div hidden={enabled}><input class="second" bind:value={text}></div>"#,
        r#"<input class="second" disabled={enabled} bind:value={text}>"#,
    ] {
        for defer_commit in [false, true] {
            let view = format!(
                r#"<section class="boundary" on:focuswithin={{increment()}}><input class="first" bind:value={{text}}>{destination}</section><button class="mutate" on:click={{toggle()}}>Change</button><p class="count">{{count}}</p>"#
            );
            super::run_browser(
                super::uix_fixture::compile(&view, Profile::Uix1).unwrap(),
                &format!(
                    r#"
const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));q('.first').focus();await tick();expect(q('.count').textContent==='1','entered owner');
q('.boundary').addEventListener('focusout',()=>{{const change=()=>q('.mutate').click();if({defer_commit})queueMicrotask(change);else change();}},{{once:true}});
q('.second').focus();await tick();expect(q('.count').textContent==='2','invalidated internal destination releases focus owner once');expect(document.activeElement!==q('.second')||q('.second').matches(':disabled')||q('.second').closest('[inert],[hidden]'),'destination cannot retain usable focus');
await tick();expect(q('.count').textContent==='2','delayed reconciliation cannot duplicate exit');q('.first').focus();await tick();expect(q('.count').textContent==='3','ordinary reentry uses corrected baseline');expect(!q('[data-runtime-error]'),'healthy');
"#
                ),
            );
        }
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_harmless_commit_during_internal_focus_transfer_does_not_report_exit() {
    super::run_browser(
        super::uix_fixture::compile(
            r#"<section class="boundary" on:focuswithin={increment()}><input class="first" bind:value={text}><input class="second" bind:value={text}></section><button class="mutate" on:click={toggle()}>Change</button><p>{enabled}</p><p class="count">{count}</p>"#,
            Profile::Uix1,
        ).unwrap(),
        r#"
const q=s=>document.querySelector(s),tick=()=>new Promise(r=>setTimeout(r,20));q('.first').focus();await tick();expect(q('.count').textContent==='1','entered owner');q('.boundary').addEventListener('focusout',()=>q('.mutate').click(),{once:true});q('.second').focus();await tick();expect(document.activeElement===q('.second')&&q('.count').textContent==='1','harmless accepted commit waits for native internal focus sequence');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_native_keyboard_scroll_obeys_policy() {
    let mut output=super::uix_fixture::compile(r#"<div class="scroll" tabindex="0" on:keydown={increment()} event:keydown={prevent:enabled && event.key=="ArrowDown",stop:false}><div class="tall">Scrollable content</div></div><button class="toggle" on:click={toggle()}>Prevent</button>"#,Profile::Uix1).unwrap();
    output
        .files
        .get_mut("app.css")
        .unwrap()
        .push_str("\n.scroll{height:80px;overflow:auto}.tall{height:700px}");
    super::run_browser(
        output,
        r#"
      const scroller=document.querySelector('.scroll'),pause=ms=>new Promise(r=>setTimeout(r,ms));
      const key=async()=>{document.documentElement.dataset.testKey='ArrowDown';for(let i=0;i<200&&document.documentElement.dataset.testKey;i++)await pause(20);expect(!document.documentElement.dataset.testKey,'native key delivered');await pause(350);};
      scroller.focus();await key();expect(scroller.scrollTop>0,'unprevented native ArrowDown scrolls');
      document.querySelector('.toggle').click();scroller.scrollTop=0;scroller.focus();await key();expect(scroller.scrollTop===0,'prevented native ArrowDown does not scroll');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_use_last_committed_values_after_rejected_render() {
    use wodget::{check, parser, web};
    let source=super::uix_fixture::source(r#"<button class="key" on:keydown={increment()} event:keydown={prevent:enabled,stop:false}>Key</button><button class="invalid" on:click={invalid()}>Invalid</button><button class="repair" on:click={repair()}>Repair</button><progress value={amount} max="1"></progress>"#)
        .replace("action invalid(){set amount=2;}","action invalid(){set enabled=true;set amount=2;} action repair(){set amount=0.5;}");
    let program = parser::parse(&source).unwrap();
    let policy = super::uix_fixture::policy();
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    super::run_browser(
        web::emit(&checked),
        r#"
      const q=s=>document.querySelector(s),key=()=>new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true,cancelable:true});
      q('.invalid').click();expect(q('[data-compartment]').dataset.runtimeError==='UIX_BOUNDS','candidate failed');
      let e=key();q('.key').dispatchEvent(e);expect(!e.defaultPrevented,'policy observes accepted false flag despite uncommitted true state');
      q('.repair').click();e=key();q('.key').dispatchEvent(e);expect(e.defaultPrevented,'repaired commit updates policy capture');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_prevent_stop_ime_and_disabled_are_synchronous() {
    let output=super::uix_fixture::compile(r#"
      <div on:keydown={increment()}><button class="key" on:keydown={increment()} event:keydown={prevent:enabled && event.key=="ArrowDown",stop:enabled && event.key=="ArrowDown"}>Next</button></div>
      <button class="toggle" on:click={toggle()}>Toggle</button>
      <button class="disabled" disabled={enabled} on:pointerdown={increment()} event:pointerdown={prevent:true,stop:true}>Disabled</button>
      <p class="count">{count}</p>
    "#,Profile::Uix1).unwrap();
    super::run_browser(
        output,
        r#"
      const q=s=>document.querySelector(s),key=opts=>new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true,cancelable:true,...opts});
      let e=key();q('.key').dispatchEvent(e);expect(!e.defaultPrevented&&q('.count').textContent==='2','unprevented event bubbles');
      q('.toggle').click();e=key();q('.key').dispatchEvent(e);expect(e.defaultPrevented&&q('.count').textContent==='3','policy prevents and stops before parent dispatch');
      e=key({isComposing:true});q('.key').dispatchEvent(e);expect(!e.defaultPrevented&&q('.count').textContent==='5','IME retains native default and propagation');
      e=new PointerEvent('pointerdown',{bubbles:true,cancelable:true});q('.disabled').dispatchEvent(e);expect(!e.defaultPrevented&&q('.count').textContent==='5','disabled suppresses policy and author dispatch');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_error_preserves_default_and_suppresses_author_dispatch() {
    let output=super::uix_fixture::compile(r#"<button class="key" on:keydown={increment()} event:keydown={prevent:(event.key=="bad" && length(substring(event.key,-1,1))>0) || event.key=="ArrowDown",stop:true}>Next</button><p class="count">{count}</p>"#,Profile::Uix1).unwrap();
    super::run_browser(
        output,
        r#"
      const button=document.querySelector('.key');
      let e=new KeyboardEvent('keydown',{key:'bad',bubbles:true,cancelable:true});button.dispatchEvent(e);
      expect(!e.defaultPrevented&&document.querySelector('.count').textContent==='0','evaluation failure preserves default and suppresses handler');
      e=new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true,cancelable:true});button.dispatchEvent(e);
      expect(e.defaultPrevented&&document.querySelector('.count').textContent==='1','error restores evaluator guard for next event');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_events_imported_components_keep_independent_policy_captures() {
    use wodget::{check, modules, web};
    let sources=std::collections::BTreeMap::from([
        ("main.ifc".into(),r#"app "Two policies" {layout workspace;import {KeyButton} from "./key.ifc";actor main {state count:number=0;action hit(v:bool){set count=count+1;}view{<KeyButton blocked={true} on:hit={hit(event)}></KeyButton><KeyButton blocked={false} on:hit={hit(event)}></KeyButton><p class="count">{count}</p>}}}"#.into()),
        ("key.ifc".into(),r#"module {export component KeyButton {prop blocked:bool;event hit:bool;view{<button on:keydown={hit(blocked)} event:keydown={prevent:blocked && event.key=="ArrowDown",stop:blocked}>Next</button>}}}"#.into())
    ]);
    let linked = modules::link("main.ifc", &sources).unwrap();
    let policy = super::uix_fixture::policy();
    let checked = check::check_profile(&linked.program, &policy, Profile::Uix1).unwrap();
    super::run_browser(
        web::emit(&checked),
        r#"
      const buttons=document.querySelectorAll('button'),key=()=>new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true,cancelable:true});
      let e=key();buttons[0].dispatchEvent(e);expect(e.defaultPrevented,'first component policy');
      e=key();buttons[1].dispatchEvent(e);expect(!e.defaultPrevented,'second component independent policy');
      expect(document.querySelector('.count').textContent==='2','both typed outputs dispatched');
    "#,
    );
}
