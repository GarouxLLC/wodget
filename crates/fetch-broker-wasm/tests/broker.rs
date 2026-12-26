use std::sync::Mutex;

use actor_broker_checked::{
    credentials::{DeclaredCredHeader, SuppliedCredHeader},
    host_ops::{AppPrefGrant, HostOpGrant, HostOpPolicy},
    neutral_response::{
        self, CompletionSpec, CompletionTag, HeaderMatch, NeutralRule, ObservedCompletion,
        ObservedResponse, OpKind, TransportError, Verdict as NeutralVerdict,
    },
    relay::{
        CheckedRelayRouter, InvalidationEdge, RelayEdge, RelayRouter, StoreReadGrant,
        StoreWriteGrant,
    },
    surfaces::{DomOpKind, NodeOwnership, SlotEntry},
};
use fetch_boundary_checked::{
    authority::{Atom, Handle, Owner},
    dispatch::{Current, Field, FieldRule, Invocation, Lookup, Plan, Request},
    effect_plan::{Effect, Grant, Policy},
    mediation::{Command, Frame, Observation},
};
use fetch_broker_wasm::{
    Broker, broker_abi_version, broker_admit_capability_pin, broker_admit_dispatch,
    broker_admit_dom_op, broker_admit_host_op, broker_begin_relay_drain, broker_check_data,
    broker_check_plan, broker_check_relay_coverage, broker_check_routing_tables_covered,
    broker_evaluate_neutral_response, broker_execute_trace, broker_frame_count, broker_init,
    broker_init_relays, broker_input_ptr, broker_neutral_input_ptr, broker_output_len,
    broker_output_ptr, broker_reset, broker_retire_actor, broker_route_invalidation,
    broker_route_store_write, broker_route_store_write_batch,
    broker_route_store_write_batch_in_process, broker_step, broker_validate_credentials,
    broker_validate_slot_table, unified, wire,
};

static FFI_LOCK: Mutex<()> = Mutex::new(());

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

fn post_plan() -> Plan {
    Plan {
        origin: 90,
        method: 1, // POST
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

fn get_plan() -> Plan {
    let mut p = post_plan();
    p.method = 0; // GET
    p
}

fn post_request() -> Request {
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

fn get_request() -> Request {
    Request {
        origin: 90,
        method: 0,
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
        has_body: false,
        body: Vec::new(),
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

fn issue_req(
    g: Grant,
    generation: usize,
    invocation: usize,
    handle: usize,
    request: Request,
) -> Frame {
    frame(
        adapter(g, generation, invocation),
        Command::Issue {
            handle,
            invocation,
            declared_slot: 0,
            approved_slot: 0,
            request,
        },
    )
}

fn step_frame(broker: &mut Broker, f: &Frame) -> (i32, Observation) {
    let mut buf = Vec::new();
    wire::encode_frame(&mut buf, f);
    let rc = broker.step_bytes(&buf);
    let obs = wire::decode_observation(broker.output()).expect("valid observation output");
    assert_eq!(rc, i32::from(wire::observation_tag(obs)));
    (rc, obs)
}

fn init_broker(g: Grant, plans: &[Plan], work_limit: usize) -> Broker {
    let mut broker = Broker::new();
    let bytes = wire::encode_init(1, 1, work_limit, &policy(g), plans);
    assert_eq!(broker.init_bytes(&bytes), 0);
    broker
}

#[test]
fn valid_query_mutation_and_stream_traces_via_wire_abi() {
    for kind in 0..=2u8 {
        let g = grant(kind);
        let plan = if kind == 0 { get_plan() } else { post_plan() };
        let req = if kind == 0 {
            get_request()
        } else {
            post_request()
        };
        let mut broker = init_broker(g, &[plan], 1_000_000);

        let check_bytes = wire::encode_check_plan(
            4,
            &[
                Effect::Pure,
                Effect::Invoke {
                    grant: g,
                    declared_slot: 0,
                    approved_slot: 0,
                },
            ],
        );
        assert_eq!(
            broker.check_plan_bytes(&check_bytes),
            wire::VERDICT_ACCEPTED
        );

        let (rc, obs) = step_frame(&mut broker, &enter(1));
        assert_eq!(rc, i32::from(wire::OBS_VALUE));
        assert_eq!(obs, Observation::Value { slot: 0 });

        let (rc, obs) = step_frame(&mut broker, &call(g, 1, 0));
        assert_eq!(rc, i32::from(wire::OBS_OPENED));
        let Observation::Opened { call: inv, slot } = obs else {
            panic!("expected Opened, got {obs:?}");
        };
        assert_eq!(inv.invocation, 0);
        assert_eq!(slot, 1);

        let (rc, obs) = step_frame(&mut broker, &issue_req(g, 1, 0, 1, req));
        assert_eq!(rc, i32::from(wire::OBS_DISPATCH));
        assert!(matches!(
            obs,
            Observation::Dispatch {
                instance: 1,
                generation: 1,
                alive: true,
                ..
            }
        ));

        if kind == 2 {
            for _ in 0..3 {
                let (rc, obs) = step_frame(
                    &mut broker,
                    &frame(
                        adapter(g, 1, 0),
                        Command::Deliver {
                            invocation: 0,
                            value: vec![Atom::Data],
                        },
                    ),
                );
                assert_eq!(rc, i32::from(wire::OBS_DELIVERED));
                assert_eq!(obs, Observation::Delivered { invocation: 0 });
            }
        }

        let (rc, obs) = step_frame(
            &mut broker,
            &frame(
                adapter(g, 1, 0),
                Command::Return {
                    invocation: 0,
                    value: vec![Atom::Data],
                },
            ),
        );
        assert_eq!(rc, i32::from(wire::OBS_RETURNED));
        assert_eq!(obs, Observation::Returned { invocation: 0 });
    }
}

#[test]
fn one_shot_replay_rejected_and_retry_needs_fresh_invocation() {
    let g = grant(1);
    let mut broker = init_broker(g, &[post_plan()], 1_000_000);

    assert_eq!(
        step_frame(&mut broker, &enter(1)).0,
        i32::from(wire::OBS_VALUE)
    );
    assert_eq!(
        step_frame(&mut broker, &call(g, 1, 0)).0,
        i32::from(wire::OBS_OPENED)
    );
    // First dispatch succeeds.
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, post_request())).0,
        i32::from(wire::OBS_DISPATCH)
    );
    // One-shot replay on the same invocation is denied.
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, post_request())).1,
        Observation::Denied
    );
    // Fresh invocation opens invocation 1 with transport slot 2 and dispatches.
    let (_, obs) = step_frame(&mut broker, &call(g, 1, 0));
    let Observation::Opened { call: inv, slot } = obs else {
        panic!("expected Opened, got {obs:?}");
    };
    assert_eq!(inv.invocation, 1);
    assert_eq!(slot, 2);
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 1, 2, post_request())).0,
        i32::from(wire::OBS_DISPATCH)
    );
}

#[test]
fn wrong_actor_wrong_grant_and_forged_invocation_rejected() {
    let g = grant(0);
    let other_actor_grant = Grant { actor: 11, ..g };
    let both = Policy {
        declared: vec![g, other_actor_grant],
        approved: vec![g, other_actor_grant],
    };
    let mut broker = Broker::new();
    let init = wire::encode_init(1, 1, 1_000_000, &both, &[get_plan()]);
    assert_eq!(broker.init_bytes(&init), 0);

    assert_eq!(
        step_frame(&mut broker, &enter(1)).0,
        i32::from(wire::OBS_VALUE)
    );

    // Independently approved other actor's grant is rejected when called by actor 10.
    let wrong_actor_call = frame(
        actor(1),
        Command::Call {
            api: 0,
            grant: other_actor_grant,
            declared_slot: 1,
            approved_slot: 1,
            arguments: vec![Atom::Data],
        },
    );
    assert_eq!(
        step_frame(&mut broker, &wrong_actor_call).1,
        Observation::Denied
    );

    // Every single grant field mutation rejected in both check_plan and Call.
    for field in 0..6 {
        let mut mutated = g;
        match field {
            0 => mutated.actor += 1,
            1 => mutated.capability += 1,
            2 => mutated.binding += 1,
            3 => mutated.export += 1,
            4 => mutated.plan += 1,
            _ => mutated.kind = 1,
        }
        let cp = wire::encode_check_plan(
            4,
            &[Effect::Invoke {
                grant: mutated,
                declared_slot: 0,
                approved_slot: 0,
            }],
        );
        assert_eq!(broker.check_plan_bytes(&cp), wire::VERDICT_DENIED);

        let bad_call = frame(
            actor(1),
            Command::Call {
                api: 0,
                grant: mutated,
                declared_slot: 0,
                approved_slot: 0,
                arguments: vec![Atom::Data],
            },
        );
        assert_eq!(step_frame(&mut broker, &bad_call).1, Observation::Denied);
    }

    // Open a legitimate invocation 0 (slot 1).
    assert_eq!(
        step_frame(&mut broker, &call(g, 1, 0)).0,
        i32::from(wire::OBS_OPENED)
    );

    // Forged invocation IDs, wrong handle slot, wrong caller identity all rejected.
    let forged_cases = [
        issue_req(g, 1, 99, 1, get_request()), // non-existent invocation
        issue_req(g, 1, 0, 0, get_request()),  // actor API slot instead of transport slot
        frame(
            actor(1),
            Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: 0,
                approved_slot: 0,
                request: get_request(),
            },
        ),
        frame(
            Owner::Host,
            Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: 0,
                approved_slot: 0,
                request: get_request(),
            },
        ),
        frame(
            Owner::Adapter {
                grant: g,
                instance: 2,
                generation: 1,
                invocation: 0,
            },
            Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: 0,
                approved_slot: 0,
                request: get_request(),
            },
        ),
    ];
    for forged in &forged_cases {
        assert_eq!(step_frame(&mut broker, forged).1, Observation::Denied);
    }

    // Rejections did not corrupt the valid owner: real dispatch still succeeds.
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, get_request())).0,
        i32::from(wire::OBS_DISPATCH)
    );
}

#[test]
fn post_cancel_post_dispose_and_post_generation_replacement_rejected() {
    let g = grant(1);

    // Post-cancel before issue blocks dispatch and return.
    let mut broker = init_broker(g, &[post_plan()], 1_000_000);
    step_frame(&mut broker, &enter(1));
    step_frame(&mut broker, &call(g, 1, 0));
    assert_eq!(
        step_frame(
            &mut broker,
            &frame(Owner::Host, Command::Cancel { invocation: 0 })
        )
        .1,
        Observation::Cancelled { invocation: 0 }
    );
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, post_request())).1,
        Observation::Denied
    );
    assert_eq!(
        step_frame(
            &mut broker,
            &frame(
                adapter(g, 1, 0),
                Command::Return {
                    invocation: 0,
                    value: vec![Atom::Data],
                },
            ),
        )
        .1,
        Observation::Denied
    );

    // Post-dispose blocks issue, enter, call, and replace-generation.
    let mut broker = init_broker(g, &[post_plan()], 1_000_000);
    step_frame(&mut broker, &enter(1));
    step_frame(&mut broker, &call(g, 1, 0));
    assert_eq!(
        step_frame(&mut broker, &frame(Owner::Host, Command::Dispose)).1,
        Observation::Disposed
    );
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, post_request())).1,
        Observation::Denied
    );
    assert_eq!(step_frame(&mut broker, &enter(1)).1, Observation::Denied);
    assert_eq!(
        step_frame(&mut broker, &frame(Owner::Host, Command::ReplaceGeneration)).1,
        Observation::Denied
    );

    // Post-generation-replacement blocks old slot/invocation and requires fresh generation 2 enter+call.
    let mut broker = init_broker(g, &[post_plan()], 1_000_000);
    step_frame(&mut broker, &enter(1));
    step_frame(&mut broker, &call(g, 1, 0));
    assert_eq!(
        step_frame(&mut broker, &frame(Owner::Host, Command::ReplaceGeneration)).1,
        Observation::Replaced
    );
    // Old invocation 0 (gen 1) cannot dispatch.
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, post_request())).1,
        Observation::Denied
    );
    // Old API slot 0 cannot be used by gen 2 actor.
    assert_eq!(
        step_frame(&mut broker, &call(g, 2, 0)).1,
        Observation::Denied
    );
    // Fresh gen 2 enter (slot 2) + call (inv 1, slot 3) + issue succeeds.
    assert_eq!(
        step_frame(&mut broker, &enter(2)).1,
        Observation::Value { slot: 2 }
    );
    assert_eq!(
        step_frame(&mut broker, &call(g, 2, 2)).0,
        i32::from(wire::OBS_OPENED)
    );
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 2, 1, 3, post_request())).0,
        i32::from(wire::OBS_DISPATCH)
    );
}

#[test]
fn get_with_body_and_disallowed_path_header_and_shape_rejected() {
    let g_get = grant(0);
    let mut broker = init_broker(g_get, &[get_plan()], 1_000_000);
    step_frame(&mut broker, &enter(1));
    step_frame(&mut broker, &call(g_get, 1, 0));

    // GET with non-empty body rejected.
    let mut bad_get = get_request();
    bad_get.has_body = true;
    bad_get.body = b"{}".to_vec();
    assert_eq!(
        step_frame(&mut broker, &issue_req(g_get, 1, 0, 1, bad_get)).1,
        Observation::Denied
    );

    // GET even with empty present body rejected.
    let mut bad_empty_get = get_request();
    bad_empty_get.has_body = true;
    bad_empty_get.body = Vec::new();
    assert_eq!(
        step_frame(&mut broker, &issue_req(g_get, 1, 0, 1, bad_empty_get)).1,
        Observation::Denied
    );

    // Disallowed path/header/field/bounds mutations all rejected.
    let g_post = grant(1);
    let mut broker = init_broker(g_post, &[post_plan()], 1_000_000);
    step_frame(&mut broker, &enter(1));
    step_frame(&mut broker, &call(g_post, 1, 0));

    for mutation in 0..13 {
        let mut r = post_request();
        match mutation {
            0 => r.fields[0].value = b"..".to_vec(),   // path traversal
            1 => r.fields[0].value = b".".to_vec(),    // dot segment
            2 => r.fields[0].value = b"a/b".to_vec(),  // slash in path segment
            3 => r.fields[0].value = b"a\\b".to_vec(), // backslash in path segment
            4 => r.fields[0].value = b"%2f".to_vec(),  // percent encoding in path
            5 => r.fields[0].value = b"bad\x00byte".to_vec(), // control byte
            6 => r.fields[1].value = b"text/plain".to_vec(), // disallowed fixed header
            7 => r.fields.push(Field {
                name: 99,
                channel: 2,
                value: b"x".to_vec(),
            }), // extra header
            8 => {
                r.fields.pop();
            } // missing required header
            9 => r.fields.swap(0, 1),                  // reordered fields
            10 => r.origin = 999,                      // wrong origin
            11 => r.body = vec![b'a'; 101],            // oversized body
            _ => r.fields[0].channel = 3,              // host credential channel
        }
        assert_eq!(
            step_frame(&mut broker, &issue_req(g_post, 1, 0, 1, r)).1,
            Observation::Denied,
            "mutation {mutation} must be denied"
        );
    }

    // Valid request still succeeds after all denials.
    assert_eq!(
        step_frame(&mut broker, &issue_req(g_post, 1, 0, 1, post_request())).0,
        i32::from(wire::OBS_DISPATCH)
    );
}

#[test]
fn ambient_authority_and_callable_in_args_return_deliver_rejected() {
    let g = grant(2);
    let mut broker = init_broker(g, &[post_plan()], 1_000_000);

    // Effect plan rejects Ambient and Unknown.
    for effect in [Effect::Ambient, Effect::Unknown] {
        let bytes = wire::encode_check_plan(4, &[effect]);
        assert_eq!(broker.check_plan_bytes(&bytes), wire::VERDICT_DENIED);
    }

    step_frame(&mut broker, &enter(1));
    step_frame(&mut broker, &call(g, 1, 0));

    // Ambient commands from both actor and adapter are denied.
    assert_eq!(
        step_frame(&mut broker, &frame(actor(1), Command::Ambient)).1,
        Observation::Denied
    );
    assert_eq!(
        step_frame(&mut broker, &frame(adapter(g, 1, 0), Command::Ambient)).1,
        Observation::Denied
    );

    // Every callable handle rejected in Call args, Return, Deliver, and check_data.
    for handle in [
        Handle::NativeFetch,
        Handle::BrowserGlobal,
        Handle::Evaluator,
        Handle::ActorApi {
            actor: 10,
            instance: 1,
            generation: 1,
        },
        Handle::Transport {
            grant: g,
            instance: 1,
            generation: 1,
            invocation: 0,
        },
    ] {
        let data_bytes = wire::encode_check_data(16, &[Atom::Data, Atom::Callable(handle)]);
        assert_eq!(broker.check_data_bytes(&data_bytes), 0);

        let bad_call = frame(
            actor(1),
            Command::Call {
                api: 0,
                grant: g,
                declared_slot: 0,
                approved_slot: 0,
                arguments: vec![Atom::Callable(handle)],
            },
        );
        assert_eq!(step_frame(&mut broker, &bad_call).1, Observation::Denied);

        let bad_deliver = frame(
            adapter(g, 1, 0),
            Command::Deliver {
                invocation: 0,
                value: vec![Atom::Callable(handle)],
            },
        );
        assert_eq!(step_frame(&mut broker, &bad_deliver).1, Observation::Denied);

        let bad_return = frame(
            adapter(g, 1, 0),
            Command::Return {
                invocation: 0,
                value: vec![Atom::Callable(handle)],
            },
        );
        assert_eq!(step_frame(&mut broker, &bad_return).1, Observation::Denied);
    }

    // Pure data check passes.
    let ok_data = wire::encode_check_data(16, &[Atom::Data, Atom::Data]);
    assert_eq!(broker.check_data_bytes(&ok_data), 1);
}

#[test]
fn budget_exhaustion_and_capture_ownership_match_verified_machine() {
    let g = grant(0);
    // Effect plan exhaustion never certifies a prefix.
    let mut broker = init_broker(g, &[get_plan()], 1_000_000);
    let effects = vec![
        Effect::Pure,
        Effect::Invoke {
            grant: g,
            declared_slot: 0,
            approved_slot: 0,
        },
    ];
    assert_eq!(
        broker.check_plan_bytes(&wire::encode_check_plan(1, &effects)),
        wire::VERDICT_INCOMPLETE
    );

    // Trace exhaustion stops and never dispatches later frames.
    let mut small = init_broker(g, &[get_plan()], 20);
    assert_eq!(
        step_frame(&mut small, &enter(1)).0,
        i32::from(wire::OBS_VALUE)
    );
    assert_eq!(
        step_frame(&mut small, &call(g, 1, 0)).0,
        i32::from(wire::OBS_OPENED)
    );
    assert_eq!(
        step_frame(
            &mut small,
            &frame(
                adapter(g, 1, 0),
                Command::Capture {
                    sources: vec![1; 100],
                },
            ),
        )
        .1,
        Observation::Incomplete
    );
    assert_eq!(
        step_frame(&mut small, &issue_req(g, 1, 0, 1, get_request())).1,
        Observation::Incomplete
    );

    // Closure/alias capture preserves owner and retirement.
    let mut cap = init_broker(g, &[get_plan()], 1_000_000);
    step_frame(&mut cap, &enter(1));
    assert_eq!(
        step_frame(
            &mut cap,
            &frame(
                actor(1),
                Command::Capture {
                    sources: vec![0, 0]
                }
            ),
        )
        .1,
        Observation::Value { slot: 1 }
    );
    step_frame(&mut cap, &call(g, 1, 1));
    // Actor cannot capture adapter's slot 2.
    assert_eq!(
        step_frame(
            &mut cap,
            &frame(actor(1), Command::Capture { sources: vec![2] })
        )
        .1,
        Observation::Denied
    );
    // Adapter captures its own slot 2 into slot 3, dispatches once, and cannot reuse after cancel.
    assert_eq!(
        step_frame(
            &mut cap,
            &frame(
                adapter(g, 1, 0),
                Command::Capture {
                    sources: vec![2, 2]
                }
            ),
        )
        .1,
        Observation::Value { slot: 3 }
    );
    assert_eq!(
        step_frame(&mut cap, &issue_req(g, 1, 0, 3, get_request())).0,
        i32::from(wire::OBS_DISPATCH)
    );
    step_frame(
        &mut cap,
        &frame(Owner::Host, Command::Cancel { invocation: 0 }),
    );
    assert_eq!(
        step_frame(&mut cap, &issue_req(g, 1, 0, 3, get_request())).1,
        Observation::Denied
    );
}

#[test]
fn direct_admit_dispatch_and_execute_trace_work_over_wire() {
    let g = grant(1);
    let mut broker = init_broker(g, &[post_plan()], 1_000_000);

    let inv = Invocation {
        grant: g,
        instance: 1,
        generation: 1,
        invocation: 0,
        created_step: 1,
        live: true,
        issued: false,
    };
    let ok_payload = wire::encode_admit_dispatch(
        inv,
        Current {
            instance: 1,
            generation: 1,
            alive: true,
        },
        Lookup {
            declared_slot: 0,
            approved_slot: 0,
        },
        10_000,
        &post_request(),
    );
    assert_eq!(broker.admit_dispatch_bytes(&ok_payload), 1);

    // Out-of-bounds plan index returns 0 (denied) without panicking.
    let mut bad_inv = inv;
    bad_inv.grant.plan = 99;
    let bad_plan_payload = wire::encode_admit_dispatch(
        bad_inv,
        Current {
            instance: 1,
            generation: 1,
            alive: true,
        },
        Lookup {
            declared_slot: 0,
            approved_slot: 0,
        },
        10_000,
        &post_request(),
    );
    assert_eq!(broker.admit_dispatch_bytes(&bad_plan_payload), 0);

    // Batch stateless execute_trace.
    let trace = wire::encode_execute_trace(
        1_000_000,
        &[
            enter(1),
            call(g, 1, 0),
            issue_req(g, 1, 0, 1, post_request()),
        ],
    );
    assert_eq!(broker.execute_trace_bytes(&trace), 3);
    let mut dec = wire::Decoder::new(broker.output());
    assert!(dec.read_bool().unwrap());
    assert_eq!(dec.read_u32().unwrap(), 3);
    assert_eq!(
        dec.read_observation().unwrap(),
        Observation::Value { slot: 0 }
    );
    assert!(matches!(
        dec.read_observation().unwrap(),
        Observation::Opened { slot: 1, .. }
    ));
    assert!(matches!(
        dec.read_observation().unwrap(),
        Observation::Dispatch { .. }
    ));
    dec.finish().unwrap();
}

#[test]
fn malformed_wire_inputs_never_panic_and_return_explicit_errors() {
    let mut broker = Broker::new();
    // Calls before init return ERR_UNINITIALIZED.
    assert_eq!(broker.reset(), wire::ERR_UNINITIALIZED);
    assert_eq!(broker.step_bytes(&[0]), wire::ERR_UNINITIALIZED);
    assert_eq!(broker.check_plan_bytes(&[0]), wire::ERR_UNINITIALIZED);
    assert_eq!(broker.admit_dispatch_bytes(&[0]), wire::ERR_UNINITIALIZED);
    assert_eq!(broker.execute_trace_bytes(&[0]), wire::ERR_UNINITIALIZED);

    // Truncated, invalid tag, huge count, trailing bytes on init.
    assert_eq!(broker.init_bytes(&[]), wire::ERR_TRUNCATED);
    assert_eq!(broker.init_bytes(&[0; 12]), wire::ERR_TRUNCATED);
    // Huge declared_len = u32::MAX must fail with ERR_LIMIT_EXCEEDED without allocating.
    let mut huge = Vec::new();
    huge.extend_from_slice(&1u32.to_le_bytes()); // instance
    huge.extend_from_slice(&1u32.to_le_bytes()); // generation
    huge.extend_from_slice(&1000u32.to_le_bytes()); // work_limit
    huge.extend_from_slice(&u32::MAX.to_le_bytes()); // declared_len
    assert_eq!(broker.init_bytes(&huge), wire::ERR_LIMIT_EXCEEDED);

    let g = grant(0);
    let mut valid_init = wire::encode_init(1, 1, 1_000_000, &policy(g), &[get_plan()]);
    valid_init.push(0xAA);
    assert_eq!(broker.init_bytes(&valid_init), wire::ERR_TRAILING_BYTES);
    valid_init.pop();
    assert_eq!(broker.init_bytes(&valid_init), 0);

    // Invalid tags and booleans on step/check_plan/check_data.
    assert_eq!(broker.step_bytes(&[]), wire::ERR_TRUNCATED);
    assert_eq!(broker.step_bytes(&[99]), wire::ERR_INVALID_TAG); // bad owner tag
    assert_eq!(broker.step_bytes(&[0, 99]), wire::ERR_INVALID_TAG); // Host + bad command tag
    assert_eq!(broker.step_bytes(&[0, 7, 1]), wire::ERR_TRAILING_BYTES); // Host + Dispose + extra byte

    assert_eq!(
        broker.check_plan_bytes(&[4, 0, 0, 0, 1, 0, 0, 0, 99]),
        wire::ERR_INVALID_TAG
    );
    assert_eq!(
        broker.check_data_bytes(&[4, 0, 0, 0, 1, 0, 0, 0, 99]),
        wire::ERR_INVALID_TAG
    );
    assert_eq!(
        broker.check_data_bytes(&[4, 0, 0, 0, 1, 0, 0, 0, 1, 99]),
        wire::ERR_INVALID_TAG
    );

    // Oversized input reservation rejected cleanly.
    assert!(broker.reserve_input(wire::MAX_INPUT_BYTES + 1).is_none());
    assert_eq!(
        broker.init_from_input(wire::MAX_INPUT_BYTES + 1),
        wire::ERR_BAD_INPUT_LEN
    );
    assert_eq!(broker.frame_count(), 0);
}

#[test]
fn extern_c_ffi_exports_roundtrip_end_to_end() {
    let _guard = FFI_LOCK.lock().unwrap();
    assert_eq!(broker_abi_version(), wire::ABI_VERSION);
    assert_eq!(broker_input_ptr((wire::MAX_INPUT_BYTES + 1) as u32), 0);

    // Exercise out-of-bounds lengths safely.
    assert_eq!(broker_init(u32::MAX), wire::ERR_BAD_INPUT_LEN);
    assert_eq!(broker_step(u32::MAX), wire::ERR_BAD_INPUT_LEN);
    assert_eq!(broker_check_plan(u32::MAX), wire::ERR_BAD_INPUT_LEN);
    assert_eq!(broker_check_data(u32::MAX), wire::ERR_BAD_INPUT_LEN);
    assert_eq!(broker_admit_dispatch(u32::MAX), wire::ERR_BAD_INPUT_LEN);
    assert_eq!(broker_execute_trace(u32::MAX), wire::ERR_BAD_INPUT_LEN);

    let write_input = |data: &[u8]| -> u32 {
        let len = u32::try_from(data.len()).unwrap();
        let ptr = broker_input_ptr(len);
        assert_ne!(ptr, 0);
        // SAFETY: `broker_input_ptr(len)` reserves at least `len` writable bytes in the
        // global broker input buffer while we hold `FFI_LOCK`.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
        }
        len
    };
    let read_output = || -> Vec<u8> {
        let len = broker_output_len() as usize;
        let ptr = broker_output_ptr();
        if len == 0 {
            return Vec::new();
        }
        // SAFETY: `broker_output_ptr()` points to `broker_output_len()` valid output bytes
        // while we hold `FFI_LOCK`.
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len).to_vec() }
    };

    let g = grant(1);
    let init_bytes = wire::encode_init(1, 1, 1_000_000, &policy(g), &[post_plan()]);
    assert_eq!(broker_init(write_input(&init_bytes)), 0);
    assert_eq!(broker_frame_count(), 0);

    // check_plan via FFI.
    let cp = wire::encode_check_plan(
        4,
        &[
            Effect::Pure,
            Effect::Invoke {
                grant: g,
                declared_slot: 0,
                approved_slot: 0,
            },
        ],
    );
    assert_eq!(broker_check_plan(write_input(&cp)), wire::VERDICT_ACCEPTED);
    assert_eq!(read_output(), vec![wire::VERDICT_ACCEPTED as u8]);

    // Step Enter -> 5B Value { slot: 0 }.
    let mut fbuf = Vec::new();
    wire::encode_frame(&mut fbuf, &enter(1));
    assert_eq!(broker_step(write_input(&fbuf)), i32::from(wire::OBS_VALUE));
    let out = read_output();
    assert_eq!(out.len(), 5);
    assert_eq!(
        wire::decode_observation(&out).unwrap(),
        Observation::Value { slot: 0 }
    );

    // Step Call -> 44B Opened { call, slot: 1 }.
    fbuf.clear();
    wire::encode_frame(&mut fbuf, &call(g, 1, 0));
    assert_eq!(broker_step(write_input(&fbuf)), i32::from(wire::OBS_OPENED));
    let out = read_output();
    assert_eq!(out.len(), 44);
    assert!(matches!(
        wire::decode_observation(&out).unwrap(),
        Observation::Opened { slot: 1, .. }
    ));

    // Step Issue -> 49B Dispatch.
    fbuf.clear();
    wire::encode_frame(&mut fbuf, &issue_req(g, 1, 0, 1, post_request()));
    assert_eq!(
        broker_step(write_input(&fbuf)),
        i32::from(wire::OBS_DISPATCH)
    );
    let out = read_output();
    assert_eq!(out.len(), 49);
    assert!(matches!(
        wire::decode_observation(&out).unwrap(),
        Observation::Dispatch {
            instance: 1,
            generation: 1,
            alive: true,
            ..
        }
    ));
    assert_eq!(broker_frame_count(), 3);

    // Step Replay -> 1B Denied.
    assert_eq!(broker_step(write_input(&fbuf)), i32::from(wire::OBS_DENIED));
    assert_eq!(read_output(), vec![wire::OBS_DENIED]);
    assert_eq!(broker_frame_count(), 4);

    // check_data via FFI.
    let cd_ok = wire::encode_check_data(8, &[Atom::Data]);
    assert_eq!(broker_check_data(write_input(&cd_ok)), 1);
    let cd_bad = wire::encode_check_data(8, &[Atom::Callable(Handle::NativeFetch)]);
    assert_eq!(broker_check_data(write_input(&cd_bad)), 0);

    // admit_dispatch via FFI.
    let ad = wire::encode_admit_dispatch(
        Invocation {
            grant: g,
            instance: 1,
            generation: 1,
            invocation: 0,
            created_step: 1,
            live: true,
            issued: false,
        },
        Current {
            instance: 1,
            generation: 1,
            alive: true,
        },
        Lookup {
            declared_slot: 0,
            approved_slot: 0,
        },
        10_000,
        &post_request(),
    );
    assert_eq!(broker_admit_dispatch(write_input(&ad)), 1);

    // execute_trace via FFI.
    let tr = wire::encode_execute_trace(1_000_000, &[enter(1), call(g, 1, 0)]);
    assert_eq!(broker_execute_trace(write_input(&tr)), 2);

    // reset clears frames but keeps policy/plans so Enter works again at slot 0.
    assert_eq!(broker_reset(), 0);
    assert_eq!(broker_frame_count(), 0);
    fbuf.clear();
    wire::encode_frame(&mut fbuf, &enter(1));
    assert_eq!(broker_step(write_input(&fbuf)), i32::from(wire::OBS_VALUE));
    assert_eq!(
        wire::decode_observation(&read_output()).unwrap(),
        Observation::Value { slot: 0 }
    );
}

#[test]
fn five_hundred_step_incremental_scaling_is_constant_time() {
    use std::time::Instant;

    let g = grant(1);
    let mut broker = init_broker(g, &[post_plan()], 100_000);

    // Step 0: Enter -> slot 0.
    assert_eq!(
        step_frame(&mut broker, &enter(1)).1,
        Observation::Value { slot: 0 }
    );

    // Run 167 complete (Call, Issue, Return) cycles = 501 steps (502 total with Enter).
    // Measure first 50 cycles vs last 50 cycles to confirm O(1) constant-time stepping
    // rather than O(N^2) replay blowup.
    let cycles = 167usize;
    let mut early_ns = 0u128;
    let mut late_ns = 0u128;
    let total_start = Instant::now();

    for cycle in 0..cycles {
        let t0 = Instant::now();
        let (rc_call, obs_call) = step_frame(&mut broker, &call(g, 1, 0));
        assert_eq!(rc_call, i32::from(wire::OBS_OPENED));
        let Observation::Opened {
            call: inv,
            slot: handle_slot,
        } = obs_call
        else {
            panic!("cycle {cycle}: expected Opened, got {obs_call:?}");
        };
        assert_eq!(inv.invocation, cycle);

        let (rc_issue, obs_issue) = step_frame(
            &mut broker,
            &issue_req(g, 1, inv.invocation, handle_slot, post_request()),
        );
        assert_eq!(rc_issue, i32::from(wire::OBS_DISPATCH));
        assert!(matches!(obs_issue, Observation::Dispatch { .. }));

        let (rc_ret, obs_ret) = step_frame(
            &mut broker,
            &frame(
                adapter(g, 1, inv.invocation),
                Command::Return {
                    invocation: inv.invocation,
                    value: vec![Atom::Data],
                },
            ),
        );
        assert_eq!(rc_ret, i32::from(wire::OBS_RETURNED));
        assert_eq!(
            obs_ret,
            Observation::Returned {
                invocation: inv.invocation
            }
        );
        let dt = t0.elapsed().as_nanos();
        if cycle < 50 {
            early_ns += dt;
        } else if cycle >= cycles - 50 {
            late_ns += dt;
        }
    }

    let total_elapsed = total_start.elapsed();
    let total_steps = 1 + cycles * 3;
    assert_eq!(broker.frame_count(), total_steps as u32);

    // Late 50 cycles (steps ~350..502) must stay bounded vs early 50 cycles (steps 1..151).
    // With O(N^2) replay, late cycles are ~5-8x slower than early cycles; O(1) is ~1x.
    // Allow generous 3x jitter margin for debug/CI scheduling noise while still catching O(N^2).
    let ratio = late_ns as f64 / early_ns.max(1) as f64;
    println!(
        "500-step O(1) broker scaling: total_steps={total_steps} total_ms={:.2} early50_us={:.1} late50_us={:.1} late/early_ratio={ratio:.2}",
        total_elapsed.as_secs_f64() * 1000.0,
        early_ns as f64 / 1000.0,
        late_ns as f64 / 1000.0,
    );
    assert!(
        ratio < 3.0,
        "expected O(1) constant-time scaling (late/early ratio < 3.0), got {ratio:.2} (early={early_ns}ns, late={late_ns}ns)"
    );
}

#[test]
fn over_five_thousand_call_issue_return_cycles_succeed_on_single_mount() {
    let g = grant(1);
    let mut broker = init_broker(g, &[post_plan()], 1_000_000);

    assert_eq!(
        step_frame(&mut broker, &enter(1)).1,
        Observation::Value { slot: 0 }
    );

    let cycles = 5_005usize;
    for cycle in 0..cycles {
        let (rc_call, obs_call) = step_frame(&mut broker, &call(g, 1, 0));
        assert_eq!(rc_call, i32::from(wire::OBS_OPENED));
        let Observation::Opened {
            call: inv,
            slot: handle_slot,
        } = obs_call
        else {
            panic!("cycle {cycle}: expected Opened, got {obs_call:?}");
        };
        assert_eq!(inv.invocation, cycle);

        let (rc_issue, obs_issue) = step_frame(
            &mut broker,
            &issue_req(g, 1, inv.invocation, handle_slot, post_request()),
        );
        assert_eq!(rc_issue, i32::from(wire::OBS_DISPATCH));
        assert!(matches!(obs_issue, Observation::Dispatch { .. }));

        let (rc_ret, obs_ret) = step_frame(
            &mut broker,
            &frame(
                adapter(g, 1, inv.invocation),
                Command::Return {
                    invocation: inv.invocation,
                    value: vec![Atom::Data],
                },
            ),
        );
        assert_eq!(rc_ret, i32::from(wire::OBS_RETURNED));
        assert_eq!(
            obs_ret,
            Observation::Returned {
                invocation: inv.invocation
            }
        );
    }

    assert_eq!(broker.frame_count(), (1 + cycles * 3) as u32);
}

#[test]
fn over_five_thousand_stream_deliver_items_succeed_on_single_mount() {
    let g = grant(2); // stream grant
    let mut broker = init_broker(g, &[post_plan()], 1_000_000);

    assert_eq!(
        step_frame(&mut broker, &enter(1)).1,
        Observation::Value { slot: 0 }
    );
    let (rc_call, obs_call) = step_frame(&mut broker, &call(g, 1, 0));
    assert_eq!(rc_call, i32::from(wire::OBS_OPENED));
    let Observation::Opened {
        call: inv,
        slot: handle_slot,
    } = obs_call
    else {
        panic!("expected Opened, got {obs_call:?}");
    };
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g, 1, inv.invocation, handle_slot, post_request())
        )
        .0,
        i32::from(wire::OBS_DISPATCH)
    );

    let items = 5_005usize;
    for item in 0..items {
        let (rc, obs) = step_frame(
            &mut broker,
            &frame(
                adapter(g, 1, inv.invocation),
                Command::Deliver {
                    invocation: inv.invocation,
                    value: vec![Atom::Data],
                },
            ),
        );
        assert_eq!(rc, i32::from(wire::OBS_DELIVERED), "item {item}");
        assert_eq!(
            obs,
            Observation::Delivered {
                invocation: inv.invocation
            }
        );
    }

    let (rc_ret, obs_ret) = step_frame(
        &mut broker,
        &frame(
            adapter(g, 1, inv.invocation),
            Command::Return {
                invocation: inv.invocation,
                value: vec![Atom::Data],
            },
        ),
    );
    assert_eq!(rc_ret, i32::from(wire::OBS_RETURNED));
    assert_eq!(
        obs_ret,
        Observation::Returned {
            invocation: inv.invocation
        }
    );
    assert_eq!(broker.frame_count(), (1 + 1 + 1 + items + 1) as u32);
}

#[test]
fn header_name_and_value_binding_rejects_swapped_or_forged_names() {
    let g = grant(1);
    let mut rules = Vec::new();
    let mut next_id = 0usize;
    rules.push(FieldRule {
        name: next_id,
        channel: wire::CHANNEL_PATH,
        max_bytes: 32,
        fixed: Some(b"items".to_vec()),
    });
    next_id += 1;
    // Fixed header: content-type: application/json
    wire::push_header_field_rules(
        &mut rules,
        &mut next_id,
        "content-type",
        64,
        Some(b"application/json"),
    );
    // Dynamic header with pinned name: x-trace-id: <dynamic>
    wire::push_header_field_rules(&mut rules, &mut next_id, "x-trace-id", 64, None);

    let plan = Plan {
        origin: 1,
        method: 1, // POST
        credentials: 0,
        request_bytes: 512,
        fields: rules,
    };

    let make_req = |h1_name: &str, h1_val: &[u8], h2_name: &str, h2_val: &[u8]| {
        let mut fields = Vec::new();
        let mut fid = 0usize;
        fields.push(Field {
            name: fid,
            channel: wire::CHANNEL_PATH,
            value: b"items".to_vec(),
        });
        fid += 1;
        wire::push_header_fields(&mut fields, &mut fid, h1_name, h1_val);
        wire::push_header_fields(&mut fields, &mut fid, h2_name, h2_val);
        Request {
            origin: 1,
            method: 1,
            credentials: 0,
            fields,
            has_body: true,
            body: b"{}".to_vec(),
        }
    };

    let mut broker = init_broker(g, &[plan], 1_000_000);
    step_frame(&mut broker, &enter(1));
    step_frame(&mut broker, &call(g, 1, 0));

    // Swapping fixed header name while keeping valid value MUST be denied!
    let swapped_fixed = make_req("x-evil", b"application/json", "x-trace-id", b"tr-1");
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, swapped_fixed)).1,
        Observation::Denied
    );

    // Swapping dynamic header name to a sensitive header (e.g. authorization) MUST be denied!
    let swapped_dynamic = make_req(
        "content-type",
        b"application/json",
        "authorization",
        b"tr-1",
    );
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, swapped_dynamic)).1,
        Observation::Denied
    );

    // Wrong fixed header value MUST be denied!
    let wrong_val = make_req("content-type", b"text/plain", "x-trace-id", b"tr-1");
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, wrong_val)).1,
        Observation::Denied
    );

    // Control byte in dynamic header value MUST be denied!
    let crlf_val = make_req(
        "content-type",
        b"application/json",
        "x-trace-id",
        b"tr-1\r\nx-injected: 1",
    );
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, crlf_val)).1,
        Observation::Denied
    );

    // Matching canonical header names & values succeed!
    let valid = make_req("content-type", b"application/json", "x-trace-id", b"tr-1");
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, valid)).0,
        i32::from(wire::OBS_DISPATCH)
    );
}

#[test]
fn query_name_and_value_binding_rejects_forged_or_swapped_param_names() {
    let g = grant(0);
    let mut rules = Vec::new();
    let mut next_id = 0usize;
    rules.push(FieldRule {
        name: next_id,
        channel: wire::CHANNEL_PATH,
        max_bytes: 32,
        fixed: Some(b"search".to_vec()),
    });
    next_id += 1;
    wire::push_query_field_rules(&mut rules, &mut next_id, "stage", 32, None);
    wire::push_query_field_rules(&mut rules, &mut next_id, "limit", 8, None);

    let plan = Plan {
        origin: wire::ORIGIN_SAME,
        method: wire::METHOD_GET,
        credentials: wire::CREDENTIALS_OMIT,
        request_bytes: 128,
        fields: rules,
    };

    let make_req = |q1_name: &str, q1_val: &[u8], q2_name: &str, q2_val: &[u8]| {
        let mut fields = Vec::new();
        let mut fid = 0usize;
        fields.push(Field {
            name: fid,
            channel: wire::CHANNEL_PATH,
            value: b"search".to_vec(),
        });
        fid += 1;
        wire::push_query_fields(&mut fields, &mut fid, q1_name, q1_val);
        wire::push_query_fields(&mut fields, &mut fid, q2_name, q2_val);
        Request {
            origin: wire::ORIGIN_SAME,
            method: wire::METHOD_GET,
            credentials: wire::CREDENTIALS_OMIT,
            fields,
            has_body: false,
            body: Vec::new(),
        }
    };

    let mut broker = init_broker(g, &[plan], 1_000_000);
    step_frame(&mut broker, &enter(1));
    step_frame(&mut broker, &call(g, 1, 0));

    // Forged query parameter name MUST be denied!
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g, 1, 0, 1, make_req("admin", b"open", "limit", b"10"))
        )
        .1,
        Observation::Denied
    );
    // Swapped parameter order MUST be denied!
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g, 1, 0, 1, make_req("limit", b"10", "stage", b"open"))
        )
        .1,
        Observation::Denied
    );
    // Case-mismatched query parameter name MUST be denied!
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g, 1, 0, 1, make_req("Stage", b"open", "limit", b"10"))
        )
        .1,
        Observation::Denied
    );
    // Oversized query parameter value MUST be denied!
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(
                g,
                1,
                0,
                1,
                make_req("stage", b"open", "limit", b"123456789")
            )
        )
        .1,
        Observation::Denied
    );
    // Control byte in query value MUST be denied!
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g, 1, 0, 1, make_req("stage", b"open\r\n", "limit", b"10"))
        )
        .1,
        Observation::Denied
    );

    // Omitted optional param uses fixed key + empty value b"" and MUST succeed!
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g, 1, 0, 1, make_req("stage", b"open", "limit", b""))
        )
        .0,
        i32::from(wire::OBS_DISPATCH)
    );

    // Fresh invocation with both query params present succeeds!
    let (_, opened) = step_frame(&mut broker, &call(g, 1, 0));
    let Observation::Opened { call: inv, slot } = opened else {
        panic!("expected Opened");
    };
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(
                g,
                1,
                inv.invocation,
                slot,
                make_req("stage", b"closed", "limit", b"25")
            )
        )
        .0,
        i32::from(wire::OBS_DISPATCH)
    );
}

#[test]
fn distinct_origin_ids_and_unissuable_local_plan_enforcement() {
    let g_remote = Grant {
        actor: 10,
        capability: 20,
        binding: 30,
        export: 40,
        plan: 0,
        kind: 0,
    };
    let g_local = Grant {
        actor: 10,
        capability: 21,
        binding: 31,
        export: 41,
        plan: 1,
        kind: 0,
    };
    let pol = Policy {
        declared: vec![g_remote, g_local],
        approved: vec![g_remote, g_local],
    };
    let remote_plan = Plan {
        origin: 2, // Distinct approved third-party origin (>= 2)
        method: wire::METHOD_GET,
        credentials: wire::CREDENTIALS_OMIT,
        request_bytes: 64,
        fields: vec![FieldRule {
            name: 0,
            channel: wire::CHANNEL_PATH,
            max_bytes: 16,
            fixed: Some(b"data".to_vec()),
        }],
    };
    let local_plan = wire::unissuable_local_plan();

    let mut broker = Broker::new();
    let init_bytes = wire::encode_init(1, 1, 1_000_000, &pol, &[remote_plan, local_plan]);
    assert_eq!(broker.init_bytes(&init_bytes), 0);

    // Both grants pass closed effect-plan check.
    let check_bytes = wire::encode_check_plan(
        8,
        &[
            Effect::Invoke {
                grant: g_remote,
                declared_slot: 0,
                approved_slot: 0,
            },
            Effect::Invoke {
                grant: g_local,
                declared_slot: 1,
                approved_slot: 1,
            },
        ],
    );
    assert_eq!(
        broker.check_plan_bytes(&check_bytes),
        wire::VERDICT_ACCEPTED
    );

    step_frame(&mut broker, &enter(1));

    // Remote grant: origin 1 (ORIGIN_SAME) and origin 3 are DENIED; origin 2 is DISPATCHED.
    let (_, opened_remote) = step_frame(&mut broker, &call(g_remote, 1, 0));
    let Observation::Opened {
        call: r_inv,
        slot: r_slot,
    } = opened_remote
    else {
        panic!("expected Opened");
    };
    let make_remote_req = |origin: usize| Request {
        origin,
        method: wire::METHOD_GET,
        credentials: wire::CREDENTIALS_OMIT,
        fields: vec![Field {
            name: 0,
            channel: wire::CHANNEL_PATH,
            value: b"data".to_vec(),
        }],
        has_body: false,
        body: Vec::new(),
    };
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g_remote, 1, r_inv.invocation, r_slot, make_remote_req(1))
        )
        .1,
        Observation::Denied
    );
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g_remote, 1, r_inv.invocation, r_slot, make_remote_req(3))
        )
        .1,
        Observation::Denied
    );
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g_remote, 1, r_inv.invocation, r_slot, make_remote_req(2))
        )
        .0,
        i32::from(wire::OBS_DISPATCH)
    );

    // Local-only grant: Call/Deliver/Return succeed, while EVERY Issue is DENIED.
    let (_, opened_local) = step_frame(
        &mut broker,
        &frame(
            actor(1),
            Command::Call {
                api: 0,
                grant: g_local,
                declared_slot: 1,
                approved_slot: 1,
                arguments: vec![Atom::Data],
            },
        ),
    );
    let Observation::Opened {
        call: l_inv,
        slot: l_slot,
    } = opened_local
    else {
        panic!("expected Opened for local-only grant");
    };
    // Even matching origin=0, method=255, credentials=255 is rejected by dispatch::check_request!
    let forged_sentinel_req = Request {
        origin: wire::ORIGIN_NONE,
        method: wire::METHOD_NONE,
        credentials: wire::CREDENTIALS_NONE,
        fields: Vec::new(),
        has_body: false,
        body: Vec::new(),
    };
    let forged_get_req = Request {
        origin: wire::ORIGIN_NONE,
        method: wire::METHOD_GET,
        credentials: wire::CREDENTIALS_OMIT,
        fields: Vec::new(),
        has_body: false,
        body: Vec::new(),
    };
    for req in [forged_sentinel_req, forged_get_req] {
        assert_eq!(
            step_frame(
                &mut broker,
                &frame(
                    adapter(g_local, 1, l_inv.invocation),
                    Command::Issue {
                        handle: l_slot,
                        invocation: l_inv.invocation,
                        declared_slot: 1,
                        approved_slot: 1,
                        request: req,
                    }
                )
            )
            .1,
            Observation::Denied
        );
    }
    // Deliver and Return still succeed cleanly on the local-only grant.
    assert_eq!(
        step_frame(
            &mut broker,
            &frame(
                adapter(g_local, 1, l_inv.invocation),
                Command::Deliver {
                    invocation: l_inv.invocation,
                    value: vec![Atom::Data],
                }
            )
        )
        .0,
        i32::from(wire::OBS_DELIVERED)
    );
    assert_eq!(
        step_frame(
            &mut broker,
            &frame(
                adapter(g_local, 1, l_inv.invocation),
                Command::Return {
                    invocation: l_inv.invocation,
                    value: vec![Atom::Data],
                }
            )
        )
        .0,
        i32::from(wire::OBS_RETURNED)
    );
}

#[test]
fn exact_request_bytes_accounting_across_path_query_header_and_body() {
    let g = grant(1);
    let mut rules = Vec::new();
    let mut next_id = 0usize;
    rules.push(FieldRule {
        name: next_id,
        channel: wire::CHANNEL_PATH,
        max_bytes: 16,
        fixed: Some(b"api".to_vec()), // 3 bytes
    });
    next_id += 1;
    wire::push_query_field_rules(&mut rules, &mut next_id, "q", 16, None); // name: 1 byte
    wire::push_header_field_rules(
        &mut rules,
        &mut next_id,
        "content-type", // name: 12 bytes
        32,
        Some(b"application/json"), // val: 16 bytes
    );
    // Exact byte sum for q="hi" (2) + body="{\"a\":1}" (7):
    // 3 + 1 + 2 + 12 + 16 + 7 = 41 bytes!
    let exact_limit = 3 + 1 + 2 + 12 + 16 + 7;
    let plan = Plan {
        origin: wire::ORIGIN_SAME,
        method: wire::METHOD_POST,
        credentials: wire::CREDENTIALS_OMIT,
        request_bytes: exact_limit,
        fields: rules,
    };

    let build_req = |q_val: &[u8], body: &[u8]| {
        let mut fields = Vec::new();
        let mut fid = 0usize;
        fields.push(Field {
            name: fid,
            channel: wire::CHANNEL_PATH,
            value: b"api".to_vec(),
        });
        fid += 1;
        wire::push_query_fields(&mut fields, &mut fid, "q", q_val);
        wire::push_header_fields(&mut fields, &mut fid, "content-type", b"application/json");
        Request {
            origin: wire::ORIGIN_SAME,
            method: wire::METHOD_POST,
            credentials: wire::CREDENTIALS_OMIT,
            fields,
            has_body: true,
            body: body.to_vec(),
        }
    };

    let mut broker = init_broker(g, &[plan], 1_000_000);
    step_frame(&mut broker, &enter(1));
    step_frame(&mut broker, &call(g, 1, 0));

    // +1 byte over exact limit (42 > 41) MUST be denied!
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g, 1, 0, 1, build_req(b"hi!", br#"{"a":1}"#))
        )
        .1,
        Observation::Denied
    );
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g, 1, 0, 1, build_req(b"hi", br#"{"a":12}"#))
        )
        .1,
        Observation::Denied
    );
    // Exactly equal to limit (41 == 41) MUST be admitted!
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g, 1, 0, 1, build_req(b"hi", br#"{"a":1}"#))
        )
        .0,
        i32::from(wire::OBS_DISPATCH)
    );
}

#[test]
fn optional_query_presence_tags_distinct_and_control_bytes_rejected() {
    assert_eq!(wire::encode_optional_query_value(None), b"-");
    assert_eq!(wire::encode_optional_query_value(Some(b"")), b"=");
    assert_eq!(wire::encode_optional_query_value(Some(b"abc")), b"=abc");

    let g = grant(0);
    let mut rules = Vec::new();
    let mut next_id = 0usize;
    wire::push_query_field_rules(&mut rules, &mut next_id, "stage", 16, None);
    wire::push_optional_query_field_rules(&mut rules, &mut next_id, "cursor", 16);
    assert_eq!(rules[3].max_bytes, 17);

    let plan = Plan {
        origin: wire::ORIGIN_SAME,
        method: wire::METHOD_GET,
        credentials: wire::CREDENTIALS_OMIT,
        request_bytes: 128,
        fields: rules,
    };

    let build_opt_req = |stage: &[u8], cursor: Option<&[u8]>| {
        let mut fields = Vec::new();
        let mut fid = 0usize;
        wire::push_query_fields(&mut fields, &mut fid, "stage", stage);
        wire::push_optional_query_fields(&mut fields, &mut fid, "cursor", cursor);
        Request {
            origin: wire::ORIGIN_SAME,
            method: wire::METHOD_GET,
            credentials: wire::CREDENTIALS_OMIT,
            fields,
            has_body: false,
            body: Vec::new(),
        }
    };

    let mut broker = init_broker(g, &[plan], 1_000_000);
    step_frame(&mut broker, &enter(1));

    // Control-byte prefixes (0x00 / 0x01) are rejected by verified field_bytes (b >= 32 && b != 127).
    let (_, opened0) = step_frame(&mut broker, &call(g, 1, 0));
    let Observation::Opened {
        call: inv0,
        slot: slot0,
    } = opened0
    else {
        panic!("expected Opened");
    };
    for bad_cursor in [&[0x00u8][..], &[0x01u8, b'a'][..]] {
        let mut fields = Vec::new();
        let mut fid = 0usize;
        wire::push_query_fields(&mut fields, &mut fid, "stage", b"open");
        wire::push_query_fields(&mut fields, &mut fid, "cursor", bad_cursor);
        let bad_req = Request {
            origin: wire::ORIGIN_SAME,
            method: wire::METHOD_GET,
            credentials: wire::CREDENTIALS_OMIT,
            fields,
            has_body: false,
            body: Vec::new(),
        };
        assert_eq!(
            step_frame(
                &mut broker,
                &issue_req(g, 1, inv0.invocation, slot0, bad_req)
            )
            .1,
            Observation::Denied
        );
    }

    // Oversized optional value (17 raw bytes -> 18 encoded bytes > 17) is denied.
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(
                g,
                1,
                inv0.invocation,
                slot0,
                build_opt_req(b"open", Some(&[b'x'; 17]))
            )
        )
        .1,
        Observation::Denied
    );

    // 1. Required present-empty (`""`) + optional absent (`None` -> `b"-"`) admitted!
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(g, 1, inv0.invocation, slot0, build_opt_req(b"", None))
        )
        .0,
        i32::from(wire::OBS_DISPATCH)
    );

    // 2. Optional present-empty (`Some(b"")` -> `b"="`) admitted on fresh invocation!
    let (_, opened1) = step_frame(&mut broker, &call(g, 1, 0));
    let Observation::Opened {
        call: inv1,
        slot: slot1,
    } = opened1
    else {
        panic!("expected Opened");
    };
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(
                g,
                1,
                inv1.invocation,
                slot1,
                build_opt_req(b"open", Some(b""))
            )
        )
        .0,
        i32::from(wire::OBS_DISPATCH)
    );

    // 3. Optional value at exact max_value_bytes (16 raw -> 17 encoded) admitted!
    let (_, opened2) = step_frame(&mut broker, &call(g, 1, 0));
    let Observation::Opened {
        call: inv2,
        slot: slot2,
    } = opened2
    else {
        panic!("expected Opened");
    };
    assert_eq!(
        step_frame(
            &mut broker,
            &issue_req(
                g,
                1,
                inv2.invocation,
                slot2,
                build_opt_req(b"open", Some(&[b'x'; 16]))
            )
        )
        .0,
        i32::from(wire::OBS_DISPATCH)
    );
}

#[cfg(target_pointer_width = "64")]
#[test]
fn wire_try_encode_rejects_u32_overflow_instead_of_saturating() {
    let overflow = (u32::MAX as usize) + 1;
    let g = grant(0);
    let mut bad_g = g;
    bad_g.binding = overflow;

    assert_eq!(
        wire::try_encode_init(overflow, 1, 100, &policy(g), &[get_plan()]),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(
        wire::try_encode_init(1, 1, 100, &policy(bad_g), &[get_plan()]),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );

    let mut frame_buf = vec![0x55];
    let bad_frame = Frame {
        caller: Owner::Actor {
            actor: overflow,
            instance: 1,
            generation: 1,
        },
        command: Command::Enter,
    };
    assert_eq!(
        wire::try_encode_frame(&mut frame_buf, &bad_frame),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(
        frame_buf,
        vec![0x55],
        "failed frame encoding must roll back partial bytes"
    );

    let bad_req = Request {
        origin: overflow,
        method: wire::METHOD_GET,
        credentials: wire::CREDENTIALS_OMIT,
        fields: Vec::new(),
        has_body: false,
        body: Vec::new(),
    };
    let inv = Invocation {
        grant: g,
        instance: 1,
        generation: 1,
        invocation: 1,
        created_step: 1,
        live: true,
        issued: false,
    };
    assert_eq!(
        wire::try_encode_admit_dispatch(
            inv,
            Current {
                instance: 1,
                generation: 1,
                alive: true,
            },
            Lookup {
                declared_slot: 0,
                approved_slot: 0,
            },
            100,
            &bad_req,
        ),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
}

#[test]
fn fm04_broker_rejects_channel_three_and_path_query_fragment_space_delimiters() {
    let g = grant(0);
    // Plan attempting to allow channel 3 is never admitted.
    let mut bad_plan = get_plan();
    bad_plan.fields[0].channel = 3;
    let mut broker = init_broker(g, &[bad_plan], 1_000_000);
    step_frame(&mut broker, &enter(1));
    step_frame(&mut broker, &call(g, 1, 0));
    let mut req = get_request();
    req.fields[0].channel = 3;
    assert_eq!(
        step_frame(&mut broker, &issue_req(g, 1, 0, 1, req)).1,
        Observation::Denied
    );

    // Path segment delimiters `?`, `#`, and space are rejected through broker_step.
    let mut broker2 = init_broker(g, &[get_plan()], 1_000_000);
    step_frame(&mut broker2, &enter(1));
    step_frame(&mut broker2, &call(g, 1, 0));
    for bad in [&b"a?x=1"[..], &b"a#frag"[..], &b"a b"[..]] {
        let mut r = get_request();
        r.fields[0].value = bad.to_vec();
        assert_eq!(
            step_frame(&mut broker2, &issue_req(g, 1, 0, 1, r)).1,
            Observation::Denied,
            "expected broker denial for path segment {bad:?}"
        );
    }
}

#[test]
fn fm04_broker_query_only_mode_blocks_mutations_and_streams() {
    let g_query = grant(0);
    let g_mut = Grant {
        export: 41,
        kind: 1,
        ..g_query
    };
    let g_stream = Grant {
        export: 42,
        kind: 2,
        ..g_query
    };
    let pol = Policy {
        declared: vec![g_query, g_mut, g_stream],
        approved: vec![g_query, g_mut, g_stream],
    };
    let init = wire::encode_init(1, 1, 1_000_000, &pol, &[get_plan()]);
    let mut broker = Broker::new();
    assert_eq!(broker.init_bytes_with_mode(&init, true), 0);
    step_frame(&mut broker, &enter(1));

    for (idx, g) in [g_query, g_mut, g_stream].into_iter().enumerate() {
        let (_, opened) = step_frame(
            &mut broker,
            &frame(
                actor(1),
                Command::Call {
                    api: 0,
                    grant: g,
                    declared_slot: idx,
                    approved_slot: idx,
                    arguments: vec![Atom::Data],
                },
            ),
        );
        let Observation::Opened { call: inv, slot } = opened else {
            panic!("expected Opened");
        };
        let (_, obs) = step_frame(
            &mut broker,
            &frame(
                adapter(g, 1, inv.invocation),
                Command::Issue {
                    handle: slot,
                    invocation: inv.invocation,
                    declared_slot: idx,
                    approved_slot: idx,
                    request: get_request(),
                },
            ),
        );
        if g.kind == 0 {
            assert!(matches!(obs, Observation::Dispatch { .. }));
        } else {
            assert_eq!(obs, Observation::Denied);
        }
    }
}

fn trace_observations(broker: &Broker, expected: u32) -> Vec<Observation> {
    let mut dec = wire::Decoder::new(broker.output());
    assert!(dec.read_bool().unwrap());
    assert_eq!(dec.read_u32().unwrap(), expected);
    let out = (0..expected)
        .map(|_| dec.read_observation().unwrap())
        .collect();
    dec.finish().unwrap();
    out
}

#[test]
fn fm04_broker_execute_trace_respects_query_only_mode() {
    for kind in 0..=2u8 {
        let g = grant(kind);
        let init = wire::encode_init(1, 1, 1_000_000, &policy(g), &[post_plan()]);
        let trace = wire::encode_execute_trace(
            1_000_000,
            &[
                enter(1),
                call(g, 1, 0),
                issue_req(g, 1, 0, 1, post_request()),
            ],
        );

        // Default (non-SSR) session: every kind dispatches through the batch trace.
        let mut open = Broker::new();
        assert_eq!(open.init_bytes(&init), 0);
        assert_eq!(open.execute_trace_bytes(&trace), 3);
        let open_obs = trace_observations(&open, 3);
        assert!(matches!(open_obs[2], Observation::Dispatch { .. }));

        // SSR query_only session: the batch trace must not bypass the mode.
        let mut ssr = Broker::new();
        assert_eq!(ssr.init_bytes_with_mode(&init, true), 0);
        assert_eq!(ssr.execute_trace_bytes(&trace), 3);
        let ssr_obs = trace_observations(&ssr, 3);
        assert_eq!(ssr_obs[..2], open_obs[..2]);
        if kind == 0 {
            assert_eq!(ssr_obs, open_obs);
        } else {
            assert_eq!(ssr_obs[2], Observation::Denied);
        }
        for obs in &ssr_obs {
            if let Observation::Dispatch { call, .. } = obs {
                assert_eq!(call.grant.kind, 0);
            }
        }
    }
}

#[test]
fn fm05_wire_try_encoders_reject_over_limit_vectors_and_bytes_with_rollback() {
    let over_vec = wire::MAX_VEC_LEN + 1;
    let over_bytes = wire::MAX_INPUT_BYTES + 1;
    let sentinel = vec![0xA5u8];
    let g = grant(0);

    // 4,097 capture sources rejected with rollback.
    let mut out = sentinel.clone();
    let bad_capture = frame(
        actor(1),
        Command::Capture {
            sources: vec![0; over_vec],
        },
    );
    assert_eq!(
        wire::try_encode_frame(&mut out, &bad_capture),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    // 4,097 atoms rejected in try_encode_atoms, try_encode_check_data, and Call/Return/Deliver frames.
    assert_eq!(
        wire::try_encode_atoms(&mut out, &vec![Atom::Data; over_vec]),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);
    assert_eq!(
        wire::try_encode_check_data(100, &vec![Atom::Data; over_vec]),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    let bad_call = frame(
        actor(1),
        Command::Call {
            api: 0,
            grant: g,
            declared_slot: 0,
            approved_slot: 0,
            arguments: vec![Atom::Data; over_vec],
        },
    );
    assert_eq!(
        wire::try_encode_frame(&mut out, &bad_call),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    // 4,097 request fields rejected in try_encode_request, try_encode_admit_dispatch, and Issue frame.
    let bad_req = Request {
        origin: wire::ORIGIN_SAME,
        method: wire::METHOD_GET,
        credentials: wire::CREDENTIALS_OMIT,
        fields: (0..over_vec)
            .map(|_| Field {
                name: 0,
                channel: wire::CHANNEL_QUERY,
                value: b"x".to_vec(),
            })
            .collect(),
        has_body: false,
        body: Vec::new(),
    };
    assert_eq!(
        wire::try_encode_request(&mut out, &bad_req),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);
    assert_eq!(
        wire::try_encode_frame(&mut out, &issue_req(g, 1, 0, 1, bad_req)),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    // 4,097 plan rules rejected in try_encode_plan and try_encode_init.
    let bad_plan = Plan {
        origin: wire::ORIGIN_SAME,
        method: wire::METHOD_GET,
        credentials: wire::CREDENTIALS_OMIT,
        request_bytes: 64,
        fields: (0..over_vec)
            .map(|_| FieldRule {
                name: 0,
                channel: wire::CHANNEL_QUERY,
                max_bytes: 8,
                fixed: None,
            })
            .collect(),
    };
    assert_eq!(
        wire::try_encode_plan(&mut out, &bad_plan),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);
    assert_eq!(
        wire::try_encode_init(1, 1, 100, &policy(g), &[bad_plan]),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );

    // > MAX_INPUT_BYTES rejected in field, field rule, request body, and Issue frame.
    let big = vec![b'x'; over_bytes];
    let big_field = Field {
        name: 0,
        channel: wire::CHANNEL_QUERY,
        value: big.clone(),
    };
    assert_eq!(
        wire::try_encode_field(&mut out, &big_field),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let big_rule = FieldRule {
        name: 0,
        channel: wire::CHANNEL_QUERY,
        max_bytes: over_bytes,
        fixed: Some(big.clone()),
    };
    assert_eq!(
        wire::try_encode_field_rule(&mut out, &big_rule),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let big_body_req = Request {
        origin: wire::ORIGIN_SAME,
        method: wire::METHOD_POST,
        credentials: wire::CREDENTIALS_OMIT,
        fields: Vec::new(),
        has_body: true,
        body: big,
    };
    assert_eq!(
        wire::try_encode_request(&mut out, &big_body_req),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    // Wrapper-level vector counts (policy, init plans, check_plan effects, execute_trace frames).
    let bad_declared_policy = Policy {
        declared: vec![g; over_vec],
        approved: Vec::new(),
    };
    assert_eq!(
        wire::try_encode_policy(&mut out, &bad_declared_policy),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let bad_approved_policy = Policy {
        declared: Vec::new(),
        approved: vec![g; over_vec],
    };
    assert_eq!(
        wire::try_encode_policy(&mut out, &bad_approved_policy),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(out, sentinel);

    let many_plans: Vec<Plan> = (0..over_vec).map(|_| get_plan()).collect();
    assert_eq!(
        wire::try_encode_init(1, 1, 100, &policy(g), &many_plans),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(
        wire::try_encode_check_plan(100, &vec![Effect::Pure; over_vec]),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    let many_frames: Vec<Frame> = (0..over_vec).map(|_| enter(1)).collect();
    assert_eq!(
        wire::try_encode_execute_trace(100, &many_frames),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );

    // Exact MAX_VEC_LEN capture frame encodes and decodes cleanly.
    let mut ok_buf = Vec::new();
    let ok_capture = frame(
        actor(1),
        Command::Capture {
            sources: vec![0; wire::MAX_VEC_LEN],
        },
    );
    assert_eq!(wire::try_encode_frame(&mut ok_buf, &ok_capture), Ok(()));
    assert!(wire::decode_frame(&ok_buf).is_ok());
}

// ===========================================================================
// Unified Verified Broker WASM Tests (`actor-broker-checked`: FM-06..08, AI-02..06)
// ===========================================================================

fn ffi_call_with_bytes(data: &[u8], f: extern "C" fn(u32) -> i32) -> (i32, Vec<u8>) {
    let len = u32::try_from(data.len()).unwrap();
    let ptr = broker_input_ptr(len);
    if !data.is_empty() {
        assert_ne!(ptr, 0);
        // SAFETY: `broker_input_ptr(len)` reserves at least `len` writable bytes in the
        // global broker input buffer while the caller holds `FFI_LOCK`.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
        }
    }
    let rc = f(len);
    let out_len = broker_output_len() as usize;
    let out_ptr = broker_output_ptr();
    let out = if out_len == 0 {
        Vec::new()
    } else {
        // SAFETY: `broker_output_ptr()` points to `broker_output_len()` valid output bytes
        // while the caller holds `FFI_LOCK`.
        unsafe { std::slice::from_raw_parts(out_ptr as *const u8, out_len).to_vec() }
    };
    (rc, out)
}

fn hex64(ch: u8) -> Vec<u8> {
    vec![ch; 64]
}

fn sample_neutral_rule(
    status: u16,
    verdict: NeutralVerdict,
    comp_tag: CompletionTag,
    variant: Option<&[u8]>,
    code: &[u8],
) -> NeutralRule {
    NeutralRule {
        status,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: vec![HeaderMatch {
            name: b"content-type".to_vec(),
            value: b"application/json".to_vec(),
        }],
        verdict,
        completion: CompletionSpec {
            tag: comp_tag,
            has_variant: variant.is_some(),
            variant: variant.map(<[u8]>::to_vec).unwrap_or_default(),
            code: code.to_vec(),
        },
    }
}

fn sample_observed_resp(status: u16) -> ObservedResponse {
    ObservedResponse {
        status,
        has_body_hash: false,
        body_hash: Vec::new(),
        headers: vec![HeaderMatch {
            name: b"content-type".to_vec(),
            value: b"application/json".to_vec(),
        }],
    }
}

#[test]
fn unified_fm06_neutral_response_and_mutation_settlement_via_c_abi() {
    let _guard = FFI_LOCK.lock().unwrap();
    assert_eq!(broker_abi_version(), 1);

    let rules = vec![
        sample_neutral_rule(
            200,
            NeutralVerdict::Applied,
            CompletionTag::Ok,
            Some(b"Created"),
            b"",
        ),
        sample_neutral_rule(
            409,
            NeutralVerdict::NotApplied,
            CompletionTag::Failed,
            None,
            b"conflict",
        ),
        sample_neutral_rule(
            503,
            NeutralVerdict::Indeterminate,
            CompletionTag::Failed,
            None,
            b"unavailable",
        ),
    ];

    // 1. Unique match Applied + matching Ok variant -> EVAL_MATCHED, SETTLED_OK.
    let ok_input = unified::EvaluateNeutralResponseInput {
        rules: rules.clone(),
        resp: sample_observed_resp(200),
        completion: ObservedCompletion {
            present: true,
            tag: CompletionTag::Ok,
            variant_or_code: b"Created".to_vec(),
        },
        op_kind: OpKind::Mutation,
        dispatched: true,
        transport_err: TransportError::None,
        has_failure_code: false,
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_evaluate_neutral_response(&ok_input),
        broker_evaluate_neutral_response,
    );
    assert_eq!(rc, i32::from(unified::EVAL_MATCHED));
    let decoded = unified::decode_neutral_response_output(&out).unwrap();
    assert_eq!(decoded.eval_tag, unified::EVAL_MATCHED);
    assert_eq!(decoded.rule_index_or_count, 0);
    assert_eq!(decoded.verdict, unified::VERDICT_APPLIED);
    assert_eq!(decoded.settled_outcome, unified::SETTLED_OK);

    // 2. NotApplied + matching failure code -> EVAL_MATCHED, SETTLED_FAILED.
    let refused_input = unified::EvaluateNeutralResponseInput {
        rules: rules.clone(),
        resp: sample_observed_resp(409),
        completion: ObservedCompletion {
            present: true,
            tag: CompletionTag::Failed,
            variant_or_code: b"conflict".to_vec(),
        },
        op_kind: OpKind::Mutation,
        dispatched: true,
        transport_err: TransportError::None,
        has_failure_code: true,
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_evaluate_neutral_response(&refused_input),
        broker_evaluate_neutral_response,
    );
    assert_eq!(rc, i32::from(unified::EVAL_MATCHED));
    let decoded = unified::decode_neutral_response_output(&out).unwrap();
    assert_eq!(decoded.rule_index_or_count, 1);
    assert_eq!(decoded.verdict, unified::VERDICT_NOT_APPLIED);
    assert_eq!(decoded.settled_outcome, unified::SETTLED_FAILED);

    // 3. Dispatched mutation + NotApplied WITHOUT failure code -> SETTLED_UNKNOWN.
    let mut codeless_mut = refused_input.clone();
    codeless_mut.has_failure_code = false;
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_evaluate_neutral_response(&codeless_mut),
        broker_evaluate_neutral_response,
    );
    assert_eq!(rc, i32::from(unified::EVAL_MATCHED));
    let decoded = unified::decode_neutral_response_output(&out).unwrap();
    assert_eq!(decoded.settled_outcome, unified::SETTLED_UNKNOWN);

    // 4. Dispatched mutation + Indeterminate rule -> EVAL_INDETERMINATE, SETTLED_UNKNOWN;
    //    Query + Indeterminate rule -> EVAL_INDETERMINATE, SETTLED_FAILED.
    let indet_mut = unified::EvaluateNeutralResponseInput {
        rules: rules.clone(),
        resp: sample_observed_resp(503),
        completion: ObservedCompletion {
            present: true,
            tag: CompletionTag::Failed,
            variant_or_code: b"unavailable".to_vec(),
        },
        op_kind: OpKind::Mutation,
        dispatched: true,
        transport_err: TransportError::None,
        has_failure_code: true,
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_evaluate_neutral_response(&indet_mut),
        broker_evaluate_neutral_response,
    );
    assert_eq!(rc, i32::from(unified::EVAL_INDETERMINATE));
    let decoded = unified::decode_neutral_response_output(&out).unwrap();
    assert_eq!(decoded.rule_index_or_count, 2);
    assert_eq!(decoded.verdict, unified::VERDICT_INDETERMINATE);
    assert_eq!(decoded.settled_outcome, unified::SETTLED_UNKNOWN);

    let mut indet_query = indet_mut;
    indet_query.op_kind = OpKind::Query;
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_evaluate_neutral_response(&indet_query),
        broker_evaluate_neutral_response,
    );
    assert_eq!(rc, i32::from(unified::EVAL_INDETERMINATE));
    assert_eq!(
        unified::decode_neutral_response_output(&out)
            .unwrap()
            .settled_outcome,
        unified::SETTLED_FAILED
    );

    // 5. Applied + Failed (both rule spec and observed completion) -> EVAL_PROTOCOL_ERROR + SETTLED_UNKNOWN.
    let bad_applied_rule = unified::EvaluateNeutralResponseInput {
        rules: vec![sample_neutral_rule(
            200,
            NeutralVerdict::Applied,
            CompletionTag::Failed,
            None,
            b"denied",
        )],
        resp: sample_observed_resp(200),
        completion: ObservedCompletion {
            present: false,
            tag: CompletionTag::Ok,
            variant_or_code: Vec::new(),
        },
        op_kind: OpKind::Mutation,
        dispatched: true,
        transport_err: TransportError::None,
        has_failure_code: true,
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_evaluate_neutral_response(&bad_applied_rule),
        broker_evaluate_neutral_response,
    );
    assert_eq!(rc, i32::from(unified::EVAL_PROTOCOL_ERROR));
    let decoded = unified::decode_neutral_response_output(&out).unwrap();
    assert_eq!(decoded.rule_index_or_count, 1);
    assert_eq!(decoded.verdict, unified::VERDICT_NONE);
    assert_eq!(decoded.settled_outcome, unified::SETTLED_UNKNOWN);

    // 6. Zero matches (status 418) and ambiguous 2 matches -> EVAL_PROTOCOL_ERROR + SETTLED_UNKNOWN.
    let mut zero_match = ok_input.clone();
    zero_match.resp = sample_observed_resp(418);
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_evaluate_neutral_response(&zero_match),
        broker_evaluate_neutral_response,
    );
    assert_eq!(rc, i32::from(unified::EVAL_PROTOCOL_ERROR));
    let decoded = unified::decode_neutral_response_output(&out).unwrap();
    assert_eq!(decoded.rule_index_or_count, 0);
    assert_eq!(decoded.settled_outcome, unified::SETTLED_UNKNOWN);

    let mut ambiguous = ok_input.clone();
    ambiguous.rules.push(rules[0].clone());
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_evaluate_neutral_response(&ambiguous),
        broker_evaluate_neutral_response,
    );
    assert_eq!(rc, i32::from(unified::EVAL_PROTOCOL_ERROR));
    let decoded = unified::decode_neutral_response_output(&out).unwrap();
    assert_eq!(decoded.rule_index_or_count, 2);
    assert_eq!(decoded.settled_outcome, unified::SETTLED_UNKNOWN);

    // 7. TransportError on dispatched mutation forces SETTLED_UNKNOWN even with matched Applied rule.
    for terr in [
        TransportError::Timeout,
        TransportError::Network,
        TransportError::Budget,
        TransportError::Protocol,
        TransportError::Codeless,
    ] {
        let mut with_err = ok_input.clone();
        with_err.transport_err = terr;
        let (rc, out) = ffi_call_with_bytes(
            &unified::encode_evaluate_neutral_response(&with_err),
            broker_evaluate_neutral_response,
        );
        assert_eq!(rc, i32::from(unified::EVAL_MATCHED));
        assert_eq!(
            unified::decode_neutral_response_output(&out)
                .unwrap()
                .settled_outcome,
            unified::SETTLED_UNKNOWN
        );
    }

    // 8. Body hash match and mismatch.
    let mut hashed_rule = rules[0].clone();
    hashed_rule.has_body_hash = true;
    hashed_rule.body_hash = hex64(b'a');
    let mut hashed_input = ok_input;
    hashed_input.rules = vec![hashed_rule];
    hashed_input.resp.has_body_hash = true;
    hashed_input.resp.body_hash = hex64(b'a');
    let (rc, _) = ffi_call_with_bytes(
        &unified::encode_evaluate_neutral_response(&hashed_input),
        broker_evaluate_neutral_response,
    );
    assert_eq!(rc, i32::from(unified::EVAL_MATCHED));

    hashed_input.resp.body_hash = hex64(b'b');
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_evaluate_neutral_response(&hashed_input),
        broker_evaluate_neutral_response,
    );
    assert_eq!(rc, i32::from(unified::EVAL_PROTOCOL_ERROR));
    assert_eq!(
        unified::decode_neutral_response_output(&out)
            .unwrap()
            .rule_index_or_count,
        0
    );
}

#[test]
fn unified_fm07_credentials_validation_and_value_oblivious_non_leakage() {
    let _guard = FFI_LOCK.lock().unwrap();

    let base_valid = || unified::ValidateCredentialsInput {
        origin_matches_dest: true,
        is_canonical_https_or_loopback: true,
        plan_digest: hex64(b'f'),
        declared: vec![DeclaredCredHeader {
            name: b"authorization".to_vec(),
            max_bytes: 64,
        }],
        existing_header_names: vec![b"content-type".to_vec()],
        check_injection: true,
        supplied: vec![SuppliedCredHeader {
            name: b"authorization".to_vec(),
            value: b"Bearer secret-token-AAAA".to_vec(),
        }],
        base_request_bytes: 100,
        max_request_bytes: 256,
        unbounded_complete_neutral: false,
    };

    // Valid injection: returns 1 and exact injected bytes (13 + 24 = 37).
    let input_a = base_valid();
    let (rc_a, out_a) = ffi_call_with_bytes(
        &unified::encode_validate_credentials(&input_a),
        broker_validate_credentials,
    );
    assert_eq!(rc_a, 1);
    let dec_a = unified::decode_validate_credentials_output(&out_a).unwrap();
    assert!(dec_a.ok);
    assert_eq!(dec_a.code_or_total_bytes, 37);

    // Value-oblivious non-leakage: different secret of same length yields identical output bytes.
    let mut input_b = base_valid();
    input_b.supplied[0].value = b"Bearer ZZZZ-999999-XXXX!".to_vec();
    assert_eq!(
        input_a.supplied[0].value.len(),
        input_b.supplied[0].value.len()
    );
    let (rc_b, out_b) = ffi_call_with_bytes(
        &unified::encode_validate_credentials(&input_b),
        broker_validate_credentials,
    );
    assert_eq!(rc_b, rc_a);
    assert_eq!(out_b, out_a);
    assert_eq!(out_b.len(), 5);

    // Prevalidation-only mode (`check_injection = false`) succeeds with 0 bytes.
    let mut pre_only = base_valid();
    pre_only.check_injection = false;
    pre_only.supplied.clear();
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_validate_credentials(&pre_only),
        broker_validate_credentials,
    );
    assert_eq!(rc, 1);
    assert_eq!(
        unified::decode_validate_credentials_output(&out).unwrap(),
        unified::ValidateCredentialsOutput {
            ok: true,
            code_or_total_bytes: 0,
        }
    );

    // Every single CredError code maps cleanly and NEVER leaks credential bytes into output.
    let error_cases: Vec<(unified::ValidateCredentialsInput, u32)> = vec![
        (
            {
                let mut x = base_valid();
                x.origin_matches_dest = false;
                x
            },
            unified::CRED_ERR_ORIGIN_MISMATCH,
        ),
        (
            {
                let mut x = base_valid();
                x.is_canonical_https_or_loopback = false;
                x
            },
            unified::CRED_ERR_NON_CANONICAL_TRANSPORT,
        ),
        (
            {
                let mut x = base_valid();
                x.plan_digest = b"UPPERCASE_NOT_HEX64".to_vec();
                x
            },
            unified::CRED_ERR_INVALID_PLAN_DIGEST,
        ),
        (
            {
                let mut x = base_valid();
                x.declared[0].name = b"Authorization".to_vec(); // uppercase forbidden
                x
            },
            unified::CRED_ERR_INVALID_HEADER_NAME,
        ),
        (
            {
                let mut x = base_valid();
                x.declared.push(x.declared[0].clone());
                x
            },
            unified::CRED_ERR_DUPLICATE_HEADER,
        ),
        (
            {
                let mut x = base_valid();
                x.supplied.push(SuppliedCredHeader {
                    name: b"x-extra".to_vec(),
                    value: b"secret-extra".to_vec(),
                });
                x
            },
            unified::CRED_ERR_UNDECLARED_HEADER,
        ),
        (
            {
                let mut x = base_valid();
                x.existing_header_names.push(b"Authorization".to_vec()); // case-insensitive conflict
                x
            },
            unified::CRED_ERR_HEADER_CONFLICT,
        ),
        (
            {
                let mut x = base_valid();
                x.supplied[0].value = b"Bearer secret\r\nX-Injected: 1".to_vec();
                x
            },
            unified::CRED_ERR_INVALID_HEADER_VALUE,
        ),
        (
            {
                let mut x = base_valid();
                x.declared[0].max_bytes = 8;
                x
            },
            unified::CRED_ERR_HEADER_BUDGET_EXCEEDED,
        ),
        (
            {
                let mut x = base_valid();
                x.supplied.clear();
                x
            },
            unified::CRED_ERR_MISSING_REQUIRED,
        ),
        (
            {
                let mut x = base_valid();
                x.max_request_bytes = 120;
                x
            },
            unified::CRED_ERR_REQUEST_BUDGET_EXCEEDED,
        ),
    ];
    for (case, expected_code) in error_cases {
        let (rc, out) = ffi_call_with_bytes(
            &unified::encode_validate_credentials(&case),
            broker_validate_credentials,
        );
        assert_eq!(rc, 0, "expected rejection for code {expected_code}");
        assert_eq!(
            out.len(),
            5,
            "output must be fixed 5-byte numeric code only"
        );
        assert!(
            !out.windows(6).any(|w| w == b"secret" || w == b"Bearer"),
            "credential bytes must never appear in output"
        );
        let parsed = unified::decode_validate_credentials_output(&out).unwrap();
        assert!(!parsed.ok);
        assert_eq!(parsed.code_or_total_bytes, expected_code);
    }

    // `unbounded_complete_neutral = true` permits request exceeding `max_request_bytes`.
    let mut unbounded = base_valid();
    unbounded.max_request_bytes = 120;
    unbounded.unbounded_complete_neutral = true;
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_validate_credentials(&unbounded),
        broker_validate_credentials,
    );
    assert_eq!(rc, 1);
    assert_eq!(
        unified::decode_validate_credentials_output(&out)
            .unwrap()
            .code_or_total_bytes,
        37
    );
}

#[test]
fn unified_ai02_ai03_ai06_fm08_exports_via_c_abi() {
    let _guard = FFI_LOCK.lock().unwrap();

    // --- AI-02: broker_admit_host_op ---
    let grant_ok = HostOpGrant {
        actor_id: 2,
        op_kind: 5,
        target_id: 9,
    };
    let host_ok = unified::AdmitHostOpInput {
        policy: HostOpPolicy {
            declared: vec![grant_ok],
            approved: vec![grant_ok],
        },
        actor_live: true,
        grant: grant_ok,
        declared_slot: 0,
        approved_slot: 0,
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_admit_host_op(&host_ok),
        broker_admit_host_op,
    );
    assert_eq!((rc, out), (1, vec![1]));

    let host_dead = unified::AdmitHostOpInput {
        policy: HostOpPolicy {
            declared: vec![grant_ok],
            approved: vec![grant_ok],
        },
        actor_live: false,
        grant: grant_ok,
        declared_slot: 0,
        approved_slot: 0,
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_admit_host_op(&host_dead),
            broker_admit_host_op
        ),
        (0, vec![0])
    );

    let host_wrong_actor = unified::AdmitHostOpInput {
        policy: HostOpPolicy {
            declared: vec![grant_ok],
            approved: vec![grant_ok],
        },
        actor_live: true,
        grant: HostOpGrant {
            actor_id: 3,
            ..grant_ok
        },
        declared_slot: 0,
        approved_slot: 0,
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_admit_host_op(&host_wrong_actor),
            broker_admit_host_op
        ),
        (0, vec![0])
    );

    // --- AI-03: broker_validate_slot_table ---
    let valid_slots = vec![
        SlotEntry {
            slot_id: 10,
            actor_idx: 0,
            parent_slot: None,
        },
        SlotEntry {
            slot_id: 20,
            actor_idx: 1,
            parent_slot: Some(99), // undeclared external layout parent is valid
        },
    ];
    let slot_ok = unified::ValidateSlotTableInput {
        actor_count: 2,
        slots: valid_slots.clone(),
        nested_pairs: vec![(10, 99)],
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_validate_slot_table(&slot_ok),
            broker_validate_slot_table
        ),
        (1, vec![1])
    );

    // Duplicate slot_id rejected.
    let mut dup_slot = slot_ok.clone();
    dup_slot.slots[1].slot_id = 10;
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_validate_slot_table(&dup_slot),
            broker_validate_slot_table
        ),
        (0, vec![0])
    );

    // Cross-actor nested parent_slot rejected.
    let mut nested_parent = slot_ok.clone();
    nested_parent.slots[1].parent_slot = Some(10);
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_validate_slot_table(&nested_parent),
            broker_validate_slot_table
        ),
        (0, vec![0])
    );

    // Declared nested pair rejected.
    let mut nested_pair = slot_ok;
    nested_pair.nested_pairs = vec![(10, 20)];
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_validate_slot_table(&nested_pair),
            broker_validate_slot_table
        ),
        (0, vec![0])
    );

    // --- AI-03: broker_admit_dom_op ---
    let nodes = vec![
        NodeOwnership {
            node_id: 100,
            slot_id: 10,
            actor_idx: 0,
        },
        NodeOwnership {
            node_id: 200,
            slot_id: 20,
            actor_idx: 1,
        },
    ];
    for op in [
        DomOpKind::Patch,
        DomOpKind::Focus,
        DomOpKind::ScrollTo,
        DomOpKind::DragDrop,
        DomOpKind::Popover,
    ] {
        let dom_ok = unified::AdmitDomOpInput {
            slots: valid_slots.clone(),
            nodes: nodes.clone(),
            acting_actor: 0,
            actor_live: true,
            op,
            target_node_id: 100,
            target_node_slot: 0,
            owner_slot_idx: 0,
        };
        assert_eq!(
            ffi_call_with_bytes(&unified::encode_admit_dom_op(&dom_ok), broker_admit_dom_op),
            (1, vec![1])
        );
    }
    // Dead actor denied.
    let dom_dead = unified::AdmitDomOpInput {
        slots: valid_slots.clone(),
        nodes: nodes.clone(),
        acting_actor: 0,
        actor_live: false,
        op: DomOpKind::Patch,
        target_node_id: 100,
        target_node_slot: 0,
        owner_slot_idx: 0,
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_admit_dom_op(&dom_dead),
            broker_admit_dom_op
        ),
        (0, vec![0])
    );
    // Mismatched target_node_id denied even when slot is owned by acting_actor.
    let dom_bad_id = unified::AdmitDomOpInput {
        slots: valid_slots.clone(),
        nodes: nodes.clone(),
        acting_actor: 0,
        actor_live: true,
        op: DomOpKind::Patch,
        target_node_id: 999,
        target_node_slot: 0,
        owner_slot_idx: 0,
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_admit_dom_op(&dom_bad_id),
            broker_admit_dom_op
        ),
        (0, vec![0])
    );
    // Cross-actor DOM mutation denied.
    let dom_cross = unified::AdmitDomOpInput {
        slots: valid_slots,
        nodes,
        acting_actor: 0,
        actor_live: true,
        op: DomOpKind::Focus,
        target_node_id: 200,
        target_node_slot: 1,
        owner_slot_idx: 1,
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_admit_dom_op(&dom_cross),
            broker_admit_dom_op
        ),
        (0, vec![0])
    );

    // --- AI-06: broker_check_relay_coverage ---
    let edge_store = RelayEdge {
        kind: unified::RELAY_KIND_STORE,
        writer_actor: 0,
        reader_actor: 1,
        channel_id: 7,
        sub_id: 1,
    };
    let edge_inv = RelayEdge {
        kind: unified::RELAY_KIND_INVALIDATION,
        writer_actor: 1,
        reader_actor: 0,
        channel_id: 3,
        sub_id: 2,
    };
    let edge_pref = RelayEdge {
        kind: unified::RELAY_KIND_APP_PREF,
        writer_actor: 0,
        reader_actor: 1,
        channel_id: 9,
        sub_id: 0,
    };
    let relay_ok = unified::CheckRelayCoverageInput {
        broker_relays: vec![edge_store, edge_inv],
        flow_graph_relays: vec![edge_store, edge_inv, edge_pref],
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_check_relay_coverage(&relay_ok),
            broker_check_relay_coverage
        ),
        (1, vec![1])
    );

    let relay_uncovered = unified::CheckRelayCoverageInput {
        broker_relays: vec![edge_store, edge_pref],
        flow_graph_relays: vec![edge_store],
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_check_relay_coverage(&relay_uncovered),
            broker_check_relay_coverage
        ),
        (0, vec![0])
    );

    // --- FM-08: broker_admit_capability_pin ---
    let pin_ok = unified::AdmitCapabilityPinInput {
        expected_digest: hex64(b'0'),
        actual_digest: hex64(b'0'),
        is_confined_wasm: true,
        imports: vec![b"wasi_snapshot_preview1.fd_write".to_vec()],
        allowed_imports: vec![
            b"wasi_snapshot_preview1.fd_write".to_vec(),
            b"wasi_snapshot_preview1.proc_exit".to_vec(),
        ],
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_admit_capability_pin(&pin_ok),
            broker_admit_capability_pin
        ),
        (1, vec![1])
    );

    let mut pin_bad_digest = pin_ok.clone();
    pin_bad_digest.actual_digest = hex64(b'1');
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_admit_capability_pin(&pin_bad_digest),
            broker_admit_capability_pin
        ),
        (0, vec![0])
    );

    let mut pin_bad_import = pin_ok.clone();
    pin_bad_import
        .imports
        .push(b"env.forbidden_host_call".to_vec());
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_admit_capability_pin(&pin_bad_import),
            broker_admit_capability_pin
        ),
        (0, vec![0])
    );

    let mut pin_not_confined = pin_ok;
    pin_not_confined.is_confined_wasm = false;
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_admit_capability_pin(&pin_not_confined),
            broker_admit_capability_pin
        ),
        (0, vec![0])
    );
}

#[test]
fn unified_exports_reject_malformed_truncated_trailing_and_over_limit_wire_inputs() {
    let _guard = FFI_LOCK.lock().unwrap();

    // Bad input len (> input buffer / > MAX_INPUT_BYTES) rejected cleanly for all 7 C-ABI exports.
    assert_eq!(
        broker_evaluate_neutral_response(u32::MAX),
        wire::ERR_BAD_INPUT_LEN
    );
    assert_eq!(
        broker_validate_credentials(u32::MAX),
        wire::ERR_BAD_INPUT_LEN
    );
    assert_eq!(broker_admit_host_op(u32::MAX), wire::ERR_BAD_INPUT_LEN);
    assert_eq!(
        broker_validate_slot_table(u32::MAX),
        wire::ERR_BAD_INPUT_LEN
    );
    assert_eq!(broker_admit_dom_op(u32::MAX), wire::ERR_BAD_INPUT_LEN);
    assert_eq!(
        broker_check_relay_coverage(u32::MAX),
        wire::ERR_BAD_INPUT_LEN
    );
    assert_eq!(
        broker_admit_capability_pin(u32::MAX),
        wire::ERR_BAD_INPUT_LEN
    );

    let mut broker = Broker::new();

    // Build one valid payload per unified export and test truncation + trailing bytes.
    let p_neutral =
        unified::encode_evaluate_neutral_response(&unified::EvaluateNeutralResponseInput {
            rules: Vec::new(),
            resp: sample_observed_resp(200),
            completion: ObservedCompletion {
                present: false,
                tag: CompletionTag::Ok,
                variant_or_code: Vec::new(),
            },
            op_kind: OpKind::Query,
            dispatched: false,
            transport_err: TransportError::None,
            has_failure_code: false,
        });
    let p_creds = unified::encode_validate_credentials(&unified::ValidateCredentialsInput {
        origin_matches_dest: true,
        is_canonical_https_or_loopback: true,
        plan_digest: hex64(b'a'),
        declared: Vec::new(),
        existing_header_names: Vec::new(),
        check_injection: false,
        supplied: Vec::new(),
        base_request_bytes: 0,
        max_request_bytes: 64,
        unbounded_complete_neutral: false,
    });
    let p_host = unified::encode_admit_host_op(&unified::AdmitHostOpInput {
        policy: HostOpPolicy {
            declared: Vec::new(),
            approved: Vec::new(),
        },
        actor_live: true,
        grant: HostOpGrant {
            actor_id: 0,
            op_kind: 0,
            target_id: 0,
        },
        declared_slot: 0,
        approved_slot: 0,
    });
    let p_slots = unified::encode_validate_slot_table(&unified::ValidateSlotTableInput {
        actor_count: 1,
        slots: Vec::new(),
        nested_pairs: Vec::new(),
    });
    let p_dom = unified::encode_admit_dom_op(&unified::AdmitDomOpInput {
        slots: Vec::new(),
        nodes: Vec::new(),
        acting_actor: 0,
        actor_live: true,
        op: DomOpKind::Patch,
        target_node_id: 0,
        target_node_slot: 0,
        owner_slot_idx: 0,
    });
    let p_relay = unified::encode_check_relay_coverage(&unified::CheckRelayCoverageInput {
        broker_relays: Vec::new(),
        flow_graph_relays: Vec::new(),
    });
    let p_pin = unified::encode_admit_capability_pin(&unified::AdmitCapabilityPinInput {
        expected_digest: hex64(b'a'),
        actual_digest: hex64(b'a'),
        is_confined_wasm: true,
        imports: Vec::new(),
        allowed_imports: Vec::new(),
    });

    type DispatchFn = fn(&mut Broker, &[u8]) -> i32;
    let cases: [(&str, Vec<u8>, DispatchFn); 7] = [
        (
            "neutral",
            p_neutral,
            Broker::evaluate_neutral_response_bytes,
        ),
        ("creds", p_creds, Broker::validate_credentials_bytes),
        ("host", p_host, Broker::admit_host_op_bytes),
        ("slots", p_slots, Broker::validate_slot_table_bytes),
        ("dom", p_dom, Broker::admit_dom_op_bytes),
        ("relay", p_relay, Broker::check_relay_coverage_bytes),
        ("pin", p_pin, Broker::admit_capability_pin_bytes),
    ];

    for (label, valid, dispatch) in cases {
        // Truncated by 1 byte -> ERR_TRUNCATED.
        let rc = dispatch(&mut broker, &valid[..valid.len() - 1]);
        assert_eq!(rc, wire::ERR_TRUNCATED, "{label} truncated");
        assert!(broker.output().is_empty());

        // Trailing byte -> ERR_TRAILING_BYTES.
        let mut with_extra = valid.clone();
        with_extra.push(0x42);
        let rc = dispatch(&mut broker, &with_extra);
        assert_eq!(rc, wire::ERR_TRAILING_BYTES, "{label} trailing");
        assert!(broker.output().is_empty());

        // Over-limit vector count header (`MAX_VEC_LEN + 1`) -> ERR_LIMIT_EXCEEDED without OOM.
        let over_vec = ((unified::MAX_VEC_LEN + 1) as u32).to_le_bytes();
        if matches!(label, "neutral" | "host" | "dom" | "relay") {
            assert_eq!(
                dispatch(&mut broker, &over_vec),
                wire::ERR_LIMIT_EXCEEDED,
                "{label} over-limit count"
            );
        }
    }

    // Status > u16::MAX in neutral response -> ERR_LIMIT_EXCEEDED.
    let mut bad_status = Vec::new();
    bad_status.extend_from_slice(&1u32.to_le_bytes()); // 1 rule
    bad_status.extend_from_slice(&(u32::from(u16::MAX) + 1).to_le_bytes()); // status = 65536
    assert_eq!(
        broker.evaluate_neutral_response_bytes(&bad_status),
        wire::ERR_LIMIT_EXCEEDED
    );

    // Invalid DomOpKind tag -> ERR_INVALID_TAG.
    let mut bad_dom_tag = unified::encode_admit_dom_op(&unified::AdmitDomOpInput {
        slots: Vec::new(),
        nodes: Vec::new(),
        acting_actor: 0,
        actor_live: true,
        op: DomOpKind::Patch,
        target_node_id: 0,
        target_node_slot: 0,
        owner_slot_idx: 0,
    });
    // Layout: slots_len(4) + nodes_len(4) + acting_actor(4) + actor_live(1) + op(1) + target_id(4) + target_slot(4) + owner(4)
    bad_dom_tag[13] = 99;
    assert_eq!(
        broker.admit_dom_op_bytes(&bad_dom_tag),
        wire::ERR_INVALID_TAG
    );

    // Out-of-range neutral response output tags -> ERR_INVALID_TAG.
    assert_eq!(
        unified::decode_neutral_response_output(&[99, 0, 0, 0, 0, 0, 0]),
        Err(wire::ERR_INVALID_TAG)
    );
    assert_eq!(
        unified::decode_neutral_response_output(&[0, 0, 0, 0, 0, 99, 0]),
        Err(wire::ERR_INVALID_TAG)
    );
    assert_eq!(
        unified::decode_neutral_response_output(&[0, 0, 0, 0, 0, 0, 99]),
        Err(wire::ERR_INVALID_TAG)
    );

    // Invalid RelayEdge kind tag -> ERR_INVALID_TAG.
    let mut bad_relay_kind = Vec::new();
    bad_relay_kind.extend_from_slice(&1u32.to_le_bytes());
    bad_relay_kind.push(99);
    assert_eq!(
        broker.check_relay_coverage_bytes(&bad_relay_kind),
        wire::ERR_INVALID_TAG
    );

    // Payload exceeding MAX_INPUT_BYTES -> ERR_LIMIT_EXCEEDED.
    let huge = vec![0u8; unified::MAX_INPUT_BYTES + 1];
    assert_eq!(
        broker.admit_capability_pin_bytes(&huge),
        wire::ERR_LIMIT_EXCEEDED
    );

    // FM-07 defense-in-depth: validate_credentials_from_input zeroizes raw
    // credential payload bytes in broker linear memory on accept, reject, and error.
    let secret_payload = unified::encode_validate_credentials(&unified::ValidateCredentialsInput {
        origin_matches_dest: true,
        is_canonical_https_or_loopback: true,
        plan_digest: hex64(b'c'),
        declared: vec![DeclaredCredHeader {
            name: b"authorization".to_vec(),
            max_bytes: 64,
        }],
        existing_header_names: Vec::new(),
        check_injection: true,
        supplied: vec![SuppliedCredHeader {
            name: b"authorization".to_vec(),
            value: b"Bearer super-secret-token-xyz".to_vec(),
        }],
        base_request_bytes: 16,
        max_request_bytes: 256,
        unbounded_complete_neutral: false,
    });
    let len = secret_payload.len();
    let ptr = broker.reserve_input(len).expect("reserve input");
    unsafe {
        std::ptr::copy_nonoverlapping(secret_payload.as_ptr(), ptr, len);
    }
    assert_eq!(broker.validate_credentials_from_input(len), 1);
    assert!(
        broker
            .input_slice(len)
            .expect("input slice")
            .iter()
            .all(|&b| b == 0),
        "validate_credentials_from_input must zeroize input buffer"
    );
}

#[test]
fn stage3_remediation_over_1mib_neutral_plan_batching_and_single_rule_budget() {
    let _guard = FFI_LOCK.lock().unwrap();

    // 1. Reproduce the Stage 3 reviewer's >1 MiB (1,082,823+ byte) synthetic
    // multi-rule provider plan: reference evaluator and batched broker must
    // both return Applied (`EVAL_MATCHED`, `VERDICT_APPLIED`, `SETTLED_OK`),
    // never `ERR_LIMIT_EXCEEDED`.
    let mut rules = Vec::new();
    let pad_val = vec![b'x'; 2_048];
    for idx in 0..550usize {
        rules.push(NeutralRule {
            status: if idx == 549 { 200 } else { 201 },
            has_body_hash: false,
            body_hash: Vec::new(),
            headers: vec![HeaderMatch {
                name: format!("x-pad-{idx}").into_bytes(),
                value: pad_val.clone(),
            }],
            verdict: NeutralVerdict::Applied,
            completion: CompletionSpec {
                tag: CompletionTag::Ok,
                has_variant: false,
                variant: Vec::new(),
                code: Vec::new(),
            },
        });
    }
    let large_input = unified::EvaluateNeutralResponseInput {
        rules,
        resp: ObservedResponse {
            status: 200,
            has_body_hash: false,
            body_hash: Vec::new(),
            headers: vec![HeaderMatch {
                name: b"x-pad-549".to_vec(),
                value: pad_val.clone(),
            }],
        },
        completion: ObservedCompletion {
            present: true,
            tag: CompletionTag::Ok,
            variant_or_code: Vec::new(),
        },
        op_kind: OpKind::Mutation,
        dispatched: true,
        transport_err: TransportError::None,
        has_failure_code: false,
    };
    let full_wire = unified::try_encode_evaluate_neutral_response(&large_input)
        .expect("large multi-rule plan must encode within MAX_UNIFIED_NEUTRAL_INPUT_BYTES");
    assert!(
        full_wire.len() > 1_082_823,
        "synthetic plan wire payload ({}) must exceed 1,082,823 bytes",
        full_wire.len()
    );

    let ref_eval = neutral_response::evaluate_response(
        &large_input.rules,
        &large_input.resp,
        &large_input.completion,
    );
    assert_eq!(
        ref_eval,
        neutral_response::EvalResult::Matched {
            rule_index: 549,
            verdict: NeutralVerdict::Applied,
        }
    );

    let mut broker = Broker::new();
    let batched_out =
        unified::evaluate_neutral_response_batched(&mut broker, &large_input, 512 * 1024)
            .expect("batched evaluation must succeed across >1 MiB plans");
    assert_eq!(batched_out.eval_tag, unified::EVAL_MATCHED);
    assert_eq!(batched_out.rule_index_or_count, 549);
    assert_eq!(batched_out.verdict, unified::VERDICT_APPLIED);
    assert_eq!(batched_out.settled_outcome, unified::SETTLED_OK);

    // Ambiguous 3-match plan split across 3 batches must fail closed with exact
    // `matched_count == 3` matching single-pass `evaluate_response`.
    let mut ambiguous_input = large_input.clone();
    ambiguous_input.rules[0].status = 200;
    ambiguous_input.rules[0].headers[0].name = b"x-pad-549".to_vec();
    ambiguous_input.rules[275].status = 200;
    ambiguous_input.rules[275].headers[0].name = b"x-pad-549".to_vec();
    let ambig_out =
        unified::evaluate_neutral_response_batched(&mut broker, &ambiguous_input, 512 * 1024)
            .expect("batched evaluation of 3-match ambiguous plan");
    assert_eq!(ambig_out.eval_tag, unified::EVAL_PROTOCOL_ERROR);
    assert_eq!(ambig_out.rule_index_or_count, 3);
    assert_eq!(ambig_out.verdict, unified::VERDICT_NONE);
    assert_eq!(ambig_out.settled_outcome, unified::SETTLED_UNKNOWN);

    // Unmatched >1 MiB observed header and >1 MiB `ok` completion tag must not
    // abort broker evaluation of a valid matching rule in another batch.
    let huge_obs_input = unified::EvaluateNeutralResponseInput {
        rules: vec![
            NeutralRule {
                status: 200,
                has_body_hash: false,
                body_hash: Vec::new(),
                headers: vec![HeaderMatch {
                    name: b"x-big".to_vec(),
                    value: b"expected".to_vec(),
                }],
                verdict: NeutralVerdict::NotApplied,
                completion: CompletionSpec {
                    tag: CompletionTag::Ok,
                    has_variant: false,
                    variant: Vec::new(),
                    code: Vec::new(),
                },
            },
            NeutralRule {
                status: 200,
                has_body_hash: false,
                body_hash: Vec::new(),
                headers: Vec::new(),
                verdict: NeutralVerdict::Applied,
                completion: CompletionSpec {
                    tag: CompletionTag::Ok,
                    has_variant: false,
                    variant: Vec::new(),
                    code: Vec::new(),
                },
            },
        ],
        resp: ObservedResponse {
            status: 200,
            has_body_hash: false,
            body_hash: Vec::new(),
            headers: vec![HeaderMatch {
                name: b"x-big".to_vec(),
                value: vec![b'z'; wire::MAX_INPUT_BYTES + 1],
            }],
        },
        completion: ObservedCompletion {
            present: true,
            tag: CompletionTag::Ok,
            variant_or_code: vec![b't'; wire::MAX_INPUT_BYTES + 1],
        },
        op_kind: OpKind::Mutation,
        dispatched: true,
        transport_err: TransportError::None,
        has_failure_code: false,
    };
    let huge_obs_out =
        unified::evaluate_neutral_response_batched(&mut broker, &huge_obs_input, 512 * 1024)
            .expect("oversized unmatched observed header/tag must be filtered cleanly");
    assert_eq!(huge_obs_out.eval_tag, unified::EVAL_MATCHED);
    assert_eq!(huge_obs_out.rule_index_or_count, 1);
    assert_eq!(huge_obs_out.verdict, unified::VERDICT_APPLIED);
    assert_eq!(huge_obs_out.settled_outcome, unified::SETTLED_OK);

    // 2. Worst-case compiler-admitted 8 MiB single rule (1,024 headers × 8,181 B
    // matching observed headers -> 16,779,315+ wire bytes > 16 MiB) must succeed
    // over C-ABI via `broker_neutral_input_ptr` (20 MiB cap) while
    // `broker_input_ptr` keeps its 1 MiB cap.
    let big_val = vec![b'h'; 8_181];
    let big_headers: Vec<HeaderMatch> = (0..1_024usize)
        .map(|i| HeaderMatch {
            name: format!("h{i:03}").into_bytes(),
            value: big_val.clone(),
        })
        .collect();
    let single_big_rule = unified::EvaluateNeutralResponseInput {
        rules: vec![NeutralRule {
            status: 200,
            has_body_hash: false,
            body_hash: Vec::new(),
            headers: big_headers.clone(),
            verdict: NeutralVerdict::Applied,
            completion: CompletionSpec {
                tag: CompletionTag::Ok,
                has_variant: false,
                variant: Vec::new(),
                code: Vec::new(),
            },
        }],
        resp: ObservedResponse {
            status: 200,
            has_body_hash: false,
            body_hash: Vec::new(),
            headers: big_headers,
        },
        completion: ObservedCompletion {
            present: true,
            tag: CompletionTag::Ok,
            variant_or_code: Vec::new(),
        },
        op_kind: OpKind::Mutation,
        dispatched: true,
        transport_err: TransportError::None,
        has_failure_code: false,
    };
    let single_wire = unified::try_encode_evaluate_neutral_response(&single_big_rule)
        .expect("worst-case 8 MiB single rule + matching observed headers must encode");
    assert!(
        single_wire.len() > 16 * 1024 * 1024,
        "worst-case single-rule wire payload ({}) must exceed 16 MiB",
        single_wire.len()
    );
    assert_eq!(
        broker_input_ptr(single_wire.len() as u32),
        0,
        "legacy broker_input_ptr must retain its 1 MiB cap"
    );
    let ptr = broker_neutral_input_ptr(single_wire.len() as u32);
    assert_ne!(ptr, 0, "broker_neutral_input_ptr must reserve >1 MiB");
    unsafe {
        std::ptr::copy_nonoverlapping(single_wire.as_ptr(), ptr as *mut u8, single_wire.len());
    }
    let rc = broker_evaluate_neutral_response(single_wire.len() as u32);
    assert_eq!(rc, i32::from(unified::EVAL_MATCHED));
    let out_len = broker_output_len() as usize;
    let out_bytes =
        unsafe { std::slice::from_raw_parts(broker_output_ptr() as *const u8, out_len) };
    let decoded = unified::decode_neutral_response_output(out_bytes).expect("valid 7-byte output");
    assert_eq!(decoded.eval_tag, unified::EVAL_MATCHED);
    assert_eq!(decoded.rule_index_or_count, 0);
    assert_eq!(decoded.verdict, unified::VERDICT_APPLIED);
    assert_eq!(decoded.settled_outcome, unified::SETTLED_OK);
    // Exceeding MAX_UNIFIED_NEUTRAL_INPUT_BYTES is still rejected cleanly.
    assert_eq!(
        broker_neutral_input_ptr((unified::MAX_UNIFIED_NEUTRAL_INPUT_BYTES + 1) as u32),
        0
    );
}

#[test]
fn stage3_remediation_ai06_routing_tables_coverage_over_c_abi() {
    let _guard = FFI_LOCK.lock().unwrap();

    let w_grant = StoreWriteGrant {
        writer_actor: 0,
        cap_id: 1,
        store_id: 7,
        field_id: 2,
    };
    let r_grant = StoreReadGrant {
        reader_actor: 1,
        store_id: 7,
    };
    let inv_edge = InvalidationEdge {
        writer_actor: 1,
        op_id: 3,
        when_tag: 0,
        reader_actor: 0,
        query_id: 4,
        late_allowed: false,
    };
    let pref_w = AppPrefGrant {
        actor_id: 0,
        key_id: 9,
        write: true,
    };
    let pref_r = AppPrefGrant {
        actor_id: 1,
        key_id: 9,
        write: false,
    };

    // Counterexample from Stage 3 review: empty flow_graph_relays with non-empty
    // routable grant tables MUST be rejected (0).
    let uncovered = unified::CheckRoutingTablesInput {
        declared_writes: vec![w_grant],
        approved_writes: vec![w_grant],
        approved_reads: vec![r_grant],
        declared_invalidations: vec![inv_edge],
        approved_invalidations: vec![inv_edge],
        declared_prefs: vec![pref_w, pref_r],
        approved_prefs: vec![pref_w, pref_r],
        flow_graph_relays: Vec::new(),
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_check_routing_tables(&uncovered),
            broker_check_routing_tables_covered
        ),
        (0, vec![0])
    );

    // Full flow_graph_relays covering store, invalidation, and app-pref pairs
    // (including writer self-read on app-pref key 9) MUST be admitted (1).
    let covered = unified::CheckRoutingTablesInput {
        flow_graph_relays: vec![
            RelayEdge {
                kind: unified::RELAY_KIND_STORE,
                writer_actor: 0,
                reader_actor: 1,
                channel_id: 7,
                sub_id: 2,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_INVALIDATION,
                writer_actor: 1,
                reader_actor: 0,
                channel_id: 3,
                sub_id: 4,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_APP_PREF,
                writer_actor: 0,
                reader_actor: 0,
                channel_id: 9,
                sub_id: 0,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_APP_PREF,
                writer_actor: 0,
                reader_actor: 1,
                channel_id: 9,
                sub_id: 0,
            },
        ],
        ..uncovered.clone()
    };
    let encoded_covered = unified::encode_check_routing_tables(&covered);
    assert_eq!(
        ffi_call_with_bytes(&encoded_covered, broker_check_routing_tables_covered),
        (1, vec![1])
    );

    // Dropping any single required flow-graph edge flips admission back to 0.
    for drop_idx in 0..covered.flow_graph_relays.len() {
        let mut partial = covered.clone();
        partial.flow_graph_relays.remove(drop_idx);
        assert_eq!(
            ffi_call_with_bytes(
                &unified::encode_check_routing_tables(&partial),
                broker_check_routing_tables_covered
            ),
            (0, vec![0]),
            "dropping flow-graph edge {drop_idx} must fail routing-table coverage"
        );
    }

    // Wire error hygiene: bad input len, truncation, and trailing bytes.
    assert_eq!(
        broker_check_routing_tables_covered(u32::MAX),
        wire::ERR_BAD_INPUT_LEN
    );
    let mut broker = Broker::new();
    assert_eq!(
        broker.check_routing_tables_covered_bytes(&encoded_covered[..encoded_covered.len() - 1]),
        wire::ERR_TRUNCATED
    );
    let mut with_extra = encoded_covered;
    with_extra.push(0xAA);
    assert_eq!(
        broker.check_routing_tables_covered_bytes(&with_extra),
        wire::ERR_TRAILING_BYTES
    );
}

fn sample_checked_relay_init(max_relay_passes: usize) -> unified::InitRelaysInput {
    let w0 = StoreWriteGrant {
        writer_actor: 0,
        cap_id: 1,
        store_id: 10,
        field_id: 2,
    };
    let w1 = StoreWriteGrant {
        writer_actor: 1,
        cap_id: 3,
        store_id: 20,
        field_id: 4,
    };
    // Intentionally unsorted + duplicate read grants to verify strictly
    // increasing deduplicated recipient ordering from CheckedRelayRouter.
    let approved_reads = vec![
        StoreReadGrant {
            reader_actor: 3,
            store_id: 10,
        },
        StoreReadGrant {
            reader_actor: 1,
            store_id: 10,
        },
        StoreReadGrant {
            reader_actor: 3,
            store_id: 10,
        },
        StoreReadGrant {
            reader_actor: 2,
            store_id: 20,
        },
    ];
    let inv_normal = InvalidationEdge {
        writer_actor: 0,
        op_id: 5,
        when_tag: 1,
        reader_actor: 1,
        query_id: 100,
        late_allowed: false,
    };
    let inv_late = InvalidationEdge {
        writer_actor: 0,
        op_id: 5,
        when_tag: 1,
        reader_actor: 2,
        query_id: 200,
        late_allowed: true,
    };
    let inv_unapproved = InvalidationEdge {
        writer_actor: 0,
        op_id: 5,
        when_tag: 1,
        reader_actor: 3,
        query_id: 300,
        late_allowed: true,
    };
    unified::InitRelaysInput {
        actor_count: 4,
        max_relay_passes,
        declared_writes: vec![w0, w1],
        approved_writes: vec![w0, w1],
        approved_reads,
        declared_invalidations: vec![inv_normal, inv_late, inv_unapproved],
        approved_invalidations: vec![inv_normal, inv_late],
        flow_graph_relays: vec![
            RelayEdge {
                kind: unified::RELAY_KIND_STORE,
                writer_actor: 0,
                reader_actor: 1,
                channel_id: 10,
                sub_id: 2,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_STORE,
                writer_actor: 0,
                reader_actor: 3,
                channel_id: 10,
                sub_id: 2,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_STORE,
                writer_actor: 1,
                reader_actor: 2,
                channel_id: 20,
                sub_id: 4,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_INVALIDATION,
                writer_actor: 0,
                reader_actor: 1,
                channel_id: 5,
                sub_id: 100,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_INVALIDATION,
                writer_actor: 0,
                reader_actor: 2,
                channel_id: 5,
                sub_id: 200,
            },
        ],
    }
}

#[test]
fn stage4_checked_relay_session_store_write_invalidation_and_retire_over_c_abi() {
    let _guard = FFI_LOCK.lock().unwrap();
    assert_eq!(broker_abi_version(), wire::ABI_VERSION);

    let init_ok = sample_checked_relay_init(5);
    assert_eq!(
        unified::decode_init_relays(&unified::encode_init_relays(&init_ok)),
        Ok(init_ok.clone())
    );

    // 1. AI-06 coverage rejection: dropping any required flow-graph edge fails closed (0)
    //    and leaves no active relay session (subsequent calls return ERR_UNINITIALIZED).
    let mut uncovered = init_ok.clone();
    uncovered.flow_graph_relays.pop();
    assert_eq!(
        ffi_call_with_bytes(&unified::encode_init_relays(&uncovered), broker_init_relays),
        (0, vec![0])
    );
    assert_eq!(broker_retire_actor(0), wire::ERR_UNINITIALIZED);
    assert_eq!(broker_output_len(), 0);

    let sw_req = unified::RouteStoreWriteInput {
        write: init_ok.declared_writes[0],
        declared_slot: 0,
        approved_slot: 0,
    };
    assert_eq!(
        unified::decode_route_store_write(&unified::encode_route_store_write(&sw_req)),
        Ok(sw_req)
    );
    let sw_bytes = unified::encode_route_store_write(&sw_req);
    assert_eq!(
        ffi_call_with_bytes(&sw_bytes, broker_route_store_write),
        (wire::ERR_UNINITIALIZED, Vec::new())
    );

    let inv_req = unified::RouteInvalidationInput {
        writer_actor: 0,
        op_id: 5,
        when_tag: 1,
        is_late: false,
    };
    assert_eq!(
        unified::decode_route_invalidation(&unified::encode_route_invalidation(&inv_req)),
        Ok(inv_req)
    );
    let inv_bytes = unified::encode_route_invalidation(&inv_req);
    assert_eq!(
        ffi_call_with_bytes(&inv_bytes, broker_route_invalidation),
        (wire::ERR_UNINITIALIZED, Vec::new())
    );

    // 2. Covered tables initialize cleanly (1, [1]).
    assert_eq!(
        ffi_call_with_bytes(&unified::encode_init_relays(&init_ok), broker_init_relays),
        (1, vec![1])
    );

    // 3. B06 store write returns monotonic relay_seq=1 and sorted live approved readers [1, 3].
    let (rc, out) = ffi_call_with_bytes(&sw_bytes, broker_route_store_write);
    assert_eq!(rc, 1);
    assert_eq!(
        unified::decode_route_store_write_output(&out),
        Ok(unified::RouteStoreWriteOutput {
            admitted: true,
            relay_seq: 1,
            recipients: vec![1, 3],
        })
    );

    // Unapproved write / wrong slot denied (0, [0]) without advancing relay_seq or consuming pass budget.
    let bad_slot_req = unified::RouteStoreWriteInput {
        write: init_ok.declared_writes[0],
        declared_slot: 0,
        approved_slot: 1,
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_route_store_write(&bad_slot_req),
        broker_route_store_write,
    );
    assert_eq!((rc, out.clone()), (0, vec![0]));
    assert_eq!(
        unified::decode_route_store_write_output(&out),
        Ok(unified::RouteStoreWriteOutput {
            admitted: false,
            relay_seq: 0,
            recipients: Vec::new(),
        })
    );

    let unapproved_write_req = unified::RouteStoreWriteInput {
        write: StoreWriteGrant {
            field_id: 99,
            ..init_ok.declared_writes[0]
        },
        declared_slot: 0,
        approved_slot: 0,
    };
    assert_eq!(
        ffi_call_with_bytes(
            &unified::encode_route_store_write(&unapproved_write_req),
            broker_route_store_write
        ),
        (0, vec![0])
    );

    // 4. B07 invalidation: non-late hits both dual-approved edges (excludes unapproved actor 3),
    //    and advances shared monotonic relay_seq to 2.
    let (rc, out) = ffi_call_with_bytes(&inv_bytes, broker_route_invalidation);
    assert_eq!(rc, 1);
    assert_eq!(
        unified::decode_route_invalidation_output(&out),
        Ok(unified::RouteInvalidationOutput {
            admitted: true,
            relay_seq: 2,
            targets: vec![(1, 100), (2, 200)],
        })
    );

    // Late invalidation gates on `late_allowed`: only (2, 200) is routed; relay_seq=3.
    let inv_late_bytes = unified::encode_route_invalidation(&unified::RouteInvalidationInput {
        is_late: true,
        ..inv_req
    });
    let (rc, out) = ffi_call_with_bytes(&inv_late_bytes, broker_route_invalidation);
    assert_eq!(rc, 1);
    assert_eq!(
        unified::decode_route_invalidation_output(&out),
        Ok(unified::RouteInvalidationOutput {
            admitted: true,
            relay_seq: 3,
            targets: vec![(2, 200)],
        })
    );

    // 5. Retire reader actor 1: valid retire returns 1 ([1]), idempotent repeat returns 1 ([1]),
    //    out-of-range actor returns 0 ([0]).
    assert_eq!(broker_retire_actor(1), 1);
    assert_eq!(broker_output_len(), 1);
    assert_eq!(
        unsafe { std::slice::from_raw_parts(broker_output_ptr() as *const u8, 1) },
        &[1]
    );
    assert_eq!(broker_retire_actor(1), 1);
    assert_eq!(broker_retire_actor(4), 0);
    assert_eq!(broker_output_len(), 1);
    assert_eq!(
        unsafe { std::slice::from_raw_parts(broker_output_ptr() as *const u8, 1) },
        &[0]
    );

    // Retired actor 1 cannot write (denied, does not advance seq/passes).
    let retired_writer_bytes = unified::encode_route_store_write(&unified::RouteStoreWriteInput {
        write: init_ok.declared_writes[1],
        declared_slot: 1,
        approved_slot: 1,
    });
    assert_eq!(
        ffi_call_with_bytes(&retired_writer_bytes, broker_route_store_write),
        (0, vec![0])
    );
    let retired_inv_bytes = unified::encode_route_invalidation(&unified::RouteInvalidationInput {
        writer_actor: 1,
        op_id: 5,
        when_tag: 1,
        is_late: false,
    });
    let (rc, out) = ffi_call_with_bytes(&retired_inv_bytes, broker_route_invalidation);
    assert_eq!((rc, out.clone()), (0, vec![0]));
    assert_eq!(
        unified::decode_route_invalidation_output(&out),
        Ok(unified::RouteInvalidationOutput {
            admitted: false,
            relay_seq: 0,
            targets: Vec::new(),
        })
    );

    // Retired actor 1 no longer receives store writes (only [3]; relay_seq=4) or invalidations
    // (only [(2, 200)]; relay_seq=5).
    let (rc, out) = ffi_call_with_bytes(&sw_bytes, broker_route_store_write);
    assert_eq!(rc, 1);
    assert_eq!(
        unified::decode_route_store_write_output(&out),
        Ok(unified::RouteStoreWriteOutput {
            admitted: true,
            relay_seq: 4,
            recipients: vec![3],
        })
    );

    let (rc, out) = ffi_call_with_bytes(&inv_bytes, broker_route_invalidation);
    assert_eq!(rc, 1);
    assert_eq!(
        unified::decode_route_invalidation_output(&out),
        Ok(unified::RouteInvalidationOutput {
            admitted: true,
            relay_seq: 5,
            targets: vec![(2, 200)],
        })
    );

    // 6. Pass budget (max_relay_passes = 5) is now exhausted: both store writes and
    //    invalidations fail closed (0, [0]).
    assert_eq!(
        ffi_call_with_bytes(&sw_bytes, broker_route_store_write),
        (0, vec![0])
    );
    assert_eq!(
        ffi_call_with_bytes(&inv_bytes, broker_route_invalidation),
        (0, vec![0])
    );

    // 7. Re-initializing with uncovered tables clears the previously active session (fail-closed).
    assert_eq!(
        ffi_call_with_bytes(&unified::encode_init_relays(&uncovered), broker_init_relays),
        (0, vec![0])
    );
    assert_eq!(
        ffi_call_with_bytes(&sw_bytes, broker_route_store_write),
        (wire::ERR_UNINITIALIZED, Vec::new())
    );
    assert_eq!(broker_retire_actor(0), wire::ERR_UNINITIALIZED);
}

#[test]
fn stage4_checked_relay_wire_hygiene_and_reset_isolation() {
    let _guard = FFI_LOCK.lock().unwrap();

    // Bad input len over C-ABI.
    assert_eq!(broker_init_relays(u32::MAX), wire::ERR_BAD_INPUT_LEN);
    assert_eq!(broker_route_store_write(u32::MAX), wire::ERR_BAD_INPUT_LEN);
    assert_eq!(broker_route_invalidation(u32::MAX), wire::ERR_BAD_INPUT_LEN);

    let mut broker = Broker::new();
    let init_ok = sample_checked_relay_init(4);
    let init_bytes = unified::encode_init_relays(&init_ok);
    let sw_bytes = unified::encode_route_store_write(&unified::RouteStoreWriteInput {
        write: init_ok.declared_writes[0],
        declared_slot: 0,
        approved_slot: 0,
    });
    let inv_bytes = unified::encode_route_invalidation(&unified::RouteInvalidationInput {
        writer_actor: 0,
        op_id: 5,
        when_tag: 1,
        is_late: false,
    });

    // Uninitialized checks on a fresh Broker.
    assert_eq!(broker.retire_actor(0), wire::ERR_UNINITIALIZED);
    assert!(broker.output().is_empty());
    assert_eq!(
        broker.route_store_write_bytes(&sw_bytes),
        wire::ERR_UNINITIALIZED
    );
    assert!(broker.output().is_empty());
    assert_eq!(
        broker.route_invalidation_bytes(&inv_bytes),
        wire::ERR_UNINITIALIZED
    );
    assert!(broker.output().is_empty());

    // Initialize fetch session AND relay session; verify `reset()`, `init_bytes()`,
    // `Observation::Disposed`, and malformed `init_relays_bytes()` all clear `relay_session` fail-closed.
    let g = grant(0);
    let fetch_init = wire::encode_init(1, 1, 10_000, &policy(g), &[get_plan()]);
    assert_eq!(broker.init_bytes(&fetch_init), 0);
    assert_eq!(broker.init_relays_bytes(&init_bytes), 1);
    assert_eq!(broker.route_store_write_bytes(&sw_bytes), 1);
    assert_eq!(
        unified::decode_route_store_write_output(broker.output())
            .unwrap()
            .relay_seq,
        1
    );

    // 1. `reset()` must clear relay_session.
    assert_eq!(broker.reset(), 0);
    assert_eq!(
        broker.route_store_write_bytes(&sw_bytes),
        wire::ERR_UNINITIALIZED,
        "Broker::reset() must clear relay_session fail-closed"
    );

    // 2. `init_bytes()` must clear relay_session.
    assert_eq!(broker.init_relays_bytes(&init_bytes), 1);
    assert_eq!(broker.init_bytes(&fetch_init), 0);
    assert_eq!(
        broker.route_store_write_bytes(&sw_bytes),
        wire::ERR_UNINITIALIZED,
        "Broker::init_bytes() must clear prior relay_session"
    );

    // 3. `Observation::Disposed` must clear relay_session.
    assert_eq!(broker.init_relays_bytes(&init_bytes), 1);
    let (_, obs) = step_frame(&mut broker, &frame(Owner::Host, Command::Dispose));
    assert_eq!(obs, Observation::Disposed);
    assert_eq!(
        broker.route_store_write_bytes(&sw_bytes),
        wire::ERR_UNINITIALIZED,
        "Observation::Disposed must clear relay_session"
    );
    assert_eq!(
        broker.route_invalidation_bytes(&inv_bytes),
        wire::ERR_UNINITIALIZED
    );

    // 4. Malformed `init_relays_bytes()` must clear any prior active relay_session.
    assert_eq!(broker.init_bytes(&fetch_init), 0);
    assert_eq!(broker.init_relays_bytes(&init_bytes), 1);
    assert_eq!(
        broker.init_relays_bytes(&init_bytes[..init_bytes.len() - 1]),
        wire::ERR_TRUNCATED
    );
    assert_eq!(
        broker.route_store_write_bytes(&sw_bytes),
        wire::ERR_UNINITIALIZED,
        "failed init_relays must not retain stale relay_session"
    );
    // Re-init cleanly before running the truncated/trailing matrix on route_* calls.
    assert_eq!(broker.init_relays_bytes(&init_bytes), 1);

    // Truncated and trailing bytes for all three relay wire decoders.
    type DispatchFn = fn(&mut Broker, &[u8]) -> i32;
    let cases: [(&str, Vec<u8>, DispatchFn); 3] = [
        ("init_relays", init_bytes.clone(), Broker::init_relays_bytes),
        (
            "route_store_write",
            sw_bytes.clone(),
            Broker::route_store_write_bytes,
        ),
        (
            "route_invalidation",
            inv_bytes.clone(),
            Broker::route_invalidation_bytes,
        ),
    ];
    for (label, valid, dispatch) in cases {
        assert_eq!(
            dispatch(&mut broker, &valid[..valid.len() - 1]),
            wire::ERR_TRUNCATED,
            "{label} truncated"
        );
        assert!(broker.output().is_empty());

        let mut with_extra = valid.clone();
        with_extra.push(0x99);
        assert_eq!(
            dispatch(&mut broker, &with_extra),
            wire::ERR_TRAILING_BYTES,
            "{label} trailing"
        );
        assert!(broker.output().is_empty());
        if label == "init_relays" {
            assert_eq!(broker.init_relays_bytes(&init_bytes), 1);
        }
    }

    // actor_count > MAX_VEC_LEN rejected with ERR_LIMIT_EXCEEDED (OOM-safe).
    let mut over_actors = init_ok.clone();
    over_actors.actor_count = unified::MAX_VEC_LEN + 1;
    assert_eq!(
        unified::try_encode_init_relays(&over_actors),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
    let mut raw_over_actors = init_bytes.clone();
    raw_over_actors[0..4].copy_from_slice(&((unified::MAX_VEC_LEN + 1) as u32).to_le_bytes());
    assert_eq!(
        broker.init_relays_bytes(&raw_over_actors),
        wire::ERR_LIMIT_EXCEEDED
    );

    // Payload exceeding MAX_INPUT_BYTES -> ERR_LIMIT_EXCEEDED.
    let huge = vec![0u8; unified::MAX_INPUT_BYTES + 1];
    assert_eq!(broker.init_relays_bytes(&huge), wire::ERR_LIMIT_EXCEEDED);
    assert_eq!(broker.init_relays_bytes(&init_bytes), 1);
    assert_eq!(
        broker.route_store_write_bytes(&huge),
        wire::ERR_LIMIT_EXCEEDED
    );
    assert_eq!(
        broker.route_invalidation_bytes(&huge),
        wire::ERR_LIMIT_EXCEEDED
    );

    // Invalid bool tag in RouteInvalidationInput -> ERR_INVALID_TAG.
    let mut bad_bool_inv = inv_bytes;
    *bad_bool_inv.last_mut().unwrap() = 2;
    assert_eq!(
        broker.route_invalidation_bytes(&bad_bool_inv),
        wire::ERR_INVALID_TAG
    );

    // Output decoder hygiene for both output types.
    assert_eq!(
        unified::decode_route_store_write_output(&[]),
        Err(wire::ERR_TRUNCATED)
    );
    assert_eq!(
        unified::decode_route_store_write_output(&[2]),
        Err(wire::ERR_INVALID_TAG)
    );
    assert_eq!(
        unified::decode_route_store_write_output(&[0, 0]),
        Err(wire::ERR_TRAILING_BYTES)
    );
    assert_eq!(
        unified::decode_route_store_write_output(&[1, 1, 0, 0, 0]),
        Err(wire::ERR_TRUNCATED)
    );
    let mut over_out = vec![1];
    over_out.extend_from_slice(&1u32.to_le_bytes());
    over_out.extend_from_slice(&((unified::MAX_VEC_LEN + 1) as u32).to_le_bytes());
    assert_eq!(
        unified::decode_route_store_write_output(&over_out),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );

    assert_eq!(
        unified::decode_route_invalidation_output(&[]),
        Err(wire::ERR_TRUNCATED)
    );
    assert_eq!(
        unified::decode_route_invalidation_output(&[2]),
        Err(wire::ERR_INVALID_TAG)
    );
    assert_eq!(
        unified::decode_route_invalidation_output(&[0, 0]),
        Err(wire::ERR_TRAILING_BYTES)
    );
    assert_eq!(
        unified::decode_route_invalidation_output(&over_out),
        Err(wire::ERR_LIMIT_EXCEEDED)
    );
}

#[test]
fn stage4_begin_relay_drain_resets_per_drain_passes_and_preserves_seq_and_retirement() {
    let _guard = FFI_LOCK.lock().unwrap();
    assert_eq!(broker_abi_version(), wire::ABI_VERSION);

    let init_ok = sample_checked_relay_init(4);
    let init_bytes = unified::encode_init_relays(&init_ok);
    let sw_bytes = unified::encode_route_store_write(&unified::RouteStoreWriteInput {
        write: init_ok.declared_writes[0],
        declared_slot: 0,
        approved_slot: 0,
    });
    let inv_bytes = unified::encode_route_invalidation(&unified::RouteInvalidationInput {
        writer_actor: 0,
        op_id: 5,
        when_tag: 1,
        is_late: false,
    });

    // 1. Uninitialized and disposed sessions return 0 on `begin_relay_drain()`.
    let mut fresh = Broker::new();
    assert_eq!(fresh.begin_relay_drain(), 0);
    assert_eq!(fresh.output(), &[0]);

    let g = grant(0);
    let fetch_init = wire::encode_init(1, 1, 10_000, &policy(g), &[get_plan()]);
    assert_eq!(fresh.init_bytes(&fetch_init), 0);
    // Fetch session alive, but no relay session yet -> 0.
    assert_eq!(fresh.begin_relay_drain(), 0);
    assert_eq!(fresh.output(), &[0]);

    assert_eq!(fresh.init_relays_bytes(&init_bytes), 1);
    assert_eq!(fresh.begin_relay_drain(), 1);
    assert_eq!(fresh.output(), &[1]);

    // After `reset()` clears relay_session -> 0.
    assert_eq!(fresh.reset(), 0);
    assert_eq!(fresh.begin_relay_drain(), 0);
    assert_eq!(fresh.output(), &[0]);

    // After `Observation::Disposed` -> 0.
    assert_eq!(fresh.init_relays_bytes(&init_bytes), 1);
    let (_, obs) = step_frame(&mut fresh, &frame(Owner::Host, Command::Dispose));
    assert_eq!(obs, Observation::Disposed);
    assert_eq!(fresh.begin_relay_drain(), 0);
    assert_eq!(fresh.output(), &[0]);

    // 2. Over C-ABI: initialize fetch + relay session with max_relay_passes = 4.
    assert_eq!(ffi_call_with_bytes(&fetch_init, broker_init).0, 0);
    assert_eq!(broker_begin_relay_drain(), 0);
    assert_eq!(
        ffi_call_with_bytes(&init_bytes, broker_init_relays),
        (1, vec![1])
    );

    // 3. Exceeding max_relay_passes = 4 inside a SINGLE drain STILL fails closed on the 5th relay.
    let mut expected_seq: u32 = 0;
    for pass in 0..4u32 {
        let (rc, out) = if pass % 2 == 0 {
            ffi_call_with_bytes(&sw_bytes, broker_route_store_write)
        } else {
            ffi_call_with_bytes(&inv_bytes, broker_route_invalidation)
        };
        assert_eq!(rc, 1);
        expected_seq += 1;
        if pass % 2 == 0 {
            assert_eq!(
                unified::decode_route_store_write_output(&out),
                Ok(unified::RouteStoreWriteOutput {
                    admitted: true,
                    relay_seq: expected_seq,
                    recipients: vec![1, 3],
                })
            );
        } else {
            assert_eq!(
                unified::decode_route_invalidation_output(&out),
                Ok(unified::RouteInvalidationOutput {
                    admitted: true,
                    relay_seq: expected_seq,
                    targets: vec![(1, 100), (2, 200)],
                })
            );
        }
    }
    // 5th relay in the same drain must fail closed (rc == 0) without advancing relay_seq.
    assert_eq!(
        ffi_call_with_bytes(&sw_bytes, broker_route_store_write),
        (0, vec![0])
    );
    assert_eq!(
        ffi_call_with_bytes(&inv_bytes, broker_route_invalidation),
        (0, vec![0])
    );

    // 4. Retire actor 1 and verify it remains permanently retired across 30+ drains
    //    while 100+ relays succeed with strictly monotonic relay_seq = 1..=120!
    assert_eq!(broker_retire_actor(1), 1);

    for drain in 0..30u32 {
        assert_eq!(broker_begin_relay_drain(), 1);
        assert_eq!(broker_output_len(), 1);
        assert_eq!(
            unsafe { std::slice::from_raw_parts(broker_output_ptr() as *const u8, 1) },
            &[1]
        );

        // Retired actor 1 still cannot write after `broker_begin_relay_drain()`.
        let retired_writer_bytes =
            unified::encode_route_store_write(&unified::RouteStoreWriteInput {
                write: init_ok.declared_writes[1],
                declared_slot: 1,
                approved_slot: 1,
            });
        assert_eq!(
            ffi_call_with_bytes(&retired_writer_bytes, broker_route_store_write),
            (0, vec![0])
        );

        for pass in 0..4u32 {
            let use_store = (drain + pass) % 2 == 0;
            let (rc, out) = if use_store {
                ffi_call_with_bytes(&sw_bytes, broker_route_store_write)
            } else {
                ffi_call_with_bytes(&inv_bytes, broker_route_invalidation)
            };
            assert_eq!(rc, 1, "drain {drain} pass {pass} must succeed");
            expected_seq += 1;
            if use_store {
                assert_eq!(
                    unified::decode_route_store_write_output(&out),
                    Ok(unified::RouteStoreWriteOutput {
                        admitted: true,
                        relay_seq: expected_seq,
                        // Actor 1 stays permanently retired!
                        recipients: vec![3],
                    })
                );
            } else {
                assert_eq!(
                    unified::decode_route_invalidation_output(&out),
                    Ok(unified::RouteInvalidationOutput {
                        admitted: true,
                        relay_seq: expected_seq,
                        // Actor 1 stays permanently retired!
                        targets: vec![(2, 200)],
                    })
                );
            }
        }

        // 5th relay inside each drain MUST STILL fail closed (`rc == 0`).
        assert_eq!(
            ffi_call_with_bytes(&sw_bytes, broker_route_store_write),
            (0, vec![0]),
            "drain {drain} 5th relay must fail closed"
        );
    }

    assert_eq!(expected_seq, 124);

    // 5. Disposing the C-ABI session disables `broker_begin_relay_drain()` fail-closed (0).
    let mut dispose_buf = Vec::new();
    wire::encode_frame(&mut dispose_buf, &frame(Owner::Host, Command::Dispose));
    assert_eq!(
        ffi_call_with_bytes(&dispose_buf, broker_step).0,
        i32::from(wire::OBS_DISPOSED)
    );
    assert_eq!(broker_begin_relay_drain(), 0);
    assert_eq!(broker_output_len(), 1);
    assert_eq!(
        unsafe { std::slice::from_raw_parts(broker_output_ptr() as *const u8, 1) },
        &[0]
    );
}

fn sample_batch_relay_init(max_relay_passes: usize) -> unified::InitRelaysInput {
    // Actor 0 has two distinct dual-approved writes (store 10 field 2 and store 20 field 7);
    // Actor 1 has one dual-approved write (store 20 field 4) for mixed-writer rejection tests.
    let w0_a = StoreWriteGrant {
        writer_actor: 0,
        cap_id: 1,
        store_id: 10,
        field_id: 2,
    };
    let w0_b = StoreWriteGrant {
        writer_actor: 0,
        cap_id: 2,
        store_id: 20,
        field_id: 7,
    };
    let w1 = StoreWriteGrant {
        writer_actor: 1,
        cap_id: 3,
        store_id: 20,
        field_id: 4,
    };
    let approved_reads = vec![
        StoreReadGrant {
            reader_actor: 3,
            store_id: 10,
        },
        StoreReadGrant {
            reader_actor: 1,
            store_id: 10,
        },
        StoreReadGrant {
            reader_actor: 3,
            store_id: 10,
        },
        StoreReadGrant {
            reader_actor: 2,
            store_id: 20,
        },
        StoreReadGrant {
            reader_actor: 1,
            store_id: 20,
        },
    ];
    unified::InitRelaysInput {
        actor_count: 4,
        max_relay_passes,
        declared_writes: vec![w0_a, w0_b, w1],
        approved_writes: vec![w0_a, w0_b, w1],
        approved_reads,
        declared_invalidations: Vec::new(),
        approved_invalidations: Vec::new(),
        flow_graph_relays: vec![
            RelayEdge {
                kind: unified::RELAY_KIND_STORE,
                writer_actor: 0,
                reader_actor: 1,
                channel_id: 10,
                sub_id: 2,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_STORE,
                writer_actor: 0,
                reader_actor: 3,
                channel_id: 10,
                sub_id: 2,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_STORE,
                writer_actor: 0,
                reader_actor: 1,
                channel_id: 20,
                sub_id: 7,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_STORE,
                writer_actor: 0,
                reader_actor: 2,
                channel_id: 20,
                sub_id: 7,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_STORE,
                writer_actor: 1,
                reader_actor: 1,
                channel_id: 20,
                sub_id: 4,
            },
            RelayEdge {
                kind: unified::RELAY_KIND_STORE,
                writer_actor: 1,
                reader_actor: 2,
                channel_id: 20,
                sub_id: 4,
            },
        ],
    }
}

#[test]
fn route_store_write_batch_budget_boundaries_rem_minus_1_rem_and_rem_plus_1() {
    let _guard = FFI_LOCK.lock().unwrap();
    let init = sample_batch_relay_init(5);
    let init_bytes = unified::encode_init_relays(&init);
    assert_eq!(
        ffi_call_with_bytes(&init_bytes, broker_init_relays),
        (1, vec![1])
    );

    let item_a = unified::RouteStoreWriteBatchItem {
        write: init.declared_writes[0],
        declared_slot: 0,
        approved_slot: 0,
    };
    let item_b = unified::RouteStoreWriteBatchItem {
        write: init.declared_writes[1],
        declared_slot: 1,
        approved_slot: 1,
    };

    // Remaining allowance = 5. First test `rem + 1` (= 6): MUST be denied with zero state consumed.
    let over_req = unified::RouteStoreWriteBatchInput {
        tx_id: 41,
        writes: vec![item_a, item_b, item_a, item_b, item_a, item_b],
    };
    let over_bytes = unified::try_encode_route_store_write_batch(&over_req).unwrap();
    assert_eq!(
        unified::decode_route_store_write_batch(&over_bytes),
        Ok(over_req.clone())
    );
    let (rc, out) = ffi_call_with_bytes(&over_bytes, broker_route_store_write_batch);
    assert_eq!(rc, 0);
    assert_eq!(
        out,
        [
            vec![0u8],
            41u32.to_le_bytes().to_vec(),
            0u32.to_le_bytes().to_vec()
        ]
        .concat()
    );
    assert_eq!(
        unified::decode_route_store_write_batch_output(&out),
        Ok(unified::RouteStoreWriteBatchOutput {
            admitted: false,
            tx_id: 41,
            entries: Vec::new(),
        })
    );

    // Remaining is STILL 5! Submit `rem - 1` (= 4) writes targeting two different multi-recipient stores.
    let rem_minus_1 = unified::RouteStoreWriteBatchInput {
        tx_id: 42,
        writes: vec![item_a, item_b, item_a, item_b],
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_route_store_write_batch(&rem_minus_1),
        broker_route_store_write_batch,
    );
    assert_eq!(rc, 1);
    assert_eq!(
        unified::decode_route_store_write_batch_output(&out),
        Ok(unified::RouteStoreWriteBatchOutput {
            admitted: true,
            tx_id: 42,
            entries: vec![
                unified::RoutedStoreWriteEntry {
                    relay_seq: 1,
                    recipients: vec![1, 3],
                },
                unified::RoutedStoreWriteEntry {
                    relay_seq: 2,
                    recipients: vec![1, 2],
                },
                unified::RoutedStoreWriteEntry {
                    relay_seq: 3,
                    recipients: vec![1, 3],
                },
                unified::RoutedStoreWriteEntry {
                    relay_seq: 4,
                    recipients: vec![1, 2],
                },
            ],
        })
    );

    // Remaining allowance is now `rem = 1`.
    // Test `rem + 1` (= 2): denied, zero state consumed.
    let over_after = unified::RouteStoreWriteBatchInput {
        tx_id: 43,
        writes: vec![item_a, item_b],
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_route_store_write_batch(&over_after),
        broker_route_store_write_batch,
    );
    assert_eq!(rc, 0);
    assert_eq!(
        unified::decode_route_store_write_batch_output(&out),
        Ok(unified::RouteStoreWriteBatchOutput {
            admitted: false,
            tx_id: 43,
            entries: Vec::new(),
        })
    );

    // Test exact `rem` (= 1): MUST succeed and get relay_seq == 5!
    let exact_rem = unified::RouteStoreWriteBatchInput {
        tx_id: 44,
        writes: vec![item_b],
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_route_store_write_batch(&exact_rem),
        broker_route_store_write_batch,
    );
    assert_eq!(rc, 1);
    assert_eq!(
        unified::decode_route_store_write_batch_output(&out),
        Ok(unified::RouteStoreWriteBatchOutput {
            admitted: true,
            tx_id: 44,
            entries: vec![unified::RoutedStoreWriteEntry {
                relay_seq: 5,
                recipients: vec![1, 2],
            }],
        })
    );

    // Remaining allowance is now 0 -> even 1-item batch is `rem + 1` and fails closed.
    let at_zero = unified::RouteStoreWriteBatchInput {
        tx_id: 45,
        writes: vec![item_a],
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_route_store_write_batch(&at_zero),
        broker_route_store_write_batch,
    );
    assert_eq!(rc, 0);
    assert_eq!(
        unified::decode_route_store_write_batch_output(&out),
        Ok(unified::RouteStoreWriteBatchOutput {
            admitted: false,
            tx_id: 45,
            entries: Vec::new(),
        })
    );

    // Reset drain passes via `broker_begin_relay_drain`: exact `rem = 5` batch succeeds
    // with strictly monotonic `relay_seq = 6..=10`!
    assert_eq!(broker_begin_relay_drain(), 1);
    let exact_full_drain = unified::RouteStoreWriteBatchInput {
        tx_id: 46,
        writes: vec![item_a, item_b, item_a, item_b, item_a],
    };
    let (rc, out) = ffi_call_with_bytes(
        &unified::encode_route_store_write_batch(&exact_full_drain),
        broker_route_store_write_batch,
    );
    assert_eq!(rc, 1);
    let decoded = unified::decode_route_store_write_batch_output(&out).unwrap();
    assert!(decoded.admitted);
    assert_eq!(decoded.tx_id, 46);
    assert_eq!(decoded.entries.len(), 5);
    assert_eq!(
        decoded
            .entries
            .iter()
            .map(|e| e.relay_seq)
            .collect::<Vec<_>>(),
        vec![6, 7, 8, 9, 10]
    );
}

#[test]
fn route_store_write_batch_rejects_mixed_writers_empty_and_bad_slots_with_zero_consumption() {
    let mut broker = Broker::new();
    let init = sample_batch_relay_init(3);
    assert_eq!(
        broker.init_relays_bytes(&unified::encode_init_relays(&init)),
        1
    );

    let w0_a = unified::RouteStoreWriteBatchItem {
        write: init.declared_writes[0],
        declared_slot: 0,
        approved_slot: 0,
    };
    let w0_b = unified::RouteStoreWriteBatchItem {
        write: init.declared_writes[1],
        declared_slot: 1,
        approved_slot: 1,
    };
    let w1 = unified::RouteStoreWriteBatchItem {
        write: init.declared_writes[2],
        declared_slot: 2,
        approved_slot: 2,
    };

    // 1. Empty batch rejected with zero broker state consumed.
    let empty_out = broker_route_store_write_batch_in_process(
        &mut broker,
        &unified::RouteStoreWriteBatchInput {
            tx_id: 100,
            writes: Vec::new(),
        },
    )
    .unwrap();
    assert_eq!(
        empty_out,
        unified::RouteStoreWriteBatchOutput {
            admitted: false,
            tx_id: 100,
            entries: Vec::new(),
        }
    );

    // 2. Mixed writers (actor 0 + actor 1) in one batch rejected with zero broker state consumed.
    let mixed_out = broker_route_store_write_batch_in_process(
        &mut broker,
        &unified::RouteStoreWriteBatchInput {
            tx_id: 101,
            writes: vec![w0_a, w1],
        },
    )
    .unwrap();
    assert_eq!(
        mixed_out,
        unified::RouteStoreWriteBatchOutput {
            admitted: false,
            tx_id: 101,
            entries: Vec::new(),
        }
    );

    // 3. Valid first write + bad approved_slot on second write -> entire batch rejected, zero consumed.
    let bad_second = unified::RouteStoreWriteBatchItem {
        approved_slot: 0,
        ..w0_b
    };
    let bad_slot_out = broker_route_store_write_batch_in_process(
        &mut broker,
        &unified::RouteStoreWriteBatchInput {
            tx_id: 102,
            writes: vec![w0_a, bad_second],
        },
    )
    .unwrap();
    assert_eq!(
        bad_slot_out,
        unified::RouteStoreWriteBatchOutput {
            admitted: false,
            tx_id: 102,
            entries: Vec::new(),
        }
    );

    // 4. Valid first write + out-of-range declared_slot on second write -> rejected, zero consumed.
    let oob_second = unified::RouteStoreWriteBatchItem {
        declared_slot: 99,
        ..w0_b
    };
    let oob_out = broker
        .route_store_write_batch(&unified::RouteStoreWriteBatchInput {
            tx_id: 103,
            writes: vec![w0_a, oob_second],
        })
        .unwrap();
    assert_eq!(
        oob_out,
        unified::RouteStoreWriteBatchOutput {
            admitted: false,
            tx_id: 103,
            entries: Vec::new(),
        }
    );

    // 5. Retire actor 1 -> actor 1 batch rejected, zero consumed; actor 0 batch of full 3 passes
    //    STILL succeeds with relay_seq = 1, 2, 3 and excludes retired reader 1!
    assert_eq!(broker.retire_actor(1), 1);
    let retired_writer_out = broker_route_store_write_batch_in_process(
        &mut broker,
        &unified::RouteStoreWriteBatchInput {
            tx_id: 104,
            writes: vec![w1],
        },
    )
    .unwrap();
    assert!(!retired_writer_out.admitted);
    assert_eq!(retired_writer_out.tx_id, 104);

    let full_ok = broker_route_store_write_batch_in_process(
        &mut broker,
        &unified::RouteStoreWriteBatchInput {
            tx_id: 105,
            writes: vec![w0_a, w0_b, w0_a],
        },
    )
    .unwrap();
    assert_eq!(
        full_ok,
        unified::RouteStoreWriteBatchOutput {
            admitted: true,
            tx_id: 105,
            entries: vec![
                unified::RoutedStoreWriteEntry {
                    relay_seq: 1,
                    recipients: vec![3],
                },
                unified::RoutedStoreWriteEntry {
                    relay_seq: 2,
                    recipients: vec![2],
                },
                unified::RoutedStoreWriteEntry {
                    relay_seq: 3,
                    recipients: vec![3],
                },
            ],
        }
    );

    // Across drain reset, retired actor 1 stays excluded and relay_seq continues at 4, 5.
    assert_eq!(broker.begin_relay_drain(), 1);
    let next_drain = broker_route_store_write_batch_in_process(
        &mut broker,
        &unified::RouteStoreWriteBatchInput {
            tx_id: 106,
            writes: vec![w0_b, w0_a],
        },
    )
    .unwrap();
    assert_eq!(
        next_drain,
        unified::RouteStoreWriteBatchOutput {
            admitted: true,
            tx_id: 106,
            entries: vec![
                unified::RoutedStoreWriteEntry {
                    relay_seq: 4,
                    recipients: vec![2],
                },
                unified::RoutedStoreWriteEntry {
                    relay_seq: 5,
                    recipients: vec![3],
                },
            ],
        }
    );
}

#[test]
fn route_store_write_batch_wire_hygiene_and_direct_checked_router_parity() {
    let _guard = FFI_LOCK.lock().unwrap();
    assert_eq!(
        broker_route_store_write_batch(u32::MAX),
        wire::ERR_BAD_INPUT_LEN
    );

    let mut broker = Broker::new();
    let init = sample_batch_relay_init(4);
    let valid_req = unified::RouteStoreWriteBatchInput {
        tx_id: 77,
        writes: vec![
            unified::RouteStoreWriteBatchItem {
                write: init.declared_writes[0],
                declared_slot: 0,
                approved_slot: 0,
            },
            unified::RouteStoreWriteBatchItem {
                write: init.declared_writes[1],
                declared_slot: 1,
                approved_slot: 1,
            },
        ],
    };
    let valid_bytes = unified::try_encode_route_store_write_batch(&valid_req).unwrap();

    // Uninitialized -> ERR_UNINITIALIZED and empty output.
    assert_eq!(
        broker.route_store_write_batch_bytes(&valid_bytes),
        wire::ERR_UNINITIALIZED
    );
    assert!(broker.output().is_empty());
    assert_eq!(
        broker_route_store_write_batch_in_process(&mut broker, &valid_req),
        Err(wire::ERR_UNINITIALIZED)
    );

    // Initialize relay session.
    assert_eq!(
        broker.init_relays_bytes(&unified::encode_init_relays(&init)),
        1
    );

    // Truncated input -> ERR_TRUNCATED, zero state consumed.
    assert_eq!(
        broker.route_store_write_batch_bytes(&valid_bytes[..valid_bytes.len() - 1]),
        wire::ERR_TRUNCATED
    );
    assert!(broker.output().is_empty());

    // Trailing bytes -> ERR_TRAILING_BYTES, zero state consumed.
    let mut with_extra = valid_bytes.clone();
    with_extra.push(0xAA);
    assert_eq!(
        broker.route_store_write_batch_bytes(&with_extra),
        wire::ERR_TRAILING_BYTES
    );
    assert!(broker.output().is_empty());

    // Count > MAX_VEC_LEN -> ERR_LIMIT_EXCEEDED, zero state consumed.
    let mut bad_count = valid_bytes.clone();
    bad_count[4..8].copy_from_slice(&((unified::MAX_VEC_LEN + 1) as u32).to_le_bytes());
    assert_eq!(
        broker.route_store_write_batch_bytes(&bad_count),
        wire::ERR_LIMIT_EXCEEDED
    );
    assert!(broker.output().is_empty());

    // Input exceeding MAX_INPUT_BYTES -> ERR_LIMIT_EXCEEDED, zero state consumed.
    let huge = vec![0u8; unified::MAX_INPUT_BYTES + 1];
    assert_eq!(
        broker.route_store_write_batch_bytes(&huge),
        wire::ERR_LIMIT_EXCEEDED
    );
    assert!(broker.output().is_empty());

    // None of the malformed wire calls consumed broker state: valid batch still starts at seq 1.
    assert_eq!(broker.route_store_write_batch_bytes(&valid_bytes), 1);
    assert_eq!(
        unified::decode_route_store_write_batch_output(broker.output()),
        Ok(unified::RouteStoreWriteBatchOutput {
            admitted: true,
            tx_id: 77,
            entries: vec![
                unified::RoutedStoreWriteEntry {
                    relay_seq: 1,
                    recipients: vec![1, 3],
                },
                unified::RoutedStoreWriteEntry {
                    relay_seq: 2,
                    recipients: vec![1, 2],
                },
            ],
        })
    );

    // Output decoder hygiene.
    assert_eq!(
        unified::decode_route_store_write_batch_output(&[]),
        Err(wire::ERR_TRUNCATED)
    );
    assert_eq!(
        unified::decode_route_store_write_batch_output(&[2, 0, 0, 0, 0, 0, 0, 0, 0]),
        Err(wire::ERR_INVALID_TAG)
    );
    // Denied output with non-zero count is malformed.
    assert_eq!(
        unified::decode_route_store_write_batch_output(&[0, 1, 0, 0, 0, 1, 0, 0, 0]),
        Err(wire::ERR_INVALID_TAG)
    );
    // Admitted output with zero count is malformed.
    assert_eq!(
        unified::decode_route_store_write_batch_output(&[1, 1, 0, 0, 0, 0, 0, 0, 0]),
        Err(wire::ERR_INVALID_TAG)
    );
    // Denied output with trailing byte is rejected.
    assert_eq!(
        unified::decode_route_store_write_batch_output(&[0, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
        Err(wire::ERR_TRAILING_BYTES)
    );

    // Direct RelayRouter and CheckedRelayRouter parity tests.
    let live = vec![true, true, true, true];
    let mut raw = RelayRouter::new(2);
    let batch = vec![
        (init.declared_writes[0], 0, 0),
        (init.declared_writes[1], 1, 1),
    ];
    let routed = raw
        .route_store_write_batch(
            init.actor_count,
            &live,
            &init.declared_writes,
            &init.approved_writes,
            &init.approved_reads,
            &batch,
        )
        .unwrap();
    assert_eq!(routed, vec![(1, vec![1, 3]), (2, vec![1, 2])]);
    assert_eq!(raw.relay_seq(), 2);
    assert_eq!(raw.relay_passes(), 2);

    // Exhausted pass budget rejects without modifying counters.
    assert!(
        raw.route_store_write_batch(
            init.actor_count,
            &live,
            &init.declared_writes,
            &init.approved_writes,
            &init.approved_reads,
            &batch,
        )
        .is_none()
    );
    assert_eq!(raw.relay_seq(), 2);
    assert_eq!(raw.relay_passes(), 2);

    // CheckedRelayRouter parity.
    let mut checked = CheckedRelayRouter::new(
        2,
        init.declared_writes.clone(),
        init.approved_writes.clone(),
        init.approved_reads.clone(),
        init.declared_invalidations.clone(),
        init.approved_invalidations.clone(),
        &init.flow_graph_relays,
    )
    .unwrap();
    assert_eq!(
        checked.route_store_write_batch(init.actor_count, &live, &batch),
        Some(vec![(1, vec![1, 3]), (2, vec![1, 2])])
    );
    assert_eq!(checked.relay_seq(), 2);
    assert_eq!(checked.relay_passes(), 2);
}
