//! Pure Markdown/plain renderer, used by subset admission and public export.
pub const SOURCE: &str = r##"
function exportDocument(processor,raw,format,options={references:false}){
 return processor.export(processor.decode(raw),format,options);
}
function documentSemantic(codec,value){const wire=typeof value==='string'?JSON.parse(value):normalizedDocumentWire(value),nodes=new Map(wire.nodes.map(n=>[n.id,n.content]));function tree(id){const n=nodes.get(id),p=n.value?.children?{...n.value,children:n.value.children.map(tree)}:n.value;return {tag:n.tag,value:p};}return codec.canonical(tree(wire.root));}
function renderDocument(processor,document,format,options={references:false}){
 const fail=code=>{throw Error(code);},utf8=s=>new TextEncoder().encode(s).length;
 if(!['plain','markdown'].includes(format))fail('invalid_input');
 const wire=normalizedDocumentWire(document),nodes=new Map(wire.nodes.map(n=>[n.id,n.content])),plain=format==='plain';
 processor.checkLinks(wire);
 const bounded=s=>{if(utf8(s)>__IFC_LIMIT_document_source_bytes__)fail('limit_exceeded');return s;};
 const buffer=()=>{const parts=[];let bytes=0;return {push(s){bytes+=utf8(s);if(bytes>__IFC_LIMIT_document_source_bytes__)fail('limit_exceeded');parts.push(s);},finish(){return parts.join('');}};};
 const escape=s=>{let out='',at=0;for(const c of s){if(c==='\n'||c==='\r'||((at===0||at+c.length===s.length)&&/[\u0009-\u000d \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]/.test(c)))out+='&#'+c.codePointAt(0)+';';else if(/[!"#$%&'()*+,\-./:;<=>?@[\\\]^_`{|}~]/.test(c))out+='\\'+c;else out+=c;at+=c.length;}return out;};
 const ticks=s=>{let size=0;for(const m of s.matchAll(/`+/g))size=Math.max(size,m[0].length);return size+1;};
 const codeSpan=(s,table)=>{if(table)s=s.replace(/\\/g,'\\\\').replace(/\|/g,'\\|');const sizes=new Set(Array.from(s.matchAll(/`+/g),m=>m[0].length));let size=1;while(sizes.has(size))size++;const fence='`'.repeat(size),pad=s.startsWith('`')||s.endsWith('`')||s.endsWith('\\')||(s.startsWith(' ')&&s.endsWith(' ')&&Array.from(s).some(c=>c!==' '));return fence+(pad?' ':'')+s+(pad?' ':'')+fence;};
 function inlineText(nodes,level=0,table=false){
  const order=['link','strike','strong','emphasis','code'];if(level===order.length)return bounded(nodes.map(n=>escape(n.text)).join(''));
  const tag=order[level],mark=n=>n.marks.find(m=>m.tag===tag)||null,out=buffer();let at=0;
  while(at<nodes.length){const current=mark(nodes[at]);let end=at+1;while(end<nodes.length&&processor.canonical(mark(nodes[end]))===processor.canonical(current))end++;
   let value=tag==='code'&&current?nodes.slice(at,end).map(n=>n.text).join(''):inlineText(nodes.slice(at,end),level+1,table);
   if(current){if(tag==='link'){const t=current.value,href=t.tag==='External'?t.value.href:processor.routeHref(t.value.name,new Map(t.value.parameters.map(p=>[p.name,p.value])));if(typeof href!=='string'||href===''||utf8(href)>__IFC_LIMIT_document_link_bytes__)fail('invalid_input');value='['+value+']('+escape(href)+')';}
    else if(tag==='code'){value=codeSpan(value,table);}
    else {const d={strike:'~~',strong:'**',emphasis:'_'}[tag];value=d+value+d;}
   }out.push(value);at=end;
  }return out.finish();
 }
 function joined(p,separator,table=false){
  const out=buffer();if(separator===''&&!plain){let run=[];for(const id of p.children){const n=nodes.get(id);if(n.tag==='text')run.push(n.value);else{out.push(inlineText(run,0,table));run=[];out.push(render(id,table));}}out.push(inlineText(run,0,table));return out.finish();}
  let i=0;for(const id of p.children){const next=render(id,table);if(i++>0)out.push(separator);out.push(next);}return out.finish();
 }
 function render(id,table=false){
  const {tag,value:p}=nodes.get(id);let value;
  switch(tag){
   case 'document':case 'list_item':case 'task_item':value=joined(p,'\n\n');break;
   case 'paragraph':value=joined(p,'',table);break;
   case 'heading':value=(plain?'':'#'.repeat(p.level)+' ')+joined(p,'');break;
   case 'blockquote':{const body=joined(p,'\n\n');value=plain?body:body.split('\n').map(l=>'> '+l).join('\n');break;}
   case 'bullet_list':case 'ordered_list':case 'task_list':{
    const out=buffer();for(let i=0;i<p.children.length;i++){const id=p.children[i],item=render(id),prefix=tag==='ordered_list'?p.start+'. ':tag==='task_list'?'- ['+(nodes.get(id).value.checked?'x':' ')+'] ':'- ';
     const lines=item.split('\n');for(let j=0;j<lines.length;j++){if(i>0||j>0)out.push('\n');out.push(j===0?prefix:'  ');out.push(lines[j]);}
    }value=out.finish();break;
   }
   case 'code_block':{if(plain)value=p.text;else{const backticks=Math.max(3,ticks(p.text));let tildes=3;for(const m of p.text.matchAll(/~+/g))tildes=Math.max(tildes,m[0].length+1);const fence=backticks<=tildes?'`'.repeat(backticks):'~'.repeat(tildes);value=fence+(p.language?' '+p.language:'')+'\n'+p.text+'\n'+fence;}break;}
   case 'horizontal_rule':value='---';break;
   case 'hard_break':value=plain?'\n':'\\\n';break;
   case 'text':value=plain?p.text:inlineText([p],0,table);break;
   case 'image':if(plain)value=p.alt+(p.caption===null?'':' ('+p.caption+')');else{if(p.caption!==null)fail('invalid_input');value='!['+escape(p.alt)+']('+escape(p.resource_key)+')';}break;
   case 'reference':{const metadata=s=>table?escape(s).replace(/\\\|/g,'&#124;'):escape(s);if(plain)value=p.label;else if(options.references)value='[[ref:'+metadata(p.reference_key)+(table?'\\|':'|')+metadata(p.label)+']]';else fail('invalid_input');break;}
   case 'table':{
    if(plain){value=joined(p,'\n');break;}const out=buffer();for(let i=0;i<p.children.length;i++){const id=p.children[i],cells=nodes.get(id).value.children;if(cells.some(c=>nodes.get(c).value.header!==(i===0)))fail('invalid_input');
     if(i>0)out.push('\n');out.push(render(id));if(i===0)out.push('\n| '+cells.map(()=>'---').join(' | ')+' |');
    }value=out.finish();break;
   }
   case 'table_row':value=plain?joined(p,'\t'):'| '+joined(p,' | ')+' |';break;
   case 'table_cell':if(!plain&&p.children.length!==1)fail('invalid_input');value=joined(p,'\n\n',!plain);break;
   default:fail('invalid_input');
  }return bounded(value);
 }
 return render(wire.root);
}
"##;
