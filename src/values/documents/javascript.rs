//! Pure emitted document codec. This target has no DOM, IO or ambient authority.
//! Callers supply the same closed link admission policy as the Rust model.
pub const SOURCE: &str = r#"
// Private normalized backing, shared by admission, comparison and export. The
// weak key does not extend a snapshot's lifetime and is not author-accessible.
const normalizedDocumentWires=new WeakMap();
function normalizedDocumentWire(document){const wire=normalizedDocumentWires.get(document);if(!wire)throw Error('invalid_input');return wire;}
function createDocumentCodec(policy,beforeBacking=null){
 const fail=code=>{throw Error(code);},valid=ok=>{if(!ok)fail('invalid_input');},limit=ok=>{if(!ok)fail('limit_exceeded');};
 const utf8=s=>new TextEncoder().encode(s).length;
 const scalarCompare=(a,b)=>{const x=Array.from(a),y=Array.from(b);for(let i=0;i<Math.min(x.length,y.length);i++){const d=x[i].codePointAt(0)-y[i].codePointAt(0);if(d)return d;}return x.length-y.length;};
 const canonical=v=>v===null?'null':Array.isArray(v)?'['+v.map(canonical).join(',')+']':typeof v==='object'?'{'+Object.keys(v).sort(scalarCompare).map(k=>JSON.stringify(k)+':'+canonical(v[k])).join(',')+'}':JSON.stringify(v);
 const canonicalSize=v=>v===null?4:Array.isArray(v)?2+Math.max(0,v.length-1)+v.reduce((n,x)=>n+canonicalSize(x),0):typeof v==='object'?2+Math.max(0,Object.keys(v).length-1)+Object.keys(v).reduce((n,k)=>n+utf8(JSON.stringify(k))+1+canonicalSize(v[k]),0):utf8(JSON.stringify(v));
 const fields=(v,names)=>valid(v!==null&&typeof v==='object'&&!Array.isArray(v)&&Object.keys(v).length===names.length&&names.every(k=>Object.hasOwn(v,k)));
 const text=(v,max,nonempty=false)=>{valid(typeof v==='string'&&v.isWellFormed()&&(!nonempty||v.length>0));limit(utf8(v)<=max);return v;};
 class Numeric {constructor(raw){this.raw=raw;}}
 function integer(v,max){
  valid(typeof v==='string');const raw=v;valid(!raw.startsWith('-'));
  const [mantissa,exp='0']=raw.split(/[eE]/),[whole,fraction='']=mantissa.split('.');
  let digits=(whole+fraction).replace(/^0+/,'');valid(digits.length>0);
  const significantExponent=exp.replace(/^[+-]?0*/,'');valid(significantExponent.length<=19);
  const exponent=BigInt((exp.startsWith('-')?'-':'')+(significantExponent||'0'));valid(exponent>=-9223372036854775808n&&exponent<=9223372036854775807n);
  const scale=exponent-BigInt(fraction.length);valid(scale>=-9223372036854775808n);
  if(scale<0){valid(-scale<BigInt(digits.length));const at=digits.length-Number(-scale);valid(/^0+$/.test(digits.slice(at)));digits=digits.slice(0,at);}
  else {valid(BigInt(digits.length)+scale<=BigInt(String(max).length));digits+='0'.repeat(Number(scale));}
  const n=Number(digits);valid(n>=1&&n<=max);return n;
 }
 function read(raw){
  text(raw,__IFC_LIMIT_document_wire_bytes__);let at=0,count=0;
  const ws=()=>{while(at<raw.length&&/[ \t\r\n]/.test(raw[at]))at++;};
  function string(){const start=at++;while(at<raw.length){const c=raw[at++];if(c==='"'){let s;try{s=JSON.parse(raw.slice(start,at));}catch{fail('invalid_input');}valid(s.isWellFormed());return s;}if(c==='\\')at++;}fail('invalid_input');}
  function value(depth){
   limit(depth<=__IFC_LIMIT_value_depth__&&++count<=__IFC_LIMIT_document_parse_nodes__);ws();const c=raw[at];
   if(c==='"')return string();
   if(c==='['){at++;const out=[];ws();if(raw[at]===']'){at++;return out;}while(true){limit(out.length<__IFC_LIMIT_document_nodes__);out.push(value(depth+1));ws();if(raw[at]===']'){at++;return out;}valid(raw[at++ ]===',');}}
   if(c==='{'){at++;const out=Object.create(null);ws();if(raw[at]==='}'){at++;return out;}while(true){ws();valid(raw[at]==='"');const key=string();ws();valid(raw[at++ ]===':');const v=value(depth+1);valid(!Object.hasOwn(out,key));out[key]=v;ws();if(raw[at]==='}'){at++;return out;}valid(raw[at++ ]===',');}}
   for(const [token,v]of [['null',null],['true',true],['false',false]])if(raw.startsWith(token,at)){at+=token.length;return v;}
   const start=at;while(at<raw.length&&/[-+0-9.eE]/.test(raw[at]))at++;const token=raw.slice(start,at);valid(/^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?$/.test(token));return new Numeric(token);
  }
  const out=value(0);ws();valid(at===raw.length);return out;
 }
 const block=new Set(['paragraph','heading','blockquote','bullet_list','ordered_list','task_list','code_block','horizontal_rule','table']);
 const containers=new Set(['document','paragraph','blockquote','bullet_list','task_list','list_item','table','table_row','heading','ordered_list','task_item','table_cell']);
 const markOrder=['strong','emphasis','strike','code','link'];
 const childAllowed=(parent,child)=>['document','blockquote','list_item','task_item'].includes(parent)?block.has(child):['paragraph','heading'].includes(parent)?['text','hard_break','image','reference'].includes(child):['bullet_list','ordered_list'].includes(parent)?child==='list_item':parent==='task_list'?child==='task_item':parent==='table'?child==='table_row':parent==='table_row'?child==='table_cell':parent==='table_cell'?child==='paragraph':false;
 const markUnits=marks=>marks.filter(m=>m.tag==='link').reduce((sum,m)=>{const t=m.value;return sum+(t.tag==='External'?t.value.href.length:t.value.name.length+t.value.parameters.reduce((n,p)=>n+p.name.length+p.value.length,0));},0);
 function decode(raw){
  return decodeParsed(read(raw),v=>v instanceof Numeric?v.raw:undefined,utf8(raw));
 }
 // Trusted parser seam: the caller has already checked duplicate keys, JSON
 // syntax and traversal bounds, and supplies private numeric lexemes. Do not
 // stringify and parse the provider's document subtree a second time.
 function decodeParsed(wire,numberLexeme,inputBytes){
  limit(Number.isSafeInteger(inputBytes)&&inputBytes>=0&&inputBytes<=__IFC_LIMIT_document_wire_bytes__);
  fields(wire,['version','root','nodes']);integer(numberLexeme(wire.version),1);const root=text(wire.root,__IFC_LIMIT_document_node_id_bytes__,true),input=wire.nodes;
  valid(Array.isArray(input)&&input.length>0);limit(input.length<=__IFC_LIMIT_document_nodes__);
  let bytes=0,units=0,media=0,tables=0;
  const payloadText=(v,max,nonempty=false)=>{const s=text(v,max,nonempty);bytes+=utf8(s);units+=s.length;limit(bytes<=__IFC_LIMIT_document_text_bytes__);return s;};
  function link(t){
   fields(t,['tag','value']);const p=t.value;
   if(t.tag==='Route'){
    fields(p,['name','parameters']);payloadText(p.name,__IFC_LIMIT_document_key_bytes__,true);valid(Array.isArray(p.parameters));const params=new Map();
    for(const pair of p.parameters){fields(pair,['name','value']);payloadText(pair.name,__IFC_LIMIT_document_key_bytes__,true);payloadText(pair.value,__IFC_LIMIT_document_link_bytes__);valid(!params.has(pair.name));params.set(pair.name,pair.value);}
    p.parameters.sort((a,b)=>scalarCompare(a.name,b.name));if(!policy.allowsRoute(p.name,new Map(p.parameters.map(p=>[p.name,p.value]))))fail('link_rejected');
   }else if(t.tag==='External'){fields(p,['href']);payloadText(p.href,__IFC_LIMIT_document_link_bytes__,true);if(!policy.allowsExternal(p.href))fail('link_rejected');}
   else fail('invalid_input');
  }
  const nodes=new Map();
  for(const n of input){
   fields(n,['id','content']);text(n.id,__IFC_LIMIT_document_node_id_bytes__,true);fields(n.content,['tag','value']);const kind=text(n.content.tag,32,true),p=n.content.value;
   if(containers.has(kind)){
    const extra={heading:'level',ordered_list:'start',task_item:'checked',table_cell:'header'}[kind];fields(p,extra?['children',extra]:['children']);
    if(kind==='heading')p.level=integer(numberLexeme(p.level),6);if(kind==='ordered_list')p.start=integer(numberLexeme(p.start),__IFC_LIMIT_document_ordered_start__);
    if(kind==='task_item')valid(typeof p.checked==='boolean');if(kind==='table_cell')valid(typeof p.header==='boolean');
    valid(Array.isArray(p.children));for(const c of p.children)text(c,__IFC_LIMIT_document_node_id_bytes__,true);
    valid(p.children.length>0||['document','paragraph','heading','blockquote'].includes(kind));
    if(kind==='table')limit(++tables<=__IFC_LIMIT_document_tables__&&p.children.length<=__IFC_LIMIT_document_rows__);if(kind==='table_row')limit(p.children.length<=__IFC_LIMIT_document_columns__);
   }else if(kind==='code_block'){fields(p,['text','language']);payloadText(p.text,__IFC_LIMIT_document_text_bytes__);if(p.language!==null)payloadText(p.language,__IFC_LIMIT_document_language_bytes__);}
   else if(kind==='text'){
    fields(p,['text','marks']);payloadText(p.text,__IFC_LIMIT_document_text_bytes__);valid(Array.isArray(p.marks));limit(p.marks.length<=5);const seen=new Set();
    for(const m of p.marks){fields(m,['tag','value']);const tag=text(m.tag,16,true);valid(markOrder.includes(tag)&&!seen.has(tag));seen.add(tag);if(tag==='link')link(m.value);else valid(m.value===null);}
    p.marks.sort((a,b)=>markOrder.indexOf(a.tag)-markOrder.indexOf(b.tag));
   }else if(kind==='image'){fields(p,['resource_key','alt','caption']);payloadText(p.resource_key,__IFC_LIMIT_document_key_bytes__);payloadText(p.alt,__IFC_LIMIT_document_text_bytes__);if(p.caption!==null)payloadText(p.caption,__IFC_LIMIT_document_text_bytes__);media++;}
   else if(kind==='reference'){fields(p,['reference_key','label']);payloadText(p.reference_key,__IFC_LIMIT_document_key_bytes__);payloadText(p.label,__IFC_LIMIT_document_label_bytes__);media++;}
   else if(kind==='hard_break'||kind==='horizontal_rule')valid(p===null);
   else fail('invalid_input');
   limit(media<=__IFC_LIMIT_document_media__);valid(!nodes.has(n.id));nodes.set(n.id,n.content);
  }
  valid(nodes.has(root)&&nodes.get(root).tag==='document');const parents=new Set();
  for(const n of nodes.values()){
   const children=n.value?.children||[];
   for(const id of children){valid(nodes.has(id)&&childAllowed(n.tag,nodes.get(id).tag));valid(id!==root&&!parents.has(id));parents.add(id);}
   if(n.tag==='table'){const width=nodes.get(children[0]).value.children.length;valid(children.every(id=>nodes.get(id).value.children.length===width));}
  }
  const order=[],stack=[[root,1]];
  while(stack.length){const [id,depth]=stack.pop();limit(depth<=__IFC_LIMIT_document_depth__);order.push(id);const children=nodes.get(id).value?.children||[];for(let i=children.length-1;i>=0;i--)stack.push([children[i],depth+1]);}
  valid(order.length===nodes.size);const removed=new Set();
  for(const id of order){const n=nodes.get(id);if(!n.value?.children)continue;const children=[];
   for(const c of n.value.children){const current=nodes.get(c),previous=nodes.get(children.at(-1));
    if(previous?.tag==='text'&&current.tag==='text'&&canonical(previous.value.marks)===canonical(current.value.marks)){previous.value.text+=current.value.text;units-=markUnits(current.value.marks);removed.add(c);}
    else children.push(c);
   }n.value.children=children;
  }
  if(nodes.get(root).value.children.length===0){let i=0;while(nodes.has('_n'+i))i++;const id='_n'+i;nodes.set(id,{tag:'paragraph',value:{children:[]}});nodes.get(root).value.children=[id];order.push(id);}
  const normalized=order.filter(id=>!removed.has(id)).map(id=>({id,content:nodes.get(id)}));limit(normalized.length<=__IFC_LIMIT_document_nodes__);
  const normalizedWire={version:1,root,nodes:normalized},encodedBytes=canonicalSize(normalizedWire);limit(encodedBytes<=__IFC_LIMIT_document_wire_bytes__);
  const accountingBytes=Math.max(encodedBytes,4*units+256*normalized.length+64*(normalized.length-1));
  // The caller reserves the exact retained charge before canonical backing is
  // created. Bounded parser/normalizer scratch has no actor-visible identity.
  beforeBacking?.(accountingBytes);
  const result=canonical(normalizedWire);
  const value=Object.freeze({canonical:result,node_count:normalized.length,accounting_bytes:accountingBytes});
  const pending=[normalizedWire];while(pending.length){const v=pending.pop();if(v&&typeof v==='object'){Object.freeze(v);for(const child of Object.values(v))if(child&&typeof child==='object')pending.push(child);}}
  normalizedDocumentWires.set(value,normalizedWire);return value;
 }
 function checkLinks(wire){for(const node of wire.nodes){if(node.content.tag!=='text')continue;for(const mark of node.content.value.marks){if(mark.tag!=='link')continue;const target=mark.value,p=target.value;
  if(target.tag==='External'){if(!policy.allowsExternal(p.href))fail('link_rejected');}
  else {const parameters=new Map(p.parameters.map(p=>[p.name,p.value]));if(!policy.allowsRoute(p.name,parameters))fail('link_rejected');const href=policy.routeHref?.(p.name,parameters),back=typeof href==='string'?policy.routeTarget?.(href):null;
   if(typeof href!=='string'||href===''||utf8(href)>__IFC_LIMIT_document_link_bytes__||!back||back.name!==p.name||back.parameters.size!==parameters.size||[...parameters].some(([k,v])=>back.parameters.get(k)!==v))fail('invalid_input');}
 }} }
 return Object.freeze({decode,decodeParsed,canonical,checkLinks,routeHref:(name,parameters)=>policy.routeHref?.(name,parameters)??null});
}
"#;
