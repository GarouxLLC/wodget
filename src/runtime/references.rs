//! Host-owned local reference values. No node or serialized token enters an actor.
pub(crate) const SOURCE: &str = r#"
const referenceBrands=new WeakMap();let referenceOwnerSequence=0n;
const referenceMaxCounter=18446744073709551615n;
function referenceNext(value){if(value>=referenceMaxCounter)fail('REFERENCE_LIMIT');return value+1n;}
function referenceKind(actual,expected){return actual===expected||expected==='element'||actual==='text_input'&&['labelable','focusable'].includes(expected);}
function referenceState(a){
 if(a.references)return a.references;
 if(a.probing)fail('REFERENCE_PHASE');
 referenceOwnerSequence=referenceNext(referenceOwnerSequence);
 const state={actor:a,owner:referenceOwnerSequence,revision:0n,nextSlot:0n,nextGeneration:0n,count:0,keyBytes:0,scopes:new Set(),mounted:new Map(),aliases:new Map(),aliasGenerations:new Map()};
 state.root={cell:null,retired:false,tables:new Map()};state.scopes.add(state.root);a.references=state;
 a.lifetime.cleanup.add(()=>{for(const scope of state.scopes){scope.retired=true;scope.tables.clear();}state.scopes.clear();state.mounted.clear();state.aliases.clear();state.aliasGenerations.clear();state.count=0;state.keyBytes=0;});
 return state;
}
function referenceScope(a,path){
 const state=referenceState(a);if(path===null)return state.root;
 if(typeof path!=='string')fail('REFERENCE_OWNER');
 const cell=instance(a,path);if(a.probing&&!cell.referenceScope)fail('REFERENCE_PHASE');if(!cell.referenceScope)cell.referenceScope={cell,retired:false,tables:new Map()};
 if(cell.referenceScope.retired)fail('REFERENCE_RETIRED');return cell.referenceScope;
}
function referenceBegin(a){
 if(!a.config.references&&!a.config.scopeReferences)return;
 const state=referenceState(a);a.preparation.references={state,count:0,keyBytes:0,created:[],tables:new Map(),records:new Map(),aliasRecords:new Map(),aliasCount:0};
}
function referenceRead(a,path,declaration,key){
 if(!a.live)fail('REFERENCE_RETIRED');
 const state=referenceState(a),scope=referenceScope(a,path),definitions=path===null?a.config.references:a.config.scopeReferences?.[scope.cell.id];
 if(!Number.isSafeInteger(declaration)||declaration<0||!definitions||!Object.hasOwn(definitions,declaration))fail('REFERENCE_DENIED');
 const def=definitions[declaration];
 if(def.key===null){if(key!==null)fail('REFERENCE_KEY');}else key=typed(key,def.key);
 const pending=a.preparation?.references;
 if(a.preparation&&!pending)fail('REFERENCE_PHASE');
 let staged=pending?.tables.get(scope)?.get(declaration),table=scope.tables.get(declaration);
 if(staged?.has(key))return staged.get(key);if(table?.has(key))return table.get(key);
 if(a.probing)fail('REFERENCE_PHASE');
 const bytes=typeof key==='string'?new TextEncoder().encode(key).length:0;
 if(state.count+(pending?.count||0)>=__IFC_LIMIT_reference_slots__||state.keyBytes+(pending?.keyBytes||0)+bytes>__IFC_LIMIT_reference_key_bytes__)fail('REFERENCE_LIMIT');
 const ordinal=referenceNext(state.nextSlot),revision=referenceNext(state.revision),value=harden({}),meta={state,scope,declaration,kind:def.kind,keyed:def.key!==null,ordinal,keyBytes:bytes,retired:false};
 // Never reuse an opaque identity, even when its candidate is rejected.
 state.nextSlot=ordinal;state.revision=revision;
 referenceBrands.set(value,meta);
 if(pending){
   if(!pending.tables.has(scope))pending.tables.set(scope,new Map());
   const scopes=pending.tables.get(scope);if(!scopes.has(declaration))scopes.set(declaration,new Map());
   scopes.get(declaration).set(key,value);pending.created.push(meta);pending.count++;pending.keyBytes+=bytes;
 }else{
   if(!table){table=new Map();scope.tables.set(declaration,table);}table.set(key,value);state.scopes.add(scope);state.nextSlot=ordinal;state.count++;state.keyBytes+=bytes;
 }
 return value;
}
function referenceType(value,kind){const meta=referenceBrands.get(value);if(!meta||!referenceKind(meta.kind,kind))fail('VALUE_REJECTED');return value;}
function referenceMeta(a,value,allowRetired=false){
 const meta=referenceBrands.get(value);if(!meta||meta.state.actor!==a)fail('REFERENCE_OWNER');
 if(!allowRetired&&(!a.live||meta.state.failed||meta.retired||meta.scope.retired||meta.scope.cell&&a.preparation?.references?.cells&&!a.preparation.references.cells.has(meta.scope.cell)))fail('REFERENCE_RETIRED');return meta;
}
function referenceCommitAllocation(a){
 const p=a.preparation?.references;if(!p||p.committed)return;
 const state=p.state;
 for(const [scope,tables]of p.tables){state.scopes.add(scope);for(const [index,entries]of tables){let table=scope.tables.get(index);if(!table){table=new Map();scope.tables.set(index,table);}for(const [key,value]of entries)table.set(key,value);}}
 state.count+=p.count;state.keyBytes+=p.keyBytes;p.committed=true;
}
function referenceAbortAllocation(p){if(!p||p.committed)return;for(const meta of p.created)meta.retired=true;}
function referenceRetireScopes(a){
 const state=a.references;if(!state)return;
 const retained=new Set(a.instances.values());
 for(const scope of state.scopes){if(!scope.cell||retained.has(scope.cell))continue;scope.retired=true;state.scopes.delete(scope);
   for(const table of scope.tables.values())for(const value of table.values()){const meta=referenceBrands.get(value);meta.retired=true;state.count--;state.keyBytes-=meta.keyBytes;state.mounted.delete(meta);state.aliases.delete(meta);state.aliasGenerations.delete(meta);}
   scope.tables.clear();
 }
}
// Capture equality must distinguish opaque values without exposing their identity
// through source JSON/text conversion. Every ordinary value has a disjoint tag.
function localSnapshot(value){
 let count=0,bytes=0;
 // Captures combine already-checked values (including handler and policy slots)
 // under internal arrays. Allow those wrappers/duplicates beyond one value's
 // codec budget, without making source value admission more permissive.
 function visit(v,depth){
   if(depth>__IFC_LIMIT_snapshot_depth__||++count>__IFC_LIMIT_snapshot_nodes__)fail('VALUE_REJECTED');const ref=referenceBrands.get(v);
   if(ref)return ['reference',String(ref.state.owner),String(ref.ordinal)];
   if(contentBranded(v))return ['content',contentStore.snapshot(v)];
   if(v===null)return ['null'];
   if(typeof v==='string'){bytes+=new TextEncoder().encode(v).length;if(bytes>__IFC_LIMIT_snapshot_bytes__)fail('VALUE_REJECTED');return ['text',v];}
   if(typeof v==='number'||typeof v==='boolean')return [typeof v,v];
   if(Array.isArray(v))return ['list',v.map(x=>visit(x,depth+1))];
   if(v&&typeof v==='object'){const keys=Object.keys(v);if(keys.length>__IFC_LIMIT_snapshot_nodes__-count)fail('VALUE_REJECTED');return ['record',keys.sort().map(k=>{bytes+=new TextEncoder().encode(k).length;if(bytes>__IFC_LIMIT_snapshot_bytes__)fail('VALUE_REJECTED');return [k,visit(own(v,k),depth+1)];})];}
   fail('VALUE_REJECTED');
 }
 return JSON.stringify(visit(value,0));
}
"#;
