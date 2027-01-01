
function prepareUpdate(a,r,v){
 const n=r.n;
 referenceCollect(a,r,v);
 if(n.kind==='host'){
   const op=operation(a,n.operation,'view');hostAdapters[op.provider.adapter].validate(v[n.slot],{actor:a});
   const next=contentKey(a,v[n.slot]);
   return ()=>{if(next!==r.last)r.adapter.update(v[n.slot]);r.v=v;r.last=next;};
 }
 if(n.kind==='text'){const text=String(v[n.slot]);return ()=>{if(r.el.data!==text)r.el.data=text;};}
 if(n.kind==='scope'||n.kind==='fragment'){
   const child=n.slot===undefined?v:v[n.slot][1];if(n.slot!==undefined&&v[n.slot][0]!==r.instancePath)fail('SCOPE_DENIED');
   referenceCollectAliases(a,r,child);
   const commits=r.children.map(c=>prepareUpdate(a,c,child));return ()=>commits.forEach(commit=>commit());
 }
 if(n.kind==='if'){
   const [branch,child]=v[n.slot];
   if(r.branch!==branch){
     const children=(branch?n.yes:n.no).map(n=>mount(a,n,child,r.scope,r.lifetime));
     return ()=>{remove(r.children);r.end.before(...flat(children));r.children=children;r.branch=branch;};
   }
   const commits=r.children.map(c=>prepareUpdate(a,c,child));return ()=>commits.forEach(commit=>commit());
 }
 if(n.kind==='each'){
   const next=new Map(),children=[],commits=[];
   for(const [key,child]of v[n.slot]){
     let group=r.rows.get(key);
     if(!group)group=[mount(a,{kind:'scope',name:'row',rowKey:key,children:n.body},child,String(++scopeId),r.lifetime)];
     else commits.push(...group.map(c=>prepareUpdate(a,c,child)));
     next.set(key,group);children.push(...group);
   }
   const patches=keyPlan([...r.rows.keys()],[...next.keys()]);
   return ()=>{
     commits.forEach(commit=>commit());
     for(const patch of patches){
       if(patch.kind==='remove')remove(r.rows.get(patch.key));
       else{const before=patch.before===null?r.end:flat(next.get(patch.before))[0];for(const child of flat(next.get(patch.key))){
         moveRenderedChild(before.parentNode,child,before);
       }}
     }
     r.rows=next;r.children=children;
   };
 }
 const links=new Map();for(const [name,slot]of Object.entries(n.dynamic))if(name.startsWith('route:')){const op=operation(a,name.slice(6),'mutation');links.set(name,routeEncode(op.provider.configuration,v[slot]));}
 for(const [name,slot]of Object.entries(n.dynamic))if(name.startsWith('external:')){const op=operation(a,name.slice(9),'mutation');links.set(name,externalUrl(op.provider.configuration,v[slot]));}
 const commits=r.children.map(c=>prepareUpdate(a,c,v));
 return ()=>{
   commits.forEach(commit=>commit());
   for(const [name,slot]of Object.entries(n.dynamic)){
     const value=v[slot];if(name.startsWith("drag:")||referenceAttribute(name))continue;
     if(links.has(name)){
       if(name.startsWith('external:')&&operation(a,name.slice(9),'mutation').provider.configuration.new_tab){
         r.el.target='_blank';r.el.rel='noopener noreferrer';
       }
       r.el.setAttribute('href',links.get(name));r.nativeLink=true;continue;
     }
     if(name==='open'&&r.dialog)r.dialog.desired=value;
     else if(name==='open'&&r.details){r.details.expected=value;r.el.open=value;}
     else if(name==='popover'&&r.popup)r.popup.desired=value;
     else if(nativeAttribute(r.el,name,value)){}
     else if(['disabled','checked'].includes(name))r.el[name]=value;
     else if(name==='value')patchControl(r,value);
     else if(r.el.getAttribute(name)!==String(value))r.el.setAttribute(name,String(value));
   }
   if(n.binding){const b=n.binding,value=v[b.slot];if(b.property==='selected'||uix&&n.tag==='select'){}else if(b.property==='checked'){if(r.el.checked!==value)r.el.checked=value;}else patchControl(r,value);}
   r.v=v;
 };
}
function update(a,r,v){prepareUpdate(a,r,v)();}
function focusSnapshot(a){
 const element=document.activeElement;let selection=null;
 if(element&&(element.tagName==='TEXTAREA'||element.tagName==='INPUT'&&['text','search','tel','url','password'].includes(element.type)))selection=[element.selectionStart,element.selectionEnd,element.selectionDirection];
 return {element,id:element?.id,selection,controlWrites:controlStates.get(element)?.writes??0,owned:a.root.contains(element),modal:modalStack.at(-1)??null,fallbacks:focusFallbackSnapshot(a,element)};
}
function selectionNeedsRepair(snapshot,el,lostFocus=false){
 return el!==snapshot.element||lostFocus||(controlStates.get(el)?.writes??0)!==snapshot.controlWrites;
}
function restoreFocus(snapshot,root){
 const el=snapshot.element?.isConnected?snapshot.element:snapshot.id?document.getElementById(snapshot.id):null;
 if(!el||!root.contains(el))return;
 if(controlStates.get(el)?.composing)return;
 try{const repair=selectionNeedsRepair(snapshot,el,document.activeElement!==el);if(document.activeElement!==el)el.focus({preventScroll:true});if(repair&&snapshot.selection&&snapshot.selection[0]!==null)el.setSelectionRange(...snapshot.selection);}catch{/* Focus restoration cannot invalidate a committed patch. */}
}
function parkActorViews(a){
 for(const r of hostMounts)if(r.actor===a)r.adapter?.park?.();
}
function restoreActorViews(a){
 for(const r of hostMounts)if(r.actor===a)r.adapter?.recover?.();
}
function recoverView(a,focus){
 parkActorViews(a);
 a.viewLifetime.dispose();a.root.replaceChildren();a.tree=[];a.mounted=false;
 a.viewLifetime=lifetime(a.lifetime);
 if(!a.accepted){referenceDropAttachments(a);return;}
 a.preparation={fresh:[],recovering:true};
 try{
   referenceBegin(a);const tree=a.config.template.map(n=>mount(a,n,a.accepted)),references=referenceWebPrepare(a);
   a.root.append(...flat(tree));a.tree=tree;a.mounted=true;restoreActorViews(a);referenceWebApply(a,references);
   nativeSync(a);if(!focusManaged(a))restoreFocus(focus,a.root);activateHosts();syncDialogs();syncViewServices();referenceWebPresent(a,references);publishDrags(a);
   if(references)referencePublish(a,references.candidate);
   for(const r of references?.records||[])r.focusMounted=true;
 }
 catch(e){referenceDropAttachments(a);a.viewLifetime.dispose();a.root.replaceChildren();a.tree=[];a.viewLifetime=lifetime(a.lifetime);throw e;}
 finally{a.preparation=null;}
}
function refresh(a){
 a.rendering=true;const previous=a.instances,accepted=a.accepted,focus=focusSnapshot(a),motion=snapshotDragMotion(a),focusBoundaries=[];let committing=false;
 if(uix){const visit=records=>{for(const r of records||[]){if(r.focusCommitExit&&(r.el.contains(focus.element)||r.focusPending()))focusBoundaries.push({r,internal:r.focusPending()});visit(r.children);}};visit(a.tree);}
 const preparation={fresh:[]};a.preparation=preparation;
 nativeFocusDepth++;
 try{
   referenceBegin(a);
   a.nextInstances=new Map();const v=values(a.instance.view(),a.config.descriptors,{n:0,actor:a},a.nextInstances),instances=a.nextInstances;
   preparation.instances=instances;contentRetain(a,preparation,v);
   nativePlan(a.config.template,v);validateDragPlan(a,a.config.template,v);let commit;
   if(a.mounted){shape(a.root,a.tree);const commits=a.tree.map(r=>prepareUpdate(a,r,v));commit=()=>commits.forEach(apply=>apply());}
   else{const tree=a.config.template.map(n=>mount(a,n,v));commit=()=>{a.root.replaceChildren(...flat(tree));a.tree=tree;a.mounted=true;};}
   const references=referenceWebPrepare(a);
   committing=true;commit();a.instances=instances;referenceWebApply(a,references);
   nativeSync(a);if(!focusManaged(a))restoreFocus(focus,a.root);activateHosts();syncDialogs();syncViewServices();referenceWebPresent(a,references);publishDrags(a);animateDragMotion(a,motion);
   const observationPlans=prepareObservations(a);
   if(references)referencePublish(a,references.candidate);
   referenceCommitAllocation(a);referenceRetireScopes(a);a.accepted=v;
   if(focusManaged(a))focusRestore(a,focus,references);
   publishObservations(a,observationPlans);
   // Only exits caused by this accepted actor commit are reconciled. Never
   // synthesize entries or expose another actor's host focus movement.
   for(const {r,internal} of focusBoundaries)if(r.live){if(internal)r.focusDeferExit();else queueMicrotask(()=>{if(a.live&&r.live&&r.lifetime.live&&r.el.isConnected)r.focusCommitExit();});}
   contentTransfer(a,preparation,a);contentDisposeScopes(a,previous,instances);
   for(const [path,cell]of previous)if(!instances.has(path))for(const name of Object.keys(cell.state))a.versions.delete('scope:'+path+':'+name);
 }catch(e){
   a.focusRecovering=true;
   referenceAbortAllocation(preparation.references);
   a.nextInstances=null;a.preparation=null;
   for(const owner of preparation.fresh)owner.dispose();
   contentDisposeScopes(a,preparation.instances,previous);a.accepted=accepted;
   if(committing){a.instances=previous;try{recoverView(a,focus);}catch{a.root.dataset.recoveryError='VIEW_RECOVERY_FAILED';}}
   throw e;
 }finally{contentRelease(a,preparation);nativeFocusDepth--;a.rendering=false;a.nextInstances=null;a.preparation=null;a.focusRecovering=false;}
}
