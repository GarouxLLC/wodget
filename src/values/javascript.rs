//! One emitted implementation, exercised against the Rust scalar/codec cases.
macro_rules! scalar_source {
    () => { r#"
const utf8=s=>new TextEncoder().encode(s).length;
function scalarParse(name,s){
 const t=program.scalars[name];if(!t||typeof s!=='string'||t.kind!=='json'&&(s.length>__IFC_LIMIT_named_text_bytes__||utf8(s)>__IFC_LIMIT_named_text_bytes__))return null;
 // JS can contain lone surrogates; Rust strings cannot. Never replace them silently.
 if(!s.isWellFormed())return null;
 if(t.kind==='json')return scalarJson(s)?s:null;
 if(t.kind==='text')return utf8(s)<=t.max_utf8_bytes&&(!t.max_utf16_units||s.length<=t.max_utf16_units)?s:null;
 if(t.kind==='enum')return t.values.includes(s)?s:null;
 if(t.kind==='integer'){
   if(!/^-?(0|[1-9][0-9]*)$/.test(s)||s.length>39)return null;
   const n=BigInt(s),bits=BigInt(t.bits),min=t.signed?-(1n<<(bits-1n)):0n,max=t.signed?(1n<<(bits-1n))-1n:(1n<<bits)-1n;
   return n>=min&&n<=max?n.toString():null;
 }
 if(t.kind==='decimal'){
   if(s.length>t.precision+3)return null;
   const m=/^(-?)(0|[1-9][0-9]*)(?:\.([0-9]+))?$/.exec(s);
   if(!m||(m[3]?.length??0)!==t.scale||(t.scale===0&&m[3]!==undefined))return null;
   const n=BigInt(m[1]+m[2]+(m[3]??'')),limit=10n**BigInt(t.precision);
   return n>-limit&&n<limit?decimalFormat(n,t.scale):null;
 }
 if(t.kind==='uuid')return /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/.test(s)?s.toLowerCase():null;
 const leap=y=>y%4===0&&(y%100!==0||y%400===0),days=(y,m)=>[31,leap(y)?29:28,31,30,31,30,31,31,30,31,30,31][m-1];
 const d=/^([0-9]{4})-([0-9]{2})-([0-9]{2})/.exec(s);if(!d)return null;
 const y=Number(d[1]),m=Number(d[2]),day=Number(d[3]);if(y<1||m<1||m>12||day<1||day>days(y,m))return null;
 if(t.kind==='date')return s.length===10?s:null;
 if(t.kind==='instant'){
   const v=/^[0-9]{4}-[0-9]{2}-[0-9]{2}T([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.([0-9]{1,9}))?(Z|[+-][0-9]{2}:[0-9]{2})$/.exec(s);
   if(!v||Number(v[1])>23||Number(v[2])>59||Number(v[3])>59)return null;
   const zone=v[5];if(zone!=='Z'&&(Number(zone.slice(1,3))>23||Number(zone.slice(4))>59))return null;
   const fraction=v[4]||'',n=Date.parse(s.slice(0,19)+'.'+fraction.slice(0,3).padEnd(3,'0')+zone);if(!Number.isFinite(n))return null;const out=new Date(n).toISOString().replace('Z',fraction.slice(3).replace(/0+$/,'')+'Z');return /^[0-9]{4}-/.test(out)&&!out.startsWith('0000')?out:null;
 }
 return null;
}
// Validate JSON without interpreting numeric lexemes or accepting duplicate keys.
function scalarJson(raw){
 let i=0;const bad=()=>{throw Error('invalid JSON scalar');},ws=()=>{while(/[ \t\r\n]/.test(raw[i]??'x'))i++;};
 function string(){const start=i++;while(i<raw.length){const c=raw[i++];if(c==='"'){const s=JSON.parse(raw.slice(start,i));if(!s.isWellFormed())bad();return s;}if(c==='\\')i++;}bad();}
 function value(depth){if(depth>__IFC_LIMIT_json_depth__)bad();ws();const c=raw[i];
  if(c==='"'){string();return;}
  if(c==='['){i++;ws();if(raw[i]===']'){i++;return;}while(true){value(depth+1);ws();if(raw[i]===']'){i++;return;}if(raw[i++]!==',')bad();}}
  if(c==='{'){i++;const keys=new Set();ws();if(raw[i]==='}'){i++;return;}while(true){ws();if(raw[i]!=='"')bad();const k=string();if(keys.has(k))bad();keys.add(k);ws();if(raw[i++]!==':')bad();value(depth+1);ws();if(raw[i]==='}'){i++;return;}if(raw[i++]!==',')bad();}}
  for(const s of ['true','false','null'])if(raw.startsWith(s,i)){i+=s.length;return;}
  const m=/^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/.exec(raw.slice(i));if(!m)bad();i+=m[0].length;
 }try{value(0);ws();return i===raw.length;}catch{return false;}
}
function decimalFormat(n,scale){if(!scale)return n.toString();const sign=n<0n?'-':'';const d=(n<0n?-n:n).toString().padStart(scale+1,'0');return sign+d.slice(0,-scale)+'.'+d.slice(-scale);}
"# };
}
pub(crate) const SCALAR_SOURCE: &str = scalar_source!();
pub(crate) const SOURCE: &str = concat!(
    scalar_source!(),
    r#"function scalarAdd(t,a,b){const s=program.scalars[t.record];if(!s||!['integer','decimal'].includes(s.kind))fail('TYPE_DENIED');a=scalarParse(t.record,a);b=scalarParse(t.record,b);if(a===null||b===null)return null;const n=BigInt(a.replace('.',''))+BigInt(b.replace('.',''));return scalarParse(t.record,s.kind==='decimal'?decimalFormat(n,s.scale):n.toString());}
function valueCompare(t,a,b,budget={n:0}){
 if(++budget.n>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');
 if(t.list){for(let i=0;i<Math.min(a.length,b.length);i++){const c=valueCompare(t.list,a[i],b[i],budget);if(c)return c;}return Math.sign(a.length-b.length);}
 const s=t.record&&program.scalars[t.record];
 if(s?.kind==='integer'||s?.kind==='decimal'){a=BigInt(a.replace('.',''));b=BigInt(b.replace('.',''));}
 if(s?.kind==='instant'){const key=v=>v.slice(0,20)+v.slice(20,-1).padEnd(9,'0')+'Z';a=key(scalarParse(t.record,a));b=key(scalarParse(t.record,b));}
 if(typeof a==='string'&&typeof b==='string'){const aa=Array.from(a,c=>c.codePointAt(0)),bb=Array.from(b,c=>c.codePointAt(0));for(let i=0;i<Math.min(aa.length,bb.length);i++){if(++budget.n>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');if(aa[i]!==bb[i])return aa[i]<bb[i]?-1:1;}return Math.sign(aa.length-bb.length);}
 return a===b?0:a<b?-1:1;
}
function projectValues(name,items,keys,t){
 if(!Array.isArray(items)||!Array.isArray(keys)||items.length!==keys.length||items.length>__IFC_LIMIT_list_items__)fail('VALUE_REJECTED');
 const checked=typed(keys,{list:t}),budget={n:0},order=items.map((v,i)=>i);wireEncode(checked,{list:t});
 const cmp=(a,b)=>valueCompare(t,checked[a],checked[b],budget)*(name==='sort_desc_by'?-1:1);
 for(let width=1;width<order.length;width*=2){const next=[];for(let start=0;start<order.length;start+=2*width){let a=start,b=Math.min(start+width,order.length);const middle=b,end=Math.min(start+2*width,order.length);while(a<middle&&b<end)next.push(cmp(order[a],order[b])<=0?order[a++]:order[b++]);while(a<middle)next.push(order[a++]);while(b<end)next.push(order[b++]);}order.splice(0,order.length,...next);}
 if(name==='distinct_by'){const keep=new Set();for(let j=0;j<order.length;j++){if(j===0||valueCompare(t,checked[order[j-1]],checked[order[j]],budget)!==0)keep.add(order[j]);}return harden(items.filter((_,i)=>keep.has(i)));}
 if(name!=='sort_by'&&name!=='sort_desc_by')fail('TYPE_DENIED');return harden(order.map(i=>items[i]));
}
function boundedIndex(n,max){if(!Number.isSafeInteger(n)||n<0||n>max)fail('VALUE_REJECTED');return n;}
function pureValue(name,args,t,actor=null){
 let out;const a=args[0];
 if(name==='trim')out=a.replace(/^[\u0009-\u000d\u0020\u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+|[\u0009-\u000d\u0020\u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+$/g,'');
 else if(name==='lower_ascii')out=a.replace(/[A-Z]/g,c=>c.toLowerCase());
 else if(name==='upper_ascii')out=a.replace(/[a-z]/g,c=>c.toUpperCase());
 // Empty separators split Unicode scalar values, as length/substring do.
 // Combining marks remain separate scalars; no grapheme segmentation is implied.
 else if(name==='split'){out=args[1]===''?Array.from(a):a.split(args[1]);if(out.length>__IFC_LIMIT_list_items__)fail('VALUE_REJECTED');}
 else if(name==='substring'){const start=boundedIndex(args[1],__IFC_LIMIT_named_text_bytes__),count=boundedIndex(args[2],__IFC_LIMIT_text_bytes__);out=Array.from(a).slice(start,start+count).join('');}
 else if(name==='take')out=a.slice(0,boundedIndex(args[1],__IFC_LIMIT_list_items__));
 else if(name==='chunk'){const n=boundedIndex(args[1],__IFC_LIMIT_list_items__);if(!n)fail('VALUE_REJECTED');out=[];for(let i=0;i<a.length;i+=n)out.push(a.slice(i,i+n));}
 else if(name==='text')out=String(a);
 else fail('TYPE_DENIED');
 return typed(out,t,0,{n:0,actor});
}
// A private identity map distinguishes parser-created numeric tokens from JSON
// objects supplied by a provider. No string-key marker can impersonate a number.
const wireNumbers=new WeakMap();
const wireRanges=new WeakMap();
function protocolJson(raw){try{return JSON.parse(raw);}catch{fail('PROTOCOL_ERROR');}}
function wireParse(raw,limit=__IFC_LIMIT_value_bytes__,content=false){
 if(typeof raw!=='string'||utf8(raw)>limit)fail('VALUE_REJECTED');let i=0,n=0;
 const ws=()=>{while(/[ \t\r\n]/.test(raw[i]??'x'))i++;};
 function string(){const start=i++;while(i<raw.length){const c=raw[i++];if(c==='"'){const s=protocolJson(raw.slice(start,i));if(!s.isWellFormed())fail('PROTOCOL_ERROR');return s;}if(c==='\\')i++;}fail('PROTOCOL_ERROR');}
 function value(depth){ws();const start=i,out=readValue(depth);if(content&&out&&typeof out==='object')wireRanges.set(out,{start,end:i});return out;}
 function readValue(depth){ws();if(depth>__IFC_LIMIT_value_depth__||++n>(content?__IFC_LIMIT_content_wire_nodes__:__IFC_LIMIT_value_nodes__))fail('VALUE_REJECTED');const c=raw[i];
   if(c==='"')return string();
   if(c==='['){i++;const a=[];ws();if(raw[i]===']'){i++;return a;}while(true){if(a.length>=(content?__IFC_LIMIT_document_nodes__:__IFC_LIMIT_list_items__))fail('VALUE_REJECTED');a.push(value(depth+1));ws();if(raw[i]===']'){i++;return a;}if(raw[i++]!==',')fail('PROTOCOL_ERROR');}}
   if(c==='{'){i++;const o=Object.create(null);ws();if(raw[i]==='}'){i++;return o;}while(true){ws();if(raw[i]!=='"')fail('PROTOCOL_ERROR');const k=string();if(Object.hasOwn(o,k))fail('PROTOCOL_ERROR');ws();if(raw[i++]!==':')fail('PROTOCOL_ERROR');o[k]=value(depth+1);ws();if(raw[i]==='}'){i++;return o;}if(raw[i++]!==',')fail('PROTOCOL_ERROR');}}
   for(const [s,v]of [['true',true],['false',false],['null',null]])if(raw.startsWith(s,i)){i+=s.length;return v;}
   const m=/^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/.exec(raw.slice(i));if(!m)fail('PROTOCOL_ERROR');i+=m[0].length;const token=Object.freeze({});wireNumbers.set(token,m[0]);return token;
 }const out=value(0);ws();if(i!==raw.length)fail('PROTOCOL_ERROR');return out;
}
function wireDecode(v,t,depth=0,budget={n:0}){
 if(depth>__IFC_LIMIT_value_depth__||++budget.n>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');
 if(t.option)return v===null?null:wireDecode(v,t.option,depth+1,budget);
 if(t.list){if(!Array.isArray(v)||v.length>__IFC_LIMIT_list_items__)fail('PROTOCOL_ERROR');return v.map(x=>wireDecode(x,t.list,depth+1,budget));}
 const numeric=v&&typeof v==='object'?wireNumbers.get(v):undefined;
 if(t==='number'){if(numeric===undefined)fail('PROTOCOL_ERROR');return typed(Number(numeric),t);}
 if(t.record&&program.scalars[t.record]?.kind==='integer'){if(numeric===undefined||!/^[-0-9]+$/.test(numeric))fail('PROTOCOL_ERROR');const result=scalarParse(t.record,numeric);if(result===null)fail('VALUE_REJECTED');return result;}
 if(numeric!==undefined)fail('PROTOCOL_ERROR');
 if(t.patch){const fields=program.records[t.patch.record];if(!fields||!v||typeof v!=='object'||Array.isArray(v))fail('PROTOCOL_ERROR');const out={};for(const k of Object.keys(v)){if(!Object.hasOwn(fields,k))fail('PROTOCOL_ERROR');Object.defineProperty(out,k,{value:wireDecode(own(v,k),fields[k],depth+1,budget),enumerable:true});}return out;}
 // Same closed {tag,value} representation as the Rust codec. Provider wire
 // admission does not yet accept unions; this keeps the two codecs equal.
 if(t.record&&program.unions[t.record]){const variants=program.unions[t.record];if(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length!==2||!Object.hasOwn(v,'tag')||!Object.hasOwn(v,'value'))fail('PROTOCOL_ERROR');const tag=own(v,'tag');if(typeof tag!=='string'||!Object.hasOwn(variants,tag))fail('PROTOCOL_ERROR');return {tag,value:wireDecode(own(v,'value'),variants[tag],depth+1,budget)};}
 if(t.record&&program.records[t.record]){const fields=program.records[t.record];if(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length!==Object.keys(fields).length)fail('PROTOCOL_ERROR');const out={};for(const [k,s]of Object.entries(fields))Object.defineProperty(out,k,{value:wireDecode(own(v,k),s,depth+1,budget),enumerable:true});return out;}
 return typed(v,t);
}
function wireEncode(v,t){
 v=typed(v,t);
 function write(v,t){if(t.patch)return '{'+Object.keys(v).map(k=>JSON.stringify(k)+':'+write(own(v,k),program.records[t.patch.record][k])).join(',')+'}';if(t.option)return v===null?'null':write(v,t.option);if(t.list)return '['+v.map(v=>write(v,t.list)).join(',')+']';if(t.record&&program.scalars[t.record]?.kind==='integer')return v;if(t.record&&program.unions[t.record])return '{"tag":'+JSON.stringify(v.tag)+',"value":'+write(v.value,program.unions[t.record][v.tag])+'}';if(t.record&&program.records[t.record])return '{'+Object.entries(program.records[t.record]).map(([k,t])=>JSON.stringify(k)+':'+write(v[k],t)).join(',')+'}';return JSON.stringify(v);}
 const raw=write(v,t);if(utf8(raw)>__IFC_LIMIT_value_bytes__)fail('VALUE_REJECTED');return raw;
}
"#
);
