//! FG-07 certifying check for the bridge's name interner table.
//!
//! The interner assigns each distinct name a `usize` identifier and keeps the
//! UTF-8 bytes of identifier `i` at `table[i]`. A caller-supplied ordering is
//! an untrusted certificate: it is accepted only if it visits every identifier
//! and the bytes it visits are strictly increasing, which proves no two
//! identifiers share one byte sequence (so equality of names is preserved).
use crate::certificate::Check;
use vstd::prelude::*;

verus! {

pub open spec fn lex_less(a: Seq<u8>, b: Seq<u8>) -> bool
    decreases a.len(),
{
    if a.len() == 0 { b.len() > 0 }
    else if b.len() == 0 { false }
    else if a[0] != b[0] { a[0] < b[0] }
    else { lex_less(a.drop_first(), b.drop_first()) }
}

/// Distinct identifiers never alias one byte sequence.
pub open spec fn byte_table_injective(table: Seq<Vec<u8>>) -> bool {
    forall|i: int, j: int| 0 <= i < table.len() && 0 <= j < table.len()
        && #[trigger] table[i]@ == #[trigger] table[j]@ ==> i == j
}

pub open spec fn sorted_at(table: Seq<Vec<u8>>, order: Seq<usize>, k: int) -> bool {
    lex_less(table[order[k] as int]@, table[order[k + 1] as int]@)
}

proof fn lex_irreflexive(a: Seq<u8>)
    ensures !lex_less(a, a),
    decreases a.len(),
{
    if a.len() > 0 { lex_irreflexive(a.drop_first()); }
}

proof fn lex_transitive(a: Seq<u8>, b: Seq<u8>, c: Seq<u8>)
    requires lex_less(a, b), lex_less(b, c),
    ensures lex_less(a, c),
    decreases a.len(),
{
    if a.len() > 0 && b.len() > 0 && c.len() > 0 && a[0] == b[0] && b[0] == c[0] {
        lex_transitive(a.drop_first(), b.drop_first(), c.drop_first());
    }
}

proof fn sorted_pairwise(table: Seq<Vec<u8>>, order: Seq<usize>, p: int, q: int)
    requires
        0 <= p < q < order.len(),
        forall|k: int| 0 <= k < order.len() - 1 ==> #[trigger] sorted_at(table, order, k),
    ensures lex_less(table[order[p] as int]@, table[order[q] as int]@),
    decreases q - p,
{
    assert(sorted_at(table, order, q - 1));
    if q > p + 1 {
        sorted_pairwise(table, order, p, q - 1);
        lex_transitive(table[order[p] as int]@, table[order[q - 1] as int]@, table[order[q] as int]@);
    }
}

fn bytes_less(a: &Vec<u8>, b: &Vec<u8>) -> (less: bool)
    ensures less == lex_less(a@, b@),
{
    proof {
        assert(a@.skip(0) =~= a@);
        assert(b@.skip(0) =~= b@);
    }
    let mut i = 0;
    while i < a.len() && i < b.len()
        invariant
            i <= a.len(), i <= b.len(),
            lex_less(a@, b@) == lex_less(a@.skip(i as int), b@.skip(i as int)),
        decreases a.len() - i,
    {
        proof {
            assert(a@.skip(i as int)[0] == a@[i as int]);
            assert(b@.skip(i as int)[0] == b@[i as int]);
        }
        if a[i] != b[i] { return a[i] < b[i]; }
        proof {
            assert(a@.skip(i as int).drop_first() =~= a@.skip(i as int + 1));
            assert(b@.skip(i as int).drop_first() =~= b@.skip(i as int + 1));
        }
        i += 1;
    }
    i < b.len()
}

/// FG-07: fails closed on a wrong-length, out-of-range, unsorted, duplicate,
/// incomplete or over-budget certificate. `Exhausted` is never acceptance.
pub fn check_byte_table_injective(table: &Vec<Vec<u8>>, order: &Vec<usize>, work_limit: usize)
    -> (result: Check)
    ensures result == Check::Accepted ==> byte_table_injective(table@),
{
    let n = table.len();
    if order.len() != n { return Check::Rejected; }
    let mut left = work_limit;
    if n > left { return Check::Exhausted; }
    left -= n;
    let mut k = 0;
    while k < n
        invariant
            n == table.len(), n == order.len(), k <= n,
            forall|j: int| 0 <= j < k ==> (#[trigger] order@[j]) < n,
            forall|j: int| 0 <= j < k - 1 ==> #[trigger] sorted_at(table@, order@, j),
        decreases n - k,
    {
        if order[k] >= n { return Check::Rejected; }
        if k > 0 {
            let a = &table[order[k - 1]];
            let b = &table[order[k]];
            let cost = if a.len() < b.len() { a.len() } else { b.len() };
            if cost >= left { return Check::Exhausted; }
            left -= cost + 1;
            if !bytes_less(a, b) { return Check::Rejected; }
            proof { assert(sorted_at(table@, order@, k as int - 1)); }
        }
        k += 1;
    }
    let mut rank: Vec<usize> = Vec::new();
    let mut filled: Vec<bool> = Vec::new();
    let mut i = 0;
    while i < n
        invariant
            n == table.len(), n == order.len(),
            forall|j: int| 0 <= j < n ==> (#[trigger] order@[j]) < n,
            forall|j: int| 0 <= j < n - 1 ==> #[trigger] sorted_at(table@, order@, j),
            i <= n, rank.len() == i, filled.len() == i,
            forall|j: int| 0 <= j < i ==> !(#[trigger] filled@[j]),
        decreases n - i,
    {
        rank.push(0);
        filled.push(false);
        i += 1;
    }
    let mut k = 0;
    while k < n
        invariant
            n == table.len(), n == order.len(), k <= n, rank.len() == n, filled.len() == n,
            forall|j: int| 0 <= j < n - 1 ==> #[trigger] sorted_at(table@, order@, j),
            forall|j: int| 0 <= j < n ==> (#[trigger] order@[j]) < n,
            forall|id: int| 0 <= id < n && #[trigger] filled@[id]
                ==> rank@[id] < k && order@[rank@[id] as int] == id,
        decreases n - k,
    {
        let id = order[k];
        rank.set(id, k);
        filled.set(id, true);
        k += 1;
    }
    let mut i = 0;
    while i < n
        invariant
            n == table.len(), n == order.len(), i <= n, rank.len() == n, filled.len() == n,
            forall|j: int| 0 <= j < n - 1 ==> #[trigger] sorted_at(table@, order@, j),
            forall|id: int| 0 <= id < n && #[trigger] filled@[id]
                ==> rank@[id] < n && order@[rank@[id] as int] == id,
            forall|id: int| 0 <= id < i ==> #[trigger] filled@[id],
        decreases n - i,
    {
        if !filled[i] { return Check::Rejected; }
        i += 1;
    }
    proof {
        assert forall|a: int, b: int| 0 <= a < table@.len() && 0 <= b < table@.len()
            && #[trigger] table@[a]@ == #[trigger] table@[b]@ implies a == b by {
            assert(filled@[a] && filled@[b]);
            let p = rank@[a] as int;
            let q = rank@[b] as int;
            if a != b {
                lex_irreflexive(table@[a]@);
                if p < q { sorted_pairwise(table@, order@, p, q); }
                else { sorted_pairwise(table@, order@, q, p); }
            }
        }
    }
    Check::Accepted
}

}
