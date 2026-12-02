//! Feature-gated local relationship runtime. Geometry never crosses into IFC.
pub(crate) fn extend(mut source: String, reader: bool, editor: bool, has_editor: bool) -> String {
    let edits = [
        (
            "const apiFor=a=>harden({",
            "const apiFor=a=>harden({\n anchor:(kind,reference,target)=>anchorValue(a,kind,reference,target),",
        ),
        (
            "const supportedFeatures=[",
            "const supportedFeatures=['UIX-02.refs.anchors',",
        ),
        (
            "  if(t.elementref)",
            "  if(t==='anchor')return anchorCheck(budget.actor,v);\n  if(anchorBrands.has(v))fail('TYPE_DENIED');\n  if(t.elementref)",
        ),
        (
            "   if(ref)return ['reference'",
            "   const anchor=anchorBrands.get(v);if(anchor)return ['anchor',anchor.kind,visit(anchor.reference,depth+1),visit(anchor.target,depth+1)];\n   if(ref)return ['reference'",
        ),
        (
            "return name==='ref'||name==='focus-fallback'",
            "return name==='anchor'||name==='ref'||name==='focus-fallback'",
        ),
        (
            "if(n.kind==='host'){if(program.providers",
            "if(n.kind==='host'){if(program.providers[n.operation]?.adapter==='document_reader_v2')kinds.push('reader');if(program.providers",
        ),
        (
            " return {candidate,patches,domIds,fallbacks,records:",
            " anchorPreflight(a,p,candidate);\n return {candidate,patches,domIds,fallbacks,records:",
        ),
        (
            " if(Object.hasOwn(r.n.dynamic,'popover')){",
            " if(Object.hasOwn(r.n.dynamic,'anchor'))installAnchor(a,r);\n else if(Object.hasOwn(r.n.dynamic,'popover')){",
        ),
        (
            "function closePopup(r){if(!r.popup)return;",
            "function closePopup(r){if(r.anchorState){anchorHide(r);return;}if(!r.popup)return;",
        ),
        (
            " if(r.popup){const modal=modalStack.at(-1)",
            " if(r.anchorState){anchorCommit(r);anchorSchedule();continue;}\n if(r.popup){const modal=modalStack.at(-1)",
        ),
        (
            "function retryHostEvents(a){",
            "function retryHostEvents(a){anchorSchedule();",
        ),
        (
            "popupStack.push(r);r.popup.place();",
            "anchorStackPush(r);r.popup.place();",
        ),
        (
            "referenceRetireScopes(a);a.accepted=v;",
            "referenceRetireScopes(a);a.accepted=v;queueMicrotask(()=>{for(const r of anchorRecords)if(r.serviceActor===a&&r.live&&r.el.isConnected){anchorResolve(r);anchorRetry(r);}anchorSchedule();});",
        ),
        (
            " if(name==='cancel')return",
            " if(name==='cancel'||name==='anchorlost')return",
        ),
        (
            "if(event==='activation'||event==='cancel'||event==='drop'",
            "if(event==='activation'||event==='anchorlost'||event==='cancel'||event==='drop'",
        ),
    ];
    for (from, to) in edits {
        assert_eq!(
            source.matches(from).count(),
            1,
            "anchor runtime hook changed: {from}"
        );
        source = source.replacen(from, to, 1);
    }
    if reader {
        for (from, to) in [
            (
                " return {prepare,update(v){const next=prepare(v),identity=contentKey(actor,v.document);",
                " const anchorIndex=createReaderAnchorIndex(root,()=>({current,plan,maps,active,disposed,generation}));\n return {anchor:anchorIndex,prepare,update(v){const next=prepare(v),identity=contentKey(actor,v.document);",
            ),
            (
                "decorate(maps,plan);}},node(id,el)",
                "decorate(maps,plan);anchorIndex.invalidate();anchorSchedule();}},node(id,el)",
            ),
            (
                "events.abort();base.dispose();contentRelease(actor,holder);maps=null;",
                "events.abort();anchorIndex.dispose();base.dispose();contentRelease(actor,holder);maps=null;",
            ),
        ] {
            assert_eq!(
                source.matches(from).count(),
                1,
                "reader anchor hook changed: {from}"
            );
            source = source.replacen(from, to, 1);
        }
    }
    let at = "const viewServices=new Set()";
    assert_eq!(source.matches(at).count(), 1);
    let source = source.replacen(at, &format!("{SOURCE}\n{READER}\n{at}"), 1);
    if editor {
        super::editor_anchors::extend(source, has_editor)
    } else {
        source
    }
}

const SOURCE: &str = r#"
const anchorBrands=new WeakMap(),anchorRecords=new Set(),anchorActive=new Set(),anchorAria=new Map();let anchorFrame=0,anchorOrdinal=0,anchorKeyboard=null,anchorOpening=0n;
function anchorValue(actor,kind,reference,target){
 if(!actor.rendering||!['range_anchor','key_anchor'].includes(kind))fail('TYPE_DENIED');
 const meta=referenceMeta(actor,reference);if(meta.kind!=='reader')fail('REFERENCE_KIND');
 const value=harden({});anchorBrands.set(value,{actor,kind,reference,target});return value;
}
function anchorCheck(actor,value){if(!actor)fail('REFERENCE_OWNER');const data=anchorBrands.get(value);if(data){if(data.actor!==actor)fail('REFERENCE_OWNER');referenceMeta(actor,data.reference,true);}else referenceMeta(actor,value,true);return value;}
function anchorDescriptor(actor,value){anchorCheck(actor,value);return anchorBrands.get(value)||{actor,kind:'element',reference:value,target:null};}
function anchorAttachment(actor,descriptor,state=actor.references){const meta=referenceMeta(actor,descriptor.reference,true);if(meta.retired||meta.scope.retired||!state)return null;const target=state.aliases.get(meta)||meta,mount=state.mounted.get(target);return mount?{mount,meta,generation:state.aliasGenerations.get(meta)?.generation??mount.generation}:null;}
function anchorPreflight(actor,preparation,candidate){
 const nodes=new Map();let open=0;
 for(const [r,v]of preparation.records){if(r.n.dynamic?.anchor===undefined)continue;const d=anchorDescriptor(actor,v[r.n.dynamic.anchor]);if(v[r.n.dynamic.popover]&&++open>__IFC_LIMIT_anchored_popovers__)fail('VALUE_REJECTED');nodes.set(r,{d,edges:[]});}
 const ancestors=(r,edges)=>{for(let depth=0;r&&depth<__IFC_LIMIT_render_depth__;depth++,r=r.referenceParent)if(nodes.has(r))edges.push(r);};
 for(const [r,node]of nodes){ancestors(r.referenceParent,node.edges);const a=anchorAttachment(actor,node.d,candidate);if(a)ancestors(a.mount.facts.node,node.edges);}
 const done=new Set(),visiting=new Set();for(const first of nodes.keys()){if(done.has(first))continue;const stack=[[first,0]];visiting.add(first);while(stack.length){const frame=stack.at(-1),edges=nodes.get(frame[0]).edges;if(frame[1]===edges.length){done.add(frame[0]);visiting.delete(frame[0]);stack.pop();continue;}const next=edges[frame[1]++];if(done.has(next))continue;if(visiting.has(next))fail('VALUE_REJECTED');visiting.add(next);stack.push([next,0]);}}
}
function anchorSemantic(r){
 for(let at=r,depth=0;at&&depth<__IFC_LIMIT_render_depth__;depth++,at=at.referenceParent){
  if(!at.live||!at.lifetime.live||referenceFlag(at,at.v,'hidden')||referenceFlag(at,at.v,'inert'))return false;
  if(at.dialog&&!at.dialog.desired||at.popup&&!at.popup.desired||at.anchorState?.phase==='lost')return false;
  const parent=at.referenceParent;if(parent?.n.tag==='details'&&!referenceFlag(parent,parent.v,'open')&&at.n.tag!=='summary')return false;
 }return true;
}
let anchorObserver=null,anchorResize=null,anchorWake=null,anchorObserved=new Set();const anchorStyles=new WeakMap();
function anchorObserve(){
 if(anchorObserver)return;anchorWake=new AbortController();
 anchorObserver=new MutationObserver(records=>{
  if(records.some(m=>!(m.type==='attributes'&&(
   m.attributeName==='style'&&anchorStyles.get(m.target)===m.target.getAttribute('style')||
   ['aria-controls','aria-expanded','aria-keyshortcuts'].includes(m.attributeName)))))anchorSchedule();
 });
 anchorObserver.observe(document.documentElement,{subtree:true,childList:true,characterData:true,attributes:true});
 anchorResize=new ResizeObserver(()=>anchorSchedule());
 for(const event of ['scroll','resize','selectionchange','input','compositionend','pointerover','pointerout','pointerdown','pointerup','pointercancel','keydown','keyup','focusin','focusout','transitionrun','animationstart','visibilitychange','load'])
  document.addEventListener(event,anchorSchedule,{capture:true,passive:true,signal:anchorWake.signal});
 window.addEventListener('resize',anchorSchedule,{passive:true,signal:anchorWake.signal});
 document.fonts?.ready.then(()=>{if(anchorRecords.size)anchorSchedule();});
}
function anchorObserveGeometry(plans){
 const wanted=new Set();if(plans.length&&document.body)wanted.add(document.body);
 for(const plan of plans){wanted.add(plan.r.el);for(const point of plan.observedEndpoints||[])for(let el=point?.element;el;el=el.parentElement){if(wanted.has(el))break;wanted.add(el);}}
 for(const el of anchorObserved)if(!wanted.has(el))anchorResize?.unobserve(el);
 for(const el of wanted)if(!anchorObserved.has(el))anchorResize?.observe(el);
 anchorObserved=wanted;
}
function anchorStopObserving(){
 anchorWake?.abort();anchorWake=null;anchorObserver?.disconnect();anchorObserver=null;anchorResize?.disconnect();anchorResize=null;anchorObserved.clear();
 if(anchorFrame)cancelAnimationFrame(anchorFrame);anchorFrame=0;
}
function anchorStackPush(r){r.anchorOrder=r.anchorState?.order??++anchorOpening;popupStack.push(r);popupStack.sort((a,b)=>a.anchorOrder<b.anchorOrder?-1:a.anchorOrder>b.anchorOrder?1:0);}
function anchorParents(r){const out=[];for(let at=r.referenceParent;at;at=at.referenceParent)if(at.anchorState)out.push(at);return out;}
function anchorReturn(r){const a=r.serviceActor,s=r.anchorState,root=s.resolved?.focus||s.resolved?.root;if(!root?.isConnected||!anchorSemantic(s.host)||!focusHostEligible(a,root))return;focusHostOffer(a,'restore',()=>{if(!root.hasAttribute('tabindex')&&!root.matches('button,input,select,textarea,a[href]')){root.tabIndex=-1;queueMicrotask(()=>{if(root.getAttribute('tabindex')==='-1')root.removeAttribute('tabindex');});}return root;});}
function anchorHide(r,restore=true){const focused=r.el.contains(document.activeElement);nativeFocusDepth++;try{if(r.el.matches(':popover-open'))r.el.hidePopover();}finally{nativeFocusDepth--;}r.el.style.display='none';anchorStyles.set(r.el,r.el.getAttribute('style'));const i=popupStack.indexOf(r);if(i>=0)popupStack.splice(i,1);if(focused&&restore)anchorReturn(r);}
function anchorLossReturn(r,host,binding){
 const a=r.serviceActor;if(!host||!binding)return;
 focusHostOffer(a,'restore',()=>{
  // A document/key can retire while its owning host stays mounted. Re-resolve
  // the current attachment and stop; never reuse the retired selection or node.
  const current=document.activeElement;if(current!==document.body&&!r.el.contains(current)&&focusHostEligible(a,current))return null;
  let attachment,d;try{d=anchorDescriptor(a,r.v[r.n.dynamic.anchor]);attachment=anchorAttachment(a,d);}catch{return null;}
  if(attachment?.meta!==binding[0]||attachment.generation!==binding[1]||attachment.mount.facts.node!==host||!anchorSemantic(host))return null;
  const live=d.kind==='key_anchor'?host.adapter?.anchor?.resolve(d.kind,d.target):null;
  const stop=live&&!live.pending?live.focus:null,root=stop&&focusHostEligible(a,stop)?stop:host.el;
  if(!focusHostEligible(a,root))return null;
  if(!root.hasAttribute('tabindex')&&!root.matches('button,input,select,textarea,a[href]')){root.tabIndex=-1;queueMicrotask(()=>{if(root.getAttribute('tabindex')==='-1')root.removeAttribute('tabindex');});}
  return root;
 });
}
function anchorLoss(r){const s=r.anchorState;if(s.phase==='lost')return;const focused=r.el.contains(document.activeElement),host=s.host,binding=s.identity;s.phase='lost';s.cancel=null;s.pending=true;anchorActive.delete(r);anchorHide(r,false);if(focused)anchorLossReturn(r,host,binding);s.resolved=null;s.host=null;s.identity=null;{const cycle=s.cycle;queueMicrotask(()=>anchorDeliver(r,'anchorlost','anchor_lost',cycle));}}
function anchorRequest(r,reason){const s=r.anchorState;if(s.phase!=='live'||s.cancel)return;s.cancel=reason;anchorDeliver(r,'cancel',reason,s.cycle);}
function anchorRetry(r){const s=r.anchorState,cycle=s.cycle;if(s.pending)anchorDeliver(r,'anchorlost','anchor_lost',cycle);else if(s.cancel)anchorDeliver(r,'cancel',s.cancel,cycle);}
function anchorDeliver(r,event,reason,cycle){
 const a=r.serviceActor,s=r.anchorState,binding=r.n.events[event];if(!binding){if(event==='anchorlost')s.pending=false;else s.cancel=null;return;}
 if(!a.live||a.rendering||!r.live||!r.lifetime.live||!r.el.isConnected||s.cycle!==cycle||s.flight)return;
 const current=()=>a.live&&r.live&&r.lifetime.live&&r.el.isConnected&&s.cycle===cycle&&(event==='anchorlost'?s.phase==='lost':s.phase==='live'&&r.popup.desired);
 const payload=binding.reads_payload?typed({reason},binding.payload):null,admit=()=>current()&&admitInteraction(a,r,binding,payload,false,true);
 if(!admit())return;
 try{a.rendering=true;let args;try{args=a.instance.events[binding.evaluator](payload,harden(binding.captures.map(i=>r.v[i])));}finally{a.rendering=false;a.nextInstances=null;}
  const ticket={};s.flight=ticket;Promise.resolve(dispatch(a,binding.action,args,false,{scope:r.lifetime,admit,current,admissionOnly:true,admitted:()=>{if(current()){if(event==='anchorlost')s.pending=false;else s.cancel=null;}}})).catch(e=>setStatus(a,'Rejected: '+(e.code||'RUNTIME_ERROR'))).finally(()=>{if(s.flight===ticket){s.flight=null;if(s.pending&&event!=='anchorlost'){const currentCycle=s.cycle;queueMicrotask(()=>anchorDeliver(r,'anchorlost','anchor_lost',currentCycle));}}});
 }catch(e){s.flight=null;setStatus(a,'Rejected: '+(e.code||'RUNTIME_ERROR'));}
}
function installAnchor(a,r){
 r.el.popover='manual';r.el.style.display='none';r.anchorState={phase:'closed',wanted:false,cycle:{},resolved:null,host:null,pending:false,flight:null};r.popup={desired:false,anchor:()=>r.anchorState.resolved?.root??null};popupStates.set(r.el,r);anchorRecords.add(r);if(!anchorKeyboard){anchorKeyboard=new AbortController();document.addEventListener('keydown',anchorKey,{capture:true,signal:anchorKeyboard.signal});}
 if(!r.el.id)r.el.id='ifc-anchor-'+(++anchorOrdinal);
 r.lifetime.cleanup.add(()=>{anchorRecords.delete(r);anchorActive.delete(r);if(!anchorRecords.size){anchorKeyboard?.abort();anchorKeyboard=null;anchorStopObserving();}r.anchorState.cycle={};r.anchorState.pending=false;anchorHide(r);anchorSchedule();});
 document.addEventListener('keydown',e=>{if(e.key==='Escape'&&r.anchorState.phase==='live'&&!e.defaultPrevented&&!nativeComposing(e.target,e)&&popupStack.at(-1)===r&&r.el.matches(':popover-open')&&!recoveryTarget(e.target)){e.preventDefault();e.stopPropagation();anchorRequest(r,'escape');}},{signal:r.listeners.signal,capture:true});
 document.addEventListener('pointerdown',e=>{if(r.anchorState.phase!=='live'||recoveryTarget(e.target)||popupStack.at(-1)!==r||!r.el.matches(':popover-open'))return;if(r.el.contains(e.target)||r.anchorState.resolved?.root.contains(e.target))return;for(const child of anchorRecords)if(child.el.contains(e.target)&&anchorParents(child).includes(r))return;anchorRequest(r,'backdrop');},{signal:r.listeners.signal});
}
function anchorCommit(r){const s=r.anchorState,wanted=r.popup.desired;if(s.wanted===wanted)return;s.wanted=wanted;s.cycle={};s.pending=false;s.flight=null;s.identity=null;s.everFocused=false;s.cancel=null;if(wanted)s.order=++anchorOpening;s.phase=wanted?'awaiting':'closed';if(wanted){anchorActive.add(r);anchorObserve();}else{anchorActive.delete(r);anchorHide(r);s.resolved=null;s.host=null;s.identity=null;}}
function anchorResolve(r){
 const a=r.serviceActor,s=r.anchorState,wanted=r.popup.desired;
 anchorCommit(r);if(!wanted)return null;
 if(s.phase==='lost'){if(s.pending){const cycle=s.cycle;queueMicrotask(()=>anchorDeliver(r,'anchorlost','anchor_lost',cycle));}return null;}
 if(a.rendering)return {suspended:true};
 const d=anchorDescriptor(a,r.v[r.n.dynamic.anchor]),attachment=anchorAttachment(a,d);
 if(!attachment||!anchorSemantic(r)||!anchorSemantic(attachment.mount.facts.node)){anchorLoss(r);return null;}
 const host=attachment.mount.facts.node,modal=modalStack.at(-1);s.host=host;
 if(modal&&(!modal.el.contains(host.el)||!modal.el.contains(r.el))){anchorLoss(r);return null;}
 const resolved=d.kind==='element'?{root:host.el,identity:'element',target:null,focus:host.el,aria:null,endpoints:()=>{const box=host.el.getBoundingClientRect();return [{rect:box,element:host.el,box:true},{rect:box,element:host.el,box:true}];}}:host.adapter?.anchor?.resolve(d.kind,d.target);
 if(resolved?.pending)return {suspended:true};if(!resolved){anchorLoss(r);return null;}
 const identity=[attachment.meta,attachment.generation,host,resolved.identity,d.kind,d.kind==='key_anchor'?d.target:null,resolved.target];
 // Range changes within one document are intentional retargeting. A key's
 // range identity is retained, so deleting/reusing that key cannot resurrect it.
 if(s.identity&&s.identity.some((v,i)=>i<5&&v!==identity[i]||i===6&&d.kind==='key_anchor'&&s.identity[5]===d.target&&v!==identity[i])){anchorLoss(r);return null;}s.identity=identity;s.resolved=resolved;
 return {r,resolved,semantic:d.kind!=='element',parents:[...anchorParents(r),...anchorParents(host)]};
}
function anchorMeasure(plan,cache){
 const {r,resolved}=plan;
 const geometry=el=>{if(cache.has(el))return cache.get(el);const style=getComputedStyle(el),rect=el.getBoundingClientRect(),result={style,rect};cache.set(el,result);return result;};
 function visible(endpoint){if(!endpoint)return null;const box=endpoint.rect;let clip={left:0,top:0,right:innerWidth,bottom:innerHeight},clipped=false;
  // Clipping can start inside an adapter (code, table cell, paragraph), not
  // merely at its host root. Both endpoint chains share the frame read cache.
  for(let el=endpoint.element;el;el=el.parentElement){const {style,rect}=geometry(el);if(style.display==='none'||style.contentVisibility==='hidden'||['hidden','collapse'].includes(style.visibility))return null;
   const ownBox=endpoint.box&&el===endpoint.element,x=!ownBox&&/(auto|scroll|hidden|clip)/.test(style.overflowX),y=!ownBox&&/(auto|scroll|hidden|clip)/.test(style.overflowY);
   clipped||=x||y;if(clipped&&style.perspective!=='none')return null;if(clipped&&style.transform!=='none'){const m=new DOMMatrixReadOnly(style.transform);if(!m.is2D||m.b!==0||m.c!==0||m.a<=0||m.d<=0)return null;}if(x||y){const sx=el.offsetWidth?rect.width/el.offsetWidth:1,sy=el.offsetHeight?rect.height/el.offsetHeight:1,left=rect.left+el.clientLeft*sx,top=rect.top+el.clientTop*sy;if(x){clip.left=Math.max(clip.left,left);clip.right=Math.min(clip.right,left+el.clientWidth*sx);}if(y){clip.top=Math.max(clip.top,top);clip.bottom=Math.min(clip.bottom,top+el.clientHeight*sy);}}
  }
  return box&&box.bottom>clip.top&&box.top<clip.bottom&&box.right>=clip.left&&box.left<=clip.right&&clip.left<clip.right&&clip.top<clip.bottom?box:null;
 }
 const endpoints=resolved.endpoints();plan.observedEndpoints=endpoints;if(!endpoints)return null;const start=visible(endpoints[0]),end=visible(endpoints[1]);if(!start&&!end)return null;
 const box=r.el.getBoundingClientRect();return {r,start:start||end,end:end||start,startOnly:!!start&&!end,width:box.width,height:box.height,semantic:plan.semantic};
}
function anchorAriaSync(){
 const wanted=new Map(),add=(el,key,value)=>{if(!el)return;let attrs=wanted.get(el);if(!attrs){attrs={};wanted.set(el,attrs);}if(key==='aria-controls')attrs[key]=[attrs[key],value].filter(Boolean).join(' ');else attrs[key]=value;};
 for(const r of anchorActive){if(r.anchorState.phase!=='live'||!r.el.matches(':popover-open'))continue;const s=r.anchorState;add(s.resolved.root,'aria-keyshortcuts','F6');add(r.el,'aria-keyshortcuts','Shift+F6');add(s.resolved.aria,'aria-expanded','true');add(s.resolved.aria,'aria-controls',r.el.id);}
 for(const [el,owned]of anchorAria){const desired=wanted.get(el)||{};for(const [key,previous]of Object.entries(owned.previous))if(!Object.hasOwn(desired,key)){if(el.getAttribute(key)===owned.written[key]){if(previous===null)el.removeAttribute(key);else el.setAttribute(key,previous);}delete owned.previous[key];delete owned.written[key];}if(!Object.keys(owned.previous).length)anchorAria.delete(el);}
 for(const [el,attrs]of wanted){let owned=anchorAria.get(el);if(!owned){owned={previous:{},written:{}};anchorAria.set(el,owned);}for(const [key,extra]of Object.entries(attrs)){const current=el.getAttribute(key);if(!Object.hasOwn(owned.previous,key)||current!==owned.written[key])owned.previous[key]=current;const value=key==='aria-expanded'?extra:[owned.previous[key],extra].filter(Boolean).join(' ');if(current!==value)el.setAttribute(key,value);owned.written[key]=value;}}
}
function anchorOrderPlans(plans){
 const byNode=new Map(plans.map(p=>[p.r,p])),incoming=new Map(),children=new Map(),out=[],ready=[];
 for(const plan of plans){const parents=[...new Set(plan.parents.filter(p=>byNode.has(p)))];incoming.set(plan.r,parents.length);if(!parents.length)ready.push(plan);for(const p of parents){if(!children.has(p))children.set(p,[]);children.get(p).push(plan);}}
 ready.sort((a,b)=>a.r.anchorState.order<b.r.anchorState.order?-1:1);for(let i=0;i<ready.length;i++){const plan=ready[i];out.push(plan);for(const child of children.get(plan.r)||[]){const n=incoming.get(child.r)-1;incoming.set(child.r,n);if(!n)ready.push(child);}}
 if(out.length!==plans.length){for(const plan of plans)if(incoming.get(plan.r)>0)anchorLoss(plan.r);}return out;
}
function anchorMotion(){
 const paint=new Set(['offset','computedOffset','easing','composite','opacity','background','filter','boxShadow']);
 for(const animation of document.getAnimations()){
  if(animation.playState!=='running'&&!animation.pending)continue;
  const effect=animation.effect;if(!effect?.getKeyframes)continue;
  for(const frame of effect.getKeyframes())for(const property of Object.keys(frame)){
   if(paint.has(property)||property.toLowerCase().includes('color'))continue;
   if(['transform','translate','rotate','scale','perspective'].includes(property)){
    if(anchorObserved.has(effect.target))return true;
   }else return true; // Layout-affecting sibling transitions can move an endpoint without resizing its ancestors.
  }
 }return false;
}
function anchorTick(){
 anchorFrame=0;const plans=[],cache=new Map();let live=false;const settling=[...anchorActive].some(r=>r.anchorState.phase==='measuring');
 // Resolve accepted semantic identity before any geometry reads. Resolution is
 // topologically repeated over <=64 relationships per actor, without DOM IO.
 for(const r of anchorActive){if(!r.live||!r.el.isConnected)continue;let plan;try{plan=anchorResolve(r);}catch{anchorLoss(r);continue;}if(plan?.r){plans.push(plan);live=true;}else{anchorHide(r);if(plan?.suspended)live=true;}}
 const ordered=anchorOrderPlans(plans);for(const plan of ordered)if(plan.parents.some(p=>p.anchorState.phase==='lost'||!p.popup.desired))anchorLoss(plan.r);
 const measured=new Map();for(const plan of ordered){try{measured.set(plan.r,plan.r.anchorState.phase==='lost'?null:anchorMeasure(plan,cache));}catch{measured.set(plan.r,null);}}
 anchorObserveGeometry(ordered);for(const plan of ordered)if(plan.parents.some(parent=>!measured.get(parent)))measured.set(plan.r,null);
 const parentsWithChildren=new Set(ordered.flatMap(p=>p.parents));let repositionedParent=false;for(const plan of ordered){const r=plan.r,s=r.anchorState,m=measured.get(r);if(!m){if(s.phase!=='lost')s.phase='clipped';anchorHide(r);continue;}const opening=!r.el.matches(':popover-open');if(opening){r.el.style.removeProperty('display');r.el.style.position='fixed';r.el.style.margin='0';r.el.style.inset='auto';r.el.showPopover();anchorStackPush(r);}
  // A newly revealed top-layer box has no measurable size in the read phase.
  // Keep it invisible for one frame; the next frame reads its natural size.
  if(opening){r.el.style.visibility='hidden';s.phase='measuring';continue;}r.el.style.removeProperty('visibility');
  const left=Math.max(4,Math.min(m.end.left,innerWidth-m.width-4)),below=m.end.bottom+4,above=m.start.top-m.height-4,top=m.startOnly&&above>=4?above:!m.startOnly&&below+m.height<=innerHeight-4?below:above>=4?above:Math.max(4,Math.min(below,innerHeight-m.height-4));
  const changed=s.placedLeft!==left||s.placedTop!==top||r.el.style.left!==s.placedCssLeft||r.el.style.top!==s.placedCssTop;
  if(parentsWithChildren.has(r)&&changed)repositionedParent=true;
  if(changed){r.el.style.left=left+'px';r.el.style.top=top+'px';s.placedLeft=left;s.placedTop=top;s.placedCssLeft=r.el.style.left;s.placedCssTop=r.el.style.top;}s.phase='live';if(!s.everFocused&&!plan.semantic){s.everFocused=true;focusHostOffer(r.serviceActor,'initial',()=>Array.from(r.el.querySelectorAll('button,input,select,textarea,summary,a[href],[tabindex]')).find(el=>focusHostEligible(r.serviceActor,el))??null);}
 }
 anchorAriaSync();if(!anchorActive.size)anchorStopObserving();
 // Observe accepted DOM changes, scrolling, viewport/size changes and selection.
 // Poll only during opening measurement or active CSS motion. Clipped/pending
 // relationships wake through the same observers rather than spinning forever.
 for(const {r} of ordered)anchorStyles.set(r.el,r.el.getAttribute('style'));
 if(live&&(settling||repositionedParent||ordered.some(p=>p.r.anchorState.phase==='measuring')||anchorMotion()))anchorSchedule();
}
function anchorSchedule(){if(!anchorActive.size&&!anchorAria.size&&!anchorObserved.size&&!anchorObserver)return;if(!anchorFrame)anchorFrame=requestAnimationFrame(anchorTick);}
function anchorKey(e){
 if(e.key!=='F6'||e.defaultPrevented||nativeComposing(e.target,e)||e.altKey||e.ctrlKey||e.metaKey||recoveryTarget(e.target))return;
 for(let i=popupStack.length-1;i>=0;i--){const r=popupStack[i],s=r.anchorState;if(!s||s.phase!=='live')continue;
  if(e.shiftKey&&r.el.contains(e.target)){e.preventDefault();e.stopPropagation();anchorReturn(r);return;}
  if(!e.shiftKey&&s.resolved.root.contains(e.target)){const el=Array.from(r.el.querySelectorAll('button,input,select,textarea,summary,a[href],[tabindex]')).find(el=>focusHostEligible(r.serviceActor,el));if(el){e.preventDefault();e.stopPropagation();focusHostOffer(r.serviceActor,'initial',()=>el);}return;}
 }
}
"#;

const READER: &str = r#"
function createReaderAnchorIndex(root,read){
 let epoch=-1,keys=new Map(),stops=new Map(),endpoints=new Map(),scalar=new WeakMap(),ranges=new WeakMap(),keyCache=new Map();
 function refresh(state){if(epoch===state.generation)return;epoch=state.generation;keys=new Map(state.plan.decorations.map(d=>[d.key,{...d,identity:JSON.stringify(d.range)}]));stops=new Map();endpoints=new Map();scalar=new WeakMap();ranges=new WeakMap();keyCache=new Map();
  for(const [id,parts]of state.maps.segments){const indexed=parts.map(part=>{const offsets=[0];let at=0;for(const c of part.node.data){at+=c.length;offsets.push(at);}scalar.set(part.node,offsets);const el=part.node.parentElement,key=state.maps.decorationKeys.get(el);if(key&&el.tabIndex>=0&&!stops.has(key))stops.set(key,el);return {...part,end:part.start+offsets.length-1};});endpoints.set(id,indexed);}
  for(const el of state.maps.elements.values()){const key=state.maps.decorationKeys.get(el);if(key&&el.tabIndex>=0&&!stops.has(key))stops.set(key,el);}
 }
 function point(state,p,last){const parts=endpoints.get(p.node);if(parts){let low=0,high=parts.length;while(low<high){const mid=(low+high)>>>1;if(parts[mid].end<Number(p.offset)||last&&parts[mid].end===Number(p.offset)&&mid+1<parts.length)low=mid+1;else high=mid;}const part=parts[low];if(!part)return null;const offsets=scalar.get(part.node),i=Number(p.offset)-part.start;if(i<0||i>=offsets.length)return null;const range=document.createRange();range.setStart(part.node,offsets[i]);range.collapse(true);const fallback=state.maps.elements.get(p.node)||part.node.parentElement;return ()=>{if(!part.node.isConnected)return null;const boxes=range.getClientRects(),box=boxes.length?boxes[0]:null;return {rect:box&&box.height>0?box:fallback.getBoundingClientRect(),element:part.node.parentElement};};}const el=state.maps.elements.get(p.node);return el?()=>el.isConnected?{rect:el.getBoundingClientRect(),element:el,box:true}:null:null;}
 return {dispose(){epoch=-1;keys.clear();stops.clear();endpoints.clear();scalar=new WeakMap();ranges=new WeakMap();keyCache.clear();},invalidate(){epoch=-1;},resolve(kind,target){const state=read();if(state.disposed||!state.current||!state.maps)return null;if(!state.active)return {pending:true};refresh(state);
   const cache=kind==='key_anchor'?keyCache:ranges;if(target===null||typeof target!==(kind==='key_anchor'?'string':'object'))return null;if(cache.has(target))return cache.get(target);
   const decoration=kind==='key_anchor'?keys.get(target):null,range=decoration?.range??(kind==='range_anchor'?target:null);if(!range||!documentRangeBounds(state.plan.index,state.current.revision,range))return null;
   const start=point(state,range.start,false),end=point(state,range.end,true);if(!start||!end)return null;
   const result={root,identity:state.current.revision,target:decoration?.identity??null,focus:decoration?stops.get(target)||root:root,aria:decoration?stops.get(target)||null:null,endpoints:()=>[start(),end()]};cache.set(target,result);return result;
 }};
}
"#;
