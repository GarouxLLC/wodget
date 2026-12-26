use actor_broker_checked::{
    credentials::{
        is_hex64_lower, is_printable_ascii_value, is_rfc7230_lower_header_name,
        prevalidate_credential_policy, validate_credential_injection, CredError,
        DeclaredCredHeader, SuppliedCredHeader,
    },
    neutral_response::{
        combine_eval_batch, deduct_header_budget, empty_eval_batch_acc, evaluate_response,
        finalize_eval_batches, matches_completion, settle_outcome, CompletionSpec, CompletionTag,
        EvalResult, HeaderMatch, NeutralRule, ObservedCompletion, ObservedResponse, OpKind,
        SettledOutcome, TransportError, Verdict,
    },
    ssr_mediation::{
        admit_capability_pin, admit_forward_header, admit_ssr_replay_store_entry,
        admit_ssr_replay_store_entry_sorted, admit_ssr_replay_store_entry_sorted_counted,
        can_transition_disposition, classify_replay_error, classify_ssr_effect,
        is_sorted_read_grants_exec, is_terminal_disposition, pair_lt, EffectDisposition,
        ReplayErrorAction, ReplayErrorClass, SsrEffectDecision, SsrOpKind,
    },
};

fn b(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}

fn valid_digest() -> Vec<u8> {
    b("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
}

// ============================================================================
// FM-06: Neutral Response Evaluator & Mutation Settlement
// ============================================================================

#[test]
fn fm06_unique_match_zero_match_and_ambiguous_match() {
    let rule_ok = NeutralRule {
        status: 200,
        has_body_hash: true,
        body_hash: valid_digest(),
        headers: vec![HeaderMatch {
            name: b("content-type"),
            value: b("application/json"),
        }],
        verdict: Verdict::Applied,
        completion: CompletionSpec {
            tag: CompletionTag::Ok,
            has_variant: true,
            variant: b("Saved"),
            code: Vec::new(),
        },
    };
    let resp = ObservedResponse {
        status: 200,
        has_body_hash: true,
        body_hash: valid_digest(),
        headers: vec![
            HeaderMatch {
                name: b("x-trace"),
                value: b("abc"),
            },
            HeaderMatch {
                name: b("content-type"),
                value: b("application/json"),
            },
        ],
    };
    let comp_ok = ObservedCompletion {
        present: true,
        tag: CompletionTag::Ok,
        variant_or_code: b("Saved"),
    };

    // Unique match succeeds.
    assert_eq!(
        evaluate_response(&vec![rule_ok.clone()], &resp, &comp_ok),
        EvalResult::Matched {
            rule_index: 0,
            verdict: Verdict::Applied
        }
    );

    // 0 matches -> ProtocolError { matched_count: 0 }.
    let wrong_status = ObservedResponse {
        status: 201,
        ..resp.clone()
    };
    assert_eq!(
        evaluate_response(&vec![rule_ok.clone()], &wrong_status, &comp_ok),
        EvalResult::ProtocolError { matched_count: 0 }
    );

    // Missing required body hash when rule requires it -> 0 matches.
    let missing_hash = ObservedResponse {
        has_body_hash: false,
        ..resp.clone()
    };
    assert_eq!(
        evaluate_response(&vec![rule_ok.clone()], &missing_hash, &comp_ok),
        EvalResult::ProtocolError { matched_count: 0 }
    );

    // Ambiguous >= 2 matches -> ProtocolError { matched_count: 2 }.
    assert_eq!(
        evaluate_response(&vec![rule_ok.clone(), rule_ok.clone()], &resp, &comp_ok),
        EvalResult::ProtocolError { matched_count: 2 }
    );

    // Variant mismatch on observed completion -> ProtocolError { matched_count: 1 }.
    let wrong_variant = ObservedCompletion {
        present: true,
        tag: CompletionTag::Ok,
        variant_or_code: b("Other"),
    };
    assert_eq!(
        evaluate_response(&vec![rule_ok], &resp, &wrong_variant),
        EvalResult::ProtocolError { matched_count: 1 }
    );
}

#[test]
fn fm06_applied_never_admits_failed_and_indeterminate_branch() {
    let bad_applied_rule = NeutralRule {
        status: 409,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
        verdict: Verdict::Applied,
        completion: CompletionSpec {
            tag: CompletionTag::Failed,
            has_variant: false,
            variant: Vec::new(),
            code: b("conflict"),
        },
    };
    let resp_409 = ObservedResponse {
        status: 409,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
    };
    let absent_comp = ObservedCompletion {
        present: false,
        tag: CompletionTag::Ok,
        variant_or_code: Vec::new(),
    };
    let failed_comp = ObservedCompletion {
        present: true,
        tag: CompletionTag::Failed,
        variant_or_code: b("conflict"),
    };

    // Applied rule with Failed completion spec is rejected even without observed completion.
    assert_eq!(
        evaluate_response(&vec![bad_applied_rule.clone()], &resp_409, &absent_comp),
        EvalResult::ProtocolError { matched_count: 1 }
    );
    assert_eq!(
        evaluate_response(&vec![bad_applied_rule], &resp_409, &failed_comp),
        EvalResult::ProtocolError { matched_count: 1 }
    );

    // Applied rule with Ok spec still rejects observed Failed completion.
    let applied_ok_rule = NeutralRule {
        status: 200,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
        verdict: Verdict::Applied,
        completion: CompletionSpec {
            tag: CompletionTag::Ok,
            has_variant: false,
            variant: Vec::new(),
            code: Vec::new(),
        },
    };
    let resp_200 = ObservedResponse {
        status: 200,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
    };
    assert_eq!(
        evaluate_response(&vec![applied_ok_rule], &resp_200, &failed_comp),
        EvalResult::ProtocolError { matched_count: 1 }
    );

    // NotApplied with Failed completion and matching code succeeds as Matched(NotApplied).
    let refused_rule = NeutralRule {
        status: 409,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
        verdict: Verdict::NotApplied,
        completion: CompletionSpec {
            tag: CompletionTag::Failed,
            has_variant: false,
            variant: Vec::new(),
            code: b("conflict"),
        },
    };
    assert_eq!(
        evaluate_response(&vec![refused_rule], &resp_409, &failed_comp),
        EvalResult::Matched {
            rule_index: 0,
            verdict: Verdict::NotApplied
        }
    );

    // Indeterminate rule returns EvalResult::Indeterminate.
    let indet_rule = NeutralRule {
        status: 503,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
        verdict: Verdict::Indeterminate,
        completion: CompletionSpec {
            tag: CompletionTag::End,
            has_variant: false,
            variant: Vec::new(),
            code: Vec::new(),
        },
    };
    let resp_503 = ObservedResponse {
        status: 503,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
    };
    let end_comp = ObservedCompletion {
        present: true,
        tag: CompletionTag::End,
        variant_or_code: Vec::new(),
    };
    assert!(matches_completion(&indet_rule.completion, &end_comp));
    assert_eq!(
        evaluate_response(&vec![indet_rule], &resp_503, &end_comp),
        EvalResult::Indeterminate { rule_index: 0 }
    );
}

#[test]
fn fm06_dispatched_mutation_settlement_and_header_budget() {
    let matched_applied = EvalResult::Matched {
        rule_index: 0,
        verdict: Verdict::Applied,
    };
    let matched_not_applied = EvalResult::Matched {
        rule_index: 0,
        verdict: Verdict::NotApplied,
    };
    let indet = EvalResult::Indeterminate { rule_index: 0 };
    let proto_err = EvalResult::ProtocolError { matched_count: 0 };

    // Dispatched mutation with any uncertainty settles strictly to Unknown.
    for err in [
        TransportError::Timeout,
        TransportError::Network,
        TransportError::Budget,
        TransportError::Protocol,
        TransportError::Codeless,
    ] {
        assert_eq!(
            settle_outcome(OpKind::Mutation, true, &matched_applied, err, true),
            SettledOutcome::Unknown
        );
    }
    assert_eq!(
        settle_outcome(OpKind::Mutation, true, &indet, TransportError::None, true),
        SettledOutcome::Unknown
    );
    assert_eq!(
        settle_outcome(
            OpKind::Mutation,
            true,
            &proto_err,
            TransportError::None,
            true
        ),
        SettledOutcome::Unknown
    );
    assert_eq!(
        settle_outcome(
            OpKind::Mutation,
            true,
            &matched_not_applied,
            TransportError::None,
            false
        ),
        SettledOutcome::Unknown
    );

    // Determinate dispatched mutation outcomes.
    assert_eq!(
        settle_outcome(
            OpKind::Mutation,
            true,
            &matched_applied,
            TransportError::None,
            false
        ),
        SettledOutcome::Ok
    );
    assert_eq!(
        settle_outcome(
            OpKind::Mutation,
            true,
            &matched_not_applied,
            TransportError::None,
            true
        ),
        SettledOutcome::Failed
    );

    // Undispatched mutation or query uncertainty settles to Failed.
    assert_eq!(
        settle_outcome(
            OpKind::Mutation,
            false,
            &proto_err,
            TransportError::Timeout,
            false
        ),
        SettledOutcome::Failed
    );
    assert_eq!(
        settle_outcome(OpKind::Query, true, &indet, TransportError::None, false),
        SettledOutcome::Failed
    );

    // Exact overflow-free header budget deduction.
    assert_eq!(deduct_header_budget(1024, 256), Some(768));
    assert_eq!(deduct_header_budget(1024, 1024), Some(0));
    assert_eq!(deduct_header_budget(1024, 1025), None);
    assert_eq!(deduct_header_budget(usize::MAX, usize::MAX), Some(0));
    assert_eq!(deduct_header_budget(0, 1), None);
}

fn eval_batched(
    rules: &[NeutralRule],
    chunk_sizes: &[usize],
    resp: &ObservedResponse,
    completion: &ObservedCompletion,
) -> EvalResult {
    let mut acc = empty_eval_batch_acc();
    let mut offset = 0usize;
    for &sz in chunk_sizes {
        let end = (offset + sz).min(rules.len());
        let chunk = rules[offset..end].to_vec();
        let batch_eval = evaluate_response(&chunk, resp, completion);
        acc = combine_eval_batch(&acc, offset, &batch_eval);
        offset = end;
    }
    assert_eq!(offset, rules.len());
    finalize_eval_batches(&acc)
}

#[test]
fn fm06_batched_evaluation_equivalence_and_overflow_fail_closed() {
    let filler = |status: u16| NeutralRule {
        status,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
        verdict: Verdict::NotApplied,
        completion: CompletionSpec {
            tag: CompletionTag::Failed,
            has_variant: false,
            variant: Vec::new(),
            code: b("other"),
        },
    };
    let applied_200 = NeutralRule {
        status: 200,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
        verdict: Verdict::Applied,
        completion: CompletionSpec {
            tag: CompletionTag::Ok,
            has_variant: true,
            variant: b("Saved"),
            code: Vec::new(),
        },
    };
    let indet_503 = NeutralRule {
        status: 503,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
        verdict: Verdict::Indeterminate,
        completion: CompletionSpec {
            tag: CompletionTag::End,
            has_variant: false,
            variant: Vec::new(),
            code: Vec::new(),
        },
    };
    let applied_failed_409 = NeutralRule {
        status: 409,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
        verdict: Verdict::Applied,
        completion: CompletionSpec {
            tag: CompletionTag::Failed,
            has_variant: false,
            variant: Vec::new(),
            code: b("conflict"),
        },
    };

    let make_resp = |status: u16| ObservedResponse {
        status,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: Vec::new(),
    };
    let comp_ok = ObservedCompletion {
        present: true,
        tag: CompletionTag::Ok,
        variant_or_code: b("Saved"),
    };
    let comp_end = ObservedCompletion {
        present: true,
        tag: CompletionTag::End,
        variant_or_code: Vec::new(),
    };
    let comp_failed = ObservedCompletion {
        present: true,
        tag: CompletionTag::Failed,
        variant_or_code: b("conflict"),
    };

    // Build 100-rule tables for each scenario:
    // (a) 0 matches
    let rules_zero: Vec<NeutralRule> = (0..100).map(|i| filler(300 + (i as u16))).collect();
    // (b) 1 Applied match at index 67
    let mut rules_applied = rules_zero.clone();
    rules_applied[67] = applied_200.clone();
    // (c) 1 Indeterminate match at index 99
    let mut rules_indet = rules_zero.clone();
    rules_indet[99] = indet_503.clone();
    // (d) 1 Applied+Failed match at index 34
    let mut rules_applied_failed = rules_zero.clone();
    rules_applied_failed[34] = applied_failed_409.clone();
    // (e) 2+ ambiguous matches spread across chunks (indices 3, 51, 98)
    let mut rules_ambiguous = rules_zero.clone();
    rules_ambiguous[3] = applied_200.clone();
    rules_ambiguous[51] = applied_200.clone();
    rules_ambiguous[98] = applied_200.clone();

    let splits: Vec<Vec<usize>> = vec![
        vec![50, 50],       // 2-way even split
        vec![1, 99],        // 2-way skewed split
        vec![99, 1],        // 2-way reverse skewed split
        vec![33, 33, 34],   // 3-way split
        vec![10, 60, 30],   // 3-way asymmetric split
        vec![1; 100],       // 100-chunk single-rule split
        vec![0, 50, 0, 50], // empty intermediate chunks
    ];

    let scenarios: Vec<(
        &[NeutralRule],
        ObservedResponse,
        ObservedCompletion,
        EvalResult,
    )> = vec![
        (
            &rules_zero,
            make_resp(200),
            comp_ok.clone(),
            EvalResult::ProtocolError { matched_count: 0 },
        ),
        (
            &rules_applied,
            make_resp(200),
            comp_ok.clone(),
            EvalResult::Matched {
                rule_index: 67,
                verdict: Verdict::Applied,
            },
        ),
        (
            &rules_indet,
            make_resp(503),
            comp_end,
            EvalResult::Indeterminate { rule_index: 99 },
        ),
        (
            &rules_applied_failed,
            make_resp(409),
            comp_failed,
            EvalResult::ProtocolError { matched_count: 1 },
        ),
        (
            &rules_ambiguous,
            make_resp(200),
            comp_ok,
            EvalResult::ProtocolError { matched_count: 3 },
        ),
    ];

    for (rules, resp, comp, expected) in scenarios {
        let rules_vec = rules.to_vec();
        let single_pass = evaluate_response(&rules_vec, &resp, &comp);
        assert_eq!(single_pass, expected);
        for chunk_sizes in &splits {
            let batched = eval_batched(rules, chunk_sizes, &resp, &comp);
            assert_eq!(batched, single_pass);
        }
    }

    // Overflow-safe fail-closed checks:
    // 1. batch_offset + rule_index overflow on Matched
    let acc_idx_overflow = combine_eval_batch(
        &empty_eval_batch_acc(),
        usize::MAX,
        &EvalResult::Matched {
            rule_index: 1,
            verdict: Verdict::Applied,
        },
    );
    assert!(!acc_idx_overflow.first_match_valid);
    assert!(acc_idx_overflow.matched_count >= 2);
    assert_eq!(
        finalize_eval_batches(&acc_idx_overflow),
        EvalResult::ProtocolError {
            matched_count: usize::MAX
        }
    );

    // 2. batch_offset + rule_index overflow on Indeterminate
    let acc_indet_overflow = combine_eval_batch(
        &empty_eval_batch_acc(),
        usize::MAX - 2,
        &EvalResult::Indeterminate { rule_index: 5 },
    );
    assert!(!acc_indet_overflow.first_match_valid);
    assert!(acc_indet_overflow.matched_count >= 2);
    assert_eq!(
        finalize_eval_batches(&acc_indet_overflow),
        EvalResult::ProtocolError {
            matched_count: usize::MAX
        }
    );

    // 3. matched_count + delta overflow saturates to usize::MAX >= 2 and fails closed
    let acc_near_max = combine_eval_batch(
        &empty_eval_batch_acc(),
        0,
        &EvalResult::ProtocolError {
            matched_count: usize::MAX,
        },
    );
    let acc_saturated = combine_eval_batch(
        &acc_near_max,
        0,
        &EvalResult::Matched {
            rule_index: 0,
            verdict: Verdict::Applied,
        },
    );
    assert!(!acc_saturated.first_match_valid);
    assert_eq!(acc_saturated.matched_count, usize::MAX);
    assert_eq!(
        finalize_eval_batches(&acc_saturated),
        EvalResult::ProtocolError {
            matched_count: usize::MAX
        }
    );
}

// ============================================================================
// FM-07: Host Credential Header Policy & Value-Oblivious Non-Leakage
// ============================================================================

#[test]
fn fm07_validators_and_prevalidation() {
    assert!(is_rfc7230_lower_header_name(&b("authorization")));
    assert!(is_rfc7230_lower_header_name(&b("x-api-key_1.2")));
    assert!(!is_rfc7230_lower_header_name(&b("")));
    assert!(!is_rfc7230_lower_header_name(&b("Authorization")));
    assert!(!is_rfc7230_lower_header_name(&b("x-bad header")));
    assert!(!is_rfc7230_lower_header_name(&b("x-bad:colon")));
    assert!(!is_rfc7230_lower_header_name(&vec![b'a'; 129]));

    assert!(is_printable_ascii_value(&b("Bearer tok_12345 ~!@#")));
    assert!(!is_printable_ascii_value(&b("bad\tvalue")));
    assert!(!is_printable_ascii_value(&b("bad\r\nvalue")));
    assert!(!is_printable_ascii_value(&vec![0x7f]));
    assert!(!is_printable_ascii_value(&vec![0x80]));

    assert!(is_hex64_lower(&valid_digest()));
    assert!(!is_hex64_lower(&b("0123456789ABCDEF")));
    let mut upper_digest = valid_digest();
    upper_digest[0] = b'A';
    assert!(!is_hex64_lower(&upper_digest));

    let declared = vec![DeclaredCredHeader {
        name: b("x-api-key"),
        max_bytes: 64,
    }];
    let existing = vec![b("Content-Type"), b("Accept")];

    assert_eq!(
        prevalidate_credential_policy(true, true, &valid_digest(), &declared, &existing),
        Ok(())
    );
    assert_eq!(
        prevalidate_credential_policy(false, true, &valid_digest(), &declared, &existing),
        Err(CredError::OriginMismatch)
    );
    assert_eq!(
        prevalidate_credential_policy(true, false, &valid_digest(), &declared, &existing),
        Err(CredError::NonCanonicalTransport)
    );
    assert_eq!(
        prevalidate_credential_policy(true, true, &b("short"), &declared, &existing),
        Err(CredError::InvalidPlanDigest)
    );
    // Case-insensitive conflict against existing headers.
    assert_eq!(
        prevalidate_credential_policy(
            true,
            true,
            &valid_digest(),
            &declared,
            &vec![b("X-API-KEY")]
        ),
        Err(CredError::HeaderConflict)
    );
    // Duplicate declared header.
    assert_eq!(
        prevalidate_credential_policy(
            true,
            true,
            &valid_digest(),
            &vec![declared[0].clone(), declared[0].clone()],
            &existing
        ),
        Err(CredError::DuplicateHeader)
    );
}

#[test]
fn fm07_injection_validation_and_value_obliviousness() {
    let declared = vec![
        DeclaredCredHeader {
            name: b("authorization"),
            max_bytes: 32,
        },
        DeclaredCredHeader {
            name: b("x-tenant"),
            max_bytes: 16,
        },
    ];
    let existing = vec![b("Accept")];
    let supplied_a = vec![
        SuppliedCredHeader {
            name: b("authorization"),
            value: b("Bearer secret-aaaa"),
        },
        SuppliedCredHeader {
            name: b("x-tenant"),
            value: b("t-01"),
        },
    ];
    let supplied_b = vec![
        SuppliedCredHeader {
            name: b("authorization"),
            value: b("Bearer SECRET-ZZZZ"),
        },
        SuppliedCredHeader {
            name: b("x-tenant"),
            value: b("t-99"),
        },
    ];

    let res_a = validate_credential_injection(&declared, &existing, &supplied_a, 100, 200, false);
    let res_b = validate_credential_injection(&declared, &existing, &supplied_b, 100, 200, false);
    // Exact injected bytes: (13 + 18) + (8 + 4) = 43.
    assert_eq!(res_a, Ok(43));
    assert_eq!(res_a, res_b);

    // Budget exceeded when bounded, admitted when unbounded complete neutral.
    assert_eq!(
        validate_credential_injection(&declared, &existing, &supplied_a, 100, 142, false),
        Err(CredError::RequestBudgetExceeded)
    );
    assert_eq!(
        validate_credential_injection(&declared, &existing, &supplied_a, 100, 142, true),
        Ok(43)
    );

    // Overflow-safe total request bytes.
    assert_eq!(
        validate_credential_injection(
            &declared,
            &existing,
            &supplied_a,
            usize::MAX,
            usize::MAX,
            false
        ),
        Err(CredError::RequestBudgetExceeded)
    );

    // Missing required header.
    assert_eq!(
        validate_credential_injection(
            &declared,
            &existing,
            &vec![supplied_a[0].clone()],
            0,
            1024,
            false
        ),
        Err(CredError::MissingRequired)
    );

    // Undeclared header.
    assert_eq!(
        validate_credential_injection(
            &declared,
            &existing,
            &vec![SuppliedCredHeader {
                name: b("x-extra"),
                value: b("v"),
            }],
            0,
            1024,
            false
        ),
        Err(CredError::UndeclaredHeader)
    );

    // Non-printable ASCII value rejected.
    let bad_val = vec![
        SuppliedCredHeader {
            name: b("authorization"),
            value: b("Bearer bad\nline"),
        },
        supplied_a[1].clone(),
    ];
    assert_eq!(
        validate_credential_injection(&declared, &existing, &bad_val, 0, 1024, false),
        Err(CredError::InvalidHeaderValue)
    );

    // Individual header budget exceeded.
    let over_hdr = vec![
        SuppliedCredHeader {
            name: b("authorization"),
            value: vec![b'x'; 33],
        },
        supplied_a[1].clone(),
    ];
    assert_eq!(
        validate_credential_injection(&declared, &existing, &over_hdr, 0, 1024, false),
        Err(CredError::HeaderBudgetExceeded)
    );
}

// ============================================================================
// FM-08: SSR Query-Only Mediation, Monotonic Disposition, Replay & Pin Check
// ============================================================================

#[test]
fn fm08_ssr_effect_classification_and_monotonic_disposition() {
    assert_eq!(
        classify_ssr_effect(SsrOpKind::Query),
        SsrEffectDecision::AllowQuery
    );
    for op in [
        SsrOpKind::Mutation,
        SsrOpKind::Stream,
        SsrOpKind::Timer,
        SsrOpKind::BrowserHostOp,
    ] {
        assert_eq!(classify_ssr_effect(op), SsrEffectDecision::Defer);
    }

    let all_dispositions = [
        EffectDisposition::Queued,
        EffectDisposition::InFlight,
        EffectDisposition::Completed,
        EffectDisposition::Failed,
        EffectDisposition::Deferred,
        EffectDisposition::TimedOut,
        EffectDisposition::Cancelled,
        EffectDisposition::Denied,
    ];

    assert!(!is_terminal_disposition(EffectDisposition::Queued));
    assert!(!is_terminal_disposition(EffectDisposition::InFlight));
    for term in &all_dispositions[2..] {
        assert!(is_terminal_disposition(*term));
        for target in &all_dispositions {
            assert!(!can_transition_disposition(*term, *target));
        }
    }

    // Valid Queued transitions.
    assert!(can_transition_disposition(
        EffectDisposition::Queued,
        EffectDisposition::InFlight
    ));
    assert!(can_transition_disposition(
        EffectDisposition::Queued,
        EffectDisposition::Denied
    ));
    assert!(!can_transition_disposition(
        EffectDisposition::Queued,
        EffectDisposition::Completed
    ));
    assert!(!can_transition_disposition(
        EffectDisposition::Queued,
        EffectDisposition::Queued
    ));

    // Valid InFlight transitions.
    assert!(can_transition_disposition(
        EffectDisposition::InFlight,
        EffectDisposition::Completed
    ));
    assert!(can_transition_disposition(
        EffectDisposition::InFlight,
        EffectDisposition::Failed
    ));
    assert!(!can_transition_disposition(
        EffectDisposition::InFlight,
        EffectDisposition::Queued
    ));
    assert!(!can_transition_disposition(
        EffectDisposition::InFlight,
        EffectDisposition::InFlight
    ));
}

#[test]
fn fm08_replay_error_store_entry_pin_and_forward_header() {
    assert_eq!(
        classify_replay_error(ReplayErrorClass::TransientTimeout),
        ReplayErrorAction::DeferToClient
    );
    assert_eq!(
        classify_replay_error(ReplayErrorClass::TransportDeferred),
        ReplayErrorAction::DeferToClient
    );
    for cls in [
        ReplayErrorClass::Security,
        ReplayErrorClass::Protocol,
        ReplayErrorClass::Trust,
        ReplayErrorClass::Credential,
        ReplayErrorClass::Budget,
    ] {
        assert_eq!(
            classify_replay_error(cls),
            ReplayErrorAction::DenyFailClosed
        );
    }

    let approved_reads = vec![(1, 10), (2, 20)];
    assert!(admit_ssr_replay_store_entry(true, 1, 10, &approved_reads));
    assert!(!admit_ssr_replay_store_entry(false, 1, 10, &approved_reads));
    assert!(!admit_ssr_replay_store_entry(true, 1, 20, &approved_reads));

    let digest = valid_digest();
    let allowed = vec![b("env.host_log"), b("env.broker_issue")];
    let imports_ok = vec![b("env.broker_issue")];
    let imports_bad = vec![b("env.broker_issue"), b("wasi.fd_write")];

    assert!(admit_capability_pin(
        &digest,
        &digest,
        true,
        &imports_ok,
        &allowed
    ));
    assert!(!admit_capability_pin(
        &digest,
        &digest,
        false,
        &imports_ok,
        &allowed
    ));
    assert!(!admit_capability_pin(
        &digest,
        &b("mismatch"),
        true,
        &imports_ok,
        &allowed
    ));
    assert!(!admit_capability_pin(
        &b("not-hex64"),
        &b("not-hex64"),
        true,
        &imports_ok,
        &allowed
    ));
    assert!(!admit_capability_pin(
        &digest,
        &digest,
        true,
        &imports_bad,
        &allowed
    ));

    assert!(admit_forward_header(true, &b("x-request-id")));
    assert!(admit_forward_header(true, &b("X-Request-Id")));
    assert!(!admit_forward_header(false, &b("x-request-id")));
    assert!(!admit_forward_header(true, &b("")));
    assert!(!admit_forward_header(true, &b("bad header")));
}

#[test]
fn fm08_sorted_read_grant_binary_search_matches_linear_and_is_logarithmic() {
    // 1. Lexicographic pair_lt and strict sortedness checker.
    assert!(pair_lt((0, 1), (0, 2)));
    assert!(pair_lt((0, 99), (1, 0)));
    assert!(!pair_lt((1, 2), (1, 2)));
    assert!(!pair_lt((1, 2), (1, 1)));
    assert!(!pair_lt((2, 0), (1, 99)));

    assert!(is_sorted_read_grants_exec(&vec![]));
    assert!(is_sorted_read_grants_exec(&vec![(3, 7)]));
    assert!(is_sorted_read_grants_exec(&vec![(0, 1), (0, 2), (1, 0)]));
    assert!(!is_sorted_read_grants_exec(&vec![(0, 1), (0, 1)]));
    assert!(!is_sorted_read_grants_exec(&vec![(0, 2), (0, 1)]));
    assert!(!is_sorted_read_grants_exec(&vec![(1, 0), (0, 9)]));

    // 2. Equivalence with linear `admit_ssr_replay_store_entry` and O(log G) step bound
    // across empty, 1, 2, 64, 512, and 4096 grants (hits + boundary misses).
    let ceil_log2_plus_1 = |g: usize| -> usize {
        if g == 0 {
            0
        } else {
            (usize::BITS - g.leading_zeros()) as usize
        }
    };

    for size in [0usize, 1, 2, 64, 512, 4096] {
        // Construct strictly ascending, spaced pairs `(actor, store)` with gaps for misses.
        let mut grants: Vec<(usize, usize)> = Vec::with_capacity(size);
        for idx in 0..size {
            let actor = idx / 16;
            let store = (idx % 16) * 2 + 2; // even store IDs >= 2 leave odd gaps + 0/1 below
            grants.push((actor, store));
        }
        assert!(is_sorted_read_grants_exec(&grants));
        let max_steps = ceil_log2_plus_1(size);

        // Broker-denied fast path: always false with 0 comparisons.
        let (denied, denied_cmp) =
            admit_ssr_replay_store_entry_sorted_counted(false, 0, 2, &grants);
        assert!(!denied);
        assert_eq!(denied_cmp, 0);
        assert!(!admit_ssr_replay_store_entry_sorted(false, 0, 2, &grants));

        // Probe every present entry (for large sizes, test boundaries + strided interior + all for <= 512).
        let stride = if size <= 512 { 1 } else { 7 };
        for idx in (0..size).step_by(stride) {
            let (actor, store) = grants[idx];
            let linear = admit_ssr_replay_store_entry(true, actor, store, &grants);
            let sorted = admit_ssr_replay_store_entry_sorted(true, actor, store, &grants);
            let (counted, cmp) =
                admit_ssr_replay_store_entry_sorted_counted(true, actor, store, &grants);
            assert!(linear);
            assert_eq!(sorted, linear);
            assert_eq!(counted, linear);
            assert!(
                cmp >= 1 && cmp <= max_steps,
                "size={size} idx={idx}: expected 1 <= cmp ({cmp}) <= {max_steps}"
            );
        }
        if size > 0 {
            for idx in [0usize, size / 2, size - 1] {
                let (actor, store) = grants[idx];
                let (counted, cmp) =
                    admit_ssr_replay_store_entry_sorted_counted(true, actor, store, &grants);
                assert!(counted);
                assert!(cmp >= 1 && cmp <= max_steps);
            }
        }

        // Probe misses: below minimum, between elements (odd store IDs), and above maximum.
        let last_actor = size / 16;
        let miss_probes = [
            (0, 0),
            (0, 1),
            (0, 3),
            (last_actor / 2, 1),
            (last_actor / 2, 3),
            (last_actor, 33),
            (last_actor + 1, 0),
            (usize::MAX, usize::MAX),
        ];
        for (actor, store) in miss_probes {
            let linear = admit_ssr_replay_store_entry(true, actor, store, &grants);
            let sorted = admit_ssr_replay_store_entry_sorted(true, actor, store, &grants);
            let (counted, cmp) =
                admit_ssr_replay_store_entry_sorted_counted(true, actor, store, &grants);
            assert!(!linear);
            assert_eq!(sorted, linear);
            assert_eq!(counted, linear);
            assert!(
                cmp <= max_steps,
                "size={size} miss=({actor},{store}): expected cmp ({cmp}) <= {max_steps}"
            );
        }
    }
}
