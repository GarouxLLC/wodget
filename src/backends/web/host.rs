//! Presentation callbacks supplied to the execution engine by the web host.
macro_rules! source {
    ($request:literal, $timeout:literal) => { concat!(r#"
const host={render,setStatus,
 actionAvailable:retryHostEvents,
 operationInput:(a,op,value)=>focusOperation(op)||scrollOperation(op)||editorOperation(op)||contentPlan(op.input).special?typedLocal(a,value,op.input):typed(value,op.input),
 request:"#,$request,r#",
 requestTimeout:op=>"#,$timeout,r#"op.provider.transport==='host'&&(op.kind==='stream'||['history_push','history_replace','external_open'].includes(op.provider.adapter))?null:__IFC_LIMIT_request_timeout_ms__,
 rejected:(a,code)=>setStatus(a,'Rejected: '+code),
 actionFailure:code=>code==='FORBIDDEN'?'You do not have permission to do that.':code==='NOT_FOUND'?'This record is no longer available. Reload to check.':code==='STALE_ACTION'?'Selection or input changed; the earlier operation may have completed.':code==='CONFLICT'?'This record changed. Reload before saving.':'Operation failed; a write may have completed. Reload to check.',
 resourceFailure:code=>code==='VALUE_REJECTED'?'Provider returned an invalid result.':'Could not load data. Try again.',
 actionComplete:(a,ready)=>setStatus(a,ready?'Loaded.':'Saved. The capability accepted this operation.')
};
"#) };
}
pub(crate) const SOURCE: &str = source!("browserRequest", "");
pub(crate) const EMBEDDED: &str = source!(
    "(op,arg,signal,onItem,evidence,context)=>browserRequest(op,arg,signal,onItem,evidence,context,()=>!pnRetired&&context.live())",
    "op.provider.transport==='neutral'&&op.kind==='stream'?null:"
);
