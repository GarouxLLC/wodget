//! Native modal effects occur after DOM commit, never during detached preparation.
pub(crate) const LEGACY_SOURCE: &str = r#"
const dialogs=new Set(),dialogStates=new WeakMap(),modalStack=[];
let dialogSyncing=false,modalHostRetryQueued=false;
function retryModalHostEvents(){if(modalHostRetryQueued)return;modalHostRetryQueued=true;queueMicrotask(()=>{modalHostRetryQueued=false;for(const a of actors.values())retryHostEvents(a);});}
function closeDialog(r){
 const wasSyncing=dialogSyncing;dialogSyncing=true;
 try{if(r.el.open)r.el.close();}
 finally{const i=modalStack.indexOf(r);if(i>=0){modalStack.splice(i,1);retryModalHostEvents();}dialogSyncing=wasSyncing;}
}
function dialogWanted(r){
 if(!r.live||!r.lifetime.live||!r.el.isConnected||!r.dialog.desired)return false;
 for(let el=r.el.parentElement;el;el=el.parentElement){const parent=dialogStates.get(el);if(parent&&!parent.dialog.desired)return false;}
 return true;
}
function syncDialogs(){
 const wasSyncing=dialogSyncing;dialogSyncing=true;
 try{
   for(const r of [...modalStack].reverse())if(!dialogWanted(r))closeDialog(r);
   for(const r of dialogs)if(dialogWanted(r)&&!r.el.open){r.el.showModal();modalStack.push(r);retryModalHostEvents();}
 }finally{dialogSyncing=wasSyncing;}
}
function installDialog(r,listen,deliver){
 if(r.n.tag!=='dialog')return;
 const el=r.el,policy=r.n.attrs.closedby||'closerequest';
 r.dialog={desired:false};dialogs.add(r);dialogStates.set(el,r);
 r.lifetime.cleanup.add(()=>{dialogs.delete(r);dialogStates.delete(el);closeDialog(r);});
 // Own light dismissal consistently, including browsers without closedby support.
 // Prevent the browser from also performing its independent pointer dismissal.
 el.setAttribute('closedby',policy==='none'?'none':'closerequest');
 const request=reason=>{
   if(!dialogWanted(r)||!el.open||modalStack.at(-1)!==r||policy==='none')return;
   deliver('cancel',{reason});
 };
 listen('cancel',e=>{e.preventDefault();if(recoveryTarget(document.activeElement))return;request('escape');});
 let pointer=null;
 const outside=e=>{const b=el.getBoundingClientRect();return e.target===el&&(e.clientX<b.left||e.clientX>b.right||e.clientY<b.top||e.clientY>b.bottom);};
 listen('pointerdown',e=>{pointer=policy==='any'&&e.button===0&&outside(e)?e.pointerId:null;});
 listen('pointerup',e=>{const dismiss=pointer!==null&&pointer===e.pointerId&&outside(e);pointer=null;if(dismiss)request('backdrop');});
 listen('pointercancel',()=>{pointer=null;});
}
"#;

pub(crate) const SOURCE: &str = r#"
const dialogs=new Set(),dialogStates=new WeakMap(),modalStack=[];
let dialogSyncing=false,modalHostRetryQueued=false;
function retryModalHostEvents(){if(modalHostRetryQueued)return;modalHostRetryQueued=true;queueMicrotask(()=>{modalHostRetryQueued=false;for(const a of actors.values())retryHostEvents(a);});}
function closeDialog(r){
 const wasSyncing=dialogSyncing;dialogSyncing=true;
 const hadFocus=r.el.contains(document.activeElement),ret=r.returnFocus;r.returnFocus=null;
 try{if(r.el.open)r.el.close();}
 finally{const i=modalStack.indexOf(r);if(i>=0){modalStack.splice(i,1);retryModalHostEvents();}dialogSyncing=wasSyncing;}
 if(hadFocus&&ret&&ret.isConnected&&typeof ret.focus==='function'){try{ret.focus({preventScroll:true});}catch{}}
}
function dialogWanted(r){
 if(!r.live||!r.lifetime.live||!r.el.isConnected||!r.dialog.desired)return false;
 for(let el=r.el.parentElement;el;el=el.parentElement){const parent=dialogStates.get(el);if(parent&&!parent.dialog.desired)return false;}
 return true;
}
function syncDialogs(){
 const wasSyncing=dialogSyncing;dialogSyncing=true;
 try{
   for(const r of [...modalStack].reverse())if(!dialogWanted(r))closeDialog(r);
   for(const r of dialogs)if(dialogWanted(r)&&!r.el.open){if(document.activeElement&&document.activeElement!==document.body&&!r.el.contains(document.activeElement))r.returnFocus=document.activeElement;r.el.showModal();modalStack.push(r);retryModalHostEvents();}
 }finally{dialogSyncing=wasSyncing;}
}
function installDialog(r,listen,deliver){
 if(r.n.tag!=='dialog')return;
 const el=r.el,policy=r.n.attrs.closedby||'closerequest';
 r.dialog={desired:false};dialogs.add(r);dialogStates.set(el,r);
 r.lifetime.cleanup.add(()=>{dialogs.delete(r);dialogStates.delete(el);closeDialog(r);});
 // Own light dismissal consistently, including browsers without closedby support.
 // Prevent the browser from also performing its independent pointer dismissal.
 el.setAttribute('closedby',policy==='none'?'none':'closerequest');
 const request=reason=>{
   if(!dialogWanted(r)||!el.open||modalStack.at(-1)!==r||policy==='none')return;
   deliver('cancel',{reason});
 };
 listen('cancel',e=>{e.preventDefault();if(recoveryTarget(document.activeElement))return;request('escape');});
 let pointer=null;
 const outside=e=>{const b=el.getBoundingClientRect();return e.target===el&&(e.clientX<b.left||e.clientX>b.right||e.clientY<b.top||e.clientY>b.bottom);};
 listen('pointerdown',e=>{pointer=policy==='any'&&e.button===0&&outside(e)?e.pointerId:null;});
 listen('pointerup',e=>{const dismiss=pointer!==null&&pointer===e.pointerId&&outside(e);pointer=null;if(dismiss)request('backdrop');});
 listen('pointercancel',()=>{pointer=null;});
}
"#;
