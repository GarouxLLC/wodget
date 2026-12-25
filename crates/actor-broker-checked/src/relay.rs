//! AI-05 (B06 store-write relay & B07 invalidation relay with zero reverse
//! channel) and AI-06 (broker-to-flow-graph relay soundness bridge).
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

} // verus!
