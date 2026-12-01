use wodget::web::profile::Profile;
#[path = "uix_modal_hosts.rs"]
mod modal_hosts;

// A2: no label graph is emitted beside the page.
fn assert_no_flow_graph(output: &wodget::artifacts::Artifacts) {
    for removed in [
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
        "enforcement.json",
    ] {
        assert!(!output.files.contains_key(removed), "{removed}");
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_live_region_rejects_dynamic_role_conflict_atomically() {
    use wodget::{check, parser, web};
    let source = r#"app "Live priority" {layout workspace;
      type Priority=enum {values:["polite","assertive"];};
      actor main {
        state priority:Priority="polite";
        action conflict(){set priority=Priority::literal("assertive");}
        action restore(){set priority=Priority::literal("polite");}
        view {<p role="status" aria-live={priority}>Saved</p>
          <button class="conflict" on:click={conflict()}>Conflict</button>
          <button class="restore" on:click={restore()}>Restore</button>}
      }}"#;
    let program = parser::parse(source).unwrap();
    let policy = super::uix_fixture::policy();
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    super::run_browser(
        web::emit(&checked),
        r#"
        const wait=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('priority timeout');};
        await wait(()=>document.documentElement.dataset.ready==='true');
        document.querySelector('.conflict').click();
        await new Promise(r=>setTimeout(r,100));
        expect(document.querySelector('[role=status]').getAttribute('aria-live')==='polite','conflicting candidate is not committed');
        document.querySelector('.restore').click();
        await new Promise(r=>setTimeout(r,100));
        expect(document.querySelector('[role=status]').getAttribute('aria-live')==='polite','valid candidate recovers');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_live_region_keeps_identity_and_serializes_false() {
    let out = super::uix_fixture::compile(
        r#"<p role="status" aria-live="polite" aria-atomic={enabled} aria-relevant="additions text">{#if enabled}Saved{/if}</p><button on:click={toggle()}>Save</button>"#,
        Profile::Uix1,
    ).unwrap();
    super::run_browser(
        out,
        r#"
        const wait=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('live region timeout');};
        await wait(()=>document.documentElement.dataset.ready==='true');
        const region=document.querySelector('[role=status]');
        expect(region.textContent==='', 'region starts mounted and empty');
        expect(region.getAttribute('aria-atomic')==='false','ARIA false is serialized');
        document.querySelector('button').click();
        await wait(()=>region.textContent==='Saved');
        expect(document.querySelector('[role=status]')===region,'announcement updates retained region');
        expect(region.getAttribute('aria-atomic')==='true','typed ARIA update');
        document.querySelector('button').click();
        await wait(()=>region.textContent==='');
        expect(region.getAttribute('aria-atomic')==='false','false is restored rather than removed');
        expect(region.getAttribute('aria-relevant')==='additions text','relevance tokens preserved');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_host_event_payload_is_deferred_and_render_captures_stay_current() {
    use wodget::{check, parser, web};
    let (source, policy) = modal_hosts::event_payload("map([event.id], item => prefix + item)");
    let source = source
        .replace("result:text=\"\"", "result:list<text>=[]")
        .replace("receive(value:text)", "receive(value:list<text>)");
    assert!(source.contains("result:list<text>=[]"));
    assert!(source.contains("receive(value:list<text>)"));
    let program = parser::parse(&source).unwrap();
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    let mut output = web::emit(&checked);
    let js = output.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert_eq!(js.matches(marker).count(), 1);
    *js = js.replacen(
        marker,
        "globalThis.eventPhaseTest={actors};\ntry{\n for(const d of Object.values(program.data))",
        1,
    );
    super::run_browser(
        output,
        r#"
        const q=s=>document.querySelector(s),wait=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('event phase timeout: '+f+' '+JSON.stringify(eventPhaseTest.actors.get('main').config.state));};
        const key=async()=>{document.documentElement.dataset.testKey='ArrowRight';await wait(()=>!document.documentElement.dataset.testKey);};
        await wait(()=>document.documentElement.dataset.ready==='true');
        const state=()=>eventPhaseTest.actors.get('main').config.state;
        expect(state().result.value.length===0,'render does not evaluate a missing event payload');
        q('canvas').focus();await key();await wait(()=>state().result.value[0]==='First:b');
        q('.change').click();expect(state().result.value[0]==='First:b','render refreshes captures without replaying the callback');
        q('canvas').focus();await key();await wait(()=>state().result.value[0]==='Next:a');
        expect(!document.querySelector('[data-recovery-error]'),'deferred lambda locals do not break candidate rendering');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_host_native_defaults_exist_without_callback_effects_and_retire_on_unmount() {
    use wodget::{check, parser, web};
    for (adapter, key) in [("shortcut", "ShiftTab"), ("canvas_points", "ArrowRight")] {
        let (source, policy) = modal_hosts::fixture(adapter);
        let source = source
            .replace("state count:number=0;", "state count:number=0;state mounted:bool=true;action remove(){set mounted=false;}")
            .replace("action receive(){set count=count+1;}", "action receive(){}")
            .replace("<host capability", "<button class=\"remove\" on:click={remove()}>Remove</button>{#if mounted}<host capability")
            .replace("</host>", "</host>{/if}");
        let program = parser::parse(&source).unwrap();
        let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
        super::run_browser(
            web::emit(&checked),
            &format!(
                r#"
            const q=s=>document.querySelector(s),wait=async f=>{{for(let i=0;i<150;i++){{if(f())return;await new Promise(r=>setTimeout(r,20));}}throw Error('default effect timeout');}};
            const key=async()=>{{document.documentElement.dataset.testKey='{key}';await wait(()=>!document.documentElement.dataset.testKey);}};
            await wait(()=>document.documentElement.dataset.ready==='true');
            const defaults=[];window.addEventListener('keydown',e=>defaults.push(e.defaultPrevented));
            if(q('canvas'))q('canvas').focus();else q('.remove').focus();
            await key();expect(defaults.at(-1)===true,'adapter prevents native default with empty callback');
            expect(q('.count').textContent==='0','callback has no write effect');
            q('.remove').click();q('.remove').focus();await key();
            expect(defaults.at(-1)===false,'unmounted adapter no longer suppresses native defaults');
            expect(q('.count').textContent==='0','retirement does not introduce callback effects');
        "#
            ),
        );
    }
}

fn host_modal_input(adapter: &str, native_key: &str) {
    use wodget::{check, parser, web};
    let (source, policy) = modal_hosts::fixture(adapter);
    let program = parser::parse(&source).unwrap();
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    super::run_browser(
        web::emit(&checked),
        &format!(
            r#"
        const q=s=>document.querySelector(s),wait=async f=>{{for(let i=0;i<150;i++){{if(f())return;await new Promise(r=>setTimeout(r,20));}}throw Error('host modal input timeout');}};
        const key=async k=>{{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);}};
        const click=async el=>{{const r=el.getBoundingClientRect();document.documentElement.dataset.testClick=JSON.stringify([r.x+r.width/2,r.y+r.height/2]);await wait(()=>!document.documentElement.dataset.testClick);}};
        await wait(()=>document.documentElement.dataset.ready==='true');
        const canvas=q('canvas');if(canvas)canvas.focus();
        await key('{native_key}');await wait(()=>q('.count').textContent==='1');
        q('.show').click();expect(q('dialog').matches(':modal'),'foreign modal opened');
        if(canvas){{canvas.focus();expect(document.activeElement!==canvas,'native modal prevents canvas focus');}}
        await key('{native_key}');expect(q('.count').textContent==='1','foreign modal suppresses host keyboard delivery');
        if(canvas){{await click(canvas);expect(q('.count').textContent==='1','foreign modal suppresses host pointer delivery');}}
        await key('Escape');await wait(()=>!q('dialog').open);
        if(canvas)canvas.focus();await key('{native_key}');await wait(()=>q('.count').textContent==='2');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_modal_controls_canvas_native_event_delivery() {
    host_modal_input("canvas_points", "ArrowRight");
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_modal_controls_document_shortcut_delivery() {
    host_modal_input("shortcut", "ShiftTab");
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_foreign_modal_blocks_cross_actor_native_pointer_and_keyboard_delivery() {
    use wodget::{check, parser, web};
    let source = r#"app "Modal input" {layout workspace;
        actor main {state count:number=0;
            action increment(){set count=count+1;}
            view{<button class="target" on:click={increment()}>Increment</button><p class="count">{count}</p>}}
        actor modal_owner {state open:bool=false;
            action show(){set open=true;}action close(){set open=false;}
            view{<button class="show" on:click={show()}>Open</button>
                <dialog aria-label="Other actor" open={open} on:cancel={close()}><button class="close" on:click={close()}>Close</button></dialog>}}
    }"#;
    let policy: check::Policy = serde_json::from_value(serde_json::json!({
        "schema_version":3,"data":{},"capabilities":{},
        "actors":{
            "main":{"reads":[],"uses":[]},
            "modal_owner":{"reads":[],"uses":[]}
        }
    }))
    .unwrap();
    let program = parser::parse(source).unwrap();
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    let output = web::emit(&checked);
    // A2: the graph edge from the other actor's dialog state to this actor's
    // action is retired with the label graph. The browser behavior is kept.
    assert_no_flow_graph(&output);
    super::run_browser(
        output,
        r#"
        const q=s=>document.querySelector(s),wait=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('native input timeout');};
        const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);};
        const click=async el=>{const r=el.getBoundingClientRect();document.documentElement.dataset.testClick=JSON.stringify([r.x+r.width/2,r.y+r.height/2]);await wait(()=>!document.documentElement.dataset.testClick);};
        await click(q('.target'));expect(q('.count').textContent==='1','native pointer delivered without modal');
        q('.target').focus();await key('Space');expect(q('.count').textContent==='2','native keyboard delivered without modal');
        q('.show').click();expect(q('dialog').matches(':modal'),'foreign modal opened');
        await click(q('.target'));expect(q('.count').textContent==='2','foreign modal blocks native pointer delivery');
        q('.target').focus();expect(document.activeElement!==q('.target'),'foreign modal blocks focus needed for keyboard activation');
        await key('Escape');await wait(()=>!q('dialog').open);
        await click(q('.target'));expect(q('.count').textContent==='3','native pointer delivery resumes after modal closes');
        q('.target').focus();await key('Space');expect(q('.count').textContent==='4','keyboard delivery resumes');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_dynamic_multiple_preserves_empty_single_select_validity() {
    let out = super::uix_fixture::compile(
        r#"<form on:submit={increment()}><select multiple={enabled} required="true" bind:value={choices}><option value="">Choose</option><option value="a">A</option></select><button type="submit">Submit</button></form><button class="toggle" on:click={toggle()}>Multiple</button><p class="count">{count}</p>"#,
        Profile::Uix1,
    ).unwrap();
    super::run_browser(
        out,
        r#"
      const q=s=>document.querySelector(s),el=q('select'),submit=()=>q('button[type=submit]').click();
      expect(!el.multiple&&el.selectedIndex===-1,'empty list remains unselected in single mode');
      el.options[0].selected=true;el.dispatchEvent(new Event('change',{bubbles:true}));
      expect(el.validity.valueMissing,'list-bound single select retains placeholder semantics');submit();expect(q('.count').textContent==='0','placeholder blocks submit');
      q('.toggle').click();expect(el.multiple&&!el.validity.valueMissing,'multiple mode accepts a selected empty key');submit();expect(q('.count').textContent==='1','multiple selection submits');
      q('.toggle').click();expect(!el.multiple&&el.validity.valueMissing,'return to single mode restores placeholder validation');submit();expect(q('.count').textContent==='1','single-mode placeholder still blocks');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_author_sibling_selector_cannot_change_another_actors_native_tab_target() {
    use wodget::{check, parser, web};
    let source = r#"app "Shared presentation" {layout workspace;
        style {.marker ~ .target,.marker ~ div .target,.marker .target{display:none;}}
        actor owner {state present:bool=false;action show(){set present=true;}
            view {{#if present}<p class="marker">Present</p>{/if}}}
        actor main {view {<button class="start">Start</button><button class="target">Target</button><button class="end">End</button>}}
    }"#;
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"owner":{"reads":[],"uses":[]},"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let program = parser::parse(source).unwrap();
    let mut output = web::emit(&check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    // Expose only the checked actor's ordinary action entry in this test page;
    // an external trigger keeps the owner's rendered container initially empty.
    let script = output.files.get_mut("app.js").unwrap();
    *script=script.replace("document.documentElement.dataset.ready='true';", "globalThis.showSelectorOwner=()=>dispatch(actors.get('owner'),'show');document.documentElement.dataset.ready='true';");
    super::run_browser(
        output,
        r#"
        const q=s=>document.querySelector(s),tab=async()=>{document.documentElement.dataset.testKey='Tab';for(let i=0;i<150&&document.documentElement.dataset.testKey;i++)await new Promise(r=>setTimeout(r,20));expect(!document.documentElement.dataset.testKey,'Tab delivered');};
        expect(!q('.marker'),'owner begins without marker');
        q('.start').focus();await tab();expect(document.activeElement===q('.target'),'target initially in Tab order');
        // Use the source-compiled action through the same host action entry as
        // a native handler, not a direct DOM or state mutation.
        expect(await showSelectorOwner(),'checked action completed');
        expect(q('.marker'),'marker membership committed');
        expect(!document.querySelector('.marker ~ .target,.marker ~ div .target,.marker .target'),'author selectors cannot cross actor containers');
        q('.start').focus();await tab();expect(document.activeElement===q('.target'),'foreign marker cannot remove target from Tab order');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_native_pointer_tab_and_keyed_focus_repair_follow_control_state() {
    use wodget::{check, parser, web};
    let source = r#"app "Native focus" {layout workspace;
        actor main {state disabled:bool=false;state hidden:bool=false;
            state rows:list<number>=[1,2];
            action disable(){set disabled=!disabled;}action hide(){set hidden=!hidden;}
            action swap(){set rows=[2,1];}
            view {<button class="start">Start</button>
                <section hidden={hidden}><button class="middle" disabled={disabled}>Middle</button></section>
                <button class="end">End</button>
                <button class="disable" on:click={disable()}>Disable</button>
                <button class="hide" on:click={hide()}>Hide</button>
                <button class="swap" on:click={swap()}>Swap</button>
                {#each rows as row key row}<button class={if row == 1 then "row-one" else "row-two"}>{row}</button>{/each}
            }}
    }"#;
    let policy = super::uix_fixture::policy();
    let program = parser::parse(source).unwrap();
    let output = web::emit(&check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    // F1 (native and automatic focus, presentation only), A2: the graph sinks
    // `native:focus:automatic:native` and `...:restore` are retired.
    assert_no_flow_graph(&output);
    super::run_browser(
        output,
        r#"
        const q=s=>document.querySelector(s),wait=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('native focus timeout');};
        const key=async()=>{document.documentElement.dataset.testKey='Tab';await wait(()=>!document.documentElement.dataset.testKey);};
        const click=async el=>{const r=el.getBoundingClientRect();document.documentElement.dataset.testClick=JSON.stringify([r.x+r.width/2,r.y+r.height/2]);await wait(()=>!document.documentElement.dataset.testClick);};
        const start=q('.start'),middle=q('.middle'),end=q('.end');
        start.focus();await key();expect(document.activeElement===middle,'Tab selects enabled target');
        q('.disable').click();start.focus();await key();expect(document.activeElement===end,'disabled target skipped');
        await click(middle);expect(document.activeElement!==middle,'disabled target cannot take pointer focus');
        q('.disable').click();await click(middle);expect(document.activeElement===middle,'enabled target takes pointer focus');
        q('.hide').click();start.focus();await key();expect(document.activeElement===end,'hidden subtree skipped');
        q('.hide').click();
        const retained=q('.row-one');retained.focus();q('.swap').click();
        expect(q('.row-one')===retained&&document.activeElement===retained,'keyed reorder retains and repairs native focus');
        expect(!document.querySelector('[data-recovery-error]'),'no focus repair recovery error');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_native_scroll_container_enters_tab_order_without_tabindex() {
    use wodget::{check, parser, web};
    let source = r#"app "Scroll focus" {layout workspace;
        style {.scroll{height:64px;overflow:auto;}.tall{height:600px;}}
        actor main {view {<button class="start">Start</button>
            <section class="scroll"><p class="tall">Scrollable content</p></section><button class="end">End</button>}}
    }"#;
    let policy = super::uix_fixture::policy();
    let program = parser::parse(source).unwrap();
    let output = web::emit(&check::check_profile(&program, &policy, Profile::Uix1).unwrap());
    // F1 (native focus, presentation only), A2: the graph sink is retired.
    assert_no_flow_graph(&output);
    super::run_browser(
        output,
        r#"
        const q=s=>document.querySelector(s),scroll=q('.scroll');
        expect(!scroll.hasAttribute('tabindex'),'source has no explicit tab stop');
        q('.start').focus();document.documentElement.dataset.testKey='Tab';
        for(let i=0;i<150&&document.documentElement.dataset.testKey;i++)await new Promise(r=>setTimeout(r,20));
        expect(!document.documentElement.dataset.testKey,'native Tab delivered');
        expect(document.activeElement===scroll,'Chromium includes implicit scroll-container focus');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_automatic_modal_focus_follows_dialog_state() {
    use wodget::{check, parser, web};
    let source = r#"app "Modal focus effects" {layout workspace;
        actor main {state open:bool=false;
            action show(){set open=true;}action close(){set open=false;}
            view {<button class="show" on:click={show()}>Open</button>
                <dialog aria-label="Modal" open={open}>
                    <button class="close" on:click={close()}>Close</button>
                </dialog>}}
    }"#;
    // F1 (automatic modal focus, presentation only): the label veto on dialog
    // state has no successor, and its graph sink is retired (A2). The program
    // compiles and the focus transitions are observed in the browser.
    let policy = super::uix_fixture::policy();
    let program = parser::parse(source).unwrap();
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    let output = web::emit(&checked);
    assert_no_flow_graph(&output);
    super::run_browser(
        output,
        r#"
        const q=s=>document.querySelector(s),show=q('.show'),close=q('.close'),modal=q('dialog');
        const until=async test=>{const end=performance.now()+2000;while(!test()&&performance.now()<end)await new Promise(r=>setTimeout(r,10));expect(test(),'modal focus transition settled');};
        show.focus();show.click();await until(()=>modal.open&&document.activeElement===close);
        expect(modal.matches(':modal'),'opening establishes native modality');
        close.click();await until(()=>!modal.open&&document.activeElement===show);
        expect(!document.querySelector('[data-recovery-error]'),'focus transitions do not reject the view');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_validation_focus_cannot_dispatch_author_effects_in_either_actor() {
    use wodget::{check, parser, web};
    let source = r#"app "Validation focus" {layout workspace;
      data out {value:number=0;} capability publish writes out.value;
      actor main {uses publish;state secret:text="";action noop(){}action focused(){invoke publish(2);}
        view{<form on:submit={noop()}><input class="secret" required="true" bind:value={secret} on:focus={focused()}><button type="submit">Submit</button></form>}}
      actor observer {reads out;uses publish;state probe:text="";action blurred(){invoke publish(1);}
        view{<input class="probe" bind:value={probe} on:blur={blurred()}><p class="result">{out.value}</p>}}
    }"#;
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"value":"number"}}},"capabilities":{"publish":{"store":"out","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]},"observer":{"reads":["out"],"uses":["publish"]}}}"#).unwrap();
    // F1 (automatic validation focus, presentation only): the label veto has
    // no successor. The runtime suppression of author focus and blur handlers
    // during host validation focus is what this case observes.
    let program = parser::parse(source).unwrap();
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    super::run_browser(
        web::emit(&checked),
        r#"
      const q=s=>document.querySelector(s),probe=q('.probe'),secret=q('.secret');
      probe.focus();q('form').dispatchEvent(new Event('submit',{bubbles:true,cancelable:true}));
      await new Promise(r=>setTimeout(r,30));
      expect(document.activeElement===secret,'invalid control focused');
      expect(q('.result').textContent==='0','host validation focus and cross-actor blur cannot dispatch author writes');
      probe.focus();secret.focus();await new Promise(r=>setTimeout(r,30));
      expect(q('.result').textContent==='2','ordinary focus handlers still dispatch after validation guard exits');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_native_ime_unicode_limits_and_readonly_keep_accepted_values() {
    let out = super::uix_fixture::compile(
        r#"
      <form on:submit={increment()}>
        <input class="entry" type="password" maxlength="2" bind:value={text} readonly={enabled}>
        <button type="submit">Submit</button>
      </form>
      <button class="readonly" on:click={toggle()}>Readonly</button>
      <p class="accepted">{text}</p><p class="count">{count}</p>
    "#,
        Profile::Uix1,
    )
    .unwrap();
    super::run_browser(
        out,
        r#"
      const q=s=>document.querySelector(s),entry=q('.entry'),form=q('form');
      const input=()=>entry.dispatchEvent(new InputEvent('input',{bubbles:true}));
      const submit=()=>form.dispatchEvent(new Event('submit',{bubbles:true,cancelable:true}));
      entry.focus();entry.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
      entry.value='仮';input();submit();expect(q('.accepted').textContent===''&&q('.count').textContent==='0','composition never publishes or submits');
      entry.value='😀';entry.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true}));input();
      expect(q('.accepted').textContent==='😀','one scalar at two UTF-16 units accepted');submit();expect(q('.count').textContent==='1','accepted scalar submits');
      entry.value='😀a';input();submit();expect(q('.accepted').textContent==='😀'&&q('.count').textContent==='1','over-limit draft neither truncates nor submits');
      entry.blur();expect(entry.value==='😀','blur restores complete accepted scalar');
      q('.readonly').click();entry.value='x';input();expect(q('.accepted').textContent==='😀','readonly synthetic edit cannot publish');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_native_sample_is_compiled_and_interactive() {
    use wodget::{check::Policy, source_files};
    let linked =
        source_files::load(std::path::Path::new("examples/uix-native.wodget"), None).unwrap();
    let policy: Policy =
        serde_json::from_str(include_str!("../../examples/uix-native-policy.json")).unwrap();
    super::run_browser(
        linked
            .compile_profile(&policy, false, Profile::Uix1)
            .unwrap(),
        r#"
      const q=s=>document.querySelector(s),delay=()=>new Promise(r=>setTimeout(r,50));
      q('button').click();await delay();expect(q('.status').textContent.includes('required controls'),'native invalid summary');
      q('[data-state=name]').value='Sample';q('[data-state=name]').dispatchEvent(new Event('input',{bubbles:true}));q('input[type=radio]').click();q('button').click();await delay();expect(q('.status').textContent==='Accepted settings for Sample','sample submit');
      q('summary').click();await delay();expect(q('details').open,'sample details opens');q('[data-state=completion]').value='0.8';q('[data-state=completion]').dispatchEvent(new Event('input',{bubbles:true}));await delay();expect(q('progress').value===0.8&&q('meter').value===0.8,'sample controls drive presentation');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_required_select_preserves_empty_placeholder_validity() {
    let out=super::uix_fixture::compile(r#"
      <form on:submit={increment()}><select required="true" bind:value={text}><option value="">Choose</option><option value="a">A</option></select><button type="submit">Submit</button></form><p class="count">{count}</p>
    "#,Profile::Uix1).unwrap();
    super::run_browser(
        out,
        r#"
      const el=document.querySelector('select'),button=document.querySelector('button');
      expect(el.validity.valueMissing,'empty first key remains native placeholder');button.click();await new Promise(r=>setTimeout(r,50));expect(document.querySelector('.count').textContent==='0','placeholder blocks submit');
      el.options[1].selected=true;el.dispatchEvent(new Event('change',{bubbles:true}));button.click();await new Promise(r=>setTimeout(r,50));expect(document.querySelector('.count').textContent==='1','real selection permits submit');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_radio_component_instances_and_keyed_rows_keep_group_identity() {
    use wodget::{check, parser, web};
    let source=super::uix_fixture::source(r#"
      <Choice><input class="a1" type="radio" group="same" option={"a"} bind:selected={selected}><input class="a2" type="radio" group="same" option={"b"} bind:selected={selected}></Choice>
      <Choice><input class="b1" type="radio" group="same" option={"a"} bind:selected={alternate}><input class="b2" type="radio" group="same" option={"b"} bind:selected={alternate}></Choice>
      {#each rows as row key row}<input class="row" type="radio" group="rows" option={row} bind:selected={row_value}>{/each}
      <button class="reorder" on:click={reorder()}>Reorder</button>
    "#).replace("actor main",r#"component Choice {slot children;view{<fieldset><legend>Choice</legend><slot></slot></fieldset>}} actor main"#)
      .replace("state selected:",r#"state alternate:option<text>=null;state row_value:option<text>=null;state rows:list<text>=["a","b"];action reorder(){set rows=["b","a"];}state selected:"#);
    let program = parser::parse(&source).unwrap();
    let policy = super::uix_fixture::policy();
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    super::run_browser(
        web::emit(&checked),
        r#"
      const q=s=>document.querySelector(s),delay=()=>new Promise(r=>setTimeout(r,50));
      expect(q('.a1').name===q('.a2').name&&q('.b1').name===q('.b2').name&&q('.a1').name!==q('.b1').name,'group identity is component scoped');
      q('.a1').click();q('.b2').click();await delay();expect(q('.a1').checked&&q('.b2').checked,'instances retain independent native selection');
      const rows=[...document.querySelectorAll('.row')],name=rows[0].name;expect(rows[1].name===name,'rows share actor group');
      rows[0].click();q('.reorder').click();await delay();const next=[...document.querySelectorAll('.row')];expect(next[1]===rows[0]&&rows[0].checked&&next.every(r=>r.name===name),'keyed reorder preserves group and retained selection');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_multi_select_publishes_dom_order_and_rejects_duplicate_model_keys() {
    let out=super::uix_fixture::compile(r#"
      <select multiple="true" bind:value={choices}><option value="a">A</option><optgroup label="Group"><option value="b">B</option></optgroup><option value="c">C</option></select>
      {#each choices as choice key choice}<span class="choice">{choice}</span>{/each}
      <button on:click={duplicate_choices()}>Duplicate</button>
    "#,Profile::Uix1).unwrap();
    super::run_browser(
        out,
        r#"
      const el=document.querySelector('select');el.options[2].selected=true;el.options[0].selected=true;el.dispatchEvent(new Event('change',{bubbles:true}));await new Promise(r=>setTimeout(r,50));
      expect([...document.querySelectorAll('.choice')].map(e=>e.textContent).join(',')==='a,c','selection publishes DOM option order');
      expect(el.value==='0','DOM uses private option ordinal');
      el.focus();el.blur();expect([...el.selectedOptions].map(e=>e.textContent).join(',')==='A,C','blur preserves key-backed selection');
      document.querySelector('button').click();await new Promise(r=>setTimeout(r,50));
      expect([...el.selectedOptions].map(e=>e.textContent).join(',')==='A,C','duplicate programmatic selection rejected before mutation');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_duplicate_radio_option_rejects_candidate_without_replacing_view() {
    let out = super::uix_fixture::compile(
        r#"
      <input type="radio" group="g" option={"one"} bind:selected={selected}>
      <input type="radio" group="g" option={text} bind:selected={selected}>
      <p>{text}</p><button on:click={duplicate_option()}>Duplicate</button>
    "#,
        Profile::Uix1,
    )
    .unwrap();
    super::run_browser(
        out,
        r#"
      const radio=document.querySelector('input');radio.click();document.querySelector('button').click();await new Promise(r=>setTimeout(r,50));
      expect(document.querySelector('[data-compartment]').dataset.runtimeError==='UIX_SELECTION','duplicate option rejected');
      expect(document.querySelector('input')===radio&&radio.checked,'prior radio identity and selection retained');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_radio_selection_missing_and_duplicate_options_are_atomic() {
    let out=super::uix_fixture::compile(r#"
      <input class="one" type="radio" group="choice" option={"one"} bind:selected={selected}>
      {#if !enabled}<input class="two" type="radio" group="choice" option={"two"} bind:selected={selected}>{/if}
      <button class="remove" on:click={remove_option()}>Remove</button>
      <p class="selected">{value_or(selected,"none")}</p>
    "#,Profile::Uix1).unwrap();
    super::run_browser(
        out,
        r#"
      const q=s=>document.querySelector(s);
      expect(q('.one').name===q('.two').name,'shared native group');
      q('.two').click();await new Promise(r=>setTimeout(r,50));
      expect(q('.selected').textContent==='two'&&q('.two').checked&&!q('.one').checked,'typed selection');
      q('.remove').click();await new Promise(r=>setTimeout(r,50));
      expect(!q('.two')&&!q('.one').checked,'removed option does not select fallback');
      expect(q('.selected').textContent==='two'&&q('.one').dataset.selectionMissing==='true','model retained with missing diagnostic');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_form_validity_blocks_actions_and_focuses_first_invalid_control() {
    let out = super::uix_fixture::compile(
        r#"
      <form on:submit={increment()} on:invalid={toggled(false)}>
        <input class="entry" type="text" required="true" bind:value={text}>
        <button type="submit">Submit</button>
      </form><p class="count">{count}</p>
    "#,
        Profile::Uix1,
    )
    .unwrap();
    super::run_browser(
        out,
        r#"
      const q=s=>document.querySelector(s);
      q('button').click();await new Promise(r=>setTimeout(r,50));
      expect(q('.count').textContent==='1','invalid event once, submit not dispatched');
      expect(document.activeElement===q('.entry'),'first invalid control focused');
      q('.entry').value='valid';q('.entry').dispatchEvent(new Event('input',{bubbles:true}));
      q('button').click();await new Promise(r=>setTimeout(r,50));
      expect(q('.count').textContent==='2','valid submit dispatched once');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_details_settles_without_echo_and_range_uses_decimal_points() {
    let mut out=super::uix_fixture::compile(r#"
      <button class="toggle" on:click={toggle()}>Toggle</button>
      <button class="invalid" on:click={invalid()}>Invalid</button>
      <details open={enabled} on:toggle={toggled(event.open)}><summary>Settings</summary><p>Content</p></details>
      <input type="range" min="-0.5" max="1" step="0.1" bind:value={amount}>
      <p class="count">{count}</p><p class="amount">{amount}</p>
    "#,Profile::Uix1).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.uixRange={nearest:rangeNearest,plan:rangePlan};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        out,
        r#"
      const q=s=>document.querySelector(s),delay=()=>new Promise(r=>setTimeout(r,100));
      await delay();expect(q('.count').textContent==='0','no initial toggle echo');
      q('.toggle').click();await delay();expect(q('details').open&&q('.count').textContent==='0','programmatic open no echo');
      q('summary').click();await delay();expect(!q('details').open&&q('.count').textContent==='1','one user toggle');
      const range=q('input');range.value='0.3';range.dispatchEvent(new Event('input',{bubbles:true}));await delay();
      expect(q('.amount').textContent==='0.3','decimal step admitted exactly');
      const p=uixRange.plan({attrs:{'native:range':JSON.stringify({min:'0',step:'1',scale:1,last:10})}});
      expect(uixRange.nearest(p,0.15)===0.2,'midpoint tie goes up');
      q('.invalid').click();await delay();expect(range.value==='0.3','off-plan model does not clamp DOM');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_boolean_properties_and_atomic_native_bounds() {
    let out=super::uix_fixture::compile(r#"
      <button class="toggle" on:click={toggle()}>Toggle</button>
      <button class="invalid" on:click={invalid()}>Invalid</button>
      <div class="hidden" hidden={enabled}>Visible</div>
      <fieldset disabled={enabled}><legend>Controls</legend><input type="password" bind:value={text}><button class="owned" on:click={increment()}>Count</button></fieldset>
      <input type="checkbox" bind:checked={enabled} indeterminate="false">
      <progress value={amount} max="1"></progress><meter value={amount}></meter>
      <p class="count">{count}</p>
    "#,Profile::Uix1).unwrap();
    super::run_browser(
        out,
        r#"
      const q=s=>document.querySelector(s);
      expect(!q('.hidden').hasAttribute('hidden'),'false hidden absent');
      expect(!q('fieldset').disabled,'false disabled absent');
      expect(!q('input[type=checkbox]').indeterminate,'property false');
      q('.toggle').click();await new Promise(r=>setTimeout(r,50));
      expect(q('.hidden').hidden&&q('fieldset').disabled,'true native flags');
      q('.owned').dispatchEvent(new MouseEvent('click',{bubbles:true}));
      expect(q('.count').textContent==='0','disabled synthetic event denied');
      q('.invalid').click();await new Promise(r=>setTimeout(r,50));
      expect(q('progress').value===0.5&&q('meter').value===0.5,'invalid candidate leaves previous DOM');
      expect(q('[data-compartment]').dataset.runtimeError==='UIX_BOUNDS','explicit bounds error');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_source_match_metadata_preserves_component_events_and_actions() {
    use wodget::{check, parser, web};
    let source = r#"app "Located matches" {layout workspace;
      union Choice {None; Some(number);}
      component Panel {
        prop title:text; event choose:number;
        view {<button class="choose" on:click={choose(match(Choice::Some(7)){None=>0;Some(value)=>value;})}>{title}</button>}
      }
      actor main {
        state count:number=0;
        derive shown:text=match(Choice::Some(count)){None=>"none";Some(value)=>text(value);};
        action apply(input:number){match(Choice::Some(input)){None=>{set count=0;}Some(value)=>{set count=value;}}}
        view {<Panel title="Quoted 😀" on:choose={apply(event)}></Panel><p class="result">{shown}</p>}
      }}"#;
    let p = parser::parse(source).unwrap();
    let policy = super::uix_fixture::policy();
    let out = web::emit(&check::check_profile(&p, &policy, Profile::Uix1).unwrap());
    super::run_browser(
        out,
        r#"
      const button=document.querySelector('.choose'),result=document.querySelector('.result');
      expect(button.textContent==='Quoted 😀'&&result.textContent==='0','quoted prop and expression match render');
      button.click();
      expect(result.textContent==='7','event match binds its lexical payload and statement match updates state');
    "#,
    );
}
