//! Action concurrency and ownership; presentation and transport are host ports.
pub(crate) const SOURCE: &str = r#"
function actionOwnerScopes(owner){return owner?[...new Set([owner.scope,...(owner.scopes||[])])]:[];}
function dispatch(a,name,args=[],ready=false,owner=null,dequeued=false,admission=null){
 const state=a.actions[name],policy=a.config.actionPolicies[name];if(!state||!Object.hasOwn(a.instance.actions,name))fail('ACTION_DENIED');
 admission??=owner?.admit;if(admission&&!admission())return Promise.resolve(false);
 if(policy.lifetime==='actor'&&!owner?.retainOwner&&!owner?.admissionOnly)owner=null;
 const behavior=a.behaviorActions.get(name);if(behavior){if(!behavior.owner?.live)return Promise.resolve(false);const scope=behavior.owner,caller=owner;owner={scope,retainOwner:caller?.retainOwner,admissionOnly:caller?.admissionOnly,admitted:caller?.admitted,scopes:caller?.retainOwner||caller?.admissionOnly?actionOwnerScopes(caller):[],current:()=>scope.live&&behavior.owner===scope&&(!caller||caller.current())};}
 const parameters=a.config.actions[name];if(args.length!==parameters.length)fail('TYPE_DENIED');
 const checked=args.map((v,i)=>typedLocal(a,v,parameters[i].ty));
 if(!a.live||owner&&!owner.current())return Promise.resolve(false);
 if(state.active.size||!dequeued&&state.queue.length){
   if(policy.concurrency==='drop')return Promise.resolve(false);
   if(policy.concurrency==='latest')for(const execution of state.active)execution.abort();
   if(policy.concurrency==='queue'){
     if(state.queue.length>=__IFC_LIMIT_action_concurrency__)fail('ACTION_LIMIT');
     return new Promise(resolve=>{
       const job={args:checked,ready,owner,admission,resolve,cancelled:false,abort(){if(this.cancelled)return;this.cancelled=true;state.queue=state.queue.filter(j=>j!==this);a.executions.delete(this);for(const scope of actionOwnerScopes(owner))scope.executions.delete(this);contentRelease(a,this);resolve(false);}};
       contentRetain(a,job,checked);
       state.queue.push(job);a.executions.add(job);for(const scope of actionOwnerScopes(owner))scope.executions.add(job);
     });
   }
 }
 if(state.active.size>=__IFC_LIMIT_action_concurrency__)fail('ACTION_LIMIT');
 const scope=policy.scope===null?null:checked[0];
 if(scope!==null&&instance(a,scope).id!==policy.scope)fail('SCOPE_DENIED');
 if(owner?.admissionOnly&&(!a.live||!owner.current()||admission&&!admission()))return Promise.resolve(false);
 // A host receipt acknowledges issuance, not completion or queue insertion.
 const argsOwner={};contentRetain(a,argsOwner,checked);
 try{owner?.admitted?.();}catch(e){contentRelease(a,argsOwner);throw e;}
 // Receipt ownership constrains queued admission. Once issued, actor lifetime
 // may outlive the host; an ordinary behavior still retains its own scope.
 if(owner?.admissionOnly&&policy.lifetime==='actor'&&!owner.retainOwner){
  if(behavior){const scope=behavior.owner;owner={scope,current:()=>scope.live&&behavior.owner===scope};}else owner=null;
 }
 const generation=++state.generation;
 const token=harden({}),execution={id:++nextExecution,actor:a,scope,owner,cancelled:false,controllers:new Set(),versions:new Map((a.config.dependencies[name]||[]).map(k=>scope!==null&&k.startsWith('state:$')?'scope:'+scope+':'+k.slice(6):k).map(k=>[k,version(a,k)])),abort(){if(this.cancelled)return;this.cancelled=true;for(const c of this.controllers)c.abort();if(this.owner?.retainOwner)this.retire?.();}};
 executions.set(token,execution);a.executions.add(execution);for(const scope of actionOwnerScopes(owner))scope.executions.add(execution);state.active.add(execution);state.pending=true;state.error=null;state.failure=null;invalidate(a,'action:'+name);
 execution.name=name;execution.outputs=[];
 const finish=(success=false)=>{
   if(execution.finished)return;execution.finished=true;
   contentRelease(a,argsOwner);contentRelease(a,execution);
   a.executions.delete(execution);for(const scope of actionOwnerScopes(owner))scope.executions.delete(execution);executions.delete(token);state.active.delete(execution);state.pending=state.active.size>0;
   invalidate(a,'action:'+name);
   const continueAfterCommit=()=>{
    // Retirement always reaches the queue. A view or output fault after
    // commit still propagates to whoever finished this execution.
    try{flushViews();finishOutputs(a,execution,success&&!execution.cancelled);}finally{
    // A queued caller always receives an answer. A job that cannot start is
    // refused on its own: it neither escapes into the finishing execution
    // nor strands the jobs queued behind it.
    while(!state.active.size&&state.queue.length){const job=state.queue.shift();a.executions.delete(job);for(const scope of actionOwnerScopes(job.owner))scope.executions.delete(job);const refused=e=>{job.resolve(false);if(a.live)host.rejected(a,e?.code||'RUNTIME_ERROR');};try{if(job.cancelled||!a.live||job.owner&&!job.owner.current()||job.admission&&!job.admission()){job.resolve(false);}else{dispatch(a,name,job.args,job.ready,job.owner,true,job.admission).then(job.resolve,refused);}}catch(e){refused(e);}finally{contentRelease(a,job);} }
    host.actionAvailable?.(a);
    }
   };
   if(a.rendering)queueMicrotask(continueAfterCommit);else continueAfterCommit();
 };
 let releaseObservation;const observationRetired=owner?.retainOwner?new Promise(resolve=>{releaseObservation=resolve;}):null;
 execution.retire=()=>{try{finish(false);}finally{releaseObservation?.(false);}};
 const success=()=>{if(generation===state.generation&&a.live&&!execution.cancelled&&(!owner||owner.current()))host.actionComplete(a,ready);finish(true);return !execution.cancelled;};
 // Host callbacks are ports and may throw. A started execution is retired
 // whatever they do: a completion callback that throws is this action's
 // failure, as it already was on the synchronous path, and a failure
 // callback that throws still releases the action before it propagates.
 const failure=e=>{try{const stale=execution.cancelled||owner&&!owner.current()||e.code==='STALE_ACTION';if(generation===state.generation){state.failure={code:stale?'STALE_ACTION':e.code||'RUNTIME_ERROR'};state.error=host.actionFailure(state.failure.code);if(a.live)host.rejected(a,state.failure.code);}}finally{finish();}return false;};
 const complete=()=>{try{return success();}catch(e){return failure(e);}};
 try{const result=a.instance.actions[name](token,...checked);if(result&&typeof result.then==='function'){schedule();const completed=result.then(complete,failure);return observationRetired?Promise.race([completed,observationRetired]):completed;}return Promise.resolve(success());}
 catch(e){return Promise.resolve(failure(e));}
}
"#;
