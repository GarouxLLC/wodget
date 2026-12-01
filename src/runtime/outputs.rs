//! Bounded post-commit output delivery. No native event or activation token crosses it.
pub(crate) const SOURCE: &str = r#"
function emitOutput(a,token,id,payload,args){
 current(a,token);const execution=executions.get(token),binding=a.config.outputs[execution.name]?.[id];
 if(!binding)fail('OUTPUT_DENIED');typedLocal(a,payload,binding.type);
 if(!Array.isArray(args))fail('TYPE_DENIED');
 const parameters=binding.target===null?[]:a.config.actions[binding.target];
 if(!parameters||args.length!==parameters.length)fail('TYPE_DENIED');
 const checked=args.map((v,i)=>typedLocal(a,v,parameters[i].ty));
 if(execution.outputs.length>=__IFC_LIMIT_outputs_per_execution__||(a.pendingOutputs||0)>=__IFC_LIMIT_outputs_per_actor__)fail('OUTPUT_LIMIT');
 const cell=execution.scope===null?null:instance(a,execution.scope),scope=execution.owner?.scope;
 const owner={scope:scope||a.lifetime,current:()=>a.live&&(!scope||scope.live)&&(cell===null||a.instances.get(execution.scope)===cell)};
 const job={target:binding.target,args:checked,owner};contentRetain(a,job,checked);execution.outputs.push(job);a.pendingOutputs=(a.pendingOutputs||0)+1;
}
function finishOutputs(a,execution,success){
 const entries=execution.outputs.splice(0);
 if(!success||a.lastRenderSucceeded===false){for(const job of entries)contentRelease(a,job);a.pendingOutputs=(a.pendingOutputs||0)-entries.length;return;}
 if(!entries.length)return;
 (a.outputQueue??=[]).push(...entries);
 if(a.outputScheduled)return;a.outputScheduled=true;
 queueMicrotask(()=>{
   try{while(a.outputQueue.length){const job=a.outputQueue.shift();a.pendingOutputs--;try{if(job.target!==null&&job.owner.current())dispatch(a,job.target,job.args,false,job.owner).catch(e=>host.rejected(a,e.code||'OUTPUT_FAILED'));}catch(e){host.rejected(a,e.code||'OUTPUT_FAILED');}finally{contentRelease(a,job);}}}
   finally{a.outputScheduled=false;}
 });
}
"#;
