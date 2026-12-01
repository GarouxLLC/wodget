//! Closed browser-service contracts. Browser effects are emitted separately.
use crate::{Diagnostic, ast::*, providers::Binding};
use serde::Deserialize;
use std::collections::BTreeMap;
fn error(message: &str) -> Diagnostic {
    Diagnostic::new("HOST_SCHEMA", message, 1, 1)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preference {
    namespace: String,
    key: String,
    session: String,
    version: u32,
    max_bytes: usize,
    #[serde(default)]
    #[serde(rename = "scope")]
    _scope: PreferenceScope,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PreferenceScope {
    #[default]
    Actor,
    Application,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shortcut {
    key: String,
    #[serde(default)]
    ctrl: bool,
    #[serde(default)]
    alt: bool,
    #[serde(default)]
    shift: bool,
    #[serde(default)]
    meta: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct External {
    hosts: Vec<String>,
}
pub(crate) fn admit(p: &Program, op: &Operation, b: &Binding) -> Result<Binding, Diagnostic> {
    let fields = |t: &Type| -> Option<BTreeMap<String, Type>> {
        let Type::Record(n) = t else { return None };
        Some(
            p.records
                .iter()
                .find(|r| &r.name == n)?
                .fields
                .iter()
                .map(|f| (f.name.clone(), f.ty.clone()))
                .collect(),
        )
    };
    let shape = |items: &[(&str, Type)]| {
        Some(
            items
                .iter()
                .map(|(n, t)| (n.to_string(), t.clone()))
                .collect::<BTreeMap<_, _>>(),
        )
    };
    let adapter = b.adapter.as_deref().unwrap_or("");
    if matches!(adapter, "session_info" | "session_end") {
        let config = b
            .configuration
            .as_ref()
            .ok_or_else(|| error("session service requires explicit mode"))?;
        let valid = config == &serde_json::json!({"mode":"synthetic"});
        if !valid
            || fields(&op.input) != shape(&[])
            || (adapter == "session_info"
                && (op.kind != OperationKind::Query
                    || fields(&op.output)
                        != shape(&[
                            ("available", Type::Bool),
                            ("principal", Type::Text),
                            ("name", Type::Text),
                        ])))
            || (adapter == "session_end"
                && (op.kind != OperationKind::Mutation || fields(&op.output) != shape(&[])))
        {
            return Err(error("invalid session service contract"));
        }
        return Ok(b.clone());
    }
    if adapter == "external_open" {
        let c: External = serde_json::from_value(
            b.configuration
                .clone()
                .ok_or_else(|| error("external links require allowed HTTPS hosts"))?,
        )
        .map_err(|_| error("invalid external URL policy"))?;
        if op.kind != OperationKind::Mutation
            || op.input != Type::Text
            || fields(&op.output) != shape(&[])
            || c.hosts.is_empty()
            || c.hosts.len() > crate::limits::external_hosts()
            || c.hosts.iter().any(|h| {
                h.len() > crate::limits::external_host_bytes()
                    || h.is_empty()
                    || !h
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b))
                    || h.starts_with('.')
                    || h.ends_with('.')
                    || h.contains("..")
            })
        {
            return Err(error(
                "external_open requires text -> empty record and 1..32 exact HTTPS hosts",
            ));
        }
        return Ok(b.clone());
    }
    if adapter.starts_with("preference_") {
        let c: Preference = serde_json::from_value(b.configuration.clone().ok_or_else(|| {
            error("preferences require declared namespace, key, session, version and max_bytes")
        })?)
        .map_err(|_| error("invalid preference configuration"))?;
        let token = |s: &str| {
            !s.is_empty()
                && s.len() <= crate::limits::preference_name_bytes()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        };
        let output = fields(&op.output)
            .ok_or_else(|| error("preference output must be {value:option<T>}"))?;
        let Some(Type::Option(value)) = output.get("value") else {
            return Err(error("preference output must be {value:option<T>}"));
        };
        if output.len() != 1
            || !token(&c.namespace)
            || !token(&c.key)
            || !token(&c.session)
            || c.version == 0
            || !(1..=crate::limits::preference_bytes()).contains(&c.max_bytes)
            || !(adapter == "preference_read"
                && op.kind == OperationKind::Query
                && fields(&op.input) == shape(&[])
                || adapter == "preference_write"
                    && op.kind == OperationKind::Mutation
                    && op.input == **value)
        {
            return Err(error("invalid preference schema or bounded session key"));
        }
        return Ok(b.clone());
    }
    let (input, output) = match adapter {
        "shortcut" => {
            let c: Shortcut = serde_json::from_value(
                b.configuration
                    .clone()
                    .ok_or_else(|| error("shortcut requires key/modifier configuration"))?,
            )
            .map_err(|_| error("invalid shortcut configuration"))?;
            if c.key.is_empty()
                || c.key.len() > crate::limits::shortcut_key_bytes()
                || c.key.chars().any(char::is_control)
                || !(c.ctrl
                    || c.alt
                    || c.shift
                    || c.meta
                    || c.key == "Escape"
                    || c.key.starts_with('F'))
            {
                return Err(error(
                    "shortcut requires an explicit modified key or function/Escape key",
                ));
            }
            (shape(&[("enabled", Type::Bool)]), shape(&[]))
        }
        "visibility" => (
            shape(&[("enabled", Type::Bool), ("threshold", Type::Number)]),
            shape(&[("visible", Type::Bool)]),
        ),
        "relative_clock" => (
            shape(&[("interval_ms", Type::Number)]),
            shape(&[("now", Type::Number)]),
        ),
        "navigation_guard" => (
            shape(&[
                ("dirty", Type::Bool),
                ("answer", Type::Number),
                ("allow", Type::Bool),
            ]),
            shape(&[("id", Type::Number)]),
        ),
        _ => return Err(error("unknown browser service")),
    };
    if op.kind != OperationKind::View
        || fields(&op.input) != input
        || fields(&op.output) != output
        || adapter != "shortcut" && b.configuration.is_some()
    {
        return Err(error("browser service schema/configuration mismatch"));
    }
    Ok(b.clone())
}
macro_rules! services_begin { () => { r#"
async function browserRequest(op,arg,signal,onItem,evidence,context,navigationCurrent=()=>true){
 const adapter=op.provider.adapter;
 if(['editor_command','editor_state'].includes(adapter))return editorServiceRequest(op,arg,signal,evidence);
 if(['document_parse','document_export'].includes(adapter))return documentServiceRequest(op,arg,signal,context);
 if(['clipboard_write','print_page'].includes(adapter)){
   evidence.dispatched=false;evidence.refused=false;
   if(!activationOperation(op))fail('CAP_DENIED');
   return focusError('activation_required','Use a native activation binding for this operation.');
 }
 if(adapter==='scroll_to'){
   if(!scrollOperation(op))fail('CAP_DENIED');
   return scrollRequest(actors.get(op.actor),arg,signal,evidence);
 }
 if(adapter==='focus'){
   if(!focusOperation(op))fail('CAP_DENIED');
   return focusRequest(actors.get(op.actor),arg,signal,evidence);
 }
"# }; }
macro_rules! legacy_session { () => { r#" if(adapter==='session_info'){
  return {available:sessionStorage.getItem('interface-signed-out')!=='yes',principal:'user:local:synthetic-user',name:'Synthetic member'};
 }
 if(adapter==='session_end'){
  sessionStorage.setItem('interface-signed-out','yes');
  return {};
 }
"# }; }
macro_rules! services_navigation { () => { r#" if(adapter==='external_open'){const url=externalUrl(op.provider.configuration,arg);if(!await allowNavigation(signal)||signal.aborted||!navigationCurrent())fail('CANCELLED');approveDocumentUnload();try{location.assign(url);}catch(e){revokeDocumentUnload();throw e;}return {};}
 if(!adapter.startsWith('preference_'))return historyRequest(op,arg,signal,onItem,navigationCurrent);
"# }; }
macro_rules! legacy_preferences { () => { r#" if(signal.aborted)fail('CANCELLED');
 const c=op.provider.configuration,key=JSON.stringify(['interface-preference',c.namespace,c.session,c.version,c.scope==='application'?['application']:['actor',op.actor],c.key,op.output]);preferenceKeys.add(key);
 try{
   if(adapter==='preference_write'){const value=JSON.stringify(typed({value:arg},op.output));if(utf8(value)>c.max_bytes)fail('VALUE_REJECTED');sessionStorage.setItem(key,value);return {value:arg};}
   const raw=sessionStorage.getItem(key);if(raw===null)return {value:null};if(utf8(raw)>c.max_bytes)fail('VALUE_REJECTED');return typed(JSON.parse(raw),op.output);
 }catch(e){if(typeof e?.code==='string')throw e;fail('PREFERENCE_UNAVAILABLE');}
"# }; }
macro_rules! services_end { () => { r#"}
function externalUrl(plan,value){if(typeof value!=='string'||utf8(value)>__IFC_LIMIT_text_bytes__||/[\u0000-\u0020\u007f\\]/.test(value))fail('EXTERNAL_URL');let url;try{url=new URL(value);}catch{fail('EXTERNAL_URL');}if(url.protocol!=='https:'||url.username||url.password||url.port||!plan.hosts.includes(url.hostname))fail('EXTERNAL_URL');return url.href;}
hostAdapters.shortcut={validate(){},create(root,emit,{signal,configuration:c}){
 let active=false,current={enabled:false};
 const key=e=>{if(recoveryTarget(e.target)||!active||!current.enabled||!visibleOwner(root)||e.defaultPrevented||e.repeat||e.isComposing||e.target.closest?.('input,textarea,select,[contenteditable]'))return;
   const modal=modalStack.at(-1);if(modal&&!modal.el.contains(root))return;
   if(e.key.toLowerCase()===c.key.toLowerCase()&&!!e.ctrlKey===!!c.ctrl&&!!e.altKey===!!c.alt&&!!e.shiftKey===!!c.shift&&!!e.metaKey===!!c.meta){e.preventDefault();emit({});}};
 return {update(v){current=v;},activate(){active=true;document.addEventListener('keydown',key,{signal});},dispose(){active=false;}};
}};
hostAdapters.visibility={validate(v){if(!Number.isFinite(v.threshold)||v.threshold<0||v.threshold>1)fail('VISIBILITY_RANGE');},create(root,emit){
 let active=false,current=null,observer=null,last=null;
 const restart=()=>{observer?.disconnect();observer=null;last=null;if(!active||!current?.enabled)return;observer=new IntersectionObserver(entries=>{if(!active||!current.enabled)return;for(const e of entries){const visible=e.isIntersecting&&e.intersectionRatio>=current.threshold;if(visible!==last){last=visible;emit({visible});}}},{threshold:current.threshold});observer.observe(root);};
 return {update(v){current=v;restart();},activate(){active=true;restart();},dispose(){active=false;observer?.disconnect();}};
}};
hostAdapters.relative_clock={validate(v){if(!Number.isSafeInteger(v.interval_ms)||v.interval_ms<__IFC_LIMIT_clock_min_ms__||v.interval_ms>__IFC_LIMIT_clock_max_ms__)fail('CLOCK_RANGE');},create(root,emit){
 let active=false,current=null,handle=null;
 const restart=()=>{clearInterval(handle);if(active&&current){queueMicrotask(()=>{if(active)emit({now:Math.floor(Date.now()/1000)});});handle=setInterval(()=>{if(active)emit({now:Math.floor(Date.now()/1000)});},current.interval_ms);}};
 return {update(v){current=v;restart();},activate(){active=true;restart();},dispose(){active=false;clearInterval(handle);}};
}};
let guardId=0,approvedDocumentUnload=false,unloadPermitTimer=null;const navigationGuards=new Set();
function revokeDocumentUnload(){approvedDocumentUnload=false;clearTimeout(unloadPermitTimer);unloadPermitTimer=null;}
function approveDocumentUnload(){revokeDocumentUnload();approvedDocumentUnload=true;unloadPermitTimer=setTimeout(revokeDocumentUnload,1000);}
function guardUnload(e){if(approvedDocumentUnload){revokeDocumentUnload();return;}if([...navigationGuards].some(g=>g.dirty())){e.preventDefault();e.returnValue='';}}
hostAdapters.navigation_guard={validate(v){if(!Number.isSafeInteger(v.answer)||v.answer<0)fail('GUARD_ANSWER');},create(root,emit,{actor,readCurrent}){
 let current={dirty:false,answer:0,allow:false},active=false,pending=null;
 const guard={actor,dirty:()=>active&&current.dirty,ask(signal){if(!active||!current.dirty)return Promise.resolve(true);if(pending)return Promise.resolve(false);return new Promise(resolve=>{const id=++guardId;const finish=answer=>{if(pending?.id!==id)return;signal.removeEventListener('abort',abort);pending=null;resolve(answer);};const abort=()=>finish(false);pending={id,finish};signal.addEventListener('abort',abort,{once:true});if(signal.aborted)abort();else queueMicrotask(()=>{if(pending?.id===id)emit({id});});});}};
 guard.reloadDirty=()=>{if(!active)return false;try{return !!readCurrent().dirty;}catch{return true;}};
 return {update(v){current=v;if(pending&&v.answer===pending.id)pending.finish(v.allow);},activate(){active=true;navigationGuards.add(guard);addEventListener('beforeunload',guardUnload);},dispose(){active=false;navigationGuards.delete(guard);if(!navigationGuards.size){removeEventListener('beforeunload',guardUnload);revokeDocumentUnload();}pending?.finish(false);}};
}};
async function allowNavigation(signal){for(const guard of [...navigationGuards])if(!await guard.ask(signal))return false;return !signal.aborted;}
"# }; }
pub(crate) const SOURCE: &str = concat!(
    services_begin!(),
    legacy_session!(),
    services_navigation!(),
    legacy_preferences!(),
    services_end!()
);
pub(crate) const EMBEDDED: &str = concat!(
    services_begin!(),
    r#" if(['session_info','session_end'].includes(adapter))fail('CAP_DENIED');
"#,
    services_navigation!(),
    r#" if(signal.aborted||pnRetired)fail('CANCELLED');
 const c=op.provider.configuration;if(c.scope==='application')pnRelayRequire(op.actor,adapter==='preference_write'?'preference_write':'preference_read',op.name);
 const key=JSON.stringify(['interface-pn-preference',metadata.approval_digest,pnStorageScope,c.namespace,c.session,c.version,c.scope==='application'?['application']:['actor',op.actor],c.key,op.output]);pnPreferenceKeys.add(key);
 try{
   if(adapter==='preference_write'){const value=JSON.stringify(typed({value:arg},op.output));if(utf8(value)>c.max_bytes)fail('VALUE_REJECTED');sessionStorage.setItem(key,value);return {value:arg};}
   const raw=sessionStorage.getItem(key);if(raw===null)return {value:null};if(utf8(raw)>c.max_bytes)fail('VALUE_REJECTED');return typed(JSON.parse(raw),op.output);
 }catch(e){if(typeof e?.code==='string')throw e;fail('PREFERENCE_UNAVAILABLE');}
"#,
    services_end!(),
);
