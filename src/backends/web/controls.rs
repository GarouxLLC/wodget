//! Native edit buffers stay in the host; only validated values cross into actor state.
pub(crate) const SOURCE: &str = r#"
const controlStates=new WeakMap();
const documentTextType=t=>t==='doc_text'||t?.option==='doc_text';
function controlText(r,value){if(value===null&&documentTextType(r.n.binding?.type))return '';if(contentBranded(value)){contentCheck(r.actor,value,'doc_text');return contentStore.read(contentState(r.actor),value);}return String(value);}
function writeControl(r,text){
 if(r.el.value===text)return;
 r.el.value=text;const c=controlStates.get(r.el);if(c)c.writes++;
}
function patchControl(r,value){
 const c=controlStates.get(r.el);
 if(!c){writeControl(r,controlText(r,value));return;}
 const changed=!Object.is(c.model,value);c.model=value;
 if(c.composing){if(changed)c.superseded=true;return;}
 if(c.draft&&!changed)return;
 // Post-commit component outputs can echo an earlier edit in the same turn.
 // The DOM already holds the newest edit; acknowledgement is not a text write.
 const text=controlText(r,value);
 if(c.draft&&c.echoes.has(text))return;
 c.echoes.clear();c.draft=false;c.invalid=false;
 writeControl(r,text);
}
function installControl(a,r,listen,deliver){
 const {el,n}=r;if(!['input','textarea','select'].includes(n.tag))return;
 const c={record:r,model:undefined,draft:false,invalid:false,composing:false,superseded:false,suppress:null,writes:0,echoes:new Set(),echoQueued:false,echoRevision:0,pendingInput:false};controlStates.set(el,c);
 const textEdit=n.tag==='textarea'||n.tag==='input'&&['text','search','tel','url','password','email'].includes(el.type);
 const forgetEchoes=()=>{c.echoRevision++;c.echoQueued=false;c.echoes.clear();c.pendingInput=false;};
 r.lifetime.cleanup.add(forgetEchoes);
 const queueSettle=()=>{
   if(c.echoQueued)return;
   c.echoQueued=true;const revision=++c.echoRevision;
   const settle=()=>{if(revision!==c.echoRevision)return;if(c.pendingInput){c.echoQueued=false;return;}if(scheduled||a.outputScheduled){queueMicrotask(settle);return;}c.echoQueued=false;c.echoes.clear();if(!n.binding&&!c.composing&&!c.invalid&&r.live&&el.isConnected&&c.model!==undefined){c.draft=false;writeControl(r,controlText(r,c.model));}};
   queueMicrotask(settle);
 };
 c.finishInput=()=>{c.pendingInput=false;if(c.draft)queueSettle();};
 const rememberEdit=()=>{
   if(!textEdit)return;
   c.draft=true;c.echoes.add(el.value);
   // Only synchronous input/output propagation counts as an acknowledgement.
   // Later asynchronous replacements are authoritative. Do not retain an
   // unbounded history when an application deliberately ignores input.
   queueSettle();
 };
 // maxLength counts UTF-16 units and cannot express a UTF-8 byte bound, so a
 // draft can fit the control and still exceed its text type. That refusal is
 // reported; other partial drafts (a half-typed number or date) stay quiet.
 const textScalar=n.binding?.type?.record?program.scalars[n.binding.type.record]:null;
 const textBytes=!n.binding||n.tag==='select'?null:n.binding.type==='text'?__IFC_LIMIT_text_bytes__:textScalar?.kind==='text'?textScalar.max_utf8_bytes:null;
 const overBytes=()=>textBytes!==null&&typeof el.value==='string'&&utf8(el.value)>textBytes;
 const live=()=>!a.rendering&&!dialogSyncing&&!nativeFocusDepth&&a.live&&r.live&&el.isConnected&&!nativeBlocked(el);
 const restore=()=>{forgetEchoes();c.draft=false;c.invalid=false;if(uix&&(n.tag==='select'||el.type==='radio')){nativeSync(a);return;}if(c.model!==undefined&&el.type!=='checkbox')el.value=controlText(r,c.model);};
 function publish(){
   if(!admitInteraction(a,r,null,null,true))return;
   if(uix&&el.readOnly)return;
   rememberEdit();
   const b=n.binding;if(!b)return;
   if(uix&&el.type==='radio'&&!el.checked)return;
   c.draft=n.tag!=='select'&&!['checkbox','radio','range'].includes(el.type);
   let value;const contentOwner={};
   try{
    if(uix&&n.tag==='select'){const keys=Array.from(el.selectedOptions).filter(o=>!o.disabled&&!o.closest('optgroup[disabled]')).map(o=>{if(!nativeOptionKeys.has(o))fail('UIX_SELECTION');return nativeOptionKeys.get(o);});value=typed(b.type.list?keys:keys[0],b.type);}
    else if(documentTextType(b.type))value=contentFromText(a,contentOwner,el.value);
    else value=typed(b.property==='selected'?c.option:b.property==='checked'?el.checked:b.type==='number'?el.valueAsNumber:el.value,b.type);
   }
   catch{contentRelease(a,contentOwner);c.invalid=true;if(overBytes())setStatus(a,'Input rejected: INPUT_REJECTED');return;}
   if(uix&&(typeof value==='string'||documentTextType(b.type))&&['input','textarea'].includes(n.tag)&&el.maxLength>=0&&el.value.length>el.maxLength){contentRelease(a,contentOwner);c.invalid=true;return;}
   if(uix&&el.type==='range'){value=rangeNearest(rangePlan(n),value);el.value=controlText(r,value);}
   try{setState(a,b.state.split('.'),value);c.model=value;c.invalid=false;render(a);schedule();}
   catch{c.invalid=true;setStatus(a,'Input rejected: INPUT_REJECTED');}finally{contentRelease(a,contentOwner);}
 }
 if(n.binding){el.dataset.state=n.binding.state;let limit=n.binding.type==='text'?__IFC_LIMIT_text_bytes__:documentTextType(n.binding.type)?__IFC_LIMIT_document_source_bytes__:null;const scalar=n.binding.type.record&&program.scalars[n.binding.type.record];if(scalar?.kind==='text')limit=scalar.max_utf16_units||scalar.max_utf8_bytes;if(limit!==null)el.maxLength=__IFC_LIMIT_control_maxlength__;}
 listen('compositionstart',()=>{if(!live())return;c.composing=true;c.draft=true;c.superseded=false;c.suppress=null;});
 listen('compositionend',e=>{
   if(!live()||!c.composing)return;c.composing=false;
   const raw=el.value;
   if(c.superseded){restore();c.suppress={raw,rejected:true};return;}
   publish();c.suppress={raw:el.value,rejected:false};deliver('input',e);
 });
 listen(n.tag==='select'?'change':'input',e=>{
   if(!live())return;
   if(c.composing||e.isComposing){r.skippedInput=e;return;}
   if(c.suppress!==null){const {raw,rejected}=c.suppress;const duplicate=raw===el.value||rejected&&controlText(r,c.model)===el.value;c.suppress=null;if(duplicate){if(rejected)restore();r.skippedInput=e;return;}}
   if(n.tag!=='select'&&n.events.input)c.pendingInput=true;
   publish();
 });
 listen('blur',()=>{if(!live())return;c.composing=false;c.superseded=false;c.suppress=null;if(textEdit&&c.echoes.size&&!c.invalid)return;restore();});
}
function formReady(el){return !Array.from(el.elements).some(e=>{const c=controlStates.get(e);return c&&(c.composing||c.invalid);});}
"#;
