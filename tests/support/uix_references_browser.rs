//! Runtime integration probes while source reference admission is still closed.
//! Hooks are added only to these emitted test artifacts, never to shipped output.
use wodget::web::profile::Profile;

const DOM_SETUP: &str = r#"
 const t=referencesTest,a=t.actors.get('main');
 a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;
 const element=(tag,attrs={},dynamic={},children=[])=>({kind:'element',tag,attrs,dynamic,children,events:{},binding:null});
 a.config.references=[{kind:'text_input',key:null},{kind:'popup',key:null},{kind:'option',key:'text'}];
 const entry=t.referenceRead(a,null,0,null),popup=t.referenceRead(a,null,1,null),option=t.referenceRead(a,null,2,'private-customer-key');
 const fieldPlan=element('input',{class:'entry',role:'combobox'},{ref:0,'aria-controls':1,'aria-activedescendant':2});
 const listPlan=element('div',{class:'choices',role:'listbox'},{ref:0,hidden:2},[element('div',{class:'choice',role:'option'},{ref:1})]);
 a.config.template=[element('label',{class:'caption'},{for:0}),fieldPlan,{kind:'if',slot:3,yes:[listPlan],no:[]},{kind:'if',slot:4,yes:[element('input',{class:'duplicate'},{ref:0})],no:[]}];
 const val=type=>({kind:'value',type});
 a.config.descriptors=[val({elementref:'text_input'}),val({elementref:'popup'}),val({option:{elementref:'option'}}),{kind:'if',yes:[val({elementref:'popup'}),val({elementref:'option'}),val('bool')],no:[]},{kind:'if',yes:[val({elementref:'text_input'})],no:[]}];
 let hidden=false,present=true,duplicate=false;
 a.instance={view:()=>[entry,popup,option,[present,present?[popup,option,hidden]:[]],[duplicate,duplicate?[entry]:[]]]};
 const q=s=>a.root.querySelector(s);
 t.refresh(a);
"#;

fn run(script: &str) {
    run_with_css(script, "");
}

// Test-only checked-plan construction while production source admission is gated.
// Calls still traverse action ownership, capability admission and the broker.
const FOCUS_SETUP: &str = r#"
 const t=referencesTest,a=t.actors.get('main'),api=t.apiFor(a),replies=[];
 a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;
 const element=(tag,attrs={},dynamic={},children=[])=>({kind:'element',tag,attrs,dynamic,children,events:{},binding:null}),val=type=>({kind:'value',type});
 a.config.references=[{kind:'text_input',key:null},{kind:'text_input',key:null},{kind:'text_input',key:null},{kind:'focusable',key:null}];
 const entry=t.referenceRead(a,null,0,null),alternative=t.referenceRead(a,null,1,null),inner=t.referenceRead(a,null,2,null),missing=t.referenceRead(a,null,3,null);
 const entryPlan=element('input',{class:'entry'},{ref:0}),alternativePlan=element('input',{class:'alternative'},{ref:1});
 a.config.template=[element('button',{class:'before'}),{kind:'if',slot:3,yes:[entryPlan],no:[]},alternativePlan,element('dialog',{class:'modal'},{open:4},[element('input',{class:'inner'},{ref:2})])];
 a.config.descriptors=[val({elementref:'text_input'}),val({elementref:'text_input'}),val({elementref:'text_input'}),{kind:'if',yes:[val({elementref:'text_input'})],no:[]},val('bool')];
 a.config.state.enabled.value=false;a.config.state.modal={type:'bool',value:false};
 a.config.reactivity.view=['state:enabled','state:modal','state:count'];
 const view=()=>[entry,alternative,inner,[api.state('enabled'),api.state('enabled')?[entry]:[]],api.state('modal')];
 a.instance={...a.instance,view};
 const q=s=>a.root.querySelector(s);t.refresh(a);
 t.program.scalars.FocusStatus={kind:'enum',values:['focused','not_mounted','not_focusable','blocked_by_modal']};
 t.program.scalars.ServiceCode={kind:'enum',values:['denied','unsupported','invalid_input','stale_owner','stale_handle','limit_exceeded','busy','io_failure','activation_required','unknown_completion']};
 t.program.scalars.ServiceRetry={kind:'enum',values:['never','explicit','reconcile']};
 t.program.scalars.ServiceMessage={kind:'text',max_utf8_bytes:512};
 t.program.records.FocusInput={target:{elementref:'focusable'},prevent_scroll:'bool'};
 t.program.records.FocusProblem={code:{record:'ServiceCode'},retry:{record:'ServiceRetry'},message:{record:'ServiceMessage'}};
 t.program.unions.FocusReply={Ok:{record:'FocusStatus'},Error:{record:'FocusProblem'}};
 const name='focus_demo';a.config.uses.push(name);t.program.policy.actors.main.uses.push(name);
 t.program.policy.operations[name]={kind:'mutation',input:{record:'FocusInput'},output:{record:'FocusReply'},binding:name,invalidates:[]};
 t.program.providers[name]={transport:'host',adapter:'focus',path:''};
 const request=async(token,target)=>{const result=await api.settled(token,name,{target,prevent_scroll:true},'mutation');replies.push(result);return result;};
 const addAction=(name,fn,params=[])=>{
   a.instance.actions={...a.instance.actions,[name]:fn};a.config.actions[name]=params;
   a.config.actionPolicies[name]={concurrency:'parallel',lifetime:'actor',scope:null};
   a.actions[name]={pending:false,error:null,active:new Set(),queue:[],generation:0};
 };
 addAction('request',request,[{name:'target',ty:{elementref:'focusable'}}]);
 addAction('mountFocus',token=>{api.set(token,['enabled'],true);return request(token,entry);});
 addAction('hide',token=>api.set(token,['enabled'],false));
 addAction('show',token=>api.set(token,['enabled'],true));
 addAction('modal',token=>api.set(token,['modal'],true));
 addAction('cancelFocus',token=>api.cancelAction(token,'request'));
 const invoke=async target=>{expect(await t.dispatch(a,'request',[target]),'focus action completes');return replies.at(-1);};
 const status=(reply,value)=>expect(reply.tag==='Returned'&&reply.value.tag==='Ok'&&reply.value.value===value,'focus status '+value+': '+JSON.stringify(reply));
 const problem=(reply,code,retry='never')=>expect(reply.tag==='Returned'&&reply.value.tag==='Error'&&reply.value.value.code===code&&reply.value.value.value===undefined&&reply.value.value.retry===retry,'focus error '+code+': '+JSON.stringify(reply));
"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_service_commits_mount_and_checks_live_presentation_and_modal() {
    run(&format!(
        "{FOCUS_SETUP}{}",
        r#"
      q('.before').focus();status(await invoke(entry),'not_mounted');
      expect(document.activeElement===q('.before'),'unmounted reference never focuses another element');
      expect(await t.dispatch(a,'mountFocus',[]),'mount and focus completes');status(replies.at(-1),'focused');
      expect(document.activeElement===q('.entry'),'mount in requesting segment precedes ticket capture');
      q('.before').focus();const pending=t.dispatch(a,'request',[entry]);q('.entry').disabled=true;await pending;
      status(replies.at(-1),'not_focusable');expect(document.activeElement===q('.before'),'effect-time disabled state is authoritative');q('.entry').disabled=false;
      q('.entry').style.display='none';status(await invoke(entry),'not_focusable');q('.entry').style.display='';
      await t.dispatch(a,'modal',[]);status(await invoke(alternative),'blocked_by_modal');
      status(await invoke(inner),'focused');expect(document.activeElement===q('.inner'),'target in active owning modal focuses');
      t.referenceMeta(a,missing).retired=true;problem(await invoke(missing),'stale_owner');
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_service_observes_another_actors_committed_modal_at_delivery() {
    run_with_prelude(
        &format!(
            "{FOCUS_SETUP}{}",
            r#"
      const owner=t.actors.get('modal_owner');
      owner.viewLifetime.dispose();owner.viewLifetime=t.lifetime(owner.lifetime);owner.tree=[];owner.mounted=false;owner.accepted=null;
      owner.config.template=[element('dialog',{'aria-label':'Other actor',class:'foreign-modal'},{open:0},[element('input',{class:'foreign-entry'})])];
      owner.config.descriptors=[val('bool')];let open=false,reject=false;
      owner.instance={...owner.instance,view:()=>{if(reject)throw Error('foreign candidate rejected');return [open];}};
      t.refresh(owner);status(await invoke(alternative),'focused');
      const pending=t.dispatch(a,'request',[alternative]);open=true;t.refresh(owner);await pending;
      status(replies.at(-1),'blocked_by_modal');
      expect(owner.root.contains(document.activeElement),'another actor modal blocks the queued focus at delivery');
      open=false;t.refresh(owner);status(await invoke(alternative),'focused');
      // The requesting actor's own reference and state stay unchanged. Failure
      // of the other owner's candidate changes the observed modal outcome.
      open=true;reject=true;let failed=false;try{t.refresh(owner);}catch{failed=true;}
      expect(failed&&!owner.root.querySelector('dialog').open,'rejected owner candidate keeps committed modal closed');
      status(await invoke(alternative),'focused');reject=false;t.refresh(owner);
      status(await invoke(alternative),'blocked_by_modal');
      owner.viewLifetime.dispose();owner.root.replaceChildren();status(await invoke(alternative),'focused');
      expect(document.activeElement===q('.alternative'),'retiring the foreign modal releases containment');
    "#
        ),
        "",
        r#"
      const modalOwner=structuredClone(program.actors[0]);modalOwner.name='modal_owner';
      program.actors.push(modalOwner);program.policy.actors.modal_owner={...program.policy.actors.main};
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_service_supersedes_cancels_and_rejects_replaced_attachment() {
    run(&format!(
        "{FOCUS_SETUP}{}",
        r#"
      await t.dispatch(a,'show',[]);q('.before').focus();let entryEffects=0;
      q('.entry').addEventListener('focus',()=>entryEffects++);
      const first=t.dispatch(a,'request',[entry]),second=t.dispatch(a,'request',[alternative]);await Promise.all([first,second]);
      problem(replies.at(-2),'busy','explicit');status(replies.at(-1),'focused');
      expect(entryEffects===0&&document.activeElement===q('.alternative'),'only the latest pending actor command has an effect');
      q('.before').focus();const cancelled=t.dispatch(a,'request',[entry]);await t.dispatch(a,'cancelFocus',[]);await cancelled;
      expect(replies.at(-1).tag==='Cancelled'&&document.activeElement===q('.before'),'cancel before effect produces Cancelled and no focus: '+JSON.stringify(replies.at(-1))+' active '+document.activeElement?.className);
      const replaced=t.dispatch(a,'request',[entry]);t.dispatch(a,'hide',[]);t.dispatch(a,'show',[]);await replaced;
      status(replies.at(-1),'not_mounted');expect(document.activeElement===q('.before'),'old attachment generation cannot focus a replacement');
      t.dispatch(a,'hide',[]);const absent=t.dispatch(a,'request',[entry]);t.dispatch(a,'show',[]);await absent;
      status(replies.at(-1),'not_mounted');expect(document.activeElement===q('.before'),'unmounted ticket cannot acquire a later attachment');
      expect(!a.focusPending&&!a.focusScheduled,'settled jobs release pending state');
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_service_preserves_failure_evidence_and_suppresses_author_events() {
    run(&format!(
        "{FOCUS_SETUP}{}",
        r#"
      let authorEvents=0;addAction('authorFocus',()=>authorEvents++);
      a.instance.events=[()=>[]];alternativePlan.events.focus={action:'authorFocus',evaluator:0,captures:[],reads_payload:false,payload:'null'};
      // Install the newly declared event on a fresh native record.
      a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;t.refresh(a);
      q('.before').focus();status(await invoke(alternative),'focused');expect(authorEvents===0,'service focus suppresses author focus delivery');
      q('.before').focus();q('.alternative').focus();expect(authorEvents===1,'ordinary browser focus still delivers the author event');
      q('.before').focus();const el=q('.alternative'),nativeFocus=el.focus;
      el.focus=()=>{throw Error('injected focus failure');};
      const uncertain=await invoke(alternative);expect(uncertain.tag==='Unknown','exception after issuing browser mutation retains uncertain outcome');el.focus=nativeFocus;
      el.focus();expect(authorEvents===2,'focus suppression is released after a browser exception');q('.before').focus();
      const nativeRects=el.getClientRects;el.getClientRects=()=>{throw Error('injected inspection failure');};
      problem(await invoke(alternative),'io_failure','explicit');el.getClientRects=nativeRects;
      expect(document.activeElement===q('.before'),'inspection failure produces no focus');
      let reject=true; a.instance.view=()=>{if(reject)throw Error('injected view failure');return view();};
      addAction('rejectedFocus',token=>{api.set(token,['count'],api.state('count')+1);return request(token,alternative);});
      await t.dispatch(a,'rejectedFocus',[]);problem(replies.at(-1),'invalid_input');
      expect(document.activeElement===q('.before'),'rejected candidate cannot focus the recovered view');reject=false;
      await t.dispatch(a,'show',[]);status(await invoke(alternative),'focused');
      const other={...a,config:{...a.config},references:null,lifetime:t.lifetime()},foreign=t.referenceRead(other,null,0,null);
      addAction('foreign',token=>request(token,foreign));await t.dispatch(a,'foreign',[]);
      expect(replies.at(-1).tag==='Failed'&&replies.at(-1).value.code==='protocol'&&replies.at(-1).value.retry==='never','foreign actor target is refused before host dispatch');other.lifetime.dispose();
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_service_nested_modals_and_view_owner_retirement() {
    run(&format!(
        "{FOCUS_SETUP}{}",
        r#"
      a.config.references.push({kind:'text_input',key:null});const nested=t.referenceRead(a,null,4,null);
      a.config.state.nested={type:'bool',value:false};a.config.reactivity.view.push('state:nested');
      a.config.template[3].children.push(element('dialog',{class:'nested'},{open:6},[element('input',{class:'nested-entry'},{ref:5})]));
      a.config.descriptors.push(val({elementref:'text_input'}),val('bool'));a.instance.view=()=>[...view(),nested,api.state('nested')];
      a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;t.refresh(a);
      addAction('nestedModal',token=>{api.set(token,['modal'],true);api.set(token,['nested'],true);return request(token,nested);});
      await t.dispatch(a,'nestedModal',[]);status(replies.at(-1),'focused');
      status(await invoke(inner),'blocked_by_modal');expect(document.activeElement===q('.nested-entry'),'outer modal target cannot escape active inner modal');
      let plain;addAction('plain',async token=>{plain=await api.mutate(token,name,{target:nested,prevent_scroll:false});});
      expect(await t.dispatch(a,'plain',[]),'ordinary mutation dispatch accepts local reference input');
      expect(plain.tag==='Ok'&&plain.value==='focused','ordinary mutation returns the same closed service envelope');
      addAction('closeNested',token=>api.set(token,['nested'],false));await t.dispatch(a,'closeNested',[]);
      status(await invoke(inner),'focused');expect(document.activeElement===q('.inner'),'outer modal regains eligibility after inner closes');
      const owner=t.lifetime(a.viewLifetime),cleanup=a.lifetime.cleanup.size;let continued=0;
      addAction('owned',async token=>{await api.settled(token,name,{target:inner,prevent_scroll:true},'mutation');api.current(token);continued++;});
      a.config.actionPolicies.owned.lifetime='view';
      const originalFocus=q('.inner').focus;let effects=0;q('.inner').focus=function(...args){effects++;return originalFocus.apply(this,args);};
      const pending=t.dispatch(a,'owned',[],false,{scope:owner,current:()=>owner.live});owner.dispose();
      expect(await pending===false&&continued===0&&effects===0,'retiring caller view cancels queued effect and author continuation');
      expect(!a.focusPending&&a.lifetime.cleanup.size===cleanup,'view cancellation removes actor focus cleanup hook');
      const actorOwner=t.lifetime(a.viewLifetime),last=t.dispatch(a,'owned',[],false,{scope:actorOwner,current:()=>actorOwner.live});
      a.live=false;a.lifetime.dispose();expect(await last===false&&continued===0&&effects===0,'actor retirement also cancels queued focus and continuation');
      expect(!a.focusPending&&a.lifetime.cleanup.size===0,'actor disposal releases focus ownership');
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_local_codec_is_not_available_to_other_provider_bindings() {
    run(&format!(
        "{FOCUS_SETUP}{}",
        r#"
      q('.before').focus();let effects=0;q('.alternative').addEventListener('focus',()=>effects++);
      const provider=t.program.providers[name],check=async()=>{
        const reply=await invoke(alternative);
        expect(reply.tag==='Failed'&&reply.value.code==='protocol'&&reply.value.retry==='never','nonlocal provider refuses reference before dispatch: '+JSON.stringify(reply));
        expect(effects===0&&document.activeElement===q('.before'),'invalid binding cannot issue focus');
      };
      provider.path='/not-local';await check();provider.path='';
      provider.configuration={selector:'body'};await check();delete provider.configuration;
      for(const adapter of ['preference_write','history_push','unknown']){provider.adapter=adapter;await check();}
      provider.adapter='focus';
      for(const transport of ['json','wire','ndjson']){provider.transport=transport;await check();}
      provider.transport='host';status(await invoke(alternative),'focused');expect(effects===1,'registered local mutation still works');
    "#
    ));
}

fn run_with_css(script: &str, css: &str) {
    run_with_prelude(script, css, "");
}

const RESTORE_SETUP: &str = r#"
 let nearFallback=alternative,outerFallback=null;
 const contents=a.config.template;
 let authoredFocus=0;addAction('focusEffect',()=>authoredFocus++);a.instance.events=[()=>[]];
 alternativePlan.events.focus={action:'focusEffect',evaluator:0,captures:[],reads_payload:false,payload:'null'};
 a.config.template=[element('section',{class:'outer-scope'},{'focus-fallback':6},[element('div',{class:'near-scope'},{'focus-fallback':5},contents)])];
 a.config.descriptors.push(val({option:{elementref:'focusable'}}),val({option:{elementref:'focusable'}}));
 a.instance.view=()=>[...view(),nearFallback,outerFallback];
 a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;t.refresh(a);
"#;

const POPUP_SETUP: &str = r#"
 const popupPlan=element('section',{class:'popup',anchor:'popup-anchor'},{popover:5},[
   element('button',{class:'hidden-choice',hidden:'true'}),element('button',{class:'disabled-choice',disabled:'true'}),element('input',{class:'popup-choice'})]);
 a.config.template.push(element('button',{id:'popup-anchor',class:'popup-anchor'}),popupPlan,element('div',{'data-drag-scope':'true'}));
 a.config.descriptors.push(val('bool'));a.config.state.popup={type:'bool',value:false};a.config.reactivity.view.push('state:popup');
 a.instance.view=()=>[...view(),api.state('popup')];
 let popupAuthored=0;addAction('popupFocusEffect',()=>popupAuthored++);a.instance.events=[()=>[]];
 popupPlan.children[2].events.focus={action:'popupFocusEffect',evaluator:0,captures:[],reads_payload:false,payload:'null'};
 addAction('openPopup',token=>api.set(token,['popup'],true));addAction('closePopup',token=>api.set(token,['popup'],false));
 a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;t.refresh(a);
"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_host_popovers_respect_explicit_requests_modal_and_external_focus() {
    run(&format!(
        "{FOCUS_SETUP}{POPUP_SETUP}{}",
        r#"
      q('.popup-anchor').focus();await t.dispatch(a,'openPopup',[]);
      expect(q('.popup').matches(':popover-open')&&document.activeElement===q('.popup-choice'),'initial popup focus skips hidden and disabled controls');
      expect(popupAuthored===0,'host popup focus does not dispatch author effects');
      await t.dispatch(a,'closePopup',[]);expect(document.activeElement===q('.popup-anchor'),'closing popup restores its owned anchor');
      let popupEffects=0;q('.popup-choice').addEventListener('focus',()=>popupEffects++);
      addAction('openExplicit',token=>{api.set(token,['popup'],true);return request(token,alternative);});
      await t.dispatch(a,'openExplicit',[]);status(replies.at(-1),'focused');
      expect(document.activeElement===q('.alternative')&&popupEffects===0,'explicit request suppresses popup initial focus during the commit');
      q('.popup-choice').focus();const anchor=q('.popup-anchor'),anchorFocus=anchor.focus;let anchorCalls=0;
      anchor.focus=function(...args){anchorCalls++;return anchorFocus.apply(this,args);};
      addAction('closeExplicitMissing',token=>{api.set(token,['popup'],false);return request(token,missing);});
      await t.dispatch(a,'closeExplicitMissing',[]);status(replies.at(-1),'not_mounted');
      expect(anchorCalls===0,'refused explicit request does not redirect through popup restoration');
      const external=document.createElement('button');document.body.append(external);external.focus();await t.dispatch(a,'openPopup',[]);
      expect(document.activeElement===external,'popup initial focus preserves another owner');external.remove();
      await t.dispatch(a,'modal',[]);expect(q('.modal').contains(document.activeElement)&&!q('.popup').matches(':popover-open'),'modal closes outside popup without restoring outside focus');
      expect(!a.root.dataset.referenceDiagnostic,'host focus does not produce a diagnostic');
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_host_popover_offers_are_discarded_after_failed_commit() {
    run(&format!(
        "{FOCUS_SETUP}{POPUP_SETUP}{}",
        r#"
      q('.popup-anchor').focus();let effects=0;
      const focus=HTMLElement.prototype.focus;HTMLElement.prototype.focus=function(...args){if(this.classList.contains('popup-choice'))effects++;return focus.apply(this,args);};
      const observe=ResizeObserver.prototype.observe;let reject=true;
      ResizeObserver.prototype.observe=function(...args){if(reject){reject=false;throw Error('post-popover publication failure');}return observe.apply(this,args);};
      try{await t.dispatch(a,'openPopup',[]);}finally{ResizeObserver.prototype.observe=observe;}
      expect(a.lastRenderSucceeded===false&&effects===0,'failed publication discards popup focus offer without replay during recovery');
      expect(!q('.popup').matches(':popover-open'),'recovery keeps the previous closed popup');
      t.refresh(a);expect(q('.popup').matches(':popover-open')&&document.activeElement===q('.popup-choice')&&effects===1,'next accepted candidate may focus its newly opened popup once');
      HTMLElement.prototype.focus=focus;
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_host_validation_yields_to_explicit_and_respects_modal_containment() {
    run(&format!(
        "{FOCUS_SETUP}{}",
        r#"
      let submitted=0,invalid=0;addAction('submitForm',()=>submitted++);addAction('invalidForm',()=>invalid++);a.instance.events=[()=>[]];
      const form=element('form',{class:'validation-form'},{},[element('input',{class:'required-field',required:'true'}),element('button',{type:'submit'})]);
      form.events.submit={action:'submitForm',evaluator:0,captures:[],reads_payload:false,payload:'null'};
      form.events.invalid={action:'invalidForm',evaluator:0,captures:[],reads_payload:false,payload:'null'};
      a.config.template.push(form);a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;t.refresh(a);
      const submit=()=>q('.validation-form').dispatchEvent(new Event('submit',{bubbles:true,cancelable:true}));
      q('.before').focus();submit();expect(document.activeElement===q('.required-field')&&submitted===0,'owned invalid form focuses its invalid control and does not submit');
      q('.before').focus();let effects=0;q('.required-field').addEventListener('focus',()=>effects++);
      const pending=t.dispatch(a,'request',[alternative]);submit();await pending;status(replies.at(-1),'focused');
      expect(effects===0&&document.activeElement===q('.alternative'),'validation focus yields to pending explicit request');
      await t.dispatch(a,'modal',[]);submit();expect(effects===0&&q('.modal').contains(document.activeElement),'invalid form outside modal cannot escape containment');
      expect(invalid===3&&submitted===0,'priority changes preserve validation summary delivery');
    "#
    ));
}

const DRAG_FOCUS_SETUP: &str = r#"
 const card=()=>element('button',{'data-drag-source':'card',class:'card'});
 const leftCard=card(),rightCard=card();let authoredCardFocus=0;
 addAction('cardFocusEffect',()=>authoredCardFocus++);a.instance.events=[()=>[]];
 for(const plan of [leftCard,rightCard])plan.events.focus={action:'cardFocusEffect',evaluator:0,captures:[],reads_payload:false,payload:'null'};
 const surface=element('div',{'data-drag-scope':'true',class:'drag-surface'},{},[
   element('section',{'data-drop-target':'left',class:'drag-target left'},{},[{kind:'if',slot:5,yes:[leftCard],no:[]}]),
   element('section',{'data-drop-target':'right',class:'drag-target right'},{},[{kind:'if',slot:6,yes:[rightCard],no:[]}])]);
 surface.events.drop={action:'dropCard',evaluator:0,captures:[],reads_payload:false,payload:'null'};
 a.config.template.push(surface);a.config.descriptors.push({kind:'if',yes:[],no:[]},{kind:'if',yes:[],no:[]});
 a.config.state.moved={type:'bool',value:false};a.config.reactivity.view.push('state:moved');
 a.instance.view=()=>[...view(),[!api.state('moved'),[]],[api.state('moved'),[]]];
 let explicit=false,delayed=false;
 addAction('dropCard',async token=>{if(delayed)await request(token,missing);api.set(token,['moved'],true);if(explicit)return request(token,missing);});
 addAction('resetCard',token=>api.set(token,['moved'],false));
 a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;t.refresh(a);
 const until=async(f,m)=>{for(let i=0;i<100;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error(m);};
 const drop=async()=>{const source=q('.left .card');source.focus();authoredCardFocus=0;for(const key of [' ','ArrowRight',' '])source.dispatchEvent(new KeyboardEvent('keydown',{key,bubbles:true,cancelable:true}));await until(()=>api.state('moved')&&!a.actions.dropCard.pending,'drop completes');};
"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_host_drag_restoration_expires_after_explicit_request() {
    run_with_css(
        &format!(
            "{FOCUS_SETUP}{DRAG_FOCUS_SETUP}{}",
            r#"
      await drop();expect(document.activeElement===q('.right .card'),'keyboard drop follows the same card into its new owned attachment');
      expect(authoredCardFocus===0,'drag restoration suppresses author focus effects');
      await t.dispatch(a,'resetCard',[]);explicit=true;let followEffects=0;
      a.root.addEventListener('focusin',e=>{if(e.target.matches('.right .card'))followEffects++;});
      await drop();status(replies.at(-1),'not_mounted');
      expect(followEffects===0&&document.activeElement!==q('.right .card'),'explicit refusal suppresses same-commit drag follow');
      await t.dispatch(a,'resetCard',[]);explicit=false;delayed=true;
      await drop();status(replies.at(-1),'not_mounted');
      expect(followEffects===0&&document.activeElement!==q('.right .card'),'settled explicit refusal retires earlier pending drag restoration');
    "#
        ),
        ".drag-target { min-height: 40px; min-width: 100px; }",
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_restoration_uses_nearest_current_fallback_then_owned_root() {
    run(&format!(
        "{FOCUS_SETUP}{RESTORE_SETUP}{}",
        r#"
      await t.dispatch(a,'show',[]);q('.entry').focus();q('.entry').value='selection';q('.entry').setSelectionRange(2,5);
      t.refresh(a);expect(document.activeElement===q('.entry')&&q('.entry').selectionStart===2&&q('.entry').selectionEnd===5,'retained focus and selection survive commit');
      await t.dispatch(a,'hide',[]);expect(document.activeElement===q('.alternative'),'removed focused child uses nearest declared fallback');
      expect(authoredFocus===0,'automatic restoration suppresses author focus effects');
      expect(!q('.near-scope').hasAttribute('focus-fallback'),'opaque fallback is not serialized as a DOM attribute');
      await t.dispatch(a,'show',[]);q('.entry').focus();nearFallback=missing;outerFallback=alternative;
      await t.dispatch(a,'hide',[]);expect(document.activeElement===q('.alternative'),'unmounted nearest fallback continues to valid ancestor fallback');
      await t.dispatch(a,'show',[]);q('.entry').focus();outerFallback=null;
      await t.dispatch(a,'hide',[]);expect(document.activeElement===a.root&&a.root.tabIndex===-1,'no usable fallback restores actor root');
      await t.dispatch(a,'show',[]);q('.entry').focus();nearFallback=alternative;
      q('.alternative').disabled=true;await t.dispatch(a,'hide',[]);
      expect(document.activeElement===a.root,'disabled fallback cannot receive restoration');q('.alternative').disabled=false;
      const foreign=document.createElement('button');document.body.append(foreign);foreign.focus();t.refresh(a);
      expect(document.activeElement===foreign,'render does not steal focus from outside actor');foreign.remove();
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_restoration_respects_explicit_modal_and_failed_commit_priority() {
    run(&format!(
        "{FOCUS_SETUP}{RESTORE_SETUP}{}",
        r#"
      await t.dispatch(a,'show',[]);q('.entry').focus();let fallbackEffects=0;q('.alternative').addEventListener('focus',()=>fallbackEffects++);
      addAction('hideAndExplicit',token=>{api.set(token,['enabled'],false);return request(token,missing);});
      await t.dispatch(a,'hideAndExplicit',[]);status(replies.at(-1),'not_mounted');
      expect(fallbackEffects===0&&document.activeElement!==q('.alternative'),'explicit refused target does not silently redirect through fallback');
      await t.dispatch(a,'show',[]);q('.entry').focus();await t.dispatch(a,'modal',[]);
      expect(q('.modal').contains(document.activeElement),'new modal focus wins over retained outside focus');
      q('.inner').focus();nearFallback=alternative;t.refresh(a);expect(document.activeElement===q('.inner'),'retained modal focus beats outside fallback');
      q('.inner').style.display='none';t.refresh(a);expect(document.activeElement===q('.modal'),'last restoration fallback stays inside active modal');q('.inner').style.display='';q('.inner').focus();
      addAction('closeModal',token=>api.set(token,['modal'],false));await t.dispatch(a,'closeModal',[]);
      // showModal remembers the old focus target. Preserve its valid native
      // restoration instead of overriding it with the declared fallback.
      expect(document.activeElement===q('.entry'),'native modal return target retains priority');
      let reject=true;const acceptedView=a.instance.view;a.instance.view=()=>{if(reject)throw Error('reject before commit');return acceptedView();};
      let failed=false;try{t.refresh(a);}catch{failed=true;}expect(failed&&document.activeElement===q('.entry'),'rejected preparation has no restoration effect');reject=false;
      q('.entry').focus();const rootFocus=a.root.focus;let rootEffects=0;a.root.focus=function(...args){rootEffects++;return rootFocus.apply(this,args);};
      const el=q('.alternative'),rects=el.getClientRects;el.getClientRects=()=>{throw Error('inspection failure');};
      // A failure during presentation rejects and recovers; restoration must not
      // apply the new candidate fallback or a root fallback from that commit.
      try{await t.dispatch(a,'hide',[]);}finally{el.getClientRects=rects;}
      expect(rootEffects===0&&a.lastRenderSucceeded===false,'failed commit does not issue automatic root repair');
    "#
    ));
}

fn run_with_prelude(script: &str, css: &str, prelude: &str) {
    let mut out = super::uix_fixture::compile("<p>{count}</p>", Profile::Uix1).unwrap();
    out.files.get_mut("app.css").unwrap().push_str(css);
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert_eq!(js.matches(marker).count(), 1);
    *js = js.replacen(marker, "globalThis.referencesTest={actors,program,typed,typedLocal,dispatch,apiFor,setState,setScope,referenceRead,referenceType,referenceMeta,localSnapshot,instanceScope,refresh,lifetime,referencePrepare,referencePublish,referenceRelationship,referenceFocusTicket,referenceFocusDecision};\ntry{\n for(const d of Object.values(program.data))", 1);
    *js = js.replacen(marker, &format!("{prelude}\n{marker}"), 1);
    super::run_browser(out, script);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_restoration_does_not_retarget_replacement_ids_or_detached_scopes() {
    run(&format!(
        "{FOCUS_SETUP}{RESTORE_SETUP}{}",
        r#"
      entryPlan.attrs.id='same-id';contents[1].no=[element('input',{class:'replacement',id:'same-id'},{ref:0})];
      a.config.descriptors[3].no=[val({elementref:'text_input'})];
      a.instance.view=()=>{const values=view();values[3][1]=[entry];return [...values,nearFallback,outerFallback];};
      await t.dispatch(a,'show',[]);const previous=q('.entry');previous.focus();const id=previous.id;
      await t.dispatch(a,'hide',[]);
      expect(q('.replacement').id===id&&!previous.isConnected,'new branch reuses explicit ID with a different node');
      expect(document.activeElement===q('.alternative'),'restoration follows declared fallback instead of reusing an ID');
      await t.dispatch(a,'show',[]);q('.entry').focus();nearFallback=missing;outerFallback=alternative;
      t.referenceMeta(a,missing).retired=true;await t.dispatch(a,'hide',[]);
      expect(document.activeElement===q('.alternative'),'retired nearest fallback continues to live enclosing fallback');
      // Remove the declaring native container, leaving its external same-actor
      // target mounted. Its captured fallback remains useful without owning it.
      const near=a.config.template[0].children[0];near.dynamic['focus-fallback']=5;
      a.config.template[0].children=[{kind:'if',slot:7,yes:[element('div',{class:'removed-scope'},{'focus-fallback':5},[element('input',{class:'removed-entry'})])],no:[]},...contents];
      a.config.descriptors.push({kind:'if',yes:[...a.config.descriptors.slice(0,7)],no:[]});
      let present=true;nearFallback=alternative;
      a.instance.view=()=>{const values=view();values[3][1]=[entry];const base=[...values,nearFallback,outerFallback];return [...base,[present,present?base:[]]];};
      a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;t.refresh(a);
      q('.removed-entry').focus();present=false;t.refresh(a);
      expect(document.activeElement===q('.alternative'),'captured fallback survives removal of its declaring container');
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_focus_restoration_arbitrates_autofocus_and_focus_on_mount() {
    let modal_setup =
        "a.config.template[3].children.push(element('input',{class:'modal-auto',autofocus:''}));";
    run(&format!(
        "{FOCUS_SETUP}{modal_setup}{RESTORE_SETUP}{}",
        r#"
      entryPlan.attrs.autofocus='';q('.before').focus();let entryEffects=0;
      a.root.addEventListener('focusin',e=>{if(e.target.matches('.entry'))entryEffects++;});
      await t.dispatch(a,'show',[]);expect(document.activeElement===q('.entry')&&entryEffects===1,'new autofocus target receives one committed focus');
      expect(!q('.entry').hasAttribute('autofocus'),'managed autofocus cannot race from the browser queue');
      q('.before').focus();t.refresh(a);expect(document.activeElement===q('.before'),'retained autofocus does not repeat on every commit');
      await t.dispatch(a,'hide',[]);q('.before').focus();entryEffects=0;
      addAction('mountAlternative',token=>{api.set(token,['enabled'],true);return request(token,alternative);});
      await t.dispatch(a,'mountAlternative',[]);status(replies.at(-1),'focused');
      expect(document.activeElement===q('.alternative')&&entryEffects===0,'explicit request suppresses competing mount autofocus');
      await t.dispatch(a,'hide',[]);const foreign=document.createElement('button');document.body.append(foreign);foreign.focus();
      await t.dispatch(a,'show',[]);expect(document.activeElement===foreign,'autofocus cannot steal a valid external target');foreign.remove();
      await t.dispatch(a,'hide',[]);delete entryPlan.attrs.autofocus;entryPlan.attrs['focus-on-mount']='true';q('.before').focus();
      await t.dispatch(a,'show',[]);expect(document.activeElement===q('.entry'),'focus-on-mount uses the same committed priority');
      // An active modal excludes an outside mount-focus candidate.
      await t.dispatch(a,'modal',[]);expect(document.activeElement===q('.modal-auto'),'opening a retained closed modal selects its marked initial control');
      q('.inner').focus();t.refresh(a);expect(document.activeElement===q('.inner'),'established modal does not repeat its initial autofocus');
      await t.dispatch(a,'hide',[]);await t.dispatch(a,'show',[]);
      expect(q('.modal').contains(document.activeElement),'modal containment dominates outside mount focus');
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_local_values_preserve_identity_kinds_and_actor_ownership() {
    run(r#"
      const t=referencesTest,a=t.actors.get('main');
      const rejects=(fn,code)=>{let caught;try{fn();}catch(e){caught=e.code;}expect(caught===code,'expected '+code+', got '+caught);};
      a.config.references=[{kind:'text_input',key:null},{kind:'element',key:'text'}];
      const first=t.referenceRead(a,null,0,null),second=t.referenceRead(a,null,1,'private-key');
      expect(first===t.referenceRead(a,null,0,null),'stable reference identity');
      expect(Object.isFrozen(first)&&Object.keys(first).length===0,'opaque immutable local value');
      expect(t.referenceType(first,'focusable')===first&&t.referenceType(first,'element')===first,'closed weakening');
      rejects(()=>t.referenceType(second,'focusable'),'VALUE_REJECTED');
      rejects(()=>t.referenceType({},'element'),'VALUE_REJECTED');
      rejects(()=>t.referenceRead(a,null,0,'unexpected'),'REFERENCE_KEY');
      expect(t.localSnapshot({x:first})!==t.localSnapshot({x:second}),'capture freshness distinguishes opaque identities');
      expect(t.localSnapshot([first])!==t.localSnapshot([{}]),'opaque value distinct from ordinary empty record');
      expect(!t.localSnapshot(second).includes('private-key'),'snapshot does not encode source keys');
      const other={...a,config:{...a.config},references:null,lifetime:t.lifetime()};
      const foreign=t.referenceRead(other,null,0,null);
      rejects(()=>t.typedLocal(a,[foreign],{list:{elementref:'element'}}),'REFERENCE_OWNER');
      expect(t.typedLocal(a,[first],{list:{elementref:'element'}})[0]===first,'same-actor nested values retained');
      a.rendering=true;try{expect(t.referenceRead(a,null,1,'event-key')!==second,'event evaluation may resolve reference outside render preparation');}finally{a.rendering=false;}
      other.lifetime.dispose();rejects(()=>t.referenceMeta(other,foreign),'REFERENCE_RETIRED');
      rejects(()=>t.typedLocal(a,Array.from({length:1000},()=>Array(20).fill(null)),{list:{list:'null'}}),'VALUE_REJECTED');
      const many={};for(let i=0;i<60005;i++)many['k'+i]=null;
      rejects(()=>t.localSnapshot(many),'VALUE_REJECTED');
      let deep=first;for(let i=0;i<32;i++)deep=[deep];
      expect(t.localSnapshot([[deep]]).includes('reference'),'internal capture wrappers do not reduce the admitted source depth');
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_initial_mount_publishes_connected_modal_presentation() {
    run_with_prelude(
        r#"
      const t=referencesTest,a=t.actors.get('main'),reference=t.referenceRead(a,null,0,null),mounted=a.references.mounted.get(t.referenceMeta(a,reference));
      expect(document.documentElement.dataset.ready==='true'&&a.root.isConnected,'initial actor mount succeeds');
      expect(mounted.facts.visible&&mounted.facts.enabled&&mounted.facts.modal?.el.open,'initial snapshot observes connected control and opened modal');
      expect(t.referenceFocusDecision(a,t.referenceFocusTicket(a,reference,true),mounted.facts.modal).kind==='apply','first focus ticket is eligible without a second render');
      expect(a.root.querySelector('label').htmlFor===mounted.facts.node.el.id,'first committed label targets mounted input');
    "#,
        "",
        r#"
      const cfg=program.actors[0],element=(tag,attrs={},dynamic={},children=[])=>({kind:'element',tag,attrs,dynamic,children,events:{},binding:null});
      cfg.references=[{kind:'text_input',key:null}];
      cfg.template=[element('label',{}, {for:0}),element('dialog',{}, {open:1},[element('input',{}, {ref:0})])];
      cfg.descriptors=[{kind:'value',type:{elementref:'text_input'}},{kind:'value',type:'bool'}];
      cfg.code='({probe(){return {};},view(){return [api.reference(null,0,null),true];},actions:{},resources:{},events:[]})';
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_local_codec_checks_actor_at_state_render_and_pure_value_boundaries() {
    run(r#"
      const t=referencesTest,a=t.actors.get('main');
      a.config.references=[{kind:'text_input',key:null}];
      const other={...a,config:{...a.config},references:null,lifetime:t.lifetime()},local=t.referenceRead(a,null,0,null),foreign=t.referenceRead(other,null,0,null);
      const refType={elementref:'focusable'},envelope={record:'RefEnvelope'};
      t.program.records.RefItem={target:{option:refType}};t.program.records.RefEnvelope={items:{list:{record:'RefItem'}},label:'text'};t.program.records.RefEmpty={};
      const wrap=target=>({items:[{target}],label:'local'}),rejects=(fn,code)=>{let caught;try{fn();}catch(e){caught=e.code;}expect(caught===code,'expected '+code+', got '+caught);};
      expect(t.typedLocal(a,wrap(local),envelope).items[0].target===local,'nested local codec preserves opaque identity and weakening');
      rejects(()=>t.typedLocal(a,wrap(foreign),envelope),'REFERENCE_OWNER');
      rejects(()=>t.typed(wrap(local),envelope),'REFERENCE_LOCAL_ONLY');
      rejects(()=>t.typedLocal(a,local,{record:'RefEmpty'}),'REFERENCE_LOCAL_ONLY');
      rejects(()=>t.typed(local,{option:{record:'RefEmpty'}}),'REFERENCE_LOCAL_ONLY');
      rejects(()=>t.typedLocal(a,{},refType),'VALUE_REJECTED');
      const api=t.apiFor(a);expect(api.pure('take',[[local],1],{list:refType})[0]===local,'pure collection result retains local reference');
      rejects(()=>api.pure('chunk',[[foreign],1],{list:{list:refType}}),'REFERENCE_OWNER');
      a.config.state.holder={type:envelope,value:{items:[],label:''}};
      t.setState(a,['holder'],wrap(local));const saved=a.config.state.holder.value,version=a.versions.get('state:holder');
      rejects(()=>t.setState(a,['holder'],wrap(foreign)),'REFERENCE_OWNER');
      expect(a.config.state.holder.value===saved&&a.versions.get('state:holder')===version,'foreign state write changes neither value nor version');
      const path='/reference-test-cell',cell={id:101,path,state:{holder:{type:envelope,value:{items:[],label:''}}}};a.instances.set(path,cell);
      t.setScope(a,path,['holder'],wrap(local));const scoped=cell.state.holder.value;
      rejects(()=>t.setScope(a,path,['holder'],wrap(foreign)),'REFERENCE_OWNER');expect(cell.state.holder.value===scoped,'component state checks same actor ownership');
      a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;
      a.config.template=[{kind:'element',tag:'p',attrs:{class:'owned-view'},dynamic:{},children:[],events:{},binding:null}];
      a.config.descriptors=[{kind:'value',type:envelope}];let target=local;a.instance={view:()=>[wrap(target)]};t.refresh(a);
      const node=a.root.firstElementChild,accepted=a.accepted;target=foreign;
      rejects(()=>t.refresh(a),'REFERENCE_OWNER');expect(a.root.firstElementChild===node&&a.accepted===accepted,'foreign capture rejects before DOM mutation even without an attachment');
      // Retirement affects attachment operations, but retaining an old same-actor
      // value is legal so a future service can return its stale-target outcome.
      t.referenceMeta(a,local).retired=true;
      expect(t.typedLocal(a,wrap(local),envelope).items[0].target===local,'retired same-actor handle remains representable locally');
      rejects(()=>t.referenceMeta(a,local),'REFERENCE_RETIRED');other.lifetime.dispose();
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_action_and_output_ports_reject_foreign_handles_before_queueing() {
    run(r#"
      const t=referencesTest,a=t.actors.get('main');a.config.references=[{kind:'element',key:null}];
      const other={...a,config:{...a.config},references:null,lifetime:t.lifetime()},local=t.referenceRead(a,null,0,null),foreign=t.referenceRead(other,null,0,null);
      const type={list:{option:{elementref:'element'}}},received=[];let captured=local;
      const api=t.apiFor(a),functions={receive:(_token,value)=>received.push(value),send:(token,value)=>api.emit(token,0,value,[value]),wrong_capture:(token,value)=>api.emit(token,0,value,[[captured]]),omit:token=>api.emit(token,0,[captured],[])};
      a.instance={...a.instance,actions:{...a.instance.actions,...functions}};
      for(const name of Object.keys(functions)){
        a.config.actions[name]=name==='omit'?[]:[{name:'value',ty:type}];a.config.actionPolicies[name]={concurrency:'queue',lifetime:'actor',scope:null};
        a.actions[name]={pending:false,error:null,active:new Set(),queue:[],generation:0};
      }
      a.config.outputs={...a.config.outputs,send:{0:{target:'receive',type}},wrong_capture:{0:{target:'receive',type}},omit:{0:{target:null,type}}};
      let code;try{t.dispatch(a,'receive',[[foreign]]);}catch(e){code=e.code;}
      expect(code==='REFERENCE_OWNER'&&received.length===0&&a.actions.receive.generation===0,'foreign argument rejected before action execution');
      expect(await t.dispatch(a,'send',[[local]])===true,'same-actor output accepted');await Promise.resolve();
      expect(received.length===1&&received[0][0]===local,'queued output preserves reference identity');
      captured=foreign;expect(await t.dispatch(a,'wrong_capture',[[local]])===false,'foreign listener capture rejects emission');await Promise.resolve();
      expect(a.actions.wrong_capture.failure.code==='REFERENCE_OWNER'&&received.length===1&&(a.pendingOutputs||0)===0,'rejected capture queues no partial output');
      expect(await t.dispatch(a,'omit',[])===false&&a.actions.omit.failure.code==='REFERENCE_OWNER','omitted listener still checks payload ownership');
      captured=local;expect(await t.dispatch(a,'omit',[])===true,'same-actor omitted payload is consumed');await Promise.resolve();expect((a.pendingOutputs||0)===0,'omitted listener releases output accounting');
      other.lifetime.dispose();
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_wire_rejection_has_nonretryable_outcome_without_dispatch() {
    run(r#"
      const t=referencesTest,a=t.actors.get('main');a.config.references=[{kind:'element',key:null}];
      const local=t.referenceRead(a,null,0,null),api=t.apiFor(a);t.program.records.RefEmpty={};
      const name='reference_wire_probe';a.config.uses.push(name);t.program.policy.actors.main.uses.push(name);
      t.program.policy.operations[name]={kind:'mutation',input:{record:'RefEmpty'},output:'null',binding:name};
      t.program.providers[name]={transport:'json',path:'/must-not-dispatch'};
      a.config.actions.probe=[];a.config.actionPolicies.probe={concurrency:'drop',lifetime:'actor',scope:null};a.actions.probe={pending:false,error:null,active:new Set(),queue:[],generation:0};
      let outcome,requests=0;globalThis.fetch=()=>{requests++;throw Error('unexpected IO');};
      a.instance={...a.instance,actions:{...a.instance.actions,probe:async token=>{outcome=await api.settled(token,name,local,'mutation');}}};
      expect(await t.dispatch(a,'probe',[])===true,'settled refusal returns to caller');
      expect(outcome.tag==='Failed'&&outcome.value.code==='protocol'&&outcome.value.retry==='never','local-only wire refusal has closed nonretryable classification');
      expect(requests===0,'branded handle cannot be serialized as empty record or sent');
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_allocations_follow_render_commit_and_rejection() {
    run(r#"
      const t=referencesTest,a=t.actors.get('main'),original=a.instance;
      a.config.references=[{kind:'element',key:'text'}];
      let key='accepted',reject=false,seen;
      a.instance={...original,view(){seen=t.referenceRead(a,null,0,key);if(reject)throw Object.assign(Error('test'),{code:'TEST_REJECT'});return original.view();}};
      t.refresh(a);const accepted=seen,initialCount=a.references.count,initialBytes=a.references.keyBytes;
      key='rejected';reject=true;let code;try{t.refresh(a);}catch(e){code=e.code;}
      const abandoned=seen;
      expect(code==='TEST_REJECT'&&a.references.count===initialCount&&a.references.keyBytes===initialBytes,'failed preparation publishes no allocation/accounting');
      expect(t.referenceRead(a,null,0,'accepted')===accepted,'prior committed identity survives rejection');
      let retired;try{t.referenceMeta(a,abandoned);}catch(e){retired=e.code;}
      expect(retired==='REFERENCE_RETIRED','aborted handles cannot be used');
      reject=false;t.refresh(a);
      expect(seen!==abandoned&&t.localSnapshot(seen)!==t.localSnapshot(abandoned),'aborted identity never reused');
      expect(a.references.count===initialCount+1,'retry commits exactly one new slot');
      t.refresh(a);expect(a.references.count===initialCount+1,'repeat refresh does not double-account');
      expect(a.preparation===null&&a.nextInstances===null&&!a.rendering,'render phase restored');
      a.instance=original;
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_component_cells_survive_reorder_and_retire_on_unmount() {
    run(r#"
      const t=referencesTest,a=t.actors.get('main'),original=a.instance;
      a.config.scopeFields[700]={};a.config.scopeReferences={700:{0:{kind:'text_input',key:null}}};
      let keys=['A','B'],refs;
      a.instance={...original,view(){refs=new Map();for(const key of keys){t.instanceScope(a,700,key);refs.set(key,t.referenceRead(a,key,0,null));}return original.view();}};
      t.refresh(a);const firstA=refs.get('A'),firstB=refs.get('B');
      keys=['B','A'];t.refresh(a);
      expect(refs.get('A')===firstA&&refs.get('B')===firstB,'keyed reorder retains cell identity');
      keys=['B'];t.refresh(a);let retired;try{t.referenceMeta(a,firstA);}catch(e){retired=e.code;}
      expect(retired==='REFERENCE_RETIRED'&&a.references.count===1,'unmounted component releases owned slots');
      expect(t.typedLocal(a,firstA,{elementref:'element'})===firstA,'stale same-actor values remain representable for explicit stale-owner outcomes');
      keys=['A','B'];t.refresh(a);
      expect(refs.get('A')!==firstA&&refs.get('B')===firstB,'remount gets a new identity, retained sibling stays stable');
      for(let i=0;i<20;i++){keys=['B'];t.refresh(a);keys=['A','B'];t.refresh(a);}
      expect(a.references.count===2&&a.references.scopes.size===3,'repeated retirement does not retain tombstones');
      a.instance=original;
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_failed_dom_commit_recovers_without_publishing_allocations() {
    run(r#"
      const t=referencesTest,a=t.actors.get('main'),original=a.instance;
      a.config.references=[{kind:'element',key:'text'}];
      let key='accepted',increment=false,seen;
      a.instance={...original,view(){seen=t.referenceRead(a,null,0,key);return original.view().map(v=>increment?v+1:v);}};
      t.refresh(a);const accepted=seen,oldText=a.root.textContent,oldInstances=a.instances;
      const node=a.root.querySelector('p').firstChild;
      Object.defineProperty(node,'data',{get(){return oldText;},set(){throw Object.assign(Error('commit'),{code:'TEST_COMMIT'});}});
      key='abandoned';increment=true;let code;try{t.refresh(a);}catch(e){code=e.code;}
      expect(code==='TEST_COMMIT','injected failure occurs during retained DOM commit');
      expect(a.root.textContent===oldText&&a.instances===oldInstances,'last accepted view and instance map recovered');
      expect(!a.root.dataset.recoveryError&&a.references.count===1,'recovery succeeds without publishing new slots');
      let retired;try{t.referenceMeta(a,seen);}catch(e){retired=e.code;}
      expect(retired==='REFERENCE_RETIRED','failed commit retires provisional handle');
      expect(t.referenceRead(a,null,0,'accepted')===accepted,'existing handle survives recovery');
      t.refresh(a);expect(a.root.textContent!==oldText&&a.references.count===2,'subsequent successful commit publishes new slot');
      a.instance=original;
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_counter_and_retained_key_budgets_fail_before_allocation() {
    run(r#"
      const t=referencesTest,a=t.actors.get('main');
      a.config.references=[{kind:'element',key:'text'}];
      const first=t.referenceRead(a,null,0,'first'),s=a.references;
      const rejects=(fn,code)=>{let caught;try{fn();}catch(e){caught=e.code;}expect(caught===code,'expected '+code+', got '+caught);};
      const bytes=s.keyBytes,ordinal=s.nextSlot;s.keyBytes=2097152;
      rejects(()=>t.referenceRead(a,null,0,'new'),'REFERENCE_LIMIT');
      expect(s.count===1&&s.nextSlot===ordinal,'byte budget checked before allocating identity');s.keyBytes=bytes;
      s.nextSlot=18446744073709551615n;
      rejects(()=>t.referenceRead(a,null,0,'new'),'REFERENCE_LIMIT');
      expect(s.count===1&&s.keyBytes===bytes,'counter exhaustion leaves accounting intact');
      expect(t.referenceRead(a,null,0,'first')===first,'existing identities remain available at capacity');
      s.nextSlot=ordinal;s.count=50000;
      rejects(()=>t.referenceRead(a,null,0,'new'),'REFERENCE_LIMIT');
      expect(s.nextSlot===ordinal&&s.keyBytes===bytes,'slot budget checked before allocation');s.count=1;
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_dom_relationships_use_complete_candidate_and_remove_stale_targets() {
    run(&format!(
        "{DOM_SETUP}{}",
        r#"
      const field=q('.entry'),list=q('.choices'),choice=q('.choice');
      expect(q('.caption').htmlFor===field.id&&field.id.startsWith('uix-ref-'),'label resolves later target');
      expect(field.getAttribute('aria-controls')===list.id&&field.getAttribute('aria-activedescendant')===choice.id,'controlled descendant resolves through popup');
      expect(!a.root.innerHTML.includes('private-customer-key')&&!field.hasAttribute('ref'),'opaque ids never stringify private key or handle');
      const fieldTicket=t.referenceFocusTicket(a,entry,true),initialGeneration=a.references.nextGeneration;
      hidden=true;t.refresh(a);
      expect(q('.entry')===field&&q('.choices')===list&&list.hidden,'retained candidate applies hidden state');
      expect(field.getAttribute('aria-controls')===list.id&&!field.hasAttribute('aria-activedescendant'),'hidden mounted popup allowed, hidden active descendant omitted');
      expect(a.root.dataset.referenceDiagnostic==='invalid_active_descendant','invalid descendant produces local diagnostic');
      expect(a.references.nextGeneration===initialGeneration&&t.referenceFocusDecision(a,fieldTicket,null).kind==='apply','retained nodes preserve generations');
      hidden=false;t.refresh(a);expect(field.getAttribute('aria-activedescendant')===choice.id&&!a.root.dataset.referenceDiagnostic,'visibility restores valid relationship');
      const before=a.root.innerHTML;duplicate=true;let code;try{t.refresh(a);}catch(e){code=e.code;}
      expect(code==='REFERENCE_DUPLICATE_ATTACHMENT'&&a.root.innerHTML===before,'duplicate candidate rejected before retained DOM mutation');
      duplicate=false;present=false;t.refresh(a);
      expect(!field.hasAttribute('aria-controls')&&!field.hasAttribute('aria-activedescendant')&&!q('.choices'),'detached targets omitted');
      expect(a.references.mounted.size===1,'removed branch leaves no live registry attachment');
      present=true;t.refresh(a);
      expect(q('.choices')!==list&&a.references.nextGeneration>initialGeneration,'remount changes target generation');
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_static_ids_coexist_with_typed_relationships_and_recovery() {
    let setup = DOM_SETUP
        .replace("{class:'entry',role:", "{id:'entry',class:'entry',role:")
        .replace(
            "{class:'choices',role:",
            "{id:'choices',class:'choices',role:",
        )
        .replace("{class:'choice',role:", "{id:'choice',class:'choice',role:")
        .replace(
            "a.config.template=[",
            "a.config.template=[element('label',{class:'legacy',for:'entry'}),",
        );
    run(&format!(
        "{setup}{}",
        r#"
      const field=q('.entry'),list=q('.choices'),choice=q('.choice'),fieldId=field.id,listId=list.id;
      expect(fieldId==='lab-4-main-entry','explicit ID keeps ordinary instance qualification');
      expect(q('.caption').htmlFor===fieldId&&q('.legacy').htmlFor===fieldId,'typed and static labels share one DOM target');
      expect(field.labels.length===2,'browser recognizes both labels');
      expect(field.getAttribute('aria-controls')===listId&&field.getAttribute('aria-activedescendant')===choice.id,'typed relationships use explicit DOM IDs');
      expect(a.references.mounted.get(t.referenceMeta(a,entry)).id!==fieldId,'opaque registry identity stays separate from static presentation');
      const outsider=document.createElement('div');outsider.id=fieldId;document.body.append(outsider);
      const before=a.root.innerHTML,registry=a.references.mounted;let code;try{t.refresh(a);}catch(e){code=e.code;}finally{outsider.remove();}
      expect(code==='REFERENCE_ID_COLLISION'&&a.root.innerHTML===before&&a.references.mounted===registry,'external ID collision rejects before DOM or registry publication');
      present=false;t.refresh(a);
      expect(field.id===fieldId&&q('.legacy').htmlFor===fieldId&&!field.hasAttribute('aria-controls'),'other attachments retain static IDs when popup detaches');
      expect(list.id===listId,'detaching reference never strips explicit static ID');
      present=true;t.refresh(a);expect(q('.choices').id===listId&&q('.choices')!==list,'remount retains static presentation with new attachment');
      const ticket=t.referenceFocusTicket(a,entry,true),set=field.setAttribute.bind(field);let reject=true;
      field.setAttribute=(name,value)=>{if(reject&&name==='aria-controls'){reject=false;throw Object.assign(Error('commit'),{code:'TEST_STATIC_ID_COMMIT'});}return set(name,value);};
      hidden=true;code=null;try{t.refresh(a);}catch(e){code=e.code;}
      expect(code==='TEST_STATIC_ID_COMMIT'&&!a.root.dataset.recoveryError,'static-ID reference recovery succeeds');
      expect(q('.entry')!==field&&q('.entry').id===fieldId&&q('.entry').labels.length===2,'recovered native target retains both label relationships');
      expect(t.referenceFocusDecision(a,ticket,null).kind==='not_mounted','same static ID cannot revive focus ticket after replacement');
      expect(!a.root.innerHTML.includes('private-customer-key'),'static presentation never exposes registry keys');
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_relationships_observe_committed_css_and_current_native_state() {
    let setup = DOM_SETUP
        .replace("{ref:0,hidden:2}", "{ref:0,hidden:2,class:3}")
        .replace("val('bool')],no:[]", "val('bool'),val('text')],no:[]")
        .replace(
            "let hidden=false",
            "let presentation='choices';let hidden=false",
        )
        .replace(
            "[popup,option,hidden]",
            "[popup,option,hidden,presentation]",
        );
    run_with_css(
        &format!(
            "{setup}{}",
            r#"
      const field=q('.entry'),list=q('.choices'),choice=q('.choice'),ticket=t.referenceFocusTicket(a,entry,true);
      const active=()=>field.getAttribute('aria-activedescendant');
      presentation='choices cssgone';t.refresh(a);
      expect(!active()&&field.getAttribute('aria-controls')===list.id,'CSS-hidden popup keeps controls but clears active descendant');
      expect(a.root.dataset.referenceDiagnostic==='invalid_active_descendant','CSS failure produces same relationship diagnostic');
      presentation='choices';t.refresh(a);expect(active()===choice.id,'visible candidate restores relationship in same commit');
      presentation='choices cssinvisible';t.refresh(a);expect(!active(),'inherited visibility hidden clears active descendant');
      presentation='choices cssinvisible override';t.refresh(a);expect(active()===choice.id,'descendant CSS visibility override is honored');
      presentation='choices cssskipped';t.refresh(a);expect(!active(),'skipped content cannot be active descendant');
      presentation='choices csscontents';t.refresh(a);expect(active()===choice.id,'display contents preserves a visible semantic target without its own box');
      presentation='choices';a.root.classList.add('reference-outer-hidden');t.refresh(a);
      expect(!active()&&t.referenceFocusDecision(a,ticket,null).kind==='not_focusable','outer host CSS visibility affects committed facts');
      a.root.classList.remove('reference-outer-hidden');t.refresh(a);expect(active()===choice.id,'outer host visibility restores committed facts');
      field.classList.add('cssgone');t.refresh(a);expect(t.referenceFocusDecision(a,ticket,null).kind==='not_focusable','focus fact observes CSS-hidden input');
      field.classList.remove('cssgone');field.disabled=true;t.refresh(a);expect(t.referenceFocusDecision(a,ticket,null).kind==='not_focusable','actual native disabled state is checked');
      field.disabled=false;a.root.inert=true;t.refresh(a);expect(t.referenceFocusDecision(a,ticket,null).kind==='not_focusable'&&!active(),'outer inert owner prevents focus and active-descendant exposure');
      a.root.inert=false;t.refresh(a);expect(t.referenceFocusDecision(a,ticket,null).kind==='apply','retained generation becomes focusable again');
    "#
        ),
        r#"
        .choices.cssgone { display:none; }
        .choices.cssinvisible { visibility:hidden; }
        .choices.cssinvisible.override .choice { visibility:visible; }
        .choices.cssskipped { content-visibility:hidden; }
        .choices.csscontents .choice { display:contents; }
        .reference-outer-hidden { display:none; }
        .entry.cssgone { display:none; }
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_presentation_uses_opened_inner_modal_and_recovers_read_failures() {
    run(r#"
      const t=referencesTest,a=t.actors.get('main');
      a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;
      const element=(tag,attrs={},dynamic={},children=[])=>({kind:'element',tag,attrs,dynamic,children,events:{},binding:null});
      a.config.references=Array.from({length:3},()=>({kind:'text_input',key:null}));
      const refs=[0,1,2].map(i=>t.referenceRead(a,null,i,null));
      a.config.template=[element('input',{class:'outside'},{ref:0}),element('dialog',{class:'outer'},{open:3},[
        element('input',{class:'outer-field'},{ref:1}),element('dialog',{class:'inner'},{open:4},[element('input',{class:'inner-field'},{ref:2})])])];
      const val=type=>({kind:'value',type});a.config.descriptors=[...refs.map(()=>val({elementref:'text_input'})),val('bool'),val('bool')];
      let outerOpen=true,innerOpen=true;a.instance={view:()=>[...refs,outerOpen,innerOpen]};t.refresh(a);
      const mounted=i=>a.references.mounted.get(t.referenceMeta(a,refs[i])),decide=(i,modal)=>t.referenceFocusDecision(a,t.referenceFocusTicket(a,refs[i],true),modal).kind;
      let inner=mounted(2).facts.modal,outer=mounted(1).facts.modal;
      expect(inner?.el.className==='inner'&&outer?.el.className==='outer'&&inner!==outer,'committed facts use innermost native modal');
      expect(inner.el.open&&outer.el.open&&decide(2,inner)==='apply','visibility sampled after showModal, not while still detached or closed');
      expect(decide(1,inner)==='blocked_by_modal'&&decide(0,inner)==='blocked_by_modal','inner modal blocks both outer-modal and outside focus');
      innerOpen=false;t.refresh(a);expect(decide(1,outer)==='apply'&&decide(2,outer)==='not_focusable','closing inner dialog restores outer modal eligibility');
      outerOpen=false;innerOpen=true;t.refresh(a);expect(!a.root.querySelector('.inner').open&&decide(2,null)==='not_focusable','desired inner dialog cannot escape closed outer owner');
      outerOpen=true;t.refresh(a);
      const old=mounted(2).facts.node,ticket=t.referenceFocusTicket(a,refs[2],true);let fail=true;
      const rectangles=old.el.getClientRects.bind(old.el);old.el.getClientRects=()=>{if(fail){fail=false;throw Object.assign(Error('presentation'),{code:'TEST_PRESENTATION_READ'});}return rectangles();};
      let code;try{t.refresh(a);}catch(e){code=e.code;}
      expect(code==='TEST_PRESENTATION_READ'&&!a.root.dataset.recoveryError,'failed post-commit browser read recovers accepted tree');
      inner=mounted(2).facts.modal;
      expect(mounted(2).facts.node!==old&&inner.el.open&&decide(2,inner)==='apply','recovery publishes facts from reopened replacement modal');
      expect(t.referenceFocusDecision(a,ticket,inner).kind==='not_mounted','browser read failure cannot preserve old attachment ticket');
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_dom_recovery_rebuilds_registry_and_invalidates_focus_tickets() {
    run(&format!(
        "{DOM_SETUP}{}",
        r#"
      const old=q('.entry'),ticket=t.referenceFocusTicket(a,entry,true),oldId=old.id;
      const set=old.setAttribute.bind(old);let reject=true;
      old.setAttribute=(name,value)=>{if(reject&&name==='aria-controls'){reject=false;throw Object.assign(Error('commit'),{code:'TEST_RELATIONSHIP_COMMIT'});}return set(name,value);};
      hidden=true;let code;try{t.refresh(a);}catch(e){code=e.code;}
      expect(code==='TEST_RELATIONSHIP_COMMIT'&&!a.root.dataset.recoveryError,'relationship patch failure recovers');
      const replacement=q('.entry');
      expect(replacement!==old&&replacement.id===oldId&&!q('.choices').hidden,'recovery rebuilds last accepted values and ordinal id');
      expect(t.referenceFocusDecision(a,ticket,null).kind==='not_mounted','old ticket cannot focus recovery replacement');
      expect(t.referenceFocusDecision(a,t.referenceFocusTicket(a,entry,true),null).node.el===replacement,'registry points only to recovered node');
      t.refresh(a);expect(q('.choices').hidden,'next render succeeds after recovery');
    "#
    ));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_registry_focus_trace_matches_rust_model() {
    use std::collections::BTreeSet;
    use wodget::render::references::{Alias, Attachment, FocusDecision, Kind, NodeId, Registry};
    let mut registry = Registry::new(1);
    let input = registry.declare(0, Kind::TextInput, None).unwrap();
    let proxy = registry.declare(0, Kind::Focusable, None).unwrap();
    let mid = registry.declare(0, Kind::Focusable, None).unwrap();
    let alternate = registry.declare(0, Kind::Focusable, None).unwrap();
    let mut attachment = Attachment {
        reference: input,
        node: NodeId(1),
        kinds: BTreeSet::from([Kind::TextInput]),
        visible: true,
        enabled: true,
        composite: None,
        modal: None,
    };
    let mut aliases = [
        Alias {
            consumer: proxy,
            exported: mid,
        },
        Alias {
            consumer: mid,
            exported: input,
        },
    ];
    let missing = registry.focus_ticket(proxy, true).unwrap();
    let mut trace = vec![];
    let decision = |d| match d {
        FocusDecision::Apply { .. } => "apply",
        FocusDecision::NotMounted => "not_mounted",
        FocusDecision::NotFocusable => "not_focusable",
        FocusDecision::BlockedByModal => "blocked_by_modal",
    };
    let candidate = registry
        .prepare(&[attachment.clone()], &aliases, &BTreeSet::new())
        .unwrap();
    registry.commit(candidate).unwrap();
    trace.push(decision(registry.focus(missing, None).unwrap()));
    let ticket = registry.focus_ticket(proxy, true).unwrap();
    trace.push(decision(registry.focus(ticket, None).unwrap()));
    aliases[0].exported = alternate;
    aliases[1].consumer = alternate;
    let candidate = registry
        .prepare(&[attachment.clone()], &aliases, &BTreeSet::new())
        .unwrap();
    registry.commit(candidate).unwrap();
    trace.push(decision(registry.focus(ticket, None).unwrap()));
    let ticket = registry.focus_ticket(proxy, true).unwrap();
    attachment.visible = false;
    let candidate = registry
        .prepare(&[attachment.clone()], &aliases, &BTreeSet::new())
        .unwrap();
    registry.commit(candidate).unwrap();
    trace.push(decision(registry.focus(ticket, None).unwrap()));
    attachment.visible = true;
    attachment.modal = Some(NodeId(7));
    let candidate = registry
        .prepare(&[attachment], &aliases, &BTreeSet::new())
        .unwrap();
    registry.commit(candidate).unwrap();
    trace.push(decision(registry.focus(ticket, Some(NodeId(8))).unwrap()));
    trace.push(decision(registry.focus(ticket, Some(NodeId(7))).unwrap()));
    let script = r#"
      const t=referencesTest,base=t.actors.get('main'),a={...base,config:{...base.config,references:[{kind:'text_input',key:null},{kind:'focusable',key:null},{kind:'focusable',key:null},{kind:'focusable',key:null}]},references:null,lifetime:t.lifetime(),preparation:null};
      const [input,proxy,mid,alternate]=[0,1,2,3].map(i=>t.referenceRead(a,null,i,null));
      const missing=t.referenceFocusTicket(a,proxy,true),trace=[];
      let attachment={reference:input,node:1,kinds:['text_input'],visible:true,enabled:true,composite:null,modal:null},aliases=[{consumer:proxy,exported:mid},{consumer:mid,exported:input}];
      const commit=()=>t.referencePublish(a,t.referencePrepare(a,[attachment],aliases,new Set()));
      commit();trace.push(t.referenceFocusDecision(a,missing,null).kind);
      let ticket=t.referenceFocusTicket(a,proxy,true);trace.push(t.referenceFocusDecision(a,ticket,null).kind);
      aliases=[{consumer:proxy,exported:alternate},{consumer:alternate,exported:input}];commit();trace.push(t.referenceFocusDecision(a,ticket,null).kind);
      ticket=t.referenceFocusTicket(a,proxy,true);attachment.visible=false;commit();trace.push(t.referenceFocusDecision(a,ticket,null).kind);
      attachment.visible=true;attachment.modal=7;commit();trace.push(t.referenceFocusDecision(a,ticket,8).kind);trace.push(t.referenceFocusDecision(a,ticket,7).kind);
      expect(JSON.stringify(trace)===JSON.stringify(EXPECTED),'generated focus decisions match Rust reference model: '+JSON.stringify(trace));
      a.lifetime.dispose();
    "#.replace("EXPECTED", &serde_json::to_string(&trace).unwrap());
    run(&script);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_registry_rejects_invalid_candidates_without_partial_publication() {
    run(r#"
      const t=referencesTest,base=t.actors.get('main'),a={...base,config:{...base.config,references:[{kind:'element',key:'number'},{kind:'focusable',key:null}]},references:null,lifetime:t.lifetime(),preparation:null};
      const refs=Array.from({length:1001},(_,i)=>t.referenceRead(a,null,0,i));
      const fact=(ref,node)=>({reference:ref,node,kinds:['element'],visible:true,enabled:true,composite:null,modal:null});
      const facts=refs.map((ref,i)=>fact(ref,i)),rejects=(fn,code)=>{let caught;try{fn();}catch(e){caught=e.code;}expect(caught===code,'expected '+code+', got '+caught);};
      rejects(()=>t.referencePrepare(a,facts,[],new Set()),'REFERENCE_LIMIT');
      expect(a.references.mounted.size===0&&a.references.nextGeneration===0n,'overfull collection publishes no prefix');
      const initial=t.referencePrepare(a,facts.slice(0,1000),[],new Set());t.referencePublish(a,initial);
      const before=a.references.mounted,generation=a.references.nextGeneration,first=t.referenceMeta(a,refs[0]);
      rejects(()=>t.referencePrepare(a,[facts[0],facts[0]],[],new Set()),'REFERENCE_DUPLICATE_ATTACHMENT');
      rejects(()=>t.referencePrepare(a,[facts[0],fact(refs[1],0)],[],new Set()),'REFERENCE_DUPLICATE_ATTACHMENT');
      rejects(()=>t.referencePrepare(a,[facts[0]],[],new Set([before.get(first).id])),'REFERENCE_ID_COLLISION');
      rejects(()=>t.referencePrepare(a,[],[{consumer:refs[0],exported:refs[1]},{consumer:refs[1],exported:refs[0]}],new Set()),'REFERENCE_ALIAS_CYCLE');
      rejects(()=>t.referencePrepare(a,[],[{consumer:refs[0],exported:refs[1]},{consumer:refs[0],exported:refs[2]}],new Set()),'REFERENCE_DUPLICATE_ALIAS');
      rejects(()=>t.referencePrepare(a,[facts[0]],[{consumer:refs[0],exported:refs[1]}],new Set()),'REFERENCE_DUPLICATE_ATTACHMENT');
      rejects(()=>t.referencePrepare(a,[facts[0]],refs.slice(1).map(ref=>({consumer:ref,exported:refs[0]})),new Set()),'REFERENCE_LIMIT');
      const focus=t.referenceRead(a,null,1,null);
      rejects(()=>t.referencePrepare(a,[fact(focus,4)],[],new Set()),'REFERENCE_KIND');
      rejects(()=>t.referencePrepare(a,[],[{consumer:focus,exported:refs[0]}],new Set()),'REFERENCE_KIND');
      expect(a.references.mounted===before&&a.references.nextGeneration===generation,'all rejected candidates preserve registry');
      const candidate=t.referencePrepare(a,[facts[0]],[],new Set());
      const rel=t.referenceRelationship(a,candidate,77,'aria-labelledby',Array(1000).fill(refs[0]));
      expect(rel.ids.length===1,'relationship list limit counts distinct identities');
      rejects(()=>t.referenceRelationship(a,candidate,77,'aria-labelledby',refs.slice(0,33)),'REFERENCE_LIMIT');
      rejects(()=>t.referenceRelationship(a,candidate,77,'for',[refs[0]]),'REFERENCE_KIND');
      t.referenceRead(a,null,0,2000);
      rejects(()=>t.referencePublish(a,candidate),'REFERENCE_STALE_CANDIDATE');
      expect(a.references.mounted===before,'declaration invalidates prepared snapshot');
      a.references.nextGeneration=18446744073709551615n;
      rejects(()=>t.referencePrepare(a,[fact(refs[0],2000)],[],new Set()),'REFERENCE_LIMIT');
      expect(a.references.mounted===before,'generation exhaustion preserves committed registry');
      a.lifetime.dispose();rejects(()=>t.referencePrepare(a,[],[],new Set()),'REFERENCE_RETIRED');
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_registry_long_alias_chains_and_missing_active_targets_are_bounded() {
    run(r#"
      const t=referencesTest,base=t.actors.get('main'),a={...base,config:{...base.config,references:[{kind:'focusable',key:'number'},{kind:'option',key:null}]},references:null,lifetime:t.lifetime(),preparation:null};
      // Use separate component-like declaration scopes for the long chain so its
      // size does not violate one keyed collection's 1000 live attachment limit.
      a.config.references=Array.from({length:2000},()=>({kind:'focusable',key:null}));a.config.references.push({kind:'option',key:null});
      const refs=Array.from({length:2000},(_,i)=>t.referenceRead(a,null,i,null));
      const missing=t.referenceRead(a,null,2000,null),aliases=refs.slice(0,-1).map((ref,i)=>({consumer:ref,exported:refs[i+1]}));
      const attachment={reference:refs[1999],node:1,kinds:['focusable'],visible:true,enabled:true,composite:null,modal:null};
      const candidate=t.referencePrepare(a,[attachment],aliases,new Set());
      const rel=t.referenceRelationship(a,candidate,17,'aria-activedescendant',[missing]);
      expect(rel.ids.length===0&&rel.invalidActiveDescendant,'missing active target clears with diagnostic');
      t.referencePublish(a,candidate);
      const ticket=t.referenceFocusTicket(a,refs[0],true);
      expect(t.referenceFocusDecision(a,ticket,null).kind==='apply','long alias chain resolves without recursion');
      t.referencePublish(a,t.referencePrepare(a,[attachment],aliases,new Set()));
      expect(t.referenceFocusDecision(a,ticket,null).kind==='apply','unchanged chain preserves generations');
      aliases.splice(1000,1);t.referencePublish(a,t.referencePrepare(a,[attachment],aliases,new Set()));
      expect(t.referenceFocusDecision(a,ticket,null).kind==='not_mounted','broken intermediate alias invalidates distant ticket');
      a.lifetime.dispose();
    "#);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_reference_component_export_alias_retains_caller_slot_and_retires_child_attachment() {
    run(r#"
      const t=referencesTest,a=t.actors.get('main');
      a.viewLifetime.dispose();a.viewLifetime=t.lifetime(a.lifetime);a.tree=[];a.mounted=false;a.accepted=null;
      a.config.references=[{kind:'text_input',key:null}];a.config.scopeFields[101]={};
      a.config.scopeReferences={101:{0:{kind:'text_input',key:null}}};
      const parent=t.referenceRead(a,null,0,null),element=(tag,attrs,dynamic)=>({kind:'element',tag,attrs,dynamic,children:[],events:{},binding:null});
      a.config.template=[element('label',{class:'caption'},{for:0}),{kind:'if',slot:1,yes:[{kind:'scope',instance:101,definition:0,slot:0,name:'Field',referenceAliases:[[1,0]],children:[element('input',{class:'entry'},{ref:0})]}],no:[]}];
      const val={kind:'value',type:{elementref:'text_input'}};
      a.config.descriptors=[val,{kind:'if',yes:[{kind:'scope',instance:101,body:[val,val]}],no:[]}];
      let present=true,child;
      a.instance={view(){let body=[];if(present){const path=t.instanceScope(a,101,'/field');child=t.referenceRead(a,path,0,null);body=[[path,[child,parent]]];}return [parent,[present,body]];}};
      t.refresh(a);const original=a.root.querySelector('.entry'),firstChild=child,ticket=t.referenceFocusTicket(a,parent,true);
      expect(a.root.querySelector('label').htmlFor===original.id,'parent relationship resolves exported child attachment');
      expect(t.referenceFocusDecision(a,ticket,null).node.el===original&&a.references.aliases.size===1,'parent aliases child without owning its node');
      t.refresh(a);expect(child===firstChild&&t.referenceFocusDecision(a,ticket,null).kind==='apply','retained scope keeps alias generation');
      present=false;t.refresh(a);
      expect(a.references.count===1&&a.references.mounted.size===0&&a.references.aliases.size===0,'unmount removes export and releases child slot');
      expect(t.referenceRead(a,null,0,null)===parent&&!a.root.querySelector('label').hasAttribute('for'),'caller slot remains live and unattached');
      let code;try{t.referenceMeta(a,firstChild);}catch(e){code=e.code;}expect(code==='REFERENCE_RETIRED','child value retired with component');
      expect(t.referenceFocusDecision(a,ticket,null).kind==='not_mounted','old parent ticket invalid after exporter unmount');
      present=true;t.refresh(a);
      expect(child!==firstChild&&a.root.querySelector('.entry').id!==original.id,'new component incarnation receives new export identity');
      expect(t.referenceFocusDecision(a,ticket,null).kind==='not_mounted','remounted export cannot revive stale parent ticket');
      const next=t.referenceFocusDecision(a,t.referenceFocusTicket(a,parent,true),null);expect(next.kind==='apply'&&next.node.el===a.root.querySelector('.entry'),'new ticket resolves current export');
    "#);
}
