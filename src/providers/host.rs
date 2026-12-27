//! Closed built-in host adapter names. This is not a public custom-provider API.

/// Translate inert IFC literals into the existing host admission input. Integral
/// grammar numbers retain integral JSON form for bounded adapter settings.
pub(crate) fn source_binding(
    declaration: &crate::ast::HostDeclaration,
) -> Result<super::Binding, crate::Diagnostic> {
    fn literal(value: &crate::ast::Value) -> Result<serde_json::Value, ()> {
        use crate::ast::Value;
        Ok(match value {
            Value::Text(value) => serde_json::Value::String(value.clone()),
            Value::Number(value) => {
                serde_json::Value::Number(value.to_string().parse().map_err(|_| ())?)
            }
            Value::Bool(value) => serde_json::Value::Bool(*value),
            Value::Null => serde_json::Value::Null,
            Value::List(values) => {
                serde_json::Value::Array(values.iter().map(literal).collect::<Result<_, _>>()?)
            }
            Value::Object(values) => serde_json::Value::Object(
                values
                    .iter()
                    .map(|(key, value)| Ok((key.clone(), literal(value)?)))
                    .collect::<Result<_, ()>>()?,
            ),
            _ => return Err(()),
        })
    }
    let configuration = declaration
        .configuration
        .as_ref()
        .map(literal)
        .transpose()
        .map_err(|()| {
            crate::Diagnostic::new(
                "HOST_DECLARATION",
                "host configuration must contain only inert finite literals",
                1,
                1,
            )
            .at_span(declaration.span)
        })?;
    Ok(super::Binding {
        configuration,
        adapter: Some(declaration.adapter.name().into()),
        path: String::new(),
        transport: super::Transport::Host,
    })
}
macro_rules! adapters {
    ($($variant:ident => $name:literal, [$($boundary:literal),+];)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum HostAdapter { $($variant),+ }
        impl HostAdapter {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub fn parse(name: &str) -> Option<Self> {
                match name { $($name => Some(Self::$variant),)+ _ => None }
            }
            pub const fn name(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }
            pub const fn boundaries(self) -> &'static [&'static str] {
                match self { $(Self::$variant => &[$($boundary),+]),+ }
            }
        }
    }
}
adapters! {
    DocumentEditor => "document_editor", ["B21","B23"];
    EditorCommand => "editor_command", ["B21","B23"];
    EditorState => "editor_state", ["B21","B23"];
    DocumentReader => "document_reader", ["B22"];
    DocumentReaderV2 => "document_reader_v2", ["B22"];
    DocumentParse => "document_parse", ["B23"];
    DocumentExport => "document_export", ["B23"];
    ClipboardWrite => "clipboard_write", ["B24"];
    PrintPage => "print_page", ["B24"];
    Focus => "focus", ["B15"];
    ScrollTo => "scroll_to", ["B16"];
    Shortcut => "shortcut", ["B20"];
    Visibility => "visibility", ["B20"];
    SessionInfo => "session_info", ["B09","B10"];
    SessionEnd => "session_end", ["B09","B10"];
    RelativeClock => "relative_clock", ["B27","B29"];
    NavigationGuard => "navigation_guard", ["B25","B26"];
    ExternalOpen => "external_open", ["B25","B26"];
    PreferenceRead => "preference_read", ["B08"];
    PreferenceWrite => "preference_write", ["B08"];
    TimerOnce => "timer_once", ["B27"];
    TimerCountdown => "timer_countdown", ["B27"];
    HistoryWatch => "history_watch", ["B25","B26"];
    HistoryPush => "history_push", ["B25","B26"];
    HistoryReplace => "history_replace", ["B25","B26"];
    CanvasPoints => "canvas_points", ["B19"];
    CanvasBoard => "canvas_board", ["B19"];
    ForceGraph => "force_graph", ["B19"];
    TileMap => "tile_map", ["B19"];
}

/// Internal semantic targets; neither DOM nodes nor geometry are provider values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorTarget {
    DocumentRange,
    TextKey,
    EditorSelection,
}
impl AnchorTarget {
    pub const fn builtin(self) -> &'static str {
        match self {
            Self::DocumentRange => "range_anchor",
            Self::TextKey => "key_anchor",
            Self::EditorSelection => "selection_anchor",
        }
    }
    /// Nominal source record names remain author-owned; these shapes are exact.
    pub const fn payload_contract(self) -> &'static str {
        match self {
            Self::DocumentRange => {
                "{revision:text,start:{node:text,offset:number},end:{node:text,offset:number}}"
            }
            Self::TextKey => "text",
            Self::EditorSelection => "retained editor selection (no source payload)",
        }
    }
}
impl HostAdapter {
    pub fn anchor_targets(self) -> &'static [AnchorTarget] {
        match self {
            Self::DocumentReaderV2 => &[AnchorTarget::DocumentRange, AnchorTarget::TextKey],
            Self::DocumentEditor => &[AnchorTarget::EditorSelection],
            _ => &[],
        }
    }
    pub fn anchor_reference(self) -> Option<crate::values::references::Kind> {
        use crate::values::references::Kind;
        match self {
            Self::DocumentReaderV2 => Some(Kind::Reader),
            Self::DocumentEditor => Some(Kind::Editor),
            _ => None,
        }
    }
}
