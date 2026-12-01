//! Schema-directed content transport. Admission is atomic across one response;
//! already admitted runtime values are never passed back through the decoder.
pub(crate) const SOURCE: &str = r#"
const contentPlans=new Map();
function contentPlan(type){
 const key=JSON.stringify(type);if(contentPlans.has(key))return contentPlans.get(key);
 const memo=new Map(),active=new Set();let work=0;
 function slots(t,depth=0){
  if(++work>__IFC_LIMIT_document_schema_work__||depth>__IFC_LIMIT_document_schema_depth__)fail('DOCUMENT_LIMIT');
  if(t==='document'||t==='document_value')return [1,0];if(t==='doc_text')return [0,1];
  if(t.list)return slots(t.list,depth+1).map(n=>Math.min(__IFC_LIMIT_content_slots__,n*__IFC_LIMIT_list_items__));
  for(const wrapper of ['option','patch','outcome','snapshot','queryentry','form','submission','issue','flags'])if(t[wrapper])return slots(t[wrapper],depth+1);
  if(!t.record)return [0,0];if(memo.has(t.record))return memo.get(t.record);if(active.has(t.record))fail('DOCUMENT_TYPE');active.add(t.record);
  let counts=[0,0];const fields=program.records[t.record],variants=program.unions[t.record];
  for(const child of Object.values(fields||variants||{})){const next=slots(child,depth+1);counts=counts.map((n,i)=>fields?Math.min(__IFC_LIMIT_content_slots__,n+next[i]):Math.max(n,next[i]));}
  active.delete(t.record);memo.set(t.record,counts);return counts;
 }
 const [documents,texts]=slots(type),plan={special:documents+texts>0,bytes:documents+texts?Math.min(__IFC_LIMIT_content_wire_bytes__,(2+4*documents+texts)*1048576):__IFC_LIMIT_value_bytes__};
 contentPlans.set(key,plan);return plan;
}
function contentAdopt(a,target,source){
 const from=contentRoots.get(source);if(!from)return;
 const created=!contentRoots.has(target),to=contentRoot(a,target);
 try{contentStore.merge(to.owner,to.root,from.root);}catch(e){if(created)contentRelease(a,target);fail(e.message==='Owner'||e.message==='Retired'?'DOCUMENT_OWNER':'DOCUMENT_LIMIT');}
}
function contentDecode(a,holder,raw,type,live=()=>a.live,policy,parsed=undefined){
 policy??=documentLinkPolicy(a);
 if(!live())fail('CANCELLED');const plan=contentPlan(type);
 if(!plan.special)return typedLocal(a,wireDecode(wireParse(raw),type),type);
 const transaction={},entry=contentRoot(a,transaction);let count=0,nodes=0;
 function read(v,t,depth=0){
  if(t==='document_value')fail('DOCUMENT_LOCAL_ONLY');
  if(depth>__IFC_LIMIT_value_depth__||++nodes>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');
  if(t==='document'||t==='doc_text'){
   if(++count>__IFC_LIMIT_content_slots__)fail('DOCUMENT_LIMIT');const range=wireRanges.get(v);
   if(t==='document'&&!range)fail('PROTOCOL_ERROR');
   const bytes=range?utf8(raw.slice(range.start,range.end)):utf8(JSON.stringify(v));
   try{return contentStore.importDecoded(entry.owner,entry.root,t,v,bytes,x=>wireNumbers.get(x),policy);}catch(e){if(e.code)throw e;fail(e.message==='Limit'||e.message==='limit_exceeded'?'DOCUMENT_LIMIT':'PROTOCOL_ERROR');}
  }
  if(t.option)return v===null?null:read(v,t.option,depth+1);
  if(t.list){if(!Array.isArray(v)||v.length>__IFC_LIMIT_list_items__)fail('PROTOCOL_ERROR');return v.map(x=>read(x,t.list,depth+1));}
  const variants=t.outcome?{Returned:t.outcome,Failed:{record:'HostProblem'},Unknown:{record:'RequestReceipt'},Cancelled:'null'}:t.snapshot?{Ready:t.snapshot,Failed:{record:'HostProblem'},Pending:'null',Cancelled:'null'}:t.record?program.unions[t.record]:null;
  if(variants){if(!v||Array.isArray(v)||Object.keys(v).length!==2)fail('PROTOCOL_ERROR');const tag=own(v,'tag');if(typeof tag!=='string'||!Object.hasOwn(variants,tag))fail('PROTOCOL_ERROR');return {tag,value:read(own(v,'value'),variants[tag],depth+1)};}
  const fields=t.patch?program.records[t.patch.record]:t.record?program.records[t.record]:null;
  if(fields){if(!v||typeof v!=='object'||Array.isArray(v)||!t.patch&&Object.keys(v).length!==Object.keys(fields).length)fail('PROTOCOL_ERROR');const out={};for(const k of Object.keys(v)){if(!Object.hasOwn(fields,k))fail('PROTOCOL_ERROR');Object.defineProperty(out,k,{value:read(own(v,k),fields[k],depth+1),enumerable:true});}return out;}
  return wireDecode(v,t);
 }
 try{
  if(utf8(raw)>plan.bytes)fail('DOCUMENT_LIMIT');
  const value=typedLocal(a,read(parsed===undefined?wireParse(raw,plan.bytes,true):parsed,type),type);
  // Replacing special leaves with null preserves the ordinary aggregate budget.
  if(utf8(JSON.stringify(value,(_key,v)=>contentBranded(v)?null:v))>__IFC_LIMIT_value_bytes__)fail('VALUE_REJECTED');
  if(!live())fail('CANCELLED');contentAdopt(a,holder,transaction);return value;
 }finally{contentRelease(a,transaction);}
}
function contentEncode(a,value,type){
 const plan=contentPlan(type);if(!plan.special)return wireEncode(value,type);
 value=typedLocal(a,value,type);let count=0;
 function write(v,t,ordinary=false){
  if(t==='document_value')fail('DOCUMENT_LOCAL_ONLY');
  if(t==='document'||t==='doc_text'){if(!ordinary&&++count>__IFC_LIMIT_content_slots__)fail('DOCUMENT_LIMIT');if(ordinary)return 'null';const payload=contentStore.read(contentState(a),v);return t==='document'?payload.canonical:JSON.stringify(payload);}
  if(t.option)return v===null?'null':write(v,t.option,ordinary);
  if(t.list)return '['+v.map(x=>write(x,t.list,ordinary)).join(',')+']';
  const variants=t.outcome?{Returned:t.outcome,Failed:{record:'HostProblem'},Unknown:{record:'RequestReceipt'},Cancelled:'null'}:t.snapshot?{Ready:t.snapshot,Failed:{record:'HostProblem'},Pending:'null',Cancelled:'null'}:t.record?program.unions[t.record]:null;
  if(variants)return '{"tag":'+JSON.stringify(v.tag)+',"value":'+write(v.value,variants[v.tag],ordinary)+'}';
  const fields=t.patch?program.records[t.patch.record]:t.record?program.records[t.record]:null;
  if(fields)return '{'+Object.keys(v).map(k=>JSON.stringify(k)+':'+write(own(v,k),fields[k],ordinary)).join(',')+'}';
  return wireEncode(v,t);
 }
 if(utf8(write(value,type,true))>__IFC_LIMIT_value_bytes__)fail('VALUE_REJECTED');const raw=write(value,type);if(utf8(raw)>plan.bytes)fail('DOCUMENT_LIMIT');return raw;
}
function responseValue(context,raw,type){
 if(!contentPlan(type).special)return typed(wireDecode(wireParse(raw),type),type);
 if(!context)fail('DOCUMENT_OWNER');return contentDecode(context.actor,context.holder,raw,type,context.live,context.policy);
}
"#;
