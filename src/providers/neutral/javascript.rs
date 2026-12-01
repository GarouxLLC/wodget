//! Pure target generation. These value helpers confer no provider authority and
//! do not install a binding. The mounted host supplies checked contract metadata.

pub fn plan_source() -> String {
    crate::limits::javascript(super::plans_javascript::SOURCE)
}

/// PN object-value boundary. Reuses the existing scalar normalizer exactly.
/// It makes detached immutable data; it never exports/reparses editor state.
pub fn codec_source() -> String {
    crate::limits::javascript(&format!(
        "function pnCodec(contract,limits,hostFault=null){{\nconst program={{scalars:Object.fromEntries(Object.entries(contract.schemas).filter(([,d])=>d.kind==='scalar').map(([name,d])=>[name,d.scalar]))}};\n{}\n{}\n}}\n",
        crate::values::javascript::SCALAR_SOURCE,
        CODEC
    ))
}

const CODEC: &str = r#"
 const fault=hostFault||(code=>{throw Object.assign(Error(code),{code});});
 const protocol=()=>fault('PROTOCOL_ERROR'),budget=()=>fault('VALUE_REJECTED');
 const ceilings={bytes:__IFC_LIMIT_provider_value_bytes__,nodes:__IFC_LIMIT_provider_value_nodes__,depth:__IFC_LIMIT_provider_value_depth__,items:__IFC_LIMIT_provider_value_items__};
 const extended=contract.schema_version===2;
 if(!limits||Object.keys(limits).length!==4||Object.keys(ceilings).some(k=>!Number.isSafeInteger(limits[k])||limits[k]<(extended&&k!=='depth'?0:1)||(!extended||k==='depth')&&limits[k]>ceilings[k]))budget();
 limits=Object.freeze(Object.fromEntries(Object.entries(limits).map(([k,v])=>[k,extended&&v===0?Infinity:v])));
 // Reflection rejects accessors without invoking them. Malicious Proxy traps
 // in trusted host values remain a violated host premise, not JS preemption.
 function object(value,keys=null){
  if(value===null||typeof value!=='object'||Array.isArray(value))protocol();
  const proto=Object.getPrototypeOf(value);if(proto!==null&&proto!==Object.prototype)protocol();
  const names=Reflect.ownKeys(value);if(names.length>limits.items+4)budget();
  if(names.some(k=>typeof k!=='string')||keys&&(names.length!==keys.length||keys.some(k=>!Object.hasOwn(value,k))))protocol();
  const out=Object.create(null);
  for(const name of names){const d=Object.getOwnPropertyDescriptor(value,name);if(!d||!Object.hasOwn(d,'value')||!d.enumerable)protocol();out[name]=d.value;}
  return out;
 }
 function array(value,max=limits.items,exact=null){
  if(!Array.isArray(value)||Object.getPrototypeOf(value)!==Array.prototype)protocol();
  const size=Object.getOwnPropertyDescriptor(value,'length')?.value;
  if(!Number.isSafeInteger(size)||size<0||size>max)budget();
  if(exact!==null&&size!==exact)protocol();
  const keys=Reflect.ownKeys(value);if(keys.length!==size+1)protocol();
  const out=[];for(let i=0;i<size;i++){const d=Object.getOwnPropertyDescriptor(value,String(i));if(!d||!Object.hasOwn(d,'value')||!d.enumerable)protocol();out.push(d.value);}
  return out;
 }
 const text=value=>{if(typeof value!=='string'||!value.isWellFormed())protocol();return value;};
 const shape=(value,tag,keys)=>{const out=object(value,keys);if(out.tag!==tag)protocol();return out;};
 const freeze=Object.freeze;
 function convert(type,input,decode,frame=false){
  let nodes=0,bytes=0;
  const charge=value=>{text(value);bytes+=utf8(value);if(bytes>limits.bytes)budget();return value;};
  function visit(t,raw,depth){
   if(++nodes>limits.nodes||depth>limits.depth)budget();
   const wrap=(pn,value)=>[freeze(pn),value];
   if(['text','number','bool'].includes(t.kind)){
    let value=decode?shape(raw,t.kind,['tag','value']).value:raw;
    if(t.kind==='text'){text(value);if(contract.schema_version===1&&utf8(value)>__IFC_LIMIT_text_bytes__)protocol();charge(value);}
    else if(t.kind==='number'){if(typeof value!=='number'||!Number.isFinite(value))protocol();if(value===0)value=0;}
    else if(typeof value!=='boolean')protocol();
    return wrap({tag:t.kind,value},value);
   }
   if(t.kind==='option'){
    if(t.item.kind==='option')protocol();
    const value=decode?shape(raw,'option',['tag','value']).value:raw;
    if(value===null)return wrap({tag:'option',value:null},null);
    const [pn,v]=visit(t.item,value,depth+1);return wrap({tag:'option',value:pn},v);
   }
   if(t.kind==='list'){
    const items=array(decode?shape(raw,'list',['tag','items']).items:raw),pn=[],value=[];
    for(const item of items){const [p,v]=visit(t.item,item,depth+1);pn.push(p);value.push(v);}
    return wrap({tag:'list',items:freeze(pn)},freeze(value));
   }
   const patch=t.kind==='patch',name=patch?t.record:t.name;
   if((!patch&&t.kind!=='named')||!Object.hasOwn(contract.schemas,name))protocol();
   const definition=contract.schemas[name];
   charge(name);
   if(!patch&&definition.kind==='scalar'){
    const supplied=decode?shape(raw,'scalar',['tag','type','value']):null;
    if(supplied&&supplied.type!==name)protocol();
    const value=text(decode?supplied.value:raw);if(scalarParse(name,value)!==value)protocol();charge(value);
    return wrap({tag:'scalar',type:name,value},value);
   }
   if(!patch&&definition.kind==='union'){
    const supplied=decode?shape(raw,'union',['tag','type','variant','payload']):object(raw,['tag','value']);
    if(decode&&supplied.type!==name)protocol();
    const variant=text(decode?supplied.variant:supplied.tag);
    if(!Object.hasOwn(definition.variants,variant))protocol();
    charge(variant);
    const payload=decode?supplied.payload:supplied.value,ty=definition.variants[variant];
    let pn=null,value=null;if(ty!==null){[pn,value]=visit(ty,payload,depth+1);}else if(payload!==null)protocol();
    return wrap({tag:'union',type:name,variant,payload:pn},freeze({tag:variant,value}));
   }
   if(definition.kind!=='record')protocol();
   const tag=patch?'patch':'record',values=Object.create(null);
   if(decode){
    const supplied=shape(raw,tag,['tag','type','fields']);if(supplied.type!==name)protocol();
    const pairs=array(supplied.fields);let previous=null;
    for(const rawPair of pairs){const pair=array(rawPair,2,2),key=text(pair[0]);if(previous!==null&&previous>=key)protocol();previous=key;values[key]=pair[1];}
   }else Object.assign(values,object(raw));
   const keys=Object.keys(values).sort(),fields=definition.fields;
   if(keys.length>limits.items)budget();
   if(!patch&&keys.length!==Object.keys(fields).length)protocol();
   const pairs=[],out=Object.create(null);
   for(const key of keys){if(!Object.hasOwn(fields,key))protocol();charge(key);const [pn,v]=visit(fields[key],values[key],depth+1);pairs.push(freeze([key,pn]));out[key]=v;}
   return wrap({tag,type:name,fields:freeze(pairs)},freeze(out));
  }
  const [pn,value]=visit(type,input,0);
  // Size detached ordinary data only: no provider getter/toJSON can execute.
  // This is serialization for the byte bound, never JSON/Markdown reparsing.
  const encodedBytes=utf8(JSON.stringify(pn));if(encodedBytes>limits.bytes)budget();
  if(frame)return freeze({value,bytes:encodedBytes});
  return decode?value:pn;
 }
 return freeze({encode:(type,value)=>convert(type,value,false),decode:(type,value)=>convert(type,value,true),decodeFrame:(type,value)=>convert(type,value,true,true)});
"#;
