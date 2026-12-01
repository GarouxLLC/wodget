//! Closed host-plan validation target. No provider callable executes here.
pub(crate) const SOURCE: &str = r#"
function pnCanonical(value){
 const chunks=[];function write(v){
  if(Array.isArray(v)){chunks.push('[');for(let i=0;i<v.length;i++){if(i)chunks.push(',');write(v[i]);}chunks.push(']');}
  else if(v!==null&&typeof v==='object'){chunks.push('{');const keys=Object.keys(v).sort();for(let i=0;i<keys.length;i++){if(i)chunks.push(',');const key=keys[i];chunks.push(JSON.stringify(key),':');write(v[key]);}chunks.push('}');}
  else chunks.push(JSON.stringify(v));
 }write(value);return chunks.join('');
}
function pnData(raw){
 let nodes=0,bytes=0;const text=v=>{if(!v.isWellFormed())pnFault('PROTOCOL_ERROR');bytes+=new TextEncoder().encode(v).length;if(bytes>__IFC_LIMIT_provider_plan_bytes__)pnFault('VALUE_REJECTED');return v;};
 function copy(v,depth){
  if(++nodes>__IFC_LIMIT_provider_plan_nodes__||depth>__IFC_LIMIT_provider_schema_depth__)pnFault('VALUE_REJECTED');
  if(v===null||typeof v==='boolean')return v;
  if(typeof v==='string')return text(v);
  if(typeof v==='number'&&Number.isSafeInteger(v)&&v>=0)return v;
  if(Array.isArray(v)){
   if(Object.getPrototypeOf(v)!==Array.prototype||v.length>__IFC_LIMIT_provider_plan_items__||Reflect.ownKeys(v).length!==v.length+1)pnFault('PROTOCOL_ERROR');
   const out=[];for(let i=0;i<v.length;i++){const d=Object.getOwnPropertyDescriptor(v,String(i));if(!d||!Object.hasOwn(d,'value')||!d.enumerable)pnFault('PROTOCOL_ERROR');out.push(copy(d.value,depth+1));}return Object.freeze(out);
  }
  const fields=pnObject(v),out=Object.create(null);for(const name of Object.keys(fields).sort()){text(name);out[name]=copy(fields[name],depth+1);}return Object.freeze(out);
 }
 const value=copy(raw,0),canonical=pnCanonical(value);if(new TextEncoder().encode(canonical).length>__IFC_LIMIT_provider_plan_bytes__)pnFault('VALUE_REJECTED');return {value,canonical};
}
const pnFailureCodes=Object.freeze({denied:'CAP_DENIED',forbidden:'FORBIDDEN',not_found:'NOT_FOUND',conflict:'CONFLICT',session_expired:'SESSION_EXPIRED',auth_required:'AUTH_REQUIRED',protocol:'PROTOCOL_ERROR',budget:'VALUE_REJECTED',unavailable:'PROVIDER_ERROR'});
const pnHeaderName=s=>typeof s==='string'&&s.length<=__IFC_LIMIT_provider_token_bytes__&&/^[a-z0-9!#$%&'*+.^_`|~-]+$/.test(s);
const pnHeaderValue=s=>typeof s==='string'&&s.length<=__IFC_LIMIT_provider_header_bytes__&&/^[\x20-\x7e]*$/.test(s);
const pnForbiddenHeader=s=>s.startsWith('sec-')||s.startsWith('proxy-')||['accept-charset','accept-encoding','access-control-request-headers','access-control-request-method','connection','content-length','cookie','cookie2','date','dnt','expect','host','keep-alive','origin','permissions-policy','referer','set-cookie','te','trailer','transfer-encoding','upgrade','via'].includes(s);
const pnKey=s=>typeof s==='string'&&s.length<=__IFC_LIMIT_provider_token_bytes__&&/^[A-Za-z0-9_-]+$/.test(s);
const pnBound=n=>Number.isSafeInteger(n)&&n>0&&n<=__IFC_LIMIT_provider_header_bytes__;
function pnPlan(raw){
 let data=pnData(raw),p=data.value;
 if(p.transport===null&&p.family!=='transport'){p=Object.freeze(Object.fromEntries(Object.entries(p).filter(([k])=>k!=='transport')));data={value:p,canonical:pnCanonical(p)};}
 pnObject(p,p.family==='transport'?['schema_version','family','audience','destination','transport']:['schema_version','family','audience','destination']);
 if(![1,2].includes(p.schema_version)||!['invocation','session','clock','transport'].includes(p.family)||typeof p.audience!=='string'||!p.audience.length||new TextEncoder().encode(p.audience).length>__IFC_LIMIT_provider_plan_identity_bytes__||typeof p.destination!=='string'||new TextEncoder().encode(p.destination).length>__IFC_LIMIT_provider_plan_identity_bytes__)pnFault('PROTOCOL_ERROR');
 if(p.family!=='transport'){
  if(p.audience!=='current_invocation'||p.destination!=='host:'+p.family)pnFault('CAP_DENIED');return data;
 }
 const fields=pnObject(p.transport);if(fields.stream===null)delete fields.stream;
 const t=pnObject(fields,['origin','path','query','method','headers','credential_headers','credentials','request_bytes','response_bytes','deadline_ms','evaluator',...(Object.hasOwn(fields,'stream')?['stream']:[])]);
 const url=new URL(t.origin);
 if(url.origin!==t.origin||url.port==='0'||p.destination!==t.origin||!['https:','http:'].includes(url.protocol)||url.protocol==='http:'&&!['localhost','127.0.0.1'].includes(url.hostname)||url.hostname.includes(':')||url.hostname.endsWith('.'))pnFault('CAP_DENIED');
 if(url.host.length>__IFC_LIMIT_provider_origin_bytes__||url.hostname.split('.').some(p=>!p.length||p.length>63||p.startsWith('-')||p.endsWith('-')||!/^[a-z0-9-]+$/.test(p)))pnFault('CAP_DENIED');
 if(!Array.isArray(t.path)||t.path.length<1||t.path.length>__IFC_LIMIT_provider_path_segments__)pnFault('PROTOCOL_ERROR');const parameters=new Set();
 for(const part of t.path){
  if(part.kind==='literal'){pnObject(part,['kind','value']);if(typeof part.value!=='string'||!part.value.length||part.value.length>__IFC_LIMIT_provider_plan_identity_bytes__||['.','..'].includes(part.value)||!/^[A-Za-z0-9._~-]+$/.test(part.value))pnFault('PROTOCOL_ERROR');}
  else if(part.kind==='parameter'){pnObject(part,['kind','name']);if(!pnKey(part.name)||parameters.has(part.name))pnFault('PROTOCOL_ERROR');parameters.add(part.name);}
  else pnFault('PROTOCOL_ERROR');
 }
 const query=pnObject(t.query),headers=pnObject(t.headers),credentialHeaders=pnObject(t.credential_headers);
 if(Object.keys(query).length>__IFC_LIMIT_provider_headers__||Object.keys(headers).length>__IFC_LIMIT_provider_headers__||Object.keys(credentialHeaders).length>__IFC_LIMIT_provider_headers__)pnFault('VALUE_REJECTED');
 for(const [k,v]of Object.entries(query))if(!pnKey(k)||!pnBound(v))pnFault('PROTOCOL_ERROR');
 for(const [k,h]of Object.entries(headers)){
  if(!pnHeaderName(k)||pnForbiddenHeader(k)||k==='authorization'||Object.hasOwn(credentialHeaders,k))pnFault('CAP_DENIED');
  if(h.kind==='fixed'){pnObject(h,['kind','value']);if(!pnHeaderValue(h.value))pnFault('PROTOCOL_ERROR');}
  else if(h.kind==='text'){pnObject(h,['kind','max_bytes']);if(!pnBound(h.max_bytes))pnFault('PROTOCOL_ERROR');}
  else pnFault('PROTOCOL_ERROR');
 }
 for(const [k,v]of Object.entries(credentialHeaders))if(!pnHeaderName(k)||pnForbiddenHeader(k)||!pnBound(v))pnFault('CAP_DENIED');
 const complete=p.schema_version===2&&!Object.hasOwn(t,'stream'),validBytes=n=>Number.isSafeInteger(n)&&n>=(complete?0:1)&&(complete||n<=__IFC_LIMIT_provider_value_bytes__);
 if(!['GET','POST','PUT','PATCH','DELETE'].includes(t.method)||!['omit','same_origin'].includes(t.credentials)||!validBytes(t.request_bytes)||!validBytes(t.response_bytes)||!Number.isSafeInteger(t.deadline_ms)||t.deadline_ms<1||t.deadline_ms>__IFC_LIMIT_provider_deadline_ms__)pnFault('VALUE_REJECTED');
 const evaluator=pnObject(t.evaluator,['schema_version','rules']);if(evaluator.schema_version!==1||!Array.isArray(evaluator.rules)||evaluator.rules.length<1||evaluator.rules.length>__IFC_LIMIT_provider_evaluator_rules__)pnFault('PROTOCOL_ERROR');
 if(Object.hasOwn(t,'stream')){const s=pnObject(t.stream,['abi','chunk_bytes','chunks','staging_bytes']);if(s.abi!=='pn_stream1')pnFault('PROTOCOL_ERROR');if(!Number.isSafeInteger(s.chunk_bytes)||s.chunk_bytes<1||s.chunk_bytes>t.response_bytes||!Number.isSafeInteger(s.chunks)||s.chunks<1||s.chunks>__IFC_LIMIT_provider_stream_chunks__||!Number.isSafeInteger(s.staging_bytes)||s.staging_bytes<s.chunk_bytes||s.staging_bytes>t.response_bytes)pnFault('VALUE_REJECTED');}
 const rules=[];for(const rawRule of evaluator.rules){
  const r={body_sha256:null,...pnObject(rawRule)};pnObject(r,['status','body_sha256','headers','verdict','completion']);const h=pnObject(r.headers);
  if(!Number.isInteger(r.status)||r.status<200||r.status>599||r.status>=300&&r.status<=399||r.body_sha256!==null&&(typeof r.body_sha256!=='string'||!/^[0-9a-f]{64}$/.test(r.body_sha256))||Object.keys(h).length>__IFC_LIMIT_provider_headers__||Object.entries(h).some(([k,v])=>!pnHeaderName(k)||!pnHeaderValue(v)||k==='set-cookie')||!['applied','not_applied','indeterminate'].includes(r.verdict))pnFault('PROTOCOL_ERROR');
  let c=pnObject(r.completion);
  if(c.tag==='ok'){c={variant:null,...c};pnObject(c,['tag','variant']);if(c.variant!==null&&(typeof c.variant!=='string'||!c.variant.length||c.variant.length>__IFC_LIMIT_provider_identifier_bytes__||!/^[A-Za-z0-9_\-\/.:$<> ,]+$/.test(c.variant)))pnFault('PROTOCOL_ERROR');}
  else if(c.tag==='failed'){pnObject(c,['tag','code']);if(typeof c.code!=='string'||!Object.hasOwn(pnFailureCodes,c.code))pnFault('PROTOCOL_ERROR');}
  else if(c.tag==='end'){pnObject(c,['tag']);}
  else pnFault('PROTOCOL_ERROR');
  if(r.verdict==='not_applied'&&(r.body_sha256===null||c.tag==='end'||c.tag==='ok'&&c.variant===null))pnFault('PROTOCOL_ERROR');
  rules.push({...r,completion:c});
 }
 return pnData({...p,transport:{...t,evaluator:{...evaluator,rules}}});
}
"#;
