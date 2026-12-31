//! Closed gesture-gated services; app code never receives a gesture token.
use super::service_contracts as schema;
use crate::{
    Diagnostic,
    ast::*,
    providers::{Binding, Transport},
    values::Scalar,
};

/// Called only for an explicit selection-v1 grant after exact source/policy
/// matching. The ordinary host adapter never obtains a file capability.
pub(crate) fn picker_schema(
    input: Option<&std::collections::BTreeMap<String, String>>,
    row: &std::collections::BTreeMap<String, String>,
    file: &str,
) -> bool {
    input.is_some_and(|r| r.len() == 1 && r.get("multiple").is_some_and(|t| t == "bool"))
        && row.get(file).is_some_and(|s| s == "local::file")
        && row.iter().all(|(k, v)| {
            k == file
                || matches!(
                    (k.as_str(), v.as_str()),
                    ("size", "number") | ("selection_id" | "name" | "media_type", "text")
                )
        })
}

/// Some(true) observes the whole printed document; Some(false) only the input.
pub(crate) fn observation(binding: &Binding, kind: OperationKind) -> Option<bool> {
    if binding.transport != Transport::Host
        || kind != OperationKind::Mutation
        || !binding.path.is_empty()
        || binding.configuration.is_some()
    {
        return None;
    }
    match binding.adapter.as_deref() {
        Some("clipboard_write") => Some(false),
        Some("print_page") => Some(true),
        _ => None,
    }
}
pub(super) fn admit(p: &Program, op: &Operation, b: &Binding) -> Result<Binding, Diagnostic> {
    let error = || {
        Diagnostic::new(
            "HOST_SCHEMA",
            "activation service requires its exact UIX-06 input and service-result schema, with no path or configuration",
            0,
            0,
        )
    };
    if !p.native_profile {
        return Err(Diagnostic::new(
            "UIX_PROFILE",
            "activation services require web-uix-1",
            0,
            0,
        ));
    }
    let document = observation(b, op.kind).ok_or_else(error)?;
    let input = schema::fields(p, &op.input).ok_or_else(error)?;
    let valid = if document {
        input.is_empty()
    } else {
        input.len() == 1
            && matches!(input.get("text"),Some(Type::Record(name)) if matches!(p.scalars.get(name),Some(Scalar::Text{max_utf8_bytes,..}) if *max_utf8_bytes<=crate::limits::named_text_bytes()))
    };
    if !valid
        || !schema::result(p, &op.output, |ty| {
            schema::enumeration(
                p,
                ty,
                if document {
                    &["requested"]
                } else {
                    &["copied"]
                },
            )
        })
    {
        return Err(error());
    }
    Ok(b.clone())
}

pub(crate) const SOURCE: &str = r#"
function activationOperation(op){return op.kind==='mutation'&&op.provider.transport==='host'&&['clipboard_write','print_page'].includes(op.provider.adapter)&&op.provider.path===''&&op.provider.configuration==null;}
function activationRequest(op,arg,event,evidence){
 evidence.dispatched=false;evidence.refused=false;
 if(!activationOperation(op))fail('CAP_DENIED');
 if(!event.isTrusted||!navigator.userActivation?.isActive)return focusError('activation_required','A new native user activation is required.');
 const clipboard=op.provider.adapter==='clipboard_write';
 if(clipboard?typeof navigator.clipboard?.writeText!=='function':typeof window.print!=='function')return focusError('unsupported','This browser service is unavailable.');
 const denied=error=>{if(['NotAllowedError','SecurityError'].includes(error?.name)){evidence.refused=true;return focusError('denied','The browser refused this operation.');}throw error;};
 try{
  evidence.dispatched=true;
  // Admission, view flushing and checked argument evaluation have completed.
  // Issue synchronously here, before yielding the native activation task.
  const result=clipboard?navigator.clipboard.writeText(arg.text):window.print();
  return Promise.resolve(result).then(()=>focusOk(clipboard?'copied':'requested'),denied);
 }catch(error){return denied(error);}
}
function installActivation(a,r,listen,deliver){
 const binding=r.n.events.activation;if(!binding?.activation)return;
 listen('click',event=>{
  if(a.rendering||dialogSyncing||nativeFocusDepth||!a.live||!r.live||!r.el.isConnected||nativeBlocked(r.el)||event.defaultPrevented)return;
  if(recoveryTarget(event.target)||!admitInteraction(a,r,binding,null,false,false,false))return;
  const slots=[...binding.activation.captures,...binding.captures],snapshot=localSnapshot(slots.map(i=>r.v[i]));
  const current=()=>a.live&&r.live&&r.lifetime.live&&r.el.isConnected&&!nativeBlocked(r.el)&&localSnapshot(slots.map(i=>r.v[i]))===snapshot;
  const captured=binding.captures.map(i=>r.v[i]);
  const finish=payload=>{queueMicrotask(()=>{if(current())deliver('activation',payload,{captures:captured,current,slots,snapshot});});};
  a.activationJobs??=new Set();
  if(r.activationPending||a.activationJobs.size>=__IFC_LIMIT_activation_jobs__){finish({tag:'Returned',value:focusError('busy','The activation request limit is reached.','explicit')});return;}
  const controller=new AbortController(),evidence={dispatched:false,refused:false},job={controller};
  r.activationPending=job;a.activationJobs.add(job);const cancel=()=>controller.abort();r.lifetime.cleanup.add(cancel);
  const timeout=setTimeout(cancel,__IFC_LIMIT_request_timeout_ms__);
  (async()=>{
   try{
    flushViews();if(!current())return;
    if(!admitInteraction(a,r,binding,null,false,false,false))return;
    const op=operation(a,binding.activation.operation,'mutation');
    a.rendering=true;let args;try{args=a.instance.events[binding.activation.evaluator](null,harden(binding.activation.captures.map(i=>r.v[i])));}finally{a.rendering=false;a.nextInstances=null;}
    if(!Array.isArray(args)||args.length!==1)fail('TYPE_DENIED');const arg=host.operationInput(a,op,args[0]);
    const io=Promise.resolve(activationRequest(op,arg,event,evidence)).then(value=>{const result=typed(value,op.output);mutationAccepted(op,result);return result;});
    const result=await abortable(io,controller.signal);
    finish(typed({tag:'Returned',value:result},binding.payload));
   }catch(error){finish(classifyOutcome('mutation',evidence,controller.signal.aborted,error));}
   finally{clearTimeout(timeout);r.lifetime.cleanup.delete(cancel);a.activationJobs.delete(job);if(r.activationPending===job)r.activationPending=null;}
  })();
 });
}
"#;
