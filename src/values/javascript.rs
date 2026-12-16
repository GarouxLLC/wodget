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

/// Conditional conversion and typed wire-JSON helpers; emitted only when an
/// application's IR uses conversion calls (`api.convert`, `api.decodeJson`, or
/// `api.encodeJson`). Applications without conversions omit this payload.
pub(crate) const CONVERSION_SOURCE: &str = r#"
function f64Parts(x){
 const dv=new DataView(new ArrayBuffer(8));dv.setFloat64(0,x,false);
 const hi=dv.getUint32(0,false),lo=dv.getUint32(4,false);
 const sign=(hi>>>31)!==0,expBits=(hi>>>20)&0x7ff,frac=(BigInt(hi&0xfffff)<<32n)|BigInt(lo);
 if(expBits===0){if(frac===0n)return {sign,m:0n,e:0};let m=frac,e=-1074;while((m&1n)===0n){m>>=1n;e++;}return {sign,m,e};}
 let m=(1n<<52n)|frac,e=expBits-1075;while((m&1n)===0n){m>>=1n;e++;}return {sign,m,e};
}
function roundDiv(num,den,mode){
 const q=num/den,r=num%den;
 if(mode==='exact')return r===0n?q:null;
 if(mode==='down')return q;
 const twice=r*2n;
 if(mode==='half_up')return twice>=den?q+1n:q;
 if(mode==='half_even')return twice>den||(twice===den&&q%2n===1n)?q+1n:q;
 return null;
}
function f64ToScaledInt(n,scale,mode){
 if(typeof n!=='number'||!Number.isFinite(n))return null;
 if(mode!=='half_even'&&mode!=='half_up'&&mode!=='down'&&mode!=='exact')return null;
 const f=f64Parts(n);if(f.m===0n)return 0n;
 const p=f.e+scale,num=f.m*(5n**BigInt(scale));
 const q=p>=0?(num<<BigInt(p)):roundDiv(num,1n<<BigInt(-p),mode);
 if(q===null)return null;
 return q===0n?0n:(f.sign?-q:q);
}
function convBeforeYear(y){const n=y-1;return 365*n+Math.floor(n/4)-Math.floor(n/100)+Math.floor(n/400);}
function convMonthDays(y,m){return m===2?(y%4===0&&(y%100!==0||y%400===0)?29:28):(m===4||m===6||m===9||m===11?30:31);}
function parseDecRaw(d){
 if(typeof d!=='string')return null;
 const m=/^(-?)(0|[1-9][0-9]*)(?:\.([0-9]+))?$/.exec(d);if(!m)return null;
 const frac=m[3]??'';return {neg:m[1]==='-',abs:BigInt(m[2]+frac),scale:frac.length};
}
function convertValue(op,args){
 if(!Array.isArray(args))fail('TYPE_DENIED');
 const [a,b,c,d]=args;
 if(op==='parse_number'){
   if(typeof a!=='string'||a.length>__IFC_LIMIT_text_bytes__||!/^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?$/.test(a))return null;
   const n=Number(a);return Number.isFinite(n)?(n===0?0:n):null;
 }
 if(op==='parse_bool')return a==='true'?true:a==='false'?false:null;
 if(op==='to_number'){const n=typeof a==='number'?a:Number(a);if(!Number.isFinite(n))fail('VALUE_REJECTED');return n===0?0:n;}
 if(op==='approx_number'){const n=Number(a);if(!Number.isFinite(n))fail('VALUE_REJECTED');return n===0?0:n;}
 if(op==='exact_number'){
   if(typeof a!=='string')return null;
   if(!a.includes('.')){
     if(!/^-?(?:0|[1-9][0-9]*)$/.test(a)||a.length>39)return null;
     const bi=BigInt(a);if(bi<-9007199254740991n||bi>9007199254740991n)return null;
     const n=Number(bi);return n===0?0:n;
   }
   const m=/^(-?)(0|[1-9][0-9]*)\.([0-9]+)$/.exec(a);if(!m)return null;
   const scale=m[3].length;if(scale>__IFC_LIMIT_decimal_precision__)return null;
   const n=Number(a);if(!Number.isFinite(n))return null;
   const neg=m[1]==='-',decAbs=BigInt(m[2]+m[3]);
   if(decAbs===0n)return 0;
   const f=f64Parts(n);if(f.sign!==neg)return null;
   const p10=10n**BigInt(scale);
   const eq=f.e>=0?decAbs===(f.m<<BigInt(f.e))*p10:(decAbs<<BigInt(-f.e))===f.m*p10;
   if(!eq||(Math.trunc(n)===n&&!Number.isSafeInteger(n)))return null;
   return n===0?0:n;
 }
 if(op==='from_number'){
   const t=program.scalars[a];if(!t||t.kind!=='integer')return null;
   if(typeof b!=='number'||!Number.isFinite(b)||Math.trunc(b)!==b||!Number.isSafeInteger(b))return null;
   return scalarParse(a,b===0?'0':BigInt(b).toString());
 }
 if(op==='int_to_dec'){
   const t=program.scalars[a];if(!t||t.kind!=='decimal'||typeof b!=='string'||!/^-?(?:0|[1-9][0-9]*)$/.test(b)||b.length>39)return null;
   return scalarParse(a,decimalFormat(BigInt(b)*(10n**BigInt(t.scale)),t.scale));
 }
 if(op==='widen_dec'){
   const t=program.scalars[a];if(!t||t.kind!=='decimal'||typeof b!=='string')return null;
   const m=/^(-?)(0|[1-9][0-9]*)(?:\.([0-9]+))?$/.exec(b);if(!m)return null;
   const frac=m[3]??'';if(frac.length>t.scale)return null;
   const out=t.scale===0?m[1]+m[2]:m[1]+m[2]+'.'+frac.padEnd(t.scale,'0');
   return scalarParse(a,out);
 }
 if(op==='dec_from_number'){
   const t=program.scalars[a];if(!t||t.kind!=='decimal')return null;
   const q=f64ToScaledInt(b,t.scale,c);
   return q===null?null:scalarParse(a,decimalFormat(q,t.scale));
 }
 if(op==='dec_rescale'){
   const t=program.scalars[a];if(!t||t.kind!=='decimal')return null;
   if(c!=='half_even'&&c!=='half_up'&&c!=='down'&&c!=='exact')return null;
   const p=parseDecRaw(b);if(!p)return null;
   const q=p.scale<=t.scale?p.abs*(10n**BigInt(t.scale-p.scale)):roundDiv(p.abs,10n**BigInt(p.scale-t.scale),c);
   if(q===null)return null;
   return scalarParse(a,decimalFormat(q===0n?0n:(p.neg?-q:q),t.scale));
 }
 if(op==='int_from_dec'){
   const t=program.scalars[a];if(!t||t.kind!=='integer')return null;
   if(c!=='half_even'&&c!=='half_up'&&c!=='down'&&c!=='exact')return null;
   const p=parseDecRaw(b);if(!p)return null;
   const q=p.scale===0?p.abs:roundDiv(p.abs,10n**BigInt(p.scale),c);
   if(q===null)return null;
   return scalarParse(a,(q===0n?0n:(p.neg?-q:q)).toString());
 }
 if(op==='parse_int'){
   const t=program.scalars[a];if(!t||t.kind!=='integer'||typeof b!=='string'||b.length>__IFC_LIMIT_text_bytes__)return null;
   const m=/^([+-]?)([0-9]+)$/.exec(b.replace(/^[ \t\r\n]+|[ \t\r\n]+$/g,''));if(!m)return null;
   const digits=m[2].replace(/^0+/,'')||'0';
   return scalarParse(a,m[1]==='-'&&digits!=='0'?'-'+digits:digits);
 }
 if(op==='parse_dec'){
   const t=program.scalars[a];if(!t||t.kind!=='decimal'||typeof b!=='string'||b.length>__IFC_LIMIT_text_bytes__)return null;
   const m=/^([+-]?)([0-9]+)(?:\.([0-9]+))?$/.exec(b.replace(/^[ \t\r\n]+|[ \t\r\n]+$/g,''));if(!m)return null;
   const fracRaw=m[3]??'';if(fracRaw.length>t.scale)return null;
   const whole=m[2].replace(/^0+/,'')||'0',frac=fracRaw.padEnd(t.scale,'0');
   const body=t.scale===0?whole:whole+'.'+frac,zero=whole==='0'&&/^0*$/.test(frac);
   return scalarParse(a,m[1]==='-'&&!zero?'-'+body:body);
 }
 if(op==='parse_dec_rounded'){
   const t=program.scalars[a];if(!t||t.kind!=='decimal'||typeof b!=='string'||b.length>__IFC_LIMIT_text_bytes__)return null;
   if(c!=='half_even'&&c!=='half_up'&&c!=='down'&&c!=='exact')return null;
   const m=/^([+-]?)([0-9]+)(?:\.([0-9]+))?$/.exec(b.replace(/^[ \t\r\n]+|[ \t\r\n]+$/g,''));if(!m)return null;
   const neg=m[1]==='-',whole=m[2].replace(/^0+/,'')||'0',fracRaw=m[3]??'';
   if(fracRaw.length<=t.scale){
     const frac=fracRaw.padEnd(t.scale,'0'),body=t.scale===0?whole:whole+'.'+frac,zero=whole==='0'&&/^0*$/.test(frac);
     return scalarParse(a,neg&&!zero?'-'+body:body);
   }
   const kept=fracRaw.slice(0,t.scale),discarded=fracRaw.slice(t.scale),nonzero=/[1-9]/.test(discarded);
   if(c==='exact'&&nonzero)return null;
   let q=BigInt(whole+kept);
   const inc=c==='half_up'?discarded[0]>='5':c==='half_even'?(discarded[0]>'5'||(discarded[0]==='5'&&(/[1-9]/.test(discarded.slice(1))||q%2n===1n))):false;
   if(inc)q+=1n;
   return scalarParse(a,decimalFormat(q===0n?0n:(neg?-q:q),t.scale));
 }
 if(op==='to_fixed'){
   if(typeof a!=='number'||!Number.isFinite(a)||typeof b!=='number'||!Number.isSafeInteger(b)||b<0||b>20)return null;
   const q=f64ToScaledInt(a,b,'half_even');if(q===null)return null;
   const out=decimalFormat(q,b);return utf8(out)<=__IFC_LIMIT_text_bytes__?out:null;
 }
 if(op==='try_text'){
   if(typeof a==='number'&&!Number.isFinite(a))return null;
   const s=String(a);return s.isWellFormed()&&utf8(s)<=__IFC_LIMIT_text_bytes__?s:null;
 }
 if(op==='epoch_ms'){
   if(typeof a!=='string')fail('VALUE_REJECTED');
   const m=/^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?Z$/.exec(a);if(!m)fail('VALUE_REJECTED');
   const y=Number(m[1]),mo=Number(m[2]),day=Number(m[3]),h=Number(m[4]),mi=Number(m[5]),s=Number(m[6]);
   if(y<1||mo<1||mo>12||day<1||day>convMonthDays(y,mo)||h>23||mi>59||s>59)fail('VALUE_REJECTED');
   let ordinal=convBeforeYear(y)+day-1;for(let k=1;k<mo;k++)ordinal+=convMonthDays(y,k);
   const ms=Number((m[7]||'').slice(0,3).padEnd(3,'0'));
   const out=((ordinal-719162)*86400+h*3600+mi*60+s)*1000+ms;
   return out===0?0:out;
 }
 if(op==='from_epoch_ms'){
   const t=program.scalars[a];if(!t||t.kind!=='instant')return null;
   let ms;
   if(typeof b==='number'){if(!Number.isSafeInteger(b))return null;ms=b;}
   else if(typeof b==='string'){if(!/^-?(?:0|[1-9][0-9]*)$/.test(b)||b.length>39)return null;const bi=BigInt(b);if(bi<-62135596800000n||bi>253402300799999n)return null;ms=Number(bi);}
   else return null;
   if(ms<-62135596800000||ms>253402300799999)return null;
   const total=ms+62135596800000;let days=Math.floor(total/86400000);const time=total-days*86400000;
   let low=1,high=10000;while(low+1<high){const mid=(low+high)>>>1;if(convBeforeYear(mid)<=days)low=mid;else high=mid;}
   days-=convBeforeYear(low);let month=1;while(days>=convMonthDays(low,month)){days-=convMonthDays(low,month);month++;}
   return String(low).padStart(4,'0')+'-'+String(month).padStart(2,'0')+'-'+String(days+1).padStart(2,'0')+'T'+String(Math.floor(time/3600000)).padStart(2,'0')+':'+String(Math.floor(time/60000)%60).padStart(2,'0')+':'+String(Math.floor(time/1000)%60).padStart(2,'0')+'.'+String(time%1000).padStart(3,'0')+'Z';
 }
 if(op==='date_parts'){
   if(typeof a!=='string'||a.length!==10||!/^\d{4}-\d{2}-\d{2}$/.test(a))fail('VALUE_REJECTED');
   const year=Number(a.slice(0,4)),month=Number(a.slice(5,7)),day=Number(a.slice(8));
   if(year<1||month<1||month>12||day<1||day>convMonthDays(year,month))fail('VALUE_REJECTED');
   let ordinal=convBeforeYear(year)+day-1;for(let k=1;k<month;k++)ordinal+=convMonthDays(year,k);
   return harden({year,month,day,weekday:(ordinal%7)+1});
 }
 if(op==='date_from_parts'){
   const t=program.scalars[a];if(!t||t.kind!=='date')return null;
   if(!Number.isSafeInteger(b)||!Number.isSafeInteger(c)||!Number.isSafeInteger(d))return null;
   if(b<1||b>9999||c<1||c>12||d<1||d>convMonthDays(b,c))return null;
   return String(b).padStart(4,'0')+'-'+String(c).padStart(2,'0')+'-'+String(d).padStart(2,'0');
 }
 if(op==='parse_radix'){
   const t=program.scalars[a];if(!t||t.kind!=='integer')return null;
   if(typeof b!=='string'||b.length===0||b.length>__IFC_LIMIT_text_bytes__)return null;
   if(c!==2&&c!==8&&c!==10&&c!==16)return null;
   const neg=b[0]==='-',digits=neg?b.slice(1):b;if(digits.length===0)return null;
   const r=BigInt(c);let acc=0n;
   for(let i=0;i<digits.length;i++){
     const ch=digits.charCodeAt(i);let dg=-1;
     if(ch>=48&&ch<=57)dg=ch-48;else if(ch>=97&&ch<=102)dg=ch-87;else if(ch>=65&&ch<=70)dg=ch-55;
     if(dg<0||dg>=c)return null;
     acc=acc*r+BigInt(dg);if(acc>=18446744073709551616n)return null;
   }
   return scalarParse(a,(acc===0n?0n:(neg?-acc:acc)).toString());
 }
 if(op==='format_radix'){
   if(b!==2&&b!==8&&b!==10&&b!==16)return null;
   let bi;
   if(typeof a==='number'){if(!Number.isSafeInteger(a))return null;bi=a===0?0n:BigInt(a);}
   else if(typeof a==='string'){if(!/^-?(?:0|[1-9][0-9]*)$/.test(a)||a.length>39)return null;bi=BigInt(a);}
   else return null;
   const out=bi.toString(b);return utf8(out)<=__IFC_LIMIT_text_bytes__?out:null;
 }
 if(op==='code_point_at'){
   if(typeof a!=='string'||typeof b!=='number'||!Number.isSafeInteger(b)||b<0)return null;
   let i=0;for(const ch of a){if(i===b)return ch.codePointAt(0);i++;}
   return null;
 }
 if(op==='from_code_point'){
   if(typeof a!=='number'||!Number.isSafeInteger(a)||a<0||a>0x10ffff||(a>=0xd800&&a<=0xdfff))return null;
   return String.fromCodePoint(a);
 }
 fail('TYPE_DENIED');
}
function convTyped(v,t,depth=0,budget={n:0}){
 if(depth>__IFC_LIMIT_value_depth__||++budget.n>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');
 if(t==='document'||t==='document_value'||t==='doc_text'||t.elementref||t.form||t.submission||t.issue||t.flags||t.outcome||t.snapshot||t.queryentry)fail('TYPE_DENIED');
 if(!t.option&&(contentBranded(v)||referenceBrands.has(v)))fail('TYPE_DENIED');
 if(!t.option&&typeof v==='string'){if(!v.isWellFormed()||(budget.bytes=(budget.bytes||0)+utf8(v))>__IFC_LIMIT_value_bytes__)fail('VALUE_REJECTED');}
 if(t.record&&Object.hasOwn(program.scalars,t.record)){const out=scalarParse(t.record,v);if(out===null)fail('VALUE_REJECTED');return out;}
 if(t==='text'){if(typeof v!=='string'||utf8(v)>__IFC_LIMIT_text_bytes__)fail('VALUE_REJECTED');return v;}
 if(t==='number'){if(typeof v!=='number'||!Number.isFinite(v))fail('VALUE_REJECTED');return v;}
 if(t==='bool'){if(typeof v!=='boolean')fail('VALUE_REJECTED');return v;}
 if(t==='null'){if(v!==null)fail('VALUE_REJECTED');return null;}
 if(t.option)return v===null?null:convTyped(v,t.option,depth+1,budget);
 if(t.patch){const fields=program.records[t.patch.record];if(!fields||!v||typeof v!=='object'||Array.isArray(v))fail('VALUE_REJECTED');const out={};for(const k of Object.keys(v)){if(!Object.hasOwn(fields,k))fail('VALUE_REJECTED');Object.defineProperty(out,k,{value:convTyped(own(v,k),fields[k],depth+1,budget),enumerable:true});}return harden(out);}
 if(t.list){if(!Array.isArray(v)||v.length>__IFC_LIMIT_list_items__)fail('VALUE_REJECTED');const out=[];for(let i=0;i<v.length;i++)out.push(convTyped(own(v,String(i)),t.list,depth+1,budget));return harden(out);}
 if(t.record&&Object.hasOwn(program.unions,t.record)){if(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length!==2)fail('VALUE_REJECTED');const tag=own(v,'tag'),variants=program.unions[t.record];if(typeof tag!=='string'||!Object.hasOwn(variants,tag))fail('VALUE_REJECTED');return harden({tag,value:convTyped(own(v,'value'),variants[tag],depth+1,budget)});}
 if(t.record){const fields=program.records[t.record];if(!fields||!v||Array.isArray(v)||typeof v!=='object'||Object.keys(v).length!==Object.keys(fields).length)fail('VALUE_REJECTED');const out={};for(const [k,type]of Object.entries(fields))Object.defineProperty(out,k,{value:convTyped(own(v,k),type,depth+1,budget),enumerable:true});return harden(out);}
 fail('TYPE_DENIED');
}
function convWireDecode(v,t,depth=0,budget={n:0}){
 if(depth>__IFC_LIMIT_value_depth__||++budget.n>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');
 if(t.option)return v===null?null:convWireDecode(v,t.option,depth+1,budget);
 if(t.list){if(!Array.isArray(v)||v.length>__IFC_LIMIT_list_items__)fail('PROTOCOL_ERROR');return v.map(x=>convWireDecode(x,t.list,depth+1,budget));}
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
function decodeJson(raw,t){try{return convTyped(convWireDecode(wireParse(raw),t),t);}catch{return null;}}
function encodeJson(v,t,alias){try{const raw=convWireEncode(v,t);return scalarParse(alias,raw);}catch{return null;}}
"#;
