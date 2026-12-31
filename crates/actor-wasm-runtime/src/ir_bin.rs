//! Compact, deterministic, bounded binary IR (`WIR1`) and wire codecs for
//! `actor-wasm-runtime`.
//!
//! All integers are little-endian (`u8`, `u16`, `u32`, `i32`, `f64`).
//! Every decode path is panic-free and bounded by explicit depth/count limits.

use crate::value::{ScalarSpec, Value, ValueProfile};

pub const ABI_VERSION: u32 = 1;
pub const WIR_MAGIC: [u8; 4] = *b"WIR1";
pub const WIR_VERSION_V1: u32 = 1;
pub const WIR_VERSION_V2: u32 = 2;
pub const WIR_VERSION_V3: u32 = 3;
pub const WIR_VERSION_V4: u32 = 4;
pub const WIR_VERSION_V5: u32 = 5;
pub const WIR_VERSION_V6: u32 = 6;
pub const WIR_VERSION: u32 = 7;
pub const WIR_PROFILE_VERSION: u32 = 8;
pub const WIR_CONV_VERSION: u32 = 9;
pub const WIR_CAP_TABLE_VERSION: u32 = 10;
pub const WIR_LAYOUT_VERSION: u32 = 11;
pub const WIR_STORE_SCHEMA_VERSION: u32 = 12;
pub const WIR_FORMATTING_VERSION: u32 = 13;
pub const FRAME_MAGIC: u32 = 0x5746_524D; // "WFRM"
pub const SSR_FRAME_MAGIC: u32 = 0x5753_524D; // "WSRM"

// Capability bitflags returned by `actor_capabilities_flags()`.
// Note: bit 3 (1 << 3) was formerly reserved for the retired `doc_engine` and is no longer emitted.
pub const CAP_NEEDS_WIR: u32 = 1 << 0;
pub const CAP_SSR_HTML: u32 = 1 << 1;
pub const CAP_HYDRATE: u32 = 1 << 2;
pub const CAP_ISOLATED_BIND: u32 = 1 << 4;

// Bind node kind tags for `OP_BIND_NODE`.
pub const BIND_ELEMENT: u8 = 0;
pub const BIND_SVG: u8 = 1;
pub const BIND_TEXT: u8 = 2;
pub const BIND_EMPTY_TEXT: u8 = 3;

pub const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_VEC_LEN: usize = 32_768;
pub const MAX_STRING_TABLE_LEN: usize = 131_072;
pub const MAX_STR_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_AST_DEPTH: usize = 128;
pub const MAX_TOTAL_ZONE_TRANSITIONS: usize = 262_144;
pub const MAX_ACTOR_SURFACES: usize = 64;
pub const MAX_SLOT_NAME_BYTES: usize = 64;

// Error status codes (< 0).
pub const ERR_UNINITIALIZED: i32 = -1;
pub const ERR_BAD_INPUT_LEN: i32 = -2;
pub const ERR_TRUNCATED: i32 = -3;
pub const ERR_INVALID_TAG: i32 = -4;
pub const ERR_TRAILING_BYTES: i32 = -5;
pub const ERR_LIMIT_EXCEEDED: i32 = -6;
pub const ERR_REENTRANT: i32 = -7;
pub const ERR_BAD_MAGIC: i32 = -8;
pub const ERR_JSON_PARSE: i32 = -9;
pub const ERR_RUNTIME: i32 = -10;

// Operation kind codes.
pub const OP_QUERY: u8 = 0;
pub const OP_MUTATION: u8 = 1;
pub const OP_STREAM: u8 = 2;
pub const OP_VIEW: u8 = 3;

// Concurrency modes.
pub const CONC_DROP: u8 = 0;
pub const CONC_LATEST: u8 = 1;
pub const CONC_QUEUE: u8 = 2;
pub const CONC_PARALLEL: u8 = 3;

// Lifetime modes.
pub const LIFE_SCOPE: u8 = 0;
pub const LIFE_ACTOR: u8 = 1;

// Event policy bitflags for SetEventListener.
pub const POLICY_PREVENT_DEFAULT: u8 = 1 << 0;
pub const POLICY_STOP_PROPAGATION: u8 = 1 << 1;
pub const POLICY_INPUT_BINDING: u8 = 1 << 2;
/// Return flag on actor_dispatch_event. Bits 0 and 1 are the event policy.
pub const EVENT_INVALID_DRAFT: u8 = 1 << 2;
pub const POLICY_SUBMIT: u8 = 1 << 3;
pub const POLICY_TEXTKEYDOWN: u8 = 1 << 4;
pub const POLICY_ACTIVATION: u8 = 1 << 5;

// Patch opcodes.
pub const OP_MOUNT_ROOT: u8 = 0x00;
pub const OP_CREATE_ELEMENT: u8 = 0x01;
pub const OP_CREATE_TEXT: u8 = 0x02;
pub const OP_SET_TEXT: u8 = 0x03;
pub const OP_SET_ATTR: u8 = 0x04;
pub const OP_REMOVE_ATTR: u8 = 0x05;
pub const OP_SET_PROP: u8 = 0x06;
pub const OP_SET_EVENT_LISTENER: u8 = 0x07;
pub const OP_INSERT_CHILD: u8 = 0x08;
pub const OP_REMOVE_NODE: u8 = 0x09;
pub const OP_SYNC_DIALOG: u8 = 0x0A;
pub const OP_SYNC_POPOVER: u8 = 0x0B;
pub const OP_FOCUS_NODE: u8 = 0x0C;
pub const OP_SYNC_HOST: u8 = 0x0D;
pub const OP_BIND_ROOT: u8 = 0x0E;
pub const OP_BIND_NODE: u8 = 0x0F;
pub const OP_MOUNT_SLOT_ROOT: u8 = 0x10;
pub const OP_BIND_SLOT_ROOT: u8 = 0x11;

// Effect intent opcodes.
pub const EFFECT_FETCH: u8 = 0x01;
pub const EFFECT_CANCEL: u8 = 0x02;
pub const EFFECT_TIMER: u8 = 0x03;
/// Outbound B06 data-store write relay intent emitted in isolated actor mode:
/// `[0x04, actor_idx: u32, capability: str, store: str, field: str, value_json: str]`.
pub const EFFECT_RELAY_STORE: u8 = 0x04;
/// Outbound B07 query-invalidation relay intent emitted in isolated actor mode:
/// `[0x05, actor_idx: u32, operation: str, has_when_tag: u8 (0=None|1=Some), (when_tag: str if 1)]`.
pub const EFFECT_RELAY_INVALIDATE: u8 = 0x05;
/// Outbound B06 data-store write relay intent with explicit transaction identity (`tx_id > 0`):
/// `[0x06, actor_idx: u32, tx_id: u32, capability: str, store: str, field: str, value_json: str]`.
pub const EFFECT_RELAY_STORE_TX: u8 = 0x06;

#[derive(Clone, Debug, PartialEq)]
pub struct StyleParam {
    pub name: String,
    pub unit: String,
    pub min: f64,
    pub max: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneTransition {
    pub at: i64,
    pub offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneTable {
    pub name: String,
    pub start_utc: i64,
    pub end_utc: i64,
    pub initial_offset: i32,
    pub transitions: Vec<ZoneTransition>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub value_profile: ValueProfile,
    pub scalars: Vec<(String, ScalarSpec)>,
    pub operations: Vec<OperationSpec>,
    pub data_stores: Vec<DataStore>,
    pub functions: Vec<Function>,
    pub actors: Vec<Actor>,
    pub style_params: Vec<StyleParam>,
    pub type_table: Vec<TypeSpec>,
    pub zone_tables: Vec<ZoneTable>,
    pub capabilities: Vec<(String, String, String)>,
    /// Optional WIR1 v12 per-field `TypeSpec` schemas parallel to `data_stores`
    /// and each store's `fields`, used for exact schema validation on B06
    /// `actor_deliver_store_update`. Empty in WIR1 v1..v11.
    pub store_field_types: Vec<Vec<TypeSpec>>,
}

/// Checked runtime value schema encoded on `OperationSpec` in `WIR1` v5.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeSpec {
    /// Tag 0: Unconstrained JSON value (still subject to JSON parse limits).
    Any,
    /// Tag 1: Null / unit (`Value::Null`).
    Null,
    /// Tag 2: Boolean (`Value::Bool`).
    Bool,
    /// Tag 3: Finite JSON number (`Value::Num`).
    Number,
    /// Tag 4: Finite integer JSON number (`Value::Num` with zero fractional part).
    Int,
    /// Tag 5: UTF-8 text string (`Value::Text`).
    Text,
    /// Tag 6: Named scalar validated via `Program.scalars`.
    Scalar(String),
    /// Tag 7: Homogeneous list.
    List(Box<TypeSpec>),
    /// Tag 8: Optional value (`Null` or inner).
    Option(Box<TypeSpec>),
    /// Tag 9: Closed record with exact field set.
    Record(Vec<(String, TypeSpec)>),
    /// Tag 10: Partial record (`Patch<R>`) where every present key must exist in `fields`.
    Patch(Vec<(String, TypeSpec)>),
    /// Tag 11: Tagged union `{"tag": "<name>", "value": <payload>}`.
    Union(Vec<(String, TypeSpec)>),
    /// Tag 13: Uninhabited bottom type (`Never`) — rejects every value.
    Never,
    /// Tag 14: Reference to an entry in `Program::type_table` (WIR v9 shared DAG schemas).
    Ref(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationSpec {
    pub name: String,
    pub kind: u8,
    pub invalidates: Vec<(Vec<String>, Option<String>)>,
    pub output_type: Option<TypeSpec>,
    pub item_type: Option<TypeSpec>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DataStore {
    pub name: String,
    pub fields: Vec<(String, Value)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    pub name: String,
    pub params: Vec<String>,
    pub body: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Actor {
    pub name: String,
    pub reads: Vec<String>,
    pub uses: Vec<String>,
    pub state: Vec<(String, Value)>,
    pub scope_fields: Vec<(u32, Vec<(String, Value)>)>,
    pub derived: Vec<(String, Expr)>,
    pub resources: Vec<Resource>,
    pub resource_order: Vec<String>,
    pub interactions: Vec<Interaction>,
    pub actions: Vec<Action>,
    pub view: Vec<Node>,
    pub headless: bool,
    pub surfaces: Vec<(String, Vec<Node>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resource {
    pub name: String,
    pub operation: String,
    pub op_kind: u8,
    pub query: Option<String>,
    pub argument: Expr,
    pub when: Option<Expr>,
    pub watch: Option<Expr>,
    pub ready: Option<String>,
    pub family: Option<FamilyOptions>,
    pub cursor: Option<CursorOptions>,
    pub cache: Option<CacheOptions>,
    pub data_parents: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FamilyOptions {
    pub key: String,
    pub max_instances: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CursorOptions {
    pub revision: Option<String>,
    pub input: String,
    pub items: String,
    pub key: String,
    pub next: String,
    pub more: String,
    pub max_pages: u32,
    pub max_items: u32,
    pub max_bytes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheOptions {
    pub entries: u32,
    pub max_bytes: u32,
    pub stale_ms: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Interaction {
    pub name: String,
    pub action: String,
    pub accept: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub name: String,
    pub scope: Option<u32>,
    pub concurrency: u8,
    pub lifetime: u8,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchPattern {
    Named(String),
    Default,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatchArm<T> {
    pub pattern: MatchPattern,
    pub binding: Option<String>,
    pub body: T,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Add = 0,
    Sub = 1,
    Mul = 2,
    Div = 3,
    Eq = 4,
    Neq = 5,
    Lt = 6,
    Lte = 7,
    Gt = 8,
    Gte = 9,
    And = 10,
    Or = 11,
}

impl BinaryOp {
    pub fn from_u8(v: u8) -> Result<Self, i32> {
        match v {
            0 => Ok(Self::Add),
            1 => Ok(Self::Sub),
            2 => Ok(Self::Mul),
            3 => Ok(Self::Div),
            4 => Ok(Self::Eq),
            5 => Ok(Self::Neq),
            6 => Ok(Self::Lt),
            7 => Ok(Self::Lte),
            8 => Ok(Self::Gt),
            9 => Ok(Self::Gte),
            10 => Ok(Self::And),
            11 => Ok(Self::Or),
            _ => Err(ERR_INVALID_TAG),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Not = 0,
    Neg = 1,
}

impl UnaryOp {
    pub fn from_u8(v: u8) -> Result<Self, i32> {
        match v {
            0 => Ok(Self::Not),
            1 => Ok(Self::Neg),
            _ => Err(ERR_INVALID_TAG),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Literal(Value),
    SrcState {
        scope: Option<u32>,
        index: u32,
        name: String,
    },
    SrcLocal {
        name: String,
    },
    SrcResource {
        name: String,
        member: String,
    },
    SrcAction {
        name: String,
        member: String,
    },
    SrcData {
        store: String,
        field: String,
    },
    SrcInteraction {
        event: String,
    },
    Derived {
        index: u32,
        name: String,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        val: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        yes: Box<Expr>,
        no: Box<Expr>,
    },
    Length(Box<Expr>),
    Record(Vec<(String, Expr)>),
    List(Vec<Expr>),
    Field {
        base: Box<Expr>,
        name: String,
    },
    Call {
        name: String,
        args: Vec<Expr>,
    },
    UserCall {
        name: String,
        args: Vec<Expr>,
    },
    Let {
        bindings: Vec<(String, Expr)>,
        body: Box<Expr>,
    },
    Match {
        is_option: bool,
        value: Box<Expr>,
        arms: Vec<MatchArm<Expr>>,
    },
    Transform {
        name: String,
        items: Box<Expr>,
        binding: String,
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
        declaration: u32,
        key: Option<Box<Expr>>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Set {
        scope: Option<u32>,
        path: Vec<String>,
        value: Expr,
    },
    Update {
        scope: Option<u32>,
        path: Vec<String>,
        binding: String,
        current: Expr,
        value: Expr,
    },
    If {
        cond: Expr,
        yes: Vec<Stmt>,
        no: Vec<Stmt>,
    },
    Match {
        is_option: bool,
        value: Expr,
        arms: Vec<MatchArm<Vec<Stmt>>>,
    },
    For {
        binding: String,
        items: Expr,
        limit: u32,
        body: Vec<Stmt>,
    },
    Await {
        settled: bool,
        effect: u8,
        name: Option<String>,
        operation: String,
        argument: Expr,
    },
    Refresh {
        name: String,
    },
    Cancel {
        name: String,
    },
    CancelAction {
        name: String,
    },
    ResourceCommand {
        command: String,
        name: String,
        key: Option<Expr>,
    },
    Invalidate {
        query: String,
        input: String,
        result: String,
        predicate: Expr,
        targets: Vec<String>,
    },
    Invoke {
        capability: String,
        store: String,
        field: String,
        argument: Expr,
    },
    InvokeUpdate {
        capability: String,
        store: String,
        field: String,
        binding: String,
        current: Expr,
        value: Expr,
    },
    Emit {
        binding: String,
        target: Option<String>,
        argument: Expr,
        arguments: Vec<Expr>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldBinding {
    pub property: String,
    /// WIR v13 retains the nominal schema of a refined text control.
    pub scalar: Option<String>,
    pub path: Vec<String>,
    pub value: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EventBinding {
    pub action: String,
    pub arguments: Vec<Expr>,
    pub policy: Option<(Expr, Expr)>,
    pub activation: Option<(String, Expr)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Text {
        value: Expr,
    },
    Element {
        tag: String,
        attributes: Vec<(String, String)>,
        binding: Option<FieldBinding>,
        events: Vec<(String, EventBinding)>,
        dynamic: Vec<(String, Expr)>,
        children: Vec<Node>,
    },
    If {
        condition: Expr,
        yes: Vec<Node>,
        no: Vec<Node>,
    },
    Each {
        items: Expr,
        name: String,
        key: Expr,
        children: Vec<Node>,
    },
    Fragment {
        children: Vec<Node>,
    },
    Scope {
        name: String,
        instance: u32,
        reference_aliases: Vec<(Expr, Expr)>,
        children: Vec<Node>,
    },
    Slot {
        name: String,
        fallback: Vec<Node>,
    },
    Host {
        operation: String,
        argument: Expr,
        event: Box<EventBinding>,
        reference: Option<Box<Expr>>,
        attributes: Vec<(String, String)>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum EventPayload {
    None {
        mods: u8,
    },
    Input {
        value: String,
        checked: bool,
        number: Option<f64>,
    },
    Key {
        key: String,
        code: String,
        mods: u8,
        repeat: bool,
        composing: bool,
        value: String,
        time_stamp: f64,
    },
    Pointer {
        mods: u8,
        x: f64,
        y: f64,
        button: i32,
        buttons: u32,
        pointer_id: i32,
    },
    Toggle {
        open: bool,
    },
    Cancel {
        reason: String,
    },
    Json {
        json: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum EventInput {
    DomEvent {
        listener_id: u32,
        payload: EventPayload,
    },
    DragDrop {
        source_node_id: u32,
        target_node_id: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropValue {
    Value(String),
    Checked(bool),
    Disabled(bool),
    Hidden(bool),
    Inert(bool),
    ReadOnly(bool),
    Required(bool),
    Open(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatchOp {
    MountRoot {
        root_id: u32,
        actor_idx: u32,
        actor_name: String,
    },
    CreateElement {
        node_id: u32,
        tag: String,
        is_svg: bool,
    },
    CreateText {
        node_id: u32,
        text: String,
    },
    SetText {
        node_id: u32,
        text: String,
    },
    SetAttr {
        node_id: u32,
        name: String,
        value: String,
    },
    RemoveAttr {
        node_id: u32,
        name: String,
    },
    SetProp {
        node_id: u32,
        prop: PropValue,
    },
    SetEventListener {
        node_id: u32,
        event_name: String,
        listener_id: u32,
        policy_flags: u8,
    },
    InsertChild {
        parent_id: u32,
        child_id: u32,
        before_id: u32,
    },
    RemoveNode {
        node_id: u32,
    },
    SyncDialog {
        node_id: u32,
        open: bool,
        modal: bool,
    },
    SyncPopover {
        node_id: u32,
        open: bool,
    },
    FocusNode {
        node_id: u32,
        prevent_scroll: bool,
    },
    SyncHost {
        node_id: u32,
        operation: String,
        listener_id: u32,
        arg_json: String,
    },
    BindRoot {
        root_id: u32,
        actor_idx: u32,
        actor_name: String,
        expected_child_count: u32,
    },
    BindNode {
        node_id: u32,
        parent_id: u32,
        child_index: u32,
        kind: u8,
        tag: String,
        expected_child_count: u32,
    },
    MountSlotRoot {
        root_id: u32,
        actor_idx: u32,
        slot_id: String,
        actor_name: String,
    },
    BindSlotRoot {
        root_id: u32,
        actor_idx: u32,
        slot_id: String,
        actor_name: String,
        expected_child_count: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffectIntent {
    Fetch {
        effect_id: u32,
        actor_idx: u32,
        op_kind: u8,
        operation: String,
        body_json: String,
    },
    Cancel {
        effect_id: u32,
    },
    Timer {
        effect_id: u32,
        delay_ms: u32,
    },
    /// Outbound B06 data-store write relay intent.
    /// Encoded with `EFFECT_RELAY_STORE_TX = 0x06` when `tx_id > 0`, or legacy
    /// `EFFECT_RELAY_STORE = 0x04` when `tx_id == 0`.
    RelayStoreWrite {
        actor_idx: u32,
        tx_id: u32,
        capability: String,
        store: String,
        field: String,
        value_json: String,
    },
    /// Outbound B07 invalidation relay intent (wire tag `EFFECT_RELAY_INVALIDATE = 0x05`).
    RelayInvalidate {
        actor_idx: u32,
        operation: String,
        when_tag: Option<String>,
    },
}

/// Inbound B06 store-update delivery payload (`[store: str, field: str, relay_seq: u32, value_json: str]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreUpdateInput {
    pub store: String,
    pub field: String,
    pub relay_seq: u32,
    pub value_json: String,
}

/// Borrowed inbound B06 store-update delivery payload for zero-clone batch wire encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreUpdateRef<'a> {
    pub store: &'a str,
    pub field: &'a str,
    pub relay_seq: u32,
    pub value_json: &'a str,
}

/// Inbound B07 invalidation delivery payload (`[operation: str, relay_seq: u32, is_late: u8 (0|1)]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidationInput {
    pub operation: String,
    pub relay_seq: u32,
    pub is_late: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TelemetryStats {
    pub vdom_nodes_live: u32,
    pub patches_emitted: u32,
    pub effects_emitted: u32,
    pub active_effects: u32,
    pub actions_total: u32,
    pub renders_total: u32,
    pub state_commits_total: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseFrame {
    pub patches: Vec<PatchOp>,
    pub effects: Vec<EffectIntent>,
    pub telemetry: TelemetryStats,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsrChunk {
    pub actor_idx: u32,
    pub slot_id: String,
    pub actor_name: String,
    pub html: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsrResponseFrame {
    pub chunks: Vec<SsrChunk>,
    pub effects: Vec<EffectIntent>,
    pub telemetry: TelemetryStats,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SsrRouteOp {
    pub op_name: String,
    pub cfg_json: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SsrActorExternalOp {
    pub op_name: String,
    pub allowed_hosts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SsrContext {
    pub base_path: String,
    pub profile: String,
    pub assets: Vec<(String, String)>,
    pub route_ops: Vec<SsrRouteOp>,
    pub actor_external_ops: Vec<Vec<SsrActorExternalOp>>,
    pub actor_route_ops: Vec<Vec<SsrRouteOp>>,
}

impl SsrContext {
    pub const fn new() -> Self {
        Self {
            base_path: String::new(),
            profile: String::new(),
            assets: Vec::new(),
            route_ops: Vec::new(),
            actor_external_ops: Vec::new(),
            actor_route_ops: Vec::new(),
        }
    }
}

pub struct Decoder<'a> {
    bytes: &'a [u8],
    pos: usize,
    string_table: Option<Vec<String>>,
}

impl<'a> Decoder<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            string_table: None,
        }
    }

    pub fn finish(self) -> Result<(), i32> {
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(ERR_TRAILING_BYTES)
        }
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    pub fn read_u8(&mut self) -> Result<u8, i32> {
        let Some(&b) = self.bytes.get(self.pos) else {
            return Err(ERR_TRUNCATED);
        };
        self.pos += 1;
        Ok(b)
    }

    pub fn read_bool(&mut self) -> Result<bool, i32> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub fn read_u16(&mut self) -> Result<u16, i32> {
        let end = self.pos.checked_add(2).ok_or(ERR_TRUNCATED)?;
        let slice = self.bytes.get(self.pos..end).ok_or(ERR_TRUNCATED)?;
        let arr: [u8; 2] = slice.try_into().map_err(|_| ERR_TRUNCATED)?;
        self.pos = end;
        Ok(u16::from_le_bytes(arr))
    }

    pub fn read_u32(&mut self) -> Result<u32, i32> {
        let end = self.pos.checked_add(4).ok_or(ERR_TRUNCATED)?;
        let slice = self.bytes.get(self.pos..end).ok_or(ERR_TRUNCATED)?;
        let arr: [u8; 4] = slice.try_into().map_err(|_| ERR_TRUNCATED)?;
        self.pos = end;
        Ok(u32::from_le_bytes(arr))
    }

    pub fn read_i32(&mut self) -> Result<i32, i32> {
        let end = self.pos.checked_add(4).ok_or(ERR_TRUNCATED)?;
        let slice = self.bytes.get(self.pos..end).ok_or(ERR_TRUNCATED)?;
        let arr: [u8; 4] = slice.try_into().map_err(|_| ERR_TRUNCATED)?;
        self.pos = end;
        Ok(i32::from_le_bytes(arr))
    }

    pub fn read_i64(&mut self) -> Result<i64, i32> {
        let end = self.pos.checked_add(8).ok_or(ERR_TRUNCATED)?;
        let slice = self.bytes.get(self.pos..end).ok_or(ERR_TRUNCATED)?;
        let arr: [u8; 8] = slice.try_into().map_err(|_| ERR_TRUNCATED)?;
        self.pos = end;
        Ok(i64::from_le_bytes(arr))
    }

    pub fn read_f64(&mut self) -> Result<f64, i32> {
        let end = self.pos.checked_add(8).ok_or(ERR_TRUNCATED)?;
        let slice = self.bytes.get(self.pos..end).ok_or(ERR_TRUNCATED)?;
        let arr: [u8; 8] = slice.try_into().map_err(|_| ERR_TRUNCATED)?;
        self.pos = end;
        let v = f64::from_le_bytes(arr);
        if !v.is_finite() {
            return Err(ERR_INVALID_TAG);
        }
        Ok(v)
    }

    pub fn read_count(&mut self, max: usize) -> Result<usize, i32> {
        let n = usize::try_from(self.read_u32()?).map_err(|_| ERR_LIMIT_EXCEEDED)?;
        if n > max {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        Ok(n)
    }

    pub fn read_inline_str(&mut self) -> Result<String, i32> {
        self.read_value_str(ValueProfile::Bounded)
    }

    fn read_bounded_str(&mut self, max_bytes: usize) -> Result<String, i32> {
        let len = usize::try_from(self.read_u32()?).map_err(|_| ERR_LIMIT_EXCEEDED)?;
        if len > max_bytes {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        if len > self.remaining() {
            return Err(ERR_TRUNCATED);
        }
        let end = self.pos.checked_add(len).ok_or(ERR_TRUNCATED)?;
        let slice = self.bytes.get(self.pos..end).ok_or(ERR_TRUNCATED)?;
        let s = std::str::from_utf8(slice).map_err(|_| ERR_INVALID_TAG)?;
        self.pos = end;
        Ok(s.to_owned())
    }

    fn read_value_str(&mut self, profile: ValueProfile) -> Result<String, i32> {
        self.read_bounded_str(profile.limit(MAX_STR_BYTES))
    }

    pub fn read_str(&mut self) -> Result<String, i32> {
        if self.string_table.is_some() {
            let idx = usize::try_from(self.read_u32()?).map_err(|_| ERR_INVALID_TAG)?;
            let table = self.string_table.as_ref().expect("checked");
            return table.get(idx).cloned().ok_or(ERR_INVALID_TAG);
        }
        self.read_inline_str()
    }

    pub fn read_opt<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, i32>,
    ) -> Result<Option<T>, i32> {
        if self.read_bool()? {
            Ok(Some(f(self)?))
        } else {
            Ok(None)
        }
    }

    pub fn read_vec<T>(
        &mut self,
        max: usize,
        mut f: impl FnMut(&mut Self) -> Result<T, i32>,
    ) -> Result<Vec<T>, i32> {
        let len = self.read_count(max)?;
        let mut out = Vec::with_capacity(len.min(self.remaining()));
        for _ in 0..len {
            out.push(f(self)?);
        }
        Ok(out)
    }

    pub fn read_scalar(&mut self, version: u32) -> Result<ScalarSpec, i32> {
        match self.read_u8()? {
            0 => Ok(ScalarSpec::Json),
            1 => {
                let max_utf8_bytes = self.read_u32()?;
                let max_utf16_units = self.read_opt(Self::read_u32)?;
                if max_utf8_bytes == 0
                    || max_utf8_bytes > 10_000_000
                    || max_utf16_units.is_some_and(|u| u == 0 || u > 10_000_000)
                {
                    return Err(ERR_INVALID_TAG);
                }
                Ok(ScalarSpec::Text {
                    max_utf8_bytes,
                    max_utf16_units,
                })
            }
            2 => {
                let bits = self.read_u8()?;
                let signed = self.read_bool()?;
                if !matches!(bits, 8 | 16 | 32 | 64) {
                    return Err(ERR_INVALID_TAG);
                }
                Ok(ScalarSpec::Integer { bits, signed })
            }
            3 => {
                let precision = self.read_u16()?;
                let scale = self.read_u16()?;
                if precision == 0 || precision > 1000 || scale > precision {
                    return Err(ERR_INVALID_TAG);
                }
                Ok(ScalarSpec::Decimal { precision, scale })
            }
            4 => Ok(ScalarSpec::Date),
            5 => Ok(ScalarSpec::Instant),
            6 => Ok(ScalarSpec::Uuid),
            7 => Ok(ScalarSpec::Enum {
                values: self.read_vec(MAX_VEC_LEN, Self::read_str)?,
            }),
            8 if version >= WIR_FORMATTING_VERSION => Ok(ScalarSpec::CurrencyCode),
            9 if version >= WIR_FORMATTING_VERSION => Ok(ScalarSpec::Zone {
                names: self.read_vec(MAX_VEC_LEN, Self::read_str)?,
            }),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub fn read_type_spec(&mut self, depth: usize) -> Result<TypeSpec, i32> {
        if depth > MAX_AST_DEPTH {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        let next = depth + 1;
        match self.read_u8()? {
            0 => Ok(TypeSpec::Any),
            1 => Ok(TypeSpec::Null),
            2 => Ok(TypeSpec::Bool),
            3 => Ok(TypeSpec::Number),
            4 => Ok(TypeSpec::Int),
            5 => Ok(TypeSpec::Text),
            6 => Ok(TypeSpec::Scalar(self.read_str()?)),
            7 => Ok(TypeSpec::List(Box::new(self.read_type_spec(next)?))),
            8 => Ok(TypeSpec::Option(Box::new(self.read_type_spec(next)?))),
            9 => Ok(TypeSpec::Record(self.read_vec(MAX_VEC_LEN, |d| {
                let k = d.read_str()?;
                let t = d.read_type_spec(next)?;
                Ok((k, t))
            })?)),
            10 => Ok(TypeSpec::Patch(self.read_vec(MAX_VEC_LEN, |d| {
                let k = d.read_str()?;
                let t = d.read_type_spec(next)?;
                Ok((k, t))
            })?)),
            11 => Ok(TypeSpec::Union(self.read_vec(MAX_VEC_LEN, |d| {
                let tag = d.read_str()?;
                let t = d.read_type_spec(next)?;
                Ok((tag, t))
            })?)),
            // Tag 12 (former built-in Document/DocumentValue/DocText) is retired and fails closed.
            13 => Ok(TypeSpec::Never),
            14 => Ok(TypeSpec::Ref(self.read_u32()?)),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub fn read_value(&mut self, depth: usize) -> Result<Value, i32> {
        if depth > MAX_AST_DEPTH {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        match self.read_u8()? {
            0 => Ok(Value::Null),
            1 => Ok(Value::Bool(self.read_bool()?)),
            2 => Ok(Value::Num(self.read_f64()?)),
            3 => Ok(Value::Text(self.read_str()?)),
            4 => Ok(Value::list(
                self.read_vec(MAX_VEC_LEN, |d| d.read_value(depth + 1))?,
            )),
            5 => Ok(Value::record(self.read_vec(MAX_VEC_LEN, |d| {
                let k = d.read_str()?;
                let v = d.read_value(depth + 1)?;
                Ok((k, v))
            })?)),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    fn read_match_arm<T>(
        &mut self,
        mut f: impl FnMut(&mut Self) -> Result<T, i32>,
    ) -> Result<MatchArm<T>, i32> {
        let is_default = self.read_bool()?;
        let pattern = if is_default {
            MatchPattern::Default
        } else {
            MatchPattern::Named(self.read_str()?)
        };
        let binding = self.read_opt(Self::read_str)?;
        let body = f(self)?;
        Ok(MatchArm {
            pattern,
            binding,
            body,
        })
    }

    pub fn read_expr(&mut self, depth: usize) -> Result<Expr, i32> {
        if depth > MAX_AST_DEPTH {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        let next = depth + 1;
        match self.read_u8()? {
            0 => Ok(Expr::Literal(self.read_value(next)?)),
            1 => Ok(Expr::SrcState {
                scope: self.read_opt(Self::read_u32)?,
                index: self.read_u32()?,
                name: self.read_str()?,
            }),
            2 => Ok(Expr::SrcLocal {
                name: self.read_str()?,
            }),
            3 => Ok(Expr::SrcResource {
                name: self.read_str()?,
                member: self.read_str()?,
            }),
            4 => Ok(Expr::SrcAction {
                name: self.read_str()?,
                member: self.read_str()?,
            }),
            5 => Ok(Expr::SrcData {
                store: self.read_str()?,
                field: self.read_str()?,
            }),
            6 => Ok(Expr::SrcInteraction {
                event: self.read_str()?,
            }),
            7 => Ok(Expr::Derived {
                index: self.read_u32()?,
                name: self.read_str()?,
            }),
            8 => Ok(Expr::Binary {
                op: BinaryOp::from_u8(self.read_u8()?)?,
                lhs: Box::new(self.read_expr(next)?),
                rhs: Box::new(self.read_expr(next)?),
            }),
            9 => Ok(Expr::Unary {
                op: UnaryOp::from_u8(self.read_u8()?)?,
                val: Box::new(self.read_expr(next)?),
            }),
            10 => Ok(Expr::If {
                cond: Box::new(self.read_expr(next)?),
                yes: Box::new(self.read_expr(next)?),
                no: Box::new(self.read_expr(next)?),
            }),
            11 => Ok(Expr::Length(Box::new(self.read_expr(next)?))),
            12 => Ok(Expr::Record(self.read_vec(MAX_VEC_LEN, |d| {
                let k = d.read_str()?;
                let v = d.read_expr(next)?;
                Ok((k, v))
            })?)),
            13 => Ok(Expr::List(
                self.read_vec(MAX_VEC_LEN, |d| d.read_expr(next))?,
            )),
            14 => Ok(Expr::Field {
                base: Box::new(self.read_expr(next)?),
                name: self.read_str()?,
            }),
            15 => Ok(Expr::Call {
                name: self.read_str()?,
                args: self.read_vec(MAX_VEC_LEN, |d| d.read_expr(next))?,
            }),
            16 => Ok(Expr::UserCall {
                name: self.read_str()?,
                args: self.read_vec(MAX_VEC_LEN, |d| d.read_expr(next))?,
            }),
            17 => Ok(Expr::Let {
                bindings: self.read_vec(MAX_VEC_LEN, |d| {
                    let n = d.read_str()?;
                    let v = d.read_expr(next)?;
                    Ok((n, v))
                })?,
                body: Box::new(self.read_expr(next)?),
            }),
            18 => Ok(Expr::Match {
                is_option: self.read_bool()?,
                value: Box::new(self.read_expr(next)?),
                arms: self.read_vec(MAX_VEC_LEN, |d| d.read_match_arm(|d2| d2.read_expr(next)))?,
            }),
            19 => Ok(Expr::Transform {
                name: self.read_str()?,
                items: Box::new(self.read_expr(next)?),
                binding: self.read_str()?,
                body: Box::new(self.read_expr(next)?),
            }),
            20 => Ok(Expr::PairTransform {
                name: self.read_str()?,
                items: Box::new(self.read_expr(next)?),
                other: self.read_opt(|d| d.read_expr(next).map(Box::new))?,
                first: self.read_str()?,
                second: self.read_str()?,
                body: Box::new(self.read_expr(next)?),
            }),
            21 => Ok(Expr::Fold {
                items: Box::new(self.read_expr(next)?),
                initial: Box::new(self.read_expr(next)?),
                accumulator: self.read_str()?,
                binding: self.read_str()?,
                body: Box::new(self.read_expr(next)?),
            }),
            22 => Ok(Expr::Reference {
                owner: self.read_opt(|d| d.read_expr(next).map(Box::new))?,
                declaration: self.read_u32()?,
                key: self.read_opt(|d| d.read_expr(next).map(Box::new))?,
            }),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub fn read_stmt(&mut self, depth: usize) -> Result<Stmt, i32> {
        if depth > MAX_AST_DEPTH {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        let next = depth + 1;
        match self.read_u8()? {
            0 => Ok(Stmt::Set {
                scope: self.read_opt(Self::read_u32)?,
                path: self.read_vec(MAX_VEC_LEN, Self::read_str)?,
                value: self.read_expr(next)?,
            }),
            1 => Ok(Stmt::Update {
                scope: self.read_opt(Self::read_u32)?,
                path: self.read_vec(MAX_VEC_LEN, Self::read_str)?,
                binding: self.read_str()?,
                current: self.read_expr(next)?,
                value: self.read_expr(next)?,
            }),
            2 => Ok(Stmt::If {
                cond: self.read_expr(next)?,
                yes: self.read_vec(MAX_VEC_LEN, |d| d.read_stmt(next))?,
                no: self.read_vec(MAX_VEC_LEN, |d| d.read_stmt(next))?,
            }),
            3 => Ok(Stmt::Match {
                is_option: self.read_bool()?,
                value: self.read_expr(next)?,
                arms: self.read_vec(MAX_VEC_LEN, |d| {
                    d.read_match_arm(|d2| d2.read_vec(MAX_VEC_LEN, |d3| d3.read_stmt(next)))
                })?,
            }),
            4 => Ok(Stmt::For {
                binding: self.read_str()?,
                items: self.read_expr(next)?,
                limit: self.read_u32()?,
                body: self.read_vec(MAX_VEC_LEN, |d| d.read_stmt(next))?,
            }),
            5 => Ok(Stmt::Await {
                settled: self.read_bool()?,
                effect: self.read_u8()?,
                name: self.read_opt(Self::read_str)?,
                operation: self.read_str()?,
                argument: self.read_expr(next)?,
            }),
            6 => Ok(Stmt::Refresh {
                name: self.read_str()?,
            }),
            7 => Ok(Stmt::Cancel {
                name: self.read_str()?,
            }),
            8 => Ok(Stmt::CancelAction {
                name: self.read_str()?,
            }),
            9 => Ok(Stmt::ResourceCommand {
                command: self.read_str()?,
                name: self.read_str()?,
                key: self.read_opt(|d| d.read_expr(next))?,
            }),
            10 => Ok(Stmt::Invalidate {
                query: self.read_str()?,
                input: self.read_str()?,
                result: self.read_str()?,
                predicate: self.read_expr(next)?,
                targets: self.read_vec(MAX_VEC_LEN, Self::read_str)?,
            }),
            11 => Ok(Stmt::Invoke {
                capability: self.read_str()?,
                store: self.read_str()?,
                field: self.read_str()?,
                argument: self.read_expr(next)?,
            }),
            12 => Ok(Stmt::InvokeUpdate {
                capability: self.read_str()?,
                store: self.read_str()?,
                field: self.read_str()?,
                binding: self.read_str()?,
                current: self.read_expr(next)?,
                value: self.read_expr(next)?,
            }),
            13 => Ok(Stmt::Emit {
                binding: self.read_str()?,
                target: self.read_opt(Self::read_str)?,
                argument: self.read_expr(next)?,
                arguments: self.read_vec(MAX_VEC_LEN, |d| d.read_expr(next))?,
            }),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    fn read_event_binding(&mut self, depth: usize, version: u32) -> Result<EventBinding, i32> {
        let action = self.read_str()?;
        let arguments = self.read_vec(MAX_VEC_LEN, |d| d.read_expr(depth))?;
        let policy = self.read_opt(|d| {
            let prevent = d.read_expr(depth)?;
            let stop = d.read_expr(depth)?;
            Ok((prevent, stop))
        })?;
        let activation = if version >= WIR_VERSION_V3 {
            self.read_opt(|d| {
                let operation = d.read_str()?;
                let argument = d.read_expr(depth)?;
                Ok((operation, argument))
            })?
        } else {
            None
        };
        Ok(EventBinding {
            action,
            arguments,
            policy,
            activation,
        })
    }

    pub fn read_node(&mut self, depth: usize, version: u32) -> Result<Node, i32> {
        if depth > MAX_AST_DEPTH {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        let next = depth + 1;
        match self.read_u8()? {
            0 => Ok(Node::Text {
                value: self.read_expr(next)?,
            }),
            1 => Ok(Node::Element {
                tag: self.read_str()?,
                attributes: self.read_vec(MAX_VEC_LEN, |d| Ok((d.read_str()?, d.read_str()?)))?,
                binding: self.read_opt(|d| {
                    Ok(FieldBinding {
                        property: d.read_str()?,
                        scalar: if version >= WIR_FORMATTING_VERSION {
                            d.read_opt(Self::read_str)?
                        } else {
                            None
                        },
                        path: d.read_vec(MAX_VEC_LEN, Self::read_str)?,
                        value: d.read_expr(next)?,
                    })
                })?,
                events: self.read_vec(MAX_VEC_LEN, |d| {
                    let ev = d.read_str()?;
                    let b = d.read_event_binding(next, version)?;
                    Ok((ev, b))
                })?,
                dynamic: self.read_vec(MAX_VEC_LEN, |d| {
                    let name = d.read_str()?;
                    let e = d.read_expr(next)?;
                    Ok((name, e))
                })?,
                children: self.read_vec(MAX_VEC_LEN, |d| d.read_node(next, version))?,
            }),
            2 => Ok(Node::If {
                condition: self.read_expr(next)?,
                yes: self.read_vec(MAX_VEC_LEN, |d| d.read_node(next, version))?,
                no: self.read_vec(MAX_VEC_LEN, |d| d.read_node(next, version))?,
            }),
            3 => Ok(Node::Each {
                items: self.read_expr(next)?,
                name: self.read_str()?,
                key: self.read_expr(next)?,
                children: self.read_vec(MAX_VEC_LEN, |d| d.read_node(next, version))?,
            }),
            4 => Ok(Node::Fragment {
                children: self.read_vec(MAX_VEC_LEN, |d| d.read_node(next, version))?,
            }),
            5 => {
                let name = self.read_str()?;
                let instance = self.read_u32()?;
                let reference_aliases = if version >= WIR_VERSION_V2 {
                    self.read_vec(MAX_VEC_LEN, |d| {
                        Ok((d.read_expr(next)?, d.read_expr(next)?))
                    })?
                } else {
                    Vec::new()
                };
                let children = self.read_vec(MAX_VEC_LEN, |d| d.read_node(next, version))?;
                Ok(Node::Scope {
                    name,
                    instance,
                    reference_aliases,
                    children,
                })
            }
            6 => Ok(Node::Slot {
                name: self.read_str()?,
                fallback: self.read_vec(MAX_VEC_LEN, |d| d.read_node(next, version))?,
            }),
            7 => {
                let operation = self.read_str()?;
                let argument = self.read_expr(next)?;
                let event = Box::new(self.read_event_binding(next, version)?);
                let reference = if version >= WIR_VERSION_V2 {
                    self.read_opt(|d| Ok(Box::new(d.read_expr(next)?)))?
                } else {
                    None
                };
                let attributes =
                    self.read_vec(MAX_VEC_LEN, |d| Ok((d.read_str()?, d.read_str()?)))?;
                Ok(Node::Host {
                    operation,
                    argument,
                    event,
                    reference,
                    attributes,
                })
            }
            _ => Err(ERR_INVALID_TAG),
        }
    }
}

pub fn decode_program(bytes: &[u8]) -> Result<Program, i32> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let mut d = Decoder::new(bytes);
    let m0 = d.read_u8()?;
    let m1 = d.read_u8()?;
    let m2 = d.read_u8()?;
    let m3 = d.read_u8()?;
    if [m0, m1, m2, m3] != WIR_MAGIC {
        return Err(ERR_BAD_MAGIC);
    }
    let version = d.read_u32()?;
    if !(WIR_VERSION_V1..=WIR_FORMATTING_VERSION).contains(&version) {
        return Err(ERR_BAD_MAGIC);
    }
    let value_profile = if version == WIR_VERSION_V6
        || version == WIR_PROFILE_VERSION
        || version >= WIR_CONV_VERSION
    {
        match d.read_u8()? {
            0 => ValueProfile::Bounded,
            1 => ValueProfile::Complete,
            _ => return Err(ERR_INVALID_TAG),
        }
    } else {
        ValueProfile::Bounded
    };
    if version >= WIR_VERSION_V4 {
        let count = d.read_count(MAX_STRING_TABLE_LEN)?;
        let mut table = Vec::with_capacity(count.min(d.remaining() / 4));
        for _ in 0..count {
            table.push(d.read_inline_str()?);
        }
        d.string_table = Some(table);
    }

    let scalars = d.read_vec(MAX_VEC_LEN, |d| {
        Ok((d.read_str()?, d.read_scalar(version)?))
    })?;
    let operations = d.read_vec(MAX_VEC_LEN, |d| {
        let name = d.read_str()?;
        let kind = d.read_u8()?;
        let invalidates = d.read_vec(MAX_VEC_LEN, |d2| {
            Ok((
                d2.read_vec(MAX_VEC_LEN, Decoder::read_str)?,
                d2.read_opt(Decoder::read_str)?,
            ))
        })?;
        let output_type = if version >= WIR_VERSION_V5 {
            d.read_opt(|d2| d2.read_type_spec(0))?
        } else {
            None
        };
        let item_type = if version >= WIR_VERSION_V5 {
            d.read_opt(|d2| d2.read_type_spec(0))?
        } else {
            None
        };
        Ok(OperationSpec {
            name,
            kind,
            invalidates,
            output_type,
            item_type,
        })
    })?;
    let data_stores = d.read_vec(MAX_VEC_LEN, |d| {
        Ok(DataStore {
            name: d.read_str()?,
            fields: d.read_vec(MAX_VEC_LEN, |d2| Ok((d2.read_str()?, d2.read_value(0)?)))?,
        })
    })?;
    let functions = d.read_vec(MAX_VEC_LEN, |d| {
        Ok(Function {
            name: d.read_str()?,
            params: d.read_vec(MAX_VEC_LEN, Decoder::read_str)?,
            body: d.read_expr(0)?,
        })
    })?;
    let mut actors = d.read_vec(MAX_VEC_LEN, |d| {
        let name = d.read_str()?;
        let reads = d.read_vec(MAX_VEC_LEN, Decoder::read_str)?;
        let uses = d.read_vec(MAX_VEC_LEN, Decoder::read_str)?;
        let state = d.read_vec(MAX_VEC_LEN, |d2| Ok((d2.read_str()?, d2.read_value(0)?)))?;
        let scope_fields = d.read_vec(MAX_VEC_LEN, |d2| {
            let use_id = d2.read_u32()?;
            let fields = d2.read_vec(MAX_VEC_LEN, |d3| Ok((d3.read_str()?, d3.read_value(0)?)))?;
            Ok((use_id, fields))
        })?;
        let derived = d.read_vec(MAX_VEC_LEN, |d2| Ok((d2.read_str()?, d2.read_expr(0)?)))?;
        let resources = d.read_vec(MAX_VEC_LEN, |d2| {
            Ok(Resource {
                name: d2.read_str()?,
                operation: d2.read_str()?,
                op_kind: d2.read_u8()?,
                query: d2.read_opt(Decoder::read_str)?,
                argument: d2.read_expr(0)?,
                when: d2.read_opt(|d3| d3.read_expr(0))?,
                watch: d2.read_opt(|d3| d3.read_expr(0))?,
                ready: d2.read_opt(Decoder::read_str)?,
                family: d2.read_opt(|d3| {
                    Ok(FamilyOptions {
                        key: d3.read_str()?,
                        max_instances: d3.read_u32()?,
                    })
                })?,
                cursor: d2.read_opt(|d3| {
                    Ok(CursorOptions {
                        revision: d3.read_opt(Decoder::read_str)?,
                        input: d3.read_str()?,
                        items: d3.read_str()?,
                        key: d3.read_str()?,
                        next: d3.read_str()?,
                        more: d3.read_str()?,
                        max_pages: d3.read_u32()?,
                        max_items: d3.read_u32()?,
                        max_bytes: d3.read_u32()?,
                    })
                })?,
                cache: d2.read_opt(|d3| {
                    Ok(CacheOptions {
                        entries: d3.read_u32()?,
                        max_bytes: d3.read_u32()?,
                        stale_ms: d3.read_u32()?,
                    })
                })?,
                data_parents: d2.read_vec(MAX_VEC_LEN, Decoder::read_str)?,
            })
        })?;
        let resource_order = d.read_vec(MAX_VEC_LEN, Decoder::read_str)?;
        let interactions = d.read_vec(MAX_VEC_LEN, |d2| {
            Ok(Interaction {
                name: d2.read_str()?,
                action: d2.read_str()?,
                accept: d2.read_expr(0)?,
            })
        })?;
        let actions = d.read_vec(MAX_VEC_LEN, |d2| {
            Ok(Action {
                name: d2.read_str()?,
                scope: d2.read_opt(Decoder::read_u32)?,
                concurrency: d2.read_u8()?,
                lifetime: d2.read_u8()?,
                params: d2.read_vec(MAX_VEC_LEN, Decoder::read_str)?,
                body: d2.read_vec(MAX_VEC_LEN, |d3| d3.read_stmt(0))?,
            })
        })?;
        let view = d.read_vec(MAX_VEC_LEN, |d2| d2.read_node(0, version))?;
        Ok(Actor {
            name,
            reads,
            uses,
            state,
            scope_fields,
            derived,
            resources,
            resource_order,
            interactions,
            actions,
            view,
            headless: false,
            surfaces: Vec::new(),
        })
    })?;
    if actors.len() >= crate::vdom::FIRST_VDOM_NODE_ID as usize {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let style_params = if version >= WIR_VERSION {
        d.read_vec(MAX_VEC_LEN, |d2| {
            let name = d2.read_str()?;
            let unit = d2.read_str()?;
            let min = d2.read_f64()?;
            let max = d2.read_f64()?;
            validate_style_param(&name, &unit, min, max)?;
            Ok(StyleParam {
                name,
                unit,
                min,
                max,
            })
        })?
    } else if version >= WIR_VERSION_V2 {
        d.read_vec(MAX_VEC_LEN, |d2| {
            let name = d2.read_str()?;
            let unit = d2.read_str()?;
            let min = 0.0;
            let max = 1_000_000.0;
            validate_style_param(&name, &unit, min, max)?;
            Ok(StyleParam {
                name,
                unit,
                min,
                max,
            })
        })?
    } else {
        Vec::new()
    };

    let (type_table, zone_tables) = if version >= WIR_CONV_VERSION {
        let type_table = d.read_vec(MAX_VEC_LEN, |d2| d2.read_type_spec(0))?;
        let zone_start_utc = d.read_i64()?;
        let zone_end_utc = d.read_i64()?;
        let mut total_transitions: usize = 0;
        let zone_tables = d.read_vec(MAX_VEC_LEN, |d2| {
            let name = d2.read_str()?;
            let initial_offset = d2.read_i32()?;
            if !(-86_400..=86_400).contains(&initial_offset) {
                return Err(ERR_INVALID_TAG);
            }
            let t_len = d2.read_count(MAX_VEC_LEN)?;
            total_transitions = total_transitions
                .checked_add(t_len)
                .ok_or(ERR_LIMIT_EXCEEDED)?;
            if total_transitions > MAX_TOTAL_ZONE_TRANSITIONS {
                return Err(ERR_LIMIT_EXCEEDED);
            }
            let mut transitions = Vec::with_capacity(t_len.min(d2.remaining() / 12));
            for _ in 0..t_len {
                let at = d2.read_i64()?;
                let offset = d2.read_i32()?;
                if !(-86_400..=86_400).contains(&offset) {
                    return Err(ERR_INVALID_TAG);
                }
                transitions.push(ZoneTransition { at, offset });
            }
            for pair in transitions.windows(2) {
                if pair[1].at <= pair[0].at {
                    return Err(ERR_INVALID_TAG);
                }
            }
            Ok(ZoneTable {
                name,
                start_utc: zone_start_utc,
                end_utc: zone_end_utc,
                initial_offset,
                transitions,
            })
        })?;
        if !zone_tables.is_empty() && zone_start_utc >= zone_end_utc {
            return Err(ERR_INVALID_TAG);
        }
        (type_table, zone_tables)
    } else {
        (Vec::new(), Vec::new())
    };

    let capabilities = if version >= WIR_CAP_TABLE_VERSION {
        d.read_vec(MAX_VEC_LEN, |d2| {
            Ok((d2.read_str()?, d2.read_str()?, d2.read_str()?))
        })?
    } else {
        Vec::new()
    };

    if version >= WIR_LAYOUT_VERSION {
        let layout_len = d.read_count(MAX_VEC_LEN)?;
        if layout_len != actors.len() {
            return Err(ERR_INVALID_TAG);
        }
        let mut seen_slots = std::collections::BTreeSet::new();
        let mut total_surfaces: usize = 0;
        let mut total_roots: usize = 0;
        let max_roots = crate::vdom::FIRST_VDOM_NODE_ID as usize;
        for (actor_idx, actor) in actors.iter_mut().enumerate() {
            let headless = d.read_bool()?;
            let surfaces = d.read_vec(MAX_ACTOR_SURFACES, |d2| {
                let slot_name = d2.read_str()?;
                let nodes = d2.read_vec(MAX_VEC_LEN, |d3| d3.read_node(0, version))?;
                Ok((slot_name, nodes))
            })?;
            if headless
                && (!actor.view.is_empty()
                    || !surfaces.is_empty()
                    || !actor.interactions.is_empty())
            {
                return Err(ERR_INVALID_TAG);
            }
            if !actor.view.is_empty() && !surfaces.is_empty() {
                return Err(ERR_INVALID_TAG);
            }
            if !headless && surfaces.is_empty() && !seen_slots.insert(format!("a{actor_idx}")) {
                return Err(ERR_INVALID_TAG);
            }
            for (slot_name, _) in &surfaces {
                if !is_valid_slot_name(slot_name) || !seen_slots.insert(slot_name.clone()) {
                    return Err(ERR_INVALID_TAG);
                }
            }
            total_surfaces = total_surfaces
                .checked_add(surfaces.len())
                .ok_or(ERR_LIMIT_EXCEEDED)?;
            if total_surfaces >= max_roots {
                return Err(ERR_LIMIT_EXCEEDED);
            }
            if !headless {
                if surfaces.is_empty() {
                    if actor_idx.saturating_add(1) >= max_roots {
                        return Err(ERR_LIMIT_EXCEEDED);
                    }
                    total_roots = total_roots.checked_add(1).ok_or(ERR_LIMIT_EXCEEDED)?;
                } else {
                    total_roots = total_roots
                        .checked_add(surfaces.len())
                        .ok_or(ERR_LIMIT_EXCEEDED)?;
                }
                if total_roots >= max_roots {
                    return Err(ERR_LIMIT_EXCEEDED);
                }
            }
            actor.headless = headless;
            actor.surfaces = surfaces;
        }
    }

    let store_field_types = if version >= WIR_STORE_SCHEMA_VERSION {
        let store_count = d.read_count(MAX_VEC_LEN)?;
        if store_count != data_stores.len() {
            return Err(ERR_INVALID_TAG);
        }
        let mut all_types = Vec::with_capacity(store_count);
        for ds in &data_stores {
            let field_count = d.read_count(MAX_VEC_LEN)?;
            if field_count != ds.fields.len() {
                return Err(ERR_INVALID_TAG);
            }
            let mut field_types = Vec::with_capacity(field_count);
            for _ in 0..field_count {
                field_types.push(d.read_type_spec(0)?);
            }
            all_types.push(field_types);
        }
        all_types
    } else {
        Vec::new()
    };

    validate_all_type_refs(&operations, &store_field_types, &type_table)?;

    d.finish()?;
    Ok(Program {
        value_profile,
        scalars,
        operations,
        data_stores,
        functions,
        actors,
        style_params,
        type_table,
        zone_tables,
        capabilities,
        store_field_types,
    })
}

/// Collects every `TypeSpec::Ref(target)` reachable directly within `ty` without
/// traversing through `type_table`. Iterative so it never overflows the call stack.
fn collect_direct_type_refs(ty: &TypeSpec, out: &mut Vec<usize>) {
    let mut stack = vec![ty];
    while let Some(node) = stack.pop() {
        match node {
            TypeSpec::Any
            | TypeSpec::Null
            | TypeSpec::Bool
            | TypeSpec::Number
            | TypeSpec::Int
            | TypeSpec::Text
            | TypeSpec::Scalar(_)
            | TypeSpec::Never => {}
            TypeSpec::List(inner) | TypeSpec::Option(inner) => stack.push(inner),
            TypeSpec::Record(fields) | TypeSpec::Patch(fields) | TypeSpec::Union(fields) => {
                for (_, fty) in fields {
                    stack.push(fty);
                }
            }
            TypeSpec::Ref(target) => out.push(*target as usize),
        }
    }
}

/// Validates every `TypeSpec::Ref` across `operations` and `type_table` in O(V + E):
/// - Rejects out-of-bounds references (including any `Ref` when `type_table` is empty in WIR < 9).
/// - Rejects all direct and indirect recursive cycles (through `Ref`, `List`, `Option`,
///   `Record`, `Patch`, or `Union`).
/// - Enforces the exact same `MAX_TYPE_REF_HOPS` (32) consecutive-reference bound as
///   runtime `resolve_type_ref`.
/// - Iterative traversal guarantees validation is strictly independent of `type_table`
///   entry ordering and never risks call-stack overflow.
fn validate_all_type_refs(
    operations: &[OperationSpec],
    store_field_types: &[Vec<TypeSpec>],
    type_table: &[TypeSpec],
) -> Result<(), i32> {
    // 0 = unvisited, 1 = visiting (on active DFS stack), 2 = verified acyclic.
    let mut state = vec![0u8; type_table.len()];
    // For verified entries: consecutive `TypeSpec::Ref` hops starting at this entry
    // (0 if `type_table[i]` is non-Ref, `1 + ref_hops[target]` if `Ref(target)`).
    let mut ref_hops = vec![0usize; type_table.len()];

    // Flat pool for direct outgoing ref targets of active DFS frames.
    let mut refs_pool: Vec<usize> = Vec::new();
    // Explicit DFS stack frames: (entry_idx, pool_begin, pool_cursor, pool_end).
    let mut stack: Vec<(usize, usize, usize, usize)> = Vec::new();

    for start in 0..type_table.len() {
        if state[start] == 2 {
            continue;
        }
        state[start] = 1;
        let begin = refs_pool.len();
        collect_direct_type_refs(&type_table[start], &mut refs_pool);
        let end = refs_pool.len();
        stack.push((start, begin, begin, end));

        while let Some(frame) = stack.last_mut() {
            if frame.2 < frame.3 {
                let target = refs_pool[frame.2];
                frame.2 += 1;
                match state.get(target).copied() {
                    Some(2) => {}
                    Some(1) => return Err(ERR_INVALID_TAG),
                    None => return Err(ERR_INVALID_TAG),
                    Some(0) => {
                        state[target] = 1;
                        let child_begin = refs_pool.len();
                        collect_direct_type_refs(&type_table[target], &mut refs_pool);
                        let child_end = refs_pool.len();
                        stack.push((target, child_begin, child_begin, child_end));
                    }
                    Some(_) => return Err(ERR_INVALID_TAG),
                }
            } else {
                let Some((idx, frame_begin, _, _)) = stack.pop() else {
                    break;
                };
                refs_pool.truncate(frame_begin);
                let hops = match &type_table[idx] {
                    TypeSpec::Ref(target) => {
                        let total = ref_hops[*target as usize].saturating_add(1);
                        if total > crate::value::MAX_TYPE_REF_HOPS {
                            return Err(ERR_INVALID_TAG);
                        }
                        total
                    }
                    _ => 0,
                };
                state[idx] = 2;
                ref_hops[idx] = hops;
            }
        }
    }

    // Check every `Ref` embedded inside non-Ref `type_table` entries against
    // `MAX_TYPE_REF_HOPS` (1 hop to reach target + target's trailing hops).
    refs_pool.clear();
    for entry in type_table {
        if !matches!(entry, TypeSpec::Ref(_)) {
            refs_pool.clear();
            collect_direct_type_refs(entry, &mut refs_pool);
            for &target in &refs_pool {
                if ref_hops[target].saturating_add(1) > crate::value::MAX_TYPE_REF_HOPS {
                    return Err(ERR_INVALID_TAG);
                }
            }
        }
    }

    for op in operations {
        if let Some(ty) = &op.output_type {
            validate_root_type_refs(ty, &ref_hops, &mut refs_pool)?;
        }
        if let Some(ty) = &op.item_type {
            validate_root_type_refs(ty, &ref_hops, &mut refs_pool)?;
        }
    }
    for store_types in store_field_types {
        for ty in store_types {
            validate_root_type_refs(ty, &ref_hops, &mut refs_pool)?;
        }
    }
    Ok(())
}

fn validate_root_type_refs(
    ty: &TypeSpec,
    ref_hops: &[usize],
    refs_buf: &mut Vec<usize>,
) -> Result<(), i32> {
    refs_buf.clear();
    collect_direct_type_refs(ty, refs_buf);
    for &target in refs_buf.iter() {
        let Some(&tail) = ref_hops.get(target) else {
            return Err(ERR_INVALID_TAG);
        };
        if tail.saturating_add(1) > crate::value::MAX_TYPE_REF_HOPS {
            return Err(ERR_INVALID_TAG);
        }
    }
    Ok(())
}

pub fn is_valid_slot_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_SLOT_NAME_BYTES {
        return false;
    }
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

fn validate_style_param(name: &str, unit: &str, min: f64, max: f64) -> Result<(), i32> {
    if !name.starts_with("--")
        || name.len() < 3
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || name.starts_with("--lab-")
        || name.starts_with("--ifc-")
    {
        return Err(ERR_INVALID_TAG);
    }
    if !matches!(unit, "px" | "%" | "rem" | "fr") {
        return Err(ERR_INVALID_TAG);
    }
    let min_floor = if unit == "fr" { 0.0 } else { -1_000_000.0 };
    if !min.is_finite() || !max.is_finite() || min > max || max > 1_000_000.0 || min < min_floor {
        return Err(ERR_INVALID_TAG);
    }
    Ok(())
}

pub fn decode_event_input(bytes: &[u8]) -> Result<EventInput, i32> {
    decode_event_input_with_profile(bytes, ValueProfile::Bounded)
}

pub(crate) fn decode_event_input_with_profile(
    bytes: &[u8],
    profile: ValueProfile,
) -> Result<EventInput, i32> {
    let mut d = Decoder::new(bytes);
    let event = match d.read_u8()? {
        0 => {
            let listener_id = d.read_u32()?;
            let payload = match d.read_u8()? {
                0 => EventPayload::None { mods: d.read_u8()? },
                1 => {
                    let value = d.read_value_str(profile)?;
                    let checked = d.read_bool()?;
                    let number = d.read_opt(Decoder::read_f64)?;
                    EventPayload::Input {
                        value,
                        checked,
                        number,
                    }
                }
                2 => {
                    let key = d.read_str()?;
                    let code = d.read_str()?;
                    let mods = d.read_u8()?;
                    let repeat = d.read_bool()?;
                    let composing = d.read_bool()?;
                    let value = d.read_value_str(profile)?;
                    let time_stamp = if d.remaining() >= 8 {
                        d.read_f64()?
                    } else {
                        0.0
                    };
                    EventPayload::Key {
                        key,
                        code,
                        mods,
                        repeat,
                        composing,
                        value,
                        time_stamp,
                    }
                }
                3 => EventPayload::Pointer {
                    mods: d.read_u8()?,
                    x: d.read_f64()?,
                    y: d.read_f64()?,
                    button: d.read_i32()?,
                    buttons: d.read_u32()?,
                    pointer_id: d.read_i32()?,
                },
                4 => EventPayload::Toggle {
                    open: d.read_bool()?,
                },
                5 => EventPayload::Cancel {
                    reason: d.read_str()?,
                },
                6 => EventPayload::Json {
                    json: d.read_value_str(profile)?,
                },
                _ => return Err(ERR_INVALID_TAG),
            };
            EventInput::DomEvent {
                listener_id,
                payload,
            }
        }
        1 => EventInput::DragDrop {
            source_node_id: d.read_u32()?,
            target_node_id: d.read_u32()?,
        },
        _ => return Err(ERR_INVALID_TAG),
    };
    d.finish()?;
    Ok(event)
}

pub fn decode_deliver_response(bytes: &[u8]) -> Result<(u32, String), i32> {
    decode_deliver_response_with_profile(bytes, ValueProfile::Bounded)
}

pub(crate) fn decode_deliver_response_with_profile(
    bytes: &[u8],
    profile: ValueProfile,
) -> Result<(u32, String), i32> {
    let mut d = Decoder::new(bytes);
    let effect_id = d.read_u32()?;
    let json = d.read_value_str(profile)?;
    d.finish()?;
    Ok((effect_id, json))
}

pub fn decode_deliver_tagged_response(bytes: &[u8]) -> Result<(u32, String, String), i32> {
    decode_deliver_tagged_response_with_profile(bytes, ValueProfile::Bounded)
}

pub(crate) fn decode_deliver_tagged_response_with_profile(
    bytes: &[u8],
    profile: ValueProfile,
) -> Result<(u32, String, String), i32> {
    let mut d = Decoder::new(bytes);
    let effect_id = d.read_u32()?;
    let variant = d.read_str()?;
    let raw_json = d.read_value_str(profile)?;
    d.finish()?;
    Ok((effect_id, variant, raw_json))
}

pub fn decode_deliver_error(bytes: &[u8]) -> Result<(u32, String, String), i32> {
    let mut d = Decoder::new(bytes);
    let effect_id = d.read_u32()?;
    let code = d.read_str()?;
    let message = d.read_str()?;
    d.finish()?;
    Ok((effect_id, code, message))
}

pub fn decode_deliver_store_update(bytes: &[u8]) -> Result<StoreUpdateInput, i32> {
    decode_deliver_store_update_with_profile(bytes, ValueProfile::Bounded)
}

pub(crate) fn decode_deliver_store_update_with_profile(
    bytes: &[u8],
    profile: ValueProfile,
) -> Result<StoreUpdateInput, i32> {
    let mut d = Decoder::new(bytes);
    let store = d.read_str()?;
    let field = d.read_str()?;
    let relay_seq = d.read_u32()?;
    let value_json = d.read_value_str(profile)?;
    d.finish()?;
    Ok(StoreUpdateInput {
        store,
        field,
        relay_seq,
        value_json,
    })
}

pub fn decode_deliver_store_update_batch(bytes: &[u8]) -> Result<Vec<StoreUpdateInput>, i32> {
    decode_deliver_store_update_batch_with_profile(bytes, ValueProfile::Bounded)
}

pub fn decode_deliver_store_update_batch_with_profile(
    bytes: &[u8],
    profile: ValueProfile,
) -> Result<Vec<StoreUpdateInput>, i32> {
    let mut d = Decoder::new(bytes);
    let count = d.read_count(MAX_VEC_LEN)?;
    if count == 0 {
        return Err(ERR_INVALID_TAG);
    }
    let mut updates = Vec::with_capacity(count.min(d.remaining() / 16));
    for _ in 0..count {
        let store = d.read_str()?;
        let field = d.read_str()?;
        let relay_seq = d.read_u32()?;
        let value_json = d.read_value_str(profile)?;
        updates.push(StoreUpdateInput {
            store,
            field,
            relay_seq,
            value_json,
        });
    }
    d.finish()?;
    Ok(updates)
}

pub fn decode_deliver_invalidation(bytes: &[u8]) -> Result<InvalidationInput, i32> {
    let mut d = Decoder::new(bytes);
    let operation = d.read_str()?;
    let relay_seq = d.read_u32()?;
    let is_late = d.read_bool()?;
    d.finish()?;
    Ok(InvalidationInput {
        operation,
        relay_seq,
        is_late,
    })
}

/// Slices a compiled multi-actor `Program` down to a self-contained single-actor
/// `Program` for `actor_idx`, stripping peer actors, peer-only data stores, and
/// peer-only operations while preserving shared value/scalar/function/type/zone/
/// style/capability tables.
///
/// Returns `None` if `actor_idx >= program.actors.len()`.
pub fn slice_program_for_actor(program: &Program, actor_idx: usize) -> Option<Program> {
    use std::collections::BTreeSet;

    let actor = program.actors.get(actor_idx)?;
    let mut used_stores: BTreeSet<String> = BTreeSet::new();
    let mut used_ops: BTreeSet<String> = BTreeSet::new();
    let mut used_caps: BTreeSet<String> = BTreeSet::new();
    let mut used_fns: BTreeSet<String> = BTreeSet::new();
    let mut call_tokens: BTreeSet<String> = BTreeSet::new();

    for store in &actor.reads {
        used_stores.insert(store.clone());
    }
    for used in &actor.uses {
        if program.capabilities.iter().any(|(c, _, _)| c == used) {
            used_caps.insert(used.clone());
        } else {
            used_ops.insert(used.clone());
        }
    }
    let mut local_resource_ops: BTreeSet<String> = BTreeSet::new();
    for (_, expr) in &actor.derived {
        collect_expr_slice_info(expr, &mut used_stores, &mut used_fns, &mut call_tokens);
    }
    for res in &actor.resources {
        used_ops.insert(res.operation.clone());
        local_resource_ops.insert(res.operation.clone());
        if let Some(q) = &res.query {
            used_ops.insert(q.clone());
        }
        collect_expr_slice_info(
            &res.argument,
            &mut used_stores,
            &mut used_fns,
            &mut call_tokens,
        );
        if let Some(when) = &res.when {
            collect_expr_slice_info(when, &mut used_stores, &mut used_fns, &mut call_tokens);
        }
        if let Some(watch) = &res.watch {
            collect_expr_slice_info(watch, &mut used_stores, &mut used_fns, &mut call_tokens);
        }
    }
    for inter in &actor.interactions {
        collect_expr_slice_info(
            &inter.accept,
            &mut used_stores,
            &mut used_fns,
            &mut call_tokens,
        );
    }
    for action in &actor.actions {
        for stmt in &action.body {
            collect_stmt_refs(
                stmt,
                &mut used_stores,
                &mut used_ops,
                &mut used_caps,
                &mut used_fns,
                &mut call_tokens,
            );
        }
    }
    for node in &actor.view {
        collect_node_refs(
            node,
            &mut used_stores,
            &mut used_ops,
            &mut used_fns,
            &mut call_tokens,
        );
    }
    for (_, surface_nodes) in &actor.surfaces {
        for node in surface_nodes {
            collect_node_refs(
                node,
                &mut used_stores,
                &mut used_ops,
                &mut used_fns,
                &mut call_tokens,
            );
        }
    }

    // Transitively close reachable user functions.
    let mut fn_queue: Vec<String> = used_fns.iter().cloned().collect();
    while let Some(fn_name) = fn_queue.pop() {
        if let Some(func) = program.functions.iter().find(|f| f.name == fn_name) {
            let mut inner_fns = BTreeSet::new();
            collect_expr_slice_info(
                &func.body,
                &mut used_stores,
                &mut inner_fns,
                &mut call_tokens,
            );
            for next_fn in inner_fns {
                if used_fns.insert(next_fn.clone()) {
                    fn_queue.push(next_fn);
                }
            }
        }
    }

    let mut data_stores = Vec::new();
    let mut store_field_types = Vec::new();
    let has_store_types = program.store_field_types.len() == program.data_stores.len();
    for (idx, ds) in program.data_stores.iter().enumerate() {
        if used_stores.contains(&ds.name) {
            data_stores.push(ds.clone());
            if has_store_types {
                store_field_types.push(program.store_field_types[idx].clone());
            }
        }
    }
    let operations: Vec<OperationSpec> = program
        .operations
        .iter()
        .filter(|op| used_ops.contains(&op.name))
        .map(|op| {
            let mut sliced_op = op.clone();
            // Strip peer-only query names from invalidates while preserving a
            // non-empty marker `""` per `when_tag` so `Vm::trigger_op_invalidations`
            // still emits `RelayInvalidate` without leaking peer query names.
            sliced_op.invalidates = op
                .invalidates
                .iter()
                .map(|(queries, when_tag)| {
                    let mut kept: Vec<String> = Vec::new();
                    let mut had_remote = false;
                    for q in queries {
                        if local_resource_ops.contains(q) {
                            kept.push(q.clone());
                        } else {
                            had_remote = true;
                        }
                    }
                    if had_remote {
                        kept.push(String::new());
                    }
                    (kept, when_tag.clone())
                })
                .collect();
            sliced_op
        })
        .collect();
    let capabilities: Vec<(String, String, String)> = program
        .capabilities
        .iter()
        .filter(|(c, _, _)| used_caps.contains(c))
        .cloned()
        .collect();
    let functions: Vec<Function> = program
        .functions
        .iter()
        .filter(|f| used_fns.contains(&f.name))
        .cloned()
        .collect();

    // Collect scalars referenced by kept operations, store_field_types,
    // reachable type_table entries, or `$`-prefixed scalar/conversion calls.
    let mut used_scalars: BTreeSet<String> = BTreeSet::new();
    let mut visited_type_refs: BTreeSet<usize> = BTreeSet::new();
    let mut collect_type_scalars = |ty: &TypeSpec| {
        let mut stack: Vec<&TypeSpec> = vec![ty];
        while let Some(cur) = stack.pop() {
            match cur {
                TypeSpec::Scalar(s) => {
                    used_scalars.insert(s.clone());
                }
                TypeSpec::List(inner) | TypeSpec::Option(inner) => stack.push(inner),
                TypeSpec::Record(fields) | TypeSpec::Patch(fields) | TypeSpec::Union(fields) => {
                    for (_, fty) in fields {
                        stack.push(fty);
                    }
                }
                TypeSpec::Ref(idx) => {
                    let u = *idx as usize;
                    if visited_type_refs.insert(u)
                        && let Some(target) = program.type_table.get(u)
                    {
                        stack.push(target);
                    }
                }
                TypeSpec::Any
                | TypeSpec::Null
                | TypeSpec::Bool
                | TypeSpec::Number
                | TypeSpec::Int
                | TypeSpec::Text
                | TypeSpec::Never => {}
            }
        }
    };
    for op in &operations {
        if let Some(ty) = &op.output_type {
            collect_type_scalars(ty);
        }
        if let Some(ty) = &op.item_type {
            collect_type_scalars(ty);
        }
    }
    for sft in &store_field_types {
        for ty in sft {
            collect_type_scalars(ty);
        }
    }
    for tok in &call_tokens {
        if let Ok(idx) = tok.parse::<usize>()
            && let Some(target) = program.type_table.get(idx)
        {
            collect_type_scalars(target);
        }
    }
    drop(collect_type_scalars);
    for tok in &call_tokens {
        if program.scalars.iter().any(|(s, _)| s == tok) {
            used_scalars.insert(tok.clone());
        }
    }
    let scalars: Vec<(String, ScalarSpec)> = program
        .scalars
        .iter()
        .filter(|(s, _)| used_scalars.contains(s))
        .cloned()
        .collect();

    Some(Program {
        value_profile: program.value_profile,
        scalars,
        operations,
        data_stores,
        functions,
        actors: vec![actor.clone()],
        style_params: program.style_params.clone(),
        type_table: program.type_table.clone(),
        zone_tables: program.zone_tables.clone(),
        capabilities,
        store_field_types,
    })
}

fn collect_expr_slice_info(
    expr: &Expr,
    stores: &mut std::collections::BTreeSet<String>,
    fns: &mut std::collections::BTreeSet<String>,
    call_tokens: &mut std::collections::BTreeSet<String>,
) {
    let mut stack = vec![expr];
    while let Some(cur) = stack.pop() {
        match cur {
            Expr::Literal(_)
            | Expr::SrcState { .. }
            | Expr::SrcLocal { .. }
            | Expr::SrcResource { .. }
            | Expr::SrcAction { .. }
            | Expr::SrcInteraction { .. }
            | Expr::Derived { .. } => {}
            Expr::SrcData { store, .. } => {
                stores.insert(store.clone());
            }
            Expr::Binary { lhs, rhs, .. } => {
                stack.push(lhs);
                stack.push(rhs);
            }
            Expr::Unary { val, .. } | Expr::Length(val) | Expr::Field { base: val, .. } => {
                stack.push(val);
            }
            Expr::If { cond, yes, no } => {
                stack.push(cond);
                stack.push(yes);
                stack.push(no);
            }
            Expr::Record(fields) => {
                for (_, v) in fields {
                    stack.push(v);
                }
            }
            Expr::List(items) => {
                for item in items {
                    stack.push(item);
                }
            }
            Expr::Call { name, args } => {
                if name.starts_with('$') {
                    for part in name.split(':') {
                        if !part.is_empty() {
                            call_tokens.insert(part.to_owned());
                        }
                    }
                }
                for item in args {
                    stack.push(item);
                }
            }
            Expr::UserCall { name, args } => {
                fns.insert(name.clone());
                for item in args {
                    stack.push(item);
                }
            }
            Expr::Let { bindings, body } => {
                for (_, v) in bindings {
                    stack.push(v);
                }
                stack.push(body);
            }
            Expr::Match { value, arms, .. } => {
                stack.push(value);
                for arm in arms {
                    stack.push(&arm.body);
                }
            }
            Expr::Transform { items, body, .. } => {
                stack.push(items);
                stack.push(body);
            }
            Expr::PairTransform {
                items, other, body, ..
            } => {
                stack.push(items);
                if let Some(o) = other {
                    stack.push(o);
                }
                stack.push(body);
            }
            Expr::Fold {
                items,
                initial,
                body,
                ..
            } => {
                stack.push(items);
                stack.push(initial);
                stack.push(body);
            }
            Expr::Reference { owner, key, .. } => {
                if let Some(o) = owner {
                    stack.push(o);
                }
                if let Some(k) = key {
                    stack.push(k);
                }
            }
        }
    }
}

fn collect_stmt_refs(
    stmt: &Stmt,
    stores: &mut std::collections::BTreeSet<String>,
    ops: &mut std::collections::BTreeSet<String>,
    caps: &mut std::collections::BTreeSet<String>,
    fns: &mut std::collections::BTreeSet<String>,
    call_tokens: &mut std::collections::BTreeSet<String>,
) {
    let mut stack = vec![stmt];
    while let Some(cur) = stack.pop() {
        match cur {
            Stmt::Set { value, .. } => collect_expr_slice_info(value, stores, fns, call_tokens),
            Stmt::Update { current, value, .. } => {
                collect_expr_slice_info(current, stores, fns, call_tokens);
                collect_expr_slice_info(value, stores, fns, call_tokens);
            }
            Stmt::If { cond, yes, no } => {
                collect_expr_slice_info(cond, stores, fns, call_tokens);
                for s in yes {
                    stack.push(s);
                }
                for s in no {
                    stack.push(s);
                }
            }
            Stmt::Match { value, arms, .. } => {
                collect_expr_slice_info(value, stores, fns, call_tokens);
                for arm in arms {
                    for s in &arm.body {
                        stack.push(s);
                    }
                }
            }
            Stmt::For { items, body, .. } => {
                collect_expr_slice_info(items, stores, fns, call_tokens);
                for s in body {
                    stack.push(s);
                }
            }
            Stmt::Await {
                operation,
                argument,
                ..
            } => {
                ops.insert(operation.clone());
                collect_expr_slice_info(argument, stores, fns, call_tokens);
            }
            Stmt::Refresh { .. } | Stmt::Cancel { .. } | Stmt::CancelAction { .. } => {}
            Stmt::ResourceCommand { key, .. } => {
                if let Some(k) = key {
                    collect_expr_slice_info(k, stores, fns, call_tokens);
                }
            }
            Stmt::Invalidate {
                query, predicate, ..
            } => {
                ops.insert(query.clone());
                collect_expr_slice_info(predicate, stores, fns, call_tokens);
            }
            Stmt::Invoke {
                capability,
                argument,
                ..
            } => {
                // Write-only Invoke does NOT grant read access to sibling fields in `store`.
                caps.insert(capability.clone());
                collect_expr_slice_info(argument, stores, fns, call_tokens);
            }
            Stmt::InvokeUpdate {
                capability,
                store,
                current,
                value,
                ..
            } => {
                caps.insert(capability.clone());
                stores.insert(store.clone());
                collect_expr_slice_info(current, stores, fns, call_tokens);
                collect_expr_slice_info(value, stores, fns, call_tokens);
            }
            Stmt::Emit {
                argument,
                arguments,
                ..
            } => {
                collect_expr_slice_info(argument, stores, fns, call_tokens);
                for arg in arguments {
                    collect_expr_slice_info(arg, stores, fns, call_tokens);
                }
            }
        }
    }
}

fn collect_event_binding_refs(
    binding: &EventBinding,
    stores: &mut std::collections::BTreeSet<String>,
    ops: &mut std::collections::BTreeSet<String>,
    fns: &mut std::collections::BTreeSet<String>,
    call_tokens: &mut std::collections::BTreeSet<String>,
) {
    for arg in &binding.arguments {
        collect_expr_slice_info(arg, stores, fns, call_tokens);
    }
    if let Some((p, s)) = &binding.policy {
        collect_expr_slice_info(p, stores, fns, call_tokens);
        collect_expr_slice_info(s, stores, fns, call_tokens);
    }
    if let Some((op, arg)) = &binding.activation {
        ops.insert(op.clone());
        collect_expr_slice_info(arg, stores, fns, call_tokens);
    }
}

fn collect_node_refs(
    node: &Node,
    stores: &mut std::collections::BTreeSet<String>,
    ops: &mut std::collections::BTreeSet<String>,
    fns: &mut std::collections::BTreeSet<String>,
    call_tokens: &mut std::collections::BTreeSet<String>,
) {
    let mut stack = vec![node];
    while let Some(cur) = stack.pop() {
        match cur {
            Node::Text { value } => collect_expr_slice_info(value, stores, fns, call_tokens),
            Node::Element {
                binding,
                events,
                dynamic,
                children,
                ..
            } => {
                if let Some(b) = binding {
                    collect_expr_slice_info(&b.value, stores, fns, call_tokens);
                }
                for (_, ev) in events {
                    collect_event_binding_refs(ev, stores, ops, fns, call_tokens);
                }
                for (_, expr) in dynamic {
                    collect_expr_slice_info(expr, stores, fns, call_tokens);
                }
                for child in children {
                    stack.push(child);
                }
            }
            Node::If { condition, yes, no } => {
                collect_expr_slice_info(condition, stores, fns, call_tokens);
                for child in yes {
                    stack.push(child);
                }
                for child in no {
                    stack.push(child);
                }
            }
            Node::Each {
                items,
                key,
                children,
                ..
            } => {
                collect_expr_slice_info(items, stores, fns, call_tokens);
                collect_expr_slice_info(key, stores, fns, call_tokens);
                for child in children {
                    stack.push(child);
                }
            }
            Node::Fragment { children } => {
                for child in children {
                    stack.push(child);
                }
            }
            Node::Scope {
                reference_aliases,
                children,
                ..
            } => {
                for (consumer, exported) in reference_aliases {
                    collect_expr_slice_info(consumer, stores, fns, call_tokens);
                    collect_expr_slice_info(exported, stores, fns, call_tokens);
                }
                for child in children {
                    stack.push(child);
                }
            }
            Node::Slot { fallback, .. } => {
                for child in fallback {
                    stack.push(child);
                }
            }
            Node::Host {
                operation,
                argument,
                event,
                reference,
                ..
            } => {
                ops.insert(operation.clone());
                collect_expr_slice_info(argument, stores, fns, call_tokens);
                collect_event_binding_refs(event, stores, ops, fns, call_tokens);
                if let Some(r) = reference {
                    collect_expr_slice_info(r, stores, fns, call_tokens);
                }
            }
        }
    }
}

pub fn decode_response_frame(bytes: &[u8]) -> Result<ResponseFrame, i32> {
    decode_response_frame_with_profile(bytes, ValueProfile::Bounded)
}

pub fn decode_response_frame_with_profile(
    bytes: &[u8],
    profile: ValueProfile,
) -> Result<ResponseFrame, i32> {
    let mut d = Decoder::new(bytes);
    let magic = d.read_u32()?;
    if magic != FRAME_MAGIC {
        return Err(ERR_BAD_MAGIC);
    }
    let patches = d.read_vec(MAX_VEC_LEN * 8, |d| match d.read_u8()? {
        OP_MOUNT_ROOT => Ok(PatchOp::MountRoot {
            root_id: d.read_u32()?,
            actor_idx: d.read_u32()?,
            actor_name: d.read_str()?,
        }),
        OP_CREATE_ELEMENT => Ok(PatchOp::CreateElement {
            node_id: d.read_u32()?,
            tag: d.read_str()?,
            is_svg: d.read_bool()?,
        }),
        OP_CREATE_TEXT => Ok(PatchOp::CreateText {
            node_id: d.read_u32()?,
            text: d.read_str()?,
        }),
        OP_SET_TEXT => Ok(PatchOp::SetText {
            node_id: d.read_u32()?,
            text: d.read_str()?,
        }),
        OP_SET_ATTR => Ok(PatchOp::SetAttr {
            node_id: d.read_u32()?,
            name: d.read_str()?,
            value: d.read_str()?,
        }),
        OP_REMOVE_ATTR => Ok(PatchOp::RemoveAttr {
            node_id: d.read_u32()?,
            name: d.read_str()?,
        }),
        OP_SET_PROP => {
            let node_id = d.read_u32()?;
            let prop = match d.read_u8()? {
                0 => PropValue::Value(d.read_str()?),
                1 => PropValue::Checked(d.read_bool()?),
                2 => PropValue::Disabled(d.read_bool()?),
                3 => PropValue::Hidden(d.read_bool()?),
                4 => PropValue::Inert(d.read_bool()?),
                5 => PropValue::ReadOnly(d.read_bool()?),
                6 => PropValue::Required(d.read_bool()?),
                7 => PropValue::Open(d.read_bool()?),
                _ => return Err(ERR_INVALID_TAG),
            };
            Ok(PatchOp::SetProp { node_id, prop })
        }
        OP_SET_EVENT_LISTENER => Ok(PatchOp::SetEventListener {
            node_id: d.read_u32()?,
            event_name: d.read_str()?,
            listener_id: d.read_u32()?,
            policy_flags: d.read_u8()?,
        }),
        OP_INSERT_CHILD => Ok(PatchOp::InsertChild {
            parent_id: d.read_u32()?,
            child_id: d.read_u32()?,
            before_id: d.read_u32()?,
        }),
        OP_REMOVE_NODE => Ok(PatchOp::RemoveNode {
            node_id: d.read_u32()?,
        }),
        OP_SYNC_DIALOG => Ok(PatchOp::SyncDialog {
            node_id: d.read_u32()?,
            open: d.read_bool()?,
            modal: d.read_bool()?,
        }),
        OP_SYNC_POPOVER => Ok(PatchOp::SyncPopover {
            node_id: d.read_u32()?,
            open: d.read_bool()?,
        }),
        OP_FOCUS_NODE => Ok(PatchOp::FocusNode {
            node_id: d.read_u32()?,
            prevent_scroll: d.read_bool()?,
        }),
        OP_SYNC_HOST => Ok(PatchOp::SyncHost {
            node_id: d.read_u32()?,
            operation: d.read_str()?,
            listener_id: d.read_u32()?,
            arg_json: d.read_str()?,
        }),
        OP_BIND_ROOT => Ok(PatchOp::BindRoot {
            root_id: d.read_u32()?,
            actor_idx: d.read_u32()?,
            actor_name: d.read_str()?,
            expected_child_count: d.read_u32()?,
        }),
        OP_BIND_NODE => {
            let node_id = d.read_u32()?;
            let parent_id = d.read_u32()?;
            let child_index = d.read_u32()?;
            let kind = d.read_u8()?;
            if kind > BIND_EMPTY_TEXT {
                return Err(ERR_INVALID_TAG);
            }
            let tag = d.read_str()?;
            let expected_child_count = d.read_u32()?;
            Ok(PatchOp::BindNode {
                node_id,
                parent_id,
                child_index,
                kind,
                tag,
                expected_child_count,
            })
        }
        OP_MOUNT_SLOT_ROOT => Ok(PatchOp::MountSlotRoot {
            root_id: d.read_u32()?,
            actor_idx: d.read_u32()?,
            slot_id: d.read_str()?,
            actor_name: d.read_str()?,
        }),
        OP_BIND_SLOT_ROOT => Ok(PatchOp::BindSlotRoot {
            root_id: d.read_u32()?,
            actor_idx: d.read_u32()?,
            slot_id: d.read_str()?,
            actor_name: d.read_str()?,
            expected_child_count: d.read_u32()?,
        }),
        _ => Err(ERR_INVALID_TAG),
    })?;
    let (effects, telemetry) = decode_effects_and_telemetry(&mut d, profile)?;
    d.finish()?;
    Ok(ResponseFrame {
        patches,
        effects,
        telemetry,
    })
}

fn decode_effects_and_telemetry(
    d: &mut Decoder<'_>,
    profile: ValueProfile,
) -> Result<(Vec<EffectIntent>, TelemetryStats), i32> {
    let effects = d.read_vec(MAX_VEC_LEN, |d| match d.read_u8()? {
        EFFECT_FETCH => Ok(EffectIntent::Fetch {
            effect_id: d.read_u32()?,
            actor_idx: d.read_u32()?,
            op_kind: d.read_u8()?,
            operation: d.read_str()?,
            body_json: d.read_str()?,
        }),
        EFFECT_CANCEL => Ok(EffectIntent::Cancel {
            effect_id: d.read_u32()?,
        }),
        EFFECT_TIMER => Ok(EffectIntent::Timer {
            effect_id: d.read_u32()?,
            delay_ms: d.read_u32()?,
        }),
        EFFECT_RELAY_STORE => Ok(EffectIntent::RelayStoreWrite {
            actor_idx: d.read_u32()?,
            tx_id: 0,
            capability: d.read_str()?,
            store: d.read_str()?,
            field: d.read_str()?,
            value_json: d.read_value_str(profile)?,
        }),
        EFFECT_RELAY_STORE_TX => {
            let actor_idx = d.read_u32()?;
            let tx_id = d.read_u32()?;
            if tx_id == 0 {
                return Err(ERR_INVALID_TAG);
            }
            Ok(EffectIntent::RelayStoreWrite {
                actor_idx,
                tx_id,
                capability: d.read_str()?,
                store: d.read_str()?,
                field: d.read_str()?,
                value_json: d.read_value_str(profile)?,
            })
        }
        EFFECT_RELAY_INVALIDATE => Ok(EffectIntent::RelayInvalidate {
            actor_idx: d.read_u32()?,
            operation: d.read_str()?,
            when_tag: d.read_opt(Decoder::read_str)?,
        }),
        _ => Err(ERR_INVALID_TAG),
    })?;
    let telemetry = TelemetryStats {
        vdom_nodes_live: d.read_u32()?,
        patches_emitted: d.read_u32()?,
        effects_emitted: d.read_u32()?,
        active_effects: d.read_u32()?,
        actions_total: d.read_u32()?,
        renders_total: d.read_u32()?,
        state_commits_total: d.read_u32()?,
    };
    Ok((effects, telemetry))
}

pub fn decode_ssr_frame(bytes: &[u8]) -> Result<SsrResponseFrame, i32> {
    decode_ssr_frame_with_profile(bytes, ValueProfile::Bounded)
}

pub fn decode_ssr_frame_with_profile(
    bytes: &[u8],
    profile: ValueProfile,
) -> Result<SsrResponseFrame, i32> {
    let max_frame_bytes = profile.limit(MAX_INPUT_BYTES);
    if bytes.len() > max_frame_bytes {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let mut d = Decoder::new(bytes);
    let magic = d.read_u32()?;
    if magic != SSR_FRAME_MAGIC {
        return Err(ERR_BAD_MAGIC);
    }
    let chunks = d.read_vec(MAX_VEC_LEN, |d| {
        Ok(SsrChunk {
            actor_idx: d.read_u32()?,
            slot_id: d.read_str()?,
            actor_name: d.read_str()?,
            html: d.read_bounded_str(max_frame_bytes)?,
        })
    })?;
    let (effects, telemetry) = decode_effects_and_telemetry(&mut d, profile)?;
    d.finish()?;
    Ok(SsrResponseFrame {
        chunks,
        effects,
        telemetry,
    })
}

pub fn decode_ssr_context(bytes: &[u8]) -> Result<SsrContext, i32> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let mut d = Decoder::new(bytes);
    let base_path = d.read_str()?;
    let profile = d.read_str()?;
    let assets = d.read_vec(MAX_VEC_LEN, |d| Ok((d.read_str()?, d.read_str()?)))?;
    let route_ops = d.read_vec(MAX_VEC_LEN, |d| {
        Ok(SsrRouteOp {
            op_name: d.read_str()?,
            cfg_json: d.read_str()?,
        })
    })?;
    let actor_external_ops = d.read_vec(MAX_VEC_LEN, |d| {
        d.read_vec(MAX_VEC_LEN, |d2| {
            Ok(SsrActorExternalOp {
                op_name: d2.read_str()?,
                allowed_hosts: d2.read_vec(MAX_VEC_LEN, Decoder::read_str)?,
            })
        })
    })?;
    let actor_route_ops = if d.remaining() > 0 {
        d.read_vec(MAX_VEC_LEN, |d| {
            d.read_vec(MAX_VEC_LEN, |d2| {
                Ok(SsrRouteOp {
                    op_name: d2.read_str()?,
                    cfg_json: d2.read_str()?,
                })
            })
        })?
    } else {
        Vec::new()
    };
    d.finish()?;
    Ok(SsrContext {
        base_path,
        profile,
        assets,
        route_ops,
        actor_external_ops,
        actor_route_ops,
    })
}

pub use encode::{
    encode_deliver_invalidation, encode_deliver_store_update, encode_deliver_store_update_batch,
    encode_deliver_store_update_batch_into, encode_ssr_context, encode_ssr_frame,
};

/// Deterministic binary encoders for `.wir` programs, events, responses, and frames.
pub mod encode {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    pub struct Encoder {
        formatting: bool,
        buf: Vec<u8>,
        string_table: Option<(Vec<String>, BTreeMap<String, usize>)>,
    }

    impl Encoder {
        pub fn new() -> Self {
            Self {
                buf: Vec::new(),
                string_table: None,
                formatting: false,
            }
        }

        pub fn with_string_table() -> Self {
            Self {
                buf: Vec::new(),
                string_table: Some((Vec::new(), BTreeMap::new())),
                formatting: false,
            }
        }

        pub fn into_bytes(self) -> Vec<u8> {
            self.buf
        }

        pub fn write_u8(&mut self, v: u8) {
            self.buf.push(v);
        }

        pub fn write_bool(&mut self, v: bool) {
            self.buf.push(u8::from(v));
        }

        pub fn write_u16(&mut self, v: u16) {
            self.buf.extend_from_slice(&v.to_le_bytes());
        }

        pub fn write_u32(&mut self, v: u32) {
            self.buf.extend_from_slice(&v.to_le_bytes());
        }

        pub fn write_i32(&mut self, v: i32) {
            self.buf.extend_from_slice(&v.to_le_bytes());
        }

        pub fn write_i64(&mut self, v: i64) {
            self.buf.extend_from_slice(&v.to_le_bytes());
        }

        pub fn write_f64(&mut self, v: f64) {
            self.buf.extend_from_slice(&v.to_le_bytes());
        }

        pub fn write_inline_str(&mut self, s: &str) {
            let len = u32::try_from(s.len()).unwrap_or(u32::MAX);
            self.write_u32(len);
            self.buf.extend_from_slice(s.as_bytes());
        }

        pub fn write_str(&mut self, s: &str) {
            if let Some((table, index)) = &mut self.string_table {
                let id = if let Some(&existing) = index.get(s) {
                    existing
                } else {
                    let next = table.len();
                    table.push(s.to_owned());
                    index.insert(s.to_owned(), next);
                    next
                };
                let id_u32 = u32::try_from(id).unwrap_or(u32::MAX);
                self.buf.extend_from_slice(&id_u32.to_le_bytes());
                return;
            }
            self.write_inline_str(s);
        }

        pub fn write_opt<T>(&mut self, opt: &Option<T>, f: impl FnOnce(&mut Self, &T)) {
            match opt {
                None => self.write_bool(false),
                Some(v) => {
                    self.write_bool(true);
                    f(self, v);
                }
            }
        }

        pub fn write_vec<T>(&mut self, items: &[T], mut f: impl FnMut(&mut Self, &T)) {
            let len = u32::try_from(items.len()).unwrap_or(u32::MAX);
            self.write_u32(len);
            for item in items {
                f(self, item);
            }
        }

        pub fn write_scalar(&mut self, s: &ScalarSpec) {
            match s {
                ScalarSpec::Json => self.write_u8(0),
                ScalarSpec::CurrencyCode => self.write_u8(8),
                ScalarSpec::Zone { names } => {
                    self.write_u8(9);
                    self.write_u32(names.len() as u32);
                    for name in names {
                        self.write_str(name);
                    }
                }
                ScalarSpec::Text {
                    max_utf8_bytes,
                    max_utf16_units,
                } => {
                    self.write_u8(1);
                    self.write_u32(*max_utf8_bytes);
                    self.write_opt(max_utf16_units, |e, &v| e.write_u32(v));
                }
                ScalarSpec::Integer { bits, signed } => {
                    self.write_u8(2);
                    self.write_u8(*bits);
                    self.write_bool(*signed);
                }
                ScalarSpec::Decimal { precision, scale } => {
                    self.write_u8(3);
                    self.write_u16(*precision);
                    self.write_u16(*scale);
                }
                ScalarSpec::Date => self.write_u8(4),
                ScalarSpec::Instant => self.write_u8(5),
                ScalarSpec::Uuid => self.write_u8(6),
                ScalarSpec::Enum { values } => {
                    self.write_u8(7);
                    self.write_vec(values, |e, s| e.write_str(s));
                }
            }
        }

        pub fn write_type_spec(&mut self, ty: &TypeSpec) {
            match ty {
                TypeSpec::Any => self.write_u8(0),
                TypeSpec::Null => self.write_u8(1),
                TypeSpec::Bool => self.write_u8(2),
                TypeSpec::Number => self.write_u8(3),
                TypeSpec::Int => self.write_u8(4),
                TypeSpec::Text => self.write_u8(5),
                TypeSpec::Scalar(name) => {
                    self.write_u8(6);
                    self.write_str(name);
                }
                TypeSpec::List(elem) => {
                    self.write_u8(7);
                    self.write_type_spec(elem);
                }
                TypeSpec::Option(inner) => {
                    self.write_u8(8);
                    self.write_type_spec(inner);
                }
                TypeSpec::Record(fields) => {
                    self.write_u8(9);
                    self.write_vec(fields, |e, (k, t)| {
                        e.write_str(k);
                        e.write_type_spec(t);
                    });
                }
                TypeSpec::Patch(fields) => {
                    self.write_u8(10);
                    self.write_vec(fields, |e, (k, t)| {
                        e.write_str(k);
                        e.write_type_spec(t);
                    });
                }
                TypeSpec::Union(variants) => {
                    self.write_u8(11);
                    self.write_vec(variants, |e, (tag, t)| {
                        e.write_str(tag);
                        e.write_type_spec(t);
                    });
                }
                TypeSpec::Never => self.write_u8(13),
                TypeSpec::Ref(idx) => {
                    self.write_u8(14);
                    self.write_u32(*idx);
                }
            }
        }

        pub fn write_value(&mut self, v: &Value) {
            match v {
                Value::Null => self.write_u8(0),
                Value::Bool(b) => {
                    self.write_u8(1);
                    self.write_bool(*b);
                }
                Value::Num(n) => {
                    self.write_u8(2);
                    self.write_f64(*n);
                }
                Value::Text(s) => {
                    self.write_u8(3);
                    self.write_str(s);
                }
                Value::List(items) => {
                    self.write_u8(4);
                    self.write_vec(items, Self::write_value);
                }
                Value::Record(fields) => {
                    self.write_u8(5);
                    self.write_vec(fields, |e, (k, val)| {
                        e.write_str(k);
                        e.write_value(val);
                    });
                }
            }
        }

        fn write_match_arm<T>(&mut self, arm: &MatchArm<T>, f: impl FnOnce(&mut Self, &T)) {
            match &arm.pattern {
                MatchPattern::Default => self.write_bool(true),
                MatchPattern::Named(tag) => {
                    self.write_bool(false);
                    self.write_str(tag);
                }
            }
            self.write_opt(&arm.binding, |e, b| e.write_str(b));
            f(self, &arm.body);
        }

        pub fn write_expr(&mut self, expr: &Expr) {
            match expr {
                Expr::Literal(v) => {
                    self.write_u8(0);
                    self.write_value(v);
                }
                Expr::SrcState { scope, index, name } => {
                    self.write_u8(1);
                    self.write_opt(scope, |e, &v| e.write_u32(v));
                    self.write_u32(*index);
                    self.write_str(name);
                }
                Expr::SrcLocal { name } => {
                    self.write_u8(2);
                    self.write_str(name);
                }
                Expr::SrcResource { name, member } => {
                    self.write_u8(3);
                    self.write_str(name);
                    self.write_str(member);
                }
                Expr::SrcAction { name, member } => {
                    self.write_u8(4);
                    self.write_str(name);
                    self.write_str(member);
                }
                Expr::SrcData { store, field } => {
                    self.write_u8(5);
                    self.write_str(store);
                    self.write_str(field);
                }
                Expr::SrcInteraction { event } => {
                    self.write_u8(6);
                    self.write_str(event);
                }
                Expr::Derived { index, name } => {
                    self.write_u8(7);
                    self.write_u32(*index);
                    self.write_str(name);
                }
                Expr::Binary { op, lhs, rhs } => {
                    self.write_u8(8);
                    self.write_u8(*op as u8);
                    self.write_expr(lhs);
                    self.write_expr(rhs);
                }
                Expr::Unary { op, val } => {
                    self.write_u8(9);
                    self.write_u8(*op as u8);
                    self.write_expr(val);
                }
                Expr::If { cond, yes, no } => {
                    self.write_u8(10);
                    self.write_expr(cond);
                    self.write_expr(yes);
                    self.write_expr(no);
                }
                Expr::Length(inner) => {
                    self.write_u8(11);
                    self.write_expr(inner);
                }
                Expr::Record(fields) => {
                    self.write_u8(12);
                    self.write_vec(fields, |e, (k, v)| {
                        e.write_str(k);
                        e.write_expr(v);
                    });
                }
                Expr::List(items) => {
                    self.write_u8(13);
                    self.write_vec(items, Self::write_expr);
                }
                Expr::Field { base, name } => {
                    self.write_u8(14);
                    self.write_expr(base);
                    self.write_str(name);
                }
                Expr::Call { name, args } => {
                    self.write_u8(15);
                    self.write_str(name);
                    self.write_vec(args, Self::write_expr);
                }
                Expr::UserCall { name, args } => {
                    self.write_u8(16);
                    self.write_str(name);
                    self.write_vec(args, Self::write_expr);
                }
                Expr::Let { bindings, body } => {
                    self.write_u8(17);
                    self.write_vec(bindings, |e, (n, v)| {
                        e.write_str(n);
                        e.write_expr(v);
                    });
                    self.write_expr(body);
                }
                Expr::Match {
                    is_option,
                    value,
                    arms,
                } => {
                    self.write_u8(18);
                    self.write_bool(*is_option);
                    self.write_expr(value);
                    self.write_vec(arms, |e, arm| e.write_match_arm(arm, Self::write_expr));
                }
                Expr::Transform {
                    name,
                    items,
                    binding,
                    body,
                } => {
                    self.write_u8(19);
                    self.write_str(name);
                    self.write_expr(items);
                    self.write_str(binding);
                    self.write_expr(body);
                }
                Expr::PairTransform {
                    name,
                    items,
                    other,
                    first,
                    second,
                    body,
                } => {
                    self.write_u8(20);
                    self.write_str(name);
                    self.write_expr(items);
                    self.write_opt(other, |e, o| e.write_expr(o));
                    self.write_str(first);
                    self.write_str(second);
                    self.write_expr(body);
                }
                Expr::Fold {
                    items,
                    initial,
                    accumulator,
                    binding,
                    body,
                } => {
                    self.write_u8(21);
                    self.write_expr(items);
                    self.write_expr(initial);
                    self.write_str(accumulator);
                    self.write_str(binding);
                    self.write_expr(body);
                }
                Expr::Reference {
                    owner,
                    declaration,
                    key,
                } => {
                    self.write_u8(22);
                    self.write_opt(owner, |e, o| e.write_expr(o));
                    self.write_u32(*declaration);
                    self.write_opt(key, |e, k| e.write_expr(k));
                }
            }
        }

        pub fn write_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::Set { scope, path, value } => {
                    self.write_u8(0);
                    self.write_opt(scope, |e, &v| e.write_u32(v));
                    self.write_vec(path, |e, s| e.write_str(s));
                    self.write_expr(value);
                }
                Stmt::Update {
                    scope,
                    path,
                    binding,
                    current,
                    value,
                } => {
                    self.write_u8(1);
                    self.write_opt(scope, |e, &v| e.write_u32(v));
                    self.write_vec(path, |e, s| e.write_str(s));
                    self.write_str(binding);
                    self.write_expr(current);
                    self.write_expr(value);
                }
                Stmt::If { cond, yes, no } => {
                    self.write_u8(2);
                    self.write_expr(cond);
                    self.write_vec(yes, Self::write_stmt);
                    self.write_vec(no, Self::write_stmt);
                }
                Stmt::Match {
                    is_option,
                    value,
                    arms,
                } => {
                    self.write_u8(3);
                    self.write_bool(*is_option);
                    self.write_expr(value);
                    self.write_vec(arms, |e, arm| {
                        e.write_match_arm(arm, |e2, stmts| e2.write_vec(stmts, Self::write_stmt));
                    });
                }
                Stmt::For {
                    binding,
                    items,
                    limit,
                    body,
                } => {
                    self.write_u8(4);
                    self.write_str(binding);
                    self.write_expr(items);
                    self.write_u32(*limit);
                    self.write_vec(body, Self::write_stmt);
                }
                Stmt::Await {
                    settled,
                    effect,
                    name,
                    operation,
                    argument,
                } => {
                    self.write_u8(5);
                    self.write_bool(*settled);
                    self.write_u8(*effect);
                    self.write_opt(name, |e, n| e.write_str(n));
                    self.write_str(operation);
                    self.write_expr(argument);
                }
                Stmt::Refresh { name } => {
                    self.write_u8(6);
                    self.write_str(name);
                }
                Stmt::Cancel { name } => {
                    self.write_u8(7);
                    self.write_str(name);
                }
                Stmt::CancelAction { name } => {
                    self.write_u8(8);
                    self.write_str(name);
                }
                Stmt::ResourceCommand { command, name, key } => {
                    self.write_u8(9);
                    self.write_str(command);
                    self.write_str(name);
                    self.write_opt(key, Self::write_expr);
                }
                Stmt::Invalidate {
                    query,
                    input,
                    result,
                    predicate,
                    targets,
                } => {
                    self.write_u8(10);
                    self.write_str(query);
                    self.write_str(input);
                    self.write_str(result);
                    self.write_expr(predicate);
                    self.write_vec(targets, |e, s| e.write_str(s));
                }
                Stmt::Invoke {
                    capability,
                    store,
                    field,
                    argument,
                } => {
                    self.write_u8(11);
                    self.write_str(capability);
                    self.write_str(store);
                    self.write_str(field);
                    self.write_expr(argument);
                }
                Stmt::InvokeUpdate {
                    capability,
                    store,
                    field,
                    binding,
                    current,
                    value,
                } => {
                    self.write_u8(12);
                    self.write_str(capability);
                    self.write_str(store);
                    self.write_str(field);
                    self.write_str(binding);
                    self.write_expr(current);
                    self.write_expr(value);
                }
                Stmt::Emit {
                    binding,
                    target,
                    argument,
                    arguments,
                } => {
                    self.write_u8(13);
                    self.write_str(binding);
                    self.write_opt(target, |e, s| e.write_str(s));
                    self.write_expr(argument);
                    self.write_vec(arguments, Self::write_expr);
                }
            }
        }

        fn write_event_binding(&mut self, b: &EventBinding) {
            self.write_str(&b.action);
            self.write_vec(&b.arguments, Self::write_expr);
            self.write_opt(&b.policy, |e, (p, s)| {
                e.write_expr(p);
                e.write_expr(s);
            });
            self.write_opt(&b.activation, |e, (op, arg)| {
                e.write_str(op);
                e.write_expr(arg);
            });
        }

        pub fn write_node(&mut self, node: &Node) {
            match node {
                Node::Text { value } => {
                    self.write_u8(0);
                    self.write_expr(value);
                }
                Node::Element {
                    tag,
                    attributes,
                    binding,
                    events,
                    dynamic,
                    children,
                } => {
                    self.write_u8(1);
                    self.write_str(tag);
                    self.write_vec(attributes, |e, (k, v)| {
                        e.write_str(k);
                        e.write_str(v);
                    });
                    self.write_opt(binding, |e, b| {
                        e.write_str(&b.property);
                        if e.formatting {
                            e.write_opt(&b.scalar, |e, s| e.write_str(s));
                        }
                        e.write_vec(&b.path, |e2, s| e2.write_str(s));
                        e.write_expr(&b.value);
                    });
                    self.write_vec(events, |e, (ev, b)| {
                        e.write_str(ev);
                        e.write_event_binding(b);
                    });
                    self.write_vec(dynamic, |e, (k, v)| {
                        e.write_str(k);
                        e.write_expr(v);
                    });
                    self.write_vec(children, Self::write_node);
                }
                Node::If { condition, yes, no } => {
                    self.write_u8(2);
                    self.write_expr(condition);
                    self.write_vec(yes, Self::write_node);
                    self.write_vec(no, Self::write_node);
                }
                Node::Each {
                    items,
                    name,
                    key,
                    children,
                } => {
                    self.write_u8(3);
                    self.write_expr(items);
                    self.write_str(name);
                    self.write_expr(key);
                    self.write_vec(children, Self::write_node);
                }
                Node::Fragment { children } => {
                    self.write_u8(4);
                    self.write_vec(children, Self::write_node);
                }
                Node::Scope {
                    name,
                    instance,
                    reference_aliases,
                    children,
                } => {
                    self.write_u8(5);
                    self.write_str(name);
                    self.write_u32(*instance);
                    self.write_vec(reference_aliases, |e, (consumer, exported)| {
                        e.write_expr(consumer);
                        e.write_expr(exported);
                    });
                    self.write_vec(children, Self::write_node);
                }
                Node::Slot { name, fallback } => {
                    self.write_u8(6);
                    self.write_str(name);
                    self.write_vec(fallback, Self::write_node);
                }
                Node::Host {
                    operation,
                    argument,
                    event,
                    reference,
                    attributes,
                } => {
                    self.write_u8(7);
                    self.write_str(operation);
                    self.write_expr(argument);
                    self.write_event_binding(event);
                    self.write_opt(reference, |e, r| e.write_expr(r));
                    self.write_vec(attributes, |e, (k, v)| {
                        e.write_str(k);
                        e.write_str(v);
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn write_program_body(
        e: &mut Encoder,
        program: &Program,
        include_v5_types: bool,
        include_v7_style_bounds: bool,
        include_v9_conv_tables: bool,
        include_v10_capabilities: bool,
        include_v11_layout: bool,
        include_v12_store_schemas: bool,
    ) {
        e.write_vec(&program.scalars, |e, (k, s)| {
            e.write_str(k);
            e.write_scalar(s);
        });
        e.write_vec(&program.operations, |e, op| {
            e.write_str(&op.name);
            e.write_u8(op.kind);
            e.write_vec(&op.invalidates, |e2, (queries, when)| {
                e2.write_vec(queries, |e3, s| e3.write_str(s));
                e2.write_opt(when, |e3, w| e3.write_str(w));
            });
            if include_v5_types {
                e.write_opt(&op.output_type, Encoder::write_type_spec);
                e.write_opt(&op.item_type, Encoder::write_type_spec);
            }
        });
        e.write_vec(&program.data_stores, |e, store| {
            e.write_str(&store.name);
            e.write_vec(&store.fields, |e2, (k, v)| {
                e2.write_str(k);
                e2.write_value(v);
            });
        });
        e.write_vec(&program.functions, |e, func| {
            e.write_str(&func.name);
            e.write_vec(&func.params, |e2, p| e2.write_str(p));
            e.write_expr(&func.body);
        });
        e.write_vec(&program.actors, |e, actor| {
            e.write_str(&actor.name);
            e.write_vec(&actor.reads, |e2, s| e2.write_str(s));
            e.write_vec(&actor.uses, |e2, s| e2.write_str(s));
            e.write_vec(&actor.state, |e2, (k, v)| {
                e2.write_str(k);
                e2.write_value(v);
            });
            e.write_vec(&actor.scope_fields, |e2, (id, fields)| {
                e2.write_u32(*id);
                e2.write_vec(fields, |e3, (k, v)| {
                    e3.write_str(k);
                    e3.write_value(v);
                });
            });
            e.write_vec(&actor.derived, |e2, (k, expr)| {
                e2.write_str(k);
                e2.write_expr(expr);
            });
            e.write_vec(&actor.resources, |e2, r| {
                e2.write_str(&r.name);
                e2.write_str(&r.operation);
                e2.write_u8(r.op_kind);
                e2.write_opt(&r.query, |e3, q| e3.write_str(q));
                e2.write_expr(&r.argument);
                e2.write_opt(&r.when, Encoder::write_expr);
                e2.write_opt(&r.watch, Encoder::write_expr);
                e2.write_opt(&r.ready, |e3, s| e3.write_str(s));
                e2.write_opt(&r.family, |e3, f| {
                    e3.write_str(&f.key);
                    e3.write_u32(f.max_instances);
                });
                e2.write_opt(&r.cursor, |e3, c| {
                    e3.write_opt(&c.revision, |e4, s| e4.write_str(s));
                    e3.write_str(&c.input);
                    e3.write_str(&c.items);
                    e3.write_str(&c.key);
                    e3.write_str(&c.next);
                    e3.write_str(&c.more);
                    e3.write_u32(c.max_pages);
                    e3.write_u32(c.max_items);
                    e3.write_u32(c.max_bytes);
                });
                e2.write_opt(&r.cache, |e3, c| {
                    e3.write_u32(c.entries);
                    e3.write_u32(c.max_bytes);
                    e3.write_u32(c.stale_ms);
                });
                e2.write_vec(&r.data_parents, |e3, s| e3.write_str(s));
            });
            e.write_vec(&actor.resource_order, |e2, s| e2.write_str(s));
            e.write_vec(&actor.interactions, |e2, i| {
                e2.write_str(&i.name);
                e2.write_str(&i.action);
                e2.write_expr(&i.accept);
            });
            e.write_vec(&actor.actions, |e2, a| {
                e2.write_str(&a.name);
                e2.write_opt(&a.scope, |e3, &s| e3.write_u32(s));
                e2.write_u8(a.concurrency);
                e2.write_u8(a.lifetime);
                e2.write_vec(&a.params, |e3, p| e3.write_str(p));
                e2.write_vec(&a.body, Encoder::write_stmt);
            });
            e.write_vec(&actor.view, Encoder::write_node);
        });
        e.write_vec(&program.style_params, |e, p| {
            e.write_str(&p.name);
            e.write_str(&p.unit);
            if include_v7_style_bounds {
                e.write_f64(p.min);
                e.write_f64(p.max);
            }
        });
        if include_v9_conv_tables {
            e.write_vec(&program.type_table, |e2, ty| e2.write_type_spec(ty));
            let (zone_start_utc, zone_end_utc) = program
                .zone_tables
                .first()
                .map(|z| (z.start_utc, z.end_utc))
                .unwrap_or((0, 0));
            e.write_i64(zone_start_utc);
            e.write_i64(zone_end_utc);
            e.write_vec(&program.zone_tables, |e2, z| {
                e2.write_str(&z.name);
                e2.write_i32(z.initial_offset);
                e2.write_vec(&z.transitions, |e3, t| {
                    e3.write_i64(t.at);
                    e3.write_i32(t.offset);
                });
            });
        }
        if include_v10_capabilities {
            e.write_vec(&program.capabilities, |e2, (name, store, field)| {
                e2.write_str(name);
                e2.write_str(store);
                e2.write_str(field);
            });
        }
        if include_v11_layout {
            e.write_vec(&program.actors, |e2, actor| {
                e2.write_bool(actor.headless);
                e2.write_vec(&actor.surfaces, |e3, (slot_name, nodes)| {
                    e3.write_str(slot_name);
                    e3.write_vec(nodes, Encoder::write_node);
                });
            });
        }
        if include_v12_store_schemas {
            e.write_vec(&program.store_field_types, |e2, field_types| {
                e2.write_vec(field_types, Encoder::write_type_spec);
            });
        }
    }

    pub fn encode_program(program: &Program) -> Vec<u8> {
        let needs_v13 = program
            .scalars
            .iter()
            .any(|(_, spec)| matches!(spec, ScalarSpec::CurrencyCode | ScalarSpec::Zone { .. }));
        let needs_v12 = needs_v13 || !program.store_field_types.is_empty();
        let needs_v11 = needs_v12
            || program
                .actors
                .iter()
                .any(|a| a.headless || !a.surfaces.is_empty());
        let needs_v10 = needs_v11 || !program.capabilities.is_empty();
        let needs_v9 =
            needs_v10 || !program.type_table.is_empty() || !program.zone_tables.is_empty();
        let mut body = Encoder::with_string_table();
        body.formatting = needs_v13;
        write_program_body(
            &mut body, program, true, true, needs_v9, needs_v10, needs_v11, needs_v12,
        );
        let table = body.string_table.take().map(|(t, _)| t).unwrap_or_default();

        let mut out = Encoder::new();
        out.buf.extend_from_slice(&WIR_MAGIC);
        if needs_v12 {
            out.write_u32(if needs_v13 {
                WIR_FORMATTING_VERSION
            } else {
                WIR_STORE_SCHEMA_VERSION
            });
            out.write_u8(u8::from(program.value_profile == ValueProfile::Complete));
        } else if needs_v11 {
            out.write_u32(WIR_LAYOUT_VERSION);
            out.write_u8(u8::from(program.value_profile == ValueProfile::Complete));
        } else if needs_v10 {
            out.write_u32(WIR_CAP_TABLE_VERSION);
            out.write_u8(u8::from(program.value_profile == ValueProfile::Complete));
        } else if needs_v9 {
            out.write_u32(WIR_CONV_VERSION);
            out.write_u8(u8::from(program.value_profile == ValueProfile::Complete));
        } else if program.value_profile == ValueProfile::Complete {
            out.write_u32(WIR_PROFILE_VERSION);
            out.write_u8(1);
        } else {
            out.write_u32(WIR_VERSION);
        }
        out.write_vec(&table, |e, s| e.write_inline_str(s));
        out.buf.extend_from_slice(&body.buf);
        out.into_bytes()
    }

    pub fn encode_program_v11(program: &Program) -> Vec<u8> {
        let mut body = Encoder::with_string_table();
        write_program_body(&mut body, program, true, true, true, true, true, false);
        let table = body.string_table.take().map(|(t, _)| t).unwrap_or_default();

        let mut out = Encoder::new();
        out.buf.extend_from_slice(&WIR_MAGIC);
        out.write_u32(WIR_LAYOUT_VERSION);
        out.write_u8(u8::from(program.value_profile == ValueProfile::Complete));
        out.write_vec(&table, |e, s| e.write_inline_str(s));
        out.buf.extend_from_slice(&body.buf);
        out.into_bytes()
    }

    pub fn encode_program_v5(program: &Program) -> Vec<u8> {
        let mut body = Encoder::with_string_table();
        write_program_body(&mut body, program, true, false, false, false, false, false);
        let table = body.string_table.take().map(|(t, _)| t).unwrap_or_default();

        let mut out = Encoder::new();
        out.buf.extend_from_slice(&WIR_MAGIC);
        out.write_u32(WIR_VERSION_V5);
        out.write_vec(&table, |e, s| e.write_inline_str(s));
        out.buf.extend_from_slice(&body.buf);
        out.into_bytes()
    }

    pub fn encode_program_v4(program: &Program) -> Vec<u8> {
        let mut body = Encoder::with_string_table();
        write_program_body(&mut body, program, false, false, false, false, false, false);
        let table = body.string_table.take().map(|(t, _)| t).unwrap_or_default();

        let mut out = Encoder::new();
        out.buf.extend_from_slice(&WIR_MAGIC);
        out.write_u32(WIR_VERSION_V4);
        out.write_vec(&table, |e, s| e.write_inline_str(s));
        out.buf.extend_from_slice(&body.buf);
        out.into_bytes()
    }

    pub fn encode_program_v3(program: &Program) -> Vec<u8> {
        let mut e = Encoder::new();
        e.buf.extend_from_slice(&WIR_MAGIC);
        e.write_u32(WIR_VERSION_V3);
        write_program_body(&mut e, program, false, false, false, false, false, false);
        e.into_bytes()
    }

    pub fn encode_event_input(event: &EventInput) -> Vec<u8> {
        let mut e = Encoder::new();
        match event {
            EventInput::DomEvent {
                listener_id,
                payload,
            } => {
                e.write_u8(0);
                e.write_u32(*listener_id);
                macro_rules! write_field {
                    (str, $v:ident) => {
                        e.write_str($v)
                    };
                    (bool, $v:ident) => {
                        e.write_bool(*$v)
                    };
                    (optional_f64, $v:ident) => {
                        e.write_opt($v, |enc, &n| enc.write_f64(n))
                    };
                    (f64, $v:ident) => {
                        e.write_f64(*$v)
                    };
                    (u8, $v:ident) => {
                        e.write_u8(*$v)
                    };
                    (u32, $v:ident) => {
                        e.write_u32(*$v)
                    };
                    (i32, $v:ident) => {
                        e.write_i32(*$v)
                    };
                }
                macro_rules! write_payload {
                    ($($tag:literal $kind:ident { $($field:ident : $wire:ident),+ })+) => {
                        match payload {
                            $( EventPayload::$kind { $($field),+ } => {
                                e.write_u8($tag);
                                $( write_field!($wire, $field); )+
                            } )+
                        }
                    };
                }
                wodget_dom_vocab::dom_event_payloads!(write_payload);
            }
            EventInput::DragDrop {
                source_node_id,
                target_node_id,
            } => {
                e.write_u8(1);
                e.write_u32(*source_node_id);
                e.write_u32(*target_node_id);
            }
        }
        e.into_bytes()
    }

    pub fn encode_deliver_response(effect_id: u32, json: &str) -> Vec<u8> {
        let mut e = Encoder::new();
        e.write_u32(effect_id);
        e.write_str(json);
        e.into_bytes()
    }

    pub fn encode_deliver_tagged_response(
        effect_id: u32,
        variant: &str,
        raw_json: &str,
    ) -> Vec<u8> {
        let mut e = Encoder::new();
        e.write_u32(effect_id);
        e.write_str(variant);
        e.write_str(raw_json);
        e.into_bytes()
    }

    pub fn encode_deliver_error(effect_id: u32, code: &str, message: &str) -> Vec<u8> {
        let mut e = Encoder::new();
        e.write_u32(effect_id);
        e.write_str(code);
        e.write_str(message);
        e.into_bytes()
    }

    pub fn encode_deliver_store_update(input: &StoreUpdateInput) -> Vec<u8> {
        let mut e = Encoder::new();
        e.write_str(&input.store);
        e.write_str(&input.field);
        e.write_u32(input.relay_seq);
        e.write_str(&input.value_json);
        e.into_bytes()
    }

    pub fn encode_deliver_store_update_batch(updates: &[StoreUpdateInput]) -> Vec<u8> {
        let mut e = Encoder::new();
        e.write_vec(updates, |e, input| {
            e.write_str(&input.store);
            e.write_str(&input.field);
            e.write_u32(input.relay_seq);
            e.write_str(&input.value_json);
        });
        e.into_bytes()
    }

    /// Encodes a borrowed slice of B06 store updates into `buf` (clearing `buf`
    /// while preserving its existing capacity), producing bytes identical to
    /// [`encode_deliver_store_update_batch`] without per-item `String` cloning.
    pub fn encode_deliver_store_update_batch_into(
        buf: &mut Vec<u8>,
        updates: &[StoreUpdateRef<'_>],
    ) {
        buf.clear();
        let estimated = 4usize.saturating_add(updates.iter().fold(0usize, |acc, input| {
            acc.saturating_add(16)
                .saturating_add(input.store.len())
                .saturating_add(input.field.len())
                .saturating_add(input.value_json.len())
        }));
        if buf.capacity() < estimated {
            buf.reserve(estimated - buf.len());
        }
        let count = u32::try_from(updates.len()).unwrap_or(u32::MAX);
        buf.extend_from_slice(&count.to_le_bytes());
        for input in updates {
            let store_len = u32::try_from(input.store.len()).unwrap_or(u32::MAX);
            buf.extend_from_slice(&store_len.to_le_bytes());
            buf.extend_from_slice(input.store.as_bytes());
            let field_len = u32::try_from(input.field.len()).unwrap_or(u32::MAX);
            buf.extend_from_slice(&field_len.to_le_bytes());
            buf.extend_from_slice(input.field.as_bytes());
            buf.extend_from_slice(&input.relay_seq.to_le_bytes());
            let val_len = u32::try_from(input.value_json.len()).unwrap_or(u32::MAX);
            buf.extend_from_slice(&val_len.to_le_bytes());
            buf.extend_from_slice(input.value_json.as_bytes());
        }
    }

    pub fn encode_deliver_invalidation(input: &InvalidationInput) -> Vec<u8> {
        let mut e = Encoder::new();
        e.write_str(&input.operation);
        e.write_u32(input.relay_seq);
        e.write_bool(input.is_late);
        e.into_bytes()
    }

    pub fn encode_response_frame(
        patches: &[PatchOp],
        effects: &[EffectIntent],
        telemetry: TelemetryStats,
    ) -> Vec<u8> {
        let mut e = Encoder::new();
        e.write_u32(FRAME_MAGIC);
        e.write_vec(patches, |e, patch| match patch {
            PatchOp::MountRoot {
                root_id,
                actor_idx,
                actor_name,
            } => {
                e.write_u8(OP_MOUNT_ROOT);
                e.write_u32(*root_id);
                e.write_u32(*actor_idx);
                e.write_str(actor_name);
            }
            PatchOp::CreateElement {
                node_id,
                tag,
                is_svg,
            } => {
                e.write_u8(OP_CREATE_ELEMENT);
                e.write_u32(*node_id);
                e.write_str(tag);
                e.write_bool(*is_svg);
            }
            PatchOp::CreateText { node_id, text } => {
                e.write_u8(OP_CREATE_TEXT);
                e.write_u32(*node_id);
                e.write_str(text);
            }
            PatchOp::SetText { node_id, text } => {
                e.write_u8(OP_SET_TEXT);
                e.write_u32(*node_id);
                e.write_str(text);
            }
            PatchOp::SetAttr {
                node_id,
                name,
                value,
            } => {
                e.write_u8(OP_SET_ATTR);
                e.write_u32(*node_id);
                e.write_str(name);
                e.write_str(value);
            }
            PatchOp::RemoveAttr { node_id, name } => {
                e.write_u8(OP_REMOVE_ATTR);
                e.write_u32(*node_id);
                e.write_str(name);
            }
            PatchOp::SetProp { node_id, prop } => {
                e.write_u8(OP_SET_PROP);
                e.write_u32(*node_id);
                match prop {
                    PropValue::Value(v) => {
                        e.write_u8(0);
                        e.write_str(v);
                    }
                    PropValue::Checked(b) => {
                        e.write_u8(1);
                        e.write_bool(*b);
                    }
                    PropValue::Disabled(b) => {
                        e.write_u8(2);
                        e.write_bool(*b);
                    }
                    PropValue::Hidden(b) => {
                        e.write_u8(3);
                        e.write_bool(*b);
                    }
                    PropValue::Inert(b) => {
                        e.write_u8(4);
                        e.write_bool(*b);
                    }
                    PropValue::ReadOnly(b) => {
                        e.write_u8(5);
                        e.write_bool(*b);
                    }
                    PropValue::Required(b) => {
                        e.write_u8(6);
                        e.write_bool(*b);
                    }
                    PropValue::Open(b) => {
                        e.write_u8(7);
                        e.write_bool(*b);
                    }
                }
            }
            PatchOp::SetEventListener {
                node_id,
                event_name,
                listener_id,
                policy_flags,
            } => {
                e.write_u8(OP_SET_EVENT_LISTENER);
                e.write_u32(*node_id);
                e.write_str(event_name);
                e.write_u32(*listener_id);
                e.write_u8(*policy_flags);
            }
            PatchOp::InsertChild {
                parent_id,
                child_id,
                before_id,
            } => {
                e.write_u8(OP_INSERT_CHILD);
                e.write_u32(*parent_id);
                e.write_u32(*child_id);
                e.write_u32(*before_id);
            }
            PatchOp::RemoveNode { node_id } => {
                e.write_u8(OP_REMOVE_NODE);
                e.write_u32(*node_id);
            }
            PatchOp::SyncDialog {
                node_id,
                open,
                modal,
            } => {
                e.write_u8(OP_SYNC_DIALOG);
                e.write_u32(*node_id);
                e.write_bool(*open);
                e.write_bool(*modal);
            }
            PatchOp::SyncPopover { node_id, open } => {
                e.write_u8(OP_SYNC_POPOVER);
                e.write_u32(*node_id);
                e.write_bool(*open);
            }
            PatchOp::FocusNode {
                node_id,
                prevent_scroll,
            } => {
                e.write_u8(OP_FOCUS_NODE);
                e.write_u32(*node_id);
                e.write_bool(*prevent_scroll);
            }
            PatchOp::SyncHost {
                node_id,
                operation,
                listener_id,
                arg_json,
            } => {
                e.write_u8(OP_SYNC_HOST);
                e.write_u32(*node_id);
                e.write_str(operation);
                e.write_u32(*listener_id);
                e.write_str(arg_json);
            }
            PatchOp::BindRoot {
                root_id,
                actor_idx,
                actor_name,
                expected_child_count,
            } => {
                e.write_u8(OP_BIND_ROOT);
                e.write_u32(*root_id);
                e.write_u32(*actor_idx);
                e.write_str(actor_name);
                e.write_u32(*expected_child_count);
            }
            PatchOp::BindNode {
                node_id,
                parent_id,
                child_index,
                kind,
                tag,
                expected_child_count,
            } => {
                e.write_u8(OP_BIND_NODE);
                e.write_u32(*node_id);
                e.write_u32(*parent_id);
                e.write_u32(*child_index);
                e.write_u8(*kind);
                e.write_str(tag);
                e.write_u32(*expected_child_count);
            }
            PatchOp::MountSlotRoot {
                root_id,
                actor_idx,
                slot_id,
                actor_name,
            } => {
                e.write_u8(OP_MOUNT_SLOT_ROOT);
                e.write_u32(*root_id);
                e.write_u32(*actor_idx);
                e.write_str(slot_id);
                e.write_str(actor_name);
            }
            PatchOp::BindSlotRoot {
                root_id,
                actor_idx,
                slot_id,
                actor_name,
                expected_child_count,
            } => {
                e.write_u8(OP_BIND_SLOT_ROOT);
                e.write_u32(*root_id);
                e.write_u32(*actor_idx);
                e.write_str(slot_id);
                e.write_str(actor_name);
                e.write_u32(*expected_child_count);
            }
        });
        write_effects_and_telemetry(&mut e, effects, telemetry);
        e.into_bytes()
    }

    fn write_effects_and_telemetry(
        e: &mut Encoder,
        effects: &[EffectIntent],
        telemetry: TelemetryStats,
    ) {
        e.write_vec(effects, |e, eff| match eff {
            EffectIntent::Fetch {
                effect_id,
                actor_idx,
                op_kind,
                operation,
                body_json,
            } => {
                e.write_u8(EFFECT_FETCH);
                e.write_u32(*effect_id);
                e.write_u32(*actor_idx);
                e.write_u8(*op_kind);
                e.write_str(operation);
                e.write_str(body_json);
            }
            EffectIntent::Cancel { effect_id } => {
                e.write_u8(EFFECT_CANCEL);
                e.write_u32(*effect_id);
            }
            EffectIntent::Timer {
                effect_id,
                delay_ms,
            } => {
                e.write_u8(EFFECT_TIMER);
                e.write_u32(*effect_id);
                e.write_u32(*delay_ms);
            }
            EffectIntent::RelayStoreWrite {
                actor_idx,
                tx_id,
                capability,
                store,
                field,
                value_json,
            } => {
                if *tx_id > 0 {
                    e.write_u8(EFFECT_RELAY_STORE_TX);
                    e.write_u32(*actor_idx);
                    e.write_u32(*tx_id);
                } else {
                    e.write_u8(EFFECT_RELAY_STORE);
                    e.write_u32(*actor_idx);
                }
                e.write_str(capability);
                e.write_str(store);
                e.write_str(field);
                e.write_str(value_json);
            }
            EffectIntent::RelayInvalidate {
                actor_idx,
                operation,
                when_tag,
            } => {
                e.write_u8(EFFECT_RELAY_INVALIDATE);
                e.write_u32(*actor_idx);
                e.write_str(operation);
                e.write_opt(when_tag, |enc, tag| enc.write_str(tag));
            }
        });
        e.write_u32(telemetry.vdom_nodes_live);
        e.write_u32(telemetry.patches_emitted);
        e.write_u32(telemetry.effects_emitted);
        e.write_u32(telemetry.active_effects);
        e.write_u32(telemetry.actions_total);
        e.write_u32(telemetry.renders_total);
        e.write_u32(telemetry.state_commits_total);
    }

    pub fn encode_ssr_frame(
        chunks: &[SsrChunk],
        effects: &[EffectIntent],
        telemetry: TelemetryStats,
    ) -> Vec<u8> {
        let mut e = Encoder::new();
        e.write_u32(SSR_FRAME_MAGIC);
        e.write_vec(chunks, |e, chunk| {
            e.write_u32(chunk.actor_idx);
            e.write_str(&chunk.slot_id);
            e.write_str(&chunk.actor_name);
            e.write_str(&chunk.html);
        });
        write_effects_and_telemetry(&mut e, effects, telemetry);
        e.into_bytes()
    }

    pub fn encode_ssr_context(ctx: &SsrContext) -> Vec<u8> {
        let mut e = Encoder::new();
        e.write_str(&ctx.base_path);
        e.write_str(&ctx.profile);
        e.write_vec(&ctx.assets, |e, (sym, path)| {
            e.write_str(sym);
            e.write_str(path);
        });
        e.write_vec(&ctx.route_ops, |e, op| {
            e.write_str(&op.op_name);
            e.write_str(&op.cfg_json);
        });
        e.write_vec(&ctx.actor_external_ops, |e, actor_ops| {
            e.write_vec(actor_ops, |e2, op| {
                e2.write_str(&op.op_name);
                e2.write_vec(&op.allowed_hosts, |e3, host| e3.write_str(host));
            });
        });
        e.write_vec(&ctx.actor_route_ops, |e, actor_ops| {
            e.write_vec(actor_ops, |e2, op| {
                e2.write_str(&op.op_name);
                e2.write_str(&op.cfg_json);
            });
        });
        e.into_bytes()
    }
}

#[cfg(test)]
mod profile_frames {
    use super::*;

    #[test]
    fn complete_response_frames_preserve_values_and_enforce_framing() {
        let text = "x".repeat(MAX_STR_BYTES + 1);
        let complete = ValueProfile::Complete;
        let ordinary = encode::encode_deliver_response(3, &text);
        assert_eq!(decode_deliver_response(&ordinary), Err(ERR_LIMIT_EXCEEDED));
        let (id, value) = decode_deliver_response_with_profile(&ordinary, complete).unwrap();
        assert_eq!((id, value.as_str()), (3, text.as_str()));
        let mut tagged = encode::encode_deliver_tagged_response(3, "Ok", &text);
        assert_eq!(
            decode_deliver_tagged_response(&tagged),
            Err(ERR_LIMIT_EXCEEDED)
        );
        let (id, variant, value) =
            decode_deliver_tagged_response_with_profile(&tagged, complete).unwrap();
        assert_eq!(
            (id, variant.as_str(), value.as_str()),
            (3, "Ok", text.as_str())
        );
        tagged.pop();
        assert_eq!(
            decode_deliver_tagged_response_with_profile(&tagged, complete),
            Err(ERR_TRUNCATED)
        );
    }
}
