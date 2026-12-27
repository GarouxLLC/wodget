//! `FL-03`: Source and sink endpoint lowering completeness and bounded
//! type-path traversal.
//!
//! Mirrors `src/flow_contract/vocabulary.rs` (`OperationKind`, `LifecyclePort`,
//! `PortRole`, `port_role`) 1:1, provides the bounded acyclic type-path walker
//! `walk_type_path`, and proves completeness of `resolve_source_endpoint` and
//! `resolve_sink_endpoint` across all actors in `PlaceTable`.
use crate::model::*;
use vstd::prelude::*;

verus! {

/// Variant identifier for the `Some` payload of `CoreType::Option`.
pub const OPTION_SOME_VARIANT: usize = 1;

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub enum OperationKind {
    Query,
    Mutation,
    Stream,
    View,
    StoreWrite,
}

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub enum LifecyclePort {
    Request,
    Result,
    Item,
    Error,
    Terminal,
    Cleanup,
}

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub enum PortRole {
    Source { fields: bool },
    Sink,
    NotSelectable,
    Absent,
}

pub open spec fn port_role_spec(kind: OperationKind, port: LifecyclePort) -> PortRole {
    match (kind, port) {
        (_, LifecyclePort::Request) => PortRole::Sink,
        (OperationKind::Query, LifecyclePort::Result) => PortRole::Source { fields: true },
        (OperationKind::Mutation, LifecyclePort::Result) => PortRole::Source { fields: true },
        (OperationKind::Stream, LifecyclePort::Item) => PortRole::Source { fields: true },
        (OperationKind::Query, LifecyclePort::Error) => PortRole::Source { fields: false },
        (OperationKind::Mutation, LifecyclePort::Error) => PortRole::Source { fields: false },
        (OperationKind::Stream, LifecyclePort::Error) => PortRole::Source { fields: false },
        (OperationKind::Stream, LifecyclePort::Terminal) => PortRole::Source { fields: false },
        (OperationKind::Query, LifecyclePort::Cleanup) => PortRole::NotSelectable,
        (OperationKind::Mutation, LifecyclePort::Cleanup) => PortRole::NotSelectable,
        (OperationKind::Stream, LifecyclePort::Cleanup) => PortRole::NotSelectable,
        _ => PortRole::Absent,
    }
}

pub fn port_role(kind: OperationKind, port: LifecyclePort) -> (role: PortRole)
    ensures
        role == port_role_spec(kind, port),
{
    match (kind, port) {
        (_, LifecyclePort::Request) => PortRole::Sink,
        (OperationKind::Query, LifecyclePort::Result)
        | (OperationKind::Mutation, LifecyclePort::Result)
        | (OperationKind::Stream, LifecyclePort::Item) => PortRole::Source { fields: true },
        (OperationKind::Query, LifecyclePort::Error)
        | (OperationKind::Mutation, LifecyclePort::Error)
        | (OperationKind::Stream, LifecyclePort::Error)
        | (OperationKind::Stream, LifecyclePort::Terminal) => PortRole::Source { fields: false },
        (OperationKind::Query, LifecyclePort::Cleanup)
        | (OperationKind::Mutation, LifecyclePort::Cleanup)
        | (OperationKind::Stream, LifecyclePort::Cleanup) => PortRole::NotSelectable,
        _ => PortRole::Absent,
    }
}

pub fn lifecycle_port_equal(a: LifecyclePort, b: LifecyclePort) -> (equal: bool)
    ensures
        equal == (a == b),
{
    matches!(
        (a, b),
        (LifecyclePort::Request, LifecyclePort::Request)
            | (LifecyclePort::Result, LifecyclePort::Result)
            | (LifecyclePort::Item, LifecyclePort::Item)
            | (LifecyclePort::Error, LifecyclePort::Error)
            | (LifecyclePort::Terminal, LifecyclePort::Terminal)
            | (LifecyclePort::Cleanup, LifecyclePort::Cleanup)
    )
}

pub open spec fn is_source_role(role: PortRole) -> bool {
    match role {
        PortRole::Source { .. } => true,
        _ => false,
    }
}

pub open spec fn is_sink_role(role: PortRole) -> bool {
    match role {
        PortRole::Sink => true,
        _ => false,
    }
}

/// FL-03 theorem: `port_role` cleanly partitions `Source` and `Sink` roles and
/// enforces the exact `fields` rule matching `src/flow_contract/vocabulary.rs`.
pub proof fn port_role_partitions_source_and_sink(kind: OperationKind, port: LifecyclePort)
    ensures
        !(is_source_role(port_role_spec(kind, port)) && is_sink_role(port_role_spec(kind, port))),
        is_sink_role(port_role_spec(kind, port)) <==> (port == LifecyclePort::Request),
        is_source_role(port_role_spec(kind, port)) ==> (port != LifecyclePort::Request),
        (port_role_spec(kind, port) == PortRole::Source { fields: true }) <==> (
            (kind == OperationKind::Query && port == LifecyclePort::Result)
                || (kind == OperationKind::Mutation && port == LifecyclePort::Result)
                || (kind == OperationKind::Stream && port == LifecyclePort::Item)
        ),
        (port_role_spec(kind, port) == PortRole::Source { fields: false }) <==> (
            ((kind == OperationKind::Query || kind == OperationKind::Mutation
                || kind == OperationKind::Stream) && port == LifecyclePort::Error)
                || (kind == OperationKind::Stream && port == LifecyclePort::Terminal)
        ),
{
}

// --- Bounded type-path walker ---

#[derive(Debug, PartialEq, Eq)]
pub enum CoreType {
    Prim,
    Record(Vec<(usize, usize)>),
    List(usize),
    Option(usize),
    Union(Vec<(usize, usize)>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct TypeTable {
    pub types: Vec<CoreType>,
    pub max_depth: usize,
}

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub enum WalkError {
    OutOfBoundsType,
    DepthExceeded,
    CycleDetected,
    UnknownField,
    NotAList,
    UnknownVariant,
    PathNotTraversable,
}

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub enum WalkResult {
    Ok(usize),
    Err(WalkError),
}

pub open spec fn type_step_spec(
    types: &TypeTable,
    cur_ty: int,
    seg: Segment,
    next_ty: int,
) -> bool {
    0 <= cur_ty < types.types@.len() && 0 <= next_ty < types.types@.len() && match (
        types.types@[cur_ty],
        seg,
    ) {
        (CoreType::Record(fields), Segment::Field(fid)) => exists|k: int|
            0 <= k < fields@.len()
                && (#[trigger] fields@[k]).0 == fid
                && fields@[k].1 as int == next_ty,
        (CoreType::List(elem), Segment::Each) => elem as int == next_ty,
        (CoreType::Option(inner), Segment::Variant(vid)) => vid == OPTION_SOME_VARIANT
            && inner as int == next_ty,
        (CoreType::Union(variants), Segment::Variant(vid)) => exists|k: int|
            0 <= k < variants@.len()
                && (#[trigger] variants@[k]).0 == vid
                && variants@[k].1 as int == next_ty,
        _ => false,
    }
}

pub open spec fn valid_type_path_spec(
    types: &TypeTable,
    root_ty: int,
    path: Seq<Segment>,
    end_ty: int,
) -> bool {
    path.len() <= types.max_depth && exists|tys: Seq<int>|
        tys.len() == path.len() + 1
            && #[trigger] tys[0] == root_ty
            && tys.last() == end_ty
            && (forall|i: int| 0 <= i < tys.len() ==> 0 <= #[trigger] tys[i] < types.types@.len())
            && (forall|i: int, j: int|
                0 <= i < j < tys.len() ==> #[trigger] tys[i] != #[trigger] tys[j])
            && (forall|i: int|
                0 <= i < path.len() ==> type_step_spec(types, tys[i], #[trigger] path[i], tys[i + 1]))
}

fn lookup_pair(entries: &Vec<(usize, usize)>, key: usize) -> (found: Option<usize>)
    ensures
        match found {
            Some(val) => exists|k: int|
                0 <= k < entries@.len()
                    && (#[trigger] entries@[k]).0 == key
                    && entries@[k].1 == val,
            None => forall|k: int| 0 <= k < entries@.len() ==> (#[trigger] entries@[k]).0 != key,
        },
{
    let mut i = 0;
    while i < entries.len()
        invariant
            i <= entries.len(),
            forall|k: int| 0 <= k < i ==> (#[trigger] entries@[k]).0 != key,
        decreases entries.len() - i,
    {
        if entries[i].0 == key {
            return Some(entries[i].1);
        }
        i += 1;
    }
    None
}

fn make_false_vec(len: usize) -> (out: Vec<bool>)
    ensures
        out@.len() == len,
        forall|i: int| 0 <= i < len ==> !#[trigger] out@[i],
{
    let mut out: Vec<bool> = Vec::new();
    let mut i = 0;
    while i < len
        invariant
            i <= len,
            out@.len() == i,
            forall|j: int| 0 <= j < i ==> !#[trigger] out@[j],
        decreases len - i,
    {
        out.push(false);
        i += 1;
    }
    out
}

pub fn walk_type_path(types: &TypeTable, root_ty: usize, path: &Vec<Segment>) -> (res: WalkResult)
    ensures
        match res {
            WalkResult::Ok(end_ty) => valid_type_path_spec(
                types,
                root_ty as int,
                path@,
                end_ty as int,
            ),
            WalkResult::Err(_) => true,
        },
{
    if root_ty >= types.types.len() {
        return WalkResult::Err(WalkError::OutOfBoundsType);
    }
    if path.len() > types.max_depth {
        return WalkResult::Err(WalkError::DepthExceeded);
    }
    let mut visited = make_false_vec(types.types.len());
    visited.set(root_ty, true);
    let mut cur = root_ty;
    let ghost mut tys: Seq<int> = seq![root_ty as int];
    let mut i = 0;
    while i < path.len()
        invariant
            i <= path.len(),
            path.len() <= types.max_depth,
            visited.len() == types.types.len(),
            cur < types.types.len(),
            tys.len() == i + 1,
            tys[0] == root_ty as int,
            tys.last() == cur as int,
            forall|k: int| 0 <= k < tys.len() ==> 0 <= #[trigger] tys[k] < types.types@.len(),
            forall|k: int| 0 <= k < tys.len() ==> #[trigger] visited@[tys[k]],
            forall|k: int, l: int| 0 <= k < l < tys.len() ==> #[trigger] tys[k] != #[trigger] tys[l],
            forall|k: int|
                0 <= k < i ==> type_step_spec(types, tys[k], #[trigger] path@[k], tys[k + 1]),
        decreases path.len() - i,
    {
        let seg = path[i];
        let next_ty = match (&types.types[cur], seg) {
            (CoreType::Record(fields), Segment::Field(fid)) => match lookup_pair(fields, fid) {
                Some(t) => t,
                None => return WalkResult::Err(WalkError::UnknownField),
            },
            (CoreType::List(elem), Segment::Each) => *elem,
            (CoreType::Option(inner), Segment::Variant(vid)) => {
                if vid == OPTION_SOME_VARIANT {
                    *inner
                } else {
                    return WalkResult::Err(WalkError::UnknownVariant);
                }
            }
            (CoreType::Union(variants), Segment::Variant(vid)) => {
                match lookup_pair(variants, vid) {
                    Some(t) => t,
                    None => return WalkResult::Err(WalkError::UnknownVariant),
                }
            }
            (_, Segment::Each) => return WalkResult::Err(WalkError::NotAList),
            _ => return WalkResult::Err(WalkError::PathNotTraversable),
        };
        if next_ty >= types.types.len() {
            return WalkResult::Err(WalkError::OutOfBoundsType);
        }
        if visited[next_ty] {
            return WalkResult::Err(WalkError::CycleDetected);
        }
        let ghost prev_visited = visited@;
        visited.set(next_ty, true);
        let ghost prev_tys = tys;
        proof {
            assert(type_step_spec(types, cur as int, seg, next_ty as int));
            tys = tys.push(next_ty as int);
            assert(tys[0] == prev_tys[0]);
            assert(tys.last() == next_ty as int);
            assert forall|k: int| 0 <= k < tys.len() implies #[trigger] visited@[tys[k]] by {
                if k < prev_tys.len() {
                    assert(tys[k] == prev_tys[k]);
                    assert(prev_visited[prev_tys[k]]);
                } else {
                    assert(tys[k] == next_ty as int);
                }
            }
            assert forall|k: int, l: int| 0 <= k < l < tys.len() implies #[trigger] tys[k]
                != #[trigger] tys[l] by {
                if l < prev_tys.len() {
                    assert(tys[k] == prev_tys[k] && tys[l] == prev_tys[l]);
                } else {
                    assert(l == prev_tys.len());
                    assert(tys[k] == prev_tys[k]);
                    assert(prev_visited[prev_tys[k]]);
                    assert(!prev_visited[next_ty as int]);
                }
            }
            assert forall|k: int| 0 <= k < i + 1 implies type_step_spec(
                types,
                tys[k],
                #[trigger] path@[k],
                tys[k + 1],
            ) by {
                if k < i {
                    assert(tys[k] == prev_tys[k] && tys[k + 1] == prev_tys[k + 1]);
                } else {
                    assert(k == i);
                    assert(tys[k] == cur as int && tys[k + 1] == next_ty as int);
                }
            }
        }
        cur = next_ty;
        i += 1;
    }
    proof {
        assert(tys[0] == root_ty as int);
        assert(tys.last() == cur as int);
    }
    WalkResult::Ok(cur)
}

/// FL-03 theorem: any path accepted by `walk_type_path` corresponds to a valid
/// bounded acyclic sequence of schema transitions in `TypeTable`.
pub proof fn walk_type_path_sound(
    types: &TypeTable,
    root_ty: usize,
    path: Seq<Segment>,
    end_ty: usize,
)
    requires
        valid_type_path_spec(types, root_ty as int, path, end_ty as int),
    ensures
        path.len() <= types.max_depth,
        0 <= root_ty < types.types@.len(),
        0 <= end_ty < types.types@.len(),
{
    let tys = choose|tys: Seq<int>|
        tys.len() == path.len() + 1
            && #[trigger] tys[0] == root_ty as int
            && tys.last() == end_ty as int
            && (forall|i: int| 0 <= i < tys.len() ==> 0 <= #[trigger] tys[i] < types.types@.len())
            && (forall|i: int, j: int|
                0 <= i < j < tys.len() ==> #[trigger] tys[i] != #[trigger] tys[j])
            && (forall|i: int|
                0 <= i < path.len() ==> type_step_spec(types, tys[i], #[trigger] path[i], tys[i + 1]));
    assert(0 <= tys[0] < types.types@.len());
    assert(0 <= tys[tys.len() - 1] < types.types@.len());
}

// --- PlaceTable & Endpoint Resolution ---

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub struct SiteEntry {
    pub site_id: usize,
    pub node: usize,
}

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub struct PortEntry {
    pub actor_id: usize,
    pub cap_id: usize,
    pub kind: OperationKind,
    pub port: LifecyclePort,
    pub node: usize,
    pub root_ty: usize,
}

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub struct RequestEntry {
    pub actor_id: usize,
    pub cap_id: usize,
    pub kind: OperationKind,
    pub node: usize,
    pub root_ty: usize,
}

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub struct EffectEntry {
    pub effect_id: usize,
    pub node: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PlaceTable {
    pub sites: Vec<SiteEntry>,
    pub ports: Vec<PortEntry>,
    pub requests: Vec<RequestEntry>,
    pub effects: Vec<EffectEntry>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SourceEndpoint {
    UserInput {
        site_id: usize,
    },
    CapabilityResult {
        cap_id: usize,
        port: LifecyclePort,
        path: Vec<Segment>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum SinkEndpoint {
    CapabilityArgument {
        cap_id: usize,
        path: Vec<Segment>,
    },
    HostEffect {
        effect_id: usize,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct SinkProbe {
    pub node: usize,
    pub path: Vec<Segment>,
}

pub type SinkProbeView = (int, Seq<Segment>);

impl View for SinkProbe {
    type V = SinkProbeView;

    open spec fn view(&self) -> SinkProbeView {
        (self.node as int, self.path@)
    }
}

pub open spec fn probes_view(probes: Vec<SinkProbe>) -> Seq<SinkProbeView> {
    probes@.map(|i: int, p: SinkProbe| p@)
}

#[derive(Debug, PartialEq, Eq)]
pub enum SourceResolution {
    Resolved(Vec<Seed>),
    Unseen,
    Rejected,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SinkResolution {
    Resolved(Vec<SinkProbe>),
    Unseen,
    Rejected,
}

pub open spec fn seed_matches_site(places: &PlaceTable, site_id: usize, seed: SeedView) -> bool {
    exists|i: int|
        0 <= i < places.sites@.len()
            && (#[trigger] places.sites@[i]).site_id == site_id
            && seed == (places.sites@[i].node as int, Seq::<Segment>::empty())
}

pub open spec fn seed_matches_port(
    places: &PlaceTable,
    cap_id: usize,
    port: LifecyclePort,
    path: Seq<Segment>,
    seed: SeedView,
) -> bool {
    exists|i: int|
        0 <= i < places.ports@.len()
            && (#[trigger] places.ports@[i]).cap_id == cap_id
            && places.ports@[i].port == port
            && seed == (places.ports@[i].node as int, path)
}

pub open spec fn probe_matches_request(
    places: &PlaceTable,
    cap_id: usize,
    path: Seq<Segment>,
    probe: SinkProbeView,
) -> bool {
    exists|i: int|
        0 <= i < places.requests@.len()
            && (#[trigger] places.requests@[i]).cap_id == cap_id
            && probe == (places.requests@[i].node as int, path)
}

pub open spec fn probe_matches_effect(
    places: &PlaceTable,
    effect_id: usize,
    probe: SinkProbeView,
) -> bool {
    exists|i: int|
        0 <= i < places.effects@.len()
            && (#[trigger] places.effects@[i]).effect_id == effect_id
            && probe == (places.effects@[i].node as int, Seq::<Segment>::empty())
}

pub open spec fn source_seeds_complete(
    places: &PlaceTable,
    types: &TypeTable,
    endpoint: &SourceEndpoint,
    seeds: Seq<SeedView>,
) -> bool {
    match endpoint {
        SourceEndpoint::UserInput { site_id } => {
            (forall|i: int|
                0 <= i < places.sites@.len() && (#[trigger] places.sites@[i]).site_id == *site_id
                    ==> exists|j: int|
                        0 <= j < seeds.len()
                            && #[trigger] seeds[j] == (
                                places.sites@[i].node as int,
                                Seq::<Segment>::empty(),
                            ))
                && (forall|j: int|
                    0 <= j < seeds.len() ==> seed_matches_site(places, *site_id, #[trigger] seeds[j]))
        }
        SourceEndpoint::CapabilityResult { cap_id, port, path } => {
            (forall|i: int|
                0 <= i < places.ports@.len()
                    && (#[trigger] places.ports@[i]).cap_id == *cap_id
                    && places.ports@[i].port == *port ==> {
                    let entry = places.ports@[i];
                    is_source_role(port_role_spec(entry.kind, entry.port))
                        && (path@.len() == 0 || (
                            port_role_spec(entry.kind, entry.port) == PortRole::Source { fields: true }
                                && exists|end_ty: int| valid_type_path_spec(types, entry.root_ty as int, path@, end_ty)
                        ))
                        && exists|j: int|
                            0 <= j < seeds.len() && #[trigger] seeds[j] == (entry.node as int, path@)
                })
                && (forall|j: int|
                    0 <= j < seeds.len() ==> seed_matches_port(
                        places,
                        *cap_id,
                        *port,
                        path@,
                        #[trigger] seeds[j],
                    ))
        }
    }
}

pub open spec fn source_unseen_spec(places: &PlaceTable, endpoint: &SourceEndpoint) -> bool {
    match endpoint {
        SourceEndpoint::UserInput { site_id } => forall|i: int|
            0 <= i < places.sites@.len() ==> (#[trigger] places.sites@[i]).site_id != *site_id,
        SourceEndpoint::CapabilityResult { cap_id, port, .. } => forall|i: int|
            0 <= i < places.ports@.len() ==> !((#[trigger] places.ports@[i]).cap_id == *cap_id
                && places.ports@[i].port == *port),
    }
}

pub open spec fn sink_probes_complete(
    places: &PlaceTable,
    types: &TypeTable,
    endpoint: &SinkEndpoint,
    probes: Seq<SinkProbeView>,
) -> bool {
    match endpoint {
        SinkEndpoint::CapabilityArgument { cap_id, path } => {
            (forall|i: int|
                0 <= i < places.requests@.len()
                    && (#[trigger] places.requests@[i]).cap_id == *cap_id ==> {
                    let entry = places.requests@[i];
                    is_sink_role(port_role_spec(entry.kind, LifecyclePort::Request))
                        && (path@.len() == 0 || exists|end_ty: int| valid_type_path_spec(
                            types,
                            entry.root_ty as int,
                            path@,
                            end_ty,
                        ))
                        && exists|j: int|
                            0 <= j < probes.len()
                                && #[trigger] probes[j] == (entry.node as int, path@)
                })
                && (forall|j: int|
                    0 <= j < probes.len() ==> probe_matches_request(
                        places,
                        *cap_id,
                        path@,
                        #[trigger] probes[j],
                    ))
        }
        SinkEndpoint::HostEffect { effect_id } => {
            (forall|i: int|
                0 <= i < places.effects@.len()
                    && (#[trigger] places.effects@[i]).effect_id == *effect_id ==> exists|j: int|
                    0 <= j < probes.len()
                        && #[trigger] probes[j] == (
                            places.effects@[i].node as int,
                            Seq::<Segment>::empty(),
                        ))
                && (forall|j: int|
                    0 <= j < probes.len() ==> probe_matches_effect(
                        places,
                        *effect_id,
                        #[trigger] probes[j],
                    ))
        }
    }
}

pub open spec fn sink_unseen_spec(places: &PlaceTable, endpoint: &SinkEndpoint) -> bool {
    match endpoint {
        SinkEndpoint::CapabilityArgument { cap_id, .. } => forall|i: int|
            0 <= i < places.requests@.len() ==> (#[trigger] places.requests@[i]).cap_id != *cap_id,
        SinkEndpoint::HostEffect { effect_id } => forall|i: int|
            0 <= i < places.effects@.len() ==> (#[trigger] places.effects@[i]).effect_id
                != *effect_id,
    }
}

pub fn resolve_source_endpoint(
    places: &PlaceTable,
    types: &TypeTable,
    endpoint: &SourceEndpoint,
) -> (res: SourceResolution)
    ensures
        match res {
            SourceResolution::Resolved(seeds) => seeds@.len() > 0 && source_seeds_complete(
                places,
                types,
                endpoint,
                seeds_view(seeds),
            ),
            SourceResolution::Unseen => source_unseen_spec(places, endpoint),
            SourceResolution::Rejected => true,
        },
{
    match endpoint {
        SourceEndpoint::UserInput { site_id } => {
            let mut seeds: Vec<Seed> = Vec::new();
            let ghost mut origin: Seq<int> = Seq::empty();
            let mut i = 0;
            while i < places.sites.len()
                invariant
                    i <= places.sites.len(),
                    origin.len() == seeds@.len(),
                    forall|k: int|
                        0 <= k < i && (#[trigger] places.sites@[k]).site_id == *site_id ==> exists|
                            j: int,
                        |
                            0 <= j < seeds@.len()
                                && (#[trigger] seeds@[j])@ == (
                                    places.sites@[k].node as int,
                                    Seq::<Segment>::empty(),
                                ),
                    forall|j: int|
                        0 <= j < seeds@.len() ==> 0 <= #[trigger] origin[j] < i
                            && places.sites@[origin[j]].site_id == *site_id
                            && seeds@[j]@ == (
                                places.sites@[origin[j]].node as int,
                                Seq::<Segment>::empty(),
                            ),
                decreases places.sites.len() - i,
            {
                let entry = places.sites[i];
                if entry.site_id == *site_id {
                    let ghost old_seeds = seeds@;
                    let ghost old_origin = origin;
                    seeds.push(Seed {
                        node: entry.node,
                        path: Vec::new(),
                    });
                    proof {
                        origin = origin.push(i as int);
                        assert forall|k: int|
                            0 <= k < i + 1 && (#[trigger] places.sites@[k]).site_id == *site_id
                            implies exists|j: int|
                                0 <= j < seeds@.len()
                                    && (#[trigger] seeds@[j])@ == (
                                        places.sites@[k].node as int,
                                        Seq::<Segment>::empty(),
                                    ) by {
                            if k < i {
                                let j = choose|j: int|
                                    0 <= j < old_seeds.len()
                                        && (#[trigger] old_seeds[j])@ == (
                                            places.sites@[k].node as int,
                                            Seq::<Segment>::empty(),
                                        );
                                assert(seeds@[j] == old_seeds[j]);
                            } else {
                                let j = old_seeds.len() as int;
                                assert(seeds@[j]@ == (entry.node as int, Seq::<Segment>::empty()));
                            }
                        }
                        assert forall|j: int| 0 <= j < seeds@.len() implies 0 <= #[trigger] origin[j]
                            < i + 1 && places.sites@[origin[j]].site_id == *site_id
                            && seeds@[j]@ == (
                                places.sites@[origin[j]].node as int,
                                Seq::<Segment>::empty(),
                            ) by {
                            if j < old_seeds.len() {
                                assert(seeds@[j] == old_seeds[j]);
                                assert(origin[j] == old_origin[j]);
                            } else {
                                assert(origin[j] == i as int);
                                assert(seeds@[j]@ == (entry.node as int, Seq::<Segment>::empty()));
                            }
                        }
                    }
                }
                i += 1;
            }
            if seeds.is_empty() {
                proof {
                    assert forall|k: int| 0 <= k < places.sites@.len() implies (
                        #[trigger] places.sites@[k]
                    ).site_id != *site_id by {
                        if places.sites@[k].site_id == *site_id {
                            assert(exists|j: int|
                                0 <= j < seeds@.len()
                                    && (#[trigger] seeds@[j])@ == (
                                        places.sites@[k].node as int,
                                        Seq::<Segment>::empty(),
                                    ));
                        }
                    }
                }
                SourceResolution::Unseen
            } else {
                proof {
                    assert forall|k: int|
                        0 <= k < places.sites@.len()
                            && (#[trigger] places.sites@[k]).site_id == *site_id implies exists|
                        j: int,
                    |
                        0 <= j < seeds_view(seeds).len()
                            && #[trigger] seeds_view(seeds)[j] == (
                                places.sites@[k].node as int,
                                Seq::<Segment>::empty(),
                            ) by {
                        let j = choose|j: int|
                            0 <= j < seeds@.len()
                                && (#[trigger] seeds@[j])@ == (
                                    places.sites@[k].node as int,
                                    Seq::<Segment>::empty(),
                                );
                        assert(seeds_view(seeds)[j] == seeds@[j]@);
                    }
                    assert forall|j: int| 0 <= j < seeds_view(seeds).len() implies seed_matches_site(
                        places,
                        *site_id,
                        #[trigger] seeds_view(seeds)[j],
                    ) by {
                        let k = origin[j];
                        assert(places.sites@[k].site_id == *site_id);
                        assert(seeds_view(seeds)[j] == seeds@[j]@);
                    }
                    assert(source_seeds_complete(places, types, endpoint, seeds_view(seeds)));
                }
                SourceResolution::Resolved(seeds)
            }
        }
        SourceEndpoint::CapabilityResult { cap_id, port, path } => {
            let mut seeds: Vec<Seed> = Vec::new();
            let ghost mut origin: Seq<int> = Seq::empty();
            let mut i = 0;
            while i < places.ports.len()
                invariant
                    i <= places.ports.len(),
                    origin.len() == seeds@.len(),
                    forall|k: int|
                        0 <= k < i
                            && (#[trigger] places.ports@[k]).cap_id == *cap_id
                            && places.ports@[k].port == *port ==> {
                            let entry = places.ports@[k];
                            is_source_role(port_role_spec(entry.kind, entry.port))
                                && (path@.len() == 0 || (
                                    port_role_spec(entry.kind, entry.port) == PortRole::Source { fields: true }
                                        && exists|end_ty: int| valid_type_path_spec(types, entry.root_ty as int, path@, end_ty)
                                ))
                                && exists|j: int|
                                    0 <= j < seeds@.len()
                                        && (#[trigger] seeds@[j])@ == (entry.node as int, path@)
                        },
                    forall|j: int|
                        0 <= j < seeds@.len() ==> 0 <= #[trigger] origin[j] < i
                            && places.ports@[origin[j]].cap_id == *cap_id
                            && places.ports@[origin[j]].port == *port
                            && seeds@[j]@ == (places.ports@[origin[j]].node as int, path@),
                decreases places.ports.len() - i,
            {
                let entry = places.ports[i];
                if entry.cap_id == *cap_id && lifecycle_port_equal(entry.port, *port) {
                    match port_role(entry.kind, entry.port) {
                        PortRole::Source { fields } => {
                            if !path.is_empty() {
                                if !fields {
                                    return SourceResolution::Rejected;
                                }
                                match walk_type_path(types, entry.root_ty, path) {
                                    WalkResult::Ok(_) => {}
                                    WalkResult::Err(_) => return SourceResolution::Rejected,
                                }
                            }
                            let ghost old_seeds = seeds@;
                            let ghost old_origin = origin;
                            seeds.push(Seed {
                                node: entry.node,
                                path: copy_path(path),
                            });
                            proof {
                                origin = origin.push(i as int);
                                assert forall|k: int|
                                    0 <= k < i + 1
                                        && (#[trigger] places.ports@[k]).cap_id == *cap_id
                                        && places.ports@[k].port == *port implies {
                                    let ent = places.ports@[k];
                                    is_source_role(port_role_spec(ent.kind, ent.port))
                                        && (path@.len() == 0 || (
                                            port_role_spec(ent.kind, ent.port) == PortRole::Source { fields: true }
                                                && exists|end_ty: int| valid_type_path_spec(types, ent.root_ty as int, path@, end_ty)
                                        ))
                                        && exists|j: int|
                                            0 <= j < seeds@.len()
                                                && (#[trigger] seeds@[j])@ == (ent.node as int, path@)
                                } by {
                                    if k < i {
                                        let ent = places.ports@[k];
                                        let j = choose|j: int|
                                            0 <= j < old_seeds.len()
                                                && (#[trigger] old_seeds[j])@ == (ent.node as int, path@);
                                        assert(seeds@[j] == old_seeds[j]);
                                    } else {
                                        let j = old_seeds.len() as int;
                                        assert(seeds@[j]@ == (entry.node as int, path@));
                                    }
                                }
                                assert forall|j: int| 0 <= j < seeds@.len() implies 0
                                    <= #[trigger] origin[j] < i + 1
                                    && places.ports@[origin[j]].cap_id == *cap_id
                                    && places.ports@[origin[j]].port == *port
                                    && seeds@[j]@ == (
                                        places.ports@[origin[j]].node as int,
                                        path@,
                                    ) by {
                                    if j < old_seeds.len() {
                                        assert(seeds@[j] == old_seeds[j]);
                                        assert(origin[j] == old_origin[j]);
                                    } else {
                                        assert(origin[j] == i as int);
                                        assert(seeds@[j]@ == (entry.node as int, path@));
                                    }
                                }
                            }
                        }
                        _ => return SourceResolution::Rejected,
                    }
                }
                i += 1;
            }
            if seeds.is_empty() {
                proof {
                    assert forall|k: int| 0 <= k < places.ports@.len() implies !(
                        (#[trigger] places.ports@[k]).cap_id == *cap_id
                            && places.ports@[k].port == *port
                    ) by {
                        if places.ports@[k].cap_id == *cap_id && places.ports@[k].port == *port {
                            assert(exists|j: int|
                                0 <= j < seeds@.len()
                                    && (#[trigger] seeds@[j])@ == (
                                        places.ports@[k].node as int,
                                        path@,
                                    ));
                        }
                    }
                }
                SourceResolution::Unseen
            } else {
                proof {
                    assert forall|k: int|
                        0 <= k < places.ports@.len()
                            && (#[trigger] places.ports@[k]).cap_id == *cap_id
                            && places.ports@[k].port == *port implies {
                        let entry = places.ports@[k];
                        is_source_role(port_role_spec(entry.kind, entry.port))
                            && (path@.len() == 0 || (
                                port_role_spec(entry.kind, entry.port) == PortRole::Source { fields: true }
                                    && exists|end_ty: int| valid_type_path_spec(types, entry.root_ty as int, path@, end_ty)
                            ))
                            && exists|j: int|
                                0 <= j < seeds_view(seeds).len()
                                    && #[trigger] seeds_view(seeds)[j] == (entry.node as int, path@)
                    } by {
                        let entry = places.ports@[k];
                        let j = choose|j: int|
                            0 <= j < seeds@.len()
                                && (#[trigger] seeds@[j])@ == (entry.node as int, path@);
                        assert(seeds_view(seeds)[j] == seeds@[j]@);
                    }
                    assert forall|j: int| 0 <= j < seeds_view(seeds).len() implies seed_matches_port(
                        places,
                        *cap_id,
                        *port,
                        path@,
                        #[trigger] seeds_view(seeds)[j],
                    ) by {
                        let k = origin[j];
                        assert(places.ports@[k].cap_id == *cap_id);
                        assert(seeds_view(seeds)[j] == seeds@[j]@);
                    }
                    assert(source_seeds_complete(places, types, endpoint, seeds_view(seeds)));
                }
                SourceResolution::Resolved(seeds)
            }
        }
    }
}

pub fn resolve_sink_endpoint(
    places: &PlaceTable,
    types: &TypeTable,
    endpoint: &SinkEndpoint,
) -> (res: SinkResolution)
    ensures
        match res {
            SinkResolution::Resolved(probes) => probes@.len() > 0 && sink_probes_complete(
                places,
                types,
                endpoint,
                probes_view(probes),
            ),
            SinkResolution::Unseen => sink_unseen_spec(places, endpoint),
            SinkResolution::Rejected => true,
        },
{
    match endpoint {
        SinkEndpoint::CapabilityArgument { cap_id, path } => {
            let mut probes: Vec<SinkProbe> = Vec::new();
            let ghost mut origin: Seq<int> = Seq::empty();
            let mut i = 0;
            while i < places.requests.len()
                invariant
                    i <= places.requests.len(),
                    origin.len() == probes@.len(),
                    forall|k: int|
                        0 <= k < i && (#[trigger] places.requests@[k]).cap_id == *cap_id ==> {
                            let entry = places.requests@[k];
                            is_sink_role(port_role_spec(entry.kind, LifecyclePort::Request))
                                && (path@.len() == 0 || exists|end_ty: int| valid_type_path_spec(
                                    types,
                                    entry.root_ty as int,
                                    path@,
                                    end_ty,
                                ))
                                && exists|j: int|
                                    0 <= j < probes@.len()
                                        && (#[trigger] probes@[j])@ == (entry.node as int, path@)
                        },
                    forall|j: int|
                        0 <= j < probes@.len() ==> 0 <= #[trigger] origin[j] < i
                            && places.requests@[origin[j]].cap_id == *cap_id
                            && probes@[j]@ == (
                                places.requests@[origin[j]].node as int,
                                path@,
                            ),
                decreases places.requests.len() - i,
            {
                let entry = places.requests[i];
                if entry.cap_id == *cap_id {
                    match port_role(entry.kind, LifecyclePort::Request) {
                        PortRole::Sink => {
                            if !path.is_empty() {
                                match walk_type_path(types, entry.root_ty, path) {
                                    WalkResult::Ok(_) => {}
                                    WalkResult::Err(_) => return SinkResolution::Rejected,
                                }
                            }
                            let ghost old_probes = probes@;
                            let ghost old_origin = origin;
                            probes.push(SinkProbe {
                                node: entry.node,
                                path: copy_path(path),
                            });
                            proof {
                                origin = origin.push(i as int);
                                assert forall|k: int|
                                    0 <= k < i + 1 && (#[trigger] places.requests@[k]).cap_id == *cap_id
                                    implies {
                                        let ent = places.requests@[k];
                                        is_sink_role(port_role_spec(ent.kind, LifecyclePort::Request))
                                            && (path@.len() == 0 || exists|end_ty: int| valid_type_path_spec(
                                                types,
                                                ent.root_ty as int,
                                                path@,
                                                end_ty,
                                            ))
                                            && exists|j: int|
                                                0 <= j < probes@.len()
                                                    && (#[trigger] probes@[j])@ == (ent.node as int, path@)
                                    } by {
                                    if k < i {
                                        let ent = places.requests@[k];
                                        let j = choose|j: int|
                                            0 <= j < old_probes.len()
                                                && (#[trigger] old_probes[j])@ == (ent.node as int, path@);
                                        assert(probes@[j] == old_probes[j]);
                                    } else {
                                        let j = old_probes.len() as int;
                                        assert(probes@[j]@ == (entry.node as int, path@));
                                    }
                                }
                                assert forall|j: int| 0 <= j < probes@.len() implies 0
                                    <= #[trigger] origin[j] < i + 1
                                    && places.requests@[origin[j]].cap_id == *cap_id
                                    && probes@[j]@ == (
                                        places.requests@[origin[j]].node as int,
                                        path@,
                                    ) by {
                                    if j < old_probes.len() {
                                        assert(probes@[j] == old_probes[j]);
                                        assert(origin[j] == old_origin[j]);
                                    } else {
                                        assert(origin[j] == i as int);
                                        assert(probes@[j]@ == (entry.node as int, path@));
                                    }
                                }
                            }
                        }
                        _ => return SinkResolution::Rejected,
                    }
                }
                i += 1;
            }
            if probes.is_empty() {
                proof {
                    assert forall|k: int| 0 <= k < places.requests@.len() implies (
                        #[trigger] places.requests@[k]
                    ).cap_id != *cap_id by {
                        if places.requests@[k].cap_id == *cap_id {
                            assert(exists|j: int|
                                0 <= j < probes@.len()
                                    && (#[trigger] probes@[j])@ == (
                                        places.requests@[k].node as int,
                                        path@,
                                    ));
                        }
                    }
                }
                SinkResolution::Unseen
            } else {
                proof {
                    assert forall|k: int|
                        0 <= k < places.requests@.len()
                            && (#[trigger] places.requests@[k]).cap_id == *cap_id implies {
                        let entry = places.requests@[k];
                        is_sink_role(port_role_spec(entry.kind, LifecyclePort::Request))
                            && (path@.len() == 0 || exists|end_ty: int| valid_type_path_spec(
                                types,
                                entry.root_ty as int,
                                path@,
                                end_ty,
                            ))
                            && exists|j: int|
                                0 <= j < probes_view(probes).len()
                                    && #[trigger] probes_view(probes)[j] == (
                                        entry.node as int,
                                        path@,
                                    )
                    } by {
                        let entry = places.requests@[k];
                        let j = choose|j: int|
                            0 <= j < probes@.len()
                                && (#[trigger] probes@[j])@ == (entry.node as int, path@);
                        assert(probes_view(probes)[j] == probes@[j]@);
                    }
                    assert forall|j: int| 0 <= j < probes_view(probes).len() implies probe_matches_request(
                        places,
                        *cap_id,
                        path@,
                        #[trigger] probes_view(probes)[j],
                    ) by {
                        let k = origin[j];
                        assert(places.requests@[k].cap_id == *cap_id);
                        assert(probes_view(probes)[j] == probes@[j]@);
                    }
                    assert(sink_probes_complete(places, types, endpoint, probes_view(probes)));
                }
                SinkResolution::Resolved(probes)
            }
        }
        SinkEndpoint::HostEffect { effect_id } => {
            let mut probes: Vec<SinkProbe> = Vec::new();
            let ghost mut origin: Seq<int> = Seq::empty();
            let mut i = 0;
            while i < places.effects.len()
                invariant
                    i <= places.effects.len(),
                    origin.len() == probes@.len(),
                    forall|k: int|
                        0 <= k < i && (#[trigger] places.effects@[k]).effect_id == *effect_id
                            ==> exists|j: int|
                                0 <= j < probes@.len()
                                    && (#[trigger] probes@[j])@ == (
                                        places.effects@[k].node as int,
                                        Seq::<Segment>::empty(),
                                    ),
                    forall|j: int|
                        0 <= j < probes@.len() ==> 0 <= #[trigger] origin[j] < i
                            && places.effects@[origin[j]].effect_id == *effect_id
                            && probes@[j]@ == (
                                places.effects@[origin[j]].node as int,
                                Seq::<Segment>::empty(),
                            ),
                decreases places.effects.len() - i,
            {
                let entry = places.effects[i];
                if entry.effect_id == *effect_id {
                    let ghost old_probes = probes@;
                    let ghost old_origin = origin;
                    probes.push(SinkProbe {
                        node: entry.node,
                        path: Vec::new(),
                    });
                    proof {
                        origin = origin.push(i as int);
                        assert forall|k: int|
                            0 <= k < i + 1 && (#[trigger] places.effects@[k]).effect_id == *effect_id
                            implies exists|j: int|
                                0 <= j < probes@.len()
                                    && (#[trigger] probes@[j])@ == (
                                        places.effects@[k].node as int,
                                        Seq::<Segment>::empty(),
                                    ) by {
                            if k < i {
                                let j = choose|j: int|
                                    0 <= j < old_probes.len()
                                        && (#[trigger] old_probes[j])@ == (
                                            places.effects@[k].node as int,
                                            Seq::<Segment>::empty(),
                                        );
                                assert(probes@[j] == old_probes[j]);
                            } else {
                                let j = old_probes.len() as int;
                                assert(probes@[j]@ == (entry.node as int, Seq::<Segment>::empty()));
                            }
                        }
                        assert forall|j: int| 0 <= j < probes@.len() implies 0
                            <= #[trigger] origin[j] < i + 1
                            && places.effects@[origin[j]].effect_id == *effect_id
                            && probes@[j]@ == (
                                places.effects@[origin[j]].node as int,
                                Seq::<Segment>::empty(),
                            ) by {
                            if j < old_probes.len() {
                                assert(probes@[j] == old_probes[j]);
                                assert(origin[j] == old_origin[j]);
                            } else {
                                assert(origin[j] == i as int);
                                assert(probes@[j]@ == (entry.node as int, Seq::<Segment>::empty()));
                            }
                        }
                    }
                }
                i += 1;
            }
            if probes.is_empty() {
                proof {
                    assert forall|k: int| 0 <= k < places.effects@.len() implies (
                        #[trigger] places.effects@[k]
                    ).effect_id != *effect_id by {
                        if places.effects@[k].effect_id == *effect_id {
                            assert(exists|j: int|
                                0 <= j < probes@.len()
                                    && (#[trigger] probes@[j])@ == (
                                        places.effects@[k].node as int,
                                        Seq::<Segment>::empty(),
                                    ));
                        }
                    }
                }
                SinkResolution::Unseen
            } else {
                proof {
                    assert forall|k: int|
                        0 <= k < places.effects@.len()
                            && (#[trigger] places.effects@[k]).effect_id == *effect_id implies exists|
                        j: int,
                    |
                        0 <= j < probes_view(probes).len()
                            && #[trigger] probes_view(probes)[j] == (
                                places.effects@[k].node as int,
                                Seq::<Segment>::empty(),
                            ) by {
                        let j = choose|j: int|
                            0 <= j < probes@.len()
                                && (#[trigger] probes@[j])@ == (
                                    places.effects@[k].node as int,
                                    Seq::<Segment>::empty(),
                                );
                        assert(probes_view(probes)[j] == probes@[j]@);
                    }
                    assert forall|j: int| 0 <= j < probes_view(probes).len() implies probe_matches_effect(
                        places,
                        *effect_id,
                        #[trigger] probes_view(probes)[j],
                    ) by {
                        let k = origin[j];
                        assert(places.effects@[k].effect_id == *effect_id);
                        assert(probes_view(probes)[j] == probes@[j]@);
                    }
                    assert(sink_probes_complete(places, types, endpoint, probes_view(probes)));
                }
                SinkResolution::Resolved(probes)
            }
        }
    }
}

/// FL-03 theorem: every admitted actor site or capability port matching a
/// resolved `SourceEndpoint` is included in `seeds` with exact path preservation.
pub proof fn resolve_source_complete(
    places: &PlaceTable,
    types: &TypeTable,
    endpoint: &SourceEndpoint,
    seeds: Seq<SeedView>,
)
    requires
        source_seeds_complete(places, types, endpoint, seeds),
    ensures
        match endpoint {
            SourceEndpoint::UserInput { site_id } => forall|i: int|
                0 <= i < places.sites@.len() && (#[trigger] places.sites@[i]).site_id == *site_id
                    ==> exists|j: int|
                        0 <= j < seeds.len()
                            && #[trigger] seeds[j] == (places.sites@[i].node as int, Seq::<Segment>::empty()),
            SourceEndpoint::CapabilityResult { cap_id, port, path } => forall|i: int|
                0 <= i < places.ports@.len()
                    && (#[trigger] places.ports@[i]).cap_id == *cap_id
                    && places.ports@[i].port == *port ==> exists|j: int|
                    0 <= j < seeds.len()
                        && #[trigger] seeds[j] == (places.ports@[i].node as int, path@),
        },
{
}

/// FL-03 theorem: every admitted actor request or host effect matching a
/// resolved `SinkEndpoint` is included in `probes` with exact path preservation.
pub proof fn resolve_sink_complete(
    places: &PlaceTable,
    types: &TypeTable,
    endpoint: &SinkEndpoint,
    probes: Seq<SinkProbeView>,
)
    requires
        sink_probes_complete(places, types, endpoint, probes),
    ensures
        match endpoint {
            SinkEndpoint::CapabilityArgument { cap_id, path } => forall|i: int|
                0 <= i < places.requests@.len()
                    && (#[trigger] places.requests@[i]).cap_id == *cap_id ==> exists|j: int|
                    0 <= j < probes.len()
                        && #[trigger] probes[j] == (places.requests@[i].node as int, path@),
            SinkEndpoint::HostEffect { effect_id } => forall|i: int|
                0 <= i < places.effects@.len()
                    && (#[trigger] places.effects@[i]).effect_id == *effect_id ==> exists|j: int|
                    0 <= j < probes.len()
                        && #[trigger] probes[j] == (
                            places.effects@[i].node as int,
                            Seq::<Segment>::empty(),
                        ),
        },
{
}

} // verus!
