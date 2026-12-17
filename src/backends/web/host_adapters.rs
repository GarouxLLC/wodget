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
                    | "tile_map"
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
                    | "tile_map"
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
                    | "tile_map"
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
        Some(H::TileMap) => return admit_tile_map(program, op, binding),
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

/// Strictly validates a canonical origin allowed in CSP (`connect-src` / `img-src`):
/// `https://` with canonical ASCII DNS/IPv4 host + optional non-default port,
/// or `http://` restricted to `localhost` / `127.0.0.1` + optional non-default port.
/// Rejects whitespace, `;`, `,`, `'`, `"`, paths, queries, fragments, userinfo,
/// uppercase, default/zero ports, and control characters.
pub(crate) fn is_valid_csp_origin(s: &str) -> bool {
    let (https, authority) = if let Some(a) = s.strip_prefix("https://") {
        (true, a)
    } else if let Some(a) = s.strip_prefix("http://") {
        (false, a)
    } else {
        return false;
    };
    if authority.is_empty()
        || authority.len() > crate::limits::provider_origin_bytes()
        || authority.contains(['/', '\\', '?', '#', '@', ';', ',', '\'', '"'])
        || authority.bytes().any(|b| b <= 32 || b >= 127)
    {
        return false;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if !https && !matches!(host, "localhost" | "127.0.0.1") {
        return false;
    }
    if host.is_empty()
        || host.ends_with('.')
        || host.split('.').any(|p| {
            p.is_empty()
                || p.len() > 63
                || p.starts_with('-')
                || p.ends_with('-')
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return false;
    }
    let last = host.rsplit('.').next().unwrap_or("");
    if (last.bytes().all(|b| b.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit())))
        && !host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.to_string() == host)
    {
        return false;
    }
    if let Some(p) = port {
        let Ok(n) = p.parse::<u16>() else {
            return false;
        };
        if n == 0 || n.to_string() != p || n == if https { 443 } else { 80 } {
            return false;
        }
    }
    true
}

fn is_valid_tile_path_template(s: &str) -> bool {
    if !s.starts_with('/') || s.is_empty() || s.len() > 256 || s.contains("..") {
        return false;
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'{' | b'}'))
    {
        return false;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut has_z = false;
    let mut has_x = false;
    let mut has_y = false;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end] != b'}' {
                    if bytes[end] == b'{' {
                        return false;
                    }
                    end += 1;
                }
                if end >= bytes.len() {
                    return false;
                }
                match &s[start..end] {
                    "z" => has_z = true,
                    "x" => has_x = true,
                    "y" => has_y = true,
                    _ => return false,
                }
                i = end + 1;
            }
            b'}' => return false,
            _ => i += 1,
        }
    }
    has_z && has_x && has_y
}

fn admit_tile_map(
    program: &Program,
    op: &Operation,
    binding: &crate::providers::Binding,
) -> Result<crate::providers::Binding, Diagnostic> {
    if op.kind != OperationKind::View || !binding.path.is_empty() {
        return Err(Diagnostic::new(
            "PROVIDER_BINDING",
            "tile_map requires a host view operation without a path",
            1,
            1,
        ));
    }
    let Some(config) = binding
        .configuration
        .as_ref()
        .and_then(serde_json::Value::as_object)
    else {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "tile_map requires a configuration object",
            1,
            1,
        ));
    };
    for key in config.keys() {
        if !matches!(
            key.as_str(),
            "tile_origin" | "tile_path_template" | "min_zoom" | "max_zoom" | "attribution"
        ) {
            return Err(Diagnostic::new(
                "HOST_SCHEMA",
                format!("unknown tile_map configuration member `{key}`"),
                1,
                1,
            ));
        }
    }
    let Some(tile_origin) = config
        .get("tile_origin")
        .and_then(serde_json::Value::as_str)
    else {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "tile_map requires a string `tile_origin`",
            1,
            1,
        ));
    };
    if tile_origin != "'self'" && !is_valid_csp_origin(tile_origin) {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "tile_map `tile_origin` must be `'self'` or a canonical HTTPS/loopback origin",
            1,
            1,
        ));
    }
    let Some(tile_path_template) = config
        .get("tile_path_template")
        .and_then(serde_json::Value::as_str)
    else {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "tile_map requires a string `tile_path_template`",
            1,
            1,
        ));
    };
    if !is_valid_tile_path_template(tile_path_template) {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "tile_map `tile_path_template` must be a safe `/`-rooted ASCII template containing {z}, {x}, {y}",
            1,
            1,
        ));
    }
    let parse_zoom = |name: &str, default: u64| -> Result<u64, Diagnostic> {
        let Some(value) = config.get(name) else {
            return Ok(default);
        };
        let Some(n) = value.as_u64() else {
            return Err(Diagnostic::new(
                "HOST_SCHEMA",
                format!("tile_map `{name}` must be an integer in 0..=20"),
                1,
                1,
            ));
        };
        if n > 20 {
            return Err(Diagnostic::new(
                "HOST_SCHEMA",
                format!("tile_map `{name}` must be in 0..=20"),
                1,
                1,
            ));
        }
        Ok(n)
    };
    let min_zoom = parse_zoom("min_zoom", 1)?;
    let max_zoom = parse_zoom("max_zoom", 16)?;
    if min_zoom > max_zoom {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "tile_map `min_zoom` must not exceed `max_zoom`",
            1,
            1,
        ));
    }
    let Some(attribution) = config
        .get("attribution")
        .and_then(serde_json::Value::as_str)
    else {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "tile_map requires a non-empty string `attribution`",
            1,
            1,
        ));
    };
    if attribution.trim().is_empty()
        || attribution.chars().count() > 256
        || attribution.chars().any(char::is_control)
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "tile_map `attribution` must be non-empty, <= 256 chars, and free of control characters",
            1,
            1,
        ));
    }

    let required = BTreeMap::from([
        (
            "TileMapMarker",
            BTreeMap::from([
                ("id", Type::Text),
                ("label", Type::Text),
                ("lat", Type::Number),
                ("lon", Type::Number),
                ("color", Type::Text),
                ("radius", Type::Number),
                ("dimmed", Type::Bool),
                ("tier", Type::Text),
            ]),
        ),
        (
            "TileMapArc",
            BTreeMap::from([
                ("id", Type::Text),
                ("from_lat", Type::Number),
                ("from_lon", Type::Number),
                ("to_lat", Type::Number),
                ("to_lon", Type::Number),
                ("color", Type::Text),
                ("dashed", Type::Bool),
            ]),
        ),
        (
            "TileMapScene",
            BTreeMap::from([
                ("center_lat", Type::Number),
                ("center_lon", Type::Number),
                ("zoom", Type::Number),
                (
                    "markers",
                    Type::List(Box::new(Type::Record("TileMapMarker".into()))),
                ),
                (
                    "arcs",
                    Type::List(Box::new(Type::Record("TileMapArc".into()))),
                ),
                ("selected_id", Type::Text),
                ("show_labels", Type::Bool),
                ("command", Type::Text),
                ("command_seq", Type::Number),
            ]),
        ),
        (
            "TileMapEvent",
            BTreeMap::from([
                ("kind", Type::Text),
                ("marker_id", Type::Text),
                ("center_lat", Type::Number),
                ("center_lon", Type::Number),
                ("zoom", Type::Number),
            ]),
        ),
    ]);
    if op.input != Type::Record("TileMapScene".into())
        || op.output != Type::Record("TileMapEvent".into())
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "tile_map requires TileMapScene -> TileMapEvent",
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

/// Returns all admitted external `tile_origin` origins (excluding `"'self'"`) for
/// `tile_map` host bindings so HTML/HTTP CSP `img-src` stays minimally scoped.
pub(crate) fn tile_map_img_origins(
    checked: &crate::check::Checked<'_>,
) -> std::collections::BTreeSet<String> {
    let mut origins = std::collections::BTreeSet::new();
    for binding in checked.deployment.operations.values() {
        if binding.transport == crate::providers::Transport::Host
            && binding.adapter.as_deref() == Some("tile_map")
            && let Some(origin) = binding
                .configuration
                .as_ref()
                .and_then(serde_json::Value::as_object)
                .and_then(|obj| obj.get("tile_origin"))
                .and_then(serde_json::Value::as_str)
            && origin != "'self'"
            && is_valid_csp_origin(origin)
        {
            origins.insert(origin.to_owned());
        }
    }
    origins
}

const CANVAS_POINTS_ENTRY: &str = r#"canvas_points:{validate(value){const ids=new Set();for(const p of value.points){if(ids.has(p.id))fail('DUPLICATE_KEY');ids.add(p.id);}},create:(root,emit,scope)=>{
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
}}"#;

const FORCE_GRAPH_ENTRY: &str = r#"force_graph:{validate(value){const ids=new Set();for(const n of value.nodes){if(ids.has(n.id))fail('DUPLICATE_KEY');ids.add(n.id);}},create:(root,emit,scope)=>{
 const {signal,onDispose}=scope;
 const canvas=document.createElement('canvas');canvas.tabIndex=0;canvas.style.width='100%';canvas.style.height='540px';canvas.style.display='block';root.append(canvas);onDispose(()=>canvas.remove());
 const ctx=canvas.getContext('2d');if(!ctx)fail('HOST_UNAVAILABLE');let scene={nodes:[],links:[],selected_node:'',selected_link:'',charge:-340,link_distance:105,gravity:0.045,collision:10,show_labels:true,show_arrows:true,paused:false,command:'',command_seq:0},live=true,active=0;
 const draw=()=>{if(!live)return;canvas.width=Math.max(320,Math.min(2048,root.clientWidth||800));canvas.height=540;ctx.fillStyle='#f8fafc';ctx.fillRect(0,0,canvas.width,canvas.height);const byId=new Map(scene.nodes.map(n=>[n.id,n]));const cx=canvas.width/2,cy=canvas.height/2;ctx.strokeStyle='#94a3b8';for(const l of scene.links){const a=byId.get(l.source),b=byId.get(l.target);if(!a||!b)continue;ctx.beginPath();ctx.moveTo(cx+a.x,cy+a.y);ctx.lineTo(cx+b.x,cy+b.y);ctx.stroke();}ctx.font='600 11px system-ui';for(const n of scene.nodes){ctx.beginPath();ctx.arc(cx+n.x,cy+n.y,n.radius||12,0,Math.PI*2);ctx.fillStyle=n.id===scene.selected_node?'#0f172a':'#2563eb';ctx.fill();ctx.fillStyle='#0f172a';ctx.fillText(n.label,cx+n.x+14,cy+n.y+4);}};
 canvas.addEventListener('click',e=>{const r=canvas.getBoundingClientRect(),x=(e.clientX-r.left)*canvas.width/r.width-canvas.width/2,y=(e.clientY-r.top)*canvas.height/r.height-canvas.height/2;let best=null,dist=Infinity;for(const n of scene.nodes){const d=Math.hypot(x-n.x,y-n.y);if(d<=(n.radius||14)+8&&d<dist){dist=d;best=n;}}if(best)emit({kind:'select_node',node_id:best.id,link_id:'',x:Math.round(best.x),y:Math.round(best.y),pinned:!!best.pinned});},{signal});
 canvas.addEventListener('keydown',e=>{if(!scene.nodes.length)return;if(e.key==='ArrowRight'||e.key==='ArrowLeft'){e.preventDefault();active=(active+(e.key==='ArrowRight'?1:-1)+scene.nodes.length)%scene.nodes.length;const n=scene.nodes[active];emit({kind:'select_node',node_id:n.id,link_id:'',x:Math.round(n.x),y:Math.round(n.y),pinned:!!n.pinned});}},{signal});
 const observer=new ResizeObserver(draw);onDispose(()=>observer.disconnect());observer.observe(root);
 return {update(v){scene=v;draw();},dispose(){live=false;observer.disconnect();canvas.remove();}};
}}"#;

const TILE_MAP_ENTRY: &str = r#"tile_map:{validate(value){
 if(!Number.isFinite(value.center_lat)||!Number.isFinite(value.center_lon)||!Number.isFinite(value.zoom))fail('VALUE_REJECTED');
 const ids=new Set();
 for(const m of value.markers){if(ids.has(m.id))fail('DUPLICATE_KEY');if(!Number.isFinite(m.lat)||!Number.isFinite(m.lon)||!Number.isFinite(m.radius))fail('VALUE_REJECTED');ids.add(m.id);}
 for(const a of value.arcs){if(!Number.isFinite(a.from_lat)||!Number.isFinite(a.from_lon)||!Number.isFinite(a.to_lat)||!Number.isFinite(a.to_lon))fail('VALUE_REJECTED');}
},create:(root,emit,scope)=>{
 const {signal,onDispose,configuration}=scope;
 const cfg=configuration&&typeof configuration==='object'?configuration:{};
 const originPrefix=typeof cfg.tile_origin==='string'&&cfg.tile_origin!=="'self'"?cfg.tile_origin:'';
 const template=typeof cfg.tile_path_template==='string'?cfg.tile_path_template:'/{z}/{x}/{y}.png';
 const minZoom=Number.isInteger(cfg.min_zoom)?Math.max(0,Math.min(20,cfg.min_zoom)):1;
 const maxZoom=Number.isInteger(cfg.max_zoom)?Math.max(minZoom,Math.min(20,cfg.max_zoom)):16;
 const attribution=typeof cfg.attribution==='string'?cfg.attribution:'';
 const canvas=document.createElement('canvas');
 canvas.tabIndex=0;
 canvas.className='wodget-tile-map-canvas';
 canvas.setAttribute('aria-label',root.getAttribute('aria-label')||'Interactive tile map. Drag to pan, scroll or use +/- to zoom, click markers to inspect.');
 canvas.style.width='100%';canvas.style.height='100%';canvas.style.minHeight='440px';canvas.style.display='block';canvas.style.cursor='grab';canvas.style.touchAction='none';
 root.append(canvas);
 const ctx=canvas.getContext('2d');if(!ctx)fail('HOST_UNAVAILABLE');
 const MAX_LAT=85.05112878,TILE=256,MAX_CACHE=256;
 const clamp=(v,lo,hi)=>Math.max(lo,Math.min(hi,v));
 const wrapLon=lon=>{const w=((lon+180)%360+360)%360-180;return w===-180&&lon>0?180:w;};
 const safeColor=(c,fb)=>typeof c==='string'&&/^#[0-9a-fA-F]{3,8}$/.test(c)?c:fb;
 const latLonToWorld=(lat,lon,z)=>{
  const s=TILE*Math.pow(2,z),cLat=clamp(lat,-MAX_LAT,MAX_LAT),rad=cLat*Math.PI/180;
  return {x:((lon+180)/360)*s,y:(0.5-Math.log((1+Math.sin(rad))/(1-Math.sin(rad)))/(4*Math.PI))*s};
 };
 const worldToLatLon=(wx,wy,z)=>{
  const s=TILE*Math.pow(2,z),lon=wrapLon((wx/s)*360-180),n=Math.PI-(2*Math.PI*wy)/s;
  return {lat:clamp((180/Math.PI)*Math.atan(0.5*(Math.exp(n)-Math.exp(-n))),-MAX_LAT,MAX_LAT),lon};
 };
 const tileUrl=(iz,ix,iy)=>{
  const z=Math.round(clamp(iz,minZoom,maxZoom)),n=Math.pow(2,z),x=((Math.trunc(ix)%n)+n)%n,y=clamp(Math.trunc(iy),0,n-1);
  return originPrefix+template.replace(/\{z\}/g,String(z)).replace(/\{x\}/g,String(x)).replace(/\{y\}/g,String(y));
 };
 let scene={center_lat:20,center_lon:0,zoom:clamp(2,minZoom,maxZoom),markers:[],arcs:[],selected_id:'',show_labels:true,command:'',command_seq:0};
 let cam={lat:20,lon:0,zoom:clamp(2,minZoom,maxZoom)},initializedCam=false,lastCmdSeq=-1;
 let width=800,height=440,dpr=1,live=true,rafId=0,tilesLoaded=0;
 let hoverMarker=null,hoverBtn=null,drag=null;
 const tileCache=new Map();
 const clearCache=()=>{for(const e of tileCache.values()){e.disposed=true;e.img.onload=null;e.img.onerror=null;e.img.src='';}tileCache.clear();};
 const getTile=(z,x,y)=>{
  const key=z+'/'+x+'/'+y,hit=tileCache.get(key);
  if(hit){tileCache.delete(key);tileCache.set(key,hit);return hit;}
  if(tileCache.size>=MAX_CACHE){
   const firstKey=tileCache.keys().next().value,old=tileCache.get(firstKey);
   if(old){old.disposed=true;old.img.onload=null;old.img.onerror=null;old.img.src='';}
   tileCache.delete(firstKey);
  }
  const img=new Image();img.referrerPolicy='no-referrer';img.decoding='async';
  const entry={img,status:'loading',z,x,y,disposed:false};
  img.onload=()=>{if(!live||entry.disposed)return;entry.status='loaded';tilesLoaded+=1;schedule();};
  img.onerror=()=>{if(!live||entry.disposed)return;entry.status='error';schedule();};
  tileCache.set(key,entry);
  img.src=tileUrl(z,x,y);
  return entry;
 };
 const project=(lat,lon)=>{
  const s=TILE*Math.pow(2,cam.zoom),c=latLonToWorld(cam.lat,cam.lon,cam.zoom),p=latLonToWorld(lat,lon,cam.zoom);
  let dx=p.x-c.x;if(dx>s/2)dx-=s;else if(dx<-s/2)dx+=s;
  return {x:width/2+dx,y:height/2+(p.y-c.y)};
 };
 const screenToLatLon=(sx,sy)=>{
  const c=latLonToWorld(cam.lat,cam.lon,cam.zoom);
  return worldToLatLon(c.x+(sx-width/2),c.y+(sy-height/2),cam.zoom);
 };
 const zoomBtns=()=>({in:{x:width-42,y:14,w:30,h:30},out:{x:width-42,y:48,w:30,h:30}});
 const hitBtn=(px,py)=>{
  const b=zoomBtns();
  if(px>=b.in.x&&px<=b.in.x+b.in.w&&py>=b.in.y&&py<=b.in.y+b.in.h)return 'in';
  if(px>=b.out.x&&px<=b.out.x+b.out.w&&py>=b.out.y&&py<=b.out.y+b.out.h)return 'out';
  return null;
 };
 const zoomAt=(delta,sx,sy)=>{
  const nextZ=clamp(cam.zoom+delta,minZoom,maxZoom);
  if(Math.abs(nextZ-cam.zoom)<1e-6)return;
  const anchor=screenToLatLon(sx,sy);cam.zoom=nextZ;
  const aw=latLonToWorld(anchor.lat,anchor.lon,cam.zoom);
  const next=worldToLatLon(aw.x-(sx-width/2),aw.y-(sy-height/2),cam.zoom);
  cam.lat=next.lat;cam.lon=next.lon;schedule();
 };
 const fitView=()=>{
  const all=(scene.markers||[]).filter(m=>Number.isFinite(m.lat)&&Number.isFinite(m.lon));
  const active=all.filter(m=>!m.dimmed),list=active.length?active:all;
  if(!list.length){
   cam.lat=clamp(Number.isFinite(scene.center_lat)?scene.center_lat:20,-MAX_LAT,MAX_LAT);
   cam.lon=wrapLon(Number.isFinite(scene.center_lon)?scene.center_lon:0);
   cam.zoom=clamp(Number.isFinite(scene.zoom)?scene.zoom:2,minZoom,maxZoom);
   schedule();return;
  }
  if(list.length===1){cam.lat=clamp(list[0].lat,-MAX_LAT,MAX_LAT);cam.lon=wrapLon(list[0].lon);cam.zoom=clamp(Math.max(cam.zoom,6),minZoom,maxZoom);schedule();return;}
  let minX=Infinity,maxX=-Infinity,minY=Infinity,maxY=-Infinity;
  for(const m of list){const w=latLonToWorld(m.lat,m.lon,0);if(w.x<minX)minX=w.x;if(w.x>maxX)maxX=w.x;if(w.y<minY)minY=w.y;if(w.y>maxY)maxY=w.y;}
  const sx=Math.max(1e-4,maxX-minX),sy=Math.max(1e-4,maxY-minY);
  const zx=Math.log2(Math.max(1,(width-96)/sx)),zy=Math.log2(Math.max(1,(height-96)/sy));
  cam.zoom=clamp(Math.floor(Math.min(zx,zy)*4)/4,minZoom,Math.min(maxZoom,14));
  const mid=worldToLatLon((minX+maxX)/2,(minY+maxY)/2,0);cam.lat=mid.lat;cam.lon=mid.lon;schedule();
 };
 const roundRectPath=(x,y,w,h,r)=>{
  const rr=Math.min(r,w/2,h/2);ctx.beginPath();ctx.moveTo(x+rr,y);ctx.arcTo(x+w,y,x+w,y+h,rr);ctx.arcTo(x+w,y+h,x,y+h,rr);ctx.arcTo(x,y+h,x,y,rr);ctx.arcTo(x,y,x+w,y,rr);ctx.closePath();
 };
 const syncTelemetry=()=>{
  canvas.dataset.zoom=cam.zoom.toFixed(2);
  canvas.dataset.markers=String((scene.markers||[]).length);
  canvas.dataset.tilesLoaded=String(tilesLoaded);
  canvas.dataset.centerLat=cam.lat.toFixed(4);
  canvas.dataset.centerLon=cam.lon.toFixed(4);
 };
 const draw=(now)=>{
  if(!live)return false;
  ctx.save();ctx.setTransform(dpr,0,0,dpr,0,0);
  ctx.fillStyle='#cfe3f4';ctx.fillRect(0,0,width,height);
  const tz=Math.round(clamp(cam.zoom,minZoom,maxZoom)),nTiles=Math.pow(2,tz),tilePx=TILE*Math.pow(2,cam.zoom-tz);
  const cWorld=latLonToWorld(cam.lat,cam.lon,cam.zoom),leftW=cWorld.x-width/2,topW=cWorld.y-height/2;
  const xStart=Math.floor(leftW/tilePx),xEnd=Math.floor((leftW+width)/tilePx);
  const yStart=Math.max(0,Math.floor(topW/tilePx)),yEnd=Math.min(nTiles-1,Math.floor((topW+height)/tilePx));
  ctx.strokeStyle='rgba(100,136,168,0.22)';ctx.lineWidth=1;
  for(let gx=xStart;gx<=xEnd+1;gx++){const sx=Math.floor(gx*tilePx-leftW)+0.5;ctx.beginPath();ctx.moveTo(sx,0);ctx.lineTo(sx,height);ctx.stroke();}
  for(let gy=yStart;gy<=yEnd+1;gy++){const sy=Math.floor(gy*tilePx-topW)+0.5;ctx.beginPath();ctx.moveTo(0,sy);ctx.lineTo(width,sy);ctx.stroke();}
  for(let ty=yStart;ty<=yEnd;ty++){
   for(let tx=xStart;tx<=xEnd;tx++){
    const wx=((tx%nTiles)+nTiles)%nTiles,dx=tx*tilePx-leftW,dy=ty*tilePx-topW;
    const rx=Math.floor(dx),ry=Math.floor(dy),rw=Math.ceil(dx+tilePx)-rx,rh=Math.ceil(dy+tilePx)-ry;
    const entry=getTile(tz,wx,ty);
    if(entry.status==='loaded'&&entry.img.naturalWidth>0){
     ctx.drawImage(entry.img,rx,ry,rw,rh);
    }else{
     for(let dz=1;dz<=Math.min(4,tz-minZoom);dz++){
      const div=Math.pow(2,dz),pz=tz-dz,px=Math.floor(wx/div),py=Math.floor(ty/div);
      const anc=tileCache.get(pz+'/'+px+'/'+py);
      if(anc&&anc.status==='loaded'&&anc.img.naturalWidth>0){
       const subX=wx-px*div,subY=ty-py*div,sw=anc.img.naturalWidth/div,sh=anc.img.naturalHeight/div;
       ctx.drawImage(anc.img,subX*sw,subY*sh,sw,sh,rx,ry,rw,rh);break;
      }
     }
    }
   }
  }
  const worldSize=TILE*Math.pow(2,cam.zoom);
  for(const arc of (scene.arcs||[])){
   if(!Number.isFinite(arc.from_lat)||!Number.isFinite(arc.from_lon)||!Number.isFinite(arc.to_lat)||!Number.isFinite(arc.to_lon))continue;
   const a=project(arc.from_lat,arc.from_lon),b=project(arc.to_lat,arc.to_lon);
   let bx=b.x;if(bx-a.x>worldSize/2)bx-=worldSize;else if(bx-a.x<-worldSize/2)bx+=worldSize;
   const dx=bx-a.x,dy=b.y-a.y,dist=Math.hypot(dx,dy);if(dist<2)continue;
   const lift=Math.min(64,Math.max(12,dist*0.22));
   const nx=-dy/dist,ny=dx/dist,sign=ny<=0?1:-1;
   const cx=(a.x+bx)/2+nx*lift*sign,cy=(a.y+b.y)/2+ny*lift*sign;
   const col=safeColor(arc.color,'#2563eb');
   ctx.save();
   ctx.beginPath();ctx.moveTo(a.x,a.y);ctx.quadraticCurveTo(cx,cy,bx,b.y);
   ctx.strokeStyle='rgba(255,255,255,0.88)';ctx.lineWidth=4.6;ctx.lineCap='round';ctx.stroke();
   ctx.beginPath();ctx.moveTo(a.x,a.y);ctx.quadraticCurveTo(cx,cy,bx,b.y);
   ctx.strokeStyle=col;ctx.lineWidth=2.2;if(arc.dashed)ctx.setLineDash([6,4]);ctx.stroke();ctx.setLineDash([]);
   const tx=bx-cx,ty=b.y-cy,tLen=Math.hypot(tx,ty)||1,ux=tx/tLen,uy=ty/tLen;
   const tipX=bx-ux*10,tipY=b.y-uy*10,sz=7.5;
   ctx.beginPath();ctx.moveTo(tipX,tipY);ctx.lineTo(tipX-ux*sz-uy*sz*0.55,tipY-uy*sz+ux*sz*0.55);ctx.lineTo(tipX-ux*sz+uy*sz*0.55,tipY-uy*sz-ux*sz*0.55);ctx.closePath();
   ctx.strokeStyle='#ffffff';ctx.lineWidth=2.2;ctx.stroke();ctx.fillStyle=col;ctx.fill();
   ctx.beginPath();ctx.arc(a.x,a.y,4,0,Math.PI*2);ctx.fillStyle=col;ctx.fill();ctx.strokeStyle='#ffffff';ctx.lineWidth=2;ctx.stroke();
   ctx.restore();
  }
  const markers=(scene.markers||[]).filter(m=>Number.isFinite(m.lat)&&Number.isFinite(m.lon));
  const projected=markers.map(m=>({m,pt:project(m.lat,m.lon),r:clamp(Number.isFinite(m.radius)?m.radius:7,4,24)}));
  const selItem=projected.find(it=>it.m.id===scene.selected_id)||null;
  const hovItem=hoverMarker?projected.find(it=>it.m.id===hoverMarker.id)||null:null;
  const dimmed=[],active=[];
  for(const it of projected){
   if(it===selItem||it===hovItem)continue;
   if(it.m.dimmed)dimmed.push(it);else active.push(it);
  }
  const drawMarker=(it,alpha,isSel,isHov)=>{
   const col=safeColor(it.m.color,'#2563eb');
   ctx.save();ctx.globalAlpha=alpha;
   if(isSel){
    const pulse=0.5+0.5*Math.sin((now||0)*0.005);
    ctx.beginPath();ctx.arc(it.pt.x,it.pt.y,it.r+5+pulse*4,0,Math.PI*2);
    ctx.strokeStyle='rgba(15,23,42,'+(0.48-pulse*0.28).toFixed(3)+')';ctx.lineWidth=2.2;ctx.stroke();
    ctx.beginPath();ctx.arc(it.pt.x,it.pt.y,it.r+3.5,0,Math.PI*2);ctx.strokeStyle='#0f172a';ctx.lineWidth=2.2;ctx.stroke();
   }else if(isHov){
    ctx.beginPath();ctx.arc(it.pt.x,it.pt.y,it.r+4,0,Math.PI*2);ctx.strokeStyle='rgba(15,23,42,0.82)';ctx.lineWidth=2;ctx.stroke();
   }
   ctx.beginPath();ctx.arc(it.pt.x,it.pt.y,it.r,0,Math.PI*2);ctx.fillStyle=col;ctx.fill();
   ctx.strokeStyle='#ffffff';ctx.lineWidth=2.5;ctx.stroke();
   ctx.restore();
  };
  for(const it of dimmed)drawMarker(it,0.28,false,false);
  for(const it of active)drawMarker(it,1,false,false);
  if(hovItem&&hovItem!==selItem)drawMarker(hovItem,1,false,true);
  if(selItem)drawMarker(selItem,1,true,false);
  const placed=[],pad=4;
  const overlaps=b=>placed.some(p=>!(b.x2+pad<p.x1||b.x1-pad>p.x2||b.y2+pad<p.y1||b.y1-pad>p.y2));
  const drawLabel=(it,dark,force)=>{
   const text=String(it.m.label||it.m.id||'');if(!text)return false;
   if(it.pt.x<-20||it.pt.x>width+20||it.pt.y<-20||it.pt.y>height+20)return false;
   ctx.font=(dark?'700 ':'600 ')+'11.5px Inter, system-ui, sans-serif';
   const tw=ctx.measureText(text).width,bw=Math.min(220,tw+14),bh=20;
   let bx=it.pt.x+it.r+7;if(bx+bw>width-52)bx=it.pt.x-it.r-7-bw;
   bx=clamp(bx,8,Math.max(8,width-bw-52));
   const by=clamp(it.pt.y-bh/2,8,Math.max(8,height-bh-38));
   const box={x1:bx,y1:by,x2:bx+bw,y2:by+bh};
   if(!force&&overlaps(box))return false;
   roundRectPath(bx,by,bw,bh,6);
   ctx.fillStyle=dark?'rgba(15,23,42,0.94)':'rgba(255,255,255,0.92)';ctx.fill();
   ctx.strokeStyle=dark?'rgba(255,255,255,0.22)':'rgba(15,23,42,0.16)';ctx.lineWidth=1;ctx.stroke();
   ctx.fillStyle=dark?'#ffffff':'#0f172a';ctx.textAlign='left';ctx.textBaseline='middle';
   ctx.fillText(text,bx+7,by+bh/2,bw-14);
   placed.push(box);return true;
  };
  if(hovItem)drawLabel(hovItem,true,true);
  if(selItem&&selItem!==hovItem)drawLabel(selItem,true,true);
  if(scene.show_labels){
   const ordered=[...active].sort((a,b)=>b.r-a.r);
   for(const it of ordered)drawLabel(it,false,false);
  }
  const btns=zoomBtns();
  const drawBtn=(rect,sym,disabled,hovered)=>{
   roundRectPath(rect.x,rect.y,rect.w,rect.h,7);
   ctx.fillStyle=hovered&&!disabled?'rgba(241,245,249,0.98)':'rgba(255,255,255,0.94)';ctx.fill();
   ctx.strokeStyle='rgba(15,23,42,0.22)';ctx.lineWidth=1;ctx.stroke();
   ctx.strokeStyle=disabled?'rgba(100,116,139,0.45)':'#0f172a';ctx.lineWidth=2;ctx.lineCap='round';
   const mx=rect.x+rect.w/2,my=rect.y+rect.h/2;
   ctx.beginPath();ctx.moveTo(mx-5,my);ctx.lineTo(mx+5,my);
   if(sym==='+'){ctx.moveTo(mx,my-5);ctx.lineTo(mx,my+5);}
   ctx.stroke();
  };
  drawBtn(btns.in,'+',cam.zoom>=maxZoom-1e-6,hoverBtn==='in');
  drawBtn(btns.out,'-',cam.zoom<=minZoom+1e-6,hoverBtn==='out');
  const attrText=(attribution?attribution+' · ':'')+'z='+cam.zoom.toFixed(1);
  ctx.font='500 11px Inter, system-ui, sans-serif';
  const aw=Math.min(width-24,ctx.measureText(attrText).width+18),ah=22;
  const ax=width-aw-10,ay=height-ah-8;
  roundRectPath(ax,ay,aw,ah,6);
  ctx.fillStyle='rgba(15,23,42,0.82)';ctx.fill();
  ctx.fillStyle='#f8fafc';ctx.textAlign='left';ctx.textBaseline='middle';
  ctx.fillText(attrText,ax+9,ay+ah/2,aw-18);
  ctx.restore();syncTelemetry();
  return !!(selItem&&selItem.pt.x>=-40&&selItem.pt.x<=width+40&&selItem.pt.y>=-40&&selItem.pt.y<=height+40);
 };
 const frame=now=>{rafId=0;if(!live)return;if(draw(now)&&!rafId)rafId=requestAnimationFrame(frame);};
 const schedule=()=>{if(!live)return;if(!rafId)rafId=requestAnimationFrame(frame);};
 const hitMarker=(px,py)=>{
  const list=(scene.markers||[]).filter(m=>Number.isFinite(m.lat)&&Number.isFinite(m.lon));
  const ordered=[];
  for(const m of list)if(m.id===scene.selected_id)ordered.push(m);
  for(const m of list)if(m.id!==scene.selected_id&&!m.dimmed)ordered.push(m);
  for(const m of list)if(m.id!==scene.selected_id&&m.dimmed)ordered.push(m);
  for(const m of ordered){
   const pt=project(m.lat,m.lon),r=Math.max(10,clamp(Number.isFinite(m.radius)?m.radius:7,4,24)+5);
   if(Math.hypot(px-pt.x,py-pt.y)<=r)return m;
  }
  return null;
 };
 const emitMap=(kind,markerId)=>{
  if(!live)return;
  emit({kind,marker_id:markerId,center_lat:Number(cam.lat.toFixed(5)),center_lon:Number(cam.lon.toFixed(5)),zoom:Number(cam.zoom.toFixed(2))});
 };
 const localXY=e=>{const r=canvas.getBoundingClientRect();return {x:e.clientX-r.left,y:e.clientY-r.top};};
 const resize=()=>{
  if(!live)return;
  const r=root.getBoundingClientRect();
  width=Math.max(320,Math.min(2400,Math.round(r.width||root.clientWidth||800)));
  height=Math.max(440,Math.min(1400,Math.round(r.height||root.clientHeight||440)));
  dpr=Math.min(2,window.devicePixelRatio||1);
  canvas.width=Math.round(width*dpr);canvas.height=Math.round(height*dpr);
  schedule();
 };
 canvas.addEventListener('pointerdown',e=>{
  if(e.button!==0)return;
  canvas.focus({preventScroll:true});
  const pt=localXY(e),btn=hitBtn(pt.x,pt.y);
  if(btn){zoomAt(btn==='in'?1:-1,width/2,height/2);return;}
  const c=latLonToWorld(cam.lat,cam.lon,cam.zoom);
  drag={startX:pt.x,startY:pt.y,cx:c.x,cy:c.y,moved:false,pointerId:e.pointerId};
  canvas.style.cursor='grabbing';
  try{canvas.setPointerCapture(e.pointerId);}catch{}
 },{signal});
 canvas.addEventListener('pointermove',e=>{
  const pt=localXY(e);
  if(drag){
   if(Math.hypot(pt.x-drag.startX,pt.y-drag.startY)>4)drag.moved=true;
   const next=worldToLatLon(drag.cx-(pt.x-drag.startX),drag.cy-(pt.y-drag.startY),cam.zoom);
   cam.lat=next.lat;cam.lon=next.lon;schedule();return;
  }
  const btn=hitBtn(pt.x,pt.y),hm=btn?null:hitMarker(pt.x,pt.y);
  if(btn!==hoverBtn||hm!==hoverMarker){
   hoverBtn=btn;hoverMarker=hm;
   canvas.style.cursor=(btn||hm)?'pointer':'grab';
   schedule();
  }
 },{signal});
 const endPointer=e=>{
  if(!drag)return;
  const ds=drag;drag=null;
  try{canvas.releasePointerCapture(ds.pointerId);}catch{}
  const pt=localXY(e);
  if(!ds.moved){
   const hit=hitMarker(pt.x,pt.y);
   if(hit)emitMap('select_marker',hit.id);else emitMap('clear','');
  }
  const btn=hitBtn(pt.x,pt.y),hm=btn?null:hitMarker(pt.x,pt.y);
  canvas.style.cursor=(btn||hm)?'pointer':'grab';schedule();
 };
 canvas.addEventListener('pointerup',endPointer,{signal});
 canvas.addEventListener('pointercancel',endPointer,{signal});
 canvas.addEventListener('pointerleave',()=>{if(!drag&&(hoverMarker||hoverBtn)){hoverMarker=null;hoverBtn=null;schedule();}},{signal});
 canvas.addEventListener('dblclick',e=>{const pt=localXY(e);if(hitBtn(pt.x,pt.y))return;zoomAt(1,pt.x,pt.y);},{signal});
 canvas.addEventListener('wheel',e=>{
  e.preventDefault();
  const pt=localXY(e),raw=-e.deltaY*0.0025;
  const delta=raw>0?clamp(raw,0.35,0.85):clamp(raw,-0.85,-0.35);
  zoomAt(delta,pt.x,pt.y);
 },{signal,passive:false});
 canvas.addEventListener('keydown',e=>{
  if(e.key==='+'||e.key==='='){e.preventDefault();zoomAt(1,width/2,height/2);}
  else if(e.key==='-'){e.preventDefault();zoomAt(-1,width/2,height/2);}
  else if(e.key==='0'){e.preventDefault();fitView();}
  else if(['ArrowUp','ArrowDown','ArrowLeft','ArrowRight'].includes(e.key)){
   e.preventDefault();
   const step=80,c=latLonToWorld(cam.lat,cam.lon,cam.zoom);
   const dx=e.key==='ArrowLeft'?-step:e.key==='ArrowRight'?step:0;
   const dy=e.key==='ArrowUp'?-step:e.key==='ArrowDown'?step:0;
   const next=worldToLatLon(c.x+dx,c.y+dy,cam.zoom);cam.lat=next.lat;cam.lon=next.lon;schedule();
  }
 },{signal});
 const ro=new ResizeObserver(resize);ro.observe(root);
 const cleanup=()=>{live=false;if(rafId){cancelAnimationFrame(rafId);rafId=0;}ro.disconnect();clearCache();canvas.remove();};
 onDispose(cleanup);resize();
 return {
  update(next){
   scene=next||scene;
   if(!initializedCam){
    cam.lat=clamp(Number.isFinite(scene.center_lat)?scene.center_lat:20,-MAX_LAT,MAX_LAT);
    cam.lon=wrapLon(Number.isFinite(scene.center_lon)?scene.center_lon:0);
    cam.zoom=clamp(Number.isFinite(scene.zoom)?scene.zoom:2,minZoom,maxZoom);
    initializedCam=true;
   }
   const cmdSeq=Number(scene.command_seq)||0;
   if(cmdSeq!==lastCmdSeq&&scene.command){
    lastCmdSeq=cmdSeq;
    const cmd=String(scene.command);
    if(cmd==='pan_to'){
     cam.lat=clamp(Number.isFinite(scene.center_lat)?scene.center_lat:cam.lat,-MAX_LAT,MAX_LAT);
     cam.lon=wrapLon(Number.isFinite(scene.center_lon)?scene.center_lon:cam.lon);
     cam.zoom=clamp(Number.isFinite(scene.zoom)?scene.zoom:cam.zoom,minZoom,maxZoom);
    }else if(cmd==='zoom_in'){zoomAt(1,width/2,height/2);}
    else if(cmd==='zoom_out'){zoomAt(-1,width/2,height/2);}
    else if(cmd==='fit_view'){fitView();}
   }
   schedule();
  },
  dispose:cleanup
 };
}}"#;

pub(crate) fn emit(has_canvas_points: bool, has_force_graph: bool, has_tile_map: bool) -> String {
    let mut entries = Vec::new();
    if has_canvas_points {
        entries.push(CANVAS_POINTS_ENTRY);
    }
    if has_force_graph {
        entries.push(FORCE_GRAPH_ENTRY);
    }
    if has_tile_map {
        entries.push(TILE_MAP_ENTRY);
    }
    if entries.is_empty() {
        "const hostAdapters={};".into()
    } else {
        format!("\nconst hostAdapters={{{}}};\n", entries.join(","))
    }
}

#[cfg(test)]
mod commit_observation_tests {
    use super::*;
    use crate::providers::{Binding, Transport};

    #[test]
    fn only_registered_native_input_views_observe_modality_at_event_delivery() {
        for adapter in [
            "canvas_points",
            "force_graph",
            "tile_map",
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
                                    "tile_map",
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
                                    "tile_map",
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
                                && [
                                    "canvas_points",
                                    "force_graph",
                                    "tile_map",
                                    "document_reader"
                                ]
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
