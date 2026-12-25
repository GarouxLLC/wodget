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
// Validity (encodability) predicates. Every valid value is accepted by the
// writers and decoded back to itself (`frame_roundtrip`).

pub open spec fn valid_owner(o: Owner) -> bool {
    match o {
        Owner::Host => true,
        Owner::Actor { actor, instance, generation } =>
            valid_usize(actor) && valid_usize(instance) && valid_usize(generation),
        Owner::Adapter { grant, instance, generation, invocation } => valid_grant(grant)
            && valid_usize(instance) && valid_usize(generation) && valid_usize(invocation),
    }
}

pub open spec fn valid_handle(h: Handle) -> bool {
    match h {
        Handle::ActorApi { actor, instance, generation } =>
            valid_usize(actor) && valid_usize(instance) && valid_usize(generation),
        Handle::Transport { grant, instance, generation, invocation } => valid_grant(grant)
            && valid_usize(instance) && valid_usize(generation) && valid_usize(invocation),
        Handle::NativeFetch | Handle::BrowserGlobal | Handle::Evaluator => true,
    }
}

pub open spec fn valid_atom(a: Atom) -> bool {
    match a { Atom::Data => true, Atom::Callable(h) => valid_handle(h) }
}

pub open spec fn all_atoms_valid(v: Seq<Atom>) -> bool {
    forall|i: int| 0 <= i < v.len() ==> valid_atom(#[trigger] v[i])
}

pub open spec fn valid_atoms(v: Seq<Atom>) -> bool { v.len() <= MAX_VEC_LEN && all_atoms_valid(v) }

pub open spec fn all_usizes_valid(v: Seq<usize>) -> bool {
    forall|i: int| 0 <= i < v.len() ==> valid_usize(#[trigger] v[i])
}

pub open spec fn valid_sources(v: Seq<usize>) -> bool { v.len() <= MAX_VEC_LEN && all_usizes_valid(v) }

pub open spec fn valid_command(c: Command) -> bool {
    match c {
        Command::Enter | Command::Dispose | Command::ReplaceGeneration | Command::Ambient => true,
        Command::Call { api, grant, declared_slot, approved_slot, arguments } => valid_usize(api)
            && valid_grant(grant) && valid_usize(declared_slot) && valid_usize(approved_slot)
            && valid_atoms(arguments@),
        Command::Issue { handle, invocation, declared_slot, approved_slot, request } =>
            valid_usize(handle) && valid_usize(invocation) && valid_usize(declared_slot)
            && valid_usize(approved_slot) && valid_request(request_model(request)),
        Command::Return { invocation, value } | Command::Deliver { invocation, value } =>
            valid_usize(invocation) && valid_atoms(value@),
        Command::Capture { sources } => valid_sources(sources@),
        Command::Cancel { invocation } => valid_usize(invocation),
    }
}

pub open spec fn valid_frame(f: Frame) -> bool { valid_owner(f.caller) && valid_command(f.command) }

// ---------------------------------------------------------------------------
// Spec models and spec parsers. Each executable reader is exactly its parser.

pub enum CommandModel {
    Enter,
    Call { api: usize, grant: Grant, declared_slot: usize, approved_slot: usize, arguments: Seq<Atom> },
    Issue { handle: usize, invocation: usize, declared_slot: usize, approved_slot: usize, request: RequestModel },
    Return { invocation: usize, value: Seq<Atom> },
    Deliver { invocation: usize, value: Seq<Atom> },
    Capture { sources: Seq<usize> },
    Cancel { invocation: usize },
    Dispose,
    ReplaceGeneration,
    Ambient,
}

pub type FrameModel = (Owner, CommandModel);

pub open spec fn command_model(c: Command) -> CommandModel {
    match c {
        Command::Enter => CommandModel::Enter,
        Command::Call { api, grant, declared_slot, approved_slot, arguments } =>
            CommandModel::Call { api, grant, declared_slot, approved_slot, arguments: arguments@ },
        Command::Issue { handle, invocation, declared_slot, approved_slot, request } =>
            CommandModel::Issue { handle, invocation, declared_slot, approved_slot,
                request: request_model(request) },
        Command::Return { invocation, value } => CommandModel::Return { invocation, value: value@ },
        Command::Deliver { invocation, value } => CommandModel::Deliver { invocation, value: value@ },
        Command::Capture { sources } => CommandModel::Capture { sources: sources@ },
        Command::Cancel { invocation } => CommandModel::Cancel { invocation },
        Command::Dispose => CommandModel::Dispose,
        Command::ReplaceGeneration => CommandModel::ReplaceGeneration,
        Command::Ambient => CommandModel::Ambient,
    }
}

pub open spec fn frame_model(f: Frame) -> FrameModel { (f.caller, command_model(f.command)) }

pub open spec fn parse_owner(s: Seq<u8>, p: int) -> Option<(Owner, int)> {
    match parse_u8(s, p) { None => None, Some((tag, q)) =>
        if tag == OWNER_HOST { Some((Owner::Host, q)) }
        else if tag == OWNER_ACTOR {
            match parse_usize(s, q) { None => None, Some((actor, q1)) =>
            match parse_usize(s, q1) { None => None, Some((instance, q2)) =>
            match parse_usize(s, q2) { None => None, Some((generation, e)) =>
                Some((Owner::Actor { actor, instance, generation }, e)) }}}
        } else if tag == OWNER_ADAPTER {
            match parse_grant(s, q) { None => None, Some((grant, q1)) =>
            match parse_usize(s, q1) { None => None, Some((instance, q2)) =>
            match parse_usize(s, q2) { None => None, Some((generation, q3)) =>
            match parse_usize(s, q3) { None => None, Some((invocation, e)) =>
                Some((Owner::Adapter { grant, instance, generation, invocation }, e)) }}}}
        } else { None }
    }
}

pub open spec fn parse_handle(s: Seq<u8>, p: int) -> Option<(Handle, int)> {
    match parse_u8(s, p) { None => None, Some((tag, q)) =>
        if tag == HANDLE_ACTOR_API {
            match parse_usize(s, q) { None => None, Some((actor, q1)) =>
            match parse_usize(s, q1) { None => None, Some((instance, q2)) =>
            match parse_usize(s, q2) { None => None, Some((generation, e)) =>
                Some((Handle::ActorApi { actor, instance, generation }, e)) }}}
        } else if tag == HANDLE_TRANSPORT {
            match parse_grant(s, q) { None => None, Some((grant, q1)) =>
            match parse_usize(s, q1) { None => None, Some((instance, q2)) =>
            match parse_usize(s, q2) { None => None, Some((generation, q3)) =>
            match parse_usize(s, q3) { None => None, Some((invocation, e)) =>
                Some((Handle::Transport { grant, instance, generation, invocation }, e)) }}}}
        } else if tag == HANDLE_NATIVE_FETCH { Some((Handle::NativeFetch, q)) }
        else if tag == HANDLE_BROWSER_GLOBAL { Some((Handle::BrowserGlobal, q)) }
        else if tag == HANDLE_EVALUATOR { Some((Handle::Evaluator, q)) }
        else { None }
    }
}

pub open spec fn parse_atom(s: Seq<u8>, p: int) -> Option<(Atom, int)> {
    match parse_u8(s, p) { None => None, Some((tag, q)) =>
        if tag == ATOM_DATA { Some((Atom::Data, q)) }
        else if tag == ATOM_CALLABLE {
            match parse_handle(s, q) { None => None, Some((h, e)) => Some((Atom::Callable(h), e)) }
        } else { None }
    }
}

pub open spec fn parse_atom_seq(s: Seq<u8>, p: int, n: nat) -> Option<(Seq<Atom>, int)>
    decreases n,
{
    if n == 0 { Some((Seq::empty(), p)) } else {
        match parse_atom_seq(s, p, (n - 1) as nat) {
            Some((v, q)) => match parse_atom(s, q) {
                Some((a, e)) => Some((v.push(a), e)),
                None => None,
            },
            None => None,
        }
    }
}

pub open spec fn parse_atoms(s: Seq<u8>, p: int) -> Option<(Seq<Atom>, int)> {
    match parse_count(s, p, MAX_VEC_LEN) { None => None, Some((n, q)) => parse_atom_seq(s, q, n as nat) }
}

pub open spec fn parse_usize_seq(s: Seq<u8>, p: int, n: nat) -> Option<(Seq<usize>, int)>
    decreases n,
{
    if n == 0 { Some((Seq::empty(), p)) } else {
        match parse_usize_seq(s, p, (n - 1) as nat) {
            Some((v, q)) => match parse_usize(s, q) {
                Some((x, e)) => Some((v.push(x), e)),
                None => None,
            },
            None => None,
        }
    }
}

pub open spec fn parse_sources(s: Seq<u8>, p: int) -> Option<(Seq<usize>, int)> {
    match parse_count(s, p, MAX_VEC_LEN) { None => None, Some((n, q)) => parse_usize_seq(s, q, n as nat) }
}

pub open spec fn parse_call(s: Seq<u8>, q: int) -> Option<(CommandModel, int)> {
    match parse_usize(s, q) { None => None, Some((api, q1)) =>
    match parse_grant(s, q1) { None => None, Some((grant, q2)) =>
    match parse_usize(s, q2) { None => None, Some((declared_slot, q3)) =>
    match parse_usize(s, q3) { None => None, Some((approved_slot, q4)) =>
    match parse_atoms(s, q4) { None => None, Some((arguments, e)) =>
        Some((CommandModel::Call { api, grant, declared_slot, approved_slot, arguments }, e)) }}}}}
}

pub open spec fn parse_issue(s: Seq<u8>, q: int) -> Option<(CommandModel, int)> {
    match parse_usize(s, q) { None => None, Some((handle, q1)) =>
    match parse_usize(s, q1) { None => None, Some((invocation, q2)) =>
    match parse_usize(s, q2) { None => None, Some((declared_slot, q3)) =>
    match parse_usize(s, q3) { None => None, Some((approved_slot, q4)) =>
    match parse_request(s, q4) { None => None, Some((request, e)) =>
        Some((CommandModel::Issue { handle, invocation, declared_slot, approved_slot, request }, e)) }}}}}
}

pub open spec fn parse_transfer(s: Seq<u8>, q: int) -> Option<((usize, Seq<Atom>), int)> {
    match parse_usize(s, q) { None => None, Some((invocation, q1)) =>
    match parse_atoms(s, q1) { None => None, Some((value, e)) => Some(((invocation, value), e)) }}
}

pub open spec fn parse_command(s: Seq<u8>, p: int) -> Option<(CommandModel, int)> {
    match parse_u8(s, p) { None => None, Some((tag, q)) =>
        if tag == CMD_ENTER { Some((CommandModel::Enter, q)) }
        else if tag == CMD_CALL { parse_call(s, q) }
        else if tag == CMD_ISSUE { parse_issue(s, q) }
        else if tag == CMD_RETURN {
            match parse_transfer(s, q) { None => None, Some(((invocation, value), e)) =>
                Some((CommandModel::Return { invocation, value }, e)) }
        } else if tag == CMD_DELIVER {
            match parse_transfer(s, q) { None => None, Some(((invocation, value), e)) =>
                Some((CommandModel::Deliver { invocation, value }, e)) }
        } else if tag == CMD_CAPTURE {
            match parse_sources(s, q) { None => None, Some((sources, e)) =>
                Some((CommandModel::Capture { sources }, e)) }
        } else if tag == CMD_CANCEL {
            match parse_usize(s, q) { None => None, Some((invocation, e)) =>
                Some((CommandModel::Cancel { invocation }, e)) }
        } else if tag == CMD_DISPOSE { Some((CommandModel::Dispose, q)) }
        else if tag == CMD_REPLACE_GENERATION { Some((CommandModel::ReplaceGeneration, q)) }
        else if tag == CMD_AMBIENT { Some((CommandModel::Ambient, q)) }
        else { None }
    }
}

pub open spec fn parse_frame(s: Seq<u8>, p: int) -> Option<(FrameModel, int)> {
    match parse_owner(s, p) { None => None, Some((caller, q)) =>
    match parse_command(s, q) { None => None, Some((command, e)) => Some(((caller, command), e)) }}
}

pub open spec fn parse_frame_exact(s: Seq<u8>) -> Option<FrameModel> {
    match parse_frame(s, 0) {
        Some((f, e)) => if e == s.len() { Some(f) } else { None },
        None => None,
    }
}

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
// Completeness: every valid value's canonical encoding parses back to it.

proof fn lemma_three_usize_complete(s: Seq<u8>, p: int, a: usize, b: usize, c: usize)
    requires valid_usize(a), valid_usize(b), valid_usize(c),
        at(s, p, enc_usize(a) + (enc_usize(b) + enc_usize(c))),
    ensures parse_usize(s, p) == Some((a, p + 4)), parse_usize(s, p + 4) == Some((b, p + 8)),
        parse_usize(s, p + 8) == Some((c, p + 12)),
        (enc_usize(a) + (enc_usize(b) + enc_usize(c))).len() == 12,
{
    lemma_split(s, p, enc_usize(a), enc_usize(b) + enc_usize(c));
    lemma_usize_complete(s, p, a);
    lemma_split(s, p + 4, enc_usize(b), enc_usize(c));
    lemma_usize_complete(s, p + 4, b);
    lemma_usize_complete(s, p + 8, c);
}

proof fn lemma_grant_three_usize_complete(s: Seq<u8>, p: int, g: Grant, a: usize, b: usize, c: usize)
    requires valid_grant(g), valid_usize(a), valid_usize(b), valid_usize(c),
        at(s, p, enc_grant(g) + (enc_usize(a) + (enc_usize(b) + enc_usize(c)))),
    ensures parse_grant(s, p) == Some((g, p + 21)), parse_usize(s, p + 21) == Some((a, p + 25)),
        parse_usize(s, p + 25) == Some((b, p + 29)), parse_usize(s, p + 29) == Some((c, p + 33)),
        (enc_grant(g) + (enc_usize(a) + (enc_usize(b) + enc_usize(c)))).len() == 33,
{
    lemma_split(s, p, enc_grant(g), enc_usize(a) + (enc_usize(b) + enc_usize(c)));
    lemma_grant_complete(s, p, g);
    lemma_three_usize_complete(s, p + 21, a, b, c);
}

pub proof fn lemma_owner_complete(s: Seq<u8>, p: int, o: Owner)
    requires valid_owner(o), at(s, p, enc_owner(o)),
    ensures parse_owner(s, p) == Some((o, p + enc_owner(o).len())),
{
    match o {
        Owner::Host => { lemma_at_byte(s, p, OWNER_HOST); },
        Owner::Actor { actor, instance, generation } => {
            let rest = enc_usize(actor) + (enc_usize(instance) + enc_usize(generation));
            lemma_split(s, p, seq![OWNER_ACTOR], rest);
            lemma_at_byte(s, p, OWNER_ACTOR);
            lemma_three_usize_complete(s, p + 1, actor, instance, generation);
        },
        Owner::Adapter { grant, instance, generation, invocation } => {
            let rest = enc_grant(grant) + (enc_usize(instance) + (enc_usize(generation) + enc_usize(invocation)));
            lemma_split(s, p, seq![OWNER_ADAPTER], rest);
            lemma_at_byte(s, p, OWNER_ADAPTER);
            lemma_grant_three_usize_complete(s, p + 1, grant, instance, generation, invocation);
        },
    }
}

pub proof fn lemma_handle_complete(s: Seq<u8>, p: int, h: Handle)
    requires valid_handle(h), at(s, p, enc_handle(h)),
    ensures parse_handle(s, p) == Some((h, p + enc_handle(h).len())),
{
    match h {
        Handle::ActorApi { actor, instance, generation } => {
            let rest = enc_usize(actor) + (enc_usize(instance) + enc_usize(generation));
            lemma_split(s, p, seq![HANDLE_ACTOR_API], rest);
            lemma_at_byte(s, p, HANDLE_ACTOR_API);
            lemma_three_usize_complete(s, p + 1, actor, instance, generation);
        },
        Handle::Transport { grant, instance, generation, invocation } => {
            let rest = enc_grant(grant) + (enc_usize(instance) + (enc_usize(generation) + enc_usize(invocation)));
            lemma_split(s, p, seq![HANDLE_TRANSPORT], rest);
            lemma_at_byte(s, p, HANDLE_TRANSPORT);
            lemma_grant_three_usize_complete(s, p + 1, grant, instance, generation, invocation);
        },
        Handle::NativeFetch => { lemma_at_byte(s, p, HANDLE_NATIVE_FETCH); },
        Handle::BrowserGlobal => { lemma_at_byte(s, p, HANDLE_BROWSER_GLOBAL); },
        Handle::Evaluator => { lemma_at_byte(s, p, HANDLE_EVALUATOR); },
    }
}

pub proof fn lemma_atom_complete(s: Seq<u8>, p: int, a: Atom)
    requires valid_atom(a), at(s, p, enc_atom(a)),
    ensures parse_atom(s, p) == Some((a, p + enc_atom(a).len())),
{
    match a {
        Atom::Data => { lemma_at_byte(s, p, ATOM_DATA); },
        Atom::Callable(h) => {
            lemma_split(s, p, seq![ATOM_CALLABLE], enc_handle(h));
            lemma_at_byte(s, p, ATOM_CALLABLE);
            lemma_handle_complete(s, p + 1, h);
        },
    }
}

proof fn lemma_atom_seq_none(s: Seq<u8>, p: int, k: nat, n: nat)
    requires k <= n, parse_atom_seq(s, p, k) is None,
    ensures parse_atom_seq(s, p, n) is None,
    decreases n,
{
    if n > k { lemma_atom_seq_none(s, p, k, (n - 1) as nat); }
}

proof fn lemma_atom_seq_complete(s: Seq<u8>, p: int, v: Seq<Atom>)
    requires all_atoms_valid(v), at(s, p, enc_atom_seq(v)),
    ensures parse_atom_seq(s, p, v.len()) == Some((v, p + enc_atom_seq(v).len())),
    decreases v.len(),
{
    if v.len() > 0 {
        let init = v.drop_last();
        lemma_split(s, p, enc_atom_seq(init), enc_atom(v.last()));
        assert(all_atoms_valid(init)) by {
            assert forall|i: int| 0 <= i < init.len() implies valid_atom(#[trigger] init[i]) by {
                assert(init[i] == v[i]);
            }
        }
        lemma_atom_seq_complete(s, p, init);
        assert(valid_atom(v[v.len() - 1]));
        lemma_atom_complete(s, p + enc_atom_seq(init).len(), v.last());
        assert(init.push(v.last()) =~= v);
    } else {
        assert(v =~= Seq::<Atom>::empty());
    }
}

pub proof fn lemma_atoms_complete(s: Seq<u8>, p: int, v: Seq<Atom>)
    requires valid_atoms(v), at(s, p, enc_atoms(v)),
    ensures parse_atoms(s, p) == Some((v, p + enc_atoms(v).len())),
{
    lemma_split(s, p, enc_usize(v.len() as usize), enc_atom_seq(v));
    lemma_usize_complete(s, p, v.len() as usize);
    lemma_atom_seq_complete(s, p + 4, v);
}

proof fn lemma_usize_seq_none(s: Seq<u8>, p: int, k: nat, n: nat)
    requires k <= n, parse_usize_seq(s, p, k) is None,
    ensures parse_usize_seq(s, p, n) is None,
    decreases n,
{
    if n > k { lemma_usize_seq_none(s, p, k, (n - 1) as nat); }
}

proof fn lemma_usize_seq_complete(s: Seq<u8>, p: int, v: Seq<usize>)
    requires all_usizes_valid(v), at(s, p, enc_usize_seq(v)),
    ensures parse_usize_seq(s, p, v.len()) == Some((v, p + enc_usize_seq(v).len())),
    decreases v.len(),
{
    if v.len() > 0 {
        let init = v.drop_last();
        lemma_split(s, p, enc_usize_seq(init), enc_usize(v.last()));
        assert(all_usizes_valid(init)) by {
            assert forall|i: int| 0 <= i < init.len() implies valid_usize(#[trigger] init[i]) by {
                assert(init[i] == v[i]);
            }
        }
        lemma_usize_seq_complete(s, p, init);
        assert(valid_usize(v[v.len() - 1]));
        lemma_usize_complete(s, p + enc_usize_seq(init).len(), v.last());
        assert(init.push(v.last()) =~= v);
    } else {
        assert(v =~= Seq::<usize>::empty());
    }
}

pub proof fn lemma_sources_complete(s: Seq<u8>, p: int, v: Seq<usize>)
    requires valid_sources(v), at(s, p, enc_sources(v)),
    ensures parse_sources(s, p) == Some((v, p + enc_sources(v).len())),
{
    lemma_split(s, p, enc_usize(v.len() as usize), enc_usize_seq(v));
    lemma_usize_complete(s, p, v.len() as usize);
    lemma_usize_seq_complete(s, p + 4, v);
}

proof fn lemma_call_complete(s: Seq<u8>, q: int, api: usize, grant: Grant, declared_slot: usize,
    approved_slot: usize, arguments: Seq<Atom>)
    requires valid_usize(api), valid_grant(grant), valid_usize(declared_slot), valid_usize(approved_slot),
        valid_atoms(arguments),
        at(s, q, enc_call_payload(api, grant, declared_slot, approved_slot, arguments)),
    ensures parse_call(s, q) == Some((CommandModel::Call { api, grant, declared_slot, approved_slot, arguments },
        q + enc_call_payload(api, grant, declared_slot, approved_slot, arguments).len())),
{
    let args = enc_atoms(arguments);
    lemma_split(s, q, enc_usize(api), enc_grant(grant)
        + (enc_usize(declared_slot) + (enc_usize(approved_slot) + args)));
    lemma_usize_complete(s, q, api);
    lemma_split(s, q + 4, enc_grant(grant), enc_usize(declared_slot) + (enc_usize(approved_slot) + args));
    lemma_grant_complete(s, q + 4, grant);
    lemma_split(s, q + 25, enc_usize(declared_slot), enc_usize(approved_slot) + args);
    lemma_usize_complete(s, q + 25, declared_slot);
    lemma_split(s, q + 29, enc_usize(approved_slot), args);
    lemma_usize_complete(s, q + 29, approved_slot);
    lemma_atoms_complete(s, q + 33, arguments);
}

proof fn lemma_issue_complete(s: Seq<u8>, q: int, handle: usize, invocation: usize, declared_slot: usize,
    approved_slot: usize, request: RequestModel)
    requires valid_usize(handle), valid_usize(invocation), valid_usize(declared_slot),
        valid_usize(approved_slot), valid_request(request),
        at(s, q, enc_issue_payload(handle, invocation, declared_slot, approved_slot, request)),
    ensures parse_issue(s, q) == Some((CommandModel::Issue { handle, invocation, declared_slot, approved_slot, request },
        q + enc_issue_payload(handle, invocation, declared_slot, approved_slot, request).len())),
{
    let req = enc_request(request);
    lemma_split(s, q, enc_usize(handle), enc_usize(invocation)
        + (enc_usize(declared_slot) + (enc_usize(approved_slot) + req)));
    lemma_usize_complete(s, q, handle);
    lemma_split(s, q + 4, enc_usize(invocation), enc_usize(declared_slot) + (enc_usize(approved_slot) + req));
    lemma_usize_complete(s, q + 4, invocation);
    lemma_split(s, q + 8, enc_usize(declared_slot), enc_usize(approved_slot) + req);
    lemma_usize_complete(s, q + 8, declared_slot);
    lemma_split(s, q + 12, enc_usize(approved_slot), req);
    lemma_usize_complete(s, q + 12, approved_slot);
    lemma_request_complete(s, q + 16, request);
}

proof fn lemma_transfer_complete(s: Seq<u8>, q: int, invocation: usize, value: Seq<Atom>)
    requires valid_usize(invocation), valid_atoms(value), at(s, q, enc_transfer_payload(invocation, value)),
    ensures parse_transfer(s, q) == Some(((invocation, value), q + enc_transfer_payload(invocation, value).len())),
{
    lemma_split(s, q, enc_usize(invocation), enc_atoms(value));
    lemma_usize_complete(s, q, invocation);
    lemma_atoms_complete(s, q + 4, value);
}

pub proof fn lemma_command_complete(s: Seq<u8>, p: int, c: Command)
    requires valid_command(c), at(s, p, enc_command(c)),
    ensures parse_command(s, p) == Some((command_model(c), p + enc_command(c).len())),
{
    if c is Call || c is Issue {
        lemma_payload_command_complete(s, p, c);
    } else if c is Return || c is Deliver {
        lemma_transfer_command_complete(s, p, c);
    } else {
        lemma_scalar_command_complete(s, p, c);
    }
}

proof fn lemma_payload_command_complete(s: Seq<u8>, p: int, c: Command)
    requires c is Call || c is Issue, valid_command(c), at(s, p, enc_command(c)),
    ensures parse_command(s, p) == Some((command_model(c), p + enc_command(c).len())),
{
    match c {
        Command::Call { api, grant, declared_slot, approved_slot, arguments } => {
            let payload = enc_call_payload(api, grant, declared_slot, approved_slot, arguments@);
            lemma_split(s, p, seq![CMD_CALL], payload);
            lemma_at_byte(s, p, CMD_CALL);
            lemma_call_complete(s, p + 1, api, grant, declared_slot, approved_slot, arguments@);
        },
        Command::Issue { handle, invocation, declared_slot, approved_slot, request } => {
            let payload = enc_issue_payload(handle, invocation, declared_slot, approved_slot, request_model(request));
            lemma_split(s, p, seq![CMD_ISSUE], payload);
            lemma_at_byte(s, p, CMD_ISSUE);
            lemma_issue_complete(s, p + 1, handle, invocation, declared_slot, approved_slot, request_model(request));
        },
        _ => {},
    }
}

proof fn lemma_transfer_command_complete(s: Seq<u8>, p: int, c: Command)
    requires c is Return || c is Deliver, valid_command(c), at(s, p, enc_command(c)),
    ensures parse_command(s, p) == Some((command_model(c), p + enc_command(c).len())),
{
    match c {
        Command::Return { invocation, value } => {
            lemma_split(s, p, seq![CMD_RETURN], enc_transfer_payload(invocation, value@));
            lemma_at_byte(s, p, CMD_RETURN);
            lemma_transfer_complete(s, p + 1, invocation, value@);
        },
        Command::Deliver { invocation, value } => {
            lemma_split(s, p, seq![CMD_DELIVER], enc_transfer_payload(invocation, value@));
            lemma_at_byte(s, p, CMD_DELIVER);
            lemma_transfer_complete(s, p + 1, invocation, value@);
        },
        _ => {},
    }
}

proof fn lemma_scalar_command_complete(s: Seq<u8>, p: int, c: Command)
    requires !(c is Call || c is Issue || c is Return || c is Deliver), valid_command(c),
        at(s, p, enc_command(c)),
    ensures parse_command(s, p) == Some((command_model(c), p + enc_command(c).len())),
{
    match c {
        Command::Enter => { lemma_at_byte(s, p, CMD_ENTER); },
        Command::Capture { sources } => {
            lemma_split(s, p, seq![CMD_CAPTURE], enc_sources(sources@));
            lemma_at_byte(s, p, CMD_CAPTURE);
            lemma_sources_complete(s, p + 1, sources@);
        },
        Command::Cancel { invocation } => {
            lemma_split(s, p, seq![CMD_CANCEL], enc_usize(invocation));
            lemma_at_byte(s, p, CMD_CANCEL);
            lemma_usize_complete(s, p + 1, invocation);
        },
        Command::Dispose => { lemma_at_byte(s, p, CMD_DISPOSE); },
        Command::ReplaceGeneration => { lemma_at_byte(s, p, CMD_REPLACE_GENERATION); },
        Command::Ambient => { lemma_at_byte(s, p, CMD_AMBIENT); },
        _ => {},
    }
}

pub proof fn lemma_frame_complete(s: Seq<u8>, p: int, f: Frame)
    requires valid_frame(f), at(s, p, enc_frame(f)),
    ensures parse_frame(s, p) == Some((frame_model(f), p + enc_frame(f).len())),
{
    lemma_split(s, p, enc_owner(f.caller), enc_command(f.command));
    lemma_owner_complete(s, p, f.caller);
    lemma_command_complete(s, p + enc_owner(f.caller).len(), f.command);
}

/// FM-05 exact round-trip theorem for broker frames: the canonical encoding of
/// every valid frame decodes to exactly that frame (as a model).
pub proof fn frame_roundtrip(f: Frame)
    requires valid_frame(f),
    ensures parse_frame_exact(enc_frame(f)) == Some(frame_model(f)),
{
    let s = enc_frame(f);
    assert(s.subrange(0, s.len() as int) =~= s);
    lemma_frame_complete(s, 0, f);
}

/// FM-05 trailing-byte rejection theorem for broker frames.
pub proof fn frame_trailing_rejected(f: Frame, extra: Seq<u8>)
    requires valid_frame(f), extra.len() > 0,
    ensures parse_frame_exact(enc_frame(f) + extra) is None,
{
    let s = enc_frame(f) + extra;
    assert(s.subrange(0, enc_frame(f).len() as int) =~= enc_frame(f));
    lemma_frame_complete(s, 0, f);
}

// ---------------------------------------------------------------------------
// Owner / Handle / Atom readers.

pub fn read_owner(bytes: &[u8], pos: usize) -> (r: Result<(Owner, usize), i32>)
    ensures r is Ok ==> decoded(bytes@, pos as int, r->Ok_0.1 as int, enc_owner(r->Ok_0.0)),
        match r {
            Ok((v, e)) => parse_owner(bytes@, pos as int) == Some((v, e as int)),
            Err(_) => parse_owner(bytes@, pos as int) is None,
        },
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
        match r {
            Ok((v, e)) => parse_handle(bytes@, pos as int) == Some((v, e as int)),
            Err(_) => parse_handle(bytes@, pos as int) is None,
        },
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
        match r {
            Ok((v, e)) => parse_atom(bytes@, pos as int) == Some((v, e as int)),
            Err(_) => parse_atom(bytes@, pos as int) is None,
        },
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
        match r {
            Ok((v, e)) => parse_atoms(bytes@, pos as int) == Some((v@, e as int)),
            Err(_) => parse_atoms(bytes@, pos as int) is None,
        },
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
            parse_count(bytes@, pos as int, MAX_VEC_LEN) == Some((count, start as int)),
            parse_atom_seq(bytes@, start as int, i as nat) == Some((atoms@, cur as int)),
        decreases count - i,
    {
        let (atom, next) = match read_atom(bytes, cur) {
            Ok(x) => x,
            Err(c) => {
                proof { lemma_atom_seq_none(bytes@, start as int, (i + 1) as nat, count as nat); }
                return Err(c);
            },
        };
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
        match r {
            Ok((v, e)) => parse_sources(bytes@, pos as int) == Some((v@, e as int)),
            Err(_) => parse_sources(bytes@, pos as int) is None,
        },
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
            parse_count(bytes@, pos as int, MAX_VEC_LEN) == Some((count, start as int)),
            parse_usize_seq(bytes@, start as int, i as nat) == Some((sources@, cur as int)),
        decreases count - i,
    {
        let (source, next) = match read_usize(bytes, cur) {
            Ok(x) => x,
            Err(c) => {
                proof { lemma_usize_seq_none(bytes@, start as int, (i + 1) as nat, count as nat); }
                return Err(c);
            },
        };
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
        match r {
            Ok((c, e)) => parse_call(bytes@, q as int) == Some((command_model(c), e as int)),
            Err(_) => parse_call(bytes@, q as int) is None,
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
        match r {
            Ok((c, e)) => parse_issue(bytes@, q as int) == Some((command_model(c), e as int)),
            Err(_) => parse_issue(bytes@, q as int) is None,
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
        match r {
            Ok((invocation, value, e)) => parse_transfer(bytes@, q as int) == Some(((invocation, value@), e as int)),
            Err(_) => parse_transfer(bytes@, q as int) is None,
        },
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
        match r {
            Ok((c, e)) => parse_command(bytes@, pos as int) == Some((command_model(c), e as int)),
            Err(_) => parse_command(bytes@, pos as int) is None,
        },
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
        match r {
            Ok((f, e)) => parse_frame(bytes@, pos as int) == Some((frame_model(f), e as int)),
            Err(_) => parse_frame(bytes@, pos as int) is None,
        },
{
    let (caller, q) = match read_owner(bytes, pos) { Ok(x) => x, Err(c) => { return Err(c); } };
    let (command, e) = match read_command(bytes, q) { Ok(x) => x, Err(c) => { return Err(c); } };
    proof { lemma_join(bytes@, pos as int, enc_owner(caller), enc_command(command)); }
    Ok((Frame { caller, command }, e))
}

/// Exact frame decoder: any trailing byte rejects; every accepted input is the
/// canonical encoding of the returned frame, and (completeness) the canonical
/// encoding of every valid frame is accepted and decodes back to that frame.
pub fn decode_frame(bytes: &[u8]) -> (r: Result<Frame, i32>)
    ensures r is Ok ==> bytes@ == enc_frame(r->Ok_0),
        match r {
            Ok(f) => parse_frame_exact(bytes@) == Some(frame_model(f)),
            Err(_) => parse_frame_exact(bytes@) is None,
        },
        forall|f: Frame| valid_frame(f) && #[trigger] enc_frame(f) == bytes@ ==>
            r is Ok && frame_model(r->Ok_0) == frame_model(f),
{
    let r = match read_frame(bytes, 0) {
        Ok((frame, end)) => match finish(end, bytes.len()) { Ok(()) => Ok(frame), Err(c) => Err(c) },
        Err(c) => Err(c),
    };
    proof {
        assert(bytes@.subrange(0, bytes@.len() as int) =~= bytes@);
        assert forall|f: Frame| valid_frame(f) && #[trigger] enc_frame(f) == bytes@
            implies r is Ok && frame_model(r->Ok_0) == frame_model(f) by {
            lemma_frame_complete(bytes@, 0, f);
        }
    }
    r
}

// ---------------------------------------------------------------------------
// Frame writers (each rolls back on refusal).

pub fn write_owner(out: &mut Vec<u8>, o: Owner) -> (r: Result<(), i32>)
    ensures r is Ok == valid_owner(o),
        r is Ok ==> final(out)@ == old(out)@ + enc_owner(o),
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
    ensures r is Ok == valid_handle(h),
        r is Ok ==> final(out)@ == old(out)@ + enc_handle(h),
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
    ensures r is Ok == valid_atom(a),
        r is Ok ==> final(out)@ == old(out)@ + enc_atom(a),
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
    ensures r is Ok == valid_atoms(atoms@),
        r is Ok ==> final(out)@ == old(out)@ + enc_atoms(atoms@),
        r is Err ==> final(out)@ == old(out)@,
{
    if atoms.len() > MAX_VEC_LEN { return Err(ERR_LIMIT_EXCEEDED); }
    let start = out.len();
    let _ = write_usize(out, atoms.len());
    let ghost head = out@;
    let mut i: usize = 0;
    proof { assert(atoms@.take(0) =~= Seq::<Atom>::empty()); }
    while i < atoms.len()
        invariant i <= atoms.len(), atoms@.len() <= MAX_VEC_LEN, start == old(out)@.len(),
            head == old(out)@ + enc_usize(atoms@.len() as usize),
            out@ == head + enc_atom_seq(atoms@.take(i as int)),
            forall|j: int| 0 <= j < i ==> valid_atom(#[trigger] atoms@[j]),
        decreases atoms.len() - i,
    {
        match write_atom(out, atoms[i]) {
            Ok(()) => {},
            Err(c) => {
                proof { assert(valid_atoms(atoms@) ==> valid_atom(atoms@[i as int])); }
                out.truncate(start);
                proof { assert(final(out)@ =~= old(out)@); }
                return Err(c);
            },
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
    ensures r is Ok == valid_sources(sources@),
        r is Ok ==> final(out)@ == old(out)@ + enc_sources(sources@),
        r is Err ==> final(out)@ == old(out)@,
{
    if sources.len() > MAX_VEC_LEN { return Err(ERR_LIMIT_EXCEEDED); }
    let start = out.len();
    let _ = write_usize(out, sources.len());
    let ghost head = out@;
    let mut i: usize = 0;
    proof { assert(sources@.take(0) =~= Seq::<usize>::empty()); }
    while i < sources.len()
        invariant i <= sources.len(), sources@.len() <= MAX_VEC_LEN, start == old(out)@.len(),
            head == old(out)@ + enc_usize(sources@.len() as usize),
            out@ == head + enc_usize_seq(sources@.take(i as int)),
            forall|j: int| 0 <= j < i ==> valid_usize(#[trigger] sources@[j]),
        decreases sources.len() - i,
    {
        match write_usize(out, sources[i]) {
            Ok(()) => {},
            Err(c) => {
                proof { assert(valid_sources(sources@) ==> valid_usize(sources@[i as int])); }
                out.truncate(start);
                proof { assert(final(out)@ =~= old(out)@); }
                return Err(c);
            },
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
    ensures r is Ok == (valid_usize(api) && valid_grant(grant) && valid_usize(declared_slot)
            && valid_usize(approved_slot) && valid_atoms(arguments@)),
        r is Ok ==> final(out)@ == old(out)@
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
    ensures r is Ok == (valid_usize(handle) && valid_usize(invocation) && valid_usize(declared_slot)
            && valid_usize(approved_slot) && valid_request(request_model(*request))),
        r is Ok ==> final(out)@ == old(out)@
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
    ensures r is Ok == valid_command(*command),
        r is Ok ==> final(out)@ == old(out)@ + enc_command(*command),
        r is Err ==> final(out)@ == old(out)@,
{
    match command {
        Command::Call { .. } | Command::Issue { .. } => write_payload_command(out, command),
        Command::Return { .. } | Command::Deliver { .. } => write_transfer_command(out, command),
        _ => write_scalar_command(out, command),
    }
}

fn write_payload_command(out: &mut Vec<u8>, command: &Command) -> (r: Result<(), i32>)
    requires (*command) is Call || (*command) is Issue,
    ensures r is Ok == valid_command(*command),
        r is Ok ==> final(out)@ == old(out)@ + enc_command(*command),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match command {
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
        _ => Err(ERR_INVALID_TAG),
    }
}

fn write_transfer(out: &mut Vec<u8>, invocation: usize, value: &[Atom]) -> (r: Result<(), i32>)
    ensures r is Ok == (valid_usize(invocation) && valid_atoms(value@)),
        r is Ok ==> final(out)@ == old(out)@ + enc_transfer_payload(invocation, value@),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match write_usize(out, invocation) { Ok(()) => {}, Err(c) => { return Err(c); } }
    match write_atoms(out, value) {
        Ok(()) => {},
        Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } return Err(c); },
    }
    proof { assert(final(out)@ =~= old(out)@ + enc_transfer_payload(invocation, value@)); }
    Ok(())
}

fn write_transfer_command(out: &mut Vec<u8>, command: &Command) -> (r: Result<(), i32>)
    requires (*command) is Return || (*command) is Deliver,
    ensures r is Ok == valid_command(*command),
        r is Ok ==> final(out)@ == old(out)@ + enc_command(*command),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match command {
        Command::Return { invocation, value } => {
            write_u8(out, CMD_RETURN);
            match write_transfer(out, *invocation, value.as_slice()) {
                Ok(()) => { proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); } Ok(()) },
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } Err(c) },
            }
        },
        Command::Deliver { invocation, value } => {
            write_u8(out, CMD_DELIVER);
            match write_transfer(out, *invocation, value.as_slice()) {
                Ok(()) => { proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); } Ok(()) },
                Err(c) => { out.truncate(start); proof { assert(final(out)@ =~= old(out)@); } Err(c) },
            }
        },
        _ => Err(ERR_INVALID_TAG),
    }
}

fn write_scalar_command(out: &mut Vec<u8>, command: &Command) -> (r: Result<(), i32>)
    requires !((*command) is Call || (*command) is Issue || (*command) is Return || (*command) is Deliver),
    ensures r is Ok == valid_command(*command),
        r is Ok ==> final(out)@ == old(out)@ + enc_command(*command),
        r is Err ==> final(out)@ == old(out)@,
{
    let start = out.len();
    match command {
        Command::Enter => {
            write_u8(out, CMD_ENTER);
            proof { assert(final(out)@ =~= old(out)@ + enc_command(*command)); }
            Ok(())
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
        _ => Err(ERR_INVALID_TAG),
    }
}

pub fn write_frame(out: &mut Vec<u8>, frame: &Frame) -> (r: Result<(), i32>)
    ensures r is Ok == valid_frame(*frame),
        r is Ok ==> final(out)@ == old(out)@ + enc_frame(*frame),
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
