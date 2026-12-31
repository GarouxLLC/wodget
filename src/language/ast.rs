use serde::{Deserialize, Serialize};

/// A host contract a program declares it requires of its embedding host. It
/// states which host the document is mounted by and nothing about what the
/// document displays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HostContract {
    TrustedDocumentObservers,
}

impl HostContract {
    pub const fn name(self) -> &'static str {
        match self {
            Self::TrustedDocumentObservers => "trusted_document_observers",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        (name == Self::TrustedDocumentObservers.name()).then_some(Self::TrustedDocumentObservers)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalKind {
    File,
    UploadGrant,
}

impl LocalKind {
    pub fn spelling(self) -> &'static str {
        match self {
            Self::File => "local::file",
            Self::UploadGrant => "local::upload_grant",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Type {
    /// Source-only identity. No policy v3 or runtime value representation.
    #[serde(skip_deserializing)]
    Local(LocalKind),
    /// Source-only explicit application, eliminated before checked IR construction.
    Application(Box<TypeApplication>),
    /// Compiler-only abstract parameter used while checking a generic body.
    #[serde(skip_deserializing)]
    Abstract(Box<str>, Constraint),
    Asset(crate::assets::bundle::AssetKind),
    ElementRef(crate::values::references::Kind),
    /// Actor-local, view-only relationship; never a serializable value.
    Anchor,
    Text,
    Number,
    Bool,
    Record(String),
    List(Box<Type>),
    Option(Box<Type>),
    Patch(Box<Type>),
    Outcome(Box<Type>),
    Form(Box<Type>),
    Submission(Box<Type>),
    Issue(Box<Type>),
    Flags(Box<Type>),
    Snapshot(Box<Type>),
    QueryEntry(Box<Type>),
    Null,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Constraint {
    Value,
    Wire,
    Key,
    Ordered,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeApplication {
    pub name: String,
    pub arguments: Vec<Type>,
}
#[derive(Clone, Debug, Serialize)]
pub struct TypeParameter {
    pub name: String,
    pub constraint: Constraint,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Text(String),
    Number(f64),
    Bool(bool),
    List(Vec<Value>),
    Object(std::collections::BTreeMap<String, Value>),
    Null,
}
impl Value {
    pub fn ty(&self) -> Type {
        match self {
            Self::Text(_) => Type::Text,
            Self::Number(_) => Type::Number,
            Self::Bool(_) => Type::Bool,
            Self::List(v) => Type::List(Box::new(v.first().map_or(Type::Never, Value::ty))),
            Self::Object(_) => Type::Record(String::new()),
            Self::Null => Type::Null,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Program {
    pub span: Span,
    /// Root-owned `browser host contract NAME;` declaration, when written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_contract: Option<HostContract>,
    /// Where the host contract declaration was written, so that a rejection
    /// of it is reported there.
    #[serde(skip)]
    pub host_contract_span: Option<Span>,
    #[serde(skip)]
    pub(crate) local_type_span: Option<Span>,
    #[serde(skip)]
    pub(super) local_records: std::collections::BTreeMap<String, super::transfer::Kinds>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<Asset>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<Font>,
    #[serde(skip)]
    pub(crate) asset_snapshots: std::sync::Arc<crate::assets::source::Snapshots>,
    pub scalar_spans: std::collections::BTreeMap<String, Span>,
    pub sources: std::collections::BTreeMap<usize, super::source::SourceFile>,
    /// Linked nominal type identities accessible at each source file.
    /// Standalone programs have only their own declarations.
    #[serde(skip)]
    pub(crate) visible_types: std::collections::BTreeMap<usize, std::collections::BTreeSet<String>>,
    #[serde(skip)]
    pub(crate) native_profile: bool,
    #[serde(skip)]
    pub(crate) abstract_generics: bool,
    #[serde(skip)]
    pub(crate) schema_names: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
    pub(crate) generic_statistics: Vec<super::generics::Statistics>,
    #[serde(skip)]
    pub(crate) formatting: Option<std::sync::Arc<super::formatting::Prepared>>,
    #[serde(skip)]
    pub(crate) document: Option<super::document::DocumentPolicy>,
    pub behaviors: Vec<Behavior>,
    pub queries: Vec<QueryDefinition>,
    pub scalars: std::collections::BTreeMap<String, crate::values::Scalar>,
    pub functions: Vec<Function>,
    pub unions: Vec<Union>,
    pub title: String,
    pub layout: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layout_nodes: Vec<LayoutNode>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tokens: Vec<TokenBlock>,
    pub styles: Vec<Style>,
    pub data: Vec<DataCompartment>,
    pub capabilities: Vec<Capability>,
    pub actors: Vec<Actor>,
    pub records: Vec<Record>,
    pub operations: Vec<Operation>,
    pub components: Vec<Component>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Asset {
    pub span: Span,
    pub name: String,
    pub kind: crate::assets::bundle::AssetKind,
    pub path: String,
    pub licenses: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Font {
    pub span: Span,
    pub name: String,
    pub regular: String,
    pub weight: u16,
    pub style: String,
    pub display: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct Function {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub type_parameters: Vec<TypeParameter>,
    pub span: Span,
    pub name: String,
    pub parameters: Vec<Parameter>,
    pub result: Type,
    pub body: Expr,
}
#[derive(Clone, Debug, Serialize)]
pub struct Union {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub type_parameters: Vec<TypeParameter>,
    pub span: Span,
    pub variant_spans: Vec<Span>,
    pub name: String,
    pub variants: Vec<(String, Option<Type>)>,
}
#[derive(Clone, Debug, Serialize)]
pub struct MatchArm {
    pub span: Span,
    pub variant: String,
    pub binding: Option<String>,
    pub body: Expr,
}
#[derive(Clone, Debug, Serialize)]
pub struct Component {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub type_parameters: Vec<TypeParameter>,
    pub span: Span,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Reference>,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub exported_references: std::collections::BTreeSet<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub optional_events: std::collections::BTreeSet<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub defaults: std::collections::BTreeMap<String, Expr>,
    pub state: Vec<State>,
    pub actions: Vec<Action>,
    pub name: String,
    pub props: Vec<Parameter>,
    pub events: Vec<Parameter>,
    pub slots: Vec<Slot>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub styles: Vec<Style>,
    pub view: Vec<Node>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Record {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub type_parameters: Vec<TypeParameter>,
    pub span: Span,
    pub name: String,
    pub fields: Vec<Parameter>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Reference {
    pub name: String,
    pub kind: crate::values::references::Kind,
    pub key: Option<Type>,
    pub span: Span,
}
#[derive(Clone, Debug, Serialize)]
pub struct Parameter {
    pub span: Span,
    pub name: String,
    pub ty: Type,
}
#[derive(Clone, Debug, Serialize)]
pub struct Slot {
    pub span: Span,
    pub name: String,
    pub parameters: Vec<Parameter>,
    pub required: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OperationKind {
    View,
    Query,
    Mutation,
    Stream,
}
#[derive(Clone, Debug, Serialize)]
pub struct Operation {
    pub span: Span,
    pub name: String,
    pub kind: OperationKind,
    pub input: Type,
    pub output: Type,
    pub invalidates: Vec<Invalidation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<HostDeclaration>,
}
/// App-owned configuration for a closed built-in service, never provider code.
#[derive(Clone, Debug, Serialize)]
pub struct HostDeclaration {
    pub span: Span,
    pub adapter: SourceHostAdapter,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configuration: Option<Value>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceHostAdapter {
    ScrollTo,
    Focus,
    RelativeClock,
    Shortcut,
    Visibility,
    ExternalOpen,
    HistoryWatch,
    HistoryPush,
    HistoryReplace,
    NavigationGuard,
    PreferenceRead,
    PreferenceWrite,
    TimerOnce,
    TimerCountdown,
}
impl SourceHostAdapter {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "scroll_to" => Self::ScrollTo,
            "focus" => Self::Focus,
            "relative_clock" => Self::RelativeClock,
            "shortcut" => Self::Shortcut,
            "visibility" => Self::Visibility,
            "external_open" => Self::ExternalOpen,
            "history_watch" => Self::HistoryWatch,
            "history_push" => Self::HistoryPush,
            "history_replace" => Self::HistoryReplace,
            "navigation_guard" => Self::NavigationGuard,
            "preference_read" => Self::PreferenceRead,
            "preference_write" => Self::PreferenceWrite,
            "timer_once" => Self::TimerOnce,
            "timer_countdown" => Self::TimerCountdown,
            _ => return None,
        })
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::ScrollTo => "scroll_to",
            Self::Focus => "focus",
            Self::RelativeClock => "relative_clock",
            Self::Shortcut => "shortcut",
            Self::Visibility => "visibility",
            Self::ExternalOpen => "external_open",
            Self::HistoryWatch => "history_watch",
            Self::HistoryPush => "history_push",
            Self::HistoryReplace => "history_replace",
            Self::NavigationGuard => "navigation_guard",
            Self::PreferenceRead => "preference_read",
            Self::PreferenceWrite => "preference_write",
            Self::TimerOnce => "timer_once",
            Self::TimerCountdown => "timer_countdown",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invalidation {
    pub queries: Vec<String>,
    #[serde(default)]
    pub when: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Resource {
    pub span: Span,
    pub query: Option<String>,
    pub options: QueryOptions,
    pub name: String,
    pub ty: Type,
    pub operation: String,
    pub argument: Expr,
    pub when: Option<Expr>,
    pub watch: Option<Expr>,
    pub ready: Option<String>,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct QueryOptions {
    pub binding: Option<String>,
    pub cache: Option<CacheOptions>,
    pub cursor: Option<CursorOptions>,
    pub family: Option<FamilyOptions>,
}
#[derive(Clone, Debug, Serialize)]
pub struct CacheOptions {
    pub entries: usize,
    pub max_bytes: usize,
    pub stale_ms: usize,
}
#[derive(Clone, Debug, Serialize)]
pub struct CursorOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub input: String,
    pub items: String,
    pub key: String,
    pub next: String,
    pub more: String,
    pub max_pages: usize,
    pub max_items: usize,
    pub max_bytes: usize,
}
#[derive(Clone, Debug, Serialize)]
pub struct FamilyOptions {
    pub key: String,
    pub max_instances: usize,
}
#[derive(Clone, Debug, Serialize)]
pub struct QueryDefinition {
    pub name: String,
    pub input: Type,
    pub output: Type,
    pub hole: String,
    pub span: Span,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DesignToken {
    pub span: Span,
    pub name: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<RgbColor>,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct TokenBlock {
    pub span: Span,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub light: Vec<DesignToken>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dark: Vec<DesignToken>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StyleScope {
    /// Scoped to elements bearing `data-w-s="<token>"`.
    Token(String),
    /// Per-actor visual containment rule (`contain: layout style paint;`).
    Containment {
        slots: Vec<String>,
        compartment: Option<String>,
    },
    /// Scoped to an `isolated_style` actor's layout slots or compartment root.
    ActorIsolated {
        slots: Vec<String>,
        compartment: Option<String>,
        token: Option<String>,
    },
}
#[derive(Clone, Debug, Serialize)]
pub struct Style {
    pub span: Span,
    pub selector_span: Span,
    pub property_spans: Vec<Span>,
    pub media_spans: Vec<Span>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub container_spans: Vec<Span>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub container: Vec<String>,
    /// A keyframe step belongs to this closed, author-defined animation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyframes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameter: Option<StyleParameter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<StyleScope>,
    #[serde(skip)]
    pub scope_token_requested: bool,
    pub selector: String,
    pub properties: Vec<(String, String)>,
}
#[derive(Clone, Debug, Serialize)]
pub struct StyleParameter {
    pub name: String,
    pub unit: String,
    pub min: f64,
    pub max: f64,
    pub initial: f64,
}
#[derive(Clone, Debug, Serialize)]
pub struct Field {
    pub span: Span,
    pub name: String,
    pub ty: Type,
    pub initial: Value,
}
#[derive(Clone, Debug, Serialize)]
pub struct DataCompartment {
    pub span: Span,
    pub name: String,
    pub fields: Vec<Field>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Capability {
    pub span: Span,
    pub name: String,
    pub store: String,
    pub field: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct State {
    pub field: Field,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum LayoutNode {
    Element {
        tag: String,
        attributes: Vec<(String, String)>,
        children: Vec<LayoutNode>,
        span: Span,
    },
    Text {
        value: String,
        span: Span,
    },
    ActorSlot {
        name: String,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        overlay: bool,
        span: Span,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct SurfaceView {
    pub span: Span,
    pub slot: String,
    pub view: Vec<Node>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Actor {
    pub span: Span,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Reference>,
    pub behavior_scopes: Vec<BehaviorScope>,
    pub behavior_uses: Vec<BehaviorUse>,
    pub interactions: Vec<Interaction>,
    pub name: String,
    pub reads: Vec<String>,
    pub uses: Vec<String>,
    pub state: Vec<State>,
    pub derived: Vec<Derived>,
    pub actions: Vec<Action>,
    pub resources: Vec<Resource>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub styles: Vec<Style>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub isolated_style: bool,
    pub view: Vec<Node>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub headless: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<SurfaceView>,
}
impl Actor {
    pub fn all_views(&self) -> impl Iterator<Item = &[Node]> {
        std::iter::once(self.view.as_slice())
            .filter(|v| !v.is_empty())
            .chain(self.surfaces.iter().map(|s| s.view.as_slice()))
    }
    pub fn has_any_view(&self) -> bool {
        !self.view.is_empty() || !self.surfaces.is_empty()
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Behavior {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub type_parameters: Vec<TypeParameter>,
    pub name: String,
    pub parameters: Vec<Parameter>,
    pub requires: Vec<Operation>,
    pub outputs: Vec<String>,
    pub actions: Vec<String>,
    pub body: Actor,
    pub span: Span,
}
#[derive(Clone, Debug, Serialize)]
pub struct BehaviorUse {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub type_arguments: Vec<Type>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<super::source::Origin>,
    pub view_owned: bool,
    pub name: String,
    pub definition: String,
    pub arguments: Vec<Expr>,
    pub bindings: Vec<(String, String)>,
    pub outputs: Vec<(String, String)>,
    pub actions: Vec<(String, String)>,
    pub span: Span,
}
#[derive(Clone, Debug, Serialize)]
pub struct BehaviorScope {
    pub name: String,
    pub states: Vec<String>,
    pub actions: Vec<String>,
    pub resources: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Interaction {
    pub span: Span,
    pub name: String,
    pub source: Type,
    pub target: Type,
    pub placement: String,
    pub keyboard: String,
    pub preview: String,
    pub accept: Option<(String, String, Expr)>,
    pub action: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct Action {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<super::source::Origin>,
    pub span: Span,
    pub concurrency: Concurrency,
    pub lifetime: Lifetime,
    pub name: String,
    pub parameters: Vec<Parameter>,
    pub body: Vec<Statement>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Concurrency {
    #[default]
    Drop,
    Latest,
    Queue,
    Parallel,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Lifetime {
    #[default]
    Scope,
    Actor,
}
#[derive(Clone, Debug, Serialize)]
pub enum Statement {
    Emit {
        span: Span,
        event: String,
        argument: Expr,
    },
    // Compiler-created output binding; never parsed from author source.
    Deliver {
        span: Span,
        target: Option<String>,
        ty: Type,
        argument: Expr,
        arguments: Vec<Expr>,
    },
    For {
        span: Span,
        binding: String,
        items: Expr,
        limit: usize,
        body: Vec<Statement>,
    },
    ResourceCommand {
        span: Span,
        command: String,
        name: String,
        key: Option<Expr>,
    },
    Invalidate {
        span: Span,
        query: String,
        input: String,
        result: String,
        predicate: Expr,
    },
    InvokeUpdate {
        span: Span,
        capability: String,
        binding: String,
        value: Expr,
    },
    Update {
        span: Span,
        path: Vec<String>,
        binding: String,
        value: Expr,
    },
    Set {
        span: Span,
        path: Vec<String>,
        value: Expr,
    },
    Invoke {
        span: Span,
        capability: String,
        argument: Expr,
    },
    Await {
        span: Span,
        settled: bool,
        name: Option<String>,
        capability: String,
        argument: Expr,
    },
    Refresh(String, Span),
    Cancel(String, Span),
    CancelAction(String, Span),
    Match {
        span: Span,
        value: Expr,
        arms: Vec<StatementArm>,
    },
    If {
        span: Span,
        condition: Expr,
        yes: Vec<Statement>,
        no: Vec<Statement>,
    },
}
impl Statement {
    pub fn span(&self) -> Span {
        match self {
            Self::Emit { span, .. }
            | Self::Deliver { span, .. }
            | Self::For { span, .. }
            | Self::ResourceCommand { span, .. }
            | Self::Invalidate { span, .. }
            | Self::InvokeUpdate { span, .. }
            | Self::Update { span, .. }
            | Self::Set { span, .. }
            | Self::Invoke { span, .. }
            | Self::Await { span, .. }
            | Self::Match { span, .. }
            | Self::If { span, .. }
            | Self::Refresh(_, span)
            | Self::Cancel(_, span)
            | Self::CancelAction(_, span) => *span,
        }
    }
    pub fn span_mut(&mut self) -> &mut Span {
        match self {
            Self::Emit { span, .. }
            | Self::Deliver { span, .. }
            | Self::For { span, .. }
            | Self::ResourceCommand { span, .. }
            | Self::Invalidate { span, .. }
            | Self::InvokeUpdate { span, .. }
            | Self::Update { span, .. }
            | Self::Set { span, .. }
            | Self::Invoke { span, .. }
            | Self::Await { span, .. }
            | Self::Match { span, .. }
            | Self::If { span, .. }
            | Self::Refresh(_, span)
            | Self::Cancel(_, span)
            | Self::CancelAction(_, span) => span,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Derived {
    pub span: Span,
    pub name: String,
    pub ty: Type,
    pub value: Expr,
}
#[derive(Clone, Debug, Serialize)]
pub struct StatementArm {
    pub span: Span,
    pub variant: String,
    pub binding: Option<String>,
    pub body: Vec<Statement>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Span {
    pub line: usize,
    pub column: usize,
    /// Index in the compilation's source catalog; absent for compiler helpers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<super::source::ByteRange>,
    pub generated: bool,
}
impl Default for Span {
    fn default() -> Self {
        Self {
            line: 0,
            column: 0,
            file: None,
            range: None,
            generated: true,
        }
    }
}
impl Span {
    pub fn parsed(line: usize, column: usize, start: usize, end: usize) -> Self {
        Self {
            line,
            column,
            file: Some(0),
            range: Some(super::source::ByteRange { start, end }),
            generated: false,
        }
    }
    pub fn through(mut self, end: usize) -> Self {
        if let Some(range) = &mut self.range {
            range.end = end;
        }
        self
    }
    /// Deterministic hygienic-name seed independent of display coordinates.
    pub(crate) fn symbol_key(self) -> String {
        format!(
            "f{}b{}",
            self.file.unwrap_or(0),
            self.range.map_or(0, |r| r.start)
        )
    }
    pub fn is_unknown(&self) -> bool {
        self.range.is_none()
    }
}
#[derive(Clone, Copy, Debug, Serialize)]
pub enum BinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    And,
    Or,
}
#[derive(Clone, Copy, Debug, Serialize)]
pub enum UnaryOp {
    Not,
    Negate,
}
#[derive(Clone, Debug, Serialize)]
pub struct Expr {
    /// Type arguments on a function call or record/union constructor only.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub type_arguments: Vec<Type>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<super::source::Origin>,
    pub kind: ExprKind,
    pub span: Span,
}
#[derive(Clone, Debug, Serialize)]
pub enum ExprKind {
    Index(Box<Expr>, Box<Expr>),
    PairTransform {
        name: Box<String>,
        items: Box<Expr>,
        other: Option<Box<Expr>>,
        first: String,
        second: String,
        body: Box<Expr>,
    },
    Fold {
        items: Box<Expr>,
        initial: Box<Expr>,
        accumulator: String,
        binding: String,
        body: Box<Expr>,
    },
    Transform {
        name: String,
        /// Source binder for a local, or the written replacement keys for a copy.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        syntax_spans: Vec<Span>,
        items: Box<Expr>,
        binding: String,
        body: Box<Expr>,
    },
    Variant {
        union: String,
        variant: String,
        value: Option<Box<Expr>>,
    },
    AssociatedCall {
        target: String,
        method: String,
        arguments: Vec<Expr>,
    },
    Match {
        value: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Literal(Value),
    Name(String),
    Data(String, String),
    Binary(BinaryOp, Box<Expr>, Box<Expr>),
    Unary(UnaryOp, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    Length(Box<Expr>),
    Record(String, Vec<(String, Expr)>),
    Patch(String, Vec<(String, Expr)>),
    List(Vec<Expr>),
    Field(Box<Expr>, String),
    Call(String, Vec<Expr>),
}

/// Static HTML-shaped tree. Attribute admission and typed bindings are checked
/// before emission; text expressions never become markup.
#[derive(Clone, Debug, Serialize)]
pub enum Node {
    /// Compiler-created lexical outlet. Never parsed from source syntax.
    Outlet {
        span: Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        isolated: bool,
        bindings: Vec<(Parameter, Expr)>,
        children: Vec<Node>,
    },
    If {
        span: Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        condition: Expr,
        yes: Vec<Node>,
        no: Vec<Node>,
    },
    Each {
        span: Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        items: Expr,
        name: String,
        key: Expr,
        children: Vec<Node>,
    },
    Element {
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        span: Span,
        tag: String,
        attributes: Vec<Attribute>,
        children: Vec<Node>,
    },
    Text {
        value: Expr,
    },
}
impl Node {
    pub fn span(&self) -> Span {
        match self {
            Self::Text { value } => value.span,
            Self::Outlet { span, .. }
            | Self::If { span, .. }
            | Self::Each { span, .. }
            | Self::Element { span, .. } => *span,
        }
    }
    pub fn span_mut(&mut self) -> &mut Span {
        match self {
            Self::Text { value } => &mut value.span,
            Self::Outlet { span, .. }
            | Self::If { span, .. }
            | Self::Each { span, .. }
            | Self::Element { span, .. } => span,
        }
    }
    pub fn origins(&self) -> &[super::source::Origin] {
        match self {
            Self::Text { value } => &value.origins,
            Self::Outlet { origins, .. }
            | Self::If { origins, .. }
            | Self::Each { origins, .. }
            | Self::Element { origins, .. } => origins,
        }
    }
    pub fn origins_mut(&mut self) -> &mut Vec<super::source::Origin> {
        match self {
            Self::Text { value } => &mut value.origins,
            Self::Outlet { origins, .. }
            | Self::If { origins, .. }
            | Self::Each { origins, .. }
            | Self::Element { origins, .. } => origins,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub enum Attribute {
    Types {
        span: Span,
        arguments: Vec<Type>,
    },
    Static {
        span: Span,
        name: String,
        value: String,
    },
    Bind {
        span: Span,
        property: String,
        state: String,
    },
    Event {
        span: Span,
        event: String,
        action: String,
        arguments: Vec<Expr>,
    },
    Dynamic {
        span: Span,
        name: String,
        value: Expr,
    },
}
impl Attribute {
    pub fn span(&self) -> Span {
        match self {
            Self::Types { span, .. }
            | Self::Static { span, .. }
            | Self::Bind { span, .. }
            | Self::Event { span, .. }
            | Self::Dynamic { span, .. } => *span,
        }
    }
    pub fn span_mut(&mut self) -> &mut Span {
        match self {
            Self::Types { span, .. }
            | Self::Static { span, .. }
            | Self::Bind { span, .. }
            | Self::Event { span, .. }
            | Self::Dynamic { span, .. } => span,
        }
    }
    pub fn name(&self) -> String {
        match self {
            Self::Types { .. } => "types".into(),
            Self::Static { name, .. } => name.clone(),
            Self::Bind { property, .. } => format!("bind:{property}"),
            Self::Event { event, .. } => format!("on:{event}"),
            Self::Dynamic { name, .. } => name.clone(),
        }
    }
}
