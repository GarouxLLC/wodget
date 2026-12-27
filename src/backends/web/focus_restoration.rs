//! Commit-only restoration adaptation around the shared pure priority table.
pub(crate) const SOURCE: &str = r#"
function focusManaged(a){return !!(a.config.references||a.config.scopeReferences);}
// ARIA may refer to a visible display:contents node, but browser focus requires
// a box. Keep semantic relationship visibility distinct from focus eligibility.
function focusPresentationEligible(el,facts){return facts.visible&&facts.enabled&&el.getClientRects().length>0;}
function focusHostEligible(a,el){
 if(!a.live||!el?.isConnected||!actorOwns(a,el)||typeof el.focus!=='function')return false;
 const r=nativeRecords.get(el);if(r&&(!r.live||!r.lifetime.live))return false;
 const modal=modalStack.findLast(r=>r.live&&r.el.isConnected&&r.el.open&&r.el.matches(':modal'))??null;
 const facts=referencePresentationReader()({el});return focusPresentationEligible(el,facts)&&(!modal||modal.el.contains(el));
}
function focusHostApply(a,el){
 if(!focusHostEligible(a,el))return false;
 nativeFocusDepth++;try{el.focus({preventScroll:true});return document.activeElement===el;}finally{nativeFocusDepth--;}
}
// Renderer-owned callbacks only. At most one initial and one restoration offer
// are retained per actor commit; newer nested services replace older offers.
function focusHostOffer(a,kind,resolve){
 if(!focusManaged(a)){const el=resolve();if(el)el.focus({preventScroll:true});return;}
 if(!a.live||a.focusPending||a.focusCommitting||a.focusRecovering||a.preparation?.recovering)return;
 const offer={resolve,revision:a.focusExplicitRevision};
 if(a.preparation){(a.preparation.focusOffers??={})[kind]=offer;return;}
 try{
   const current=document.activeElement;
   if(current!==document.body&&!actorOwns(a,current)&&current?.isConnected)return;
   const target=resolve();if(target)focusHostApply(a,target);
 }catch{if(a.root)a.root.dataset.referenceDiagnostic='host_focus_failed';}
}
function focusHostCandidate(a,offer,eligible){
 if(!offer||offer.revision!==a.focusExplicitRevision)return null;
 const target=offer.resolve(),r=target&&nativeRecords.get(target);return target&&(!r||r.live&&r.lifetime.live)&&actorOwns(a,target)&&eligible(target)?target:null;
}
function focusFallbackSnapshot(a,element){
 const fallbacks=[];if(!focusManaged(a)||!actorOwns(a,element))return fallbacks;
 const roots=new Set(actorRoots(a));
 for(let el=element,depth=0;el&&!roots.has(el)&&depth<__IFC_LIMIT_render_depth__;el=el.parentElement,depth++){
   const r=nativeRecords.get(el);if(r&&Object.hasOwn(r.n.dynamic,'focus-fallback'))fallbacks.push({record:r,value:r.v[r.n.dynamic['focus-fallback']]});
 }
 return fallbacks;
}
function focusRestore(a,snapshot,plan){
 if(!plan||!a.live)return;
 const mounted=plan.records.filter(r=>!r.focusMounted&&(Object.hasOwn(r.n.attrs,'autofocus')||r.n.attrs['focus-on-mount']==='true'));
 for(const r of plan.records)r.focusMounted=true;
 try{
   // Source requests own the same segment's focus, including a refusal. Never
   // redirect an explicit stale target through an automatic fallback.
   const explicit=!!(a.focusPending||a.focusCommitting);
   if(explicit)return;
   const modal=modalStack.findLast(r=>r.live&&r.el.isConnected&&r.el.open&&r.el.matches(':modal'))??null,read=referencePresentationReader();
   const eligible=el=>{
     if(!el||!el.isConnected||el===document.body||el===document.documentElement||typeof el.focus!=='function')return false;
     const facts=read({el});return focusPresentationEligible(el,facts)&&(!modal||modal.el.contains(el));
   };
   const current=document.activeElement,currentValid=eligible(current),retained=snapshot.owned&&actorOwns(a,snapshot.element)&&eligible(snapshot.element);
   // A fresh modal chooses its own marked initial target. An established modal
   // keeps its current target. Outside a modal, mount focus cannot steal a live
   // external target, even when this actor's old focused subtree disappeared.
   const external=currentValid&&!actorOwns(a,current),modalHeld=modal&&snapshot.modal===modal&&currentValid&&modal.el.contains(current);
   const mountedSet=new Set(mounted);
   const candidates=modal&&snapshot.modal!==modal?plan.records.filter(r=>mountedSet.has(r)||Object.hasOwn(r.n.attrs,'autofocus')&&modal.el.contains(r.el)):mounted;
   const autofocus=!external&&!modalHeld?candidates.find(r=>r.live&&r.lifetime.live&&actorOwns(a,r.el)&&eligible(r.el)):null;
   const offers=a.preparation?.focusOffers;
   const hostInitial=!external?focusHostCandidate(a,offers?.initial,eligible):null;
   const hostRestore=!currentValid?focusHostCandidate(a,offers?.restore,eligible):null;
   const fallbacks=[];
   if(snapshot.owned&&!currentValid&&!retained)for(const entry of snapshot.fallbacks){
     // A surviving declaration uses its newly committed value. A removed scope
     // keeps the captured fallback handle, whose own lifetime is checked below.
     const value=plan.fallbacks.has(entry.record)?plan.fallbacks.get(entry.record):entry.value;if(value===null)continue;
     let meta;try{meta=referenceMeta(a,value);}catch(error){if(error.code==='REFERENCE_RETIRED')continue;throw error;}
     const target=plan.candidate.aliases.get(meta)||meta,m=plan.candidate.mounted.get(target);
     if(m&&m.facts.node.live&&m.facts.node.lifetime.live&&actorOwns(a,m.facts.node.el)&&eligible(m.facts.node.el))fallbacks.push(m.facts.node.el);
   }
   const fallback=fallbacks[0]??null;
   // The actor root must not escape an active modal. Its owned modal root is
   // the last containment fallback in that case; another actor's modal blocks it.
   const roots=actorRoots(a),ownRoot=roots.find(r=>r.contains(snapshot.element))||a.root;
   const root=modal?(actorOwns(a,modal.el)?modal.el:null):ownRoot,rootValid=eligible(root);
   const choice=focusRestoreTable[(explicit?1:0)|(currentValid?2:0)|(snapshot.owned?4:0)|(retained?8:0)|(fallback?16:0)|(rootValid?32:0)|(autofocus?64:0)|(hostInitial?128:0)|(hostRestore?256:0)];
   const target=choice==='Autofocus'?autofocus.el:choice==='HostInitial'?hostInitial:choice==='HostRestore'?hostRestore:choice==='Retained'?snapshot.element:choice==='Fallback'?fallback:choice==='Root'?root:null;
   if(target){
     const attempts=choice==='Fallback'?[...fallbacks,...(rootValid?[root]:[])]:[target];
     // A browser may still refuse an eligible target. For automatic fallback
     // repair only, try the remaining bounded ancestor chain and then the root.
     for(const candidate of attempts){
       if((roots.includes(candidate)||choice==='Autofocus'&&autofocus.n.attrs['focus-on-mount']==='true')&&!candidate.hasAttribute('tabindex'))candidate.tabIndex=-1;
       candidate.focus({preventScroll:true});if(document.activeElement===candidate)break;
     }
   }
   if((choice==='Retained'||choice==='Keep'&&current===snapshot.element)&&selectionNeedsRepair(snapshot,snapshot.element,choice==='Retained')&&snapshot.selection&&snapshot.selection[0]!==null&&!controlStates.get(snapshot.element)?.composing)snapshot.element.setSelectionRange(...snapshot.selection);
 }catch{
   // Optional repair is not grounds to reject an otherwise committed view.
   // Do not fall back to an uninspected element after an inspection exception.
   if(a.root)a.root.dataset.referenceDiagnostic='focus_restoration_failed';
 }
}
"#;
