macro_rules! source {
    ($prefix:literal, $page:literal) => { concat!(r#"
const hostMounts=new Set();
function activateHosts(){for(const r of hostMounts)if(!r.active&&r.lifetime.live&&r.el.isConnected){r.adapter.activate?.();r.active=true;}}
function retryHostEvents(a){for(const r of hostMounts)if(r.actor===a&&r.active&&r.lifetime.live&&r.el.isConnected)r.adapter.retry?.();}
function render(a){
 if(!a.live)return;
 try{flushResources(a);refresh(a);a.lastRenderSucceeded=true;a.errorElement?.remove();a.errorElement=null;clearRecovery(a);syncRecovery();retryHostEvents(a);}
 catch(e){rejectView(a,e);}
}
function setStatus(a,m){a.message=m;if(uix&&a.degraded)return;for(const el of a.root.querySelectorAll('[data-runtime-status]'))el.textContent=m;}
function actorRoots(a){return a?.roots?[...a.roots.values()]:a?.root?[a.root]:[];}
function actorOwns(a,el){return !!el&&actorRoots(a).some(r=>r.contains(el));}
function localId(a,id,scope){return "#,$prefix,r#"'lab-'+a.config.name.length+'-'+a.config.name+'-'+(scope?scope+'-':'')+id;}
function flat(records){return records.flatMap(r=>r.el?[r.el]:[r.start,...flat(r.children),r.end]);}
function dispose(r){
 r.live=false;r.lifetime.dispose();
 for(const c of r.children||[])dispose(c);
}
function remove(records){records.forEach(dispose);for(const node of flat(records))node.remove();}
function interactionPayload(name,e,el){
 if(name==='textkeydown')return {key:interactionPayload('keydown',e,el),value:el.value};
 if(name==='focuswithin')return {within:e.within};
 if(name==='invalid')return {issues:e.issues};
 if(name==='toggle')return {open:el.open};
 if(name==='drop')return {source:e.source,target:e.target};
 if(name==='cancel')return {reason:e.reason};
 const mods={alt:!!e.altKey,ctrl:!!e.ctrlKey,shift:!!e.shiftKey,meta:!!e.metaKey};
 if(name==='keydown'||name==='keyup')return {...mods,key:e.key,code:e.code,repeat:!!e.repeat,composing:nativeComposing(el,e),...(uix?{time_stamp:Number.isFinite(e.timeStamp)&&e.timeStamp>=0?e.timeStamp:0}:{})};
 if(['input','change','focus','blur'].includes(name))return {value:uix&&el.tagName==='SELECT'?(nativeOptionKeys.get(el.selectedOptions[0])??''):uix&&el.type==='radio'?(controlStates.get(el)?.option??''):el.value,checked:!!el.checked,number:Number.isFinite(el.valueAsNumber)?el.valueAsNumber:null};
 if(name.startsWith('pointer')){
 let x=e.clientX,y=e.clientY;const svg=el.ownerSVGElement||(el.tagName==='svg'?el:null);
 if(svg){const matrix=svg.getScreenCTM();if(matrix){const point=new DOMPoint(x,y).matrixTransform(matrix.inverse());x=point.x;y=point.y;}}
 else{const rect=el.getBoundingClientRect();x-=rect.left;y-=rect.top;}
 return {...mods,x,y,button:e.button,buttons:e.buttons,pointer_id:e.pointerId};
 }
 return mods;
}
function mount(a,n,v,scope='',parent=a.viewLifetime){
 const owner=lifetime(parent);a.preparation?.fresh.push(owner);
 if(n.rowKey!==undefined)owner.rowKey=n.rowKey;
 owner.referenceParent=parent.referenceParent??null;
 owner.nativeComponent=n.kind==='fragment'||n.kind==='scope'&&n.slot!==undefined?owner.id:parent.nativeComponent??a.lifetime.id;
 owner.nativeForm=n.kind==='element'&&n.tag==='form'?owner.id:parent.nativeForm??0;
 try{
 if(n.kind==='host'){
   const op=operation(a,n.operation,'view'),adapter=hostAdapters[op.provider.adapter];if(op.provider.transport!=='host'||!adapter)fail('HOST_DENIED');
   const el=document.createElement('div'),listeners=new AbortController();el.dataset.host=n.operation;
   for(const [name,value]of Object.entries(n.attrs))el.setAttribute(name,['id','for','aria-labelledby','aria-describedby'].includes(name)?value.split(/\s+/).map(id=>localId(a,id,scope)).join(' '):value);
   const r={n,el,v,scope,actor:a,lifetime:owner,live:true,children:[],listeners,executions:owner.executions,last:null};
   r.referenceParent=owner.referenceParent;owner.referenceParent=r;
   hostMounts.add(r);owner.cleanup.add(()=>hostMounts.delete(r));
   adapter.validate(v[n.slot],{actor:a});
   owner.cleanup.add(()=>listeners.abort());owner.cleanup.add(()=>r.adapter?.dispose());
   r.adapter=adapter.create(el,(payload,receipt=null)=>{
     if(a.rendering||!owner.live||!el.isConnected||!a.live||!adapter.backgroundEvents&&nativeBlocked(el)||receipt&&!receipt.current())return false;
     try{const binding=n.event,captures=binding.captures.map(i=>r.v[i]);payload=typedLocal(a,payload,binding.payload);
       const admit=()=>admitInteraction(a,r,binding,payload,false,!!adapter.backgroundEvents);if(!admit())return false;
       a.rendering=true;let args;try{args=a.instance.events[binding.evaluator](payload,harden(captures));}finally{a.rendering=false;}
       const snapshot=localSnapshot([r.v[n.slot],captures]);
       return dispatch(a,binding.action,args,false,{scope:owner,admit,admissionOnly:!!receipt,admitted:receipt?.admitted,current:()=>owner.live&&el.isConnected&&(!receipt||receipt.current())&&localSnapshot([r.v[n.slot],binding.captures.map(i=>r.v[i])])===snapshot}).catch(e=>{setStatus(a,'Rejected: '+(e.code||'RUNTIME_ERROR'));return false;});
     }catch(e){setStatus(a,'Rejected: '+(e.code||'RUNTIME_ERROR'));return false;}
   },{signal:listeners.signal,configuration:op.provider.configuration,actor:a,site:n,owner,readCurrent:()=>currentViewInput(a,r),onDispose:release=>owner.cleanup.add(release)});
   update(a,r,v);return r;
 }
 if(n.kind==='text')return {n,lifetime:owner,live:true,el:document.createTextNode(String(v[n.slot]))};
 if(n.kind==='if'||n.kind==='each'||n.kind==='scope'||n.kind==='fragment'){
   if(n.kind==='scope'||n.kind==='fragment')scope=String(++scopeId);
   const r={n,lifetime:owner,live:true,start:document.createComment(n.kind+(n.name?':'+n.name:'')),end:document.createComment('/'+n.kind),children:[],rows:new Map(),branch:null,scope};
   const fragment=document.createDocumentFragment();fragment.append(r.start,r.end);
   if(n.kind==='scope'||n.kind==='fragment'){
     let child=v;if(n.slot!==undefined){r.instancePath=v[n.slot][0];child=v[n.slot][1];instance(a,r.instancePath);}
     referenceCollectAliases(a,r,child);
     r.children=n.children.map(n=>mount(a,n,child,scope,r.lifetime));r.end.before(...flat(r.children));
   }
   else update(a,r,v);return r;
 }
 const svg=['svg','g','circle','rect','line','path','text','polyline','polygon'].includes(n.tag);
 const el=svg?document.createElementNS('http://www.w3.org/2000/svg',n.tag):document.createElement(n.tag);
 const r={n,actor:a,lifetime:owner,el,live:true,children:[],v,scope,listeners:new AbortController(),executions:owner.executions};
 r.referenceParent=owner.referenceParent;owner.referenceParent=r;
 if(uix)nativeRecords.set(el,r);
 owner.cleanup.add(()=>r.listeners.abort());
 const listen=(name,fn)=>el.addEventListener(name,fn,{signal:r.listeners.signal});
 for(const [name,value]of Object.entries(n.attrs)){if(name.startsWith("drag:")||name==='autofocus'&&focusManaged(a)||nativeAttribute(el,name,value))continue;const scoped=['id','for','aria-labelledby','aria-describedby'].includes(name);el.setAttribute(name,scoped?value.split(/\s+/).map(id=>localId(a,id,scope)).join(' '):value);}
 if(n.tag==='button'&&!n.attrs.type)el.type='button';
 if(uix&&n.tag==='form')el.noValidate=true;
 installControl(a,r,listen,deliver);
 if(n.events.focuswithin){
   let within=false,reportedWithin=false,queued=false,revision=0,internalTask=null;
   const ownsFocus=()=>el.contains(document.activeElement)&&!recoveryTarget(document.activeElement)&&!nativeBlocked(document.activeElement);
   const cancelInternal=()=>{clearTimeout(internalTask);internalTask=null;};
   owner.cleanup.add(cancelInternal);
   r.focusPending=()=>internalTask!==null&&reportedWithin;
   r.focusCommitExit=()=>{if(!reportedWithin||ownsFocus())return;reportedWithin=false;within=false;revision++;queued=false;cancelInternal();deliver('focuswithin',{within:false},null,true);};
   r.focusDeferExit=()=>{cancelInternal();queued=false;const ticket=++revision;internalTask=setTimeout(()=>{internalTask=null;if(ticket!==revision||!r.live||!a.live||!el.isConnected)return;r.focusCommitExit();},0);};
   const changed=e=>{
     if(recoveryTarget(e.target)||recoveryTarget(e.relatedTarget)){within=ownsFocus();revision++;queued=false;cancelInternal();return;}
     if(nativeFocusDepth||dialogSyncing||a.rendering||!r.live||nativeBlocked(el)){within=ownsFocus();revision++;queued=false;cancelInternal();return;}
     // Native focus sequences may run a microtask checkpoint between focusout
     // and focusin. Recheck internal destinations in a task: a destination may
     // be removed or made inert before the native transfer actually finishes.
     if(e.type==='focusout'&&e.relatedTarget&&el.contains(e.relatedTarget)){
       r.focusDeferExit();return;
     }
     cancelInternal();
     if(queued)return;queued=true;const ticket=++revision;queueMicrotask(()=>{if(ticket!==revision)return;queued=false;if(!r.live||!a.live||!el.isConnected||nativeBlocked(el))return;
       const next=ownsFocus();if(next!==within){within=next;reportedWithin=next;deliver('focuswithin',{within:next});}
     });
   };
   listen('focusin',changed);listen('focusout',changed);
 }
 if(uix&&n.tag==='details'){
   r.details={expected:false};
   listen('toggle',e=>{if(el.open!==r.details.expected){r.details.expected=el.open;deliver('toggle',e);}});
 }
 installDialog(r,listen,deliver);
 installViewServices(a,r,deliver);
 installDrag(a,r,deliver);
 installActivation(a,r,listen,deliver);
 function deliver(event,e,activationContext=null,commitExit=false){
     const binding=n.events[event];if(!binding)return;
     if(recoveryTarget(e.target)||['focus','blur','pointerenter','pointerleave'].includes(event)&&recoveryTarget(e.relatedTarget))return;
     if(a.rendering||dialogSyncing||nativeFocusDepth||!r.live||!a.live||!el.isConnected)return;
     if(!commitExit&&nativeBlocked(el))return;
     if(activationContext&&!activationContext.current())return;
     if(uix&&el.readOnly&&['input','change'].includes(event))return;
     if(uix&&el.type==='radio'&&!el.checked&&['input','change'].includes(event))return;
     if(r.skippedInput===e)return;
     if(event==='submit')e.preventDefault();
     const nativeLinkClick=event==='click'&&r.nativeLink;
     if(nativeLinkClick){if(e.defaultPrevented)return;if(e.button!==0||e.altKey||e.ctrlKey||e.metaKey||e.shiftKey){if(virtualRouteLink()||!admitInteraction(a,r,binding,binding.reads_payload?typed(interactionPayload(event,e,el),binding.payload):null))e.preventDefault();return;}e.preventDefault();}
     let inspectionPayload;
     try{inspectionPayload=binding.reads_payload?typed(event==='activation'?e:interactionPayload(event,e,el),binding.payload):null;}catch{return;}
     const admit=()=>admitInteraction(a,r,binding,inspectionPayload,['input','change','textkeydown'].includes(event),commitExit);if(!admit())return;
     if(binding.policy){
       try{
         const policy=binding.policy,payload=typed(interactionPayload(event,e,el),binding.payload),captures=policy.captures.map(i=>r.v[i]);
         a.rendering=true;let flags;try{flags=a.instance.events[policy.evaluator](payload,harden(captures));}finally{a.rendering=false;a.nextInstances=null;}
         if(!Array.isArray(flags)||flags.length!==2||flags.some(v=>typeof v!=='boolean'))fail('UIX_EVENT_POLICY');
         if(!nativeComposing(el,e)){if(flags[0])e.preventDefault();if(flags[1])e.stopPropagation();}
       }catch{setStatus(a,'Rejected: UIX_EVENT_POLICY');return;}
     }
     if(['input','change'].includes(event)&&(controlStates.get(el)?.composing||e.isComposing))return;
     if(event==='submit'){e.preventDefault();if(uix){const summary=nativeFormValidation(el);if(summary.issues.length){setStatus(a,'Input rejected: UIX_VALIDATION');nativeValidationFocus(a,summary.first);deliver('invalid',summary);return;}}else if(!formReady(el)){setStatus(a,'Input rejected: INPUT_REJECTED');return;}}
     try{
       if(event==='pointerdown'&&el.setPointerCapture&&e.isTrusted)el.setPointerCapture(e.pointerId);
       const payload=binding.reads_payload?typed(event==='activation'?e:interactionPayload(event,e,el),binding.payload):null,captures=activationContext?.captures??binding.captures.map(i=>r.v[i]);
       a.rendering=true;let args;try{args=a.instance.events[binding.evaluator](payload,harden(captures));}finally{a.rendering=false;a.nextInstances=null;}
       const slots=activationContext?.slots??[...binding.captures,...(binding.policy?.captures||[])],snapshot=activationContext?.snapshot??localSnapshot(slots.map(i=>r.v[i]));
       dispatch(a,binding.action,args,false,{scope:r.lifetime,admit,current:()=>r.live&&el.isConnected&&(!activationContext||activationContext.current())&&localSnapshot(slots.map(i=>r.v[i]))===snapshot}).catch(e=>setStatus(a,'Rejected: '+(e.code||'RUNTIME_ERROR')));
     }catch(e){setStatus(a,'Rejected: '+(e.code||'RUNTIME_ERROR'));}
 }
 for(const [event,binding]of Object.entries(n.events)){
   if(event==='activation'||event==='cancel'||event==='drop'||event==='toggle'||event==='invalid'||event==='focuswithin'||event==='observe')continue;
   el.dataset.action=binding.action;listen(event==='textkeydown'?'keydown':event,e=>{try{deliver(event,e);}finally{if(event==='input')controlStates.get(el)?.finishInput?.();}});
 }
 function virtualRouteLink(){return typeof pnVirtualNavigation!=='undefined'&&pnVirtualNavigation&&Object.keys(n.dynamic).some(name=>name.startsWith('route:'));}
 if(n.tag==='a'){listen('auxclick',e=>{const binding=n.events.click;if(r.nativeLink&&binding&&(virtualRouteLink()||!admitInteraction(a,r,binding,binding.reads_payload?typed(interactionPayload('click',e,el),binding.payload):null)))e.preventDefault();});listen('contextmenu',e=>{if(virtualRouteLink())e.preventDefault();});}
 if(n.attrs['data-runtime-status']==='true')el.textContent=a.message;
 else{r.children=n.children.map(n=>mount(a,n,v,scope,r.lifetime));el.append(...flat(r.children));}
 update(a,r,v);return r;
 }catch(e){owner.dispose();throw e;}
}
function shape(parent,records){
 const expected=flat(records),portal=dragOverlaySlots.get(parent);if(portal?.parentElement===parent)expected.push(portal);const actual=[...parent.childNodes].filter(n=>!recoveryNodes.has(n));if(actual.length!==expected.length||expected.some((n,i)=>actual[i]!==n))fail('DOM_SHAPE_CHANGED');
 function inner(r){if(r.n.kind==='element'&&r.n.attrs['data-runtime-status']!=='true')shape(r.el,r.children);else if(!r.el)r.children.forEach(inner);}
 records.forEach(inner);
}
"#,$page) };
}
pub(crate) const SOURCE: &str = source!(
    "",
    r#"addEventListener('pageshow',e=>{if(e.persisted)location.reload();});
addEventListener('pagehide',()=>{for(const a of actors.values()){a.live=false;a.lifetime.dispose();for(const r of Object.values(a.resources)){r.generation++;r.controller?.abort();}for(const execution of a.executions)execution.abort();a.tree?.forEach(dispose);}});
"#
);
pub(crate) const EMBEDDED: &str =
    source!("pnDomPrefix+", "addEventListener('pagehide',pnDispose);\n");
