//! Browser IO evidence and action continuations around the pure outcome table.
macro_rules! source {
    ($delivery:literal, $cancelled:literal, $before_result:literal, $catch:literal) => { concat!(r#"
function abortable(promise,signal){
 return new Promise((resolve,reject)=>{
   const finish=(settle,value)=>{signal.removeEventListener('abort',abort);settle(value);};
   const abort=()=>finish(reject,Object.assign(new Error('CANCELLED'),{code:'CANCELLED'}));
   // Always observe IO rejection, including a signal already aborted by the
   // transport. Release the listener immediately even if IO never settles.
   promise.then(value=>finish(resolve,value),error=>finish(reject,error));
   if(signal.aborted)abort();else signal.addEventListener('abort',abort,{once:true});
 });
}
function classifyOutcome(kind,evidence,cancelled,error){
 const tag=outcomeTable[(kind==='mutation'?8:0)|(evidence.dispatched?4:0)|(evidence.refused?2:0)|(cancelled?1:0)];
 if(tag==='Unknown')return harden({tag,value:{id:'local-'+crypto.randomUUID()}});
 if(tag==='Cancelled')return harden({tag,value:null});
 const code=({CAP_DENIED:'denied',FORBIDDEN:'forbidden',NOT_FOUND:'not_found',CONFLICT:'conflict',SESSION_EXPIRED:'session_expired',AUTH_REQUIRED:'auth_required',PROTOCOL_ERROR:'protocol',REFERENCE_LOCAL_ONLY:'protocol',REFERENCE_OWNER:'protocol',VALUE_REJECTED:'budget',DOCUMENT_LIMIT:'budget',DOCUMENT_OWNER:'protocol',DOCUMENT_TYPE:'protocol',DOCUMENT_PHASE:'protocol',TYPE_DENIED:'protocol'})[error?.code]||'unavailable';
 return harden({tag:'Failed',value:{code,retry:code==='auth_required'?'explicit':['denied','forbidden','session_expired','protocol','budget'].includes(code)?'never':'safe'}});
}
async function settled(a,t,name,value,kind){
 current(a,t);const execution=executions.get(t),evidence={dispatched:false,refused:false};let controller=null,timeout=null;
 try {
   const op=operation(a,name,kind);if(!['query','mutation'].includes(kind))fail('CAP_DENIED');const arg=host.operationInput(a,op,value);
   if(execution.requestCancelled)fail('CANCELLED');
   controller=new AbortController();execution.controllers.add(controller);const deadline=host.requestTimeout(op);timeout=deadline===null?null:setTimeout(()=>controller.abort(),deadline);
   const context={actor:a,holder:execution,live:()=>a.live&&!execution.finished&&!execution.cancelled};
   const io=request(op,arg,controller.signal,null,evidence,context).then(result=>{"#,$before_result,r#"if(kind==='mutation')mutationAccepted(op,result);return result;});
   const result=await abortable(io,controller.signal);
"#, $delivery, r#"   return typedLocal(a,{tag:'Returned',value:result},{outcome:op.output});
 }catch(error){
"#,$catch,r#"   return classifyOutcome(kind,evidence,"#, $cancelled, r#",error);
 }finally{if(timeout!==null)clearTimeout(timeout);if(controller)execution.controllers.delete(controller);}
}
"#) };
}
pub(crate) const SOURCE: &str = source!("", "execution.requestCancelled", "", "");
pub(crate) const PROVIDER: &str = source!(
    "   current(a,t);if(pnRetired||controller.signal.aborted)fail('CANCELLED');\n",
    "execution.requestCancelled||controller?.signal.aborted||error?.code==='CANCELLED'",
    "if(pnRetired||controller.signal.aborted||!context.live()){execution.abort();fail('STALE_ACTION');}",
    "   if(evidence.pnSettled&&(execution.requestCancelled||controller?.signal.aborted)){execution.abort();fail('STALE_ACTION');}\n"
);
