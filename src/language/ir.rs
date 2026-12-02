//! Typed, resolved expression and template IR produced only during admission.
//! Dependency metadata is compile-time information, never attached to runtime values.
use crate::ast;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Programs without default matches retain the two FLOW4 versions (row S6):
/// [`SCHEMA_VERSION`] for a program without provider-neutral resolutions and
/// [`PN_SCHEMA_VERSION`] for one with them. Defaults select 40/41 instead.
/// Label-era compilers wrote versions 22 to 37, every one with an
/// expression `label`: 22 to 34 were feature tiers, and 35, 36 and 37 the
/// editor, provider-neutral and private-presentation versions. None of them
/// is written again, so a version says whether a label-era compiler wrote a
/// file. A host contract declaration selects no version.
pub const SCHEMA_VERSION: u32 = 38;
pub const PN_SCHEMA_VERSION: u32 = 39;
/// Default-pattern matches require aware consumers; legacy programs retain
/// their existing schema versions and named-arm serialization.
pub const MATCH_SCHEMA_VERSION: u32 = 40;
pub const PN_MATCH_SCHEMA_VERSION: u32 = 41;
pub const FOLD_SCHEMA_VERSION: u32 = 42;
pub const PN_FOLD_SCHEMA_VERSION: u32 = 43;
pub const COLLECTION_SCHEMA_VERSION: u32 = 44;
pub const PN_COLLECTION_SCHEMA_VERSION: u32 = 45;
pub const INTERACTION_SCHEMA_VERSION: u32 = 46;
pub const PN_INTERACTION_SCHEMA_VERSION: u32 = 47;
/// Cumulative motion/refusal syntax tier; feature IDs negotiate each independently.
pub const UI_EXTENSION_SCHEMA_VERSION: u32 = 48;
pub const PN_UI_EXTENSION_SCHEMA_VERSION: u32 = 49;
pub const ANCHOR_SCHEMA_VERSION: u32 = 50;
pub const PN_ANCHOR_SCHEMA_VERSION: u32 = 51;
pub const LIMITS_SCHEMA_VERSION: u32 = 52;
pub const PN_LIMITS_SCHEMA_VERSION: u32 = 53;
/// Programs emitting local `ExprKind::Let` parameter bindings.
pub const LET_SCHEMA_VERSION: u32 = 54;
pub const PN_LET_SCHEMA_VERSION: u32 = 55;
/// Programs emitting shared `ir.functions` definitions and `ExprKind::UserCall`.
pub const FUNCTION_SCHEMA_VERSION: u32 = 56;
pub const PN_FUNCTION_SCHEMA_VERSION: u32 = 57;

#[derive(Clone, Debug, Serialize)]
pub struct Program {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub runtime_limits: BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub provider_bindings: BTreeMap<String, crate::providers::neutral::admission::Resolution>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<Function>,
    pub span: ast::Span,
    pub sources: BTreeMap<usize, super::source::SourceFile>,
    pub scalars: BTreeMap<String, crate::values::Scalar>,
    pub schema_version: u32,
    #[serde(skip)]
    pub base_schema_version: u32,
    pub components: Vec<Component>,
    pub actors: Vec<Actor>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Function {
    pub span: ast::Span,
    pub name: String,
    pub parameters: Vec<ast::Parameter>,
    pub result: ast::Type,
    pub body: Expr,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DefinitionId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct UseId(pub usize);
#[derive(Clone, Debug, Serialize)]
pub struct Component {
    pub span: ast::Span,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<ast::Reference>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub exported_references: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub optional_outputs: BTreeSet<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scoped_slots: Vec<ast::Slot>,
    pub state: Vec<ast::State>,
    pub actions: Vec<Action>,
    pub id: DefinitionId,
    pub name: String,
    pub props: Vec<ast::Parameter>,
    pub outputs: Vec<ast::Parameter>,
    pub slots: Vec<String>,
    pub view: Vec<Node>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Actor {
    pub span: ast::Span,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<ast::Reference>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub scope_references: BTreeMap<usize, BTreeMap<usize, ast::Reference>>,
    pub behavior_scopes: Vec<ast::BehaviorScope>,
    pub interactions: Vec<Interaction>,
    pub scope_fields: BTreeMap<usize, Vec<ast::State>>,
    pub name: String,
    pub reads: Vec<String>,
    pub uses: Vec<String>,
    pub state: Vec<ast::State>,
    pub derived: Vec<Derived>,
    pub actions: Vec<Action>,
    pub resources: Vec<Resource>,
    pub view: Vec<Node>,
    pub reactivity: crate::analysis::dependencies::Reactivity,
}
#[derive(Clone, Debug, Serialize)]
pub struct Interaction {
    pub span: ast::Span,
    pub name: String,
    pub source: ast::Type,
    pub target: ast::Type,
    pub placement: String,
    pub keyboard: String,
    pub preview: String,
    pub action: String,
    pub accept: Expr,
    pub arguments: Vec<Expr>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Derived {
    pub span: ast::Span,
    pub name: String,
    pub value: Expr,
}
#[derive(Clone, Debug, Serialize)]
pub struct Action {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<super::source::Origin>,
    pub span: ast::Span,
    pub scope: Option<UseId>,
    pub concurrency: ast::Concurrency,
    pub lifetime: ast::Lifetime,
    pub name: String,
    pub parameters: Vec<ast::Parameter>,
    pub body: Vec<Statement>,
    pub dependencies: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct MatchArm<T> {
    pub span: ast::Span,
    pub variant: MatchPattern,
    pub binding: Option<String>,
    pub body: T,
}
/// Named patterns retain their existing wire spelling; `_` is reserved for the
/// default. Rust consumers must handle the distinction explicitly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchPattern {
    Named(String),
    Default,
}
impl MatchPattern {
    pub(crate) fn from_source(name: &str) -> Self {
        if name == "_" {
            Self::Default
        } else {
            Self::Named(name.into())
        }
    }
}
impl From<&str> for MatchPattern {
    fn from(name: &str) -> Self {
        Self::from_source(name)
    }
}
impl Serialize for MatchPattern {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::Named(name) => name,
            Self::Default => "_",
        })
    }
}
#[derive(Clone, Debug, Serialize)]
pub enum Statement {
    Emit {
        span: ast::Span,
        binding: String,
        target: Option<String>,
        parameters: Vec<String>,
        argument: Expr,
        arguments: Vec<Expr>,
    },
    For {
        span: ast::Span,
        binding: String,
        items: Expr,
        limit: usize,
        body: Vec<Statement>,
    },
    ResourceCommand {
        span: ast::Span,
        command: String,
        name: String,
        key: Option<Expr>,
    },
    Invalidate {
        span: ast::Span,
        query: String,
        input: String,
        result: String,
        predicate: Expr,
        targets: Vec<String>,
    },
    InvokeUpdate {
        span: ast::Span,
        capability: CapabilityRef,
        binding: String,
        current: Expr,
        value: Expr,
    },
    Update {
        span: ast::Span,
        scope: Option<UseId>,
        path: Vec<String>,
        binding: String,
        current: Expr,
        value: Expr,
    },
    Set {
        span: ast::Span,
        scope: Option<UseId>,
        path: Vec<String>,
        value: Expr,
    },
    Invoke {
        span: ast::Span,
        capability: CapabilityRef,
        argument: Expr,
    },
    Await {
        span: ast::Span,
        settled: bool,
        effect: ast::OperationKind,
        name: Option<String>,
        operation: String,
        argument: Expr,
    },
    Refresh(String, ast::Span),
    Cancel(String, ast::Span),
    CancelAction(String, ast::Span),
    Match {
        span: ast::Span,
        value: Expr,
        arms: Vec<MatchArm<Vec<Statement>>>,
    },
    If {
        span: ast::Span,
        condition: Expr,
        yes: Vec<Statement>,
        no: Vec<Statement>,
    },
}
impl Statement {
    pub fn span(&self) -> ast::Span {
        match self {
            Self::Emit { span, .. }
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
    pub fn span_mut(&mut self) -> &mut ast::Span {
        match self {
            Self::Emit { span, .. }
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
pub struct Resource {
    pub span: ast::Span,
    pub query: Option<String>,
    pub options: ast::QueryOptions,
    pub name: String,
    pub ty: ast::Type,
    pub operation: String,
    pub argument: Expr,
    pub when: Option<Expr>,
    pub watch: Option<Expr>,
    pub ready: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Event {
    pub span: ast::Span,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activation: Option<Activation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<Box<[Expr; 2]>>,
    pub payload: ast::Type,
    pub action: String,
    pub arguments: Vec<Expr>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Activation {
    pub operation: String,
    pub argument: Expr,
    pub output: ast::Type,
}
#[derive(Clone, Debug, Serialize)]
pub struct Binding {
    pub span: ast::Span,
    pub property: String,
    pub path: Vec<String>,
    pub value: Expr,
}
#[derive(Clone, Debug, Serialize)]
pub struct CapabilityRef {
    pub index: usize,
    pub name: String,
    pub store: String,
    pub field: String,
}
#[derive(Clone, Debug, Serialize)]
pub enum SourceRef {
    Interaction {
        event: String,
    },
    Resource {
        name: String,
        member: String,
    },
    Action {
        name: String,
        member: String,
    },
    Local {
        name: String,
    },
    State {
        scope: Option<UseId>,
        index: usize,
        name: String,
    },
    Data {
        store_index: usize,
        field_index: usize,
        store: String,
        field: String,
    },
}
#[derive(Clone, Debug, Serialize)]
pub struct Dependency {
    /// Include this read in action freshness guards. Provenance always includes it.
    pub capture: bool,
    pub source: SourceRef,
    pub span: ast::Span,
    pub via: BTreeSet<String>,
    pub control: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct Expr {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<super::source::Origin>,
    pub kind: ExprKind,
    pub ty: ast::Type,
    pub span: ast::Span,
    pub dependencies: BTreeMap<String, Dependency>,
    pub computed_fields: BTreeSet<String>,
    pub derived_depth: usize,
    pub evaluation_depth: usize,
}
#[derive(Clone, Debug, Serialize)]
pub enum ExprKind {
    Let {
        bindings: Vec<(String, Expr)>,
        body: Box<Expr>,
    },
    PairTransform {
        name: String,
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
    Reference {
        owner: Option<Box<Expr>>,
        declaration: usize,
        key: Option<Box<Expr>>,
    },
    Transform {
        name: String,
        items: Box<Expr>,
        binding: String,
        body: Box<Expr>,
    },
    Match {
        value: Box<Expr>,
        arms: Vec<MatchArm<Expr>>,
    },
    Literal(ast::Value),
    Source(SourceRef),
    Derived {
        index: usize,
        name: String,
    },
    Binary(ast::BinaryOp, Box<Expr>, Box<Expr>),
    Unary(ast::UnaryOp, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    Length(Box<Expr>),
    Record(Vec<(String, Expr)>),
    List(Vec<Expr>),
    Field(Box<Expr>, String),
    Call(String, Vec<Expr>),
    UserCall {
        name: String,
        arguments: Vec<Expr>,
    },
}
#[derive(Clone, Debug, Serialize)]
pub struct ReferenceAlias {
    pub consumer: Expr,
    pub exported: Expr,
}
#[derive(Clone, Debug, Serialize)]
pub enum Node {
    Fragment {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        children: Vec<Node>,
    },
    Host {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        operation: String,
        argument: Expr,
        event: Box<Event>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reference: Option<Expr>,
        attributes: BTreeMap<String, String>,
    },
    Slot {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        name: String,
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        arguments: BTreeMap<String, Expr>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        fallback: Vec<Node>,
    },
    Scope {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        name: String,
        definition: DefinitionId,
        instance: UseId,
        props: BTreeMap<String, Expr>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        reference_aliases: Vec<ReferenceAlias>,
        children: Vec<Node>,
    },
    If {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        condition: Expr,
        yes: Vec<Node>,
        no: Vec<Node>,
    },
    Each {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        items: Expr,
        name: String,
        key: Expr,
        children: Vec<Node>,
    },
    Text {
        value: Expr,
    },
    Element {
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        span: ast::Span,
        attribute_spans: BTreeMap<String, ast::Span>,
        tag: String,
        attributes: BTreeMap<String, String>,
        binding: Option<Binding>,
        events: BTreeMap<String, Event>,
        dynamic: BTreeMap<String, Expr>,
        children: Vec<Node>,
    },
}

impl Node {
    pub fn span(&self) -> ast::Span {
        match self {
            Self::Text { value } => value.span,
            Self::Slot { span, .. }
            | Self::Scope { span, .. }
            | Self::Host { span, .. }
            | Self::Fragment { span, .. }
            | Self::If { span, .. }
            | Self::Each { span, .. }
            | Self::Element { span, .. } => *span,
        }
    }
    pub fn span_mut(&mut self) -> &mut ast::Span {
        match self {
            Self::Text { value } => &mut value.span,
            Self::Slot { span, .. }
            | Self::Scope { span, .. }
            | Self::Host { span, .. }
            | Self::Fragment { span, .. }
            | Self::If { span, .. }
            | Self::Each { span, .. }
            | Self::Element { span, .. } => span,
        }
    }
    pub fn origins(&self) -> &[super::source::Origin] {
        match self {
            Self::Text { value } => &value.origins,
            Self::Slot { origins, .. }
            | Self::Scope { origins, .. }
            | Self::Host { origins, .. }
            | Self::Fragment { origins, .. }
            | Self::If { origins, .. }
            | Self::Each { origins, .. }
            | Self::Element { origins, .. } => origins,
        }
    }
    pub fn origins_mut(&mut self) -> &mut Vec<super::source::Origin> {
        match self {
            Self::Text { value } => &mut value.origins,
            Self::Slot { origins, .. }
            | Self::Scope { origins, .. }
            | Self::Host { origins, .. }
            | Self::Fragment { origins, .. }
            | Self::If { origins, .. }
            | Self::Each { origins, .. }
            | Self::Element { origins, .. } => origins,
        }
    }
}
pub(crate) use super::resolver::Resolver;
