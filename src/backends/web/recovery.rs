//! Actor view failure presentation and lifetime replacement. No actor-facing port.
pub(crate) const SOURCE: &str = r#"
const recoveryNodes=new WeakSet(),degradedActors=new Set();
let recoveryResize=null;
function recoveryTarget(node){for(let el=node?.nodeType===1?node:node?.parentElement;el;el=el.parentElement)if(recoveryNodes.has(el))return true;return false;}
function recoveryStyle(el,values){for(const [name,value]of Object.entries(values))el.style.setProperty(name,value,'important');}
function clearRecovery(a){
 degradedActors.delete(a);a.degraded=false;a.suppressedInteraction=false;
 if(!degradedActors.size){recoveryResize?.disconnect();recoveryResize=null;}
 for(const notice of a.recoveryNotices||[])notice.el.remove();a.recoveryNotices=[];
 if(a.root){delete a.root.dataset.runtimeError;delete a.root.dataset.recoveryBinding;
 delete a.root.dataset.recoveryDiagnostic;}
}
function recoveryNotice(a){
 const notice=hostNotice('Reload section',()=>reloadActor(a));updateRecoveryText(a,notice);return notice;
}
function hostNotice(label,onClick){
 const el=document.createElement('div');el.dataset.ifcRuntimeError='true';recoveryNodes.add(el);
 recoveryStyle(el,{all:'initial',display:'block','box-sizing':'border-box',margin:'0',padding:'0',border:'0','z-index':'2147483646','pointer-events':'auto',visibility:'visible',opacity:'1',transform:'none'});
 const shadow=el.attachShadow({mode:'open'}),box=document.createElement('div'),status=document.createElement('p'),button=document.createElement('button');
 recoveryStyle(box,{display:'block','box-sizing':'border-box',background:'#fff4cc',color:'#201900',border:'2px solid #765500',padding:'8px',font:'14px/1.4 system-ui,sans-serif','overflow-wrap':'anywhere'});
 status.setAttribute('role','status');status.setAttribute('aria-live','polite');status.style.margin='0 0 6px';
 button.type='button';button.textContent=label;recoveryStyle(button,{display:'inline-block',font:'inherit',color:'#201900',background:'#fff',border:'1px solid #765500',padding:'4px 8px',cursor:'pointer'});
 box.append(status,button);shadow.append(box);
 // Host-only controls never bubble into actor delegates or native policies.
 for(const name of ['click','pointerdown','pointerup','keydown','keyup','input','change','focusin','focusout'])el.addEventListener(name,e=>e.stopPropagation());
 button.addEventListener('click',onClick);
 return {el,status,button};
}
function updateRecoveryText(a,notice){notice.status.textContent=notice.blocked?'':'Unable to display this section ('+a.recoveryCode+').'+(a.suppressedInteraction?' Some controls in this section are unavailable':'');}
function recoveryBounds(target){
 const rect=target.getBoundingClientRect();if(rect.width>0&&rect.height>0)return rect;
 // Out-of-flow author content can remain visible inside a zero-height actor
 // root. Use its owned visible boxes without adding any document-flow extent.
 let result=null,work=0;for(const el of target.querySelectorAll('*')){if(++work>__IFC_LIMIT_render_inspection_work__)break;if(recoveryTarget(el)||!el.getClientRects().length||getComputedStyle(el).visibility!=='visible')continue;const r=el.getBoundingClientRect();if(r.width<=0||r.height<=0)continue;recoveryResize?.observe(el);result=result?{left:Math.min(result.left,r.left),top:Math.min(result.top,r.top),right:Math.max(result.right,r.right),bottom:Math.max(result.bottom,r.bottom)}:{left:r.left,top:r.top,right:r.right,bottom:r.bottom};}
 // A display:contents root may own only text and therefore no element box.
 if(!result&&work<=__IFC_LIMIT_render_inspection_work__&&getComputedStyle(target).visibility==='visible'){const range=document.createRange();range.selectNodeContents(target);const text=range.getBoundingClientRect();if(text.width>0&&text.height>0)result=text;}
 return result||rect;
}
function positionRecovery(a,notice,target,retained){
 if(!retained){recoveryStyle(notice.el,{position:'static',width:'auto','max-height':'none',overflow:'visible'});return;}
 const rect=recoveryBounds(target);
 const left=Math.max(0,rect.left),top=Math.max(0,rect.top),width=Math.min(innerWidth,rect.right)-left,height=Math.min(innerHeight,rect.bottom)-top;
 if(width<=0||height<=0){recoveryStyle(notice.el,{position:'fixed',width:'0px',height:'0px',overflow:'hidden',visibility:'hidden','pointer-events':'none'});return;}
 recoveryStyle(notice.el,{visibility:'visible','pointer-events':'auto'});
 // Fixed positioning can be relative to a transformed host ancestor. Calibrate
 // its affine basis without contributing a box to document flow, then cancel
 // that basis so the notice uses the actor's viewport rectangle.
 recoveryStyle(notice.el,{position:'fixed',left:'0px',top:'0px',width:'0px',height:'0px',transform:'none','transform-origin':'0 0',overflow:'hidden'});
 const origin=notice.el.getBoundingClientRect();notice.el.style.setProperty('left','1px','important');const x=notice.el.getBoundingClientRect();notice.el.style.setProperty('left','0px','important');notice.el.style.setProperty('top','1px','important');const y=notice.el.getBoundingClientRect();
 const aa=x.left-origin.left,bb=x.top-origin.top,cc=y.left-origin.left,dd=y.top-origin.top,det=aa*dd-bb*cc,dx=left-origin.left,dy=top-origin.top;
 const affine=Number.isFinite(det)&&Math.abs(det)>0.000001;
 recoveryStyle(notice.el,{left:(affine?(dd*dx-cc*dy)/det:0)+'px',top:(affine?(aa*dy-bb*dx)/det:0)+'px',transform:affine?`matrix(${dd/det},${-bb/det},${-cc/det},${aa/det},0,0)`:'none',height:'auto',width:width+'px','max-height':height+'px',overflow:'auto'});
 // Resolve the actual nonempty box as well: a zero-area calibration box can
 // have a different bounding origin under transformed containing blocks.
 if(affine){const placed=notice.el.getBoundingClientRect(),ex=left-placed.left,ey=top-placed.top;recoveryStyle(notice.el,{left:(parseFloat(notice.el.style.left)+(dd*ex-cc*ey)/det)+'px',top:(parseFloat(notice.el.style.top)+(aa*ey-bb*ex)/det)+'px'});}
}
function syncRecovery(){for(const a of [...degradedActors]){
 const roots=actorRoots(a);
 if(!a.live||!roots.length){clearRecovery(a);continue;}
 const top=modalStack.at(-1),popup=popupStack.at(-1),surface=popup?.live&&actorOwns(a,popup.el)&&(!top||top.el.contains(popup.el))?popup:top?.live&&actorOwns(a,top.el)?top:null;
 let notices=a.recoveryNotices;
 // Avoid announcing behind another actor's active modal. Re-publish the same
 // bounded message when this actor becomes available, without moving focus.
 const blocked=!!top&&!actorOwns(a,top.el);
 for(let i=0;i<roots.length;i++){
  if(!notices[i]||notices[i].target){const notice=recoveryNotice(a);roots[i].before(notice.el);notices.splice(i,0,notice);}
  const primary=notices[i];positionRecovery(a,primary,roots[i],!!a.accepted);
  if(primary.blocked!==blocked){primary.blocked=blocked;primary.status.setAttribute('aria-live',blocked||i>0?'off':'polite');primary.status.textContent=blocked?'':('Unable to display this section ('+a.recoveryCode+').'+(a.suppressedInteraction?' Some controls in this section are unavailable':''));}
 }
 const extraIndex=roots.length;
 if(surface){if(notices[extraIndex]?.target!==surface.el){notices[extraIndex]?.el.remove();const extra=recoveryNotice(a);extra.target=surface.el;surface.el.prepend(extra.el);notices[extraIndex]=extra;}positionRecovery(a,notices[extraIndex],surface.el,true);}
 else if(notices.length>extraIndex){for(let i=extraIndex;i<notices.length;i++)notices[i].el.remove();notices.length=extraIndex;}
}}
function rejectView(a,error){
 a.lastRenderSucceeded=false;
 const code=typeof error?.code==='string'&&/^[A-Z][A-Z0-9_]{0,63}$/.test(error.code)?error.code:'RUNTIME_ERROR';
 if(uix)a.message='Rejected: '+code;else setStatus(a,'Rejected: '+code);a.root.dataset.runtimeError=code;
 if(!uix){if(!a.errorElement){a.errorElement=document.createElement('p');a.errorElement.className='error';a.errorElement.setAttribute('role','alert');a.root.before(a.errorElement);}a.errorElement.textContent='Unable to display this update ('+code+').';return;}
 a.degraded=true;a.recoveryCode=code;a.recoveryNotices??=[];degradedActors.add(a);
 if(!recoveryResize){recoveryResize=new ResizeObserver(syncRecovery);recoveryResize.observe(root);for(const actor of actors.values())for(const r of actorRoots(actor))recoveryResize.observe(r);}
 else{for(const r of actorRoots(a))recoveryResize.observe(r);}
 const binding=Object.hasOwn(a.config.viewBindings,error?.binding)?error.binding:'view';a.root.dataset.recoveryBinding=binding;a.root.dataset.recoveryDiagnostic=JSON.stringify({code,binding,source:a.config.viewBindings[binding]});
 for(const notice of a.recoveryNotices)updateRecoveryText(a,notice);
 syncRecovery();
}
function reloadActor(a){
 if(!a.live||!a.degraded||a.reloading)return;
 a.reloading=true;
 try{
  if(reloadDirty(a)&&!window.confirm('This section has unsaved changes. Reload it and discard those changes?'))return;
  const existing=a.frames||a.frame,config=a.initialConfig;
  clearRecovery(a);a.live=false;dirtyActors.delete(a);
  if(a.frames){for(const f of a.frames.values())f.actorOwner=null;}else if(a.frame){a.frame.actorOwner=null;}
  a.lifetime.dispose();actors.delete(config.name);
  // The stable host frame retains document order; every actor-owned identity,
  // draft, resource, action and reference receives a fresh lifetime.
  if(a.frames){for(const f of a.frames.values())f.replaceChildren();}else if(a.frame){a.frame.replaceChildren();}
  startActor(config,existing);activateHosts();syncDialogs();syncViewServices();syncRecovery();schedule();
 }finally{a.reloading=false;}
}
addEventListener('scroll',syncRecovery,{capture:true});addEventListener('resize',syncRecovery);
function surfaceTarget(a,r){
 if(a.config.surfaces?.length){
  for(let i=0;i<a.config.surfaces.length;i++){
   const path=interactionPath(a.trees?.[i],r);
   if(path)return {path,descriptors:a.config.surfaces[i].descriptors,raw:raw=>raw[i]};
  }
  throw Error('missing owner');
 }
 return {path:interactionPath(a.tree,r),descriptors:a.config.descriptors,raw:raw=>raw};
}
function reloadDirty(a){
 const wanted=name=>program.providers[name]?.adapter==='navigation_guard';
 if(a.config.headless||!a.config.uses.some(wanted))return false;
 if([...navigationGuards].some(g=>g.actor===a&&g.reloadDirty()))return true;
 a.rendering=true;a.probing=true;a.nextInstances=new Map();
 try{
  const raw=a.instance.inspect();
  if(a.config.surfaces?.length)return a.config.surfaces.some((s,i)=>inspectHostInputs(s.template,raw[i],s.descriptors,(v,t)=>typedLocal(a,v,t),wanted).some(value=>value.dirty));
  return inspectHostInputs(a.config.template,raw,a.config.descriptors,(v,t)=>typedLocal(a,v,t),wanted).some(value=>value.dirty);
 }
 catch{return true;}
 finally{a.rendering=false;a.probing=false;a.nextInstances=null;}
}
function currentViewInput(a,r){
 if(!a.live||!r.live||!r.lifetime.live||a.rendering)fail('VIEW_INSPECTION');
 a.rendering=true;a.probing=true;a.nextInstances=new Map();
 try{const t=surfaceTarget(a,r);return inspectInteractionPath(t.path,t.raw(a.instance.inspect()),t.descriptors,(v,t)=>typedLocal(a,v,t),false,true)(r.n.slot);}
 finally{a.rendering=false;a.probing=false;a.nextInstances=null;}
}
function admitInteraction(a,r,binding=null,payload=null,editing=false,passive=false,checkArgs=true){
 if(!uix||!a.degraded)return true;
 if(!a.live||!r.live||!r.lifetime.live||!r.el.isConnected||a.rendering)return false;
 let admitted=false;
 a.rendering=true;a.probing=true;a.nextInstances=new Map();
 try{
  const t=surfaceTarget(a,r),read=inspectInteractionPath(t.path,t.raw(a.instance.inspect()),t.descriptors,(v,t)=>typedLocal(a,v,t),editing,passive);
  if(r.n.kind==='host'&&localSnapshot(read(r.n.slot))!==localSnapshot(r.v[r.n.slot]))throw Error('changed host input');
  if(editing&&r.n.binding&&localSnapshot(read(r.n.binding.slot))!==localSnapshot(r.v[r.n.binding.slot]))throw Error('changed model');
  if(editing&&r.el.type==='radio'){const slot=r.n.dynamic.option,current=slot===undefined?r.n.attrs.option:read(slot);if(localSnapshot(current)!==localSnapshot(controlStates.get(r.el)?.option))throw Error('changed radio option');}
  if(editing&&r.n.tag==='select'){
   const context=read.context(),options=inspectSelectionOptions(r.n.children,context.raw,context.descriptors,(v,t)=>typedLocal(a,v,t));
   const multiple=r.n.dynamic.multiple===undefined?r.n.attrs.multiple:read(r.n.dynamic.multiple);if(![true,'true'].includes(multiple)&&r.el.selectedOptions.length>1)throw Error('changed cardinality');
   for(const option of r.el.selectedOptions){if(!nativeOptionKeys.has(option)||options.get(nativeOptionKeys.get(option))!==true)throw Error('stale select option');}
  }
  if(binding){
   const args=captures=>a.instance.events[binding.evaluator](payload,harden(captures));
   if(checkArgs&&localSnapshot(args(binding.captures.map(read)))!==localSnapshot(args(binding.captures.map(i=>r.v[i]))))throw Error('changed arguments');
   const guarded=[...(binding.policy?.captures||[]),...(binding.activation?.captures||[])];
   if(localSnapshot(guarded.map(read))!==localSnapshot(guarded.map(i=>r.v[i])))throw Error('changed native effect');
  }
  admitted=true;
 }catch{/* Failed, missing or ambiguous inspection suppresses the interaction. */}
 finally{a.rendering=false;a.probing=false;a.nextInstances=null;}
 if(!admitted)recoverySuppressed(a);
 return admitted;
}
function recoverySuppressed(a){if(!a.degraded)return;a.suppressedInteraction=true;for(const notice of a.recoveryNotices||[])updateRecoveryText(a,notice);}
"#;
