//! Owned editor adapter and capability implementation. Async hashing, event
//! admission, references and retention are kept outside the transaction model.
pub(crate) const SOURCE: &str = r#"
const documentEditors=new WeakMap();let documentEditorGeneration=0n;
const editorU64=v=>typeof v==='string'&&/^(0|[1-9][0-9]*)$/.test(v)&&BigInt(v)<=18446744073709551615n;
const editorId=v=>typeof v==='string'&&v.isWellFormed()&&v.length>0&&utf8(v)<=__IFC_LIMIT_editor_id_bytes__;
function editorInput(a,v){
 if(!editorId(v.session_id)||!editorU64(v.revision)||!editorU64(v.reset_epoch)||(v.ack_sequence===null)!==(v.ack_incarnation===null)||v.ack_sequence!==null&&(!editorU64(v.ack_sequence)||!editorId(v.ack_incarnation)))fail('DOCUMENT_EDITOR_INPUT');
 return documentReaderInput(a,v,'document_value');
}
async function editorFingerprint(text){const bytes=new TextEncoder().encode(text),digest=await crypto.subtle.digest('SHA-256',bytes);return {digest:[...new Uint8Array(digest)].map(v=>v.toString(16).padStart(2,'0')).join(''),bytes:bytes.length};}
function editorOperation(op){return op.provider.transport==='host'&&op.provider.path===''&&op.provider.configuration==null&&(op.kind==='mutation'&&op.provider.adapter==='editor_command'||op.kind==='query'&&op.provider.adapter==='editor_state');}
function validateDocumentEditors(a,nodes,values,budget={count:0}){function walk(ns,v){for(const n of ns){if(n.kind==='host'&&program.providers[n.operation]?.adapter==='document_editor'){editorInput(a,v[n.slot]);if(++budget.count>8)fail('DOCUMENT_EDITOR_LIMIT');}else if(n.kind==='if'){const [b,child]=v[n.slot];walk(b?n.yes:n.no,child);}else if(n.kind==='each'){for(const [,child]of v[n.slot])walk(n.body,child);}else if(n.kind==='scope'&&n.slot!==undefined)walk(n.children,v[n.slot][1]);else if(n.children)walk(n.children,v);}}walk(nodes,values);}
hostAdapters.document_editor={validate(v,{actor}){editorInput(actor,v);},create(root,emit,{actor,readCurrent}){
 if(documentEditorGeneration===18446744073709551615n)fail('DOCUMENT_EDITOR_LIMIT');const attachment=String(++documentEditorGeneration),inputHolder={},eventHolder={},owner=contentState(actor),policy=documentLinkPolicy(actor);
 let active=false,disposed=false,current=null,controller=null,surface=null,session=null,updateEpoch=0,processing=false,processed=0,workRelease=null,frame=0,snapshotJob=null,dirtySnapshot=false,queue=[],draining=null,wake=0,incarnationCounter=0n,dedup=new Map(),dedupEpoch=0n,commandBusy=false,presentedConfiguration=null;
 const newIncarnation=()=>`editor:${attachment}:${++incarnationCounter}`;
 const live=()=>!disposed&&actor.live&&root.isConnected,available=()=>active&&live()&&(!session||current.session_id===session.session()&&current.reset_epoch===session.resetEpoch())&&!actor.rendering&&!actor.degraded&&!nativeBlocked(root)&&visibleOwner(root)&&(!modalStack.at(-1)||modalStack.at(-1).el.contains(root));
 const inputCurrent=()=>{try{return current&&contentKey(actor,readCurrent())===contentKey(actor,current);}catch{return false;}};
 const currentOwner=incarnation=>available()&&inputCurrent()&&session?.incarnation()===incarnation;
 const envelope=(tag,value)=>({session_id:session.session(),attachment_generation:attachment,incarnation:session.incarnation(),event:{tag,value}});
 let snapshotReservation=null;
 const reserve=(bytes,snapshotBytes)=>{const release=contentStore.reserveWork(owner,bytes+2*snapshotBytes);let pending;try{pending=contentStore.reserveEditorSnapshot(owner,snapshotBytes);}catch(error){release();throw error;}return {commit(){workRelease?.();workRelease=release;snapshotReservation?.release();snapshotReservation=pending;},rollback(){release();pending.release();}};};
 function enqueue(tag,value,receipt=null){if(!session||disposed)return;if(tag==='selection')queue=queue.filter(x=>x.payload.event.tag!=='selection');if(queue.length>=__IFC_LIMIT_editor_event_queue__){queue=queue.filter(x=>!['selection','rejected'].includes(x.payload.event.tag));if(queue.length>=__IFC_LIMIT_editor_event_queue__)queue.shift();}const item={payload:envelope(tag,value),receipt};queue.push(item);queueMicrotask(drain);return item;}
 function toolbar(){if(controller&&session)enqueue('selection',{...controller.state(),sequence:session.sequence(),dedup_epoch:String(dedupEpoch)});}
 function advanceDedup(){if(dedupEpoch===18446744073709551615n)throw Error('limit');dedupEpoch++;toolbar();}
 async function drain(){if(draining||!queue.length||!available()||!inputCurrent())return false;const item=queue[0],incarnation=item.payload.incarnation,attempt={wake};attempt.done=new Promise(resolve=>attempt.finish=resolve);draining=attempt;
  try{await emit(item.payload,{current:()=>currentOwner(incarnation)&&(queue[0]===item||attempt.admitted),admitted:()=>{if(currentOwner(incarnation)&&queue[0]===item){attempt.admitted=true;queue.shift();item.receipt?.();}}});return !!attempt.admitted;}
  finally{attempt.finish();if(draining===attempt){draining=null;if(queue.length&&(attempt.admitted||wake!==attempt.wake))queueMicrotask(drain);}}
 }
 const presentationKey=v=>JSON.stringify([v.style,v.images,v.references]);
 function present(selected=controller?.selected()){if(controller&&surface&&current){surface.present(controller.wire(),current.style,{images:new Map(current.images.map(x=>[x.key,x.image])),references:new Map(current.references.map(x=>[x.key,x]))},selected);presentedConfiguration=presentationKey(current);}}
 function reject(error){const reason=['schema','limit','stale_command','unsupported_context','paste_rejected','readonly'].includes(error.message)?error.message:['Limit','DOCUMENT_LIMIT'].includes(error.message)||error.code==='DOCUMENT_LIMIT'?'limit':'schema';enqueue('rejected',{reason});}
 function scheduleSnapshot(){if(frame||disposed||!active)return;frame=requestAnimationFrame(()=>{frame=0;flush().catch(reject);});}
 function apply(change){if(change.changed){session.edited();dirtySnapshot=true;if(change.text_patch)surface.patchText(change.text_patch.id,change.text_patch.text,change.selection);else present(change.selection);scheduleSnapshot();}else surface.restore(change.selection);toolbar();}
 async function flush(){
  if(snapshotJob)return snapshotJob;if(!dirtySnapshot||!controller||!session)return true;if(!available()||!inputCurrent())return false;
  const incarnation=session.incarnation(),sequence=session.sequence(),temporary={},entry=contentRoot(actor,temporary);
  snapshotJob=Promise.resolve().then(async()=>{let release=null;
   try{const reserved=snapshotReservation;snapshotReservation=null;const value=reserved?reserved.publish(entry.root,callback=>controller.snapshot(callback)):contentStore.editorSnapshot(owner,entry.root,callback=>controller.snapshot(callback)),snapshot=contentStore.read(owner,value);const fingerprint=await editorFingerprint(snapshot.canonical);
    if(!currentOwner(incarnation)||session.sequence()!==sequence)return false;
    queue=queue.filter(item=>item.payload.event.tag!=='changed');contentTransfer(actor,temporary,eventHolder);let delivered=false;
    const item=enqueue('changed',{session_id:session.session(),base_revision:session.revision(),sequence,document:value},()=>{session.published(fingerprint,sequence);delivered=true;if(session.sequence()===sequence)dirtySnapshot=false;});
    while(queue.includes(item)&&currentOwner(incarnation)){if(draining){await draining.done;continue;}const attempt=drain();if(!await attempt)break;}
    return delivered;
   }finally{release?.();contentRelease(actor,temporary);snapshotJob=null;if(dirtySnapshot&&session&&(session.incarnation()!==incarnation||session.sequence()!==sequence))scheduleSnapshot();}
  });return snapshotJob;
 }
 function install(snapshot,reason,nextSession){
  const next=createDocumentEditorController(snapshot,policy,{reserve,notify:event=>enqueue(event.tag,event.value)});surface?.resetComposition();controller?.dispose();controller=next;session=nextSession;contentRelease(actor,eventHolder);
  if(!surface)surface=createDocumentEditorDom(root,{current:()=>!!session&&available()&&inputCurrent(),rejected:reject,selection:s=>{controller.selection(s);toolbar();},flush:()=>flush().catch(reject),restoreModel:()=>present(),
   transact:(command,selection)=>{if(session.sequence()==='18446744073709551615')throw Error('limit');if(!current.editable)throw Error('readonly');return controller.transaction(command,selection);},apply,
   paste:(data,selection)=>{try{if(session.sequence()==='18446744073709551615')throw Error('limit');if(!data||!data.types.includes('text/plain')||data.types.includes('text/html')&&data.getData('text/html').trim()!=='')throw Error('paste_rejected');apply(controller.transaction({tag:'insert_text',value:{text:data.getData('text/plain')}},selection));}catch(e){reject(e);}},
   reference:key=>enqueue('reference_activated',{key}),imageSource:symbol=>new URL(program.assets[symbol].path,assetBase).href});
  present();surface.editable(current.editable);if(active)surface.activate();dirtySnapshot=false;queue=[];dedup.clear();dedupEpoch=0n;enqueue('reset',{reset_epoch:session.resetEpoch(),sequence:session.sequence(),reason});toolbar();
 }
 async function processInput(){if(processing||disposed)return;processing=true;
  try{while(!disposed&&processed!==updateEpoch){const epoch=updateEpoch,v=current,holder={},snapshot=editorInput(actor,v);contentRetain(actor,holder,v);let release=null;
   try{release=contentStore.reserveWork(owner,utf8(snapshot.canonical));const fingerprint=await editorFingerprint(snapshot.canonical);if(disposed||epoch!==updateEpoch)continue;processed=epoch;
    const input={...v,fingerprint};if(!session){install(snapshot,'initial',createDocumentEditorSession(input,newIncarnation()));}
    else{const candidate=session.fork(),result=candidate.update(input,newIncarnation());if(['explicit_reset','session_changed'].includes(result))install(snapshot,result,candidate);else if(result==='replace'){controller.reset(snapshot);session=candidate;surface.resetComposition();dirtySnapshot=false;present();toolbar();}else{session=candidate;if(result==='conflict')enqueue('conflict',{incoming_revision:v.revision,local_sequence:session.sequence()});else if(['invalid_ack','ack_expired'].includes(result)){enqueue('ack_rejected',{reason:result,latest_sequence:session.sequence()});dirtySnapshot=true;scheduleSnapshot();}else if(result==='stale_owner')enqueue('rejected',{reason:'stale_command'});else if(result==='invalid_input')enqueue('rejected',{reason:'schema'});}
     if(!surface.composing()&&presentedConfiguration!==presentationKey(v))present();surface.editable(v.editable);
    }
   }finally{release?.();contentRelease(actor,holder);}
  }}catch(error){if(!disposed)reject(error);}finally{processing=false;if(!disposed&&processed!==updateEpoch)processed=updateEpoch;queueMicrotask(drain);}
 }
 const instance={actor,root,
  update(v){editorInput(actor,v);contentRetain(actor,inputHolder,v);const ownership=current&&(current.session_id!==v.session_id||current.reset_epoch!==v.reset_epoch);current=v;updateEpoch++;if(surface){surface.editable(v.editable&&!ownership);if(ownership)surface.resetComposition();}void processInput();},
  activate(){if(disposed||active)return;active=true;surface?.activate();queueMicrotask(drain);},retry(){wake++;queueMicrotask(drain);if(dirtySnapshot)scheduleSnapshot();},
  async service(arg,query,signal,targetCurrent,evidence){
   if(!available()||!inputCurrent()||!session||processing)return focusError('busy','The editor is not ready.','explicit');if(arg.session_id!==session.session()||!query&&arg.incarnation!==session.incarnation())return focusError('stale_owner','The editor session has changed.');
   if(query){const incarnation=session.incarnation();if(dirtySnapshot&&!await flush())return focusError('busy','The latest edit has not reached its owner.','explicit');if(signal.aborted||!available())fail('CANCELLED');if(!targetCurrent()||!currentOwner(incarnation)||arg.session_id!==session.session())return focusError('stale_owner','The editor attachment has changed.');return {tag:'Ok',value:{incarnation:session.incarnation(),reset_epoch:session.resetEpoch(),state:{...controller.state(),sequence:session.sequence(),dedup_epoch:String(dedupEpoch)}}};}
   if(commandBusy)return focusError('busy','Another editor command is pending.','explicit');commandBusy=true;const incarnation=session.incarnation();
   try{const fingerprint=await editorFingerprint(createDocumentCodec(policy).canonical([arg.expected_sequence,arg.dedup_epoch,arg.command]));if(signal.aborted)fail('CANCELLED');if(!targetCurrent()||!currentOwner(incarnation)||arg.incarnation!==session.incarnation())return focusError('stale_owner','The editor session has changed.');
    const now=performance.now(),expired=[...dedup].filter(([,r])=>now-r.time>=__IFC_LIMIT_editor_dedup_ms__);if(expired.length){advanceDedup();for(const [id]of expired)dedup.delete(id);}
    const prior=dedup.get(arg.request_id);if(prior){if(prior.fingerprint.digest!==fingerprint.digest){reject(Error('stale_command'));return focusError('invalid_input','Request ID was reused with different arguments.');}return prior.result;}
    if(dedup.size>=__IFC_LIMIT_editor_event_queue__||[...dedup.values()].reduce((n,r)=>n+r.bytes,0)+2048>__IFC_LIMIT_editor_dedup_bytes__){advanceDedup();do{dedup.delete(dedup.keys().next().value);}while(dedup.size>=__IFC_LIMIT_editor_event_queue__||[...dedup.values()].reduce((n,r)=>n+r.bytes,0)+2048>__IFC_LIMIT_editor_dedup_bytes__);}
    if(arg.dedup_epoch!==String(dedupEpoch)||arg.expected_sequence!==session.sequence()){reject(Error('stale_command'));return focusError('invalid_input','Refresh editor state before a new command.');}
    let result;try{if(session.sequence()==='18446744073709551615')throw Error('limit');if(!current.editable)throw Error('readonly');if(surface.composing())return focusError('busy','Finish composition before formatting.','explicit');const command=structuredClone(arg.command);if(command.tag==='heading')command.value.level=Number(command.value.level);if(command.tag==='insert_table'){command.value.rows=Number(command.value.rows);command.value.columns=Number(command.value.columns);}if(command.tag==='insert_image'&&command.value.caption!==null)throw Error('unsupported_context');const change=controller.transaction(command);if(evidence)evidence.dispatched=true;apply(change);result={tag:'Ok',value:{sequence:session.sequence(),changed:change.changed,dedup_epoch:String(dedupEpoch)}};}
    catch(error){reject(error);result=focusError(['limit','Limit'].includes(error.message)?'limit_exceeded':'invalid_input','The editor command could not be applied.');}
    const bytes=512+2*arg.request_id.length+2*JSON.stringify(result).length;dedup.set(arg.request_id,{fingerprint,result,time:now,bytes});return result;
   }finally{commandBusy=false;}
  },
  dispose(){disposed=true;active=false;updateEpoch++;if(frame)cancelAnimationFrame(frame);surface?.dispose();controller?.dispose();documentEditors.delete(root);workRelease?.();workRelease=null;snapshotReservation?.release();snapshotReservation=null;queue=[];dedup.clear();current=null;session=null;contentRelease(actor,inputHolder);contentRelease(actor,eventHolder);}
 };documentEditors.set(root,instance);return instance;
}};
async function editorServiceRequest(op,arg,signal,evidence){
 if(!editorOperation(op))fail('CAP_DENIED');const actor=actors.get(op.actor);if(evidence){evidence.dispatched=false;evidence.refused=false;}if(signal.aborted||!actor?.live)fail('CANCELLED');flushViews();if(actor.lastRenderSucceeded===false)return focusError('invalid_input','The candidate view was rejected.');
 try{const meta=referenceMeta(actor,arg.target),target=meta.state.aliases.get(meta)||meta,mounted=meta.state.mounted.get(target);if(!mounted||!mounted.facts.kinds.includes('editor'))return focusError('stale_handle','The editor is not mounted.');const node=mounted.facts.node,editor=documentEditors.get(node.el),aliasGeneration=meta.state.aliasGenerations.get(meta)?.generation;if(!node.live||!node.lifetime.live||editor?.actor!==actor)return focusError('stale_owner','The editor owner has retired.');const targetCurrent=()=>{try{const current=referenceMeta(actor,arg.target),currentTarget=current.state.aliases.get(current)||current,m=current.state.mounted.get(currentTarget);return current===meta&&currentTarget===target&&m?.generation===mounted.generation&&m.facts.node===node&&current.state.aliasGenerations.get(current)?.generation===aliasGeneration&&node.live&&node.lifetime.live;}catch{return false;}};return await editor.service(arg,op.provider.adapter==='editor_state',signal,targetCurrent,evidence);}
 catch(error){if(error.code==='CANCELLED')throw error;return focusError(error.code==='REFERENCE_RETIRED'?'stale_owner':'invalid_input','The editor reference is unavailable.');}
}
"#;
