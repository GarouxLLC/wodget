//! Actor-owned immutable values. Payloads live only while ledger roots retain
//! them; private weak brands alone never keep released payloads alive.
pub const SOURCE: &str = r#"
function createDocumentValueStore(){
 const ledger=createDocumentRetention(),brands=new WeakMap(),payloads=new Map(),roots=new Map(),actorRoots=new Map(),identities=new Map(),backingMetadata=new Map();let nextIdentity=1;
 const fail=code=>{throw Error(code);},utf8=s=>new TextEncoder().encode(s).length;
 const denyLinks=Object.freeze({allowsRoute:()=>false,allowsExternal:()=>false});
 function root(a,r){ledger.usage(a);const m=roots.get(r);if(!m)fail('Retired');if(m.actor!==a)fail('Owner');return m;}
 function meta(a,v,k=null){ledger.usage(a);const m=brands.get(v);if(!m||!payloads.has(m.backing))fail('Retired');if(m.actor!==a)fail('Owner');if(k!==null&&m.kind!==k)fail('Type');return m;}
 function discard(backings){for(const b of backings){const m=backingMetadata.get(b);if(m){const pool=identities.get(m.actor),entry=pool.get(m.key);if(--entry.count===0)pool.delete(m.key);backingMetadata.delete(b);}payloads.delete(b);}}
 function brand(a,backing,kind,payload){
  const key=(kind==='doc_text'?'doc_text':'document')+':'+(kind==='doc_text'?payload:payload.canonical),pool=identities.get(a);let entry=pool.get(key);
  if(!entry){if(!Number.isSafeInteger(nextIdentity))fail('Limit');entry={id:nextIdentity++,count:0};pool.set(key,entry);}entry.count++;
  const value=Object.freeze({}),metadata={actor:a,backing,kind,identity:entry.id};brands.set(value,metadata);backingMetadata.set(backing,{...metadata,key});payloads.set(backing,payload);return value;
 }
 function close(a,r){root(a,r);discard(ledger.release(a,r));roots.delete(r);actorRoots.get(a).delete(r);}
 function set(a,r,values){const old=root(a,r),backings=values.map(v=>meta(a,v).backing);discard(ledger.replace(a,r,backings));old.values=new Set(values);}
 function importValue(a,r,kind,raw,policy=denyLinks,decoded=null){
  const target=root(a,r);if(kind!=='document'&&kind!=='doc_text')fail('Type');
  if(decoded===null&&(typeof raw!=='string'||!raw.isWellFormed()))fail('invalid_input');
  const bytes=decoded===null?utf8(raw):decoded.bytes;if(!Number.isSafeInteger(bytes)||bytes<0||bytes>(kind==='document'?__IFC_LIMIT_document_wire_bytes__:__IFC_LIMIT_document_text_wire_bytes__))fail('limit_exceeded');
  const input=ledger.reserve(a,bytes,'text');let pending=null,backing=null;
  try {
   let payload,charge;
   if(kind==='document'){
    const processor=createDocumentProcessor(policy,n=>{if(pending!==null)fail('InvalidReservation');pending=ledger.reserve(a,n,'document');});
    payload=decoded===null?processor.decode(raw):processor.decodeParsed(decoded.value,decoded.numeric,bytes);charge=payload.accounting_bytes;
   }else{
    // JSON decoding scratch is bounded by the special input frame. No value is
    // published until its immutable backing charge has been reserved.
    if(decoded===null){try{payload=JSON.parse(raw);}catch{fail('invalid_input');}}else payload=decoded.value;
    if(typeof payload!=='string'||!payload.isWellFormed())fail('invalid_input');
    if(utf8(payload)>__IFC_LIMIT_document_source_bytes__)fail('limit_exceeded');
    charge=Math.max(utf8(JSON.stringify(payload)),4*payload.length);pending=ledger.reserve(a,charge,'text');
   }
   backing=ledger.admit(a,pending,charge,kind==='document'?'document':'text');
   const value=brand(a,backing,kind,payload);
   // Validation and reservation failures leave the destination root untouched.
   set(a,r,[...target.values,value]);
   discard(ledger.release(a,pending));pending=null;return value;
  }catch(error){if(pending!==null)discard(ledger.release(a,pending));throw error;}
  finally{ledger.release(a,input);}
 }
 return Object.freeze({
  actor(){const a=ledger.actor();actorRoots.set(a,new Set());identities.set(a,new Map());return a;},
  open(a){const r=ledger.retain(a,[]);roots.set(r,{actor:a,values:new Set()});actorRoots.get(a).add(r);return r;},
  close,set,import:importValue,
  importDecoded(a,r,kind,value,bytes,numeric,policy=denyLinks){return importValue(a,r,kind,null,policy,{value,bytes,numeric});},
  merge(a,target,source){const left=root(a,target),right=root(a,source);set(a,target,[...left.values,...right.values]);},
  check(a,value,kind){meta(a,value,kind);return value;},
  convert(a,value,kind){const m=meta(a,value);if(!['document','document_value'].includes(m.kind)||!['document','document_value'].includes(kind))fail('Type');if(m.kind===kind)return value;const alias=Object.freeze({});brands.set(alias,{...m,kind});return alias;},
  editorSnapshot(a,r,build){const target=root(a,r);let pending=null;
   try{const payload=build(bytes=>{if(pending!==null)fail('InvalidReservation');pending=ledger.reserve(a,bytes,'document');});if(pending===null||!admittedDocuments.has(payload))fail('Type');const backing=ledger.admit(a,pending,payload.accounting_bytes,'document'),value=brand(a,backing,'document_value',payload);set(a,r,[...target.values,value]);return value;}
   finally{if(pending!==null)discard(ledger.release(a,pending));}
  },
    reserveEditorSnapshot(a,bytes){let reservation=ledger.reserve(a,bytes,'document');
     const release=()=>{if(reservation===null)return;const held=reservation;reservation=null;try{discard(ledger.release(a,held));}catch(e){if(e.message!=='Retired')throw e;}};
     return {release,publish(r,build){if(reservation===null)fail('InvalidReservation');const target=root(a,r);try{let checked=false;const payload=build(charge=>{if(checked||charge>bytes)fail('InvalidReservation');checked=true;});if(!checked||!admittedDocuments.has(payload))fail('Type');const backing=ledger.admit(a,reservation,payload.accounting_bytes,'document'),value=brand(a,backing,'document_value',payload);set(a,r,[...target.values,value]);return value;}finally{release();}}};
    },
    reserveWork(a,bytes){const reservation=ledger.reserve(a,bytes,'text');let released=false;return ()=>{if(released)return;released=true;try{ledger.release(a,reservation);}catch(e){if(e.message!=='Retired')throw e;}};},
  branded(value){return brands.has(value);},
  read(a,value){return payloads.get(meta(a,value).backing);},
  key(a,value){const m=meta(a,value);return [m.kind,m.identity];},
  snapshot(value){const m=brands.get(value);if(!m||!payloads.has(m.backing))fail('Retired');return [m.kind,m.identity];},
  equal(a,left,right){const l=meta(a,left),r=meta(a,right);if(l.kind!==r.kind)return false;if(l.backing===r.backing)return true;const x=payloads.get(l.backing),y=payloads.get(r.backing);return l.kind==='doc_text'?x===y:x.canonical===y.canonical;},
  export(a,value,format,policy=denyLinks,options={references:false}){const m=meta(a,value,'document');return createDocumentProcessor(policy).export(payloads.get(m.backing),format,options);},
  parse(a,r,value,format,policy=denyLinks,options={references:false}){
   const target=root(a,r),source=payloads.get(meta(a,value,'doc_text').backing);let pending=null;
   try{const processor=createDocumentProcessor(policy,n=>{if(pending!==null)fail('InvalidReservation');pending=ledger.reserve(a,n,'document');});
    const parsed=processor.parse(source,format,options),payload=parsed.document,backing=ledger.admit(a,pending,payload.accounting_bytes,'document'),document=brand(a,backing,'document',payload);
    set(a,r,[...target.values,document]);
    return {...parsed,document};
   }finally{if(pending!==null)discard(ledger.release(a,pending));}
  },
  exportText(a,r,value,format,policy=denyLinks,options={references:false}){
   root(a,r);const m=meta(a,value,'document'),temporary=ledger.reserve(a,__IFC_LIMIT_document_wire_bytes__,'text');
   try{const text=createDocumentProcessor(policy).export(payloads.get(m.backing),format,options);
    return importValue(a,r,'doc_text',null,policy,{value:text,bytes:utf8(JSON.stringify(text)),numeric:null});
   }finally{ledger.release(a,temporary);}
  },
  retire(a){discard(ledger.retire(a));for(const r of actorRoots.get(a))roots.delete(r);actorRoots.delete(a);identities.delete(a);},
  usage:a=>ledger.usage(a),sessionBytes:()=>ledger.sessionBytes()
 });
}
"#;
