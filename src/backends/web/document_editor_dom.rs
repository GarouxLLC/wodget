//! Owned browser editing surface. Model transactions and session acknowledgements
//! stay outside this module; no Markdown parser runs in native input handlers.
pub(crate) const OFFSETS: &str = r#"
const documentScalarOffset=(text,offset)=>{if(!Number.isInteger(offset)||offset<0||offset>text.length||offset>0&&offset<text.length&&/[\uD800-\uDBFF]/.test(text[offset-1])&&/[\uDC00-\uDFFF]/.test(text[offset]))throw Error('selection');return Array.from(text.slice(0,offset)).length;};
const documentDomOffset=(text,offset)=>{const scalars=Array.from(text);if(!Number.isInteger(offset)||offset<0||offset>scalars.length)throw Error('selection');return scalars.slice(0,offset).join('').length;};
"#;

pub(crate) const SOURCE: &str = r#"
function createDocumentEditorDom(root,options){
 const events=new AbortController(),elements=new Map(),positions=new WeakMap(),emptyPositions=new WeakMap(),textNodes=new Map();
 let disposed=false,active=false,editable=false,composition=null,revision=0,wire=null,nodes=null,style=null,resolution=null,images=[];
 const surface=root;surface.setAttribute('role','textbox');surface.setAttribute('aria-multiline','true');if(!surface.hasAttribute('aria-label'))surface.setAttribute('aria-label','Document editor');surface.contentEditable='false';surface.spellcheck=true;
 const scalarOffset=documentScalarOffset;
 const domOffset=documentDomOffset;
 function edge(node,last){
  if(emptyPositions.has(node))return {id:emptyPositions.get(node),offset:0};
  if(positions.has(node)){const id=positions.get(node);return {id,offset:node.nodeType===Node.TEXT_NODE?(last?Array.from(node.data).length:0):(last?1:0)};}
  const children=[...node.childNodes];if(last)children.reverse();for(const child of children){const found=edge(child,last);if(found)return found;}return null;
 }
 function position(node,offset){
  if(!surface.contains(node)&&node!==surface)throw Error('selection');
  // Chromium can report a caret beside the placeholder BR instead of inside
  // the empty text node after Enter. Both are the same empty model position.
  if(emptyPositions.has(node)){if(!Number.isInteger(offset)||offset<0||offset>node.childNodes.length)throw Error('selection');return {id:emptyPositions.get(node),offset:0};}
  if(node.nodeType===Node.TEXT_NODE){const id=positions.get(node);if(!id)throw Error('selection');return {id,offset:scalarOffset(node.data,offset)};}
  if(positions.has(node))return {id:positions.get(node),offset:offset?1:0};
  const children=node.childNodes;if(!Number.isInteger(offset)||offset<0||offset>children.length)throw Error('selection');
  const found=offset<children.length?edge(children[offset],false):offset>0?edge(children[offset-1],true):null;
  if(!found)throw Error('selection');return found;
 }
 function selection(){
  const selected=document.getSelection();if(!selected?.anchorNode||!selected.focusNode)return null;
  try{return {anchor:position(selected.anchorNode,selected.anchorOffset),focus:position(selected.focusNode,selected.focusOffset)};}catch{return null;}
 }
 function restore(selected){
  if(!selected||disposed||!active)return;
  const resolve=p=>{const text=textNodes.get(p.id);if(text)return [text,domOffset(text.data,p.offset)];const el=elements.get(p.id);if(el&&positions.has(el)){const parent=el.parentNode,index=[...parent.childNodes].indexOf(el);return [parent,index+(p.offset?1:0)];}throw Error('selection');};
  try{const [anchor,a]=resolve(selected.anchor),[focus,f]=resolve(selected.focus);document.getSelection().setBaseAndExtent(anchor,a,focus,f);}catch{/* Deleted positions are remapped by the reducer before restoration. */}
 }
 const part=(tag,name)=>{const el=document.createElement(tag);if(style[name])el.className=style[name];return el;};
 function render(id){
  const {tag,value:p}=nodes.get(id);let el;
  if(tag==='text'){
   const text=document.createTextNode(p.text);positions.set(text,id);textNodes.set(id,text);let outer=text;
   for(const mark of [...p.marks].reverse()){const wrapper=part(({strong:'strong',emphasis:'em',strike:'s',code:'code',link:'span'})[mark.tag],mark.tag==='code'?'code':'selection');if(mark.tag==='link'){wrapper.setAttribute('role','link');wrapper.setAttribute('aria-disabled','true');}wrapper.append(outer);outer=wrapper;}
   elements.set(id,outer);return outer;
  }
  if(tag==='image'||tag==='reference'){
   // Atomic, inert editing nodes: selecting a citation does not navigate and
   // document resource keys never become network addresses.
   const resolved=tag==='reference'?resolution.references.get(p.reference_key):null;
   el=part(resolved?.enabled?'button':'span',tag==='image'?'image':'reference');el.contentEditable='false';
   el.textContent=tag==='image'?(p.alt||'Image'):(resolution.references.get(p.reference_key)?.label??p.label);
   el.setAttribute('role',tag==='image'?'img':'note');if(tag==='image')el.setAttribute('aria-label',p.alt||'Image');
   if(tag==='image'&&resolution.images?.has(p.resource_key)&&options.imageSource){const image=document.createElement('img');image.alt=p.alt;el.replaceChildren(image);images.push([image,resolution.images.get(p.resource_key)]);}
   if(resolved?.enabled){const epoch=revision;el.type='button';el.removeAttribute('role');el.addEventListener('pointerdown',event=>event.preventDefault());el.addEventListener('click',()=>{if(epoch===revision&&surface.contains(el)&&eligible())options.reference?.(p.reference_key);});}
   positions.set(el,id);elements.set(id,el);return el;
  }
  if(tag==='hard_break'){el=document.createElement('br');positions.set(el,id);elements.set(id,el);return el;}
  if(tag==='horizontal_rule'){el=document.createElement('hr');el.contentEditable='false';positions.set(el,id);elements.set(id,el);return el;}
  if(tag==='code_block'){el=part('pre','code');const code=document.createElement('code'),text=document.createTextNode(p.text);code.append(text);el.append(code);positions.set(text,id);textNodes.set(id,text);elements.set(id,el);return el;}
  const html=({document:'div',paragraph:'p',heading:'h'+p?.level,blockquote:'blockquote',bullet_list:'ul',ordered_list:'ol',task_list:'ul',list_item:'li',task_item:'li',table:'table',table_row:'tr',table_cell:p?.header?'th':'td'})[tag];
  el=part(html,tag==='document'?'root':tag==='paragraph'?'paragraph':tag==='heading'?'heading':tag==='table'?'table':tag==='table_cell'?'cell':'list');elements.set(id,el);
  if(tag==='paragraph'||tag==='heading')el.style.whiteSpace='pre-wrap';if(tag==='ordered_list')el.start=p.start;if(tag==='task_list')el.setAttribute('aria-label','Tasks');if(tag==='table_cell'&&p.header)el.scope='col';
  if(tag==='task_item'){const marker=document.createElement('button'),epoch=revision;marker.type='button';marker.contentEditable='false';marker.setAttribute('role','checkbox');marker.setAttribute('aria-label','Completed');marker.setAttribute('aria-checked',String(p.checked));marker.textContent=p.checked?'☑ ':'☐ ';marker.addEventListener('pointerdown',e=>e.preventDefault());marker.addEventListener('click',()=>{if(epoch!==revision||!surface.contains(marker))return;const point=edge(el,false);if(point)commit({tag:'toggle_task',value:{id}},{anchor:point,focus:point});});el.append(marker);}
  if(tag==='table'){const head=document.createElement('thead'),body=document.createElement('tbody');p.children.forEach((child,index)=>(index===0?head:body).append(render(child)));el.append(head,body);}
  else for(const child of p.children)el.append(render(child));
  if((tag==='paragraph'||tag==='heading')&&!p.children.length){const text=document.createTextNode(''),placeholder=document.createElement('br');positions.set(text,id);textNodes.set(id,text);emptyPositions.set(el,id);emptyPositions.set(placeholder,id);el.append(text,placeholder);}
  return el;
 }
 function present(next,nextStyle,nextResolution,selected=null){
  if(disposed)return;wire=next;nodes=new Map(next.nodes.map(n=>[n.id,n.content]));style=nextStyle;resolution=nextResolution;revision++;
  for(const [image]of images)image.removeAttribute('src');images=[];elements.clear();textNodes.clear();const child=render(next.root);surface.replaceChildren(child);restore(selected);if(active)loadImages();
 }
 function loadImages(){const epoch=revision;for(const [image,symbol]of images){if(image.hasAttribute('src'))continue;image.src=options.imageSource(symbol);image.decode().catch(()=>{if(disposed||epoch!==revision||!image.isConnected)return;const text=document.createTextNode(image.alt||'Image unavailable');image.replaceWith(text);});}}
 function eligible(){return active&&!disposed&&editable&&root.isConnected&&options.current()&&!nativeBlocked(root)&&visibleOwner(root)&&(!modalStack.at(-1)||modalStack.at(-1).el.contains(root));}
 function commit(command,selected=selection()){
  if(!eligible()||!selected)return false;
  try{const next=options.transact(command,selected);if(next)options.apply(next);return true;}catch(error){options.rejected(error);return false;}
 }
 surface.addEventListener('beforeinput',event=>{
  if(!eligible()){event.preventDefault();return;}if(composition||event.isComposing)return;
  let selected=selection();const ranges=event.getTargetRanges?.();if(ranges?.length===1){const range=ranges[0];try{selected={anchor:position(range.startContainer,range.startOffset),focus:position(range.endContainer,range.endOffset)};}catch{selected=null;}}event.preventDefault();if(!selected)return;
  const text=event.data;
  const command=event.inputType==='insertText'||event.inputType==='insertReplacementText'?{tag:'insert_text',value:{text:text??''}}:
   ({insertParagraph:{tag:'insert_paragraph'},insertLineBreak:{tag:'insert_break'},deleteContentBackward:{tag:'delete_backward'},deleteContentForward:{tag:'delete_forward'},deleteByCut:{tag:'delete_selection'},historyUndo:{tag:'undo'},historyRedo:{tag:'redo'},formatBold:{tag:'toggle_strong'},formatItalic:{tag:'toggle_emphasis'},formatStrikeThrough:{tag:'toggle_strike'}})[event.inputType];
  if(command)commit(command,selected);else if(!['insertFromPaste','insertFromDrop'].includes(event.inputType))options.rejected(Error('unsupported_context'));
 },{signal:events.signal});
 // Some browser edits are non-cancelable (for example spellcheck). The model
 // remains authoritative; restore after native mutation rather than importing DOM.
 surface.addEventListener('input',()=>{if(!composition&&!disposed)options.restoreModel();},{signal:events.signal});
 surface.addEventListener('compositionstart',()=>{if(eligible())composition={selection:selection(),revision};},{signal:events.signal});
 surface.addEventListener('compositionend',event=>{const previous=composition;composition=null;if(!previous)return;if(previous.revision===revision){options.restoreModel();if(eligible())commit({tag:'insert_text',value:{text:event.data??''}},previous.selection);}},{signal:events.signal});
 surface.addEventListener('paste',event=>{event.preventDefault();if(!eligible()||composition)return;const selected=selection();if(selected)options.paste(event.clipboardData,selected);},{signal:events.signal});
 surface.addEventListener('drop',event=>{event.preventDefault();if(eligible())options.rejected(Error('paste_rejected'));},{signal:events.signal});
 document.addEventListener('selectionchange',()=>{if(active&&!disposed&&!composition){const selected=selection();if(selected)options.selection(selected);}},{signal:events.signal});
 surface.addEventListener('blur',()=>{if(active&&!disposed&&!composition)options.flush();},{signal:events.signal});
 return {surface,present,selection,restore,
  patchText(id,text,selected){const target=textNodes.get(id);if(!target)throw Error('selection');target.data=text;restore(selected);},
  activate(){if(disposed||active)return;active=true;loadImages();},
  editable(value){editable=value;if(!value&&composition){composition=null;options.restoreModel();}surface.contentEditable=value?'true':'false';surface.setAttribute('aria-readonly',value?'false':'true');},
  resetComposition(){composition=null;revision++;},
  composing:()=>composition!==null,
  dispose(){disposed=true;active=false;composition=null;events.abort();for(const [image]of images)image.removeAttribute('src');images=[];elements.clear();textNodes.clear();surface.contentEditable='false';surface.replaceChildren();wire=null;nodes=null;resolution=null;}
 };
}
"#;
