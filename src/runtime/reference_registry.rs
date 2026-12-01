//! Deterministic generated registry; the web adapter supplies admitted tree facts.
//! Keep decisions aligned with render::references. No DOM operations belong here.
pub(crate) const SOURCE: &str = r#"
function referencePrepare(a,attachments,aliases,legacyIds){
 const state=referenceState(a);if(!a.live||state.failed||state.root.retired)fail('REFERENCE_RETIRED');
 if(attachments.length>__IFC_LIMIT_reference_slots__||aliases.length>__IFC_LIMIT_reference_slots__||legacyIds.size>__IFC_LIMIT_reference_slots__)fail('REFERENCE_LIMIT');
 let bytes=0;for(const id of legacyIds){bytes+=new TextEncoder().encode(id).length;if(bytes>__IFC_LIMIT_reference_id_bytes__)fail('REFERENCE_LIMIT');}
 let nextGeneration=state.nextGeneration;
 const mounted=new Map(),nodes=new Set(),counts=new Map(),edges=new Map(),resolved=new Map(),order=[],aliasGenerations=new Map();
 function count(meta){if(!meta.keyed)return;let scoped=counts.get(meta.scope);if(!scoped){scoped=new Map();counts.set(meta.scope,scoped);}const n=(scoped.get(meta.declaration)||0)+1;if(n>__IFC_LIMIT_reference_collection__)fail('REFERENCE_LIMIT');scoped.set(meta.declaration,n);}
 for(const input of attachments){
   const meta=referenceMeta(a,input.reference);
   if(!input.kinds.some(k=>referenceKind(k,meta.kind)))fail('REFERENCE_KIND');
   if(mounted.has(meta)||nodes.has(input.node))fail('REFERENCE_DUPLICATE_ATTACHMENT');nodes.add(input.node);count(meta);
   const old=state.mounted.get(meta),generation=old?.facts.node===input.node?old.generation:(nextGeneration=referenceNext(nextGeneration));
   const id='uix-ref-'+state.owner+'-'+meta.ordinal;if(legacyIds.has(id))fail('REFERENCE_ID_COLLISION');
   const facts={node:input.node,kinds:[...input.kinds],visible:input.visible,enabled:input.enabled,composite:input.composite,modal:input.modal};
   mounted.set(meta,{facts,generation,id});
 }
 for(const alias of aliases){
   const consumer=referenceMeta(a,alias.consumer),exported=referenceMeta(a,alias.exported);
   if(!referenceKind(exported.kind,consumer.kind))fail('REFERENCE_KIND');
   if(mounted.has(consumer))fail('REFERENCE_DUPLICATE_ATTACHMENT');
   if(edges.has(consumer))fail('REFERENCE_DUPLICATE_ALIAS');edges.set(consumer,exported);
 }
 // Each edge is visited once, including long chains and shared suffixes.
 for(const start of edges.keys()){
   let current=start;const path=[],visiting=new Set();
   while(edges.has(current)){
     if(resolved.has(current)){current=resolved.get(current);break;}
     if(visiting.has(current))fail('REFERENCE_ALIAS_CYCLE');visiting.add(current);path.push(current);current=edges.get(current);
   }
   for(let i=path.length-1;i>=0;i--){resolved.set(path[i],current);order.push(path[i]);}
 }
 for(const [meta,target]of resolved)if(mounted.has(target))count(meta);
 for(const meta of order){
   const next=edges.get(meta),nextGenerationOfTarget=aliasGenerations.get(next)?.generation??mounted.get(next)?.generation??0n,old=state.aliasGenerations.get(meta);
   const generation=old?.next===next&&old.nextGeneration===nextGenerationOfTarget?old.generation:(nextGeneration=referenceNext(nextGeneration));
   aliasGenerations.set(meta,{next,nextGeneration:nextGenerationOfTarget,generation});
 }
 return {state,revision:state.revision,nextRevision:referenceNext(state.revision),nextGeneration,mounted,aliases:resolved,aliasGenerations};
}
function referenceCandidate(a,candidate){
 const state=referenceState(a);if(!a.live||state.failed||state.root.retired)fail('REFERENCE_RETIRED');
 if(candidate.state!==state)fail('REFERENCE_OWNER');if(candidate.revision!==state.revision)fail('REFERENCE_STALE_CANDIDATE');return state;
}
function referencePublish(a,candidate){
 const state=referenceCandidate(a,candidate);
 state.mounted=candidate.mounted;state.aliases=candidate.aliases;state.aliasGenerations=candidate.aliasGenerations;state.nextGeneration=candidate.nextGeneration;state.revision=candidate.nextRevision;
}
function referenceDropAttachments(a){
 const state=a.references;if(!state)return;state.mounted=new Map();state.aliases=new Map();state.aliasGenerations=new Map();
 if(state.revision===referenceMaxCounter)state.failed=true;else state.revision++;
}
function referenceRelationship(a,candidate,source,kind,references,members=null){
 referenceCandidate(a,candidate);
 if(references.length>__IFC_LIMIT_reference_collection__||['for','aria-activedescendant'].includes(kind)&&references.length>1)fail('REFERENCE_LIMIT');
 const distinct=new Set(),ids=new Set();let invalidActiveDescendant=false;
 for(const value of references){
   const meta=referenceMeta(a,value);distinct.add(meta);if(distinct.size>__IFC_LIMIT_reference_relationships__)fail('REFERENCE_LIMIT');
   if(kind==='for'&&!referenceKind(meta.kind,'labelable')||kind==='aria-activedescendant'&&!['option','grid_cell'].includes(meta.kind))fail('REFERENCE_KIND');
   const target=candidate.aliases.get(meta)||meta,m=candidate.mounted.get(target);
   if(!m){if(kind==='aria-activedescendant')invalidActiveDescendant=true;continue;}
   if(kind==='aria-activedescendant'&&(!m.facts.visible||!(members?members.has(m.facts.node):m.facts.composite===source))){invalidActiveDescendant=true;continue;}
   ids.add(m.id);
 }
 return {ids:[...ids],invalidActiveDescendant};
}
function referenceFocusTicket(a,reference,preventScroll){
 const meta=referenceMeta(a,reference);if(!referenceKind(meta.kind,'focusable'))fail('REFERENCE_KIND');
 const state=meta.state,target=state.aliases.get(meta)||meta,m=state.mounted.get(target);
 return {reference,target:m?{meta:target,node:m.facts.node,generation:m.generation}:null,aliasGeneration:state.aliasGenerations.get(meta)?.generation,preventScroll};
}
function referenceFocusDecision(a,ticket,activeModal){
 const meta=referenceMeta(a,ticket.reference),state=meta.state;
 if(state.aliasGenerations.get(meta)?.generation!==ticket.aliasGeneration||!ticket.target)return {kind:'not_mounted'};
 const target=state.aliases.get(meta)||meta,m=state.mounted.get(target),captured=ticket.target;
 if(target!==captured.meta||!m||m.facts.node!==captured.node||m.generation!==captured.generation)return {kind:'not_mounted'};
 if(!m.facts.visible||!m.facts.enabled||!m.facts.kinds.some(k=>referenceKind(k,'focusable')))return {kind:'not_focusable'};
 if(activeModal!==null&&m.facts.modal!==activeModal)return {kind:'blocked_by_modal'};
 return {kind:'apply',node:m.facts.node,preventScroll:ticket.preventScroll};
}
"#;
