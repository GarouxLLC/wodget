use super::super::kernel;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Incomplete,
    NotRequested,
    Checked,
    RuleFailure,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    pub ir_sha256: String,
    pub checked_ast_sha256: String,
    pub admitted_policy_sha256: String,
    pub bindings_sha256: String,
    pub schemas_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub schema: String,
    pub model: String,
    pub build_id: String,
    pub implementation: Vec<Source>,
    pub profile: crate::web::profile::Profile,
    pub asset_files: bool,
    pub sources: Vec<Source>,
    pub source_ast_sha256: String,
    pub policy_sha256: String,
    pub contract_sha256: String,
    pub contract: String,
    pub asset_sha256: Vec<Source>,
    pub graph_edges_limit: usize,
    pub solve_steps_limit: usize,
    pub context: Option<Context>,
    pub graph: Option<kernel::Graph>,
    pub numeric_graph: Option<NumericGraph>,
    pub places: Vec<Place>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<CapabilityClassification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_metadata: Option<ProgramMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_metadata_sha256: Option<String>,
    pub lowering: Option<Lowering>,
    pub resolutions: Vec<Resolution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restriction_expansions: Vec<RestrictionExpansion>,
    pub runs: Vec<Run>,
    pub status: Status,
    pub diagnostic: Option<String>,
    pub nodes: Vec<NodeResult>,
    pub rules: Vec<RuleResult>,
    pub work: Option<Work>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub node: usize,
    pub location: Location,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Location {
    State {
        actor: String,
        scope: Option<usize>,
        name: String,
    },
    Store {
        field: String,
    },
    Member {
        actor: String,
        owner: String,
        member: String,
    },
    Request {
        actor: String,
        capability: String,
    },
    RequestPayload {
        actor: String,
        capability: String,
    },
    RequestListStructure {
        actor: String,
        capability: String,
    },
    RequestOccurrence {
        actor: String,
        capability: String,
    },
    Port {
        actor: String,
        capability: String,
        port: String,
    },
    Called {
        actor: String,
        action: String,
    },
    Parameter {
        actor: String,
        action: String,
        name: String,
    },
    Site {
        identity: String,
    },
    Derived {
        actor: String,
        index: usize,
    },
    Effect {
        effect: String,
    },
    DirectEffect {
        effect: String,
    },
    Preference {
        identity: String,
    },
    Navigation,
    Layers,
    Keys,
    Focus,
    Pointer,
    Scroll,
    Selection,
    Layout,
    Attachments,
    Documents,
    Lost,
    Unknown,
    Temp {
        index: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lowering {
    pub overflow: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub list_projection_overflow: bool,
    pub ungranted: Vec<(String, String)>,
    pub instantiated: Vec<String>,
    pub unplaced_generic: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolution {
    pub id: String,
    pub seeds: Vec<kernel::Seed>,
    pub probes: Vec<Probe>,
    pub unseen: bool,
    pub unresolved: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    pub node: usize,
    pub path: Vec<kernel::Seg>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeResult {
    pub id: String,
    pub used: bool,
    pub unresolved: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CapabilityEffect {
    Outward,
    Selectable { adapter: String, effect: String },
    NoOutwardEffect { adapter: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityClassification {
    pub capability: String,
    pub effect: CapabilityEffect,
}

/// Compact, schema-canonical type representation used to independently
/// reconstruct `allow_only` field complements and validate graph places
/// during evidence replay.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SchemaType {
    Primitive,
    Record { name: String },
    Union { name: String },
    Option { inner: Box<SchemaType> },
    List { element: Box<SchemaType> },
}

/// Admitted host adapter binding classification for one capability declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AdapterBinding {
    /// Non-host capability (`store_write`, `neutral`, `wire`, `json`, `ndjson`).
    NonHost,
    /// Host adapter with no outward delivery (local UI/focus/canvas/reader).
    NoOutwardEffect { adapter: String },
    /// Host adapter delivering to a contract-selectable host effect.
    Selectable { adapter: String, effect: String },
    /// Host adapter with an outward effect outside the selectable host-effect vocabulary.
    OutsideContract { adapter: String },
}

/// Admitted declaration of one program capability (operation or `store_write`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityDecl {
    pub name: String,
    pub kind: String,
    pub input: SchemaType,
    pub output: SchemaType,
    pub adapter: AdapterBinding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_target: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaField {
    pub name: String,
    pub ty: SchemaType,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordSchema {
    pub name: String,
    pub fields: Vec<SchemaField>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaVariant {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<SchemaType>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnionSchema {
    pub name: String,
    pub variants: Vec<SchemaVariant>,
}

/// Admitted actor declaration and its sorted capability grant list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorGrant {
    pub actor: String,
    pub uses: Vec<String>,
}

/// Expected `(actor, capability)` request usage and required sub-place roles
/// independently derived from `ir::Program` (without calling `analysis.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedRequestUsage {
    pub actor: String,
    pub capability: String,
    pub has_payload: bool,
    pub has_occurrence: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inbound_ports: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_list_paths: Vec<Vec<kernel::Seg>>,
}

/// Canonical program metadata required to independently reconstruct `allow_only`
/// restriction expansions and cross-check lowered places without invoking the
/// production resolver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramMetadata {
    pub capabilities: Vec<CapabilityDecl>,
    pub records: Vec<RecordSchema>,
    pub unions: Vec<UnionSchema>,
    pub actors: Vec<ActorGrant>,
    /// Sorted expected `(actor, capability)` request usages and roles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expected_requests: Vec<ExpectedRequestUsage>,
    /// Sorted expected direct outward `DirectEffect` host effect names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expected_direct_effects: Vec<String>,
    /// Sorted expected aggregate `Effect` host effect names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expected_effects: Vec<String>,
    /// Sorted expected store write targets (`"store.field"`) written by used
    /// `store_write` capabilities.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expected_store_targets: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestrictionExpansion {
    pub id: String,
    pub from: String,
    pub allow: Vec<String>,
    pub forbidden_probes: Vec<Probe>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleResult {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow: Option<Vec<String>>,
    pub status: String,
    pub dependency: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Work {
    pub graph_nodes: usize,
    pub graph_edges: usize,
    pub propagations: usize,
    pub slice_nodes: usize,
    pub visited_nodes: usize,
    pub facts: usize,
    pub applications: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Atom {
    Field(usize),
    Each,
    Variant(usize),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Transfer {
    Select(Atom),
    Wrap(Atom),
    Flatten,
    Whole,
    Control,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumericEdge {
    pub from: usize,
    pub to: usize,
    pub steps: Vec<Transfer>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumericGraph {
    pub nodes: usize,
    pub edges: Vec<NumericEdge>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumericSeed {
    pub node: usize,
    pub path: Vec<Atom>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumericFact {
    pub seed: usize,
    pub path: Vec<Atom>,
    pub control: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Held {
    pub fact: kernel::Fact,
    pub cause: kernel::Cause,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Witness {
    pub node: usize,
    pub fact: kernel::Fact,
    pub edges: Vec<usize>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub probes: Vec<Probe>,
    pub witness: Option<Witness>,
    pub incomplete: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub names: Vec<String>,
    pub roots: Vec<usize>,
    pub seeds: Vec<kernel::Seed>,
    pub slice: Vec<bool>,
    pub solver: Vec<Vec<Held>>,
    pub numeric_seeds: Vec<NumericSeed>,
    pub facts: Vec<Vec<NumericFact>>,
    pub seed_slots: Vec<usize>,
    pub edge_slots: Vec<Vec<Option<usize>>>,
    pub queries: Vec<Query>,
}
