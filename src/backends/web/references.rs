//! Browser adaptation of complete candidate reference plans. The registry owns
//! identity/alias/generation decisions; only this module changes IDs/relationships.
pub(crate) const SOURCE: &str = r#"
const referenceRelationships=['for','aria-controls','aria-labelledby','aria-describedby','aria-activedescendant'];
function referenceAttribute(name){return name==='ref'||name==='focus-fallback'||referenceRelationships.includes(name);}
function referenceCollect(a,r,v){const p=a.preparation?.references;if(p&&(r.n.kind==='element'||r.n.kind==='host')){if(!p.records.has(r)&&p.records.size>=__IFC_LIMIT_reference_slots__)fail('REFERENCE_LIMIT');p.records.set(r,v);}}
function referenceCollectAliases(a,r,v){
 const descriptors=r.n.referenceAliases;if(!descriptors?.length)return;
 const p=a.preparation?.references;if(!p)fail('REFERENCE_PHASE');
 const count=p.aliasCount-(p.aliasRecords.get(r)?.length||0)+descriptors.length;if(count>__IFC_LIMIT_reference_slots__)fail('REFERENCE_LIMIT');
 p.aliasRecords.set(r,descriptors.map(([consumer,exported])=>({consumer:v[consumer],exported:v[exported]})));p.aliasCount=count;
}
function referenceAttributeValue(r,v,name){return Object.hasOwn(r.n.dynamic||{},name)?v[r.n.dynamic[name]]:r.n.attrs?.[name];}
function referenceFlag(r,v,name){const value=referenceAttributeValue(r,v,name);return value===true||value==='true';}
function referenceNativeKinds(r){
 const n=r.n,kinds=['element'],tag=n.tag,type=n.attrs?.type||'text',role=n.attrs?.role;
 if(n.kind==='host'){if(program.providers[n.operation]?.adapter==='document_editor')kinds.push('editor');return kinds;}
 if(['button','select','textarea','summary'].includes(tag)||tag==='input'&&type!=='hidden'||tag==='a'&&Object.keys(n.dynamic||{}).some(name=>name.startsWith('route:')||name.startsWith('external:'))||n.attrs.tabindex!==undefined||n.dynamic?.tabindex!==undefined)kinds.push('focusable');
 if(['button','select','textarea','meter','progress'].includes(tag)||tag==='input'&&type!=='hidden')kinds.push('labelable');
 if(tag==='textarea'||tag==='input'&&['text','search','tel','url','password','email'].includes(type))kinds.push('text_input');
 if(tag==='dialog'||['listbox','menu','tree','grid','dialog','tooltip'].includes(role))kinds.push('popup');
 if(role==='option')kinds.push('option');if(role==='gridcell')kinds.push('grid_cell');
 if(n.attrs['scroll-root']==='true')kinds.push('scroll_container');return kinds;
}
function referenceWebPrepare(a){
 const p=a.preparation?.references;if(!p)return null;
 p.cells=new Set((a.nextInstances||a.instances).values());
 const facts=new Map(),attachments=[],aliases=[],legacyIds=new Set(),legacyNodes=new Map();let idBytes=0;
 const addId=id=>{if(!id)return;idBytes+=new TextEncoder().encode(id).length;if(legacyIds.size>=__IFC_LIMIT_reference_slots__||idBytes>__IFC_LIMIT_reference_id_bytes__)fail('REFERENCE_LIMIT');legacyIds.add(id);};
 // Retained actor DOM is replaced by candidate facts, not mixed with them.
 const roots=actorRoots(a);
 for(const el of document.querySelectorAll('[id]'))if(roots.every(root=>el===root||!root.contains(el)))addId(el.id);
 function fact(r){
   if(facts.has(r))return facts.get(r);
   const path=[];let current=r;
   while(current&&!facts.has(current)){if(path.length>=__IFC_LIMIT_render_depth__||!p.records.has(current))fail('REFERENCE_TREE');path.push(current);current=current.referenceParent;}
   for(let i=path.length-1;i>=0;i--){
     const node=path[i],v=p.records.get(node),parent=node.referenceParent,pf=parent?facts.get(parent):null;
     let visible=(pf?.visible??true)&&!referenceFlag(node,v,'hidden');
     const inert=(pf?.inert??false)||referenceFlag(node,v,'inert');let disabledFieldsets=pf?.disabledFieldsets??0;
     if(parent?.n.tag==='fieldset'&&referenceFlag(parent,p.records.get(parent),'disabled')&&node.n.tag==='legend')disabledFieldsets--;
     if(node.n.tag==='fieldset'&&referenceFlag(node,v,'disabled'))disabledFieldsets++;
     const enabled=!inert&&!referenceFlag(node,v,'disabled')&&!(disabledFieldsets&&['input','button','select','textarea','fieldset'].includes(node.n.tag));
     if(node.n.tag==='dialog'&&!referenceFlag(node,v,'open'))visible=false;
     if(parent?.n.tag==='details'&&!referenceFlag(parent,p.records.get(parent),'open')&&node.n.tag!=='summary')visible=false;
     const modal=node.n.tag==='dialog'&&referenceFlag(node,v,'open')?node:pf?.modal??null;
     const f={node,kinds:referenceNativeKinds(node),visible,enabled,modal,composite:parent||null,inert,disabledFieldsets};facts.set(node,f);
   }
   return facts.get(r);
 }
 for(const [r,v]of p.records){
   const id=r.n.attrs?.id;if(id){const scoped=localId(a,id,r.scope);if(legacyIds.has(scoped))fail('REFERENCE_ID_COLLISION');addId(scoped);legacyNodes.set(scoped,r);}
   const f=fact(r);
   if(Object.hasOwn(r.n.dynamic||{},'ref')){
     attachments.push({...f,reference:v[r.n.dynamic.ref]});
   }
 }
 for(const pairs of p.aliasRecords.values())for(const pair of pairs)aliases.push(pair);
 const candidate=referencePrepare(a,attachments,aliases,legacyIds),patches=[],domIds=new Map(),fallbacks=new Map();
 for(const [r,v]of p.records)if(Object.hasOwn(r.n.dynamic||{},'focus-fallback')){
   const value=v[r.n.dynamic['focus-fallback']];if(value!==null){referenceType(value,'focusable');referenceMeta(a,value,true);}fallbacks.set(r,value);
 }
 // Registry IDs stay opaque and independent of presentation. An explicit scoped
 // HTML id remains the node's single DOM id, including for typed relationships.
 for(const m of candidate.mounted.values()){const r=m.facts.node;domIds.set(m.id,r.n.attrs?.id?localId(a,r.n.attrs.id,r.scope):m.id);}
 function descendant(node,ancestor){let current=node;for(let i=0;current&&i<__IFC_LIMIT_render_depth__;i++,current=current.referenceParent)if(current===ancestor)return true;return false;}
 for(const [r,v]of p.records)for(const name of referenceRelationships){
   if(!Object.hasOwn(r.n.dynamic||{},name))continue;
   const raw=v[r.n.dynamic[name]],references=raw===null?[]:Array.isArray(raw)?raw:[raw];let members=null;
   if(name==='aria-activedescendant'){
     members=new Set();const roots=[r],controlled=referenceAttributeValue(r,v,'aria-controls');
     if(!Object.hasOwn(r.n.dynamic,'aria-controls')&&typeof controlled==='string'){
       for(const id of controlled.split(/\s+/)){const target=legacyNodes.get(localId(a,id,r.scope));if(target)roots.push(target);}
     }else for(const ref of controlled===undefined||controlled===null?[]:Array.isArray(controlled)?controlled:[controlled]){
       const meta=referenceMeta(a,ref),target=candidate.mounted.get(candidate.aliases.get(meta)||meta);if(target)roots.push(target.facts.node);
     }
     for(const ref of references){const meta=referenceMeta(a,ref),target=candidate.mounted.get(candidate.aliases.get(meta)||meta);if(target&&roots.some(root=>descendant(target.facts.node,root)))members.add(target.facts.node);}
   }
   const relationship=referenceRelationship(a,candidate,r,name,references,members);patches.push({r,name,references,members,...relationship});
 }
 return {candidate,patches,domIds,fallbacks,records:[...p.records.keys()]};
}
function referenceWebApply(a,plan){
 if(!plan)return;
 const desiredNodes=new Set([...plan.candidate.mounted.values()].map(m=>m.facts.node));
 for(const old of a.references.mounted.values())if(!desiredNodes.has(old.facts.node)&&old.facts.node.el.id===old.id)old.facts.node.el.removeAttribute('id');
 for(const m of plan.candidate.mounted.values()){const id=plan.domIds.get(m.id);if(m.facts.node.el.id!==id)m.facts.node.el.id=id;}
 for(const patch of plan.patches)if(patch.name!=='aria-activedescendant')referenceWebRelationship(plan,patch);
}
function referenceWebRelationship(plan,patch){
 const {r,name,ids}=patch;if(ids.length)r.el.setAttribute(name,ids.map(id=>plan.domIds.get(id)).join(' '));else r.el.removeAttribute(name);
}
// Read actual presentation only after the candidate DOM and native modal state
// have committed. Memoized ancestor facts avoid repeated CSS reads for siblings.
function referencePresentationReader(){
 const cache=new Map(),activeModals=new Set(modalStack.filter(r=>r.live&&r.el.isConnected&&r.el.open&&r.el.matches(':modal')));
 function ancestors(el){
   if(!el)return {hidden:false,inert:false,modal:null};
   if(cache.has(el))return cache.get(el);
   const path=[];let current=el;
   while(current&&!cache.has(current)){if(path.length>=__IFC_LIMIT_render_depth__)fail('REFERENCE_TREE');path.push(current);current=current.parentElement;}
   let parent=current?cache.get(current):{hidden:false,inert:false,modal:null};
   for(let i=path.length-1;i>=0;i--){const node=path[i],style=getComputedStyle(node),dialog=dialogStates.get(node);
     const closedDetails=node.localName==='details'&&!node.open,summary=closedDetails?[...node.children].find(child=>child.localName==='summary'):null;
     const f={hidden:parent.hidden||!!parent.closedDetails&&parent.summary!==node||node.hidden===true||node.localName==='dialog'&&!node.open||style.display==='none'||style.contentVisibility==='hidden',inert:parent.inert||node.inert===true,modal:dialog&&activeModals.has(dialog)?dialog:parent.modal,visibility:style.visibility,display:style.display,closedDetails,summary};
     cache.set(node,f);parent=f;
   }
   return cache.get(el);
 }
 return r=>{const el=r.el,f=ancestors(el);return {visible:el.isConnected&&!f.hidden&&!f.inert&&!['hidden','collapse'].includes(f.visibility)&&(el.getClientRects().length>0||f.display==='contents'),enabled:!f.inert&&!el.matches(':disabled'),modal:f.modal};};
}
function referenceWebPresent(a,plan){
 if(!plan)return;
 const read=referencePresentationReader();
 for(const m of plan.candidate.mounted.values()){
   const actual=read(m.facts.node);m.facts.visible&&=actual.visible;m.facts.enabled&&=actual.enabled;m.facts.modal=actual.modal;
 }
 let diagnostic=false;
 for(const patch of plan.patches)if(patch.name==='aria-activedescendant'){
   const result=referenceRelationship(a,plan.candidate,patch.r,patch.name,patch.references,patch.members);
   referenceWebRelationship(plan,{...patch,...result});diagnostic||=result.invalidActiveDescendant;
 }
 if(a.root){if(diagnostic)a.root.dataset.referenceDiagnostic='invalid_active_descendant';else delete a.root.dataset.referenceDiagnostic;}
}
"#;
