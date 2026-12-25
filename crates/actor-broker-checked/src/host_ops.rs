//! AI-02: Per-actor host-operation allowlist enforcement, actor-scoped
//! preference key canonical encoding (B08), and relay-gated application
//! preference admission.
use vstd::prelude::*;

verus! {

/// Maximum raw key length admitted by `encode_pref_key`.
pub const MAX_PREF_KEY_BYTES: usize = 1024;

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct HostOpGrant {
    pub actor_id: usize,
    pub op_kind: usize,
    pub target_id: usize,
}

#[derive(Debug)]
pub struct HostOpPolicy {
    pub declared: Vec<HostOpGrant>,
    pub approved: Vec<HostOpGrant>,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct AppPrefGrant {
    pub actor_id: usize,
    pub key_id: usize,
    pub write: bool,
}

/// Independent host-op authorization predicate: actor must be live and the
/// exact grant must belong to both the declared and operator-approved tables.
pub open spec fn host_op_permitted(
    policy: &HostOpPolicy,
    actor_live: bool,
    grant: HostOpGrant,
) -> bool {
    actor_live && policy.declared@.contains(grant) && policy.approved@.contains(grant)
}

/// Exact slot-witnessed host-op admission predicate.
pub open spec fn host_op_admitted_at(
    policy: &HostOpPolicy,
    actor_live: bool,
    grant: HostOpGrant,
    declared_slot: usize,
    approved_slot: usize,
) -> bool {
    actor_live
        && declared_slot < policy.declared@.len()
        && approved_slot < policy.approved@.len()
        && policy.declared@[declared_slot as int] == grant
        && policy.approved@[approved_slot as int] == grant
}

pub fn host_op_grant_equal(a: &HostOpGrant, b: &HostOpGrant) -> (equal: bool)
    ensures
        equal == (*a == *b),
{
    a.actor_id == b.actor_id && a.op_kind == b.op_kind && a.target_id == b.target_id
}

/// Constant-time dual-approval + liveness gate for host operations.
pub fn admit_host_op(
    policy: &HostOpPolicy,
    actor_live: bool,
    grant: &HostOpGrant,
    declared_slot: usize,
    approved_slot: usize,
) -> (ok: bool)
    ensures
        ok == host_op_admitted_at(policy, actor_live, *grant, declared_slot, approved_slot),
        ok ==> host_op_permitted(policy, actor_live, *grant),
{
    if !actor_live
        || declared_slot >= policy.declared.len()
        || approved_slot >= policy.approved.len()
    {
        return false;
    }
    host_op_grant_equal(&policy.declared[declared_slot], grant)
        && host_op_grant_equal(&policy.approved[approved_slot], grant)
}

// ---------------------------------------------------------------------------
// Actor-scoped preference key encoding (B08): fixed 8-byte LE actor_id prefix
// followed by raw key bytes (bounded by MAX_PREF_KEY_BYTES).

pub open spec fn u64_le(x: u64) -> Seq<u8> {
    seq![
        (x & 0xff) as u8,
        ((x >> 8u64) & 0xff) as u8,
        ((x >> 16u64) & 0xff) as u8,
        ((x >> 24u64) & 0xff) as u8,
        ((x >> 32u64) & 0xff) as u8,
        ((x >> 40u64) & 0xff) as u8,
        ((x >> 48u64) & 0xff) as u8,
        ((x >> 56u64) & 0xff) as u8,
    ]
}

pub open spec fn le_u64(
    b0: u8,
    b1: u8,
    b2: u8,
    b3: u8,
    b4: u8,
    b5: u8,
    b6: u8,
    b7: u8,
) -> u64 {
    (b0 as u64)
        | ((b1 as u64) << 8u64)
        | ((b2 as u64) << 16u64)
        | ((b3 as u64) << 24u64)
        | ((b4 as u64) << 32u64)
        | ((b5 as u64) << 40u64)
        | ((b6 as u64) << 48u64)
        | ((b7 as u64) << 56u64)
}

pub open spec fn pref_key_spec(actor_id: usize, key: Seq<u8>) -> Seq<u8> {
    u64_le(actor_id as u64) + key
}

proof fn lemma_u64_le_roundtrip(x: u64)
    ensures
        le_u64(
            u64_le(x)[0],
            u64_le(x)[1],
            u64_le(x)[2],
            u64_le(x)[3],
            u64_le(x)[4],
            u64_le(x)[5],
            u64_le(x)[6],
            u64_le(x)[7],
        ) == x,
{
    let b0 = (x & 0xff) as u8;
    let b1 = ((x >> 8u64) & 0xff) as u8;
    let b2 = ((x >> 16u64) & 0xff) as u8;
    let b3 = ((x >> 24u64) & 0xff) as u8;
    let b4 = ((x >> 32u64) & 0xff) as u8;
    let b5 = ((x >> 40u64) & 0xff) as u8;
    let b6 = ((x >> 48u64) & 0xff) as u8;
    let b7 = ((x >> 56u64) & 0xff) as u8;
    assert(((b0 as u64)
        | ((b1 as u64) << 8u64)
        | ((b2 as u64) << 16u64)
        | ((b3 as u64) << 24u64)
        | ((b4 as u64) << 32u64)
        | ((b5 as u64) << 40u64)
        | ((b6 as u64) << 48u64)
        | ((b7 as u64) << 56u64)) == x) by (bit_vector)
        requires
            b0 == (x & 0xff) as u8,
            b1 == ((x >> 8u64) & 0xff) as u8,
            b2 == ((x >> 16u64) & 0xff) as u8,
            b3 == ((x >> 24u64) & 0xff) as u8,
            b4 == ((x >> 32u64) & 0xff) as u8,
            b5 == ((x >> 40u64) & 0xff) as u8,
            b6 == ((x >> 48u64) & 0xff) as u8,
            b7 == ((x >> 56u64) & 0xff) as u8,
    ;
}

/// Canonical actor-scoped preference key encoder: 8-byte LE `actor_id` prefix
/// followed by `key` bytes. Rejects keys longer than `MAX_PREF_KEY_BYTES`.
#[allow(clippy::vec_init_then_push)]
pub fn encode_pref_key(actor_id: usize, key: &Vec<u8>) -> (out: Option<Vec<u8>>)
    ensures
        match out {
            Some(bytes) => key@.len() <= MAX_PREF_KEY_BYTES
                && bytes@ == pref_key_spec(actor_id, key@),
            None => key@.len() > MAX_PREF_KEY_BYTES,
        },
{
    if key.len() > MAX_PREF_KEY_BYTES {
        return None;
    }
    let v: u64 = actor_id as u64;
    let mut out: Vec<u8> = Vec::new();
    out.push((v & 0xff) as u8);
    out.push(((v >> 8u64) & 0xff) as u8);
    out.push(((v >> 16u64) & 0xff) as u8);
    out.push(((v >> 24u64) & 0xff) as u8);
    out.push(((v >> 32u64) & 0xff) as u8);
    out.push(((v >> 40u64) & 0xff) as u8);
    out.push(((v >> 48u64) & 0xff) as u8);
    out.push(((v >> 56u64) & 0xff) as u8);
    let ghost prefix = out@;
    proof {
        assert(prefix =~= u64_le(actor_id as u64));
    }
    let mut i: usize = 0;
    while i < key.len()
        invariant
            i <= key.len(),
            out@ == prefix + key@.subrange(0, i as int),
            prefix == u64_le(actor_id as u64),
        decreases key.len() - i,
    {
        out.push(key[i]);
        proof {
            assert(prefix + key@.subrange(0, i as int + 1)
                =~= (prefix + key@.subrange(0, i as int)).push(key@[i as int]));
        }
        i += 1;
    }
    proof {
        assert(key@.subrange(0, key@.len() as int) =~= key@);
        assert(out@ =~= pref_key_spec(actor_id, key@));
    }
    Some(out)
}

/// Injectivity of canonical actor-scoped preference keys: equal encoded keys
/// imply identical actor identities and identical raw key byte sequences.
pub proof fn pref_key_injective(
    a1: usize,
    k1: Seq<u8>,
    a2: usize,
    k2: Seq<u8>,
    out1: Seq<u8>,
    out2: Seq<u8>,
)
    requires
        out1 == pref_key_spec(a1, k1),
        out2 == pref_key_spec(a2, k2),
        out1 == out2,
    ensures
        a1 == a2,
        k1 == k2,
{
    let p1 = u64_le(a1 as u64);
    let p2 = u64_le(a2 as u64);
    assert(p1.len() == 8 && p2.len() == 8);
    assert(out1.subrange(0, 8) =~= p1);
    assert(out2.subrange(0, 8) =~= p2);
    assert(p1 == p2);
    lemma_u64_le_roundtrip(a1 as u64);
    lemma_u64_le_roundtrip(a2 as u64);
    assert((a1 as u64) == (a2 as u64));
    assert(a1 == a2);
    assert(out1.subrange(8, out1.len() as int) =~= k1);
    assert(out2.subrange(8, out2.len() as int) =~= k2);
    assert(k1 =~= k2);
}

// ---------------------------------------------------------------------------
// Relay-gated application preference scope admission.

pub open spec fn app_pref_permitted(
    declared: Seq<AppPrefGrant>,
    approved: Seq<AppPrefGrant>,
    actor_live: bool,
    grant: AppPrefGrant,
) -> bool {
    actor_live && declared.contains(grant) && approved.contains(grant)
}

pub open spec fn app_pref_admitted_at(
    declared: Seq<AppPrefGrant>,
    approved: Seq<AppPrefGrant>,
    actor_live: bool,
    grant: AppPrefGrant,
    declared_slot: usize,
    approved_slot: usize,
) -> bool {
    actor_live
        && declared_slot < declared.len()
        && approved_slot < approved.len()
        && declared[declared_slot as int] == grant
        && approved[approved_slot as int] == grant
}

pub fn app_pref_grant_equal(a: &AppPrefGrant, b: &AppPrefGrant) -> (equal: bool)
    ensures
        equal == (*a == *b),
{
    a.actor_id == b.actor_id && a.key_id == b.key_id && a.write == b.write
}

/// Constant-time dual-approval + liveness gate for application-scoped
/// preference reads and writes.
pub fn admit_app_pref(
    declared: &Vec<AppPrefGrant>,
    approved: &Vec<AppPrefGrant>,
    actor_live: bool,
    grant: &AppPrefGrant,
    declared_slot: usize,
    approved_slot: usize,
) -> (ok: bool)
    ensures
        ok == app_pref_admitted_at(
            declared@,
            approved@,
            actor_live,
            *grant,
            declared_slot,
            approved_slot,
        ),
        ok ==> app_pref_permitted(declared@, approved@, actor_live, *grant),
{
    if !actor_live || declared_slot >= declared.len() || approved_slot >= approved.len() {
        return false;
    }
    app_pref_grant_equal(&declared[declared_slot], grant)
        && app_pref_grant_equal(&approved[approved_slot], grant)
}

} // verus!
