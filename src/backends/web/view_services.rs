//! Post-commit focus, scroll and nonmodal popover ownership.
pub(crate) const SOURCE: &str = r#"
const viewServices=new Set(),popupStack=[],popupStates=new WeakMap(),scrollPositions=new Map();
function visibleOwner(el){for(let node=el;node;node=node.parentElement){const dialog=dialogStates.get(node);if(dialog&&(!dialogWanted(dialog)||!node.open))return false;const popup=popupStates.get(node);if(popup&&(!popup.popup.desired||!node.matches(':popover-open')))return false;}return true;}
function installBehaviorScope(a,r){const name=r.n.attrs['behavior-scope'];if(!name)return;const group=a.behaviorGroups.get(name);if(!group)fail('BEHAVIOR_SCOPE');r.behaviorGroup=group;
 r.lifetime.cleanup.add(()=>{if(group.owner!==r.lifetime)return;group.owner=null;for(const n of group.cfg.resources){queryRetire(a.resources[n],true);a.resources[n]=queryCell(a);invalidate(a,'resource:'+n);}for(const n of group.cfg.states){const f=a.config.state[n];const next=formInitValue(structuredClone(group.initial.get(n)),f.type);contentRetain(a,f,next);f.value=next;const key='state:'+n;a.versions.set(key,version(a,key)+1);invalidate(a,key);}for(const n of group.cfg.actions){const s=a.actions[n];s.generation++;for(const execution of s.active)execution.abort();s.active.clear();s.pending=false;s.error=null;s.failure=null;invalidate(a,'action:'+n);}});
}
function installViewServices(a,r,deliver){
 const attrs=r.n.attrs;if(!Object.hasOwn(r.n.dynamic,'popover')&&!attrs['focus-on-mount']&&!attrs['scroll-key']&&!attrs['behavior-scope'])return;
 installBehaviorScope(a,r);
 viewServices.add(r);r.serviceActor=a;r.serviceMounted=false;
 if(Object.hasOwn(r.n.dynamic,'popover')){
   r.el.popover='manual';r.popup={desired:false,anchor:()=>document.getElementById(localId(a,attrs.anchor,r.scope))};
   popupStates.set(r.el,r);
   const request=reason=>{if(popupStack.at(-1)===r&&r.el.matches(':popover-open'))deliver('cancel',{reason});};
   document.addEventListener('keydown',e=>{if(recoveryTarget(e.target))return;if(e.key==='Escape'&&!e.defaultPrevented&&popupStack.at(-1)===r){e.preventDefault();e.stopPropagation();request('escape');}},{signal:r.listeners.signal,capture:true});
   document.addEventListener('pointerdown',e=>{if(recoveryTarget(e.target))return;if(!r.el.contains(e.target)&&!r.popup.anchor()?.contains(e.target))request('backdrop');},{signal:r.listeners.signal});
   const place=()=>{if(!r.el.matches(':popover-open'))return;const anchor=r.popup.anchor();if(!anchor)return;const rect=anchor.getBoundingClientRect();r.el.style.position='fixed';r.el.style.margin='0';r.el.style.left=Math.max(4,Math.min(rect.left,innerWidth-r.el.offsetWidth-4))+'px';r.el.style.top=Math.max(4,Math.min(rect.bottom+4,innerHeight-r.el.offsetHeight-4))+'px';};
   r.popup.place=place;addEventListener('scroll',place,{signal:r.listeners.signal,capture:true});addEventListener('resize',place,{signal:r.listeners.signal});
 }
 r.lifetime.cleanup.add(()=>{
   viewServices.delete(r);
   if(attrs['scroll-key']&&r.serviceMounted){const key=a.config.name+':'+attrs['scroll-key'];scrollPositions.delete(key);scrollPositions.set(key,[r.el.scrollLeft,r.el.scrollTop]);if(scrollPositions.size>__IFC_LIMIT_scroll_positions__)scrollPositions.delete(scrollPositions.keys().next().value);}
   closePopup(r);
   popupStates.delete(r.el);
 });
}
function closePopup(r){if(!r.popup)return;const previous=document.activeElement,focused=r.el.contains(previous),anchor=r.popup.anchor();nativeFocusDepth++;try{if(r.el.matches(':popover-open'))r.el.hidePopover();}finally{nativeFocusDepth--;}const i=popupStack.indexOf(r);if(i>=0)popupStack.splice(i,1);if(focused&&anchor?.isConnected&&visibleOwner(anchor))focusHostOffer(r.serviceActor,'restore',()=>{
 const current=document.activeElement;if(focusManaged(r.serviceActor)&&current!==previous&&current!==document.body)return null;
 return anchor.isConnected&&visibleOwner(anchor)?anchor:null;
});}
function syncViewServices(){for(const r of viewServices){
 if(!r.live||!r.lifetime.live||!r.el.isConnected)continue;
 if(r.behaviorGroup&&!r.behaviorGroup.owner){r.behaviorGroup.owner=r.lifetime;for(const n of r.behaviorGroup.cfg.resources){r.serviceActor.dirtyResources.add(n);dirtyActors.add(r.serviceActor);}schedule();}
 if(!r.serviceMounted){r.serviceMounted=true;const pos=scrollPositions.get(r.serviceActor.config.name+':'+r.n.attrs['scroll-key']);if(pos)r.el.scrollTo({left:pos[0],top:pos[1],behavior:'instant'});if(r.n.attrs['focus-on-mount']==='true'&&!focusManaged(r.serviceActor)){if(!r.el.hasAttribute('tabindex'))r.el.tabIndex=-1;r.el.focus({preventScroll:true});}}
 if(r.popup){const modal=modalStack.at(-1),anchor=r.popup.anchor();const wanted=r.popup.desired&&anchor?.isConnected&&visibleOwner(anchor)&&visibleOwner(r.el.parentElement)&&(!modal||modal.el.contains(r.el));if(!wanted)closePopup(r);else if(!r.el.matches(':popover-open')){r.el.showPopover();popupStack.push(r);r.popup.place();focusHostOffer(r.serviceActor,'initial',()=>{
   if(!r.live||!r.lifetime.live||!r.el.isConnected||!r.popup.desired||!r.el.matches(':popover-open')||popupStack.at(-1)!==r)return null;
   if(!focusManaged(r.serviceActor))return r.el.querySelector('button,input,select,textarea,[tabindex]');
   return Array.from(r.el.querySelectorAll('button,input,select,textarea,[tabindex]')).find(el=>focusHostEligible(r.serviceActor,el))??null;
 });}}
}}
"#;
