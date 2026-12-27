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
                    | "canvas_board"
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
                    | "canvas_board"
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
                    | "canvas_board"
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
        Some(H::CanvasBoard) => return admit_canvas_board(program, op, binding),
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

fn admit_canvas_board(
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
            "BoardNode",
            BTreeMap::from([
                ("id", Type::Text),
                ("kind", Type::Text),
                ("title", Type::Text),
                ("body", Type::Text),
                ("x", Type::Number),
                ("y", Type::Number),
                ("w", Type::Number),
                ("h", Type::Number),
                ("color", Type::Text),
            ]),
        ),
        (
            "BoardEdge",
            BTreeMap::from([
                ("id", Type::Text),
                ("from_id", Type::Text),
                ("to_id", Type::Text),
                ("label", Type::Text),
                ("dashed", Type::Bool),
            ]),
        ),
        (
            "BoardScene",
            BTreeMap::from([
                (
                    "nodes",
                    Type::List(Box::new(Type::Record("BoardNode".into()))),
                ),
                (
                    "edges",
                    Type::List(Box::new(Type::Record("BoardEdge".into()))),
                ),
                ("selected_id", Type::Text),
                ("selected_edge_id", Type::Text),
                ("tool", Type::Text),
                ("snap_grid", Type::Bool),
                ("show_grid", Type::Bool),
                ("command", Type::Text),
                ("command_seq", Type::Number),
            ]),
        ),
        (
            "BoardEvent",
            BTreeMap::from([
                ("kind", Type::Text),
                ("node_id", Type::Text),
                ("target_id", Type::Text),
                ("edge_id", Type::Text),
                ("text_val", Type::Text),
                ("x", Type::Number),
                ("y", Type::Number),
                ("w", Type::Number),
                ("h", Type::Number),
                ("zoom", Type::Number),
            ]),
        ),
    ]);
    if op.input != Type::Record("BoardScene".into())
        || op.output != Type::Record("BoardEvent".into())
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "canvas_board requires BoardScene -> BoardEvent",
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
 const canvas=document.createElement('canvas');canvas.tabIndex=0;canvas.className='wodget-canvas-points';canvas.setAttribute('aria-label',root.getAttribute('aria-label')||'Interactive point plot. Scroll to zoom, drag to pan, double-click to reset, or use left and right arrows to select a point.');canvas.style.width='100%';canvas.style.height='100%';canvas.style.minHeight='260px';canvas.style.display='block';canvas.style.cursor='crosshair';canvas.style.touchAction='none';root.append(canvas);onDispose(()=>canvas.remove());
 const ctx=canvas.getContext('2d');if(!ctx)fail('HOST_UNAVAILABLE');
 let scene={points:[],selected:''},active=0,live=true,width=640,height=280,dpr=1,cam={tx:0,ty:0,scale:1},hoverIdx=-1,drag=null,pinch=null,suppressClickUntil=0,rafId=0;const activePointers=new Map();
 const PAD={l:42,r:22,t:20,b:32};
 const clamp=(v,lo,hi)=>Math.max(lo,Math.min(hi,v));
 const isDark=()=>!!(window.matchMedia&&window.matchMedia('(prefers-color-scheme: dark)').matches);
 const bounds=()=>({x0:PAD.l,y0:PAD.t,w:Math.max(80,width-PAD.l-PAD.r),h:Math.max(80,height-PAD.t-PAD.b)});
 const pos=p=>{const b=bounds(),nx=clamp(Number.isFinite(p.x)?p.x:0,0,100)/100,ny=clamp(Number.isFinite(p.y)?p.y:0,0,100)/100;return[b.x0+(nx*b.w)*cam.scale+cam.tx,b.y0+(ny*b.h)*cam.scale+cam.ty];};
 const clampCam=()=>{const b=bounds();cam.tx=clamp(cam.tx,Math.min(0,b.w*(1-cam.scale))-24,24);cam.ty=clamp(cam.ty,Math.min(0,b.h*(1-cam.scale))-24,24);};
 const resetCam=()=>{cam={tx:0,ty:0,scale:1};schedule();};
 const zoomAt=(f,sx,sy)=>{const b=bounds(),ns=clamp(cam.scale*f,1,8),r=ns/cam.scale,lx=sx-b.x0,ly=sy-b.y0;cam.tx=lx-(lx-cam.tx)*r;cam.ty=ly-(ly-cam.ty)*r;cam.scale=ns;if(cam.scale<=1.001){cam.scale=1;cam.tx=0;cam.ty=0;}else clampCam();schedule();};
 const rr=(x,y,w,h,r)=>{const k=Math.min(r,w/2,h/2);ctx.beginPath();ctx.moveTo(x+k,y);ctx.arcTo(x+w,y,x+w,y+h,k);ctx.arcTo(x+w,y+h,x,y+h,k);ctx.arcTo(x,y+h,x,y,k);ctx.arcTo(x,y,x+w,y,k);ctx.closePath();};
 const findNearest=(sx,sy,maxR)=>{let nearest=-1,best=Infinity;(scene.points||[]).forEach((p,i)=>{const[px,py]=pos(p),d=(sx-px)**2+(sy-py)**2;if(d<best){best=d;nearest=i;}});if(nearest>=0&&maxR!==undefined&&best>maxR*maxR)return -1;return nearest;};
 const draw=()=>{rafId=0;if(!live)return;const cw=Math.max(200,Math.min(2048,root.clientWidth||640)),ch=Math.max(260,Math.min(1024,root.clientHeight||280));dpr=clamp(window.devicePixelRatio||1,1,2);if(width!==cw||height!==ch||canvas.width!==Math.round(cw*dpr)||canvas.height!==Math.round(ch*dpr)){width=cw;height=ch;canvas.width=Math.round(cw*dpr);canvas.height=Math.round(ch*dpr);}ctx.setTransform(dpr,0,0,dpr,0,0);
  const dark=isDark(),t=dark?{bg:'#0f172a',plot:'#131d33',grid:'rgba(148,163,184,0.14)',quad:'rgba(148,163,184,0.32)',bd:'rgba(148,163,184,0.28)',tick:'#94a3b8',pt:'#2dd4bf',hov:'#38bdf8',sel:'#60a5fa',st:'#0f172a',hs:'rgba(96,165,250,0.26)',hh:'rgba(56,189,248,0.22)',lb:'#e2e8f0',lbg:'rgba(15,23,42,0.82)',ch:'rgba(56,189,248,0.45)',tb:'rgba(15,23,42,0.95)',tbd:'rgba(148,163,184,0.35)',tt:'#f8fafc',tm:'#cbd5e1',hb:'rgba(15,23,42,0.78)',ht:'#94a3b8'}:{bg:'#f7faf8',plot:'#ffffff',grid:'#e6efe9',quad:'#c7dbd0',bd:'#cfdcd4',tick:'#52665c',pt:'#12786a',hov:'#0284c7',sel:'#1d4ed8',st:'#ffffff',hs:'rgba(29,78,216,0.18)',hh:'rgba(2,132,199,0.18)',lb:'#172921',lbg:'rgba(255,255,255,0.86)',ch:'rgba(18,120,106,0.42)',tb:'rgba(18,32,26,0.94)',tbd:'rgba(255,255,255,0.18)',tt:'#ffffff',tm:'#cbd5e1',hb:'rgba(255,255,255,0.88)',ht:'#4b6156'};
  const b=bounds();ctx.fillStyle=t.bg;ctx.fillRect(0,0,width,height);ctx.fillStyle=t.plot;rr(b.x0,b.y0,b.w,b.h,8);ctx.fill();
  ctx.save();rr(b.x0,b.y0,b.w,b.h,8);ctx.clip();
  const step=cam.scale>=3.5?10:(cam.scale>=1.8?20:25);
  for(let v=0;v<=100;v+=step){const[gx]=pos({x:v,y:0}),[,gy]=pos({x:0,y:v}),mid=v===50;ctx.strokeStyle=mid?t.quad:t.grid;ctx.lineWidth=mid?1.25:1;ctx.setLineDash(mid?[4,4]:[]);if(gx>=b.x0&&gx<=b.x0+b.w){ctx.beginPath();ctx.moveTo(Math.round(gx)+0.5,b.y0);ctx.lineTo(Math.round(gx)+0.5,b.y0+b.h);ctx.stroke();}if(gy>=b.y0&&gy<=b.y0+b.h){ctx.beginPath();ctx.moveTo(b.x0,Math.round(gy)+0.5);ctx.lineTo(b.x0+b.w,Math.round(gy)+0.5);ctx.stroke();}}ctx.setLineDash([]);
  const pts=scene.points||[],hp=hoverIdx>=0&&hoverIdx<pts.length?pts[hoverIdx]:null;
  if(hp){const[hx,hy]=pos(hp);ctx.strokeStyle=t.ch;ctx.lineWidth=1;ctx.setLineDash([4,4]);ctx.beginPath();ctx.moveTo(hx,b.y0);ctx.lineTo(hx,b.y0+b.h);ctx.stroke();ctx.beginPath();ctx.moveTo(b.x0,hy);ctx.lineTo(b.x0+b.w,hy);ctx.stroke();ctx.setLineDash([]);}
  const order=pts.map((p,i)=>({p,i,sel:p.id===scene.selected,hov:i===hoverIdx,pr:p.id===scene.selected?2:(i===hoverIdx?1:0)})).sort((a,c)=>a.pr-c.pr);
  for(const it of order){const[x,y]=pos(it.p);if(it.sel){ctx.beginPath();ctx.arc(x,y,15,0,Math.PI*2);ctx.fillStyle=t.hs;ctx.fill();}else if(it.hov){ctx.beginPath();ctx.arc(x,y,13,0,Math.PI*2);ctx.fillStyle=t.hh;ctx.fill();}ctx.beginPath();ctx.arc(x,y,it.sel?7.5:(it.hov?7:5.5),0,Math.PI*2);ctx.fillStyle=it.sel?t.sel:(it.hov?t.hov:t.pt);ctx.fill();ctx.strokeStyle=t.st;ctx.lineWidth=2;ctx.stroke();}
  const placed=[];for(const it of order.slice().reverse()){const[x,y]=pos(it.p);ctx.font=(it.sel||it.hov)?'700 11.5px system-ui,sans-serif':'500 11px system-ui,sans-serif';const tw=ctx.measureText(it.p.label).width,left=x+12+tw+6>b.x0+b.w,lx=left?x-11-tw:x+11,box={x0:lx-3,y0:y-9,x1:lx+tw+3,y1:y+8};let ov=false;if(!it.sel&&!it.hov){for(const o of placed){if(!(box.x1<o.x0||box.x0>o.x1||box.y1<o.y0||box.y0>o.y1)){ov=true;break;}}}if(ov)continue;placed.push(box);ctx.fillStyle=t.lbg;rr(box.x0,box.y0,box.x1-box.x0,box.y1-box.y0,4);ctx.fill();ctx.fillStyle=it.sel?t.sel:t.lb;ctx.textAlign='left';ctx.textBaseline='middle';ctx.fillText(it.p.label,lx,y);}
  if(hp){const[hx,hy]=pos(hp),tt=String(hp.label||hp.id),tm='X: '+Number(hp.x).toFixed(1)+' · Y: '+Number(hp.y).toFixed(1);ctx.font='700 12px system-ui,sans-serif';const w1=ctx.measureText(tt).width;ctx.font='500 11px system-ui,sans-serif';const w2=ctx.measureText(tm).width,cw2=Math.max(w1,w2)+20,ch2=42;let tx=hx+14,ty=hy-ch2-10;if(tx+cw2>b.x0+b.w-6)tx=hx-cw2-14;if(tx<b.x0+6)tx=b.x0+6;if(ty<b.y0+6)ty=hy+14;if(ty+ch2>b.y0+b.h-6)ty=b.y0+b.h-ch2-6;ctx.fillStyle=t.tb;rr(tx,ty,cw2,ch2,7);ctx.fill();ctx.strokeStyle=t.tbd;ctx.lineWidth=1;ctx.stroke();ctx.textAlign='left';ctx.textBaseline='top';ctx.font='700 12px system-ui,sans-serif';ctx.fillStyle=t.tt;ctx.fillText(tt,tx+10,ty+8);ctx.font='500 11px system-ui,sans-serif';ctx.fillStyle=t.tm;ctx.fillText(tm,tx+10,ty+24);}
  ctx.restore();ctx.strokeStyle=t.bd;ctx.lineWidth=1;rr(b.x0,b.y0,b.w,b.h,8);ctx.stroke();
  ctx.font='500 10.5px system-ui,sans-serif';ctx.fillStyle=t.tick;for(let v=0;v<=100;v+=step){const[gx]=pos({x:v,y:0}),[,gy]=pos({x:0,y:v});if(gx>=b.x0-2&&gx<=b.x0+b.w+2){ctx.textAlign='center';ctx.textBaseline='top';ctx.fillText(String(v),gx,b.y0+b.h+6);}if(gy>=b.y0-2&&gy<=b.y0+b.h+2){ctx.textAlign='right';ctx.textBaseline='middle';ctx.fillText(String(v),b.x0-7,gy);}}
 };
 const schedule=()=>{if(!live||rafId)return;rafId=requestAnimationFrame(draw);};
 const choose=index=>{if(!live||!scene.points.length)return;active=(index+scene.points.length)%scene.points.length;emit({id:scene.points[active].id});};
 const xy=e=>{const r=canvas.getBoundingClientRect();return[e.clientX-r.left,e.clientY-r.top];};
 canvas.addEventListener('keydown',e=>{if(e.key==='ArrowRight'||e.key==='ArrowLeft'){e.preventDefault();choose(active+(e.key==='ArrowRight'?1:-1));}else if(e.key==='Enter')choose(active);else if(e.key==='+'||e.key==='='){e.preventDefault();const b=bounds();zoomAt(1.3,b.x0+b.w/2,b.y0+b.h/2);}else if(e.key==='-'||e.key==='_'){e.preventDefault();const b=bounds();zoomAt(1/1.3,b.x0+b.w/2,b.y0+b.h/2);}else if(e.key==='0'||e.key==='r'||e.key==='R'){e.preventDefault();resetCam();}},{signal});
 canvas.addEventListener('wheel',e=>{e.preventDefault();const[sx,sy]=xy(e),u=e.deltaMode===1?16:(e.deltaMode===2?120:1),dx=e.deltaX*u,dy=e.deltaY*u;if(e.ctrlKey||e.metaKey){zoomAt(Math.exp(-clamp(dy,-60,60)*0.01),sx,sy);}else if(e.deltaMode===0&&cam.scale>1.01&&(Math.abs(dx)>0||!Number.isInteger(e.deltaY)||Math.abs(dy)<48)){cam.tx-=dx;cam.ty-=dy;clampCam();schedule();}else{zoomAt(Math.exp(-clamp(dy,-160,160)*0.0022),sx,sy);}},{signal,passive:false});
 canvas.addEventListener('pointerdown',e=>{if(e.pointerType!=='touch'&&e.button!==0)return;canvas.focus({preventScroll:true});const[sx,sy]=xy(e);if(e.pointerType==='touch'){activePointers.set(e.pointerId,[sx,sy]);try{canvas.setPointerCapture(e.pointerId);}catch{}if(activePointers.size===2){const pts=Array.from(activePointers.values());drag=null;pinch={dist:Math.hypot(pts[1][0]-pts[0][0],pts[1][1]-pts[0][1]),mx:(pts[0][0]+pts[1][0])/2,my:(pts[0][1]+pts[1][1])/2};return;}}drag={sx,sy,tx:cam.tx,ty:cam.ty,moved:false};canvas.style.cursor='grabbing';try{canvas.setPointerCapture(e.pointerId);}catch{}},{signal});
 canvas.addEventListener('pointermove',e=>{const[sx,sy]=xy(e);if(e.pointerType==='touch'&&activePointers.has(e.pointerId)){activePointers.set(e.pointerId,[sx,sy]);if(pinch&&activePointers.size>=2){const pts=Array.from(activePointers.values()),dist=Math.hypot(pts[1][0]-pts[0][0],pts[1][1]-pts[0][1]),mx=(pts[0][0]+pts[1][0])/2,my=(pts[0][1]+pts[1][1])/2;cam.tx+=mx-pinch.mx;cam.ty+=my-pinch.my;if(pinch.dist>4&&dist>4)zoomAt(dist/pinch.dist,mx,my);else{clampCam();schedule();}pinch={dist,mx,my};return;}}if(drag){const dx=sx-drag.sx,dy=sy-drag.sy;if(dx*dx+dy*dy>16)drag.moved=true;if(drag.moved){cam.tx=drag.tx+dx;cam.ty=drag.ty+dy;clampCam();schedule();}return;}const nh=findNearest(sx,sy,22);if(nh!==hoverIdx){hoverIdx=nh;canvas.style.cursor=nh>=0?'pointer':(cam.scale>1.02?'grab':'crosshair');schedule();}},{signal});
 const endDrag=e=>{if(e.pointerType==='touch'){activePointers.delete(e.pointerId);if(activePointers.size<2&&pinch){pinch=null;try{canvas.releasePointerCapture(e.pointerId);}catch{}return;}}if(!drag)return;const moved=drag.moved,[sx,sy]=xy(e);drag=null;try{canvas.releasePointerCapture(e.pointerId);}catch{}canvas.style.cursor=hoverIdx>=0?'pointer':(cam.scale>1.02?'grab':'crosshair');suppressClickUntil=Date.now()+80;if(!moved){const n=findNearest(sx,sy);if(n>=0)choose(n);}};
 canvas.addEventListener('pointerup',endDrag,{signal});canvas.addEventListener('pointercancel',endDrag,{signal});
 canvas.addEventListener('pointerleave',()=>{if(!drag&&hoverIdx!==-1){hoverIdx=-1;schedule();}},{signal});
 canvas.addEventListener('dblclick',resetCam,{signal});
 canvas.addEventListener('click',e=>{if(Date.now()<suppressClickUntil)return;const[sx,sy]=xy(e),n=findNearest(sx,sy);if(n>=0)choose(n);},{signal});
 const observer=new ResizeObserver(()=>schedule());onDispose(()=>{if(rafId)cancelAnimationFrame(rafId);observer.disconnect();});observer.observe(root);
 return {update(value){scene=value;active=Math.max(0,scene.points.findIndex(p=>p.id===scene.selected));if(hoverIdx>=scene.points.length)hoverIdx=-1;draw();},dispose(){live=false;if(rafId)cancelAnimationFrame(rafId);observer.disconnect();canvas.remove();}};
}}"#;

const CANVAS_BOARD_ENTRY: &str = r#"canvas_board:{validate(value){
 const ids=new Set();
 for(const n of value.nodes){if(ids.has(n.id))fail('DUPLICATE_KEY');if(!Number.isFinite(n.x)||!Number.isFinite(n.y)||!Number.isFinite(n.w)||!Number.isFinite(n.h)||n.w<=0||n.h<=0)fail('VALUE_REJECTED');ids.add(n.id);}
 const eids=new Set();
 for(const e of value.edges){if(eids.has(e.id))fail('DUPLICATE_KEY');eids.add(e.id);}
},create:(root,emit,scope)=>{
 const {signal,onDispose}=scope;
 const wrap=document.createElement('div');wrap.className='wodget-canvas-board-wrap';wrap.style.position='relative';wrap.style.width='100%';wrap.style.height='100%';wrap.style.minHeight='460px';wrap.style.overflow='hidden';
 const canvas=document.createElement('canvas');canvas.tabIndex=0;canvas.className='wodget-canvas-board';canvas.setAttribute('aria-label',root.getAttribute('aria-label')||'Interactive whiteboard canvas. Drag notes to move, drag selection corners to resize, double-click any box, title, or arrow to edit text directly in place.');canvas.style.width='100%';canvas.style.height='100%';canvas.style.minHeight='460px';canvas.style.display='block';canvas.style.cursor='grab';canvas.style.touchAction='none';wrap.append(canvas);root.append(wrap);onDispose(()=>wrap.remove());
 const ctx=canvas.getContext('2d');if(!ctx)fail('HOST_UNAVAILABLE');
 const clamp=(v,lo,hi)=>Math.max(lo,Math.min(hi,v));
 const isDark=()=>!!(window.matchMedia&&window.matchMedia('(prefers-color-scheme: dark)').matches);
 const safeColor=(c,fb)=>(typeof c==='string'&&/^#[0-9a-fA-F]{3,8}$/.test(c))?c:fb;
 const GRID=20;
 let scene={nodes:[],edges:[],selected_id:'',selected_edge_id:'',tool:'select',snap_grid:true,show_grid:true,command:'',command_seq:0};
 let live=true,width=880,height=480,dpr=1,cam={tx:60,ty:60,scale:1},initializedCam=false,lastCmdSeq=-1,activeIdx=0,rafId=0,hoverId='',hoverEdgeId='',hoverHandle=null,drag=null,pinch=null,activeEditor=null;
 const localRect=new Map(),nodeBodyTop=new Map(),activePointers=new Map();
 const w2s=(wx,wy)=>[wx*cam.scale+cam.tx,wy*cam.scale+cam.ty];
 const s2w=(sx,sy)=>[(sx-cam.tx)/cam.scale,(sy-cam.ty)/cam.scale];
 const snap=v=>scene.snap_grid?Math.round(v/GRID)*GRID:Math.round(v);
 const nrect=n=>{const o=localRect.get(n.id);return o||({x:n.x,y:n.y,w:n.w,h:n.h});};
 const edTitle=id=>!!(activeEditor&&activeEditor.eventKind==='edit_node_title'&&activeEditor.nodeId===id);
 const edBody=id=>!!(activeEditor&&activeEditor.eventKind==='edit_node_body'&&activeEditor.nodeId===id);
 const edEdge=id=>!!(activeEditor&&activeEditor.eventKind==='edit_edge_label'&&activeEditor.edgeId===id);
 const rr=(x,y,w,h,r)=>{const k=Math.min(r,w/2,h/2);ctx.beginPath();ctx.moveTo(x+k,y);ctx.arcTo(x+w,y,x+w,y+h,k);ctx.arcTo(x+w,y+h,x,y+h,k);ctx.arcTo(x,y+h,x,y,k);ctx.arcTo(x,y,x+w,y,k);ctx.closePath();};
 const wrapTxt=(txt,mw,ml)=>{const raw=String(txt||'').trim();if(!raw)return[];const ws=raw.split(/\s+/),ls=[];let cur='';for(const w of ws){const t=cur?cur+' '+w:w;if(ctx.measureText(t).width<=mw||!cur)cur=t;else{ls.push(cur);cur=w;if(ls.length>=ml)break;}}if(cur&&ls.length<ml)ls.push(cur);return ls;};
 const anchor=(ax,ay,aw,ah,bx,by)=>{const cx=ax+aw/2,cy=ay+ah/2,dx=bx-cx,dy=by-cy;if(Math.abs(dx)<0.001&&Math.abs(dy)<0.001)return[cx,cy];const t=Math.min(Math.abs(dx)>0.001?(aw/2+2)/Math.abs(dx):Infinity,Math.abs(dy)>0.001?(ah/2+2)/Math.abs(dy):Infinity);return[cx+dx*t,cy+dy*t];};
 const edgeGeom=(edge,byId)=>{const a=byId.get(edge.from_id),b=byId.get(edge.to_id);if(!a||!b)return null;const ar=nrect(a),br=nrect(b),[x1,y1]=anchor(ar.x,ar.y,ar.w,ar.h,br.x+br.w/2,br.y+br.h/2),[x2,y2]=anchor(br.x,br.y,br.w,br.h,ar.x+ar.w/2,ar.y+ar.h/2),dx=x2-x1,dy=y2-y1,d=Math.hypot(dx,dy);if(d<4)return null;const bend=Math.min(48,d*0.18),cx=(x1+x2)/2+(-dy/d)*bend*0.28,cy=(y1+y2)/2+(dx/d)*bend*0.28;return{x1,y1,x2,y2,cx,cy,lx:0.25*x1+0.5*cx+0.25*x2,ly:0.25*y1+0.5*cy+0.25*y2};};
 const drawHandles=(r,nid)=>{const ac=(drag&&drag.mode==='resize'&&drag.node.id===nid)?drag.corner:(hoverHandle&&hoverHandle.node.id===nid?hoverHandle.corner:'');for(const[k,cx,cy]of[['nw',r.x,r.y],['ne',r.x+r.w,r.y],['sw',r.x,r.y+r.h],['se',r.x+r.w,r.y+r.h]]){const hot=k===ac;ctx.fillStyle=hot?'#2563eb':'#ffffff';ctx.strokeStyle='#2563eb';ctx.lineWidth=2;ctx.beginPath();ctx.arc(cx,cy,hot?5.5:4.2,0,Math.PI*2);ctx.fill();ctx.stroke();}};
 const hitHandle=(sx,sy)=>{if(!scene.selected_id||scene.tool==='pan'||scene.tool==='sticky'||scene.tool==='connect')return null;const n=(scene.nodes||[]).find(nd=>nd.id===scene.selected_id);if(!n)return null;const r=nrect(n);for(const[corner,wx,wy]of[['nw',r.x,r.y],['ne',r.x+r.w,r.y],['sw',r.x,r.y+r.h],['se',r.x+r.w,r.y+r.h]]){const[hx,hy]=w2s(wx,wy);if(Math.hypot(sx-hx,sy-hy)<=10)return{node:n,corner};}return null;};
 const arrow=(g,col,dashed,label,dark,sel,hov,edTxt)=>{const{x1,y1,x2,y2,cx,cy,lx,ly}=g,isEd=typeof edTxt==='string';ctx.save();if(sel){ctx.strokeStyle='rgba(37,99,235,0.22)';ctx.lineWidth=7;ctx.beginPath();ctx.moveTo(x1,y1);ctx.quadraticCurveTo(cx,cy,x2,y2);ctx.stroke();}ctx.strokeStyle=col;ctx.lineWidth=sel?2.8:(hov?2.5:2);if(dashed)ctx.setLineDash([6,4]);ctx.beginPath();ctx.moveTo(x1,y1);ctx.quadraticCurveTo(cx,cy,x2,y2);ctx.stroke();ctx.setLineDash([]);const a=Math.atan2(y2-cy,x2-cx),h=sel?11:9;ctx.fillStyle=col;ctx.beginPath();ctx.moveTo(x2,y2);ctx.lineTo(x2-h*Math.cos(a-0.42),y2-h*Math.sin(a-0.42));ctx.lineTo(x2-h*Math.cos(a+0.42),y2-h*Math.sin(a+0.42));ctx.closePath();ctx.fill();const dl=isEd?edTxt:(label||(sel?'dbl-click to label':''));if(isEd||dl){ctx.font=(sel||isEd)?'700 10.5px system-ui,sans-serif':'600 10.5px system-ui,sans-serif';const tw=Math.max(isEd?92:0,ctx.measureText(dl||' ').width+18);ctx.fillStyle=(sel||isEd)?(dark?'rgba(30,58,138,0.95)':'#eff6ff'):(dark?'rgba(15,23,42,0.92)':'rgba(255,255,255,0.94)');rr(lx-tw/2,ly-10,tw,20,10);ctx.fill();ctx.strokeStyle=(sel||isEd)?'#2563eb':(dark?'rgba(148,163,184,0.35)':'rgba(15,23,42,0.16)');ctx.lineWidth=(sel||isEd)?1.5:1;ctx.stroke();if(!isEd){ctx.fillStyle=sel?(dark?'#eff6ff':'#1d4ed8'):(dark?'#e2e8f0':'#1e293b');ctx.textAlign='center';ctx.textBaseline='middle';ctx.fillText(dl,lx,ly);}}ctx.restore();};
 const fitView=()=>{const ns=scene.nodes||[];if(!ns.length){cam={tx:60,ty:60,scale:1};return;}let x0=Infinity,y0=Infinity,x1=-Infinity,y1=-Infinity;for(const n of ns){const r=nrect(n);x0=Math.min(x0,r.x);y0=Math.min(y0,r.y);x1=Math.max(x1,r.x+r.w);y1=Math.max(y1,r.y+r.h);}const bw=Math.max(120,x1-x0),bh=Math.max(120,y1-y0),s=clamp(Math.min((width-96)/bw,(height-96)/bh),0.35,1.45);cam.scale=s;cam.tx=(width-bw*s)/2-x0*s;cam.ty=(height-bh*s)/2-y0*s;};
 const emitEv=p=>emit(Object.assign({kind:'',node_id:'',target_id:'',edge_id:'',text_val:'',x:0,y:0,w:0,h:0,zoom:Number(cam.scale.toFixed(2))},p));
 const closeEd=commit=>{if(!activeEditor)return;const ed=activeEditor;activeEditor=null;const v=ed.el.value;ed.el.remove();if(commit&&v!==ed.initial)emitEv({kind:ed.eventKind,node_id:ed.nodeId||'',edge_id:ed.edgeId||'',text_val:v,x:ed.x||0,y:ed.y||0});draw();};
 const openEd=o=>{closeEd(true);const inp=document.createElement(o.multiline?'textarea':'input');if(!o.multiline)inp.type='text';inp.value=String(o.initial||'');inp.spellcheck=false;const[sx,sy]=w2s(o.wx,o.wy);inp.style.position='absolute';inp.style.left=sx+'px';inp.style.top=sy+'px';inp.style.width=Math.max(40,o.ww)+'px';inp.style.height=Math.max(16,o.wh)+'px';inp.style.transform='scale('+cam.scale+')';inp.style.transformOrigin='top left';inp.style.boxSizing='border-box';inp.style.zIndex='10';inp.style.margin='0';inp.style.padding='0';inp.style.border='none';inp.style.outline='none';inp.style.boxShadow='none';inp.style.background='transparent';inp.style.fontFamily='system-ui,sans-serif';inp.style.fontSize=o.fontSize||'12px';inp.style.fontWeight=o.fontWeight||'400';inp.style.lineHeight=o.lineHeight||'16px';inp.style.color=o.fg||'#1e293b';inp.style.caretColor=o.caret||o.fg||'#2563eb';inp.style.textAlign=o.align||'left';inp.style.overflow='hidden';if(o.multiline)inp.style.resize='none';activeEditor={el:inp,eventKind:o.eventKind,nodeId:o.nodeId||'',edgeId:o.edgeId||'',x:o.x||0,y:o.y||0,initial:String(o.initial||'')};inp.addEventListener('keydown',e=>{e.stopPropagation();if(e.key==='Escape'){e.preventDefault();closeEd(false);canvas.focus({preventScroll:true});}else if(e.key==='Enter'&&(!o.multiline||e.ctrlKey||e.metaKey)){e.preventDefault();closeEd(true);canvas.focus({preventScroll:true});}});inp.addEventListener('input',()=>{if(o.redrawOnInput)schedule();});inp.addEventListener('pointerdown',e=>e.stopPropagation());inp.addEventListener('dblclick',e=>e.stopPropagation());inp.addEventListener('blur',()=>closeEd(true));wrap.append(inp);draw();inp.focus({preventScroll:true});try{const end=inp.value.length;inp.setSelectionRange(end,end);}catch{}};
 const openNodeEd=(n,wy)=>{const r=nrect(n),dark=isDark();if(n.kind==='frame'){openEd({multiline:false,wx:r.x+22,wy:r.y-10,ww:Math.max(120,r.w-36),wh:18,fontSize:'12px',fontWeight:'700',lineHeight:'18px',fg:'#ffffff',caret:'#ffffff',initial:n.title,eventKind:'edit_node_title',nodeId:n.id,x:Math.round(r.x),y:Math.round(r.y),redrawOnInput:true});return;}const st=n.kind!=='card',px=st?12:16,tt=st?(r.y+15):(r.y+12),bt=nodeBodyTop.get(n.id)||(tt+21),et=wy===undefined||wy<bt-2,tfg=st?'#1e293b':(dark?'#f8fafc':'#14221c'),bfg=st?'#334155':(dark?'#cbd5e1':'#475b52');if(et){openEd({multiline:false,wx:r.x+px,wy:tt,ww:Math.max(60,r.w-px*2),wh:20,fontSize:'13px',fontWeight:'700',lineHeight:'17px',fg:tfg,caret:'#2563eb',initial:n.title,eventKind:'edit_node_title',nodeId:n.id,x:Math.round(r.x),y:Math.round(r.y)});}else{openEd({multiline:true,wx:r.x+px,wy:bt-1,ww:Math.max(60,r.w-px*2),wh:Math.max(36,r.y+r.h-bt-8),fontSize:'11.5px',fontWeight:'400',lineHeight:'16px',fg:bfg,caret:'#2563eb',initial:n.body,eventKind:'edit_node_body',nodeId:n.id,x:Math.round(r.x),y:Math.round(r.y)});}};
 const openEdgeEd=edge=>{const g=edgeGeom(edge,new Map((scene.nodes||[]).map(n=>[n.id,n])));if(!g)return;const dark=isDark();openEd({multiline:false,wx:g.lx-60,wy:g.ly-8,ww:120,wh:16,fontSize:'10.5px',fontWeight:'700',lineHeight:'16px',align:'center',fg:dark?'#eff6ff':'#1d4ed8',caret:dark?'#ffffff':'#1d4ed8',initial:edge.label,eventKind:'edit_edge_label',edgeId:edge.id,x:Math.round(g.lx),y:Math.round(g.ly),redrawOnInput:true});};
 const zoomAt=(f,sx,sy)=>{closeEd(true);const ns=clamp(cam.scale*f,0.25,4),r=ns/cam.scale;cam.tx=sx-(sx-cam.tx)*r;cam.ty=sy-(sy-cam.ty)*r;cam.scale=ns;schedule();};
 const hitNode=(sx,sy,frOnly)=>{const[wx,wy]=s2w(sx,sy),ns=scene.nodes||[];for(let i=ns.length-1;i>=0;i--){const n=ns[i],fr=n.kind==='frame';if(frOnly===true&&!fr)continue;if(frOnly===false&&fr)continue;const r=nrect(n),tp=fr?14:0;if(wx>=r.x&&wx<=r.x+r.w&&wy>=r.y-tp&&wy<=r.y+r.h)return n;}return null;};
 const hitEdge=(sx,sy)=>{const[wx,wy]=s2w(sx,sy),byId=new Map((scene.nodes||[]).map(n=>[n.id,n])),tol=11/Math.max(0.35,cam.scale);let best=null,bd=tol;for(const e of scene.edges||[]){const g=edgeGeom(e,byId);if(!g)continue;const lw=Math.max(36,String(e.label||'').length*6.5+16);if(Math.abs(wx-g.lx)<=lw/2+4&&Math.abs(wy-g.ly)<=13/Math.max(0.5,cam.scale))return e;for(let s=0;s<=12;s++){const t=s/12,mt=1-t,d=Math.hypot(wx-(mt*mt*g.x1+2*mt*t*g.cx+t*t*g.x2),wy-(mt*mt*g.y1+2*mt*t*g.cy+t*t*g.y2));if(d<bd){bd=d;best=e;}}}return best;};
 const cCur=c=>(c==='nw'||c==='se')?'nwse-resize':'nesw-resize';
 const setCur=()=>{if(drag){canvas.style.cursor=drag.mode==='resize'?cCur(drag.corner):(drag.mode==='connect'?'crosshair':'grabbing');return;}if(hoverHandle){canvas.style.cursor=cCur(hoverHandle.corner);return;}const t=scene.tool||'select';canvas.style.cursor=t==='pan'?'grab':((t==='sticky'||t==='connect')?'crosshair':(hoverEdgeId?'pointer':(hoverId?'move':'grab')));};
 const draw=()=>{rafId=0;if(!live)return;const cw=Math.max(280,Math.min(2400,wrap.clientWidth||root.clientWidth||880)),ch=Math.max(360,Math.min(1400,wrap.clientHeight||root.clientHeight||480));dpr=clamp(window.devicePixelRatio||1,1,2);if(width!==cw||height!==ch||canvas.width!==Math.round(cw*dpr)||canvas.height!==Math.round(ch*dpr)){width=cw;height=ch;canvas.width=Math.round(cw*dpr);canvas.height=Math.round(ch*dpr);if(!initializedCam&&(scene.nodes||[]).length){fitView();initializedCam=true;}}ctx.setTransform(dpr,0,0,dpr,0,0);
  const dark=isDark();ctx.fillStyle=dark?'#0b1220':'#f4f6f4';ctx.fillRect(0,0,width,height);
  if(scene.show_grid){const step=cam.scale<0.55?GRID*2:GRID,[wx0,wy0]=s2w(0,0),[wx1,wy1]=s2w(width,height);ctx.fillStyle=dark?'rgba(148,163,184,0.22)':'rgba(71,85,105,0.22)';const r=clamp(cam.scale*1.15,0.8,1.8);for(let gx=Math.floor(wx0/step)*step;gx<=wx1;gx+=step){const sx=gx*cam.scale+cam.tx;for(let gy=Math.floor(wy0/step)*step;gy<=wy1;gy+=step){ctx.fillRect(sx-r/2,gy*cam.scale+cam.ty-r/2,r,r);}}}
  ctx.save();ctx.translate(cam.tx,cam.ty);ctx.scale(cam.scale,cam.scale);
  const ns=scene.nodes||[],byId=new Map(ns.map(n=>[n.id,n]));
  for(const n of ns){if(n.kind!=='frame')continue;const r=nrect(n),ac=safeColor(n.color,'#12786a'),sel=n.id===scene.selected_id,et=edTitle(n.id);ctx.fillStyle=dark?'rgba(30,41,59,0.42)':'rgba(255,255,255,0.58)';rr(r.x,r.y,r.w,r.h,14);ctx.fill();ctx.strokeStyle=sel?'#2563eb':(dark?'rgba(148,163,184,0.34)':'rgba(100,116,139,0.34)');ctx.lineWidth=sel?2.5:1.5;ctx.setLineDash(sel?[]:[8,6]);ctx.stroke();ctx.setLineDash([]);ctx.font='700 12px system-ui,sans-serif';const bt=et?(activeEditor.el.value||' '):String(n.title||n.id),bw=Math.min(r.w-20,Math.max(et?136:0,ctx.measureText(bt).width+24));ctx.fillStyle=(sel||et)?'#2563eb':ac;rr(r.x+12,r.y-13,bw,24,12);ctx.fill();if(!et){ctx.fillStyle='#ffffff';ctx.textAlign='left';ctx.textBaseline='middle';ctx.fillText(bt,r.x+22,r.y-1);}if(sel)drawHandles(r,n.id);}
  for(const e of scene.edges||[]){const g=edgeGeom(e,byId);if(!g)continue;const esel=e.id===scene.selected_edge_id,ehov=e.id===hoverEdgeId,ee=edEdge(e.id),col=(esel||ee)?'#2563eb':(ehov?'#0284c7':((e.from_id===scene.selected_id||e.to_id===scene.selected_id)?'#2563eb':(dark?'#64748b':'#475569')));arrow(g,col,!!e.dashed,e.label,dark,esel||ee,ehov,ee?activeEditor.el.value:null);}
  for(const n of ns){if(n.kind==='frame')continue;const r=nrect(n),sel=n.id===scene.selected_id,et=edTitle(n.id),eb=edBody(n.id),sticky=n.kind!=='card',fill=safeColor(n.color,sticky?'#fef08a':'#12786a');ctx.save();ctx.shadowColor=dark?'rgba(0,0,0,0.45)':'rgba(15,23,42,0.14)';ctx.shadowBlur=sel?18:10;ctx.shadowOffsetY=sel?6:4;if(sticky){ctx.fillStyle=fill;rr(r.x,r.y,r.w,r.h,8);ctx.fill();ctx.shadowColor='transparent';ctx.strokeStyle=(sel||et||eb)?'#2563eb':'rgba(15,23,42,0.16)';ctx.lineWidth=(sel||et||eb)?2.5:1;rr(r.x,r.y,r.w,r.h,8);ctx.stroke();ctx.fillStyle='#1e293b';ctx.font='700 13px system-ui,sans-serif';ctx.textAlign='left';ctx.textBaseline='top';const tl=wrapTxt(n.title||'Untitled',r.w-24,2);let cy=r.y+16;for(const l of tl){if(!et)ctx.fillText(l,r.x+12,cy);cy+=17;}if(!tl.length)cy+=17;cy+=4;nodeBodyTop.set(n.id,cy);if(!eb){ctx.fillStyle='#334155';ctx.font='400 11.5px system-ui,sans-serif';for(const l of wrapTxt(n.body,r.w-24,Math.max(1,Math.floor((r.y+r.h-cy-8)/16)))){ctx.fillText(l,r.x+12,cy);cy+=16;}}}else{ctx.fillStyle=dark?'#162033':'#ffffff';rr(r.x,r.y,r.w,r.h,10);ctx.fill();ctx.shadowColor='transparent';ctx.fillStyle=fill;rr(r.x,r.y,6,r.h,6);ctx.fill();ctx.strokeStyle=(sel||et||eb)?'#2563eb':(dark?'rgba(148,163,184,0.28)':'#d6dfd9');ctx.lineWidth=(sel||et||eb)?2.5:1.25;rr(r.x,r.y,r.w,r.h,10);ctx.stroke();ctx.fillStyle=dark?'#f8fafc':'#14221c';ctx.font='700 13px system-ui,sans-serif';ctx.textAlign='left';ctx.textBaseline='top';const tl=wrapTxt(n.title||'Card',r.w-28,2);let cy=r.y+13;for(const l of tl){if(!et)ctx.fillText(l,r.x+16,cy);cy+=17;}if(!tl.length)cy+=17;cy+=4;nodeBodyTop.set(n.id,cy);if(!eb){ctx.fillStyle=dark?'#cbd5e1':'#475b52';ctx.font='400 11.5px system-ui,sans-serif';for(const l of wrapTxt(n.body,r.w-28,Math.max(1,Math.floor((r.y+r.h-cy-8)/16)))){ctx.fillText(l,r.x+16,cy);cy+=16;}}}if(sel)drawHandles(r,n.id);ctx.restore();}
  ctx.restore();
 };
 const schedule=()=>{if(!live||rafId)return;rafId=requestAnimationFrame(draw);};
 const xy=e=>{const r=canvas.getBoundingClientRect();return[e.clientX-r.left,e.clientY-r.top];};
 canvas.addEventListener('pointerdown',e=>{if(e.pointerType!=='touch'&&e.button!==0)return;closeEd(true);canvas.focus({preventScroll:true});const[sx,sy]=xy(e);if(e.pointerType==='touch'){activePointers.set(e.pointerId,[sx,sy]);try{canvas.setPointerCapture(e.pointerId);}catch{}if(activePointers.size===2){const pts=Array.from(activePointers.values());drag=null;localRect.clear();pinch={dist:Math.hypot(pts[1][0]-pts[0][0],pts[1][1]-pts[0][1]),mx:(pts[0][0]+pts[1][0])/2,my:(pts[0][1]+pts[1][1])/2};return;}}const[wx,wy]=s2w(sx,sy),tool=scene.tool||'select',hd=hitHandle(sx,sy);if(hd){const r=nrect(hd.node);drag={mode:'resize',node:hd.node,corner:hd.corner,startX:sx,startY:sy,origX:r.x,origY:r.y,origW:r.w,origH:r.h,moved:false};try{canvas.setPointerCapture(e.pointerId);}catch{}setCur();schedule();return;}const ht=hitNode(sx,sy,false),he=ht?null:hitEdge(sx,sy),hf=(ht||he)?null:hitNode(sx,sy,true),hn=ht||hf;if(tool==='sticky'){emitEv({kind:'add_node',x:snap(wx-90),y:snap(wy-60)});return;}if(tool==='connect'&&hn){drag={mode:'connect',node:hn,startX:sx,startY:sy,wx,wy,moved:false};try{canvas.setPointerCapture(e.pointerId);}catch{}setCur();schedule();return;}if(tool!=='pan'&&he){emitEv({kind:'select_edge',edge_id:he.id,x:Math.round(wx),y:Math.round(wy)});return;}if(tool!=='pan'&&hn){const r=nrect(hn);drag={mode:'node',node:hn,startX:sx,startY:sy,origX:r.x,origY:r.y,origW:r.w,origH:r.h,moved:false};try{canvas.setPointerCapture(e.pointerId);}catch{}setCur();schedule();return;}drag={mode:'pan',startX:sx,startY:sy,camTx:cam.tx,camTy:cam.ty,moved:false};try{canvas.setPointerCapture(e.pointerId);}catch{}setCur();},{signal});
 canvas.addEventListener('pointermove',e=>{const[sx,sy]=xy(e);if(e.pointerType==='touch'&&activePointers.has(e.pointerId)){activePointers.set(e.pointerId,[sx,sy]);if(pinch&&activePointers.size>=2){const pts=Array.from(activePointers.values()),dist=Math.hypot(pts[1][0]-pts[0][0],pts[1][1]-pts[0][1]),mx=(pts[0][0]+pts[1][0])/2,my=(pts[0][1]+pts[1][1])/2;cam.tx+=mx-pinch.mx;cam.ty+=my-pinch.my;if(pinch.dist>4&&dist>4)zoomAt(dist/pinch.dist,mx,my);else schedule();pinch={dist,mx,my};return;}}if(drag){const dx=sx-drag.startX,dy=sy-drag.startY;if(dx*dx+dy*dy>9)drag.moved=true;if(drag.mode==='resize'){const dw=dx/cam.scale,dh=dy/cam.scale,minW=drag.node.kind==='frame'?180:110,minH=drag.node.kind==='frame'?120:72;let nx=drag.origX,ny=drag.origY,nw=drag.origW,nh=drag.origH;if(drag.corner==='se'||drag.corner==='ne')nw=Math.max(minW,snap(drag.origW+dw));if(drag.corner==='sw'||drag.corner==='nw'){const rt=drag.origX+drag.origW;nx=Math.min(rt-minW,snap(drag.origX+dw));nw=rt-nx;}if(drag.corner==='se'||drag.corner==='sw')nh=Math.max(minH,snap(drag.origH+dh));if(drag.corner==='ne'||drag.corner==='nw'){const bt=drag.origY+drag.origH;ny=Math.min(bt-minH,snap(drag.origY+dh));nh=bt-ny;}localRect.set(drag.node.id,{x:nx,y:ny,w:nw,h:nh});schedule();}else if(drag.mode==='node'){localRect.set(drag.node.id,{x:snap(drag.origX+dx/cam.scale),y:snap(drag.origY+dy/cam.scale),w:drag.origW,h:drag.origH});schedule();}else if(drag.mode==='pan'){cam.tx=drag.camTx+dx;cam.ty=drag.camTy+dy;schedule();}else if(drag.mode==='connect'){const[wx,wy]=s2w(sx,sy);drag.wx=wx;drag.wy=wy;schedule();}return;}const nh=hitHandle(sx,sy),ht=nh?null:hitNode(sx,sy,false),he=(nh||ht)?null:hitEdge(sx,sy),hf=(nh||ht||he)?null:hitNode(sx,sy,true);hoverHandle=nh;hoverId=ht?ht.id:(hf?hf.id:'');hoverEdgeId=he?he.id:'';setCur();},{signal});
 const finish=e=>{if(e.pointerType==='touch'){activePointers.delete(e.pointerId);if(activePointers.size<2&&pinch){pinch=null;try{canvas.releasePointerCapture(e.pointerId);}catch{}return;}}if(!drag)return;const d=drag,[sx,sy]=xy(e);drag=null;try{canvas.releasePointerCapture(e.pointerId);}catch{}setCur();if(d.mode==='resize'){const r=localRect.get(d.node.id);localRect.delete(d.node.id);if(d.moved&&r)emitEv({kind:'resize_node',node_id:d.node.id,x:r.x,y:r.y,w:r.w,h:r.h});schedule();}else if(d.mode==='node'){const r=localRect.get(d.node.id);localRect.delete(d.node.id);if(d.moved&&r)emitEv({kind:'move_node',node_id:d.node.id,x:r.x,y:r.y,w:r.w,h:r.h});else emitEv({kind:'select',node_id:d.node.id,x:Math.round(d.node.x),y:Math.round(d.node.y),w:Math.round(d.node.w),h:Math.round(d.node.h)});}else if(d.mode==='connect'){const hit=hitNode(sx,sy,false)||hitNode(sx,sy,true);if(hit&&hit.id!==d.node.id)emitEv({kind:'connect',node_id:d.node.id,target_id:hit.id,x:Math.round(hit.x),y:Math.round(hit.y)});schedule();}else if(!d.moved&&scene.tool!=='pan'){const[wx,wy]=s2w(sx,sy);emitEv({kind:'clear_selection',x:Math.round(wx),y:Math.round(wy)});}};
 canvas.addEventListener('pointerup',finish,{signal});canvas.addEventListener('pointercancel',finish,{signal});
 canvas.addEventListener('dblclick',e=>{const[sx,sy]=xy(e);if(hitHandle(sx,sy))return;const[wx,wy]=s2w(sx,sy),ht=hitNode(sx,sy,false);if(ht){emitEv({kind:'select',node_id:ht.id,x:Math.round(ht.x),y:Math.round(ht.y)});openNodeEd(ht,wy);return;}const he=hitEdge(sx,sy);if(he){emitEv({kind:'select_edge',edge_id:he.id,x:Math.round(wx),y:Math.round(wy)});openEdgeEd(he);return;}const hf=hitNode(sx,sy,true);if(hf&&wy<=nrect(hf).y+26){emitEv({kind:'select',node_id:hf.id,x:Math.round(hf.x),y:Math.round(hf.y)});openNodeEd(hf,wy);return;}emitEv({kind:'add_node',x:snap(wx-90),y:snap(wy-60)});},{signal});
 canvas.addEventListener('wheel',e=>{e.preventDefault();const[sx,sy]=xy(e),u=e.deltaMode===1?16:(e.deltaMode===2?120:1),dx=e.deltaX*u,dy=e.deltaY*u;if(e.ctrlKey||e.metaKey){zoomAt(Math.exp(-clamp(dy,-60,60)*0.01),sx,sy);}else if(e.deltaMode===0&&(Math.abs(dx)>0||!Number.isInteger(e.deltaY)||Math.abs(dy)<48)){closeEd(true);cam.tx-=dx;cam.ty-=dy;schedule();}else{zoomAt(Math.exp(-clamp(dy,-160,160)*0.0018),sx,sy);}},{signal,passive:false});
 canvas.addEventListener('keydown',e=>{if(activeEditor)return;const ns=scene.nodes||[];if(e.key==='ArrowRight'||e.key==='ArrowLeft'){e.preventDefault();if(!ns.length)return;activeIdx=(activeIdx+(e.key==='ArrowRight'?1:-1)+ns.length)%ns.length;const n=ns[activeIdx];emitEv({kind:'select',node_id:n.id,x:Math.round(n.x),y:Math.round(n.y)});}else if(e.key==='Delete'||e.key==='Backspace'){if(scene.selected_edge_id){e.preventDefault();emitEv({kind:'delete_edge',edge_id:scene.selected_edge_id});}else if(scene.selected_id){e.preventDefault();emitEv({kind:'delete_node',node_id:scene.selected_id});}}else if(e.key==='0'){e.preventDefault();fitView();schedule();}},{signal});
 const observer=new ResizeObserver(()=>schedule());onDispose(()=>{closeEd(false);if(rafId)cancelAnimationFrame(rafId);observer.disconnect();});observer.observe(wrap);
 return {update(v){scene=v;activeIdx=Math.max(0,(scene.nodes||[]).findIndex(n=>n.id===scene.selected_id));if(!initializedCam&&(scene.nodes||[]).length){fitView();initializedCam=true;}if(scene.command_seq!==lastCmdSeq&&scene.command){lastCmdSeq=scene.command_seq;closeEd(true);if(scene.command==='fit_view')fitView();else if(scene.command==='zoom_in')zoomAt(1.25,width/2,height/2);else if(scene.command==='zoom_out')zoomAt(1/1.25,width/2,height/2);else if(scene.command==='reset')cam={tx:60,ty:60,scale:1};}setCur();draw();},dispose(){live=false;closeEd(false);if(rafId)cancelAnimationFrame(rafId);observer.disconnect();wrap.remove();}};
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

pub(crate) fn emit(
    has_canvas_points: bool,
    has_canvas_board: bool,
    has_force_graph: bool,
    has_tile_map: bool,
) -> String {
    let mut entries = Vec::new();
    if has_canvas_points {
        entries.push(CANVAS_POINTS_ENTRY);
    }
    if has_canvas_board {
        entries.push(CANVAS_BOARD_ENTRY);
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
            "canvas_board",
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
                                    "canvas_board",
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
                                    "canvas_board",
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
                                    "canvas_board",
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
