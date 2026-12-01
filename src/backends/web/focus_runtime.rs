//! Browser focus effects and caller lifetime. Attachment decisions stay in the
//! deterministic registry; no raw element is returned through this service.
pub(crate) const SOURCE: &str = r#"
function focusOperation(op){return op.kind==='mutation'&&op.provider.transport==='host'&&op.provider.adapter==='focus'&&op.provider.path===''&&op.provider.configuration==null;}
function focusOk(status){return harden({tag:'Ok',value:status});}
function focusError(code,message,retry='never'){return harden({tag:'Error',value:{code,retry,message}});}
function focusFailure(error){
 if(error?.code==='REFERENCE_RETIRED')return focusError('stale_owner','The target owner has retired.');
 if(error?.code==='REFERENCE_LIMIT')return focusError('limit_exceeded','The reference budget is exhausted.');
 if(['REFERENCE_OWNER','VALUE_REJECTED','REFERENCE_KIND'].includes(error?.code))return focusError('invalid_input','The target is not an owned focusable reference.');
 return focusError('io_failure','The browser could not inspect the focus target.','explicit');
}
function focusRequest(a,arg,signal,evidence){
 // Host routing is not dispatch of the browser mutation. A queued command can
 // still be cancelled without claiming that an effect was issued or refused.
 evidence.dispatched=false;evidence.refused=false;
 if(!a?.live||signal.aborted)return Promise.reject(Object.assign(Error('CANCELLED'),{code:'CANCELLED'}));
 // Retire older automatic restoration even when this explicit request is later
 // refused. Object identity avoids a wrapping counter or author-visible token.
 a.focusExplicitRevision={};
 // Only an admitted local request reaches this port. Even a later not-mounted
 // or stale-target request supersedes the previous command for this owner.
 a.focusPending?.finish(focusError('busy','A later focus request superseded this request.','explicit'));
 // Commit the requesting synchronous segment before capturing its attachment.
 // A rejected candidate must never redirect the command to the recovered view.
 a.focusCommitting=true;
 try{flushViews();}catch(error){return Promise.resolve(focusFailure(error));}finally{a.focusCommitting=false;}
 if(a.lastRenderSucceeded===false)return Promise.resolve(focusError('invalid_input','The candidate view was rejected.'));
 let ticket;try{ticket=referenceFocusTicket(a,arg.target,arg.prevent_scroll);}catch(error){return Promise.resolve(focusFailure(error));}
 return new Promise((resolve,reject)=>{
   const job={ticket,signal,evidence,done:false,finish(value,error=null){
     if(job.done)return;job.done=true;signal.removeEventListener('abort',cancel);a.lifetime.cleanup.delete(cancel);
     if(a.focusPending===job)a.focusPending=null;
     if(error)reject(error);else resolve(value);
   }};
   const cancel=()=>job.finish(null,Object.assign(Error('CANCELLED'),{code:'CANCELLED'}));
   a.focusPending=job;signal.addEventListener('abort',cancel,{once:true});a.lifetime.cleanup.add(cancel);
   if(!a.live||signal.aborted){cancel();return;}
   if(!a.focusScheduled){a.focusScheduled=true;queueMicrotask(()=>focusDrain(a));}
 });
}
function focusDrain(a){
 a.focusScheduled=false;const job=a.focusPending;if(!job||job.done)return;
 if(!a.live||job.signal.aborted){job.finish(null,Object.assign(Error('CANCELLED'),{code:'CANCELLED'}));return;}
 try{
   flushViews();if(job.done)return;
   if(a.lastRenderSucceeded===false){job.finish(focusError('invalid_input','The candidate view was rejected.'));return;}
   const meta=referenceMeta(a,job.ticket.reference),target=meta.state.aliases.get(meta)||meta,m=meta.state.mounted.get(target);
   if(m){
     const r=m.facts.node;
     if(!r.live||!r.lifetime.live||!a.root.contains(r.el)){job.finish(focusOk('not_mounted'));return;}
     Object.assign(m.facts,referencePresentationReader()(r));
   }
   const modal=modalStack.findLast(r=>r.live&&r.el.isConnected&&r.el.open&&r.el.matches(':modal'))??null;
   const decision=referenceFocusDecision(a,job.ticket,modal);
   if(decision.kind!=='apply'){job.finish(focusOk(decision.kind));return;}
   // Once issued, an exception cannot be reported as a known no-effect refusal.
   // The ordinary outcome bridge will preserve mutation uncertainty in that case.
   job.evidence.dispatched=true;job.evidence.refused=false;nativeFocusDepth++;
   try{decision.node.el.focus({preventScroll:decision.preventScroll});}finally{nativeFocusDepth--;}
   const focused=document.activeElement===decision.node.el;
   if(!focused)job.evidence.refused=true;
   job.finish(focusOk(focused?'focused':'not_focusable'));
 }catch(error){if(!job.evidence.dispatched)job.finish(focusFailure(error));else job.finish(null,error);}
}
"#;
