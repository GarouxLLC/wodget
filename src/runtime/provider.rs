//! Provider-neutral runtime composition. Admission installs inert material only;
//! each call creates a fresh instance after actor/grant/lifetime checks.
//! PN04/05 implement mounted injection and source delivery. PN06 extends the
//! internal broker with stream commit acknowledgement and admitted relay delivery.

const ADMISSION: &str = r#"
const pnMountedRoots=new WeakMap(),pnErrors=new WeakMap(),pnInstanceObjects=new WeakSet();let pnNavigationOwner=null;
function pnFault(code){const error=Object.assign(Error(code),{code});pnErrors.set(error,code);throw error;}
function pnObject(value,keys=null){
 if(value===null||typeof value!=='object'||Array.isArray(value))pnFault('PROTOCOL_ERROR');
 const prototype=Object.getPrototypeOf(value);if(prototype!==Object.prototype&&prototype!==null)pnFault('PROTOCOL_ERROR');
 const names=Reflect.ownKeys(value);if(names.length>__IFC_LIMIT_provider_plan_items__)pnFault('VALUE_REJECTED');
 if(names.some(k=>typeof k!=='string')||keys&&(keys.length!==names.length||keys.some(k=>!Object.hasOwn(value,k))))pnFault('PROTOCOL_ERROR');
 const out=Object.create(null);for(const key of names){const d=Object.getOwnPropertyDescriptor(value,key);if(!d||!Object.hasOwn(d,'value')||!d.enumerable)pnFault('PROTOCOL_ERROR');out[key]=d.value;}return out;
}
function pnMethods(value,keys){const out=pnObject(value,keys);if(keys.some(k=>typeof out[k]!=='function'))pnFault('PROTOCOL_ERROR');return Object.freeze(out);}
function pnInstance(value,keys){const methods=pnMethods(value,keys);if(pnInstanceObjects.has(value))pnFault('PROTOCOL_ERROR');pnInstanceObjects.add(value);return methods;}
async function pnDigest(value){const bytes=new TextEncoder().encode(value);return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)),b=>b.toString(16).padStart(2,'0')).join('');}
function pnSnapshot(value){
 const s=pnObject(value,['principal','tenant','generation','status']);
 for(const v of [s.principal,s.generation,...(s.tenant===null?[]:[s.tenant])])if(typeof v!=='string'||!v.length||!v.isWellFormed()||new TextEncoder().encode(v).length>__IFC_LIMIT_provider_session_text_bytes__||/[\u0000-\u001f\u007f-\u009f]/u.test(v))pnFault('PROTOCOL_ERROR');
 if(!['active','paused','retired'].includes(s.status))pnFault('PROTOCOL_ERROR');return Object.freeze(s);
}
function pnContinues(a,b){return a.status==='active'&&a.status===b.status&&a.principal===b.principal&&a.tenant===b.tenant&&a.generation===b.generation;}
function pnNavigationState(value){
 if(value===null)return null;const state=pnObject(value,['interfaceSession','position']);
 if(typeof state.interfaceSession!=='string'||!/^[0-9a-f-]{36}$/.test(state.interfaceSession)||!Number.isSafeInteger(state.position)||state.position<0)pnFault('PROTOCOL_ERROR');return Object.freeze(state);
}
function pnNavigationSnapshot(value){
 const snapshot=pnObject(value,['pathname','search','state']);
 if(typeof snapshot.pathname!=='string'||typeof snapshot.search!=='string'||!snapshot.pathname.isWellFormed()||!snapshot.search.isWellFormed()||!snapshot.pathname.startsWith('/')||snapshot.pathname.startsWith('//')||/[?#\\\u0000-\u001f\u007f-\u009f]/u.test(snapshot.pathname)||snapshot.search!==''&&!snapshot.search.startsWith('?')||/[#\u0000-\u001f\u007f-\u009f]/u.test(snapshot.search))pnFault('PROTOCOL_ERROR');
 snapshot.state=pnNavigationState(snapshot.state);return Object.freeze(snapshot);
}
async function pnAdmit(metadata,environment,program){
 const env=pnObject(environment);pnObject(env,['bindings','plans','session','signal','approved_environment',...['credentials','navigation','transport','presentation'].filter(k=>Object.hasOwn(env,k))]);
 // This is a fixed trusted-document ABI assertion, never actor/flow policy.
 // Snapshot it before any provider factory or actor can observe the document.
 if(program.presentation){
  const required=pnObject(program.presentation,['profile','scope']);
  if(required.profile!=='trusted-document-v1'||required.scope!=='document'||!program.features.required_features.includes('UIX-02.trusted-document-host'))pnFault('UIX_PROFILE');
  if(!Object.hasOwn(env,'presentation'))pnFault('CAP_DENIED');
  const supplied=pnObject(env.presentation,['profile']);
  if(supplied.profile!==required.profile)pnFault('CAP_DENIED');
 }else if(Object.hasOwn(env,'presentation'))pnFault('CAP_DENIED');
 // Trusted host IO stays private. Snapshot before awaiting admission or running
 // factories; replacing a host property later cannot swap an installed callback.
 let transportFetch;if(Object.hasOwn(env,'transport'))transportFetch=pnMethods(env.transport,['fetch']).fetch;
 else{const nativeFetch=globalThis.fetch;transportFetch=(url,options)=>Reflect.apply(nativeFetch,globalThis,[url,options]);}
 const navigationHost=Object.hasOwn(env,'navigation')&&typeof env.navigation!=='boolean'?pnMethods(env.navigation,['read','push','replace','go','subscribe']):null;
 if(program.navigation&&env.navigation!==true&&!navigationHost)pnFault('CAP_DENIED');
 const approval=pnObject(env.approved_environment,['approval_digest']);
 if(approval.approval_digest!==metadata.approval_digest)pnFault('CAP_DENIED');
 if(!(env.signal instanceof AbortSignal)||env.signal.aborted)pnFault('CANCELLED');
 const session=env.session===null?null:pnMethods(env.session,['read','subscribe']);
 const supplied=pnObject(env.bindings),plans=pnObject(env.plans),suppliedCredentials=pnObject(env.credentials??{}),credentials=new Map(),installed=new Map(),checkedPlans=new Map();let planBytes=0;
 if(Object.keys(plans).length>__IFC_LIMIT_provider_invocations__)pnFault('VALUE_REJECTED');
 if(Object.keys(supplied).length!==Object.values(metadata.bindings).filter(b=>b.delivery==='runtime').length)pnFault('CAP_DENIED');
 let sourceBytes=0;
 for(const [id,manifest]of Object.entries(metadata.bindings)){
  /*__PN_STATIC_TRUST__*/
  if(manifest.delivery==='bundled'){
   if(Object.hasOwn(supplied,id)||!Object.hasOwn(pnBundled,id)||pnBundled[id].source_digest!==manifest.source_digest)pnFault('CAP_DENIED');
   if(manifest.trust==='trusted_host'){const producer=pnBundled[id].factory;installed.set(id,{create:args=>Reflect.apply(pnMethods(producer(),['create']).create,undefined,[args]),manifest});continue;}
  }else if(!Object.hasOwn(supplied,id))pnFault('CAP_DENIED');
  if(manifest.delivery==='runtime'&&manifest.trust==='trusted_host'){
   const implementation=pnObject(supplied[id],['implementation_digest','factory']);if(implementation.implementation_digest!==manifest.implementation_digest)pnFault('CAP_DENIED');
   installed.set(id,{create:pnMethods(implementation.factory,['create']).create,manifest});continue;
  }
  if(manifest.trust!=='confined_adapter')pnFault('PN_UNSUPPORTED');
  const implementation=manifest.delivery==='bundled'?pnBundled[id]:pnObject(supplied[id],['implementation_digest','source']);
  if(manifest.delivery==='runtime'&&implementation.implementation_digest!==manifest.implementation_digest)pnFault('CAP_DENIED');
  const source=implementation.source;
  if(typeof source!=='string')pnFault('PROTOCOL_ERROR');
  if(source.length>__IFC_LIMIT_provider_source_bytes__)pnFault('VALUE_REJECTED');
  if(!source.isWellFormed()||!source.trim()||source.includes('\0'))pnFault('PROTOCOL_ERROR');
  const length=new TextEncoder().encode(source).length;sourceBytes+=length;if(length>__IFC_LIMIT_provider_source_bytes__||sourceBytes>__IFC_LIMIT_provider_material_bytes__)pnFault('VALUE_REJECTED');
  if(await pnDigest(source)!==manifest.source_digest)pnFault('CAP_DENIED');
  /*__PN_CONFINED_INSTANCE__*/
 }
 for(const resolution of Object.values(metadata.resolutions)){
  const manifest=metadata.bindings[resolution.binding],exported=manifest.exports[resolution.export];
  // Session lifetime affects availability of every call, including calls that
  // never read the Boolean facet. It must therefore occur in the checked graph.
  if(session&&!Object.hasOwn(exported.ports,'pn.session'))pnFault('CAP_DENIED');
  for(const [name,port]of Object.entries(exported.ports)){
   if(!['identity','completion','session','clock','transport'].includes(port.family))pnFault('PN_UNSUPPORTED');
   if(!Object.hasOwn(plans,port.plan_digest))pnFault('CAP_DENIED');
   let plan=checkedPlans.get(port.plan_digest);
   if(!plan){
    const {value,canonical}=pnPlan(plans[port.plan_digest]);plan=value;
    planBytes+=new TextEncoder().encode(canonical).length;if(planBytes>__IFC_LIMIT_provider_material_bytes__)pnFault('VALUE_REJECTED');
    if(await pnDigest(canonical)!==port.plan_digest)pnFault('CAP_DENIED');
    checkedPlans.set(port.plan_digest,Object.freeze(plan));
    if(plan.family==='transport'&&Object.keys(plan.transport.credential_headers).length){
     if(!Object.hasOwn(suppliedCredentials,port.plan_digest))pnFault('CAP_DENIED');
     const values=pnObject(suppliedCredentials[port.plan_digest],Object.keys(plan.transport.credential_headers));
     for(const [key,value]of Object.entries(values))if(!pnHeaderValue(value)||value.length>plan.transport.credential_headers[key])pnFault('CAP_DENIED');
     credentials.set(port.plan_digest,Object.freeze(values));
    }
   }
   const family={identity:'invocation',completion:'invocation',session:'session',clock:'clock',transport:'transport'}[port.family];
   if(plan.transport?.stream&&metadata.contracts[exported.contract_digest].operations[exported.operation].kind!=='stream')pnFault('CAP_DENIED');
   if(port.audience!==plan.audience||port.destination!==plan.destination||family!==plan.family||family!=='transport'&&(port.direction!=='ingress'||name!=='pn.'+port.family))pnFault('CAP_DENIED');
  }
 }
 if(Object.keys(plans).length!==checkedPlans.size)pnFault('CAP_DENIED');
 if(Object.keys(suppliedCredentials).length!==credentials.size)pnFault('CAP_DENIED');
 const snapshot=session?pnSnapshot(session.read()):null;
 if(snapshot&&snapshot.status!=='active')pnFault('AUTH_REQUIRED');
 if(env.signal.aborted)pnFault('CANCELLED');
 const storageScope=snapshot?await pnDigest(JSON.stringify([snapshot.principal,snapshot.tenant,snapshot.generation])):'anonymous';
 if(env.signal.aborted)pnFault('CANCELLED');
 const navigationSnapshot=program.navigation&&navigationHost?pnNavigationSnapshot(Reflect.apply(navigationHost.read,undefined,[])):null;
 return {installed,plans:checkedPlans,credentials,transportFetch,navigationHost,navigationSnapshot,signal:env.signal,session,snapshot,storageScope};
}
"#;

pub(crate) const MOUNT: &str = r#"
if(!(root instanceof HTMLElement)||!root.isConnected||root.childNodes.length||pnMountedRoots.has(root)||program.navigation&&pnNavigationOwner!==null)pnFault('PN_ROOT');
const fail=pnFault,reservation=Object.freeze({});pnMountedRoots.set(root,reservation);let admitted;
if(program.navigation)pnNavigationOwner=reservation;
try{admitted=await pnAdmit(metadata,environment,program);if(!root.isConnected||root.childNodes.length)fail('PN_ROOT');}
catch(error){if(pnMountedRoots.get(root)===reservation)pnMountedRoots.delete(root);if(pnNavigationOwner===reservation)pnNavigationOwner=null;throw error;}
// No factories, actor surfaces or runtime modules run before complete admission.
const owned=new AbortController(),staticExecution=false,pnDomPrefix='pn-'+crypto.randomUUID()+'-',pnNavigation=program.navigation;
const addEventListener=(type,listener,options={})=>{if(typeof options==='boolean')options={capture:options};window.addEventListener(type,listener,{...options,signal:options.signal?AbortSignal.any([owned.signal,options.signal]):owned.signal});};
const removeEventListener=(...args)=>window.removeEventListener(...args);
"#;

pub(crate) const LIFETIME: &str = r#"
let pnRetired=false,pnSessionSubscription=null;const pnInvocations=new Set(),pnActorCounts=new WeakMap(),pnPreferenceKeys=new Set(),pnStorageScope=admitted.storageScope;
let pnNavigationSubscription=null,pnNavigationValue=admitted.navigationSnapshot,pnNavigationListener=null,pnNavigationQueued=false;const pnNavigationEvents=[];
const pnTransportLimit=1073741824;let pnTransportBytes=0,pnCompleteTransportBytes=0;
const pnLateReceiptMs=__IFC_LIMIT_provider_dispose_ms__;
function pnChargeTransport(bytes,complete=false){const next=(complete?pnCompleteTransportBytes:pnTransportBytes)+bytes;if(!Number.isSafeInteger(bytes)||!Number.isSafeInteger(next)||next<0||!complete&&next>pnTransportLimit)pnFault('VALUE_REJECTED');if(complete)pnCompleteTransportBytes=next;else pnTransportBytes=next;}
function pnDispose(){
 if(pnRetired)return;pnRetired=true;owned.abort();admitted.signal.removeEventListener('abort',pnDispose);
 const subscription=pnSessionSubscription;pnSessionSubscription=null;try{subscription?.dispose();}catch{}
 const navigationSubscription=pnNavigationSubscription;pnNavigationSubscription=null;pnNavigationListener=null;pnNavigationEvents.length=0;try{navigationSubscription?.dispose();}catch{}
 if(admitted.snapshot)for(const key of pnPreferenceKeys){try{sessionStorage.removeItem(key);}catch{}}pnPreferenceKeys.clear();
 for(const invocation of [...pnInvocations])invocation.cancel();
 for(const actor of actors.values()){actor.live=false;try{actor.lifetime.dispose();}catch{}}
 actors.clear();root.replaceChildren();root.dataset.ready='false';
 if(pnMountedRoots.get(root)===reservation)pnMountedRoots.delete(root);
 if(pnNavigationOwner===reservation)pnNavigationOwner=null;
}
admitted.signal.addEventListener('abort',pnDispose,{once:true});
if(admitted.signal.aborted){pnDispose();fail('CANCELLED');}
function pnNavigationIO(name,args){
 if(pnRetired)fail('CANCELLED');try{const result=Reflect.apply(admitted.navigationHost[name],undefined,args);if(pnRetired)fail('CANCELLED');if(result!==undefined)fail('PROTOCOL_ERROR');}catch(error){pnDispose();throw error;}
}
function pnReadNavigation(){
 if(pnRetired)fail('CANCELLED');try{const value=pnNavigationSnapshot(Reflect.apply(admitted.navigationHost.read,undefined,[]));if(pnRetired)fail('CANCELLED');return value;}catch(error){pnDispose();throw error;}
}
function pnActivateNavigation(){
 if(!pnNavigation||!admitted.navigationHost)return;
 // Notifications only wake the runtime. Coalesce bursts and reread the current
 // host cursor: a delayed notification is never an authoritative old location.
 const drain=()=>{if(pnRetired||!pnNavigationListener){pnNavigationQueued=false;return;}if(!pnNavigationEvents.length){pnNavigationQueued=false;return;}pnNavigationEvents.length=0;try{pnNavigationValue=pnReadNavigation();pnNavigationListener({state:pnNavigationValue.state});}catch{pnDispose();}pnNavigationQueued=false;if(pnNavigationEvents.length&&!pnRetired){pnNavigationQueued=true;queueMicrotask(drain);}};
 const changed=value=>{if(pnRetired)return;try{const snapshot=pnNavigationSnapshot(value);if(!pnNavigationListener){pnNavigationValue=snapshot;return;}pnNavigationEvents.length=0;pnNavigationEvents.push(snapshot);if(!pnNavigationQueued){pnNavigationQueued=true;queueMicrotask(drain);}}catch{pnDispose();}};
 const raw=Reflect.apply(admitted.navigationHost.subscribe,undefined,[changed]),subscription=pnMethods(raw,['dispose']);
 if(pnRetired){try{Reflect.apply(subscription.dispose,undefined,[]);}catch{}fail('CANCELLED');}
 pnNavigationSubscription=Object.freeze({dispose:()=>Reflect.apply(subscription.dispose,undefined,[])});
 // Observe changes between initial admission and subscription without treating
 // an initial notification as a user traversal.
 pnNavigationValue=pnReadNavigation();
}
function pnActivateSession(){
 pnActivateNavigation();
 if(!admitted.session)return;
 const changed=value=>{if(pnRetired)return;try{if(!pnContinues(admitted.snapshot,pnSnapshot(value)))pnDispose();}catch{pnDispose();}};
 const raw=admitted.session.subscribe(changed);
 const subscription=pnMethods(raw,['dispose']);
 if(pnRetired){try{subscription.dispose();}catch{}fail('CANCELLED');}
 pnSessionSubscription=subscription;
 // Close the read/subscribe race; notifications during subscribe are already
 // active. No provider factory or actor has executed at this point.
 changed(admitted.session.read());if(pnRetired)fail('CANCELLED');
}
"#;

pub(crate) const SESSION: &str = r#"
// Anonymous mounting has no authentication IO or automatic error-driven renewal.
function sessionResourceFailed(){ }
"#;

pub(crate) const BROKER: &str = r#"
function operation(a,name,kind){
 const policy=program.policy.actors[a.config.name],op=program.policy.operations[name];
 if(!a.config.uses.includes(name)||!policy.uses.includes(name)||!op||op.kind!==kind)fail('CAP_DENIED');
 return {...op,name,actor:a.config.name,provider:program.providers[name]};
}
async function request(op,arg,signal,onItem=null,evidence={dispatched:false,refused:false},context=null){
 if(!context||context.actor!==actors.get(op.actor)||!context.actor.config.uses.includes(op.name)||!program.policy.actors[op.actor].uses.includes(op.name))fail('CAP_DENIED');
 if(pnRetired||signal.aborted||!context.live())fail('CANCELLED');
 if(op.provider.transport==='host'){
  evidence.dispatched=true;const check=value=>typedLocal(context.actor,value,op.output);
  const value=await host.request(op,arg,signal,onItem?(item=>{if(!context.live()||signal.aborted||pnRetired)fail('CANCELLED');return onItem(check(item));}):null,evidence,context);
  if(!context.live()||signal.aborted||pnRetired)fail('CANCELLED');return op.kind==='stream'?null:check(value);
 }
 const streaming=op.kind==='stream';
 if(op.provider.transport!=='neutral'||streaming&&typeof onItem!=='function'||!streaming&&onItem)fail('CAP_DENIED');
 evidence.pnSettled=true;
 if(pnInvocations.size>=__IFC_LIMIT_provider_invocations__||(pnActorCounts.get(context.actor)||0)>=__IFC_LIMIT_provider_actor_invocations__)fail('VALUE_REJECTED');
 const resolution=metadata.resolutions[op.name];if(!resolution)fail('CAP_DENIED');
 const installed=admitted.installed.get(resolution.binding),exported=installed.manifest.exports[resolution.export];
 const contract=metadata.contracts[exported.contract_digest],signature=contract.operations[exported.operation],codec=pnCodec(contract,signature.limits,pnFault);
 let input=codec.encode(signature.input,arg);arg=null;
 evidence.pnSettled=false;
 let instance=null,transport=null,disposed=false,terminal=false,cancelled=false,resolve,reject,pendingItem=null,streamBytes=0,streamItems=0,lateReceipt=null,lateTimer=null,lateDeadline=0,slotClosed=false;
 const pending=new Promise((yes,no)=>{resolve=yes;reject=no;}),listeners=new Set();
 const invocation={actor:context.actor,cancel:()=>{if(terminal)closeLate();else finish(null,'CANCELLED');}};
 const live=()=>!pnRetired&&!signal.aborted&&!terminal&&context?.actor.live&&context.live();
 function dispose(){
  if(disposed||!instance)return;disposed=true;const dispose=instance.dispose;instance=null;
  try{const result=dispose();if(result!==undefined){let timer=setTimeout(()=>{},__IFC_LIMIT_provider_dispose_ms__);Promise.prototype.then.call(result,()=>{clearTimeout(timer);timer=null;},()=>{clearTimeout(timer);timer=null;});}}catch{}
 }
 function releaseSlot(){if(slotClosed)return;slotClosed=true;pnInvocations.delete(invocation);const count=pnActorCounts.get(invocation.actor)-1;if(count)pnActorCounts.set(invocation.actor,count);else pnActorCounts.delete(invocation.actor);invocation.actor=null;}
 function closeLate(){if(lateTimer!==null)clearTimeout(lateTimer);lateTimer=null;lateReceipt?.dispose();lateReceipt=null;releaseSlot();}
 function lateValue(value){try{if(!pnRetired&&performance.now()<=lateDeadline&&lateReceipt?.verify('ok',null,value)==='applied')mutationAccepted(op,value,true);}catch{}finally{closeLate();}}
 function lateCompletion(raw){try{const offer=pnObject(raw,['tag','value']);if(offer.tag!=='ok')fail('PROTOCOL_ERROR');lateValue(codec.decode(signature.output,offer.value));}catch{closeLate();}}
 function cleanup(){signal.removeEventListener('abort',invocation.cancel);transport?.dispose();if(!lateReceipt)releaseSlot();input=null;context=null;listeners.clear();dispose();}
 function finish(value,code=null){
  if(terminal)return;
  if(code===null&&!live())code='CANCELLED';
  if(code==='CANCELLED'&&op.kind==='mutation'&&pnLateReceiptAllowed(op)){lateReceipt=transport?.takeReceipt()||null;if(lateReceipt){lateDeadline=performance.now()+pnLateReceiptMs;lateTimer=setTimeout(closeLate,pnLateReceiptMs);}}
  terminal=true;if(code==='CANCELLED')cancelled=true;
  evidence.pnSettled=code!=='CANCELLED';
  if(pendingItem){const item=pendingItem;pendingItem=null;item.release();item.reject(Object.assign(Error(code||'PROTOCOL_ERROR'),{code:code||'PROTOCOL_ERROR'}));}
  // Facets are retired before any callback/disposer, including callbacks that
  // synchronously attempt another issue. Unexpected cleanup failures stay host-only.
  if(cancelled)for(const listener of [...listeners]){try{listener();}catch{}}
  cleanup();const settle=code?reject:resolve;resolve=null;reject=null;settle(code?Object.assign(Error(code),{code}):value);
 }
 function emit(raw){
  let yes,no;const result=new Promise((resolve,reject)=>{yes=resolve;no=reject;});result.catch(()=>{});
  if(terminal||!live()){if(!terminal)finish(null,'CANCELLED');no(Object.assign(Error('CANCELLED'),{code:'CANCELLED'}));return result;}
  if(pendingItem){finish(null,'PROTOCOL_ERROR');no(Object.assign(Error('PROTOCOL_ERROR'),{code:'PROTOCOL_ERROR'}));return result;}
  // Reserve before codec inspection: confined Proxy traps may re-enter emit.
  let retained=0;const item={resolve:yes,reject:no,value:null,release(){if(retained){pnChargeTransport(-retained);retained=0;}this.value=null;}};pendingItem=item;
  try{
   const frame=codec.decodeFrame(signature.output,raw);
   if(terminal||pendingItem!==item)return result;
   if(++streamItems>signature.limits.items||(streamBytes+=frame.bytes)>signature.limits.bytes)fail('VALUE_REJECTED');
   pnChargeTransport(frame.bytes*8);retained=frame.bytes*8;item.value=frame.value;
   // A separate staged turn exposes pending-emission misuse without trying to
   // infer whether the provider awaited its Promise.
   queueMicrotask(()=>queueMicrotask(()=>{
    if(terminal||pendingItem!==item)return;
    if(!live()){finish(null,'CANCELLED');return;}
    try{
     const delivered=onItem(item.value,()=>{
      // onItem checked the generation immediately before its synchronous commit.
      // Re-running the scheduler here could retire a just-committed item before
      // acknowledging it. Publication and acknowledgement are one transition.
      if(terminal||pendingItem!==item)fail('CANCELLED');
      pendingItem=null;item.resolve();
     });
     Promise.resolve(delivered).then(()=>{if(pendingItem===item)finish(null,'PROTOCOL_ERROR');},error=>{if(!terminal)finish(null,pnErrors.get(error)==='VALUE_REJECTED'?'VALUE_REJECTED':'PROTOCOL_ERROR');}).finally(()=>item.release());
    }catch(error){if(!terminal)finish(null,pnErrors.get(error)==='VALUE_REJECTED'?'VALUE_REJECTED':'PROTOCOL_ERROR');item.release();}
   }));
  }catch(error){if(!terminal)finish(null,pnErrors.get(error)==='VALUE_REJECTED'?'VALUE_REJECTED':'PROTOCOL_ERROR');}
  return result;
 }
 const cancel=Object.freeze({get cancelled(){return cancelled;},on(listener){if(typeof listener!=='function'||terminal)fail('CAP_DENIED');if(listeners.size>=__IFC_LIMIT_provider_cancel_listeners__)fail('VALUE_REJECTED');listeners.add(listener);return Object.freeze({dispose:()=>listeners.delete(listener)});}});
 const facets=Object.create(null);
 const transportPort=Object.values(exported.ports).find(p=>p.family==='transport');
 if(transportPort){const plan=admitted.plans.get(transportPort.plan_digest),complete=plan.schema_version===2&&!plan.transport.stream;transport=pnTransport(plan,admitted.credentials.get(transportPort.plan_digest)||Object.freeze({}),admitted.transportFetch,signal,live,()=>{evidence.dispatched=true;},code=>finish(null,code),bytes=>pnChargeTransport(bytes,complete),()=>pendingItem!==null);facets.transport=transport.facet;}
 if(Object.hasOwn(exported.ports,'pn.session'))facets.session=Object.freeze({active:()=>{if(!live())fail('CANCELLED');return admitted.snapshot===null||admitted.snapshot.status==='active';}});
 if(Object.hasOwn(exported.ports,'pn.clock'))facets.clock=Object.freeze({now:()=>{if(!live())fail('CANCELLED');return Date.now();}});
 const invocationContext=Object.freeze({invocation_id:crypto.randomUUID(),cancel,endowments:Object.freeze(facets)});
 pnInvocations.add(invocation);pnActorCounts.set(context.actor,(pnActorCounts.get(context.actor)||0)+1);signal.addEventListener('abort',invocation.cancel,{once:true});
 try{
  if(!live())finish(null,'CANCELLED');
  else{
   const raw=Reflect.apply(installed.create,undefined,[Object.freeze({export_id:resolution.export,configuration:installed.manifest.configuration.value})]);
   try{instance=pnInstance(raw,[streaming?'subscribe':'invoke','dispose']);}
   catch(error){try{Promise.prototype.then.call(raw,()=>{},()=>{});}catch{}throw error;}
   if(!live()){finish(null,'CANCELLED');dispose();}
   else{
    // A declared transport plan requires all effects through its one-shot facet
    // (a trusted-host conformance obligation). Without such a plan, opaque
    // trusted mutations may dispatch before their Promise returns.
    if(op.kind==='mutation'&&!transportPort&&installed.manifest.trust==='trusted_host')evidence.dispatched=true;
    const result=streaming?instance.subscribe(input,invocationContext,Object.freeze(emit)):instance.invoke(input,invocationContext);input=null;
    Promise.prototype.then.call(result,completion=>{
     if(terminal){if(lateReceipt)lateCompletion(completion);return;}
     try{
      if(pendingItem){finish(null,'PROTOCOL_ERROR');return;}
      const offer=pnObject(completion);
      if(streaming&&offer.tag==='end'){pnObject(offer,['tag']);transport?.verify('end',null,null);finish(null);}
      else if(!streaming&&offer.tag==='ok'){pnObject(offer,['tag','value']);const value=codec.decode(signature.output,offer.value);if(terminal){if(lateReceipt)lateValue(value);return;}if(transport?.verify('ok',null,value)==='not_applied')evidence.refused=true;if(!live()){finish(null,'CANCELLED');if(lateReceipt)lateValue(value);}else{if(op.kind==='mutation')mutationAccepted(op,value);finish(value);}}
      else if(offer.tag==='failed'){
       pnObject(offer,['tag','code']);if(typeof offer.code!=='string'||!Object.hasOwn(pnFailureCodes,offer.code))fail('PROTOCOL_ERROR');if(transport?.verify('failed',offer.code,null)==='not_applied')evidence.refused=true;finish(null,pnFailureCodes[offer.code]);
      }else fail('PROTOCOL_ERROR');
     }catch(error){finish(null,pnErrors.get(error)==='VALUE_REJECTED'?'VALUE_REJECTED':'PROTOCOL_ERROR');}
    },()=>{if(terminal)closeLate();else finish(null,'PROTOCOL_ERROR');});
   }
  }
 }catch{finish(null,'PROTOCOL_ERROR');dispose();}
 return await pending;
}
"#;

/// Profile selection is compiler-owned, never a mount environment override.
pub(crate) fn admission_source(static_execution: bool) -> String {
    ADMISSION
        .replace(
            "/*__PN_STATIC_TRUST__*/",
            if static_execution {
                "if(manifest.trust!=='trusted_host')pnFault('PN_UNSUPPORTED');"
            } else {
                ""
            },
        )
        .replace(
            "/*__PN_CONFINED_INSTANCE__*/",
            if static_execution {
                "pnFault('PN_UNSUPPORTED');"
            } else {
                CONFINED_INSTANCE
            },
        )
}
const CONFINED_INSTANCE: &str = r#"installed.set(id,{create:args=>{const compartment=new Compartment({});const factory=pnMethods(compartment.evaluate('('+source+'\n)'),['create']);return Reflect.apply(factory.create,undefined,[args]);},manifest});"#;
