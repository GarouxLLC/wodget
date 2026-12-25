//! FM-05 verified, panic-free, bounded little-endian binary wire codec core.
//!
//! The same source is checked by Verus and compiled unmodified into
//! `fetch_broker_wasm`. Every `usize` identifier, index and count travels as a
//! little-endian `u32`; vectors are count-prefixed and bounded by
//! `MAX_VEC_LEN`; byte strings are length-prefixed and bounded by
//! `MAX_INPUT_BYTES`. Decoders are proved equal to the pure `parse_*`
//! specifications, which are proved sound (every accepted input is the exact
//! canonical encoding) and complete (every bounded value round-trips). Exact
//! decoders reject any trailing byte.
use crate::dispatch::{Field, FieldRule, Invocation, Plan, Request};
use crate::effect_plan::Grant;
use crate::mediation::Observation;
use vstd::prelude::*;
use vstd::slice::{slice_subrange, slice_to_vec};

verus! {

pub const MAX_INPUT_BYTES: usize = 1048576;
pub const MAX_VEC_LEN: usize = 4096;

pub const ERR_TRUNCATED: i32 = -3;
pub const ERR_INVALID_TAG: i32 = -4;
pub const ERR_TRAILING_BYTES: i32 = -5;
pub const ERR_LIMIT_EXCEEDED: i32 = -6;

pub const OBS_DENIED: u8 = 0;
pub const OBS_INCOMPLETE: u8 = 1;
pub const OBS_VALUE: u8 = 2;
pub const OBS_OPENED: u8 = 3;
pub const OBS_DISPATCH: u8 = 4;
pub const OBS_RETURNED: u8 = 5;
pub const OBS_DELIVERED: u8 = 6;
pub const OBS_CANCELLED: u8 = 7;
pub const OBS_DISPOSED: u8 = 8;
pub const OBS_REPLACED: u8 = 9;

/// Printable `'-'` (0x2D): an omitted optional query parameter.
pub const QUERY_OPT_ABSENT_PREFIX: u8 = 45;
/// Printable `'='` (0x3D): prefix of a present optional query parameter value.
pub const QUERY_OPT_PRESENT_PREFIX: u8 = 61;

/// Reserved origin sentinel for unapproved / local-only unissuable plans.
pub const ORIGIN_NONE: usize = 0;
/// Uninhabited method sentinel (`> 4`).
pub const METHOD_NONE: u8 = 255;
/// Uninhabited credentials sentinel (`> 1`).
pub const CREDENTIALS_NONE: u8 = 255;

// ---------------------------------------------------------------------------
// Byte-sequence positioning.

/// `e` occurs in `s` starting at `p`.
pub open spec fn at(s: Seq<u8>, p: int, e: Seq<u8>) -> bool {
    0 <= p && p + e.len() <= s.len() && s.subrange(p, p + e.len()) == e
}

pub proof fn lemma_split(s: Seq<u8>, p: int, a: Seq<u8>, b: Seq<u8>)
    requires at(s, p, a + b),
    ensures at(s, p, a), at(s, p + a.len(), b),
{
    let whole = s.subrange(p, p + (a + b).len());
    assert forall|i: int| 0 <= i < a.len() implies
        #[trigger] s.subrange(p, p + a.len())[i] == a[i] by {
        assert(whole[i] == (a + b)[i]);
    }
    assert(s.subrange(p, p + a.len()) =~= a);
    assert forall|i: int| 0 <= i < b.len() implies
        #[trigger] s.subrange(p + a.len(), p + a.len() + b.len())[i] == b[i] by {
        assert(whole[a.len() + i] == (a + b)[a.len() + i]);
    }
    assert(s.subrange(p + a.len(), p + a.len() + b.len()) =~= b);
}

pub proof fn lemma_join(s: Seq<u8>, p: int, a: Seq<u8>, b: Seq<u8>)
    requires at(s, p, a), at(s, p + a.len(), b),
    ensures at(s, p, a + b),
{
    assert forall|i: int| 0 <= i < (a + b).len() implies
        #[trigger] s.subrange(p, p + (a + b).len())[i] == (a + b)[i] by {
        if i < a.len() {
            assert(s.subrange(p, p + a.len())[i] == a[i]);
        } else {
            assert(s.subrange(p + a.len(), p + a.len() + b.len())[i - a.len()] == b[i - a.len()]);
        }
    }
    assert(s.subrange(p, p + (a + b).len()) =~= a + b);
}

pub proof fn lemma_at_byte(s: Seq<u8>, p: int, b: u8)
    requires at(s, p, seq![b]),
    ensures s[p] == b,
{
    assert(s.subrange(p, p + 1)[0] == s[p]);
}

pub proof fn lemma_byte_at(s: Seq<u8>, p: int)
    requires 0 <= p < s.len(),
    ensures at(s, p, seq![s[p]]),
{
    assert(s.subrange(p, p + 1) =~= seq![s[p]]);
}

// ---------------------------------------------------------------------------
// Primitive encodings.

pub open spec fn u32_le(x: u32) -> Seq<u8> {
    seq![(x & 0xff) as u8, ((x >> 8u32) & 0xff) as u8, ((x >> 16u32) & 0xff) as u8,
        ((x >> 24u32) & 0xff) as u8]
}

pub open spec fn le_u32(b0: u8, b1: u8, b2: u8, b3: u8) -> u32 {
    (b0 as u32) | ((b1 as u32) << 8u32) | ((b2 as u32) << 16u32) | ((b3 as u32) << 24u32)
}

pub open spec fn valid_usize(x: usize) -> bool { x <= 0xffff_ffff }

/// Only meaningful for `valid_usize(x)`; encoders refuse larger values.
pub open spec fn enc_usize(x: usize) -> Seq<u8> { u32_le(x as u32) }

pub open spec fn enc_bool(b: bool) -> Seq<u8> { seq![if b { 1u8 } else { 0u8 }] }

pub open spec fn valid_bytes(b: Seq<u8>) -> bool { b.len() <= MAX_INPUT_BYTES }

pub open spec fn enc_bytes(b: Seq<u8>) -> Seq<u8> { enc_usize(b.len() as usize) + b }

pub open spec fn u32_at(s: Seq<u8>, p: int) -> usize {
    le_u32(s[p], s[p + 1], s[p + 2], s[p + 3]) as usize
}

pub open spec fn parse_u8(s: Seq<u8>, p: int) -> Option<(u8, int)> {
    if 0 <= p < s.len() { Some((s[p], p + 1)) } else { None }
}

pub open spec fn parse_bool(s: Seq<u8>, p: int) -> Option<(bool, int)> {
    if 0 <= p < s.len() && s[p] <= 1 { Some((s[p] == 1, p + 1)) } else { None }
}

pub open spec fn parse_usize(s: Seq<u8>, p: int) -> Option<(usize, int)> {
    if 0 <= p && p + 4 <= s.len() { Some((u32_at(s, p), p + 4)) } else { None }
}

pub open spec fn parse_count(s: Seq<u8>, p: int, max: usize) -> Option<(usize, int)> {
    match parse_usize(s, p) {
        Some((n, q)) => if n <= max { Some((n, q)) } else { None },
        None => None,
    }
}

pub open spec fn parse_bytes(s: Seq<u8>, p: int) -> Option<(Seq<u8>, int)> {
    match parse_usize(s, p) {
        Some((n, q)) => if n <= s.len() - q && n <= MAX_INPUT_BYTES {
            Some((s.subrange(q, q + n), q + n))
        } else { None },
        None => None,
    }
}

proof fn lemma_u32_roundtrip(x: u32)
    ensures le_u32(u32_le(x)[0], u32_le(x)[1], u32_le(x)[2], u32_le(x)[3]) == x,
{
    let b0 = (x & 0xff) as u8;
    let b1 = ((x >> 8u32) & 0xff) as u8;
    let b2 = ((x >> 16u32) & 0xff) as u8;
    let b3 = ((x >> 24u32) & 0xff) as u8;
    assert(((b0 as u32) | ((b1 as u32) << 8u32) | ((b2 as u32) << 16u32) | ((b3 as u32) << 24u32)) == x)
        by (bit_vector)
        requires b0 == (x & 0xff) as u8, b1 == ((x >> 8u32) & 0xff) as u8,
            b2 == ((x >> 16u32) & 0xff) as u8, b3 == ((x >> 24u32) & 0xff) as u8;
}

proof fn lemma_bytes_u32_roundtrip(b0: u8, b1: u8, b2: u8, b3: u8)
    ensures u32_le(le_u32(b0, b1, b2, b3)) == seq![b0, b1, b2, b3],
{
    let x = le_u32(b0, b1, b2, b3);
    assert((x & 0xff) as u8 == b0 && ((x >> 8u32) & 0xff) as u8 == b1
        && ((x >> 16u32) & 0xff) as u8 == b2 && ((x >> 24u32) & 0xff) as u8 == b3) by (bit_vector)
        requires x == (b0 as u32) | ((b1 as u32) << 8u32) | ((b2 as u32) << 16u32) | ((b3 as u32) << 24u32);
    assert(u32_le(x) =~= seq![b0, b1, b2, b3]);
}

pub proof fn lemma_usize_complete(s: Seq<u8>, p: int, x: usize)
    requires valid_usize(x), at(s, p, enc_usize(x)),
    ensures parse_usize(s, p) == Some((x, p + 4)), enc_usize(x).len() == 4,
{
    let e = enc_usize(x);
    assert(s.subrange(p, p + 4)[0] == s[p]);
    assert(s.subrange(p, p + 4)[1] == s[p + 1]);
    assert(s.subrange(p, p + 4)[2] == s[p + 2]);
    assert(s.subrange(p, p + 4)[3] == s[p + 3]);
    lemma_u32_roundtrip(x as u32);
    assert(u32_at(s, p) == (le_u32(e[0], e[1], e[2], e[3]) as usize));
}

pub proof fn lemma_usize_sound(s: Seq<u8>, p: int)
    requires 0 <= p, p + 4 <= s.len(),
    ensures valid_usize(u32_at(s, p)), at(s, p, enc_usize(u32_at(s, p))),
        enc_usize(u32_at(s, p)).len() == 4,
{
    lemma_bytes_u32_roundtrip(s[p], s[p + 1], s[p + 2], s[p + 3]);
    let x = le_u32(s[p], s[p + 1], s[p + 2], s[p + 3]);
    assert((x as usize) as u32 == x);
    assert(s.subrange(p, p + 4) =~= seq![s[p], s[p + 1], s[p + 2], s[p + 3]]);
}

pub proof fn lemma_bytes_complete(s: Seq<u8>, p: int, b: Seq<u8>)
    requires valid_bytes(b), at(s, p, enc_bytes(b)),
    ensures parse_bytes(s, p) == Some((b, p + 4 + b.len())),
        enc_bytes(b).len() == 4 + b.len(),
{
    lemma_split(s, p, enc_usize(b.len() as usize), b);
    lemma_usize_complete(s, p, b.len() as usize);
}

pub proof fn lemma_bytes_sound(s: Seq<u8>, p: int)
    requires parse_bytes(s, p) is Some,
    ensures ({
        let (b, e) = parse_bytes(s, p).unwrap();
        valid_bytes(b) && e == p + enc_bytes(b).len() && at(s, p, enc_bytes(b))
    }),
{
    let (b, e) = parse_bytes(s, p).unwrap();
    lemma_usize_sound(s, p);
    assert(b.len() as usize == u32_at(s, p));
    assert(at(s, p + 4, b));
    lemma_join(s, p, enc_usize(b.len() as usize), b);
}

// ---------------------------------------------------------------------------
// Primitive executable readers. Each is exactly the corresponding `parse_*`.

pub fn read_u8(bytes: &[u8], pos: usize) -> (r: Result<(u8, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_u8(bytes@, pos as int) == Some((v, e as int)),
        Err(_) => parse_u8(bytes@, pos as int) is None,
    },
{
    if pos >= bytes.len() { return Err(ERR_TRUNCATED); }
    Ok((bytes[pos], pos + 1))
}

pub fn read_bool(bytes: &[u8], pos: usize) -> (r: Result<(bool, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_bool(bytes@, pos as int) == Some((v, e as int)),
        Err(_) => parse_bool(bytes@, pos as int) is None,
    },
{
    if pos >= bytes.len() { return Err(ERR_TRUNCATED); }
    let b = bytes[pos];
    if b == 0 { Ok((false, pos + 1)) } else if b == 1 { Ok((true, pos + 1)) } else { Err(ERR_INVALID_TAG) }
}

pub fn read_usize(bytes: &[u8], pos: usize) -> (r: Result<(usize, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_usize(bytes@, pos as int) == Some((v, e as int)),
        Err(_) => parse_usize(bytes@, pos as int) is None,
    },
{
    if pos > bytes.len() || bytes.len() - pos < 4 { return Err(ERR_TRUNCATED); }
    let v: u32 = (bytes[pos] as u32) | ((bytes[pos + 1] as u32) << 8u32)
        | ((bytes[pos + 2] as u32) << 16u32) | ((bytes[pos + 3] as u32) << 24u32);
    Ok((v as usize, pos + 4))
}

pub fn read_count(bytes: &[u8], pos: usize, max: usize) -> (r: Result<(usize, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_count(bytes@, pos as int, max) == Some((v, e as int)),
        Err(_) => parse_count(bytes@, pos as int, max) is None,
    },
{
    let (count, next) = match read_usize(bytes, pos) { Ok(x) => x, Err(code) => { return Err(code); } };
    if count > max { return Err(ERR_LIMIT_EXCEEDED); }
    Ok((count, next))
}

pub fn read_bytes(bytes: &[u8], pos: usize) -> (r: Result<(Vec<u8>, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_bytes(bytes@, pos as int) == Some((v@, e as int)),
        Err(_) => parse_bytes(bytes@, pos as int) is None,
    },
{
    let (len, start) = match read_usize(bytes, pos) { Ok(x) => x, Err(code) => { return Err(code); } };
    if len > bytes.len() - start { return Err(ERR_TRUNCATED); }
    if len > MAX_INPUT_BYTES { return Err(ERR_LIMIT_EXCEEDED); }
    let value = slice_to_vec(slice_subrange(bytes, start, start + len));
    Ok((value, start + len))
}

// ---------------------------------------------------------------------------
// Primitive executable writers.

pub fn write_u8(out: &mut Vec<u8>, b: u8)
    ensures final(out)@ == old(out)@ + seq![b],
{
    out.push(b);
    proof { assert(final(out)@ =~= old(out)@ + seq![b]); }
}

pub fn write_bool(out: &mut Vec<u8>, b: bool)
    ensures final(out)@ == old(out)@ + enc_bool(b),
{
    out.push(if b { 1u8 } else { 0u8 });
    proof { assert(final(out)@ =~= old(out)@ + enc_bool(b)); }
}

/// Refuses (without writing) any value that is not representable as `u32`.
pub fn write_usize(out: &mut Vec<u8>, value: usize) -> (r: Result<(), i32>)
    ensures r is Ok == valid_usize(value),
        r is Ok ==> final(out)@ == old(out)@ + enc_usize(value),
        r is Err ==> final(out)@ == old(out)@ && r == Err::<(), i32>(ERR_LIMIT_EXCEEDED),
{
    if value as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
    let v = value as u32;
    out.push((v & 0xff) as u8);
    out.push(((v >> 8u32) & 0xff) as u8);
    out.push(((v >> 16u32) & 0xff) as u8);
    out.push(((v >> 24u32) & 0xff) as u8);
    proof { assert(final(out)@ =~= old(out)@ + enc_usize(value)); }
    Ok(())
}

pub fn write_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> (r: Result<(), i32>)
    ensures r is Ok == valid_bytes(bytes@),
        r is Ok ==> final(out)@ == old(out)@ + enc_bytes(bytes@),
        r is Err ==> final(out)@ == old(out)@ && r == Err::<(), i32>(ERR_LIMIT_EXCEEDED),
{
    if bytes.len() > MAX_INPUT_BYTES { return Err(ERR_LIMIT_EXCEEDED); }
    let _ = write_usize(out, bytes.len());
    let ghost head = out@;
    let mut i = 0;
    while i < bytes.len()
        invariant i <= bytes.len(), out@ == head + bytes@.subrange(0, i as int),
        decreases bytes.len() - i,
    {
        out.push(bytes[i]);
        proof { assert(head + bytes@.subrange(0, i + 1) =~= (head + bytes@.subrange(0, i as int)).push(bytes@[i as int])); }
        i += 1;
    }
    proof {
        assert(bytes@.subrange(0, bytes@.len() as int) =~= bytes@);
        assert(final(out)@ =~= old(out)@ + enc_bytes(bytes@));
    }
    Ok(())
}

/// The single trailing-byte gate shared by every exact decoder.
pub fn finish(end: usize, len: usize) -> (r: Result<(), i32>)
    ensures r is Ok == (end == len),
{
    if end != len { return Err(ERR_TRAILING_BYTES); }
    Ok(())
}

// ---------------------------------------------------------------------------
// Grant: five u32 identities and the operation kind (21 bytes).

pub open spec fn valid_grant(g: Grant) -> bool {
    valid_usize(g.actor) && valid_usize(g.capability) && valid_usize(g.binding)
        && valid_usize(g.export) && valid_usize(g.plan)
}

pub open spec fn enc_grant(g: Grant) -> Seq<u8> {
    enc_usize(g.actor) + (enc_usize(g.capability) + (enc_usize(g.binding)
        + (enc_usize(g.export) + (enc_usize(g.plan) + seq![g.kind]))))
}

pub open spec fn parse_grant(s: Seq<u8>, p: int) -> Option<(Grant, int)> {
    if 0 <= p && p + 21 <= s.len() {
        Some((Grant { actor: u32_at(s, p), capability: u32_at(s, p + 4), binding: u32_at(s, p + 8),
            export: u32_at(s, p + 12), plan: u32_at(s, p + 16), kind: s[p + 20] }, p + 21))
    } else { None }
}

pub proof fn lemma_grant_complete(s: Seq<u8>, p: int, g: Grant)
    requires valid_grant(g), at(s, p, enc_grant(g)),
    ensures parse_grant(s, p) == Some((g, p + 21)), enc_grant(g).len() == 21,
{
    let k = seq![g.kind];
    lemma_split(s, p, enc_usize(g.actor), enc_usize(g.capability) + (enc_usize(g.binding)
        + (enc_usize(g.export) + (enc_usize(g.plan) + k))));
    lemma_split(s, p + 4, enc_usize(g.capability), enc_usize(g.binding)
        + (enc_usize(g.export) + (enc_usize(g.plan) + k)));
    lemma_split(s, p + 8, enc_usize(g.binding), enc_usize(g.export) + (enc_usize(g.plan) + k));
    lemma_split(s, p + 12, enc_usize(g.export), enc_usize(g.plan) + k);
    lemma_split(s, p + 16, enc_usize(g.plan), k);
    lemma_usize_complete(s, p, g.actor);
    lemma_usize_complete(s, p + 4, g.capability);
    lemma_usize_complete(s, p + 8, g.binding);
    lemma_usize_complete(s, p + 12, g.export);
    lemma_usize_complete(s, p + 16, g.plan);
    lemma_at_byte(s, p + 20, g.kind);
}

pub proof fn lemma_grant_sound(s: Seq<u8>, p: int)
    requires parse_grant(s, p) is Some,
    ensures ({
        let (g, e) = parse_grant(s, p).unwrap();
        valid_grant(g) && e == p + 21 && enc_grant(g).len() == 21 && at(s, p, enc_grant(g))
    }),
{
    let g = parse_grant(s, p).unwrap().0;
    let k = seq![g.kind];
    lemma_usize_sound(s, p);
    lemma_usize_sound(s, p + 4);
    lemma_usize_sound(s, p + 8);
    lemma_usize_sound(s, p + 12);
    lemma_usize_sound(s, p + 16);
    lemma_byte_at(s, p + 20);
    lemma_join(s, p + 16, enc_usize(g.plan), k);
    lemma_join(s, p + 12, enc_usize(g.export), enc_usize(g.plan) + k);
    lemma_join(s, p + 8, enc_usize(g.binding), enc_usize(g.export) + (enc_usize(g.plan) + k));
    lemma_join(s, p + 4, enc_usize(g.capability), enc_usize(g.binding)
        + (enc_usize(g.export) + (enc_usize(g.plan) + k)));
    lemma_join(s, p, enc_usize(g.actor), enc_usize(g.capability) + (enc_usize(g.binding)
        + (enc_usize(g.export) + (enc_usize(g.plan) + k))));
}

pub fn read_grant(bytes: &[u8], pos: usize) -> (r: Result<(Grant, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_grant(bytes@, pos as int) == Some((v, e as int)),
        Err(_) => parse_grant(bytes@, pos as int) is None,
    },
{
    let (actor, p1) = match read_usize(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (capability, p2) = match read_usize(bytes, p1) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (binding, p3) = match read_usize(bytes, p2) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (export, p4) = match read_usize(bytes, p3) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (plan, p5) = match read_usize(bytes, p4) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (kind, p6) = match read_u8(bytes, p5) { Ok(x) => x, Err(c) => { return Err(c); } };
    Ok((Grant { actor, capability, binding, export, plan, kind }, p6))
}

pub fn write_grant(out: &mut Vec<u8>, g: Grant) -> (r: Result<(), i32>)
    ensures r is Ok == valid_grant(g),
        r is Ok ==> final(out)@ == old(out)@ + enc_grant(g),
        r is Err ==> final(out)@ == old(out)@,
{
    if g.actor as u64 > 0xffff_ffffu64 || g.capability as u64 > 0xffff_ffffu64
        || g.binding as u64 > 0xffff_ffffu64 || g.export as u64 > 0xffff_ffffu64
        || g.plan as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
    let _ = write_usize(out, g.actor);
    let _ = write_usize(out, g.capability);
    let _ = write_usize(out, g.binding);
    let _ = write_usize(out, g.export);
    let _ = write_usize(out, g.plan);
    write_u8(out, g.kind);
    proof { assert(final(out)@ =~= old(out)@ + enc_grant(g)); }
    Ok(())
}

// ---------------------------------------------------------------------------
// Invocation: grant, four u32 and two bool (39 bytes).

pub open spec fn valid_invocation(c: Invocation) -> bool {
    valid_grant(c.grant) && valid_usize(c.instance) && valid_usize(c.generation)
        && valid_usize(c.invocation) && valid_usize(c.created_step)
}

pub open spec fn enc_invocation(c: Invocation) -> Seq<u8> {
    enc_grant(c.grant) + (enc_usize(c.instance) + (enc_usize(c.generation) + (enc_usize(c.invocation)
        + (enc_usize(c.created_step) + (enc_bool(c.live) + enc_bool(c.issued))))))
}

pub open spec fn parse_invocation(s: Seq<u8>, p: int) -> Option<(Invocation, int)> {
    match parse_grant(s, p) {
        Some((g, q)) => if q + 18 <= s.len() && s[q + 16] <= 1 && s[q + 17] <= 1 {
            Some((Invocation { grant: g, instance: u32_at(s, q), generation: u32_at(s, q + 4),
                invocation: u32_at(s, q + 8), created_step: u32_at(s, q + 12),
                live: s[q + 16] == 1, issued: s[q + 17] == 1 }, q + 18))
        } else { None },
        None => None,
    }
}

pub proof fn lemma_invocation_complete(s: Seq<u8>, p: int, c: Invocation)
    requires valid_invocation(c), at(s, p, enc_invocation(c)),
    ensures parse_invocation(s, p) == Some((c, p + 39)), enc_invocation(c).len() == 39,
{
    let (l, i) = (enc_bool(c.live), enc_bool(c.issued));
    let q = p + 21;
    lemma_split(s, p, enc_grant(c.grant), enc_usize(c.instance) + (enc_usize(c.generation)
        + (enc_usize(c.invocation) + (enc_usize(c.created_step) + (l + i)))));
    lemma_grant_complete(s, p, c.grant);
    lemma_split(s, q, enc_usize(c.instance), enc_usize(c.generation)
        + (enc_usize(c.invocation) + (enc_usize(c.created_step) + (l + i))));
    lemma_split(s, q + 4, enc_usize(c.generation), enc_usize(c.invocation)
        + (enc_usize(c.created_step) + (l + i)));
    lemma_split(s, q + 8, enc_usize(c.invocation), enc_usize(c.created_step) + (l + i));
    lemma_split(s, q + 12, enc_usize(c.created_step), l + i);
    lemma_split(s, q + 16, l, i);
    lemma_usize_complete(s, q, c.instance);
    lemma_usize_complete(s, q + 4, c.generation);
    lemma_usize_complete(s, q + 8, c.invocation);
    lemma_usize_complete(s, q + 12, c.created_step);
    lemma_at_byte(s, q + 16, l[0]);
    lemma_at_byte(s, q + 17, i[0]);
}

pub proof fn lemma_invocation_sound(s: Seq<u8>, p: int)
    requires parse_invocation(s, p) is Some,
    ensures ({
        let (c, e) = parse_invocation(s, p).unwrap();
        valid_invocation(c) && e == p + 39 && enc_invocation(c).len() == 39
            && at(s, p, enc_invocation(c))
    }),
{
    let c = parse_invocation(s, p).unwrap().0;
    let (l, i) = (enc_bool(c.live), enc_bool(c.issued));
    let q = p + 21;
    lemma_grant_sound(s, p);
    lemma_usize_sound(s, q);
    lemma_usize_sound(s, q + 4);
    lemma_usize_sound(s, q + 8);
    lemma_usize_sound(s, q + 12);
    lemma_byte_at(s, q + 16);
    lemma_byte_at(s, q + 17);
    assert(l =~= seq![s[q + 16]]);
    assert(i =~= seq![s[q + 17]]);
    lemma_join(s, q + 16, l, i);
    lemma_join(s, q + 12, enc_usize(c.created_step), l + i);
    lemma_join(s, q + 8, enc_usize(c.invocation), enc_usize(c.created_step) + (l + i));
    lemma_join(s, q + 4, enc_usize(c.generation), enc_usize(c.invocation)
        + (enc_usize(c.created_step) + (l + i)));
    lemma_join(s, q, enc_usize(c.instance), enc_usize(c.generation)
        + (enc_usize(c.invocation) + (enc_usize(c.created_step) + (l + i))));
    lemma_join(s, p, enc_grant(c.grant), enc_usize(c.instance) + (enc_usize(c.generation)
        + (enc_usize(c.invocation) + (enc_usize(c.created_step) + (l + i)))));
}

pub fn read_invocation(bytes: &[u8], pos: usize) -> (r: Result<(Invocation, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_invocation(bytes@, pos as int) == Some((v, e as int)),
        Err(_) => parse_invocation(bytes@, pos as int) is None,
    },
{
    let (grant, p1) = match read_grant(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (instance, p2) = match read_usize(bytes, p1) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (generation, p3) = match read_usize(bytes, p2) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (invocation, p4) = match read_usize(bytes, p3) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (created_step, p5) = match read_usize(bytes, p4) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (live, p6) = match read_bool(bytes, p5) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (issued, p7) = match read_bool(bytes, p6) { Ok(x) => x, Err(c) => { return Err(c); } };
    Ok((Invocation { grant, instance, generation, invocation, created_step, live, issued }, p7))
}

pub fn write_invocation(out: &mut Vec<u8>, c: Invocation) -> (r: Result<(), i32>)
    ensures r is Ok == valid_invocation(c),
        r is Ok ==> final(out)@ == old(out)@ + enc_invocation(c),
        r is Err ==> final(out)@ == old(out)@,
{
    if c.instance as u64 > 0xffff_ffffu64 || c.generation as u64 > 0xffff_ffffu64
        || c.invocation as u64 > 0xffff_ffffu64 || c.created_step as u64 > 0xffff_ffffu64 {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    match write_grant(out, c.grant) { Ok(()) => {}, Err(code) => { return Err(code); } }
    let _ = write_usize(out, c.instance);
    let _ = write_usize(out, c.generation);
    let _ = write_usize(out, c.invocation);
    let _ = write_usize(out, c.created_step);
    write_bool(out, c.live);
    write_bool(out, c.issued);
    proof { assert(final(out)@ =~= old(out)@ + enc_invocation(c)); }
    Ok(())
}

// ---------------------------------------------------------------------------
// Observation: tag byte followed by the variant payload.

pub open spec fn valid_observation(o: Observation) -> bool {
    match o {
        Observation::Value { slot } => valid_usize(slot),
        Observation::Opened { call, slot } => valid_invocation(call) && valid_usize(slot),
        Observation::Dispatch { call, instance, generation, .. } =>
            valid_invocation(call) && valid_usize(instance) && valid_usize(generation),
        Observation::Returned { invocation } | Observation::Delivered { invocation }
            | Observation::Cancelled { invocation } => valid_usize(invocation),
        _ => true,
    }
}

pub open spec fn enc_observation(o: Observation) -> Seq<u8> {
    match o {
        Observation::Denied => seq![OBS_DENIED],
        Observation::Incomplete => seq![OBS_INCOMPLETE],
        Observation::Value { slot } => seq![OBS_VALUE] + enc_usize(slot),
        Observation::Opened { call, slot } => seq![OBS_OPENED] + (enc_invocation(call) + enc_usize(slot)),
        Observation::Dispatch { call, instance, generation, alive } => seq![OBS_DISPATCH]
            + (enc_invocation(call) + (enc_usize(instance) + (enc_usize(generation) + enc_bool(alive)))),
        Observation::Returned { invocation } => seq![OBS_RETURNED] + enc_usize(invocation),
        Observation::Delivered { invocation } => seq![OBS_DELIVERED] + enc_usize(invocation),
        Observation::Cancelled { invocation } => seq![OBS_CANCELLED] + enc_usize(invocation),
        Observation::Disposed => seq![OBS_DISPOSED],
        Observation::Replaced => seq![OBS_REPLACED],
    }
}

pub open spec fn parse_observation(s: Seq<u8>, p: int) -> Option<(Observation, int)> {
    match parse_u8(s, p) {
        None => None,
        Some((tag, q)) =>
            if tag == OBS_DENIED { Some((Observation::Denied, q)) }
            else if tag == OBS_INCOMPLETE { Some((Observation::Incomplete, q)) }
            else if tag == OBS_VALUE {
                match parse_usize(s, q) { Some((slot, e)) => Some((Observation::Value { slot }, e)), None => None }
            } else if tag == OBS_OPENED {
                match parse_invocation(s, q) {
                    Some((call, r)) => match parse_usize(s, r) {
                        Some((slot, e)) => Some((Observation::Opened { call, slot }, e)),
                        None => None,
                    },
                    None => None,
                }
            } else if tag == OBS_DISPATCH {
                match parse_invocation(s, q) {
                    Some((call, r)) => if r + 9 <= s.len() && s[r + 8] <= 1 {
                        Some((Observation::Dispatch { call, instance: u32_at(s, r),
                            generation: u32_at(s, r + 4), alive: s[r + 8] == 1 }, r + 9))
                    } else { None },
                    None => None,
                }
            } else if tag == OBS_RETURNED {
                match parse_usize(s, q) { Some((v, e)) => Some((Observation::Returned { invocation: v }, e)), None => None }
            } else if tag == OBS_DELIVERED {
                match parse_usize(s, q) { Some((v, e)) => Some((Observation::Delivered { invocation: v }, e)), None => None }
            } else if tag == OBS_CANCELLED {
                match parse_usize(s, q) { Some((v, e)) => Some((Observation::Cancelled { invocation: v }, e)), None => None }
            } else if tag == OBS_DISPOSED { Some((Observation::Disposed, q)) }
            else if tag == OBS_REPLACED { Some((Observation::Replaced, q)) }
            else { None },
    }
}

proof fn lemma_obs_opened_complete(s: Seq<u8>, p: int, call: Invocation, slot: usize)
    requires valid_invocation(call), valid_usize(slot),
        at(s, p, enc_observation(Observation::Opened { call, slot })),
    ensures parse_observation(s, p) == Some((Observation::Opened { call, slot }, p + 44)),
{
    lemma_split(s, p, seq![OBS_OPENED], enc_invocation(call) + enc_usize(slot));
    lemma_at_byte(s, p, OBS_OPENED);
    lemma_split(s, p + 1, enc_invocation(call), enc_usize(slot));
    lemma_invocation_complete(s, p + 1, call);
    lemma_usize_complete(s, p + 40, slot);
}

proof fn lemma_obs_dispatch_complete(s: Seq<u8>, p: int, call: Invocation, instance: usize,
    generation: usize, alive: bool)
    requires valid_invocation(call), valid_usize(instance), valid_usize(generation),
        at(s, p, enc_observation(Observation::Dispatch { call, instance, generation, alive })),
    ensures parse_observation(s, p) == Some((Observation::Dispatch { call, instance, generation, alive }, p + 49)),
{
    let a = enc_bool(alive);
    lemma_split(s, p, seq![OBS_DISPATCH], enc_invocation(call)
        + (enc_usize(instance) + (enc_usize(generation) + a)));
    lemma_at_byte(s, p, OBS_DISPATCH);
    lemma_split(s, p + 1, enc_invocation(call), enc_usize(instance) + (enc_usize(generation) + a));
    lemma_invocation_complete(s, p + 1, call);
    lemma_split(s, p + 40, enc_usize(instance), enc_usize(generation) + a);
    lemma_split(s, p + 44, enc_usize(generation), a);
    lemma_usize_complete(s, p + 40, instance);
    lemma_usize_complete(s, p + 44, generation);
    lemma_at_byte(s, p + 48, a[0]);
}

pub proof fn lemma_observation_complete(s: Seq<u8>, p: int, o: Observation)
    requires valid_observation(o), at(s, p, enc_observation(o)),
    ensures parse_observation(s, p) == Some((o, p + enc_observation(o).len())),
{
    match o {
        Observation::Value { slot } => {
            lemma_split(s, p, seq![OBS_VALUE], enc_usize(slot));
            lemma_at_byte(s, p, OBS_VALUE);
            lemma_usize_complete(s, p + 1, slot);
        },
        Observation::Opened { call, slot } => {
            lemma_obs_opened_complete(s, p, call, slot);
        },
        Observation::Dispatch { call, instance, generation, alive } => {
            lemma_obs_dispatch_complete(s, p, call, instance, generation, alive);
        },
        Observation::Returned { invocation } => {
            lemma_split(s, p, seq![OBS_RETURNED], enc_usize(invocation));
            lemma_at_byte(s, p, OBS_RETURNED);
            lemma_usize_complete(s, p + 1, invocation);
        },
        Observation::Delivered { invocation } => {
            lemma_split(s, p, seq![OBS_DELIVERED], enc_usize(invocation));
            lemma_at_byte(s, p, OBS_DELIVERED);
            lemma_usize_complete(s, p + 1, invocation);
        },
        Observation::Cancelled { invocation } => {
            lemma_split(s, p, seq![OBS_CANCELLED], enc_usize(invocation));
            lemma_at_byte(s, p, OBS_CANCELLED);
            lemma_usize_complete(s, p + 1, invocation);
        },
        _ => { lemma_at_byte(s, p, enc_observation(o)[0]); },
    }
}

proof fn lemma_obs_dispatch_sound(s: Seq<u8>, p: int, call: Invocation, instance: usize,
    generation: usize, alive: bool)
    requires 0 <= p, p + 49 <= s.len(), s[p] == OBS_DISPATCH,
        parse_invocation(s, p + 1) == Some((call, p + 40)),
        instance == u32_at(s, p + 40), generation == u32_at(s, p + 44),
        s[p + 48] <= 1, alive == (s[p + 48] == 1),
    ensures valid_observation(Observation::Dispatch { call, instance, generation, alive }),
        enc_observation(Observation::Dispatch { call, instance, generation, alive }).len() == 49,
        at(s, p, enc_observation(Observation::Dispatch { call, instance, generation, alive })),
{
    let a = enc_bool(alive);
    lemma_byte_at(s, p);
    lemma_invocation_sound(s, p + 1);
    lemma_usize_sound(s, p + 40);
    lemma_usize_sound(s, p + 44);
    lemma_byte_at(s, p + 48);
    assert(a =~= seq![s[p + 48]]);
    lemma_join(s, p + 44, enc_usize(generation), a);
    lemma_join(s, p + 40, enc_usize(instance), enc_usize(generation) + a);
    lemma_join(s, p + 1, enc_invocation(call), enc_usize(instance) + (enc_usize(generation) + a));
    lemma_join(s, p, seq![OBS_DISPATCH],
        enc_invocation(call) + (enc_usize(instance) + (enc_usize(generation) + a)));
}

pub proof fn lemma_observation_sound(s: Seq<u8>, p: int)
    requires parse_observation(s, p) is Some,
    ensures ({
        let (o, e) = parse_observation(s, p).unwrap();
        valid_observation(o) && e == p + enc_observation(o).len() && at(s, p, enc_observation(o))
    }),
{
    let (o, e) = parse_observation(s, p).unwrap();
    lemma_byte_at(s, p);
    let t = seq![s[p]];
    match o {
        Observation::Value { slot } => {
            lemma_usize_sound(s, p + 1);
            lemma_join(s, p, t, enc_usize(slot));
        },
        Observation::Opened { call, slot } => {
            lemma_invocation_sound(s, p + 1);
            lemma_usize_sound(s, p + 40);
            lemma_join(s, p + 1, enc_invocation(call), enc_usize(slot));
            lemma_join(s, p, t, enc_invocation(call) + enc_usize(slot));
        },
        Observation::Dispatch { call, instance, generation, alive } => {
            lemma_obs_dispatch_sound(s, p, call, instance, generation, alive);
        },
        Observation::Returned { invocation } | Observation::Delivered { invocation }
            | Observation::Cancelled { invocation } => {
            lemma_usize_sound(s, p + 1);
            lemma_join(s, p, t, enc_usize(invocation));
        },
        _ => {},
    }
}

pub fn read_observation(bytes: &[u8], pos: usize) -> (r: Result<(Observation, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_observation(bytes@, pos as int) == Some((v, e as int)),
        Err(_) => parse_observation(bytes@, pos as int) is None,
    },
{
    let (tag, q) = match read_u8(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    if tag == OBS_DENIED { return Ok((Observation::Denied, q)); }
    if tag == OBS_INCOMPLETE { return Ok((Observation::Incomplete, q)); }
    if tag == OBS_VALUE {
        let (slot, e) = match read_usize(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        return Ok((Observation::Value { slot }, e));
    }
    if tag == OBS_OPENED {
        let (call, r) = match read_invocation(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (slot, e) = match read_usize(bytes, r) { Ok(x) => x, Err(c) => { return Err(c); } };
        return Ok((Observation::Opened { call, slot }, e));
    }
    if tag == OBS_DISPATCH {
        let (call, r) = match read_invocation(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (instance, r1) = match read_usize(bytes, r) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (generation, r2) = match read_usize(bytes, r1) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (alive, e) = match read_bool(bytes, r2) { Ok(x) => x, Err(c) => { return Err(c); } };
        return Ok((Observation::Dispatch { call, instance, generation, alive }, e));
    }
    if tag == OBS_RETURNED || tag == OBS_DELIVERED || tag == OBS_CANCELLED {
        let (invocation, e) = match read_usize(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        if tag == OBS_RETURNED { return Ok((Observation::Returned { invocation }, e)); }
        if tag == OBS_DELIVERED { return Ok((Observation::Delivered { invocation }, e)); }
        return Ok((Observation::Cancelled { invocation }, e));
    }
    if tag == OBS_DISPOSED { return Ok((Observation::Disposed, q)); }
    if tag == OBS_REPLACED { return Ok((Observation::Replaced, q)); }
    Err(ERR_INVALID_TAG)
}

pub fn observation_tag(o: Observation) -> (tag: u8)
    ensures tag == enc_observation(o)[0],
{
    match o {
        Observation::Denied => OBS_DENIED,
        Observation::Incomplete => OBS_INCOMPLETE,
        Observation::Value { .. } => OBS_VALUE,
        Observation::Opened { .. } => OBS_OPENED,
        Observation::Dispatch { .. } => OBS_DISPATCH,
        Observation::Returned { .. } => OBS_RETURNED,
        Observation::Delivered { .. } => OBS_DELIVERED,
        Observation::Cancelled { .. } => OBS_CANCELLED,
        Observation::Disposed => OBS_DISPOSED,
        Observation::Replaced => OBS_REPLACED,
    }
}

pub fn write_observation(out: &mut Vec<u8>, o: Observation) -> (r: Result<(), i32>)
    ensures r is Ok == valid_observation(o),
        r is Ok ==> final(out)@ == old(out)@ + enc_observation(o),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match o {
        Observation::Value { slot } | Observation::Returned { invocation: slot }
            | Observation::Delivered { invocation: slot } | Observation::Cancelled { invocation: slot } => {
            if slot as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
            write_u8(out, observation_tag(o));
            let _ = write_usize(out, slot);
            proof { assert(final(out)@ =~= old(out)@ + enc_observation(o)); }
            Ok(())
        },
        Observation::Opened { call, slot } => {
            if slot as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
            write_u8(out, OBS_OPENED);
            match write_invocation(out, call) {
                Ok(()) => {},
                Err(code) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(code); },
            }
            let _ = write_usize(out, slot);
            proof { assert(final(out)@ =~= old(out)@ + enc_observation(o)); }
            Ok(())
        },
        Observation::Dispatch { call, instance, generation, alive } => {
            if instance as u64 > 0xffff_ffffu64 || generation as u64 > 0xffff_ffffu64 {
                return Err(ERR_LIMIT_EXCEEDED);
            }
            write_u8(out, OBS_DISPATCH);
            match write_invocation(out, call) {
                Ok(()) => {},
                Err(code) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(code); },
            }
            let _ = write_usize(out, instance);
            let _ = write_usize(out, generation);
            write_bool(out, alive);
            proof { assert(final(out)@ =~= old(out)@ + enc_observation(o)); }
            Ok(())
        },
        _ => {
            write_u8(out, observation_tag(o));
            proof { assert(final(out)@ =~= old(out)@ + enc_observation(o)); }
            Ok(())
        },
    }
}

pub open spec fn parse_observation_exact(s: Seq<u8>) -> Option<Observation> {
    match parse_observation(s, 0) {
        Some((o, e)) => if e == s.len() { Some(o) } else { None },
        None => None,
    }
}

/// Exact decoder: rejects any trailing byte. Accepted inputs are exactly the
/// canonical encoding, and every bounded observation's encoding is accepted.
pub fn decode_observation(bytes: &[u8]) -> (r: Result<Observation, i32>)
    ensures match r {
        Ok(o) => parse_observation_exact(bytes@) == Some(o) && bytes@ == enc_observation(o)
            && valid_observation(o),
        Err(_) => parse_observation_exact(bytes@) is None,
    },
        forall|o: Observation| valid_observation(o) && #[trigger] enc_observation(o) == bytes@ ==> r == Ok::<Observation, i32>(o),
{
    let r = match read_observation(bytes, 0) {
        Ok((o, end)) => match finish(end, bytes.len()) { Ok(()) => Ok(o), Err(c) => Err(c) },
        Err(c) => Err(c),
    };
    proof {
        if parse_observation(bytes@, 0) is Some {
            lemma_observation_sound(bytes@, 0);
            if r is Ok { assert(bytes@.subrange(0, bytes@.len() as int) =~= bytes@); }
        }
        assert forall|o: Observation| valid_observation(o) && #[trigger] enc_observation(o) == bytes@
            implies r == Ok::<Observation, i32>(o) by {
            assert(bytes@.subrange(0, bytes@.len() as int) =~= bytes@);
            lemma_observation_complete(bytes@, 0, o);
        }
    }
    r
}

/// FM-05 exact round-trip theorem for observations.
pub proof fn observation_roundtrip(o: Observation)
    requires valid_observation(o),
    ensures parse_observation_exact(enc_observation(o)) == Some(o),
{
    let s = enc_observation(o);
    assert(s.subrange(0, s.len() as int) =~= s);
    lemma_observation_complete(s, 0, o);
}

/// FM-05 trailing-byte rejection theorem for observations.
pub proof fn observation_trailing_rejected(o: Observation, extra: Seq<u8>)
    requires valid_observation(o), extra.len() > 0,
    ensures parse_observation_exact(enc_observation(o) + extra) is None,
{
    let s = enc_observation(o) + extra;
    assert(s.subrange(0, enc_observation(o).len() as int) =~= enc_observation(o));
    lemma_observation_complete(s, 0, o);
}

// ---------------------------------------------------------------------------
// Field: u32 name, channel byte, length-prefixed value.

pub type FieldModel = (usize, u8, Seq<u8>);

pub open spec fn field_model(f: Field) -> FieldModel { (f.name, f.channel, f.value@) }

pub open spec fn valid_field(m: FieldModel) -> bool { valid_usize(m.0) && valid_bytes(m.2) }

pub open spec fn enc_field(m: FieldModel) -> Seq<u8> { enc_usize(m.0) + (seq![m.1] + enc_bytes(m.2)) }

pub open spec fn parse_field(s: Seq<u8>, p: int) -> Option<(FieldModel, int)> {
    match parse_usize(s, p) {
        Some((name, q)) => match parse_u8(s, q) {
            Some((channel, r)) => match parse_bytes(s, r) {
                Some((value, e)) => Some(((name, channel, value), e)),
                None => None,
            },
            None => None,
        },
        None => None,
    }
}

pub proof fn lemma_field_complete(s: Seq<u8>, p: int, m: FieldModel)
    requires valid_field(m), at(s, p, enc_field(m)),
    ensures parse_field(s, p) == Some((m, p + enc_field(m).len())),
{
    lemma_split(s, p, enc_usize(m.0), seq![m.1] + enc_bytes(m.2));
    lemma_usize_complete(s, p, m.0);
    lemma_split(s, p + 4, seq![m.1], enc_bytes(m.2));
    lemma_at_byte(s, p + 4, m.1);
    lemma_bytes_complete(s, p + 5, m.2);
}

pub proof fn lemma_field_sound(s: Seq<u8>, p: int)
    requires parse_field(s, p) is Some,
    ensures ({
        let (m, e) = parse_field(s, p).unwrap();
        valid_field(m) && e == p + enc_field(m).len() && at(s, p, enc_field(m))
    }),
{
    let (m, e) = parse_field(s, p).unwrap();
    lemma_usize_sound(s, p);
    lemma_byte_at(s, p + 4);
    lemma_bytes_sound(s, p + 5);
    lemma_join(s, p + 4, seq![m.1], enc_bytes(m.2));
    lemma_join(s, p, enc_usize(m.0), seq![m.1] + enc_bytes(m.2));
}

pub fn read_field(bytes: &[u8], pos: usize) -> (r: Result<(Field, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_field(bytes@, pos as int) == Some((field_model(v), e as int)),
        Err(_) => parse_field(bytes@, pos as int) is None,
    },
{
    let (name, p1) = match read_usize(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (channel, p2) = match read_u8(bytes, p1) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (value, e) = match read_bytes(bytes, p2) { Ok(x) => x, Err(c) => { return Err(c); } };
    Ok((Field { name, channel, value }, e))
}

pub fn write_field(out: &mut Vec<u8>, f: &Field) -> (r: Result<(), i32>)
    ensures r is Ok == valid_field(field_model(*f)),
        r is Ok ==> final(out)@ == old(out)@ + enc_field(field_model(*f)),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match write_usize(out, f.name) { Ok(()) => {}, Err(c) => { return Err(c); } }
    write_u8(out, f.channel);
    match write_bytes(out, f.value.as_slice()) {
        Ok(()) => {},
        Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
    }
    proof { assert(final(out)@ =~= old(out)@ + enc_field(field_model(*f))); }
    Ok(())
}

pub open spec fn fields_model(fs: Seq<Field>) -> Seq<FieldModel> {
    fs.map_values(|f: Field| field_model(f))
}

pub open spec fn enc_fields(ms: Seq<FieldModel>) -> Seq<u8>
    decreases ms.len(),
{
    if ms.len() == 0 { Seq::empty() } else { enc_fields(ms.drop_last()) + enc_field(ms.last()) }
}

pub open spec fn parse_fields(s: Seq<u8>, p: int, n: nat) -> Option<(Seq<FieldModel>, int)>
    decreases n,
{
    if n == 0 { Some((Seq::empty(), p)) } else {
        match parse_fields(s, p, (n - 1) as nat) {
            Some((ms, q)) => match parse_field(s, q) {
                Some((m, e)) => Some((ms.push(m), e)),
                None => None,
            },
            None => None,
        }
    }
}

pub open spec fn all_fields_valid(ms: Seq<FieldModel>) -> bool {
    forall|i: int| 0 <= i < ms.len() ==> valid_field(#[trigger] ms[i])
}

proof fn lemma_fields_none(s: Seq<u8>, p: int, k: nat, n: nat)
    requires k <= n, parse_fields(s, p, k) is None,
    ensures parse_fields(s, p, n) is None,
    decreases n,
{
    if n > k { lemma_fields_none(s, p, k, (n - 1) as nat); }
}

pub proof fn lemma_fields_complete(s: Seq<u8>, p: int, ms: Seq<FieldModel>)
    requires all_fields_valid(ms), at(s, p, enc_fields(ms)),
    ensures parse_fields(s, p, ms.len()) == Some((ms, p + enc_fields(ms).len())),
    decreases ms.len(),
{
    if ms.len() > 0 {
        let init = ms.drop_last();
        lemma_split(s, p, enc_fields(init), enc_field(ms.last()));
        assert(all_fields_valid(init)) by {
            assert forall|i: int| 0 <= i < init.len() implies valid_field(#[trigger] init[i]) by {
                assert(init[i] == ms[i]);
            }
        }
        lemma_fields_complete(s, p, init);
        assert(valid_field(ms[ms.len() - 1]));
        lemma_field_complete(s, p + enc_fields(init).len(), ms.last());
        assert(init.push(ms.last()) =~= ms);
    } else {
        assert(ms =~= Seq::<FieldModel>::empty());
    }
}

pub proof fn lemma_fields_sound(s: Seq<u8>, p: int, n: nat)
    requires 0 <= p <= s.len(), parse_fields(s, p, n) is Some,
    ensures ({
        let (ms, e) = parse_fields(s, p, n).unwrap();
        ms.len() == n && all_fields_valid(ms) && e == p + enc_fields(ms).len()
            && at(s, p, enc_fields(ms))
    }),
    decreases n,
{
    if n == 0 {
        assert(s.subrange(p, p) =~= Seq::<u8>::empty());
    } else {
        lemma_fields_sound(s, p, (n - 1) as nat);
        let (init, q) = parse_fields(s, p, (n - 1) as nat).unwrap();
        lemma_field_sound(s, q);
        let (m, e) = parse_field(s, q).unwrap();
        let ms = init.push(m);
        assert(ms.drop_last() =~= init);
        assert forall|i: int| 0 <= i < ms.len() implies valid_field(#[trigger] ms[i]) by {
            if i < init.len() { assert(ms[i] == init[i]); }
        }
        lemma_join(s, p, enc_fields(init), enc_field(m));
    }
}

fn read_fields(bytes: &[u8], pos: usize, count: usize) -> (r: Result<(Vec<Field>, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_fields(bytes@, pos as int, count as nat) == Some((fields_model(v@), e as int)),
        Err(_) => parse_fields(bytes@, pos as int, count as nat) is None,
    },
{
    let mut fields: Vec<Field> = Vec::new();
    let mut cur = pos;
    let mut i: usize = 0;
    proof { assert(fields_model(fields@) =~= Seq::<FieldModel>::empty()); }
    while i < count
        invariant i <= count,
            parse_fields(bytes@, pos as int, i as nat) == Some((fields_model(fields@), cur as int)),
        decreases count - i,
    {
        match read_field(bytes, cur) {
            Ok((f, next)) => {
                let ghost fm = field_model(f);
                let ghost before = fields@;
                fields.push(f);
                proof { assert(fields_model(fields@) =~= fields_model(before).push(fm)); }
                cur = next;
                i += 1;
            },
            Err(c) => {
                proof { lemma_fields_none(bytes@, pos as int, (i + 1) as nat, count as nat); }
                return Err(c);
            },
        }
    }
    Ok((fields, cur))
}

fn write_fields(out: &mut Vec<u8>, fields: &Vec<Field>) -> (r: Result<(), i32>)
    ensures r is Ok == (fields@.len() <= MAX_VEC_LEN && all_fields_valid(fields_model(fields@))),
        r is Ok ==> final(out)@ == old(out)@ + enc_fields(fields_model(fields@)),
        r is Err ==> final(out)@ == old(out)@,
{
    if fields.len() > MAX_VEC_LEN { return Err(ERR_LIMIT_EXCEEDED); }
    let start = out.len();
    let mut i: usize = 0;
    proof {
        assert(fields@.take(0) =~= Seq::<Field>::empty());
        assert(fields_model(fields@.take(0)) =~= Seq::<FieldModel>::empty());
        if all_fields_valid(fields_model(fields@)) {
            assert forall|j: int| 0 <= j < fields@.len() implies valid_field(#[trigger] field_model(fields@[j])) by {
                assert(fields_model(fields@)[j] == field_model(fields@[j]));
            }
        }
    }
    while i < fields.len()
        invariant i <= fields.len(), fields@.len() <= MAX_VEC_LEN, start == old(out)@.len(),
            out@ == old(out)@ + enc_fields(fields_model(fields@.take(i as int))),
            forall|j: int| 0 <= j < i ==> valid_field(#[trigger] fields_model(fields@)[j]),
            all_fields_valid(fields_model(fields@)) ==> forall|j: int| 0 <= j < fields@.len() ==>
                valid_field(#[trigger] field_model(fields@[j])),
        decreases fields.len() - i,
    {
        let ghost prev = out@;
        match write_field(out, &fields[i]) {
            Ok(()) => {},
            Err(c) => {
                proof { assert(all_fields_valid(fields_model(fields@)) ==> valid_field(field_model(fields@[i as int]))); }
                out.truncate(start);
                proof { assert(final(out)@ =~= old(out)@); }
                return Err(c);
            },
        }
        proof {
            assert(fields_model(fields@)[i as int] == field_model(fields@[i as int]));
            let next = fields_model(fields@.take(i + 1));
            assert(next.drop_last() =~= fields_model(fields@.take(i as int)));
            assert(next.last() == field_model(fields@[i as int]));
            assert(out@ =~= old(out)@ + enc_fields(next));
        }
        i += 1;
    }
    proof {
        assert(fields@.take(fields@.len() as int) =~= fields@);
        assert(fields_model(fields@).len() == fields@.len());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Request: origin, method, credentials, count-prefixed fields, body tag, body.

pub type RequestModel = (usize, u8, u8, Seq<FieldModel>, bool, Seq<u8>);

pub open spec fn request_model(r: Request) -> RequestModel {
    (r.origin, r.method, r.credentials, fields_model(r.fields@), r.has_body, r.body@)
}

pub open spec fn valid_request(m: RequestModel) -> bool {
    valid_usize(m.0) && m.3.len() <= MAX_VEC_LEN && all_fields_valid(m.3) && valid_bytes(m.5)
}

pub open spec fn enc_request(m: RequestModel) -> Seq<u8> {
    enc_usize(m.0) + (seq![m.1] + (seq![m.2] + (enc_usize(m.3.len() as usize)
        + (enc_fields(m.3) + (enc_bool(m.4) + enc_bytes(m.5))))))
}

pub open spec fn parse_request(s: Seq<u8>, p: int) -> Option<(RequestModel, int)> {
    match parse_usize(s, p) { None => None, Some((origin, p1)) =>
    match parse_u8(s, p1) { None => None, Some((method, p2)) =>
    match parse_u8(s, p2) { None => None, Some((credentials, p3)) =>
    match parse_count(s, p3, MAX_VEC_LEN) { None => None, Some((n, p4)) =>
    match parse_fields(s, p4, n as nat) { None => None, Some((fields, p5)) =>
    match parse_bool(s, p5) { None => None, Some((has_body, p6)) =>
    match parse_bytes(s, p6) { None => None, Some((body, p7)) =>
        Some(((origin, method, credentials, fields, has_body, body), p7)) }}}}}}}
}

pub proof fn lemma_request_complete(s: Seq<u8>, p: int, m: RequestModel)
    requires valid_request(m), at(s, p, enc_request(m)),
    ensures parse_request(s, p) == Some((m, p + enc_request(m).len())),
{
    let (n, f, b, body) = (enc_usize(m.3.len() as usize), enc_fields(m.3), enc_bool(m.4), enc_bytes(m.5));
    lemma_split(s, p, enc_usize(m.0), seq![m.1] + (seq![m.2] + (n + (f + (b + body)))));
    lemma_usize_complete(s, p, m.0);
    lemma_split(s, p + 4, seq![m.1], seq![m.2] + (n + (f + (b + body))));
    lemma_at_byte(s, p + 4, m.1);
    lemma_split(s, p + 5, seq![m.2], n + (f + (b + body)));
    lemma_at_byte(s, p + 5, m.2);
    lemma_split(s, p + 6, n, f + (b + body));
    lemma_usize_complete(s, p + 6, m.3.len() as usize);
    lemma_split(s, p + 10, f, b + body);
    lemma_fields_complete(s, p + 10, m.3);
    let q = p + 10 + f.len();
    lemma_split(s, q, b, body);
    lemma_at_byte(s, q, b[0]);
    lemma_bytes_complete(s, q + 1, m.5);
}

pub proof fn lemma_request_sound(s: Seq<u8>, p: int)
    requires parse_request(s, p) is Some,
    ensures ({
        let (m, e) = parse_request(s, p).unwrap();
        valid_request(m) && e == p + enc_request(m).len() && at(s, p, enc_request(m))
    }),
{
    let (m, e) = parse_request(s, p).unwrap();
    let count = u32_at(s, p + 6);
    lemma_usize_sound(s, p);
    lemma_byte_at(s, p + 4);
    lemma_byte_at(s, p + 5);
    lemma_usize_sound(s, p + 6);
    assert(parse_fields(s, p + 10, count as nat) is Some);
    lemma_fields_sound(s, p + 10, count as nat);
    let (n, f, b, body) = (enc_usize(count), enc_fields(m.3), enc_bool(m.4), enc_bytes(m.5));
    let q = p + 10 + f.len();
    assert(parse_fields(s, p + 10, count as nat) == Some((m.3, q)));
    assert(m.3.len() == count);
    lemma_byte_at(s, q);
    assert(b =~= seq![s[q]]);
    lemma_bytes_sound(s, q + 1);
    lemma_join(s, q, b, body);
    lemma_join(s, p + 10, f, b + body);
    lemma_join(s, p + 6, n, f + (b + body));
    lemma_join(s, p + 5, seq![m.2], n + (f + (b + body)));
    lemma_join(s, p + 4, seq![m.1], seq![m.2] + (n + (f + (b + body))));
    lemma_join(s, p, enc_usize(m.0), seq![m.1] + (seq![m.2] + (n + (f + (b + body)))));
}

pub fn read_request(bytes: &[u8], pos: usize) -> (r: Result<(Request, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_request(bytes@, pos as int) == Some((request_model(v), e as int)),
        Err(_) => parse_request(bytes@, pos as int) is None,
    },
{
    let (origin, p1) = match read_usize(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (method, p2) = match read_u8(bytes, p1) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (credentials, p3) = match read_u8(bytes, p2) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (count, p4) = match read_count(bytes, p3, MAX_VEC_LEN) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (fields, p5) = match read_fields(bytes, p4, count) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (has_body, p6) = match read_bool(bytes, p5) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (body, p7) = match read_bytes(bytes, p6) { Ok(x) => x, Err(c) => { return Err(c); } };
    Ok((Request { origin, method, credentials, fields, has_body, body }, p7))
}

pub fn write_request(out: &mut Vec<u8>, request: &Request) -> (r: Result<(), i32>)
    ensures r is Ok == valid_request(request_model(*request)),
        r is Ok ==> final(out)@ == old(out)@ + enc_request(request_model(*request)),
        r is Err ==> final(out)@ == old(out)@,
{
    proof { assert(fields_model(request.fields@).len() == request.fields@.len()); }
    if request.origin as u64 > 0xffff_ffffu64 || request.fields.len() > MAX_VEC_LEN {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let start = out.len();
    let _ = write_usize(out, request.origin);
    write_u8(out, request.method);
    write_u8(out, request.credentials);
    let _ = write_usize(out, request.fields.len());
    match write_fields(out, &request.fields) {
        Ok(()) => {},
        Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
    }
    write_bool(out, request.has_body);
    match write_bytes(out, request.body.as_slice()) {
        Ok(()) => {},
        Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
    }
    proof {
        assert(final(out)@ =~= old(out)@ + enc_request(request_model(*request)));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// FieldRule: u32 name, channel byte, u32 max_bytes, optional fixed bytes.

pub type RuleModel = (usize, u8, usize, Option<Seq<u8>>);

pub open spec fn opt_view(o: Option<Vec<u8>>) -> Option<Seq<u8>> {
    match o { Some(v) => Some(v@), None => None }
}

pub open spec fn rule_model(r: FieldRule) -> RuleModel { (r.name, r.channel, r.max_bytes, opt_view(r.fixed)) }

pub open spec fn valid_opt_bytes(o: Option<Seq<u8>>) -> bool {
    match o { Some(b) => valid_bytes(b), None => true }
}

pub open spec fn valid_rule(m: RuleModel) -> bool {
    valid_usize(m.0) && valid_usize(m.2) && valid_opt_bytes(m.3)
}

pub open spec fn enc_opt_bytes(o: Option<Seq<u8>>) -> Seq<u8> {
    match o { None => seq![0u8], Some(b) => seq![1u8] + enc_bytes(b) }
}

pub open spec fn enc_rule(m: RuleModel) -> Seq<u8> {
    enc_usize(m.0) + (seq![m.1] + (enc_usize(m.2) + enc_opt_bytes(m.3)))
}

pub open spec fn parse_opt_bytes(s: Seq<u8>, p: int) -> Option<(Option<Seq<u8>>, int)> {
    match parse_bool(s, p) {
        Some((present, q)) => if present {
            match parse_bytes(s, q) { Some((b, e)) => Some((Some(b), e)), None => None }
        } else { Some((None, q)) },
        None => None,
    }
}

pub open spec fn parse_rule(s: Seq<u8>, p: int) -> Option<(RuleModel, int)> {
    match parse_usize(s, p) { None => None, Some((name, p1)) =>
    match parse_u8(s, p1) { None => None, Some((channel, p2)) =>
    match parse_usize(s, p2) { None => None, Some((max_bytes, p3)) =>
    match parse_opt_bytes(s, p3) { None => None, Some((fixed, e)) =>
        Some(((name, channel, max_bytes, fixed), e)) }}}}
}

proof fn lemma_opt_bytes_complete(s: Seq<u8>, p: int, o: Option<Seq<u8>>)
    requires valid_opt_bytes(o), at(s, p, enc_opt_bytes(o)),
    ensures parse_opt_bytes(s, p) == Some((o, p + enc_opt_bytes(o).len())),
{
    match o {
        Some(b) => {
            lemma_split(s, p, seq![1u8], enc_bytes(b));
            lemma_at_byte(s, p, 1u8);
            lemma_bytes_complete(s, p + 1, b);
        },
        None => { lemma_at_byte(s, p, 0u8); },
    }
}

proof fn lemma_opt_bytes_sound(s: Seq<u8>, p: int)
    requires parse_opt_bytes(s, p) is Some,
    ensures ({
        let (o, e) = parse_opt_bytes(s, p).unwrap();
        valid_opt_bytes(o) && e == p + enc_opt_bytes(o).len() && at(s, p, enc_opt_bytes(o))
    }),
{
    lemma_byte_at(s, p);
    if s[p] == 1 {
        lemma_bytes_sound(s, p + 1);
        let b = parse_bytes(s, p + 1).unwrap().0;
        lemma_join(s, p, seq![1u8], enc_bytes(b));
    }
}

pub proof fn lemma_rule_complete(s: Seq<u8>, p: int, m: RuleModel)
    requires valid_rule(m), at(s, p, enc_rule(m)),
    ensures parse_rule(s, p) == Some((m, p + enc_rule(m).len())),
{
    let o = enc_opt_bytes(m.3);
    lemma_split(s, p, enc_usize(m.0), seq![m.1] + (enc_usize(m.2) + o));
    lemma_usize_complete(s, p, m.0);
    lemma_split(s, p + 4, seq![m.1], enc_usize(m.2) + o);
    lemma_at_byte(s, p + 4, m.1);
    lemma_split(s, p + 5, enc_usize(m.2), o);
    lemma_usize_complete(s, p + 5, m.2);
    lemma_opt_bytes_complete(s, p + 9, m.3);
}

pub proof fn lemma_rule_sound(s: Seq<u8>, p: int)
    requires parse_rule(s, p) is Some,
    ensures ({
        let (m, e) = parse_rule(s, p).unwrap();
        valid_rule(m) && e == p + enc_rule(m).len() && at(s, p, enc_rule(m))
    }),
{
    let (m, e) = parse_rule(s, p).unwrap();
    let o = enc_opt_bytes(m.3);
    lemma_usize_sound(s, p);
    lemma_byte_at(s, p + 4);
    lemma_usize_sound(s, p + 5);
    lemma_opt_bytes_sound(s, p + 9);
    lemma_join(s, p + 5, enc_usize(m.2), o);
    lemma_join(s, p + 4, seq![m.1], enc_usize(m.2) + o);
    lemma_join(s, p, enc_usize(m.0), seq![m.1] + (enc_usize(m.2) + o));
}

pub fn read_rule(bytes: &[u8], pos: usize) -> (r: Result<(FieldRule, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_rule(bytes@, pos as int) == Some((rule_model(v), e as int)),
        Err(_) => parse_rule(bytes@, pos as int) is None,
    },
{
    let (name, p1) = match read_usize(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (channel, p2) = match read_u8(bytes, p1) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (max_bytes, p3) = match read_usize(bytes, p2) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (present, p4) = match read_bool(bytes, p3) { Ok(x) => x, Err(c) => { return Err(c); } };
    if !present { return Ok((FieldRule { name, channel, max_bytes, fixed: None }, p4)); }
    let (fixed, e) = match read_bytes(bytes, p4) { Ok(x) => x, Err(c) => { return Err(c); } };
    Ok((FieldRule { name, channel, max_bytes, fixed: Some(fixed) }, e))
}

pub fn write_rule(out: &mut Vec<u8>, rule: &FieldRule) -> (r: Result<(), i32>)
    ensures r is Ok == valid_rule(rule_model(*rule)),
        r is Ok ==> final(out)@ == old(out)@ + enc_rule(rule_model(*rule)),
        r is Err ==> final(out)@ == old(out)@,
{
    if rule.name as u64 > 0xffff_ffffu64 || rule.max_bytes as u64 > 0xffff_ffffu64 {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let start = out.len();
    let _ = write_usize(out, rule.name);
    write_u8(out, rule.channel);
    let _ = write_usize(out, rule.max_bytes);
    match &rule.fixed {
        None => { write_bool(out, false); },
        Some(bytes) => {
            write_bool(out, true);
            match write_bytes(out, bytes.as_slice()) {
                Ok(()) => {},
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
            }
        },
    }
    proof { assert(final(out)@ =~= old(out)@ + enc_rule(rule_model(*rule))); }
    Ok(())
}

pub open spec fn rules_model(rs: Seq<FieldRule>) -> Seq<RuleModel> {
    rs.map_values(|r: FieldRule| rule_model(r))
}

pub open spec fn enc_rules(ms: Seq<RuleModel>) -> Seq<u8>
    decreases ms.len(),
{
    if ms.len() == 0 { Seq::empty() } else { enc_rules(ms.drop_last()) + enc_rule(ms.last()) }
}

pub open spec fn parse_rules(s: Seq<u8>, p: int, n: nat) -> Option<(Seq<RuleModel>, int)>
    decreases n,
{
    if n == 0 { Some((Seq::empty(), p)) } else {
        match parse_rules(s, p, (n - 1) as nat) {
            Some((ms, q)) => match parse_rule(s, q) {
                Some((m, e)) => Some((ms.push(m), e)),
                None => None,
            },
            None => None,
        }
    }
}

pub open spec fn all_rules_valid(ms: Seq<RuleModel>) -> bool {
    forall|i: int| 0 <= i < ms.len() ==> valid_rule(#[trigger] ms[i])
}

proof fn lemma_rules_none(s: Seq<u8>, p: int, k: nat, n: nat)
    requires k <= n, parse_rules(s, p, k) is None,
    ensures parse_rules(s, p, n) is None,
    decreases n,
{
    if n > k { lemma_rules_none(s, p, k, (n - 1) as nat); }
}

pub proof fn lemma_rules_complete(s: Seq<u8>, p: int, ms: Seq<RuleModel>)
    requires all_rules_valid(ms), at(s, p, enc_rules(ms)),
    ensures parse_rules(s, p, ms.len()) == Some((ms, p + enc_rules(ms).len())),
    decreases ms.len(),
{
    if ms.len() > 0 {
        let init = ms.drop_last();
        lemma_split(s, p, enc_rules(init), enc_rule(ms.last()));
        assert(all_rules_valid(init)) by {
            assert forall|i: int| 0 <= i < init.len() implies valid_rule(#[trigger] init[i]) by {
                assert(init[i] == ms[i]);
            }
        }
        lemma_rules_complete(s, p, init);
        assert(valid_rule(ms[ms.len() - 1]));
        lemma_rule_complete(s, p + enc_rules(init).len(), ms.last());
        assert(init.push(ms.last()) =~= ms);
    } else {
        assert(ms =~= Seq::<RuleModel>::empty());
    }
}

pub proof fn lemma_rules_sound(s: Seq<u8>, p: int, n: nat)
    requires 0 <= p <= s.len(), parse_rules(s, p, n) is Some,
    ensures ({
        let (ms, e) = parse_rules(s, p, n).unwrap();
        ms.len() == n && all_rules_valid(ms) && e == p + enc_rules(ms).len()
            && at(s, p, enc_rules(ms))
    }),
    decreases n,
{
    if n == 0 {
        assert(s.subrange(p, p) =~= Seq::<u8>::empty());
    } else {
        lemma_rules_sound(s, p, (n - 1) as nat);
        let (init, q) = parse_rules(s, p, (n - 1) as nat).unwrap();
        lemma_rule_sound(s, q);
        let (m, e) = parse_rule(s, q).unwrap();
        let ms = init.push(m);
        assert(ms.drop_last() =~= init);
        assert forall|i: int| 0 <= i < ms.len() implies valid_rule(#[trigger] ms[i]) by {
            if i < init.len() { assert(ms[i] == init[i]); }
        }
        lemma_join(s, p, enc_rules(init), enc_rule(m));
    }
}

fn read_rules(bytes: &[u8], pos: usize, count: usize) -> (r: Result<(Vec<FieldRule>, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_rules(bytes@, pos as int, count as nat) == Some((rules_model(v@), e as int)),
        Err(_) => parse_rules(bytes@, pos as int, count as nat) is None,
    },
{
    let mut rules: Vec<FieldRule> = Vec::new();
    let mut cur = pos;
    let mut i: usize = 0;
    proof { assert(rules_model(rules@) =~= Seq::<RuleModel>::empty()); }
    while i < count
        invariant i <= count,
            parse_rules(bytes@, pos as int, i as nat) == Some((rules_model(rules@), cur as int)),
        decreases count - i,
    {
        match read_rule(bytes, cur) {
            Ok((rule, next)) => {
                let ghost rm = rule_model(rule);
                let ghost before = rules@;
                rules.push(rule);
                proof { assert(rules_model(rules@) =~= rules_model(before).push(rm)); }
                cur = next;
                i += 1;
            },
            Err(c) => {
                proof { lemma_rules_none(bytes@, pos as int, (i + 1) as nat, count as nat); }
                return Err(c);
            },
        }
    }
    Ok((rules, cur))
}

fn write_rules(out: &mut Vec<u8>, rules: &Vec<FieldRule>) -> (r: Result<(), i32>)
    ensures r is Ok == (rules@.len() <= MAX_VEC_LEN && all_rules_valid(rules_model(rules@))),
        r is Ok ==> final(out)@ == old(out)@ + enc_rules(rules_model(rules@)),
        r is Err ==> final(out)@ == old(out)@,
{
    if rules.len() > MAX_VEC_LEN { return Err(ERR_LIMIT_EXCEEDED); }
    let start = out.len();
    let mut i: usize = 0;
    proof {
        assert(rules@.take(0) =~= Seq::<FieldRule>::empty());
        assert(rules_model(rules@.take(0)) =~= Seq::<RuleModel>::empty());
        if all_rules_valid(rules_model(rules@)) {
            assert forall|j: int| 0 <= j < rules@.len() implies valid_rule(#[trigger] rule_model(rules@[j])) by {
                assert(rules_model(rules@)[j] == rule_model(rules@[j]));
            }
        }
    }
    while i < rules.len()
        invariant i <= rules.len(), rules@.len() <= MAX_VEC_LEN, start == old(out)@.len(),
            out@ == old(out)@ + enc_rules(rules_model(rules@.take(i as int))),
            forall|j: int| 0 <= j < i ==> valid_rule(#[trigger] rules_model(rules@)[j]),
            all_rules_valid(rules_model(rules@)) ==> forall|j: int| 0 <= j < rules@.len() ==>
                valid_rule(#[trigger] rule_model(rules@[j])),
        decreases rules.len() - i,
    {
        match write_rule(out, &rules[i]) {
            Ok(()) => {},
            Err(c) => {
                proof { assert(all_rules_valid(rules_model(rules@)) ==> valid_rule(rule_model(rules@[i as int]))); }
                out.truncate(start);
                proof { assert(final(out)@ =~= old(out)@); }
                return Err(c);
            },
        }
        proof {
            assert(rules_model(rules@)[i as int] == rule_model(rules@[i as int]));
            let next = rules_model(rules@.take(i + 1));
            assert(next.drop_last() =~= rules_model(rules@.take(i as int)));
            assert(next.last() == rule_model(rules@[i as int]));
            assert(out@ =~= old(out)@ + enc_rules(next));
        }
        i += 1;
    }
    proof {
        assert(rules@.take(rules@.len() as int) =~= rules@);
        assert(rules_model(rules@).len() == rules@.len());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Plan: origin, method, credentials, request byte budget, count-prefixed rules.

pub type PlanModel = (usize, u8, u8, usize, Seq<RuleModel>);

pub open spec fn plan_model(p: Plan) -> PlanModel {
    (p.origin, p.method, p.credentials, p.request_bytes, rules_model(p.fields@))
}

pub open spec fn valid_plan(m: PlanModel) -> bool {
    valid_usize(m.0) && valid_usize(m.3) && m.4.len() <= MAX_VEC_LEN && all_rules_valid(m.4)
}

pub open spec fn enc_plan(m: PlanModel) -> Seq<u8> {
    enc_usize(m.0) + (seq![m.1] + (seq![m.2] + (enc_usize(m.3)
        + (enc_usize(m.4.len() as usize) + enc_rules(m.4)))))
}

pub open spec fn parse_plan(s: Seq<u8>, p: int) -> Option<(PlanModel, int)> {
    match parse_usize(s, p) { None => None, Some((origin, p1)) =>
    match parse_u8(s, p1) { None => None, Some((method, p2)) =>
    match parse_u8(s, p2) { None => None, Some((credentials, p3)) =>
    match parse_usize(s, p3) { None => None, Some((request_bytes, p4)) =>
    match parse_count(s, p4, MAX_VEC_LEN) { None => None, Some((n, p5)) =>
    match parse_rules(s, p5, n as nat) { None => None, Some((rules, e)) =>
        Some(((origin, method, credentials, request_bytes, rules), e)) }}}}}}
}

pub proof fn lemma_plan_complete(s: Seq<u8>, p: int, m: PlanModel)
    requires valid_plan(m), at(s, p, enc_plan(m)),
    ensures parse_plan(s, p) == Some((m, p + enc_plan(m).len())),
{
    let (n, r) = (enc_usize(m.4.len() as usize), enc_rules(m.4));
    lemma_split(s, p, enc_usize(m.0), seq![m.1] + (seq![m.2] + (enc_usize(m.3) + (n + r))));
    lemma_usize_complete(s, p, m.0);
    lemma_split(s, p + 4, seq![m.1], seq![m.2] + (enc_usize(m.3) + (n + r)));
    lemma_at_byte(s, p + 4, m.1);
    lemma_split(s, p + 5, seq![m.2], enc_usize(m.3) + (n + r));
    lemma_at_byte(s, p + 5, m.2);
    lemma_split(s, p + 6, enc_usize(m.3), n + r);
    lemma_usize_complete(s, p + 6, m.3);
    lemma_split(s, p + 10, n, r);
    lemma_usize_complete(s, p + 10, m.4.len() as usize);
    lemma_rules_complete(s, p + 14, m.4);
}

pub proof fn lemma_plan_sound(s: Seq<u8>, p: int)
    requires parse_plan(s, p) is Some,
    ensures ({
        let (m, e) = parse_plan(s, p).unwrap();
        valid_plan(m) && e == p + enc_plan(m).len() && at(s, p, enc_plan(m))
    }),
{
    let (m, e) = parse_plan(s, p).unwrap();
    let count = u32_at(s, p + 10);
    lemma_usize_sound(s, p);
    lemma_byte_at(s, p + 4);
    lemma_byte_at(s, p + 5);
    lemma_usize_sound(s, p + 6);
    lemma_usize_sound(s, p + 10);
    assert(parse_rules(s, p + 14, count as nat) is Some);
    lemma_rules_sound(s, p + 14, count as nat);
    assert(m.4.len() == count);
    let (n, r) = (enc_usize(count), enc_rules(m.4));
    lemma_join(s, p + 10, n, r);
    lemma_join(s, p + 6, enc_usize(m.3), n + r);
    lemma_join(s, p + 5, seq![m.2], enc_usize(m.3) + (n + r));
    lemma_join(s, p + 4, seq![m.1], seq![m.2] + (enc_usize(m.3) + (n + r)));
    lemma_join(s, p, enc_usize(m.0), seq![m.1] + (seq![m.2] + (enc_usize(m.3) + (n + r))));
}

pub fn read_plan(bytes: &[u8], pos: usize) -> (r: Result<(Plan, usize), i32>)
    ensures match r {
        Ok((v, e)) => parse_plan(bytes@, pos as int) == Some((plan_model(v), e as int)),
        Err(_) => parse_plan(bytes@, pos as int) is None,
    },
{
    let (origin, p1) = match read_usize(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (method, p2) = match read_u8(bytes, p1) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (credentials, p3) = match read_u8(bytes, p2) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (request_bytes, p4) = match read_usize(bytes, p3) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (count, p5) = match read_count(bytes, p4, MAX_VEC_LEN) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (fields, e) = match read_rules(bytes, p5, count) { Ok(x) => x, Err(c) => { return Err(c); } };
    Ok((Plan { origin, method, credentials, request_bytes, fields }, e))
}

pub fn write_plan(out: &mut Vec<u8>, plan: &Plan) -> (r: Result<(), i32>)
    ensures r is Ok == valid_plan(plan_model(*plan)),
        r is Ok ==> final(out)@ == old(out)@ + enc_plan(plan_model(*plan)),
        r is Err ==> final(out)@ == old(out)@,
{
    proof { assert(rules_model(plan.fields@).len() == plan.fields@.len()); }
    if plan.origin as u64 > 0xffff_ffffu64 || plan.request_bytes as u64 > 0xffff_ffffu64
        || plan.fields.len() > MAX_VEC_LEN {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let start = out.len();
    let _ = write_usize(out, plan.origin);
    write_u8(out, plan.method);
    write_u8(out, plan.credentials);
    let _ = write_usize(out, plan.request_bytes);
    let _ = write_usize(out, plan.fields.len());
    match write_rules(out, &plan.fields) {
        Ok(()) => {},
        Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
    }
    proof {
        assert(final(out)@ =~= old(out)@ + enc_plan(plan_model(*plan)));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Exact decoders and FM-05 round-trip / trailing-byte theorems.

pub open spec fn parse_request_exact(s: Seq<u8>) -> Option<RequestModel> {
    match parse_request(s, 0) { Some((m, e)) => if e == s.len() { Some(m) } else { None }, None => None }
}

pub open spec fn parse_plan_exact(s: Seq<u8>) -> Option<PlanModel> {
    match parse_plan(s, 0) { Some((m, e)) => if e == s.len() { Some(m) } else { None }, None => None }
}

pub open spec fn parse_field_exact(s: Seq<u8>) -> Option<FieldModel> {
    match parse_field(s, 0) { Some((m, e)) => if e == s.len() { Some(m) } else { None }, None => None }
}

pub open spec fn parse_grant_exact(s: Seq<u8>) -> Option<Grant> {
    match parse_grant(s, 0) { Some((m, e)) => if e == s.len() { Some(m) } else { None }, None => None }
}

pub fn decode_grant(bytes: &[u8]) -> (r: Result<Grant, i32>)
    ensures match r {
        Ok(g) => parse_grant_exact(bytes@) == Some(g) && bytes@ == enc_grant(g) && valid_grant(g),
        Err(_) => parse_grant_exact(bytes@) is None,
    },
        forall|g: Grant| valid_grant(g) && #[trigger] enc_grant(g) == bytes@ ==> r == Ok::<Grant, i32>(g),
{
    let r = match read_grant(bytes, 0) {
        Ok((g, end)) => match finish(end, bytes.len()) { Ok(()) => Ok(g), Err(c) => Err(c) },
        Err(c) => Err(c),
    };
    proof {
        assert(bytes@.subrange(0, bytes@.len() as int) =~= bytes@);
        if parse_grant(bytes@, 0) is Some { lemma_grant_sound(bytes@, 0); }
        assert forall|g: Grant| valid_grant(g) && #[trigger] enc_grant(g) == bytes@
            implies r == Ok::<Grant, i32>(g) by {
            lemma_grant_complete(bytes@, 0, g);
        }
    }
    r
}

pub fn decode_field(bytes: &[u8]) -> (r: Result<Field, i32>)
    ensures match r {
        Ok(f) => parse_field_exact(bytes@) == Some(field_model(f)) && bytes@ == enc_field(field_model(f))
            && valid_field(field_model(f)),
        Err(_) => parse_field_exact(bytes@) is None,
    },
        forall|m: FieldModel| valid_field(m) && #[trigger] enc_field(m) == bytes@ ==>
            r is Ok && field_model(r->Ok_0) == m,
{
    let r = match read_field(bytes, 0) {
        Ok((f, end)) => match finish(end, bytes.len()) { Ok(()) => Ok(f), Err(c) => Err(c) },
        Err(c) => Err(c),
    };
    proof {
        assert(bytes@.subrange(0, bytes@.len() as int) =~= bytes@);
        if parse_field(bytes@, 0) is Some { lemma_field_sound(bytes@, 0); }
        assert forall|m: FieldModel| valid_field(m) && #[trigger] enc_field(m) == bytes@
            implies r is Ok && field_model(r->Ok_0) == m by {
            lemma_field_complete(bytes@, 0, m);
        }
    }
    r
}

pub fn decode_request(bytes: &[u8]) -> (r: Result<Request, i32>)
    ensures match r {
        Ok(v) => parse_request_exact(bytes@) == Some(request_model(v))
            && bytes@ == enc_request(request_model(v)) && valid_request(request_model(v)),
        Err(_) => parse_request_exact(bytes@) is None,
    },
        forall|m: RequestModel| valid_request(m) && #[trigger] enc_request(m) == bytes@ ==>
            r is Ok && request_model(r->Ok_0) == m,
{
    let r = match read_request(bytes, 0) {
        Ok((v, end)) => match finish(end, bytes.len()) { Ok(()) => Ok(v), Err(c) => Err(c) },
        Err(c) => Err(c),
    };
    proof {
        assert(bytes@.subrange(0, bytes@.len() as int) =~= bytes@);
        if parse_request(bytes@, 0) is Some { lemma_request_sound(bytes@, 0); }
        assert forall|m: RequestModel| valid_request(m) && #[trigger] enc_request(m) == bytes@
            implies r is Ok && request_model(r->Ok_0) == m by {
            lemma_request_complete(bytes@, 0, m);
        }
    }
    r
}

pub fn decode_plan(bytes: &[u8]) -> (r: Result<Plan, i32>)
    ensures match r {
        Ok(v) => parse_plan_exact(bytes@) == Some(plan_model(v))
            && bytes@ == enc_plan(plan_model(v)) && valid_plan(plan_model(v)),
        Err(_) => parse_plan_exact(bytes@) is None,
    },
        forall|m: PlanModel| valid_plan(m) && #[trigger] enc_plan(m) == bytes@ ==>
            r is Ok && plan_model(r->Ok_0) == m,
{
    let r = match read_plan(bytes, 0) {
        Ok((v, end)) => match finish(end, bytes.len()) { Ok(()) => Ok(v), Err(c) => Err(c) },
        Err(c) => Err(c),
    };
    proof {
        assert(bytes@.subrange(0, bytes@.len() as int) =~= bytes@);
        if parse_plan(bytes@, 0) is Some { lemma_plan_sound(bytes@, 0); }
        assert forall|m: PlanModel| valid_plan(m) && #[trigger] enc_plan(m) == bytes@
            implies r is Ok && plan_model(r->Ok_0) == m by {
            lemma_plan_complete(bytes@, 0, m);
        }
    }
    r
}

pub proof fn grant_roundtrip(g: Grant, extra: Seq<u8>)
    requires valid_grant(g),
    ensures parse_grant_exact(enc_grant(g)) == Some(g),
        extra.len() > 0 ==> parse_grant_exact(enc_grant(g) + extra) is None,
{
    let s = enc_grant(g);
    assert(s.subrange(0, s.len() as int) =~= s);
    lemma_grant_complete(s, 0, g);
    let t = s + extra;
    assert(t.subrange(0, s.len() as int) =~= s);
    lemma_grant_complete(t, 0, g);
}

pub proof fn field_roundtrip(m: FieldModel, extra: Seq<u8>)
    requires valid_field(m),
    ensures parse_field_exact(enc_field(m)) == Some(m),
        extra.len() > 0 ==> parse_field_exact(enc_field(m) + extra) is None,
{
    let s = enc_field(m);
    assert(s.subrange(0, s.len() as int) =~= s);
    lemma_field_complete(s, 0, m);
    let t = s + extra;
    assert(t.subrange(0, s.len() as int) =~= s);
    lemma_field_complete(t, 0, m);
}

/// FM-05 exact round-trip and trailing-byte rejection for broker requests.
pub proof fn request_roundtrip(m: RequestModel, extra: Seq<u8>)
    requires valid_request(m),
    ensures parse_request_exact(enc_request(m)) == Some(m),
        extra.len() > 0 ==> parse_request_exact(enc_request(m) + extra) is None,
{
    let s = enc_request(m);
    assert(s.subrange(0, s.len() as int) =~= s);
    lemma_request_complete(s, 0, m);
    let t = s + extra;
    assert(t.subrange(0, s.len() as int) =~= s);
    lemma_request_complete(t, 0, m);
}

/// FM-05 exact round-trip and trailing-byte rejection for broker plans.
pub proof fn plan_roundtrip(m: PlanModel, extra: Seq<u8>)
    requires valid_plan(m),
    ensures parse_plan_exact(enc_plan(m)) == Some(m),
        extra.len() > 0 ==> parse_plan_exact(enc_plan(m) + extra) is None,
{
    let s = enc_plan(m);
    assert(s.subrange(0, s.len() as int) =~= s);
    lemma_plan_complete(s, 0, m);
    let t = s + extra;
    assert(t.subrange(0, s.len() as int) =~= s);
    lemma_plan_complete(t, 0, m);
}

// ---------------------------------------------------------------------------
// Optional query values and the unissuable local plan.

/// `None` -> `b"-"`, `Some(v)` -> `b"=" ++ v` (including `Some(b"")` -> `b"="`).
pub open spec fn opt_query_bytes(value: Option<Seq<u8>>) -> Seq<u8> {
    match value {
        None => seq![QUERY_OPT_ABSENT_PREFIX],
        Some(v) => seq![QUERY_OPT_PRESENT_PREFIX] + v,
    }
}

pub open spec fn opt_slice_view(value: Option<&[u8]>) -> Option<Seq<u8>> {
    match value { Some(v) => Some(v@), None => None }
}

pub fn encode_opt_query(value: Option<&[u8]>) -> (out: Vec<u8>)
    ensures out@ == opt_query_bytes(opt_slice_view(value)),
{
    let mut out: Vec<u8> = Vec::new();
    match value {
        None => { out.push(QUERY_OPT_ABSENT_PREFIX); },
        Some(bytes) => {
            out.push(QUERY_OPT_PRESENT_PREFIX);
            let mut i = 0;
            while i < bytes.len()
                invariant i <= bytes.len(), out@ == seq![QUERY_OPT_PRESENT_PREFIX] + bytes@.subrange(0, i as int),
                decreases bytes.len() - i,
            {
                out.push(bytes[i]);
                proof {
                    assert(seq![QUERY_OPT_PRESENT_PREFIX] + bytes@.subrange(0, i + 1)
                        =~= (seq![QUERY_OPT_PRESENT_PREFIX] + bytes@.subrange(0, i as int)).push(bytes@[i as int]));
                }
                i += 1;
            }
            proof { assert(bytes@.subrange(0, bytes@.len() as int) =~= bytes@); }
        },
    }
    proof { assert(out@ =~= opt_query_bytes(opt_slice_view(value))); }
    out
}

/// FM-05 optional-query injectivity: absent, present-empty and distinct
/// present values never collide.
pub proof fn opt_query_injective(a: Option<Seq<u8>>, b: Option<Seq<u8>>)
    requires opt_query_bytes(a) == opt_query_bytes(b),
    ensures a == b,
{
    assert(opt_query_bytes(a)[0] == opt_query_bytes(b)[0]);
    match (a, b) {
        (Some(x), Some(y)) => {
            assert(x =~= opt_query_bytes(a).subrange(1, opt_query_bytes(a).len() as int));
            assert(y =~= opt_query_bytes(b).subrange(1, opt_query_bytes(b).len() as int));
        },
        (None, None) => {},
        (Some(_), None) => { assert(opt_query_bytes(a)[0] == QUERY_OPT_PRESENT_PREFIX); },
        (None, Some(_)) => { assert(opt_query_bytes(b)[0] == QUERY_OPT_PRESENT_PREFIX); },
    }
}

/// Every optional-query encoding of printable bytes is an admissible query field.
pub proof fn opt_query_field_bytes(value: Option<Seq<u8>>)
    requires match value {
        Some(v) => forall|i: int| 0 <= i < v.len() ==> #[trigger] v[i] >= 32 && v[i] != 127,
        None => true,
    },
    ensures crate::dispatch::field_bytes(1, opt_query_bytes(value)),
{
    let s = opt_query_bytes(value);
    assert forall|i: int| 0 <= i < s.len() implies #[trigger] s[i] >= 32 && s[i] != 127 by {
        if i > 0 {
            match value { Some(v) => { assert(s[i] == v[i - 1]); }, None => {} }
        }
    }
}

pub open spec fn unissuable_plan(plan: &Plan) -> bool {
    plan.origin == ORIGIN_NONE && plan.method == METHOD_NONE && plan.credentials == CREDENTIALS_NONE
        && plan.request_bytes == 0 && plan.fields@.len() == 0
}

/// Canonical local-only plan: local capabilities keep mediated Call/Return
/// grants while every Issue against this plan is rejected.
pub fn unissuable_local_plan() -> (plan: Plan)
    ensures unissuable_plan(&plan),
{
    Plan { origin: ORIGIN_NONE, method: METHOD_NONE, credentials: CREDENTIALS_NONE,
        request_bytes: 0, fields: Vec::new() }
}

/// FM-05 unissuable-plan theorem: no request satisfies the local-only plan,
/// so no dispatch can ever be admitted against it.
pub proof fn unissuable_plan_unsatisfiable(plan: &Plan)
    requires unissuable_plan(plan),
    ensures forall|request: Request| !crate::dispatch::request_allowed(plan, &request),
        forall|policy: crate::effect_plan::Policy, call: Invocation, instance: usize, generation: usize,
            alive: bool, request: Request|
            !crate::dispatch::dispatch_allowed(&policy, call, instance, generation, alive, plan, &request),
{
}

}
