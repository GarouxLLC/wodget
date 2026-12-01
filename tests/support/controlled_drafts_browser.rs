use super::plan_review_browser::fixture;

// This observes native property writes, rather than merely checking the eventual
// model, so an old-value/new-value flicker cannot pass with a correct final text.
fn observe_draft(mut out: wodget::artifacts::Artifacts) -> wodget::artifacts::Artifacts {
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert_eq!(js.matches(marker).count(), 1);
    *js = js.replacen(
        marker,
        &format!(
            "globalThis.composerDraft=()=>actors.get('main').config.state.draft.value;\n{marker}"
        ),
        1,
    );
    out
}

const TYPING: &str = r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){for(let i=0;i<300;i++){if(f())return;await pause();}throw Error(m);}
 async function keys(text){document.documentElement.dataset.testKeys=text;await until(()=>!document.documentElement.dataset.testKeys,'trusted keys delivered');await pause();}
 await until(()=>q(ENTRY),'composer mounted');
 let input=q(ENTRY);input.focus();
 const proto=HTMLTextAreaElement.prototype,descriptor=Object.getOwnPropertyDescriptor(proto,'value'),selection=proto.setSelectionRange;
 let writes=[],repairs=[],trusted=0;
 Object.defineProperty(proto,'value',{...descriptor,set(value){if(this===input)writes.push(value);descriptor.set.call(this,value);}});
 proto.setSelectionRange=function(...args){if(this===input)repairs.push(args);return selection.apply(this,args);};
 input.addEventListener('input',event=>{if(event.isTrusted)trusted++;});
 await keys('ok');
 expect(input.value==='ok'&&input.selectionStart===2&&input.selectionEnd===2,'two keys keep order and caret: '+input.value+'/'+input.selectionStart);
 expect(trusted===2,'one trusted native input per character');
 expect(writes.length===0&&repairs.length===0,'acknowledgements must not write text or repair an undisturbed caret');
 input.setSelectionRange(1,1);repairs=[];
 await keys('xy');
 expect(input.value==='oxyk'&&input.selectionStart===3,'native insertion in middle');
 expect(writes.length===0&&repairs.length===0,'middle insertion stays browser-owned');
 input.setSelectionRange(input.value.length,input.value.length);repairs=[];
 await keys('abcdefghijklmnopqrstuvwxyz');
 expect(input.value==='oxykabcdefghijklmnopqrstuvwxyz'&&input.selectionStart===30,'burst keeps every character and final caret');
 expect(writes.length===0&&repairs.length===0,'no flicker during burst');
 // A same-task burst exercises older echoes still in the component output
 // queue. This complements, and does not replace, the trusted keyboard tests.
 for(const letter of ['a','b','c']){input.setRangeText(letter,input.value.length,input.value.length,'end');input.dispatchEvent(new InputEvent('input',{bubbles:true,inputType:'insertText',data:letter}));}
 await pause();
 expect(input.value==='oxykabcdefghijklmnopqrstuvwxyzabc'&&input.selectionStart===33,'older queued echoes cannot rewind a newer edit');
 expect(writes.length===0,'queued echoes do not write back old text');await until(()=>composerDraft()===input.value,'parent catches up with latest native draft');
 q(CLEAR).click();await until(()=>q(ENTRY)?.value==='','explicit discard clears');
 expect(!q('[data-runtime-error]'),'no render fault');
"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn controlled_drafts_plan_review_real_keys_and_discard() {
    super::run_browser(
        observe_draft(fixture::output()),
        &TYPING
            .replace("ENTRY", "'.review-comments .ui-comment-composer textarea'")
            .replace("CLEAR", "'.discard'"),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn controlled_drafts_message_workspace_real_keys_and_clear() {
    super::run_browser(
        observe_draft(fixture::message_output()),
        &TYPING
            .replace("ENTRY", "'.ui-comment-composer textarea'")
            .replace("CLEAR", "'.ui-selection-toolbar button'"),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn controlled_drafts_direct_bound_replacements_and_keyed_moves() {
    use wodget::{check, parser, web};
    for managed in [false, true] {
        let source = r#"app "Native text updates" {layout workspace;
actor main {
 state direct:text="";state bound:text="";state rows:list<number>=[1,2];state ticks:number=0;
 REFS
 action edit(value:text){set direct=value;}
 action replace(){set direct="replacement";set bound="replacement";}
 action clear(){set direct="";set bound="";}
 action reorder(){set rows=reverse(rows);}
 action tick(){set ticks=ticks+1;} action ignore(value:text){}
 view {
 <textarea class="direct" value={direct} on:input={edit(event.value)} REF></textarea>
 <input class="bound" bind:value={bound}>
 <button class="replace" on:click={replace()}>Replace</button>
 <button class="clear" on:click={clear()}>Clear</button>
 <button class="reorder" on:click={reorder()}>Reorder</button>
 <button class="tick" on:click={tick()}>Tick</button>
 <output class="direct-model">{direct}</output><output class="bound-model">{bound}</output><p>{ticks}</p>
 {#each rows as row key row}<div><input class="row" value={text(row)} on:input={ignore(event.value)}></div>{/each}
 }
}}"#
            .replace("REFS", if managed {"ref entry:element_ref<text_input>;"} else {""})
            .replace("REF", if managed {"ref={entry}"} else {""});
        let program = parser::parse(&source).unwrap();
        let policy = super::fold_join_fixture::policy(&source);
        let checked = check::check_profile(
            &program,
            &policy,
            if managed {
                web::profile::Profile::Uix1
            } else {
                web::profile::Profile::Legacy
            },
        )
        .unwrap();
        super::run_browser(
            web::emit(&checked),
            r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){for(let i=0;i<200;i++){if(f())return;await pause();}throw Error(m);}
 async function keys(text){document.documentElement.dataset.testKeys=text;await until(()=>!document.documentElement.dataset.testKeys,'keys delivered');await pause();}
 for(const cls of ['direct','bound']){
   const el=q('.'+cls);el.focus();await keys('ok');
   expect(el.value==='ok'&&el.selectionStart===2&&q('.'+cls+'-model').textContent==='ok',cls+' native input');
   el.setSelectionRange(1,1);await keys('xy');
   expect(el.value==='oxyk'&&el.selectionStart===3,cls+' middle insertion');
   q('.tick').click();expect(el.selectionStart===3,cls+' unrelated commit preserves caret');
 }
 const direct=q('.direct');direct.focus();direct.setSelectionRange(1,3,'backward');
 q('.replace').click();
 expect(direct.value==='replacement'&&direct.selectionStart===1&&direct.selectionEnd===3&&direct.selectionDirection==='backward','actual text replacement repairs the saved selection');
 q('.clear').click();expect(direct.value===''&&q('.bound').value===''&&direct.selectionStart===0,'explicit model clear wins');
 const row=q('.row');row.focus();row.setSelectionRange(0,1);
 q('.reorder').click();
 expect(document.querySelectorAll('.row')[1]===row&&document.activeElement===row&&row.selectionStart===0&&row.selectionEnd===1,'keyed move retains element, repairs focus and selection');
 expect(!q('[data-runtime-error]'),'no view failure');
 "#,
        );
    }
}
