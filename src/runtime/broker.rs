pub(crate) const SOURCE: &str = r#"
// Decode errors describe provider data, not transport availability. Keep this
// boundary narrow: fetch/reader network failures retain their IO classification.
function protocolUtf8(decoder,value,options){try{return decoder.decode(value,options);}catch{fail('PROTOCOL_ERROR');}}
function operation(a,name,kind){const p=program.policy.actors[a.config.name],op=program.policy.operations[name];if(!a.config.uses.includes(name)||!p.uses.includes(name)||!op||op.kind!==kind)fail('CAP_DENIED');return {...op,actor:a.config.name,provider:program.providers[name]};}
async function request(op,arg,signal,onItem=null,evidence={dispatched:false,refused:false},context=null){
 const binding=op.provider;
 const encode=(value,type)=>context?contentEncode(context.actor,value,type):wireEncode(value,type);
 const check=(value,type)=>context?typedLocal(context.actor,value,type):typed(value,type);
 if(binding.transport==='wire'){
   const plan=binding.configuration,params=new URLSearchParams();let path=binding.path;
   for(const p of plan.parameters){const v=own(arg,p.field);if(p.location==='path'){const s=String(v);if(!s||s==='.'||s==='..')fail('VALUE_REJECTED');path=path.replace('{'+p.name+'}',()=>encodeURIComponent(s));}else if(v!==null)params.append(p.name,String(v));}
   const query=params.toString(),url=path+(query?'?'+query:'');let body;
   if(plan.body){const value=own(arg,plan.body.field);if(plan.body.nonempty&&Object.keys(value).length===0)fail('VALUE_REJECTED');body=encode(value,program.records[op.input.record][plan.body.field]);}
   if(utf8(url)>__IFC_LIMIT_route_url_bytes__||utf8(url)+utf8(body||'')>plan.request_bytes)fail('VALUE_REJECTED');
   evidence.dispatched=true;const response=await fetch(url,{method:plan.method||'GET',...(body===undefined?{}:{body,headers:{'Content-Type':'application/json'}}),signal,credentials:'omit',redirect:'error',referrerPolicy:'no-referrer'});
   if(plan.schema_version===2){
     const receipt=plan.responses.find(r=>r.status===response.status);if(!receipt)fail('PROTOCOL_ERROR');evidence.refused=receipt.effect==='not_applied';
     const raw=await boundedResponse(response,plan.response_bytes,signal,true);let value=null;
     if(receipt.body==='empty'){if(raw.trim())fail('PROTOCOL_ERROR');}
     else {if(!response.headers.get('content-type')?.startsWith('application/json'))fail('PROTOCOL_ERROR');value=responseValue(context,raw,program.unions[op.output.record][receipt.variant]);}
     return check({tag:receipt.variant,value},op.output);
   }
   if(!response.ok)fail(response.status===403?'FORBIDDEN':response.status===404?'NOT_FOUND':'PROVIDER_ERROR');
   if(!response.headers.get('content-type')?.startsWith('application/json'))fail('PROTOCOL_ERROR');
   const raw=await boundedResponse(response,Math.min(plan.response_bytes,contentPlan(op.output).bytes),signal);return responseValue(context,raw,op.output);
 }
 if(binding.transport==='host'){
   evidence.dispatched=true;
   const value=await host.request(op,arg,signal,onItem?(item=>onItem(check(item,op.output))):null,evidence,context);
   return op.kind==='stream'?null:check(value,op.output);
 }
 const body=contentPlan(op.input).special?encode(arg,op.input):JSON.stringify(arg);if(signal.aborted)fail('CANCELLED');evidence.dispatched=true;
 const response=await fetch(binding.path,{method:'POST',headers:{'Content-Type':'application/json'},body,signal,credentials:'omit',redirect:'error',referrerPolicy:'no-referrer'});
 if(!response.ok)fail(response.status===403?'FORBIDDEN':response.status===404?'NOT_FOUND':response.status===409?'CONFLICT':'PROVIDER_ERROR');
 if(binding.transport==='ndjson'){
   if(!onItem||!response.headers.get('content-type')?.startsWith('application/x-ndjson')||!response.body)fail('PROTOCOL_ERROR');
   const plan=contentPlan(op.output),lineLimit=plan.special?plan.bytes:__IFC_LIMIT_stream_line_bytes__,totalLimit=plan.special?Math.max(__IFC_LIMIT_stream_bytes__,plan.bytes):__IFC_LIMIT_stream_bytes__;
   const reader=response.body.getReader(),decoder=new TextDecoder('utf-8',{fatal:true});let buffer='',bytes=0,count=0;
   try{
     while(true){
       const {done,value}=await reader.read();if(signal.aborted)fail('CANCELLED');
       if(done){buffer+=protocolUtf8(decoder);if(buffer.trim())fail('PROTOCOL_ERROR');break;}
       bytes+=value.byteLength;if(bytes>totalLimit)fail('VALUE_REJECTED');
       buffer+=protocolUtf8(decoder,value,{stream:true});
       let end;while((end=buffer.indexOf('\n'))>=0){
         const line=buffer.slice(0,end);buffer=buffer.slice(end+1);
         if(utf8(line)>lineLimit||!line.trim()||++count>__IFC_LIMIT_stream_items__)fail('VALUE_REJECTED');
         const item=plan.special?wireParse(line,lineLimit,true):protocolJson(line);
         if(plan.special){
           if(!context)fail('DOCUMENT_OWNER');const holder={};
           try{await onItem(contentDecode(context.actor,holder,line,op.output,context.live,context.policy,item));}
           finally{contentRelease(context.actor,holder);}
         }else await onItem(typed(item,op.output));
       }
       if(utf8(buffer)>lineLimit)fail('VALUE_REJECTED');
     }
   }finally{await reader.cancel().catch(()=>{});reader.releaseLock();}
   return null;
 }
 // An already accepted mutation may invalidate peers after its initiating view
 // is removed. Decode any available receipt; action continuation still checks
 // its own lifetime. Native fetch/body abort failures remain failures.
 const text=await boundedResponse(response,contentPlan(op.output).bytes,signal,op.kind==='mutation');
 return contentPlan(op.output).special?responseValue(context,text,op.output):typed(protocolJson(text),op.output);
}
async function boundedResponse(response,limit,signal,acceptedMutation=false,live=()=>true){
 if(!live())fail('SESSION_EXPIRED');if(!response.body)return '';const reader=response.body.getReader(),decoder=new TextDecoder('utf-8',{fatal:true});let bytes=0,text='';
 try{while(true){if(!live())fail('SESSION_EXPIRED');const {done,value}=await reader.read();if(!live())fail('SESSION_EXPIRED');if(signal.aborted&&!acceptedMutation)fail('CANCELLED');if(done){text+=protocolUtf8(decoder);break;}bytes+=value.byteLength;if(bytes>limit)fail('VALUE_REJECTED');text+=protocolUtf8(decoder,value,{stream:true});}return text;}finally{await reader.cancel().catch(()=>{});reader.releaseLock();}
}
"#;
