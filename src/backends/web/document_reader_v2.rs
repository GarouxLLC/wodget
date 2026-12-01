//! Versioned document interaction without ambient DOM values in author code.
use super::service_contracts::fields;
use crate::{Diagnostic, ast::*, providers::Binding};

pub(crate) fn registered(binding: &Binding, kind: OperationKind) -> bool {
    binding.transport == crate::providers::Transport::Host
        && binding.adapter.as_deref() == Some("document_reader_v2")
        && kind == OperationKind::View
        && binding.path.is_empty()
}
fn position(p: &Program, ty: &Type) -> Option<()> {
    let f = fields(p, ty)?;
    (f.len() == 2 && f.get("node") == Some(&Type::Text) && f.get("offset") == Some(&Type::Number))
        .then_some(())
}
fn range(p: &Program, ty: &Type) -> Option<()> {
    let f = fields(p, ty)?;
    if f.len() != 3 || f.get("revision") != Some(&Type::Text) || f.get("start") != f.get("end") {
        return None;
    }
    position(p, f.get("start")?)
}
pub(crate) fn admit(p: &Program, op: &Operation, binding: &Binding) -> Result<Binding, Diagnostic> {
    let valid = || -> Option<()> {
        let input = fields(p, &op.input)?;
        if input.len() != 8
            || input.get("document") != Some(&Type::Document)
            || input.get("interactive") != Some(&Type::Bool)
            || input.get("revision") != Some(&Type::Text)
        {
            return None;
        }
        let style = fields(p, input.get("style")?)?;
        if style.len() != super::document_reader::PARTS.len()
            || !super::document_reader::PARTS
                .iter()
                .all(|s| style.get(*s) == Some(&Type::Text))
        {
            return None;
        }
        for (name, asset) in [("images", true), ("references", false)] {
            let Type::List(ty) = input.get(name)? else {
                return None;
            };
            let f = fields(p, ty)?;
            if f.len() != if asset { 2 } else { 3 }
                || f.get("key") != Some(&Type::Text)
                || (!asset && f.get("enabled") != Some(&Type::Bool))
                || f.get(if asset { "image" } else { "label" })
                    != Some(&if asset {
                        Type::Asset(crate::assets::bundle::AssetKind::Image)
                    } else {
                        Type::Text
                    })
            {
                return None;
            }
        }
        let Type::List(decoration) = input.get("decorations")? else {
            return None;
        };
        let decoration = fields(p, decoration)?;
        if decoration.len() != 3
            || decoration.get("key") != Some(&Type::Text)
            || decoration.get("class") != Some(&Type::Text)
        {
            return None;
        }
        let range_type = decoration.get("range")?;
        range(p, range_type)?;
        let Type::Option(scroll) = input.get("scroll")? else {
            return None;
        };
        let scroll = fields(p, scroll)?;
        if scroll.len() != 3
            || !["revision", "node", "request"]
                .iter()
                .all(|f| scroll.get(*f) == Some(&Type::Text))
        {
            return None;
        }
        let Type::Record(name) = &op.output else {
            return None;
        };
        let union = p.unions.iter().find(|u| &u.name == name)?;
        if union.variants.len() != 8 {
            return None;
        }
        for (tag, expected) in [
            (
                "Ready",
                vec![("nodes", Type::Number), ("revision", Type::Text)],
            ),
            ("ReferenceActivated", vec![("key", Type::Text)]),
            ("LinkActivated", vec![("href", Type::Text)]),
            ("MediaFailed", vec![("key", Type::Text)]),
            (
                "SelectionChanged",
                vec![
                    ("range", range_type.clone()),
                    ("text", Type::Option(Box::new(Type::Text))),
                ],
            ),
            ("SelectionCleared", vec![("revision", Type::Text)]),
            (
                "SelectionRejected",
                vec![("revision", Type::Text), ("reason", Type::Text)],
            ),
            (
                "DecorationActivated",
                vec![("key", Type::Text), ("range", range_type.clone())],
            ),
        ] {
            let ty = union
                .variants
                .iter()
                .find(|(name, _)| name == tag)?
                .1
                .as_ref()?;
            let f = fields(p, ty)?;
            if f.len() != expected.len()
                || !expected.iter().all(|(name, ty)| f.get(*name) == Some(ty))
            {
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
            "document_reader_v2 requires the versioned document range, decoration and selection contract and no configuration",
            0,
            0,
        ));
    }
    Ok(binding.clone())
}

/// Hooks exist only in bundles which opt into v2. Legacy-only bundles keep the
/// exact v1 renderer, editor, and shared runtime bytes.
pub(crate) fn extend(source: String) -> String {
    let edits = [
        (
            "image.replaceWith(fallback);enqueue('MediaFailed'",
            "documentInteraction?.imageFallback(image,fallback);image.replaceWith(fallback);enqueue('MediaFailed'",
        ),
        (
            "   const next=contentKey(a,v[n.slot]);",
            "   r.adapter.prepare?.(v[n.slot]);\n   const next=contentKey(a,v[n.slot]);",
        ),
        (
            "create(root,emit,{actor,readCurrent}){\n let active=false,disposed=false,revision=0,current=null,images=[]",
            "create(root,emit,{actor,readCurrent,documentInteraction}){\n let active=false,disposed=false,revision=0,current=null,images=[]",
        ),
        (
            "  function render(id){const node=nodes.get(id)",
            "  function render(id){const el=renderNode(id);documentInteraction?.node(id,el);return el;}\n  function renderNode(id){const node=nodes.get(id)",
        ),
        (
            "let text=document.createTextNode(p.text);\n    for(const mark",
            "let text=document.createTextNode(p.text);text=documentInteraction?.text(id,text)??text;\n    for(const mark",
        ),
        (
            "const code=document.createElement('code');code.textContent=p.text;el.append(code);return el;",
            "const code=document.createElement('code'),text=document.createTextNode(p.text);code.append(documentInteraction?.text(id,text)??text);el.append(code);return el;",
        ),
        (
            "try{fragment.append(render(wire.root));if(disposed)",
            "try{fragment.append(render(wire.root));documentInteraction?.prepare(fragment);if(disposed)",
        ),
        (
            "walk(nodes,values);\n}\nhostAdapters.document_reader=",
            "walk(nodes,values);validateDocumentReaderV2Plan(a,nodes,values,count,total);\n}\nhostAdapters.document_reader=",
        ),
    ];
    let mut source=source.replacen("return live(epoch)&&!actor.rendering&&contentKey(actor,readCurrent())===contentKey(actor,current);", "return live(epoch)&&!actor.rendering&&(!documentInteraction||documentInteraction.available())&&contentKey(actor,readCurrent())===contentKey(actor,current);", 1);
    for (from, to) in edits {
        assert_eq!(
            source.matches(from).count(),
            1,
            "reader v2 extension point changed: {from}"
        );
        source = source.replacen(from, to, 1);
    }
    // Reuse the editor's exact scalar conversions, with a shared definition in
    // v2 bundles. Their legacy emitted spelling remains unchanged otherwise.
    let mut helpers = String::new();
    for (name, target) in [
        ("scalarOffset", "documentScalarOffset"),
        ("domOffset", "documentDomOffset"),
    ] {
        let start = format!(" const {name}=");
        let at = source.find(&start).expect("editor position helper");
        let end = at + source[at..].find('\n').expect("position helper line");
        let definition = source[at + start.len()..end]
            .trim_end_matches(';')
            .to_owned();
        source.replace_range(at..end, &format!(" const {name}={target};"));
        helpers.push_str(&format!("const {target}={definition};\n"));
    }
    let source = source.replacen(
        "'UIX-07.reader','UIX-07.editor'",
        "'UIX-07.reader','UIX-07.reader.v2','UIX-07.editor'",
        1,
    );
    assert_eq!(
        source.matches("function createDocumentEditorDom(").count(),
        1
    );
    source.replacen(
        "function createDocumentEditorDom(",
        &format!("{helpers}\n{SOURCE}\nfunction createDocumentEditorDom("),
        1,
    )
}

pub(crate) const SOURCE: &str = r#"
// Reader v2 operates only on actor-owned admitted snapshots. No DOM object is
// delivered to author callbacks; offsets are Unicode scalar positions.
function documentInteractionClass(value){return value===''||/^[A-Za-z_][A-Za-z0-9_-]{0,127}$/.test(value)&&!/^(lab-|ifc-)/.test(value);}
function documentInteractionPlan(actor,v){
 const snapshot=documentReaderInput(actor,v),index=documentInteractionIndex(snapshot);
 if(!v.revision||utf8(v.revision)>__IFC_LIMIT_reader_revision_bytes__||v.decorations.length>__IFC_LIMIT_list_items__)fail('VALUE_REJECTED');
 const keys=new Set(),decorations=v.decorations.map(d=>{if(!d.key||utf8(d.key)>__IFC_LIMIT_reader_revision_bytes__||keys.has(d.key)||!documentInteractionClass(d.class))fail('VALUE_REJECTED');keys.add(d.key);const bounds=documentRangeBounds(index,v.revision,d.range);if(!bounds)fail('VALUE_REJECTED');return {...d,...bounds};});
 if(v.scroll&&(!v.scroll.request||utf8(v.scroll.request)>__IFC_LIMIT_reader_revision_bytes__||v.scroll.revision!==v.revision||!index.all.has(v.scroll.node)))fail('VALUE_REJECTED');
 return {snapshot,index,decorations};
}
function validateDocumentReaderV2Plan(actor,nodes,values,count=0,total=0){function walk(ns,v){for(const n of ns){if(n.kind==='host'&&program.providers[n.operation]?.adapter==='document_reader_v2'){const plan=documentInteractionPlan(actor,v[n.slot]);if(++count>__IFC_LIMIT_reader_instances__||(total+=plan.snapshot.node_count)>__IFC_LIMIT_reader_nodes__)fail('DOCUMENT_READER_LIMIT');}else if(n.kind==='if'){const [branch,child]=v[n.slot];walk(branch?n.yes:n.no,child);}else if(n.kind==='each'){for(const [,child]of v[n.slot])walk(n.body,child);}else if(n.kind==='scope'||n.kind==='fragment')walk(n.children,n.slot===undefined?v:v[n.slot][1]);else if(n.kind==='element')walk(n.children,v);}}walk(nodes,values);}
function documentReaderV2Base(v){return {document:v.document,images:v.images,references:v.references,style:v.style,interactive:v.interactive};}
hostAdapters.document_reader_v2={validate(v,{actor}){documentInteractionPlan(actor,v);},create(root,emit,{actor,readCurrent}){
 let current=null,plan=null,active=false,disposed=false,generation=0,lastSelection=null,lastScroll=null,baseSignature=null,maps=null,nextMaps=null,lifecycle=[],lifecycleFlight=null,selectionSuspended=false,pointerSelection=null,pointerGesture=null,suppressPointerClick=false;
 const revisions=new Map(),holder={},events=new AbortController();
 const available=()=>active&&!disposed&&actor.live&&!actor.degraded&&!actor.rendering&&root.isConnected&&!nativeBlocked(root)&&visibleOwner(root)&&(!modalStack.at(-1)||modalStack.at(-1).el.contains(root));
 const fresh=epoch=>{try{return epoch===generation&&!disposed&&actor.live&&current&&contentKey(actor,readCurrent())===contentKey(actor,current);}catch{return false;}};const valid=epoch=>available()&&fresh(epoch);
 function drainLifecycle(){if(lifecycleFlight||!lifecycle.length||!valid(generation))return;const item=lifecycle[0],attempt={};lifecycleFlight=attempt;const current=()=>valid(item.epoch)&&(lifecycle[0]===item||attempt.admitted);Promise.resolve(emit({tag:item.tag,value:item.value},{current,admitted:()=>{if(current()&&lifecycle[0]===item){attempt.admitted=true;lifecycle.shift();if(item.tag==='SelectionCleared')selectionSuspended=false;}}})).finally(()=>{if(attempt.admitted&&item.tag==='SelectionCleared')queueMicrotask(selected);if(lifecycleFlight!==attempt)return;lifecycleFlight=null;if(attempt.admitted)queueMicrotask(drainLifecycle);});}
 const deliver=(tag,value)=>{const epoch=generation;if(valid(epoch))return emit({tag,value},{current:()=>valid(epoch)});return false;};
 const edge=(node,last)=>{const point=maps?.positions.get(node);if(point?.boundary)return point.boundary;if(point)return {node:point.id,offset:point.empty?0:point.atomic?(last?1:0):point.start+(last?Array.from(node.data).length:0)};const children=[...node.childNodes];if(last)children.reverse();for(const child of children){const p=edge(child,last);if(p)return p;}return null;};
 const position=(node,offset)=>{if(!maps||node!==root&&!root.contains(node))throw Error('selection');if(node.nodeType===Node.TEXT_NODE){const p=maps.positions.get(node);if(p?.boundary)return p.boundary;if(p)return {node:p.id,offset:p.start+documentScalarOffset(node.data,offset)};for(let parent=node.parentNode;parent&&parent!==root;parent=parent.parentNode){const atom=maps.positions.get(parent);if(atom?.atomic){if(offset!==0&&offset!==node.data.length)throw Error('selection');return {node:atom.id,offset:offset===0?0:1};}}throw Error('selection');}if(!Number.isInteger(offset)||offset<0||offset>node.childNodes.length)throw Error('selection');const own=maps.positions.get(node);if(own?.boundary)return own.boundary;if(own?.atomic||own?.empty)return {node:own.id,offset:own.empty?0:offset?1:0};const p=offset<node.childNodes.length?edge(node.childNodes[offset],false):offset?edge(node.childNodes[offset-1],true):null;if(!p)throw Error('selection');return p;};
 const absolute=p=>plan.index.offsets.get(p.node)+Number(p.offset);
 function capture(){const selected=document.getSelection();if(!selected?.anchorNode||!selected.focusNode)return null;try{return {anchor:position(selected.anchorNode,selected.anchorOffset),focus:position(selected.focusNode,selected.focusOffset),collapsed:selected.isCollapsed};}catch{return !selected.isCollapsed&&root.contains(selected.anchorNode)&&root.contains(selected.focusNode)?{unsupported:true}:null;}}
 function restore(selection){if(!selection||selection.unsupported||!maps||!active)return;const resolve=p=>{const parts=maps.segments.get(p.node);if(!parts){const el=maps.elements.get(p.node),point=el&&maps.positions.get(el);if(point?.empty)return [el,0];if(point?.atomic){const parent=el.parentNode;return [parent,[...parent.childNodes].indexOf(el)+(Number(p.offset)?1:0)];}throw Error('selection');}const offset=Number(p.offset);for(const part of parts){const end=part.start+Array.from(part.node.data).length;if(offset>=part.start&&offset<=end)return [part.node,documentDomOffset(part.node.data,offset-part.start)];}throw Error('selection');};try{const [a,ai]=resolve(selection.anchor),[f,fi]=resolve(selection.focus);document.getSelection().setBaseAndExtent(a,ai,f,fi);}catch{/* A retired range is never restored into a different document. */}}
 function selected(){if(!current?.interactive||!valid(generation)||selectionSuspended)return;const selected=capture();if(selected?.unsupported||selected&&!selected.collapsed&&absolute(selected.anchor)===absolute(selected.focus)){lastSelection=null;deliver('SelectionRejected',{revision:current.revision,reason:'unsupported_position'});return;}if(!selected||selected.collapsed){if(lastSelection!==null){lastSelection=null;deliver('SelectionCleared',{revision:current.revision});}return;}const forward=absolute(selected.anchor)<=absolute(selected.focus),range={revision:current.revision,start:forward?selected.anchor:selected.focus,end:forward?selected.focus:selected.anchor},text=documentRangeText(plan.index,absolute(range.start),absolute(range.end)),signature=JSON.stringify([range,text]);if(signature===lastSelection)return;lastSelection=signature;deliver('SelectionChanged',{range,text});}
 const selectionTask=()=>queueMicrotask(selected);
 const selectionIdentity=()=>{const value=capture();return value&&!value.collapsed?JSON.stringify(value):null;};
 root.addEventListener('pointerdown',event=>{if(event.button!==0||!event.isPrimary||pointerGesture&&pointerGesture.id!==event.pointerId)return;pointerSelection=selectionIdentity();pointerGesture={id:event.pointerId,x:event.clientX,y:event.clientY,moved:false};suppressPointerClick=false;},{signal:events.signal});
 document.addEventListener('pointermove',event=>{if(pointerGesture?.id===event.pointerId&&(Math.abs(event.clientX-pointerGesture.x)>=3||Math.abs(event.clientY-pointerGesture.y)>=3))pointerGesture.moved=true;},{signal:events.signal});
 document.addEventListener('pointercancel',event=>{if(pointerGesture?.id!==event.pointerId)return;pointerGesture=null;pointerSelection=null;suppressPointerClick=true;},{signal:events.signal});
 document.addEventListener('pointerup',event=>{const next=selectionIdentity();if(pointerGesture?.id===event.pointerId){suppressPointerClick=pointerGesture.moved||next!==null&&next!==pointerSelection;pointerGesture=null;pointerSelection=null;}else if(!pointerGesture&&event.isPrimary!==false){suppressPointerClick=suppressPointerClick||next!==null;}selectionTask();},{signal:events.signal});root.addEventListener('keyup',selectionTask,{signal:events.signal});
 document.addEventListener('selectionchange',()=>{if(lastSelection!==null&&!capture())selectionTask();},{signal:events.signal});
 function activateDecoration(event){if(event.type==='click'&&event.detail!==0&&suppressPointerClick){suppressPointerClick=false;return;}if(!current?.interactive||!valid(generation)||event.type==='keydown'&&!['Enter',' '].includes(event.key))return;let el=event.target;while(el&&el!==root){const key=maps.decorationKeys.get(el);if(key){if(event.type==='keydown')event.preventDefault();const d=plan.decorations.find(d=>d.key===key);if(d)deliver('DecorationActivated',{key,range:d.range});return;}el=el.parentNode;}}
 root.addEventListener('click',activateDecoration,{signal:events.signal});root.addEventListener('keydown',activateDecoration,{signal:events.signal});
 function decorate(target,recipe){
  // A sweep indexes starts/ends once. Each changed text leaf is replaced at most
  // once, regardless of the number of overlapping ranges. First input wins
  // style and activation. Other overlapping keys remain application-owned.
  const boundaries=[];recipe.decorations.forEach((d,i)=>{boundaries.push({at:d.start,i,on:true},{at:d.end,i,on:false});});boundaries.sort((a,b)=>a.at-b.at||Number(a.on)-Number(b.on)||a.i-b.i);
  let cursor=0,firstRange=null;const activeRanges=new Set();const change=b=>{if(b.on){activeRanges.add(b.i);if(firstRange===null||b.i<firstRange)firstRange=b.i;}else{activeRanges.delete(b.i);if(firstRange===b.i)firstRange=activeRanges.size?Math.min(...activeRanges):null;}};
  for(const leaf of recipe.index.leaves){const owner=target.textOwners.get(leaf.id);while(cursor<boundaries.length&&boundaries[cursor].at<=leaf.start){const b=boundaries[cursor++];change(b);}if(!owner){const el=target.elements.get(leaf.id);if(el){if(!target.atomicClasses.has(leaf.id))target.atomicClasses.set(leaf.id,{class:el.className,role:el.getAttribute('role'),label:el.getAttribute('aria-label'),tab:el.getAttribute('tabindex')});const original=target.atomicClasses.get(leaf.id),d=firstRange===null?null:recipe.decorations[firstRange];el.className=[original.class,d?.class??''].filter(Boolean).join(' ');for(const [name,value]of [['role',original.role],['aria-label',original.label],['tabindex',original.tab]]){if(value===null)el.removeAttribute(name);else el.setAttribute(name,value);}target.decorationKeys.delete(el);if(d&&leaf.atomic&&current?.interactive&&!el.closest('a,button')){target.decorationKeys.set(el,d.key);}}continue;}let at=leaf.start;const runs=[];
   while(at<leaf.start+leaf.length){const end=Math.min(leaf.start+leaf.length,boundaries[cursor]?.at??Infinity),first=firstRange;if(end>at)runs.push({start:at-leaf.start,end:end-leaf.start,first});at=end;while(cursor<boundaries.length&&boundaries[cursor].at===at){const b=boundaries[cursor++];change(b);}}
   const signature=JSON.stringify(runs.map(r=>[r.start,r.end,r.first===null?null:recipe.decorations[r.first].key,current?.interactive]));if(target.signatures.get(leaf.id)===signature)continue;
   const chars=Array.from(leaf.text),fragment=document.createDocumentFragment(),segments=[];
   for(const run of runs){const text=document.createTextNode(chars.slice(run.start,run.end).join(''));target.positions.set(text,{id:leaf.id,start:run.start});segments.push({node:text,start:run.start});if(run.first!==null){const span=document.createElement('span'),first=recipe.decorations[run.first];if(first.class)span.className=first.class;target.paintKeys.set(span,first.key);span.append(text);if(current?.interactive&&!owner.closest('a,button')){target.decorationKeys.set(span,first.key);}fragment.append(span);}else fragment.append(text);}
   if(!runs.length){const text=document.createTextNode('');fragment.append(text);target.positions.set(text,{id:leaf.id,start:0});segments.push({node:text,start:0});}
   owner.replaceChildren(fragment);target.segments.set(leaf.id,segments);target.signatures.set(leaf.id,signature);
  }
  // One keyboard representative per logical annotation. Class-only changes
  // update existing spans, retaining both native focus and text selection.
  const representatives=new Set(),classes=new Map(recipe.decorations.map(d=>[d.key,d.class]));
  const visit=(el,atomic=false)=>{const paint=target.paintKeys.get(el);if(paint!==undefined)el.className=classes.get(paint)||'';const key=target.decorationKeys.get(el);if(!key)return;
   if(['BR','HR'].includes(el.tagName))return;
   const first=!representatives.has(key);if(first)representatives.add(key);
   if(first){el.tabIndex=0;el.setAttribute('role','button');if(!el.textContent)el.setAttribute('aria-label',el.getAttribute('alt')||'Open decoration');}
   else{el.removeAttribute('tabindex');if(!atomic)el.removeAttribute('role');}
  };
  for(const leaf of recipe.index.leaves){const owner=target.textOwners.get(leaf.id);if(owner){for(const el of owner.children)visit(el);}else{const el=target.elements.get(leaf.id);if(el)visit(el,true);}}
 }
 const hooks={available:()=>fresh(generation),imageFallback(image,fallback){const id=maps?.elementIds.get(image);if(id){fallback.className=image.className;maps.elements.set(id,fallback);maps.elementIds.set(fallback,id);maps.positions.set(fallback,{id,atomic:true});maps.atomicClasses.set(id,{class:current.style.image,role:fallback.getAttribute('role'),label:fallback.getAttribute('aria-label'),tab:null});decorate(maps,plan);}},node(id,el){nextMaps.elements.set(id,el);nextMaps.elementIds.set(el,id);const node=plan.index.nodes.get(id);if(['image','reference','hard_break','horizontal_rule'].includes(node.tag))nextMaps.positions.set(el,{id,atomic:true});else if(['paragraph','heading'].includes(node.tag)&&!node.value.children.length)nextMaps.positions.set(el,{id,empty:true});},text(id,text){const owner=document.createElement('span');text.replaceWith(owner);owner.append(text);nextMaps.textOwners.set(id,owner);nextMaps.positions.set(text,{id,start:0});nextMaps.segments.set(id,[{node:text,start:0}]);return owner;},prepare(){for(const [id,el]of nextMaps.elements){if(plan.index.nodes.get(id)?.tag!=='task_item')continue;const marker=el.firstChild;let boundary=null;for(const child of [...el.childNodes].slice(1)){boundary=edge(child,false);if(boundary)break;}if(!boundary){const find=id=>{if(plan.index.lengths.has(id))return {node:id,offset:0};for(const child of plan.index.nodes.get(id)?.value?.children??[]){const p=find(child);if(p)return p;}return null;};boundary=find(id);}if(marker&&boundary){nextMaps.positions.set(marker,{boundary});for(const child of marker.childNodes)nextMaps.positions.set(child,{boundary});}}decorate(nextMaps,plan);}};
 // Text hooks run before attachment. Return a stable span to the renderer.
 const base=hostAdapters.document_reader.create(root,(event,options)=>{if(event.tag==='Ready'){options?.admitted?.();return true;}const epoch=generation;return emit(event,{...options,current:()=>valid(epoch)&&(!options?.current||options.current())});},{actor,readCurrent:()=>documentReaderV2Base(readCurrent()),documentInteraction:hooks});
 function scroll(){if(!current?.scroll||!valid(generation))return;const key=JSON.stringify([current.revision,current.scroll.request]);if(key===lastScroll)return;const el=maps.elements.get(current.scroll.node);if(el?.isConnected&&scrollGeometrySupported(el,root)){const box=root.getBoundingClientRect(),rect=el.getBoundingClientRect(),top=scrollPosition(root.scrollTop,rect.top-box.top-root.clientTop+root.scrollTop,rect.height,root.clientHeight,root.scrollHeight,'nearest');root.scrollTo({top,left:root.scrollLeft,behavior:'instant'});lastScroll=key;}}
 function prepare(v){const next=documentInteractionPlan(actor,v),identity=contentKey(actor,v.document),seen=revisions.get(v.revision);if(seen!==undefined&&seen!==identity)fail('VALUE_REJECTED');if(seen===undefined&&revisions.size>=__IFC_LIMIT_reader_revisions__)fail('VALUE_REJECTED');return next;}
 return {prepare,update(v){const next=prepare(v),identity=contentKey(actor,v.document);const signature=contentKey(actor,documentReaderV2Base(v)),previous=current,previousPlan=plan,selection=previous?.revision===v.revision?capture():null,retiredSelection=previous&&previous.revision!==v.revision?capture():null,temporary={};contentRetain(actor,temporary,v);
  try{current=v;plan=next;if(baseSignature!==signature){nextMaps={elements:new Map(),elementIds:new WeakMap(),textOwners:new Map(),positions:new WeakMap(),segments:new Map(),signatures:new Map(),atomicClasses:new Map(),decorationKeys:new WeakMap(),paintKeys:new WeakMap()};base.update(documentReaderV2Base(v));maps=nextMaps;nextMaps=null;baseSignature=signature;}else decorate(maps,next);generation++;if(previous?.revision!==v.revision){pointerGesture=null;pointerSelection=null;suppressPointerClick=true;lifecycle=[{tag:'Ready',value:{nodes:next.snapshot.node_count,revision:v.revision},epoch:generation}];if(retiredSelection||lastSelection!==null||selectionSuspended){selectionSuspended=true;if(retiredSelection)document.getSelection()?.removeAllRanges();lifecycle.push({tag:'SelectionCleared',value:{revision:v.revision},epoch:generation});}lastSelection=null;}else lifecycle=lifecycle.map(item=>({...item,epoch:generation}));lifecycleFlight=null;revisions.set(v.revision,identity);contentTransfer(actor,temporary,holder);if(!selectionSuspended)restore(selection);queueMicrotask(scroll);queueMicrotask(drainLifecycle);}
  catch(e){current=previous;plan=previousPlan;throw e;}finally{contentRelease(actor,temporary);}
 },activate(){if(disposed||active)return;active=true;base.activate();queueMicrotask(scroll);queueMicrotask(drainLifecycle);},retry(){base.retry();if(!available()){pointerGesture=null;pointerSelection=null;suppressPointerClick=true;if(current?.interactive&&lastSelection!==null){lastSelection=null;selectionSuspended=true;if(capture())document.getSelection()?.removeAllRanges();}}if(selectionSuspended&&available()&&!lifecycle.some(item=>item.tag==='SelectionCleared')){lifecycle.push({tag:'SelectionCleared',value:{revision:current.revision},epoch:generation});}queueMicrotask(scroll);queueMicrotask(drainLifecycle);},dispose(){disposed=true;active=false;generation++;lifecycle=[];lifecycleFlight=null;events.abort();base.dispose();contentRelease(actor,holder);maps=null;plan=null;current=null;revisions.clear();}};
}};
"#;
