//! Browser history is a typed host service; actors never receive this API.
pub(super) fn emit(base: &super::ApplicationBase) -> String {
    emit_at(SOURCE, base)
}

pub(super) fn emit_embedded(base: &super::ApplicationBase) -> String {
    // Only neutral mounted targets select host IO. Keep the standalone source
    // and fragment-history transformation unchanged.
    let source = emit_at(EMBEDDED, base)
        .replace("history.", "pnHistory.")
        .replace("history[", "pnHistory[")
        .replace("location.", "pnLocation.")
        .replace("addEventListener('popstate',", "pnOnPopState(")
        .replace("pnHistory.go(-delta)", "pnRestoreHistory(delta)")
        .replace(
            "pnHistory.go(delta)",
            "pnCommitHistory(delta,state.position)",
        )
        .replace(
            "if(!allow){navigationBusy=false;return;}",
            "if(!allow){pnDenyHistory();return;}",
        )
        .replace(
            ".catch(()=>{navigationBusy=false;});",
            ".catch(pnDenyHistory);",
        )
        .replace(
            "try{if(!await allowNavigation(signal)||signal.aborted||!navigationCurrent())fail('CANCELLED');if(adapter==='history_push')historyPosition++;",
            "try{const allowed=await allowNavigation(signal);pnReconcileHistoryWrite();if(!allowed||signal.aborted||!navigationCurrent())fail('CANCELLED');if(adapter==='history_push')historyPosition++;",
        )
        .replace(
            "}finally{navigationBusy=false;}",
            "}finally{try{pnReconcileHistoryWrite();}finally{navigationBusy=false;}}",
        );
    format!("{MOUNTED_IO}\n{source}")
}

const MOUNTED_IO: &str = r#"
const pnVirtualNavigation=pnNavigation&&admitted.navigationHost!==null;
const pnLocation=pnVirtualNavigation?Object.freeze({
 get pathname(){return pnNavigationValue.pathname;},get search(){return pnNavigationValue.search;},get hash(){return '';},
 get href(){return 'https://interface.invalid'+pnNavigationValue.pathname+pnNavigationValue.search;},get origin(){return 'https://interface.invalid';}
}):location;
const pnHistory=pnVirtualNavigation?Object.freeze({
 get state(){return pnNavigationValue.state;},
 pushState(state,_title,url){pnNavigationIO('push',[pnNavigationState(state),url]);pnNavigationValue=pnReadNavigation();},
 replaceState(state,_title,url){pnNavigationIO('replace',[pnNavigationState(state),url.startsWith('https://interface.invalid/')?url.slice('https://interface.invalid'.length):url]);pnNavigationValue=pnReadNavigation();},
 go(delta){pnNavigationIO('go',[delta]);}
}):history;
let pnExpectedHistoryPosition=null;
function pnMoveHistory(position){
 pnNavigationValue=pnReadNavigation();const state=pnNavigationValue.state;
 if(state?.interfaceSession!==historySession){pnDispose();fail('PROTOCOL_ERROR');}
 const delta=position-state.position;
 if(delta){pnNavigationIO('go',[delta]);pnNavigationValue=pnReadNavigation();if(pnNavigationValue.state?.interfaceSession!==historySession||pnNavigationValue.state.position!==position){pnDispose();fail('PROTOCOL_ERROR');}}
 return delta!==0;
}
function pnTraverseHistory(position){
 pnExpectedHistoryPosition=position;const moved=pnMoveHistory(position);
 // A traversal already at its destination needs no host go notification.
 if(!moved)queueMicrotask(()=>{if(!pnRetired)try{pnNavigationListener();}catch{pnDispose();}});
}
function pnReconcileHistoryWrite(){
 if(!pnVirtualNavigation||pnRetired)return;
 // A programmatic mutation owns the busy interval. Supersede any restoration
 // awaiting a delayed notification, then write only at the committed cursor.
 historyBounce=null;pnExpectedHistoryPosition=null;pnMoveHistory(historyPosition);
}
const pnRestoreHistory=delta=>{if(pnVirtualNavigation)pnTraverseHistory(historyPosition);else pnHistory.go(-delta);};
const pnCommitHistory=(delta,position)=>{if(pnVirtualNavigation)pnTraverseHistory(position);else pnHistory.go(delta);};
function pnDenyHistory(){if(!pnVirtualNavigation||pnRetired){navigationBusy=false;return;}historyBounce=()=>{navigationBusy=false;};try{pnTraverseHistory(historyPosition);}catch{pnDispose();}}
const pnOnPopState=listener=>{if(pnVirtualNavigation)pnNavigationListener=()=>{
 pnNavigationValue=pnReadNavigation();const state=pnNavigationValue.state;
 // An unrelated or delayed traversal must not complete a pending restoration
 // or commit. Return to that exact IFC-owned entry before invoking its finish.
 if(historyBounce&&pnExpectedHistoryPosition!==null){if(state?.interfaceSession!==historySession||state.position!==pnExpectedHistoryPosition){pnTraverseHistory(pnExpectedHistoryPosition);return;}pnExpectedHistoryPosition=null;}
 listener({state});
};else addEventListener('popstate',listener);};
"#;

fn emit_at(source: &str, base: &super::ApplicationBase) -> String {
    if base.as_str() == "/" {
        return source.into();
    }
    let prefix = serde_json::to_string(base.as_str().trim_end_matches('/')).unwrap();
    let source = source
        .replace(
            "routeParse(plan,location.pathname+location.search)",
            "routeParse(plan,applicationLocation())",
        )
        .replace(" return url;\n}", " return applicationPrefix+url;\n}");
    format!(
        "const applicationPrefix={prefix};\nfunction applicationLocation(){{const path=location.pathname;if(!path.startsWith(applicationPrefix+'/'))return '';return path.slice(applicationPrefix.length)+location.search;}}\n{source}"
    )
}

macro_rules! source {
    ($read:literal, $begin:literal, $end:literal, $signal:literal, $live:literal) => { concat!(r#"
const historySubscribers=new Set();
const historyInitial="#,$read,r#",historyOwned=historyInitial&&typeof historyInitial.interfaceSession==='string'&&/^[0-9a-f-]{36}$/.test(historyInitial.interfaceSession)&&Number.isSafeInteger(historyInitial.position)&&historyInitial.position>=0;
const historySession=historyOwned?historyInitial.interfaceSession:crypto.randomUUID();let historyPosition=historyOwned?historyInitial.position:0,navigationBusy=false,historyBounce=null;
"#,$begin,r#"history.replaceState({interfaceSession:historySession,position:historyPosition},'',location.href);
const notifyHistory=()=>{for(const notify of historySubscribers)notify();};
"#,$begin,r#"addEventListener('popstate',e=>{
 if(historyBounce){const finish=historyBounce;historyBounce=null;finish();return;}
 const state=e.state;if(state?.interfaceSession!==historySession){notifyHistory();return;}
 const delta=state.position-historyPosition;if(!delta)return;
 if(navigationBusy){historyBounce=()=>{};history.go(-delta);return;}
 navigationBusy=true;
 // Restore the committed entry before asking, so cancellation does not create
 // entries or publish a speculative route to resource subscribers.
 historyBounce=()=>{const signal="#,$signal,r#";allowNavigation(signal).then(allow=>{
"#,$live,r#"   if(!allow){navigationBusy=false;return;}
   historyBounce=()=>{historyPosition=state.position;navigationBusy=false;notifyHistory();};history.go(delta);
 }).catch(()=>{navigationBusy=false;});};
 history.go(-delta);
});
"#,$end,r#"const routeReserved=new Set(['demo-api','index.html','app.js','app.css','ses.js','browser-test.js','ast.json','ir.json','flow.json','flow.svg','flow-allowed.svg','flow-contract.evidence.json','routes.json']);
function routeText(v){if(typeof v!=='string'||new TextEncoder().encode(v).length>__IFC_LIMIT_route_component_bytes__||/[\u0000-\u001f\u007f-\u009f]/.test(v))fail('ROUTE_VALUE');return v;}
function routeDecode(v,plus=false){return routeText(decodeURIComponent(plus?v.replace(/\+/g,' '):v));}
function routeParse(plan,url){try{
 if(new TextEncoder().encode(url).length>__IFC_LIMIT_route_url_bytes__||url.includes('#'))return null;
 const at=url.indexOf('?'),path=at<0?url:url.slice(0,at),query=at<0?'':url.slice(at+1);
 if(!path.startsWith('/')||path.startsWith('//')||path.includes('\\'))return null;
 const parts=path==='/'?[]:path.slice(1).split('/').map(p=>routeDecode(p));
 if(parts.length>__IFC_LIMIT_route_segments__||parts.some(p=>!p||p==='.'||p==='..')||routeReserved.has(parts[0]))return null;
 const route=plan.routes.find(r=>r.segments.length===parts.length&&r.segments.every((s,i)=>s.literal===null||s.literal===parts[i]));if(!route)return null;
 const value={};route.segments.forEach((s,i)=>{if(s.field!==null)value[s.field]=parts[i];});
 for(const q of Object.values(route.query))value[q.field]=null;
 const seen=new Set();if(query)for(const item of query.split('&')){
   const at=item.indexOf('='),key=routeDecode(at<0?item:item.slice(0,at),true),raw=routeDecode(at<0?'':item.slice(at+1),true);
   if(seen.has(key)||!Object.hasOwn(route.query,key))return null;seen.add(key);
   const q=route.query[key];let parsed=raw;
   if(q.kind==='number'){parsed=JSON.parse(raw);if(typeof parsed!=='number'||!Number.isFinite(parsed))return null;}
   if(q.kind==='bool'){if(raw!=='true'&&raw!=='false')return null;parsed=raw==='true';}
   value[q.field]=parsed;
 }
 return {tag:route.tag,value:route.payload?value:null};
}catch{return null;}}
function routeEncode(plan,value){
 const route=plan.routes.find(r=>r.tag===value.tag);if(!route)fail('ROUTE_VALUE');
 const encode=s=>encodeURIComponent(routeText(s)).replace(/[!'()*]/g,c=>'%'+c.charCodeAt(0).toString(16).toUpperCase());
 const path='/'+route.segments.map(s=>s.literal===null?encode(value.value[s.field]):s.literal).join('/');
 const query=[];for(const [key,q] of Object.entries(route.query)){const v=value.value[q.field];if(v!==null)query.push(encode(key)+'='+encode(String(v)));}
 const url=path+(query.length?'?'+query.join('&'):'');
 const result=routeParse(plan,url);if(result===null||JSON.stringify(typed(result,{record:plan.route_type}))!==JSON.stringify(typed(value,{record:plan.route_type})))fail('ROUTE_VALUE');
 // Browser URL canonicalization must preserve the admitted interpretation too.
 const resolved=new URL(url,location.href);if(resolved.origin!==location.origin||resolved.pathname+resolved.search!==url)fail('ROUTE_VALUE');
 return url;
}
async function historyRequest(op,arg,signal,onItem,navigationCurrent=()=>true){
 if(signal.aborted)fail('CANCELLED');const plan=op.provider.configuration,adapter=op.provider.adapter;
 const read=()=>{let route=routeParse(plan,location.pathname+location.search);if(route===null&&plan.fallback){route={tag:plan.fallback,value:null};history.replaceState({interfaceSession:historySession,position:historyPosition},'',routeEncode(plan,route));}return typed({route},op.output);};
 if(adapter==='history_watch'){
   if(!onItem)fail('HOST_SCHEMA');
   return new Promise((resolve,reject)=>{
     let queued=false,dirty=false,last=null;
     const cleanup=()=>{historySubscribers.delete(notify);signal.removeEventListener('abort',abort);};
     const abort=()=>{cleanup();resolve(null);};
     const notify=()=>{dirty=true;if(queued||signal.aborted)return;queued=true;queueMicrotask(async()=>{
       try{while(dirty&&!signal.aborted){dirty=false;const value=read(),key=JSON.stringify(value);if(key!==last){last=key;await onItem(value);}}}
       catch(e){cleanup();reject(e);}finally{queued=false;}
     });};
     historySubscribers.add(notify);signal.addEventListener('abort',abort,{once:true});notify();
   });
 }
 if(adapter!=='history_push'&&adapter!=='history_replace')fail('HOST_SCHEMA');
 const url=routeEncode(plan,arg);
 if(location.pathname+location.search+location.hash!==url){
   if(navigationBusy)fail('NAVIGATION_BUSY');navigationBusy=true;
   try{if(!await allowNavigation(signal)||signal.aborted||!navigationCurrent())fail('CANCELLED');if(adapter==='history_push')historyPosition++;history[adapter==='history_push'?'pushState':'replaceState']({interfaceSession:historySession,position:historyPosition},'',url);notifyHistory();}finally{navigationBusy=false;}
 }
 return typed({route:arg},op.output);
}
"#) };
}
pub(crate) const SOURCE: &str =
    source!("history.state", "", "", "new AbortController().signal", "");
// Functions remain available to checked native-route helpers, but an embedding
// mount cannot acquire history effects by merely including this module.
pub(crate) const EMBEDDED: &str = source!(
    "pnNavigation?history.state:null",
    "if(pnNavigation)",
    "",
    "owned.signal",
    "   if(pnRetired||signal.aborted){navigationBusy=false;return;}\n"
);
