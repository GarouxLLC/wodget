//! Owned semantic document presentation; it consumes admitted immutable values.
use super::service_contracts::fields;
use crate::{Diagnostic, ast::*, providers::Binding};

pub(crate) const PARTS: &[&str] = &[
    "root",
    "paragraph",
    "heading",
    "list",
    "table",
    "cell",
    "code",
    "image",
    "reference",
    "selection",
];

pub(crate) fn registered(binding: &Binding, kind: OperationKind) -> bool {
    binding.transport == crate::providers::Transport::Host
        && binding.adapter.as_deref() == Some("document_reader")
        && kind == OperationKind::View
        && binding.path.is_empty()
}
pub(crate) fn admit(p: &Program, op: &Operation, binding: &Binding) -> Result<Binding, Diagnostic> {
    let valid = || -> Option<()> {
        let input = fields(p, &op.input)?;
        if input.len() != 5
            || input.get("document") != Some(&Type::Document)
            || input.get("interactive") != Some(&Type::Bool)
        {
            return None;
        }
        let styles = fields(p, input.get("style")?)?;
        if styles.len() != PARTS.len()
            || !PARTS
                .iter()
                .all(|key| styles.get(*key) == Some(&Type::Text))
        {
            return None;
        }
        for (name, asset) in [("images", true), ("references", false)] {
            let Type::List(ty) = input.get(name)? else {
                return None;
            };
            let entry = fields(p, ty)?;
            if entry.len() != if asset { 2 } else { 3 }
                || entry.get("key") != Some(&Type::Text)
                || (!asset && entry.get("enabled") != Some(&Type::Bool))
                || entry.get(if asset { "image" } else { "label" })
                    != Some(&if asset {
                        Type::Asset(crate::assets::bundle::AssetKind::Image)
                    } else {
                        Type::Text
                    })
            {
                return None;
            }
        }
        let Type::Record(name) = &op.output else {
            return None;
        };
        let union = p.unions.iter().find(|u| &u.name == name)?;
        if union.variants.len() != 4 {
            return None;
        }
        for (tag, field, ty) in [
            ("Ready", "nodes", Type::Number),
            ("ReferenceActivated", "key", Type::Text),
            ("LinkActivated", "href", Type::Text),
            ("MediaFailed", "key", Type::Text),
        ] {
            let payload = union
                .variants
                .iter()
                .find(|(name, _)| name == tag)?
                .1
                .as_ref()?;
            let payload = fields(p, payload)?;
            if payload.len() != 1 || payload.get(field) != Some(&ty) {
                return None;
            }
        }
        Some(())
    };
    if !p.native_profile
        || !registered(binding, op.kind)
        || binding.configuration.is_some()
        || valid().is_none()
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "document_reader requires the UIX-07 reader input/event contract and no configuration",
            0,
            0,
        ));
    }
    Ok(binding.clone())
}

pub(crate) const SOURCE: &str = r#"
const documentParts=['root','paragraph','heading','list','table','cell','code','image','reference','selection'];
function documentReaderInput(a,v,kind='document'){
 const snapshot=contentStore.read(contentState(a),contentCheck(a,v.document,kind));
 for(const part of documentParts){const name=v.style[part];if(name!==''&&(!/^[A-Za-z_][A-Za-z0-9_-]{0,127}$/.test(name)||/^(lab-|ifc-)/.test(name)))fail('DOCUMENT_STYLE');}
 for(const list of [v.images,v.references]){const keys=new Set();for(const row of list){if(utf8(row.key)>__IFC_LIMIT_document_key_bytes__||keys.has(row.key))fail('DOCUMENT_RESOLUTION');keys.add(row.key);}}
 for(const image of v.images)typed(image.image,{asset:'image'});
 for(const node of normalizedDocumentWire(snapshot).nodes)if(node.content.tag==='text')for(const mark of node.content.value.marks)if(mark.tag==='link'&&!documentLinkPolicy(a).resolve(mark.value))fail('DOCUMENT_LINK_POLICY');
 return snapshot;
}
function validateDocumentReaders(a,nodes,values,budget={count:0,total:0}){let count=budget.count,total=budget.total;
 function walk(ns,v){for(const n of ns){
  if(n.kind==='host'&&program.providers[n.operation]?.adapter==='document_reader'){const snapshot=documentReaderInput(a,v[n.slot]);if(++budget.count>__IFC_LIMIT_reader_instances__||(budget.total+=snapshot.node_count)>__IFC_LIMIT_reader_nodes__)fail('DOCUMENT_READER_LIMIT');count=budget.count;total=budget.total;}
  else if(n.kind==='if'){const [branch,child]=v[n.slot];walk(branch?n.yes:n.no,child);}
  else if(n.kind==='each'){for(const [,child]of v[n.slot])walk(n.body,child);}
  else if(n.kind==='scope'||n.kind==='fragment')walk(n.children,n.slot===undefined?v:v[n.slot][1]);
  else if(n.kind==='element')walk(n.children,v);
 }}walk(nodes,values);
}
hostAdapters.document_reader={validate(v,{actor}){documentReaderInput(actor,v);},create(root,emit,{actor,readCurrent}){
 let active=false,disposed=false,revision=0,current=null,images=[],links=[],events=new AbortController(),pending=[],inflight=null,wake=0;const holder={};
 const live=epoch=>!disposed&&active&&actor.live&&root.isConnected&&revision===epoch;
 const currentInput=epoch=>{try{return live(epoch)&&!actor.rendering&&contentKey(actor,readCurrent())===contentKey(actor,current);}catch{return false;}};
 const available=()=>!nativeBlocked(root)&&visibleOwner(root)&&(!modalStack.at(-1)||modalStack.at(-1).el.contains(root));
 const deliver=(tag,value,epoch)=>{if(currentInput(epoch)&&available())return emit({tag,value});return false;};
 const drain=()=>{
  if(inflight||!pending.length||!currentInput(revision)||!available())return;
  const item=pending[0],attempt={epoch:revision,wake};inflight=attempt;
  const admitted=()=>{if(currentInput(attempt.epoch)&&pending[0]===item){attempt.admitted=true;pending.shift();}};
  const valid=()=>currentInput(attempt.epoch)&&available()&&(pending[0]===item||attempt.admitted);
  Promise.resolve(emit(item,{current:valid,admitted})).finally(()=>{if(inflight!==attempt)return;inflight=null;if(pending.length&&(attempt.admitted||wake!==attempt.wake))queueMicrotask(drain);});
 };
 const enqueue=(tag,value,epoch)=>{if(live(epoch)){pending.push({tag,value});drain();}};
 const activate=()=>{const epoch=revision;queueMicrotask(()=>{
  if(!currentInput(epoch)||!current)return;
  for(const [image,symbol,key]of images){const asset=program.assets[symbol];image.src=new URL(asset.path,assetBase).href;image.decode().catch(()=>{if(live(epoch)&&image.isConnected){const fallback=document.createElement('span');fallback.className=current.style.image;fallback.textContent=image.alt||'Image unavailable';fallback.setAttribute('role','img');fallback.setAttribute('aria-label',image.alt||'Image unavailable');image.replaceWith(fallback);enqueue('MediaFailed',{key},epoch);}});}
  enqueue('Ready',{nodes:contentStore.read(contentState(actor),current.document).node_count},epoch);
 });};
 return {update(v){
  const snapshot=documentReaderInput(actor,v),wire=normalizedDocumentWire(snapshot),nodes=new Map(wire.nodes.map(n=>[n.id,n.content]));
  const imageTable=new Map(v.images.map(x=>[x.key,x.image])),referenceTable=new Map(v.references.map(x=>[x.key,x]));
  const fragment=document.createDocumentFragment(),nextImages=[],nextLinks=[],nextEvents=new AbortController(),epoch=revision+1,temporary={};contentRetain(actor,temporary,v);
  const part=(tag,name)=>{const el=document.createElement(tag);if(v.style[name])el.className=v.style[name];return el;};
  function render(id){const node=nodes.get(id),p=node.value,tag=node.tag;let el;
   if(tag==='text'){
    let text=document.createTextNode(p.text);
    for(const mark of [...p.marks].reverse()){
     if(mark.tag==='link'){
      const link=documentLinkPolicy(actor).resolve(mark.value);if(!link)fail('DOCUMENT_LINK_POLICY');
      const anchor=part(v.interactive?'a':'span','selection');anchor.append(text);
      if(v.interactive){anchor.href=link.href;nextLinks.push(anchor);
       const permit=()=>currentInput(epoch)&&!actor.degraded&&available(),virtualRoute=typeof pnVirtualNavigation!=='undefined'&&pnVirtualNavigation&&link.op.provider.adapter!=='external_open';
       anchor.addEventListener('auxclick',event=>{if(virtualRoute||!permit())event.preventDefault();},{signal:nextEvents.signal});
       anchor.addEventListener('contextmenu',event=>{if(virtualRoute)event.preventDefault();},{signal:nextEvents.signal});
       anchor.addEventListener('click',event=>{
        if(!permit()){event.preventDefault();return;}
        if(event.button!==0||event.altKey||event.ctrlKey||event.metaKey||event.shiftKey){if(virtualRoute)event.preventDefault();return;}
        event.preventDefault();deliver('LinkActivated',{href:link.href},epoch);
        if(!permit())return;
        browserRequest(link.op,link.argument,nextEvents.signal,null,undefined,undefined,permit).catch(()=>{if(currentInput(epoch))setStatus(actor,'Rejected: DOCUMENT_LINK');});
       },{signal:nextEvents.signal});
      }text=anchor;continue;
     }
     const wrapper=part(({strong:'strong',emphasis:'em',strike:'s',code:'code'})[mark.tag],mark.tag==='code'?'code':'selection');wrapper.append(text);text=wrapper;
    }return text;
   }
   if(tag==='hard_break')return document.createElement('br');
   if(tag==='horizontal_rule')return document.createElement('hr');
   if(tag==='code_block'){el=part('pre','code');const code=document.createElement('code');code.textContent=p.text;el.append(code);return el;}
   if(tag==='image'){
    const symbol=imageTable.get(p.resource_key);if(symbol){el=part('img','image');el.alt=p.alt;nextImages.push([el,symbol,p.resource_key]);}
    else{el=part('span','image');el.textContent=p.alt||'Image unavailable';el.setAttribute('role','img');el.setAttribute('aria-label',p.alt||'Image unavailable');}return el;
   }
   if(tag==='reference'){
    const resolved=referenceTable.get(p.reference_key);el=part(v.interactive&&resolved?.enabled?'button':'span','reference');el.textContent=resolved?.label??p.label;
    if(el.tagName==='BUTTON'){el.type='button';el.addEventListener('click',()=>deliver('ReferenceActivated',{key:p.reference_key},epoch),{signal:nextEvents.signal});}return el;
   }
   const html=({document:'div',paragraph:'p',heading:'h'+p?.level,blockquote:'blockquote',bullet_list:'ul',ordered_list:'ol',task_list:'ul',list_item:'li',task_item:'li',table:'table',table_row:'tr',table_cell:p?.header?'th':'td'})[tag];
   const style=tag==='document'?'root':tag==='paragraph'?'paragraph':tag==='heading'?'heading':tag==='table'?'table':tag==='table_cell'?'cell':'list';
   el=part(html,style);if(tag==='paragraph'||tag==='heading')el.style.whiteSpace='pre-wrap';if(tag==='ordered_list')el.start=p.start;if(tag==='table_cell'&&p.header)el.scope='col';
   if(tag==='task_item'){const marker=document.createElement('span');marker.textContent=p.checked?'☑ ':'☐ ';marker.setAttribute('aria-label',p.checked?'Completed':'Not completed');el.append(marker);}
   if(tag==='table'){const head=document.createElement('thead'),body=document.createElement('tbody');p.children.forEach((child,index)=>(index===0?head:body).append(render(child)));el.append(head,body);}
   else for(const child of p.children)el.append(render(child));return el;
  }
  try{fragment.append(render(wire.root));if(disposed)fail('DOCUMENT_OWNER');root.replaceChildren(fragment);for(const anchor of links)anchor.removeAttribute('href');links=nextLinks;events.abort();for(const [image]of images)image.removeAttribute('src');events=nextEvents;images=nextImages;current=v;revision=epoch;pending=[];inflight=null;contentTransfer(actor,temporary,holder);if(active)activate();}
  catch(error){nextEvents.abort();throw error;}finally{contentRelease(actor,temporary);}
 },activate(){if(disposed||active)return;active=true;activate();},retry(){wake++;queueMicrotask(drain);},dispose(){disposed=true;active=false;revision++;pending=[];inflight=null;for(const anchor of links)anchor.removeAttribute('href');links=[];events.abort();for(const [image]of images)image.removeAttribute('src');images=[];current=null;contentRelease(actor,holder);}};
}};
"#;
