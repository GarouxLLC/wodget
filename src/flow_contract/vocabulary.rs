//! Closed vocabularies frozen by IFC-FLOW1. These are names and tables only;
//! nothing here analyses a program. See `docs/flow-contract-v1.md`.
use crate::language::ast;
use crate::providers::host::HostAdapter;
use crate::providers::neutral::contract::EffectFamily;

macro_rules! names {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name { $($variant),+ }
        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub const fn name(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
            pub fn parse(value: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|item| item.name() == value)
            }
        }
    };
}
pub(crate) use names;

names! {
    /// Compiler-owned outward host effects a `host_effect` endpoint may select.
    HostEffect {
        ExternalOpen => "external_open",
        RoutePublish => "route_publish",
        ClipboardWrite => "clipboard_write",
        PreferenceStore => "preference_store",
        AssetRequest => "asset_request",
    }
}

/// Contract position of one host adapter. Every adapter has exactly one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterEffect {
    /// Deliveries into the adapter are deliveries into this selectable effect.
    Selectable(HostEffect),
    /// The adapter has an outward effect the contract does not select; the
    /// text names the independent check recorded in the disposition document.
    OutsideContract(&'static str),
    /// Inbound observation or in-page presentation; no outward delivery.
    NoOutwardEffect,
}

/// Exhaustive by construction: adding a host adapter does not compile until
/// its contract position is recorded here.
pub const fn host_adapter_effect(adapter: HostAdapter) -> AdapterEffect {
    use AdapterEffect::{NoOutwardEffect, OutsideContract, Selectable};
    match adapter {
        HostAdapter::ExternalOpen => Selectable(HostEffect::ExternalOpen),
        HostAdapter::HistoryPush | HostAdapter::HistoryReplace => {
            Selectable(HostEffect::RoutePublish)
        }
        HostAdapter::ClipboardWrite => Selectable(HostEffect::ClipboardWrite),
        HostAdapter::PreferenceWrite => Selectable(HostEffect::PreferenceStore),
        HostAdapter::PrintPage => OutsideContract(
            "rendered document only: user activation, empty argument schema, shared-document profile denial",
        ),
        HostAdapter::SessionEnd => {
            OutsideContract("no application value leaves: empty argument schema, actor grant")
        }
        // The adapter has no outward effect of its own to select. Its veto
        // over the page's navigations is followed by the lowering.
        HostAdapter::NavigationGuard => OutsideContract(
            "browser-owned prompt without application text: argument schema, actor grant",
        ),
        HostAdapter::DocumentEditor
        | HostAdapter::EditorCommand
        | HostAdapter::EditorState
        | HostAdapter::DocumentReader
        | HostAdapter::DocumentReaderV2
        | HostAdapter::DocumentParse
        | HostAdapter::DocumentExport
        | HostAdapter::Focus
        | HostAdapter::ScrollTo
        | HostAdapter::Shortcut
        | HostAdapter::Visibility
        | HostAdapter::SessionInfo
        | HostAdapter::RelativeClock
        | HostAdapter::PreferenceRead
        | HostAdapter::TimerOnce
        | HostAdapter::TimerCountdown
        | HostAdapter::HistoryWatch
        | HostAdapter::CanvasPoints
        | HostAdapter::CanvasBoard
        | HostAdapter::ForceGraph
        | HostAdapter::TileMap => NoOutwardEffect,
    }
}

names! {
    /// Operation kinds a capability endpoint can resolve to.
    OperationKind {
        Query => "query",
        Mutation => "mutation",
        Stream => "stream",
        View => "view",
        StoreWrite => "store_write",
    }
}

/// The frozen kind of a source operation. Exhaustive by construction: a new
/// source operation kind does not compile until its contract kind is
/// recorded here. `store_write` is a `capability NAME writes ...`
/// declaration, which is not an `ast::Operation`.
pub const fn operation_kind(kind: ast::OperationKind) -> OperationKind {
    match kind {
        ast::OperationKind::View => OperationKind::View,
        ast::OperationKind::Query => OperationKind::Query,
        ast::OperationKind::Mutation => OperationKind::Mutation,
        ast::OperationKind::Stream => OperationKind::Stream,
    }
}

names! {
    /// Actor-facing lifecycle ports of a capability.
    LifecyclePort {
        Request => "request",
        Result => "result",
        Item => "item",
        Error => "error",
        Terminal => "terminal",
        Cleanup => "cleanup",
    }
}

/// What a contract may do with one lifecycle port of one operation kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortRole {
    /// Selectable with `capability_argument`.
    Sink,
    /// Selectable with `capability_result`; `fields` says whether an
    /// application schema exists for field paths.
    Source { fields: bool },
    /// The port exists and carries no application value.
    NotSelectable,
    /// The operation kind has no such port.
    Absent,
}

pub const fn port_role(kind: OperationKind, port: LifecyclePort) -> PortRole {
    use LifecyclePort as P;
    use OperationKind as K;
    match (kind, port) {
        (_, P::Request) => PortRole::Sink,
        (K::Query | K::Mutation, P::Result) | (K::Stream, P::Item) => {
            PortRole::Source { fields: true }
        }
        (K::Query | K::Mutation | K::Stream, P::Error) | (K::Stream, P::Terminal) => {
            PortRole::Source { fields: false }
        }
        (K::Query | K::Mutation | K::Stream, P::Cleanup) => PortRole::NotSelectable,
        _ => PortRole::Absent,
    }
}

/// Built-in provider effect port IDs. Not selectable in contract v1.
pub const EFFECT_PORT_IDS: &[&str] = &["pn.identity", "pn.completion", "pn.clock", "pn.session"];
/// Provider effect families. Not selectable in contract v1.
pub const EFFECT_FAMILIES: &[&str] = &["transport", "clock", "identity", "session", "completion"];

/// The frozen name of a provider effect family. Exhaustive by construction:
/// a new family does not compile until it is named here, and the freeze test
/// requires every name to be in `EFFECT_FAMILIES`.
pub const fn effect_family_name(family: EffectFamily) -> &'static str {
    match family {
        EffectFamily::Transport => "transport",
        EffectFamily::Clock => "clock",
        EffectFamily::Identity => "identity",
        EffectFamily::Session => "session",
        EffectFamily::Completion => "completion",
    }
}

/// Whether a character may appear in a node label. Rejected: every control
/// character (Unicode category Cc), the line and paragraph separators, the
/// bidirectional formatting characters (the deprecated U+206A to U+206F
/// included), three invisible characters, the interlinear annotation
/// characters and the tag characters, which can carry text no viewer shows.
/// U+200C and U+200D stay admitted because some scripts need them to spell a
/// word. This is a fixed list, not a claim that an admitted label cannot
/// mislead.
pub fn label_character_admitted(character: char) -> bool {
    !(character.is_control()
        || matches!(
            character,
            '\u{061C}'
                | '\u{200B}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'
                | '\u{2066}'..='\u{2069}'
                | '\u{206A}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E007F}'
        ))
}

/// True for a name the contract recognises, without bindings, as a provider
/// effect port: a built-in ID, any other `pn.`-prefixed name, or a family.
pub fn names_effect_port(value: &str) -> bool {
    value.starts_with("pn.") || EFFECT_FAMILIES.contains(&value)
}

names! {
    /// Stable diagnostic codes. The first three come from the structural
    /// parser, the next four from the analysis (`analysis.rs`) and
    /// `INPUT_SITE` from `sites.rs`. `LABEL_REMOVED` is a frozen name no code
    /// produces before IFC-FLOW4.
    Code {
        Invalid => "FLOW_CONTRACT_INVALID",
        Version => "FLOW_CONTRACT_VERSION",
        EffectPort => "FLOW_CONTRACT_EFFECT_PORT",
        Unresolved => "FLOW_CONTRACT_UNRESOLVED",
        Violation => "FLOW_CONTRACT_VIOLATION",
        Unsupported => "FLOW_CONTRACT_UNSUPPORTED",
        Incomplete => "FLOW_CONTRACT_INCOMPLETE",
        Required => "FLOW_CONTRACT_REQUIRED",
        InputSite => "INPUT_SITE",
        LabelRemoved => "LABEL_REMOVED",
    }
}

names! {
    /// Closed reasons for `FLOW_CONTRACT_INVALID`.
    InvalidReason {
        NotJson => "not_json",
        DuplicateKey => "duplicate_key",
        Null => "null",
        Shape => "shape",
        UnknownField => "unknown_field",
        MissingField => "missing_field",
        Budget => "budget",
        Identifier => "identifier",
        UnknownKind => "unknown_kind",
        EdgeLabel => "edge_label",
        LabelText => "label_text",
        DuplicateId => "duplicate_id",
        UnknownNode => "unknown_node",
        Direction => "direction",
        FieldPath => "field_path",
        PortNotSelectable => "port_not_selectable",
        UnknownPort => "unknown_port",
        UnknownEffect => "unknown_effect",
    }
}

names! {
    /// Closed reasons for `FLOW_CONTRACT_UNRESOLVED` (produced from IFC-FLOW2).
    UnresolvedReason {
        UnknownInput => "unknown_input",
        UnknownCapability => "unknown_capability",
        PortNotOnOperationKind => "port_not_on_operation_kind",
        UnknownField => "unknown_field",
        NotAList => "not_a_list",
        UnknownVariant => "unknown_variant",
        PathNotTraversable => "path_not_traversable",
    }
}

names! {
    /// Contract status carried in compilation evidence.
    ContractStatus { NotRequested => "not_requested", Checked => "checked" }
}

names! {
    /// Per-rule status in the resolved contract record.
    RuleStatus {
        Passed => "passed",
        Violated => "violated",
        Unsupported => "unsupported",
        Unresolved => "unresolved",
    }
}

names! {
    /// Whether a violation witness is a value or a control dependency.
    DependencyKind { Value => "value", Control => "control" }
}
