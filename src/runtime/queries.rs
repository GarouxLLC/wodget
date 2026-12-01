//! Query instances, host freshness and IO. Cursor merge itself is deterministic.
macro_rules! source {
    ($cancel:literal, $retire:literal) => { concat!(r#"
function queryAdvanced(cfg){return !!(cfg.query||cfg.options.cache||cfg.options.cursor||cfg.options.family);}
function queryProblem(code){const value=({CAP_DENIED:'denied',FORBIDDEN:'forbidden',NOT_FOUND:'not_found',SESSION_EXPIRED:'session_expired',AUTH_REQUIRED:'auth_required',PROTOCOL_ERROR:'protocol',VALUE_REJECTED:'budget',DOCUMENT_LIMIT:'budget',DOCUMENT_OWNER:'protocol',DOCUMENT_TYPE:'protocol',DOCUMENT_PHASE:'protocol',RESOURCE_BUDGET:'budget',TYPE_DENIED:'protocol',DUPLICATE_KEY:'protocol'})[code]||'unavailable';return {code:value,retry:value==='auth_required'?'explicit':['denied','forbidden','session_expired','protocol','budget'].includes(value)?'never':'safe'};}
function querySnapshot(r){return harden(r.status==='cancelled'?{tag:'Cancelled',value:null}:r.status==='error'?{tag:'Failed',value:queryProblem(r.failure?.code)}:r.status==='ready'?{tag:'Ready',value:r.data}:{tag:'Pending',value:null});}
function queryEntry(r,key=''){return harden({key,data:r.data,settled:querySnapshot(r),status:r.status,error:r.error,pending:r.pending,initial_loading:r.pending&&r.data===null,refreshing:r.pending&&r.data!==null&&!r.appending,appending:!!r.appending,complete:!!r.complete,capped:!!r.capped});}
function resourceRead(a,name,member){
 if(!Object.hasOwn(a.resources,name))fail('READ_DENIED');const r=a.resources[name],cfg=a.config.resources[name];
 if(member==='entries'&&cfg.options.family)return harden([...(r.members||new Map())].map(([k,v])=>queryEntry(v,k)));
 if(!['data','pending','error','status','settled','initial_loading','refreshing','appending','complete','capped'].includes(member))fail('READ_DENIED');
 if(member==='settled')return querySnapshot(r);return queryEntry(r)[member];
}
function queryCell(actor=null){return {actor,data:null,pending:false,error:null,failure:null,status:'idle',generation:0,key:null,revision:0,invalidation:0,controller:null,pages:0,seen:[],next:null,complete:false,capped:false,appending:false};}
function queryRetire(r,dispose=false){"#,$retire,r#"r.generation++;r.controller?.abort();r.controller=null;r.pending=false;r.appending=false;r.initializing=false;r.complete=false;r.capped=false;for(const v of r.members?.values()||[])queryRetire(v,true);r.members?.clear();for(const entry of r.cache?.values()||[])contentRelease(r.actor,entry);r.cache?.clear();if(dispose)contentRelease(r.actor,r);}
function querySignal(a,name){const r=a.resources[name],cfg=a.config.resources[name];
 if(cfg.options.family&&r.key==='family'){const cells=[...(r.members||new Map()).values()];r.pending=cells.some(c=>c.pending);r.error=cells.find(c=>c.error)?.error||null;r.failure=cells.find(c=>c.failure)?.failure||null;r.status=r.pending?'loading':r.error?'error':'ready';r.data=null;r.complete=cells.every(c=>c.complete);r.capped=cells.some(c=>c.capped);}
 r.revision++;invalidate(a,'resource:'+name);
}
// Pools are actor-lifetime owned and replacement disposes every pool. Including
// asynchronously loaded session metadata would change keys under in-flight
// initial queries and needlessly cancel sibling family members on refresh.
function queryIdentity(a,cfg,op,arg,watch,parents){return contentKey(a,[a.config.name,cfg.query||cfg.operation,cfg.operation,op.provider,arg,watch,parents]);}
function queryCacheDrop(a,name,predicate=()=>true){const cache=a.resources[name].cache;if(cache)for(const [key,e]of cache)if(predicate(e)){contentRelease(a,e);cache.delete(key);};}
function queryCachePut(a,name,cell,data,sequence){
 const cfg=a.config.resources[name],limits=cfg.options.cache;if(!limits)return;
 const root=a.resources[name],cache=root.cache||(root.cache=new Map()),bytes=utf8(contentKey(a,[cell.input,data,sequence,cell.identity]));
 if(bytes>limits.max_bytes)fail('RESOURCE_BUDGET');
 const pinned=new Set(cfg.options.family?[...root.members.values()].map(c=>c.identity):[root.identity]);
 const candidate=new Map(cache);candidate.delete(cell.identity);candidate.set(cell.identity,{input:cell.input,data,sequence,bytes,at:performance.now()});
 const size=()=>[...candidate.values()].reduce((n,e)=>n+e.bytes,0);
 while(candidate.size>limits.entries||size()>limits.max_bytes){const victim=[...candidate.keys()].find(k=>!pinned.has(k));if(victim===undefined)fail('RESOURCE_BUDGET');candidate.delete(victim);}
 // Actor-wide ceiling includes all resource pools, even separately named queries.
 const others=Object.values(a.resources).filter(r=>r!==root).reduce((n,r)=>n+[...(r.cache?.values()||[])].reduce((m,e)=>m+e.bytes,0),0);
 if(others+size()>__IFC_LIMIT_resource_bytes_grouped__)fail('RESOURCE_BUDGET');const added=candidate.get(cell.identity);contentRetain(a,added,[added.input,added.data]);for(const [key,entry]of cache)if(candidate.get(key)!==entry)contentRelease(a,entry);root.cache=candidate;
}
function queryInstall(a,name,cell,data,sequence){contentRetain(a,cell,[cell.input,cell.watch,data]);cell.data=data;Object.assign(cell,sequence);cell.pending=false;cell.appending=false;cell.status='ready';cell.error=null;cell.failure=null;querySignal(a,name);}
async function queryDeliver(a,name,cell,data,sequence,live){
 const cfg=a.config.resources[name];cell.initializing=!!cfg.ready;queryInstall(a,name,cell,data,sequence);
 if(cfg.ready){try{if((await dispatch(a,cfg.ready,[data],true))===false)fail('READY_FAILED');}finally{if(live()){cell.initializing=false;querySignal(a,name);}}}
}
function queryLoad(a,name,cell,append=false){
 const cfg=a.config.resources[name],root=a.resources[name],op=operation(a,cfg.operation,'query'),cursor=cfg.options.cursor;
 if(append&&(cell.pending||cell.complete||cell.capped||cell.data===null||cell.next===null))return;
 const arg=append?typedLocal(a,{...cell.input,[cursor.input]:cell.next},op.input):cell.input;
 const generation=++cell.generation,controller=new AbortController();cell.controller?.abort();cell.controller=controller;
 cell.pending=true;cell.appending=append;cell.error=null;cell.failure=null;cell.status='loading';querySignal(a,name);
 const live=()=>{flushResources(a);return a.live&&generation===cell.generation&&(cfg.options.family?root.members?.get(cell.familyKey)===cell:root===cell);};
 const duration=host.requestTimeout(op),timeout=duration===null?null:setTimeout(()=>controller.abort(),duration);
 const requestOwner={};contentRetain(a,requestOwner,arg);
 abortable(request(op,arg,controller.signal,null,undefined,{actor:a,holder:requestOwner,live}),controller.signal).then(async page=>{
   if(!live())return;
   let data=page,sequence={pages:1,seen:[],next:null,complete:true,capped:false};
   if(cursor){
     if(append&&cursor.revision&&cell.data[cursor.revision]!==page[cursor.revision])fail('CURSOR_REVISION');
     const next=page[cursor.next],more=page[cursor.more],seen=append?cell.seen.slice():[];
     if((more&&(next===null||next===arg[cursor.input]||seen.includes(next)))||(!more&&next!==null))fail('PROTOCOL_ERROR');
     if(more)seen.push(next);
     const rows=queryMerge(append?cell.data[cursor.items]:[],page[cursor.items],cursor.key,cursor.max_items,cursor.max_bytes,value=>contentKey(a,value));
     data=typedLocal(a,{...page,[cursor.items]:rows},cfg.type);
     if(utf8(contentKey(a,data))+utf8(JSON.stringify(seen))>cursor.max_bytes)fail('RESOURCE_BUDGET');
     const pages=append?cell.pages+1:1;
     sequence={pages,seen,next:more?next:null,complete:!more,capped:more&&(pages>=cursor.max_pages||rows.length>=cursor.max_items)};
   }
   queryCachePut(a,name,cell,data,sequence);
   await queryDeliver(a,name,cell,data,sequence,live);
 }).catch(e=>{if(!live())return;"#,$cancel,r#"cell.pending=false;cell.appending=false;cell.status='error';cell.failure={code:e.code||'RUNTIME_ERROR'};sessionResourceFailed(cell,e);cell.error=host.resourceFailure(cell.failure.code);if(e.code==='RESOURCE_BUDGET')cell.capped=true;querySignal(a,name);}).finally(()=>{contentRelease(a,requestOwner);clearTimeout(timeout);if(generation===cell.generation)cell.controller=null;});
}
function queryStart(a,name,cell,input,watch,parents,force=false){
 const cfg=a.config.resources[name],op=operation(a,cfg.operation,'query'),identity=queryIdentity(a,cfg,op,input,watch,parents),key=JSON.stringify([identity,a.resources[name].invalidation]);
 if(!force&&cell.key===key)return;
 const changed=cell.identity!==identity;contentRetain(a,cell,[input,watch,changed?null:cell.data]);cell.generation++;cell.controller?.abort();cell.controller=null;
 cell.key=key;cell.identity=identity;cell.input=input;cell.watch=watch;cell.parents=parents;cell.pages=0;cell.seen=[];cell.next=null;cell.complete=false;cell.capped=false;
 // No previous-generation data is authoritative, even during refresh.
 if(changed)cell.data=null;
 const root=a.resources[name],cached=root.cache?.get(identity),limits=cfg.options.cache;
 if(!force&&cached&&performance.now()-cached.at<limits.stale_ms){root.cache.delete(identity);root.cache.set(identity,cached);const generation=cell.generation;const live=()=>{flushResources(a);return a.live&&generation===cell.generation;};queryDeliver(a,name,cell,cached.data,cached.sequence,live).catch(e=>{if(live()){cell.status='error';cell.failure={code:e.code||'READY_FAILED'};cell.error=host.resourceFailure(cell.failure.code);querySignal(a,name);}});return;}
 queryLoad(a,name,cell);
}
function queryAdvancedRun(a,name){
 const cfg=a.config.resources[name],root=a.resources[name],op=operation(a,cfg.operation,'query');
 a.rendering=true;let enabled;try{enabled=typed(a.instance.resources[name].enabled(),'bool');}finally{a.rendering=false;}
 const parents=a.config.reactivity.data_parents[name].map(n=>a.resources[n]);
 if(!enabled||!parents.every(p=>!p.initializing&&(p.status==='ready'||p.status==='streaming'))){
   const key=enabled?'waiting':'disabled';if(root.key===key)return;queryRetire(root,true);root.key=key;root.data=null;root.pending=false;root.status=enabled?'waiting':'idle';root.error=null;root.failure=null;querySignal(a,name);return;
 }
 a.rendering=true;let spec;try{spec=a.instance.resources[name].inputs();}finally{a.rendering=false;}
 if(!Array.isArray(spec)||spec.length!==2)fail('TYPE_DENIED');
 const family=cfg.options.family,inputs=typedLocal(a,spec[0],family?{list:op.input}:op.input),watch=typedLocal(a,spec[1],cfg.watchType),revisions=parents.map(p=>p.revision);
 const all=family?inputs:[inputs];if(family&&all.length>family.max_instances)fail('RESOURCE_BUDGET');
 const keys=new Set();for(const input of all){if(cfg.options.cursor&&input[cfg.options.cursor.input]!==null)fail('PROTOCOL_ERROR');if(family){const k=input[family.key];if(keys.has(k))fail('DUPLICATE_KEY');keys.add(k);}}
 if(!family){queryStart(a,name,root,inputs,watch,revisions,!!root.force);root.force=false;return;}
 const old=root.members||new Map(),next=new Map();
 for(const input of all){const k=input[family.key],cell=old.get(k)||queryCell(a);cell.familyKey=k;next.set(k,cell);}
 for(const [k,cell]of old)if(!next.has(k))queryRetire(cell,true);
 root.members=next;root.key='family';
 for(const input of all){const cell=next.get(input[family.key]);queryStart(a,name,cell,input,watch,revisions,!!root.force||root.forceKeys?.has(cell.familyKey));}
 root.force=false;root.forceKeys?.clear();querySignal(a,name);
}
function queryRefresh(a,name,key=null){
 const cfg=a.config.resources[name],root=a.resources[name];
 if(!queryAdvanced(cfg)){root.key=null;}
 else if(key!==null){(root.forceKeys||=new Set()).add(key);queryCacheDrop(a,name,e=>e===root.cache?.get(root.members.get(key).identity));}
 else {root.force=true;queryCacheDrop(a,name);}
 a.dirtyResources.add(name);dirtyActors.add(a);schedule();
}
function queryCommand(a,command,name,key=null){
 flushResources(a);if(!Object.hasOwn(a.resources,name))fail('READ_DENIED');const cfg=a.config.resources[name],root=a.resources[name];operation(a,cfg.operation,cfg.kind);
 if(!queryAdvanced(cfg)){if(command!=='refresh'||key!==null)fail('READ_DENIED');queryRefresh(a,name);return;}
 if(command==='refresh'){
   if(key!==null&&(!cfg.options.family||!root.members?.has(key)))fail('READ_DENIED');
   queryRefresh(a,name,key);return;
 }
 if(command!=='append'||!cfg.options.cursor||!!cfg.options.family!==(key!==null))fail('READ_DENIED');
 const cell=key===null?root:root.members?.get(key);if(!cell)fail('READ_DENIED');queryLoad(a,name,cell,true);
}
function invalidateQuery(a,query,predicate){
 flushResources(a);const selected=[];
 // Evaluate predicates before committing any invalidations.
 for(const [name,cfg]of Object.entries(a.config.resources))if(cfg.query===query){const root=a.resources[name];operation(a,cfg.operation,'query');
   for(const [key,e]of root.cache||[])if(typed(predicate(e.input,e.data),'bool'))selected.push(()=>{contentRelease(a,e);root.cache.delete(key);});
   for(const cell of cfg.options.family?(root.members?.values()||[]):[root])if(Object.hasOwn(cell,'input')&&typed(predicate(cell.input,cell.data),'bool'))selected.push(()=>{const entry=root.cache?.get(cell.identity);if(entry)contentRelease(a,entry);root.cache?.delete(cell.identity);cell.key=null;cell.generation++;cell.controller?.abort();if(cfg.options.family)(root.forceKeys||=new Set()).add(cell.familyKey);else root.force=true;a.dirtyResources.add(name);dirtyActors.add(a);});
 }
 for(const apply of selected)apply();schedule();
}
"#) };
}
pub(crate) const SOURCE: &str = source!("", "");
pub(crate) const PROVIDER: &str = source!(
    "if(e.code==='CANCELLED'){cell.pending=false;cell.appending=false;cell.status='cancelled';cell.failure=null;cell.error=null;querySignal(a,name);return;}",
    "pnReadyRetire(r);"
);
