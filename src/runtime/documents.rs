//! Ownership bridge between immutable content values and runtime lifecycle roots.
//! No parsing is performed by assignment, props, validation or root replacement.
pub(crate) const SOURCE: &str = r#"
let contentStore=null;const contentRoots=new WeakMap();
function contentState(a){
 if(!a||!a.live||a.contentRetired)fail('DOCUMENT_OWNER');
 if(a.contentActor)return a.contentActor;
 if(a.probing)fail('DOCUMENT_PHASE');
 contentStore??=createDocumentValueStore();const owner=contentStore.actor();a.contentActor=owner;
 a.lifetime.cleanup.add(()=>{if(a.contentRetired)return;a.contentRetired=true;contentStore.retire(owner);});
 return owner;
}
function contentBranded(value){return contentStore?.branded(value)??false;}
function contentObserve(a,token,value){
 if(token!==null&&token!==undefined&&contentStore){
  const execution=executions.get(token);if(!execution||execution.actor!==a||execution.finished)fail('ACTION_DENIED');
  const temporary={};try{contentRetain(a,temporary,value);contentAdopt(a,execution,temporary);}finally{contentRelease(a,temporary);}
 }
 return value;
}
function contentFromText(a,holder,value){const entry=contentRoot(a,holder);try{return contentStore.importDecoded(entry.owner,entry.root,'doc_text',value,utf8(JSON.stringify(value)),null);}catch(e){fail(['Limit','limit_exceeded'].includes(e.message)?'DOCUMENT_LIMIT':'VALUE_REJECTED');}}
function contentKey(a,value){return JSON.stringify(value,(_key,v)=>contentBranded(v)?contentStore.key(contentState(a),v):v);}
function contentCheck(a,value,type){try{return contentStore?.check(contentState(a),value,type)??fail('DOCUMENT_TYPE');}catch(e){if(e.code)throw e;fail(e.message==='Owner'||e.message==='Retired'?'DOCUMENT_OWNER':'DOCUMENT_TYPE');}}
function contentRoot(a,holder){
 const owner=contentState(a);let entry=contentRoots.get(holder);
 if(entry){if(entry.actor!==a)fail('DOCUMENT_OWNER');return entry;}
 entry={actor:a,owner,root:contentStore.open(owner)};contentRoots.set(holder,entry);return entry;
}
function contentRelease(a,holder){
 const entry=contentRoots.get(holder);if(!entry)return;if(entry.actor!==a)fail('DOCUMENT_OWNER');
 if(!a.contentRetired)contentStore.close(entry.owner,entry.root);contentRoots.delete(holder);
}
function contentTransfer(a,source,target){
 const entry=contentRoots.get(source);if(entry&&entry.actor!==a)fail('DOCUMENT_OWNER');
 contentRelease(a,target);if(entry){contentRoots.set(target,entry);contentRoots.delete(source);}
}
function contentDisposeScopes(a,instances,keep){for(const [path,cell]of instances||[])if(!keep?.has(path))for(const field of Object.values(cell.state))contentRelease(a,field);}
function contentRetain(a,holder,value){
 if(!contentStore)return;
 const values=new Set(),pending=[value],seen=new Set();let work=0;
 while(pending.length){const v=pending.pop();if(!completeValues&&++work>__IFC_LIMIT_document_reference_work__)fail('DOCUMENT_LIMIT');
  if(v&&typeof v==='object'){if(seen.has(v))continue;seen.add(v);}
  if(contentBranded(v)){contentCheck(a,v,null);values.add(v);}
  else if(v&&typeof v==='object'){if(Array.isArray(v)){for(let i=0;i<v.length;i++)pending.push(own(v,String(i)));}else for(const key of Object.keys(v))pending.push(own(v,key));}
 }
 if(values.size===0){contentRelease(a,holder);return;}
 const created=!contentRoots.has(holder),entry=contentRoot(a,holder);try{contentStore.set(entry.owner,entry.root,[...values]);}catch(e){if(created)contentRelease(a,holder);fail(e.message==='Owner'||e.message==='Retired'?'DOCUMENT_OWNER':'DOCUMENT_LIMIT');}
}
function contentImport(a,holder,type,raw,policy){
 policy??=documentLinkPolicy(a);
 const created=!contentRoots.has(holder),entry=contentRoot(a,holder);try{return contentStore.import(entry.owner,entry.root,type,raw,policy);}catch(e){if(created)contentRelease(a,holder);fail(['Owner','Retired'].includes(e.message)?'DOCUMENT_OWNER':['Limit','limit_exceeded'].includes(e.message)?'DOCUMENT_LIMIT':'VALUE_REJECTED');}
}
"#;
