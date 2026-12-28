//! Lowering of a checked program to a flow graph (IFC-FLOW2 and IFC-FLOW3,
//! LAB-041 and LAB-042).
//!
//! One pass over the typed IR produces a [`kernel::Graph`] whose nodes are
//! [`Place`]s. No expression label is read: the graph is built from expression
//! structure, statements and the view tree, and falls back to an expression's
//! recorded source dependencies only for a local the walk has no binding for.
//!
//! The graph is flow-insensitive per place and never removes a fact. Where the
//! walk cannot follow a write it sends the value to [`Place::Lost`]; where it
//! cannot say what a read observes it reads [`Place::Unknown`]. Resolution
//! turns both into `unsupported` for the rules they touch, never into a pass.
//!
//! That this graph over-approximates the dependencies of the emitted program
//! is an unproved target. It is covered by tests, which are test evidence.
use super::contract::{Contract, Endpoint, Segment};
use super::kernel::{Edge, Graph, NodeId, Seg, Step};
use super::sites::Sites;
use super::vocabulary::{
    AdapterEffect, HostEffect, LifecyclePort, OperationKind, PortRole, host_adapter_effect,
    operation_kind, port_role,
};
use crate::ast::{self, Span, Type};
use crate::check::Policy;
use crate::ir::{self, Expr, ExprKind, SourceRef, Statement};
use crate::providers::host::HostAdapter;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Maximum number of distinct required list-structure projection paths per
/// capability request payload. Exceeding this bound fails closed with
/// `FLOW_CONTRACT_INCOMPLETE` rather than silently omitting list cardinality
/// protection.
pub(crate) const MAX_LIST_PROJECTION_PATHS: usize = 256;

/// Maximum list-container prefix depth whose `Select... + Whole + Wrap...`
/// projection preserves element-vs-container separation under `kernel::MAX_PATH`.
pub(crate) fn max_list_projection_depth() -> usize {
    crate::limits::flow_contract_path().min(super::kernel::MAX_PATH.saturating_sub(1))
}

/// Compact interned symbol for actor/field/capability/action/store names during lowering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Sym(u32);

#[derive(Default)]
struct Interner {
    ids: HashMap<String, Sym>,
    strings: Vec<String>,
}

impl Interner {
    fn intern(&mut self, s: &str) -> Sym {
        if let Some(&sym) = self.ids.get(s) {
            return sym;
        }
        let sym = Sym(self.strings.len() as u32);
        let owned = s.to_owned();
        self.strings.push(owned.clone());
        self.ids.insert(owned, sym);
        sym
    }

    fn get(&self, s: &str) -> Option<Sym> {
        self.ids.get(s).copied()
    }

    fn resolve(&self, sym: Sym) -> &str {
        &self.strings[sym.0 as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MemberOwner {
    Resource(Sym),
    Action(Sym),
    State(Sym),
    Interaction(Sym),
    Editor(Editor),
    Static(&'static str),
}

impl MemberOwner {
    fn to_string_with(self, interner: &Interner) -> String {
        match self {
            Self::Resource(name) => format!("resource:{}", interner.resolve(name)),
            Self::Action(name) => format!("action:{}", interner.resolve(name)),
            Self::State(name) => format!("state:{}", interner.resolve(name)),
            Self::Interaction(name) => format!("interaction:{}", interner.resolve(name)),
            Self::Editor(Editor::Any) => "editors".to_owned(),
            Self::Editor(Editor::Unnamed) => "editor".to_owned(),
            Self::Editor(Editor::Named(declaration)) => format!("editor:{declaration}"),
            Self::Static(s) => s.to_owned(),
        }
    }
}

/// Internal `Copy` place representation using `Sym(u32)` IDs; resolved back
/// into owned [`Place`] only once at the end of lowering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum InternedPlace {
    State {
        actor: Sym,
        scope: Option<usize>,
        name: Sym,
    },
    Store {
        store: Sym,
        field: Sym,
    },
    StoreRaw(Sym),
    Member {
        actor: Sym,
        owner: MemberOwner,
        member: &'static str,
    },
    Request {
        actor: Sym,
        capability: Sym,
    },
    RequestPayload {
        actor: Sym,
        capability: Sym,
    },
    RequestListStructure {
        actor: Sym,
        capability: Sym,
    },
    RequestOccurrence {
        actor: Sym,
        capability: Sym,
    },
    Port {
        actor: Sym,
        capability: Sym,
        port: LifecyclePort,
    },
    Called {
        actor: Sym,
        action: Sym,
    },
    Parameter {
        actor: Sym,
        action: Sym,
        name: Sym,
    },
    Site(Sym),
    Derived {
        actor: Sym,
        index: usize,
    },
    Effect(HostEffect),
    DirectEffect(HostEffect),
    Preference(Sym),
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
    Temp(usize),
}

impl InternedPlace {
    fn materialize(self, interner: &Interner) -> Place {
        match self {
            Self::State { actor, scope, name } => Place::State {
                actor: interner.resolve(actor).to_owned(),
                scope,
                name: interner.resolve(name).to_owned(),
            },
            Self::Store { store, field } => Place::Store(format!(
                "{}.{}",
                interner.resolve(store),
                interner.resolve(field)
            )),
            Self::StoreRaw(name) => Place::Store(interner.resolve(name).to_owned()),
            Self::Member {
                actor,
                owner,
                member,
            } => Place::Member {
                actor: interner.resolve(actor).to_owned(),
                owner: owner.to_string_with(interner),
                member,
            },
            Self::Request { actor, capability } => Place::Request {
                actor: interner.resolve(actor).to_owned(),
                capability: interner.resolve(capability).to_owned(),
            },
            Self::RequestPayload { actor, capability } => Place::RequestPayload {
                actor: interner.resolve(actor).to_owned(),
                capability: interner.resolve(capability).to_owned(),
            },
            Self::RequestListStructure { actor, capability } => Place::RequestListStructure {
                actor: interner.resolve(actor).to_owned(),
                capability: interner.resolve(capability).to_owned(),
            },
            Self::RequestOccurrence { actor, capability } => Place::RequestOccurrence {
                actor: interner.resolve(actor).to_owned(),
                capability: interner.resolve(capability).to_owned(),
            },
            Self::Port {
                actor,
                capability,
                port,
            } => Place::Port {
                actor: interner.resolve(actor).to_owned(),
                capability: interner.resolve(capability).to_owned(),
                port,
            },
            Self::Called { actor, action } => Place::Called {
                actor: interner.resolve(actor).to_owned(),
                action: interner.resolve(action).to_owned(),
            },
            Self::Parameter {
                actor,
                action,
                name,
            } => Place::Parameter {
                actor: interner.resolve(actor).to_owned(),
                action: interner.resolve(action).to_owned(),
                name: interner.resolve(name).to_owned(),
            },
            Self::Site(id) => Place::Site(interner.resolve(id).to_owned()),
            Self::Derived { actor, index } => Place::Derived {
                actor: interner.resolve(actor).to_owned(),
                index,
            },
            Self::Effect(effect) => Place::Effect(effect),
            Self::DirectEffect(effect) => Place::DirectEffect(effect),
            Self::Preference(id) => Place::Preference(interner.resolve(id).to_owned()),
            Self::Navigation => Place::Navigation,
            Self::Layers => Place::Layers,
            Self::Keys => Place::Keys,
            Self::Focus => Place::Focus,
            Self::Pointer => Place::Pointer,
            Self::Scroll => Place::Scroll,
            Self::Selection => Place::Selection,
            Self::Layout => Place::Layout,
            Self::Attachments => Place::Attachments,
            Self::Documents => Place::Documents,
            Self::Lost => Place::Lost,
            Self::Unknown => Place::Unknown,
            Self::Temp(id) => Place::Temp(id),
        }
    }
}

/// Largest graph the lowering builds before it reports exhaustion.
pub const MAX_GRAPH_EDGES: usize = crate::limits::DEFAULT.flow_graph_edges;
// Walk steps allowed per admitted edge are configured independently. The walk
// visits an awaiting loop body twice, so its cost can outgrow the retained graph.

/// An abstract value wider or deeper than this is given a node of its own.
const WIDE: usize = 48;
const DEEP: usize = 16;

/// What one graph node stands for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    State {
        actor: String,
        scope: Option<usize>,
        name: String,
    },
    /// A shared store field, `store.field`.
    Store(String),
    /// A member of a resource (`data`, `content`, `status`), of an action, of
    /// a state field (`written`) or of an actor's editors (`held`, one place
    /// for each [`Editor`]).
    Member {
        actor: String,
        owner: String,
        member: &'static str,
    },
    /// Everything one actor delivers to one capability's request port (both
    /// payload data and occurrence control).
    Request {
        actor: String,
        capability: String,
    },
    /// Payload data delivered by one actor to one capability's request port,
    /// separate from invocation occurrence control (`RequestOccurrence`).
    RequestPayload {
        actor: String,
        capability: String,
    },
    /// Whole-list structural facts (cardinality, filtering, conditional list
    /// choice) projected via `Step::Whole` from `RequestPayload` at each list
    /// path in the capability's input schema, separate from element payloads.
    RequestListStructure {
        actor: String,
        capability: String,
    },
    /// Whether, when, and how many times one actor invokes one capability
    /// (`pc`, branching, loops, cancellation, refresh/invalidation), separate
    /// from payload values (`RequestPayload`).
    RequestOccurrence {
        actor: String,
        capability: String,
    },
    /// What one inbound lifecycle port of a capability delivers to an actor.
    Port {
        actor: String,
        capability: String,
        port: LifecyclePort,
    },
    /// Whether an action runs.
    Called {
        actor: String,
        action: String,
    },
    Parameter {
        actor: String,
        action: String,
        name: String,
    },
    /// A named user-input site.
    Site(String),
    Derived {
        actor: String,
        index: usize,
    },
    Effect(HostEffect),
    /// Direct non-capability writers into a [`HostEffect`] (for example DOM
    /// `external:*` / `route:*` attributes, inline asset fetches, fallback
    /// `history_watch`, and `session_end` / `preference_read`), connected to
    /// [`Place::Effect`] so `forbid host_effect` still sees every writer while
    /// `allow_only` on a specific `Selectable` host adapter can forbid direct
    /// bypasses without falsely flagging the explicitly allowed capability.
    DirectEffect(HostEffect),
    /// What the browser holds under one preference storage identity.
    Preference(String),
    /// Whether the page navigates: what each navigation guard of the page
    /// was given, and each navigation the page was asked to make. Exists
    /// only where some actor shows a guard.
    Navigation,
    /// Which modal dialog and which popup, if any, is on top of the page:
    /// what decides whether each `<dialog>` and each popup of any actor is
    /// shown. Exists only where some actor's view holds one.
    Layers,
    /// Whether a key press reaches the shortcut views of the page: what each
    /// shortcut view of the page was given, and what each event policy of
    /// the page reads with what shows its element. Exists only where some
    /// actor shows a shortcut view.
    Keys,
    /// Where the page moves focus on its own, and so which element the
    /// person's next key presses and typed text reach, whether a shortcut
    /// view sees them, and whether a `focuswithin` handler is told that focus
    /// left it: what shows each element that takes focus when it is mounted
    /// or names where focus goes when the focused element is removed, what
    /// decides which control of a form is first invalid, and every request
    /// to a `focus` capability. Exists only where the page can move focus so
    /// (`focusing`).
    Focus,
    /// Whether a pointer press is captured: what decides the delivery of
    /// each `on:pointerdown` handler of the page, after which the runtime
    /// captures the pointer for that element. Exists only where some element
    /// has an `on:pointerdown` handler.
    Pointer,
    /// What the program scrolls into view: every request to a `scroll_to`
    /// or `focus` capability, what shows each element that takes focus when
    /// it is mounted, and what decides which control of a form is first
    /// invalid. Exists only where some actor shows a `visibility` view
    /// (`scrolled`). It does not reach `asset_request`: an image that loads
    /// lazily is taken to be requested whenever it is shown, as one that
    /// loads at once is.
    Scroll,
    /// Native Selection replaced by editor/view commands and focus moves.
    /// Present only for reader-v2 observers; legacy graphs are unchanged.
    Selection,
    /// Dynamic numeric layout parameters may affect native targeting anywhere
    /// on the page. The shared dependency deliberately loses actor precision.
    Layout,
    /// The page's count of `document_editor` attachments, which numbers each
    /// editor view as it is mounted: what decides the mount of every editor
    /// view of the page. Exists only where some actor shows one.
    Attachments,
    /// The page's document retention ledger: every part of every value that
    /// holds a document, in any actor. Exists only where the program's types
    /// can hold one.
    Documents,
    /// Values written somewhere the lowering does not model.
    Lost,
    /// Values read from somewhere the lowering does not model.
    Unknown,
    Temp(usize),
}

/// What a document view does with the value it is given, beyond showing it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentUse {
    /// Links in the document are followed by invoking the actor's own
    /// navigation capabilities.
    pub links: bool,
    /// Images in the document are requested as bundled assets.
    pub images: bool,
}

/// The document use of a capability, decided by the backend from its admitted
/// binding and operation kind.
pub type ReaderLinks<'a> =
    &'a dyn Fn(&crate::providers::Binding, ast::OperationKind) -> DocumentUse;

pub struct Lowered {
    pub graph: Graph,
    pub places: BTreeMap<Place, NodeId>,
    /// Source positions edges refer to by index.
    pub spans: Vec<Span>,
    /// Requests an actor makes without the `uses` grant, or to a capability
    /// the policy does not describe. Any entry makes the analysis incomplete:
    /// the authority check has already rejected such a program, so an entry
    /// means the lowering and that check disagree.
    pub ungranted: BTreeSet<(String, String)>,
    /// Components some actor instantiates, by source identity.
    pub instantiated: BTreeSet<String>,
    /// An instance of a generic component was walked whose declaration was
    /// not identified. Every generic component then counts as instantiated.
    pub unplaced_generic: bool,
    pub overflow: bool,
    /// True when required list-structure projections for an `allow_only`
    /// capability selection exceeded [`MAX_LIST_PROJECTION_PATHS`] or
    /// [`max_list_projection_depth()`]; analysis must fail closed with
    /// `FLOW_CONTRACT_INCOMPLETE`.
    pub list_projection_overflow: bool,
    /// Exact sorted list-structure projection paths wired from
    /// `Place::RequestPayload` to `Place::RequestListStructure` per
    /// `(actor, capability)`.
    pub list_projections: BTreeMap<(String, String), Vec<Vec<Seg>>>,
}

type Val = Vec<(NodeId, Vec<Step>)>;

/// Which editor views of one actor a place stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Editor {
    /// Any of them. Every editor of the actor reports what is here, and
    /// every editor capability of the actor returns it.
    Any,
    /// The editor views that carry no `ref`. No command can name one.
    Unnamed,
    /// The editor views mounted under one reference declaration of the
    /// actor, by its index. A keyed declaration is one place for all its keys.
    Named(usize),
}

/// The reference declarations `expr` can name, when every alternative is a
/// reference the actor itself declares. `None` for anything else: a derived
/// value, a local, a parameter, a reference owned by a component instance.
fn named(expr: &Expr, out: &mut BTreeSet<usize>) -> bool {
    match &expr.kind {
        ExprKind::Reference {
            owner: None,
            declaration,
            ..
        } => {
            out.insert(*declaration);
            true
        }
        ExprKind::If(_, yes, no) => named(yes, out) && named(no, out),
        ExprKind::Let { body, .. } => named(body, out),
        _ => false,
    }
}

/// The editors a request to an editor service names: the `target` field of a
/// record written where the request is made.
fn targets(argument: &Expr) -> Option<BTreeSet<usize>> {
    let ExprKind::Record(fields) = &argument.kind else {
        return None;
    };
    let mut found = fields.iter().filter(|(name, _)| name == "target");
    let (_, target) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let mut out = BTreeSet::new();
    named(target, &mut out).then_some(out)
}

#[derive(Clone, Default)]
struct Env {
    locals: BTreeMap<Sym, Val>,
    payload: Option<Val>,
    /// The keys of the rows around this point of a view. The path of a
    /// component instance is a text made of them and of fixed text.
    path: Val,
    /// Inside an `<option>` that has no `value`: the browser reports its
    /// text as the value the option offers.
    option_text: bool,
}

impl Env {
    /// Inside a row with this key.
    fn keyed(&mut self, key: &Val) {
        let path = std::mem::take(&mut self.path);
        self.path = join(path, with(key, &[Step::Flatten]));
    }

    /// Inside an instance of a component. Its handlers are given the
    /// instance path as a hidden argument that says whose state they write.
    fn scoped(&self, scope_sym: Sym) -> Env {
        let mut inner = self.clone();
        inner.locals.insert(scope_sym, self.path.clone());
        inner
    }
}

fn push_step(all: &mut Vec<Step>, step: Step) {
    match (all.last_mut(), step) {
        (Some(Step::Flatten | Step::Control), Step::Flatten)
        | (Some(Step::Control), Step::Control) => (),
        (Some(last @ Step::Flatten), Step::Control) => *last = Step::Control,
        (_, other) => all.push(other),
    }
}

fn with(value: &Val, steps: &[Step]) -> Val {
    value
        .iter()
        .map(|(node, before)| {
            let mut all = before.clone();
            for step in steps {
                push_step(&mut all, step.clone());
            }
            (*node, all)
        })
        .collect()
}

fn join(mut left: Val, right: Val) -> Val {
    for item in right {
        if !left.contains(&item) {
            left.push(item);
        }
    }
    left
}

/// The `outcome<T>` a settled call hands on: the result under `Returned`,
/// any other arrival under the two arms that carry a failure, and every
/// arrival, as a whole, deciding which arm it is.
fn outcome(arrivals: &[(NodeId, bool)]) -> Val {
    let mut value = Val::new();
    for (node, fields) in arrivals {
        if *fields {
            value.push((*node, vec![Step::Wrap(variant("Returned"))]));
        } else {
            for arm in ["Failed", "Unknown"] {
                value.push((*node, vec![Step::Flatten, Step::Wrap(variant(arm))]));
            }
        }
        value.push((*node, vec![Step::Whole, Step::Control]));
    }
    value
}

/// Dynamic attributes that decide whether an element, and what is inside it,
/// can be interacted with. Admission closes the set of dynamic attribute
/// names (`DOM_ATTRIBUTE`); the others carry content or presentation.
const GATES: &[&str] = &[
    "disabled", "hidden", "inert", "readonly", "multiple", "open", "popover", "anchor",
];

/// Native events that report a pointer, key or focus gesture and nothing
/// about what the element holds. Opted-in control refusal additionally gates
/// payload-bearing focus/blur delivery on the draft's validity/composition.
/// Whether any other event occurs can depend
/// on what the element holds or offers: a `change` is reported only when the
/// selection or text differs, an image's `load` or `error` follows its
/// source, a form is validated before `submit`. The list is closed and names
/// the exceptions, so an event it does not name is treated as dependent.
const GESTURES: &[&str] = &[
    "click",
    "keydown",
    "keyup",
    "pointerdown",
    "pointermove",
    "pointerup",
    "pointercancel",
    "pointerenter",
    "pointerleave",
    "focus",
    "blur",
];

fn field(name: &str) -> Seg {
    Seg::Field(name.to_owned())
}

fn variant(name: &str) -> Seg {
    Seg::Variant(name.to_owned())
}

/// One projection for a default payload, independent of union width. The
/// existing kernel cannot select "any remaining variant", so Flatten safely
/// over-approximates: payload field/variant distinctions are lost here. The
/// default body is still visited exactly once, not copied per covered tag.
fn match_payload(value: &Val, pattern: &ir::MatchPattern, option: bool) -> Val {
    match pattern {
        ir::MatchPattern::Named(tag) => with(
            value,
            &[Step::Select(variant(if option && tag == "Some" {
                "some"
            } else {
                tag
            }))],
        ),
        ir::MatchPattern::Default => with(value, &[Step::Flatten]),
    }
}

fn resource_member(member: &str) -> &'static str {
    match member {
        "data" => "data",
        // A snapshot and the keyed entries carry the data and the status.
        "settled" | "entries" => "content",
        _ => "status",
    }
}

struct Lower<'a> {
    /// New touch-policy selector inputs; other CSS retains its existing model.
    touch_policy: bool,
    touch_attributes: BTreeSet<String>,
    touch_siblings: bool,
    policy: &'a Policy,
    bindings: &'a BTreeMap<String, crate::providers::Binding>,
    sites: &'a Sites,
    reader: ReaderLinks<'a>,
    asset_files: bool,
    max_edges: usize,
    components: &'a [ir::Component],
    functions: BTreeMap<&'a str, &'a ir::Function>,
    fn_cache: BTreeMap<(Sym, Vec<Val>), Val>,
    interner: Interner,
    places: HashMap<InternedPlace, NodeId>,
    place_keys: Vec<InternedPlace>,
    scope_syms: HashMap<usize, Sym>,
    out: Lowered,
    site: usize,
    temps: usize,
    /// Expressions, statements and view nodes visited so far.
    work: usize,
    max_work: usize,
    /// Actions that await, by actor: their continuations are guarded by the
    /// freshness of the fields the action captured.
    guarded: HashSet<(Sym, Sym)>,
    /// The handlers the action being lowered emits to.
    emitted: Vec<NodeId>,
    /// Actors whose editor views are told apart (`tells_apart`).
    apart: HashSet<Sym>,
    /// The editors each editor capability of an actor is used on, by actor
    /// and capability: the views of a `document_editor` capability, the
    /// targets of an `editor_command` or `editor_state` capability. A use the
    /// walk cannot identify adds [`Editor::Any`].
    aimed: HashMap<(Sym, Sym), BTreeSet<Editor>>,
    /// `document_editor` capabilities, by actor, that receive a request from
    /// anything but an editor view.
    loose: HashSet<(Sym, Sym)>,
    /// The drag roles the view walk found, by actor, interaction and role
    /// attribute.
    roles: HashSet<(Sym, Sym, &'static str)>,
    /// Some actor's view holds a `<dialog>` or a popup.
    layered: bool,
    /// The element identifiers the popups of an actor name as their anchor,
    /// by actor.
    anchors: HashMap<Sym, HashSet<Sym>>,
    dynamic_anchors: HashSet<Sym>,
    anchor_depth: usize,
    /// What every event policy of the page reads, with what shows the
    /// element that declares it (`shortcuts`).
    stopped: Val,
    /// Some actor's view shows a shortcut view (`Place::Keys`).
    shortcut: bool,
    /// The actors whose view holds a `<label>` (`labels`).
    labelled: HashSet<Sym>,
    /// How many `<label>` elements are around the element being walked.
    labelling: usize,
    /// The actors with a `<label>` that carries a `for` (`label`).
    label_for: HashSet<Sym>,
    /// The page can move focus on its own: some element carries a focusing
    /// attribute, some actor uses a `focus` capability, or some view holds a
    /// form, whose validation focuses its first invalid control
    /// (`Place::Focus`).
    focusing: bool,
    /// Some element of the page has an `on:pointerdown` handler
    /// (`Place::Pointer`).
    capturing: bool,
    /// Some actor shows a `visibility` view (`Place::Scroll`).
    scrolled: bool,
    /// Some actor observes document-wide native Selection through reader v2.
    selecting: bool,
    /// How many keyed references, or references a component instance owns,
    /// the walk has read so far (`budget`).
    reads: usize,
    /// The program is checked for `web-uix-1`, whose runtime validates
    /// forms itself (`validates`).
    native: bool,
    /// Record schemas by name, and the program's unions, for the types that
    /// can hold a document (`documents`) and list-structure projections.
    schemas: &'a BTreeMap<String, BTreeMap<String, Type>>,
    unions: &'a [ast::Union],
    /// Flow contract supplying `allow_only` partial field selections for exact
    /// list-structure projection derivation.
    contract: &'a Contract,
    /// Lazily built index of distinct `allow_only` allow-list selections by
    /// capability name so each distinct allow list is scanned at most once per
    /// lowering run.
    allow_projection_index: Option<AllowListProjectionIndex<'a>>,
    /// Memoized required list-structure projection paths per capability name.
    /// `Err(())` records that required coverage exceeded path count or depth
    /// bounds (fail-closed `list_projection_overflow`).
    required_list_cache: HashMap<String, Result<Vec<Vec<Seg>>, ()>>,
}

/// Partial `allow_only` field selections for one capability within a single
/// distinct allow list, paired with the allow list's `HostEffect` bitmask.
struct IndexedCapabilityAllow<'a> {
    effects_mask: u32,
    paths: Vec<&'a [Segment]>,
}

/// Indexed partial `allow_only` selections across distinct contract allow lists,
/// built lazily at most once per `Lower` run.
#[derive(Default)]
struct AllowListProjectionIndex<'a> {
    by_capability: HashMap<&'a str, Vec<IndexedCapabilityAllow<'a>>>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TrieEdge<'a> {
    Field(&'a str),
    Each,
    Variant(&'a str),
}

#[derive(Default)]
struct PathTrie<'a> {
    terminal: bool,
    children: BTreeMap<TrieEdge<'a>, PathTrie<'a>>,
}

fn host_effect_bit(effect: HostEffect) -> u32 {
    let idx = HostEffect::ALL
        .iter()
        .position(|candidate| *candidate == effect)
        .unwrap_or(0);
    1u32 << (idx as u32)
}

fn charge_work(work: &mut usize, max_work: usize, overflow: &mut bool, units: usize) -> bool {
    *work = work.saturating_add(units);
    if *work > max_work {
        *overflow = true;
    }
    *overflow
}

fn collect_uncovered_list_prefixes(
    node: &PathTrie<'_>,
    prefix: &mut Vec<Seg>,
    max_depth: usize,
    required: &mut BTreeSet<Vec<Seg>>,
    work: &mut usize,
    max_work: usize,
    overflow: &mut bool,
) -> Result<(), ()> {
    if charge_work(work, max_work, overflow, 1) {
        return Ok(());
    }
    // If an ancestor or this exact prefix is explicitly allowed as a whole,
    // neither this node nor any deeper list prefix is uncovered.
    if node.terminal {
        return Ok(());
    }
    if node.children.contains_key(&TrieEdge::Each) {
        if prefix.len() > max_depth {
            return Err(());
        }
        required.insert(prefix.clone());
        if required.len() > MAX_LIST_PROJECTION_PATHS {
            return Err(());
        }
    }
    for (edge, child) in &node.children {
        let seg = match *edge {
            TrieEdge::Field(name) => Seg::Field(name.to_owned()),
            TrieEdge::Each => Seg::Each,
            TrieEdge::Variant(name) => Seg::Variant(name.to_owned()),
        };
        prefix.push(seg);
        collect_uncovered_list_prefixes(
            child, prefix, max_depth, required, work, max_work, overflow,
        )?;
        prefix.pop();
        if *overflow {
            return Ok(());
        }
    }
    Ok(())
}

/// The role attributes of a typed drag interaction, each with the member of
/// the interaction that holds what elements in that role give it.
const DRAG_ROLES: &[(&str, &str)] = &[
    ("drag:surface", "surface"),
    ("drag:source", "dragged"),
    ("drag:target", "dropped"),
];

/// The attributes with which an element takes focus when it is mounted, or
/// names where focus goes when the focused element inside it is removed.
const FOCUSING: [&str; 3] = ["focus-on-mount", "autofocus", "focus-fallback"];

/// Whether a binding stores typed text as a document text, which the runtime
/// imports into the page's document store and so can refuse.
fn document_text(ty: &Type) -> bool {
    match ty {
        Type::DocText => true,
        Type::Option(inner) => matches!(**inner, Type::DocText),
        _ => false,
    }
}

/// Whether an element is a drag surface, typed or `web-legacy`.
fn surface(attributes: &BTreeMap<String, String>) -> bool {
    attributes.contains_key("drag:surface")
        || attributes
            .get("data-drag-scope")
            .is_some_and(|value| value == "true")
}

impl Lower<'_> {
    fn sym(&mut self, name: &str) -> Sym {
        self.interner.intern(name)
    }

    fn scope_sym(&mut self, instance: ir::UseId) -> Sym {
        if let Some(&sym) = self.scope_syms.get(&instance.0) {
            return sym;
        }
        let name = format!("$scope{}", instance.0);
        let sym = self.interner.intern(&name);
        self.scope_syms.insert(instance.0, sym);
        sym
    }

    fn place(&mut self, place: InternedPlace) -> NodeId {
        if let Some(&id) = self.places.get(&place) {
            return id;
        }
        let id = self.out.graph.nodes;
        self.out.graph.nodes += 1;
        self.places.insert(place, id);
        self.place_keys.push(place);
        id
    }

    fn direct_effect(&mut self, effect: HostEffect) -> NodeId {
        let key = InternedPlace::DirectEffect(effect);
        if let Some(&existing) = self.places.get(&key) {
            return existing;
        }
        let direct = self.place(key);
        let total = self.place(InternedPlace::Effect(effect));
        self.edge(direct, total, Vec::new());
        direct
    }

    fn has_sym(&self, set: &HashSet<Sym>, name: &str) -> bool {
        self.interner.get(name).is_some_and(|s| set.contains(&s))
    }

    /// Counts one visited expression, statement or view node. True once the
    /// walk or the graph is exhausted: the caller returns at once, and the
    /// analysis reports the contract incomplete whatever was built so far.
    fn spent(&mut self) -> bool {
        self.work += 1;
        if self.work > self.max_work {
            self.out.overflow = true;
        }
        self.out.overflow
    }

    /// Counts `units` visited items at once, as `spent` counts one.
    fn charge(&mut self, units: usize) -> bool {
        self.work = self.work.saturating_add(units);
        if self.work > self.max_work {
            self.out.overflow = true;
        }
        self.out.overflow
    }

    fn host(&self, capability: &str) -> Option<HostAdapter> {
        HostAdapter::parse(self.bindings.get(capability)?.adapter.as_deref()?)
    }

    /// What some editor views of one actor hold: what each was given, what
    /// is typed into one that is a named input site, and every command sent
    /// to one. References do not leave an actor.
    ///
    /// In an actor whose editors are not told apart there is one such place,
    /// [`Editor::Any`], and it holds everything the actor sends to its
    /// `document_editor` capabilities. In one whose editors are, a view's own
    /// place holds what that view was given, the view reports what its own
    /// place and `Any` hold, and a command reaches the places its `target`
    /// can name, or `Any` when the walk cannot say.
    fn held(&mut self, actor: Sym, editor: Editor) -> NodeId {
        self.place(InternedPlace::Member {
            actor,
            owner: MemberOwner::Editor(editor),
            member: "held",
        })
    }

    fn held_by_name(&mut self, actor: &str, editor: Editor) -> NodeId {
        let actor = self.sym(actor);
        self.held(actor, editor)
    }

    /// Finds what among `nodes` decides more than its own subtree: dialogs
    /// and popups (`layered`, `anchors`), shortcut views (`shortcut`),
    /// labels (`labelled`), focus the page moves (`focusing`), pointer
    /// presses (`capturing`) and `visibility` views (`scrolled`).
    fn layers(&mut self, actor: &str, nodes: &[ir::Node]) {
        for node in nodes {
            if self.spent() {
                return;
            }
            match node {
                ir::Node::Text { .. } => (),
                ir::Node::Host { operation, .. } => match self.host(operation) {
                    Some(HostAdapter::Shortcut) => self.shortcut = true,
                    Some(HostAdapter::Visibility) => self.scrolled = true,
                    Some(HostAdapter::DocumentReaderV2) => self.selecting = true,
                    _ => (),
                },
                ir::Node::Fragment { children, .. }
                | ir::Node::Each { children, .. }
                | ir::Node::Scope { children, .. } => self.layers(actor, children),
                ir::Node::Slot { fallback, .. } => self.layers(actor, fallback),
                ir::Node::If { yes, no, .. } => {
                    self.layers(actor, yes);
                    self.layers(actor, no);
                }
                ir::Node::Element {
                    tag,
                    attributes,
                    dynamic,
                    events,
                    children,
                    ..
                } => {
                    if tag == "dialog" || dynamic.contains_key("popover") {
                        self.layered = true;
                    }
                    if dynamic.contains_key("anchor") {
                        let actor_sym = self.sym(actor);
                        self.dynamic_anchors.insert(actor_sym);
                        self.focusing = true;
                        self.selecting = true;
                    }
                    if tag == "label" {
                        let actor_sym = self.sym(actor);
                        self.labelled.insert(actor_sym);
                    }
                    if (tag == "form" && self.validates(children))
                        || FOCUSING.iter().any(|name| {
                            attributes.contains_key(*name) || dynamic.contains_key(*name)
                        })
                    {
                        self.focusing = true;
                    }
                    if events.contains_key("pointerdown") {
                        self.capturing = true;
                    }
                    if let Some(anchor) = attributes.get("anchor") {
                        let actor_sym = self.sym(actor);
                        let anchor_sym = self.sym(anchor);
                        self.anchors
                            .entry(actor_sym)
                            .or_default()
                            .insert(anchor_sym);
                    }
                    self.layers(actor, children);
                }
            }
        }
    }

    /// What decides whether an interaction with the page reaches the program,
    /// beyond what shows the element it is made on: every `<dialog>` is shown
    /// modal, and while one is open nothing outside the topmost can be
    /// interacted with, in any actor of the page; a host adapter asks the
    /// same before it acts; and only the popup shown last is asked to close.
    /// Empty where no actor's view holds a dialog or a popup.
    fn layer(&mut self) -> Val {
        if self.layered {
            vec![(self.place(InternedPlace::Layers), Vec::new())]
        } else {
            Val::new()
        }
    }

    /// What decides which control a click on a label of `actor` activates:
    /// a label activates the control its `for` reference names, or with no
    /// `for` its first labelable descendant. One place for the actor, which
    /// receives (`label`), as control, every part of each dynamic `for`,
    /// what shows each `<label>` and what shows each element inside one. It
    /// is a control dependency of every bound control and element event of
    /// the actor. Empty where the actor's view holds no `<label>`.
    fn labels(&mut self, actor: &ir::Actor) -> Val {
        if self.has_sym(&self.labelled, &actor.name) {
            vec![(
                self.member(actor, MemberOwner::Static("labels"), "activates"),
                Vec::new(),
            )]
        } else {
            Val::new()
        }
    }

    /// Records what decides a label of `actor` (`labels`): what shows a
    /// `<label>` or an element inside one, and a label's `for` reference.
    fn label(
        &mut self,
        actor: &ir::Actor,
        env: &Env,
        tag: &str,
        dynamic: &BTreeMap<String, Expr>,
        shown: &Val,
    ) {
        let Some((place, _)) = self.labels(actor).first().cloned() else {
            return;
        };
        self.write(shown, place, &[Step::Flatten, Step::Control]);
        if tag == "label"
            && let Some(target) = dynamic.get("for")
        {
            let target = self.eval(actor, env, target);
            self.write(&target, place, &[Step::Flatten, Step::Control]);
            // A `for` whose element is not mounted is removed, and the label
            // then activates its first labelable descendant (`finish`).
            let actor_sym = self.sym(&actor.name);
            self.label_for.insert(actor_sym);
        }
    }

    /// What decides whether a key press reaches an element's handlers and
    /// the browser's activation of a link or button: an enabled shortcut
    /// view that matches the press prevents it, so the click, submission or
    /// navigation it would have made does not follow. The page's shortcut
    /// place; empty where no actor shows a shortcut view.
    fn keys(&mut self) -> Val {
        if self.shortcut {
            vec![(self.place(InternedPlace::Keys), Vec::new())]
        } else {
            Val::new()
        }
    }

    /// Records what moves focus on the page during a commit
    /// (`Place::Focus`): what shows an element that takes focus when it is
    /// mounted (`focus-on-mount`, `autofocus`), and what shows an element
    /// that names where focus goes when the focused element inside it is
    /// removed (`focus-fallback`), with every part of that attribute.
    fn focuses(
        &mut self,
        actor: &ir::Actor,
        env: &Env,
        attributes: &BTreeMap<String, String>,
        dynamic: &BTreeMap<String, Expr>,
        shown: &Val,
    ) {
        let marked = FOCUSING
            .iter()
            .any(|name| attributes.contains_key(*name) || dynamic.contains_key(*name));
        if !marked {
            return;
        }
        let focus = self.place(InternedPlace::Focus);
        self.write(shown, focus, &[Step::Flatten, Step::Control]);
        for name in FOCUSING {
            if let Some(value) = dynamic.get(name) {
                let value = self.eval(actor, env, value);
                self.write(&value, focus, &[Step::Flatten, Step::Control]);
            }
        }
        // Taking focus when mounted can scroll the element into view.
        let mounts = ["focus-on-mount", "autofocus"]
            .iter()
            .any(|name| attributes.contains_key(*name) || dynamic.contains_key(*name));
        if mounts && let Some((scroll, _)) = self.scroll().first().cloned() {
            self.write(shown, scroll, &[Step::Flatten, Step::Control]);
        }
    }

    /// Whether a form whose content is `nodes` can move focus when a
    /// submission does not validate. In `web-uix-1` the runtime validates
    /// every control of a form, an invalid draft included, and focuses the
    /// first invalid one, so every form can. In `web-legacy` the browser
    /// validates, and a control is invalid only through a constraint: one
    /// of the attributes below, or an input type that validates its text.
    fn validates(&self, nodes: &[ir::Node]) -> bool {
        const CONSTRAINTS: [&str; 7] = [
            "required",
            "pattern",
            "min",
            "max",
            "step",
            "minlength",
            "maxlength",
        ];
        const TYPED: [&str; 9] = [
            "email",
            "url",
            "number",
            "range",
            "date",
            "time",
            "datetime-local",
            "month",
            "week",
        ];
        if self.native {
            return true;
        }
        nodes.iter().any(|node| match node {
            ir::Node::Text { .. } | ir::Node::Host { .. } => false,
            ir::Node::Fragment { children, .. }
            | ir::Node::Each { children, .. }
            | ir::Node::Scope { children, .. } => self.validates(children),
            ir::Node::Slot { fallback, .. } => self.validates(fallback),
            ir::Node::If { yes, no, .. } => self.validates(yes) || self.validates(no),
            ir::Node::Element {
                attributes,
                dynamic,
                children,
                ..
            } => {
                CONSTRAINTS
                    .iter()
                    .any(|name| attributes.contains_key(*name) || dynamic.contains_key(*name))
                    || dynamic.contains_key("type")
                    || attributes
                        .get("type")
                        .is_some_and(|ty| TYPED.contains(&ty.as_str()))
                    || self.validates(children)
            }
        })
    }

    /// Where the page moves focus on its own (`Place::Focus`); empty where
    /// it cannot (`focusing`).
    fn focus(&mut self) -> Val {
        if self.focusing {
            vec![(self.place(InternedPlace::Focus), Vec::new())]
        } else {
            Val::new()
        }
    }

    /// What the program scrolls into view (`Place::Scroll`); empty where no
    /// actor shows a `visibility` view.
    fn scroll(&mut self) -> Val {
        if self.scrolled {
            vec![(self.place(InternedPlace::Scroll), Vec::new())]
        } else {
            Val::new()
        }
    }

    /// The reference budget of an actor: the runtime counts every reference
    /// value an actor creates, and the bytes of their keys, and refuses a new
    /// one past 50,000 entries or 2 MiB (`REFERENCE_LIMIT`); what the actor
    /// root created is released only with the actor. So every part of every
    /// key and owner of a reference the actor reads, in its view or its
    /// actions, and what mounts the elements that carry one, decides whether
    /// a later reference read in an action ends the run.
    fn budget(&mut self, actor: &str) -> NodeId {
        let actor = self.sym(actor);
        self.place(InternedPlace::Member {
            actor,
            owner: MemberOwner::Static("references"),
            member: "budget",
        })
    }

    /// Records what shows one element where the element is a dialog, a
    /// popup, or the anchor a popup of its actor names: a popup is shown only
    /// while its anchor is. An anchor is found by its identifier alone, in
    /// any component instance of the actor, which over-approximates.
    fn shows(
        &mut self,
        actor: &ir::Actor,
        tag: &str,
        attributes: &BTreeMap<String, String>,
        dynamic: &BTreeMap<String, Expr>,
        shown: &Val,
    ) {
        if !self.layered {
            return;
        }
        let anchors = attributes.get("id").is_some_and(|id| {
            self.interner.get(&actor.name).is_some_and(|actor_sym| {
                self.interner.get(id).is_some_and(|id_sym| {
                    self.anchors
                        .get(&actor_sym)
                        .is_some_and(|named| named.contains(&id_sym))
                })
            })
        });
        if tag == "dialog" || dynamic.contains_key("popover") || anchors {
            let layers = self.place(InternedPlace::Layers);
            self.write(shown, layers, &[Step::Flatten, Step::Control]);
        }
    }

    /// Records what decides whether an element that carries a reference is
    /// mounted, shown and enabled, and which reference it carries
    /// (`references`). One place for the actor: the references of an actor
    /// are not told apart.
    fn mounted(&mut self, actor: &ir::Actor, reference: &Val, shown: &Val) {
        let place = self.member(actor, MemberOwner::Static("references"), "mounted");
        self.write(shown, place, &[]);
        self.write(reference, place, &[Step::Flatten, Step::Control]);
    }

    /// The ports of `capability` on which `actor` receives.
    fn sources(&mut self, actor: Sym, capability: Sym) -> Vec<NodeId> {
        let Some(kind) = self.kind(self.interner.resolve(capability)) else {
            return Vec::new();
        };
        let mut ports = Vec::new();
        for port in LifecyclePort::ALL {
            if matches!(port_role(kind, *port), PortRole::Source { .. }) {
                ports.push(self.place(InternedPlace::Port {
                    actor,
                    capability,
                    port: *port,
                }));
            }
        }
        ports
    }

    /// Whether the editor views among `nodes` can be told apart: each carries
    /// no `ref` or one that is, as written, a reference the actor itself
    /// declares, and no component instance in the tree aliases a reference.
    /// Otherwise a reference could name an editor this walk files under
    /// another place, and the actor's editors share one.
    fn tells_apart(&mut self, nodes: &[ir::Node]) -> bool {
        for node in nodes {
            if self.spent() {
                return false;
            }
            let apart = match node {
                ir::Node::Text { .. } => true,
                ir::Node::Fragment { children, .. }
                | ir::Node::Each { children, .. }
                | ir::Node::Element { children, .. } => self.tells_apart(children),
                ir::Node::Slot { fallback, .. } => self.tells_apart(fallback),
                ir::Node::If { yes, no, .. } => self.tells_apart(yes) && self.tells_apart(no),
                ir::Node::Scope {
                    reference_aliases,
                    children,
                    ..
                } => reference_aliases.is_empty() && self.tells_apart(children),
                ir::Node::Host {
                    operation,
                    reference,
                    ..
                } => {
                    self.host(operation) != Some(HostAdapter::DocumentEditor)
                        || match reference {
                            None => true,
                            Some(reference) => {
                                matches!(reference.kind, ExprKind::Reference { owner: None, .. })
                            }
                        }
                }
            };
            if !apart {
                return false;
            }
        }
        true
    }

    /// The place of one editor view, from the `ref` it carries.
    fn editor(&self, actor: &ir::Actor, reference: Option<&Expr>) -> Editor {
        if !self.has_sym(&self.apart, &actor.name) {
            return Editor::Any;
        }
        match reference.map(|reference| &reference.kind) {
            None => Editor::Unnamed,
            Some(ExprKind::Reference {
                owner: None,
                declaration,
                ..
            }) => Editor::Named(*declaration),
            Some(_) => Editor::Any,
        }
    }

    /// The editors `capability` is used on by `actor`. A capability no use
    /// was recorded for is taken to reach any of them.
    fn aims(&self, actor: Sym, capability: Sym) -> BTreeSet<Editor> {
        self.aimed
            .get(&(actor, capability))
            .cloned()
            .unwrap_or_else(|| BTreeSet::from([Editor::Any]))
    }

    /// What decides the writes made through a path to one component of a
    /// state field. Such a write changes the version of the whole field, so
    /// it reaches the guard of an action that captured the field (`finish`),
    /// and it is kept here so that it does not become a fact about the
    /// field's other components. Like the guard, this place does not name a
    /// component scope.
    fn written(&mut self, actor: &str, name: &str) -> NodeId {
        let actor = self.sym(actor);
        let name = self.sym(name);
        self.place(InternedPlace::Member {
            actor,
            owner: MemberOwner::State(name),
            member: "written",
        })
    }

    fn temp(&mut self) -> NodeId {
        self.temps += 1;
        self.place(InternedPlace::Temp(self.temps))
    }

    fn at(&mut self, span: Span) {
        if self.out.spans.last() != Some(&span) {
            self.out.spans.push(span);
        }
        self.site = self.out.spans.len() - 1;
        self.fn_cache.clear();
    }

    fn edge(&mut self, from: NodeId, to: NodeId, steps: Vec<Step>) {
        if self.out.graph.edges.len() >= self.max_edges {
            self.out.overflow = true;
            return;
        }
        self.out.graph.edges.push(Edge {
            from,
            to,
            steps,
            site: self.site,
        });
    }

    fn write(&mut self, value: &Val, to: NodeId, extra: &[Step]) {
        for (from, steps) in value {
            let mut all = steps.clone();
            all.extend_from_slice(extra);
            self.edge(*from, to, all);
        }
    }

    fn compact(&mut self, value: Val) -> Val {
        if value.len() <= WIDE && value.iter().all(|(_, steps)| steps.len() <= DEEP) {
            return value;
        }
        let node = self.temp();
        self.write(&value, node, &[]);
        vec![(node, Vec::new())]
    }

    /// The request port of `capability` for `actor`. Every delivery to a
    /// capability goes through here, and the actor's `uses` grant is checked
    /// again rather than assumed.
    fn request(&mut self, actor: &ir::Actor, capability: &str) -> NodeId {
        if !actor.uses.iter().any(|granted| granted == capability) {
            self.out
                .ungranted
                .insert((actor.name.clone(), capability.to_owned()));
        }
        let actor = self.sym(&actor.name);
        let capability = self.sym(capability);
        self.place(InternedPlace::Request { actor, capability })
    }

    fn request_payload(&mut self, actor: &ir::Actor, capability: &str) -> NodeId {
        let actor_sym = self.sym(&actor.name);
        let cap_sym = self.sym(capability);
        let key = InternedPlace::RequestPayload {
            actor: actor_sym,
            capability: cap_sym,
        };
        if let Some(&existing) = self.places.get(&key) {
            return existing;
        }
        let payload = self.place(key);
        let request = self.request(actor, capability);
        self.edge(payload, request, Vec::new());
        self.wire_list_structure_projections(actor_sym, cap_sym, capability, payload);
        payload
    }

    fn required_list_paths_for_capability(
        &mut self,
        capability: &str,
    ) -> Result<Vec<Vec<Seg>>, ()> {
        if let Some(cached) = self.required_list_cache.get(capability) {
            return cached.clone();
        }
        let result = self.compute_required_list_paths_for_capability(capability);
        self.required_list_cache
            .insert(capability.to_owned(), result.clone());
        result
    }

    fn ensure_allow_projection_index(&mut self) {
        if self.allow_projection_index.is_some() {
            return;
        }
        let mut index = AllowListProjectionIndex::default();
        let restrictions = self.contract.restrictions();
        if self.charge(restrictions.len()) {
            self.allow_projection_index = Some(index);
            return;
        }
        let mut seen_refs: HashSet<&str> = HashSet::new();
        let mut seen_inline: HashSet<&[String]> = HashSet::new();
        enum CapSelection<'c> {
            Whole,
            Partial(Vec<&'c [Segment]>),
        }
        for restriction in restrictions {
            let allow = match &restriction.allow {
                super::contract::RestrictionAllow::Ref(id) => {
                    if !seen_refs.insert(id.as_str()) {
                        continue;
                    }
                    restriction.effective_allow(self.contract)
                }
                super::contract::RestrictionAllow::Inline(allow) => {
                    let slice = allow.as_slice();
                    if !seen_inline.insert(slice) {
                        continue;
                    }
                    slice
                }
            };
            if self.charge(allow.len().max(1)) {
                self.allow_projection_index = Some(index);
                return;
            }
            let mut effects_mask = 0u32;
            let mut cap_entries: HashMap<&str, CapSelection<'_>> = HashMap::new();
            for sink_id in allow {
                let Some(node) = self.contract.node(sink_id) else {
                    continue;
                };
                match &node.endpoint {
                    Endpoint::HostEffect { effect } => {
                        effects_mask |= host_effect_bit(*effect);
                    }
                    Endpoint::CapabilityArgument {
                        capability: cap_name,
                        field_path,
                    } => {
                        if field_path.is_empty() {
                            cap_entries.insert(cap_name.as_str(), CapSelection::Whole);
                        } else {
                            match cap_entries.get_mut(cap_name.as_str()) {
                                Some(CapSelection::Whole) => {}
                                Some(CapSelection::Partial(paths)) => {
                                    paths.push(field_path.as_slice());
                                }
                                None => {
                                    cap_entries.insert(
                                        cap_name.as_str(),
                                        CapSelection::Partial(vec![field_path.as_slice()]),
                                    );
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            for (cap_name, selection) in cap_entries {
                if let CapSelection::Partial(paths) = selection
                    && !paths.is_empty()
                {
                    index
                        .by_capability
                        .entry(cap_name)
                        .or_default()
                        .push(IndexedCapabilityAllow {
                            effects_mask,
                            paths,
                        });
                }
            }
        }
        self.allow_projection_index = Some(index);
    }

    fn compute_required_list_paths_for_capability(
        &mut self,
        capability: &str,
    ) -> Result<Vec<Vec<Seg>>, ()> {
        if self.contract.restrictions().is_empty() || self.out.overflow {
            return Ok(Vec::new());
        }
        self.ensure_allow_projection_index();
        if self.out.overflow {
            return Ok(Vec::new());
        }
        let input_ty = if let Some(op) = self.policy.operations.get(capability) {
            Some(&op.input)
        } else if let Some(cap) = self.policy.capabilities.get(capability) {
            self.policy
                .data
                .get(&cap.store)
                .and_then(|s| s.fields.get(&cap.field))
        } else {
            None
        };
        let Some(input_ty) = input_ty else {
            return Ok(Vec::new());
        };
        let cap_effect_bit = match self.adapter(capability) {
            Some(AdapterEffect::Selectable(eff)) => Some(host_effect_bit(eff)),
            _ => None,
        };
        let Some(entries) = self
            .allow_projection_index
            .as_ref()
            .and_then(|idx| idx.by_capability.get(capability))
        else {
            return Ok(Vec::new());
        };
        let max_depth = max_list_projection_depth();
        let max_contract_path = crate::limits::flow_contract_path();
        let mut required: BTreeSet<Vec<Seg>> = BTreeSet::new();
        let policy = self.policy;
        let schemas = self.schemas;
        let unions = self.unions;
        let max_work = self.max_work;

        for entry in entries {
            if charge_work(&mut self.work, max_work, &mut self.out.overflow, 1) {
                return Ok(Vec::new());
            }
            if cap_effect_bit.is_some_and(|bit| (entry.effects_mask & bit) != 0) {
                continue;
            }
            // Validate every selected path against the admitted schema and build
            // a normalized field trie in a single linear pass; if any path is
            // invalid the restriction will resolve as Unresolved and is not
            // expanded.
            let mut trie = PathTrie::default();
            let mut all_valid = true;
            for path in &entry.paths {
                if charge_work(
                    &mut self.work,
                    max_work,
                    &mut self.out.overflow,
                    path.len().max(1),
                ) {
                    return Ok(Vec::new());
                }
                if path.len() > max_contract_path {
                    all_valid = false;
                    break;
                }
                let mut cur_ty = input_ty;
                let mut cur_node = &mut trie;
                let mut valid = true;
                for seg in *path {
                    let edge = match (cur_ty, seg) {
                        (Type::List(elem), Segment::Each) => {
                            cur_ty = elem;
                            TrieEdge::Each
                        }
                        (Type::Option(inner), Segment::Variant(vname)) if vname == "some" => {
                            cur_ty = inner;
                            TrieEdge::Variant(vname.as_str())
                        }
                        (Type::Record(name), Segment::Field(fname)) => {
                            let field_ty = policy
                                .records
                                .get(name)
                                .and_then(|fields| fields.get(fname))
                                .or_else(|| schemas.get(name).and_then(|fields| fields.get(fname)));
                            let Some(next) = field_ty else {
                                valid = false;
                                break;
                            };
                            cur_ty = next;
                            TrieEdge::Field(fname.as_str())
                        }
                        (Type::Record(name), Segment::Variant(vname)) => {
                            static UNIT_PRIM: Type = Type::Bool;
                            let variant_lookup = policy
                                .unions
                                .get(name)
                                .and_then(|variants| variants.get(vname))
                                .map(|opt| opt.as_ref())
                                .or_else(|| {
                                    unions.iter().find(|u| u.name == *name).and_then(|u| {
                                        u.variants
                                            .iter()
                                            .find(|(vn, _)| vn == vname)
                                            .map(|(_, payload)| payload.as_ref())
                                    })
                                });
                            let Some(payload_opt) = variant_lookup else {
                                valid = false;
                                break;
                            };
                            cur_ty = payload_opt.unwrap_or(&UNIT_PRIM);
                            TrieEdge::Variant(vname.as_str())
                        }
                        _ => {
                            valid = false;
                            break;
                        }
                    };
                    cur_node = cur_node.children.entry(edge).or_default();
                }
                if !valid {
                    all_valid = false;
                    break;
                }
                cur_node.terminal = true;
            }
            if !all_valid {
                continue;
            }
            let mut prefix = Vec::new();
            collect_uncovered_list_prefixes(
                &trie,
                &mut prefix,
                max_depth,
                &mut required,
                &mut self.work,
                max_work,
                &mut self.out.overflow,
            )?;
            if self.out.overflow {
                return Ok(Vec::new());
            }
        }
        Ok(required.into_iter().collect())
    }

    fn wire_list_structure_projections(
        &mut self,
        actor_sym: Sym,
        cap_sym: Sym,
        capability: &str,
        payload: NodeId,
    ) {
        let paths = match self.required_list_paths_for_capability(capability) {
            Ok(paths) => paths,
            Err(()) => {
                self.out.list_projection_overflow = true;
                return;
            }
        };
        if paths.is_empty() {
            return;
        }
        let structure = self.place(InternedPlace::RequestListStructure {
            actor: actor_sym,
            capability: cap_sym,
        });
        let actor_name = self.interner.resolve(actor_sym).to_owned();
        let cap_name = capability.to_owned();
        for path in &paths {
            let mut steps = Vec::with_capacity(path.len() * 2 + 1);
            for seg in path {
                steps.push(Step::Select(seg.clone()));
            }
            steps.push(Step::Whole);
            for seg in path.iter().rev() {
                steps.push(Step::Wrap(seg.clone()));
            }
            self.edge(payload, structure, steps);
        }
        self.out
            .list_projections
            .insert((actor_name, cap_name), paths);
    }

    fn request_occurrence(&mut self, actor: &ir::Actor, capability: &str) -> NodeId {
        let actor_sym = self.sym(&actor.name);
        let cap_sym = self.sym(capability);
        let key = InternedPlace::RequestOccurrence {
            actor: actor_sym,
            capability: cap_sym,
        };
        if let Some(&existing) = self.places.get(&key) {
            return existing;
        }
        let occ = self.place(key);
        let request = self.request(actor, capability);
        self.edge(occ, request, Vec::new());
        occ
    }

    fn kind(&self, capability: &str) -> Option<OperationKind> {
        if let Some(operation) = self.policy.operations.get(capability) {
            Some(operation_kind(operation.kind))
        } else if self.policy.capabilities.contains_key(capability) {
            Some(OperationKind::StoreWrite)
        } else {
            None
        }
    }

    /// The inbound ports of `capability` for `actor`, with whether the port
    /// carries a value with fields.
    fn arrivals(&mut self, actor: &ir::Actor, capability: &str) -> Vec<(NodeId, bool)> {
        let Some(kind) = self.kind(capability) else {
            return Vec::new();
        };
        let actor = self.sym(&actor.name);
        let capability = self.sym(capability);
        let mut found = Vec::new();
        for port in LifecyclePort::ALL {
            if let PortRole::Source { fields } = port_role(kind, *port) {
                let node = self.place(InternedPlace::Port {
                    actor,
                    capability,
                    port: *port,
                });
                found.push((node, fields));
            }
        }
        found
    }

    fn member(&mut self, actor: &ir::Actor, owner: MemberOwner, member: &'static str) -> NodeId {
        let actor = self.sym(&actor.name);
        self.place(InternedPlace::Member {
            actor,
            owner,
            member,
        })
    }

    fn leaf(
        &mut self,
        actor: &ir::Actor,
        env: &Env,
        source: &SourceRef,
        expr: Option<&Expr>,
    ) -> Val {
        let node = match source {
            SourceRef::State { scope, name, .. } => {
                let actor_sym = self.sym(&actor.name);
                let name_sym = self.sym(name);
                self.place(InternedPlace::State {
                    actor: actor_sym,
                    scope: scope.as_ref().map(|scope| scope.0),
                    name: name_sym,
                })
            }
            SourceRef::Data { store, field, .. } => {
                let store = self.sym(store);
                let field = self.sym(field);
                self.place(InternedPlace::Store { store, field })
            }
            SourceRef::Resource { name, member } => {
                let name = self.sym(name);
                self.member(actor, MemberOwner::Resource(name), resource_member(member))
            }
            SourceRef::Action { name, .. } => {
                let name = self.sym(name);
                self.member(actor, MemberOwner::Action(name), "status")
            }
            SourceRef::Local { name } => {
                return match self.interner.get(name).and_then(|s| env.locals.get(&s)) {
                    Some(value) => value.clone(),
                    None => self.fallback(actor, expr),
                };
            }
            SourceRef::Interaction { .. } => {
                return match &env.payload {
                    Some(value) => value.clone(),
                    None => self.fallback(actor, expr),
                };
            }
        };
        vec![(node, Vec::new())]
    }

    /// A local or event value the walk holds no binding for: the places its
    /// recorded dependencies name, as whole values, and `Unknown` for any part
    /// those dependencies do not explain.
    fn fallback(&mut self, actor: &ir::Actor, expr: Option<&Expr>) -> Val {
        let mut out = Val::new();
        // Unknown unless a recorded dependency explains the value, and
        // unknown as well when one names a binding the walk does not hold.
        let mut explained = false;
        let mut unbound = false;
        if let Some(expr) = expr {
            for dependency in expr.dependencies.values() {
                match &dependency.source {
                    SourceRef::Local { .. } | SourceRef::Interaction { .. } => unbound = true,
                    other => {
                        explained = true;
                        let value = self.leaf(actor, &Env::default(), other, None);
                        let step = if dependency.control {
                            Step::Control
                        } else {
                            Step::Flatten
                        };
                        out = join(out, with(&value, &[step]));
                    }
                }
            }
        }
        if unbound || !explained {
            out.push((self.place(InternedPlace::Unknown), Vec::new()));
        }
        out
    }

    fn eval(&mut self, actor: &ir::Actor, env: &Env, expr: &Expr) -> Val {
        if self.spent() {
            return Val::new();
        }
        let value = match &expr.kind {
            ExprKind::UserCall { name, arguments } => {
                let arg_vals: Vec<Val> = arguments
                    .iter()
                    .map(|arg| self.eval(actor, env, arg))
                    .collect();
                let arg_cost: usize = arg_vals
                    .iter()
                    .map(|v| 1 + v.iter().map(|(_, s)| 1 + s.len()).sum::<usize>())
                    .sum();
                self.work = self.work.saturating_add(arg_cost);
                if self.work > self.max_work {
                    self.out.overflow = true;
                    return Val::new();
                }
                let name_sym = self.sym(name);
                let key = (name_sym, arg_vals);
                if let Some(cached) = self.fn_cache.get(&key) {
                    cached.clone()
                } else if let Some(&function) = self.functions.get(name.as_str()) {
                    let mut fn_env = Env::default();
                    for (param, val) in function.parameters.iter().zip(key.1.iter()) {
                        let param_sym = self.sym(&param.name);
                        fn_env.locals.insert(param_sym, val.clone());
                    }
                    let result = self.eval(actor, &fn_env, &function.body);
                    let res_cost: usize = result.iter().map(|(_, s)| 1 + s.len()).sum();
                    self.work = self.work.saturating_add(res_cost);
                    if self.work > self.max_work {
                        self.out.overflow = true;
                        return Val::new();
                    }
                    if self.fn_cache.len() >= 4096 {
                        self.fn_cache.clear();
                    }
                    self.fn_cache.insert(key, result.clone());
                    result
                } else {
                    self.fallback(actor, Some(expr))
                }
            }
            ExprKind::Let { bindings, body } => {
                let mut inner = env.clone();
                for (name, value) in bindings {
                    let evaluated = self.eval(actor, env, value);
                    let name_sym = self.sym(name);
                    inner.locals.insert(name_sym, evaluated);
                }
                self.eval(actor, &inner, body)
            }
            ExprKind::Literal(_) => Val::new(),
            ExprKind::Source(source) => self.leaf(actor, env, source, Some(expr)),
            ExprKind::Derived { index, .. } => {
                let actor_sym = self.sym(&actor.name);
                let node = self.place(InternedPlace::Derived {
                    actor: actor_sym,
                    index: *index,
                });
                vec![(node, Vec::new())]
            }
            ExprKind::Binary(_, left, right) => {
                let left = self.eval(actor, env, left);
                let right = self.eval(actor, env, right);
                join(
                    with(&left, &[Step::Flatten]),
                    with(&right, &[Step::Flatten]),
                )
            }
            ExprKind::Unary(_, inner) => {
                let inner = self.eval(actor, env, inner);
                with(&inner, &[Step::Flatten])
            }
            ExprKind::If(condition, yes, no) => {
                let condition = self.eval(actor, env, condition);
                let yes = self.eval(actor, env, yes);
                let no = self.eval(actor, env, no);
                join(join(yes, no), with(&condition, &[Step::Control]))
            }
            ExprKind::Length(inner) => {
                let value = self.eval(actor, env, inner);
                // The number of elements is a fact about the list as a whole.
                let step = if matches!(inner.ty, Type::List(_)) {
                    Step::Whole
                } else {
                    Step::Flatten
                };
                with(&value, &[step])
            }
            ExprKind::Record(fields) => {
                if let Type::Record(type_name) = &expr.ty
                    && self.policy.unions.contains_key(type_name)
                    && fields.len() == 2
                    && fields[0].0 == "tag"
                    && fields[1].0 == "value"
                    && let ExprKind::Literal(ast::Value::Text(variant_name)) = &fields[0].1.kind
                {
                    let value = self.eval(actor, env, &fields[1].1);
                    with(&value, &[Step::Wrap(variant(variant_name))])
                } else {
                    let mut out = Val::new();
                    for (name, value) in fields {
                        let value = self.eval(actor, env, value);
                        out = join(out, with(&value, &[Step::Wrap(field(name))]));
                    }
                    out
                }
            }
            ExprKind::List(items) => {
                let mut out = Val::new();
                for item in items {
                    let value = self.eval(actor, env, item);
                    out = join(out, with(&value, &[Step::Wrap(Seg::Each)]));
                }
                out
            }
            ExprKind::Field(base, name) => {
                let value = self.eval(actor, env, base);
                if matches!(base.ty, Type::Record(_)) {
                    with(&value, &[Step::Select(field(name))])
                } else {
                    with(&value, &[Step::Flatten])
                }
            }
            ExprKind::Match { value, arms } => {
                let option = matches!(value.ty, Type::Option(_));
                let scrutinee = self.eval(actor, env, value);
                let mut out = with(&scrutinee, &[Step::Whole, Step::Control]);
                for arm in arms {
                    let mut inner = env.clone();
                    if let Some(binding) = &arm.binding {
                        let sym = self.sym(binding);
                        inner
                            .locals
                            .insert(sym, match_payload(&scrutinee, &arm.variant, option));
                    }
                    let body = self.eval(actor, &inner, &arm.body);
                    out = join(out, body);
                }
                out
            }
            ExprKind::Fold {
                items,
                initial,
                accumulator,
                binding,
                body,
            } => {
                let items = self.eval(actor, env, items);
                let initial = self.eval(actor, env, initial);
                // A graph equation, rather than unrolling the list. The existing
                // kernel computes its least fixed point, including dependencies
                // that reach a later iteration only through accumulator control.
                let cell = self.temp();
                self.write(&initial, cell, &[Step::Flatten]);
                self.write(&items, cell, &[Step::Whole]);
                let mut inner = env.clone();
                let binding_sym = self.sym(binding);
                let acc_sym = self.sym(accumulator);
                inner
                    .locals
                    .insert(binding_sym, with(&items, &[Step::Select(Seg::Each)]));
                inner.locals.insert(acc_sym, vec![(cell, vec![])]);
                let result = self.eval(actor, &inner, body);
                self.write(&result, cell, &[Step::Flatten]);
                vec![(cell, vec![])]
            }
            ExprKind::PairTransform {
                items,
                other,
                first,
                second,
                body,
                ..
            } => {
                let items = self.eval(actor, env, items);
                let other = other.as_ref().map(|e| self.eval(actor, env, e));
                let mut inner = env.clone();
                let first_sym = self.sym(first);
                let second_sym = self.sym(second);
                inner
                    .locals
                    .insert(first_sym, with(&items, &[Step::Select(Seg::Each)]));
                inner.locals.insert(
                    second_sym,
                    other.as_ref().map_or_else(
                        || with(&items, &[Step::Whole]),
                        |other| with(other, &[Step::Select(Seg::Each)]),
                    ),
                );
                let body = self.eval(actor, &inner, body);
                let mut result = join(
                    with(&body, &[Step::Wrap(Seg::Each)]),
                    with(&items, &[Step::Whole]),
                );
                if let Some(other) = other {
                    result = join(result, with(&other, &[Step::Whole]));
                }
                result
            }
            ExprKind::Transform {
                name,
                items,
                binding,
                body,
            } => {
                // An element that is itself an absent option is found as
                // "not found": both are the same absent value at run time.
                let optional = matches!(&items.ty, Type::List(element) if matches!(**element, Type::Option(_)));
                let items = self.eval(actor, env, items);
                let mut inner = env.clone();
                let binding_sym = self.sym(binding);
                inner
                    .locals
                    .insert(binding_sym, with(&items, &[Step::Select(Seg::Each)]));
                let body = self.eval(actor, &inner, body);
                match name.as_str() {
                    "find" if optional => join(
                        join(
                            join(
                                with(
                                    &items,
                                    &[Step::Select(Seg::Each), Step::Wrap(variant("some"))],
                                ),
                                with(&items, &[Step::Whole]),
                            ),
                            with(
                                &items,
                                &[Step::Select(Seg::Each), Step::Flatten, Step::Control],
                            ),
                        ),
                        with(&body, &[Step::Control]),
                    ),
                    "map" => join(
                        with(&body, &[Step::Wrap(Seg::Each)]),
                        with(&items, &[Step::Whole]),
                    ),
                    "filter" | "take_while" | "drop_while" | "sort_by" | "sort_desc_by"
                    | "distinct_by" => join(items, with(&body, &[Step::Control])),
                    "find" => join(
                        join(
                            with(
                                &items,
                                &[Step::Select(Seg::Each), Step::Wrap(variant("some"))],
                            ),
                            with(&items, &[Step::Whole]),
                        ),
                        with(&body, &[Step::Control]),
                    ),
                    "any" | "all" => {
                        join(with(&items, &[Step::Whole]), with(&body, &[Step::Flatten]))
                    }
                    _ => join(
                        with(&items, &[Step::Flatten]),
                        with(&body, &[Step::Flatten]),
                    ),
                }
            }
            ExprKind::Reference { owner, key, .. } => {
                let mut out = Val::new();
                for part in [owner, key].into_iter().flatten() {
                    let value = self.eval(actor, env, part);
                    out = join(out, with(&value, &[Step::Flatten]));
                }
                // A keyed reference, or one a component instance owns, is a
                // new entry of the actor's reference budget the first time
                // it is read (`budget`).
                if owner.is_some() || key.is_some() {
                    let budget = self.budget(&actor.name);
                    self.write(&out, budget, &[Step::Flatten, Step::Control]);
                    self.reads += 1;
                }
                out
            }
            // `value_or(option, fallback)` keeps the fields of both values;
            // which one is returned is decided by the presence of the first.
            ExprKind::Call(name, arguments)
                if name == "value_or"
                    && arguments.len() == 2
                    && matches!(arguments[0].ty, Type::Option(_)) =>
            {
                let option = self.eval(actor, env, &arguments[0]);
                let fallback = self.eval(actor, env, &arguments[1]);
                join(
                    join(with(&option, &[Step::Select(variant("some"))]), fallback),
                    with(&option, &[Step::Whole, Step::Control]),
                )
            }
            // Every other builtin call, including all Tier 1–3 type conversions
            // (`$parse_number`, `$parse_bool`, `$to_number`, `$exact_number`,
            // `$approx_number`, `$from_number:*`, `$conv_int:*`, `$int_to_dec:*`,
            // `$widen_dec:*`, `$dec_from_number:*`, `$dec_rescale:*`,
            // `$int_from_dec:*`, `$parse_int:*`, `$parse_dec:*`,
            // `$parse_dec_rounded:*`, `$to_fixed`, `format_number`, `$try_text`,
            // `$epoch_ms`, `$from_epoch_ms:*`, `$date_utc:*`, `$date_zone:*`,
            // `$instant_utc:*`, `$instant_zone:*`, `$date_parts`,
            // `$date_from_parts:*`, `$parse_radix:*`, `$format_radix`,
            // `$code_point_at`, `$from_code_point`, `$decode_json`,
            // `$encode_json:*`, and `trunc`), MUST use `Step::Flatten` across
            // every argument and NEVER `Step::Wrap(variant("some"))`:
            // `Step::Flatten` sets `path = []`, so both payload projections
            // (`Step::Select(variant("some"))`) and option-presence / validity
            // checks (`Step::Whole` via `has_value` or `match`) preserve taint
            // from every argument (including rounding mode, radix, zone, and
            // malformed-input presence channels).
            ExprKind::Call(name, arguments) => {
                let whole = name == "has_value"
                    && arguments.len() == 1
                    && matches!(arguments[0].ty, Type::Option(_));
                let mut out = Val::new();
                for argument in arguments {
                    let value = self.eval(actor, env, argument);
                    let step = if whole { Step::Whole } else { Step::Flatten };
                    out = join(out, with(&value, &[step]));
                }
                if matches!(
                    name.as_str(),
                    "range_anchor" | "key_anchor" | "selection_anchor"
                ) {
                    let mounted = self.member(actor, MemberOwner::Static("references"), "mounted");
                    let target = self.member(
                        actor,
                        MemberOwner::Static("anchors"),
                        if name == "selection_anchor" {
                            "selection"
                        } else if name == "range_anchor" {
                            "range"
                        } else {
                            "key"
                        },
                    );
                    out = join(
                        out,
                        vec![
                            (mounted, vec![Step::Control]),
                            (target, vec![Step::Flatten]),
                        ],
                    );
                }
                out
            }
        };
        self.compact(value)
    }

    fn control(&mut self, actor: &ir::Actor, env: &Env, expr: &Expr) -> Val {
        let value = self.eval(actor, env, expr);
        with(&value, &[Step::Control])
    }

    fn lost(&mut self, value: &Val, pc: &Val) {
        let lost = self.place(InternedPlace::Lost);
        self.write(value, lost, &[]);
        self.write(pc, lost, &[]);
    }

    fn assign(
        &mut self,
        actor: &ir::Actor,
        scope: Option<ir::UseId>,
        path: &[String],
        value: &Val,
        pc: &Val,
    ) {
        let Some((name, rest)) = path.split_first() else {
            self.lost(value, pc);
            return;
        };
        let actor_sym = self.sym(&actor.name);
        let name_sym = self.sym(name);
        let to = self.place(InternedPlace::State {
            actor: actor_sym,
            scope: scope.map(|scope| scope.0),
            name: name_sym,
        });
        let wraps: Vec<Step> = rest
            .iter()
            .rev()
            .map(|name| Step::Wrap(field(name)))
            .collect();
        self.write(value, to, &wraps);
        self.write(pc, to, &wraps);
        if !wraps.is_empty() {
            let written = self.written(&actor.name, name);
            self.write(pc, written, &[]);
        }
    }

    /// Sends `value` under `pc` to the request port of `capability`.
    /// `argument` is the expression the request was written as, when there
    /// is one: it decides which editors a request to an editor service names.
    fn deliver(
        &mut self,
        actor: &ir::Actor,
        capability: &str,
        value: &Val,
        pc: &Val,
        argument: Option<&Expr>,
    ) -> NodeId {
        if matches!(
            self.host(capability),
            Some(HostAdapter::EditorCommand | HostAdapter::EditorState)
        ) {
            // One capability aimed at two editors is one request port, so
            // each of those editors receives what is sent to either.
            let named = match argument.and_then(targets) {
                Some(named) if self.has_sym(&self.apart, &actor.name) => named,
                _ => BTreeSet::new(),
            };
            let actor_sym = self.sym(&actor.name);
            let cap_sym = self.sym(capability);
            let aimed = self.aimed.entry((actor_sym, cap_sym)).or_default();
            if named.is_empty() {
                aimed.insert(Editor::Any);
            }
            aimed.extend(named.into_iter().map(Editor::Named));
        }
        if argument.is_some() && self.host(capability) == Some(HostAdapter::DocumentEditor) {
            let actor_sym = self.sym(&actor.name);
            let cap_sym = self.sym(capability);
            self.loose.insert((actor_sym, cap_sym));
        }
        let payload = self.request_payload(actor, capability);
        let occurrence = self.request_occurrence(actor, capability);
        let request = self.request(actor, capability);
        self.write(value, payload, &[]);
        self.write(pc, occurrence, &[]);
        request
    }

    fn resource_request(&mut self, actor: &ir::Actor, name: &str, value: &Val, pc: &Val) {
        match actor
            .resources
            .iter()
            .find(|resource| resource.name == name)
        {
            Some(resource) => {
                // The request is the resource's own, made again.
                self.deliver(
                    actor,
                    &resource.operation,
                    value,
                    pc,
                    Some(&resource.argument),
                );
            }
            None => self.lost(value, pc),
        }
    }

    /// Run `action` with `arguments` under `pc`.
    fn call(&mut self, actor: &ir::Actor, action: &str, arguments: &[Val], pc: &Val) {
        let Some(target) = actor.actions.iter().find(|item| item.name == action) else {
            for value in arguments {
                self.lost(value, &Val::new());
            }
            self.lost(&Val::new(), pc);
            return;
        };
        let actor_sym = self.sym(&actor.name);
        let action_sym = self.sym(action);
        let called = self.place(InternedPlace::Called {
            actor: actor_sym,
            action: action_sym,
        });
        self.write(pc, called, &[]);
        for (index, value) in arguments.iter().enumerate() {
            match target.parameters.get(index) {
                Some(parameter) => {
                    let param_sym = self.sym(&parameter.name);
                    let node = self.place(InternedPlace::Parameter {
                        actor: actor_sym,
                        action: action_sym,
                        name: param_sym,
                    });
                    self.write(value, node, &[]);
                }
                None => self.lost(value, &Val::new()),
            }
        }
    }

    /// Returns whether what follows the block depends on more than what led
    /// to it: the block awaited a call, whose arrivals decide the rest, ran
    /// a loop, whose item count does, or ran a statement that can stop the
    /// run (a keyed command, an `emit`).
    fn block(
        &mut self,
        actor: &ir::Actor,
        action: &str,
        env: &mut Env,
        pc: &mut Val,
        body: &[Statement],
    ) -> bool {
        let mut awaited = false;
        for statement in body {
            if self.spent() {
                return awaited;
            }
            self.at(statement.span());
            let reads = self.reads;
            match statement {
                Statement::Set {
                    scope, path, value, ..
                } => {
                    let value = self.eval(actor, env, value);
                    self.assign(actor, *scope, path, &value, pc);
                }
                Statement::Update {
                    scope,
                    path,
                    binding,
                    current,
                    value,
                    ..
                } => {
                    let current = self.eval(actor, env, current);
                    let mut inner = env.clone();
                    let binding_sym = self.sym(binding);
                    inner.locals.insert(binding_sym, current);
                    let value = self.eval(actor, &inner, value);
                    self.assign(actor, *scope, path, &value, pc);
                }
                Statement::Invoke {
                    capability,
                    argument,
                    ..
                } => {
                    let value = self.eval(actor, env, argument);
                    self.deliver(actor, &capability.name, &value, pc, Some(argument));
                }
                Statement::InvokeUpdate {
                    capability,
                    binding,
                    current,
                    value,
                    ..
                } => {
                    let current = self.eval(actor, env, current);
                    let mut inner = env.clone();
                    let binding_sym = self.sym(binding);
                    inner.locals.insert(binding_sym, current);
                    let written = self.eval(actor, &inner, value);
                    self.deliver(actor, &capability.name, &written, pc, Some(value));
                }
                Statement::Await {
                    settled,
                    name,
                    operation,
                    argument,
                    ..
                } => {
                    let value = self.eval(actor, env, argument);
                    self.deliver(actor, operation, &value, pc, Some(argument));
                    // While a run waits here, a later dispatch of the same
                    // action is dropped, queued behind it or counted against
                    // the limit of active runs. Whether a run waits here is
                    // decided by what led to this await, so that context
                    // decides whether a later run starts. `latest` starts the
                    // later run regardless; it is treated the same, which
                    // over-approximates. How long the wait lasts, which is
                    // when this call settles, is timing and is not followed:
                    // this call's own arrivals are joined only below.
                    let actor_sym = self.sym(&actor.name);
                    let action_sym = self.sym(action);
                    let called = self.place(InternedPlace::Called {
                        actor: actor_sym,
                        action: action_sym,
                    });
                    let waits: Val = pc
                        .iter()
                        .filter(|(node, steps)| *node != called || !steps.is_empty())
                        .cloned()
                        .collect();
                    self.write(&waits, called, &[]);
                    let status = self.member(actor, MemberOwner::Action(action_sym), "status");
                    let arrivals = self.arrivals(actor, operation);
                    let mut result = if *settled {
                        outcome(&arrivals)
                    } else {
                        Val::new()
                    };
                    for (node, fields) in arrivals {
                        self.edge(node, status, vec![Step::Flatten]);
                        *pc = join(
                            std::mem::take(pc),
                            vec![(node, vec![Step::Whole, Step::Control])],
                        );
                        if fields && !*settled {
                            result.push((node, Vec::new()));
                        }
                    }
                    // The runtime stops a run after an await when a field the
                    // action captured was written meanwhile (`STALE_ACTION`).
                    // `finish` connects those fields to this place.
                    let fresh = self.member(actor, MemberOwner::Action(action_sym), "fresh");
                    self.guarded.insert((actor_sym, action_sym));
                    *pc = join(std::mem::take(pc), vec![(fresh, Vec::new())]);
                    *pc = self.compact(std::mem::take(pc));
                    if let Some(name) = name {
                        let name_sym = self.sym(name);
                        env.locals.insert(name_sym, result);
                    }
                    awaited = true;
                }
                Statement::Refresh(name, _) => {
                    self.resource_request(actor, name, &Val::new(), pc);
                    self.flushed(actor, action, pc);
                    awaited = true;
                }
                Statement::Cancel(name, _) => {
                    self.resource_request(actor, name, &Val::new(), pc);
                }
                Statement::ResourceCommand {
                    command, name, key, ..
                } => {
                    let mut value = match key {
                        Some(key) => {
                            let value = self.eval(actor, env, key);
                            with(&value, &[Step::Flatten])
                        }
                        None => Val::new(),
                    };
                    let resource = actor.resources.iter().find(|item| &item.name == name);
                    let mut context = pc.clone();
                    let mut after = Val::new();
                    if let Some(resource) = resource {
                        if let (Some(cursor), "append") =
                            (&resource.options.cursor, command.as_str())
                        {
                            // `append` asks for the page after the last one:
                            // the request is the resource's own with the
                            // cursor field replaced by the `next` field of
                            // the page before. It is not made while the
                            // resource is pending, failed, complete, capped
                            // or without data, which is the resource's
                            // status.
                            let name_sym = self.sym(name);
                            let status =
                                self.member(actor, MemberOwner::Resource(name_sym), "status");
                            context.push((status, vec![Step::Control]));
                            for (node, fields) in self.arrivals(actor, &resource.operation) {
                                if fields {
                                    value.push((
                                        node,
                                        vec![
                                            Step::Select(field(&cursor.next)),
                                            Step::Wrap(field(&cursor.input)),
                                        ],
                                    ));
                                }
                            }
                        }
                        if key.is_some() {
                            // A keyed command fails the run when the family
                            // holds no member under the key. The members are
                            // what the resource was asked for, so the key
                            // and that request decide what follows.
                            let request = self.request(actor, &resource.operation);
                            after = with(&value, &[Step::Flatten, Step::Control]);
                            after.push((request, vec![Step::Flatten, Step::Control]));
                        }
                    }
                    let context = self.compact(context);
                    self.resource_request(actor, name, &value, &context);
                    if !after.is_empty() {
                        *pc = self.compact(join(std::mem::take(pc), after));
                    }
                    self.flushed(actor, action, pc);
                    awaited = true;
                }
                Statement::Invalidate {
                    input,
                    result,
                    predicate,
                    targets,
                    ..
                } => {
                    // The predicate reads the cached query input and result of
                    // each target; both are bound to everything those hold.
                    let mut held = Val::new();
                    for target in targets {
                        if let Some(resource) =
                            actor.resources.iter().find(|item| &item.name == target)
                        {
                            let request = self.request(actor, &resource.operation);
                            held.push((request, vec![Step::Flatten]));
                            let target_sym = self.sym(target);
                            let content =
                                self.member(actor, MemberOwner::Resource(target_sym), "content");
                            held.push((content, vec![Step::Flatten]));
                        } else {
                            held.push((self.place(InternedPlace::Unknown), Vec::new()));
                        }
                    }
                    let mut inner = env.clone();
                    let input_sym = self.sym(input);
                    let result_sym = self.sym(result);
                    inner.locals.insert(input_sym, held.clone());
                    inner.locals.insert(result_sym, held);
                    let decides = self.control(actor, &inner, predicate);
                    let inv_pc = self.compact(join(pc.clone(), decides));
                    for target in targets {
                        self.resource_request(actor, target, &Val::new(), &inv_pc);
                    }
                    self.flushed(actor, action, pc);
                    awaited = true;
                }
                Statement::CancelAction(name, _) => {
                    let actor_sym = self.sym(&actor.name);
                    let action_sym = self.sym(name);
                    let called = self.place(InternedPlace::Called {
                        actor: actor_sym,
                        action: action_sym,
                    });
                    self.write(pc, called, &[]);
                }
                Statement::Emit {
                    binding,
                    target,
                    parameters,
                    argument,
                    arguments,
                    ..
                } => {
                    let value = self.eval(actor, env, argument);
                    let mut inner = env.clone();
                    let binding_sym = self.sym(binding);
                    inner.locals.insert(binding_sym, value);
                    let values: Vec<Val> = arguments
                        .iter()
                        .map(|argument| self.eval(actor, &inner, argument))
                        .collect();
                    if let Some(target) = target {
                        if parameters.len() != values.len() {
                            for value in &values {
                                self.lost(value, pc);
                            }
                        }
                        self.call(actor, target, &values, pc);
                        // An output is delivered after the run, and only if
                        // the run succeeded. `actions` adds what decided that.
                        let actor_sym = self.sym(&actor.name);
                        let target_sym = self.sym(target);
                        let called = self.place(InternedPlace::Called {
                            actor: actor_sym,
                            action: target_sym,
                        });
                        self.emitted.push(called);
                    }
                    // An `emit` fails the run (`OUTPUT_LIMIT`) when the run
                    // has emitted 64 outputs already or the actor holds 256
                    // that are not yet delivered, and a failed run drops every
                    // output it emitted. So whether this `emit` runs decides
                    // whether the run goes on and whether its outputs are
                    // delivered, as an awaited call does; and the outputs
                    // every run of the actor holds decide whether this one
                    // fails. One place for the actor holds what decides each
                    // of its `emit` statements.
                    let pending = self.member(actor, MemberOwner::Static("outputs"), "pending");
                    self.write(pc, pending, &[]);
                    *pc = self.compact(join(std::mem::take(pc), vec![(pending, Vec::new())]));
                    awaited = true;
                }
                Statement::For {
                    binding,
                    items,
                    body,
                    ..
                } => {
                    let items = self.eval(actor, env, items);
                    let mut inner = env.clone();
                    let binding_sym = self.sym(binding);
                    inner
                        .locals
                        .insert(binding_sym, with(&items, &[Step::Select(Seg::Each)]));
                    let mut inside = join(pc.clone(), with(&items, &[Step::Whole, Step::Control]));
                    if self.block(actor, action, &mut inner.clone(), &mut inside, body) {
                        // What an iteration awaited decides whether the next
                        // one runs, so the body is lowered again under it.
                        // Places accumulate and the second pass adds no
                        // arrival the first did not, so two passes close it.
                        inside = self.compact(inside);
                        self.block(actor, action, &mut inner, &mut inside, body);
                    }
                    // A loop over more items than its declared limit stops
                    // the run before the first iteration, so how many items
                    // there are decides everything after the loop too.
                    *pc = self.compact(inside);
                    awaited = true;
                }
                Statement::Match { value, arms, .. } => {
                    let option = matches!(value.ty, Type::Option(_));
                    let scrutinee = self.eval(actor, env, value);
                    let entry = join(pc.clone(), with(&scrutinee, &[Step::Whole, Step::Control]));
                    let mut after = Val::new();
                    let mut any = false;
                    for arm in arms {
                        let mut inner = env.clone();
                        if let Some(binding) = &arm.binding {
                            let binding_sym = self.sym(binding);
                            inner.locals.insert(
                                binding_sym,
                                match_payload(&scrutinee, &arm.variant, option),
                            );
                        }
                        let mut inside = entry.clone();
                        any |= self.block(actor, action, &mut inner, &mut inside, &arm.body);
                        after = join(after, inside);
                    }
                    if any {
                        *pc = self.compact(after);
                        awaited = true;
                    }
                }
                Statement::If {
                    condition, yes, no, ..
                } => {
                    let decides = self.control(actor, env, condition);
                    let entry = join(pc.clone(), decides);
                    let mut after = Val::new();
                    let mut any = false;
                    for branch in [yes, no] {
                        let mut inner = env.clone();
                        let mut inside = entry.clone();
                        any |= self.block(actor, action, &mut inner, &mut inside, branch);
                        after = join(after, inside);
                    }
                    if any {
                        *pc = self.compact(after);
                        awaited = true;
                    }
                }
            }
            // A statement that read a keyed reference, or one a component
            // instance owns, ends the run when the actor's reference budget
            // is spent (`REFERENCE_LIMIT`).
            if self.reads > reads {
                let budget = self.budget(&actor.name);
                *pc = self.compact(join(std::mem::take(pc), vec![(budget, Vec::new())]));
                awaited = true;
            }
        }
        awaited
    }

    /// After a resource command or an `invalidate`, which flushes the
    /// actor's resources at once: a cached result can be delivered then and
    /// run a resource's `ready` handler inside this run, and a write that
    /// handler makes to a field this action captured stops the run
    /// (`STALE_ACTION`) with no `await`. So the freshness of the captured
    /// fields decides what follows, as after an `await` (`finish`).
    fn flushed(&mut self, actor: &ir::Actor, action: &str, pc: &mut Val) {
        let actor_sym = self.sym(&actor.name);
        let action_sym = self.sym(action);
        let fresh = self.member(actor, MemberOwner::Action(action_sym), "fresh");
        self.guarded.insert((actor_sym, action_sym));
        *pc = self.compact(join(std::mem::take(pc), vec![(fresh, Vec::new())]));
    }

    fn actions(&mut self, actor: &ir::Actor) {
        let actor_sym = self.sym(&actor.name);
        for action in &actor.actions {
            self.at(action.span);
            let action_sym = self.sym(&action.name);
            let called = self.place(InternedPlace::Called {
                actor: actor_sym,
                action: action_sym,
            });
            let status = self.member(actor, MemberOwner::Action(action_sym), "status");
            self.edge(called, status, vec![Step::Control]);
            let mut env = Env::default();
            for parameter in &action.parameters {
                let param_sym = self.sym(&parameter.name);
                let node = self.place(InternedPlace::Parameter {
                    actor: actor_sym,
                    action: action_sym,
                    name: param_sym,
                });
                env.locals.insert(param_sym, vec![(node, Vec::new())]);
            }
            let mut pc = vec![(called, Vec::new())];
            self.emitted.clear();
            self.block(actor, &action.name, &mut env, &mut pc, &action.body);
            // The outputs a run emitted are dropped when it fails or is
            // cancelled, wherever in the run the `emit` stands. So what
            // decides the statements after the last one decides every
            // output's handler: an arrival awaited later, the freshness
            // guard, a loop's item count.
            let pc = self.compact(pc);
            for target in std::mem::take(&mut self.emitted) {
                self.write(&pc, target, &[]);
            }
            // A run that fails leaves the action with an error, and one
            // that has not ended leaves it pending, whichever statement
            // stopped or held it. So the same context decides the status.
            self.write(&pc, status, &[Step::Control]);
        }
    }

    fn resources(&mut self, actor: &ir::Actor) {
        let env = Env::default();
        for resource in &actor.resources {
            self.at(resource.span);
            let argument = self.eval(actor, &env, &resource.argument);
            let mut decides = Val::new();
            for condition in [&resource.when, &resource.watch].into_iter().flatten() {
                decides = join(decides, self.control(actor, &env, condition));
            }
            // A resource is requested again whenever the key it was last
            // requested under changes: its argument, its `watch` value, a
            // parent's revision or an invalidation. So every part of the
            // argument decides whether, and how many times, every part of the
            // request is sent, as `watch` does. This is not field precise
            // between the fields of one argument (limit 38). It also covers
            // the refusal of a first cursor page: a request whose cursor
            // field is not null is refused whole and the resource fails, for
            // a family when the field of any member is not null.
            decides = join(decides, with(&argument, &[Step::Flatten, Step::Control]));
            // A resource is requested only while every resource its argument
            // reads is ready and has finished its `ready` handler, and again
            // each time one of them receives. Until then it holds no data
            // and reports that it waits. So how a parent's request ends, and
            // what that depends on, decides this request.
            for parent in actor
                .reactivity
                .data_parents
                .get(&resource.name)
                .into_iter()
                .flatten()
            {
                let parent_sym = self.sym(parent);
                let parent = self.member(actor, MemberOwner::Resource(parent_sym), "status");
                decides = join(decides, vec![(parent, vec![Step::Control])]);
            }
            let request = self.deliver(
                actor,
                &resource.operation,
                &argument,
                &decides,
                Some(&resource.argument),
            );
            let res_sym = self.sym(&resource.name);
            let data = self.member(actor, MemberOwner::Resource(res_sym), "data");
            let content = self.member(actor, MemberOwner::Resource(res_sym), "content");
            let status = self.member(actor, MemberOwner::Resource(res_sym), "status");
            self.edge(request, status, vec![Step::Flatten]);
            self.edge(data, content, vec![Step::Flatten]);
            self.edge(status, content, Vec::new());
            // A page of a cursor query is refused when its `next` and `more`
            // fields disagree or repeat, when its revision differs, or when
            // the merged rows pass a declared limit; a result too large for
            // its cache is refused as well. A refused result fails the
            // resource and leaves the data it held. A stream is refused, and
            // fails, once the bytes or the number of the items it delivered
            // pass its budget. So every part of what arrives decides the
            // status and the data, and through them what arrives later.
            let bounded = resource.options.cursor.is_some()
                || resource.options.cache.is_some()
                || self.kind(&resource.operation) == Some(OperationKind::Stream);
            // The cached results of an actor share one byte ceiling, counted
            // over the inputs and results of all its cached resources, and a
            // result that would pass it fails its resource. A result that
            // was not cached is requested again where a cached one would
            // have answered. So what each cached resource of the actor asks
            // for and receives decides the status, the data and the request
            // of every other.
            if resource.options.cache.is_some() {
                let pool = self.member(actor, MemberOwner::Static("resources"), "cached");
                for held in [request, data] {
                    self.edge(held, pool, vec![Step::Flatten, Step::Control]);
                }
                // Route cache eviction / re-request decisions through
                // `request_occurrence` (which already flows to `request`) so
                // both partial `allow_only` rules and explicit
                // `capability_occurrence` forbids observe shared cache traffic.
                let occurrence = self.request_occurrence(actor, &resource.operation);
                for decided in [status, data, occurrence] {
                    self.edge(pool, decided, Vec::new());
                }
            }
            let accumulates = matches!(resource.ty, Type::List(_))
                && self
                    .policy
                    .operations
                    .get(&resource.operation)
                    .is_none_or(|operation| operation.output != resource.ty);
            for (node, fields) in self.arrivals(actor, &resource.operation) {
                if fields {
                    let mut steps = Vec::new();
                    if accumulates {
                        steps.push(Step::Wrap(Seg::Each));
                    }
                    steps.push(Step::Wrap(variant("some")));
                    self.edge(node, data, steps);
                    self.edge(node, data, vec![Step::Whole]);
                    self.edge(node, status, vec![Step::Whole]);
                    if bounded {
                        for decided in [status, data] {
                            self.edge(node, decided, vec![Step::Flatten, Step::Control]);
                        }
                    }
                } else {
                    self.edge(node, status, vec![Step::Flatten]);
                }
            }
            if let Some(ready) = &resource.ready {
                let value = vec![(data, vec![Step::Select(variant("some"))])];
                let pc = vec![
                    (data, vec![Step::Whole, Step::Control]),
                    (status, vec![Step::Control]),
                ];
                self.call(actor, ready, &[value], &pc);
                // A resource whose handler fails is failed. The resources
                // that read this one wait until the handler has ended, and
                // they read this status.
                let ready_sym = self.sym(ready);
                let ran = self.member(actor, MemberOwner::Action(ready_sym), "status");
                self.edge(ran, status, vec![Step::Control]);
            }
        }
    }

    /// Where a bound control writes: the state field its value expression
    /// names, or `Lost` when the expression is not a state field path.
    fn bind(&mut self, actor: &ir::Actor, target: &Expr, input: &Val, pc: &Val) {
        let mut wraps = Vec::new();
        let mut cursor = target;
        while let ExprKind::Field(base, name) = &cursor.kind {
            wraps.push(Step::Wrap(field(name)));
            cursor = base;
        }
        match &cursor.kind {
            ExprKind::Source(SourceRef::State { scope, name, .. }) => {
                let actor_sym = self.sym(&actor.name);
                let name_sym = self.sym(name);
                let to = self.place(InternedPlace::State {
                    actor: actor_sym,
                    scope: scope.as_ref().map(|scope| scope.0),
                    name: name_sym,
                });
                self.write(input, to, &wraps);
                self.write(pc, to, &wraps);
                if !wraps.is_empty() {
                    let written = self.written(&actor.name, name);
                    self.write(input, written, &[]);
                    self.write(pc, written, &[]);
                }
            }
            _ => self.lost(input, pc),
        }
    }

    /// Everything an event raised on `nodes` may carry: the named sites, the
    /// values the controls display, and what a host view was given.
    fn inputs(&mut self, actor: &ir::Actor, env: &Env, nodes: &[ir::Node], out: &mut Val) {
        for node in nodes {
            if self.spent() {
                return;
            }
            match node {
                // The text of an `<option>` without a `value` is the value
                // the option offers, and what the control around it reports.
                ir::Node::Text { value } if env.option_text => {
                    let value = self.eval(actor, env, value);
                    *out = join(std::mem::take(out), with(&value, &[Step::Flatten]));
                }
                ir::Node::Text { .. } => (),
                ir::Node::Fragment { children, .. } => self.inputs(actor, env, children, out),
                ir::Node::Scope {
                    instance,
                    children,
                    reference_aliases,
                    ..
                } => {
                    // An alias is given to the instance as a dynamic
                    // attribute is given to an element.
                    for alias in reference_aliases {
                        let value = self.eval(actor, env, &alias.consumer);
                        *out = join(std::mem::take(out), with(&value, &[Step::Flatten]));
                    }
                    let scope_sym = self.scope_sym(*instance);
                    self.inputs(actor, &env.scoped(scope_sym), children, out);
                }
                ir::Node::Slot { fallback, .. } => self.inputs(actor, env, fallback, out),
                ir::Node::If {
                    condition, yes, no, ..
                } => {
                    // Which controls exist decides what they can report.
                    let decides = self.control(actor, env, condition);
                    *out = join(std::mem::take(out), decides);
                    self.inputs(actor, env, yes, out);
                    self.inputs(actor, env, no, out);
                }
                ir::Node::Each {
                    items,
                    name,
                    key,
                    children,
                    ..
                } => {
                    let items = self.eval(actor, env, items);
                    let mut inner = env.clone();
                    let name_sym = self.sym(name);
                    inner
                        .locals
                        .insert(name_sym, with(&items, &[Step::Select(Seg::Each)]));
                    *out = join(
                        std::mem::take(out),
                        with(&items, &[Step::Whole, Step::Control]),
                    );
                    // A changed key replaces the row and what it holds.
                    let key = self.eval(actor, &inner, key);
                    *out = join(std::mem::take(out), with(&key, &[Step::Control]));
                    inner.keyed(&key);
                    self.inputs(actor, &inner, children, out);
                }
                ir::Node::Host {
                    span,
                    operation,
                    argument,
                    reference,
                    ..
                } => {
                    if let Some(id) = self.sites.at(*span) {
                        let id_sym = self.sym(id);
                        let site = self.place(InternedPlace::Site(id_sym));
                        out.push((site, Vec::new()));
                    }
                    if self.host(operation) == Some(HostAdapter::DocumentEditor) {
                        let own = self.editor(actor, reference.as_ref());
                        for editor in BTreeSet::from([own, Editor::Any]) {
                            out.push((self.held_by_name(&actor.name, editor), Vec::new()));
                        }
                    }
                    let value = self.eval(actor, env, argument);
                    *out = join(std::mem::take(out), with(&value, &[Step::Flatten]));
                }
                ir::Node::Element {
                    span,
                    tag,
                    binding,
                    attributes,
                    dynamic,
                    events,
                    children,
                    ..
                } => {
                    if let Some(id) = self.sites.at(*span) {
                        let id_sym = self.sym(id);
                        let site = self.place(InternedPlace::Site(id_sym));
                        out.push((site, Vec::new()));
                    }
                    if let Some(binding) = binding {
                        let value = self.eval(actor, env, &binding.value);
                        *out = join(std::mem::take(out), with(&value, &[Step::Flatten]));
                        if events.contains_key("valuerejected")
                            && ["input", "textarea"].contains(&tag.as_str())
                        {
                            // Opted-in refusal also reports enclosing state
                            // admission failure. Replacing a nested leaf checks
                            // the complete root record/form (draft and baseline),
                            // so siblings can decide refusal and form submission.
                            let mut root = &binding.value;
                            while let ExprKind::Field(base, _) = &root.kind {
                                root = base;
                            }
                            let value = self.eval(actor, env, root);
                            *out = join(std::mem::take(out), with(&value, &[Step::Flatten]));
                        }
                        // Typed text the document ledger refuses leaves the
                        // control invalid and its state unchanged.
                        if document_text(&binding.value.ty) {
                            out.push((self.place(InternedPlace::Documents), Vec::new()));
                        }
                    }
                    for value in dynamic.values() {
                        let value = self.eval(actor, env, value);
                        *out = join(std::mem::take(out), with(&value, &[Step::Flatten]));
                    }
                    // The `web-legacy` profile admits an option with no
                    // `value`; `web-uix-1` requires one.
                    if tag == "option"
                        && !attributes.contains_key("value")
                        && !dynamic.contains_key("value")
                    {
                        let mut inner = env.clone();
                        inner.option_text = true;
                        self.inputs(actor, &inner, children, out);
                    } else {
                        self.inputs(actor, env, children, out);
                    }
                }
            }
            *out = self.compact(std::mem::take(out));
        }
    }

    /// The event policies of the elements in `nodes`, as control, each with
    /// what decides whether the element that declares it is there to receive
    /// the event: `shown` holds the conditions, collections and gating
    /// attributes between the enclosing element and `nodes`. The attributes
    /// of an element in a drag role count as a policy of that element
    /// (`drag_attributes`); with `drags` only those are collected.
    fn policies(
        &mut self,
        actor: &ir::Actor,
        env: &Env,
        shown: &Val,
        nodes: &[ir::Node],
        out: &mut Val,
        drags: bool,
    ) {
        for node in nodes {
            if self.spent() {
                return;
            }
            match node {
                ir::Node::Text { .. } | ir::Node::Host { .. } => (),
                ir::Node::Fragment { children, .. } => {
                    self.policies(actor, env, shown, children, out, drags);
                }
                ir::Node::Scope {
                    instance, children, ..
                } => {
                    let scope_sym = self.scope_sym(*instance);
                    self.policies(actor, &env.scoped(scope_sym), shown, children, out, drags);
                }
                ir::Node::Slot { fallback, .. } => {
                    self.policies(actor, env, shown, fallback, out, drags);
                }
                ir::Node::If {
                    condition, yes, no, ..
                } => {
                    let decides = self.control(actor, env, condition);
                    let shown = self.compact(join(shown.clone(), decides));
                    self.policies(actor, env, &shown, yes, out, drags);
                    self.policies(actor, env, &shown, no, out, drags);
                }
                ir::Node::Each {
                    items,
                    name,
                    key,
                    children,
                    ..
                } => {
                    let items = self.eval(actor, env, items);
                    let mut inner = env.clone();
                    let name_sym = self.sym(name);
                    inner
                        .locals
                        .insert(name_sym, with(&items, &[Step::Select(Seg::Each)]));
                    let key = self.eval(actor, &inner, key);
                    inner.keyed(&key);
                    let rows = with(&items, &[Step::Whole, Step::Control]);
                    let shown = self.compact(join(shown.clone(), rows));
                    self.policies(actor, &inner, &shown, children, out, drags);
                }
                ir::Node::Element {
                    events,
                    attributes,
                    dynamic,
                    children,
                    ..
                } => {
                    let mut shown = shown.clone();
                    for name in GATES {
                        if let Some(value) = dynamic.get(*name) {
                            let value = self.eval(actor, env, value);
                            shown = join(shown, with(&value, &[Step::Flatten, Step::Control]));
                        }
                    }
                    let shown = self.compact(shown);
                    let mut declares = false;
                    if let Some(decides) = self.drag_attributes(actor, env, attributes, dynamic) {
                        *out = join(std::mem::take(out), decides);
                        declares = true;
                    }
                    if !drags {
                        for event in events.values() {
                            for expr in event.policy.iter().flat_map(|policy| policy.iter()) {
                                let decides = self.control(actor, env, expr);
                                *out = join(std::mem::take(out), decides);
                                declares = true;
                            }
                        }
                    }
                    if declares {
                        *out = join(std::mem::take(out), shown.clone());
                    }
                    self.policies(actor, env, &shown, children, out, drags);
                }
            }
            if !out.is_empty() {
                *out = self.compact(std::mem::take(out));
            }
        }
    }

    fn fire(&mut self, actor: &ir::Actor, env: &Env, pc: &Val, event: &ir::Event, payload: Val) {
        self.at(event.span);
        let mut pc = pc.clone();
        let mut payload = payload;
        if let Some(policy) = &event.policy {
            // A policy reads the event as it was reported.
            let mut at = env.clone();
            at.payload = Some(payload.clone());
            for expr in policy.iter() {
                pc = join(pc, self.control(actor, &at, expr));
            }
        }
        if let Some(activation) = &event.activation {
            let argument = self.eval(actor, env, &activation.argument);
            self.deliver(
                actor,
                &activation.operation,
                &argument,
                &pc,
                Some(&activation.argument),
            );
            // The handler receives the settled call as `outcome<T>`.
            let arrivals = self.arrivals(actor, &activation.operation);
            payload = join(payload, outcome(&arrivals));
            for (node, _) in arrivals {
                pc = join(pc, vec![(node, vec![Step::Whole, Step::Control])]);
            }
        }
        if event.action.is_empty() {
            return;
        }
        let mut inner = env.clone();
        inner.payload = Some(self.compact(payload));
        let arguments: Vec<Val> = event
            .arguments
            .iter()
            .map(|argument| self.eval(actor, &inner, argument))
            .collect();
        let pc = self.compact(pc);
        self.call(actor, &event.action, &arguments, &pc);
        // The runtime keeps what the handler's expressions held when the
        // event was delivered: every largest part of an argument that does
        // not read the payload. A run the event started stops after an
        // await, and a queued run is not started, when one of them has
        // since changed. `finish` connects them to an action that awaits.
        let mut kept = Vec::new();
        let mut free = |_| Ok::<_, std::convert::Infallible>(());
        for argument in &event.arguments {
            let _ = crate::render::event::captures(argument, &mut kept, &mut free);
        }
        if let Some(activation) = &event.activation {
            let _ = crate::render::event::activation_captures(
                &activation.argument,
                &mut kept,
                &mut free,
            );
        }
        if kept.is_empty() {
            return;
        }
        let action_sym = self.sym(&event.action);
        let captured = self.member(actor, MemberOwner::Action(action_sym), "captured");
        for expr in kept {
            let value = self.eval(actor, env, expr);
            self.write(&value, captured, &[Step::Flatten, Step::Control]);
        }
    }

    fn view(&mut self, actor: &ir::Actor, env: &Env, pc: &Val, nodes: &[ir::Node]) {
        for node in nodes {
            if self.spent() {
                return;
            }
            match node {
                // Rendering is not a sink.
                ir::Node::Text { .. } => (),
                ir::Node::Fragment { children, .. } => self.view(actor, env, pc, children),
                ir::Node::Scope {
                    definition,
                    instance,
                    children,
                    reference_aliases,
                    ..
                } => {
                    if !reference_aliases.is_empty() {
                        // A reference of the actor names an element of this
                        // instance only while the instance is there.
                        self.mounted(actor, &Val::new(), pc);
                    }
                    for alias in reference_aliases {
                        // The runtime evaluates each alias on every render, and
                        // it decides which element the reference names: what
                        // a `focus` or `scroll_to` call reaches, and what a
                        // label's `for` activates.
                        let consumer = self.eval(actor, env, &alias.consumer);
                        self.mounted(actor, &consumer, pc);
                        if let Some((labels, _)) = self.labels(actor).first().cloned() {
                            self.write(&consumer, labels, &[Step::Flatten, Step::Control]);
                        }
                    }
                    if let Some(component) = self
                        .components
                        .iter()
                        .find(|component| component.id == *definition)
                    {
                        // An instance of a generic component carries a
                        // compiler-chosen name and its declaration's position.
                        if !component.name.starts_with("G$") {
                            self.out.instantiated.insert(component.name.clone());
                        } else if let Some(owner) = self.sites.generic_at(component.span) {
                            self.out.instantiated.insert(owner.to_owned());
                        } else {
                            self.out.unplaced_generic = true;
                        }
                    }
                    let scope_sym = self.scope_sym(*instance);
                    self.view(actor, &env.scoped(scope_sym), pc, children);
                }
                ir::Node::Slot {
                    arguments,
                    fallback,
                    ..
                } => {
                    let mut inner = env.clone();
                    for (name, value) in arguments {
                        let value = self.eval(actor, env, value);
                        let name_sym = self.sym(name);
                        inner.locals.insert(name_sym, value);
                    }
                    self.view(actor, &inner, pc, fallback);
                }
                ir::Node::If {
                    span,
                    condition,
                    yes,
                    no,
                    ..
                } => {
                    self.at(*span);
                    let decides = self.control(actor, env, condition);
                    let inside = self.compact(join(pc.clone(), decides));
                    self.view(actor, env, &inside, yes);
                    self.view(actor, env, &inside, no);
                }
                ir::Node::Each {
                    span,
                    items,
                    name,
                    key,
                    children,
                    ..
                } => {
                    self.at(*span);
                    let items = self.eval(actor, env, items);
                    let mut inner = env.clone();
                    let name_sym = self.sym(name);
                    inner
                        .locals
                        .insert(name_sym, with(&items, &[Step::Select(Seg::Each)]));
                    // A row's key is its identity. When the key changes the
                    // row is replaced: component state inside it starts
                    // again and an action it owns is stale. So the key
                    // decides what the row's contents do. `{#outlet}` is a
                    // keyed block over one value.
                    let key = self.eval(actor, &inner, key);
                    let inside = self.compact(join(
                        join(pc.clone(), with(&items, &[Step::Whole, Step::Control])),
                        with(&key, &[Step::Control]),
                    ));
                    inner.keyed(&key);
                    self.view(actor, &inner, &inside, children);
                }
                ir::Node::Host {
                    span,
                    operation,
                    argument,
                    event,
                    reference,
                    ..
                } => {
                    self.at(*span);
                    let mut value = self.eval(actor, env, argument);
                    if self.touch_policy {
                        // Adapters may derive author-visible classes/structure
                        // from their input. Treat opaque adapter DOM coarsely.
                        let layout = self.place(InternedPlace::Layout);
                        self.write(&join(value.clone(), pc.clone()), layout, &[Step::Flatten]);
                    }
                    if self.anchor_depth > 0 {
                        let eligible = join(value.clone(), pc.clone());
                        for effect in [
                            InternedPlace::Focus,
                            InternedPlace::Selection,
                            InternedPlace::Keys,
                        ] {
                            let to = self.place(effect);
                            self.write(&eligible, to, &[Step::Flatten, Step::Control]);
                        }
                    }
                    if self.has_sym(&self.dynamic_anchors, &actor.name)
                        && self.host(operation) == Some(HostAdapter::DocumentReaderV2)
                    {
                        // Semantic target existence depends on the admitted document,
                        // revision and range/key membership, never decoration paint.
                        let range = self.member(actor, MemberOwner::Static("anchors"), "range");
                        let key = self.member(actor, MemberOwner::Static("anchors"), "key");
                        let focus = self.member(actor, MemberOwner::Static("anchors"), "focus");
                        for name in ["document", "revision"] {
                            let semantic =
                                with(&value, &[Step::Select(field(name)), Step::Flatten]);
                            for target in [range, key, focus] {
                                self.write(&semantic, target, &[]);
                            }
                        }
                        for target in [range, key, focus] {
                            self.write(pc, target, &[Step::Control]);
                        }
                        for name in ["key", "range"] {
                            let semantic = with(
                                &value,
                                &[
                                    Step::Select(field("decorations")),
                                    Step::Select(Seg::Each),
                                    Step::Select(field(name)),
                                    Step::Flatten,
                                ],
                            );
                            self.write(&semantic, key, &[]);
                            self.write(&semantic, focus, &[]);
                        }
                        self.write(
                            &value,
                            key,
                            &[Step::Select(field("decorations")), Step::Whole],
                        );
                        self.write(
                            &value,
                            focus,
                            &[Step::Select(field("decorations")), Step::Whole],
                        );
                        self.write(
                            &value,
                            focus,
                            &[Step::Select(field("interactive")), Step::Flatten],
                        );
                    }
                    if let Some(reference) = reference {
                        let reference = self.eval(actor, env, reference);
                        self.mounted(actor, &reference, pc);
                        value = join(value, with(&reference, &[Step::Flatten]));
                    }
                    let request = self.deliver(actor, operation, &value, pc, None);
                    let own = (self.host(operation) == Some(HostAdapter::DocumentEditor))
                        .then(|| self.editor(actor, reference.as_ref()));
                    // What the view was given can come back in what it reports.
                    let mut payload = Val::new();
                    match own {
                        // An editor told apart from the actor's others holds
                        // what this view was given. The request port holds
                        // that of every view of the capability, so it is not
                        // read here.
                        Some(own) if own != Editor::Any => {
                            let held = self.held_by_name(&actor.name, own);
                            self.write(&value, held, &[Step::Flatten]);
                            self.write(pc, held, &[]);
                        }
                        // Otherwise everything the capability was sent
                        // (`relays` puts it in the actor's one editor place).
                        _ => payload.push((request, vec![Step::Flatten])),
                    }
                    if let Some(own) = own {
                        let actor_sym = self.sym(&actor.name);
                        let op_sym = self.sym(operation);
                        self.aimed
                            .entry((actor_sym, op_sym))
                            .or_default()
                            .insert(own);
                    }
                    if let Some(id) = self.sites.at(*span) {
                        let id_sym = self.sym(id);
                        let site = self.place(InternedPlace::Site(id_sym));
                        payload.push((site, Vec::new()));
                        if let Some(own) = own {
                            // What is typed into an editor is in the editor.
                            let held = self.held_by_name(&actor.name, own);
                            self.edge(site, held, Vec::new());
                        }
                    }
                    if let Some(own) = own {
                        // So is what editor commands put there (`relays`):
                        // those that name this editor, and those the walk
                        // could not place.
                        for editor in BTreeSet::from([own, Editor::Any]) {
                            payload.push((self.held_by_name(&actor.name, editor), Vec::new()));
                        }
                        // The runtime numbers each editor view of the page
                        // as it is mounted, with one counter for the page,
                        // and every event an editor reports, and every
                        // editor state and command reply, carries that
                        // number. So what decides the mount of any editor
                        // view of the page, in any actor, is in what each
                        // reports (`relays` adds the replies).
                        let attachments = self.place(InternedPlace::Attachments);
                        self.write(pc, attachments, &[]);
                        self.edge(request, attachments, vec![Step::Flatten]);
                        payload.push((attachments, Vec::new()));
                        // A snapshot of the edited document that the page's
                        // document ledger refuses is reported as an event.
                        payload.push((self.place(InternedPlace::Documents), Vec::new()));
                    }
                    if own.is_some() && self.has_sym(&self.dynamic_anchors, &actor.name) {
                        let target =
                            self.member(actor, MemberOwner::Static("anchors"), "selection");
                        self.write(&payload, target, &[Step::Flatten]);
                        self.write(pc, target, &[]);
                        let selection = self.place(InternedPlace::Selection);
                        self.edge(selection, target, vec![Step::Control]);
                        let focus = self.member(actor, MemberOwner::Static("anchors"), "focus");
                        self.edge(target, focus, vec![Step::Control]);
                    }
                    if self.host(operation) == Some(HostAdapter::NavigationGuard) {
                        // A guard reports when the page is asked to navigate
                        // and no guard asked before it refused (`guards`).
                        payload.push((self.place(InternedPlace::Navigation), Vec::new()));
                    }
                    if self.host(operation) == Some(HostAdapter::Shortcut) {
                        // A shortcut view reports a key press only if
                        // nothing prevented or stopped it first
                        // (`shortcuts`), and not one that lands where the
                        // page moved focus to an editable control.
                        payload.push((self.place(InternedPlace::Keys), Vec::new()));
                        payload = join(payload, self.focus());
                    }
                    if self.selecting
                        && matches!(
                            self.host(operation),
                            Some(HostAdapter::DocumentEditor | HostAdapter::DocumentReaderV2)
                        )
                    {
                        // Native input and retained editor state can also
                        // decide a later selection restore, even when the
                        // application discards the editor's changed event.
                        let selection = self.place(InternedPlace::Selection);
                        self.write(&payload, selection, &[Step::Flatten, Step::Control]);
                    }
                    if self.selecting && self.host(operation) == Some(HostAdapter::DocumentReaderV2)
                    {
                        // A command or focus change in any actor may replace
                        // native Selection and produce SelectionCleared here,
                        // without another user gesture in this reader.
                        payload.push((self.place(InternedPlace::Selection), vec![Step::Control]));
                    }
                    if self.host(operation) == Some(HostAdapter::Visibility) {
                        // What the program scrolls decides what comes into
                        // view.
                        payload = join(payload, self.scroll());
                    }
                    if self.labelling > 0
                        && let Some((labels, _)) = self.labels(actor).first().cloned()
                    {
                        // A view inside a label can render the label's first
                        // labelable descendant.
                        self.write(&value, labels, &[Step::Flatten, Step::Control]);
                        self.write(pc, labels, &[Step::Flatten, Step::Control]);
                    }
                    // Whether a host view reports at all is decided by what
                    // it was given and what it holds (an enabling flag, a
                    // threshold, a document a command changed), whether or
                    // not the handler reads what is reported.
                    // And by whether a modal dialog covers it, whether a
                    // label activates a control it renders, and whether a
                    // shortcut prevents a press on content it renders.
                    let covered = self.layer();
                    let activates = self.labels(actor);
                    let keys = self.keys();
                    let reported = self.compact(join(
                        join(join(join(pc.clone(), covered), activates), keys),
                        with(&payload, &[Step::Control]),
                    ));
                    self.fire(actor, env, &reported, event, payload);
                }
                ir::Node::Element {
                    span,
                    tag,
                    binding,
                    events,
                    attributes,
                    dynamic,
                    children,
                    ..
                } => {
                    self.at(*span);
                    // An element's gating attributes and event policies
                    // decide whether an interaction on it or inside it
                    // happens, as a template conditional does for its subtree.
                    let mut gated = pc.clone();
                    if self.touch_policy {
                        let layout = self.place(InternedPlace::Layout);
                        let observes = self.touch_siblings
                            || attributes
                                .keys()
                                .chain(dynamic.keys())
                                .any(|name| self.touch_attributes.contains(name));
                        if observes {
                            self.write(pc, layout, &[Step::Flatten]);
                        }
                        for (name, value) in dynamic {
                            if self.touch_attributes.contains(name) {
                                let value = self.eval(actor, env, value);
                                self.write(&join(value, pc.clone()), layout, &[Step::Flatten]);
                            }
                        }
                    }
                    for (name, value) in dynamic {
                        if name.starts_with("style:") {
                            let dependency = self.eval(actor, env, value);
                            let layout = self.place(InternedPlace::Layout);
                            self.write(&join(dependency, pc.clone()), layout, &[Step::Flatten]);
                        }
                    }
                    for name in GATES {
                        if let Some(value) = dynamic.get(*name) {
                            let value = self.eval(actor, env, value);
                            gated = join(gated, with(&value, &[Step::Flatten, Step::Control]));
                        }
                    }
                    if dynamic.contains_key("anchor") {
                        let mounted =
                            self.member(actor, MemberOwner::Static("references"), "mounted");
                        gated = join(gated, vec![(mounted, vec![Step::Control])]);
                    }
                    // The attributes of an element in a drag role act as an
                    // event policy of it, and those of every element in a
                    // role inside a surface as one of the surface
                    // (`drag_attributes`).
                    let role = self.drag_attributes(actor, env, attributes, dynamic);
                    if let Some(decides) = &role {
                        gated = join(gated, decides.clone());
                    }
                    if surface(attributes) {
                        let mut inside = Val::new();
                        self.policies(actor, env, &Val::new(), children, &mut inside, true);
                        gated = join(gated, inside);
                    }
                    let mut payload = Val::new();
                    if !events.is_empty() {
                        self.inputs(actor, env, std::slice::from_ref(node), &mut payload);
                    }
                    // A policy reads the event it decides on.
                    let mut at = env.clone();
                    at.payload = Some(payload.clone());
                    for event in events.values() {
                        for expr in event.policy.iter().flat_map(|policy| policy.iter()) {
                            gated = join(gated, self.control(actor, &at, expr));
                        }
                    }
                    // `shown` decides what the element and its contents
                    // request and are given; `pc` decides an interaction
                    // with it, which a dialog or popup elsewhere can prevent.
                    let shown = self.compact(gated);
                    self.shows(actor, tag, attributes, dynamic, &shown);
                    if self.anchor_depth > 0
                        && (["button", "input", "select", "textarea", "summary", "a"]
                            .contains(&tag.as_str())
                            || attributes.contains_key("tabindex")
                            || dynamic.contains_key("tabindex"))
                    {
                        let mut eligible = shown.clone();
                        if let Some(tab) = dynamic.get("tabindex") {
                            eligible = join(eligible, self.eval(actor, env, tab));
                        }
                        for effect in [
                            InternedPlace::Focus,
                            InternedPlace::Selection,
                            InternedPlace::Keys,
                        ] {
                            let to = self.place(effect);
                            self.write(&eligible, to, &[Step::Flatten, Step::Control]);
                        }
                    }
                    if dynamic.contains_key("anchor") {
                        let mounted =
                            self.member(actor, MemberOwner::Static("references"), "mounted");
                        let target_focus =
                            self.member(actor, MemberOwner::Static("anchors"), "focus");
                        let layer = self.layer();
                        let focus = self.focus();
                        let effects = join(
                            join(join(shown.clone(), layer), focus),
                            vec![
                                (mounted, vec![Step::Control]),
                                (target_focus, vec![Step::Flatten]),
                            ],
                        );
                        for effect in [
                            InternedPlace::Focus,
                            InternedPlace::Selection,
                            InternedPlace::Keys,
                        ] {
                            let target = self.place(effect);
                            self.write(&effects, target, &[Step::Flatten, Step::Control]);
                        }
                    }
                    if role.is_some() || events.values().any(|event| event.policy.is_some()) {
                        // A prevented or stopped key press is not reported
                        // by a shortcut view (`shortcuts`).
                        let stopped = join(std::mem::take(&mut self.stopped), shown.clone());
                        self.stopped = self.compact(stopped);
                        // And a stopped pointer press does not reach the
                        // listener with which an open popup closes when the
                        // page is pressed outside it.
                        if self.layered {
                            let layers = self.place(InternedPlace::Layers);
                            self.write(&shown, layers, &[Step::Flatten, Step::Control]);
                        }
                    }
                    if let Some(reference) = dynamic.get("ref") {
                        let reference = self.eval(actor, env, reference);
                        self.mounted(actor, &reference, &shown);
                    }
                    if tag == "label" || self.labelling > 0 {
                        self.label(actor, env, tag, dynamic, &shown);
                    }
                    if self.focusing {
                        self.focuses(actor, env, attributes, dynamic, &shown);
                    }
                    if tag == "form" && self.validates(children) {
                        // A submission that does not validate moves focus to
                        // the first invalid control, and scrolls to it. What
                        // the form's controls hold and require decides which.
                        let mut fields = Val::new();
                        self.inputs(actor, env, std::slice::from_ref(node), &mut fields);
                        let fields = self.compact(join(fields, shown.clone()));
                        for place in join(self.focus(), self.scroll()) {
                            self.write(&fields, place.0, &[Step::Flatten, Step::Control]);
                        }
                    }
                    let covered = self.layer();
                    let gated = self.compact(join(shown.clone(), covered));
                    let pc = &gated;
                    // A click on a label activates the control it labels
                    // (`label`), and a key press a shortcut view takes does
                    // not activate the link or button it was made on
                    // (`shortcuts`).
                    let activates = self.labels(actor);
                    let keys = self.keys();
                    // The person's next key presses and typed text reach
                    // the element the page last moved focus to.
                    let focus = self.focus();
                    if let Some(binding) = binding {
                        let mut input = match self.sites.at(*span) {
                            Some(id) => {
                                let id_sym = self.sym(id);
                                let site = self.place(InternedPlace::Site(id_sym));
                                vec![(site, Vec::new())]
                            }
                            None => Val::new(),
                        };
                        // A control can hold only what it offers: its own
                        // value, the option a radio stands for, and the values
                        // inside it, such as the options of a select.
                        for name in ["value", "checked", "option"] {
                            if let Some(value) = dynamic.get(name) {
                                let value = self.eval(actor, env, value);
                                input = join(input, with(&value, &[Step::Flatten]));
                            }
                        }
                        self.inputs(actor, env, children, &mut input);
                        let mut bound = join(join(pc.clone(), activates.clone()), focus.clone());
                        if document_text(&binding.value.ty) {
                            // Typed text the page's document ledger refuses
                            // is not stored.
                            bound.push((self.place(InternedPlace::Documents), Vec::new()));
                        }
                        let bound = self.compact(bound);
                        self.bind(actor, &binding.value, &input, &bound);
                    } else if let Some(id) = self.sites.at(*span) {
                        let id_sym = self.sym(id);
                        self.place(InternedPlace::Site(id_sym));
                    }
                    if !events.is_empty() {
                        let handled = self.compact(join(join(pc.clone(), activates), keys.clone()));
                        // Whether an event occurs can depend on what the
                        // element and the controls inside it hold and offer,
                        // whether or not the handler reads its payload. A
                        // submission is validated first, so `submit` runs
                        // only when every control is valid and `invalid`
                        // runs otherwise; a `change` is reported only when
                        // the selection or text differs. Only the events in
                        // `GESTURES` are taken to occur whatever is held.
                        let reported =
                            self.compact(join(handled.clone(), with(&payload, &[Step::Control])));
                        // A policy of an element inside this one can stop
                        // its event before it reaches this element, and can
                        // prevent what the browser would do next: a key
                        // press that would have submitted a form or
                        // activated a button. So it decides whether this
                        // element's handlers run, together with whether the
                        // element that declares it is shown.
                        let mut below = Val::new();
                        self.policies(actor, &at, &Val::new(), children, &mut below, false);
                        for (name, event) in events {
                            if name == "anchorlost" {
                                // A runtime-owned constant reason. Descendant held
                                // values and native bubbling policies do not decide
                                // this semantic lifecycle notification.
                                self.fire(actor, env, pc, event, Val::new());
                                continue;
                            }
                            // The opt-in runtime suppresses value-bearing
                            // focus/blur while a control draft is invalid or
                            // composing. That occurrence depends on its input
                            // site and enclosing bound state even if the action
                            // ignores the payload and writes a constant.
                            let validity_gated_gesture = ["input", "textarea"]
                                .contains(&tag.as_str())
                                && events.contains_key("valuerejected")
                                && ["focus", "blur"].contains(&name.as_str())
                                && (event.policy.is_some()
                                    || event
                                        .arguments
                                        .iter()
                                        .any(crate::render::event::reads_payload));
                            let occurs =
                                if GESTURES.contains(&name.as_str()) && !validity_gated_gesture {
                                    &handled
                                } else {
                                    &reported
                                };
                            let mut all = join(occurs.clone(), below.clone());
                            if name == "observe" {
                                // An observation is delivered when what its
                                // arguments evaluate to differs from what was
                                // last delivered, so every part of each
                                // argument decides whether the handler runs.
                                // The observations of an actor wait in one
                                // queue with a ceiling on entries, size and
                                // deliveries, and an actor that reaches it
                                // stops every observer: so what every
                                // observing element of the actor is given,
                                // and what shows it, decides every observer.
                                let queue = self.member(
                                    actor,
                                    MemberOwner::Static("observations"),
                                    "queued",
                                );
                                self.write(pc, queue, &[]);
                                for argument in &event.arguments {
                                    let value = self.eval(actor, &at, argument);
                                    all = join(all, with(&value, &[Step::Flatten, Step::Control]));
                                    self.write(&value, queue, &[Step::Flatten, Step::Control]);
                                }
                                all.push((queue, Vec::new()));
                            }
                            if [
                                "focuswithin",
                                "keydown",
                                "keyup",
                                "textkeydown",
                                "input",
                                "change",
                                "click",
                                "submit",
                                "invalid",
                                "valuerejected",
                                "activation",
                                "toggle",
                            ]
                            .contains(&name.as_str())
                            {
                                // Focus the page moves on its own is reported
                                // as focus leaving a `focuswithin` element,
                                // and decides which element the next key
                                // presses and typed text reach (`focuses`),
                                // including native click/submit activation.
                                all = join(all, focus.clone());
                            }
                            if self.capturing {
                                let pointer = self.place(InternedPlace::Pointer);
                                if name == "pointerdown" {
                                    // A delivered press captures the pointer
                                    // for this element.
                                    self.write(&all, pointer, &[]);
                                } else if [
                                    "pointerup",
                                    "pointermove",
                                    "pointercancel",
                                    "pointerenter",
                                    "pointerleave",
                                ]
                                .contains(&name.as_str())
                                {
                                    // Which element a captured pointer's
                                    // later events reach.
                                    all.push((pointer, Vec::new()));
                                }
                            }
                            let decides = self.compact(all);
                            self.fire(actor, env, &decides, event, payload.clone());
                        }
                        self.at(*span);
                    }
                    self.drag(actor, env, pc, attributes, dynamic);
                    for (key, value) in dynamic {
                        let effect = match key.split_once(':').map(|(kind, _)| kind) {
                            Some("route") => Some(HostEffect::RoutePublish),
                            Some("external") => Some(HostEffect::ExternalOpen),
                            // With inline delivery no request is made.
                            _ => (self.asset_files && matches!(value.ty, Type::Asset(_)))
                                .then_some(HostEffect::AssetRequest),
                        };
                        if let Some(effect) = effect {
                            let value = self.eval(actor, env, value);
                            let to = self.direct_effect(effect);
                            self.write(&value, to, &[Step::Flatten]);
                            // An asset is requested when the element is
                            // shown, whether it loads at once or lazily:
                            // the possibility of the request is the effect,
                            // not whether a scroll brings it into view. A
                            // link is followed when it is used.
                            if effect == HostEffect::AssetRequest {
                                self.write(&shown, to, &[]);
                            } else {
                                self.write(pc, to, &[]);
                                self.write(&keys, to, &[]);
                                // Enter can activate a focused native link.
                                self.write(&focus, to, &[]);
                            }
                        }
                    }
                    if tag == "label" {
                        self.labelling += 1;
                    }
                    let anchored = dynamic.contains_key("anchor");
                    self.anchor_depth += usize::from(anchored);
                    self.view(actor, env, &shown, children);
                    self.anchor_depth -= usize::from(anchored);
                    if tag == "label" {
                        self.labelling -= 1;
                    }
                }
            }
        }
    }

    /// What an element in a drag role gives its interaction. A drop delivers
    /// the `drag:value` of the source that was dragged and of the target it
    /// was dropped on, and with `insert` placement the `drag:key` of the
    /// element it was dropped before. Whether a drop is delivered depends on
    /// which elements hold a role and on every `drag:` attribute of each: a
    /// disabled role takes no part, a changed key or value ends a drag in
    /// progress, and the order decides which target the keyboard reaches.
    fn drag(
        &mut self,
        actor: &ir::Actor,
        env: &Env,
        pc: &Val,
        attributes: &BTreeMap<String, String>,
        dynamic: &BTreeMap<String, Expr>,
    ) {
        for (role, member) in DRAG_ROLES {
            let Some(name) = attributes.get(*role) else {
                continue;
            };
            let actor_sym = self.sym(&actor.name);
            let name_sym = self.sym(name);
            self.roles.insert((actor_sym, name_sym, *role));
            let to = self.member(actor, MemberOwner::Interaction(name_sym), member);
            self.write(pc, to, &[]);
            for (key, value) in dynamic {
                if !key.starts_with("drag:") {
                    continue;
                }
                let value = self.eval(actor, env, value);
                if key == "drag:value" {
                    self.write(&value, to, &[]);
                    continue;
                }
                self.write(&value, to, &[Step::Flatten, Step::Control]);
                if key == "drag:key" && *role != "drag:surface" {
                    let anchor = self.member(actor, MemberOwner::Interaction(name_sym), "anchor");
                    self.write(&value, anchor, &[Step::Flatten]);
                    self.write(pc, anchor, &[]);
                }
            }
        }
    }

    /// What decides whether a drag can begin from or over an element in a
    /// drag role, as control: every part of each of its `drag:` attributes
    /// (and in `web-legacy`, of its `data-drag-` and `data-drop-` attributes
    /// and the `aria-label` that names it). `None` for an element in no role.
    ///
    /// The drag engine listens on each surface in the capture phase. A Space
    /// or Enter press on a source, and the click that follows a pointer drag,
    /// is taken by the engine when a drag can begin and is stopped before it
    /// reaches the source or any element around it; during a keyboard drag
    /// it takes the arrow keys, Escape, Space and Enter of every element in
    /// the surface. So these attributes act as an event policy of the
    /// element that carries them, and those of every element in a role
    /// inside a surface as one of the surface.
    fn drag_attributes(
        &mut self,
        actor: &ir::Actor,
        env: &Env,
        attributes: &BTreeMap<String, String>,
        dynamic: &BTreeMap<String, Expr>,
    ) -> Option<Val> {
        let typed = DRAG_ROLES
            .iter()
            .any(|(role, _)| attributes.contains_key(*role));
        let legacy = surface(attributes)
            || ["data-drag-source", "data-drop-target"]
                .iter()
                .any(|key| attributes.contains_key(*key) || dynamic.contains_key(*key));
        if !typed && !legacy {
            return None;
        }
        let mut out = Val::new();
        for (key, value) in dynamic {
            if key.starts_with("drag:")
                || key.starts_with("data-drag-")
                || key.starts_with("data-drop-")
                || (legacy && key == "aria-label")
            {
                let value = self.eval(actor, env, value);
                out = join(out, with(&value, &[Step::Flatten, Step::Control]));
            }
        }
        Some(self.compact(out))
    }

    /// A drop: the interaction's action, called with what the elements in
    /// its roles gave it (`drag`). Which source the user drags and where it
    /// is dropped is the user's choice among those elements and is not a
    /// value of the program.
    fn interaction(&mut self, actor: &ir::Actor, interaction: &ir::Interaction) {
        self.at(interaction.span);
        let actor_sym = self.sym(&actor.name);
        let name_sym = self.sym(&interaction.name);
        let mut held = Vec::new();
        for member in ["surface", "dragged", "dropped", "anchor"] {
            let node = self.member(actor, MemberOwner::Interaction(name_sym), member);
            held.push(vec![(node, Vec::new())]);
        }
        let [surface, dragged, dropped, anchor]: [Val; 4] = held.try_into().expect("four members");
        // The checker found the sources and targets of an interaction in
        // the same view. Where it recorded a delivery and this walk did not
        // find both roles, what a drop carries is not known.
        let agrees = interaction.arguments.is_empty()
            || ["drag:source", "drag:target"]
                .iter()
                .all(|role| self.roles.contains(&(actor_sym, name_sym, *role)));
        let mut env = Env::default();
        let drag_source_sym = self.sym("$dragSource");
        let drag_target_sym = self.sym("$dragTarget");
        env.locals.insert(drag_source_sym, dragged.clone());
        env.locals.insert(drag_target_sym, dropped.clone());
        // A drop is delivered only when the acceptance expression holds for
        // the pair, and a change to either value or to anything else the
        // roles were given ends the drag before it is delivered.
        let mut pc = self.control(actor, &env, &interaction.accept);
        for value in [&surface, &dragged, &dropped, &anchor] {
            pc = join(pc, with(value, &[Step::Flatten, Step::Control]));
        }
        let mut arguments = vec![dragged, dropped];
        if interaction.placement == "insert" {
            arguments.push(with(&anchor, &[Step::Flatten]));
        }
        if !agrees {
            let unknown = self.place(InternedPlace::Unknown);
            pc.push((unknown, vec![Step::Control]));
            for argument in &mut arguments {
                argument.push((unknown, Vec::new()));
            }
        }
        let pc = self.compact(pc);
        self.call(actor, &interaction.action, &arguments, &pc);
    }

    fn adapter(&self, capability: &str) -> Option<AdapterEffect> {
        self.host(capability).map(host_adapter_effect)
    }

    /// Whether the binding of `capability` names a `fallback` route.
    fn falls_back(&self, capability: &str) -> bool {
        self.bindings
            .get(capability)
            .and_then(|binding| binding.configuration.as_ref())
            .and_then(|configuration| configuration.get("fallback"))
            .is_some_and(|fallback| !fallback.is_null())
    }

    fn requests(&self) -> Vec<(Sym, Sym, NodeId)> {
        let mut out: Vec<(Sym, Sym, NodeId)> = self
            .place_keys
            .iter()
            .enumerate()
            .filter_map(|(node, place)| match *place {
                InternedPlace::Request { actor, capability } => Some((actor, capability, node)),
                _ => None,
            })
            .collect();
        out.sort_by(|(a1, c1, _), (a2, c2, _)| {
            self.interner
                .resolve(*a1)
                .cmp(self.interner.resolve(*a2))
                .then_with(|| self.interner.resolve(*c1).cmp(self.interner.resolve(*c2)))
        });
        out
    }

    /// Edges that follow from what a capability is, not from where it is used.
    fn finish(&mut self, program: &ir::Program) {
        if self.out.overflow {
            return;
        }
        // These edges have no source position of their own.
        self.at(Span::default());
        // The passes below are charged to the same budget as the walk, one
        // unit for each item a loop visits, and stop as soon as the walk or
        // the graph is exhausted.
        let mut state: HashMap<_, Vec<_>> = HashMap::new();
        for (node, place) in self.place_keys.iter().enumerate() {
            if let InternedPlace::State { actor, scope, name } = *place {
                state.entry((actor, name)).or_default().push((scope, node));
            }
        }
        for nodes in state.values_mut() {
            nodes.sort_by_key(|(scope, _)| *scope);
        }
        if self.charge(self.place_keys.len()) {
            return;
        }
        // Every write of a field, by any action or bound control, changes
        // its version, so each writer's value and context reach the guard of
        // an action that captured the field. The dependency keys do not
        // name a component scope; every scope's field of that name is taken.
        let mut guarded: Vec<(Sym, Sym)> = std::mem::take(&mut self.guarded).into_iter().collect();
        guarded.sort_by(|(a1, act1), (a2, act2)| {
            self.interner
                .resolve(*a1)
                .cmp(self.interner.resolve(*a2))
                .then_with(|| {
                    self.interner
                        .resolve(*act1)
                        .cmp(self.interner.resolve(*act2))
                })
        });
        for (actor_sym, action_sym) in guarded {
            if self.spent() {
                return;
            }
            let actor_name = self.interner.resolve(actor_sym);
            let action_name = self.interner.resolve(action_sym);
            let Some(actor) = program.actors.iter().find(|item| item.name == actor_name) else {
                continue;
            };
            let Some(action) = actor.actions.iter().find(|item| item.name == action_name) else {
                continue;
            };
            let fresh = self.member(actor, MemberOwner::Action(action_sym), "fresh");
            // What the handlers that dispatch this action held (`fire`)
            // decides whether a run continues after an await and whether a
            // queued run starts, so it reaches every statement.
            let captured = InternedPlace::Member {
                actor: actor_sym,
                owner: MemberOwner::Action(action_sym),
                member: "captured",
            };
            if let Some(&captured) = self.places.get(&captured) {
                let called = self.place(InternedPlace::Called {
                    actor: actor_sym,
                    action: action_sym,
                });
                self.edge(captured, called, Vec::new());
            }
            for key in &action.dependencies {
                let mut fields = Vec::new();
                if let Some(store) = key.strip_prefix("data:") {
                    let place = if let Some((s, f)) = store.split_once('.') {
                        let s = self.sym(s);
                        let f = self.sym(f);
                        InternedPlace::Store { store: s, field: f }
                    } else {
                        let s = self.sym(store);
                        InternedPlace::StoreRaw(s)
                    };
                    fields.push(self.place(place));
                } else if let Some(field) = key.strip_prefix("state:") {
                    if let Some(field_sym) = self.interner.get(field)
                        && let Some(found) = state.get(&(actor_sym, field_sym))
                    {
                        fields.extend(found.iter().map(|(_, node)| *node));
                    }
                } else {
                    fields.push(self.place(InternedPlace::Unknown));
                }
                if self.charge(fields.len() + 1) {
                    return;
                }
                for field in fields {
                    self.edge(field, fresh, vec![Step::Whole, Step::Control]);
                }
                if let Some(field) = key.strip_prefix("state:")
                    && let Some(field_sym) = self.interner.get(field)
                {
                    let written = InternedPlace::Member {
                        actor: actor_sym,
                        owner: MemberOwner::State(field_sym),
                        member: "written",
                    };
                    if let Some(&written) = self.places.get(&written) {
                        self.edge(written, fresh, vec![Step::Flatten, Step::Control]);
                    }
                }
            }
        }
        let requests = self.requests();
        if self.charge(self.place_keys.len()) {
            return;
        }
        for (actor_sym, cap_sym, node) in requests {
            if self.spent() {
                return;
            }
            let capability = self.interner.resolve(cap_sym);
            let uses = match (
                self.policy.operations.get(capability),
                self.bindings.get(capability),
            ) {
                (Some(operation), Some(binding)) => (self.reader)(binding, operation.kind),
                _ => DocumentUse::default(),
            };
            let actor_name = self.interner.resolve(actor_sym);
            let Some(actor) = program.actors.iter().find(|item| item.name == actor_name) else {
                continue;
            };
            if uses.images && self.asset_files {
                let to = self.direct_effect(HostEffect::AssetRequest);
                self.edge(node, to, vec![Step::Flatten]);
                if self.host(self.interner.resolve(cap_sym)) == Some(HostAdapter::DocumentEditor) {
                    // An editor requests the images of the document it
                    // holds, not only of the one it was given: a command
                    // that inserts an image chooses a request, whether or
                    // not any handler reads the changed document.
                    let mut editors = self.aims(actor_sym, cap_sym);
                    editors.insert(Editor::Any);
                    for editor in editors {
                        let held = self.held(actor_sym, editor);
                        self.edge(held, to, vec![Step::Flatten]);
                    }
                }
            }
            if !uses.links {
                continue;
            }
            // A link the reader follows is delivered to the actor's own
            // navigation capabilities. It is followed on a press, which a
            // modal dialog that does not hold the reader keeps from it.
            // An enabled shortcut view that matches a press on a focused
            // link keeps the browser from following it (`keys`).
            let covered = self.layered.then(|| self.place(InternedPlace::Layers));
            let keys = self.shortcut.then(|| self.place(InternedPlace::Keys));
            for granted in &actor.uses {
                if self.spent() {
                    return;
                }
                if matches!(
                    self.adapter(granted),
                    Some(AdapterEffect::Selectable(
                        HostEffect::ExternalOpen | HostEffect::RoutePublish
                    ))
                ) {
                    let payload = self.request_payload(actor, granted);
                    let occ = self.request_occurrence(actor, granted);
                    self.edge(node, payload, vec![Step::Flatten]);
                    self.edge(node, occ, vec![Step::Flatten, Step::Control]);
                    for from in [covered, keys].into_iter().flatten() {
                        self.edge(from, occ, Vec::new());
                    }
                }
            }
        }
        // The pass above can add a navigation request.
        let requests = self.requests();
        if self.charge(self.place_keys.len()) {
            return;
        }
        for (actor_sym, cap_sym, node) in requests {
            if self.spent() {
                return;
            }
            let Some(kind) = self.kind(self.interner.resolve(cap_sym)) else {
                self.out.ungranted.insert((
                    self.interner.resolve(actor_sym).to_owned(),
                    self.interner.resolve(cap_sym).to_owned(),
                ));
                continue;
            };
            let mut arrivals = Vec::new();
            for port in LifecyclePort::ALL {
                if matches!(port_role(kind, *port), PortRole::Source { .. }) {
                    let to = self.place(InternedPlace::Port {
                        actor: actor_sym,
                        capability: cap_sym,
                        port: *port,
                    });
                    self.edge(node, to, vec![Step::Flatten]);
                    arrivals.push(to);
                }
            }
            // How a call completes decides whether the queries it is declared
            // to invalidate are requested again, by every actor that holds one.
            let invalidated: BTreeSet<&String> = self
                .policy
                .operations
                .get(self.interner.resolve(cap_sym))
                .into_iter()
                .flat_map(|operation| &operation.invalidates)
                .flat_map(|rule| &rule.queries)
                .collect();
            if !invalidated.is_empty() {
                for reader in &program.actors {
                    for resource in &reader.resources {
                        if self.spent() {
                            return;
                        }
                        if invalidated.contains(&resource.operation) {
                            let occ = self.request_occurrence(reader, &resource.operation);
                            for from in &arrivals {
                                self.edge(*from, occ, vec![Step::Whole, Step::Control]);
                            }
                        }
                    }
                }
            }
            if let Some(store) = self.policy.capabilities.get(self.interner.resolve(cap_sym)) {
                let s = self.sym(&store.store);
                let f = self.sym(&store.field);
                let to = self.place(InternedPlace::Store { store: s, field: f });
                self.edge(node, to, Vec::new());
            }
            if let Some(AdapterEffect::Selectable(effect)) =
                self.adapter(self.interner.resolve(cap_sym))
            {
                let to = self.place(InternedPlace::Effect(effect));
                self.edge(node, to, vec![Step::Flatten]);
            }
            // A history watch whose binding names a `fallback` route
            // replaces the page location with that route each time it reads
            // a location that does not parse: when it is requested, and on
            // each later history arrival and published route. The route it
            // writes is fixed; whether it writes is decided by whether the
            // watch is requested, so by every part of its request.
            if self.host(self.interner.resolve(cap_sym)) == Some(HostAdapter::HistoryWatch)
                && self.falls_back(self.interner.resolve(cap_sym))
            {
                let to = self.direct_effect(HostEffect::RoutePublish);
                self.edge(node, to, vec![Step::Flatten, Step::Control]);
            }
            // A `focus` call moves focus: the person's next key presses and
            // typed text reach the element it focused, and a `focuswithin`
            // element it moves focus out of is not told and reports
            // differently later.
            let host = self.host(self.interner.resolve(cap_sym));
            if self.focusing && host == Some(HostAdapter::Focus) {
                let to = self.place(InternedPlace::Focus);
                self.edge(node, to, vec![Step::Flatten, Step::Control]);
            }
            if self.selecting
                && matches!(
                    host,
                    Some(
                        HostAdapter::DocumentEditor
                            | HostAdapter::EditorCommand
                            | HostAdapter::DocumentReaderV2
                            | HostAdapter::Focus
                    )
                )
            {
                // Requests include input values and mount/call control. Editor
                // present/restore, command application, reader restore/reset,
                // and focus can change the page-wide native Selection.
                let selection = self.place(InternedPlace::Selection);
                self.edge(node, selection, vec![Step::Flatten, Step::Control]);
            }
            // A `scroll_to` call scrolls, and a `focus` call scrolls unless
            // it asks not to.
            if self.scrolled
                && matches!(
                    host,
                    Some(
                        HostAdapter::Focus | HostAdapter::ScrollTo | HostAdapter::DocumentReaderV2
                    )
                )
            {
                let to = self.place(InternedPlace::Scroll);
                self.edge(node, to, vec![Step::Flatten, Step::Control]);
            }
            // Retiring the page deletes every preference the page wrote or
            // read, so a sign-out and a preference read decide what the
            // page leaves in storage.
            if matches!(
                host,
                Some(HostAdapter::SessionEnd | HostAdapter::PreferenceRead)
            ) {
                let to = self.direct_effect(HostEffect::PreferenceStore);
                self.edge(node, to, vec![Step::Flatten, Step::Control]);
            }
        }
        self.guards();
        self.modal();
        self.shortcuts();
        self.references();
        self.relays();
        self.coupled(program);
        if self.selecting {
            // Include all already-modeled automatic focus paths: mount/fallback,
            // dialog/popup arbitration, form validation and reference eligibility.
            let focus = self.place(InternedPlace::Focus);
            let selection = self.place(InternedPlace::Selection);
            self.edge(focus, selection, vec![Step::Flatten, Step::Control]);
        }
        // Last: the passes above add places that hold documents.
        self.documents(program);
    }

    /// Couplings between places of one actor that the walk fills in any
    /// order. A label whose `for` names an element that is not mounted
    /// loses its `for` and activates its first labelable descendant, so what
    /// mounts and names each referenced element decides a label with a
    /// `for`. Every reference the view mounts is in the actor's reference
    /// budget.
    fn coupled(&mut self, program: &ir::Program) {
        if self.charge(program.actors.len()) {
            return;
        }
        for actor in &program.actors {
            let Some(actor_sym) = self.interner.get(&actor.name) else {
                continue;
            };
            let mounted = InternedPlace::Member {
                actor: actor_sym,
                owner: MemberOwner::Static("references"),
                member: "mounted",
            };
            let Some(&mounted) = self.places.get(&mounted) else {
                continue;
            };
            if self.label_for.contains(&actor_sym)
                && let Some((labels, _)) = self.labels(actor).first().cloned()
            {
                self.edge(mounted, labels, Vec::new());
            }
            let budget = self.budget(&actor.name);
            self.edge(mounted, budget, Vec::new());
        }
    }

    /// Shortcut views. Each listens for key presses on the page and reports
    /// one that matches its keys unless the press was prevented before it
    /// arrived: by another shortcut view that matched it while enabled, or
    /// by an element whose event policy prevents or stops the event. So what
    /// every shortcut view of the page was given, and what every event
    /// policy of the page reads with what shows its element, decides whether
    /// each shortcut view reports, whichever actor shows it. Which views
    /// share a key, which is asked first, which event a policy is for and
    /// which element a press reaches are not told apart.
    fn shortcuts(&mut self) {
        let stopped = std::mem::take(&mut self.stopped);
        let Some(&keys) = self.places.get(&InternedPlace::Keys) else {
            return;
        };
        let requests = self.requests();
        if self.charge(requests.len()) {
            return;
        }
        self.write(&stopped, keys, &[]);
        for (_, cap_sym, request) in requests {
            if self.host(self.interner.resolve(cap_sym)) == Some(HostAdapter::Shortcut) {
                self.edge(request, keys, vec![Step::Flatten, Step::Control]);
            }
        }
    }

    /// Whether a value of type `ty` can hold a document, a document value or
    /// a document text. A record or union this walk does not know is taken
    /// to hold one; `seen` stops a recursive type.
    fn holds(&self, ty: &Type, seen: &mut BTreeSet<String>) -> bool {
        match ty {
            Type::Document | Type::DocumentValue | Type::DocText => true,
            Type::Record(name) => {
                if !seen.insert(name.clone()) {
                    return false;
                }
                if let Some(fields) = self.schemas.get(name) {
                    fields.values().any(|field| self.holds(field, seen))
                } else if let Some(union) = self.unions.iter().find(|union| &union.name == name) {
                    union
                        .variants
                        .iter()
                        .filter_map(|(_, ty)| ty.as_ref())
                        .any(|ty| self.holds(ty, seen))
                } else if let Some(variants) = self.policy.unions.get(name) {
                    variants.values().flatten().any(|ty| self.holds(ty, seen))
                } else {
                    true
                }
            }
            Type::List(inner)
            | Type::Option(inner)
            | Type::Patch(inner)
            | Type::Outcome(inner)
            | Type::Form(inner)
            | Type::Submission(inner)
            | Type::Issue(inner)
            | Type::Flags(inner)
            | Type::Snapshot(inner)
            | Type::QueryEntry(inner) => self.holds(inner, seen),
            Type::Application(_) | Type::Abstract(..) => true,
            Type::Asset(_)
            | Type::ElementRef(_)
            | Type::Anchor
            | Type::Text
            | Type::Number
            | Type::Bool
            | Type::Null
            | Type::Never => false,
        }
    }

    fn holding(&self, ty: &Type) -> bool {
        self.holds(ty, &mut BTreeSet::new())
    }

    /// Whether any type the program declares or is given names a document,
    /// a document value or a document text. Every type is built from those
    /// the record schemas, the unions, the operations and the state name.
    fn mentions_documents(&self, program: &ir::Program) -> bool {
        fn mentions(ty: &Type) -> bool {
            match ty {
                Type::Document | Type::DocumentValue | Type::DocText => true,
                Type::List(inner)
                | Type::Option(inner)
                | Type::Patch(inner)
                | Type::Outcome(inner)
                | Type::Form(inner)
                | Type::Submission(inner)
                | Type::Issue(inner)
                | Type::Flags(inner)
                | Type::Snapshot(inner)
                | Type::QueryEntry(inner) => mentions(inner),
                _ => false,
            }
        }
        self.schemas
            .values()
            .flat_map(BTreeMap::values)
            .any(mentions)
            || self
                .unions
                .iter()
                .flat_map(|union| union.variants.iter().filter_map(|(_, ty)| ty.as_ref()))
                .any(mentions)
            || self
                .policy
                .unions
                .values()
                .flat_map(|variants| variants.values().flatten())
                .any(mentions)
            || self
                .policy
                .records
                .values()
                .flat_map(BTreeMap::values)
                .any(mentions)
            || self
                .policy
                .operations
                .values()
                .any(|operation| mentions(&operation.input) || mentions(&operation.output))
            || self
                .policy
                .data
                .values()
                .flat_map(|data| data.fields.values())
                .any(mentions)
            || program.actors.iter().any(|actor| {
                actor
                    .state
                    .iter()
                    .chain(actor.scope_fields.values().flatten())
                    .any(|state| mentions(&state.field.ty))
                    || actor
                        .resources
                        .iter()
                        .any(|resource| mentions(&resource.ty))
            })
            || program.components.iter().any(|component| {
                component
                    .state
                    .iter()
                    .any(|state| mentions(&state.field.ty))
            })
    }

    /// The document retention ledger. The runtime keeps one store of
    /// documents for the page and counts, for each actor and for the page,
    /// the documents, their bytes and the holders that keep them: state
    /// fields, resources, requests, runs, outputs, editors and drags. A
    /// holder that would pass a ceiling is refused (`DOCUMENT_LIMIT`): an
    /// arriving document fails its call or its resource, and a state write
    /// or a run fails (limit 25). So every part of every value that holds a
    /// document, in any actor, decides how every call that carries one ends.
    /// One place for the page: its ceiling couples every actor, so a place
    /// for each actor would add no dependency. Which document is retained
    /// where, and how large it is, is not told apart.
    fn documents(&mut self, program: &ir::Program) {
        if !self.mentions_documents(program) {
            return;
        }
        let mut places: Vec<(Place, NodeId)> = self
            .place_keys
            .iter()
            .enumerate()
            .map(|(node, place)| (place.materialize(&self.interner), node))
            .collect();
        places.sort_by(|(a, _), (b, _)| a.cmp(b));
        if self.charge(places.len()) {
            return;
        }
        let output = |lower: &Self, capability: &str| {
            lower
                .policy
                .operations
                .get(capability)
                .is_some_and(|operation| lower.holding(&operation.output))
        };
        let input = |lower: &Self, capability: &str| match lower.policy.operations.get(capability) {
            Some(operation) => lower.holding(&operation.input),
            None => lower
                .policy
                .capabilities
                .get(capability)
                .and_then(|store| {
                    lower
                        .policy
                        .data
                        .get(&store.store)?
                        .fields
                        .get(&store.field)
                })
                .is_none_or(|ty| lower.holding(ty)),
        };
        let mut held = Vec::new();
        let mut decided = Vec::new();
        for (place, node) in places {
            if self.spent() {
                return;
            }
            let Some(actor) = (match &place {
                Place::State { actor, .. }
                | Place::Parameter { actor, .. }
                | Place::Member { actor, .. }
                | Place::Port { actor, .. }
                | Place::Request { actor, .. } => {
                    program.actors.iter().find(|item| &item.name == actor)
                }
                _ => None,
            }) else {
                if let Place::Store(name) = &place {
                    let ty = name
                        .split_once('.')
                        .and_then(|(store, field)| self.policy.data.get(store)?.fields.get(field));
                    if ty.is_none_or(|ty| self.holding(ty)) {
                        held.push(node);
                    }
                }
                continue;
            };
            match &place {
                Place::State { scope, name, .. } => {
                    let mut types = Vec::new();
                    if scope.is_none() {
                        types.extend(actor.state.iter().filter(|state| &state.field.name == name));
                    } else {
                        types.extend(
                            actor
                                .scope_fields
                                .values()
                                .flatten()
                                .chain(program.components.iter().flat_map(|item| &item.state))
                                .filter(|state| &state.field.name == name),
                        );
                    }
                    if types.is_empty() || types.iter().any(|state| self.holding(&state.field.ty)) {
                        held.push(node);
                    }
                }
                Place::Parameter { action, name, .. } => {
                    let ty = actor
                        .actions
                        .iter()
                        .find(|item| &item.name == action)
                        .and_then(|item| item.parameters.iter().find(|item| &item.name == name))
                        .map(|parameter| &parameter.ty);
                    if ty.is_none_or(|ty| self.holding(ty)) {
                        held.push(node);
                    }
                }
                Place::Member { owner, member, .. } => {
                    if let Some(resource) = owner.strip_prefix("resource:") {
                        let found = actor.resources.iter().find(|item| item.name == resource);
                        let holds = found.is_none_or(|item| {
                            self.holding(&item.ty)
                                || output(self, &item.operation)
                                || input(self, &item.operation)
                        });
                        if holds && *member == "data" {
                            held.push(node);
                        }
                        if holds && *member == "status" {
                            decided.push(node);
                        }
                    } else if let Some(interaction) = owner.strip_prefix("interaction:") {
                        let found = actor
                            .interactions
                            .iter()
                            .find(|item| item.name == interaction);
                        if found.is_none_or(|item| {
                            self.holding(&item.source) || self.holding(&item.target)
                        }) {
                            held.push(node);
                        }
                    } else if *member == "held" {
                        held.push(node);
                    }
                }
                Place::Port {
                    capability, port, ..
                } => {
                    let carries = output(self, capability);
                    if carries && matches!(port, LifecyclePort::Result | LifecyclePort::Item) {
                        held.push(node);
                    }
                    if carries || input(self, capability) {
                        decided.push(node);
                    }
                }
                Place::Request { capability, .. } if input(self, capability) => held.push(node),
                _ => (),
            }
        }
        if held.is_empty() || self.charge(held.len() + decided.len()) {
            return;
        }
        let ledger = self.place(InternedPlace::Documents);
        for from in held {
            self.edge(from, ledger, vec![Step::Flatten, Step::Control]);
        }
        for to in decided {
            self.edge(ledger, to, Vec::new());
        }
    }

    /// Focus and scrolling. The `focus` and `scroll_to` adapters reply by
    /// whether the element their target names, and for scrolling the
    /// scroller around it, is mounted, shown and enabled. So the conditions,
    /// collections and gating attributes around and on each element of the
    /// actor that carries a reference decide how each such call ends.
    fn references(&mut self) {
        let requests = self.requests();
        if self.charge(requests.len()) {
            return;
        }
        for (actor_sym, cap_sym, _) in requests {
            if self.spent() {
                return;
            }
            if !matches!(
                self.host(self.interner.resolve(cap_sym)),
                Some(HostAdapter::Focus | HostAdapter::ScrollTo | HostAdapter::DocumentReaderV2)
            ) {
                continue;
            }
            let mounted = InternedPlace::Member {
                actor: actor_sym,
                owner: MemberOwner::Static("references"),
                member: "mounted",
            };
            let Some(&mounted) = self.places.get(&mounted) else {
                continue;
            };
            for to in self.sources(actor_sym, cap_sym) {
                self.edge(mounted, to, Vec::new());
            }
            // Eligibility controls whether the browser effect happens, even
            // when the caller discards the adapter's response.
            if self.focusing
                && self.host(self.interner.resolve(cap_sym)) == Some(HostAdapter::Focus)
            {
                let to = self.place(InternedPlace::Focus);
                self.edge(mounted, to, vec![Step::Flatten, Step::Control]);
            }
            if self.scrolled {
                let to = self.place(InternedPlace::Scroll);
                self.edge(mounted, to, vec![Step::Flatten, Step::Control]);
            }
        }
    }

    /// A host adapter asks whether a modal dialog covers the view or element
    /// it acts on before it acts: an editor command is refused, a shortcut
    /// is not reported, focus is not moved. So what shows the page's dialogs
    /// decides how a call to any host adapter ends, whichever adapter it is.
    fn modal(&mut self) {
        if !self.layered {
            return;
        }
        let requests = self.requests();
        if self.charge(requests.len()) {
            return;
        }
        let layers = self.place(InternedPlace::Layers);
        for (actor_sym, cap_sym, _) in requests {
            if self.spent() {
                return;
            }
            if self.host(self.interner.resolve(cap_sym)).is_none() {
                continue;
            }
            let Some(kind) = self.kind(self.interner.resolve(cap_sym)) else {
                continue;
            };
            for port in LifecyclePort::ALL {
                if matches!(port_role(kind, *port), PortRole::Source { .. }) {
                    let to = self.place(InternedPlace::Port {
                        actor: actor_sym,
                        capability: cap_sym,
                        port: *port,
                    });
                    self.edge(layers, to, Vec::new());
                }
            }
        }
    }

    /// Navigation guards. Before the page opens an external address, writes
    /// a history entry, follows a native link or accepts a history arrival,
    /// the runtime asks every active guard of the page in turn, whichever
    /// actor shows it, and goes on only if each allows it. A guard that is
    /// not given `dirty` allows without reporting; one that is reports and
    /// waits for an answer. So what any guard is given decides whether each
    /// of those effects happens and how each navigation call completes, and
    /// each navigation asked for, with what the guards before were given,
    /// decides whether a guard reports.
    fn guards(&mut self) {
        let requests = self.requests();
        if self.charge(requests.len()) {
            return;
        }
        let guards: Vec<NodeId> = requests
            .iter()
            .filter(|(_, cap_sym, _)| {
                self.host(self.interner.resolve(*cap_sym)) == Some(HostAdapter::NavigationGuard)
            })
            .map(|(_, _, node)| *node)
            .collect();
        if guards.is_empty() {
            return;
        }
        let navigation = self.place(InternedPlace::Navigation);
        for guard in guards {
            self.edge(guard, navigation, vec![Step::Flatten, Step::Control]);
        }
        // A history arrival is asked about whether or not the program
        // publishes a route, so that effect exists wherever a guard does.
        // An external address is opened only by a link or a capability the
        // walk has already placed.
        let route = self.place(InternedPlace::Effect(HostEffect::RoutePublish));
        let open = self
            .places
            .get(&InternedPlace::Effect(HostEffect::ExternalOpen))
            .copied();
        for effect in [Some(route), open].into_iter().flatten() {
            self.edge(effect, navigation, vec![Step::Flatten, Step::Control]);
            self.edge(navigation, effect, Vec::new());
        }
        for (actor_sym, cap_sym, _) in requests {
            if self.spent() {
                return;
            }
            if !matches!(
                self.adapter(self.interner.resolve(cap_sym)),
                Some(AdapterEffect::Selectable(
                    HostEffect::ExternalOpen | HostEffect::RoutePublish
                ))
            ) {
                continue;
            }
            let Some(kind) = self.kind(self.interner.resolve(cap_sym)) else {
                continue;
            };
            // A refused navigation fails its call.
            for port in LifecyclePort::ALL {
                if matches!(port_role(kind, *port), PortRole::Source { .. }) {
                    let to = self.place(InternedPlace::Port {
                        actor: actor_sym,
                        capability: cap_sym,
                        port: *port,
                    });
                    self.edge(navigation, to, Vec::new());
                }
            }
        }
    }

    /// The browser storage a preference capability of `actor` reads or
    /// writes. The runtime storage key holds the namespace, session, version,
    /// scope and key of the binding, and the actor when the scope is not
    /// `application`. It also holds the output type, which is left out here:
    /// two bindings that differ only in it share a place, which
    /// over-approximates. `None` when the configuration cannot be read.
    fn preference(&self, capability: &str, actor: &str) -> Option<String> {
        let configuration = self
            .bindings
            .get(capability)?
            .configuration
            .as_ref()?
            .as_object()?;
        let scope = configuration
            .get("scope")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("actor");
        let mut identity: Vec<serde_json::Value> = ["namespace", "session", "version", "key"]
            .iter()
            .map(|member| {
                configuration
                    .get(*member)
                    .cloned()
                    .unwrap_or(serde_json::Value::Null)
            })
            .collect();
        identity.push(scope.into());
        if scope != "application" {
            identity.push(actor.into());
        }
        Some(serde_json::Value::Array(identity).to_string())
    }

    /// In-page relays through host adapters: what one capability hands the
    /// host comes back through another. Only ports some actor reads exist
    /// here; a relay into a port nothing reads would change no result.
    fn relays(&mut self) {
        if self.charge(self.place_keys.len()) {
            return;
        }
        let mut ports: Vec<(Sym, Sym, LifecyclePort, NodeId)> = self
            .place_keys
            .iter()
            .enumerate()
            .filter_map(|(node, place)| match *place {
                InternedPlace::Port {
                    actor,
                    capability,
                    port,
                } => Some((actor, capability, port, node)),
                _ => None,
            })
            .collect();
        ports.sort_by(|(a1, c1, p1, _), (a2, c2, p2, _)| {
            self.interner
                .resolve(*a1)
                .cmp(self.interner.resolve(*a2))
                .then_with(|| self.interner.resolve(*c1).cmp(self.interner.resolve(*c2)))
                .then_with(|| p1.cmp(p2))
        });
        let requests = self.requests();
        if self.charge(self.place_keys.len()) {
            return;
        }
        // A binding whose configuration cannot be read may name any storage,
        // so one such binding puts every preference in a single place.
        let unreadable = requests
            .iter()
            .filter(|(_, cap_sym, _)| {
                self.host(self.interner.resolve(*cap_sym)) == Some(HostAdapter::PreferenceWrite)
            })
            .map(|(actor, cap, _)| (*actor, *cap))
            .chain(
                ports
                    .iter()
                    .filter(|(_, cap_sym, ..)| {
                        self.host(self.interner.resolve(*cap_sym))
                            == Some(HostAdapter::PreferenceRead)
                    })
                    .map(|(actor, cap, ..)| (*actor, *cap)),
            )
            .any(|(actor, cap)| {
                self.preference(self.interner.resolve(cap), self.interner.resolve(actor))
                    .is_none()
            });
        let stored = |lower: &mut Self, capability: Sym, actor: Sym| {
            let identity = match lower.preference(
                lower.interner.resolve(capability),
                lower.interner.resolve(actor),
            ) {
                Some(identity) if !unreadable => lower.sym(&identity),
                _ => lower.sym("*"),
            };
            lower.place(InternedPlace::Preference(identity))
        };
        for (writer, capability, node) in requests {
            if self.spent() {
                return;
            }
            match self.host(self.interner.resolve(capability)) {
                // A stored preference is what a later read returns, as
                // `{value: option<T>}`.
                Some(HostAdapter::PreferenceWrite) => {
                    let to = stored(self, capability, writer);
                    self.edge(
                        node,
                        to,
                        vec![Step::Wrap(variant("some")), Step::Wrap(field("value"))],
                    );
                    // Whether anything is stored is decided by the write as
                    // a whole.
                    self.edge(node, to, vec![Step::Whole]);
                    // And by every part of it: a value whose serialized
                    // form is over the binding's size bound is rejected
                    // before storage changes, so each field decides whether
                    // a later read returns this write or the one before it.
                    self.edge(node, to, vec![Step::Flatten, Step::Control]);
                }
                // A command is in the editors its capability is aimed at.
                Some(HostAdapter::EditorCommand) => {
                    for editor in self.aims(writer, capability) {
                        let held = self.held(writer, editor);
                        self.edge(node, held, vec![Step::Flatten]);
                    }
                }
                // What editor views are given is in the actor's one editor
                // place. Where the views are told apart each was handed its
                // own value by the view walk, and only a request that did
                // not come from a view is placed here.
                Some(HostAdapter::DocumentEditor)
                    if !self.apart.contains(&writer)
                        || self.loose.contains(&(writer, capability)) =>
                {
                    let held = self.held(writer, Editor::Any);
                    self.edge(node, held, vec![Step::Flatten]);
                }
                _ => (),
            }
        }
        // Every editor place of each actor that some edge writes: those are
        // created by the view walk and by the loop above.
        if self.charge(self.place_keys.len()) {
            return;
        }
        let mut editors: HashMap<Sym, Vec<(String, NodeId)>> = HashMap::new();
        for (node, place) in self.place_keys.iter().enumerate() {
            if let InternedPlace::Member {
                actor,
                owner,
                member: "held",
            } = *place
            {
                editors
                    .entry(actor)
                    .or_default()
                    .push((owner.to_string_with(&self.interner), node));
            }
        }
        for list in editors.values_mut() {
            list.sort_by(|(a, _), (b, _)| a.cmp(b));
        }
        // A published route is the page location, which every history watch
        // reports, whichever actor or link published it.
        let published = self
            .places
            .get(&InternedPlace::Effect(HostEffect::RoutePublish))
            .copied();
        let attachments = self.places.get(&InternedPlace::Attachments).copied();
        for (actor, capability, port, to) in ports {
            if self.spent() {
                return;
            }
            match (self.host(self.interner.resolve(capability)), port) {
                (Some(HostAdapter::PreferenceRead), LifecyclePort::Result) => {
                    let from = stored(self, capability, actor);
                    self.edge(from, to, Vec::new());
                }
                // A read fails when what is stored is over the reading
                // binding's own size bound.
                (Some(HostAdapter::PreferenceRead), LifecyclePort::Error) => {
                    let from = stored(self, capability, actor);
                    self.edge(from, to, vec![Step::Flatten, Step::Control]);
                }
                (Some(HostAdapter::HistoryWatch), LifecyclePort::Item) => {
                    if let Some(published) = published {
                        self.edge(published, to, Vec::new());
                    }
                }
                // The state of an editor, and whether a command changed it.
                (
                    Some(HostAdapter::EditorCommand | HostAdapter::EditorState),
                    LifecyclePort::Result,
                ) => {
                    let mut aims = self.aims(actor, capability);
                    let from: Vec<NodeId> = if aims.contains(&Editor::Any) {
                        let any = self.held(actor, Editor::Any);
                        let mut all: Vec<NodeId> = editors
                            .get(&actor)
                            .map(|list| list.iter().map(|(_, node)| *node).collect())
                            .unwrap_or_default();
                        if !all.contains(&any) {
                            all.push(any);
                        }
                        all
                    } else {
                        aims.insert(Editor::Any);
                        aims.into_iter()
                            .map(|editor| self.held(actor, editor))
                            .collect()
                    };
                    if self.charge(from.len()) {
                        return;
                    }
                    for held in from {
                        self.edge(held, to, Vec::new());
                    }
                    // A reply carries the number the page gave the editor
                    // when it was mounted (`Place::Attachments`).
                    if let Some(attachments) = attachments {
                        self.edge(attachments, to, Vec::new());
                    }
                }
                _ => (),
            }
        }
    }
}

/// The flow graph of the checked program `inputs` describe. Reads `inputs.contract`
/// only to derive required `allow_only` list-structure projection paths.
pub fn lower(inputs: &super::analysis::Inputs<'_>, max_edges: usize) -> Lowered {
    let program = inputs.ir;
    let touch_policy = crate::web::styles::graphics::touch(&inputs.source.styles);
    let mut touch_attributes = BTreeSet::new();
    let mut touch_siblings = false;
    for style in &inputs.source.styles {
        if style
            .properties
            .iter()
            .any(|(key, _)| key == "touch-action")
        {
            // Admission already checked this selector. Retain all selector
            // attributes, including ancestors, negation and sibling predicates.
            if let Ok(facts) = crate::web::styles::selectors::parse(&style.selector) {
                touch_attributes.extend(facts.attributes);
                touch_siblings |= facts.sibling;
            }
        }
    }
    let mut lower = Lower {
        touch_policy,
        touch_attributes,
        touch_siblings,
        policy: inputs.policy,
        bindings: inputs.bindings,
        sites: inputs.sites,
        reader: inputs.reader,
        asset_files: inputs.asset_files,
        max_edges,
        components: &program.components,
        functions: program
            .functions
            .iter()
            .map(|f| (f.name.as_str(), f))
            .collect(),
        fn_cache: BTreeMap::new(),
        interner: Interner::default(),
        places: HashMap::new(),
        place_keys: Vec::new(),
        scope_syms: HashMap::new(),
        out: Lowered {
            graph: Graph {
                nodes: 0,
                edges: Vec::new(),
            },
            places: BTreeMap::new(),
            spans: vec![Span::default()],
            ungranted: BTreeSet::new(),
            instantiated: BTreeSet::new(),
            unplaced_generic: false,
            overflow: false,
            list_projection_overflow: false,
            list_projections: BTreeMap::new(),
        },
        site: 0,
        temps: 0,
        work: 0,
        max_work: max_edges.saturating_mul(crate::limits::flow_lowering_work_per_edge()),
        guarded: HashSet::new(),
        emitted: Vec::new(),
        apart: HashSet::new(),
        aimed: HashMap::new(),
        loose: HashSet::new(),
        roles: HashSet::new(),
        layered: false,
        anchors: HashMap::new(),
        dynamic_anchors: HashSet::new(),
        anchor_depth: 0,
        stopped: Val::new(),
        shortcut: false,
        labelled: HashSet::new(),
        labelling: 0,
        label_for: HashSet::new(),
        focusing: false,
        capturing: false,
        scrolled: false,
        selecting: false,
        reads: 0,
        native: inputs.source.native_profile,
        schemas: inputs.schemas,
        unions: &inputs.source.unions,
        contract: inputs.contract,
        allow_projection_index: None,
        required_list_cache: HashMap::new(),
    };
    // Before any view is walked: a dialog, a shortcut view, focus the page
    // moves or a captured pointer in one actor decides the events of every
    // other.
    for actor in &program.actors {
        for view in actor.all_views() {
            lower.layers(&actor.name, view);
        }
        if actor
            .uses
            .iter()
            .any(|capability| lower.host(capability) == Some(HostAdapter::Focus))
        {
            lower.focusing = true;
        }
    }
    if lower.selecting {
        lower.focusing = true;
    }
    for actor in &program.actors {
        lower.fn_cache.clear();
        if lower.out.overflow {
            break;
        }
        let actor_sym = lower.sym(&actor.name);
        if actor.all_views().any(|view| lower.tells_apart(view)) {
            lower.apart.insert(actor_sym);
        }
        let env = Env::default();
        for (index, derived) in actor.derived.iter().enumerate() {
            lower.at(derived.span);
            let value = lower.eval(actor, &env, &derived.value);
            let node = lower.place(InternedPlace::Derived {
                actor: actor_sym,
                index,
            });
            lower.write(&value, node, &[]);
        }
        lower.resources(actor);
        lower.actions(actor);
        let layout = if lower.touch_policy
            || program.base_schema_version >= crate::ir::INTERACTION_SCHEMA_VERSION
        {
            vec![(
                lower.place(InternedPlace::Layout),
                vec![Step::Flatten, Step::Control],
            )]
        } else {
            Val::new()
        };
        for view in actor.all_views() {
            lower.view(actor, &env, &layout, view);
        }
        // After the view, which says what each interaction's roles hold.
        for interaction in &actor.interactions {
            lower.interaction(actor, interaction);
        }
    }
    lower.finish(program);
    let interner = &lower.interner;
    lower.out.places = lower
        .place_keys
        .into_iter()
        .enumerate()
        .map(|(node, place)| (place.materialize(interner), node))
        .collect();
    lower.out
}

#[cfg(test)]
mod fold_tests {
    use super::*;
    use crate::flow_contract::kernel;

    #[test]
    fn fold_feedback_carries_a_later_iterations_control() {
        let source = crate::parser::parse(r#"app "Feedback" {layout workspace;
          actor main {state secret:text="";
            derive result:text=fold([1,2],"",(a,x)=>if x==1 then secret else if a=="s" then "yes" else "no");
            view{<p>{result}</p>}
          }}"#).unwrap();
        let policy: Policy = serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap();
        let checked = crate::check::check(&source, &policy).unwrap();
        let contract = super::super::Contract::from_boundary(None).unwrap();
        let graph = lower(
            &super::super::analysis::Inputs {
                contract: &contract,
                source: &checked.program,
                ir: &checked.ir,
                policy: &policy,
                bindings: &BTreeMap::new(),
                schemas: &checked.schemas,
                sites: &Sites::default(),
                reader: &|_, _| DocumentUse::default(),
                asset_files: false,
                #[cfg(feature = "release-evidence")]
                capture: None,
            },
            MAX_GRAPH_EDGES,
        );
        let source_node = graph.places[&Place::State {
            actor: "main".into(),
            scope: None,
            name: "secret".into(),
        }];
        let sink = graph.places[&Place::Derived {
            actor: "main".into(),
            index: 0,
        }];
        let seeds = [kernel::Seed {
            node: source_node,
            path: vec![],
        }];
        let solution = kernel::solve(&graph.graph, &seeds, 10000).unwrap();
        assert!(solution.facts[sink].keys().any(|fact| fact.control));
        // Mutant: removing feedback leaves the first pass's value dependency,
        // but must lose the control dependency created by a later iteration.
        let mut once = graph.graph.clone();
        once.edges.retain(|edge| edge.from != edge.to);
        let solution = kernel::solve(&once, &seeds, 10000).unwrap();
        assert!(!solution.facts[sink].keys().any(|fact| fact.control));
    }
    #[test]
    fn document_outline_preserves_document_sources_without_branch_control() {
        use crate::flow_contract::{
            Contract,
            analysis::Inputs,
            kernel,
            lower::{self, DocumentUse, Place},
            sites::Sites,
        };
        use std::collections::BTreeMap;
        for (expression, dependent) in [
            ("length(document_outline::<Heading>(value))", true),
            ("0", false),
        ] {
            let source=crate::parser::parse(&format!(r#"app "Outline flow"{{layout workspace;
          record Heading{{node:text;level:number;text:text;}}
          actor main{{state count:number=0;action inspect(value:document){{set count={expression};}}view{{<p>{{count}}</p>}}}}
        }}"#)).unwrap();
            let policy:Policy=serde_json::from_value(serde_json::json!({"schema_version":3,"records":{"Heading":{"node":"text","level":"number","text":"text"}},"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap();
            let checked =
                crate::check::check_profile(&source, &policy, crate::web::profile::Profile::Uix1)
                    .unwrap();
            let contract = Contract::from_boundary(None).unwrap();
            let graph = lower::lower(
                &Inputs {
                    contract: &contract,
                    source: &checked.program,
                    ir: &checked.ir,
                    policy: &policy,
                    bindings: &BTreeMap::new(),
                    schemas: &checked.schemas,
                    sites: &Sites::default(),
                    reader: &|_, _| DocumentUse::default(),
                    asset_files: false,
                    #[cfg(feature = "release-evidence")]
                    capture: None,
                },
                lower::MAX_GRAPH_EDGES,
            );
            let origin = graph.places[&Place::Parameter {
                actor: "main".into(),
                action: "inspect".into(),
                name: "value".into(),
            }];
            let sink = graph.places[&Place::State {
                actor: "main".into(),
                scope: None,
                name: "count".into(),
            }];
            let solution = kernel::solve(
                &graph.graph,
                &[kernel::Seed {
                    node: origin,
                    path: vec![],
                }],
                10000,
            )
            .unwrap();
            assert_eq!(
                solution.facts[sink].keys().any(|fact| !fact.control),
                dependent
            );
            // Unlike a resource-ready or outcome branch, this parameter seed has
            // no scheduling/tag control path that could mask a missing call edge.
            if !dependent {
                assert!(solution.facts[sink].is_empty());
            }
        }
    }
}
