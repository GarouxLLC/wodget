//! Emitted importer for the versioned Markdown/plain subset.
pub const SOURCE: &str = r##"
// Membership only: this does not retain snapshots or their payloads. Only full
// subset admission mints a brand; a structural decode or lookalike cannot.
const admittedDocuments=new WeakSet();
function createDocumentProcessor(policy,beforeBacking=null){
 const codec=createDocumentCodec(policy,beforeBacking),comparisonCodec=createDocumentCodec(policy),fail=code=>{throw Error(code);},utf8=s=>new TextEncoder().encode(s).length;
 const whitespace=c=>(c>=9&&c<=13)||[32,133,160,5760,8232,8233,8239,8287,12288].includes(c)||(c>=8192&&c<=8202);
 const trimStart=s=>{let at=0;while(at<s.length&&whitespace(s.charCodeAt(at)))at++;return s.slice(at);};
 const trimEnd=s=>{let end=s.length;while(end>0&&whitespace(s.charCodeAt(end-1)))end--;return s.slice(0,end);};const trim=s=>trimEnd(trimStart(s));
 const trailingBackslashes=s=>{let at=s.length;while(at>0&&s[at-1]==='\\')at--;return s.length-at;};
 const punctuation=c=>!!c&&c.length===1&&/[!"#$%&'()*+,\-./:;<=>?@[\\\]^_`{|}~]/.test(c);
 function entity(s){if(!s.startsWith('&#'))return null;const end=s.slice(2,12).indexOf(';');if(end<0)return null;const digits=s.slice(2,end+2),hex=/^[xX]/.test(digits),number=hex?digits.slice(1):digits;if(!(hex?/^[0-9a-fA-F]+$/:/^[0-9]+$/).test(number))return null;const n=parseInt(number,hex?16:10);return n<=0x10ffff&&!(n>=0xd800&&n<=0xdfff)?[String.fromCodePoint(n),end+3]:null;}
 function unescape(s){let out='',at=0;while(at<s.length){const c=String.fromCodePoint(s.codePointAt(at)),decoded=entity(s.slice(at));if(c==='\\'&&punctuation(s[at+1])){out+=s[at+1];at+=2;}else if(decoded){out+=decoded[0];at+=decoded[1];}else{out+=c;at+=c.length;}}return out;}
 function positions(s,line,column){const out=[];for(const c of s){for(let i=0;i<c.length;i++)out.push([line,column]);column++;}return out;}
 function htmlEnd(s,start){
  for(const [opening,closing]of [['<!--','-->'],['<![CDATA[',']]>'],['<?','?>']])if(s.startsWith(opening,start)){const end=s.indexOf(closing,start+opening.length);return end<0?s.length:end+closing.length;}
  let quote=null;for(let at=start+1;at<s.length;at++){const c=s[at];if(c===quote)quote=null;else if(quote===null){if(c==='"'||c==="'")quote=c;else if(c==='>')return at+1;}}return s.length;
 }
 function search(s){
  const tokens=new Map(),ticks=new Map();let at=0;
  const add=(map,key,at)=>{if(!map.has(key))map.set(key,[]);map.get(key).push(at);};
  while(at<s.length){const c=String.fromCodePoint(s.codePointAt(at));
   if(c==='\\'){at++;if(punctuation(s[at]))at++;continue;}
   if(c==='`'){let end=at;while(s[end]==='`')end++;add(ticks,end-at,at);at=end;continue;}
   for(const token of [']]','|','](',')','**','__','~~','*','_','[','>']){if((token==='*'||token==='_')&&(s[at-1]===token||s[at+1]===token))continue;if(s.startsWith(token,at))add(tokens,token,at);}
   at+=c.length;
  }
  const next=(map,key,start)=>{const a=map.get(key)||[];let low=0,high=a.length;while(low<high){const mid=(low+high)>>>1;if(a[mid]<start)low=mid+1;else high=mid;}return a[low];};
  const opaque=[];at=0;let labels=0;
  while(at<s.length){const c=String.fromCodePoint(s.codePointAt(at));
   if(c==='\\'&&punctuation(s[at+1])){at+=2;continue;}
   if(c==='[')labels++;else if(c===']'&&labels>0){labels--;if(s.startsWith('](',at)){const end=next(tokens,')',at+2);if(end!==undefined){opaque.push([at+2,end+1]);at=end+1;continue;}}}
   if(c==='`'){let size=0;while(s[at+size]==='`')size++;const end=next(ticks,size,at+size);if(end!==undefined){opaque.push([at,end+size]);at=end+size;}else at+=size;continue;}
   if(c==='<'&&/^[A-Za-z/!?]/.test(s.slice(at+1))){const stop=htmlEnd(s,at);opaque.push([at,stop]);at=stop;continue;}
   at+=c.length;
  }
  for(const token of ['**','__','~~','*','_','[','](']){let range=0;tokens.set(token,(tokens.get(token)||[]).filter(p=>{while(range<opaque.length&&opaque[range][1]<=p)range++;return range===opaque.length||p<opaque[range][0];}));}
  return {next:(token,start)=>next(tokens,token,start),tick:(size,start)=>next(ticks,size,start)};
 }
 function cells(s,line=1,column=1){
  const source=positions(s,line,column),start=s.length-trimStart(s).length,end=trimEnd(s).length;
  if(start>=end)return [{text:'',locations:[]}];let at=start+(s[start]==='|'?1:0),value='',locations=[],out=[];
  const push=()=>{const start=value.length-trimStart(value).length,end=trimEnd(value).length;out.push(start>=end?{text:'',locations:[]}:{text:value.slice(start,end),locations:locations.slice(start,end)});value='';locations=[];};
  while(at<end){const c=String.fromCodePoint(s.codePointAt(at));
   if(c==='\\'&&s[at+1]==='|'){value+='|';locations.push(source[at+1]);at+=2;}
   else if(c==='|'){push();at++;if(at===end)return out;}
   else {value+=c;for(let i=0;i<c.length;i++)locations.push(source[at+i]);at+=c.length;if(c==='\\'&&s[at]==='\\'){value+='\\';locations.push(source[at++]);}}
  }push();return out;
 }
 function heading(s){let n=0;while(s[n]==='#')n++;if(n<1||n>6||(s.length!==n&&s[n]!==' '))return null;const offset=n+(s.length>n?1:0);return {level:n,body:s.slice(offset),offset};}
 function fenceStart(s){const c=s[0];if(c!=='`'&&c!=='~')return null;let n=0;while(s[n]===c)n++;if(n<3)return null;const language=trim(s.slice(n));if(utf8(language)>__IFC_LIMIT_document_language_bytes__||language.includes('`'))return null;return {fence:s.slice(0,n),language:language||null};}
 function fenceEnd(s,fence){let n=0;while(s[n]===fence[0])n++;return n>=fence.length&&trim(s.slice(n))==='';}
 function marker(s){
  if(s.length>=2&&'-*+'.includes(s[0])&&s[1]===' '){if(['[ ] ','[x] ','[X] '].some(p=>s.startsWith(p,2)))return {kind:'task_list',offset:6,start:1,checked:s[3]!==' '};return {kind:'bullet_list',offset:2,start:1};}
  const match=/^([0-9]{1,7})\. /.exec(s);if(!match)return null;const start=Number(match[1]);return start>=1&&start<=__IFC_LIMIT_document_ordered_start__?{kind:'ordered_list',offset:match[0].length,start}:null;
 }
 const rule=s=>['---','***','___'].includes(trim(s));
 const unsupported=s=>s.startsWith('    ')||s.startsWith('\t')||s.startsWith('[^')||s.startsWith(': ')||/^=+$/.test(s)||((s.startsWith('```')||s.startsWith('~~~'))&&!fenceStart(s));
 const blockStart=s=>heading(s)||fenceStart(s)||s.startsWith('>')||marker(s)||rule(s)||unsupported(s);
 const tableDelimiter=s=>s.includes('|')&&cells(s).every(c=>{let start=0,end=c.text.length;while(start<end&&c.text[start]===':')start++;while(end>start&&c.text[end-1]===':')end--;const v=c.text.slice(start,end);return v.length>=3&&/^-+$/.test(v);});
 function parseWire(source,format,options={references:false},readerCodec=codec){
  if(typeof source!=='string'||!source.isWellFormed()||!['plain','markdown'].includes(format))fail('invalid_input');if(utf8(source)>__IFC_LIMIT_document_source_bytes__)fail('limit_exceeded');
  const normalized=source.replace(/\r\n?/g,'\n');
  const lines=normalized.split('\n').map((text,i)=>({text,line:i+1,column:1})),nodes=[],warnings=[];let warningCount=0,textBytes=0;
  const codes=['unsupported_syntax','raw_html','link_rejected','image_rejected','reference_invalid','table_irregular','depth_flattened'];
  const compare=(a,b)=>a.line-b.line||a.column-b.column||codes.indexOf(a.code)-codes.indexOf(b.code);
  const warn=(code,line,column)=>{warningCount++;const w={code,line,column};let at=0;while(at<warnings.length&&compare(warnings[at],w)<=0)at++;if(at<__IFC_LIMIT_document_warnings__){warnings.splice(at,0,w);if(warnings.length>__IFC_LIMIT_document_warnings__)warnings.pop();}};
  const add=(tag,value)=>{if(nodes.length>=__IFC_LIMIT_document_nodes__)fail('limit_exceeded');const id='n'+nodes.length;nodes.push({id,content:{tag,value}});return id;};
  const text=(value,marks=[])=>{textBytes+=utf8(value);if(textBytes>__IFC_LIMIT_document_text_bytes__)fail('limit_exceeded');return add('text',{text:value,marks});};
  const link=href=>{const route=policy.routeTarget?.(href);if(route){if(!policy.allowsRoute(route.name,route.parameters))return null;return {tag:'Route',value:{name:route.name,parameters:Array.from(route.parameters,([name,value])=>({name,value}))}};}return policy.allowsExternal(href)?{tag:'External',value:{href}}:null;};
  const literalParagraph=line=>add('paragraph',{children:line.text===''?[]:[text(line.text)]});
  function inline(s,locations,marks=[],table=false){
   const out=[],index=search(s);let literal='',at=0;
   const flush=()=>{if(literal!==''){out.push(text(literal,marks));literal='';}};
   while(at<s.length){const tail=s.slice(at),ch=String.fromCodePoint(s.codePointAt(at));
    const decoded=entity(tail);if(decoded){literal+=decoded[0];at+=decoded[1];continue;}
    if(ch==='\\'&&punctuation(tail[1])){literal+=tail[1];at+=2;continue;}
    if(ch==='\n'){flush();out.push(add('hard_break',null));at++;continue;}
    const [line,column]=locations[at];
    if(options.references&&tail.startsWith('[[ref:')){
     const end=index.next(']]',at+6),split=index.next('|',at+6);
     if(end!==undefined&&split!==undefined&&split<end){const key=unescape(s.slice(at+6,split)),label=unescape(s.slice(split+1,end));if(utf8(key)<=__IFC_LIMIT_document_key_bytes__&&utf8(label)<=__IFC_LIMIT_document_label_bytes__){flush();out.push(add('reference',{reference_key:key,label}));at=end+2;continue;}}
     warn('reference_invalid',line,column);const stop=end===undefined?s.length:end+2;literal+=s.slice(at,stop);at=stop;continue;
    }
    const image=tail.startsWith('![');
    if(image||ch==='['){const labelStart=at+(image?2:1),close=index.next('](',labelStart),end=close===undefined?undefined:index.next(')',close+2),nested=index.next('[',labelStart);
     if(end!==undefined&&(nested===undefined||nested>=close)){
      const label=unescape(s.slice(labelStart,close)),destination=unescape(s.slice(close+2,end));flush();
      if(image){if(utf8(destination)<=__IFC_LIMIT_document_key_bytes__)out.push(add('image',{resource_key:destination,alt:label,caption:null}));else{warn('image_rejected',line,column);if(label!=='')out.push(text(label,marks));}}
      else {const target=marks.some(m=>m.tag==='link')?null:link(destination);if(target){out.push(...inline(s.slice(labelStart,close),locations.slice(labelStart,close),[...marks,{tag:'link',value:target}],table));}else{warn('link_rejected',line,column);if(label!=='')out.push(text(label,marks));}}
      at=end+1;continue;
     }
    }
    if(ch==='`'){
     let size=0;while(tail[size]==='`')size++;const end=index.tick(size,at+size);
     if(end!==undefined){flush();const nested=marks.some(m=>m.tag==='code')?marks:[...marks,{tag:'code',value:null}];let body=s.slice(at+size,end).replace(/\n/g,' ');if(body.length>=2&&body.startsWith(' ')&&body.endsWith(' ')&&Array.from(body).some(c=>c!==' '))body=body.slice(1,-1);if(table)body=body.replace(/\\\\/g,'\\');out.push(text(body,nested));at=end+size;continue;}
     literal+=tail.slice(0,size);at+=size;continue;
    }
    const delimiter=[['**','strong'],['__','strong'],['~~','strike'],['*','emphasis'],['_','emphasis']].find(([d])=>tail.startsWith(d));
    if(delimiter){const [d,tag]=delimiter,end=index.next(d,at+d.length);
     if(end!==undefined&&end>at+d.length){if(marks.length>=5)warn('depth_flattened',line,column);else if(!marks.some(m=>m.tag===tag)){flush();out.push(...inline(s.slice(at+d.length,end),locations.slice(at+d.length,end),[...marks,{tag,value:null}],table));at=end+d.length;continue;}}
    }
    if(ch==='<'&&/^[A-Za-z/!?]/.test(tail.slice(1))){warn('raw_html',line,column);const stop=htmlEnd(s,at);literal+=s.slice(at,stop);at=stop;continue;}
    literal+=ch;at+=ch.length;
   }flush();return out;
  }
  function blocks(lines,depth){
   const out=[];let at=0;
   while(at<lines.length){const line=lines[at],s=line.text;
    if(trim(s)===''){at++;continue;}
    const fence=fenceStart(s);if(fence){let end=at+1;while(end<lines.length&&!fenceEnd(lines[end].text,fence.fence))end++;out.push(add('code_block',{text:lines.slice(at+1,end).map(l=>l.text).join('\n'),language:fence.language}));at=end<lines.length?end+1:end;continue;}
    const h=heading(s);if(h){out.push(add('heading',{level:h.level,children:inline(h.body,positions(h.body,line.line,line.column+h.offset))}));at++;continue;}
    if(rule(s)){out.push(add('horizontal_rule',null));at++;continue;}
    if(s.startsWith('>')){
     if(depth>=__IFC_LIMIT_document_quote_depth__){warn('depth_flattened',line.line,line.column);out.push(literalParagraph(line));at++;continue;}
     const inner=[];while(at<lines.length&&lines[at].text.startsWith('>')){const l=lines[at++],offset=l.text.startsWith('> ')?2:1;inner.push({...l,text:l.text.slice(offset),column:l.column+offset});}
     out.push(add('blockquote',{children:blocks(inner,depth+1)}));continue;
    }
    const first=marker(s);if(first){
     if(depth>__IFC_LIMIT_document_list_depth__){warn('depth_flattened',line.line,line.column);out.push(literalParagraph(line));at++;continue;}
     const items=[];while(at<lines.length){const m=marker(lines[at].text);if(!m||m.kind!==first.kind)break;const l=lines[at++],inner=[{...l,text:l.text.slice(m.offset),column:l.column+m.offset}];
      while(at<lines.length&&lines[at].text.startsWith('  ')){const l=lines[at++];inner.push({...l,text:l.text.slice(2),column:l.column+2});}
      const children=blocks(inner,depth+2);if(children.length===0)children.push(add('paragraph',{children:[]}));
      items.push(add(m.checked===undefined?'list_item':'task_item',m.checked===undefined?{children}:{children,checked:m.checked}));
     }out.push(add(first.kind,first.kind==='ordered_list'?{children:items,start:first.start}:{children:items}));continue;
    }
    if(at+1<lines.length&&s.includes('|')&&tableDelimiter(lines[at+1].text)){
     let end=at+2;while(end<lines.length&&lines[end].text.includes('|')&&trim(lines[end].text)!=='')end++;
     const header=cells(s),data=[header,...lines.slice(at+2,end).map(l=>cells(l.text))];
     if(depth>__IFC_LIMIT_document_table_depth__||header.length>__IFC_LIMIT_document_columns__||data.length>__IFC_LIMIT_document_rows__||data.some(r=>r.length!==header.length)||cells(lines[at+1].text).length!==header.length){
      warn(depth>__IFC_LIMIT_document_table_depth__?'depth_flattened':'table_irregular',line.line,line.column);for(const l of lines.slice(at,end))out.push(literalParagraph(l));
     }else{const rows=[];for(let r=0;r<data.length;r++){const l=lines[r===0?at:at+r+1],children=[];for(const cell of cells(l.text,l.line,l.column)){const p=add('paragraph',{children:inline(cell.text,cell.locations,[],true)});children.push(add('table_cell',{header:r===0,children:[p]}));}rows.push(add('table_row',{children}));}out.push(add('table',{children:rows}));}
     at=end;continue;
    }
    if(unsupported(s)){warn('unsupported_syntax',line.line,line.column);out.push(add('paragraph',{children:[text(s)]}));at++;continue;}
    let paragraph=s,locations=positions(s,line.line,line.column),end=at+1;
    while(end<lines.length&&trim(lines[end].text)!==''&&!blockStart(lines[end].text)&&!(end+1<lines.length&&lines[end].text.includes('|')&&tableDelimiter(lines[end+1].text))){
     if(paragraph.endsWith('  ')){paragraph=paragraph.slice(0,-2);locations.length=paragraph.length;paragraph+='\n';}
     else if(trailingBackslashes(paragraph)%2===1){paragraph=paragraph.slice(0,-1);locations.length=paragraph.length;paragraph+='\n';}
     else paragraph+=' ';
     locations.push([lines[end-1].line,lines[end-1].column+Array.from(lines[end-1].text).length]);paragraph+=lines[end].text;
     for(const p of positions(lines[end].text,lines[end].line,lines[end].column))locations.push(p);end++;
    }
    const children=inline(paragraph,locations);if(children.length)out.push(add('paragraph',{children}));at=end;
   }return out;
  }
  const children=format==='plain'?lines.filter(l=>l.text!=='').map(l=>add('paragraph',{children:[text(l.text)]})):blocks(lines,1);
  const root=add('document',{children}),document=readerCodec.decode(codec.canonical({version:1,root,nodes}));
  return {document,warnings,omitted_warnings:warningCount-warnings.length};
 }
 function admit(document){const text=renderDocument(codec,document,'markdown',{references:true}),restored=parseWire(text,'markdown',{references:true},comparisonCodec);if(documentSemantic(codec,document)!==documentSemantic(codec,restored.document))fail('invalid_input');admittedDocuments.add(document);return document;}
 function parse(source,format,options={references:false}){const result=parseWire(source,format,options);return {...result,document:admit(result.document)};}
 return Object.freeze({...codec,decode:raw=>admit(codec.decode(raw)),decodeParsed:(wire,numeric,bytes)=>admit(codec.decodeParsed(wire,numeric,bytes)),parse,export:(document,format,options={references:false})=>{if(!admittedDocuments.has(document))fail('invalid_input');return renderDocument(codec,document,format,options);}});
}
"##;
