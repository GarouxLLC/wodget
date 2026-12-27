//! `FL-03`: Source and sink endpoint lowering completeness and bounded
//! finite type-path traversal over recursive schemas.
//!
//! Mirrors `src/flow_contract/vocabulary.rs` (`OperationKind`, `LifecyclePort`,
//! `PortRole`, `port_role`) 1:1, provides the allocation-free bounded type-path
//! walker `walk_type_path` (terminating structurally on remaining path length
//! `path.len() - i` without a whole-schema `visited` guard), and proves full
//! soundness, completeness, exact actor bijection, and justified rejection for
//! `resolve_source_endpoint` and `resolve_sink_endpoint` across `PlaceTable`.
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

// --- Bounded finite type-path walker over arbitrary (including recursive) TypeTables ---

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

pub open spec fn walk_is_ok(res: WalkResult) -> bool {
    match res {
        WalkResult::Ok(_) => true,
        WalkResult::Err(_) => false,
    }
}

pub open spec fn walk_is_err(res: WalkResult) -> bool {
    match res {
        WalkResult::Ok(_) => false,
        WalkResult::Err(_) => true,
    }
}

pub open spec fn pairs_unique_keys(entries: Seq<(usize, usize)>) -> bool {
    forall|i: int, j: int|
        0 <= i < j < entries.len() ==> (#[trigger] entries[i]).0 != (#[trigger] entries[j]).0
}

pub open spec fn core_type_well_formed(types: &TypeTable, ty: CoreType) -> bool {
    match ty {
        CoreType::Prim => true,
        CoreType::Record(fields) => {
            pairs_unique_keys(fields@) && forall|k: int|
                0 <= k < fields@.len() ==> (#[trigger] fields@[k]).1 < types.types@.len()
        }
        CoreType::List(elem) => elem < types.types@.len(),
        CoreType::Option(inner) => inner < types.types@.len(),
        CoreType::Union(variants) => {
            pairs_unique_keys(variants@) && forall|k: int|
                0 <= k < variants@.len() ==> (#[trigger] variants@[k]).1 < types.types@.len()
        }
    }
}

pub open spec fn type_table_well_formed(types: &TypeTable) -> bool {
    forall|i: int|
        0 <= i < types.types@.len() ==> core_type_well_formed(types, #[trigger] types.types@[i])
}

pub open spec fn lookup_pair_from_spec(
    entries: Seq<(usize, usize)>,
    key: usize,
    from: int,
) -> Option<usize>
    decreases entries.len() - from,
{
    if from < 0 || from >= entries.len() {
        None
    } else if entries[from].0 == key {
        Some(entries[from].1)
    } else {
        lookup_pair_from_spec(entries, key, from + 1)
    }
}

pub open spec fn lookup_pair_spec(entries: Seq<(usize, usize)>, key: usize) -> Option<usize> {
    lookup_pair_from_spec(entries, key, 0)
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

pub open spec fn type_step_result_spec(
    types: &TypeTable,
    cur_ty: usize,
    seg: Segment,
) -> WalkResult {
    if cur_ty >= types.types@.len() {
        WalkResult::Err(WalkError::OutOfBoundsType)
    } else {
        match (types.types@[cur_ty as int], seg) {
            (CoreType::Record(fields), Segment::Field(fid)) => match lookup_pair_spec(
                fields@,
                fid,
            ) {
                Some(next_ty) => {
                    if next_ty < types.types@.len() {
                        WalkResult::Ok(next_ty)
                    } else {
                        WalkResult::Err(WalkError::OutOfBoundsType)
                    }
                }
                None => WalkResult::Err(WalkError::UnknownField),
            },
            (CoreType::List(elem), Segment::Each) => {
                if elem < types.types@.len() {
                    WalkResult::Ok(elem)
                } else {
                    WalkResult::Err(WalkError::OutOfBoundsType)
                }
            }
            (CoreType::Option(inner), Segment::Variant(vid)) => {
                if vid == OPTION_SOME_VARIANT {
                    if inner < types.types@.len() {
                        WalkResult::Ok(inner)
                    } else {
                        WalkResult::Err(WalkError::OutOfBoundsType)
                    }
                } else {
                    WalkResult::Err(WalkError::UnknownVariant)
                }
            }
            (CoreType::Union(variants), Segment::Variant(vid)) => match lookup_pair_spec(
                variants@,
                vid,
            ) {
                Some(next_ty) => {
                    if next_ty < types.types@.len() {
                        WalkResult::Ok(next_ty)
                    } else {
                        WalkResult::Err(WalkError::OutOfBoundsType)
                    }
                }
                None => WalkResult::Err(WalkError::UnknownVariant),
            },
            (_, Segment::Each) => WalkResult::Err(WalkError::NotAList),
            _ => WalkResult::Err(WalkError::PathNotTraversable),
        }
    }
}

pub open spec fn walk_type_path_from_spec(
    types: &TypeTable,
    cur_ty: usize,
    path: Seq<Segment>,
    idx: int,
) -> WalkResult
    decreases path.len() - idx,
{
    if idx < 0 || idx >= path.len() {
        WalkResult::Ok(cur_ty)
    } else {
        match type_step_result_spec(types, cur_ty, path[idx]) {
            WalkResult::Ok(next_ty) => walk_type_path_from_spec(types, next_ty, path, idx + 1),
            WalkResult::Err(err) => WalkResult::Err(err),
        }
    }
}

pub open spec fn walk_type_path_spec(
    types: &TypeTable,
    root_ty: usize,
    path: Seq<Segment>,
) -> WalkResult {
    if root_ty >= types.types@.len() {
        WalkResult::Err(WalkError::OutOfBoundsType)
    } else if path.len() > types.max_depth {
        WalkResult::Err(WalkError::DepthExceeded)
    } else {
        walk_type_path_from_spec(types, root_ty, path, 0)
    }
}

/// A finite bounded sequence of valid schema transitions in `TypeTable` (may
/// revisit type IDs when traversing recursive or mutually recursive schemas).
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
            && (forall|i: int|
                0 <= i < path.len() ==> type_step_spec(types, tys[i], #[trigger] path[i], tys[i + 1]))
}

proof fn lemma_lookup_pair_from_sound(entries: Seq<(usize, usize)>, key: usize, from: int)
    requires
        0 <= from <= entries.len(),
    ensures
        match lookup_pair_from_spec(entries, key, from) {
            Some(val) => exists|k: int|
                from <= k < entries.len() && (#[trigger] entries[k]).0 == key && entries[k].1 == val,
            None => forall|k: int| from <= k < entries.len() ==> (#[trigger] entries[k]).0 != key,
        },
    decreases entries.len() - from,
{
    if from < entries.len() {
        if entries[from].0 == key {
            assert(entries[from].0 == key);
        } else {
            lemma_lookup_pair_from_sound(entries, key, from + 1);
        }
    }
}

proof fn lemma_lookup_pair_from_unique(
    entries: Seq<(usize, usize)>,
    key: usize,
    from: int,
    target: int,
)
    requires
        pairs_unique_keys(entries),
        0 <= from <= target < entries.len(),
        entries[target].0 == key,
    ensures
        lookup_pair_from_spec(entries, key, from) == Some(entries[target].1),
    decreases target - from,
{
    if from == target {
        assert(entries[from].0 == key);
    } else {
        assert(entries[from].0 != entries[target].0);
        lemma_lookup_pair_from_unique(entries, key, from + 1, target);
    }
}

proof fn lemma_type_step_result_sound(
    types: &TypeTable,
    cur_ty: usize,
    seg: Segment,
    next_ty: usize,
)
    requires
        type_step_result_spec(types, cur_ty, seg) == WalkResult::Ok(next_ty),
    ensures
        type_step_spec(types, cur_ty as int, seg, next_ty as int),
{
    match (types.types@[cur_ty as int], seg) {
        (CoreType::Record(fields), Segment::Field(fid)) => {
            lemma_lookup_pair_from_sound(fields@, fid, 0);
        }
        (CoreType::Union(variants), Segment::Variant(vid)) => {
            lemma_lookup_pair_from_sound(variants@, vid, 0);
        }
        _ => {}
    }
}

proof fn lemma_type_step_result_complete(
    types: &TypeTable,
    cur_ty: usize,
    seg: Segment,
    next_ty: int,
)
    requires
        type_table_well_formed(types),
        type_step_spec(types, cur_ty as int, seg, next_ty),
    ensures
        0 <= next_ty < types.types@.len(),
        type_step_result_spec(types, cur_ty, seg) == WalkResult::Ok(next_ty as usize),
{
    assert(core_type_well_formed(types, types.types@[cur_ty as int]));
    match (types.types@[cur_ty as int], seg) {
        (CoreType::Record(fields), Segment::Field(fid)) => {
            let k = choose|k: int|
                0 <= k < fields@.len()
                    && (#[trigger] fields@[k]).0 == fid
                    && fields@[k].1 as int == next_ty;
            lemma_lookup_pair_from_unique(fields@, fid, 0, k);
        }
        (CoreType::Union(variants), Segment::Variant(vid)) => {
            let k = choose|k: int|
                0 <= k < variants@.len()
                    && (#[trigger] variants@[k]).0 == vid
                    && variants@[k].1 as int == next_ty;
            lemma_lookup_pair_from_unique(variants@, vid, 0, k);
        }
        _ => {}
    }
}

proof fn lemma_walk_from_ok_builds_tys(
    types: &TypeTable,
    cur_ty: usize,
    path: Seq<Segment>,
    idx: int,
    end_ty: usize,
) -> (tys: Seq<int>)
    requires
        0 <= idx <= path.len(),
        cur_ty < types.types@.len(),
        walk_type_path_from_spec(types, cur_ty, path, idx) == WalkResult::Ok(end_ty),
    ensures
        tys.len() == path.len() - idx + 1,
        tys[0] == cur_ty as int,
        tys.last() == end_ty as int,
        forall|k: int| 0 <= k < tys.len() ==> 0 <= #[trigger] tys[k] < types.types@.len(),
        forall|k: int|
            0 <= k < path.len() - idx ==> type_step_spec(
                types,
                tys[k],
                #[trigger] path[idx + k],
                tys[k + 1],
            ),
    decreases path.len() - idx,
{
    if idx == path.len() {
        seq![cur_ty as int]
    } else {
        match type_step_result_spec(types, cur_ty, path[idx]) {
            WalkResult::Ok(next_ty) => {
                lemma_type_step_result_sound(types, cur_ty, path[idx], next_ty);
                let tail = lemma_walk_from_ok_builds_tys(types, next_ty, path, idx + 1, end_ty);
                let tys = seq![cur_ty as int] + tail;
                assert forall|k: int| 0 <= k < tys.len() implies 0 <= #[trigger] tys[k]
                    < types.types@.len() by {
                    if k > 0 {
                        assert(tys[k] == tail[k - 1]);
                    }
                }
                assert forall|k: int| 0 <= k < path.len() - idx implies type_step_spec(
                    types,
                    tys[k],
                    #[trigger] path[idx + k],
                    tys[k + 1],
                ) by {
                    if k == 0 {
                        assert(tys[0] == cur_ty as int);
                        assert(tys[1] == tail[0]);
                    } else {
                        assert(tys[k] == tail[k - 1]);
                        assert(tys[k + 1] == tail[k]);
                        assert(idx + k == (idx + 1) + (k - 1));
                    }
                }
                tys
            }
            WalkResult::Err(_) => {
                assert(false);
                seq![cur_ty as int]
            }
        }
    }
}

proof fn lemma_valid_tys_implies_walk_from_ok(
    types: &TypeTable,
    path: Seq<Segment>,
    tys: Seq<int>,
    idx: int,
)
    requires
        type_table_well_formed(types),
        0 <= idx <= path.len(),
        tys.len() == path.len() + 1,
        forall|k: int| 0 <= k < tys.len() ==> 0 <= #[trigger] tys[k] < types.types@.len(),
        forall|k: int|
            0 <= k < path.len() ==> type_step_spec(types, tys[k], #[trigger] path[k], tys[k + 1]),
    ensures
        walk_type_path_from_spec(types, tys[idx] as usize, path, idx) == WalkResult::Ok(
            tys.last() as usize,
        ),
    decreases path.len() - idx,
{
    vstd::std_specs::vec::axiom_spec_len(&types.types);
    if idx < path.len() {
        assert(0 <= tys[idx] < types.types@.len());
        assert(0 <= tys[idx + 1] < types.types@.len());
        assert(tys[idx] <= usize::MAX);
        assert((tys[idx] as usize) as int == tys[idx]);
        assert(type_step_spec(types, tys[idx], path[idx], tys[idx + 1]));
        lemma_type_step_result_complete(types, tys[idx] as usize, path[idx], tys[idx + 1]);
        lemma_valid_tys_implies_walk_from_ok(types, path, tys, idx + 1);
    } else {
        assert(tys[idx] == tys.last());
        assert(0 <= tys[idx] < types.types@.len());
        assert(tys[idx] <= usize::MAX);
    }
}

/// FL-03 theorem: under `type_table_well_formed`, `walk_type_path_spec` is both
/// sound and complete for `valid_type_path_spec` (including recursive schemas).
pub proof fn walk_type_path_complete(
    types: &TypeTable,
    root_ty: usize,
    path: Seq<Segment>,
    end_ty: usize,
)
    requires
        type_table_well_formed(types),
    ensures
        valid_type_path_spec(types, root_ty as int, path, end_ty as int) <==> (
            walk_type_path_spec(types, root_ty, path) == WalkResult::Ok(end_ty)
        ),
{
    if valid_type_path_spec(types, root_ty as int, path, end_ty as int) {
        let tys = choose|tys: Seq<int>|
            tys.len() == path.len() + 1
                && #[trigger] tys[0] == root_ty as int
                && tys.last() == end_ty as int
                && (forall|i: int| 0 <= i < tys.len() ==> 0 <= #[trigger] tys[i] < types.types@.len())
                && (forall|i: int|
                    0 <= i < path.len() ==> type_step_spec(
                        types,
                        tys[i],
                        #[trigger] path[i],
                        tys[i + 1],
                    ));
        assert(0 <= tys[0] < types.types@.len());
        lemma_valid_tys_implies_walk_from_ok(types, path, tys, 0);
        assert(walk_type_path_spec(types, root_ty, path) == WalkResult::Ok(end_ty));
    }
    if walk_type_path_spec(types, root_ty, path) == WalkResult::Ok(end_ty) {
        let tys = lemma_walk_from_ok_builds_tys(types, root_ty, path, 0, end_ty);
        assert(tys[0] == root_ty as int);
        assert(tys.last() == end_ty as int);
        assert forall|i: int| 0 <= i < path.len() implies type_step_spec(
            types,
            tys[i],
            #[trigger] path[i],
            tys[i + 1],
        ) by {
            assert(0 + i == i);
        }
        assert(valid_type_path_spec(types, root_ty as int, path, end_ty as int));
    }
}

/// FL-03 theorem: under `type_table_well_formed`, `walk_type_path_spec` returns
/// `Err(_)` if and only if no valid bounded path exists from `root_ty`.
pub proof fn walk_type_path_err_justified(
    types: &TypeTable,
    root_ty: usize,
    path: Seq<Segment>,
)
    requires
        type_table_well_formed(types),
    ensures
        walk_is_err(walk_type_path_spec(types, root_ty, path)) <==> (
            forall|end_ty: int| !valid_type_path_spec(types, root_ty as int, path, end_ty)
        ),
{
    if walk_is_err(walk_type_path_spec(types, root_ty, path)) {
        vstd::std_specs::vec::axiom_spec_len(&types.types);
        assert forall|end_ty: int| !valid_type_path_spec(
            types,
            root_ty as int,
            path,
            end_ty,
        ) by {
            if valid_type_path_spec(types, root_ty as int, path, end_ty) {
                let tys = choose|tys: Seq<int>|
                    tys.len() == path.len() + 1
                        && #[trigger] tys[0] == root_ty as int
                        && tys.last() == end_ty
                        && (forall|i: int|
                            0 <= i < tys.len() ==> 0 <= #[trigger] tys[i] < types.types@.len())
                        && (forall|i: int|
                            0 <= i < path.len() ==> type_step_spec(
                                types,
                                tys[i],
                                #[trigger] path[i],
                                tys[i + 1],
                            ));
                assert(0 <= tys[tys.len() - 1] < types.types@.len());
                assert(end_ty <= usize::MAX);
                assert((end_ty as usize) as int == end_ty);
                walk_type_path_complete(types, root_ty, path, end_ty as usize);
            }
        }
    }
    if forall|end_ty: int| !valid_type_path_spec(types, root_ty as int, path, end_ty) {
        match walk_type_path_spec(types, root_ty, path) {
            WalkResult::Ok(end_ty) => {
                walk_type_path_complete(types, root_ty, path, end_ty);
                assert(valid_type_path_spec(types, root_ty as int, path, end_ty as int));
            }
            WalkResult::Err(_) => {}
        }
    }
}

fn lookup_pair(entries: &Vec<(usize, usize)>, key: usize) -> (found: Option<usize>)
    ensures
        found == lookup_pair_spec(entries@, key),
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
            lookup_pair_spec(entries@, key) == lookup_pair_from_spec(entries@, key, i as int),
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

pub fn walk_type_path(types: &TypeTable, root_ty: usize, path: &Vec<Segment>) -> (res: WalkResult)
    ensures
        res == walk_type_path_spec(types, root_ty, path@),
        match res {
            WalkResult::Ok(end_ty) => valid_type_path_spec(
                types,
                root_ty as int,
                path@,
                end_ty as int,
            ),
            WalkResult::Err(_) => type_table_well_formed(types) ==> forall|end_ty: int|
                !valid_type_path_spec(types, root_ty as int, path@, end_ty),
        },
{
    if root_ty >= types.types.len() {
        proof {
            if type_table_well_formed(types) {
                walk_type_path_err_justified(types, root_ty, path@);
            }
        }
        return WalkResult::Err(WalkError::OutOfBoundsType);
    }
    if path.len() > types.max_depth {
        proof {
            if type_table_well_formed(types) {
                walk_type_path_err_justified(types, root_ty, path@);
            }
        }
        return WalkResult::Err(WalkError::DepthExceeded);
    }
    let mut cur = root_ty;
    let ghost mut tys: Seq<int> = seq![root_ty as int];
    let mut i = 0;
    while i < path.len()
        invariant
            i <= path.len(),
            path.len() <= types.max_depth,
            cur < types.types.len(),
            walk_type_path_spec(types, root_ty, path@) == walk_type_path_from_spec(
                types,
                cur,
                path@,
                i as int,
            ),
            tys.len() == i + 1,
            tys[0] == root_ty as int,
            tys.last() == cur as int,
            forall|k: int| 0 <= k < tys.len() ==> 0 <= #[trigger] tys[k] < types.types@.len(),
            forall|k: int|
                0 <= k < i ==> type_step_spec(types, tys[k], #[trigger] path@[k], tys[k + 1]),
        decreases path.len() - i,
    {
        let seg = path[i];
        let next_ty = match (&types.types[cur], seg) {
            (CoreType::Record(fields), Segment::Field(fid)) => match lookup_pair(fields, fid) {
                Some(t) => t,
                None => {
                    proof {
                        if type_table_well_formed(types) {
                            walk_type_path_err_justified(types, root_ty, path@);
                        }
                    }
                    return WalkResult::Err(WalkError::UnknownField);
                }
            },
            (CoreType::List(elem), Segment::Each) => *elem,
            (CoreType::Option(inner), Segment::Variant(vid)) => {
                if vid == OPTION_SOME_VARIANT {
                    *inner
                } else {
                    proof {
                        if type_table_well_formed(types) {
                            walk_type_path_err_justified(types, root_ty, path@);
                        }
                    }
                    return WalkResult::Err(WalkError::UnknownVariant);
                }
            }
            (CoreType::Union(variants), Segment::Variant(vid)) => {
                match lookup_pair(variants, vid) {
                    Some(t) => t,
                    None => {
                        proof {
                            if type_table_well_formed(types) {
                                walk_type_path_err_justified(types, root_ty, path@);
                            }
                        }
                        return WalkResult::Err(WalkError::UnknownVariant);
                    }
                }
            }
            (_, Segment::Each) => {
                proof {
                    if type_table_well_formed(types) {
                        walk_type_path_err_justified(types, root_ty, path@);
                    }
                }
                return WalkResult::Err(WalkError::NotAList);
            }
            _ => {
                proof {
                    if type_table_well_formed(types) {
                        walk_type_path_err_justified(types, root_ty, path@);
                    }
                }
                return WalkResult::Err(WalkError::PathNotTraversable);
            }
        };
        if next_ty >= types.types.len() {
            proof {
                if type_table_well_formed(types) {
                    walk_type_path_err_justified(types, root_ty, path@);
                }
            }
            return WalkResult::Err(WalkError::OutOfBoundsType);
        }
        let ghost prev_tys = tys;
        proof {
            assert(type_step_result_spec(types, cur, seg) == WalkResult::Ok(next_ty));
            assert(type_step_spec(types, cur as int, seg, next_ty as int));
            tys = tys.push(next_ty as int);
            assert(tys[0] == prev_tys[0]);
            assert(tys.last() == next_ty as int);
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
/// bounded finite sequence of schema transitions in `TypeTable` (including
/// direct or mutual recursion when `path.len() <= types.max_depth`).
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

pub open spec fn port_entry_invalid_for_source(
    types: &TypeTable,
    entry: PortEntry,
    path: Seq<Segment>,
) -> bool {
    !is_source_role(port_role_spec(entry.kind, entry.port))
        || (path.len() > 0 && (
            port_role_spec(entry.kind, entry.port) != (PortRole::Source { fields: true })
                || walk_is_err(walk_type_path_spec(types, entry.root_ty, path))
        ))
}

pub open spec fn request_entry_invalid_for_sink(
    types: &TypeTable,
    entry: RequestEntry,
    path: Seq<Segment>,
) -> bool {
    !is_sink_role(port_role_spec(entry.kind, LifecyclePort::Request))
        || (path.len() > 0 && walk_is_err(walk_type_path_spec(types, entry.root_ty, path)))
}

pub open spec fn source_rejected_spec(
    places: &PlaceTable,
    types: &TypeTable,
    endpoint: &SourceEndpoint,
) -> bool {
    match endpoint {
        SourceEndpoint::UserInput { .. } => false,
        SourceEndpoint::CapabilityResult { cap_id, port, path } => exists|i: int|
            0 <= i < places.ports@.len()
                && (#[trigger] places.ports@[i]).cap_id == *cap_id
                && places.ports@[i].port == *port
                && port_entry_invalid_for_source(types, places.ports@[i], path@),
    }
}

pub open spec fn sink_rejected_spec(
    places: &PlaceTable,
    types: &TypeTable,
    endpoint: &SinkEndpoint,
) -> bool {
    match endpoint {
        SinkEndpoint::HostEffect { .. } => false,
        SinkEndpoint::CapabilityArgument { cap_id, path } => exists|i: int|
            0 <= i < places.requests@.len()
                && (#[trigger] places.requests@[i]).cap_id == *cap_id
                && request_entry_invalid_for_sink(types, places.requests@[i], path@),
    }
}

pub open spec fn source_seeds_bijection(
    places: &PlaceTable,
    endpoint: &SourceEndpoint,
    seeds: Seq<SeedView>,
) -> bool {
    match endpoint {
        SourceEndpoint::UserInput { site_id } => exists|origin: Seq<int>|
            origin.len() == seeds.len()
                && (forall|j: int|
                    0 <= j < seeds.len() ==> 0 <= #[trigger] origin[j] < places.sites@.len()
                        && places.sites@[origin[j]].site_id == *site_id
                        && seeds[j] == (
                            places.sites@[origin[j]].node as int,
                            Seq::<Segment>::empty(),
                        ))
                && (forall|a: int, b: int|
                    0 <= a < b < origin.len() ==> #[trigger] origin[a] < #[trigger] origin[b])
                && (forall|i: int|
                    0 <= i < places.sites@.len() && (#[trigger] places.sites@[i]).site_id == *site_id
                        ==> exists|j: int| 0 <= j < origin.len() && #[trigger] origin[j] == i),
        SourceEndpoint::CapabilityResult { cap_id, port, path } => exists|origin: Seq<int>|
            origin.len() == seeds.len()
                && (forall|j: int|
                    0 <= j < seeds.len() ==> 0 <= #[trigger] origin[j] < places.ports@.len()
                        && places.ports@[origin[j]].cap_id == *cap_id
                        && places.ports@[origin[j]].port == *port
                        && seeds[j] == (places.ports@[origin[j]].node as int, path@))
                && (forall|a: int, b: int|
                    0 <= a < b < origin.len() ==> #[trigger] origin[a] < #[trigger] origin[b])
                && (forall|i: int|
                    0 <= i < places.ports@.len()
                        && (#[trigger] places.ports@[i]).cap_id == *cap_id
                        && places.ports@[i].port == *port ==> exists|j: int|
                        0 <= j < origin.len() && #[trigger] origin[j] == i),
    }
}

pub open spec fn sink_probes_bijection(
    places: &PlaceTable,
    endpoint: &SinkEndpoint,
    probes: Seq<SinkProbeView>,
) -> bool {
    match endpoint {
        SinkEndpoint::CapabilityArgument { cap_id, path } => exists|origin: Seq<int>|
            origin.len() == probes.len()
                && (forall|j: int|
                    0 <= j < probes.len() ==> 0 <= #[trigger] origin[j] < places.requests@.len()
                        && places.requests@[origin[j]].cap_id == *cap_id
                        && probes[j] == (places.requests@[origin[j]].node as int, path@))
                && (forall|a: int, b: int|
                    0 <= a < b < origin.len() ==> #[trigger] origin[a] < #[trigger] origin[b])
                && (forall|i: int|
                    0 <= i < places.requests@.len()
                        && (#[trigger] places.requests@[i]).cap_id == *cap_id ==> exists|j: int|
                        0 <= j < origin.len() && #[trigger] origin[j] == i),
        SinkEndpoint::HostEffect { effect_id } => exists|origin: Seq<int>|
            origin.len() == probes.len()
                && (forall|j: int|
                    0 <= j < probes.len() ==> 0 <= #[trigger] origin[j] < places.effects@.len()
                        && places.effects@[origin[j]].effect_id == *effect_id
                        && probes[j] == (
                            places.effects@[origin[j]].node as int,
                            Seq::<Segment>::empty(),
                        ))
                && (forall|a: int, b: int|
                    0 <= a < b < origin.len() ==> #[trigger] origin[a] < #[trigger] origin[b])
                && (forall|i: int|
                    0 <= i < places.effects@.len()
                        && (#[trigger] places.effects@[i]).effect_id == *effect_id ==> exists|j: int|
                        0 <= j < origin.len() && #[trigger] origin[j] == i),
    }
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
                                && walk_is_ok(walk_type_path_spec(types, entry.root_ty, path@))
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
                        && (path@.len() == 0 || (
                            walk_is_ok(walk_type_path_spec(types, entry.root_ty, path@))
                                && exists|end_ty: int| valid_type_path_spec(
                                    types,
                                    entry.root_ty as int,
                                    path@,
                                    end_ty,
                                )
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
            SourceResolution::Resolved(seeds) => seeds@.len() > 0
                && !source_unseen_spec(places, endpoint)
                && !source_rejected_spec(places, types, endpoint)
                && source_seeds_complete(places, types, endpoint, seeds_view(seeds))
                && source_seeds_bijection(places, endpoint, seeds_view(seeds)),
            SourceResolution::Unseen => source_unseen_spec(places, endpoint)
                && !source_rejected_spec(places, types, endpoint),
            SourceResolution::Rejected => source_rejected_spec(places, types, endpoint),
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
                    forall|a: int, b: int|
                        0 <= a < b < origin.len() ==> #[trigger] origin[a] < #[trigger] origin[b],
                    forall|k: int|
                        0 <= k < i && (#[trigger] places.sites@[k]).site_id == *site_id ==> exists|
                            j: int,
                        |
                            0 <= j < origin.len() && #[trigger] origin[j] == k,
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
                        assert forall|a: int, b: int| 0 <= a < b < origin.len() implies
                            #[trigger] origin[a] < #[trigger] origin[b] by {
                            if b < old_origin.len() {
                                assert(origin[a] == old_origin[a] && origin[b] == old_origin[b]);
                            } else {
                                assert(origin[a] == old_origin[a]);
                                assert(old_origin[a] < i);
                                assert(origin[b] == i as int);
                            }
                        }
                        assert forall|k: int|
                            0 <= k < i + 1 && (#[trigger] places.sites@[k]).site_id == *site_id
                            implies exists|j: int|
                                0 <= j < origin.len() && #[trigger] origin[j] == k by {
                            if k < i {
                                let j = choose|j: int|
                                    0 <= j < old_origin.len() && #[trigger] old_origin[j] == k;
                                assert(origin[j] == old_origin[j]);
                            } else {
                                let j = old_origin.len() as int;
                                assert(origin[j] == i as int);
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
                            let j = choose|j: int|
                                0 <= j < origin.len() && #[trigger] origin[j] == k;
                            assert(j < origin.len());
                        }
                    }
                }
                SourceResolution::Unseen
            } else {
                proof {
                    assert(0 <= origin[0] < places.sites@.len());
                    assert(places.sites@[origin[0]].site_id == *site_id);
                    assert(!source_unseen_spec(places, endpoint));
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
                        let j = choose|j: int| 0 <= j < origin.len() && #[trigger] origin[j] == k;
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
                    assert forall|j: int| 0 <= j < seeds_view(seeds).len() implies 0
                        <= #[trigger] origin[j] < places.sites@.len()
                        && places.sites@[origin[j]].site_id == *site_id
                        && seeds_view(seeds)[j] == (
                            places.sites@[origin[j]].node as int,
                            Seq::<Segment>::empty(),
                        ) by {
                        assert(seeds_view(seeds)[j] == seeds@[j]@);
                    }
                    assert(source_seeds_bijection(places, endpoint, seeds_view(seeds)));
                }
                SourceResolution::Resolved(seeds)
            }
        }
        SourceEndpoint::CapabilityResult { cap_id, port, path } => {
            let mut seeds: Vec<Seed> = Vec::new();
            let mut last_valid_root: Option<usize> = None;
            let ghost mut origin: Seq<int> = Seq::empty();
            let mut i = 0;
            while i < places.ports.len()
                invariant
                    match endpoint {
                        SourceEndpoint::CapabilityResult {
                            cap_id: ep_cap,
                            port: ep_port,
                            path: ep_path,
                        } => ep_cap == *cap_id && ep_port == *port && ep_path@ == path@,
                        _ => false,
                    },
                    i <= places.ports.len(),
                    origin.len() == seeds@.len(),
                    match last_valid_root {
                        Some(r) => walk_is_ok(walk_type_path_spec(types, r, path@))
                            && exists|end_ty: int| valid_type_path_spec(types, r as int, path@, end_ty),
                        None => true,
                    },
                    forall|a: int, b: int|
                        0 <= a < b < origin.len() ==> #[trigger] origin[a] < #[trigger] origin[b],
                    forall|k: int|
                        0 <= k < i
                            && (#[trigger] places.ports@[k]).cap_id == *cap_id
                            && places.ports@[k].port == *port ==> {
                            let entry = places.ports@[k];
                            is_source_role(port_role_spec(entry.kind, entry.port))
                                && (path@.len() == 0 || (
                                    port_role_spec(entry.kind, entry.port) == PortRole::Source { fields: true }
                                        && walk_is_ok(walk_type_path_spec(types, entry.root_ty, path@))
                                        && exists|end_ty: int| valid_type_path_spec(types, entry.root_ty as int, path@, end_ty)
                                ))
                                && exists|j: int| 0 <= j < origin.len() && #[trigger] origin[j] == k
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
                                    proof {
                                        assert(places.ports@[i as int].cap_id == *cap_id);
                                        assert(places.ports@[i as int].port == *port);
                                        assert(port_entry_invalid_for_source(
                                            types,
                                            places.ports@[i as int],
                                            path@,
                                        ));
                                    }
                                    return SourceResolution::Rejected;
                                }
                                let already_valid = match last_valid_root {
                                    Some(r) => r == entry.root_ty,
                                    None => false,
                                };
                                if !already_valid {
                                    match walk_type_path(types, entry.root_ty, path) {
                                        WalkResult::Ok(_) => {
                                            last_valid_root = Some(entry.root_ty);
                                        }
                                        WalkResult::Err(_) => {
                                            proof {
                                                assert(places.ports@[i as int].cap_id == *cap_id);
                                                assert(places.ports@[i as int].port == *port);
                                                assert(port_entry_invalid_for_source(
                                                    types,
                                                    places.ports@[i as int],
                                                    path@,
                                                ));
                                            }
                                            return SourceResolution::Rejected;
                                        }
                                    }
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
                                assert forall|a: int, b: int| 0 <= a < b < origin.len() implies
                                    #[trigger] origin[a] < #[trigger] origin[b] by {
                                    if b < old_origin.len() {
                                        assert(origin[a] == old_origin[a]
                                            && origin[b] == old_origin[b]);
                                    } else {
                                        assert(origin[a] == old_origin[a]);
                                        assert(old_origin[a] < i);
                                        assert(origin[b] == i as int);
                                    }
                                }
                                assert forall|k: int|
                                    0 <= k < i + 1
                                        && (#[trigger] places.ports@[k]).cap_id == *cap_id
                                        && places.ports@[k].port == *port implies {
                                    let ent = places.ports@[k];
                                    is_source_role(port_role_spec(ent.kind, ent.port))
                                        && (path@.len() == 0 || (
                                            port_role_spec(ent.kind, ent.port) == PortRole::Source { fields: true }
                                                && walk_is_ok(walk_type_path_spec(types, ent.root_ty, path@))
                                                && exists|end_ty: int| valid_type_path_spec(types, ent.root_ty as int, path@, end_ty)
                                        ))
                                        && exists|j: int|
                                            0 <= j < origin.len() && #[trigger] origin[j] == k
                                } by {
                                    if k < i {
                                        let j = choose|j: int|
                                            0 <= j < old_origin.len()
                                                && #[trigger] old_origin[j] == k;
                                        assert(origin[j] == old_origin[j]);
                                    } else {
                                        let j = old_origin.len() as int;
                                        assert(origin[j] == i as int);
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
                        _ => {
                            proof {
                                assert(places.ports@[i as int].cap_id == *cap_id);
                                assert(places.ports@[i as int].port == *port);
                                assert(port_entry_invalid_for_source(
                                    types,
                                    places.ports@[i as int],
                                    path@,
                                ));
                            }
                            return SourceResolution::Rejected;
                        }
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
                            let j = choose|j: int|
                                0 <= j < origin.len() && #[trigger] origin[j] == k;
                            assert(j < origin.len());
                        }
                    }
                }
                SourceResolution::Unseen
            } else {
                proof {
                    assert(0 <= origin[0] < places.ports@.len());
                    assert(places.ports@[origin[0]].cap_id == *cap_id
                        && places.ports@[origin[0]].port == *port);
                    assert(!source_unseen_spec(places, endpoint));
                    assert(!source_rejected_spec(places, types, endpoint));
                    assert forall|k: int|
                        0 <= k < places.ports@.len()
                            && (#[trigger] places.ports@[k]).cap_id == *cap_id
                            && places.ports@[k].port == *port implies {
                        let entry = places.ports@[k];
                        is_source_role(port_role_spec(entry.kind, entry.port))
                            && (path@.len() == 0 || (
                                port_role_spec(entry.kind, entry.port) == PortRole::Source { fields: true }
                                    && walk_is_ok(walk_type_path_spec(types, entry.root_ty, path@))
                                    && exists|end_ty: int| valid_type_path_spec(types, entry.root_ty as int, path@, end_ty)
                            ))
                            && exists|j: int|
                                0 <= j < seeds_view(seeds).len()
                                    && #[trigger] seeds_view(seeds)[j] == (entry.node as int, path@)
                    } by {
                        let j = choose|j: int| 0 <= j < origin.len() && #[trigger] origin[j] == k;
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
                    assert forall|j: int| 0 <= j < seeds_view(seeds).len() implies 0
                        <= #[trigger] origin[j] < places.ports@.len()
                        && places.ports@[origin[j]].cap_id == *cap_id
                        && places.ports@[origin[j]].port == *port
                        && seeds_view(seeds)[j] == (
                            places.ports@[origin[j]].node as int,
                            path@,
                        ) by {
                        assert(seeds_view(seeds)[j] == seeds@[j]@);
                    }
                    assert(source_seeds_bijection(places, endpoint, seeds_view(seeds)));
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
            SinkResolution::Resolved(probes) => probes@.len() > 0
                && !sink_unseen_spec(places, endpoint)
                && !sink_rejected_spec(places, types, endpoint)
                && sink_probes_complete(places, types, endpoint, probes_view(probes))
                && sink_probes_bijection(places, endpoint, probes_view(probes)),
            SinkResolution::Unseen => sink_unseen_spec(places, endpoint)
                && !sink_rejected_spec(places, types, endpoint),
            SinkResolution::Rejected => sink_rejected_spec(places, types, endpoint),
        },
{
    match endpoint {
        SinkEndpoint::CapabilityArgument { cap_id, path } => {
            let mut probes: Vec<SinkProbe> = Vec::new();
            let mut last_valid_root: Option<usize> = None;
            let ghost mut origin: Seq<int> = Seq::empty();
            let mut i = 0;
            while i < places.requests.len()
                invariant
                    match endpoint {
                        SinkEndpoint::CapabilityArgument {
                            cap_id: ep_cap,
                            path: ep_path,
                        } => ep_cap == *cap_id && ep_path@ == path@,
                        _ => false,
                    },
                    i <= places.requests.len(),
                    origin.len() == probes@.len(),
                    match last_valid_root {
                        Some(r) => walk_is_ok(walk_type_path_spec(types, r, path@))
                            && exists|end_ty: int| valid_type_path_spec(types, r as int, path@, end_ty),
                        None => true,
                    },
                    forall|a: int, b: int|
                        0 <= a < b < origin.len() ==> #[trigger] origin[a] < #[trigger] origin[b],
                    forall|k: int|
                        0 <= k < i && (#[trigger] places.requests@[k]).cap_id == *cap_id ==> {
                            let entry = places.requests@[k];
                            is_sink_role(port_role_spec(entry.kind, LifecyclePort::Request))
                                && (path@.len() == 0 || (
                                    walk_is_ok(walk_type_path_spec(types, entry.root_ty, path@))
                                        && exists|end_ty: int| valid_type_path_spec(
                                            types,
                                            entry.root_ty as int,
                                            path@,
                                            end_ty,
                                        )
                                ))
                                && exists|j: int| 0 <= j < origin.len() && #[trigger] origin[j] == k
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
                                let already_valid = match last_valid_root {
                                    Some(r) => r == entry.root_ty,
                                    None => false,
                                };
                                if !already_valid {
                                    match walk_type_path(types, entry.root_ty, path) {
                                        WalkResult::Ok(_) => {
                                            last_valid_root = Some(entry.root_ty);
                                        }
                                        WalkResult::Err(_) => {
                                            proof {
                                                assert(places.requests@[i as int].cap_id == *cap_id);
                                                assert(request_entry_invalid_for_sink(
                                                    types,
                                                    places.requests@[i as int],
                                                    path@,
                                                ));
                                            }
                                            return SinkResolution::Rejected;
                                        }
                                    }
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
                                assert forall|a: int, b: int| 0 <= a < b < origin.len() implies
                                    #[trigger] origin[a] < #[trigger] origin[b] by {
                                    if b < old_origin.len() {
                                        assert(origin[a] == old_origin[a]
                                            && origin[b] == old_origin[b]);
                                    } else {
                                        assert(origin[a] == old_origin[a]);
                                        assert(old_origin[a] < i);
                                        assert(origin[b] == i as int);
                                    }
                                }
                                assert forall|k: int|
                                    0 <= k < i + 1 && (#[trigger] places.requests@[k]).cap_id == *cap_id
                                    implies {
                                        let ent = places.requests@[k];
                                        is_sink_role(port_role_spec(ent.kind, LifecyclePort::Request))
                                            && (path@.len() == 0 || (
                                                walk_is_ok(walk_type_path_spec(types, ent.root_ty, path@))
                                                    && exists|end_ty: int| valid_type_path_spec(
                                                        types,
                                                        ent.root_ty as int,
                                                        path@,
                                                        end_ty,
                                                    )
                                            ))
                                            && exists|j: int|
                                                0 <= j < origin.len() && #[trigger] origin[j] == k
                                    } by {
                                    if k < i {
                                        let j = choose|j: int|
                                            0 <= j < old_origin.len()
                                                && #[trigger] old_origin[j] == k;
                                        assert(origin[j] == old_origin[j]);
                                    } else {
                                        let j = old_origin.len() as int;
                                        assert(origin[j] == i as int);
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
                        _ => {
                            proof {
                                assert(places.requests@[i as int].cap_id == *cap_id);
                                assert(request_entry_invalid_for_sink(
                                    types,
                                    places.requests@[i as int],
                                    path@,
                                ));
                            }
                            return SinkResolution::Rejected;
                        }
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
                            let j = choose|j: int|
                                0 <= j < origin.len() && #[trigger] origin[j] == k;
                            assert(j < origin.len());
                        }
                    }
                }
                SinkResolution::Unseen
            } else {
                proof {
                    assert(0 <= origin[0] < places.requests@.len());
                    assert(places.requests@[origin[0]].cap_id == *cap_id);
                    assert(!sink_unseen_spec(places, endpoint));
                    assert(!sink_rejected_spec(places, types, endpoint));
                    assert forall|k: int|
                        0 <= k < places.requests@.len()
                            && (#[trigger] places.requests@[k]).cap_id == *cap_id implies {
                        let entry = places.requests@[k];
                        is_sink_role(port_role_spec(entry.kind, LifecyclePort::Request))
                            && (path@.len() == 0 || (
                                walk_is_ok(walk_type_path_spec(types, entry.root_ty, path@))
                                    && exists|end_ty: int| valid_type_path_spec(
                                        types,
                                        entry.root_ty as int,
                                        path@,
                                        end_ty,
                                    )
                            ))
                            && exists|j: int|
                                0 <= j < probes_view(probes).len()
                                    && #[trigger] probes_view(probes)[j] == (
                                        entry.node as int,
                                        path@,
                                    )
                    } by {
                        let j = choose|j: int| 0 <= j < origin.len() && #[trigger] origin[j] == k;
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
                    assert forall|j: int| 0 <= j < probes_view(probes).len() implies 0
                        <= #[trigger] origin[j] < places.requests@.len()
                        && places.requests@[origin[j]].cap_id == *cap_id
                        && probes_view(probes)[j] == (
                            places.requests@[origin[j]].node as int,
                            path@,
                        ) by {
                        assert(probes_view(probes)[j] == probes@[j]@);
                    }
                    assert(sink_probes_bijection(places, endpoint, probes_view(probes)));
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
                    forall|a: int, b: int|
                        0 <= a < b < origin.len() ==> #[trigger] origin[a] < #[trigger] origin[b],
                    forall|k: int|
                        0 <= k < i && (#[trigger] places.effects@[k]).effect_id == *effect_id
                            ==> exists|j: int| 0 <= j < origin.len() && #[trigger] origin[j] == k,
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
                        assert forall|a: int, b: int| 0 <= a < b < origin.len() implies
                            #[trigger] origin[a] < #[trigger] origin[b] by {
                            if b < old_origin.len() {
                                assert(origin[a] == old_origin[a] && origin[b] == old_origin[b]);
                            } else {
                                assert(origin[a] == old_origin[a]);
                                assert(old_origin[a] < i);
                                assert(origin[b] == i as int);
                            }
                        }
                        assert forall|k: int|
                            0 <= k < i + 1 && (#[trigger] places.effects@[k]).effect_id == *effect_id
                            implies exists|j: int|
                                0 <= j < origin.len() && #[trigger] origin[j] == k by {
                            if k < i {
                                let j = choose|j: int|
                                    0 <= j < old_origin.len() && #[trigger] old_origin[j] == k;
                                assert(origin[j] == old_origin[j]);
                            } else {
                                let j = old_origin.len() as int;
                                assert(origin[j] == i as int);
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
                            let j = choose|j: int|
                                0 <= j < origin.len() && #[trigger] origin[j] == k;
                            assert(j < origin.len());
                        }
                    }
                }
                SinkResolution::Unseen
            } else {
                proof {
                    assert(0 <= origin[0] < places.effects@.len());
                    assert(places.effects@[origin[0]].effect_id == *effect_id);
                    assert(!sink_unseen_spec(places, endpoint));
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
                        let j = choose|j: int| 0 <= j < origin.len() && #[trigger] origin[j] == k;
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
                    assert forall|j: int| 0 <= j < probes_view(probes).len() implies 0
                        <= #[trigger] origin[j] < places.effects@.len()
                        && places.effects@[origin[j]].effect_id == *effect_id
                        && probes_view(probes)[j] == (
                            places.effects@[origin[j]].node as int,
                            Seq::<Segment>::empty(),
                        ) by {
                        assert(probes_view(probes)[j] == probes@[j]@);
                    }
                    assert(sink_probes_bijection(places, endpoint, probes_view(probes)));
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
