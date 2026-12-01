//! Buffered or incremental one-connection host transport. Receipts stay private;
//! the provider sees a separate immutable offer and cannot set evidence.
pub(crate) const SOURCE: &str = r#"
const pnByteArrayPrototype=Object.getPrototypeOf(Uint8Array.prototype),pnByteArrayTag=Object.getOwnPropertyDescriptor(pnByteArrayPrototype,Symbol.toStringTag).get,pnByteArrayLength=Object.getOwnPropertyDescriptor(pnByteArrayPrototype,'length').get,pnByteArraySet=Uint8Array.prototype.set,pnArrayBufferView=ArrayBuffer.isView;
function pnTransport(plan,credentials,transportFetch,signal,live,onIssue,onFailure,reserve,itemPending=()=>false){
 const t=plan.transport,complete=plan.schema_version===2&&!t.stream,requestBytes=complete&&t.request_bytes===0?Infinity:t.request_bytes,responseBytes=complete&&t.response_bytes===0?Infinity:t.response_bytes,controller=new AbortController();let attempted=false,issued=false,settled=false,receipt=null,failed=null,disposed=false,timer=null,ownedBytes=0,streamReader=null,streamChunks=[],streamBuffer=null,streamOffset=0,readPending=false,chunkCount=0,streamSize=0,streamBodySize=0,streamStatus=0,streamHeaders=null;
 let rejectRetirement;const retirement=new Promise((_,reject)=>{rejectRetirement=reject;});retirement.catch(()=>{});
 const guard=promise=>Promise.race([promise,retirement]);
 function clearTimer(){if(timer!==null)clearTimeout(timer);timer=null;}
 function error(error){const code=failed||(signal.aborted||controller.signal.aborted?'CANCELLED':pnErrors.get(error)==='VALUE_REJECTED'?'VALUE_REJECTED':pnErrors.get(error)==='PROTOCOL_ERROR'?'PROTOCOL_ERROR':'PROVIDER_ERROR');failed=code;onFailure(code);throw Object.assign(Error(code),{code});}
 function active(){if(disposed||!live()||signal.aborted)fault('CANCELLED');}
 const charge=bytes=>{if(disposed)pnFault('CANCELLED');reserve(bytes);ownedBytes+=bytes;};
 const fault=code=>{failed??=code;onFailure(failed);pnFault(failed);};
 function chunkLength(value){
  // Intrinsic typed-array identity works across realms without trusting a
  // Symbol.toStringTag override, an iterable, or a host-owned length getter.
  if(!pnArrayBufferView(value)||Reflect.apply(pnByteArrayTag,value,[])!=='Uint8Array')fault('PROTOCOL_ERROR');
  return Reflect.apply(pnByteArrayLength,value,[]);
 }
 function copyChunk(value,length){const copy=new Uint8Array(length);Reflect.apply(pnByteArraySet,copy,[value]);return copy;}
 const bytes=(value,max)=>{
  if(!Array.isArray(value)||Object.getPrototypeOf(value)!==Array.prototype||value.length>max||Reflect.ownKeys(value).length!==value.length+1)pnFault('VALUE_REJECTED');
  const out=new Uint8Array(value.length);for(let i=0;i<value.length;i++){const d=Object.getOwnPropertyDescriptor(value,String(i));if(!d||!Object.hasOwn(d,'value')||!d.enumerable||!Number.isInteger(d.value)||d.value<0||d.value>255)pnFault('PROTOCOL_ERROR');out[i]=d.value;}return out;
 };
 function request(raw){
  const r=pnObject(raw,['path','query','headers','body']),parameters=t.path.filter(p=>p.kind==='parameter').map(p=>p.name),path=pnObject(r.path,parameters),query=pnObject(r.query,Object.keys(t.query)),headers=pnObject(r.headers,Object.entries(t.headers).filter(([,h])=>h.kind==='text').map(([k])=>k));
  let total=0;const text=(v,max)=>{if(typeof v!=='string'||!v.isWellFormed()||/[\u0000-\u001f\u007f-\u009f]/u.test(v))pnFault('PROTOCOL_ERROR');const size=new TextEncoder().encode(v).length;total+=size;if(size>max||total>requestBytes)pnFault('VALUE_REJECTED');return v;};
  const parts=t.path.map(p=>{const v=p.kind==='literal'?p.value:text(path[p.name],__IFC_LIMIT_provider_path_value_bytes__);if(!v.length||['.','..'].includes(v)||/[\/%\\]/u.test(v))pnFault('PROTOCOL_ERROR');return encodeURIComponent(v);});
  const url=new URL(t.origin+'/'+parts.join('/'));
  for(const k of Object.keys(t.query).sort())url.searchParams.set(k,text(query[k],t.query[k]));
  const wireHeaders=new Headers();for(const [k,h]of Object.entries(t.headers)){const v=h.kind==='fixed'?h.value:text(headers[k],h.max_bytes);if(!pnHeaderValue(v))pnFault('PROTOCOL_ERROR');wireHeaders.set(k,v);}
  // Host secrets are read only after all provider-controlled fields are copied.
  for(const [k,v]of Object.entries(credentials))wireHeaders.set(k,v);
  const body=r.body===null?null:bytes(r.body,requestBytes);
  if(t.method==='GET'&&body!==null)pnFault('PROTOCOL_ERROR');
  total=new TextEncoder().encode(url.href).length+(body?.length||0);for(const [k,v]of wireHeaders)total+=k.length+v.length;
  if(total>requestBytes||url.href.length>__IFC_LIMIT_provider_transport_url_bytes__||url.origin!==t.origin)pnFault('VALUE_REJECTED');
  charge(total);
  return {url:url.href,options:{method:t.method,headers:wireHeaders,body,credentials:t.credentials==='same_origin'?'same-origin':'omit',redirect:'error',cache:'no-store',referrerPolicy:'no-referrer',mode:'cors',signal:AbortSignal.any([signal,controller.signal])}};
 }
 async function seal(status,headers,chunks,bodySize){
  const body=new Uint8Array(bodySize);let offset=0;for(const chunk of chunks){body.set(chunk,offset);offset+=chunk.length;}
  const bodyHash=Array.from(new Uint8Array(await guard(crypto.subtle.digest('SHA-256',body))),b=>b.toString(16).padStart(2,'0')).join('');
  active();receipt=Object.freeze({status,headers:Object.freeze(headers),body,bodyHash});settled=true;clearTimer();return body;
 }
 async function read(){
  try{
   active();if(readPending||itemPending()||settled)fault('PROTOCOL_ERROR');readPending=true;
   // One native read at a time. Empty native chunks still consume work budget.
   while(streamBuffer===null){
    const chunk=streamReader?await guard(streamReader.read()):{done:true};active();
    if(chunk.done){await seal(streamStatus,streamHeaders,streamChunks,streamBodySize);streamChunks=[];streamHeaders=null;try{streamReader?.releaseLock();}catch{}streamReader=null;return Object.freeze({tag:'eof'});}
    const value=chunk.value,length=chunkLength(value);
    if(++chunkCount>t.stream.chunks||length>t.stream.staging_bytes)fault('VALUE_REJECTED');
    streamSize+=length;if(streamSize>responseBytes)fault('VALUE_REJECTED');
    charge(length*10);streamBodySize+=length;
    // Take custody before returning any decoder-visible copy.
    const copy=copyChunk(value,length);if(copy.length){streamChunks.push(copy);streamBuffer=copy;streamOffset=0;}
   }
   const end=Math.min(streamBuffer.length,streamOffset+t.stream.chunk_bytes);
   if(streamOffset>0&&++chunkCount>t.stream.chunks)fault('VALUE_REJECTED');
   const out=Object.freeze(Array.from(streamBuffer.subarray(streamOffset,end)));streamOffset=end;
   if(end===streamBuffer.length){streamBuffer=null;streamOffset=0;}
   return Object.freeze({tag:'chunk',bytes:out});
  }catch(e){return error(e);}finally{readPending=false;}
 }
 async function perform(raw){
  try{
   if(disposed||!live()||signal.aborted)fault('CANCELLED');
   // Reserve the attempt before inspecting provider-controlled objects. Proxy
   // traps may re-enter issue; they must not open a second dispatch window.
   if(attempted)fault('PROTOCOL_ERROR');attempted=true;
   const r=request(raw);if(disposed||!live()||signal.aborted)fault('CANCELLED');
   issued=true;onIssue();timer=setTimeout(()=>{failed??='CANCELLED';controller.abort();onFailure(failed);},t.deadline_ms);
   const response=await guard(Reflect.apply(transportFetch,undefined,[r.url,r.options]));active();
   if(response.type==='opaque'||response.type==='opaqueredirect'||response.redirected||response.status<200||response.status>599||response.status>=300&&response.status<=399)fault('PROTOCOL_ERROR');
   let size=0;const headers=Object.create(null);for(const [k,v]of response.headers){if(k==='set-cookie')continue;const added=new TextEncoder().encode(k+v).length;size+=added;if(size>responseBytes||Object.keys(headers).length>=__IFC_LIMIT_provider_headers__)fault('VALUE_REJECTED');if(!pnHeaderName(k)||!pnHeaderValue(v))fault('PROTOCOL_ERROR');charge(added*2);headers[k]=v;}
   if(t.stream){streamStatus=response.status;streamHeaders=headers;streamSize=size;streamReader=response.body?.getReader()||null;return Object.freeze({status:response.status,headers:Object.freeze({...headers}),read:Object.freeze(read)});}
   const chunks=[];let bodySize=0;const reader=response.body?.getReader();
   try{if(reader)while(true){const chunk=await guard(reader.read());if(chunk.done)break;if(disposed||!live()||signal.aborted)fault('CANCELLED');const value=chunk.value,length=chunkLength(value);size+=length;if(size>responseBytes)fault('VALUE_REJECTED');charge(length*10);bodySize+=length;chunks.push(copyChunk(value,length));}}
   finally{try{if(reader){if(disposed||failed)await reader.cancel();reader.releaseLock();}}catch{}}
   const body=await seal(response.status,headers,chunks,bodySize);
   // The retained copy is never returned. Offer mutation, if attempted by a
   // trusted callback, cannot alter status, headers, body digest or custody.
   return Object.freeze({status:response.status,headers:Object.freeze({...headers}),body:Object.freeze(Array.from(body))});
  }catch(e){return error(e);}
  finally{if(!t.stream||failed||disposed)clearTimer();}
 }
 const open=Object.freeze(raw=>{const promise=perform(raw);promise.catch(()=>{});return promise;});
 const facet=Object.freeze(t.stream?{open_stream:open}:{issue:open});
 function evaluate(observed,tag,code,value){
  if(!observed)pnFault('PROTOCOL_ERROR');let matched=null;
  for(const rule of t.evaluator.rules){
   if(rule.status!==observed.status||rule.body_sha256!==null&&rule.body_sha256!==observed.bodyHash||Object.entries(rule.headers).some(([k,v])=>observed.headers[k]!==v))continue;
   const c=rule.completion,consistent=c.tag===tag&&(tag==='end'||(tag==='failed'?c.code===code:c.variant===null||value?.tag===c.variant));
   if(!consistent||matched!==null)pnFault('PROTOCOL_ERROR');matched=rule.verdict;
  }
  if(matched===null)pnFault('PROTOCOL_ERROR');return matched;
 }
 return {facet,verify(tag,code,value){
  if(failed)pnFault(failed);if(!issued){if(t.stream&&tag==='end')pnFault('PROTOCOL_ERROR');return;}if(!settled){if(t.stream&&tag==='failed')return;pnFault('PROTOCOL_ERROR');}return evaluate(receipt,tag,code,value);
 },takeReceipt(){
  // Transfer only an already complete host observation. No late network read,
  // provider offer, new issue or actor context accompanies this private handle.
  if(disposed||failed||!settled||!receipt)return null;
  let held=receipt,bytes=ownedBytes;receipt=null;ownedBytes=0;
  return {verify:(tag,code,value)=>evaluate(held,tag,code,value),dispose(){held=null;if(bytes){reserve(-bytes);bytes=0;}}};
 },dispose(){if(disposed)return;disposed=true;controller.abort();clearTimer();rejectRetirement(Object.assign(Error('CANCELLED'),{code:'CANCELLED'}));rejectRetirement=null;try{const reader=streamReader;streamReader=null;if(reader)reader.cancel().catch(()=>{}).finally(()=>{try{reader.releaseLock();}catch{}});}catch{}streamChunks=[];streamBuffer=null;streamHeaders=null;receipt=null;reserve(-ownedBytes);ownedBytes=0;}};
}
"#;
