// Json::encode and decode_json use the actor wire conversion ceilings.
// Raising application collection or text limits cannot widen the codec.
const jsonWireListItems = 1000;
const jsonWireTextBytes = 4096;
function convTyped(v,t,depth=0,budget={n:0}){
 if(depth>__IFC_LIMIT_value_depth__||++budget.n>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');
 if(t.elementref||t.form||t.submission||t.issue||t.flags||t.outcome||t.snapshot||t.queryentry)fail('TYPE_DENIED');
 if(!t.option&&(contentBranded(v)||referenceBrands.has(v)))fail('TYPE_DENIED');
 if(!t.option&&typeof v==='string'){if(!v.isWellFormed()||(budget.bytes=(budget.bytes||0)+utf8(v))>__IFC_LIMIT_value_bytes__)fail('VALUE_REJECTED');}
 if(t.record&&Object.hasOwn(program.scalars,t.record)){const out=scalarParse(t.record,v);if(out===null)fail('VALUE_REJECTED');return out;}
 if(t==='text'){if(typeof v!=='string'||utf8(v)>jsonWireTextBytes)fail('VALUE_REJECTED');return v;}
 if(t==='number'){if(typeof v!=='number'||!Number.isFinite(v))fail('VALUE_REJECTED');return v;}
 if(t==='bool'){if(typeof v!=='boolean')fail('VALUE_REJECTED');return v;}
 if(t==='null'){if(v!==null)fail('VALUE_REJECTED');return null;}
 if(t.option)return v===null?null:convTyped(v,t.option,depth+1,budget);
 if(t.patch){const fields=program.records[t.patch.record];if(!fields||!v||typeof v!=='object'||Array.isArray(v))fail('VALUE_REJECTED');const out={};for(const k of Object.keys(v)){if(!Object.hasOwn(fields,k))fail('VALUE_REJECTED');Object.defineProperty(out,k,{value:convTyped(own(v,k),fields[k],depth+1,budget),enumerable:true});}return harden(out);}
 if(t.list){if(!Array.isArray(v)||v.length>jsonWireListItems)fail('VALUE_REJECTED');const out=[];for(let i=0;i<v.length;i++)out.push(convTyped(own(v,String(i)),t.list,depth+1,budget));return harden(out);}
 if(t.record&&Object.hasOwn(program.unions,t.record)){if(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length!==2)fail('VALUE_REJECTED');const tag=own(v,'tag'),variants=program.unions[t.record];if(typeof tag!=='string'||!Object.hasOwn(variants,tag))fail('VALUE_REJECTED');return harden({tag,value:convTyped(own(v,'value'),variants[tag],depth+1,budget)});}
 if(t.record){const fields=program.records[t.record];if(!fields||!v||Array.isArray(v)||typeof v!=='object'||Object.keys(v).length!==Object.keys(fields).length)fail('VALUE_REJECTED');const out={};for(const [k,type]of Object.entries(fields))Object.defineProperty(out,k,{value:convTyped(own(v,k),type,depth+1,budget),enumerable:true});return harden(out);}
 fail('TYPE_DENIED');
}
function convWireDecode(v,t,depth=0,budget={n:0}){
 if(depth>__IFC_LIMIT_value_depth__||++budget.n>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');
 if(t.option)return v===null?null:convWireDecode(v,t.option,depth+1,budget);
 if(t.list){if(!Array.isArray(v)||v.length>jsonWireListItems)fail('PROTOCOL_ERROR');return v.map(x=>convWireDecode(x,t.list,depth+1,budget));}
 const numeric=v&&typeof v==='object'?wireNumbers.get(v):undefined;
 if(t==='number'){if(numeric===undefined)fail('PROTOCOL_ERROR');return convTyped(Number(numeric),t);}
 if(t.record&&program.scalars[t.record]?.kind==='integer'){if(numeric===undefined||!/^[-0-9]+$/.test(numeric))fail('PROTOCOL_ERROR');const result=scalarParse(t.record,numeric);if(result===null)fail('VALUE_REJECTED');return result;}
 if(numeric!==undefined)fail('PROTOCOL_ERROR');
 if(t.patch){const fields=program.records[t.patch.record];if(!fields||!v||typeof v!=='object'||Array.isArray(v))fail('PROTOCOL_ERROR');const out={};for(const k of Object.keys(v)){if(!Object.hasOwn(fields,k))fail('PROTOCOL_ERROR');Object.defineProperty(out,k,{value:convWireDecode(own(v,k),fields[k],depth+1,budget),enumerable:true});}return out;}
 if(t.record&&program.unions[t.record]){const variants=program.unions[t.record];if(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length!==2||!Object.hasOwn(v,'tag')||!Object.hasOwn(v,'value'))fail('PROTOCOL_ERROR');const tag=own(v,'tag');if(typeof tag!=='string'||!Object.hasOwn(variants,tag))fail('PROTOCOL_ERROR');return {tag,value:convWireDecode(own(v,'value'),variants[tag],depth+1,budget)};}
 if(t.record&&program.records[t.record]){const fields=program.records[t.record];if(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length!==Object.keys(fields).length)fail('PROTOCOL_ERROR');const out={};for(const [k,s]of Object.entries(fields))Object.defineProperty(out,k,{value:convWireDecode(own(v,k),s,depth+1,budget),enumerable:true});return out;}
 return convTyped(v,t);
}
function convWireEncode(v,t){
 v=convTyped(v,t);
 let nodes=0;
 function write(v,t,depth){
  if(t.option){if(v===null){if(depth>__IFC_LIMIT_value_depth__||++nodes>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');return 'null';}return write(v,t.option,depth);}
  if(depth>__IFC_LIMIT_value_depth__||++nodes>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');
  if(t.patch)return '{'+Object.keys(v).sort().map(k=>JSON.stringify(k)+':'+write(own(v,k),program.records[t.patch.record][k],depth+1)).join(',')+'}';
  if(t.list)return '['+v.map(x=>write(x,t.list,depth+1)).join(',')+']';
  if(t.record&&program.scalars[t.record]?.kind==='integer')return v;
  if(t.record&&program.unions[t.record]){if(depth+1>__IFC_LIMIT_value_depth__||++nodes>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');return '{"tag":'+JSON.stringify(v.tag)+',"value":'+write(v.value,program.unions[t.record][v.tag],depth+1)+'}';}
  if(t.record&&program.records[t.record])return '{'+Object.entries(program.records[t.record]).map(([k,s])=>JSON.stringify(k)+':'+write(v[k],s,depth+1)).join(',')+'}';
  return JSON.stringify(v);
 }
 const raw=write(v,t,0);if(utf8(raw)>__IFC_LIMIT_value_bytes__)fail('VALUE_REJECTED');return raw;
}
function decodeJson(raw,t){try{return convTyped(convWireDecode(wireParse(raw, undefined, false, jsonWireListItems),t),t);}catch{return null;}}
function encodeJson(v,t,alias){try{const raw=convWireEncode(v,t);return scalarParse(alias,raw);}catch{return null;}}
