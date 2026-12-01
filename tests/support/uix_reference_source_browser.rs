#[path = "uix_references.rs"]
mod fixture;

const SETUP: &str = r#"
 const q=s=>document.querySelector(s),all=s=>[...document.querySelectorAll(s)];
 const wait=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('compiled reference timeout: '+f+' status='+q('.status')?.textContent);};
 await wait(()=>document.documentElement.dataset.ready==='true');
 const focused=()=>document.activeElement===q('.entry');
"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_source_static_execution_keeps_reference_lifetimes() {
    super::run_browser(
        fixture::compile_static(),
        &format!(
            "{SETUP}{}",
            r#"
      q('.remember').click();await wait(()=>q('.status').textContent==='Remembered');
      q('.slot-focus').click();await wait(focused);
      q('.toggle').click();await wait(()=>!q('.entry'));
      expect(document.activeElement===q('.toggle'),'AOT backend shares reference fallback semantics');
      q('.toggle').click();await wait(()=>q('.entry'));
      q('.focus-saved').click();await wait(()=>q('.status').textContent==='stale_owner');
      q('.focus-field').click();await wait(focused);
      expect(q('.field label').htmlFor===q('.entry').id,'AOT remount relationships resolve to the new attachment');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_source_exports_slots_outputs_and_registered_focus() {
    super::run_browser(
        fixture::compile(),
        &format!(
            "{SETUP}{}",
            r#"
      const entry=q('.entry');
      expect(entry.id && q('.field label').htmlFor===entry.id,'typed label resolves an exported component attachment');
      q('.focus-field').click();await wait(focused);
      expect(q('.status').textContent==='focused','registered focus returns its typed status');
      q('.toggle').focus();q('.slot-focus').click();await wait(focused);
      q('.remember').click();await wait(()=>q('.status').textContent==='Remembered');
      q('.toggle').focus();q('.focus-saved').click();await wait(focused);
      expect(q('.status').textContent==='focused','queued output carries an owned reference into local state and back through a capability');
      expect(!q('[data-recovery-error]'),'normal compiled local-reference flow commits without recovery');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_source_keyed_relationships_survive_reorder_and_clear_on_detach() {
    super::run_browser(
        fixture::compile(),
        &format!(
            "{SETUP}{}",
            r#"
      const options=all('.option'),ids=options.map(el=>el.id),list=q('.choices');
      expect(new Set(ids).size===3 && ids.every(Boolean),'keyed references get distinct DOM identities');
      expect(!ids.some(id=>id.includes('Alpha')||id.includes('Beta')||id.includes('😀')),'reference DOM identities do not contain author keys');
      options[2].click();await wait(()=>list.getAttribute('aria-activedescendant')===ids[2]);
      q('.reverse').click();await wait(()=>all('.option')[0]===options[2]);
      expect(list.getAttribute('aria-activedescendant')===ids[2],'relationship retains the same keyed attachment after reorder');
      q('.clear').click();await wait(()=>all('.option').length===0);
      expect(!list.hasAttribute('aria-activedescendant'),'unattached target is omitted instead of emitting a fictitious relationship');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_source_retirement_restores_fallback_and_does_not_revive_saved_owner() {
    super::run_browser(
        fixture::compile(),
        &format!(
            "{SETUP}{}",
            r#"
      const entry=q('.entry'),id=entry.id;
      q('.remember').click();await wait(()=>q('.status').textContent==='Remembered');
      q('.focus-field').click();await wait(focused);
      q('.toggle').click();await wait(()=>!q('.entry'));
      expect(document.activeElement===q('.toggle'),'removing focused child selects declared surviving fallback');
      q('.focus-field').click();await wait(()=>q('.status').textContent==='not_mounted');
      q('.focus-saved').click();await wait(()=>q('.status').textContent==='stale_owner');
      q('.toggle').click();await wait(()=>q('.entry'));
      expect(q('.entry')!==entry && q('.entry').id!==id,'new component instance has a new attachment identity');
      q('.focus-field').click();await wait(focused);
      q('.toggle').focus();q('.focus-saved').click();await wait(()=>q('.status').textContent==='stale_owner');
      expect(document.activeElement===q('.toggle'),'saved retired owner cannot redirect focus into its replacement');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_source_two_component_copies_keep_independent_exports() {
    let mut sources = fixture::sources();
    let app = sources.get_mut("app.wodget").unwrap();
    *app = app.replace("ref field:", "ref second:element_ref<text_input>;ref field:")
        .replace("<p class=\"status\"", "<Field ref:entry={second}></Field><button class=\"focus-second\" on:click={focus(second)}>Focus second</button><p class=\"status\"");
    super::run_browser(
        fixture::compile_sources(&sources),
        &format!(
            "{SETUP}{}",
            r#"
      const fields=all('.field'),inputs=all('.entry');
      expect(inputs.length===2 && inputs[0].id!==inputs[1].id,'library copies have distinct attachments');
      expect(fields.every((f,i)=>f.querySelector('label').htmlFor===inputs[i].id),'each label resolves its own local ref');
      q('.focus-second').click();await wait(()=>document.activeElement===inputs[1]);
      q('.toggle').click();await wait(()=>all('.entry').length===1);
      expect(document.activeElement===inputs[1] && inputs[1].isConnected,'retiring one exporter preserves the other copy');
      q('.focus-field').click();await wait(()=>q('.status').textContent==='not_mounted');
      expect(document.activeElement===inputs[1],'unmounted first alias cannot select the second component');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_source_duplicate_attachment_rejects_candidate_without_rebinding() {
    let mut sources = fixture::sources();
    let app = sources.get_mut("app.wodget").unwrap();
    *app = app.replace("state mounted:", "state duplicate:bool=false;action duplicate_ref(){set duplicate=true;}state mounted:")
        .replace("<p class=\"status\"", "<button class=\"duplicate\" on:click={duplicate_ref()}>Duplicate</button>{#if duplicate}<div ref={options[\"Alpha\"]} role=\"option\">Duplicate</div>{/if}<p class=\"status\"");
    super::run_browser(
        fixture::compile_sources(&sources),
        &format!(
            "{SETUP}{}",
            r#"
      const option=q('.option'),id=option.id;
      option.click();await wait(()=>q('.choices').getAttribute('aria-activedescendant')===id);
      q('.duplicate').click();await new Promise(r=>setTimeout(r,60));
      expect(q('.option')===option && option.id===id,'failed attachment snapshot preserves committed keyed node');
      expect(all('[role=option]').length===3,'no partially attached duplicate enters DOM');
      expect(q('.choices').getAttribute('aria-activedescendant')===id,'failed candidate preserves accepted relationship');
      q('.toggle').focus();q('.focus-field').click();await new Promise(r=>setTimeout(r,60));
      expect(document.activeElement===q('.toggle'),'focus does not execute against the older accepted view after candidate rejection');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_source_popover_relationships_use_current_commit_visibility() {
    let mut sources = fixture::sources();
    let app = sources.get_mut("app.wodget").unwrap();
    *app = app.replace("state mounted:", "state popup:bool=false;action toggle_popup(){set popup=!popup;}state mounted:")
        .replace("<p class=\"status\"", "<button class=\"popup-toggle\" id=\"popup-anchor\" on:click={toggle_popup()}>Toggle popup</button><p class=\"status\"")
        .replace("class=\"choices\"", "class=\"choices\" anchor=\"popup-anchor\" popover={popup} on:cancel={toggle_popup()}")
        .replace("aria-activedescendant={selected}", "aria-activedescendant={options[\"Alpha\"]}");
    super::run_browser(
        fixture::compile_sources(&sources),
        &format!(
            "{SETUP}{}",
            r#"
      let popup=q('.choices'),option=q('.option');
      expect(!popup.hasAttribute('aria-activedescendant'),'initially closed popup omits its invisible active target');
      q('.popup-toggle').click();await wait(()=>popup.matches(':popover-open'));
      expect(popup.getAttribute('aria-activedescendant')===option.id,'opening publishes active descendant from current visibility');
      const setAttribute=Element.prototype.setAttribute;let injected=false;
      Element.prototype.setAttribute=function(name,value){if(this===popup&&name==='aria-activedescendant'&&!injected){injected=true;throw Error('test relationship commit failure');}return setAttribute.call(this,name,value);};
      try{q('.reverse').click();}finally{Element.prototype.setAttribute=setAttribute;}
      await wait(()=>q('.choices')!==popup);popup=q('.choices');option=q('.option');
      expect(injected && popup.matches(':popover-open'),'failed commit recovers previously open popup');
      expect(popup.getAttribute('aria-activedescendant')===option.id,'recovery samples visibility after reopening the accepted popup');
      expect(!q('[data-recovery-error]'),'presentation recovery succeeds');
      q('.popup-toggle').click();await wait(()=>!popup.matches(':popover-open'));
      expect(!popup.hasAttribute('aria-activedescendant'),'closing clears hidden active descendant in the same commit');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_source_unfocusable_box_fallback_tries_enclosing_declaration() {
    let mut sources = fixture::sources();
    let app = sources.get_mut("app.wodget").unwrap();
    *app = app.replace("ref field:", "ref unusable:element_ref<focusable>;ref field:")
        .replace("{#if mounted}", "<section focus-fallback={unusable}><div class=\"unusable\" tabindex=\"0\" ref={unusable}>No focus box</div>{#if mounted}")
        .replace("{/if}", "{/if}</section>")
        .replace("style {", "style { .unusable { display: contents; }");
    super::run_browser(
        fixture::compile_sources(&sources),
        &format!(
            "{SETUP}{}",
            r#"
      q('.focus-field').click();await wait(focused);
      q('.toggle').click();await wait(()=>!q('.entry'));
      expect(document.activeElement===q('.toggle'),'unfocusable inner fallback yields to usable outer fallback');
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_source_rejected_modal_commit_preserves_external_focus_and_suppresses_handlers() {
    let mut sources = fixture::sources();
    let app = sources.get_mut("app.wodget").unwrap();
    *app = app.replace("ref field:", "ref modal_input:element_ref<text_input>;ref field:")
        .replace("state mounted:", "state modal:bool=false;state modal_text:text=\"\";state focus_count:number=0;action show_modal(){set modal=true;}action close_modal(){set modal=false;}action count_focus(){set focus_count=focus_count+1;}state mounted:")
        .replace("<p class=\"status\"", "<button class=\"show-modal\" on:click={show_modal()}>Open modal</button><dialog class=\"rejected-modal\" open={modal} aria-label=\"Test modal\" on:cancel={close_modal()}><input class=\"modal-input\" ref={modal_input} bind:value={modal_text} on:focus={count_focus()}></dialog><p class=\"focus-count\">{focus_count}</p><p class=\"status\"");
    super::run_browser(
        fixture::compile_sources(&sources),
        &format!(
            "{SETUP}{}",
            r#"
      const external=document.createElement('button');external.textContent='External owner';document.body.append(external);external.focus();
      const original=getComputedStyle;let injected=false,nativeFocus=0;
      const observe=e=>{if(e.target.matches('.modal-input'))nativeFocus++;};document.addEventListener('focus',observe,true);
      globalThis.getComputedStyle=function(el,...args){if(!injected&&el.matches('.rejected-modal')&&el.open){injected=true;throw Error('test modal presentation failure');}return original.call(this,el,...args);};
      try{q('.show-modal').click();}finally{globalThis.getComputedStyle=original;}
      expect(injected && !q('.rejected-modal').open,'failed post-modal presentation recovers accepted closed dialog');
      expect(document.activeElement===external,'recovery preserves the still-live external focus owner');
      expect(q('.focus-count').textContent==='0','native modal focus during failed commit cannot dispatch source handlers');
      expect(nativeFocus===1,'native showModal may focus once before a later commit failure; recovery does not replay the rejected open');
      expect(!q('[data-recovery-error]'),'accepted view recovery succeeds');
      q('.reverse').click();await wait(()=>q('.rejected-modal').open);
      expect(q('.focus-count').textContent==='0','a later accepted render exposes no hidden source-handler write from rollback');
      document.removeEventListener('focus',observe,true);external.remove();
    "#
        ),
    );
}
