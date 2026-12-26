//! AI-05 (B06 store-write relay & B07 invalidation relay with zero reverse
//! channel) and AI-06 (broker-to-flow-graph relay soundness bridge).
use crate::host_ops::{app_pref_grant_equal, AppPrefGrant};
use vstd::prelude::*;

verus! {

/// Relay edge kind constants for AI-06 flow-graph bridge.
pub const RELAY_KIND_STORE: u8 = 0;
pub const RELAY_KIND_INVALIDATION: u8 = 1;
pub const RELAY_KIND_APP_PREF: u8 = 2;

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct StoreWriteGrant {
    pub writer_actor: usize,
    pub cap_id: usize,
    pub store_id: usize,
    pub field_id: usize,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct StoreReadGrant {
    pub reader_actor: usize,
    pub store_id: usize,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct InvalidationEdge {
    pub writer_actor: usize,
    pub op_id: usize,
    pub when_tag: usize,
    pub reader_actor: usize,
    pub query_id: usize,
    pub late_allowed: bool,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct RelayEdge {
    pub kind: u8,
    pub writer_actor: usize,
    pub reader_actor: usize,
    pub channel_id: usize,
    pub sub_id: usize,
}

pub open spec fn strictly_increasing(s: Seq<usize>) -> bool {
    forall|i: int, j: int| 0 <= i < j < s.len() ==> s[i] < s[j]
}

pub open spec fn exists_approved_read(
    approved_reads: Seq<StoreReadGrant>,
    reader_actor: usize,
    store_id: usize,
) -> bool {
    exists|k: int|
        0 <= k < approved_reads.len()
            && (#[trigger] approved_reads[k]).reader_actor == reader_actor
            && approved_reads[k].store_id == store_id
}

pub open spec fn expected_recipients_prefix(
    limit: nat,
    live_actors: Seq<bool>,
    approved_reads: Seq<StoreReadGrant>,
    store_id: usize,
) -> Seq<usize>
    decreases limit,
{
    if limit == 0 {
        Seq::empty()
    } else {
        let r = (limit - 1) as usize;
        let prev = expected_recipients_prefix(
            (limit - 1) as nat,
            live_actors,
            approved_reads,
            store_id,
        );
        if limit - 1 < live_actors.len()
            && live_actors[(limit - 1) as int]
            && exists_approved_read(approved_reads, r, store_id)
        {
            prev.push(r)
        } else {
            prev
        }
    }
}

/// Pure recipient-routing specification depending strictly on
/// `(actor_count, live_actors, approved_reads, store_id)` — never on any
/// reader's private state.
pub open spec fn expected_recipients(
    actor_count: usize,
    live_actors: Seq<bool>,
    approved_reads: Seq<StoreReadGrant>,
    store_id: usize,
) -> Seq<usize> {
    expected_recipients_prefix(actor_count as nat, live_actors, approved_reads, store_id)
}

/// Pure recipient-routing specification parameterized by reader private state
/// to express signature-level independence of `expected_recipients` from
/// reader private state.
pub open spec fn route_store_write_recipients_spec(
    actor_count: usize,
    live_actors: Seq<bool>,
    approved_reads: Seq<StoreReadGrant>,
    store_id: usize,
    reader_private: Seq<u8>,
) -> Seq<usize> {
    let _ = reader_private;
    expected_recipients(actor_count, live_actors, approved_reads, store_id)
}

/// Pure specification of the writer-visible sequence-number outcome of
/// `RelayRouter::route_store_write`: returns `Some((old_seq + 1) as usize)`
/// iff the store write is admitted and `None` otherwise. Accepts
/// `approved_reads` and `reader_private` explicitly so non-dependence on
/// reader grants, reader liveness (`r != write.writer_actor`), and reader
/// private state can be stated and proved directly.
pub open spec fn route_store_write_seq_spec(
    actor_count: usize,
    live_actors: Seq<bool>,
    declared_writes: Seq<StoreWriteGrant>,
    approved_writes: Seq<StoreWriteGrant>,
    approved_reads: Seq<StoreReadGrant>,
    write: StoreWriteGrant,
    declared_slot: usize,
    approved_slot: usize,
    old_seq: usize,
    old_passes: usize,
    max_passes: usize,
    reader_private: Seq<u8>,
) -> Option<usize> {
    let _ = approved_reads;
    let _ = reader_private;
    if live_actors.len() == actor_count
        && write.writer_actor < actor_count
        && live_actors[write.writer_actor as int]
        && declared_slot < declared_writes.len()
        && declared_writes[declared_slot as int] == write
        && approved_slot < approved_writes.len()
        && approved_writes[approved_slot as int] == write
        && old_passes < max_passes
        && old_seq < usize::MAX
    {
        Some((old_seq + 1) as usize)
    } else {
        None
    }
}

/// Exact admission predicate for an atomic B06 store-write batch:
/// non-empty, fits within remaining per-drain pass budget and monotonic
/// `relay_seq` ceiling without wrapping, valid `live_actors` length, live
/// writer actor, uniform `writer_actor` across all writes in the batch, and
/// dual-grant match (`declared_writes` and `approved_writes`) for every write.
pub open spec fn store_write_batch_admitted(
    actor_count: usize,
    live_actors: Seq<bool>,
    declared_writes: Seq<StoreWriteGrant>,
    approved_writes: Seq<StoreWriteGrant>,
    writes: Seq<(StoreWriteGrant, usize, usize)>,
    old_seq: usize,
    old_passes: usize,
    max_passes: usize,
) -> bool {
    writes.len() > 0
        && old_passes <= max_passes
        && writes.len() <= max_passes - old_passes
        && writes.len() <= usize::MAX - old_seq
        && live_actors.len() == actor_count
        && writes[0].0.writer_actor < actor_count
        && live_actors[writes[0].0.writer_actor as int]
        && (forall|k: int|
            0 <= k < writes.len() ==> ((#[trigger] writes[k]).0.writer_actor
                == writes[0].0.writer_actor
                && writes[k].1 < declared_writes.len()
                && declared_writes[writes[k].1 as int] == writes[k].0
                && writes[k].2 < approved_writes.len()
                && approved_writes[writes[k].2 as int] == writes[k].0))
}

/// Pure specification of the writer-visible sequence-number outcome of
/// `RelayRouter::route_store_write_batch`: returns
/// `Some([old_seq + 1, ..., old_seq + writes.len()])` iff the entire batch is
/// admitted and `None` otherwise. Accepts `approved_reads` and
/// `reader_private` explicitly so non-dependence on reader grants, reader
/// liveness (`r != writes[0].0.writer_actor`), and reader private state can be
/// stated and proved directly.
pub open spec fn route_store_write_batch_seqs_spec(
    actor_count: usize,
    live_actors: Seq<bool>,
    declared_writes: Seq<StoreWriteGrant>,
    approved_writes: Seq<StoreWriteGrant>,
    approved_reads: Seq<StoreReadGrant>,
    writes: Seq<(StoreWriteGrant, usize, usize)>,
    old_seq: usize,
    old_passes: usize,
    max_passes: usize,
    reader_private: Seq<u8>,
) -> Option<Seq<usize>> {
    let _ = approved_reads;
    let _ = reader_private;
    if store_write_batch_admitted(
        actor_count,
        live_actors,
        declared_writes,
        approved_writes,
        writes,
        old_seq,
        old_passes,
        max_passes,
    ) {
        Some(Seq::new(writes.len(), |k: int| (old_seq + k + 1) as usize))
    } else {
        None
    }
}

pub open spec fn invalidation_edge_admitted(
    actor_count: usize,
    live_actors: Seq<bool>,
    approved_edges: Seq<InvalidationEdge>,
    writer_actor: usize,
    op_id: usize,
    when_tag: usize,
    is_late: bool,
    edge: InvalidationEdge,
) -> bool {
    edge.writer_actor == writer_actor
        && edge.op_id == op_id
        && edge.when_tag == when_tag
        && (!is_late || edge.late_allowed)
        && edge.reader_actor < actor_count
        && edge.reader_actor < live_actors.len()
        && live_actors[edge.reader_actor as int]
        && approved_edges.contains(edge)
}

pub open spec fn invalidation_edge_active(
    actor_count: usize,
    live_actors: Seq<bool>,
    declared_edges: Seq<InvalidationEdge>,
    approved_edges: Seq<InvalidationEdge>,
    writer_actor: usize,
    op_id: usize,
    when_tag: usize,
    is_late: bool,
    edge: InvalidationEdge,
) -> bool {
    declared_edges.contains(edge)
        && invalidation_edge_admitted(
            actor_count,
            live_actors,
            approved_edges,
            writer_actor,
            op_id,
            when_tag,
            is_late,
            edge,
        )
}

pub open spec fn invalidation_target_valid(
    actor_count: usize,
    live_actors: Seq<bool>,
    declared_edges: Seq<InvalidationEdge>,
    approved_edges: Seq<InvalidationEdge>,
    writer_actor: usize,
    op_id: usize,
    when_tag: usize,
    is_late: bool,
    target: (usize, usize),
) -> bool {
    exists|edge: InvalidationEdge|
        #[trigger] invalidation_edge_active(
            actor_count,
            live_actors,
            declared_edges,
            approved_edges,
            writer_actor,
            op_id,
            when_tag,
            is_late,
            edge,
        ) && target == (edge.reader_actor, edge.query_id)
}

pub open spec fn relay_edge_in_flow_graph(
    flow_graph_relays: Seq<RelayEdge>,
    edge: RelayEdge,
) -> bool {
    exists|j: int| 0 <= j < flow_graph_relays.len() && edge == #[trigger] flow_graph_relays[j]
}

fn store_write_grant_equal(a: &StoreWriteGrant, b: &StoreWriteGrant) -> (equal: bool)
    ensures
        equal == (*a == *b),
{
    a.writer_actor == b.writer_actor
        && a.cap_id == b.cap_id
        && a.store_id == b.store_id
        && a.field_id == b.field_id
}

fn has_approved_read(
    approved_reads: &Vec<StoreReadGrant>,
    reader_actor: usize,
    store_id: usize,
) -> (found: bool)
    ensures
        found == exists_approved_read(approved_reads@, reader_actor, store_id),
{
    let mut k: usize = 0;
    while k < approved_reads.len()
        invariant
            k <= approved_reads.len(),
            forall|m: int|
                0 <= m < k ==> !((#[trigger] approved_reads@[m]).reader_actor == reader_actor
                    && approved_reads@[m].store_id == store_id),
        decreases approved_reads.len() - k,
    {
        if approved_reads[k].reader_actor == reader_actor && approved_reads[k].store_id == store_id
        {
            return true;
        }
        k += 1;
    }
    false
}

fn collect_store_write_recipients(
    actor_count: usize,
    live_actors: &Vec<bool>,
    approved_reads: &Vec<StoreReadGrant>,
    store_id: usize,
) -> (recipients: Vec<usize>)
    requires
        live_actors@.len() == actor_count,
    ensures
        recipients@ == expected_recipients(actor_count, live_actors@, approved_reads@, store_id),
        strictly_increasing(recipients@),
        forall|r: usize|
            #![trigger recipients@.contains(r)]
            #![trigger live_actors@[r as int]]
            recipients@.contains(r) <==> (r < actor_count
                && live_actors@[r as int]
                && exists_approved_read(approved_reads@, r, store_id)),
{
    let mut recipients: Vec<usize> = Vec::new();
    let mut r: usize = 0;
    while r < actor_count
        invariant
            r <= actor_count,
            live_actors@.len() == actor_count,
            recipients@
                == expected_recipients_prefix(
                    r as nat,
                    live_actors@,
                    approved_reads@,
                    store_id,
                ),
            strictly_increasing(recipients@),
            forall|idx: int| 0 <= idx < recipients@.len() ==> recipients@[idx] < r,
            forall|a: usize|
                #![trigger recipients@.contains(a)]
                #![trigger live_actors@[a as int]]
                recipients@.contains(a) <==> (a < r
                    && live_actors@[a as int]
                    && exists_approved_read(approved_reads@, a, store_id)),
        decreases actor_count - r,
    {
        let ghost prev = recipients@;
        if live_actors[r] && has_approved_read(approved_reads, r, store_id) {
            recipients.push(r);
            proof {
                assert(recipients@ =~= prev.push(r));
                assert forall|a: usize|
                    #![trigger recipients@.contains(a)]
                    #![trigger live_actors@[a as int]]
                    recipients@.contains(a) <==> (a < r + 1
                        && live_actors@[a as int]
                        && exists_approved_read(approved_reads@, a, store_id)) by {
                    if a == r {
                        assert(recipients@[prev.len() as int] == r);
                    } else if recipients@.contains(a) {
                        let idx = choose|idx: int|
                            0 <= idx < recipients@.len() && recipients@[idx] == a;
                        assert(idx < prev.len());
                        assert(prev[idx] == a);
                    } else if a < r
                        && live_actors@[a as int]
                        && exists_approved_read(approved_reads@, a, store_id)
                    {
                        assert(prev.contains(a));
                        let idx = choose|idx: int| 0 <= idx < prev.len() && prev[idx] == a;
                        assert(recipients@[idx] == a);
                    }
                }
            }
        } else {
            proof {
                assert(recipients@ == prev);
            }
        }
        r += 1;
    }
    recipients
}

fn invalidation_edge_equal(a: &InvalidationEdge, b: &InvalidationEdge) -> (equal: bool)
    ensures
        equal == (*a == *b),
{
    a.writer_actor == b.writer_actor
        && a.op_id == b.op_id
        && a.when_tag == b.when_tag
        && a.reader_actor == b.reader_actor
        && a.query_id == b.query_id
        && a.late_allowed == b.late_allowed
}

fn contains_invalidation_edge(
    edges: &Vec<InvalidationEdge>,
    target: &InvalidationEdge,
) -> (found: bool)
    ensures
        found == edges@.contains(*target),
{
    let mut k: usize = 0;
    while k < edges.len()
        invariant
            k <= edges.len(),
            forall|m: int| 0 <= m < k ==> #[trigger] edges@[m] != *target,
        decreases edges.len() - k,
    {
        if invalidation_edge_equal(&edges[k], target) {
            proof {
                assert(edges@[k as int] == *target);
            }
            return true;
        }
        k += 1;
    }
    false
}

/// Bounded monotonic relay router for B06 store writes and B07 invalidations.
pub struct RelayRouter {
    relay_seq: usize,
    relay_passes: usize,
    max_relay_passes: usize,
}

impl RelayRouter {
    pub closed spec fn relay_seq_view(&self) -> usize {
        self.relay_seq
    }

    pub closed spec fn relay_passes_view(&self) -> usize {
        self.relay_passes
    }

    pub closed spec fn max_relay_passes_view(&self) -> usize {
        self.max_relay_passes
    }

    pub open spec fn inv(&self) -> bool {
        self.relay_passes_view() <= self.max_relay_passes_view()
    }

    pub fn new(max_relay_passes: usize) -> (router: Self)
        ensures
            router.inv(),
            router.relay_seq_view() == 0,
            router.relay_passes_view() == 0,
            router.max_relay_passes_view() == max_relay_passes,
    {
        RelayRouter { relay_seq: 0, relay_passes: 0, max_relay_passes }
    }

    pub fn relay_seq(&self) -> (seq: usize)
        ensures
            seq == self.relay_seq_view(),
    {
        self.relay_seq
    }

    pub fn relay_passes(&self) -> (passes: usize)
        ensures
            passes == self.relay_passes_view(),
    {
        self.relay_passes
    }

    pub fn max_relay_passes(&self) -> (limit: usize)
        ensures
            limit == self.max_relay_passes_view(),
    {
        self.max_relay_passes
    }

    /// Resets the per-drain pass counter to zero while preserving the lifetime
    /// monotonic `relay_seq` counter and `max_relay_passes` bound.
    pub fn reset_drain_passes(&mut self)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).relay_passes_view() == 0,
            final(self).relay_seq_view() == old(self).relay_seq_view(),
            final(self).max_relay_passes_view() == old(self).max_relay_passes_view(),
    {
        self.relay_passes = 0;
    }

    /// B06: Routes a dual-approved store write from a live writer to every live
    /// actor with an approved read grant on `write.store_id`, in strictly
    /// increasing actor-index order.
    #[allow(clippy::too_many_arguments)]
    pub fn route_store_write(
        &mut self,
        actor_count: usize,
        live_actors: &Vec<bool>,
        declared_writes: &Vec<StoreWriteGrant>,
        approved_writes: &Vec<StoreWriteGrant>,
        approved_reads: &Vec<StoreReadGrant>,
        write: &StoreWriteGrant,
        declared_slot: usize,
        approved_slot: usize,
    ) -> (out: Option<(usize, Vec<usize>)>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).max_relay_passes_view() == old(self).max_relay_passes_view(),
            match out {
                Some((seq_num, recipients)) => live_actors@.len() == actor_count
                    && write.writer_actor < actor_count
                    && live_actors@[write.writer_actor as int]
                    && declared_slot < declared_writes@.len()
                    && declared_writes@[declared_slot as int] == *write
                    && approved_slot < approved_writes@.len()
                    && approved_writes@[approved_slot as int] == *write
                    && old(self).relay_passes_view() < old(self).max_relay_passes_view()
                    && old(self).relay_seq_view() < usize::MAX
                    && final(self).relay_seq_view() == old(self).relay_seq_view() + 1
                    && final(self).relay_passes_view() == old(self).relay_passes_view() + 1
                    && seq_num == final(self).relay_seq_view()
                    && recipients@
                        == expected_recipients(
                            actor_count,
                            live_actors@,
                            approved_reads@,
                            write.store_id,
                        )
                    && strictly_increasing(recipients@)
                    && (forall|r: usize|
                        #![trigger recipients@.contains(r)]
                        #![trigger live_actors@[r as int]]
                        recipients@.contains(r) <==> (r < actor_count
                            && live_actors@[r as int]
                            && exists_approved_read(approved_reads@, r, write.store_id))),
                None => !(live_actors@.len() == actor_count
                    && write.writer_actor < actor_count
                    && live_actors@[write.writer_actor as int]
                    && declared_slot < declared_writes@.len()
                    && declared_writes@[declared_slot as int] == *write
                    && approved_slot < approved_writes@.len()
                    && approved_writes@[approved_slot as int] == *write
                    && old(self).relay_passes_view() < old(self).max_relay_passes_view()
                    && old(self).relay_seq_view() < usize::MAX)
                    && final(self).relay_seq_view() == old(self).relay_seq_view()
                    && final(self).relay_passes_view() == old(self).relay_passes_view(),
            },
            forall|reader_private: Seq<u8>|
                match out {
                    Some((seq_num, _)) => Some(seq_num),
                    None => None,
                } == #[trigger] route_store_write_seq_spec(
                    actor_count,
                    live_actors@,
                    declared_writes@,
                    approved_writes@,
                    approved_reads@,
                    *write,
                    declared_slot,
                    approved_slot,
                    old(self).relay_seq_view(),
                    old(self).relay_passes_view(),
                    old(self).max_relay_passes_view(),
                    reader_private,
                ),
    {
        if live_actors.len() != actor_count
            || write.writer_actor >= actor_count
            || !live_actors[write.writer_actor]
            || declared_slot >= declared_writes.len()
            || approved_slot >= approved_writes.len()
            || !store_write_grant_equal(&declared_writes[declared_slot], write)
            || !store_write_grant_equal(&approved_writes[approved_slot], write)
            || self.relay_passes >= self.max_relay_passes
            || self.relay_seq == usize::MAX
        {
            return None;
        }
        self.relay_seq += 1;
        self.relay_passes += 1;
        let seq_num = self.relay_seq;

        let mut recipients: Vec<usize> = Vec::new();
        let mut r: usize = 0;
        while r < actor_count
            invariant
                r <= actor_count,
                live_actors@.len() == actor_count,
                recipients@
                    == expected_recipients_prefix(
                        r as nat,
                        live_actors@,
                        approved_reads@,
                        write.store_id,
                    ),
                strictly_increasing(recipients@),
                forall|idx: int| 0 <= idx < recipients@.len() ==> recipients@[idx] < r,
                forall|a: usize|
                    #![trigger recipients@.contains(a)]
                    #![trigger live_actors@[a as int]]
                    recipients@.contains(a) <==> (a < r
                        && live_actors@[a as int]
                        && exists_approved_read(approved_reads@, a, write.store_id)),
            decreases actor_count - r,
        {
            let ghost prev = recipients@;
            if live_actors[r] && has_approved_read(approved_reads, r, write.store_id) {
                recipients.push(r);
                proof {
                    assert(recipients@ =~= prev.push(r));
                    assert forall|a: usize|
                        #![trigger recipients@.contains(a)]
                        #![trigger live_actors@[a as int]]
                        recipients@.contains(a) <==> (a < r + 1
                            && live_actors@[a as int]
                            && exists_approved_read(approved_reads@, a, write.store_id)) by {
                        if a == r {
                            assert(recipients@[prev.len() as int] == r);
                        } else if recipients@.contains(a) {
                            let idx = choose|idx: int|
                                0 <= idx < recipients@.len() && recipients@[idx] == a;
                            assert(idx < prev.len());
                            assert(prev[idx] == a);
                        } else if a < r
                            && live_actors@[a as int]
                            && exists_approved_read(approved_reads@, a, write.store_id)
                        {
                            assert(prev.contains(a));
                            let idx = choose|idx: int| 0 <= idx < prev.len() && prev[idx] == a;
                            assert(recipients@[idx] == a);
                        }
                    }
                }
            } else {
                proof {
                    assert(recipients@ == prev);
                }
            }
            r += 1;
        }
        Some((seq_num, recipients))
    }

    /// B06 Atomic Batch: Routes a non-empty transaction of dual-approved store
    /// writes from a single live writer to every live actor with an approved
    /// read grant on each write's `store_id`, in strictly increasing
    /// actor-index order.
    ///
    /// Performs full zero-mutation preflight before advancing `relay_seq` or
    /// `relay_passes`, so any rejection consumes zero broker state.
    #[allow(clippy::too_many_arguments)]
    pub fn route_store_write_batch(
        &mut self,
        actor_count: usize,
        live_actors: &Vec<bool>,
        declared_writes: &Vec<StoreWriteGrant>,
        approved_writes: &Vec<StoreWriteGrant>,
        approved_reads: &Vec<StoreReadGrant>,
        writes: &Vec<(StoreWriteGrant, usize, usize)>,
    ) -> (out: Option<Vec<(usize, Vec<usize>)>>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).max_relay_passes_view() == old(self).max_relay_passes_view(),
            match out {
                Some(routed) => store_write_batch_admitted(
                    actor_count,
                    live_actors@,
                    declared_writes@,
                    approved_writes@,
                    writes@,
                    old(self).relay_seq_view(),
                    old(self).relay_passes_view(),
                    old(self).max_relay_passes_view(),
                )
                    && final(self).relay_seq_view() == old(self).relay_seq_view() + writes@.len()
                    && final(self).relay_passes_view()
                        == old(self).relay_passes_view() + writes@.len()
                    && routed@.len() == writes@.len()
                    && (forall|k: int|
                        0 <= k < routed@.len() ==> ((#[trigger] routed@[k]).0
                            == old(self).relay_seq_view() + k + 1
                            && routed@[k].1@ == expected_recipients(
                                actor_count,
                                live_actors@,
                                approved_reads@,
                                writes@[k].0.store_id,
                            )
                            && strictly_increasing(routed@[k].1@)
                            && (forall|r: usize|
                                #![trigger routed@[k].1@.contains(r)]
                                #![trigger live_actors@[r as int]]
                                routed@[k].1@.contains(r) <==> (r < actor_count
                                    && live_actors@[r as int]
                                    && exists_approved_read(
                                        approved_reads@,
                                        r,
                                        writes@[k].0.store_id,
                                    )))))
                    && (forall|i: int, j: int|
                        0 <= i < j < routed@.len() ==> (#[trigger] routed@[i]).0
                            < (#[trigger] routed@[j]).0),
                None => !store_write_batch_admitted(
                    actor_count,
                    live_actors@,
                    declared_writes@,
                    approved_writes@,
                    writes@,
                    old(self).relay_seq_view(),
                    old(self).relay_passes_view(),
                    old(self).max_relay_passes_view(),
                )
                    && final(self).relay_seq_view() == old(self).relay_seq_view()
                    && final(self).relay_passes_view() == old(self).relay_passes_view(),
            },
            forall|reader_private: Seq<u8>|
                match out {
                    Some(routed) => Some(Seq::new(routed@.len(), |k: int| routed@[k].0)),
                    None => None,
                } == #[trigger] route_store_write_batch_seqs_spec(
                    actor_count,
                    live_actors@,
                    declared_writes@,
                    approved_writes@,
                    approved_reads@,
                    writes@,
                    old(self).relay_seq_view(),
                    old(self).relay_passes_view(),
                    old(self).max_relay_passes_view(),
                    reader_private,
                ),
    {
        let batch_len = writes.len();
        if batch_len == 0
            || batch_len > self.max_relay_passes - self.relay_passes
            || batch_len > usize::MAX - self.relay_seq
            || live_actors.len() != actor_count
        {
            return None;
        }
        let writer_actor = writes[0].0.writer_actor;
        if writer_actor >= actor_count || !live_actors[writer_actor] {
            return None;
        }

        // Zero-mutation preflight over every write in the batch.
        let mut k: usize = 0;
        while k < batch_len
            invariant
                batch_len == writes.len(),
                batch_len > 0,
                k <= batch_len,
                self.relay_seq == old(self).relay_seq,
                self.relay_passes == old(self).relay_passes,
                self.max_relay_passes == old(self).max_relay_passes,
                self.inv(),
                writer_actor == writes@[0].0.writer_actor,
                forall|m: int|
                    0 <= m < k ==> ((#[trigger] writes@[m]).0.writer_actor == writer_actor
                        && writes@[m].1 < declared_writes@.len()
                        && declared_writes@[writes@[m].1 as int] == writes@[m].0
                        && writes@[m].2 < approved_writes@.len()
                        && approved_writes@[writes@[m].2 as int] == writes@[m].0),
            decreases batch_len - k,
        {
            let (w, declared_slot, approved_slot) = writes[k];
            if w.writer_actor != writer_actor
                || declared_slot >= declared_writes.len()
                || approved_slot >= approved_writes.len()
                || !store_write_grant_equal(&declared_writes[declared_slot], &w)
                || !store_write_grant_equal(&approved_writes[approved_slot], &w)
            {
                proof {
                    assert(writes@[k as int] == (w, declared_slot, approved_slot));
                }
                return None;
            }
            k += 1;
        }

        // Atomic commit: preflight succeeded, advance monotonic counters once.
        let base_seq = self.relay_seq;
        self.relay_seq += batch_len;
        self.relay_passes += batch_len;

        let mut routed: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut i: usize = 0;
        while i < batch_len
            invariant
                batch_len == writes.len(),
                i <= batch_len,
                live_actors@.len() == actor_count,
                batch_len <= usize::MAX - base_seq,
                routed@.len() == i,
                forall|m: int|
                    0 <= m < i ==> ((#[trigger] routed@[m]).0 == base_seq + m + 1
                        && routed@[m].1@ == expected_recipients(
                            actor_count,
                            live_actors@,
                            approved_reads@,
                            writes@[m].0.store_id,
                        )
                        && strictly_increasing(routed@[m].1@)
                        && (forall|r: usize|
                            #![trigger routed@[m].1@.contains(r)]
                            #![trigger live_actors@[r as int]]
                            routed@[m].1@.contains(r) <==> (r < actor_count
                                && live_actors@[r as int]
                                && exists_approved_read(
                                    approved_reads@,
                                    r,
                                    writes@[m].0.store_id,
                                )))),
            decreases batch_len - i,
        {
            let ghost prev = routed@;
            let w = writes[i].0;
            let seq_num = base_seq + i + 1;
            let recipients = collect_store_write_recipients(
                actor_count,
                live_actors,
                approved_reads,
                w.store_id,
            );
            routed.push((seq_num, recipients));
            proof {
                assert(routed@[i as int].0 == seq_num);
                assert(routed@[i as int].1@ == expected_recipients(
                    actor_count,
                    live_actors@,
                    approved_reads@,
                    writes@[i as int].0.store_id,
                ));
                assert forall|m: int|
                    0 <= m < i + 1 implies ((#[trigger] routed@[m]).0 == base_seq + m + 1
                        && routed@[m].1@ == expected_recipients(
                            actor_count,
                            live_actors@,
                            approved_reads@,
                            writes@[m].0.store_id,
                        )
                        && strictly_increasing(routed@[m].1@)
                        && (forall|r: usize|
                            #![trigger routed@[m].1@.contains(r)]
                            #![trigger live_actors@[r as int]]
                            routed@[m].1@.contains(r) <==> (r < actor_count
                                && live_actors@[r as int]
                                && exists_approved_read(
                                    approved_reads@,
                                    r,
                                    writes@[m].0.store_id,
                                )))) by {
                    if m < i as int {
                        assert(routed@[m] == prev[m]);
                    }
                }
            }
            i += 1;
        }
        proof {
            let s1 = Seq::new(routed@.len(), |m: int| routed@[m].0);
            let s2 = Seq::new(writes@.len(), |m: int| (base_seq + m + 1) as usize);
            assert(s1 =~= s2);
        }
        Some(routed)
    }

    /// B07: Routes a query invalidation from a live writer to every
    /// `(reader_actor, query_id)` pair whose edge is present in both
    /// `declared_edges` and `approved_edges`, matches `(writer_actor, op_id, when_tag)`,
    /// respects `late_allowed` when `is_late` is true, and targets a live reader.
    #[allow(clippy::too_many_arguments)]
    pub fn route_invalidation(
        &mut self,
        actor_count: usize,
        live_actors: &Vec<bool>,
        declared_edges: &Vec<InvalidationEdge>,
        approved_edges: &Vec<InvalidationEdge>,
        writer_actor: usize,
        op_id: usize,
        when_tag: usize,
        is_late: bool,
    ) -> (out: Option<(usize, Vec<(usize, usize)>)>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).max_relay_passes_view() == old(self).max_relay_passes_view(),
            match out {
                Some((seq_num, targets)) => live_actors@.len() == actor_count
                    && writer_actor < actor_count
                    && live_actors@[writer_actor as int]
                    && old(self).relay_passes_view() < old(self).max_relay_passes_view()
                    && old(self).relay_seq_view() < usize::MAX
                    && final(self).relay_seq_view() == old(self).relay_seq_view() + 1
                    && final(self).relay_passes_view() == old(self).relay_passes_view() + 1
                    && seq_num == final(self).relay_seq_view()
                    && (forall|k: int|
                        0 <= k < targets@.len() ==> invalidation_target_valid(
                            actor_count,
                            live_actors@,
                            declared_edges@,
                            approved_edges@,
                            writer_actor,
                            op_id,
                            when_tag,
                            is_late,
                            #[trigger] targets@[k],
                        ))
                    && (forall|edge: InvalidationEdge|
                        #[trigger] invalidation_edge_active(
                            actor_count,
                            live_actors@,
                            declared_edges@,
                            approved_edges@,
                            writer_actor,
                            op_id,
                            when_tag,
                            is_late,
                            edge,
                        ) ==> targets@.contains((edge.reader_actor, edge.query_id))),
                None => !(live_actors@.len() == actor_count
                    && writer_actor < actor_count
                    && live_actors@[writer_actor as int]
                    && old(self).relay_passes_view() < old(self).max_relay_passes_view()
                    && old(self).relay_seq_view() < usize::MAX)
                    && final(self).relay_seq_view() == old(self).relay_seq_view()
                    && final(self).relay_passes_view() == old(self).relay_passes_view(),
            },
    {
        if live_actors.len() != actor_count
            || writer_actor >= actor_count
            || !live_actors[writer_actor]
            || self.relay_passes >= self.max_relay_passes
            || self.relay_seq == usize::MAX
        {
            return None;
        }
        self.relay_seq += 1;
        self.relay_passes += 1;
        let seq_num = self.relay_seq;

        let mut targets: Vec<(usize, usize)> = Vec::new();
        let mut i: usize = 0;
        while i < declared_edges.len()
            invariant
                i <= declared_edges.len(),
                live_actors@.len() == actor_count,
                forall|k: int|
                    0 <= k < targets@.len() ==> invalidation_target_valid(
                        actor_count,
                        live_actors@,
                        declared_edges@,
                        approved_edges@,
                        writer_actor,
                        op_id,
                        when_tag,
                        is_late,
                        #[trigger] targets@[k],
                    ),
                forall|m: int|
                    0 <= m < i && invalidation_edge_admitted(
                        actor_count,
                        live_actors@,
                        approved_edges@,
                        writer_actor,
                        op_id,
                        when_tag,
                        is_late,
                        #[trigger] declared_edges@[m],
                    ) ==> targets@.contains((
                        declared_edges@[m].reader_actor,
                        declared_edges@[m].query_id,
                    )),
            decreases declared_edges.len() - i,
        {
            let ghost prev = targets@;
            let edge = declared_edges[i];
            if edge.writer_actor == writer_actor
                && edge.op_id == op_id
                && edge.when_tag == when_tag
                && (!is_late || edge.late_allowed)
                && edge.reader_actor < actor_count
                && live_actors[edge.reader_actor]
                && contains_invalidation_edge(approved_edges, &edge)
            {
                targets.push((edge.reader_actor, edge.query_id));
                proof {
                    assert(declared_edges@[i as int] == edge);
                    assert(declared_edges@.contains(edge));
                    assert(invalidation_edge_active(
                        actor_count,
                        live_actors@,
                        declared_edges@,
                        approved_edges@,
                        writer_actor,
                        op_id,
                        when_tag,
                        is_late,
                        edge,
                    ));
                    assert(targets@[prev.len() as int] == (edge.reader_actor, edge.query_id));
                    assert(invalidation_target_valid(
                        actor_count,
                        live_actors@,
                        declared_edges@,
                        approved_edges@,
                        writer_actor,
                        op_id,
                        when_tag,
                        is_late,
                        targets@[prev.len() as int],
                    ));
                    assert forall|k: int| 0 <= k < targets@.len() implies invalidation_target_valid(
                        actor_count,
                        live_actors@,
                        declared_edges@,
                        approved_edges@,
                        writer_actor,
                        op_id,
                        when_tag,
                        is_late,
                        #[trigger] targets@[k],
                    ) by {
                        if k < prev.len() {
                            assert(targets@[k] == prev[k]);
                        } else {
                            assert(k == prev.len());
                        }
                    }
                    assert forall|m: int|
                        0 <= m < i + 1 && invalidation_edge_admitted(
                            actor_count,
                            live_actors@,
                            approved_edges@,
                            writer_actor,
                            op_id,
                            when_tag,
                            is_late,
                            #[trigger] declared_edges@[m],
                        ) implies targets@.contains((
                            declared_edges@[m].reader_actor,
                            declared_edges@[m].query_id,
                        )) by {
                        if m < i as int {
                            let idx = choose|idx: int|
                                0 <= idx < prev.len()
                                    && prev[idx] == (
                                        declared_edges@[m].reader_actor,
                                        declared_edges@[m].query_id,
                                    );
                            assert(targets@[idx] == prev[idx]);
                        }
                    }
                }
            }
            i += 1;
        }
        proof {
            assert forall|edge: InvalidationEdge|
                #[trigger] invalidation_edge_active(
                    actor_count,
                    live_actors@,
                    declared_edges@,
                    approved_edges@,
                    writer_actor,
                    op_id,
                    when_tag,
                    is_late,
                    edge,
                ) implies targets@.contains((edge.reader_actor, edge.query_id)) by {
                let m = choose|m: int|
                    0 <= m < declared_edges@.len() && declared_edges@[m] == edge;
                assert(invalidation_edge_admitted(
                    actor_count,
                    live_actors@,
                    approved_edges@,
                    writer_actor,
                    op_id,
                    when_tag,
                    is_late,
                    declared_edges@[m],
                ));
            }
        }
        Some((seq_num, targets))
    }
}

/// Zero reverse-channel proof for B06 store writes:
/// (a) Signature-based non-dependence of recipient routing: `expected_recipients`
///     is completely determined by `(actor_count, live_actors, approved_reads, write.store_id)`
///     and is invariant under arbitrary changes to reader private state.
/// (b) Writer-visible outcome non-interference: `route_store_write_seq_spec`
///     (which equals the `Option<usize>` sequence-number outcome of
///     `RelayRouter::route_store_write`, yielding `Some(old_seq + 1)` when
///     admitted and `None` otherwise) is invariant under arbitrary changes to
///     `approved_reads`, reader liveness for all `r != write.writer_actor`,
///     and reader private state.
pub proof fn store_write_zero_reverse_channel(
    actor_count: usize,
    live_actors_a: Seq<bool>,
    live_actors_b: Seq<bool>,
    declared_writes: Seq<StoreWriteGrant>,
    approved_writes: Seq<StoreWriteGrant>,
    approved_reads_a: Seq<StoreReadGrant>,
    approved_reads_b: Seq<StoreReadGrant>,
    write: StoreWriteGrant,
    declared_slot: usize,
    approved_slot: usize,
    old_seq: usize,
    old_passes: usize,
    max_passes: usize,
    reader_private_a: Seq<u8>,
    reader_private_b: Seq<u8>,
)
    requires
        live_actors_a.len() == live_actors_b.len(),
        write.writer_actor < live_actors_a.len()
            ==> live_actors_a[write.writer_actor as int] == live_actors_b[write.writer_actor as int],
    ensures
        route_store_write_recipients_spec(
            actor_count,
            live_actors_a,
            approved_reads_a,
            write.store_id,
            reader_private_a,
        ) == expected_recipients(actor_count, live_actors_a, approved_reads_a, write.store_id),
        route_store_write_recipients_spec(
            actor_count,
            live_actors_a,
            approved_reads_a,
            write.store_id,
            reader_private_a,
        ) == route_store_write_recipients_spec(
            actor_count,
            live_actors_a,
            approved_reads_a,
            write.store_id,
            reader_private_b,
        ),
        route_store_write_seq_spec(
            actor_count,
            live_actors_a,
            declared_writes,
            approved_writes,
            approved_reads_a,
            write,
            declared_slot,
            approved_slot,
            old_seq,
            old_passes,
            max_passes,
            reader_private_a,
        ) == route_store_write_seq_spec(
            actor_count,
            live_actors_b,
            declared_writes,
            approved_writes,
            approved_reads_b,
            write,
            declared_slot,
            approved_slot,
            old_seq,
            old_passes,
            max_passes,
            reader_private_b,
        ),
        (live_actors_a.len() == actor_count
            && write.writer_actor < actor_count
            && live_actors_a[write.writer_actor as int]
            && declared_slot < declared_writes.len()
            && declared_writes[declared_slot as int] == write
            && approved_slot < approved_writes.len()
            && approved_writes[approved_slot as int] == write
            && old_passes < max_passes
            && old_seq < usize::MAX)
            ==> (route_store_write_seq_spec(
                actor_count,
                live_actors_a,
                declared_writes,
                approved_writes,
                approved_reads_a,
                write,
                declared_slot,
                approved_slot,
                old_seq,
                old_passes,
                max_passes,
                reader_private_a,
            ) == Some((old_seq + 1) as usize)
                && route_store_write_seq_spec(
                    actor_count,
                    live_actors_b,
                    declared_writes,
                    approved_writes,
                    approved_reads_b,
                    write,
                    declared_slot,
                    approved_slot,
                    old_seq,
                    old_passes,
                    max_passes,
                    reader_private_b,
                ) == Some((old_seq + 1) as usize)),
{
}

/// Zero reverse-channel proof for atomic B06 store-write batches:
/// (a) Signature-based non-dependence of recipient routing for every write in
///     the batch: `expected_recipients` is completely determined by
///     `(actor_count, live_actors, approved_reads, writes[k].0.store_id)` and
///     is invariant under arbitrary changes to reader private state.
/// (b) Writer-visible outcome non-interference: `route_store_write_batch_seqs_spec`
///     (which equals the `Option<Seq<usize>>` sequence-number outcome of
///     `RelayRouter::route_store_write_batch`) is invariant under arbitrary
///     changes to `approved_reads`, reader liveness for all
///     `r != writes[0].0.writer_actor`, and reader private state.
#[allow(clippy::too_many_arguments)]
pub proof fn store_write_batch_zero_reverse_channel(
    actor_count: usize,
    live_actors_a: Seq<bool>,
    live_actors_b: Seq<bool>,
    declared_writes: Seq<StoreWriteGrant>,
    approved_writes: Seq<StoreWriteGrant>,
    approved_reads_a: Seq<StoreReadGrant>,
    approved_reads_b: Seq<StoreReadGrant>,
    writes: Seq<(StoreWriteGrant, usize, usize)>,
    old_seq: usize,
    old_passes: usize,
    max_passes: usize,
    reader_private_a: Seq<u8>,
    reader_private_b: Seq<u8>,
)
    requires
        live_actors_a.len() == live_actors_b.len(),
        writes.len() > 0 && writes[0].0.writer_actor < live_actors_a.len()
            ==> live_actors_a[writes[0].0.writer_actor as int]
                == live_actors_b[writes[0].0.writer_actor as int],
    ensures
        forall|k: int|
            0 <= k < writes.len() ==> (route_store_write_recipients_spec(
                actor_count,
                live_actors_a,
                approved_reads_a,
                (#[trigger] writes[k]).0.store_id,
                reader_private_a,
            ) == expected_recipients(
                actor_count,
                live_actors_a,
                approved_reads_a,
                writes[k].0.store_id,
            ) && route_store_write_recipients_spec(
                actor_count,
                live_actors_a,
                approved_reads_a,
                writes[k].0.store_id,
                reader_private_a,
            ) == route_store_write_recipients_spec(
                actor_count,
                live_actors_a,
                approved_reads_a,
                writes[k].0.store_id,
                reader_private_b,
            )),
        route_store_write_batch_seqs_spec(
            actor_count,
            live_actors_a,
            declared_writes,
            approved_writes,
            approved_reads_a,
            writes,
            old_seq,
            old_passes,
            max_passes,
            reader_private_a,
        ) == route_store_write_batch_seqs_spec(
            actor_count,
            live_actors_b,
            declared_writes,
            approved_writes,
            approved_reads_b,
            writes,
            old_seq,
            old_passes,
            max_passes,
            reader_private_b,
        ),
        store_write_batch_admitted(
            actor_count,
            live_actors_a,
            declared_writes,
            approved_writes,
            writes,
            old_seq,
            old_passes,
            max_passes,
        ) ==> (route_store_write_batch_seqs_spec(
            actor_count,
            live_actors_a,
            declared_writes,
            approved_writes,
            approved_reads_a,
            writes,
            old_seq,
            old_passes,
            max_passes,
            reader_private_a,
        ) == Some(Seq::new(writes.len(), |k: int| (old_seq + k + 1) as usize))
            && route_store_write_batch_seqs_spec(
                actor_count,
                live_actors_b,
                declared_writes,
                approved_writes,
                approved_reads_b,
                writes,
                old_seq,
                old_passes,
                max_passes,
                reader_private_b,
            ) == Some(Seq::new(writes.len(), |k: int| (old_seq + k + 1) as usize))),
{
}

// ---------------------------------------------------------------------------
// AI-06: Broker-to-flow-graph relay soundness bridge.

pub fn relay_edge_equal(a: &RelayEdge, b: &RelayEdge) -> (equal: bool)
    ensures
        equal == (*a == *b),
{
    a.kind == b.kind
        && a.writer_actor == b.writer_actor
        && a.reader_actor == b.reader_actor
        && a.channel_id == b.channel_id
        && a.sub_id == b.sub_id
}

fn contains_relay_edge(edges: &Vec<RelayEdge>, target: &RelayEdge) -> (found: bool)
    ensures
        found == (exists|j: int| 0 <= j < edges@.len() && #[trigger] edges@[j] == *target),
{
    let mut j: usize = 0;
    while j < edges.len()
        invariant
            j <= edges.len(),
            forall|m: int| 0 <= m < j ==> #[trigger] edges@[m] != *target,
        decreases edges.len() - j,
    {
        if relay_edge_equal(&edges[j], target) {
            proof {
                assert(edges@[j as int] == *target);
            }
            return true;
        }
        j += 1;
    }
    false
}

/// Exact soundness bridge checking that every broker relay edge is covered by
/// the statically verified flow graph relay table.
pub fn check_relay_table_covered(
    broker_relays: &Vec<RelayEdge>,
    flow_graph_relays: &Vec<RelayEdge>,
) -> (ok: bool)
    ensures
        ok <==> (forall|i: int|
            0 <= i < broker_relays@.len() ==> relay_edge_in_flow_graph(
                flow_graph_relays@,
                #[trigger] broker_relays@[i],
            )),
{
    let mut i: usize = 0;
    while i < broker_relays.len()
        invariant
            i <= broker_relays.len(),
            forall|a: int|
                0 <= a < i ==> relay_edge_in_flow_graph(
                    flow_graph_relays@,
                    #[trigger] broker_relays@[a],
                ),
        decreases broker_relays.len() - i,
    {
        if !contains_relay_edge(flow_graph_relays, &broker_relays[i]) {
            proof {
                assert(0 <= i < broker_relays@.len());
                assert(!relay_edge_in_flow_graph(flow_graph_relays@, broker_relays@[i as int]));
            }
            return false;
        }
        i += 1;
    }
    true
}

/// Standalone bridge theorem: whenever `check_relay_table_covered` holds, every
/// broker-admitted relay edge is a member of the flow graph's relay table.
pub proof fn admitted_broker_relays_subset_of_flow_graph(
    broker_relays: Seq<RelayEdge>,
    flow_graph_relays: Seq<RelayEdge>,
    edge: RelayEdge,
)
    requires
        forall|i: int|
            0 <= i < broker_relays.len() ==> relay_edge_in_flow_graph(
                flow_graph_relays,
                #[trigger] broker_relays[i],
            ),
        broker_relays.contains(edge),
    ensures
        flow_graph_relays.contains(edge),
{
    let i = choose|i: int| 0 <= i < broker_relays.len() && broker_relays[i] == edge;
    assert(relay_edge_in_flow_graph(flow_graph_relays, broker_relays[i]));
    let j = choose|j: int|
        0 <= j < flow_graph_relays.len() && edge == #[trigger] flow_graph_relays[j];
    assert(flow_graph_relays[j] == edge);
}

// ---------------------------------------------------------------------------
// AI-06 end-to-end routing-table coverage over actual grant tables.

fn contains_store_write_grant(
    grants: &Vec<StoreWriteGrant>,
    target: &StoreWriteGrant,
) -> (found: bool)
    ensures
        found == grants@.contains(*target),
{
    let mut k: usize = 0;
    while k < grants.len()
        invariant
            k <= grants.len(),
            forall|m: int| 0 <= m < k ==> #[trigger] grants@[m] != *target,
        decreases grants.len() - k,
    {
        if store_write_grant_equal(&grants[k], target) {
            proof {
                assert(grants@[k as int] == *target);
            }
            return true;
        }
        k += 1;
    }
    false
}

fn contains_app_pref_grant(grants: &Vec<AppPrefGrant>, target: &AppPrefGrant) -> (found: bool)
    ensures
        found == grants@.contains(*target),
{
    let mut k: usize = 0;
    while k < grants.len()
        invariant
            k <= grants.len(),
            forall|m: int| 0 <= m < k ==> #[trigger] grants@[m] != *target,
        decreases grants.len() - k,
    {
        if app_pref_grant_equal(&grants[k], target) {
            proof {
                assert(grants@[k as int] == *target);
            }
            return true;
        }
        k += 1;
    }
    false
}

/// Exact specification that every dual-approved store write paired with every
/// approved store read on the same `store_id` is covered by a
/// `RELAY_KIND_STORE` edge in `flow_graph_relays`.
pub open spec fn store_grants_covered_spec(
    declared_writes: Seq<StoreWriteGrant>,
    approved_writes: Seq<StoreWriteGrant>,
    approved_reads: Seq<StoreReadGrant>,
    flow_graph_relays: Seq<RelayEdge>,
) -> bool {
    forall|i: int, j: int|
        0 <= i < declared_writes.len()
            && approved_writes.contains(#[trigger] declared_writes[i])
            && 0 <= j < approved_reads.len()
            && (#[trigger] approved_reads[j]).store_id == declared_writes[i].store_id
            ==> relay_edge_in_flow_graph(
                flow_graph_relays,
                RelayEdge {
                    kind: RELAY_KIND_STORE,
                    writer_actor: declared_writes[i].writer_actor,
                    reader_actor: approved_reads[j].reader_actor,
                    channel_id: declared_writes[i].store_id,
                    sub_id: declared_writes[i].field_id,
                },
            )
}

/// Exact specification that every dual-approved invalidation edge is covered by
/// a `RELAY_KIND_INVALIDATION` edge in `flow_graph_relays`.
pub open spec fn invalidation_grants_covered_spec(
    declared_edges: Seq<InvalidationEdge>,
    approved_edges: Seq<InvalidationEdge>,
    flow_graph_relays: Seq<RelayEdge>,
) -> bool {
    forall|i: int|
        0 <= i < declared_edges.len()
            && approved_edges.contains(#[trigger] declared_edges[i])
            ==> relay_edge_in_flow_graph(
                flow_graph_relays,
                RelayEdge {
                    kind: RELAY_KIND_INVALIDATION,
                    writer_actor: declared_edges[i].writer_actor,
                    reader_actor: declared_edges[i].reader_actor,
                    channel_id: declared_edges[i].op_id,
                    sub_id: declared_edges[i].query_id,
                },
            )
}

/// Exact specification that every dual-approved application-preference writer
/// (`w.write`) paired with every dual-approved grant `r` sharing
/// `r.key_id == w.key_id` is covered by a `RELAY_KIND_APP_PREF` edge in
/// `flow_graph_relays`.
pub open spec fn app_pref_grants_covered_spec(
    declared_prefs: Seq<AppPrefGrant>,
    approved_prefs: Seq<AppPrefGrant>,
    flow_graph_relays: Seq<RelayEdge>,
) -> bool {
    forall|i: int, j: int|
        0 <= i < declared_prefs.len()
            && approved_prefs.contains(#[trigger] declared_prefs[i])
            && declared_prefs[i].write
            && 0 <= j < declared_prefs.len()
            && approved_prefs.contains(#[trigger] declared_prefs[j])
            && declared_prefs[j].key_id == declared_prefs[i].key_id
            ==> relay_edge_in_flow_graph(
                flow_graph_relays,
                RelayEdge {
                    kind: RELAY_KIND_APP_PREF,
                    writer_actor: declared_prefs[i].actor_id,
                    reader_actor: declared_prefs[j].actor_id,
                    channel_id: declared_prefs[i].key_id,
                    sub_id: 0,
                },
            )
}

pub fn check_store_grants_covered(
    declared_writes: &Vec<StoreWriteGrant>,
    approved_writes: &Vec<StoreWriteGrant>,
    approved_reads: &Vec<StoreReadGrant>,
    flow_graph_relays: &Vec<RelayEdge>,
) -> (ok: bool)
    ensures
        ok == store_grants_covered_spec(
            declared_writes@,
            approved_writes@,
            approved_reads@,
            flow_graph_relays@,
        ),
{
    let mut i: usize = 0;
    while i < declared_writes.len()
        invariant
            i <= declared_writes.len(),
            forall|a: int, b: int|
                0 <= a < i
                    && approved_writes@.contains(#[trigger] declared_writes@[a])
                    && 0 <= b < approved_reads@.len()
                    && (#[trigger] approved_reads@[b]).store_id == declared_writes@[a].store_id
                    ==> relay_edge_in_flow_graph(
                        flow_graph_relays@,
                        RelayEdge {
                            kind: RELAY_KIND_STORE,
                            writer_actor: declared_writes@[a].writer_actor,
                            reader_actor: approved_reads@[b].reader_actor,
                            channel_id: declared_writes@[a].store_id,
                            sub_id: declared_writes@[a].field_id,
                        },
                    ),
        decreases declared_writes.len() - i,
    {
        let w = declared_writes[i];
        if contains_store_write_grant(approved_writes, &w) {
            let mut j: usize = 0;
            while j < approved_reads.len()
                invariant
                    i < declared_writes.len(),
                    w == declared_writes@[i as int],
                    approved_writes@.contains(w),
                    j <= approved_reads.len(),
                    forall|b: int|
                        0 <= b < j
                            && (#[trigger] approved_reads@[b]).store_id == w.store_id
                            ==> relay_edge_in_flow_graph(
                                flow_graph_relays@,
                                RelayEdge {
                                    kind: RELAY_KIND_STORE,
                                    writer_actor: w.writer_actor,
                                    reader_actor: approved_reads@[b].reader_actor,
                                    channel_id: w.store_id,
                                    sub_id: w.field_id,
                                },
                            ),
                decreases approved_reads.len() - j,
            {
                let r = approved_reads[j];
                if r.store_id == w.store_id {
                    let edge = RelayEdge {
                        kind: RELAY_KIND_STORE,
                        writer_actor: w.writer_actor,
                        reader_actor: r.reader_actor,
                        channel_id: w.store_id,
                        sub_id: w.field_id,
                    };
                    if !contains_relay_edge(flow_graph_relays, &edge) {
                        proof {
                            assert(declared_writes@[i as int] == w);
                            assert(approved_reads@[j as int] == r);
                            assert(!relay_edge_in_flow_graph(flow_graph_relays@, edge));
                        }
                        return false;
                    }
                }
                j += 1;
            }
        }
        i += 1;
    }
    true
}

pub fn check_invalidation_grants_covered(
    declared_edges: &Vec<InvalidationEdge>,
    approved_edges: &Vec<InvalidationEdge>,
    flow_graph_relays: &Vec<RelayEdge>,
) -> (ok: bool)
    ensures
        ok == invalidation_grants_covered_spec(
            declared_edges@,
            approved_edges@,
            flow_graph_relays@,
        ),
{
    let mut i: usize = 0;
    while i < declared_edges.len()
        invariant
            i <= declared_edges.len(),
            forall|a: int|
                0 <= a < i
                    && approved_edges@.contains(#[trigger] declared_edges@[a])
                    ==> relay_edge_in_flow_graph(
                        flow_graph_relays@,
                        RelayEdge {
                            kind: RELAY_KIND_INVALIDATION,
                            writer_actor: declared_edges@[a].writer_actor,
                            reader_actor: declared_edges@[a].reader_actor,
                            channel_id: declared_edges@[a].op_id,
                            sub_id: declared_edges@[a].query_id,
                        },
                    ),
        decreases declared_edges.len() - i,
    {
        let e = declared_edges[i];
        if contains_invalidation_edge(approved_edges, &e) {
            let edge = RelayEdge {
                kind: RELAY_KIND_INVALIDATION,
                writer_actor: e.writer_actor,
                reader_actor: e.reader_actor,
                channel_id: e.op_id,
                sub_id: e.query_id,
            };
            if !contains_relay_edge(flow_graph_relays, &edge) {
                proof {
                    assert(declared_edges@[i as int] == e);
                    assert(!relay_edge_in_flow_graph(flow_graph_relays@, edge));
                }
                return false;
            }
        }
        i += 1;
    }
    true
}

pub fn check_app_pref_grants_covered(
    declared_prefs: &Vec<AppPrefGrant>,
    approved_prefs: &Vec<AppPrefGrant>,
    flow_graph_relays: &Vec<RelayEdge>,
) -> (ok: bool)
    ensures
        ok == app_pref_grants_covered_spec(
            declared_prefs@,
            approved_prefs@,
            flow_graph_relays@,
        ),
{
    let mut i: usize = 0;
    while i < declared_prefs.len()
        invariant
            i <= declared_prefs.len(),
            forall|a: int, b: int|
                0 <= a < i
                    && approved_prefs@.contains(#[trigger] declared_prefs@[a])
                    && declared_prefs@[a].write
                    && 0 <= b < declared_prefs@.len()
                    && approved_prefs@.contains(#[trigger] declared_prefs@[b])
                    && declared_prefs@[b].key_id == declared_prefs@[a].key_id
                    ==> relay_edge_in_flow_graph(
                        flow_graph_relays@,
                        RelayEdge {
                            kind: RELAY_KIND_APP_PREF,
                            writer_actor: declared_prefs@[a].actor_id,
                            reader_actor: declared_prefs@[b].actor_id,
                            channel_id: declared_prefs@[a].key_id,
                            sub_id: 0,
                        },
                    ),
        decreases declared_prefs.len() - i,
    {
        let w = declared_prefs[i];
        if w.write && contains_app_pref_grant(approved_prefs, &w) {
            let mut j: usize = 0;
            while j < declared_prefs.len()
                invariant
                    i < declared_prefs.len(),
                    w == declared_prefs@[i as int],
                    w.write,
                    approved_prefs@.contains(w),
                    j <= declared_prefs.len(),
                    forall|b: int|
                        0 <= b < j
                            && approved_prefs@.contains(#[trigger] declared_prefs@[b])
                            && declared_prefs@[b].key_id == w.key_id
                            ==> relay_edge_in_flow_graph(
                                flow_graph_relays@,
                                RelayEdge {
                                    kind: RELAY_KIND_APP_PREF,
                                    writer_actor: w.actor_id,
                                    reader_actor: declared_prefs@[b].actor_id,
                                    channel_id: w.key_id,
                                    sub_id: 0,
                                },
                            ),
                decreases declared_prefs.len() - j,
            {
                let r = declared_prefs[j];
                if r.key_id == w.key_id && contains_app_pref_grant(approved_prefs, &r) {
                    let edge = RelayEdge {
                        kind: RELAY_KIND_APP_PREF,
                        writer_actor: w.actor_id,
                        reader_actor: r.actor_id,
                        channel_id: w.key_id,
                        sub_id: 0,
                    };
                    if !contains_relay_edge(flow_graph_relays, &edge) {
                        proof {
                            assert(declared_prefs@[i as int] == w);
                            assert(declared_prefs@[j as int] == r);
                            assert(!relay_edge_in_flow_graph(flow_graph_relays@, edge));
                        }
                        return false;
                    }
                }
                j += 1;
            }
        }
        i += 1;
    }
    true
}

/// Standalone AI-06 end-to-end theorem: whenever `store_grants_covered_spec`
/// holds over the actual store grant tables, every recipient emitted for a
/// dual-approved store write is covered by an explicit `RELAY_KIND_STORE` edge
/// in `flow_graph_relays`.
pub proof fn routed_store_write_covered_by_flow_graph(
    declared_writes: Seq<StoreWriteGrant>,
    approved_writes: Seq<StoreWriteGrant>,
    approved_reads: Seq<StoreReadGrant>,
    flow_graph_relays: Seq<RelayEdge>,
    write: StoreWriteGrant,
    declared_slot: usize,
    approved_slot: usize,
    reader_actor: usize,
)
    requires
        store_grants_covered_spec(
            declared_writes,
            approved_writes,
            approved_reads,
            flow_graph_relays,
        ),
        declared_slot < declared_writes.len(),
        declared_writes[declared_slot as int] == write,
        approved_slot < approved_writes.len(),
        approved_writes[approved_slot as int] == write,
        exists_approved_read(approved_reads, reader_actor, write.store_id),
    ensures
        relay_edge_in_flow_graph(
            flow_graph_relays,
            RelayEdge {
                kind: RELAY_KIND_STORE,
                writer_actor: write.writer_actor,
                reader_actor,
                channel_id: write.store_id,
                sub_id: write.field_id,
            },
        ),
{
    assert(approved_writes.contains(write)) by {
        assert(approved_writes[approved_slot as int] == write);
    }
    let j = choose|j: int|
        0 <= j < approved_reads.len()
            && (#[trigger] approved_reads[j]).reader_actor == reader_actor
            && approved_reads[j].store_id == write.store_id;
    assert(declared_writes[declared_slot as int] == write);
    assert(approved_reads[j].store_id == declared_writes[declared_slot as int].store_id);
}

/// Standalone AI-06 end-to-end theorem: whenever
/// `invalidation_grants_covered_spec` holds over the actual invalidation grant
/// tables, every `(reader_actor, query_id)` target valid for
/// `route_invalidation` is covered by an explicit `RELAY_KIND_INVALIDATION`
/// edge in `flow_graph_relays`.
#[allow(clippy::too_many_arguments)]
pub proof fn routed_invalidation_covered_by_flow_graph(
    actor_count: usize,
    live_actors: Seq<bool>,
    declared_edges: Seq<InvalidationEdge>,
    approved_edges: Seq<InvalidationEdge>,
    flow_graph_relays: Seq<RelayEdge>,
    writer_actor: usize,
    op_id: usize,
    when_tag: usize,
    is_late: bool,
    target: (usize, usize),
)
    requires
        invalidation_grants_covered_spec(declared_edges, approved_edges, flow_graph_relays),
        invalidation_target_valid(
            actor_count,
            live_actors,
            declared_edges,
            approved_edges,
            writer_actor,
            op_id,
            when_tag,
            is_late,
            target,
        ),
    ensures
        relay_edge_in_flow_graph(
            flow_graph_relays,
            RelayEdge {
                kind: RELAY_KIND_INVALIDATION,
                writer_actor,
                reader_actor: target.0,
                channel_id: op_id,
                sub_id: target.1,
            },
        ),
{
    let edge = choose|edge: InvalidationEdge|
        #[trigger] invalidation_edge_active(
            actor_count,
            live_actors,
            declared_edges,
            approved_edges,
            writer_actor,
            op_id,
            when_tag,
            is_late,
            edge,
        ) && target == (edge.reader_actor, edge.query_id);
    let i = choose|i: int| 0 <= i < declared_edges.len() && declared_edges[i] == edge;
    assert(declared_edges[i] == edge);
    assert(approved_edges.contains(declared_edges[i]));
}

/// Flow-graph-verified relay router for AI-06. Owns its checked store and
/// invalidation grant tables privately so callers cannot swap in uncovered
/// tables after admission.
pub struct CheckedRelayRouter {
    router: RelayRouter,
    declared_writes: Vec<StoreWriteGrant>,
    approved_writes: Vec<StoreWriteGrant>,
    approved_reads: Vec<StoreReadGrant>,
    declared_invalidations: Vec<InvalidationEdge>,
    approved_invalidations: Vec<InvalidationEdge>,
    #[allow(dead_code)]
    flow_graph_relays: Ghost<Seq<RelayEdge>>,
}

impl CheckedRelayRouter {
    pub closed spec fn relay_seq_view(&self) -> usize {
        self.router.relay_seq_view()
    }

    pub closed spec fn relay_passes_view(&self) -> usize {
        self.router.relay_passes_view()
    }

    pub closed spec fn max_relay_passes_view(&self) -> usize {
        self.router.max_relay_passes_view()
    }

    pub closed spec fn declared_writes_view(&self) -> Seq<StoreWriteGrant> {
        self.declared_writes@
    }

    pub closed spec fn approved_writes_view(&self) -> Seq<StoreWriteGrant> {
        self.approved_writes@
    }

    pub closed spec fn approved_reads_view(&self) -> Seq<StoreReadGrant> {
        self.approved_reads@
    }

    pub closed spec fn declared_invalidations_view(&self) -> Seq<InvalidationEdge> {
        self.declared_invalidations@
    }

    pub closed spec fn approved_invalidations_view(&self) -> Seq<InvalidationEdge> {
        self.approved_invalidations@
    }

    pub closed spec fn flow_graph_relays_view(&self) -> Seq<RelayEdge> {
        self.flow_graph_relays@
    }

    pub open spec fn inv(&self) -> bool {
        self.relay_passes_view() <= self.max_relay_passes_view()
            && store_grants_covered_spec(
                self.declared_writes_view(),
                self.approved_writes_view(),
                self.approved_reads_view(),
                self.flow_graph_relays_view(),
            )
            && invalidation_grants_covered_spec(
                self.declared_invalidations_view(),
                self.approved_invalidations_view(),
                self.flow_graph_relays_view(),
            )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        max_relay_passes: usize,
        declared_writes: Vec<StoreWriteGrant>,
        approved_writes: Vec<StoreWriteGrant>,
        approved_reads: Vec<StoreReadGrant>,
        declared_invalidations: Vec<InvalidationEdge>,
        approved_invalidations: Vec<InvalidationEdge>,
        flow_graph_relays: &Vec<RelayEdge>,
    ) -> (out: Option<Self>)
        ensures
            match out {
                Some(checked) => checked.inv()
                    && checked.relay_seq_view() == 0
                    && checked.relay_passes_view() == 0
                    && checked.max_relay_passes_view() == max_relay_passes
                    && checked.declared_writes_view() == declared_writes@
                    && checked.approved_writes_view() == approved_writes@
                    && checked.approved_reads_view() == approved_reads@
                    && checked.declared_invalidations_view() == declared_invalidations@
                    && checked.approved_invalidations_view() == approved_invalidations@
                    && checked.flow_graph_relays_view() == flow_graph_relays@,
                None => !store_grants_covered_spec(
                    declared_writes@,
                    approved_writes@,
                    approved_reads@,
                    flow_graph_relays@,
                ) || !invalidation_grants_covered_spec(
                    declared_invalidations@,
                    approved_invalidations@,
                    flow_graph_relays@,
                ),
            },
    {
        if !check_store_grants_covered(
            &declared_writes,
            &approved_writes,
            &approved_reads,
            flow_graph_relays,
        ) || !check_invalidation_grants_covered(
            &declared_invalidations,
            &approved_invalidations,
            flow_graph_relays,
        ) {
            return None;
        }
        Some(CheckedRelayRouter {
            router: RelayRouter::new(max_relay_passes),
            declared_writes,
            approved_writes,
            approved_reads,
            declared_invalidations,
            approved_invalidations,
            flow_graph_relays: Ghost(flow_graph_relays@),
        })
    }

    pub fn relay_seq(&self) -> (seq: usize)
        ensures
            seq == self.relay_seq_view(),
    {
        self.router.relay_seq()
    }

    pub fn relay_passes(&self) -> (passes: usize)
        ensures
            passes == self.relay_passes_view(),
    {
        self.router.relay_passes()
    }

    pub fn max_relay_passes(&self) -> (limit: usize)
        ensures
            limit == self.max_relay_passes_view(),
    {
        self.router.max_relay_passes()
    }

    /// Resets the per-drain pass counter to zero while preserving the lifetime
    /// monotonic `relay_seq` counter, `max_relay_passes` bound, and all private
    /// flow-graph-checked routing tables.
    pub fn reset_drain_passes(&mut self)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).relay_passes_view() == 0,
            final(self).relay_seq_view() == old(self).relay_seq_view(),
            final(self).max_relay_passes_view() == old(self).max_relay_passes_view(),
            final(self).declared_writes_view() == old(self).declared_writes_view(),
            final(self).approved_writes_view() == old(self).approved_writes_view(),
            final(self).approved_reads_view() == old(self).approved_reads_view(),
            final(self).declared_invalidations_view() == old(self).declared_invalidations_view(),
            final(self).approved_invalidations_view() == old(self).approved_invalidations_view(),
            final(self).flow_graph_relays_view() == old(self).flow_graph_relays_view(),
    {
        self.router.reset_drain_passes();
    }

    /// B06 + AI-06: Routes a dual-approved store write using this router's
    /// private flow-graph-checked grant tables, guaranteeing every emitted
    /// recipient is covered by a `RELAY_KIND_STORE` edge in `flow_graph_relays`.
    #[allow(clippy::too_many_arguments)]
    pub fn route_store_write(
        &mut self,
        actor_count: usize,
        live_actors: &Vec<bool>,
        write: &StoreWriteGrant,
        declared_slot: usize,
        approved_slot: usize,
    ) -> (out: Option<(usize, Vec<usize>)>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).max_relay_passes_view() == old(self).max_relay_passes_view(),
            final(self).declared_writes_view() == old(self).declared_writes_view(),
            final(self).approved_writes_view() == old(self).approved_writes_view(),
            final(self).approved_reads_view() == old(self).approved_reads_view(),
            final(self).declared_invalidations_view() == old(self).declared_invalidations_view(),
            final(self).approved_invalidations_view() == old(self).approved_invalidations_view(),
            final(self).flow_graph_relays_view() == old(self).flow_graph_relays_view(),
            match out {
                Some((seq_num, recipients)) => live_actors@.len() == actor_count
                    && write.writer_actor < actor_count
                    && live_actors@[write.writer_actor as int]
                    && declared_slot < old(self).declared_writes_view().len()
                    && old(self).declared_writes_view()[declared_slot as int] == *write
                    && approved_slot < old(self).approved_writes_view().len()
                    && old(self).approved_writes_view()[approved_slot as int] == *write
                    && old(self).relay_passes_view() < old(self).max_relay_passes_view()
                    && old(self).relay_seq_view() < usize::MAX
                    && final(self).relay_seq_view() == old(self).relay_seq_view() + 1
                    && final(self).relay_passes_view() == old(self).relay_passes_view() + 1
                    && seq_num == final(self).relay_seq_view()
                    && recipients@ == expected_recipients(
                        actor_count,
                        live_actors@,
                        old(self).approved_reads_view(),
                        write.store_id,
                    )
                    && strictly_increasing(recipients@)
                    && (forall|r: usize|
                        #[trigger] recipients@.contains(r) ==> relay_edge_in_flow_graph(
                            final(self).flow_graph_relays_view(),
                            RelayEdge {
                                kind: RELAY_KIND_STORE,
                                writer_actor: write.writer_actor,
                                reader_actor: r,
                                channel_id: write.store_id,
                                sub_id: write.field_id,
                            },
                        ))
                    && (forall|k: int|
                        0 <= k < recipients@.len() ==> relay_edge_in_flow_graph(
                            final(self).flow_graph_relays_view(),
                            RelayEdge {
                                kind: RELAY_KIND_STORE,
                                writer_actor: write.writer_actor,
                                reader_actor: #[trigger] recipients@[k],
                                channel_id: write.store_id,
                                sub_id: write.field_id,
                            },
                        )),
                None => !(live_actors@.len() == actor_count
                    && write.writer_actor < actor_count
                    && live_actors@[write.writer_actor as int]
                    && declared_slot < old(self).declared_writes_view().len()
                    && old(self).declared_writes_view()[declared_slot as int] == *write
                    && approved_slot < old(self).approved_writes_view().len()
                    && old(self).approved_writes_view()[approved_slot as int] == *write
                    && old(self).relay_passes_view() < old(self).max_relay_passes_view()
                    && old(self).relay_seq_view() < usize::MAX)
                    && final(self).relay_seq_view() == old(self).relay_seq_view()
                    && final(self).relay_passes_view() == old(self).relay_passes_view(),
            },
    {
        let out = self.router.route_store_write(
            actor_count,
            live_actors,
            &self.declared_writes,
            &self.approved_writes,
            &self.approved_reads,
            write,
            declared_slot,
            approved_slot,
        );
        proof {
            if let Some((_, recipients)) = &out {
                assert forall|r: usize|
                    #[trigger] recipients@.contains(r) implies relay_edge_in_flow_graph(
                        self.flow_graph_relays@,
                        RelayEdge {
                            kind: RELAY_KIND_STORE,
                            writer_actor: write.writer_actor,
                            reader_actor: r,
                            channel_id: write.store_id,
                            sub_id: write.field_id,
                        },
                    ) by {
                    routed_store_write_covered_by_flow_graph(
                        self.declared_writes@,
                        self.approved_writes@,
                        self.approved_reads@,
                        self.flow_graph_relays@,
                        *write,
                        declared_slot,
                        approved_slot,
                        r,
                    );
                }
                assert forall|k: int|
                    0 <= k < recipients@.len() implies relay_edge_in_flow_graph(
                        self.flow_graph_relays@,
                        RelayEdge {
                            kind: RELAY_KIND_STORE,
                            writer_actor: write.writer_actor,
                            reader_actor: #[trigger] recipients@[k],
                            channel_id: write.store_id,
                            sub_id: write.field_id,
                        },
                    ) by {
                    let r = recipients@[k];
                    assert(recipients@.contains(r));
                }
            }
        }
        out
    }

    /// B06 Atomic Batch + AI-06: Routes a non-empty transaction of dual-approved
    /// store writes from a single live writer using this router's private
    /// flow-graph-checked grant tables, guaranteeing zero state consumption on
    /// rejection and proving AI-06 `flow_graph_relays` coverage for EVERY
    /// `(write, recipient)` edge across the entire batch.
    pub fn route_store_write_batch(
        &mut self,
        actor_count: usize,
        live_actors: &Vec<bool>,
        writes: &Vec<(StoreWriteGrant, usize, usize)>,
    ) -> (out: Option<Vec<(usize, Vec<usize>)>>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).max_relay_passes_view() == old(self).max_relay_passes_view(),
            final(self).declared_writes_view() == old(self).declared_writes_view(),
            final(self).approved_writes_view() == old(self).approved_writes_view(),
            final(self).approved_reads_view() == old(self).approved_reads_view(),
            final(self).declared_invalidations_view() == old(self).declared_invalidations_view(),
            final(self).approved_invalidations_view() == old(self).approved_invalidations_view(),
            final(self).flow_graph_relays_view() == old(self).flow_graph_relays_view(),
            match out {
                Some(routed) => store_write_batch_admitted(
                    actor_count,
                    live_actors@,
                    old(self).declared_writes_view(),
                    old(self).approved_writes_view(),
                    writes@,
                    old(self).relay_seq_view(),
                    old(self).relay_passes_view(),
                    old(self).max_relay_passes_view(),
                )
                    && final(self).relay_seq_view() == old(self).relay_seq_view() + writes@.len()
                    && final(self).relay_passes_view()
                        == old(self).relay_passes_view() + writes@.len()
                    && routed@.len() == writes@.len()
                    && (forall|k: int|
                        0 <= k < routed@.len() ==> ((#[trigger] routed@[k]).0
                            == old(self).relay_seq_view() + k + 1
                            && routed@[k].1@ == expected_recipients(
                                actor_count,
                                live_actors@,
                                old(self).approved_reads_view(),
                                writes@[k].0.store_id,
                            )
                            && strictly_increasing(routed@[k].1@)))
                    && (forall|i: int, j: int|
                        0 <= i < j < routed@.len() ==> (#[trigger] routed@[i]).0
                            < (#[trigger] routed@[j]).0)
                    && (forall|k: int, r: usize|
                        0 <= k < routed@.len() && #[trigger] routed@[k].1@.contains(r)
                            ==> relay_edge_in_flow_graph(
                                final(self).flow_graph_relays_view(),
                                RelayEdge {
                                    kind: RELAY_KIND_STORE,
                                    writer_actor: writes@[k].0.writer_actor,
                                    reader_actor: r,
                                    channel_id: writes@[k].0.store_id,
                                    sub_id: writes@[k].0.field_id,
                                },
                            ))
                    && (forall|k: int, m: int|
                        0 <= k < routed@.len() && 0 <= m < routed@[k].1@.len()
                            ==> relay_edge_in_flow_graph(
                                final(self).flow_graph_relays_view(),
                                RelayEdge {
                                    kind: RELAY_KIND_STORE,
                                    writer_actor: writes@[k].0.writer_actor,
                                    reader_actor: #[trigger] routed@[k].1@[m],
                                    channel_id: writes@[k].0.store_id,
                                    sub_id: writes@[k].0.field_id,
                                },
                            )),
                None => !store_write_batch_admitted(
                    actor_count,
                    live_actors@,
                    old(self).declared_writes_view(),
                    old(self).approved_writes_view(),
                    writes@,
                    old(self).relay_seq_view(),
                    old(self).relay_passes_view(),
                    old(self).max_relay_passes_view(),
                )
                    && final(self).relay_seq_view() == old(self).relay_seq_view()
                    && final(self).relay_passes_view() == old(self).relay_passes_view(),
            },
    {
        let out = self.router.route_store_write_batch(
            actor_count,
            live_actors,
            &self.declared_writes,
            &self.approved_writes,
            &self.approved_reads,
            writes,
        );
        proof {
            if let Some(routed) = &out {
                assert forall|k: int, r: usize|
                    0 <= k < routed@.len() && #[trigger] routed@[k].1@.contains(r)
                    implies relay_edge_in_flow_graph(
                        self.flow_graph_relays@,
                        RelayEdge {
                            kind: RELAY_KIND_STORE,
                            writer_actor: writes@[k].0.writer_actor,
                            reader_actor: r,
                            channel_id: writes@[k].0.store_id,
                            sub_id: writes@[k].0.field_id,
                        },
                    ) by {
                    assert(routed@[k].1@.contains(r));
                    assert(exists_approved_read(self.approved_reads@, r, writes@[k].0.store_id));
                    routed_store_write_covered_by_flow_graph(
                        self.declared_writes@,
                        self.approved_writes@,
                        self.approved_reads@,
                        self.flow_graph_relays@,
                        writes@[k].0,
                        writes@[k].1,
                        writes@[k].2,
                        r,
                    );
                }
                assert forall|k: int, m: int|
                    0 <= k < routed@.len() && 0 <= m < routed@[k].1@.len()
                    implies relay_edge_in_flow_graph(
                        self.flow_graph_relays@,
                        RelayEdge {
                            kind: RELAY_KIND_STORE,
                            writer_actor: writes@[k].0.writer_actor,
                            reader_actor: #[trigger] routed@[k].1@[m],
                            channel_id: writes@[k].0.store_id,
                            sub_id: writes@[k].0.field_id,
                        },
                    ) by {
                    let r = routed@[k].1@[m];
                    assert(routed@[k].1@.contains(r));
                }
            }
        }
        out
    }

    /// B07 + AI-06: Routes a query invalidation using this router's private
    /// flow-graph-checked grant tables, guaranteeing every emitted `(r, q)`
    /// target is covered by a `RELAY_KIND_INVALIDATION` edge in
    /// `flow_graph_relays`.
    #[allow(clippy::too_many_arguments)]
    pub fn route_invalidation(
        &mut self,
        actor_count: usize,
        live_actors: &Vec<bool>,
        writer_actor: usize,
        op_id: usize,
        when_tag: usize,
        is_late: bool,
    ) -> (out: Option<(usize, Vec<(usize, usize)>)>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).max_relay_passes_view() == old(self).max_relay_passes_view(),
            final(self).declared_writes_view() == old(self).declared_writes_view(),
            final(self).approved_writes_view() == old(self).approved_writes_view(),
            final(self).approved_reads_view() == old(self).approved_reads_view(),
            final(self).declared_invalidations_view() == old(self).declared_invalidations_view(),
            final(self).approved_invalidations_view() == old(self).approved_invalidations_view(),
            final(self).flow_graph_relays_view() == old(self).flow_graph_relays_view(),
            match out {
                Some((seq_num, targets)) => live_actors@.len() == actor_count
                    && writer_actor < actor_count
                    && live_actors@[writer_actor as int]
                    && old(self).relay_passes_view() < old(self).max_relay_passes_view()
                    && old(self).relay_seq_view() < usize::MAX
                    && final(self).relay_seq_view() == old(self).relay_seq_view() + 1
                    && final(self).relay_passes_view() == old(self).relay_passes_view() + 1
                    && seq_num == final(self).relay_seq_view()
                    && (forall|k: int|
                        0 <= k < targets@.len() ==> invalidation_target_valid(
                            actor_count,
                            live_actors@,
                            old(self).declared_invalidations_view(),
                            old(self).approved_invalidations_view(),
                            writer_actor,
                            op_id,
                            when_tag,
                            is_late,
                            #[trigger] targets@[k],
                        ))
                    && (forall|edge: InvalidationEdge|
                        #[trigger] invalidation_edge_active(
                            actor_count,
                            live_actors@,
                            old(self).declared_invalidations_view(),
                            old(self).approved_invalidations_view(),
                            writer_actor,
                            op_id,
                            when_tag,
                            is_late,
                            edge,
                        ) ==> targets@.contains((edge.reader_actor, edge.query_id)))
                    && (forall|k: int|
                        0 <= k < targets@.len() ==> relay_edge_in_flow_graph(
                            final(self).flow_graph_relays_view(),
                            RelayEdge {
                                kind: RELAY_KIND_INVALIDATION,
                                writer_actor,
                                reader_actor: (#[trigger] targets@[k]).0,
                                channel_id: op_id,
                                sub_id: targets@[k].1,
                            },
                        ))
                    && (forall|r: usize, q: usize|
                        #[trigger] targets@.contains((r, q)) ==> relay_edge_in_flow_graph(
                            final(self).flow_graph_relays_view(),
                            RelayEdge {
                                kind: RELAY_KIND_INVALIDATION,
                                writer_actor,
                                reader_actor: r,
                                channel_id: op_id,
                                sub_id: q,
                            },
                        )),
                None => !(live_actors@.len() == actor_count
                    && writer_actor < actor_count
                    && live_actors@[writer_actor as int]
                    && old(self).relay_passes_view() < old(self).max_relay_passes_view()
                    && old(self).relay_seq_view() < usize::MAX)
                    && final(self).relay_seq_view() == old(self).relay_seq_view()
                    && final(self).relay_passes_view() == old(self).relay_passes_view(),
            },
    {
        let out = self.router.route_invalidation(
            actor_count,
            live_actors,
            &self.declared_invalidations,
            &self.approved_invalidations,
            writer_actor,
            op_id,
            when_tag,
            is_late,
        );
        proof {
            if let Some((_, targets)) = &out {
                assert forall|k: int|
                    0 <= k < targets@.len() implies relay_edge_in_flow_graph(
                        self.flow_graph_relays@,
                        RelayEdge {
                            kind: RELAY_KIND_INVALIDATION,
                            writer_actor,
                            reader_actor: (#[trigger] targets@[k]).0,
                            channel_id: op_id,
                            sub_id: targets@[k].1,
                        },
                    ) by {
                    routed_invalidation_covered_by_flow_graph(
                        actor_count,
                        live_actors@,
                        self.declared_invalidations@,
                        self.approved_invalidations@,
                        self.flow_graph_relays@,
                        writer_actor,
                        op_id,
                        when_tag,
                        is_late,
                        targets@[k],
                    );
                }
                assert forall|r: usize, q: usize|
                    #[trigger] targets@.contains((r, q)) implies relay_edge_in_flow_graph(
                        self.flow_graph_relays@,
                        RelayEdge {
                            kind: RELAY_KIND_INVALIDATION,
                            writer_actor,
                            reader_actor: r,
                            channel_id: op_id,
                            sub_id: q,
                        },
                    ) by {
                    let k = choose|k: int| 0 <= k < targets@.len() && targets@[k] == (r, q);
                    assert(targets@[k] == (r, q));
                }
            }
        }
        out
    }
}

} // verus!
