//! Actor-owned pure outline extraction; emitted only for the new collection tier.
pub(crate) const API: &str = r#"const apiFor=a=>harden({
 contentRangeValid:(value,revision,range)=>{
  const snapshot=contentStore.read(contentState(a),contentCheck(a,value,'document'));
  return documentRangeBounds(documentInteractionIndex(snapshot),revision,range)!==null;
 },
 contentOutline:value=>{
  const snapshot=contentStore.read(contentState(a),contentCheck(a,value,'document'));
  const wire=normalizedDocumentWire(snapshot),nodes=new Map(wire.nodes.map(n=>[n.id,n.content])),out=[],work=[wire.root];
  const text=id=>{const parts=[],todo=[id];let bytes=0;while(todo.length){const n=nodes.get(todo.pop()),v=n.value;let s=null;if(n.tag==='text')s=v.text;else if(n.tag==='reference')s=v.label;else if(n.tag==='hard_break')s='\n';else if(n.tag==='image')s=v.alt;else if(v?.children)for(let i=v.children.length-1;i>=0;i--)todo.push(v.children[i]);if(s!==null){bytes+=new TextEncoder().encode(s).length;if(bytes>__IFC_LIMIT_text_bytes__)fail('VALUE_REJECTED');parts.push(s);}}return parts.join('');};
  while(work.length){const id=work.pop(),n=nodes.get(id);if(n.tag==='heading'){if(out.length>=__IFC_LIMIT_list_items__)fail('VALUE_REJECTED');out.push({node:id,level:Number(n.value.level),text:text(id)});}if(n.value?.children)for(let i=n.value.children.length-1;i>=0;i--)work.push(n.value.children[i]);}
  return harden(out);
 },
"#;

pub(crate) const RANGES: &str = r#"
const documentInteractionIndexes=new WeakMap();
function documentInteractionIndex(snapshot){
 let found=documentInteractionIndexes.get(snapshot);if(found)return found;
 const wire=normalizedDocumentWire(snapshot),nodes=new Map(wire.nodes.map(n=>[n.id,n.content])),leaves=[],separators=[],offsets=new Map(),all=new Set(),lengths=new Map();let size=0;
 const walk=id=>{const n=nodes.get(id);all.add(id);if(n.tag==='text'||n.tag==='code_block'){const length=Array.from(n.value.text).length;offsets.set(id,size);lengths.set(id,length);leaves.push({id,text:n.value.text,start:size,length});size+=length;if(n.tag==='code_block'){separators.push(size);size++;}}else if(['reference','image','hard_break','horizontal_rule'].includes(n.tag)){offsets.set(id,size);lengths.set(id,1);leaves.push({id,start:size,length:1,atomic:true});size++;}else if(['paragraph','heading'].includes(n.tag)&&!n.value.children.length){offsets.set(id,size);lengths.set(id,0);leaves.push({id,start:size,length:0,empty:true});separators.push(size);size++;}else{for(const child of n.value?.children??[])walk(child);if(['paragraph','heading'].includes(n.tag)){separators.push(size);size++;}}};walk(wire.root);
 found={wire,nodes,leaves,separators,paintable:leaves.filter(leaf=>leaf.length>0),offsets,lengths,all,size};documentInteractionIndexes.set(snapshot,found);return found;
}
function documentRangeBounds(index,revision,range){
 if(!revision||utf8(revision)>__IFC_LIMIT_reader_revision_bytes__||range.revision!==revision)return null;
 const point=p=>{const n=Number(p.offset),length=index.lengths.get(p.node);return length===undefined||!Number.isSafeInteger(n)||n<0||n>length?null:index.offsets.get(p.node)+n;};
 const start=point(range.start),end=point(range.end);if(start===null||end===null||start>=end)return null;
 let low=0,high=index.paintable.length;while(low<high){const mid=(low+high)>>>1,leaf=index.paintable[mid];if(leaf.start+leaf.length<=start)low=mid+1;else high=mid;}
 return low===index.paintable.length||index.paintable[low].start>=end?null:{start,end};
}
function documentRangeText(index,start,end){
 const parts=[];let bytes=0,separator=0;
 const add=s=>{bytes+=utf8(s);if(bytes>__IFC_LIMIT_text_bytes__)return false;parts.push(s);return true;};
 for(const leaf of index.leaves){
  while(separator<index.separators.length&&index.separators[separator]<leaf.start){const at=index.separators[separator++];if(at>=start&&at<end&&!add('\n'))return null;}
  if(leaf.start>=end)break;if(leaf.start+leaf.length<=start)continue;
  const n=index.nodes.get(leaf.id);let text='';
  if(leaf.atomic){if(n.tag==='reference')text=n.value.label;else if(n.tag==='image')text=n.value.alt;else text='\n';}
  else if(leaf.text!==undefined)text=Array.from(leaf.text).slice(Math.max(0,start-leaf.start),Math.min(leaf.length,end-leaf.start)).join('');
  if(!add(text))return null;
 }
 while(separator<index.separators.length){const at=index.separators[separator++];if(at>=start&&at<end&&!add('\n'))return null;}
 return parts.join('');
}
"#;
