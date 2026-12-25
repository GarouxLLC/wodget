//! Renderer-owned registration publication; HTML attributes are diagnostic mirrors only.
pub(super) const SOURCE: &str = r#"
const dragSurfaces=new Set(),dragElements=new WeakMap();let dragSession=null,dragGeneration=0,dragRegistration=0;
const dragStats={frames:0,measurements:0,acceptance:0,discoveries:0};
function dragRole(n){if(n.kind!=='element')return null;for(const role of ['surface','source','target'])if(n.attrs['drag:'+role])return {role,name:n.attrs['drag:'+role],typed:true};
 if(n.attrs['data-drag-scope']==='true')return {role:'surface',name:'$legacy',typed:false};
 for(const [role,key]of [['source','data-drag-source'],['target','data-drop-target']])if(Object.hasOwn(n.attrs,key)||Object.hasOwn(n.dynamic,key))return {role,name:'$legacy',typed:false};return null;}
function dragValue(n,v,key,fallback=null){return Object.hasOwn(n.dynamic,key)?v[n.dynamic[key]]:Object.hasOwn(n.attrs,key)?n.attrs[key]:fallback;}
function dragFields(n,v,role){const legacy=role.role==='source'?'data-drag-source':'data-drop-target';const key=dragValue(n,v,role.typed?'drag:key':legacy);
 return {key,value:role.typed?dragValue(n,v,'drag:value'):key,label:role.typed?dragValue(n,v,'drag:label'):dragValue(n,v,'aria-label',key),disabled:dragValue(n,v,'disabled',false)===true||[true,'true'].includes(dragValue(n,v,role.typed?'drag:disabled':'data-drag-disabled',false)),order:dragValue(n,v,'drag:order',0)};}
function validateDragPlan(a,nodes,v,budget={surfaces:0}){function walk(ns,values,parent){for(const n of ns){if(n.kind==='if'){const [b,child]=values[n.slot];walk(b?n.yes:n.no,child,parent);}else if(n.kind==='each'){for(const [,child]of values[n.slot])walk(n.body,child,parent);}else if(n.kind==='scope'||n.kind==='fragment')walk(n.children,n.slot===undefined?values:values[n.slot][1],parent);else if(n.kind==='element'){
  const role=dragRole(n);let surface=parent;if(role?.role==='surface'){if(++budget.surfaces>__IFC_LIMIT_drag_surfaces__)fail('DRAG_LIMIT');surface={name:role.name,sources:new Set(),targets:new Set()};}
  if(role&&role.role!=='surface'){if(!surface||surface.name!==role.name)fail('DRAG_SCOPE');const f=dragFields(n,values,role),set=role.role==='source'?surface.sources:surface.targets,identity=JSON.stringify([typeof f.key,f.key]);if(!['string','number'].includes(typeof f.key)||f.key===''||!Number.isFinite(f.order)||!String(f.label??'').trim()||set.has(identity))fail('DRAG_IDENTITY');if(set.size>=__IFC_LIMIT_drag_items__)fail('DRAG_LIMIT');set.add(identity);}
  walk(n.children,values,surface);
 }}}walk(nodes,v,null);}
function installDrag(a,r,deliver){const role=dragRole(r.n);if(!role)return;r.drag={...role,handle:++dragRegistration,r,a,el:r.el,live:false,revision:0,signature:null};r.dragDeliver=deliver;
 r.lifetime.cleanup.add(()=>{const d=r.drag;d.live=false;dragElements.delete(r.el);if(d.role==='surface'){dragSurfaces.delete(d);d.controller?.abort();disposeDragPresentation(d);if(d.focusTimer)clearTimeout(d.focusTimer);}if(dragSession&&(dragSession.source===d||dragSession.surface===d))cancelDrag('owner-disposed');});}
function publishDrags(a){const seen=new Set();function walk(records,parent,preview,container){for(const r of records){if(!r.live)continue;let p=parent,pre=preview,c=container;
 if(r.el&&r.n.kind==='element'){
  if(r.n.attrs['drag:preview']||r.n.attrs['data-drag-preview']==='true')pre={el:r.el,mode:r.n.attrs['drag:preview']||'clone',animate:r.n.attrs['drag:animate']==='layout'};
  const d=r.drag;if(d){const f=dragFields(r.n,r.v,d),signature=contentKey(a,[f.key,f.value,f.disabled]);if(signature!==d.signature){d.revision++;d.signature=signature;}Object.assign(d,f);d.live=true;d.preview=pre;dragElements.set(r.el,d);
   if(d.role==='surface'){p=d;c=null;pre=null;d.sources=[];d.targets=[];d.config=d.typed?a.config.interactions[d.name]:{placement:'container',keyboard:'linear-horizontal',preview:'clone',dependencies:[]};d.acceptanceVersion=JSON.stringify((d.config.dependencies||[]).map(k=>version(a,k)));d.geometryDirty=true;seen.add(d);dragSurfaces.add(d);if(!d.controller)activateDragSurface(d);}
   else{d.surface=p;if(!p||p.name!==d.name)fail('DRAG_SCOPE');d.container=c;(d.role==='source'?p.sources:p.targets).push(d);if(d.role==='target')c=d;}
   if(d.role==='source'){r.el.setAttribute('data-drag-source',String(d.key));r.el.setAttribute('aria-label','Move '+d.label+'. Space to pick up; arrow keys to choose; Space to drop; Escape to cancel.');}
   if(d.role==='target')r.el.setAttribute('data-drop-target',String(d.key));
  }
 }walk(r.children||[],p,pre,c);
 }}walk(a.tree,null,null,null);
 for(const s of dragSurfaces)if(s.a===a&&!seen.has(s)){s.live=false;s.controller?.abort();disposeDragPresentation(s);dragSurfaces.delete(s);}
 for(const s of seen){s.resize.disconnect();for(const el of new Set([s.el,...s.targets.map(d=>d.el),...s.sources.map(d=>d.preview?.el||d.el)]))s.resize.observe(el);s.targets.sort((x,y)=>x.order-y.order||((x.el.compareDocumentPosition(y.el)&Node.DOCUMENT_POSITION_FOLLOWING)?-1:1));}
 syncDrags();}
function dragEnabled(s){return s.live&&s.r.lifetime.live&&s.el.isConnected&&!s.disabled&&!s.a.root.dataset.runtimeError;}
function dragSourceValid(s){return dragEnabled(s.surface)&&s.source.live&&s.source.surface===s.surface&&s.source.el.isConnected&&!s.source.disabled&&s.source.revision===s.sourceRevision;}
function syncDrags(){if(dragSession){const s=dragSession;if(!dragSourceValid(s)||dragContext(s.source.el)!==s.context)cancelDrag('source-changed');else if(s.target&&(!s.target.live||s.target.revision!==s.targetRevision||s.acceptanceVersion!==s.surface.acceptanceVersion||(s.before&&(!s.before.live||s.before.disabled||s.before.revision!==s.anchorRevision||s.before.container!==s.target)))){s.selectionInvalidated=true;selectDragTarget(s,null);s.surface.geometryDirty=true;}}
 for(const surface of dragSurfaces){const f=surface.pendingFocus;if(!f)continue;if(focusManaged(surface.a)&&(surface.a.focusPending||surface.a.focusCommitting||f.revision!==surface.a.focusExplicitRevision)){surface.pendingFocus=null;continue;}if(document.activeElement!==f.source&&document.activeElement!==document.body){surface.pendingFocus=null;continue;}if(!f.source.isConnected){const next=surface.sources.find(d=>Object.is(d.key,f.key));if(next?.disabled)continue;if(next?.el.isConnected)focusHostOffer(surface.a,'restore',()=>{
   if(!surface.live||!next.live||next.disabled||next.surface!==surface||!next.el.isConnected)return null;
   if(focusManaged(surface.a)&&(f.revision!==surface.a.focusExplicitRevision||document.activeElement!==f.source&&document.activeElement!==document.body))return null;
   return next.el;
 });surface.pendingFocus=null;}}
}
"#;
