//! Opt-in internal editor geometry bridge. Public editor values remain unchanged.
pub(crate) fn extend(mut source: String, has_editor: bool) -> String {
    for (from, to) in [
        (
            "function anchorValue(actor,kind,reference,target){",
            "let anchorInteraction=0;\nEDITOR_ANCHOR_FOCUS\nfunction anchorValue(actor,kind,reference,target){",
        ),
        (
            "document.addEventListener('keydown',anchorKey,{capture:true,signal:anchorKeyboard.signal});",
            "for(const event of ['keydown','pointerdown','focusin'])document.addEventListener(event,()=>{if(!nativeFocusDepth)anchorInteraction++;},{capture:true,signal:anchorKeyboard.signal});document.addEventListener('keydown',anchorKey,{capture:true,signal:anchorKeyboard.signal});",
        ),
        (
            "else{anchorHide(r);if(plan?.suspended)live=true;}",
            "else{if(plan?.suspended){anchorSuspend(r);live=true;}else anchorHide(r);}",
        ),
        (
            "s.phase='live';if(!s.everFocused",
            "s.phase='live';anchorResumeFocus(r);if(!s.everFocused",
        ),
        (
            "s.wanted=wanted;s.cycle={};",
            "const restorePending=anchorPendingReturn(r,wanted);s.wanted=wanted;s.pendingFocus=null;s.cycle={};",
        ),
        (
            "const focused=r.el.contains(document.activeElement),host=s.host,binding=s.identity;",
            "const focused=r.el.contains(document.activeElement)||anchorPendingReturn(r,false),host=s.host,binding=s.identity;",
        ),
        (
            "anchorRecords.delete(r);anchorActive.delete(r);",
            "anchorFocusWaiters.delete(r);anchorRecords.delete(r);anchorActive.delete(r);",
        ),
        (
            "s.phase='lost';s.cancel=null;",
            "s.phase='lost';anchorFocusWaiters.delete(r);s.pendingFocus=null;s.cancel=null;",
        ),
        (
            "s.pending=false;s.flight=null;s.identity=null;s.everFocused=false;",
            "s.pending=false;s.flight=null;s.identity=wanted?null:s.identity;s.everFocused=false;",
        ),
        (
            "else{anchorActive.delete(r);anchorHide(r);s.resolved=null;",
            "else{anchorActive.delete(r);anchorHide(r);if(restorePending)anchorReturn(r);s.resolved=null;",
        ),
        (
            "const supportedFeatures=[",
            "const supportedFeatures=['UIX-07.editor.anchors',",
        ),
        (
            "!['range_anchor','key_anchor'].includes(kind)",
            "!['range_anchor','key_anchor','selection_anchor'].includes(kind)",
        ),
        (
            "if(meta.kind!=='reader')fail('REFERENCE_KIND');",
            "if(meta.kind!==(kind==='selection_anchor'?'editor':'reader'))fail('REFERENCE_KIND');",
        ),
    ] {
        assert_eq!(
            source.matches(from).count(),
            1,
            "editor anchor hook changed: {from}"
        );
        source = source.replacen(from, to, 1);
    }
    let editor_hooks = [
        (
            "finally{processing=false;if(!disposed&&processed!==updateEpoch)processed=updateEpoch;queueMicrotask(drain);}",
            "finally{processing=false;if(!disposed&&processed!==updateEpoch)processed=updateEpoch;anchorFocusWake();anchorSchedule();queueMicrotask(drain);}",
        ),
        (
            "const instance={actor,root,",
            "const instance={actor,root,anchor:{resolve(kind){if(kind!=='selection_anchor'||disposed)return null;if(!active||processing||processed!==updateEpoch)return {pending:true};if(anchorApplied!==updateEpoch||!controller||!session||!surface)return null;const geometry=surface.anchor(controller.selected());if(!geometry)return surface.composing()?{pending:true}:null;const identity=anchorIdentity;return {root,identity,target:null,focus:root,aria:null,endpoints:geometry,ready:()=>disposed||!active||anchorIdentity!==identity?'lost':processing||processed!==updateEpoch?'pending':anchorApplied===updateEpoch?'ready':'lost',current:()=>!disposed&&active&&anchorIdentity===identity&&!processing&&anchorApplied===updateEpoch,restore(){if(!disposed&&active&&anchorIdentity===identity&&!processing&&anchorApplied===updateEpoch&&!surface.composing())surface.restore(controller.selected());}};}},",
        ),
        (
            "let active=false,disposed=false,current=null,controller=null,surface=null,session=null,",
            "let anchorApplied=0,anchorIdentity={};\n let active=false,disposed=false,current=null,controller=null,surface=null,session=null,",
        ),
        (
            "function install(snapshot,reason,nextSession){",
            "function install(snapshot,reason,nextSession){anchorIdentity={};",
        ),
        (
            "else if(result==='replace'){controller.reset(snapshot);",
            "else if(result==='replace'){anchorIdentity={};controller.reset(snapshot);",
        ),
        (
            "   }finally{release?.();contentRelease(actor,holder);}",
            "    anchorApplied=epoch;\n   }finally{release?.();contentRelease(actor,holder);}",
        ),
        (
            " return {surface,present,selection,restore,",
            " EDITOR_ANCHOR_DOM\n return {surface,present,selection,restore,anchor:anchorGeometry,",
        ),
        (
            "revision++;\n  for(const [image]of images)",
            "revision++;anchorCached=null;anchorLast=null;anchorFrozen=null;anchorOffsets=new WeakMap();\n  for(const [image]of images)",
        ),
        (
            "target.data=text;restore(selected);",
            "target.data=text;anchorCached=null;anchorLast=null;restore(selected);",
        ),
        (
            "surface.addEventListener('compositionstart',()=>{if(eligible())composition={selection:selection(),revision};}",
            "surface.addEventListener('compositionstart',()=>{if(eligible()){anchorFrozen=anchorLast;composition={selection:selection(),revision};}}",
        ),
        (
            "const previous=composition;composition=null;if(!previous)return;",
            "const previous=composition;composition=null;anchorFrozen=null;if(!previous)return;",
        ),
        (
            "resetComposition(){composition=null;revision++;}",
            "resetComposition(){composition=null;anchorFrozen=null;anchorLast=null;anchorCached=null;revision++;}",
        ),
        (
            "dispose(){disposed=true;active=false;composition=null;events.abort();",
            "dispose(){disposed=true;active=false;composition=null;anchorCached=null;anchorFrozen=null;anchorLast=null;anchorOffsets=new WeakMap();events.abort();",
        ),
    ];
    if has_editor {
        for (from, to) in editor_hooks {
            assert_eq!(
                source.matches(from).count(),
                1,
                "editor anchor hook changed: {from}"
            );
            source = source.replacen(from, to, 1);
        }
        source = source.replacen("EDITOR_ANCHOR_DOM", DOM, 1);
    } else {
        assert_eq!(
            source.matches("const instance={actor,root,").count(),
            0,
            "editor runtime must be absent when UIX-07.editor is not enabled"
        );
    }
    assert_eq!(source.matches("function anchorReturn(r){").count(), 1);
    source
        .replacen(
            "function anchorReturn(r){",
            "function anchorReturnBase(r){",
            1,
        )
        .replacen("EDITOR_ANCHOR_FOCUS", FOCUS, 1)
}

const FOCUS: &str = r#"
const anchorFocusWaiters=new Map();
function anchorFocusWake(){for(const [r,attempt]of [...anchorFocusWaiters]){anchorFocusWaiters.delete(r);attempt();}}
function anchorPendingReturn(r,wanted){const s=r.anchorState,p=s.pendingFocus;return !wanted&&p&&p.cycle===s.cycle&&p.epoch===anchorInteraction&&p.revision===r.serviceActor.focusExplicitRevision&&p.host===s.host&&p.identity===s.resolved?.identity&&document.activeElement===document.body;}
function anchorReturn(r){
 const a=r.serviceActor,s=r.anchorState,resolved=s.resolved;if(!resolved?.ready)return anchorReturnBase(r);
 const root=resolved.focus,host=s.host,binding=s.identity,cycle=s.cycle,epoch=anchorInteraction,revision=a.focusExplicitRevision;
 const attached=()=>{try{const current=anchorAttachment(a,anchorDescriptor(a,r.v[r.n.dynamic.anchor]));return binding&&current?.meta===binding[0]&&current.generation===binding[1]&&current.mount.facts.node===binding[2];}catch{return false;}};
 const current=()=>a.live&&r.live&&r.lifetime.live&&s.cycle===cycle&&s.phase!=='lost'&&epoch===anchorInteraction&&revision===a.focusExplicitRevision&&root.isConnected&&host?.live&&anchorSemantic(host)&&attached();
 const attempt=()=>{anchorFocusWaiters.delete(r);if(!current())return;const ready=resolved.ready();if(ready==='pending'){anchorFocusWaiters.set(r,attempt);return;}if(ready!=='ready')return;focusHostOffer(a,'restore',()=>{if(!current()||resolved.ready()!=='ready'||!focusHostEligible(a,root))return null;const temporary=!root.hasAttribute('tabindex');if(temporary)root.tabIndex=-1;queueMicrotask(()=>{try{if(current()&&document.activeElement===root&&resolved.ready()==='ready')resolved.restore();}finally{if(temporary&&root.getAttribute('tabindex')==='-1')root.removeAttribute('tabindex');}});return root;});};attempt();
}
function anchorSuspend(r){const s=r.anchorState,el=document.activeElement;if(!s.pendingFocus&&r.el.contains(el))s.pendingFocus={el,cycle:s.cycle,epoch:anchorInteraction,revision:r.serviceActor.focusExplicitRevision,host:s.host,identity:s.resolved?.identity};s.phase='pending';anchorHide(r,false);}
function anchorResumeFocus(r){const s=r.anchorState,pending=s.pendingFocus;if(!pending)return;s.pendingFocus=null;focusHostOffer(r.serviceActor,'restore',()=>pending.cycle===s.cycle&&pending.epoch===anchorInteraction&&pending.revision===r.serviceActor.focusExplicitRevision&&pending.host===s.host&&pending.identity===s.resolved?.identity&&document.activeElement===document.body&&pending.el.isConnected&&r.el.contains(pending.el)?pending.el:null);}
"#;

const DOM: &str = r#"
 let anchorCached=null,anchorOffsets=new WeakMap(),anchorFrozen=null,anchorLast=null;
 function anchorPoint(p){
  const text=textNodes.get(p.id);
  if(text){let entry=anchorOffsets.get(text);if(!entry||entry.text!==text.data){const offsets=[0];let offset=0;for(const scalar of text.data){offset+=scalar.length;offsets.push(offset);}entry={text:text.data,offsets};anchorOffsets.set(text,entry);}if(!Number.isInteger(p.offset)||p.offset<0||p.offset>=entry.offsets.length)return null;
   const range=document.createRange();range.setStart(text,entry.offsets[p.offset]);range.collapse(true);return ()=>{if(!text.isConnected)return null;const rects=range.getClientRects(),rect=rects.length&&rects[0].height>0?rects[0]:text.parentElement.getBoundingClientRect();return {rect,element:text.parentElement,node:text,offset:p.offset};};
  }
  const el=elements.get(p.id);return el&&positions.has(el)&&[0,1].includes(p.offset)?()=>el.isConnected?{rect:el.getBoundingClientRect(),element:el,box:true,node:el,offset:p.offset}:null:null;
 }
 function anchorGeometry(selected){
  if(disposed||!active||!selected)return null;
  // IME owns a transient DOM mutation. Freeze the last committed placement;
  // never reinterpret that mutation as an editor-model selection.
  if(composition)return anchorFrozen?()=>anchorFrozen:null;
  const key=JSON.stringify([revision,selected]);if(anchorCached?.key===key)return anchorCached.measure;
  const a=anchorPoint(selected.anchor),b=anchorPoint(selected.focus);if(!a||!b)return null;
  const measure=()=>{const first=a(),last=b();if(!first||!last)return null;const order=first.node.compareDocumentPosition(last.node);const reverse=!!(order&Node.DOCUMENT_POSITION_PRECEDING)||first.node===last.node&&first.offset>last.offset;anchorLast=reverse?[last,first]:[first,last];return anchorLast;};
  anchorCached={key,measure};return measure;
 }
"#;
