//! Query orchestration consumes the admitted dependency DAG, never source syntax.
macro_rules! source {
    ($cancel:literal, $accept_args:literal, $update:literal, $helpers:literal) => { concat!($helpers,r#"
function resourceUpdate(a,name,event,data=null,code=null){
 const r=a.resources[name],before=[r.status,r.data,r.error];
 if(!resourceTransitions[r.status]?.[event])fail('RESOURCE_TRANSITION');
 contentRetain(a,r,[event==='disable'||event==='block'?null:event==='item'||event==='chunk'?data:r.data,r.input,r.watch]);
 resourceTransition(r,event,data,code);
 const received=event==='item'||event==='chunk';if(received)r.revision++;
 if(received||before[0]!==r.status||before[1]!==r.data||before[2]!==r.error)invalidate(a,'resource:'+name);
}
function flushResources(a){
 if(!a.live||a.evaluatingResources)return;
 a.evaluatingResources=true;
 try{for(const name of a.config.reactivity.resource_order)if(a.dirtyResources.delete(name)){
   try{query(a,name);}catch(e){replaceResource(a.resources[name],null);resourceUpdate(a,name,'reject',null,e.code||'RUNTIME_ERROR');}
 }}
 finally{a.evaluatingResources=false;}
}
function replaceResource(r,key){queryRetire(r);r.key=key;}
function query(a,name){
 if(!behaviorEnabled(a,name)){const r=a.resources[name];if(r.key!=='disabled'){replaceResource(r,'disabled');resourceUpdate(a,name,'disable');}return;}
 if(queryAdvanced(a.config.resources[name]))return queryAdvancedRun(a,name);
 const cfg=a.config.resources[name],r=a.resources[name],op=operation(a,cfg.operation,cfg.kind);
 a.rendering=true;let enabled;try{enabled=typed(a.instance.resources[name].enabled(),'bool');}finally{a.rendering=false;}
 const parents=a.config.reactivity.data_parents[name].map(n=>a.resources[n]);
 const available=parents.every(p=>!p.initializing&&(p.status==='ready'||p.status==='streaming'));
 if(!enabled||!available){
   const key=enabled?'waiting':'disabled';if(key===r.key)return;
   replaceResource(r,key);resourceUpdate(a,name,enabled?'block':'disable');return;
 }
 a.rendering=true;let spec;try{spec=a.instance.resources[name].inputs();}finally{a.rendering=false;}
 if(!Array.isArray(spec)||spec.length!==2)fail('TYPE_DENIED');
 const arg=typedLocal(a,own(spec,'0'),op.input),watch=typedLocal(a,own(spec,'1'),cfg.watchType);
 const key=contentKey(a,[arg,watch,parents.map(p=>p.revision),r.invalidation]);
 if(key===r.key)return;
 replaceResource(r,key);
 const generation=r.generation,controller=new AbortController();r.controller=controller;
 resourceUpdate(a,name,'start');
 // Reconcile pending input changes before accepting IO, including changes queued
 // in the same microtask turn as a response. Own generations alone are insufficient.
 const live=()=>{flushResources(a);return a.live&&generation===r.generation;};
 const deadline=host.requestTimeout(op),timeout=deadline===null?null:setTimeout(()=>controller.abort(),deadline);
 const accept=async "#,$accept_args,r#"=>{
   if(!live())return;
   r.initializing=!!cfg.ready;
"#,$update,r#"   // Query success cannot acknowledge an unrelated action failure. Each action
   // retains its error until that action is attempted again.
   if(cfg.ready){
     try{if((await dispatch(a,cfg.ready,[data],true))===false)fail('READY_FAILED');}
     catch(e){if(generation===r.generation)resourceUpdate(a,name,'fail',null,e.code||'READY_FAILED');throw e;}
     finally{if(generation===r.generation){r.initializing=false;invalidate(a,'resource:'+name);}}
   }
 };
 const requestOwner={};contentRetain(a,requestOwner,[arg,watch]);
 request(op,arg,controller.signal,op.kind==='stream'?accept:null,undefined,{actor:a,holder:requestOwner,live}).then(async data=>{
   if(!live())return;
   if(op.kind==='query')await accept(data);
   if(live())resourceUpdate(a,name,'complete');
 }).catch(e=>{
   if(live()&&r.status!=='error'){"#,$cancel,r#"resourceUpdate(a,name,'fail',null,e.code||'RUNTIME_ERROR');sessionResourceFailed(r,e);}
 }).finally(()=>{contentRelease(a,requestOwner);clearTimeout(timeout);if(generation===r.generation)r.controller=null;});
}
"#) };
}
pub(crate) const SOURCE: &str = source!(
    "",
    "data",
    "   resourceUpdate(a,name,op.kind==='stream'?'chunk':'item',data);\n",
    ""
);
pub(crate) const PROVIDER: &str = source!(
    "if(e.code==='CANCELLED'){resourceUpdate(a,name,'cancel');return;}",
    "(data,committed=null)",
    r#"   if(committed){
     const ready=pnReadyPrepare(a,name,r,generation,cfg,data);
     try{resourceUpdate(a,name,op.kind==='stream'?'chunk':'item',data);ready.accept();committed();}
     catch(error){ready.drop();throw error;}
     return await ready.done;
   }
   resourceUpdate(a,name,op.kind==='stream'?'chunk':'item',data);
"#,
    r#"
// Stream acknowledgement is the resource commit, not completion of its ready
// handler. Keep handlers ordered and owned by the original resource generation.
function pnReadyRetire(r){
 const queue=r.pnReady;if(!queue)return;r.pnReady=null;queue.retired=true;
 for(let i=queue.head;i<queue.jobs.length;i++){const job=queue.jobs[i];contentRelease(queue.actor,job);job.data=null;job.resolve();}queue.jobs.length=0;queue.head=0;
}
function pnReadyPrepare(a,name,r,generation,cfg,data){
 if(!cfg.ready)return {done:Promise.resolve(),accept(){},drop(){}};
 let queue=r.pnReady;
 if(!queue||queue.generation!==generation){pnReadyRetire(r);queue={actor:a,generation,jobs:[],head:0,running:false,retired:false};r.pnReady=queue;}
 // The broker charges retained item bytes until this promise settles. This
 // additional bound limits queue metadata even for tiny scalar items.
 if(queue.jobs.length-queue.head>=__IFC_LIMIT_resource_jobs__)fail('VALUE_REJECTED');
 let resolve,reject;const done=new Promise((yes,no)=>{resolve=yes;reject=no;});
 done.catch(()=>{});
 const job={data,resolve,reject,cancelled:false};contentRetain(a,job,data);
 async function drain(){
  if(queue.running)return;queue.running=true;
  try{while(!queue.retired&&queue.head<queue.jobs.length){
   const next=queue.jobs[queue.head];queue.jobs[queue.head++]=null;
   try{if(!next.cancelled&&a.live&&generation===r.generation&&(await dispatch(a,cfg.ready,[next.data],true))===false)fail('READY_FAILED');next.resolve();}
   catch(error){if(a.live&&generation===r.generation&&r.status!=='error')resourceUpdate(a,name,'fail',null,error.code||'READY_FAILED');next.reject(error);}
   finally{contentRelease(a,next);next.data=null;}
  }}finally{queue.running=false;queue.jobs.length=0;queue.head=0;if(a.live&&generation===r.generation){r.initializing=false;invalidate(a,'resource:'+name);}}
 }
 return {done,accept(){queue.jobs.push(job);queueMicrotask(drain);},drop(){job.cancelled=true;contentRelease(a,job);job.data=null;job.resolve();}};
}
"#
);
