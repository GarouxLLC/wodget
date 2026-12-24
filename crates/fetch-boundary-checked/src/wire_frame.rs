//! FM-05 verified frame codec and codec-to-`Machine::step` trace preservation.
//!
//! Frame decoders are proved sound: every accepted input is exactly the
//! canonical encoding of the decoded frame. `step_wire` composes the verified
//! frame decoder, `Machine::step` and the verified observation encoder, and
//! re-establishes `machine_trace_mediation` / `machine_trace_transfer` for the
//! newly recorded step.
use crate::authority::{Atom, Handle, Owner};
use crate::effect_plan::Grant;
use crate::mediation::{Command, Frame, Machine, Observation};
use crate::wire_core::*;
use vstd::prelude::*;

verus! {

pub const OWNER_HOST: u8 = 0;
pub const OWNER_ACTOR: u8 = 1;
pub const OWNER_ADAPTER: u8 = 2;

pub const HANDLE_ACTOR_API: u8 = 0;
pub const HANDLE_TRANSPORT: u8 = 1;
pub const HANDLE_NATIVE_FETCH: u8 = 2;
pub const HANDLE_BROWSER_GLOBAL: u8 = 3;
pub const HANDLE_EVALUATOR: u8 = 4;

pub const ATOM_DATA: u8 = 0;
pub const ATOM_CALLABLE: u8 = 1;

pub const CMD_ENTER: u8 = 0;
pub const CMD_CALL: u8 = 1;
pub const CMD_ISSUE: u8 = 2;
pub const CMD_RETURN: u8 = 3;
pub const CMD_DELIVER: u8 = 4;
pub const CMD_CAPTURE: u8 = 5;
pub const CMD_CANCEL: u8 = 6;
pub const CMD_DISPOSE: u8 = 7;
pub const CMD_REPLACE_GENERATION: u8 = 8;
pub const CMD_AMBIENT: u8 = 9;

/// The bytes `[p, e)` of `s` are exactly `enc`.
pub open spec fn decoded(s: Seq<u8>, p: int, e: int, enc: Seq<u8>) -> bool {
    e == p + enc.len() && at(s, p, enc)
}

pub open spec fn enc_owner(o: Owner) -> Seq<u8> {
    match o {
        Owner::Host => seq![OWNER_HOST],
        Owner::Actor { actor, instance, generation } => seq![OWNER_ACTOR]
            + (enc_usize(actor) + (enc_usize(instance) + enc_usize(generation))),
        Owner::Adapter { grant, instance, generation, invocation } => seq![OWNER_ADAPTER]
            + (enc_grant(grant) + (enc_usize(instance) + (enc_usize(generation) + enc_usize(invocation)))),
    }
}

pub open spec fn enc_handle(h: Handle) -> Seq<u8> {
    match h {
        Handle::ActorApi { actor, instance, generation } => seq![HANDLE_ACTOR_API]
            + (enc_usize(actor) + (enc_usize(instance) + enc_usize(generation))),
        Handle::Transport { grant, instance, generation, invocation } => seq![HANDLE_TRANSPORT]
            + (enc_grant(grant) + (enc_usize(instance) + (enc_usize(generation) + enc_usize(invocation)))),
        Handle::NativeFetch => seq![HANDLE_NATIVE_FETCH],
        Handle::BrowserGlobal => seq![HANDLE_BROWSER_GLOBAL],
        Handle::Evaluator => seq![HANDLE_EVALUATOR],
    }
}

pub open spec fn enc_atom(a: Atom) -> Seq<u8> {
    match a { Atom::Data => seq![ATOM_DATA], Atom::Callable(h) => seq![ATOM_CALLABLE] + enc_handle(h) }
}

pub open spec fn enc_atom_seq(v: Seq<Atom>) -> Seq<u8>
    decreases v.len(),
{
    if v.len() == 0 { Seq::empty() } else { enc_atom_seq(v.drop_last()) + enc_atom(v.last()) }
}

pub open spec fn enc_atoms(v: Seq<Atom>) -> Seq<u8> { enc_usize(v.len() as usize) + enc_atom_seq(v) }

pub open spec fn enc_usize_seq(v: Seq<usize>) -> Seq<u8>
    decreases v.len(),
{
    if v.len() == 0 { Seq::empty() } else { enc_usize_seq(v.drop_last()) + enc_usize(v.last()) }
}

pub open spec fn enc_sources(v: Seq<usize>) -> Seq<u8> { enc_usize(v.len() as usize) + enc_usize_seq(v) }

pub open spec fn enc_call_payload(api: usize, grant: Grant, declared_slot: usize, approved_slot: usize,
    arguments: Seq<Atom>) -> Seq<u8>
{
    enc_usize(api) + (enc_grant(grant) + (enc_usize(declared_slot) + (enc_usize(approved_slot)
        + enc_atoms(arguments))))
}

pub open spec fn enc_issue_payload(handle: usize, invocation: usize, declared_slot: usize,
    approved_slot: usize, request: RequestModel) -> Seq<u8>
{
    enc_usize(handle) + (enc_usize(invocation) + (enc_usize(declared_slot) + (enc_usize(approved_slot)
        + enc_request(request))))
}

pub open spec fn enc_transfer_payload(invocation: usize, value: Seq<Atom>) -> Seq<u8> {
    enc_usize(invocation) + enc_atoms(value)
}

pub open spec fn enc_command(c: Command) -> Seq<u8> {
    match c {
        Command::Enter => seq![CMD_ENTER],
        Command::Call { api, grant, declared_slot, approved_slot, arguments } => seq![CMD_CALL]
            + enc_call_payload(api, grant, declared_slot, approved_slot, arguments@),
        Command::Issue { handle, invocation, declared_slot, approved_slot, request } => seq![CMD_ISSUE]
            + enc_issue_payload(handle, invocation, declared_slot, approved_slot, request_model(request)),
        Command::Return { invocation, value } => seq![CMD_RETURN] + enc_transfer_payload(invocation, value@),
        Command::Deliver { invocation, value } => seq![CMD_DELIVER] + enc_transfer_payload(invocation, value@),
        Command::Capture { sources } => seq![CMD_CAPTURE] + enc_sources(sources@),
        Command::Cancel { invocation } => seq![CMD_CANCEL] + enc_usize(invocation),
        Command::Dispose => seq![CMD_DISPOSE],
        Command::ReplaceGeneration => seq![CMD_REPLACE_GENERATION],
        Command::Ambient => seq![CMD_AMBIENT],
    }
}

pub open spec fn enc_frame(f: Frame) -> Seq<u8> { enc_owner(f.caller) + enc_command(f.command) }

// ---------------------------------------------------------------------------
// Small soundness helpers over the verified primitive readers.

proof fn lemma_usize_decoded(s: Seq<u8>, p: int)
    requires parse_usize(s, p) is Some,
    ensures decoded(s, p, p + 4, enc_usize(parse_usize(s, p).unwrap().0)),
{
    lemma_usize_sound(s, p);
}

proof fn lemma_three_usize(s: Seq<u8>, p: int, a: usize, b: usize, c: usize)
    requires parse_usize(s, p) == Some((a, p + 4)), parse_usize(s, p + 4) == Some((b, p + 8)),
        parse_usize(s, p + 8) == Some((c, p + 12)),
    ensures decoded(s, p, p + 12, enc_usize(a) + (enc_usize(b) + enc_usize(c))),
{
    lemma_usize_sound(s, p);
    lemma_usize_sound(s, p + 4);
    lemma_usize_sound(s, p + 8);
    lemma_join(s, p + 4, enc_usize(b), enc_usize(c));
    lemma_join(s, p, enc_usize(a), enc_usize(b) + enc_usize(c));
}

proof fn lemma_grant_three_usize(s: Seq<u8>, p: int, g: Grant, a: usize, b: usize, c: usize)
    requires parse_grant(s, p) == Some((g, p + 21)), parse_usize(s, p + 21) == Some((a, p + 25)),
        parse_usize(s, p + 25) == Some((b, p + 29)), parse_usize(s, p + 29) == Some((c, p + 33)),
    ensures decoded(s, p, p + 33, enc_grant(g) + (enc_usize(a) + (enc_usize(b) + enc_usize(c)))),
{
    lemma_grant_sound(s, p);
    lemma_three_usize(s, p + 21, a, b, c);
    lemma_join(s, p, enc_grant(g), enc_usize(a) + (enc_usize(b) + enc_usize(c)));
}

// ---------------------------------------------------------------------------
// Owner / Handle / Atom readers.

pub fn read_owner(bytes: &[u8], pos: usize) -> (r: Result<(Owner, usize), i32>)
    ensures r is Ok ==> decoded(bytes@, pos as int, r->Ok_0.1 as int, enc_owner(r->Ok_0.0)),
{
    let (tag, q) = match read_u8(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof { lemma_byte_at(bytes@, pos as int); }
    if tag == OWNER_HOST { return Ok((Owner::Host, q)); }
    if tag == OWNER_ACTOR {
        let (actor, q1) = match read_usize(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (instance, q2) = match read_usize(bytes, q1) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (generation, e) = match read_usize(bytes, q2) { Ok(x) => x, Err(c) => { return Err(c); } };
        proof {
            lemma_three_usize(bytes@, q as int, actor, instance, generation);
            lemma_join(bytes@, pos as int, seq![tag], enc_usize(actor) + (enc_usize(instance) + enc_usize(generation)));
        }
        return Ok((Owner::Actor { actor, instance, generation }, e));
    }
    if tag == OWNER_ADAPTER {
        let (grant, q1) = match read_grant(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (instance, q2) = match read_usize(bytes, q1) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (generation, q3) = match read_usize(bytes, q2) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (invocation, e) = match read_usize(bytes, q3) { Ok(x) => x, Err(c) => { return Err(c); } };
        proof {
            lemma_grant_three_usize(bytes@, q as int, grant, instance, generation, invocation);
            lemma_join(bytes@, pos as int, seq![tag], enc_grant(grant)
                + (enc_usize(instance) + (enc_usize(generation) + enc_usize(invocation))));
        }
        return Ok((Owner::Adapter { grant, instance, generation, invocation }, e));
    }
    Err(ERR_INVALID_TAG)
}

pub fn read_handle(bytes: &[u8], pos: usize) -> (r: Result<(Handle, usize), i32>)
    ensures r is Ok ==> decoded(bytes@, pos as int, r->Ok_0.1 as int, enc_handle(r->Ok_0.0)),
{
    let (tag, q) = match read_u8(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof { lemma_byte_at(bytes@, pos as int); }
    if tag == HANDLE_ACTOR_API {
        let (actor, q1) = match read_usize(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (instance, q2) = match read_usize(bytes, q1) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (generation, e) = match read_usize(bytes, q2) { Ok(x) => x, Err(c) => { return Err(c); } };
        proof {
            lemma_three_usize(bytes@, q as int, actor, instance, generation);
            lemma_join(bytes@, pos as int, seq![tag], enc_usize(actor) + (enc_usize(instance) + enc_usize(generation)));
        }
        return Ok((Handle::ActorApi { actor, instance, generation }, e));
    }
    if tag == HANDLE_TRANSPORT {
        let (grant, q1) = match read_grant(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (instance, q2) = match read_usize(bytes, q1) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (generation, q3) = match read_usize(bytes, q2) { Ok(x) => x, Err(c) => { return Err(c); } };
        let (invocation, e) = match read_usize(bytes, q3) { Ok(x) => x, Err(c) => { return Err(c); } };
        proof {
            lemma_grant_three_usize(bytes@, q as int, grant, instance, generation, invocation);
            lemma_join(bytes@, pos as int, seq![tag], enc_grant(grant)
                + (enc_usize(instance) + (enc_usize(generation) + enc_usize(invocation))));
        }
        return Ok((Handle::Transport { grant, instance, generation, invocation }, e));
    }
    if tag == HANDLE_NATIVE_FETCH { return Ok((Handle::NativeFetch, q)); }
    if tag == HANDLE_BROWSER_GLOBAL { return Ok((Handle::BrowserGlobal, q)); }
    if tag == HANDLE_EVALUATOR { return Ok((Handle::Evaluator, q)); }
    Err(ERR_INVALID_TAG)
}

pub fn read_atom(bytes: &[u8], pos: usize) -> (r: Result<(Atom, usize), i32>)
    ensures r is Ok ==> decoded(bytes@, pos as int, r->Ok_0.1 as int, enc_atom(r->Ok_0.0)),
{
    let (tag, q) = match read_u8(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof { lemma_byte_at(bytes@, pos as int); }
    if tag == ATOM_DATA { return Ok((Atom::Data, q)); }
    if tag == ATOM_CALLABLE {
        let (handle, e) = match read_handle(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        proof { lemma_join(bytes@, pos as int, seq![tag], enc_handle(handle)); }
        return Ok((Atom::Callable(handle), e));
    }
    Err(ERR_INVALID_TAG)
}

pub fn read_atoms(bytes: &[u8], pos: usize) -> (r: Result<(Vec<Atom>, usize), i32>)
    ensures r is Ok ==> decoded(bytes@, pos as int, r->Ok_0.1 as int, enc_atoms(r->Ok_0.0@))
        && r->Ok_0.0@.len() <= MAX_VEC_LEN,
{
    let (count, start) = match read_count(bytes, pos, MAX_VEC_LEN) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof {
        lemma_usize_sound(bytes@, pos as int);
        assert(bytes@.subrange(start as int, start as int) =~= Seq::<u8>::empty());
    }
    let mut atoms: Vec<Atom> = Vec::new();
    let mut cur = start;
    let mut i: usize = 0;
    while i < count
        invariant i <= count, count <= MAX_VEC_LEN, atoms@.len() == i, start == pos + 4,
            decoded(bytes@, start as int, cur as int, enc_atom_seq(atoms@)),
        decreases count - i,
    {
        let (atom, next) = match read_atom(bytes, cur) { Ok(x) => x, Err(c) => { return Err(c); } };
        let ghost before = atoms@;
        atoms.push(atom);
        proof {
            lemma_join(bytes@, start as int, enc_atom_seq(before), enc_atom(atom));
            assert(atoms@.drop_last() =~= before);
        }
        cur = next;
        i += 1;
    }
    proof { lemma_join(bytes@, pos as int, enc_usize(count), enc_atom_seq(atoms@)); }
    Ok((atoms, cur))
}

fn read_sources(bytes: &[u8], pos: usize) -> (r: Result<(Vec<usize>, usize), i32>)
    ensures r is Ok ==> decoded(bytes@, pos as int, r->Ok_0.1 as int, enc_sources(r->Ok_0.0@)),
{
    let (count, start) = match read_count(bytes, pos, MAX_VEC_LEN) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof {
        lemma_usize_sound(bytes@, pos as int);
        assert(bytes@.subrange(start as int, start as int) =~= Seq::<u8>::empty());
    }
    let mut sources: Vec<usize> = Vec::new();
    let mut cur = start;
    let mut i: usize = 0;
    while i < count
        invariant i <= count, count <= MAX_VEC_LEN, sources@.len() == i, start == pos + 4,
            decoded(bytes@, start as int, cur as int, enc_usize_seq(sources@)),
        decreases count - i,
    {
        let (source, next) = match read_usize(bytes, cur) { Ok(x) => x, Err(c) => { return Err(c); } };
        let ghost before = sources@;
        sources.push(source);
        proof {
            lemma_usize_sound(bytes@, cur as int);
            lemma_join(bytes@, start as int, enc_usize_seq(before), enc_usize(source));
            assert(sources@.drop_last() =~= before);
        }
        cur = next;
        i += 1;
    }
    proof { lemma_join(bytes@, pos as int, enc_usize(count), enc_usize_seq(sources@)); }
    Ok((sources, cur))
}

// ---------------------------------------------------------------------------
// Command / Frame readers.

fn read_call(bytes: &[u8], q: usize) -> (r: Result<(Command, usize), i32>)
    ensures r is Ok ==> match r->Ok_0.0 {
        Command::Call { api, grant, declared_slot, approved_slot, arguments } =>
            decoded(bytes@, q as int, r->Ok_0.1 as int,
                enc_call_payload(api, grant, declared_slot, approved_slot, arguments@)),
        _ => false,
    },
{
    let (api, q1) = match read_usize(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (grant, q2) = match read_grant(bytes, q1) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (declared_slot, q3) = match read_usize(bytes, q2) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (approved_slot, q4) = match read_usize(bytes, q3) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (arguments, e) = match read_atoms(bytes, q4) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof {
        let s = bytes@;
        let args = enc_atoms(arguments@);
        lemma_usize_sound(s, q as int);
        lemma_grant_sound(s, q1 as int);
        lemma_usize_sound(s, q2 as int);
        lemma_usize_sound(s, q3 as int);
        lemma_join(s, q3 as int, enc_usize(approved_slot), args);
        lemma_join(s, q2 as int, enc_usize(declared_slot), enc_usize(approved_slot) + args);
        lemma_join(s, q1 as int, enc_grant(grant), enc_usize(declared_slot) + (enc_usize(approved_slot) + args));
        lemma_join(s, q as int, enc_usize(api), enc_grant(grant)
            + (enc_usize(declared_slot) + (enc_usize(approved_slot) + args)));
    }
    Ok((Command::Call { api, grant, declared_slot, approved_slot, arguments }, e))
}

fn read_issue(bytes: &[u8], q: usize) -> (r: Result<(Command, usize), i32>)
    ensures r is Ok ==> match r->Ok_0.0 {
        Command::Issue { handle, invocation, declared_slot, approved_slot, request } =>
            decoded(bytes@, q as int, r->Ok_0.1 as int,
                enc_issue_payload(handle, invocation, declared_slot, approved_slot, request_model(request))),
        _ => false,
    },
{
    let (handle, q1) = match read_usize(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (invocation, q2) = match read_usize(bytes, q1) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (declared_slot, q3) = match read_usize(bytes, q2) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (approved_slot, q4) = match read_usize(bytes, q3) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (request, e) = match read_request(bytes, q4) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof {
        let s = bytes@;
        let req = enc_request(request_model(request));
        lemma_request_sound(s, q4 as int);
        lemma_usize_sound(s, q as int);
        lemma_usize_sound(s, q1 as int);
        lemma_usize_sound(s, q2 as int);
        lemma_usize_sound(s, q3 as int);
        lemma_join(s, q3 as int, enc_usize(approved_slot), req);
        lemma_join(s, q2 as int, enc_usize(declared_slot), enc_usize(approved_slot) + req);
        lemma_join(s, q1 as int, enc_usize(invocation), enc_usize(declared_slot) + (enc_usize(approved_slot) + req));
        lemma_join(s, q as int, enc_usize(handle), enc_usize(invocation)
            + (enc_usize(declared_slot) + (enc_usize(approved_slot) + req)));
    }
    Ok((Command::Issue { handle, invocation, declared_slot, approved_slot, request }, e))
}

fn read_transfer(bytes: &[u8], q: usize) -> (r: Result<(usize, Vec<Atom>, usize), i32>)
    ensures r is Ok ==> decoded(bytes@, q as int, r->Ok_0.2 as int,
        enc_transfer_payload(r->Ok_0.0, r->Ok_0.1@)),
{
    let (invocation, q1) = match read_usize(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (value, e) = match read_atoms(bytes, q1) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof {
        lemma_usize_sound(bytes@, q as int);
        lemma_join(bytes@, q as int, enc_usize(invocation), enc_atoms(value@));
    }
    Ok((invocation, value, e))
}

pub fn read_command(bytes: &[u8], pos: usize) -> (r: Result<(Command, usize), i32>)
    ensures r is Ok ==> decoded(bytes@, pos as int, r->Ok_0.1 as int, enc_command(r->Ok_0.0)),
{
    let (tag, q) = match read_u8(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof { lemma_byte_at(bytes@, pos as int); }
    let ghost t = seq![tag];
    if tag == CMD_ENTER { return Ok((Command::Enter, q)); }
    if tag == CMD_CALL {
        let (command, e) = match read_call(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        proof {
            match &command {
                Command::Call { api, grant, declared_slot, approved_slot, arguments } =>
                    lemma_join(bytes@, pos as int, t,
                        enc_call_payload(*api, *grant, *declared_slot, *approved_slot, arguments@)),
                _ => {},
            }
        }
        return Ok((command, e));
    }
    if tag == CMD_ISSUE {
        let (command, e) = match read_issue(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        proof {
            match &command {
                Command::Issue { handle, invocation, declared_slot, approved_slot, request } =>
                    lemma_join(bytes@, pos as int, t,
                        enc_issue_payload(*handle, *invocation, *declared_slot, *approved_slot, request_model(*request))),
                _ => {},
            }
        }
        return Ok((command, e));
    }
    if tag == CMD_RETURN || tag == CMD_DELIVER {
        let (invocation, value, e) = match read_transfer(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        proof { lemma_join(bytes@, pos as int, t, enc_transfer_payload(invocation, value@)); }
        if tag == CMD_RETURN { return Ok((Command::Return { invocation, value }, e)); }
        return Ok((Command::Deliver { invocation, value }, e));
    }
    if tag == CMD_CAPTURE {
        let (sources, e) = match read_sources(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        proof { lemma_join(bytes@, pos as int, t, enc_sources(sources@)); }
        return Ok((Command::Capture { sources }, e));
    }
    if tag == CMD_CANCEL {
        let (invocation, e) = match read_usize(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
        proof {
            lemma_usize_sound(bytes@, q as int);
            lemma_join(bytes@, pos as int, t, enc_usize(invocation));
        }
        return Ok((Command::Cancel { invocation }, e));
    }
    if tag == CMD_DISPOSE { return Ok((Command::Dispose, q)); }
    if tag == CMD_REPLACE_GENERATION { return Ok((Command::ReplaceGeneration, q)); }
    if tag == CMD_AMBIENT { return Ok((Command::Ambient, q)); }
    Err(ERR_INVALID_TAG)
}

pub fn read_frame(bytes: &[u8], pos: usize) -> (r: Result<(Frame, usize), i32>)
    ensures r is Ok ==> decoded(bytes@, pos as int, r->Ok_0.1 as int, enc_frame(r->Ok_0.0)),
{
    let (caller, q) = match read_owner(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (command, e) = match read_command(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof { lemma_join(bytes@, pos as int, enc_owner(caller), enc_command(command)); }
    Ok((Frame { caller, command }, e))
}

/// Exact frame decoder: any trailing byte rejects; every accepted input is the
/// canonical encoding of the returned frame.
pub fn decode_frame(bytes: &[u8]) -> (r: Result<Frame, i32>)
    ensures r is Ok ==> bytes@ == enc_frame(r->Ok_0),
{
    let (frame, end) = match read_frame(bytes, 0) { Ok(x) => x, Err(c) => { return Err(c); } };
    match finish(end, bytes.len()) { Ok(()) => {}, Err(c) => { return Err(c); } }
    proof { assert(bytes@.subrange(0, bytes@.len() as int) =~= bytes@); }
    Ok(frame)
}

// ---------------------------------------------------------------------------
// Frame writers (each rolls back on refusal).

pub fn write_owner(out: &mut Vec<u8>, o: Owner) -> (r: Result<(), i32>)
    ensures r is Ok ==> final(out)@ == old(out)@ + enc_owner(o),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match o {
        Owner::Host => { write_u8(out, OWNER_HOST); },
        Owner::Actor { actor, instance, generation } => {
            if actor as u64 > 0xffff_ffffu64 || instance as u64 > 0xffff_ffffu64
                || generation as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
            write_u8(out, OWNER_ACTOR);
            let _ = write_usize(out, actor);
            let _ = write_usize(out, instance);
            let _ = write_usize(out, generation);
        },
        Owner::Adapter { grant, instance, generation, invocation } => {
            if instance as u64 > 0xffff_ffffu64 || generation as u64 > 0xffff_ffffu64
                || invocation as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
            write_u8(out, OWNER_ADAPTER);
            match write_grant(out, grant) {
                Ok(()) => {},
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
            }
            let _ = write_usize(out, instance);
            let _ = write_usize(out, generation);
            let _ = write_usize(out, invocation);
        },
    }
    proof { assert(final(out)@ =~= old(out)@ + enc_owner(o)); }
    Ok(())
}

pub fn write_handle(out: &mut Vec<u8>, h: Handle) -> (r: Result<(), i32>)
    ensures r is Ok ==> final(out)@ == old(out)@ + enc_handle(h),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match h {
        Handle::ActorApi { actor, instance, generation } => {
            if actor as u64 > 0xffff_ffffu64 || instance as u64 > 0xffff_ffffu64
                || generation as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
            write_u8(out, HANDLE_ACTOR_API);
            let _ = write_usize(out, actor);
            let _ = write_usize(out, instance);
            let _ = write_usize(out, generation);
        },
        Handle::Transport { grant, instance, generation, invocation } => {
            if instance as u64 > 0xffff_ffffu64 || generation as u64 > 0xffff_ffffu64
                || invocation as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
            write_u8(out, HANDLE_TRANSPORT);
            match write_grant(out, grant) {
                Ok(()) => {},
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
            }
            let _ = write_usize(out, instance);
            let _ = write_usize(out, generation);
            let _ = write_usize(out, invocation);
        },
        Handle::NativeFetch => { write_u8(out, HANDLE_NATIVE_FETCH); },
        Handle::BrowserGlobal => { write_u8(out, HANDLE_BROWSER_GLOBAL); },
        Handle::Evaluator => { write_u8(out, HANDLE_EVALUATOR); },
    }
    proof { assert(final(out)@ =~= old(out)@ + enc_handle(h)); }
    Ok(())
}

pub fn write_atom(out: &mut Vec<u8>, a: Atom) -> (r: Result<(), i32>)
    ensures r is Ok ==> final(out)@ == old(out)@ + enc_atom(a),
        r is Err ==> final(out)@ == old(out)@,
{
    match a {
        Atom::Data => { write_u8(out, ATOM_DATA); },
        Atom::Callable(h) => {
            let start = out.len();
            write_u8(out, ATOM_CALLABLE);
            match write_handle(out, h) {
                Ok(()) => {},
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
            }
        },
    }
    proof { assert(final(out)@ =~= old(out)@ + enc_atom(a)); }
    Ok(())
}

pub fn write_atoms(out: &mut Vec<u8>, atoms: &[Atom]) -> (r: Result<(), i32>)
    ensures r is Ok ==> final(out)@ == old(out)@ + enc_atoms(atoms@),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match write_usize(out, atoms.len()) { Ok(()) => {}, Err(c) => { return Err(c); } }
    let ghost head = out@;
    let mut i: usize = 0;
    proof { assert(atoms@.take(0) =~= Seq::<Atom>::empty()); }
    while i < atoms.len()
        invariant i <= atoms.len(), start == old(out)@.len(),
            head == old(out)@ + enc_usize(atoms@.len() as usize),
            out@ == head + enc_atom_seq(atoms@.take(i as int)),
        decreases atoms.len() - i,
    {
        match write_atom(out, atoms[i]) {
            Ok(()) => {},
            Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
        }
        proof {
            assert(atoms@.take(i + 1).drop_last() =~= atoms@.take(i as int));
            assert(out@ =~= head + enc_atom_seq(atoms@.take(i + 1)));
        }
        i += 1;
    }
    proof {
        assert(atoms@.take(atoms@.len() as int) =~= atoms@);
        assert(final(out)@ =~= old(out)@ + enc_atoms(atoms@));
    }
    Ok(())
}

fn write_sources(out: &mut Vec<u8>, sources: &[usize]) -> (r: Result<(), i32>)
    ensures r is Ok ==> final(out)@ == old(out)@ + enc_sources(sources@),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match write_usize(out, sources.len()) { Ok(()) => {}, Err(c) => { return Err(c); } }
    let ghost head = out@;
    let mut i: usize = 0;
    proof { assert(sources@.take(0) =~= Seq::<usize>::empty()); }
    while i < sources.len()
        invariant i <= sources.len(), start == old(out)@.len(),
            head == old(out)@ + enc_usize(sources@.len() as usize),
            out@ == head + enc_usize_seq(sources@.take(i as int)),
        decreases sources.len() - i,
    {
        match write_usize(out, sources[i]) {
            Ok(()) => {},
            Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
        }
        proof {
            assert(sources@.take(i + 1).drop_last() =~= sources@.take(i as int));
            assert(out@ =~= head + enc_usize_seq(sources@.take(i + 1)));
        }
        i += 1;
    }
    proof {
        assert(sources@.take(sources@.len() as int) =~= sources@);
        assert(final(out)@ =~= old(out)@ + enc_sources(sources@));
    }
    Ok(())
}

fn write_call(out: &mut Vec<u8>, api: usize, grant: Grant, declared_slot: usize, approved_slot: usize,
    arguments: &[Atom]) -> (r: Result<(), i32>)
    ensures r is Ok ==> final(out)@ == old(out)@
            + enc_call_payload(api, grant, declared_slot, approved_slot, arguments@),
        r is Err ==> final(out)@ == old(out)@,
{
    if api as u64 > 0xffff_ffffu64 || declared_slot as u64 > 0xffff_ffffu64
        || approved_slot as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
    let start = out.len();
    let _ = write_usize(out, api);
    match write_grant(out, grant) {
        Ok(()) => {},
        Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
    }
    let _ = write_usize(out, declared_slot);
    let _ = write_usize(out, approved_slot);
    match write_atoms(out, arguments) {
        Ok(()) => {},
        Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
    }
    proof { assert(final(out)@ =~= old(out)@ + enc_call_payload(api, grant, declared_slot, approved_slot, arguments@)); }
    Ok(())
}

fn write_issue(out: &mut Vec<u8>, handle: usize, invocation: usize, declared_slot: usize,
    approved_slot: usize, request: &crate::dispatch::Request) -> (r: Result<(), i32>)
    ensures r is Ok ==> final(out)@ == old(out)@
            + enc_issue_payload(handle, invocation, declared_slot, approved_slot, request_model(*request)),
        r is Err ==> final(out)@ == old(out)@,
{
    if handle as u64 > 0xffff_ffffu64 || invocation as u64 > 0xffff_ffffu64
        || declared_slot as u64 > 0xffff_ffffu64 || approved_slot as u64 > 0xffff_ffffu64 {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let start = out.len();
    let _ = write_usize(out, handle);
    let _ = write_usize(out, invocation);
    let _ = write_usize(out, declared_slot);
    let _ = write_usize(out, approved_slot);
    match write_request(out, request) {
        Ok(()) => {},
        Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
    }
    proof {
        assert(final(out)@ =~= old(out)@
            + enc_issue_payload(handle, invocation, declared_slot, approved_slot, request_model(*request)));
    }
    Ok(())
}

pub fn write_command(out: &mut Vec<u8>, command: &Command) -> (r: Result<(), i32>)
    ensures r is Ok ==> final(out)@ == old(out)@ + enc_command(*command),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match command {
        Command::Enter => {
            write_u8(out, CMD_ENTER);
            proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); }
            Ok(())
        },
        Command::Call { api, grant, declared_slot, approved_slot, arguments } => {
            write_u8(out, CMD_CALL);
            match write_call(out, *api, *grant, *declared_slot, *approved_slot, arguments.as_slice()) {
                Ok(()) => { proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); } Ok(()) },
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } Err(c) },
            }
        },
        Command::Issue { handle, invocation, declared_slot, approved_slot, request } => {
            write_u8(out, CMD_ISSUE);
            match write_issue(out, *handle, *invocation, *declared_slot, *approved_slot, request) {
                Ok(()) => { proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); } Ok(()) },
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } Err(c) },
            }
        },
        Command::Return { invocation, value } => {
            if *invocation as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
            write_u8(out, CMD_RETURN);
            let _ = write_usize(out, *invocation);
            match write_atoms(out, value.as_slice()) {
                Ok(()) => { proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); } Ok(()) },
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } Err(c) },
            }
        },
        Command::Deliver { invocation, value } => {
            if *invocation as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
            write_u8(out, CMD_DELIVER);
            let _ = write_usize(out, *invocation);
            match write_atoms(out, value.as_slice()) {
                Ok(()) => { proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); } Ok(()) },
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } Err(c) },
            }
        },
        Command::Capture { sources } => {
            write_u8(out, CMD_CAPTURE);
            match write_sources(out, sources.as_slice()) {
                Ok(()) => { proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); } Ok(()) },
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } Err(c) },
            }
        },
        Command::Cancel { invocation } => {
            if *invocation as u64 > 0xffff_ffffu64 { return Err(ERR_LIMIT_EXCEEDED); }
            write_u8(out, CMD_CANCEL);
            let _ = write_usize(out, *invocation);
            proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); }
            Ok(())
        },
        Command::Dispose => {
            write_u8(out, CMD_DISPOSE);
            proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); }
            Ok(())
        },
        Command::ReplaceGeneration => {
            write_u8(out, CMD_REPLACE_GENERATION);
            proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); }
            Ok(())
        },
        Command::Ambient => {
            write_u8(out, CMD_AMBIENT);
            proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); }
            Ok(())
        },
    }
}

pub fn write_frame(out: &mut Vec<u8>, frame: &Frame) -> (r: Result<(), i32>)
    ensures r is Ok ==> final(out)@ == old(out)@ + enc_frame(*frame),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match write_owner(out, frame.caller) { Ok(()) => {}, Err(c) => { return Err(c); } }
    match write_command(out, &frame.command) {
        Ok(()) => {},
        Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
    }
    proof { assert(final(out)@ =~= old(out)@ + enc_frame(*frame)); }
    Ok(())
}

// ---------------------------------------------------------------------------
// Codec-to-Machine::step trace preservation.

/// The conclusions of `machine_trace_mediation` (dispatch) and
/// `machine_trace_transfer` (return/delivery) for the step recorded at `at`.
pub open spec fn wire_trace(machine: &Machine, at: int, o: Observation) -> bool {
    match o {
        Observation::Dispatch { call, instance, generation, alive } =>
            call.created_step < at
            && crate::mediation::historically_live(machine.history().take(at), call)
            && crate::mediation::unissued(machine.history().take(at), call)
            && crate::effect_plan::permitted(&machine.policy(), call.grant)
            && call.live && !call.issued && alive
            && call.instance == instance && call.generation == generation,
        Observation::Returned { invocation } | Observation::Delivered { invocation } =>
            crate::mediation::transfer_mediated(&machine.policy(), &machine.frames()[at], invocation,
                machine.history().take(at)),
        _ => true,
    }
}

/// FM-05 trace preservation: decode one wire frame with the verified decoder,
/// step the verified machine, and encode its observation with the verified
/// encoder. The recorded ghost frame is exactly the frame whose canonical
/// encoding is the input, the output bytes are exactly the observation's
/// canonical encoding, `safe()` is preserved, and the FM-01/FM-03 trace
/// conclusions hold for the new step. `refuse_replace_generation` lets the
/// host refuse (without stepping) a host generation replacement that its u32
/// wire bookkeeping could not represent.
pub fn step_wire(machine: &mut Machine, bytes: &[u8], limit: usize, refuse_replace_generation: bool,
    out: &mut Vec<u8>) -> (r: (Option<Observation>, Result<(), i32>))
    requires old(machine).safe(), old(machine).history().len() < usize::MAX,
    ensures final(machine).safe(),
        final(machine).policy() == old(machine).policy(),
        final(machine).plans() == old(machine).plans(),
        final(machine).query_only() == old(machine).query_only(),
        r.1 is Err ==> final(out)@ == old(out)@,
        r.0 is None ==> r.1 is Err && final(machine).history() == old(machine).history()
            && final(machine).frames() == old(machine).frames(),
        r.0 is Some ==> final(machine).history() == old(machine).history().push(r.0->Some_0)
            && final(machine).frames().len() == old(machine).frames().len() + 1
            && final(machine).frames().drop_last() == old(machine).frames()
            && bytes@ == enc_frame(final(machine).frames().last())
            && crate::mediation::mediated(&final(machine).policy(), &final(machine).plans(),
                &final(machine).frames().last(), r.0->Some_0, old(machine).history())
            && wire_trace(final(machine), old(machine).history().len() as int, r.0->Some_0)
            && (old(machine).query_only() ==> crate::mediation::query_dispatch(r.0->Some_0)),
        r.0 is Some && r.1 is Ok ==> final(out)@ == old(out)@ + enc_observation(r.0->Some_0),
{
    let frame = match decode_frame(bytes) { Ok(f) => f, Err(c) => { return (None, Err(c)); } };
    if refuse_replace_generation && matches!(frame.command, Command::ReplaceGeneration)
        && matches!(frame.caller, Owner::Host) {
        return (None, Err(ERR_LIMIT_EXCEEDED));
    }
    let ghost before = machine.history();
    let ghost before_frames = machine.frames();
    let observation = machine.step(&frame, limit);
    proof {
        let at = before.len() as int;
        assert(machine.frames().drop_last() =~= before_frames);
        assert(machine.history()[at] == observation);
        assert(machine.frames()[at] == frame);
        match observation {
            Observation::Dispatch { call, instance, generation, alive } => {
                crate::mediation::machine_trace_mediation(machine, at, call, instance, generation, alive);
            },
            Observation::Returned { invocation } | Observation::Delivered { invocation } => {
                crate::mediation::machine_trace_transfer(machine, at, invocation);
            },
            _ => {},
        }
    }
    let status = write_observation(out, observation);
    (Some(observation), status)
}

}
