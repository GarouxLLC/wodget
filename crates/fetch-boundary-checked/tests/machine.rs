use fetch_boundary_checked::{
    authority::{Atom, Handle, Owner},
    dispatch::{self, Field, FieldRule, Invocation, Plan, Request},
    effect_plan::{self, Effect, Grant, Policy, Verdict},
    mediation::{execute, Command, Frame, Machine, Observation, Report},
};

fn grant(kind: u8) -> Grant {
    Grant {
        actor: 10,
        capability: 20,
        binding: 30,
        export: 40,
        plan: 0,
        kind,
    }
}
fn policy(g: Grant) -> Policy {
    Policy {
        declared: vec![g],
        approved: vec![g],
    }
}
fn actor(generation: usize) -> Owner {
    Owner::Actor {
        actor: 10,
        instance: 1,
        generation,
    }
}
fn adapter(g: Grant, generation: usize, invocation: usize) -> Owner {
    Owner::Adapter {
        grant: g,
        instance: 1,
        generation,
        invocation,
    }
}
fn plan() -> Plan {
    Plan {
        origin: 90,
        method: 1,
        credentials: 0,
        request_bytes: 100,
        fields: vec![
            FieldRule {
                name: 1,
                channel: 0,
                max_bytes: 30,
                fixed: None,
            },
            FieldRule {
                name: 2,
                channel: 2,
                max_bytes: 10,
                fixed: Some(b"json".to_vec()),
            },
        ],
    }
}
fn request() -> Request {
    Request {
        origin: 90,
        method: 1,
        credentials: 0,
        fields: vec![
            Field {
                name: 1,
                channel: 0,
                value: b"item".to_vec(),
            },
            Field {
                name: 2,
                channel: 2,
                value: b"json".to_vec(),
            },
        ],
        has_body: true,
        body: b"{}".to_vec(),
    }
}
fn frame(caller: Owner, command: Command) -> Frame {
    Frame { caller, command }
}
fn enter(generation: usize) -> Frame {
    frame(actor(generation), Command::Enter)
}
fn call(g: Grant, generation: usize, api: usize) -> Frame {
    frame(
        actor(generation),
        Command::Call {
            api,
            grant: g,
            declared_slot: 0,
            approved_slot: 0,
            arguments: vec![Atom::Data],
        },
    )
}
fn issue(g: Grant, generation: usize, invocation: usize, handle: usize) -> Frame {
    frame(
        adapter(g, generation, invocation),
        Command::Issue {
            handle,
            invocation,
            declared_slot: 0,
            approved_slot: 0,
            request: request(),
        },
    )
}
fn run(g: Grant, frames: Vec<Frame>) -> Report {
    execute(&policy(g), &vec![plan()], 1, 1, &frames, 1_000_000)
}
fn dispatches(report: &Report) -> usize {
    report
        .observations
        .iter()
        .filter(|o| matches!(o, Observation::Dispatch { .. }))
        .count()
}

#[test]
fn query_mutation_and_stream_have_real_positive_traces() {
    for kind in 0..=2 {
        let g = grant(kind);
        let mut frames = vec![enter(1), call(g, 1, 0), issue(g, 1, 0, 1)];
        if kind == 2 {
            for _ in 0..3 {
                frames.push(frame(
                    adapter(g, 1, 0),
                    Command::Deliver {
                        invocation: 0,
                        value: vec![Atom::Data],
                    },
                ));
            }
        }
        frames.push(frame(
            adapter(g, 1, 0),
            Command::Return {
                invocation: 0,
                value: vec![Atom::Data],
            },
        ));
        let report = run(g, frames);
        assert!(report.complete);
        assert_eq!(dispatches(&report), 1);
        assert!(matches!(
            report.observations.last(),
            Some(Observation::Returned { invocation: 0 })
        ));
    }
}

#[test]
fn actor_cannot_use_an_adapter_slot_and_unknown_invocations_reject() {
    let g = grant(0);
    let mut wrong = issue(g, 1, 0, 1);
    wrong.caller = actor(1);
    let report = run(
        g,
        vec![
            enter(1),
            call(g, 1, 0),
            wrong,
            issue(g, 1, 99, 1),
            issue(g, 1, 0, 0),
        ],
    );
    assert_eq!(dispatches(&report), 0);
    assert!(report.observations[2..]
        .iter()
        .all(|o| *o == Observation::Denied));
}

#[test]
fn real_slots_and_calls_cannot_be_rebound_to_foreign_authority() {
    let g = grant(0);
    let mut foreign_grants = Vec::new();
    for member in 0..6 {
        let mut changed = g;
        match member {
            0 => changed.actor += 1,
            1 => changed.capability += 1,
            2 => changed.binding += 1,
            3 => changed.export += 1,
            4 => changed.plan += 1,
            _ => changed.kind = 1,
        }
        foreign_grants.push(changed);
    }
    let mut callers: Vec<_> = foreign_grants.iter().map(|g| adapter(*g, 1, 0)).collect();
    callers.extend([
        Owner::Adapter {
            grant: g,
            instance: 2,
            generation: 1,
            invocation: 0,
        },
        adapter(g, 2, 0),
        adapter(g, 1, 1),
        actor(1),
        Owner::Host,
    ]);
    let mut frames = vec![enter(1), call(g, 1, 0)];
    for caller in callers {
        let mut forged = issue(g, 1, 0, 1);
        forged.caller = caller;
        frames.push(forged);
    }
    let before = frames.len();
    frames.push(issue(g, 1, 0, 1));
    let report = run(g, frames);
    assert!(report.complete);
    assert!(report.observations[2..before]
        .iter()
        .all(|v| *v == Observation::Denied));
    assert_eq!(
        dispatches(&report),
        1,
        "rejections do not corrupt the valid owner"
    );

    let other = Grant { actor: 11, ..g };
    let both = Policy {
        declared: vec![g, other],
        approved: vec![g, other],
    };
    let report = execute(
        &both,
        &vec![plan()],
        1,
        1,
        &vec![
            enter(1),
            frame(
                actor(1),
                Command::Call {
                    api: 0,
                    grant: other,
                    declared_slot: 1,
                    approved_slot: 1,
                    arguments: vec![Atom::Data],
                },
            ),
            frame(
                Owner::Actor {
                    actor: 10,
                    instance: 2,
                    generation: 1,
                },
                Command::Capture { sources: vec![0] },
            ),
            call(g, 1, 0),
            issue(g, 1, 0, 1),
        ],
        1_000_000,
    );
    assert_eq!(
        report.observations[1],
        Observation::Denied,
        "an independently allowed other actor is still the wrong caller"
    );
    assert_eq!(
        report.observations[2],
        Observation::Denied,
        "a real API slot is not transferable to a different mount"
    );
    assert_eq!(dispatches(&report), 1);
}

#[test]
fn cancellation_disposal_and_generation_change_prevent_retained_dispatch() {
    let g = grant(1);
    for retire in [
        Command::Cancel { invocation: 0 },
        Command::Dispose,
        Command::ReplaceGeneration,
    ] {
        let report = run(
            g,
            vec![
                enter(1),
                call(g, 1, 0),
                frame(Owner::Host, retire),
                issue(g, 1, 0, 1),
            ],
        );
        assert_eq!(dispatches(&report), 0);
        assert_eq!(report.observations.last(), Some(&Observation::Denied));
    }
    let report = run(
        g,
        vec![
            enter(1),
            call(g, 1, 0),
            issue(g, 1, 0, 1),
            frame(Owner::Host, Command::Cancel { invocation: 0 }),
            issue(g, 1, 0, 1),
        ],
    );
    assert_eq!(
        dispatches(&report),
        1,
        "retirement must not erase an issued request"
    );
}

#[test]
fn replacement_requires_a_new_api_and_invocation() {
    let g = grant(0);
    let report = run(
        g,
        vec![
            enter(1),
            call(g, 1, 0),
            frame(Owner::Host, Command::ReplaceGeneration),
            call(g, 2, 0),
            enter(2),
            call(g, 2, 2),
            issue(g, 1, 0, 1),
            issue(g, 2, 1, 3),
        ],
    );
    assert_eq!(report.observations[3], Observation::Denied);
    assert_eq!(report.observations[6], Observation::Denied);
    assert_eq!(dispatches(&report), 1);
}

#[test]
fn closures_and_aliases_preserve_owner_and_retirement() {
    let g = grant(0);
    let report = run(
        g,
        vec![
            enter(1),
            frame(
                actor(1),
                Command::Capture {
                    sources: vec![0, 0],
                },
            ),
            call(g, 1, 1),
            frame(actor(1), Command::Capture { sources: vec![2] }),
            frame(
                adapter(g, 1, 0),
                Command::Capture {
                    sources: vec![2, 2],
                },
            ),
            issue(g, 1, 0, 3),
            frame(Owner::Host, Command::Cancel { invocation: 0 }),
            issue(g, 1, 0, 3),
        ],
    );
    assert_eq!(report.observations[3], Observation::Denied);
    assert_eq!(dispatches(&report), 1);
    assert_eq!(report.values[1].atoms.len(), 2);
    assert_eq!(report.values[3].atoms.len(), 2);
    for value in report.values {
        assert!(value.atoms.iter().all(|a| !matches!(
            a,
            Atom::Callable(Handle::NativeFetch | Handle::BrowserGlobal | Handle::Evaluator)
        )));
    }
}

#[test]
fn request_attempt_reentry_and_async_retry_keep_the_chain() {
    let g = grant(1);
    let report = run(
        g,
        vec![
            enter(1),
            call(g, 1, 0),
            issue(g, 1, 0, 1),
            issue(g, 1, 0, 1),
            call(g, 1, 0),
            issue(g, 1, 1, 2),
        ],
    );
    assert_eq!(
        dispatches(&report),
        2,
        "retry needs a fresh invocation/facet"
    );
    assert_eq!(report.observations[3], Observation::Denied);
}

#[test]
fn callable_arguments_returns_stream_items_and_ambient_access_are_denied() {
    let g = grant(2);
    for handle in [
        Handle::NativeFetch,
        Handle::BrowserGlobal,
        Handle::Evaluator,
        Handle::Transport {
            grant: g,
            instance: 1,
            generation: 1,
            invocation: 0,
        },
    ] {
        let mut forged_call = call(g, 1, 0);
        if let Command::Call { arguments, .. } = &mut forged_call.command {
            *arguments = vec![Atom::Callable(handle)];
        }
        let report = run(
            g,
            vec![
                enter(1),
                forged_call,
                call(g, 1, 0),
                frame(
                    adapter(g, 1, 0),
                    Command::Return {
                        invocation: 0,
                        value: vec![Atom::Callable(handle)],
                    },
                ),
                frame(
                    adapter(g, 1, 0),
                    Command::Deliver {
                        invocation: 0,
                        value: vec![Atom::Callable(handle)],
                    },
                ),
                frame(actor(1), Command::Ambient),
                frame(adapter(g, 1, 0), Command::Ambient),
            ],
        );
        for i in [1, 3, 4, 5, 6] {
            assert_eq!(report.observations[i], Observation::Denied);
        }
        assert_eq!(dispatches(&report), 0);
    }
}

#[test]
fn closed_effect_plan_checks_each_identity_and_never_certifies_a_prefix() {
    let g = grant(0);
    let p = policy(g);
    let effects = vec![
        Effect::Pure,
        Effect::Invoke {
            grant: g,
            declared_slot: 0,
            approved_slot: 0,
        },
    ];
    assert_eq!(effect_plan::check_plan(&p, &effects, 2), Verdict::Accepted);
    assert_eq!(
        effect_plan::check_plan(&p, &effects, 1),
        Verdict::Incomplete
    );
    for e in [Effect::Ambient, Effect::Unknown] {
        assert_eq!(effect_plan::check_plan(&p, &vec![e], 1), Verdict::Denied);
    }
    for field in 0..6 {
        let mut changed = g;
        match field {
            0 => changed.actor += 1,
            1 => changed.capability += 1,
            2 => changed.binding += 1,
            3 => changed.export += 1,
            4 => changed.plan += 1,
            _ => changed.kind = 255,
        }
        for side in [false, true] {
            let p = if side {
                Policy {
                    declared: vec![changed],
                    approved: vec![g],
                }
            } else {
                Policy {
                    declared: vec![g],
                    approved: vec![changed],
                }
            };
            assert_eq!(effect_plan::check_plan(&p, &effects, 2), Verdict::Denied);
        }
    }
}

#[test]
fn dispatch_guard_matches_an_independent_bounded_truth_table() {
    let g = grant(0);
    let mut count = 0;
    for declared in [false, true] {
        for approved in [false, true] {
            for alive in [false, true] {
                for live in [false, true] {
                    for issued in [false, true] {
                        for same_instance in [false, true] {
                            for same_generation in [false, true] {
                                for same_origin in [false, true] {
                                    for valid_method in [false, true] {
                                        let p = Policy {
                                            declared: if declared { vec![g] } else { vec![] },
                                            approved: if approved { vec![g] } else { vec![] },
                                        };
                                        let call = Invocation {
                                            grant: g,
                                            instance: if same_instance { 1 } else { 9 },
                                            generation: if same_generation { 1 } else { 9 },
                                            invocation: 0,
                                            created_step: 0,
                                            live,
                                            issued,
                                        };
                                        let mut r = request();
                                        if !same_origin {
                                            r.origin = 999;
                                        }
                                        if !valid_method {
                                            r.method = 255;
                                        }
                                        let expected = [
                                            declared,
                                            approved,
                                            alive,
                                            live,
                                            !issued,
                                            same_instance,
                                            same_generation,
                                            same_origin,
                                            valid_method,
                                        ]
                                        .into_iter()
                                        .all(|v| v);
                                        assert_eq!(
                                            dispatch::admit_dispatch(
                                                &p,
                                                call,
                                                dispatch::Current {
                                                    instance: 1,
                                                    generation: 1,
                                                    alive
                                                },
                                                &plan(),
                                                &r,
                                                dispatch::Lookup {
                                                    declared_slot: 0,
                                                    approved_slot: 0
                                                },
                                                1000
                                            ),
                                            expected
                                        );
                                        count += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(count, 512);
}

#[test]
fn malformed_request_shape_and_bounds_reject_before_dispatch() {
    for change in 0..12 {
        let mut r = request();
        match change {
            0 => r.fields.push(Field {
                name: 8,
                channel: 1,
                value: vec![],
            }),
            1 => {
                r.fields.pop();
            }
            2 => r.fields.swap(0, 1),
            3 => r.fields[0].value = b"..".to_vec(),
            4 => r.fields[0].value = b"a/b".to_vec(),
            5 => r.fields[0].value = b"%20".to_vec(),
            6 => r.fields[0].value = vec![0],
            7 => r.fields[1].value = b"text".to_vec(),
            8 => r.credentials = 2,
            9 => r.body = vec![0; 101],
            10 => r.has_body = false,
            _ => r.fields[0].channel = 3,
        }
        assert!(
            !dispatch::check_request(&plan(), &r, 10000),
            "mutation {change}"
        );
    }
    let mut p = plan();
    p.method = 0;
    let mut r = request();
    r.method = 0;
    r.body.clear();
    assert!(
        !dispatch::check_request(&p, &r, 10000),
        "GET rejects even an empty present body"
    );
    r.has_body = false;
    assert!(dispatch::check_request(&p, &r, 10000));
}

#[test]
fn exhaustion_is_explicit_and_does_not_continue_to_a_later_dispatch() {
    let g = grant(0);
    let frames = vec![
        enter(1),
        call(g, 1, 0),
        frame(
            adapter(g, 1, 0),
            Command::Capture {
                sources: vec![1; 100],
            },
        ),
        issue(g, 1, 0, 1),
    ];
    let report = execute(&policy(g), &vec![plan()], 1, 1, &frames, 20);
    assert!(!report.complete);
    assert_eq!(report.observations.last(), Some(&Observation::Incomplete));
    assert_eq!(dispatches(&report), 0);
}

#[test]
fn incremental_machine_matches_execute_and_supports_reset() {
    let g = grant(2);
    let frames = vec![
        enter(1),
        call(g, 1, 0),
        issue(g, 1, 0, 1),
        // Replay on already-issued invocation is denied.
        issue(g, 1, 0, 1),
        frame(
            adapter(g, 1, 0),
            Command::Deliver {
                invocation: 0,
                value: vec![Atom::Data],
            },
        ),
        frame(
            adapter(g, 1, 0),
            Command::Return {
                invocation: 0,
                value: vec![Atom::Data],
            },
        ),
        // Post-return delivery is denied.
        frame(
            adapter(g, 1, 0),
            Command::Deliver {
                invocation: 0,
                value: vec![Atom::Data],
            },
        ),
        frame(Owner::Host, Command::ReplaceGeneration),
        call(g, 2, 0),
        enter(2),
        call(g, 2, 2),
        issue(g, 2, 1, 3),
        frame(Owner::Host, Command::Dispose),
        enter(2),
    ];

    let batch = execute(&policy(g), &vec![plan()], 1, 1, &frames, 1_000_000);
    assert!(batch.complete);

    let mut machine = Machine::new(policy(g), vec![plan()], 1, 1);
    assert_eq!(machine.step_count(), 0);
    assert!(!machine.is_halted());
    assert_eq!(machine.policy_ref().declared.len(), 1);
    assert_eq!(machine.plans_ref().len(), 1);

    let mut incremental = Vec::with_capacity(frames.len());
    for f in &frames {
        incremental.push(machine.step(f, 1_000_000));
    }
    assert_eq!(incremental, batch.observations);
    assert_eq!(machine.step_count(), frames.len());
    assert!(!machine.is_halted());

    // Reset clears step count, slots, calls, and halted state while retaining policy/plans.
    machine.reset(1, 1);
    assert_eq!(machine.step_count(), 0);
    assert!(!machine.is_halted());
    assert_eq!(
        machine.step(&enter(1), 1_000_000),
        Observation::Value { slot: 0 }
    );
    assert_eq!(machine.step_count(), 1);
}

#[test]
fn incremental_machine_latches_exhaustion_and_blocks_later_dispatches() {
    let g = grant(0);
    let mut machine = Machine::new(policy(g), vec![plan()], 1, 1);
    assert_eq!(machine.step(&enter(1), 20), Observation::Value { slot: 0 });
    assert!(matches!(
        machine.step(&call(g, 1, 0), 20),
        Observation::Opened { slot: 1, .. }
    ));
    assert_eq!(
        machine.step(
            &frame(
                adapter(g, 1, 0),
                Command::Capture {
                    sources: vec![1; 100],
                },
            ),
            20,
        ),
        Observation::Incomplete
    );
    assert!(machine.is_halted());
    // Even with a large per-step budget afterward, halted machine never dispatches.
    assert_eq!(
        machine.step(&issue(g, 1, 0, 1), 1_000_000),
        Observation::Incomplete
    );
    assert!(machine.is_halted());
    assert_eq!(machine.step_count(), 4);
}

#[test]
fn fm04_channel_three_and_path_query_fragment_space_delimiters_reject() {
    // Channel 3 (host credential) is rejected even when both plan and request declare channel 3.
    let mut cred_plan = plan();
    cred_plan.fields[1].channel = 3;
    let mut cred_req = request();
    cred_req.fields[1].channel = 3;
    assert!(
        !dispatch::check_request(&cred_plan, &cred_req, 10_000),
        "broker must never admit channel 3 (host credential)"
    );

    // Path segment delimiters `?`, `#`, and ASCII space must be rejected on channel 0.
    for bad_seg in [
        &b"a?b"[..],
        &b"a#b"[..],
        &b"a b"[..],
        &b"?"[..],
        &b"#"[..],
        &b" "[..],
        &b"."[..],
        &b".."[..],
        &b"a/b"[..],
        &b"a\\b"[..],
        &b"%2f"[..],
        &b""[..],
    ] {
        let mut r = request();
        r.fields[0].value = bad_seg.to_vec();
        assert!(
            !dispatch::check_request(&plan(), &r, 10_000),
            "expected path rejection for {bad_seg:?}"
        );
    }

    // Query (channel 1) and header (channel 2) still allow `?`, `#`, and space.
    let mut qh_plan = plan();
    qh_plan.fields = vec![
        FieldRule {
            name: 1,
            channel: 1,
            max_bytes: 32,
            fixed: None,
        },
        FieldRule {
            name: 2,
            channel: 2,
            max_bytes: 32,
            fixed: None,
        },
    ];
    let mut qh_req = request();
    qh_req.fields = vec![
        Field {
            name: 1,
            channel: 1,
            value: b"a?b#c d".to_vec(),
        },
        Field {
            name: 2,
            channel: 2,
            value: b"text/plain; a=b".to_vec(),
        },
    ];
    assert!(dispatch::check_request(&qh_plan, &qh_req, 10_000));
}

#[test]
fn fm04_stream_submachine_enforces_budgets_and_genuine_browser_eof() {
    use fetch_boundary_checked::stream::{StreamPhase, StreamState, StreamVerdict};

    // Happy path: bounded chunks + genuine browser_eof == true -> StreamSealed.
    let mut s = StreamState::new(2, 10);
    assert_eq!(s.phase(), StreamPhase::Open);
    assert_eq!(
        s.chunk(4),
        StreamVerdict::StreamAccepted {
            chunks: 1,
            bytes: 4
        }
    );
    assert_eq!(
        s.chunk(6),
        StreamVerdict::StreamAccepted {
            chunks: 2,
            bytes: 10
        }
    );
    assert_eq!(
        s.eof(true),
        StreamVerdict::StreamSealed {
            chunks: 2,
            bytes: 10
        }
    );
    assert_eq!(s.phase(), StreamPhase::Sealed);
    // Further chunks or EOF after sealing are rejected without altering phase/counters.
    assert_eq!(s.chunk(1), StreamVerdict::StreamRejected);
    assert_eq!(s.eof(true), StreamVerdict::StreamRejected);
    assert_eq!(s.phase(), StreamPhase::Sealed);
    assert_eq!(s.chunks(), 2);
    assert_eq!(s.bytes(), 10);

    // Non-genuine EOF (browser_eof == false) fails the stream and cannot later seal.
    let mut aborted = StreamState::new(4, 64);
    assert!(matches!(
        aborted.chunk(5),
        StreamVerdict::StreamAccepted { .. }
    ));
    assert_eq!(aborted.eof(false), StreamVerdict::StreamRejected);
    assert_eq!(aborted.phase(), StreamPhase::Failed);
    assert_eq!(aborted.eof(true), StreamVerdict::StreamRejected);
    assert_eq!(aborted.phase(), StreamPhase::Failed);

    // Chunk-count budget exceeded -> Failed; subsequent browser_eof cannot seal.
    let mut over_chunks = StreamState::new(1, 100);
    assert!(matches!(
        over_chunks.chunk(1),
        StreamVerdict::StreamAccepted { .. }
    ));
    assert_eq!(over_chunks.chunk(1), StreamVerdict::StreamRejected);
    assert_eq!(over_chunks.phase(), StreamPhase::Failed);
    assert_eq!(over_chunks.eof(true), StreamVerdict::StreamRejected);

    // Byte budget exceeded -> Failed.
    let mut over_bytes = StreamState::new(10, 5);
    assert_eq!(over_bytes.chunk(6), StreamVerdict::StreamRejected);
    assert_eq!(over_bytes.phase(), StreamPhase::Failed);

    // Uncapped (`0`) still prevents usize::MAX overflow.
    let mut uncapped = StreamState::new(0, 0);
    assert!(matches!(
        uncapped.chunk(usize::MAX),
        StreamVerdict::StreamAccepted { .. }
    ));
    assert_eq!(uncapped.chunk(1), StreamVerdict::StreamRejected);
    assert_eq!(uncapped.phase(), StreamPhase::Failed);
}

#[test]
fn fm04_query_only_ssr_mode_and_wasm_trust_admission() {
    // query_only mode admits kind=0 (query) and rejects kind=1 (mutation) and kind=2 (stream).
    for kind in 0..=2 {
        let g = grant(kind);
        let mut m = Machine::new_with_mode(policy(g), vec![plan()], 1, 1, true);
        assert!(m.is_query_only());
        assert_eq!(m.step(&enter(1), 100_000), Observation::Value { slot: 0 });
        assert!(matches!(
            m.step(&call(g, 1, 0), 100_000),
            Observation::Opened { slot: 1, .. }
        ));
        let obs = m.step(&issue(g, 1, 0, 1), 100_000);
        if kind == 0 {
            assert!(matches!(obs, Observation::Dispatch { .. }));
        } else {
            assert_eq!(obs, Observation::Denied);
        }
    }

    // Trust admission: TRUST_CONFINED_ADAPTER is denied in WASM mode; unknown trust fails closed.
    assert!(dispatch::check_trust_mode(
        dispatch::TRUST_TRUSTED_HOST,
        false
    ));
    assert!(dispatch::check_trust_mode(
        dispatch::TRUST_TRUSTED_HOST,
        true
    ));
    assert!(dispatch::check_trust_mode(
        dispatch::TRUST_CONFINED_WASM,
        false
    ));
    assert!(dispatch::check_trust_mode(
        dispatch::TRUST_CONFINED_WASM,
        true
    ));
    assert!(dispatch::check_trust_mode(
        dispatch::TRUST_CONFINED_ADAPTER,
        false
    ));
    assert!(!dispatch::check_trust_mode(
        dispatch::TRUST_CONFINED_ADAPTER,
        true
    ));
    for unknown in [3u8, 4, 128, 255] {
        assert!(!dispatch::check_trust_mode(unknown, false));
        assert!(!dispatch::check_trust_mode(unknown, true));
    }
}

#[test]
fn fm05_verified_wire_codec_roundtrip_trailing_bytes_opt_query_and_unissuable_plan() {
    use fetch_boundary_checked::{wire_core, wire_frame};

    // Grant round-trip + trailing byte rejection.
    let g = grant(0);
    let mut g_buf = Vec::new();
    wire_core::write_grant(&mut g_buf, g).unwrap();
    assert_eq!(wire_core::decode_grant(&g_buf), Ok(g));
    g_buf.push(0);
    assert_eq!(
        wire_core::decode_grant(&g_buf),
        Err(wire_core::ERR_TRAILING_BYTES)
    );

    // Field / Request / Plan / Observation round-trips + trailing bytes.
    let f = Field {
        name: 7,
        channel: 1,
        value: b"hello".to_vec(),
    };
    let mut f_buf = Vec::new();
    wire_core::write_field(&mut f_buf, &f).unwrap();
    let f2 = wire_core::decode_field(&f_buf).unwrap();
    assert_eq!(
        (f2.name, f2.channel, f2.value),
        (f.name, f.channel, f.value)
    );
    f_buf.push(99);
    assert_eq!(
        wire_core::decode_field(&f_buf).err(),
        Some(wire_core::ERR_TRAILING_BYTES)
    );

    let r = request();
    let mut r_buf = Vec::new();
    wire_core::write_request(&mut r_buf, &r).unwrap();
    let r2 = wire_core::decode_request(&r_buf).unwrap();
    assert_eq!(r2.origin, r.origin);
    assert_eq!(r2.fields.len(), r.fields.len());
    assert_eq!(r2.body, r.body);
    r_buf.push(1);
    assert_eq!(
        wire_core::decode_request(&r_buf).err(),
        Some(wire_core::ERR_TRAILING_BYTES)
    );

    let p = plan();
    let mut p_buf = Vec::new();
    wire_core::write_plan(&mut p_buf, &p).unwrap();
    let p2 = wire_core::decode_plan(&p_buf).unwrap();
    assert_eq!(p2.origin, p.origin);
    assert_eq!(p2.fields.len(), p.fields.len());
    p_buf.push(2);
    assert_eq!(
        wire_core::decode_plan(&p_buf).err(),
        Some(wire_core::ERR_TRAILING_BYTES)
    );

    let obs = Observation::Dispatch {
        call: Invocation {
            grant: g,
            instance: 1,
            generation: 2,
            invocation: 3,
            created_step: 4,
            live: true,
            issued: false,
        },
        instance: 1,
        generation: 2,
        alive: true,
    };
    let mut o_buf = Vec::new();
    wire_core::write_observation(&mut o_buf, obs).unwrap();
    assert_eq!(wire_core::decode_observation(&o_buf), Ok(obs));
    o_buf.push(0);
    assert_eq!(
        wire_core::decode_observation(&o_buf),
        Err(wire_core::ERR_TRAILING_BYTES)
    );

    // Optional query injectivity: None != Some(b"") != Some(b"-") != Some(b"=").
    let encoded = [
        wire_core::encode_opt_query(None),
        wire_core::encode_opt_query(Some(b"")),
        wire_core::encode_opt_query(Some(b"-")),
        wire_core::encode_opt_query(Some(b"=")),
        wire_core::encode_opt_query(Some(b"abc")),
    ];
    for i in 0..encoded.len() {
        for j in (i + 1)..encoded.len() {
            assert_ne!(encoded[i], encoded[j]);
        }
    }

    // Unissuable local plan rejects even a request copying its sentinels.
    let unissuable = wire_core::unissuable_local_plan();
    let sentinel_req = Request {
        origin: wire_core::ORIGIN_NONE,
        method: wire_core::METHOD_NONE,
        credentials: wire_core::CREDENTIALS_NONE,
        fields: Vec::new(),
        has_body: false,
        body: Vec::new(),
    };
    assert!(!dispatch::check_request(&unissuable, &sentinel_req, 10_000));

    // Codec-to-Machine::step (`step_wire`) trace preservation.
    let mut machine = Machine::new(policy(g), vec![plan()], 1, 1);
    for frame in [enter(1), call(g, 1, 0), issue(g, 1, 0, 1)] {
        let mut fbuf = Vec::new();
        wire_frame::write_frame(&mut fbuf, &frame).unwrap();
        let mut obuf = Vec::new();
        let (o_opt, status) = wire_frame::step_wire(&mut machine, &fbuf, 100_000, false, &mut obuf);
        assert_eq!(status, Ok(()));
        assert_eq!(wire_core::decode_observation(&obuf), Ok(o_opt.unwrap()));
    }
    assert_eq!(machine.step_count(), 3);
}

#[test]
fn fm04_credential_header_non_override_is_exact() {
    // plan() declares header (channel 2) name 2 and path (channel 0) name 1.
    assert!(!dispatch::check_credential_non_override(
        &plan(),
        &vec![77, 2]
    ));
    assert!(dispatch::check_credential_non_override(
        &plan(),
        &vec![77, 78]
    ));
    // A credential name on a non-header channel is not a header override.
    assert!(dispatch::check_credential_non_override(&plan(), &vec![1]));
    assert!(dispatch::check_credential_non_override(
        &plan(),
        &Vec::new()
    ));
    let empty = Plan {
        fields: Vec::new(),
        ..plan()
    };
    assert!(dispatch::check_credential_non_override(&empty, &vec![1, 2]));
    // A later header rule that shadows a credential name is still found.
    let mut late = plan();
    late.fields.push(FieldRule {
        name: 77,
        channel: 1,
        max_bytes: 4,
        fixed: None,
    });
    late.fields.push(FieldRule {
        name: 78,
        channel: 2,
        max_bytes: 4,
        fixed: None,
    });
    assert!(dispatch::check_credential_non_override(&late, &vec![77]));
    assert!(!dispatch::check_credential_non_override(
        &late,
        &vec![5, 78]
    ));
}

#[test]
fn fm04_execute_with_mode_query_only_denies_non_query_dispatch() {
    use fetch_boundary_checked::mediation::execute_with_mode;
    for kind in 0..=2u8 {
        let g = grant(kind);
        let frames = vec![enter(1), call(g, 1, 0), issue(g, 1, 0, 1)];
        let plans = vec![plan()];
        let strict = execute_with_mode(&policy(g), &plans, 1, 1, &frames, 1_000_000, true);
        let open = execute_with_mode(&policy(g), &plans, 1, 1, &frames, 1_000_000, false);
        let legacy = execute(&policy(g), &plans, 1, 1, &frames, 1_000_000);
        assert!(strict.complete && open.complete && legacy.complete);
        assert_eq!(open.observations, legacy.observations);
        assert_eq!(dispatches(&open), 1);
        if kind == 0 {
            assert_eq!(strict.observations, open.observations);
        } else {
            assert_eq!(dispatches(&strict), 0);
            assert_eq!(strict.observations[2], Observation::Denied);
        }
        for o in &strict.observations {
            if let Observation::Dispatch { call, .. } = o {
                assert_eq!(call.grant.kind, 0);
            }
        }
        // Batch mode agrees with the incremental machine in the same mode.
        let mut m = Machine::new_with_mode(policy(g), vec![plan()], 1, 1, true);
        let stepped: Vec<Observation> = frames.iter().map(|f| m.step(f, 1_000_000)).collect();
        assert_eq!(stepped, strict.observations);
    }
}

#[test]
fn fm05_frame_codec_roundtrip_completeness_and_trailing_rejection() {
    use fetch_boundary_checked::{wire_core, wire_frame};
    let g = grant(1);
    let transport = Handle::Transport {
        grant: g,
        instance: 1,
        generation: 1,
        invocation: 0,
    };
    let frames = vec![
        enter(1),
        call(g, 1, 0),
        issue(g, 1, 0, 1),
        frame(
            actor(1),
            Command::Call {
                api: 3,
                grant: g,
                declared_slot: 4,
                approved_slot: 5,
                arguments: vec![
                    Atom::Callable(transport),
                    Atom::Callable(Handle::ActorApi {
                        actor: 10,
                        instance: 1,
                        generation: 1,
                    }),
                    Atom::Callable(Handle::NativeFetch),
                    Atom::Callable(Handle::BrowserGlobal),
                    Atom::Callable(Handle::Evaluator),
                    Atom::Data,
                ],
            },
        ),
        frame(
            adapter(g, 1, 0),
            Command::Return {
                invocation: 0,
                value: vec![Atom::Data],
            },
        ),
        frame(
            adapter(g, 1, 0),
            Command::Deliver {
                invocation: 0,
                value: Vec::new(),
            },
        ),
        frame(
            actor(1),
            Command::Capture {
                sources: vec![0, 1, 7],
            },
        ),
        frame(Owner::Host, Command::Cancel { invocation: 3 }),
        frame(Owner::Host, Command::Dispose),
        frame(Owner::Host, Command::ReplaceGeneration),
        frame(actor(1), Command::Ambient),
    ];
    for f in &frames {
        let mut buf = Vec::new();
        wire_frame::write_frame(&mut buf, f).unwrap();
        let decoded = wire_frame::decode_frame(&buf).unwrap();
        let mut again = Vec::new();
        wire_frame::write_frame(&mut again, &decoded).unwrap();
        assert_eq!(again, buf, "decode(encode(f)) re-encodes identically");
        let mut trailing = buf.clone();
        trailing.push(0);
        assert_eq!(
            wire_frame::decode_frame(&trailing).err(),
            Some(wire_core::ERR_TRAILING_BYTES)
        );
        for cut in 0..buf.len() {
            assert!(wire_frame::decode_frame(&buf[..cut]).is_err());
        }
    }
    // Unencodable values are refused without writing any byte.
    if usize::BITS > 32 {
        let too_big = (u32::MAX as usize) + 1;
        let mut out = vec![9u8];
        let bad = frame(
            Owner::Actor {
                actor: too_big,
                instance: 1,
                generation: 1,
            },
            Command::Enter,
        );
        assert!(wire_frame::write_frame(&mut out, &bad).is_err());
        assert_eq!(out, vec![9u8]);
        let bad_cmd = frame(
            Owner::Host,
            Command::Cancel {
                invocation: too_big,
            },
        );
        assert!(wire_frame::write_frame(&mut out, &bad_cmd).is_err());
        assert_eq!(out, vec![9u8]);
    }
}

#[test]
fn fm05_wire_encoders_enforce_decoder_limits_and_roll_back_cleanly() {
    use fetch_boundary_checked::{wire_core, wire_frame};

    let over_vec = wire_core::MAX_VEC_LEN + 1;
    let over_bytes = wire_core::MAX_INPUT_BYTES + 1;
    let sentinel = vec![0x5Au8];

    // 4,097 capture sources rejected with rollback; 4,096 round-trips cleanly.
    let mut out = sentinel.clone();
    let bad_capture = frame(
        actor(1),
        Command::Capture {
            sources: vec![0; over_vec],
        },
    );
    assert_eq!(
        wire_frame::write_frame(&mut out, &bad_capture),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let ok_capture = frame(
        actor(1),
        Command::Capture {
            sources: vec![1; wire_core::MAX_VEC_LEN],
        },
    );
    let mut ok_buf = Vec::new();
    assert_eq!(wire_frame::write_frame(&mut ok_buf, &ok_capture), Ok(()));
    assert!(wire_frame::decode_frame(&ok_buf).is_ok());

    // 4,097 atoms rejected in write_atoms and in Call/Return/Deliver frames with rollback.
    let mut out = sentinel.clone();
    assert_eq!(
        wire_frame::write_atoms(&mut out, &vec![Atom::Data; over_vec]),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let g = grant(0);
    for cmd in [
        Command::Call {
            api: 0,
            grant: g,
            declared_slot: 0,
            approved_slot: 0,
            arguments: vec![Atom::Data; over_vec],
        },
        Command::Return {
            invocation: 0,
            value: vec![Atom::Data; over_vec],
        },
        Command::Deliver {
            invocation: 0,
            value: vec![Atom::Data; over_vec],
        },
    ] {
        let mut out = sentinel.clone();
        assert_eq!(
            wire_frame::write_frame(&mut out, &frame(actor(1), cmd)),
            Err(wire_core::ERR_LIMIT_EXCEEDED)
        );
        assert_eq!(out, sentinel);
    }

    let ok_atoms_frame = frame(
        adapter(g, 1, 0),
        Command::Return {
            invocation: 0,
            value: vec![Atom::Data; wire_core::MAX_VEC_LEN],
        },
    );
    let mut ok_buf = Vec::new();
    assert_eq!(
        wire_frame::write_frame(&mut ok_buf, &ok_atoms_frame),
        Ok(())
    );
    assert!(wire_frame::decode_frame(&ok_buf).is_ok());

    // 4,097 request fields rejected in write_request and Command::Issue with rollback.
    let make_field = || Field {
        name: 1,
        channel: 1,
        value: b"v".to_vec(),
    };
    let bad_fields_req = Request {
        origin: 1,
        method: 0,
        credentials: 0,
        fields: (0..over_vec).map(|_| make_field()).collect(),
        has_body: false,
        body: Vec::new(),
    };
    let mut out = sentinel.clone();
    assert_eq!(
        wire_core::write_request(&mut out, &bad_fields_req),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let bad_issue = frame(
        adapter(g, 1, 0),
        Command::Issue {
            handle: 1,
            invocation: 0,
            declared_slot: 0,
            approved_slot: 0,
            request: bad_fields_req,
        },
    );
    assert_eq!(
        wire_frame::write_frame(&mut out, &bad_issue),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let ok_fields_req = Request {
        origin: 1,
        method: 0,
        credentials: 0,
        fields: (0..wire_core::MAX_VEC_LEN).map(|_| make_field()).collect(),
        has_body: false,
        body: Vec::new(),
    };
    let mut ok_buf = Vec::new();
    assert_eq!(
        wire_core::write_request(&mut ok_buf, &ok_fields_req),
        Ok(())
    );
    assert!(wire_core::decode_request(&ok_buf).is_ok());

    // 4,097 plan rules rejected in write_plan with rollback; 4,096 round-trips cleanly.
    let make_rule = || FieldRule {
        name: 1,
        channel: 1,
        max_bytes: 8,
        fixed: None,
    };
    let bad_plan = Plan {
        origin: 1,
        method: 0,
        credentials: 0,
        request_bytes: 64,
        fields: (0..over_vec).map(|_| make_rule()).collect(),
    };
    let mut out = sentinel.clone();
    assert_eq!(
        wire_core::write_plan(&mut out, &bad_plan),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let ok_plan = Plan {
        origin: 1,
        method: 0,
        credentials: 0,
        request_bytes: 64,
        fields: (0..wire_core::MAX_VEC_LEN).map(|_| make_rule()).collect(),
    };
    let mut ok_buf = Vec::new();
    assert_eq!(wire_core::write_plan(&mut ok_buf, &ok_plan), Ok(()));
    assert!(wire_core::decode_plan(&ok_buf).is_ok());

    // > MAX_INPUT_BYTES rejected in write_bytes, write_field, write_rule, write_request, write_plan.
    let big = vec![b'a'; over_bytes];
    let mut out = sentinel.clone();
    assert_eq!(
        wire_core::write_bytes(&mut out, &big),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let big_field = Field {
        name: 1,
        channel: 1,
        value: big.clone(),
    };
    assert_eq!(
        wire_core::write_field(&mut out, &big_field),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let big_rule = FieldRule {
        name: 1,
        channel: 1,
        max_bytes: over_bytes,
        fixed: Some(big.clone()),
    };
    assert_eq!(
        wire_core::write_rule(&mut out, &big_rule),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let big_body_req = Request {
        origin: 1,
        method: 1,
        credentials: 0,
        fields: Vec::new(),
        has_body: true,
        body: big.clone(),
    };
    assert_eq!(
        wire_core::write_request(&mut out, &big_body_req),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let big_field_req = Request {
        origin: 1,
        method: 1,
        credentials: 0,
        fields: vec![big_field],
        has_body: false,
        body: Vec::new(),
    };
    assert_eq!(
        wire_core::write_request(&mut out, &big_field_req),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let big_fixed_plan = Plan {
        origin: 1,
        method: 0,
        credentials: 0,
        request_bytes: 64,
        fields: vec![big_rule],
    };
    assert_eq!(
        wire_core::write_plan(&mut out, &big_fixed_plan),
        Err(wire_core::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    // Exact MAX_INPUT_BYTES value round-trips cleanly.
    let exact_field = Field {
        name: 1,
        channel: 1,
        value: vec![b'a'; wire_core::MAX_INPUT_BYTES],
    };
    let mut ok_buf = Vec::new();
    assert_eq!(wire_core::write_field(&mut ok_buf, &exact_field), Ok(()));
    assert_eq!(
        wire_core::decode_field(&ok_buf).unwrap().value.len(),
        wire_core::MAX_INPUT_BYTES
    );
}
