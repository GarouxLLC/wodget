//! FM-06: Unified Neutral Response Evaluator & Mutation Settlement.
//!
//! Same-source verified decision kernel shared between Verus proofs and
//! ordinary Cargo builds. Enforces unique rule matching, rejects `Applied`
//! verdicts paired with `Failed` completions, forces any dispatched mutation
//! uncertainty strictly to `SettledOutcome::Unknown`, and performs
//! overflow-safe header budget deduction.
#![allow(clippy::ptr_arg)]

use vstd::prelude::*;

verus! {

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum Verdict {
    Applied,
    NotApplied,
    Indeterminate,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum CompletionTag {
    Ok,
    Failed,
    End,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct CompletionSpec {
    pub tag: CompletionTag,
    pub has_variant: bool,
    pub variant: Vec<u8>,
    pub code: Vec<u8>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct HeaderMatch {
    pub name: Vec<u8>,
    pub value: Vec<u8>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct NeutralRule {
    pub status: u16,
    pub has_body_hash: bool,
    pub body_hash: Vec<u8>,
    pub headers: Vec<HeaderMatch>,
    pub verdict: Verdict,
    pub completion: CompletionSpec,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct ObservedResponse {
    pub status: u16,
    pub has_body_hash: bool,
    pub body_hash: Vec<u8>,
    pub headers: Vec<HeaderMatch>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct ObservedCompletion {
    pub present: bool,
    pub tag: CompletionTag,
    pub variant_or_code: Vec<u8>,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum EvalResult {
    Matched { rule_index: usize, verdict: Verdict },
    Indeterminate { rule_index: usize },
    ProtocolError { matched_count: usize },
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct EvalBatchAcc {
    pub matched_count: usize,
    pub first_match_global_index: usize,
    pub first_match_verdict: Verdict,
    pub first_match_valid: bool,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum OpKind {
    Query,
    Mutation,
    Stream,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum TransportError {
    None,
    Timeout,
    Network,
    Budget,
    Protocol,
    Codeless,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum SettledOutcome {
    Ok,
    Failed,
    Unknown,
}

pub open spec fn bytes_eq_spec(a: Seq<u8>, b: Seq<u8>) -> bool {
    a == b
}

pub fn bytes_eq(a: &Vec<u8>, b: &Vec<u8>) -> (eq: bool)
    ensures
        eq == bytes_eq_spec(a@, b@),
{
    if a.len() != b.len() {
        return false;
    }
    let mut i: usize = 0;
    while i < a.len()
        invariant
            a.len() == b.len(),
            i <= a.len(),
            forall|j: int| 0 <= j < i ==> #[trigger] a@[j] == b@[j],
        decreases a.len() - i,
    {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    proof {
        assert(a@ =~= b@);
    }
    true
}

pub open spec fn header_match_present_spec(
    req: &HeaderMatch,
    observed: Seq<HeaderMatch>,
) -> bool {
    exists|j: int|
        0 <= j < observed.len()
            && (#[trigger] observed[j]).name@ == req.name@
            && observed[j].value@ == req.value@
}

pub open spec fn headers_match_spec(
    required: Seq<HeaderMatch>,
    observed: Seq<HeaderMatch>,
) -> bool {
    forall|i: int|
        0 <= i < required.len() ==> header_match_present_spec(&#[trigger] required[i], observed)
}

fn header_match_present(req: &HeaderMatch, observed: &Vec<HeaderMatch>) -> (found: bool)
    ensures
        found == header_match_present_spec(req, observed@),
{
    let mut j: usize = 0;
    while j < observed.len()
        invariant
            j <= observed.len(),
            forall|k: int|
                0 <= k < j ==> !((#[trigger] observed@[k]).name@ == req.name@
                    && observed@[k].value@ == req.value@),
        decreases observed.len() - j,
    {
        if bytes_eq(&observed[j].name, &req.name) && bytes_eq(&observed[j].value, &req.value) {
            return true;
        }
        j += 1;
    }
    false
}

fn headers_match(required: &Vec<HeaderMatch>, observed: &Vec<HeaderMatch>) -> (ok: bool)
    ensures
        ok == headers_match_spec(required@, observed@),
{
    let mut i: usize = 0;
    while i < required.len()
        invariant
            i <= required.len(),
            forall|k: int|
                0 <= k < i ==> header_match_present_spec(&#[trigger] required@[k], observed@),
        decreases required.len() - i,
    {
        if !header_match_present(&required[i], observed) {
            return false;
        }
        i += 1;
    }
    true
}

pub open spec fn rule_matches_spec(rule: &NeutralRule, resp: &ObservedResponse) -> bool {
    rule.status == resp.status
        && (!rule.has_body_hash || (resp.has_body_hash && rule.body_hash@ == resp.body_hash@))
        && headers_match_spec(rule.headers@, resp.headers@)
}

fn rule_matches(rule: &NeutralRule, resp: &ObservedResponse) -> (matched: bool)
    ensures
        matched == rule_matches_spec(rule, resp),
{
    if rule.status != resp.status {
        return false;
    }
    if rule.has_body_hash && (!resp.has_body_hash || !bytes_eq(&rule.body_hash, &resp.body_hash)) {
        return false;
    }
    headers_match(&rule.headers, &resp.headers)
}

pub open spec fn count_matching_rules_spec(
    rules: Seq<NeutralRule>,
    resp: &ObservedResponse,
) -> nat
    decreases rules.len(),
{
    if rules.len() == 0 {
        0
    } else {
        count_matching_rules_spec(rules.drop_last(), resp)
            + if rule_matches_spec(&rules.last(), resp) {
                1nat
            } else {
                0nat
            }
    }
}

pub open spec fn first_matching_rule_spec(
    rules: Seq<NeutralRule>,
    resp: &ObservedResponse,
    start: int,
) -> Option<int>
    decreases rules.len() - start,
{
    if start < 0 || start >= rules.len() {
        None
    } else if rule_matches_spec(&rules[start], resp) {
        Some(start)
    } else {
        first_matching_rule_spec(rules, resp, start + 1)
    }
}

pub open spec fn matches_completion_spec(
    spec: &CompletionSpec,
    obs: &ObservedCompletion,
) -> bool {
    obs.present && spec.tag == obs.tag && match spec.tag {
        CompletionTag::End => true,
        CompletionTag::Failed => spec.code@.len() > 0 && spec.code@ == obs.variant_or_code@,
        CompletionTag::Ok => !spec.has_variant
            || (spec.variant@.len() > 0 && spec.variant@ == obs.variant_or_code@),
    }
}

pub fn matches_completion(spec: &CompletionSpec, obs: &ObservedCompletion) -> (ok: bool)
    ensures
        ok == matches_completion_spec(spec, obs),
{
    if !obs.present {
        return false;
    }
    match (spec.tag, obs.tag) {
        (CompletionTag::End, CompletionTag::End) => true,
        (CompletionTag::Failed, CompletionTag::Failed) => {
            !spec.code.is_empty() && bytes_eq(&spec.code, &obs.variant_or_code)
        }
        (CompletionTag::Ok, CompletionTag::Ok) => {
            !spec.has_variant
                || (!spec.variant.is_empty() && bytes_eq(&spec.variant, &obs.variant_or_code))
        }
        _ => false,
    }
}

pub open spec fn evaluate_response_spec(
    rules: Seq<NeutralRule>,
    resp: &ObservedResponse,
    completion: &ObservedCompletion,
) -> EvalResult {
    let matched_count = count_matching_rules_spec(rules, resp);
    if matched_count != 1 {
        EvalResult::ProtocolError { matched_count: matched_count as usize }
    } else {
        match first_matching_rule_spec(rules, resp, 0) {
            None => EvalResult::ProtocolError { matched_count: 0 },
            Some(idx) => {
                let rule = &rules[idx];
                if rule.verdict == Verdict::Applied
                    && (rule.completion.tag == CompletionTag::Failed
                        || (completion.present && completion.tag == CompletionTag::Failed))
                {
                    EvalResult::ProtocolError { matched_count: 1 }
                } else if completion.present
                    && !matches_completion_spec(&rule.completion, completion)
                {
                    EvalResult::ProtocolError { matched_count: 1 }
                } else if rule.verdict == Verdict::Indeterminate {
                    EvalResult::Indeterminate { rule_index: idx as usize }
                } else {
                    EvalResult::Matched {
                        rule_index: idx as usize,
                        verdict: rule.verdict,
                    }
                }
            }
        }
    }
}

proof fn lemma_first_match_if_unique(
    rules: Seq<NeutralRule>,
    resp: &ObservedResponse,
    idx: int,
    start: int,
)
    requires
        0 <= start <= idx < rules.len(),
        rule_matches_spec(&rules[idx], resp),
        forall|j: int| 0 <= j < rules.len() && j != idx ==> !rule_matches_spec(&#[trigger] rules[j], resp),
    ensures
        first_matching_rule_spec(rules, resp, start) == Some(idx),
    decreases rules.len() - start,
{
    if start < idx {
        assert(!rule_matches_spec(&rules[start], resp));
        lemma_first_match_if_unique(rules, resp, idx, start + 1);
    }
}

proof fn lemma_count_unique_match(
    rules: Seq<NeutralRule>,
    resp: &ObservedResponse,
)
    requires
        count_matching_rules_spec(rules, resp) == 1,
    ensures
        exists|idx: int|
            0 <= idx < rules.len()
                && rule_matches_spec(&#[trigger] rules[idx], resp)
                && (forall|j: int|
                    0 <= j < rules.len() && j != idx ==> !rule_matches_spec(&#[trigger] rules[j], resp)),
    decreases rules.len(),
{
    if rules.len() > 0 {
        let prefix = rules.drop_last();
        let last_idx = rules.len() - 1;
        if rule_matches_spec(&rules.last(), resp) {
            assert(count_matching_rules_spec(prefix, resp) == 0);
            lemma_count_zero_means_none(prefix, resp);
            assert forall|j: int| 0 <= j < rules.len() && j != last_idx implies !rule_matches_spec(
                &#[trigger] rules[j],
                resp,
            ) by {
                assert(prefix[j] == rules[j]);
            }
            assert(rule_matches_spec(&rules[last_idx], resp));
        } else {
            assert(count_matching_rules_spec(prefix, resp) == 1);
            lemma_count_unique_match(prefix, resp);
            let idx = choose|idx: int|
                0 <= idx < prefix.len()
                    && rule_matches_spec(&#[trigger] prefix[idx], resp)
                    && (forall|j: int|
                        0 <= j < prefix.len() && j != idx ==> !rule_matches_spec(
                            &#[trigger] prefix[j],
                            resp,
                        ));
            assert(rules[idx] == prefix[idx]);
            assert forall|j: int| 0 <= j < rules.len() && j != idx implies !rule_matches_spec(
                &#[trigger] rules[j],
                resp,
            ) by {
                if j < last_idx {
                    assert(rules[j] == prefix[j]);
                } else {
                    assert(rules[j] == rules.last());
                }
            }
        }
    }
}

proof fn lemma_count_zero_means_none(
    rules: Seq<NeutralRule>,
    resp: &ObservedResponse,
)
    requires
        count_matching_rules_spec(rules, resp) == 0,
    ensures
        forall|j: int| 0 <= j < rules.len() ==> !rule_matches_spec(&#[trigger] rules[j], resp),
    decreases rules.len(),
{
    if rules.len() > 0 {
        let prefix = rules.drop_last();
        assert(!rule_matches_spec(&rules.last(), resp));
        lemma_count_zero_means_none(prefix, resp);
        assert forall|j: int| 0 <= j < rules.len() implies !rule_matches_spec(
            &#[trigger] rules[j],
            resp,
        ) by {
            if j < prefix.len() {
                assert(rules[j] == prefix[j]);
            } else {
                assert(rules[j] == rules.last());
            }
        }
    }
}

pub fn evaluate_response(
    rules: &Vec<NeutralRule>,
    resp: &ObservedResponse,
    completion: &ObservedCompletion,
) -> (res: EvalResult)
    ensures
        res == evaluate_response_spec(rules@, resp, completion),
        match res {
            EvalResult::Matched { rule_index, verdict } => {
                count_matching_rules_spec(rules@, resp) == 1
                    && rule_index < rules@.len()
                    && rule_matches_spec(&rules@[rule_index as int], resp)
                    && (forall|j: int|
                        0 <= j < rules@.len() && j != rule_index as int ==> !rule_matches_spec(
                            &#[trigger] rules@[j],
                            resp,
                        ))
                    && verdict == rules@[rule_index as int].verdict
                    && verdict != Verdict::Indeterminate
                    && (verdict == Verdict::Applied ==> (rules@[rule_index as int].completion.tag
                        != CompletionTag::Failed
                        && !(completion.present && completion.tag == CompletionTag::Failed)))
                    && (completion.present ==> matches_completion_spec(
                        &rules@[rule_index as int].completion,
                        completion,
                    ))
            }
            EvalResult::Indeterminate { rule_index } => {
                count_matching_rules_spec(rules@, resp) == 1
                    && rule_index < rules@.len()
                    && rule_matches_spec(&rules@[rule_index as int], resp)
                    && (forall|j: int|
                        0 <= j < rules@.len() && j != rule_index as int ==> !rule_matches_spec(
                            &#[trigger] rules@[j],
                            resp,
                        ))
                    && rules@[rule_index as int].verdict == Verdict::Indeterminate
                    && (completion.present ==> matches_completion_spec(
                        &rules@[rule_index as int].completion,
                        completion,
                    ))
            }
            EvalResult::ProtocolError { .. } => true,
        },
{
    let mut i: usize = 0;
    let mut matched_count: usize = 0;
    let mut first_match: usize = 0;

    while i < rules.len()
        invariant
            i <= rules.len(),
            matched_count <= i,
            matched_count as nat == count_matching_rules_spec(rules@.take(i as int), resp),
            matched_count == 0 ==> forall|j: int|
                0 <= j < i ==> !rule_matches_spec(&#[trigger] rules@[j], resp),
            matched_count >= 1 ==> (first_match < i
                && rule_matches_spec(&rules@[first_match as int], resp)),
            matched_count == 1 ==> forall|j: int|
                0 <= j < i && j != first_match as int ==> !rule_matches_spec(
                    &#[trigger] rules@[j],
                    resp,
                ),
        decreases rules.len() - i,
    {
        let ghost prev_prefix = rules@.take(i as int);
        let ghost next_prefix = rules@.take((i + 1) as int);
        proof {
            assert(next_prefix.drop_last() =~= prev_prefix);
            assert(next_prefix.last() == rules@[i as int]);
        }
        if rule_matches(&rules[i], resp) {
            if matched_count == 0 {
                first_match = i;
            }
            matched_count += 1;
        }
        i += 1;
    }

    proof {
        assert(rules@.take(rules@.len() as int) =~= rules@);
    }

    if matched_count != 1 {
        return EvalResult::ProtocolError { matched_count };
    }

    proof {
        lemma_first_match_if_unique(rules@, resp, first_match as int, 0);
    }

    let rule = &rules[first_match];
    if matches!(rule.verdict, Verdict::Applied)
        && (matches!(rule.completion.tag, CompletionTag::Failed)
            || (completion.present && matches!(completion.tag, CompletionTag::Failed)))
    {
        return EvalResult::ProtocolError { matched_count: 1 };
    }
    if completion.present && !matches_completion(&rule.completion, completion) {
        return EvalResult::ProtocolError { matched_count: 1 };
    }
    if matches!(rule.verdict, Verdict::Indeterminate) {
        return EvalResult::Indeterminate {
            rule_index: first_match,
        };
    }
    EvalResult::Matched {
        rule_index: first_match,
        verdict: rule.verdict,
    }
}

pub open spec fn settle_outcome_spec(
    op_kind: OpKind,
    dispatched: bool,
    eval: &EvalResult,
    transport_err: TransportError,
    has_failure_code: bool,
) -> SettledOutcome {
    let uncertain_mutation = op_kind == OpKind::Mutation && dispatched;
    if transport_err != TransportError::None {
        if uncertain_mutation {
            SettledOutcome::Unknown
        } else {
            SettledOutcome::Failed
        }
    } else {
        match *eval {
            EvalResult::Indeterminate { .. } | EvalResult::ProtocolError { .. } => {
                if uncertain_mutation {
                    SettledOutcome::Unknown
                } else {
                    SettledOutcome::Failed
                }
            }
            EvalResult::Matched { verdict, .. } => match verdict {
                Verdict::Applied => SettledOutcome::Ok,
                Verdict::NotApplied => {
                    if has_failure_code {
                        SettledOutcome::Failed
                    } else if uncertain_mutation {
                        SettledOutcome::Unknown
                    } else {
                        SettledOutcome::Failed
                    }
                }
                Verdict::Indeterminate => {
                    if uncertain_mutation {
                        SettledOutcome::Unknown
                    } else {
                        SettledOutcome::Failed
                    }
                }
            },
        }
    }
}

pub fn settle_outcome(
    op_kind: OpKind,
    dispatched: bool,
    eval: &EvalResult,
    transport_err: TransportError,
    has_failure_code: bool,
) -> (out: SettledOutcome)
    ensures
        out == settle_outcome_spec(op_kind, dispatched, eval, transport_err, has_failure_code),
{
    let uncertain_mutation = matches!(op_kind, OpKind::Mutation) && dispatched;
    if !matches!(transport_err, TransportError::None) {
        return if uncertain_mutation {
            SettledOutcome::Unknown
        } else {
            SettledOutcome::Failed
        };
    }
    match *eval {
        EvalResult::Indeterminate { .. } | EvalResult::ProtocolError { .. } => {
            if uncertain_mutation {
                SettledOutcome::Unknown
            } else {
                SettledOutcome::Failed
            }
        }
        EvalResult::Matched { verdict, .. } => match verdict {
            Verdict::Applied => SettledOutcome::Ok,
            Verdict::NotApplied => {
                if has_failure_code {
                    SettledOutcome::Failed
                } else if uncertain_mutation {
                    SettledOutcome::Unknown
                } else {
                    SettledOutcome::Failed
                }
            }
            Verdict::Indeterminate => {
                if uncertain_mutation {
                    SettledOutcome::Unknown
                } else {
                    SettledOutcome::Failed
                }
            }
        },
    }
}

pub open spec fn deduct_header_budget_spec(max_bytes: usize, header_bytes: usize) -> Option<usize> {
    if header_bytes > max_bytes {
        None
    } else {
        Some((max_bytes - header_bytes) as usize)
    }
}

pub fn deduct_header_budget(max_bytes: usize, header_bytes: usize) -> (rem: Option<usize>)
    ensures
        rem == deduct_header_budget_spec(max_bytes, header_bytes),
        match rem {
            Some(r) => header_bytes <= max_bytes && r + header_bytes == max_bytes,
            None => header_bytes > max_bytes,
        },
{
    if header_bytes > max_bytes {
        None
    } else {
        Some(max_bytes - header_bytes)
    }
}

/// FM-06 theorem: `evaluate_response` only emits `Matched` or `Indeterminate`
/// when exactly one rule matches the observed response (0 matches and >= 2
/// ambiguous matches always yield `ProtocolError`).
pub proof fn evaluate_response_requires_unique_match(
    rules: Seq<NeutralRule>,
    resp: &ObservedResponse,
    completion: &ObservedCompletion,
)
    requires
        rules.len() <= usize::MAX,
    ensures
        match evaluate_response_spec(rules, resp, completion) {
            EvalResult::Matched { rule_index, .. } | EvalResult::Indeterminate { rule_index } => {
                count_matching_rules_spec(rules, resp) == 1
                    && (rule_index as int) < rules.len()
                    && rule_matches_spec(&rules[rule_index as int], resp)
                    && (forall|j: int|
                        0 <= j < rules.len() && j != rule_index as int ==> !rule_matches_spec(
                            &#[trigger] rules[j],
                            resp,
                        ))
            }
            EvalResult::ProtocolError { .. } => true,
        },
{
    if count_matching_rules_spec(rules, resp) == 1 {
        lemma_count_unique_match(rules, resp);
        let idx = choose|idx: int|
            0 <= idx < rules.len()
                && rule_matches_spec(&#[trigger] rules[idx], resp)
                && (forall|j: int|
                    0 <= j < rules.len() && j != idx ==> !rule_matches_spec(
                        &#[trigger] rules[j],
                        resp,
                    ));
        lemma_first_match_if_unique(rules, resp, idx, 0);
    }
}

/// FM-06 theorem: `Verdict::Applied` NEVER admits `CompletionTag::Failed`
/// either on the matched rule's completion spec or on an observed completion.
pub proof fn applied_never_admits_failed(
    rules: Seq<NeutralRule>,
    resp: &ObservedResponse,
    completion: &ObservedCompletion,
)
    requires
        rules.len() <= usize::MAX,
    ensures
        match evaluate_response_spec(rules, resp, completion) {
            EvalResult::Matched { rule_index, verdict: Verdict::Applied } => {
                (rule_index as int) < rules.len()
                    && rules[rule_index as int].completion.tag != CompletionTag::Failed
                    && !(completion.present && completion.tag == CompletionTag::Failed)
            }
            _ => true,
        },
{
    if count_matching_rules_spec(rules, resp) == 1 {
        lemma_count_unique_match(rules, resp);
        let idx = choose|idx: int|
            0 <= idx < rules.len()
                && rule_matches_spec(&#[trigger] rules[idx], resp)
                && (forall|j: int|
                    0 <= j < rules.len() && j != idx ==> !rule_matches_spec(
                        &#[trigger] rules[j],
                        resp,
                    ));
        lemma_first_match_if_unique(rules, resp, idx, 0);
    }
}

/// FM-06 theorem: for any dispatched mutation, indeterminate evaluation,
/// protocol error, transport error, or codeless refusal settles strictly to
/// `SettledOutcome::Unknown` (never `Ok` or `Failed`).
pub proof fn dispatched_mutation_uncertainty_is_unknown(
    eval: &EvalResult,
    transport_err: TransportError,
    has_failure_code: bool,
)
    requires
        transport_err != TransportError::None
            || matches!(
                *eval,
                EvalResult::Indeterminate { .. }
                    | EvalResult::ProtocolError { .. }
                    | EvalResult::Matched { verdict: Verdict::Indeterminate, .. }
            )
            || (matches!(*eval, EvalResult::Matched { verdict: Verdict::NotApplied, .. })
                && !has_failure_code),
    ensures
        settle_outcome_spec(OpKind::Mutation, true, eval, transport_err, has_failure_code)
            == SettledOutcome::Unknown,
{
}

/// FM-06 theorem: header budget deduction is exact and overflow-free.
pub proof fn deduct_header_budget_exact(max_bytes: usize, header_bytes: usize)
    ensures
        match deduct_header_budget_spec(max_bytes, header_bytes) {
            Some(r) => header_bytes <= max_bytes && r + header_bytes == max_bytes,
            None => header_bytes > max_bytes,
        },
{
}

// ---------------------------------------------------------------------------
// FM-06 batched neutral-response evaluation accumulator & split equivalence.

pub open spec fn saturating_add_usize_spec(a: usize, b: usize) -> usize {
    if a as nat + b as nat > usize::MAX as nat {
        usize::MAX
    } else {
        (a + b) as usize
    }
}

fn saturating_add_usize(a: usize, b: usize) -> (sum: usize)
    ensures
        sum == saturating_add_usize_spec(a, b),
{
    if a > usize::MAX - b {
        usize::MAX
    } else {
        a + b
    }
}

pub open spec fn empty_eval_batch_acc_spec() -> EvalBatchAcc {
    EvalBatchAcc {
        matched_count: 0,
        first_match_global_index: 0,
        first_match_verdict: Verdict::NotApplied,
        first_match_valid: false,
    }
}

pub fn empty_eval_batch_acc() -> (acc: EvalBatchAcc)
    ensures
        acc == empty_eval_batch_acc_spec(),
{
    EvalBatchAcc {
        matched_count: 0,
        first_match_global_index: 0,
        first_match_verdict: Verdict::NotApplied,
        first_match_valid: false,
    }
}

pub open spec fn combine_eval_batch_spec(
    acc: EvalBatchAcc,
    batch_offset: usize,
    batch_eval: EvalResult,
) -> EvalBatchAcc {
    match batch_eval {
        EvalResult::Matched { rule_index, verdict } => {
            if acc.matched_count == 0 {
                if batch_offset as nat + rule_index as nat > usize::MAX as nat {
                    EvalBatchAcc {
                        matched_count: usize::MAX,
                        first_match_global_index: 0,
                        first_match_verdict: Verdict::NotApplied,
                        first_match_valid: false,
                    }
                } else {
                    EvalBatchAcc {
                        matched_count: 1,
                        first_match_global_index: (batch_offset + rule_index) as usize,
                        first_match_verdict: verdict,
                        first_match_valid: true,
                    }
                }
            } else {
                EvalBatchAcc {
                    matched_count: saturating_add_usize_spec(acc.matched_count, 1),
                    first_match_global_index: acc.first_match_global_index,
                    first_match_verdict: acc.first_match_verdict,
                    first_match_valid: false,
                }
            }
        }
        EvalResult::Indeterminate { rule_index } => {
            if acc.matched_count == 0 {
                if batch_offset as nat + rule_index as nat > usize::MAX as nat {
                    EvalBatchAcc {
                        matched_count: usize::MAX,
                        first_match_global_index: 0,
                        first_match_verdict: Verdict::NotApplied,
                        first_match_valid: false,
                    }
                } else {
                    EvalBatchAcc {
                        matched_count: 1,
                        first_match_global_index: (batch_offset + rule_index) as usize,
                        first_match_verdict: Verdict::Indeterminate,
                        first_match_valid: true,
                    }
                }
            } else {
                EvalBatchAcc {
                    matched_count: saturating_add_usize_spec(acc.matched_count, 1),
                    first_match_global_index: acc.first_match_global_index,
                    first_match_verdict: acc.first_match_verdict,
                    first_match_valid: false,
                }
            }
        }
        EvalResult::ProtocolError { matched_count: c } => {
            if c == 0 {
                acc
            } else {
                EvalBatchAcc {
                    matched_count: saturating_add_usize_spec(acc.matched_count, c),
                    first_match_global_index: acc.first_match_global_index,
                    first_match_verdict: acc.first_match_verdict,
                    first_match_valid: false,
                }
            }
        }
    }
}

pub fn combine_eval_batch(
    acc: &EvalBatchAcc,
    batch_offset: usize,
    batch_eval: &EvalResult,
) -> (next: EvalBatchAcc)
    ensures
        next == combine_eval_batch_spec(*acc, batch_offset, *batch_eval),
{
    match *batch_eval {
        EvalResult::Matched { rule_index, verdict } => {
            if acc.matched_count == 0 {
                if batch_offset > usize::MAX - rule_index {
                    EvalBatchAcc {
                        matched_count: usize::MAX,
                        first_match_global_index: 0,
                        first_match_verdict: Verdict::NotApplied,
                        first_match_valid: false,
                    }
                } else {
                    EvalBatchAcc {
                        matched_count: 1,
                        first_match_global_index: batch_offset + rule_index,
                        first_match_verdict: verdict,
                        first_match_valid: true,
                    }
                }
            } else {
                EvalBatchAcc {
                    matched_count: saturating_add_usize(acc.matched_count, 1),
                    first_match_global_index: acc.first_match_global_index,
                    first_match_verdict: acc.first_match_verdict,
                    first_match_valid: false,
                }
            }
        }
        EvalResult::Indeterminate { rule_index } => {
            if acc.matched_count == 0 {
                if batch_offset > usize::MAX - rule_index {
                    EvalBatchAcc {
                        matched_count: usize::MAX,
                        first_match_global_index: 0,
                        first_match_verdict: Verdict::NotApplied,
                        first_match_valid: false,
                    }
                } else {
                    EvalBatchAcc {
                        matched_count: 1,
                        first_match_global_index: batch_offset + rule_index,
                        first_match_verdict: Verdict::Indeterminate,
                        first_match_valid: true,
                    }
                }
            } else {
                EvalBatchAcc {
                    matched_count: saturating_add_usize(acc.matched_count, 1),
                    first_match_global_index: acc.first_match_global_index,
                    first_match_verdict: acc.first_match_verdict,
                    first_match_valid: false,
                }
            }
        }
        EvalResult::ProtocolError { matched_count: c } => {
            if c == 0 {
                *acc
            } else {
                EvalBatchAcc {
                    matched_count: saturating_add_usize(acc.matched_count, c),
                    first_match_global_index: acc.first_match_global_index,
                    first_match_verdict: acc.first_match_verdict,
                    first_match_valid: false,
                }
            }
        }
    }
}

pub open spec fn finalize_eval_batches_spec(acc: EvalBatchAcc) -> EvalResult {
    if acc.matched_count == 1 && acc.first_match_valid {
        match acc.first_match_verdict {
            Verdict::Indeterminate => EvalResult::Indeterminate {
                rule_index: acc.first_match_global_index,
            },
            _ => EvalResult::Matched {
                rule_index: acc.first_match_global_index,
                verdict: acc.first_match_verdict,
            },
        }
    } else {
        EvalResult::ProtocolError {
            matched_count: acc.matched_count,
        }
    }
}

pub fn finalize_eval_batches(acc: &EvalBatchAcc) -> (res: EvalResult)
    ensures
        res == finalize_eval_batches_spec(*acc),
{
    if acc.matched_count == 1 && acc.first_match_valid {
        if matches!(acc.first_match_verdict, Verdict::Indeterminate) {
            EvalResult::Indeterminate {
                rule_index: acc.first_match_global_index,
            }
        } else {
            EvalResult::Matched {
                rule_index: acc.first_match_global_index,
                verdict: acc.first_match_verdict,
            }
        }
    } else {
        EvalResult::ProtocolError {
            matched_count: acc.matched_count,
        }
    }
}

proof fn lemma_count_le_len(rules: Seq<NeutralRule>, resp: &ObservedResponse)
    ensures
        count_matching_rules_spec(rules, resp) <= rules.len(),
    decreases rules.len(),
{
    if rules.len() > 0 {
        lemma_count_le_len(rules.drop_last(), resp);
    }
}

proof fn lemma_count_split(rules: Seq<NeutralRule>, k: int, resp: &ObservedResponse)
    requires
        0 <= k <= rules.len(),
    ensures
        count_matching_rules_spec(rules.take(k), resp)
            + count_matching_rules_spec(rules.skip(k), resp)
            == count_matching_rules_spec(rules, resp),
    decreases rules.len() - k,
{
    if k == rules.len() {
        assert(rules.take(k) =~= rules);
        assert(rules.skip(k) =~= Seq::<NeutralRule>::empty());
    } else {
        let prefix = rules.drop_last();
        lemma_count_split(prefix, k, resp);
        assert(prefix.take(k) =~= rules.take(k));
        assert(rules.skip(k).drop_last() =~= prefix.skip(k));
        assert(rules.skip(k).last() == rules.last());
    }
}

/// FM-06 batching equivalence theorem: splitting `rules` at any boundary `k`
/// (`0 <= k <= rules.len() <= usize::MAX`), evaluating both slices separately,
/// folding through `combine_eval_batch_spec`, and finalizing produces the exact
/// same `EvalResult` as evaluating `rules` in one pass.
pub proof fn evaluate_batch_split_equiv(
    rules: Seq<NeutralRule>,
    k: int,
    resp: &ObservedResponse,
    completion: &ObservedCompletion,
)
    requires
        0 <= k <= rules.len(),
        rules.len() <= usize::MAX,
    ensures
        finalize_eval_batches_spec(
            combine_eval_batch_spec(
                combine_eval_batch_spec(
                    empty_eval_batch_acc_spec(),
                    0,
                    evaluate_response_spec(rules.take(k), resp, completion),
                ),
                k as usize,
                evaluate_response_spec(rules.skip(k), resp, completion),
            ),
        ) == evaluate_response_spec(rules, resp, completion),
{
    let left = rules.take(k);
    let right = rules.skip(k);
    let cl = count_matching_rules_spec(left, resp);
    let cr = count_matching_rules_spec(right, resp);
    let ct = count_matching_rules_spec(rules, resp);

    lemma_count_split(rules, k, resp);
    lemma_count_le_len(left, resp);
    lemma_count_le_len(right, resp);
    lemma_count_le_len(rules, resp);

    assert(cl + cr == ct);
    assert(ct <= rules.len() <= usize::MAX);

    if cl == 0 && cr == 0 {
        assert(ct == 0);
    } else if cl == 1 && cr == 0 {
        assert(ct == 1);
        lemma_count_unique_match(left, resp);
        lemma_count_zero_means_none(right, resp);
        let idx = choose|idx: int|
            0 <= idx < left.len()
                && rule_matches_spec(&#[trigger] left[idx], resp)
                && (forall|j: int|
                    0 <= j < left.len() && j != idx ==> !rule_matches_spec(
                        &#[trigger] left[j],
                        resp,
                    ));
        lemma_first_match_if_unique(left, resp, idx, 0);
        assert(rules[idx] == left[idx]);
        assert forall|j: int| 0 <= j < rules.len() && j != idx implies !rule_matches_spec(
            &#[trigger] rules[j],
            resp,
        ) by {
            if j < k {
                assert(rules[j] == left[j]);
            } else {
                assert(rules[j] == right[j - k]);
            }
        }
        lemma_first_match_if_unique(rules, resp, idx, 0);
    } else if cl == 0 && cr == 1 {
        assert(ct == 1);
        lemma_count_zero_means_none(left, resp);
        lemma_count_unique_match(right, resp);
        let idx_r = choose|idx_r: int|
            0 <= idx_r < right.len()
                && rule_matches_spec(&#[trigger] right[idx_r], resp)
                && (forall|j: int|
                    0 <= j < right.len() && j != idx_r ==> !rule_matches_spec(
                        &#[trigger] right[j],
                        resp,
                    ));
        lemma_first_match_if_unique(right, resp, idx_r, 0);
        let global_idx = k + idx_r;
        assert(0 <= global_idx < rules.len());
        assert(rules[global_idx] == right[idx_r]);
        assert forall|j: int|
            0 <= j < rules.len() && j != global_idx implies !rule_matches_spec(
                &#[trigger] rules[j],
                resp,
            ) by {
            if j < k {
                assert(rules[j] == left[j]);
            } else {
                assert(rules[j] == right[j - k]);
            }
        }
        lemma_first_match_if_unique(rules, resp, global_idx, 0);
    } else {
        assert(ct >= 2);
        if cl == 1 {
            lemma_count_unique_match(left, resp);
            let idx = choose|idx: int|
                0 <= idx < left.len()
                    && rule_matches_spec(&#[trigger] left[idx], resp)
                    && (forall|j: int|
                        0 <= j < left.len() && j != idx ==> !rule_matches_spec(
                            &#[trigger] left[j],
                            resp,
                        ));
            lemma_first_match_if_unique(left, resp, idx, 0);
        }
        if cr == 1 {
            lemma_count_unique_match(right, resp);
            let idx_r = choose|idx_r: int|
                0 <= idx_r < right.len()
                    && rule_matches_spec(&#[trigger] right[idx_r], resp)
                    && (forall|j: int|
                        0 <= j < right.len() && j != idx_r ==> !rule_matches_spec(
                            &#[trigger] right[j],
                            resp,
                        ));
            lemma_first_match_if_unique(right, resp, idx_r, 0);
        }
    }
}

} // verus!
