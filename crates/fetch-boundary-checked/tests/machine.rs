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
