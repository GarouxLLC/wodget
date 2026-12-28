//! Flow contract (v1 and v2): types, strict structural parser and canonical identity.
//!
//! Structural only. Whether an endpoint names a declaration that exists in a
//! program is decided by resolution, in `analysis.rs`.
use super::vocabulary::{Code, HostEffect, InvalidReason, names};
use serde_json::{Map, Value, json};

pub const SCHEMA_VERSION: u64 = 1;
pub const SCHEMA_VERSION_V2: u64 = 2;
/// Parse budgets for one contract document. They bound the input, not the
/// later analysis.
pub const MAX_BYTES: usize = crate::limits::DEFAULT.flow_contract_bytes;
pub const MAX_NODES: usize = crate::limits::DEFAULT.flow_contract_nodes;
pub const MAX_EDGES: usize = crate::limits::DEFAULT.flow_contract_edges;
pub const MAX_PATH_SEGMENTS: usize = crate::limits::DEFAULT.flow_contract_path;
pub const MAX_ID_BYTES: usize = crate::limits::DEFAULT.flow_contract_id_bytes;
pub const MAX_LABEL_BYTES: usize = crate::limits::DEFAULT.flow_contract_label_bytes;
pub const MAX_NAME_BYTES: usize = crate::limits::DEFAULT.flow_contract_name_bytes;
pub const MAX_INPUT_NAME_BYTES: usize = crate::limits::DEFAULT.flow_contract_input_bytes;
/// Segments in the module path of a library component's identity; the module
/// linker's own bound.
pub const MAX_MODULE_SEGMENTS: usize = crate::limits::DEFAULT.flow_contract_module_segments;
/// The only edge label contract v1 and v2 admit for prohibition edges.
pub const FORBID: &str = "forbid";
/// The only restriction label contract v2 admits for positive confinement rules.
pub const ALLOW_ONLY: &str = "allow_only";
pub const EMPTY_CANONICAL: &str = r#"{"edges":[],"nodes":[],"schema_version":1}"#;
pub const EMPTY_V2_CANONICAL: &str =
    r#"{"edges":[],"nodes":[],"restrictions":[],"schema_version":2}"#;

names! {
    NodeKind { Source => "source", Sink => "sink" }
}
names! {
    /// Inbound lifecycle ports that must be written explicitly. `result` is
    /// the absence of `port`, so one selection has one spelling.
    ResultPort { Error => "error", Item => "item", Terminal => "terminal" }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Segment {
    Field(String),
    Each,
    Variant(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    UserInput {
        input: String,
    },
    CapabilityResult {
        capability: String,
        port: Option<ResultPort>,
        field_path: Vec<Segment>,
    },
    CapabilityArgument {
        capability: String,
        field_path: Vec<Segment>,
    },
    CapabilityOccurrence {
        capability: String,
    },
    HostEffect {
        effect: HostEffect,
    },
}
impl Endpoint {
    pub const KINDS: &'static [&'static str] = &[
        "user_input",
        "capability_result",
        "capability_argument",
        "capability_occurrence",
        "host_effect",
    ];
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::UserInput { .. } => "user_input",
            Self::CapabilityResult { .. } => "capability_result",
            Self::CapabilityArgument { .. } => "capability_argument",
            Self::CapabilityOccurrence { .. } => "capability_occurrence",
            Self::HostEffect { .. } => "host_effect",
        }
    }
    /// The node kind this endpoint kind may appear on.
    pub const fn direction(&self) -> NodeKind {
        match self {
            Self::UserInput { .. } | Self::CapabilityResult { .. } => NodeKind::Source,
            Self::CapabilityArgument { .. }
            | Self::CapabilityOccurrence { .. }
            | Self::HostEffect { .. } => NodeKind::Sink,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub kind: NodeKind,
    pub label: Option<String>,
    pub endpoint: Endpoint,
}

/// One prohibition. `id` is the rule ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub id: String,
    pub from: String,
    pub to: String,
}

/// One reusable named allow list (`allow_lists`, `schema_version: 2`).
///
/// `allow` lists 0..N distinct declared sink node IDs (held sorted ascending).
/// An explicit empty `allow` list (`[]`) is valid and denotes no outward sinks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowList {
    pub id: String,
    pub allow: Vec<String>,
}

/// Source selection of one `allow_only` restriction: either a single source
/// node ID (`"from": "ssn"`) or a non-empty sorted list of distinct source node
/// IDs (`"from": ["full_name", "ssn"]`) that applies the restriction
/// independently to each source without merging taint provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestrictionFrom {
    Single(String),
    Group(Vec<String>),
}

impl RestrictionFrom {
    pub fn sources(&self) -> &[String] {
        match self {
            Self::Single(id) => std::slice::from_ref(id),
            Self::Group(ids) => ids.as_slice(),
        }
    }
}

/// Sink selection of one `allow_only` restriction: either an inline sorted list
/// of distinct sink node IDs (`"allow": [...]`) or a reference to a declared
/// top-level `allow_lists` entry (`"allow_ref": "<id>"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestrictionAllow {
    Inline(Vec<String>),
    Ref(String),
}

/// One positive confinement rule (`allow_only`, `schema_version: 2`).
///
/// `id` is the rule ID (unique across nodes, allow lists, edges, and
/// restrictions in v2), `from` names one or more declared source nodes, and
/// `allow` selects 0..N distinct declared sink nodes inline or via `allow_ref`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restriction {
    pub id: String,
    pub from: RestrictionFrom,
    pub allow: RestrictionAllow,
}

impl Restriction {
    pub fn sources(&self) -> &[String] {
        self.from.sources()
    }

    pub fn effective_allow<'a>(&'a self, contract: &'a Contract) -> &'a [String] {
        match &self.allow {
            RestrictionAllow::Inline(allow) => allow.as_slice(),
            RestrictionAllow::Ref(id) => contract
                .allow_list(id)
                .map_or(&[], |list| list.allow.as_slice()),
        }
    }
}

/// One effective per-source `allow_only` rule obtained by expanding grouped
/// `from` declarations and resolving `allow_ref` against `allow_lists`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveRestriction<'a> {
    pub id: &'a str,
    pub from: &'a str,
    pub allow: &'a [String],
    /// True when this rule expanded from a grouped `from: [...]` restriction.
    pub grouped: bool,
}

/// A structurally valid contract; nodes, allow lists, edges and restrictions
/// are held sorted by ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contract {
    schema_version: u64,
    nodes: Vec<Node>,
    allow_lists: Vec<AllowList>,
    edges: Vec<Edge>,
    restrictions: Vec<Restriction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContractError {
    pub code: Code,
    /// Present exactly when `code` is `FLOW_CONTRACT_INVALID`.
    pub reason: Option<InvalidReason>,
    /// RFC 6901 pointer into the submitted document; empty for the root.
    pub pointer: String,
    /// Fixed text chosen by the parser. Never contains a submitted value.
    pub message: &'static str,
}
impl std::fmt::Display for ContractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.code.name())?;
        if let Some(reason) = self.reason {
            write!(f, "/{}", reason.name())?;
        }
        write!(f, " at \"{}\": {}", self.pointer, self.message)
    }
}
impl std::error::Error for ContractError {}

type Parsed<T> = Result<T, ContractError>;

impl Contract {
    /// The canonical empty contract: no prohibition is requested.
    pub const fn empty() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            nodes: vec![],
            allow_lists: vec![],
            edges: vec![],
            restrictions: vec![],
        }
    }
    /// The compiler-boundary rule: an omitted contract is the empty contract.
    /// A present document is always parsed; nothing present means "disabled".
    pub fn from_boundary(raw: Option<&str>) -> Parsed<Self> {
        raw.map_or_else(|| Ok(Self::empty()), super::parse::parse)
    }
    /// Parser-only constructor; all lists are already sorted by ID.
    pub(super) const fn from_sorted(
        schema_version: u64,
        nodes: Vec<Node>,
        allow_lists: Vec<AllowList>,
        edges: Vec<Edge>,
        restrictions: Vec<Restriction>,
    ) -> Self {
        Self {
            schema_version,
            nodes,
            allow_lists,
            edges,
            restrictions,
        }
    }
    pub const fn schema_version(&self) -> u64 {
        self.schema_version
    }
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }
    pub fn allow_lists(&self) -> &[AllowList] {
        &self.allow_lists
    }
    pub fn allow_list(&self, id: &str) -> Option<&AllowList> {
        self.allow_lists
            .binary_search_by(|list| list.id.as_str().cmp(id))
            .ok()
            .map(|at| &self.allow_lists[at])
    }
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }
    pub fn restrictions(&self) -> &[Restriction] {
        &self.restrictions
    }
    /// Expands grouped `from` declarations and resolves `allow_ref` into
    /// deterministic per-source `(id, from, allow)` rules sorted by `(id, from)`.
    pub fn effective_restrictions(&self) -> Vec<EffectiveRestriction<'_>> {
        let mut out = Vec::new();
        for restriction in &self.restrictions {
            let allow = restriction.effective_allow(self);
            let grouped = matches!(restriction.from, RestrictionFrom::Group(_));
            for source in restriction.sources() {
                out.push(EffectiveRestriction {
                    id: restriction.id.as_str(),
                    from: source.as_str(),
                    allow,
                    grouped,
                });
            }
        }
        out
    }
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes
            .binary_search_by(|node| node.id.as_str().cmp(id))
            .ok()
            .map(|at| &self.nodes[at])
    }
    /// Analysis is requested exactly when the contract has at least one
    /// prohibition edge or effective restriction. Nodes and unused allow lists
    /// without rules prohibit nothing.
    pub fn requests_analysis(&self) -> bool {
        !self.edges.is_empty()
            || self
                .restrictions
                .iter()
                .any(|restriction| !restriction.sources().is_empty())
    }
    /// Compact JSON, members in ascending key order, nodes, allow lists, edges,
    /// restrictions and allow-lists sorted by ID.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let nodes: Vec<Value> = self.nodes.iter().map(node_json).collect();
        let edges: Vec<Value> = self
            .edges
            .iter()
            .map(|e| json!({"from":e.from,"id":e.id,"label":FORBID,"to":e.to}))
            .collect();
        let mut value = if self.schema_version == SCHEMA_VERSION_V2 {
            let restrictions: Vec<Value> = self
                .restrictions
                .iter()
                .map(|r| {
                    let mut entry = Map::new();
                    match &r.allow {
                        RestrictionAllow::Inline(allow) => {
                            entry.insert("allow".into(), json!(allow));
                        }
                        RestrictionAllow::Ref(allow_ref) => {
                            entry.insert("allow_ref".into(), json!(allow_ref));
                        }
                    }
                    match &r.from {
                        RestrictionFrom::Single(from) => {
                            entry.insert("from".into(), json!(from));
                        }
                        RestrictionFrom::Group(from) => {
                            entry.insert("from".into(), json!(from));
                        }
                    }
                    entry.insert("id".into(), json!(r.id));
                    entry.insert("label".into(), json!(ALLOW_ONLY));
                    Value::Object(entry)
                })
                .collect();
            let mut root = Map::new();
            if !self.allow_lists.is_empty() {
                let lists: Vec<Value> = self
                    .allow_lists
                    .iter()
                    .map(|l| json!({"allow": l.allow, "id": l.id}))
                    .collect();
                root.insert("allow_lists".into(), Value::Array(lists));
            }
            root.insert("edges".into(), Value::Array(edges));
            root.insert("nodes".into(), Value::Array(nodes));
            root.insert("restrictions".into(), Value::Array(restrictions));
            root.insert("schema_version".into(), json!(SCHEMA_VERSION_V2));
            Value::Object(root)
        } else {
            json!({"edges":edges,"nodes":nodes,"schema_version":SCHEMA_VERSION})
        };
        // The canonical member order is the bytewise key order, and it must
        // not depend on how serde_json was built. A consuming application
        // that enables `serde_json/preserve_order` switches every object in
        // this build to insertion order through Cargo feature unification,
        // and `node_json` does not insert in key order, so every object is
        // sorted here before it is written. Sorting is a no-op in the default
        // build. Strings are written as serde_json writes them: the quote,
        // the backslash and U+0000..U+001F escaped, everything else raw UTF-8.
        value.sort_all_objects();
        serde_json::to_vec(&value).expect("contract values serialize")
    }
    /// Lowercase hexadecimal SHA-256 of the canonical bytes.
    pub fn identity(&self) -> String {
        crate::artifacts::digest(&self.canonical_bytes())
    }
}

fn path_json(path: &[Segment]) -> Value {
    path.iter()
        .map(|segment| match segment {
            Segment::Field(name) => json!(name),
            Segment::Each => json!({"each":true}),
            Segment::Variant(name) => json!({"variant":name}),
        })
        .collect()
}

fn node_json(node: &Node) -> Value {
    let mut endpoint = Map::new();
    endpoint.insert("kind".into(), json!(node.endpoint.kind()));
    let empty = Value::Array(vec![]);
    match &node.endpoint {
        Endpoint::UserInput { input } => {
            endpoint.insert("input".into(), json!(input));
            endpoint.insert("field_path".into(), empty);
        }
        Endpoint::CapabilityResult {
            capability,
            port,
            field_path,
        } => {
            endpoint.insert("capability".into(), json!(capability));
            if let Some(port) = port {
                endpoint.insert("port".into(), json!(port.name()));
            }
            endpoint.insert("field_path".into(), path_json(field_path));
        }
        Endpoint::CapabilityArgument {
            capability,
            field_path,
        } => {
            endpoint.insert("capability".into(), json!(capability));
            endpoint.insert("field_path".into(), path_json(field_path));
        }
        Endpoint::CapabilityOccurrence { capability } => {
            endpoint.insert("capability".into(), json!(capability));
            endpoint.insert("field_path".into(), empty);
        }
        Endpoint::HostEffect { effect } => {
            endpoint.insert("effect".into(), json!(effect.name()));
            endpoint.insert("field_path".into(), empty);
        }
    }
    let mut out = Map::new();
    out.insert("id".into(), json!(node.id));
    out.insert("kind".into(), json!(node.kind.name()));
    if let Some(label) = &node.label {
        out.insert("label".into(), json!(label));
    }
    out.insert("endpoint".into(), Value::Object(endpoint));
    Value::Object(out)
}

/// `^[A-Za-z][A-Za-z0-9_.-]{0,127}$`
pub fn valid_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() <= crate::limits::flow_contract_id_bytes()
        && bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(b))
}
/// A source identifier as the lexer admits it: `^[A-Za-z_][A-Za-z0-9_-]*$`.
pub fn valid_name(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() <= crate::limits::flow_contract_name_bytes()
        && bytes
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(b))
}
/// `^[a-z][a-z0-9_]{0,63}$`: the value of a source `input="..."` attribute.
pub fn valid_input_name(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() <= crate::limits::flow_contract_input_bytes()
        && bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
}
/// One segment of a linked module path: `[A-Za-z0-9._-]`, not empty and not
/// ending in `.`, which also excludes `.` and `..`.
fn valid_module_segment(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.last().is_some_and(|b| *b != b'.')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
}
names! {
    /// What kind of declaration owns an input site. The kind is written in
    /// the ID, so an actor and a component that share a name are two owners
    /// and resolution never chooses between them.
    OwnerKind { Actor => "actor", Component => "component" }
}

/// The owner of an input site: the kind of the owning declaration, `:`, and
/// its identity as the module linker produces it. An actor's identity is its
/// source name. A component's identity is its source name when the entry
/// application declares it, or `M$PATH::Name` when a library declares it,
/// where `PATH` is at most 32 segments joined by `/` and ends in `.wodget` or `.ifc`. The
/// linker's reserved device names are not repeated here: such an owner is
/// well formed and resolves to nothing.
pub fn split_input_owner(value: &str) -> Option<(OwnerKind, &str)> {
    let (kind, identity) = value.split_once(':')?;
    let kind = OwnerKind::parse(kind)?;
    let library = identity.strip_prefix("M$").map(|rest| {
        rest.rsplit_once("::").is_some_and(|(path, name)| {
            crate::language::source::is_source_path(path)
                && path.split('/').count() <= crate::limits::flow_contract_module_segments()
                && path.split('/').all(valid_module_segment)
                && valid_name(name)
        })
    });
    match (kind, library) {
        (_, None) => valid_name(identity),
        (OwnerKind::Component, Some(valid)) => valid,
        (OwnerKind::Actor, Some(_)) => false,
    }
    .then_some((kind, identity))
}
pub fn valid_input_owner(value: &str) -> bool {
    split_input_owner(value).is_some()
}
/// `OWNER/name`, split into the owner kind, the owner identity and the site
/// name. The grammar admits no leading `/`, no `.` or `..` segment and no
/// `:` other than the one after the owner kind and the `::` of a module
/// identity, and the owner kind is one of two fixed words, so an ID is never
/// a file path, a relative path or a URL.
pub fn split_input_id(value: &str) -> Option<(OwnerKind, &str, &str)> {
    if value.len() > crate::limits::flow_contract_name_bytes() {
        return None;
    }
    let (owner, name) = value.rsplit_once('/')?;
    let (kind, identity) = split_input_owner(owner)?;
    valid_input_name(name).then_some((kind, identity, name))
}
pub fn valid_input_id(value: &str) -> bool {
    split_input_id(value).is_some()
}
