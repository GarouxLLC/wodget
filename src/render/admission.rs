//! Selective stale-view inspection over closed render plans. No DOM or IO effects.
pub(crate) const SOURCE: &str = r#"
function interactionPath(records,target){
 let work=0;
 const visit=(nodes,path)=>{if(path.length>__IFC_LIMIT_render_depth__)throw Error('path budget');for(const r of nodes||[]){if(++work>__IFC_LIMIT_render_inspection_work__)throw Error('tree budget');const next=[...path,r];if(r===target)return next;const found=visit(r.children,next);if(found)return found;}return null;};
 return visit(records,[]);
}
function inspectInteractionPath(path,raw,descriptors,check,editing,passive){
 if(!path)throw Error('missing owner');let budget=0,cache=new Map();
 const enter=(next,types)=>{if(!Array.isArray(next)||next.length!==types.length)throw Error('shape');raw=next;descriptors=types;cache=new Map();};
 const read=i=>{if(cache.has(i))return cache.get(i);if(++budget>__IFC_LIMIT_render_values__||!Number.isSafeInteger(i)||!descriptors[i]||typeof raw[i]!=='function')throw Error('slot');let value=raw[i]();if(descriptors[i].kind==='value')value=check(value,descriptors[i].type);cache.set(i,value);return value;};
 enter(raw,descriptors);
 for(let index=0;index<path.length;index++){
  const r=path[index],n=r.n;if(!r.live||!r.lifetime.live)throw Error('retired');
  if(n.kind==='scope'&&n.slot!==undefined){const value=read(n.slot),types=descriptors[n.slot];if(!Array.isArray(value)||value.length!==2||value[0]!==r.instancePath)throw Error('scope');enter(value[1],types.body);}
  else if(n.kind==='if'){const value=read(n.slot),types=descriptors[n.slot];if(!Array.isArray(value)||value.length!==2||typeof value[0]!=='boolean'||value[0]!==r.branch)throw Error('branch');enter(value[1],value[0]?types.yes:types.no);}
  else if(n.kind==='each'){
   const rows=read(n.slot),types=descriptors[n.slot],next=path[index+1],old=[...r.rows].find(([,group])=>group.includes(next));
   if(!old||!Array.isArray(rows)||rows.length>__IFC_LIMIT_list_items__)throw Error('rows');let selected=null;const seen=new Set();
   for(const row of rows){if(++budget>__IFC_LIMIT_render_values__||!Array.isArray(row)||row.length!==2)throw Error('row');const key=check(row[0],types.keyType);if(seen.has(key))throw Error('duplicate');seen.add(key);if(key===old[0])selected=row[1];}
   if(selected===null)throw Error('removed key');enter(selected,types.body);
  }
  else if(n.kind==='element'&&!passive){
   const attr=name=>n.dynamic[name]===undefined?n.attrs[name]:read(n.dynamic[name]),flag=name=>[true,'true'].includes(attr(name));
   if(flag('hidden')||flag('inert')||flag('disabled')||editing&&flag('readonly'))throw Error('gate');
   if(n.tag==='dialog'&&!flag('open')||n.dynamic.popover!==undefined&&!flag('popover'))throw Error('closed surface');
   if(n.tag==='details'&&!flag('open')){const next=path.slice(index+1).find(r=>r.n.kind==='element');if(next?.n.tag!=='summary')throw Error('closed details');}
  }
 }
 read.context=()=>({raw,descriptors});return read;
}
function inspectSelectionOptions(nodes,raw,descriptors,check){
 const options=new Map();let work=0;
 const visit=(nodes,raw,types,disabled,depth)=>{
  if(depth>__IFC_LIMIT_render_depth__||!Array.isArray(raw)||raw.length!==types.length)throw Error('selection shape');const cache=new Map();
  const read=i=>{if(cache.has(i))return cache.get(i);if(++work>__IFC_LIMIT_render_values__||!types[i]||typeof raw[i]!=='function')throw Error('selection budget');let v=raw[i]();if(types[i].kind==='value')v=check(v,types[i].type);cache.set(i,v);return v;};
  for(const n of nodes){if(++work>__IFC_LIMIT_render_values__)throw Error('selection budget');
   if(n.kind==='scope'&&n.slot!==undefined){const v=read(n.slot);visit(n.children,v[1],types[n.slot].body,disabled,depth+1);}
   else if(n.kind==='if'){const v=read(n.slot),t=types[n.slot];if(typeof v[0]!=='boolean')throw Error('branch');visit(v[0]?n.yes:n.no,v[1],v[0]?t.yes:t.no,disabled,depth+1);}
   else if(n.kind==='each'){const rows=read(n.slot),t=types[n.slot],seen=new Set();if(!Array.isArray(rows)||rows.length>__IFC_LIMIT_list_items__)throw Error('rows');for(const row of rows){const key=check(row[0],t.keyType);if(seen.has(key))throw Error('duplicate row');seen.add(key);visit(n.body,row[1],t.body,disabled,depth+1);}}
   else if(n.kind==='element'){
    const attr=name=>n.dynamic[name]===undefined?n.attrs[name]:read(n.dynamic[name]),blocked=disabled||['disabled','hidden','inert'].some(name=>[true,'true'].includes(attr(name)));
    if(n.tag==='option'){const key=attr('value');if(options.has(key))throw Error('duplicate option');options.set(key,!blocked);}
    else if(n.children)visit(n.children,raw,types,blocked,depth+1);
   }else if(n.children)visit(n.children,raw,types,disabled,depth+1);
  }
 };
 visit(nodes,raw,descriptors,false,0);return options;
}
function inspectHostInputs(nodes,raw,descriptors,check,wanted){
 let work=0;const result=[];
 const visit=(nodes,raw,types,depth)=>{
  if(depth>__IFC_LIMIT_render_depth__||!Array.isArray(raw)||raw.length!==types.length)throw Error('host inspection shape');const cache=new Map();
  const read=i=>{if(cache.has(i))return cache.get(i);if(++work>__IFC_LIMIT_render_inspection_work__||!types[i]||typeof raw[i]!=='function')throw Error('host inspection budget');const value=raw[i]();cache.set(i,value);return value;};
  for(const n of nodes){if(++work>__IFC_LIMIT_render_inspection_work__)throw Error('host inspection budget');
   if(n.kind==='host'&&wanted(n.operation))result.push(check(read(n.slot),types[n.slot].type));
   else if(n.kind==='scope'&&n.slot!==undefined){const v=read(n.slot);if(!Array.isArray(v)||v.length!==2)throw Error('scope');visit(n.children,v[1],types[n.slot].body,depth+1);}
   else if(n.kind==='if'){const v=read(n.slot),t=types[n.slot];if(!Array.isArray(v)||v.length!==2||typeof v[0]!=='boolean')throw Error('branch');visit(v[0]?n.yes:n.no,v[1],v[0]?t.yes:t.no,depth+1);}
   else if(n.kind==='each'){const rows=read(n.slot),t=types[n.slot],seen=new Set();if(!Array.isArray(rows)||rows.length>__IFC_LIMIT_list_items__)throw Error('rows');for(const row of rows){if(!Array.isArray(row)||row.length!==2)throw Error('row');const key=check(row[0],t.keyType);if(seen.has(key))throw Error('duplicate');seen.add(key);visit(n.body,row[1],t.body,depth+1);}}
   else if(n.children)visit(n.children,raw,types,depth+1);
  }
 };
 visit(nodes,raw,descriptors,0);return result;
}
"#;
