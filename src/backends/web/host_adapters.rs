//! Trusted adapter registry. Language authors pass typed values and receive typed events.
use crate::{
    Diagnostic,
    ast::{Operation, OperationKind, Program, Type},
};
use std::collections::BTreeMap;

pub(crate) fn document_effects(
    binding: &crate::providers::Binding,
    kind: OperationKind,
) -> crate::analysis::DocumentEffects {
    let reader = super::document_reader::registered(binding, kind)
        || super::document_reader_v2::registered(binding, kind);
    crate::analysis::DocumentEffects {
        reader_links: reader,
        images: reader
            || kind == OperationKind::View && super::document_editor::registered(binding, kind),
    }
}
fn is_focus(binding: &crate::providers::Binding, kind: OperationKind) -> bool {
    binding.transport == crate::providers::Transport::Host
        && kind == OperationKind::Mutation
        && binding.adapter.as_deref() == Some("focus")
        && binding.path.is_empty()
        && binding.configuration.is_none()
}

pub(crate) fn observes_view_commit(
    binding: &crate::providers::Binding,
    kind: OperationKind,
) -> bool {
    is_focus(binding, kind)
        || super::interaction_services::is_scroll(binding, kind)
        || kind != OperationKind::View && super::document_editor::registered(binding, kind)
}

pub(crate) fn observes_modality(binding: &crate::providers::Binding, kind: OperationKind) -> bool {
    is_focus(binding, kind)
        || super::interaction_services::is_scroll(binding, kind)
        || kind != OperationKind::View && super::document_editor::registered(binding, kind)
}

pub(crate) fn changes_browser_focus(
    binding: &crate::providers::Binding,
    kind: OperationKind,
) -> bool {
    // Actor-owned references contain the target, not the effect on document
    // focus. Full signature validation remains a separate admission boundary.
    is_focus(binding, kind)
        || kind == OperationKind::Mutation && super::document_editor::registered(binding, kind)
}

pub(crate) fn focusable_view(binding: &crate::providers::Binding, kind: OperationKind) -> bool {
    binding.transport == crate::providers::Transport::Host
        && kind == OperationKind::View
        && binding.path.is_empty()
        && matches!(
            binding.adapter.as_deref(),
            Some(
                "canvas_points"
                    | "force_graph"
                    | "document_reader"
                    | "document_reader_v2"
                    | "document_editor",
            )
        )
}

pub(crate) fn events_observe_modality(
    binding: &crate::providers::Binding,
    kind: OperationKind,
) -> bool {
    // These registered views emit native pointer/keyboard input. Shortcut
    // explicitly consults the modal stack; canvas input is browser-modal.
    // Full schema/configuration validation remains independent of this semantic
    // classification. The portable binding boundary rejects host paths.
    binding.transport == crate::providers::Transport::Host
        && kind == OperationKind::View
        && binding.path.is_empty()
        && matches!(
            binding.adapter.as_deref(),
            Some(
                "canvas_points"
                    | "force_graph"
                    | "shortcut"
                    | "document_reader"
                    | "document_reader_v2"
                    | "document_editor"
            )
        )
}

pub(crate) fn changes_browser_defaults(
    binding: &crate::providers::Binding,
    kind: OperationKind,
) -> bool {
    // Both adapters call preventDefault before delivering an author callback.
    // Keep this independently selected from modality for future adapter kinds.
    binding.transport == crate::providers::Transport::Host
        && kind == OperationKind::View
        && binding.path.is_empty()
        && matches!(
            binding.adapter.as_deref(),
            Some(
                "canvas_points"
                    | "force_graph"
                    | "shortcut"
                    | "document_reader"
                    | "document_reader_v2"
                    | "document_editor"
            )
        )
}

pub(crate) fn input_port(
    binding: &crate::providers::Binding,
    kind: OperationKind,
) -> crate::providers::InputPort {
    use crate::providers::InputPort;
    if super::document_editor::registered(binding, kind) {
        return if kind == OperationKind::View {
            InputPort::EditorView
        } else {
            InputPort::ActorLocal
        };
    }
    if super::document_reader::registered(binding, kind)
        || super::document_reader_v2::registered(binding, kind)
    {
        InputPort::BundledView
    } else if is_focus(binding, kind) || super::interaction_services::is_scroll(binding, kind) {
        InputPort::ActorLocal
    } else {
        InputPort::Portable
    }
}

/// `disclosure` was the label system's approval member of a host adapter
/// configuration. No adapter has such a member, and one that is written is
/// rejected by name before the adapter reads its configuration: it is never
/// reported as an unknown member and never accepted without effect.
///
/// A policy document is rejected for the member when it is read, by the name
/// of its providers entry (`check::removed_policy_member`). What reaches this
/// check is a configuration written in a source host declaration, or one set
/// on a policy value after it was read. Either way the capability is what can
/// be named, at its host declaration when it has one.
pub(crate) fn removed_configuration(
    op: &Operation,
    binding: &crate::providers::Binding,
) -> Result<(), Diagnostic> {
    if binding
        .configuration
        .as_ref()
        .and_then(serde_json::Value::as_object)
        .is_some_and(|members| members.contains_key("disclosure"))
    {
        let span = op.host.as_ref().map_or(op.span, |host| host.span);
        return Err(crate::removed::diagnostic(
            &format!(
                "the `disclosure` member of the host configuration of capability `{}`",
                op.name
            ),
            span.line,
            span.column,
        )
        .at_span(span));
    }
    Ok(())
}

pub(crate) fn validate(
    program: &Program,
    op: &Operation,
    binding: &crate::providers::Binding,
) -> Result<crate::providers::Binding, Diagnostic> {
    use crate::providers::host::HostAdapter as H;
    removed_configuration(op, binding)?;
    // The closed registry and this exhaustive dispatch must change together.
    // Individual signature/effect validators remain the authority boundary.
    match binding.adapter.as_deref().and_then(H::parse) {
        Some(H::DocumentEditor | H::EditorCommand | H::EditorState) => {
            return super::document_editor::admit(program, op, binding);
        }
        Some(H::DocumentReaderV2) => {
            return super::document_reader_v2::admit(program, op, binding);
        }
        Some(H::DocumentReader) => {
            return super::document_reader::admit(program, op, binding);
        }
        Some(H::DocumentParse | H::DocumentExport) => {
            return super::documents::admit(program, op, binding);
        }
        Some(H::ClipboardWrite | H::PrintPage) => {
            return super::activation::admit(program, op, binding);
        }
        Some(H::Focus) => return super::focus::admit(program, op, binding),
        Some(H::ScrollTo) => {
            return super::interaction_services::admit(program, op, binding);
        }
        Some(
            H::Shortcut
            | H::SessionInfo
            | H::SessionEnd
            | H::Visibility
            | H::RelativeClock
            | H::NavigationGuard
            | H::PreferenceRead
            | H::PreferenceWrite
            | H::ExternalOpen,
        ) => return super::services::admit(program, op, binding),
        Some(H::TimerOnce) => return super::timers::admit(program, op, binding),
        Some(H::TimerCountdown) => return super::countdown::admit(program, op, binding),
        Some(H::HistoryWatch | H::HistoryPush | H::HistoryReplace) => {
            return super::navigation::admit(program, op, binding);
        }
        Some(H::CanvasPoints) => (),
        Some(H::ForceGraph) => return admit_force_graph(program, op, binding),
        None => {
            return Err(Diagnostic::new(
                "PROVIDER_BINDING",
                "unknown host adapter",
                1,
                1,
            ));
        }
    }
    if op.kind != OperationKind::View || binding.configuration.is_some() {
        return Err(Diagnostic::new(
            "PROVIDER_BINDING",
            "unknown host adapter",
            1,
            1,
        ));
    }
    let required = BTreeMap::from([
        (
            "CanvasPoint",
            BTreeMap::from([
                ("id", Type::Text),
                ("label", Type::Text),
                ("x", Type::Number),
                ("y", Type::Number),
            ]),
        ),
        (
            "CanvasScene",
            BTreeMap::from([
                (
                    "points",
                    Type::List(Box::new(Type::Record("CanvasPoint".into()))),
                ),
                ("selected", Type::Text),
            ]),
        ),
        ("CanvasPick", BTreeMap::from([("id", Type::Text)])),
    ]);
    if op.input != Type::Record("CanvasScene".into())
        || op.output != Type::Record("CanvasPick".into())
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "canvas_points requires CanvasScene -> CanvasPick",
            1,
            1,
        ));
    }
    for (name, fields) in required {
        let actual = program.records.iter().find(|r| r.name == name).map(|r| {
            r.fields
                .iter()
                .map(|f| (f.name.as_str(), f.ty.clone()))
                .collect()
        });
        if actual.as_ref() != Some(&fields) {
            return Err(Diagnostic::new(
                "HOST_SCHEMA",
                format!("invalid adapter schema {name}"),
                1,
                1,
            ));
        }
    }
    Ok(binding.clone())
}

fn admit_force_graph(
    program: &Program,
    op: &Operation,
    binding: &crate::providers::Binding,
) -> Result<crate::providers::Binding, Diagnostic> {
    if op.kind != OperationKind::View || binding.configuration.is_some() {
        return Err(Diagnostic::new(
            "PROVIDER_BINDING",
            "unknown host adapter",
            1,
            1,
        ));
    }
    let required = BTreeMap::from([
        (
            "ForceNode",
            BTreeMap::from([
                ("id", Type::Text),
                ("label", Type::Text),
                ("group", Type::Text),
                ("radius", Type::Number),
                ("weight", Type::Number),
                ("x", Type::Number),
                ("y", Type::Number),
                ("pinned", Type::Bool),
                ("highlighted", Type::Bool),
                ("dimmed", Type::Bool),
            ]),
        ),
        (
            "ForceLink",
            BTreeMap::from([
                ("id", Type::Text),
                ("source", Type::Text),
                ("target", Type::Text),
                ("weight", Type::Number),
                ("label", Type::Text),
                ("highlighted", Type::Bool),
                ("dimmed", Type::Bool),
            ]),
        ),
        (
            "ForceGraphScene",
            BTreeMap::from([
                (
                    "nodes",
                    Type::List(Box::new(Type::Record("ForceNode".into()))),
                ),
                (
                    "links",
                    Type::List(Box::new(Type::Record("ForceLink".into()))),
                ),
                ("selected_node", Type::Text),
                ("selected_link", Type::Text),
                ("charge", Type::Number),
                ("link_distance", Type::Number),
                ("gravity", Type::Number),
                ("collision", Type::Number),
                ("show_labels", Type::Bool),
                ("show_arrows", Type::Bool),
                ("paused", Type::Bool),
                ("command", Type::Text),
                ("command_seq", Type::Number),
            ]),
        ),
        (
            "ForceGraphEvent",
            BTreeMap::from([
                ("kind", Type::Text),
                ("node_id", Type::Text),
                ("link_id", Type::Text),
                ("x", Type::Number),
                ("y", Type::Number),
                ("pinned", Type::Bool),
            ]),
        ),
    ]);
    if op.input != Type::Record("ForceGraphScene".into())
        || op.output != Type::Record("ForceGraphEvent".into())
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "force_graph requires ForceGraphScene -> ForceGraphEvent",
            1,
            1,
        ));
    }
    for (name, fields) in required {
        let actual = program.records.iter().find(|r| r.name == name).map(|r| {
            r.fields
                .iter()
                .map(|f| (f.name.as_str(), f.ty.clone()))
                .collect()
        });
        if actual.as_ref() != Some(&fields) {
            return Err(Diagnostic::new(
                "HOST_SCHEMA",
                format!("invalid adapter schema {name}"),
                1,
                1,
            ));
        }
    }
    Ok(binding.clone())
}

pub(crate) const SOURCE: &str = r#"
const hostAdapters={canvas_points:{validate(value){const ids=new Set();for(const p of value.points){if(ids.has(p.id))fail('DUPLICATE_KEY');ids.add(p.id);}},create:(root,emit,scope)=>{
 const {signal,onDispose}=scope;
 const canvas=document.createElement('canvas');canvas.tabIndex=0;canvas.setAttribute('aria-label','Point plot. Use left and right arrows to select a point.');canvas.style.width='100%';canvas.style.height='240px';root.append(canvas);onDispose(()=>canvas.remove());
 const context=canvas.getContext('2d');if(!context)fail('HOST_UNAVAILABLE');let scene={points:[],selected:''},active=0,live=true;
 const position=p=>[20+Math.min(100,Math.max(0,p.x))*(canvas.width-40)/100,20+Math.min(100,Math.max(0,p.y))*(canvas.height-40)/100];
 const draw=()=>{if(!live)return;canvas.width=Math.max(100,Math.min(2048,root.clientWidth||480));canvas.height=240;context.fillStyle='#edf4ee';context.fillRect(0,0,canvas.width,canvas.height);context.font='12px system-ui';for(const p of scene.points){const [x,y]=position(p);context.beginPath();context.arc(x,y,p.id===scene.selected?9:6,0,Math.PI*2);context.fillStyle=p.id===scene.selected?'#1d4ed8':'#477f5a';context.fill();context.fillStyle='#21352e';context.fillText(p.label,x+12,y+4);}};
 const choose=index=>{if(!live||!scene.points.length)return;active=(index+scene.points.length)%scene.points.length;emit({id:scene.points[active].id});};
 canvas.addEventListener('keydown',e=>{if(e.key==='ArrowRight'||e.key==='ArrowLeft'){e.preventDefault();choose(active+(e.key==='ArrowRight'?1:-1));}else if(e.key==='Enter')choose(active);},{signal});
 canvas.addEventListener('click',e=>{const rect=canvas.getBoundingClientRect(),x=(e.clientX-rect.left)*canvas.width/rect.width,y=(e.clientY-rect.top)*canvas.height/rect.height;let nearest=-1,distance=Infinity;scene.points.forEach((p,i)=>{const [px,py]=position(p),d=(x-px)**2+(y-py)**2;if(d<distance){distance=d;nearest=i;}});if(nearest>=0)choose(nearest);},{signal});
 const observer=new ResizeObserver(draw);onDispose(()=>observer.disconnect());observer.observe(root);
 return {update(value){scene=value;active=Math.max(0,scene.points.findIndex(p=>p.id===scene.selected));draw();},dispose(){live=false;observer.disconnect();canvas.remove();}};
}}};
"#;
pub(crate) const FORCE_GRAPH_SOURCE: &str = r#"
const hostAdapters={force_graph:{validate(value){const ids=new Set();for(const n of value.nodes){if(ids.has(n.id))fail('DUPLICATE_KEY');ids.add(n.id);}},create:(root,emit,scope)=>{
 const {signal,onDispose}=scope;
 const canvas=document.createElement('canvas');canvas.tabIndex=0;canvas.style.width='100%';canvas.style.height='540px';canvas.style.display='block';root.append(canvas);onDispose(()=>canvas.remove());
 const ctx=canvas.getContext('2d');if(!ctx)fail('HOST_UNAVAILABLE');let scene={nodes:[],links:[],selected_node:'',selected_link:'',charge:-340,link_distance:105,gravity:0.045,collision:10,show_labels:true,show_arrows:true,paused:false,command:'',command_seq:0},live=true,active=0;
 const draw=()=>{if(!live)return;canvas.width=Math.max(320,Math.min(2048,root.clientWidth||800));canvas.height=540;ctx.fillStyle='#f8fafc';ctx.fillRect(0,0,canvas.width,canvas.height);const byId=new Map(scene.nodes.map(n=>[n.id,n]));const cx=canvas.width/2,cy=canvas.height/2;ctx.strokeStyle='#94a3b8';for(const l of scene.links){const a=byId.get(l.source),b=byId.get(l.target);if(!a||!b)continue;ctx.beginPath();ctx.moveTo(cx+a.x,cy+a.y);ctx.lineTo(cx+b.x,cy+b.y);ctx.stroke();}ctx.font='600 11px system-ui';for(const n of scene.nodes){ctx.beginPath();ctx.arc(cx+n.x,cy+n.y,n.radius||12,0,Math.PI*2);ctx.fillStyle=n.id===scene.selected_node?'#0f172a':'#2563eb';ctx.fill();ctx.fillStyle='#0f172a';ctx.fillText(n.label,cx+n.x+14,cy+n.y+4);}};
 canvas.addEventListener('click',e=>{const r=canvas.getBoundingClientRect(),x=(e.clientX-r.left)*canvas.width/r.width-canvas.width/2,y=(e.clientY-r.top)*canvas.height/r.height-canvas.height/2;let best=null,dist=Infinity;for(const n of scene.nodes){const d=Math.hypot(x-n.x,y-n.y);if(d<=(n.radius||14)+8&&d<dist){dist=d;best=n;}}if(best)emit({kind:'select_node',node_id:best.id,link_id:'',x:Math.round(best.x),y:Math.round(best.y),pinned:!!best.pinned});},{signal});
 canvas.addEventListener('keydown',e=>{if(!scene.nodes.length)return;if(e.key==='ArrowRight'||e.key==='ArrowLeft'){e.preventDefault();active=(active+(e.key==='ArrowRight'?1:-1)+scene.nodes.length)%scene.nodes.length;const n=scene.nodes[active];emit({kind:'select_node',node_id:n.id,link_id:'',x:Math.round(n.x),y:Math.round(n.y),pinned:!!n.pinned});}},{signal});
 const observer=new ResizeObserver(draw);onDispose(()=>observer.disconnect());observer.observe(root);
 return {update(v){scene=v;draw();},dispose(){live=false;observer.disconnect();canvas.remove();}};
}}};
"#;
pub(crate) const BOTH_SOURCE: &str = r#"
const hostAdapters={canvas_points:{validate(value){const ids=new Set();for(const p of value.points){if(ids.has(p.id))fail('DUPLICATE_KEY');ids.add(p.id);}},create:(root,emit,scope)=>{
 const {signal,onDispose}=scope;
 const canvas=document.createElement('canvas');canvas.tabIndex=0;canvas.setAttribute('aria-label','Point plot. Use left and right arrows to select a point.');canvas.style.width='100%';canvas.style.height='240px';root.append(canvas);onDispose(()=>canvas.remove());
 const context=canvas.getContext('2d');if(!context)fail('HOST_UNAVAILABLE');let scene={points:[],selected:''},active=0,live=true;
 const position=p=>[20+Math.min(100,Math.max(0,p.x))*(canvas.width-40)/100,20+Math.min(100,Math.max(0,p.y))*(canvas.height-40)/100];
 const draw=()=>{if(!live)return;canvas.width=Math.max(100,Math.min(2048,root.clientWidth||480));canvas.height=240;context.fillStyle='#edf4ee';context.fillRect(0,0,canvas.width,canvas.height);context.font='12px system-ui';for(const p of scene.points){const [x,y]=position(p);context.beginPath();context.arc(x,y,p.id===scene.selected?9:6,0,Math.PI*2);context.fillStyle=p.id===scene.selected?'#1d4ed8':'#477f5a';context.fill();context.fillStyle='#21352e';context.fillText(p.label,x+12,y+4);}};
 const choose=index=>{if(!live||!scene.points.length)return;active=(index+scene.points.length)%scene.points.length;emit({id:scene.points[active].id});};
 canvas.addEventListener('keydown',e=>{if(e.key==='ArrowRight'||e.key==='ArrowLeft'){e.preventDefault();choose(active+(e.key==='ArrowRight'?1:-1));}else if(e.key==='Enter')choose(active);},{signal});
 canvas.addEventListener('click',e=>{const rect=canvas.getBoundingClientRect(),x=(e.clientX-rect.left)*canvas.width/rect.width,y=(e.clientY-rect.top)*canvas.height/rect.height;let nearest=-1,distance=Infinity;scene.points.forEach((p,i)=>{const [px,py]=position(p),d=(x-px)**2+(y-py)**2;if(d<distance){distance=d;nearest=i;}});if(nearest>=0)choose(nearest);},{signal});
 const observer=new ResizeObserver(draw);onDispose(()=>observer.disconnect());observer.observe(root);
 return {update(value){scene=value;active=Math.max(0,scene.points.findIndex(p=>p.id===scene.selected));draw();},dispose(){live=false;observer.disconnect();canvas.remove();}};
}},force_graph:{validate(value){const ids=new Set();for(const n of value.nodes){if(ids.has(n.id))fail('DUPLICATE_KEY');ids.add(n.id);}},create:(root,emit,scope)=>{
 const {signal,onDispose}=scope;
 const canvas=document.createElement('canvas');canvas.tabIndex=0;canvas.style.width='100%';canvas.style.height='540px';canvas.style.display='block';root.append(canvas);onDispose(()=>canvas.remove());
 const ctx=canvas.getContext('2d');if(!ctx)fail('HOST_UNAVAILABLE');let scene={nodes:[],links:[],selected_node:'',selected_link:'',charge:-340,link_distance:105,gravity:0.045,collision:10,show_labels:true,show_arrows:true,paused:false,command:'',command_seq:0},live=true,active=0;
 const draw=()=>{if(!live)return;canvas.width=Math.max(320,Math.min(2048,root.clientWidth||800));canvas.height=540;ctx.fillStyle='#f8fafc';ctx.fillRect(0,0,canvas.width,canvas.height);const byId=new Map(scene.nodes.map(n=>[n.id,n]));const cx=canvas.width/2,cy=canvas.height/2;ctx.strokeStyle='#94a3b8';for(const l of scene.links){const a=byId.get(l.source),b=byId.get(l.target);if(!a||!b)continue;ctx.beginPath();ctx.moveTo(cx+a.x,cy+a.y);ctx.lineTo(cx+b.x,cy+b.y);ctx.stroke();}ctx.font='600 11px system-ui';for(const n of scene.nodes){ctx.beginPath();ctx.arc(cx+n.x,cy+n.y,n.radius||12,0,Math.PI*2);ctx.fillStyle=n.id===scene.selected_node?'#0f172a':'#2563eb';ctx.fill();ctx.fillStyle='#0f172a';ctx.fillText(n.label,cx+n.x+14,cy+n.y+4);}};
 canvas.addEventListener('click',e=>{const r=canvas.getBoundingClientRect(),x=(e.clientX-r.left)*canvas.width/r.width-canvas.width/2,y=(e.clientY-r.top)*canvas.height/r.height-canvas.height/2;let best=null,dist=Infinity;for(const n of scene.nodes){const d=Math.hypot(x-n.x,y-n.y);if(d<=(n.radius||14)+8&&d<dist){dist=d;best=n;}}if(best)emit({kind:'select_node',node_id:best.id,link_id:'',x:Math.round(best.x),y:Math.round(best.y),pinned:!!best.pinned});},{signal});
 canvas.addEventListener('keydown',e=>{if(!scene.nodes.length)return;if(e.key==='ArrowRight'||e.key==='ArrowLeft'){e.preventDefault();active=(active+(e.key==='ArrowRight'?1:-1)+scene.nodes.length)%scene.nodes.length;const n=scene.nodes[active];emit({kind:'select_node',node_id:n.id,link_id:'',x:Math.round(n.x),y:Math.round(n.y),pinned:!!n.pinned});}},{signal});
 const observer=new ResizeObserver(draw);onDispose(()=>observer.disconnect());observer.observe(root);
 return {update(v){scene=v;draw();},dispose(){live=false;observer.disconnect();canvas.remove();}};
}}};
"#;

#[cfg(test)]
mod commit_observation_tests {
    use super::*;
    use crate::providers::{Binding, Transport};

    #[test]
    fn only_registered_native_input_views_observe_modality_at_event_delivery() {
        for adapter in [
            "canvas_points",
            "force_graph",
            "document_reader",
            "shortcut",
            "relative_clock",
            "visibility",
            "navigation_guard",
            "focus",
            "unknown",
        ] {
            for kind in [
                OperationKind::View,
                OperationKind::Query,
                OperationKind::Stream,
                OperationKind::Mutation,
            ] {
                for transport in [
                    Transport::Host,
                    Transport::Json,
                    Transport::Wire,
                    Transport::Ndjson,
                ] {
                    for path in ["", "/not-a-host-path"] {
                        let binding = Binding {
                            adapter: Some(adapter.into()),
                            transport: transport.clone(),
                            path: path.into(),
                            configuration: None,
                        };
                        assert_eq!(
                            events_observe_modality(&binding, kind),
                            transport == Transport::Host
                                && kind == OperationKind::View
                                && path.is_empty()
                                && [
                                    "canvas_points",
                                    "force_graph",
                                    "shortcut",
                                    "document_reader"
                                ]
                                .contains(&adapter)
                        );
                        assert_eq!(
                            changes_browser_defaults(&binding, kind),
                            transport == Transport::Host
                                && kind == OperationKind::View
                                && path.is_empty()
                                && [
                                    "canvas_points",
                                    "force_graph",
                                    "shortcut",
                                    "document_reader"
                                ]
                                .contains(&adapter)
                        );
                        assert_eq!(
                            changes_browser_focus(&binding, kind),
                            transport == Transport::Host
                                && kind == OperationKind::Mutation
                                && path.is_empty()
                                && adapter == "focus"
                        );
                        assert_eq!(
                            focusable_view(&binding, kind),
                            transport == Transport::Host
                                && kind == OperationKind::View
                                && path.is_empty()
                                && ["canvas_points", "force_graph", "document_reader"]
                                    .contains(&adapter)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn only_the_registered_focus_mutation_observes_candidate_commit() {
        let binding = Binding {
            transport: Transport::Host,
            adapter: Some("focus".into()),
            path: String::new(),
            configuration: None,
        };
        assert!(observes_view_commit(&binding, OperationKind::Mutation));
        assert!(observes_modality(&binding, OperationKind::Mutation));
        assert!(changes_browser_focus(&binding, OperationKind::Mutation));
        for kind in [
            OperationKind::Query,
            OperationKind::Stream,
            OperationKind::View,
        ] {
            assert!(!observes_view_commit(&binding, kind));
            assert!(!observes_modality(&binding, kind));
        }
        for transport in [Transport::Json, Transport::Wire, Transport::Ndjson] {
            assert!(!observes_modality(
                &Binding {
                    transport: transport.clone(),
                    ..binding.clone()
                },
                OperationKind::Mutation
            ));
            assert!(!observes_view_commit(
                &Binding {
                    transport,
                    ..binding.clone()
                },
                OperationKind::Mutation
            ));
        }
        for other in [
            Binding {
                adapter: Some("preference_write".into()),
                ..binding.clone()
            },
            Binding {
                adapter: None,
                ..binding.clone()
            },
            Binding {
                path: "/focus".into(),
                ..binding.clone()
            },
            Binding {
                configuration: Some(serde_json::json!({})),
                ..binding.clone()
            },
        ] {
            assert!(!observes_view_commit(&other, OperationKind::Mutation));
            assert!(!observes_modality(&other, OperationKind::Mutation));
            assert!(!changes_browser_focus(&other, OperationKind::Mutation));
        }
    }
}
