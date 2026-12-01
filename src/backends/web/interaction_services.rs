//! Closed UIX-06 schemas. No browser access or source-provided adapter code.
use super::service_contracts as schema;
use crate::{
    Diagnostic,
    ast::*,
    providers::{Binding, Transport},
    values::references::Kind,
};

pub(crate) fn is_scroll(binding: &Binding, kind: OperationKind) -> bool {
    binding.transport == Transport::Host
        && kind == OperationKind::Mutation
        && binding.adapter.as_deref() == Some("scroll_to")
        && binding.path.is_empty()
        && binding.configuration.is_none()
}

pub(super) fn admit(p: &Program, op: &Operation, b: &Binding) -> Result<Binding, Diagnostic> {
    let error = |message| Diagnostic::new("HOST_SCHEMA", message, 0, 0);
    if !p.native_profile {
        return Err(Diagnostic::new(
            "UIX_PROFILE",
            "scroll_to requires web-uix-1",
            0,
            0,
        ));
    }
    let valid = schema::fields(p, &op.input).is_some_and(|input| {
        input.len() == 3
            && input.get("target") == Some(&Type::ElementRef(Kind::Element))
            && input
                .get("block")
                .is_some_and(|t| schema::enumeration(p, t, &["start", "center", "end", "nearest"]))
            && input
                .get("behavior")
                .is_some_and(|t| schema::enumeration(p, t, &["instant", "smooth"]))
    });
    if !is_scroll(b, op.kind)
        || !valid
        || !schema::result(p, &op.output, |t| {
            schema::enumeration(p, t, &["applied", "not_mounted"])
        })
    {
        return Err(error(
            "scroll_to requires {target:element_ref<element>,block:ScrollBlock,behavior:ScrollBehavior} -> Ok(ScrollStatus) | Error(ServiceError) with exact UIX-06 enums and no configuration",
        ));
    }
    Ok(b.clone())
}

pub(crate) const SOURCE: &str = r#"
const scrollMotions=new WeakMap();
function scrollStop(node){scrollMotions.get(node)?.finish(true);}
function scrollOwnMotion(node,target,top){
 const el=node.el,pixel=window.devicePixelRatio;
 const job={done:false,finish(stop=false){if(job.done)return;job.done=true;clearTimeout(job.timer);el.removeEventListener('scrollend',end);node.lifetime.cleanup.delete(cancel);target.lifetime.cleanup.delete(cancel);if(scrollMotions.get(node)===job)scrollMotions.delete(node);if(stop)el.scrollTo({top:el.scrollTop,left:el.scrollLeft,behavior:'instant'});}};
 // Native scrollend carries no motion identity: an earlier instant scroll can
 // complete after this listener attaches. Release only at this motion's planned
 // (already clamped) destination, comparing browser device-pixel rounding.
 // Unmatched events leave lifetime cancellation and the existing timeout owned.
 const cancel=()=>job.finish(true),end=()=>{if(Math.round(el.scrollTop*pixel)===Math.round(top*pixel))job.finish();};
 scrollMotions.set(node,job);node.lifetime.cleanup.add(cancel);target.lifetime.cleanup.add(cancel);el.addEventListener('scrollend',end);
 job.timer=setTimeout(cancel,__IFC_LIMIT_focus_timeout_ms__);return job;
}
function scrollGeometrySupported(target,scroller){
 // Rectangles and scroll offsets use different spaces under transforms/zoom.
 // Refuse those spaces instead of scrolling an unregistered outer ancestor.
 if(target.getClientRects().length!==1||scroller.getClientRects().length!==1)return false;
 let depth=0,inside=true;for(let el=target;el;el=el.parentElement){if(++depth>__IFC_LIMIT_render_depth__)return false;if(el===scroller)inside=false;const s=getComputedStyle(el);if(s.transform!=='none'||s.perspective!=='none'||s.translate!=='none'||s.rotate!=='none'||s.scale!=='none'||Number(s.zoom)!==1||s.writingMode!=='horizontal-tb'||el===scroller&&s.flexDirection==='column-reverse')return false;if(inside&&(['sticky','fixed'].includes(s.position)||s.position==='absolute'&&!scroller.contains(el.offsetParent)))return false;}
 return true;
}
function scrollOperation(op){return op.kind==='mutation'&&op.provider.transport==='host'&&op.provider.adapter==='scroll_to'&&op.provider.path===''&&op.provider.configuration==null;}
function scrollRequest(a,arg,signal,evidence){
 evidence.dispatched=false;evidence.refused=false;
 if(!a?.live||signal.aborted)fail('CANCELLED');
 try{
  flushViews();if(a.lastRenderSucceeded===false)return focusError('invalid_input','The candidate view was rejected.');
  const meta=referenceMeta(a,arg.target),actual=meta.state.aliases.get(meta)||meta,m=meta.state.mounted.get(actual);
  if(!m)return focusOk('not_mounted');
  const target=m.facts.node,read=referencePresentationReader();
  if(!target.live||!target.lifetime.live||!a.root.contains(target.el)||!read(target).visible)return focusOk('not_mounted');
  const modal=modalStack.findLast(r=>r.live&&r.el.isConnected&&r.el.open&&r.el.matches(':modal'));
  if(modal&&!modal.el.contains(target.el))return focusError('denied','The target is outside the active modal.');
  let scroller=target.referenceParent;
  for(let depth=0;scroller&&scroller.n.attrs?.['scroll-root']!=='true';depth++){if(depth>=__IFC_LIMIT_render_depth__)return focusError('limit_exceeded','The scroll ancestry is too deep.');scroller=scroller.referenceParent;}
  if(!scroller||!scroller.live||!scroller.lifetime.live||!a.root.contains(scroller.el)||!read(scroller).visible)return focusError('invalid_input','The target has no mounted owning scroller.');
  const registered=[...a.references.mounted.entries()].some(([meta,entry])=>meta.kind==='scroll_container'&&entry.facts.node===scroller);
  if(!registered)return focusError('invalid_input','The owning scroller is not registered.');
  if(modal&&!modal.el.contains(scroller.el))return focusError('denied','The scroller is outside the active modal.');
  if(!scrollGeometrySupported(target.el,scroller.el))return focusError('unsupported','Scrolling requires a single scroll-relative box in an untransformed horizontal writing space with a forward vertical origin.');
  const el=scroller.el,box=el.getBoundingClientRect(),rect=target.el.getBoundingClientRect();
  const top=scrollPosition(el.scrollTop,rect.top-box.top-el.clientTop+el.scrollTop,rect.height,el.clientHeight,el.scrollHeight,arg.block);
  if(signal.aborted||!a.live)fail('CANCELLED');
  const behavior=arg.behavior==='smooth'&&!matchMedia('(prefers-reduced-motion:reduce)').matches?'smooth':'instant';
  evidence.dispatched=true;scrollStop(scroller);const motion=behavior==='smooth'?scrollOwnMotion(scroller,target,top):null;
  try{el.scrollTo({top,left:el.scrollLeft,behavior});}catch(error){motion?.finish();throw error;}
  return focusOk('applied');
 }catch(error){if(evidence.dispatched||error?.code==='CANCELLED')throw error;if(error?.code==='REFERENCE_RETIRED')return focusError('stale_owner','The target owner has retired.');if(error?.code==='REFERENCE_LIMIT')return focusError('limit_exceeded','The reference budget is exhausted.');if(['REFERENCE_OWNER','VALUE_REJECTED','REFERENCE_KIND'].includes(error?.code))return focusError('invalid_input','The target is not an owned element reference.');return focusError('io_failure','The browser could not inspect the scroll target.','explicit');}
}
"#;
