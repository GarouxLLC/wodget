macro_rules! source {
    ($delivery:literal, $read:literal, $write:literal) => { concat!(r#"
const apiFor=a=>harden({
 viewBinding:(binding,read)=>{if(!a.rendering||!Object.hasOwn(a.config.viewBindings,binding)||typeof read!=='function')fail('VIEW_BINDING');try{return read();}catch(e){const code=typeof e?.code==='string'&&/^[A-Z][A-Z0-9_]{0,63}$/.test(e.code)?e.code:'RUNTIME_ERROR';throw Object.assign(Error(code),{code,binding:Object.hasOwn(a.config.viewBindings,e?.binding)?e.binding:binding});}},
 reference:(path,declaration,key)=>referenceRead(a,path,declaration,key),
 emit:(t,id,payload,args)=>emitOutput(a,t,id,payload,args),
 iterate:(t,items,limit)=>{current(a,t);const e=executions.get(t);if(!Array.isArray(items)||!Number.isInteger(limit)||limit<1||limit>__IFC_LIMIT_action_loop_iterations__||items.length>limit)fail('ITERATION_LIMIT');e.iterations=(e.iterations||0)+items.length;if(e.iterations>__IFC_LIMIT_action_iterations__)fail('ITERATION_LIMIT');return harden([...items]);},
 formOp:(name,type,...args)=>formOpActor(a,name,type,...args),
 parseScalar:scalarParse,
 addScalar:scalarAdd,
 convert:(op,args)=>convertValue(op,args),
 decodeJson:(raw,type)=>decodeJson(raw,type),
 encodeJson:(value,type,alias)=>encodeJson(value,type,alias),
 compareValue:(t,x,y)=>valueCompare(t,typed(x,t),typed(y,t)),
 project:projectValues,
 pure:(name,args,type)=>pureValue(name,args,type,a),
 changes:(type,before,edited)=>patchChanges(type,before,edited,a),
 contentEqual:(left,right)=>{contentCheck(a,left,null);contentCheck(a,right,null);return contentStore.equal(contentState(a),left,right);},
 contentConvert:(value,kind)=>contentStore.convert(contentState(a),value,kind),
 contentLength:value=>{contentCheck(a,value,'doc_text');return Array.from(contentStore.read(contentState(a),value)).length;},
 patchEmpty:v=>Object.keys(v).length===0,
 scope:(id,path)=>instanceScope(a,id,path),
 scopeState:(path,name,t=null)=>{const cell=instance(a,path);if(!Object.hasOwn(cell.state,name))fail('STATE_DENIED');return contentObserve(a,t,cell.state[name].value);},
 setScope:(t,path,field,value)=>{current(a,t);if(executions.get(t).scope!==path)fail('SCOPE_DENIED');const key=setScope(a,path,field,value);if(executions.get(t).versions.has(key))executions.get(t).versions.set(key,version(a,key));},
 state:(name,t=null)=>{if(typeof name!=='string'||!Object.hasOwn(a.config.state,name))fail('STATE_DENIED');return contentObserve(a,t,a.config.state[name].value);},
 read:(store,field)=>{const p=program.policy.actors[a.config.name];if(!a.config.reads.includes(store)||!p.reads.includes(store)||!program.data[store]||!Object.hasOwn(program.data[store].fields,field))fail('READ_DENIED');"#,$read,r#"return program.data[store].fields[field].value;},
 resource:(name,member,t=null)=>contentObserve(a,t,resourceRead(a,name,member)),
 queryCommand:(t,command,name,key)=>{current(a,t);queryCommand(a,command,name,key);},
 invalidateQuery:(t,query,predicate)=>{current(a,t);invalidateQuery(a,query,predicate);},
 action:(name,member)=>{if(!Object.hasOwn(a.actions,name)||!['pending','error'].includes(member))fail('READ_DENIED');return a.actions[name][member];},
 current:t=>current(a,t),
 set:(t,path,value)=>{current(a,t);setState(a,path,value);const key="state:"+path[0];if(executions.get(t).versions.has(key))executions.get(t).versions.set(key,version(a,key));schedule();},
 invoke:(t,name,value)=>{
   const p=program.policy.actors[a.config.name];if(!a.config.uses.includes(name)||!p.uses.includes(name))fail('CAP_DENIED');current(a,t);
   const cap=program.policy.capabilities[name];if(!cap)fail('CAP_DENIED');"#,$write,r#"const field=program.data[cap.store].fields[cap.field];field.value=typed(value,field.type);changed(a,cap.store,cap.field,t);return harden({ok:true});
 },
 mutate:async(t,name,value)=>{
   current(a,t);const op=operation(a,name,'mutation');const arg=host.operationInput(a,op,value);
   const controller=new AbortController(),execution=executions.get(t),deadline=host.requestTimeout(op),timeout=deadline===null?null:setTimeout(()=>controller.abort(),deadline);execution.controllers.add(controller);
   try {const result=await request(op,arg,controller.signal,null,undefined,{actor:a,holder:execution,live:()=>a.live&&!execution.finished&&!execution.cancelled});"#,$delivery,r#"mutationAccepted(op,result);return result;}finally{clearTimeout(timeout);execution.controllers.delete(controller);}
 },
 settled:(t,name,value,kind)=>settled(a,t,name,value,kind),
 cancelAction:(t,name)=>{current(a,t);if(!Object.hasOwn(a.actions,name))fail('ACTION_DENIED');const scope=executions.get(t).scope;for(const execution of a.actions[name].active){if(execution.scope!==scope)continue;execution.requestCancelled=true;for(const controller of execution.controllers)controller.abort();}for(const job of [...a.actions[name].queue]){const policy=a.config.actionPolicies[name];if((policy.scope===null?null:job.args[0])===scope)job.abort();}},
 cancel:(t,name)=>{current(a,t);if(!Object.hasOwn(a.resources,name))fail('READ_DENIED');const r=a.resources[name];queryRetire(r);resourceUpdate(a,name,'cancel');},
 refresh:(t,name)=>{current(a,t);queryCommand(a,'refresh',name);}
});

"#) };
}
pub(crate) const SOURCE: &str = source!("", "", "");
pub(crate) const PROVIDER: &str = source!(
    "current(a,t);if(pnRetired||controller.signal.aborted){execution.abort();fail('STALE_ACTION');}",
    "pnRelayRequire(a.config.name,'shared_read',store+'.'+field);",
    "pnRelayRequire(a.config.name,'shared_write',name);"
);
