use std::collections::BTreeMap;
use wodget::{
    boundary::model::*,
    execution::outcome::{self, Disposition},
    providers::neutral::abi::{RetainedReceipt, TransportCompletion, TransportOffer},
};

fn fixture(kind: Kind, dispatch: Dispatch) -> (Grant, Invocation) {
    let scope = Scope {
        mount: 1,
        actor: "actor_a".into(),
        generation: 2,
        session_generation: 3,
    };
    let invocation = Invocation {
        scope: scope.clone(),
        capability: "records.read".into(),
        binding: "approved_binding_digest".into(),
        sequence: 10,
    };
    let ports = if kind == Kind::Stream {
        vec![
            Port::Request,
            Port::Item,
            Port::Error,
            Port::Terminal,
            Port::Cleanup,
        ]
    } else {
        vec![Port::Request, Port::Result, Port::Error, Port::Cleanup]
    };
    (
        Grant {
            scope,
            capability: invocation.capability.clone(),
            binding: invocation.binding.clone(),
            kind,
            dispatch,
            ports,
            item_limit: 100_000,
            allow_late_receipt: true,
        },
        invocation,
    )
}
fn started(kind: Kind, dispatch: Dispatch) -> (Operation, Invocation) {
    let (grant, id) = fixture(kind, dispatch);
    let mut op = Operation::open(grant, id.clone()).unwrap();
    op.install_instance(&id).unwrap();
    op.enter(&id).unwrap();
    (op, id)
}
fn receipt(id: &Invocation, verdict: Verdict) -> HostReceipt {
    HostReceipt {
        invocation: id.clone(),
        verdict,
        consistent: true,
    }
}

#[test]
fn identities_and_required_ports_are_not_substitutable() {
    let (g, id) = fixture(Kind::Stream, Dispatch::ObservedTransport);
    let mut identities = vec![];
    for field in 0..7 {
        let mut other = id.clone();
        match field {
            0 => other.scope.actor = "actor_b".into(),
            1 => other.scope.mount += 1,
            2 => other.scope.generation += 1,
            3 => other.scope.session_generation += 1,
            4 => other.capability = "records.write".into(),
            5 => other.binding = "unapproved".into(),
            _ => other.sequence += 1,
        }
        identities.push(other);
    }
    let (mut op, _) = started(Kind::Stream, Dispatch::ObservedTransport);
    op.issue(&id).unwrap();
    for other in identities {
        if other.sequence == id.sequence {
            assert!(matches!(
                Operation::open(g.clone(), other.clone()),
                Err(ModelError::Identity)
            ));
        }
        assert_eq!(op.stage_item(&other), Err(ModelError::Identity));
        assert_eq!(
            op.observe_receipt(receipt(&other, Verdict::NotApplied)),
            Err(ModelError::Identity)
        );
        assert_eq!(op.cancel(&other), Err(ModelError::Identity));
        assert_eq!(op.retire(&other), Err(ModelError::Identity));
    }
    assert_eq!(op.terminal(), None);
    for i in 0..g.ports.len() {
        let mut denied = g.clone();
        denied.ports.remove(i);
        assert!(matches!(
            Operation::open(denied, id.clone()),
            Err(ModelError::Grant)
        ));
    }
}

#[test]
fn mutation_classification_matches_existing_evidence_table() {
    for mutation in [false, true] {
        for dispatched in [false, true] {
            for refused in [false, true] {
                for cancelled in [false, true] {
                    // A no-issue refusal cannot be observed; the outcome table's impossible
                    // refused-without-dispatch row is intentionally unreachable in this API.
                    if refused && !dispatched {
                        continue;
                    }
                    let kind = if mutation {
                        Kind::Mutation
                    } else {
                        Kind::Query
                    };
                    let (mut op, id) = started(kind, Dispatch::ObservedTransport);
                    if dispatched {
                        op.issue(&id).unwrap();
                    }
                    if refused {
                        op.observe_receipt(receipt(&id, Verdict::NotApplied))
                            .unwrap();
                    }
                    let terminal = if cancelled {
                        op.cancel(&id).unwrap()
                    } else {
                        op.fail(&id, FailureCode::Protocol).unwrap()
                    };
                    let expected = match outcome::classify(mutation, dispatched, refused, cancelled)
                    {
                        Disposition::Failed => Terminal::Failed(
                            if cancelled {
                                FailureCode::Unavailable
                            } else {
                                FailureCode::Protocol
                            },
                            if cancelled { Retry::Safe } else { Retry::Never },
                        ),
                        Disposition::Unknown => Terminal::Unknown,
                        Disposition::Cancelled => Terminal::Cancelled,
                    };
                    assert_eq!(
                        terminal, expected,
                        "{mutation} {dispatched} {refused} {cancelled}"
                    );
                    assert!(op.can_deliver_terminal());
                    assert!(op.complete(&id).is_err());
                    assert!(op.fail(&id, FailureCode::Unavailable).is_err());
                    assert_eq!(op.terminal(), Some(expected));
                }
            }
        }
    }
}

#[test]
fn adapter_failures_cannot_manufacture_non_dispatch_or_refusal() {
    for mode in [Dispatch::ObservedTransport, Dispatch::OpaqueTrusted] {
        for code in FailureCode::ALL {
            let (mut op, id) = started(Kind::Mutation, mode);
            if mode == Dispatch::ObservedTransport {
                op.issue(&id).unwrap();
            }
            assert_eq!(op.fail(&id, *code).unwrap(), Terminal::Unknown);
        }
    }
    assert!(serde_json::from_str::<FailureCode>("\"cancelled\"").is_err());
    for code in FailureCode::ALL {
        let (mut op, id) = started(Kind::Query, Dispatch::Pure);
        assert_eq!(
            op.fail(&id, *code).unwrap(),
            Terminal::Failed(*code, code.retry())
        );
    }
    assert_eq!(FailureCode::AuthRequired.retry(), Retry::Explicit);
    assert_eq!(FailureCode::Protocol.retry(), Retry::Never);
    assert_eq!(FailureCode::Unavailable.retry(), Retry::Safe);
}

#[test]
fn result_consistency_and_effect_verdict_are_independent() {
    for kind in [Kind::Query, Kind::Mutation, Kind::Stream] {
        for verdict in [
            Verdict::Applied,
            Verdict::NotApplied,
            Verdict::Indeterminate,
        ] {
            let (mut op, id) = started(kind, Dispatch::ObservedTransport);
            op.issue(&id).unwrap();
            op.observe_receipt(receipt(&id, verdict)).unwrap();
            assert_eq!(
                op.complete(&id).unwrap(),
                if kind == Kind::Stream {
                    Terminal::Ended
                } else {
                    Terminal::Returned
                }
            );
        }
        let (mut op, id) = started(kind, Dispatch::ObservedTransport);
        op.issue(&id).unwrap();
        let mut invalid = receipt(&id, Verdict::NotApplied);
        invalid.consistent = false;
        assert_eq!(op.observe_receipt(invalid), Err(ModelError::Receipt));
        assert_eq!(
            op.terminal(),
            Some(if kind == Kind::Mutation {
                Terminal::Unknown
            } else {
                Terminal::Failed(FailureCode::Protocol, Retry::Never)
            })
        );
        assert!(op.complete(&id).is_err());
    }
    for cancelled in [false, true] {
        let (mut op, id) = started(Kind::Mutation, Dispatch::ObservedTransport);
        op.issue(&id).unwrap();
        op.observe_receipt(receipt(&id, Verdict::Indeterminate))
            .unwrap();
        let terminal = if cancelled {
            op.cancel(&id)
        } else {
            op.fail(&id, FailureCode::Protocol)
        }
        .unwrap();
        assert_eq!(terminal, Terminal::Unknown);
    }
}

#[test]
fn terminal_delivery_is_identity_checked_consumed_once_and_never_revived() {
    for retire_first in [false, true] {
        let (mut op, id) = started(Kind::Query, Dispatch::Pure);
        assert!(op.deliver_terminal(&id).is_err());
        op.complete(&id).unwrap();
        let mut stale = id.clone();
        stale.scope.generation += 1;
        assert_eq!(op.deliver_terminal(&stale), Err(ModelError::Identity));
        assert!(op.can_deliver_terminal());
        if retire_first {
            op.retire(&id).unwrap();
            assert!(op.deliver_terminal(&id).is_err());
        } else {
            assert_eq!(op.deliver_terminal(&id).unwrap(), Terminal::Returned);
        }
        assert!(!op.can_deliver_terminal());
        assert!(op.deliver_terminal(&id).is_err());
        assert!(op.take_cleanup());
        assert!(op.take_dispose());
        assert!(op.deliver_terminal(&id).is_err());
        op.retire(&id).unwrap();
        assert!(op.deliver_terminal(&id).is_err());
    }
}

#[test]
fn cancellation_between_settlement_and_publication_suppresses_delivery() {
    for kind in [Kind::Query, Kind::Mutation, Kind::Stream] {
        for failed in [false, true] {
            for published in [false, true] {
                let (mut op, id) = started(kind, Dispatch::Pure);
                if kind == Kind::Stream {
                    let n = op.stage_item(&id).unwrap();
                    op.commit_item(&id, n).unwrap();
                }
                let settled = if failed {
                    op.fail(&id, FailureCode::Protocol)
                } else {
                    op.complete(&id)
                }
                .unwrap();
                if published {
                    assert_eq!(op.deliver_terminal(&id).unwrap(), settled);
                }
                let mut stale = id.clone();
                stale.scope.session_generation += 1;
                assert_eq!(op.cancel(&stale), Err(ModelError::Identity));
                if published {
                    assert_eq!(op.cancel(&id), Err(ModelError::Phase));
                } else {
                    assert_eq!(op.cancel(&id).unwrap(), settled);
                }
                assert!(!op.can_deliver_terminal());
                assert!(op.deliver_terminal(&id).is_err());
                assert_eq!(op.terminal(), Some(settled));
                assert_eq!(op.delivered(), u64::from(kind == Kind::Stream));
                assert!(op.take_cleanup());
                assert!(!op.take_cleanup());
                assert!(op.take_dispose());
                assert!(!op.take_dispose());
            }
        }
    }
}

#[test]
fn transport_receipts_only_follow_one_issued_transport_and_do_not_resurrect() {
    let (mut op, id) = started(Kind::Mutation, Dispatch::ObservedTransport);
    assert!(
        op.observe_receipt(receipt(&id, Verdict::NotApplied))
            .is_err()
    );
    op.issue(&id).unwrap();
    assert!(op.issue(&id).is_err());
    assert_eq!(op.complete(&id).unwrap(), Terminal::Unknown);
    op.retire(&id).unwrap();
    op.observe_receipt(receipt(&id, Verdict::NotApplied))
        .unwrap();
    assert_eq!(op.terminal(), Some(Terminal::Unknown));
    assert!(!op.can_deliver_terminal());
    assert!(op.observe_receipt(receipt(&id, Verdict::Applied)).is_err());
    for dispatch in [Dispatch::OpaqueTrusted, Dispatch::Pure] {
        let (mut op, id) = started(Kind::Mutation, dispatch);
        assert!(op.issue(&id).is_err());
        assert!(
            op.observe_receipt(receipt(&id, Verdict::NotApplied))
                .is_err()
        );
        assert_eq!(op.complete(&id).unwrap(), Terminal::Returned);
    }
    let (mut grant, id) = fixture(Kind::Mutation, Dispatch::ObservedTransport);
    grant.allow_late_receipt = false;
    let mut op = Operation::open(grant, id.clone()).unwrap();
    op.install_instance(&id).unwrap();
    op.enter(&id).unwrap();
    op.issue(&id).unwrap();
    op.cancel(&id).unwrap();
    assert!(
        op.observe_receipt(receipt(&id, Verdict::NotApplied))
            .is_err()
    );
}

#[test]
fn receipt_snapshot_identity_shape_and_bytes_are_host_obligations() {
    let (_, id) = fixture(Kind::Mutation, Dispatch::ObservedTransport);
    let offer = TransportOffer {
        status: 409,
        headers: BTreeMap::new(),
        body: b"conflict".to_vec(),
    };
    let receipt = RetainedReceipt {
        invocation: id.clone(),
        completion: TransportCompletion::Response,
        offer: Some(offer),
    };
    receipt.validate(&id, 1000).unwrap();
    assert!(receipt.validate(&id, 2).is_err());
    let mut stale = id.clone();
    stale.scope.session_generation += 1;
    assert!(receipt.validate(&stale, 1000).is_err());
    let bad = RetainedReceipt {
        completion: TransportCompletion::Failed(FailureCode::Unavailable),
        ..receipt.clone()
    };
    assert!(bad.validate(&id, 1000).is_err());
    let bad = RetainedReceipt {
        offer: None,
        ..receipt
    };
    assert!(bad.validate(&id, 1000).is_err());
}

#[test]
fn stream_emit_acknowledgement_is_actor_commit_not_staging() {
    for end in 0..3 {
        let (mut op, id) = started(Kind::Stream, Dispatch::Pure);
        let first = op.stage_item(&id).unwrap();
        assert_eq!(op.delivered(), 0);
        assert_eq!(op.pending(), Some(first));
        assert!(op.commit_item(&id, first + 1).is_err());
        assert_eq!(op.delivered(), 0);
        op.commit_item(&id, first).unwrap();
        assert_eq!(op.delivered(), 1);
        assert_eq!(op.pending(), None);
        assert!(op.commit_item(&id, first).is_err());
        match end {
            0 => {
                assert_eq!(op.complete(&id).unwrap(), Terminal::Ended);
            }
            1 => {
                op.fail(&id, FailureCode::Unavailable).unwrap();
            }
            _ => {
                op.cancel(&id).unwrap();
            }
        }
        assert_eq!(op.delivered(), 1);
        assert!(op.stage_item(&id).is_err());
    }
}

#[test]
fn concurrent_emit_completion_while_pending_and_retirement_are_closed() {
    for transition in 0..5 {
        let (mut op, id) = started(Kind::Stream, Dispatch::Pure);
        let first = op.stage_item(&id).unwrap();
        op.commit_item(&id, first).unwrap();
        let second = op.stage_item(&id).unwrap();
        match transition {
            0 => {
                assert!(op.stage_item(&id).is_err());
            }
            1 => {
                op.complete(&id).unwrap();
            }
            2 => {
                op.fail(&id, FailureCode::Unavailable).unwrap();
            }
            3 => {
                op.cancel(&id).unwrap();
            }
            _ => {
                op.retire(&id).unwrap();
            }
        }
        assert_eq!(op.pending(), None);
        assert_eq!(op.delivered(), 1);
        assert!(op.commit_item(&id, second).is_err());
        if transition <= 2 {
            assert_eq!(
                op.terminal(),
                Some(Terminal::Failed(FailureCode::Protocol, Retry::Never))
            );
        }
        if transition == 4 {
            assert!(!op.can_deliver_terminal());
        }
    }
}

#[test]
fn stream_limits_and_replacement_generation_prevent_old_delivery() {
    let (mut grant, id) = fixture(Kind::Stream, Dispatch::Pure);
    grant.item_limit = 2;
    let mut op = Operation::open(grant.clone(), id.clone()).unwrap();
    op.install_instance(&id).unwrap();
    op.enter(&id).unwrap();
    for _ in 0..2 {
        let n = op.stage_item(&id).unwrap();
        op.commit_item(&id, n).unwrap();
    }
    assert_eq!(op.stage_item(&id), Err(ModelError::Budget));
    assert_eq!(op.delivered(), 2);
    assert_eq!(
        op.terminal(),
        Some(Terminal::Failed(FailureCode::Budget, Retry::Never))
    );
    op.retire(&id).unwrap();
    grant.scope.generation += 1;
    let mut next = id.clone();
    next.scope.generation += 1;
    let mut fresh = Operation::open(grant, next.clone()).unwrap();
    fresh.install_instance(&next).unwrap();
    fresh.enter(&next).unwrap();
    assert_eq!(fresh.stage_item(&id), Err(ModelError::Identity));
    assert_eq!(fresh.stage_item(&next), Ok(1));
    assert!(!op.can_deliver_terminal());
}

#[test]
fn factory_failure_and_dispose_races_have_separate_cleanup_entitlements() {
    let (grant, id) = fixture(Kind::Mutation, Dispatch::OpaqueTrusted);
    let mut op = Operation::open(grant, id.clone()).unwrap();
    assert!(op.enter(&id).is_err());
    assert!(!op.take_cleanup());
    assert!(!op.take_dispose());
    // A failed/invalid factory has not entered opaque mutation code.
    assert_eq!(
        op.fail(&id, FailureCode::Protocol).unwrap(),
        Terminal::Failed(FailureCode::Protocol, Retry::Never)
    );
    assert!(!op.take_dispose());
    assert!(op.take_cleanup());
    assert!(!op.take_cleanup());
    let (mut op, id) = started(Kind::Mutation, Dispatch::OpaqueTrusted);
    assert_eq!(op.cancel(&id).unwrap(), Terminal::Unknown);
    assert!(op.take_dispose());
    assert!(!op.take_dispose());
    // Even a hanging disposer cannot block independent host cleanup entitlement.
    assert!(op.take_cleanup());
    op.retire(&id).unwrap();
    op.retire(&id).unwrap();
    assert!(!op.take_cleanup());
    assert!(!op.take_dispose());
    assert!(!op.can_deliver_terminal());
}

#[test]
fn bounded_transition_sequences_do_not_reopen_terminal_operations() {
    // All four-step sequences across the model's important lifecycle operations.
    for bits in 0..4096 {
        let (mut op, id) = started(Kind::Stream, Dispatch::ObservedTransport);
        let mut terminal = None;
        let mut retired = false;
        let mut cleanup_calls = 0;
        let mut dispose_calls = 0;
        for shift in [0, 3, 6, 9] {
            match (bits >> shift) & 7 {
                0 => {
                    let _ = op.stage_item(&id);
                }
                1 => {
                    let _ = op.commit_item(&id, op.delivered() + 1);
                }
                2 => {
                    let _ = op.complete(&id);
                }
                3 => {
                    let _ = op.cancel(&id);
                }
                4 => {
                    op.retire(&id).unwrap();
                    retired = true;
                }
                5 => {
                    let _ = op.issue(&id);
                }
                6 => {
                    let _ = op.observe_receipt(receipt(&id, Verdict::NotApplied));
                }
                _ => {
                    cleanup_calls += u32::from(op.take_cleanup());
                    dispose_calls += u32::from(op.take_dispose());
                }
            }
            if let Some(t) = terminal {
                assert_eq!(op.terminal(), Some(t));
            }
            terminal = op.terminal();
            assert!(cleanup_calls <= 1 && dispose_calls <= 1);
            if retired {
                assert!(!op.can_deliver_terminal());
            }
        }
    }
}

#[test]
fn machine_checked_coverage_ledger_matches_catalog_and_flow_inventory() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let summary = wodget::boundary::catalog::validate_coverage_ledger_files(
        &root.join("docs/coverage-ledger.json"),
        &root.join("docs/flow-path-inventory.md"),
        Some(root),
    )
    .expect("docs/coverage-ledger.json must match catalog::ALL and docs/flow-path-inventory.md");

    assert_eq!(summary.boundaries, 34);
    assert_eq!(summary.boundaries, wodget::boundary::catalog::ALL.len());
    assert_eq!(summary.flow_paths, 116);
    assert_eq!(
        summary.proved
            + summary.eliminated_by_option_b
            + summary.c1_tested
            + summary.explicit_exclusion,
        150
    );
    assert!(summary.proved > 0);
    assert!(summary.eliminated_by_option_b > 0);
    assert!(summary.c1_tested > 0);
    assert!(summary.explicit_exclusion > 0);
}

#[test]
fn coverage_ledger_validator_rejects_missing_extra_duplicate_and_invalid_refs() {
    use wodget::boundary::catalog::{
        CoverageDisposition, CoverageEntry, CoverageLedger, validate_coverage_ledger,
    };

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let ledger_raw = std::fs::read_to_string(root.join("docs/coverage-ledger.json")).unwrap();
    let inventory_raw = std::fs::read_to_string(root.join("docs/flow-path-inventory.md")).unwrap();
    let base: CoverageLedger = serde_json::from_str(&ledger_raw).unwrap();

    // 1. Missing boundary fails closed.
    let mut missing_b = base.clone();
    missing_b.boundaries.pop();
    let err = validate_coverage_ledger(
        &serde_json::to_string(&missing_b).unwrap(),
        &inventory_raw,
        Some(root),
    )
    .unwrap_err();
    assert!(err.contains("missing boundary ID"), "unexpected: {err}");

    // 2. Extra unknown boundary fails closed.
    let mut extra_b = base.clone();
    extra_b.boundaries.push(CoverageEntry {
        id: "B99".into(),
        disposition: CoverageDisposition::ExplicitExclusion,
        reference: "W-A5".into(),
        rationale: "extra".into(),
    });
    let err = validate_coverage_ledger(
        &serde_json::to_string(&extra_b).unwrap(),
        &inventory_raw,
        Some(root),
    )
    .unwrap_err();
    assert!(err.contains("unknown boundary ID"), "unexpected: {err}");

    // 3. Duplicate boundary fails closed.
    let mut dup_b = base.clone();
    dup_b.boundaries.push(dup_b.boundaries[0].clone());
    let err = validate_coverage_ledger(
        &serde_json::to_string(&dup_b).unwrap(),
        &inventory_raw,
        Some(root),
    )
    .unwrap_err();
    assert!(err.contains("duplicate boundary ID"), "unexpected: {err}");

    // 4. Missing flow-path family fails closed.
    let mut missing_f = base.clone();
    missing_f.flow_paths.pop();
    let err = validate_coverage_ledger(
        &serde_json::to_string(&missing_f).unwrap(),
        &inventory_raw,
        Some(root),
    )
    .unwrap_err();
    assert!(err.contains("missing flow_path ID"), "unexpected: {err}");

    // 5. Invalid proved obligation fails closed.
    let mut bad_obligation = base.clone();
    bad_obligation.boundaries[0].disposition = CoverageDisposition::Proved;
    bad_obligation.boundaries[0].reference = "FG-99".into();
    let err = validate_coverage_ledger(
        &serde_json::to_string(&bad_obligation).unwrap(),
        &inventory_raw,
        Some(root),
    )
    .unwrap_err();
    assert!(
        err.contains("invalid proved obligation"),
        "unexpected: {err}"
    );

    // 6. Invalid Option B mechanism fails closed.
    let mut bad_opt_b = base.clone();
    bad_opt_b.boundaries[0].disposition = CoverageDisposition::EliminatedByOptionB;
    bad_opt_b.boundaries[0].reference = "not_a_real_mechanism".into();
    let err = validate_coverage_ledger(
        &serde_json::to_string(&bad_opt_b).unwrap(),
        &inventory_raw,
        Some(root),
    )
    .unwrap_err();
    assert!(
        err.contains("invalid Option B mechanism"),
        "unexpected: {err}"
    );

    // 7. Missing c1_tested file fails closed.
    let mut bad_test = base.clone();
    bad_test.boundaries[0].disposition = CoverageDisposition::C1Tested;
    bad_test.boundaries[0].reference = "tests/nonexistent_suite_xyz.rs".into();
    let err = validate_coverage_ledger(
        &serde_json::to_string(&bad_test).unwrap(),
        &inventory_raw,
        Some(root),
    )
    .unwrap_err();
    assert!(err.contains("missing test file"), "unexpected: {err}");

    // 8. Invalid explicit_exclusion premise fails closed.
    let mut bad_excl = base.clone();
    bad_excl.boundaries[0].disposition = CoverageDisposition::ExplicitExclusion;
    bad_excl.boundaries[0].reference = "W-A9".into();
    let err = validate_coverage_ledger(
        &serde_json::to_string(&bad_excl).unwrap(),
        &inventory_raw,
        Some(root),
    )
    .unwrap_err();
    assert!(
        err.contains("invalid exclusion premise"),
        "unexpected: {err}"
    );

    // 9. Empty rationale fails closed.
    let mut bad_rat = base.clone();
    bad_rat.boundaries[0].rationale = "   ".into();
    let err = validate_coverage_ledger(
        &serde_json::to_string(&bad_rat).unwrap(),
        &inventory_raw,
        Some(root),
    )
    .unwrap_err();
    assert!(err.contains("single-line rationale"), "unexpected: {err}");

    // 10. Malformed `::` suffixes on c1_tested references fail closed, while valid symbol paths pass.
    for malformed in [
        "tests/p2.rs::",
        "tests/p2.rs::foo::",
        "tests/p2.rs::::foo",
        "tests/p2.rs::foo bar",
        "tests/p2.rs:: foo",
        "tests/p2.rs::123invalid",
    ] {
        let mut bad_suffix = base.clone();
        bad_suffix.boundaries[0].disposition = CoverageDisposition::C1Tested;
        bad_suffix.boundaries[0].reference = malformed.into();
        let err = validate_coverage_ledger(
            &serde_json::to_string(&bad_suffix).unwrap(),
            &inventory_raw,
            Some(root),
        )
        .unwrap_err();
        assert!(
            err.contains("malformed c1_tested symbol suffix"),
            "expected malformed suffix error for `{malformed}`, got: {err}"
        );
    }
    let mut valid_suffix = base.clone();
    valid_suffix.boundaries[0].disposition = CoverageDisposition::C1Tested;
    valid_suffix.boundaries[0].reference = "tests/p2.rs::submod::valid_test_case".into();
    validate_coverage_ledger(
        &serde_json::to_string(&valid_suffix).unwrap(),
        &inventory_raw,
        Some(root),
    )
    .expect("valid c1_tested :: symbol suffix must be accepted");

    // 11. Verified Stage 5 obligations (`FL-01..03`, `FS-01`) are now accepted when marked `proved`.
    for verified_id in ["FL-01", "FS-01"] {
        let mut ok_verified = base.clone();
        ok_verified.boundaries[0].disposition = CoverageDisposition::Proved;
        ok_verified.boundaries[0].reference = verified_id.into();
        validate_coverage_ledger(
            &serde_json::to_string(&ok_verified).unwrap(),
            &inventory_raw,
            Some(root),
        )
        .unwrap_or_else(|e| panic!("verified obligation `{verified_id}` must be accepted: {e}"));
    }

    // 12. Synthetic pending / failed / conditional_unproved statuses in theorems.json fail closed.
    let tmp_root =
        std::env::temp_dir().join(format!("wodget-ledger-statuses-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_root);
    std::fs::create_dir_all(tmp_root.join("verification/mock")).unwrap();
    std::fs::create_dir_all(tmp_root.join("tests")).unwrap();
    for entry in base.boundaries.iter().chain(base.flow_paths.iter()) {
        if entry.disposition == CoverageDisposition::C1Tested {
            for r in entry.reference.split(',') {
                let p = r.trim().split("::").next().unwrap();
                let dst = tmp_root.join(p);
                if let Some(parent) = dst.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(dst, "").unwrap();
            }
        }
    }
    let mock_theorems = serde_json::json!({
        "obligations": {
            "FG-01": { "status": "verified" },
            "FG-02": { "status": "verified_shared_core" },
            "FG-03": { "status": "verified_shared_core" },
            "FG-04": { "status": "verified_shared_core" },
            "FG-05": { "status": "verified_shared_core" },
            "FG-06": { "status": "verified_shared_core" },
            "FG-07": { "status": "verified_shared_core" },
            "FM-01": { "status": "verified_reference_model" },
            "FM-02": { "status": "verified_reference_model" },
            "FM-03": { "status": "verified_reference_model" },
            "FM-04": { "status": "verified_reference_model" },
            "FM-05": { "status": "verified_reference_model" },
            "FM-06": { "status": "verified_reference_model" },
            "FM-07": { "status": "verified_reference_model" },
            "FM-08": { "status": "verified_reference_model" },
            "AI-02": { "status": "verified_reference_model" },
            "AI-03": { "status": "verified_reference_model" },
            "AI-04": { "status": "verified_reference_model" },
            "AI-05": { "status": "verified_reference_model" },
            "AI-06": { "status": "verified_reference_model" },
            "FL-01": { "status": "failed" },
            "FL-02": { "status": "conditional_unproved" },
            "FL-03": { "status": "pending" }
        }
    });
    std::fs::write(
        tmp_root.join("verification/mock/theorems.json"),
        mock_theorems.to_string(),
    )
    .unwrap();
    for (id, expected_status) in [
        ("FL-01", "failed"),
        ("FL-02", "conditional_unproved"),
        ("FL-03", "pending"),
    ] {
        let mut bad_status = base.clone();
        bad_status.boundaries[0].disposition = CoverageDisposition::Proved;
        bad_status.boundaries[0].reference = id.into();
        let err = validate_coverage_ledger(
            &serde_json::to_string(&bad_status).unwrap(),
            &inventory_raw,
            Some(&tmp_root),
        )
        .unwrap_err();
        assert!(
            err.contains(&format!("non-verified status `{expected_status}`")),
            "expected `{expected_status}` rejection for `{id}`, got: {err}"
        );
    }
    let _ = std::fs::remove_dir_all(&tmp_root);
}
