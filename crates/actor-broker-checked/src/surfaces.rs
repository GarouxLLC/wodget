//! AI-03: Surface slot table bijection, non-nesting enforcement, DOM operation
//! ownership gating, and injective scope-local identifier encoding.
use vstd::prelude::*;

verus! {

/// Maximum number of declared actor surface slots.
pub const MAX_SLOTS: usize = 1023;

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct SlotEntry {
    pub slot_id: usize,
    pub actor_idx: usize,
    pub parent_slot: Option<usize>,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum DomOpKind {
    Patch,
    Focus,
    ScrollTo,
    DragDrop,
    Popover,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct NodeOwnership {
    pub node_id: usize,
    pub slot_id: usize,
    pub actor_idx: usize,
}

pub open spec fn slot_id_declared(slots: Seq<SlotEntry>, id: usize) -> bool {
    exists|k: int| 0 <= k < slots.len() && (#[trigger] slots[k]).slot_id == id
}

/// Complete surface slot table validity predicate:
/// 1. At least one actor exists (`actor_count > 0`) and `slots.len() <= MAX_SLOTS`.
/// 2. Every slot's `actor_idx < actor_count`.
/// 3. `slot_id` values are pairwise distinct (functional ownership `slot_id -> actor_idx`).
/// 4. No slot's `parent_slot` refers to any declared slot (no self, cross-slot, or cross-actor nesting).
/// 5. No pair `(a, b)` in `nested_pairs` has both `a` and `b` declared in `slots`.
pub open spec fn slot_table_valid(
    actor_count: usize,
    slots: Seq<SlotEntry>,
    nested_pairs: Seq<(usize, usize)>,
) -> bool {
    actor_count > 0
        && slots.len() <= MAX_SLOTS
        && (forall|i: int| 0 <= i < slots.len() ==> (#[trigger] slots[i]).actor_idx < actor_count)
        && (forall|i: int, j: int|
            0 <= i < j < slots.len() ==> (#[trigger] slots[i]).slot_id != (#[trigger] slots[j]).slot_id)
        && (forall|i: int|
            0 <= i < slots.len() ==> match (#[trigger] slots[i]).parent_slot {
                None => true,
                Some(p) => !slot_id_declared(slots, p),
            })
        && (forall|p: int|
            0 <= p < nested_pairs.len() ==> !(slot_id_declared(slots, (#[trigger] nested_pairs[p]).0)
                && slot_id_declared(slots, nested_pairs[p].1)))
}

fn contains_slot_id(slots: &Vec<SlotEntry>, id: usize) -> (found: bool)
    ensures
        found == slot_id_declared(slots@, id),
{
    let mut i: usize = 0;
    while i < slots.len()
        invariant
            i <= slots.len(),
            forall|k: int| 0 <= k < i ==> (#[trigger] slots@[k]).slot_id != id,
        decreases slots.len() - i,
    {
        if slots[i].slot_id == id {
            return true;
        }
        i += 1;
    }
    false
}

/// Exact validator for surface slot tables and nesting pairs.
pub fn validate_slot_table(
    actor_count: usize,
    slots: &Vec<SlotEntry>,
    nested_pairs: &Vec<(usize, usize)>,
) -> (ok: bool)
    ensures
        ok == slot_table_valid(actor_count, slots@, nested_pairs@),
{
    if actor_count == 0 || slots.len() > MAX_SLOTS {
        return false;
    }
    let mut i: usize = 0;
    while i < slots.len()
        invariant
            actor_count > 0,
            slots.len() <= MAX_SLOTS,
            i <= slots.len(),
            forall|a: int| 0 <= a < i ==> (#[trigger] slots@[a]).actor_idx < actor_count,
            forall|a: int, b: int|
                0 <= a < i && a < b < slots.len()
                    ==> (#[trigger] slots@[a]).slot_id != (#[trigger] slots@[b]).slot_id,
            forall|a: int|
                0 <= a < i ==> match (#[trigger] slots@[a]).parent_slot {
                    None => true,
                    Some(p) => !slot_id_declared(slots@, p),
                },
        decreases slots.len() - i,
    {
        let entry = slots[i];
        if entry.actor_idx >= actor_count {
            proof {
                assert(slots@[i as int].actor_idx >= actor_count);
            }
            return false;
        }
        if let Some(parent_id) = entry.parent_slot {
            if contains_slot_id(slots, parent_id) {
                proof {
                    assert(slots@[i as int].parent_slot == Some(parent_id));
                    assert(slot_id_declared(slots@, parent_id));
                }
                return false;
            }
        }
        let mut j: usize = i + 1;
        while j < slots.len()
            invariant
                i < slots.len(),
                i + 1 <= j <= slots.len(),
                entry == slots@[i as int],
                forall|b: int|
                    i < b < j ==> slots@[i as int].slot_id != (#[trigger] slots@[b]).slot_id,
            decreases slots.len() - j,
        {
            if entry.slot_id == slots[j].slot_id {
                proof {
                    assert(slots@[i as int].slot_id == slots@[j as int].slot_id);
                }
                return false;
            }
            j += 1;
        }
        i += 1;
    }

    let mut p: usize = 0;
    while p < nested_pairs.len()
        invariant
            p <= nested_pairs.len(),
            forall|q: int|
                0 <= q < p ==> !(slot_id_declared(slots@, (#[trigger] nested_pairs@[q]).0)
                    && slot_id_declared(slots@, nested_pairs@[q].1)),
        decreases nested_pairs.len() - p,
    {
        let (a, b) = nested_pairs[p];
        if contains_slot_id(slots, a) && contains_slot_id(slots, b) {
            proof {
                assert(nested_pairs@[p as int] == (a, b));
                assert(slot_id_declared(slots@, nested_pairs@[p as int].0)
                    && slot_id_declared(slots@, nested_pairs@[p as int].1));
            }
            return false;
        }
        p += 1;
    }

    true
}

/// In any valid slot table, a `slot_id` maps uniquely to a single index and
/// owning actor.
pub proof fn valid_slot_table_unique_owner(
    actor_count: usize,
    slots: Seq<SlotEntry>,
    nested_pairs: Seq<(usize, usize)>,
    i: int,
    j: int,
)
    requires
        slot_table_valid(actor_count, slots, nested_pairs),
        0 <= i < slots.len(),
        0 <= j < slots.len(),
        slots[i].slot_id == slots[j].slot_id,
    ensures
        i == j,
        slots[i].actor_idx == slots[j].actor_idx,
{
    if i < j {
        assert(slots[i].slot_id != slots[j].slot_id);
    } else if j < i {
        assert(slots[j].slot_id != slots[i].slot_id);
    }
}

/// DOM operation ownership predicate.
pub open spec fn dom_op_admitted(
    slots: Seq<SlotEntry>,
    nodes: Seq<NodeOwnership>,
    acting_actor: usize,
    actor_live: bool,
    op: DomOpKind,
    target_node_id: usize,
    target_node_slot: usize,
    owner_slot_idx: usize,
) -> bool {
    let _ = op;
    actor_live
        && target_node_slot < nodes.len()
        && owner_slot_idx < slots.len()
        && nodes[target_node_slot as int].node_id == target_node_id
        && nodes[target_node_slot as int].actor_idx == acting_actor
        && slots[owner_slot_idx as int].slot_id == nodes[target_node_slot as int].slot_id
        && slots[owner_slot_idx as int].actor_idx == acting_actor
}

/// Constant-time DOM operation ownership gate: requires the acting actor to be
/// live, the target node slot to match `target_node_id`, and both the target
/// node and its surface slot to belong to `acting_actor`.
#[allow(clippy::too_many_arguments)]
pub fn admit_dom_op(
    slots: &Vec<SlotEntry>,
    nodes: &Vec<NodeOwnership>,
    acting_actor: usize,
    actor_live: bool,
    op: DomOpKind,
    target_node_id: usize,
    target_node_slot: usize,
    owner_slot_idx: usize,
) -> (ok: bool)
    ensures
        ok == dom_op_admitted(
            slots@,
            nodes@,
            acting_actor,
            actor_live,
            op,
            target_node_id,
            target_node_slot,
            owner_slot_idx,
        ),
        ok ==> (actor_live
            && target_node_slot < nodes@.len()
            && owner_slot_idx < slots@.len()
            && nodes@[target_node_slot as int].node_id == target_node_id
            && nodes@[target_node_slot as int].actor_idx == acting_actor
            && slots@[owner_slot_idx as int].slot_id == nodes@[target_node_slot as int].slot_id
            && slots@[owner_slot_idx as int].actor_idx == acting_actor),
{
    let _ = op;
    if !actor_live || target_node_slot >= nodes.len() || owner_slot_idx >= slots.len() {
        return false;
    }
    let node = nodes[target_node_slot];
    let slot = slots[owner_slot_idx];
    node.node_id == target_node_id
        && node.actor_idx == acting_actor
        && slot.slot_id == node.slot_id
        && slot.actor_idx == acting_actor
}

// ---------------------------------------------------------------------------
// Injective scope-local ID encoding: fixed 3 x 4-byte u32 LE (12 bytes).

pub open spec fn valid_u32_usize(x: usize) -> bool {
    x <= 0xffff_ffff
}

pub open spec fn u32_le(x: u32) -> Seq<u8> {
    seq![
        (x & 0xff) as u8,
        ((x >> 8u32) & 0xff) as u8,
        ((x >> 16u32) & 0xff) as u8,
        ((x >> 24u32) & 0xff) as u8,
    ]
}

pub open spec fn le_u32(b0: u8, b1: u8, b2: u8, b3: u8) -> u32 {
    (b0 as u32) | ((b1 as u32) << 8u32) | ((b2 as u32) << 16u32) | ((b3 as u32) << 24u32)
}

pub open spec fn scope_local_id_spec(
    actor_idx: usize,
    surface_idx: usize,
    local_id: usize,
) -> Seq<u8> {
    u32_le(actor_idx as u32) + u32_le(surface_idx as u32) + u32_le(local_id as u32)
}

proof fn lemma_u32_le_roundtrip(x: u32)
    ensures
        le_u32(u32_le(x)[0], u32_le(x)[1], u32_le(x)[2], u32_le(x)[3]) == x,
{
    let b0 = (x & 0xff) as u8;
    let b1 = ((x >> 8u32) & 0xff) as u8;
    let b2 = ((x >> 16u32) & 0xff) as u8;
    let b3 = ((x >> 24u32) & 0xff) as u8;
    assert(((b0 as u32)
        | ((b1 as u32) << 8u32)
        | ((b2 as u32) << 16u32)
        | ((b3 as u32) << 24u32)) == x) by (bit_vector)
        requires
            b0 == (x & 0xff) as u8,
            b1 == ((x >> 8u32) & 0xff) as u8,
            b2 == ((x >> 16u32) & 0xff) as u8,
            b3 == ((x >> 24u32) & 0xff) as u8,
    ;
}

fn push_u32_le(out: &mut Vec<u8>, value: u32)
    ensures
        final(out)@ == old(out)@ + u32_le(value),
{
    out.push((value & 0xff) as u8);
    out.push(((value >> 8u32) & 0xff) as u8);
    out.push(((value >> 16u32) & 0xff) as u8);
    out.push(((value >> 24u32) & 0xff) as u8);
    proof {
        assert(final(out)@ =~= old(out)@ + u32_le(value));
    }
}

/// Encodes `(actor_idx, surface_idx, local_id)` as 12 little-endian bytes.
/// Rejects any component exceeding `u32::MAX`.
pub fn encode_scope_local_id(
    actor_idx: usize,
    surface_idx: usize,
    local_id: usize,
) -> (out: Option<Vec<u8>>)
    ensures
        match out {
            Some(bytes) => valid_u32_usize(actor_idx)
                && valid_u32_usize(surface_idx)
                && valid_u32_usize(local_id)
                && bytes@ == scope_local_id_spec(actor_idx, surface_idx, local_id)
                && bytes@.len() == 12,
            None => !(valid_u32_usize(actor_idx)
                && valid_u32_usize(surface_idx)
                && valid_u32_usize(local_id)),
        },
{
    if actor_idx as u64 > 0xffff_ffffu64
        || surface_idx as u64 > 0xffff_ffffu64
        || local_id as u64 > 0xffff_ffffu64
    {
        return None;
    }
    let mut out: Vec<u8> = Vec::new();
    push_u32_le(&mut out, actor_idx as u32);
    push_u32_le(&mut out, surface_idx as u32);
    push_u32_le(&mut out, local_id as u32);
    proof {
        assert(out@ =~= scope_local_id_spec(actor_idx, surface_idx, local_id));
    }
    Some(out)
}

/// Injectivity of `scope_local_id`: equal encoded byte sequences imply
/// identical `(actor_idx, surface_idx, local_id)` triples.
pub proof fn scope_local_id_injective(
    a1: usize,
    s1: usize,
    l1: usize,
    a2: usize,
    s2: usize,
    l2: usize,
    out1: Seq<u8>,
    out2: Seq<u8>,
)
    requires
        valid_u32_usize(a1) && valid_u32_usize(s1) && valid_u32_usize(l1),
        valid_u32_usize(a2) && valid_u32_usize(s2) && valid_u32_usize(l2),
        out1 == scope_local_id_spec(a1, s1, l1),
        out2 == scope_local_id_spec(a2, s2, l2),
        out1 == out2,
    ensures
        a1 == a2,
        s1 == s2,
        l1 == l2,
{
    assert(out1.subrange(0, 4) =~= u32_le(a1 as u32));
    assert(out2.subrange(0, 4) =~= u32_le(a2 as u32));
    assert(out1.subrange(4, 8) =~= u32_le(s1 as u32));
    assert(out2.subrange(4, 8) =~= u32_le(s2 as u32));
    assert(out1.subrange(8, 12) =~= u32_le(l1 as u32));
    assert(out2.subrange(8, 12) =~= u32_le(l2 as u32));
    lemma_u32_le_roundtrip(a1 as u32);
    lemma_u32_le_roundtrip(a2 as u32);
    lemma_u32_le_roundtrip(s1 as u32);
    lemma_u32_le_roundtrip(s2 as u32);
    lemma_u32_le_roundtrip(l1 as u32);
    lemma_u32_le_roundtrip(l2 as u32);
    assert((a1 as u32) == (a2 as u32));
    assert((s1 as u32) == (s2 as u32));
    assert((l1 as u32) == (l2 as u32));
}

} // verus!
