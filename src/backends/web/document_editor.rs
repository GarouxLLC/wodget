//! Policy-bound Tier 2 `document_editor` host `view` adapter admission over
//! ordinary closed Wodget records (zero `Type::Document*` handles or built-in
//! `doc_engine` services).
use crate::{
    Diagnostic,
    ast::*,
    providers::{Binding, Transport},
};
use serde_json::{Value, json};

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
    binding.transport == Transport::Host
        && binding.path.is_empty()
        && binding.configuration.is_none()
        && binding.adapter.as_deref() == Some("document_editor")
        && kind == OperationKind::View
}

fn shape(p: &Program, ty: &Type, expected: &Value, work: &mut usize, depth: usize) -> bool {
    *work += 1;
    if *work > crate::limits::editor_schema_work() || depth > crate::limits::editor_schema_depth() {
        return false;
    }
    if let Some(name) = expected.as_str() {
        return match name {
            "text" => *ty == Type::Text,
            "number" => *ty == Type::Number,
            "bool" => *ty == Type::Bool,
            _ => false,
        };
    }
    if let Some(e) = expected.get("$list") {
        return matches!(ty, Type::List(t) if shape(p, t, e, work, depth + 1));
    }
    if let Some(e) = expected.get("$option") {
        return matches!(ty, Type::Option(t) if shape(p, t, e, work, depth + 1));
    }
    if let Some(e) = expected.get("$union") {
        let Type::Record(n) = ty else { return false };
        let Some(u) = p.unions.iter().find(|u| &u.name == n) else {
            return false;
        };
        let fields = e.as_object().unwrap();
        return fields.len() == u.variants.len()
            && u.variants.iter().all(|(tag, t)| {
                fields.get(tag).is_some_and(|e| match t {
                    None => e.is_null(),
                    Some(t) => !e.is_null() && shape(p, t, e, work, depth + 1),
                })
            });
    }
    let Some(actual) = super::service_contracts::fields(p, ty) else {
        return false;
    };
    let Some(fields) = expected.as_object() else {
        return false;
    };
    fields.len() == actual.len()
        && fields.iter().all(|(k, e)| {
            actual
                .get(k)
                .is_some_and(|t| shape(p, t, e, work, depth + 1))
        })
}

fn doc_document_schema() -> Value {
    json!({
        "blocks": {
            "$list": {
                "id": "text",
                "kind": "text",
                "level": "number",
                "start": "number",
                "language": "text",
                "text": "text",
                "inlines": {
                    "$list": {
                        "id": "text",
                        "kind": "text",
                        "text": "text",
                        "marks": {
                            "$list": {
                                "kind": "text",
                                "href": "text"
                            }
                        },
                        "key": "text",
                        "alt": "text"
                    }
                },
                "items": {
                    "$list": {
                        "id": "text",
                        "text": "text",
                        "checked": "bool"
                    }
                },
                "rows": {
                    "$list": {
                        "header": "bool",
                        "cells": { "$list": "text" }
                    }
                }
            }
        },
        "outline": {
            "$list": {
                "node": "text",
                "level": "number",
                "text": "text"
            }
        }
    })
}

fn edit_command_schema() -> Value {
    json!({
        "kind": "text",
        "block_id": "text",
        "index": "number",
        "text": "text",
        "level": "number",
        "mark": "text",
        "href": "text",
        "language": "text"
    })
}

fn input_schema() -> Value {
    let style: serde_json::Map<String, Value> = PARTS
        .iter()
        .map(|part| ((*part).to_owned(), Value::String("text".into())))
        .collect();
    json!({
        "document": doc_document_schema(),
        "revision": "number",
        "editable": "bool",
        "style": style,
        "command": { "$option": edit_command_schema() },
        "command_seq": "number"
    })
}

fn event_schema() -> Value {
    json!({
        "$union": {
            "Ready": {
                "revision": "number",
                "blocks": "number"
            },
            "Changed": {
                "revision": "number",
                "sequence": "number",
                "document": doc_document_schema()
            },
            "SelectionChanged": {
                "block_id": "text",
                "block_kind": "text",
                "marks": { "$list": "text" },
                "can_undo": "bool",
                "can_redo": "bool"
            },
            "CommandApplied": {
                "command_seq": "number",
                "changed": "bool",
                "sequence": "number"
            },
            "Rejected": {
                "reason": "text"
            }
        }
    })
}

pub(crate) fn admit(p: &Program, op: &Operation, b: &Binding) -> Result<Binding, Diagnostic> {
    if !registered(b, op.kind) {
        return Err(Diagnostic::new(
            "PROVIDER_BINDING",
            "document_editor requires a host view binding with no configuration",
            1,
            1,
        ));
    }
    let mut work = 0usize;
    let ok = shape(p, &op.input, &input_schema(), &mut work, 0)
        && shape(p, &op.output, &event_schema(), &mut work, 0);
    if !ok {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "document_editor requires ordinary DocDocument record EditorInput/EditorEvent contract and no configuration",
            1,
            1,
        ));
    }
    Ok(b.clone())
}

/// Lightweight JS view adapter for the legacy web backend (ordinary records,
/// opaque container, zero `contentStore` / `Type::Document*`).
pub(crate) const WEB_ADAPTER: &str = r#"
hostAdapters.document_editor={
 validate(v){if(!v||typeof v!=='object'||!v.document||!Array.isArray(v.document.blocks))fail('VALUE_REJECTED');},
 create(root,emit){
  let live=true,current=null,seq=0,lastCmdSeq=-1;
  root.setAttribute('role','textbox');root.setAttribute('aria-multiline','true');
  if(!root.hasAttribute('aria-label'))root.setAttribute('aria-label','Document editor');
  const cloneDoc=d=>({blocks:(d.blocks||[]).map(b=>({...b,inlines:(b.inlines||[]).map(i=>({...i,marks:(i.marks||[]).map(m=>({...m}))})),items:(b.items||[]).map(it=>({...it})),rows:(b.rows||[]).map(r=>({...r,cells:[...(r.cells||[])]}))})),outline:(d.outline||[]).map(h=>({...h}))});
  const rebuildOutline=d=>{d.outline=d.blocks.filter(b=>b.kind==='heading').map(b=>({node:b.id,level:b.level||1,text:b.text||''}));return d;};
  const flattenInlines=list=>(list||[]).map(i=>i.kind==='hard_break'?'\n':i.kind==='image'?'':(i.text||'')).join('');
  const extractInlines=(node,bid)=>{
   const out=[];const addM=(ms,k,h)=>ms.some(m=>m.kind===k)?ms:[...ms,{kind:k,href:h||''}];
   const walk=(n,ms)=>{if(n.nodeType===3){const t=n.nodeValue||'';if(t)out.push({id:'',kind:'text',text:t,marks:ms,key:'',alt:''});return;}if(n.nodeType!==1)return;if(n.tagName==='BR'){out.push({id:'',kind:'hard_break',text:'',marks:[],key:'',alt:''});return;}let nm=ms;const tg=n.tagName;if(tg==='STRONG'||tg==='B')nm=addM(nm,'strong','');else if(tg==='EM'||tg==='I')nm=addM(nm,'emphasis','');else if(tg==='S'||tg==='DEL')nm=addM(nm,'strike','');else if(tg==='CODE')nm=addM(nm,'code','');else if(n.getAttribute('role')==='link'||tg==='A')nm=addM(nm,'link',(n.dataset&&n.dataset.href)||'');for(const c of Array.from(n.childNodes))walk(c,nm);};
   for(const c of Array.from(node.childNodes))walk(c,[]);
   if(!out.length)out.push({id:bid+'-i1',kind:'text',text:'',marks:[],key:'',alt:''});
   return out.map((x,i)=>({...x,id:bid+'-i'+(i+1)}));
  };
  const renderInlines=(el,b,st)=>{
   const list=(b.inlines&&b.inlines.length)?b.inlines:[{id:b.id+'-i1',kind:'text',text:b.text||'',marks:[],key:'',alt:''}];
   for(const inln of list){
    if(inln.kind==='hard_break'){el.appendChild(document.createElement('br'));continue;}
    let n=document.createTextNode(inln.text||'');
    for(const m of [...(inln.marks||[])].reverse()){const tg=({strong:'strong',emphasis:'em',strike:'s',code:'code',link:'span'})[m.kind]||'span';const w=document.createElement(tg);if(m.kind==='code'&&st.code)w.className=st.code;if(m.kind==='link'){w.setAttribute('role','link');w.dataset.href=m.href||'';}w.appendChild(n);n=w;}
    el.appendChild(n);
   }
  };
  const render=v=>{
   if(!live||!v||!v.document)return;
   const st=v.style||{};const wrap=document.createElement('div');if(st.root)wrap.className=st.root;
   for(const b of v.document.blocks||[]){
    const tag=b.kind==='heading'?('h'+Math.min(6,Math.max(1,b.level||2))):b.kind==='blockquote'?'blockquote':b.kind==='code_block'?'pre':b.kind==='horizontal_rule'?'hr':b.kind==='table'?'table':(b.kind==='bullet_list'||b.kind==='task_list')?'ul':b.kind==='ordered_list'?'ol':'p';
    const el=document.createElement(tag);el.dataset.blockId=b.id;
    const sk=b.kind==='heading'?'heading':b.kind==='paragraph'?'paragraph':b.kind==='table'?'table':b.kind==='code_block'?'code':'list';
    if(st[sk])el.className=st[sk];
    if(b.kind==='task_list'||b.kind==='bullet_list'||b.kind==='ordered_list'){
     if(b.kind==='task_list')el.setAttribute('aria-label','Tasks');
     (b.items||[]).forEach((it,idx)=>{
      const li=document.createElement('li');if(st.list)li.className=st.list;
      if(b.kind==='task_list'){
       const btn=document.createElement('button');btn.type='button';btn.setAttribute('role','checkbox');btn.setAttribute('aria-checked',String(!!it.checked));btn.textContent=it.checked?'\u2611 ':'\u2610 ';
       btn.addEventListener('click',()=>{if(!live||!current||!current.editable)return;const next=cloneDoc(current.document);const tb=next.blocks.find(x=>x.id===b.id);if(tb&&tb.items[idx]){tb.items[idx].checked=!tb.items[idx].checked;seq++;emit({tag:'Changed',value:{revision:current.revision,sequence:seq,document:rebuildOutline(next)}});}});
       li.appendChild(btn);
      }
      li.appendChild(document.createTextNode(it.text||''));el.appendChild(li);
     });
    }else if(b.kind==='table'){
     for(const r of b.rows||[]){const tr=document.createElement('tr');for(const c of r.cells||[]){const td=document.createElement(r.header?'th':'td');if(st.cell)td.className=st.cell;td.textContent=c;tr.appendChild(td);}el.appendChild(tr);}
    }else if(b.kind!=='horizontal_rule'){
     renderInlines(el,b,st);
     if(v.editable){el.contentEditable='true';el.addEventListener('input',()=>{if(!live||!current||!current.editable)return;const next=cloneDoc(current.document);const tb=next.blocks.find(x=>x.id===b.id);if(tb){tb.inlines=extractInlines(el,tb.id);tb.text=flattenInlines(tb.inlines);seq++;emit({tag:'Changed',value:{revision:current.revision,sequence:seq,document:rebuildOutline(next)}});}});}
    }
    wrap.appendChild(el);
   }
   root.replaceChildren(wrap);
  };
  return {
   update(v){
    if(!live||!v)return;const first=!current;current=v;render(v);
    if(first)queueMicrotask(()=>{if(live)emit({tag:'Ready',value:{revision:v.revision,blocks:(v.document.blocks||[]).length}});});
    if(v.command&&typeof v.command_seq==='number'&&v.command_seq>lastCmdSeq){
     lastCmdSeq=v.command_seq;
     queueMicrotask(()=>{if(live)emit({tag:'CommandApplied',value:{command_seq:v.command_seq,changed:false,sequence:seq}});});
    }
   },
   dispose(){live=false;root.replaceChildren();}
  };
 }
};
"#;
