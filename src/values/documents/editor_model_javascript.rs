//! Pure web target for the persistent structured editor model. DOM/lifecycle
//! code consumes its edit results; Markdown is only imported/exported elsewhere.
pub const SOURCE: &str = r#"
const editorModelBacking=new WeakMap(),editorIndexBytes=new WeakMap();
function documentEditorRetainedBytes(models){
 const nodes=new Set(),indices=new Set();let bytes=0;
 function visit(node){if(nodes.has(node))return;nodes.add(node);bytes+=node.ownBytes;node.children.forEach(visit);}
 for(const model of models){const {root,paths}=editorModelBacking.get(model)();visit(root);if(!indices.has(paths)){indices.add(paths);bytes+=editorIndexBytes.get(paths);}}
 return bytes;
}
function createDocumentEditorModel(snapshot,policy,state=null){
 const codec=createDocumentCodec(policy),canonical=codec.canonical,utf8=s=>new TextEncoder().encode(s).length;
 const fail=code=>{throw Error(code);},require=(ok,code='schema')=>{if(!ok)fail(code);};
 const containers=new Set(['document','paragraph','heading','blockquote','bullet_list','ordered_list','task_list','list_item','task_item','table','table_row','table_cell']);
 const blocks=new Set(['paragraph','heading','blockquote','bullet_list','ordered_list','task_list','code_block','horizontal_rule','table']);
 const allowed=(parent,child)=>['document','blockquote','list_item','task_item'].includes(parent)?blocks.has(child):['paragraph','heading'].includes(parent)?['text','hard_break','image','reference'].includes(child):['bullet_list','ordered_list'].includes(parent)?child==='list_item':parent==='task_list'?child==='task_item':parent==='table'?child==='table_row':parent==='table_row'?child==='table_cell':parent==='table_cell'?child==='paragraph':false;
 const freeze=value=>{if(value&&typeof value==='object'&&!Object.isFrozen(value)){for(const v of Object.values(value))freeze(v);Object.freeze(value);}return value;};
 const record=n=>({id:n.id,content:{tag:n.kind,value:containers.has(n.kind)?{...n.attrs,children:n.children.map(c=>c.id)}:n.attrs}});
 function check(s){require(s.nodes<=__IFC_LIMIT_document_nodes__&&s.text<=__IFC_LIMIT_document_text_bytes__&&s.media<=__IFC_LIMIT_document_media__&&s.tables<=__IFC_LIMIT_document_tables__&&s.depth<=__IFC_LIMIT_document_depth__&&s.encoded<=__IFC_LIMIT_document_wire_bytes__,'limit');}
 function node(id,kind,attrs,children=[]){
  require(children.every(c=>allowed(kind,c.kind)));
  if(kind==='ordered_list')require(Number.isInteger(attrs.start)&&attrs.start>=1&&attrs.start<=__IFC_LIMIT_document_ordered_start__);
  if(kind==='heading')require(!children.some(c=>c.kind==='hard_break'),'unsupported_context');
  if(kind==='code_block')require(!attrs.text.includes('\r'));
  if(kind==='table'){require(children.length<=__IFC_LIMIT_document_rows__,'limit');require(!children.length||children.every(c=>c.children.length===children[0].children.length));}
  if(kind==='table_row')require(children.length<=__IFC_LIMIT_document_columns__,'limit');
  const texts=[];if(kind==='text'){texts.push(attrs.text);for(const mark of attrs.marks)if(mark.tag==='link'){const t=mark.value.value;if(mark.value.tag==='External')texts.push(t.href);else{texts.push(t.name);for(const p of t.parameters)texts.push(p.name,p.value);}}}
  else if(kind==='code_block'){texts.push(attrs.text);if(attrs.language!==null)texts.push(attrs.language);}
  else if(kind==='image')texts.push(attrs.resource_key,attrs.alt);else if(kind==='reference')texts.push(attrs.reference_key,attrs.label);
  require(texts.every(s=>typeof s==='string'&&s.isWellFormed()));
  const n={id,kind,attrs:freeze(attrs),children:Object.freeze(children),stats:null,ownBytes:0};
  const stats={nodes:1,text:texts.reduce((n,s)=>n+utf8(s),0),units:texts.reduce((n,s)=>n+s.length,0),media:['image','reference'].includes(kind)?1:0,tables:kind==='table'?1:0,depth:1,encoded:utf8(canonical(record(n)))};
  n.ownBytes=256+4*stats.units+utf8(canonical(attrs))+2*id.length+8*children.length;
  for(const c of children){for(const k of ['nodes','text','units','media','tables','encoded'])stats[k]+=c.stats[k];stats.depth=Math.max(stats.depth,c.stats.depth+1);}check(stats);n.stats=Object.freeze(stats);return Object.freeze(n);
 }
 function build(wire){const rows=new Map(wire.nodes.map(n=>[n.id,n.content]));const visit=id=>{const n=rows.get(id),attrs=n.value===null?null:{...n.value},children=(attrs?.children||[]).map(visit);if(attrs)delete attrs.children;return node(id,n.tag,attrs,children);};return visit(wire.root);}
 function index(root){const result=new Map();let bytes=0;function walk(n,path){require(!result.has(n.id));result.set(n.id,path);bytes+=64+2*n.id.length+8*path.length;n.children.forEach((c,i)=>walk(c,[...path,i]));}walk(root,[]);editorIndexBytes.set(result,bytes);return result;}
 let root=state?.root??build(normalizedDocumentWire(snapshot)),paths=state?.paths??index(root),next=state?.next??0;
 const at=path=>path.reduce((n,i)=>{require(n.children[i]!==undefined,'selection');return n.children[i];},root);
 const fresh=()=>{let id;do{require(Number.isSafeInteger(next),'limit');id='_e'+next++;}while(paths.has(id));return id;};
 const path=id=>{const p=paths.get(id);require(p!==undefined,'selection');return p;};
 const length=n=>n.kind==='text'?Array.from(n.attrs.text).length:1;
 const first=n=>n.children.length?first(n.children[0]):{id:n.id,offset:0};
 const equal=(a,b)=>canonical(a)===canonical(b),caret=p=>({anchor:p,focus:p});
 function point(block,offset){for(const c of block.children){const n=length(c);if(offset<=n)return {id:c.id,offset};offset-=n;}require(offset===0,'selection');return {id:block.id,offset:0};}
 function replace(n,p,value,work){if(!p.length)return value;const children=[...n.children];children[p[0]]=replace(children[p[0]],p.slice(1),value,work);work.n++;return node(n.id,n.kind,n.attrs,children);}
 function accept(value,structural){check(value.stats);require(value.stats.encoded+Math.max(0,value.stats.nodes-1)+utf8(canonical({version:1,root:value.id,nodes:[]}))<=__IFC_LIMIT_document_wire_bytes__,'limit');const newPaths=structural?index(value):paths;root=value;paths=newPaths;}
 function inlinePath(position){const p=[...path(position.id)];while(!['paragraph','heading'].includes(at(p).kind)){require(p.length>0,'unsupported_context');p.pop();}return p;}
 function span(selection){const p=inlinePath(selection.anchor);require(equal(p,inlinePath(selection.focus)),'unsupported_context');const block=at(p);const offset=position=>{if(position.id===block.id&&!block.children.length&&position.offset===0)return 0;let n=0;for(const c of block.children){const size=length(c);if(c.id===position.id){require(Number.isInteger(position.offset)&&position.offset>=0&&position.offset<=size,'selection');return n+position.offset;}n+=size;}fail('selection');};const a=offset(selection.anchor),b=offset(selection.focus);return [p,Math.min(a,b),Math.max(a,b)];}
 function slice(runs,from,to){let offset=0;const out=[];for(const n of runs){const size=length(n),a=Math.min(size,Math.max(0,from-offset)),b=Math.min(size,Math.max(0,to-offset));offset+=size;if(a>=b)continue;out.push(n.kind==='text'?node(n.id,'text',{...n.attrs,text:Array.from(n.attrs.text).slice(a,b).join('')}):n);}return out;}
 function inlineReplace(selection,insert){
  let start=inlinePath(selection.anchor),end=inlinePath(selection.focus);
  if(!equal(start,end)){
   require(start.length>0&&start.length===end.length&&equal(start.slice(0,-1),end.slice(0,-1)),'unsupported_context');const reversed=start.at(-1)>end.at(-1),firstPosition=reversed?selection.focus:selection.anchor,lastPosition=reversed?selection.anchor:selection.focus;if(reversed)[start,end]=[end,start];
   const parentPath=start.slice(0,-1),parent=at(parentPath);require(parent.kind!=='table_cell','unsupported_context');const left=at(start),right=at(end),from=span(caret(firstPosition))[1],to=span(caret(lastPosition))[1],children=slice(left.children,0,from);if(insert)children.push(insert);children.push(...slice(right.children,to,right.children.reduce((n,c)=>n+length(c),0)));const joined=node(left.id,left.kind,left.attrs,children),selected=caret(point(joined,from+(insert?length(insert):0))),siblings=[...parent.children];siblings.splice(start.at(-1),end.at(-1)-start.at(-1)+1,joined);return structural(parentPath,node(parent.id,parent.kind,parent.attrs,siblings),selected,3);
  }
  const [p,from,to]=span(selection),block=at(p),total=block.children.reduce((n,c)=>n+length(c),0),children=slice(block.children,0,from),inserted=insert?length(insert):0;if(insert)children.push(insert);
  for(const n of slice(block.children,to,total))children.push(children.some(c=>c.id===n.id)?node(fresh(),n.kind,n.attrs,n.children):n);
  const value=node(block.id,block.kind,block.attrs,children),selected=caret(point(value,from+inserted)),work={n:children.length+1};accept(replace(root,p,value,work),true);return {selection:selected,changed:from!==to||inserted>0,touched_nodes:work.n};
 }
 function insertText(selection,text){
  require(typeof text==='string'&&text.isWellFormed());
  if(selection.anchor.id!==selection.focus.id){require(!/[\r\n]/.test(text),'unsupported_context');const n=at(path(selection.anchor.id));return inlineReplace(selection,text?node(fresh(),'text',{text,marks:n.attrs?.marks??[]}):null);}
  const p=path(selection.anchor.id),n=at(p),a=Math.min(selection.anchor.offset,selection.focus.offset),b=Math.max(selection.anchor.offset,selection.focus.offset);
  if(n.kind==='code_block')text=text.replace(/\r\n?/g,'\n');
  if(['image','reference','hard_break'].includes(n.kind)){require(!/[\r\n]/.test(text),'unsupported_context');return inlineReplace(selection,text?node(fresh(),'text',{text,marks:[]}):null);}
  if(!['text','code_block'].includes(n.kind)){
   require(a===0&&b===0&&!n.children.length&&['paragraph','heading'].includes(n.kind)&&!/[\r\n]/.test(text),'unsupported_context');if(!text)return {selection,changed:false,touched_nodes:0};
   const id=fresh(),leaf=node(id,'text',{text,marks:[]}),block=node(n.id,n.kind,n.attrs,[leaf]),work={n:2};accept(replace(root,p,block,work),true);return {selection:caret({id,offset:Array.from(text).length}),changed:true,touched_nodes:work.n};
  }
  require(n.kind!=='text'||!/[\r\n]/.test(text),'unsupported_context');const chars=Array.from(n.attrs.text);require(Number.isInteger(a)&&Number.isInteger(b)&&a>=0&&b<=chars.length,'selection');const value=chars.slice(0,a).concat(Array.from(text),chars.slice(b)).join(''),selected=caret({id:n.id,offset:a+Array.from(text).length});if(value===n.attrs.text)return {selection:selected,changed:false,touched_nodes:0};
  const work={n:1};accept(replace(root,p,node(n.id,n.kind,{...n.attrs,text:value}),work),false);return {selection:selected,changed:true,touched_nodes:work.n,text_patch:{id:n.id,text:value}};
 }
 function block(position,kind,level=null){require(['paragraph','heading'].includes(kind)&& (kind!=='heading'||Number.isInteger(level)&&level>=1&&level<=6));const p=inlinePath(position);require(p.length&&at(p.slice(0,-1)).kind!=='table_cell','unsupported_context');const n=at(p),attrs=kind==='heading'?{level}:{},changed=n.kind!==kind||!equal(n.attrs,attrs),work={n:1};accept(replace(root,p,node(n.id,kind,attrs,n.children),work),false);return {selection:caret(position),changed,touched_nodes:work.n};}
 function link(value){const wire={version:1,root:'r',nodes:[{id:'r',content:{tag:'document',value:{children:['p']}}},{id:'p',content:{tag:'paragraph',value:{children:['t']}}},{id:'t',content:{tag:'text',value:{text:'link',marks:[{tag:'link',value}]}}}]};const normalized=normalizedDocumentWire(codec.decode(canonical(wire)));codec.checkLinks(normalized);return normalized.nodes[2].content.value.marks[0].value;}
 function mark(selection,tag,value){
  require(['strong','emphasis','strike','code','link'].includes(tag));if(value!==undefined){if(tag==='link')value=link(value);else require(value===null);}
  const a=path(selection.anchor.id),b=path(selection.focus.id);if(selection.anchor.id===selection.focus.id)require(at(a).kind==='text','unsupported_context');const compare=(a,b)=>{for(let i=0;i<Math.min(a.length,b.length);i++)if(a[i]!==b[i])return a[i]-b[i];return a.length-b.length;};
  const reversed=compare(a,b)>0||compare(a,b)===0&&selection.anchor.offset>selection.focus.offset,[start,end,first,last]=reversed?[b,a,selection.focus,selection.anchor]:[a,b,selection.anchor,selection.focus],selected=new Map(),mapped=new Map();
  for(const [id,p]of paths){if(compare(p,start)<0||compare(p,end)>0)continue;const n=at(p);if(n.kind!=='text')continue;const count=length(n),from=id===first.id?first.offset:0,to=id===last.id?last.offset:count;require(Number.isInteger(from)&&Number.isInteger(to)&&from>=0&&to<=count,'selection');if(from<to)selected.set(id,[from,to]);}
  const work={n:0},order=['strong','emphasis','strike','code','link'];
  function walk(n){if(selected.has(n.id)){const [from,to]=selected.get(n.id),chars=Array.from(n.attrs.text),text=chars.slice(from,to).join('');require(!(tag==='code'&&value!==undefined&&/[\r\n]/.test(text)),'unsupported_context');const marks=n.attrs.marks.filter(m=>m.tag!==tag);if(value!==undefined)marks.push({tag,value});marks.sort((a,b)=>order.indexOf(a.tag)-order.indexOf(b.tag));
    if(equal(marks,n.attrs.marks)){mapped.set(n.id,[{id:n.id,offset:from},{id:n.id,offset:to}]);return [n];}
    const out=[];if(from)out.push(node(n.id,'text',{text:chars.slice(0,from).join(''),marks:n.attrs.marks}));const middle=from?fresh():n.id;out.push(node(middle,'text',{text,marks}));if(to<chars.length)out.push(node(fresh(),'text',{text:chars.slice(to).join(''),marks:n.attrs.marks}));mapped.set(n.id,[{id:middle,offset:0},{id:middle,offset:to-from}]);work.n+=out.length;return out;
   }const children=n.children.flatMap(walk);if(children.length===n.children.length&&children.every((c,i)=>c===n.children[i]))return [n];work.n++;return [node(n.id,n.kind,n.attrs,children)];}
  const valueRoot=walk(root)[0],changed=valueRoot!==root,startPosition=mapped.get(first.id)?.[0]??first,endPosition=mapped.get(last.id)?.[1]??last;accept(valueRoot,changed);return {selection:reversed?{anchor:endPosition,focus:startPosition}:{anchor:startPosition,focus:endPosition},changed,touched_nodes:work.n};
 }
 function structural(p,value,selected,work=1){const count={n:work};accept(replace(root,p,value,count),true);return {selection:selected,changed:true,touched_nodes:count.n};}
 const inCell=p=>p.some((_,i)=>at(p.slice(0,i)).kind==='table_cell');
 function paragraph(selection){
  const [p,from,to]=span(selection);require(p.length>0,'unsupported_context');const n=at(p),parentPath=p.slice(0,-1),parent=at(parentPath);require(parent.kind!=='table_cell','unsupported_context');
  const total=n.children.reduce((n,c)=>n+length(c),0);
  if(total===0&&(parent.kind==='blockquote'||['list_item','task_item'].includes(parent.kind)&&parent.children.length===1)){
   const quote=parent.kind==='blockquote',containerPath=quote?parentPath:parentPath.slice(0,-1);require(containerPath.length>0,'unsupported_context');const c=at(containerPath),outerPath=containerPath.slice(0,-1),outer=at(outerPath),i=quote?p.at(-1):parentPath.at(-1),replacement=[];
   if(i>0)replacement.push(node(c.id,c.kind,c.attrs,c.children.slice(0,i)));replacement.push(node(n.id,'paragraph',{}));
   if(i+1<c.children.length)replacement.push(node(i===0?c.id:fresh(),c.kind,c.kind==='ordered_list'?{start:c.attrs.start+i+1}:c.attrs,c.children.slice(i+1)));
   const siblings=[...outer.children];siblings.splice(containerPath.at(-1),1,...replacement);return structural(outerPath,node(outer.id,outer.kind,outer.attrs,siblings),caret({id:n.id,offset:0}),4);
  }
  const left=slice(n.children,0,from),right=slice(n.children,to,total).map(c=>left.some(a=>a.id===c.id)?node(fresh(),c.kind,c.attrs,c.children):c);
  const a=node(n.id,n.kind,n.attrs,left),b=node(fresh(),'paragraph',{},right),selected=caret(point(b,0)),i=p.at(-1);
  if(['list_item','task_item'].includes(parent.kind)){
   const listPath=parentPath.slice(0,-1),list=at(listPath),items=[...list.children],firstItem=node(parent.id,parent.kind,parent.attrs,[...parent.children.slice(0,i),a]),secondItem=node(fresh(),parent.kind,parent.kind==='task_item'?{checked:false}:{},[b,...parent.children.slice(i+1)]);
   items.splice(parentPath.at(-1),1,firstItem,secondItem);return structural(listPath,node(list.id,list.kind,list.attrs,items),selected,5);
  }
  const children=[...parent.children];children.splice(i,1,a,b);return structural(parentPath,node(parent.id,parent.kind,parent.attrs,children),selected,5);
 }
 function container(position,kind){
  require(['bullet_list','ordered_list','task_list','blockquote'].includes(kind));const p=inlinePath(position);require(p.length>0&&!inCell(p),'unsupported_context');let depth=null;
  for(let i=p.length-1;i>=0;i--){const n=at(p.slice(0,i));if(kind==='blockquote'?n.kind===kind:['bullet_list','ordered_list','task_list'].includes(n.kind)){depth=i;break;}}
  const attrs=kind==='ordered_list'?{start:1}:{},itemKind=kind==='task_list'?'task_item':'list_item',itemAttrs=kind==='task_list'?{checked:false}:{};
  if(depth!==null){require(depth>0,'unsupported_context');const n=at(p.slice(0,depth)),parentPath=p.slice(0,depth-1),parent=at(parentPath),children=[...parent.children],i=p[depth-1];
   if(n.kind===kind)children.splice(i,1,...(kind==='blockquote'?n.children:n.children.flatMap(item=>item.children)));
   else children[i]=node(n.id,kind,attrs,n.children.map(item=>node(item.id,itemKind,itemAttrs,item.children)));
   return structural(parentPath,node(parent.id,parent.kind,parent.attrs,children),caret(position),4);
  }
  const n=at(p),children=kind==='blockquote'?[n]:[node(fresh(),itemKind,itemAttrs,[n])];return structural(p,node(fresh(),kind,attrs,children),caret(position),4);
 }
 function remove(selection,backward){
  if(!equal(selection.anchor,selection.focus))return insertText(selection,'');const leaf=at(path(selection.anchor.id));if(leaf.kind==='code_block'){const offset=selection.anchor.offset,count=Array.from(leaf.attrs.text).length;require(Number.isInteger(offset)&&offset>=0&&offset<=count,'selection');return insertText({anchor:{id:leaf.id,offset:backward?Math.max(0,offset-1):offset},focus:{id:leaf.id,offset:backward?offset:Math.min(count,offset+1)}},'');}
  const [p,offset]=span(selection),n=at(p),total=n.children.reduce((n,c)=>n+length(c),0);
  if(backward&&offset>0||!backward&&offset<total)return inlineReplace({anchor:point(n,backward?offset-1:offset),focus:point(n,backward?offset:offset+1)},null);
  require(p.length>0,'unsupported_context');const parentPath=p.slice(0,-1),parent=at(parentPath),i=p.at(-1),other=backward?i-1:i+1;
  if(other<0||other>=parent.children.length)return {selection,changed:false,touched_nodes:0};require(['paragraph','heading'].includes(parent.children[other].kind),'unsupported_context');
  const start=Math.min(i,other),a=parent.children[start],b=parent.children[start+1],joined=node(a.id,a.kind,a.attrs,[...a.children,...b.children]),selected=caret(point(joined,a.children.reduce((n,c)=>n+length(c),0))),children=[...parent.children];children.splice(start,2,joined);
  return structural(parentPath,node(parent.id,parent.kind,parent.attrs,children),selected,2);
 }
 function insertBreak(selection){const [p]=span(selection);require(!inCell(p)&&at(p).kind!=='heading','unsupported_context');return inlineReplace(selection,node(fresh(),'hard_break',null));}
 function image(selection,key,alt){require(typeof key==='string'&&typeof alt==='string'&&key.isWellFormed()&&alt.isWellFormed());require(utf8(key)<=__IFC_LIMIT_document_key_bytes__&&utf8(alt)<=__IFC_LIMIT_document_text_bytes__,'limit');return inlineReplace(selection,node(fresh(),'image',{resource_key:key,alt,caption:null}));}
 function reference(selection,key,label){require(typeof key==='string'&&typeof label==='string'&&key.isWellFormed()&&label.isWellFormed());require(utf8(key)<=__IFC_LIMIT_document_key_bytes__&&utf8(label)<=__IFC_LIMIT_document_label_bytes__,'limit');return inlineReplace(selection,node(fresh(),'reference',{reference_key:key,label}));}
 function emptyCell(header){const p=node(fresh(),'paragraph',{});return node(fresh(),'table_cell',{header},[p]);}
 function emptyRow(columns,header){const cells=Array.from({length:columns},()=>emptyCell(header));return node(fresh(),'table_row',{},cells);}
 function insertTable(position,rows,columns){
  require(Number.isInteger(rows)&&Number.isInteger(columns)&&rows>0&&columns>0);require(rows<=__IFC_LIMIT_document_rows__&&columns<=__IFC_LIMIT_document_columns__,'limit');const p=inlinePath(position);require(p.length>0&&!inCell(p),'unsupported_context');
  const children=Array.from({length:rows},(_,i)=>emptyRow(columns,i===0)),table=node(fresh(),'table',{},children),selected=caret(first(table.children[rows>1?1:0].children[0])),parentPath=p.slice(0,-1),parent=at(parentPath),siblings=[...parent.children],i=p.at(-1);
  if(!siblings[i].children.length)siblings[i]=table;else siblings.splice(i+1,0,table);return structural(parentPath,node(parent.id,parent.kind,parent.attrs,siblings),selected,rows*(2*columns+1)+2);
 }
 function tableCommand(position,command){
  require(['add_row_after','add_column_after','delete_row','delete_column','delete_table'].includes(command));const p=path(position.id);let depth=p.length;while(depth>=0&&at(p.slice(0,depth)).kind!=='table')depth--;require(depth>=0,'unsupported_context');
  const tablePath=p.slice(0,depth),table=at(tablePath),row=p[depth],column=p[depth+1];require(Number.isInteger(row)&&Number.isInteger(column),'selection');const width=table.children[0].children.length,remove=command==='delete_table'||command==='delete_row'&&table.children.length===1||command==='delete_column'&&width===1;let value;
  if(remove)value=node(fresh(),'paragraph',{});else{
   let rows=[...table.children];if(command==='add_row_after'){require(rows.length<__IFC_LIMIT_document_rows__,'limit');rows.splice(row+1,0,emptyRow(width,false));}else if(command==='delete_row')rows.splice(row,1);else{
    if(command==='add_column_after')require(width<__IFC_LIMIT_document_columns__,'limit');rows=rows.map((r,i)=>{const cells=[...r.children];if(command==='add_column_after')cells.splice(column+1,0,emptyCell(i===0));else cells.splice(column,1);return node(r.id,'table_row',{},cells);});
   }
   rows=rows.map((r,i)=>r.children.some(c=>c.attrs.header!==(i===0))?node(r.id,'table_row',{},r.children.map(c=>node(c.id,'table_cell',{header:i===0},c.children))):r);value=node(table.id,'table',{},rows);
  }
  const r=Math.min(row,value.children.length-1),selected=caret(remove?first(value):first(value.children[r].children[Math.min(column,value.children[r].children.length-1)]));return structural(tablePath,value,selected,value.stats.nodes);
 }
 function toggleTask(id){const p=path(id),item=at(p);require(item.kind==='task_item','unsupported_context');const work={n:1},value=node(item.id,item.kind,{...item.attrs,checked:!item.attrs.checked},item.children);accept(replace(root,p,value,work),false);return {selection:caret(first(value)),changed:true,touched_nodes:work.n};}
 function context(selection){
  const p=path(selection.anchor.id),q=path(selection.focus.id),n=at(p);const size=n.kind==='code_block'?Array.from(n.attrs.text).length:n.children.length?null:['paragraph','heading'].includes(n.kind)?0:length(n);
  require(size!==null&&Number.isInteger(selection.anchor.offset)&&selection.anchor.offset>=0&&selection.anchor.offset<=size,'selection');const end=at(q),endSize=end.kind==='code_block'?Array.from(end.attrs.text).length:end.children.length?null:['paragraph','heading'].includes(end.kind)?0:length(end);require(endSize!==null&&Number.isInteger(selection.focus.offset)&&selection.focus.offset>=0&&selection.focus.offset<=endSize,'selection');
  let blockKind=n.kind,inTable=false;for(let i=p.length;i>=0;i--){const parent=at(p.slice(0,i));if(['paragraph','heading','code_block'].includes(parent.kind))blockKind=parent.kind;if(parent.kind==='table')inTable=true;}
  const compare=(a,b)=>{for(let i=0;i<Math.min(a.length,b.length);i++)if(a[i]!==b[i])return a[i]-b[i];return a.length-b.length;};let marks=n.attrs?.marks??[];
  if(!equal(selection.anchor,selection.focus)){const [start,finish]=compare(p,q)<=0?[p,q]:[q,p],texts=[];for(const [,candidate]of paths)if(compare(candidate,start)>=0&&compare(candidate,finish)<=0){const v=at(candidate);if(v.kind==='text')texts.push(v);}if(texts.length)marks=texts[0].attrs.marks.filter(m=>texts.every(t=>t.attrs.marks.some(v=>equal(v,m))));}
  return {marks,block_kind:blockKind,in_table:inTable};
 }
 function insertMarked(selection,text,marks){require(typeof text==='string'&&text.isWellFormed()&&!/[\r\n]/.test(text));const seen=new Set();marks=marks.map(m=>{require(['strong','emphasis','strike','code','link'].includes(m.tag)&&!seen.has(m.tag));seen.add(m.tag);if(m.tag==='link')return {tag:m.tag,value:link(m.value)};require(m.value===null);return m;});return inlineReplace(selection,text?node(fresh(),'text',{text,marks}):null);}
 function wireOf(value){const nodes=[];function visit(n){nodes.push(record(n));n.children.forEach(visit);}visit(value);return {version:1,root:value.id,nodes};}
 function snapshotValue(beforeBacking=null){
  function clean(n,required=false){if(n.kind==='text'&&n.attrs.text==='')return null;const children=[];for(const child of n.children){const c=clean(child,n.kind==='table_cell');if(!c)continue;const previous=children.at(-1);if(previous?.kind==='text'&&c.kind==='text'&&equal(previous.attrs.marks,c.attrs.marks))children[children.length-1]=node(previous.id,'text',{...previous.attrs,text:previous.attrs.text+c.attrs.text});else children.push(c);}
   if(n.kind==='paragraph')while(children.at(-1)?.kind==='hard_break')children.pop();
   if(!children.length&&['paragraph','heading','blockquote','list_item','task_item','bullet_list','ordered_list','task_list'].includes(n.kind)&&!required)return null;if(children.length===n.children.length&&children.every((c,i)=>c===n.children[i]))return n;return node(n.id,n.kind,n.attrs,children);
  }
  let normalized=clean(root,true);if(!normalized.children.length){let id=first(root).id;if(id===root.id){let i=0;while(paths.has('_empty'+i))i++;id='_empty'+i;}normalized=node(root.id,'document',{},[node(id,'paragraph',{})]);}
  const wire=wireOf(normalized),bytes=normalized.stats.encoded+normalized.stats.nodes-1+utf8(canonical({version:1,root:normalized.id,nodes:[]}));require(bytes<=__IFC_LIMIT_document_wire_bytes__,'limit');const charge=Math.max(bytes,4*normalized.stats.units+256*normalized.stats.nodes+64*(normalized.stats.nodes-1));beforeBacking?.(charge);
  const result=Object.freeze({canonical:canonical(wire),node_count:normalized.stats.nodes,accounting_bytes:charge});normalizedDocumentWires.set(result,freeze(wire));admittedDocuments.add(result);return result;
 }
 const api=Object.freeze({insertText,insertMarked,context,mark,block,paragraph,container,remove,insertBreak,image,reference,insertTable,tableCommand,toggleTask,
  first:()=>first(root),wire:()=>wireOf(root),text:id=>at(path(id)).attrs?.text??null,
  snapshot:snapshotValue,fork:()=>createDocumentEditorModel(null,policy,{root,paths,next}),
  accounting:()=>Math.max(root.stats.encoded+root.stats.nodes,4*root.stats.units+256*root.stats.nodes+64*(root.stats.nodes-1))
 });
 editorModelBacking.set(api,()=>({root,paths}));return api;
}
"#;
