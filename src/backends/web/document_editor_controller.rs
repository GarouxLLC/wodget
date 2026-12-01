//! Editor transaction/history coordinator. The DOM adapter invokes this closed
//! command surface; snapshots and Markdown export remain separate operations.
pub(crate) const SOURCE: &str = r#"
function createDocumentEditorController(snapshot,policy,options={}){
 let model=createDocumentEditorModel(snapshot,policy),selected={anchor:null,focus:null},pendingMarks=null,undo=[],redo=[],disposed=false;
 selected={anchor:model.first(),focus:model.first()};
 const same=(a,b)=>JSON.stringify(a)===JSON.stringify(b),clone=v=>JSON.parse(JSON.stringify(v)),fail=code=>{throw Error(code);};
 const entry=()=>({model:model.fork(),selection:clone(selected),marks:pendingMarks===null?null:clone(pendingMarks)});
 const retained=(next,left,right=[])=>documentEditorRetainedBytes([next,...left.concat(right).map(e=>e.model)]);
 function reserve(next,left,right){return options.reserve?.(retained(next,left,right),next.accounting()+512)??{commit(){},rollback(){}};}
 reserve(model,[],[]).commit();
 function state(){const info=model.context(selected),marks=pendingMarks??info.marks;return {marks:marks.filter(m=>m.tag!=='link').map(m=>m.tag),link_active:marks.some(m=>m.tag==='link'),block_kind:info.block_kind,in_table:info.in_table,can_undo:undo.length>0,can_redo:redo.length>0};}
 function selection(value){if(disposed)fail('stale_command');model.context(value);if(!same(value,selected)){selected=clone(value);pendingMarks=null;}return state();}
 function transaction(command,value=selected){
  if(disposed)fail('stale_command');model.context(value);const beforeSelection=selected,beforeMarks=pendingMarks;if(!same(value,selected))pendingMarks=null;selected=clone(value);const previous=entry();let next=model.fork(),change,nextUndo=undo,nextRedo=redo,nextMarks=pendingMarks,historyReset=false;
  try{
   const tag=command.tag,p=command.value;
   if(tag==='undo'||tag==='redo'){
    const source=tag==='undo'?undo:redo;if(!source.length)return {selection:selected,changed:false};const restored=source.at(-1);next=restored.model.fork();change={selection:clone(restored.selection),changed:true};nextMarks=restored.marks;
    nextUndo=tag==='undo'?undo.slice(0,-1):[...undo,previous];nextRedo=tag==='redo'?redo.slice(0,-1):[...redo,previous];
   }else if(['toggle_strong','toggle_emphasis','toggle_strike','toggle_code','set_link','remove_link'].includes(tag)){
    const mark=tag==='set_link'||tag==='remove_link'?'link':tag.slice(7),existing=(pendingMarks??next.context(selected).marks).some(m=>m.tag===mark),v=tag==='remove_link'||tag.startsWith('toggle_')&&existing?undefined:tag==='set_link'?p:null;
    if(same(selected.anchor,selected.focus)){
     // Validate link targets using the same checked reducer, without changing
     // document content or creating a history entry for caret formatting.
     if(mark==='link'&&v!==undefined){const probe=next.fork(),insert=probe.insertText(selected,'link');probe.mark({anchor:selected.anchor,focus:insert.selection.focus},mark,v);}
     nextMarks=(pendingMarks??next.context(selected).marks).filter(m=>m.tag!==mark);if(v!==undefined)nextMarks=[...nextMarks,{tag:mark,value:v}];const order=['strong','emphasis','strike','code','link'];nextMarks.sort((a,b)=>order.indexOf(a.tag)-order.indexOf(b.tag));change={selection:selected,changed:false};
    }else change=next.mark(selected,mark,v);
   }else if(tag==='insert_text'){
    const text=p?.text;if(typeof text!=='string'||!text.isWellFormed())fail('schema');if(new TextEncoder().encode(text).length>__IFC_LIMIT_document_text_bytes__)fail('limit');
    if(next.context(selected).block_kind==='code_block')change=next.insertText(selected,text.replace(/\r\n?/g,'\n'));
    else {const lines=text.replace(/\r\n?/g,'\n').split('\n');if(lines.length>__IFC_LIMIT_document_nodes__)fail('limit');let current=selected,changed=false;for(let i=0;i<lines.length;i++){if(i){change=next.paragraph(current);current=change.selection;changed=true;}change=pendingMarks===null?next.insertText(current,lines[i]):next.insertMarked(current,lines[i],pendingMarks);current=change.selection;changed||=change.changed;}change={...change,selection:current,changed};if(lines.length>1)delete change.text_patch;}
   }else if(tag==='insert_paragraph')change=next.context(selected).block_kind==='code_block'?next.insertText(selected,'\n'):next.paragraph(selected);
   else if(tag==='insert_break')change=next.insertBreak(selected);
   else if(tag==='toggle_task')change=next.toggleTask(p.id);
   else if(tag==='delete_backward'||tag==='delete_forward')change=next.remove(selected,tag==='delete_backward');
   else if(tag==='delete_selection')change=next.insertText(selected,'');
   else if(tag==='paragraph'||tag==='heading')change=next.block(selected.anchor,tag,p?.level);
   else if(['bullet_list','ordered_list','task_list','blockquote'].includes(tag))change=next.container(selected.anchor,tag);
   else if(tag==='insert_table')change=next.insertTable(selected.anchor,p.rows,p.columns);
   else if(['add_row_after','add_column_after','delete_row','delete_column','delete_table'].includes(tag))change=next.tableCommand(selected.anchor,tag);
   else if(tag==='insert_image')change=next.image(selected,p.resource_key,p.alt);
   else if(tag==='insert_reference')change=next.reference(selected,p.reference_key,p.label);
   else fail('unsupported_context');
   if(change.changed&&tag!=='undo'&&tag!=='redo'){
    nextUndo=[...undo,previous];nextRedo=[];if(nextUndo.length>__IFC_LIMIT_editor_history_entries__)nextUndo=nextUndo.slice(-__IFC_LIMIT_editor_history_entries__);
    if(retained(next,nextUndo)-retained(next,[])>__IFC_LIMIT_editor_history_bytes__){nextUndo=[];historyReset=true;}
   }
   const reserved=reserve(next,nextUndo,nextRedo);try{model=next;selected=clone(change.selection);pendingMarks=nextMarks;undo=nextUndo;redo=nextRedo;reserved.commit();}catch(e){reserved.rollback();throw e;}
   if(historyReset)options.notify?.({tag:'history_reset',value:{reason:'history_budget'}});return change;
  }catch(error){selected=beforeSelection;pendingMarks=beforeMarks;throw error;}
 }
 return {transaction,selection,state,wire:()=>model.wire(),snapshot:callback=>model.snapshot(callback),selected:()=>clone(selected),
  reset(snapshot){const next=createDocumentEditorModel(snapshot,policy),r=reserve(next,[],[]);model=next;selected={anchor:next.first(),focus:next.first()};pendingMarks=null;undo=[];redo=[];r.commit();},
  dispose(){disposed=true;undo=[];redo=[];pendingMarks=null;model=null;selected=null;}
 };
}
"#;
